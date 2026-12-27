//! Native Quake II BSP (`IBSP` version 38, `.bsp`) importer.
//!
//! Reads the 19-entry lump directory and the static map geometry: vertices
//! (lump 2), texture projection info (lump 5), faces (lump 6), edges (lump 11)
//! and face surfedges (lump 12). Each polygon face is triangulated as a fan and
//! becomes one static object; texture names resolve through the ordinary
//! resource map (texture-name basename plus common image extensions, as for
//! Quake III BSP). Quake's right-handed Z-up space is converted to document
//! Y-up with `(x, y, z) -> (x, z, -y)` and planar texture coordinates are
//! scaled by the resolved image size with Quake's upper-left V origin flipped
//! into document UV space. BSP trees, PVS/vis data, lightmaps, paletted `.wal`
//! decoding, entities, brushes and collision hulls are not mapped.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use geometry::Affine3;
use media_mesh::{CornerUv, ImportReport, Mesh, MeshDocument, VertexId};
use media_types::Error;

use crate::static_util::{
    StaticMaterialSpec, add_static_material, dedupe_name, resolve_texture_png, resource_map,
};

const HEADER_BYTES: usize = 8 + 19 * 8;
const VERTEX_BYTES: usize = 12;
const TEXINFO_BYTES: usize = 76;
const FACE_BYTES: usize = 20;
const EDGE_BYTES: usize = 4;
const SURFEDGE_BYTES: usize = 4;
const LUMP_VERTEXES: usize = 2;
const LUMP_TEXINFO: usize = 5;
const LUMP_FACES: usize = 6;
const LUMP_EDGES: usize = 11;
const LUMP_SURFEDGES: usize = 12;

struct Texinfo {
    u_axis: [f32; 3],
    u_offset: f32,
    v_axis: [f32; 3],
    v_offset: f32,
    texture: String,
}

struct Face {
    first_edge: u32,
    num_edges: u16,
    texture_info: u16,
}

fn read_u16(bytes: &[u8], offset: usize, context: &str) -> Result<u16, Error> {
    let slice = bytes
        .get(offset..offset + 2)
        .ok_or_else(|| Error::invalid_input(format!("q2bsp: truncated {context}")))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_i32(bytes: &[u8], offset: usize, context: &str) -> Result<i32, Error> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| Error::invalid_input(format!("q2bsp: truncated {context}")))?;
    Ok(i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u32(bytes: &[u8], offset: usize, context: &str) -> Result<u32, Error> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| Error::invalid_input(format!("q2bsp: truncated {context}")))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_f32(bytes: &[u8], offset: usize, context: &str) -> Result<f32, Error> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| Error::invalid_input(format!("q2bsp: truncated {context}")))?;
    let value = f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]);
    if !value.is_finite() {
        return Err(Error::invalid_input(format!("q2bsp: {context} contains a non-finite float")));
    }
    Ok(value)
}

fn lump<'a>(file: &'a [u8], directory: &[(usize, usize)], index: usize, what: &str) -> Result<&'a [u8], Error> {
    let (offset, length) = directory[index];
    if offset > file.len() || length > file.len() - offset {
        return Err(Error::invalid_input(format!("q2bsp: {what} lump is outside the file bounds")));
    }
    Ok(&file[offset..offset + length])
}

fn parse_vertices(lump_bytes: &[u8]) -> Result<Vec<[f32; 3]>, Error> {
    if lump_bytes.len() % VERTEX_BYTES != 0 {
        return Err(Error::invalid_input(format!(
            "q2bsp: vertex lump length {} is not a multiple of {VERTEX_BYTES}",
            lump_bytes.len()
        )));
    }
    let mut vertices = Vec::with_capacity(lump_bytes.len() / VERTEX_BYTES);
    for (index, record) in lump_bytes.chunks_exact(VERTEX_BYTES).enumerate() {
        let context = format!("vertex {index}");
        vertices.push([
            read_f32(record, 0, &context)?,
            read_f32(record, 4, &context)?,
            read_f32(record, 8, &context)?,
        ]);
    }
    Ok(vertices)
}

