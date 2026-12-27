//! RenderWare binary stream (`DFF`) static clump reader.
//!
//! Reads the `0x0010` clump chunk, its frame hierarchy with named frames,
//! geometry list (`0x000F`), material list (`0x0008`), texture references and
//! atomic links (`0x0014`). Geometry morph-target 0 supplies vertices; optional
//! texcoord sets, prelit colours, material colours/texture names and the
//! `BinMesh` extension split table are read. Each atomic becomes one static
//! object whose vertices are baked through the composed frame transforms.
//! Triangles keep RenderWare's stored order with reversed winding for the
//! document's CCW convention and texture V is flipped from top-left to V-up.
//! Later morph targets, vertex normals, skin/night-colour plugins, lights,
//! cameras, UV animation and material FX plugins are not mapped.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use geometry::Affine3;
use media_mesh::{CornerUv, ImportReport, Mesh, MeshDocument};
use media_types::Error;

use crate::static_util::{
    StaticMaterialSpec, add_static_material, dedupe_name, find_resource, resolve_texture_png,
    srgb_rgba_to_linear,
};

const RW_STRUCT: u32 = 0x0001;
const RW_STRING: u32 = 0x0002;
const RW_EXTENSION: u32 = 0x0003;
const RW_TEXTURE: u32 = 0x0006;
const RW_MATERIAL: u32 = 0x0007;
const RW_MATERIAL_LIST: u32 = 0x0008;
const RW_FRAME_LIST: u32 = 0x000E;
const RW_GEOMETRY: u32 = 0x000F;
const RW_CLUMP: u32 = 0x0010;
const RW_ATOMIC: u32 = 0x0014;
const RW_GEOMETRY_LIST: u32 = 0x001A;
const RW_FRAME_NAME: u32 = 0x0253F2FE;
const RW_BIN_MESH: u32 = 0x050E;

const GEO_TEXTURED: u16 = 0x04;
const GEO_PRELIT: u16 = 0x08;
const GEO_TEXTURED2: u16 = 0x80;

struct Chunk<'a> {
    id: u32,
    version: u32,
    data: &'a [u8],
}

fn read_chunks<'a>(data: &'a [u8], what: &str) -> Result<Vec<Chunk<'a>>, Error> {
    let mut chunks = Vec::new();
    let mut pos = 0usize;
    while pos + 12 <= data.len() {
        let id = u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]);
        let size = u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]]) as usize;
        let version = u32::from_le_bytes([data[pos + 8], data[pos + 9], data[pos + 10], data[pos + 11]]);
        let start = pos + 12;
        let end = start
            .checked_add(size)
            .ok_or_else(|| Error::invalid_input(format!("dff: {what} chunk size overflow")))?;
        if end > data.len() {
            return Err(Error::invalid_input(format!(
                "dff: {what} chunk 0x{id:08x} ends at {end}, beyond {} bytes",
                data.len()
            )));
        }
        chunks.push(Chunk { id, version, data: &data[start..end] });
        pos = end;
    }
    if pos < data.len() {
        return Err(Error::invalid_input(format!(
            "dff: {what} has {} trailing byte(s) after the last chunk",
            data.len() - pos
        )));
    }
    Ok(chunks)
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn take(&mut self, count: usize, what: &str) -> Result<&'a [u8], Error> {
        let end = self
            .pos
            .checked_add(count)
            .ok_or_else(|| Error::invalid_input(format!("dff: {what} offset overflow")))?;
        let slice = self
            .data
            .get(self.pos..end)
            .ok_or_else(|| Error::invalid_input(format!("dff: {what} is truncated")))?;
        self.pos = end;
        Ok(slice)
    }

    fn u8(&mut self, what: &str) -> Result<u8, Error> {
        Ok(self.take(1, what)?[0])
    }

    fn u16(&mut self, what: &str) -> Result<u16, Error> {
        let slice = self.take(2, what)?;
        Ok(u16::from_le_bytes([slice[0], slice[1]]))
    }

    fn u32(&mut self, what: &str) -> Result<u32, Error> {
        let slice = self.take(4, what)?;
        Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
    }

    fn i32(&mut self, what: &str) -> Result<i32, Error> {
        Ok(self.u32(what)? as i32)
    }

    fn f32(&mut self, what: &str) -> Result<f32, Error> {
        let slice = self.take(4, what)?;
        let value = f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]);
        if !value.is_finite() {
            return Err(Error::invalid_input(format!("dff: {what} is not finite")));
        }
        Ok(value)
    }
}

