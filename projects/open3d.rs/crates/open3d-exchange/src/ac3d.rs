//! Native AC3D (`.ac`) text scene reader.
//!
//! AC3D stores a hierarchy of `world`/`group` containers and `poly` meshes with
//! per-object location, a 3x3 rotation/scale matrix, texture repeat/offset and
//! indexed polygon surfaces. Materials are declared once at the top of the file
//! and referenced by index. This adapter flattens the hierarchy into
//! world-transformed static meshes, fans polygons into triangles, maps
//! per-corner texture coordinates (applying `texrep`/`texoff`) and binds
//! referenced textures through the shared resource map.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use geometry::Affine3;
use media_mesh::{CornerUv, ImportReport, Mesh, MeshDocument, VertexId};
use media_types::Error;

use crate::static_util::{
    StaticMaterialSpec, add_static_material, dedupe_name, find_resource, resource_map, srgb_rgba_to_linear,
};

#[derive(Clone, Debug)]
struct AcMaterial {
    name: String,
    diffuse: [f32; 3],
    alpha: f32,
    shininess: f32,
}

impl Default for AcMaterial {
    fn default() -> Self {
        Self { name: String::new(), diffuse: [0.8, 0.8, 0.8], alpha: 1.0, shininess: 0.0 }
    }
}

#[derive(Clone, Copy, Debug)]
struct Mat3 {
    m: [[f32; 3]; 3],
}

impl Mat3 {
    fn identity() -> Self {
        Self { m: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] }
    }

    fn multiply(&self, other: &Self) -> Self {
        let mut result = [[0.0f32; 3]; 3];
        for row in 0..3 {
            for column in 0..3 {
                result[row][column] = (0..3).map(|k| self.m[row][k] * other.m[k][column]).sum();
            }
        }
        Self { m: result }
    }

    fn apply(&self, point: [f32; 3]) -> [f32; 3] {
        [
            self.m[0][0] * point[0] + self.m[0][1] * point[1] + self.m[0][2] * point[2],
            self.m[1][0] * point[0] + self.m[1][1] * point[1] + self.m[1][2] * point[2],
            self.m[2][0] * point[0] + self.m[2][1] * point[1] + self.m[2][2] * point[2],
        ]
    }

    fn determinant(&self) -> f32 {
        self.m[0][0] * (self.m[1][1] * self.m[2][2] - self.m[1][2] * self.m[2][1])
            - self.m[0][1] * (self.m[1][0] * self.m[2][2] - self.m[1][2] * self.m[2][0])
            + self.m[0][2] * (self.m[1][0] * self.m[2][1] - self.m[1][1] * self.m[2][0])
    }
}

/// Affine transform applied as `p' = linear * p + translation` (column vectors).
#[derive(Clone, Copy, Debug)]
struct Affine {
    linear: Mat3,
    translation: [f32; 3],
}

impl Affine {
    fn identity() -> Self {
        Self { linear: Mat3::identity(), translation: [0.0; 3] }
    }

    fn compose(&self, child: &Self) -> Self {
        let linear = self.linear.multiply(&child.linear);
        let rotated = self.linear.apply(child.translation);
        Self {
            linear,
            translation: [
                rotated[0] + self.translation[0],
                rotated[1] + self.translation[1],
                rotated[2] + self.translation[2],
            ],
        }
    }

    fn apply(&self, point: [f32; 3]) -> [f32; 3] {
        let rotated = self.linear.apply(point);
        [
            rotated[0] + self.translation[0],
            rotated[1] + self.translation[1],
            rotated[2] + self.translation[2],
        ]
    }
}

#[derive(Clone, Debug)]
struct AcRef {
    vertex: usize,
    uv: Option<[f32; 2]>,
}

#[derive(Clone, Debug)]
struct AcSurface {
    flags: u32,
    material: Option<usize>,
    refs: Vec<AcRef>,
}

#[derive(Clone, Debug)]
struct AcObject {
    name: String,
    texture: String,
    texrep: [f32; 2],
    texoff: [f32; 2],
    vertices: Vec<[f32; 3]>,
    surfaces: Vec<AcSurface>,
}

struct AcShape {
    name: String,
    object: AcObject,
    transform: Affine,
}

