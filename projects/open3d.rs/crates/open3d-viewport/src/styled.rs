//! Styled rendering passes over the neutral mesh document and Open3D styling.
//!
//! The neutral viewport owns projection, picking and the base passes. This
//! module adds the product's stylised material pass: per-material cel-shading
//! classes, texture channels with explicit samplers, authored custom normals
//! and controllable outlines by material, face group and view distance.
//! Geometry is rasterised once into buffers; every pass shades those buffers
//! deterministically so pixel tests can be computed by hand.

use std::collections::BTreeMap;

use geometry::{Vec3, add3, cross3, dot3, length3, lerp3, normalize3, scale3, sub3};
use media_image::Bitmap;
use media_mesh::{DefinitionId, MeshDocument};
use media_types::Error;
use media_viewport::{Camera, Framing, Pass, Projection, ReviewOptions, NO_MATERIAL, NO_OBJECT};
use open3d_document::style::{
    FilterMode, MaterialStyle, OutlineSeams, OutlineStyle, Styling, TextureBinding, TextureUsageStyle, WrapMode,
};

const NO_GROUP: u32 = u32::MAX;
const TEXTURE_LIMITS: media_image::DecodeLimits = media_image::DecodeLimits::pixel_budget(1 << 24);

/// One pixel's geometry buffers produced by the styled rasteriser.
pub(crate) struct Buffers {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) depth: Vec<f32>,
    pub(crate) object_ids: Vec<u32>,
    pub(crate) materials: Vec<u16>,
    pub(crate) normals: Vec<Vec3>,
    pub(crate) tangents: Vec<Vec3>,
    pub(crate) uvs: Vec<[f32; 2]>,
    pub(crate) uv_covered: Vec<bool>,
    pub(crate) groups: Vec<u32>,
    pub(crate) covered: usize,
    pub(crate) extent_mm: f32,
}

/// One decoded texture binding for a slot.
struct ResolvedMap<'a> {
    bitmap: &'a Bitmap,
    binding: TextureBinding,
}

/// Per-slot resolved styles and maps shared by every pass.
struct SlotRender<'a> {
    style: MaterialStyle,
    base: Option<ResolvedMap<'a>>,
    normal: Option<ResolvedMap<'a>>,
    metallic_roughness: Option<ResolvedMap<'a>>,
    mask: Option<ResolvedMap<'a>>,
    emission: Option<ResolvedMap<'a>>,
    roughness: Option<ResolvedMap<'a>>,
    metallic: Option<ResolvedMap<'a>>,
    color: [f32; 4],
}

struct Scene<'a> {
    styling: &'a Styling,
    options: &'a ReviewOptions,
    camera: Camera,
    light: Vec3,
    view: Vec3,
    half: Vec3,
    ambient: f32,
    slots: Vec<SlotRender<'a>>,
    background: [u8; 3],
}

impl<'a> Scene<'a> {
    fn new(
        document: &'a MeshDocument,
        styling: &'a Styling,
        options: &'a ReviewOptions,
        camera: Camera,
        maps: &'a BTreeMap<u16, Bitmap>,
    ) -> Self {
        let light = normalize3(options.shade.light).unwrap_or([0.0, 1.0, 0.0]);
        let view = normalize3(sub3(camera.eye, camera.target)).unwrap_or([0.0, 0.0, 1.0]);
        let half = normalize3(add3(light, view)).unwrap_or(light);
        let ambient = options.shade.ambient.clamp(0.0, 1.0);
        let slots = document
            .materials()
            .iter()
            .enumerate()
            .map(|(index, slot)| {
                let slot_index = index as u16;
                let style = styling.style_for(slot_index);
                let resolve = |usage: TextureUsageStyle| -> Option<ResolvedMap<'a>> {
                    if let Some(binding) = styling.binding(slot_index, usage) {
                        return maps.get(&binding.texture).map(|bitmap| ResolvedMap { bitmap, binding: binding.clone() });
                    }
                    let neutral = match usage {
                        TextureUsageStyle::Base => slot.texture,
                        TextureUsageStyle::Normal => slot.normal_texture,
                        TextureUsageStyle::MetallicRoughness => slot.metallic_roughness_texture,
                        _ => None,
                    }?;
                    let binding = TextureBinding {
                        texture: neutral,
                        wrap_u: WrapMode::Repeat,
                        wrap_v: WrapMode::Repeat,
                        filter: FilterMode::Linear,
                        channel: None,
                    };
                    maps.get(&neutral).map(|bitmap| ResolvedMap { bitmap, binding })
                };
                SlotRender {
                    style,
                    base: resolve(TextureUsageStyle::Base),
                    normal: resolve(TextureUsageStyle::Normal),
                    metallic_roughness: resolve(TextureUsageStyle::MetallicRoughness),
                    mask: resolve(TextureUsageStyle::Mask),
                    emission: resolve(TextureUsageStyle::Emission),
                    roughness: resolve(TextureUsageStyle::Roughness),
                    metallic: resolve(TextureUsageStyle::Metallic),
                    color: parse_color_linear(&slot.color).unwrap_or([0.5, 0.5, 0.5, 1.0]),
                }
            })
            .collect();
        Self { styling, options, camera, light, view, half, ambient, slots, background: options.shade.background }
    }

    fn slot(&self, material: u16) -> Option<&SlotRender<'a>> {
        self.slots.get(material as usize)
    }

    fn material_outline(&self, groups: &GroupTable, slot: u16, group: u32) -> (OutlineStyle, u8) {
        let mut style = self.styling.outline_style();
        let mut priority = 0u8;
        if let Some(patch) = self.styling.material_outlines.get(&slot)
            && let Ok(updated) = patch.apply(&style)
        {
            style = updated;
            priority = 1;
        }
        if group != NO_GROUP
            && let Some(Some(index)) = groups.styling_index.get(group as usize)
            && let Some(entry) = self.styling.group_outlines.get(*index)
            && let Ok(updated) = entry.style.apply(&style)
        {
            style = updated;
            priority = 2;
        }
        (style, priority)
    }
}