fn parse_texinfo(lump_bytes: &[u8]) -> Result<Vec<Texinfo>, Error> {
    if lump_bytes.len() % TEXINFO_BYTES != 0 {
        return Err(Error::invalid_input(format!(
            "q2bsp: texinfo lump length {} is not a multiple of {TEXINFO_BYTES}",
            lump_bytes.len()
        )));
    }
    let mut entries = Vec::with_capacity(lump_bytes.len() / TEXINFO_BYTES);
    for (index, record) in lump_bytes.chunks_exact(TEXINFO_BYTES).enumerate() {
        let context = format!("texinfo {index}");
        let raw = &record[40..72];
        let end = raw.iter().position(|&byte| byte == 0).unwrap_or(raw.len());
        entries.push(Texinfo {
            u_axis: [
                read_f32(record, 0, &context)?,
                read_f32(record, 4, &context)?,
                read_f32(record, 8, &context)?,
            ],
            u_offset: read_f32(record, 12, &context)?,
            v_axis: [
                read_f32(record, 16, &context)?,
                read_f32(record, 20, &context)?,
                read_f32(record, 24, &context)?,
            ],
            v_offset: read_f32(record, 28, &context)?,
            texture: String::from_utf8_lossy(&raw[..end]).trim().to_string(),
        });
    }
    Ok(entries)
}

fn parse_faces(lump_bytes: &[u8]) -> Result<Vec<Face>, Error> {
    if lump_bytes.len() % FACE_BYTES != 0 {
        return Err(Error::invalid_input(format!(
            "q2bsp: face lump length {} is not a multiple of {FACE_BYTES}",
            lump_bytes.len()
        )));
    }
    let mut faces = Vec::with_capacity(lump_bytes.len() / FACE_BYTES);
    for (index, record) in lump_bytes.chunks_exact(FACE_BYTES).enumerate() {
        let context = format!("face {index}");
        faces.push(Face {
            first_edge: read_u32(record, 4, &context)?,
            num_edges: read_u16(record, 8, &context)?,
            texture_info: read_u16(record, 10, &context)?,
        });
    }
    Ok(faces)
}

fn parse_edges(lump_bytes: &[u8]) -> Result<Vec<[u16; 2]>, Error> {
    if lump_bytes.len() % EDGE_BYTES != 0 {
        return Err(Error::invalid_input(format!(
            "q2bsp: edge lump length {} is not a multiple of {EDGE_BYTES}",
            lump_bytes.len()
        )));
    }
    let mut edges = Vec::with_capacity(lump_bytes.len() / EDGE_BYTES);
    for (index, record) in lump_bytes.chunks_exact(EDGE_BYTES).enumerate() {
        let context = format!("edge {index}");
        edges.push([read_u16(record, 0, &context)?, read_u16(record, 2, &context)?]);
    }
    Ok(edges)
}

fn parse_surfedges(lump_bytes: &[u8]) -> Result<Vec<i32>, Error> {
    if lump_bytes.len() % SURFEDGE_BYTES != 0 {
        return Err(Error::invalid_input(format!(
            "q2bsp: surfedge lump length {} is not a multiple of {SURFEDGE_BYTES}",
            lump_bytes.len()
        )));
    }
    let mut values = Vec::with_capacity(lump_bytes.len() / SURFEDGE_BYTES);
    for (index, record) in lump_bytes.chunks_exact(SURFEDGE_BYTES).enumerate() {
        values.push(read_i32(record, 0, &format!("surfedge {index}"))?);
    }
    Ok(values)
}

fn texture_label(raw: &str, index: i32) -> String {
    let base = raw.rsplit('/').next().unwrap_or(raw);
    let stem = base.rsplit_once('.').map(|(head, _)| head).unwrap_or(base);
    if stem.trim().is_empty() {
        format!("q2bsp_texture_{index}")
    } else {
        format!("q2bsp_{stem}")
    }
}

