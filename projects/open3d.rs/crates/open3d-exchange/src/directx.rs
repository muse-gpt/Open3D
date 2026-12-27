//! Native DirectX `.x` text scene reader.
//!
//! Reads Microsoft DirectX ASCII `.x` files (`xof 0302txt` / `xof 0303txt`):
//! `Frame` hierarchies with row-major `FrameTransformMatrix` transforms, `Mesh`
//! vertices/faces, `MeshNormals`, per-vertex `MeshTextureCoords`,
//! `MeshMaterialList` with inline `Material` records and `TextureFilename` image
//! names. Binary `.x` files are refused explicitly. DirectX uses a left-handed
//! Y-up space, so world-space vertices and normals are mirrored with
//! `(x, y, z) -> (x, y, -z)`; the reflection turns clockwise source faces into
//! counter-clockwise document faces, and UVs are converted from top-left origin
//! to the document's V-up convention. Polygons are triangulated as fans.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use geometry::Affine3;
use media_mesh::{CornerNormal, CornerUv, ImportReport, Mesh, MeshDocument, VertexId};
use media_types::Error;

use crate::static_util::{
    StaticMaterialSpec, add_static_material, dedupe_name, find_resource, resource_map, srgb_rgba_to_linear,
};

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Ident(String),
    Number(f32),
    Str(String),
    LBrace,
    RBrace,
    Comma,
    Semi,
}

