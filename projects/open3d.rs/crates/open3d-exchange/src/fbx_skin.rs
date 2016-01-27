//! Projects FBX bind data onto the editable, linear Open3D rig.

use std::collections::{BTreeMap, BTreeSet};

use data_binary_fbx::{ImportedDocument, MeshRecord, ModelClass, ModelRecord};
use data_binary_fbx::evaluate::affine_from_column_major;
use geometry::{Affine3, add3, cross3, normalize3, sub3, dot3};
use media_mesh::{Influence, WeightedVertex, VertexId, MAX_INFLUENCES};
use media_skeletal_animation::JointRecord;
use media_types::Error;

pub(crate) struct Rig {
    pub joints: Vec<JointRecord>,
    pub joint_sources: Vec<JointSource>,
    pub meshes: BTreeMap<i64, BoundMesh>,
    pub helper_count: usize,
}

pub(crate) struct JointSource {
    pub id: i64,
    pub bind: Option<Affine3>,
}

pub(crate) struct BoundMesh {
    pub model: i64,
    pub placement: Affine3,
    pub weights: Vec<WeightedVertex>,
}

fn fail(detail: impl std::fmt::Display) -> Error {
    Error::unsupported(format!("fbx: {detail}"))
}

pub(crate) fn close(a: &Affine3, b: &Affine3) -> bool {
    let near = |a: f32, b: f32| (a-b).abs() <= 2e-5 * (1.0 + a.abs().max(b.abs()));
    a.basis().into_iter().chain([a.t]).flatten().zip(b.basis().into_iter().chain([b.t]).flatten()).all(|(a,b)| near(a,b))
}

fn matrix(source: Option<&[f64; 16]>) -> Option<Affine3> {
    let source = source?;
    if !source.iter().all(|v| v.is_finite() && v.abs() <= f64::from(f32::MAX)) ||
        [3,7,11].iter().any(|&i| source[i].abs() > 1e-8) || (source[15]-1.0).abs() > 1e-8 { return None; }
    affine_from_column_major(source)
}

fn ancestors(model: i64, map: &BTreeMap<i64, &ModelRecord>, out: &mut BTreeSet<i64>) -> Result<(), Error> {
    let mut id = model;
    while id != -1 && out.insert(id) {
        id = map.get(&id).ok_or_else(|| fail(format!("missing bone or parent {id}")))?.parent_model;
    }
    Ok(())
}

