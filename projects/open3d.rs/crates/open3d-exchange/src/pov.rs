//! Native POV-Ray `mesh2` text scene importer.
//!
//! Reads the static `mesh2` subset of POV-Ray scene files: `vertex_vectors`,
//! `uv_vectors`, `texture_list`, `face_indices` (with per-face texture
//! indices), `uv_indices`, `normal_vectors`/`normal_indices` (normal arrays
//! recognised but not mapped) and the object modifiers `texture`, `translate`,
//! `scale`, `rotate`. `#declare`/`#include` directives are not evaluated and
//! are reported as warnings. POV-Ray is left-handed Y-up; source transforms
//! are applied first and then Z is mirrored into the document's right-handed
//! Y-up space.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use geometry::Affine3;
use media_mesh::{CornerUv, ImportReport, Mesh, MeshDocument, VertexId};
use media_types::Error;

use crate::spatial::Transform;
use crate::static_util::{
    StaticMaterialSpec, add_static_material, dedupe_name, find_resource, resolve_texture_png,
    resource_map, srgb_to_linear,
};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Tok {
    Word(String),
    Str(String),
    Sym(char),
}

fn tokenize(text: &str, warnings: &mut Vec<String>) -> Result<Vec<Tok>, Error> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if ch.is_whitespace() {
            index += 1;
            continue;
        }
        if ch == '/' && index + 1 < chars.len() && chars[index + 1] == '/' {
            index += 2;
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
            continue;
        }
        if ch == '/' && index + 1 < chars.len() && chars[index + 1] == '*' {
            index += 2;
            let mut closed = false;
            while index + 1 < chars.len() {
                if chars[index] == '*' && chars[index + 1] == '/' {
                    index += 2;
                    closed = true;
                    break;
                }
                index += 1;
            }
            if !closed {
                return Err(Error::invalid_input("pov: unterminated block comment"));
            }
            continue;
        }
        if ch == '#' {
            let start = index;
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
            let directive: String = chars[start..index].iter().collect();
            warnings.push(format!("pov: preprocessor directive `{}` was not evaluated", directive.trim()));
            continue;
        }
        if ch == '"' {
            index += 1;
            let mut value = String::new();
            let mut closed = false;
            while index < chars.len() {
                let current = chars[index];
                index += 1;
                if current == '"' {
                    closed = true;
                    break;
                }
                if current == '\\' && index < chars.len() {
                    let escaped = chars[index];
                    index += 1;
                    value.push(match escaped {
                        'n' => '\n',
                        'r' => '\r',
                        't' => '\t',
                        other => other,
                    });
                } else {
                    value.push(current);
                }
            }
            if !closed {
                return Err(Error::invalid_input("pov: unterminated string literal"));
            }
            tokens.push(Tok::Str(value));
            continue;
        }
        if matches!(ch, '<' | '>' | '{' | '}' | '[' | ']' | '(' | ')' | ',' | ';' | '=') {
            tokens.push(Tok::Sym(ch));
            index += 1;
            continue;
        }
        let start = index;
        while index < chars.len()
            && !chars[index].is_whitespace()
            && !matches!(
                chars[index],
                '<' | '>' | '{' | '}' | '[' | ']' | '(' | ')' | ',' | ';' | '=' | '"' | '#'
            )
            && !(chars[index] == '/' && index + 1 < chars.len() && matches!(chars[index + 1], '/' | '*'))
        {
            index += 1;
        }
        if index == start {
            return Err(Error::invalid_input(format!(
                "pov: unexpected character `{}`",
                chars[index]
            )));
        }
        tokens.push(Tok::Word(chars[start..index].iter().collect()));
    }
    Ok(tokens)
}

