//! Blitz3D `.b3d` binary model reader.
//!
//! Reads the little-endian chunk tree (`BB3D`, `TEXS`, `BRUS`, `NODE`,
//! `MESH`, `VRTS`, `TRIS`). Each mesh node is accumulated with its parent
//! transform and imported as a static object with per-vertex normals, first
//! texture-coordinate set and per-triangle brush materials. Blitz3D is a
//! left-handed Y-up space: positions and normals are mirrored with
//! `(x, y, z) -> (x, y, -z)`, which turns clockwise source faces into
//! counter-clockwise document faces; top-left source UVs are flipped to V-up.
//! Bone weights, keyframes, sequences and other animation chunks are skipped
//! and recorded as unmapped while the authored bind pose is imported.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use geometry::Affine3;
use media_mesh::{CornerNormal, CornerUv, ImportReport, Mesh, MeshDocument};
use media_types::Error;

use crate::static_util::{
    StaticMaterialSpec, add_static_material, dedupe_name, resolve_texture_png, srgb_rgba_to_linear,
};

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    fn take(&mut self, count: usize, what: &str) -> Result<&'a [u8], Error> {
        let end = self
            .pos
            .checked_add(count)
            .ok_or_else(|| Error::invalid_input(format!("b3d: {what} size overflow")))?;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or_else(|| Error::invalid_input(format!("b3d: {what} is truncated at byte {}", self.pos)))?;
        self.pos = end;
        Ok(slice)
    }

    fn read_i32(&mut self, what: &str) -> Result<i32, Error> {
        let bytes = self.take(4, what)?;
        Ok(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn read_f32(&mut self, what: &str) -> Result<f32, Error> {
        let bytes = self.take(4, what)?;
        let value = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if !value.is_finite() {
            return Err(Error::invalid_input(format!("b3d: {what} is not finite")));
        }
        Ok(value)
    }

    fn read_cstr(&mut self, what: &str) -> Result<String, Error> {
        let start = self.pos;
        let Some(relative) = self.bytes[start..].iter().position(|byte| *byte == 0) else {
            return Err(Error::invalid_input(format!("b3d: {what} is missing its NUL terminator")));
        };
        self.pos = start + relative + 1;
        Ok(String::from_utf8_lossy(&self.bytes[start..start + relative]).trim().to_string())
    }

    fn next_chunk(&mut self) -> Result<Option<(String, Reader<'a>)>, Error> {
        if self.remaining() == 0 {
            return Ok(None);
        }
        if self.remaining() < 8 {
            return Err(Error::invalid_input(format!(
                "b3d: truncated chunk header at byte {} ({} bytes remain)",
                self.pos,
                self.remaining()
            )));
        }
        let header = self.take(8, "chunk header")?;
        let tag = String::from_utf8_lossy(&header[0..4]).to_string();
        let length = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        let payload = self.take(length, &format!("chunk `{tag}` payload"))?;
        Ok(Some((tag, Reader::new(payload))))
    }
}

#[derive(Clone)]
struct B3dTexture {
    file: String,
}

#[derive(Clone)]
struct B3dBrush {
    name: String,
    color: [f32; 4],
    shininess: f32,
    texture_id: Option<usize>,
    fx: i32,
}

struct B3dVertex {
    position: [f32; 3],
    normal: Option<[f32; 3]>,
    uv: Option<[f32; 2]>,
}

struct B3dTriGroup {
    brush_id: i32,
    triangles: Vec<[u32; 3]>,
}

struct B3dMesh {
    brush_id: i32,
    vertices: Vec<B3dVertex>,
    groups: Vec<B3dTriGroup>,
}

struct B3dNode {
    name: String,
    position: [f32; 3],
    scale: [f32; 3],
    rotation: [f32; 4], // w, x, y, z
    meshes: Vec<B3dMesh>,
    children: Vec<B3dNode>,
}

struct B3dFile {
    textures: Vec<B3dTexture>,
    brushes: Vec<B3dBrush>,
    nodes: Vec<B3dNode>,
    warnings: Vec<String>,
}

fn parse_textures(mut reader: Reader<'_>) -> Result<Vec<B3dTexture>, Error> {
    let mut textures = Vec::new();
    while reader.remaining() > 0 {
        let file = reader.read_cstr("texture file name")?;
        let _flags = reader.read_i32("texture flags")?;
        let _blend = reader.read_i32("texture blend")?;
        let _x_pos = reader.read_f32("texture x position")?;
        let _y_pos = reader.read_f32("texture y position")?;
        let _x_scale = reader.read_f32("texture x scale")?;
        let _y_scale = reader.read_f32("texture y scale")?;
        let _rotation = reader.read_f32("texture rotation")?;
        textures.push(B3dTexture { file });
    }
    Ok(textures)
}

fn parse_brushes(mut reader: Reader<'_>) -> Result<Vec<B3dBrush>, Error> {
    let mut brushes = Vec::new();
    while reader.remaining() > 0 {
        let n_texs = reader.read_i32("brush texture count")?;
        if !(0..=64).contains(&n_texs) {
            return Err(Error::invalid_input(format!("b3d: brush texture count {n_texs} is invalid")));
        }
        let name = reader.read_cstr("brush name")?;
        let r = reader.read_f32("brush red")?;
        let g = reader.read_f32("brush green")?;
        let b = reader.read_f32("brush blue")?;
        let a = reader.read_f32("brush alpha")?;
        let shininess = reader.read_f32("brush shininess")?;
        let _blend = reader.read_i32("brush blend")?;
        let fx = reader.read_i32("brush fx")?;
        let mut texture_id = None;
        for index in 0..n_texs {
            let id = reader.read_i32("brush texture id")?;
            if index == 0 && id >= 0 {
                texture_id = Some(id as usize);
            }
        }
        brushes.push(B3dBrush {
            name,
            color: [r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0), a.clamp(0.0, 1.0)],
            shininess: shininess.clamp(0.0, 1.0),
            texture_id,
            fx,
        });
    }
    Ok(brushes)
}

