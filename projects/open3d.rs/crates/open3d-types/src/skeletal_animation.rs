//! Skeleton, pose and skinning protocol over the neutral rig core.
//!
//! A host declares joints by name, rotates them by axis and angle, and reads
//! posed endpoints back. Nothing here edits a document: the mesh stays a mesh
//! and a rig stays an evaluation over it, so a pose can never rewrite rest.
//!
//! Wire values: millimetres, degrees, and a rotation in the joint's own rest
//! space, whose `+Y` runs head to tail.

use std::collections::BTreeMap;

use geometry::{Quat, Vec3};
use media_skeletal_animation::{Clip, Influence, JointId, Key, Pose, Skeleton, Skin, solve_two_bone};
use media_types::Error;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::doc::Trs;

/// One joint as a host declares it; parents are named, not numbered.
#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JointDeclaration {
    /// Joint name, unique inside the declaration.
    pub name: String,
    /// Parent joint name; absent for a root joint.
    #[serde(default)]
    pub parent: Option<String>,
    /// Joint head in rest world millimetres.
    pub head: Vec3,
    /// Joint tail in rest world millimetres.
    pub tail: Vec3,
    /// Up hint for the joint's rest frame.
    pub up: Vec3,
    /// Optional hinge; the range is in degrees about an axis in the joint's
    /// own rest space.
    #[serde(default)]
    pub hinge: Option<HingeDeclaration>,
}

/// The turn one joint is allowed about one axis.
#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HingeDeclaration {
    /// Hinge axis in the joint's own rest space.
    pub axis: Vec3,
    /// Lower bound in degrees.
    pub low: f32,
    /// Upper bound in degrees.
    pub high: f32,
}

/// One turn about an axis in the joint's own rest space.
#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RotationDeclaration {
    /// Joint the turn applies to.
    pub joint: String,
    /// Axis in the joint's own rest space.
    pub axis: Vec3,
    /// Turn in degrees, right-handed about the axis.
    pub degrees: f32,
}

/// One joint translation in its parent's local frame, in millimetres.
#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TranslationDeclaration {
    /// Joint the offset applies to.
    pub joint: String,
    /// Offset in millimetres.
    pub offset: Vec3,
}

/// Joints plus the pose to solve.
#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkeletonDeclaration {
    /// Declared joints; parents are named rather than numbered.
    pub joints: Vec<JointDeclaration>,
    /// Turns applied after binding the rest pose.
    #[serde(default)]
    pub rotations: Vec<RotationDeclaration>,
    /// Joint translations applied after binding the rest pose.
    #[serde(default)]
    pub translations: Vec<TranslationDeclaration>,
}

/// One vertex's link to a joint, named.
#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InfluenceDeclaration {
    /// Joint name.
    pub joint: String,
    /// Blend weight of the joint for this vertex.
    pub weight: f32,
}

/// A pose request.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PoseRequest {
    #[serde(flatten)]
    skeleton: SkeletonDeclaration,
    /// Clamp hinged joints to their range; defaults to true.
    #[serde(default = "clamping")]
    clamp: bool,
}

/// A skinning request; positions are in the node's local space.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeformRequest {
    #[serde(flatten)]
    skeleton: SkeletonDeclaration,
    /// Clamp hinged joints to their range; defaults to true.
    #[serde(default = "clamping")]
    clamp: bool,
    #[serde(default)]
    node: Trs,
    positions: Vec<Vec3>,
    influences: Vec<Vec<InfluenceDeclaration>>,
}

fn clamping() -> bool {
    true
}

/// A two-bone request; the three points define the bones, the pole the plane.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct IkRequest {
    head: Vec3,
    /// Middle joint of the chain.
    joint: Vec3,
    /// Far end of the second bone.
    end: Vec3,
    target: Vec3,
    pole: Vec3,
}

/// One key of a joint track: a turn on a frame, with the ease that leads into it.
///
/// Clips are stored exactly as the document writes them, so the wire shape has a
/// single owner: `media_mesh::ClipRecord`. Its rotation tracks use axis and angle
/// in the joint's own rest space, the same convention a pose request takes.
use crate::clip::ClipDeclaration;

