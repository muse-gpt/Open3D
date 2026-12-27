//! Autodesk 3ds Max ASCII Scene Export (`.ase`) reader.
//!
//! Parses `*GEOMOBJECT` meshes with their `*NODE_TM` row-vector transforms,
//! `*MESH_VERTEX_LIST`, `*MESH_FACE_LIST`, texture vertices/faces and the
//! `*MATERIAL_LIST` diffuse colour / bitmap maps. 3ds Max exports in a Z-up
//! right-handed space, so source-space transforms are applied first and the
//! result is converted with `(x, y, z) -> (x, z, -y)`; negative-determinant node
//! transforms flip triangle winding back to the document's CCW convention.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use geometry::Affine3;
use media_mesh::{CornerUv, ImportReport, Mesh, MeshDocument, VertexId};
use media_types::Error;

use crate::static_util::{
    StaticMaterialSpec, add_static_material, dedupe_name, resolve_texture_png, srgb_rgba_to_linear,
};

#[derive(Clone, Debug, Default)]
struct AseNode {
    key: String,
    rest: String,
    children: Vec<AseNode>,
}

#[derive(Clone, Debug)]
struct AseMaterial {
    name: String,
    diffuse: [f32; 3],
    shine: f32,
    texture: Option<String>,
}

#[derive(Clone, Debug)]
struct AseFace {
    index: usize,
    vertices: Vec<u32>,
    material: u32,
}

#[derive(Clone, Debug, Default)]
struct AseMesh {
    vertices: Vec<[f32; 3]>,
    faces: Vec<AseFace>,
    tverts: BTreeMap<u32, [f32; 2]>,
    tvfaces: BTreeMap<usize, Vec<u32>>,
    has_uv: bool,
    vertex_colors: bool,
    has_normals: bool,
}

#[derive(Clone, Debug)]
struct AseObject {
    name: String,
    mesh: AseMesh,
    rows: [[f32; 3]; 3],
    translation: [f32; 3],
    mirror: bool,
}

fn split_key_rest(line: &str) -> (&str, &str) {
    match line.find(char::is_whitespace) {
        Some(index) => (&line[..index], line[index..].trim()),
        None => (line, ""),
    }
}

fn parse_ase_tree(text: &str) -> Result<AseNode, Error> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut stack = vec![AseNode::default()];
    for (number, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('}') {
            if stack.len() <= 1 {
                return Err(Error::invalid_input(format!("ase: line {}: unexpected closing brace", number + 1)));
            }
            let finished = stack.pop().expect("stack has a parent");
            stack.last_mut().expect("root exists").children.push(finished);
            continue;
        }
        if line == "{" {
            continue;
        }
        let (key, mut rest) = split_key_rest(line);
        if !key.starts_with('*') {
            return Err(Error::invalid_input(format!("ase: line {}: expected an `*` directive, got `{key}`", number + 1)));
        }
        let opens = rest == "{" || rest.ends_with('{');
        if opens {
            rest = rest.trim_end_matches('{').trim();
        }
        let node = AseNode { key: key.trim_start_matches('*').to_string(), rest: rest.to_string(), children: Vec::new() };
        if opens {
            stack.push(node);
        } else {
            stack.last_mut().expect("root exists").children.push(node);
        }
    }
    if stack.len() != 1 {
        return Err(Error::invalid_input(format!("ase: {} block(s) are not closed", stack.len() - 1)));
    }
    Ok(stack.pop().expect("root exists"))
}

fn direct<'a>(node: &'a AseNode, key: &str) -> Option<&'a AseNode> {
    node.children.iter().find(|child| child.key.eq_ignore_ascii_case(key))
}

fn collect_descendants<'a>(node: &'a AseNode, key: &str, out: &mut Vec<&'a AseNode>) {
    for child in &node.children {
        if child.key.eq_ignore_ascii_case(key) {
            out.push(child);
        }
        collect_descendants(child, key, out);
    }
}

