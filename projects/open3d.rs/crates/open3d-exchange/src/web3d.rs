//! Native X3D XML and VRML97 text scene readers.
//!
//! Both formats share the same conceptual scene graph: transform/group nodes,
//! shapes with appearance (Material, ImageTexture, TextureTransform) and a
//! geometry node. This module flattens the graph into world-transformed static
//! meshes. X3D/VRML coordinates are in metres and are scaled to document
//! millimetres. IndexedFaceSet/IndexedTriangleSet polygons, common primitives,
//! DEF/USE instances, texture coordinates and per-corner normals are mapped;
//! unsupported nodes are reported instead of being silently dropped.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use data_text_xml::XmlValue;
use data_text_xml::ast::XmlElement;
use geometry::Affine3;
use media_mesh::{CornerNormal, CornerUv, ImportReport, Mesh, MeshDocument, VertexId};
use media_types::Error;

use crate::static_util::{StaticMaterialSpec, add_static_material, dedupe_name, find_resource, resource_map};

const WEB_UNIT_SCALE: f32 = 1000.0;
type Transform = [f32; 12];

#[derive(Clone, Debug)]
struct WebMaterial {
    name: String,
    diffuse: [f32; 3],
    transparency: f32,
    shininess: f32,
    double_sided: bool,
    texture_urls: Vec<String>,
}

impl Default for WebMaterial {
    fn default() -> Self {
        Self {
            name: String::new(),
            diffuse: [0.8, 0.8, 0.8],
            transparency: 0.0,
            shininess: 0.0,
            double_sided: true,
            texture_urls: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default)]
struct WebMesh {
    vertices: Vec<[f32; 3]>,
    polygons: Vec<WebPolygon>,
}

#[derive(Clone, Debug)]
struct WebPolygon {
    indices: Vec<usize>,
    uvs: Vec<Option<[f32; 2]>>,
    normals: Vec<Option<[f32; 3]>>,
}

impl WebPolygon {
    fn new(indices: Vec<usize>) -> Self {
        let count = indices.len();
        Self { indices, uvs: vec![None; count], normals: vec![None; count] }
    }
}

#[derive(Clone, Debug)]
struct WebShape {
    name: String,
    transform: Transform,
    material: WebMaterial,
    mesh: WebMesh,
    uv_transform: Option<[f32; 6]>,
}

struct WebScene {
    tag: &'static str,
    shapes: Vec<WebShape>,
    warnings: Vec<String>,
}

/// Imports one X3D XML scene into an editable document.
pub(crate) fn import_x3d_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let text = std::str::from_utf8(bytes).map_err(|error| Error::invalid_input(format!("x3d: file is not UTF-8: {error}")))?;
    let scene = parse_x3d_scene(text, strict)?;
    let map = resource_map(root, resources);
    build_web_document(scene, &map, strict)
}

/// Imports one VRML97 text scene into an editable document.
pub(crate) fn import_vrml_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let text = std::str::from_utf8(bytes).map_err(|error| Error::invalid_input(format!("vrml: file is not UTF-8: {error}")))?;
    let scene = parse_vrml_scene(text, strict)?;
    let map = resource_map(root, resources);
    build_web_document(scene, &map, strict)
}

// ---------------------------------------------------------------------------
// Shared transform, geometry and document helpers
// ---------------------------------------------------------------------------

fn identity_transform() -> Transform {
    [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]
}

fn translation_transform(translation: [f32; 3]) -> Transform {
    [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, translation[0], translation[1], translation[2]]
}

fn scale_transform(scale: [f32; 3]) -> Transform {
    [scale[0], 0.0, 0.0, 0.0, scale[1], 0.0, 0.0, 0.0, scale[2], 0.0, 0.0, 0.0]
}

fn rotation_transform(axis: [f32; 3], angle: f32, context: &str) -> Result<Transform, Error> {
    if !axis.iter().all(|value| value.is_finite()) || !angle.is_finite() {
        return Err(Error::invalid_input(format!("{context}: rotation has a non-finite component")));
    }
    let length = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
    if length <= 1.0e-8 {
        if angle.abs() <= 1.0e-8 {
            return Ok(identity_transform());
        }
        return Err(Error::invalid_input(format!("{context}: rotation has a zero-length axis")));
    }
    let ax = axis[0] / length;
    let ay = axis[1] / length;
    let az = axis[2] / length;
    let (sin, cos) = angle.sin_cos();
    let one_minus = 1.0 - cos;
    let r00 = cos + ax * ax * one_minus;
    let r01 = ax * ay * one_minus - az * sin;
    let r02 = ax * az * one_minus + ay * sin;
    let r10 = ay * ax * one_minus + az * sin;
    let r11 = cos + ay * ay * one_minus;
    let r12 = ay * az * one_minus - ax * sin;
    let r20 = az * ax * one_minus - ay * sin;
    let r21 = az * ay * one_minus + ax * sin;
    let r22 = cos + az * az * one_minus;
    Ok([
        r00, r10, r20,
        r01, r11, r21,
        r02, r12, r22,
        0.0, 0.0, 0.0,
    ])
}

/// Returns `after(before(p))` for two affine transforms in row-vector layout.
fn compose_transform(after: &Transform, before: &Transform) -> Transform {
    let mut result = [0.0f32; 12];
    for output_axis in 0..3 {
        for input_axis in 0..3 {
            let mut coefficient = 0.0f32;
            for middle_axis in 0..3 {
                coefficient += after[middle_axis * 3 + output_axis] * before[input_axis * 3 + middle_axis];
            }
            result[input_axis * 3 + output_axis] = coefficient;
        }
        let mut translation = after[9 + output_axis];
        for middle_axis in 0..3 {
            translation += after[middle_axis * 3 + output_axis] * before[9 + middle_axis];
        }
        result[9 + output_axis] = translation;
    }
    result
}

fn linear_determinant(matrix: &Transform) -> f32 {
    matrix[0] * (matrix[4] * matrix[8] - matrix[7] * matrix[5])
        - matrix[3] * (matrix[1] * matrix[8] - matrix[7] * matrix[2])
        + matrix[6] * (matrix[1] * matrix[5] - matrix[4] * matrix[2])
}

fn apply_transform(matrix: &Transform, point: [f32; 3]) -> [f32; 3] {
    let x = matrix[0] * point[0] + matrix[3] * point[1] + matrix[6] * point[2] + matrix[9];
    let y = matrix[1] * point[0] + matrix[4] * point[1] + matrix[7] * point[2] + matrix[10];
    let z = matrix[2] * point[0] + matrix[5] * point[1] + matrix[8] * point[2] + matrix[11];
    [x * WEB_UNIT_SCALE, y * WEB_UNIT_SCALE, z * WEB_UNIT_SCALE]
}

/// Transforms a normal by the inverse-transpose of the linear part, keeping it
/// aligned with the winding-flipped geometry when the transform mirrors.
fn transform_normal(matrix: &Transform, normal: [f32; 3]) -> Option<[f32; 3]> {
    let determinant = linear_determinant(matrix);
    if determinant.abs() <= 1.0e-12 {
        return None;
    }
    let sign = if determinant < 0.0 { -1.0 } else { 1.0 };
    // Matrix columns/rows: p' = L p with L rows [m0 m3 m6; m1 m4 m7; m2 m5 m8].
    // Cofactor matrix C = det(L) * L^-T; multiply by sign(det) to remove the
    // orientation sign so the result matches the reversed winding.
    let c00 = (matrix[4] * matrix[8] - matrix[7] * matrix[5]) * sign;
    let c01 = -(matrix[3] * matrix[8] - matrix[6] * matrix[5]) * sign;
    let c02 = (matrix[3] * matrix[7] - matrix[6] * matrix[4]) * sign;
    let c10 = -(matrix[1] * matrix[8] - matrix[7] * matrix[2]) * sign;
    let c11 = (matrix[0] * matrix[8] - matrix[6] * matrix[2]) * sign;
    let c12 = -(matrix[0] * matrix[7] - matrix[6] * matrix[1]) * sign;
    let c20 = (matrix[1] * matrix[5] - matrix[4] * matrix[2]) * sign;
    let c21 = -(matrix[0] * matrix[5] - matrix[3] * matrix[2]) * sign;
    let c22 = (matrix[0] * matrix[4] - matrix[3] * matrix[1]) * sign;
    let x = c00 * normal[0] + c01 * normal[1] + c02 * normal[2];
    let y = c10 * normal[0] + c11 * normal[1] + c12 * normal[2];
    let z = c20 * normal[0] + c21 * normal[1] + c22 * normal[2];
    let length = (x * x + y * y + z * z).sqrt();
    if !length.is_finite() || length <= 1.0e-12 {
        return None;
    }
    Some([x / length, y / length, z / length])
}

fn node_transform(
    translation: [f32; 3],
    rotation: [f32; 4],
    scale: [f32; 3],
    center: [f32; 3],
    scale_orientation: [f32; 4],
    context: &str,
) -> Result<Transform, Error> {
    if !translation.iter().chain(center.iter()).chain(scale.iter()).all(|value| value.is_finite()) {
        return Err(Error::invalid_input(format!("{context}: transform has a non-finite component")));
    }
    if scale.iter().any(|value| value.abs() <= 1.0e-12) {
        return Err(Error::invalid_input(format!("{context}: transform scale has a zero component")));
    }
    let t = translation_transform(translation);
    let c = translation_transform(center);
    let neg_c = translation_transform([-center[0], -center[1], -center[2]]);
    let r = rotation_transform([rotation[0], rotation[1], rotation[2]], rotation[3], context)?;
    let so = rotation_transform(
        [scale_orientation[0], scale_orientation[1], scale_orientation[2]],
        scale_orientation[3],
        context,
    )?;
    let neg_so = rotation_transform(
        [scale_orientation[0], scale_orientation[1], scale_orientation[2]],
        -scale_orientation[3],
        context,
    )?;
    let s = scale_transform(scale);
    let mut matrix = compose_transform(&t, &c);
    matrix = compose_transform(&matrix, &r);
    matrix = compose_transform(&matrix, &so);
    matrix = compose_transform(&matrix, &s);
    matrix = compose_transform(&matrix, &neg_so);
    matrix = compose_transform(&matrix, &neg_c);
    Ok(matrix)
}

fn texture_transform_matrix(center: [f32; 2], rotation: f32, scale: [f32; 2], translation: [f32; 2]) -> [f32; 6] {
    let (sin, cos) = rotation.sin_cos();
    let a00 = cos * scale[0];
    let a01 = -sin * scale[1];
    let a10 = sin * scale[0];
    let a11 = cos * scale[1];
    let offset_u = translation[0] + center[0] - (a00 * center[0] + a01 * center[1]);
    let offset_v = translation[1] + center[1] - (a10 * center[0] + a11 * center[1]);
    [a00, a01, offset_u, a10, a11, offset_v]
}

