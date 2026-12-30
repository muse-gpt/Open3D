use std::{cell::RefCell, collections::BTreeMap, time::Instant};

use geometry::{Vec3, cross3, normalize3, sub3};
use hardware_backend_dx12::{Dx12Backend, PreviewBatch, PreviewRegion, PreviewRequest, PreviewVertex};
use media_mesh::{MaterialAlphaMode as Alpha, MeshDocument};
use media_types::Error;
use media_viewport::Review;
use open3d_document::style::{FilterMode, ShadingClass, Styling, TextureUsageStyle, WrapMode};

use super::{Camera, GpuEvidence, GpuRender, LookKind, Projection, RenderLook, RenderPassBytes, RenderRequest, RenderResult, styled};

thread_local! {
    static DEVICE: RefCell<Option<Dx12Backend>> = const { RefCell::new(None) };
    static LAST_REST_FRAME: RefCell<Option<PreparedRestFrame>> = const { RefCell::new(None) };
}

struct Geometry {
    vertices: Vec<PreviewVertex>,
    indices: Vec<u32>,
    batches: Vec<PreviewBatch>,
    atlas: Vec<u8>,
    revision: u32,
}

struct PreparedRestFrame {
    source: String,
    camera: Camera,
    size: [u32; 2],
    legacy: bool,
    portrait: bool,
    geometry: Geometry,
}

fn from_backend(error: impl std::fmt::Display) -> Error {
    Error::unsupported(format!("D3D12 appearance: {error}"))
}

/// Releases the GPU device and its prepared geometry uploads after device loss.
pub(super) fn invalidate_device() {
    DEVICE.with(|device| {
        *device.borrow_mut() = None;
    });
    LAST_REST_FRAME.with(|frame| {
        *frame.borrow_mut() = None;
    });
}

fn empty_observation(source: &str, request: &RenderRequest, samples: u32, prepare_ms: f64) -> Result<GpuRender, Error> {
    let image = super::render_typed(source, request)?;
    Ok(GpuRender {
        linear_rgba16f: None,
        image,
        evidence: GpuEvidence {
            adapter: "D3D12 idle (no visible geometry)".to_owned(),
            samples,
            draws: 0,
            gpu_micros: Some(0.0),
            stages: Some([0.0; 4]),
            readback_bytes: 0,
            layers: 0,
            hdr: false,
            peak: 0.0,
            over_one: 0,
            prepare_ms,
            submit_ms: 0.0,
            display_ms: 0.0,
            png_ms: 0.0,
        },
    })
}

pub(super) fn draw(source: &str, request: &RenderRequest, samples: u32, look: RenderLook) -> Result<GpuRender, Error> {
    let start = Instant::now();
    let legacy = look.kind == LookKind::Legacy;
    let portrait = look.version == 2;
    let prepare_source = || {
        let styled = super::decode_styled(source)?;
        let resolved = open3d_modeling::model::resolve_models(&styled.document)?;
        let subject = super::subject_document(&resolved, request.pose.as_ref(), request.clip.as_ref())?;
        prepare(&subject, &styled.styling, request, legacy, portrait)
    };
    if request.pose.is_some() || request.clip.is_some() {
        let geometry = prepare_source()?;
        if geometry.vertices.is_empty() || geometry.indices.is_empty() {
            return empty_observation(source, request, samples, start.elapsed().as_secs_f64()*1000.0);
        }
        return submit(&geometry, request, samples, look, start.elapsed().as_secs_f64()*1000.0);
    }
    LAST_REST_FRAME.with(|last| {
        let mut last = last.borrow_mut();
        let size = [request.width, request.height];
        if !last.as_ref().is_some_and(|frame| frame.source == source && frame.camera == request.camera && frame.size == size && frame.legacy == legacy && frame.portrait == portrait) {
            if last.as_ref().is_some_and(|frame| frame.geometry.vertices.is_empty() || frame.geometry.indices.is_empty()) {
                return empty_observation(source, request, samples, start.elapsed().as_secs_f64()*1000.0);
            }
            let geometry = prepare_source()?;
            if geometry.vertices.is_empty() || geometry.indices.is_empty() {
                return empty_observation(source, request, samples, start.elapsed().as_secs_f64()*1000.0);
            }
            *last = Some(PreparedRestFrame { source: source.to_owned(), camera: request.camera, size, legacy, portrait, geometry });
            return submit(&last.as_ref().expect("prepared rest frame").geometry, request, samples, look, start.elapsed().as_secs_f64()*1000.0);
        }
        let geometry = &last.as_ref().expect("prepared rest frame").geometry;
        if geometry.vertices.is_empty() || geometry.indices.is_empty() {
            return empty_observation(source, request, samples, start.elapsed().as_secs_f64()*1000.0);
        }
        submit(geometry, request, samples, look, start.elapsed().as_secs_f64()*1000.0)
    })
}

