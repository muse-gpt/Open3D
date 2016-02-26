//! BVH motion retargeting onto an Open3D target skeleton.
//!
//! Source local channel values are composed in their exact declared `CHANNELS`
//! order into BVH world rotations, then applied as world-space rotation deltas
//! over each mapped target joint's rest world orientation. Open3D's
//! `TimedMotion` stores relative local pose increments and additive translation
//! offsets, so a source joint at zero rotation leaves its target at target rest.

use std::collections::BTreeMap;

use data_text_bvh::BvhDocument;
use geometry::{Quat, Vec3};
use media_mesh::{ClipRecord, MeshDocument, TimedInterpolation, TimedMotion, TimedTrack};
use media_skeletal_animation::Pose;
use media_types::Error;
use serde::Serialize;

/// Maximum total quaternion keys across all tracks in one prepared clip.
const MAX_TOTAL_KEYS: usize = 8_000_000;
const MAX_DURATION_SECONDS: f32 = 86_400.0;

/// A BVH action retargeted onto a target document, ready to bind as a clip.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedBvhMotion {
    /// Prepared clip record carrying a time-based motion.
    pub clip: ClipRecord,
    /// Non-fatal retargeting notes (unbound joints, unretargeted position channels).
    pub warnings: Vec<String>,
    /// BVH joint names that received no target binding.
    pub unbound_joints: Vec<String>,
    /// Source frame count.
    pub frame_count: usize,
    /// Source frame rate `1 / frame_time` in Hz.
    pub source_fps: f32,
}

fn fail(detail: impl std::fmt::Display) -> Error {
    Error::invalid_input(format!("BVH: {detail}"))
}

fn conjugate(q: Quat) -> Quat {
    Quat { w: q.w, x: -q.x, y: -q.y, z: -q.z }
}

fn quat_dot(a: Quat, b: Quat) -> f32 {
    a.w * b.w + a.x * b.x + a.y * b.y + a.z * b.z
}

fn quat_neg(q: Quat) -> Quat {
    Quat { w: -q.w, x: -q.x, y: -q.y, z: -q.z }
}

fn normalize_quat(q: Quat) -> Quat {
    let norm = (q.w * q.w + q.x * q.x + q.y * q.y + q.z * q.z).sqrt();
    if norm.is_finite() && norm > 1e-12 {
        Quat { w: q.w / norm, x: q.x / norm, y: q.y / norm, z: q.z / norm }
    } else {
        Quat::IDENTITY
    }
}

fn quat_xyzw(q: Quat) -> [f32; 4] {
    [q.x, q.y, q.z, q.w]
}

fn basis_quat(mat: &geometry::Mat3, label: &str) -> Result<Quat, Error> {
    Quat::from_basis(mat).map(|q| normalize_quat(q)).ok_or_else(|| fail(format!("{label} has a non-rotational basis")))
}

fn axis_vec(axis: usize) -> Vec3 {
    match axis {
        0 => [1.0, 0.0, 0.0],
        1 => [0.0, 1.0, 0.0],
        _ => [0.0, 0.0, 1.0],
    }
}