struct AcScene {
    materials: Vec<AcMaterial>,
    shapes: Vec<AcShape>,
    warnings: Vec<String>,
}

/// Imports one AC3D text scene into an editable document.
pub(crate) fn import_ac3d_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let text = std::str::from_utf8(bytes)
        .map_err(|error| Error::invalid_input(format!("ac3d: file is not UTF-8: {error}")))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let scene = parse_ac3d_scene(text, strict)?;
    let map = resource_map(root, resources);
    build_ac3d_document(scene, &map, strict)
}

fn parse_ac3d_scene(text: &str, strict: bool) -> Result<AcScene, Error> {
    let records: Vec<(usize, String)> = text
        .lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') { None } else { Some((index + 1, trimmed.to_string())) }
        })
        .collect();
    if records.is_empty() {
        return Err(Error::invalid_input("ac3d: file contains no records"));
    }
    if !records[0].1.starts_with("AC3D") {
        return Err(Error::invalid_input(format!(
            "ac3d: expected an `AC3D` header, found `{}`",
            records[0].1
        )));
    }
    let mut scene = AcScene {
        materials: Vec::new(),
        shapes: Vec::new(),
        warnings: Vec::new(),
    };
    let mut index = 1usize;
    let mut ignored_top = BTreeSet::new();
    while index < records.len() {
        let (line, raw) = &records[index];
        let tokens = tokenize(raw);
        let Some(first) = tokens.first() else {
            index += 1;
            continue;
        };
        match first.to_ascii_uppercase().as_str() {
            "MATERIAL" => {
                let material = parse_material(&tokens, *line)?;
                scene.materials.push(material);
                index += 1;
                if let Some((_, next)) = records.get(index) {
                    let next_tokens = tokenize(next);
                    if next_tokens.first().is_some_and(|token| token.eq_ignore_ascii_case("data")) {
                        let count = next_tokens.get(1).and_then(|token| token.parse::<usize>().ok()).unwrap_or(0);
                        index += 1;
                        skip_data_payload(&records, &mut index, count);
                    }
                }
            }
            "OBJECT" => {
                parse_object(&records, &mut index, Affine::identity(), &mut scene, strict)?;
            }
            other => {
                if ignored_top.insert(other.to_string()) {
                    scene.warnings.push(format!("ac3d: top-level record `{other}` is not mapped"));
                }
                index += 1;
            }
        }
    }
    Ok(scene)
}

fn skip_data_payload(records: &[(usize, String)], index: &mut usize, mut remaining: usize) {
    while *index < records.len() && remaining > 0 {
        let length = records[*index].1.len() + 1;
        *index += 1;
        remaining = remaining.saturating_sub(length);
    }
}

fn parse_material(tokens: &[String], line: usize) -> Result<AcMaterial, Error> {
    let mut material = AcMaterial::default();
    if let Some(name) = tokens.get(1) {
        material.name = name.clone();
    }
    let mut cursor = 2usize;
    while cursor < tokens.len() {
        let key = tokens[cursor].to_ascii_lowercase();
        match key.as_str() {
            "rgb" => {
                let values = parse_float_slice(tokens, cursor + 1, 3, line, "material rgb")?;
                material.diffuse = [values[0].clamp(0.0, 1.0), values[1].clamp(0.0, 1.0), values[2].clamp(0.0, 1.0)];
                cursor += 4;
            }
            "amb" | "emis" | "spec" => {
                parse_float_slice(tokens, cursor + 1, 3, line, "material component")?;
                cursor += 4;
            }
            "shi" => {
                let values = parse_float_slice(tokens, cursor + 1, 1, line, "material shininess")?;
                material.shininess = values[0].clamp(0.0, 128.0);
                cursor += 2;
            }
            "trans" => {
                let values = parse_float_slice(tokens, cursor + 1, 1, line, "material transparency")?;
                material.alpha = (1.0 - values[0].clamp(0.0, 1.0)).clamp(0.0, 1.0);
                cursor += 2;
            }
            "data" => break,
            _ => cursor += 1,
        }
    }
    Ok(material)
}

