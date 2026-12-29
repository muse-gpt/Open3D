//! 形变资产库：正负端分开存储的顶点偏移，按单位、作用域、范围、联合限制与锁区求值。
//!
//! 这里只处理纯代码求值：调用方给出每个参数的读数，返回按作用域分开的渲染顶点偏移与总偏移。
//! 身体比例、身份、表情校准和当前表演各自保留一份结果，避免把校准量混进表演通道。

use std::collections::BTreeMap;

use media_types::Error;

/// 参数所属的语义作用域。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeformScope {
    /// 身体比例。
    BodyProportion,
    /// 身份差异。
    Identity,
    /// 表情校准。
    ExpressionCalibration,
    /// 当前表演。
    Performance,
}

impl DeformScope {
    /// 稳定的线名。
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::BodyProportion => "body-proportion",
            Self::Identity => "identity",
            Self::ExpressionCalibration => "expression-calibration",
            Self::Performance => "performance",
        }
    }
}

/// 一个形变参数的定义：正负端分开，保留源顶点到渲染顶点的对应。
#[derive(Debug, Clone, PartialEq)]
pub struct DeformParameter {
    /// 参数名，库内唯一。
    pub name: String,
    /// 参数单位，如 `mm`、`deg`、`ratio`。
    pub unit: String,
    /// 语义作用域。
    pub scope: DeformScope,
    /// 允许读数范围，含端点。
    pub range: [f32; 2],
    /// 未传入时的默认读数。
    pub default: f32,
    /// 正端偏移，按源顶点顺序，每个分量是读数 +1 时的毫米偏移。
    pub positive: Vec<[f32; 3]>,
    /// 负端偏移，按源顶点顺序，每个分量是读数 -1 时的毫米偏移。
    pub negative: Vec<[f32; 3]>,
    /// 每个源顶点对应的渲染顶点索引。
    pub source_to_render: Vec<u32>,
}

/// 两个参数读数和值的联合限制。
#[derive(Debug, Clone, PartialEq)]
pub struct DeformJointLimit {
    /// 第一个参数名。
    pub a: String,
    /// 第二个参数名。
    pub b: String,
    /// 两参数之和的下界，含端点。
    pub min_sum: f32,
    /// 两参数之和的上界，含端点。
    pub max_sum: f32,
}

/// 一份可复用的形变资产库。
#[derive(Debug, Clone, PartialEq)]
pub struct DeformLibrary {
    /// 库名。
    pub name: String,
    /// 渲染顶点总数。
    pub render_vertex_count: u32,
    /// 参数定义。
    pub parameters: Vec<DeformParameter>,
    /// 联合限制。
    pub joint_limits: Vec<DeformJointLimit>,
    /// 锁定区：这些渲染顶点不接收任何参数偏移。
    pub locked_vertices: Vec<u32>,
}

/// 一个参数的输入读数。
#[derive(Debug, Clone, PartialEq)]
pub struct DeformSetting {
    /// 参数名。
    pub name: String,
    /// 读数。
    pub value: f32,
}

/// 一个作用域产生的渲染顶点偏移。
#[derive(Debug, Clone, PartialEq)]
pub struct DeformScopeDeltas {
    /// 作用域。
    pub scope: DeformScope,
    /// 每个渲染顶点的总偏移。
    pub deltas: Vec<[f32; 3]>,
}

/// 求值后的参数摘要。
#[derive(Debug, Clone, PartialEq)]
pub struct EvaluatedDeformParameter {
    /// 参数名。
    pub name: String,
    /// 作用域。
    pub scope: DeformScope,
    /// 实际使用读数（未传入时为默认值）。
    pub value: f32,
    /// 读数是否非零。
    pub active: bool,
}

/// 形变库一次求值的结果。
#[derive(Debug, Clone, PartialEq)]
pub struct DeformEvaluation {
    /// 所有作用域相加后的渲染顶点总偏移，锁区恒为零。
    pub deltas: Vec<[f32; 3]>,
    /// 分作用域的偏移，四个作用域各自保留一份。
    pub by_scope: Vec<DeformScopeDeltas>,
    /// 按参数声明顺序求值的摘要。
    pub parameters: Vec<EvaluatedDeformParameter>,
    /// 锁定的渲染顶点。
    pub locked_vertices: Vec<u32>,
}

fn zero_deltas(count: usize) -> Vec<[f32; 3]> {
    vec![[0.0; 3]; count]
}

