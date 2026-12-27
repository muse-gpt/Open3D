//! Native OpenGEX (`.ogex`) OpenDDL text scene importer.
//!
//! The adapter reads the documented scene subset: `Metric` distance/up, the
//! `GeometryNode`/`Node` hierarchy with `Transform`/`Translation`/`Rotation`/
//! `Scale`, `GeometryObject` meshes with position/normal/texcoord vertex arrays
//! and triangle index arrays, and materials with diffuse colour and texture.
//! Skin, skeleton, morph, animation, lights and cameras are left as report
//! warnings or ignored, never silently treated as static geometry.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use geometry::Affine3;
use media_mesh::{CornerNormal, CornerUv, ImportReport, Mesh, MeshDocument, VertexId};
use media_types::Error;

use crate::spatial::{Transform, normalize_or};
use crate::static_util::{
    StaticMaterialSpec, add_static_material, dedupe_name, find_resource, resolve_texture_png,
    resource_map, srgb_to_linear,
};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Tok {
    Word(String),
    Name(String),
    Str(String),
    Sym(char),
}

fn tokenize(text: &str) -> Result<Vec<Tok>, Error> {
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
                return Err(Error::invalid_input("ogex: unterminated block comment"));
            }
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
                    match escaped {
                        'n' => value.push('\n'),
                        'r' => value.push('\r'),
                        't' => value.push('\t'),
                        '"' => value.push('"'),
                        '\\' => value.push('\\'),
                        other => value.push(other),
                    }
                } else {
                    value.push(current);
                }
            }
            if !closed {
                return Err(Error::invalid_input("ogex: unterminated string literal"));
            }
            tokens.push(Tok::Str(value));
            continue;
        }
        if ch == '$' {
            index += 1;
            let start = index;
            while index < chars.len() && is_word_char(chars[index]) {
                index += 1;
            }
            if index == start {
                return Err(Error::invalid_input("ogex: empty `$` reference name"));
            }
            tokens.push(Tok::Name(chars[start..index].iter().collect()));
            continue;
        }
        if matches!(ch, '{' | '}' | '[' | ']' | '(' | ')' | ',' | '=' | ';') {
            tokens.push(Tok::Sym(ch));
            index += 1;
            continue;
        }
        let start = index;
        while index < chars.len()
            && !chars[index].is_whitespace()
            && !matches!(chars[index], '{' | '}' | '[' | ']' | '(' | ')' | ',' | '=' | ';' | '"' | '$')
            && !(chars[index] == '/' && index + 1 < chars.len() && matches!(chars[index + 1], '/' | '*'))
        {
            index += 1;
        }
        if index == start {
            return Err(Error::invalid_input(format!(
                "ogex: unexpected character `{}`",
                chars[index]
            )));
        }
        tokens.push(Tok::Word(chars[start..index].iter().collect()));
    }
    Ok(tokens)
}

fn is_word_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

#[derive(Clone, Debug)]
struct DataBlock {
    type_name: String,
    values: Vec<String>,
}

#[derive(Clone, Debug)]
struct AstNode {
    kind: String,
    props: Vec<(String, String)>,
    name: Option<String>,
    data: Option<DataBlock>,
    children: Vec<AstNode>,
}

impl AstNode {
    fn prop(&self, key: &str) -> Option<&str> {
        self.props
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(key))
            .map(|(_, value)| value.as_str())
    }

    fn child(&self, kind: &str) -> Option<&AstNode> {
        self.children.iter().find(|child| child.kind.eq_ignore_ascii_case(kind))
    }

    fn string_value(&self) -> Option<&str> {
        self.data.as_ref()?.values.first().map(String::as_str)
    }

    fn numbers(&self) -> Result<Vec<f32>, Error> {
        let Some(data) = &self.data else {
            return Ok(Vec::new());
        };
        data.values
            .iter()
            .map(|value| {
                value.parse::<f32>().map_err(|_| {
                    Error::invalid_input(format!(
                        "ogex: `{}` value `{value}` is not a number",
                        self.kind
                    ))
                })
            })
            .collect()
    }
}

