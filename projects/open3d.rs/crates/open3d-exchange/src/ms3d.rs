//! Native Milkshape 3D (`.ms3d`, version 4) binary model reader.
//!
//! Reads the binary vertex, triangle, group and material records. Triangles keep
//! their authored smooth/per-corner normals and per-corner S/T coordinates
//! (MS3D uses a V-up texture origin, matching the document convention), groups
//! become separate editable objects and each group's material slot preserves
//! the diffuse colour, shininess-derived roughness, transparency and texture.
//! Skeleton joints and keyframe tracks are detected and reported as unmapped;
//! the static rest-pose geometry is imported unchanged.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use geometry::Affine3;
use media_mesh::{CornerNormal, CornerUv, ImportReport, Mesh, MeshDocument, VertexId};
use media_types::Error;

use crate::static_util::{
    StaticMaterialSpec, add_static_material, dedupe_name, find_resource, resource_map, srgb_rgba_to_linear,
};

const MAGIC: &[u8; 10] = b"MS3D000000";

struct Ms3dVertex {
    position: [f32; 3],
    bone: i8,
}

struct Ms3dTriangle {
    flags: u16,
    indices: [u16; 3],
    normals: [[f32; 3]; 3],
    s: [f32; 3],
    t: [f32; 3],
}

struct Ms3dGroup {
    flags: u8,
    name: String,
    triangle_indices: Vec<u16>,
    material_index: i8,
}

struct Ms3dMaterial {
    name: String,
    diffuse: [f32; 4],
    shininess: f32,
    transparency: f32,
    texture: String,
    alphamap: String,
}

#[derive(Default)]
struct Ms3dWarningCounts {
    hidden_triangles: usize,
    duplicate_triangles: usize,
    degenerate_triangles: usize,
    invalid_normals: usize,
    invalid_uvs: usize,
    skipped_materials: usize,
    skipped_groups: usize,
    alphamap_materials: usize,
}

struct Ms3dFile {
    vertices: Vec<Ms3dVertex>,
    triangles: Vec<Ms3dTriangle>,
    groups: Vec<Ms3dGroup>,
    materials: Vec<Ms3dMaterial>,
    animation: Option<(f32, i32, u16)>,
}

struct BinaryReader<'a> {
    bytes: &'a [u8],
    cursor: usize,
}

impl<'a> BinaryReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, cursor: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.cursor)
    }

    fn take(&mut self, count: usize, context: &str) -> Result<&'a [u8], Error> {
        if self.remaining() < count {
            return Err(Error::invalid_input(format!(
                "ms3d: truncated file while reading {context} at byte {} (needs {count} bytes, has {})",
                self.cursor,
                self.remaining()
            )));
        }
        let slice = &self.bytes[self.cursor..self.cursor + count];
        self.cursor += count;
        Ok(slice)
    }

    fn u8(&mut self, context: &str) -> Result<u8, Error> {
        Ok(self.take(1, context)?[0])
    }

    fn i8(&mut self, context: &str) -> Result<i8, Error> {
        Ok(self.take(1, context)?[0] as i8)
    }

    fn u16(&mut self, context: &str) -> Result<u16, Error> {
        let bytes = self.take(2, context)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    fn i32(&mut self, context: &str) -> Result<i32, Error> {
        let bytes = self.take(4, context)?;
        Ok(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn f32(&mut self, context: &str) -> Result<f32, Error> {
        let bytes = self.take(4, context)?;
        let value = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if !value.is_finite() {
            return Err(Error::invalid_input(format!("ms3d: {context} is not a finite number")));
        }
        Ok(value)
    }

    fn fixed_string(&mut self, length: usize, context: &str) -> Result<String, Error> {
        let bytes = self.take(length, context)?;
        let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len());
        Ok(String::from_utf8_lossy(&bytes[..end]).trim().to_string())
    }
}

/// Imports one MS3D v4 model into an editable static document.
pub(crate) fn import_ms3d_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let file = parse_ms3d(bytes)?;
    let map = resource_map(root, resources);
    build_ms3d_document(file, &map, strict)
}