#[derive(Clone, Debug)]
struct XMaterial {
    name: Option<String>,
    diffuse: [f32; 4],
    power: f32,
    texture: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct XMesh {
    name: Option<String>,
    vertices: Vec<[f32; 3]>,
    faces: Vec<Vec<u32>>,
    normals: Option<Vec<[f32; 3]>>,
    normal_faces: Option<Vec<Vec<u32>>>,
    uvs: Option<Vec<[f32; 2]>>,
    materials: Vec<XMaterial>,
    face_materials: Vec<u32>,
}

#[derive(Clone, Debug)]
struct XFrame {
    name: String,
    matrix: Option<[f32; 16]>,
    meshes: Vec<XMesh>,
    children: Vec<XFrame>,
}

#[derive(Default)]
struct XStats {
    unknown_blocks: BTreeMap<String, usize>,
    skipped_degenerate: usize,
    invalid_normals: usize,
    invalid_uvs: usize,
    skipped_materials: usize,
}

fn tokenize(text: &str) -> Result<Vec<Token>, Error> {
    let bytes = text.as_bytes();
    let mut cursor = 0usize;
    let mut tokens = Vec::new();
    while cursor < bytes.len() {
        let byte = bytes[cursor];
        if byte.is_ascii_whitespace() {
            cursor += 1;
            continue;
        }
        if byte == b'#' || (byte == b'/' && bytes.get(cursor + 1) == Some(&b'/')) {
            while cursor < bytes.len() && bytes[cursor] != b'\n' {
                cursor += 1;
            }
            continue;
        }
        if byte == b'/' && bytes.get(cursor + 1) == Some(&b'*') {
            cursor += 2;
            let mut closed = false;
            while cursor + 1 < bytes.len() {
                if bytes[cursor] == b'*' && bytes[cursor + 1] == b'/' {
                    cursor += 2;
                    closed = true;
                    break;
                }
                cursor += 1;
            }
            if !closed {
                return Err(Error::invalid_input("directx: unterminated block comment"));
            }
            continue;
        }
        match byte {
            b'{' => {
                tokens.push(Token::LBrace);
                cursor += 1;
            }
            b'}' => {
                tokens.push(Token::RBrace);
                cursor += 1;
            }
            b',' => {
                tokens.push(Token::Comma);
                cursor += 1;
            }
            b';' => {
                tokens.push(Token::Semi);
                cursor += 1;
            }
            b'<' => {
                cursor += 1;
                while cursor < bytes.len() && bytes[cursor] != b'>' {
                    cursor += 1;
                }
                if cursor >= bytes.len() {
                    return Err(Error::invalid_input("directx: unterminated GUID token"));
                }
                cursor += 1;
            }
            b'"' => {
                cursor += 1;
                let mut value = String::new();
                let mut closed = false;
                while cursor < bytes.len() {
                    let current = bytes[cursor];
                    cursor += 1;
                    if current == b'"' {
                        closed = true;
                        break;
                    }
                    if current == b'\\' && cursor < bytes.len() {
                        let escaped = bytes[cursor];
                        cursor += 1;
                        match escaped {
                            b'"' => value.push('"'),
                            b'\\' => value.push('\\'),
                            b'n' => value.push('\n'),
                            b'r' => value.push('\r'),
                            b't' => value.push('\t'),
                            other => {
                                value.push('\\');
                                value.push(other as char);
                            }
                        }
                    } else {
                        value.push(current as char);
                    }
                }
                if !closed {
                    return Err(Error::invalid_input("directx: unterminated string literal"));
                }
                tokens.push(Token::Str(value));
            }
            b'0'..=b'9' | b'+' | b'-' | b'.' => {
                let start = cursor;
                if byte == b'+' || byte == b'-' {
                    cursor += 1;
                }
                let mut digits = false;
                while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
                    cursor += 1;
                    digits = true;
                }
                if cursor < bytes.len() && bytes[cursor] == b'.' {
                    cursor += 1;
                    while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
                        cursor += 1;
                        digits = true;
                    }
                }
                if digits && cursor < bytes.len() && (bytes[cursor] == b'e' || bytes[cursor] == b'E') {
                    let exponent_start = cursor;
                    cursor += 1;
                    if cursor < bytes.len() && (bytes[cursor] == b'+' || bytes[cursor] == b'-') {
                        cursor += 1;
                    }
                    let mut exponent_digits = false;
                    while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
                        cursor += 1;
                        exponent_digits = true;
                    }
                    if !exponent_digits {
                        cursor = exponent_start;
                    }
                }
                if !digits {
                    return Err(Error::invalid_input(format!(
                        "directx: invalid numeric token at byte {start}"
                    )));
                }
                let raw = std::str::from_utf8(&bytes[start..cursor])
                    .map_err(|_| Error::invalid_input("directx: numeric token is not UTF-8"))?;
                let value = raw
                    .parse::<f32>()
                    .map_err(|_| Error::invalid_input(format!("directx: `{raw}` is not a number")))?;
                if !value.is_finite() {
                    return Err(Error::invalid_input(format!("directx: `{raw}` is not finite")));
                }
                tokens.push(Token::Number(value));
            }
            _ if byte.is_ascii_alphabetic() || byte == b'_' => {
                let start = cursor;
                cursor += 1;
                while cursor < bytes.len()
                    && (bytes[cursor].is_ascii_alphanumeric() || matches!(bytes[cursor], b'_' | b'.' | b'-' | b'$'))
                {
                    cursor += 1;
                }
                let raw = std::str::from_utf8(&bytes[start..cursor])
                    .map_err(|_| Error::invalid_input("directx: identifier is not UTF-8"))?;
                tokens.push(Token::Ident(raw.to_string()));
            }
            other => {
                return Err(Error::invalid_input(format!(
                    "directx: unexpected character `{}` at byte {cursor}",
                    other as char
                )))
            }
        }
    }
    Ok(tokens)
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    unknown_blocks: BTreeMap<String, usize>,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self { tokens, pos: 0, unknown_blocks: BTreeMap::new() }
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn bump(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.pos).cloned();
        if token.is_some() {
            self.pos += 1;
        }
        token
    }

    fn skip_separators(&mut self) {
        while matches!(self.peek(), Some(Token::Comma | Token::Semi)) {
            self.pos += 1;
        }
    }

    fn expect_lbrace(&mut self, context: &str) -> Result<(), Error> {
        self.skip_separators();
        match self.bump() {
            Some(Token::LBrace) => Ok(()),
            other => Err(Error::invalid_input(format!(
                "directx: {context} expected `{{`, found {other:?}"
            ))),
        }
    }

    fn expect_rbrace(&mut self, context: &str) -> Result<(), Error> {
        self.skip_separators();
        match self.bump() {
            Some(Token::RBrace) => Ok(()),
            other => Err(Error::invalid_input(format!(
                "directx: {context} expected `}}`, found {other:?}"
            ))),
        }
    }

    fn next_number(&mut self, context: &str) -> Result<f32, Error> {
        loop {
            match self.peek() {
                Some(Token::Comma | Token::Semi) => self.pos += 1,
                _ => break,
            }
        }
        match self.bump() {
            Some(Token::Number(value)) => Ok(value),
            other => Err(Error::invalid_input(format!(
                "directx: {context} expected a number, found {other:?}"
            ))),
        }
    }

    fn next_u32(&mut self, context: &str) -> Result<u32, Error> {
        let value = self.next_number(context)?;
        if value < 0.0 || value > u32::MAX as f32 || (value - value.round()).abs() > 1.0e-3 {
            return Err(Error::invalid_input(format!(
                "directx: {context} expected a non-negative integer, found {value}"
            )));
        }
        Ok(value.round() as u32)
    }

    fn skip_block_after_lbrace(&mut self, context: &str) -> Result<(), Error> {
        let mut depth = 1usize;
        while let Some(token) = self.bump() {
            match token {
                Token::LBrace => depth += 1,
                Token::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(());
                    }
                }
                _ => {}
            }
        }
        Err(Error::invalid_input(format!("directx: {context} block is not closed")))
    }

    fn data_header(&mut self, context: &str) -> Result<(String, Option<String>), Error> {
        self.skip_separators();
        let kind = match self.bump() {
            Some(Token::Ident(value)) => value,
            other => {
                return Err(Error::invalid_input(format!(
                    "directx: {context} expected an object name, found {other:?}"
                )))
            }
        };
        let name = match self.peek() {
            Some(Token::Ident(_)) | Some(Token::Str(_)) => match self.bump() {
                Some(Token::Ident(value)) | Some(Token::Str(value)) => Some(value),
                _ => None,
            },
            _ => None,
        };
        self.expect_lbrace(&format!("{context} `{kind}`"))?;
        Ok((kind, name))
    }

    fn skip_object(&mut self, context: &str) -> Result<(), Error> {
        let _ = self.data_header(context)?;
        self.skip_block_after_lbrace(context)
    }

    fn note_unknown(&mut self, kind: &str) {
        *self.unknown_blocks.entry(kind.to_string()).or_default() += 1;
    }
}

