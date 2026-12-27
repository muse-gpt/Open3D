//! Native VTK legacy ASCII PolyData (`.vtk`) importer.
//!
//! Reads `DATASET POLYDATA` files with `POINTS`, `POLYGONS`,
//! `TRIANGLE_STRIPS`, point/cell `COLOR_SCALARS` and `TCOORDS`
//! (`TEXTURE_COORDINATES`) attribute arrays. Polygon and strip cells become a
//! single static object; cell colours (or the average of point colours) select
//! flat materials. Other datasets, binary legacy files and non-PolyData cell
//! attributes are not mapped.

use std::collections::BTreeMap;

use geometry::Affine3;
use media_mesh::{CornerUv, ImportReport, Mesh, MeshDocument, VertexId};
use media_types::Error;

use crate::static_util::{StaticMaterialSpec, add_static_material, srgb_rgba_to_linear};

struct Lexer<'a> {
    text: &'a str,
    pos: usize,
}

impl<'a> Lexer<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, pos: 0 }
    }

    fn next_token(&mut self) -> Option<&'a str> {
        let bytes = self.text.as_bytes();
        loop {
            while self.pos < bytes.len() && bytes[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            }
            if self.pos < bytes.len() && bytes[self.pos] == b'#' {
                while self.pos < bytes.len() && bytes[self.pos] != b'\n' {
                    self.pos += 1;
                }
                continue;
            }
            break;
        }
        if self.pos >= bytes.len() {
            return None;
        }
        let start = self.pos;
        while self.pos < bytes.len() && !bytes[self.pos].is_ascii_whitespace() && bytes[self.pos] != b'#' {
            self.pos += 1;
        }
        self.text.get(start..self.pos)
    }

    fn peek(&self) -> Option<&'a str> {
        let mut copy = Self { text: self.text, pos: self.pos };
        copy.next_token()
    }

    fn required(&mut self, context: &str) -> Result<&'a str, Error> {
        self.next_token()
            .ok_or_else(|| Error::invalid_input(format!("vtk: unexpected end of file while reading {context}")))
    }

    fn keyword(&mut self, context: &str) -> Result<String, Error> {
        Ok(self.required(context)?.to_ascii_uppercase())
    }

    fn usize_value(&mut self, context: &str) -> Result<usize, Error> {
        let token = self.required(context)?;
        token
            .parse::<usize>()
            .map_err(|_| Error::invalid_input(format!("vtk: `{token}` is not a valid {context}")))
    }

    fn i64_value(&mut self, context: &str) -> Result<i64, Error> {
        let token = self.required(context)?;
        token
            .parse::<i64>()
            .map_err(|_| Error::invalid_input(format!("vtk: `{token}` is not a valid {context}")))
    }

    fn f32_value(&mut self, context: &str) -> Result<f32, Error> {
        let token = self.required(context)?;
        let value = token
            .parse::<f32>()
            .map_err(|_| Error::invalid_input(format!("vtk: `{token}` is not a valid {context}")))?;
        if !value.is_finite() {
            return Err(Error::invalid_input(format!("vtk: {context} contains a non-finite number")));
        }
        Ok(value)
    }
}

enum CellKind {
    Other,
    Polygon(Vec<u32>),
    Strip(Vec<u32>),
}

struct Cell {
    kind: CellKind,
    color: Option<[f32; 4]>,
}

struct AttributeState {
    point_colors: Option<Vec<[f32; 4]>>,
    cell_colors: Option<Vec<[f32; 4]>>,
    tcoords: Option<Vec<[f32; 2]>>,
}

fn parse_color_values(lex: &mut Lexer<'_>, count: usize, components: usize, context: &str) -> Result<Vec<[f32; 4]>, Error> {
    let mut colors = Vec::with_capacity(count);
    for _ in 0..count {
        let mut values = [0.0f32; 4];
        for index in 0..components {
            values[index] = lex.f32_value(context)?.clamp(0.0, 1.0);
        }
        let color = match components {
            1 => [values[0], values[0], values[0], 1.0],
            3 => [values[0], values[1], values[2], 1.0],
            4 => [values[0], values[1], values[2], values[3]],
            _ => {
                return Err(Error::invalid_input(format!(
                    "vtk: COLOR_SCALARS supports 1, 3 or 4 components, got {components}"
                )));
            }
        };
        colors.push(color);
    }
    Ok(colors)
}

