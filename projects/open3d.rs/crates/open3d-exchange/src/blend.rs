//! Project a static Blender snapshot into the editable document.

use crate::common::color_hex;
use data_binary_blend::{BlendDocument, BlendObjectRecord};
use geometry::{Affine3, Mat3, Quat};
use media_mesh::{CornerUv, ImportReport, Mesh, MeshDocument};
use media_types::Error;
use std::collections::{BTreeMap, BTreeSet};

fn matrix(m: [f32; 16]) -> Affine3 {
    Affine3 {
        m: Mat3::from_columns([m[0], m[1], m[2]], [m[4], m[5], m[6]], [m[8], m[9], m[10]]),
        t: [m[12], m[13], m[14]],
    }
}

fn placement(
    o: &BlendObjectRecord,
    objects: &BTreeMap<i64, &BlendObjectRecord>,
    cache: &mut BTreeMap<i64, Affine3>,
    visiting: &mut BTreeSet<i64>,
) -> Result<Affine3, Error> {
    if let Some(m) = cache.get(&o.source_index) {
        return Ok(*m);
    }
    if visiting.len() >= 256 || !visiting.insert(o.source_index) {
        return Err(Error::invalid_input(
            "blend: cyclic or too deep object parent hierarchy",
        ));
    }
    let parent = o.parent_ref.and_then(|id| objects.get(&id).copied());
    // Walk the parent chain even when the world matrix was saved so a malformed
    // cyclic graph cannot be accepted as a valid editable import.
    let world = parent
        .map(|p| placement(p, objects, cache, visiting))
        .transpose()?;
    let m = if let Some(saved) = o.world {
        matrix(saved)
    } else {
        let r = o.rot.unwrap_or([0.; 3]);
        let [a, b, c, d] = o.alternate_rotation;
        let q = match o.rotmode {
            0 => Quat {
                w: a,
                x: b,
                y: c,
                z: d,
            },
            -1 => Quat::from_axis_angle([a, b, c], d.to_degrees()).unwrap_or(Quat::IDENTITY),
            mode => {
                let order = match mode {
                    2 => [0, 2, 1],
                    3 => [1, 0, 2],
                    4 => [1, 2, 0],
                    5 => [2, 0, 1],
                    6 => [2, 1, 0],
                    _ => [0, 1, 2],
                };
                order.into_iter().fold(Quat::IDENTITY, |q, i| {
                    let mut axis = [0.; 3];
                    axis[i] = 1.0;
                    Quat::from_axis_angle(axis, r[i].to_degrees())
                        .unwrap_or(Quat::IDENTITY)
                        .mul(&q)
                })
            }
        };
        let local = Affine3::translate(o.loc.unwrap_or([0.; 3]))
            .then(&Affine3::from_quat(q))
            .then(&Affine3::scale(o.scale.unwrap_or([1.; 3])));
        match world {
            Some(p) => p
                .then(&o.parent_inverse.map(matrix).unwrap_or(Affine3::IDENTITY))
                .then(&local),
            None => local,
        }
    };
    visiting.remove(&o.source_index);
    cache.insert(o.source_index, m);
    Ok(m)
}

fn image_bytes(name: &str, bytes: &[u8]) -> Result<Vec<u8>, Error> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Ok(bytes.to_vec());
    }
    let hint = if bytes.starts_with(&[255, 216]) {
        "packed.jpg"
    } else {
        name
    };
    let b = crate::decode_texture(hint, bytes)?;
    data_binary_png::encode_png(b.width, b.height, &b.rgba)
        .map_err(|e| Error::invalid_input(e.to_string()))
}