fn parse_ms3d(bytes: &[u8]) -> Result<Ms3dFile, Error> {
    let mut reader = BinaryReader::new(bytes);
    let magic = reader.take(10, "header magic")?;
    if magic != MAGIC {
        return Err(Error::invalid_input("ms3d: expected `MS3D000000` header magic"));
    }
    let version = reader.i32("version")?;
    if version != 4 {
        return Err(Error::invalid_input(format!(
            "ms3d: unsupported version {version}; this reader accepts MS3D version 4"
        )));
    }

    let vertex_count = reader.u16("vertex count")? as usize;
    let mut vertices = Vec::with_capacity(vertex_count);
    for index in 0..vertex_count {
        let _flags = reader.u8(&format!("vertex {index} flags"))?;
        let position = [
            reader.f32(&format!("vertex {index} x"))?,
            reader.f32(&format!("vertex {index} y"))?,
            reader.f32(&format!("vertex {index} z"))?,
        ];
        let bone = reader.i8(&format!("vertex {index} bone"))?;
        let _reference_count = reader.u8(&format!("vertex {index} reference count"))?;
        vertices.push(Ms3dVertex { position, bone });
    }

    let triangle_count = reader.u16("triangle count")? as usize;
    let mut triangles = Vec::with_capacity(triangle_count);
    for index in 0..triangle_count {
        let context = format!("triangle {index}");
        let flags = reader.u16(&format!("{context} flags"))?;
        let indices = [
            reader.u16(&format!("{context} vertex 0"))?,
            reader.u16(&format!("{context} vertex 1"))?,
            reader.u16(&format!("{context} vertex 2"))?,
        ];
        for (corner, vertex) in indices.iter().enumerate() {
            if *vertex as usize >= vertex_count {
                return Err(Error::invalid_input(format!(
                    "ms3d: {context} corner {corner} references vertex {vertex} but only {vertex_count} vertices exist"
                )));
            }
        }
        let mut normals = [[0.0f32; 3]; 3];
        for (corner, normal) in normals.iter_mut().enumerate() {
            *normal = [
                reader.f32(&format!("{context} normal {corner} x"))?,
                reader.f32(&format!("{context} normal {corner} y"))?,
                reader.f32(&format!("{context} normal {corner} z"))?,
            ];
        }
        let mut s = [0.0f32; 3];
        let mut t = [0.0f32; 3];
        for corner in 0..3 {
            s[corner] = reader.f32(&format!("{context} s {corner}"))?;
        }
        for corner in 0..3 {
            t[corner] = reader.f32(&format!("{context} t {corner}"))?;
        }
        let _smoothing_group = reader.u8(&format!("{context} smoothing group"))?;
        let _group_index = reader.u8(&format!("{context} group index"))?;
        triangles.push(Ms3dTriangle { flags, indices, normals, s, t });
    }

    let group_count = reader.u16("group count")? as usize;
    let mut groups = Vec::with_capacity(group_count);
    for index in 0..group_count {
        let context = format!("group {index}");
        let flags = reader.u8(&format!("{context} flags"))?;
        let name = reader.fixed_string(32, &format!("{context} name"))?;
        let member_count = reader.u16(&format!("{context} triangle count"))? as usize;
        let mut triangle_indices = Vec::with_capacity(member_count);
        for member in 0..member_count {
            let triangle = reader.u16(&format!("{context} triangle index {member}"))?;
            if triangle as usize >= triangle_count {
                return Err(Error::invalid_input(format!(
                    "ms3d: {context} references triangle {triangle} but only {triangle_count} triangles exist"
                )));
            }
            triangle_indices.push(triangle);
        }
        let material_index = reader.i8(&format!("{context} material index"))?;
        groups.push(Ms3dGroup { flags, name, triangle_indices, material_index });
    }

    let material_count = reader.u16("material count")? as usize;
    let mut materials = Vec::with_capacity(material_count);
    for index in 0..material_count {
        let context = format!("material {index}");
        let name = reader.fixed_string(32, &format!("{context} name"))?;
        let mut read_rgba = |label: &str| -> Result<[f32; 4], Error> {
            Ok([
                reader.f32(&format!("{context} {label} 0"))?,
                reader.f32(&format!("{context} {label} 1"))?,
                reader.f32(&format!("{context} {label} 2"))?,
                reader.f32(&format!("{context} {label} 3"))?,
            ])
        };
        let _ambient = read_rgba("ambient")?;
        let diffuse = read_rgba("diffuse")?;
        let _specular = read_rgba("specular")?;
        let _emissive = read_rgba("emissive")?;
        let shininess = reader.f32(&format!("{context} shininess"))?;
        let transparency = reader.f32(&format!("{context} transparency"))?;
        let _mode = reader.u8(&format!("{context} mode"))?;
        let texture = reader.fixed_string(128, &format!("{context} texture"))?;
        let alphamap = reader.fixed_string(128, &format!("{context} alphamap"))?;
        materials.push(Ms3dMaterial { name, diffuse, shininess, transparency, texture, alphamap });
    }

    let animation = if reader.remaining() >= 14 {
        let fps = reader.f32("animation fps")?;
        let _current_time = reader.f32("animation current time")?;
        let total_frames = reader.i32("animation total frames")?;
        let joint_count = reader.u16("joint count")?;
        if joint_count > 0 || total_frames > 0 {
            Some((fps, total_frames, joint_count))
        } else {
            None
        }
    } else {
        None
    };

    if vertices.is_empty() || triangles.is_empty() {
        return Err(Error::invalid_input("ms3d: model has no vertices or triangles"));
    }
    Ok(Ms3dFile { vertices, triangles, groups, materials, animation })
}