struct Parser {
    tokens: Vec<Tok>,
    index: usize,
    warnings: Vec<String>,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.index)
    }

    fn peek_word(&self) -> Option<&str> {
        match self.peek() {
            Some(Tok::Word(word)) => Some(word.as_str()),
            _ => None,
        }
    }

    fn bump(&mut self) -> Option<Tok> {
        let token = self.tokens.get(self.index).cloned();
        if token.is_some() {
            self.index += 1;
        }
        token
    }

    fn expect_sym(&mut self, expected: char) -> Result<(), Error> {
        match self.bump() {
            Some(Tok::Sym(ch)) if ch == expected => Ok(()),
            other => Err(Error::invalid_input(format!(
                "pov: expected `{expected}`, found {other:?}"
            ))),
        }
    }

    fn expect_word(&mut self, expected: &str) -> Result<(), Error> {
        match self.bump() {
            Some(Tok::Word(word)) if word.eq_ignore_ascii_case(expected) => Ok(()),
            other => Err(Error::invalid_input(format!(
                "pov: expected `{expected}`, found {other:?}"
            ))),
        }
    }

    fn skip_commas(&mut self) {
        while matches!(self.peek(), Some(Tok::Sym(',' | ';'))) {
            self.index += 1;
        }
    }

    fn angle_words(&mut self) -> Result<Vec<String>, Error> {
        self.skip_commas();
        self.expect_sym('<')?;
        let mut words = Vec::new();
        loop {
            match self.bump() {
                Some(Tok::Sym('>')) => break,
                Some(Tok::Sym(',')) => {}
                Some(Tok::Word(word)) => words.push(word),
                Some(Tok::Sym('(')) | Some(Tok::Sym(')')) => {}
                Some(Tok::Sym(other)) => {
                    return Err(Error::invalid_input(format!(
                        "pov: unexpected `{other}` inside vector"
                    )));
                }
                Some(Tok::Str(value)) => {
                    return Err(Error::invalid_input(format!(
                        "pov: unexpected string `{value}` inside vector"
                    )));
                }
                None => return Err(Error::invalid_input("pov: unterminated vector")),
            }
        }
        Ok(words)
    }

    fn vector(&mut self, expected: usize) -> Result<Vec<f32>, Error> {
        let words = self.angle_words()?;
        if words.len() != expected {
            return Err(Error::invalid_input(format!(
                "pov: vector expects {expected} components, found {}",
                words.len()
            )));
        }
        words
            .iter()
            .map(|word| {
                word.parse::<f32>().map_err(|_| {
                    Error::invalid_input(format!("pov: vector component `{word}` is not a number"))
                })
            })
            .collect()
    }

    fn integer(&mut self, label: &str) -> Result<usize, Error> {
        match self.bump() {
            Some(Tok::Word(word)) => word.parse::<usize>().map_err(|_| {
                Error::invalid_input(format!("pov: {label} `{word}` is not a non-negative integer"))
            }),
            other => Err(Error::invalid_input(format!(
                "pov: {label} expects an integer, found {other:?}"
            ))),
        }
    }

    fn number(&mut self, label: &str) -> Result<f32, Error> {
        match self.bump() {
            Some(Tok::Word(word)) => word.parse::<f32>().map_or_else(
                |_| Err(Error::invalid_input(format!("pov: {label} `{word}` is not a number"))),
                |value| {
                    if value.is_finite() {
                        Ok(value)
                    } else {
                        Err(Error::invalid_input(format!("pov: {label} is not finite")))
                    }
                },
            ),
            other => Err(Error::invalid_input(format!(
                "pov: {label} expects a number, found {other:?}"
            ))),
        }
    }

    fn skip_block(&mut self) -> Result<(), Error> {
        self.skip_commas();
        if !matches!(self.peek(), Some(Tok::Sym('{'))) {
            // A single value field (flag) has no block.
            if self.peek().is_some() {
                self.bump();
            }
            return Ok(());
        }
        self.bump();
        let mut depth = 1usize;
        while depth > 0 {
            match self.bump() {
                Some(Tok::Sym('{')) => depth += 1,
                Some(Tok::Sym('}')) => depth -= 1,
                Some(_) => {}
                None => return Err(Error::invalid_input("pov: unterminated block")),
            }
        }
        Ok(())
    }

    fn block_slice(&mut self) -> Result<(usize, usize), Error> {
        self.skip_commas();
        self.expect_sym('{')?;
        let start = self.index;
        let mut depth = 1usize;
        while depth > 0 {
            match self.bump() {
                Some(Tok::Sym('{')) => depth += 1,
                Some(Tok::Sym('}')) => depth -= 1,
                Some(_) => {}
                None => return Err(Error::invalid_input("pov: unterminated block")),
            }
        }
        let end = self.index.saturating_sub(1);
        Ok((start, end))
    }
}

