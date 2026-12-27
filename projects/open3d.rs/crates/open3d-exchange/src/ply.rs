//! Native PLY mesh reader: ASCII and binary little/big-endian carriers.
//!
//! PLY stores arbitrary typed properties per element. This adapter keeps the
//! `vertex` positions, optional normals and optional RGB(A) colours, then reads
//! `face` index lists plus optional face colours. Vertex colours that differ
//! inside one face cannot be interpolated by the document material model, so
//! those faces are reported and fall back to a neutral material instead of
//! being silently averaged.

use std::collections::BTreeMap;

use geometry::Affine3;
use media_mesh::{CornerNormal, CornerUv, ImportReport, MaterialAlphaMode, Mesh, MeshDocument, VertexId};
use media_types::Error;

/// Imports one PLY mesh into an editable document.
pub(crate) fn import_ply_asset(bytes: &[u8], strict: bool) -> Result<(MeshDocument, ImportReport), Error> {
    let header = parse_header(bytes)?;
    let mut reader = Reader::new(&bytes[header.body_offset..], header.format)?;
    let mut vertices: Vec<VertexRecord> = Vec::new();
    let mut faces: Vec<FaceRecord> = Vec::new();
    let mut ignored_elements: Vec<String> = Vec::new();

    for element in &header.elements {
        if element.name == "vertex" && vertices.is_empty() && element.count > 0 {
            vertices.reserve(element.count.min(1_000_000));
            for row_index in 0..element.count {
                let row = reader.read_row(element).map_err(|message| {
                    Error::invalid_input(format!("ply: vertex {row_index}: {message}"))
                })?;
                vertices.push(decode_vertex(element, &row, strict).map_err(|message| {
                    Error::invalid_input(format!("ply: vertex {row_index}: {message}"))
                })?);
            }
        } else if element.name == "face" {
            let face_element = element;
            faces.reserve(face_element.count.min(1_000_000));
            for row_index in 0..face_element.count {
                let row = reader.read_row(face_element).map_err(|message| {
                    Error::invalid_input(format!("ply: face {row_index}: {message}"))
                })?;
                let face = decode_face(face_element, &row, strict).map_err(|message| {
                    Error::invalid_input(format!("ply: face {row_index}: {message}"))
                })?;
                if let Some(face) = face {
                    faces.push(face);
                }
            }
        } else {
            ignored_elements.push(element.name.clone());
            for _ in 0..element.count {
                reader.read_row(element).map_err(|message| {
                    Error::invalid_input(format!("ply: element `{}`: {message}", element.name))
                })?;
            }
        }
    }

    if vertices.is_empty() || faces.is_empty() {
        return Err(Error::invalid_input("ply: file has no renderable face element"));
    }

    let mut report = ImportReport::default();
    if !ignored_elements.is_empty() {
        report.warnings.push(format!("ply: elements {} have no document representation and were skipped", ignored_elements.join(", ")));
    }

    let any_face_color = faces.iter().any(|face| face.color.is_some());
    let any_vertex_color = vertices.iter().any(|vertex| vertex.color.is_some());
    let mut material_slots: BTreeMap<[u8; 4], u16> = BTreeMap::new();
    let mut fallback_slot: Option<u16> = None;
    let mut mixed_vertex_color_faces = 0usize;

    // Build the document after deciding whether material slots are needed.
    let mut document = MeshDocument::new();
    if any_face_color || any_vertex_color {
        fallback_slot = Some(document.add_material("ply_default", "#b8b8b8")?);
        document.set_material_base_factor(0, Some([0.72, 0.72, 0.72, 1.0]))?;
        document.set_material_pbr_factors(0, Some(0.0), Some(0.75), None)?;
        document.set_material_surface(0, MaterialAlphaMode::Opaque, 0.5, false)?;
    }

    let mut mesh = Mesh::new();
    let mut vertex_ids: Vec<Option<VertexId>> = vec![None; vertices.len()];
    let mut uv_samples: Vec<CornerUv> = Vec::new();
    let mut normal_samples: Vec<CornerNormal> = Vec::new();
    let mut skipped_faces = 0usize;
    let mut emitted_faces = 0usize;

    for face in &faces {
        if face.indices.len() < 3 {
            skipped_faces += 1;
            if strict {
                return Err(Error::invalid_input("ply: strict mode refuses a face with fewer than three corners"));
            }
            continue;
        }
        if let Some(index) = face.indices.iter().copied().find(|index| *index >= vertices.len()) {
            return Err(Error::invalid_input(format!(
                "ply: face references vertex {index} but the file declares only {} vertices",
                vertices.len()
            )));
        }
        let ids: Vec<VertexId> = face
            .indices
            .iter()
            .map(|index| {
                if let Some(id) = vertex_ids[*index] {
                    id
                } else {
                    let id = mesh.add_vertex(vertices[*index].position);
                    vertex_ids[*index] = Some(id);
                    id
                }
            })
            .collect();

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
                    return Err(Error::invalid_input("ply: strict mode refuses a degenerate face"));
                }
                continue;
            }
            let id = mesh.add_face(&triangle).map_err(|error| Error::invalid_input(format!("ply: {}", error.message)))?;
            if let Some(slot) = material {
                mesh.set_material(id, slot)?;
            }
            for (slot, &source_index) in [face.indices[0], face.indices[corner], face.indices[corner + 1]].iter().enumerate() {
                let vertex = &vertices[source_index];
                if let Some(normal) = vertex.normal {
                    normal_samples.push(CornerNormal { face: id, corner: slot as u32, normal });
                }
                if let Some(uv) = vertex.uv {
                    uv_samples.push(CornerUv { face: id, corner: slot as u32, uv });
                }
            }
            emitted_faces += 1;
        }
    }

    if emitted_faces == 0 {
        return Err(Error::invalid_input("ply: file has no usable non-degenerate faces"));
    }
    mesh.set_corner_normals(&normal_samples)?;
    mesh.set_corner_uvs(&uv_samples)?;

    let definition = document.add_definition("ply", mesh)?;
    document.add_object("ply", definition, Affine3::IDENTITY)?;

    report.definitions = document.definitions().len();
    report.objects = document.objects().len();
    report.materials = document.materials().len();
    report.vertices = document.definitions().iter().map(|entry| entry.mesh.vertices().count()).sum();
    report.faces = emitted_faces;
    report.uv_corners = uv_samples.len();
    report.textures = document.textures().len();
    if skipped_faces > 0 {
        report.warnings.push(format!("ply: skipped {skipped_faces} degenerate face(s)"));
    }
    if mixed_vertex_color_faces > 0 {
        report.warnings.push(format!(
            "ply: {mixed_vertex_color_faces} face(s) carry per-corner vertex colour variation that is not interpolated; a neutral material was used"
        ));
    }
    if vertices.iter().any(|vertex| vertex.color.is_some()) && !any_face_color {
        report.warnings.push("ply: vertex colours are mapped only where every corner of a face has the same colour".into());
    }
    if header.comment_count > 0 {
        report.warnings.push(format!("ply: {} header comment(s) are metadata only", header.comment_count));
    }
    Ok((document, report))
}