fn apply_uv_transform(matrix: &[f32; 6], uv: [f32; 2]) -> [f32; 2] {
    [
        matrix[0] * uv[0] + matrix[1] * uv[1] + matrix[2],
        matrix[3] * uv[0] + matrix[4] * uv[1] + matrix[5],
    ]
}

fn box_mesh(size: [f32; 3]) -> WebMesh {
    let hx = size[0] * 0.5;
    let hy = size[1] * 0.5;
    let hz = size[2] * 0.5;
    // Each face has its own four vertices so per-corner UVs and normals stay
    // explicit and face edges remain sharp.
    let faces: [([f32; 3], [[f32; 3]; 4]); 6] = [
        ([0.0, 0.0, 1.0], [[-hx, -hy, hz], [hx, -hy, hz], [hx, hy, hz], [-hx, hy, hz]]),
        ([0.0, 0.0, -1.0], [[hx, -hy, -hz], [-hx, -hy, -hz], [-hx, hy, -hz], [hx, hy, -hz]]),
        ([1.0, 0.0, 0.0], [[hx, -hy, hz], [hx, -hy, -hz], [hx, hy, -hz], [hx, hy, hz]]),
        ([-1.0, 0.0, 0.0], [[-hx, -hy, -hz], [-hx, -hy, hz], [-hx, hy, hz], [-hx, hy, -hz]]),
        ([0.0, 1.0, 0.0], [[-hx, hy, hz], [hx, hy, hz], [hx, hy, -hz], [-hx, hy, -hz]]),
        ([0.0, -1.0, 0.0], [[-hx, -hy, -hz], [hx, -hy, -hz], [hx, -hy, hz], [-hx, -hy, hz]]),
    ];
    let uv = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let mut mesh = WebMesh::default();
    for (normal, corners) in faces {
        let base = mesh.vertices.len();
        for corner in corners {
            mesh.vertices.push(corner);
        }
        let mut polygon = WebPolygon::new((0..4).map(|index| base + index).collect());
        for corner in 0..4 {
            polygon.uvs[corner] = Some(uv[corner]);
            polygon.normals[corner] = Some(normal);
        }
        mesh.polygons.push(polygon);
    }
    mesh
}

fn sphere_mesh(radius: f32) -> WebMesh {
    let segments = 16usize;
    let rings = 10usize;
    let mut mesh = WebMesh::default();
    let mut grid: Vec<Vec<(usize, [f32; 3])>> = Vec::new();
    for ring in 0..=rings {
        let phi = std::f32::consts::PI * ring as f32 / rings as f32;
        let mut row = Vec::new();
        for segment in 0..=segments {
            let theta = std::f32::consts::TAU * segment as f32 / segments as f32;
            let x = phi.sin() * theta.cos();
            let y = phi.cos();
            let z = phi.sin() * theta.sin();
            let normal = [x, y, z];
            let index = mesh.vertices.len();
            mesh.vertices.push([x * radius, y * radius, z * radius]);
            row.push((index, normal));
        }
        grid.push(row);
    }
    let mut add_polygon = |corners: Vec<((usize, [f32; 3]), [f32; 2])>| {
        let mut polygon = WebPolygon::new(corners.iter().map(|(corner, _)| corner.0).collect());
        for (corner_index, ((_, normal), uv)) in corners.into_iter().enumerate() {
            polygon.normals[corner_index] = Some(normal);
            polygon.uvs[corner_index] = Some(uv);
        }
        mesh.polygons.push(polygon);
    };
    for ring in 0..rings {
        for segment in 0..segments {
            let u0 = segment as f32 / segments as f32;
            let u1 = (segment + 1) as f32 / segments as f32;
            let v_top = 1.0 - ring as f32 / rings as f32;
            let v_bottom = 1.0 - (ring + 1) as f32 / rings as f32;
            let a = grid[ring][segment];
            let d = grid[ring][segment + 1];
            let c = grid[ring + 1][segment + 1];
            let b = grid[ring + 1][segment];
            if ring == 0 {
                add_polygon(vec![(a, [u0, v_top]), (c, [u1, v_bottom]), (b, [u0, v_bottom])]);
            } else if ring + 1 == rings {
                add_polygon(vec![(a, [u0, v_top]), (d, [u1, v_top]), (c, [u1, v_bottom])]);
            } else {
                add_polygon(vec![
                    (a, [u0, v_top]),
                    (d, [u1, v_top]),
                    (c, [u1, v_bottom]),
                    (b, [u0, v_bottom]),
                ]);
            }
        }
    }
    mesh
}

fn cylinder_mesh(radius: f32, height: f32, top: bool, bottom: bool) -> WebMesh {
    let segments = 16usize;
    let half = height * 0.5;
    let mut mesh = WebMesh::default();
    let mut top_ring = Vec::new();
    let mut bottom_ring = Vec::new();
    for segment in 0..=segments {
        let theta = std::f32::consts::TAU * segment as f32 / segments as f32;
        let x = radius * theta.cos();
        let z = radius * theta.sin();
        let normal = [theta.cos(), 0.0, theta.sin()];
        top_ring.push((mesh.vertices.len(), normal, [segment as f32 / segments as f32, 1.0]));
        mesh.vertices.push([x, half, z]);
        bottom_ring.push((mesh.vertices.len(), normal, [segment as f32 / segments as f32, 0.0]));
        mesh.vertices.push([x, -half, z]);
    }
    for segment in 0..segments {
        let mut polygon = WebPolygon::new(vec![
            top_ring[segment].0,
            top_ring[segment + 1].0,
            bottom_ring[segment + 1].0,
            bottom_ring[segment].0,
        ]);
        polygon.normals = vec![
            Some(top_ring[segment].1),
            Some(top_ring[segment + 1].1),
            Some(bottom_ring[segment + 1].1),
            Some(bottom_ring[segment].1),
        ];
        polygon.uvs = vec![
            Some(top_ring[segment].2),
            Some(top_ring[segment + 1].2),
            Some(bottom_ring[segment + 1].2),
            Some(bottom_ring[segment].2),
        ];
        mesh.polygons.push(polygon);
    }
    let add_cap = |mesh: &mut WebMesh, y: f32, normal: [f32; 3], up: bool| {
        let center_index = mesh.vertices.len();
        mesh.vertices.push([0.0, y, 0.0]);
        let mut ring = Vec::new();
        for segment in 0..=segments {
            let theta = std::f32::consts::TAU * segment as f32 / segments as f32;
            let index = mesh.vertices.len();
            mesh.vertices.push([radius * theta.cos(), y, radius * theta.sin()]);
            ring.push((index, [0.5 + 0.5 * theta.cos(), 0.5 + 0.5 * theta.sin()]));
        }
        for segment in 0..segments {
            let corners = if up {
                vec![(center_index, normal, [0.5, 0.5]), (ring[segment + 1].0, normal, ring[segment + 1].1), (ring[segment].0, normal, ring[segment].1)]
            } else {
                vec![(center_index, normal, [0.5, 0.5]), (ring[segment].0, normal, ring[segment].1), (ring[segment + 1].0, normal, ring[segment + 1].1)]
            };
            let mut polygon = WebPolygon::new(corners.iter().map(|corner| corner.0).collect());
            for (corner_index, (_, corner_normal, uv)) in corners.into_iter().enumerate() {
                polygon.normals[corner_index] = Some(corner_normal);
                polygon.uvs[corner_index] = Some(uv);
            }
            mesh.polygons.push(polygon);
        }
    };
    if top {
        add_cap(&mut mesh, half, [0.0, 1.0, 0.0], true);
    }
    if bottom {
        add_cap(&mut mesh, -half, [0.0, -1.0, 0.0], false);
    }
    mesh
}

fn cone_mesh(radius: f32, height: f32, bottom: bool) -> WebMesh {
    let segments = 16usize;
    let half = height * 0.5;
    let mut mesh = WebMesh::default();
    let apex = mesh.vertices.len();
    mesh.vertices.push([0.0, half, 0.0]);
    let mut base_ring = Vec::new();
    for segment in 0..=segments {
        let theta = std::f32::consts::TAU * segment as f32 / segments as f32;
        let index = mesh.vertices.len();
        mesh.vertices.push([radius * theta.cos(), -half, radius * theta.sin()]);
        base_ring.push((index, [0.5 + 0.5 * theta.cos(), 0.5 + 0.5 * theta.sin()]));
    }
    for segment in 0..segments {
        let mut polygon = WebPolygon::new(vec![apex, base_ring[segment + 1].0, base_ring[segment].0]);
        polygon.uvs = vec![
            Some([0.5, 1.0]),
            Some([(segment + 1) as f32 / segments as f32, 0.0]),
            Some([segment as f32 / segments as f32, 0.0]),
        ];
        mesh.polygons.push(polygon);
    }
    if bottom {
        let center_index = mesh.vertices.len();
        mesh.vertices.push([0.0, -half, 0.0]);
        for segment in 0..segments {
            let mut polygon = WebPolygon::new(vec![
                center_index,
                base_ring[segment].0,
                base_ring[segment + 1].0,
            ]);
            for corner in 0..3 {
                polygon.normals[corner] = Some([0.0, -1.0, 0.0]);
            }
            polygon.uvs = vec![Some([0.5, 0.5]), Some(base_ring[segment].1), Some(base_ring[segment + 1].1)];
            mesh.polygons.push(polygon);
        }
    }
    mesh
}

fn align_corner_indices(
    values: &[i64],
    coord_polygons: &[Vec<i64>],
    normal_per_vertex: bool,
    is_normal: bool,
    tag: &str,
    strict: bool,
    warnings: &mut Vec<String>,
) -> Result<Option<Vec<Vec<i64>>>, Error> {
    if values.is_empty() {
        return Ok(None);
    }
    let groups = |raw: &[i64]| -> Vec<Vec<i64>> {
        let mut result: Vec<Vec<i64>> = Vec::new();
        let mut current = Vec::new();
        for value in raw {
            if *value < 0 {
                if !current.is_empty() {
                    result.push(std::mem::take(&mut current));
                }
            } else {
                current.push(*value);
            }
        }
        if !current.is_empty() {
            result.push(current);
        }
        result
    };
    let total_corners: usize = coord_polygons.iter().map(Vec::len).sum();
    let aligned = if values.contains(&-1) {
        let grouped = groups(values);
        if grouped.len() == coord_polygons.len() && grouped.iter().zip(coord_polygons).all(|(a, b)| a.len() == b.len()) {
            Some(grouped)
        } else {
            let flat: Vec<i64> = values.iter().copied().filter(|value| *value >= 0).collect();
            if flat.len() == total_corners {
                let mut result = Vec::with_capacity(coord_polygons.len());
                let mut cursor = 0usize;
                for polygon in coord_polygons {
                    result.push(flat[cursor..cursor + polygon.len()].to_vec());
                    cursor += polygon.len();
                }
                Some(result)
            } else {
                None
            }
        }
    } else if is_normal && !normal_per_vertex && values.len() == coord_polygons.len() {
        let mut result = Vec::with_capacity(coord_polygons.len());
        for (polygon, value) in coord_polygons.iter().zip(values) {
            result.push(vec![*value; polygon.len()]);
        }
        Some(result)
    } else if values.len() == total_corners {
        let mut result = Vec::with_capacity(coord_polygons.len());
        let mut cursor = 0usize;
        for polygon in coord_polygons {
            result.push(values[cursor..cursor + polygon.len()].to_vec());
            cursor += polygon.len();
        }
        Some(result)
    } else {
        None
    };
    match aligned {
        Some(result) => Ok(Some(result)),
        None => {
            let message = format!("{tag}: {} index list does not align with coordIndex and was ignored", if is_normal { "normal" } else { "texture" });
            if strict {
                Err(Error::invalid_input(message))
            } else {
                warnings.push(message);
                Ok(None)
            }
        }
    }
}

