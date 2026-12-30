//! Persistent author-side construction records.
//!
//! A construction record is the editable source of one mesh definition:
//! named parameters plus an ordered operation list. The evaluated mesh stays
//! in the neutral document as a cache/result; changing a parameter re-evaluates
//! the source without losing the author's operations.
//!
//! The module owns only the data contract and JSON form. Geometry evaluation
//! lives in `open3d-modeling` so this crate stays free of mesh algorithms.

use std::collections::BTreeMap;

use media_types::Error;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::deform::ProjectDeform;
use crate::hairstyle::ProjectHairstyle;

/// One author-side construction graph extension of a document.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Construction {
    /// Source records keyed by the definition id they evaluate into.
    #[serde(default)]
    pub definitions: BTreeMap<u32, ConstructionDefinition>,
    /// Optional saved deformation asset library and its current identity readings.
    #[serde(default)]
    pub deform: Option<ProjectDeform>,
    /// Optional saved hairstyle asset document and mount state.
    #[serde(default)]
    pub hairstyle: Option<ProjectHairstyle>,
}

impl Construction {
    /// Whether the document carries no construction source records or deformation library.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.definitions.is_empty() && self.deform.is_none() && self.hairstyle.is_none()
    }

    /// Decodes the additive `construction` member.
    ///
    /// # Errors
    /// Returns `invalid_input` when the JSON shape or a parameter/expression
    /// value is invalid.
    pub fn from_json_value(value: Option<&Value>) -> Result<Self, Error> {
        let Some(value) = value else {
            return Ok(Self::default());
        };
        let construction: Self =
            serde_json::from_value(value.clone()).map_err(|error| Error::invalid_input(format!("construction: {error}")))?;
        construction.validate()?;
        Ok(construction)
    }

    /// Canonical JSON text of this extension.
    ///
    /// # Errors
    /// Returns `invalid_input` if the record cannot be serialized.
    pub fn to_json_text(&self) -> Result<String, Error> {
        serde_json::to_string(self).map_err(|error| Error::invalid_input(format!("construction: {error}")))
    }

    /// Validates parameter names, ranges and operation references.
    ///
    /// # Errors
    /// Returns a descriptive `invalid_input` error.
    pub fn validate(&self) -> Result<(), Error> {
        if let Some(deform) = &self.deform {
            deform.validate()?;
        }
        if let Some(hairstyle) = &self.hairstyle {
            hairstyle.validate()?;
        }
        for (definition, record) in &self.definitions {
            if record.name.trim().is_empty() {
                return Err(Error::invalid_input(format!("construction {definition}: definition name is empty")));
            }
            if record.operations.is_empty() {
                return Err(Error::invalid_input(format!("construction {definition}: operations are empty")));
            }
            let mut parameters = BTreeMap::new();
            for parameter in &record.parameters {
                if parameter.name.trim().is_empty() {
                    return Err(Error::invalid_input(format!("construction {definition}: parameter name is empty")));
                }
                if parameters.insert(parameter.name.as_str(), parameter).is_some() {
                    return Err(Error::invalid_input(format!(
                        "construction {definition}: parameter `{}` is declared more than once",
                        parameter.name
                    )));
                }
                if !parameter.value.is_finite() || !parameter.min.is_finite() || !parameter.max.is_finite() {
                    return Err(Error::invalid_input(format!(
                        "construction {definition}: parameter `{}` has a non-finite value or range",
                        parameter.name
                    )));
                }
                if parameter.min > parameter.max || parameter.value < parameter.min || parameter.value > parameter.max {
                    return Err(Error::invalid_input(format!(
                        "construction {definition}: parameter `{}` value {} is outside {}..{}",
                        parameter.name, parameter.value, parameter.min, parameter.max
                    )));
                }
            }
            if record.version != 1 {
                return Err(Error::invalid_input(format!(
                    "construction {definition}: unsupported source version {} (expected 1)",
                    record.version
                )));
            }
            if record.name.trim().is_empty() {
                return Err(Error::invalid_input(format!("construction {definition}: name must not be empty")));
            }
            for (set, members) in &record.selection_sets {
                if let Some(pair) = members.windows(2).find(|pair| pair[0] >= pair[1]) {
                    return Err(Error::invalid_input(format!(
                        "construction {definition}: selection set `{set}` must be strictly increasing without duplicates ({} then {})",
                        pair[0], pair[1]
                    )));
                }
            }
            for (index, operation) in record.operations.iter().enumerate() {
                for expression in operation.expressions() {
                    for name in expression.terms.keys() {
                        if !parameters.contains_key(name.as_str()) {
                            return Err(Error::invalid_input(format!(
                                "construction {definition}: operation {index} references unknown parameter `{name}`"
                            )));
                        }
                    }
                }
            }
            for (set, members) in &record.selection_sets {
                if let Some(index) = members.iter().find(|&&member| member as usize >= record.operations.len()) {
                    return Err(Error::invalid_input(format!(
                        "construction {definition}: selection set `{set}` references missing operation {index} of {}",
                        record.operations.len()
                    )));
                }
            }
        }
        Ok(())
    }
}

