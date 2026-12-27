//! Native Quake I `.mdl` (IDPO version 6) model reader.
//!
//! Reads the header, first skin image plus its 8-bit palette indices, texture
//! coordinates, triangle list and the first simple/group frame. Skins are
//! decoded through a companion `palette.lmp` resource (Quake's global 256-color
//! palette) into a generated PNG; when the palette is absent a deterministic
//! preview palette is used in non-strict mode and rejected in strict mode.
//! Quake's Z-up right-handed positions map to the document's Y-up space as
//! `(x, z, -y)`, source clockwise faces are reversed to counter-clockwise,
//! and top-left skin coordinates are converted to V-up normalised coordinates.
//! GoldSrc `IDST` and Source MDL files are rejected with an explicit error.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use geometry::Affine3;
use media_mesh::{CornerNormal, CornerUv, ImportReport, Mesh, MeshDocument, VertexId};
use media_types::Error;

use crate::static_util::{
    StaticMaterialSpec, add_static_material, dedupe_name, find_resource, resource_map,
    srgb_rgba_to_linear,
};

const HEADER_BYTES: usize = 84;
const SKIN_PNG_KEY: &str = "__open3d_mdl_skin.png";

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn take(&mut self, count: usize, what: &str) -> Result<&'a [u8], Error> {
        let end = self
            .pos
            .checked_add(count)
            .ok_or_else(|| Error::invalid_input(format!("mdl: {what} size overflow")))?;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or_else(|| Error::invalid_input(format!("mdl: {what} is truncated at byte {}", self.pos)))?;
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
            return Err(Error::invalid_input(format!("mdl: {what} is not finite")));
        }
        Ok(value)
    }
}

struct MdlStVertex {
    on_seam: bool,
    s: i32,
    t: i32,
}

struct MdlTriangle {
    faces_front: bool,
    vertices: [usize; 3],
}

struct MdlFile {
    skin_width: usize,
    skin_height: usize,
    skin_pixels: Vec<u8>,
    st_vertices: Vec<MdlStVertex>,
    triangles: Vec<MdlTriangle>,
    positions: Vec<[f32; 3]>,
    warnings: Vec<String>,
}

