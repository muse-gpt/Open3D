//! Thin Open3D projection over the neutral `data-text-collada` parser.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use data_text_collada::{
    ColladaDocument, ControllerKind, Geometry, MaterialBinding, Mat4Row, NodeInstance, SceneNode, SkinController, UpAxis, mat4_apply_point, mat4_inverse,
    mat4_mul, parse_collada,
};
use geometry::Affine3;
use media_mesh::{CornerNormal, CornerUv, ImportReport, Influence, MaterialAlphaMode, Mesh, MeshDocument, Morph, TextureUsage, VertexId, VertexOffset, WeightedVertex};
use media_skeletal_animation::{JointRecord, JointRole};
use media_types::Error;

use crate::common::{color_hex, fs_map};

const IDENTITY: Mat4Row = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

/// Imports a COLLADA `.dae` document into an editable `MeshDocument`.
///
/// Source `<up_axis>` maps into Open3D's right-handed Y-up frame and `<unit meter>`
/// converts source units to millimetres. Skin bind authority is
/// `inverse(INV_BIND_MATRIX)`, vertex weights are truncated to four positive
/// influences and renormalized to sum to one, and `<morph>` targets become named
/// definition morphs (`delta = target - base`). Source `<library_animations>`
/// curves are not evaluated and are reported in `warnings`.
pub fn import_collada_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let parsed = parse_collada(bytes)?;
    let mut document = MeshDocument::new();
    let mut report = ImportReport::default();
    report.warnings.extend(parsed.warnings.iter().cloned());
    if parsed.animations_count > 0 {
        report.warnings.push(format!(
            "collada: {} <animation> elements in <library_animations> are not evaluated by the mesh/skin importer",
            parsed.animations_count
        ));
    }

    let c_mat = basis_matrix(parsed.up_axis, parsed.unit_meter * 1000.0);
    let c_inv = mat4_inverse(&c_mat).ok_or_else(|| Error::invalid_input("collada: axis/unit basis is singular"))?;
    let nodes_world = node_world_matrices(&parsed);

    let sid_to_node = first_node_map(&parsed, |n| n.sid.as_deref());
    let id_to_node = first_node_map(&parsed, |n| n.id.as_deref());
    let name_to_node = first_node_map(&parsed, |n| n.name.as_deref());
    let find_joint_node = |token: &str| -> Option<usize> {
        sid_to_node
            .get(token)
            .or_else(|| id_to_node.get(token))
            .or_else(|| name_to_node.get(token))
            .copied()
    };

    let mut referenced_urls: Vec<String> = Vec::new();
    let mut seen_urls = BTreeSet::new();
    for node in &parsed.nodes {
        for instance in &node.instances {
            if let NodeInstance::Controller { url, .. } = instance {
                if seen_urls.insert(url.clone()) {
                    referenced_urls.push(url.clone());
                }
            }
        }
    }

    // Build the document-wide skeleton from the union of all skin joints so that
    // multiple skinned meshes on one rig share joint indices.
    let mut entries: Vec<SkeletonEntry> = Vec::new();
    let mut node_joint_index: BTreeMap<usize, usize> = BTreeMap::new();
    let mut token_joint_index: BTreeMap<String, usize> = BTreeMap::new();
    let mut node_bind_world: BTreeMap<usize, Mat4Row> = BTreeMap::new();

    for url in &referenced_urls {
        let Some(skin) = referenced_skin(&parsed, url) else { continue };
        for (joint_index, token) in skin.joints.iter().enumerate() {
            let ib = skin.inverse_bind_matrices.get(joint_index).copied().unwrap_or(IDENTITY);
            let r_mm = match mat4_inverse(&ib) {
                Some(inv_ib) => mat4_mul(&c_mat, &mat4_mul(&inv_ib, &c_inv)),
                None => {
                    if strict {
                        return Err(Error::invalid_input(format!("collada: INV_BIND_MATRIX for joint `{token}` is singular")));
                    }
                    report.warnings.push(format!("collada: singular INV_BIND_MATRIX for joint `{token}`, identity bind used"));
                    c_mat
                }
            };
            if let Some(node_index) = find_joint_node(token) {
                if let Some(prev) = node_bind_world.get(&node_index) {
                    if max_mat_diff(prev, &r_mm) > 1e-3 {
                        report.warnings.push(format!(
                            "collada: joint `{token}` has differing INV_BIND_MATRIX across skins; first bind matrix kept"
                        ));
                    }
                } else {
                    node_bind_world.insert(node_index, r_mm);
                    let entry_index = entries.len();
                    node_joint_index.insert(node_index, entry_index);
                    let used_names: BTreeSet<String> = entries.iter().map(|e| e.name.clone()).collect();
                    entries.push(SkeletonEntry {
                        name: unique_joint_name(&parsed.nodes[node_index], &used_names),
                        node_index: Some(node_index),
                        bind_world_mm: r_mm,
                        weighted: false,
                    });
                }
            } else {
                let key = format!("token:{token}");
                if !token_joint_index.contains_key(&key) {
                    if strict {
                        return Err(Error::invalid_input(format!("collada: JOINT `{token}` is not declared in <visual_scene>")));
                    }
                    report.warnings.push(format!("collada: JOINT `{token}` has no matching <node> sid/id/name; placed as root joint"));
                    let entry_index = entries.len();
                    token_joint_index.insert(key, entry_index);
                    let used_names: BTreeSet<String> = entries.iter().map(|e| e.name.clone()).collect();
                    entries.push(SkeletonEntry {
                        name: dedupe_name(&sanitize_name(token), &used_names),
                        node_index: None,
                        bind_world_mm: r_mm,
                        weighted: false,
                    });
                }
            }
        }
    }

    for url in &referenced_urls {
        if let Some(skin) = referenced_skin(&parsed, url) {
            for per_vertex in &skin.vertex_weights {
                for (joint_index, weight) in per_vertex {
                    if *weight <= 0.0 {
                        continue;
                    }
                    let Some(token) = skin.joints.get(*joint_index) else { continue };
                    if let Some(node_index) = find_joint_node(token) {
                        if let Some(&idx) = node_joint_index.get(&node_index) {
                            entries[idx].weighted = true;
                        }
                    } else if let Some(&idx) = token_joint_index.get(&format!("token:{token}")) {
                        entries[idx].weighted = true;
                    }
                }
            }
        }
    }

    if !entries.is_empty() {
        let records: Vec<JointRecord> = entries
            .iter()
            .enumerate()
            .map(|(idx, entry)| {
                let parent = entry.node_index.and_then(|node_index| {
                    let mut cursor = parsed.nodes[node_index].parent;
                    while let Some(parent_node) = cursor {
                        if let Some(&parent_entry_idx) = node_joint_index.get(&parent_node) {
                            if parent_entry_idx < idx {
                                return Some(entries[parent_entry_idx].name.clone());
                            }
                        }
                        cursor = parsed.nodes[parent_node].parent;
                    }
                    None
                });
                joint_record(&entry.name, parent, &entry.bind_world_mm, if entry.weighted { JointRole::Deform } else { JointRole::Helper })
            })
            .collect();
        document.set_skeleton(&records)?;
        report.joints = records.len();
    }

    let mut material_slots: BTreeMap<String, u16> = BTreeMap::new();
    let mut resource_map: Option<BTreeMap<String, Vec<u8>>> = None;
    let mut used_object_names: BTreeSet<String> = BTreeSet::new();
    let mut used_definition_names: BTreeSet<String> = BTreeSet::new();

    for (node_index, node) in parsed.nodes.iter().enumerate() {
        for instance in &node.instances {
            match instance {
                NodeInstance::Geometry { url, materials } => {
                    let Some(geometry) = parsed.geometry(url) else {
                        if strict {
                            return Err(Error::invalid_input(format!("collada: <instance_geometry url=\"#{url}\"> has no geometry")));
                        }
                        report.warnings.push(format!("collada: geometry `{url}` was not found and skipped"));
                        continue;
                    };
                    let label = node_label(node, node_index);
                    let def_name = dedupe_name(&label, &used_definition_names);
                    used_definition_names.insert(def_name.clone());
                    let obj_name = dedupe_name(&label, &used_object_names);
                    used_object_names.insert(obj_name.clone());
                    let m_total = mat4_mul(&c_mat, &nodes_world[node_index]);
                    build_and_place(
                        &parsed,
                        geometry,
                        materials,
                        m_total,
                        None,
                        &[],
                        &def_name,
                        &obj_name,
                        &mut document,
                        &mut report,
                        &mut material_slots,
                        &mut resource_map,
                        resources,
                        root,
                        strict,
                    )?;
                }
                NodeInstance::Controller { url, materials, .. } => {
                    let Some(controller) = parsed.controller(url) else {
                        if strict {
                            return Err(Error::invalid_input(format!("collada: <instance_controller url=\"#{url}\"> has no controller")));
                        }
                        report.warnings.push(format!("collada: controller `{url}` was not found and skipped"));
                        continue;
                    };
                    let label = node_label(node, node_index);
                    let def_name = dedupe_name(&label, &used_definition_names);
                    used_definition_names.insert(def_name.clone());
                    let obj_name = dedupe_name(&label, &used_object_names);
                    used_object_names.insert(obj_name.clone());
                    match &controller.kind {
                        ControllerKind::Skin(_) => {
                            let (skin, base_geometry_id, chain_morph) = resolve_skin_chain(&parsed, url);
                            let Some(skin) = skin else {
                                if strict {
                                    return Err(Error::invalid_input(format!("collada: skin chain for `{url}` did not reach a <skin>")));
                                }
                                report.warnings.push(format!("collada: skin chain for `{url}` did not reach a <skin>"));
                                continue;
                            };
                            let Some(base_geometry_id) = base_geometry_id else {
                                if strict {
                                    return Err(Error::invalid_input(format!("collada: skin `{url}` source geometry was not found")));
                                }
                                report.warnings.push(format!("collada: skin `{url}` source geometry was not found"));
                                continue;
                            };
                            let Some(geometry) = parsed.geometry(&base_geometry_id) else {
                                if strict {
                                    return Err(Error::invalid_input(format!("collada: skin `{url}` base geometry `{base_geometry_id}` was not found")));
                                }
                                report.warnings.push(format!("collada: skin `{url}` base geometry `{base_geometry_id}` was not found"));
                                continue;
                            };
                            if max_mat_diff(&nodes_world[node_index], &IDENTITY) > 1e-4 {
                                report.warnings.push(format!(
                                    "collada: instance node `{label}` of skin `{url}` has a non-identity world transform that is not applied to linear-blend skinning"
                                ));
                            }
                            let l_local = mat4_mul(&c_mat, &skin.bind_shape_matrix);
                            let mut morph_refs: Vec<&data_text_collada::MorphController> = Vec::new();
                            if let Some(in_chain) = chain_morph {
                                morph_refs.push(in_chain);
                            }
                            // ColladaMaya exports <morph> and <skin> as parallel sibling
                            // controllers on the same base geometry; pick both up.
                            for candidate in &parsed.controllers {
                                if let ControllerKind::Morph(mc) = &candidate.kind {
                                    if mc.source == geometry.id && !morph_refs.iter().any(|existing| std::ptr::eq(*existing, mc)) {
                                        morph_refs.push(mc);
                                    }
                                }
                            }
                            let skin_to_global = map_skin_joints_to_global(skin, &parsed, &node_joint_index, &token_joint_index);
                            let context = SkinContext { skin, skin_to_global: &skin_to_global };
                            build_and_place(
                                &parsed,
                                geometry,
                                materials,
                                l_local,
                                Some(&context),
                                &morph_refs,
                                &def_name,
                                &obj_name,
                                &mut document,
                                &mut report,
                                &mut material_slots,
                                &mut resource_map,
                                resources,
                                root,
                                strict,
                            )?;
                        }
                        ControllerKind::Morph(mc) => {
                            let Some(geometry) = parsed.geometry(&mc.source) else {
                                if strict {
                                    return Err(Error::invalid_input(format!("collada: morph `{url}` source geometry `{}` was not found", mc.source)));
                                }
                                report.warnings.push(format!("collada: morph `{url}` source geometry `{}` was not found", mc.source));
                                continue;
                            };
                            let m_total = mat4_mul(&c_mat, &nodes_world[node_index]);
                            build_and_place(
                                &parsed,
                                geometry,
                                materials,
                                m_total,
                                None,
                                &[mc],
                                &def_name,
                                &obj_name,
                                &mut document,
                                &mut report,
                                &mut material_slots,
                                &mut resource_map,
                                resources,
                                root,
                                strict,
                            )?;
                        }
                    }
                }
            }
        }
    }

    if document.objects().is_empty() {
        return Err(Error::invalid_input("collada: scene has no importable mesh geometry or controller instances"));
    }

    report.definitions = document.definitions().len();
    report.objects = document.objects().len();
    report.materials = document.materials().len();
    report.textures = document.textures().len();
    report.vertices = document.definitions().iter().map(|d| d.mesh.vertices().count()).sum();
    report.faces = document.definitions().iter().map(|d| d.mesh.face_count()).sum();
    Ok((document, report))
}

