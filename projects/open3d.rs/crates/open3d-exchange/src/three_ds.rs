//! Native Autodesk 3DS (3D Studio R4) scene reader.
//!
//! The binary is a little-endian chunk tree rooted at `0x4D4D`. This reader
//! keeps mesh objects, their local matrix, per-vertex mapping coordinates, face
//! material groups, and the editor material table (diffuse/transparency and
//! diffuse texture). Keyframer animation chunks are reported as unmapped rather
//! than being silently ignored.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use geometry::Affine3;
use media_mesh::{CornerUv, ImportReport, Mesh, MeshDocument, VertexId};
use media_types::Error;

use crate::static_util::{StaticMaterialSpec, add_static_material, dedupe_name, resource_map, srgb_rgba_to_linear};

const MAIN_CHUNK: u16 = 0x4D4D;
const VERSION_CHUNK: u16 = 0x0002;
const EDITOR_CHUNK: u16 = 0x3D3D;
const OBJECT_CHUNK: u16 = 0x4000;
const TRIMESH_CHUNK: u16 = 0x4100;
const VERTICES_CHUNK: u16 = 0x4110;
const FACES_CHUNK: u16 = 0x4120;
const FACE_MATERIAL_CHUNK: u16 = 0x4130;
const MAPPING_CHUNK: u16 = 0x4140;
const LOCAL_MATRIX_CHUNK: u16 = 0x4160;
const MATERIAL_CHUNK: u16 = 0xAFFF;
const MATERIAL_NAME_CHUNK: u16 = 0xA000;
const MATERIAL_DIFFUSE_CHUNK: u16 = 0xA020;
const MATERIAL_SHININESS_CHUNK: u16 = 0xA040;
const MATERIAL_TRANSPARENCY_CHUNK: u16 = 0xA050;
const MATERIAL_TEXTURE_CHUNK: u16 = 0xA200;
const MATERIAL_TEXTURE_FILENAME_CHUNK: u16 = 0xA300;
const COLOR_FLOAT_CHUNK: u16 = 0x0010;
const COLOR_BYTES_CHUNK: u16 = 0x0011;
const PERCENT_INT16_CHUNK: u16 = 0x0030;
const PERCENT_INT32_CHUNK: u16 = 0x0031;
const PERCENT_FLOAT_CHUNK: u16 = 0x0032;
const KEYFRAMER_CHUNK: u16 = 0xB000;

#[derive(Debug)]
struct Chunk<'a> {
    id: u16,
    data: &'a [u8],
}

fn read_chunks(mut data: &[u8]) -> Result<Vec<Chunk<'_>>, String> {
    let mut chunks = Vec::new();
    while !data.is_empty() {
        if data.len() < 6 {
            if data.iter().all(|byte| *byte == 0) {
                break;
            }
            return Err("truncated chunk header".into());
        }
        let id = u16::from_le_bytes([data[0], data[1]]);
        let length = u32::from_le_bytes([data[2], data[3], data[4], data[5]]) as usize;
        if length < 6 || length > data.len() {
            return Err(format!("chunk 0x{id:04X} declares invalid length {length} (remaining {})", data.len()));
        }
        chunks.push(Chunk { id, data: &data[6..length] });
        data = &data[length..];
    }
    Ok(chunks)
}

fn read_cstring(data: &[u8]) -> Result<(String, &[u8]), String> {
    let Some(end) = data.iter().position(|byte| *byte == 0) else {
        return Err("missing NUL terminator for string".into());
    };
    Ok((String::from_utf8_lossy(&data[..end]).to_string(), &data[end + 1..]))
}

fn read_u16(data: &[u8], offset: &mut usize) -> Result<u16, String> {
    let end = offset.checked_add(2).ok_or_else(|| "offset overflow".to_string())?;
    if end > data.len() {
        return Err("truncated u16".into());
    }
    let value = u16::from_le_bytes([data[*offset], data[*offset + 1]]);
    *offset = end;
    Ok(value)
}

fn read_f32(data: &[u8], offset: &mut usize) -> Result<f32, String> {
    let end = offset.checked_add(4).ok_or_else(|| "offset overflow".to_string())?;
    if end > data.len() {
        return Err("truncated f32".into());
    }
    let value = f32::from_le_bytes([data[*offset], data[*offset + 1], data[*offset + 2], data[*offset + 3]]);
    *offset = end;
    Ok(value)
}