fn validate_library(library: &DeformLibrary) -> Result<BTreeMap<&str, &DeformParameter>, Error> {
    let render_count = library.render_vertex_count as usize;
    let mut names: BTreeMap<&str, &DeformParameter> = BTreeMap::new();
    for parameter in &library.parameters {
        if parameter.name.is_empty() {
            return Err(Error::invalid_input("deform library: parameter name is empty"));
        }
        if names.insert(parameter.name.as_str(), parameter).is_some() {
            return Err(Error::invalid_input(format!(
                "deform library: parameter `{}` is declared more than once",
                parameter.name
            )));
        }
        if parameter.unit.trim().is_empty() {
            return Err(Error::invalid_input(format!(
                "deform parameter `{}` has no unit",
                parameter.name
            )));
        }
        if !parameter.range[0].is_finite()
            || !parameter.range[1].is_finite()
            || parameter.range[0] > parameter.range[1]
        {
            return Err(Error::invalid_input(format!(
                "deform parameter `{}` has an invalid range",
                parameter.name
            )));
        }
        if !parameter.default.is_finite()
            || parameter.default < parameter.range[0]
            || parameter.default > parameter.range[1]
        {
            return Err(Error::invalid_input(format!(
                "deform parameter `{}` default is outside its range",
                parameter.name
            )));
        }
        if parameter.positive.len() != parameter.source_to_render.len()
            || parameter.negative.len() != parameter.source_to_render.len()
        {
            return Err(Error::invalid_input(format!(
                "deform parameter `{}` must hold one positive and one negative delta per source vertex",
                parameter.name
            )));
        }
        for (source, &render) in parameter.source_to_render.iter().enumerate() {
            if render as usize >= render_count {
                return Err(Error::invalid_input(format!(
                    "deform parameter `{}` source vertex {source} maps to render vertex {render} outside {}",
                    parameter.name, library.render_vertex_count
                )));
            }
            if parameter.positive[source].iter().any(|value| !value.is_finite())
                || parameter.negative[source].iter().any(|value| !value.is_finite())
            {
                return Err(Error::invalid_input(format!(
                    "deform parameter `{}` source vertex {source} has a non-finite offset",
                    parameter.name
                )));
            }
        }
    }
    for limit in &library.joint_limits {
        if !names.contains_key(limit.a.as_str()) || !names.contains_key(limit.b.as_str()) {
            return Err(Error::invalid_input(format!(
                "deform joint limit `{}+{}` names an unknown parameter",
                limit.a, limit.b
            )));
        }
        if !limit.min_sum.is_finite() || !limit.max_sum.is_finite() || limit.min_sum > limit.max_sum {
            return Err(Error::invalid_input(format!(
                "deform joint limit `{}+{}` has an invalid range",
                limit.a, limit.b
            )));
        }
    }
    for &locked in &library.locked_vertices {
        if locked as usize >= render_count {
            return Err(Error::invalid_input(format!(
                "deform library locks render vertex {locked} outside {render_count}"
            )));
        }
    }
    Ok(names)
}

