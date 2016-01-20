use data_binary_maya::{MayaDocument, MayaNode};
use geometry::{Affine3, Mat3, Quat};
use media_mesh::{CornerUv, ImportReport, Mesh, MeshDocument};
use media_types::Error;
use std::collections::{BTreeMap, BTreeSet};

fn parent<'a>(
    o: &MayaNode,
    names: &BTreeMap<String, Option<&'a MayaNode>>,
) -> Option<&'a MayaNode> {
    o.parent
        .as_ref()
        .and_then(|n| names.get(n))
        .copied()
        .flatten()
}
fn world(
    o: &MayaNode,
    names: &BTreeMap<String, Option<&MayaNode>>,
    saved: &mut BTreeMap<i64, (Affine3, bool)>,
    active: &mut BTreeSet<i64>,
) -> Result<(Affine3, bool), Error> {
    if let Some(m) = saved.get(&o.index) {
        return Ok(*m);
    }
    if active.len() > 256 || !active.insert(o.index) {
        return Err(Error::invalid_input(
            "maya: cyclic or overdeep object hierarchy",
        ));
    }
    if o.parent.is_some() && parent(o, names).is_none() {
        return Err(Error::unsupported(format!(
            "maya: unresolved or ambiguous parent {:?} for {}",
            o.parent, o.name
        )));
    }
    let tr = o.transform.clone().unwrap_or_default();
    let local = Affine3::translate(tr.translation.unwrap_or([0.; 3]))
        .then(&Affine3::from_quat(Quat::from_euler_xyz(
            tr.rotation.unwrap_or([0.; 3]),
        )))
        .then(&Affine3::scale(tr.scale.unwrap_or([1.; 3])));
    let (p, v) = parent(o, names)
        .map(|n| world(n, names, saved, active))
        .transpose()?
        .unwrap_or((Affine3::IDENTITY, true));
    let a = (p.then(&local), v && o.visible != Some(false));
    active.remove(&o.index);
    saved.insert(o.index, a);
    Ok(a)
}

pub(crate) fn assemble(
    source: &MayaDocument,
    strict: bool,
    warnings: &mut Vec<String>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let mut doc = MeshDocument::new();
    let mut names = BTreeMap::new();
    for o in &source.nodes {
        names
            .entry(o.name.clone())
            .and_modify(|v| *v = None)
            .or_insert(Some(o));
    }
    // FOR8 may use short parent references on joints and full DAG paths on
    // their descendants. Index full paths once an actual parent is known.
    let mut paths = vec![None::<String>; source.nodes.len()];
    let mut pending: Vec<_> = source.nodes.iter().collect();
    for _ in 0..256 {
        let before = pending.len();
        pending.retain(|o| {
            let full = if o.parent.is_some() {
                let Some(p) = parent(o, &names).and_then(|n| paths[n.index as usize].as_ref())
                else {
                    return true;
                };
                format!("{p}|{}", o.name)
            } else {
                format!("|{}", o.name)
            };
            names
                .entry(full.clone())
                .and_modify(|v| *v = None)
                .or_insert(Some(o));
            paths[o.index as usize] = Some(full);
            false
        });
        if pending.is_empty() || pending.len() == before {
            break;
        }
    }
    let mut slots = BTreeMap::new();
    let scale = source.millimetres;
    let basis = if source.z_up {
        Affine3 {
            m: Mat3::from_columns([scale, 0., 0.], [0., 0., -scale], [0., scale, 0.]),
            t: [0.; 3],
        }
    } else {
        Affine3::scale([scale; 3])
    };
    let mut vertices = 0;
    let mut faces = 0;
    let mut uv_corners = 0;
    let mut saved = BTreeMap::new();
    let mut skipped = 0;
    let mut missing = 0;
    for o in source
        .nodes
        .iter()
        .filter(|n| n.kind == "mesh" && !n.intermediate)
    {
        let cage = if let Some(m) = o.mesh.as_ref() {
            m
        } else {
            let mut alternatives = source
                .nodes
                .iter()
                .filter(|n| {
                    n.kind == "mesh" && n.intermediate && n.parent.is_some() && n.parent == o.parent
                })
                .filter_map(|n| n.mesh.as_ref());
            let Some(first) = alternatives.next() else {
                missing += 1;
                continue;
            };
            if alternatives.next().is_some() {
                missing += 1;
                continue;
            }
            if strict {
                return Err(Error::unsupported(
                    "maya: evaluated shape requires construction history",
                ));
            }
            warnings.push(format!("maya: {} uses its unique intermediate authoring cage; deformation history not evaluated",o.name));
            first
        };
        let (w, visible) = match world(o, &names, &mut saved, &mut BTreeSet::new()) {
            Ok(value) => value,
            Err(e) if !strict => {
                warnings.push(e.message);
                continue;
            }
            Err(e) => return Err(e),
        };
        let mut mesh = Mesh::new();
        let ids: Vec<_> = cage.vertices.iter().map(|v| mesh.add_vertex(*v)).collect();
        let mut uv = Vec::new();
        let mat = if o.material_refs.len() == 1 {
            let slot = o.material_refs[0];
            if let Some(s) = slots.get(&slot) {
                Some(*s)
            } else {
                let label = source
                    .nodes
                    .get(slot as usize)
                    .map(|n| n.name.as_str())
                    .unwrap_or("material");
                let s = doc.add_material(&format!("{label} [maya:{slot}]"), "#bcbcbc")?;
                slots.insert(slot, s);
                Some(s)
            }
        } else {
            None
        };
        for (i, face) in cage.faces.iter().enumerate() {
            let face: Vec<_> = face.iter().map(|&v| ids[v as usize]).collect();
            if face.iter().collect::<BTreeSet<_>>().len() != face.len() {
                if strict {
                    return Err(Error::invalid_input("maya: repeated polygon vertex"));
                }
                skipped += 1;
                continue;
            }
            let f = mesh.add_face(&face)?;
            if let Some(m) = mat {
                mesh.set_material(f, m)?;
            }
            if let Some(coordinates) = cage.uvs.get(i) {
                for (corner, &sample) in coordinates.iter().enumerate() {
                    uv.push(CornerUv {
                        face: f,
                        corner: corner as u32,
                        uv: sample,
                    });
                }
            }
        }
        if mesh.face_count() == 0 {
            continue;
        }
        mesh.set_corner_uvs(&uv)?;
        vertices += mesh.vertex_count();
        faces += mesh.face_count();
        uv_corners += uv.len();
        let label = format!("{} [maya:{}]", o.name, o.index);
        let d = doc.add_definition(&label, mesh)?;
        let id = doc.add_object(&label, d, basis.then(&w))?;
        if !visible {
            doc.set_object_visible(id, false)?;
        }
    }
    if missing > 0 {
        warnings.push(format!(
            "maya: {missing} visible-shape records have no uniquely recoverable polygon arrays"
        ));
    }
    if skipped > 0 {
        warnings.push(format!("maya: {skipped} repeated-vertex polygons skipped"));
    }
    if faces == 0 {
        return Err(Error::invalid_input("maya: no placed polygon geometry"));
    }
    let out = ImportReport {
        definitions: doc.definitions().len(),
        objects: doc.objects().len(),
        materials: doc.materials().len(),
        vertices,
        faces,
        uv_corners,
        joints: 0,
        textures: 0,
        animations: 0,
        warnings: warnings.clone(),
    };
    Ok((doc, out))
}