fn rw_version_raw(version: u32) -> u32 {
    if version & 0xFFFF_0000 != 0 {
        let packed = (version >> 16) & 0xFFFF;
        let major = ((packed >> 14) & 0x03) + 3;
        let minor = (packed >> 10) & 0x0F;
        let revision = (packed >> 2) & 0xFF;
        let sub = packed & 0x03;
        (major << 16) | (minor << 12) | (revision << 4) | sub
    } else {
        let major = 3u32;
        let minor = version >> 8;
        let revision = version & 0xFF;
        (major << 16) | (minor << 12) | (revision << 4)
    }
}

fn c_string(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_string()
}

fn count(value: u32, what: &str) -> Result<usize, Error> {
    let value = value as usize;
    if value > 4_000_000 {
        return Err(Error::invalid_input(format!("dff: {what} count {value} is out of range")));
    }
    Ok(value)
}

#[derive(Clone, Copy)]
struct Basis([[f32; 3]; 3]);

impl Basis {
    fn identity() -> Self {
        Self([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]])
    }

    fn apply(&self, v: [f32; 3]) -> [f32; 3] {
        [
            self.0[0][0] * v[0] + self.0[1][0] * v[1] + self.0[2][0] * v[2],
            self.0[0][1] * v[0] + self.0[1][1] * v[1] + self.0[2][1] * v[2],
            self.0[0][2] * v[0] + self.0[1][2] * v[1] + self.0[2][2] * v[2],
        ]
    }

    fn compose(&self, other: &Basis) -> Basis {
        Basis([self.apply(other.0[0]), self.apply(other.0[1]), self.apply(other.0[2])])
    }
}

fn add3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

struct Frame {
    basis: Basis,
    position: [f32; 3],
    parent: Option<usize>,
    name: String,
}

#[derive(Clone, Copy)]
struct WorldTransform {
    basis: Basis,
    position: [f32; 3],
}

struct Material {
    color: [u8; 4],
    texture_name: String,
}

struct BinSplit {
    material: usize,
    indices: Vec<u32>,
}

struct Geometry {
    positions: Vec<[f32; 3]>,
    uv: Option<Vec<[f32; 2]>>,
    uv_sets: usize,
    triangles: Vec<[u16; 4]>,
    materials: Vec<Material>,
    bin_flags: u32,
    bin_splits: Vec<BinSplit>,
    morph_targets: usize,
}

struct Atomic {
    frame: usize,
    geometry: usize,
}

fn child_by_id<'a>(chunks: &'a [Chunk<'a>], id: u32, what: &str) -> Result<&'a Chunk<'a>, Error> {
    chunks
        .iter()
        .find(|chunk| chunk.id == id)
        .ok_or_else(|| Error::invalid_input(format!("dff: {what} is missing chunk 0x{id:08x}")))
}

