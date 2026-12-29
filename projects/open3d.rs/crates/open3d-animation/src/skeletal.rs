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

/// One joint as a host declares it; parents are named, not numbered.
#[derive(Debug, Clone, PartialEq)]
pub struct JointDeclaration {
    /// Joint name, unique inside the declaration.
    pub name: String,
    /// Parent joint name; absent for a root joint.
    pub parent: Option<String>,
    /// Joint head in rest world millimetres.
    pub head: Vec3,
    /// Joint tail in rest world millimetres.
    pub tail: Vec3,
    /// Up hint for the joint's rest frame.
    pub up: Vec3,
    /// Optional hinge; the range is in degrees about an axis in the joint's
    /// own rest space.
    pub hinge: Option<HingeDeclaration>,
}

/// The turn one joint is allowed about one axis.
#[derive(Debug, Clone, PartialEq)]
pub struct HingeDeclaration {
    /// Hinge axis in the joint's own rest space.
    pub axis: Vec3,
    /// Lower bound in degrees.
    pub low: f32,
    /// Upper bound in degrees.
    pub high: f32,
}

/// One turn about an axis in the joint's own rest space.
#[derive(Debug, Clone, PartialEq)]
pub struct RotationDeclaration {
    /// Joint the turn applies to.
    pub joint: String,
    /// Axis in the joint's own rest space.
    pub axis: Vec3,
    /// Turn in degrees, right-handed about the axis.
    pub degrees: f32,
}

/// One joint translation in its parent's local frame, in millimetres.
#[derive(Debug, Clone, PartialEq)]
pub struct TranslationDeclaration {
    /// Joint the offset applies to.
    pub joint: String,
    /// Offset in millimetres.
    pub offset: Vec3,
}

/// Joints plus the pose to solve.
#[derive(Debug, Clone, PartialEq)]
pub struct SkeletonDeclaration {
    /// Declared joints; parents are named rather than numbered.
    pub joints: Vec<JointDeclaration>,
    /// Turns applied after binding the rest pose.
    pub rotations: Vec<RotationDeclaration>,
    /// Joint translations applied after binding the rest pose.
    pub translations: Vec<TranslationDeclaration>,
}

/// One vertex's link to a joint, named.
#[derive(Debug, Clone, PartialEq)]
pub struct InfluenceDeclaration {
    /// Joint name.
    pub joint: String,
    /// Blend weight of the joint for this vertex.
    pub weight: f32,
}

/// One key of a joint track: a turn on a frame, with the ease that leads into it.
///
/// Clips are stored exactly as the document writes them, so the wire shape has a
/// single owner: `media_mesh::ClipRecord`. Its rotation tracks use axis and angle
/// in the joint's own rest space, the same convention a pose request takes.
use crate::clip::ClipDeclaration;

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
pub fn posed(declaration: &SkeletonDeclaration, clamp: bool) -> Result<(Skeleton, Pose), Error> {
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

/// Deforms positions with linear blend skinning under one declared pose.
pub fn deform_typed(
    declaration: &SkeletonDeclaration,
    clamp: bool,
    node: open3d_types::Trs,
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

/// The space a pose corrective's offsets are authored in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoseCorrectiveSpace {
    /// Offsets are added to the bind positions before the single skin pass.
    Bind,
    /// Offsets are added after the single skin pass, in skeleton space.
    Pose,
}

/// One angle-to-weight key of a pose corrective curve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PoseCorrectiveKey {
    /// Driver joint turn in degrees.
    pub degrees: f32,
    /// Corrective weight at this turn, in `0..=1`.
    pub weight: f32,
}

