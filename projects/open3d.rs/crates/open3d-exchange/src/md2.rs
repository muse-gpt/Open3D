//! Native Quake II `.md2` model reader.
//!
//! Reads the little-endian header, skin names, texture coordinates, triangles
//! and the first frame of quantized vertices. Quake uses a Z-up right-handed
//! space; coordinates are mapped to the document's Y-up millimetres as
//! `(x, z, -y)` with source units kept 1:1. The first skin image becomes the
//! single material's base texture, ST coordinates are converted from top-left
//! texels to V-up normalised coordinates, and flat per-face normals are derived
//! from the authored winding. Additional animation frames and skins are reported
//! as unmapped while frame zero is imported.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use geometry::Affine3;
use media_mesh::{CornerNormal, CornerUv, ImportReport, Mesh, MeshDocument, VertexId};
use media_types::Error;

use crate::static_util::{
    StaticMaterialSpec, add_static_material, dedupe_name, find_resource, resource_map, srgb_rgba_to_linear,
};

const HEADER_BYTES: usize = 68;

struct Md2Triangle {
    vertices: [u16; 3],
    sts: [u16; 3],
}

struct Md2File {
    skin_width: u32,
    skin_height: u32,
    skins: Vec<String>,
    sts: Vec<[u16; 2]>,
    triangles: Vec<Md2Triangle>,
    frame_count: u32,
    skin_count: u32,
    positions: Vec<[f32; 3]>,
}

fn read_i32(bytes: &[u8], offset: usize, context: &str) -> Result<i32, Error> {
    let slice = bytes.get(offset..offset + 4).ok_or_else(|| {
        Error::invalid_input(format!("md2: truncated file while reading {context} at byte {offset}"))
    })?;
    Ok(i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_f32(bytes: &[u8], offset: usize, context: &str) -> Result<f32, Error> {
    let slice = bytes.get(offset..offset + 4).ok_or_else(|| {
        Error::invalid_input(format!("md2: truncated file while reading {context} at byte {offset}"))
    })?;
    let value = f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]);
    if !value.is_finite() {
        return Err(Error::invalid_input(format!("md2: {context} is not a finite number")));
    }
    Ok(value)
}

fn non_negative(value: i32, context: &str) -> Result<usize, Error> {
    if value < 0 {
        return Err(Error::invalid_input(format!("md2: {context} is negative ({value})")));
    }
    Ok(value as usize)
}

fn map_point(position: [f32; 3]) -> [f32; 3] {
    [position[0], position[2], -position[1]]
}

