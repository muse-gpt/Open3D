//! Evaluation of persistent author-side construction records.
//!
//! Contract covers parametric boxes, solid/annular cylinders, stacked
//! rectangular and circular through-cuts/pockets per box, chamfers after
//! single or stacked cuts (all feature edges or an explicit closed edge loop), swept/lofted
//! additive bodies and multiple additive bodies.
//! Disjoint bodies stay as separate shells. Overlapping plain boxes and
//! rectangular-only cut stacks use an exact axis-aligned grid solid; general
//! overlaps and circular/mixed stacks use BSP solid union or subtraction.
//! Grid and BSP cut seams are coplanar tessellation edges. For single cuts the
//! chamfer runs on the cut mesh (including rims); for stacked cuts the outer
//! blank box is chamfered first and every cutter is then subtracted, so the
//! outer edges stay beveled while the cut rims stay sharp.

use std::collections::BTreeMap;

use geometry::Vec3;
use media_mesh::{Edge, Mesh, VertexId};
use media_types::Error;
use open3d_document::construction::{ConstructionDefinition, ConstructionOperation, LinearExpression};

type Expr = LinearExpression;

/// Evaluates one persisted construction definition into a mesh.
///
/// # Errors
/// Refuses unknown parameters, invalid dimensions, unsupported operations and
/// non-manifold cut placements with a descriptive `invalid_input` error.
pub fn evaluate(record: &ConstructionDefinition) -> Result<Mesh, Error> {
    if record.version != 1 {
        return Err(Error::invalid_input(format!(
            "construction `{}`: unsupported source version {}",
            record.name, record.version
        )));
    }
    let values: BTreeMap<&str, f32> = record.parameters.iter().map(|parameter| (parameter.name.as_str(), parameter.value)).collect();
    let eval = |expression: &Expr, label: &str| -> Result<f32, Error> {
        let value = expression.evaluate(&values).map_err(|error| {
            Error::invalid_input(format!("construction `{}`: {label}: {}", record.name, error.message))
        })?;
        if value.is_finite() {
            Ok(value)
        }
        else {
            Err(Error::invalid_input(format!("construction `{}`: {label} is not finite", record.name)))
        }
    };

    let origin = [eval(&record.local_origin[0], "local origin x")?, eval(&record.local_origin[1], "local origin y")?, eval(&record.local_origin[2], "local origin z")?];
    let mut bodies: Vec<BodyBuild> = Vec::new();
    for (index, operation) in record.operations.iter().enumerate() {
        match operation {
            ConstructionOperation::Box { size, center } => {
                let size = [eval(&size[0], "box size x")?, eval(&size[1], "box size y")?, eval(&size[2], "box size z")?];
                let center = [eval(&center[0], "box center x")?, eval(&center[1], "box center y")?, eval(&center[2], "box center z")?];
                if size.iter().any(|value| *value <= 0.0) {
                    return Err(Error::invalid_input(format!(
                        "construction `{}`: box sizes must be positive, got {size:?}",
                        record.name
                    )));
                }
                bodies.push(BodyBuild { shape: BodyShape::Box { size, center }, cut: None, extra_cuts: Vec::new(), intersections: Vec::new(), booleans: Vec::new(), chamfer: None });
            }
            ConstructionOperation::Cylinder { radius, inner_radius, height, center, axis, segments } => {
                let radius = eval(radius, "cylinder radius")?;
                let inner = inner_radius.as_ref().map(|value| eval(value, "cylinder inner radius")).transpose()?;
                let height = eval(height, "cylinder height")?;
                let center = [eval(&center[0], "cylinder center x")?, eval(&center[1], "cylinder center y")?, eval(&center[2], "cylinder center z")?];
                bodies.push(BodyBuild { shape: BodyShape::Cylinder { radius, inner, height, center, axis: axis.clone(), segments: *segments }, cut: None, extra_cuts: Vec::new(), intersections: Vec::new(), booleans: Vec::new(), chamfer: None });
            }
            ConstructionOperation::CutBoxThrough { axis, min, max } => {
                let body = bodies.last_mut().ok_or_else(|| Error::invalid_input(format!(
                    "construction `{}`: operation {index} (cut-box-through) must follow an additive body",
                    record.name
                )))?;
                let min = [eval(&min[0], "cut min u")?, eval(&min[1], "cut min v")?];
                let max = [eval(&max[0], "cut max u")?, eval(&max[1], "cut max v")?];
                let cut = BoxCut::Rect { axis: axis.clone(), min, max };
                if body.cut.is_none() {
                    body.cut = Some(cut);
                }
                else {
                    body.extra_cuts.push(cut);
                }
            }
            ConstructionOperation::CutBoxBlind { axis, side, min, max, depth } => {
                let body = bodies.last_mut().ok_or_else(|| Error::invalid_input(format!(
                    "construction `{}`: operation {index} (cut-box-blind) must follow an additive body",
                    record.name
                )))?;
                let min = [eval(&min[0], "pocket min u")?, eval(&min[1], "pocket min v")?];
                let max = [eval(&max[0], "pocket max u")?, eval(&max[1], "pocket max v")?];
                let depth = eval(depth, "pocket depth")?;
                let cut = BoxCut::RectPocket { axis: axis.clone(), side: side.clone(), min, max, depth };
                if body.cut.is_none() {
                    body.cut = Some(cut);
                }
                else {
                    body.extra_cuts.push(cut);
                }
            }
            ConstructionOperation::CutCylinderBlind { axis, side, center, radius, depth, segments } => {
                let body = bodies.last_mut().ok_or_else(|| Error::invalid_input(format!(
                    "construction `{}`: operation {index} (cut-cylinder-blind) must follow an additive body",
                    record.name
                )))?;
                let center = [eval(&center[0], "pocket center u")?, eval(&center[1], "pocket center v")?];
                let radius = eval(radius, "pocket radius")?;
                let depth = eval(depth, "pocket depth")?;
                let cut = BoxCut::CirclePocket { axis: axis.clone(), side: side.clone(), center, radius, depth, segments: *segments };
                if body.cut.is_none() {
                    body.cut = Some(cut);
                }
                else {
                    body.extra_cuts.push(cut);
                }
            }
            ConstructionOperation::CutCylinderThrough { axis, center, radius, segments } => {
                let body = bodies.last_mut().ok_or_else(|| Error::invalid_input(format!(
                    "construction `{}`: operation {index} (cut-cylinder-through) must follow an additive body",
                    record.name
                )))?;
                let center = [eval(&center[0], "cut center u")?, eval(&center[1], "cut center v")?];
                let radius = eval(radius, "cut radius")?;
                let cut = BoxCut::Circle { axis: axis.clone(), center, radius, segments: *segments };
                if body.cut.is_none() {
                    body.cut = Some(cut);
                }
                else {
                    body.extra_cuts.push(cut);
                }
            }
            ConstructionOperation::IntersectBox { size, center } => {
                let body = bodies.last_mut().ok_or_else(|| Error::invalid_input(format!(
                    "construction `{}`: operation {index} (intersect-box) must follow an additive body",
                    record.name
                )))?;
                let mut half = [0.0; 3];
                for axis in 0..3 {
                    half[axis] = eval(&size[axis], "intersect box size")? * 0.5;
                    if half[axis] <= 0.0 {
                        return Err(Error::invalid_input(format!(
                            "construction `{}`: intersect box size on axis {axis} must be positive",
                            record.name
                        )));
                    }
                }
                let mut mid = [0.0; 3];
                for axis in 0..3 {
                    mid[axis] = eval(&center[axis], "intersect box center")? + origin[axis];
                }
                let min = [mid[0] - half[0], mid[1] - half[1], mid[2] - half[2]];
                let max = [mid[0] + half[0], mid[1] + half[1], mid[2] + half[2]];
                body.intersections.push((min, max));
            }
            ConstructionOperation::Boolean { operation, operations } => {
                let body = bodies.last_mut().ok_or_else(|| Error::invalid_input(format!(
                    "construction `{}`: operation {index} (boolean) must follow an additive body",
                    record.name
                )))?;
                let op = match operation.as_str() {
                    "union" => BooleanOp::Union,
                    "subtract" => BooleanOp::Subtract,
                    "intersect" => BooleanOp::Intersect,
                    other => {
                        return Err(Error::invalid_input(format!(
                            "construction `{}`: boolean operation `{other}` must be union, subtract or intersect",
                            record.name
                        )));
                    }
                };
                if operations.is_empty() {
                    return Err(Error::invalid_input(format!(
                        "construction `{}`: boolean operand has no additive body",
                        record.name
                    )));
                }
                let nested = ConstructionDefinition {
                    name: format!("{}/boolean", record.name),
                    parameters: record.parameters.clone(),
                    operations: operations.clone(),
                    version: record.version,
                    local_origin: record.local_origin.clone(),
                    selection_sets: record.selection_sets.clone(),
                };
                let operand = evaluate(&nested)?;
                body.booleans.push((op, operand));
            }
            ConstructionOperation::Chamfer { width, segments, edges } => {
                let body = bodies.last_mut().ok_or_else(|| Error::invalid_input(format!(
                    "construction `{}`: operation {index} (chamfer) must follow an additive body",
                    record.name
                )))?;
                if body.chamfer.is_some() {
                    return Err(Error::invalid_input(format!(
                        "construction `{}`: operation {index} adds a second chamfer to one body; only one is evaluated per body",
                        record.name
                    )));
                }
                body.chamfer = Some((eval(width, "chamfer width")?, *segments, edges.clone()));
            }
            ConstructionOperation::Sweep { path, profile } => {
                let mut points = Vec::with_capacity(path.len());
                for point in path {
                    points.push([
                        eval(&point[0], "sweep path x")? + origin[0],
                        eval(&point[1], "sweep path y")? + origin[1],
                        eval(&point[2], "sweep path z")? + origin[2],
                    ]);
                }
                let tangent = points
                    .get(1)
                    .zip(points.first())
                    .map(|(next, first)| [next[0] - first[0], next[1] - first[1], next[2] - first[2]]);
                let up = match tangent {
                    Some(tangent) if tangent[2].abs() >= 0.9 => [1.0, 0.0, 0.0],
                    _ => [0.0, 0.0, 1.0],
                };
                let mesh = Mesh::sweep(&points, profile, up, &[], &[], true).map_err(|error| {
                    Error::invalid_input(format!("construction `{}`: operation {index} (sweep): {}", record.name, error.message))
                })?;
                bodies.push(BodyBuild { shape: BodyShape::Mesh(mesh), cut: None, extra_cuts: Vec::new(), intersections: Vec::new(), booleans: Vec::new(), chamfer: None });
            }
            ConstructionOperation::Loft { sections } => {
                let mut rings = Vec::with_capacity(sections.len());
                for section in sections {
                    let mut ring = Vec::with_capacity(section.len());
                    for point in section {
                        ring.push([
                            eval(&point[0], "loft section x")? + origin[0],
                            eval(&point[1], "loft section y")? + origin[1],
                            eval(&point[2], "loft section z")? + origin[2],
                        ]);
                    }
                    rings.push(ring);
                }
                let mesh = Mesh::loft(&rings, true, true).map_err(|error| {
                    Error::invalid_input(format!("construction `{}`: operation {index} (loft): {}", record.name, error.message))
                })?;
                bodies.push(BodyBuild { shape: BodyShape::Mesh(mesh), cut: None, extra_cuts: Vec::new(), intersections: Vec::new(), booleans: Vec::new(), chamfer: None });
            }
        }
    }
    if bodies.is_empty() {
        return Err(Error::invalid_input(format!("construction `{}`: no additive body", record.name)));
    }

    let plain_boxes: Option<Vec<([f32; 3], [f32; 3])>> = bodies
        .iter()
        .map(|body| match &body.shape {
            BodyShape::Box { size, center } if body.cut.is_none() && body.extra_cuts.is_empty() && body.intersections.is_empty() && body.booleans.is_empty() && body.chamfer.is_none() => {
                let mut min = [0.0; 3];
                let mut max = [0.0; 3];
                for axis in 0..3 {
                    min[axis] = center[axis] + origin[axis] - size[axis] * 0.5;
                    max[axis] = center[axis] + origin[axis] + size[axis] * 0.5;
                }
                Some((min, max))
            }
            _ => None,
        })
        .collect();

    let mut meshes = Vec::with_capacity(bodies.len());
    for body in bodies {
        if !body.booleans.is_empty() && body.chamfer.is_some() {
            return Err(Error::invalid_input(format!(
                "construction `{}`: a chamfer on a boolean-modified body is not evaluated yet",
                record.name
            )));
        }
        let stacked_chamfer = matches!(&body.shape, BodyShape::Box { .. }) && !body.extra_cuts.is_empty() && body.chamfer.is_some();
        let generated = if stacked_chamfer {
            let BodyShape::Box { size, center } = &body.shape else { unreachable!("stacked chamfer is a box") };
            let (width, segments, edges) = body.chamfer.as_ref().expect("stacked chamfer has a chamfer");
            if edges.is_some() {
                return Err(Error::invalid_input(format!(
                    "construction `{}`: an explicit chamfer edge selection after stacked cuts is not evaluated yet",
                    record.name
                )));
            }
            // Boost's bevel expects an un-subdivided boundary loop. Chamfer
            // the outer box blank first, then subtract each cutter; the cut
            // rims stay sharp while the outer body edges are genuinely beveled.
            let base = box_mesh(&record.name, *size, *center, None, origin)?;
            let mut result = chamfer_edges(&record.name, &base, *width, *segments, None)?;
            for cut in body.cut.iter().chain(body.extra_cuts.iter()) {
                let cutter = cutter_mesh(&record.name, *size, *center, cut, origin)?;
                result = crate::csg::subtract(&record.name, &result, &cutter)?;
            }
            result
        } else {
            match body.shape {
                BodyShape::Box { size, center } => {
                    if body.extra_cuts.is_empty() {
                        box_mesh(&record.name, size, center, body.cut.as_ref(), origin)?
                    }
                    else {
                        multi_cut_box_mesh(&record.name, size, center, body.cut.as_ref(), &body.extra_cuts, origin)?
                    }
                }
                BodyShape::Cylinder { radius, inner, height, center, axis, segments } => {
                    if body.cut.is_some() || !body.extra_cuts.is_empty() {
                        return Err(Error::invalid_input(format!(
                            "construction `{}`: cuts on a cylinder body are not evaluated yet",
                            record.name
                        )));
                    }
                    cylinder_mesh(&record.name, radius, inner, height, center, &axis, segments, origin)?
                }
                BodyShape::Mesh(mesh) => {
                    if body.cut.is_some() || !body.extra_cuts.is_empty() || body.chamfer.is_some() {
                        return Err(Error::invalid_input(format!(
                            "construction `{}`: cuts and chamfers on a swept or lofted body are not evaluated yet",
                            record.name
                        )));
                    }
                    mesh
                }
            }
        };
        let mut generated = generated;
        for (min, max) in &body.intersections {
            let trim = grid_solid_mesh(&record.name, &[(*min, *max)], &[], "intersect box")?;
            generated = crate::csg::intersect(&record.name, &generated, &trim)?;
        }
        for (operation, operand) in &body.booleans {
            generated = match operation {
                BooleanOp::Union => crate::csg::union(&record.name, &generated, operand)?,
                BooleanOp::Subtract => crate::csg::subtract(&record.name, &generated, operand)?,
                BooleanOp::Intersect => crate::csg::intersect(&record.name, &generated, operand)?,
            };
        }
        let mesh = if stacked_chamfer {
            generated
        } else {
            match body.chamfer {
                Some((width, segments, edges)) => chamfer_edges(&record.name, &generated, width, segments, edges.as_deref())?,
                None => generated,
            }
        };
        meshes.push(mesh);
    }
    if meshes.len() == 1 {
        return Ok(meshes.pop().expect("one mesh"));
    }

    // Disjoint additive solids stay as separate shells. Overlapping plain
    // boxes use the exact axis grid, and any other overlapping bodies go
    // through the general BSP solid union.
    let bounds: Vec<([f32; 3], [f32; 3])> = meshes.iter().map(|mesh| mesh_bounds(mesh)).collect();
    for i in 0..bounds.len() {
        for j in i + 1..bounds.len() {
            let separated = (0..3).any(|axis| {
                bounds[i].0[axis] >= bounds[j].1[axis] + 1e-4 || bounds[j].0[axis] >= bounds[i].1[axis] + 1e-4
            });
            if !separated {
                if let Some(boxes) = plain_boxes.as_ref() {
                    return union_axis_aligned_boxes(&record.name, boxes);
                }
                let mut merged = meshes[0].clone();
                for mesh in &meshes[1..] {
                    merged = crate::csg::union(&record.name, &merged, mesh)?;
                }
                return Ok(merged);
            }
        }
    }
    combine_meshes(&record.name, &meshes)
}

