//! Pose and clip evaluation over the document: the same frame the viewport draws.
//!
//! The animation domain owns the review pose and clip requests, the evaluated
//! state and the health check that samples it. [`run_animation`] executes one
//! typed animation command against the caller's private document copy.

use std::collections::BTreeMap;

use geometry::{Affine3, Vec3};
use media_mesh::MeshDocument;
use media_types::Error;
use open3d_document::decode_document;
use open3d_types::{MaterialSummary, VertexRecord};

use crate::command::{AnimationCommand, AnimationResult, ClipAddResult, ClipRemoveResult, SkeletonClearResult, SkeletonSetResult};
use crate::skeletal::SkeletonDeclaration;

/// A pose applied to skinned definitions for one picture.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderPose {
    /// Declared joints and the turns or translations to apply.
    pub skeleton: SkeletonDeclaration,
    /// Clamp hinged joints to their range.
    pub clamp: bool,
}

impl RenderPose {
    /// A pose that clamps hinged joints, the wire default.
    #[must_use]
    pub fn new(skeleton: SkeletonDeclaration) -> Self {
        Self { skeleton, clamp: true }
    }
}
/// One stored clip sampled at a project frame.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderClip {
    /// Project clock override. Native FBX clips default to their source frame rate.
    pub fps: Option<f32>,
    /// Clip name stored in the document.
    pub name: String,
    /// Project frame mapped through the clip window.
    pub frame: f32,
}
/// A copy of the document with every visible placement baked and posed.
///
/// The pose is applied to the control cage, then the definition's modifier stack
/// runs on the deformed cage, so a review is the same shape a host would export.
/// The neutral evaluator keeps object ids, material slots and embedded textures,
/// so material and object-id passes still name the original objects.
pub fn pose_document(document: &MeshDocument, request: &RenderPose) -> Result<MeshDocument, Error> {
    let (skeleton, pose) = crate::skeletal::posed(&request.skeleton, request.clamp)?;
    let state = media_mesh::EvaluatedState {
        material_poses: Vec::new(), affine_world: None,
        skeleton: Some(skeleton),
        pose,
        object_offsets: BTreeMap::new(),
        morph_weights: BTreeMap::new(),
    };
    document.evaluated_view(&state)
}
/// A copy of the document evaluated at one frame of a stored clip.
///
/// Every channel the clip carries is applied on one clock: joint turns and
/// translations, placement offsets and shape-key weights, mapped through the
/// clip's time window and loop mode by the neutral evaluator.
pub fn clip_document(document: &MeshDocument, request: &RenderClip) -> Result<MeshDocument, Error> {
    let state = document.evaluate_clip_at_rate(&request.name, request.frame, request.fps)?;
    document.evaluated_view(&state)
}
/// What to evaluate: a pose or clip at a frame, and the frame rate.
#[derive(Debug, Clone, Default)]
pub struct EvaluateOptions {
    /// Optional declared pose.
    pub pose: Option<RenderPose>,
    /// Optional stored clip sampled through its window.
    pub clip: Option<RenderClip>,
    /// Frames per second used to turn the frame number into seconds; defaults to 24.
    pub fps: Option<f32>,
}

/// One joint in an evaluation: rest-space endpoints, local turn and world matrix.
#[derive(Debug, Clone, PartialEq)]
pub struct EvaluatedJoint {
    /// Joint name.
    pub name: String,
    /// Parent joint name, `None` for a root.
    pub parent: Option<String>,
    /// World head in millimetres.
    pub head: Vec3,
    /// World tail in millimetres.
    pub tail: Vec3,
    /// Bone length in millimetres.
    pub length: f32,
    /// Local turn in `[x, y, z, w]` order.
    pub rotation: [f32; 4],
    /// Local translation offset in millimetres.
    pub translation: Vec3,
    /// World transform as a column-major 4×4 array.
    pub world: Vec<f32>,
}

/// One shape key and the weight the evaluation used.
#[derive(Debug, Clone, PartialEq)]
pub struct EvaluatedMorph {
    /// Definition id.
    pub definition: u32,
    /// Shape-key name.
    pub morph: String,
    /// Effective weight.
    pub weight: f32,
}

