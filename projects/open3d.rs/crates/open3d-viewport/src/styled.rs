//! Product stylised overlay over the Boost authoritative frame.
//!
//! The neutral viewport owns projection, culling, MASK discard, blending,
//! picking and the base passes in one visibility evaluation. This module adds
//! the product's material styling on top of that frame: per-material cel
//! classes, texture channels with explicit samplers, authored custom normals
//! and controllable outlines by material, face group and view distance.
//!
//! Visibility, coverage, object id, material, depth, normal, UV and tangent are
//! read from the single [`Frame`] the Boost evaluator produced; this module
//! never rasterises a second copy of the scene, decides its own depth or emits
//! its own pick target. Outline decoration only annotates pixels the real
//! geometry already reached; it never writes a second surface.

use std::collections::BTreeMap;

use geometry::{Vec3, add3, cross3, dot3, length3, normalize3, scale3, sub3};
use media_image::Bitmap;
use media_mesh::MeshDocument;
use media_types::Error;

/// Resident texture registry held across consecutive frames of the same subject.
///
/// A hot frame must not decode the same embedded texture twice: a miss decodes
/// once and fills a resident slot, a hit hands back the resident bitmap. The
/// three counts mirror the shared registry split between decode, upload and
/// cache-hit readback; resident bytes are the decoded RG8A payload the session
/// keeps between frames.
#[derive(Clone, Debug, Default)]
pub(crate) struct TextureRegistry {
    entries: BTreeMap<u16, Bitmap>,
    decoded: u32,
    uploaded: u32,
    readbacks: u32,
}

/// Decode / upload / readback counters plus resident payload bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TextureUsage {
    pub decoded: u32,
    pub uploaded: u32,
    pub readbacks: u32,
    pub resident_bytes: usize,
}

impl TextureRegistry {
    /// Ensures a resident bitmap for the index; a hit bumps the readback count,
    /// a miss decodes once and fills the slot. Returns false when the bytes
    /// could not be decoded.
    fn ensure(&mut self, index: u16, bytes: &[u8]) -> bool {
        if self.entries.contains_key(&index) {
            self.readbacks += 1;
            return true;
        }
        let Some(decoded) = media_image::decode_png(bytes, TEXTURE_LIMITS).ok() else { return false };
        self.entries.insert(index, decoded.bitmap);
        self.decoded += 1;
        self.uploaded += 1;
        true
    }

    fn bitmap(&self, index: u16) -> Option<&Bitmap> {
        self.entries.get(&index)
    }

    pub(crate) fn usage(&self) -> TextureUsage {
        TextureUsage {
            decoded: self.decoded,
            uploaded: self.uploaded,
            readbacks: self.readbacks,
            resident_bytes: self.entries.values().map(|bitmap| bitmap.rgba.len()).sum(),
        }
    }
}

/// Resolves every embedded texture through the resident registry; misses decode,
/// hits return the resident bitmap without touching the source bytes.
fn resolve_textures<'a>(document: &MeshDocument, registry: &'a mut TextureRegistry) -> BTreeMap<u16, &'a Bitmap> {
    let mut kept: Vec<u16> = Vec::new();
    for (index, texture) in document.textures().iter().enumerate() {
        let Ok(index) = u16::try_from(index) else { break };
        if registry.ensure(index, &texture.bytes) {
            kept.push(index);
        }
    }
    kept.into_iter().filter_map(|index| registry.bitmap(index).map(|bitmap| (index, bitmap))).collect()
}
use media_viewport::microfacet::{DirectLight, ReflectionLobe, dielectric_f0, shade_direct};
use media_viewport::{Camera, Frame, Pass, ReviewOptions, NO_MATERIAL, NO_OBJECT};
use open3d_document::style::{
    FilterMode, MaterialStyle, OutlineStyle, ShadingClass, Styling, TextureBinding, TextureUsageStyle, WrapMode,
};

const NO_GROUP: u32 = u32::MAX;
const TEXTURE_LIMITS: media_image::DecodeLimits = media_image::DecodeLimits::pixel_budget(1 << 24);

