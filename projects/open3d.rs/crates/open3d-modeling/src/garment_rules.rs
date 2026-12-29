//! 服装适配附加规则：刚性扣件、区域松量/厚度约束与关节区错误投射检查。
//!
//! 规则只读取既有的身体映射、版型与派生贴合结果，不重写它们；扣件只跟随锚点，
//! 不随松量或厚度变化，因此同一锚点在不同贴合层下保持同一位置。

use std::collections::{BTreeMap, BTreeSet};

use media_types::Error;

use crate::garment::{BodyMap, FittedGarment, GarmentPattern};

/// 一个刚性扣件：挂在某个已拟合锚点上，按局部偏移固定成形。
#[derive(Debug, Clone, PartialEq)]
pub struct RigidFastener {
    /// 扣件名，规则内唯一。
    pub name: String,
    /// 已拟合锚点名。
    pub anchor: String,
    /// 锚点局部坐标下的固定偏移，单位毫米。
    pub local_mm: [f32; 3],
}

/// 刚性扣件求值后的实际位置与朝向。
#[derive(Debug, Clone, PartialEq)]
pub struct FastenerPlacement {
    /// 扣件名。
    pub name: String,
    /// 所挂锚点名。
    pub anchor: String,
    /// 实际世界位置，单位毫米。
    pub point: [f32; 3],
    /// 跟随锚点的世界朝向。
    pub axes: [[f32; 3]; 3],
}

/// 一个服装区域的松量与厚度约束；`order` 为空时约束该区域全部层。
#[derive(Debug, Clone, PartialEq)]
pub struct GarmentRegionConstraint {
    /// 身体区域名。
    pub region: String,
    /// 指定层序；为空时覆盖该区域全部层。
    pub order: Option<u32>,
    /// 最小厚度，单位毫米，含端点。
    pub min_thickness_mm: Option<f32>,
    /// 最大厚度，单位毫米，含端点。
    pub max_thickness_mm: Option<f32>,
    /// 最小松量（相对下一层包络），单位毫米，含端点。
    pub min_ease_mm: Option<f32>,
    /// 最大松量（相对下一层包络），单位毫米，含端点。
    pub max_ease_mm: Option<f32>,
}

/// 一个区域约束的实际读数。
#[derive(Debug, Clone, PartialEq)]
pub struct RegionConstraintReading {
    /// 区域名。
    pub region: String,
    /// 层序。
    pub order: u32,
    /// 相对下一层包络的松量，单位毫米。
    pub ease_mm: f32,
    /// 该层厚度，单位毫米。
    pub thickness_mm: f32,
}

/// 一个关节区的错误投射检查：禁止名单中的服装锚点不得进入关节区半径内。
#[derive(Debug, Clone, PartialEq)]
pub struct JointProjectionGuard {
    /// 身体关节区名（例如 `axilla`、`neck`、`hip`）。
    pub joint_region: String,
    /// 禁止进入该关节区的服装锚点名。
    pub forbidden_anchors: Vec<String>,
    /// 关节区保护半径，单位毫米。
    pub radius_mm: f32,
    /// 违例时附带的诊断说明。
    pub reason: String,
}

/// 一份服装适配附加规则集。
#[derive(Debug, Clone, PartialEq)]
pub struct GarmentFitRules {
    /// 刚性扣件。
    pub fasteners: Vec<RigidFastener>,
    /// 区域松量/厚度约束。
    pub constraints: Vec<GarmentRegionConstraint>,
    /// 关节区错误投射检查。
    pub projection_guards: Vec<JointProjectionGuard>,
}

/// 规则求值后的读数。
#[derive(Debug, Clone, PartialEq)]
pub struct GarmentRulesResult {
    /// 刚性扣件实际位置。
    pub fasteners: Vec<FastenerPlacement>,
    /// 已检查的区域层读数。
    pub readings: Vec<RegionConstraintReading>,
}

fn add_axes(anchor: [f32; 3], axes: [[f32; 3]; 3], local: [f32; 3]) -> [f32; 3] {
    let mut point = anchor;
    for axis in 0..3 {
        for component in 0..3 {
            point[component] += axes[axis][component] * local[axis];
        }
    }
    point
}