pub(crate) fn prepare(imported: &ImportedDocument, basis: Affine3, world: &BTreeMap<i64, Affine3>) -> Result<Option<Rig>, Error> {
    if imported.skins.is_empty() && imported.clusters.is_empty() { return Ok(None); }
    let models: BTreeMap<_,_> = imported.models.iter().map(|m| (m.source_id,m)).collect();
    let mut needed = BTreeSet::new();
    let mut links = BTreeMap::new();
    let mut bind_meshes = BTreeMap::new();
    let mut used_clusters = BTreeSet::new();
    for skin in &imported.skins {
        let geometry_id = skin.geometry_id;
        let mesh = imported.meshes.iter().find(|mesh| mesh.source_id == geometry_id).ok_or_else(|| fail(format!("skin {} has no geometry", skin.source_id)))?;
        let mut placements = imported.connections.iter().filter(|edge| edge.link_type == "OO" && edge.source == geometry_id && models.contains_key(&edge.destination));
        let model = placements.next().ok_or_else(|| fail(format!("skin {} has no mesh node", skin.source_id)))?.destination;
        if placements.next().is_some() || bind_meshes.contains_key(&geometry_id) { return Err(fail("shared geometry or multiple deformers on a skinned mesh")); }
        let source_model = models[&model];
        if source_model.geometric_translation.is_some_and(|v| v != [0.;3]) || source_model.geometric_rotation.is_some_and(|v| v != [0.;3]) || source_model.geometric_scaling.is_some_and(|v| v != [1.;3]) {
            return Err(fail("non-identity geometric offset on a skinned mesh"));
        }
        match skin.skinning_type.as_deref() {
            None | Some("Linear" | "Rigid") => (),
            Some("Blend") if skin.blend_linear_only => (),
            Some(kind) => return Err(fail(format!("skinning mode {kind} is not linear"))),
        }
        let mut matrices = Vec::new();
        for id in &skin.cluster_ids {
            let cluster = imported.clusters.iter().find(|cluster| cluster.source_id == *id && cluster.geometry_id == geometry_id)
                .ok_or_else(|| fail(format!("missing skin cluster {id}")))?;
            if !used_clusters.insert(*id) {
                return Err(fail(format!("duplicate cluster {id}")));
            }
            // Empty clusters do not deform anything. Their limb nodes stay in
            // the rig, but their matrices cannot choose the mesh bind convention.
            if cluster.weights.iter().all(|(_, weight)| *weight == 0.0) { continue; }
            // Total1 is the producer spelling of TotalOne. The per-vertex
            // validation below requires unit sums, so no residual base term is lost.
            if cluster.has_associate_model || !matches!(cluster.link_mode.as_deref(), None | Some("Normalize" | "TotalOne" | "Total1")) {
                return Err(fail(format!("unsupported active cluster {id}")));
            }
            let link = matrix(cluster.transform_link.as_ref()).ok_or_else(|| fail(format!("invalid TransformLink on cluster {id}")))?;
            let transform = matrix(cluster.transform.as_ref()).ok_or_else(|| fail(format!("invalid Transform on cluster {id}")))?;
            if links.insert(cluster.bone_id, link).is_some_and(|old| !close(&old, &link)) { return Err(fail(format!("inconsistent joint bind matrices for {}", cluster.bone_id))); }
            ancestors(cluster.bone_id, &models, &mut needed)?;
            matrices.push((transform, link.then(&transform), cluster));
        }
        let first = matrices.first().ok_or_else(|| fail("skin has no clusters"))?;
        let pose = imported.bind_pose.get(&model).map(|m| matrix(Some(m)).ok_or_else(|| fail("invalid mesh BindPose matrix"))).transpose()?;
        // Some producers store mesh-world Transform, others store the mesh's
        // bind transform relative to the link. Match one convention across
        // every cluster, using the independent BindPose when present.
        let placement = if matrices.iter().all(|(raw, _, _)| close(raw, pose.as_ref().unwrap_or(&first.0))) {
            pose.unwrap_or(first.0)
        } else if matrices.iter().all(|(_, linked, _)| close(linked, pose.as_ref().unwrap_or(&first.1))) {
            pose.unwrap_or(first.1)
        } else { return Err(fail(format!("skin {} has inconsistent mesh bind matrices", skin.source_id))); };
        bind_meshes.insert(geometry_id, (mesh, model, basis.then(&placement), matrices));
    }
    if used_clusters.len() != imported.clusters.len() { return Err(fail("unbound skin clusters")); }
    for source in imported.models.iter().filter(|model| matches!(model.class, ModelClass::LimbNode | ModelClass::Bone)) {
        ancestors(source.source_id, &models, &mut needed)?;
    }
    // Attachment and control markers have no skin weights, but their animated
    // transforms belong to the rig. Ignore disconnected empty root placeholders.
    for source in imported.models.iter().filter(|source| source.class == ModelClass::Null) {
        let attached = source.parent_model != -1 || imported.connections.iter().any(|edge|
            edge.link_type == "OO" && (edge.source == source.source_id && edge.destination > 0
                || edge.destination == source.source_id && !models.contains_key(&edge.source)));
        if attached { ancestors(source.source_id, &models, &mut needed)?; }
    }

    let mut children: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
    for &id in &needed { children.entry(models[&id].parent_model).or_default().push(id); }
    let mut order = children.remove(&-1).unwrap_or_default();
    let mut cursor = 0;
    while cursor < order.len() {
        if let Some(kids) = children.remove(&order[cursor]) { order.extend(kids); }
        cursor += 1;
    }
    if order.len() != needed.len() { return Err(fail("unreachable joint hierarchy")); }
    // For supported source hierarchies this also puts unweighted attachment
    // origins at their true pivoted rest position, so an affine clip can carry
    // those origins with no offset from the editable rest skeleton.
    let exact_world = data_binary_fbx::motion::compile(imported, None).ok().and_then(|nodes| {
        let solved = data_binary_fbx::motion::world(&nodes, 0.0).ok()?;
        Some(nodes.into_iter().map(|node| node.id).zip(solved).collect::<BTreeMap<_, _>>())
    });
    let mut names: BTreeMap<i64, String> = BTreeMap::new();
    let mut taken = BTreeSet::new();
    let mut remap = BTreeMap::new();
    let mut joints = Vec::new();
    let mut joint_sources = Vec::new();
    let mut helper_count = 0;
    for id in order {
        let source = models[&id];
        let base = source.name.strip_prefix("Model::").unwrap_or(&source.name).trim();
        let mut name = base.to_owned();
        if name.is_empty() || !taken.insert(name.clone()) {
            name = format!("{base} [FBX {id}]");
            while !taken.insert(name.clone()) { name.push('_'); }
        }
        let authored = imported.bind_pose.get(&id).map(|m| matrix(Some(m)).ok_or_else(|| fail(format!("invalid joint BindPose {id}")))).transpose()?;
        if let (Some(authored), Some(link)) = (authored, links.get(&id)) {
            if !close(&authored, link) { return Err(fail(format!("BindPose and TransformLink disagree on joint {id}"))); }
        }
        let bind = links.get(&id).copied().or(authored);
        joint_sources.push(JointSource { id, bind });
        let space = if let Some(frame) = bind { frame } else {
            if let Some(frame) = exact_world.as_ref().and_then(|world| world.get(&id)) {
                *frame
            } else {
                helper_count += 1;
                world[&id]
            }
        };
        let frame = basis.then(&space);
        let axis = normalize3(frame.m.y).ok_or_else(|| fail(format!("invalid joint Y axis {id}")))?;
        let up = normalize3(cross3(frame.m.x, axis)).ok_or_else(|| fail(format!("invalid joint X axis {id}")))?;
        // Open3D author controls use a right-handed orthogonal basis; bind
        // reflection/scale cancels in world pose deltas. Never interpret an
        // imported Euler track in this basis without explicit conversion.
        let tail = add3(frame.t, axis);
        if dot3(sub3(tail, frame.t), axis) < 0.5 { return Err(fail(format!("joint {id} exceeds editable coordinate precision"))); }
        let parent = names.get(&source.parent_model).cloned();
        names.insert(id, name.clone());
        remap.insert(id, joints.len() as u32);
        joints.push(JointRecord { name, parent, head: frame.t, tail, up, role: if links.contains_key(&id) { Default::default() } else { media_skeletal_animation::JointRole::Helper }, hinge: None });
    }

    let mut meshes = BTreeMap::new();
    for (id, (mesh, model, placement, matrices)) in bind_meshes {
        let weights = weights(mesh, matrices.into_iter().map(|(_,_,cluster)| (remap[&cluster.bone_id], cluster)))?;
        meshes.insert(id, BoundMesh { model, placement, weights });
    }
    Ok(Some(Rig { joints, joint_sources, meshes, helper_count }))
}

