//! Native Geomview OFF polygon mesh reader.
//!
//! Supports the plain `OFF` carrier plus the common header variants `COFF`
//! (per-vertex RGBA colours), `NOFF` (normals), `STOFF` (texture coordinates)
//! and their combinations. Polygons are fan-triangulated. Because document
//! materials bind per face, a face that carries an explicit face colour uses
//! it, otherwise a face whose corners all share one vertex colour uses that
//! colour; mixed-colour faces fall back to a neutral material and are counted
//! in the report instead of being averaged.

use std::collections::BTreeMap;

use geometry::Affine3;
use media_mesh::{CornerNormal, CornerUv, ImportReport, MaterialAlphaMode, Mesh, MeshDocument, VertexId};
use media_types::Error;

struct OffFlags {
    has_color: bool,
    has_normals: bool,
    has_uv: bool,
}

struct OffVertex {
    position: [f32; 3],
    normal: Option<[f32; 3]>,
    color: Option<[u8; 4]>,
    uv: Option<[f32; 2]>,
}

struct OffFace {
    indices: Vec<usize>,
    color: Option<[u8; 4]>,
}

/// Imports one OFF mesh into an editable document.
pub(crate) fn import_off_asset(bytes: &[u8], strict: bool) -> Result<(MeshDocument, ImportReport), Error> {
    let text = std::str::from_utf8(bytes).map_err(|error| Error::invalid_input(format!("off: file is not UTF-8: {error}")))?;
    let mut report = ImportReport::default();
    let records: Vec<(usize, Vec<String>)> = text
        .lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let stripped = line.split('#').next().unwrap_or("");
            let tokens: Vec<String> = stripped.split_ascii_whitespace().map(str::to_string).collect();
            if tokens.is_empty() { None } else { Some((index + 1, tokens)) }
        })
        .collect();
    if records.is_empty() {
        return Err(Error::invalid_input("off: file contains no records"));
    }

    let mut record_index = 0usize;
    let (first_line, first_tokens) = {
        let (line, tokens) = &records[0];
        (*line, tokens.clone())
    };
    let header = first_tokens[0].to_ascii_uppercase();
    if !header.ends_with("OFF") {
        return Err(Error::invalid_input(format!("off: expected an OFF header, found `{}`", first_tokens[0])));
    }
    let prefix = &header[..header.len() - 3];
    if prefix.chars().any(|character| character.is_ascii_digit()) {
        return Err(Error::invalid_input(format!("off: header variant `{}` is not supported (homogeneous 4D OFF is not mapped)", first_tokens[0])));
    }
    let mut remainder = String::new();
    let mut chars = prefix.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            'C' => remainder.push('C'),
            'N' => remainder.push('N'),
            'S' if chars.peek() == Some(&'T') => {
                chars.next();
                remainder.push_str("ST");
            }
            'T' => {
                return Err(Error::invalid_input(format!("off: header variant `{}` is not supported", first_tokens[0])));
            }
            other => {
                return Err(Error::invalid_input(format!("off: unsupported header variant character `{other}` in `{}`", first_tokens[0])));
            }
        }
    }
    let flags = OffFlags {
        has_color: remainder.contains('C'),
        has_normals: remainder.contains('N'),
        has_uv: remainder.contains("ST"),
    };

    let mut count_tokens: Vec<(usize, String)> = first_tokens
        .iter()
        .skip(1)
        .map(|token| (first_line, token.clone()))
        .collect();
    while count_tokens.len() < 3 {
        record_index += 1;
        let Some((line, tokens)) = records.get(record_index) else {
            return Err(Error::invalid_input("off: file ends before declaring vertex, face and edge counts"));
        };
        for token in tokens {
            count_tokens.push((*line, token.clone()));
        }
    }
    if count_tokens.len() > 3 {
        return Err(Error::invalid_input(format!(
            "off: header line declares unexpected trailing token `{}`",
            count_tokens[3].1
        )));
    }
    let parse_count = |(line, token): &(usize, String), label: &str| -> Result<usize, Error> {
        token
            .parse::<usize>()
            .map_err(|_| Error::invalid_input(format!("off: line {line}: {label} count `{token}` is not a non-negative integer")))
    };
    let vertex_count = parse_count(&count_tokens[0], "vertex")?;
    let face_count = parse_count(&count_tokens[1], "face")?;
    let _edge_count = parse_count(&count_tokens[2], "edge")?;
    record_index += 1;

    let mut vertices = Vec::new();
    vertices.reserve(vertex_count.min(1_000_000));
    for vertex_index in 0..vertex_count {
        let Some((line, tokens)) = records.get(record_index) else {
            return Err(Error::invalid_input(format!("off: file ends before vertex {vertex_index} of {vertex_count}")));
        };
        record_index += 1;
        vertices.push(parse_vertex(&tokens, *line, &flags)?);
    }

    let mut faces = Vec::new();
    faces.reserve(face_count.min(1_000_000));
    let mut extra_face_tokens = false;
    for face_index in 0..face_count {
        let Some((line, tokens)) = records.get(record_index) else {
            return Err(Error::invalid_input(format!("off: file ends before face {face_index} of {face_count}")));
        };
        record_index += 1;
        let corner_count = tokens[0]
            .parse::<usize>()
            .map_err(|_| Error::invalid_input(format!("off: line {line}: face corner count `{}` is not an integer", tokens[0])))?;
        if corner_count < 3 {
            if strict {
                return Err(Error::invalid_input(format!("off: line {line}: face {face_index} has fewer than three corners")));
            }
            report.warnings.push(format!("off: face {face_index} has fewer than three corners and was skipped"));
            continue;
        }
        if tokens.len() < corner_count + 1 {
            return Err(Error::invalid_input(format!(
                "off: line {line}: face {face_index} declares {corner_count} corners but has only {} indices",
                tokens.len() - 1
            )));
        }
        let mut indices = Vec::with_capacity(corner_count);
        for token in &tokens[1..=corner_count] {
            let index = token
                .parse::<usize>()
                .map_err(|_| Error::invalid_input(format!("off: line {line}: face {face_index} index `{token}` is not a non-negative integer")))?;
            if index >= vertices.len() {
                return Err(Error::invalid_input(format!(
                    "off: line {line}: face {face_index} references vertex {index} but only {} vertices are declared",
                    vertices.len()
                )));
            }
            indices.push(index);
        }
        let extras = &tokens[corner_count + 1..];
        let color = if flags.has_color && extras.len() >= 3 {
            Some(parse_color_tokens(&extras[..extras.len().min(4)], *line, "face colour")?)
        } else {
            if !extras.is_empty() {
                extra_face_tokens = true;
            }
            None
        };
        faces.push(OffFace { indices, color });
    }
    if extra_face_tokens {
        report.warnings.push("off: trailing tokens on face records are not mapped".into());
    }
    if record_index < records.len() {
        report.warnings.push(format!("off: {} trailing record(s) after the declared counts are ignored", records.len() - record_index));
    }
    if vertices.is_empty() || faces.is_empty() {
        return Err(Error::invalid_input("off: file has no renderable vertices or faces"));
    }

    let any_face_color = faces.iter().any(|face| face.color.is_some());
    let any_vertex_color = vertices.iter().any(|vertex| vertex.color.is_some());
    let mut material_slots: BTreeMap<[u8; 4], u16> = BTreeMap::new();
    let mut fallback_slot: Option<u16> = None;
    let mut mixed_vertex_color_faces = 0usize;

    let mut document = MeshDocument::new();
    if any_face_color || any_vertex_color {
        fallback_slot = Some(add_color_material(&mut document, [184, 184, 184, 255], "off_default")?);
    }
    let mut mesh = Mesh::new();
    let mut vertex_ids: Vec<Option<VertexId>> = vec![None; vertices.len()];
    let mut normal_samples: Vec<CornerNormal> = Vec::new();
    let mut uv_samples: Vec<CornerUv> = Vec::new();
    let mut skipped_faces = 0usize;
    let mut emitted_faces = 0usize;

    for face in &faces {
        let mut ids = Vec::with_capacity(face.indices.len());
        for index in &face.indices {
            let id = if let Some(id) = vertex_ids[*index] {
                id
            } else {
                let id = mesh.add_vertex(vertices[*index].position);
                vertex_ids[*index] = Some(id);
                id
            };
            ids.push(id);
        }
        let material = if let Some(color) = face.color {
            Some(ensure_color_material(&mut document, &mut material_slots, color)?)
        } else if any_vertex_color {
            let colors: Vec<Option<[u8; 4]>> = face.indices.iter().map(|index| vertices[*index].color).collect();
            if colors.iter().all(Option::is_some) {
                let first = colors[0].unwrap();
                if colors.iter().all(|color| *color == Some(first)) {
                    Some(ensure_color_material(&mut document, &mut material_slots, first)?)
                } else {
                    mixed_vertex_color_faces += 1;
                    fallback_slot
                }
            } else {
                fallback_slot
            }
        } else {
            None
        };
        for corner in 1..ids.len() - 1 {
            let triangle = [ids[0], ids[corner], ids[corner + 1]];
            if triangle[0] == triangle[1] || triangle[1] == triangle[2] || triangle[0] == triangle[2] {
                skipped_faces += 1;
                if strict {
                    return Err(Error::invalid_input("off: strict mode refuses a degenerate face"));
                }
                continue;
            }
            let id = mesh.add_face(&triangle).map_err(|error| Error::invalid_input(format!("off: {}", error.message)))?;
            if let Some(slot) = material {
                mesh.set_material(id, slot)?;
            }
            for (corner_slot, &source_index) in [face.indices[0], face.indices[corner], face.indices[corner + 1]].iter().enumerate() {
                let vertex = &vertices[source_index];
                if let Some(normal) = vertex.normal {
                    normal_samples.push(CornerNormal { face: id, corner: corner_slot as u32, normal });
                }
                if let Some(uv) = vertex.uv {
                    uv_samples.push(CornerUv { face: id, corner: corner_slot as u32, uv });
                }
            }
            emitted_faces += 1;
        }
    }
    if emitted_faces == 0 {
        return Err(Error::invalid_input("off: file has no usable non-degenerate faces"));
    }
    mesh.set_corner_normals(&normal_samples)?;
    mesh.set_corner_uvs(&uv_samples)?;

    let definition = document.add_definition("off", mesh)?;
    document.add_object("off", definition, Affine3::IDENTITY)?;

    report.definitions = document.definitions().len();
    report.objects = document.objects().len();
    report.materials = document.materials().len();
    report.vertices = document.definitions().iter().map(|entry| entry.mesh.vertices().count()).sum();
    report.faces = emitted_faces;
    report.uv_corners = uv_samples.len();
    report.textures = document.textures().len();
    if skipped_faces > 0 {
        report.warnings.push(format!("off: skipped {skipped_faces} degenerate face(s)"));
    }
    if mixed_vertex_color_faces > 0 {
        report.warnings.push(format!(
            "off: {mixed_vertex_color_faces} face(s) carry per-corner vertex colour variation that is not interpolated; a neutral material was used"
        ));
    }
    if any_vertex_color && !any_face_color {
        report.warnings.push("off: vertex colours are mapped only where every corner of a face has the same colour".into());
    }
    Ok((document, report))
}