fn parse_mdl(bytes: &[u8]) -> Result<MdlFile, Error> {
    if bytes.len() < 4 {
        return Err(Error::invalid_input("mdl: file is too short to contain a header"));
    }
    let ident = &bytes[0..4];
    if ident == b"IDST" {
        return Err(Error::invalid_input(
            "mdl: GoldSrc/Source `IDST` MDL is not supported; only Quake `IDPO` version 6 is read",
        ));
    }
    if ident != b"IDPO" {
        return Err(Error::invalid_input("mdl: missing IDPO header"));
    }
    if bytes.len() < HEADER_BYTES {
        return Err(Error::invalid_input("mdl: file is truncated before the 84-byte header end"));
    }
    let mut reader = Reader::new(bytes);
    let _ident = reader.take(4, "ident")?;
    let version = reader.read_i32("version")?;
    if version != 6 {
        return Err(Error::invalid_input(format!(
            "mdl: unsupported IDPO version {version} (only version 6 is supported)"
        )));
    }
    let scale = [
        reader.read_f32("scale x")?,
        reader.read_f32("scale y")?,
        reader.read_f32("scale z")?,
    ];
    let translate = [
        reader.read_f32("translate x")?,
        reader.read_f32("translate y")?,
        reader.read_f32("translate z")?,
    ];
    let _radius = reader.read_f32("bounding radius")?;
    for axis in ["x", "y", "z"] {
        let _ = reader.read_f32(&format!("eye position {axis}"))?;
    }
    let num_skins = reader.read_i32("num_skins")?;
    let skin_width = reader.read_i32("skinwidth")?;
    let skin_height = reader.read_i32("skinheight")?;
    let num_verts = reader.read_i32("num_verts")?;
    let num_tris = reader.read_i32("num_tris")?;
    let num_frames = reader.read_i32("num_frames")?;
    let _synctype = reader.read_i32("synctype")?;
    let _flags = reader.read_i32("flags")?;
    let _size = reader.read_f32("size")?;
    if scale.iter().any(|value| value.abs() <= 1.0e-12) {
        return Err(Error::invalid_input("mdl: scale contains a zero component"));
    }
    if !(1..=4096).contains(&skin_width) || !(1..=4096).contains(&skin_height) {
        return Err(Error::invalid_input(format!(
            "mdl: invalid skin dimensions {skin_width}x{skin_height}"
        )));
    }
    if !(1..=131_072).contains(&num_verts) || !(1..=262_144).contains(&num_tris) || num_frames < 1 {
        return Err(Error::invalid_input(format!(
            "mdl: invalid counts verts={num_verts} tris={num_tris} frames={num_frames}"
        )));
    }
    if num_skins < 1 || num_skins > 4096 {
        return Err(Error::invalid_input(format!("mdl: invalid skin count {num_skins}")));
    }
    let skin_width = skin_width as usize;
    let skin_height = skin_height as usize;
    let num_verts = num_verts as usize;
    let num_tris = num_tris as usize;
    let pixel_bytes = skin_width
        .checked_mul(skin_height)
        .ok_or_else(|| Error::invalid_input("mdl: skin dimensions overflow"))?;
    let mut warnings = Vec::new();
    let mut first_skin: Option<Vec<u8>> = None;
    for skin_index in 0..num_skins {
        let group = reader.read_i32("skin group")?;
        match group {
            0 => {
                let pixels = reader.take(pixel_bytes, "skin pixels")?.to_vec();
                if skin_index == 0 {
                    first_skin = Some(pixels);
                }
            }
            1 => {
                let frame_count = reader.read_i32("skin group frame count")?;
                if !(1..=1024).contains(&frame_count) {
                    return Err(Error::invalid_input(format!(
                        "mdl: skin {skin_index} has invalid group frame count {frame_count}"
                    )));
                }
                for _ in 0..frame_count {
                    let _time = reader.read_f32("skin group frame time")?;
                }
                for frame in 0..frame_count {
                    let frame_type = reader.read_i32("skin group frame type")?;
                    if frame_type != 0 {
                        return Err(Error::invalid_input(format!(
                            "mdl: skin {skin_index} group frame {frame} has unsupported type {frame_type}"
                        )));
                    }
                    let pixels = reader.take(pixel_bytes, "skin group frame pixels")?.to_vec();
                    if skin_index == 0 && frame == 0 {
                        first_skin = Some(pixels);
                    }
                }
            }
            other => {
                return Err(Error::invalid_input(format!(
                    "mdl: skin {skin_index} has unsupported group type {other}"
                )));
            }
        }
    }
    let skin_pixels = first_skin.ok_or_else(|| Error::invalid_input("mdl: model has no skin pixels"))?;
    let mut st_vertices = Vec::with_capacity(num_verts);
    for _ in 0..num_verts {
        let on_seam = reader.read_i32("texture coordinate onseam")?;
        let s = reader.read_i32("texture coordinate s")?;
        let t = reader.read_i32("texture coordinate t")?;
        st_vertices.push(MdlStVertex {
            on_seam: on_seam != 0,
            s,
            t,
        });
    }
    let mut triangles = Vec::with_capacity(num_tris);
    for index in 0..num_tris {
        let faces_front = reader.read_i32("triangle facesfront")?;
        let a = reader.read_i32("triangle vertex a")?;
        let b = reader.read_i32("triangle vertex b")?;
        let c = reader.read_i32("triangle vertex c")?;
        if a < 0 || b < 0 || c < 0 || a as usize >= num_verts || b as usize >= num_verts || c as usize >= num_verts {
            return Err(Error::invalid_input(format!(
                "mdl: triangle {index} references a vertex outside 0..{num_verts}"
            )));
        }
        triangles.push(MdlTriangle {
            faces_front: faces_front != 0,
            vertices: [a as usize, b as usize, c as usize],
        });
    }

    let frame_type = reader.read_i32("frame type")?;
    match frame_type {
        0 => {}
        1 => {
            let subframes = reader.read_i32("frame group count")?;
            if !(1..=1024).contains(&subframes) {
                return Err(Error::invalid_input(format!(
                    "mdl: frame group has invalid subframe count {subframes}"
                )));
            }
            let _min = reader.take(4, "frame group min")?;
            let _max = reader.take(4, "frame group max")?;
            for _ in 0..subframes {
                let _time = reader.read_f32("frame group time")?;
            }
            if subframes > 1 {
                warnings.push(format!(
                    "mdl: group frame contains {subframes} subframes; only the first subframe was imported"
                ));
            }
        }
        other => return Err(Error::invalid_input(format!("mdl: unsupported frame type {other}"))),
    };
    let _bbox_min = reader.take(4, "frame bbox min")?;
    let _bbox_max = reader.take(4, "frame bbox max")?;
    let _frame_name = reader.take(16, "frame name")?;
    let packed = reader.take(num_verts * 4, "frame vertices")?;
    let mut positions = Vec::with_capacity(num_verts);
    for vertex_index in 0..num_verts {
        let offset = vertex_index * 4;
        let px = packed[offset] as f32 * scale[0] + translate[0];
        let py = packed[offset + 1] as f32 * scale[1] + translate[1];
        let pz = packed[offset + 2] as f32 * scale[2] + translate[2];
        // Quake Z-up right-handed to document Y-up right-handed.
        positions.push([px, pz, -py]);
    }
    if num_frames > 1 {
        warnings.push(format!(
            "mdl: {num_frames} animation frames are present; only frame 0 was imported as a static mesh"
        ));
    }
    if num_skins > 1 {
        warnings.push(format!("mdl: {num_skins} skins are declared; only the first skin is bound"));
    }
    Ok(MdlFile {
        skin_width,
        skin_height,
        skin_pixels,
        st_vertices,
        triangles,
        positions,
        warnings,
    })
}

