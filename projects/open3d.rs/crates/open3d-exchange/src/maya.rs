use data_binary_maya::{MayaDiffuseSurface, MayaDocument, MayaNode};
use geometry::{Affine3, Mat3, Quat};
use media_mesh::{CornerUv, ImportReport, Mesh, MeshDocument};
use media_types::Error;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub(crate) fn parent<'a>(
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
    let local = local(o);
    let (p, v) = parent(o, names)
        .map(|n| world(n, names, saved, active))
        .transpose()?
        .unwrap_or((Affine3::IDENTITY, true));
    let a = (p.then(&local), v && o.visible != Some(false));
    active.remove(&o.index);
    saved.insert(o.index, a);
    Ok(a)
}

pub(crate) fn local(o: &MayaNode) -> Affine3 {
    let tr = o.transform.clone().unwrap_or_default();
    Affine3::translate(tr.translation.unwrap_or([0.; 3]))
        .then(&Affine3::from_quat(Quat::from_euler_xyz(
            tr.rotation.unwrap_or([0.; 3]),
        )))
        .then(&Affine3::scale(tr.scale.unwrap_or([1.; 3])))
}

/// Companion keys already come from the host. An absolute source path can only
/// be supplied explicitly as an exact key; it is never opened on disk.
struct Resources<'a> {
    explicit: &'a BTreeMap<String, Vec<u8>>,
    relative: BTreeMap<String, &'a [u8]>,
    root: Option<&'a Path>,
}

impl<'a> Resources<'a> {
    fn new(explicit: &'a BTreeMap<String, Vec<u8>>, root: Option<&'a Path>) -> Result<Self, Error> {
        let mut relative = BTreeMap::new();
        for (key, bytes) in explicit {
            if let Ok(uri) = data_binary_asset::normalize_uri("maya", key) {
                if relative.insert(uri, bytes.as_slice()).is_some() {
                    return Err(Error::invalid_input(format!(
                        "maya: duplicate normalized companion {key:?}"
                    )));
                }
            }
        }
        Ok(Self {
            explicit,
            relative,
            root,
        })
    }

    fn read(&self, source: &str) -> Result<std::borrow::Cow<'_, [u8]>, Error> {
        let missing = || Error::invalid_input(format!("maya: missing companion {source:?}"));
        if let Ok(uri) = data_binary_asset::normalize_uri("maya", source) {
            if let Some(bytes) = self.relative.get(&uri) {
                return Ok(std::borrow::Cow::Borrowed(bytes));
            }
            let root = self.root.ok_or_else(missing)?;
            let root = root.canonicalize().map_err(|_| missing())?;
            let file = root.join(uri).canonicalize().map_err(|_| missing())?;
            if !file.starts_with(&root) {
                return Err(Error::invalid_input(format!(
                    "maya: companion {source:?} points outside the asset directory"
                )));
            }
            std::fs::read(file)
                .map(std::borrow::Cow::Owned)
                .map_err(|_| missing())
        } else {
            let path = Path::new(source);
            let windows_drive = source
                .as_bytes()
                .get(1..3)
                .is_some_and(|p| p[0] == b':' && matches!(p[1], b'/' | b'\\'));
            if !(path.is_absolute() || windows_drive || source.starts_with("\\\\")) {
                return Err(missing());
            }
            self.explicit
                .get(source)
                .map(|bytes| std::borrow::Cow::Borrowed(bytes.as_slice()))
                .ok_or_else(missing)
        }
    }
}

fn attach_base_texture(
    doc: &mut MeshDocument,
    slot: u16,
    texture: &MayaNode,
    resources: &Resources<'_>,
    cache: &mut BTreeMap<String, u16>,
) -> Result<(), Error> {
    let path = texture.file_uri.as_deref().ok_or_else(|| {
        Error::invalid_input(format!(
            "maya: file node {:?} has no texture path",
            texture.name
        ))
    })?;
    let key = data_binary_asset::normalize_uri("maya", path).unwrap_or_else(|_| path.to_owned());
    let id = if let Some(id) = cache.get(&key) {
        *id
    } else {
        let input = resources.read(path)?;
        let bitmap = crate::decode_texture(path, &input)?;
        let png = data_binary_png::encode_png(bitmap.width, bitmap.height, &bitmap.rgba)
            .map_err(|error| Error::invalid_input(format!("maya: {path}: {error}")))?;
        let id = doc.add_texture(&key, "image/png", png)?;
        cache.insert(key, id);
        id
    };
    doc.assign_texture(slot, Some(id))
}

fn project_surface(
    doc: &mut MeshDocument,
    surface: MayaDiffuseSurface<'_>,
    resources: &Resources<'_>,
    cache: &mut BTreeMap<String, u16>,
    strict: bool,
    warnings: &mut Vec<String>,
) -> Result<u16, Error> {
    let slot = doc.add_material(
        &format!("{} [maya:{}]", surface.shader.name, surface.group),
        "#bcbcbc",
    )?;
    let [r, g, b] = surface.factor;
    doc.set_material_base_factor(slot, Some([r, g, b, 1.0]))?;
    if let Some(source) = surface.texture {
        if let Err(error) = attach_base_texture(doc, slot, source, resources, cache) {
            if strict {
                return Err(error);
            }
            warnings.push(format!("maya: {}: {}", surface.shader.name, error.message));
        }
    }
    Ok(slot)
}