/// One persisted construction definition.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConstructionDefinition {
    /// Display name of the authored part.
    pub name: String,
    /// Named dimensions and their allowed ranges.
    pub parameters: Vec<ConstructionParameter>,
    /// Ordered author operations.
    pub operations: Vec<ConstructionOperation>,
    /// Source schema version; currently one.
    #[serde(default = "default_version")]
    pub version: u32,
    /// Optional local placement of the generated definition, in millimetres.
    #[serde(default)]
    pub local_origin: [LinearExpression; 3],
    /// Named sets of operation indexes kept for downstream selection.
    #[serde(default)]
    pub selection_sets: BTreeMap<String, Vec<u32>>,
}

fn default_version() -> u32 {
    1
}

impl ConstructionDefinition {
    /// Value of one parameter by name.
    #[must_use]
    pub fn parameter(&self, name: &str) -> Option<&ConstructionParameter> {
        self.parameters.iter().find(|parameter| parameter.name == name)
    }

    /// Sets one parameter after checking its range and returns the new value.
    ///
    /// # Errors
    /// Returns `invalid_input` when the parameter is unknown, non-finite or
    /// outside its declared range.
    pub fn set_parameter(&mut self, name: &str, value: f32) -> Result<f32, Error> {
        if !value.is_finite() {
            return Err(Error::invalid_input(format!("construction `{}`: parameter `{name}` is not finite", self.name)));
        }
        let Some(parameter) = self.parameters.iter_mut().find(|parameter| parameter.name == name) else {
            return Err(Error::invalid_input(format!("construction `{}`: unknown parameter `{name}`", self.name)));
        };
        if value < parameter.min || value > parameter.max {
            return Err(Error::invalid_input(format!(
                "construction `{}`: parameter `{name}` value {value} is outside {}..{}",
                self.name, parameter.min, parameter.max
            )));
        }
        parameter.value = value;
        Ok(value)
    }

    /// Replaces one authored operation in place.
    ///
    /// # Errors
    /// Returns `invalid_input` when the operation index does not exist, or when
    /// a selection set still references the slot and the replacement changes the
    /// operation kind. Callers must resolve the selection set first instead of
    /// silently keeping a stale semantic reference at the same index.
    pub fn replace_operation(&mut self, index: u32, operation: ConstructionOperation) -> Result<(), Error> {
        let count = self.operations.len();
        let current = self.operations.get(index as usize).ok_or_else(|| {
            Error::invalid_input(format!(
                "construction `{}`: operation {index} does not exist ({count} operations)",
                self.name
            ))
        })?;
        if std::mem::discriminant(current) != std::mem::discriminant(&operation)
            && let Some((set, _)) = self.selection_sets.iter().find(|(_, members)| members.contains(&index))
        {
            return Err(Error::invalid_input(format!(
                "construction `{}`: cannot replace operation {index} with a different kind; selection set `{set}` still references it; update the selection set first",
                self.name
            )));
        }
        *self.operations.get_mut(index as usize).expect("checked operation slot") = operation;
        Ok(())
    }

