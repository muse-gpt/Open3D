use std::collections::{BTreeMap, BTreeSet};

use data_binary_maya::{MayaDocument, MayaLinearBinding, MayaNode};
use geometry::{Affine3, Mat3, add3, cross3, normalize3};
use media_mesh::{Influence, MAX_INFLUENCES, VertexId, WeightedVertex};
use media_skeletal_animation::{JointRecord, JointRole};

type Names<'a> = BTreeMap<String, Option<&'a MayaNode>>;

#[derive(Clone)]
struct BindJoint {
    frame: Affine3,
    parent: Option<i64>,
    weighted: bool,
}

#[derive(Default)]
pub(crate) struct Rig {
    joints: BTreeMap<i64, BindJoint>,
    order: Vec<i64>,
}

fn matrix(raw: &[f64; 16]) -> Result<Affine3, String> {
    let column = |i: usize| [raw[i] as f32, raw[i + 1] as f32, raw[i + 2] as f32];
    let matrix = Affine3 {
        m: Mat3::from_columns(column(0), column(4), column(8)),
        t: column(12),
    };
    if matrix
        .basis()
        .into_iter()
        .chain([matrix.t])
        .flatten()
        .any(|v| !v.is_finite())
        || matrix.inverse().is_none()
    {
        return Err("singular or non-finite Maya bind matrix".into());
    }
    Ok(matrix)
}

fn close(a: &Affine3, b: &Affine3) -> bool {
    // Source FBX-origin Maya files save some inverse binds with truncated
    // decimal precision. Allow 0.001 source unit and 1e-4 on basis entries
    // (saved `pm` entries round within ~4e-5 of the joint bind basis).
    a.basis()
        .into_iter()
        .flatten()
        .zip(b.basis().into_iter().flatten())
        .all(|(a, b)| (a - b).abs() <= 1e-4)
        && a.t.into_iter().zip(b.t).all(|(a, b)| (a - b).abs() <= 1e-3)
}

fn node(source: &MayaDocument, id: i64) -> &MayaNode {
    &source.nodes[id as usize]
}

fn visit(
    node: &MayaNode,
    names: &Names<'_>,
    active: &BTreeMap<i64, Affine3>,
    joints: &mut BTreeMap<i64, BindJoint>,
    order: &mut Vec<i64>,
    chain: &mut BTreeSet<i64>,
) -> Result<(), String> {
    if joints.contains_key(&node.index) {
        return Ok(());
    }
    if chain.len() >= 256 || !chain.insert(node.index) {
        return Err("cyclic or overdeep bind hierarchy".into());
    }
    let parent = match &node.parent {
        Some(name) => {
            let ancestor = super::maya::parent(node, names)
                .ok_or_else(|| format!("unresolved bind ancestor {name}"))?;
            visit(ancestor, names, active, joints, order, chain)?;
            Some(ancestor.index)
        }
        None => None,
    };
    let weighted = active.contains_key(&node.index);
    let frame = if let Some(&value) = active.get(&node.index) {
        value
    } else if let Some(saved) = &node.joint_bind {
        matrix(saved)?
    } else if node.kind == "transform" && !node.non_trs_transform {
        let base = parent.map_or(Affine3::IDENTITY, |id| joints[&id].frame);
        base.then(&super::maya::local(node))
    } else {
        return Err(format!("no saved bind frame for ancestor {}", node.name));
    };
    chain.remove(&node.index);
    order.push(node.index);
    joints.insert(
        node.index,
        BindJoint {
            frame,
            parent,
            weighted,
        },
    );
    Ok(())
}