fn parse_float_slice(tokens: &[String], start: usize, count: usize, line: usize, label: &str) -> Result<Vec<f32>, Error> {
    if tokens.len() < start + count {
        return Err(Error::invalid_input(format!("ac3d: line {line}: {label} expects {count} numbers")));
    }
    let mut values = Vec::with_capacity(count);
    for token in &tokens[start..start + count] {
        let value = token
            .parse::<f32>()
            .map_err(|_| Error::invalid_input(format!("ac3d: line {line}: {label} token `{token}` is not a number")))?;
        if !value.is_finite() {
            return Err(Error::invalid_input(format!("ac3d: line {line}: {label} token `{token}` is not finite")));
        }
        values.push(value);
    }
    Ok(values)
}

fn parse_object(
    records: &[(usize, String)],
    index: &mut usize,
    parent: Affine,
    scene: &mut AcScene,
    strict: bool,
) -> Result<(), Error> {
    let (line, raw) = records
        .get(*index)
        .ok_or_else(|| Error::invalid_input("ac3d: expected an OBJECT record"))?;
    let tokens = tokenize(raw);
    if !tokens.first().is_some_and(|token| token.eq_ignore_ascii_case("OBJECT")) {
        return Err(Error::invalid_input(format!("ac3d: line {line}: expected `OBJECT <type>`")));
    }
    let kind = tokens.get(1).map(|value| value.to_ascii_lowercase()).unwrap_or_default();
    *index += 1;

    let mut name = String::new();
    let mut texture = String::new();
    let mut texrep = [1.0f32, 1.0];
    let mut texoff = [0.0f32, 0.0];
    let mut local_translation = [0.0f32; 3];
    let mut rotation = Mat3::identity();
    let mut scale = [1.0f32; 3];
    let mut vertices: Vec<[f32; 3]> = Vec::new();
    let mut surfaces: Vec<AcSurface> = Vec::new();
    let mut kids = 0usize;
    let mut saw_kids = false;
    let mut unknown_props = BTreeSet::new();

    while *index < records.len() {
        let (line, raw) = &records[*index];
        let line_tokens = tokenize(raw);
        let Some(first) = line_tokens.first() else {
            *index += 1;
            continue;
        };
        let key = first.to_ascii_lowercase();
        if key == "object" {
            break;
        }
        *index += 1;
        match key.as_str() {
            "name" => name = line_tokens[1..].join(" "),
            "data" => {
                let count = line_tokens.get(1).and_then(|token| token.parse::<usize>().ok()).unwrap_or(0);
                skip_data_payload(records, index, count);
            }
            "texture" => texture = line_tokens[1..].join(" "),
            "texrep" => {
                let values = parse_float_slice(&line_tokens, 1, 2, *line, "texrep")?;
                texrep = [values[0], values[1]];
            }
            "texoff" => {
                let values = parse_float_slice(&line_tokens, 1, 2, *line, "texoff")?;
                texoff = [values[0], values[1]];
            }
            "loc" => {
                let values = parse_float_slice(&line_tokens, 1, 3, *line, "loc")?;
                local_translation = [values[0], values[1], values[2]];
            }
            "rot" => {
                let values = parse_float_slice(&line_tokens, 1, line_tokens.len().saturating_sub(1), *line, "rot")?;
                if values.len() == 9 {
                    // AC3D stores the 3x3 matrix column-major: rows are
                    // [r0 r3 r6; r1 r4 r7; r2 r5 r8].
                    rotation = Mat3 {
                        m: [
                            [values[0], values[3], values[6]],
                            [values[1], values[4], values[7]],
                            [values[2], values[5], values[8]],
                        ],
                    };
                } else if values.len() == 3 {
                    rotation = euler_matrix_degrees(values[0], values[1], values[2]);
                } else {
                    return Err(Error::invalid_input(format!(
                        "ac3d: line {line}: rot expects 9 matrix values or 3 Euler angles, found {}",
                        values.len()
                    )));
                }
            }
            "scale" => {
                let values = parse_float_slice(&line_tokens, 1, 3, *line, "scale")?;
                if values.iter().any(|value| value.abs() <= 1.0e-12) {
                    return Err(Error::invalid_input(format!("ac3d: line {line}: scale has a zero component")));
                }
                scale = [values[0], values[1], values[2]];
            }
            "crease" | "subdiv" | "url" | "hidden" | "locked" | "folded" => {}
            "numvert" => {
                let count = line_tokens
                    .get(1)
                    .and_then(|token| token.parse::<usize>().ok())
                    .ok_or_else(|| Error::invalid_input(format!("ac3d: line {line}: numvert needs a count")))?;
                vertices.clear();
                vertices.reserve(count);
                for vertex_index in 0..count {
                    let Some((vertex_line, vertex_raw)) = records.get(*index) else {
                        return Err(Error::invalid_input(format!(
                            "ac3d: line {line}: object declares {count} vertices but file ended at vertex {vertex_index}"
                        )));
                    };
                    let vertex_tokens = tokenize(vertex_raw);
                    let values = parse_float_slice(&vertex_tokens, 0, 3, *vertex_line, "vertex")?;
                    vertices.push([values[0], values[1], values[2]]);
                    *index += 1;
                }
            }
            "numsurf" => {
                let count = line_tokens
                    .get(1)
                    .and_then(|token| token.parse::<usize>().ok())
                    .ok_or_else(|| Error::invalid_input(format!("ac3d: line {line}: numsurf needs a count")))?;
                surfaces.clear();
                surfaces.reserve(count);
                for surface_index in 0..count {
                    let Some((surf_line, surf_raw)) = records.get(*index) else {
                        return Err(Error::invalid_input(format!(
                            "ac3d: line {line}: object declares {count} surfaces but file ended at surface {surface_index}"
                        )));
                    };
                    let surf_tokens = tokenize(surf_raw);
                    if !surf_tokens.first().is_some_and(|token| token.eq_ignore_ascii_case("SURF")) {
                        return Err(Error::invalid_input(format!(
                            "ac3d: line {surf_line}: expected `SURF <flags>` for surface {surface_index}"
                        )));
                    }
                    let flags_token = surf_tokens.get(1).ok_or_else(|| {
                        Error::invalid_input(format!("ac3d: line {surf_line}: SURF needs a flags value"))
                    })?;
                    let flags = parse_ac_uint(flags_token)
                        .ok_or_else(|| Error::invalid_input(format!("ac3d: line {surf_line}: bad SURF flags `{flags_token}`")))?;
                    *index += 1;
                    let mut material: Option<usize> = None;
                    let mut refs: Vec<AcRef> = Vec::new();
                    let mut saw_refs = false;
                    while *index < records.len() {
                        let (prop_line, prop_raw) = &records[*index];
                        let prop_tokens = tokenize(prop_raw);
                        let Some(prop_key) = prop_tokens.first() else {
                            *index += 1;
                            continue;
                        };
                        let prop_lower = prop_key.to_ascii_lowercase();
                        if prop_lower == "surf" || prop_lower == "numsurf" || prop_lower == "numvert" || prop_lower == "kids" {
                            break;
                        }
                        if prop_lower == "mat" {
                            let raw_index = prop_tokens
                                .get(1)
                                .and_then(|token| token.parse::<i64>().ok())
                                .ok_or_else(|| Error::invalid_input(format!("ac3d: line {prop_line}: mat needs an integer")))?;
                            material = if raw_index < 0 { None } else { Some(raw_index as usize) };
                            *index += 1;
                        } else if prop_lower == "refs" {
                            let count = prop_tokens
                                .get(1)
                                .and_then(|token| token.parse::<usize>().ok())
                                .ok_or_else(|| Error::invalid_input(format!("ac3d: line {prop_line}: refs needs a count")))?;
                            *index += 1;
                            refs.clear();
                            refs.reserve(count);
                            for ref_index in 0..count {
                                let Some((ref_line, ref_raw)) = records.get(*index) else {
                                    return Err(Error::invalid_input(format!(
                                        "ac3d: line {prop_line}: surface declares {count} refs but file ended at ref {ref_index}"
                                    )));
                                };
                                let ref_tokens = tokenize(ref_raw);
                                if ref_tokens.is_empty() {
                                    return Err(Error::invalid_input(format!("ac3d: line {ref_line}: empty ref record")));
                                }
                                let offset = if ref_tokens[0].eq_ignore_ascii_case("v") { 1 } else { 0 };
                                let vertex_token = ref_tokens.get(offset).ok_or_else(|| {
                                    Error::invalid_input(format!("ac3d: line {ref_line}: ref has no vertex index"))
                                })?;
                                let vertex = vertex_token.parse::<usize>().map_err(|_| {
                                    Error::invalid_input(format!("ac3d: line {ref_line}: ref vertex `{vertex_token}` is not a non-negative integer"))
                                })?;
                                if vertex >= vertices.len() {
                                    return Err(Error::invalid_input(format!(
                                        "ac3d: line {ref_line}: ref vertex {vertex} is out of range for {} vertices",
                                        vertices.len()
                                    )));
                                }
                                let uv = if ref_tokens.len() >= offset + 3 {
                                    let u = ref_tokens[offset + 1].parse::<f32>().map_err(|_| {
                                        Error::invalid_input(format!("ac3d: line {ref_line}: ref u is not a number"))
                                    })?;
                                    let v = ref_tokens[offset + 2].parse::<f32>().map_err(|_| {
                                        Error::invalid_input(format!("ac3d: line {ref_line}: ref v is not a number"))
                                    })?;
                                    if !u.is_finite() || !v.is_finite() {
                                        return Err(Error::invalid_input(format!("ac3d: line {ref_line}: ref UV is not finite")));
                                    }
                                    Some([u, v])
                                } else {
                                    None
                                };
                                refs.push(AcRef { vertex, uv });
                                *index += 1;
                            }
                            saw_refs = true;
                            break;
                        } else {
                            if prop_lower != "shader" && prop_lower != "smooth" {
                                unknown_props.insert(prop_lower);
                            }
                            *index += 1;
                        }
                    }
                    if !saw_refs {
                        return Err(Error::invalid_input(format!(
                            "ac3d: line {surf_line}: surface {surface_index} has no refs section"
                        )));
                    }
                    surfaces.push(AcSurface { flags, material, refs });
                }
            }
            "kids" => {
                kids = line_tokens
                    .get(1)
                    .and_then(|token| token.parse::<usize>().ok())
                    .ok_or_else(|| Error::invalid_input(format!("ac3d: line {line}: kids needs a count")))?;
                saw_kids = true;
                break;
            }
            other => {
                if unknown_props.insert(other.to_string()) && strict {
                    return Err(Error::invalid_input(format!("ac3d: line {line}: unsupported object token `{other}`")));
                }
            }
        }
    }

    let mut linear = rotation;
    for (row, factor) in scale.iter().enumerate() {
        for value in &mut linear.m[row] {
            *value *= *factor;
        }
    }
    let local = Affine { linear, translation: local_translation };
    let world = parent.compose(&local);

    let mapped_kind = matches!(kind.as_str(), "world" | "group" | "poly" | "light" | "camera");
    if !mapped_kind {
        scene.warnings.push(format!("ac3d: object type `{kind}` is not mapped"));
    }
    if kind == "poly" {
        if vertices.is_empty() || surfaces.is_empty() {
            scene.warnings.push(format!(
                "ac3d: polygon object `{}` has no surfaces or vertices and was skipped",
                if name.trim().is_empty() { "<unnamed>" } else { name.trim() }
            ));
        } else {
            scene.shapes.push(AcShape {
                name: if name.trim().is_empty() { "ac3d_object".to_string() } else { name.trim().to_string() },
                object: AcObject { name: name.clone(), texture, texrep, texoff, vertices, surfaces },
                transform: world,
            });
        }
    } else if kind == "light" || kind == "camera" {
        scene.warnings.push(format!("ac3d: {kind} objects are not imported"));
    }
    if !unknown_props.is_empty() {
        for token in unknown_props {
            scene.warnings.push(format!("ac3d: object token `{token}` is not mapped"));
        }
    }
    if saw_kids {
        for _ in 0..kids {
            if *index >= records.len() {
                return Err(Error::invalid_input("ac3d: object declares more children than the file contains"));
            }
            let next_tokens = tokenize(&records[*index].1);
            if !next_tokens.first().is_some_and(|token| token.eq_ignore_ascii_case("OBJECT")) {
                return Err(Error::invalid_input(format!(
                    "ac3d: line {}: expected child OBJECT",
                    records[*index].0
                )));
            }
            parse_object(records, index, world, scene, strict)?;
        }
    }
    Ok(())
}