    /// Removes one authored operation and shifts higher selection-set indexes.
    ///
    /// # Errors
    /// Returns `invalid_input` when the index does not exist or a selection set
    /// still references the removed operation; callers must resolve that
    /// conflict instead of receiving a silently truncated set.
    pub fn remove_operation(&mut self, index: u32) -> Result<(), Error> {
        if index as usize >= self.operations.len() {
            return Err(Error::invalid_input(format!(
                "construction `{}`: operation {index} does not exist ({} operations)",
                self.name,
                self.operations.len()
            )));
        }
        if let Some((set, _)) = self.selection_sets.iter().find(|(_, members)| members.contains(&index)) {
            return Err(Error::invalid_input(format!(
                "construction `{}`: cannot remove operation {index}; selection set `{set}` still references it",
                self.name
            )));
        }
        self.operations.remove(index as usize);
        for members in self.selection_sets.values_mut() {
            for member in members {
                if *member > index {
                    *member -= 1;
                }
            }
        }
        Ok(())
    }

    /// Replaces the named selection sets after validating strict ascending order.
    ///
    /// # Errors
    /// Returns `invalid_input` for duplicate or descending operation indexes.
    pub fn set_selection_sets(&mut self, selection_sets: BTreeMap<String, Vec<u32>>) -> Result<(), Error> {
        for (set, members) in &selection_sets {
            if let Some(pair) = members.windows(2).find(|pair| pair[0] >= pair[1]) {
                return Err(Error::invalid_input(format!(
                    "construction `{}`: selection set `{set}` must be strictly increasing without duplicates ({} then {})",
                    self.name, pair[0], pair[1]
                )));
            }
        }
        self.selection_sets = selection_sets;
        Ok(())
    }
}

/// One named scalar parameter with unit and inclusive range.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConstructionParameter {
    /// Author-facing parameter name.
    pub name: String,
    /// Current value.
    pub value: f32,
    /// Inclusive lower bound.
    pub min: f32,
    /// Inclusive upper bound.
    pub max: f32,
    /// Unit label (`mm`, `deg`, or empty for unitless).
    #[serde(default)]
    pub unit: String,
}

/// A linear expression `constant + sum(terms[name] * parameter[name])`.
///
/// Linear dimensions cover the first parametric modeling contract; a future
/// nonlinear expression variant must stay an explicit operation input rather
/// than being folded into a cached mesh.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinearExpression {
    /// Constant term.
    #[serde(default)]
    pub constant: f32,
    /// Coefficient per declared parameter.
    #[serde(default)]
    pub terms: BTreeMap<String, f32>,
}

impl LinearExpression {
    /// A constant expression.
    #[must_use]
    pub fn constant(value: f32) -> Self {
        Self { constant: value, terms: BTreeMap::new() }
    }

    /// A single-parameter expression with scale one.
    #[must_use]
    pub fn parameter(name: &str) -> Self {
        Self { constant: 0.0, terms: BTreeMap::from([(name.to_owned(), 1.0)]) }
    }

    /// `scale * parameter + constant`.
    #[must_use]
    pub fn scaled(name: &str, scale: f32, constant: f32) -> Self {
        Self { constant, terms: BTreeMap::from([(name.to_owned(), scale)]) }
    }

