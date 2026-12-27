//! Native LightWave 3D `.lwo` (LWO2) binary model reader.
//!
//! Reads big-endian IFF `FORM`/`LWO2` chunks: `TAGS`, `LAYR`, `PNTS`, `POLS`
//! polygon faces, `PTAG` surface assignments, `TXUV` vertex UV maps and `SURF`
//! colour/transparency/glossiness plus texture blocks (`BLOK` → `IMAG`/`VMAP`).
//! Each populated layer becomes one editable object; LightWave's left-handed
//! Y-up space is mirrored to the document's right-handed Y-up space with
//! `(x, y, z) -> (x, y, -z)` (the reflection also turns clockwise authored faces
//! into counter-clockwise document faces). LWO v1 `LWOB`, curve polygons and
//! non-TXUV maps are refused or reported as noted.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use geometry::Affine3;
use media_mesh::{CornerUv, ImportReport, Mesh, MeshDocument, VertexId};
use media_types::Error;

use crate::static_util::{
    StaticMaterialSpec, add_static_material, dedupe_name, find_resource, resource_map, srgb_rgba_to_linear,
};

#[derive(Clone)]
struct LwoSurface {
    color: [f32; 3],
    diffuse: f32,
    transparency: f32,
    glossiness: f32,
    image: Option<String>,
    image_clip: Option<u32>,
    uv_map: Option<String>,
}

impl Default for LwoSurface {
    fn default() -> Self {
        Self {
            color: [0.5, 0.5, 0.5],
            diffuse: 1.0,
            transparency: 0.0,
            glossiness: 0.5,
            image: None,
            image_clip: None,
            uv_map: None,
        }
    }
}

struct LwoLayer {
    name: String,
    points: Vec<[f32; 3]>,
    polygons: Vec<Vec<u32>>,
    ptag_surf: BTreeMap<u32, u16>,
    uv: Option<Vec<[f32; 2]>>,
    uv_name: Option<String>,
}

impl LwoLayer {
    fn new(name: String) -> Self {
        Self {
            name,
            points: Vec::new(),
            polygons: Vec::new(),
            ptag_surf: BTreeMap::new(),
            uv: None,
            uv_name: None,
        }
    }
}

#[derive(Default)]
struct LwoStats {
    curves_skipped: usize,
    skipped_empty_layers: usize,
    degenerate_faces: usize,
    invalid_uvs: usize,
    missing_surfaces: usize,
}

fn read_u16_be(bytes: &[u8], offset: usize, context: &str) -> Result<u16, Error> {
    let slice = bytes.get(offset..offset + 2).ok_or_else(|| {
        Error::invalid_input(format!("lwo: truncated data while reading {context} at byte {offset}"))
    })?;
    Ok(u16::from_be_bytes([slice[0], slice[1]]))
}

fn read_u32_be(bytes: &[u8], offset: usize, context: &str) -> Result<u32, Error> {
    let slice = bytes.get(offset..offset + 4).ok_or_else(|| {
        Error::invalid_input(format!("lwo: truncated data while reading {context} at byte {offset}"))
    })?;
    Ok(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_f32_be(bytes: &[u8], offset: usize, context: &str) -> Result<f32, Error> {
    let slice = bytes.get(offset..offset + 4).ok_or_else(|| {
        Error::invalid_input(format!("lwo: truncated data while reading {context} at byte {offset}"))
    })?;
    let value = f32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]);
    if !value.is_finite() {
        return Err(Error::invalid_input(format!("lwo: {context} is not a finite number")));
    }
    Ok(value)
}

fn next_chunk<'a>(data: &'a [u8], cursor: &mut usize, context: &str) -> Result<Option<([u8; 4], &'a [u8])>, Error> {
    if *cursor == data.len() {
        return Ok(None);
    }
    if data.len() - *cursor < 8 {
        return Err(Error::invalid_input(format!(
            "lwo: {context} has {} trailing byte(s) instead of a chunk header",
            data.len() - *cursor
        )));
    }
    let id = [data[*cursor], data[*cursor + 1], data[*cursor + 2], data[*cursor + 3]];
    let size = read_u32_be(data, *cursor + 4, context)? as usize;
    let body_start = *cursor + 8;
    let body_end = body_start
        .checked_add(size)
        .ok_or_else(|| Error::invalid_input("lwo: chunk size overflow"))?;
    if body_end > data.len() {
        return Err(Error::invalid_input(format!(
            "lwo: chunk `{}` extends past the end of {context} (declares {size} bytes, has {})",
            String::from_utf8_lossy(&id),
            data.len() - body_start
        )));
    }
    let next = if size % 2 == 1 && body_end < data.len() { body_end + 1 } else { body_end };
    *cursor = next;
    Ok(Some((id, &data[body_start..body_end])))
}

