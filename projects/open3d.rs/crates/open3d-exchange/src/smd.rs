//! Valve StudioModel Data (`.smd`) reference mesh reader.
//!
//! Reads `version 1`, `nodes`, `skeleton`, and the static reference-pose
//! `triangles` block. Source triangles are clockwise when viewed from the active
//! side, so corner order is reversed to the document's CCW convention. SMD is
//! Z-up right-handed; positions and source normals are rotated with
//! `(x, y, z) -> (x, z, -y)`, and source top-left UVs are flipped to V-up.
//! Skeleton frames, bone weights and extra UV layers are validated and recorded
//! as static-mesh limitations instead of inventing an editable rig.

use std::collections::BTreeMap;
use std::path::Path;

use geometry::Affine3;
use media_mesh::{CornerNormal, CornerUv, ImportReport, Mesh, MeshDocument, VertexId};
use media_types::Error;

use crate::static_util::{
    StaticMaterialSpec, add_static_material, find_resource, resolve_texture_png,
};

#[derive(Clone, Debug)]
struct SmdVertex {
    position: [f32; 3],
    normal: [f32; 3],
    uv: [f32; 2],
}

#[derive(Clone, Debug)]
struct SmdTriangle {
    material: String,
    vertices: [SmdVertex; 3],
}

