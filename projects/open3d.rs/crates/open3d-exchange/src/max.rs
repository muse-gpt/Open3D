//! Editable projection of saved Max nodes and their native base geometry.
use data_binary_max::{MaxNode, MaxScene};
use geometry::{Affine3, Mat3, Quat};
use media_mesh::{CornerUv, ImportReport, Mesh, MeshDocument};
use media_types::Error;
use std::collections::{BTreeMap, BTreeSet};

fn placement(
    i: usize,
    nodes: &BTreeMap<usize, &MaxNode>,
    saved: &mut BTreeMap<usize, Affine3>,
    active: &mut BTreeSet<usize>,
) -> Result<Affine3, Error> {
    if let Some(m) = saved.get(&i) {
        return Ok(*m);
    }
    if active.len() >= 256 || !active.insert(i) {
        return Err(Error::invalid_input(
            "max: cyclic or too deep node hierarchy",
        ));
    }
    let n = nodes[&i];
    let [p, r, s] = n.trs.ok_or_else(|| {
        Error::unsupported(format!(
            "max: unresolved saved transform for {} [{}]",
            n.name, i
        ))
    })?;
    let local = Affine3::translate(p)
        .then(&Affine3::from_quat(Quat::from_euler_xyz(
            r.map(f32::to_degrees),
        )))
        .then(&Affine3::scale(s));
    let world = if let Some(parent) = n.parent {
        placement(parent, nodes, saved, active)?.then(&local)
    } else {
        local
    };
    active.remove(&i);
    saved.insert(i, world);
    Ok(world)
}

pub(crate) fn assemble(
    src: &MaxScene,
    strict: bool,
    warnings: &mut Vec<String>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let nodes: BTreeMap<_, _> = src.nodes.iter().map(|n| (n.index, n)).collect();
    let mut cache = BTreeMap::new();
    let mut planned = Vec::new();
    let mut used = BTreeSet::new();
    for n in &src.nodes {
        let Some(source) = n.mesh else {
            continue;
        };
        if n.base_only {
            let message = format!(
                "max: {} [{}] uses the editable base below its modifier stack",
                n.name, n.index
            );
            if strict {
                return Err(Error::unsupported(message));
            }
            warnings.push(message);
        }
        let w = match placement(n.index, &nodes, &mut cache, &mut BTreeSet::new()) {
            Ok(v) => v,
            Err(e) if !strict => {
                warnings.push(e.message);
                continue;
            }
            Err(e) => return Err(e),
        };
        let (p, [x, y, z, wq], s) = n.offset;
        let m = w
            .then(&Affine3::translate(p))
            .then(&Affine3::from_quat(Quat { x, y, z, w: wq }))
            .then(&Affine3::scale(s));
        used.insert(source);
        planned.push((n, source, m));
    }
    let mut doc = MeshDocument::new();
    let mut defs = BTreeMap::new();
    let mut mats = BTreeMap::new();
    let mut vertices = 0;
    let mut faces = 0;
    let mut uv_corners = 0;
    let mut skipped = 0;
    for m in &src.meshes {
        if !used.contains(&m.index) {
            continue;
        }
        let mut mesh = Mesh::new();
        let vv: Vec<_> = m.positions.iter().map(|&p| mesh.add_vertex(p)).collect();
        let mut uv = Vec::new();
        for (i, f) in m.faces.iter().enumerate() {
            let indices: Vec<_> = f.iter().map(|&x| vv[x as usize]).collect();
            if indices.iter().collect::<BTreeSet<_>>().len() != indices.len() {
                if strict {
                    return Err(Error::invalid_input("max: polygon repeats a vertex"));
                }
                skipped += 1;
                continue;
            }
            let id = mesh.add_face(&indices)?;
            let slot = m.materials[i];
            let mat = if let Some(&v) = mats.get(&slot) {
                v
            } else {
                let v = doc.add_material(&format!("Max material ID {slot}"), "#bcbcbc")?;
                mats.insert(slot, v);
                v
            };
            mesh.set_material(id, mat)?;
            if let Some(samples) = m.uvs.get(i) {
                uv.extend(samples.iter().enumerate().map(|(corner, &uv)| CornerUv {
                    face: id,
                    corner: corner as u32,
                    uv,
                }));
            }
        }
        if mesh.face_count() == 0 {
            continue;
        }
        mesh.set_corner_uvs(&uv)?;
        vertices += mesh.vertex_count();
        faces += mesh.face_count();
        uv_corners += uv.len();
        defs.insert(
            m.index,
            doc.add_definition(&format!("Max mesh [{}]", m.index), mesh)?,
        );
    }
    let basis = Affine3 {
        m: Mat3::from_columns([1., 0., 0.], [0., 0., -1.], [0., 1., 0.]),
        t: [0.; 3],
    };
    for (n, source, m) in planned {
        if let Some(&d) = defs.get(&source) {
            doc.add_object(&format!("{} [max:{}]", n.name, n.index), d, basis.then(&m))?;
        } else {
            warnings.push(format!(
                "max: {} [{}] could not be placed because base geometry {source} was unavailable",
                n.name, n.index
            ));
        }
    }
    if skipped > 0 {
        warnings.push(format!("max: {skipped} repeated-vertex polygons skipped"));
    }
    warnings.push("max: saved editable bases only; material IDs have placeholder appearance; system units, visibility, modifiers, animation and plug-in objects are not evaluated".into());
    if doc.objects().is_empty() {
        return Err(Error::unsupported(format!(
            "max: no placed polygon geometry: {}",
            warnings
                .iter()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .join("; ")
        )));
    }
    let report = ImportReport {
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
    Ok((doc, report))
}
