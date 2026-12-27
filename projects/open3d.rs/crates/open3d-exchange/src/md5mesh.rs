//! Doom 3 id Tech 4 MD5 mesh (`.md5mesh`) text reader.
//!
//! Reads the bind-pose joint hierarchy, per-vertex weight references,
//! triangles and first-base shader references, evaluates the linear-blend
//! bind pose to static vertex positions and imports each mesh as one object.
//! Source positions are Z-up right-handed and map to the Y-up document with
//! `(x, y, z) -> (x, z, -y)`; source triangles are already counter-clockwise.
//! Shader texture coordinates use a top-left origin and are flipped to V-up.
//! MD5 animation files (`.md5anim`) are separate and are not read here.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use geometry::Affine3;
use media_mesh::{CornerUv, ImportReport, Mesh, MeshDocument};
use media_types::Error;

use crate::static_util::{
    StaticMaterialSpec, add_static_material, dedupe_name, find_resource, resolve_texture_png,
};

struct TokenStream {
    tokens: Vec<String>,
    index: usize,
}

impl TokenStream {
    fn new(text: &str) -> Result<Self, Error> {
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
                while index < chars.len() && chars[index] != '\n' {
                    index += 1;
                }
                continue;
            }
            if ch == '"' {
                index += 1;
                let mut token = String::new();
                let mut closed = false;
                while index < chars.len() {
                    let current = chars[index];
                    index += 1;
                    if current == '"' {
                        closed = true;
                        break;
                    }
                    if current == '\\' && index < chars.len() && (chars[index] == '"' || chars[index] == '\\') {
                        token.push(chars[index]);
                        index += 1;
                    } else {
                        token.push(current);
                    }
                }
                if !closed {
                    return Err(Error::invalid_input("md5mesh: unterminated quoted string"));
                }
                tokens.push(token);
                continue;
            }
            if matches!(ch, '{' | '}' | '(' | ')') {
                tokens.push(ch.to_string());
                index += 1;
                continue;
            }
            let mut token = String::new();
            while index < chars.len() {
                let current = chars[index];
                if current.is_whitespace() || matches!(current, '{' | '}' | '(' | ')' | '"') {
                    break;
                }
                if current == '/' && index + 1 < chars.len() && chars[index + 1] == '/' {
                    break;
                }
                token.push(current);
                index += 1;
            }
            if !token.is_empty() {
                tokens.push(token);
            }
        }
        Ok(Self { tokens, index: 0 })
    }

    fn peek(&self) -> Option<&str> {
        self.tokens.get(self.index).map(String::as_str)
    }

    fn next(&mut self, what: &str) -> Result<String, Error> {
        let token = self
            .tokens
            .get(self.index)
            .cloned()
            .ok_or_else(|| Error::invalid_input(format!("md5mesh: unexpected end of file while reading {what}")))?;
        self.index += 1;
        Ok(token)
    }

    fn expect(&mut self, expected: &str) -> Result<(), Error> {
        let token = self.next(&format!("`{expected}`"))?;
        if token != expected {
            return Err(Error::invalid_input(format!(
                "md5mesh: expected `{expected}`, found `{token}`"
            )));
        }
        Ok(())
    }

    fn next_f32(&mut self, what: &str) -> Result<f32, Error> {
        let token = self.next(what)?;
        let value = token
            .parse::<f32>()
            .map_err(|_| Error::invalid_input(format!("md5mesh: {what} `{token}` is not a number")))?;
        if !value.is_finite() {
            return Err(Error::invalid_input(format!("md5mesh: {what} is not finite")));
        }
        Ok(value)
    }

    fn next_i32(&mut self, what: &str) -> Result<i32, Error> {
        let token = self.next(what)?;
        token
            .parse::<i32>()
            .map_err(|_| Error::invalid_input(format!("md5mesh: {what} `{token}` is not an integer")))
    }
}

