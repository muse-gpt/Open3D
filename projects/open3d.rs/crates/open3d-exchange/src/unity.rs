//! Projections of Unity importer material remaps and standalone facial poses.

use std::collections::{BTreeMap, BTreeSet};

use data_binary_unitypackage::{
    AssetKind, PackageAsset,
    serialized_text::{self, UnityMaterial},
};
use media_mesh::{
    EmissionLayer, EmissionMode, MaterialAlphaMode, MeshDocument, ObjectId, TextureUsage,
    clip::{ClipRecord, MorphTrack, WeightKey},
};
use media_types::Error;

use crate::{common::color_hex, companion::CompanionLoss};

fn loss(losses: &mut Vec<CompanionLoss>, code: &str, message: impl Into<String>) {
    losses.push(CompanionLoss {
        code: format!("unitypackage.{code}"),
        message: message.into(),
        soft: true,
    });
}

fn resolve<'a>(
    assets: &'a BTreeMap<String, &PackageAsset>,
    guid: &str,
) -> Result<&'a PackageAsset, Error> {
    assets
        .get(&guid.to_ascii_lowercase())
        .copied()
        .ok_or_else(|| Error::invalid_input(format!("absent package GUID {guid}")))
}

fn shader_name(shader: &str) -> Option<&str> {
    let name = shader
        .lines()
        .find_map(|line| line.trim().strip_prefix("Shader \""))?
        .split_once('"')?
        .0;
    Some(name)
}

fn tags(shader: &str) -> Option<&str> {
    let name = shader_name(shader)?;
    // ShaderLab source can refer to hidden lilToon variants with no RenderType
    // tag in the file. These authored variants select their forward pass.
    if name.starts_with("Hidden/lilToon") || name.starts_with("Sunao Shader/") {
        if name.contains("TransparentCutout") || name.contains("Cutout") {
            return Some("TransparentCutout");
        }
        if name.contains("Transparent") {
            return Some("Transparent");
        }
        return Some("Opaque");
    }
    // Other shaders have arbitrary passes; never infer their mode from a tag
    // belonging to an unrelated pass or fallback.
    None
}

fn surface(
    src: &UnityMaterial<'_>,
    shader: Option<&str>,
) -> Result<(MaterialAlphaMode, f32, bool), Error> {
    let kind = src.render_type.or_else(|| shader.and_then(tags));
    let mode = match kind {
        Some("Opaque") => MaterialAlphaMode::Opaque,
        Some("TransparentCutout") => MaterialAlphaMode::Mask,
        Some("Transparent") => MaterialAlphaMode::Blend,
        _ => return Err(Error::unsupported("unrecognized Unity alpha semantics")),
    };
    let cull = src
        .numbers
        .get("_Culling")
        .or_else(|| src.numbers.get("_Cull"))
        .copied()
        .unwrap_or(2.0);
    if cull != 0.0 && cull != 2.0 {
        return Err(Error::unsupported(
            "Unity culling mode is neither Off nor Back",
        ));
    }
    Ok((
        mode,
        src.numbers.get("_Cutoff").copied().unwrap_or(0.5),
        cull == 0.0,
    ))
}

fn embedded(doc: &mut MeshDocument, texture: &PackageAsset) -> Result<u16, Error> {
    let png = if texture.format_hint == "png" {
        // Validate it at import, just as for FBX and PMX maps.
        crate::decode_texture(&texture.pathname, &texture.asset_bytes)?;
        texture.asset_bytes.clone()
    } else {
        let bitmap = crate::decode_texture(&texture.pathname, &texture.asset_bytes)?;
        data_binary_png::encode_png(bitmap.width, bitmap.height, &bitmap.rgba)
            .map_err(|e| Error::media(e.to_string()))?
    };
    if let Some(slot) = doc
        .textures()
        .iter()
        .position(|existing| existing.bytes == png)
    {
        return Ok(slot as u16);
    }
    doc.add_texture(&format!("unity:{}", texture.guid), "image/png", png)
}