fn tokenize_line(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut escaped = false;
    for character in line.chars() {
        if escaped {
            current.push(character);
            escaped = false;
            continue;
        }
        if character == '\\' && in_quotes {
            escaped = true;
            continue;
        }
        if character == '"' {
            in_quotes = !in_quotes;
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            continue;
        }
        if character.is_whitespace() && !in_quotes {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            continue;
        }
        current.push(character);
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn strip_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut index = 0usize;
    while index + 1 < bytes.len() {
        if bytes[index] == b'/' && bytes[index + 1] == b'/' {
            return &line[..index];
        }
        index += 1;
    }
    line
}

fn number(token: Option<&String>, what: &str, line: usize) -> Result<f32, Error> {
    let token = token.ok_or_else(|| Error::invalid_input(format!("smd: line {line}: missing {what}")))?;
    let value: f32 = token
        .parse()
        .map_err(|_| Error::invalid_input(format!("smd: line {line}: {what} `{token}` is not a number")))?;
    if !value.is_finite() {
        return Err(Error::invalid_input(format!("smd: line {line}: {what} is not finite")));
    }
    Ok(value)
}

fn integer(token: Option<&String>, what: &str, line: usize) -> Result<i32, Error> {
    let token = token.ok_or_else(|| Error::invalid_input(format!("smd: line {line}: missing {what}")))?;
    token
        .parse()
        .map_err(|_| Error::invalid_input(format!("smd: line {line}: {what} `{token}` is not an integer")))
}

fn parse_skeleton(lines: &[(usize, String)], nodes: &BTreeMap<i32, String>, warnings: &mut Vec<String>) -> Result<(), Error> {
    let mut frames = 0usize;
    let mut index = 0usize;
    while index < lines.len() {
        let (line_no, line) = &lines[index];
        let tokens = tokenize_line(line);
        if tokens.is_empty() {
            index += 1;
            continue;
        }
        if tokens[0].eq_ignore_ascii_case("time") {
            let time = number(tokens.get(1), "time", *line_no)?;
            if !time.is_finite() || time < 0.0 {
                return Err(Error::invalid_input(format!("smd: line {line_no}: negative or non-finite skeleton time")));
            }
            frames += 1;
            index += 1;
            continue;
        }
        let bone = integer(tokens.first(), "bone id", *line_no)?;
        if !nodes.is_empty() && !nodes.contains_key(&bone) {
            return Err(Error::invalid_input(format!("smd: line {line_no}: skeleton references unknown bone {bone}")));
        }
        if tokens.len() < 7 {
            return Err(Error::invalid_input(format!("smd: line {line_no}: skeleton bone needs position and rotation")));
        }
        for (offset, what) in [(1, "position x"), (2, "position y"), (3, "position z"), (4, "rotation x"), (5, "rotation y"), (6, "rotation z")] {
            number(tokens.get(offset), what, *line_no)?;
        }
        index += 1;
    }
    if frames > 1 {
        warnings.push(format!("smd: {frames} skeleton frames were found; only the reference triangles are imported"));
    }
    Ok(())
}

fn parse_vertex(tokens: &[String], line: usize, nodes: &BTreeMap<i32, String>, strict: bool, extra_uv_warned: &mut bool) -> Result<SmdVertex, Error> {
    if tokens.len() < 9 {
        return Err(Error::invalid_input(format!("smd: line {line}: triangle vertex needs at least 9 fields")));
    }
    let bone = integer(tokens.first(), "parent bone", line)?;
    if !nodes.is_empty() && !nodes.contains_key(&bone) {
        return Err(Error::invalid_input(format!("smd: line {line}: triangle references unknown parent bone {bone}")));
    }
    let position = [
        number(tokens.get(1), "position x", line)?,
        number(tokens.get(2), "position y", line)?,
        number(tokens.get(3), "position z", line)?,
    ];
    let normal = [
        number(tokens.get(4), "normal x", line)?,
        number(tokens.get(5), "normal y", line)?,
        number(tokens.get(6), "normal z", line)?,
    ];
    let uv = [number(tokens.get(7), "u", line)?, number(tokens.get(8), "v", line)?];
    if let Some(raw_links) = tokens.get(9) {
        let link_count: usize = raw_links
            .parse()
            .map_err(|_| Error::invalid_input(format!("smd: line {line}: link count `{raw_links}` is not an integer")))?;
        let needed = 10usize
            .checked_add(link_count.checked_mul(2).ok_or_else(|| Error::invalid_input(format!("smd: line {line}: link count overflow")))?)
            .ok_or_else(|| Error::invalid_input(format!("smd: line {line}: link count overflow")))?;
        if tokens.len() < needed {
            return Err(Error::invalid_input(format!("smd: line {line}: declares {link_count} links but has fewer fields")));
        }
        for link in 0..link_count {
            let bone = integer(tokens.get(10 + link * 2), "link bone", line)?;
            if !nodes.is_empty() && !nodes.contains_key(&bone) {
                return Err(Error::invalid_input(format!("smd: line {line}: link references unknown bone {bone}")));
            }
            let weight = number(tokens.get(11 + link * 2), "link weight", line)?;
            if weight < 0.0 {
                return Err(Error::invalid_input(format!("smd: line {line}: negative link weight")));
            }
        }
        if tokens.len() > needed {
            let extra_uvs: usize = tokens[needed]
                .parse()
                .map_err(|_| Error::invalid_input(format!("smd: line {line}: extra UV count is not an integer")))?;
            if extra_uvs > 0 {
                *extra_uv_warned = true;
            }
        }
    }
    let _ = strict;
    Ok(SmdVertex { position, normal, uv })
}

fn material_label(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('\0');
    let basename = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    let stem = match basename.rsplit_once('.') {
        Some((stem, extension))
            if matches!(extension.to_ascii_lowercase().as_str(), "bmp" | "png" | "jpg" | "jpeg" | "tga" | "vtf") =>
        {
            stem
        }
        _ => basename,
    };
    if stem.trim().is_empty() { "smd_material".to_string() } else { stem.trim().to_string() }
}

fn resolve_texture_candidate(raw: &str, resources: &BTreeMap<String, Vec<u8>>) -> Option<String> {
    let cleaned = raw.trim().trim_matches('\0').replace('\\', "/");
    if cleaned.is_empty() {
        return None;
    }
    let (dir, basename) = match cleaned.rsplit_once('/') {
        Some((dir, basename)) => (format!("{dir}/"), basename),
        None => (String::new(), cleaned.as_str()),
    };
    let stem = basename.rsplit_once('.').map(|(stem, _)| stem).unwrap_or(basename);
    let mut candidates = vec![cleaned.clone()];
    if stem != basename {
        candidates.push(format!("{dir}{stem}"));
    }
    for extension in ["png", "jpg", "jpeg", "bmp", "tga"] {
        candidates.push(format!("{dir}{stem}.{extension}"));
        candidates.push(format!("{stem}.{extension}"));
    }
    candidates.into_iter().find(|candidate| find_resource(candidate, resources).is_some())
}

fn parse_smd(text: &str, strict: bool) -> Result<(Vec<SmdTriangle>, Vec<String>), Error> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut warnings = Vec::new();
    let mut nodes: BTreeMap<i32, String> = BTreeMap::new();
    let mut triangles = Vec::new();
    let mut saw_version = false;
    let mut extra_uv_warned = false;
    let mut index = 0usize;
    let lines: Vec<(usize, String)> = text
        .lines()
        .enumerate()
        .map(|(number, raw)| (number + 1, strip_comment(raw).trim().to_string()))
        .filter(|(_, line)| !line.is_empty())
        .collect();
    while index < lines.len() {
        let (line_number, line) = &lines[index];
        let tokens = tokenize_line(line);
        let Some(head) = tokens.first().map(|token| token.to_ascii_lowercase()) else {
            index += 1;
            continue;
        };
        match head.as_str() {
            "version" => {
                let version = integer(tokens.get(1), "version", *line_number)?;
                if !(1..=3).contains(&version) {
                    return Err(Error::invalid_input(format!("smd: unsupported version {version}")));
                }
                saw_version = true;
                index += 1;
            }
            "nodes" => {
                index += 1;
                let mut closed = false;
                while index < lines.len() {
                    let (number, raw) = &lines[index];
                    let tokens = tokenize_line(raw);
                    if tokens.len() == 1 && tokens[0].eq_ignore_ascii_case("end") {
                        closed = true;
                        index += 1;
                        break;
                    }
                    if tokens.len() < 3 {
                        return Err(Error::invalid_input(format!("smd: line {number}: node needs id, name and parent")));
                    }
                    let id = integer(tokens.first(), "node id", *number)?;
                    if nodes.insert(id, tokens[1].clone()).is_some() {
                        return Err(Error::invalid_input(format!("smd: line {number}: duplicate node id {id}")));
                    }
                    integer(tokens.get(2), "node parent", *number)?;
                    index += 1;
                }
                if !closed {
                    return Err(Error::invalid_input("smd: nodes block is missing `end`"));
                }
            }
            "skeleton" => {
                index += 1;
                let start = index;
                while index < lines.len() {
                    let (_, raw) = &lines[index];
                    let tokens = tokenize_line(raw);
                    if tokens.len() == 1 && tokens[0].eq_ignore_ascii_case("end") {
                        break;
                    }
                    index += 1;
                }
                if index >= lines.len() {
                    return Err(Error::invalid_input("smd: skeleton block is missing `end`"));
                }
                parse_skeleton(&lines[start..index], &nodes, &mut warnings)?;
                index += 1;
            }
            "triangles" => {
                index += 1;
                let mut closed = false;
                let mut current_material: Option<String> = None;
                while index < lines.len() {
                    let (material_line, raw_material) = &lines[index];
                    let material_tokens = tokenize_line(raw_material);
                    if material_tokens.len() == 1 && material_tokens[0].eq_ignore_ascii_case("end") {
                        closed = true;
                        index += 1;
                        break;
                    }
                    if material_tokens.len() == 1 {
                        let material = material_tokens[0].trim().to_string();
                        if material.is_empty() {
                            return Err(Error::invalid_input(format!("smd: line {material_line}: empty material name")));
                        }
                        current_material = Some(material);
                        index += 1;
                        continue;
                    }
                    let Some(material) = current_material.clone() else {
                        return Err(Error::invalid_input(format!(
                            "smd: line {material_line}: triangle appears before any material line"
                        )));
                    };
                    let mut vertices = Vec::with_capacity(3);
                    for corner in 0..3 {
                        let Some((line_number, raw)) = lines.get(index) else {
                            return Err(Error::invalid_input(format!("smd: triangles block ended inside a triangle after material `{material}` (corner {corner})")));
                        };
                        let tokens = tokenize_line(raw);
                        if tokens.len() == 1 && tokens[0].eq_ignore_ascii_case("end") {
                            return Err(Error::invalid_input(format!(
                                "smd: line {line_number}: triangles block ended inside a triangle after material `{material}`"
                            )));
                        }
                        let vertex = parse_vertex(&tokens, *line_number, &nodes, strict, &mut extra_uv_warned)?;
                        vertices.push(vertex);
                        index += 1;
                    }
                    let mut vertices = vertices.into_iter();
                    let vertices = [
                        vertices.next().expect("three vertices"),
                        vertices.next().expect("three vertices"),
                        vertices.next().expect("three vertices"),
                    ];
                    triangles.push(SmdTriangle { material, vertices });
                }
                if !closed {
                    return Err(Error::invalid_input("smd: triangles block is missing `end`"));
                }
            }
            "vertexanimation" => {
                warnings.push("smd: vertexanimation block is not imported".to_string());
                index += 1;
                while index < lines.len() {
                    let (_, raw) = &lines[index];
                    let tokens = tokenize_line(raw);
                    index += 1;
                    if tokens.len() == 1 && tokens[0].eq_ignore_ascii_case("end") {
                        break;
                    }
                }
            }
            other => {
                return Err(Error::invalid_input(format!(
                    "smd: line {line_number}: unsupported top-level keyword `{other}`"
                )));
            }
        }
    }
    if !saw_version {
        return Err(Error::invalid_input("smd: missing version header"));
    }
    if extra_uv_warned {
        warnings.push("smd: extra UV layers are not imported".to_string());
    }
    Ok((triangles, warnings))
}