/// One pixel's geometry channels, sourced from the Boost authoritative frame.
///
/// There is no second rasteriser here: every channel is the value the single
/// visibility evaluation recorded for that pixel.
pub(crate) struct Buffers {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) depth: Vec<f32>,
    pub(crate) object_ids: Vec<u32>,
    pub(crate) materials: Vec<u16>,
    pub(crate) normals: Vec<Vec3>,
    pub(crate) tangents: Vec<Vec3>,
    /// Tangent handedness sign per pixel: `+1`, `-1`, or `0` degenerate. The
    /// bitangent is `cross(normal, tangent) * sign`, so mirrored UVs keep
    /// their normal-map tilt mirrored instead of flipping the green axis.
    pub(crate) tangent_signs: Vec<f32>,
    /// Per-pixel unit view direction from the recorded world position toward
    /// the eye. A pinhole camera gives every pixel its own vector; a parallel
    /// camera gives the same vector at every pixel.
    pub(crate) views: Vec<Vec3>,
    pub(crate) uvs: Vec<[f32; 2]>,
    pub(crate) uv_covered: Vec<bool>,
    pub(crate) groups: Vec<u32>,
    pub(crate) covered: usize,
}

/// One decoded texture binding for a slot.
#[derive(Clone)]
struct ResolvedMap<'a> {
    bitmap: &'a Bitmap,
    binding: TextureBinding,
}

/// Per-slot resolved styles and maps shared by every pass.
#[derive(Clone)]
struct SlotRender<'a> {
    style: MaterialStyle,
    roughness_factor: Option<f32>,
    metallic_factor: Option<f32>,
    normal_scale: f32,
    base: Option<ResolvedMap<'a>>,
    normal: Option<ResolvedMap<'a>>,
    metallic_roughness: Option<ResolvedMap<'a>>,
    mask: Option<ResolvedMap<'a>>,
    emission: Option<ResolvedMap<'a>>,
    roughness: Option<ResolvedMap<'a>>,
    metallic: Option<ResolvedMap<'a>>,
    face_protect: Option<ResolvedMap<'a>>,
    hair_flow: Option<ResolvedMap<'a>>,
    hair_mask: Option<ResolvedMap<'a>>,
    bang_mask: Option<ResolvedMap<'a>>,
    color: [f32; 4],
}

struct Scene<'a> {
    styling: &'a Styling,
    options: &'a ReviewOptions,
    light: Vec3,
    ambient: f32,
    slots: Vec<SlotRender<'a>>,
    background: [u8; 3],
}

impl<'a> Scene<'a> {
    /// Soft terminator for a rectangular/area key light.
    fn facing(&self, dot: f32) -> f32 {
        let width = self.styling.display.as_ref().map_or(0.0, |display| display.rect_light_width);
        if width > 0.0 {
            ((dot + width) / (1.0 + width)).clamp(0.0, 1.0)
        } else {
            dot.max(0.0)
        }
    }

    /// Constant environment fill scaled by surface roughness.
    fn environment(&self, roughness: f32) -> [f32; 3] {
        let Some(env) = self.styling.display.as_ref().and_then(|display| display.environment) else {
            return [0.0; 3];
        };
        let weight = (1.0 - roughness).clamp(0.0, 1.0);
        [env[0] * weight, env[1] * weight, env[2] * weight]
    }

