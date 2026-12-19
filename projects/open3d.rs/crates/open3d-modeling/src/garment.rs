//! Shared garment fitting over semantic body regions: one family interface,
//! one body mapping per topology, one garment pattern, derived fits only.
//!
//! A fit never writes back to the body or the pattern. Fitting the same pattern
//! to another topology or another identity produces a new derived result from
//! the declared region maps and measurements; there is no per-character garment
//! branch or copied source.

use std::collections::{BTreeMap, BTreeSet};

use media_types::Error;

/// One semantic body region on the shared family interface.
#[derive(Debug, Clone, PartialEq)]
pub struct RegionSample {
    /// Public anchor position in millimetres.
    pub anchor: [f32; 3],
    /// Outward frame axes; `x` is across, `y` is up, `z` points out of the body.
    pub axes: [[f32; 3]; 3],
    /// Local radius from the body centreline, in millimetres.
    pub radius_mm: f32,
}

/// One body's mapping onto the shared semantic interface.
#[derive(Debug, Clone, PartialEq)]
pub struct BodyMap {
    /// Topology id; two bodies sharing one garment may differ here.
    pub topology: String,
    /// Source revision of this mapping.
    pub revision: String,
    /// Vertex count of the source mesh, reported for traceability.
    pub vertex_count: usize,
    /// Semantic region samples keyed by region name.
    pub regions: BTreeMap<String, RegionSample>,
    /// Body measurements keyed by measurement name, in millimetres or ratios.
    pub measurements: BTreeMap<String, f32>,
}

/// One family-level interface contract.
#[derive(Debug, Clone, PartialEq)]
pub struct BodyFamily {
    /// Family id.
    pub id: String,
    /// Interface version every garment on this family targets.
    pub interface_version: u32,
    /// Regions every body of this family must map.
    pub regions: Vec<String>,
    /// Allowed measurement bounds keyed by measurement name.
    pub measurement_bounds: BTreeMap<String, (f32, f32)>,
    /// Jointly forbidden measurement zones (one combination per measurement pair).
    pub forbidden_measurements: Vec<ForbiddenZone>,
}

/// One jointly forbidden measurement combination.
#[derive(Debug, Clone, PartialEq)]
pub struct ForbiddenZone {
    /// First measurement.
    pub a: String,
    /// Allowed interval of the first measurement inside which the zone applies.
    pub a_range: (f32, f32),
    /// Second measurement.
    pub b: String,
    /// Forbidden interval of the second measurement.
    pub b_range: (f32, f32),
    /// Diagnostic reason.
    pub reason: String,
}

/// One anchor a garment places on a body region.
#[derive(Debug, Clone, PartialEq)]
pub struct AnchorRule {
    /// Anchor name.
    pub name: String,
    /// Body region this anchor binds to.
    pub region: String,
    /// Local offset in the region frame, in millimetres.
    pub offset_mm: [f32; 3],
    /// Optional measurement that scales the offset along a selected axis.
    pub scale_by: Option<MeasurementScale>,
}

/// Linear shoulder measurement scaling for anchors whose span grows with the body.
#[derive(Debug, Clone, PartialEq)]
pub struct MeasurementScale {
    /// Body measurement name.
    pub measurement: String,
    /// Baseline measurement value the offset was authored at.
    pub baseline: f32,
    /// Axis index in the region frame that scales.
    pub axis: usize,
}

/// One fit region a garment covers with ease and thickness.
#[derive(Debug, Clone, PartialEq)]
pub struct FitRegion {
    /// Body region.
    pub region: String,
    /// Inner gap from the next inner envelope, in millimetres.
    pub ease_mm: f32,
    /// Garment thickness, in millimetres.
    pub thickness_mm: f32,
    /// Optional valid interval for the resulting inner envelope.
    pub inner_range_mm: Option<(f32, f32)>,
    /// Layer order from inner to outer.
    pub order: u32,
}