fn parse_vertex(tokens: &[String], line: usize, flags: &OffFlags) -> Result<OffVertex, Error> {
    if tokens.len() < 3 {
        return Err(Error::invalid_input(format!("off: line {line}: vertex record needs at least three coordinates")));
    }
    let parse_float = |token: &str, label: &str| -> Result<f32, Error> {
        let value = token
            .parse::<f32>()
            .map_err(|_| Error::invalid_input(format!("off: line {line}: {label} `{token}` is not a number")))?;
        if !value.is_finite() {
            return Err(Error::invalid_input(format!("off: line {line}: {label} `{token}` is not finite")));
        }
        Ok(value)
    };
    let position = [
        parse_float(&tokens[0], "vertex x")?,
        parse_float(&tokens[1], "vertex y")?,
        parse_float(&tokens[2], "vertex z")?,
    ];
    let mut offset = 3usize;
    let mut normal = None;
    if flags.has_normals {
        if tokens.len() < offset + 3 {
            return Err(Error::invalid_input(format!("off: line {line}: vertex record is missing a normal")));
        }
        let raw = [
            parse_float(&tokens[offset], "vertex normal x")?,
            parse_float(&tokens[offset + 1], "vertex normal y")?,
            parse_float(&tokens[offset + 2], "vertex normal z")?,
        ];
        offset += 3;
        let length = (raw[0] * raw[0] + raw[1] * raw[1] + raw[2] * raw[2]).sqrt();
        if length > 1.0e-8 {
            normal = Some([raw[0] / length, raw[1] / length, raw[2] / length]);
        }
    }
    let mut uv = None;
    if flags.has_uv {
        if tokens.len() < offset + 2 {
            return Err(Error::invalid_input(format!("off: line {line}: vertex record is missing texture coordinates")));
        }
        uv = Some([
            parse_float(&tokens[offset], "vertex u")?,
            parse_float(&tokens[offset + 1], "vertex v")?,
        ]);
        offset += 2;
    }
    let color = if flags.has_color {
        let extras = &tokens[offset..];
        if extras.len() < 3 {
            return Err(Error::invalid_input(format!("off: line {line}: COFF vertex record is missing its colour")));
        }
        Some(parse_color_tokens(&extras[..extras.len().min(4)], line, "vertex colour")?)
    } else {
        None
    };
    Ok(OffVertex { position, normal, color, uv })
}