enum BodyShape {
    Box { size: [f32; 3], center: [f32; 3] },
    Cylinder { radius: f32, inner: Option<f32>, height: f32, center: [f32; 3], axis: String, segments: u32 },
    Mesh(Mesh),
}

struct BodyBuild {
    shape: BodyShape,
    cut: Option<BoxCut>,
    extra_cuts: Vec<BoxCut>,
    intersections: Vec<([f32; 3], [f32; 3])>,
    booleans: Vec<(BooleanOp, Mesh)>,
    chamfer: Option<(f32, u32, Option<Vec<[u32; 2]>>)>,
}

#[derive(Clone, Copy)]
enum BooleanOp {
    Union,
    Subtract,
    Intersect,
}

fn mesh_bounds(mesh: &Mesh) -> ([f32; 3], [f32; 3]) {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for vertex in mesh.vertices() {
        for axis in 0..3 {
            min[axis] = min[axis].min(vertex.position[axis]);
            max[axis] = max[axis].max(vertex.position[axis]);
        }
    }
    (min, max)
}

fn combine_meshes(label: &str, meshes: &[Mesh]) -> Result<Mesh, Error> {
    let mut positions = Vec::new();
    let mut faces = Vec::new();
    for mesh in meshes {
        let base = u32::try_from(positions.len()).expect("combined vertex count fits u32");
        positions.extend(mesh.vertices().map(|vertex| vertex.position));
        for face in mesh.faces() {
            faces.push(face.vertices.iter().map(|id| id.0 + base).collect::<Vec<u32>>());
        }
    }
    Mesh::from_indexed(&positions, &faces)
        .map_err(|error| Error::invalid_input(format!("{label}: {}", error.message)))
}

fn grid_vertex(builder: &mut Builder, vertices: &mut BTreeMap<(usize, usize, usize), u32>, key: (usize, usize, usize), position: Vec3) -> u32 {
    *vertices.entry(key).or_insert_with(|| builder.vertex(position))
}

/// Builds one closed boundary by decomposing the shared coordinate grid of
/// additive boxes and subtracted boxes into occupied cells, then keeping only
/// faces between an occupied and an empty cell. It handles nesting, coplanar
/// overlap, face-touching boxes and overlapping cuts exactly on the grid;
/// boundaries that become non-manifold are rejected.
fn grid_solid_mesh(
    label: &str,
    boxes: &[([f32; 3], [f32; 3])],
    holes: &[([f32; 3], [f32; 3])],
    manifold_error: &str,
) -> Result<Mesh, Error> {
    const EPS: f32 = 1e-4;
    let mut coordinates: [Vec<f32>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for (min, max) in boxes.iter().chain(holes.iter()) {
        for axis in 0..3 {
            coordinates[axis].push(min[axis]);
            coordinates[axis].push(max[axis]);
        }
    }
    for values in &mut coordinates {
        values.sort_by(f32::total_cmp);
        let mut unique: Vec<f32> = Vec::with_capacity(values.len());
        for value in values.drain(..) {
            if unique.last().map_or(true, |last| (value - *last).abs() > EPS) {
                unique.push(value);
            }
        }
        *values = unique;
    }
    let index_of = |axis: usize, value: f32| -> Result<usize, Error> {
        coordinates[axis]
            .iter()
            .position(|candidate| (candidate - value).abs() <= EPS * 2.0)
            .ok_or_else(|| Error::invalid_input(format!("construction `{label}`: solid coordinate {value} collapsed during evaluation")))
    };
    let bounds_to_indices = |min: [f32; 3], max: [f32; 3]| -> Result<([usize; 3], [usize; 3]), Error> {
        let mut low = [0usize; 3];
        let mut high = [0usize; 3];
        for axis in 0..3 {
            low[axis] = index_of(axis, min[axis])?;
            high[axis] = index_of(axis, max[axis])?;
            if high[axis] <= low[axis] {
                return Err(Error::invalid_input(format!(
                    "construction `{label}`: a solid or cut is thinner than the evaluation tolerance on axis {axis}"
                )));
            }
        }
        Ok((low, high))
    };
    let mut occupied: BTreeMap<(usize, usize, usize), ()> = BTreeMap::new();
    for (min, max) in boxes {
        let (low, high) = bounds_to_indices(*min, *max)?;
        for ix in low[0]..high[0] {
            for iy in low[1]..high[1] {
                for iz in low[2]..high[2] {
                    occupied.insert((ix, iy, iz), ());
                }
            }
        }
    }
    for (min, max) in holes {
        let (low, high) = bounds_to_indices(*min, *max)?;
        for ix in low[0]..high[0] {
            for iy in low[1]..high[1] {
                for iz in low[2]..high[2] {
                    occupied.remove(&(ix, iy, iz));
                }
            }
        }
    }
    if occupied.is_empty() {
        return Err(Error::invalid_input(format!(
            "construction `{label}`: cuts removed the entire body"
        )));
    }

    let mut builder = Builder::new();
    let mut vertices = BTreeMap::new();
    for &(ix, iy, iz) in occupied.keys() {
        let point = |i: usize, j: usize, k: usize| -> Vec3 { [coordinates[0][i], coordinates[1][j], coordinates[2][k]] };
        let neighbors = [
            (ix.wrapping_sub(1), iy, iz),
            (ix + 1, iy, iz),
            (ix, iy.wrapping_sub(1), iz),
            (ix, iy + 1, iz),
            (ix, iy, iz + 1),
            (ix, iy, iz.wrapping_sub(1)),
        ];
        let corners: [[(usize, usize, usize); 4]; 6] = [
            [(ix, iy, iz + 1), (ix, iy + 1, iz + 1), (ix, iy + 1, iz), (ix, iy, iz)],
            [(ix + 1, iy, iz), (ix + 1, iy + 1, iz), (ix + 1, iy + 1, iz + 1), (ix + 1, iy, iz + 1)],
            [(ix, iy, iz + 1), (ix, iy, iz), (ix + 1, iy, iz), (ix + 1, iy, iz + 1)],
            [(ix, iy + 1, iz), (ix, iy + 1, iz + 1), (ix + 1, iy + 1, iz + 1), (ix + 1, iy + 1, iz)],
            [(ix, iy, iz + 1), (ix + 1, iy, iz + 1), (ix + 1, iy + 1, iz + 1), (ix, iy + 1, iz + 1)],
            [(ix, iy + 1, iz), (ix + 1, iy + 1, iz), (ix + 1, iy, iz), (ix, iy, iz)],
        ];
        for (direction, neighbor) in neighbors.into_iter().enumerate() {
            if occupied.contains_key(&neighbor) {
                continue;
            }
            let mut face = [0u32; 4];
            for (slot, (a, b, c)) in corners[direction].into_iter().enumerate() {
                face[slot] = grid_vertex(&mut builder, &mut vertices, (a, b, c), point(a, b, c));
            }
            builder.quad(face);
        }
    }
    let mesh = builder.finish(label)?;
    let mut uses: BTreeMap<(u32, u32), u32> = BTreeMap::new();
    for face in mesh.faces() {
        let count = face.vertices.len();
        for index in 0..count {
            let a = face.vertices[index].0;
            let b = face.vertices[(index + 1) % count].0;
            let edge = if a < b { (a, b) } else { (b, a) };
            *uses.entry(edge).or_insert(0) += 1;
        }
    }
    if uses.values().any(|count| *count != 2) {
        return Err(Error::invalid_input(format!(
            "construction `{label}`: {manifold_error}"
        )));
    }
    if mesh.signed_volume() <= 0.0 {
        return Err(Error::invalid_input(format!(
            "construction `{label}`: grid boolean did not produce a positively oriented solid"
        )));
    }
    Ok(mesh)
}

fn union_axis_aligned_boxes(label: &str, boxes: &[([f32; 3], [f32; 3])]) -> Result<Mesh, Error> {
    grid_solid_mesh(label, boxes, &[], "boxes touch only along an edge or a corner, producing a non-manifold union")
}

fn rect_cut_bounds(
    label: &str,
    size: [f32; 3],
    center: [f32; 3],
    cut: &BoxCut,
    origin: [f32; 3],
) -> Result<([f32; 3], [f32; 3]), Error> {
    let (axis, min, max, pocket) = match cut {
        BoxCut::Rect { axis, min, max } => (axis.as_str(), *min, *max, None),
        BoxCut::RectPocket { axis, min, max, depth, side } => (axis.as_str(), *min, *max, Some((*depth, side.as_str()))),
        _ => {
            return Err(Error::invalid_input(format!(
                "construction `{label}`: stacked cuts must all be rectangular, got a circular cut"
            )));
        }
    };
    let map = AxisMap::for_axis(axis, size, center, label, origin)?;
    let u0 = map.cu - map.su / 2.0;
    let u1 = map.cu + map.su / 2.0;
    let v0 = map.cv - map.sv / 2.0;
    let v1 = map.cv + map.sv / 2.0;
    if min[0] >= max[0] || min[1] >= max[1] {
        return Err(Error::invalid_input(format!(
            "construction `{label}`: cut bounds must have min < max, got {min:?}..{max:?}"
        )));
    }
    if min[0] <= u0 || max[0] >= u1 || min[1] <= v0 || max[1] >= v1 {
        return Err(Error::invalid_input(format!(
            "construction `{label}`: cut {min:?}..{max:?} must lie strictly inside the box face {u0}..{u1} x {v0}..{v1}"
        )));
    }
    let w0 = map.cw - map.sw / 2.0;
    let w1 = map.cw + map.sw / 2.0;
    let (w_low, w_high) = match pocket {
        None => (w0, w1),
        Some((depth, side)) => {
            if !depth.is_finite() || depth <= 0.0 {
                return Err(Error::invalid_input(format!(
                    "construction `{label}`: pocket depth must be positive, got {depth}"
                )));
            }
            if depth >= map.sw {
                return Err(Error::invalid_input(format!(
                    "construction `{label}`: pocket depth {depth} must be less than box thickness {}; use a through cut for an opening",
                    map.sw
                )));
            }
            match side {
                "min" => (w0, w0 + depth),
                "max" => (w1 - depth, w1),
                other => {
                    return Err(Error::invalid_input(format!(
                        "construction `{label}`: pocket side `{other}` must be min or max"
                    )));
                }
            }
        }
    };
    let a = map.world(min[0], min[1], w_low);
    let b = map.world(max[0], max[1], w_high);
    Ok((
        [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])],
        [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])],
    ))
}