/// A sampling request: the skeleton, the clip and the frame to evaluate.
///
/// Static rotations are refused rather than ignored: a caller that wants a base
/// pose plus a clip has to say so, and this call answers rotations only.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SampleRequest {
    joints: Vec<JointDeclaration>,
    clip: ClipDeclaration,
    frame: f32,
    /// Clamp hinged joints to their range; defaults to true.
    #[serde(default = "clamping")]
    clamp: bool,
}

/// Builds the skeleton a declaration describes.
fn build(joints: &[JointDeclaration]) -> Result<(Skeleton, BTreeMap<String, JointId>), Error> {
    let mut skeleton = Skeleton::new();
    let mut ids = BTreeMap::new();
    for joint in joints {
        let parent = match &joint.parent {
            None => None,
            Some(name) => Some(
                *ids.get(name)
                    .ok_or_else(|| Error::invalid_input(format!("joint `{}` names the unknown parent `{name}`", joint.name)))?,
            ),
        };
        let id = skeleton.add_joint(&joint.name, parent, joint.head, joint.tail, joint.up)?;
        if let Some(hinge) = &joint.hinge {
            skeleton.set_hinge(id, hinge.axis, hinge.low, hinge.high)?;
        }
        ids.insert(joint.name.clone(), id);
    }
    Ok((skeleton, ids))
}

/// Builds the skeleton and the pose a request declares.
fn evaluate(declaration: &SkeletonDeclaration) -> Result<(Skeleton, Pose, BTreeMap<String, JointId>), Error> {
    let (skeleton, ids) = build(&declaration.joints)?;
    let mut pose = Pose::rest(&skeleton);
    for rotation in &declaration.rotations {
        let id = *ids
            .get(&rotation.joint)
            .ok_or_else(|| Error::invalid_input(format!("rotation names the unknown joint `{}`", rotation.joint)))?;
        let turn = Quat::from_axis_angle(rotation.axis, rotation.degrees)
            .ok_or_else(|| Error::invalid_input(format!("rotation of `{}` has no axis", rotation.joint)))?;
        pose.rotate(id, turn)?;
    }
    for translation in &declaration.translations {
        let id = *ids
            .get(&translation.joint)
            .ok_or_else(|| Error::invalid_input(format!("translation names the unknown joint `{}`", translation.joint)))?;
        pose.translate(id, translation.offset)?;
    }
    Ok((skeleton, pose, ids))
}

/// A quaternion as an axis and a turn in degrees, or `None` for the identity.
///
/// The wire speaks axis and angle everywhere else, so a sampled pose is reported
/// the same way and feeds straight back into a pose or a render. A turn past half
/// a circle is reported as the negative turn about the same axis, and `q` and
/// `-q` are the same rotation, so the sign of `w` is fixed first.
fn axis_degrees(rotation: Quat) -> Option<(Vec3, f32)> {
    let rotation = if rotation.w < 0.0 {
        Quat { w: -rotation.w, x: -rotation.x, y: -rotation.y, z: -rotation.z }
    }
    else {
        rotation
    };
    let sin = (rotation.x * rotation.x + rotation.y * rotation.y + rotation.z * rotation.z).sqrt();
    let degrees = 2.0 * sin.atan2(rotation.w).to_degrees();
    if degrees.abs() < 1e-4 || sin <= 1e-9 {
        return None;
    }
    let degrees = if degrees > 180.0 { degrees - 360.0 } else { degrees };
    Some(([rotation.x / sin, rotation.y / sin, rotation.z / sin], degrees))
}

/// Builds a skeleton and its pose, clamping hinged joints when asked.
///
/// A review picture uses this to deform skinned definitions without touching the
/// document, so a pose can never rewrite the rest pose it was read from.
pub(crate) fn posed(declaration: &SkeletonDeclaration, clamp: bool) -> Result<(Skeleton, Pose), Error> {
    let (skeleton, mut pose, _) = evaluate(declaration)?;
    if clamp {
        pose.clamp(&skeleton);
    }
    Ok((skeleton, pose))
}