#[derive(Clone, Debug)]
struct PovTextureSpec {
    name: String,
    diffuse: [f32; 4],
    roughness: f32,
    texture_uri: Option<String>,
}

#[derive(Clone, Debug)]
struct PovFace {
    vertices: [usize; 3],
    texture_index: Option<usize>,
}

#[derive(Clone, Debug)]
struct PovMesh2 {
    vertices: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    uv_indices: Option<Vec<[usize; 3]>>,
    textures: Vec<PovTextureSpec>,
    default_texture: Option<PovTextureSpec>,
    faces: Vec<PovFace>,
}

#[derive(Default)]
struct PovTextureCounter {
    next: usize,
}

fn parse_texture_spec(parser: &mut Parser, counter: &mut PovTextureCounter) -> Result<PovTextureSpec, Error> {
    parser.expect_word("texture")?;
    let (start, end) = parser.block_slice()?;
    let slice = &parser.tokens[start..end];
    let mut diffuse = [0.8f32, 0.8, 0.8, 1.0];
    let mut phong: Option<f32> = None;
    let mut texture_uri = None;
    let mut index = 0usize;
    while index < slice.len() {
        match &slice[index] {
            Tok::Word(word) if word.eq_ignore_ascii_case("image_map") => {
                let mut cursor = index + 1;
                while cursor < slice.len() && !matches!(slice[cursor], Tok::Sym('{')) {
                    cursor += 1;
                }
                if cursor < slice.len() {
                    let mut depth = 1usize;
                    cursor += 1;
                    let mut inner = Vec::new();
                    while cursor < slice.len() && depth > 0 {
                        match &slice[cursor] {
                            Tok::Sym('{') => {
                                depth += 1;
                                inner.push(slice[cursor].clone());
                            }
                            Tok::Sym('}') => {
                                depth -= 1;
                                if depth > 0 {
                                    inner.push(slice[cursor].clone());
                                }
                            }
                            other => inner.push(other.clone()),
                        }
                        cursor += 1;
                    }
                    let mut found = None;
                    for token in &inner {
                        if let Tok::Str(value) = token {
                            found = Some(value.clone());
                            break;
                        }
                        if let Tok::Word(value) = token {
                            let lower = value.to_ascii_lowercase();
                            if lower.ends_with(".png")
                                || lower.ends_with(".jpg")
                                || lower.ends_with(".jpeg")
                                || lower.ends_with(".gif")
                                || lower.ends_with(".tga")
                                || lower.ends_with(".bmp")
                            {
                                found = Some(value.clone());
                                break;
                            }
                        }
                    }
                    if texture_uri.is_none() {
                        texture_uri = found;
                    }
                    index = cursor;
                    continue;
                }
            }
            Tok::Word(word)
                if matches!(
                    word.to_ascii_lowercase().as_str(),
                    "rgb" | "rgbt" | "rgbf" | "rgbft" | "rgbtf"
                ) =>
            {
                let mut cursor = index + 1;
                while cursor < slice.len() && !matches!(slice[cursor], Tok::Sym('<')) {
                    cursor += 1;
                }
                if cursor < slice.len() {
                    cursor += 1;
                    let mut numbers = Vec::new();
                    while cursor < slice.len() && !matches!(slice[cursor], Tok::Sym('>')) {
                        if let Tok::Word(number) = &slice[cursor] {
                            if let Ok(value) = number.parse::<f32>() {
                                numbers.push(value);
                            }
                        }
                        cursor += 1;
                    }
                    if numbers.len() >= 3 {
                        diffuse[0] = srgb_to_linear(numbers[0]);
                        diffuse[1] = srgb_to_linear(numbers[1]);
                        diffuse[2] = srgb_to_linear(numbers[2]);
                        if numbers.len() >= 4 {
                            diffuse[3] = numbers[3].clamp(0.0, 1.0);
                        }
                    }
                    index = cursor;
                    continue;
                }
            }
            Tok::Word(word) if word.eq_ignore_ascii_case("phong") => {
                if let Some(Tok::Word(number)) = slice.get(index + 1) {
                    if let Ok(value) = number.parse::<f32>() {
                        phong = Some(value.clamp(0.0, 1.0));
                    }
                }
            }
            Tok::Word(word) if word.eq_ignore_ascii_case("specular") => {
                if phong.is_none() {
                    if let Some(Tok::Word(number)) = slice.get(index + 1) {
                        if let Ok(value) = number.parse::<f32>() {
                            phong = Some(value.clamp(0.0, 1.0));
                        }
                    }
                }
            }
            _ => {}
        }
        index += 1;
    }
    let roughness = phong.map_or(0.8, |value| (1.0 - value * 0.9).clamp(0.04, 1.0));
    let name = format!("pov_texture_{}", counter.next);
    counter.next += 1;
    Ok(PovTextureSpec { name, diffuse, roughness, texture_uri })
}