fn resolve_q2_texture(raw: &str, resources: &BTreeMap<String, Vec<u8>>) -> Option<(String, Vec<u8>)> {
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

fn png_dimensions(bytes: &[u8]) -> Option<(f32, f32)> {
    if bytes.len() < 24 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if width == 0 || height == 0 {
        None
    } else {
        Some((width as f32, height as f32))
    }
}

struct Context {
    document: MeshDocument,
    report: ImportReport,
    material_cache: BTreeMap<String, (u16, Option<(f32, f32)>)>,
    material_counter: usize,
    used_definitions: BTreeSet<String>,
    used_objects: BTreeSet<String>,
    emitted_faces: usize,
    uv_corners: usize,
}

impl Context {
    fn texture_slot(
        &mut self,
        texinfo_index: usize,
        texinfos: &[Texinfo],
        resources: &BTreeMap<String, Vec<u8>>,
        strict: bool,
    ) -> Result<(u16, Option<(f32, f32)>, String), Error> {
        let info = &texinfos[texinfo_index];
        let raw = info.texture.clone();
        if raw.is_empty() {
            self.material_counter += 1;
            let label = format!("q2bsp_material_{}", self.material_counter);
            let slot = add_static_material(
                &mut self.document,
                &mut self.report,
                resources,
                &StaticMaterialSpec {
                    name: &label,
                    base_linear: [1.0, 1.0, 1.0, 1.0],
                    roughness: 0.75,
                    double_sided: true,
                    texture_uri: None,
                },
            )?;
            return Ok((slot, None, label));
        }
        if let Some(cached) = self.material_cache.get(&raw) {
            return Ok((cached.0, cached.1, texture_label(&raw, texinfo_index as i32)));
        }
        let resolved = resolve_q2_texture(&raw, resources);
        if strict && resolved.is_none() {
            return Err(Error::invalid_input(format!(
                "q2bsp: texture `{raw}` could not be resolved or decoded"
            )));
        }
        let dimensions = resolved.as_ref().and_then(|(_, png)| png_dimensions(png));
        if resolved.is_some() && dimensions.is_none() && strict {
            return Err(Error::invalid_input(format!(
                "q2bsp: texture `{raw}` did not decode to a measurable PNG image"
            )));
        }
        self.material_counter += 1;
        let label = texture_label(&raw, texinfo_index as i32);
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
                texture_uri: Some(texture_uri.as_str()),
            },
        )?;
        self.material_cache.insert(raw, (slot, dimensions));
        Ok((slot, dimensions, label))
    }
}