fn weights<'a>(mesh: &MeshRecord, clusters: impl Iterator<Item=(u32, &'a data_binary_fbx::ClusterRecord)>) -> Result<Vec<WeightedVertex>, Error> {
    let mut rows = vec![BTreeMap::<u32,f64>::new(); mesh.vertices.len()];
    for (joint, cluster) in clusters {
        for &(vertex, weight) in &cluster.weights {
            if weight == 0.0 { continue; }
            let entry = rows.get_mut(vertex as usize).ok_or_else(|| fail(format!("invalid skin index {vertex}")))?;
            if !weight.is_finite() || !(0.0..=1.0).contains(&weight) || entry.insert(joint,weight).is_some() { return Err(fail(format!("invalid or duplicate weight at vertex {vertex}"))); }
        }
    }
    rows.into_iter().enumerate().map(|(vertex, row)| {
        let sum: f64 = row.values().sum();
        if row.len() > MAX_INFLUENCES || (sum - 1.0).abs() > 1e-3 { return Err(fail(format!("vertex {vertex} has {} skin influences with total {sum}", row.len()))); }
        Ok(WeightedVertex { vertex: VertexId(vertex as u32), influences: row.into_iter().map(|(joint, weight)| Influence { joint, weight: (weight / sum) as f32 }).collect() })
    }).collect()
}