fn parse_vector_block(parser: &mut Parser, width: usize, label: &str) -> Result<Vec<Vec<f32>>, Error> {
    parser.skip_commas();
    parser.expect_sym('{')?;
    parser.skip_commas();
    let count = parser.integer(&format!("{label} count"))?;
    let mut vectors = Vec::with_capacity(count);
    for i in 0..count {
        let values = parser.vector(width)?;
        vectors.push(values);
        parser.skip_commas();
        if i + 1 < count && parser.peek().is_none() {
            return Err(Error::invalid_input(format!("pov: {label} ended before {count} vectors")));
        }
    }
    parser.skip_commas();
    parser.expect_sym('}')?;
    Ok(vectors)
}

fn parse_index_block(parser: &mut Parser, label: &str) -> Result<Vec<[usize; 3]>, Error> {
    parser.skip_commas();
    parser.expect_sym('{')?;
    parser.skip_commas();
    let count = parser.integer(&format!("{label} count"))?;
    let mut result = Vec::with_capacity(count);
    for _ in 0..count {
        let words = parser.angle_words()?;
        if words.len() < 3 {
            return Err(Error::invalid_input(format!("pov: {label} entry needs three indices")));
        }
        let a = words[0].parse::<usize>().map_err(|_| Error::invalid_input(format!("pov: {label} index is not an integer")))?;
        let b = words[1].parse::<usize>().map_err(|_| Error::invalid_input(format!("pov: {label} index is not an integer")))?;
        let c = words[2].parse::<usize>().map_err(|_| Error::invalid_input(format!("pov: {label} index is not an integer")))?;
        result.push([a, b, c]);
        parser.skip_commas();
    }
    parser.skip_commas();
    parser.expect_sym('}')?;
    Ok(result)
}