/// One joint-angle driven corrective shape.
#[derive(Debug, Clone, PartialEq)]
pub struct PoseCorrectiveDeclaration {
    /// Unique corrective name; repeating it is refused so it cannot be applied twice.
    pub name: String,
    /// Joint whose local turn drives the curve.
    pub joint: String,
    /// Driver axis in the joint's own rest space.
    pub axis: Vec3,
    /// Space in which `deltas` are authored and applied exactly once.
    pub space: PoseCorrectiveSpace,
    /// Piecewise-linear curve keys, sorted by strictly increasing degrees.
    pub curve: Vec<PoseCorrectiveKey>,
    /// Per-vertex offsets in millimetres, in the same order as the skin positions.
    pub deltas: Vec<Vec3>,
}

/// One evaluated corrective weight in declaration order.
#[derive(Debug, Clone, PartialEq)]
pub struct PoseCorrectiveWeight {
    /// Corrective name.
    pub name: String,
    /// Weight sampled from the driver's turn.
    pub weight: f32,
}

/// Deformed positions plus the corrective weights the pose actually applied.
#[derive(Debug, Clone, PartialEq)]
pub struct CorrectedDeformResult {
    /// Deformed positions in the same space, in input order.
    pub positions: Vec<Vec3>,
    /// Evaluated weights in declaration order.
    pub correctives: Vec<PoseCorrectiveWeight>,
}

fn signed_twist_degrees(rotation: Quat, axis: Vec3) -> Result<f32, Error> {
    let length = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
    if !length.is_finite() || length <= 1e-9 {
        return Err(Error::invalid_input("pose corrective axis has no direction"));
    }
    let axis = [axis[0] / length, axis[1] / length, axis[2] / length];
    let twist = 2.0 * (rotation.x * axis[0] + rotation.y * axis[1] + rotation.z * axis[2]).atan2(rotation.w);
    let mut degrees = twist.to_degrees();
    while degrees > 180.0 {
        degrees -= 360.0;
    }
    while degrees <= -180.0 {
        degrees += 360.0;
    }
    Ok(degrees)
}

fn sample_corrective_curve(curve: &[PoseCorrectiveKey], degrees: f32) -> Result<f32, Error> {
    if curve.is_empty() {
        return Err(Error::invalid_input("pose corrective curve has no keys"));
    }
    for (index, key) in curve.iter().enumerate() {
        if !key.degrees.is_finite() || !key.weight.is_finite() {
            return Err(Error::invalid_input("pose corrective key is not finite"));
        }
        if !(0.0..=1.0).contains(&key.weight) {
            return Err(Error::invalid_input("pose corrective weight is outside 0..=1"));
        }
        if index > 0 && key.degrees <= curve[index - 1].degrees {
            return Err(Error::invalid_input("pose corrective curve degrees must strictly increase"));
        }
    }
    if degrees <= curve[0].degrees {
        return Ok(curve[0].weight);
    }
    let last = curve[curve.len() - 1];
    if degrees >= last.degrees {
        return Ok(last.weight);
    }
    for pair in curve.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if degrees >= a.degrees && degrees <= b.degrees {
            let t = (degrees - a.degrees) / (b.degrees - a.degrees);
            return Ok(a.weight + (b.weight - a.weight) * t);
        }
    }
    Ok(last.weight)
}

