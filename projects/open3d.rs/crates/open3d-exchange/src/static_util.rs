//! Shared material and texture helpers for the PLY, 3DS and 3MF adapters.
//!
//! These adapters keep the authored coordinates and materials explicit: a colour
//! is converted from source sRGB to the document's linear base factor, a texture
//! reference is resolved through the same resource map as COLLADA and re-encoded
//! to PNG only when the source image is not PNG already.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use media_mesh::{ImportReport, MaterialAlphaMode, MeshDocument, TextureUsage};
use media_types::Error;

use crate::common::color_hex;

/// A material as read from a static third-party scene.
pub(crate) struct StaticMaterialSpec<'a> {
    pub name: &'a str,
    pub base_linear: [f32; 4],
    pub roughness: f32,
    pub double_sided: bool,
    pub texture_uri: Option<&'a str>,
}

/// Converts one sRGB channel in 0..=1 to linear light.
pub(crate) fn srgb_to_linear(channel: f32) -> f32 {
    let value = channel.clamp(0.0, 1.0);
    if value <= 0.040_45 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
}

/// Converts a source sRGB triple to a linear RGBA base factor.
pub(crate) fn srgb_rgba_to_linear(rgb: [f32; 3], alpha: f32) -> [f32; 4] {
    [srgb_to_linear(rgb[0]), srgb_to_linear(rgb[1]), srgb_to_linear(rgb[2]), alpha.clamp(0.0, 1.0)]
}

/// Returns `base`, or `base_2`, `base_3`, ... when the name is already used.
pub(crate) fn dedupe_name(base: &str, used: &BTreeSet<String>) -> String {
    let base = if base.trim().is_empty() { "item" } else { base.trim() };
    if !used.contains(base) {
        return base.to_string();
    }
    for index in 2..10_000 {
        let candidate = format!("{base}_{index}");
        if !used.contains(&candidate) {
            return candidate;
        }
    }
    format!("{base}_x")
}

/// Normalizes a source texture URI to the resource-map key form.
pub(crate) fn clean_uri(raw: &str) -> String {
    let mut text = raw.trim().trim_matches('\0').to_string();
    if text.to_ascii_lowercase().starts_with("file://") {
        text = text[7..].to_string();
        if text.to_ascii_lowercase().starts_with("localhost/") {
            text = text[10..].to_string();
        }
    }
    let mut path = percent_decode(&text).replace('\\', "/");
    while let Some(rest) = path.strip_prefix("./") {
        path = rest.to_string();
    }
    if path.len() > 3 && path.starts_with('/') && path.as_bytes()[2] == b':' {
        path = path[1..].to_string();
    }
    path
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let high = (bytes[index + 1] as char).to_digit(16);
            let low = (bytes[index + 2] as char).to_digit(16);
            if let (Some(high), Some(low)) = (high, low) {
                out.push(((high << 4) | low) as u8);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Resolves one texture URI against a resource map. Exact normalized keys win;
/// otherwise a unique case-insensitive basename match is accepted, matching the
/// COLLADA adapter's disambiguation rule.
pub(crate) fn find_resource<'a>(uri: &str, resources: &'a BTreeMap<String, Vec<u8>>) -> Option<&'a [u8]> {
    let cleaned = clean_uri(uri);
    if let Ok(normalized) = data_binary_pmx::normalize_uri(&cleaned) {
        if let Some(bytes) = resources.get(&normalized) {
            return Some(bytes.as_slice());
        }
    }
    let basename = cleaned.rsplit('/').next().unwrap_or("");
    if basename.is_empty() {
        return None;
    }
    let mut matches = resources.iter().filter(|(key, _)| key.rsplit('/').next().is_some_and(|part| part.eq_ignore_ascii_case(basename)));
    let first = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    Some(first.1.as_slice())
}

/// Decodes one referenced texture and returns PNG bytes when available.
pub(crate) fn resolve_texture_png(uri: &str, resources: &BTreeMap<String, Vec<u8>>) -> Option<Vec<u8>> {
    let bytes = find_resource(uri, resources)?;
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(bytes.to_vec());
    }
    let bitmap = crate::decode_texture(uri, bytes).ok()?;
    data_binary_png::encode_png(bitmap.width, bitmap.height, &bitmap.rgba).ok()
}

/// Adds one material slot and binds its texture when the image resolves.
///
/// A texture that is referenced but missing or undecodable stays unbound and is
/// recorded in `report.warnings`; strict-mode callers may turn that warning into
/// an error through their own checks.
pub(crate) fn add_static_material(
    document: &mut MeshDocument,
    report: &mut ImportReport,
    resources: &BTreeMap<String, Vec<u8>>,
    spec: &StaticMaterialSpec<'_>,
) -> Result<u16, Error> {
    let used: BTreeSet<String> = document.materials().iter().map(|material| material.name.clone()).collect();
    let name = dedupe_name(if spec.name.trim().is_empty() { "material" } else { spec.name }, &used);
    let slot = document.add_material(&name, &color_hex(spec.base_linear))?;
    document.set_material_base_factor(slot, Some(spec.base_linear))?;
    document.set_material_pbr_factors(slot, Some(0.0), Some(spec.roughness.clamp(0.04, 1.0)), None)?;
    let alpha_mode = if spec.base_linear[3] < 0.9999 { MaterialAlphaMode::Blend } else { MaterialAlphaMode::Opaque };
    document.set_material_surface(slot, alpha_mode, 0.5, spec.double_sided)?;

    if let Some(uri) = spec.texture_uri.filter(|uri| !uri.trim().trim_matches('\0').is_empty()) {
        match resolve_texture_png(uri, resources) {
            Some(png_bytes) => {
                if let Some(existing) = document.textures().iter().position(|texture| texture.bytes == png_bytes) {
                    document.assign_texture_usage(slot, Some(existing as u16), TextureUsage::Base)?;
                } else {
                    let used_textures: BTreeSet<String> = document.textures().iter().map(|texture| texture.name.clone()).collect();
                    let texture_name = dedupe_name(&format!("{name}_diffuse"), &used_textures);
                    let texture = document.add_texture(&texture_name, "image/png", png_bytes)?;
                    document.assign_texture_usage(slot, Some(texture), TextureUsage::Base)?;
                }
            }
            None => report.warnings.push(format!("material `{name}` references texture `{}` that could not be resolved or decoded", uri.trim())),
        }
    }
    Ok(slot)
}

/// Loads the asset-directory map so sibling textures can resolve exactly as
/// they do for COLLADA and OBJ.
pub(crate) fn resource_map(root: Option<&Path>, resources: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, Vec<u8>> {
    crate::common::fs_map(root, resources).unwrap_or_else(|_| resources.clone())
}