/// One joint after a pose, in skeleton space.
#[derive(Debug, Clone, PartialEq)]
pub struct PosedJoint {
    /// Joint name.
    pub name: String,
    /// Posed head in rest space millimetres.
    pub head: Vec3,
    /// Posed tail in rest space millimetres.
    pub tail: Vec3,
    /// Bone length in millimetres.
    pub length: f32,
}

/// Result of posing a declared skeleton.
#[derive(Debug, Clone, PartialEq)]
pub struct PoseResult {
    /// Posed joints in declaration order.
    pub joints: Vec<PosedJoint>,
    /// Names of joints a hinge limited.
    pub clamped: Vec<String>,
}

/// Result of deforming positions under a declared pose.
#[derive(Debug, Clone, PartialEq)]
pub struct DeformResult {
    /// Deformed positions in the same space, in input order.
    pub positions: Vec<Vec3>,
}

/// One two-bone solve request.
#[derive(Debug, Clone, Copy)]
pub struct InverseKinematicsRequest {
    /// Start of the first bone.
    pub head: Vec3,
    /// Middle joint of the chain.
    pub joint: Vec3,
    /// Far end of the second bone.
    pub end: Vec3,
    /// Point the far end should reach.
    pub target: Vec3,
    /// Side the middle joint bends towards.
    pub pole: Vec3,
}

/// Result of a two-bone solve.
#[derive(Debug, Clone, PartialEq)]
pub struct InverseKinematicsSolution {
    /// Solved middle joint.
    pub elbow: Vec3,
    /// Reached end of the second bone.
    pub effector: Vec3,
    /// Whether the target was reached.
    pub reached: bool,
    /// Shortfall in millimetres, zero when reached.
    pub residual: f32,
}

/// Poses a declared skeleton and answers every joint's head and tail.
pub fn pose_typed(declaration: &SkeletonDeclaration, clamp: bool) -> Result<PoseResult, Error> {
    let (skeleton, mut pose, _) = evaluate(declaration)?;
    let limited = if clamp { pose.clamp(&skeleton) } else { Vec::new() };
    let world = skeleton.world(&pose)?;
    let ends = skeleton.endpoints(&world);
    let joints = skeleton
        .joints()
        .iter()
        .zip(&ends)
        .map(|(joint, end)| PosedJoint {
            name: joint.name.clone(),
            head: end.head,
            tail: end.tail,
            length: joint.length(),
        })
        .collect();
    let clamped = limited.iter().filter_map(|id| skeleton.joint(*id).map(|joint| joint.name.clone())).collect();
    Ok(PoseResult { joints, clamped })
}

/// Poses a declared skeleton and answers its joints' heads and tails.
pub fn pose(request: &str) -> Result<String, Error> {
    let request: PoseRequest = serde_json::from_str(request).map_err(|error| Error::invalid_input(format!("request: {error}")))?;
    let result = pose_typed(&request.skeleton, request.clamp)?;
    let joints: Vec<Value> = result
        .joints
        .iter()
        .map(|joint| json!({ "name": joint.name, "head": joint.head, "tail": joint.tail, "length": joint.length }))
        .collect();
    Ok(json!({ "joints": joints, "clamped": result.clamped }).to_string())
}

/// Deforms positions with linear blend skinning under one declared pose.
pub fn deform_typed(
    declaration: &SkeletonDeclaration,
    clamp: bool,
    node: crate::doc::Trs,
    positions: &[Vec3],
    influences: &[Vec<InfluenceDeclaration>],
) -> Result<DeformResult, Error> {
    let (skeleton, mut pose, ids) = evaluate(declaration)?;
    if clamp {
        pose.clamp(&skeleton);
    }
    let node = node.affine()?;
    let skin = Skin::bind(&skeleton, node)?;
    let mut resolved_input = Vec::with_capacity(influences.len());
    for (index, links) in influences.iter().enumerate() {
        let mut resolved = Vec::with_capacity(links.len());
        for link in links {
            let joint = *ids
                .get(&link.joint)
                .ok_or_else(|| Error::invalid_input(format!("vertex {index} names the unknown joint `{}`", link.joint)))?;
            resolved.push(Influence { joint, weight: link.weight });
        }
        resolved_input.push(resolved);
    }
    let world = skeleton.world(&pose)?;
    let moved = skin.deform(positions, &resolved_input, &world, &node)?;
    Ok(DeformResult { positions: moved })
}

