//! Native Quake III Arena BSP (`IBSP` version 46, `.q3bsp`/`.bsp`) importer.
//!
//! Reads the header/lump directory and the static map geometry: texture names
//! (lump 1), vertexes (lump 10), meshverts (lump 11) and polygon/mesh faces
//! (lump 13). Polygon and mesh faces are triangulated through their meshvert
//! offsets; each face becomes one static object with its texture resolved
//! through the ordinary resource map (shader-name basename plus common image
//! extensions, as for Quake MD5/MDL). Quake's right-handed Z-up coordinates
//! are converted to document Y-up with `(x, y, z) -> (x, z, -y)` and its
//! upper-left texture coordinates are flipped to document V. Biquadratic
//! Bezier patches (face type 2), billboards (type 4), lightmaps, shader
//! `tcMod` programs, entities, collision brushes and visibility data are not
//! mapped.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use geometry::Affine3;
use media_mesh::{CornerUv, ImportReport, Mesh, MeshDocument, VertexId};
use media_types::Error;

use crate::static_util::{
    StaticMaterialSpec, add_static_material, dedupe_name, resolve_texture_png, resource_map,
};

const HEADER_BYTES: usize = 8 + 17 * 8;
const TEXTURE_BYTES: usize = 72;
const VERTEX_BYTES: usize = 44;
const MESHVVERT_BYTES: usize = 4;
const FACE_BYTES: usize = 104;
const LUMP_TEXTURES: usize = 1;
const LUMP_VERTEXES: usize = 10;
const LUMP_MESHVERTS: usize = 11;
const LUMP_FACES: usize = 13;

struct Texture {
    name: String,
}

struct Vertex {
    position: [f32; 3],
    uv: [f32; 2],
}

struct Face {
    texture: i32,
    kind: i32,
    first_vertex: i32,
    vertex_count: i32,
    first_meshvert: i32,
    meshvert_count: i32,
}

fn read_i32(bytes: &[u8], offset: usize, context: &str) -> Result<i32, Error> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| Error::invalid_input(format!("q3bsp: truncated {context}")))?;
    Ok(i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_f32(bytes: &[u8], offset: usize, context: &str) -> Result<f32, Error> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| Error::invalid_input(format!("q3bsp: truncated {context}")))?;
    let value = f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]);
    if !value.is_finite() {
        return Err(Error::invalid_input(format!("q3bsp: {context} contains a non-finite float")));
    }
    Ok(value)
}

fn lump<'a>(file: &'a [u8], directory: &[(usize, usize)], index: usize, what: &str) -> Result<&'a [u8], Error> {
    let (offset, length) = directory[index];
    if offset > file.len() || length > file.len() - offset {
        return Err(Error::invalid_input(format!("q3bsp: {what} lump is outside the file bounds")));
    }
    Ok(&file[offset..offset + length])
}

fn parse_textures(lump_bytes: &[u8]) -> Result<Vec<Texture>, Error> {
    if lump_bytes.len() % TEXTURE_BYTES != 0 {
        return Err(Error::invalid_input(format!(
            "q3bsp: texture lump length {} is not a multiple of {TEXTURE_BYTES}",
            lump_bytes.len()
        )));
    }
    let mut textures = Vec::with_capacity(lump_bytes.len() / TEXTURE_BYTES);
    for record in lump_bytes.chunks_exact(TEXTURE_BYTES) {
        let raw = &record[..64];
        let end = raw.iter().position(|&byte| byte == 0).unwrap_or(raw.len());
        let name = String::from_utf8_lossy(&raw[..end]).trim().to_string();
        textures.push(Texture { name });
    }
    Ok(textures)
}

fn parse_vertices(lump_bytes: &[u8]) -> Result<Vec<Vertex>, Error> {
    if lump_bytes.len() % VERTEX_BYTES != 0 {
        return Err(Error::invalid_input(format!(
            "q3bsp: vertex lump length {} is not a multiple of {VERTEX_BYTES}",
            lump_bytes.len()
        )));
    }
    let mut vertices = Vec::with_capacity(lump_bytes.len() / VERTEX_BYTES);
    for (index, record) in lump_bytes.chunks_exact(VERTEX_BYTES).enumerate() {
        let context = format!("vertex {index}");
        let position = [
            read_f32(record, 0, &context)?,
            read_f32(record, 4, &context)?,
            read_f32(record, 8, &context)?,
        ];
        let uv = [read_f32(record, 12, &context)?, read_f32(record, 16, &context)?];
        vertices.push(Vertex { position, uv });
    }
    Ok(vertices)
}