pub(crate) fn assemble(
    source: &BlendDocument,
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    warnings: &mut Vec<String>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let mut doc = MeshDocument::new();
    let mut materials = BTreeMap::new();
    let mut images = BTreeMap::new();
    let textures: BTreeMap<_, _> = source
        .textures
        .iter()
        .map(|t| (t.source_index, t))
        .collect();
    let mut uri_table = BTreeMap::new();
    for (path, data) in resources {
        let uri = data_binary_asset::normalize_uri("blend", path)
            .map_err(|e| Error::invalid_input(e.to_string()))?;
        if uri_table.insert(uri, data.as_slice()).is_some() {
            return Err(Error::invalid_input(
                "blend: duplicate normalized resource URI",
            ));
        }
    }
    for m in &source.materials {
        let unique = format!("{} [blend:{}]", m.name, m.source_index);
        let [r, g, b] = m.color.unwrap_or([0.8; 3]);
        let slot = doc.add_material(&unique, &color_hex([r, g, b, 1.0]))?;
        materials.insert(m.source_index, slot);
        if m.texture_refs.len() > 1 {
            warnings.push(format!(
                "blend: material {} has multiple direct source images; no unique Base Color",
                m.name
            ));
            continue;
        }
        if let Some(id) = m.texture_refs.first() {
            if !images.contains_key(id) {
                let result = (|| {
                    let t = textures
                        .get(id)
                        .ok_or_else(|| Error::invalid_input("blend: missing image record"))?;
                    let relative = t.path.strip_prefix("//").unwrap_or(&t.path);
                    let data = t
                        .packed
                        .as_deref()
                        .or_else(|| {
                            let uri = data_binary_asset::normalize_uri("blend", relative).ok()?;
                            uri_table.get(&uri).copied()
                        })
                        .ok_or_else(|| {
                            Error::invalid_input(format!("blend: unresolved image '{}'", t.path))
                        })?;
                    let png = image_bytes(&t.path, data)?;
                    doc.add_texture(
                        &format!("{} [blend:{}]", t.name, t.source_index),
                        "image/png",
                        png,
                    )
                })();
                match result {
                    Ok(slot) => {
                        images.insert(*id, Some(slot));
                    }
                    Err(e) if !strict => {
                        warnings.push(e.message);
                        images.insert(*id, None);
                    }
                    Err(e) => return Err(e),
                }
            }
            if let Some(t) = images.get(id).copied().flatten() {
                doc.assign_texture(slot, Some(t))?;
            }
        }
    }
    let objects: BTreeMap<_, _> = source.objects.iter().map(|o| (o.source_index, o)).collect();
    let used: BTreeSet<_> = source.objects.iter().filter_map(|o| o.mesh_ref).collect();
    let mut definitions = BTreeMap::new();
    let mut skipped = 0;
    let mut vertices = 0;
    let mut faces = 0;
    let mut uv_corners = 0;
    for m in &source.meshes {
        if !used.contains(&m.source_index) || m.faces.is_empty() {
            continue;
        }
        let mut mesh = Mesh::new();
        let vv: Vec<_> = m.vertices.iter().map(|v| mesh.add_vertex(*v)).collect();
        let mut uv = Vec::new();
        for (i, face) in m.faces.iter().enumerate() {
            let ids: Vec<_> = face.iter().map(|&v| vv[v as usize]).collect();
            if ids.iter().collect::<BTreeSet<_>>().len() != ids.len() {
                if strict {
                    return Err(Error::invalid_input("blend: repeated polygon vertex"));
                }
                skipped += 1;
                continue;
            }
            let id = mesh.add_face(&ids)?;
            if let Some(slot) = m
                .slots
                .get(i)
                .and_then(|&s| m.material_refs.get(s))
                .and_then(|n| materials.get(n))
            {
                mesh.set_material(id, *slot)?;
            }
            for (corner, &sample) in m.uvs[i].iter().enumerate() {
                uv.push(CornerUv {
                    face: id,
                    corner: corner as u32,
                    uv: sample,
                });
            }
        }
        if mesh.face_count() == 0 {
            continue;
        }
        mesh.set_corner_uvs(&uv)?;
        vertices += mesh.vertex_count();
        faces += mesh.face_count();
        uv_corners += uv.len();
        let d = doc.add_definition(&format!("{} [blend:{}]", m.name, m.source_index), mesh)?;
        definitions.insert(m.source_index, (d, &m.material_refs));
    }
    let scale = source.unit_scale * 1000.;
    let basis = Affine3 {
        m: Mat3::from_columns([scale, 0., 0.], [0., 0., -scale], [0., scale, 0.]),
        t: [0.; 3],
    };
    let mut cache = BTreeMap::new();
    for o in &source.objects {
        let Some(mesh) = o.mesh_ref else {
            continue;
        };
        let Some((d, slots)) = definitions.get(&mesh) else {
            if !source
                .meshes
                .iter()
                .any(|m| m.source_index == mesh && m.faces.is_empty())
            {
                warnings.push(format!(
                    "blend: object {} did not yield polygon geometry from mesh {mesh}",
                    o.name
                ));
            }
            continue;
        };
        let world = placement(o, &objects, &mut cache, &mut BTreeSet::new())?;
        let id = doc.add_object(
            &format!("{} [blend:{}]", o.name, o.source_index),
            *d,
            basis.then(&world),
        )?;
        for (i, &over) in o.materials.iter().enumerate() {
            if let Some((&base, &other)) = slots
                .get(i)
                .and_then(|n| materials.get(n))
                .zip(materials.get(&over))
            {
                doc.set_material_override(id, base, Some(other))?;
            }
        }
        if o.hidden {
            doc.set_object_visible(id, false)?;
        }
    }
    if skipped > 0 {
        warnings.push(format!("blend: skipped {skipped} repeated-vertex polygons"));
    }
    warnings.push("blend: first scene scale; collection/view layer visibility, object constraints, modifiers and armature are not evaluated".into());
    if faces == 0 || doc.objects().is_empty() {
        return Err(Error::invalid_input(format!(
            "blend: no placed polygon geometry ({} source meshes, {} source objects, {} mesh references): {}",
            source.meshes.len(),
            source.objects.len(),
            used.len(),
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
        textures: doc.textures().len(),
        animations: 0,
        warnings: warnings.clone(),
    };
    Ok((doc, report))
}