/// One placement and its evaluated world-space geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct EvaluatedObject {
    /// Stable placement id.
    pub id: u32,
    /// Placement name.
    pub name: String,
    /// Source definition id.
    pub source_definition: u32,
    /// Whether the placement is visible.
    pub visible: bool,
    /// Definition the evaluated view assigned, present for visible placements.
    pub definition: Option<u32>,
    /// Rest placement transform plus any clip offset, column-major 4×4.
    pub transform: Option<Vec<f32>>,
    /// Placement translation offset from the clip in millimetres.
    pub offset: Option<Vec3>,
    /// Deformed world-space vertices, absent for hidden placements.
    pub vertices: Option<Vec<VertexRecord>>,
}

/// The complete state at one instant of one revision.
#[derive(Debug, Clone, PartialEq)]
pub struct EvaluationResult {
    /// Document revision.
    pub revision: u32,
    /// Sampled clip frame, or `None` outside clip evaluation.
    pub frame: Option<f32>,
    /// Frames per second used for `time_seconds`.
    pub fps: f32,
    /// Frame time in seconds, or `None` outside clip evaluation.
    pub time_seconds: Option<f32>,
    /// Joints in declaration order.
    pub joints: Vec<EvaluatedJoint>,
    /// Shape keys across definitions.
    pub morphs: Vec<EvaluatedMorph>,
    /// Material slots the evaluated view carries.
    pub materials: Vec<MaterialSummary>,
    /// Placements in document order.
    pub objects: Vec<EvaluatedObject>,
}