struct SkeletonEntry {
    name: String,
    node_index: Option<usize>,
    bind_world_mm: Mat4Row,
    weighted: bool,
}

struct SkinContext<'a> {
    skin: &'a SkinController,
    skin_to_global: &'a [Option<u32>],
}

#[allow(clippy::too_many_arguments)]
fn build_and_place(
    parsed: &ColladaDocument,
    geometry: &Geometry,
    materials: &[MaterialBinding],
    position_matrix: Mat4Row,
    skin_context: Option<&SkinContext<'_>>,
    morphs: &[&data_text_collada::MorphController],
    def_name: &str,
    obj_name: &str,
    document: &mut MeshDocument,
    report: &mut ImportReport,
    material_slots: &mut BTreeMap<String, u16>,
    resource_map: &mut Option<BTreeMap<String, Vec<u8>>>,
    resources: &BTreeMap<String, Vec<u8>>,
    root: Option<&Path>,
    strict: bool,
) -> Result<(), Error> {
    let mut mesh = Mesh::new();
    let mut used_src_positions: BTreeSet<usize> = BTreeSet::new();
    for polygon in &geometry.polygons {
        for corner in &polygon.corners {
            if corner.position < geometry.positions.len() {
                used_src_positions.insert(corner.position);
            }
        }
    }
    if used_src_positions.is_empty() {
        if strict {
            return Err(Error::invalid_input(format!("collada: geometry `{}` has no referenced positions", geometry.id)));
        }
        report.warnings.push(format!("collada: geometry `{}` has no referenced positions and was skipped", geometry.id));
        return Ok(());
    }

    let inv_pos = mat4_inverse(&position_matrix).ok_or_else(|| Error::invalid_input(format!("collada: position matrix for `{}` is singular", geometry.id)))?;
    let winding_flip = linear_det(&position_matrix) < 0.0;

    let mut local_ids: BTreeMap<usize, VertexId> = BTreeMap::new();
    let mut weights: Vec<WeightedVertex> = Vec::with_capacity(used_src_positions.len());
    let mut truncated_vertices = 0usize;
    let mut dropped_mass_total = 0.0f64;
    let mut raw_mass_total = 0.0f64;
    let mut unweighted_vertices = 0usize;

    for &src_index in &used_src_positions {
        let vertex = mesh.add_vertex(to_f32_3(mat4_apply_point(&position_matrix, geometry.positions[src_index])));
        local_ids.insert(src_index, vertex);
        if let Some(context) = skin_context {
            let mut by_joint: BTreeMap<u32, f64> = BTreeMap::new();
            let mut raw_sum = 0.0f64;
            if let Some(pairs) = context.skin.vertex_weights.get(src_index) {
                for (joint_idx, weight) in pairs {
                    if *weight <= 0.0 || !weight.is_finite() {
                        continue;
                    }
                    if let Some(Some(global)) = context.skin_to_global.get(*joint_idx) {
                        *by_joint.entry(*global).or_insert(0.0) += *weight;
                        raw_sum += *weight;
                    }
                }
            }
            raw_mass_total += raw_sum;
            let fallback = context.skin_to_global.iter().flatten().next().copied().unwrap_or(0);
            if by_joint.is_empty() {
                unweighted_vertices += 1;
                weights.push(WeightedVertex { vertex, influences: vec![Influence { joint: fallback, weight: 1.0 }] });
                continue;
            }
            let mut ranked: Vec<(u32, f64)> = by_joint.into_iter().collect();
            ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.0.cmp(&b.0)));
            if ranked.len() > 4 {
                truncated_vertices += 1;
                dropped_mass_total += ranked[4..].iter().map(|(_, w)| *w).sum::<f64>();
                ranked.truncate(4);
            }
            let kept_sum: f32 = ranked.iter().map(|(_, w)| *w as f32).sum();
            if kept_sum <= 0.0 || !kept_sum.is_finite() {
                unweighted_vertices += 1;
                weights.push(WeightedVertex { vertex, influences: vec![Influence { joint: fallback, weight: 1.0 }] });
                continue;
            }
            let mut influences: Vec<Influence> = ranked.iter().map(|(j, w)| Influence { joint: *j, weight: *w as f32 / kept_sum }).collect();
            let sum_now: f32 = influences.iter().map(|i| i.weight).sum();
            if let Some(first) = influences.first_mut() {
                first.weight = (first.weight + (1.0 - sum_now)).max(f32::MIN_POSITIVE);
            }
            weights.push(WeightedVertex { vertex, influences });
        }
    }

    let mut uv_samples: Vec<CornerUv> = Vec::new();
    let mut normal_samples: Vec<CornerNormal> = Vec::new();
    let mut unbound_polygons = 0usize;
    let mut skipped_faces = 0usize;

    for polygon in &geometry.polygons {
        if polygon.corners.len() < 3 || polygon.corners.iter().any(|c| c.position >= geometry.positions.len()) {
            skipped_faces += 1;
            continue;
        }
        let binding = find_binding(materials, polygon.material_symbol.as_deref());
        if binding.is_none() {
            unbound_polygons += 1;
        }
        let slot = resolve_material_slot(parsed, binding, material_slots, document, report, resource_map, resources, root)?;
        let uv_set = choose_uv_set(binding, parsed);
        for k in 1..(polygon.corners.len() - 1) {
            let indices = if winding_flip { [0usize, k + 1, k] } else { [0usize, k, k + 1] };
            let ids = [
                local_ids[&polygon.corners[indices[0]].position],
                local_ids[&polygon.corners[indices[1]].position],
                local_ids[&polygon.corners[indices[2]].position],
            ];
            if ids[0] == ids[1] || ids[1] == ids[2] || ids[0] == ids[2] {
                skipped_faces += 1;
                continue;
            }
            let face = mesh.add_face(&ids)?;
            mesh.set_material(face, slot)?;
            for (corner_slot, &orig_idx) in indices.iter().enumerate() {
                let corner = &polygon.corners[orig_idx];
                if let Some(uv) = corner.uv_sets.get(&uv_set) {
                    if uv.iter().all(|v| v.is_finite()) {
                        uv_samples.push(CornerUv { face, corner: corner_slot as u32, uv: [uv[0] as f32, uv[1] as f32] });
                    }
                }
                if let Some(n) = corner.normal {
                    normal_samples.push(CornerNormal { face, corner: corner_slot as u32, normal: transform_normal(&inv_pos, n) });
                }
            }
        }
    }

    report.uv_corners += uv_samples.len();
    mesh.set_corner_uvs(&uv_samples)?;
    mesh.set_corner_normals(&normal_samples)?;

    let definition = document.add_definition(def_name, mesh)?;
    document.add_object(obj_name, definition, Affine3::IDENTITY)?;
    if skin_context.is_some() {
        document.set_weights(definition, weights)?;
    }
    if truncated_vertices > 0 || unweighted_vertices > 0 {
        let loss_ratio = if raw_mass_total > 0.0 { dropped_mass_total / raw_mass_total } else { 0.0 };
        report.warnings.push(format!(
            "collada: skin on `{}` truncated {truncated_vertices} vertices to 4 influences (dropped weight mass {:.6}, {:.4}% of raw mass); {unweighted_vertices} unweighted vertices bound to first joint",
            geometry.id, dropped_mass_total, loss_ratio * 100.0
        ));
    }
    if unbound_polygons > 0 {
        report.warnings.push(format!(
            "collada: {unbound_polygons} polygons of `{}` had no matching material binding; fallback material used",
            geometry.id
        ));
    }
    if skipped_faces > 0 {
        report.warnings.push(format!("collada: skipped {skipped_faces} degenerate faces on `{}`", geometry.id));
    }

    let mut morph_names: BTreeSet<String> = BTreeSet::new();
    for morph_controller in morphs {
        for (target_index, target) in morph_controller.targets.iter().enumerate() {
            let Some(target_geometry) = parsed.geometry(&target.geometry) else {
                report.warnings.push(format!("collada: morph target `{}` is missing and was skipped", target.geometry));
                continue;
            };
            if target_geometry.positions.len() != geometry.positions.len() {
                report.warnings.push(format!(
                    "collada: morph target `{}` has {} positions vs base `{}` {}; skipped",
                    target.geometry,
                    target_geometry.positions.len(),
                    geometry.id,
                    geometry.positions.len()
                ));
                continue;
            }
            let base_label = target_geometry.name.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| {
                if morph_controller.targets.len() > 1 { format!("{}_{}", target_geometry.id, target_index + 1) } else { target_geometry.id.clone() }
            });
            let morph_name = dedupe_name(&base_label, &morph_names);
            morph_names.insert(morph_name.clone());
            let default_weight = if target.weight.is_finite() { target.weight as f32 } else { 0.0 };
            let mut offsets: Vec<VertexOffset> = Vec::new();
            for &src_index in &used_src_positions {
                let p_base = geometry.positions[src_index];
                let p_target = target_geometry.positions[src_index];
                let delta_src = [p_target[0] - p_base[0], p_target[1] - p_base[1], p_target[2] - p_base[2]];
                let delta_local = linear_mul(&position_matrix, delta_src);
                if delta_local.iter().any(|v| !v.is_finite()) {
                    continue;
                }
                let norm2 = delta_local[0] * delta_local[0] + delta_local[1] * delta_local[1] + delta_local[2] * delta_local[2];
                if norm2 > 1e-14 {
                    offsets.push(VertexOffset { vertex: local_ids[&src_index], offset: [delta_local[0] as f32, delta_local[1] as f32, delta_local[2] as f32] });
                }
            }
            document.add_morph(definition, Morph { name: morph_name, weight: default_weight, offsets, normal_offsets: Vec::new() })?;
        }
    }

    Ok(())
}