fn next_subchunk<'a>(data: &'a [u8], cursor: &mut usize, context: &str) -> Result<Option<([u8; 4], &'a [u8])>, Error> {
    if *cursor == data.len() {
        return Ok(None);
    }
    if data.len() - *cursor < 6 {
        return Err(Error::invalid_input(format!(
            "lwo: {context} has {} trailing byte(s) instead of a subchunk header",
            data.len() - *cursor
        )));
    }
    let id = [data[*cursor], data[*cursor + 1], data[*cursor + 2], data[*cursor + 3]];
    let size = read_u16_be(data, *cursor + 4, context)? as usize;
    let body_start = *cursor + 6;
    let body_end = body_start
        .checked_add(size)
        .ok_or_else(|| Error::invalid_input("lwo: subchunk size overflow"))?;
    if body_end > data.len() {
        return Err(Error::invalid_input(format!(
            "lwo: subchunk `{}` extends past the end of {context} (declares {size} bytes, has {})",
            String::from_utf8_lossy(&id),
            data.len() - body_start
        )));
    }
    let next = if size % 2 == 1 && body_end < data.len() { body_end + 1 } else { body_end };
    *cursor = next;
    Ok(Some((id, &data[body_start..body_end])))
}

fn read_vx(bytes: &[u8], offset: usize, context: &str) -> Result<(u32, usize), Error> {
    let first = *bytes
        .get(offset)
        .ok_or_else(|| Error::invalid_input(format!("lwo: truncated data while reading {context} at byte {offset}")))?;
    if first == 0xFF {
        let value = read_u32_be(bytes, offset, context)? & 0x00FF_FFFF;
        Ok((value, offset + 4))
    } else {
        Ok((read_u16_be(bytes, offset, context)? as u32, offset + 2))
    }
}

fn read_padded_string(data: &[u8], offset: usize, context: &str) -> Result<(String, usize), Error> {
    if offset >= data.len() {
        return Err(Error::invalid_input(format!("lwo: missing {context} string")));
    }
    let tail = &data[offset..];
    let null = tail
        .iter()
        .position(|byte| *byte == 0)
        .ok_or_else(|| Error::invalid_input(format!("lwo: {context} string is not null-terminated")))?;
    let raw_len = null + 1;
    let padded_len = (raw_len + 1) & !1;
    let next = if offset + padded_len <= data.len() { offset + padded_len } else { offset + raw_len };
    Ok((String::from_utf8_lossy(&tail[..null]).into_owned(), next))
}

/// Walks a texture block's nested 2-byte-size subchunks. `IMAP` and `TMAP`
/// introduce another subchunk list after their headers, while `IMAG` carries
/// a clip index and `VMAP` carries the UV map name. Both live inside the
/// `IMAP`/`TMAP` nesting in real LWO2 files.
fn parse_texture_block(data: &[u8], surface: &mut LwoSurface, depth: usize) -> Result<(), Error> {
    if depth > 6 {
        return Err(Error::invalid_input("lwo: nested texture block exceeds 6 levels"));
    }
    let mut cursor = 0usize;
    while let Some((id, body)) = next_subchunk(data, &mut cursor, "texture block")? {
        match &id {
            b"IMAG" => {
                if surface.image_clip.is_none() && !body.is_empty() {
                    let (clip, _) = read_vx(body, 0, "texture image clip")?;
                    if clip != 0 {
                        surface.image_clip = Some(clip);
                    }
                }
            }
            b"VMAP" => {
                if surface.uv_map.is_none() && !body.is_empty() {
                    let (name, _) = read_padded_string(body, 0, "texture UV map")?;
                    if !name.trim().is_empty() {
                        surface.uv_map = Some(name);
                    }
                }
            }
            b"IMAP" => {
                // Header: ordinal string followed by block-header subchunks.
                if body.is_empty() {
                    continue;
                }
                let (_, next) = read_padded_string(body, 0, "IMAP ordinal")?;
                if next < body.len() {
                    parse_texture_block(&body[next..], surface, depth + 1)?;
                }
            }
            b"TMAP" => parse_texture_block(body, surface, depth + 1)?,
            b"BLOK" => parse_texture_block(body, surface, depth + 1)?,
            _ => {}
        }
    }
    Ok(())
}