fn parse_vertices(mut reader: Reader<'_>) -> Result<Vec<B3dVertex>, Error> {
    let flags = reader.read_i32("vertex flags")?;
    let tex_sets = reader.read_i32("texture coordinate set count")?;
    let tex_size = reader.read_i32("texture coordinate component count")?;
    if !(0..=8).contains(&tex_sets) || !(0..=4).contains(&tex_size) {
        return Err(Error::invalid_input(format!(
            "b3d: unsupported vertex layout sets={tex_sets} size={tex_size}"
        )));
    }
    let has_normal = flags & 1 != 0;
    let has_color = flags & 2 != 0;
    let float_count = tex_sets as usize * tex_size as usize;
    let stride = 12 + if has_normal { 12 } else { 0 } + if has_color { 16 } else { 0 } + float_count * 4;
    if reader.remaining() == 0 || reader.remaining() % stride != 0 {
        return Err(Error::invalid_input(format!(
            "b3d: VRTS payload {} bytes is not a positive multiple of vertex stride {stride}",
            reader.remaining()
        )));
    }
    let count = reader.remaining() / stride;
    let mut vertices = Vec::with_capacity(count);
    for vertex_index in 0..count {
        let position = [
            reader.read_f32("vertex x")?,
            reader.read_f32("vertex y")?,
            reader.read_f32("vertex z")?,
        ];
        let normal = if has_normal {
            Some([
                reader.read_f32("vertex normal x")?,
                reader.read_f32("vertex normal y")?,
                reader.read_f32("vertex normal z")?,
            ])
        } else {
            None
        };
        if has_color {
            for _ in 0..4 {
                let _ = reader.read_f32("vertex color")?;
            }
        }
        let mut uv = None;
        for set in 0..tex_sets {
            for component in 0..tex_size {
                let value = reader.read_f32("texture coordinate")?;
                if set == 0 && component == 0 {
                    // Read the V component next when the set has at least two components.
                    if tex_size >= 2 {
                        let v = reader.read_f32("texture coordinate v")?;
                        if component == 0 {
                            uv = Some([value, v]);
                        }
                        // Skip remaining components in this set.
                        for skip in 2..tex_size {
                            let _ = reader.read_f32("texture coordinate")?;
                            let _ = skip;
                        }
                        break;
                    }
                }
            }
        }
        if vertex_index > count {
            unreachable!("vertex index never exceeds count");
        }
        vertices.push(B3dVertex { position, normal, uv });
    }
    Ok(vertices)
}