fn map_skin_joints_to_global(
    skin: &SkinController,
    parsed: &ColladaDocument,
    node_joint_index: &BTreeMap<usize, usize>,
    token_joint_index: &BTreeMap<String, usize>,
) -> Vec<Option<u32>> {
    skin
        .joints
        .iter()
        .map(|token| {
            parsed
                .nodes
                .iter()
                .position(|n| n.sid.as_deref() == Some(token.as_str()))
                .or_else(|| parsed.nodes.iter().position(|n| n.id.as_deref() == Some(token.as_str())))
                .or_else(|| parsed.nodes.iter().position(|n| n.name.as_deref() == Some(token.as_str())))
                .and_then(|node_index| node_joint_index.get(&node_index).map(|&idx| idx as u32))
                .or_else(|| token_joint_index.get(&format!("token:{token}")).map(|&idx| idx as u32))
        })
        .collect()
}

fn referenced_skin<'a>(parsed: &'a ColladaDocument, url: &str) -> Option<&'a SkinController> {
    let mut cursor = url;
    for _ in 0..16 {
        let controller = parsed.controller(cursor)?;
        match &controller.kind {
            ControllerKind::Skin(skin) => return Some(skin),
            ControllerKind::Morph(morph) => cursor = &morph.source,
        }
    }
    None
}