struct Parser {
    tokens: Vec<Tok>,
    index: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.index)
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
                "ogex: expected `{expected}`, found {other:?}"
            ))),
        }
    }

    fn parse_documents(&mut self) -> Result<Vec<AstNode>, Error> {
        let mut roots = Vec::new();
        while self.peek().is_some() {
            if matches!(self.peek(), Some(Tok::Sym(';'))) {
                self.bump();
                continue;
            }
            roots.push(self.parse_node()?);
        }
        Ok(roots)
    }

    fn parse_node(&mut self) -> Result<AstNode, Error> {
        let kind = match self.bump() {
            Some(Tok::Word(word)) => word,
            other => {
                return Err(Error::invalid_input(format!(
                    "ogex: expected a structure name, found {other:?}"
                )));
            }
        };
        let mut props = Vec::new();
        let mut name = None;
        loop {
            let Some(token) = self.peek().cloned() else { break; };
            match token {
                Tok::Sym('(') => {
                    self.bump();
                    while !matches!(self.peek(), Some(Tok::Sym(')'))) {
                        let key = match self.bump() {
                            Some(Tok::Word(word)) => word,
                            other => {
                                return Err(Error::invalid_input(format!(
                                    "ogex: expected property name, found {other:?}"
                                )));
                            }
                        };
                        self.expect_sym('=')?;
                        let value = match self.bump() {
                            Some(Tok::Str(text)) | Some(Tok::Word(text)) | Some(Tok::Name(text)) => text,
                            other => {
                                return Err(Error::invalid_input(format!(
                                    "ogex: expected property value, found {other:?}"
                                )));
                            }
                        };
                        props.push((key, value));
                        if matches!(self.peek(), Some(Tok::Sym(','))) {
                            self.bump();
                        }
                    }
                    self.expect_sym(')')?;
                }
                Tok::Name(identifier) => {
                    self.bump();
                    name = Some(identifier);
                }
                Tok::Str(text) if kind.eq_ignore_ascii_case("Metric") => {
                    // Some exporters put a display name before the block; keep it out of props.
                    self.bump();
                    name = Some(text);
                }
                _ => break,
            }
        }
        let mut children = Vec::new();
        let mut data = None;
        if matches!(self.peek(), Some(Tok::Sym('{'))) {
            self.bump();
            while !matches!(self.peek(), Some(Tok::Sym('}'))) {
                if self.peek().is_none() {
                    return Err(Error::invalid_input(format!(
                        "ogex: unterminated `{kind}` block"
                    )));
                }
                if matches!(self.peek(), Some(Tok::Sym(';'))) {
                    self.bump();
                    continue;
                }
                let token = self.peek().cloned();
                let is_data = match &token {
                    Some(Tok::Word(word)) => word
                        .chars()
                        .next()
                        .is_some_and(|first| first.is_ascii_lowercase() || first == '_'),
                    _ => false,
                };
                if is_data {
                    // Only lowercase constructs followed by `[` or `{` are data
                    // statements in OpenDDL; otherwise it is malformed input.
                    let start = self.index;
                    let type_name = match self.bump() {
                        Some(Tok::Word(word)) => word,
                        _ => unreachable!(),
                    };
                    while matches!(self.peek(), Some(Tok::Sym('['))) {
                        self.bump();
                        while !matches!(self.peek(), Some(Tok::Sym(']'))) {
                            if self.bump().is_none() {
                                return Err(Error::invalid_input(format!(
                                    "ogex: unterminated array dimension in `{type_name}`"
                                )));
                            }
                        }
                        self.expect_sym(']')?;
                    }
                    if !matches!(self.peek(), Some(Tok::Sym('{'))) {
                        self.index = start;
                        return Err(Error::invalid_input(format!(
                            "ogex: data type `{type_name}` is not followed by a value block"
                        )));
                    }
                    self.bump();
                    let mut values = Vec::new();
                    let mut depth = 1usize;
                    while depth > 0 {
                        let Some(token) = self.bump() else {
                            return Err(Error::invalid_input("ogex: unterminated data block"));
                        };
                        match token {
                            Tok::Sym('{') => depth += 1,
                            Tok::Sym('}') => depth -= 1,
                            Tok::Sym(',') | Tok::Sym(';') => {}
                            Tok::Word(value) => values.push(value),
                            Tok::Str(value) => values.push(value),
                            Tok::Name(value) => values.push(format!("${value}")),
                            Tok::Sym(_) => {}
                        }
                    }
                    if data.is_some() {
                        return Err(Error::invalid_input(format!(
                            "ogex: `{kind}` has more than one data block"
                        )));
                    }
                    data = Some(DataBlock { type_name, values });
                } else {
                    children.push(self.parse_node()?);
                }
            }
            self.expect_sym('}')?;
        } else if kind.chars().next().is_some_and(|ch| ch.is_ascii_lowercase()) {
            return Err(Error::invalid_input(format!(
                "ogex: data statement `{kind}` is missing its value block"
            )));
        }
        Ok(AstNode { kind, props, name, data, children })
    }
}

