//! Native Neutral File Format (`.nff`) scene importer.
//!
//! Supports the classic Haines/SPD ray-tracing dialect (`f` surface, `p`
//! polygons, `pp` polygonal patches, `s` spheres and `c` cones/cylinders) and
//! the indexed `vertices N` + `triangle`/`quad`/`polygon` dialect. Primitive
//! coordinates are already in the document's right-handed Y-up millimetre
//! space; consecutive primitives sharing the active `f` surface become one
//! static object. Cameras, lights, background and volumetric/CSG entities are
//! not mapped.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use geometry::Affine3;
use media_mesh::{ImportReport, Mesh, MeshDocument, VertexId};
use media_types::Error;

use crate::static_util::{StaticMaterialSpec, add_static_material, dedupe_name, resource_map, srgb_rgba_to_linear};

const DEFAULT_SURFACE: Surface = Surface {
    rgb: [0.8, 0.8, 0.8],
    kd: 0.8,
    ks: 0.0,
    shine: 1.0,
    transparency: 0.0,
};

#[derive(Clone, Copy, Debug)]
struct Surface {
    rgb: [f32; 3],
    kd: f32,
    ks: f32,
    shine: f32,
    transparency: f32,
}

impl Surface {
    fn key(&self) -> String {
        format!(
            "{:.6}:{:.6}:{:.6}:{:.6}:{:.6}:{:.6}:{:.6}:{:.6}",
            self.rgb[0], self.rgb[1], self.rgb[2], self.kd, self.ks, self.shine, self.transparency, 1.0 - self.transparency
        )
    }
}

struct Primitive {
    positions: Vec<[f32; 3]>,
    triangles: Vec<[usize; 3]>,
}

struct Group {
    surface_key: String,
    slot: u16,
    name: String,
    mesh: Mesh,
    vertex_map: BTreeMap<[u32; 3], VertexId>,
    face_count: usize,
}

struct Context {
    document: MeshDocument,
    report: ImportReport,
    material_cache: BTreeMap<String, u16>,
    material_counter: usize,
    used_definitions: BTreeSet<String>,
    used_objects: BTreeSet<String>,
    group_counter: usize,
    emitted_faces: usize,
    warned: BTreeSet<String>,
}

fn strip_comments(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut index = 0usize;
    let mut block = false;
    while index < chars.len() {
        let ch = chars[index];
        if block {
            if ch == '*' && index + 1 < chars.len() && chars[index + 1] == '/' {
                block = false;
                index += 2;
                continue;
            }
            if ch == '\n' {
                out.push('\n');
            }
            index += 1;
            continue;
        }
        if ch == '/' && index + 1 < chars.len() && chars[index + 1] == '*' {
            block = true;
            index += 2;
            continue;
        }
        if ch == '#' {
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
            continue;
        }
        out.push(ch);
        index += 1;
    }
    out
}

fn parse_f32(token: &str, context: &str) -> Result<f32, Error> {
    let value = token
        .parse::<f32>()
        .map_err(|_| Error::invalid_input(format!("nff: {context} value `{token}` is not a number")))?;
    if !value.is_finite() {
        return Err(Error::invalid_input(format!("nff: {context} value `{token}` is not finite")));
    }
    Ok(value)
}

fn parse_numbers(tokens: &[&str], context: &str) -> Result<Vec<f32>, Error> {
    tokens.iter().map(|token| parse_f32(token, context)).collect()
}

fn parse_i32(token: &str, context: &str) -> Result<usize, Error> {
    let value = token
        .parse::<i32>()
        .map_err(|_| Error::invalid_input(format!("nff: {context} value `{token}` is not an integer")))?;
    if value < 0 {
        return Err(Error::invalid_input(format!("nff: {context} value `{token}` is negative")));
    }
    Ok(value as usize)
}

fn surface_slot(context: &mut Context, surface: &Surface) -> Result<u16, Error> {
    let key = surface.key();
    if let Some(slot) = context.material_cache.get(&key) {
        return Ok(*slot);
    }
    context.material_counter += 1;
    let name = format!("nff_material_{}", context.material_counter);
    let base_linear = srgb_rgba_to_linear(surface.rgb, (1.0 - surface.transparency).clamp(0.0, 1.0));
    let shine_factor = (surface.shine.max(0.0) / 64.0).clamp(0.0, 1.0);
    let roughness = (1.0 - 0.8 * shine_factor - 0.15 * surface.ks.clamp(0.0, 1.0)).clamp(0.04, 1.0);
    let slot = add_static_material(
        &mut context.document,
        &mut context.report,
        &BTreeMap::new(),
        &StaticMaterialSpec {
            name: &name,
            base_linear,
            roughness,
            double_sided: surface.transparency > 0.0,
            texture_uri: None,
        },
    )?;
    context.material_cache.insert(key, slot);
    Ok(slot)
}