fn parse_face_block(parser: &mut Parser) -> Result<Vec<PovFace>, Error> {
    parser.skip_commas();
    parser.expect_sym('{')?;
    parser.skip_commas();
    let count = parser.integer("face_indices count")?;
    let mut faces = Vec::with_capacity(count);
    for _ in 0..count {
        let words = parser.angle_words()?;
        if words.len() < 3 {
            return Err(Error::invalid_input("pov: face_indices entry needs three indices"));
        }
        let a = words[0].parse::<usize>().map_err(|_| Error::invalid_input("pov: face index is not an integer"))?;
        let b = words[1].parse::<usize>().map_err(|_| Error::invalid_input("pov: face index is not an integer"))?;
        let c = words[2].parse::<usize>().map_err(|_| Error::invalid_input("pov: face index is not an integer"))?;
        let saved = parser.index;
        let mut texture_index = None;
        parser.skip_commas();
        if let Some(Tok::Word(word)) = parser.peek().cloned() {
            if let Ok(value) = word.parse::<usize>() {
                parser.bump();
                texture_index = Some(value);
                // Optional per-corner texture indices; the first index selects
                // the surface material for this static adapter.
                for _ in 0..2 {
                    let before = parser.index;
                    parser.skip_commas();
                    if let Some(Tok::Word(extra)) = parser.peek().cloned() {
                        if extra.parse::<usize>().is_ok() {
                            parser.bump();
                        } else {
                            parser.index = before;
                            break;
                        }
                    } else {
                        parser.index = before;
                        break;
                    }
                }
            } else {
                parser.index = saved;
            }
        } else {
            parser.index = saved;
        }
        faces.push(PovFace { vertices: [a, b, c], texture_index });
        parser.skip_commas();
    }
    parser.skip_commas();
    parser.expect_sym('}')?;
    Ok(faces)
}

fn parse_mesh2(parser: &mut Parser, counter: &mut PovTextureCounter) -> Result<PovMesh2, Error> {
    parser.expect_word("mesh2")?;
    parser.skip_commas();
    parser.expect_sym('{')?;
    let mut vertices: Option<Vec<[f32; 3]>> = None;
    let mut uvs = Vec::new();
    let mut uv_indices = None;
    let mut textures = Vec::new();
    let mut default_texture = None;
    let mut faces: Option<Vec<PovFace>> = None;
    while !matches!(parser.peek(), Some(Tok::Sym('}'))) {
        if parser.peek().is_none() {
            return Err(Error::invalid_input("pov: unterminated mesh2 block"));
        }
        parser.skip_commas();
        if matches!(parser.peek(), Some(Tok::Sym('}'))) {
            break;
        }
        let Some(field) = parser.peek_word().map(|word| word.to_ascii_lowercase()) else {
            return Err(Error::invalid_input(format!(
                "pov: unexpected token inside mesh2: {:?}",
                parser.peek()
            )));
        };
        parser.bump();
        match field.as_str() {
            "vertex_vectors" => {
                let rows = parse_vector_block(parser, 3, "vertex_vectors")?;
                vertices = Some(rows.into_iter().map(|row| [row[0], row[1], row[2]]).collect());
            }
            "normal_vectors" => {
                let _ = parse_vector_block(parser, 3, "normal_vectors")?;
            }
            "uv_vectors" => {
                let rows = parse_vector_block(parser, 2, "uv_vectors")?;
                uvs = rows.into_iter().map(|row| [row[0], row[1]]).collect();
            }
            "texture_list" => {
                parser.skip_commas();
                parser.expect_sym('{')?;
                parser.skip_commas();
                let count = parser.integer("texture_list count")?;
                let mut parsed = Vec::with_capacity(count);
                for _ in 0..count {
                    parser.skip_commas();
                    parsed.push(parse_texture_spec(parser, counter)?);
                }
                parser.skip_commas();
                parser.expect_sym('}')?;
                textures = parsed;
            }
            "face_indices" => {
                faces = Some(parse_face_block(parser)?);
            }
            "normal_indices" => {
                let _ = parse_index_block(parser, "normal_indices")?;
            }
            "uv_indices" => {
                uv_indices = Some(parse_index_block(parser, "uv_indices")?);
            }
            "texture" => {
                default_texture = Some(parse_texture_spec(parser, counter)?);
            }
            "uv_mapping" | "smooth_triangle" | "hierarchy" | "threshold" => {
                // Flags or scalar modifiers not needed by the static mesh.
                if matches!(field.as_str(), "hierarchy" | "threshold") && parser.peek().is_some() {
                    parser.bump();
                }
            }
            _ => {
                if matches!(parser.peek(), Some(Tok::Sym('{'))) {
                    parser.skip_block()?;
                    parser.warnings.push(format!("pov: mesh2 field `{field}` is not mapped"));
                } else if parser.peek().is_some() {
                    parser.bump();
                    parser.warnings.push(format!("pov: mesh2 field `{field}` is not mapped"));
                }
            }
        }
    }
    parser.expect_sym('}')?;
    let vertices = vertices.ok_or_else(|| Error::invalid_input("pov: mesh2 has no vertex_vectors"))?;
    let faces = faces.ok_or_else(|| Error::invalid_input("pov: mesh2 has no face_indices"))?;
    if vertices.is_empty() {
        return Err(Error::invalid_input("pov: mesh2 has no vertices"));
    }
    for face in &faces {
        if face.vertices.iter().any(|&index| index >= vertices.len()) {
            return Err(Error::invalid_input("pov: mesh2 face index exceeds vertex_vectors"));
        }
    }
    if let Some(indices) = &uv_indices {
        if indices.len() < faces.len() {
            return Err(Error::invalid_input("pov: uv_indices has fewer entries than face_indices"));
        }
        for entry in indices {
            if entry.iter().any(|&index| index >= uvs.len()) {
                return Err(Error::invalid_input("pov: uv_indices index exceeds uv_vectors"));
            }
        }
    }
    Ok(PovMesh2 { vertices, uvs, uv_indices, textures, default_texture, faces })
}