fn strip_reference(value: &str) -> String {
    value.trim().trim_start_matches('$').to_string()
}

#[derive(Clone, Debug)]
struct OgexMaterial {
    name: String,
    diffuse: [f32; 4],
    specular: [f32; 3],
    texture: Option<String>,
}

#[derive(Clone, Debug)]
struct OgexMesh {
    positions: Vec<[f32; 3]>,
    normals: Option<Vec<[f32; 3]>>,
    uvs: Option<Vec<[f32; 2]>>,
    groups: Vec<Vec<[usize; 3]>>,
    skipped: Vec<String>,
}

#[derive(Clone, Debug)]
struct OgexGeometry {
    name: String,
    meshes: Vec<OgexMesh>,
}

#[derive(Clone, Debug)]
struct OgexNode {
    name: String,
    object_ref: Option<String>,
    material_refs: Vec<String>,
    local: Transform,
    children: Vec<OgexNode>,
}

fn vec3(values: &[f32], offset: usize, line: &str) -> Result<[f32; 3], Error> {
    if offset + 3 > values.len() {
        return Err(Error::invalid_input(format!(
            "ogex: {line} needs three components"
        )));
    }
    let result = [values[offset], values[offset + 1], values[offset + 2]];
    if result.iter().any(|value| !value.is_finite()) {
        return Err(Error::invalid_input(format!("ogex: {line} has a non-finite component")));
    }
    Ok(result)
}

fn parse_vec_array(data: &DataBlock, width: usize, label: &str) -> Result<Vec<Vec<f32>>, Error> {
    let numbers: Vec<f32> = data
        .values
        .iter()
        .map(|value| {
            value.parse::<f32>().map_err(|_| {
                Error::invalid_input(format!("ogex: {label} value `{value}` is not a number"))
            })
        })
        .collect::<Result<_, _>>()?;
    if numbers.len() % width != 0 {
        return Err(Error::invalid_input(format!(
            "ogex: {label} has {} values, not a multiple of {width}",
            numbers.len()
        )));
    }
    Ok(numbers.chunks_exact(width).map(|chunk| chunk.to_vec()).collect())
}

fn parse_vertex_array(node: &AstNode, attrib: &str) -> Result<VertexArrayKind, Error> {
    let Some(data) = &node.data else {
        return Err(Error::invalid_input(format!(
            "ogex: VertexArray `{attrib}` has no data block"
        )));
    };
    match attrib.to_ascii_lowercase().as_str() {
        "position" => {
            let rows = parse_vec_array(data, 3, "position VertexArray")?;
            Ok(VertexArrayKind::Positions(
                rows.into_iter().map(|row| [row[0], row[1], row[2]]).collect(),
            ))
        }
        "normal" => {
            let rows = parse_vec_array(data, 3, "normal VertexArray")?;
            Ok(VertexArrayKind::Normals(
                rows.into_iter().map(|row| [row[0], row[1], row[2]]).collect(),
            ))
        }
        "texcoord" => {
            let rows = parse_vec_array(data, 2, "texcoord VertexArray")?;
            Ok(VertexArrayKind::Texcoords(
                rows.into_iter().map(|row| [row[0], row[1]]).collect(),
            ))
        }
        other => Ok(VertexArrayKind::Ignored(other.to_string())),
    }
}

enum VertexArrayKind {
    Positions(Vec<[f32; 3]>),
    Normals(Vec<[f32; 3]>),
    Texcoords(Vec<[f32; 2]>),
    Ignored(String),
}

struct OgexScene {
    materials: BTreeMap<String, OgexMaterial>,
    geometries: BTreeMap<String, OgexGeometry>,
    nodes: Vec<OgexNode>,
    distance_scale: f32,
    up_axis: String,
}