fn resolve_skin_chain<'a>(parsed: &'a ColladaDocument, url: &str) -> (Option<&'a SkinController>, Option<String>, Option<&'a data_text_collada::MorphController>) {
    let mut skin = None;
    let mut chain_morph = None;
    let mut cursor = url;
    for _ in 0..16 {
        if parsed.geometry(cursor).is_some() {
            return (skin, Some(cursor.to_string()), chain_morph);
        }
        let Some(controller) = parsed.controller(cursor) else { break };
        match &controller.kind {
            ControllerKind::Skin(s) => {
                skin = Some(s);
                cursor = &s.source;
            }
            ControllerKind::Morph(m) => {
                chain_morph = Some(m);
                cursor = &m.source;
            }
        }
    }
    (skin, parsed.geometry(cursor).map(|_| cursor.to_string()), chain_morph)
}

fn find_binding<'a>(materials: &'a [MaterialBinding], symbol: Option<&str>) -> Option<&'a MaterialBinding> {
    if let Some(symbol) = symbol {
        if let Some(found) = materials.iter().find(|b| b.symbol == symbol) {
            return Some(found);
        }
    }
    if symbol.is_none() && materials.len() == 1 {
        return materials.first();
    }
    None
}

fn choose_uv_set(binding: Option<&MaterialBinding>, parsed: &ColladaDocument) -> usize {
    let Some(binding) = binding else { return 0 };
    if let Some(material) = parsed.material(&binding.target) {
        if let Some(texcoord) = &material.diffuse_texcoord {
            if let Some(input) = binding.vertex_inputs.iter().find(|input| input.semantic == *texcoord) {
                return input.input_set;
            }
        }
        if material.diffuse_image.is_some() {
            if let Some(first) = binding.vertex_inputs.first() {
                return first.input_set;
            }
        }
    }
    0
}