fn vector3(stream: &mut TokenStream, what: &str) -> Result<[f32; 3], Error> {
    stream.expect("(")?;
    let x = stream.next_f32(&format!("{what} x"))?;
    let y = stream.next_f32(&format!("{what} y"))?;
    let z = stream.next_f32(&format!("{what} z"))?;
    stream.expect(")")?;
    Ok([x, y, z])
}

fn quat_rotate(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let [x, y, z, w] = q;
    let uv = [y * v[2] - z * v[1], z * v[0] - x * v[2], x * v[1] - y * v[0]];
    let uuv = [
        y * uv[2] - z * uv[1],
        z * uv[0] - x * uv[2],
        x * uv[1] - y * uv[0],
    ];
    [
        v[0] + 2.0 * (w * uv[0] + uuv[0]),
        v[1] + 2.0 * (w * uv[1] + uuv[1]),
        v[2] + 2.0 * (w * uv[2] + uuv[2]),
    ]
}

fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let [ax, ay, az, aw] = a;
    let [bx, by, bz, bw] = b;
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

fn normalize_quat(q: [f32; 4], what: &str) -> Result<[f32; 4], Error> {
    let length = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if length <= 1.0e-8 || !length.is_finite() {
        return Err(Error::invalid_input(format!("md5mesh: {what} has a zero-length quaternion")));
    }
    Ok([q[0] / length, q[1] / length, q[2] / length, q[3] / length])
}

struct Md5Joint {
    global_pos: [f32; 3],
    global_quat: [f32; 4],
}

struct Md5Vertex {
    uv: [f32; 2],
    start_weight: usize,
    weight_count: usize,
}

struct Md5Weight {
    joint: usize,
    bias: f32,
    pos: [f32; 3],
}

struct Md5Mesh {
    shader: String,
    vertices: Vec<Md5Vertex>,
    triangles: Vec<[usize; 3]>,
    weights: Vec<Md5Weight>,
}

struct Md5File {
    joints: Vec<Md5Joint>,
    meshes: Vec<Md5Mesh>,
}

fn parse_joints(stream: &mut TokenStream, count: usize) -> Result<Vec<Md5Joint>, Error> {
    let mut locals: Vec<([f32; 3], [f32; 4], i32)> = Vec::with_capacity(count);
    for index in 0..count {
        let name = stream.next(&format!("joint {index} name"))?;
        let parent = stream.next_i32(&format!("joint `{name}` parent"))?;
        let pos = vector3(stream, &format!("joint `{name}` position"))?;
        stream.expect("(")?;
        let qx = stream.next_f32(&format!("joint `{name}` orientation x"))?;
        let qy = stream.next_f32(&format!("joint `{name}` orientation y"))?;
        let qz = stream.next_f32(&format!("joint `{name}` orientation z"))?;
        stream.expect(")")?;
        let n2 = qx * qx + qy * qy + qz * qz;
        if n2 > 1.0 + 1.0e-3 {
            return Err(Error::invalid_input(format!(
                "md5mesh: joint `{name}` orientation vector has length above one"
            )));
        }
        let qw = (1.0 - n2).max(0.0).sqrt();
        let local_quat = normalize_quat([qx, qy, qz, qw], &format!("joint `{name}`"))?;
        locals.push((pos, local_quat, parent));
    }
    let mut joints: Vec<Md5Joint> = Vec::with_capacity(count);
    for (index, (pos, local_quat, parent)) in locals.into_iter().enumerate() {
        if parent < -1 {
            return Err(Error::invalid_input(format!(
                "md5mesh: joint {index} has invalid parent {parent}"
            )));
        }
        let (global_pos, global_quat) = if parent < 0 {
            (pos, local_quat)
        } else {
            let parent = parent as usize;
            if parent >= index {
                return Err(Error::invalid_input(format!(
                    "md5mesh: joint {index} parent {parent} must precede the child"
                )));
            }
            let parent_joint = &joints[parent];
            let rotated = quat_rotate(parent_joint.global_quat, pos);
            let global_pos = [
                parent_joint.global_pos[0] + rotated[0],
                parent_joint.global_pos[1] + rotated[1],
                parent_joint.global_pos[2] + rotated[2],
            ];
            let global_quat = normalize_quat(
                quat_mul(parent_joint.global_quat, local_quat),
                &format!("joint {index}"),
            )?;
            (global_pos, global_quat)
        };
        joints.push(Md5Joint { global_pos, global_quat });
    }
    Ok(joints)
}