impl OgexScene {
    fn new() -> Self {
        Self {
            materials: BTreeMap::new(),
            geometries: BTreeMap::new(),
            nodes: Vec::new(),
            distance_scale: 1.0,
            up_axis: "y".to_string(),
        }
    }
}

fn parse_mesh(node: &AstNode) -> Result<OgexMesh, Error> {
    let primitive = node.prop("primitive").unwrap_or("triangles").to_string();
    let mut positions = Vec::new();
    let mut normals = None;
    let mut uvs = None;
    let mut groups = Vec::new();
    let mut skipped = Vec::new();
    for child in &node.children {
        if child.kind.eq_ignore_ascii_case("VertexArray") {
            let attrib = child.prop("attrib").unwrap_or("position");
            match parse_vertex_array(child, attrib)? {
                VertexArrayKind::Positions(values) => positions = values,
                VertexArrayKind::Normals(values) => normals = Some(values),
                VertexArrayKind::Texcoords(values) => {
                    if uvs.is_none() {
                        uvs = Some(values);
                    } else {
                        skipped.push("additional texcoord set was not mapped".to_string());
                    }
                }
                VertexArrayKind::Ignored(name) => {
                    if name != "color" && name != "tangent" && name != "bitangent" {
                        skipped.push(format!("vertex attribute `{name}` was not mapped"));
                    }
                }
            }
        } else if child.kind.eq_ignore_ascii_case("IndexArray") {
            let data = child.data.as_ref().ok_or_else(|| {
                Error::invalid_input("ogex: IndexArray has no data block")
            })?;
            let indices: Vec<usize> = data
                .values
                .iter()
                .map(|value| {
                    value.parse::<usize>().map_err(|_| {
                        Error::invalid_input(format!(
                            "ogex: IndexArray value `{value}` is not a non-negative integer"
                        ))
                    })
                })
                .collect::<Result<_, _>>()?;
            let triangles = primitive_triangles(&primitive, &indices)?;
            if !triangles.is_empty() {
                groups.push(triangles);
            }
        }
    }
    if positions.is_empty() {
        return Err(Error::invalid_input("ogex: Mesh has no position VertexArray"));
    }
    if groups.is_empty() {
        return Err(Error::invalid_input("ogex: Mesh has no triangle IndexArray"));
    }
    for group in &groups {
        for tri in group {
            if tri.iter().any(|&index| index >= positions.len()) {
                return Err(Error::invalid_input(format!(
                    "ogex: triangle index exceeds {} mesh vertices",
                    positions.len()
                )));
            }
        }
    }
    Ok(OgexMesh { positions, normals, uvs, groups, skipped })
}

fn primitive_triangles(primitive: &str, indices: &[usize]) -> Result<Vec<[usize; 3]>, Error> {
    match primitive.to_ascii_lowercase().as_str() {
        "triangles" => {
            if indices.len() % 3 != 0 {
                return Err(Error::invalid_input(
                    "ogex: triangles IndexArray is not a multiple of three",
                ));
            }
            Ok(indices.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect())
        }
        "triangle_strip" | "triangle_fan" => {
            if indices.len() < 3 {
                Ok(Vec::new())
            } else if primitive.eq_ignore_ascii_case("triangle_strip") {
                let mut out = Vec::with_capacity(indices.len() - 2);
                for i in 0..indices.len() - 2 {
                    if i % 2 == 0 {
                        out.push([indices[i], indices[i + 1], indices[i + 2]]);
                    } else {
                        out.push([indices[i], indices[i + 2], indices[i + 1]]);
                    }
                }
                Ok(out)
            } else {
                Ok((1..indices.len() - 1)
                    .map(|i| [indices[0], indices[i], indices[i + 1]])
                    .collect())
            }
        }
        other => Err(Error::invalid_input(format!(
            "ogex: mesh primitive `{other}` is not a triangle primitive"
        ))),
    }
}