/// 校验并求值一份服装适配附加规则。
///
/// 过期贴合（版型、修订、拓扑或身体修订不一致）、重复扣件名、未知区域/锚点、
/// 约束越界或关节区错误投射都会被拒绝并带出具体名称与读数。
pub fn evaluate_garment_rules(
    body: &BodyMap,
    pattern: &GarmentPattern,
    fitted: &FittedGarment,
    rules: &GarmentFitRules,
) -> Result<GarmentRulesResult, Error> {
    if fitted.pattern != pattern.id || fitted.pattern_revision != pattern.revision {
        return Err(Error::invalid_input(format!(
            "garment rules: fitted result `{}` revision `{}` is stale for pattern `{}` revision `{}`",
            fitted.pattern, fitted.pattern_revision, pattern.id, pattern.revision
        ))
        .with_context("pattern", pattern.id.clone()));
    }
    if fitted.topology != body.topology || fitted.body_revision != body.revision {
        return Err(Error::invalid_input(format!(
            "garment rules: fitted result topology `{}` revision `{}` is stale for body `{}` revision `{}`",
            fitted.topology, fitted.body_revision, body.topology, body.revision
        ))
        .with_context("topology", body.topology.clone()));
    }
    let anchors: BTreeMap<&str, &crate::garment::FittedAnchor> = fitted
        .anchors
        .iter()
        .map(|anchor| (anchor.name.as_str(), anchor))
        .collect();

    let mut seen_fasteners = BTreeSet::new();
    let mut fasteners = Vec::with_capacity(rules.fasteners.len());
    for fastener in &rules.fasteners {
        if fastener.name.is_empty() {
            return Err(Error::invalid_input("garment rules: fastener name is empty"));
        }
        if !seen_fasteners.insert(fastener.name.as_str()) {
            return Err(Error::invalid_input(format!(
                "garment rules: fastener `{}` is declared more than once",
                fastener.name
            )));
        }
        if fastener.local_mm.iter().any(|value| !value.is_finite()) {
            return Err(Error::invalid_input(format!(
                "garment rules: fastener `{}` local offset is not finite",
                fastener.name
            )));
        }
        let Some(anchor) = anchors.get(fastener.anchor.as_str()) else {
            return Err(Error::invalid_input(format!(
                "garment rules: fastener `{}` names missing fitted anchor `{}`",
                fastener.name, fastener.anchor
            ))
            .with_context("anchor", fastener.anchor.clone()));
        };
        fasteners.push(FastenerPlacement {
            name: fastener.name.clone(),
            anchor: fastener.anchor.clone(),
            point: add_axes(anchor.point, anchor.axes, fastener.local_mm),
            axes: anchor.axes,
        });
    }

    let mut layers_by_region: BTreeMap<&str, Vec<&crate::garment::FittedRegion>> = BTreeMap::new();
    for region in &fitted.regions {
        layers_by_region.entry(region.region.as_str()).or_default().push(region);
    }
    for layers in layers_by_region.values_mut() {
        layers.sort_by_key(|layer| layer.order);
    }
    let mut readings: Vec<RegionConstraintReading> = Vec::new();
    let mut reading_keys: BTreeSet<(&str, u32)> = BTreeSet::new();
    for constraint in &rules.constraints {
        let Some(layers) = layers_by_region.get(constraint.region.as_str()) else {
            return Err(Error::invalid_input(format!(
                "garment rules: constraint names region `{}` without fitted layers",
                constraint.region
            ))
            .with_context("region", constraint.region.clone()));
        };
        let Some(body_region) = body.regions.get(&constraint.region) else {
            return Err(Error::invalid_input(format!(
                "garment rules: constraint region `{}` is missing from body `{}`",
                constraint.region, body.topology
            ))
            .with_context("region", constraint.region.clone()));
        };
        for bound in [
            constraint.min_thickness_mm,
            constraint.max_thickness_mm,
            constraint.min_ease_mm,
            constraint.max_ease_mm,
        ] {
            if let Some(value) = bound
                && !value.is_finite()
            {
                return Err(Error::invalid_input(format!(
                    "garment rules: constraint on region `{}` has a non-finite bound",
                    constraint.region
                )));
            }
        }
        if let (Some(min), Some(max)) = (constraint.min_thickness_mm, constraint.max_thickness_mm)
            && min > max
        {
            return Err(Error::invalid_input(format!(
                "garment rules: constraint on region `{}` has min thickness above max",
                constraint.region
            )));
        }
        if let (Some(min), Some(max)) = (constraint.min_ease_mm, constraint.max_ease_mm)
            && min > max
        {
            return Err(Error::invalid_input(format!(
                "garment rules: constraint on region `{}` has min ease above max",
                constraint.region
            )));
        }
        let mut previous = body_region.radius_mm;
        let mut matched = false;
        for layer in layers {
            let ease = layer.inner_mm - previous;
            let thickness = layer.outer_mm - layer.inner_mm;
            previous = layer.outer_mm;
            let selected = constraint.order.is_none_or(|order| order == layer.order);
            if !selected {
                continue;
            }
            matched = true;
            if let Some(min) = constraint.min_thickness_mm
                && thickness < min
            {
                return Err(Error::invalid_input(format!(
                    "garment rules: region `{}` layer {} thickness {thickness} mm is below minimum {min} mm",
                    constraint.region, layer.order
                ))
                .with_context("region", constraint.region.clone()));
            }
            if let Some(max) = constraint.max_thickness_mm
                && thickness > max
            {
                return Err(Error::invalid_input(format!(
                    "garment rules: region `{}` layer {} thickness {thickness} mm is above maximum {max} mm",
                    constraint.region, layer.order
                ))
                .with_context("region", constraint.region.clone()));
            }
            if let Some(min) = constraint.min_ease_mm
                && ease < min
            {
                return Err(Error::invalid_input(format!(
                    "garment rules: region `{}` layer {} ease {ease} mm is below minimum {min} mm",
                    constraint.region, layer.order
                ))
                .with_context("region", constraint.region.clone()));
            }
            if let Some(max) = constraint.max_ease_mm
                && ease > max
            {
                return Err(Error::invalid_input(format!(
                    "garment rules: region `{}` layer {} ease {ease} mm is above maximum {max} mm",
                    constraint.region, layer.order
                ))
                .with_context("region", constraint.region.clone()));
            }
            if reading_keys.insert((layer.region.as_str(), layer.order)) {
                readings.push(RegionConstraintReading {
                    region: layer.region.clone(),
                    order: layer.order,
                    ease_mm: ease,
                    thickness_mm: thickness,
                });
            }
        }
        if !matched {
            return Err(Error::invalid_input(format!(
                "garment rules: constraint names missing layer on region `{}`",
                constraint.region
            ))
            .with_context("region", constraint.region.clone()));
        }
    }

    for guard in &rules.projection_guards {
        let Some(joint) = body.regions.get(&guard.joint_region) else {
            return Err(Error::invalid_input(format!(
                "garment rules: projection guard names missing joint region `{}`",
                guard.joint_region
            ))
            .with_context("region", guard.joint_region.clone()));
        };
        if !guard.radius_mm.is_finite() || guard.radius_mm <= 0.0 {
            return Err(Error::invalid_input(format!(
                "garment rules: projection guard on `{}` needs a positive finite radius",
                guard.joint_region
            )));
        }
        for anchor_name in &guard.forbidden_anchors {
            let Some(anchor) = anchors.get(anchor_name.as_str()) else {
                return Err(Error::invalid_input(format!(
                    "garment rules: projection guard on `{}` names missing fitted anchor `{anchor_name}`",
                    guard.joint_region
                ))
                .with_context("anchor", anchor_name.clone()));
            };
            let distance = ((anchor.point[0] - joint.anchor[0]).powi(2)
                + (anchor.point[1] - joint.anchor[1]).powi(2)
                + (anchor.point[2] - joint.anchor[2]).powi(2))
            .sqrt();
            if distance <= guard.radius_mm {
                return Err(Error::invalid_input(format!(
                    "garment rules: anchor `{anchor_name}` projects into joint region `{}` at {distance} mm (guard {} mm): {}",
                    guard.joint_region, guard.radius_mm, guard.reason
                ))
                .with_context("anchor", anchor_name.clone())
                .with_context("region", guard.joint_region.clone()));
            }
        }
    }

    Ok(GarmentRulesResult { fasteners, readings })
}