/// Deforms positions with skinning and applies joint-angle driven pose correctives once.
///
/// Bind-space offsets join the bind positions before the single skin pass; pose-space
/// offsets join the skinned positions after it. A corrective name may appear only once
/// in a request so one layer is never applied in both spaces.
pub fn deform_with_correctives_typed(
    declaration: &SkeletonDeclaration,
    clamp: bool,
    node: open3d_types::Trs,
    positions: &[Vec3],
    influences: &[Vec<InfluenceDeclaration>],
    correctives: &[PoseCorrectiveDeclaration],
) -> Result<CorrectedDeformResult, Error> {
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

    let mut evaluated = Vec::with_capacity(correctives.len());
    let mut seen = BTreeMap::new();
    for corrective in correctives {
        if corrective.name.is_empty() {
            return Err(Error::invalid_input("pose corrective name is empty"));
        }
        if seen.insert(corrective.name.clone(), ()).is_some() {
            return Err(Error::invalid_input(format!(
                "pose corrective `{}` is declared more than once; apply it once in one space",
                corrective.name
            )));
        }
        let joint = *ids
            .get(&corrective.joint)
            .ok_or_else(|| Error::invalid_input(format!("pose corrective `{}` names the unknown joint `{}`", corrective.name, corrective.joint)))?;
        if corrective.deltas.len() != positions.len() {
            return Err(Error::invalid_input(format!(
                "pose corrective `{}` has {} deltas for {} positions",
                corrective.name,
                corrective.deltas.len(),
                positions.len()
            )));
        }
        if corrective.deltas.iter().any(|delta| delta.iter().any(|value| !value.is_finite())) {
            return Err(Error::invalid_input(format!("pose corrective `{}` has a non-finite delta", corrective.name)));
        }
        let degrees = signed_twist_degrees(pose.rotation(joint), corrective.axis)?;
        let weight = sample_corrective_curve(&corrective.curve, degrees)?;
        evaluated.push((corrective, weight));
    }

    let mut bind_positions = positions.to_vec();
    for (corrective, weight) in &evaluated {
        if corrective.space == PoseCorrectiveSpace::Bind && *weight != 0.0 {
            for (target, delta) in bind_positions.iter_mut().zip(&corrective.deltas) {
                for axis in 0..3 {
                    target[axis] += delta[axis] * *weight;
                }
            }
        }
    }
    let world = skeleton.world(&pose)?;
    let mut moved = skin.deform(&bind_positions, &resolved_input, &world, &node)?;
    for (corrective, weight) in &evaluated {
        if corrective.space == PoseCorrectiveSpace::Pose && *weight != 0.0 {
            for (target, delta) in moved.iter_mut().zip(&corrective.deltas) {
                for axis in 0..3 {
                    target[axis] += delta[axis] * *weight;
                }
            }
        }
    }
    let correctives = evaluated
        .into_iter()
        .map(|(corrective, weight)| PoseCorrectiveWeight { name: corrective.name.clone(), weight })
        .collect();
    Ok(CorrectedDeformResult { positions: moved, correctives })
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

/// Turns a wire clip into the animation a GLB can carry.
///
/// Keys arrive as axis and angle in the joint's own rest space, which is the same
/// convention the pose protocol uses; the file wants local quaternions, so the
/// conversion happens here once and the evaluator stays untouched.
pub fn glb_animation(clip: &ClipDeclaration, skeleton: Option<&Skeleton>) -> Result<media_mesh::model_exchange::BinaryGltfAnimation, Error> {
    if clip.timed_motion.is_some() { return Err(Error::unsupported("glb: bound timed motion requires an explicit bake")); }
    if !clip.material_poses.is_empty() {
        return Err(Error::unsupported("glb: material pose clips cannot be exported as core glTF animation"));
    }
    if clip.fbx_motion.is_some() {
        return Err(Error::unsupported("glb: native FBX affine motion cannot be exported as TRS tracks"));
    }
    if clip.vmd_motion.is_some() {
        return Err(Error::unsupported("glb: VMD independent channel curves require an explicit bake"));
    }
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
    if clip.timed_motion.is_some() { return Err(Error::unsupported("sample: use project evaluation for timed motion")); }
    if clip.fbx_motion.is_some() {
        return Err(Error::unsupported("sample: use project evaluation for native FBX affine motion"));
    }
    if clip.vmd_motion.is_some() {
        return Err(Error::unsupported("sample: use project evaluation for native VMD motion"));
    }
    if !frame.is_finite() {
        return Err(Error::invalid_input("sample: frame must be a finite number"));
    }
    if !clip.material_poses.is_empty() {
        return Err(Error::unsupported("sample: use project evaluation for material pose clips"));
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

#[cfg(test)]
mod tests {
    use super::*;
    use open3d_types::Trs;
    use crate::clip::{ClipDeclaration, Ease, LoopMode, RotationKey, RotationTrack};

    fn joint(name: &str, parent: Option<&str>, head: Vec3, tail: Vec3, up: Vec3) -> JointDeclaration {
        JointDeclaration { name: name.to_owned(), parent: parent.map(str::to_owned), head, tail, up, hinge: None }
    }

    fn declaration(joints: Vec<JointDeclaration>) -> SkeletonDeclaration {
        SkeletonDeclaration { joints, rotations: Vec::new(), translations: Vec::new() }
    }

    fn rotation(joint: &str, axis: Vec3, degrees: f32) -> RotationDeclaration {
        RotationDeclaration { joint: joint.to_owned(), axis, degrees }
    }

    fn translation(joint: &str, offset: Vec3) -> TranslationDeclaration {
        TranslationDeclaration { joint: joint.to_owned(), offset }
    }

    fn waving(_frame: f32, loop_mode: LoopMode) -> ClipDeclaration {
        ClipDeclaration {
            fbx_motion: None,
            vmd_motion: None,
            timed_motion: None,
            binary_expression: false,
            expression_overrides: None,
            material_poses: Vec::new(),
            name: "wave".to_owned(),
            length: 12,
            loop_mode,
            window: None,
            tracks: vec![RotationTrack {
                joint: "lid".to_owned(),
                keys: vec![
                    RotationKey { at: 0, axis: [1.0, 0.0, 0.0], degrees: 0.0, ease: Ease::Linear, curve: None },
                    RotationKey { at: 6, axis: [1.0, 0.0, 0.0], degrees: 90.0, ease: Ease::Linear, curve: None },
                ],
            }],
            translations: Vec::new(),
            objects: Vec::new(),
            morphs: Vec::new(),
        }
    }

    fn lid() -> JointDeclaration {
        joint("lid", None, [0.0, 0.0, 0.0], [0.0, 0.0, 200.0], [0.0, 1.0, 0.0])
    }

    #[test]
    fn a_hinge_swings_the_tail_up_through_the_declaration() {
        let mut posed = declaration(vec![lid()]);
        posed.rotations.push(rotation("lid", [1.0, 0.0, 0.0], 90.0));
        let posed = pose_typed(&posed, true).expect("a pose");
        let tail = posed.joints[0].tail;
        assert!((tail[1] - 200.0).abs() < 1e-3, "{tail:?}");
        assert!(tail[2].abs() < 1e-3, "{tail:?}");
        let rest = pose_typed(&declaration(vec![lid()]), true).expect("a rest pose");
        assert!((rest.joints[0].tail[2] - 200.0).abs() < 1e-3);
    }

    #[test]
    fn a_joint_translation_reaches_the_vertices_through_the_declaration() {
        let upper = joint("upper", None, [0.0, 0.0, 0.0], [0.0, 300.0, 0.0], [0.0, 0.0, 1.0]);
        let lower = joint("lower", Some("upper"), [0.0, 300.0, 0.0], [0.0, 550.0, 0.0], [0.0, 0.0, 1.0]);
        let mut posed = declaration(vec![upper, lower]);
        posed.translations.push(translation("lower", [40.0, 0.0, 0.0]));
        let influences = vec![vec![
            InfluenceDeclaration { joint: "upper".to_owned(), weight: 0.75 },
            InfluenceDeclaration { joint: "lower".to_owned(), weight: 0.25 },
        ]];
        let moved = deform_typed(&posed, true, Trs::default(), &[[0.0, 300.0, 0.0]], &influences).expect("a deform");
        let moved = moved.positions[0];
        assert!((moved[0] - 10.0).abs() < 1e-3, "a quarter of 40 mm: {moved:?}");
        assert!((moved[1] - 300.0).abs() < 1e-3, "{moved:?}");
        let answered = pose_typed(&posed, true).expect("a pose");
        assert!((answered.joints[1].head[0] - 40.0).abs() < 1e-3, "{:?}", answered.joints[1]);

        let mut bad = declaration(vec![joint("upper", None, [0.0, 0.0, 0.0], [0.0, 300.0, 0.0], [0.0, 0.0, 1.0])]);
        bad.translations.push(translation("ghost", [1.0, 0.0, 0.0]));
        let error = pose_typed(&bad, true).expect_err("no such joint");
        assert!(error.message.contains("unknown joint"), "{}", error.message);
    }

    #[test]
    fn a_posed_bone_carries_its_vertices_with_it() {
        let root = joint("root", None, [0.0, 0.0, 0.0], [0.0, 40.0, 0.0], [0.0, 0.0, 1.0]);
        let child = joint("child", Some("root"), [0.0, 40.0, 0.0], [0.0, 140.0, 0.0], [0.0, 0.0, 1.0]);
        let mut posed = declaration(vec![root, child]);
        posed.rotations.push(rotation("root", [0.0, 0.0, 1.0], 90.0));
        let influences = vec![
            vec![InfluenceDeclaration { joint: "root".to_owned(), weight: 1.0 }],
            vec![InfluenceDeclaration { joint: "child".to_owned(), weight: 1.0 }],
        ];
        let moved = deform_typed(&posed, true, Trs::default(), &[[0.0, 40.0, 0.0], [0.0, 120.0, 0.0]], &influences)
            .expect("a deform");
        let root_vertex = moved.positions[0];
        assert!((root_vertex[0] + 40.0).abs() < 1e-2, "{root_vertex:?}");
        assert!(root_vertex[1].abs() < 1e-2, "{root_vertex:?}");
        let child_vertex = moved.positions[1];
        assert!((child_vertex[0] + 120.0).abs() < 1e-2, "the child follows its parent: {child_vertex:?}");
        assert!(child_vertex[1].abs() < 1e-2, "{child_vertex:?}");
    }

    #[test]
    fn a_long_reach_reports_the_shortfall_through_the_declaration() {
        let solution = ik_typed(&InverseKinematicsRequest {
            head: [0.0, 0.0, 0.0],
            joint: [300.0, 0.0, 0.0],
            end: [300.0, 250.0, 0.0],
            target: [650.0, 0.0, 0.0],
            pole: [0.0, 60.0, 0.0],
        })
        .expect("a solve");
        assert!(!solution.reached);
        assert!((solution.residual - 100.0).abs() < 1e-3, "{}", solution.residual);
    }

    #[test]
    fn a_hinge_limit_arrives_through_the_declaration() {
        let mut limited = declaration(vec![JointDeclaration {
            hinge: Some(HingeDeclaration { axis: [1.0, 0.0, 0.0], low: -30.0, high: 30.0 }),
            ..lid()
        }]);
        limited.rotations.push(rotation("lid", [1.0, 0.0, 0.0], 90.0));
        let answer = pose_typed(&limited, true).expect("a pose");
        assert_eq!(answer.clamped, vec!["lid".to_owned()], "the hinge limited the lid");
        let tail = answer.joints[0].tail;
        assert!((tail[1] - 100.0).abs() < 1e-2, "thirty degrees up: {tail:?}");
        assert!((tail[2] - 173.205).abs() < 1e-2, "{tail:?}");
        let raw = pose_typed(&limited, false).expect("a raw pose");
        assert!(raw.clamped.is_empty());
        assert!((raw.joints[0].tail[1] - 200.0).abs() < 1e-2, "{:?}", raw.joints[0].tail);
    }

    #[test]
    fn a_rotation_of_an_unknown_joint_is_refused() {
        let mut posed = declaration(vec![lid()]);
        posed.rotations.push(rotation("wing", [1.0, 0.0, 0.0], 10.0));
        let error = pose_typed(&posed, true).expect_err("no such joint");
        assert!(error.message.contains("unknown joint"), "{}", error.message);
    }

    #[test]
    fn a_sampled_clip_answers_turns_a_pose_can_take() {
        let clip = waving(3.0, LoopMode::Once);
        let answer = sample_typed(&[lid()], &clip, 3.0, true).expect("a sample");
        assert_eq!(answer.frame, 3.0);
        assert_eq!(answer.length, 12);
        assert_eq!(answer.rotations.len(), 1, "only the keyed joint turns");
        assert_eq!(answer.rotations[0].joint, "lid");
        assert!((answer.rotations[0].degrees - 45.0).abs() < 1e-3);
        assert_eq!(answer.rotations[0].axis, [1.0, 0.0, 0.0]);
        // 采样结果原样喂回姿势声明：尾端确实抬到半程。
        let mut posed = declaration(vec![lid()]);
        posed.rotations.push(rotation(&answer.rotations[0].joint, answer.rotations[0].axis, answer.rotations[0].degrees));
        let posed = pose_typed(&posed, true).expect("a pose");
        let tail = posed.joints[0].tail;
        assert!((tail[1] - 141.42).abs() < 1e-2, "半程四十五度抬起尾端：{tail:?}");
        assert!((tail[2] - 141.42).abs() < 1e-2, "{tail:?}");
    }

    #[test]
    fn a_loop_mode_decides_what_happens_after_one_pass() {
        let repeating = sample_typed(&[lid()], &waving(9.0, LoopMode::Repeat), 9.0, true).expect("a sample");
        assert_eq!(repeating.loop_mode, LoopMode::Repeat);
        assert!((repeating.rotations[0].degrees - 45.0).abs() < 1e-3, "末键到片段结尾收回首姿势");
        let seam = sample_typed(&[lid()], &waving(12.0, LoopMode::Repeat), 12.0, true).expect("a seam sample");
        assert!(seam.rotations.is_empty(), "末帧与首帧同为静止，没有非恒等旋转");
        // 往复：第 15 帧折回第 9 帧，仍在末键上，不是跳回首姿势。
        let mirrored = sample_typed(&[lid()], &waving(15.0, LoopMode::PingPong), 15.0, true).expect("a mirrored sample");
        assert_eq!(mirrored.loop_mode, LoopMode::PingPong);
        assert!((mirrored.rotations[0].degrees - 90.0).abs() < 1e-3, "往复原路退回");
        let standing = sample_typed(&[lid()], &waving(9.0, LoopMode::Once), 9.0, true).expect("a standing sample");
        assert_eq!(standing.loop_mode, LoopMode::Once);
    }

    #[test]
    fn a_key_ease_and_curve_validate_through_the_declaration() {
        // 同一段 0°→90° 的关键帧，换成 out-cubic 后第三帧已经走过 78.75°。
        let mut eased = waving(3.0, LoopMode::Once);
        eased.tracks[0].keys[1].ease = Ease::OutCubic;
        let answer = sample_typed(&[lid()], &eased, 3.0, true).expect("a sample");
        assert!((answer.rotations[0].degrees - 78.75).abs() < 1e-2);
        let mut broken = waving(3.0, LoopMode::Once);
        broken.tracks[0].keys[1].curve = Some(media_skeletal_animation::Curve { x1: 1.2, y1: 0.0, x2: 0.5, y2: 1.0 });
        let error = sample_typed(&[lid()], &broken, 3.0, true).expect_err("x must stay within 0..=1");
        assert!(error.message.contains("curve"), "{}", error.message);
    }

    #[test]
    fn a_clip_naming_an_unknown_joint_is_refused() {
        let mut wrong = waving(3.0, LoopMode::Once);
        wrong.tracks[0].joint = "wing".to_owned();
        let error = sample_typed(&[lid()], &wrong, 3.0, true).expect_err("no such joint");
        assert!(error.message.contains("unknown joint"), "{}", error.message);
        let mut beyond = waving(3.0, LoopMode::Once);
        beyond.tracks[0].keys[1].at = 13;
        let outside = sample_typed(&[lid()], &beyond, 3.0, true).expect_err("a key at 13 is past the end");
        assert!(outside.message.contains("outside"), "{}", outside.message);
    }
}