/// One garment pattern shared by every body of a family.
#[derive(Debug, Clone, PartialEq)]
pub struct GarmentPattern {
    /// Stable garment source id.
    pub id: String,
    /// Content revision.
    pub revision: String,
    /// Family interface version this pattern targets.
    pub interface_version: u32,
    /// Regions the pattern anchors on.
    pub anchors: Vec<AnchorRule>,
    /// Regions the pattern fits.
    pub fit_regions: Vec<FitRegion>,
    /// Regions this garment occupies for mutual exclusion; separate from fitting.
    pub occupies: Vec<String>,
}

/// One derived fitted anchor.
#[derive(Debug, Clone, PartialEq)]
pub struct FittedAnchor {
    /// Anchor name.
    pub name: String,
    /// World position, in millimetres.
    pub point: [f32; 3],
    /// World orientation inherited from the body region frame.
    pub axes: [[f32; 3]; 3],
    /// Body region the anchor follows.
    pub region: String,
}

/// One derived fitted region envelope.
#[derive(Debug, Clone, PartialEq)]
pub struct FittedRegion {
    /// Region name.
    pub region: String,
    /// Layer order.
    pub order: u32,
    /// Inner envelope radius, in millimetres.
    pub inner_mm: f32,
    /// Outer envelope radius, in millimetres.
    pub outer_mm: f32,
}

/// Derived fit of one garment pattern on one body.
#[derive(Debug, Clone, PartialEq)]
pub struct FittedGarment {
    /// Pattern id.
    pub pattern: String,
    /// Pattern revision, recorded as evidence scope.
    pub pattern_revision: String,
    /// Body topology id, recorded as evidence scope.
    pub topology: String,
    /// Body mapping revision.
    pub body_revision: String,
    /// Fitted anchors, in declaration order.
    pub anchors: Vec<FittedAnchor>,
    /// Fitted region envelopes sorted from inner to outer per region.
    pub regions: Vec<FittedRegion>,
}

fn region_determinant(axes: [[f32; 3]; 3]) -> f32 {
    axes[0][0] * (axes[1][1] * axes[2][2] - axes[1][2] * axes[2][1])
        - axes[0][1] * (axes[1][0] * axes[2][2] - axes[1][2] * axes[2][0])
        + axes[0][2] * (axes[1][0] * axes[2][1] - axes[1][1] * axes[2][0])
}

fn validate_body(family: &BodyFamily, body: &BodyMap) -> Result<(), Error> {
    for region in &family.regions {
        if !body.regions.contains_key(region) {
            return Err(Error::invalid_input(format!(
                "body topology `{}` lacks family region `{region}` for family `{}`",
                body.topology, family.id
            ))
            .with_context("topology", body.topology.clone())
            .with_context("region", region.clone()));
        }
    }
    for (name, sample) in &body.regions {
        let finite = sample.anchor.iter().all(|value| value.is_finite())
            && sample.axes.iter().flatten().all(|value| value.is_finite())
            && sample.radius_mm.is_finite()
            && sample.radius_mm > 0.0;
        let determinant = region_determinant(sample.axes);
        if !finite || determinant.abs() <= 1e-5 {
            return Err(Error::invalid_input(format!(
                "body region `{name}` is degenerate: radius {} must be positive, all values finite and frame axes independent (determinant {determinant})",
                sample.radius_mm
            ))
            .with_context("topology", body.topology.clone())
            .with_context("region", name.clone()));
        }
    }
    for (name, value) in &body.measurements {
        if !value.is_finite() {
            return Err(Error::invalid_input(format!("measurement `{name}` must be finite"))
                .with_context("measurement", name.clone()));
        }
        if let Some((min, max)) = family.measurement_bounds.get(name)
            && (*value < *min || *value > *max)
        {
            return Err(Error::invalid_input(format!(
                "measurement `{name}` value {value} is outside the family bounds [{min}, {max}]"
            ))
            .with_context("measurement", name.clone())
            .with_context("value", value.to_string()));
        }
    }
    for zone in &family.forbidden_measurements {
        let a = body.measurements.get(&zone.a).copied();
        let b = body.measurements.get(&zone.b).copied();
        if let (Some(a), Some(b)) = (a, b)
            && a >= zone.a_range.0
            && a <= zone.a_range.1
            && b >= zone.b_range.0
            && b <= zone.b_range.1
        {
            return Err(Error::invalid_input(format!(
                "measurements `{}` = {a} and `{}` = {b} enter a jointly forbidden zone: {}",
                zone.a, zone.b, zone.reason
            ))
            .with_context("measurement", zone.a.clone())
            .with_context("other_measurement", zone.b.clone()));
        }
    }
    Ok(())
}

