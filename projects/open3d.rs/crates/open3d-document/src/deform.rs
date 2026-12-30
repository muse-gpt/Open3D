//! Persistent deformation asset library data and validation.
//!
//! Positive and negative displacement ends stay separate; each source vertex
//! maps explicitly to its render vertex. The evaluator lives in
//! `open3d-modeling`; this module owns the saved JSON contract.

use std::collections::{BTreeMap, BTreeSet};

use media_types::Error;
use serde::{Deserialize, Serialize};

/// Semantic channel a deformation parameter belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeformScope {
    /// Body proportions.
    BodyProportion,
    /// Identity differences.
    Identity,
    /// Expression calibration.
    ExpressionCalibration,
    /// Current performance.
    Performance,
}

impl DeformScope {
    /// Stable wire name.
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

/// One signed-end deformation parameter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeformParameter {
    /// Unique parameter name.
    pub name: String,
    /// Unit such as `mm`, `deg` or `ratio`.
    pub unit: String,
    /// Semantic scope.
    pub scope: DeformScope,
    /// Inclusive allowed range.
    pub range: [f32; 2],
    /// Default reading.
    pub default: f32,
    /// Positive endpoint offsets in source-vertex order.
    pub positive: Vec<[f32; 3]>,
    /// Negative endpoint offsets in source-vertex order.
    pub negative: Vec<[f32; 3]>,
    /// Source vertex to render vertex mapping.
    pub source_to_render: Vec<u32>,
}

/// Joint sum constraint on two parameter readings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeformJointLimit {
    /// First parameter name.
    pub a: String,
    /// Second parameter name.
    pub b: String,
    /// Inclusive lower bound on `a + b`.
    pub min_sum: f32,
    /// Inclusive upper bound on `a + b`.
    pub max_sum: f32,
}

/// Reusable deformation asset library.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeformLibrary {
    /// Library name.
    pub name: String,
    /// Render vertex count.
    pub render_vertex_count: u32,
    /// Parameter declarations.
    pub parameters: Vec<DeformParameter>,
    /// Joint sum constraints.
    #[serde(default)]
    pub joint_limits: Vec<DeformJointLimit>,
    /// Locked render vertices.
    #[serde(default)]
    pub locked_vertices: Vec<u32>,
}

impl DeformLibrary {
    /// Validates names, ranges, mapping bounds and finite offsets.
    ///
    /// # Errors
    /// Returns `invalid_input` naming the invalid parameter or limit.
    pub fn validate(&self) -> Result<(), Error> {
        let render_count = self.render_vertex_count as usize;
        let mut names: BTreeSet<&str> = BTreeSet::new();
        for parameter in &self.parameters {
            if parameter.name.is_empty() {
                return Err(Error::invalid_input("deform library: parameter name is empty"));
            }
            if !names.insert(parameter.name.as_str()) {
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
                        parameter.name, self.render_vertex_count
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
        for limit in &self.joint_limits {
            if !names.contains(limit.a.as_str()) || !names.contains(limit.b.as_str()) {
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
        for &locked in &self.locked_vertices {
            if locked as usize >= render_count {
                return Err(Error::invalid_input(format!(
                    "deform library locks render vertex {locked} outside {render_count}"
                )));
            }
        }
        Ok(())
    }
}

/// One parameter reading supplied to evaluation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeformSetting {
    /// Parameter name.
    pub name: String,
    /// Reading.
    pub value: f32,
}

/// A library saved in a project together with its current identity readings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDeform {
    /// Saved deformation asset library.
    pub library: DeformLibrary,
    /// Non-default parameter readings by name.
    #[serde(default)]
    pub values: BTreeMap<String, f32>,
}

impl ProjectDeform {
    /// Validates the library, saved readings and joint constraints.
    ///
    /// # Errors
    /// Returns `invalid_input` on any out-of-range or unknown reading.
    pub fn validate(&self) -> Result<(), Error> {
        self.library.validate()?;
        let mut merged: BTreeMap<&str, f32> = self
            .library
            .parameters
            .iter()
            .map(|parameter| (parameter.name.as_str(), parameter.default))
            .collect();
        for (name, value) in &self.values {
            let Some(parameter) = self.library.parameters.iter().find(|parameter| parameter.name == *name) else {
                return Err(Error::invalid_input(format!(
                    "deform project setting names the unknown parameter `{name}`"
                )));
            };
            if !value.is_finite() || *value < parameter.range[0] || *value > parameter.range[1] {
                return Err(Error::invalid_input(format!(
                    "deform parameter `{}` value {} is outside range {}..={}",
                    parameter.name, value, parameter.range[0], parameter.range[1]
                )));
            }
            merged.insert(parameter.name.as_str(), *value);
        }
        for limit in &self.library.joint_limits {
            let a = merged[limit.a.as_str()];
            let b = merged[limit.b.as_str()];
            let sum = a + b;
            if sum < limit.min_sum || sum > limit.max_sum {
                return Err(Error::invalid_input(format!(
                    "deform parameters `{}` = {a} and `{}` = {b} sum to {sum}, outside joint limit {}..={}",
                    limit.a, limit.b, limit.min_sum, limit.max_sum
                )));
            }
        }
        Ok(())
    }
}