fn skip_numbers(lex: &mut Lexer<'_>, count: usize, context: &str) -> Result<(), Error> {
    for _ in 0..count {
        let token = lex.required(context)?;
        if token.parse::<f64>().is_err() {
            return Err(Error::invalid_input(format!("vtk: `{token}` is not a numeric value in {context}")));
        }
    }
    Ok(())
}

fn skip_field_data(lex: &mut Lexer<'_>) -> Result<(), Error> {
    let _name = lex.required("FIELD name")?;
    let arrays = lex.usize_value("FIELD array count")?;
    for _ in 0..arrays {
        let _array_name = lex.required("FIELD array name")?;
        let components = lex.usize_value("FIELD component count")?;
        let tuples = lex.usize_value("FIELD tuple count")?;
        let data_type = lex.keyword("FIELD data type")?;
        if data_type.starts_with("STRING") {
            for _ in 0..tuples {
                let _ = lex.required("FIELD string tuple")?;
            }
        } else {
            skip_numbers(lex, components.saturating_mul(tuples), "FIELD values")?;
        }
    }
    Ok(())
}

fn parse_attribute_block(
    lex: &mut Lexer<'_>,
    count: usize,
    is_point: bool,
    state: &mut AttributeState,
) -> Result<(), Error> {
    loop {
        let Some(peek) = lex.peek() else { return Ok(()) };
        let keyword = peek.to_ascii_uppercase();
        match keyword.as_str() {
            "POINTS" | "VERTICES" | "LINES" | "POLYGONS" | "TRIANGLE_STRIPS" | "POINT_DATA" | "CELL_DATA"
            | "DATASET" | "FIELD_DATA" => return Ok(()),
            "COLOR_SCALARS" => {
                let _ = lex.next_token();
                let _name = lex.required("COLOR_SCALARS name")?;
                let components = lex.usize_value("COLOR_SCALARS component count")?;
                let colors = parse_color_values(lex, count, components, "COLOR_SCALARS value")?;
                if is_point {
                    state.point_colors = Some(colors);
                } else {
                    state.cell_colors = Some(colors);
                }
            }
            "SCALARS" => {
                let _ = lex.next_token();
                let _name = lex.required("SCALARS name")?;
                let _data_type = lex.required("SCALARS data type")?;
                let components = match lex.peek().and_then(|token| token.parse::<usize>().ok()) {
                    Some(value) if (1..=4).contains(&value) => {
                        let _ = lex.next_token();
                        value
                    }
                    _ => 1,
                };
                if lex.peek().is_some_and(|token| token.eq_ignore_ascii_case("LOOKUP_TABLE")) {
                    let _ = lex.next_token();
                    let _table = lex.required("SCALARS lookup table name")?;
                }
                skip_numbers(lex, count.saturating_mul(components), "SCALARS values")?;
            }
            "LOOKUP_TABLE" => {
                let _ = lex.next_token();
                let _name = lex.required("LOOKUP_TABLE name")?;
                let size = lex.usize_value("LOOKUP_TABLE size")?;
                skip_numbers(lex, size.saturating_mul(4), "LOOKUP_TABLE entries")?;
            }
            "NORMALS" | "VECTORS" => {
                let _ = lex.next_token();
                let _name = lex.required("vector attribute name")?;
                skip_numbers(lex, count.saturating_mul(3), "vector attribute values")?;
            }
            "TENSORS" => {
                let _ = lex.next_token();
                let _name = lex.required("TENSORS name")?;
                skip_numbers(lex, count.saturating_mul(9), "TENSORS values")?;
            }
            "TCOORDS" => {
                let _ = lex.next_token();
                let _name = lex.required("TCOORDS name")?;
                let dimension = match lex.peek().and_then(|token| token.parse::<usize>().ok()) {
                    Some(value) if (1..=3).contains(&value) => {
                        let _ = lex.next_token();
                        value
                    }
                    _ => 2,
                };
                let mut coords = Vec::with_capacity(count);
                for _ in 0..count {
                    let u = lex.f32_value("TCOORDS U")?;
                    let v = if dimension >= 2 { lex.f32_value("TCOORDS V")? } else { 0.0 };
                    for _ in 2..dimension {
                        let _ = lex.f32_value("TCOORDS extra component")?;
                    }
                    coords.push([u, v]);
                }
                if is_point {
                    state.tcoords = Some(coords);
                }
            }
            "TEXTURE_COORDINATES" => {
                let _ = lex.next_token();
                let _name = lex.required("TEXTURE_COORDINATES name")?;
                let dimension = lex.usize_value("TEXTURE_COORDINATES dimension")?;
                if !(1..=3).contains(&dimension) {
                    return Err(Error::invalid_input(format!(
                        "vtk: TEXTURE_COORDINATES dimension {dimension} is not supported"
                    )));
                }
                let _data_type = lex.required("TEXTURE_COORDINATES data type")?;
                let mut coords = Vec::with_capacity(count);
                for _ in 0..count {
                    let u = lex.f32_value("TEXTURE_COORDINATES U")?;
                    let v = if dimension >= 2 { lex.f32_value("TEXTURE_COORDINATES V")? } else { 0.0 };
                    for _ in 2..dimension {
                        let _ = lex.f32_value("TEXTURE_COORDINATES extra component")?;
                    }
                    coords.push([u, v]);
                }
                if is_point {
                    state.tcoords = Some(coords);
                }
            }
            "FIELD" => {
                let _ = lex.next_token();
                skip_field_data(lex)?;
            }
            _ => {
                return Err(Error::invalid_input(format!(
                    "vtk: unsupported attribute or token `{peek}`"
                )));
            }
        }
    }
}