/// Deforms positions with linear blend skinning under one declared pose.
pub fn deform(request: &str) -> Result<String, Error> {
    let request: DeformRequest =
        serde_json::from_str(request).map_err(|error| Error::invalid_input(format!("request: {error}")))?;
    let result = deform_typed(&request.skeleton, request.clamp, request.node, &request.positions, &request.influences)?;
    Ok(json!({ "positions": result.positions }).to_string())
}

/// Solves a two-bone chain and reports what it could not reach.
pub fn ik_typed(request: &InverseKinematicsRequest) -> Result<InverseKinematicsSolution, Error> {
    let solution = solve_two_bone(request.head, request.joint, request.end, request.target, request.pole)?;
    Ok(InverseKinematicsSolution {
        elbow: solution.elbow,
        effector: solution.effector,
        reached: solution.reached,
        residual: solution.residual,
    })
}

/// Solves a two-bone chain and reports what it could not reach.
pub fn ik(request: &str) -> Result<String, Error> {
    let request: IkRequest = serde_json::from_str(request).map_err(|error| Error::invalid_input(format!("request: {error}")))?;
    let solution =
        ik_typed(&InverseKinematicsRequest { head: request.head, joint: request.joint, end: request.end, target: request.target, pole: request.pole })?;
    Ok(json!({
        "elbow": solution.elbow,
        "effector": solution.effector,
        "reached": solution.reached,
        "residual": solution.residual,
    })
    .to_string())
}

/// Turns a wire clip into the animation a GLB can carry.
///
/// Keys arrive as axis and angle in the joint's own rest space, which is the same
/// convention the pose protocol uses; the file wants local quaternions, so the
/// conversion happens here once and the evaluator stays untouched.
pub(crate) fn glb_animation(clip: &ClipDeclaration, skeleton: Option<&Skeleton>) -> Result<media_mesh::model_exchange::BinaryGltfAnimation, Error> {
    if skeleton.is_none() && !(clip.tracks.is_empty() && clip.translations.is_empty()) {
        return Err(Error::invalid_input("glb: animations need a document skeleton"));
    }
    let mut tracks = Vec::with_capacity(clip.tracks.len());
    for track in &clip.tracks {
        let mut keys = Vec::with_capacity(track.keys.len());
        for key in &track.keys {
            let rotation = Quat::from_axis_angle(key.axis, key.degrees)
                .ok_or_else(|| Error::invalid_input(format!("the key at frame {} of `{}` has no axis", key.at, track.joint)))?;
            keys.push(Key { at: key.at, value: rotation, ease: key.ease, curve: key.curve });
        }
        tracks.push(media_mesh::model_exchange::BinaryGltfJointRotation { joint: track.joint.clone(), keys });
    }
    let mut translations = Vec::with_capacity(clip.translations.len());
    for track in &clip.translations {
        let mut keys = Vec::with_capacity(track.keys.len());
        for key in &track.keys {
            keys.push(Key { at: key.at, value: key.offset, ease: key.ease, curve: key.curve });
        }
        translations.push(media_mesh::model_exchange::BinaryGltfJointTranslation { joint: track.joint.clone(), keys });
    }
    let mut objects = Vec::with_capacity(clip.objects.len());
    for track in &clip.objects {
        let mut keys = Vec::with_capacity(track.keys.len());
        for key in &track.keys {
            keys.push(Key { at: key.at, value: key.offset, ease: key.ease, curve: key.curve });
        }
        objects.push(media_mesh::model_exchange::BinaryGltfObjectTranslation { object: track.object.clone(), keys });
    }
    let mut morphs = Vec::with_capacity(clip.morphs.len());
    for track in &clip.morphs {
        let mut keys = Vec::with_capacity(track.keys.len());
        for key in &track.keys {
            keys.push(Key { at: key.at, value: key.weight, ease: key.ease, curve: key.curve });
        }
        morphs.push(media_mesh::model_exchange::BinaryGltfMorphWeightTrack { definition: track.definition, morph: track.morph.clone(), keys });
    }
    Ok(media_mesh::model_exchange::BinaryGltfAnimation {
        name: clip.name.clone(),
        length_in_frames: clip.length,
        loop_mode: clip.loop_mode,
        joint_rotations: tracks,
        joint_translations: translations,
        object_translations: objects,
        morph_weights: morphs,
    })
}

