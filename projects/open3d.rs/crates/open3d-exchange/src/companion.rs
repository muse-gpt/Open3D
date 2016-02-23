//! Companion and sidecar import wiring: VRM avatar metadata, VMD motion and
//! VPD pose documents, plus texture decoding dispatch.
//!
//! Standalone companions are inspected without a model. Explicit binding can
//! prepare a VPD pose or VMD model action for a chosen MMD rig.

use std::collections::BTreeMap;

use geometry::{Quat, Vec3, length3, scale3};
use media_skeletal_animation::{Curve, JointId};
use media_types::Error;
use media_mesh::{ClipRecord, ImportReport, MaterialPose, MaterialUvTransform, MorphTrack, RotationKey, RotationTrack, TranslationKey, TranslationTrack, VmdMotion, VmdTranslationKey, VmdTranslationTrack, WeightKey};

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
        duplicates: document.duplicate_bone_names.into_iter().chain(document.duplicate_expression_names).collect(),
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

/// Bind one VPD pose to an imported PMX document as an editable one-frame
/// clip. Source bone and morph names must resolve uniquely. The caller adds the
/// returned clip through its normal edit transaction; this function writes nothing.
/// The target's authored geometry and transforms remain in the PMX import scale.
pub fn prepare_vpd_clip(target: &str, bytes: &[u8], name: &str) -> Result<ClipRecord, Error> {
    let source = data_binary_vpd::import_vpd(bytes, BuildMode::Strict)
        .map_err(|error| Error::invalid_input(error.message).with_context("vpd_code", error.code.as_str()))?;
    let target = open3d_document::decode_document(target)?;
    let mut clip = ClipRecord { fbx_motion: None, vmd_motion: None, timed_motion: None, binary_expression: false, expression_overrides: None, material_poses: Vec::new(), name: name.trim().into(), length: 1, window: None, loop_mode: Default::default(),
        tracks: Vec::new(), translations: Vec::new(), morphs: Vec::new(), objects: Vec::new() };
    if target.clips().iter().any(|existing| existing.name == clip.name) {
        return Err(Error::invalid_input(format!("vpd: clip name {:?} already exists", clip.name)));
    }
    for record in &source.bone_poses {
        let skeleton = target.skeleton().ok_or_else(|| Error::invalid_input("vpd: target has no skeleton"))?;
        let id = skeleton.joint_by_name(&record.name).ok_or_else(|| Error::invalid_input(format!("vpd: missing bone {:?}", record.name)))?;
        let duplicate_prefix = format!("{} [PMX ", record.name);
        if skeleton.joints().iter().any(|joint| joint.name.starts_with(&duplicate_prefix)) {
            return Err(Error::invalid_input(format!("vpd: ambiguous bone {:?}", record.name)));
        }
        let frame = |joint: JointId| skeleton.rest_local(joint)?.inverse().ok_or_else(|| Error::invalid_input("vpd: target rest basis is singular"));
        let bone = skeleton.joint(id).ok_or_else(|| Error::invalid_input("vpd: target joint disappeared"))?;
        let rest = skeleton.rest_local(id)?;
        let joint_rest = Quat::from_basis(&rest.m).ok_or_else(|| Error::invalid_input("vpd: invalid joint basis"))?;
        let [x, y, z, w] = record.rotation;
        let reflected = Quat { x: -x, y: -y, z, w }.normalize().ok_or_else(|| Error::invalid_input("vpd: invalid quaternion"))?;
        let inverse = Quat { x: -joint_rest.x, y: -joint_rest.y, z: -joint_rest.z, w: joint_rest.w };
        let local = inverse.mul(&reflected).mul(&joint_rest);
        let vector = [local.x, local.y, local.z];
        let sin = length3(vector);
        let (axis, degrees) = if sin < 1e-7 { ([1., 0., 0.], 0.) } else { (scale3(vector, sin.recip()), (2. * sin.atan2(local.w)).to_degrees()) };
        let [x, y, z] = record.position;
        let world_offset: Vec3 = [x, y, -z];
        if !world_offset.iter().all(|coordinate| coordinate.is_finite()) { return Err(Error::invalid_input("vpd: non-finite translation")); }
        let offset = if let Some(parent) = bone.parent { frame(parent)?.apply_vector(world_offset) } else { world_offset };
        clip.tracks.push(RotationTrack { joint: record.name.clone(), keys: vec![RotationKey { at: 0, axis, degrees, ease: Default::default(), curve: None }] });
        clip.translations.push(TranslationTrack { joint: record.name.clone(), keys: vec![TranslationKey { at: 0, offset, ease: Default::default(), curve: None }] });
    }
    let mut assigned = std::collections::BTreeSet::new();
    for record in &source.expression_poses {
        let duplicate_prefix = format!("{} [PMX ", record.name);
        let mut candidates = target.definitions().iter().flat_map(|d| d.morphs.iter().map(move |m| (d.id, &m.name)))
            .filter(|(_, name)| name.as_str() == record.name || name.starts_with(&duplicate_prefix));
        let Some((id, morph)) = candidates.next() else { return Err(Error::invalid_input(format!("vpd: missing morph {:?}", record.name))); };
        if morph != &record.name || candidates.next().is_some() || !assigned.insert((id, morph)) {
            return Err(Error::invalid_input(format!("vpd: ambiguous or duplicate morph {:?}", record.name)));
        }
        clip.morphs.push(MorphTrack { definition: id.0, morph: morph.clone(), keys: vec![WeightKey { at: 0, weight: record.weight, ease: Default::default(), curve: None }] });
    }
    clip.validate()?;
    Ok(clip)
}

