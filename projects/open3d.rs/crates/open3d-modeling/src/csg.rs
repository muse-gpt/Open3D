//! Binary-space-partition solid booleans for closed polygon meshes.
//!
//! The implementation follows the classic CSG tree construction: polygons are
//! split against node planes, each operand is clipped against the other tree,
//! and the surviving boundary polygons become the result mesh.

use geometry::Vec3;
use media_mesh::Mesh;
use media_types::Error;

const EPSILON: f32 = 1e-4;
const COPLANAR: u8 = 0;
const FRONT: u8 = 1;
const BACK: u8 = 2;

#[derive(Clone, Copy)]
struct Plane {
    normal: Vec3,
    w: f32,
}

#[derive(Clone)]
struct Polygon {
    vertices: Vec<Vec3>,
    plane: Plane,
}

#[derive(Clone)]
struct Node {
    plane: Option<Plane>,
    front: Option<Box<Node>>,
    back: Option<Box<Node>>,
    polygons: Vec<Polygon>,
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: Vec3, b: Vec3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn lerp(a: Vec3, b: Vec3, t: f32) -> Vec3 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn plane_of(vertices: &[Vec3]) -> Option<Plane> {
    // Newell's method tolerates polygons whose first three corners are
    // collinear after a split.
    let mut normal = [0.0f32; 3];
    for (index, a) in vertices.iter().enumerate() {
        let b = vertices[(index + 1) % vertices.len()];
        normal[0] += (a[1] - b[1]) * (a[2] + b[2]);
        normal[1] += (a[2] - b[2]) * (a[0] + b[0]);
        normal[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    let length = dot(normal, normal).sqrt();
    if !length.is_finite() || length < 1e-8 {
        return None;
    }
    normal = [normal[0] / length, normal[1] / length, normal[2] / length];
    Some(Plane { normal, w: dot(normal, vertices[0]) })
}

fn make_polygon(mut vertices: Vec<Vec3>) -> Option<Polygon> {
    let mut cleaned: Vec<Vec3> = Vec::with_capacity(vertices.len());
    for vertex in vertices.drain(..) {
        if cleaned.last().is_none_or(|last| dot(sub(*last, vertex), sub(*last, vertex)) > EPSILON * EPSILON) {
            cleaned.push(vertex);
        }
    }
    while cleaned.len() > 1 && dot(sub(cleaned[0], *cleaned.last().expect("nonempty")), sub(cleaned[0], *cleaned.last().expect("nonempty"))) <= EPSILON * EPSILON {
        cleaned.pop();
    }
    if cleaned.len() < 3 {
        return None;
    }
    let plane = plane_of(&cleaned)?;
    Some(Polygon { vertices: cleaned, plane })
}

fn flip(polygon: &mut Polygon) {
    polygon.vertices.reverse();
    polygon.plane.normal = [-polygon.plane.normal[0], -polygon.plane.normal[1], -polygon.plane.normal[2]];
    polygon.plane.w = -polygon.plane.w;
}

fn classify(plane: Plane, point: Vec3) -> u8 {
    let distance = dot(plane.normal, point) - plane.w;
    if distance < -EPSILON {
        BACK
    }
    else if distance > EPSILON {
        FRONT
    }
    else {
        COPLANAR
    }
}

#[derive(Default)]
struct Buckets {
    coplanar_front: Vec<Polygon>,
    coplanar_back: Vec<Polygon>,
    front: Vec<Polygon>,
    back: Vec<Polygon>,
}

fn split_polygon(plane: Plane, polygon: &Polygon, buckets: &mut Buckets) {
    let mut polygon_type = COPLANAR;
    let types: Vec<u8> = polygon.vertices.iter().map(|point| {
        let kind = classify(plane, *point);
        polygon_type |= kind;
        kind
    }).collect();
    match polygon_type {
        COPLANAR => {
            if dot(plane.normal, polygon.plane.normal) > 0.0 {
                buckets.coplanar_front.push(polygon.clone());
            }
            else {
                buckets.coplanar_back.push(polygon.clone());
            }
        }
        FRONT => buckets.front.push(polygon.clone()),
        BACK => buckets.back.push(polygon.clone()),
        _ => {
            let mut front_vertices = Vec::new();
            let mut back_vertices = Vec::new();
            let count = polygon.vertices.len();
            for index in 0..count {
                let next = (index + 1) % count;
                let current_type = types[index];
                let next_type = types[next];
                let current = polygon.vertices[index];
                let next_vertex = polygon.vertices[next];
                if current_type != BACK {
                    front_vertices.push(current);
                }
                if current_type != FRONT {
                    back_vertices.push(current);
                }
                if (current_type | next_type) == (FRONT | BACK) {
                    let denominator = dot(plane.normal, sub(next_vertex, current));
                    if denominator.abs() > f32::EPSILON {
                        let t = (plane.w - dot(plane.normal, current)) / denominator;
                        let crossing = lerp(current, next_vertex, t.clamp(0.0, 1.0));
                        front_vertices.push(crossing);
                        back_vertices.push(crossing);
                    }
                }
            }
            if let Some(fragment) = make_polygon(front_vertices) {
                buckets.front.push(fragment);
            }
            if let Some(fragment) = make_polygon(back_vertices) {
                buckets.back.push(fragment);
            }
        }
    }
}

impl Node {
    fn new() -> Self {
        Self { plane: None, front: None, back: None, polygons: Vec::new() }
    }

    fn build(&mut self, polygons: Vec<Polygon>) {
        if polygons.is_empty() {
            return;
        }
        if self.plane.is_none() {
            self.plane = Some(polygons[0].plane);
        }
        let plane = self.plane.expect("plane assigned");
        let mut buckets = Buckets::default();
        for polygon in &polygons {
            split_polygon(plane, polygon, &mut buckets);
        }
        self.polygons.append(&mut buckets.coplanar_front);
        self.polygons.append(&mut buckets.coplanar_back);
        if !buckets.front.is_empty() {
            self.front.get_or_insert_with(|| Box::new(Self::new())).build(buckets.front);
        }
        if !buckets.back.is_empty() {
            self.back.get_or_insert_with(|| Box::new(Self::new())).build(buckets.back);
        }
    }

    fn invert(&mut self) {
        for polygon in &mut self.polygons {
            flip(polygon);
        }
        if let Some(plane) = &mut self.plane {
            plane.normal = [-plane.normal[0], -plane.normal[1], -plane.normal[2]];
            plane.w = -plane.w;
        }
        std::mem::swap(&mut self.front, &mut self.back);
        if let Some(front) = &mut self.front {
            front.invert();
        }
        if let Some(back) = &mut self.back {
            back.invert();
        }
    }

    fn clip_polygons(&self, polygons: Vec<Polygon>) -> Vec<Polygon> {
        let Some(plane) = self.plane else {
            return polygons;
        };
        let mut buckets = Buckets::default();
        for polygon in &polygons {
            split_polygon(plane, polygon, &mut buckets);
        }
        let mut front = buckets.coplanar_front;
        front.extend(buckets.front);
        let mut back = buckets.coplanar_back;
        back.extend(buckets.back);
        let mut result = match &self.front {
            Some(node) => node.clip_polygons(front),
            None => front,
        };
        let mut kept_back = match &self.back {
            Some(node) => node.clip_polygons(back),
            None => Vec::new(),
        };
        result.append(&mut kept_back);
        result
    }

    fn clip_to(&mut self, other: &Node) {
        self.polygons = other.clip_polygons(std::mem::take(&mut self.polygons));
        if let Some(front) = &mut self.front {
            front.clip_to(other);
        }
        if let Some(back) = &mut self.back {
            back.clip_to(other);
        }
    }

    fn all_polygons(&self) -> Vec<Polygon> {
        let mut result = self.polygons.clone();
        if let Some(front) = &self.front {
            result.extend(front.all_polygons());
        }
        if let Some(back) = &self.back {
            result.extend(back.all_polygons());
        }
        result
    }
}

fn polygons_of(mesh: &Mesh, label: &str) -> Result<Vec<Polygon>, Error> {
    let mut polygons = Vec::with_capacity(mesh.faces().count());
    for face in mesh.faces() {
        let mut vertices = Vec::with_capacity(face.vertices.len());
        for vertex in &face.vertices {
            vertices.push(mesh.position(*vertex).ok_or_else(|| Error::invalid_input(format!("{label}: boolean mesh has a missing vertex")))?);
        }
        if let Some(polygon) = make_polygon(vertices) {
            polygons.push(polygon);
        }
    }
    if polygons.is_empty() {
        return Err(Error::invalid_input(format!("{label}: boolean operand has no polygons")));
    }
    Ok(polygons)
}

fn mesh_of(polygons: &[Polygon], label: &str) -> Result<Mesh, Error> {
    let mut positions = Vec::new();
    let mut faces = Vec::new();
    for polygon in polygons {
        let base = u32::try_from(positions.len()).map_err(|_| Error::invalid_input(format!("{label}: boolean result is too large")))?;
        for vertex in &polygon.vertices {
            positions.push(*vertex);
        }
        faces.push((0..polygon.vertices.len() as u32).map(|offset| base + offset).collect::<Vec<u32>>());
    }
    if faces.is_empty() {
        return Err(Error::invalid_input(format!("{label}: boolean left an empty solid")));
    }
    Mesh::from_indexed(&positions, &faces).map_err(|error| Error::invalid_input(format!("{label}: {}", error.message)))
}

fn operate(label: &str, a: &Mesh, b: &Mesh, operation: u8) -> Result<Mesh, Error> {
    let mut left = Node::new();
    left.build(polygons_of(a, label)?);
    let mut right = Node::new();
    right.build(polygons_of(b, label)?);
    match operation {
        // Union
        0 => {
            left.clip_to(&right);
            right.clip_to(&left);
            right.invert();
            right.clip_to(&left);
            right.invert();
            left.build(right.all_polygons());
        }
        // Intersection
        1 => {
            left.invert();
            right.clip_to(&left);
            right.invert();
            left.clip_to(&right);
            right.clip_to(&left);
            left.build(right.all_polygons());
            left.invert();
        }
        // Difference
        _ => {
            left.invert();
            left.clip_to(&right);
            right.clip_to(&left);
            right.invert();
            right.clip_to(&left);
            right.invert();
            left.build(right.all_polygons());
            left.invert();
        }
    }
    mesh_of(&left.all_polygons(), label)
}

/// Returns the boolean union of two closed solid meshes.
pub(crate) fn union(label: &str, a: &Mesh, b: &Mesh) -> Result<Mesh, Error> {
    operate(label, a, b, 0)
}

/// Returns the boolean intersection of two closed solid meshes.
pub(crate) fn intersect(label: &str, a: &Mesh, b: &Mesh) -> Result<Mesh, Error> {
    operate(label, a, b, 1)
}

/// Returns the boolean difference `a - b` of two closed solid meshes.
pub(crate) fn subtract(label: &str, a: &Mesh, b: &Mesh) -> Result<Mesh, Error> {
    operate(label, a, b, 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(min: [f32; 3], max: [f32; 3]) -> Mesh {
        let [x0, y0, z0] = min;
        let [x1, y1, z1] = max;
        let positions = vec![
            [x0, y0, z0], [x1, y0, z0], [x1, y1, z0], [x0, y1, z0],
            [x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1],
        ];
        let faces = vec![
            vec![0, 3, 2, 1], vec![4, 5, 6, 7],
            vec![0, 1, 5, 4], vec![2, 3, 7, 6],
            vec![1, 2, 6, 5], vec![0, 4, 7, 3],
        ];
        Mesh::from_indexed(&positions, &faces).expect("cube")
    }

    #[test]
    fn overlapping_cubes_union_and_subtract_by_exact_volume() {
        let a = cube([0.0, 0.0, 0.0], [2.0, 2.0, 2.0]);
        let b = cube([1.0, 1.0, 1.0], [3.0, 3.0, 3.0]);
        let combined = union("test", &a, &b).expect("cube union");
        assert!((combined.signed_volume() - 15.0).abs() < 0.1, "union volume {}", combined.signed_volume());
        let cut = subtract("test", &a, &b).expect("cube subtract");
        assert!((cut.signed_volume() - 7.0).abs() < 0.1, "subtract volume {}", cut.signed_volume());
        let overlap = intersect("test", &a, &b).expect("cube intersection");
        assert!((overlap.signed_volume() - 1.0).abs() < 0.1, "intersection volume {}", overlap.signed_volume());
    }
}