fn apply_material(
    doc: &mut MeshDocument,
    slot: u16,
    asset: &PackageAsset,
    assets: &BTreeMap<String, &PackageAsset>,
    texture_cache: &mut BTreeMap<String, u16>,
    strict: bool,
) -> Result<(Vec<String>, Vec<String>), Error> {
    let src = serialized_text::material(&asset.asset_bytes)
        .map_err(|e| Error::invalid_input(e.message))?;
    let shader = src
        .shader
        .and_then(|guid| resolve(assets, guid).ok())
        .filter(|a| a.format_hint == "shader")
        .and_then(|a| std::str::from_utf8(&a.asset_bytes).ok())
        .map(|s| s.trim_start_matches('\u{feff}'));
    let (mode, cutoff, double_sided) = surface(&src, shader)?;
    let mut base = src.colors.get("_Color").copied().unwrap_or([1.0; 4]);
    // Unity serializes a ShaderLab Color property in gamma space and converts
    // RGB for linear rendering. Alpha is unit coverage.
    if !base.iter().all(|v| (0.0..=1.0).contains(v)) || !(0.0..=1.0).contains(&cutoff) {
        return Err(Error::unsupported(
            "Unity base color or cutoff is outside the supported unit range",
        ));
    }
    for v in &mut base[..3] {
        *v = geometry::srgb_to_linear(f64::from(*v)) as f32;
    }
    let mut mapped = Vec::new();
    let mut missing = Vec::new();
    for (key, usage) in [
        ("_MainTex", TextureUsage::Base),
        ("_BumpMap", TextureUsage::Normal),
    ] {
        let Some(reference) = src.textures.get(key) else {
            mapped.push((usage, None));
            continue;
        };
        if reference.scale != [1.0; 2] || reference.offset != [0.0; 2] {
            return Err(Error::unsupported(format!(
                "{key} uses a Unity UV transform"
            )));
        }
        if usage == TextureUsage::Normal
            && src
                .numbers
                .get("_BumpScale")
                .is_some_and(|scale| *scale != 1.0)
        {
            return Err(Error::unsupported("_BumpMap has a non-unit strength"));
        }
        let texture = match resolve(assets, reference.guid) {
            Ok(texture) => texture,
            Err(error) if strict => return Err(error),
            Err(error) => {
                let inherited = &doc.materials()[usize::from(slot)];
                let retained = match usage {
                    TextureUsage::Base => inherited.texture,
                    TextureUsage::Normal => inherited.normal_texture,
                    TextureUsage::MetallicRoughness => unreachable!(),
                };
                missing.push(format!(
                    "{key}: {}; {}",
                    error.message,
                    if retained.is_some() {
                        "retained the independently resolved FBX map"
                    } else {
                        "no FBX map to retain"
                    }
                ));
                continue;
            }
        };
        if texture.kind != AssetKind::Texture {
            return Err(Error::invalid_input(format!(
                "{key} GUID does not point to a texture"
            )));
        }
        let id = if let Some(&id) = texture_cache.get(&texture.guid) {
            id
        } else {
            let id = embedded(doc, texture)?;
            texture_cache.insert(texture.guid.clone(), id);
            id
        };
        mapped.push((usage, Some(id)));
    }
    let mut emission = None;
    let mut omitted = Vec::new();
    if src.numbers.get("_EmissionEnable").copied().unwrap_or(0.0) != 0.0 {
        let layer = (|| {
            if !shader.and_then(shader_name).is_some_and(|name| name.starts_with("Sunao Shader/")) {
                return Err(Error::unsupported("unknown Unity emission shader"));
            }
            for key in ["_EmissionBlink", "_EmissionScrX", "_EmissionScrY", "_EmissionAnimation", "_EmissionLighting", "_EmissionInTheDark", "_IgnoreTexAlphaE"] {
                if src.numbers.get(key).is_some_and(|v| *v != 0.0) {
                    return Err(Error::unsupported(format!("Sunao option {key} is not evaluated")));
                }
            }
            let mode = match src.numbers.get("_EmissionMode").copied().unwrap_or(0.0) {
                0.0 => EmissionMode::Add,
                1.0 => EmissionMode::Relight,
                2.0 => EmissionMode::Subtract,
                value => return Err(Error::unsupported(format!("unknown Sunao emission mode {value}"))),
            };
            let mut load_map = |key: &str| {
                let Some(reference) = src.textures.get(key) else { return Ok(None); };
                if reference.scale != [1.0; 2] || reference.offset != [0.0; 2] {
                    return Err(Error::unsupported(format!("{key} uses a Unity UV transform")));
                }
                let texture = resolve(assets, reference.guid)?;
                if texture.kind != AssetKind::Texture {
                    return Err(Error::invalid_input(format!("{key} GUID does not point to a texture")));
                }
                let id = if let Some(&id) = texture_cache.get(&texture.guid) {
                    id
                } else {
                    let id = embedded(doc, texture)?;
                    texture_cache.insert(texture.guid.clone(), id);
                    id
                };
                Ok(Some(id))
            };
            let color = src.colors.get("_EmissionColor").copied().unwrap_or([1.0; 4]);
            let strength = src.numbers.get("_Emission").copied().unwrap_or(1.0);
            if !color[..3].iter().all(|v| v.is_finite() && *v >= 0.0) || !strength.is_finite() || strength < 0.0 {
                return Err(Error::invalid_input("invalid Sunao emission color or strength"));
            }
            Ok(EmissionLayer {
                texture: load_map("_EmissionMap")?,
                mask: load_map("_EmissionMap2")?,
                color: [color[0], color[1], color[2]],
                strength,
                mode,
            })
        })();
        match layer {
            Ok(layer) => emission = Some(layer),
            Err(error) if strict => return Err(error),
            Err(error) => omitted.push(format!("Unity emission: {}", error.message)),
        }
    }
    // Resolve layers before replacing the surface, so preview can retain the
    // base map and coverage when an unsupported emission option is present.
    doc.update_material(slot, &color_hex(base))?;
    doc.set_material_base_factor(slot, Some(base))?;
    doc.set_material_surface(slot, mode, cutoff, double_sided)?;
    doc.set_material_emission(slot, emission)?;
    for (usage, id) in mapped {
        doc.assign_texture_usage(slot, id, usage)?;
    }
    let base_map = src.textures.get("_MainTex");
    let mut remaining: Vec<_> = src.textures.iter()
        .filter(|(key, value)| {
            !matches!(**key, "_MainTex" | "_BumpMap")
                && !(emission.is_some() && matches!(**key, "_EmissionMap" | "_EmissionMap2"))
                && !(matches!(**key, "_BaseColorMap" | "_BaseMap") && Some(*value) == base_map)
        })
        .map(|(&key, value)| format!("{key}={}", value.guid))
        .collect();
    remaining.extend(omitted);
    Ok((remaining, missing))
}

