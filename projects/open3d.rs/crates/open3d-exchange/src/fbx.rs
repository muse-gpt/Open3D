//! FBX 7.x static import: project the Boost neutral FBX scene onto an editable
//! Open3D document.
//!
//! The Boost `data-binary-fbx` reader owns the binary/ASCII record stream, typed
//! scalar and array properties, bounds, index checks, the stable source-id
//! mapping and the loss report. This adapter only maps retained meshes,
//! materials and textures onto the neutral mesh document. Model transforms and
//! the parent hierarchy are placed at identity in this static stage; skeleton
//! skinning, animation, deformers, constraints, physics, cameras and lights
//! stay unevaluated, as declared by the Boost reader.

use std::collections::BTreeMap;
use std::path::Path;

use data_binary_fbx::resolve::{MemoryResolver, ResourceResolver};
use data_binary_fbx::evaluate::{evaluate_skin, world_affines};
use data_binary_fbx::{BuildMode, ImportedDocument, LayerNormal, LayerUv, ModelClass, TextureRecord, TextureSource};
use media_types::Error;
use media_mesh::{CornerNormal, CornerUv, MaterialAlphaMode, Mesh, MeshDocument, TextureUsage};

use crate::common::{color_hex, loss_entry_line};

fn media_type(hint: &str) -> Option<&'static str> {
    match hint.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpeg" | "jpg" => Some("image/jpeg"),
        _ => None,
    }
}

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
) -> Result<(MeshDocument, media_mesh::ImportReport), Error> {
    let map = fbx_map(root, resources)?;
    let memory = MemoryResolver::from_map(map.clone()).map_err(Error::from)?;
    let resolver: &dyn ResourceResolver = &memory;
    let mode = if strict { BuildMode::Strict } else { BuildMode::Soft };
    let imported = data_binary_fbx::import_fbx(bytes, resolver, mode).map_err(Error::from)?;

    // Pure evaluation over the retained records: world-space transforms, bind
    // pose and LBS status are evaluated here so the report surfaces real bone
    // and animation counts instead of placeholders. Axis/unit/handedness
    // projection still belongs to the downstream scene stage.
    let world = world_affines(&imported);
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

    let mut skin_applied = 0usize;
    let mut skin_missing_bone = 0usize;
    let mut skin_missing_bind = 0usize;
    for mesh in &imported.meshes {
        let (_, status) = evaluate_skin(&imported.clusters, mesh.source_id, &mesh.vertices, &world);
        skin_applied += status.applied;
        skin_missing_bone += status.missing_bone;
        skin_missing_bind += status.missing_bind;
    }

    let mut document = MeshDocument::new();

    // Texture slots are keyed by retained source object id.
    let mut texture_warnings: Vec<String> = Vec::new();
    let mut texture_slots: BTreeMap<i64, u16> = BTreeMap::new();
    for texture in &imported.textures {
        if let Some(slot) = add_texture(&mut document, texture, resolver, &mut texture_warnings) {
            texture_slots.insert(texture.source_id, slot);
        }
    }

    let mut material_slots: BTreeMap<i64, u16> = BTreeMap::new();
    for material in &imported.materials {
        let name = if material.name.trim().is_empty() { format!("material-{}", material.source_id) } else { material.name.clone() };
        let diffuse = material.diffuse.unwrap_or([0.72, 0.72, 0.74]);
        let opacity = material.opacity.unwrap_or(1.0) as f32;
        let base = [diffuse[0] as f32, diffuse[1] as f32, diffuse[2] as f32, opacity];
        let slot = document.add_material(&name, &color_hex(base))?;
        document.set_material_base_factor(slot, Some(base))?;
        let alpha_mode = if opacity < 1.0 { MaterialAlphaMode::Blend } else { MaterialAlphaMode::Opaque };
        document.set_material_surface(slot, alpha_mode, 0.5, material.double_sided.unwrap_or(false))?;
        for &texture_id in &material.texture_ids {
            if let Some(&texture_slot) = texture_slots.get(&texture_id) {
                document.assign_texture_usage(slot, Some(texture_slot), TextureUsage::Base)?;
            }
        }
        material_slots.insert(material.source_id, slot);
    }

    let mut total_vertices = 0usize;
    let mut total_faces = 0usize;
    let mut uv_corners = 0usize;
    for mesh in &imported.meshes {
        let mut mesh_doc = Mesh::new();
        let vertex_ids: Vec<media_mesh::VertexId> = mesh.vertices.iter().map(|position| mesh_doc.add_vertex([position[0] as f32, position[1] as f32, position[2] as f32])).collect();

        let mut uv_samples: Vec<CornerUv> = Vec::new();
        let mut normal_samples: Vec<CornerNormal> = Vec::new();
        let mut face_material: Vec<(media_mesh::FaceId, Option<u16>)> = Vec::with_capacity(mesh.polygons.len());

        for (polygon_index, polygon) in mesh.polygons.iter().enumerate() {
            let loop_ids: Vec<media_mesh::VertexId> = match polygon.iter().map(|&index| vertex_ids.get(index as usize).copied()).collect::<Option<Vec<_>>>() {
                Some(ids) => ids,
                None => return Err(Error::invalid_input(format!("fbx: mesh `{}` polygon {polygon_index} references a missing vertex", mesh.name))),
            };
            let face_id = mesh_doc.add_face(&loop_ids).map_err(|error| Error::invalid_input(format!("fbx: mesh `{}` face {polygon_index}: {}", mesh.name, error.message)))?;

            let normal_layer = mesh.normals.as_ref();
            let uv_layer = mesh.uvs.as_ref();
            for (corner, _) in loop_ids.iter().enumerate() {
                if let Some(layer) = normal_layer {
                    let index = normal_index(layer, corner);
                    if let Some(value) = layer.normals.get(index) {
                        normal_samples.push(CornerNormal { face: face_id, corner: corner as u32, normal: [value[0] as f32, value[1] as f32, value[2] as f32] });
                    }
                }
                if let Some(layer) = uv_layer {
                    let index = uv_index(layer, corner);
                    if let Some(value) = layer.uv.get(index) {
                        uv_samples.push(CornerUv { face: face_id, corner: corner as u32, uv: [value[0] as f32, value[1] as f32] });
                    }
                }
            }

            let material_slot = mesh
                .materials
                .as_ref()
                .and_then(|layer| layer.materials.get(polygon_index).copied())
                .filter(|&index| index >= 0)
                .and_then(|index| imported.materials.get(index as usize))
                .and_then(|material| material_slots.get(&material.source_id))
                .copied();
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
        document.add_object(&name, definition, geometry::Affine3::IDENTITY)?;
        total_vertices += vertex_ids.len();
        total_faces += mesh.polygons.len();
    }

    let mut warnings = collect_warnings(&imported);
    warnings.extend(texture_warnings);
    if skin_applied + skin_missing_bone + skin_missing_bind > 0 {
        warnings.push(format!(
            "fbx: {skin_applied} skin cluster(s) applied against bone world and bind matrices; {skin_missing_bone} missing bone, {skin_missing_bind} missing bind"
        ));
    }
    if animations > 0 {
        warnings.push(format!("fbx: {animations} animation take(s) retained; curve sampling is evaluated in the animation stage"));
    }
    if !imported.models.is_empty() {
        warnings.push(format!(
            "fbx: {} model node(s) placed at identity; world transforms were evaluated but the editable-document transform projection is not applied in this static stage",
            imported.models.len()
        ));
    }

    let report = media_mesh::ImportReport {
        definitions: document.definitions().len(),
        objects: document.objects().len(),
        materials: document.materials().len(),
        vertices: total_vertices,
        faces: total_faces,
        uv_corners,
        joints,
        textures: document.textures().len(),
        animations,
        warnings,
    };
    Ok((document, report))
}

fn normal_index(layer: &LayerNormal, corner: usize) -> usize {
    layer.indices.get(corner).copied().map(|index| index as usize).unwrap_or(corner)
}

fn uv_index(layer: &LayerUv, corner: usize) -> usize {
    layer.indices.get(corner).copied().map(|index| index as usize).unwrap_or(corner)
}

fn add_texture(
    document: &mut MeshDocument,
    texture: &TextureRecord,
    resolver: &dyn ResourceResolver,
    warnings: &mut Vec<String>,
) -> Option<u16> {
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
    let Some(mime) = media_type(&texture.format_hint) else {
        warnings.push(format!("fbx: texture `{}` container `{}` is not stored by the editable document", texture.name, texture.format_hint));
        return None;
    };
    document.add_texture(&texture.name, mime, bytes).ok()
}

fn collect_warnings(imported: &ImportedDocument) -> Vec<String> {
    let mut warnings: Vec<String> = Vec::new();
    for entry in &imported.losses.soft_entries {
        warnings.push(loss_entry_line(&entry.code, &entry.message, &entry.segment, &entry.resource_uri));
    }
    for entry in &imported.losses.fatal_entries {
        warnings.push(loss_entry_line(&entry.code, &entry.message, &entry.segment, &entry.resource_uri));
    }
    for section in &imported.losses.unevaluated {
        warnings.push(format!("{}: {} record(s) not evaluated: {}", section.name, section.declared_count, section.reason));
    }
    for entry in &imported.losses.undecodable_formats {
        warnings.push(format!("texture container `{entry}` is not decoded by the shared image stage"));
    }
    warnings
}