fn decode_textures(document: &MeshDocument) -> BTreeMap<u16, Bitmap> {
    let mut maps = BTreeMap::new();
    for (index, texture) in document.textures().iter().enumerate() {
        let Ok(index) = u16::try_from(index)
        else {
            break;
        };
        if let Ok(decoded) = media_image::decode_png(&texture.bytes, TEXTURE_LIMITS) {
            maps.insert(index, decoded.bitmap);
        }
    }
    maps
}

/// Face-group identity table: every named group gets a stable id and optional
/// styling override index so seam detection works whether or not the group
/// carries an outline override.
struct GroupTable {
    styling_index: Vec<Option<usize>>,
    by_definition: BTreeMap<u32, BTreeMap<u32, u32>>,
}

fn group_table(document: &MeshDocument, styling: &Styling) -> GroupTable {
    let mut table = GroupTable { styling_index: Vec::new(), by_definition: BTreeMap::new() };
    for definition in document.definitions() {
        let definition_id = definition.id.0;
        let Some(mesh) = document.definition_mesh(definition.id)
        else {
            continue;
        };
        for (name, faces) in mesh.face_groups() {
            let style_index = styling
                .group_outlines
                .iter()
                .position(|entry| entry.definition == definition_id && entry.group == *name);
            let group_id = table.styling_index.len() as u32;
            table.styling_index.push(style_index);
            let map = table.by_definition.entry(definition_id).or_default();
            for face in faces {
                map.insert(face.0, group_id);
            }
        }
    }
    table
}

#[derive(Clone, Copy)]
struct ClipVertex {
    camera: Vec3,
    normal: Vec3,
    uv: Option<[f32; 2]>,
}

/// Rasterises the styled scene into per-pixel geometry buffers.
pub(crate) fn rasterize(
    document: &MeshDocument,
    styling: &Styling,
    groups: &GroupTable,
    camera: &Camera,
    width: u32,
    height: u32,
    options: &ReviewOptions,
) -> Result<Buffers, Error> {
    let framing = camera.framing(width, height)?;
    let pixels = (width as usize) * (height as usize);
    let maps = decode_textures(document);
    let scene = Scene::new(document, styling, options, *camera, &maps);
    let mut buffers = Buffers {
        width,
        height,
        depth: vec![f32::INFINITY; pixels],
        object_ids: vec![NO_OBJECT; pixels],
        materials: vec![NO_MATERIAL; pixels],
        normals: vec![[0.0; 3]; pixels],
        tangents: vec![[0.0; 3]; pixels],
        uvs: vec![[0.0; 2]; pixels],
        uv_covered: vec![false; pixels],
        groups: vec![NO_GROUP; pixels],
        covered: 0,
        extent_mm: length3(document.evaluated_world_bounds()?.size()).max(1.0),
    };
    for object in document.objects() {
        if !object.visible {
            continue;
        }
        let Some(mesh) = document.evaluated_mesh(object.definition)?
        else {
            continue;
        };
        let transform = object.transform;
        let mut positions: BTreeMap<u32, Vec3> = BTreeMap::new();
        for vertex in mesh.vertices() {
            positions.insert(vertex.id.0, transform.apply_point(vertex.position));
        }
        let mut incident: BTreeMap<u32, Vec<Vec3>> = BTreeMap::new();
        for face in mesh.faces() {
            let points: Vec<Vec3> = face.vertices.iter().filter_map(|id| positions.get(&id.0).copied()).collect();
            if points.len() < 3 {
                continue;
            }
            let normal = newell(&points);
            for id in &face.vertices {
                incident.entry(id.0).or_default().push(normal);
            }
        }
        let definition_normals = styling.normals.get(&object.definition.0);
        let definition_groups = groups.by_definition.get(&object.definition.0);
        for face in mesh.faces() {
            let points: Vec<Vec3> = face.vertices.iter().filter_map(|id| positions.get(&id.0).copied()).collect();
            if points.len() < 3 {
                continue;
            }
            let raw = newell(&points);
            let centroid = points.iter().fold([0.0f32; 3], |sum, point| [sum[0] + point[0], sum[1] + point[1], sum[2] + point[2]]);
            let centroid = scale3(centroid, 1.0 / points.len() as f32);
            let toward_camera = match camera.projection {
                Projection::Perspective { .. } => normalize3(sub3(camera.eye, centroid)),
                Projection::Orthographic { .. } => normalize3(sub3(camera.eye, camera.target)),
            };
            let flip = toward_camera.is_some_and(|view| dot3(raw, view) < 0.0);
            let Some(slot) = scene.slot(face.material)
            else {
                continue;
            };
            if flip && !slot.style.double_sided {
                continue;
            }
            let mut corners: Vec<ClipVertex> = Vec::with_capacity(face.vertices.len());
            for (corner, id) in face.vertices.iter().enumerate() {
                let Some(point) = positions.get(&id.0)
                else {
                    continue;
                };
                let authored = definition_normals.and_then(|normals| {
                    normals
                        .corners
                        .get(&(face.id.0, corner as u32))
                        .copied()
                        .or_else(|| normals.vertices.get(&id.0).copied())
                        .map(|normal| normalize3(transform.apply_vector(normal)).unwrap_or(normal))
                });
                let mut normal = authored.unwrap_or_else(|| {
                    smooth_normal(incident.get(&id.0).map_or(&[][..], Vec::as_slice), raw)
                });
                if flip {
                    normal = scale3(normal, -1.0);
                }
                corners.push(ClipVertex { camera: framing.camera_point(*point), normal, uv: mesh.corner_uv(face.id, corner) });
            }
            if corners.len() < 3 {
                continue;
            }
            let polygon = clip_polygon(corners, |vertex| -camera.near - vertex.camera[2]);
            let polygon = clip_polygon(polygon, |vertex| vertex.camera[2] + camera.far);
            if polygon.len() < 3 {
                continue;
            }
            let group = definition_groups.and_then(|definition| definition.get(&face.id.0).copied()).unwrap_or(NO_GROUP);
            for corner in 1..polygon.len() - 1 {
                raster_triangle(
                    &mut buffers,
                    &scene,
                    &framing,
                    polygon[0],
                    polygon[corner],
                    polygon[corner + 1],
                    object.id.0,
                    face.material,
                    group,
                    slot,
                );
            }
        }
    }
    Ok(buffers)
}