fn parse_surface(data: &[u8], surfaces: &mut BTreeMap<String, LwoSurface>) -> Result<(), Error> {
    let (name, offset) = read_padded_string(data, 0, "surface name")?;
    let (_, mut offset) = read_padded_string(data, offset, "surface source")?;
    let mut surface = LwoSurface::default();
    while let Some((id, body)) = next_subchunk(data, &mut offset, "surface chunk")? {
        match &id {
            b"COLR" if body.len() >= 12 => {
                surface.color = [
                    read_f32_be(body, 0, "surface color r")?,
                    read_f32_be(body, 4, "surface color g")?,
                    read_f32_be(body, 8, "surface color b")?,
                ];
            }
            b"DIFF" if body.len() >= 4 => surface.diffuse = read_f32_be(body, 0, "surface diffuse")?,
            b"TRAN" if body.len() >= 4 => surface.transparency = read_f32_be(body, 0, "surface transparency")?,
            b"GLOS" if body.len() >= 4 => surface.glossiness = read_f32_be(body, 0, "surface glossiness")?,
            b"BLOK" => parse_texture_block(body, &mut surface, 0)?,
            _ => {}
        }
    }
    surfaces.insert(name, surface);
    Ok(())
}

fn parse_clip(data: &[u8], clips: &mut BTreeMap<u32, String>) -> Result<(), Error> {
    if data.len() < 4 {
        return Err(Error::invalid_input("lwo: CLIP chunk is shorter than 4 bytes"));
    }
    let index = read_u32_be(data, 0, "clip index")?;
    let mut offset = 4usize;
    while let Some((id, body)) = next_subchunk(data, &mut offset, "clip chunk")? {
        if &id == b"STIL" && !body.is_empty() && !clips.contains_key(&index) {
            let (name, _) = read_padded_string(body, 0, "clip still image")?;
            if !name.trim().is_empty() {
                clips.insert(index, name);
            }
        }
    }
    Ok(())
}