fn build_indexed_mesh(
    tag: &str,
    positions: &[[f32; 3]],
    coord_polygons: &[Vec<i64>],
    texcoords: Option<&[[f32; 2]]>,
    texcoord_groups: Option<&[Vec<i64>]>,
    normals: Option<&[[f32; 3]]>,
    normal_groups: Option<&[Vec<i64>]>,
    strict: bool,
    warnings: &mut Vec<String>,
) -> Result<WebMesh, Error> {
    if positions.is_empty() || coord_polygons.is_empty() {
        return Err(Error::invalid_input(format!("{tag}: indexed face set has no vertices or polygons")));
    }
    let mut mesh = WebMesh { vertices: positions.to_vec(), polygons: Vec::new() };
    let mut skipped_polygons = 0usize;
    let mut invalid_uv = false;
    let mut invalid_normal = false;
    for (polygon_index, coord_polygon) in coord_polygons.iter().enumerate() {
        if coord_polygon.len() < 3 {
            skipped_polygons += 1;
            continue;
        }
        let mut indices = Vec::with_capacity(coord_polygon.len());
        let mut coords_valid = true;
        for index in coord_polygon {
            if *index < 0 || (*index as usize) >= positions.len() {
                coords_valid = false;
                break;
            }
            indices.push(*index as usize);
        }
        if !coords_valid {
            if strict {
                return Err(Error::invalid_input(format!("{tag}: polygon {polygon_index} references a missing coordinate")));
            }
            skipped_polygons += 1;
            continue;
        }
        let mut polygon = WebPolygon::new(indices);
        if let Some(uvs) = texcoords {
            if let Some(groups) = texcoord_groups {
                for (corner, index) in groups[polygon_index].iter().enumerate() {
                    if *index < 0 || (*index as usize) >= uvs.len() {
                        if strict {
                            return Err(Error::invalid_input(format!("{tag}: polygon {polygon_index} references a missing texture coordinate")));
                        }
                        invalid_uv = true;
                    } else if corner < polygon.uvs.len() {
                        polygon.uvs[corner] = Some(uvs[*index as usize]);
                    }
                }
            }
        }
        if let Some(normal_list) = normals {
            if let Some(groups) = normal_groups {
                for (corner, index) in groups[polygon_index].iter().enumerate() {
                    if *index < 0 || (*index as usize) >= normal_list.len() {
                        if strict {
                            return Err(Error::invalid_input(format!("{tag}: polygon {polygon_index} references a missing normal")));
                        }
                        invalid_normal = true;
                    } else if corner < polygon.normals.len() {
                        polygon.normals[corner] = Some(normal_list[*index as usize]);
                    }
                }
            }
        }
        mesh.polygons.push(polygon);
    }
    if mesh.polygons.is_empty() {
        return Err(Error::invalid_input(format!("{tag}: indexed face set has no usable polygons")));
    }
    if skipped_polygons > 0 {
        warnings.push(format!("{tag}: skipped {skipped_polygons} polygon(s) with missing or degenerate indices"));
    }
    if invalid_uv {
        warnings.push(format!("{tag}: some texture coordinate indices were out of range and were left unset"));
    }
    if invalid_normal {
        warnings.push(format!("{tag}: some normal indices were out of range and were left unset"));
    }
    Ok(mesh)
}

fn build_web_document(scene: WebScene, resources: &BTreeMap<String, Vec<u8>>, strict: bool) -> Result<(MeshDocument, ImportReport), Error> {
    let tag = scene.tag;
    if scene.shapes.is_empty() {
        return Err(Error::invalid_input(format!("{tag}: scene contains no renderable mesh shapes")));
    }
    let mut report = ImportReport::default();
    report.warnings.extend(scene.warnings);
    let mut document = MeshDocument::new();
    let mut material_cache: BTreeMap<String, u16> = BTreeMap::new();
    let mut used_definitions: BTreeSet<String> = BTreeSet::new();
    let mut used_objects: BTreeSet<String> = BTreeSet::new();
    let mut skipped_faces = 0usize;
    let mut emitted_faces = 0usize;
    let mut total_uvs = 0usize;
    let mut shape_counter = 0usize;

    for shape in &scene.shapes {
        shape_counter += 1;
        let label = if shape.name.trim().is_empty() {
            format!("{tag}_shape_{shape_counter}")
        } else {
            shape.name.trim().to_string()
        };
        if shape.mesh.vertices.is_empty() || shape.mesh.polygons.is_empty() {
            report.warnings.push(format!("{tag}: shape `{label}` has no geometry and was skipped"));
            continue;
        }
        let transform = shape.transform;
        let flip_winding = linear_determinant(&transform) < 0.0;
        let mut mesh = Mesh::new();
        let mut vertex_ids: Vec<VertexId> = Vec::with_capacity(shape.mesh.vertices.len());
        for vertex in &shape.mesh.vertices {
            if !vertex.iter().all(|value| value.is_finite()) {
                return Err(Error::invalid_input(format!("{tag}: shape `{label}` contains a non-finite vertex")));
            }
            let world = apply_transform(&transform, *vertex);
            if !world.iter().all(|value| value.is_finite()) {
                return Err(Error::invalid_input(format!("{tag}: shape `{label}` produced a non-finite transformed vertex")));
            }
            vertex_ids.push(mesh.add_vertex(world));
        }

        let material_slot = {
            let mut urls = shape.material.texture_urls.clone();
            urls.retain(|url| !url.trim().trim_matches('\0').is_empty());
            let mut chosen: Option<String> = None;
            for url in &urls {
                if find_resource(url, resources).is_some() {
                    chosen = Some(url.clone());
                    break;
                }
            }
            if chosen.is_none() && !urls.is_empty() {
                if strict {
                    return Err(Error::invalid_input(format!(
                        "{tag}: shape `{label}` texture `{}` could not be resolved",
                        urls[0]
                    )));
                }
                chosen = Some(urls[0].clone());
            }
            let key = format!(
                "{}|{}|{}|{}|{}|{}|{}",
                shape.material.name,
                shape.material.diffuse.iter().map(|value| value.to_bits()).collect::<Vec<_>>().iter().map(|bits| bits.to_string()).collect::<Vec<_>>().join(","),
                shape.material.transparency.to_bits(),
                shape.material.shininess.to_bits(),
                shape.material.double_sided,
                urls.join("\u{1f}"),
                chosen.clone().unwrap_or_default()
            );
            if let Some(slot) = material_cache.get(&key) {
                *slot
            } else {
                let base_name = if shape.material.name.trim().is_empty() {
                    format!("{tag}_material_{}", material_cache.len() + 1)
                } else {
                    shape.material.name.clone()
                };
                let alpha = 1.0 - shape.material.transparency.clamp(0.0, 1.0);
                let linear = [shape.material.diffuse[0], shape.material.diffuse[1], shape.material.diffuse[2], alpha];
                let roughness = (1.0 - shape.material.shininess.clamp(0.0, 1.0) * 0.9).clamp(0.04, 1.0);
                let slot = add_static_material(
                    &mut document,
                    &mut report,
                    resources,
                    &StaticMaterialSpec {
                        name: &base_name,
                        base_linear: linear,
                        roughness,
                        double_sided: shape.material.double_sided,
                        texture_uri: chosen.as_deref(),
                    },
                )?;
                material_cache.insert(key, slot);
                slot
            }
        };

        let mut uv_samples: Vec<CornerUv> = Vec::new();
        let mut normal_samples: Vec<CornerNormal> = Vec::new();
        let mut shape_skipped = 0usize;
        for (polygon_index, polygon) in shape.mesh.polygons.iter().enumerate() {
            let count = polygon.indices.len();
            if count < 3 {
                shape_skipped += 1;
                continue;
            }
            let order: Vec<usize> = if flip_winding { (0..count).rev().collect() } else { (0..count).collect() };
            let mut ordered_ids = Vec::with_capacity(count);
            let mut ordered_uvs: Vec<Option<[f32; 2]>> = Vec::with_capacity(count);
            let mut ordered_normals: Vec<Option<[f32; 3]>> = Vec::with_capacity(count);
            for corner in &order {
                let source = polygon.indices[*corner];
                if source >= vertex_ids.len() {
                    return Err(Error::invalid_input(format!("{tag}: shape `{label}` polygon {polygon_index} references a missing vertex")));
                }
                ordered_ids.push(vertex_ids[source]);
                let uv = polygon.uvs.get(*corner).copied().flatten().map(|uv| {
                    if let Some(matrix) = &shape.uv_transform {
                        apply_uv_transform(matrix, uv)
                    } else {
                        uv
                    }
                });
                ordered_uvs.push(uv);
                let normal = polygon.normals.get(*corner).copied().flatten().and_then(|normal| transform_normal(&transform, normal));
                ordered_normals.push(normal);
            }
            for triangle_corner in 1..count - 1 {
                let triangle = [ordered_ids[0], ordered_ids[triangle_corner], ordered_ids[triangle_corner + 1]];
                if triangle[0] == triangle[1] || triangle[1] == triangle[2] || triangle[0] == triangle[2] {
                    shape_skipped += 1;
                    if strict {
                        return Err(Error::invalid_input(format!("{tag}: shape `{label}` polygon {polygon_index} is degenerate")));
                    }
                    continue;
                }
                let face = mesh.add_face(&triangle).map_err(|error| Error::invalid_input(format!("{tag}: shape `{label}`: {}", error.message)))?;
                mesh.set_material(face, material_slot)?;
                let source_corners = [0usize, triangle_corner, triangle_corner + 1];
                for (output_corner, source_corner) in source_corners.iter().enumerate() {
                    if let Some(normal) = ordered_normals[*source_corner] {
                        normal_samples.push(CornerNormal { face, corner: output_corner as u32, normal });
                    }
                    if let Some(uv) = ordered_uvs[*source_corner] {
                        uv_samples.push(CornerUv { face, corner: output_corner as u32, uv });
                    }
                }
                emitted_faces += 1;
            }
        }
        if shape_skipped > 0 {
            skipped_faces += shape_skipped;
        }
        if mesh.face_count() == 0 {
            report.warnings.push(format!("{tag}: shape `{label}` has no renderable faces and was skipped"));
            continue;
        }
        mesh.set_corner_normals(&normal_samples)?;
        mesh.set_corner_uvs(&uv_samples)?;
        total_uvs += uv_samples.len();
        let definition_name = dedupe_name(&label, &used_definitions);
        used_definitions.insert(definition_name.clone());
        let object_name = dedupe_name(&label, &used_objects);
        used_objects.insert(object_name.clone());
        let definition = document.add_definition(&definition_name, mesh)?;
        document.add_object(&object_name, definition, Affine3::IDENTITY)?;
    }

    if document.objects().is_empty() {
        return Err(Error::invalid_input(format!("{tag}: scene has no renderable mesh shapes")));
    }
    if skipped_faces > 0 {
        report.warnings.push(format!("{tag}: skipped {skipped_faces} degenerate face(s)"));
    }
    report.definitions = document.definitions().len();
    report.objects = document.objects().len();
    report.materials = document.materials().len();
    report.vertices = document.definitions().iter().map(|entry| entry.mesh.vertices().count()).sum();
    report.faces = emitted_faces;
    report.uv_corners = total_uvs;
    report.textures = document.textures().len();
    Ok((document, report))
}

