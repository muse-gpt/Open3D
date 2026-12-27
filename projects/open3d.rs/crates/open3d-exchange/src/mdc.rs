//! Return to Castle Wolfenstein MDC binary model reader.
//!
//! Reads the 108-byte `IDPC` version 2 header, frame-info table and each
//! surface's surface-local tables. The first animation frame is baked into a
//! static mesh: base vertices are int16 values scaled by 1/64 plus optional
//! 8-bit compressed deltas scaled by 4/64, plus the frame's local origin.
//! Shaders resolve textures through the resource map; Z-up coordinates convert
//! with `(x, y, z) -> (x, z, -y)`, clockwise triangles are reversed to document
//! CCW winding and top-left UV coordinates are flipped vertically. Normals,
//! tags, collapse maps and later frames are not mapped; normals come from
//! geometry.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use geometry::Affine3;
use media_mesh::{CornerUv, ImportReport, Mesh, MeshDocument};
use media_types::Error;

use crate::static_util::{
    StaticMaterialSpec, add_static_material, dedupe_name, find_resource, resolve_texture_png,
};

const HEADER_BYTES: usize = 108;
const FRAME_INFO_BYTES: usize = 56;
const SURFACE_HEADER_BYTES: usize = 124;
const SHADER_BYTES: usize = 68;

fn read_u32(bytes: &[u8], offset: usize, what: &str) -> Result<u32, Error> {
    let end = offset.checked_add(4).ok_or_else(|| Error::invalid_input(format!("mdc: {what} offset overflow")))?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| Error::invalid_input(format!("mdc: {what} is truncated at byte {offset}")))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u16(bytes: &[u8], offset: usize, what: &str) -> Result<u16, Error> {
    let end = offset.checked_add(2).ok_or_else(|| Error::invalid_input(format!("mdc: {what} offset overflow")))?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| Error::invalid_input(format!("mdc: {what} is truncated at byte {offset}")))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_f32(bytes: &[u8], offset: usize, what: &str) -> Result<f32, Error> {
    let end = offset.checked_add(4).ok_or_else(|| Error::invalid_input(format!("mdc: {what} offset overflow")))?;
    let slice = bytes
        .get(offset..end)
        .ok_or_else(|| Error::invalid_input(format!("mdc: {what} is truncated at byte {offset}")))?;
    let value = f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]);
    if !value.is_finite() {
        return Err(Error::invalid_input(format!("mdc: {what} is not finite")));
    }
    Ok(value)
}

fn count(value: u32, what: &str) -> Result<usize, Error> {
    let value = value as usize;
    if value > 4_000_000 {
        return Err(Error::invalid_input(format!("mdc: {what} count {value} is out of range")));
    }
    Ok(value)
}

fn table_region<'a>(bytes: &'a [u8], base: usize, relative: usize, count: usize, stride: usize, what: &str) -> Result<&'a [u8], Error> {
    let start = base
        .checked_add(relative)
        .ok_or_else(|| Error::invalid_input(format!("mdc: {what} offset overflow")))?;
    let length = count
        .checked_mul(stride)
        .ok_or_else(|| Error::invalid_input(format!("mdc: {what} size overflow")))?;
    let end = start
        .checked_add(length)
        .ok_or_else(|| Error::invalid_input(format!("mdc: {what} offset overflow")))?;
    bytes
        .get(start..end)
        .ok_or_else(|| Error::invalid_input(format!("mdc: {what} range {start}..{end} exceeds file length {}", bytes.len())))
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

struct MdcSurface {
    name: String,
    shader: String,
    triangles: Vec<[u32; 3]>,
    vertices: Vec<[f32; 3]>,
    st: Vec<[f32; 2]>,
}

struct MdcModel {
    surfaces: Vec<MdcSurface>,
    warnings: Vec<String>,
}