/// Retargets BVH bytes onto `document`'s skeleton into a `TimedMotion` clip.
///
/// - `joint_map` `Some(map)`: explicit map from BVH joint names to target joint
///   names. Every map key and value must exist, and two BVH joints may not bind
///   the same target joint. BVH joints absent from the map are unbound.
/// - `joint_map` `None`: exact source-name == target-joint-name matching.
/// - `position_scale` overrides the root translation multiplier. When `None`,
///   the multiplier is `target_root_rest_world_y / source_root_frame0_local_y`
///   when both are finite and non-zero, otherwise `1.0` with a warning.
/// - Source positions are offsets relative to source frame 0's local root
///   position, added to the target root's rest translation by `TimedMotion`.
pub fn prepare_bvh_motion(
    document: &MeshDocument,
    bytes: &[u8],
    name: &str,
    joint_map: Option<&BTreeMap<String, String>>,
    position_scale: Option<f64>,
    strict: bool,
) -> Result<PreparedBvhMotion, Error> {
    let clip_name = name.trim();
    if clip_name.is_empty() {
        return Err(fail("clip name is empty"));
    }
    if document.clip(clip_name).is_some() {
        return Err(fail(format!("clip `{clip_name}` already exists")));
    }
    let skeleton = document.skeleton().ok_or_else(|| fail("target document has no skeleton"))?;
    let bvh = BvhDocument::parse(bytes)?;

    let warn = |msg: String, warnings: &mut Vec<String>| -> Result<(), Error> {
        if strict {
            Err(fail(msg))
        } else {
            warnings.push(msg);
            Ok(())
        }
    };

    // Build source -> target index binding.
    let mut source_to_target: Vec<Option<usize>> = vec![None; bvh.joints.len()];
    let mut target_source: Vec<Option<usize>> = vec![None; skeleton.len()];
    match joint_map {
        Some(map) => {
            if map.is_empty() {
                return Err(fail("jointMap is empty; omit it for exact-name matching"));
            }
            for (src_name, tgt_name) in map {
                let s = bvh
                    .joint_by_name(src_name)
                    .ok_or_else(|| fail(format!("jointMap names unknown BVH joint `{src_name}`")))?;
                let t_id = skeleton
                    .joint_by_name(tgt_name)
                    .ok_or_else(|| fail(format!("jointMap names unknown target joint `{tgt_name}`")))?;
                let t = t_id.0 as usize;
                if target_source[t].is_some() {
                    return Err(fail(format!("jointMap binds target joint `{tgt_name}` from more than one BVH joint")));
                }
                source_to_target[s] = Some(t);
                target_source[t] = Some(s);
            }
        }
        None => {
            for (s, entry) in bvh.joints.iter().enumerate() {
                if let Some(t_id) = skeleton.joint_by_name(&entry.name) {
                    let t = t_id.0 as usize;
                    source_to_target[s] = Some(t);
                    target_source[t] = Some(s);
                }
            }
        }
    }

    let mut warnings: Vec<String> = Vec::new();
    let unbound_joints: Vec<String> = bvh
        .joints
        .iter()
        .enumerate()
        .filter(|(s, _)| source_to_target[*s].is_none())
        .map(|(_, entry)| entry.name.clone())
        .collect();
    if !unbound_joints.is_empty() {
        let preview: Vec<&str> = unbound_joints.iter().take(8).map(String::as_str).collect();
        warn(
            format!("{} BVH joints are unbound ({}{}): their rotations only pass through to bound descendants", unbound_joints.len(), preview.join(", "), if unbound_joints.len() > 8 { ", ..." } else { "" }),
            &mut warnings,
        )?;
    }

    // Non-root position channels are only safe to apply on the mapped root.
    for (s, entry) in bvh.joints.iter().enumerate() {
        if s == bvh.root || !entry.channels.iter().any(|c| c.is_position()) {
            continue;
        }
        if source_to_target[s].is_some() {
            warn(
                format!("non-root position channels on BVH joint `{}` are not retargeted (only rotations map)", entry.name),
                &mut warnings,
            )?;
        }
    }

    // Target joint hierarchy and rest bases. Parent indices always precede child indices.
    let target_joints = skeleton.joints();
    let rest_world = skeleton.world(&Pose::rest(skeleton))?;
    let mut basis_q: Vec<Quat> = Vec::with_capacity(skeleton.len());
    let mut basis_inv: Vec<Quat> = Vec::with_capacity(skeleton.len());
    let mut bind_world_q: Vec<Quat> = Vec::with_capacity(skeleton.len());
    for (j, entry) in target_joints.iter().enumerate() {
        let local = skeleton.rest_local(entry.id)?;
        let bq = basis_quat(&local.m, &format!("target joint `{}` rest local basis", entry.name))?;
        let wq = basis_quat(&rest_world[j].m, &format!("target joint `{}` rest world basis", entry.name))?;
        basis_q.push(bq);
        basis_inv.push(conjugate(bq));
        bind_world_q.push(wq);
        if let Some(pid) = entry.parent {
            if (pid.0 as usize) >= j {
                return Err(fail(format!("target skeleton parent {} is not ordered before joint `{}`", pid.0, entry.name)));
            }
        }
    }

    let source_root = &bvh.joints[bvh.root];
    let source_root_mapped_target = source_to_target[bvh.root];
    let source_root_ref_pos = bvh.local_position(bvh.root, bvh.frame(0)?)?;

    let scale_f32 = match position_scale {
        Some(value) => {
            if !value.is_finite() || value <= 0.0 || value >= 1e6 {
                return Err(fail(format!("positionScale {value} is outside (0, 1000000)")));
            }
            value as f32
        }
        None => {
            let src_h = source_root_ref_pos[1].abs();
            let tgt_h = source_root_mapped_target
                .and_then(|t| rest_world.get(t))
                .map(|affine| affine.t[1].abs())
                .unwrap_or(0.0);
            if src_h.is_finite() && src_h > 1e-4 && tgt_h.is_finite() && tgt_h > 1e-4 {
                (tgt_h / src_h) as f32
            } else {
                warn(
                    format!("could not infer root positionScale from heights (source {src_h}, target {tgt_h}); using 1.0"),
                    &mut warnings,
                )?;
                1.0
            }
        }
    };

    let bound_count = target_source.iter().filter(|s| s.is_some()).count();
    if bound_count == 0 {
        return Err(fail("jointMap binds no BVH joints to the target skeleton"));
    }
    if source_root.channels.iter().any(|c| c.is_position()) && source_root_mapped_target.is_none() {
        warn("root BVH has position channels but root joint is unbound; root translation is dropped".to_string(), &mut warnings)?;
    }

    let total_keys = bvh.frame_count.checked_mul(bound_count).ok_or_else(|| fail("key count overflow"))?;
    if total_keys > MAX_TOTAL_KEYS {
        return Err(fail(format!("clip needs {total_keys} rotation keys, exceeding {MAX_TOTAL_KEYS}")));
    }
    let duration = (bvh.frame_count as f32) * bvh.frame_time;
    if !duration.is_finite() || duration <= 0.0 || duration > MAX_DURATION_SECONDS {
        return Err(fail(format!("clip duration {duration} is outside (0, {MAX_DURATION_SECONDS})")));
    }

    let times: Vec<f32> = (0..bvh.frame_count).map(|i| i as f32 * bvh.frame_time).collect();
    let mut rot_values: Vec<Vec<[f32; 4]>> = vec![Vec::new(); skeleton.len()];
    for vals in &mut rot_values {
        vals.reserve(bvh.frame_count);
    }
    let retarget_root_pos = source_root.channels.iter().any(|c| c.is_position());
    let mut root_pos_values: Vec<Vec3> = if retarget_root_pos && source_root_mapped_target.is_some() { Vec::with_capacity(bvh.frame_count) } else { Vec::new() };
    let mut last_written_quat: Vec<Option<Quat>> = vec![None; skeleton.len()];

    let mut src_world_q: Vec<Quat> = vec![Quat::IDENTITY; bvh.joints.len()];
    for f in 0..bvh.frame_count {
        let row = bvh.frame(f)?;
        // 1. Source FK: local quaternion chain in exact CHANNELS declaration order.
        for (s, entry) in bvh.joints.iter().enumerate() {
            let mut local_q = Quat::IDENTITY;
            for (axis, degrees) in bvh.local_rotations(s, row)? {
                let q = Quat::from_axis_angle(axis_vec(axis), degrees).ok_or_else(|| fail(format!("invalid rotation on `{}` at frame {f}", entry.name)))?;
                local_q = local_q.mul(&q);
            }
            src_world_q[s] = match entry.parent {
                Some(p) => src_world_q[p].mul(&local_q),
                None => local_q,
            };
        }

        // 2. Target local pose increments solved against desired world rotations.
        let mut world_q: Vec<Quat> = vec![Quat::IDENTITY; skeleton.len()];
        for (j, entry) in target_joints.iter().enumerate() {
            let w_des = target_source[j].map(|s| src_world_q[s].mul(&bind_world_q[j]));
            let q_j = match (w_des, entry.parent) {
                (Some(want), Some(pid)) => {
                    let p = pid.0 as usize;
                    // world_q[j] = world_q[p] * basis_inv[p] * basis_q[j] * q_j = want
                    normalize_quat(basis_inv[j].mul(&basis_q[p]).mul(&conjugate(world_q[p])).mul(&want))
                }
                (Some(want), None) => normalize_quat(basis_inv[j].mul(&want)),
                // Unmapped joints keep their rest relative rotation.
                (None, _) => Quat::IDENTITY,
            };
            let w_j = match entry.parent {
                Some(pid) => {
                    let p = pid.0 as usize;
                    world_q[p].mul(&basis_inv[p]).mul(&basis_q[j]).mul(&q_j)
                }
                None => basis_q[j].mul(&q_j),
            };
            world_q[j] = normalize_quat(w_j);

            if target_source[j].is_some() {
                let mut write_q = normalize_quat(q_j);
                if let Some(prev) = last_written_quat[j] {
                    if quat_dot(prev, write_q) < 0.0 {
                        write_q = quat_neg(write_q);
                    }
                }
                last_written_quat[j] = Some(write_q);
                rot_values[j].push(quat_xyzw(write_q));
            }
        }

        if root_pos_values.capacity() > 0 {
            let pos = bvh.local_position(bvh.root, row)?;
            root_pos_values.push([
                (pos[0] - source_root_ref_pos[0]) * scale_f32,
                (pos[1] - source_root_ref_pos[1]) * scale_f32,
                (pos[2] - source_root_ref_pos[2]) * scale_f32,
            ]);
        }
    }

    let interpolation = TimedInterpolation::Linear;
    let mut motion = TimedMotion {
        rotations: BTreeMap::new(),
        translations: BTreeMap::new(),
        expressions: BTreeMap::new(),
        gaze: None,
        duration,
    };
    for (j, vals) in rot_values.into_iter().enumerate() {
        if target_source[j].is_some() {
            motion.rotations.insert(target_joints[j].name.clone(), TimedTrack { times: times.clone(), values: vals, interpolation });
        }
    }
    if root_pos_values.capacity() > 0 {
        if let Some(t) = source_root_mapped_target {
            motion.translations.insert(target_joints[t].name.clone(), TimedTrack { times, values: root_pos_values, interpolation });
        }
    }
    // Track names come directly from `skeleton.joints()` so all targets exist on the document.
    let length = ((f64::from(motion.duration) * f64::from(TimedMotion::FPS)).ceil() as i32).max(1);
    let clip = ClipRecord {
        name: clip_name.to_string(),
        length,
        loop_mode: Default::default(),
        window: None,
        fbx_motion: None,
        vmd_motion: None,
        timed_motion: Some(motion),
        binary_expression: false,
        expression_overrides: None,
        material_poses: Vec::new(),
        tracks: Vec::new(),
        translations: Vec::new(),
        objects: Vec::new(),
        morphs: Vec::new(),
    };
    clip.validate()?;

    Ok(PreparedBvhMotion { clip, warnings, unbound_joints, frame_count: bvh.frame_count, source_fps: 1.0 / bvh.frame_time })
}