fn descendants<'a>(node: &'a AseNode, key: &str) -> Vec<&'a AseNode> {
    let mut out = Vec::new();
    collect_descendants(node, key, &mut out);
    out
}

fn unquote(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return rest[..end].to_string();
        }
        return rest.to_string();
    }
    trimmed.split_whitespace().next().unwrap_or("").to_string()
}

fn numbers(raw: &str) -> Result<Vec<f32>, Error> {
    let mut out = Vec::new();
    for token in raw.split_whitespace() {
        let value: f32 = token.parse().map_err(|_| Error::invalid_input(format!("ase: `{token}` is not a number")))?;
        if !value.is_finite() {
            return Err(Error::invalid_input("ase: non-finite number"));
        }
        out.push(value);
    }
    Ok(out)
}

fn parse_material(node: &AseNode) -> Result<AseMaterial, Error> {
    let name = direct(node, "MATERIAL_NAME").map(|entry| unquote(&entry.rest)).unwrap_or_default();
    let diffuse = match direct(node, "MATERIAL_DIFFUSE") {
        Some(entry) => {
            let values = numbers(&entry.rest)?;
            if values.len() < 3 {
                return Err(Error::invalid_input("ase: MATERIAL_DIFFUSE needs three components"));
            }
            [values[0].clamp(0.0, 1.0), values[1].clamp(0.0, 1.0), values[2].clamp(0.0, 1.0)]
        }
        None => [0.8, 0.8, 0.8],
    };
    let shine = direct(node, "MATERIAL_SHINE")
        .and_then(|entry| numbers(&entry.rest).ok())
        .and_then(|values| values.first().copied())
        .unwrap_or(10.0);
    let texture = direct(node, "MAP_DIFFUSE")
        .and_then(|map| descendants(map, "BITMAP").into_iter().next())
        .map(|bitmap| unquote(&bitmap.rest))
        .filter(|value| !value.trim().is_empty());
    Ok(AseMaterial { name, diffuse, shine, texture })
}

fn parse_transform(geometry: &AseNode, label: &str, warnings: &mut Vec<String>) -> Result<([[f32; 3]; 3], [f32; 3]), Error> {
    let Some(tm) = direct(geometry, "NODE_TM") else {
        return Ok(([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], [0.0, 0.0, 0.0]));
    };
    let row = |key: &str| -> Result<Option<[f32; 3]>, Error> {
        let Some(entry) = direct(tm, key) else { return Ok(None) };
        let values = numbers(&entry.rest)?;
        if values.len() < 3 {
            return Err(Error::invalid_input(format!("ase: object `{label}` {key} needs three components")));
        }
        Ok(Some([values[0], values[1], values[2]]))
    };
    let r0 = row("TM_ROW0")?;
    let r1 = row("TM_ROW1")?;
    let r2 = row("TM_ROW2")?;
    let r3 = row("TM_ROW3")?;
    if r0.is_some() || r1.is_some() || r2.is_some() || r3.is_some() {
        let (Some(r0), Some(r1), Some(r2)) = (r0, r1, r2) else {
            return Err(Error::invalid_input(format!("ase: object `{label}` has an incomplete TM_ROW matrix")));
        };
        return Ok(([r0, r1, r2], r3.unwrap_or([0.0, 0.0, 0.0])));
    }
    let translation = match direct(tm, "TM_POS") {
        Some(entry) => {
            let values = numbers(&entry.rest)?;
            if values.len() < 3 {
                return Err(Error::invalid_input(format!("ase: object `{label}` TM_POS needs three components")));
            }
            [values[0], values[1], values[2]]
        }
        None => [0.0, 0.0, 0.0],
    };
    let rotation = direct(tm, "TM_ROTANGLE")
        .and_then(|entry| numbers(&entry.rest).ok())
        .and_then(|values| values.first().copied())
        .unwrap_or(0.0);
    if rotation.abs() > 1e-6 {
        warnings.push(format!("ase: object `{label}` has TM_ROTANGLE without TM_ROW matrices; its rotation was ignored"));
    }
    Ok(([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], translation))
}