#[derive(Debug, Default)]
struct ThreeDsMaterial {
    name: String,
    diffuse: [f32; 3],
    transparency: f32,
    shininess: Option<f32>,
    texture: Option<String>,
}

#[derive(Debug, Default)]
struct ThreeDsObject {
    name: String,
    vertices: Vec<[f32; 3]>,
    faces: Vec<[u16; 3]>,
    mapping: Option<Vec<[f32; 2]>>,
    matrix: Option<[f32; 12]>,
    groups: Vec<(String, Vec<u16>)>,
}

/// Imports a 3DS scene into an editable document.
pub(crate) fn import_three_ds_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    if bytes.len() < 6 {
        return Err(Error::invalid_input("3ds: file is shorter than the root chunk header"));
    }
    let root_id = u16::from_le_bytes([bytes[0], bytes[1]]);
    let root_len = u32::from_le_bytes([bytes[2], bytes[3], bytes[4], bytes[5]]) as usize;
    if root_id != MAIN_CHUNK {
        return Err(Error::invalid_input(format!("3ds: expected root chunk 0x4D4D, found 0x{root_id:04X}")));
    }
    if root_len < 6 || root_len > bytes.len() {
        return Err(Error::invalid_input(format!("3ds: root chunk length {root_len} exceeds file length {}", bytes.len())));
    }
    let root_chunks = read_chunks(&bytes[6..root_len]).map_err(|message| Error::invalid_input(format!("3ds: {message}")))?;

    let mut version: Option<u32> = None;
    let mut materials: Vec<ThreeDsMaterial> = Vec::new();
    let mut objects: Vec<ThreeDsObject> = Vec::new();
    let mut has_keyframer = false;
    let mut report = ImportReport::default();

    for chunk in &root_chunks {
        match chunk.id {
            VERSION_CHUNK => {
                if chunk.data.len() >= 4 {
                    version = Some(u32::from_le_bytes([chunk.data[0], chunk.data[1], chunk.data[2], chunk.data[3]]));
                }
            }
            EDITOR_CHUNK => {
                parse_editor(chunk.data, &mut materials, &mut objects, &mut report)?;
            }
            KEYFRAMER_CHUNK => has_keyframer = true,
            _ => {}
        }
    }
    if version.is_none() {
        report.warnings.push("3ds: file declares no version chunk".into());
    }
    if has_keyframer {
        report.warnings.push("3ds: keyframer animation chunks are present but animation is not imported".into());
    }
    if objects.is_empty() {
        return Err(Error::invalid_input("3ds: scene contains no object chunks with mesh geometry"));
    }
    if let Some(version) = version {
        if version != 3 && version != 4 {
            report.warnings.push(format!("3ds: version {version} is outside the tested 3 and 4 range"));
        }
    }

    let map = resource_map(root, resources);
    let mut document = MeshDocument::new();
    let materials_active = !materials.is_empty() || objects.iter().any(|object| !object.groups.is_empty());
    let mut material_slots: BTreeMap<String, u16> = BTreeMap::new();
    let mut fallback_slot: Option<u16> = None;
    if materials_active {
        let fallback = add_static_material(
            &mut document,
            &mut report,
            &map,
            &StaticMaterialSpec { name: "3ds_default", base_linear: [0.72, 0.72, 0.72, 1.0], roughness: 0.75, double_sided: true, texture_uri: None },
        )?;
        fallback_slot = Some(fallback);
        for material in &materials {
            let linear = srgb_rgba_to_linear(material.diffuse, 1.0 - material.transparency.clamp(0.0, 1.0));
            let roughness = match material.shininess {
                Some(shininess) => (1.0 - (shininess.clamp(0.0, 100.0) / 100.0) * 0.9).clamp(0.04, 1.0),
                None => 0.75,
            };
            let slot = add_static_material(
                &mut document,
                &mut report,
                &map,
                &StaticMaterialSpec {
                    name: &material.name,
                    base_linear: linear,
                    roughness,
                    double_sided: true,
                    texture_uri: material.texture.as_deref(),
                },
            )?;
            material_slots.insert(material.name.to_ascii_lowercase(), slot);
        }
    }

    let mut used_definitions: BTreeSet<String> = BTreeSet::new();
    let mut used_objects: BTreeSet<String> = BTreeSet::new();
    let mut missing_material_reports: BTreeSet<String> = BTreeSet::new();
    let mut skipped_objects = 0usize;
    let mut skipped_faces = 0usize;

    for (object_index, object) in objects.iter().enumerate() {
        let label = if object.name.trim().is_empty() { format!("object_{object_index}") } else { object.name.trim().to_string() };
        if object.vertices.is_empty() || object.faces.is_empty() {
            skipped_objects += 1;
            report.warnings.push(format!("3ds: object `{label}` has no vertices or faces and was skipped"));
            continue;
        }
        let deterministic_skips_before = skipped_faces;
        let mut mesh = Mesh::new();
        let matrix = object.matrix.unwrap_or([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]);
        let flip_winding = linear_determinant(&matrix) < 0.0;
        let mut vertex_ids: Vec<VertexId> = Vec::with_capacity(object.vertices.len());
        for vertex in &object.vertices {
            if !vertex.iter().all(|value| value.is_finite()) {
                return Err(Error::invalid_input(format!("3ds: object `{label}` contains a non-finite vertex")));
            }
            vertex_ids.push(mesh.add_vertex(apply_local_matrix(&matrix, *vertex)));
        }

        let mut face_materials: Vec<Option<&str>> = vec![None; object.faces.len()];
        for (material_name, face_indices) in &object.groups {
            for face_index in face_indices {
                if let Some(slot) = face_materials.get_mut(*face_index as usize) {
                    if slot.is_none() {
                        *slot = Some(material_name.as_str());
                    }
                }
            }
        }

        let mapping: Option<&[[f32; 2]]> = object.mapping.as_deref().filter(|mapping| mapping.len() == object.vertices.len());
        if object.mapping.is_some() && mapping.is_none() {
            report.warnings.push(format!("3ds: object `{label}` mapping coordinate count does not match its vertex count; UVs were skipped"));
        }
        let mut uv_samples: Vec<CornerUv> = Vec::new();
        for (face_index, indices) in object.faces.iter().enumerate() {
            let raw = [indices[0], indices[2], indices[1]];
            let order = if flip_winding { [raw[1], raw[2], raw[0]] } else { raw };
            if order.iter().any(|index| *index as usize >= vertex_ids.len()) {
                if strict {
                    return Err(Error::invalid_input(format!("3ds: object `{label}` face {face_index} references a missing vertex")));
                }
                skipped_faces += 1;
                continue;
            }
            let triangle = [vertex_ids[order[0] as usize], vertex_ids[order[1] as usize], vertex_ids[order[2] as usize]];
            if triangle[0] == triangle[1] || triangle[1] == triangle[2] || triangle[0] == triangle[2] {
                skipped_faces += 1;
                if strict {
                    return Err(Error::invalid_input(format!("3ds: object `{label}` face {face_index} is degenerate")));
                }
                continue;
            }
            let face = mesh.add_face(&triangle).map_err(|error| Error::invalid_input(format!("3ds: object `{label}`: {}", error.message)))?;
            if materials_active {
                let slot = match face_materials[face_index] {
                    Some(name) => match material_slots.get(&name.to_ascii_lowercase()) {
                        Some(slot) => *slot,
                        None => {
                            if missing_material_reports.insert(name.to_ascii_lowercase()) {
                                report.warnings.push(format!("3ds: material `{name}` is referenced but not declared; fallback material used"));
                            }
                            fallback_slot.unwrap_or(0)
                        }
                    },
                    None => fallback_slot.unwrap_or(0),
                };
                mesh.set_material(face, slot)?;
            }
            if let Some(mapping) = mapping {
                for (corner, vertex_index) in order.iter().enumerate() {
                    let [u, v] = mapping[*vertex_index as usize];
                    if u.is_finite() && v.is_finite() {
                        // 3DS mapping coordinates share the document's bottom-left origin; pass them through.
                        uv_samples.push(CornerUv { face, corner: corner as u32, uv: [u, v] });
                    }
                }
            }
        }
        if skipped_faces - deterministic_skips_before > 0 {
            report.warnings.push(format!("3ds: object `{label}` skipped {} degenerate face(s)", skipped_faces - deterministic_skips_before));
        }
        if mesh.face_count() == 0 {
            skipped_objects += 1;
            report.warnings.push(format!("3ds: object `{label}` had no renderable faces and was skipped"));
            continue;
        }
        mesh.set_corner_uvs(&uv_samples)?;
        report.uv_corners += uv_samples.len();
        let definition_name = dedupe_name(&label, &used_definitions);
        used_definitions.insert(definition_name.clone());
        let object_name = dedupe_name(&label, &used_objects);
        used_objects.insert(object_name.clone());
        let definition = document.add_definition(&definition_name, mesh)?;
        document.add_object(&object_name, definition, Affine3::IDENTITY)?;
    }

    if document.objects().is_empty() {
        return Err(Error::invalid_input("3ds: scene has no renderable mesh objects"));
    }
    if skipped_objects > 0 {
        report.warnings.push(format!("3ds: skipped {skipped_objects} object(s) without renderable faces"));
    }
    report.definitions = document.definitions().len();
    report.objects = document.objects().len();
    report.materials = document.materials().len();
    report.vertices = document.definitions().iter().map(|entry| entry.mesh.vertices().count()).sum();
    report.faces = document.definitions().iter().map(|entry| entry.mesh.face_count()).sum();
    report.textures = document.textures().len();
    Ok((document, report))
}

