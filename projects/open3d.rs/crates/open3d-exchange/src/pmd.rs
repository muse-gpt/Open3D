//! PMD 1.0 static import: project the Boost neutral PMD scene onto an editable
//! Open3D document.
//!
//! The Boost `data-binary-pmd` reader owns the container layout, Shift-JIS
//! strings, bounds, index checks, source mapping and loss report. This adapter
//! only maps its records onto the neutral mesh document: one definition, one
//! identity placement, one material slot per source material and resolved PNG
//! or JPEG textures. Skeleton hierarchy, morphs, rigid bodies and physics stay
//! unevaluated, as declared by the Boost reader; they are listed in the report
//! instead of being folded into a fixed mask.

use std::collections::BTreeMap;
use std::path::Path;

use data_binary_pmx::{BuildMode, ImageFormat, MemoryResolver, ResourceResolver, TextureRecord};
use data_binary_pmd::PmdDocument;
use media_types::Error;
use media_mesh::{CornerNormal, CornerUv, MaterialAlphaMode, Mesh, MeshDocument, TextureUsage};

use crate::common::{color_hex, fs_map, loss_entry_line};

fn media_type(format: ImageFormat) -> Option<&'static str> {
    match format {
        ImageFormat::Png => Some("image/png"),
        ImageFormat::Jpeg => Some("image/jpeg"),
        _ => None,
    }
}

/// Imports PMD bytes into a fresh editable document.
///
/// `resources` maps normalized package-relative URIs to texture bytes; when
/// `root` is present sibling files under that directory are filled in. `strict`
/// rejects any soft or fatal shortfall, otherwise a read-only preview keeps its
/// losses listed in the report.
pub fn import_pmd_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    root: Option<&Path>,
) -> Result<(MeshDocument, media_mesh::ImportReport), Error> {
    let map = fs_map(root, resources)?;
    let memory = MemoryResolver::from_map(map.clone()).map_err(Error::from)?;
    let resolver: &dyn ResourceResolver = &memory;
    let mode = if strict { BuildMode::Strict } else { BuildMode::SoftPreview };
    let imported = data_binary_pmd::import_pmd(bytes, resolver, mode).map_err(Error::from)?;

    let mut mesh = Mesh::new();
    let vertex_ids: Vec<media_mesh::VertexId> = imported.vertices.iter().map(|vertex| mesh.add_vertex(vertex.position)).collect();

    let mut uv_samples: Vec<CornerUv> = Vec::new();
    let mut normal_samples: Vec<CornerNormal> = Vec::new();
    let mut live_faces: Vec<(media_mesh::FaceId, i64)> = Vec::with_capacity(imported.faces.len());

    for face in &imported.faces {
        let mut corners = [0u32; 3];
        let mut loop_ids = Vec::with_capacity(3);
        for (slot, &corner) in face.corners.iter().enumerate() {
            let Some(vertex) = vertex_ids.get(corner as usize) else {
                return Err(Error::invalid_input(format!("pmd: face {} references missing vertex {corner}", face.source_index)));
            };
            corners[slot] = corner;
            loop_ids.push(*vertex);
        }
        let face_id = mesh.add_face(&loop_ids).map_err(|error| Error::invalid_input(format!("pmd: face {}: {}", face.source_index, error.message)))?;
        for (corner, vertex_index) in corners.iter().enumerate() {
            let Some(vertex) = imported.vertices.get(*vertex_index as usize) else { continue };
            uv_samples.push(CornerUv { face: face_id, corner: corner as u32, uv: vertex.uv });
            if vertex.normal.iter().all(|value| value.is_finite()) && vertex.normal.iter().map(|v| v * v).sum::<f32>() > 1e-12 {
                normal_samples.push(CornerNormal { face: face_id, corner: corner as u32, normal: vertex.normal });
            }
        }
        live_faces.push((face_id, face.material));
    }

    if live_faces.is_empty() {
        return Err(Error::invalid_input("pmd: the file has no live triangle faces"));
    }

    if !uv_samples.is_empty() {
        mesh.set_corner_uvs(&uv_samples)?;
    }
    if !normal_samples.is_empty() {
        mesh.set_corner_normals(&normal_samples)?;
    }

    let mut document = MeshDocument::new();

    let mut texture_warnings: Vec<String> = Vec::new();
    let mut texture_slots: Vec<Option<u16>> = Vec::with_capacity(imported.textures.len());
    for texture in &imported.textures {
        texture_slots.push(add_texture(&mut document, texture, resolver, &mut texture_warnings));
    }

    let mut material_slots: Vec<u16> = Vec::with_capacity(imported.materials.len());
    for (index, material) in imported.materials.iter().enumerate() {
        let name = format!("material-{index}");
        let slot = document.add_material(&name, &color_hex(material.diffuse))?;
        document.set_material_base_factor(slot, Some(material.diffuse))?;
        let alpha_mode = if material.diffuse[3] < 1.0 { MaterialAlphaMode::Blend } else { MaterialAlphaMode::Opaque };
        document.set_material_surface(slot, alpha_mode, 0.5, false)?;
        if material.main_texture >= 0 {
            if let Some(Some(texture_slot)) = texture_slots.get(material.main_texture as usize) {
                document.assign_texture_usage(slot, Some(*texture_slot), TextureUsage::Base)?;
            }
        }
        if material.sphere_texture >= 0 || material.shared_toon >= 0 {
            texture_warnings.push(format!("pmd: material `{name}` sphere/toon texture slots are not represented in the editable document"));
        }
        material_slots.push(slot);
    }

    for (face_id, material_index) in &live_faces {
        if let Some(slot) = material_slots.get(*material_index as usize) {
            mesh.set_material(*face_id, *slot)?;
        }
    }

    let model_name = imported.header.model_name.trim();
    let model_name = if model_name.is_empty() { "pmd-import" } else { model_name };
    let definition = document.add_definition(model_name, mesh)?;
    document.add_object(model_name, definition, geometry::Affine3::IDENTITY)?;

    let mut warnings = collect_warnings(&imported);
    warnings.extend(texture_warnings);
    let report = media_mesh::ImportReport {
        definitions: document.definitions().len(),
        objects: document.objects().len(),
        materials: document.materials().len(),
        vertices: vertex_ids.len(),
        faces: live_faces.len(),
        uv_corners: uv_samples.len(),
        joints: 0,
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
) -> Option<u16> {
    let Some(bytes) = resolver.resolve(&texture.normalized_uri) else { return None };
    let Some(mime) = media_type(texture.format) else {
        warnings.push(format!(
            "texture `{}` container `{}` is not stored by the editable document",
            texture.normalized_uri,
            texture.format.as_str()
        ));
        return None;
    };
    let name = if texture.stored_path.is_empty() { texture.normalized_uri.clone() } else { texture.stored_path.clone() };
    document.add_texture(&name, mime, bytes.to_vec()).ok()
}

fn collect_warnings(imported: &PmdDocument) -> Vec<String> {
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
