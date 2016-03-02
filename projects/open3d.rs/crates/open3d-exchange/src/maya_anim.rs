//! Maya source-scene animation curves, constraints and NURBS queries onto an Open3D skeleton.
//!
//! Evaluates a `.ma` scene's dependency graph with Boost's neutral Maya animation
//! evaluator (`MayaAnimEvaluator`) and converts source world rotations into
//! `TimedMotion` local pose rotations on the imported target skeleton. Both source
//! and target spaces are right-handed; the source-to-target up-axis rotation
//! (`basis_rot` in the Maya mesh importer) is applied to source world rotations so
//! the evaluated world orientation equals `basis_rot * source_world_rot`.

use std::collections::{BTreeMap, BTreeSet};

use data_binary_asset::BuildMode;
use data_binary_maya::{MayaAnimEvaluator, import_maya};
use geometry::{Mat3, Quat};
use media_mesh::{ClipRecord, MeshDocument, TimedInterpolation, TimedMotion, TimedTrack};
use media_types::Error;
use serde::{Deserialize, Serialize};

const MAX_TOTAL_KEYS: usize = 8_000_000;
const MAX_DURATION_SECONDS: f32 = 86_400.0;

fn fail(detail: impl std::fmt::Display) -> Error {
    Error::invalid_input(format!("maya source motion: {detail}"))
}

/// Options for binding a Maya source scene's evaluated rotation graph onto an Open3D project skeleton.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct MayaSourceClipOptions {
    /// Explicit map from source Maya node name to target skeleton joint name. Omit for exact-name matching.
    pub joint_map: Option<BTreeMap<String, String>>,
    /// First source frame to sample (defaults to earliest time-curve key).
    pub start_frame: Option<f64>,
    /// Last source frame to sample (defaults to latest time-curve key).
    pub end_frame: Option<f64>,
    /// Sampling step in scene frame units (defaults to `1.0`).
    pub step: Option<f64>,
    /// When `true`, reject any unbound target joints, dependency cycles or unsupported node/attribute evaluations.
    pub strict: bool,
}

/// A Maya source graph motion bound as a `TimedMotion` clip, plus evaluation diagnostics.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedMayaSourceMotion {
    /// Prepared clip record carrying a time-based motion.
    pub clip: ClipRecord,
    /// Non-fatal binding and evaluation notes.
    pub warnings: Vec<String>,
    /// Target skeleton joint names that received no Maya source node binding.
    pub unbound_joints: Vec<String>,
    /// Number of sampled frames in the clip.
    pub frame_count: usize,
    /// Source scene frame rate in Hz.
    pub source_fps: f32,
    /// First sampled source frame.
    pub start_frame: f64,
    /// Last sampled source frame.
    pub end_frame: f64,
    /// Union of dependency cycle node names reported across sampled frames.
    pub cycles: Vec<String>,
    /// Union of `kind:node.attr` unsupported evaluations reported across sampled frames.
    pub unsupported: Vec<String>,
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
    q.normalize().unwrap_or(Quat::IDENTITY)
}

fn quat_xyzw(q: Quat) -> [f32; 4] {
    [q.x, q.y, q.z, q.w]
}

fn basis_quat(mat: &Mat3, label: &str) -> Result<Quat, Error> {
    Quat::from_basis(mat).map(normalize_quat).ok_or_else(|| fail(format!("{label} has a non-rotational basis")))
}

fn source_quat(m: &[[f64; 4]; 4], label: &str) -> Result<Quat, Error> {
    let col = |c: usize| [m[0][c] as f32, m[1][c] as f32, m[2][c] as f32];
    basis_quat(&Mat3::from_columns(col(0), col(1), col(2)), label)
}