/// Evaluates a resident document at one instant and answers the complete native state.
pub fn evaluate_document(document: &MeshDocument, options: &EvaluateOptions) -> Result<EvaluationResult, Error> {
    let resolved = open3d_modeling::model::resolve_models(document)?;
    let document = &resolved;
    let source_fps = options.clip.as_ref().and_then(|clip| document.clip(&clip.name))
        .and_then(media_mesh::ClipRecord::source_fps);
    let rate = options.clip.as_ref().and_then(|clip| clip.fps).or(options.fps);
    let fps = rate.or(source_fps).unwrap_or_else(default_fps);
    if !(fps.is_finite() && fps > 0.0) {
        return Err(Error::invalid_input(format!("evaluate: {fps} frames per second is not a rate")));
    }
    let (state, frame) = match (&options.pose, &options.clip) {
        (Some(_), Some(_)) => return Err(Error::invalid_input("evaluate takes a pose or a clip, not both")),
        (Some(pose), None) => {
            let (skeleton, solved) = crate::skeletal::posed(&pose.skeleton, pose.clamp)?;
            (
                media_mesh::EvaluatedState {
                    material_poses: Vec::new(), affine_world: None,
                    skeleton: Some(skeleton),
                    pose: solved,
                    object_offsets: BTreeMap::new(),
                    morph_weights: BTreeMap::new(),
                },
                None,
            )
        }
        (None, Some(clip)) => (document.evaluate_clip_at_rate(&clip.name, clip.frame, rate)?, Some(clip.frame)),
        (None, None) => {
            let skeleton = document.skeleton().cloned();
            let pose = skeleton.as_ref().map_or_else(media_skeletal_animation::Pose::default, media_skeletal_animation::Pose::rest);
            (media_mesh::EvaluatedState { material_poses: Vec::new(), affine_world: None, skeleton, pose, object_offsets: BTreeMap::new(), morph_weights: BTreeMap::new() }, None)
        }
    };
    let view = document.evaluated_view(&state)?;
    let mut joints = Vec::new();
    if let Some(skeleton) = &state.skeleton {
        let world = state.joint_world()?.ok_or_else(|| Error::invalid_input("evaluate: no posed world"))?;
        let ends = skeleton.endpoints(&world);
        for (index, joint) in skeleton.joints().iter().enumerate() {
            let rotation = state.pose.rotation(joint.id);
            joints.push(EvaluatedJoint {
                name: joint.name.clone(),
                parent: joint.parent.and_then(|parent| skeleton.joint(parent)).map(|parent| parent.name.clone()),
                head: ends[index].head,
                tail: ends[index].tail,
                length: joint.length(),
                rotation: [rotation.x, rotation.y, rotation.z, rotation.w],
                translation: state.pose.translation(joint.id),
                world: matrix_columns(&world[index]),
            });
        }
    }
    let mut morphs = Vec::new();
    for definition in document.definitions() {
        for morph in &definition.morphs {
            let weight = state.morph_weights.get(&(definition.id, morph.name.clone())).copied().unwrap_or(morph.weight);
            morphs.push(EvaluatedMorph { definition: definition.id.0, morph: morph.name.clone(), weight });
        }
    }
    let mut objects = Vec::with_capacity(document.objects().len());
    for object in document.objects() {
        let mut evaluation = EvaluatedObject {
            id: object.id.0,
            name: object.name.clone(),
            source_definition: object.definition.0,
            visible: object.visible,
            definition: None,
            transform: None,
            offset: None,
            vertices: None,
        };
        if let Some(viewed) = view.object(object.id) {
            evaluation.definition = Some(viewed.definition.0);
            let offset = state.object_offsets.get(&object.id).copied().unwrap_or([0.0, 0.0, 0.0]);
            let placed = Affine3 { m: object.transform.m, t: [object.transform.t[0] + offset[0], object.transform.t[1] + offset[1], object.transform.t[2] + offset[2]] };
            evaluation.transform = Some(matrix_columns(&placed));
            evaluation.offset = Some(offset);
            if let Some(mesh) = view.definition_mesh(viewed.definition) {
                evaluation.vertices = Some(
                    mesh.vertices().map(|vertex| VertexRecord { id: vertex.id.0, position: vertex.position }).collect(),
                );
            }
        }
        objects.push(evaluation);
    }
    let materials = view
        .materials()
        .iter()
        .map(|slot| MaterialSummary {
            name: slot.name.clone(),
            color: slot.color.clone(),
            texture: slot.texture,
            normal_texture: slot.normal_texture,
            metallic_roughness_texture: slot.metallic_roughness_texture,
        })
        .collect();
    let time_seconds = frame.map(|frame| frame / fps);
    Ok(EvaluationResult { revision: document.revision, frame, fps, time_seconds, joints, morphs, materials, objects })
}

/// Evaluates document text at one instant; explicit file operations decode here.
pub fn evaluate_typed(document: &str, options: &EvaluateOptions) -> Result<EvaluationResult, Error> {
    let document = decode_document(document)?;
    evaluate_document(&document, options)
}
/// Builds the document the viewport actually draws: a posed or clipped view,
/// or the rest view with per-placement material overrides baked. Render and
/// pick share this so a hit always lands on the same surface as the picture.
pub fn subject_document(
    document: &MeshDocument,
    pose: Option<&RenderPose>,
    clip: Option<&RenderClip>,
) -> Result<MeshDocument, Error> {
    match (pose, clip) {
        (Some(_), Some(_)) => Err(Error::invalid_input("a render takes a pose or a clip, not both")),
        (Some(pose), None) => pose_document(document, pose),
        (None, Some(clip)) => clip_document(document, clip),
        (None, None) => {
            if document.objects().iter().any(|object| !object.material_overrides.is_empty()) {
                let skeleton = document.skeleton().cloned();
                let pose = skeleton.as_ref().map_or_else(media_skeletal_animation::Pose::default, media_skeletal_animation::Pose::rest);
                let state = media_mesh::EvaluatedState {
                    material_poses: Vec::new(), affine_world: None,
                    skeleton,
                    pose,
                    object_offsets: BTreeMap::new(),
                    morph_weights: BTreeMap::new(),
                };
                document.evaluated_view(&state)
            }
            else {
                Ok(document.clone())
            }
        }
    }
}
/// A 4×4 column-major matrix for a JSON answer, matching glTF's layout.
fn matrix_columns(transform: &Affine3) -> Vec<f32> {
    let mut out = Vec::with_capacity(16);
    for column in transform.basis() {
        out.extend_from_slice(&[column[0], column[1], column[2], 0.0]);
    }
    out.extend_from_slice(&[transform.t[0], transform.t[1], transform.t[2], 1.0]);
    out
}
/// What to check: a declared pose or stored clip, tracked anchors and tolerance.
#[derive(Debug, Clone, Default)]
pub struct CheckOptions {
    /// Optional pose applied for this check.
    pub pose: Option<RenderPose>,
    /// Optional stored clip sampled through its window.
    pub clip: Option<RenderClip>,
    /// Landmark vertices tracked by placement name and vertex id.
    pub anchors: Vec<media_mesh::AnchorSpec>,
    /// Allowed rest-pose binding drift in millimetres; defaults to 0.01.
    pub rest_tolerance_mm: Option<f32>,
}