fn flush_group(context: &mut Context, group: &mut Option<Group>) -> Result<(), Error> {
    let Some(group) = group.take() else {
        return Ok(());
    };
    if group.face_count == 0 {
        return Ok(());
    }
    let definition_name = dedupe_name(&group.name, &context.used_definitions);
    context.used_definitions.insert(definition_name.clone());
    let object_name = dedupe_name(&group.name, &context.used_objects);
    context.used_objects.insert(object_name.clone());
    let definition = context.document.add_definition(&definition_name, group.mesh)?;
    context.document.add_object(&object_name, definition, Affine3::IDENTITY)?;
    Ok(())
}

fn ensure_group<'a>(
    context: &mut Context,
    group: &'a mut Option<Group>,
    surface: &Surface,
) -> Result<&'a mut Group, Error> {
    let key = surface.key();
    if group.as_ref().is_none_or(|existing| existing.surface_key != key) {
        flush_group(context, group)?;
        let slot = surface_slot(context, surface)?;
        context.group_counter += 1;
        *group = Some(Group {
            surface_key: key,
            slot,
            name: format!("nff_surface_{}", context.group_counter),
            mesh: Mesh::new(),
            vertex_map: BTreeMap::new(),
            face_count: 0,
        });
    }
    Ok(group.as_mut().unwrap())
}

fn add_primitive(context: &mut Context, group: &mut Option<Group>, surface: &Surface, primitive: &Primitive) -> Result<(), Error> {
    if primitive.positions.is_empty() || primitive.triangles.is_empty() {
        return Ok(());
    }
    let target = ensure_group(context, group, surface)?;
    let mut map = Vec::with_capacity(primitive.positions.len());
    for position in &primitive.positions {
        if !position.iter().all(|value| value.is_finite()) {
            return Err(Error::invalid_input("nff: primitive has a non-finite vertex"));
        }
        let key = [position[0].to_bits(), position[1].to_bits(), position[2].to_bits()];
        let id = if let Some(existing) = target.vertex_map.get(&key) {
            *existing
        } else {
            let id = target.mesh.add_vertex(*position);
            target.vertex_map.insert(key, id);
            id
        };
        map.push(id);
    }
    for triangle in &primitive.triangles {
        let ids = [map[triangle[0]], map[triangle[1]], map[triangle[2]]];
        if ids[0] == ids[1] || ids[1] == ids[2] || ids[0] == ids[2] {
            context.report.warnings.push(format!("nff: object `{}` skipped a degenerate triangle", target.name));
            continue;
        }
        let face = target
            .mesh
            .add_face(&ids)
            .map_err(|error| Error::invalid_input(format!("nff: object `{}`: {}", target.name, error.message)))?;
        target.mesh.set_material(face, target.slot)?;
        target.face_count += 1;
        context.emitted_faces += 1;
    }
    Ok(())
}