fn parse_triangles(mut reader: Reader<'_>) -> Result<B3dTriGroup, Error> {
    let brush_id = reader.read_i32("triangle brush id")?;
    if reader.remaining() % 12 != 0 {
        return Err(Error::invalid_input(format!(
            "b3d: TRIS payload {} bytes is not a multiple of 12",
            reader.remaining()
        )));
    }
    let count = reader.remaining() / 12;
    let mut triangles = Vec::with_capacity(count);
    for _ in 0..count {
        let a = reader.read_i32("triangle vertex a")?;
        let b = reader.read_i32("triangle vertex b")?;
        let c = reader.read_i32("triangle vertex c")?;
        if a < 0 || b < 0 || c < 0 {
            return Err(Error::invalid_input("b3d: triangle has a negative vertex index"));
        }
        triangles.push([a as u32, b as u32, c as u32]);
    }
    Ok(B3dTriGroup { brush_id, triangles })
}

fn parse_mesh(mut reader: Reader<'_>, context: &str) -> Result<B3dMesh, Error> {
    let brush_id = reader.read_i32("mesh brush id")?;
    let mut vertices: Option<Vec<B3dVertex>> = None;
    let mut groups = Vec::new();
    while let Some((tag, child)) = reader.next_chunk()? {
        match tag.as_str() {
            "VRTS" => {
                if vertices.is_some() {
                    return Err(Error::invalid_input(format!("b3d: mesh `{context}` has more than one VRTS chunk")));
                }
                vertices = Some(parse_vertices(child)?);
            }
            "TRIS" => groups.push(parse_triangles(child)?),
            other => {
                return Err(Error::invalid_input(format!(
                    "b3d: mesh `{context}` has unexpected chunk `{other}`"
                )));
            }
        }
    }
    let vertices = vertices.ok_or_else(|| Error::invalid_input(format!("b3d: mesh `{context}` is missing VRTS")))?;
    for (group_index, group) in groups.iter().enumerate() {
        for (triangle_index, triangle) in group.triangles.iter().enumerate() {
            if triangle.iter().any(|index| (*index as usize) >= vertices.len()) {
                return Err(Error::invalid_input(format!(
                    "b3d: mesh `{context}` triangle group {group_index} triangle {triangle_index} references a vertex outside {}",
                    vertices.len()
                )));
            }
        }
    }
    Ok(B3dMesh { brush_id, vertices, groups })
}

fn parse_node(reader: &mut Reader<'_>, warnings: &mut Vec<String>, context: &str) -> Result<B3dNode, Error> {
    let name = reader.read_cstr("node name")?;
    let position = [
        reader.read_f32("node position x")?,
        reader.read_f32("node position y")?,
        reader.read_f32("node position z")?,
    ];
    let scale = [
        reader.read_f32("node scale x")?,
        reader.read_f32("node scale y")?,
        reader.read_f32("node scale z")?,
    ];
    let rotation = [
        reader.read_f32("node rotation w")?,
        reader.read_f32("node rotation x")?,
        reader.read_f32("node rotation y")?,
        reader.read_f32("node rotation z")?,
    ];
    let mut meshes = Vec::new();
    let mut children = Vec::new();
    let mut skipped = BTreeSet::new();
    let label = if name.is_empty() { context.to_string() } else { name.clone() };
    while let Some((tag, mut child)) = reader.next_chunk()? {
        match tag.as_str() {
            "MESH" => meshes.push(parse_mesh(child, &label)?),
            "NODE" => children.push(parse_node(&mut child, warnings, &format!("{label}_child"))?),
            "BONE" => {
                if skipped.insert("BONE".to_string()) {
                    warnings.push("b3d: BONE vertex weights were found; only the node bind pose was imported".to_string());
                }
            }
            "KEYS" | "ANIM" | "SEQS" => {
                if skipped.insert(tag.clone()) {
                    warnings.push(format!("b3d: `{tag}` animation chunk(s) were found and are not imported"));
                }
            }
            other => {
                if skipped.insert(other.to_string()) {
                    warnings.push(format!("b3d: ignored chunk `{other}`"));
                }
            }
        }
    }
    Ok(B3dNode {
        name,
        position,
        scale,
        rotation,
        meshes,
        children,
    })
}