fn parse_face(node: &AseNode) -> Result<AseFace, Error> {
    let rest = node.rest.trim();
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    let index = tokens
        .first()
        .map(|token| token.trim_end_matches(':'))
        .and_then(|token| token.parse::<usize>().ok())
        .ok_or_else(|| Error::invalid_input(format!("ase: malformed MESH_FACE `{rest}`")))?;
    let mut vertices = [None; 4];
    let mut count = 0usize;
    let mut material = 0u32;
    let mut position = 1usize;
    while position < tokens.len() {
        let key = tokens[position].trim_matches(|character| character == ':' || character == '*').to_ascii_uppercase();
        match key.as_str() {
            "A" | "B" | "C" | "D" => {
                let value = tokens
                    .get(position + 1)
                    .and_then(|token| token.parse::<u32>().ok())
                    .ok_or_else(|| Error::invalid_input(format!("ase: MESH_FACE {index} has a malformed {key} vertex")))?;
                vertices[count] = Some(value);
                count += 1;
                position += 2;
            }
            "MESH_MTLID" => {
                material = tokens
                    .get(position + 1)
                    .and_then(|token| token.parse::<u32>().ok())
                    .ok_or_else(|| Error::invalid_input(format!("ase: MESH_FACE {index} has a malformed MESH_MTLID")))?;
                position += 2;
            }
            _ => position += 1,
        }
    }
    if count < 3 {
        return Err(Error::invalid_input(format!("ase: MESH_FACE {index} has fewer than three vertices")));
    }
    Ok(AseFace { index, vertices: vertices[..count].iter().map(|value| value.expect("assigned")).collect(), material })
}

fn parse_mesh(mesh_node: &AseNode, strict: bool) -> Result<AseMesh, Error> {
    let mut mesh = AseMesh::default();
    let declared_vertices = direct(mesh_node, "MESH_NUMVERTEX")
        .and_then(|entry| entry.rest.trim().parse::<usize>().ok())
        .ok_or_else(|| Error::invalid_input("ase: MESH_NUMVERTEX is missing or invalid"))?;
    let mut vertices: BTreeMap<u32, [f32; 3]> = BTreeMap::new();
    for vertex in descendants(mesh_node, "MESH_VERTEX") {
        let values = numbers(&vertex.rest)?;
        if values.len() < 4 {
            return Err(Error::invalid_input("ase: MESH_VERTEX needs an index and three coordinates"));
        }
        let index = values[0] as i64;
        if index < 0 || values[1..4].iter().any(|value| !value.is_finite()) {
            return Err(Error::invalid_input("ase: MESH_VERTEX has an invalid index or coordinate"));
        }
        vertices.insert(index as u32, [values[1], values[2], values[3]]);
    }
    if vertices.len() != declared_vertices {
        let message = format!("ase: MESH_NUMVERTEX is {declared_vertices} but {} vertices were read", vertices.len());
        if strict {
            return Err(Error::invalid_input(message));
        }
        return Err(Error::invalid_input(message));
    }
    mesh.vertices = (0..declared_vertices as u32)
        .map(|index| vertices.get(&index).copied().ok_or_else(|| Error::invalid_input(format!("ase: missing MESH_VERTEX {index}"))))
        .collect::<Result<Vec<_>, _>>()?;

    let faces = descendants(mesh_node, "MESH_FACE");
    if faces.is_empty() {
        return Err(Error::invalid_input("ase: MESH_FACE_LIST is empty or missing"));
    }
    for face in faces {
        mesh.faces.push(parse_face(face)?);
    }

    for tvert in descendants(mesh_node, "MESH_TVERT") {
        let values = numbers(&tvert.rest)?;
        if values.len() < 3 {
            return Err(Error::invalid_input("ase: MESH_TVERT needs an index, U and V"));
        }
        mesh.tverts.insert(values[0] as u32, [values[1], values[2]]);
    }
    for tvface in descendants(mesh_node, "MESH_TVFACE").into_iter().chain(descendants(mesh_node, "MESH_TFACE")) {
        let mut values = Vec::new();
        for token in tvface.rest.split_whitespace() {
            let token = token.trim_end_matches(':');
            let value: f32 = token.parse().map_err(|_| Error::invalid_input(format!("ase: `{token}` is not a number")))?;
            if !value.is_finite() || value < 0.0 {
                return Err(Error::invalid_input("ase: texture face index is invalid"));
            }
            values.push(value);
        }
        if values.len() < 4 {
            return Err(Error::invalid_input("ase: MESH_TVFACE needs a face index and three texture indices"));
        }
        let face_index = values[0] as usize;
        let corners = values[1..].iter().map(|value| *value as u32).collect::<Vec<_>>();
        mesh.tvfaces.insert(face_index, corners);
    }
    mesh.has_uv = !mesh.tverts.is_empty() || !mesh.tvfaces.is_empty();
    mesh.vertex_colors = direct(mesh_node, "MESH_NUMCVERTEX")
        .and_then(|entry| entry.rest.trim().parse::<usize>().ok())
        .is_some_and(|count| count > 0);
    mesh.has_normals = !descendants(mesh_node, "MESH_NORMALS").is_empty();
    Ok(mesh)
}