fn cutter_mesh(
    label: &str,
    shape_size: [f32; 3],
    shape_center: [f32; 3],
    cut: &BoxCut,
    origin: [f32; 3],
) -> Result<Mesh, Error> {
    match cut {
        BoxCut::Rect { .. } | BoxCut::RectPocket { .. } => {
            let (min, max) = rect_cut_bounds(label, shape_size, shape_center, cut, origin)?;
            grid_solid_mesh(label, &[(min, max)], &[], "a cutter box is not a closed solid")
        }
        BoxCut::Circle { axis, center, radius, segments } => cut_cylinder_mesh(
            label, shape_size, shape_center, origin, axis, *center, *radius, *segments, None,
        ),
        BoxCut::CirclePocket { axis, center, radius, segments, side, depth } => cut_cylinder_mesh(
            label, shape_size, shape_center, origin, axis, *center, *radius, *segments, Some((side.as_str(), *depth)),
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn cut_cylinder_mesh(
    label: &str,
    shape_size: [f32; 3],
    shape_center: [f32; 3],
    origin: [f32; 3],
    axis: &str,
    center: [f32; 2],
    radius: f32,
    segments: u32,
    pocket: Option<(&str, f32)>,
) -> Result<Mesh, Error> {
    if !radius.is_finite() || radius <= 0.0 {
        return Err(Error::invalid_input(format!("construction `{label}`: cut radius must be positive, got {radius}")));
    }
    if segments < 8 {
        return Err(Error::invalid_input(format!("construction `{label}`: circular cut needs at least eight segments, got {segments}")));
    }
    let map = AxisMap::for_axis(axis, shape_size, shape_center, label, origin)?;
    let u0 = map.cu - map.su / 2.0;
    let u1 = map.cu + map.su / 2.0;
    let v0 = map.cv - map.sv / 2.0;
    let v1 = map.cv + map.sv / 2.0;
    if center[0] - radius <= u0 || center[0] + radius >= u1 || center[1] - radius <= v0 || center[1] + radius >= v1 {
        return Err(Error::invalid_input(format!(
            "construction `{label}`: cut centre {center:?} radius {radius} must lie strictly inside the box face {u0}..{u1} x {v0}..{v1}"
        )));
    }
    let w0 = map.cw - map.sw / 2.0;
    let w1 = map.cw + map.sw / 2.0;
    let (w_low, w_high) = match pocket {
        None => (w0, w1),
        Some((side, depth)) => {
            if !depth.is_finite() || depth <= 0.0 {
                return Err(Error::invalid_input(format!(
                    "construction `{label}`: pocket depth must be positive, got {depth}"
                )));
            }
            if depth >= map.sw {
                return Err(Error::invalid_input(format!(
                    "construction `{label}`: pocket depth {depth} must be less than box thickness {}; use a through cut for an opening",
                    map.sw
                )));
            }
            match side {
                "min" => (w0, w0 + depth),
                "max" => (w1 - depth, w1),
                other => {
                    return Err(Error::invalid_input(format!(
                        "construction `{label}`: pocket side `{other}` must be min or max"
                    )));
                }
            }
        }
    };
    let n = segments as usize;
    let mut builder = Builder::new();
    let mut front = Vec::with_capacity(n);
    let mut back = Vec::with_capacity(n);
    for index in 0..n {
        let angle = std::f32::consts::TAU * index as f32 / segments as f32;
        let (sin, cos) = angle.sin_cos();
        front.push(builder.vertex(map.world(center[0] + radius * cos, center[1] + radius * sin, w_low)));
        back.push(builder.vertex(map.world(center[0] + radius * cos, center[1] + radius * sin, w_high)));
    }
    for index in 0..n {
        let next = (index + 1) % n;
        builder.quad([front[index], front[next], back[next], back[index]]);
    }
    let front_center = builder.vertex(map.world(center[0], center[1], w_low));
    let back_center = builder.vertex(map.world(center[0], center[1], w_high));
    for index in 0..n {
        let next = (index + 1) % n;
        builder.tri([front_center, front[next], front[index]]);
        builder.tri([back_center, back[index], back[next]]);
    }
    builder.finish(label)
}

/// Evaluates a box with two or more stacked cuts. Rectangular-only stacks use
/// the exact shared grid solid; stacks including a circular cutter use BSP
/// subtraction of the generated cutter solids from the plain box.
fn multi_cut_box_mesh(
    label: &str,
    size: [f32; 3],
    center: [f32; 3],
    first: Option<&BoxCut>,
    extra_cuts: &[BoxCut],
    origin: [f32; 3],
) -> Result<Mesh, Error> {
    let all_rectangular = first.is_none_or(BoxCut::is_rectangular) && extra_cuts.iter().all(BoxCut::is_rectangular);
    if all_rectangular {
        let mut holes = Vec::with_capacity(extra_cuts.len() + usize::from(first.is_some()));
        if let Some(cut) = first {
            holes.push(rect_cut_bounds(label, size, center, cut, origin)?);
        }
        for cut in extra_cuts {
            holes.push(rect_cut_bounds(label, size, center, cut, origin)?);
        }
        let mut min = [0.0; 3];
        let mut max = [0.0; 3];
        for axis in 0..3 {
            min[axis] = center[axis] + origin[axis] - size[axis] * 0.5;
            max[axis] = center[axis] + origin[axis] + size[axis] * 0.5;
        }
        return grid_solid_mesh(label, &[(min, max)], &holes, "stacked cuts leave a non-manifold boundary");
    }
    let mut result = box_mesh(label, size, center, None, origin)?;
    for cut in first.into_iter().chain(extra_cuts.iter()) {
        let cutter = cutter_mesh(label, size, center, cut, origin)?;
        result = crate::csg::subtract(label, &result, &cutter)?;
    }
    Ok(result)
}

enum BoxCut {
    Rect {
        axis: String,
        min: [f32; 2],
        max: [f32; 2],
    },
    Circle {
        axis: String,
        center: [f32; 2],
        radius: f32,
        segments: u32,
    },
    RectPocket {
        axis: String,
        side: String,
        min: [f32; 2],
        max: [f32; 2],
        depth: f32,
    },
    CirclePocket {
        axis: String,
        side: String,
        center: [f32; 2],
        radius: f32,
        depth: f32,
        segments: u32,
    },
}

impl BoxCut {
    fn is_rectangular(&self) -> bool {
        matches!(self, Self::Rect { .. } | Self::RectPocket { .. })
    }
}

#[derive(Clone, Copy)]
struct AxisMap {
    /// Canonical extents (u, v, w).
    su: f32,
    sv: f32,
    sw: f32,
    /// Canonical centre (u, v, w).
    cu: f32,
    cv: f32,
    cw: f32,
    axis: u8,
    /// Final translation applied after operation-local cut checks.
    origin: [f32; 3],
}

impl AxisMap {
    fn for_axis(axis: &str, size: [f32; 3], center: [f32; 3], label: &str, origin: [f32; 3]) -> Result<Self, Error> {
        match axis {
            "z" => Ok(Self { su: size[0], sv: size[1], sw: size[2], cu: center[0], cv: center[1], cw: center[2], axis: 2, origin }),
            // cyclic permutation world=(w,u,v): determinant +1
            "x" => Ok(Self { su: size[1], sv: size[2], sw: size[0], cu: center[1], cv: center[2], cw: center[0], axis: 0, origin }),
            // cyclic permutation world=(v,w,u): determinant +1
            "y" => Ok(Self { su: size[2], sv: size[0], sw: size[1], cu: center[2], cv: center[0], cw: center[1], axis: 1, origin }),
            other => Err(Error::invalid_input(format!(
                "{label}: axis `{other}` must be x, y or z"
            ))),
        }
    }

    fn world(&self, u: f32, v: f32, w: f32) -> Vec3 {
        let local = match self.axis {
            0 => [w, u, v],
            1 => [v, w, u],
            _ => [u, v, w],
        };
        [local[0] + self.origin[0], local[1] + self.origin[1], local[2] + self.origin[2]]
    }
}

struct Builder {
    positions: Vec<Vec3>,
    faces: Vec<Vec<u32>>,
}

impl Builder {
    fn new() -> Self {
        Self { positions: Vec::new(), faces: Vec::new() }
    }

    fn vertex(&mut self, point: Vec3) -> u32 {
        let index = u32::try_from(self.positions.len()).expect("mesh vertex count fits u32");
        self.positions.push(point);
        index
    }

    fn quad(&mut self, [a, b, c, d]: [u32; 4]) {
        self.faces.push(vec![a, b, c, d]);
    }

    fn tri(&mut self, [a, b, c]: [u32; 3]) {
        self.faces.push(vec![a, b, c]);
    }

    fn finish(self, label: &str) -> Result<Mesh, Error> {
        Mesh::from_indexed(&self.positions, &self.faces)
            .map_err(|error| Error::invalid_input(format!("{label}: {}", error.message)))
    }
}

fn box_mesh(
    label: &str,
    size: [f32; 3],
    center: [f32; 3],
    cut: Option<&BoxCut>,
    origin: [f32; 3],
) -> Result<Mesh, Error> {
    let axis = match cut {
        Some(BoxCut::Rect { axis, .. } | BoxCut::Circle { axis, .. } | BoxCut::RectPocket { axis, .. } | BoxCut::CirclePocket { axis, .. }) => axis.as_str(),
        None => "z",
    };
    let map = AxisMap::for_axis(axis, size, center, label, origin)?;
    match cut {
        Some(BoxCut::Circle { center: circle_center, radius, segments, .. }) => {
            return circle_hole_box_mesh(label, &map, *circle_center, *radius, *segments);
        }
        Some(BoxCut::RectPocket { side, min, max, depth, .. }) => {
            return rect_pocket_box_mesh(label, &map, side, *min, *max, *depth);
        }
        Some(BoxCut::CirclePocket { side, center: circle_center, radius, depth, segments, .. }) => {
            return circle_pocket_box_mesh(label, &map, side, *circle_center, *radius, *depth, *segments);
        }
        _ => {}
    }
    let (cut_min, cut_max) = match cut {
        Some(BoxCut::Rect { min, max, .. }) => (Some(*min), Some(*max)),
        _ => (None, None),
    };
    let u0 = map.cu - map.su / 2.0;
    let u1 = map.cu + map.su / 2.0;
    let v0 = map.cv - map.sv / 2.0;
    let v1 = map.cv + map.sv / 2.0;
    let wf = map.cw - map.sw / 2.0;
    let wb = map.cw + map.sw / 2.0;

    let (us, vs, hole_cell): (Vec<f32>, Vec<f32>, Option<(usize, usize)>) = match (cut_min, cut_max) {
        (Some(min), Some(max)) => {
            // Cut coordinates are local coordinates in the plane perpendicular
            // to the chosen axis: (x,y), (y,z) or (z,x).
            if min[0] >= max[0] || min[1] >= max[1] {
                return Err(Error::invalid_input(format!(
                    "{label}: cut bounds must have min < max, got {min:?}..{max:?}"
                )));
            }
            if min[0] <= u0 || max[0] >= u1 || min[1] <= v0 || max[1] >= v1 {
                return Err(Error::invalid_input(format!(
                    "{label}: cut {min:?}..{max:?} must lie strictly inside the box face {u0}..{u1} x {v0}..{v1}"
                )));
            }
            (vec![u0, min[0], max[0], u1], vec![v0, min[1], max[1], v1], Some((1, 1)))
        }
        _ => (vec![u0, u1], vec![v0, v1], None),
    };
    let nu = us.len();
    let nv = vs.len();
    let mut builder = Builder::new();
    let mut front = vec![0u32; nu * nv];
    let mut back = vec![0u32; nu * nv];
    for (i, u) in us.iter().enumerate() {
        for (j, v) in vs.iter().enumerate() {
            let index = j * nu + i;
            front[index] = builder.vertex(map.world(*u, *v, wf));
            back[index] = builder.vertex(map.world(*u, *v, wb));
        }
    }
    let at = |i: usize, j: usize| j * nu + i;
    for i in 0..nu - 1 {
        for j in 0..nv - 1 {
            if hole_cell == Some((i, j)) {
                continue;
            }
            let (a, b, c, d) = (at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1));
            // Back face at +w, outward +w.
            builder.quad([back[a], back[b], back[c], back[d]]);
            // Front face at -w, outward -w.
            builder.quad([front[a], front[d], front[c], front[b]]);
        }
    }
    // Outer walls, split at every cap boundary sample so the shell has no T-junctions.
    for j in 0..nv - 1 {
        builder.quad([front[at(0, j)], back[at(0, j)], back[at(0, j + 1)], front[at(0, j + 1)]]);
        builder.quad([front[at(nu - 1, j)], front[at(nu - 1, j + 1)], back[at(nu - 1, j + 1)], back[at(nu - 1, j)]]);
    }
    for i in 0..nu - 1 {
        builder.quad([front[at(i, 0)], front[at(i + 1, 0)], back[at(i + 1, 0)], back[at(i, 0)]]);
        builder.quad([front[at(i + 1, nv - 1)], front[at(i, nv - 1)], back[at(i, nv - 1)], back[at(i + 1, nv - 1)]]);
    }
    // Inner walls around the hole, normals pointing into the opening.
    if hole_cell.is_some() {
        let (i0, i1, j0, j1) = (1, 2, 1, 2);
        // u = h0 -> +u
        builder.quad([front[at(i0, j0)], front[at(i0, j1)], back[at(i0, j1)], back[at(i0, j0)]]);
        // u = h1 -> -u
        builder.quad([front[at(i1, j0)], back[at(i1, j0)], back[at(i1, j1)], front[at(i1, j1)]]);
        // v = k0 -> +v
        builder.quad([front[at(i1, j0)], front[at(i0, j0)], back[at(i0, j0)], back[at(i1, j0)]]);
        // v = k1 -> -v
        builder.quad([front[at(i0, j1)], front[at(i1, j1)], back[at(i1, j1)], back[at(i0, j1)]]);
    }
    builder.finish(label)
}


fn rect_pocket_box_mesh(
    label: &str,
    map: &AxisMap,
    side: &str,
    min: [f32; 2],
    max: [f32; 2],
    depth: f32,
) -> Result<Mesh, Error> {
    let inward = match side {
        "min" => 1.0,
        "max" => -1.0,
        other => {
            return Err(Error::invalid_input(format!(
                "{label}: pocket side `{other}` must be min or max"
            )));
        }
    };
    if !depth.is_finite() || depth <= 0.0 {
        return Err(Error::invalid_input(format!("{label}: pocket depth must be positive, got {depth}")));
    }
    if depth >= map.sw {
        return Err(Error::invalid_input(format!(
            "{label}: pocket depth {depth} must be less than box thickness {}; use CutBoxThrough for a through opening",
            map.sw
        )));
    }
    let u0 = map.cu - map.su / 2.0;
    let u1 = map.cu + map.su / 2.0;
    let v0 = map.cv - map.sv / 2.0;
    let v1 = map.cv + map.sv / 2.0;
    if min[0] >= max[0] || min[1] >= max[1] {
        return Err(Error::invalid_input(format!(
            "{label}: pocket bounds must have min < max, got {min:?}..{max:?}"
        )));
    }
    if min[0] <= u0 || max[0] >= u1 || min[1] <= v0 || max[1] >= v1 {
        return Err(Error::invalid_input(format!(
            "{label}: pocket {min:?}..{max:?} must lie strictly inside the box face {u0}..{u1} x {v0}..{v1}"
        )));
    }
    let wf = map.cw - map.sw / 2.0;
    let wb = map.cw + map.sw / 2.0;
    let w_open = if side == "min" { wf } else { wb };
    let w_floor = w_open + inward * depth;
    let us = [u0, min[0], max[0], u1];
    let vs = [v0, min[1], max[1], v1];
    let nu = us.len();
    let nv = vs.len();
    let mut builder = Builder::new();
    let mut front = vec![0u32; nu * nv];
    let mut back = vec![0u32; nu * nv];
    for (i, u) in us.iter().enumerate() {
        for (j, v) in vs.iter().enumerate() {
            let index = j * nu + i;
            front[index] = builder.vertex(map.world(*u, *v, wf));
            back[index] = builder.vertex(map.world(*u, *v, wb));
        }
    }
    let at = |i: usize, j: usize| j * nu + i;
    let floor_a = builder.vertex(map.world(min[0], min[1], w_floor));
    let floor_b = builder.vertex(map.world(max[0], min[1], w_floor));
    let floor_c = builder.vertex(map.world(max[0], max[1], w_floor));
    let floor_d = builder.vertex(map.world(min[0], max[1], w_floor));

    for i in 0..nu - 1 {
        for j in 0..nv - 1 {
            let hole = (i, j) == (1, 1);
            let (a, b, c, d) = (at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1));
            if !(hole && side == "max") {
                // Back face at +w, outward +w (closed full face when opening is on min).
                builder.quad([back[a], back[b], back[c], back[d]]);
            }
            if !(hole && side == "min") {
                // Front face at -w, outward -w (closed full face when opening is on max).
                builder.quad([front[a], front[d], front[c], front[b]]);
            }
        }
    }
    if side == "min" {
        // Pocket floor faces back toward the opening at -w.
        builder.quad([floor_a, floor_d, floor_c, floor_b]);
    }
    else {
        // Pocket floor faces back toward the opening at +w.
        builder.quad([floor_a, floor_b, floor_c, floor_d]);
    }
    // Outer walls, split at every cap boundary sample so the shell has no T-junctions.
    for j in 0..nv - 1 {
        builder.quad([front[at(0, j)], back[at(0, j)], back[at(0, j + 1)], front[at(0, j + 1)]]);
        builder.quad([front[at(nu - 1, j)], front[at(nu - 1, j + 1)], back[at(nu - 1, j + 1)], back[at(nu - 1, j)]]);
    }
    for i in 0..nu - 1 {
        builder.quad([front[at(i, 0)], front[at(i + 1, 0)], back[at(i + 1, 0)], back[at(i, 0)]]);
        builder.quad([front[at(i + 1, nv - 1)], front[at(i, nv - 1)], back[at(i, nv - 1)], back[at(i + 1, nv - 1)]]);
    }
    // Pocket side walls, normals pointing into the pocket cavity.
    let (oa, ob, oc, od) = if side == "min" {
        (front[at(1, 1)], front[at(2, 1)], front[at(2, 2)], front[at(1, 2)])
    }
    else {
        (back[at(1, 1)], back[at(2, 1)], back[at(2, 2)], back[at(1, 2)])
    };
    let walls = [[oa, od, floor_d, floor_a], [ob, floor_b, floor_c, oc], [ob, oa, floor_a, floor_b], [od, oc, floor_c, floor_d]];
    for [a, b, c, d] in walls {
        if side == "min" {
            builder.quad([a, b, c, d]);
        }
        else {
            builder.quad([d, c, b, a]);
        }
    }
    builder.finish(label)
}


fn circle_hole_box_mesh(label: &str, map: &AxisMap, center: [f32; 2], radius: f32, segments: u32) -> Result<Mesh, Error> {
    if !radius.is_finite() || radius <= 0.0 {
        return Err(Error::invalid_input(format!("{label}: circular cut radius must be positive, got {radius}")));
    }
    if segments < 8 {
        return Err(Error::invalid_input(format!("{label}: circular cut needs at least eight segments, got {segments}")));
    }
    let u0 = map.cu - map.su / 2.0;
    let u1 = map.cu + map.su / 2.0;
    let v0 = map.cv - map.sv / 2.0;
    let v1 = map.cv + map.sv / 2.0;
    if center[0] - radius <= u0 || center[0] + radius >= u1 || center[1] - radius <= v0 || center[1] + radius >= v1 {
        return Err(Error::invalid_input(format!(
            "{label}: circular cut centre {center:?} radius {radius} must lie strictly inside the box face {u0}..{u1} x {v0}..{v1}"
        )));
    }
    let wf = map.cw - map.sw / 2.0;
    let wb = map.cw + map.sw / 2.0;
    let mut angles: Vec<f32> = (0..segments).map(|i| std::f32::consts::TAU * i as f32 / segments as f32).collect();
    let corners = [[u0, v0], [u1, v0], [u1, v1], [u0, v1]];
    for corner in corners {
        angles.push((corner[1] - center[1]).atan2(corner[0] - center[0]).rem_euclid(std::f32::consts::TAU));
    }
    angles.sort_by(|a, b| a.partial_cmp(b).expect("finite angles"));
    angles.dedup_by(|a, b| (*a - *b).abs() < 1e-5);

    let mut builder = Builder::new();
    let corner_front: Vec<u32> = corners.iter().map(|corner| builder.vertex(map.world(corner[0], corner[1], wf))).collect();
    let corner_back: Vec<u32> = corners.iter().map(|corner| builder.vertex(map.world(corner[0], corner[1], wb))).collect();
    let mut inner_front = Vec::with_capacity(angles.len());
    let mut inner_back = Vec::with_capacity(angles.len());
    let mut outer_front = Vec::with_capacity(angles.len());
    let mut outer_back = Vec::with_capacity(angles.len());
    for &angle in &angles {
        let (sin, cos) = angle.sin_cos();
        let direction = [cos, sin];
        let inner = [center[0] + radius * direction[0], center[1] + radius * direction[1]];
        let tx = if direction[0] > 1e-6 {
            (u1 - center[0]) / direction[0]
        }
        else if direction[0] < -1e-6 {
            (u0 - center[0]) / direction[0]
        }
        else {
            f32::INFINITY
        };
        let ty = if direction[1] > 1e-6 {
            (v1 - center[1]) / direction[1]
        }
        else if direction[1] < -1e-6 {
            (v0 - center[1]) / direction[1]
        }
        else {
            f32::INFINITY
        };
        let t = tx.min(ty);
        let outer = [center[0] + direction[0] * t, center[1] + direction[1] * t];
        inner_front.push(builder.vertex(map.world(inner[0], inner[1], wf)));
        inner_back.push(builder.vertex(map.world(inner[0], inner[1], wb)));
        let corner = corners.iter().position(|corner| (corner[0] - outer[0]).abs() < 1e-4 && (corner[1] - outer[1]).abs() < 1e-4);
        match corner {
            Some(index) => {
                outer_front.push(corner_front[index]);
                outer_back.push(corner_back[index]);
            }
            None => {
                outer_front.push(builder.vertex(map.world(outer[0], outer[1], wf)));
                outer_back.push(builder.vertex(map.world(outer[0], outer[1], wb)));
            }
        }
    }
    let count = angles.len();
    for i in 0..count {
        let next = (i + 1) % count;
        // Back cap at +w, outward +w.
        builder.quad([outer_back[i], outer_back[next], inner_back[next], inner_back[i]]);
        // Front cap at -w, outward -w.
        builder.quad([outer_front[i], inner_front[i], inner_front[next], outer_front[next]]);
        // Hole wall, outward normal into the opening.
        builder.quad([inner_front[next], inner_front[i], inner_back[i], inner_back[next]]);
    }
    // Outer walls follow the sampled cap boundary so no edge has a T-junction.
    for i in 0..count {
        let next = (i + 1) % count;
        builder.quad([outer_front[i], outer_front[next], outer_back[next], outer_back[i]]);
    }
    builder.finish(label)
}


fn circle_pocket_box_mesh(
    label: &str,
    map: &AxisMap,
    side: &str,
    center: [f32; 2],
    radius: f32,
    depth: f32,
    segments: u32,
) -> Result<Mesh, Error> {
    if !radius.is_finite() || radius <= 0.0 {
        return Err(Error::invalid_input(format!("{label}: pocket radius must be positive, got {radius}")));
    }
    if segments < 8 {
        return Err(Error::invalid_input(format!("{label}: circular pocket needs at least eight segments, got {segments}")));
    }
    if !depth.is_finite() || depth <= 0.0 {
        return Err(Error::invalid_input(format!("{label}: pocket depth must be positive, got {depth}")));
    }
    if depth >= map.sw {
        return Err(Error::invalid_input(format!(
            "{label}: pocket depth {depth} must be less than box thickness {}; use CutCylinderThrough for a through opening",
            map.sw
        )));
    }
    let inward = match side {
        "min" => 1.0,
        "max" => -1.0,
        other => {
            return Err(Error::invalid_input(format!(
                "{label}: pocket side `{other}` must be min or max"
            )));
        }
    };
    let u0 = map.cu - map.su / 2.0;
    let u1 = map.cu + map.su / 2.0;
    let v0 = map.cv - map.sv / 2.0;
    let v1 = map.cv + map.sv / 2.0;
    if center[0] - radius <= u0 || center[0] + radius >= u1 || center[1] - radius <= v0 || center[1] + radius >= v1 {
        return Err(Error::invalid_input(format!(
            "{label}: circular pocket centre {center:?} radius {radius} must lie strictly inside the box face {u0}..{u1} x {v0}..{v1}"
        )));
    }
    let wf = map.cw - map.sw / 2.0;
    let wb = map.cw + map.sw / 2.0;
    let w_open = if side == "min" { wf } else { wb };
    let w_floor = w_open + inward * depth;
    let corners = [[u0, v0], [u1, v0], [u1, v1], [u0, v1]];
    let mut angles: Vec<f32> = (0..segments).map(|i| std::f32::consts::TAU * i as f32 / segments as f32).collect();
    for corner in corners {
        angles.push((corner[1] - center[1]).atan2(corner[0] - center[0]).rem_euclid(std::f32::consts::TAU));
    }
    angles.sort_by(|a, b| a.partial_cmp(b).expect("finite angles"));
    angles.dedup_by(|a, b| (*a - *b).abs() < 1e-5);
    let mut builder = Builder::new();
    let corner_front: Vec<u32> = corners.iter().map(|corner| builder.vertex(map.world(corner[0], corner[1], wf))).collect();
    let corner_back: Vec<u32> = corners.iter().map(|corner| builder.vertex(map.world(corner[0], corner[1], wb))).collect();
    let count = angles.len();
    let mut outer_front = Vec::with_capacity(count);
    let mut outer_back = Vec::with_capacity(count);
    let mut inner_open = Vec::with_capacity(count);
    let mut inner_floor = Vec::with_capacity(count);
    for &angle in &angles {
        let (sin, cos) = angle.sin_cos();
        let direction = [cos, sin];
        let inner = [center[0] + radius * direction[0], center[1] + radius * direction[1]];
        let tx = if direction[0] > 1e-6 {
            (u1 - center[0]) / direction[0]
        }
        else if direction[0] < -1e-6 {
            (u0 - center[0]) / direction[0]
        }
        else {
            f32::INFINITY
        };
        let ty = if direction[1] > 1e-6 {
            (v1 - center[1]) / direction[1]
        }
        else if direction[1] < -1e-6 {
            (v0 - center[1]) / direction[1]
        }
        else {
            f32::INFINITY
        };
        let t = tx.min(ty);
        let outer = [center[0] + direction[0] * t, center[1] + direction[1] * t];
        let corner = corners.iter().position(|corner| (corner[0] - outer[0]).abs() < 1e-4 && (corner[1] - outer[1]).abs() < 1e-4);
        match corner {
            Some(index) => {
                outer_front.push(corner_front[index]);
                outer_back.push(corner_back[index]);
            }
            None => {
                outer_front.push(builder.vertex(map.world(outer[0], outer[1], wf)));
                outer_back.push(builder.vertex(map.world(outer[0], outer[1], wb)));
            }
        }
        inner_open.push(builder.vertex(map.world(inner[0], inner[1], w_open)));
        inner_floor.push(builder.vertex(map.world(inner[0], inner[1], w_floor)));
    }
    let floor_center = builder.vertex(map.world(center[0], center[1], w_floor));
    for i in 0..count {
        let next = (i + 1) % count;
        // Open face annulus between the sampled outer boundary and the opening circle.
        if side == "min" {
            builder.quad([inner_open[i], inner_open[next], outer_front[next], outer_front[i]]);
        }
        else {
            builder.quad([inner_open[i], outer_back[i], outer_back[next], inner_open[next]]);
        }
        // Pocket floor disk faces back toward the opening.
        if side == "min" {
            builder.tri([floor_center, inner_floor[next], inner_floor[i]]);
        }
        else {
            builder.tri([floor_center, inner_floor[i], inner_floor[next]]);
        }
        // Pocket wall normals point into the opening.
        if side == "min" {
            builder.quad([inner_open[next], inner_open[i], inner_floor[i], inner_floor[next]]);
        }
        else {
            builder.quad([inner_open[i], inner_open[next], inner_floor[next], inner_floor[i]]);
        }
        // Outer wall follows every sampled boundary segment.
        builder.quad([outer_front[i], outer_front[next], outer_back[next], outer_back[i]]);
    }
    // Closed opposite face.
    if side == "min" {
        builder.quad([corner_back[0], corner_back[1], corner_back[2], corner_back[3]]);
    }
    else {
        builder.quad([corner_front[0], corner_front[3], corner_front[2], corner_front[1]]);
    }
    builder.finish(label)
}


fn chamfer_edges(
    label: &str,
    mesh: &Mesh,
    width: f32,
    segments: u32,
    selection: Option<&[[u32; 2]]>,
) -> Result<Mesh, Error> {
    if !width.is_finite() || width <= 0.0 {
        return Err(Error::invalid_input(format!("{label}: chamfer width must be positive, got {width}")));
    }
    if segments != 1 {
        return Err(Error::invalid_input(format!("{label}: chamfer supports one segment, got {segments}")));
    }
    let mut pairs = std::collections::BTreeSet::new();
    for face in mesh.faces() {
        let ids = &face.vertices;
        for index in 0..ids.len() {
            let (a, b) = (ids[index].0, ids[(index + 1) % ids.len()].0);
            pairs.insert(if a < b { (a, b) } else { (b, a) });
        }
    }
    let edges: Vec<Edge> = match selection {
        None => pairs.into_iter().map(|(a, b)| Edge::new(VertexId(a), VertexId(b))).collect(),
        Some(selected) => {
            if selected.is_empty() {
                return Err(Error::invalid_input(format!("{label}: chamfer edge selection is empty")));
            }
            let mut chosen = std::collections::BTreeSet::new();
            for &[a, b] in selected {
                let key = if a < b { (a, b) } else { (b, a) };
                if a == b || !pairs.contains(&key) {
                    return Err(Error::invalid_input(format!(
                        "{label}: chamfer selects edge {a}-{b}, which the evaluated mesh does not have"
                    )));
                }
                chosen.insert(key);
            }
            chosen.into_iter().map(|(a, b)| Edge::new(VertexId(a), VertexId(b))).collect()
        }
    };
    mesh.bevel_edges(&edges, width, segments)
        .map_err(|error| Error::invalid_input(format!("{label}: chamfer: {}", error.message)))
}

fn cylinder_mesh(
    label: &str,
    radius: f32,
    inner: Option<f32>,
    height: f32,
    center: [f32; 3],
    axis: &str,
    segments: u32,
    origin: [f32; 3],
) -> Result<Mesh, Error> {
    if radius <= 0.0 || height <= 0.0 {
        return Err(Error::invalid_input(format!(
            "{label}: cylinder radius and height must be positive, got r={radius}, h={height}"
        )));
    }
    if let Some(inner) = inner
        && (inner <= 0.0 || inner >= radius)
    {
        return Err(Error::invalid_input(format!(
            "{label}: cylinder inner radius must be in (0, {radius}), got {inner}"
        )));
    }
    if segments < 3 {
        return Err(Error::invalid_input(format!("{label}: cylinder needs at least three segments, got {segments}")));
    }
    let unit_size = match axis {
        "z" => [radius * 2.0, radius * 2.0, height],
        "x" => [height, radius * 2.0, radius * 2.0],
        "y" => [radius * 2.0, height, radius * 2.0],
        other => return Err(Error::invalid_input(format!("{label}: cylinder axis `{other}` must be x, y or z"))),
    };
    let map = AxisMap::for_axis(axis, unit_size, center, label, origin)?;
    let wf = map.cw - height / 2.0;
    let wb = map.cw + height / 2.0;
    let n = segments as usize;
    let mut builder = Builder::new();
    let mut outer_front = Vec::with_capacity(n);
    let mut outer_back = Vec::with_capacity(n);
    for i in 0..n {
        let angle = std::f32::consts::TAU * i as f32 / segments as f32;
        let (sin, cos) = angle.sin_cos();
        outer_front.push(builder.vertex(map.world(map.cu + radius * cos, map.cv + radius * sin, wf)));
        outer_back.push(builder.vertex(map.world(map.cu + radius * cos, map.cv + radius * sin, wb)));
    }
    for i in 0..n {
        let next = (i + 1) % n;
        builder.quad([outer_front[i], outer_front[next], outer_back[next], outer_back[i]]);
    }
    if let Some(inner) = inner {
        let mut inner_front = Vec::with_capacity(n);
        let mut inner_back = Vec::with_capacity(n);
        for i in 0..n {
            let angle = std::f32::consts::TAU * i as f32 / segments as f32;
            let (sin, cos) = angle.sin_cos();
            inner_front.push(builder.vertex(map.world(map.cu + inner * cos, map.cv + inner * sin, wf)));
            inner_back.push(builder.vertex(map.world(map.cu + inner * cos, map.cv + inner * sin, wb)));
        }
        for i in 0..n {
            let next = (i + 1) % n;
            builder.quad([inner_front[next], inner_front[i], inner_back[i], inner_back[next]]);
            // Front cap annulus at -w, outward -w.
            builder.quad([outer_front[i], inner_front[i], inner_front[next], outer_front[next]]);
            // Back cap annulus at +w, outward +w.
            builder.quad([outer_back[i], outer_back[next], inner_back[next], inner_back[i]]);
        }
    }
    else {
        let front_center = builder.vertex(map.world(map.cu, map.cv, wf));
        let back_center = builder.vertex(map.world(map.cu, map.cv, wb));
        for i in 0..n {
            let next = (i + 1) % n;
            builder.tri([front_center, outer_front[next], outer_front[i]]);
            builder.tri([back_center, outer_back[i], outer_back[next]]);
        }
    }
    builder.finish(label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use open3d_document::construction::ConstructionParameter;

    fn parameter(name: &str, value: f32, min: f32, max: f32, unit: &str) -> ConstructionParameter {
        ConstructionParameter { name: name.to_owned(), value, min, max, unit: unit.to_owned() }
    }

    fn panel(width: f32) -> ConstructionDefinition {
        let x = Expr::parameter("width");
        ConstructionDefinition {
            name: "panel".to_owned(),
            parameters: vec![parameter("width", width, 50.0, 200.0, "mm")],
            operations: vec![
                ConstructionOperation::Box {
                    size: [x, Expr::constant(80.0), Expr::constant(2.0)],
                    center: [Expr::constant(0.0), Expr::constant(0.0), Expr::constant(0.0)],
                },
                ConstructionOperation::CutBoxThrough {
                    axis: "z".to_owned(),
                    min: [Expr::constant(-10.0), Expr::constant(-5.0)],
                    max: [Expr::constant(10.0), Expr::constant(5.0)],
                },
            ],
            version: 1,
            local_origin: Default::default(),
            selection_sets: Default::default(),
        }
    }

    #[test]
    fn rectangular_cut_removes_real_material_and_tracks_parameters() {
        let first = evaluate(&panel(100.0)).expect("panel");
        assert!((first.signed_volume() - 15_600.0).abs() < 0.5, "volume {}", first.signed_volume());
        let second = evaluate(&panel(120.0)).expect("wider panel");
        assert!((second.signed_volume() - 18_800.0).abs() < 0.5, "volume {}", second.signed_volume());
    }

    #[test]
fn circular_through_cut_removes_a_polygonal_hole_matching_its_area() {
        let mut record = panel(100.0);
        record.operations[1] = ConstructionOperation::CutCylinderThrough {
            axis: "z".to_owned(),
            center: [Expr::constant(5.0), Expr::constant(-5.0)],
            radius: Expr::constant(10.0),
            segments: 64,
        };
        let mesh = evaluate(&record).expect("circular hole");
        let polygon_area = 0.5 * 64.0 * 10.0 * 10.0 * (std::f32::consts::TAU / 64.0).sin();
        let expected = 16_000.0 - polygon_area * 2.0;
        assert!((mesh.signed_volume() - expected).abs() < 0.5, "volume {} expected {expected}", mesh.signed_volume());
        assert!(mesh.faces().count() > 100);

        record.operations[1] = ConstructionOperation::CutCylinderThrough {
            axis: "z".to_owned(),
            center: [Expr::constant(45.0), Expr::constant(0.0)],
            radius: Expr::constant(10.0),
            segments: 64,
        };
        let error = evaluate(&record).expect_err("hole outside face");
        assert!(error.message.contains("must lie strictly inside"), "{}", error.message);

        record.operations[1] = ConstructionOperation::CutCylinderThrough {
            axis: "z".to_owned(),
            center: [Expr::constant(0.0), Expr::constant(0.0)],
            radius: Expr::constant(10.0),
            segments: 4,
        };
        let error = evaluate(&record).expect_err("too few segments");
        assert!(error.message.contains("at least eight segments"), "{}", error.message);
    }

    #[test]
    fn annular_cylinder_is_closed_and_refuses_invalid_radii() {
        let record = ConstructionDefinition {
            name: "barrel".to_owned(),
            parameters: vec![],
            operations: vec![ConstructionOperation::Cylinder {
                radius: Expr::constant(10.0),
                inner_radius: Some(Expr::constant(6.0)),
                height: Expr::constant(8.0),
                center: [Expr::constant(0.0), Expr::constant(0.0), Expr::constant(0.0)],
                axis: "x".to_owned(),
                segments: 96,
            }],
            version: 1,
            local_origin: Default::default(),
            selection_sets: Default::default(),
        };
        let mesh = evaluate(&record).expect("tube");
        let expected = 0.5 * 96.0 * (std::f32::consts::TAU / 96.0).sin() * (100.0 - 36.0) * 8.0;
        assert!((mesh.signed_volume() - expected).abs() < 1.0, "volume {} expected {expected}", mesh.signed_volume());
        let invalid = ConstructionDefinition {
            operations: vec![ConstructionOperation::Cylinder {
                radius: Expr::constant(5.0),
                inner_radius: Some(Expr::constant(5.0)),
                height: Expr::constant(8.0),
                center: [Expr::constant(0.0), Expr::constant(0.0), Expr::constant(0.0)],
                axis: "z".to_owned(),
                segments: 24,
            }],
            ..record
        };
        assert!(evaluate(&invalid).is_err(), "inner radius equal to outer must be refused");
    }

    #[test]
    fn local_origin_translates_the_evaluated_mesh_and_selection_sets_are_bounded() {
        let mut shifted = panel(100.0);
        shifted.local_origin = [Expr::constant(200.0), Expr::constant(-10.0), Expr::constant(3.0)];
        let mesh = evaluate(&shifted).expect("shifted panel");
        let xs: Vec<f32> = mesh.vertices().map(|vertex| vertex.position[0]).collect();
        let ys: Vec<f32> = mesh.vertices().map(|vertex| vertex.position[1]).collect();
        let min_x = xs.iter().copied().fold(f32::INFINITY, f32::min);
        let max_x = xs.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let min_y = ys.iter().copied().fold(f32::INFINITY, f32::min);
        assert!((min_x - 150.0).abs() < 1e-3, "min x {min_x}");
        assert!((max_x - 250.0).abs() < 1e-3, "max x {max_x}");
        assert!((min_y + 50.0).abs() < 1e-3, "min y {min_y}");

        shifted.selection_sets = std::collections::BTreeMap::from([("slot".to_owned(), vec![2])]);
        let table = open3d_document::construction::Construction {
            definitions: std::collections::BTreeMap::from([(0, shifted)]),
            deform: None,
            hairstyle: None,
        };
        let error = table.validate().expect_err("missing operation reference");
        assert!(error.message.contains("selection set `slot`"), "{}", error.message);

        let mut unsorted = panel(100.0);
        unsorted.selection_sets = std::collections::BTreeMap::from([("slot".to_owned(), vec![1, 0])]);
        let table = open3d_document::construction::Construction { definitions: std::collections::BTreeMap::from([(0, unsorted)]), deform: None, hairstyle: None };
        let error = table.validate().expect_err("descending selection set");
        assert!(error.message.contains("strictly increasing"), "{}", error.message);

        let mut future = panel(100.0);
        future.version = 2;
        let table = open3d_document::construction::Construction { definitions: std::collections::BTreeMap::from([(0, future)]), deform: None, hairstyle: None };
        let error = table.validate().expect_err("unsupported source version");
        assert!(error.message.contains("unsupported source version 2"), "{}", error.message);
    }

    #[test]
    fn replace_and_remove_operations_are_atomic_and_shift_selection_sets() {
        let mut panel_record = panel(100.0);
        panel_record
            .replace_operation(
                1,
                ConstructionOperation::CutBoxThrough {
                    axis: "z".to_owned(),
                    min: [Expr::constant(-5.0), Expr::constant(-5.0)],
                    max: [Expr::constant(5.0), Expr::constant(5.0)],
                },
            )
            .expect("replace cut");
        let narrower = evaluate(&panel_record).expect("narrower cut");
        assert!((narrower.signed_volume() - 15_800.0).abs() < 0.5, "volume {}", narrower.signed_volume());
        assert!(panel_record.replace_operation(9, ConstructionOperation::Box {
            size: [Expr::constant(1.0), Expr::constant(1.0), Expr::constant(1.0)],
            center: Default::default(),
        }).is_err());

        panel_record.selection_sets = std::collections::BTreeMap::from([("cut".to_owned(), vec![1])]);
        let semantic_conflict = panel_record
            .replace_operation(
                1,
                ConstructionOperation::CutCylinderThrough {
                    axis: "z".to_owned(),
                    center: [Expr::constant(0.0), Expr::constant(0.0)],
                    radius: Expr::constant(4.0),
                    segments: 32,
                },
            )
            .expect_err("replacing the referenced cut kind must report a selection conflict");
        assert!(semantic_conflict.message.contains("selection set `cut`"), "{}", semantic_conflict.message);
        let unchanged = evaluate(&panel_record).expect("rejected replacement keeps narrow cut");
        assert!((unchanged.signed_volume() - 15_800.0).abs() < 0.5, "volume {}", unchanged.signed_volume());
        let conflict = panel_record.remove_operation(1).expect_err("referenced operation cannot be removed");
        assert!(conflict.message.contains("selection set `cut`"), "{}", conflict.message);

        let mut three = panel_record.clone();
        three.operations.push(ConstructionOperation::Sweep { path: vec![], profile: vec![] });
        three.selection_sets = std::collections::BTreeMap::from([("tail".to_owned(), vec![1, 2])]);
        three.remove_operation(0).expect("remove first operation");
        assert_eq!(three.selection_sets["tail"], vec![0, 1]);

        panel_record.selection_sets.clear();
        panel_record.remove_operation(1).expect("remove cut");
        let solid = evaluate(&panel_record).expect("solid box");
        assert!((solid.signed_volume() - 16_000.0).abs() < 0.5, "volume {}", solid.signed_volume());
        assert!(panel_record.remove_operation(4).is_err());
    }

    #[test]
fn chamfer_cuts_every_plain_box_edge_and_preserves_cut_geometry() {
        let mut plain = panel(100.0);
        plain.operations.truncate(1);
        let unchamfered = evaluate(&plain).expect("plain box");
        assert_eq!(unchamfered.faces().count(), 6);

        let mut chamfered = plain.clone();
        chamfered.operations.push(ConstructionOperation::Chamfer { width: Expr::constant(0.25), segments: 1, edges: None });
        let mesh = evaluate(&chamfered).expect("chamfered box");
        assert!(mesh.faces().count() > unchamfered.faces().count());
        assert!(mesh.signed_volume() < unchamfered.signed_volume());
        assert!((mesh.signed_volume() - unchamfered.signed_volume()).abs() < 30.0, "chamfer volume {} vs base {}", mesh.signed_volume(), unchamfered.signed_volume());

        let cut_only = evaluate(&panel(100.0)).expect("through-cut panel");
        let mut combined = panel(100.0);
        combined.operations.push(ConstructionOperation::Chamfer { width: Expr::constant(0.25), segments: 1, edges: None });
        let combined_mesh = evaluate(&combined).expect("cut + chamfer");
        assert!(
            combined_mesh.faces().count() > cut_only.faces().count(),
            "chamfer must add edge and rim faces around the existing cut"
        );
        assert!(combined_mesh.signed_volume() > 0.0, "cut + chamfer must stay outward-facing");
        assert!(
            combined_mesh.signed_volume() < cut_only.signed_volume(),
            "cut + chamfer {} vs cut {}", combined_mesh.signed_volume(), cut_only.signed_volume()
        );
        assert!(
            (combined_mesh.signed_volume() - cut_only.signed_volume()).abs() < 50.0,
            "chamfer after cut removed too much material: {} vs {}",
            combined_mesh.signed_volume(),
            cut_only.signed_volume()
        );

        chamfered.operations[1] = ConstructionOperation::Chamfer { width: Expr::constant(0.25), segments: 2, edges: None };
        let error = evaluate(&chamfered).expect_err("multi-segment chamfer refused");
        assert!(error.message.contains("one segment"), "{}", error.message);
    }

    #[test]
    fn chamfer_accepts_a_closed_local_edge_loop_and_refuses_open_or_unknown_edges() {
        let mut plain = panel(100.0);
        plain.operations.truncate(1);
        let base = evaluate(&plain).expect("plain box");
        let top = base.vertices().map(|vertex| vertex.position[2]).fold(f32::NEG_INFINITY, f32::max);
        let loop_face = base.faces().find(|face| {
            face.vertices.iter().all(|id| (base.position(*id).expect("alive")[2] - top).abs() < 1e-4)
        }).expect("top face");
        let mut selected = Vec::new();
        for index in 0..loop_face.vertices.len() {
            selected.push([loop_face.vertices[index].0, loop_face.vertices[(index + 1) % loop_face.vertices.len()].0]);
        }

        let mut top_edges = plain.clone();
        top_edges.operations.push(ConstructionOperation::Chamfer {
            width: Expr::constant(0.5),
            segments: 1,
            edges: Some(selected.clone()),
        });
        let partial = evaluate(&top_edges).expect("top face perimeter chamfer");
        assert!(partial.faces().count() > base.faces().count());
        assert!(partial.signed_volume() < base.signed_volume());
        assert!(partial.signed_volume() > 0.0);

        let mut all_edges = plain.clone();
        all_edges.operations.push(ConstructionOperation::Chamfer { width: Expr::constant(0.5), segments: 1, edges: None });
        let full = evaluate(&all_edges).expect("all-edge chamfer");
        assert!(partial.signed_volume() > full.signed_volume(), "partial {} vs full {}", partial.signed_volume(), full.signed_volume());

        top_edges.operations[1] = ConstructionOperation::Chamfer {
            width: Expr::constant(0.5),
            segments: 1,
            edges: Some(vec![selected[0]]),
        };
        let error = evaluate(&top_edges).expect_err("open one-edge selection tears the body");
        assert!(error.message.contains("leaves the body open"), "{}", error.message);

        top_edges.operations[1] = ConstructionOperation::Chamfer {
            width: Expr::constant(0.5),
            segments: 1,
            edges: Some(vec![[999_999, 999_998]]),
        };
        let error = evaluate(&top_edges).expect_err("unknown edge is refused");
        assert!(error.message.contains("does not have"), "{}", error.message);

        top_edges.operations[1] = ConstructionOperation::Chamfer {
            width: Expr::constant(0.5),
            segments: 1,
            edges: Some(vec![]),
        };
        let error = evaluate(&top_edges).expect_err("empty selection is refused");
        assert!(error.message.contains("selection is empty"), "{}", error.message);
    }

    #[test]
    fn chamfer_after_circular_cut_and_blind_pocket_keeps_solid_topology() {
        let mut circular = panel(100.0);
        circular.operations[1] = ConstructionOperation::CutCylinderThrough {
            axis: "z".to_owned(),
            center: [Expr::constant(5.0), Expr::constant(-5.0)],
            radius: Expr::constant(8.0),
            segments: 32,
        };
        let circular_cut = evaluate(&circular).expect("circular cut");
        circular.operations.push(ConstructionOperation::Chamfer { width: Expr::constant(0.05), segments: 1, edges: None });
        let circular_chamfered = evaluate(&circular).expect("circular cut + chamfer");
        assert!(circular_chamfered.faces().count() > circular_cut.faces().count());
        assert!(circular_chamfered.signed_volume() > 0.0);
        assert!(circular_chamfered.signed_volume() < circular_cut.signed_volume());

        let mut pocket = panel(100.0);
        pocket.operations[1] = ConstructionOperation::CutBoxBlind {
            axis: "z".to_owned(),
            side: "max".to_owned(),
            min: [Expr::constant(-10.0), Expr::constant(-5.0)],
            max: [Expr::constant(10.0), Expr::constant(5.0)],
            depth: Expr::constant(0.8),
        };
        let pocket_cut = evaluate(&pocket).expect("blind pocket");
        pocket.operations.push(ConstructionOperation::Chamfer { width: Expr::constant(0.1), segments: 1, edges: None });
        let pocket_chamfered = evaluate(&pocket).expect("blind pocket + chamfer");
        assert!(pocket_chamfered.faces().count() > pocket_cut.faces().count());
        assert!(pocket_chamfered.signed_volume() > 0.0);
        assert!(pocket_chamfered.signed_volume() < pocket_cut.signed_volume());
    }

    #[test]
fn stacked_rectangular_cuts_remove_through_holes_pockets_and_cross_axis_slots() {
        let through_z = |x0: f32, y0: f32, x1: f32, y1: f32| ConstructionOperation::CutBoxThrough {
            axis: "z".to_owned(),
            min: [Expr::constant(x0), Expr::constant(y0)],
            max: [Expr::constant(x1), Expr::constant(y1)],
        };
        let mut record = ConstructionDefinition {
            name: "multi-cut-plate".to_owned(),
            parameters: vec![],
            operations: vec![
                ConstructionOperation::Box {
                    size: [Expr::constant(100.0), Expr::constant(80.0), Expr::constant(10.0)],
                    center: [Expr::constant(0.0), Expr::constant(0.0), Expr::constant(0.0)],
                },
                through_z(-20.0, -10.0, -5.0, 10.0),
                through_z(5.0, -10.0, 20.0, 10.0),
            ],
            version: 1,
            local_origin: Default::default(),
            selection_sets: Default::default(),
        };
        let two_holes = evaluate(&record).expect("two rectangular through holes");
        assert!((two_holes.signed_volume() - 74_000.0).abs() < 0.5, "volume {}", two_holes.signed_volume());

        record.operations.push(ConstructionOperation::CutBoxBlind {
            axis: "z".to_owned(),
            side: "max".to_owned(),
            min: [Expr::constant(-25.0), Expr::constant(-5.0)],
            max: [Expr::constant(-10.0), Expr::constant(5.0)],
            depth: Expr::constant(2.0),
        });
        let overlapping_pocket = evaluate(&record).expect("pocket overlapping a through hole");
        assert!((overlapping_pocket.signed_volume() - 73_900.0).abs() < 0.5, "volume {}", overlapping_pocket.signed_volume());

        record.operations[1] = ConstructionOperation::CutBoxThrough {
            axis: "x".to_owned(),
            min: [Expr::constant(-10.0), Expr::constant(-2.0)],
            max: [Expr::constant(10.0), Expr::constant(2.0)],
        };
        record.operations[2] = through_z(-5.0, -30.0, 5.0, -15.0);
        record.operations.truncate(3);
        let cross_axis = evaluate(&record).expect("cross-axis through cuts");
        assert!((cross_axis.signed_volume() - 70_500.0).abs() < 0.5, "volume {}", cross_axis.signed_volume());

        record.operations.push(ConstructionOperation::Chamfer { width: Expr::constant(0.1), segments: 1, edges: None });
        let chamfered = evaluate(&record).expect("chamfer after stacked cross-axis cuts");
        assert!(chamfered.faces().count() >= 14, "chamfered stack lost faces: {}", chamfered.faces().count());
        assert!(chamfered.signed_volume() > 0.0 && chamfered.signed_volume() < cross_axis.signed_volume(), "chamfered volume {} vs {}", chamfered.signed_volume(), cross_axis.signed_volume());

        record.operations.pop();
        record.operations[2] = through_z(60.0, -10.0, 70.0, 10.0);
        let error = evaluate(&record).expect_err("outside stacked cut");
        assert!(error.message.contains("must lie strictly inside"), "{}", error.message);

        record.operations[2] = ConstructionOperation::CutCylinderThrough {
            axis: "z".to_owned(),
            center: [Expr::constant(0.0), Expr::constant(0.0)],
            radius: Expr::constant(5.0),
            segments: 32,
        };
        let mixed = evaluate(&record).expect("circular and rectangular cuts cooperate through solid subtraction");
        assert!(mixed.signed_volume() > 71_000.0, "volume {}", mixed.signed_volume());
        assert!(mixed.signed_volume() < 72_000.0, "volume {}", mixed.signed_volume());
        record.operations.push(ConstructionOperation::Chamfer { width: Expr::constant(0.1), segments: 1, edges: None });
        let mixed_chamfered = evaluate(&record).expect("chamfer after mixed stacked cuts");
        assert!(mixed_chamfered.signed_volume() > 0.0 && mixed_chamfered.signed_volume() < mixed.signed_volume(), "volume {}", mixed_chamfered.signed_volume());
        record.operations.pop();
    }

    #[test]
    fn multiple_circular_holes_and_a_rectangular_slot_remove_exact_volume() {
        let mut record = ConstructionDefinition {
            name: "round-mixed-plate".to_owned(),
            parameters: vec![],
            operations: vec![
                ConstructionOperation::Box {
                    size: [Expr::constant(100.0), Expr::constant(80.0), Expr::constant(10.0)],
                    center: [Expr::constant(0.0), Expr::constant(0.0), Expr::constant(0.0)],
                },
                ConstructionOperation::CutCylinderThrough {
                    axis: "z".to_owned(),
                    center: [Expr::constant(-20.0), Expr::constant(0.0)],
                    radius: Expr::constant(10.0),
                    segments: 64,
                },
                ConstructionOperation::CutCylinderThrough {
                    axis: "z".to_owned(),
                    center: [Expr::constant(20.0), Expr::constant(0.0)],
                    radius: Expr::constant(10.0),
                    segments: 64,
                },
            ],
            version: 1,
            local_origin: Default::default(),
            selection_sets: Default::default(),
        };
        let disk_area = 0.5 * 64.0 * 10.0 * 10.0 * (std::f32::consts::TAU / 64.0).sin();
        let two_holes = evaluate(&record).expect("two circular holes through one box");
        let expected = 80_000.0 - 2.0 * disk_area * 10.0;
        assert!((two_holes.signed_volume() - expected).abs() < 0.5, "volume {} expected {expected}", two_holes.signed_volume());

        record.operations.push(ConstructionOperation::CutBoxThrough {
            axis: "z".to_owned(),
            min: [Expr::constant(-5.0), Expr::constant(-25.0)],
            max: [Expr::constant(5.0), Expr::constant(-15.0)],
        });
        let mixed = evaluate(&record).expect("two circular holes plus a rectangular slot");
        assert!((mixed.signed_volume() - (expected - 1_000.0)).abs() < 0.5, "volume {}", mixed.signed_volume());
    }

    #[test]
    fn overlapping_and_face_touching_boxes_union_while_edge_touching_and_non_box_overlap_are_refused() {
        let box_at = |x: f32, y: f32, z: f32| ConstructionOperation::Box {
            size: [Expr::constant(10.0), Expr::constant(10.0), Expr::constant(10.0)],
            center: [Expr::constant(x), Expr::constant(y), Expr::constant(z)],
        };
        let mut record = ConstructionDefinition {
            name: "assembly".to_owned(),
            parameters: vec![],
            operations: vec![
                box_at(-15.0, 0.0, 0.0),
                box_at(15.0, 0.0, 0.0),
                ConstructionOperation::Cylinder {
                    radius: Expr::constant(5.0),
                    inner_radius: None,
                    height: Expr::constant(10.0),
                    center: [Expr::constant(0.0), Expr::constant(0.0), Expr::constant(60.0)],
                    axis: "z".to_owned(),
                    segments: 32,
                },
            ],
            version: 1,
            local_origin: Default::default(),
            selection_sets: Default::default(),
        };
        let mesh = evaluate(&record).expect("disjoint assembly");
        let cylinder_volume = 0.5 * 32.0 * 25.0 * (std::f32::consts::TAU / 32.0).sin() * 10.0;
        let expected = 2_000.0 + cylinder_volume;
        assert!((mesh.signed_volume() - expected).abs() < 0.5, "volume {} expected {expected}", mesh.signed_volume());

        record.operations[2] = box_at(-9.0, 0.0, 0.0);
        let overlapping = evaluate(&record).expect("overlapping boxes union");
        assert!((overlapping.signed_volume() - 2_600.0).abs() < 0.01, "volume {}", overlapping.signed_volume());
        let (min, max) = mesh_bounds(&overlapping);
        assert_eq!(min, [-20.0, -5.0, -5.0]);
        assert_eq!(max, [20.0, 5.0, 5.0]);

        record.operations[2] = box_at(-5.0, 0.0, 0.0);
        let touching = evaluate(&record).expect("face-touching boxes union");
        assert!((touching.signed_volume() - 3_000.0).abs() < 0.01, "volume {}", touching.signed_volume());

        record.operations[2] = box_at(-5.0, 10.0, 0.0);
        let error = evaluate(&record).expect_err("edge-touching boxes are non-manifold");
        assert!(error.message.contains("non-manifold union"), "{}", error.message);

        record.operations[2] = ConstructionOperation::Box {
            size: [Expr::constant(4.0), Expr::constant(4.0), Expr::constant(4.0)],
            center: [Expr::constant(-15.0), Expr::constant(0.0), Expr::constant(0.0)],
        };
        let nested = evaluate(&record).expect("nested box leaves outer boundary");
        assert!((nested.signed_volume() - 2_000.0).abs() < 0.01, "volume {}", nested.signed_volume());

        record.operations[2] = ConstructionOperation::Cylinder {
            radius: Expr::constant(3.0),
            inner_radius: None,
            height: Expr::constant(20.0),
            center: [Expr::constant(-15.0), Expr::constant(0.0), Expr::constant(0.0)],
            axis: "z".to_owned(),
            segments: 32,
        };
        let cylinder_union = evaluate(&record).expect("protruding cylinder and disjoint box union");
        let disk_area = 0.5 * 32.0 * 9.0 * (std::f32::consts::TAU / 32.0).sin();
        let expected_union = 2_000.0 + 2.0 * 5.0 * disk_area;
        assert!((cylinder_union.signed_volume() - expected_union).abs() < 2.0, "volume {} expected {expected_union}", cylinder_union.signed_volume());

        record.operations[2] = ConstructionOperation::Cylinder {
            radius: Expr::constant(5.0),
            inner_radius: None,
            height: Expr::constant(10.0),
            center: [Expr::constant(-15.0), Expr::constant(0.0), Expr::constant(0.0)],
            axis: "z".to_owned(),
            segments: 32,
        };
        let tangent = evaluate(&record).expect("cylinder tangent to every box face stays inside the union");
        assert!((tangent.signed_volume() - 2_000.0).abs() < 2.0, "volume {}", tangent.signed_volume());

        record.operations = vec![ConstructionOperation::CutBoxThrough {
            axis: "z".to_owned(),
            min: [Expr::constant(-1.0), Expr::constant(-1.0)],
            max: [Expr::constant(1.0), Expr::constant(1.0)],
        }];
        let error = evaluate(&record).expect_err("modifier without a body");
        assert!(error.message.contains("must follow an additive body"), "{}", error.message);
    }

    #[test]
fn blind_rectangular_pockets_remove_depth_from_either_face_and_refuse_through_or_invalid_depths() {
        let pocket = |side: &str, depth: f32| ConstructionDefinition {
            name: "pocketed-plate".to_owned(),
            parameters: vec![],
            operations: vec![
                ConstructionOperation::Box {
                    size: [Expr::constant(100.0), Expr::constant(80.0), Expr::constant(10.0)],
                    center: [Expr::constant(0.0), Expr::constant(0.0), Expr::constant(0.0)],
                },
                ConstructionOperation::CutBoxBlind {
                    axis: "z".to_owned(),
                    side: side.to_owned(),
                    min: [Expr::constant(-10.0), Expr::constant(-5.0)],
                    max: [Expr::constant(10.0), Expr::constant(5.0)],
                    depth: Expr::constant(depth),
                },
            ],
            version: 1,
            local_origin: Default::default(),
            selection_sets: Default::default(),
        };
        for side in ["min", "max"] {
            let mesh = evaluate(&pocket(side, 4.0)).expect("blind pocket");
            assert!((mesh.signed_volume() - 79_200.0).abs() < 0.5, "{side} volume {}", mesh.signed_volume());
            let shallow = evaluate(&pocket(side, 1.0)).expect("shallow pocket");
            assert!((shallow.signed_volume() - 79_800.0).abs() < 0.5, "{side} shallow volume {}", shallow.signed_volume());
        }
        let too_deep = evaluate(&pocket("min", 10.0)).expect_err("through depth");
        assert!(too_deep.message.contains("less than box thickness"), "{}", too_deep.message);
        let zero = evaluate(&pocket("max", 0.0)).expect_err("zero depth");
        assert!(zero.message.contains("depth must be positive"), "{}", zero.message);
        let bad_side = evaluate(&pocket("center", 2.0)).expect_err("bad side");
        assert!(bad_side.message.contains("must be min or max"), "{}", bad_side.message);
    }

    #[test]
fn circular_blind_pockets_remove_a_polygonal_disk_depth_and_refuse_invalid_geometry() {
        let pocket = |side: &str, depth: f32, segments: u32, cx: f32| ConstructionDefinition {
            name: "round-pocket-plate".to_owned(),
            parameters: vec![],
            operations: vec![
                ConstructionOperation::Box {
                    size: [Expr::constant(100.0), Expr::constant(80.0), Expr::constant(10.0)],
                    center: [Expr::constant(0.0), Expr::constant(0.0), Expr::constant(0.0)],
                },
                ConstructionOperation::CutCylinderBlind {
                    axis: "z".to_owned(),
                    side: side.to_owned(),
                    center: [Expr::constant(cx), Expr::constant(-5.0)],
                    radius: Expr::constant(10.0),
                    depth: Expr::constant(depth),
                    segments,
                },
            ],
            version: 1,
            local_origin: Default::default(),
            selection_sets: Default::default(),
        };
        let polygon_area = 0.5 * 64.0 * 10.0 * 10.0 * (std::f32::consts::TAU / 64.0).sin();
        for side in ["min", "max"] {
            let mesh = evaluate(&pocket(side, 4.0, 64, 5.0)).expect("blind circular pocket");
            let expected = 80_000.0 - polygon_area * 4.0;
            assert!((mesh.signed_volume() - expected).abs() < 0.5, "{side} volume {} expected {expected}", mesh.signed_volume());
        }
        let through = evaluate(&pocket("min", 10.0, 64, 5.0)).expect_err("through depth");
        assert!(through.message.contains("less than box thickness"), "{}", through.message);
        let coarse = evaluate(&pocket("max", 4.0, 4, 5.0)).expect_err("coarse segments");
        assert!(coarse.message.contains("at least eight segments"), "{}", coarse.message);
        let outside = evaluate(&pocket("min", 4.0, 64, 45.0)).expect_err("outside circle");
        assert!(outside.message.contains("must lie strictly inside"), "{}", outside.message);
        let bad_side = evaluate(&pocket("center", 4.0, 64, 5.0)).expect_err("bad side");
        assert!(bad_side.message.contains("must be min or max"), "{}", bad_side.message);
    }

    #[test]
    fn invalid_sweep_and_out_of_bounds_cut_are_refused_explicitly() {
        let mut record = panel(100.0);
        record.operations = vec![ConstructionOperation::Sweep {
            path: vec![[Expr::constant(0.0), Expr::constant(0.0), Expr::constant(0.0)]],
            profile: vec![[0.0, 0.0]],
        }];
        let error = evaluate(&record).expect_err("sweep unsupported");
        assert!(error.message.contains("sweep"), "{}", error.message);
        let mut outside = panel(100.0);
        outside.operations[1] = ConstructionOperation::CutBoxThrough {
            axis: "z".to_owned(),
            min: [Expr::constant(-60.0), Expr::constant(-5.0)],
            max: [Expr::constant(10.0), Expr::constant(5.0)],
        };
        assert!(evaluate(&outside).is_err(), "cut crossing the border must be refused");
    }

    #[test]
    fn sweep_and_loft_operations_evaluate_to_closed_bodies() {
        let point = |x: f32, y: f32, z: f32| [Expr::constant(x), Expr::constant(y), Expr::constant(z)];
        let swept = ConstructionDefinition {
            name: "swept-bar".to_owned(),
            parameters: vec![],
            operations: vec![ConstructionOperation::Sweep {
                path: vec![point(0.0, 0.0, 0.0), point(0.0, 60.0, 0.0)],
                profile: vec![[-10.0, 10.0], [10.0, 10.0], [10.0, -10.0], [-10.0, -10.0]],
            }],
            version: 1,
            local_origin: Default::default(),
            selection_sets: Default::default(),
        };
        let mesh = evaluate(&swept).expect("swept bar");
        assert_eq!(mesh.faces().count(), 6);
        assert!((mesh.signed_volume() - 24_000.0).abs() < 1.0, "sweep volume {}", mesh.signed_volume());
        let bounds = mesh_bounds(&mesh);
        assert!((bounds.0[1] - 0.0).abs() < 1e-3 && (bounds.1[1] - 60.0).abs() < 1e-3, "sweep y bounds {bounds:?}");

        let ring = |y: f32, half: f32| vec![point(-half, y, half), point(half, y, half), point(half, y, -half), point(-half, y, -half)];
        let lofted = ConstructionDefinition {
            name: "lofted-frustum".to_owned(),
            parameters: vec![],
            operations: vec![ConstructionOperation::Loft { sections: vec![ring(0.0, 10.0), ring(40.0, 20.0)] }],
            version: 1,
            local_origin: Default::default(),
            selection_sets: Default::default(),
        };
        let mesh = evaluate(&lofted).expect("lofted frustum");
        assert_eq!(mesh.faces().count(), 6);
        let expected = 40.0 / 3.0 * (20.0 * 20.0 + 40.0 * 40.0 + 20.0 * 40.0);
        assert!((mesh.signed_volume() - expected).abs() < 5.0, "loft volume {} expected {expected}", mesh.signed_volume());
        let bounds = mesh_bounds(&mesh);
        assert!((bounds.0[0] + 20.0).abs() < 1e-3 && (bounds.1[0] - 20.0).abs() < 1e-3, "loft x bounds {bounds:?}");

        let mut shifted = swept.clone();
        shifted.local_origin = [Expr::constant(100.0), Expr::constant(0.0), Expr::constant(0.0)];
        let bounds = mesh_bounds(&evaluate(&shifted).expect("shifted sweep"));
        assert!((bounds.0[0] - 90.0).abs() < 1e-3 && (bounds.1[0] - 110.0).abs() < 1e-3, "shifted sweep bounds {bounds:?}");
    }

    #[test]
    fn intersect_box_trims_boxes_cylinders_and_chains_successive_trims() {
        let axis_size = |x: f32, y: f32, z: f32| [Expr::constant(x), Expr::constant(y), Expr::constant(z)];
        let record = |operations| ConstructionDefinition {
            name: "trimmed".to_owned(),
            parameters: vec![],
            operations,
            version: 1,
            local_origin: Default::default(),
            selection_sets: Default::default(),
        };
        let trimmed = record(vec![
            ConstructionOperation::Box {
                size: axis_size(100.0, 80.0, 2.0),
                center: axis_size(0.0, 0.0, 0.0),
            },
            ConstructionOperation::IntersectBox {
                size: axis_size(60.0, 40.0, 100.0),
                center: axis_size(0.0, 0.0, 0.0),
            },
            ConstructionOperation::IntersectBox {
                size: axis_size(20.0, 100.0, 100.0),
                center: axis_size(5.0, 0.0, 0.0),
            },
        ]);
        let mesh = evaluate(&trimmed).expect("chained box intersection");
        assert!((mesh.signed_volume() - 1600.0).abs() < 0.5, "trimmed volume {}", mesh.signed_volume());
        let bounds = mesh_bounds(&mesh);
        assert!((bounds.0[0] + 5.0).abs() < 1e-3 && (bounds.1[0] - 15.0).abs() < 1e-3, "trimmed x bounds {bounds:?}");
        assert!((bounds.0[1] + 20.0).abs() < 1e-3 && (bounds.1[1] - 20.0).abs() < 1e-3, "trimmed y bounds {bounds:?}");

        let cylinder = record(vec![
            ConstructionOperation::Cylinder {
                radius: Expr::constant(30.0),
                inner_radius: None,
                height: Expr::constant(100.0),
                center: axis_size(0.0, 0.0, 0.0),
                axis: "z".to_owned(),
                segments: 64,
            },
            ConstructionOperation::IntersectBox {
                size: axis_size(30.0, 60.0, 100.0),
                center: axis_size(-15.0, 0.0, 0.0),
            },
        ]);
        let half = evaluate(&cylinder).expect("half cylinder");
        let full = cylinder_mesh("full", 30.0, None, 100.0, [0.0, 0.0, 0.0], "z", 64, [0.0; 3]).expect("full cylinder");
        let expected = full.signed_volume() * 0.5;
        assert!((half.signed_volume() - expected).abs() < expected * 0.02, "half volume {} expected {expected}", half.signed_volume());
        let bounds = mesh_bounds(&half);
        assert!((bounds.0[0] + 30.0).abs() < 0.05 && bounds.1[0].abs() < 0.05, "half bounds {bounds:?}");

        let missing = evaluate(&record(vec![ConstructionOperation::IntersectBox {
            size: axis_size(10.0, 10.0, 10.0),
            center: axis_size(0.0, 0.0, 0.0),
        }]));
        assert!(missing.expect_err("no body").message.contains("must follow an additive body"));
        let zero = evaluate(&record(vec![
            ConstructionOperation::Box { size: axis_size(10.0, 10.0, 10.0), center: axis_size(0.0, 0.0, 0.0) },
            ConstructionOperation::IntersectBox { size: axis_size(0.0, 10.0, 10.0), center: axis_size(0.0, 0.0, 0.0) },
        ]));
        assert!(zero.expect_err("zero size").message.contains("must be positive"));
    }

    #[test]
    fn general_boolean_combines_arbitrary_nested_construction_bodies() {
        let box_op = |x: f32, y: f32, z: f32, cx: f32, cy: f32, cz: f32| ConstructionOperation::Box {
            size: [Expr::constant(x), Expr::constant(y), Expr::constant(z)],
            center: [Expr::constant(cx), Expr::constant(cy), Expr::constant(cz)],
        };
        let boolean = |operation: &str, operations: Vec<ConstructionOperation>| ConstructionOperation::Boolean {
            operation: operation.to_owned(),
            operations,
        };
        let evaluate_with = |tail: Vec<ConstructionOperation>| {
            let mut operations = vec![box_op(100.0, 80.0, 10.0, 0.0, 0.0, 0.0)];
            operations.extend(tail);
            evaluate(&ConstructionDefinition {
                name: "general-boolean".to_owned(),
                parameters: vec![],
                operations,
                version: 1,
                local_origin: Default::default(),
                selection_sets: Default::default(),
            })
        };

        let cut = evaluate_with(vec![boolean("subtract", vec![box_op(20.0, 20.0, 20.0, 0.0, 0.0, 0.0)])]).expect("nested subtract");
        assert!((cut.signed_volume() - 76_000.0).abs() < 1.0, "volume {}", cut.signed_volume());
        let trimmed = evaluate_with(vec![boolean("intersect", vec![box_op(40.0, 40.0, 100.0, 0.0, 0.0, 0.0)])]).expect("nested intersect");
        assert!((trimmed.signed_volume() - 16_000.0).abs() < 1.0, "volume {}", trimmed.signed_volume());
        let joined = evaluate_with(vec![boolean("union", vec![box_op(40.0, 40.0, 10.0, 40.0, 0.0, 0.0)])]).expect("nested union");
        assert!((joined.signed_volume() - 84_000.0).abs() < 1.0, "volume {}", joined.signed_volume());

        let drilled = evaluate_with(vec![boolean(
            "subtract",
            vec![ConstructionOperation::Cylinder {
                radius: Expr::constant(10.0),
                inner_radius: None,
                height: Expr::constant(100.0),
                center: [Expr::constant(0.0), Expr::constant(0.0), Expr::constant(0.0)],
                axis: "z".to_owned(),
                segments: 64,
            }],
        )])
        .expect("nested cylinder subtract");
        assert!(drilled.signed_volume() > 76_000.0 && drilled.signed_volume() < 77_000.0, "volume {}", drilled.signed_volume());

        let bad = evaluate_with(vec![boolean("xor", vec![box_op(10.0, 10.0, 10.0, 0.0, 0.0, 0.0)])]).expect_err("unknown boolean");
        assert!(bad.message.contains("must be union, subtract or intersect"), "{}", bad.message);
        let empty = evaluate_with(vec![boolean("union", vec![])]).expect_err("empty operand");
        assert!(empty.message.contains("no additive body"), "{}", empty.message);

        let chamfered = evaluate_with(vec![
            boolean("subtract", vec![box_op(20.0, 20.0, 20.0, 0.0, 0.0, 0.0)]),
            ConstructionOperation::Chamfer { width: Expr::constant(0.2), segments: 1, edges: None },
        ]);
        let message = chamfered.expect_err("chamfer after boolean is refused explicitly").message;
        assert!(message.contains("chamfer on a boolean-modified body is not evaluated yet"), "{message}");
    }
}