fn parse_b3d(bytes: &[u8]) -> Result<B3dFile, Error> {
    if bytes.len() < 8 || &bytes[0..4] != b"BB3D" {
        return Err(Error::invalid_input("b3d: missing BB3D header"));
    }
    let mut outer = Reader::new(bytes);
    let (tag, mut root) = outer
        .next_chunk()?
        .ok_or_else(|| Error::invalid_input("b3d: missing root chunk"))?;
    if tag != "BB3D" {
        return Err(Error::invalid_input(format!("b3d: expected BB3D root chunk, found `{tag}`")));
    }
    let mut warnings = Vec::new();
    if outer.remaining() != 0 {
        warnings.push(format!("b3d: {} trailing byte(s) after BB3D chunk were ignored", outer.remaining()));
    }
    let version = root.read_i32("BB3D version")?;
    if version < 0 || version / 100 > 1 {
        return Err(Error::invalid_input(format!("b3d: unsupported BB3D version {version}")));
    }
    let mut textures = Vec::new();
    let mut brushes = Vec::new();
    let mut nodes = Vec::new();
    while let Some((chunk_tag, mut chunk)) = root.next_chunk()? {
        match chunk_tag.as_str() {
            "TEXS" => textures = parse_textures(chunk)?,
            "BRUS" => brushes = parse_brushes(chunk)?,
            "NODE" => nodes.push(parse_node(&mut chunk, &mut warnings, &format!("node_{}", nodes.len() + 1))?),
            "ANIM" => warnings.push("b3d: ANIM chunk is not imported".to_string()),
            other => warnings.push(format!("b3d: ignored root chunk `{other}`")),
        }
    }
    if nodes.is_empty() {
        return Err(Error::invalid_input("b3d: file contains no NODE chunk"));
    }
    for (brush_index, brush) in brushes.iter().enumerate() {
        if let Some(texture_id) = brush.texture_id {
            if texture_id >= textures.len() {
                return Err(Error::invalid_input(format!(
                    "b3d: brush {brush_index} texture id {texture_id} is outside {} textures",
                    textures.len()
                )));
            }
        }
        let _ = brush.fx;
    }
    Ok(B3dFile {
        textures,
        brushes,
        nodes,
        warnings,
    })
}

#[derive(Clone, Copy)]
struct Mat3 {
    rows: [[f32; 3]; 3],
}

impl Mat3 {
    fn identity() -> Self {
        Self {
            rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        }
    }

    fn mul_vec(&self, v: [f32; 3]) -> [f32; 3] {
        [
            self.rows[0][0] * v[0] + self.rows[0][1] * v[1] + self.rows[0][2] * v[2],
            self.rows[1][0] * v[0] + self.rows[1][1] * v[1] + self.rows[1][2] * v[2],
            self.rows[2][0] * v[0] + self.rows[2][1] * v[1] + self.rows[2][2] * v[2],
        ]
    }

    fn mul(&self, other: &Mat3) -> Mat3 {
        let mut rows = [[0.0f32; 3]; 3];
        for row in 0..3 {
            for column in 0..3 {
                rows[row][column] = (0..3).map(|k| self.rows[row][k] * other.rows[k][column]).sum();
            }
        }
        Mat3 { rows }
    }
}

#[derive(Clone, Copy)]
struct Transform {
    linear: Mat3,
    translation: [f32; 3],
}

impl Transform {
    fn identity() -> Self {
        Self {
            linear: Mat3::identity(),
            translation: [0.0, 0.0, 0.0],
        }
    }

