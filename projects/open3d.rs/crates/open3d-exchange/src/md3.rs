//! Quake III Arena MD3 binary model reader.
//!
//! Reads the 108-byte `IDP3` version 15 header, validates frame/tag/surface
//! table bounds, and imports each surface's first animation frame as a static
//! mesh: int16 positions scaled by 1/64, triangle indices, ST coordinates and
//! the first shader texture. MD3 is a Z-up Quake space and triangles are
//! clockwise, so positions are converted with `(x, y, z) -> (x, z, -y)`,
//! triangle winding is reversed to the document's CCW convention, and top-left
//! ST coordinates are flipped vertically. Encoded spherical normals and later
//! animation frames are not imported; normals are derived from geometry.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use geometry::Affine3;
use media_mesh::{CornerUv, ImportReport, Mesh, MeshDocument};
use media_types::Error;

use crate::static_util::{
    StaticMaterialSpec, add_static_material, dedupe_name, find_resource, resolve_texture_png,
};

fn read_i32(bytes: &[u8], offset: usize, what: &str) -> Result<i32, Error> {
    let end = offset.checked_add(4).ok_or_else(|| Error::invalid_input(format!("md3: {what} offset overflow")))?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| Error::invalid_input(format!("md3: {what} is truncated at byte {offset}")))?;
    Ok(i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_f32(bytes: &[u8], offset: usize, what: &str) -> Result<f32, Error> {
    let end = offset.checked_add(4).ok_or_else(|| Error::invalid_input(format!("md3: {what} offset overflow")))?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| Error::invalid_input(format!("md3: {what} is truncated at byte {offset}")))?;
    let value = f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]);
    if !value.is_finite() {
        return Err(Error::invalid_input(format!("md3: {what} is not finite")));
    }
    Ok(value)
}

fn non_negative(value: i32, what: &str) -> Result<usize, Error> {
    if value < 0 {
        return Err(Error::invalid_input(format!("md3: {what} is negative ({value})")));
    }
    Ok(value as usize)
}

fn table_region<'a>(bytes: &'a [u8], start: usize, count: usize, stride: usize, what: &str) -> Result<&'a [u8], Error> {
    let length = count
        .checked_mul(stride)
        .ok_or_else(|| Error::invalid_input(format!("md3: {what} size overflow")))?;
    let end = start
        .checked_add(length)
        .ok_or_else(|| Error::invalid_input(format!("md3: {what} offset overflow")))?;
    bytes
        .get(start..end)
        .ok_or_else(|| Error::invalid_input(format!("md3: {what} range {start}..{end} exceeds file length {}", bytes.len())))
}