/// Binds the bone and expression tracks of a VMD at its native 30 fps.
/// Cameras and nonempty light, shadow or IK blocks require a different host.
pub fn prepare_vmd_clip(target: &str, bytes: &[u8], name: &str) -> Result<ClipRecord, Error> {
    let source = data_binary_vmd::import_vmd(bytes, BuildMode::SoftPreview)
        .map_err(|error| Error::invalid_input(error.message).with_context("vmd_code", error.code.as_str()))?;
    if source.losses.soft_entries.iter().chain(&source.losses.fatal_entries).next().is_some() {
        return Err(Error::invalid_input("VMD conflicting keys at the same name and frame"));
    }
    let tail = &bytes[bytes.len() - source.trailing_bytes as usize..];
    if !source.camera_keyframes.is_empty() || !matches!(tail.len(), 0 | 4 | 8 | 12) || tail.iter().any(|&v| v != 0) {
        return Err(Error::unsupported("VMD camera, light, self-shadow or IK/visibility sections are not supported by model binding"));
    }
    let document = open3d_document::decode_document(target)?;
    let name = name.trim();
    if document.clip(name).is_some() {
        return Err(Error::invalid_input(format!("VMD clip {name:?} already exists")));
    }
    let mut bones = BTreeMap::<_, Vec<_>>::new();
    let mut shapes = BTreeMap::<_, Vec<_>>::new();
    let mut end = 0;
    for key in &source.bone_keyframes {
        bones.entry(key.name.as_str()).or_default().push(key);
        end = end.max(key.frame);
    }
    for key in &source.expression_keyframes {
        shapes.entry(key.name.as_str()).or_default().push(key);
        end = end.max(key.frame);
    }
    let mut rotations = Vec::new();
    let mut translations = Vec::new();
    for (name, mut keys) in bones {
        let skeleton = document.skeleton().ok_or_else(|| Error::invalid_input("VMD target has no skeleton"))?;
        let id = skeleton.joint_by_name(name).ok_or_else(|| Error::invalid_input(format!("VMD missing bone {name:?}")))?;
        if skeleton.joints().iter().any(|joint| joint.name.starts_with(&format!("{name} [PMX "))) {
            return Err(Error::invalid_input(format!("VMD ambiguous bone {name:?}")));
        }
        let rest = Quat::from_basis(&skeleton.rest_local(id)?.m).ok_or_else(|| Error::invalid_input("VMD invalid joint basis"))?;
        let inverse = Quat { x: -rest.x, y: -rest.y, z: -rest.z, w: rest.w };
        keys.sort_unstable_by_key(|key| key.frame);
        let mut turns = Vec::with_capacity(keys.len());
        let mut offsets = Vec::with_capacity(keys.len());
        for key in keys {
            let mut curves = [Curve { x1: 0., y1: 0., x2: 1., y2: 1. }; 4];
            for (axis, curve) in curves.iter_mut().enumerate() {
                let handles = [0, 4, 8, 12].map(|i| key.interpolation[i + axis]);
                if handles.iter().any(|&v| v > 127) {
                    return Err(Error::invalid_input(format!("VMD invalid interpolation for {name:?} at {}", key.frame)));
                }
                let [x1, y1, x2, y2] = handles.map(|v| f32::from(v) / 127.);
                *curve = Curve { x1, y1, x2, y2 };
            }
            let [x, y, z, w] = key.rotation;
            let source = Quat { x: -x, y: -y, z, w }.normalize().ok_or_else(|| Error::invalid_input("VMD invalid quaternion"))?;
            let local = inverse.mul(&source).mul(&rest);
            let vector = [local.x, local.y, local.z];
            let sin = length3(vector);
            let (axis, degrees) = if sin < 1e-7 { ([1., 0., 0.], 0.) } else { (scale3(vector, sin.recip()), (2. * sin.atan2(local.w)).to_degrees()) };
            turns.push(RotationKey { at: key.frame, axis, degrees, ease: Default::default(), curve: Some(curves[3]) });
            let [x, y, z] = key.position;
            offsets.push(VmdTranslationKey { at: key.frame, offset: [x, y, -z], curves: [curves[0], curves[1], curves[2]] });
        }
        rotations.push(RotationTrack { joint: name.into(), keys: turns });
        translations.push(VmdTranslationTrack { joint: name.into(), keys: offsets });
    }
    let mut morphs = Vec::new();
    for (name, mut keys) in shapes {
        let duplicate = format!("{name} [PMX ");
        let mut candidates = document.definitions().iter().flat_map(|d| d.morphs.iter().map(move |m| (d.id, &m.name)))
            .filter(|(_, candidate)| candidate.as_str() == name || candidate.starts_with(&duplicate));
        let Some((id, matched)) = candidates.next() else { return Err(Error::invalid_input(format!("VMD missing morph {name:?}"))); };
        if matched != name || candidates.next().is_some() {
            return Err(Error::invalid_input(format!("VMD ambiguous morph {name:?}")));
        }
        keys.sort_unstable_by_key(|key| key.frame);
        morphs.push(MorphTrack { definition: id.0, morph: name.into(), keys: keys.into_iter().map(|key|
            WeightKey { at: key.frame, weight: key.weight, ease: Default::default(), curve: None }).collect() });
    }
    let clip = ClipRecord { fbx_motion: None, vmd_motion: Some(VmdMotion { translations }), timed_motion: None, binary_expression: false, expression_overrides: None, material_poses: Vec::new(), name: name.into(),
        length: end.max(1), window: None, loop_mode: Default::default(), tracks: rotations, translations: Vec::new(), morphs, objects: Vec::new() };
    clip.validate()?;
    Ok(clip)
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
    let document = data_text_vrm::import_vrm(json)?;
    Ok(vrm_sidecar(&document))
}