fn smd_to_document(
    triangles: &[SmdTriangle],
    warnings: Vec<String>,
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
) -> Result<(MeshDocument, ImportReport), Error> {
    if triangles.is_empty() {
        return Err(Error::invalid_input("smd: no triangles were found"));
    }
    let mut report = ImportReport::default();
    report.warnings = warnings;
    let mut document = MeshDocument::new();
    let mut material_cache: BTreeMap<String, u16> = BTreeMap::new();
    let mut mesh = Mesh::new();
    let mut corner_uvs = Vec::new();
    let mut corner_normals = Vec::new();
    let mut normals_complete = true;
    let mut skipped_faces = 0usize;

    for (face_index, triangle) in triangles.iter().enumerate() {
        let order = [0usize, 2, 1];
        let mut vertex_ids = [VertexId(0); 3];
        let mut converted = Vec::with_capacity(3);
        for source_corner in 0..3 {
            let source = &triangle.vertices[source_corner];
            // Source SMD is Z-up; convert to document Y-up before reversing winding.
            let world = [source.position[0], source.position[2], -source.position[1]];
            let normal = [source.normal[0], source.normal[2], -source.normal[1]];
            let length = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
            if !length.is_finite() || length < 1e-6 {
                normals_complete = false;
            }
            converted.push((world, [normal[0] / length.max(1e-6), normal[1] / length.max(1e-6), normal[2] / length.max(1e-6)]));
        }
        if converted.iter().any(|(world, _)| !world.iter().all(|value| value.is_finite())) {
            return Err(Error::invalid_input(format!("smd: triangle {face_index} has a non-finite vertex")));
        }
        for corner in 0..3 {
            vertex_ids[corner] = mesh.add_vertex(converted[corner].0);
        }
        if vertex_ids[0] == vertex_ids[1] || vertex_ids[1] == vertex_ids[2] || vertex_ids[0] == vertex_ids[2] {
            skipped_faces += 1;
            continue;
        }
        let material_raw = triangle.material.trim().trim_matches('\0').to_string();
        let slot = if let Some(slot) = material_cache.get(&material_raw) {
            *slot
        } else {
            let resolved = resolve_texture_candidate(&material_raw, resources);
            if strict && resolved.is_none() {
                return Err(Error::invalid_input(format!(
                    "smd: material `{material_raw}` texture could not be resolved or decoded"
                )));
            }
            if let Some(candidate) = resolved.as_deref() {
                if strict && resolve_texture_png(candidate, resources).is_none() {
                    return Err(Error::invalid_input(format!(
                        "smd: material `{material_raw}` texture `{candidate}` could not be resolved or decoded"
                    )));
                }
            }
            let label = material_label(&material_raw);
            let name = if label.trim().is_empty() { "smd_material".to_string() } else { label };
            let slot = add_static_material(
                &mut document,
                &mut report,
                resources,
                &StaticMaterialSpec {
                    name: &name,
                    base_linear: [1.0, 1.0, 1.0, 1.0],
                    roughness: 0.75,
                    double_sided: true,
                    texture_uri: resolved.as_deref().or(Some(material_raw.as_str())),
                },
            )?;
            material_cache.insert(material_raw, slot);
            slot
        };
        let face_ids = [vertex_ids[order[0]], vertex_ids[order[1]], vertex_ids[order[2]]];
        let face = mesh
            .add_face(&face_ids)
            .map_err(|error| Error::invalid_input(format!("smd: triangle {face_index}: {}", error.message)))?;
        mesh.set_material(face, slot)?;
        for (output_corner, source_corner) in order.iter().enumerate() {
            let uv = triangle.vertices[*source_corner].uv;
            corner_uvs.push(CornerUv { face, corner: output_corner as u32, uv: [uv[0], 1.0 - uv[1]] });
            if normals_complete {
                corner_normals.push(CornerNormal {
                    face,
                    corner: output_corner as u32,
                    normal: converted[*source_corner].1,
                });
            }
        }
    }
    if mesh.face_count() == 0 {
        return Err(Error::invalid_input("smd: all triangles were degenerate"));
    }
    if !normals_complete {
        report.warnings.push("smd: one or more vertex normals were zero or invalid; corner normals were not authored".to_string());
        corner_normals.clear();
    }
    if !corner_normals.is_empty() {
        mesh.set_corner_normals(&corner_normals)?;
    }
    mesh.set_corner_uvs(&corner_uvs)?;
    if skipped_faces > 0 {
        report.warnings.push(format!("smd: skipped {skipped_faces} degenerate triangle(s)"));
    }
    let definition = document.add_definition("smd_ref", mesh)?;
    document.add_object("smd_ref", definition, Affine3::IDENTITY)?;
    report.definitions = document.definitions().len();
    report.objects = document.objects().len();
    report.materials = document.materials().len();
    report.vertices = document.definitions().iter().map(|entry| entry.mesh.vertices().count()).sum();
    report.faces = triangles.len() - skipped_faces;
    report.uv_corners = corner_uvs.len();
    report.textures = document.textures().len();
    Ok((document, report))
}

/// Imports one Valve `.smd` reference mesh into a fresh document.
pub(crate) fn import_smd_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    resource_root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let map = crate::static_util::resource_map(resource_root, resources);
    let text = std::str::from_utf8(bytes).map_err(|error| Error::invalid_input(format!("smd: the file is not UTF-8: {error}")))?;
    let (triangles, warnings) = parse_smd(text, strict)?;
    smd_to_document(&triangles, warnings, &map, strict)
}