//! Native MagicaVoxel `.vox` voxel model reader.
//!
//! Reads the RIFF-style chunk tree (`MAIN` → `SIZE` / `XYZI` / `RGBA`) and
//! emits only the exposed voxel faces as a closed, material-per-colour mesh.
//! Voxel coordinates are converted from MagicaVoxel's Z-up grid `(x, y, z)` to
//! the document's Y-up millimetre space as `(x, z, -y)` with one voxel kept as
//! one document unit (the format carries no physical scale). An `RGBA` chunk is
//! required because the standard default palette is not embedded; the chunk
//! stores 256 entries where voxel colour index 1 maps to entry 0, matching
//! MagicaVoxel's one-based colour indices. Scene-graph transform chunks are
//! reported when present; multi-model files are refused rather than silently
//! dropping extra models.

use std::collections::BTreeMap;

use geometry::Affine3;
use media_mesh::{ImportReport, Mesh, MeshDocument};
use media_types::Error;

use crate::static_util::{StaticMaterialSpec, add_static_material, srgb_rgba_to_linear};

struct VoxState {
    sizes: Vec<[i32; 3]>,
    voxel_sets: Vec<Vec<[u8; 4]>>,
    palette: Option<[[u8; 4]; 256]>,
    scene_chunks: Vec<[u8; 4]>,
}

fn read_i32(bytes: &[u8], offset: usize) -> Option<i32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn parse_chunks(bytes: &[u8], state: &mut VoxState, depth: usize) -> Result<(), Error> {
    if depth > 8 {
        return Err(Error::invalid_input("vox: chunk nesting exceeds 8 levels"));
    }
    let mut offset = 0usize;
    while offset + 12 <= bytes.len() {
        let id = [bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3]];
        let content_size = read_i32(bytes, offset + 4).ok_or_else(|| Error::invalid_input("vox: truncated chunk header"))?;
        let children_size = read_i32(bytes, offset + 8).ok_or_else(|| Error::invalid_input("vox: truncated chunk header"))?;
        if content_size < 0 || children_size < 0 {
            return Err(Error::invalid_input(format!(
                "vox: chunk `{}` has a negative size",
                String::from_utf8_lossy(&id)
            )));
        }
        let content_start = offset + 12;
        let content_end = content_start
            .checked_add(content_size as usize)
            .ok_or_else(|| Error::invalid_input("vox: chunk size overflow"))?;
        let children_end = content_end
            .checked_add(children_size as usize)
            .ok_or_else(|| Error::invalid_input("vox: chunk children size overflow"))?;
        if children_end > bytes.len() {
            return Err(Error::invalid_input(format!(
                "vox: chunk `{}` extends past the end of the file",
                String::from_utf8_lossy(&id)
            )));
        }
        let content = &bytes[content_start..content_end];
        let children = &bytes[content_end..children_end];
        match &id {
            b"MAIN" => parse_chunks(children, state, depth + 1)?,
            b"SIZE" => {
                if content.len() < 12 {
                    return Err(Error::invalid_input("vox: SIZE chunk is shorter than 12 bytes"));
                }
                let size = [
                    read_i32(content, 0).unwrap(),
                    read_i32(content, 4).unwrap(),
                    read_i32(content, 8).unwrap(),
                ];
                if size.iter().any(|value| *value <= 0 || *value > 512) {
                    return Err(Error::invalid_input(format!(
                        "vox: invalid model dimensions {} x {} x {}",
                        size[0], size[1], size[2]
                    )));
                }
                state.sizes.push(size);
            }
            b"XYZI" => {
                if content.len() < 4 {
                    return Err(Error::invalid_input("vox: XYZI chunk is shorter than 4 bytes"));
                }
                let count = read_i32(content, 0).unwrap();
                if count < 0 {
                    return Err(Error::invalid_input("vox: XYZI declares a negative voxel count"));
                }
                let count = count as usize;
                let needed = 4usize
                    .checked_add(count.checked_mul(4).ok_or_else(|| Error::invalid_input("vox: voxel count overflow"))?)
                    .ok_or_else(|| Error::invalid_input("vox: voxel count overflow"))?;
                if content.len() < needed {
                    return Err(Error::invalid_input(format!(
                        "vox: XYZI declares {count} voxels but the chunk holds only {} voxels",
                        (content.len() - 4) / 4
                    )));
                }
                let mut voxels = Vec::with_capacity(count.min(1_000_000));
                for index in 0..count {
                    let base = 4 + index * 4;
                    voxels.push([content[base], content[base + 1], content[base + 2], content[base + 3]]);
                }
                state.voxel_sets.push(voxels);
            }
            b"RGBA" => {
                if content.len() < 1024 {
                    return Err(Error::invalid_input("vox: RGBA chunk must contain 256 colours"));
                }
                let mut palette = [[0u8; 4]; 256];
                for (index, entry) in palette.iter_mut().enumerate() {
                    let base = index * 4;
                    *entry = [content[base], content[base + 1], content[base + 2], content[base + 3]];
                }
                state.palette = Some(palette);
            }
            b"nTRN" | b"nGRP" | b"nSHP" | b"LAYR" => {
                if !state.scene_chunks.contains(&id) {
                    state.scene_chunks.push(id);
                }
            }
            _ => {}
        }
        offset = children_end;
    }
    if offset != bytes.len() {
        return Err(Error::invalid_input(format!(
            "vox: {} trailing byte(s) after chunk stream",
            bytes.len() - offset
        )));
    }
    Ok(())
}