    fn from_node(position: [f32; 3], scale: [f32; 3], rotation: [f32; 4]) -> Result<Self, Error> {
        let [w, x, y, z] = rotation;
        let length = (w * w + x * x + y * y + z * z).sqrt();
        if length <= 1.0e-8 || !length.is_finite() {
            return Err(Error::invalid_input("b3d: node has a zero-length quaternion"));
        }
        let (w, x, y, z) = (w / length, x / length, y / length, z / length);
        let rotation_matrix = Mat3 {
            rows: [
                [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w)],
                [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w)],
                [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y)],
            ],
        };
        let mut rows = rotation_matrix.rows;
        for row in &mut rows {
            row[0] *= scale[0];
            row[1] *= scale[1];
            row[2] *= scale[2];
        }
        Ok(Self {
            linear: Mat3 { rows },
            translation: position,
        })
    }

    fn mul(&self, child: &Transform) -> Transform {
        let linear = self.linear.mul(&child.linear);
        let rotated = self.linear.mul_vec(child.translation);
        Transform {
            linear,
            translation: [
                self.translation[0] + rotated[0],
                self.translation[1] + rotated[1],
                self.translation[2] + rotated[2],
            ],
        }
    }

    fn point(&self, point: [f32; 3]) -> [f32; 3] {
        let rotated = self.linear.mul_vec(point);
        [
            rotated[0] + self.translation[0],
            rotated[1] + self.translation[1],
            rotated[2] + self.translation[2],
        ]
    }

    fn normal_matrix(&self) -> Option<Mat3> {
        let m = &self.linear.rows;
        let cofactor = [
            [
                m[1][1] * m[2][2] - m[1][2] * m[2][1],
                -(m[1][0] * m[2][2] - m[1][2] * m[2][0]),
                m[1][0] * m[2][1] - m[1][1] * m[2][0],
            ],
            [
                -(m[0][1] * m[2][2] - m[0][2] * m[2][1]),
                m[0][0] * m[2][2] - m[0][2] * m[2][0],
                -(m[0][0] * m[2][1] - m[0][1] * m[2][0]),
            ],
            [
                m[0][1] * m[1][2] - m[0][2] * m[1][1],
                -(m[0][0] * m[1][2] - m[0][2] * m[1][0]),
                m[0][0] * m[1][1] - m[0][1] * m[1][0],
            ],
        ];
        let determinant =
            m[0][0] * cofactor[0][0] + m[0][1] * cofactor[0][1] + m[0][2] * cofactor[0][2];
        if determinant.abs() <= 1.0e-12 || !determinant.is_finite() {
            return None;
        }
        let mut rows = [[0.0f32; 3]; 3];
        for row in 0..3 {
            for column in 0..3 {
                rows[row][column] = cofactor[row][column] / determinant;
            }
        }
        Some(Mat3 { rows })
    }
}

fn normalize(vector: [f32; 3]) -> Option<[f32; 3]> {
    let length = (vector[0] * vector[0] + vector[1] * vector[1] + vector[2] * vector[2]).sqrt();
    if length <= 1.0e-8 || !length.is_finite() {
        return None;
    }
    Some([vector[0] / length, vector[1] / length, vector[2] / length])
}

fn brush_material(
    brush_id: Option<usize>,
    brushes: &[B3dBrush],
    textures: &[B3dTexture],
    resources: &BTreeMap<String, Vec<u8>>,
    document: &mut MeshDocument,
    report: &mut ImportReport,
    strict: bool,
) -> Result<u16, Error> {
    let Some(id) = brush_id else {
        return add_static_material(
            document,
            report,
            resources,
            &StaticMaterialSpec {
                name: "b3d_default",
                base_linear: [0.65, 0.65, 0.65, 1.0],
                roughness: 0.75,
                double_sided: true,
                texture_uri: None,
            },
        );
    };
    let brush = brushes
        .get(id)
        .ok_or_else(|| Error::invalid_input(format!("b3d: brush id {id} is outside {} brushes", brushes.len())))?;
    let texture = brush
        .texture_id
        .and_then(|texture_id| textures.get(texture_id))
        .map(|texture| texture.file.clone());
    if strict {
        if let Some(texture_file) = texture.as_deref() {
            if resolve_texture_png(texture_file, resources).is_none() {
                return Err(Error::invalid_input(format!(
                    "b3d: brush `{}` texture `{texture_file}` could not be resolved or decoded",
                    brush.name
                )));
            }
        }
    }
    let label = if brush.name.trim().is_empty() {
        texture
            .as_deref()
            .map(|file| {
                let basename = file.replace('\\', "/");
                let basename = basename.rsplit('/').next().unwrap_or(&basename);
                basename.rsplit_once('.').map(|(stem, _)| stem).unwrap_or(basename).to_string()
            })
            .filter(|stem| !stem.trim().is_empty())
            .unwrap_or_else(|| format!("b3d_brush_{id}"))
    } else {
        brush.name.clone()
    };
    add_static_material(
        document,
        report,
        resources,
        &StaticMaterialSpec {
            name: &label,
            base_linear: srgb_rgba_to_linear([brush.color[0], brush.color[1], brush.color[2]], brush.color[3]),
            roughness: (1.0 - brush.shininess).clamp(0.04, 1.0),
            double_sided: true,
            texture_uri: texture.as_deref(),
        },
    )
}