fn parse_mdc(bytes: &[u8], strict: bool) -> Result<MdcModel, Error> {
    if bytes.len() < HEADER_BYTES {
        return Err(Error::invalid_input(format!(
            "mdc: header requires {HEADER_BYTES} bytes, file has {}",
            bytes.len()
        )));
    }
    if &bytes[0..4] != b"IDPC" {
        return Err(Error::invalid_input("mdc: missing IDPC magic"));
    }
    let version = read_u32(bytes, 4, "version")?;
    if version != 2 {
        return Err(Error::invalid_input(format!("mdc: unsupported version {version} (expected 2)")));
    }
    let num_frames = count(read_u32(bytes, 76, "numFrames")?, "numFrames")?;
    let num_tags = count(read_u32(bytes, 80, "numTags")?, "numTags")?;
    let num_surfaces = count(read_u32(bytes, 84, "numSurfaces")?, "numSurfaces")?;
    let _num_skins = read_u32(bytes, 88, "numSkins")?;
    let ofs_frame_infos = read_u32(bytes, 92, "ofsFrameInfos")? as usize;
    let ofs_tag_infos = read_u32(bytes, 96, "ofsTagInfos")? as usize;
    let ofs_tags = read_u32(bytes, 100, "ofsTags")? as usize;
    let ofs_surfaces = read_u32(bytes, 104, "ofsSurfaces")? as usize;
    if num_frames == 0 {
        return Err(Error::invalid_input("mdc: model declares no frames"));
    }
    if num_surfaces == 0 {
        return Err(Error::invalid_input("mdc: model declares no surfaces"));
    }
    table_region(bytes, 0, ofs_frame_infos, num_frames, FRAME_INFO_BYTES, "frame infos")?;
    if num_tags > 0 {
        table_region(bytes, 0, ofs_tag_infos, num_tags, 64, "tag infos")?;
        table_region(bytes, 0, ofs_tags, num_frames, num_tags.checked_mul(12).ok_or_else(|| Error::invalid_input("mdc: tag table size overflow"))?, "frame tags")?;
    }
    if ofs_surfaces >= bytes.len() {
        return Err(Error::invalid_input("mdc: surface table offset is outside the file"));
    }
    let mut warnings = Vec::new();
    if num_frames > 1 {
        warnings.push(format!("mdc: {num_frames} frames were found; only frame 0 is imported"));
    }
    if num_tags > 0 {
        warnings.push(format!("mdc: {num_tags} tag(s) were found and are not imported"));
    }
    let local_origin = [
        read_f32(bytes, ofs_frame_infos + 24, "frame 0 local origin x")?,
        read_f32(bytes, ofs_frame_infos + 28, "frame 0 local origin y")?,
        read_f32(bytes, ofs_frame_infos + 32, "frame 0 local origin z")?,
    ];

    let mut surfaces = Vec::with_capacity(num_surfaces);
    let mut surface_offset = ofs_surfaces;
    for index in 0..num_surfaces {
        let base = surface_offset;
        let header = table_region(bytes, base, 0, 1, SURFACE_HEADER_BYTES, "surface header")?;
        let ident = read_u32(header, 0, "surface ident")?;
        if ident != 7 {
            return Err(Error::invalid_input(format!(
                "mdc: surface {index} has ident {ident} (expected 7)"
            )));
        }
        let surface_name = {
            let raw = c_string(&header[4..68]);
            if raw.is_empty() { format!("mdc_surface_{}", index + 1) } else { raw }
        };
        let num_comp_frames = count(read_u32(header, 72, "surface numCompFrames")?, "surface numCompFrames")?;
        let num_base_frames = count(read_u32(header, 76, "surface numBaseFrames")?, "surface numBaseFrames")?;
        let num_shaders = count(read_u32(header, 80, "surface numShaders")?, "surface numShaders")?;
        let num_verts = count(read_u32(header, 84, "surface numVertices")?, "surface numVertices")?;
        let num_triangles = count(read_u32(header, 88, "surface numTriangles")?, "surface numTriangles")?;
        let ofs_triangles = read_u32(header, 92, "surface ofsTriangles")? as usize;
        let ofs_shaders = read_u32(header, 96, "surface ofsShaders")? as usize;
        let ofs_tex_coords = read_u32(header, 100, "surface ofsTexCoords")? as usize;
        let ofs_base_vertices = read_u32(header, 104, "surface ofsBaseVertices")? as usize;
        let ofs_comp_vertices = read_u32(header, 108, "surface ofsCompVertices")? as usize;
        let ofs_frame_base = read_u32(header, 112, "surface ofsFrameBase")? as usize;
        let ofs_frame_comp = read_u32(header, 116, "surface ofsFrameComp")? as usize;
        let ofs_end = read_u32(header, 120, "surface ofsEnd")? as usize;
        if num_verts == 0 || num_triangles == 0 {
            return Err(Error::invalid_input(format!("mdc: surface `{surface_name}` has no vertices or triangles")));
        }
        if num_base_frames == 0 {
            return Err(Error::invalid_input(format!("mdc: surface `{surface_name}` declares no base frames")));
        }
        if ofs_end == 0 {
            return Err(Error::invalid_input(format!("mdc: surface `{surface_name}` has zero end offset")));
        }
        let surface_end = base
            .checked_add(ofs_end)
            .ok_or_else(|| Error::invalid_input(format!("mdc: surface `{surface_name}` end offset overflow")))?;
        if surface_end > bytes.len() {
            return Err(Error::invalid_input(format!(
                "mdc: surface `{surface_name}` end {surface_end} exceeds file length {}",
                bytes.len()
            )));
        }
        let screen = |relative: usize, length: usize, what: &str| -> Result<&[u8], Error> {
            let start = base
                .checked_add(relative)
                .ok_or_else(|| Error::invalid_input(format!("mdc: surface `{surface_name}` {what} offset overflow")))?;
            let end = start
                .checked_add(length)
                .ok_or_else(|| Error::invalid_input(format!("mdc: surface `{surface_name}` {what} size overflow")))?;
            if end > surface_end {
                return Err(Error::invalid_input(format!(
                    "mdc: surface `{surface_name}` {what} ranges beyond its end offset"
                )));
            }
            bytes
                .get(start..end)
                .ok_or_else(|| Error::invalid_input(format!("mdc: surface `{surface_name}` {what} is truncated")))
        };
        let tri_region = screen(ofs_triangles, num_triangles * 12, "triangles")?;
        let mut triangles = Vec::with_capacity(num_triangles);
        for (triangle_index, chunk) in tri_region.chunks_exact(12).enumerate() {
            let values = [
                u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]),
                u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]),
                u32::from_le_bytes([chunk[8], chunk[9], chunk[10], chunk[11]]),
            ];
            if values.iter().any(|value| *value as usize >= num_verts) {
                return Err(Error::invalid_input(format!(
                    "mdc: surface `{surface_name}` triangle {triangle_index} references a vertex outside {num_verts}"
                )));
            }
            triangles.push([values[0], values[2], values[1]]);
        }
        let shader = if num_shaders == 0 {
            String::new()
        } else {
            let shader_region = screen(ofs_shaders, num_shaders * SHADER_BYTES, "shaders")?;
            if num_shaders > 1 {
                warnings.push(format!(
                    "mdc: surface `{surface_name}` declares {num_shaders} shaders; only the first shader was used"
                ));
            }
            c_string(&shader_region[..64])
        };
        let st_region = screen(ofs_tex_coords, num_verts * 8, "tex coords")?;
        let mut st = Vec::with_capacity(num_verts);
        for chunk in st_region.chunks_exact(8) {
            let s = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            let t = f32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
            if !s.is_finite() || !t.is_finite() {
                return Err(Error::invalid_input(format!("mdc: surface `{surface_name}` has non-finite ST coordinates")));
            }
            st.push([s, t]);
        }
        let frame_base_region = screen(ofs_frame_base, num_frames * 2, "frame base indices")?;
        let frame_comp_region = screen(ofs_frame_comp, num_frames * 2, "frame compressed indices")?;
        let base_index = u16::from_le_bytes([frame_base_region[0], frame_base_region[1]]) as usize;
        if base_index >= num_base_frames {
            return Err(Error::invalid_input(format!(
                "mdc: surface `{surface_name}` frame 0 base index {base_index} is outside {num_base_frames}"
            )));
        }
        let comp_index = u16::from_le_bytes([frame_comp_region[0], frame_comp_region[1]]);
        let comp_block = if comp_index == 0xFFFF {
            None
        } else {
            let index = comp_index as usize;
            if index >= num_comp_frames {
                return Err(Error::invalid_input(format!(
                    "mdc: surface `{surface_name}` frame 0 compressed index {index} is outside {num_comp_frames}"
                )));
            }
            let start = index
                .checked_mul(num_verts)
                .and_then(|value| value.checked_mul(4))
                .ok_or_else(|| Error::invalid_input(format!("mdc: surface `{surface_name}` compressed frame overflow")))?;
            Some(screen(ofs_comp_vertices + start, num_verts * 4, "compressed frame 0")?)
        };
        let base_region = screen(
            ofs_base_vertices + base_index * num_verts * 8,
            num_verts * 8,
            "base frame vertex data",
        )?;
        let mut vertices = Vec::with_capacity(num_verts);
        for (vertex_index, chunk) in base_region.chunks_exact(8).enumerate() {
            let mut x = i16::from_le_bytes([chunk[0], chunk[1]]) as f32;
            let mut y = i16::from_le_bytes([chunk[2], chunk[3]]) as f32;
            let mut z = i16::from_le_bytes([chunk[4], chunk[5]]) as f32;
            if let Some(comp) = comp_block {
                let delta = &comp[vertex_index * 4..vertex_index * 4 + 4];
                x += (delta[0] as f32 - 127.0) * 4.0;
                y += (delta[1] as f32 - 127.0) * 4.0;
                z += (delta[2] as f32 - 127.0) * 4.0;
            }
            let sx = local_origin[0] + x / 64.0;
            let sy = local_origin[1] + y / 64.0;
            let sz = local_origin[2] + z / 64.0;
            // Z-up Quake space -> Y-up document space.
            vertices.push([sx, sz, -sy]);
        }
        surfaces.push(MdcSurface { name: surface_name, shader, triangles, vertices, st });
        surface_offset = surface_end;
        if strict && index + 1 < num_surfaces && surface_offset >= bytes.len() {
            return Err(Error::invalid_input("mdc: surface list ends before declared surface count"));
        }
    }
    Ok(MdcModel { surfaces, warnings })
}