fn parse_meshverts(lump_bytes: &[u8]) -> Result<Vec<i32>, Error> {
    if lump_bytes.len() % MESHVVERT_BYTES != 0 {
        return Err(Error::invalid_input(format!(
            "q3bsp: meshvert lump length {} is not a multiple of {MESHVVERT_BYTES}",
            lump_bytes.len()
        )));
    }
    let mut offsets = Vec::with_capacity(lump_bytes.len() / MESHVVERT_BYTES);
    for (index, record) in lump_bytes.chunks_exact(MESHVVERT_BYTES).enumerate() {
        offsets.push(read_i32(record, 0, &format!("meshvert {index}"))?);
    }
    Ok(offsets)
}

fn parse_faces(lump_bytes: &[u8]) -> Result<Vec<Face>, Error> {
    if lump_bytes.len() % FACE_BYTES != 0 {
        return Err(Error::invalid_input(format!(
            "q3bsp: face lump length {} is not a multiple of {FACE_BYTES}",
            lump_bytes.len()
        )));
    }
    let mut faces = Vec::with_capacity(lump_bytes.len() / FACE_BYTES);
    for (index, record) in lump_bytes.chunks_exact(FACE_BYTES).enumerate() {
        let context = format!("face {index}");
        faces.push(Face {
            texture: read_i32(record, 0, &context)?,
            kind: read_i32(record, 8, &context)?,
            first_vertex: read_i32(record, 12, &context)?,
            vertex_count: read_i32(record, 16, &context)?,
            first_meshvert: read_i32(record, 20, &context)?,
            meshvert_count: read_i32(record, 24, &context)?,
        });
    }
    Ok(faces)
}

fn texture_label(raw: &str, index: i32) -> String {
    let base = raw.rsplit('/').next().unwrap_or(raw);
    let stem = base.rsplit_once('.').map(|(head, _)| head).unwrap_or(base);
    if stem.trim().is_empty() {
        format!("q3bsp_texture_{index}")
    } else {
        format!("q3bsp_{stem}")
    }
}

fn resolve_q3_texture(raw: &str, resources: &BTreeMap<String, Vec<u8>>) -> Option<(String, Vec<u8>)> {
    let mut candidates = vec![raw.to_string()];
    if !raw.contains('.') {
        for extension in ["png", "jpg", "jpeg", "tga", "bmp"] {
            candidates.push(format!("{raw}.{extension}"));
        }
    }
    for candidate in candidates {
        if let Some(png) = resolve_texture_png(&candidate, resources) {
            return Some((candidate, png));
        }
    }
    None
}

struct Context {
    document: MeshDocument,
    report: ImportReport,
    material_cache: BTreeMap<i32, u16>,
    material_counter: usize,
    used_definitions: BTreeSet<String>,
    used_objects: BTreeSet<String>,
    emitted_faces: usize,
    uv_corners: usize,
}

impl Context {
    fn texture_slot(
        &mut self,
        texture_index: i32,
        textures: &[Texture],
        resources: &BTreeMap<String, Vec<u8>>,
        strict: bool,
    ) -> Result<u16, Error> {
        if let Some(slot) = self.material_cache.get(&texture_index) {
            return Ok(*slot);
        }
        let raw = if texture_index < 0 {
            String::new()
        } else {
            let index = texture_index as usize;
            if index >= textures.len() {
                if strict {
                    return Err(Error::invalid_input(format!(
                        "q3bsp: face references texture index {texture_index}, but the texture lump has {} record(s)",
                        textures.len()
                    )));
                }
                self.report.warnings.push(format!(
                    "q3bsp: face references texture index {texture_index}, but the texture lump has {} record(s)",
                    textures.len()
                ));
                String::new()
            } else {
                textures[index].name.clone()
            }
        };
        let resolved = if raw.is_empty() { None } else { resolve_q3_texture(&raw, resources) };
        if strict && !raw.is_empty() {
            if resolved.is_none() {
                return Err(Error::invalid_input(format!(
                    "q3bsp: texture `{raw}` could not be resolved or decoded"
                )));
            }
        }
        self.material_counter += 1;
        let label = if raw.is_empty() {
            format!("q3bsp_material_{}", self.material_counter)
        } else {
            texture_label(&raw, texture_index)
        };
        let texture_uri = resolved.as_ref().map(|(candidate, _)| candidate.clone()).unwrap_or(raw.clone());
        let slot = add_static_material(
            &mut self.document,
            &mut self.report,
            resources,
            &StaticMaterialSpec {
                name: &label,
                base_linear: [1.0, 1.0, 1.0, 1.0],
                roughness: 0.75,
                double_sided: true,
                texture_uri: if raw.is_empty() { None } else { Some(texture_uri.as_str()) },
            },
        )?;
        self.material_cache.insert(texture_index, slot);
        Ok(slot)
    }
}