fn parse_vector3(parser: &mut Parser, context: &str) -> Result<[f32; 3], Error> {
    Ok([
        parser.next_number(&format!("{context} x"))?,
        parser.next_number(&format!("{context} y"))?,
        parser.next_number(&format!("{context} z"))?,
    ])
}

fn parse_material(parser: &mut Parser, name: Option<String>) -> Result<XMaterial, Error> {
    let diffuse = [
        parser.next_number("material diffuse r")?,
        parser.next_number("material diffuse g")?,
        parser.next_number("material diffuse b")?,
        parser.next_number("material diffuse a")?,
    ];
    let power = parser.next_number("material power")?;
    for label in ["specular r", "specular g", "specular b", "emissive r", "emissive g", "emissive b"] {
        let _ = parser.next_number(&format!("material {label}"))?;
    }
    let mut texture = None;
    loop {
        parser.skip_separators();
        match parser.peek() {
            Some(Token::RBrace) => {
                parser.bump();
                break;
            }
            Some(Token::Ident(_)) => {
                let (kind, _) = parser.data_header("material")?;
                if kind == "TextureFilename" {
                    parser.skip_separators();
                    match parser.bump() {
                        Some(Token::Str(value)) | Some(Token::Ident(value)) => {
                            if texture.is_none() && !value.trim().is_empty() {
                                texture = Some(value);
                            }
                        }
                        _ => {}
                    }
                    // Consume the remainder of the TextureFilename block (usually `; }`).
                    let mut depth = 1usize;
                    while let Some(token) = parser.bump() {
                        match token {
                            Token::LBrace => depth += 1,
                            Token::RBrace => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                } else {
                    parser.skip_block_after_lbrace(&format!("material `{kind}`"))?;
                }
            }
            Some(_) => {
                parser.bump();
            }
            None => return Err(Error::invalid_input("directx: material block is not closed")),
        }
    }
    Ok(XMaterial { name, diffuse, power, texture })
}

fn parse_mesh_normals(parser: &mut Parser) -> Result<(Vec<[f32; 3]>, Vec<Vec<u32>>), Error> {
    let count = parser.next_u32("MeshNormals normal count")? as usize;
    if count > 4_000_000 {
        return Err(Error::invalid_input("directx: MeshNormals normal count is too large"));
    }
    let mut normals = Vec::with_capacity(count);
    for index in 0..count {
        normals.push(parse_vector3(parser, &format!("MeshNormals normal {index}"))?);
    }
    let face_count = parser.next_u32("MeshNormals face count")? as usize;
    if face_count > 4_000_000 {
        return Err(Error::invalid_input("directx: MeshNormals face count is too large"));
    }
    let mut faces = Vec::with_capacity(face_count);
    for index in 0..face_count {
        let corners = parser.next_u32(&format!("MeshNormals face {index} corner count"))? as usize;
        if corners > 16_384 {
            return Err(Error::invalid_input("directx: MeshNormals face corner count is too large"));
        }
        let mut values = Vec::with_capacity(corners);
        for corner in 0..corners {
            let normal_index = parser.next_u32(&format!("MeshNormals face {index} corner {corner}"))?;
            if normal_index as usize >= normals.len() {
                return Err(Error::invalid_input(format!(
                    "directx: MeshNormals face {index} corner {corner} references normal {normal_index} but only {} normals exist",
                    normals.len()
                )));
            }
            values.push(normal_index);
        }
        faces.push(values);
    }
    parser.expect_rbrace("MeshNormals")?;
    Ok((normals, faces))
}

fn parse_mesh_texture_coords(parser: &mut Parser) -> Result<Vec<[f32; 2]>, Error> {
    let count = parser.next_u32("MeshTextureCoords count")? as usize;
    if count > 4_000_000 {
        return Err(Error::invalid_input("directx: MeshTextureCoords count is too large"));
    }
    let mut uvs = Vec::with_capacity(count);
    for index in 0..count {
        uvs.push([
            parser.next_number(&format!("MeshTextureCoords {index} u"))?,
            parser.next_number(&format!("MeshTextureCoords {index} v"))?,
        ]);
    }
    parser.expect_rbrace("MeshTextureCoords")?;
    Ok(uvs)
}

fn parse_mesh_material_list(
    parser: &mut Parser,
    vertex_count: usize,
    face_count: usize,
) -> Result<(Vec<XMaterial>, Vec<u32>), Error> {
    let material_count = parser.next_u32("MeshMaterialList material count")? as usize;
    let face_index_count = parser.next_u32("MeshMaterialList face index count")? as usize;
    if material_count > 100_000 || face_index_count > 4_000_000 {
        return Err(Error::invalid_input("directx: MeshMaterialList counts are too large"));
    }
    let mut face_materials = Vec::with_capacity(face_index_count);
    for index in 0..face_index_count {
        face_materials.push(parser.next_u32(&format!("MeshMaterialList face index {index}"))?);
    }
    let _ = (vertex_count, face_count);
    let mut materials = Vec::new();
    loop {
        parser.skip_separators();
        match parser.peek() {
            Some(Token::RBrace) => {
                parser.bump();
                break;
            }
            Some(Token::LBrace) => {
                // Named material reference: `{ MaterialName }`.
                parser.bump();
                parser.skip_block_after_lbrace("MeshMaterialList material reference")?;
            }
            Some(Token::Ident(_)) => {
                let (kind, name) = parser.data_header("MeshMaterialList")?;
                if kind == "Material" {
                    let material = parse_material(parser, name)?;
                    materials.push(material);
                } else {
                    parser.note_unknown(&kind);
                    parser.skip_block_after_lbrace(&format!("MeshMaterialList `{kind}`"))?;
                }
            }
            Some(_) => {
                parser.bump();
            }
            None => return Err(Error::invalid_input("directx: MeshMaterialList block is not closed")),
        }
    }
    Ok((materials, face_materials))
}

fn parse_mesh(parser: &mut Parser, name: Option<String>) -> Result<XMesh, Error> {
    let vertex_count = parser.next_u32("Mesh vertex count")? as usize;
    if vertex_count > 4_000_000 {
        return Err(Error::invalid_input("directx: Mesh vertex count is too large"));
    }
    let mut vertices = Vec::with_capacity(vertex_count);
    for index in 0..vertex_count {
        vertices.push(parse_vector3(parser, &format!("Mesh vertex {index}"))?);
    }
    let face_count = parser.next_u32("Mesh face count")? as usize;
    if face_count > 4_000_000 {
        return Err(Error::invalid_input("directx: Mesh face count is too large"));
    }
    let mut faces = Vec::with_capacity(face_count);
    for index in 0..face_count {
        let corners = parser.next_u32(&format!("Mesh face {index} corner count"))? as usize;
        if corners < 3 || corners > 16_384 {
            return Err(Error::invalid_input(format!(
                "directx: Mesh face {index} declares {corners} corners; faces need at least 3"
            )));
        }
        let mut face = Vec::with_capacity(corners);
        for corner in 0..corners {
            let vertex = parser.next_u32(&format!("Mesh face {index} corner {corner}"))?;
            if vertex as usize >= vertex_count {
                return Err(Error::invalid_input(format!(
                    "directx: Mesh face {index} corner {corner} references vertex {vertex} but only {vertex_count} vertices exist"
                )));
            }
            face.push(vertex);
        }
        faces.push(face);
    }
    let mut mesh = XMesh {
        name,
        vertices,
        faces,
        ..XMesh::default()
    };
    loop {
        parser.skip_separators();
        match parser.peek() {
            Some(Token::RBrace) => {
                parser.bump();
                break;
            }
            Some(Token::Ident(_)) => {
                let (kind, _) = parser.data_header("Mesh")?;
                match kind.as_str() {
                    "MeshNormals" => {
                        let (normals, normal_faces) = parse_mesh_normals(parser)?;
                        mesh.normals = Some(normals);
                        mesh.normal_faces = Some(normal_faces);
                    }
                    "MeshTextureCoords" => {
                        mesh.uvs = Some(parse_mesh_texture_coords(parser)?);
                    }
                    "MeshMaterialList" => {
                        let (materials, face_materials) = parse_mesh_material_list(parser, mesh.vertices.len(), mesh.faces.len())?;
                        mesh.materials = materials;
                        mesh.face_materials = face_materials;
                    }
                    _ => {
                        parser.note_unknown(&kind);
                        parser.skip_block_after_lbrace(&format!("Mesh `{kind}`"))?;
                    }
                }
            }
            Some(_) => {
                parser.bump();
            }
            None => return Err(Error::invalid_input("directx: Mesh block is not closed")),
        }
    }
    Ok(mesh)
}

fn parse_frame(parser: &mut Parser, name: String) -> Result<XFrame, Error> {
    let mut frame = XFrame {
        name,
        matrix: None,
        meshes: Vec::new(),
        children: Vec::new(),
    };
    loop {
        parser.skip_separators();
        match parser.peek() {
            Some(Token::RBrace) => {
                parser.bump();
                break;
            }
            Some(Token::Ident(_)) => {
                let (kind, child_name) = parser.data_header("Frame")?;
                match kind.as_str() {
                    "FrameTransformMatrix" => {
                        let mut matrix = [0.0f32; 16];
                        for index in 0..16 {
                            matrix[index] = parser.next_number(&format!("FrameTransformMatrix element {index}"))?;
                        }
                        parser.expect_rbrace("FrameTransformMatrix")?;
                        frame.matrix = Some(matrix);
                    }
                    "Frame" => {
                        frame.children.push(parse_frame(parser, child_name.unwrap_or_else(|| "Frame".to_string()))?);
                    }
                    "Mesh" => {
                        frame.meshes.push(parse_mesh(parser, child_name)?);
                    }
                    _ => {
                        parser.note_unknown(&kind);
                        parser.skip_block_after_lbrace(&format!("Frame `{kind}`"))?;
                    }
                }
            }
            Some(_) => {
                parser.bump();
            }
            None => return Err(Error::invalid_input(format!("directx: Frame `{}` is not closed", frame.name))),
        }
    }
    Ok(frame)
}

struct XScene {
    frames: Vec<XFrame>,
    top_meshes: Vec<XMesh>,
    unknown_blocks: BTreeMap<String, usize>,
}

fn parse_x_scene(bytes: &[u8]) -> Result<XScene, Error> {
    if bytes.starts_with(b"xof ") && (bytes.len() < 16 || !bytes[..16].windows(3).any(|window| window == b"txt")) {
        return Err(Error::invalid_input(
            "directx: binary `.x` files (`xof ...bin`) are not supported; export an ASCII `.x` file",
        ));
    }
    let text = std::str::from_utf8(bytes).map_err(|error| Error::invalid_input(format!("directx: the file is not UTF-8: {error}")))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let line_end = text.find(['\r', '\n']).unwrap_or(text.len());
    let header = text[..line_end].trim();
    let lower = header.to_ascii_lowercase();
    if !lower.starts_with("xof ") {
        return Err(Error::invalid_input("directx: expected an `xof 0302txt` or `xof 0303txt` header"));
    }
    if lower.contains("bin") {
        return Err(Error::invalid_input(
            "directx: binary `.x` files are not supported; export an ASCII `.x` file",
        ));
    }
    if !lower.contains("txt") {
        return Err(Error::invalid_input(format!("directx: unrecognized `.x` header `{header}`")));
    }
    let body = &text[line_end..];
    let tokens = tokenize(body)?;
    let mut parser = Parser::new(tokens);
    let mut frames = Vec::new();
    let mut top_meshes = Vec::new();
    loop {
        parser.skip_separators();
        match parser.peek() {
            None => break,
            Some(Token::Ident(_)) => {
                let first = match parser.peek() {
                    Some(Token::Ident(value)) => value.clone(),
                    _ => unreachable!(),
                };
                if first == "template" {
                    parser.bump();
                    // Template name and GUID are optional before the `{`.
                    parser.skip_separators();
                    if matches!(parser.peek(), Some(Token::Ident(_))) {
                        parser.bump();
                    }
                    parser.expect_lbrace("template")?;
                    parser.skip_block_after_lbrace("template")?;
                    continue;
                }
                let (kind, name) = parser.data_header("top-level")?;
                match kind.as_str() {
                    "Header" => parser.skip_block_after_lbrace("Header")?,
                    "Frame" => frames.push(parse_frame(&mut parser, name.unwrap_or_else(|| "Frame".to_string()))?),
                    "Mesh" => top_meshes.push(parse_mesh(&mut parser, name)?),
                    _ => {
                        parser.note_unknown(&kind);
                        parser.skip_block_after_lbrace(&format!("top-level `{kind}`"))?;
                    }
                }
            }
            Some(_) => {
                return Err(Error::invalid_input(format!(
                    "directx: unexpected token at top level: {:?}",
                    parser.peek()
                )))
            }
        }
    }
    if frames.is_empty() && top_meshes.is_empty() {
        return Err(Error::invalid_input("directx: file contains no Frame or Mesh objects"));
    }
    Ok(XScene { frames, top_meshes, unknown_blocks: parser.unknown_blocks })
}

fn matrix16_to_affine(matrix: &[f32; 16], context: &str) -> Result<Affine3, Error> {
    if matrix.iter().any(|value| !value.is_finite()) {
        return Err(Error::invalid_input(format!("directx: {context} matrix is not finite")));
    }
    // Row-vector convention: translation is the fourth row, and the 3x3 basis
    // is transposed when moving to column-vector storage.
    let m = geometry::Mat3::from_columns(
        [matrix[0], matrix[1], matrix[2]],
        [matrix[4], matrix[5], matrix[6]],
        [matrix[8], matrix[9], matrix[10]],
    );
    Ok(Affine3 { m, t: [matrix[12], matrix[13], matrix[14]] })
}

fn build_mesh(
    mesh: &XMesh,
    object_name: &str,
    world: &Affine3,
    document: &mut MeshDocument,
    report: &mut ImportReport,
    stats: &mut XStats,
    used_definitions: &mut BTreeSet<String>,
    used_objects: &mut BTreeSet<String>,
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
) -> Result<Option<(usize, usize, usize)>, Error> {
    if mesh.faces.is_empty() || mesh.vertices.is_empty() {
        return Ok(None);
    }
    let mut material_slots: Vec<u16> = Vec::with_capacity(mesh.materials.len());
    for (index, material) in mesh.materials.iter().enumerate() {
        let texture = material.texture.as_deref().map(str::trim).filter(|value| !value.is_empty());
        if let Some(uri) = texture {
            if strict && find_resource(uri, resources).is_none() {
                return Err(Error::invalid_input(format!(
                    "directx: material `{}` texture `{uri}` could not be resolved",
                    material.name.clone().unwrap_or_else(|| format!("{object_name}_material_{index}"))
                )));
            }
        }
        let name = material
            .name
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| format!("{object_name}_material_{index}"));
        let diffuse = [
            material.diffuse[0].clamp(0.0, 1.0),
            material.diffuse[1].clamp(0.0, 1.0),
            material.diffuse[2].clamp(0.0, 1.0),
        ];
        let alpha = material.diffuse[3].clamp(0.0, 1.0);
        let roughness = (1.0 - (material.power.max(0.0) / 100.0).clamp(0.0, 1.0) * 0.9).clamp(0.04, 1.0);
        let slot = add_static_material(
            document,
            report,
            resources,
            &StaticMaterialSpec {
                name: &name,
                base_linear: srgb_rgba_to_linear(diffuse, alpha),
                roughness,
                double_sided: true,
                texture_uri: texture,
            },
        )?;
        material_slots.push(slot);
    }

    let world_vertices: Vec<[f32; 3]> = mesh
        .vertices
        .iter()
        .map(|point| {
            let world_point = world.apply_point(*point);
            [world_point[0], world_point[1], -world_point[2]]
        })
        .collect();
    let mut mesh_out = Mesh::new();
    for point in &world_vertices {
        mesh_out.add_vertex(*point);
    }
    let mut uvs: Vec<CornerUv> = Vec::new();
    let mut normals: Vec<CornerNormal> = Vec::new();
    let mut uv_count = 0usize;
    let mut uv_valid = match mesh.uvs.as_ref() {
        Some(values) if values.len() == mesh.vertices.len() => true,
        Some(_) => {
            stats.invalid_uvs += 1;
            false
        }
        None => false,
    };
    if mesh.uvs.as_ref().is_some_and(|values| values.len() == mesh.vertices.len()) {
        if mesh.uvs.as_ref().is_some_and(|values| values.iter().any(|uv| !uv[0].is_finite() || !uv[1].is_finite())) {
            uv_valid = false;
            stats.invalid_uvs += 1;
        }
    }
    let normal_ok = mesh
        .normals
        .as_ref()
        .zip(mesh.normal_faces.as_ref())
        .is_some_and(|(_normals, faces)| faces.len() == mesh.faces.len() && faces.iter().enumerate().all(|(index, face)| face.len() == mesh.faces[index].len() || face.len() == 1));
    let material_ok = mesh.face_materials.len() == mesh.faces.len();
    if !mesh.face_materials.is_empty() && !material_ok {
        stats.skipped_materials += 1;
    }
    let mut geometry_faces = 0usize;
    for (face_index, polygon) in mesh.faces.iter().enumerate() {
        if polygon.len() < 3 {
            stats.skipped_degenerate += 1;
            if strict {
                return Err(Error::invalid_input(format!(
                    "directx: object `{object_name}` face {face_index} has fewer than 3 corners"
                )));
            }
            continue;
        }
        let unique: BTreeSet<u32> = polygon.iter().copied().collect();
        if unique.len() < 3 {
            stats.skipped_degenerate += 1;
            if strict {
                return Err(Error::invalid_input(format!("directx: object `{object_name}` face {face_index} repeats a vertex")));
            }
            continue;
        }
        let material_slot = if material_ok {
            let index = mesh.face_materials[face_index];
            match material_slots.get(index as usize).copied() {
                Some(slot) => Some(slot),
                None => {
                    stats.skipped_materials += 1;
                    if strict {
                        return Err(Error::invalid_input(format!(
                            "directx: object `{object_name}` face {face_index} references material {index} but only {} materials exist",
                            material_slots.len()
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
            let face = mesh_out
                .add_face(&ids)
                .map_err(|error| Error::invalid_input(format!("directx: object `{object_name}`: {}", error.message)))?;
            if let Some(slot) = material_slot {
                mesh_out.set_material(face, slot)?;
            }
            if uv_valid {
                if let Some(uv_values) = mesh.uvs.as_ref() {
                    for (output_corner, source_corner) in source_corners.iter().enumerate() {
                        let vertex = polygon[*source_corner] as usize;
                        let uv = uv_values[vertex];
                        uvs.push(CornerUv { face, corner: output_corner as u32, uv: [uv[0], 1.0 - uv[1]] });
                        uv_count += 1;
                    }
                }
            }
            if normal_ok {
                if let (Some(normal_values), Some(normal_faces)) = (mesh.normals.as_ref(), mesh.normal_faces.as_ref()) {
                    for (output_corner, source_corner) in source_corners.iter().enumerate() {
                        let normal_index = if normal_faces[face_index].len() == 1 {
                            normal_faces[face_index][0]
                        } else {
                            normal_faces[face_index][*source_corner]
                        };
                        let source_normal = normal_values[normal_index as usize];
                        let transformed = world.apply_vector(source_normal);
                        let mirrored = [transformed[0], transformed[1], -transformed[2]];
                        let length = (mirrored[0] * mirrored[0] + mirrored[1] * mirrored[1] + mirrored[2] * mirrored[2]).sqrt();
                        if length > 1.0e-8 && length.is_finite() {
                            normals.push(CornerNormal {
                                face,
                                corner: output_corner as u32,
                                normal: [mirrored[0] / length, mirrored[1] / length, mirrored[2] / length],
                            });
                        } else {
                            stats.invalid_normals += 1;
                        }
                    }
                }
            }
            geometry_faces += 1;
        }
    }
    if geometry_faces == 0 {
        return Ok(None);
    }
    if !uvs.is_empty() {
        mesh_out.set_corner_uvs(&uvs)?;
    }
    if !normals.is_empty() {
        mesh_out.set_corner_normals(&normals)?;
    }
    let vertex_count = world_vertices.len();
    let definition_name = dedupe_name(object_name, used_definitions);
    used_definitions.insert(definition_name.clone());
    let object_name = dedupe_name(object_name, used_objects);
    used_objects.insert(object_name.clone());
    let definition = document.add_definition(&definition_name, mesh_out)?;
    document.add_object(&object_name, definition, Affine3::IDENTITY)?;
    Ok(Some((vertex_count, geometry_faces, uv_count)))
}

fn visit_frame(
    frame: &XFrame,
    parent: &Affine3,
    document: &mut MeshDocument,
    report: &mut ImportReport,
    stats: &mut XStats,
    used_definitions: &mut BTreeSet<String>,
    used_objects: &mut BTreeSet<String>,
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
) -> Result<(), Error> {
    let world = if let Some(matrix) = frame.matrix.as_ref() {
        parent.then(&matrix16_to_affine(matrix, &format!("Frame `{}`", frame.name))?)
    } else {
        *parent
    };
    for (index, mesh) in frame.meshes.iter().enumerate() {
        let name = if frame.meshes.len() == 1 {
            frame.name.clone()
        } else {
            format!("{}_{}", frame.name, index + 1)
        };
        let name = mesh.name.clone().filter(|value| !value.trim().is_empty()).unwrap_or(name);
        if let Some((vertices, faces, uv_count)) = build_mesh(
            mesh,
            &name,
            &world,
            document,
            report,
            stats,
            used_definitions,
            used_objects,
            resources,
            strict,
        )? {
            let _ = vertices;
            report.vertices += vertices;
            report.faces += faces;
            report.uv_corners += uv_count;
        }
    }
    for child in &frame.children {
        visit_frame(
            child,
            &world,
            document,
            report,
            stats,
            used_definitions,
            used_objects,
            resources,
            strict,
        )?;
    }
    Ok(())
}

/// Imports one DirectX ASCII `.x` scene into an editable static document.
pub(crate) fn import_directx_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let scene = parse_x_scene(bytes)?;
    let map = resource_map(root, resources);
    let mut document = MeshDocument::new();
    let mut report = ImportReport::default();
    let mut stats = XStats::default();
    let mut used_definitions = BTreeSet::new();
    let mut used_objects = BTreeSet::new();
    for frame in &scene.frames {
        visit_frame(
            frame,
            &Affine3::IDENTITY,
            &mut document,
            &mut report,
            &mut stats,
            &mut used_definitions,
            &mut used_objects,
            &map,
            strict,
        )?;
    }
    for (index, mesh) in scene.top_meshes.iter().enumerate() {
        let object_name = mesh
            .name
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| format!("directx_mesh_{}", index + 1));
        if let Some((vertices, faces, uv_count)) = build_mesh(
            mesh,
            &object_name,
            &Affine3::IDENTITY,
            &mut document,
            &mut report,
            &mut stats,
            &mut used_definitions,
            &mut used_objects,
            &map,
            strict,
        )? {
            report.vertices += vertices;
            report.faces += faces;
            report.uv_corners += uv_count;
        }
    }
    if document.objects().is_empty() {
        return Err(Error::invalid_input("directx: scene has no renderable meshes"));
    }
    for (kind, count) in &scene.unknown_blocks {
        report.warnings.push(format!("directx: skipped {count} unsupported `{kind}` block(s)"));
    }
    for (kind, count) in &stats.unknown_blocks {
        report.warnings.push(format!("directx: skipped {count} unsupported `{kind}` block(s)"));
    }
    if stats.skipped_degenerate > 0 {
        report.warnings.push(format!("directx: skipped {} degenerate face(s)", stats.skipped_degenerate));
    }
    if stats.invalid_normals > 0 {
        report.warnings.push(format!("directx: {} corner normal(s) were zero or non-finite", stats.invalid_normals));
    }
    if stats.invalid_uvs > 0 {
        report.warnings.push(format!("directx: {} mesh texture coordinate table(s) did not match the vertex count", stats.invalid_uvs));
    }
    if stats.skipped_materials > 0 {
        report.warnings.push(format!("directx: {} face material assignment(s) were invalid and used the default material", stats.skipped_materials));
    }
    report.definitions = document.definitions().len();
    report.objects = document.objects().len();
    report.materials = document.materials().len();
    report.textures = document.textures().len();
    Ok((document, report))
}