fn resolve_material_slot(
    parsed: &ColladaDocument,
    binding: Option<&MaterialBinding>,
    material_slots: &mut BTreeMap<String, u16>,
    document: &mut MeshDocument,
    report: &mut ImportReport,
    resource_map: &mut Option<BTreeMap<String, Vec<u8>>>,
    resources: &BTreeMap<String, Vec<u8>>,
    root: Option<&Path>,
) -> Result<u16, Error> {
    let target = binding.map(|b| b.target.clone()).or_else(|| parsed.materials.first().map(|m| m.id.clone()));
    let Some(target) = target else { return Ok(0) };
    if let Some(&slot) = material_slots.get(&target) {
        return Ok(slot);
    }
    let slot = match parsed.material(&target).cloned() {
        Some(mat) => {
            let linear_rgb = mat.diffuse_color.map(|c| [srgb_to_linear(c[0]), srgb_to_linear(c[1]), srgb_to_linear(c[2])]).unwrap_or([0.8, 0.8, 0.8]);
            let alpha = mat.opacity.clamp(0.0, 1.0) as f32;
            let base_linear = [linear_rgb[0] as f32, linear_rgb[1] as f32, linear_rgb[2] as f32, alpha];
            let name = unique_material_name(&mat.name, document);
            let slot = document.add_material(&name, &color_hex(base_linear))?;
            document.set_material_base_factor(slot, Some(base_linear))?;
            let roughness: f32 = match mat.shading_model.as_str() {
                "lambert" => 0.85,
                "constant" => 1.0,
                _ => {
                    let shininess = mat.shininess.unwrap_or(20.0).max(0.0);
                    (2.0 / (shininess + 2.0)).sqrt().clamp(0.04, 1.0) as f32
                }
            };
            document.set_material_pbr_factors(slot, Some(0.0), Some(roughness), None)?;
            let alpha_mode = if alpha < 0.9999 { MaterialAlphaMode::Blend } else { MaterialAlphaMode::Opaque };
            document.set_material_surface(slot, alpha_mode, 0.5, mat.double_sided)?;
            if mat.emission_color.is_some_and(|c| c[0] > 0.0 || c[1] > 0.0 || c[2] > 0.0) {
                report.warnings.push(format!("collada: material `{}` declares emission that is not mapped to base colour", mat.id));
            }

            if let Some(image_id) = &mat.diffuse_image {
                if let Some(png_bytes) = resolve_texture_png(parsed, image_id, resource_map, resources, root) {
                    if let Some(existing) = document.textures().iter().position(|t| t.bytes == png_bytes) {
                        document.assign_texture_usage(slot, Some(existing as u16), TextureUsage::Base)?;
                    } else {
                        let tex_name = unique_texture_name(&format!("{name}_diffuse"), document);
                        let texture = document.add_texture(&tex_name, "image/png", png_bytes)?;
                        document.assign_texture_usage(slot, Some(texture), TextureUsage::Base)?;
                    }
                } else {
                    report.warnings.push(format!(
                        "collada: diffuse texture image `{image_id}` for material `{}` did not resolve to a decodable image",
                        mat.id
                    ));
                }
            }
            slot
        }
        None => 0,
    };
    material_slots.insert(target, slot);
    Ok(slot)
}