fn parse_frame_list(data: &[u8]) -> Result<Vec<Frame>, Error> {
    let chunks = read_chunks(data, "frame list")?;
    let struct_chunk = child_by_id(&chunks, RW_STRUCT, "frame list")?;
    let mut cursor = Cursor::new(struct_chunk.data);
    let num_frames = count(cursor.u32("frame count")?, "frame")?;
    let mut frames = Vec::with_capacity(num_frames);
    for index in 0..num_frames {
        let what = format!("frame {index}");
        let mut rows = [[0.0f32; 3]; 3];
        for row in &mut rows {
            *row = [cursor.f32(&what)?, cursor.f32(&what)?, cursor.f32(&what)?];
        }
        let position = [cursor.f32(&what)?, cursor.f32(&what)?, cursor.f32(&what)?];
        let parent_raw = cursor.i32(&what)?;
        let _flags = cursor.u32(&what)?;
        let parent = if parent_raw < 0 {
            None
        } else if (parent_raw as usize) < num_frames {
            Some(parent_raw as usize)
        } else {
            return Err(Error::invalid_input(format!(
                "dff: frame {index} parent {parent_raw} is outside {num_frames} frame(s)"
            )));
        };
        frames.push(Frame {
            basis: Basis(rows),
            position,
            parent,
            name: String::new(),
        });
    }
    let mut extension_index = 0usize;
    for chunk in chunks.iter().filter(|chunk| chunk.id == RW_EXTENSION) {
        if extension_index >= frames.len() {
            break;
        }
        for plugin in read_chunks(chunk.data, "frame extension")? {
            if plugin.id == RW_FRAME_NAME {
                frames[extension_index].name = c_string(plugin.data);
            }
        }
        extension_index += 1;
    }
    Ok(frames)
}

fn parse_texture_ref(data: &[u8]) -> Result<String, Error> {
    let chunks = read_chunks(data, "texture")?;
    let struct_chunk = child_by_id(&chunks, RW_STRUCT, "texture")?;
    let mut cursor = Cursor::new(struct_chunk.data);
    let _filter = cursor.u16("texture filter")?;
    let _unknown = cursor.u16("texture unknown")?;
    let mut name = String::new();
    for chunk in &chunks {
        if chunk.id == RW_STRING && name.is_empty() {
            name = c_string(chunk.data);
        }
    }
    Ok(name)
}

fn parse_material(data: &[u8]) -> Result<Material, Error> {
    let chunks = read_chunks(data, "material")?;
    let struct_chunk = child_by_id(&chunks, RW_STRUCT, "material")?;
    let mut cursor = Cursor::new(struct_chunk.data);
    let _flags = cursor.u32("material flags")?;
    let color = [cursor.u8("material red")?, cursor.u8("material green")?, cursor.u8("material blue")?, cursor.u8("material alpha")?];
    let _unused = cursor.u32("material unused")?;
    let _textured = cursor.u32("material textured flag")?;
    let _ambient = cursor.f32("material ambient")?;
    let _specular = cursor.f32("material specular")?;
    let _diffuse = cursor.f32("material diffuse")?;
    let mut texture_name = String::new();
    if let Some(texture) = chunks.iter().find(|chunk| chunk.id == RW_TEXTURE) {
        texture_name = parse_texture_ref(texture.data)?;
    }
    Ok(Material { color, texture_name })
}

fn parse_material_list(data: &[u8]) -> Result<Vec<Material>, Error> {
    let chunks = read_chunks(data, "material list")?;
    let struct_chunk = child_by_id(&chunks, RW_STRUCT, "material list")?;
    let mut cursor = Cursor::new(struct_chunk.data);
    let num_materials = count(cursor.u32("material count")?, "material")?;
    for index in 0..num_materials {
        let _index = cursor.i32(&format!("material index {index}"))?;
    }
    let mut materials = Vec::with_capacity(num_materials);
    for chunk in chunks.iter().filter(|chunk| chunk.id == RW_MATERIAL) {
        materials.push(parse_material(chunk.data)?);
    }
    Ok(materials)
}

fn parse_bin_mesh(data: &[u8], num_vertices: usize) -> Result<(u32, Vec<BinSplit>), Error> {
    let mut cursor = Cursor::new(data);
    let flags = cursor.u32("binmesh flags")?;
    let num_meshes = count(cursor.u32("binmesh split count")?, "binmesh split")?;
    let _total_indices = cursor.u32("binmesh total indices")?;
    let mut splits = Vec::with_capacity(num_meshes);
    for split_index in 0..num_meshes {
        let num_indices = count(cursor.u32("binmesh index count")?, "binmesh index")?;
        let material = cursor.u32("binmesh material")? as usize;
        let mut indices = Vec::with_capacity(num_indices);
        for index in 0..num_indices {
            let value = cursor.u32(&format!("binmesh split {split_index} index {index}"))?;
            if value as usize >= num_vertices {
                return Err(Error::invalid_input(format!(
                    "dff: binmesh split {split_index} references vertex {value} outside {num_vertices}"
                )));
            }
            indices.push(value);
        }
        splits.push(BinSplit { material, indices });
    }
    Ok((flags, splits))
}