// ---------------------------------------------------------------------------
// X3D XML reader
// ---------------------------------------------------------------------------

fn parse_x3d_scene(text: &str, strict: bool) -> Result<WebScene, Error> {
    let value = data_text_xml::parse(text).map_err(|error| Error::invalid_input(format!("x3d: XML: {error}")))?;
    let root = root_element(&value).ok_or_else(|| Error::invalid_input("x3d: XML document has no root element"))?;
    let root_name = local_name(&root.name).to_ascii_lowercase();
    let scene_element = if root_name == "scene" {
        root
    } else if root_name == "x3d" {
        element_children(root)
            .find(|child| local_name(&child.name).eq_ignore_ascii_case("Scene"))
            .ok_or_else(|| Error::invalid_input("x3d: <X3D> has no <Scene> child"))?
    } else {
        return Err(Error::invalid_input(format!("x3d: expected <X3D> or <Scene> root, found <{}>", root.name)));
    };
    let mut defs: BTreeMap<String, &XmlElement> = BTreeMap::new();
    let mut warnings = Vec::new();
    collect_x3d_defs(scene_element, &mut defs, &mut warnings);
    let mut shapes = Vec::new();
    let mut builder = X3dBuilder { defs: &defs, shapes: &mut shapes, warnings: &mut warnings, shape_counter: 0, material_counter: 0, strict };
    builder.walk_children(scene_element, identity_transform(), 0)?;
    Ok(WebScene { tag: "x3d", shapes, warnings })
}

fn root_element(value: &XmlValue) -> Option<&XmlElement> {
    match value {
        XmlValue::Element(element) => Some(element),
        XmlValue::Fragment(values) => values.iter().find_map(root_element),
        _ => None,
    }
}

fn local_name(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn attr<'a>(element: &'a XmlElement, name: &str) -> Option<&'a str> {
    element
        .attributes
        .iter()
        .find(|attribute| local_name(&attribute.name).eq_ignore_ascii_case(name))
        .map(|attribute| attribute.value.as_str())
}

fn element_children<'a>(element: &'a XmlElement) -> impl Iterator<Item = &'a XmlElement> {
    element.children.iter().filter_map(XmlValue::as_element)
}

fn collect_x3d_defs<'a>(element: &'a XmlElement, defs: &mut BTreeMap<String, &'a XmlElement>, warnings: &mut Vec<String>) {
    if let Some(name) = attr(element, "DEF").filter(|name| !name.trim().is_empty()) {
        let clean = name.trim().to_string();
        if defs.insert(clean.clone(), element).is_some() {
            warnings.push(format!("x3d: DEF `{clean}` is declared more than once; the last definition wins"));
        }
    }
    for child in element_children(element) {
        collect_x3d_defs(child, defs, warnings);
    }
}

fn resolve_x3d_use<'a>(element: &'a XmlElement, defs: &BTreeMap<String, &'a XmlElement>, strict: bool) -> Result<&'a XmlElement, Error> {
    let mut current = element;
    for _ in 0..32 {
        let Some(name) = attr(current, "USE").map(str::trim).filter(|name| !name.is_empty()) else {
            return Ok(current);
        };
        let Some(target) = defs.get(name).copied() else {
            let message = format!("x3d: USE references unknown DEF `{name}`");
            let _ = strict;
            return Err(Error::invalid_input(message));
        };
        current = target;
    }
    Err(Error::invalid_input("x3d: USE reference chain exceeds 32 levels"))
}

fn split_tokens(text: &str) -> impl Iterator<Item = &str> {
    text.split(|character: char| character.is_ascii_whitespace() || character == ',')
        .filter(|token| !token.is_empty())
}

fn parse_f32_token(token: &str, context: &str) -> Result<f32, Error> {
    let value = token.parse::<f32>().map_err(|_| Error::invalid_input(format!("{context}: `{token}` is not a number")))?;
    if !value.is_finite() {
        return Err(Error::invalid_input(format!("{context}: `{token}` is not finite")));
    }
    Ok(value)
}

fn parse_floats(text: &str, context: &str) -> Result<Vec<f32>, Error> {
    split_tokens(text).map(|token| parse_f32_token(token, context)).collect()
}

fn parse_vec3_attr(element: &XmlElement, name: &str, default: [f32; 3], context: &str) -> Result<[f32; 3], Error> {
    let Some(raw) = attr(element, name) else { return Ok(default) };
    let values = parse_floats(raw, &format!("{context}.{name}"))?;
    if values.len() != 3 {
        return Err(Error::invalid_input(format!("{context}.{name}: expected 3 numbers, found {}", values.len())));
    }
    Ok([values[0], values[1], values[2]])
}

fn parse_vec2_attr(element: &XmlElement, name: &str, default: [f32; 2], context: &str) -> Result<[f32; 2], Error> {
    let Some(raw) = attr(element, name) else { return Ok(default) };
    let values = parse_floats(raw, &format!("{context}.{name}"))?;
    if values.len() != 2 {
        return Err(Error::invalid_input(format!("{context}.{name}: expected 2 numbers, found {}", values.len())));
    }
    Ok([values[0], values[1]])
}

fn parse_vec4_attr(element: &XmlElement, name: &str, default: [f32; 4], context: &str) -> Result<[f32; 4], Error> {
    let Some(raw) = attr(element, name) else { return Ok(default) };
    let values = parse_floats(raw, &format!("{context}.{name}"))?;
    if values.len() != 4 {
        return Err(Error::invalid_input(format!("{context}.{name}: expected 4 numbers, found {}", values.len())));
    }
    Ok([values[0], values[1], values[2], values[3]])
}

fn parse_f32_attr(element: &XmlElement, name: &str, default: f32, context: &str) -> Result<f32, Error> {
    let Some(raw) = attr(element, name) else { return Ok(default) };
    let values = parse_floats(raw, &format!("{context}.{name}"))?;
    if values.len() != 1 {
        return Err(Error::invalid_input(format!("{context}.{name}: expected 1 number, found {}", values.len())));
    }
    Ok(values[0])
}

fn parse_bool_attr(element: &XmlElement, name: &str, default: bool) -> bool {
    match attr(element, name).map(str::trim) {
        Some(value) if value.eq_ignore_ascii_case("true") || value == "1" => true,
        Some(value) if value.eq_ignore_ascii_case("false") || value == "0" => false,
        _ => default,
    }
}

/// X3D `solid="true"` culls back faces; explicit `solid="false"` renders both
/// sides. Missing `solid` keeps the adapter's legacy double-sided default.
fn x3d_geometry_double_sided(geometry: &XmlElement, tag: &str) -> bool {
    if matches!(tag, "indexedfaceset" | "indextriangleset" | "indexedtriangleset") {
        !parse_bool_attr(geometry, "solid", false)
    } else {
        true
    }
}

fn parse_mfstring(raw: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut chars = raw.chars().peekable();
    loop {
        while let Some(character) = chars.peek() {
            if character.is_whitespace() || *character == ',' {
                chars.next();
            } else {
                break;
            }
        }
        let Some(character) = chars.peek().copied() else { break };
        if character == '"' {
            chars.next();
            let mut text = String::new();
            while let Some(next) = chars.next() {
                match next {
                    '\\' => {
                        if let Some(escaped) = chars.next() {
                            match escaped {
                                'n' => text.push('\n'),
                                't' => text.push('\t'),
                                other => text.push(other),
                            }
                        }
                    }
                    '"' => break,
                    other => text.push(other),
                }
            }
            result.push(text);
        } else {
            let mut text = String::new();
            while let Some(next) = chars.peek().copied() {
                if next.is_whitespace() || next == ',' {
                    break;
                }
                text.push(next);
                chars.next();
            }
            result.push(text);
        }
    }
    result
}

fn parse_i64_list(raw: &str, context: &str) -> Result<Vec<i64>, Error> {
    split_tokens(raw)
        .map(|token| token.parse::<i64>().map_err(|_| Error::invalid_input(format!("{context}: `{token}` is not an integer"))))
        .collect()
}

fn split_faces(values: &[i64]) -> Vec<Vec<i64>> {
    let mut polygons = Vec::new();
    let mut current = Vec::new();
    for value in values {
        if *value < 0 {
            if !current.is_empty() {
                polygons.push(std::mem::take(&mut current));
            }
        } else {
            current.push(*value);
        }
    }
    if !current.is_empty() {
        polygons.push(current);
    }
    polygons
}

struct X3dBuilder<'a, 'b> {
    defs: &'b BTreeMap<String, &'a XmlElement>,
    shapes: &'b mut Vec<WebShape>,
    warnings: &'b mut Vec<String>,
    shape_counter: usize,
    material_counter: usize,
    strict: bool,
}

impl<'a, 'b> X3dBuilder<'a, 'b> {
    fn walk_children(&mut self, element: &'a XmlElement, parent: Transform, depth: usize) -> Result<(), Error> {
        if depth > 64 {
            return Err(Error::invalid_input("x3d: scene graph nesting exceeds 64 levels"));
        }
        for child in element_children(element) {
            self.walk_node(child, parent, depth + 1)?;
        }
        Ok(())
    }