fn parse_editor(data: &[u8], materials: &mut Vec<ThreeDsMaterial>, objects: &mut Vec<ThreeDsObject>, report: &mut ImportReport) -> Result<(), Error> {
    let chunks = read_chunks(data).map_err(|message| Error::invalid_input(format!("3ds: editor data: {message}")))?;
    for chunk in chunks {
        match chunk.id {
            MATERIAL_CHUNK => materials.push(parse_material(chunk.data)?),
            OBJECT_CHUNK => objects.push(parse_object(chunk.data)?),
            0x0100 | 0x0140 | 0x1420 | 0x0030 | 0x0031 | 0x0032 => {}
            _ => {
                let _ = report;
            }
        }
    }
    Ok(())
}

fn parse_material(data: &[u8]) -> Result<ThreeDsMaterial, Error> {
    let chunks = read_chunks(data).map_err(|message| Error::invalid_input(format!("3ds: material: {message}")))?;
    let mut material = ThreeDsMaterial { diffuse: [0.8, 0.8, 0.8], ..Default::default() };
    for chunk in &chunks {
        match chunk.id {
            MATERIAL_NAME_CHUNK => {
                material.name = read_cstring(chunk.data).map(|(name, _)| name.trim().to_string()).unwrap_or_default();
            }
            MATERIAL_DIFFUSE_CHUNK => {
                if let Some(color) = parse_color(chunk.data) {
                    material.diffuse = color;
                }
            }
            MATERIAL_TRANSPARENCY_CHUNK => {
                if let Some(percent) = parse_percent(chunk.data) {
                    material.transparency = (percent / 100.0).clamp(0.0, 1.0);
                }
            }
            MATERIAL_SHININESS_CHUNK => {
                material.shininess = parse_percent(chunk.data);
            }
            MATERIAL_TEXTURE_CHUNK => {
                if let Some(name) = find_string_chunk(chunk.data, MATERIAL_TEXTURE_FILENAME_CHUNK) {
                    material.texture = Some(name);
                }
            }
            _ => {}
        }
    }
    if material.name.is_empty() {
        material.name = "material".into();
    }
    Ok(material)
}

