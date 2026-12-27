//! Native Open Inventor ASCII (`.iv`) scene graph importer.
//!
//! Reads the classic SGI/Coin scene-graph subset: `Separator`/`Group`,
//! `Transform`/`Translation`/`Rotation`/`Scale`/`MatrixTransform`, `Material`,
//! `Texture2`, `Coordinate3`, `TextureCoordinate2`, `IndexedFaceSet`,
//! `ShapeHints` and `DEF`/`USE`. Each `IndexedFaceSet` becomes one static
//! object with its world transform baked; polygon faces are fan-triangulated
//! and per-face/per-corner indices are preserved. Embedded `ImageTexture`
//! pixels, normals and non-mesh primitives are not mapped.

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
        if ch == '#' {
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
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
                return Err(Error::invalid_input("inventor: unterminated string literal"));
            }
            tokens.push(Tok::Str(value));
            continue;
        }
        if matches!(ch, '{' | '}' | '[' | ']' | ',' | ';') {
            tokens.push(Tok::Sym(ch));
            index += 1;
            continue;
        }
        let start = index;
        while index < chars.len()
            && !chars[index].is_whitespace()
            && !matches!(chars[index], '{' | '}' | '[' | ']' | ',' | ';' | '"' | '#')
        {
            index += 1;
        }
        tokens.push(Tok::Word(chars[start..index].iter().collect()));
    }
    Ok(tokens)
}

#[derive(Clone, Debug)]
struct IvField {
    name: String,
    values: Vec<String>,
}

#[derive(Clone, Debug)]
struct IvNode {
    kind: String,
    name: Option<String>,
    fields: Vec<IvField>,
    children: Vec<IvNode>,
}

impl IvNode {
    fn field(&self, name: &str) -> Option<&IvField> {
        self.fields.iter().find(|field| field.name.eq_ignore_ascii_case(name))
    }

    fn string_field(&self, name: &str) -> Option<String> {
        self.field(name).and_then(|field| field.values.first().cloned())
    }

    fn floats(&self, name: &str) -> Result<Vec<f32>, Error> {
        let Some(field) = self.field(name) else {
            return Ok(Vec::new());
        };
        field
            .values
            .iter()
            .map(|value| {
                value.parse::<f32>().map_err(|_| {
                    Error::invalid_input(format!(
                        "inventor: `{}` field `{name}` value `{value}` is not a number",
                        self.kind
                    ))
                })
            })
            .collect()
    }