    fn walk_node(&mut self, element: &'a XmlElement, parent: Transform, depth: usize) -> Result<(), Error> {
        if depth > 64 {
            return Err(Error::invalid_input("x3d: scene graph nesting exceeds 64 levels"));
        }
        let element = resolve_x3d_use(element, self.defs, self.strict)?;
        let tag = local_name(&element.name).to_ascii_lowercase();
        match tag.as_str() {
            "transform" => {
                let context = attr(element, "DEF").map(|name| format!("x3d: Transform `{name}`")).unwrap_or_else(|| "x3d: Transform".to_string());
                let translation = parse_vec3_attr(element, "translation", [0.0; 3], &context)?;
                let rotation = parse_vec4_attr(element, "rotation", [0.0, 0.0, 1.0, 0.0], &context)?;
                let scale = parse_vec3_attr(element, "scale", [1.0; 3], &context)?;
                let center = parse_vec3_attr(element, "center", [0.0; 3], &context)?;
                let scale_orientation = parse_vec4_attr(element, "scaleOrientation", [0.0, 0.0, 1.0, 0.0], &context)?;
                let local = node_transform(translation, rotation, scale, center, scale_orientation, &context)?;
                let world = compose_transform(&parent, &local);
                self.walk_children(element, world, depth)?;
            }
            "group" | "staticgroup" | "collision" | "anchor" | "billboard" => {
                self.walk_children(element, parent, depth)?;
            }
            "switch" => {
                let choice = attr(element, "whichChoice").and_then(|raw| raw.trim().parse::<i32>().ok()).unwrap_or(-1);
                let children: Vec<&XmlElement> = element_children(element).collect();
                if choice < 0 {
                    self.warnings.push("x3d: Switch with whichChoice < 0 hides all children".into());
                } else if let Some(child) = children.get(choice as usize) {
                    self.walk_node(child, parent, depth + 1)?;
                } else {
                    self.warnings.push(format!("x3d: Switch whichChoice {choice} is out of range"));
                }
            }
            "lod" => {
                let children: Vec<&XmlElement> = element_children(element).collect();
                if children.len() > 1 {
                    self.warnings.push(format!("x3d: LOD has {} levels; only the first is imported", children.len()));
                }
                if let Some(first) = children.first() {
                    self.walk_node(first, parent, depth + 1)?;
                }
            }
            "shape" => self.parse_shape(element, parent)?,
            "inline" => {
                self.warnings.push("x3d: Inline nodes are not imported".into());
            }
            "worldinfo" | "viewpoint" | "navigationinfo" | "background" | "fog" | "directionallight" | "pointlight" | "spotlight" | "sound" | "soundeffect" | "script" | "import" | "export" | "component" | "unit" => {}
            "material" | "appearance" | "imagetexture" | "texturetransform" | "textureproperties" | "coordinate" | "texturecoordinate" | "normal" | "indexedfaceset" | "indextriangleset" | "indexedtriangleset" | "box" | "sphere" | "cylinder" | "cone" | "color" => {}
            other if other.starts_with("metadata") => {}
            _other => {
                self.warnings.push(format!("x3d: node <{}> is not mapped", local_name(&element.name)));
            }
        }
        Ok(())
    }

    fn parse_shape(&mut self, element: &'a XmlElement, world: Transform) -> Result<(), Error> {
        self.shape_counter += 1;
        let geometry_def_name = element_children(element)
            .find(|child| is_x3d_geometry(local_name(&child.name)))
            .and_then(|child| attr(child, "DEF").map(str::trim).filter(|name| !name.is_empty()).map(str::to_string));
        let name = attr(element, "DEF")
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .or(geometry_def_name)
            .unwrap_or_else(|| format!("Shape_{}", self.shape_counter));

        let mut appearance: Option<&XmlElement> = None;
        let mut geometry: Option<&XmlElement> = None;
        for child in element_children(element) {
            let child_tag = local_name(&child.name).to_ascii_lowercase();
            if child_tag == "appearance" {
                appearance = Some(child);
            } else if is_x3d_geometry(&child_tag) {
                geometry = Some(child);
            } else if child_tag.starts_with("metadata") || matches!(child_tag.as_str(), "is" | "connect") {
                // Metadata and interface plumbing do not affect geometry.
            } else {
                self.warnings.push(format!("x3d: Shape child <{}> is not mapped", local_name(&child.name)));
            }
        }
        let Some(geometry) = geometry else {
            self.warnings.push(format!("x3d: Shape `{name}` has no supported geometry and was skipped"));
            return Ok(());
        };
        let geometry = resolve_x3d_use(geometry, self.defs, self.strict)?;
        let (mut material, uv_transform) = self.parse_appearance(appearance)?;
        let geometry_tag = local_name(&geometry.name).to_ascii_lowercase();
        material.double_sided = x3d_geometry_double_sided(geometry, &geometry_tag);
        let mesh = match self.parse_geometry(geometry, &geometry_tag)? {
            Some(mesh) => mesh,
            None => {
                self.warnings.push(format!("x3d: geometry <{}> is not mapped", local_name(&geometry.name)));
                return Ok(());
            }
        };
        if material.name.trim().is_empty() {
            self.material_counter += 1;
            material.name = format!("x3d_material_{}", self.material_counter);
        }
        self.shapes.push(WebShape { name, transform: world, material, mesh, uv_transform });
        Ok(())
    }

    fn parse_appearance(&mut self, appearance: Option<&'a XmlElement>) -> Result<(WebMaterial, Option<[f32; 6]>), Error> {
        let mut material = WebMaterial::default();
        let mut uv_transform = None;
        let Some(appearance) = appearance else { return Ok((material, uv_transform)) };
        let appearance = resolve_x3d_use(appearance, self.defs, self.strict)?;
        for child in element_children(appearance) {
            let tag = local_name(&child.name).to_ascii_lowercase();
            match tag.as_str() {
                "material" => {
                    let node = resolve_x3d_use(child, self.defs, self.strict)?;
                    if let Some(def_name) = attr(node, "DEF").map(str::trim).filter(|name| !name.is_empty()) {
                        material.name = def_name.to_string();
                    }
                    material.diffuse = parse_vec3_attr(node, "diffuseColor", [0.8, 0.8, 0.8], "x3d: Material")?;
                    material.transparency = parse_f32_attr(node, "transparency", 0.0, "x3d: Material")?;
                    material.shininess = parse_f32_attr(node, "shininess", 0.0, "x3d: Material")?;
                }
                "imagetexture" => {
                    let node = resolve_x3d_use(child, self.defs, self.strict)?;
                    let raw = attr(node, "url").unwrap_or("");
                    material.texture_urls = parse_mfstring(raw);
                }
                "texturetransform" => {
                    let node = resolve_x3d_use(child, self.defs, self.strict)?;
                    let center = parse_vec2_attr(node, "center", [0.0, 0.0], "x3d: TextureTransform")?;
                    let rotation = parse_f32_attr(node, "rotation", 0.0, "x3d: TextureTransform")?;
                    let scale = parse_vec2_attr(node, "scale", [1.0, 1.0], "x3d: TextureTransform")?;
                    let translation = parse_vec2_attr(node, "translation", [0.0, 0.0], "x3d: TextureTransform")?;
                    uv_transform = Some(texture_transform_matrix(center, rotation, scale, translation));
                }
                "textureproperties" => {}
                other if other.starts_with("metadata") => {}
                _other => self.warnings.push(format!("x3d: Appearance child <{}> is not mapped", local_name(&child.name))),
            }
        }
        Ok((material, uv_transform))
    }

    fn parse_geometry(&mut self, element: &'a XmlElement, tag: &str) -> Result<Option<WebMesh>, Error> {
        match tag {
            "indexedfaceset" => self.parse_indexed_face_set(element).map(Some),
            "indextriangleset" | "indexedtriangleset" => self.parse_indexed_triangle_set(element).map(Some),
            "box" => {
                let size = parse_vec3_attr(element, "size", [2.0, 2.0, 2.0], "x3d: Box")?;
                if size.iter().any(|value| *value <= 0.0) {
                    return Err(Error::invalid_input("x3d: Box size must be positive"));
                }
                Ok(Some(box_mesh(size)))
            }
            "sphere" => {
                let radius = parse_f32_attr(element, "radius", 1.0, "x3d: Sphere")?;
                if radius <= 0.0 {
                    return Err(Error::invalid_input("x3d: Sphere radius must be positive"));
                }
                Ok(Some(sphere_mesh(radius)))
            }
            "cylinder" => {
                let radius = parse_f32_attr(element, "radius", 1.0, "x3d: Cylinder")?;
                let height = parse_f32_attr(element, "height", 2.0, "x3d: Cylinder")?;
                if radius <= 0.0 || height <= 0.0 {
                    return Err(Error::invalid_input("x3d: Cylinder radius and height must be positive"));
                }
                let top = parse_bool_attr(element, "top", true);
                let bottom = parse_bool_attr(element, "bottom", true);
                Ok(Some(cylinder_mesh(radius, height, top, bottom)))
            }
            "cone" => {
                let radius = parse_f32_attr(element, "bottomRadius", 1.0, "x3d: Cone")?;
                let height = parse_f32_attr(element, "height", 2.0, "x3d: Cone")?;
                if radius <= 0.0 || height <= 0.0 {
                    return Err(Error::invalid_input("x3d: Cone bottomRadius and height must be positive"));
                }
                let bottom = parse_bool_attr(element, "bottom", true);
                Ok(Some(cone_mesh(radius, height, bottom)))
            }
            _ => Ok(None),
        }
    }