fn resolve_texture_png(
    parsed: &ColladaDocument,
    image_id: &str,
    resource_map: &mut Option<BTreeMap<String, Vec<u8>>>,
    resources: &BTreeMap<String, Vec<u8>>,
    root: Option<&Path>,
) -> Option<Vec<u8>> {
    let image = parsed.image(image_id)?;
    let cleaned = clean_uri(&image.init_from);
    if resource_map.is_none() {
        *resource_map = Some(fs_map(root, resources).unwrap_or_else(|_| resources.clone()));
    }
    let empty_map = BTreeMap::new();
    let map = resource_map.as_ref().unwrap_or(&empty_map);

    let mut found: Option<Vec<u8>> = None;
    if let Ok(norm) = data_binary_pmx::normalize_uri(&cleaned) {
        if let Some(bytes) = map.get(&norm) {
            found = Some(bytes.clone());
        }
    }
    if found.is_none() {
        let basename = cleaned.rsplit('/').next().unwrap_or("");
        if !basename.is_empty() {
            let candidates: Vec<&String> = map.keys().filter(|key| key.rsplit('/').next().is_some_and(|part| part.eq_ignore_ascii_case(basename))).collect();
            if candidates.len() == 1 {
                found = map.get(candidates[0]).cloned();
            }
        }
    }
    if found.is_none() {
        let direct = Path::new(&cleaned);
        if direct.is_absolute() && direct.is_file() {
            found = std::fs::read(direct).ok();
        }
    }

    let bytes = found?;
    let is_png = bytes.starts_with(b"\x89PNG\r\n\x1a\n");
    if is_png {
        Some(bytes)
    } else {
        let bitmap = crate::decode_texture(&image.init_from, &bytes).ok()?;
        data_binary_png::encode_png(bitmap.width, bitmap.height, &bitmap.rgba).ok()
    }
}

fn clean_uri(raw: &str) -> String {
    let mut text = raw.trim().to_string();
    if text.to_ascii_lowercase().starts_with("file://") {
        text = text[7..].to_string();
        if text.to_ascii_lowercase().starts_with("localhost/") {
            text = text[10..].to_string();
        }
    }
    let mut path = percent_decode(&text).replace('\\', "/");
    while let Some(rest) = path.strip_prefix("./") {
        path = rest.to_string();
    }
    if path.len() > 3 && path.starts_with('/') && path.as_bytes()[2] == b':' {
        path = path[1..].to_string();
    }
    path
}

