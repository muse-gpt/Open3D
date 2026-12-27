//! Native Medit (`.mesh`) ASCII mesh importer.
//!
//! Reads `MeshVersionFormatted` files with `Dimension`, `Vertices`,
//! `Triangles`, `Quadrilaterals` and the common non-renderable Medit sections
//! (`Edges`, `Corners`, `Tetrahedra`, `Hexahedra`, normals and required/ridge
//! tables). Triangles and quadrilaterals become one static object; reference
//! labels are retained as source facts only and all faces use the default
//! material because Medit geometry carries no colour or texture.

use std::collections::BTreeMap;

use geometry::Affine3;
use media_mesh::{ImportReport, Mesh, MeshDocument, VertexId};
use media_types::Error;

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
        while self.pos < bytes.len() && !bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
        self.text.get(start..self.pos)
    }

    fn required(&mut self, context: &str) -> Result<&'a str, Error> {
        self.next_token()
            .ok_or_else(|| Error::invalid_input(format!("medit: unexpected end of file while reading {context}")))
    }

    fn usize_value(&mut self, context: &str) -> Result<usize, Error> {
        let token = self.required(context)?;
        token
            .parse::<usize>()
            .map_err(|_| Error::invalid_input(format!("medit: `{token}` is not a valid {context}")))
    }

    fn i64_value(&mut self, context: &str) -> Result<i64, Error> {
        let token = self.required(context)?;
        token
            .parse::<i64>()
            .map_err(|_| Error::invalid_input(format!("medit: `{token}` is not a valid {context}")))
    }

    fn f32_value(&mut self, context: &str) -> Result<f32, Error> {
        let token = self.required(context)?;
        let value = token
            .parse::<f32>()
            .map_err(|_| Error::invalid_input(format!("medit: `{token}` is not a valid {context}")))?;
        if !value.is_finite() {
            return Err(Error::invalid_input(format!("medit: {context} contains a non-finite number")));
        }
        Ok(value)
    }
}

fn skip_rows(lex: &mut Lexer<'_>, count: usize, width: usize, context: &str) -> Result<(), Error> {
    for _ in 0..count.saturating_mul(width) {
        let _ = lex.required(context)?;
    }
    Ok(())
}

struct RawFace {
    vertices: Vec<u32>,
    kind: &'static str,
}