/// 校验并按作用域求值一份形变资产库。
///
/// 读数超出范围、引用未知参数或违反联合限制时拒绝；未传入的参数使用默认值；
/// 锁定区不接收任何参数偏移。
pub fn evaluate_deform_library(
    library: &DeformLibrary,
    settings: &[DeformSetting],
) -> Result<DeformEvaluation, Error> {
    let names = validate_library(library)?;
    let render_count = library.render_vertex_count as usize;
    let mut requested: BTreeMap<&str, f32> = library
        .parameters
        .iter()
        .map(|parameter| (parameter.name.as_str(), parameter.default))
        .collect();
    for setting in settings {
        let Some(parameter) = names.get(setting.name.as_str()) else {
            return Err(Error::invalid_input(format!(
                "deform setting names the unknown parameter `{}`",
                setting.name
            )));
        };
        if !setting.value.is_finite()
            || setting.value < parameter.range[0]
            || setting.value > parameter.range[1]
        {
            return Err(Error::invalid_input(format!(
                "deform parameter `{}` value {} is outside range {}..={}",
                parameter.name, setting.value, parameter.range[0], parameter.range[1]
            ))
            .with_context("parameter", parameter.name.clone()));
        }
        requested.insert(parameter.name.as_str(), setting.value);
    }
    for limit in &library.joint_limits {
        let a = requested[limit.a.as_str()];
        let b = requested[limit.b.as_str()];
        let sum = a + b;
        if sum < limit.min_sum || sum > limit.max_sum {
            return Err(Error::invalid_input(format!(
                "deform parameters `{}` = {a} and `{}` = {b} sum to {sum}, outside joint limit {}..={}",
                limit.a, limit.b, limit.min_sum, limit.max_sum
            ))
            .with_context("parameter", limit.a.clone())
            .with_context("other_parameter", limit.b.clone()));
        }
    }

    let locked: std::collections::BTreeSet<u32> = library.locked_vertices.iter().copied().collect();
    let scopes = [
        DeformScope::BodyProportion,
        DeformScope::Identity,
        DeformScope::ExpressionCalibration,
        DeformScope::Performance,
    ];
    let mut by_scope: Vec<DeformScopeDeltas> = scopes
        .iter()
        .map(|&scope| DeformScopeDeltas { scope, deltas: zero_deltas(render_count) })
        .collect();
    let scope_index = |scope: DeformScope| -> usize {
        match scope {
            DeformScope::BodyProportion => 0,
            DeformScope::Identity => 1,
            DeformScope::ExpressionCalibration => 2,
            DeformScope::Performance => 3,
        }
    };
    let mut parameters = Vec::with_capacity(library.parameters.len());
    for parameter in &library.parameters {
        let value = requested[parameter.name.as_str()];
        let active = value != 0.0;
        if active {
            let side = if value > 0.0 { &parameter.positive } else { &parameter.negative };
            let amount = value.abs();
            let deltas = &mut by_scope[scope_index(parameter.scope)].deltas;
            for (source, &render) in parameter.source_to_render.iter().enumerate() {
                if locked.contains(&render) {
                    continue;
                }
                let slot = &mut deltas[render as usize];
                for axis in 0..3 {
                    slot[axis] += side[source][axis] * amount;
                }
            }
        }
        parameters.push(EvaluatedDeformParameter {
            name: parameter.name.clone(),
            scope: parameter.scope,
            value,
            active,
        });
    }
    let mut deltas = zero_deltas(render_count);
    for scope in &by_scope {
        for (target, delta) in deltas.iter_mut().zip(&scope.deltas) {
            for axis in 0..3 {
                target[axis] += delta[axis];
            }
        }
    }
    Ok(DeformEvaluation {
        deltas,
        by_scope,
        parameters,
        locked_vertices: library.locked_vertices.clone(),
    })
}

/// A rigid attachment expressed in one rest joint's local translation frame.
#[derive(Debug, Clone, PartialEq)]
pub struct RigidRestAttachment {
    /// Index into the rest skeleton's joint positions.
    pub bone: usize,
    /// Attachment origin relative to the joint's rest position, in millimetres.
    pub local_offset: [f32; 3],
}

/// Updated rest geometry, inverse bindings and attachment positions after an
/// identity/proportion change.
#[derive(Debug, Clone, PartialEq)]
pub struct DeformRestBinding {
    /// Rest positions after applying the library deltas.
    pub rest_positions: Vec<[f32; 3]>,
    /// Translation part of each joint's inverse bind matrix (rotations unchanged).
    pub inverse_bind_translations: Vec<[f32; 3]>,
    /// World positions of rigid attachments on the updated rest skeleton.
    pub attachment_world_positions: Vec<[f32; 3]>,
}

fn add3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}