    /// Evaluates the expression against a parameter value map.
    ///
    /// # Errors
    /// Refuses unknown parameters and non-finite results.
    pub fn evaluate(&self, values: &BTreeMap<&str, f32>) -> Result<f32, Error> {
        let mut result = self.constant;
        for (name, coefficient) in &self.terms {
            let Some(value) = values.get(name.as_str()) else {
                return Err(Error::invalid_input(format!("construction: unknown parameter `{name}`")));
            };
            result += coefficient * value;
        }
        if result.is_finite() {
            Ok(result)
        }
        else {
            Err(Error::invalid_input("construction: expression evaluated to a non-finite value"))
        }
    }
}

/// One author operation in a construction definition.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ConstructionOperation {
    /// A centred rectangular solid with parametric extents and centre.
    Box {
        /// Extent on x, y and z.
        size: [LinearExpression; 3],
        /// Centre in local millimetres.
        #[serde(default)]
        center: [LinearExpression; 3],
    },
    /// A solid or hollow cylinder centred on a local point.
    Cylinder {
        /// Outer radius.
        radius: LinearExpression,
        /// Optional inner radius; positive values make a closed tube.
        #[serde(default)]
        inner_radius: Option<LinearExpression>,
        /// Height along the cylinder axis.
        height: LinearExpression,
        /// Centre in local millimetres.
        #[serde(default)]
        center: [LinearExpression; 3],
        /// Axis: `x`, `y` or `z`.
        #[serde(default = "default_axis")]
        axis: String,
        /// Radial segments; at least three.
        #[serde(default = "default_segments")]
        segments: u32,
    },
    /// A rectangular through-cut in the preceding box along one axis. Through-cuts
    /// and pockets may be stacked on one body; rectangular stacks use the exact
    /// axis grid and circular or mixed stacks use BSP solid subtraction.
    CutBoxThrough {
        /// Axis the cutter passes through: `x`, `y` or `z`.
        axis: String,
        /// Lower corner in the plane perpendicular to `axis` (x/y, y/z or z/x).
        min: [LinearExpression; 2],
        /// Upper corner in the same plane.
        max: [LinearExpression; 2],
    },
    /// A rectangular pocket cut into one face of the preceding box without
    /// passing through the opposite face.
    CutBoxBlind {
        /// Axis normal to the pocketed face: `x`, `y` or `z`.
        axis: String,
        /// Which box face is opened: `min` (negative axis side) or `max`.
        side: String,
        /// Lower corner in the plane perpendicular to `axis` (x/y, y/z or z/x).
        min: [LinearExpression; 2],
        /// Upper corner in the same plane.
        max: [LinearExpression; 2],
        /// Pocket depth inward from the opened face in millimetres.
        depth: LinearExpression,
    },
    /// A circular blind pocket cut into one face of the preceding box.
    CutCylinderBlind {
        /// Axis normal to the pocketed face: `x`, `y` or `z`.
        axis: String,
        /// Which box face is opened: `min` or `max`.
        side: String,
        /// Circle centre in the plane perpendicular to `axis` (x/y, y/z or z/x).
        center: [LinearExpression; 2],
        /// Circle radius in millimetres.
        radius: LinearExpression,
        /// Pocket depth inward from the opened face in millimetres.
        depth: LinearExpression,
        /// Circular polygonal approximation segment count; defaults to 64.
        #[serde(default = "default_segments_circle")]
        segments: u32,
    },
    /// A circular through-cut inside the preceding box along one axis.
    CutCylinderThrough {
        /// Box-local axis perpendicular to the circular opening.
        axis: String,
        /// Circle centre in the plane perpendicular to the chosen axis.
        center: [LinearExpression; 2],
        /// Opening radius in millimetres.
        radius: LinearExpression,
        /// Number of polygon segments around the circle.
        #[serde(default = "default_segments_circle")]
        segments: u32,
    },
    /// Trims the preceding additive body to the intersection with an
    /// axis-aligned box using BSP solid intersection. It applies before any
    /// following chamfer; several trim boxes intersect in sequence.
    IntersectBox {
        /// Trim box extents in millimetres.
        size: [LinearExpression; 3],
        /// Trim box centre in local millimetres.
        #[serde(default)]
        center: [LinearExpression; 3],
    },
    /// A single-segment chamfer applied to the preceding box after its cuts.
    /// Without `edges`, a single-cut box chamfers every edge of the cut mesh;
    /// after stacked cuts the outer blank box is chamfered before subtracting
    /// the cutters, so cut rims stay sharp. `edges` selects a closed boundary
    /// loop on the evaluated single-cut mesh and is refused for stacked cuts.
    Chamfer {
        /// Chamfer width in millimetres.
        width: LinearExpression,
        /// Segment count; only one segment (a chamfer) is implemented.
        #[serde(default = "default_segments_chamfer")]
        segments: u32,
        /// Optional evaluated-mesh vertex pairs selecting boundary edges to
        /// chamfer. Omitted means every edge. Open selections that would tear
        /// the closed body are refused by the evaluator.
        #[serde(default)]
        edges: Option<Vec<[u32; 2]>>,
    },
    /// Applies a general BSP solid boolean between the preceding additive body
    /// and an independently evaluated nested construction. Evaluated after
    /// cuts and `intersectBox` trims. Several booleans on one body apply in
    /// order. A chamfer on a boolean-modified body is refused for now because
    /// BSP output does not carry shared bevel topology.
    Boolean {
        /// `union`, `subtract` or `intersect`.
        operation: String,
        /// Nested construction operations evaluated with the same parameters
        /// and local origin.
        operations: Vec<ConstructionOperation>,
    },
    /// Sweeps a closed two-dimensional profile along a three-dimensional path.
    Sweep {
        /// Path points in local millimetres.
        path: Vec<[LinearExpression; 3]>,
        /// Closed outline in profile space.
        profile: Vec<[f32; 2]>,
    },
    /// Lofts through ordered, equally sampled closed section rings.
    Loft {
        /// Ordered section rings.
        sections: Vec<Vec<[LinearExpression; 3]>>,
    },
}