fn find_string_chunk(data: &[u8], wanted: u16) -> Option<String> {
    let chunks = read_chunks(data).ok()?;
    for chunk in chunks {
        if chunk.id == wanted {
            if let Ok((text, _)) = read_cstring(chunk.data) {
                let text = text.trim().trim_matches('\0').to_string();
                if !text.is_empty() {
                    return Some(text);
                }
            }
        }
        if let Some(found) = find_string_chunk(chunk.data, wanted) {
            return Some(found);
        }
    }
    None
}

fn parse_color(data: &[u8]) -> Option<[f32; 3]> {
    if let Ok(chunks) = read_chunks(data) {
        for chunk in chunks {
            if chunk.id == COLOR_FLOAT_CHUNK && chunk.data.len() >= 12 {
                let mut offset = 0;
                let r = read_f32(chunk.data, &mut offset).ok()?;
                let g = read_f32(chunk.data, &mut offset).ok()?;
                let b = read_f32(chunk.data, &mut offset).ok()?;
                return Some([r, g, b]);
            }
            if chunk.id == COLOR_BYTES_CHUNK && chunk.data.len() >= 3 {
                // The 24-bit colour chunk stores blue, green, red.
                return Some([chunk.data[2] as f32 / 255.0, chunk.data[1] as f32 / 255.0, chunk.data[0] as f32 / 255.0]);
            }
        }
    }
    if data.len() >= 12 {
        let mut offset = 0;
        let r = read_f32(data, &mut offset).ok()?;
        let g = read_f32(data, &mut offset).ok()?;
        let b = read_f32(data, &mut offset).ok()?;
        return Some([r, g, b]);
    }
    if data.len() == 3 {
        return Some([data[2] as f32 / 255.0, data[1] as f32 / 255.0, data[0] as f32 / 255.0]);
    }
    None
}