/// Rebuilds translation-only rest bindings after a deform library edit.
///
/// The first contract keeps joint rotations fixed while positions move; this
/// covers limb-length and proportion changes without pretending that rotated
/// inverse bind matrices were recomputed. Skinning influences are validated and
/// the rest skin pass must reproduce the updated rest positions, so a stale
/// inverse bind cannot silently pass.
///
/// # Errors
/// Refuses mismatched outer lengths, non-normalized or negative weights and
/// attachments that name a missing joint.
pub fn update_deform_rest_binding(
    base_positions: &[[f32; 3]],
    deltas: &[[f32; 3]],
    joint_world_positions: &[[f32; 3]],
    influences: &[Vec<(usize, f32)>],
    attachments: &[RigidRestAttachment],
) -> Result<DeformRestBinding, Error> {
    if base_positions.len() != deltas.len() {
        return Err(Error::invalid_input(format!(
            "rest binding has {} base positions but {} deform deltas",
            base_positions.len(),
            deltas.len()
        )));
    }
    if influences.len() != base_positions.len() {
        return Err(Error::invalid_input(format!(
            "rest binding has {} positions but {} influence lists",
            base_positions.len(),
            influences.len()
        )));
    }
    if joint_world_positions.is_empty() {
        return Err(Error::invalid_input("rest binding needs at least one joint"));
    }
    if joint_world_positions.iter().any(|point| point.iter().any(|value| !value.is_finite())) {
        return Err(Error::invalid_input("rest binding joint position is not finite"));
    }
    let rest_positions: Vec<[f32; 3]> = base_positions
        .iter()
        .zip(deltas)
        .map(|(position, delta)| add3(*position, *delta))
        .collect();
    if rest_positions.iter().any(|point| point.iter().any(|value| !value.is_finite())) {
        return Err(Error::invalid_input("rest binding produced a non-finite vertex position"));
    }
    let inverse_bind_translations: Vec<[f32; 3]> = joint_world_positions
        .iter()
        .map(|joint| [-joint[0], -joint[1], -joint[2]])
        .collect();

    for (vertex, (rest, links)) in rest_positions.iter().zip(influences).enumerate() {
        if links.is_empty() {
            return Err(Error::invalid_input(format!("rest binding vertex {vertex} has no skin influences")));
        }
        let mut total = 0.0;
        let mut skinned = [0.0; 3];
        for (joint, weight) in links {
            if *joint >= joint_world_positions.len() {
                return Err(Error::invalid_input(format!(
                    "rest binding vertex {vertex} names missing joint {joint}"
                )));
            }
            if !weight.is_finite() || *weight < 0.0 {
                return Err(Error::invalid_input(format!(
                    "rest binding vertex {vertex} has invalid skin weight {weight}"
                )));
            }
            total += *weight;
            // world * inverse_bind reduces to the rest point for an unchanged
            // translation-only joint, then weights blend it back.
            let moved = add3(add3(*rest, joint_world_positions[*joint]), inverse_bind_translations[*joint]);
            for axis in 0..3 {
                skinned[axis] += moved[axis] * *weight;
            }
        }
        if (total - 1.0).abs() > 1e-3 {
            return Err(Error::invalid_input(format!(
                "rest binding vertex {vertex} weights sum to {total}, expected 1"
            )));
        }
        for axis in 0..3 {
            if (skinned[axis] - rest[axis]).abs() > 1e-3 {
                return Err(Error::invalid_input(format!(
                    "rest binding vertex {vertex} does not return to its rest position"
                )));
            }
        }
    }

    let mut attachment_world_positions = Vec::with_capacity(attachments.len());
    for attachment in attachments {
        let Some(joint) = joint_world_positions.get(attachment.bone) else {
            return Err(Error::invalid_input(format!(
                "rest attachment names missing joint {}",
                attachment.bone
            )));
        };
        if attachment.local_offset.iter().any(|value| !value.is_finite()) {
            return Err(Error::invalid_input("rest attachment offset is not finite"));
        }
        attachment_world_positions.push(add3(*joint, attachment.local_offset));
    }
    Ok(DeformRestBinding { rest_positions, inverse_bind_translations, attachment_world_positions })
}

#[cfg(test)]
mod rest_binding_tests {
    use super::*;

    #[test]
    fn identity_edit_updates_rest_vertices_bindings_and_attachments() {
        let updated = update_deform_rest_binding(
            &[[0.0, 10.0, 0.0], [0.0, -10.0, 0.0]],
            &[[0.0, 2.0, 0.0], [0.0, -2.0, 0.0]],
            &[[0.0, 20.0, 0.0], [0.0, -20.0, 0.0]],
            &[vec![(0, 0.5), (1, 0.5)], vec![(1, 1.0)]],
            &[RigidRestAttachment { bone: 1, local_offset: [3.0, 0.0, 0.0] }],
        )
        .expect("updated binding");
        assert_eq!(updated.rest_positions[0], [0.0, 12.0, 0.0]);
        assert_eq!(updated.inverse_bind_translations[0], [0.0, -20.0, 0.0]);
        assert_eq!(updated.attachment_world_positions[0], [3.0, -20.0, 0.0]);
        assert_eq!(updated.rest_positions[1], [0.0, -12.0, 0.0]);
    }

    #[test]
    fn invalid_weights_and_missing_attachment_joint_are_refused() {
        let base = [[0.0; 3]];
        assert!(
            update_deform_rest_binding(&base, &[[0.0; 3]], &[[0.0; 3]], &[vec![(0, 0.5)]], &[]).is_err(),
            "unnormalized weights must be refused"
        );
        assert!(
            update_deform_rest_binding(
                &base,
                &[[0.0; 3]],
                &[[0.0; 3]],
                &[vec![(0, 1.0)]],
                &[RigidRestAttachment { bone: 2, local_offset: [0.0; 3] }],
            )
            .is_err(),
            "missing attachment joint must be refused"
        );
    }
}