fn c_string(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_string()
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

struct Md3Surface {
    name: String,
    shader: String,
    triangles: Vec<[u32; 3]>,
    vertices: Vec<[f32; 3]>,
    st: Vec<[f32; 2]>,
}

struct Md3Model {
    header_frames: usize,
    tags: usize,
    surfaces: Vec<Md3Surface>,
    warnings: Vec<String>,
}

fn parse_md3_header(bytes: &[u8]) -> Result<(String, usize, usize, usize, usize, usize), Error> {
    if bytes.len() < 108 {
        return Err(Error::invalid_input(format!(
            "md3: header requires 108 bytes, file has {}",
            bytes.len()
        )));
    }
    if &bytes[0..4] != b"IDP3" {
        return Err(Error::invalid_input("md3: missing IDP3 magic"));
    }
    let version = read_i32(bytes, 4, "version")?;
    if version != 15 {
        return Err(Error::invalid_input(format!("md3: unsupported version {version} (expected 15)")));
    }
    let name = c_string(&bytes[8..72]);
    let num_frames = non_negative(read_i32(bytes, 76, "numFrames")?, "numFrames")?;
    let num_tags = non_negative(read_i32(bytes, 80, "numTags")?, "numTags")?;
    let num_surfaces = non_negative(read_i32(bytes, 84, "numSurfaces")?, "numSurfaces")?;
    let _num_skins = non_negative(read_i32(bytes, 88, "numSkins")?, "numSkins")?;
    let ofs_frames = non_negative(read_i32(bytes, 92, "ofsFrames")?, "ofsFrames")?;
    let ofs_tags = non_negative(read_i32(bytes, 96, "ofsTags")?, "ofsTags")?;
    let ofs_surfaces = non_negative(read_i32(bytes, 100, "ofsSurfaces")?, "ofsSurfaces")?;
    if num_frames == 0 {
        return Err(Error::invalid_input("md3: model declares no frames"));
    }
    table_region(bytes, ofs_frames, num_frames, 56, "frames")?;
    if num_tags > 0 {
        table_region(bytes, ofs_tags, num_tags, 112, "tags")?;
    }
    if num_surfaces == 0 {
        return Err(Error::invalid_input("md3: model declares no surfaces"));
    }
    if ofs_surfaces >= bytes.len() {
        return Err(Error::invalid_input("md3: surface table offset is outside the file"));
    }
    Ok((name, num_frames, num_tags, num_surfaces, ofs_frames, ofs_surfaces))
}

fn parse_md3(bytes: &[u8], strict: bool) -> Result<Md3Model, Error> {
    let (_model_name, num_frames, num_tags, num_surfaces, ofs_frames, ofs_surfaces) = parse_md3_header(bytes)?;
    let mut warnings = Vec::new();
    if num_frames > 1 {
        warnings.push(format!("md3: {num_frames} frames were found; only frame 0 is imported"));
    }
    if num_tags > 0 {
        warnings.push(format!("md3: {num_tags} tag(s) were found and are not imported"));
    }
    let _ = read_f32(bytes, ofs_frames + 8, "frame origin x")?;
    let mut surface_offset = ofs_surfaces;
    let mut surfaces = Vec::with_capacity(num_surfaces);
    for index in 0..num_surfaces {
        let base = surface_offset;
        let header = table_region(bytes, base, 1, 108, "surface header")?;
        if &header[0..4] != b"IDP3" {
            return Err(Error::invalid_input(format!("md3: surface {index} at byte {base} is missing IDP3 magic")));
        }
        let surface_name = {
            let raw = c_string(&header[4..68]);
            if raw.is_empty() { format!("md3_surface_{}", index + 1) } else { raw }
        };
        let surface_frames = non_negative(read_i32(bytes, base + 72, "surface numFrames")?, "surface numFrames")?;
        let num_shaders = non_negative(read_i32(bytes, base + 76, "surface numShaders")?, "surface numShaders")?;
        let num_verts = non_negative(read_i32(bytes, base + 80, "surface numVerts")?, "surface numVerts")?;
        let num_triangles = non_negative(read_i32(bytes, base + 84, "surface numTriangles")?, "surface numTriangles")?;
        let ofs_triangles = non_negative(read_i32(bytes, base + 88, "surface ofsTriangles")?, "surface ofsTriangles")?;
        let ofs_shaders = non_negative(read_i32(bytes, base + 92, "surface ofsShaders")?, "surface ofsShaders")?;
        let ofs_st = non_negative(read_i32(bytes, base + 96, "surface ofsSt")?, "surface ofsSt")?;
        let ofs_xyz = non_negative(read_i32(bytes, base + 100, "surface ofsXyzNormals")?, "surface ofsXyzNormals")?;
        let ofs_end = non_negative(read_i32(bytes, base + 104, "surface ofsEnd")?, "surface ofsEnd")?;
        if surface_frames == 0 {
            return Err(Error::invalid_input(format!("md3: surface `{surface_name}` declares no frames")));
        }
        if num_verts == 0 || num_triangles == 0 {
            return Err(Error::invalid_input(format!("md3: surface `{surface_name}` has no vertices or triangles")));
        }
        let surface_end = base
            .checked_add(ofs_end)
            .ok_or_else(|| Error::invalid_input(format!("md3: surface `{surface_name}` end offset overflow")))?;
        if surface_end > bytes.len() {
            return Err(Error::invalid_input(format!(
                "md3: surface `{surface_name}` end {surface_end} exceeds file length {}",
                bytes.len()
            )));
        }
        let tri_region = table_region(bytes, base + ofs_triangles, num_triangles, 12, "surface triangles")?;
        let mut triangles = Vec::with_capacity(num_triangles);
        for (triangle_index, chunk) in tri_region.chunks_exact(12).enumerate() {
            let values = [
                i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]),
                i32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]),
                i32::from_le_bytes([chunk[8], chunk[9], chunk[10], chunk[11]]),
            ];
            if values.iter().any(|value| *value < 0 || *value as usize >= num_verts) {
                return Err(Error::invalid_input(format!(
                    "md3: surface `{surface_name}` triangle {triangle_index} references a vertex outside {num_verts}"
                )));
            }
            triangles.push([values[0] as u32, values[1] as u32, values[2] as u32]);
        }
        let shader = if num_shaders == 0 {
            String::new()
        } else {
            let shader_region = table_region(bytes, base + ofs_shaders, num_shaders, 68, "surface shaders")?;
            if num_shaders > 1 {
                warnings.push(format!(
                    "md3: surface `{surface_name}` declares {num_shaders} shaders; only the first shader was used"
                ));
            }
            c_string(&shader_region[..64])
        };
        let st_region = table_region(bytes, base + ofs_st, num_verts, 8, "surface st")?;
        let mut st = Vec::with_capacity(num_verts);
        for chunk in st_region.chunks_exact(8) {
            let s = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            let t = f32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
            if !s.is_finite() || !t.is_finite() {
                return Err(Error::invalid_input(format!("md3: surface `{surface_name}` has non-finite ST coordinates")));
            }
            st.push([s, t]);
        }
        let vertex_count = num_verts
            .checked_mul(surface_frames)
            .ok_or_else(|| Error::invalid_input(format!("md3: surface `{surface_name}` vertex count overflow")))?;
        let xyz_region = table_region(bytes, base + ofs_xyz, vertex_count, 8, "surface xyzNormals")?;
        let mut vertices = Vec::with_capacity(num_verts);
        for chunk in xyz_region[..num_verts * 8].chunks_exact(8) {
            let x = i16::from_le_bytes([chunk[0], chunk[1]]) as f32 / 64.0;
            let y = i16::from_le_bytes([chunk[2], chunk[3]]) as f32 / 64.0;
            let z = i16::from_le_bytes([chunk[4], chunk[5]]) as f32 / 64.0;
            // Z-up left-handed Quake space -> Y-up right-handed document space.
            vertices.push([x, z, -y]);
        }
        if strict && surface_frames < 1 {
            return Err(Error::invalid_input("md3: surface has no vertex frame data"));
        }
        surfaces.push(Md3Surface {
            name: surface_name,
            shader,
            triangles: triangles.into_iter().map(|triangle| [triangle[0], triangle[2], triangle[1]]).collect(),
            vertices,
            st,
        });
        surface_offset = surface_end;
    }
    Ok(Md3Model { header_frames: num_frames, tags: num_tags, surfaces, warnings })
}