/// One sampled turn: a joint, the axis in its rest space and the angle in degrees.
#[derive(Debug, Clone, PartialEq)]
pub struct SampledRotation {
    /// Joint name.
    pub joint: String,
    /// Turn axis in the joint's own rest space.
    pub axis: Vec3,
    /// Turn angle in degrees.
    pub degrees: f32,
}

/// What one clip sample produced.
#[derive(Debug, Clone, PartialEq)]
pub struct SampleResult {
    /// Joints the clip actually keyed, at the sampled frame.
    pub rotations: Vec<SampledRotation>,
    /// Names of joints a hinge limited.
    pub clamped: Vec<String>,
    /// Project frame sampled.
    pub frame: f32,
    /// Clip length in frames.
    pub length: i32,
    /// What happens after one pass.
    pub loop_mode: crate::clip::LoopMode,
}

/// Samples a keyed clip at one frame and answers the turns it produced.
pub fn sample_typed(joints: &[JointDeclaration], clip: &ClipDeclaration, frame: f32, clamp: bool) -> Result<SampleResult, Error> {
    if !frame.is_finite() {
        return Err(Error::invalid_input("sample: frame must be a finite number"));
    }
    if !clip.translations.is_empty() || !clip.objects.is_empty() || !clip.morphs.is_empty() {
        // The answer is a pose, so a clip that also moves joints, placements or
        // shape keys would lose that part silently. It belongs in `exportGlb`.
        return Err(Error::invalid_input("sample answers rotations only, so a clip with translations, objects or morphs goes to the GLB export"));
    }
    let (skeleton, ids) = build(joints)?;
    let mut built = Clip::new(&clip.name, clip.length)?;
    built.set_loop_mode(clip.loop_mode);
    for track in &clip.tracks {
        let joint = *ids
            .get(&track.joint)
            .ok_or_else(|| Error::invalid_input(format!("clip names the unknown joint `{}`", track.joint)))?;
        for key in &track.keys {
            let rotation = Quat::from_axis_angle(key.axis, key.degrees)
                .ok_or_else(|| Error::invalid_input(format!("the key at frame {} of `{}` has no axis", key.at, track.joint)))?;
            built.insert_key(joint, Key { at: key.at, value: rotation, ease: key.ease, curve: key.curve })?;
        }
    }
    let mut pose = built.sample(frame)?.fitted(&skeleton);
    let limited = if clamp { pose.clamp(&skeleton) } else { Vec::new() };
    skeleton.world(&pose)?;
    let rotations = skeleton
        .joints()
        .iter()
        .filter_map(|joint| {
            axis_degrees(pose.rotation(joint.id))
                .map(|(axis, degrees)| SampledRotation { joint: joint.name.clone(), axis, degrees })
        })
        .collect();
    let clamped = limited.iter().filter_map(|id| skeleton.joint(*id).map(|joint| joint.name.clone())).collect();
    Ok(SampleResult { rotations, clamped, frame, length: built.length(), loop_mode: built.loop_mode() })
}

