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