//! 服装与身体、服装层之间的真实三角面相交检测。
//!
//! 顶点内外判定抓不到“两个表面互穿但双方顶点都在外面”的情况；本模块
//! 直接求两三角面的交线：非共面时求各自与对方平面的截段并在交线上求交，
//! 共面时用投影分离轴判定重叠。

use media_types::Error;

/// 用于表面相交检测的三角网格。
#[derive(Debug, Clone, PartialEq)]
pub struct GarmentSurfaceMesh {
    /// World-space vertices in millimetres.
    pub positions: Vec<[f32; 3]>,
    /// Triangle vertex indices.
    pub triangles: Vec<[u32; 3]>,
}

/// One intersecting triangle pair between two surface meshes.
#[derive(Debug, Clone, PartialEq)]
pub struct GarmentTriangleIntersection {
    /// Triangle index in the first mesh.
    pub a_triangle: u32,
    /// Triangle index in the second mesh.
    pub b_triangle: u32,
    /// Actual intersection line segment for non-coplanar pairs; absent for coplanar overlap.
    pub segment: Option<[[f32; 3]; 2]>,
}

/// Combined penetration result for a garment over a body.
#[derive(Debug, Clone, PartialEq)]
pub struct GarmentPenetrationReport {
    /// Garment vertex indices trapped inside the closed body mesh.
    pub body_vertices_inside: Vec<u32>,
    /// Real surface intersections between body and garment triangles.
    pub surface_intersections: Vec<GarmentTriangleIntersection>,
}