fn convert_node(
    node: &B3dNode,
    parent: Transform,
    file: &B3dFile,
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    document: &mut MeshDocument,
    report: &mut ImportReport,
    material_cache: &mut BTreeMap<Option<usize>, u16>,
    used_definitions: &mut BTreeSet<String>,
    used_objects: &mut BTreeSet<String>,
    stats: &mut (usize, usize, usize),
) -> Result<(), Error> {
    let local = Transform::from_node(node.position, node.scale, node.rotation)?;
    let world = parent.mul(&local);
    for (mesh_index, mesh_data) in node.meshes.iter().enumerate() {
        let base_label = if node.name.trim().is_empty() {
            format!("b3d_mesh_{}", stats.1 + 1)
        } else if node.meshes.len() > 1 {
            format!("{}_{}", node.name.trim(), mesh_index + 1)
        } else {
            node.name.trim().to_string()
        };
        let normal_matrix = world.normal_matrix();
        let has_normals = mesh_data.vertices.iter().all(|vertex| vertex.normal.is_some());
        let mut positions = Vec::with_capacity(mesh_data.vertices.len());
        let mut normals: Vec<Option<[f32; 3]>> = Vec::with_capacity(mesh_data.vertices.len());
        for vertex in &mesh_data.vertices {
            let world_pos = world.point(vertex.position);
            // Left-handed Y-up to right-handed Y-up: mirror Z.
            positions.push([world_pos[0], world_pos[1], -world_pos[2]]);
            let normal = if has_normals {
                let source = vertex.normal.unwrap_or([0.0, 1.0, 0.0]);
                normal_matrix
                    .map(|matrix| matrix.mul_vec(source))
                    .and_then(|transformed| normalize([transformed[0], transformed[1], -transformed[2]]))
            } else {
                None
            };
            normals.push(normal);
        }
        let keep_normals = has_normals && normals.iter().all(Option::is_some);
        if has_normals && !keep_normals {
            report
                .warnings
                .push(format!("b3d: mesh `{base_label}` has invalid normals; derived normals are used"));
        }
        let has_uvs = mesh_data.vertices.iter().all(|vertex| vertex.uv.is_some());
        let mut mesh = Mesh::new();
        let mut vertex_ids = Vec::with_capacity(positions.len());
        for position in &positions {
            vertex_ids.push(mesh.add_vertex(*position));
        }
        let mut corner_uvs = Vec::new();
        let mut corner_normals = Vec::new();
        for group in &mesh_data.groups {
            let effective_brush = if group.brush_id >= 0 {
                Some(group.brush_id as usize)
            } else if mesh_data.brush_id >= 0 {
                Some(mesh_data.brush_id as usize)
            } else {
                None
            };
            if let Some(id) = effective_brush {
                if id >= file.brushes.len() {
                    return Err(Error::invalid_input(format!(
                        "b3d: mesh `{base_label}` references brush {id} outside {} brushes",
                        file.brushes.len()
                    )));
                }
            }
            let slot = if let Some(slot) = material_cache.get(&effective_brush) {
                *slot
            } else {
                let slot = brush_material(
                    effective_brush,
                    &file.brushes,
                    &file.textures,
                    resources,
                    document,
                    report,
                    strict,
                )?;
                material_cache.insert(effective_brush, slot);
                slot
            };
            for triangle in &group.triangles {
                let ids = [
                    vertex_ids[triangle[0] as usize],
                    vertex_ids[triangle[1] as usize],
                    vertex_ids[triangle[2] as usize],
                ];
                if ids[0] == ids[1] || ids[1] == ids[2] || ids[0] == ids[2] {
                    if strict {
                        return Err(Error::invalid_input(format!(
                            "b3d: mesh `{base_label}` has a degenerate triangle"
                        )));
                    }
                    stats.2 += 1;
                    continue;
                }
                let face = mesh
                    .add_face(&ids)
                    .map_err(|error| Error::invalid_input(format!("b3d: mesh `{base_label}`: {}", error.message)))?;
                mesh.set_material(face, slot)?;
                for (corner, source) in triangle.iter().enumerate() {
                    if has_uvs {
                        let uv = mesh_data.vertices[*source as usize].uv.unwrap_or([0.0, 0.0]);
                        // Blitz3D texture coordinates use a top-left origin; convert to V-up.
                        corner_uvs.push(CornerUv { face, corner: corner as u32, uv: [uv[0], 1.0 - uv[1]] });
                    }
                    if keep_normals {
                        let normal = normals[*source as usize].unwrap_or([0.0, 1.0, 0.0]);
                        corner_normals.push(CornerNormal { face, corner: corner as u32, normal });
                    }
                }
                stats.0 += 1;
            }
        }
        if mesh.face_count() == 0 {
            report
                .warnings
                .push(format!("b3d: mesh `{base_label}` has no renderable triangles and was skipped"));
            continue;
        }
        if !corner_uvs.is_empty() {
            mesh.set_corner_uvs(&corner_uvs)?;
        }
        if !corner_normals.is_empty() {
            mesh.set_corner_normals(&corner_normals)?;
        }
        stats.1 += corner_uvs.len();
        let definition_name = dedupe_name(&base_label, used_definitions);
        used_definitions.insert(definition_name.clone());
        let object_name = dedupe_name(&base_label, used_objects);
        used_objects.insert(object_name.clone());
        let definition = document.add_definition(&definition_name, mesh)?;
        document.add_object(&object_name, definition, Affine3::IDENTITY)?;
    }
    for child in &node.children {
        convert_node(
            child,
            world,
            file,
            resources,
            strict,
            document,
            report,
            material_cache,
            used_definitions,
            used_objects,
            stats,
        )?;
    }
    Ok(())
}

