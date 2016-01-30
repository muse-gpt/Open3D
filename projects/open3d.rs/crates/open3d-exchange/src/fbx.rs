//! FBX 7.x import: project the Boost neutral FBX scene onto an editable
//! Open3D document.
//!
//! The Boost `data-binary-fbx` reader owns the binary/ASCII record stream, typed
//! scalar and array properties, bounds, index checks, the stable source-id
//! mapping and the loss report. This adapter only maps retained meshes,
//! materials and textures onto the neutral mesh document. Static placements
//! use the retained model hierarchy and supported meshes use their authored bind data.

use std::collections::BTreeMap;
use std::path::Path;

use data_binary_fbx::resolve::{MemoryResolver, ResourceResolver};
use data_binary_fbx::evaluate::{layer_index, millimetre_basis, world_affines};
use data_binary_fbx::{BuildMode, ImportedDocument, ModelClass, TextureRecord, TextureSource};
use media_types::Error;
use media_mesh::{CornerNormal, CornerUv, MaterialAlphaMode, Mesh, MeshDocument, Morph, NormalOffset, TextureUsage, VertexOffset};
use media_mesh::ObjectId;

use crate::common::{color_hex, loss_entry_line};

/// Builds the FBX resource map: uploaded companion files win; any sibling file
/// still missing is filled from the source asset directory when present.
fn fbx_map(root: Option<&Path>, resources: &BTreeMap<String, Vec<u8>>) -> Result<BTreeMap<String, Vec<u8>>, Error> {
    let mut map = resources.clone();
    let Some(root) = root.filter(|path| !path.as_os_str().is_empty()) else { return Ok(map) };
    for entry in std::fs::read_dir(root).map_err(|error| Error::invalid_input(format!("fbx: cannot read `{}`: {error}", root.display())))? {
        let entry = entry.map_err(|error| Error::invalid_input(format!("fbx: cannot read directory entry: {error}")))?;
        let path = entry.path();
        if path.is_dir() { continue };
        let relative = path.strip_prefix(root).map_err(|error| Error::invalid_input(format!("fbx: resource path escapes the asset directory: {error}")))?;
        let uri = data_binary_fbx::resolve::normalize_uri(&relative.to_string_lossy()).map_err(Error::from)?;
        let bytes = std::fs::read(&path).map_err(|error| Error::invalid_input(format!("fbx: cannot read `{}`: {error}", path.display())))?;
        map.entry(uri).or_insert_with(|| bytes);
    }
    Ok(map)
}

/// Imports FBX bytes into a fresh editable document.
pub fn import_fbx_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    root: Option<&Path>,
    asset_entry: Option<&str>,
) -> Result<(MeshDocument, media_mesh::ImportReport), Error> {
    import_fbx_with_slots(bytes, resources, strict, root, asset_entry, None)
}