/// Imports one Quake III BSP v46 map into a fresh project.
pub(crate) fn import_q3bsp_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    if bytes.len() < HEADER_BYTES {
        return Err(Error::invalid_input(format!(
            "q3bsp: file is {} byte(s), shorter than the {HEADER_BYTES}-byte IBSP header",
            bytes.len()
        )));
    }
    if &bytes[..4] != b"IBSP" {
        return Err(Error::invalid_input("q3bsp: expected the `IBSP` magic header"));
    }
    let version = read_i32(bytes, 4, "header version")?;
    if version != 46 {
        return Err(Error::invalid_input(format!(
            "q3bsp: unsupported IBSP version {version} (only Quake III Arena version 46 is supported)"
        )));
    }
    let mut directory = Vec::with_capacity(17);
    for index in 0..17 {
        let offset = read_i32(bytes, 8 + index * 8, "lump directory")?;
        let length = read_i32(bytes, 8 + index * 8 + 4, "lump directory")?;
        if offset < 0 || length < 0 {
            return Err(Error::invalid_input(format!("q3bsp: lump {index} has a negative offset or length")));
        }
        directory.push((offset as usize, length as usize));
    }
    let texture_lump = lump(bytes, &directory, LUMP_TEXTURES, "textures")?;
    let vertex_lump = lump(bytes, &directory, LUMP_VERTEXES, "vertexes")?;
    let meshvert_lump = lump(bytes, &directory, LUMP_MESHVERTS, "meshverts")?;
    let face_lump = lump(bytes, &directory, LUMP_FACES, "faces")?;
    let textures = parse_textures(texture_lump)?;
    let vertices = parse_vertices(vertex_lump)?;
    let meshverts = parse_meshverts(meshvert_lump)?;
    let faces = parse_faces(face_lump)?;
    if faces.is_empty() || vertices.is_empty() {
        return Err(Error::invalid_input("q3bsp: map contains no vertexes or faces"));
    }
    let map = resource_map(root, resources);
    let mut context = Context {
        document: MeshDocument::new(),
        report: ImportReport::default(),
        material_cache: BTreeMap::new(),
        material_counter: 0,
        used_definitions: BTreeSet::new(),
        used_objects: BTreeSet::new(),
        emitted_faces: 0,
        uv_corners: 0,
    };

    for (face_index, face) in faces.iter().enumerate() {
        if face.kind != 1 && face.kind != 3 {
            if face.kind == 2 {
                context.report.warnings.push(format!(
                    "q3bsp: face {face_index} is a biquadratic Bezier patch and was skipped"
                ));
            } else if face.kind == 4 {
                context.report.warnings.push(format!("q3bsp: face {face_index} is a billboard and was skipped"));
            } else if strict {
                return Err(Error::invalid_input(format!(
                    "q3bsp: face {face_index} has unsupported face type {}",
                    face.kind
                )));
            } else {
                context.report.warnings.push(format!(
                    "q3bsp: face {face_index} has unsupported face type {} and was skipped",
                    face.kind
                ));
            }
            continue;
        }
        if face.first_vertex < 0 || face.vertex_count < 0 {
            return Err(Error::invalid_input(format!(
                "q3bsp: face {face_index} has a negative vertex range"
            )));
        }
        let first_vertex = face.first_vertex as usize;
        let vertex_count = face.vertex_count as usize;
        if first_vertex > vertices.len() || vertex_count > vertices.len() - first_vertex {
            return Err(Error::invalid_input(format!(
                "q3bsp: face {face_index} vertex range is outside the vertex lump"
            )));
        }
        if face.meshvert_count < 0 || face.first_meshvert < 0 {
            return Err(Error::invalid_input(format!(
                "q3bsp: face {face_index} has a negative meshvert range"
            )));
        }
        let first_meshvert = face.first_meshvert as usize;
        let meshvert_count = face.meshvert_count as usize;
        if first_meshvert > meshverts.len() || meshvert_count > meshverts.len() - first_meshvert {
            return Err(Error::invalid_input(format!(
                "q3bsp: face {face_index} meshvert range is outside the meshvert lump"
            )));
        }
        let mut triangle_offsets: Vec<[i32; 3]> = Vec::new();
        if meshvert_count >= 3 {
            if meshvert_count % 3 != 0 {
                if strict {
                    return Err(Error::invalid_input(format!(
                        "q3bsp: face {face_index} meshvert count {meshvert_count} is not a multiple of three"
                    )));
                }
                context.report.warnings.push(format!(
                    "q3bsp: face {face_index} meshvert count {meshvert_count} is not a multiple of three; trailing offsets were ignored"
                ));
            }
            for triple in meshverts[first_meshvert..first_meshvert + meshvert_count - (meshvert_count % 3)]
                .chunks_exact(3)
            {
                triangle_offsets.push([triple[0], triple[1], triple[2]]);
            }
        } else if face.kind == 1 && vertex_count >= 3 {
            for corner in 1..vertex_count - 1 {
                triangle_offsets.push([0, corner as i32, (corner + 1) as i32]);
            }
            if strict {
                return Err(Error::invalid_input(format!(
                    "q3bsp: polygon face {face_index} has no meshvert triangulation"
                )));
            }
            context.report.warnings.push(format!(
                "q3bsp: polygon face {face_index} had no meshverts and was fan-triangulated"
            ));
        } else {
            if strict {
                return Err(Error::invalid_input(format!(
                    "q3bsp: face {face_index} has no usable triangle meshverts"
                )));
            }
            context.report.warnings.push(format!("q3bsp: face {face_index} has no triangle meshverts and was skipped"));
            continue;
        }
        let slot = context.texture_slot(face.texture, &textures, &map, strict)?;
        let label = if face.texture >= 0 && (face.texture as usize) < textures.len() {
            let name = &textures[face.texture as usize].name;
            if name.is_empty() {
                format!("q3bsp_face_{face_index}")
            } else {
                format!("{}_face_{face_index}", texture_label(name, face.texture))
            }
        } else {
            format!("q3bsp_face_{face_index}")
        };
        let mut draft = Mesh::new();
        let mut vertex_map: BTreeMap<i32, VertexId> = BTreeMap::new();
        let mut uvs: Vec<CornerUv> = Vec::new();
        let mut emitted = 0usize;
        for triangle in &triangle_offsets {
            let mut ids = [VertexId(0); 3];
            let mut corner_uvs = [None; 3];
            for (corner, &offset) in triangle.iter().enumerate() {
                if offset < 0 || offset as usize >= vertex_count {
                    return Err(Error::invalid_input(format!(
                        "q3bsp: face {face_index} meshvert offset {offset} is outside its {vertex_count}-vertex range"
                    )));
                }
                let source_index = first_vertex + offset as usize;
                let source = &vertices[source_index];
                let id = if let Some(existing) = vertex_map.get(&(offset as i32)) {
                    *existing
                } else {
                    // Quake's right-handed Z-up space -> document Y-up. This is
                    // a proper rotation, so source CCW winding is preserved.
                    let position = [source.position[0], source.position[2], -source.position[1]];
                    let id = draft.add_vertex(position);
                    vertex_map.insert(offset, id);
                    id
                };
                ids[corner] = id;
                let uv = [source.uv[0], 1.0 - source.uv[1]];
                if uv.iter().all(|value| value.is_finite()) {
                    corner_uvs[corner] = Some(uv);
                } else if strict {
                    return Err(Error::invalid_input(format!("q3bsp: face {face_index} has a non-finite UV")));
                }
            }
            if ids[0] == ids[1] || ids[1] == ids[2] || ids[0] == ids[2] {
                if strict {
                    return Err(Error::invalid_input(format!("q3bsp: face {face_index} has a degenerate triangle")));
                }
                context.report.warnings.push(format!("q3bsp: face {face_index} skipped a degenerate triangle"));
                continue;
            }
            let output_face = draft
                .add_face(&ids)
                .map_err(|error| Error::invalid_input(format!("q3bsp: face {face_index}: {}", error.message)))?;
            draft.set_material(output_face, slot)?;
            for (corner, uv) in corner_uvs.iter().enumerate() {
                if let Some(uv) = uv {
                    uvs.push(CornerUv { face: output_face, corner: corner as u32, uv: *uv });
                }
            }
            emitted += 1;
        }
        if emitted == 0 {
            context.report.warnings.push(format!("q3bsp: face {face_index} has no renderable triangles and was skipped"));
            continue;
        }
        if !uvs.is_empty() {
            draft.set_corner_uvs(&uvs)?;
        }
        context.uv_corners += uvs.len();
        context.emitted_faces += emitted;
        let definition_name = dedupe_name(&label, &context.used_definitions);
        context.used_definitions.insert(definition_name.clone());
        let object_name = dedupe_name(&label, &context.used_objects);
        context.used_objects.insert(object_name.clone());
        let definition = context.document.add_definition(&definition_name, draft)?;
        context.document.add_object(&object_name, definition, Affine3::IDENTITY)?;
    }
    if context.document.objects().is_empty() {
        return Err(Error::invalid_input("q3bsp: map has no renderable polygon or mesh faces"));
    }
    let document = context.document;
    let mut report = context.report;
    report.definitions = document.definitions().len();
    report.objects = document.objects().len();
    report.materials = document.materials().len();
    report.vertices = document.definitions().iter().map(|entry| entry.mesh.vertices().count()).sum();
    report.faces = context.emitted_faces;
    report.uv_corners = context.uv_corners;
    report.textures = document.textures().len();
    Ok((document, report))
}