fn percent_decode(input: &str) -> String {
    fn hex(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn basis_matrix(up: UpAxis, scale: f64) -> Mat4Row {
    let a = match up {
        UpAxis::YUp => [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        UpAxis::ZUp => [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0]],
        UpAxis::XUp => [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
    };
    let mut m = IDENTITY;
    for r in 0..3 {
        for c in 0..3 {
            m[r * 4 + c] = a[r][c] * scale;
        }
    }
    m
}

fn linear_det(m: &Mat4Row) -> f64 {
    m[0] * (m[5] * m[10] - m[6] * m[9]) - m[1] * (m[4] * m[10] - m[6] * m[8]) + m[2] * (m[4] * m[9] - m[5] * m[8])
}

fn linear_mul(m: &Mat4Row, v: [f64; 3]) -> [f64; 3] {
    [
        m[0] * v[0] + m[1] * v[1] + m[2] * v[2],
        m[4] * v[0] + m[5] * v[1] + m[6] * v[2],
        m[8] * v[0] + m[9] * v[1] + m[10] * v[2],
    ]
}

fn transform_normal(inv_m: &Mat4Row, n: [f64; 3]) -> [f32; 3] {
    let out = [
        inv_m[0] * n[0] + inv_m[4] * n[1] + inv_m[8] * n[2],
        inv_m[1] * n[0] + inv_m[5] * n[1] + inv_m[9] * n[2],
        inv_m[2] * n[0] + inv_m[6] * n[1] + inv_m[10] * n[2],
    ];
    let len = (out[0] * out[0] + out[1] * out[1] + out[2] * out[2]).sqrt();
    if len > 1e-20 {
        [(out[0] / len) as f32, (out[1] / len) as f32, (out[2] / len) as f32]
    } else {
        [0.0, 1.0, 0.0]
    }
}

fn node_world_matrices(parsed: &ColladaDocument) -> Vec<Mat4Row> {
    let mut out: Vec<Mat4Row> = Vec::with_capacity(parsed.nodes.len());
    for (index, node) in parsed.nodes.iter().enumerate() {
        let world = match node.parent {
            Some(parent) if parent < index => mat4_mul(&out[parent], &node.local),
            _ => node.local,
        };
        out.push(world);
    }
    out
}

fn first_node_map<'a>(parsed: &'a ColladaDocument, key: impl Fn(&'a SceneNode) -> Option<&'a str>) -> BTreeMap<&'a str, usize> {
    let mut map = BTreeMap::new();
    for (index, node) in parsed.nodes.iter().enumerate() {
        if let Some(k) = key(node).filter(|s| !s.is_empty()) {
            map.entry(k).or_insert(index);
        }
    }
    map
}

fn max_mat_diff(a: &Mat4Row, b: &Mat4Row) -> f64 {
    a.iter().zip(b.iter()).map(|(x, y)| (x - y).abs()).fold(0.0f64, f64::max)
}

fn joint_record(name: &str, parent: Option<String>, r_mm: &Mat4Row, role: JointRole) -> JointRecord {
    let head = [r_mm[3] as f32, r_mm[7] as f32, r_mm[11] as f32];
    let col_y = [r_mm[1], r_mm[5], r_mm[9]];
    let col_z = [r_mm[2], r_mm[6], r_mm[10]];
    let y_len = (col_y[0] * col_y[0] + col_y[1] * col_y[1] + col_y[2] * col_y[2]).sqrt().max(1e-30);
    let y_unit = [col_y[0] / y_len, col_y[1] / y_len, col_y[2] / y_len];
    let dot = col_z[0] * y_unit[0] + col_z[1] * y_unit[1] + col_z[2] * y_unit[2];
    let z_proj = [col_z[0] - y_unit[0] * dot, col_z[1] - y_unit[1] * dot, col_z[2] - y_unit[2] * dot];
    let z_len = (z_proj[0] * z_proj[0] + z_proj[1] * z_proj[1] + z_proj[2] * z_proj[2]).sqrt().max(1e-30);
    JointRecord {
        name: name.to_string(),
        parent,
        head,
        tail: [head[0] + (y_unit[0] * 10.0) as f32, head[1] + (y_unit[1] * 10.0) as f32, head[2] + (y_unit[2] * 10.0) as f32],
        up: [(z_proj[0] / z_len) as f32, (z_proj[1] / z_len) as f32, (z_proj[2] / z_len) as f32],
        role,
        hinge: None,
    }
}

fn sanitize_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() { "joint".to_string() } else { trimmed.to_string() }
}

fn unique_joint_name(node: &SceneNode, used_names: &BTreeSet<String>) -> String {
    let base = node
        .sid
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or(node.name.as_deref().filter(|s| !s.trim().is_empty()))
        .or(node.id.as_deref().filter(|s| !s.trim().is_empty()))
        .unwrap_or("joint")
        .trim()
        .to_string();
    dedupe_name(&base, used_names)
}

fn node_label(node: &SceneNode, index: usize) -> String {
    node.name
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| node.id.clone().filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| format!("node_{index}"))
}

fn dedupe_name(base: &str, used: &BTreeSet<String>) -> String {
    let base = if base.trim().is_empty() { "item" } else { base };
    if !used.contains(base) {
        return base.to_string();
    }
    for i in 2..10_000 {
        let candidate = format!("{base}_{i}");
        if !used.contains(&candidate) {
            return candidate;
        }
    }
    format!("{base}_x")
}

fn unique_material_name(base: &str, document: &MeshDocument) -> String {
    let used: BTreeSet<String> = document.materials().iter().map(|m| m.name.clone()).collect();
    dedupe_name(if base.trim().is_empty() { "material" } else { base }, &used)
}

fn unique_texture_name(base: &str, document: &MeshDocument) -> String {
    let used: BTreeSet<String> = document.textures().iter().map(|t| t.name.clone()).collect();
    dedupe_name(if base.trim().is_empty() { "texture" } else { base }, &used)
}