pub(super) fn apply(
    doc: &mut MeshDocument,
    assets: &[PackageAsset],
    model: &PackageAsset,
    strict: bool,
    losses: &mut Vec<CompanionLoss>,
    prefab: Option<(&str, &BTreeMap<ObjectId, Vec<u16>>)>,
) -> Result<(usize, usize), Error> {
    let mut by_guid = BTreeMap::new();
    for asset in assets {
        if by_guid
            .insert(asset.guid.to_ascii_lowercase(), asset)
            .is_some()
        {
            return Err(Error::invalid_input(format!(
                "unitypackage: ambiguous GUID {}",
                asset.guid
            )));
        }
    }
    let mut material_count = 0;
    let mut cache = BTreeMap::new();
    let names: Vec<_> = doc.materials().iter().map(|s| s.name.clone()).collect();
    let remaps = model
        .meta_bytes
        .as_deref()
        .map(serialized_text::material_remaps)
        .transpose();
    if let Some((entry, slots)) = prefab {
        material_count = apply_prefab(doc, &by_guid, model, entry, slots, strict, losses)?;
    } else {
        match remaps {
            Ok(Some(remaps)) => {
                for remap in remaps {
                    let matches: Vec<_> = names
                        .iter()
                        .enumerate()
                        .filter(|(_, name)| {
                            *name == remap.source
                                || name
                                    .strip_prefix("fbx:")
                                    .and_then(|s| s.split_once(':'))
                                    .is_some_and(|(_, original)| original == remap.source)
                        })
                        .collect();
                    let mut apply_one = || -> Result<(Vec<String>, Vec<String>), Error> {
                        let [(slot, _)] = matches.as_slice() else {
                            return Err(Error::invalid_input(
                                "no unique original FBX material slot",
                            ));
                        };
                        let asset = resolve(&by_guid, remap.guid)?;
                        if asset.format_hint != "mat" {
                            return Err(Error::invalid_input("GUID is not a .mat asset"));
                        }
                        apply_material(doc, *slot as u16, asset, &by_guid, &mut cache, strict)
                    };
                    match apply_one() {
                        Ok((remaining, missing)) => {
                            material_count += 1;
                            for detail in missing {
                                loss(
                                    losses,
                                    "material_texture",
                                    format!("{} ({}): {detail}", remap.source, remap.guid),
                                );
                            }
                            if !remaining.is_empty() {
                                loss(
                                    losses,
                                    "material_layers",
                                    format!(
                                        "{} ({}): unapplied map bindings {}",
                                        remap.source,
                                        remap.guid,
                                        remaining.join(", ")
                                    ),
                                );
                            }
                        }
                        Err(error) if strict => return Err(error),
                        Err(error) => loss(
                            losses,
                            "material_remap",
                            format!("{} ({}): {}", remap.source, remap.guid, error.message),
                        ),
                    }
                }
            }
            Ok(None) => {}
            Err(error) if strict => return Err(Error::invalid_input(error.message)),
            Err(error) => loss(losses, "material_remap", error.message),
        }
    }
    let mut pose_count = 0;
    for asset in assets.iter().filter(|a| a.format_hint == "anim") {
        let pose = match serialized_text::facial_pose(&asset.asset_bytes) {
            Ok(Some(pose)) => pose,
            Ok(None) => {
                loss(
                    losses,
                    "animation_kind",
                    format!(
                        "{}: only single-sample blend-shape poses are projected",
                        asset.pathname
                    ),
                );
                continue;
            }
            Err(error) if strict => return Err(Error::invalid_input(error.message)),
            Err(error) => {
                loss(
                    losses,
                    "animation_record",
                    format!("{}: {}", asset.pathname, error.message),
                );
                continue;
            }
        };
        match apply_pose(doc, pose, strict) {
            Ok(ignored) => {
                pose_count += 1;
                if !ignored.is_empty() {
                    loss(
                        losses,
                        "inactive_pose_binding",
                        format!(
                            "{}: absent zero-weight bindings {}",
                            asset.pathname,
                            ignored.join(", ")
                        ),
                    );
                }
            }
            Err(error) if strict => return Err(error),
            Err(error) => loss(
                losses,
                "animation_binding",
                format!("{}: {}", asset.pathname, error.message),
            ),
        }
    }
    Ok((material_count, pose_count))
}