fn parse_geometry(node: &AstNode) -> Result<(String, OgexGeometry), Error> {
    let id = node.name.clone().unwrap_or_default();
    if id.is_empty() {
        return Err(Error::invalid_input("ogex: GeometryObject is missing its `$` identifier"));
    }
    let name = node
        .child("Name")
        .and_then(AstNode::string_value)
        .unwrap_or("")
        .to_string();
    let mut meshes = Vec::new();
    for child in &node.children {
        if child.kind.eq_ignore_ascii_case("Mesh") {
            meshes.push(parse_mesh(child)?);
        }
    }
    if meshes.is_empty() {
        return Err(Error::invalid_input(format!(
            "ogex: GeometryObject `${id}` has no Mesh"
        )));
    }
    Ok((id, OgexGeometry { name, meshes }))
}

fn parse_material(node: &AstNode) -> Result<(String, OgexMaterial), Error> {
    let id = node.name.clone().unwrap_or_default();
    if id.is_empty() {
        return Err(Error::invalid_input("ogex: Material is missing its `$` identifier"));
    }
    let name = node
        .child("Name")
        .and_then(AstNode::string_value)
        .unwrap_or("")
        .to_string();
    let mut diffuse = [0.8, 0.8, 0.8, 1.0];
    let mut specular = [0.0; 3];
    let mut texture = None;
    for child in &node.children {
        if child.kind.eq_ignore_ascii_case("Color") {
            let attrib = child.prop("attrib").unwrap_or("").to_ascii_lowercase();
            let numbers = child.numbers()?;
            if numbers.len() < 3 {
                return Err(Error::invalid_input(format!(
                    "ogex: Material `${id}` Color `{attrib}` needs three components"
                )));
            }
            let rgb = [numbers[0], numbers[1], numbers[2]];
            if attrib == "diffuse" {
                let alpha = numbers.get(3).copied().unwrap_or(1.0).clamp(0.0, 1.0);
                diffuse = [
                    srgb_to_linear(rgb[0]),
                    srgb_to_linear(rgb[1]),
                    srgb_to_linear(rgb[2]),
                    alpha,
                ];
            } else if attrib == "specular" {
                specular = [rgb[0].clamp(0.0, 1.0), rgb[1].clamp(0.0, 1.0), rgb[2].clamp(0.0, 1.0)];
            }
        } else if child.kind.eq_ignore_ascii_case("Texture") {
            let attrib = child.prop("attrib").unwrap_or("").to_ascii_lowercase();
            if attrib == "diffuse" {
                if let Some(uri) = child.string_value().filter(|value| !value.trim().is_empty()) {
                    texture = Some(uri.to_string());
                }
            }
        }
    }
    Ok((id, OgexMaterial { name, diffuse, specular, texture }))
}

fn parse_transform_block(node: &AstNode) -> Result<Transform, Error> {
    if let Some(child) = node.child("Transform") {
        if let Some(data) = &child.data {
            let values = child.numbers()?;
            if data.type_name.starts_with("float") && (values.len() == 12 || values.len() == 16) {
                let stride = if values.len() == 12 { 3 } else { 4 };
                let rows = [
                    [values[0], values[1], values[2]],
                    [values[stride], values[stride + 1], values[stride + 2]],
                    [values[stride * 2], values[stride * 2 + 1], values[stride * 2 + 2]],
                ];
                let translation = if stride == 3 {
                    [values[9], values[10], values[11]]
                } else {
                    [values[12], values[13], values[14]]
                };
                return Ok(Transform::from_rows(rows, translation));
            }
            return Err(Error::invalid_input(format!(
                "ogex: Transform expects float[12] or row-major float[16], found {} values",
                values.len()
            )));
        }
    }
    let mut translation = [0.0; 3];
    let mut rotation = Transform::identity();
    let mut scale = [1.0; 3];
    for child in &node.children {
        if child.kind.eq_ignore_ascii_case("Translation") {
            let numbers = child.numbers()?;
            translation = vec3(&numbers, 0, "Translation")?;
        } else if child.kind.eq_ignore_ascii_case("Scale") {
            let numbers = child.numbers()?;
            if numbers.len() == 1 {
                scale = [numbers[0]; 3];
            } else {
                scale = vec3(&numbers, 0, "Scale")?;
            }
        } else if child.kind.eq_ignore_ascii_case("Rotation") {
            let axis_name = child.prop("axis").unwrap_or("z").to_ascii_lowercase();
            let axis = match axis_name.as_str() {
                "x" | "1" => [1.0, 0.0, 0.0],
                "y" | "2" => [0.0, 1.0, 0.0],
                "z" | "3" => [0.0, 0.0, 1.0],
                other => {
                    return Err(Error::invalid_input(format!(
                        "ogex: unsupported Rotation axis `{other}`"
                    )));
                }
            };
            let numbers = child.numbers()?;
            let degrees = numbers
                .first()
                .copied()
                .ok_or_else(|| Error::invalid_input("ogex: Rotation has no angle"))?;
            rotation = rotation.compose(&Transform::rotation_axis_angle(axis, degrees.to_radians()));
        }
    }
    // Document order T * R * S.
    Ok(Transform::translation_only(translation)
        .compose(&rotation)
        .compose(&Transform::scale(scale)))
}