fn parse_ase(text: &str, strict: bool) -> Result<(Vec<AseObject>, Vec<AseMaterial>, Vec<String>), Error> {
    let root = parse_ase_tree(text)?;
    let header = direct(&root, "3DSMAX_ASCIIEXPORT")
        .ok_or_else(|| Error::invalid_input("ase: missing *3DSMAX_ASCIIEXPORT header"))?;
    header
        .rest
        .trim()
        .parse::<u32>()
        .map_err(|_| Error::invalid_input("ase: invalid *3DSMAX_ASCIIEXPORT version"))?;

    let materials = descendants(&root, "MATERIAL")
        .into_iter()
        .map(parse_material)
        .collect::<Result<Vec<_>, _>>()?;
    let mut warnings = Vec::new();
    for kind in ["HELPEROBJECT", "LIGHTOBJECT", "CAMERAOBJECT", "SHAPEOBJECT"] {
        let count = descendants(&root, kind).len();
        if count > 0 {
            warnings.push(format!("ase: {count} {kind} record(s) are not imported"));
        }
    }

    let mut objects = Vec::new();
    for (ordinal, geometry) in descendants(&root, "GEOMOBJECT").into_iter().enumerate() {
        let raw_name = direct(geometry, "NODE_NAME").map(|entry| unquote(&entry.rest)).unwrap_or_default();
        let label = if raw_name.trim().is_empty() { format!("ase_object_{}", ordinal + 1) } else { raw_name.trim().to_string() };
        let (rows, translation) = parse_transform(geometry, &label, &mut warnings)?;
        let Some(mesh_node) = direct(geometry, "MESH") else {
            if strict {
                return Err(Error::invalid_input(format!("ase: GEOMOBJECT `{label}` has no MESH block")));
            }
            warnings.push(format!("ase: GEOMOBJECT `{label}` has no MESH block and was skipped"));
            continue;
        };
        let mesh = parse_mesh(mesh_node, strict)?;
        if mesh.vertex_colors {
            warnings.push(format!("ase: object `{label}` vertex colours are not mapped"));
        }
        if mesh.has_normals {
            warnings.push(format!("ase: object `{label}` source normals are ignored; normals are derived from geometry"));
        }
        let determinant = rows[0][0] * (rows[1][1] * rows[2][2] - rows[1][2] * rows[2][1])
            - rows[0][1] * (rows[1][0] * rows[2][2] - rows[1][2] * rows[2][0])
            + rows[0][2] * (rows[1][0] * rows[2][1] - rows[1][1] * rows[2][0]);
        objects.push(AseObject { name: label, mesh, rows, translation, mirror: determinant < 0.0 });
    }
    Ok((objects, materials, warnings))
}