fn parse_lwo(bytes: &[u8]) -> Result<(Vec<String>, Vec<LwoLayer>, BTreeMap<String, LwoSurface>, LwoStats), Error> {
    if bytes.len() < 12 {
        return Err(Error::invalid_input("lwo: file is shorter than an IFF FORM header"));
    }
    if &bytes[0..4] != b"FORM" {
        return Err(Error::invalid_input("lwo: expected `FORM` IFF header"));
    }
    let form_size = read_u32_be(bytes, 4, "FORM size")? as usize;
    let form_end = 8usize
        .checked_add(form_size)
        .ok_or_else(|| Error::invalid_input("lwo: FORM size overflow"))?;
    if form_end > bytes.len() {
        return Err(Error::invalid_input(format!(
            "lwo: FORM declares {form_size} bytes but only {} bytes follow",
            bytes.len() - 8
        )));
    }
    match &bytes[8..12] {
        b"LWO2" => {}
        b"LWOB" => {
            return Err(Error::invalid_input(
                "lwo: LightWave LWO v1 (`LWOB`) is not supported; this reader accepts LWO2",
            ))
        }
        other => {
            return Err(Error::invalid_input(format!(
                "lwo: expected FORM type `LWO2`, found `{}`",
                String::from_utf8_lossy(other)
            )))
        }
    }

    let mut tags: Vec<String> = Vec::new();
    let mut layers: Vec<LwoLayer> = Vec::new();
    let mut current_layer: Option<usize> = None;
    let mut surfaces: BTreeMap<String, LwoSurface> = BTreeMap::new();
    let mut clips: BTreeMap<u32, String> = BTreeMap::new();
    let mut stats = LwoStats::default();
    let mut cursor = 12usize;
    let body = &bytes[..form_end];
    while let Some((id, chunk)) = next_chunk(body, &mut cursor, "FORM LWO2")? {
        match &id {
            b"TAGS" => {
                tags.clear();
                let mut offset = 0usize;
                while offset < chunk.len() {
                    let (tag, next) = read_padded_string(chunk, offset, "tag")?;
                    if !tag.is_empty() {
                        tags.push(tag);
                    }
                    if next <= offset {
                        break;
                    }
                    offset = next;
                }
            }
            b"LAYR" => {
                // number[U2], flags[U2], pivot[VEC12] precede the padded name.
                let name = if chunk.len() > 16 {
                    let (name, _) = read_padded_string(chunk, 16, "layer name")?;
                    name
                } else if chunk.len() >= 16 {
                    String::new()
                } else {
                    let (name, _) = read_padded_string(chunk, 0, "layer name")?;
                    name
                };
                layers.push(LwoLayer::new(name));
                current_layer = Some(layers.len() - 1);
            }
            b"PNTS" => {
                if chunk.len() % 12 != 0 {
                    return Err(Error::invalid_input(format!(
                        "lwo: PNTS chunk length {} is not a multiple of 12",
                        chunk.len()
                    )));
                }
                let index = ensure_layer(&mut layers, &mut current_layer);
                let count = chunk.len() / 12;
                for point in 0..count {
                    let base = point * 12;
                    layers[index].points.push([
                        read_f32_be(chunk, base, "point x")?,
                        read_f32_be(chunk, base + 4, "point y")?,
                        read_f32_be(chunk, base + 8, "point z")?,
                    ]);
                }
            }
            b"POLS" => {
                if chunk.len() < 4 {
                    return Err(Error::invalid_input("lwo: POLS chunk is shorter than 4 bytes"));
                }
                let kind = &chunk[0..4];
                if kind == b"FACE" {
                    let index = ensure_layer(&mut layers, &mut current_layer);
                    let mut offset = 4usize;
                    while offset < chunk.len() {
                        let raw_count = read_u16_be(chunk, offset, "polygon vertex count")?;
                        offset += 2;
                        let count = (raw_count & 0x03FF) as usize;
                        if count < 3 {
                            return Err(Error::invalid_input(format!(
                                "lwo: polygon declares {count} vertices; faces need at least 3"
                            )));
                        }
                        let mut polygon = Vec::with_capacity(count);
                        for _ in 0..count {
                            let (vertex, next) = read_vx(chunk, offset, "polygon vertex")?;
                            offset = next;
                            polygon.push(vertex);
                        }
                        layers[index].polygons.push(polygon);
                    }
                } else if matches!(kind, b"CURV" | b"PTCH" | b"MBAL" | b"BONE") {
                    stats.curves_skipped += 1;
                } else {
                    return Err(Error::invalid_input(format!(
                        "lwo: unsupported POLS face type `{}`; expected FACE, CURV, PTCH, MBAL or BONE",
                        String::from_utf8_lossy(kind)
                    )));
                }
            }
            b"PTAG" => {
                if chunk.len() < 4 {
                    return Err(Error::invalid_input("lwo: PTAG chunk is shorter than 4 bytes"));
                }
                let index = ensure_layer(&mut layers, &mut current_layer);
                if &chunk[0..4] == b"SURF" {
                    if (chunk.len() - 4) % 4 != 0 {
                        return Err(Error::invalid_input("lwo: SURF PTAG chunk has a partial pair"));
                    }
                    let pairs = (chunk.len() - 4) / 4;
                    for pair in 0..pairs {
                        let base = 4 + pair * 4;
                        let polygon = read_u16_be(chunk, base, "PTAG polygon")? as u32;
                        let surface = read_u16_be(chunk, base + 2, "PTAG surface")?;
                        layers[index].ptag_surf.insert(polygon, surface);
                    }
                }
            }
            b"VMAP" => {
                if chunk.len() < 6 {
                    return Err(Error::invalid_input("lwo: VMAP chunk is shorter than 6 bytes"));
                }
                let kind = &chunk[0..4];
                let dim = read_u16_be(chunk, 4, "VMAP dimension")? as usize;
                let (name, mut offset) = read_padded_string(chunk, 6, "VMAP name")?;
                let stride = 2 + dim * 4;
                if stride == 0 || (chunk.len() - offset) % stride != 0 {
                    return Err(Error::invalid_input(format!(
                        "lwo: VMAP chunk length {} does not match dimension {dim}",
                        chunk.len() - offset
                    )));
                }
                let index = ensure_layer(&mut layers, &mut current_layer);
                if kind == b"TXUV" && dim == 2 && layers[index].uv.is_none() {
                    let mut map: Vec<[f32; 2]> = Vec::new();
                    while offset < chunk.len() {
                        let (vertex, next) = read_vx(chunk, offset, "VMAP vertex index")?;
                        offset = next;
                        let u = read_f32_be(chunk, offset, "VMAP u")?;
                        let v = read_f32_be(chunk, offset + 4, "VMAP v")?;
                        offset += 8;
                        let vertex = vertex as usize;
                        if map.len() <= vertex {
                            map.resize(vertex + 1, [0.0, 0.0]);
                        }
                        map[vertex] = [u, v];
                    }
                    layers[index].uv = Some(map);
                    layers[index].uv_name = Some(name);
                }
            }
            b"SURF" => parse_surface(chunk, &mut surfaces)?,
            b"CLIP" => parse_clip(chunk, &mut clips)?,
            _ => {}
        }
    }
    for surface in surfaces.values_mut() {
        if surface.image.is_none() {
            if let Some(clip) = surface.image_clip {
                if let Some(name) = clips.get(&clip) {
                    surface.image = Some(name.clone());
                }
            }
        }
    }
    Ok((tags, layers, surfaces, stats))
}