/// Fits one garment pattern to one body through the family interface.
///
/// The answer is derived: neither body nor pattern is changed. Two topologies
/// mapped onto the same interface produce their own derived fits of the same
/// garment source without any per-character pattern copy.
///
/// # Errors
/// Missing family region, interface version mismatch, out-of-range measurement
/// or a forbidden measurement combination is refused with the offending region
/// or measurement.
pub fn fit_garment(family: &BodyFamily, body: &BodyMap, pattern: &GarmentPattern) -> Result<FittedGarment, Error> {
    validate_body(family, body)?;
    if pattern.interface_version != family.interface_version {
        return Err(Error::invalid_input(format!(
            "garment `{}` targets interface version {}, family `{}` is version {}",
            pattern.id, pattern.interface_version, family.id, family.interface_version
        ))
        .with_context("garment", pattern.id.clone())
        .with_context("interface", pattern.interface_version.to_string()));
    }
    let mut anchor_names = BTreeSet::new();
    let mut anchors = Vec::with_capacity(pattern.anchors.len());
    for rule in &pattern.anchors {
        if !anchor_names.insert(rule.name.as_str()) {
            return Err(Error::invalid_input(format!(
                "garment `{}` declares duplicate anchor `{}`",
                pattern.id, rule.name
            ))
            .with_context("garment", pattern.id.clone())
            .with_context("anchor", rule.name.clone()));
        }
        if rule.offset_mm.iter().any(|value| !value.is_finite()) {
            return Err(Error::invalid_input(format!(
                "garment `{}` anchor `{}` offset must be finite",
                pattern.id, rule.name
            ))
            .with_context("garment", pattern.id.clone())
            .with_context("anchor", rule.name.clone()));
        }
        let Some(region) = body.regions.get(&rule.region) else {
            return Err(Error::invalid_input(format!(
                "garment `{}` anchor `{}` needs missing body region `{}`",
                pattern.id, rule.name, rule.region
            ))
            .with_context("garment", pattern.id.clone())
            .with_context("region", rule.region.clone()));
        };
        let mut local = rule.offset_mm;
        if let Some(scale) = &rule.scale_by {
            let baseline = scale.baseline;
            if scale.axis >= 3 {
                return Err(Error::invalid_input(format!(
                    "garment `{}` anchor `{}` scales axis {} outside the region frame",
                    pattern.id, rule.name, scale.axis
                ))
                .with_context("garment", pattern.id.clone())
                .with_context("anchor", rule.name.clone()));
            }
            if !baseline.is_finite() || baseline <= 0.0 {
                return Err(Error::invalid_input(format!("measurement `{}` baseline must be positive", scale.measurement))
                    .with_context("garment", pattern.id.clone())
                    .with_context("measurement", scale.measurement.clone()));
            }
            let Some(current) = body.measurements.get(&scale.measurement).copied() else {
                return Err(Error::invalid_input(format!(
                    "garment `{}` anchor `{}` needs missing body measurement `{}`",
                    pattern.id, rule.name, scale.measurement
                ))
                .with_context("garment", pattern.id.clone())
                .with_context("anchor", rule.name.clone())
                .with_context("measurement", scale.measurement.clone()));
            };
            if !current.is_finite() || current <= 0.0 {
                return Err(Error::invalid_input(format!(
                    "measurement `{}` value {current} must be positive for anchor `{}`",
                    scale.measurement, rule.name
                ))
                .with_context("garment", pattern.id.clone())
                .with_context("measurement", scale.measurement.clone()));
            }
            local[scale.axis] *= current / baseline;
        }
        let mut point = region.anchor;
        for axis in 0..3 {
            for component in 0..3 {
                point[component] += region.axes[axis][component] * local[axis];
            }
        }
        anchors.push(FittedAnchor { name: rule.name.clone(), point, axes: region.axes, region: rule.region.clone() });
    }
    let mut by_region: BTreeMap<&str, Vec<&FitRegion>> = BTreeMap::new();
    let mut layer_orders: BTreeSet<(&str, u32)> = BTreeSet::new();
    for fit in &pattern.fit_regions {
        if !fit.ease_mm.is_finite() || !fit.thickness_mm.is_finite() || fit.thickness_mm <= 0.0 {
            return Err(Error::invalid_input(format!(
                "garment `{}` fit on region `{}` needs finite ease and positive thickness",
                pattern.id, fit.region
            ))
            .with_context("garment", pattern.id.clone())
            .with_context("region", fit.region.clone()));
        }
        if !body.regions.contains_key(&fit.region) {
            return Err(Error::invalid_input(format!(
                "garment `{}` fit needs missing body region `{}`",
                pattern.id, fit.region
            ))
            .with_context("garment", pattern.id.clone())
            .with_context("region", fit.region.clone()));
        }
        if !layer_orders.insert((fit.region.as_str(), fit.order)) {
            return Err(Error::invalid_input(format!(
                "garment `{}` declares duplicate layer order {} on region `{}`",
                pattern.id, fit.order, fit.region
            ))
            .with_context("garment", pattern.id.clone())
            .with_context("region", fit.region.clone())
            .with_context("order", fit.order.to_string()));
        }
        by_region.entry(fit.region.as_str()).or_default().push(fit);
    }
    let mut regions = Vec::new();
    for (region_name, mut layers) in by_region {
        layers.sort_by_key(|layer| layer.order);
        let mut outer = body.regions[region_name].radius_mm;
        for layer in layers {
            let inner = outer + layer.ease_mm;
            if let Some((min, max)) = layer.inner_range_mm
                && (inner < min || inner > max)
            {
                return Err(Error::invalid_input(format!(
                    "garment `{}` needs inner envelope in [{min}, {max}] mm on `{region_name}`, observed {inner} mm",
                    pattern.id
                ))
                .with_context("garment", pattern.id.clone())
                .with_context("region", region_name.to_owned())
                .with_context("inner", inner.to_string()));
            }
            outer = inner + layer.thickness_mm;
            regions.push(FittedRegion {
                region: region_name.to_owned(),
                order: layer.order,
                inner_mm: inner,
                outer_mm: outer,
            });
        }
    }
    Ok(FittedGarment {
        pattern: pattern.id.clone(),
        pattern_revision: pattern.revision.clone(),
        topology: body.topology.clone(),
        body_revision: body.revision.clone(),
        anchors,
        regions,
    })
}

/// Re-derives one fitted garment after a body measurement edit.
///
/// Fitting after an edit and re-fitting after wearing the same edit produce the
/// same derived answer because both start from the authoritative body map.
///
/// # Errors
/// The same diagnostics as [`fit_garment`].
pub fn refit_garment(
    family: &BodyFamily,
    body: &BodyMap,
    pattern: &GarmentPattern,
    previous: &FittedGarment,
) -> Result<FittedGarment, Error> {
    if previous.pattern != pattern.id || previous.pattern_revision != pattern.revision {
        return Err(Error::invalid_input(format!(
            "fitted garment `{}` belongs to pattern `{}` revision `{}`, not `{}` revision `{}`",
            previous.pattern, previous.pattern, previous.pattern_revision, pattern.id, pattern.revision
        )));
    }
    fit_garment(family, body, pattern)
}