fn parse_ac_uint(token: &str) -> Option<u32> {
    let trimmed = token.trim();
    if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).ok()
    } else {
        trimmed.parse::<u32>().ok()
    }
}

fn euler_matrix_degrees(x: f32, y: f32, z: f32) -> Mat3 {
    let (sx, cx) = (x.to_radians()).sin_cos();
    let (sy, cy) = (y.to_radians()).sin_cos();
    let (sz, cz) = (z.to_radians()).sin_cos();
    let rx = Mat3 { m: [[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]] };
    let ry = Mat3 { m: [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]] };
    let rz = Mat3 { m: [[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]] };
    rz.multiply(&ry).multiply(&rx)
}

fn tokenize(line: &str) -> Vec<String> {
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

fn build_ac3d_document(
    scene: AcScene,
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
) -> Result<(MeshDocument, ImportReport), Error> {
    if scene.shapes.is_empty() {
        return Err(Error::invalid_input("ac3d: scene contains no renderable polygon objects"));
    }
    let mut report = ImportReport::default();
    report.warnings.extend(scene.warnings);
    let mut document = MeshDocument::new();
    let mut material_cache: BTreeMap<String, u16> = BTreeMap::new();
    let mut used_definitions = BTreeSet::new();
    let mut used_objects = BTreeSet::new();
    let mut skipped_faces = 0usize;
    let mut skipped_lines = 0usize;
    let mut emitted_faces = 0usize;
    let mut total_uvs = 0usize;
    let mut shape_counter = 0usize;
    let mut bad_material_warned = false;

    for shape in &scene.shapes {
        shape_counter += 1;
        let object = &shape.object;
        let label = if shape.name.trim().is_empty() {
            format!("ac3d_object_{shape_counter}")
        } else if shape.name == "ac3d_object" && !object.name.trim().is_empty() {
            object.name.trim().to_string()
        } else {
            shape.name.trim().to_string()
        };
        let flip_winding = shape.transform.linear.determinant() < 0.0;
        let mut mesh = Mesh::new();
        let mut vertex_ids: Vec<VertexId> = Vec::with_capacity(object.vertices.len());
        for vertex in &object.vertices {
            let world = shape.transform.apply(*vertex);
            if !world.iter().all(|value| value.is_finite()) {
                return Err(Error::invalid_input(format!(
                    "ac3d: object `{label}` produced a non-finite transformed vertex"
                )));
            }
            vertex_ids.push(mesh.add_vertex(world));
        }
        let mut uv_samples: Vec<CornerUv> = Vec::new();
        let mut shape_skipped = 0usize;
        let texture = object.texture.trim().trim_matches('\0').to_string();
        for (surface_index, surface) in object.surfaces.iter().enumerate() {
            let surface_type = surface.flags & 0x0f;
            if surface_type != 0 {
                // 1 = closed line, 2 = line: line primitives have no surface geometry.
                if surface_type <= 2 {
                    skipped_lines += 1;
                } else {
                    report.warnings.push(format!(
                        "ac3d: object `{label}` surface {surface_index} uses unsupported surface type {surface_type} and was skipped"
                    ));
                }
                continue;
            }
            if surface.refs.len() < 3 {
                shape_skipped += 1;
                continue;
            }
            let material_key = {
                let material_index = match surface.material {
                    Some(index) if index < scene.materials.len() => Some(index),
                    Some(index) => {
                        if !bad_material_warned {
                            bad_material_warned = true;
                            report.warnings.push(format!(
                                "ac3d: object `{label}` references missing material {index}; a default material was used"
                            ));
                        }
                        None
                    }
                    None => None,
                };
                let key = format!(
                    "{}|{}",
                    material_index.map(|value| value.to_string()).unwrap_or_else(|| "-".to_string()),
                    texture
                );
                if let Some(slot) = material_cache.get(&key) {
                    *slot
                } else {
                    let (name, diffuse, alpha, shininess) = match material_index {
                        Some(index) => {
                            let material = &scene.materials[index];
                            (
                                if material.name.trim().is_empty() {
                                    format!("ac3d_material_{index}")
                                } else {
                                    material.name.clone()
                                },
                                material.diffuse,
                                material.alpha,
                                material.shininess,
                            )
                        }
                        None => ("ac3d_default".to_string(), [0.8, 0.8, 0.8], 1.0, 0.0),
                    };
                    let texture_uri = if texture.is_empty() { None } else { Some(texture.as_str()) };
                    if strict && texture_uri.is_some() && find_resource(texture.as_str(), resources).is_none() {
                        return Err(Error::invalid_input(format!(
                            "ac3d: object `{label}` texture `{texture}` could not be resolved"
                        )));
                    }
                    let linear = srgb_rgba_to_linear(diffuse, alpha);
                    let roughness = (1.0 - (shininess / 128.0).clamp(0.0, 1.0) * 0.9).clamp(0.04, 1.0);
                    let slot = add_static_material(
                        &mut document,
                        &mut report,
                        resources,
                        &StaticMaterialSpec {
                            name: &name,
                            base_linear: linear,
                            roughness,
                            double_sided: true,
                            texture_uri,
                        },
                    )?;
                    material_cache.insert(key, slot);
                    slot
                }
            };
            let count = surface.refs.len();
            let order: Vec<usize> = if flip_winding { (0..count).rev().collect() } else { (0..count).collect() };
            let mut ordered_ids = Vec::with_capacity(count);
            let mut ordered_uvs: Vec<Option<[f32; 2]>> = Vec::with_capacity(count);
            for corner in &order {
                let reference = &surface.refs[*corner];
                ordered_ids.push(vertex_ids[reference.vertex]);
                ordered_uvs.push(reference.uv.map(|uv| {
                    [uv[0] * object.texrep[0] + object.texoff[0], uv[1] * object.texrep[1] + object.texoff[1]]
                }));
            }
            for corner in 1..count - 1 {
                let triangle = [ordered_ids[0], ordered_ids[corner], ordered_ids[corner + 1]];
                if triangle[0] == triangle[1] || triangle[1] == triangle[2] || triangle[0] == triangle[2] {
                    shape_skipped += 1;
                    if strict {
                        return Err(Error::invalid_input(format!(
                            "ac3d: object `{label}` surface {surface_index} is degenerate"
                        )));
                    }
                    continue;
                }
                let face = mesh
                    .add_face(&triangle)
                    .map_err(|error| Error::invalid_input(format!("ac3d: object `{label}`: {}", error.message)))?;
                mesh.set_material(face, material_key)?;
                for (output_corner, source_corner) in [0usize, corner, corner + 1].iter().enumerate() {
                    if let Some(uv) = ordered_uvs[*source_corner] {
                        uv_samples.push(CornerUv { face, corner: output_corner as u32, uv });
                    }
                }
                emitted_faces += 1;
            }
        }
        if shape_skipped > 0 {
            skipped_faces += shape_skipped;
        }
        if mesh.face_count() == 0 {
            report.warnings.push(format!("ac3d: object `{label}` has no renderable faces and was skipped"));
            continue;
        }
        mesh.set_corner_uvs(&uv_samples)?;
        total_uvs += uv_samples.len();
        let definition_name = dedupe_name(&label, &used_definitions);
        used_definitions.insert(definition_name.clone());
        let object_name = dedupe_name(&label, &used_objects);
        used_objects.insert(object_name.clone());
        let definition = document.add_definition(&definition_name, mesh)?;
        document.add_object(&object_name, definition, Affine3::IDENTITY)?;
    }

    if document.objects().is_empty() {
        return Err(Error::invalid_input("ac3d: scene has no renderable mesh objects"));
    }
    if skipped_faces > 0 {
        report.warnings.push(format!("ac3d: skipped {skipped_faces} degenerate face(s)"));
    }
    if skipped_lines > 0 {
        report.warnings.push(format!("ac3d: skipped {skipped_lines} line surface(s)"));
    }
    report.definitions = document.definitions().len();
    report.objects = document.objects().len();
    report.materials = document.materials().len();
    report.vertices = document.definitions().iter().map(|entry| entry.mesh.vertices().count()).sum();
    report.faces = emitted_faces;
    report.uv_corners = total_uvs;
    report.textures = document.textures().len();
    Ok((document, report))
}