fn ensure_layer(layers: &mut Vec<LwoLayer>, current: &mut Option<usize>) -> usize {
    if let Some(index) = *current {
        index
    } else {
        layers.push(LwoLayer::new("Layer 1".to_string()));
        *current = Some(layers.len() - 1);
        layers.len() - 1
    }
}

/// Imports one LightWave LWO2 model into an editable static document.
pub(crate) fn import_lwo_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let (tags, layers, surfaces, mut stats) = parse_lwo(bytes)?;
    let map = resource_map(root, resources);
    let mut document = MeshDocument::new();
    let mut report = ImportReport::default();

    let surface_slots = build_surface_slots(&tags, &surfaces, &mut document, &mut report, &map, strict)?;
    let mut used_definitions = BTreeSet::new();
    let mut used_objects = BTreeSet::new();
    let mut total_vertices = 0usize;
    let mut total_faces = 0usize;
    let mut total_uvs = 0usize;
    let mut added_objects = 0usize;

    for (layer_index, layer) in layers.iter().enumerate() {
        if layer.points.is_empty() || layer.polygons.is_empty() {
            stats.skipped_empty_layers += 1;
            continue;
        }
        let label = if layer.name.trim().is_empty() {
            format!("lwo_layer_{}", layer_index + 1)
        } else {
            layer.name.trim().to_string()
        };
        let mut mesh = Mesh::new();
        for point in &layer.points {
            mesh.add_vertex([point[0], point[1], -point[2]]);
        }
        let mut uvs: Vec<CornerUv> = Vec::new();
        let mut face_count = 0usize;
        for (polygon_index, polygon) in layer.polygons.iter().enumerate() {
            if polygon.len() < 3 {
                stats.degenerate_faces += 1;
                if strict {
                    return Err(Error::invalid_input(format!(
                        "lwo: layer `{label}` polygon {polygon_index} has fewer than 3 vertices"
                    )));
                }
                continue;
            }
            for vertex in polygon {
                if *vertex as usize >= layer.points.len() {
                    return Err(Error::invalid_input(format!(
                        "lwo: layer `{label}` polygon {polygon_index} references vertex {vertex} but only {} points exist",
                        layer.points.len()
                    )));
                }
            }
            let unique: BTreeSet<u32> = polygon.iter().copied().collect();
            if unique.len() < 3 {
                stats.degenerate_faces += 1;
                if strict {
                    return Err(Error::invalid_input(format!(
                        "lwo: layer `{label}` polygon {polygon_index} is degenerate"
                    )));
                }
                continue;
            }
            let material_slot = if let Some(tag_index) = layer.ptag_surf.get(&(polygon_index as u32)).copied() {
                match surface_slots.get(&tag_index).copied() {
                    Some(slot) => Some(slot),
                    None => {
                        stats.missing_surfaces += 1;
                        if strict {
                            return Err(Error::invalid_input(format!(
                                "lwo: layer `{label}` polygon {polygon_index} references surface tag {tag_index} that is not declared"
                            )));
                        }
                        None
                    }
                }
            } else {
                None
            };
            for corner_k in 1..polygon.len() - 1 {
                let source_corners = [0usize, corner_k, corner_k + 1];
                let ids = [
                    VertexId(polygon[0]),
                    VertexId(polygon[corner_k]),
                    VertexId(polygon[corner_k + 1]),
                ];
                let face = match mesh.add_face(&ids) {
                    Ok(face) => face,
                    Err(error) => {
                        stats.degenerate_faces += 1;
                        if strict {
                            return Err(Error::invalid_input(format!(
                                "lwo: layer `{label}` polygon {polygon_index}: {}",
                                error.message
                            )));
                        }
                        continue;
                    }
                };
                if let Some(slot) = material_slot {
                    mesh.set_material(face, slot)?;
                }
                if let Some(uv_map) = layer.uv.as_ref() {
                    for (output_corner, source_corner) in source_corners.iter().enumerate() {
                        let vertex = polygon[*source_corner] as usize;
                        match uv_map.get(vertex) {
                            Some(uv) if uv[0].is_finite() && uv[1].is_finite() => {
                                uvs.push(CornerUv { face, corner: output_corner as u32, uv: *uv });
                            }
                            _ => {
                                stats.invalid_uvs += 1;
                                if strict {
                                    return Err(Error::invalid_input(format!(
                                        "lwo: layer `{label}` polygon {polygon_index} has no finite UV for vertex {vertex}"
                                    )));
                                }
                            }
                        }
                    }
                }
                face_count += 1;
            }
        }
        if face_count == 0 {
            continue;
        }
        if !uvs.is_empty() {
            mesh.set_corner_uvs(&uvs)?;
        }
        let vertex_count = mesh.vertices().count();
        let definition_name = dedupe_name(&label, &used_definitions);
        used_definitions.insert(definition_name.clone());
        let object_name = dedupe_name(&label, &used_objects);
        used_objects.insert(object_name.clone());
        let definition = document.add_definition(&definition_name, mesh)?;
        document.add_object(&object_name, definition, Affine3::IDENTITY)?;
        total_vertices += vertex_count;
        total_faces += face_count;
        total_uvs += uvs.len();
        added_objects += 1;
    }
    if added_objects == 0 || document.objects().is_empty() {
        return Err(Error::invalid_input("lwo: model has no renderable polygon faces"));
    }
    if stats.curves_skipped > 0 {
        report.warnings.push(format!("lwo: skipped {} curve POLS chunk(s)", stats.curves_skipped));
    }
    if stats.skipped_empty_layers > 0 {
        report.warnings.push(format!("lwo: skipped {} empty layer(s)", stats.skipped_empty_layers));
    }
    if stats.degenerate_faces > 0 {
        report.warnings.push(format!("lwo: skipped {} degenerate polygon(s)", stats.degenerate_faces));
    }
    if stats.invalid_uvs > 0 {
        report.warnings.push(format!("lwo: {} polygon corner(s) had no finite UV coordinate", stats.invalid_uvs));
    }
    if stats.missing_surfaces > 0 {
        report.warnings.push(format!(
            "lwo: {} polygon(s) referenced an undeclared surface tag and used the default material",
            stats.missing_surfaces
        ));
    }
    report.definitions = document.definitions().len();
    report.objects = document.objects().len();
    report.materials = document.materials().len();
    report.vertices = total_vertices;
    report.faces = total_faces;
    report.uv_corners = total_uvs;
    report.textures = document.textures().len();
    Ok((document, report))
}