fn parse_other_cells(lex: &mut Lexer<'_>, n_cells: usize, list_size: usize) -> Result<Vec<Cell>, Error> {
    let mut consumed = 0usize;
    for cell_index in 0..n_cells {
        let count = lex.usize_value(&format!("cell {cell_index} point count"))?;
        if count > list_size - consumed.min(list_size) {
            return Err(Error::invalid_input(format!(
                "vtk: cell {cell_index} connectivity exceeds the declared cell list size {list_size}"
            )));
        }
        for _ in 0..count {
            let raw = lex.i64_value(&format!("cell {cell_index} point index"))?;
            if raw < 0 {
                return Err(Error::invalid_input(format!(
                    "vtk: cell {cell_index} has a negative point index {raw}"
                )));
            }
        }
        consumed += count + 1;
    }
    if consumed != list_size {
        return Err(Error::invalid_input(format!(
            "vtk: cell list consumed {consumed} integers but the header declared {list_size}"
        )));
    }
    Ok((0..n_cells).map(|_| Cell { kind: CellKind::Other, color: None }).collect())
}

fn parse_cell_list(lex: &mut Lexer<'_>, n_cells: usize, list_size: usize, strip: bool) -> Result<Vec<Cell>, Error> {
    let mut cells = Vec::with_capacity(n_cells);
    let mut consumed = 0usize;
    for cell_index in 0..n_cells {
        let count = lex.usize_value(&format!("cell {cell_index} point count"))?;
        if count > list_size - consumed.min(list_size) {
            return Err(Error::invalid_input(format!(
                "vtk: cell {cell_index} connectivity exceeds the declared cell list size {list_size}"
            )));
        }
        let mut indices = Vec::with_capacity(count);
        for _ in 0..count {
            let raw = lex.i64_value(&format!("cell {cell_index} point index"))?;
            if raw < 0 {
                return Err(Error::invalid_input(format!(
                    "vtk: cell {cell_index} has a negative point index {raw}"
                )));
            }
            indices.push(raw as u32);
        }
        consumed += count + 1;
        if consumed > list_size {
            return Err(Error::invalid_input(format!(
                "vtk: cell connectivity exceeds the declared cell list size {list_size}"
            )));
        }
        let kind = if strip {
            CellKind::Strip(indices)
        } else {
            CellKind::Polygon(indices)
        };
        cells.push(Cell { kind, color: None });
    }
    if consumed != list_size {
        return Err(Error::invalid_input(format!(
            "vtk: cell list consumed {consumed} integers but the header declared {list_size}"
        )));
    }
    Ok(cells)
}