    fn parse_indexed_face_set(&mut self, element: &'a XmlElement) -> Result<WebMesh, Error> {
        let context = "x3d: IndexedFaceSet";
        let coord_index_raw = attr(element, "coordIndex").ok_or_else(|| Error::invalid_input("x3d: IndexedFaceSet is missing coordIndex"))?;
        let coord_index = parse_i64_list(coord_index_raw, &format!("{context}.coordIndex"))?;
        let coord_polygons = split_faces(&coord_index);
        let mut coordinate: Option<&XmlElement> = None;
        let mut texture_coordinate: Option<&XmlElement> = None;
        let mut normal: Option<&XmlElement> = None;
        let mut has_color = false;
        for child in element_children(element) {
            match local_name(&child.name).to_ascii_lowercase().as_str() {
                "coordinate" => coordinate = Some(child),
                "texturecoordinate" => texture_coordinate = Some(child),
                "normal" => normal = Some(child),
                "color" => has_color = true,
                "textureproperties" => {}
                _ => {}
            }
        }
        if has_color || attr(element, "colorIndex").is_some() {
            self.warnings.push("x3d: IndexedFaceSet Color nodes are not mapped; material colour is used".into());
        }
        let coordinate = coordinate.ok_or_else(|| Error::invalid_input("x3d: IndexedFaceSet is missing Coordinate"))?;
        let coordinate = resolve_x3d_use(coordinate, self.defs, self.strict)?;
        let positions_raw = attr(coordinate, "point").ok_or_else(|| Error::invalid_input("x3d: Coordinate is missing point"))?;
        let positions_flat = parse_floats(positions_raw, "x3d: Coordinate.point")?;
        if positions_flat.len() % 3 != 0 {
            return Err(Error::invalid_input("x3d: Coordinate.point must have a multiple of three numbers"));
        }
        let positions: Vec<[f32; 3]> = positions_flat.chunks_exact(3).map(|chunk| [chunk[0], chunk[1], chunk[2]]).collect();

        let mut texcoords: Option<Vec<[f32; 2]>> = None;
        if let Some(texture_coordinate) = texture_coordinate {
            let node = resolve_x3d_use(texture_coordinate, self.defs, self.strict)?;
            if let Some(raw) = attr(node, "point") {
                let values = parse_floats(raw, "x3d: TextureCoordinate.point")?;
                if values.len() % 2 != 0 {
                    return Err(Error::invalid_input("x3d: TextureCoordinate.point must have an even number of numbers"));
                }
                texcoords = Some(values.chunks_exact(2).map(|chunk| [chunk[0], chunk[1]]).collect());
            }
        }
        let texcoord_groups = if texcoords.is_some() {
            if let Some(raw) = attr(element, "texCoordIndex") {
                let values = parse_i64_list(raw, &format!("{context}.texCoordIndex"))?;
                align_corner_indices(&values, &coord_polygons, true, false, "x3d", self.strict, self.warnings)?
            } else if texcoords.as_ref().is_some_and(|uvs| uvs.len() == positions.len()) {
                Some(coord_polygons.clone())
            } else {
                self.warnings.push("x3d: TextureCoordinate count differs from Coordinate count and texCoordIndex is absent; UVs were ignored".into());
                None
            }
        } else {
            None
        };

        let mut normals: Option<Vec<[f32; 3]>> = None;
        if let Some(normal_element) = normal {
            let node = resolve_x3d_use(normal_element, self.defs, self.strict)?;
            if let Some(raw) = attr(node, "vector") {
                let values = parse_floats(raw, "x3d: Normal.vector")?;
                if values.len() % 3 != 0 {
                    return Err(Error::invalid_input("x3d: Normal.vector must have a multiple of three numbers"));
                }
                normals = Some(values.chunks_exact(3).map(|chunk| [chunk[0], chunk[1], chunk[2]]).collect());
            }
        }
        let normal_per_vertex = parse_bool_attr(element, "normalPerVertex", true);
        let normal_groups = if normals.is_some() {
            if let Some(raw) = attr(element, "normalIndex") {
                let values = parse_i64_list(raw, &format!("{context}.normalIndex"))?;
                align_corner_indices(&values, &coord_polygons, normal_per_vertex, true, "x3d", self.strict, self.warnings)?
            } else if normal_per_vertex && normals.as_ref().is_some_and(|list| list.len() == positions.len()) {
                Some(coord_polygons.clone())
            } else {
                self.warnings.push("x3d: Normal count differs from Coordinate count and normalIndex is absent; normals were ignored".into());
                None
            }
        } else {
            None
        };

        build_indexed_mesh(
            "x3d",
            &positions,
            &coord_polygons,
            texcoords.as_deref(),
            texcoord_groups.as_deref(),
            normals.as_deref(),
            normal_groups.as_deref(),
            self.strict,
            self.warnings,
        )
    }

    fn parse_indexed_triangle_set(&mut self, element: &'a XmlElement) -> Result<WebMesh, Error> {
        let context = "x3d: IndexedTriangleSet";
        let index_raw = attr(element, "index").ok_or_else(|| Error::invalid_input("x3d: IndexedTriangleSet is missing index"))?;
        let index = parse_i64_list(index_raw, &format!("{context}.index"))?;
        if index.len() % 3 != 0 {
            return Err(Error::invalid_input("x3d: IndexedTriangleSet.index length must be a multiple of three"));
        }
        let coord_polygons: Vec<Vec<i64>> = index.chunks_exact(3).map(|chunk| chunk.to_vec()).collect();
        let mut coordinate: Option<&XmlElement> = None;
        let mut texture_coordinate: Option<&XmlElement> = None;
        let mut normal: Option<&XmlElement> = None;
        for child in element_children(element) {
            match local_name(&child.name).to_ascii_lowercase().as_str() {
                "coordinate" => coordinate = Some(child),
                "texturecoordinate" => texture_coordinate = Some(child),
                "normal" => normal = Some(child),
                _ => {}
            }
        }
        let coordinate = coordinate.ok_or_else(|| Error::invalid_input("x3d: IndexedTriangleSet is missing Coordinate"))?;
        let coordinate = resolve_x3d_use(coordinate, self.defs, self.strict)?;
        let positions_raw = attr(coordinate, "point").ok_or_else(|| Error::invalid_input("x3d: Coordinate is missing point"))?;
        let positions_flat = parse_floats(positions_raw, "x3d: Coordinate.point")?;
        if positions_flat.len() % 3 != 0 {
            return Err(Error::invalid_input("x3d: Coordinate.point must have a multiple of three numbers"));
        }
        let positions: Vec<[f32; 3]> = positions_flat.chunks_exact(3).map(|chunk| [chunk[0], chunk[1], chunk[2]]).collect();
        let mut texcoords: Option<Vec<[f32; 2]>> = None;
        if let Some(texture_coordinate) = texture_coordinate {
            let node = resolve_x3d_use(texture_coordinate, self.defs, self.strict)?;
            if let Some(raw) = attr(node, "point") {
                let values = parse_floats(raw, "x3d: TextureCoordinate.point")?;
                if values.len() % 2 != 0 {
                    return Err(Error::invalid_input("x3d: TextureCoordinate.point must have an even number of numbers"));
                }
                texcoords = Some(values.chunks_exact(2).map(|chunk| [chunk[0], chunk[1]]).collect());
            }
        }
        let mut normals: Option<Vec<[f32; 3]>> = None;
        if let Some(normal_element) = normal {
            let node = resolve_x3d_use(normal_element, self.defs, self.strict)?;
            if let Some(raw) = attr(node, "vector") {
                let values = parse_floats(raw, "x3d: Normal.vector")?;
                if values.len() % 3 != 0 {
                    return Err(Error::invalid_input("x3d: Normal.vector must have a multiple of three numbers"));
                }
                normals = Some(values.chunks_exact(3).map(|chunk| [chunk[0], chunk[1], chunk[2]]).collect());
            }
        }
        let texcoord_groups = if texcoords.as_ref().is_some_and(|uvs| uvs.len() == positions.len()) {
            Some(coord_polygons.clone())
        } else {
            if texcoords.is_some() {
                self.warnings.push("x3d: IndexedTriangleSet TextureCoordinate count differs from Coordinate count; UVs were ignored".into());
            }
            None
        };
        let normal_groups = if normals.as_ref().is_some_and(|list| list.len() == positions.len()) {
            Some(coord_polygons.clone())
        } else {
            if normals.is_some() {
                self.warnings.push("x3d: IndexedTriangleSet Normal count differs from Coordinate count; normals were ignored".into());
            }
            None
        };
        build_indexed_mesh(
            "x3d",
            &positions,
            &coord_polygons,
            texcoords.as_deref(),
            texcoord_groups.as_deref(),
            normals.as_deref(),
            normal_groups.as_deref(),
            self.strict,
            self.warnings,
        )
    }
}

fn is_x3d_geometry(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "indexedfaceset" | "indextriangleset" | "indexedtriangleset" | "box" | "sphere" | "cylinder" | "cone"
    )
}

// ---------------------------------------------------------------------------
// VRML97 text reader
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum VToken {
    Word(String),
    Str(String),
    LBrace,
    RBrace,
    LBracket,
    RBracket,
}

fn tokenize_vrml(text: &str) -> Result<Vec<VToken>, Error> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        let character = chars[index];
        if character.is_whitespace() || character == ',' {
            index += 1;
            continue;
        }
        if character == '#' {
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
            continue;
        }
        match character {
            '{' => { tokens.push(VToken::LBrace); index += 1; }
            '}' => { tokens.push(VToken::RBrace); index += 1; }
            '[' => { tokens.push(VToken::LBracket); index += 1; }
            ']' => { tokens.push(VToken::RBracket); index += 1; }
            '"' => {
                index += 1;
                let mut value = String::new();
                let mut closed = false;
                while index < chars.len() {
                    let next = chars[index];
                    index += 1;
                    if next == '\\' {
                        if index < chars.len() {
                            let escaped = chars[index];
                            index += 1;
                            match escaped {
                                'n' => value.push('\n'),
                                't' => value.push('\t'),
                                other => value.push(other),
                            }
                        }
                    } else if next == '"' {
                        closed = true;
                        break;
                    } else {
                        value.push(next);
                    }
                }
                if !closed {
                    return Err(Error::invalid_input("vrml: unterminated string literal"));
                }
                tokens.push(VToken::Str(value));
            }
            ')' | '(' => {
                return Err(Error::invalid_input(format!("vrml: unexpected `{character}` token")));
            }
            _ => {
                let mut word = String::new();
                while index < chars.len() {
                    let next = chars[index];
                    if next.is_whitespace() || matches!(next, ',' | '{' | '}' | '[' | ']' | '#' | '"') {
                        break;
                    }
                    word.push(next);
                    index += 1;
                }
                tokens.push(VToken::Word(word));
            }
        }
    }
    Ok(tokens)
}

#[derive(Clone, Debug)]
struct VNode {
    kind: String,
    def: Option<String>,
    fields: BTreeMap<String, VValue>,
}

#[derive(Clone, Debug)]
enum VValue {
    Number(f32),
    Bool(bool),
    Str(String),
    Array(Vec<VValue>),
    Node(Box<VNode>),
    Null,
    Symbol,
}

struct VrmlParser {
    tokens: Vec<VToken>,
    pos: usize,
    defs: BTreeMap<String, VNode>,
    warnings: Vec<String>,
}

impl VrmlParser {
    fn new(tokens: Vec<VToken>) -> Self {
        Self { tokens, pos: 0, defs: BTreeMap::new(), warnings: Vec::new() }
    }

    fn peek(&self) -> Option<&VToken> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<VToken> {
        let token = self.tokens.get(self.pos).cloned();
        if token.is_some() {
            self.pos += 1;
        }
        token
    }

    fn next_word(&mut self, context: &str) -> Result<String, Error> {
        match self.next() {
            Some(VToken::Word(word)) => Ok(word),
            _ => Err(Error::invalid_input(format!("vrml: {context}: expected a word"))),
        }
    }

    fn expect(&mut self, expected: &VToken, context: &str) -> Result<(), Error> {
        match self.next() {
            Some(token) if &token == expected => Ok(()),
            _ => Err(Error::invalid_input(format!("vrml: {context}: unexpected token"))),
        }
    }

    fn peek_word(&self, word: &str) -> bool {
        matches!(self.peek(), Some(VToken::Word(value)) if value == word)
    }

    fn parse_node(&mut self) -> Result<VNode, Error> {
        if self.peek_word("DEF") {
            self.next();
            let name = self.next_word("DEF")?;
            let node = self.parse_node_body(Some(name.clone()))?;
            self.defs.insert(name, node.clone());
            return Ok(node);
        }
        if self.peek_word("USE") {
            self.next();
            let name = self.next_word("USE")?;
            return self.defs.get(&name).cloned().ok_or_else(|| Error::invalid_input(format!("vrml: USE references unknown DEF `{name}`")));
        }
        self.parse_node_body(None)
    }