/// Samples a keyed clip at one frame and answers the turns it produced.
///
/// The answer is the same axis-and-angle shape a pose request takes, so a host
/// can hand it straight back as `rotations`; joints the clip does not key stay at
/// the identity and are left out rather than reported as zero-degree turns. The
/// skeleton is solved once here, so a rig that cannot be solved fails at the
/// sample instead of at the render.
pub fn sample(request: &str) -> Result<String, Error> {
    let request: SampleRequest =
        serde_json::from_str(request).map_err(|error| Error::invalid_input(format!("request: {error}")))?;
    let result = sample_typed(&request.joints, &request.clip, request.frame, request.clamp)?;
    let rotations: Vec<Value> =
        result.rotations.iter().map(|rotation| json!({ "joint": rotation.joint, "axis": rotation.axis, "degrees": rotation.degrees })).collect();
    Ok(json!({
        "rotations": rotations,
        "clamped": result.clamped,
        "frame": result.frame,
        "length": result.length,
        "loopMode": crate::clip::loop_mode_name(result.loop_mode),
    })
    .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HINGE: &str = r#"{"joints":[{"name":"lid","head":[0,0,0],"tail":[0,0,200],"up":[0,1,0]}],
        "rotations":[{"joint":"lid","axis":[1,0,0],"degrees":90}]}"#;

    #[test]
    fn a_hinge_swings_the_tail_up_through_the_protocol() {
        let answer: Value = serde_json::from_str(&pose(HINGE).expect("a pose")).expect("json");
        let tail = &answer["joints"][0]["tail"];
        assert!((tail[1].as_f64().expect("y") - 200.0).abs() < 1e-3, "{tail}");
        assert!(tail[2].as_f64().expect("z").abs() < 1e-3, "{tail}");
        let rest: Value = serde_json::from_str(
            &pose(r#"{"joints":[{"name":"lid","head":[0,0,0],"tail":[0,0,200],"up":[0,1,0]}]}"#).expect("a rest pose"),
        )
        .expect("json");
        assert!((rest["joints"][0]["tail"][2].as_f64().expect("z") - 200.0).abs() < 1e-3);
    }

    #[test]
    fn a_joint_translation_reaches_the_vertices_through_the_protocol() {
        // Two joints stacked along +Y: the lower one slides 40 mm along +X in
        // its parent frame. With a quarter weight it must move a vertex 10 mm.
        let request = r#"{
            "joints": [
                {"name":"upper","head":[0,0,0],"tail":[0,300,0],"up":[0,0,1]},
                {"name":"lower","parent":"upper","head":[0,300,0],"tail":[0,550,0],"up":[0,0,1]}
            ],
            "translations": [{"joint":"lower","offset":[40,0,0]}],
            "positions": [[0,300,0]],
            "influences": [[{"joint":"upper","weight":0.75},{"joint":"lower","weight":0.25}]]
        }"#;
        let answer: Value = serde_json::from_str(&deform(request).expect("a deform")).expect("json");
        let moved = &answer["positions"][0];
        assert!((moved[0].as_f64().expect("x") - 10.0).abs() < 1e-3, "a quarter of 40 mm: {moved}");
        assert!((moved[1].as_f64().expect("y") - 300.0).abs() < 1e-3, "{moved}");
        let posed: Value = serde_json::from_str(
            &pose(r#"{"joints":[{"name":"upper","head":[0,0,0],"tail":[0,300,0],"up":[0,0,1]},{"name":"lower","parent":"upper","head":[0,300,0],"tail":[0,550,0],"up":[0,0,1]}],"translations":[{"joint":"lower","offset":[40,0,0]}]}"#)
                .expect("a pose"),
        )
        .expect("json");
        assert!((posed["joints"][1]["head"][0].as_f64().expect("x") - 40.0).abs() < 1e-3, "{posed}");
        let error = pose(r#"{"joints":[{"name":"upper","head":[0,0,0],"tail":[0,300,0],"up":[0,0,1]}],"translations":[{"joint":"ghost","offset":[1,0,0]}]}"#)
            .expect_err("no such joint");
        assert!(error.message.contains("unknown joint"), "{}", error.message);
    }

    #[test]
    fn a_posed_bone_carries_its_vertices_with_it() {
        // The root bone turns 90 degrees about +Z, so a vertex on the root lands
        // on -X and a vertex further down the child lands twice as far out.
        let request = r#"{
            "joints": [
                {"name":"root","head":[0,0,0],"tail":[0,40,0],"up":[0,0,1]},
                {"name":"child","parent":"root","head":[0,40,0],"tail":[0,140,0],"up":[0,0,1]}
            ],
            "rotations": [{"joint":"root","axis":[0,0,1],"degrees":90}],
            "positions": [[0,40,0],[0,120,0]],
            "influences": [[{"joint":"root","weight":1}],[{"joint":"child","weight":1}]]
        }"#;
        let answer: Value = serde_json::from_str(&deform(request).expect("a deform")).expect("json");
        let root_vertex = &answer["positions"][0];
        assert!((root_vertex[0].as_f64().expect("x") + 40.0).abs() < 1e-2, "{root_vertex}");
        assert!(root_vertex[1].as_f64().expect("y").abs() < 1e-2, "{root_vertex}");
        let child_vertex = &answer["positions"][1];
        assert!((child_vertex[0].as_f64().expect("x") + 120.0).abs() < 1e-2, "the child follows its parent: {child_vertex}");
        assert!(child_vertex[1].as_f64().expect("y").abs() < 1e-2, "{child_vertex}");
    }

    #[test]
    fn a_long_reach_reports_the_shortfall_through_the_protocol() {
        let answer: Value = serde_json::from_str(
            &ik(r#"{"head":[0,0,0],"joint":[300,0,0],"end":[300,250,0],"target":[650,0,0],"pole":[0,60,0]}"#).expect("a solve"),
        )
        .expect("json");
        assert_eq!(answer["reached"].as_bool(), Some(false));
        assert!((answer["residual"].as_f64().expect("residual") - 100.0).abs() < 1e-3, "{answer}");
    }

    #[test]
    fn a_hinge_limit_arrives_through_the_protocol() {
        let limited = r#"{"joints":[{"name":"lid","head":[0,0,0],"tail":[0,0,200],"up":[0,1,0],
            "hinge":{"axis":[1,0,0],"low":-30,"high":30}}],
            "rotations":[{"joint":"lid","axis":[1,0,0],"degrees":90}]}"#;
        let answer: Value = serde_json::from_str(&pose(limited).expect("a pose")).expect("json");
        assert_eq!(answer["clamped"], json!(["lid"]), "the hinge limited the lid");
        let tail = &answer["joints"][0]["tail"];
        assert!((tail[1].as_f64().expect("y") - 100.0).abs() < 1e-2, "thirty degrees up: {tail}");
        assert!((tail[2].as_f64().expect("z") - 173.205).abs() < 1e-2, "{tail}");
        // Switching the clamp off reports the raw turn instead.
        let raw = limited.replace("\"rotations\"", "\"clamp\":false,\"rotations\"");
        let answer: Value = serde_json::from_str(&pose(&raw).expect("a pose")).expect("json");
        assert_eq!(answer["clamped"], json!([]));
        assert!((answer["joints"][0]["tail"][1].as_f64().expect("y") - 200.0).abs() < 1e-2);
    }

    #[test]
    fn a_rotation_of_an_unknown_joint_is_refused() {
        let error = pose(r#"{"joints":[{"name":"lid","head":[0,0,0],"tail":[0,0,200],"up":[0,1,0]}],
            "rotations":[{"joint":"wing","axis":[1,0,0],"degrees":10}]}"#)
        .expect_err("no such joint");
        assert!(error.message.contains("unknown joint"), "{}", error.message);
    }

    fn waving(frame: f32) -> String {
        format!(
            r#"{{"joints":[{{"name":"lid","head":[0,0,0],"tail":[0,0,200],"up":[0,1,0]}}],
                "clip":{{"name":"wave","length":12,"tracks":[{{"joint":"lid","keys":[
                    {{"at":0,"axis":[1,0,0],"degrees":0}},{{"at":6,"axis":[1,0,0],"degrees":90}}]}}]}},
                "frame":{frame}}}"#
        )
    }

    #[test]
    fn a_sampled_clip_answers_turns_a_pose_can_take() {
        let answer: Value = serde_json::from_str(&sample(&waving(3.0)).expect("a sample")).expect("json");
        assert_eq!(answer["frame"].as_f64(), Some(3.0));
        assert_eq!(answer["length"].as_i64(), Some(12));
        let rotations = answer["rotations"].as_array().expect("rotations");
        assert_eq!(rotations.len(), 1, "only the keyed joint turns");
        assert_eq!(rotations[0]["joint"].as_str(), Some("lid"));
        assert!((rotations[0]["degrees"].as_f64().expect("degrees") - 45.0).abs() < 1e-3, "{answer}");
        assert_eq!(rotations[0]["axis"], json!([1.0, 0.0, 0.0]));
        // 采样结果原样喂回姿势协议：尾端确实抬到半程。
        let posed = format!(
            r#"{{"joints":[{{"name":"lid","head":[0,0,0],"tail":[0,0,200],"up":[0,1,0]}}],"rotations":{}}}"#,
            serde_json::to_string(rotations).expect("json")
        );
        let posed: Value = serde_json::from_str(&pose(&posed).expect("a pose")).expect("json");
        let tail = &posed["joints"][0]["tail"];
        assert!((tail[1].as_f64().expect("y") - 141.42).abs() < 1e-2, "半程四十五度抬起尾端：{tail}");
        assert!((tail[2].as_f64().expect("z") - 141.42).abs() < 1e-2, "{tail}");
    }

    #[test]
    fn a_loop_mode_arrives_through_the_protocol() {
        let repeating = waving(9.0).replace("\"length\":12", "\"length\":12,\"loopMode\":\"repeat\"");
        let answer: Value = serde_json::from_str(&sample(&repeating).expect("a sample")).expect("json");
        assert_eq!(answer["loopMode"].as_str(), Some("repeat"));
        let degrees = answer["rotations"][0]["degrees"].as_f64().expect("degrees");
        assert!((degrees - 45.0).abs() < 1e-3, "末键到片段结尾收回首姿势：{answer}");
        let seam: Value =
            serde_json::from_str(&sample(&waving(12.0).replace("\"length\":12", "\"length\":12,\"loopMode\":\"repeat\""))
                .expect("a sample"))
            .expect("json");
        assert_eq!(seam["rotations"], json!([]), "末帧与首帧同为静止，没有非恒等旋转");
        // 往复：第 15 帧折回第 9 帧，仍在末键上，不是跳回首姿势。
        let mirrored: Value =
            serde_json::from_str(&sample(&waving(15.0).replace("\"length\":12", "\"length\":12,\"loopMode\":\"ping-pong\""))
                .expect("a sample"))
            .expect("json");
        assert_eq!(mirrored["loopMode"].as_str(), Some("ping-pong"));
        let degrees = mirrored["rotations"][0]["degrees"].as_f64().expect("degrees");
        assert!((degrees - 90.0).abs() < 1e-3, "往复原路退回：{mirrored}");
        // 默认是停住。
        let standing: Value = serde_json::from_str(&sample(&waving(9.0)).expect("a sample")).expect("json");
        assert_eq!(standing["loopMode"].as_str(), Some("once"));
    }

    #[test]
    fn a_key_ease_arrives_through_the_protocol() {
        // 同一段 0°→90° 的关键帧，换成 out-cubic 后第三帧已经走过 78.75°。
        let eased = waving(3.0).replace("{\"at\":6,\"axis\":[1,0,0],\"degrees\":90}", "{\"at\":6,\"axis\":[1,0,0],\"degrees\":90,\"ease\":\"out-cubic\"}");
        let answer: Value = serde_json::from_str(&sample(&eased).expect("a sample")).expect("json");
        let degrees = answer["rotations"][0]["degrees"].as_f64().expect("degrees");
        assert!((degrees - 78.75).abs() < 1e-2, "缓动改变了半帧的进度：{answer}");
        // A curve with an out-of-range control point refuses the key instead of
        // sampling a progress nobody authored.
        let broken = waving(3.0).replace(
            "{\"at\":6,\"axis\":[1,0,0],\"degrees\":90}",
            "{\"at\":6,\"axis\":[1,0,0],\"degrees\":90,\"curve\":{\"x1\":1.2,\"y1\":0,\"x2\":0.5,\"y2\":1}}",
        );
        let error = sample(&broken).expect_err("x must stay within 0..=1");
        assert!(error.message.contains("curve"), "{}", error.message);
    }

    #[test]
    fn a_clip_naming_an_unknown_joint_is_refused() {
        let error = sample(&waving(3.0).replace("\"joint\":\"lid\"", "\"joint\":\"wing\""))
            .expect_err("no such joint");
        assert!(error.message.contains("unknown joint"), "{}", error.message);
        let outside = sample(&waving(3.0).replace("\"at\":6", "\"at\":13")).expect_err("frame 13 is past the end");
        assert!(outside.message.contains("outside"), "{}", outside.message);
    }
}