fn color_key(color: [f32; 4]) -> [u8; 4] {
    [
        (color[0].clamp(0.0, 1.0) * 255.0).round() as u8,
        (color[1].clamp(0.0, 1.0) * 255.0).round() as u8,
        (color[2].clamp(0.0, 1.0) * 255.0).round() as u8,
        (color[3].clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
}

fn material_slot(
    document: &mut MeshDocument,
    report: &mut ImportReport,
    cache: &mut BTreeMap<[u8; 4], u16>,
    color: [f32; 4],
) -> Result<u16, Error> {
    let key = color_key(color);
    if let Some(slot) = cache.get(&key) {
        return Ok(*slot);
    }
    let name = format!("vtk_color_{}", cache.len() + 1);
    let slot = add_static_material(
        document,
        report,
        &BTreeMap::new(),
        &StaticMaterialSpec {
            name: &name,
            base_linear: srgb_rgba_to_linear([color[0], color[1], color[2]], color[3]),
            roughness: 0.72,
            double_sided: true,
            texture_uri: None,
        },
    )?;
    cache.insert(key, slot);
    Ok(slot)
}

/// Imports one legacy ASCII VTK PolyData file into a fresh project.
pub(crate) fn import_vtk_asset(
    bytes: &[u8],
    strict: bool,
) -> Result<(MeshDocument, ImportReport), Error> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| Error::invalid_input("vtk: file is not valid UTF-8 text"))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut sections = text.splitn(4, '\n');
    let header = sections.next().unwrap_or("").trim_end_matches('\r');
    if !header.starts_with("# vtk DataFile Version") {
        return Err(Error::invalid_input(
            "vtk: expected a `# vtk DataFile Version` header line",
        ));
    }
    let _title = sections
        .next()
        .ok_or_else(|| Error::invalid_input("vtk: missing dataset title line"))?;
    let encoding = sections
        .next()
        .ok_or_else(|| Error::invalid_input("vtk: missing ASCII/BINARY encoding line"))?
        .trim();
    if encoding.eq_ignore_ascii_case("BINARY") {
        return Err(Error::invalid_input(
            "vtk: binary legacy VTK files are not supported, export ASCII instead",
        ));
    }
    if !encoding.eq_ignore_ascii_case("ASCII") {
        return Err(Error::invalid_input(format!(
            "vtk: expected ASCII encoding, got `{encoding}`"
        )));
    }
    let body = sections.next().unwrap_or("");
    let mut lex = Lexer::new(body);
    let mut points: Vec<[f32; 3]> = Vec::new();
    let mut cells: Vec<Cell> = Vec::new();
    let mut state = AttributeState { point_colors: None, cell_colors: None, tcoords: None };
    let mut saw_polydata = false;
    let mut saw_topology = false;

    while let Some(token) = lex.next_token() {
        let keyword = token.to_ascii_uppercase();
        match keyword.as_str() {
            "DATASET" => {
                let kind = lex.keyword("DATASET kind")?;
                if kind != "POLYDATA" {
                    return Err(Error::invalid_input(format!(
                        "vtk: dataset `{kind}` is not supported, only POLYDATA is mapped"
                    )));
                }
                saw_polydata = true;
            }
            "POINTS" => {
                if !points.is_empty() || saw_topology {
                    return Err(Error::invalid_input("vtk: POINTS must appear once before topology"));
                }
                let count = lex.usize_value("POINTS count")?;
                if lex.peek().is_some_and(|token| matches!(token.to_ascii_lowercase().as_str(), "float" | "double")) {
                    let _ = lex.next_token();
                }
                points.reserve(count);
                for _ in 0..count {
                    points.push([
                        lex.f32_value("POINTS x")?,
                        lex.f32_value("POINTS y")?,
                        lex.f32_value("POINTS z")?,
                    ]);
                }
            }
            "VERTICES" | "LINES" => {
                let count = lex.usize_value("cell count")?;
                let size = lex.usize_value("cell list size")?;
                let skipped = parse_other_cells(&mut lex, count, size)?;
                cells.extend(skipped);
                saw_topology = true;
            }
            "POLYGONS" | "TRIANGLE_STRIPS" => {
                let count = lex.usize_value("cell count")?;
                let size = lex.usize_value("cell list size")?;
                let parsed = parse_cell_list(&mut lex, count, size, keyword == "TRIANGLE_STRIPS")?;
                cells.extend(parsed);
                saw_topology = true;
            }
            "POINT_DATA" => {
                let count = lex.usize_value("POINT_DATA count")?;
                if count != points.len() {
                    return Err(Error::invalid_input(format!(
                        "vtk: POINT_DATA count {count} does not match {} POINTS",
                        points.len()
                    )));
                }
                parse_attribute_block(&mut lex, count, true, &mut state)?;
            }
            "CELL_DATA" => {
                let count = lex.usize_value("CELL_DATA count")?;
                if count != cells.len() {
                    return Err(Error::invalid_input(format!(
                        "vtk: CELL_DATA count {count} does not match {} declared cells",
                        cells.len()
                    )));
                }
                parse_attribute_block(&mut lex, count, false, &mut state)?;
            }
            "FIELD" => skip_field_data(&mut lex)?,
            _ => {
                return Err(Error::invalid_input(format!(
                    "vtk: unsupported or unexpected token `{token}`"
                )));
            }
        }
    }
    if !saw_polydata {
        return Err(Error::invalid_input("vtk: file has no DATASET POLYDATA section"));
    }
    if points.is_empty() {
        return Err(Error::invalid_input("vtk: file has no POINTS"));
    }
    if let Some(colors) = &state.point_colors {
        if colors.len() != points.len() {
            return Err(Error::invalid_input("vtk: point COLOR_SCALARS length does not match POINTS"));
        }
    }
    if let Some(coords) = &state.tcoords {
        if coords.len() != points.len() {
            return Err(Error::invalid_input("vtk: TCOORDS length does not match POINTS"));
        }
    }
    if let Some(colors) = &state.cell_colors {
        if colors.len() != cells.len() {
            return Err(Error::invalid_input("vtk: cell COLOR_SCALARS length does not match cells"));
        }
        for (cell, color) in cells.iter_mut().zip(colors.iter()) {
            cell.color = Some(*color);
        }
    }

    let mut document = MeshDocument::new();
    let mut report = ImportReport::default();
    let mut material_cache = BTreeMap::new();
    let mut mesh = Mesh::new();
    let mut vertex_map: BTreeMap<u32, VertexId> = BTreeMap::new();
    let mut uvs: Vec<CornerUv> = Vec::new();
    let mut warnings_gradient = false;
    let mut emitted_faces = 0usize;

    for (cell_index, cell) in cells.iter().enumerate() {
        let (indices, strip) = match &cell.kind {
            CellKind::Other => continue,
            CellKind::Polygon(indices) => (indices, false),
            CellKind::Strip(indices) => (indices, true),
        };
        for &index in indices {
            if index as usize >= points.len() {
                return Err(Error::invalid_input(format!(
                    "vtk: cell {cell_index} references point {index}, but only {} points exist",
                    points.len()
                )));
            }
        }
        let mut triangles: Vec<[usize; 3]> = Vec::new();
        if indices.len() >= 3 {
            if strip {
                for corner in 0..indices.len() - 2 {
                    if corner % 2 == 0 {
                        triangles.push([indices[corner] as usize, indices[corner + 1] as usize, indices[corner + 2] as usize]);
                    } else {
                        triangles.push([indices[corner + 1] as usize, indices[corner] as usize, indices[corner + 2] as usize]);
                    }
                }
            } else {
                for corner in 1..indices.len() - 1 {
                    triangles.push([indices[0] as usize, indices[corner] as usize, indices[corner + 1] as usize]);
                }
            }
        } else {
            if strict {
                return Err(Error::invalid_input(format!(
                    "vtk: cell {cell_index} has fewer than three points"
                )));
            }
            report.warnings.push(format!("vtk: cell {cell_index} has fewer than three points and was skipped"));
            continue;
        }

        for triangle in triangles {
            let mut ids = [VertexId(0); 3];
            let mut triangle_color = cell.color;
            let mut corner_colors = [None; 3];
            for (corner, &point_index) in triangle.iter().enumerate() {
                if point_index == triangle[(corner + 1) % 3] {
                    if strict {
                        return Err(Error::invalid_input(format!(
                            "vtk: cell {cell_index} has a degenerate triangle"
                        )));
                    }
                    ids = [VertexId(0); 3];
                    break;
                }
                ids[corner] = if let Some(existing) = vertex_map.get(&(point_index as u32)) {
                    *existing
                } else {
                    let id = mesh.add_vertex(points[point_index]);
                    vertex_map.insert(point_index as u32, id);
                    id
                };
                if let Some(colors) = &state.point_colors {
                    corner_colors[corner] = Some(colors[point_index]);
                }
            }
            if ids[0] == ids[1] || ids[1] == ids[2] || ids[0] == ids[2] {
                if ids[0] != VertexId(0) || ids[1] != VertexId(0) || ids[2] != VertexId(0) {
                    if strict {
                        return Err(Error::invalid_input(format!(
                            "vtk: cell {cell_index} has a degenerate triangle"
                        )));
                    }
                    report.warnings.push(format!("vtk: cell {cell_index} skipped a degenerate triangle"));
                }
                continue;
            }
            if triangle_color.is_none() {
                if let (Some(a), Some(b), Some(c)) = (corner_colors[0], corner_colors[1], corner_colors[2]) {
                    if color_key(a) != color_key(b) || color_key(b) != color_key(c) {
                        if !warnings_gradient {
                            warnings_gradient = true;
                            report.warnings.push(
                                "vtk: point COLOR_SCALARS gradients are flattened to a per-triangle average colour"
                                    .into(),
                            );
                        }
                    }
                    triangle_color = Some([
                        (a[0] + b[0] + c[0]) / 3.0,
                        (a[1] + b[1] + c[1]) / 3.0,
                        (a[2] + b[2] + c[2]) / 3.0,
                        (a[3] + b[3] + c[3]) / 3.0,
                    ]);
                }
            }
            let slot = match triangle_color {
                Some(color) => material_slot(&mut document, &mut report, &mut material_cache, color)?,
                None => 0,
            };
            let face = mesh
                .add_face(&ids)
                .map_err(|error| Error::invalid_input(format!("vtk: cell {cell_index}: {}", error.message)))?;
            mesh.set_material(face, slot)?;
            if let Some(coords) = &state.tcoords {
                for (corner, &point_index) in triangle.iter().enumerate() {
                    uvs.push(CornerUv { face, corner: corner as u32, uv: coords[point_index] });
                }
            }
            emitted_faces += 1;
        }
    }
    if emitted_faces == 0 {
        return Err(Error::invalid_input("vtk: POLYDATA contains no renderable polygons"));
    }
    if !uvs.is_empty() {
        mesh.set_corner_uvs(&uvs)?;
    }
    let vertex_count = mesh.vertices().count();
    let definition = document.add_definition("vtk_mesh", mesh)?;
    document.add_object("vtk_mesh", definition, Affine3::IDENTITY)?;
    report.definitions = document.definitions().len();
    report.objects = document.objects().len();
    report.materials = document.materials().len();
    report.vertices = vertex_count;
    report.faces = emitted_faces;
    report.uv_corners = uvs.len();
    report.textures = document.textures().len();
    Ok((document, report))
}