fn vector_modifier(parser: &mut Parser, _label: &str) -> Result<[f32; 3], Error> {
    let values = parser.vector(3)?;
    Ok([values[0], values[1], values[2]])
}

fn collect_modifiers(
    parser: &mut Parser,
    texture_counter: &mut PovTextureCounter,
) -> Result<(Transform, Option<PovTextureSpec>), Error> {
    let mut world = Transform::identity();
    let mut object_texture = None;
    loop {
        let saved = parser.index;
        parser.skip_commas();
        let Some(word) = parser.peek_word().map(|word| word.to_ascii_lowercase()) else {
            parser.index = saved;
            break;
        };
        match word.as_str() {
            "texture" => {
                object_texture = Some(parse_texture_spec(parser, texture_counter)?);
            }
            "translate" => {
                parser.bump();
                let translation = vector_modifier(parser, "translate")?;
                world = Transform::translation_only(translation).compose(&world);
            }
            "scale" => {
                parser.bump();
                parser.skip_commas();
                let scale = if matches!(parser.peek(), Some(Tok::Sym('<'))) {
                    vector_modifier(parser, "scale")?
                } else {
                    let value = parser.number("scale")?;
                    [value, value, value]
                };
                world = Transform::scale(scale).compose(&world);
            }
            "rotate" => {
                parser.bump();
                let values = vector_modifier(parser, "rotate")?;
                let rx = Transform::rotation_axis_angle([1.0, 0.0, 0.0], values[0].to_radians());
                let ry = Transform::rotation_axis_angle([0.0, 1.0, 0.0], values[1].to_radians());
                let rz = Transform::rotation_axis_angle([0.0, 0.0, 1.0], values[2].to_radians());
                let rotation = rz.compose(&ry).compose(&rx);
                world = rotation.compose(&world);
            }
            "uv_mapping" => {
                parser.bump();
            }
            "interior_texture" | "normal" | "finish" | "pigment" | "interior" | "bounding" | "clipping" => {
                parser.bump();
                parser.skip_block()?;
            }
            _ => {
                parser.index = saved;
                break;
            }
        }
        parser.skip_commas();
    }
    Ok((world, object_texture))
}