fn parse_md2(bytes: &[u8]) -> Result<Md2File, Error> {
    if bytes.len() < HEADER_BYTES {
        return Err(Error::invalid_input(format!(
            "md2: file is shorter than the 68-byte header ({} bytes)",
            bytes.len()
        )));
    }
    if &bytes[..4] != b"IDP2" {
        return Err(Error::invalid_input("md2: expected `IDP2` header magic"));
    }
    let version = read_i32(bytes, 4, "version")?;
    if version != 8 {
        return Err(Error::invalid_input(format!(
            "md2: unsupported version {version}; this reader accepts Quake II MD2 version 8"
        )));
    }
    let skin_width = non_negative(read_i32(bytes, 8, "skin width")?, "skin width")?;
    let skin_height = non_negative(read_i32(bytes, 12, "skin height")?, "skin height")?;
    let frame_size = non_negative(read_i32(bytes, 16, "frame size")?, "frame size")?;
    let skin_count = non_negative(read_i32(bytes, 20, "skin count")?, "skin count")?;
    let vertex_count = non_negative(read_i32(bytes, 24, "vertex count")?, "vertex count")?;
    let st_count = non_negative(read_i32(bytes, 28, "texture coordinate count")?, "texture coordinate count")?;
    let triangle_count = non_negative(read_i32(bytes, 32, "triangle count")?, "triangle count")?;
    let _gl_cmd_count = non_negative(read_i32(bytes, 36, "GL command count")?, "GL command count")?;
    let frame_count = non_negative(read_i32(bytes, 40, "frame count")?, "frame count")?;
    let ofs_skins = non_negative(read_i32(bytes, 44, "skin offset")?, "skin offset")?;
    let ofs_st = non_negative(read_i32(bytes, 48, "ST offset")?, "ST offset")?;
    let ofs_triangles = non_negative(read_i32(bytes, 52, "triangle offset")?, "triangle offset")?;
    let ofs_frames = non_negative(read_i32(bytes, 56, "frame offset")?, "frame offset")?;

    if vertex_count == 0 || triangle_count == 0 {
        return Err(Error::invalid_input("md2: model has no vertices or triangles"));
    }
    if vertex_count > 1_000_000 || triangle_count > 2_000_000 || frame_count > 100_000 || skin_count > 1_024 {
        return Err(Error::invalid_input("md2: header counts are unreasonably large"));
    }
    let expected_frame_size = 40usize
        .checked_add(vertex_count.checked_mul(4).ok_or_else(|| Error::invalid_input("md2: frame size overflow"))?)
        .ok_or_else(|| Error::invalid_input("md2: frame size overflow"))?;
    if frame_size < expected_frame_size {
        return Err(Error::invalid_input(format!(
            "md2: header frame size {frame_size} cannot hold {vertex_count} vertices (needs at least {expected_frame_size})"
        )));
    }
    if frame_count == 0 {
        return Err(Error::invalid_input("md2: model declares no frames"));
    }
    let skins_end = ofs_skins
        .checked_add(skin_count.checked_mul(64).ok_or_else(|| Error::invalid_input("md2: skin table overflow"))?)
        .ok_or_else(|| Error::invalid_input("md2: skin table overflow"))?;
    if skins_end > bytes.len() {
        return Err(Error::invalid_input("md2: skin table extends past the end of the file"));
    }
    let st_end = ofs_st
        .checked_add(st_count.checked_mul(4).ok_or_else(|| Error::invalid_input("md2: ST table overflow"))?)
        .ok_or_else(|| Error::invalid_input("md2: ST table overflow"))?;
    if st_end > bytes.len() {
        return Err(Error::invalid_input("md2: texture coordinate table extends past the end of the file"));
    }
    let triangles_end = ofs_triangles
        .checked_add(triangle_count.checked_mul(12).ok_or_else(|| Error::invalid_input("md2: triangle table overflow"))?)
        .ok_or_else(|| Error::invalid_input("md2: triangle table overflow"))?;
    if triangles_end > bytes.len() {
        return Err(Error::invalid_input("md2: triangle table extends past the end of the file"));
    }
    let frames_end = ofs_frames
        .checked_add(frame_count.checked_mul(frame_size).ok_or_else(|| Error::invalid_input("md2: frame table overflow"))?)
        .ok_or_else(|| Error::invalid_input("md2: frame table overflow"))?;
    if frames_end > bytes.len() {
        return Err(Error::invalid_input("md2: frame table extends past the end of the file"));
    }
    if st_count > 0 && (skin_width == 0 || skin_height == 0) {
        return Err(Error::invalid_input("md2: model has texture coordinates but a zero skin size"));
    }

    let mut skins = Vec::with_capacity(skin_count);
    for index in 0..skin_count {
        let start = ofs_skins + index * 64;
        let raw = &bytes[start..start + 64];
        let end = raw.iter().position(|byte| *byte == 0).unwrap_or(raw.len());
        let name = String::from_utf8_lossy(&raw[..end]).trim().to_string();
        if !name.is_empty() {
            skins.push(name);
        }
    }

    let mut sts = Vec::with_capacity(st_count);
    for index in 0..st_count {
        let start = ofs_st + index * 4;
        sts.push([
            u16::from_le_bytes([bytes[start], bytes[start + 1]]),
            u16::from_le_bytes([bytes[start + 2], bytes[start + 3]]),
        ]);
    }

    let mut triangles = Vec::with_capacity(triangle_count);
    for index in 0..triangle_count {
        let start = ofs_triangles + index * 12;
        let value = |offset: usize| -> u16 { u16::from_le_bytes([bytes[start + offset], bytes[start + offset + 1]]) };
        let vertices = [value(0), value(2), value(4)];
        let sts_for_triangle = [value(6), value(8), value(10)];
        for (corner, vertex) in vertices.iter().enumerate() {
            if *vertex as usize >= vertex_count {
                return Err(Error::invalid_input(format!(
                    "md2: triangle {index} corner {corner} references vertex {vertex} but only {vertex_count} vertices exist"
                )));
            }
        }
        for (corner, st) in sts_for_triangle.iter().enumerate() {
            if *st as usize >= st_count {
                return Err(Error::invalid_input(format!(
                    "md2: triangle {index} corner {corner} references ST {st} but only {st_count} coordinates exist"
                )));
            }
        }
        triangles.push(Md2Triangle { vertices, sts: sts_for_triangle });
    }

    let scale = [
        read_f32(bytes, ofs_frames, "frame 0 scale x")?,
        read_f32(bytes, ofs_frames + 4, "frame 0 scale y")?,
        read_f32(bytes, ofs_frames + 8, "frame 0 scale z")?,
    ];
    let translate = [
        read_f32(bytes, ofs_frames + 12, "frame 0 translate x")?,
        read_f32(bytes, ofs_frames + 16, "frame 0 translate y")?,
        read_f32(bytes, ofs_frames + 20, "frame 0 translate z")?,
    ];
    let compressed_start = ofs_frames + 40;
    let mut positions = Vec::with_capacity(vertex_count);
    for index in 0..vertex_count {
        let base = compressed_start + index * 4;
        let position = [
            scale[0] * bytes[base] as f32 + translate[0],
            scale[1] * bytes[base + 1] as f32 + translate[1],
            scale[2] * bytes[base + 2] as f32 + translate[2],
        ];
        if position.iter().any(|value| !value.is_finite()) {
            return Err(Error::invalid_input(format!("md2: vertex {index} position is not finite")));
        }
        positions.push(map_point(position));
    }

    Ok(Md2File {
        skin_width: skin_width as u32,
        skin_height: skin_height as u32,
        skins,
        sts,
        triangles,
        frame_count: frame_count as u32,
        skin_count: skin_count as u32,
        positions,
    })
}