fn b3d_to_document(
    file: &B3dFile,
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
) -> Result<(MeshDocument, ImportReport), Error> {
    let mut report = ImportReport::default();
    report.warnings = file.warnings.clone();
    let mut document = MeshDocument::new();
    let mut material_cache: BTreeMap<Option<usize>, u16> = BTreeMap::new();
    let mut used_definitions = BTreeSet::new();
    let mut used_objects = BTreeSet::new();
    let mut stats = (0usize, 0usize, 0usize); // faces, uv corners, skipped triangles
    for node in &file.nodes {
        convert_node(
            node,
            Transform::identity(),
            file,
            resources,
            strict,
            &mut document,
            &mut report,
            &mut material_cache,
            &mut used_definitions,
            &mut used_objects,
            &mut stats,
        )?;
    }
    if document.objects().is_empty() {
        return Err(Error::invalid_input("b3d: model has no renderable meshes"));
    }
    if stats.2 > 0 {
        report
            .warnings
            .push(format!("b3d: skipped {} degenerate triangle(s)", stats.2));
    }
    report.definitions = document.definitions().len();
    report.objects = document.objects().len();
    report.materials = document.materials().len();
    report.vertices = document.definitions().iter().map(|entry| entry.mesh.vertices().count()).sum();
    report.faces = stats.0;
    report.uv_corners = stats.1;
    report.textures = document.textures().len();
    Ok((document, report))
}

/// Imports one Blitz3D `.b3d` model's static bind pose into a fresh project.
pub(crate) fn import_b3d_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    resource_root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let map = crate::static_util::resource_map(resource_root, resources);
    let file = parse_b3d(bytes)?;
    b3d_to_document(&file, &map, strict)
}