fn mdc_to_document(
    model: &MdcModel,
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
) -> Result<(MeshDocument, ImportReport), Error> {
    let mut report = ImportReport::default();
    report.warnings = model.warnings.clone();
    let mut document = MeshDocument::new();
    let mut used_definitions = BTreeSet::new();
    let mut used_objects = BTreeSet::new();
    let mut material_cache: BTreeMap<String, u16> = BTreeMap::new();
    let mut emitted_faces = 0usize;
    let mut total_uvs = 0usize;

    for (index, surface) in model.surfaces.iter().enumerate() {
        let raw_shader = surface.shader.trim().trim_matches('\0').to_string();
        let cache_key = raw_shader.clone();
        let slot = if let Some(slot) = material_cache.get(&cache_key) {
            *slot
        } else {
            let resolved = if raw_shader.is_empty() { None } else { texture_candidate(&raw_shader, resources) };
            if strict && !raw_shader.is_empty() {
                if resolved.is_none() || resolve_texture_png(resolved.as_deref().unwrap_or(""), resources).is_none() {
                    return Err(Error::invalid_input(format!(
                        "mdc: surface `{}` shader texture `{raw_shader}` could not be resolved or decoded",
                        surface.name
                    )));
                }
            }
            let label = if raw_shader.is_empty() { format!("mdc_material_{}", index + 1) } else { surface.name.clone() };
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
                return Err(Error::invalid_input(format!("mdc: surface `{}` has a non-finite vertex", surface.name)));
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
                    return Err(Error::invalid_input(format!(
                        "mdc: surface `{}` triangle {triangle_index} is degenerate",
                        surface.name
                    )));
                }
                continue;
            }
            let face = mesh
                .add_face(&ids)
                .map_err(|error| Error::invalid_input(format!("mdc: surface `{}`: {}", surface.name, error.message)))?;
            mesh.set_material(face, slot)?;
            for (corner, source) in triangle.iter().enumerate() {
                let st = surface.st[(*source as usize).min(surface.st.len().saturating_sub(1))];
                corner_uvs.push(CornerUv { face, corner: corner as u32, uv: [st[0], 1.0 - st[1]] });
            }
            emitted_faces += 1;
        }
        if mesh.face_count() == 0 {
            report.warnings.push(format!("mdc: surface `{}` has no renderable triangles and was skipped", surface.name));
            continue;
        }
        mesh.set_corner_uvs(&corner_uvs)?;
        total_uvs += corner_uvs.len();
        let definition_name = dedupe_name(&surface.name, &used_definitions);
        used_definitions.insert(definition_name.clone());
        let object_name = dedupe_name(&surface.name, &used_objects);
        used_objects.insert(object_name.clone());
        let definition = document.add_definition(&definition_name, mesh)?;
        document.add_object(&object_name, definition, Affine3::IDENTITY)?;
    }
    if document.objects().is_empty() {
        return Err(Error::invalid_input("mdc: model has no renderable surfaces"));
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

/// Imports one Return to Castle Wolfenstein `.mdc` model's first frame into a fresh project.
pub(crate) fn import_mdc_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    resource_root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let map = crate::static_util::resource_map(resource_root, resources);
    let model = parse_mdc(bytes, strict)?;
    mdc_to_document(&model, &map, strict)
}