fn parse_node(node: &AstNode) -> Result<OgexNode, Error> {
    let name = node
        .child("Name")
        .and_then(AstNode::string_value)
        .unwrap_or("")
        .to_string();
    let object_ref = node
        .child("ObjectRef")
        .and_then(AstNode::string_value)
        .map(strip_reference)
        .filter(|value| !value.is_empty());
    let mut material_refs = Vec::new();
    for child in &node.children {
        if child.kind.eq_ignore_ascii_case("MaterialRef") {
            if let Some(value) = child
                .string_value()
                .map(strip_reference)
                .filter(|value| !value.is_empty())
            {
                material_refs.push(value);
            }
        }
    }
    let local = parse_transform_block(node)?;
    let mut children = Vec::new();
    for child in &node.children {
        if is_node_kind(&child.kind) {
            children.push(parse_node(child)?);
        }
    }
    Ok(OgexNode { name, object_ref, material_refs, local, children })
}

fn is_node_kind(kind: &str) -> bool {
    kind.eq_ignore_ascii_case("GeometryNode") || kind.eq_ignore_ascii_case("Node")
}

fn parse_scene(roots: &[AstNode]) -> Result<OgexScene, Error> {
    let mut scene = OgexScene::new();
    for node in roots {
        if node.kind.eq_ignore_ascii_case("Metric") {
            let key = node.prop("key").unwrap_or("").to_ascii_lowercase();
            if key == "distance" {
                let numbers = node.numbers()?;
                if let Some(value) = numbers.first().copied() {
                    if !value.is_finite() || value <= 0.0 {
                        return Err(Error::invalid_input("ogex: Metric distance must be positive"));
                    }
                    scene.distance_scale = value * 1000.0;
                }
            } else if key == "up" {
                if let Some(value) = node.string_value() {
                    scene.up_axis = value.trim().to_ascii_lowercase();
                }
            }
        } else if node.kind.eq_ignore_ascii_case("GeometryObject") {
            let (id, geometry) = parse_geometry(node)?;
            scene.geometries.insert(id, geometry);
        } else if node.kind.eq_ignore_ascii_case("Material") {
            let (id, material) = parse_material(node)?;
            scene.materials.insert(id, material);
        } else if is_node_kind(&node.kind) {
            scene.nodes.push(parse_node(node)?);
        }
    }
    if scene.nodes.is_empty() {
        return Err(Error::invalid_input("ogex: scene contains no GeometryNode"));
    }
    Ok(scene)
}

fn convert_up(point: [f32; 3], up_axis: &str) -> [f32; 3] {
    match up_axis {
        "z" => [point[0], point[2], -point[1]],
        "y" | "" => point,
        _ => point,
    }
}

fn convert_up_normal(normal: [f32; 3], up_axis: &str) -> [f32; 3] {
    match up_axis {
        "z" => [normal[0], normal[2], -normal[1]],
        "y" | "" => normal,
        _ => normal,
    }
}