fn map_point(x: f32, y: f32, z: f32) -> [f32; 3] {
    [x, z, -y]
}

// Four corners per voxel face in source Z-up coordinates, counter-clockwise
// when viewed from outside. The (x, y, z) -> (x, z, -y) mapping is a proper
// rotation so the winding stays outward in the Y-up document.
const FACES: [[[f32; 3]; 4]; 6] = [
    [[0.0, 0.0, 1.0], [1.0, 0.0, 1.0], [1.0, 1.0, 1.0], [0.0, 1.0, 1.0]], // +Z
    [[0.0, 1.0, 0.0], [1.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 0.0]], // -Z
    [[1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [1.0, 1.0, 1.0], [1.0, 0.0, 1.0]], // +X
    [[0.0, 1.0, 0.0], [0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 1.0]], // -X
    [[1.0, 1.0, 0.0], [0.0, 1.0, 0.0], [0.0, 1.0, 1.0], [1.0, 1.0, 1.0]], // +Y
    [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 1.0], [0.0, 0.0, 1.0]], // -Y
];
const NEIGHBORS: [[i32; 3]; 6] = [[0, 0, 1], [0, 0, -1], [1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0]];

/// Imports one single-model MagicaVoxel `.vox` file into an editable document.
pub(crate) fn import_vox_asset(bytes: &[u8], strict: bool) -> Result<(MeshDocument, ImportReport), Error> {
    if bytes.len() < 8 || &bytes[..4] != b"VOX " {
        return Err(Error::invalid_input("vox: expected a `VOX ` file header"));
    }
    let version = read_i32(bytes, 4).ok_or_else(|| Error::invalid_input("vox: missing version"))?;
    let mut state = VoxState { sizes: Vec::new(), voxel_sets: Vec::new(), palette: None, scene_chunks: Vec::new() };
    parse_chunks(&bytes[8..], &mut state, 0)?;
    if state.sizes.is_empty() || state.voxel_sets.is_empty() {
        return Err(Error::invalid_input("vox: file contains no SIZE/XYZI model"));
    }
    if state.sizes.len() > 1 || state.voxel_sets.len() > 1 {
        return Err(Error::invalid_input(format!(
            "vox: file contains {} models; multi-model scene graphs are not supported",
            state.sizes.len().max(state.voxel_sets.len())
        )));
    }
    let size = state.sizes[0];
    let raw_voxels = &state.voxel_sets[0];
    let volume = (size[0] as i64) * (size[1] as i64) * (size[2] as i64);
    if volume > 16_000_000 {
        return Err(Error::invalid_input(format!(
            "vox: model grid {} x {} x {} exceeds the voxel budget",
            size[0], size[1], size[2]
        )));
    }
    let palette = state
        .palette
        .ok_or_else(|| Error::invalid_input("vox: file has no RGBA palette chunk; the built-in default palette is not embedded"))?;

    let mut report = ImportReport::default();
    if !state.scene_chunks.is_empty() {
        let names: Vec<String> = state
            .scene_chunks
            .iter()
            .map(|id| String::from_utf8_lossy(id).into_owned())
            .collect();
        report.warnings.push(format!(
            "vox: scene graph chunks ({}) are not mapped; the single voxel model was imported in grid coordinates",
            names.join(", ")
        ));
    }

    let mut grid: BTreeMap<(u8, u8, u8), u8> = BTreeMap::new();
    let mut duplicates = 0usize;
    let mut skipped_empty = 0usize;
    for (index, entry) in raw_voxels.iter().enumerate() {
        let [x, y, z, color] = *entry;
        if x as i32 >= size[0] || y as i32 >= size[1] || z as i32 >= size[2] {
            return Err(Error::invalid_input(format!(
                "vox: voxel {index} at ({x}, {y}, {z}) lies outside the declared {} x {} x {} grid",
                size[0], size[1], size[2]
            )));
        }
        if color == 0 {
            skipped_empty += 1;
            continue;
        }
        if grid.insert((x, y, z), color).is_some() {
            duplicates += 1;
            if strict {
                return Err(Error::invalid_input(format!("vox: duplicate voxel at ({x}, {y}, {z})")));
            }
        }
    }
    if duplicates > 0 {
        report.warnings.push(format!("vox: {duplicates} duplicate voxel coordinate(s) used the last colour"));
    }
    if skipped_empty > 0 {
        report.warnings.push(format!("vox: skipped {skipped_empty} voxel record(s) with colour index 0"));
    }
    if grid.is_empty() {
        return Err(Error::invalid_input("vox: model contains no visible voxels"));
    }

    let mut document = MeshDocument::new();
    let mut mesh = Mesh::new();
    let mut material_cache: BTreeMap<[u8; 4], u16> = BTreeMap::new();
    let mut emitted_faces = 0usize;
    let mut total_vertices = 0usize;

    for (&(x, y, z), &color_index) in &grid {
        let rgba = palette[(color_index - 1) as usize];
        for (direction, neighbor) in NEIGHBORS.iter().enumerate() {
            let nx = x as i32 + neighbor[0];
            let ny = y as i32 + neighbor[1];
            let nz = z as i32 + neighbor[2];
            let occupied = nx >= 0
                && ny >= 0
                && nz >= 0
                && nx < size[0]
                && ny < size[1]
                && nz < size[2]
                && grid.contains_key(&(nx as u8, ny as u8, nz as u8));
            if occupied {
                continue;
            }
            let material = if let Some(existing) = material_cache.get(&rgba) {
                *existing
            } else {
                let base_name = format!("vox_rgba_{:02x}{:02x}{:02x}{:02x}", rgba[0], rgba[1], rgba[2], rgba[3]);
                let linear = srgb_rgba_to_linear(
                    [rgba[0] as f32 / 255.0, rgba[1] as f32 / 255.0, rgba[2] as f32 / 255.0],
                    rgba[3] as f32 / 255.0,
                );
                let created = add_static_material(
                    &mut document,
                    &mut report,
                    &BTreeMap::new(),
                    &StaticMaterialSpec {
                        name: &base_name,
                        base_linear: linear,
                        roughness: 0.8,
                        double_sided: true,
                        texture_uri: None,
                    },
                )?;
                material_cache.insert(rgba, created);
                created
            };
            let mut corners = Vec::with_capacity(4);
            for offset in &FACES[direction] {
                let world = map_point(x as f32 + offset[0], y as f32 + offset[1], z as f32 + offset[2]);
                corners.push(mesh.add_vertex(world));
            }
            for triangle in [[0usize, 1, 2], [0, 2, 3]] {
                let face = mesh
                    .add_face(&[corners[triangle[0]], corners[triangle[1]], corners[triangle[2]]])
                    .map_err(|error| Error::invalid_input(format!("vox: facet creation failed: {}", error.message)))?;
                mesh.set_material(face, material)?;
                emitted_faces += 1;
            }
            total_vertices += 4;
        }
    }
    if emitted_faces == 0 {
        return Err(Error::invalid_input("vox: model has no exposed voxel faces"));
    }
    let _ = version;
    let definition = document.add_definition("voxel_model", mesh)?;
    document.add_object("voxel_model", definition, Affine3::IDENTITY)?;
    report.definitions = document.definitions().len();
    report.objects = document.objects().len();
    report.materials = document.materials().len();
    report.vertices = total_vertices;
    report.faces = emitted_faces;
    report.textures = 0;
    Ok((document, report))
}