/// Closed body triangle mesh used to check whether a fitted garment pokes into
/// the body once that body is shown again.
#[derive(Debug, Clone, PartialEq)]
pub struct GarmentBodyMesh {
    /// Body vertices in millimetres.
    pub positions: Vec<[f32; 3]>,
    /// Closed body triangles.
    pub triangles: Vec<[u32; 3]>,
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// Returns garment vertex indices that lie inside the closed body mesh.
///
/// The parity test uses one non-axis ray so vertices aligned to a body edge do
/// not flip the count. This is the check run when a hidden body is restored:
/// zero indices means no fitted vertex is trapped inside the body.
///
/// # Errors
/// Refuses a body mesh that references missing vertices or is empty.
pub fn garment_vertices_inside_body(body: &GarmentBodyMesh, garment: &[[f32; 3]]) -> Result<Vec<u32>, Error> {
    if body.triangles.is_empty() {
        return Err(Error::invalid_input("garment body mesh has no triangles"));
    }
    for (index, triangle) in body.triangles.iter().enumerate() {
        if triangle.iter().any(|corner| *corner as usize >= body.positions.len()) {
            return Err(Error::invalid_input(format!(
                "garment body triangle {index} references a missing vertex"
            )));
        }
        let a = body.positions[triangle[0] as usize];
        let b = body.positions[triangle[1] as usize];
        let c = body.positions[triangle[2] as usize];
        if [a, b, c].iter().any(|point| point.iter().any(|value| !value.is_finite())) {
            return Err(Error::invalid_input(format!("garment body triangle {index} is not finite")));
        }
    }
    // A fixed irrational-ish direction avoids axis-aligned edges and flats.
    let direction = [1.0, 0.000_137, 0.000_291];
    let epsilon = 1e-6;
    let mut inside = Vec::new();
    for (vertex, point) in garment.iter().enumerate() {
        if point.iter().any(|value| !value.is_finite()) {
            return Err(Error::invalid_input(format!("garment vertex {vertex} is not finite")));
        }
        let mut crossings = 0u32;
        for triangle in &body.triangles {
            let a = body.positions[triangle[0] as usize];
            let b = body.positions[triangle[1] as usize];
            let c = body.positions[triangle[2] as usize];
            let e1 = sub(b, a);
            let e2 = sub(c, a);
            let h = cross(direction, e2);
            let det = dot(e1, h);
            if det.abs() < epsilon {
                continue;
            }
            let inverse = 1.0 / det;
            let s = sub(*point, a);
            let u = inverse * dot(s, h);
            if !(0.0..=1.0).contains(&u) {
                continue;
            }
            let q = cross(s, e1);
            let v = inverse * dot(direction, q);
            if v < 0.0 || u + v > 1.0 {
                continue;
            }
            let t = inverse * dot(e2, q);
            if t > epsilon {
                crossings += 1;
            }
        }
        if crossings % 2 == 1 {
            inside.push(vertex as u32);
        }
    }
    Ok(inside)
}

#[cfg(test)]
mod penestration_tests {
    use super::*;

    #[test]
    fn restoring_a_hidden_body_finds_a_trapped_garment_vertex() {
        let body = GarmentBodyMesh {
            positions: vec![[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [0.0, 4.0, 0.0], [0.0, 0.0, 4.0]],
            triangles: vec![[0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]],
        };
        let inside = garment_vertices_inside_body(&body, &[[0.5, 0.5, 0.5], [2.0, 2.0, 2.0], [1.0, 1.0, 1.0]])
            .expect("parity test");
        assert_eq!(inside, vec![0, 2]);
        let moved = garment_vertices_inside_body(&body, &[[4.2, 0.2, 0.2]]).expect("outside");
        assert!(moved.is_empty());
    }
}