fn default_axis() -> String {
    "z".to_owned()
}

fn default_segments() -> u32 {
    24
}

fn default_segments_chamfer() -> u32 {
    1
}

fn default_segments_circle() -> u32 {
    64
}

impl ConstructionOperation {
    /// All expressions carried by this operation.
    pub fn expressions(&self) -> Vec<&LinearExpression> {
        let mut expressions = Vec::new();
        match self {
            Self::Box { size, center } => {
                expressions.extend(size.iter());
                expressions.extend(center.iter());
            }
            Self::Cylinder { radius, inner_radius, height, center, .. } => {
                expressions.push(radius);
                if let Some(inner) = inner_radius {
                    expressions.push(inner);
                }
                expressions.push(height);
                expressions.extend(center.iter());
            }
            Self::CutBoxThrough { min, max, .. } => {
                expressions.extend(min.iter());
                expressions.extend(max.iter());
            }
            Self::CutBoxBlind { min, max, depth, .. } => {
                expressions.extend(min.iter());
                expressions.extend(max.iter());
                expressions.push(depth);
            }
            Self::CutCylinderBlind { center, radius, depth, .. } => {
                expressions.extend(center.iter());
                expressions.push(radius);
                expressions.push(depth);
            }
            Self::Chamfer { width, .. } => expressions.push(width),
            Self::IntersectBox { size, center } => {
                expressions.extend(size.iter());
                expressions.extend(center.iter());
            }
            Self::Boolean { operations, .. } => {
                for operation in operations {
                    expressions.extend(operation.expressions());
                }
            }
            Self::CutCylinderThrough { center, radius, .. } => {
                expressions.extend(center.iter());
                expressions.push(radius);
            }
            Self::Sweep { path, .. } => {
                for point in path {
                    expressions.extend(point.iter());
                }
            }
            Self::Loft { sections } => {
                for section in sections {
                    for point in section {
                        expressions.extend(point.iter());
                    }
                }
            }
        }
        expressions
    }
}