fn parse_percent(data: &[u8]) -> Option<f32> {
    if let Ok(chunks) = read_chunks(data) {
        for chunk in chunks {
            match chunk.id {
                PERCENT_INT16_CHUNK if chunk.data.len() >= 2 => return Some(i16::from_le_bytes([chunk.data[0], chunk.data[1]]) as f32),
                PERCENT_INT32_CHUNK if chunk.data.len() >= 4 => {
                    return Some(i32::from_le_bytes([chunk.data[0], chunk.data[1], chunk.data[2], chunk.data[3]]) as f32);
                }
                PERCENT_FLOAT_CHUNK if chunk.data.len() >= 4 => {
                    return Some(f32::from_le_bytes([chunk.data[0], chunk.data[1], chunk.data[2], chunk.data[3]]));
                }
                _ => {}
            }
        }
    }
    if data.len() >= 2 {
        return Some(i16::from_le_bytes([data[0], data[1]]) as f32);
    }
    None
}

fn parse_object(data: &[u8]) -> Result<ThreeDsObject, Error> {
    let (name, rest) = read_cstring(data).map_err(|message| Error::invalid_input(format!("3ds: object name: {message}")))?;
    let mut object = ThreeDsObject { name, ..Default::default() };
    let chunks = read_chunks(rest).map_err(|message| Error::invalid_input(format!("3ds: object `{}`: {message}", object.name)))?;
    for chunk in chunks {
        if chunk.id == TRIMESH_CHUNK {
            parse_trimesh(chunk.data, &mut object)?;
        }
    }
    Ok(object)
}