    fn ints(&self, name: &str) -> Result<Vec<i32>, Error> {
        let Some(field) = self.field(name) else {
            return Ok(Vec::new());
        };
        field
            .values
            .iter()
            .map(|value| {
                value.parse::<i32>().map_err(|_| {
                    Error::invalid_input(format!(
                        "inventor: `{}` field `{name}` value `{value}` is not an integer",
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
                "inventor: expected `{expected}`, found {other:?}"
            ))),
        }
    }

    fn parse_roots(&mut self) -> Result<Vec<IvNode>, Error> {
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

    fn parse_node(&mut self) -> Result<IvNode, Error> {
        if let Some(word) = self.peek_word() {
            if word == "DEF" {
                self.bump();
                let name = match self.bump() {
                    Some(Tok::Word(value)) => value,
                    other => {
                        return Err(Error::invalid_input(format!(
                            "inventor: DEF expects a name, found {other:?}"
                        )));
                    }
                };
                let child = self.parse_node()?;
                return Ok(IvNode {
                    kind: "DEF".to_string(),
                    name: Some(name.clone()),
                    fields: vec![IvField { name: "name".to_string(), values: vec![name] }],
                    children: vec![child],
                });
            }
            if word == "USE" {
                self.bump();
                let name = match self.bump() {
                    Some(Tok::Word(value)) => value,
                    other => {
                        return Err(Error::invalid_input(format!(
                            "inventor: USE expects a name, found {other:?}"
                        )));
                    }
                };
                return Ok(IvNode {
                    kind: "USE".to_string(),
                    name: Some(name.clone()),
                    fields: vec![IvField { name: "name".to_string(), values: vec![name] }],
                    children: Vec::new(),
                });
            }
        }
        let kind = match self.bump() {
            Some(Tok::Word(word)) => word,
            other => {
                return Err(Error::invalid_input(format!(
                    "inventor: expected a node type, found {other:?}"
                )));
            }
        };
        let name = if let Some(Tok::Str(value)) = self.peek().cloned() {
            self.bump();
            Some(value)
        } else {
            None
        };
        self.expect_sym('{')?;
        let mut fields = Vec::new();
        let mut children = Vec::new();
        while !matches!(self.peek(), Some(Tok::Sym('}'))) {
            if self.peek().is_none() {
                return Err(Error::invalid_input(format!(
                    "inventor: unterminated `{kind}` node"
                )));
            }
            if matches!(self.peek(), Some(Tok::Sym(';'))) {
                self.bump();
                continue;
            }
            let Some(word) = self.peek_word().map(str::to_string) else {
                return Err(Error::invalid_input(format!(
                    "inventor: unexpected token inside `{kind}`: {:?}",
                    self.peek()
                )));
            };
            if is_node_start(&word, &self.tokens, self.index) {
                children.push(self.parse_node()?);
                continue;
            }
            self.bump();
            let values = self.parse_field_values(&word)?;
            fields.push(IvField { name: word, values });
        }
        self.expect_sym('}')?;
        Ok(IvNode { kind, name, fields, children })
    }

    fn parse_field_values(&mut self, field: &str) -> Result<Vec<String>, Error> {
        if matches!(self.peek(), Some(Tok::Sym('['))) {
            self.bump();
            let mut values = Vec::new();
            let mut depth = 1usize;
            while depth > 0 {
                let Some(token) = self.bump() else {
                    return Err(Error::invalid_input(format!(
                        "inventor: unterminated array in field `{field}`"
                    )));
                };
                match token {
                    Tok::Sym('[') => depth += 1,
                    Tok::Sym(']') => depth -= 1,
                    Tok::Sym(',') => {}
                    Tok::Sym(other) => {
                        return Err(Error::invalid_input(format!(
                            "inventor: unexpected `{other}` in field `{field}`"
                        )));
                    }
                    Tok::Word(value) | Tok::Str(value) => values.push(value),
                }
            }
            return Ok(values);
        }
        let arity = match field.to_ascii_lowercase().as_str() {
            "translation" => 3,
            "rotation" => 4,
            "scalefactor" | "center" | "diffusecolor" | "specularcolor" | "ambientcolor"
            | "emissivecolor" | "blendcolor" => 3,
            "shininess" | "transparency" | "filename" | "value" | "vertexordering"
            | "shapetype" | "facetype" | "creaseangle" | "model" | "wraps" | "wrapt"
            | "whichchild" | "texturecoordbinding" | "materialbinding" | "normalbinding" => 1,
            "matrix" => 16,
            _ => 1,
        };
        let mut values = Vec::new();
        for _ in 0..arity {
            match self.bump() {
                Some(Tok::Word(value)) | Some(Tok::Str(value)) => values.push(value),
                other => {
                    return Err(Error::invalid_input(format!(
                        "inventor: field `{field}` expected a value, found {other:?}"
                    )));
                }
            }
        }
        Ok(values)
    }
}

fn is_node_start(word: &str, tokens: &[Tok], index: usize) -> bool {
    if word == "DEF" || word == "USE" {
        return true;
    }
    let mut cursor = index + 1;
    if matches!(tokens.get(cursor), Some(Tok::Sym(';')) | Some(Tok::Sym(','))) {
        cursor += 1;
    }
    if matches!(tokens.get(cursor), Some(Tok::Str(_))) {
        cursor += 1;
    }
    word.chars().next().is_some_and(|ch| ch.is_ascii_uppercase())
        && matches!(tokens.get(cursor), Some(Tok::Sym('{')))
}

#[derive(Clone, Debug)]
struct IvMaterialSpec {
    name: String,
    diffuse: [f32; 4],
    roughness: f32,
}

#[derive(Clone, Debug)]
struct IvState {
    transform: Transform,
    materials: Vec<IvMaterialSpec>,
    texture: Option<String>,
    coords: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    clockwise: bool,
    group_name: Option<String>,
}

impl Default for IvState {
    fn default() -> Self {
        Self {
            transform: Transform::identity(),
            materials: vec![IvMaterialSpec {
                name: "inventor_default".to_string(),
                diffuse: [0.8, 0.8, 0.8, 1.0],
                roughness: 0.8,
            }],
            texture: None,
            coords: Vec::new(),
            uvs: Vec::new(),
            clockwise: false,
            group_name: None,
        }
    }
}

struct Context {
    document: MeshDocument,
    report: ImportReport,
    material_cache: BTreeMap<String, u16>,
    used_definitions: BTreeSet<String>,
    used_objects: BTreeSet<String>,
    total_uvs: usize,
    emitted_faces: usize,
    object_counter: usize,
    defs: BTreeMap<String, IvNode>,
    warned_ignored: BTreeSet<String>,
}

fn floats_to_pairs(values: &[f32], label: &str) -> Result<Vec<[f32; 2]>, Error> {
    if values.len() % 2 != 0 {
        return Err(Error::invalid_input(format!(
            "inventor: {label} has {} values, not a multiple of two",
            values.len()
        )));
    }
    Ok(values.chunks_exact(2).map(|chunk| [chunk[0], chunk[1]]).collect())
}

fn parse_rotation(values: &[f32]) -> Result<Transform, Error> {
    if values.len() != 4 {
        return Err(Error::invalid_input("inventor: rotation expects axis x y z angle"));
    }
    Ok(Transform::rotation_axis_angle(
        [values[0], values[1], values[2]],
        values[3],
    ))
}

fn parse_matrix(values: &[f32]) -> Result<Transform, Error> {
    if values.len() != 16 {
        return Err(Error::invalid_input(format!(
            "inventor: matrix expects 16 values, found {}",
            values.len()
        )));
    }
    // Open Inventor stores row-vector matrices row-major with translation in
    // the last row; convert to column-vector form.
    let rows = [
        [values[0], values[1], values[2]],
        [values[4], values[5], values[6]],
        [values[8], values[9], values[10]],
    ];
    Ok(Transform::from_rows(rows, [values[12], values[13], values[14]]))
}

fn node_transform(node: &IvNode) -> Result<Transform, Error> {
    match node.kind.to_ascii_lowercase().as_str() {
        "translation" => {
            let values = node.floats("translation")?;
            if values.len() != 3 {
                return Err(Error::invalid_input("inventor: Translation expects three values"));
            }
            Ok(Transform::translation_only([values[0], values[1], values[2]]))
        }
        "rotation" => parse_rotation(&node.floats("rotation")?),
        "scale" => {
            let values = node.floats("scaleFactor")?;
            if values.len() != 3 {
                return Err(Error::invalid_input("inventor: Scale expects three scaleFactor values"));
            }
            Ok(Transform::scale([values[0], values[1], values[2]]))
        }
        "matrixtransform" => parse_matrix(&node.floats("matrix")?),
        "transform" => {
            let translation = node.floats("translation")?;
            let t = if translation.is_empty() {
                Transform::identity()
            } else if translation.len() == 3 {
                Transform::translation_only([translation[0], translation[1], translation[2]])
            } else {
                return Err(Error::invalid_input("inventor: Transform translation expects three values"));
            };
            let rotation_values = node.floats("rotation")?;
            let r = if rotation_values.is_empty() {
                Transform::identity()
            } else {
                parse_rotation(&rotation_values)?
            };
            let scale = node.floats("scaleFactor")?;
            let s = if scale.is_empty() {
                Transform::identity()
            } else if scale.len() == 3 {
                Transform::scale([scale[0], scale[1], scale[2]])
            } else {
                return Err(Error::invalid_input("inventor: Transform scaleFactor expects three values"));
            };
            let center_values = node.floats("center")?;
            let c = if center_values.is_empty() {
                Transform::identity()
            } else if center_values.len() ==3 {
                Transform::translation_only([center_values[0], center_values[1], center_values[2]])
            } else {
                return Err(Error::invalid_input("inventor: Transform center expects three values"));
            };
            let around = c.compose(&r).compose(&s).compose(&Transform::translation_only([-c.translation[0], -c.translation[1], -c.translation[2]]));
            Ok(t.compose(&around))
        }
        _ => Ok(Transform::identity()),
    }
}

fn split_indices(values: &[i32]) -> Vec<Vec<usize>> {
    let mut result = Vec::new();
    let mut current = Vec::new();
    for &value in values {
        if value < 0 {
            if !current.is_empty() {
                result.push(std::mem::take(&mut current));
            }
        } else {
            current.push(value as usize);
        }
    }
    if !current.is_empty() {
        result.push(current);
    }
    result
}

fn material_slot(
    state: &IvState,
    material_index: usize,
    resources: &BTreeMap<String, Vec<u8>>,
    context: &mut Context,
    strict: bool,
) -> Result<u16, Error> {
    let material = state.materials.get(material_index).unwrap_or(&state.materials[0]);
    let texture = state.texture.as_deref();
    let key = format!(
        "{}|{}|{}|{}|{}|{:08x}{:08x}{:08x}{:08x}",
        material_index,
        material.name,
        material.roughness.to_bits(),
        texture.unwrap_or(""),
        material.diffuse.iter().map(|v| v.to_bits()).fold(0u32, |acc, v| acc.wrapping_mul(31).wrapping_add(v)),
        material.diffuse[0].to_bits(),
        material.diffuse[1].to_bits(),
        material.diffuse[2].to_bits(),
        material.diffuse[3].to_bits(),
    );
    if let Some(slot) = context.material_cache.get(&key) {
        return Ok(*slot);
    }
    if let Some(uri) = texture {
        if strict && (find_resource(uri, resources).is_none() || resolve_texture_png(uri, resources).is_none()) {
            return Err(Error::invalid_input(format!(
                "inventor: material `{}` texture `{uri}` could not be resolved or decoded",
                material.name
            )));
        }
    }
    let slot = add_static_material(
        &mut context.document,
        &mut context.report,
        resources,
        &StaticMaterialSpec {
            name: &material.name,
            base_linear: material.diffuse,
            roughness: material.roughness,
            double_sided: true,
            texture_uri: texture,
        },
    )?;
    context.material_cache.insert(key, slot);
    Ok(slot)
}

fn build_faceset(node: &IvNode, state: &mut IvState, context: &mut Context, resources: &BTreeMap<String, Vec<u8>>, strict: bool) -> Result<(), Error> {
    if !node.children.is_empty() {
        // IndexedFaceSet has no child nodes in the supported subset.
    }
    if state.coords.is_empty() {
        context.report.warnings.push("inventor: IndexedFaceSet has no preceding Coordinate3 and was skipped".to_string());
        return Ok(());
    }
    let coord_raw = node.ints("coordIndex")?;
    if coord_raw.is_empty() {
        return Err(Error::invalid_input("inventor: IndexedFaceSet has no coordIndex"));
    }
    let coord_faces = split_indices(&coord_raw);
    let tex_raw = node.ints("textureCoordIndex")?;
    let tex_faces = split_indices(&tex_raw);
    let mat_raw = node.ints("materialIndex")?;
    let mat_faces = split_indices(&mat_raw);
    let flip_world = state.transform.determinant() < 0.0;
    let flip = flip_world ^ state.clockwise;
    let mut draft = Mesh::new();
    let mut vertex_map: BTreeMap<usize, VertexId> = BTreeMap::new();
    let mut uv_samples = Vec::new();
    let mut skipped = 0usize;
    let mut emitted = 0usize;
    context.object_counter += 1;
    let base_name = state
        .group_name
        .clone()
        .or_else(|| node.name.clone())
        .unwrap_or_else(|| format!("inventor_object_{}", context.object_counter));

    for (face_position, polygon) in coord_faces.iter().enumerate() {
        if polygon.len() < 3 {
            skipped += 1;
            continue;
        }
        if polygon.iter().any(|&index| index >= state.coords.len()) {
            return Err(Error::invalid_input(format!(
                "inventor: IndexedFaceSet face {face_position} references a vertex outside Coordinate3"
            )));
        }
        let uv_polygon: Vec<usize> = tex_faces
            .get(face_position)
            .filter(|segment| segment.len() == polygon.len())
            .cloned()
            .unwrap_or_else(|| {
                if tex_faces.is_empty() && state.uvs.len() >= state.coords.len() {
                    polygon.clone()
                } else {
                    Vec::new()
                }
            });
        // Map source vertex indices to document vertices, applying the transform.
        for &source_index in polygon {
            if !vertex_map.contains_key(&source_index) {
                let world = state.transform.apply_point(state.coords[source_index]);
                if !world.iter().all(|value| value.is_finite()) {
                    return Err(Error::invalid_input("inventor: non-finite transformed vertex"));
                }
                vertex_map.insert(source_index, draft.add_vertex(world));
            }
        }
        let material_index = mat_faces
            .get(face_position)
            .and_then(|segment| segment.first().copied())
            .or_else(|| mat_faces.first().and_then(|segment| segment.first().copied()))
            .unwrap_or(0);
        let slot = material_slot(state, material_index, resources, context, strict)?;
        let mut ordered_vertices: Vec<usize> = polygon.clone();
        let mut ordered_uvs: Vec<Option<usize>> = if uv_polygon.len() == polygon.len() {
            uv_polygon.iter().map(|&index| Some(index)).collect()
        } else {
            vec![None; polygon.len()]
        };
        if flip {
            ordered_vertices.reverse();
            ordered_uvs.reverse();
        }
        for corner in 1..ordered_vertices.len() - 1 {
            let source_ids = [ordered_vertices[0], ordered_vertices[corner], ordered_vertices[corner + 1]];
            let ids = [
                *vertex_map.get(&source_ids[0]).unwrap(),
                *vertex_map.get(&source_ids[1]).unwrap(),
                *vertex_map.get(&source_ids[2]).unwrap(),
            ];
            if ids[0] == ids[1] || ids[1] == ids[2] || ids[0] == ids[2] {
                skipped += 1;
                continue;
            }
            let face = draft
                .add_face(&ids)
                .map_err(|error| Error::invalid_input(format!("inventor: object `{base_name}`: {}", error.message)))?;
            draft.set_material(face, slot)?;
            for (output_corner, source_corner) in [0usize, corner, corner + 1].iter().enumerate() {
                if let Some(Some(uv_index)) = ordered_uvs.get(*source_corner) {
                    if let Some(uv) = state.uvs.get(*uv_index) {
                        uv_samples.push(CornerUv { face, corner: output_corner as u32, uv: *uv });
                    }
                }
            }
            emitted += 1;
        }
    }
    if emitted == 0 {
        context.report.warnings.push(format!("inventor: object `{base_name}` has no renderable faces and was skipped"));
        return Ok(());
    }
    if skipped > 0 {
        context.report.warnings.push(format!("inventor: object `{base_name}` skipped {skipped} degenerate face(s)"));
    }
    if !uv_samples.is_empty() {
        draft.set_corner_uvs(&uv_samples)?;
    }
    context.total_uvs += uv_samples.len();
    context.emitted_faces += emitted;
    let definition_name = dedupe_name(&base_name, &context.used_definitions);
    context.used_definitions.insert(definition_name.clone());
    let object_name = dedupe_name(&base_name, &context.used_objects);
    context.used_objects.insert(object_name.clone());
    let definition = context.document.add_definition(&definition_name, draft)?;
    context.document.add_object(&object_name, definition, Affine3::IDENTITY)?;
    Ok(())
}

fn parse_material(node: &IvNode, state: &mut IvState) -> Result<(), Error> {
    let diffuse = node.floats("diffuseColor")?;
    let colors = if diffuse.is_empty() {
        vec![[0.8, 0.8, 0.8]]
    } else {
        if diffuse.len() % 3 != 0 {
            return Err(Error::invalid_input("inventor: Material diffuseColor must be a multiple of three"));
        }
        diffuse.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect()
    };
    let specular = node.floats("specularColor")?;
    let spec_max = specular.iter().copied().fold(0.0f32, f32::max);
    let shininess = node.floats("shininess")?.first().copied().unwrap_or(0.0);
    let transparency = node.floats("transparency")?.first().copied().unwrap_or(0.0).clamp(0.0, 1.0);
    let roughness = (1.0 - (shininess * 0.5 + spec_max * 0.5).clamp(0.0, 1.0) * 0.9).clamp(0.04, 1.0);
    let base_name = node.name.clone().unwrap_or_else(|| "inventor_material".to_string());
    let mut materials = Vec::new();
    for (index, color) in colors.into_iter().enumerate() {
        let name = if colors_count(node)? > 1 {
            format!("{base_name}_{}", index + 1)
        } else {
            base_name.clone()
        };
        materials.push(IvMaterialSpec {
            name,
            diffuse: [
                srgb_to_linear(color[0]),
                srgb_to_linear(color[1]),
                srgb_to_linear(color[2]),
                1.0 - transparency,
            ],
            roughness,
        });
    }
    state.materials = materials;
    Ok(())
}

fn colors_count(node: &IvNode) -> Result<usize, Error> {
    let values = node.floats("diffuseColor")?;
    if values.is_empty() {
        Ok(1)
    } else {
        Ok(values.len() / 3)
    }
}

fn traverse(node: &IvNode, state: &mut IvState, context: &mut Context, resources: &BTreeMap<String, Vec<u8>>, strict: bool) -> Result<(), Error> {
    match node.kind.as_str() {
        "DEF" => {
            if let Some(name) = &node.name {
                if let Some(child) = node.children.first() {
                    context.defs.insert(name.clone(), child.clone());
                    traverse(child, state, context, resources, strict)?;
                }
            }
            Ok(())
        }
        "USE" => {
            let Some(name) = node.string_field("name") else {
                return Ok(());
            };
            if let Some(child) = context.defs.get(&name).cloned() {
                traverse(&child, state, context, resources, strict)?;
            } else {
                context.report.warnings.push(format!("inventor: USE `{name}` has no matching DEF"));
            }
            Ok(())
        }
        "Separator" | "Group" | "Switch" => {
            let mut child_state = state.clone();
            if let Some(name) = &node.name {
                child_state.group_name = Some(name.clone());
            }
            for child in &node.children {
                traverse(child, &mut child_state, context, resources, strict)?;
            }
            Ok(())
        }
        "Transform" | "Translation" | "Rotation" | "Scale" | "MatrixTransform" => {
            let local = node_transform(node)?;
            state.transform = state.transform.compose(&local);
            for child in &node.children {
                traverse(child, state, context, resources, strict)?;
            }
            Ok(())
        }
        "Material" => {
            parse_material(node, state)?;
            Ok(())
        }
        "Texture2" => {
            if let Some(field) = node.field("filename") {
                if let Some(name) = field.values.first().filter(|value| !value.trim().is_empty()) {
                    state.texture = Some(name.clone());
                }
            } else {
                context.report.warnings.push("inventor: Texture2 has no filename and was ignored".to_string());
            }
            Ok(())
        }
        "Coordinate3" | "Coordinate4" => {
            let values = node.floats("point")?;
            let stride = if node.kind == "Coordinate4" { 4 } else { 3 };
            if values.len() % stride != 0 {
                return Err(Error::invalid_input(format!(
                    "inventor: {} point values are not a multiple of {stride}",
                    node.kind
                )));
            }
            state.coords = values
                .chunks_exact(stride)
                .map(|chunk| [chunk[0], chunk[1], chunk[2]])
                .collect();
            Ok(())
        }
        "TextureCoordinate2" => {
            let values = node.floats("point")?;
            state.uvs = floats_to_pairs(&values, "TextureCoordinate2 point")?;
            Ok(())
        }
        "ShapeHints" => {
            if let Some(value) = node.string_field("vertexOrdering") {
                if value.eq_ignore_ascii_case("CLOCKWISE") {
                    state.clockwise = true;
                } else if value.eq_ignore_ascii_case("COUNTERCLOCKWISE") {
                    state.clockwise = false;
                }
            }
            Ok(())
        }
        "IndexedFaceSet" => build_faceset(node, state, context, resources, strict),
        "TextureCoordinateBinding" | "NormalBinding" | "MaterialBinding" | "Normal"
        | "TextureCoordinatePlane" => Ok(()),
        other => {
            if context.warned_ignored.insert(other.to_string()) {
                context.report.warnings.push(format!("inventor: node `{other}` is not mapped"));
            }
            Ok(())
        }
    }
}

/// Imports one Open Inventor ASCII `.iv` scene into a fresh document.
pub(crate) fn import_inventor_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let text = std::str::from_utf8(bytes)
        .map_err(|error| Error::invalid_input(format!("inventor: file is not UTF-8: {error}")))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let header = text.lines().find(|line| !line.trim().is_empty()).unwrap_or("");
    let header_lower = header.trim().to_ascii_lowercase();
    if !header_lower.starts_with("#inventor") {
        return Err(Error::invalid_input(
            "inventor: expected a `#Inventor V...` header",
        ));
    }
    if !header_lower.contains("ascii") {
        return Err(Error::invalid_input(
            "inventor: only ASCII `.iv` files are supported",
        ));
    }
    let tokens = tokenize(text)?;
    let mut parser = Parser { tokens, index: 0 };
    let roots = parser.parse_roots()?;
    if roots.is_empty() {
        return Err(Error::invalid_input("inventor: file contains no nodes"));
    }
    let map = resource_map(root, resources);
    let mut context = Context {
        document: MeshDocument::new(),
        report: ImportReport::default(),
        material_cache: BTreeMap::new(),
        used_definitions: BTreeSet::new(),
        used_objects: BTreeSet::new(),
        total_uvs: 0,
        emitted_faces: 0,
        object_counter: 0,
        defs: BTreeMap::new(),
        warned_ignored: BTreeSet::new(),
    };
    let mut state = IvState::default();
    for root in &roots {
        traverse(root, &mut state, &mut context, &map, strict)?;
    }
    if context.document.objects().is_empty() {
        return Err(Error::invalid_input("inventor: scene has no renderable IndexedFaceSet"));
    }
    let mut report = context.report;
    let document = context.document;
    report.definitions = document.definitions().len();
    report.objects = document.objects().len();
    report.materials = document.materials().len();
    report.vertices = document.definitions().iter().map(|entry| entry.mesh.vertices().count()).sum();
    report.faces = context.emitted_faces;
    report.uv_corners = context.total_uvs;
    report.textures = document.textures().len();
    Ok((document, report))
}