impl Rig {
    // Build each part in scratch space, so rejecting one part cannot publish
    // any of its joints or cause the following part to inherit its bind data.
    pub fn bind_part(
        &mut self,
        source: &MayaDocument,
        names: &Names<'_>,
        skin: MayaLinearBinding<'_>,
        shape_world: Affine3,
    ) -> Result<Vec<WeightedVertex>, String> {
        let data = skin.data;
        let geom = matrix(&data.geometry_matrix.expect("validated geometry bind"))?;
        if !close(&geom, &shape_world) {
            return Err("geometry bind matrix disagrees with saved mesh placement".into());
        }
        let slots: BTreeSet<_> = data
            .weights
            .values()
            .flat_map(|row| row.iter().filter_map(|(&i, &w)| (w > 0.).then_some(i)))
            .collect();
        let mut active = BTreeMap::new();
        for slot in slots {
            let joint = data.links[&slot];
            let bind = matrix(&data.prebind[&slot])?
                .inverse()
                .ok_or("singular Maya prebind")?;
            if active.insert(joint, bind).is_some() {
                return Err(format!(
                    "multiple skin slots for joint {}",
                    node(source, joint).name
                ));
            }
        }
        let mut joints = BTreeMap::new();
        let mut order = Vec::new();
        for &joint in active.keys() {
            visit(
                node(source, joint),
                names,
                &active,
                &mut joints,
                &mut order,
                &mut BTreeSet::new(),
            )?;
        }
        for id in &order {
            if self
                .joints
                .get(id)
                .is_some_and(|previous| !close(&previous.frame, &joints[id].frame))
            {
                return Err(format!(
                    "inconsistent bind frame for {}",
                    node(source, *id).name
                ));
            }
            axes(joints[id].frame)?;
        }
        if let Some((&v, row)) = data
            .weights
            .iter()
            .find(|(_, row)| row.values().filter(|&&w| w > 0.).count() > MAX_INFLUENCES)
        {
            return Err(format!(
                "vertex {v} has {} positive weights (limit {MAX_INFLUENCES})",
                row.values().filter(|&&w| w > 0.).count()
            ));
        }
        for id in order {
            if let Some(previous) = self.joints.get_mut(&id) {
                previous.weighted |= joints[&id].weighted;
            } else {
                self.order.push(id);
                self.joints.insert(id, joints[&id].clone());
            }
        }
        let ids: BTreeMap<_, _> = self
            .order
            .iter()
            .enumerate()
            .map(|(i, &id)| (id, i as u32))
            .collect();
        Ok(data
            .weights
            .iter()
            .map(|(&vertex, row)| WeightedVertex {
                vertex: VertexId(vertex as u32),
                influences: row
                    .iter()
                    .filter(|(_, w)| **w > 0.)
                    .map(|(slot, weight)| Influence {
                        joint: ids[&data.links[slot]],
                        weight: *weight as f32,
                    })
                    .collect(),
            })
            .collect())
    }

    pub fn records(
        self,
        source: &MayaDocument,
        basis: Affine3,
    ) -> Result<Vec<JointRecord>, String> {
        let mut names = BTreeMap::<i64, String>::new();
        let mut counts = BTreeMap::new();
        for n in &source.nodes {
            *counts.entry(n.name.as_str()).or_insert(0usize) += 1;
        }
        let mut used = BTreeSet::new();
        self.order
            .into_iter()
            .map(|id| {
                let joint = &self.joints[&id];
                let n = &node(source, id).name;
                let mut name = if counts[n.as_str()] == 1 {
                    n.to_owned()
                } else {
                    format!("{n} [maya:{id}]")
                };
                while !used.insert(name.clone()) {
                    name.push('_');
                }
                let frame = basis.then(&joint.frame);
                let (axis, up) = axes(frame)?;
                let parent = joint.parent.map(|id| names[&id].clone());
                names.insert(id, name.clone());
                let tail = add3(frame.t, axis);
                if tail == frame.t {
                    return Err(format!("bind pivot {name} exceeds editable precision"));
                }
                Ok(JointRecord {
                    name,
                    parent,
                    head: frame.t,
                    tail,
                    up,
                    hinge: None,
                    role: if joint.weighted {
                        JointRole::default()
                    } else {
                        JointRole::Helper
                    },
                })
            })
            .collect()
    }
}

fn axes(frame: Affine3) -> Result<([f32; 3], [f32; 3]), String> {
    // Editable controls use rigid bind axes. They apply a world pose delta
    // to bind-space vertices; Maya Euler channels are never sampled here.
    let axis = normalize3(frame.m.y).ok_or("invalid bind Y axis")?;
    let up = normalize3(cross3(frame.m.x, axis)).ok_or("invalid bind X axis")?;
    Ok((axis, up))
}