/// Imports one OpenGEX text scene into a fresh document.
pub(crate) fn import_ogex_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let text = std::str::from_utf8(bytes)
        .map_err(|error| Error::invalid_input(format!("ogex: file is not UTF-8: {error}")))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let tokens = tokenize(text)?;
    let mut parser = Parser { tokens, index: 0 };
    let roots = parser.parse_documents()?;
    if roots.is_empty() {
        return Err(Error::invalid_input("ogex: file contains no structures"));
    }
    let scene = parse_scene(&roots)?;
    if !matches!(scene.up_axis.as_str(), "y" | "z" | "") {
        return Err(Error::invalid_input(format!(
            "ogex: unsupported Metric up axis `{}`",
            scene.up_axis
        )));
    }
    let map = resource_map(root, resources);
    let mut document = MeshDocument::new();
    let mut report = ImportReport::default();
    let mut material_cache: BTreeMap<String, u16> = BTreeMap::new();
    let mut warned_materials = BTreeSet::new();
    let mut used_definitions = BTreeSet::new();
    let mut used_objects = BTreeSet::new();
    let mut total_uvs = 0usize;
    let mut emitted_faces = 0usize;
    let mut object_counter = 0usize;

    let mut stack: Vec<(&OgexNode, Transform)> =
        scene.nodes.iter().rev().map(|node| (node, Transform::identity())).collect();
    while let Some((node, parent_world)) = stack.pop() {
        let world = parent_world.compose(&node.local);
        if let Some(object_ref) = &node.object_ref {
            let Some(geometry) = scene.geometries.get(object_ref) else {
                if strict {
                    return Err(Error::invalid_input(format!(
                        "ogex: node references missing GeometryObject `${object_ref}`"
                    )));
                }
                report.warnings.push(format!(
                    "ogex: node references missing GeometryObject `${object_ref}` and was skipped"
                ));
                for child in node.children.iter().rev() {
                    stack.push((child, world));
                }
                continue;
            };
            let total_groups: usize = geometry.meshes.iter().map(|mesh| mesh.groups.len()).sum();
            let base = if !node.name.trim().is_empty() {
                node.name.trim().to_string()
            } else if !geometry.name.trim().is_empty() {
                geometry.name.trim().to_string()
            } else {
                object_counter += 1;
                format!("ogex_object_{object_counter}")
            };
            let mut group_counter = 0usize;
            for mesh in &geometry.meshes {
                for message in &mesh.skipped {
                    report.warnings.push(format!("ogex: `{base}`: {message}"));
                }
                for group in &mesh.groups {
                    let material_ref = node.material_refs.get(group_counter).or_else(|| node.material_refs.first());
                    let material = match material_ref {
                        Some(id) => match scene.materials.get(id) {
                            Some(material) => Some(material),
                            None => {
                                if strict {
                                    return Err(Error::invalid_input(format!(
                                        "ogex: node references missing Material `${id}`"
                                    )));
                                }
                                if warned_materials.insert(id.clone()) {
                                    report.warnings.push(format!(
                                        "ogex: node references missing Material `${id}`; a default material was used"
                                    ));
                                }
                                None
                            }
                        },
                        None => None,
                    };
                    let cache_key = material_ref.cloned().unwrap_or_else(|| "<default>".to_string());
                    let material_slot = if let Some(slot) = material_cache.get(&cache_key) {
                        *slot
                    } else {
                        let (name, base_linear, roughness, texture_uri) = match material {
                            Some(material) => {
                                let name = if material.name.trim().is_empty() {
                                    format!("ogex_{cache_key}")
                                } else {
                                    material.name.clone()
                                };
                                let spec_max = material.specular.iter().copied().fold(0.0f32, f32::max);
                                (
                                    name,
                                    material.diffuse,
                                    (1.0 - spec_max * 0.9).clamp(0.04, 1.0),
                                    material.texture.clone(),
                                )
                            }
                            None => ("ogex_default".to_string(), [0.8, 0.8, 0.8, 1.0], 0.8, None),
                        };
                        if let Some(uri) = texture_uri.as_deref() {
                            if strict
                                && (find_resource(uri, &map).is_none()
                                    || resolve_texture_png(uri, &map).is_none())
                            {
                                return Err(Error::invalid_input(format!(
                                    "ogex: material `{name}` texture `{uri}` could not be resolved or decoded"
                                )));
                            }
                        }
                        let slot = add_static_material(
                            &mut document,
                            &mut report,
                            &map,
                            &StaticMaterialSpec {
                                name: &name,
                                base_linear,
                                roughness,
                                double_sided: true,
                                texture_uri: texture_uri.as_deref(),
                            },
                        )?;
                        material_cache.insert(cache_key, slot);
                        slot
                    };

                    let name = if total_groups > 1 {
                        format!("{base}_{}", group_counter + 1)
                    } else {
                        base.clone()
                    };
                    let flip_winding = world.determinant() < 0.0;
                    let mut draft = Mesh::new();
                    let mut vertex_map: BTreeMap<usize, VertexId> = BTreeMap::new();
                    for &source_index in group.iter().flatten() {
                        if !vertex_map.contains_key(&source_index) {
                            let world_point = world.apply_point(mesh.positions[source_index]);
                            let scaled = [
                                world_point[0] * scene.distance_scale,
                                world_point[1] * scene.distance_scale,
                                world_point[2] * scene.distance_scale,
                            ];
                            let converted = convert_up(scaled, &scene.up_axis);
                            if !converted.iter().all(|value| value.is_finite()) {
                                return Err(Error::invalid_input(format!(
                                    "ogex: object `{name}` produced a non-finite vertex"
                                )));
                            }
                            vertex_map.insert(source_index, draft.add_vertex(converted));
                        }
                    }
                    let mut uv_samples = Vec::new();
                    let mut corner_normals = Vec::new();
                    let mut normals_complete = mesh.normals.is_some();
                    let mut skipped = 0usize;
                    let mut face_count = 0usize;
                    for tri in group {
                        let ids = [
                            *vertex_map.get(&tri[0]).unwrap(),
                            *vertex_map.get(&tri[1]).unwrap(),
                            *vertex_map.get(&tri[2]).unwrap(),
                        ];
                        let ordered = if flip_winding { [ids[0], ids[2], ids[1]] } else { ids };
                        if ordered[0] == ordered[1] || ordered[1] == ordered[2] || ordered[0] == ordered[2] {
                            skipped += 1;
                            continue;
                        }
                        let face = draft.add_face(&ordered).map_err(|error| {
                            Error::invalid_input(format!("ogex: object `{name}`: {}", error.message))
                        })?;
                        draft.set_material(face, material_slot)?;
                        let source_order = if flip_winding { [0usize, 2, 1] } else { [0usize, 1, 2] };
                        for (output_corner, source_corner) in source_order.iter().enumerate() {
                            let vertex_index = tri[*source_corner];
                            if let Some(uv) = mesh.uvs.as_ref().and_then(|uvs| uvs.get(vertex_index)) {
                                uv_samples.push(CornerUv {
                                    face,
                                    corner: output_corner as u32,
                                    uv: *uv,
                                });
                            }
                            match mesh.normals.as_ref().and_then(|normals| normals.get(vertex_index)) {
                                Some(normal) => {
                                    if normals_complete {
                                        let world_normal = world.apply_normal(*normal);
                                        let converted = normalize_or(
                                            convert_up_normal(world_normal, &scene.up_axis),
                                            [0.0, 1.0, 0.0],
                                        );
                                        corner_normals.push(CornerNormal {
                                            face,
                                            corner: output_corner as u32,
                                            normal: converted,
                                        });
                                    }
                                }
                                None => normals_complete = false,
                            }
                        }
                        face_count += 1;
                    }
                    if face_count == 0 {
                        report.warnings.push(format!("ogex: object `{name}` has no renderable triangles"));
                        group_counter += 1;
                        continue;
                    }
                    if skipped > 0 {
                        report.warnings.push(format!(
                            "ogex: object `{name}` skipped {skipped} degenerate triangle(s)"
                        ));
                    }
                    if normals_complete && !corner_normals.is_empty() {
                        draft.set_corner_normals(&corner_normals)?;
                    } else if mesh.normals.is_some() && !normals_complete {
                        report.warnings.push(format!(
                            "ogex: object `{name}` has incomplete normals; normals were omitted"
                        ));
                    }
                    if !uv_samples.is_empty() {
                        draft.set_corner_uvs(&uv_samples)?;
                    }
                    total_uvs += uv_samples.len();
                    emitted_faces += face_count;
                    let definition_name = dedupe_name(&name, &used_definitions);
                    used_definitions.insert(definition_name.clone());
                    let object_name = dedupe_name(&name, &used_objects);
                    used_objects.insert(object_name.clone());
                    let definition = document.add_definition(&definition_name, draft)?;
                    document.add_object(&object_name, definition, Affine3::IDENTITY)?;
                    group_counter += 1;
                }
            }
        }
        for child in node.children.iter().rev() {
            stack.push((child, world));
        }
    }

    if document.objects().is_empty() {
        return Err(Error::invalid_input("ogex: scene has no renderable mesh objects"));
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