fn parse_trimesh(data: &[u8], object: &mut ThreeDsObject) -> Result<(), Error> {
    let chunks = read_chunks(data).map_err(|message| Error::invalid_input(format!("3ds: object `{}` trimesh: {message}", object.name)))?;
    for chunk in chunks {
        match chunk.id {
            VERTICES_CHUNK => {
                let mut offset = 0usize;
                let count = read_u16(chunk.data, &mut offset).map_err(|message| Error::invalid_input(format!("3ds: vertices: {message}")))? as usize;
                let mut vertices = Vec::with_capacity(count);
                for _ in 0..count {
                    let x = read_f32(chunk.data, &mut offset).map_err(|message| Error::invalid_input(format!("3ds: vertices: {message}")))?;
                    let y = read_f32(chunk.data, &mut offset).map_err(|message| Error::invalid_input(format!("3ds: vertices: {message}")))?;
                    let z = read_f32(chunk.data, &mut offset).map_err(|message| Error::invalid_input(format!("3ds: vertices: {message}")))?;
                    vertices.push([x, y, z]);
                }
                object.vertices = vertices;
            }
            FACES_CHUNK => {
                let mut offset = 0usize;
                let count = read_u16(chunk.data, &mut offset).map_err(|message| Error::invalid_input(format!("3ds: faces: {message}")))? as usize;
                let mut faces = Vec::with_capacity(count);
                for _ in 0..count {
                    let a = read_u16(chunk.data, &mut offset).map_err(|message| Error::invalid_input(format!("3ds: faces: {message}")))?;
                    let b = read_u16(chunk.data, &mut offset).map_err(|message| Error::invalid_input(format!("3ds: faces: {message}")))?;
                    let c = read_u16(chunk.data, &mut offset).map_err(|message| Error::invalid_input(format!("3ds: faces: {message}")))?;
                    let _flags = read_u16(chunk.data, &mut offset).map_err(|message| Error::invalid_input(format!("3ds: faces: {message}")))?;
                    faces.push([a, b, c]);
                }
                object.faces = faces;
                if offset < chunk.data.len() {
                    let nested = read_chunks(&chunk.data[offset..]).map_err(|message| Error::invalid_input(format!("3ds: faces nested: {message}")))?;
                    for child in nested {
                        apply_face_child(child, object)?;
                    }
                }
            }
            FACE_MATERIAL_CHUNK => apply_face_child(chunk, object)?,
            MAPPING_CHUNK => {
                let mut offset = 0usize;
                let count = read_u16(chunk.data, &mut offset).map_err(|message| Error::invalid_input(format!("3ds: mapping: {message}")))? as usize;
                let mut mapping = Vec::with_capacity(count);
                for _ in 0..count {
                    let u = read_f32(chunk.data, &mut offset).map_err(|message| Error::invalid_input(format!("3ds: mapping: {message}")))?;
                    let v = read_f32(chunk.data, &mut offset).map_err(|message| Error::invalid_input(format!("3ds: mapping: {message}")))?;
                    mapping.push([u, v]);
                }
                object.mapping = Some(mapping);
            }
            LOCAL_MATRIX_CHUNK => {
                if chunk.data.len() < 48 {
                    return Err(Error::invalid_input(format!("3ds: object `{}` local matrix is truncated", object.name)));
                }
                let mut offset = 0usize;
                let mut matrix = [0.0f32; 12];
                for value in &mut matrix {
                    *value = read_f32(chunk.data, &mut offset).map_err(|message| Error::invalid_input(format!("3ds: matrix: {message}")))?;
                }
                object.matrix = Some(matrix);
            }
            _ => {}
        }
    }
    Ok(())
}

fn apply_face_child(chunk: Chunk<'_>, object: &mut ThreeDsObject) -> Result<(), Error> {
    match chunk.id {
        FACE_MATERIAL_CHUNK => {
            let (name, rest) = read_cstring(chunk.data).map_err(|message| Error::invalid_input(format!("3ds: face material: {message}")))?;
            if rest.len() < 2 {
                return Err(Error::invalid_input("3ds: face material list is truncated"));
            }
            let count = u16::from_le_bytes([rest[0], rest[1]]) as usize;
            if rest.len() < 2 + count * 2 {
                return Err(Error::invalid_input(format!("3ds: face material `{name}` list is truncated")));
            }
            let mut indices = Vec::with_capacity(count);
            for index in 0..count {
                let base = 2 + index * 2;
                indices.push(u16::from_le_bytes([rest[base], rest[base + 1]]));
            }
            object.groups.push((name, indices));
        }
        _ => {}
    }
    Ok(())
}

fn apply_local_matrix(matrix: &[f32; 12], vertex: [f32; 3]) -> [f32; 3] {
    let result = [
        matrix[0] * vertex[0] + matrix[3] * vertex[1] + matrix[6] * vertex[2] + matrix[9],
        matrix[1] * vertex[0] + matrix[4] * vertex[1] + matrix[7] * vertex[2] + matrix[10],
        matrix[2] * vertex[0] + matrix[5] * vertex[1] + matrix[8] * vertex[2] + matrix[11],
    ];
    // Keep authored units; only coerce negative zero so bounds stay tidy.
    [result[0] + 0.0, result[1] + 0.0, result[2] + 0.0]
}

fn linear_determinant(matrix: &[f32; 12]) -> f32 {
    matrix[0] * (matrix[4] * matrix[8] - matrix[7] * matrix[5])
        - matrix[3] * (matrix[1] * matrix[8] - matrix[7] * matrix[2])
        + matrix[6] * (matrix[1] * matrix[5] - matrix[4] * matrix[2])
}