/// Prepares a BVH action from bytes for a serialized target snapshot.
pub fn prepare_bvh_clip_json(
    target: &str,
    bytes: &[u8],
    name: &str,
    joint_map_json: Option<&str>,
    position_scale: Option<f64>,
    strict: bool,
) -> Result<String, Error> {
    let doc = open3d_document::decode_document(target)?;
    let map = match joint_map_json {
        Some(text) => {
            let parsed: BTreeMap<String, String> =
                serde_json::from_str(text).map_err(|err| fail(format!("jointMap is not a string map JSON object: {err}")))?;
            Some(parsed)
        }
        None => None,
    };
    let prepared = prepare_bvh_motion(&doc, bytes, name, map.as_ref(), position_scale, strict)?;
    serde_json::to_string(&prepared).map_err(|err| fail(format!("could not serialize prepared clip: {err}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use media_skeletal_animation::{JointRecord, JointRole};

    fn target_doc() -> MeshDocument {
        let mut doc = MeshDocument::new();
        doc.set_skeleton(&[
            JointRecord { name: "root".into(), parent: None, head: [0.0, 1000.0, 0.0], tail: [0.0, 1100.0, 0.0], up: [0.0, 0.0, 1.0], role: JointRole::Deform, hinge: None },
            JointRecord { name: "armL".into(), parent: Some("root".into()), head: [100.0, 1050.0, 0.0], tail: [300.0, 1050.0, 0.0], up: [0.0, 0.0, 1.0], role: JointRole::Deform, hinge: None },
            JointRecord { name: "handL".into(), parent: Some("armL".into()), head: [300.0, 1050.0, 0.0], tail: [450.0, 1050.0, 0.0], up: [0.0, 0.0, 1.0], role: JointRole::Deform, hinge: None },
            JointRecord { name: "helper".into(), parent: Some("root".into()), head: [0.0, 1050.0, -50.0], tail: [0.0, 1050.0, -120.0], up: [0.0, 1.0, 0.0], role: JointRole::Helper, hinge: None },
        ])
        .expect("target skeleton");
        doc
    }

    fn sample_bvh() -> String {
        "\
HIERARCHY
ROOT hip
{
    OFFSET 0 0 0
    CHANNELS 6 Xposition Yposition Zposition Yrotation Zrotation Xrotation
    JOINT shoulderL
    {
        OFFSET 10 0 0
        CHANNELS 3 Zrotation Xrotation Yrotation
        End Site
        {
            OFFSET 5 0 0
        }
    }
    JOINT extraFinger
    {
        OFFSET 5 0 0
        CHANNELS 3 Xrotation Yrotation Zrotation
    }
}
MOTION
Frames: 3
Frame Time: 0.1
0 50 0 0 0 0   0 0 0   0 0 0
10 50 2 0 0 0   0 0 90   15 0 0
20 55 -4 0 0 90   0 0 180   0 25 0
".to_string()
    }

    fn map_pair(src: &str, tgt: &str) -> BTreeMap<String, String> {
        BTreeMap::from([(src.to_string(), tgt.to_string())])
    }

    fn pose_at_key(doc: &MeshDocument, motion: &TimedMotion, key: usize) -> Pose {
        let skeleton = doc.skeleton().expect("skel");
        let mut pose = Pose::rest(skeleton);
        for (name, track) in &motion.rotations {
            let id = skeleton.joint_by_name(name).expect("rotation target on skeleton");
            let [x, y, z, w] = track.values[key];
            pose.rotate(id, Quat { w, x, y, z }).expect("rotation value");
        }
        for (name, track) in &motion.translations {
            let id = skeleton.joint_by_name(name).expect("translation target on skeleton");
            pose.translate(id, track.values[key]).expect("translation value");
        }
        pose
    }

    #[test]
    fn zero_rotation_leaves_target_at_rest_and_root_offsets_scale() {
        let doc = target_doc();
        let map = BTreeMap::from([
            ("hip".to_string(), "root".to_string()),
            ("shoulderL".to_string(), "armL".to_string()),
        ]);
        let prepared = prepare_bvh_motion(&doc, sample_bvh().as_bytes(), "Walk", Some(&map), Some(2.0), false).expect("prepares");
        assert_eq!(prepared.frame_count, 3);
        assert!((prepared.source_fps - 10.0).abs() < 1e-5);
        assert_eq!(prepared.unbound_joints, vec!["extraFinger".to_string()]);
        assert!(!prepared.warnings.is_empty());
        assert_eq!(prepared.clip.length, ((f64::from(prepared.clip.timed_motion.as_ref().unwrap().duration) * 30.0).ceil() as i32).max(1));
        let motion = prepared.clip.timed_motion.as_ref().expect("timed");
        let root_t = motion.translations.get("root").expect("root translation");
        assert!((root_t.values[0][0]).abs() < 1e-5);
        assert!((root_t.values[1][0] - 20.0).abs() < 1e-4);
        assert!((root_t.values[2][0] - 40.0).abs() < 1e-4);
        assert!((root_t.values[2][1] - 10.0).abs() < 1e-4);
        assert!((root_t.values[2][2] - (-8.0)).abs() < 1e-4);
        assert!(motion.translations.get("armL").is_none());
        assert!(motion.rotations.contains_key("root"));
        assert!(motion.rotations.contains_key("armL"));
        assert!(!motion.rotations.contains_key("handL"));
        assert!(!motion.rotations.contains_key("helper"));

        let pose0 = pose_at_key(&doc, motion, 0);
        assert!(pose0.is_rest());
    }

    #[test]
    fn world_rotation_delta_maps_anatomically_and_preserves_unmapped_rest_relative_basis() {
        let doc = target_doc();
        let skeleton = doc.skeleton().expect("skel");
        let map = BTreeMap::from([
            ("hip".to_string(), "root".to_string()),
            ("shoulderL".to_string(), "armL".to_string()),
        ]);
        let prepared = prepare_bvh_motion(&doc, sample_bvh().as_bytes(), "Spin", Some(&map), Some(1.0), false).expect("prepares");
        assert_eq!(prepared.clip.length, ((f64::from(prepared.clip.timed_motion.as_ref().unwrap().duration) * 30.0).ceil() as i32).max(1));
        let motion = prepared.clip.timed_motion.as_ref().expect("timed");
        assert!((motion.duration - 0.3).abs() < 1e-5);

        // At frame 0 all rotations are 0 -> target pose must be pure rest.
        let rest = Pose::rest(skeleton);
        let pose0 = pose_at_key(&doc, motion, 0);
        assert!(pose0.is_rest(), "frame 0 must be rest pose");

        // At frame 1: armL has Zrotation=0, Xrotation=0, Yrotation=90 -> local Qy(90).
        let pose1 = pose_at_key(&doc, motion, 1);
        let world1 = skeleton.world(&pose1).expect("world1");
        let bind_world = skeleton.world(&rest).expect("bind world");
        let arm_idx = skeleton.joint_by_name("armL").expect("armL").0 as usize;
        // Expected world rotation of armL = Q_y(90) * bind_world_rotation (root rotation is 0).
        let qy = Quat::from_axis_angle([0.0, 1.0, 0.0], 90.0).unwrap();
        let bind_q = basis_quat(&bind_world[arm_idx].m, "bind world").unwrap();
        let expected_world_q = qy.mul(&bind_q);
        let got_world_q = basis_quat(&world1[arm_idx].m, "got world").unwrap();
        assert!(quat_dot(expected_world_q, got_world_q).abs() > 0.9999, "expected world rotation Qy(90)*bind");

        // Frame 2 root has Yrotation=0, Zrotation=0, Xrotation=90 -> world rotation Qx(90)*bind_root.
        let pose2 = pose_at_key(&doc, motion, 2);
        let world2 = skeleton.world(&pose2).expect("world2");
        let root_idx = skeleton.joint_by_name("root").unwrap().0 as usize;
        let qx = Quat::from_axis_angle([1.0, 0.0, 0.0], 90.0).unwrap();
        let bind_root_q = basis_quat(&bind_world[root_idx].m, "bind root").unwrap();
        let got_root_q = basis_quat(&world2[root_idx].m, "got root").unwrap();
        assert!(quat_dot(qx.mul(&bind_root_q), got_root_q).abs() > 0.9999);

        // Unmapped target joints have identity pose increment and move rigidly with their parent.
        assert!(pose1.rotation(skeleton.joint_by_name("handL").unwrap()).w.abs() > 0.9999);
        assert!(pose1.rotation(skeleton.joint_by_name("helper").unwrap()).w.abs() > 0.9999);
        assert!((pose1.translation(skeleton.joint_by_name("helper").unwrap())[0]).abs() < 1e-6);

        // Root translation offset at frame 1 is (10,0,2)*scale 1 = (10,0,2).
        let root_id = skeleton.joint_by_name("root").unwrap();
        assert!((pose1.translation(root_id)[0] - 10.0).abs() < 1e-4);
        assert!((pose1.translation(root_id)[2] - 2.0).abs() < 1e-4);
    }

    #[test]
    fn strict_mode_and_invalid_maps_and_scales_fail_closed() {
        let doc = target_doc();
        // `extraFinger` is unbound -> strict fails on unbound joints.
        assert!(prepare_bvh_motion(&doc, sample_bvh().as_bytes(), "S", None, None, true).is_err());
        let map = BTreeMap::from([("hip".into(), "root".into()), ("shoulderL".into(), "armL".into()), ("extraFinger".into(), "helper".into())]);
        assert!(prepare_bvh_motion(&doc, sample_bvh().as_bytes(), "S", Some(&map), None, true).is_ok());

        // Bad scale values.
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY, 1e9] {
            assert!(prepare_bvh_motion(&doc, sample_bvh().as_bytes(), "S", Some(&map), Some(bad), false).is_err());
        }
        // Unknown source or target in map.
        assert!(prepare_bvh_motion(&doc, sample_bvh().as_bytes(), "S", Some(&map_pair("ghost", "root")), None, false).is_err());
        assert!(prepare_bvh_motion(&doc, sample_bvh().as_bytes(), "S", Some(&map_pair("hip", "ghost")), None, false).is_err());
        // Two source joints mapped to same target joint.
        let dup_target = BTreeMap::from([("hip".into(), "root".into()), ("shoulderL".into(), "root".into())]);
        assert!(prepare_bvh_motion(&doc, sample_bvh().as_bytes(), "S", Some(&dup_target), None, false).is_err());
        // Empty map rejected.
        let empty: BTreeMap<String, String> = BTreeMap::new();
        assert!(prepare_bvh_motion(&doc, sample_bvh().as_bytes(), "S", Some(&empty), None, false).is_err());
        // Empty name rejected.
        assert!(prepare_bvh_motion(&doc, sample_bvh().as_bytes(), "   ", None, None, false).is_err());
        // Existing clip name rejected.
        let mut doc2 = target_doc();
        let first = prepare_bvh_motion(&doc2, sample_bvh().as_bytes(), "Dup", Some(&map), None, false).expect("first");
        doc2.add_clip(first.clip).expect("add clip");
        assert!(prepare_bvh_motion(&doc2, sample_bvh().as_bytes(), "Dup", None, None, false).is_err());

        // Default exact-name binding without map fails cleanly when nothing matches by name...
        assert!(prepare_bvh_motion(&doc, sample_bvh().as_bytes(), "NoMatch", None, None, false).is_err());
        // ...and binds matching names when source and target share them (`root`, `armL`).
        let same_names = sample_bvh().replace("ROOT hip", "ROOT root").replace("JOINT shoulderL", "JOINT armL").replace("JOINT extraFinger", "JOINT unmappedThing");
        let prepared3 = prepare_bvh_motion(&doc, same_names.as_bytes(), "ExactSame", None, None, false).expect("exact-name match");
        let rot3 = &prepared3.clip.timed_motion.as_ref().unwrap().rotations;
        assert!(rot3.contains_key("root") && rot3.contains_key("armL") && !rot3.contains_key("helper"));

        // JSON wrapper roundtrip.
        let snapshot = doc.to_json().expect("to json");
        let json = prepare_bvh_clip_json(&snapshot, sample_bvh().as_bytes(), "JsonClip", Some(r#"{"hip":"root","shoulderL":"armL"}"#), Some(1.5), false).expect("json wrapper");
        assert!(json.contains("\"JsonClip\""));
        assert!(prepare_bvh_clip_json(&snapshot, sample_bvh().as_bytes(), "JsonClip", Some("[1,2]"), None, false).is_err());
    }
}