fn apply_prefab(
    doc: &mut MeshDocument,
    assets: &BTreeMap<String, &PackageAsset>,
    model: &PackageAsset,
    entry: &str,
    slots: &BTreeMap<ObjectId, Vec<u16>>,
    strict: bool,
    losses: &mut Vec<CompanionLoss>,
) -> Result<usize, Error> {
    let prefab = assets
        .values()
        .find(|a| a.pathname == entry && a.format_hint == "prefab")
        .ok_or_else(|| Error::invalid_input(format!("unitypackage: no prefab at {entry:?}")))?;
    let source = serialized_text::prefab_renderers(&prefab.asset_bytes)
        .map_err(|e| Error::invalid_input(e.message))?;
    let mut resolved = Vec::new();
    let mut objects = BTreeSet::new();
    let mut mesh_ids = BTreeMap::new();
    for renderer in source {
        if !renderer.model_guid.eq_ignore_ascii_case(&model.guid) {
            return Err(Error::unsupported(format!(
                "prefab object {} references another model asset",
                renderer.object
            )));
        }
        let mut matches = doc
            .objects()
            .iter()
            .filter(|o| o.name == renderer.object.as_ref());
        let object = matches
            .next()
            .filter(|_| matches.next().is_none())
            .ok_or_else(|| {
                Error::unsupported(format!(
                    "no unique FBX object for prefab renderer {}",
                    renderer.object
                ))
            })?;
        if !objects.insert(object.id)
            || mesh_ids
                .insert(renderer.mesh_id, object.definition)
                .is_some_and(|id| id != object.definition)
        {
            return Err(Error::unsupported(
                "prefab has ambiguous renderer or mesh identity",
            ));
        }
        let table = slots
            .get(&object.id)
            .ok_or_else(|| Error::unsupported("FBX object has no material table"))?;
        if table.len() != renderer.materials.len() || table.is_empty() {
            return Err(Error::unsupported(format!(
                "prefab {} has {} material slots but its FBX has {}",
                renderer.object,
                renderer.materials.len(),
                table.len()
            )));
        }
        let mut seen = BTreeMap::new();
        for (&old, guid) in table.iter().zip(renderer.materials) {
            let guid = guid.ok_or_else(|| {
                Error::unsupported(format!(
                    "prefab {} has an unassigned material slot",
                    renderer.object
                ))
            })?;
            if seen
                .insert(old, guid)
                .is_some_and(|prior| !prior.eq_ignore_ascii_case(guid))
            {
                return Err(Error::unsupported(format!(
                    "prefab {} splits a collapsed FBX material slot",
                    renderer.object
                )));
            }
            let asset = resolve(assets, guid)?;
            if asset.format_hint != "mat" {
                return Err(Error::invalid_input(
                    "prefab material GUID is not a .mat asset",
                ));
            }
            resolved.push((object.id, old, asset));
        }
    }
    if objects.len() != doc.objects().len() {
        return Err(Error::unsupported(format!(
            "prefab has {} renderers for {} FBX objects; hierarchy projection is required",
            objects.len(),
            doc.objects().len()
        )));
    }
    let mut cache = BTreeMap::new();
    let mut material_by_source = BTreeMap::new();
    for &(object, old, asset) in &resolved {
        let key = (old, asset.guid.as_str());
        let slot = if let Some(&slot) = material_by_source.get(&key) {
            slot
        } else {
            let inherited = doc.materials()[usize::from(old)].clone();
            let slot =
                doc.add_material(&format!("unity:{}:{old}", asset.guid), &inherited.color)?;
            doc.assign_texture_usage(slot, inherited.texture, TextureUsage::Base)?;
            doc.assign_texture_usage(slot, inherited.normal_texture, TextureUsage::Normal)?;
            let (remaining, missing) =
                apply_material(doc, slot, asset, assets, &mut cache, strict)?;
            for detail in missing {
                loss(
                    losses,
                    "material_texture",
                    format!("{}: {detail}", asset.pathname),
                );
            }
            if !remaining.is_empty() {
                loss(
                    losses,
                    "material_layers",
                    format!(
                        "{}: unapplied map bindings {}",
                        asset.pathname,
                        remaining.join(", ")
                    ),
                );
            }
            material_by_source.insert(key, slot);
            slot
        };
        doc.set_material_override(object, old, Some(slot))?;
    }
    Ok(resolved.len())
}