fn parse_geometry(chunk: &Chunk<'_>) -> Result<Geometry, Error> {
    let chunks = read_chunks(chunk.data, "geometry")?;
    let struct_chunk = child_by_id(&chunks, RW_STRUCT, "geometry")?;
    let mut cursor = Cursor::new(struct_chunk.data);
    let flags = cursor.u16("geometry flags")?;
    let declared_uv_sets = cursor.u8("geometry uv set count")? as usize;
    let native = cursor.u8("geometry native flags")?;
    if native != 0 {
        return Err(Error::invalid_input("dff: native platform geometry is not supported"));
    }
    let num_triangles = count(cursor.u32("geometry triangle count")?, "triangle")?;
    let num_vertices = count(cursor.u32("geometry vertex count")?, "vertex")?;
    let num_morph_targets = count(cursor.u32("geometry morph target count")?, "morph target")?;
    if num_vertices == 0 || num_triangles == 0 || num_morph_targets == 0 {
        return Err(Error::invalid_input("dff: geometry has no vertices, triangles or morph targets"));
    }
    if rw_version_raw(chunk.version) < 0x34000 {
        let _ambient = cursor.f32("geometry ambient")?;
        let _specular = cursor.f32("geometry specular")?;
        let _diffuse = cursor.f32("geometry diffuse")?;
    }
    let mut num_uv_sets = declared_uv_sets;
    if num_uv_sets == 0 {
        if flags & GEO_TEXTURED2 != 0 {
            num_uv_sets = 2;
        } else if flags & GEO_TEXTURED != 0 {
            num_uv_sets = 1;
        }
    }
    if flags & GEO_PRELIT != 0 {
        cursor.take(num_vertices.checked_mul(4).ok_or_else(|| Error::invalid_input("dff: prelit table overflow"))?, "prelit colours")?;
    }
    let mut uv = None;
    for set in 0..num_uv_sets {
        let mut values = Vec::with_capacity(num_vertices);
        for index in 0..num_vertices {
            let what = format!("geometry uv set {set} vertex {index}");
            values.push([cursor.f32(&what)?, cursor.f32(&what)?]);
        }
        if uv.is_none() {
            uv = Some(values);
        }
    }
    let mut triangles = Vec::with_capacity(num_triangles);
    for index in 0..num_triangles {
        let what = format!("geometry triangle {index}");
        // RenderWare stores (v2, v1, matIndex, v3); the logical triangle is (v1, v2, v3).
        let v2 = cursor.u16(&what)?;
        let v1 = cursor.u16(&what)?;
        let material = cursor.u16(&what)?;
        let v3 = cursor.u16(&what)?;
        if [v1, v2, v3].iter().any(|value| *value as usize >= num_vertices) {
            return Err(Error::invalid_input(format!(
                "dff: {what} references a vertex outside {num_vertices}"
            )));
        }
        triangles.push([v1, v2, v3, material]);
    }
    let mut positions: Option<Vec<[f32; 3]>> = None;
    for target in 0..num_morph_targets {
        let _cx = cursor.f32("morph sphere")?;
        let _cy = cursor.f32("morph sphere")?;
        let _cz = cursor.f32("morph sphere")?;
        let _radius = cursor.f32("morph sphere")?;
        let has_positions = cursor.u32("morph has positions")?;
        let has_normals = cursor.u32("morph has normals")?;
        if has_positions != 0 {
            let mut values = Vec::with_capacity(num_vertices);
            for index in 0..num_vertices {
                let what = format!("morph target {target} vertex {index}");
                values.push([cursor.f32(&what)?, cursor.f32(&what)?, cursor.f32(&what)?]);
            }
            if positions.is_none() {
                positions = Some(values);
            }
        }
        if has_normals != 0 {
            cursor.take(
                num_vertices.checked_mul(12).ok_or_else(|| Error::invalid_input("dff: morph normal table overflow"))?,
                "morph normals",
            )?;
        }
    }
    let positions = positions.ok_or_else(|| Error::invalid_input("dff: geometry morph targets contain no vertex positions"))?;
    let mut materials = Vec::new();
    let mut bin_flags = 0u32;
    let mut bin_splits = Vec::new();
    for child in &chunks {
        match child.id {
            RW_MATERIAL_LIST => materials = parse_material_list(child.data)?,
            RW_EXTENSION => {
                for plugin in read_chunks(child.data, "geometry extension")? {
                    if plugin.id == RW_BIN_MESH {
                        let (flags, splits) = parse_bin_mesh(plugin.data, num_vertices)?;
                        bin_flags = flags;
                        bin_splits = splits;
                    }
                }
            }
            _ => {}
        }
    }
    for triangle in &triangles {
        if triangle[3] as usize >= materials.len().max(1) {
            return Err(Error::invalid_input(format!(
                "dff: triangle references material index {} but the material list has {} entries",
                triangle[3],
                materials.len()
            )));
        }
    }
    for split in &bin_splits {
        if split.material >= materials.len() {
            return Err(Error::invalid_input(format!(
                "dff: binmesh split references material index {} but the material list has {} entries",
                split.material,
                materials.len()
            )));
        }
    }
    Ok(Geometry {
        positions,
        uv,
        uv_sets: num_uv_sets,
        triangles,
        materials,
        bin_flags,
        bin_splits,
        morph_targets: num_morph_targets,
    })
}