fn ase_to_document(
    objects: &[AseObject],
    materials: &[AseMaterial],
    mut warnings: Vec<String>,
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
) -> Result<(MeshDocument, ImportReport), Error> {
    if objects.is_empty() {
        return Err(Error::invalid_input("ase: scene contains no GEOMOBJECT meshes"));
    }
    let mut report = ImportReport::default();
    report.warnings.append(&mut warnings);
    let mut document = MeshDocument::new();
    let mut material_cache: BTreeMap<u32, u16> = BTreeMap::new();
    let mut missing_material_warned = false;
    let mut used_definitions = BTreeSet::new();
    let mut used_objects = BTreeSet::new();
    let mut emitted_faces = 0usize;
    let mut skipped_faces = 0usize;
    let mut total_uvs = 0usize;

    let material_slot = |document: &mut MeshDocument,
                         report: &mut ImportReport,
                         cache: &mut BTreeMap<u32, u16>,
                         id: u32,
                         label: &str,
                         missing_warned: &mut bool|
     -> Result<u16, Error> {
        if let Some(slot) = cache.get(&id) {
            return Ok(*slot);
        }
        let (base, roughness, texture, name) = match materials.get(id as usize) {
            Some(material) => {
                if strict {
                    if let Some(uri) = material.texture.as_deref() {
                        if resolve_texture_png(uri, resources).is_none() {
                            return Err(Error::invalid_input(format!(
                                "ase: material `{}` texture `{uri}` could not be resolved or decoded",
                                material.name
                            )));
                        }
                    }
                }
                (
                    srgb_rgba_to_linear(material.diffuse, 1.0),
                    (1.0 - (material.shine / 100.0).clamp(0.0, 1.0) * 0.9).clamp(0.04, 1.0),
                    material.texture.as_deref(),
                    if material.name.trim().is_empty() {
                        format!("ase_material_{id}")
                    } else {
                        material.name.clone()
                    },
                )
            }
            None => {
                if strict {
                    return Err(Error::invalid_input(format!("ase: object `{label}` references missing material {id}")));
                }
                if !*missing_warned {
                    *missing_warned = true;
                    report.warnings.push(format!(
                        "ase: object `{label}` references missing material {id}; a default material was used"
                    ));
                }
                (srgb_rgba_to_linear([0.8, 0.8, 0.8], 1.0), 0.65, None, "ase_default".to_string())
            }
        };
        let slot = add_static_material(
            document,
            report,
            resources,
            &StaticMaterialSpec { name: &name, base_linear: base, roughness, double_sided: true, texture_uri: texture },
        )?;
        cache.insert(id, slot);
        Ok(slot)
    };

    for object in objects {
        let mut mesh = Mesh::new();
        let mut vertex_ids: Vec<VertexId> = Vec::with_capacity(object.mesh.vertices.len());
        for source in &object.mesh.vertices {
            let source_world = [
                source[0] * object.rows[0][0] + source[1] * object.rows[1][0] + source[2] * object.rows[2][0] + object.translation[0],
                source[0] * object.rows[0][1] + source[1] * object.rows[1][1] + source[2] * object.rows[2][1] + object.translation[1],
                source[0] * object.rows[0][2] + source[1] * object.rows[1][2] + source[2] * object.rows[2][2] + object.translation[2],
            ];
            let converted = [source_world[0], source_world[2], -source_world[1]];
            if !converted.iter().all(|value| value.is_finite()) {
                return Err(Error::invalid_input(format!("ase: object `{}` produced a non-finite vertex", object.name)));
            }
            vertex_ids.push(mesh.add_vertex(converted));
        }
        let mut uv_samples: Vec<CornerUv> = Vec::new();
        let mut uv_missing_warned = false;
        for face in &object.mesh.faces {
            if face.vertices.iter().any(|index| *index as usize >= vertex_ids.len()) {
                if strict {
                    return Err(Error::invalid_input(format!(
                        "ase: object `{}` face {} references a vertex outside the vertex list",
                        object.name, face.index
                    )));
                }
                skipped_faces += 1;
                report.warnings.push(format!("ase: object `{}` face {} has an out-of-range vertex and was skipped", object.name, face.index));
                continue;
            }
            let slot = material_slot(&mut document, &mut report, &mut material_cache, face.material, &object.name, &mut missing_material_warned)?;
            let count = face.vertices.len();
            let order: Vec<usize> = if object.mirror { (0..count).rev().collect() } else { (0..count).collect() };
            let tv = object.mesh.tvfaces.get(&face.index);
            let mut uv_at = |source_corner: usize| -> Result<Option<[f32; 2]>, Error> {
                let Some(tv) = tv else { return Ok(None) };
                let Some(uv_index) = tv.get(source_corner) else {
                    if strict {
                        return Err(Error::invalid_input(format!(
                            "ase: object `{}` face {} has fewer texture indices than vertices",
                            object.name, face.index
                        )));
                    }
                    if !uv_missing_warned {
                        uv_missing_warned = true;
                        report.warnings.push(format!(
                            "ase: object `{}` face {} has incomplete texture indices; missing corners use no UV",
                            object.name, face.index
                        ));
                    }
                    return Ok(None);
                };
                Ok(object.mesh.tverts.get(uv_index).copied())
            };
            for corner in 1..count - 1 {
                let source_corners = [order[0], order[corner], order[corner + 1]];
                let triangle = [
                    vertex_ids[face.vertices[source_corners[0]] as usize],
                    vertex_ids[face.vertices[source_corners[1]] as usize],
                    vertex_ids[face.vertices[source_corners[2]] as usize],
                ];
                if triangle[0] == triangle[1] || triangle[1] == triangle[2] || triangle[0] == triangle[2] {
                    if strict {
                        return Err(Error::invalid_input(format!(
                            "ase: object `{}` face {} is degenerate",
                            object.name, face.index
                        )));
                    }
                    skipped_faces += 1;
                    continue;
                }
                let output_face = mesh
                    .add_face(&triangle)
                    .map_err(|error| Error::invalid_input(format!("ase: object `{}`: {}", object.name, error.message)))?;
                mesh.set_material(output_face, slot)?;
                for (output_corner, source_corner) in source_corners.iter().enumerate() {
                    if let Some(uv) = uv_at(*source_corner)? {
                        uv_samples.push(CornerUv { face: output_face, corner: output_corner as u32, uv });
                    }
                }
                emitted_faces += 1;
            }
        }
        if mesh.face_count() == 0 {
            report.warnings.push(format!("ase: object `{}` has no renderable faces and was skipped", object.name));
            continue;
        }
        mesh.set_corner_uvs(&uv_samples)?;
        total_uvs += uv_samples.len();
        let definition_name = dedupe_name(&object.name, &used_definitions);
        used_definitions.insert(definition_name.clone());
        let object_name = dedupe_name(&object.name, &used_objects);
        used_objects.insert(object_name.clone());
        let definition = document.add_definition(&definition_name, mesh)?;
        document.add_object(&object_name, definition, Affine3::IDENTITY)?;
    }

    if document.objects().is_empty() {
        return Err(Error::invalid_input("ase: scene has no renderable mesh objects"));
    }
    if skipped_faces > 0 {
        report.warnings.push(format!("ase: skipped {skipped_faces} degenerate or invalid face(s)"));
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

/// Imports one ASCII `.ase` scene into a fresh document.
pub(crate) fn import_ase_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    resource_root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let map = crate::static_util::resource_map(resource_root, resources);
    let text = std::str::from_utf8(bytes).map_err(|error| Error::invalid_input(format!("ase: the file is not UTF-8: {error}")))?;
    let (objects, materials, warnings) = parse_ase(text, strict)?;
    ase_to_document(&objects, &materials, warnings, &map, strict)
}