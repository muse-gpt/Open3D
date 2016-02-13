//! Binds a companion FBX action to the rig of its original FBX model.
use std::collections::BTreeMap;

use data_binary_fbx::{
    BuildMode, ImportedDocument, MemoryResolver,
    evaluate::{millimetre_basis, world_affines},
    motion,
};
use media_mesh::{ClipRecord, FbxJointBinding, FbxMotion};
use media_skeletal_animation::Skeleton;
use media_types::Error;

fn fail(detail: impl std::fmt::Display) -> Error {
    Error::invalid_input(format!("fbx clip: {detail}"))
}

fn normalize_names(nodes: &mut [motion::AnimatedNode]) -> Result<(), Error> {
    let mut names = std::collections::BTreeSet::new();
    for node in nodes {
        node.name = node.name.strip_prefix("Model::").unwrap_or(&node.name).trim().to_owned();
        if node.name.is_empty() || !names.insert(node.name.clone()) {
            return Err(fail(format!(
                "source has an empty or ambiguous node name {:?}",
                node.name
            )));
        }
    }
    Ok(())
}

fn load(bytes: &[u8]) -> Result<ImportedDocument, Error> {
    data_binary_fbx::import_fbx(bytes, &MemoryResolver::new(), BuildMode::Soft).map_err(Error::from)
}

/// Prepares one original FBX action for the editable rig of its source model.
/// The caller adds the result through the normal clip transaction. Model and
/// action object IDs are file-local; binding uses unique names and hierarchy.
pub fn prepare_fbx_clip(
    target: &str,
    model: &[u8],
    action: &[u8],
    name: &str,
    stack: Option<&str>,
) -> Result<ClipRecord, Error> {
    let mut document = open3d_document::decode_document(target)?;
    let model = load(model)?;
    let action = load(action)?;
    let basis = millimetre_basis(&model).ok_or_else(|| fail("unknown model axis or units"))?;
    let source_basis =
        millimetre_basis(&action).ok_or_else(|| fail("unknown action axis or units"))?;
    if basis != source_basis
        || model.axis.front_axis != action.axis.front_axis
        || model.axis.front_axis_sign != action.axis.front_axis_sign
    {
        return Err(fail("model and action use different axis or units"));
    }
    let rig = crate::fbx_skin::prepare(&model, basis, &world_affines(&model))?
        .ok_or_else(|| fail("model has no supported linear rig"))?;
    let target_rig = document
        .skeleton()
        .ok_or_else(|| fail("target has no skeleton"))?;
    if Skeleton::from_records(&rig.joints)? != *target_rig {
        return Err(fail("the supplied model does not match the target rig"));
    }
    if !rig.meshes.values().any(|mesh| {
        document.objects().iter().any(|object| {
            crate::fbx_skin::close(&object.transform, &mesh.placement)
                && document.weights(object.definition) == mesh.weights.as_slice()
        })
    }) {
        return Err(fail("target has no original mesh bind and weights"));
    }

    let mut stacks = action
        .animation_stacks
        .iter()
        .filter(|s| stack.is_none_or(|name| s.name == name));
    let chosen = stacks
        .next()
        .ok_or_else(|| fail("no matching source animation stack"))?;
    if stacks.next().is_some() {
        return Err(fail("select a unique source animation stack"));
    }
    if !action
        .animation_tracks
        .iter()
        .any(|track| track.stack_id == chosen.source_id && !track.times.is_empty())
    {
        return Err(fail("the source stack has no keyed channels"));
    }
    let interval = chosen
        .interval
        .ok_or_else(|| fail("source stack has no authored time range"))?;
    let fps = action
        .frames_per_second
        .ok_or_else(|| fail("unknown source frame rate"))?;
    let mut nodes = motion::compile(&action, Some(chosen.source_id)).map_err(Error::from)?;
    normalize_names(&mut nodes)?;
    let names: BTreeMap<_, _> = nodes.iter().enumerate().map(|(i, node)| (node.name.as_str(), i)).collect();
    let mut bind_nodes = motion::compile(&model, None).map_err(Error::from)?;
    normalize_names(&mut bind_nodes)?;
    let bind_names: BTreeMap<_, _> = bind_nodes.iter().enumerate().map(|(i, node)| (node.name.as_str(), i)).collect();
    let bind_world = motion::world(&bind_nodes, 0.0).map_err(Error::from)?;
    let rest = target_rig.rest_world()?;
    let mut bindings = Vec::with_capacity(rig.joints.len());
    for ((joint, source), rest) in rig.joints.iter().zip(&rig.joint_sources).zip(rest) {
        let body_node = *bind_names.get(joint.name.as_str()).ok_or_else(|| {
            fail(format!(
                "model has no unique original name for {:?}",
                joint.name
            ))
        })?;
        let node = names.get(joint.name.as_str()).copied();
        if node.is_none()
            && !(source.bind.is_none()
                && joint.parent.is_none()
                && model.models.iter().any(|item| {
                    item.source_id == source.id && item.class == data_binary_fbx::ModelClass::Null
                })
                && !bind_nodes
                    .iter()
                    .any(|child| child.parent == Some(body_node)))
        {
            return Err(fail(format!("action is missing joint {:?}", joint.name)));
        }
        if node.is_some_and(|index| {
            nodes[index].parent.map(|i| nodes[i].name.as_str()) != joint.parent.as_deref()
        }) || bind_nodes[body_node].id != source.id
        {
            return Err(fail(format!(
                "action or original hierarchy is incompatible at {:?}",
                joint.name
            )));
        }
        let bind = source.bind.unwrap_or(bind_world[body_node]);
        let inverse_bind = bind
            .inverse()
            .ok_or_else(|| fail(format!("singular model bind at {:?}", joint.name)))?;
        bindings.push(FbxJointBinding {
            joint: joint.name.clone(),
            node,
            inverse_bind,
            parent: joint.parent.clone(),
            rest,
        });
    }
    // Do not silently lose animation on an unbound placement or an extra branch.
    let bound: std::collections::BTreeSet<_> =
        bindings.iter().filter_map(|link| link.node).collect();
    let outside: Vec<_> = nodes
        .iter()
        .enumerate()
        .filter(|(i, node)| {
            !bound.contains(i) && node.channels.iter().flatten().any(Option::is_some)
        })
        .map(|(_, node)| node.name.as_str())
        .collect();
    if !outside.is_empty() {
        return Err(fail(format!(
            "source animation includes channels outside the target rig: {outside:?}"
        )));
    }
    let motion = FbxMotion {
        version: 1,
        source_fps: fps,
        interval,
        basis,
        nodes,
        bindings,
    };
    let clip = ClipRecord {
        name: name.trim().into(),
        length: motion.frame_extent()?,
        fbx_motion: Some(motion),
        vmd_motion: None,
        timed_motion: None,
        binary_expression: false,
        expression_overrides: None,
        material_poses: Vec::new(),
        window: None,
        loop_mode: Default::default(),
        tracks: vec![],
        translations: vec![],
        morphs: vec![],
        objects: vec![],
    };
    document.add_clip(clip.clone())?;
    document.evaluate_clip(&clip.name, 0.0)?;
    document.evaluate_clip(&clip.name, clip.length as f32)?;
    Ok(clip)
}