pub(super) fn import_fbx_with_slots(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    root: Option<&Path>,
    asset_entry: Option<&str>,
    mut object_slots: Option<&mut BTreeMap<ObjectId, Vec<u16>>>,
) -> Result<(MeshDocument, media_mesh::ImportReport), Error> {
    let map = fbx_map(root, resources)?;
    let memory = MemoryResolver::from_map(map).map_err(Error::from)?;
    let memory = match asset_entry {
        Some(entry) => memory.with_asset_entry(entry).map_err(Error::from)?,
        None => memory,
    };
    let resolver: &dyn ResourceResolver = &memory;
    let mode = if strict { BuildMode::Strict } else { BuildMode::Soft };
    let imported = data_binary_fbx::import_fbx(bytes, resolver, mode).map_err(Error::from)?;
    if imported.meshes.is_empty() {
        return Err(Error::invalid_input("fbx: no static mesh geometry"));
    }

    let world = world_affines(&imported);
    let basis = millimetre_basis(&imported).ok_or_else(|| Error::unsupported("fbx: unsupported axis or unit settings"))?;
    let bone_models = imported
        .models
        .iter()
        .filter(|model| matches!(model.class, ModelClass::LimbNode | ModelClass::Bone))
        .count();
    let mut cluster_bones = std::collections::BTreeSet::new();
    for cluster in &imported.clusters {
        if cluster.bone_id >= 0 {
            cluster_bones.insert(cluster.bone_id);
        }
    }
    let joints = bone_models.max(cluster_bones.len());
    let mut stacks = std::collections::BTreeSet::new();
    for track in &imported.animation_tracks {
        stacks.insert(track.stack_id);
    }
    let animations = stacks.len();

    let mut degenerate = 0usize;
    let mut missing_normals = 0usize;
    let mut document = MeshDocument::new();
    let mut rig_warnings = Vec::new();
    let mut rig = match crate::fbx_skin::prepare(&imported, basis, &world) {
        Ok(rig) => rig,
        Err(error) if strict => return Err(error),
        Err(error) => { rig_warnings.push(format!("[fbx.skin.unbound] {}", error.message)); None }
    };
    let rig_applied = rig.is_some();
    if let Some(rig) = &rig {
        document.set_skeleton(&rig.joints)?;
        if rig.helper_count > 0 {
            rig_warnings.push(format!("fbx: {} unweighted helper joints lack bind matrices and use preview TRS", rig.helper_count));
        }
    }

    // Texture slots are keyed by retained source object id.
    let mut texture_warnings: Vec<String> = Vec::new();
    let mut texture_slots: BTreeMap<i64, u16> = BTreeMap::new();
    let mut has_alpha = std::collections::BTreeSet::new();
    for texture in &imported.textures {
        if let Some((slot, alpha)) = add_texture(&mut document, texture, resolver, &mut texture_warnings) {
            texture_slots.insert(texture.source_id, slot);
            if alpha { has_alpha.insert(slot); }
        }
    }

    let mut material_slots: BTreeMap<i64, u16> = BTreeMap::new();
    for material in &imported.materials {
        let name = if material.name.trim().is_empty() { format!("material-{}", material.source_id) } else { material.name.clone() };
        let name = if document.materials().iter().any(|slot| slot.name == name.trim()) {
            format!("fbx:{}:{name}", material.source_id)
        } else { name };
        let diffuse = material.diffuse.unwrap_or([0.72, 0.72, 0.74]);
        let opacity = material.opacity.unwrap_or(1.0) as f32;
        let base = [diffuse[0] as f32, diffuse[1] as f32, diffuse[2] as f32, opacity];
        let slot = document.add_material(&name, &color_hex(base))?;
        document.set_material_base_factor(slot, Some(base))?;
        let mut blend = opacity < 1.0;
        for edge in imported.connections.iter().filter(|e| e.destination == material.source_id) {
            if let Some(&texture_slot) = texture_slots.get(&edge.source) {
                let usage = match edge.property.as_str() {
                    "DiffuseColor" | "Diffuse" | "BaseColor" | "" => TextureUsage::Base,
                    "NormalMap" => TextureUsage::Normal,
                    other => {
                        texture_warnings.push(format!("fbx: material {name} texture property {other} not applied"));
                        continue;
                    }
                };
                document.assign_texture_usage(slot, Some(texture_slot), usage)?;
                if usage == TextureUsage::Base && has_alpha.contains(&texture_slot) { blend = true; }
            }
        }
        let alpha_mode = if blend { MaterialAlphaMode::Blend } else { MaterialAlphaMode::Opaque };
        document.set_material_surface(slot, alpha_mode, 0.5, material.double_sided.unwrap_or(false))?;
        material_slots.insert(material.source_id, slot);
    }

    let mut total_vertices = 0usize;
    let mut total_faces = 0usize;
    let mut uv_corners = 0usize;
    let mut morph_warnings = Vec::new();
    let mut shape_count = 0usize;
    for mesh in &imported.meshes {
        let mut mesh_doc = Mesh::new();
        let models: Vec<_> = imported.connections.iter().filter(|e| e.source == mesh.source_id && e.link_type == "OO")
            .filter_map(|e| imported.models.iter().find(|m| m.source_id == e.destination)).collect();
        let bindings = |id| imported.connections.iter().filter(|e| e.destination == id && e.link_type == "OO")
            .filter_map(|e| material_slots.get(&e.source).copied()).collect::<Vec<_>>();
        let slots = models.first().map(|m| bindings(m.source_id)).unwrap_or_default();
        if models.iter().skip(1).any(|m| bindings(m.source_id) != slots) {
            return Err(Error::unsupported("fbx: instanced geometry has differing material tables"));
        }
        let no_table = slots.is_empty() && imported.materials.is_empty();
        if no_table && mesh.materials.is_some() {
            texture_warnings.push(format!("fbx: mesh {} has no source material table; using default", mesh.source_id));
        }
        let mut cursor = 0;
        let vertex_ids: Vec<media_mesh::VertexId> = mesh.vertices.iter().map(|position| mesh_doc.add_vertex([position[0] as f32, position[1] as f32, position[2] as f32])).collect();

        let mut uv_samples: Vec<CornerUv> = Vec::new();
        let mut normal_samples: Vec<CornerNormal> = Vec::new();
        let mut face_material: Vec<(media_mesh::FaceId, Option<u16>)> = Vec::with_capacity(mesh.polygons.len());

        for (polygon_index, polygon) in mesh.polygons.iter().enumerate() {
            let start = cursor;
            cursor += polygon.len();
            if polygon.len() < 3 || polygon.len() == 3 && (polygon[0] == polygon[1] || polygon[1] == polygon[2] || polygon[2] == polygon[0]) {
                if strict {
                    return Err(Error::invalid_input(format!("fbx: degenerate polygon {polygon_index}")));
                }
                degenerate += 1;
                continue;
            }
            let loop_ids: Vec<media_mesh::VertexId> = match polygon.iter().map(|&index| vertex_ids.get(index as usize).copied()).collect::<Option<Vec<_>>>() {
                Some(ids) => ids,
                None => return Err(Error::invalid_input(format!("fbx: mesh `{}` polygon {polygon_index} references a missing vertex", mesh.name))),
            };
            let face_id = mesh_doc.add_face(&loop_ids).map_err(|error| Error::invalid_input(format!("fbx: mesh `{}` face {polygon_index}: {}", mesh.name, error.message)))?;

            for (corner, &vertex) in polygon.iter().enumerate() {
                let index = |mapping: &str, reference: &str, indices: &[i32]| {
                    layer_index(mapping, reference, indices, polygon_index, vertex, start + corner)
                };
                if let Some(layer) = &mesh.normals {
                    let value = index(&layer.mapping, &layer.reference, &layer.indices).and_then(|i| layer.normals.get(i))
                        .ok_or_else(|| Error::invalid_input(format!("fbx: invalid normal at face {polygon_index} corner {corner}")))?;
                    if value.iter().map(|x| x * x).sum::<f64>() <= 1e-12 {
                        missing_normals += 1;
                    } else {
                        normal_samples.push(CornerNormal { face: face_id, corner: corner as u32, normal: value.map(|v| v as f32) });
                    }
                }
                if let Some(layer) = &mesh.uvs {
                    let value = index(&layer.mapping, &layer.reference, &layer.indices).and_then(|i| layer.uv.get(i))
                        .ok_or_else(|| Error::invalid_input(format!("fbx: invalid UV at face {polygon_index} corner {corner}")))?;
                    uv_samples.push(CornerUv { face: face_id, corner: corner as u32, uv: value.map(|v| v as f32) });
                }
            }
            let material_slot = if let Some(layer) = &mesh.materials {
                let i = if layer.mapping == "AllSame" { 0 } else { polygon_index };
                let local = *layer.materials.get(i).ok_or_else(|| Error::invalid_input("fbx: missing material index"))?;
                if local < 0 || (no_table && local == 0) { None } else {
                    Some(*slots.get(local as usize).ok_or_else(|| Error::invalid_input(format!("fbx: missing local material {local}")))?)
                }
            } else { slots.first().copied() };
            face_material.push((face_id, material_slot));
        }

        if !uv_samples.is_empty() {
            mesh_doc.set_corner_uvs(&uv_samples)?;
            uv_corners += uv_samples.len();
        }
        if !normal_samples.is_empty() {
            mesh_doc.set_corner_normals(&normal_samples)?;
        }
        for (face_id, material_slot) in face_material {
            if let Some(slot) = material_slot {
                mesh_doc.set_material(face_id, slot)?;
            }
        }

        let name = if mesh.name.trim().is_empty() { format!("mesh-{}", mesh.source_id) } else { mesh.name.clone() };
        let definition = document.add_definition(&name, mesh_doc)?;
        for channel in imported.shape_channels.iter().filter(|channel| channel.geometry_id == mesh.source_id) {
            let [target] = channel.targets.as_slice() else {
                let message = format!("[fbx.shape.progressive] mesh {name:?}, channel {:?}: {} targets require progressive interpolation", channel.name, channel.targets.len());
                if strict { return Err(Error::unsupported(message)); }
                morph_warnings.push(message);
                continue;
            };
            let offsets = target.offsets.iter().filter(|delta| delta.position != [0.; 3]).map(|delta| VertexOffset {
                vertex: vertex_ids[delta.vertex as usize], offset: delta.position.map(|v| v as f32),
            }).collect();
            let normal_offsets = target.offsets.iter().filter_map(|delta| {
                let normal = delta.normal.filter(|normal| *normal != [0.; 3])?;
                Some(NormalOffset { vertex: vertex_ids[delta.vertex as usize], offset: normal.map(|v| v as f32) })
            }).collect();
            let morph = Morph { name: channel.name.clone(), weight: (channel.deform_percent / target.full_weight) as f32, offsets, normal_offsets };
            match document.add_morph(definition, morph) {
                Ok(_) => shape_count += 1,
                Err(error) if strict => return Err(error),
                Err(error) => morph_warnings.push(format!("[fbx.shape.unbound] mesh {name:?}, channel {:?}: {}", channel.name, error.message)),
            }
        }
        let bind = if let Some(bind) = rig.as_mut().and_then(|rig| rig.meshes.remove(&mesh.source_id)) {
            document.set_weights(definition, bind.weights)?;
            Some((bind.model, bind.placement))
        } else { None };
        if models.is_empty() {
            document.add_object(&name, definition, basis)?;
        }
        for model in models {
            let label = if model.name.trim().is_empty() { &name } else { &model.name };
            let transform = bind.filter(|(id, _)| *id == model.source_id).map_or_else(|| basis.then(&world[&model.source_id]), |(_, placement)| placement);
            let object = document.add_object(label, definition, transform)?;
            if let Some(table) = object_slots.as_deref_mut() {
                table.insert(object, slots.clone());
            }
        }
        total_vertices += vertex_ids.len();
        total_faces += mesh.polygons.len();
    }

    let mut warnings = collect_warnings(&imported, rig_applied, shape_count, morph_warnings.is_empty());
    warnings.extend(morph_warnings);
    warnings.extend(texture_warnings);
    warnings.extend(rig_warnings);
    if missing_normals > 0 {
        warnings.push(format!("fbx: {missing_normals} zero normals omitted; using geometry normals"));
    }
    if degenerate > 0 {
        warnings.push(format!("fbx: skipped {degenerate} short polygons or repeated-index triangles"));
        total_faces -= degenerate;
    }
    if !rig_applied && joints > 0 {
        warnings.push(format!("fbx: source has {joints} bones; no editable rig was created"));
    }
    if animations > 0 {
        warnings.push(format!("fbx: {animations} source animation stacks retained by the reader; no editable clip was created"));
    }
    if !rig_applied && !imported.models.is_empty() {
        warnings.push("fbx: applied preview world TRS and unit conversion; pivots, pre-rotation and geometric offsets are not evaluated".into());
    }

    let report = media_mesh::ImportReport {
        definitions: document.definitions().len(),
        objects: document.objects().len(),
        materials: document.materials().len(),
        vertices: total_vertices,
        faces: total_faces,
        uv_corners,
        joints: rig.as_ref().map_or(0, |rig| rig.joints.len()),
        textures: document.textures().len(),
        animations: 0,
        warnings,
    };
    Ok((document, report))
}