fn polygon_primitive(positions: Vec<[f32; 3]>) -> Primitive {
    let triangles = if positions.len() < 3 {
        Vec::new()
    } else {
        (1..positions.len() - 1).map(|index| [0, index, index + 1]).collect()
    };
    Primitive { positions, triangles }
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale_vec(v: [f32; 3], s: f32) -> [f32; 3] {
    [v[0] * s, v[1] * s, v[2] * s]
}

fn normalize_vec(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let length = dot(v, v).sqrt();
    if length.is_finite() && length > 1.0e-12 {
        scale_vec(v, 1.0 / length)
    } else {
        fallback
    }
}

/// Orients a triangle so its geometric normal points away from `reference`.
fn orient_outward(positions: &[[f32; 3]], triangle: &mut [usize; 3], reference: [f32; 3]) {
    let a = positions[triangle[0]];
    let b = positions[triangle[1]];
    let c = positions[triangle[2]];
    let normal = cross(sub(b, a), sub(c, a));
    let centroid = scale_vec(add(add(a, b), c), 1.0 / 3.0);
    if dot(normal, sub(centroid, reference)) < 0.0 {
        triangle.swap(1, 2);
    }
}

fn sphere_primitive(center: [f32; 3], radius: f32) -> Primitive {
    let segments = 16usize;
    let rings = 10usize;
    let mut positions = Vec::new();
    positions.push(add(center, [0.0, radius, 0.0]));
    let top = 0usize;
    let mut rows = Vec::new();
    for ring in 1..rings {
        let theta = std::f32::consts::PI * ring as f32 / rings as f32;
        let mut row = Vec::new();
        for segment in 0..segments {
            let phi = std::f32::consts::TAU * segment as f32 / segments as f32;
            positions.push([
                center[0] + radius * theta.sin() * phi.cos(),
                center[1] + radius * theta.cos(),
                center[2] + radius * theta.sin() * phi.sin(),
            ]);
            row.push(positions.len() - 1);
        }
        rows.push(row);
    }
    positions.push(add(center, [0.0, -radius, 0.0]));
    let bottom = positions.len() - 1;
    let mut triangles = Vec::new();
    for segment in 0..segments {
        let next = (segment + 1) % segments;
        let mut triangle = [top, rows[0][segment], rows[0][next]];
        orient_outward(&positions, &mut triangle, center);
        triangles.push(triangle);
        for ring in 0..rows.len() - 1 {
            let a = rows[ring][segment];
            let b = rows[ring][next];
            let c = rows[ring + 1][segment];
            let d = rows[ring + 1][next];
            for mut triangle in [[a, c, b], [b, c, d]] {
                orient_outward(&positions, &mut triangle, center);
                triangles.push(triangle);
            }
        }
        let mut triangle = [bottom, rows[rows.len() - 1][next], rows[rows.len() - 1][segment]];
        orient_outward(&positions, &mut triangle, center);
        triangles.push(triangle);
    }
    Primitive { positions, triangles }
}

fn cone_primitive(base: [f32; 3], base_radius: f32, apex: [f32; 3], apex_radius: f32) -> Primitive {
    let axis = sub(apex, base);
    let length = dot(axis, axis).sqrt();
    let direction = normalize_vec(axis, [0.0, 1.0, 0.0]);
    let helper = if direction[1].abs() < 0.9 { [0.0, 1.0, 0.0] } else { [1.0, 0.0, 0.0] };
    let u = normalize_vec(cross(direction, helper), [1.0, 0.0, 0.0]);
    let v = normalize_vec(cross(direction, u), [0.0, 0.0, 1.0]);
    let segments = 16usize;
    let mut positions = Vec::new();
    let mut base_ring = Vec::new();
    let mut apex_ring = Vec::new();
    let apex_single = apex_radius.abs() <= 1.0e-6;
    let base_single = base_radius.abs() <= 1.0e-6;
    let ring_point = |origin: [f32; 3], radius: f32, segment: usize| -> [f32; 3] {
        let angle = std::f32::consts::TAU * segment as f32 / segments as f32;
        let (sin, cos) = angle.sin_cos();
        add(origin, add(scale_vec(u, radius * cos), scale_vec(v, radius * sin)))
    };
    if base_single {
        positions.push(base);
        base_ring = vec![0; segments];
    } else {
        for segment in 0..segments {
            positions.push(ring_point(base, base_radius, segment));
            base_ring.push(positions.len() - 1);
        }
    }
    if apex_single {
        positions.push(apex);
        apex_ring = vec![positions.len() - 1; segments];
    } else {
        for segment in 0..segments {
            positions.push(ring_point(apex, apex_radius, segment));
            apex_ring.push(positions.len() - 1);
        }
    }
    let axis_reference = |point: [f32; 3]| -> [f32; 3] {
        let t = if length > 1.0e-12 { dot(sub(point, base), direction) / length } else { 0.0 };
        add(base, scale_vec(direction, t * length))
    };
    let mut triangles = Vec::new();
    for segment in 0..segments {
        let next = (segment + 1) % segments;
        let b0 = base_ring[segment];
        let b1 = base_ring[next];
        let a0 = apex_ring[segment];
        let a1 = apex_ring[next];
        let candidates: Vec<[usize; 3]> = if base_single {
            vec![[b0, a0, a1]]
        } else if apex_single {
            vec![[b0, b1, a0]]
        } else {
            vec![[b0, b1, a1], [b0, a1, a0]]
        };
        for mut triangle in candidates {
            let centroid = scale_vec(
                add(add(positions[triangle[0]], positions[triangle[1]]), positions[triangle[2]]),
                1.0 / 3.0,
            );
            orient_outward(&positions, &mut triangle, axis_reference(centroid));
            triangles.push(triangle);
        }
    }
    Primitive { positions, triangles }
}

fn parse_polygon(tokens: &[&str], patch: bool, strict: bool, line_number: usize) -> Result<Primitive, Error> {
    let context = format!("line {line_number} polygon");
    if tokens.is_empty() {
        return Err(Error::invalid_input(format!("nff: line {line_number}: polygon is missing its vertex count")));
    }
    let count = parse_i32(tokens[0], &context)?;
    if count < 3 {
        return Err(Error::invalid_input(format!("nff: line {line_number}: polygon has fewer than three vertices")));
    }
    let stride = if patch { 6 } else { 3 };
    let expected = 1 + count * stride;
    if tokens.len() < expected {
        return Err(Error::invalid_input(format!(
            "nff: line {line_number}: polygon declares {count} vertices but only {} value(s) follow",
            tokens.len().saturating_sub(1)
        )));
    }
    if tokens.len() > expected && strict {
        return Err(Error::invalid_input(format!(
            "nff: line {line_number}: polygon has {} extra value(s)",
            tokens.len() - expected
        )));
    }
    let numbers = parse_numbers(&tokens[1..expected], &context)?;
    let mut positions = Vec::with_capacity(count);
    for index in 0..count {
        let offset = index * stride;
        positions.push([numbers[offset], numbers[offset + 1], numbers[offset + 2]]);
    }
    Ok(polygon_primitive(positions))
}

fn parse_surface(tokens: &[&str], line_number: usize) -> Result<Surface, Error> {
    if tokens.len() < 8 {
        return Err(Error::invalid_input(format!(
            "nff: line {line_number}: surface `f` expects 8 values, found {}",
            tokens.len()
        )));
    }
    let values = parse_numbers(&tokens[..8], &format!("line {line_number} surface"))?;
    let shine = values[5];
    let transparency = values[6].clamp(0.0, 1.0);
    Ok(Surface {
        rgb: [values[0].clamp(0.0, 1.0), values[1].clamp(0.0, 1.0), values[2].clamp(0.0, 1.0)],
        kd: values[3].clamp(0.0, 1.0),
        ks: values[4].clamp(0.0, 1.0),
        shine: if shine.is_finite() && shine >= 1.0 { shine } else { 1.0 },
        transparency,
    })
}

fn add_block_polygon(
    context: &mut Context,
    group: &mut Option<Group>,
    surface: &Surface,
    block_vertices: &[[f32; 3]],
    indices: &[usize],
    _strict: bool,
    line_number: usize,
) -> Result<(), Error> {
    if indices.len() < 3 {
        return Err(Error::invalid_input(format!(
            "nff: line {line_number}: indexed polygon has fewer than three vertices"
        )));
    }
    let mut positions = Vec::with_capacity(indices.len());
    for &index in indices {
        if index >= block_vertices.len() {
            return Err(Error::invalid_input(format!(
                "nff: line {line_number}: polygon index {index} is outside the {}-vertex block",
                block_vertices.len()
            )));
        }
        positions.push(block_vertices[index]);
    }
    let primitive = polygon_primitive(positions);
    add_primitive(context, group, surface, &primitive)
}

/// Imports one Neutral File Format `.nff` scene into a fresh project.
pub(crate) fn import_nff_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let text = std::str::from_utf8(bytes)
        .map_err(|error| Error::invalid_input(format!("nff: file is not UTF-8: {error}")))?;
    let text = strip_comments(text.strip_prefix('\u{feff}').unwrap_or(text));
    let lines: Vec<String> = text.lines().map(|line| line.trim().to_string()).collect();
    let _map = resource_map(root, resources);
    let mut context = Context {
        document: MeshDocument::new(),
        report: ImportReport::default(),
        material_cache: BTreeMap::new(),
        material_counter: 0,
        used_definitions: BTreeSet::new(),
        used_objects: BTreeSet::new(),
        group_counter: 0,
        emitted_faces: 0,
        warned: BTreeSet::new(),
    };
    let mut surface = DEFAULT_SURFACE;
    let mut group: Option<Group> = None;
    let mut block_vertices: Vec<[f32; 3]> = Vec::new();

    let mut index = 0usize;
    while index < lines.len() {
        let line_number = index + 1;
        let line = &lines[index];
        index += 1;
        if line.is_empty() {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        let command = tokens[0].to_ascii_lowercase();
        let rest = &tokens[1..];
        match command.as_str() {
            "v" | "b" | "l" => {}
            "f" => {
                surface = parse_surface(rest, line_number)?;
            }
            "p" => {
                let primitive = parse_polygon(rest, false, strict, line_number)?;
                add_primitive(&mut context, &mut group, &surface, &primitive)?;
            }
            "pp" => {
                let primitive = parse_polygon(rest, true, strict, line_number)?;
                add_primitive(&mut context, &mut group, &surface, &primitive)?;
            }
            "s" => {
                if rest.len() < 4 {
                    return Err(Error::invalid_input(format!(
                        "nff: line {line_number}: sphere expects 4 values, found {}",
                        rest.len()
                    )));
                }
                let values = parse_numbers(&rest[..4], &format!("line {line_number} sphere"))?;
                if values[3] <= 0.0 {
                    return Err(Error::invalid_input(format!("nff: line {line_number}: sphere radius must be positive")));
                }
                let primitive = sphere_primitive([values[0], values[1], values[2]], values[3]);
                add_primitive(&mut context, &mut group, &surface, &primitive)?;
            }
            "c" => {
                if rest.len() < 8 {
                    return Err(Error::invalid_input(format!(
                        "nff: line {line_number}: cone expects 8 values, found {}",
                        rest.len()
                    )));
                }
                let values = parse_numbers(&rest[..8], &format!("line {line_number} cone"))?;
                if values[3] < 0.0 || values[7] < 0.0 {
                    return Err(Error::invalid_input(format!("nff: line {line_number}: cone radius is negative")));
                }
                let primitive = cone_primitive(
                    [values[0], values[1], values[2]],
                    values[3],
                    [values[4], values[5], values[6]],
                    values[7],
                );
                add_primitive(&mut context, &mut group, &surface, &primitive)?;
            }
            "vertices" => {
                if rest.len() != 1 {
                    return Err(Error::invalid_input(format!(
                        "nff: line {line_number}: `vertices` expects one count"
                    )));
                }
                let count = parse_i32(rest[0], &format!("line {line_number} vertices"))?;
                let mut vertices = Vec::with_capacity(count);
                while vertices.len() < count {
                    if index >= lines.len() {
                        return Err(Error::invalid_input(format!(
                            "nff: `vertices {count}` is truncated after {} vertex(es)",
                            vertices.len()
                        )));
                    }
                    let vertex_line = &lines[index];
                    let vertex_line_number = index + 1;
                    index += 1;
                    if vertex_line.is_empty() {
                        continue;
                    }
                    let coords: Vec<&str> = vertex_line.split_whitespace().collect();
                    if coords.len() < 3 {
                        return Err(Error::invalid_input(format!(
                            "nff: line {vertex_line_number}: vertex expects 3 coordinates"
                        )));
                    }
                    let values = parse_numbers(&coords[..3], &format!("line {vertex_line_number} vertex"))?;
                    vertices.push([values[0], values[1], values[2]]);
                }
                block_vertices = vertices;
            }
            "triangle" => {
                let indices: Vec<usize> = rest
                    .iter()
                    .map(|token| parse_i32(token, &format!("line {line_number} triangle")))
                    .collect::<Result<_, _>>()?;
                if indices.is_empty() {
                    return Err(Error::invalid_input(format!("nff: line {line_number}: `triangle` has no indices")));
                }
                add_block_polygon(&mut context, &mut group, &surface, &block_vertices, &indices, strict, line_number)?;
            }
            "quad" => {
                let indices: Vec<usize> = rest
                    .iter()
                    .map(|token| parse_i32(token, &format!("line {line_number} quad")))
                    .collect::<Result<_, _>>()?;
                if indices.is_empty() {
                    return Err(Error::invalid_input(format!("nff: line {line_number}: `quad` has no indices")));
                }
                add_block_polygon(&mut context, &mut group, &surface, &block_vertices, &indices, strict, line_number)?;
            }
            "polygon" => {
                let mut indices: Vec<usize> = rest
                    .iter()
                    .map(|token| parse_i32(token, &format!("line {line_number} polygon")))
                    .collect::<Result<_, _>>()?;
                if indices.is_empty() {
                    return Err(Error::invalid_input(format!("nff: line {line_number}: `polygon` has no indices")));
                }
                if indices.len() >= 2 && indices[0] + 1 == indices.len() {
                    indices.remove(0);
                }
                add_block_polygon(&mut context, &mut group, &surface, &block_vertices, &indices, strict, line_number)?;
            }
            "resolution" | "from" | "at" | "up" | "angle" | "hither" | "frame" | "fov" => {}
            other => {
                if context.warned.insert(other.to_string()) {
                    context.report.warnings.push(format!("nff: command `{other}` is not mapped"));
                }
            }
        }
    }
    flush_group(&mut context, &mut group)?;
    if context.document.objects().is_empty() {
        return Err(Error::invalid_input("nff: scene has no renderable primitives"));
    }
    let document = context.document;
    let mut report = context.report;
    report.definitions = document.definitions().len();
    report.objects = document.objects().len();
    report.materials = document.materials().len();
    report.vertices = document.definitions().iter().map(|entry| entry.mesh.vertices().count()).sum();
    report.faces = context.emitted_faces;
    report.uv_corners = 0;
    report.textures = document.textures().len();
    Ok((document, report))
}