fn parse_mesh(stream: &mut TokenStream) -> Result<Md5Mesh, Error> {
    let mut shader = String::new();
    let mut vertices: Option<Vec<Md5Vertex>> = None;
    let mut triangle_count: Option<usize> = None;
    let mut weights: Option<Vec<Md5Weight>> = None;
    let mut expected_triangles: Vec<[usize; 3]> = Vec::new();
    loop {
        let token = stream.next("mesh field")?;
        if token == "}" {
            break;
        }
        match token.as_str() {
            "shader" => {
                shader = stream.next("shader name")?;
            }
            "numverts" => {
                let count = stream.next_i32("numverts")?;
                if count < 0 {
                    return Err(Error::invalid_input("md5mesh: numverts is negative"));
                }
                let count = count as usize;
                let mut list: Vec<Option<Md5Vertex>> = (0..count).map(|_| None).collect();
                for _ in 0..count {
                    stream.expect("vert")?;
                    let index = stream.next_i32("vert index")?;
                    if index < 0 || index as usize >= count {
                        return Err(Error::invalid_input(format!(
                            "md5mesh: vert index {index} is outside 0..{count}"
                        )));
                    }
                    stream.expect("(")?;
                    let u = stream.next_f32("vert u")?;
                    let v = stream.next_f32("vert v")?;
                    stream.expect(")")?;
                    let start = stream.next_i32("vert start weight")?;
                    let weight_count = stream.next_i32("vert weight count")?;
                    if start < 0 || weight_count <= 0 {
                        return Err(Error::invalid_input(format!(
                            "md5mesh: vert {index} has invalid weight range {start}+{weight_count}"
                        )));
                    }
                    if list[index as usize].is_some() {
                        return Err(Error::invalid_input(format!("md5mesh: duplicate vert index {index}")));
                    }
                    list[index as usize] = Some(Md5Vertex {
                        uv: [u, v],
                        start_weight: start as usize,
                        weight_count: weight_count as usize,
                    });
                }
                if list.iter().any(Option::is_none) {
                    return Err(Error::invalid_input("md5mesh: numverts declares fewer vert entries than expected"));
                }
                vertices = Some(list.into_iter().flatten().collect());
            }
            "numtris" => {
                let count = stream.next_i32("numtris")?;
                if count < 0 {
                    return Err(Error::invalid_input("md5mesh: numtris is negative"));
                }
                let count = count as usize;
                triangle_count = Some(count);
                expected_triangles.clear();
                expected_triangles.reserve(count);
                for _ in 0..count {
                    stream.expect("tri")?;
                    let index = stream.next_i32("tri index")?;
                    if index < 0 || index as usize >= count {
                        return Err(Error::invalid_input(format!(
                            "md5mesh: tri index {index} is outside 0..{count}"
                        )));
                    }
                    let a = stream.next_i32("tri vertex a")?;
                    let b = stream.next_i32("tri vertex b")?;
                    let c = stream.next_i32("tri vertex c")?;
                    if a < 0 || b < 0 || c < 0 {
                        return Err(Error::invalid_input(format!("md5mesh: tri {index} has a negative vertex index")));
                    }
                    expected_triangles.push([a as usize, b as usize, c as usize]);
                }
            }
            "numweights" => {
                let count = stream.next_i32("numweights")?;
                if count < 0 {
                    return Err(Error::invalid_input("md5mesh: numweights is negative"));
                }
                let count = count as usize;
                let mut list: Vec<Option<Md5Weight>> = (0..count).map(|_| None).collect();
                for _ in 0..count {
                    stream.expect("weight")?;
                    let index = stream.next_i32("weight index")?;
                    if index < 0 || index as usize >= count {
                        return Err(Error::invalid_input(format!(
                            "md5mesh: weight index {index} is outside 0..{count}"
                        )));
                    }
                    let joint = stream.next_i32("weight joint")?;
                    if joint < 0 {
                        return Err(Error::invalid_input(format!("md5mesh: weight {index} has negative joint {joint}")));
                    }
                    let bias = stream.next_f32("weight bias")?;
                    let pos = vector3(stream, &format!("weight {index} position"))?;
                    if list[index as usize].is_some() {
                        return Err(Error::invalid_input(format!("md5mesh: duplicate weight index {index}")));
                    }
                    list[index as usize] = Some(Md5Weight {
                        joint: joint as usize,
                        bias,
                        pos,
                    });
                }
                if list.iter().any(Option::is_none) {
                    return Err(Error::invalid_input("md5mesh: numweights declares fewer weight entries than expected"));
                }
                weights = Some(list.into_iter().flatten().collect());
            }
            other => {
                return Err(Error::invalid_input(format!(
                    "md5mesh: unexpected mesh field `{other}`"
                )));
            }
        }
    }
    if vertices.is_none() {
        return Err(Error::invalid_input("md5mesh: mesh is missing numverts"));
    }
    if triangle_count.is_none() {
        return Err(Error::invalid_input("md5mesh: mesh is missing numtris"));
    }
    let vertex_count = vertices.as_ref().map_or(0, Vec::len);
    for (index, tri) in expected_triangles.iter().enumerate() {
        if tri.iter().any(|vertex| *vertex >= vertex_count) {
            return Err(Error::invalid_input(format!(
                "md5mesh: tri {index} references a vertex outside 0..{vertex_count}"
            )));
        }
    }
    Ok(Md5Mesh {
        shader,
        vertices: vertices.unwrap_or_default(),
        triangles: expected_triangles,
        weights: weights.unwrap_or_default(),
    })
}