/// Imports one Medit ASCII `.mesh` file into a fresh project.
pub(crate) fn import_medit_asset(bytes: &[u8], strict: bool) -> Result<(MeshDocument, ImportReport), Error> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| Error::invalid_input("medit: file is not valid UTF-8 text"))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lex = Lexer::new(text);
    let keyword = lex.required("MeshVersionFormatted")?;
    if !keyword.eq_ignore_ascii_case("MeshVersionFormatted") {
        return Err(Error::invalid_input(
            "medit: expected `MeshVersionFormatted` header (legacy numeric headers are not mapped)",
        ));
    }
    let _version = lex.i64_value("mesh version")?;
    let mut dimension = 3usize;
    let mut vertices: Option<Vec<[f32; 3]>> = None;
    let mut faces: Vec<RawFace> = Vec::new();
    let mut saw_end = false;

    while let Some(token) = lex.next_token() {
        let section = token.to_ascii_lowercase();
        match section.as_str() {
            "end" => {
                saw_end = true;
                break;
            }
            "dimension" => {
                let value = lex.usize_value("Dimension")?;
                if value != 2 && value != 3 {
                    return Err(Error::invalid_input(format!(
                        "medit: Dimension {value} is not supported, only 2D and 3D meshes are mapped"
                    )));
                }
                dimension = value;
            }
            "vertices" => {
                if vertices.is_some() {
                    return Err(Error::invalid_input("medit: duplicate `Vertices` section"));
                }
                let count = lex.usize_value("Vertices count")?;
                let mut points = Vec::with_capacity(count);
                for _ in 0..count {
                    let x = lex.f32_value("vertex X")?;
                    let y = lex.f32_value("vertex Y")?;
                    let z = if dimension == 3 { lex.f32_value("vertex Z")? } else { 0.0 };
                    let _reference = lex.i64_value("vertex reference")?;
                    points.push([x, y, z]);
                }
                vertices = Some(points);
            }
            "triangles" => {
                let count = lex.usize_value("Triangles count")?;
                for _ in 0..count {
                    let a = lex.i64_value("triangle vertex")?;
                    let b = lex.i64_value("triangle vertex")?;
                    let c = lex.i64_value("triangle vertex")?;
                    let _reference = lex.i64_value("triangle reference")?;
                    faces.push(RawFace { vertices: vec![a as u32, b as u32, c as u32], kind: "triangle" });
                }
            }
            "quadrilaterals" => {
                let count = lex.usize_value("Quadrilaterals count")?;
                for _ in 0..count {
                    let a = lex.i64_value("quadrilateral vertex")?;
                    let b = lex.i64_value("quadrilateral vertex")?;
                    let c = lex.i64_value("quadrilateral vertex")?;
                    let d = lex.i64_value("quadrilateral vertex")?;
                    let _reference = lex.i64_value("quadrilateral reference")?;
                    faces.push(RawFace {
                        vertices: vec![a as u32, b as u32, c as u32, d as u32],
                        kind: "quadrilateral",
                    });
                }
            }
            "edges" => {
                let count = lex.usize_value("Edges count")?;
                skip_rows(&mut lex, count, 3, "edge row")?;
            }
            "corners" | "requiredvertices" => {
                let count = lex.usize_value("Corner count")?;
                skip_rows(&mut lex, count, 1, "corner row")?;
            }
            "requirededges" | "ridges" | "crackededges" => {
                let count = lex.usize_value("edge-table count")?;
                skip_rows(&mut lex, count, 2, "edge-table row")?;
            }
            "tetrahedra" => {
                let count = lex.usize_value("Tetrahedra count")?;
                skip_rows(&mut lex, count, 5, "tetrahedron row")?;
            }
            "hexahedra" => {
                let count = lex.usize_value("Hexahedra count")?;
                skip_rows(&mut lex, count, 9, "hexahedron row")?;
            }
            "normals" => {
                let count = lex.usize_value("Normals count")?;
                skip_rows(&mut lex, count, 3, "normal row")?;
            }
            "normalatvertices" => {
                let count = lex.usize_value("NormalAtVertices count")?;
                skip_rows(&mut lex, count, 2, "normal-at-vertex row")?;
            }
            other => {
                return Err(Error::invalid_input(format!(
                    "medit: unsupported section `{token}` ({other})"
                )));
            }
        }
    }
    if !saw_end {
        return Err(Error::invalid_input("medit: file is missing the `End` terminator"));
    }
    let points = vertices.ok_or_else(|| Error::invalid_input("medit: file has no `Vertices` section"))?;
    if points.is_empty() {
        return Err(Error::invalid_input("medit: Vertices section is empty"));
    }
    if faces.is_empty() {
        return Err(Error::invalid_input("medit: file contains no triangles or quadrilaterals"));
    }

    let mut document = MeshDocument::new();
    let mut report = ImportReport::default();
    let mut mesh = Mesh::new();
    let mut vertex_map: BTreeMap<u32, VertexId> = BTreeMap::new();
    let mut emitted_faces = 0usize;
    for face in faces {
        for &index in &face.vertices {
            if index == 0 || index as usize > points.len() {
                return Err(Error::invalid_input(format!(
                    "medit: {} references vertex {} outside 1..={}",
                    face.kind,
                    index,
                    points.len()
                )));
            }
        }
        let triangles: Vec<[u32; 3]> = if face.vertices.len() == 3 {
            vec![[face.vertices[0], face.vertices[1], face.vertices[2]]]
        } else {
            vec![
                [face.vertices[0], face.vertices[1], face.vertices[2]],
                [face.vertices[0], face.vertices[2], face.vertices[3]],
            ]
        };
        for triangle in triangles {
            let mut ids = [VertexId(0); 3];
            for (corner, &index) in triangle.iter().enumerate() {
                let point_index = index - 1;
                ids[corner] = if let Some(existing) = vertex_map.get(&point_index) {
                    *existing
                } else {
                    let id = mesh.add_vertex(points[point_index as usize]);
                    vertex_map.insert(point_index, id);
                    id
                };
            }
            if ids[0] == ids[1] || ids[1] == ids[2] || ids[0] == ids[2] {
                if strict {
                    return Err(Error::invalid_input(format!("medit: {} has a degenerate triangle", face.kind)));
                }
                report.warnings.push(format!("medit: skipped a degenerate {} triangle", face.kind));
                continue;
            }
            let output = mesh
                .add_face(&ids)
                .map_err(|error| Error::invalid_input(format!("medit: {}: {}", face.kind, error.message)))?;
            mesh.set_material(output, 0)?;
            emitted_faces += 1;
        }
    }
    if emitted_faces == 0 {
        return Err(Error::invalid_input("medit: mesh has no renderable triangles"));
    }
    let vertex_count = mesh.vertices().count();
    let definition = document.add_definition("medit_mesh", mesh)?;
    document.add_object("medit_mesh", definition, Affine3::IDENTITY)?;
    report.definitions = document.definitions().len();
    report.objects = document.objects().len();
    report.materials = document.materials().len();
    report.vertices = vertex_count;
    report.faces = emitted_faces;
    report.textures = document.textures().len();
    Ok((document, report))
}