fn parse_color_tokens(tokens: &[String], line: usize, label: &str) -> Result<[u8; 4], Error> {
    let mut values = Vec::with_capacity(tokens.len());
    for token in tokens {
        let value = token
            .parse::<f32>()
            .map_err(|_| Error::invalid_input(format!("off: line {line}: {label} `{token}` is not a number")))?;
        if !value.is_finite() {
            return Err(Error::invalid_input(format!("off: line {line}: {label} `{token}` is not finite")));
        }
        values.push(value.clamp(0.0, 1.0));
    }
    let to_byte = |value: f32| (value * 255.0).round() as u8;
    let alpha = if values.len() >= 4 { to_byte(values[3]) } else { 255 };
    Ok([to_byte(values[0]), to_byte(values[1]), to_byte(values[2]), alpha])
}

fn add_color_material(document: &mut MeshDocument, color: [u8; 4], name: &str) -> Result<u16, Error> {
    let linear = crate::static_util::srgb_rgba_to_linear(
        [color[0] as f32 / 255.0, color[1] as f32 / 255.0, color[2] as f32 / 255.0],
        color[3] as f32 / 255.0,
    );
    let slot = document.add_material(name, &crate::common::color_hex(linear))?;
    document.set_material_base_factor(slot, Some(linear))?;
    document.set_material_pbr_factors(slot, Some(0.0), Some(0.75), None)?;
    let alpha_mode = if color[3] < 255 { MaterialAlphaMode::Blend } else { MaterialAlphaMode::Opaque };
    document.set_material_surface(slot, alpha_mode, 0.5, false)?;
    Ok(slot)
}

fn ensure_color_material(document: &mut MeshDocument, slots: &mut BTreeMap<[u8; 4], u16>, color: [u8; 4]) -> Result<u16, Error> {
    if let Some(slot) = slots.get(&color) {
        return Ok(*slot);
    }
    let name = format!("off_rgb_{:02x}{:02x}{:02x}{:02x}", color[0], color[1], color[2], color[3]);
    let slot = add_color_material(document, color, &name)?;
    slots.insert(color, slot);
    Ok(slot)
}