fn build_object(
    mesh2: PovMesh2,
    world: Transform,
    object_texture: Option<PovTextureSpec>,
    resources: &BTreeMap<String, Vec<u8>>,
    document: &mut MeshDocument,
    report: &mut ImportReport,
    material_cache: &mut BTreeMap<String, u16>,
    strict: bool,
    object_index: usize,
    used_definitions: &mut BTreeSet<String>,
    used_objects: &mut BTreeSet<String>,
) -> Result<(usize, usize), Error> {
    let base_name = format!("pov_mesh2_{object_index}");
    let mut draft = Mesh::new();
    let mut vertex_map: BTreeMap<usize, VertexId> = BTreeMap::new();
    let mut uv_samples = Vec::new();
    let mut emitted = 0usize;
    let mut skipped = 0usize;
    let textures = mesh2.textures;
    let default_texture = object_texture.or(mesh2.default_texture);
    let mut material_slots: BTreeMap<usize, u16> = BTreeMap::new();
    let mut default_slot: Option<u16> = None;

    let ensure_slot = |spec: &PovTextureSpec,
                       texture_index: Option<usize>,
                       document: &mut MeshDocument,
                       report: &mut ImportReport,
                       material_cache: &mut BTreeMap<String, u16>,
                       strict: bool|
     -> Result<u16, Error> {
        let key = format!(
            "pov:{}:{}:{}:{}:{}:{}:{}:{}",
            texture_index.map(|v| v.to_string()).unwrap_or_else(|| "-".to_string()),
            spec.name,
            spec.roughness.to_bits(),
            spec.texture_uri.as_deref().unwrap_or(""),
            spec.diffuse[0].to_bits(),
            spec.diffuse[1].to_bits(),
            spec.diffuse[2].to_bits(),
            spec.diffuse[3].to_bits(),
        );
        if let Some(slot) = material_cache.get(&key) {
            return Ok(*slot);
        }
        if let Some(uri) = spec.texture_uri.as_deref() {
            if strict
                && (find_resource(uri, resources).is_none() || resolve_texture_png(uri, resources).is_none())
            {
                return Err(Error::invalid_input(format!(
                    "pov: material `{}` texture `{uri}` could not be resolved or decoded",
                    spec.name
                )));
            }
        }
        let slot = add_static_material(
            document,
            report,
            resources,
            &StaticMaterialSpec {
                name: &spec.name,
                base_linear: spec.diffuse,
                roughness: spec.roughness,
                double_sided: true,
                texture_uri: spec.texture_uri.as_deref(),
            },
        )?;
        material_cache.insert(key, slot);
        Ok(slot)
    };

    for (face_position, face) in mesh2.faces.iter().enumerate() {
        let mut texture_index = face.texture_index;
        if let Some(index) = texture_index {
            if index >= textures.len() {
                if !textures.is_empty() {
                    if strict {
                        return Err(Error::invalid_input(format!(
                            "pov: face {face_position} references texture index {index} outside texture_list"
                        )));
                    }
                    report.warnings.push(format!(
                        "pov: face {face_position} references texture index {index} outside texture_list; a default texture was used"
                    ));
                    texture_index = None;
                } else {
                    texture_index = None;
                }
            }
        }
        let slot = if let Some(index) = texture_index {
            if let Some(slot) = material_slots.get(&index) {
                *slot
            } else {
                let slot = ensure_slot(
                    &textures[index],
                    Some(index),
                    document,
                    report,
                    material_cache,
                    strict,
                )?;
                material_slots.insert(index, slot);
                slot
            }
        } else if let Some(slot) = default_slot {
            slot
        } else {
            let spec = default_texture.clone().unwrap_or(PovTextureSpec {
                name: "pov_default".to_string(),
                diffuse: [0.8, 0.8, 0.8, 1.0],
                roughness: 0.8,
                texture_uri: None,
            });
            let slot = ensure_slot(&spec, None, document, report, material_cache, strict)?;
            default_slot = Some(slot);
            slot
        };

        let flip = world.determinant() < 0.0;
        let ordered_sources = if flip {
            [face.vertices[0], face.vertices[2], face.vertices[1]]
        } else {
            face.vertices
        };
        for &source_index in &ordered_sources {
            if !vertex_map.contains_key(&source_index) {
                let source_world = world.apply_point(mesh2.vertices[source_index]);
                let converted = Transform::mirror_z_position(source_world);
                if !converted.iter().all(|value| value.is_finite()) {
                    return Err(Error::invalid_input("pov: non-finite transformed vertex"));
                }
                vertex_map.insert(source_index, draft.add_vertex(converted));
            }
        }
        let ids = [
            *vertex_map.get(&ordered_sources[0]).unwrap(),
            *vertex_map.get(&ordered_sources[1]).unwrap(),
            *vertex_map.get(&ordered_sources[2]).unwrap(),
        ];
        if ids[0] == ids[1] || ids[1] == ids[2] || ids[0] == ids[2] {
            skipped += 1;
            continue;
        }
        let face_id = draft
            .add_face(&ids)
            .map_err(|error| Error::invalid_input(format!("pov: object `{base_name}`: {}", error.message)))?;
        draft.set_material(face_id, slot)?;
        for corner in 0..3usize {
            let source_index = ordered_sources[corner];
            let uv_index = mesh2
                .uv_indices
                .as_ref()
                .and_then(|indices| indices.get(face_position))
                .map(|entry| entry[corner])
                .or_else(|| {
                    if mesh2.uvs.len() == mesh2.vertices.len() {
                        Some(source_index)
                    } else {
                        None
                    }
                });
            if let Some(uv) = uv_index.and_then(|index| mesh2.uvs.get(index)) {
                uv_samples.push(CornerUv { face: face_id, corner: corner as u32, uv: *uv });
            }
        }
        emitted += 1;
    }
    if emitted == 0 {
        return Ok((0, 0));
    }
    if skipped > 0 {
        report.warnings.push(format!("pov: object `{base_name}` skipped {skipped} degenerate face(s)"));
    }
    if !uv_samples.is_empty() {
        draft.set_corner_uvs(&uv_samples)?;
    }
    let definition_name = dedupe_name(&base_name, used_definitions);
    used_definitions.insert(definition_name.clone());
    let object_name = dedupe_name(&base_name, used_objects);
    used_objects.insert(object_name.clone());
    let definition = document.add_definition(&definition_name, draft)?;
    document.add_object(&object_name, definition, Affine3::IDENTITY)?;
    Ok((emitted, uv_samples.len()))
}