/// Imports one Quake II MD2 model into an editable static document.
pub(crate) fn import_md2_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let file = parse_md2(bytes)?;
    let map = resource_map(root, resources);
    let Md2File { skin_width, skin_height, skins, sts, triangles, frame_count, skin_count, positions } = file;
    let mut document = MeshDocument::new();
    let mut report = ImportReport::default();

    if frame_count > 1 {
        report.warnings.push(format!(
            "md2: {frame_count} animation frames are present; only frame 0 was imported as a static mesh"
        ));
    }
    if skin_count > 1 {
        report.warnings.push(format!("md2: {skin_count} skins are declared; only the first skin is bound"));
    }
    let skin = skins.first().cloned();
    if let Some(name) = skin.as_deref() {
        if strict && find_resource(name, &map).is_none() {
            return Err(Error::invalid_input(format!(
                "md2: skin texture `{name}` could not be resolved"
            )));
        }
    }
    let material_slot = add_static_material(
        &mut document,
        &mut report,
        &map,
        &StaticMaterialSpec {
            name: "md2_skin",
            base_linear: srgb_rgba_to_linear([1.0, 1.0, 1.0], 1.0),
            roughness: 0.75,
            double_sided: true,
            texture_uri: skin.as_deref(),
        },
    )?;

    let mut mesh = Mesh::new();
    let mut local_map: BTreeMap<u16, VertexId> = BTreeMap::new();
    let mut normals: Vec<CornerNormal> = Vec::new();
    let mut uvs: Vec<CornerUv> = Vec::new();
    let mut faces = 0usize;
    let mut skipped_degenerate = 0usize;
    for (triangle_index, triangle) in triangles.iter().enumerate() {
        if triangle.vertices[0] == triangle.vertices[1]
            || triangle.vertices[1] == triangle.vertices[2]
            || triangle.vertices[0] == triangle.vertices[2]
        {
            skipped_degenerate += 1;
            if strict {
                return Err(Error::invalid_input(format!(
                    "md2: triangle {triangle_index} reuses a vertex and is degenerate"
                )));
            }
            continue;
        }
        // MD2 stores clockwise front faces; reverse the corners so the
        // document receives counter-clockwise faces and outward flat normals.
        let order = [0usize, 2, 1];
        let mut ids = [VertexId(0); 3];
        for (doc_corner, source_corner) in order.iter().enumerate() {
            let source = triangle.vertices[*source_corner];
            let id = if let Some(existing) = local_map.get(&source) {
                *existing
            } else {
                let id = mesh.add_vertex(positions[source as usize]);
                local_map.insert(source, id);
                id
            };
            ids[doc_corner] = id;
        }
        let p0 = positions[triangle.vertices[order[0]] as usize];
        let p1 = positions[triangle.vertices[order[1]] as usize];
        let p2 = positions[triangle.vertices[order[2]] as usize];
        let edge1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let edge2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
        let cross = [
            edge1[1] * edge2[2] - edge1[2] * edge2[1],
            edge1[2] * edge2[0] - edge1[0] * edge2[2],
            edge1[0] * edge2[1] - edge1[1] * edge2[0],
        ];
        let length = (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
        if length <= 1.0e-8 {
            skipped_degenerate += 1;
            if strict {
                return Err(Error::invalid_input(format!("md2: triangle {triangle_index} is degenerate")));
            }
            continue;
        }
        let normal = [cross[0] / length, cross[1] / length, cross[2] / length];
        let face = mesh
            .add_face(&ids)
            .map_err(|error| Error::invalid_input(format!("md2: triangle {triangle_index}: {}", error.message)))?;
        mesh.set_material(face, material_slot)?;
        for (doc_corner, source_corner) in order.iter().enumerate() {
            normals.push(CornerNormal { face, corner: doc_corner as u32, normal });
            if !sts.is_empty() {
                let uv_source = sts[triangle.sts[*source_corner] as usize];
                let u = uv_source[0] as f32 / skin_width as f32;
                let v = 1.0 - uv_source[1] as f32 / skin_height as f32;
                uvs.push(CornerUv { face, corner: doc_corner as u32, uv: [u, v] });
            }
        }
        faces += 1;
    }
    if faces == 0 {
        return Err(Error::invalid_input("md2: model has no renderable triangles"));
    }
    if !normals.is_empty() {
        mesh.set_corner_normals(&normals)?;
    }
    if !uvs.is_empty() {
        mesh.set_corner_uvs(&uvs)?;
    }
    let mut used_definitions = BTreeSet::new();
    let mut used_objects = BTreeSet::new();
    let definition_name = dedupe_name("md2_model", &used_definitions);
    used_definitions.insert(definition_name.clone());
    let object_name = dedupe_name("md2_model", &used_objects);
    used_objects.insert(object_name.clone());
    let definition = document.add_definition(&definition_name, mesh)?;
    document.add_object(&object_name, definition, Affine3::IDENTITY)?;

    if skipped_degenerate > 0 {
        report.warnings.push(format!("md2: skipped {skipped_degenerate} degenerate triangle(s)"));
    }
    report.definitions = document.definitions().len();
    report.objects = document.objects().len();
    report.materials = document.materials().len();
    report.vertices = local_map.len();
    report.faces = faces;
    report.uv_corners = uvs.len();
    report.textures = document.textures().len();
    Ok((document, report))
}