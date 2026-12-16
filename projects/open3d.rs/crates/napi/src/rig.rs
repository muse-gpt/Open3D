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
use media_rig::{Influence, JointId, Pose, Skeleton, Skin, solve_two_bone};
use media_types::Error;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::doc::Trs;

/// One joint as a host declares it; parents are named, not numbered.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct JointDeclaration {
    name: String,
    #[serde(default)]
    parent: Option<String>,
    head: Vec3,
    tail: Vec3,
    up: Vec3,
    /// Optional hinge; the range is in degrees about an axis in the joint's
    /// own rest space.
    #[serde(default)]
    hinge: Option<HingeDeclaration>,
}

/// The turn one joint is allowed about one axis.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HingeDeclaration {
    axis: Vec3,
    low: f32,
    high: f32,
}

/// One turn about an axis in the joint's own rest space.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RotationDeclaration {
    joint: String,
    axis: Vec3,
    degrees: f32,
}

/// Joints plus the pose to solve.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SkeletonDeclaration {
    joints: Vec<JointDeclaration>,
    #[serde(default)]
    rotations: Vec<RotationDeclaration>,
}

/// One vertex's link to a joint, named.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InfluenceDeclaration {
    joint: String,
    weight: f32,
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

/// Builds the skeleton and the pose a request declares.
fn evaluate(declaration: &SkeletonDeclaration) -> Result<(Skeleton, Pose, BTreeMap<String, JointId>), Error> {
    let mut skeleton = Skeleton::new();
    let mut ids = BTreeMap::new();
    for joint in &declaration.joints {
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
    let mut pose = Pose::rest(&skeleton);
    for rotation in &declaration.rotations {
        let id = *ids
            .get(&rotation.joint)
            .ok_or_else(|| Error::invalid_input(format!("rotation names the unknown joint `{}`", rotation.joint)))?;
        let turn = Quat::from_axis_angle(rotation.axis, rotation.degrees)
            .ok_or_else(|| Error::invalid_input(format!("rotation of `{}` has no axis", rotation.joint)))?;
        pose.rotate(id, turn)?;
    }
    Ok((skeleton, pose, ids))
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

/// Poses a declared skeleton and answers its joints' heads and tails.
pub fn pose(request: &str) -> Result<String, Error> {
    let declaration: PoseRequest = serde_json::from_str(request).map_err(|error| Error::invalid_input(format!("request: {error}")))?;
    let (skeleton, mut pose, _) = evaluate(&declaration.skeleton)?;
    let clamped = if declaration.clamp { pose.clamp(&skeleton) } else { Vec::new() };
    let world = skeleton.world(&pose)?;
    let ends = skeleton.endpoints(&world);
    let joints: Vec<Value> = skeleton
        .joints()
        .iter()
        .zip(&ends)
        .map(|(joint, end)| {
            json!({
                "name": joint.name,
                "head": end.head,
                "tail": end.tail,
                "length": joint.length(),
            })
        })
        .collect();
    let limited: Vec<&str> = clamped.iter().filter_map(|id| skeleton.joint(*id).map(|joint| joint.name.as_str())).collect();
    Ok(json!({ "joints": joints, "clamped": limited }).to_string())
}

/// Deforms positions with linear blend skinning under one declared pose.
pub fn deform(request: &str) -> Result<String, Error> {
    let request: DeformRequest =
        serde_json::from_str(request).map_err(|error| Error::invalid_input(format!("request: {error}")))?;
    let (skeleton, mut pose, ids) = evaluate(&request.skeleton)?;
    if request.clamp {
        pose.clamp(&skeleton);
    }
    let node = request.node.affine()?;
    let skin = Skin::bind(&skeleton, node)?;
    let mut influences = Vec::with_capacity(request.influences.len());
    for (index, links) in request.influences.iter().enumerate() {
        let mut resolved = Vec::with_capacity(links.len());
        for link in links {
            let joint = *ids
                .get(&link.joint)
                .ok_or_else(|| Error::invalid_input(format!("vertex {index} names the unknown joint `{}`", link.joint)))?;
            resolved.push(Influence { joint, weight: link.weight });
        }
        influences.push(resolved);
    }
    let world = skeleton.world(&pose)?;
    let moved = skin.deform(&request.positions, &influences, &world, &node)?;
    Ok(json!({ "positions": moved }).to_string())
}

/// Solves a two-bone chain and reports what it could not reach.
pub fn ik(request: &str) -> Result<String, Error> {
    let request: IkRequest = serde_json::from_str(request).map_err(|error| Error::invalid_input(format!("request: {error}")))?;
    let solution = solve_two_bone(request.head, request.joint, request.end, request.target, request.pole)?;
    Ok(json!({
        "elbow": solution.elbow,
        "effector": solution.effector,
        "reached": solution.reached,
        "residual": solution.residual,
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
}