pub(super) fn project_vrm_expressions(
    source: &VrmDocument,
    document: &mut media_mesh::MeshDocument,
    source_map: &media_mesh::import::GltfSourceMap,
    strict: bool,
) -> Result<(VrmReport, usize), Error> {
    let mut report = vrm_sidecar(source);
    let mut projected = 0;
    if source.kind == Some(data_text_vrm::VrmKind::Vrm10) {
        if let Some(skeleton) = document.skeleton() {
            let mut humanoid = BTreeMap::new();
            let mut joints = std::collections::BTreeSet::new();
            for bone in &source.humanoid {
                let entry = bone.node.and_then(|node| source_map.joints.get(&node))
                    .and_then(|&id| skeleton.joint(media_skeletal_animation::JointId(id)));
                let Some(joint) = entry else {
                    report.losses.push(format!("VRM humanoid bone {:?} has no imported joint", bone.bone));
                    continue;
                };
                if humanoid.contains_key(&bone.bone) || !joints.insert(joint.id) {
                    return Err(Error::invalid_input(format!("VRM humanoid repeats {:?} or its joint", bone.bone)));
                }
                humanoid.insert(bone.bone.clone(), joint.name.clone());
            }
            document.set_humanoid(humanoid)?;
        }
        if let Some(look_at) = &source.look_at {
            match (look_at.kind.as_deref(), look_at.range_maps) {
                (Some("expression"), Some(maps)) => document.set_expression_gaze(maps)?,
                (Some("expression"), None) if strict => return Err(Error::invalid_input("invalid VRM lookAt range map")),
                (Some("expression"), None) => {}, // Already reported by the parser.
                _ => report.losses.push("VRM bone lookAt is not evaluated".into()),
            }
        }
    }
    for expression in &source.expressions {
        let name = &expression.name;
        if !expression.invalid_binding && expression.legacy_material_values.is_empty() && expression.legacy_morph_binds.is_empty() && expression.morph_binds.is_empty()
            && expression.material_colors.is_empty() && expression.texture_transforms.is_empty()
            && expression.overrides == Default::default()
        {
            continue;
        }
        let result = (|| {
            if expression.invalid_binding {
                return Err(Error::invalid_input("invalid VRM expression binding array"));
            }
            let material_poses = if source.kind == Some(data_text_vrm::VrmKind::Vrm0x) {
                media_mesh::import::legacy_material_poses(&expression.legacy_material_values, source_map, document)?
            } else {
                vrm_material_poses(expression, source_map, document)?
            };
            let mut tracks = Vec::with_capacity(expression.morph_binds.len() + expression.legacy_morph_binds.len());
            let mut seen = std::collections::BTreeSet::new();
            for &(mesh, index, weight) in &expression.legacy_morph_binds {
                let definition = source_map.meshes.get(mesh).copied().flatten()
                    .ok_or_else(|| Error::invalid_input(format!("source mesh {mesh} has no imported definition")))?;
                let morph = document.definition(definition).and_then(|d| d.morphs.get(index))
                    .ok_or_else(|| Error::invalid_input(format!("source mesh {mesh} has no morph {index}")))?;
                if !seen.insert((definition.0, index)) {
                    return Err(Error::invalid_input(format!("duplicate morph {index} on source mesh {mesh}")));
                }
                // VRM 0.x targets a mesh, so all placements of its definition share this expression.
                tracks.push(MorphTrack { definition: definition.0, morph: morph.name.clone(),
                    keys: vec![WeightKey { at: 0, weight, ease: Default::default(), curve: None }] });
            }
            for &(node, index, weight) in &expression.morph_binds {
                let object = source_map.nodes.get(&node).and_then(|id| document.objects().iter().find(|object| object.id == *id))
                    .ok_or_else(|| Error::invalid_input(format!("node {node} has no imported mesh placement")))?;
                if document.objects().iter().filter(|other| other.definition == object.definition).count() != 1 {
                    return Err(Error::unsupported(format!("node {node} shares a morph definition; the instances cannot be driven separately")));
                }
                let morph = document.definition(object.definition).and_then(|definition| definition.morphs.get(index))
                    .ok_or_else(|| Error::invalid_input(format!("node {node} has no morph {index}")))?;
                if !seen.insert((object.definition.0, index)) {
                    return Err(Error::invalid_input(format!("duplicate morph {index} on node {node}")));
                }
                tracks.push(MorphTrack { definition: object.definition.0, morph: morph.name.clone(),
                    keys: vec![WeightKey { at: 0, weight, ease: Default::default(), curve: None }] });
            }
            document.add_clip(ClipRecord { name: format!("VRM:{name}"), length: 1, loop_mode: Default::default(),
                window: None, fbx_motion: None, vmd_motion: None, timed_motion: None, binary_expression: expression.is_binary, expression_overrides: (source.kind == Some(data_text_vrm::VrmKind::Vrm10)).then_some(expression.overrides), material_poses, morphs: tracks, tracks: Vec::new(), translations: Vec::new(), objects: Vec::new() })
        })();
        match result {
            Ok(()) => projected += 1,
            Err(error) if strict => return Err(error.with_context("vrm_expression", name.clone())),
            Err(error) => report.losses.push(format!("VRM expression {name:?}: {}", error.message)),
        }
    }
    Ok((report, projected))
}