fn srgb_to_linear(c: f64) -> f64 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn to_f32_3(v: [f64; 3]) -> [f32; 3] {
    [v[0] as f32, v[1] as f32, v[2] as f32]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn static_sample() -> Vec<u8> {
        r##"<?xml version="1.0" encoding="utf-8"?>
<COLLADA xmlns="http://www.collada.org/2005/11/COLLADASchema" version="1.4.1">
  <asset><unit meter="0.01"/><up_axis>Z_UP</up_axis></asset>
  <library_images><image id="tex0"><init_from>textures/pic%20one.png</init_from></image></library_images>
  <library_effects>
    <effect id="e0"><profile_COMMON><newparam sid="s0"><sampler2D><source>surf0</source></sampler2D></newparam><newparam sid="surf0"><surface type="2D"><init_from>tex0</init_from></surface></newparam><technique sid="common"><lambert>
      <diffuse><color>0.8 0.4 0.2 1</color><texture texture="s0" texcoord="UVSET0"/></diffuse>
    </lambert></technique></profile_COMMON></effect>
  </library_effects>
  <library_materials><material id="m0"><instance_effect url="#e0"/></material></library_materials>
  <library_geometries>
    <geometry id="g0"><mesh>
      <source id="pos"><float_array id="posa" count="9">0 0 0 1 0 0 0 1 0</float_array><technique_common><accessor source="#posa" count="3" stride="3"><param name="X" type="float"/><param name="Y" type="float"/><param name="Z" type="float"/></accessor></technique_common></source>
      <source id="nor"><float_array id="nora" count="9">0 0 1 0 0 1 0 0 1</float_array><technique_common><accessor source="#nora" count="3" stride="3"><param name="X" type="float"/><param name="Y" type="float"/><param name="Z" type="float"/></accessor></technique_common></source>
      <source id="uv"><float_array id="uva" count="6">0 0 1 0 0 1</float_array><technique_common><accessor source="#uva" count="3" stride="2"><param name="S" type="float"/><param name="T" type="float"/></accessor></technique_common></source>
      <vertices id="v0"><input semantic="POSITION" source="#pos"/></vertices>
      <polylist material="sym" count="1"><input semantic="VERTEX" source="#v0" offset="0"/><input semantic="NORMAL" source="#nor" offset="1"/><input semantic="TEXCOORD" source="#uv" offset="2" set="0"/><vcount>3</vcount><p>0 0 0 1 1 1 2 2 2</p></polylist>
    </mesh></geometry>
  </library_geometries>
  <library_controllers/>
  <scene><instance_visual_scene url="#s0"/></scene>
  <library_visual_scenes><visual_scene id="s0">
    <node id="root" name="link0"><translate>0 0 1</translate>
      <node id="child" name="tip"><matrix>1 0 0 2 0 1 0 3 0 0 1 4 0 0 0 1</matrix>
        <instance_geometry url="#g0"><bind_material><technique_common><instance_material symbol="sym" target="#m0"><bind_vertex_input semantic="UVSET0" input_set="0"/></instance_material></technique_common></bind_material></instance_geometry>
      </node>
    </node>
  </visual_scene></library_visual_scenes>
</COLLADA>"##
        .as_bytes()
        .to_vec()
    }

    fn tiny_png() -> Vec<u8> {
        data_binary_png::encode_png(1, 1, &[255, 128, 0, 255]).expect("encode 1x1 png")
    }

    #[test]
    fn projects_static_zup_translation_and_external_texture() {
        let mut resources = BTreeMap::new();
        resources.insert("textures/pic one.png".to_string(), tiny_png());
        let (doc, report) = import_collada_asset(&static_sample(), &resources, true, None).expect("import static dae");
        assert_eq!(report.objects, 1);
        assert_eq!(report.faces, 1);
        assert_eq!(report.uv_corners, 3);
        assert_eq!(report.textures, 1);
        // Node local = T(0,0,1) * M(translate 2,3,4); unit 0.01m -> 10mm, Z_UP -> (x, z, -y).
        // Raw (0,0,0) -> parent*local applied: (2, 3, 5) cm -> (2, 5, -3) * 10 mm = (20, 50, -30).
        let verts: Vec<[f32; 3]> = doc.definitions()[0].mesh.vertices().map(|v| v.position).collect();
        assert_eq!(verts.len(), 3);
        let mut found = false;
        for p in &verts {
            if (p[0] - 20.0).abs() < 1e-3 && (p[1] - 50.0).abs() < 1e-3 && (p[2] + 30.0).abs() < 1e-3 {
                found = true;
            }
        }
        assert!(found, "expected baked vertex (20,50,-30), got {verts:?}");
        let slot = &doc.materials()[1];
        assert_eq!(slot.texture, Some(0));
        let base = slot.base_color_factor.expect("base factor");
        assert!((base[0] - 0.8f64.powf(2.2) as f32).abs() < 0.02, "sRGB->linear conversion expected: {base:?}");
    }

    #[test]
    fn soft_mode_skips_missing_instance_while_strict_refuses_it() {
        let xml = String::from_utf8(static_sample()).unwrap().replace("#g0", "#missing");
        assert!(import_collada_asset(xml.as_bytes(), &BTreeMap::new(), true, None).is_err());
        assert!(import_collada_asset(xml.as_bytes(), &BTreeMap::new(), false, None).is_err());

        // One valid instance plus one broken reference: soft keeps the valid mesh.
        let two_nodes = String::from_utf8(static_sample())
            .unwrap()
            .replace("</node>\n  </visual_scene>", "</node><node id=\"broken\"><instance_geometry url=\"#missing\"/></node>\n  </visual_scene>");
        assert!(import_collada_asset(two_nodes.as_bytes(), &BTreeMap::new(), true, None).is_err());
        let (doc, report) = import_collada_asset(two_nodes.as_bytes(), &BTreeMap::new(), false, None).expect("soft keeps valid instance");
        assert_eq!(doc.objects().len(), 1);
        assert!(report.warnings.iter().any(|w| w.contains("missing")));
    }
}