/// Checks a resident document at rest and at one evaluated instant, answering a report.
pub fn check_document(document: &MeshDocument, options: &CheckOptions) -> Result<media_mesh::CheckReport, Error> {
    let resolved = open3d_modeling::model::resolve_models(document)?;
    let document = &resolved;
    let state = match (&options.pose, &options.clip) {
        (Some(_), Some(_)) => return Err(Error::invalid_input("check takes a pose or a clip, not both")),
        (Some(pose), None) => {
            let (skeleton, solved) = crate::skeletal::posed(&pose.skeleton, pose.clamp)?;
            media_mesh::EvaluatedState {
                material_poses: Vec::new(), affine_world: None,
                skeleton: Some(skeleton),
                pose: solved,
                object_offsets: BTreeMap::new(),
                morph_weights: BTreeMap::new(),
            }
        }
        (None, Some(clip)) => document.evaluate_clip_at_rate(&clip.name, clip.frame, clip.fps)?,
        (None, None) => {
            let skeleton = document.skeleton().cloned();
            let pose = skeleton.as_ref().map_or_else(media_skeletal_animation::Pose::default, media_skeletal_animation::Pose::rest);
            media_mesh::EvaluatedState { material_poses: Vec::new(), affine_world: None, skeleton, pose, object_offsets: BTreeMap::new(), morph_weights: BTreeMap::new() }
        }
    };
    let tolerance = options.rest_tolerance_mm.unwrap_or(0.01);
    media_mesh::check_document(document, &state, &options.anchors, tolerance)
}

/// Checks document text at rest and at one instant; explicit file operations decode here.
pub fn check_typed(document: &str, options: &CheckOptions) -> Result<media_mesh::CheckReport, Error> {
    let document = decode_document(document)?;
    check_document(&document, options)
}
fn default_fps() -> f32 {
    24.0
}
/// One typed animation command of a batch, executed against a private document copy.
///
/// # Errors
/// Domain refusals pass through with the command's own code and context.
pub fn run_animation(document: &mut MeshDocument, command: &AnimationCommand) -> Result<AnimationResult, Error> {
    match command {
        AnimationCommand::SkeletonSet { joints } => {
            document.set_skeleton(joints)?;
            let joints = document.skeleton().map_or(0, media_skeletal_animation::Skeleton::len);
            Ok(AnimationResult::SkeletonSet(SkeletonSetResult { joints, records: document.skeleton_records() }))
        }
        AnimationCommand::SkeletonClear => {
            document.clear_skeleton()?;
            Ok(AnimationResult::SkeletonClear(SkeletonClearResult { joints: 0 }))
        }
        AnimationCommand::ClipAdd { clip } => {
            let name = clip.name.clone();
            document.add_clip(clip.clone())?;
            Ok(AnimationResult::ClipAdd(ClipAddResult { name, clips: document.clips().len() }))
        }
        AnimationCommand::ClipRemove { name } => {
            document.remove_clip(name)?;
            Ok(AnimationResult::ClipRemove(ClipRemoveResult { removed: name.clone(), clips: document.clips().len() }))
        }
    }
}