fn apply_pose(
    doc: &mut MeshDocument,
    pose: serialized_text::FacialPose<'_>,
    strict: bool,
) -> Result<Vec<String>, Error> {
    let mut morphs = Vec::with_capacity(pose.bindings.len());
    let mut seen = BTreeSet::new();
    let mut ignored = Vec::new();
    for binding in pose.bindings {
        // A Unity Animator-relative nested path must be resolved against its
        // prefab hierarchy. The embedded FBX-only projection supports direct
        // named objects and refuses ambiguity rather than guessing a suffix.
        if binding.path.is_empty() || binding.path.contains('/') {
            return Err(Error::unsupported(
                "nested or root Animator paths need prefab projection",
            ));
        }
        let mut objects = doc
            .objects()
            .iter()
            .filter(|o| o.name == binding.path.as_ref());
        let object = objects
            .next()
            .filter(|_| objects.next().is_none())
            .ok_or_else(|| {
                Error::invalid_input(format!("no unique pose target {}", binding.path))
            })?;
        if doc
            .objects()
            .iter()
            .filter(|o| o.definition == object.definition)
            .count()
            != 1
        {
            return Err(Error::unsupported(
                "the target shares a definition with another instance",
            ));
        }
        let def = doc
            .definition(object.definition)
            .ok_or_else(|| Error::invalid_input("missing pose definition"))?;
        if !seen.insert((def.id, binding.morph.clone())) {
            return Err(Error::invalid_input(format!(
                "repeated pose binding {}.{}",
                binding.path, binding.morph
            )));
        }
        if !def.morphs.iter().any(|m| m.name == binding.morph) {
            if !strict && binding.percent == 0.0 {
                ignored.push(format!("{}.{}", binding.path, binding.morph));
                continue;
            }
            return Err(Error::invalid_input(format!(
                "missing pose binding {}.{}",
                binding.path, binding.morph
            )));
        }
        morphs.push(MorphTrack {
            definition: def.id.0,
            morph: binding.morph.into(),
            keys: vec![WeightKey {
                at: 0,
                weight: binding.percent / 100.0,
                ease: Default::default(),
                curve: None,
            }],
        });
    }
    doc.add_clip(ClipRecord {
        name: pose.name.into(),
        length: 1,
        loop_mode: Default::default(),
        window: None,
        fbx_motion: None,
        vmd_motion: None,
        timed_motion: None,
        binary_expression: false,
        expression_overrides: None,
        material_poses: Vec::new(),
        morphs,
        tracks: Vec::new(),
        translations: Vec::new(),
        objects: Vec::new(),
    })?;
    Ok(ignored)
}