fn ensure_color_material(document: &mut MeshDocument, slots: &mut BTreeMap<[u8; 4], u16>, color: [u8; 4]) -> Result<u16, Error> {
    if let Some(slot) = slots.get(&color) {
        return Ok(*slot);
    }
    let name = format!("ply_rgb_{:02x}{:02x}{:02x}{:02x}", color[0], color[1], color[2], color[3]);
    let linear = crate::static_util::srgb_rgba_to_linear(
        [color[0] as f32 / 255.0, color[1] as f32 / 255.0, color[2] as f32 / 255.0],
        color[3] as f32 / 255.0,
    );
    let slot = document.add_material(&name, &crate::common::color_hex(linear))?;
    document.set_material_base_factor(slot, Some(linear))?;
    document.set_material_pbr_factors(slot, Some(0.0), Some(0.75), None)?;
    let alpha_mode = if color[3] < 255 { MaterialAlphaMode::Blend } else { MaterialAlphaMode::Opaque };
    document.set_material_surface(slot, alpha_mode, 0.5, false)?;
    slots.insert(color, slot);
    Ok(slot)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlyFormat {
    Ascii,
    BinaryLittle,
    BinaryBig,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScalarType {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    F32,
    F64,
}

impl ScalarType {
    fn parse(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "char" | "int8" => Some(Self::I8),
            "uchar" | "uint8" => Some(Self::U8),
            "short" | "int16" => Some(Self::I16),
            "ushort" | "uint16" => Some(Self::U16),
            "int" | "int32" => Some(Self::I32),
            "uint" | "uint32" => Some(Self::U32),
            "float" | "float32" => Some(Self::F32),
            "double" | "float64" => Some(Self::F64),
            _ => None,
        }
    }

    fn size(self) -> usize {
        match self {
            Self::I8 | Self::U8 => 1,
            Self::I16 | Self::U16 => 2,
            Self::I32 | Self::U32 | Self::F32 => 4,
            Self::F64 => 8,
        }
    }

    fn is_float(self) -> bool {
        matches!(self, Self::F32 | Self::F64)
    }

    fn max_color_value(self) -> f64 {
        match self {
            Self::U8 => 255.0,
            Self::U16 => 65_535.0,
            _ => 1.0,
        }
    }
}

#[derive(Clone, Debug)]
enum PropertyKind {
    Scalar(ScalarType),
    List { count: ScalarType, item: ScalarType },
}

#[derive(Clone, Debug)]
struct Property {
    name: String,
    kind: PropertyKind,
}

#[derive(Clone, Debug)]
struct Element {
    name: String,
    count: usize,
    properties: Vec<Property>,
}

struct Header {
    format: PlyFormat,
    elements: Vec<Element>,
    body_offset: usize,
    comment_count: usize,
}

fn parse_header(bytes: &[u8]) -> Result<Header, Error> {
    if !bytes.starts_with(b"ply") {
        return Err(Error::invalid_input("ply: missing `ply` magic"));
    }
    let mut offset = 0usize;
    let mut lines: Vec<String> = Vec::new();
    while offset < bytes.len() {
        let line_end = bytes[offset..].iter().position(|byte| *byte == b'\n').map(|index| offset + index);
        let Some(end) = line_end else {
            return Err(Error::invalid_input("ply: header is not terminated by `end_header`"));
        };
        let line = String::from_utf8_lossy(&bytes[offset..end]).trim_end_matches('\r').trim().to_string();
        offset = end + 1;
        lines.push(line);
        if lines.last().is_some_and(|line| line == "end_header") {
            break;
        }
    }
    if lines.last().map(String::as_str) != Some("end_header") {
        return Err(Error::invalid_input("ply: header is not terminated by `end_header`"));
    }
    let mut format: Option<PlyFormat> = None;
    let mut elements: Vec<Element> = Vec::new();
    let mut comment_count = 0usize;
    for line in &lines[1..] {
        let mut tokens = line.split_ascii_whitespace();
        let Some(keyword) = tokens.next() else { continue };
        match keyword {
            "format" => {
                let Some(kind) = tokens.next() else {
                    return Err(Error::invalid_input("ply: format line is incomplete"));
                };
                let Some(version) = tokens.next() else {
                    return Err(Error::invalid_input("ply: format line is missing its version"));
                };
                if version != "1.0" {
                    return Err(Error::invalid_input(format!("ply: unsupported version `{version}`; only 1.0 is read")));
                }
                format = Some(match kind {
                    "ascii" => PlyFormat::Ascii,
                    "binary_little_endian" => PlyFormat::BinaryLittle,
                    "binary_big_endian" => PlyFormat::BinaryBig,
                    other => return Err(Error::invalid_input(format!("ply: unsupported format `{other}`"))),
                });
            }
            "comment" | "obj_info" => comment_count += 1,
            "element" => {
                let Some(name) = tokens.next() else {
                    return Err(Error::invalid_input("ply: element line is missing its name"));
                };
                let Some(count) = tokens.next().and_then(|text| text.parse::<usize>().ok()) else {
                    return Err(Error::invalid_input(format!("ply: element `{name}` has an invalid count")));
                };
                elements.push(Element { name: name.to_string(), count, properties: Vec::new() });
            }
            "property" => {
                let Some(element) = elements.last_mut() else {
                    return Err(Error::invalid_input("ply: property appears before any element"));
                };
                let Some(kind) = tokens.next() else {
                    return Err(Error::invalid_input("ply: property line is incomplete"));
                };
                if kind == "list" {
                    let Some(count_name) = tokens.next() else {
                        return Err(Error::invalid_input("ply: list property is missing its count type"));
                    };
                    let Some(item_name) = tokens.next() else {
                        return Err(Error::invalid_input("ply: list property is missing its item type"));
                    };
                    let Some(name) = tokens.next() else {
                        return Err(Error::invalid_input("ply: list property is missing its name"));
                    };
                    let count = ScalarType::parse(count_name)
                        .ok_or_else(|| Error::invalid_input(format!("ply: unknown property type `{count_name}`")))?;
                    let item = ScalarType::parse(item_name)
                        .ok_or_else(|| Error::invalid_input(format!("ply: unknown property type `{item_name}`")))?;
                    element.properties.push(Property { name: name.to_string(), kind: PropertyKind::List { count, item } });
                } else {
                    let Some(name) = tokens.next() else {
                        return Err(Error::invalid_input("ply: scalar property is missing its name"));
                    };
                    let scalar = ScalarType::parse(kind)
                        .ok_or_else(|| Error::invalid_input(format!("ply: unknown property type `{kind}`")))?;
                    element.properties.push(Property { name: name.to_string(), kind: PropertyKind::Scalar(scalar) });
                }
            }
            "end_header" => {}
            other => {
                // Unknown header keywords are tolerated with a warning in the element list only if
                // they do not carry per-row payload; PLY's metadata keywords are comment/obj_info.
                return Err(Error::invalid_input(format!("ply: unsupported header keyword `{other}`")));
            }
        }
    }
    let format = format.ok_or_else(|| Error::invalid_input("ply: header declares no format"))?;
    for element in &elements {
        let byte_size: usize = element
            .properties
            .iter()
            .map(|property| match property.kind {
                PropertyKind::Scalar(scalar) => scalar.size(),
                PropertyKind::List { count, .. } => count.size(),
            })
            .sum();
        if byte_size == 0 && element.count > 0 {
            return Err(Error::invalid_input(format!("ply: element `{}` declares no properties", element.name)));
        }
    }
    Ok(Header { format, elements, body_offset: offset, comment_count })
}

#[derive(Clone, Copy, Debug)]
struct VertexRecord {
    position: [f32; 3],
    normal: Option<[f32; 3]>,
    color: Option<[u8; 4]>,
    uv: Option<[f32; 2]>,
}

#[derive(Clone, Debug)]
struct FaceRecord {
    indices: Vec<usize>,
    color: Option<[u8; 4]>,
}


fn decode_vertex(element: &Element, row: &[Vec<f64>], strict: bool) -> Result<VertexRecord, String> {
    let mut position = [0.0f32; 3];
    let mut axes = 0usize;
    let mut normal = [0.0f32; 3];
    let mut normal_axes = 0usize;
    let mut color = [255u8; 4];
    let mut color_channels = 0usize;
    let mut uv = [0.0f32; 2];
    let mut uv_axes = 0usize;

    for (property, values) in element.properties.iter().zip(row) {
        let PropertyKind::Scalar(kind) = &property.kind else {
            return Err(format!("vertex property `{}` unexpectedly carries a list", property.name));
        };
        let Some(&scalar) = values.first() else {
            continue;
        };
        if !scalar.is_finite() && (property.name.eq_ignore_ascii_case("x") || property.name.eq_ignore_ascii_case("y") || property.name.eq_ignore_ascii_case("z")) {
            return Err("vertex position is not finite".into());
        }
        let name = property.name.to_ascii_lowercase();
        match name.as_str() {
            "x" => { position[0] = scalar as f32; axes += 1; }
            "y" => { position[1] = scalar as f32; axes += 1; }
            "z" => { position[2] = scalar as f32; axes += 1; }
            "nx" => { normal[0] = scalar as f32; normal_axes += 1; }
            "ny" => { normal[1] = scalar as f32; normal_axes += 1; }
            "nz" => { normal[2] = scalar as f32; normal_axes += 1; }
            "red" | "r" | "diffuse_red" => { color[0] = color_channel(scalar, *kind, strict)?; color_channels += 1; }
            "green" | "g" | "diffuse_green" => { color[1] = color_channel(scalar, *kind, strict)?; color_channels += 1; }
            "blue" | "b" | "diffuse_blue" => { color[2] = color_channel(scalar, *kind, strict)?; color_channels += 1; }
            "alpha" | "a" | "diffuse_alpha" => { color[3] = color_channel(scalar, *kind, strict)?; }
            "s" | "u" | "texture_u" => { uv[0] = scalar as f32; uv_axes += 1; }
            "t" | "v" | "texture_v" => { uv[1] = scalar as f32; uv_axes += 1; }
            _ => {}
        }
    }
    if axes != 3 {
        return Err(format!("vertex is missing one of x, y, z (found {axes} axes)"));
    }
    let normal = if normal_axes == 3 && normal.iter().all(|component| component.is_finite()) {
        let length = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
        if length > 1e-8 { Some([normal[0] / length, normal[1] / length, normal[2] / length]) } else { None }
    } else {
        None
    };
    let color = if color_channels >= 3 { Some(color) } else { None };
    let uv = if uv_axes == 2 && uv.iter().all(|component| component.is_finite()) { Some(uv) } else { None };
    Ok(VertexRecord { position, normal, color, uv })
}

fn color_channel(value: f64, kind: ScalarType, strict: bool) -> Result<u8, String> {
    if !value.is_finite() {
        return Err("colour channel is not finite".into());
    }
    let normalized = if kind.is_float() {
        if value > 1.0 && value <= 255.0 {
            if strict {
                return Err(format!("float colour channel {value} exceeds 1.0"));
            }
            value / 255.0
        } else {
            value
        }
    } else {
        value / kind.max_color_value()
    };
    Ok((normalized.clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn decode_face(element: &Element, row: &[Vec<f64>], strict: bool) -> Result<Option<FaceRecord>, String> {
    let mut indices: Option<Vec<usize>> = None;
    let mut color = [255u8; 4];
    let mut color_channels = 0usize;
    for (property, values) in element.properties.iter().zip(row) {
        let name = property.name.to_ascii_lowercase();
        match &property.kind {
            PropertyKind::List { .. } => {
                if name == "vertex_indices" || name == "vertex_index" {
                    let mut parsed = Vec::with_capacity(values.len());
                    for value in values {
                        if *value < 0.0 || *value != value.trunc() || *value > usize::MAX as f64 {
                            return Err(format!("face index {value} is not a valid non-negative integer"));
                        }
                        parsed.push(*value as usize);
                    }
                    indices = Some(parsed);
                }
            }
            PropertyKind::Scalar(kind) => {
                let scalar = values.first().copied().unwrap_or(0.0);
                match name.as_str() {
                    "red" | "r" | "diffuse_red" => { color[0] = color_channel(scalar, *kind, strict)?; color_channels += 1; }
                    "green" | "g" | "diffuse_green" => { color[1] = color_channel(scalar, *kind, strict)?; color_channels += 1; }
                    "blue" | "b" | "diffuse_blue" => { color[2] = color_channel(scalar, *kind, strict)?; color_channels += 1; }
                    "alpha" | "a" | "diffuse_alpha" => { color[3] = color_channel(scalar, *kind, strict)?; }
                    _ => {}
                }
            }
        }
    }
    let Some(indices) = indices else {
        return Err("face element has no vertex_indices list".into());
    };
    if indices.len() < 3 {
        return Ok(None);
    }
    Ok(Some(FaceRecord { indices, color: if color_channels >= 3 { Some(color) } else { None } }))
}

struct Reader<'a> {
    format: PlyFormat,
    ascii: Option<std::str::SplitAsciiWhitespace<'a>>,
    binary: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn new(body: &'a [u8], format: PlyFormat) -> Result<Self, Error> {
        match format {
            PlyFormat::Ascii => {
                let text = std::str::from_utf8(body).map_err(|_| Error::invalid_input("ply: ASCII payload is not valid UTF-8"))?;
                Ok(Self { format, ascii: Some(text.split_ascii_whitespace()), binary: body, offset: 0 })
            }
            PlyFormat::BinaryLittle | PlyFormat::BinaryBig => Ok(Self { format, ascii: None, binary: body, offset: 0 }),
        }
    }

    fn read_row(&mut self, element: &Element) -> Result<Vec<Vec<f64>>, String> {
        let mut values = Vec::with_capacity(element.properties.len());
        for property in &element.properties {
            match &property.kind {
                PropertyKind::Scalar(kind) => {
                    let scalar = self.read_scalar(*kind)?;
                    values.push(vec![scalar]);
                }
                PropertyKind::List { count, item } => {
                    let count = self.read_scalar(*count)?;
                    if !count.is_finite() || count < 0.0 || count != count.trunc() || count > 10_000_000.0 {
                        return Err(format!("list property `{}` has invalid count {count}", property.name));
                    }
                    let count = count as usize;
                    let mut items = Vec::with_capacity(count.min(65_536));
                    for _ in 0..count {
                        items.push(self.read_scalar(*item)?);
                    }
                    values.push(items);
                }
            }
        }
        Ok(values)
    }

    fn read_scalar(&mut self, kind: ScalarType) -> Result<f64, String> {
        match self.format {
            PlyFormat::Ascii => {
                let tokens = self.ascii.as_mut().ok_or_else(|| "ASCII token stream is unavailable".to_string())?;
                let token = tokens.next().ok_or_else(|| "ASCII payload ended before all declared rows".to_string())?;
                let value = token.parse::<f64>().map_err(|_| format!("invalid numeric token `{token}`"))?;
                Ok(value)
            }
            PlyFormat::BinaryLittle | PlyFormat::BinaryBig => {
                let size = kind.size();
                let end = self.offset.checked_add(size).ok_or_else(|| "binary payload offset overflow".to_string())?;
                if end > self.binary.len() {
                    return Err("binary payload ended before all declared rows".into());
                }
                let slice = &self.binary[self.offset..end];
                self.offset = end;
                let little = self.format == PlyFormat::BinaryLittle;
                let value = match kind {
                    ScalarType::I8 => slice[0] as i8 as f64,
                    ScalarType::U8 => slice[0] as f64,
                    ScalarType::I16 => {
                        let bytes = [slice[0], slice[1]];
                        (if little { i16::from_le_bytes(bytes) } else { i16::from_be_bytes(bytes) }) as f64
                    }
                    ScalarType::U16 => {
                        let bytes = [slice[0], slice[1]];
                        (if little { u16::from_le_bytes(bytes) } else { u16::from_be_bytes(bytes) }) as f64
                    }
                    ScalarType::I32 => {
                        let bytes = [slice[0], slice[1], slice[2], slice[3]];
                        (if little { i32::from_le_bytes(bytes) } else { i32::from_be_bytes(bytes) }) as f64
                    }
                    ScalarType::U32 => {
                        let bytes = [slice[0], slice[1], slice[2], slice[3]];
                        (if little { u32::from_le_bytes(bytes) } else { u32::from_be_bytes(bytes) }) as f64
                    }
                    ScalarType::F32 => {
                        let bytes = [slice[0], slice[1], slice[2], slice[3]];
                        (if little { f32::from_le_bytes(bytes) } else { f32::from_be_bytes(bytes) }) as f64
                    }
                    ScalarType::F64 => {
                        let mut bytes = [0u8; 8];
                        bytes.copy_from_slice(slice);
                        if little { f64::from_le_bytes(bytes) } else { f64::from_be_bytes(bytes) }
                    }
                };
                Ok(value)
            }
        }
    }
}