    fn new(
        document: &'a MeshDocument,
        styling: &'a Styling,
        options: &'a ReviewOptions,
        camera: Camera,
        maps: &'a BTreeMap<u16, &'a Bitmap>,
    ) -> Self {
        let light = normalize3(options.shade.light).unwrap_or([0.0, 1.0, 0.0]);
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
                    roughness_factor: slot.roughness_factor,
                    metallic_factor: slot.metallic_factor,
                    normal_scale: slot.normal_scale.unwrap_or(1.0),
                    base: resolve(TextureUsageStyle::Base),
                    normal: resolve(TextureUsageStyle::Normal),
                    metallic_roughness: resolve(TextureUsageStyle::MetallicRoughness),
                    mask: resolve(TextureUsageStyle::Mask),
                    emission: resolve(TextureUsageStyle::Emission),
                    roughness: resolve(TextureUsageStyle::Roughness),
                    metallic: resolve(TextureUsageStyle::Metallic),
                    face_protect: resolve(TextureUsageStyle::FaceProtect),
                    hair_flow: resolve(TextureUsageStyle::HairFlow),
                    hair_mask: resolve(TextureUsageStyle::HairMask),
                    bang_mask: resolve(TextureUsageStyle::BangMask),
                    color: parse_color_linear(&slot.color).unwrap_or([0.5, 0.5, 0.5, 1.0]),
                }
            })
            .collect();
        Self { styling, options, light, ambient, slots, background: options.shade.background }
    }

    /// Unit half vector between the scene light and one pixel's view vector.
    fn half(&self, view: Vec3) -> Vec3 {
        normalize3(add3(self.light, view)).unwrap_or(self.light)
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

impl Buffers {
    /// Reads every geometry channel for the shaded overlay from one frame.
    fn from_frame(frame: &Frame, document: &MeshDocument, groups: &GroupTable) -> Self {
        let pixels = frame.len();
        let mut buffers = Self {
            width: frame.width(),
            height: frame.height(),
            depth: vec![f32::INFINITY; pixels],
            object_ids: vec![NO_OBJECT; pixels],
            materials: vec![NO_MATERIAL; pixels],
            normals: vec![[0.0; 3]; pixels],
            tangents: vec![[0.0; 3]; pixels],
            tangent_signs: vec![0.0f32; pixels],
            views: vec![[0.0, 0.0, 1.0]; pixels],
            uvs: vec![[0.0; 2]; pixels],
            uv_covered: vec![false; pixels],
            groups: vec![NO_GROUP; pixels],
            covered: 0,
        };
        let definition_of: BTreeMap<u32, u32> =
            document.objects().iter().map(|object| (object.id.0, object.definition.0)).collect();
        for index in 0..pixels {
            if !frame.covered_at(index) {
                continue;
            }
            buffers.covered += 1;
            buffers.depth[index] = frame.depth_at(index);
            buffers.object_ids[index] = frame.object_at(index);
            buffers.materials[index] = frame.material_at(index);
            buffers.normals[index] = frame.normal_at(index);
            buffers.tangents[index] = frame.tangent_at(index);
            buffers.tangent_signs[index] = frame.tangent_sign_at(index);
            if let Some(view) = frame.view_direction_at(index) {
                buffers.views[index] = view;
            }
            if let Some(uv) = frame.uv_at(index) {
                buffers.uvs[index] = uv;
                buffers.uv_covered[index] = true;
            }
            let face = frame.face_at(index);
            buffers.groups[index] = definition_of
                .get(&buffers.object_ids[index])
                .and_then(|definition| groups.by_definition.get(definition))
                .and_then(|by_face| by_face.get(&face).copied())
                .unwrap_or(NO_GROUP);
        }
        buffers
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

pub(crate) fn srgb_byte_to_linear(byte: u8) -> f32 {
    let value = f32::from(byte) / 255.0;
    if value <= 0.040_45 {
        value / 12.92
    }
    else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

pub(crate) fn linear_to_srgb_byte(value: f32) -> u8 {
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

pub(crate) fn parse_color_linear(text: &str) -> Option<[f32; 4]> {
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
    protect: f32,
    flow: [f32; 2],
    hair_mask: f32,
    bang: f32,
    /// Surface region weight from the mask map (`1` when no mask is bound or UV
    /// is missing); scales the narrow reflection peak per pixel.
    region_weight: f32,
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
    let mut region_weight = 1.0f32;
    if let (Some(uv), Some(map)) = (uv, slot.mask.as_ref())
        && let Some(texel) = sample_bitmap(map.bitmap, &map.binding, uv)
    {
        let mask = channel_value(texel, map.binding.channel, 'r');
        region_weight = mask.clamp(0.0, 1.0);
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
            // Bitangent = cross(N, T) * sign: a mirrored UV layout flips the
            // interpolated tangent, so the handedness sign keeps the green
            // axis pointing along the surface's +V direction.
            let along_v = scale3(cross3(normal, along_u), buffers.tangent_signs[index]);
            let tilted = add3(
                add3(
                    scale3(along_u, (texel[0] / 255.0 * 2.0 - 1.0) * slot.normal_scale),
                    scale3(along_v, (texel[1] / 255.0 * 2.0 - 1.0) * slot.normal_scale),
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
        roughness = Some((texel[1] / 255.0 * slot.roughness_factor.unwrap_or(1.0)).clamp(0.04, 1.0));
        metallic = Some((texel[2] / 255.0 * slot.metallic_factor.unwrap_or(1.0)).clamp(0.0, 1.0));
    }
    if let (Some(uv), Some(map)) = (uv, slot.roughness.as_ref())
        && let Some(texel) = sample_bitmap(map.bitmap, &map.binding, uv)
    {
        roughness = Some((channel_value(texel, map.binding.channel, 'r') * slot.roughness_factor.unwrap_or(1.0)).clamp(0.04, 1.0));
    }
    if let (Some(uv), Some(map)) = (uv, slot.metallic.as_ref())
        && let Some(texel) = sample_bitmap(map.bitmap, &map.binding, uv)
    {
        metallic = Some((channel_value(texel, map.binding.channel, 'r') * slot.metallic_factor.unwrap_or(1.0)).clamp(0.0, 1.0));
    }
    if roughness.is_none() && let Some(factor) = slot.roughness_factor {
        roughness = Some(factor.clamp(0.04, 1.0));
    }
    if metallic.is_none() && let Some(factor) = slot.metallic_factor {
        metallic = Some(factor.clamp(0.0, 1.0));
    }
    let mut protect = 0.0;
    if let (Some(uv), Some(map)) = (uv, slot.face_protect.as_ref())
        && let Some(texel) = sample_bitmap(map.bitmap, &map.binding, uv)
    {
        protect = channel_value(texel, map.binding.channel, 'r');
    }
    let mut flow = [0.0f32; 2];
    if let (Some(uv), Some(map)) = (uv, slot.hair_flow.as_ref())
        && let Some(texel) = sample_bitmap(map.bitmap, &map.binding, uv)
    {
        flow = [texel[0] / 255.0 * 2.0 - 1.0, texel[1] / 255.0 * 2.0 - 1.0];
    }
    let mut hair_mask = 0.5;
    if let (Some(uv), Some(map)) = (uv, slot.hair_mask.as_ref())
        && let Some(texel) = sample_bitmap(map.bitmap, &map.binding, uv)
    {
        hair_mask = channel_value(texel, map.binding.channel, 'g');
    }
    let mut bang = 0.0;
    if let (Some(uv), Some(map)) = (uv, slot.bang_mask.as_ref())
        && let Some(texel) = sample_bitmap(map.bitmap, &map.binding, uv)
    {
        bang = channel_value(texel, map.binding.channel, 'r');
    }
    // The returned binding is the mask sampler when a mask map drove the
    // value, kept so callers can reason about which sampler took part.
    let mask_binding = slot.mask.as_ref().map(|map| map.binding.clone());
    let _ = scene;
    Some((
        SurfaceSample { base, alpha, normal, emission_map, roughness, metallic, protect, flow, hair_mask, bang, region_weight },
        mask_binding,
    ))
}

/// Hermite smoothstep over `a..=b`; `x` below `a` is 0, above `b` is 1.
fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// strand direction: flow map over the tangent plane when present, else the
fn strand_direction(buffers: &Buffers, index: usize, normal: Vec3, flow: [f32; 2]) -> Vec3 {
    let tangent = buffers.tangents[index];
    let along_u = normalize3(sub3(tangent, scale3(normal, dot3(normal, tangent))))
        .unwrap_or_else(|| [1.0, 0.0, 0.0]);
    if flow[0].abs() < 1e-6 && flow[1].abs() < 1e-6 {
        return along_u;
    }
    // The tangent handedness sign fixes the v-axis of the surface tangent
    // frame: a mirrored uv basis flips `along_v` so the flow second component
    // follows the authored orientation instead of the reflected one.
    let handedness = if buffers.tangent_signs[index] < 0.0 { -1.0 } else { 1.0 };
    let along_v = scale3(cross3(normal, along_u), handedness);
    normalize3(add3(scale3(along_u, flow[0]), scale3(along_v, flow[1]))).unwrap_or(along_u)
}

/// Surface dual-peak budget: wetness lowers both authored roughness values and
/// the region mask weighs the narrow peak. Zero narrow weight yields one lobe.
fn physical_lobes(style: &MaterialStyle, roughness: f32, region_weight: f32) -> Vec<ReflectionLobe> {
    let wet = (1.0 - style.wetness.clamp(0.0, 1.0) * 0.85).clamp(0.15, 1.0);
    let broad = ReflectionLobe::full((roughness * wet).clamp(0.04, 1.0));
    let narrow_weight = (style.narrow_weight.clamp(0.0, 1.0) * region_weight.clamp(0.0, 1.0)).clamp(0.0, 1.0);
    if narrow_weight <= 0.0 {
        return vec![broad];
    }
    vec![
        ReflectionLobe { roughness: broad.roughness, weight: 1.0 - narrow_weight, mask: 1.0 },
        ReflectionLobe {
            roughness: (style.narrow_roughness.clamp(0.04, 1.0) * wet).clamp(0.04, 1.0),
            weight: narrow_weight,
            mask: 1.0,
        },
    ]
}

fn shade_toon(scene: &Scene<'_>, buffers: &Buffers, index: usize, slot: &SlotRender<'_>) -> [u8; 4] {
    let Some((sample, _)) = surface_sample(scene, buffers, index, slot)
    else {
        return rgb_byte(scene.background);
    };
    let normal = sample.normal;
    let view = buffers.views[index];
    let half = scene.half(view);
    let facing = dot3(normal, scene.light).max(0.0);
    let (band, gain) = slot.style.ramp_gain(facing);
    let shadowed = band + 1 < slot.style.band_gains.len();
    let tint = if shadowed { slot.style.shadow_tint } else { [1.0, 1.0, 1.0] };
    let mut rgb = [sample.base[0] * gain * tint[0], sample.base[1] * gain * tint[1], sample.base[2] * gain * tint[2]];

    // face shadow: soft facing band; protected nose/mouth/eye周 keep light,
    // the bang mask dims the face where it falls. No map falls back to this
    // controlled tier so an untextured skin never goes fully black.
    let soft = slot.style.face_softness.clamp(0.0, 1.0);
    let facing_band = smoothstep(0.08, 0.08 + soft, 1.0 - facing);
    let protect_keep = 1.0 - sample.protect.clamp(0.0, 1.0) * slot.style.face_protect.clamp(0.0, 1.0);
    let face_dark = slot.style.face_shadow.clamp(0.0, 1.0) * facing_band * protect_keep;
    let bang_dark = slot.style.bang_strength.clamp(0.0, 1.0) * sample.bang.clamp(0.0, 1.0);
    let face_factor = (1.0 - face_dark - bang_dark).clamp(0.0, 1.0);
    for axis in 0..3 {
        rgb[axis] *= face_factor;
    }

    // hair anisotropic strand highlight: two tangent-aligned lobes scaled by
    // the root/tip mask; the strand direction only shifts the highlight, never
    // the base albedo. Transmission adds a backlight through the strand.
    let strand = strand_direction(buffers, index, normal, sample.flow);
    let strand_mask = slot.style.hair_root.clamp(0.0, 1.0) * (1.0 - sample.hair_mask)
        + slot.style.hair_tip.clamp(0.0, 1.0) * sample.hair_mask;
    // offset shifts the lobe centre along the strand; it never moves the base
    // albedo.
    let tangent_term = (dot3(strand, half) + slot.style.hair_offset).clamp(-1.0, 1.0);
    let anis = (1.0 - tangent_term * tangent_term).clamp(0.0, 1.0).powf(4.0);
    let hair_primary = slot.style.hair_aniso.clamp(0.0, 1.0) * anis * strand_mask;
    let hair_secondary = slot.style.hair_secondary.clamp(0.0, 1.0) * anis * anis * strand_mask;
    // eye secondary glint: a second, broader catchlight on an Eye slot. The
    // toggle removes it without touching the primary specular; on other classes
    // this knob has no meaning.
    let eye_glint = if slot.style.class == ShadingClass::Eye && slot.style.eye_secondary {
        let broad = (1.0 - dot3(normal, half).abs()).clamp(0.0, 1.0).powf(2.0);
        slot.style.specular_strength * 0.35 * broad
    } else {
        0.0
    };
    let hair_transmission = slot.style.hair_transmission.clamp(0.0, 1.0)
        * dot3(normal, scale3(scene.light, -1.0)).max(0.0);

    // When physical specular is requested, share the boost microfacet
    // model for the highlight and deduct its reserved share from the ramp
    // diffuse; the legacy phong term is skipped so old styles stay identical.
    let physical = slot.style.physical_specular;
    let mut physical_specular = [0.0f32; 3];
    if physical {
        let dielectric = dielectric_f0(1.5);
        let f0 = [
            dielectric * slot.style.specular_color[0],
            dielectric * slot.style.specular_color[1],
            dielectric * slot.style.specular_color[2],
        ];
        let roughness = sample.roughness.unwrap_or(0.5);
        let lobes = physical_lobes(&slot.style, roughness, sample.region_weight);
        let shading = shade_direct(&DirectLight {
            normal,
            view,
            light: scene.light,
            base_color: sample.base,
            f0,
            roughness,
            lobes: &lobes,
        });
        for axis in 0..3 {
            rgb[axis] *= shading.diffuse_share[axis];
            physical_specular[axis] = shading.specular[axis] * std::f32::consts::PI * slot.style.specular_strength;
        }
    }

    let rim = slot.style.rim_strength
        * (1.0 - dot3(normal, view).abs().clamp(0.0, 1.0)).max(0.0).powf(slot.style.rim_power);
    let specular = if physical {
        0.0
    }
    else {
        slot.style.specular_strength * dot3(normal, half).max(0.0).powf(slot.style.specular_power)
    };
    let backlight = slot.style.backlight * dot3(normal, scale3(scene.light, -1.0)).max(0.0);
    let emission_scale = slot.style.emission_strength;
    for axis in 0..3 {
        rgb[axis] += slot.style.rim_color[axis] * rim;
        rgb[axis] += slot.style.specular_color[axis] * specular;
        rgb[axis] += physical_specular[axis];
        rgb[axis] += slot.style.specular_color[axis] * (hair_primary + hair_secondary + eye_glint);
        rgb[axis] += slot.style.backlight_color[axis] * (backlight + hair_transmission);
        rgb[axis] += slot.style.emission[axis] * emission_scale + sample.emission_map[axis] * emission_scale;
    }
    let _ = sample.alpha;
    encode_linear(scene, rgb)
}

fn shade_material(scene: &Scene<'_>, buffers: &Buffers, index: usize, slot: &SlotRender<'_>) -> [u8; 4] {
    let Some((sample, _)) = surface_sample(scene, buffers, index, slot)
    else {
        return rgb_byte(scene.background);
    };
    let normal = sample.normal;
    let view = buffers.views[index];
    let half = scene.half(view);
    let facing = scene.facing(dot3(normal, scene.light));
    let intensity = scene.ambient + (1.0 - scene.ambient) * facing;
    let mut rgb = [sample.base[0] * intensity, sample.base[1] * intensity, sample.base[2] * intensity];
    let metallic = sample.metallic.unwrap_or(0.0);
    let env = scene.environment(sample.roughness.unwrap_or(0.5));
    for axis in 0..3 {
        rgb[axis] += env[axis];
    }
    if slot.style.physical_specular {
        let dielectric = dielectric_f0(1.5);
        let f0 = [
            dielectric * slot.style.specular_color[0] * (1.0 - metallic) + sample.base[0] * metallic,
            dielectric * slot.style.specular_color[1] * (1.0 - metallic) + sample.base[1] * metallic,
            dielectric * slot.style.specular_color[2] * (1.0 - metallic) + sample.base[2] * metallic,
        ];
        let roughness = sample.roughness.unwrap_or(0.5);
        let lobes = physical_lobes(&slot.style, roughness, sample.region_weight);
        let shading = shade_direct(&DirectLight {
            normal,
            view,
            light: scene.light,
            base_color: sample.base,
            f0,
            roughness,
            lobes: &lobes,
        });
        for axis in 0..3 {
            rgb[axis] = rgb[axis] * shading.diffuse_share[axis]
                + shading.specular[axis] * std::f32::consts::PI * slot.style.specular_strength;
        }
    }
    else if sample.roughness.is_some() || slot.metallic_factor.is_some() || slot.roughness_factor.is_some() {
        let roughness = sample.roughness.unwrap_or(1.0).clamp(0.04, 1.0);
        let shininess = (2.0 / roughness.powi(4) - 2.0).clamp(1.0, 2048.0);
        let specular = dot3(normal, half).max(0.0).powf(shininess);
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
    let specular = slot.style.specular_strength * dot3(normal, half).max(0.0).powf(slot.style.specular_power);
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
    encode_linear(scene, rgb)
}

fn rgb_byte(color: [u8; 3]) -> [u8; 4] {
    [color[0], color[1], color[2], 255]
}

/// Bloom only spreads energy from bright pixels; zero strength is a no-op.
fn apply_bloom(image: &mut [u8], width: u32, height: u32, strength: f32) {
    if strength <= 0.0 {
        return;
    }
    let w = width as usize;
    let h = height as usize;
    let source = image.to_vec();
    for y in 0..h {
        for x in 0..w {
            let offset = (y * w + x) * 4;
            let luminance = (0.2126 * f32::from(source[offset]) + 0.7152 * f32::from(source[offset + 1])
                + 0.0722 * f32::from(source[offset + 2]))
                / 255.0;
            if luminance <= 0.6 {
                continue;
            }
            let add = (luminance - 0.6) * strength * 255.0;
            for dy in -1i32..=1 {
                let ny = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                for dx in -1i32..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nx = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                    let target = (ny * w + nx) * 4;
                    for channel in 0..3 {
                        let value = f32::from(image[target + channel]) + add / 5.0;
                        image[target + channel] = value.round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
    }
}

/// Optional linear HDR display transform; absent keeps legacy bytes.
fn encode_linear(scene: &Scene<'_>, rgb: [f32; 3]) -> [u8; 4] {
    let Some(display) = &scene.styling.display else {
        return [linear_to_srgb_byte(rgb[0]), linear_to_srgb_byte(rgb[1]), linear_to_srgb_byte(rgb[2]), 255];
    };
    if display.tone_mapping {
        let out = media_viewport::display::display_encode(rgb, display.exposure);
        return [out[0], out[1], out[2], 255];
    }
    let exposed = media_viewport::display::expose(rgb, display.exposure);
    [
        media_viewport::display::linear_to_srgb_byte(exposed[0]),
        media_viewport::display::linear_to_srgb_byte(exposed[1]),
        media_viewport::display::linear_to_srgb_byte(exposed[2]),
        255,
    ]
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
    Occluder = 4,
}

impl EdgeKind {
    /// independent per-category switch; the legacy cumulative `seams`
    /// mode only feeds the defaults stored on the style.
    fn category_allowed(self, style: &OutlineStyle) -> bool {
        match self {
            Self::Silhouette => style.show_silhouette,
            Self::Object => style.show_object,
            Self::Material => style.show_material,
            Self::Group => style.show_group,
            Self::Occluder => style.show_occluder,
        }
    }
}

/// Depth gap (mm) that counts as one surface occluding another for the
/// independent occluder line category.
const OCCLUDER_DEPTH_TOL: f32 = 1.0;

fn classify_edge(buffers: &Buffers, index: usize, dx: i64, dy: i64) -> Option<EdgeKind> {
    let width = buffers.width as i64;
    let height = buffers.height as i64;
    let nx = (index % width as usize) as i64 + dx;
    let ny = (index / width as usize) as i64 + dy;
    if nx < 0 || ny < 0 || nx >= width || ny >= height {
        return Some(EdgeKind::Silhouette);
    }
    let neighbor = ny as usize * buffers.width as usize + nx as usize;
    if buffers.object_ids[neighbor] == NO_OBJECT {
        // A transparent / cut-out hole sits inside the mesh: one more step along
        // the same direction still reaches a covered fragment on the far side of
        // the pocket, so this empty pocket is enclosed and must not be outlined.
        // An outer silhouette leads to empty frame exterior (or the clipped edge)
        // on the next ring.
        let bx = nx + dx;
        let by = ny + dy;
        let enclosed = bx >= 0 && by >= 0 && bx < width && by < height
            && buffers.object_ids[by as usize * buffers.width as usize + bx as usize] != NO_OBJECT;
        return if enclosed { None } else { Some(EdgeKind::Silhouette) };
    }
    let depth_gap = (buffers.depth[index] - buffers.depth[neighbor]).abs();
    if depth_gap > OCCLUDER_DEPTH_TOL {
        return Some(EdgeKind::Occluder);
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

fn outline_width_factor(style: &OutlineStyle, depth: f32) -> f32 {
    if style.width <= 0.0 {
        return 0.0;
    }
    let factor = if style.distance_scale > 0.0 {
        (style.reference_distance / depth.max(1e-3)).powf(style.distance_scale).clamp(0.25, 2.0)
    }
    else {
        1.0
    };
    (style.width * factor).clamp(0.0, 8.0)
}

/// Blends the outline colour over one base pixel with the given coverage.
fn blend_outline(image: &mut [u8], target: usize, color: [u8; 3], coverage: f32) {
    let alpha = coverage.clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return;
    }
    for axis in 0..3 {
        let base = f32::from(image[target + axis]);
        image[target + axis] = (base * (1.0 - alpha) + f32::from(color[axis]) * alpha).round().clamp(0.0, 255.0) as u8;
    }
    image[target + 3] = 255;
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
            let mut chosen: Option<(OutlineStyle, f32, u8)> = None;
            for (dx, dy) in [(1i64, 0i64), (-1, 0), (0, 1), (0, -1)] {
                let Some(kind) = classify_edge(buffers, index, dx, dy)
                else {
                    continue;
                };
                if !kind.category_allowed(&style) {
                    continue;
                }
                let nx = x + dx;
                let ny = y + dy;
                let mut candidate = (style.clone(), priority);
                if nx >= 0 && ny >= 0 && nx < width && ny < height {
                    let neighbor = ny as usize * width as usize + nx as usize;
                    if buffers.object_ids[neighbor] != NO_OBJECT {
                        let (other, other_priority) =
                            scene.material_outline(groups, buffers.materials[neighbor], buffers.groups[neighbor]);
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
                let width_px = outline_width_factor(&candidate.0, buffers.depth[index]);
                if width_px <= 0.0 {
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
            let Some((edge_style, width_px, _)) = chosen else { continue };
            let target = (index as usize) * 4;
            if edge_style.aa {
                // Subpixel coverage: the edge pixel itself carries the partial
                // width as blend alpha; this is a coverage term, not an integer
                // block inflation.
                blend_outline(image, target, edge_style.color, width_px);
            }
            else {
                // Legacy non-AA path keeps the historical integer fill.
                let width_i64 = width_px.round().clamp(1.0, 8.0) as i64;
                let half = width_i64 / 2;
                for oy in 0..width_i64 {
                    for ox in 0..width_i64 {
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

/// Renders every styled pass for the requested pass set over one authoritative frame.
pub(crate) fn render_passes(
    document: &MeshDocument,
    styling: &Styling,
    frame: &Frame,
    options: &ReviewOptions,
    registry: &mut TextureRegistry,
) -> Result<BTreeMap<Pass, Vec<u8>>, Error> {
    let groups = group_table(document, styling);
    let buffers = Buffers::from_frame(frame, document, &groups);
    let maps = resolve_textures(document, registry);
    let scene = Scene::new(document, styling, options, *frame.camera(), &maps);
    let pixels = buffers.depth.len();
    let mut images = BTreeMap::new();
    let empty_slot: SlotRender<'_> = SlotRender {
        style: MaterialStyle::default(),
        roughness_factor: None,
        metallic_factor: None,
        normal_scale: 1.0,
        base: None,
        normal: None,
        metallic_roughness: None,
        mask: None,
        emission: None,
        roughness: None,
        metallic: None,
        face_protect: None,
        hair_flow: None,
        hair_mask: None,
        bang_mask: None,
        color: [0.5, 0.5, 0.5, 1.0],
    };
    for pass in &options.passes {
        let mut image = match pass {
            Pass::Material => {
                let mut image = Vec::with_capacity(pixels * 4);
                for index in 0..pixels {
                    if buffers.object_ids[index] == NO_OBJECT {
                        image.extend_from_slice(&rgb_byte(scene.background));
                        continue;
                    }
                    let base = scene.slot(buffers.materials[index]).unwrap_or(&empty_slot);
                    if let Some(style) = scene.styling.object_style(buffers.object_ids[index], buffers.materials[index]) {
                        let mut slot = base.clone();
                        slot.style = style.clone();
                        image.extend_from_slice(&shade_material(&scene, &buffers, index, &slot));
                    } else {
                        image.extend_from_slice(&shade_material(&scene, &buffers, index, base));
                    }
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
                    let base = scene.slot(buffers.materials[index]).unwrap_or(&empty_slot);
                    if let Some(style) = scene.styling.object_style(buffers.object_ids[index], buffers.materials[index]) {
                        let mut slot = base.clone();
                        slot.style = style.clone();
                        image.extend_from_slice(&shade_toon(&scene, &buffers, index, &slot));
                    } else {
                        image.extend_from_slice(&shade_toon(&scene, &buffers, index, base));
                    }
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
        if matches!(pass, Pass::Material | Pass::Toon) {
            if let Some(display) = &styling.display {
                apply_bloom(&mut image, buffers.width, buffers.height, display.bloom);
            }
        }
        images.insert(*pass, image);
    }
    Ok(images)
}