/// Prepares a source Maya `.ma` motion clip on a target `MeshDocument` skeleton.
pub fn prepare_maya_source_motion(
    document: &MeshDocument,
    bytes: &[u8],
    name: &str,
    options: &MayaSourceClipOptions,
) -> Result<PreparedMayaSourceMotion, Error> {
    let clip_name = name.trim();
    if clip_name.is_empty() {
        return Err(fail("clip name is empty"));
    }
    if document.clip(clip_name).is_some() {
        return Err(fail(format!("clip `{clip_name}` already exists")));
    }
    let skeleton = document.skeleton().ok_or_else(|| fail("target document has no skeleton"))?;
    let source = import_maya(bytes, BuildMode::Soft).map_err(|error| fail(error.to_string()))?;
    let evaluator = MayaAnimEvaluator::new(&source);
    let fps = evaluator.frames_per_second();
    if !fps.is_finite() || fps <= 0.0 {
        return Err(fail(format!("invalid scene frame rate {fps}")));
    }

    let mut name_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for n in &source.nodes {
        if n.kind == "joint" || n.kind == "transform" {
            *name_counts.entry(n.name.as_str()).or_default() += 1;
        }
    }
    let mut by_name: BTreeMap<&str, i64> = BTreeMap::new();
    for n in &source.nodes {
        if (n.kind == "joint" || n.kind == "transform") && name_counts.get(n.name.as_str()) == Some(&1) {
            by_name.insert(n.name.as_str(), n.index);
        }
    }

    let target_joints = skeleton.joints();
    let n_tgt = target_joints.len();
    let mut source_for_target: Vec<Option<i64>> = vec![None; n_tgt];
    if let Some(map) = &options.joint_map {
        if map.is_empty() {
            return Err(fail("jointMap is empty; omit it for exact-name matching"));
        }
        for (src_name, tgt_name) in map {
            let &src_idx = by_name.get(src_name.as_str()).ok_or_else(|| {
                fail(format!("jointMap names unknown or non-unique Maya node `{src_name}`"))
            })?;
            let tid = skeleton
                .joint_by_name(tgt_name)
                .ok_or_else(|| fail(format!("jointMap names unknown target joint `{tgt_name}`")))?;
            let t = tid.0 as usize;
            if source_for_target[t].is_some() {
                return Err(fail(format!("jointMap binds target joint `{tgt_name}` more than once")));
            }
            source_for_target[t] = Some(src_idx);
        }
    } else {
        for (j, entry) in target_joints.iter().enumerate() {
            if let Some(&src_idx) = by_name.get(entry.name.as_str()) {
                source_for_target[j] = Some(src_idx);
            }
        }
    }

    let mut warnings: Vec<String> = Vec::new();
    let unbound_joints: Vec<String> = target_joints
        .iter()
        .enumerate()
        .filter(|(j, _)| source_for_target[*j].is_none())
        .map(|(_, e)| e.name.clone())
        .collect();
    if !unbound_joints.is_empty() {
        if options.strict {
            return Err(fail(format!("{} target joints are unbound ({})", unbound_joints.len(), unbound_joints.iter().take(8).cloned().collect::<Vec<_>>().join(", "))));
        }
        warnings.push(format!(
            "{} target joints are unbound from Maya source names and keep rest relative rotation ({})",
            unbound_joints.len(),
            unbound_joints.iter().take(6).cloned().collect::<Vec<_>>().join(", ")
        ));
    }
    let bound_count = source_for_target.iter().filter(|s| s.is_some()).count();
    if bound_count == 0 {
        return Err(fail("no Maya source nodes bound to the target skeleton"));
    }

    let mut req_nodes: Vec<i64> = Vec::new();
    let mut req_slot_of_src: BTreeMap<i64, usize> = BTreeMap::new();
    for src in source_for_target.iter().flatten() {
        if !req_slot_of_src.contains_key(src) {
            req_slot_of_src.insert(*src, req_nodes.len());
            req_nodes.push(*src);
        }
    }

    let mut key_min = f64::INFINITY;
    let mut key_max = f64::NEG_INFINITY;
    for c in &source.anim_curves {
        if matches!(c.kind.as_str(), "animCurveTA" | "animCurveTL" | "animCurveTU") {
            for &(k, _) in &c.keys {
                key_min = key_min.min(k);
                key_max = key_max.max(k);
            }
        }
    }
    let start = options.start_frame.unwrap_or(if key_min.is_finite() { key_min } else { 0.0 });
    let end = options.end_frame.unwrap_or(if key_max.is_finite() { key_max } else { start });
    let step = options.step.unwrap_or(1.0);
    if !start.is_finite() || !end.is_finite() || end <= start {
        return Err(fail(format!("frame range [{start}, {end}] must be finite with end > start")));
    }
    if !step.is_finite() || step <= 0.0 {
        return Err(fail(format!("step {step} must be a finite positive number")));
    }
    let duration_f64 = (end - start) / fps;
    if duration_f64 <= 0.0 || duration_f64 > f64::from(MAX_DURATION_SECONDS) {
        return Err(fail(format!("duration {duration_f64} seconds is outside (0, {MAX_DURATION_SECONDS}]")));
    }

    let mut frame_values: Vec<f64> = Vec::new();
    let mut f = start;
    while f < end - step * 1e-6 {
        frame_values.push(f);
        f += step;
        if frame_values.len() > 200_000 {
            return Err(fail("sampled frame count exceeds 200000"));
        }
    }
    frame_values.push(end);
    let total_keys = frame_values.len().checked_mul(bound_count).ok_or_else(|| fail("key count overflow"))?;
    if total_keys > MAX_TOTAL_KEYS {
        return Err(fail(format!("clip needs {total_keys} rotation keys, exceeding {MAX_TOTAL_KEYS}")));
    }

    let mut basis_q = Vec::with_capacity(n_tgt);
    let mut basis_inv = Vec::with_capacity(n_tgt);
    for (j, entry) in target_joints.iter().enumerate() {
        let local = skeleton.rest_local(entry.id)?;
        let bq = basis_quat(&local.m, &format!("target joint `{}` rest local basis", entry.name))?;
        basis_q.push(bq);
        basis_inv.push(conjugate(bq));
        if let Some(pid) = entry.parent {
            if (pid.0 as usize) >= j {
                return Err(fail(format!("target skeleton parent {} is not ordered before joint `{}`", pid.0, entry.name)));
            }
        }
    }

    let basis_rot_q = if source.z_up {
        basis_quat(&Mat3::from_columns([1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]), "source Z-up basis")?
    } else {
        Quat::IDENTITY
    };

    let mut rot_values: Vec<Vec<[f32; 4]>> = vec![Vec::with_capacity(frame_values.len()); n_tgt];
    let mut last_written_quat: Vec<Option<Quat>> = vec![None; n_tgt];
    let mut cycle_set: BTreeSet<String> = BTreeSet::new();
    let mut unsupported_set: BTreeSet<String> = BTreeSet::new();

    for &frame in &frame_values {
        let (sample, diag) = evaluator.evaluate_frame(frame, &req_nodes);
        cycle_set.extend(diag.cycles);
        unsupported_set.extend(diag.unsupported);

        let mut world_q: Vec<Quat> = vec![Quat::IDENTITY; n_tgt];
        for (j, entry) in target_joints.iter().enumerate() {
            let w_des = match source_for_target[j] {
                Some(src) => {
                    let slot = req_slot_of_src[&src];
                    let q_src = source_quat(&sample.world_rotations[slot], &format!("source node rotation for `{}`", entry.name))?;
                    Some(basis_rot_q.mul(&q_src))
                }
                None => None,
            };
            let q_j = match (w_des, entry.parent) {
                (Some(want), Some(pid)) => {
                    let p = pid.0 as usize;
                    normalize_quat(basis_inv[j].mul(&basis_q[p]).mul(&conjugate(world_q[p])).mul(&want))
                }
                (Some(want), None) => normalize_quat(basis_inv[j].mul(&want)),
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

            if source_for_target[j].is_some() {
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
    }

    let cycles: Vec<String> = cycle_set.into_iter().collect();
    let unsupported: Vec<String> = unsupported_set.into_iter().collect();
    if options.strict && (!cycles.is_empty() || !unsupported.is_empty()) {
        return Err(fail(format!("strict mode rejects {} cycle(s) and {} unsupported evaluation(s)", cycles.len(), unsupported.len())));
    }
    if !cycles.is_empty() {
        warnings.push(format!("dependency cycles encountered in {} node(s); cycle branches evaluated to 0", cycles.len()));
    }
    if !unsupported.is_empty() {
        warnings.push(format!("{} unsupported Maya node/attribute evaluations were encountered; they evaluated locally to 0", unsupported.len()));
    }

    let times: Vec<f32> = frame_values.iter().map(|&fr| ((fr - start) / fps) as f32).collect();
    let interpolation = TimedInterpolation::Linear;
    let mut motion = TimedMotion {
        rotations: BTreeMap::new(),
        translations: BTreeMap::new(),
        expressions: BTreeMap::new(),
        gaze: None,
        duration: duration_f64 as f32,
    };
    for (j, vals) in rot_values.into_iter().enumerate() {
        if source_for_target[j].is_some() {
            motion.rotations.insert(target_joints[j].name.clone(), TimedTrack { times: times.clone(), values: vals, interpolation });
        }
    }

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

    Ok(PreparedMayaSourceMotion {
        clip,
        warnings,
        unbound_joints,
        frame_count: frame_values.len(),
        source_fps: fps as f32,
        start_frame: start,
        end_frame: end,
        cycles,
        unsupported,
    })
}

/// Host projection of a prepared source Maya clip in the existing clip wire format.
pub fn prepare_maya_source_clip_json(target: &str, bytes: &[u8], name: &str, options_json: Option<&str>) -> Result<String, Error> {
    let doc = open3d_document::decode_document(target)?;
    let options = match options_json {
        Some(text) => serde_json::from_str::<MayaSourceClipOptions>(text)
            .map_err(|err| fail(format!("options JSON is invalid: {err}")))?,
        None => MayaSourceClipOptions::default(),
    };
    let prepared = prepare_maya_source_motion(&doc, bytes, name, &options)?;
    serde_json::to_string(&prepared).map_err(|err| fail(format!("could not serialize prepared clip: {err}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AssetFormat, import_asset};
    use media_skeletal_animation::{Pose, Skeleton};

    fn skinned_maya() -> String {
        [
            "//Maya ASCII 2023 scene",
            "currentUnit -l centimeter -a degree -t film;",
            "createNode joint -n \"ja\";",
            "setAttr \".bps\" -type \"matrix\" 1 0 0 0 0 1 0 0 0 0 1 0 0 10 0 1;",
            "createNode joint -n \"jb\" -p \"ja\";",
            "setAttr \".bps\" -type \"matrix\" 1 0 0 0 0 1 0 0 0 0 1 0 0 20 0 1;",
            "createNode transform -n \"t1\";",
            "createNode mesh -n \"cage1\" -p \"t1\";",
            "setAttr \".io\" yes;",
            "setAttr \".vt[0:2]\" -type \"float3\" 0 0 0 1 0 0 0 1 0;",
            "setAttr \".ed[0:2]\" 0 1 0 2 1 0 2 0 0;",
            "setAttr \".fc[0]\" -type \"polyFaces\" f 3 0 -2 2;",
            "createNode skinCluster -n \"skinA\";",
            "setAttr \".skm\" -1;",
            "setAttr \".gm\" -type \"matrix\" 1 0 0 0 0 1 0 0 0 0 1 0 0 0 0 1;",
            "setAttr \".pm[0]\" -type \"matrix\" 1 0 0 0 0 1 0 0 0 0 1 0 0 -10 0 1;",
            "setAttr \".pm[1]\" -type \"matrix\" 1 0 0 0 0 1 0 0 0 0 1 0 0 -20 0 1;",
            "setAttr \".wl[0:2].w\" 1 0 1 2 0 0.5 1 0.5 1 1 1;",
            "createNode mesh -n \"drawn1\" -p \"t1\";",
            "connectAttr \"cage1.o\" \"skinA.ip[0].ig\";",
            "connectAttr \"skinA.og[0]\" \"drawn1.i\";",
            "connectAttr \"ja.wm\" \"skinA.ma[0]\";",
            "connectAttr \"jb.wm\" \"skinA.ma[1]\";",
            "createNode animCurveTA -n \"jaRz\";",
            "setAttr \".tan\" 2;",
            "setAttr -s 3 \".ktv\" 0 0 10 90 20 0;",
            "connectAttr \"jaRz.o\" \"ja.rz\";",
            "createNode animCurveTA -n \"jbRx\";",
            "setAttr \".tan\" 2;",
            "setAttr -s 2 \".ktv\" 0 0 20 -60;",
            "connectAttr \"jbRx.o\" \"jb.rx\";",
        ].join("\n")
    }

    fn pose_at(motion: &TimedMotion, skeleton: &Skeleton, key: usize) -> Pose {
        let mut pose = Pose::rest(skeleton);
        for (name, track) in &motion.rotations {
            let id = skeleton.joint_by_name(name).unwrap();
            let [x, y, z, w] = track.values[key];
            pose.rotate(id, Quat { w, x, y, z }).unwrap();
        }
        pose
    }

    #[test]
    fn source_curves_drive_imported_maya_skeleton_world_rotations() {
        let src = skinned_maya();
        let imported = import_asset(AssetFormat::MayaAscii, src.as_bytes()).expect("import skinned ma");
        let doc = MeshDocument::from_json(&imported.document).unwrap();
        assert_eq!(imported.report.joints, 2);

        let prepared = prepare_maya_source_motion(&doc, src.as_bytes(), "MayaSrc", &MayaSourceClipOptions::default()).expect("prepare");
        assert_eq!(prepared.frame_count, 21);
        assert!((prepared.start_frame - 0.0).abs() < 1e-9 && (prepared.end_frame - 20.0).abs() < 1e-9);
        assert!(prepared.unbound_joints.is_empty(), "{:?}", prepared.unbound_joints);
        assert!(prepared.cycles.is_empty());
        assert!(prepared.unsupported.is_empty(), "{:?}", prepared.unsupported);

        let motion = prepared.clip.timed_motion.as_ref().unwrap();
        assert!(motion.translations.is_empty());
        assert!(motion.rotations.contains_key("ja") && motion.rotations.contains_key("jb"));

        let src_doc = import_maya(src.as_bytes(), BuildMode::Soft).unwrap();
        let ev = MayaAnimEvaluator::new(&src_doc);
        let ja_idx = src_doc.nodes.iter().find(|n| n.name == "ja").unwrap().index;
        let jb_idx = src_doc.nodes.iter().find(|n| n.name == "jb").unwrap().index;
        let skeleton = doc.skeleton().unwrap();
        for (key, frame) in [(0usize, 0.0), (10, 10.0), (5, 5.0), (20, 20.0)] {
            let (sample, _) = ev.evaluate_frame(frame, &[ja_idx, jb_idx]);
            let want_ja = source_quat(&sample.world_rotations[0], "test ja").unwrap();
            let want_jb = source_quat(&sample.world_rotations[1], "test jb").unwrap();
            let pose = pose_at(motion, skeleton, key);
            let world = skeleton.world(&pose).unwrap();
            let ja_open3d = skeleton.joint_by_name("ja").unwrap().0 as usize;
            let jb_open3d = skeleton.joint_by_name("jb").unwrap().0 as usize;
            let got_ja = Quat::from_basis(&world[ja_open3d].m).unwrap();
            let got_jb = Quat::from_basis(&world[jb_open3d].m).unwrap();
            assert!(quat_dot(want_ja, got_ja).abs() > 1.0 - 1e-7, "frame {frame} ja mismatch {want_ja:?} {got_ja:?}");
            assert!(quat_dot(want_jb, got_jb).abs() > 1.0 - 1e-7, "frame {frame} jb mismatch {want_jb:?} {got_jb:?}");
        }
    }

    #[test]
    fn validation_and_strict_mode_fail_closed() {
        let src = skinned_maya();
        let imported = import_asset(AssetFormat::MayaAscii, src.as_bytes()).expect("import");
        let doc = MeshDocument::from_json(&imported.document).unwrap();

        let opts = MayaSourceClipOptions { step: Some(0.0), ..Default::default() };
        assert!(prepare_maya_source_motion(&doc, src.as_bytes(), "S", &opts).is_err());
        let opts = MayaSourceClipOptions { start_frame: Some(5.0), end_frame: Some(5.0), ..Default::default() };
        assert!(prepare_maya_source_motion(&doc, src.as_bytes(), "S", &opts).is_err());

        let m = BTreeMap::from([("ja".to_string(), "ja".to_string())]);
        let opts = MayaSourceClipOptions { joint_map: Some(m.clone()), strict: true, ..Default::default() };
        assert!(prepare_maya_source_motion(&doc, src.as_bytes(), "S", &opts).is_err(), "strict unbound must fail");
        let opts = MayaSourceClipOptions { joint_map: Some(m), ..Default::default() };
        let partial = prepare_maya_source_motion(&doc, src.as_bytes(), "Partial", &opts).unwrap();
        assert_eq!(partial.unbound_joints, vec!["jb".to_string()]);

        let opts = MayaSourceClipOptions { joint_map: Some(BTreeMap::from([("ghost".into(), "ja".into())])), ..Default::default() };
        assert!(prepare_maya_source_motion(&doc, src.as_bytes(), "S", &opts).is_err());
        let opts = MayaSourceClipOptions { joint_map: Some(BTreeMap::new()), ..Default::default() };
        assert!(prepare_maya_source_motion(&doc, src.as_bytes(), "S", &opts).is_err());

        let mut doc_with = doc.clone();
        let first = prepare_maya_source_motion(&doc, src.as_bytes(), "Dup", &MayaSourceClipOptions::default()).unwrap();
        doc_with.add_clip(first.clip).unwrap();
        assert!(prepare_maya_source_motion(&doc_with, src.as_bytes(), "Dup", &MayaSourceClipOptions::default()).is_err());

        let snapshot = doc.to_json().unwrap();
        let json = prepare_maya_source_clip_json(&snapshot, src.as_bytes(), "FromJson", Some(r#"{"step":2}"#)).unwrap();
        assert!(json.contains("\"FromJson\""));
        assert!(prepare_maya_source_clip_json(&snapshot, src.as_bytes(), "FromJson", Some(r#"{"unknownOpt":1}"#)).is_err());
    }
}