fn parse_md5mesh(bytes: &[u8]) -> Result<Md5File, Error> {
    let text = std::str::from_utf8(bytes).map_err(|error| Error::invalid_input(format!("md5mesh: file is not UTF-8: {error}")))?;
    let mut stream = TokenStream::new(text)?;
    let mut version: Option<i32> = None;
    let mut num_joints: Option<usize> = None;
    let mut num_meshes: Option<usize> = None;
    while stream.peek() != Some("joints") {
        let key = stream
            .next("MD5Version header")
            .map_err(|_| Error::invalid_input("md5mesh: missing MD5Version header"))?;
        match key.as_str() {
            "MD5Version" => version = Some(stream.next_i32("MD5Version")?),
            "commandline" => {
                let _ = stream.next("commandline value")?;
            }
            "numJoints" => {
                let value = stream.next_i32("numJoints")?;
                if value < 0 {
                    return Err(Error::invalid_input("md5mesh: numJoints is negative"));
                }
                num_joints = Some(value as usize);
            }
            "numMeshes" => {
                let value = stream.next_i32("numMeshes")?;
                if value < 0 {
                    return Err(Error::invalid_input("md5mesh: numMeshes is negative"));
                }
                num_meshes = Some(value as usize);
            }
            other => {
                return Err(Error::invalid_input(format!(
                    "md5mesh: unexpected header token `{other}`"
                )));
            }
        }
    }
    if version != Some(10) {
        return Err(Error::invalid_input(format!(
            "md5mesh: unsupported MD5Version {} (expected 10)",
            version.map_or_else(|| "missing".to_string(), |value| value.to_string())
        )));
    }
    let num_joints = num_joints.ok_or_else(|| Error::invalid_input("md5mesh: missing numJoints"))?;
    let num_meshes = num_meshes.ok_or_else(|| Error::invalid_input("md5mesh: missing numMeshes"))?;
    if num_joints == 0 {
        return Err(Error::invalid_input("md5mesh: model declares no joints"));
    }
    if num_meshes == 0 {
        return Err(Error::invalid_input("md5mesh: model declares no meshes"));
    }
    stream.expect("joints")?;
    stream.expect("{")?;
    let joints = parse_joints(&mut stream, num_joints)?;
    stream.expect("}")?;
    let mut meshes = Vec::with_capacity(num_meshes);
    for _ in 0..num_meshes {
        stream.expect("mesh")?;
        stream.expect("{")?;
        meshes.push(parse_mesh(&mut stream)?);
    }
    if stream.peek().is_some() {
        return Err(Error::invalid_input("md5mesh: unexpected trailing tokens after mesh list"));
    }
    for (mesh_index, mesh) in meshes.iter().enumerate() {
        for (vertex_index, vertex) in mesh.vertices.iter().enumerate() {
            let end = vertex.start_weight + vertex.weight_count;
            if end > mesh.weights.len() {
                return Err(Error::invalid_input(format!(
                    "md5mesh: mesh {mesh_index} vert {vertex_index} weights {}+{} exceed {}",
                    vertex.start_weight,
                    vertex.weight_count,
                    mesh.weights.len()
                )));
            }
        }
        for (weight_index, weight) in mesh.weights.iter().enumerate() {
            if weight.joint >= joints.len() {
                return Err(Error::invalid_input(format!(
                    "md5mesh: mesh {mesh_index} weight {weight_index} joint {} is outside {} joints",
                    weight.joint,
                    joints.len()
                )));
            }
        }
    }
    Ok(Md5File { joints, meshes })
}