fn vrm_material_poses(
    expression: &data_text_vrm::Expression,
    source_map: &media_mesh::import::GltfSourceMap,
    document: &media_mesh::MeshDocument,
) -> Result<Vec<MaterialPose>, Error> {
    let mut poses = BTreeMap::<u16, MaterialPose>::new();
    let slot_for = |material: usize| {
        source_map.materials.get(material).copied()
            .ok_or_else(|| Error::invalid_input(format!("source material {material} does not exist")))
    };
    for (material, channel, rgba) in &expression.material_colors {
        let slot = slot_for(*material)?;
        let pose = poses.entry(slot).or_insert(MaterialPose { slot, ..Default::default() });
        let mtoon = document.materials()[usize::from(slot)].mtoon;
        let rgb = [rgba[0], rgba[1], rgba[2]];
        let duplicate = match channel.as_str() {
            "shadeColor" if mtoon.is_some() => pose.shade_color.replace(rgb).is_some(),
            "rimColor" if mtoon.is_some() => pose.rim_color.replace(rgb).is_some(),
            "outlineColor" if mtoon.and_then(|m| m.outline).is_some() => pose.outline_color.replace(rgb).is_some(),
            "matcapColor" if mtoon.and_then(|m| m.rim).and_then(|r| r.matcap).is_some() => pose.matcap_color.replace(rgb).is_some(),
            "color" => pose.base_color.replace(*rgba).is_some(),
            "emissionColor" if !source_map.unlit_materials.contains(material) => pose.emission_color.replace([rgba[0], rgba[1], rgba[2]]).is_some(),
            _ => return Err(Error::unsupported(format!("material {material} expression channel {channel:?} has no supported shader input"))),
        };
        if duplicate {
            return Err(Error::invalid_input(format!("duplicate {channel:?} binding on source material {material}")));
        }
    }
    for &(material, scale, offset) in &expression.texture_transforms {
        let slot = slot_for(material)?;
        if source_map.unsupported_uv_materials.contains(&material) {
            return Err(Error::unsupported(format!("material {material} expression cannot use its authored UV layout")));
        }
        let pose = poses.entry(slot).or_insert(MaterialPose { slot, ..Default::default() });
        if pose.uv_transform.replace(MaterialUvTransform::from_top_left(scale, offset)).is_some() {
            return Err(Error::invalid_input(format!("duplicate UV binding on source material {material}")));
        }
    }
    Ok(poses.into_values().collect())
}

fn vrm_sidecar(document: &VrmDocument) -> VrmReport {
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
    VrmReport {
        schema: schema.to_owned(),
        name: document.meta.name.clone(),
        authors: document.meta.authors.clone(),
        humanoid_bones: document.humanoid.len(),
        expressions: document.expressions.len(),
        has_look_at: document.look_at.is_some(),
        spring_bone_groups: document.spring_bones.len(),
        colliders,
        has_first_person: document.first_person.is_some(),
        first_person,
        mtoon_materials,
        mtoon,
        unknown_extensions: document.unknown_extensions.iter().cloned().collect(),
        losses: document.losses.clone(),
    }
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
    // Asset references can use either separator, including Blender's // prefix mixed with Windows separators.
    let filename = uri.rsplit(['/', '\\']).next().unwrap_or_default();
    let extension = std::path::Path::new(filename)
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