    fn parse_node_body(&mut self, def: Option<String>) -> Result<VNode, Error> {
        let kind = self.next_word("node type")?;
        self.expect(&VToken::LBrace, &format!("node `{kind}`"))?;
        let mut fields = BTreeMap::new();
        loop {
            match self.peek() {
                Some(VToken::RBrace) => {
                    self.next();
                    break;
                }
                Some(VToken::Word(_)) => {
                    let field = self.next_word("field name")?;
                    if self.peek_word("IS") {
                        self.next();
                        let _ = self.next();
                        continue;
                    }
                    let value = self.parse_value()?;
                    // SF/MF numeric and string values may follow the field name as
                    // whitespace-separated sequences without brackets ("translation
                    // 0.2 0 0", "url \"a.png\" \"b.png\""). Collect them into one value.
                    let value = match value {
                        VValue::Number(_) | VValue::Str(_) => {
                            let mut values = vec![value];
                            loop {
                                match self.peek() {
                                    Some(VToken::Word(word))
                                        if matches!(values[0], VValue::Number(_)) && word.parse::<f32>().is_ok() =>
                                    {
                                        values.push(self.parse_value()?);
                                    }
                                    Some(VToken::Str(_)) if matches!(values[0], VValue::Str(_)) => {
                                        values.push(self.parse_value()?);
                                    }
                                    _ => break,
                                }
                            }
                            if values.len() == 1 {
                                values.pop().unwrap()
                            } else {
                                VValue::Array(values)
                            }
                        }
                        other => other,
                    };
                    fields.insert(field, value);
                }
                Some(_) => {
                    return Err(Error::invalid_input(format!("vrml: node `{kind}` has an unexpected token in its body")));
                }
                None => return Err(Error::invalid_input(format!("vrml: node `{kind}` is missing `}}`"))),
            }
        }
        Ok(VNode { kind, def, fields })
    }

    fn parse_value(&mut self) -> Result<VValue, Error> {
        match self.peek().cloned() {
            Some(VToken::LBracket) => {
                self.next();
                let mut values = Vec::new();
                loop {
                    match self.peek() {
                        Some(VToken::RBracket) => {
                            self.next();
                            break;
                        }
                        Some(_) => values.push(self.parse_value()?),
                        None => return Err(Error::invalid_input("vrml: missing `]`")),
                    }
                }
                Ok(VValue::Array(values))
            }
            Some(VToken::Str(text)) => {
                self.next();
                Ok(VValue::Str(text))
            }
            Some(VToken::Word(word)) => {
                if word == "TRUE" {
                    self.next();
                    return Ok(VValue::Bool(true));
                }
                if word == "FALSE" {
                    self.next();
                    return Ok(VValue::Bool(false));
                }
                if word == "NULL" {
                    self.next();
                    return Ok(VValue::Null);
                }
                let next_is_brace = matches!(self.tokens.get(self.pos + 1), Some(VToken::LBrace));
                if word == "DEF" || word == "USE" || next_is_brace {
                    return self.parse_node().map(|node| VValue::Node(Box::new(node)));
                }
                self.next();
                if let Ok(number) = word.parse::<f32>() {
                    if !number.is_finite() {
                        return Err(Error::invalid_input(format!("vrml: number `{word}` is not finite")));
                    }
                    Ok(VValue::Number(number))
                } else {
                    Ok(VValue::Symbol)
                }
            }
            Some(_) => Err(Error::invalid_input("vrml: unexpected token in value position")),
            None => Err(Error::invalid_input("vrml: unexpected end of file in value position")),
        }
    }

    fn skip_balanced(&mut self, open: VToken, close: VToken, context: &str) -> Result<(), Error> {
        self.expect(&open, context)?;
        let mut depth = 1usize;
        while let Some(token) = self.next() {
            if token == open {
                depth += 1;
            } else if token == close {
                depth -= 1;
                if depth == 0 {
                    return Ok(());
                }
            }
        }
        Err(Error::invalid_input(format!("vrml: {context}: missing closing delimiter")))
    }

    fn parse_scene(&mut self) -> Result<Vec<VNode>, Error> {
        let mut roots = Vec::new();
        while self.peek().is_some() {
            if self.peek_word("PROTO") {
                self.next();
                let name = self.next_word("PROTO")?;
                if matches!(self.peek(), Some(VToken::LBracket)) {
                    self.skip_balanced(VToken::LBracket, VToken::RBracket, "PROTO interface")?;
                }
                if matches!(self.peek(), Some(VToken::LBrace)) {
                    self.skip_balanced(VToken::LBrace, VToken::RBrace, "PROTO body")?;
                }
                self.warnings.push(format!("vrml: PROTO `{name}` is not imported"));
            } else if self.peek_word("EXTERNPROTO") {
                self.next();
                let name = self.next_word("EXTERNPROTO")?;
                if matches!(self.peek(), Some(VToken::LBracket)) {
                    self.skip_balanced(VToken::LBracket, VToken::RBracket, "EXTERNPROTO interface")?;
                }
                // Consume the URL string/array that follows the interface.
                match self.peek() {
                    Some(VToken::Str(_)) => { self.next(); }
                    Some(VToken::LBracket) => { self.skip_balanced(VToken::LBracket, VToken::RBracket, "EXTERNPROTO url")?; }
                    _ => {}
                }
                self.warnings.push(format!("vrml: EXTERNPROTO `{name}` is not imported"));
            } else if self.peek_word("ROUTE") {
                self.next();
                for _ in 0..4 {
                    if self.next().is_none() {
                        break;
                    }
                }
                self.warnings.push("vrml: ROUTE event bindings are not imported".into());
            } else {
                roots.push(self.parse_node()?);
            }
        }
        Ok(roots)
    }
}

fn parse_vrml_scene(text: &str, strict: bool) -> Result<WebScene, Error> {
    let tokens = tokenize_vrml(text)?;
    let mut parser = VrmlParser::new(tokens);
    let roots = parser.parse_scene()?;
    let mut warnings = parser.warnings;
    let mut shapes = Vec::new();
    let mut converter = VrmlConverter { shapes: &mut shapes, warnings: &mut warnings, shape_counter: 0, material_counter: 0, strict };
    for root in &roots {
        converter.convert(root, identity_transform(), 0)?;
    }
    Ok(WebScene { tag: "vrml", shapes, warnings })
}

struct VrmlConverter<'a> {
    shapes: &'a mut Vec<WebShape>,
    warnings: &'a mut Vec<String>,
    shape_counter: usize,
    material_counter: usize,
    strict: bool,
}

impl<'a> VrmlConverter<'a> {
    fn convert(&mut self, node: &VNode, parent: Transform, depth: usize) -> Result<(), Error> {
        if depth > 64 {
            return Err(Error::invalid_input("vrml: scene graph nesting exceeds 64 levels"));
        }
        let kind = node.kind.to_ascii_lowercase();
        match kind.as_str() {
            "transform" => {
                let context = node.def.as_ref().map(|name| format!("vrml: Transform `{name}`")).unwrap_or_else(|| "vrml: Transform".to_string());
                let translation = node_vec3(node, "translation", [0.0; 3], &context)?;
                let rotation = node_vec4(node, "rotation", [0.0, 0.0, 1.0, 0.0], &context)?;
                let scale = node_vec3(node, "scale", [1.0; 3], &context)?;
                let center = node_vec3(node, "center", [0.0; 3], &context)?;
                let scale_orientation = node_vec4(node, "scaleOrientation", [0.0, 0.0, 1.0, 0.0], &context)?;
                let local = node_transform(translation, rotation, scale, center, scale_orientation, &context)?;
                let world = compose_transform(&parent, &local);
                for child in vnode_children(node, "children") {
                    self.convert(child, world, depth + 1)?;
                }
            }
            "group" | "collision" | "anchor" | "billboard" => {
                for child in vnode_children(node, "children") {
                    self.convert(child, parent, depth + 1)?;
                }
            }
            "switch" => {
                let choice = node_number(node, "whichChoice", -1.0).round() as i32;
                let children = vnode_children(node, "choice");
                if choice < 0 {
                    self.warnings.push("vrml: Switch with whichChoice < 0 hides all children".into());
                } else if let Some(child) = children.get(choice as usize) {
                    self.convert(child, parent, depth + 1)?;
                } else {
                    self.warnings.push(format!("vrml: Switch whichChoice {choice} is out of range"));
                }
            }
            "lod" => {
                let levels = vnode_children(node, "level");
                if levels.len() > 1 {
                    self.warnings.push(format!("vrml: LOD has {} levels; only the first is imported", levels.len()));
                }
                if let Some(first) = levels.first() {
                    self.convert(first, parent, depth + 1)?;
                }
            }
            "shape" => self.parse_shape(node, parent)?,
            "inline" => self.warnings.push("vrml: Inline nodes are not imported".into()),
            "worldinfo" | "viewpoint" | "navigationinfo" | "background" | "fog" | "directionallight" | "pointlight" | "spotlight" | "sound" | "script" | "proximitysensor" | "timesensor" | "planesensor" | "cylindersensor" | "touchsensor" | "spheresensor" | "visibilitysensor" => {}
            "material" | "appearance" | "imagetexture" | "texturetransform" | "coordinate" | "texturecoordinate" | "normal" | "color" | "indexedfaceset" | "box" | "sphere" | "cylinder" | "cone" => {}
            other => self.warnings.push(format!("vrml: node `{}` is not mapped", other)),
        }
        Ok(())
    }

    fn parse_shape(&mut self, node: &VNode, world: Transform) -> Result<(), Error> {
        self.shape_counter += 1;
        let name = node.def.clone().unwrap_or_else(|| format!("Shape_{}", self.shape_counter));
        let appearance = vnode_field_node(node, "appearance");
        let (mut material, uv_transform) = self.parse_appearance(appearance)?;
        let geometry_node = vnode_field_node(node, "geometry");
        let Some(geometry_node) = geometry_node else {
            self.warnings.push(format!("vrml: Shape `{name}` has no geometry and was skipped"));
            return Ok(());
        };
        let kind = geometry_node.kind.to_ascii_lowercase();
        let mesh = match self.parse_geometry(geometry_node, &kind)? {
            Some(mesh) => mesh,
            None => {
                self.warnings.push(format!("vrml: geometry `{}` is not mapped", geometry_node.kind));
                return Ok(());
            }
        };
        if material.name.trim().is_empty() {
            self.material_counter += 1;
            material.name = format!("vrml_material_{}", self.material_counter);
        }
        self.shapes.push(WebShape { name, transform: world, material, mesh, uv_transform });
        Ok(())
    }