fn prepare(document: &MeshDocument, styling: &Styling, request: &RenderRequest, legacy: bool, portrait: bool) -> Result<Geometry, Error> {
    let RenderRequest { width, height, camera, .. } = request;
    let framing = camera.framing(*width, *height)?;
    let aspect = *width as f32 / *height as f32;
    let clip = |p: Vec3| {
        let [x, y, z] = framing.camera_point(p);
        let d = -z;
        match camera.projection {
            Projection::Orthographic { vertical_size } => [x * 2.0 / (vertical_size * aspect), y * 2.0 / vertical_size, (d - camera.near) / (camera.far - camera.near), 1.0],
            Projection::Perspective { vertical_fov_degrees } => {
                let f = 1.0 / (vertical_fov_degrees.to_radians() * 0.5).tan();
                [x * f / aspect, y * f, (d - camera.near) * (camera.far / (camera.far - camera.near)), d]
            }
        }
    };
    let mut atlas = Vec::new();
    let mut images = BTreeMap::new();
    let mut image = |id: Option<u16>| -> Result<[u32; 3], Error> {
        let Some(id) = id else { return Ok([0; 3]); };
        if let Some(&known) = images.get(&id) { return Ok(known); }
        let source = document.textures().get(id as usize).ok_or_else(|| Error::invalid_input(format!("GPU texture {id} is missing")))?;
        let map = media_image::decode_png(&source.bytes, media_image::DecodeLimits::pixel_budget(1 << 24))
            .map_err(|error| Error::unsupported(format!("GPU texture {}: {error}", source.name)))?.bitmap;
        let offset = u32::try_from(atlas.len()).map_err(|_| Error::invalid_input("GPU atlas exceeds 4 GiB"))?;
        let desc = [offset, map.width, map.height];
        atlas.extend_from_slice(&map.rgba);
        images.insert(id, desc);
        Ok(desc)
    };
    let binding = |slot, usage| -> Result<Option<&open3d_document::style::TextureBinding>, Error> {
        let binding = styling.binding(slot, usage);
        if let Some(value) = binding
            && (value.filter != FilterMode::Linear || value.wrap_u != WrapMode::Repeat || value.wrap_v != WrapMode::Repeat) {
            return Err(Error::unsupported("GPU Toon currently supports repeat / linear texture sampling"));
        }
        Ok(binding)
    };

    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut batches = Vec::new();
    for object in document.objects().iter().filter(|o| o.visible) {
        let Some(mesh) = document.evaluated_mesh(object.definition)? else { continue; };
        let transform = object.transform;
        let normal_matrix = transform.m.normal_matrix();
        let mirrored = transform.m.determinant() < 0.0;
        let positions: BTreeMap<_, _> = mesh.vertices().map(|v| (v.id.0, transform.apply_point(v.position))).collect();
        let mut faces_by_slot: BTreeMap<u16, Vec<_>> = BTreeMap::new();
        for face in mesh.faces().filter(|face| face.vertices.len() >= 3) {
            let slot = object.material_overrides.get(&face.material).copied().unwrap_or(face.material);
            faces_by_slot.entry(slot).or_default().push(face);
        }
        for (slot_id, faces) in faces_by_slot {
            let slot = document.materials().get(slot_id as usize).ok_or_else(|| Error::invalid_input("GPU material slot is missing"))?;
            // Every consumer reads the same effective material: slot base plus
            // the object's sparse override (and shared surface) resolved once.
            let effective = styling.effective_material(object.id.0, slot_id);
            let styled_slot = effective.as_ref();
            let base_image = image(binding(slot_id, TextureUsageStyle::Base)?.map(|b| b.texture).or(slot.texture))?;
            let mut mask = [0; 3];
            let mut channel = 0;
            let mut patch_color = [0.0; 4];
            let mut regions = Vec::new();
            let mut surface = [0.0; 4];
            let (mut lobes, face) = match styled_slot.map(|s| s.class).unwrap_or(ShadingClass::Classic) {
                ShadingClass::Skin => ([0.52, 1.0, 0.23, 0.24], 0.38),
                ShadingClass::Hair => ([0.51, 0.52, 0.31, 0.15], 0.0),
                ShadingClass::Cloth => ([0.74, 0.30, 0.50, 0.04], 0.0),
                ShadingClass::Metal => ([0.43, 1.0, 0.30, 0.14], 0.0),
                ShadingClass::Eye => ([0.45, 0.45, 0.25, 0.08], 0.0),
                ShadingClass::Classic => ([0.66, 0.50, 0.38, 0.08], 0.0),
            };
            if let Some(style) = styled_slot { lobes[1] = style.specular_strength.min(1.0); }
            if styled_slot.is_some_and(|s| s.class == ShadingClass::Metal) { surface[2] = 0.75; }
            surface[3] = face;
            let roughness_image = if legacy { [0; 4] } else {
                if !portrait && (slot.normal_texture.is_some() || styling.binding(slot_id, TextureUsageStyle::Normal).is_some()) {
                    return Err(Error::unsupported(format!("GPU appearance: tangent-space normal map at slot {slot_id}")));
                }
                if slot.metallic_roughness_texture.is_some() || styling.binding(slot_id, TextureUsageStyle::MetallicRoughness).is_some()
                    || styling.binding(slot_id, TextureUsageStyle::Metallic).is_some() || styling.binding(slot_id, TextureUsageStyle::Emission).is_some() {
                    return Err(Error::unsupported(format!("GPU appearance: packed metallic, metallic or emission map at slot {slot_id}")));
                }
                let map = binding(slot_id, TextureUsageStyle::Roughness)?;
                let [offset, w, h] = image(map.map(|b| b.texture))?;
                let channel = match map.and_then(|b| b.channel) { Some('g') => 1, Some('b') => 2, Some('a') => 3, _ => 0 };
                [offset, w, h, channel]
            };
            let shared = styled_slot
                .and_then(|style| style.surface.as_deref())
                .and_then(|key| styling.surfaces.get(key));
            if let Some(shared) = shared {
                for region in &shared.regions {
                    let gated = region.base_color.is_some()
                        || region.roughness.is_some()
                        || region.specular_scale.is_some()
                        || region.gloss.is_some()
                        || region.narrow_roughness.is_some()
                        || region.narrow_weight.is_some()
                        || region.face_protection.is_some()
                        || region.diffuse_tint.is_some()
                        || region.diffuse_normal_blend.is_some();
                    if !gated {
                        continue;
                    }
                    let usage = region.mask_usage.unwrap_or(TextureUsageStyle::Mask);
                    let bound = binding(slot_id, usage)?.map(|b| b.texture);
                    let mask_texture = bound.or_else(|| (usage == TextureUsageStyle::Base).then_some(slot.texture).flatten());
                    let [moff, mw, mh] = image(mask_texture)?;
                    let component = match region.mask_channel { Some('g') => 1, Some('b') => 2, Some('a') => 3, _ => 0 };
                    let color = region.base_color.map_or([0.0; 4], |[r, g, b]| [r, g, b, 1.0]);
                    if legacy {
                        if region.base_color.is_none() {
                            continue;
                        }
                        if mask[1] != 0 {
                            return Err(Error::unsupported(format!("GPU legacy Toon: multiple active colour patches at slot {slot_id}")));
                        }
                        mask = [moff, mw, mh];
                        channel = component;
                        patch_color = color;
                        continue;
                    }
                    regions.push(PreviewRegion {
                        mask: [moff, mw, mh, component],
                        color,
                        response: [region.roughness.unwrap_or(shared.roughness), region.specular_scale.or(region.gloss).unwrap_or(-1.0)],
                        shape: [
                            region.narrow_roughness.unwrap_or(shared.narrow_roughness),
                            region.narrow_weight.unwrap_or(shared.narrow_weight),
                            region.face_protection.unwrap_or(-1.0),
                            region.diffuse_normal_blend.unwrap_or(-1.0),
                        ],
                        diffuse_tint: region.diffuse_tint.map_or([0.0; 4], |[r, g, b]| [r, g, b, 1.0]),
                    });
                }
            }
            let (normal_image, hair_image, role) = if portrait {
                (image(binding(slot_id, TextureUsageStyle::Normal)?.map(|b| b.texture).or(slot.normal_texture))?,
                 image(binding(slot_id, TextureUsageStyle::HairFlow)?.map(|b| b.texture))?,
                 match styled_slot.map(|style| style.class) {
                     Some(ShadingClass::Skin) => 1, Some(ShadingClass::Hair) => 2, Some(ShadingClass::Eye) => 3, _ => 0,
                 })
            } else { ([0; 3], [0; 3], 0) };
            let forward = normalize3(transform.apply_vector([0.0,0.0,1.0])).unwrap_or([0.0,0.0,1.0]);
            let start = indices.len() as u32;
            for face in faces {
                let points: Vec<_> = face.vertices.iter().map(|v| positions[&v.0]).collect();
                let raw = cross3(sub3(points[1], points[0]), sub3(points[2], points[0]));
                let fallback = normalize3(if mirrored { raw.map(|v| -v) } else { raw }).unwrap_or([0.0, 0.0, 1.0]);
                let first = vertices.len() as u32;
                for (corner, (id, point)) in face.vertices.iter().zip(points).enumerate() {
                    let authored = styling.normals.get(&object.definition.0).and_then(|normals|
                        normals.corners.get(&(face.id.0, corner as u32)).or_else(|| normals.vertices.get(&id.0)).copied()
                    ).or_else(|| mesh.corner_normal(face.id, corner));
                    let normal = authored.and_then(|n| normal_matrix.and_then(|m| normalize3(m.apply(n)))).unwrap_or(fallback);
                    vertices.push(PreviewVertex { clip: clip(point), normal, uv: mesh.corner_uv(face.id, corner).unwrap_or_default(), world: point });
                }
                for i in 1..face.vertices.len() as u32 - 1 {
                    indices.extend(if mirrored { [first, first + i + 1, first + i] } else { [first, first + i, first + i + 1] });
                }
            }
            batches.push(PreviewBatch {
                indices: start..indices.len() as u32,
                base: slot.base_color_factor.or_else(|| styled::parse_color_linear(&slot.color)).unwrap_or([0.5, 0.5, 0.5, 1.0]),
                image: base_image, mask, mask_channel: channel, patch_color,
                alpha_mode: match slot.alpha_mode { Alpha::Opaque => 0, Alpha::Mask => 1, Alpha::Blend => 2 },
                cutoff: styled_slot.map(|s| s.transparency_cutoff).filter(|v| *v > 0.0).unwrap_or(slot.alpha_cutoff),
                double_sided: styled_slot.map_or(slot.double_sided, |s| s.double_sided),
                lobes, surface, roughness_image, normal_image, hair_image, role, forward, regions,
            });
        }
    }
    Ok(Geometry { vertices, indices, batches, atlas, revision: document.revision })
}

