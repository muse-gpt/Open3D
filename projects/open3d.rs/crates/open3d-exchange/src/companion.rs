//! Companion and sidecar import wiring: VRM avatar metadata, VMD motion and
//! VPD pose documents, plus texture decoding dispatch.
//!
//! This module only orchestrates Boost's neutral readers. It does not evaluate
//! a motion against a skeleton, apply a pose, render an avatar or invent a
//! missing geometry; parsed facts are surfaced in a structured report, and every
//! unevaluated or unsupported feature is recorded rather than dropped.

use std::collections::BTreeMap;

use media_types::Error;
use media_mesh::ImportReport;

use data_binary_pmx::{BuildMode, CompanionBinding, MotionRole};
use data_binary_vmd::VmdDocument;
use data_binary_vpd::VpdDocument;
use data_text_vrm::VrmDocument;

/// One summarized loss carried from a Boost companion or VRM reader.
#[derive(Clone, Debug, PartialEq, Eq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct CompanionLoss {
    /// Stable source code.
    pub code: String,
    /// Human-readable detail.
    pub message: String,
    /// Whether the loss is recoverable (soft) or fatal.
    pub soft: bool,
}

/// Conventional MMD VMD timebase. A VMD container does not carry its own frame
/// rate; this is the fixed playback timebase the companion binds against.
pub const VMD_DEFAULT_FRAMES_PER_SECOND: f32 = 30.0;

/// One reported binding conflict, projected from the neutral motion binding.
#[derive(Clone, Debug, PartialEq, Eq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct BindingConflictSummary {
    /// Stable machine code: `motion.duplicate-name` or `motion.missing-target`.
    pub code: String,
    /// Which role the unbound source was for (`Bone` / `Morph` / `Camera`).
    pub role: String,
    /// The source name from the accompanying file.
    pub source_name: String,
    /// The target name that did not resolve, when it is a missing target.
    pub target_name: Option<String>,
    /// Human-readable explanation.
    pub message: String,
}

/// Matched source/target pairs and unresolved conflicts for one role.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct BindingSummary {
    /// Source index matched to its target index, in source order.
    pub matched: Vec<(usize, usize)>,
    /// Conflicts the caller must resolve before applying the motion.
    pub conflicts: Vec<BindingConflictSummary>,
}

/// Combined target binding for one companion document: bone tracks and morph
/// tracks matched independently against the target model's names.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct CompanionBindingSummary {
    /// Bone track binding against target bone names.
    pub bones: BindingSummary,
    /// Morph / expression track binding against target morph names.
    pub morphs: BindingSummary,
}

fn role_label(role: MotionRole) -> &'static str {
    match role {
        MotionRole::Bone => "Bone",
        MotionRole::Morph => "Morph",
        MotionRole::Camera => "Camera",
    }
}

fn binding_summary(binding: &CompanionBinding) -> CompanionBindingSummary {
    let project = |report: &data_binary_pmx::BindingReport| BindingSummary {
        matched: report.matched.clone(),
        conflicts: report
            .conflicts
            .iter()
            .map(|conflict| BindingConflictSummary {
                code: conflict.code.to_owned(),
                role: role_label(conflict.role).to_owned(),
                source_name: conflict.source_name.clone(),
                target_name: conflict.target_name.clone(),
                message: conflict.message.clone(),
            })
            .collect(),
    };
    CompanionBindingSummary { bones: project(&binding.bones), morphs: project(&binding.morphs) }
}

/// Which companion document the report describes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum CompanionKind {
    /// VMD motion data.
    Vmd,
    /// VPD pose data.
    Vpd,
}

/// Structured report for an imported VMD or VPD companion document.
#[derive(Clone, Debug, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct CompanionReport {
    /// Which companion format was parsed.
    pub kind: CompanionKind,
    /// Whether the companion parsed completely under the active build mode.
    pub complete: bool,
    /// Bone records retained (bone keyframes for VMD, bone poses for VPD).
    pub bone_records: usize,
    /// Expression records retained.
    pub expression_records: usize,
    /// Camera keyframes retained (VMD only; zero for VPD).
    pub camera_records: usize,
    /// Reused names, in first-seen order.
    pub duplicates: Vec<String>,
    /// Soft and fatal losses the reader recorded.
    pub losses: Vec<CompanionLoss>,
    /// Declared frame rate of the source. VMD uses the fixed MMD 30fps timebase;
    /// a VPD pose has no frame timeline, so this is zero.
    pub frames_per_second: f32,
    /// Result of matching retained bone/morph names against the target model.
    pub binding: CompanionBindingSummary,
}