    fn parse_appearance(&mut self, node: Option<&VNode>) -> Result<(WebMaterial, Option<[f32; 6]>), Error> {
        let mut material = WebMaterial::default();
        let mut uv_transform = None;
        let Some(node) = node else { return Ok((material, uv_transform)) };
        if node.kind.eq_ignore_ascii_case("appearance") {
            if let Some(material_node) = vnode_field_node(node, "material") {
                if let Some(def_name) = material_node.def.clone() {
                    material.name = def_name;
                }
                material.diffuse = node_vec3(material_node, "diffuseColor", [0.8, 0.8, 0.8], "vrml: Material")?;
                material.transparency = node_number(material_node, "transparency", 0.0);
                material.shininess = node_number(material_node, "shininess", 0.0);
            }
            if let Some(texture_node) = vnode_field_node(node, "texture") {
                material.texture_urls = vnode_strings(texture_node, "url");
            }
            if let Some(transform_node) = vnode_field_node(node, "textureTransform") {
                let center = node_vec2(transform_node, "center", [0.0, 0.0], "vrml: TextureTransform")?;
                let rotation = node_number(transform_node, "rotation", 0.0);
                let scale = node_vec2(transform_node, "scale", [1.0, 1.0], "vrml: TextureTransform")?;
                let translation = node_vec2(transform_node, "translation", [0.0, 0.0], "vrml: TextureTransform")?;
                uv_transform = Some(texture_transform_matrix(center, rotation, scale, translation));
            }
        }
        Ok((material, uv_transform))
    }

    fn parse_geometry(&mut self, node: &VNode, kind: &str) -> Result<Option<WebMesh>, Error> {
        match kind {
            "indexedfaceset" => self.parse_indexed_face_set(node).map(Some),
            "box" => {
                let size = node_vec3(node, "size", [2.0, 2.0, 2.0], "vrml: Box")?;
                if size.iter().any(|value| *value <= 0.0) {
                    return Err(Error::invalid_input("vrml: Box size must be positive"));
                }
                Ok(Some(box_mesh(size)))
            }
            "sphere" => {
                let radius = node_number(node, "radius", 1.0);
                if radius <= 0.0 {
                    return Err(Error::invalid_input("vrml: Sphere radius must be positive"));
                }
                Ok(Some(sphere_mesh(radius)))
            }
            "cylinder" => {
                let radius = node_number(node, "radius", 1.0);
                let height = node_number(node, "height", 2.0);
                if radius <= 0.0 || height <= 0.0 {
                    return Err(Error::invalid_input("vrml: Cylinder radius and height must be positive"));
                }
                let top = node_bool(node, "top", true);
                let bottom = node_bool(node, "bottom", true);
                Ok(Some(cylinder_mesh(radius, height, top, bottom)))
            }
            "cone" => {
                let radius = node_number(node, "bottomRadius", 1.0);
                let height = node_number(node, "height", 2.0);
                if radius <= 0.0 || height <= 0.0 {
                    return Err(Error::invalid_input("vrml: Cone bottomRadius and height must be positive"));
                }
                let bottom = node_bool(node, "bottom", true);
                Ok(Some(cone_mesh(radius, height, bottom)))
            }
            _ => Ok(None),
        }
    }

    fn parse_indexed_face_set(&mut self, node: &VNode) -> Result<WebMesh, Error> {
        let coord_node = vnode_field_node(node, "coord").ok_or_else(|| Error::invalid_input("vrml: IndexedFaceSet is missing coord"))?;
        let positions_raw = vnode_numbers(coord_node, "point");
        if positions_raw.len() % 3 != 0 {
            return Err(Error::invalid_input("vrml: Coordinate.point must have a multiple of three numbers"));
        }
        let positions: Vec<[f32; 3]> = positions_raw.chunks_exact(3).map(|chunk| [chunk[0], chunk[1], chunk[2]]).collect();
        let coord_index_raw = vnode_numbers(node, "coordIndex");
        let coord_index = numbers_to_indices(&coord_index_raw, "vrml: IndexedFaceSet.coordIndex")?;
        let coord_polygons = split_faces(&coord_index);
        if vnode_field_node(node, "color").is_some() || node.fields.contains_key("colorIndex") {
            self.warnings.push("vrml: IndexedFaceSet Color nodes are not mapped; material colour is used".into());
        }

        let mut texcoords: Option<Vec<[f32; 2]>> = None;
        if let Some(tex_node) = vnode_field_node(node, "texCoord") {
            let raw = vnode_numbers(tex_node, "point");
            if raw.len() % 2 != 0 {
                return Err(Error::invalid_input("vrml: TextureCoordinate.point must have an even number of numbers"));
            }
            texcoords = Some(raw.chunks_exact(2).map(|chunk| [chunk[0], chunk[1]]).collect());
        }
        let texcoord_groups = if texcoords.is_some() {
            if node.fields.contains_key("texCoordIndex") {
                let raw = vnode_numbers(node, "texCoordIndex");
                let values = numbers_to_indices(&raw, "vrml: IndexedFaceSet.texCoordIndex")?;
                align_corner_indices(&values, &coord_polygons, true, false, "vrml", self.strict, self.warnings)?
            } else if texcoords.as_ref().is_some_and(|uvs| uvs.len() == positions.len()) {
                Some(coord_polygons.clone())
            } else {
                self.warnings.push("vrml: TextureCoordinate count differs from Coordinate count and texCoordIndex is absent; UVs were ignored".into());
                None
            }
        } else {
            None
        };

        let mut normals: Option<Vec<[f32; 3]>> = None;
        if let Some(normal_node) = vnode_field_node(node, "normal") {
            let raw = vnode_numbers(normal_node, "vector");
            if raw.len() % 3 != 0 {
                return Err(Error::invalid_input("vrml: Normal.vector must have a multiple of three numbers"));
            }
            normals = Some(raw.chunks_exact(3).map(|chunk| [chunk[0], chunk[1], chunk[2]]).collect());
        }
        let normal_per_vertex = node_bool(node, "normalPerVertex", true);
        let normal_groups = if normals.is_some() {
            if node.fields.contains_key("normalIndex") {
                let raw = vnode_numbers(node, "normalIndex");
                let values = numbers_to_indices(&raw, "vrml: IndexedFaceSet.normalIndex")?;
                align_corner_indices(&values, &coord_polygons, normal_per_vertex, true, "vrml", self.strict, self.warnings)?
            } else if normal_per_vertex && normals.as_ref().is_some_and(|list| list.len() == positions.len()) {
                Some(coord_polygons.clone())
            } else {
                self.warnings.push("vrml: Normal count differs from Coordinate count and normalIndex is absent; normals were ignored".into());
                None
            }
        } else {
            None
        };

        build_indexed_mesh(
            "vrml",
            &positions,
            &coord_polygons,
            texcoords.as_deref(),
            texcoord_groups.as_deref(),
            normals.as_deref(),
            normal_groups.as_deref(),
            self.strict,
            self.warnings,
        )
    }
}

fn numbers_to_indices(values: &[f32], context: &str) -> Result<Vec<i64>, Error> {
    values
        .iter()
        .map(|value| {
            if !value.is_finite() || (value - value.round()).abs() > 1.0e-4 {
                return Err(Error::invalid_input(format!("{context}: `{value}` is not an integer")));
            }
            Ok(value.round() as i64)
        })
        .collect()
}

fn vnode_field_node<'a>(node: &'a VNode, field: &str) -> Option<&'a VNode> {
    match node.fields.get(field) {
        Some(VValue::Node(child)) => Some(child),
        Some(VValue::Array(values)) => values.iter().find_map(|value| match value {
            VValue::Node(child) => Some(child.as_ref()),
            _ => None,
        }),
        _ => None,
    }
}

fn vnode_children<'a>(node: &'a VNode, field: &str) -> Vec<&'a VNode> {
    fn collect<'a>(value: &'a VValue, out: &mut Vec<&'a VNode>) {
        match value {
            VValue::Node(child) => out.push(child.as_ref()),
            VValue::Array(values) => {
                for item in values {
                    collect(item, out);
                }
            }
            _ => {}
        }
    }
    let mut result = Vec::new();
    if let Some(value) = node.fields.get(field) {
        collect(value, &mut result);
    }
    result
}

fn vnode_numbers(node: &VNode, field: &str) -> Vec<f32> {
    fn collect(value: &VValue, out: &mut Vec<f32>) {
        match value {
            VValue::Number(number) => out.push(*number),
            VValue::Array(values) => {
                for item in values {
                    collect(item, out);
                }
            }
            _ => {}
        }
    }
    let mut result = Vec::new();
    if let Some(value) = node.fields.get(field) {
        collect(value, &mut result);
    }
    result
}

fn vnode_strings(node: &VNode, field: &str) -> Vec<String> {
    fn collect(value: &VValue, out: &mut Vec<String>) {
        match value {
            VValue::Str(text) => out.push(text.clone()),
            VValue::Array(values) => {
                for item in values {
                    collect(item, out);
                }
            }
            _ => {}
        }
    }
    let mut result = Vec::new();
    if let Some(value) = node.fields.get(field) {
        collect(value, &mut result);
    }
    result
}

fn node_number(node: &VNode, field: &str, default: f32) -> f32 {
    vnode_numbers(node, field).first().copied().unwrap_or(default)
}

fn node_bool(node: &VNode, field: &str, default: bool) -> bool {
    match node.fields.get(field) {
        Some(VValue::Bool(value)) => *value,
        Some(VValue::Number(value)) => *value != 0.0,
        _ => default,
    }
}

fn node_vec2(node: &VNode, field: &str, default: [f32; 2], context: &str) -> Result<[f32; 2], Error> {
    let values = vnode_numbers(node, field);
    if values.is_empty() {
        return Ok(default);
    }
    if values.len() != 2 {
        return Err(Error::invalid_input(format!("{context}.{field}: expected 2 numbers, found {}", values.len())));
    }
    if !values.iter().all(|value| value.is_finite()) {
        return Err(Error::invalid_input(format!("{context}.{field}: non-finite value")));
    }
    Ok([values[0], values[1]])
}

fn node_vec3(node: &VNode, field: &str, default: [f32; 3], context: &str) -> Result<[f32; 3], Error> {
    let values = vnode_numbers(node, field);
    if values.is_empty() {
        return Ok(default);
    }
    if values.len() != 3 {
        return Err(Error::invalid_input(format!("{context}.{field}: expected 3 numbers, found {}", values.len())));
    }
    if !values.iter().all(|value| value.is_finite()) {
        return Err(Error::invalid_input(format!("{context}.{field}: non-finite value")));
    }
    Ok([values[0], values[1], values[2]])
}

fn node_vec4(node: &VNode, field: &str, default: [f32; 4], context: &str) -> Result<[f32; 4], Error> {
    let values = vnode_numbers(node, field);
    if values.is_empty() {
        return Ok(default);
    }
    if values.len() != 4 {
        return Err(Error::invalid_input(format!("{context}.{field}: expected 4 numbers, found {}", values.len())));
    }
    if !values.iter().all(|value| value.is_finite()) {
        return Err(Error::invalid_input(format!("{context}.{field}: non-finite value")));
    }
    Ok([values[0], values[1], values[2], values[3]])
}