fn parse_geometry_list(data: &[u8]) -> Result<Vec<Geometry>, Error> {
    let chunks = read_chunks(data, "geometry list")?;
    let struct_chunk = child_by_id(&chunks, RW_STRUCT, "geometry list")?;
    let mut cursor = Cursor::new(struct_chunk.data);
    let num_geometries = count(cursor.u32("geometry count")?, "geometry")?;
    let mut geometries = Vec::with_capacity(num_geometries);
    for chunk in chunks.iter().filter(|chunk| chunk.id == RW_GEOMETRY) {
        geometries.push(parse_geometry(chunk)?);
    }
    if geometries.len() != num_geometries {
        return Err(Error::invalid_input(format!(
            "dff: geometry list declares {num_geometries} geometries but contains {}",
            geometries.len()
        )));
    }
    Ok(geometries)
}

fn parse_atomic(data: &[u8]) -> Result<Atomic, Error> {
    let chunks = read_chunks(data, "atomic")?;
    let struct_chunk = child_by_id(&chunks, RW_STRUCT, "atomic")?;
    let mut cursor = Cursor::new(struct_chunk.data);
    let frame = cursor.u32("atomic frame index")? as usize;
    let geometry = cursor.u32("atomic geometry index")? as usize;
    let _flags = cursor.u32("atomic flags")?;
    let _unused = cursor.u32("atomic unused")?;
    Ok(Atomic { frame, geometry })
}

struct ParsedClump {
    frames: Vec<Frame>,
    geometries: Vec<Geometry>,
    atomics: Vec<Atomic>,
}