pub(crate) fn assemble(
    source: &MayaDocument,
    resources: &BTreeMap<String, Vec<u8>>,
    root: Option<&Path>,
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
    let resources = Resources::new(resources, root)?;
    let mut images = BTreeMap::new();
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
    let mut rig = crate::maya_skin::Rig::default();
    let mut pending_weights = Vec::new();
    for o in source
        .nodes
        .iter()
        .filter(|n| n.kind == "mesh" && !n.intermediate)
    {
        let cage_node = if o.mesh.is_some() {
            o
        } else {
            let mut alternatives = source
                .nodes
                .iter()
                .filter(|n| {
                    n.kind == "mesh" && n.intermediate && n.parent.is_some() && n.parent == o.parent
                })
                .filter(|n| n.mesh.is_some());
            let Some(first) = alternatives.next() else {
                missing += 1;
                continue;
            };
            if alternatives.next().is_some() {
                missing += 1;
                continue;
            }
            first
        };
        let cage = cage_node.mesh.as_ref().expect("filtered for saved mesh");
        let (w, visible) = match world(o, &names, &mut saved, &mut BTreeSet::new()) {
            Ok(value) => value,
            Err(e) if !strict => {
                warnings.push(e.message);
                continue;
            }
            Err(e) => return Err(e),
        };
        let skin = match source.linear_binding(o, cage_node) {
            Ok(Some(skin)) => {
                let name = skin.cluster.name.clone();
                rig.bind_part(source, &names, skin, w)
                    .map(Some)
                    .map_err(|reason| format!("{name}: {reason}"))
            }
            Ok(None) if o.index == cage_node.index => Ok(None),
            Ok(None) => Err("intermediate cage has no supported skin binding".into()),
            Err(reason) => Err(reason.into()),
        };
        let weights = match skin {
            Ok(weights) => weights,
            Err(reason) => {
                let message = format!("maya: {} kept as static cage: {reason}", o.name);
                if strict {
                    return Err(Error::unsupported(message));
                }
                warnings.push(message);
                None
            }
        };
        let mut mesh = Mesh::new();
        let ids: Vec<_> = cage.vertices.iter().map(|v| mesh.add_vertex(*v)).collect();
        let mut uv = Vec::new();
        let groups = match source.face_shading_groups(o, cage_node) {
            Ok(groups) => groups,
            Err(reason) => {
                let message = format!("maya: {} surface omitted: {reason}", o.name);
                if strict {
                    return Err(Error::unsupported(message));
                }
                warnings.push(message);
                vec![None; cage.faces.len()]
            }
        };
        let mut group_slots = BTreeMap::new();
        for group in groups.iter().flatten().copied().collect::<BTreeSet<_>>() {
            let slot = if let Some(&slot) = slots.get(&group) {
                slot
            } else {
                match source.diffuse_surface(group) {
                    Ok(surface) => {
                        let slot = project_surface(
                            &mut doc,
                            surface,
                            &resources,
                            &mut images,
                            strict,
                            warnings,
                        )?;
                        slots.insert(group, slot);
                        slot
                    }
                    Err(reason) => {
                        let message =
                            format!("maya: {} shading group {group} omitted: {reason}", o.name);
                        if strict {
                            return Err(Error::unsupported(message));
                        }
                        warnings.push(message);
                        continue;
                    }
                }
            };
            group_slots.insert(group, slot);
        }
        let legacy_slot = if o.material_refs.len() == 1 && groups.iter().all(Option::is_none) {
            let raw_slot = o.material_refs[0];
            if let Some(&slot) = slots.get(&raw_slot) {
                Some(slot)
            } else {
                let label = source
                    .nodes
                    .get(raw_slot as usize)
                    .map(|n| n.name.as_str())
                    .unwrap_or("material");
                let slot = doc.add_material(&format!("{label} [maya:{raw_slot}]"), "#bcbcbc")?;
                slots.insert(raw_slot, slot);
                Some(slot)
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
            if let Some(m) = groups[i]
                .and_then(|group| group_slots.get(&group).copied())
                .or(legacy_slot)
            {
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
        if let Some(weights) = weights {
            pending_weights.push((d, weights));
        }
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
    let joints = rig.records(source, basis).map_err(Error::unsupported)?;
    if !joints.is_empty() {
        doc.set_skeleton(&joints)?;
        for (definition, weights) in pending_weights {
            doc.set_weights(definition, weights)?;
        }
    }
    let out = ImportReport {
        definitions: doc.definitions().len(),
        objects: doc.objects().len(),
        materials: doc.materials().len(),
        vertices,
        faces,
        uv_corners,
        joints: joints.len(),
        textures: doc.textures().len(),
        animations: 0,
        warnings: warnings.clone(),
    };
    Ok((doc, out))
}