fn submit(geometry: &Geometry, request: &RenderRequest, samples: u32, look: RenderLook, prepare_ms: f64) -> Result<GpuRender, Error> {
    let RenderRequest { width, height, options, .. } = request;
    let [r, g, b] = options.shade.background.map(styled::srgb_byte_to_linear);
    let [x, y, z] = normalize3(options.shade.light).unwrap_or([0.0, 1.0, 0.0]);
    let view = match request.camera.projection {
        Projection::Perspective { .. } => { let [x,y,z] = request.camera.eye; [x,y,z,1.0] }
        Projection::Orthographic { .. } => {
            let [x,y,z] = normalize3(sub3(request.camera.eye, request.camera.target)).ok_or_else(|| Error::invalid_input("invalid GPU camera direction"))?;
            [x,y,z,0.0]
        }
    };
    let batches: Vec<_> = geometry.batches.iter().cloned().map(|mut b| {
        if look.kind == LookKind::SemiRealistic {
            b.lobes[0] = (b.lobes[0] + 0.06).min(1.0);
            b.lobes[3] *= 0.55;
        }
        for (index, v) in [0,2,3].into_iter().zip(look.lobes) {
            if let Some(v) = v { b.lobes[index] = v; }
        }
        b.lobes[1] *= look.specular_scale;
        if look.version == 2 {
            b.surface[3] = 0.0;
            for region in &mut b.regions {
                if region.shape[2] >= 0.0 {
                    region.shape[2] = look.face_protection.unwrap_or(region.shape[2]);
                }
            }
        } else {
            if b.surface[3] > 0.0 { b.surface[3] = look.face_protection.unwrap_or(b.surface[3]); }
            for region in &mut b.regions {
                region.shape = [-1.0; 4];
                region.diffuse_tint = [0.0; 4];
            }
        }
        b
    }).collect();
    let [sr,sg,sb] = look.shadow_tint;
    let [hr,hg,hb] = look.highlight_tint;
    let input = PreviewRequest {
        size: [*width, *height], samples, background: [r, g, b, 0.0],
        light: [x, y, z, options.shade.ambient.clamp(0.0, 1.0)], look: look.kind as u32, view,
        diagnostic: look.diagnostic, shadows: look.shadows, portrait: look.version == 2,
        studio: [look.light_extent[0], look.light_extent[1], look.key_strength, look.environment],
        toon: [sr,sg,sb,look.rim], accents: [look.bands as f32, hr,hg,hb],
        post: if look.diagnostic == 0 { [look.bloom,look.outline] } else { [0.0; 2] },
        vertices: &geometry.vertices, indices: &geometry.indices, batches: &batches, atlas: &geometry.atlas,
    };
    let submit_start = Instant::now();
    let (frame, adapter) = DEVICE.with(|state| {
        let mut state = state.borrow_mut();
        if state.is_none() { *state = Some(Dx12Backend::new().map_err(|e| super::gpu_unavailable(e.to_string()))?); }
        let gpu = state.as_mut().expect("GPU initialized");
        let result = gpu.render_toon_preview(&input).map(|frame| (frame, gpu.adapter_name().to_owned()));
        if result.is_err() && gpu.device_removed_reason().is_some() {
            *state = None;
            return Err(super::gpu_unavailable("D3D12 device removed"));
        }
        result.map_err(from_backend)
    })?;
    let submit_ms = submit_start.elapsed().as_secs_f64()*1000.0;
    let convert = Instant::now();
    let [mut covered, mut over_one] = [0,0];
    let mut peak: f32 = 0.0;
    let mut rgba = Vec::with_capacity(frame.rgba.len());
    // Both targets have at most 65,536 different channel codes. Keep transfer
    // functions off the millions of pixels in a production-sized export.
    let decode = |x: u16| if frame.hdr { f16_to_f32(x) } else { x as f32 / 65535.0 };
    let lut: Vec<_> = (0..=u16::MAX).map(|bits| {
        let value = decode(bits);
        let x = if frame.hdr && look.diagnostic == 0 { value*look.exposure } else { value };
        let display = if frame.hdr && look.tone_mapping && look.diagnostic == 0 {
            (x*(2.51*x+0.03))/(x*(2.43*x+0.59)+0.14)
        } else { x };
        (value, styled::linear_to_srgb_byte(display))
    }).collect();
    for pixel in frame.rgba.chunks_exact(4) {
        covered += usize::from(pixel[3] > 0);
        let channels = [pixel[0],pixel[1],pixel[2]].map(|x| lut[x as usize]);
        if channels.iter().any(|(v,_)| !v.is_finite()) { return Err(Error::invalid_input("non-finite GPU radiance")); }
        let max = channels.into_iter().fold(0.0, |acc, (v,_)| f32::max(acc,v));
        peak = peak.max(max);
        over_one += usize::from(max > 1.0);
        let rgb = channels.map(|(_,v)| v);
        rgba.extend([rgb[0],rgb[1],rgb[2],255]);
    }
    let display_ms = convert.elapsed().as_secs_f64()*1000.0;
    let encode = Instant::now();
    let pass = look.kind.pass();
    let review = Review { width: *width, height: *height, covered, images: BTreeMap::from([(pass, rgba)]) };
    let png = review.png(pass)?.ok_or_else(|| Error::invalid_input("GPU appearance returned no image"))?;
    let png_ms = encode.elapsed().as_secs_f64()*1000.0;
    Ok(GpuRender {
        linear_rgba16f: (look.diagnostic == 11).then(|| frame.rgba.iter().flat_map(|x| x.to_le_bytes()).collect()),
        image: RenderResult { width: *width, height: *height, covered_pixels: covered, revision: geometry.revision, passes: vec![RenderPassBytes { pass, png }] },
        evidence: GpuEvidence { adapter, samples: frame.samples, draws: frame.draws, gpu_micros: frame.gpu_micros, readback_bytes: frame.rgba.len() * 2, layers: frame.layers,
            hdr: frame.hdr, peak, over_one, prepare_ms, submit_ms, display_ms, png_ms, stages: frame.stages },
    })
}

fn f16_to_f32(bits: u16) -> f32 {
    let sign = (u32::from(bits) & 0x8000) << 16;
    let mantissa = u32::from(bits & 0x03ff);
    let exponent = u32::from((bits >> 10) & 31);
    match exponent {
        0 => f32::from_bits(sign | 0x33800000) * mantissa as f32,
        31 => f32::from_bits(sign | 0x7f800000 | (mantissa << 13)),
        e => f32::from_bits(sign | ((e + 112) << 23) | (mantissa << 13)),
    }
}