/// Whether any vertex is inside or any surface pair crosses.
impl GarmentPenetrationReport {
    /// True when either vertex containment or real surface intersection found penetration.
    #[must_use]
    pub fn penetrated(&self) -> bool {
        !self.body_vertices_inside.is_empty() || !self.surface_intersections.is_empty()
    }
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn length(a: [f32; 3]) -> f32 {
    dot(a, a).sqrt()
}

fn validate_mesh(mesh: &GarmentSurfaceMesh, label: &str) -> Result<(), Error> {
    for (index, point) in mesh.positions.iter().enumerate() {
        if point.iter().any(|value| !value.is_finite()) {
            return Err(Error::invalid_input(format!(
                "garment collision: {label} vertex {index} is not finite"
            )));
        }
    }
    for (index, triangle) in mesh.triangles.iter().enumerate() {
        if triangle.iter().any(|corner| *corner as usize >= mesh.positions.len()) {
            return Err(Error::invalid_input(format!(
                "garment collision: {label} triangle {index} references a missing vertex"
            )));
        }
    }
    Ok(())
}

fn triangle_points(mesh: &GarmentSurfaceMesh, triangle: [u32; 3]) -> [[f32; 3]; 3] {
    [
        mesh.positions[triangle[0] as usize],
        mesh.positions[triangle[1] as usize],
        mesh.positions[triangle[2] as usize],
    ]
}

fn normal(points: [[f32; 3]; 3]) -> Option<[f32; 3]> {
    let raw = cross(sub(points[1], points[0]), sub(points[2], points[0]));
    let len = length(raw);
    if len <= 1e-10 {
        None
    } else {
        Some(scale(raw, 1.0 / len))
    }
}

fn signed_distance(point: [f32; 3], plane_origin: [f32; 3], plane_normal: [f32; 3]) -> f32 {
    dot(sub(point, plane_origin), plane_normal)
}

/// Intersection interval of a triangle with a cutting plane, expressed as
/// coordinates along the intersection line through `line_origin`.
fn plane_interval(
    points: [[f32; 3]; 3],
    distances: [f32; 3],
    line_origin: [f32; 3],
    line_direction: [f32; 3],
) -> Option<(f32, f32)> {
    let eps = 1e-5;
    let mut hits = Vec::new();
    for index in 0..3 {
        if distances[index].abs() <= eps {
            hits.push(dot(sub(points[index], line_origin), line_direction));
        }
        let next = (index + 1) % 3;
        let a = distances[index];
        let b = distances[next];
        if (a > eps && b < -eps) || (a < -eps && b > eps) {
            let fraction = a / (a - b);
            let point = add(points[index], scale(sub(points[next], points[index]), fraction));
            hits.push(dot(sub(point, line_origin), line_direction));
        }
    }
    if hits.len() < 2 {
        return None;
    }
    let mut low = f32::INFINITY;
    let mut high = f32::NEG_INFINITY;
    for hit in hits {
        low = low.min(hit);
        high = high.max(hit);
    }
    Some((low, high))
}

fn projected_axis_overlap(
    a: [[f32; 3]; 3],
    b: [[f32; 3]; 3],
    drop_axis: usize,
) -> bool {
    let eps = 1e-5;
    let project = |point: [f32; 3]| -> [f32; 2] {
        match drop_axis {
            0 => [point[1], point[2]],
            1 => [point[0], point[2]],
            _ => [point[0], point[1]],
        }
    };
    let pa = a.map(project);
    let pb = b.map(project);
    for triangle in [pa, pb] {
        for edge in 0..3 {
            let first = triangle[edge];
            let second = triangle[(edge + 1) % 3];
            let axis = [-(second[1] - first[1]), second[0] - first[0]];
            let length = (axis[0] * axis[0] + axis[1] * axis[1]).sqrt();
            if length <= 1e-10 {
                continue;
            }
            let axis = [axis[0] / length, axis[1] / length];
            let project_interval = |points: [[f32; 2]; 3]| {
                let values = points.map(|point| point[0] * axis[0] + point[1] * axis[1]);
                (
                    values[0].min(values[1]).min(values[2]),
                    values[0].max(values[1]).max(values[2]),
                )
            };
            let (a_min, a_max) = project_interval(pa);
            let (b_min, b_max) = project_interval(pb);
            if a_max < b_min - eps || b_max < a_min - eps {
                return false;
            }
        }
    }
    true
}

fn triangle_pair_intersection(
    a: [[f32; 3]; 3],
    b: [[f32; 3]; 3],
) -> Result<Option<Option<[[f32; 3]; 2]>>, Error> {
    let Some(normal_a) = normal(a) else { return Ok(None) };
    let Some(normal_b) = normal(b) else { return Ok(None) };
    let eps = 1e-5;
    let distances_b = b.map(|point| signed_distance(point, a[0], normal_a));
    if distances_b.iter().all(|value| *value > eps) || distances_b.iter().all(|value| *value < -eps) {
        return Ok(None);
    }
    let distances_a = a.map(|point| signed_distance(point, b[0], normal_b));
    if distances_a.iter().all(|value| *value > eps) || distances_a.iter().all(|value| *value < -eps) {
        return Ok(None);
    }
    let raw_direction = cross(normal_a, normal_b);
    let length_squared = dot(raw_direction, raw_direction);
    if length_squared <= 1e-12 {
        // Parallel planes: only a coplanar overlap counts.
        if distances_b.iter().all(|value| value.abs() <= eps) {
            let drop_axis = (0..3)
                .max_by(|left, right| normal_a[*left].abs().total_cmp(&normal_a[*right].abs()))
                .unwrap_or(0);
            if projected_axis_overlap(a, b, drop_axis) {
                return Ok(Some(None));
            }
        }
        return Ok(None);
    }
    let line_direction = scale(raw_direction, 1.0 / length_squared.sqrt());
    let d_a = dot(normal_a, a[0]);
    let d_b = dot(normal_b, b[0]);
    let line_origin = scale(
        add(
            scale(cross(normal_b, raw_direction), d_a),
            scale(cross(raw_direction, normal_a), d_b),
        ),
        1.0 / length_squared,
    );
    let Some((a_min, a_max)) = plane_interval(a, distances_a, line_origin, line_direction) else {
        return Ok(None);
    };
    let Some((b_min, b_max)) = plane_interval(b, distances_b, line_origin, line_direction) else {
        return Ok(None);
    };
    let low = a_min.max(b_min);
    let high = a_max.min(b_max);
    if low > high + 1e-4 {
        return Ok(None);
    }
    let low = low.min(high);
    let first = add(line_origin, scale(line_direction, low));
    let second = add(line_origin, scale(line_direction, high));
    Ok(Some(Some([first, second])))
}

/// Finds every triangle pair whose surfaces actually intersect or overlap.
///
/// Both inputs are validated; missing indices or non-finite vertices are refused.
/// Degenerate zero-area triangles contribute no intersections.
///
/// # Errors
/// Returns `invalid_input` for malformed meshes.
pub fn intersect_garment_surfaces(
    first: &GarmentSurfaceMesh,
    second: &GarmentSurfaceMesh,
) -> Result<Vec<GarmentTriangleIntersection>, Error> {
    validate_mesh(first, "first mesh")?;
    validate_mesh(second, "second mesh")?;
    let mut intersections = Vec::new();
    for (a_index, a_triangle) in first.triangles.iter().enumerate() {
        let a = triangle_points(first, *a_triangle);
        let a_min = [a[0][0].min(a[1][0]).min(a[2][0]), a[0][1].min(a[1][1]).min(a[2][1]), a[0][2].min(a[1][2]).min(a[2][2])];
        let a_max = [a[0][0].max(a[1][0]).max(a[2][0]), a[0][1].max(a[1][1]).max(a[2][1]), a[0][2].max(a[1][2]).max(a[2][2])];
        for (b_index, b_triangle) in second.triangles.iter().enumerate() {
            let b = triangle_points(second, *b_triangle);
            let b_min = [b[0][0].min(b[1][0]).min(b[2][0]), b[0][1].min(b[1][1]).min(b[2][1]), b[0][2].min(b[1][2]).min(b[2][2])];
            let b_max = [b[0][0].max(b[1][0]).max(b[2][0]), b[0][1].max(b[1][1]).max(b[2][1]), b[0][2].max(b[1][2]).max(b[2][2])];
            if (0..3).any(|axis| a_max[axis] < b_min[axis] - 1e-5 || b_max[axis] < a_min[axis] - 1e-5) {
                continue;
            }
            if let Some(segment) = triangle_pair_intersection(a, b)? {
                intersections.push(GarmentTriangleIntersection {
                    a_triangle: a_index as u32,
                    b_triangle: b_index as u32,
                    segment,
                });
            }
        }
    }
    Ok(intersections)
}

/// Checks both garment vertex containment and real triangle-surface crossing.
///
/// # Errors
/// Refuses malformed body or garment meshes.
pub fn detect_garment_penetration(
    body: &GarmentSurfaceMesh,
    garment: &GarmentSurfaceMesh,
) -> Result<GarmentPenetrationReport, Error> {
    validate_mesh(body, "body mesh")?;
    validate_mesh(garment, "garment mesh")?;
    let inside = crate::garment_rules::garment_vertices_inside_body(
        &crate::garment_rules::GarmentBodyMesh {
            positions: body.positions.clone(),
            triangles: body.triangles.clone(),
        },
        &garment.positions,
    )?;
    let surface_intersections = intersect_garment_surfaces(body, garment)?;
    Ok(GarmentPenetrationReport {
        body_vertices_inside: inside,
        surface_intersections,
    })
}

#[cfg(test)]
mod collision_tests {
    use super::*;