fn default_palette() -> Vec<u8> {
    let mut palette = vec![0u8; 256 * 3];
    for index in 0..256usize {
        let r = ((index >> 5) & 7) as u8 * 36;
        let g = ((index >> 2) & 7) as u8 * 36;
        let b = (index & 3) as u8 * 85;
        palette[index * 3] = r;
        palette[index * 3 + 1] = g;
        palette[index * 3 + 2] = b;
    }
    palette
}

fn decode_skin_png(
    pixels: &[u8],
    width: usize,
    height: usize,
    palette: &[u8],
) -> Result<Vec<u8>, Error> {
    let mut rgba = Vec::with_capacity(width * height * 4);
    for index in pixels {
        let entry = *index as usize * 3;
        rgba.extend_from_slice(&[palette[entry], palette[entry + 1], palette[entry + 2], 255]);
    }
    data_binary_png::encode_png(width as u32, height as u32, &rgba)
        .map_err(|error| Error::invalid_input(format!("mdl: failed to encode skin texture: {error}")))
}

fn import_mdl_parsed(
    file: MdlFile,
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
) -> Result<(MeshDocument, ImportReport), Error> {
    let mut report = ImportReport::default();
    report.warnings = file.warnings;
    let mut map = resources.clone();
    let palette_bytes = find_resource("palette.lmp", &map)
        .or_else(|| find_resource("gfx/palette.lmp", &map))
        .map(|bytes| bytes.to_vec());
    let palette = match palette_bytes {
        Some(bytes) if bytes.len() >= 768 => bytes[..768].to_vec(),
        Some(_) => {
            if strict {
                return Err(Error::invalid_input(
                    "mdl: palette.lmp is shorter than the required 768 bytes",
                ));
            }
            report
                .warnings
                .push("mdl: palette.lmp is shorter than 768 bytes; a generated preview palette was used".to_string());
            default_palette()
        }
        None => {
            if strict {
                return Err(Error::invalid_input(
                    "mdl: palette.lmp was not provided for the embedded 8-bit skin",
                ));
            }
            report
                .warnings
                .push("mdl: palette.lmp was not provided; a generated preview palette was used".to_string());
            default_palette()
        }
    };
    let png = decode_skin_png(&file.skin_pixels, file.skin_width, file.skin_height, &palette)?;
    map.insert(SKIN_PNG_KEY.to_string(), png);
    let mut document = MeshDocument::new();
    let material_slot = add_static_material(
        &mut document,
        &mut report,
        &map,
        &StaticMaterialSpec {
            name: "mdl_skin",
            base_linear: srgb_rgba_to_linear([1.0, 1.0, 1.0], 1.0),
            roughness: 0.75,
            double_sided: true,
            texture_uri: Some(SKIN_PNG_KEY),
        },
    )?;

    let mut mesh = Mesh::new();
    let mut local_map: BTreeMap<usize, VertexId> = BTreeMap::new();
    let mut normals: Vec<CornerNormal> = Vec::new();
    let mut uvs: Vec<CornerUv> = Vec::new();
    let mut faces = 0usize;
    let mut skipped_degenerate = 0usize;
    for (triangle_index, triangle) in file.triangles.iter().enumerate() {
        if triangle.vertices[0] == triangle.vertices[1]
            || triangle.vertices[1] == triangle.vertices[2]
            || triangle.vertices[0] == triangle.vertices[2]
        {
            if strict {
                return Err(Error::invalid_input(format!(
                    "mdl: triangle {triangle_index} reuses a vertex and is degenerate"
                )));
            }
            skipped_degenerate += 1;
            continue;
        }
        // Quake alias models store clockwise front faces; reverse the corners
        // so the document receives counter-clockwise faces and outward normals.
        let order = [0usize, 2, 1];
        let mut ids = [VertexId(0); 3];
        for (doc_corner, source_corner) in order.iter().enumerate() {
            let source = triangle.vertices[*source_corner];
            let id = if let Some(existing) = local_map.get(&source) {
                *existing
            } else {
                let id = mesh.add_vertex(file.positions[source]);
                local_map.insert(source, id);
                id
            };
            ids[doc_corner] = id;
        }
        let p0 = file.positions[triangle.vertices[order[0]]];
        let p1 = file.positions[triangle.vertices[order[1]]];
        let p2 = file.positions[triangle.vertices[order[2]]];
        let edge1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let edge2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
        let cross = [
            edge1[1] * edge2[2] - edge1[2] * edge2[1],
            edge1[2] * edge2[0] - edge1[0] * edge2[2],
            edge1[0] * edge2[1] - edge1[1] * edge2[0],
        ];
        let length = (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
        if length <= 1.0e-8 {
            if strict {
                return Err(Error::invalid_input(format!("mdl: triangle {triangle_index} is degenerate")));
            }
            skipped_degenerate += 1;
            continue;
        }
        let normal = [cross[0] / length, cross[1] / length, cross[2] / length];
        let face = mesh
            .add_face(&ids)
            .map_err(|error| Error::invalid_input(format!("mdl: triangle {triangle_index}: {}", error.message)))?;
        mesh.set_material(face, material_slot)?;
        for (doc_corner, source_corner) in order.iter().enumerate() {
            normals.push(CornerNormal { face, corner: doc_corner as u32, normal });
            let source_vertex = triangle.vertices[*source_corner];
            let st = &file.st_vertices[source_vertex];
            let s = st.s + if st.on_seam && !triangle.faces_front { (file.skin_width / 2) as i32 } else { 0 };
            let u = (s as f32 + 0.5) / file.skin_width as f32;
            let v = 1.0 - (st.t as f32 + 0.5) / file.skin_height as f32;
            uvs.push(CornerUv { face, corner: doc_corner as u32, uv: [u, v] });
        }
        faces += 1;
    }
    if faces == 0 {
        return Err(Error::invalid_input("mdl: model has no renderable triangles"));
    }
    if !normals.is_empty() {
        mesh.set_corner_normals(&normals)?;
    }
    if !uvs.is_empty() {
        mesh.set_corner_uvs(&uvs)?;
    }
    let mut used_definitions = BTreeSet::new();
    let mut used_objects = BTreeSet::new();
    let definition_name = dedupe_name("mdl_model", &used_definitions);
    used_definitions.insert(definition_name.clone());
    let object_name = dedupe_name("mdl_model", &used_objects);
    used_objects.insert(object_name.clone());
    let definition = document.add_definition(&definition_name, mesh)?;
    document.add_object(&object_name, definition, Affine3::IDENTITY)?;
    if skipped_degenerate > 0 {
        report
            .warnings
            .push(format!("mdl: skipped {skipped_degenerate} degenerate triangle(s)"));
    }
    report.definitions = document.definitions().len();
    report.objects = document.objects().len();
    report.materials = document.materials().len();
    report.vertices = document.definitions().iter().map(|entry| entry.mesh.vertices().count()).sum();
    report.faces = faces;
    report.uv_corners = uvs.len();
    report.textures = document.textures().len();
    Ok((document, report))
}

/// Imports one Quake I `.mdl` static first frame into a fresh project.
pub(crate) fn import_mdl_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let file = parse_mdl(bytes)?;
    let map = resource_map(root, resources);
    import_mdl_parsed(file, &map, strict)
}