fn collect_losses(soft: &[data_binary_pmx::LossEntry], fatal: &[data_binary_pmx::LossEntry]) -> Vec<CompanionLoss> {
    let mut losses: Vec<CompanionLoss> = soft
        .iter()
        .map(|entry| CompanionLoss { code: entry.code.clone(), message: entry.message.clone(), soft: true })
        .collect();
    losses.extend(
        fatal
            .iter()
            .map(|entry| CompanionLoss { code: entry.code.clone(), message: entry.message.clone(), soft: false }),
    );
    losses
}

/// Imports a VMD motion companion into a structured report.
pub fn import_vmd(bytes: &[u8], strict: bool) -> Result<CompanionReport, Error> {
    import_vmd_bound(bytes, strict, &[], &[])
}

/// Imports a VMD motion companion and binds its retained bone/morph track names
/// against the target model's bone and morph names.
pub fn import_vmd_bound(
    bytes: &[u8],
    strict: bool,
    bone_names: &[String],
    morph_names: &[String],
) -> Result<CompanionReport, Error> {
    let mode = if strict { BuildMode::Strict } else { BuildMode::SoftPreview };
    let document: VmdDocument = data_binary_vmd::import_vmd(bytes, mode)
        .map_err(|source| Error::invalid_input(source.message).with_context("vmd_code", source.code.as_str()))?;
    let binding = binding_summary(&document.bind_targets(bone_names, morph_names));
    let losses = collect_losses(&document.losses.soft_entries, &document.losses.fatal_entries);
    Ok(CompanionReport {
        kind: CompanionKind::Vmd,
        complete: document.complete,
        bone_records: document.bone_keyframes.len(),
        expression_records: document.expression_keyframes.len(),
        camera_records: document.camera_keyframes.len(),
        duplicates: document.duplicate_expression_names,
        losses,
        frames_per_second: VMD_DEFAULT_FRAMES_PER_SECOND,
        binding,
    })
}

/// Imports a VPD pose companion into a structured report.
pub fn import_vpd(bytes: &[u8], strict: bool) -> Result<CompanionReport, Error> {
    import_vpd_bound(bytes, strict, &[], &[])
}

/// Imports a VPD pose companion and binds its retained bone/expression pose
/// names against the target model's bone and morph names.
pub fn import_vpd_bound(
    bytes: &[u8],
    strict: bool,
    bone_names: &[String],
    morph_names: &[String],
) -> Result<CompanionReport, Error> {
    let mode = if strict { BuildMode::Strict } else { BuildMode::SoftPreview };
    let document: VpdDocument = data_binary_vpd::import_vpd(bytes, mode)
        .map_err(|source| Error::invalid_input(source.message).with_context("vpd_code", source.code.as_str()))?;
    let binding = binding_summary(&document.bind_targets(bone_names, morph_names));
    let losses = collect_losses(&document.losses.soft_entries, &document.losses.fatal_entries);
    Ok(CompanionReport {
        kind: CompanionKind::Vpd,
        complete: document.complete,
        bone_records: document.bone_poses.len(),
        expression_records: document.expression_poses.len(),
        camera_records: 0,
        duplicates: document.duplicate_bone_names,
        losses,
        frames_per_second: 0.0,
        binding,
    })
}

/// Retained facts for one MToon material hint carried on a glTF material.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct MtoonReport {
    /// glTF material index the hint applies to.
    pub material: usize,
    /// Shade texture index into the glTF `textures` array, when present.
    pub shade_texture: Option<usize>,
    /// Outline mode label, when present.
    pub outline_mode: Option<String>,
    /// Outline width multiplier, when present.
    pub outline_width: Option<f32>,
    /// Outline color RGBA in 0..1, when present.
    pub outline_color: Option<[f32; 4]>,
    /// Rim color RGBA in 0..1, when present.
    pub rim_color: Option<[f32; 4]>,
    /// Rim lighting mix, when present.
    pub rim_lighting_mix: Option<f32>,
    /// Emissive color RGB in 0..1, when present.
    pub emissive_color: Option<[f32; 3]>,
}

/// First-person settings retained from the legacy `VRMFirstPerson` block.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct FirstPersonReport {
    /// First-person bone node index, when present.
    pub bone: Option<usize>,
    /// Offset from the first-person bone, when present.
    pub offset: Option<[f32; 3]>,
    /// Per-mesh first-person flag: (mesh node/index, source flag label).
    pub mesh_flags: Vec<(usize, String)>,
}