fn parse_clump(data: &[u8]) -> Result<ParsedClump, Error> {
    let chunks = read_chunks(data, "clump")?;
    let struct_chunk = child_by_id(&chunks, RW_STRUCT, "clump")?;
    let mut cursor = Cursor::new(struct_chunk.data);
    let _num_atomics = cursor.u32("clump atomic count")?;
    if cursor.remaining() >= 8 {
        let _num_lights = cursor.u32("clump light count")?;
        let _num_cameras = cursor.u32("clump camera count")?;
    }
    let frames = match chunks.iter().find(|chunk| chunk.id == RW_FRAME_LIST) {
        Some(chunk) => parse_frame_list(chunk.data)?,
        None => Vec::new(),
    };
    let geometries = match chunks.iter().find(|chunk| chunk.id == RW_GEOMETRY_LIST) {
        Some(chunk) => parse_geometry_list(chunk.data)?,
        None => Vec::new(),
    };
    let mut atomics = Vec::new();
    for chunk in chunks.iter().filter(|chunk| chunk.id == RW_ATOMIC) {
        atomics.push(parse_atomic(chunk.data)?);
    }
    if atomics.is_empty() && !geometries.is_empty() {
        for geometry in 0..geometries.len() {
            atomics.push(Atomic { frame: 0, geometry });
        }
    }
    Ok(ParsedClump { frames, geometries, atomics })
}

fn compute_world(
    index: usize,
    frames: &[Frame],
    cache: &mut [Option<WorldTransform>],
    visiting: &mut [bool],
) -> Result<WorldTransform, Error> {
    if let Some(value) = cache[index] {
        return Ok(value);
    }
    if visiting[index] {
        return Err(Error::invalid_input(format!("dff: frame {index} introduces a parent cycle")));
    }
    visiting[index] = true;
    let frame = &frames[index];
    let local = WorldTransform { basis: frame.basis, position: frame.position };
    let world = if let Some(parent) = frame.parent {
        if parent >= frames.len() {
            return Err(Error::invalid_input(format!(
                "dff: frame {index} parent {parent} is outside {} frame(s)",
                frames.len()
            )));
        }
        let parent_world = compute_world(parent, frames, cache, visiting)?;
        WorldTransform {
            basis: parent_world.basis.compose(&local.basis),
            position: add3(parent_world.basis.apply(local.position), parent_world.position),
        }
    } else {
        local
    };
    visiting[index] = false;
    cache[index] = Some(world);
    Ok(world)
}

fn texture_candidate(raw: &str, resources: &BTreeMap<String, Vec<u8>>) -> Option<String> {
    let cleaned = raw.trim().trim_matches('\0').replace('\\', "/");
    if cleaned.is_empty() {
        return None;
    }
    let mut candidates = vec![cleaned.clone()];
    if !cleaned.rsplit('/').next().unwrap_or(&cleaned).contains('.') {
        for extension in ["png", "jpg", "jpeg", "tga", "bmp"] {
            candidates.push(format!("{cleaned}.{extension}"));
        }
    }
    candidates.into_iter().find(|candidate| find_resource(candidate, resources).is_some())
}

fn expand_split(split: &BinSplit, flags: u32) -> Result<Vec<[u32; 3]>, Error> {
    let mut triangles = Vec::new();
    if flags == 1 {
        for index in 0..split.indices.len().saturating_sub(2) {
            let a = split.indices[index];
            let b = split.indices[index + 1];
            let c = split.indices[index + 2];
            if a == b || b == c || a == c {
                continue;
            }
            if index % 2 == 1 {
                triangles.push([b, a, c]);
            } else {
                triangles.push([a, b, c]);
            }
        }
    } else {
        if split.indices.len() % 3 != 0 {
            return Err(Error::invalid_input(format!(
                "dff: binmesh split with {} indices is not a triangle list",
                split.indices.len()
            )));
        }
        for chunk in split.indices.chunks_exact(3) {
            triangles.push([chunk[0], chunk[1], chunk[2]]);
        }
    }
    Ok(triangles)
}