fn md3_to_document(
    model: &Md3Model,
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
) -> Result<(MeshDocument, ImportReport), Error> {
    let _ = (model.header_frames, model.tags);
    let mut report = ImportReport::default();
    report.warnings = model.warnings.clone();
    let mut document = MeshDocument::new();
    let mut used_definitions = BTreeSet::new();
    let mut used_objects = BTreeSet::new();
    let mut material_cache: BTreeMap<String, u16> = BTreeMap::new();
    let mut emitted_faces = 0usize;
    let mut skipped_faces = 0usize;
    let mut total_uvs = 0usize;

    for (index, surface) in model.surfaces.iter().enumerate() {
        let name = if surface.name.trim().is_empty() {
            format!("md3_surface_{}", index + 1)
        } else {
            surface.name.clone()
        };
        let raw_shader = surface.shader.trim().trim_matches('\0').to_string();
        let cache_key = raw_shader.clone();
        let slot = if let Some(slot) = material_cache.get(&cache_key) {
            *slot
        } else {
            let resolved = if raw_shader.is_empty() { None } else { texture_candidate(&raw_shader, resources) };
            if strict && !raw_shader.is_empty() {
                if resolved.is_none() || resolve_texture_png(resolved.as_deref().unwrap_or(""), resources).is_none() {
                    return Err(Error::invalid_input(format!(
                        "md3: surface `{name}` shader texture `{raw_shader}` could not be resolved or decoded"
                    )));
                }
            }
            let label = if raw_shader.is_empty() { format!("md3_material_{}", index + 1) } else { name.clone() };
            let slot = add_static_material(
                &mut document,
                &mut report,
                resources,
                &StaticMaterialSpec {
                    name: &label,
                    base_linear: [1.0, 1.0, 1.0, 1.0],
                    roughness: 0.75,
                    double_sided: true,
                    texture_uri: if raw_shader.is_empty() { None } else { Some(resolved.as_deref().unwrap_or(raw_shader.as_str())) },
                },
            )?;
            material_cache.insert(cache_key, slot);
            slot
        };
        let mut mesh = Mesh::new();
        let mut vertex_ids = Vec::with_capacity(surface.vertices.len());
        for vertex in &surface.vertices {
            if !vertex.iter().all(|value| value.is_finite()) {
                return Err(Error::invalid_input(format!("md3: surface `{name}` has a non-finite vertex")));
            }
            vertex_ids.push(mesh.add_vertex(*vertex));
        }
        let mut corner_uvs = Vec::new();
        for (triangle_index, triangle) in surface.triangles.iter().enumerate() {
            let ids = [
                vertex_ids[triangle[0] as usize],
                vertex_ids[triangle[1] as usize],
                vertex_ids[triangle[2] as usize],
            ];
            if ids[0] == ids[1] || ids[1] == ids[2] || ids[0] == ids[2] {
                if strict {
                    return Err(Error::invalid_input(format!("md3: surface `{name}` triangle {triangle_index} is degenerate")));
                }
                skipped_faces += 1;
                continue;
            }
            let face = mesh
                .add_face(&ids)
                .map_err(|error| Error::invalid_input(format!("md3: surface `{name}`: {}", error.message)))?;
            mesh.set_material(face, slot)?;
            for (corner, source) in triangle.iter().enumerate() {
                let st = surface.st[(*source as usize).min(surface.st.len().saturating_sub(1))];
                corner_uvs.push(CornerUv { face, corner: corner as u32, uv: [st[0], 1.0 - st[1]] });
            }
            emitted_faces += 1;
        }
        if mesh.face_count() == 0 {
            report.warnings.push(format!("md3: surface `{name}` has no renderable triangles and was skipped"));
            continue;
        }
        mesh.set_corner_uvs(&corner_uvs)?;
        total_uvs += corner_uvs.len();
        let definition_name = dedupe_name(&name, &used_definitions);
        used_definitions.insert(definition_name.clone());
        let object_name = dedupe_name(&name, &used_objects);
        used_objects.insert(object_name.clone());
        let definition = document.add_definition(&definition_name, mesh)?;
        document.add_object(&object_name, definition, Affine3::IDENTITY)?;
    }
    if document.objects().is_empty() {
        return Err(Error::invalid_input("md3: model has no renderable surfaces"));
    }
    if skipped_faces > 0 {
        report.warnings.push(format!("md3: skipped {skipped_faces} degenerate triangle(s)"));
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

/// Imports one Quake III `.md3` model's first frame into a fresh project.
pub(crate) fn import_md3_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    resource_root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let map = crate::static_util::resource_map(resource_root, resources);
    let model = parse_md3(bytes, strict)?;
    md3_to_document(&model, &map, strict)
}