/// Imports one Quake II BSP v38 map into a fresh project.
pub(crate) fn import_q2bsp_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    if bytes.len() < HEADER_BYTES {
        return Err(Error::invalid_input(format!(
            "q2bsp: file is {} byte(s), shorter than the {HEADER_BYTES}-byte IBSP header",
            bytes.len()
        )));
    }
    if &bytes[..4] != b"IBSP" {
        return Err(Error::invalid_input("q2bsp: expected the `IBSP` magic header"));
    }
    let version = read_i32(bytes, 4, "header version")?;
    if version != 38 {
        return Err(Error::invalid_input(format!(
            "q2bsp: unsupported IBSP version {version} (only Quake II version 38 is supported)"
        )));
    }
    let mut directory = Vec::with_capacity(19);
    for index in 0..19 {
        let offset = read_i32(bytes, 8 + index * 8, "lump directory")?;
        let length = read_i32(bytes, 8 + index * 8 + 4, "lump directory")?;
        if offset < 0 || length < 0 {
            return Err(Error::invalid_input(format!("q2bsp: lump {index} has a negative offset or length")));
        }
        directory.push((offset as usize, length as usize));
    }
    let vertex_lump = lump(bytes, &directory, LUMP_VERTEXES, "vertexes")?;
    let texinfo_lump = lump(bytes, &directory, LUMP_TEXINFO, "texinfo")?;
    let face_lump = lump(bytes, &directory, LUMP_FACES, "faces")?;
    let edge_lump = lump(bytes, &directory, LUMP_EDGES, "edges")?;
    let surfedge_lump = lump(bytes, &directory, LUMP_SURFEDGES, "surfedges")?;
    let vertices = parse_vertices(vertex_lump)?;
    let texinfos = parse_texinfo(texinfo_lump)?;
    let faces = parse_faces(face_lump)?;
    let edges = parse_edges(edge_lump)?;
    let surfedges = parse_surfedges(surfedge_lump)?;
    if vertices.is_empty() || faces.is_empty() {
        return Err(Error::invalid_input("q2bsp: map contains no vertexes or faces"));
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
        let first_surfedge = face.first_edge as usize;
        let surfedge_count = face.num_edges as usize;
        if surfedge_count < 3 {
            if strict {
                return Err(Error::invalid_input(format!(
                    "q2bsp: face {face_index} has fewer than three edges"
                )));
            }
            context.report.warnings.push(format!("q2bsp: face {face_index} has fewer than three edges and was skipped"));
            continue;
        }
        if first_surfedge > surfedges.len() || surfedge_count > surfedges.len() - first_surfedge {
            return Err(Error::invalid_input(format!(
                "q2bsp: face {face_index} surfedge range is outside the surfedge lump"
            )));
        }
        let texinfo_index = face.texture_info as usize;
        if texinfo_index >= texinfos.len() {
            if strict {
                return Err(Error::invalid_input(format!(
                    "q2bsp: face {face_index} references texinfo {texinfo_index}, but the texinfo lump has {} record(s)",
                    texinfos.len()
                )));
            }
            context.report.warnings.push(format!(
                "q2bsp: face {face_index} references out-of-range texinfo {texinfo_index} and was skipped"
            ));
            continue;
        }
        let mut polygon: Vec<usize> = Vec::with_capacity(surfedge_count);
        for &raw in &surfedges[first_surfedge..first_surfedge + surfedge_count] {
            let (edge_index, start_second) = if raw >= 0 {
                (raw as u32, false)
            } else {
                ((-(raw as i64)) as u32, true)
            };
            let edge = edges.get(edge_index as usize).ok_or_else(|| {
                Error::invalid_input(format!(
                    "q2bsp: face {face_index} surfedge references edge {edge_index}, but the edge lump has {} record(s)",
                    edges.len()
                ))
            })?;
            let vertex_index = if start_second { edge[1] } else { edge[0] } as usize;
            let vertex = vertices.get(vertex_index).ok_or_else(|| {
                Error::invalid_input(format!(
                    "q2bsp: face {face_index} edge references vertex {vertex_index}, but the vertex lump has {} record(s)",
                    vertices.len()
                ))
            })?;
            let _ = vertex;
            polygon.push(vertex_index);
        }
        let (slot, dimensions, label) = context.texture_slot(texinfo_index, &texinfos, &map, strict)?;
        let info = &texinfos[texinfo_index];
        let object_label = format!("{label}_face_{face_index}");
        let mut draft = Mesh::new();
        let mut vertex_map: BTreeMap<usize, VertexId> = BTreeMap::new();
        let mut uvs: Vec<CornerUv> = Vec::new();
        let mut emitted = 0usize;
        for corner in 1..polygon.len() - 1 {
            let triangle = [polygon[0], polygon[corner], polygon[corner + 1]];
            let mut ids = [VertexId(0); 3];
            let mut corner_uvs = [None; 3];
            for (triangle_corner, &vertex_index) in triangle.iter().enumerate() {
                let source = &vertices[vertex_index];
                let id = if let Some(existing) = vertex_map.get(&vertex_index) {
                    *existing
                } else {
                    // Quake's right-handed Z-up space -> document Y-up. This is
                    // a proper rotation, so source CCW winding is preserved.
                    let position = [source[0], source[2], -source[1]];
                    let id = draft.add_vertex(position);
                    vertex_map.insert(vertex_index, id);
                    id
                };
                ids[triangle_corner] = id;
                if let Some((width, height)) = dimensions {
                    let u = source[0] * info.u_axis[0] + source[1] * info.u_axis[1] + source[2] * info.u_axis[2] + info.u_offset;
                    let v = source[0] * info.v_axis[0] + source[1] * info.v_axis[1] + source[2] * info.v_axis[2] + info.v_offset;
                    let uv = [u / width, 1.0 - v / height];
                    if uv.iter().all(|value| value.is_finite()) {
                        corner_uvs[triangle_corner] = Some(uv);
                    } else if strict {
                        return Err(Error::invalid_input(format!("q2bsp: face {face_index} has a non-finite UV")));
                    }
                }
            }
            if ids[0] == ids[1] || ids[1] == ids[2] || ids[0] == ids[2] {
                if strict {
                    return Err(Error::invalid_input(format!("q2bsp: face {face_index} has a degenerate triangle")));
                }
                context.report.warnings.push(format!("q2bsp: face {face_index} skipped a degenerate triangle"));
                continue;
            }
            let output = draft
                .add_face(&ids)
                .map_err(|error| Error::invalid_input(format!("q2bsp: face {face_index}: {}", error.message)))?;
            draft.set_material(output, slot)?;
            for (corner, uv) in corner_uvs.iter().enumerate() {
                if let Some(uv) = uv {
                    uvs.push(CornerUv { face: output, corner: corner as u32, uv: *uv });
                }
            }
            emitted += 1;
        }
        if emitted == 0 {
            context.report.warnings.push(format!("q2bsp: face {face_index} has no renderable triangles and was skipped"));
            continue;
        }
        if !uvs.is_empty() {
            draft.set_corner_uvs(&uvs)?;
        }
        context.uv_corners += uvs.len();
        context.emitted_faces += emitted;
        let definition_name = dedupe_name(&object_label, &context.used_definitions);
        context.used_definitions.insert(definition_name.clone());
        let object_name = dedupe_name(&object_label, &context.used_objects);
        context.used_objects.insert(object_name.clone());
        let definition = context.document.add_definition(&definition_name, draft)?;
        context.document.add_object(&object_name, definition, Affine3::IDENTITY)?;
    }
    if context.document.objects().is_empty() {
        return Err(Error::invalid_input("q2bsp: map has no renderable faces"));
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