/// Summarized VRM sidecar metadata carried beside the neutral glTF geometry.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct VrmReport {
    /// Detected schema label: `1.0` or `0.x`.
    pub schema: String,
    /// Avatar display name.
    pub name: Option<String>,
    /// Author or author list.
    pub authors: Vec<String>,
    /// Humanoid bone mappings retained.
    pub humanoid_bones: usize,
    /// Expression / blendshape clips retained.
    pub expressions: usize,
    /// Whether a gaze (look-at) block is present.
    pub has_look_at: bool,
    /// Spring-bone groups retained.
    pub spring_bone_groups: usize,
    /// Spring-bone colliders retained across all groups.
    pub colliders: usize,
    /// Whether a first-person block is present.
    pub has_first_person: bool,
    /// First-person settings, when present.
    pub first_person: Option<FirstPersonReport>,
    /// MToon material hints retained.
    pub mtoon_materials: usize,
    /// Per-material MToon parameters, in source order.
    pub mtoon: Vec<MtoonReport>,
    /// Extension names the source carries but this reader does not represent.
    pub unknown_extensions: Vec<String>,
    /// Per-feature losses recorded for the read-only preview.
    pub losses: Vec<String>,
}

/// Parses a VRM sidecar from the carrier glTF JSON.
pub fn import_vrm_sidecar(json: &str) -> Result<VrmReport, Error> {
    let document: VrmDocument = data_text_vrm::import_vrm(json)?;
    let schema = match document.kind {
        Some(data_text_vrm::VrmKind::Vrm10) => "1.0",
        Some(data_text_vrm::VrmKind::Vrm0x) => "0.x",
        None => "unknown",
    };
    let colliders = document.spring_bones.iter().map(|group| group.colliders.len()).sum();
    let first_person = document.first_person.as_ref().map(|first| FirstPersonReport {
        bone: first.bone,
        offset: first.offset,
        mesh_flags: first.mesh_flags.clone(),
    });
    let mtoon: Vec<MtoonReport> = document
        .mtoon
        .iter()
        .map(|material| MtoonReport {
            material: material.material,
            shade_texture: material.shade_texture,
            outline_mode: material.outline_mode.clone(),
            outline_width: material.outline_width,
            outline_color: material.outline_color,
            rim_color: material.rim_color,
            rim_lighting_mix: material.rim_lighting_mix,
            emissive_color: material.emissive_color,
        })
        .collect();
    let mtoon_materials = mtoon.len();
    Ok(VrmReport {
        schema: schema.to_owned(),
        name: document.meta.name,
        authors: document.meta.authors,
        humanoid_bones: document.humanoid.len(),
        expressions: document.expressions.len(),
        has_look_at: document.look_at.is_some(),
        spring_bone_groups: document.spring_bones.len(),
        colliders,
        has_first_person: document.first_person.is_some(),
        first_person,
        mtoon_materials,
        mtoon,
        unknown_extensions: document.unknown_extensions.into_iter().collect(),
        losses: document.losses,
    })
}

/// Decodes a companion texture through the shared image decoders.
///
/// The dispatch keys off the URI extension; a format the decoders do not cover
/// returns an explicit unsupported error rather than a silent empty bitmap.
pub fn decode_texture(uri: &str, bytes: &[u8]) -> Result<media_image::Bitmap, Error> {
    // The exchange host does not impose its own pixel cap: the shared decoders
    // default to an unbounded budget, and a texture that exceeds the host's
    // actual memory shows up as an allocation failure rather than a 1 MP
    // rejection. Streaming / on-demand decode remains a future host concern.
    let limits = media_image::DecodeLimits::unbounded();
    let extension = std::path::Path::new(uri)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let decoded = match extension.as_str() {
        "png" => media_image::decode_png(bytes, limits),
        "jpg" | "jpeg" => media_image::decode_jpeg(bytes, limits),
        "tga" => media_image::decode_tga(bytes, limits),
        "bmp" => media_image::decode_bmp(bytes, limits),
        "dds" => media_image::decode_dds(bytes, limits),
        "psd" => media_image::decode_psd(bytes, limits),
        "exr" => media_image::decode_exr(bytes, limits),
        other => {
            return Err(Error::unsupported(format!("texture format `{other}` (`{uri}`) is not decoded")));
        }
    };
    decoded.map(|image| image.bitmap).map_err(|source| {
        Error::media(source.to_string()).with_context("texture_uri", uri.to_owned())
    })
}

/// Decodes every texture entry for the import report; an undecodable URI is
/// recorded as a warning instead of being silently dropped.
pub fn decode_textures(resources: &BTreeMap<String, Vec<u8>>, report: &mut ImportReport) {
    for (uri, bytes) in resources {
        if decode_texture(uri, bytes).is_err() {
            report.warnings.push(format!("texture `{uri}` was not decoded by a shared image decoder"));
        }
    }
}