fn add_texture(
    document: &mut MeshDocument,
    texture: &TextureRecord,
    resolver: &dyn ResourceResolver,
    warnings: &mut Vec<String>,
) -> Option<(u16, bool)> {
    let bytes = match &texture.source {
        TextureSource::Embedded(bytes) => bytes.clone(),
        TextureSource::External { stored_path, normalized_uri } => {
            let Some(bytes) = resolver.resolve(normalized_uri) else {
                warnings.push(format!("fbx: texture `{stored_path}` (`{normalized_uri}`) did not resolve"));
                return None;
            };
            bytes.to_vec()
        }
        TextureSource::Missing => {
            warnings.push(format!("fbx: texture `{}` has no resolvable source", texture.name));
            return None;
        }
    };
    let is_png = bytes.starts_with(b"\x89PNG");
    let uri = if is_png { "source.png".to_owned() } else { format!("source.{}", texture.format_hint) };
    let bitmap = crate::decode_texture(&uri, &bytes).map_err(|e| warnings.push(format!("fbx: texture {}: {}", texture.source_id, e.message))).ok()?;
    let alpha = bitmap.rgba.chunks_exact(4).any(|pixel| pixel[3] < 255);
    let png = if is_png { bytes } else {
        match data_binary_png::encode_png(bitmap.width, bitmap.height, &bitmap.rgba) {
            Ok(bytes) => bytes,
            Err(e) => { warnings.push(format!("fbx: texture {}: {e}", texture.source_id)); return None; }
        }
    };
    if let Some(index) = document.textures().iter().position(|t| t.bytes == png) { return Some((index as u16, alpha)); }
    let name = format!("fbx:{}:{}", texture.source_id, texture.name);
    document.add_texture(&name, "image/png", png).map_err(|e| warnings.push(e.message)).ok().map(|slot| (slot, alpha))
}

fn collect_warnings(imported: &ImportedDocument, rig_applied: bool, shape_count: usize, shape_complete: bool) -> Vec<String> {
    let mut warnings: Vec<String> = Vec::new();
    for entry in &imported.losses.soft_entries {
        warnings.push(loss_entry_line(&entry.code, &entry.message, &entry.segment, &entry.resource_uri));
    }
    for entry in &imported.losses.fatal_entries {
        warnings.push(loss_entry_line(&entry.code, &entry.message, &entry.segment, &entry.resource_uri));
    }
    for section in &imported.losses.unevaluated {
        if rig_applied && matches!(section.name.as_str(), "LimbNode" | "Bone" | "Cluster" | "Skin") { continue; }
        if shape_complete && ((section.name == "Shape" && Some(shape_count) == usize::try_from(section.declared_count).ok())
            || (section.name == "BlendShape" && shape_count > 0 && shape_count == imported.shape_channels.len())) { continue; }
        warnings.push(format!("{}: {} record(s) not evaluated: {}", section.name, section.declared_count, section.reason));
    }
    for entry in &imported.losses.undecodable_formats {
        warnings.push(format!("texture container `{entry}` is not decoded by the shared image stage"));
    }
    warnings
}