/// Imports one POV-Ray scene containing `mesh2` primitives into a fresh document.
pub(crate) fn import_pov_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let text = std::str::from_utf8(bytes)
        .map_err(|error| Error::invalid_input(format!("pov: file is not UTF-8: {error}")))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut token_warnings = Vec::new();
    let tokens = tokenize(text, &mut token_warnings)?;
    let mut parser = Parser { tokens, index: 0, warnings: token_warnings };
    let mut texture_counter = PovTextureCounter::default();
    let map = resource_map(root, resources);
    let mut document = MeshDocument::new();
    let mut report = ImportReport::default();
    let mut material_cache: BTreeMap<String, u16> = BTreeMap::new();
    let mut used_definitions = BTreeSet::new();
    let mut used_objects = BTreeSet::new();
    let mut object_index = 0usize;
    let mut emitted_faces = 0usize;
    let mut total_uvs = 0usize;
    let mut found = false;

    while parser.peek().is_some() {
        if parser.peek_word().is_some_and(|word| word.eq_ignore_ascii_case("mesh2")) {
            found = true;
            object_index += 1;
            let mesh2 = parse_mesh2(&mut parser, &mut texture_counter)?;
            let (world, object_texture) = collect_modifiers(&mut parser, &mut texture_counter)?;
            let (faces, uvs) = build_object(
                mesh2,
                world,
                object_texture,
                &map,
                &mut document,
                &mut report,
                &mut material_cache,
                strict,
                object_index,
                &mut used_definitions,
                &mut used_objects,
            )?;
            emitted_faces += faces;
            total_uvs += uvs;
        } else {
            parser.index += 1;
        }
    }
    report.warnings.splice(0..0, parser.warnings.drain(..));
    if !found {
        return Err(Error::invalid_input("pov: file contains no mesh2 primitive"));
    }
    if document.objects().is_empty() {
        return Err(Error::invalid_input("pov: scene has no renderable mesh2 geometry"));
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