fn texture_candidate(raw: &str, resources: &BTreeMap<String, Vec<u8>>) -> Option<String> {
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

fn shader_display_name(raw: &str, index: usize) -> String {
    let cleaned = raw.trim().trim_matches('\0').replace('\\', "/");
    if cleaned.is_empty() {
        return format!("md5_mesh_{}", index + 1);
    }
    let basename = cleaned.rsplit('/').next().unwrap_or(&cleaned);
    let stem = basename.rsplit_once('.').map(|(stem, _)| stem).unwrap_or(basename);
    if stem.trim().is_empty() {
        format!("md5_mesh_{}", index + 1)
    } else {
        stem.to_string()
    }
}

fn md5_to_document(
    file: &Md5File,
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
) -> Result<(MeshDocument, ImportReport), Error> {
    let mut report = ImportReport::default();
    report.joints = file.joints.len();
    let mut document = MeshDocument::new();
    let mut used_definitions = BTreeSet::new();
    let mut used_objects = BTreeSet::new();
    let mut material_cache: BTreeMap<String, u16> = BTreeMap::new();
    let mut emitted_faces = 0usize;
    let mut skipped_faces = 0usize;
    let mut total_uvs = 0usize;

    for (index, mesh_data) in file.meshes.iter().enumerate() {
        let raw_shader = mesh_data.shader.trim().trim_matches('\0').to_string();
        let base_label = shader_display_name(&raw_shader, index);
        let slot = if let Some(slot) = material_cache.get(&raw_shader) {
            *slot
        } else {
            let resolved = if raw_shader.is_empty() { None } else { texture_candidate(&raw_shader, resources) };
            if strict && !raw_shader.is_empty() {
                if resolved.is_none() || resolve_texture_png(resolved.as_deref().unwrap_or(""), resources).is_none() {
                    return Err(Error::invalid_input(format!(
                        "md5mesh: mesh `{base_label}` shader texture `{raw_shader}` could not be resolved or decoded"
                    )));
                }
            }
            let label = if raw_shader.is_empty() {
                format!("md5_material_{}", index + 1)
            } else {
                base_label.clone()
            };
            let slot = add_static_material(
                &mut document,
                &mut report,
                resources,
                &StaticMaterialSpec {
                    name: &label,
                    base_linear: [1.0, 1.0, 1.0, 1.0],
                    roughness: 0.75,
                    double_sided: true,
                    texture_uri: if raw_shader.is_empty() {
                        None
                    } else {
                        Some(resolved.as_deref().unwrap_or(raw_shader.as_str()))
                    },
                },
            )?;
            material_cache.insert(raw_shader.clone(), slot);
            slot
        };

        // Evaluate the bind pose in source Z-up space; map to document Y-up.
        let mut positions = Vec::with_capacity(mesh_data.vertices.len());
        for vertex in &mesh_data.vertices {
            let mut sum = [0.0f32; 3];
            for weight_index in vertex.start_weight..vertex.start_weight + vertex.weight_count {
                let weight = &mesh_data.weights[weight_index];
                let joint = &file.joints[weight.joint];
                let rotated = quat_rotate(joint.global_quat, weight.pos);
                for axis in 0..3 {
                    sum[axis] += weight.bias * (joint.global_pos[axis] + rotated[axis]);
                }
            }
            if !sum.iter().all(|value| value.is_finite()) {
                return Err(Error::invalid_input(format!(
                    "md5mesh: mesh `{base_label}` has a non-finite skinned vertex"
                )));
            }
            positions.push([sum[0], sum[2], -sum[1]]);
        }

        let mut mesh = Mesh::new();
        let mut vertex_ids = Vec::with_capacity(positions.len());
        for position in &positions {
            vertex_ids.push(mesh.add_vertex(*position));
        }
        let mut corner_uvs = Vec::new();
        for (triangle_index, triangle) in mesh_data.triangles.iter().enumerate() {
            let ids = [vertex_ids[triangle[0]], vertex_ids[triangle[1]], vertex_ids[triangle[2]]];
            if ids[0] == ids[1] || ids[1] == ids[2] || ids[0] == ids[2] {
                if strict {
                    return Err(Error::invalid_input(format!(
                        "md5mesh: mesh `{base_label}` triangle {triangle_index} is degenerate"
                    )));
                }
                skipped_faces += 1;
                continue;
            }
            let face = mesh
                .add_face(&ids)
                .map_err(|error| Error::invalid_input(format!("md5mesh: mesh `{base_label}`: {}", error.message)))?;
            mesh.set_material(face, slot)?;
            for (corner, source) in triangle.iter().enumerate() {
                let uv = mesh_data.vertices[*source].uv;
                corner_uvs.push(CornerUv { face, corner: corner as u32, uv: [uv[0], 1.0 - uv[1]] });
            }
            emitted_faces += 1;
        }
        if mesh.face_count() == 0 {
            report
                .warnings
                .push(format!("md5mesh: mesh `{base_label}` has no renderable triangles and was skipped"));
            continue;
        }
        mesh.set_corner_uvs(&corner_uvs)?;
        total_uvs += corner_uvs.len();
        let definition_name = dedupe_name(&base_label, &used_definitions);
        used_definitions.insert(definition_name.clone());
        let object_name = dedupe_name(&base_label, &used_objects);
        used_objects.insert(object_name.clone());
        let definition = document.add_definition(&definition_name, mesh)?;
        document.add_object(&object_name, definition, Affine3::IDENTITY)?;
    }
    if document.objects().is_empty() {
        return Err(Error::invalid_input("md5mesh: model has no renderable meshes"));
    }
    if skipped_faces > 0 {
        report
            .warnings
            .push(format!("md5mesh: skipped {skipped_faces} degenerate triangle(s)"));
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

/// Imports one Doom 3 `.md5mesh` bind-pose model into a fresh project.
pub(crate) fn import_md5mesh_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    resource_root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let map = crate::static_util::resource_map(resource_root, resources);
    let file = parse_md5mesh(bytes)?;
    md5_to_document(&file, &map, strict)
}