/// Imports one RenderWare binary `.dff` clump as static meshes into a fresh project.
pub(crate) fn import_dff_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    resource_root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    if bytes.len() < 12 {
        return Err(Error::invalid_input(format!(
            "dff: file is too small for a chunk header ({} bytes)",
            bytes.len()
        )));
    }
    let map = crate::static_util::resource_map(resource_root, resources);
    let top_chunks = read_chunks(bytes, "file")?;
    let clump = top_chunks
        .iter()
        .find(|chunk| chunk.id == RW_CLUMP)
        .ok_or_else(|| Error::invalid_input("dff: file contains no 0x0010 clump chunk"))?;
    if clump.version == 0 {
        return Err(Error::invalid_input("dff: clump chunk has no library version"));
    }
    let parsed = parse_clump(clump.data)?;
    if parsed.frames.is_empty() || parsed.geometries.is_empty() {
        return Err(Error::invalid_input("dff: clump has no frames or geometries"));
    }
    if parsed.atomics.is_empty() {
        return Err(Error::invalid_input("dff: clump has no atomic geometry references"));
    }
    let mut cache = vec![None; parsed.frames.len()];
    let mut visiting = vec![false; parsed.frames.len()];
    let mut worlds = Vec::with_capacity(parsed.frames.len());
    for index in 0..parsed.frames.len() {
        worlds.push(compute_world(index, &parsed.frames, &mut cache, &mut visiting)?);
    }

    let mut report = ImportReport::default();
    let mut document = MeshDocument::new();
    let mut used_definitions = BTreeSet::new();
    let mut used_objects = BTreeSet::new();
    let mut material_slots: BTreeMap<(usize, usize), u16> = BTreeMap::new();
    let mut emitted_faces = 0usize;
    let mut total_uvs = 0usize;
    let mut warned_multi_uv = false;
    let mut warned_multi_morph = false;

    for (atomic_index, atomic) in parsed.atomics.iter().enumerate() {
        let frame = parsed.frames.get(atomic.frame).ok_or_else(|| {
            Error::invalid_input(format!(
                "dff: atomic {atomic_index} references frame {} but the frame list has {} entries",
                atomic.frame,
                parsed.frames.len()
            ))
        })?;
        let geometry = parsed.geometries.get(atomic.geometry).ok_or_else(|| {
            Error::invalid_input(format!(
                "dff: atomic {atomic_index} references geometry {} but the geometry list has {} entries",
                atomic.geometry,
                parsed.geometries.len()
            ))
        })?;
        if geometry.materials.is_empty() {
            return Err(Error::invalid_input(format!(
                "dff: geometry {} referenced by atomic {atomic_index} has no materials",
                atomic.geometry
            )));
        }
        if geometry.morph_targets > 1 && !warned_multi_morph {
            report.warnings.push(format!(
                "dff: geometry {} declares {} morph targets; only the first was imported",
                atomic.geometry, geometry.morph_targets
            ));
            warned_multi_morph = true;
        }
        if geometry.uv_sets > 1 && !warned_multi_uv {
            report.warnings.push(format!(
                "dff: geometry {} declares {} texcoord sets; only the first was imported",
                atomic.geometry, geometry.uv_sets
            ));
            warned_multi_uv = true;
        }
        let world = worlds[atomic.frame];
        let mut mesh = Mesh::new();
        let mut vertex_ids = Vec::with_capacity(geometry.positions.len());
        for position in &geometry.positions {
            let transformed = add3(world.basis.apply(*position), world.position);
            if !transformed.iter().all(|value| value.is_finite()) {
                return Err(Error::invalid_input(format!(
                    "dff: geometry {} produces a non-finite transformed vertex",
                    atomic.geometry
                )));
            }
            vertex_ids.push(mesh.add_vertex(transformed));
        }

        // Resolve every material of this geometry once and build slots on demand.
        let mut geometry_triangles: Vec<([u32; 3], usize)> = Vec::new();
        if !geometry.bin_splits.is_empty() {
            for split in &geometry.bin_splits {
                for triangle in expand_split(split, geometry.bin_flags)? {
                    geometry_triangles.push((triangle, split.material));
                }
            }
        } else {
            for triangle in &geometry.triangles {
                geometry_triangles.push(([triangle[0] as u32, triangle[1] as u32, triangle[2] as u32], triangle[3] as usize));
            }
        }
        let mut corner_uvs = Vec::new();
        for (local_index, (triangle, material_index)) in geometry_triangles.iter().enumerate() {
            let slot = if let Some(slot) = material_slots.get(&(atomic.geometry, *material_index)) {
                *slot
            } else {
                let material = &geometry.materials[*material_index];
                let raw_texture = material.texture_name.trim().trim_matches('\0').to_string();
                let resolved = if raw_texture.is_empty() { None } else { texture_candidate(&raw_texture, &map) };
                if strict && !raw_texture.is_empty() {
                    if resolved.is_none() || resolve_texture_png(resolved.as_deref().unwrap_or(""), &map).is_none() {
                        return Err(Error::invalid_input(format!(
                            "dff: geometry {} material {} texture `{raw_texture}` could not be resolved or decoded",
                            atomic.geometry, material_index
                        )));
                    }
                }
                let label = if !raw_texture.is_empty() {
                    let base = raw_texture.rsplit('/').next().unwrap_or(&raw_texture);
                    let stem = base.rsplit_once('.').map(|(head, _)| head).unwrap_or(base);
                    format!("dff_{}", if stem.is_empty() { "material" } else { stem })
                } else {
                    format!("dff_geom{}_mat{}", atomic.geometry, material_index)
                };
                let base_linear = srgb_rgba_to_linear(
                    [material.color[0] as f32 / 255.0, material.color[1] as f32 / 255.0, material.color[2] as f32 / 255.0],
                    material.color[3] as f32 / 255.0,
                );
                let slot = add_static_material(
                    &mut document,
                    &mut report,
                    &map,
                    &StaticMaterialSpec {
                        name: &label,
                        base_linear,
                        roughness: 0.75,
                        double_sided: true,
                        texture_uri: if raw_texture.is_empty() { None } else { Some(resolved.as_deref().unwrap_or(raw_texture.as_str())) },
                    },
                )?;
                material_slots.insert((atomic.geometry, *material_index), slot);
                slot
            };
            let ids = [
                vertex_ids[triangle[0] as usize],
                vertex_ids[triangle[1] as usize],
                vertex_ids[triangle[2] as usize],
            ];
            if ids[0] == ids[1] || ids[1] == ids[2] || ids[0] == ids[2] {
                if strict {
                    return Err(Error::invalid_input(format!(
                        "dff: geometry {} triangle {local_index} is degenerate",
                        atomic.geometry
                    )));
                }
                continue;
            }
            // Reverse winding to match the document's CCW convention.
            let face = mesh
                .add_face(&[ids[0], ids[2], ids[1]])
                .map_err(|error| Error::invalid_input(format!("dff: geometry {}: {}", atomic.geometry, error.message)))?;
            mesh.set_material(face, slot)?;
            if let Some(uv) = &geometry.uv {
                let order = [triangle[0] as usize, triangle[2] as usize, triangle[1] as usize];
                for (corner, source) in order.into_iter().enumerate() {
                    let uv_value = uv[source.min(uv.len().saturating_sub(1))];
                    corner_uvs.push(CornerUv { face, corner: corner as u32, uv: [uv_value[0], 1.0 - uv_value[1]] });
                }
            }
            emitted_faces += 1;
        }
        if mesh.face_count() == 0 {
            report.warnings.push(format!(
                "dff: atomic {atomic_index} on frame `{}` has no renderable triangles and was skipped",
                frame.name
            ));
            continue;
        }
        if !corner_uvs.is_empty() {
            mesh.set_corner_uvs(&corner_uvs)?;
            total_uvs += corner_uvs.len();
        }
        let base_name = if frame.name.trim().is_empty() {
            format!("dff_atomic_{}", atomic_index + 1)
        } else {
            frame.name.trim().to_string()
        };
        let definition_name = dedupe_name(&base_name, &used_definitions);
        used_definitions.insert(definition_name.clone());
        let object_name = dedupe_name(&base_name, &used_objects);
        used_objects.insert(object_name.clone());
        let definition = document.add_definition(&definition_name, mesh)?;
        document.add_object(&object_name, definition, Affine3::IDENTITY)?;
    }
    if document.objects().is_empty() {
        return Err(Error::invalid_input("dff: clump has no renderable atomic geometry"));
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