fn build_surface_slots(
    tags: &[String],
    surfaces: &BTreeMap<String, LwoSurface>,
    document: &mut MeshDocument,
    report: &mut ImportReport,
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
) -> Result<BTreeMap<u16, u16>, Error> {
    let mut slots = BTreeMap::new();
    for (index, tag) in tags.iter().enumerate() {
        let surface = surfaces.get(tag).cloned().unwrap_or_default();
        if let Some(image) = surface.image.as_deref() {
            if strict && find_resource(image, resources).is_none() {
                return Err(Error::invalid_input(format!(
                    "lwo: surface `{tag}` texture `{image}` could not be resolved"
                )));
            }
        }
        let color = [
            (surface.color[0] * surface.diffuse).clamp(0.0, 1.0),
            (surface.color[1] * surface.diffuse).clamp(0.0, 1.0),
            (surface.color[2] * surface.diffuse).clamp(0.0, 1.0),
        ];
        let alpha = (1.0 - surface.transparency).clamp(0.0, 1.0);
        let roughness = (1.0 - surface.glossiness.clamp(0.0, 1.0) * 0.9).clamp(0.04, 1.0);
        let slot = add_static_material(
            document,
            report,
            resources,
            &StaticMaterialSpec {
                name: tag,
                base_linear: srgb_rgba_to_linear(color, alpha),
                roughness,
                double_sided: true,
                texture_uri: surface.image.as_deref(),
            },
        )?;
        slots.insert(index as u16, slot);
    }
    Ok(slots)
}