    fn mesh(positions: Vec<[f32; 3]>, triangles: Vec<[u32; 3]>) -> GarmentSurfaceMesh {
        GarmentSurfaceMesh { positions, triangles }
    }

    #[test]
    fn perpendicular_triangles_report_the_real_intersection_segment() {
        let horizontal = mesh(
            vec![[-2.0, 0.0, 0.0], [2.0, 2.0, 0.0], [-2.0, 4.0, 0.0]],
            vec![[0, 1, 2]],
        );
        let vertical = mesh(
            vec![[0.0, -1.0, -2.0], [0.0, 5.0, -2.0], [0.0, 2.0, 2.0]],
            vec![[0, 1, 2]],
        );
        let hits = intersect_garment_surfaces(&horizontal, &vertical).expect("valid triangles");
        assert_eq!(hits.len(), 1);
        let segment = hits[0].segment.expect("non-coplanar segment");
        for point in segment {
            assert!(point[0].abs() < 1e-4, "intersection stays on x=0: {point:?}");
            assert!(point[2].abs() < 1e-4, "intersection stays on z=0: {point:?}");
            assert!(point[1] >= 0.0 && point[1] <= 4.0, "segment lies inside both triangles: {point:?}");
        }
    }

    #[test]
    fn separated_and_coplanar_triangles_are_classified() {
        let base = mesh(vec![[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [0.0, 4.0, 0.0]], vec![[0, 1, 2]]);
        let above = mesh(vec![[0.0, 0.0, 1.0], [4.0, 0.0, 1.0], [0.0, 4.0, 1.0]], vec![[0, 1, 2]]);
        assert!(intersect_garment_surfaces(&base, &above).expect("separated").is_empty());
        let coplanar = mesh(vec![[1.0, 1.0, 0.0], [5.0, 1.0, 0.0], [1.0, 5.0, 0.0]], vec![[0, 1, 2]]);
        let hits = intersect_garment_surfaces(&base, &coplanar).expect("coplanar");
        assert_eq!(hits.len(), 1);
        assert!(hits[0].segment.is_none(), "coplanar overlap has no unique line segment");
        let away = mesh(vec![[10.0, 10.0, 0.0], [14.0, 10.0, 0.0], [10.0, 14.0, 0.0]], vec![[0, 1, 2]]);
        assert!(intersect_garment_surfaces(&base, &away).expect("coplanar separated").is_empty());
    }

    #[test]
    fn surface_crossing_is_found_when_every_garment_vertex_is_outside() {
        let cube = mesh(
            vec![
                [0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [2.0, 2.0, 0.0], [0.0, 2.0, 0.0],
                [0.0, 0.0, 2.0], [2.0, 0.0, 2.0], [2.0, 2.0, 2.0], [0.0, 2.0, 2.0],
            ],
            vec![[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7], [0, 1, 5], [0, 5, 4], [2, 3, 7], [2, 7, 6], [0, 4, 7], [0, 7, 3], [1, 2, 6], [1, 6, 5]],
        );
        let garment = mesh(vec![[-2.0, 0.5, 1.0], [6.0, 0.5, 1.0], [0.5, 6.0, 1.0]], vec![[0, 1, 2]]);
        let inside = crate::garment_rules::garment_vertices_inside_body(
            &crate::garment_rules::GarmentBodyMesh { positions: cube.positions.clone(), triangles: cube.triangles.clone() },
            &garment.positions,
        ).expect("parity");
        assert!(inside.is_empty(), "all vertices stay outside the cube");
        let report = detect_garment_penetration(&cube, &garment).expect("report");
        assert!(report.penetrated());
        assert!(report.body_vertices_inside.is_empty());
        assert!(!report.surface_intersections.is_empty(), "crossing surface pair must be reported");
    }
}