fn newell(points: &[Vec3]) -> Vec3 {
    let mut normal = [0.0f32; 3];
    for index in 0..points.len() {
        let a = points[index];
        let b = points[(index + 1) % points.len()];
        normal[0] += (a[1] - b[1]) * (a[2] + b[2]);
        normal[1] += (a[2] - b[2]) * (a[0] + b[0]);
        normal[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    normalize3(normal).unwrap_or([0.0, 0.0, 1.0])
}

fn smooth_normal(incident: &[Vec3], face: Vec3) -> Vec3 {
    let mut sum = [0.0f32; 3];
    for normal in incident {
        if dot3(*normal, face) >= 0.5 {
            sum = add3(sum, *normal);
        }
    }
    normalize3(sum).unwrap_or(face)
}

fn clip_polygon<F>(polygon: Vec<ClipVertex>, distance: F) -> Vec<ClipVertex>
where
    F: Fn(&ClipVertex) -> f32,
{
    let mut out = Vec::with_capacity(polygon.len() + 1);
    for index in 0..polygon.len() {
        let current = polygon[index];
        let next = polygon[(index + 1) % polygon.len()];
        let (dc, dn) = (distance(&current), distance(&next));
        if dc >= 0.0 {
            out.push(current);
        }
        if (dc >= 0.0) != (dn >= 0.0) {
            let span = dc - dn;
            let t = if span.abs() <= f32::EPSILON { 0.0 } else { (dc / span).clamp(0.0, 1.0) };
            let uv = match (current.uv, next.uv) {
                (Some(from), Some(to)) => Some([from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t]),
                _ => None,
            };
            let normal = normalize3(lerp3(current.normal, next.normal, t)).unwrap_or(current.normal);
            out.push(ClipVertex { camera: lerp3(current.camera, next.camera, t), normal, uv });
        }
    }
    out
}

fn camera_to_world(camera: &Camera, velocity: Vec3) -> Vec3 {
    let Some(basis) = camera.basis()
    else {
        return velocity;
    };
    add3(add3(scale3(basis.m.x, velocity[0]), scale3(basis.m.y, velocity[1])), scale3(basis.m.z, velocity[2]))
}

#[allow(clippy::too_many_arguments)]
fn raster_triangle(
    buffers: &mut Buffers,
    scene: &Scene<'_>,
    framing: &Framing,
    a: ClipVertex,
    b: ClipVertex,
    c: ClipVertex,
    object: u32,
    material: u16,
    group: u32,
    slot: &SlotRender<'_>,
) {
    let pa = framing.project_camera(a.camera);
    let pb = framing.project_camera(b.camera);
    let pc = framing.project_camera(c.camera);
    let area = (pb.screen[0] - pa.screen[0]) * (pc.screen[1] - pa.screen[1]) - (pb.screen[1] - pa.screen[1]) * (pc.screen[0] - pa.screen[0]);
    if area.abs() < 1e-6 {
        return;
    }
    let inverse_area = 1.0 / area;
    let min_x = pa.screen[0].min(pb.screen[0]).min(pc.screen[0]).floor().max(0.0) as i64;
    let max_x = pa.screen[0].max(pb.screen[0]).max(pc.screen[0]).ceil().min(buffers.width as f32) as i64;
    let min_y = pa.screen[1].min(pb.screen[1]).min(pc.screen[1]).floor().max(0.0) as i64;
    let max_y = pa.screen[1].max(pb.screen[1]).max(pc.screen[1]).ceil().min(buffers.height as f32) as i64;
    let width = buffers.width as usize;
    let tangent = match (a.uv, b.uv, c.uv) {
        (Some(ua), Some(ub), Some(uc)) => {
            let edge1 = sub3(b.camera, a.camera);
            let edge2 = sub3(c.camera, a.camera);
            let d1 = [ub[0] - ua[0], ub[1] - ua[1]];
            let d2 = [uc[0] - ua[0], uc[1] - ua[1]];
            let determinant = d1[0] * d2[1] - d2[0] * d1[1];
            if determinant.abs() > 1e-9 {
                let camera_tangent = scale3(sub3(scale3(edge1, d2[1]), scale3(edge2, d1[1])), 1.0 / determinant);
                camera_to_world(&scene.camera, camera_tangent)
            }
            else {
                [0.0, 0.0, 0.0]
            }
        }
        _ => [0.0, 0.0, 0.0],
    };
    for y in min_y..max_y {
        for x in min_x..max_x {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let w0 = ((pb.screen[0] - px) * (pc.screen[1] - py) - (pb.screen[1] - py) * (pc.screen[0] - px)) * inverse_area;
            let w1 = ((pc.screen[0] - px) * (pa.screen[1] - py) - (pc.screen[1] - py) * (pa.screen[0] - px)) * inverse_area;
            let w2 = 1.0 - w0 - w1;
            if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                continue;
            }
            let denominator = w0 * pa.inverse_w + w1 * pb.inverse_w + w2 * pc.inverse_w;
            if denominator <= 0.0 {
                continue;
            }
            let depth = (w0 * pa.depth * pa.inverse_w + w1 * pb.depth * pb.inverse_w + w2 * pc.depth * pc.inverse_w) / denominator;
            let index = y as usize * width + x as usize;
            if depth >= buffers.depth[index] {
                continue;
            }
            let interpolated = [
                (w0 * a.normal[0] * pa.inverse_w + w1 * b.normal[0] * pb.inverse_w + w2 * c.normal[0] * pc.inverse_w) / denominator,
                (w0 * a.normal[1] * pa.inverse_w + w1 * b.normal[1] * pb.inverse_w + w2 * c.normal[1] * pc.inverse_w) / denominator,
                (w0 * a.normal[2] * pa.inverse_w + w1 * b.normal[2] * pb.inverse_w + w2 * c.normal[2] * pc.inverse_w) / denominator,
            ];
            let normal = normalize3(interpolated).unwrap_or(a.normal);
            let uv = match (a.uv, b.uv, c.uv) {
                (Some(ua), Some(ub), Some(uc)) => {
                    let u = (w0 * ua[0] * pa.inverse_w + w1 * ub[0] * pb.inverse_w + w2 * uc[0] * pc.inverse_w) / denominator;
                    let v = (w0 * ua[1] * pa.inverse_w + w1 * ub[1] * pb.inverse_w + w2 * uc[1] * pc.inverse_w) / denominator;
                    Some([u, v])
                }
                _ => None,
            };
            let mut alpha = slot.color[3];
            if let (Some(uv), Some(base)) = (uv, slot.base.as_ref())
                && let Some(texel) = sample_bitmap(base.bitmap, &base.binding, uv)
            {
                alpha *= (texel[3] / 255.0).clamp(0.0, 1.0);
            }
            if alpha < slot.style.transparency_cutoff {
                continue;
            }
            if buffers.depth[index].is_infinite() {
                buffers.covered += 1;
            }
            buffers.depth[index] = depth;
            buffers.object_ids[index] = object;
            buffers.materials[index] = material;
            buffers.normals[index] = normal;
            buffers.tangents[index] = tangent;
            buffers.groups[index] = group;
            if let Some(uv) = uv {
                buffers.uvs[index] = uv;
                buffers.uv_covered[index] = true;
            }
            else {
                buffers.uv_covered[index] = false;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Texture sampling
// ---------------------------------------------------------------------------

fn wrap_unit(value: f32, mode: WrapMode) -> f32 {
    match mode {
        WrapMode::Repeat => value - value.floor(),
        WrapMode::Clamp => value.clamp(0.0, 1.0),
        WrapMode::Mirror => {
            let period = value.rem_euclid(2.0);
            if period > 1.0 { 2.0 - period } else { period }
        }
    }
}

fn wrap_index(index: i64, size: i64, mode: WrapMode) -> usize {
    if size <= 1 {
        return 0;
    }
    let wrapped = match mode {
        WrapMode::Repeat => index.rem_euclid(size),
        WrapMode::Clamp => index.clamp(0, size - 1),
        WrapMode::Mirror => {
            let period = size * 2;
            let m = index.rem_euclid(period);
            if m >= size { period - 1 - m } else { m }
        }
    };
    wrapped as usize
}

fn texel(bitmap: &Bitmap, x: usize, y: usize) -> [f32; 4] {
    let offset = (y * bitmap.width as usize + x) * 4;
    [
        f32::from(bitmap.rgba[offset]),
        f32::from(bitmap.rgba[offset + 1]),
        f32::from(bitmap.rgba[offset + 2]),
        f32::from(bitmap.rgba[offset + 3]),
    ]
}

/// Samples one RGBA texel in `0..=255` with the binding's wrap and filter.
pub(crate) fn sample_bitmap(bitmap: &Bitmap, binding: &TextureBinding, uv: [f32; 2]) -> Option<[f32; 4]> {
    if bitmap.width == 0 || bitmap.height == 0 || bitmap.rgba.len() < (bitmap.width as usize) * (bitmap.height as usize) * 4 {
        return None;
    }
    let width = bitmap.width as i64;
    let height = bitmap.height as i64;
    let u = wrap_unit(uv[0], binding.wrap_u);
    let v = wrap_unit(uv[1], binding.wrap_v);
    let fx = u * width as f32 - 0.5;
    let fy = (1.0 - v) * height as f32 - 0.5;
    match binding.filter {
        FilterMode::Nearest => {
            let ix = wrap_index(fx.round() as i64, width, binding.wrap_u);
            let iy = wrap_index(fy.round() as i64, height, binding.wrap_v);
            Some(texel(bitmap, ix, iy))
        }
        FilterMode::Linear => {
            let x0 = fx.floor() as i64;
            let y0 = fy.floor() as i64;
            let tx = fx - x0 as f32;
            let ty = fy - y0 as f32;
            let ix0 = wrap_index(x0, width, binding.wrap_u);
            let ix1 = wrap_index(x0 + 1, width, binding.wrap_u);
            let iy0 = wrap_index(y0, height, binding.wrap_v);
            let iy1 = wrap_index(y0 + 1, height, binding.wrap_v);
            let p00 = texel(bitmap, ix0, iy0);
            let p10 = texel(bitmap, ix1, iy0);
            let p01 = texel(bitmap, ix0, iy1);
            let p11 = texel(bitmap, ix1, iy1);
            let mut out = [0.0f32; 4];
            for axis in 0..4 {
                let top = p00[axis] * (1.0 - tx) + p10[axis] * tx;
                let bottom = p01[axis] * (1.0 - tx) + p11[axis] * tx;
                out[axis] = top * (1.0 - ty) + bottom * ty;
            }
            Some(out)
        }
    }
}

fn channel_value(texel: [f32; 4], channel: Option<char>, default: char) -> f32 {
    let index = match channel.unwrap_or(default) {
        'r' => 0,
        'g' => 1,
        'b' => 2,
        'a' => 3,
        _ => 0,
    };
    (texel[index] / 255.0).clamp(0.0, 1.0)
}

fn srgb_byte_to_linear(byte: u8) -> f32 {
    let value = f32::from(byte) / 255.0;
    if value <= 0.040_45 {
        value / 12.92
    }
    else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb_byte(value: f32) -> u8 {
    let value = value.clamp(0.0, 1.0);
    let srgb = if value <= 0.003_130_8 {
        12.92 * value
    }
    else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    };
    (srgb.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn parse_hex_bytes(text: &str) -> Option<[u8; 4]> {
    let hex = text.strip_prefix('#')?;
    let pair = |slice: &str| u8::from_str_radix(slice, 16).ok();
    match hex.len() {
        3 => Some([pair(&hex[0..1])? * 17, pair(&hex[1..2])? * 17, pair(&hex[2..3])? * 17, 255]),
        6 | 8 => {
            let r = pair(&hex[0..2])?;
            let g = pair(&hex[2..4])?;
            let b = pair(&hex[4..6])?;
            let a = if hex.len() == 8 { pair(&hex[6..8])? } else { 255 };
            Some([r, g, b, a])
        }
        _ => None,
    }
}

fn parse_color_linear(text: &str) -> Option<[f32; 4]> {
    let bytes = parse_hex_bytes(text)?;
    Some([
        srgb_byte_to_linear(bytes[0]),
        srgb_byte_to_linear(bytes[1]),
        srgb_byte_to_linear(bytes[2]),
        f32::from(bytes[3]) / 255.0,
    ])
}

// ---------------------------------------------------------------------------
// Shading
// ---------------------------------------------------------------------------

struct SurfaceSample {
    base: [f32; 3],
    alpha: f32,
    normal: Vec3,
    emission_map: [f32; 3],
    roughness: Option<f32>,
    metallic: Option<f32>,
}

fn surface_sample(
    scene: &Scene<'_>,
    buffers: &Buffers,
    index: usize,
    slot: &SlotRender<'_>,
) -> Option<(SurfaceSample, Option<TextureBinding>)> {
    let uv = if buffers.uv_covered[index] { Some(buffers.uvs[index]) } else { None };
    let mut base = [slot.color[0], slot.color[1], slot.color[2]];
    let mut alpha = slot.color[3];
    if let (Some(uv), Some(map)) = (uv, slot.base.as_ref())
        && let Some(texel) = sample_bitmap(map.bitmap, &map.binding, uv)
    {
        for axis in 0..3 {
            base[axis] *= srgb_byte_to_linear(texel[axis].round().clamp(0.0, 255.0) as u8);
        }
        alpha *= (texel[3] / 255.0).clamp(0.0, 1.0);
    }
    if let (Some(uv), Some(map)) = (uv, slot.mask.as_ref())
        && let Some(texel) = sample_bitmap(map.bitmap, &map.binding, uv)
    {
        let mask = channel_value(texel, map.binding.channel, 'r');
        let floor = slot.style.mask_floor.clamp(0.0, 1.0);
        let factor = floor + (1.0 - floor) * mask;
        for value in &mut base {
            *value *= factor;
        }
    }
    let mut normal = buffers.normals[index];
    if let (Some(uv), Some(map)) = (uv, slot.normal.as_ref())
        && let Some(texel) = sample_bitmap(map.bitmap, &map.binding, uv)
    {
        let tangent = buffers.tangents[index];
        if length3(tangent) > 1e-6
            && let Some(along_u) = normalize3(sub3(tangent, scale3(normal, dot3(normal, tangent))))
        {
            let along_v = cross3(normal, along_u);
            let tilted = add3(
                add3(
                    scale3(along_u, texel[0] / 255.0 * 2.0 - 1.0),
                    scale3(along_v, texel[1] / 255.0 * 2.0 - 1.0),
                ),
                scale3(normal, texel[2] / 255.0 * 2.0 - 1.0),
            );
            normal = normalize3(tilted).unwrap_or(normal);
        }
    }
    let mut emission_map = [0.0f32; 3];
    if let (Some(uv), Some(map)) = (uv, slot.emission.as_ref())
        && let Some(texel) = sample_bitmap(map.bitmap, &map.binding, uv)
    {
        for axis in 0..3 {
            emission_map[axis] = srgb_byte_to_linear(texel[axis].round().clamp(0.0, 255.0) as u8);
        }
    }
    let mut roughness = None;
    let mut metallic = None;
    if let (Some(uv), Some(map)) = (uv, slot.metallic_roughness.as_ref())
        && let Some(texel) = sample_bitmap(map.bitmap, &map.binding, uv)
    {
        roughness = Some((texel[1] / 255.0).clamp(0.04, 1.0));
        metallic = Some((texel[2] / 255.0).clamp(0.0, 1.0));
    }
    if let (Some(uv), Some(map)) = (uv, slot.roughness.as_ref())
        && let Some(texel) = sample_bitmap(map.bitmap, &map.binding, uv)
    {
        roughness = Some(channel_value(texel, map.binding.channel, 'r').clamp(0.04, 1.0));
    }
    if let (Some(uv), Some(map)) = (uv, slot.metallic.as_ref())
        && let Some(texel) = sample_bitmap(map.bitmap, &map.binding, uv)
    {
        metallic = Some(channel_value(texel, map.binding.channel, 'r'));
    }
    // The returned binding is the mask sampler when a mask map drove the
    // value, kept so callers can reason about which sampler took part.
    let mask_binding = slot.mask.as_ref().map(|map| map.binding.clone());
    let _ = scene;
    Some((
        SurfaceSample { base, alpha, normal, emission_map, roughness, metallic },
        mask_binding,
    ))
}

fn shade_toon(scene: &Scene<'_>, buffers: &Buffers, index: usize, slot: &SlotRender<'_>) -> [u8; 4] {
    let Some((sample, _)) = surface_sample(scene, buffers, index, slot)
    else {
        return rgb_byte(scene.background);
    };
    let normal = sample.normal;
    let facing = dot3(normal, scene.light).max(0.0);
    let (band, gain) = slot.style.ramp_gain(facing);
    let shadowed = band + 1 < slot.style.band_gains.len();
    let tint = if shadowed { slot.style.shadow_tint } else { [1.0, 1.0, 1.0] };
    let mut rgb = [sample.base[0] * gain * tint[0], sample.base[1] * gain * tint[1], sample.base[2] * gain * tint[2]];
    let rim = slot.style.rim_strength
        * (1.0 - dot3(normal, scene.view).abs().clamp(0.0, 1.0)).max(0.0).powf(slot.style.rim_power);
    let specular = slot.style.specular_strength * dot3(normal, scene.half).max(0.0).powf(slot.style.specular_power);
    let backlight = slot.style.backlight * dot3(normal, scale3(scene.light, -1.0)).max(0.0);
    let emission_scale = slot.style.emission_strength;
    for axis in 0..3 {
        rgb[axis] += slot.style.rim_color[axis] * rim;
        rgb[axis] += slot.style.specular_color[axis] * specular;
        rgb[axis] += slot.style.backlight_color[axis] * backlight;
        rgb[axis] += slot.style.emission[axis] * emission_scale + sample.emission_map[axis] * emission_scale;
    }
    let _ = sample.alpha;
    [
        linear_to_srgb_byte(rgb[0]),
        linear_to_srgb_byte(rgb[1]),
        linear_to_srgb_byte(rgb[2]),
        255,
    ]
}

fn shade_material(scene: &Scene<'_>, buffers: &Buffers, index: usize, slot: &SlotRender<'_>) -> [u8; 4] {
    let Some((sample, _)) = surface_sample(scene, buffers, index, slot)
    else {
        return rgb_byte(scene.background);
    };
    let normal = sample.normal;
    let facing = dot3(normal, scene.light).max(0.0);
    let intensity = scene.ambient + (1.0 - scene.ambient) * facing;
    let mut rgb = [sample.base[0] * intensity, sample.base[1] * intensity, sample.base[2] * intensity];
    let metallic = sample.metallic.unwrap_or(0.0);
    let roughness = sample.roughness;
    if let Some(roughness) = roughness {
        let shininess = (2.0 / roughness.powi(4) - 2.0).clamp(1.0, 2048.0);
        let specular = dot3(normal, scene.half).max(0.0).powf(shininess);
        for axis in 0..3 {
            let albedo = rgb[axis] * (1.0 - metallic * 0.85);
            let tint = sample.base[axis] * metallic + 0.04 * (1.0 - metallic);
            rgb[axis] = albedo + specular * tint;
        }
    }
    else if metallic > 0.0 {
        for axis in 0..3 {
            rgb[axis] *= 1.0 - metallic * 0.85;
        }
    }
    let specular = slot.style.specular_strength * dot3(normal, scene.half).max(0.0).powf(slot.style.specular_power);
    let emission_scale = slot.style.emission_strength;
    for axis in 0..3 {
        rgb[axis] += slot.style.specular_color[axis] * specular;
        rgb[axis] += slot.style.emission[axis] * emission_scale + sample.emission_map[axis] * emission_scale;
    }
    let alpha = sample.alpha.clamp(0.0, 1.0);
    if alpha < 1.0 {
        let background = [
            srgb_byte_to_linear(scene.background[0]),
            srgb_byte_to_linear(scene.background[1]),
            srgb_byte_to_linear(scene.background[2]),
        ];
        for axis in 0..3 {
            rgb[axis] = rgb[axis] * alpha + background[axis] * (1.0 - alpha);
        }
    }
    [
        linear_to_srgb_byte(rgb[0]),
        linear_to_srgb_byte(rgb[1]),
        linear_to_srgb_byte(rgb[2]),
        255,
    ]
}

fn rgb_byte(color: [u8; 3]) -> [u8; 4] {
    [color[0], color[1], color[2], 255]
}

fn shade_clay(scene: &Scene<'_>, buffers: &Buffers, index: usize, checkbox: Option<[u8; 3]>) -> [u8; 4] {
    if buffers.object_ids[index] == NO_OBJECT {
        return rgb_byte(scene.background);
    }
    let base = checkbox.unwrap_or(scene.options.shade.clay);
    let facing = dot3(buffers.normals[index], scene.light).max(0.0);
    let intensity = scene.ambient + (1.0 - scene.ambient) * facing;
    [
        (f32::from(base[0]) * intensity).clamp(0.0, 255.0).round() as u8,
        (f32::from(base[1]) * intensity).clamp(0.0, 255.0).round() as u8,
        (f32::from(base[2]) * intensity).clamp(0.0, 255.0).round() as u8,
        255,
    ]
}

fn shade_normals(buffers: &Buffers, index: usize) -> [u8; 4] {
    if buffers.object_ids[index] == NO_OBJECT {
        return [0, 0, 0, 255];
    }
    let normal = buffers.normals[index];
    [
        (normal[0] * 127.5 + 127.5).round().clamp(0.0, 255.0) as u8,
        (normal[1] * 127.5 + 127.5).round().clamp(0.0, 255.0) as u8,
        (normal[2] * 127.5 + 127.5).round().clamp(0.0, 255.0) as u8,
        255,
    ]
}

// ---------------------------------------------------------------------------
// Outlines
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum EdgeKind {
    Silhouette = 0,
    Object = 1,
    Material = 2,
    Group = 3,
}

impl EdgeKind {
    fn allowed(self, seams: OutlineSeams) -> bool {
        match seams {
            OutlineSeams::Silhouette => self == EdgeKind::Silhouette,
            OutlineSeams::Objects => (self as u8) <= EdgeKind::Object as u8,
            OutlineSeams::Materials => (self as u8) <= EdgeKind::Material as u8,
            OutlineSeams::Groups => true,
        }
    }
}

fn classify_edge(buffers: &Buffers, index: usize, nx: i64, ny: i64) -> Option<EdgeKind> {
    let width = buffers.width as i64;
    let height = buffers.height as i64;
    if nx < 0 || ny < 0 || nx >= width || ny >= height {
        return Some(EdgeKind::Silhouette);
    }
    let neighbor = ny as usize * buffers.width as usize + nx as usize;
    if buffers.object_ids[neighbor] == NO_OBJECT {
        return Some(EdgeKind::Silhouette);
    }
    if buffers.object_ids[neighbor] != buffers.object_ids[index] {
        return Some(EdgeKind::Object);
    }
    if buffers.materials[neighbor] != buffers.materials[index] {
        return Some(EdgeKind::Material);
    }
    if buffers.groups[neighbor] != buffers.groups[index] {
        return Some(EdgeKind::Group);
    }
    None
}

fn depth_allows(style: &OutlineStyle, depth: f32) -> bool {
    if !depth.is_finite() {
        return false;
    }
    if let Some(min) = style.min_depth
        && depth < min
    {
        return false;
    }
    if let Some(max) = style.max_depth
        && depth > max
    {
        return false;
    }
    true
}

fn outline_width(style: &OutlineStyle, depth: f32) -> i64 {
    if style.width <= 0.0 {
        return 0;
    }
    let factor = if style.distance_scale > 0.0 {
        (style.reference_distance / depth.max(1e-3)).powf(style.distance_scale).clamp(0.25, 2.0)
    }
    else {
        1.0
    };
    ((style.width * factor).round() as i64).clamp(1, 8)
}

fn draw_outlines(scene: &Scene<'_>, groups: &GroupTable, buffers: &Buffers, image: &mut [u8]) {
    let width = buffers.width as i64;
    let height = buffers.height as i64;
    for y in 0..height {
        for x in 0..width {
            let index = y as usize * width as usize + x as usize;
            if buffers.object_ids[index] == NO_OBJECT {
                continue;
            }
            let (style, priority) = scene.material_outline(groups, buffers.materials[index], buffers.groups[index]);
            if !style.enabled || style.width <= 0.0 || !depth_allows(&style, buffers.depth[index]) {
                continue;
            }
            let mut chosen: Option<(OutlineStyle, i64, u8)> = None;
            for (dx, dy) in [(1i64, 0i64), (-1, 0), (0, 1), (0, -1)] {
                let Some(kind) = classify_edge(buffers, index, x + dx, y + dy)
                else {
                    continue;
                };
                if !kind.allowed(style.seams) {
                    continue;
                }
                let nx = x + dx;
                let ny = y + dy;
                // When both sides write the same seam, the higher priority
                // override (group then material) owns it, so processing order
                // never decides the ink colour.
                let mut candidate = (style.clone(), priority);
                if nx >= 0 && ny >= 0 && nx < width && ny < height {
                    let neighbor = ny as usize * width as usize + nx as usize;
                    if buffers.object_ids[neighbor] != NO_OBJECT {
                        let (other, other_priority) =
                            scene.material_outline(groups, buffers.materials[neighbor], buffers.groups[neighbor]);
                        // A part whose outline is switched off suppresses the
                        // seam on its side, so adjacent parts do not show a
                        // one-sided line.
                        if !other.enabled || !depth_allows(&other, buffers.depth[neighbor]) {
                            continue;
                        }
                        if other_priority > priority {
                            candidate = (other, other_priority);
                        }
                    }
                }
                if !candidate.0.enabled || !depth_allows(&candidate.0, buffers.depth[index]) {
                    continue;
                }
                let width_px = outline_width(&candidate.0, buffers.depth[index]);
                if width_px == 0 {
                    continue;
                }
                let better = match &chosen {
                    None => true,
                    Some((_, current_width, current_priority)) => {
                        candidate.1 > *current_priority || (candidate.1 == *current_priority && width_px > *current_width)
                    }
                };
                if better {
                    chosen = Some((candidate.0, width_px, candidate.1));
                }
            }
            if let Some((edge_style, width_px, _)) = chosen {
                let half = width_px / 2;
                for oy in 0..width_px {
                    for ox in 0..width_px {
                        let px = x + ox - half;
                        let py = y + oy - half;
                        if px < 0 || py < 0 || px >= width || py >= height {
                            continue;
                        }
                        let target = (py as usize * width as usize + px as usize) * 4;
                        image[target] = edge_style.color[0];
                        image[target + 1] = edge_style.color[1];
                        image[target + 2] = edge_style.color[2];
                        image[target + 3] = 255;
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------

/// Renders every styled pass for the requested pass set.
pub(crate) fn render_passes(
    document: &MeshDocument,
    styling: &Styling,
    camera: &Camera,
    width: u32,
    height: u32,
    options: &ReviewOptions,
) -> Result<BTreeMap<Pass, Vec<u8>>, Error> {
    let groups = group_table(document, styling);
    let buffers = rasterize(document, styling, &groups, camera, width, height, options)?;
    let maps = decode_textures(document);
    let scene = Scene::new(document, styling, options, *camera, &maps);
    let pixels = buffers.depth.len();
    let mut images = BTreeMap::new();
    let empty_slot: SlotRender<'_> = SlotRender {
        style: MaterialStyle::default(),
        base: None,
        normal: None,
        metallic_roughness: None,
        mask: None,
        emission: None,
        roughness: None,
        metallic: None,
        color: [0.5, 0.5, 0.5, 1.0],
    };
    for pass in &options.passes {
        let image = match pass {
            Pass::Material => {
                let mut image = Vec::with_capacity(pixels * 4);
                for index in 0..pixels {
                    if buffers.object_ids[index] == NO_OBJECT {
                        image.extend_from_slice(&rgb_byte(scene.background));
                        continue;
                    }
                    let slot = scene.slot(buffers.materials[index]).unwrap_or(&empty_slot);
                    image.extend_from_slice(&shade_material(&scene, &buffers, index, slot));
                }
                image
            }
            Pass::Toon => {
                let mut image = Vec::with_capacity(pixels * 4);
                for index in 0..pixels {
                    if buffers.object_ids[index] == NO_OBJECT {
                        image.extend_from_slice(&rgb_byte(scene.background));
                        continue;
                    }
                    let slot = scene.slot(buffers.materials[index]).unwrap_or(&empty_slot);
                    image.extend_from_slice(&shade_toon(&scene, &buffers, index, slot));
                }
                draw_outlines(&scene, &groups, &buffers, &mut image);
                image
            }
            Pass::Normals if styling.has_custom_normals() => {
                let mut image = Vec::with_capacity(pixels * 4);
                for index in 0..pixels {
                    image.extend_from_slice(&shade_normals(&buffers, index));
                }
                image
            }
            Pass::Clay if styling.has_custom_normals() => {
                let mut image = Vec::with_capacity(pixels * 4);
                for index in 0..pixels {
                    image.extend_from_slice(&shade_clay(&scene, &buffers, index, None));
                }
                image
            }
            Pass::Checker if styling.has_custom_normals() => {
                let mut image = Vec::with_capacity(pixels * 4);
                for index in 0..pixels {
                    let base = if buffers.uv_covered[index] {
                        let uv = buffers.uvs[index];
                        let cell = (uv[0] * 8.0).floor() as i32 + (uv[1] * 8.0).floor() as i32;
                        Some(if cell.rem_euclid(2) == 0 { options.shade.clay } else { options.shade.checker })
                    }
                    else {
                        None
                    };
                    image.extend_from_slice(&shade_clay(&scene, &buffers, index, base.filter(|_| buffers.object_ids[index] != NO_OBJECT)));
                }
                image
            }
            _ => continue,
        };
        images.insert(*pass, image);
    }
    Ok(images)
}

/// Picks one pixel from the styled buffers; custom normals answer the pick normal.
pub(crate) fn pick_from_styled(
    document: &MeshDocument,
    styling: &Styling,
    camera: &Camera,
    width: u32,
    height: u32,
    x: u32,
    y: u32,
) -> Result<(u32, u16, f32, Vec3, Option<[f32; 2]>), Error> {
    let options = ReviewOptions::default();
    let groups = group_table(document, styling);
    let buffers = rasterize(document, styling, &groups, camera, width, height, &options)?;
    let index = y as usize * width as usize + x as usize;
    let object = buffers.object_ids[index];
    if object == NO_OBJECT {
        return Ok((NO_OBJECT, NO_MATERIAL, f32::INFINITY, [0.0; 3], None));
    }
    let uv = if buffers.uv_covered[index] { Some(buffers.uvs[index]) } else { None };
    Ok((object, buffers.materials[index], buffers.depth[index], buffers.normals[index], uv))
}