fn valid_normal(normal: [f32; 3]) -> Option<[f32; 3]> {
    let length = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
    if length > 1.0e-8 && length.is_finite() {
        Some([normal[0] / length, normal[1] / length, normal[2] / length])
    } else {
        None
    }
}

fn build_ms3d_document(
    file: Ms3dFile,
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
) -> Result<(MeshDocument, ImportReport), Error> {
    let Ms3dFile { vertices, triangles, groups, materials, animation } = file;
    let mut report = ImportReport::default();
    let mut counts = Ms3dWarningCounts::default();
    let mut document = MeshDocument::new();

    if let Some((fps, total_frames, joint_count)) = animation {
        if joint_count > 0 || total_frames > 1 {
            report.warnings.push(format!(
                "ms3d: skeleton and animation tracks are not mapped; static rest mesh imported ({joint_count} joint(s), {total_frames} frame(s) at {} fps)",
                if fps.is_finite() { fps } else { 0.0 }
            ));
        }
    }
    let bone_bound = vertices.iter().filter(|vertex| vertex.bone >= 0).count();
    if bone_bound > 0 && animation.is_none() {
        report.warnings.push(format!("ms3d: {bone_bound} vertex/vertices carry joint bindings; static rest positions imported"));
    }

    let mut material_slots: Vec<u16> = Vec::with_capacity(materials.len());
    for (index, material) in materials.iter().enumerate() {
        if !material.alphamap.trim().trim_matches('\0').is_empty() {
            counts.alphamap_materials += 1;
        }
        let texture = material.texture.trim().trim_matches('\0').to_string();
        if strict && !texture.is_empty() && find_resource(&texture, resources).is_none() {
            return Err(Error::invalid_input(format!(
                "ms3d: material `{}` texture `{texture}` could not be resolved",
                if material.name.trim().is_empty() { format!("material_{index}") } else { material.name.clone() }
            )));
        }
        let name = if material.name.trim().is_empty() {
            format!("ms3d_material_{index}")
        } else {
            material.name.trim().to_string()
        };
        let diffuse = [
            material.diffuse[0].clamp(0.0, 1.0),
            material.diffuse[1].clamp(0.0, 1.0),
            material.diffuse[2].clamp(0.0, 1.0),
        ];
        let alpha = (1.0 - material.transparency.clamp(0.0, 1.0)).clamp(0.0, 1.0);
        let roughness = (1.0 - (material.shininess / 128.0).clamp(0.0, 1.0) * 0.9).clamp(0.04, 1.0);
        let texture_uri = if texture.is_empty() { None } else { Some(texture.as_str()) };
        let slot = add_static_material(
            &mut document,
            &mut report,
            resources,
            &StaticMaterialSpec {
                name: &name,
                base_linear: srgb_rgba_to_linear(diffuse, alpha),
                roughness,
                double_sided: true,
                texture_uri,
            },
        )?;
        material_slots.push(slot);
    }
    if counts.alphamap_materials > 0 {
        report.warnings.push(format!(
            "ms3d: {} material(s) declare an alpha map that is not mapped",
            counts.alphamap_materials
        ));
    }

    let mut triangle_claimed = vec![false; triangles.len()];
    let mut used_definitions = BTreeSet::new();
    let mut used_objects = BTreeSet::new();
    let mut emitted_faces = 0usize;
    let mut total_uvs = 0usize;
    let mut total_vertices = 0usize;
    let mut group_objects = 0usize;
    let mut added_objects = 0usize;

    let build_object = |name: &str,
                        triangle_indices: &[u16],
                        material_slot: Option<u16>,
                        claimed: &mut [bool],
                        document: &mut MeshDocument,
                        report: &mut ImportReport,
                        counts: &mut Ms3dWarningCounts,
                        used_definitions: &mut BTreeSet<String>,
                        used_objects: &mut BTreeSet<String>|
     -> Result<Option<(usize, usize, usize)>, Error> {
        let mut mesh = Mesh::new();
        let mut local_map: BTreeMap<u16, VertexId> = BTreeMap::new();
        let mut normals: Vec<CornerNormal> = Vec::new();
        let mut uvs: Vec<CornerUv> = Vec::new();
        let mut face_count = 0usize;
        for triangle_index in triangle_indices {
            let triangle = &triangles[*triangle_index as usize];
            if triangle.flags & 2 != 0 {
                counts.hidden_triangles += 1;
                claimed[*triangle_index as usize] = true;
                continue;
            }
            if claimed[*triangle_index as usize] {
                counts.duplicate_triangles += 1;
                continue;
            }
            let mut ids = [VertexId(0); 3];
            for corner in 0..3 {
                let source = triangle.indices[corner];
                let id = if let Some(existing) = local_map.get(&source) {
                    *existing
                } else {
                    let vertex = &vertices[source as usize];
                    let id = mesh.add_vertex(vertex.position);
                    local_map.insert(source, id);
                    id
                };
                ids[corner] = id;
            }
            if ids[0] == ids[1] || ids[1] == ids[2] || ids[0] == ids[2] {
                counts.degenerate_triangles += 1;
                claimed[*triangle_index as usize] = true;
                if strict {
                    return Err(Error::invalid_input(format!(
                        "ms3d: object `{name}` triangle {triangle_index} is degenerate"
                    )));
                }
                continue;
            }
            let face = mesh
                .add_face(&ids)
                .map_err(|error| Error::invalid_input(format!("ms3d: object `{name}`: {}", error.message)))?;
            if let Some(slot) = material_slot {
                mesh.set_material(face, slot)?;
            }
            for corner in 0..3 {
                match valid_normal(triangle.normals[corner]) {
                    Some(normal) => normals.push(CornerNormal { face, corner: corner as u32, normal }),
                    None => counts.invalid_normals += 1,
                }
                let (u, v) = (triangle.s[corner], triangle.t[corner]);
                if !u.is_finite() || !v.is_finite() {
                    counts.invalid_uvs += 1;
                    if strict {
                        return Err(Error::invalid_input(format!(
                            "ms3d: object `{name}` triangle {triangle_index} has a non-finite UV"
                        )));
                    }
                } else {
                    uvs.push(CornerUv { face, corner: corner as u32, uv: [u, v] });
                }
            }
            claimed[*triangle_index as usize] = true;
            face_count += 1;
        }
        if face_count == 0 {
            return Ok(None);
        }
        if !normals.is_empty() {
            mesh.set_corner_normals(&normals)?;
        }
        if !uvs.is_empty() {
            mesh.set_corner_uvs(&uvs)?;
        }
        let vertex_count = mesh.vertices().count();
        let definition_name = dedupe_name(name, used_definitions);
        used_definitions.insert(definition_name.clone());
        let object_name = dedupe_name(name, used_objects);
        used_objects.insert(object_name.clone());
        let definition = document.add_definition(&definition_name, mesh)?;
        document.add_object(&object_name, definition, Affine3::IDENTITY)?;
        let _ = report;
        Ok(Some((vertex_count, face_count, uvs.len())))
    };

    for (group_index, group) in groups.iter().enumerate() {
        if group.flags & 2 != 0 {
            counts.skipped_groups += 1;
            continue;
        }
        let material_slot = if group.material_index < 0 {
            None
        } else if let Some(slot) = material_slots.get(group.material_index as usize) {
            Some(*slot)
        } else {
            if strict {
                return Err(Error::invalid_input(format!(
                    "ms3d: group `{}` references missing material {}",
                    group.name, group.material_index
                )));
            }
            counts.skipped_materials += 1;
            None
        };
        let label = if group.name.trim().is_empty() {
            format!("ms3d_group_{group_index}")
        } else {
            group.name.trim().to_string()
        };
        if let Some((vertex_count, face_count, uv_count)) = build_object(
            &label,
            &group.triangle_indices,
            material_slot,
            &mut triangle_claimed,
            &mut document,
            &mut report,
            &mut counts,
            &mut used_definitions,
            &mut used_objects,
        )? {
            total_vertices += vertex_count;
            emitted_faces += face_count;
            total_uvs += uv_count;
            group_objects += 1;
            added_objects += 1;
        }
    }

    let ungrouped: Vec<u16> = (0..triangles.len())
        .filter(|index| !triangle_claimed[*index])
        .map(|index| index as u16)
        .collect();
    if !ungrouped.is_empty() {
        if let Some((vertex_count, face_count, uv_count)) = build_object(
            "ms3d_ungrouped",
            &ungrouped,
            None,
            &mut triangle_claimed,
            &mut document,
            &mut report,
            &mut counts,
            &mut used_definitions,
            &mut used_objects,
        )? {
            total_vertices += vertex_count;
            emitted_faces += face_count;
            total_uvs += uv_count;
            added_objects += 1;
            report.warnings.push(format!(
                "ms3d: {} triangle(s) are not claimed by a group and were imported as `ms3d_ungrouped`",
                ungrouped.len()
            ));
        }
    }
    let _ = group_objects;
    if added_objects == 0 || document.objects().is_empty() {
        return Err(Error::invalid_input("ms3d: model has no renderable triangles"));
    }

    if counts.skipped_groups > 0 {
        report.warnings.push(format!("ms3d: skipped {} hidden group(s)", counts.skipped_groups));
    }
    if counts.hidden_triangles > 0 {
        report.warnings.push(format!("ms3d: skipped {} hidden triangle(s)", counts.hidden_triangles));
    }
    if counts.duplicate_triangles > 0 {
        report.warnings.push(format!(
            "ms3d: ignored {} duplicate triangle reference(s) across groups",
            counts.duplicate_triangles
        ));
    }
    if counts.degenerate_triangles > 0 {
        report.warnings.push(format!("ms3d: skipped {} degenerate triangle(s)", counts.degenerate_triangles));
    }
    if counts.invalid_normals > 0 {
        report.warnings.push(format!(
            "ms3d: {} triangle corner normal(s) were zero or non-finite and left to smooth shading",
            counts.invalid_normals
        ));
    }
    if counts.invalid_uvs > 0 {
        report.warnings.push(format!("ms3d: {} triangle corner UV(s) were non-finite", counts.invalid_uvs));
    }
    if counts.skipped_materials > 0 {
        report.warnings.push(format!(
            "ms3d: {} group(s) reference a missing material and used the default material",
            counts.skipped_materials
        ));
    }
    report.definitions = document.definitions().len();
    report.objects = document.objects().len();
    report.materials = document.materials().len();
    report.vertices = total_vertices;
    report.faces = emitted_faces;
    report.uv_corners = total_uvs;
    report.textures = document.textures().len();
    Ok((document, report))
}