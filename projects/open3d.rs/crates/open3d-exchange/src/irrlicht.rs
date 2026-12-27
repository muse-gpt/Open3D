//! Irrlicht static mesh (`.irrmesh`) XML reader.
//!
//! Supports the Irrlicht XML mesh layout (`<buffers><buffer>` with per-buffer
//! `<vertices>` / `<indices>` and one material per buffer) as well as the
//! compact `<vertices>/<triangles>/<materials>` layout. UTF-8 and UTF-16 XML is
//! accepted. Irrlicht uses a left-handed Y-up space: positions and normals are
//! mirrored with `(x, y, z) -> (x, y, -z)`, which turns clockwise source faces
//! into counter-clockwise document faces; vertex texture coordinates use a
//! top-left origin and are converted to V-up.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use data_text_xml::XmlValue;
use data_text_xml::ast::XmlElement;
use geometry::Affine3;
use media_mesh::{CornerNormal, CornerUv, ImportReport, Mesh, MeshDocument};
use media_types::Error;

use crate::static_util::{
    StaticMaterialSpec, add_static_material, dedupe_name, resolve_texture_png, srgb_rgba_to_linear,
};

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

fn element_children(element: &XmlElement) -> impl Iterator<Item = &XmlElement> {
    element.children.iter().filter_map(XmlValue::as_element)
}

fn children_named<'a>(element: &'a XmlElement, name: &'a str) -> impl Iterator<Item = &'a XmlElement> + 'a {
    element_children(element).filter(move |child| local_name(&child.name).eq_ignore_ascii_case(name))
}

fn root_element(value: &XmlValue) -> Option<&XmlElement> {
    match value {
        XmlValue::Element(element) => Some(element),
        XmlValue::Fragment(values) => values.iter().find_map(root_element),
        _ => None,
    }
}

fn decode_xml_text(bytes: &[u8], tag: &str) -> Result<String, Error> {
    let utf16 = if bytes.starts_with(&[0xFF, 0xFE]) {
        Some(false)
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        Some(true)
    } else if bytes.starts_with(&[b'<', 0x00]) {
        Some(false)
    } else if bytes.starts_with(&[0x00, b'<']) {
        Some(true)
    } else {
        None
    };
    if let Some(big_endian) = utf16 {
        let start = if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) { 2 } else { 0 };
        let payload = &bytes[start..];
        if payload.len() % 2 != 0 {
            return Err(Error::invalid_input(format!("{tag}: UTF-16 XML has an odd byte length")));
        }
        let mut units = Vec::with_capacity(payload.len() / 2);
        for chunk in payload.chunks_exact(2) {
            units.push(if big_endian { u16::from_be_bytes([chunk[0], chunk[1]]) } else { u16::from_le_bytes([chunk[0], chunk[1]]) });
        }
        let text = String::from_utf16(&units).map_err(|error| Error::invalid_input(format!("{tag}: invalid UTF-16 XML: {error}")))?;
        return Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_string());
    }
    let text = std::str::from_utf8(bytes).map_err(|error| Error::invalid_input(format!("{tag}: XML is not valid UTF-8 or UTF-16: {error}")))?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(text).to_string())
}

fn parse_floats(raw: &str, context: &str) -> Result<Vec<f32>, Error> {
    let mut values = Vec::new();
    for token in raw.split(|character: char| character.is_whitespace() || character == ',') {
        if token.is_empty() {
            continue;
        }
        let value: f32 = token
            .parse()
            .map_err(|_| Error::invalid_input(format!("{context}: `{token}` is not a number")))?;
        if !value.is_finite() {
            return Err(Error::invalid_input(format!("{context}: non-finite number")));
        }
        values.push(value);
    }
    Ok(values)
}

fn parse_f32_attr(element: &XmlElement, name: &str, default: f32, context: &str) -> Result<f32, Error> {
    let Some(raw) = attr(element, name) else { return Ok(default) };
    let value: f32 = raw
        .trim()
        .parse()
        .map_err(|_| Error::invalid_input(format!("{context}.{name}: `{raw}` is not a number")))?;
    if !value.is_finite() {
        return Err(Error::invalid_input(format!("{context}.{name}: non-finite number")));
    }
    Ok(value)
}

fn element_text(element: &XmlElement) -> String {
    let mut text = String::new();
    for child in &element.children {
        match child {
            XmlValue::Text(value) | XmlValue::CData(value) => text.push_str(value),
            _ => {}
        }
    }
    text.trim().to_string()
}

fn vector_from_attrs(element: &XmlElement, context: &str) -> Result<[f32; 3], Error> {
    Ok([
        parse_f32_attr(element, "x", 0.0, context)?,
        parse_f32_attr(element, "y", 0.0, context)?,
        parse_f32_attr(element, "z", 0.0, context)?,
    ])
}

#[derive(Clone, Debug, Default)]
struct IrrVertex {
    position: [f32; 3],
    normal: Option<[f32; 3]>,
    uv: Option<[f32; 2]>,
}

#[derive(Clone, Debug, Default)]
struct IrrBuffer {
    vertices: Vec<IrrVertex>,
    triangles: Vec<[u32; 3]>,
}

#[derive(Clone, Debug)]
struct IrrMaterial {
    name: String,
    diffuse: [f32; 3],
    alpha: f32,
    texture: Option<String>,
}

fn parse_vertex(element: &XmlElement, context: &str) -> Result<IrrVertex, Error> {
    let position = if let Some(raw) = attr(element, "position") {
        let values = parse_floats(raw, &format!("{context}.position"))?;
        if values.len() < 3 {
            return Err(Error::invalid_input(format!("{context}: position needs three components")));
        }
        [values[0], values[1], values[2]]
    } else if let Some(child) = children_named(element, "position").next() {
        vector_from_attrs(child, context)?
    } else {
        vector_from_attrs(element, context)?
    };
    let normal = if let Some(raw) = attr(element, "normal") {
        let values = parse_floats(raw, &format!("{context}.normal"))?;
        if values.len() < 3 {
            return Err(Error::invalid_input(format!("{context}: normal needs three components")));
        }
        Some([values[0], values[1], values[2]])
    } else {
        children_named(element, "normal").next().map(|child| vector_from_attrs(child, context)).transpose()?
    };
    let uv = if let Some(raw) = attr(element, "tcoords") {
        let values = parse_floats(raw, &format!("{context}.tcoords"))?;
        if values.len() < 2 {
            return Err(Error::invalid_input(format!("{context}: tcoords needs two components")));
        }
        Some([values[0], values[1]])
    } else if let Some(child) = children_named(element, "tcoords").next() {
        if let Some(raw) = attr(child, "value") {
            let values = parse_floats(raw, &format!("{context}.tcoords"))?;
            if values.len() < 2 {
                return Err(Error::invalid_input(format!("{context}: tcoords needs two components")));
            }
            Some([values[0], values[1]])
        } else {
            Some([parse_f32_attr(child, "u", 0.0, context)?, parse_f32_attr(child, "v", 0.0, context)?])
        }
    } else {
        None
    };
    // Left-handed Y-up -> right-handed Y-up: mirror Z.
    let position = [position[0], position[1], -position[2]];
    let normal = normal.map(|normal| {
        let mirrored = [normal[0], normal[1], -normal[2]];
        let length = (mirrored[0] * mirrored[0] + mirrored[1] * mirrored[1] + mirrored[2] * mirrored[2]).sqrt();
        if length.is_finite() && length > 1e-6 {
            Some([mirrored[0] / length, mirrored[1] / length, mirrored[2] / length])
        } else {
            None
        }
    });
    let normal = normal.and_then(|value| value);
    Ok(IrrVertex { position, normal, uv })
}

fn parse_material(element: &XmlElement, index: usize) -> Result<IrrMaterial, Error> {
    let name = attr(element, "name")
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("irr_material_{index}"));
    let context = format!("irrlicht: material `{name}`");
    let mut diffuse = [0.8f32, 0.8, 0.8, 1.0];
    if let Some(child) = children_named(element, "diffuse").next() {
        if let Some(raw) = attr(child, "value") {
            let values = parse_floats(raw, &context)?;
            if values.len() < 3 {
                return Err(Error::invalid_input(format!("{context}: diffuse needs at least three components")));
            }
            diffuse = [values[0], values[1], values[2], values.get(3).copied().unwrap_or(1.0)];
        } else {
            diffuse = [
                parse_f32_attr(child, "r", 0.8, &context)?,
                parse_f32_attr(child, "g", 0.8, &context)?,
                parse_f32_attr(child, "b", 0.8, &context)?,
                parse_f32_attr(child, "a", 1.0, &context)?,
            ];
        }
    } else if let Some(raw) = attr(element, "diffuse") {
        let values = parse_floats(raw, &context)?;
        if values.len() >= 3 {
            diffuse = [values[0], values[1], values[2], values.get(3).copied().unwrap_or(1.0)];
        }
    }
    let texture = children_named(element, "texture")
        .find_map(|child| attr(child, "filename").or_else(|| attr(child, "name")))
        .or_else(|| attr(element, "texture"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    Ok(IrrMaterial {
        name,
        diffuse: [diffuse[0].clamp(0.0, 1.0), diffuse[1].clamp(0.0, 1.0), diffuse[2].clamp(0.0, 1.0)],
        alpha: diffuse[3].clamp(0.0, 1.0),
        texture,
    })
}

fn parse_buffer(vertices_parent: &XmlElement, indices_parent: Option<&XmlElement>, tag: &str) -> Result<IrrBuffer, Error> {
    let mut vertices = Vec::new();
    for (index, element) in children_named(vertices_parent, "vertex").enumerate() {
        let context = format!("{tag}: vertex {index}");
        vertices.push(parse_vertex(element, &context)?);
    }
    if vertices.is_empty() {
        return Err(Error::invalid_input(format!("{tag}: vertices list is empty")));
    }
    let mut triangles = Vec::new();
    if let Some(indices) = indices_parent {
        let mut raw_indices = Vec::new();
        for element in children_named(indices, "index") {
            let text = element_text(element);
            if text.is_empty() {
                continue;
            }
            let value: i64 = text
                .parse()
                .map_err(|_| Error::invalid_input(format!("{tag}: index `{text}` is not an integer")))?;
            if value < 0 || value as usize >= vertices.len() {
                return Err(Error::invalid_input(format!(
                    "{tag}: index {value} is out of range for {} vertices",
                    vertices.len()
                )));
            }
            raw_indices.push(value as u32);
        }
        if raw_indices.len() % 3 != 0 {
            return Err(Error::invalid_input(format!(
                "{tag}: index count {} is not a multiple of three",
                raw_indices.len()
            )));
        }
        for triple in raw_indices.chunks_exact(3) {
            triangles.push([triple[0], triple[1], triple[2]]);
        }
        if triangles.is_empty() {
            return Err(Error::invalid_input(format!("{tag}: indices list is empty")));
        }
    }
    Ok(IrrBuffer { vertices, triangles })
}

struct IrrScene {
    buffers: Vec<IrrBuffer>,
    materials: Vec<IrrMaterial>,
    warnings: Vec<String>,
}

fn parse_irr_scene(text: &str, strict: bool) -> Result<IrrScene, Error> {
    let value = data_text_xml::parse(text).map_err(|error| Error::invalid_input(format!("irrlicht: XML: {error}")))?;
    let root = root_element(&value).ok_or_else(|| Error::invalid_input("irrlicht: XML document has no root element"))?;
    if !local_name(&root.name).eq_ignore_ascii_case("mesh") {
        return Err(Error::invalid_input(format!("irrlicht: expected <mesh> root, found <{}>", root.name)));
    }
    let mut warnings = Vec::new();
    let mut materials = Vec::new();
    if let Some(materials_element) = children_named(root, "materials").next() {
        for (index, element) in children_named(materials_element, "material").enumerate() {
            materials.push(parse_material(element, index)?);
        }
    }
    let mut buffers = Vec::new();
    if let Some(buffers_element) = children_named(root, "buffers").next() {
        for (index, buffer_element) in children_named(buffers_element, "buffer").enumerate() {
            let tag = format!("irrlicht: buffer {index}");
            let vertices_parent = children_named(buffer_element, "vertices").next().ok_or_else(|| {
                Error::invalid_input(format!("{tag}: <buffer> has no <vertices> element"))
            })?;
            let indices_parent = children_named(buffer_element, "indices").next().ok_or_else(|| {
                Error::invalid_input(format!("{tag}: <buffer> has no <indices> element"))
            })?;
            buffers.push(parse_buffer(vertices_parent, Some(indices_parent), &tag)?);
            if children_named(buffer_element, "boundingBox").next().is_some() {
                // Bounding box metadata is derived from vertices; nothing to import.
            }
        }
    } else if let Some(vertices_parent) = children_named(root, "vertices").next() {
        let triangles = children_named(root, "triangles").next();
        let mut buffer = parse_buffer(vertices_parent, None, "irrlicht: compact mesh")?;
        let Some(triangles_element) = triangles else {
            return Err(Error::invalid_input("irrlicht: compact mesh has no <triangles> element"));
        };
        for (index, face) in children_named(triangles_element, "triangle").enumerate() {
            let parse_index = |names: &[&str]| -> Result<u32, Error> {
                let raw = names
                    .iter()
                    .find_map(|name| attr(face, name))
                    .ok_or_else(|| Error::invalid_input(format!("irrlicht: triangle {index} has no vertex index")))?;
                let value: i64 = raw
                    .trim()
                    .parse()
                    .map_err(|_| Error::invalid_input(format!("irrlicht: triangle {index} index `{raw}` is not an integer")))?;
                if value < 0 || value as usize >= buffer.vertices.len() {
                    return Err(Error::invalid_input(format!(
                        "irrlicht: triangle {index} index {value} is out of range for {} vertices",
                        buffer.vertices.len()
                    )));
                }
                Ok(value as u32)
            };
            buffer.triangles.push([parse_index(&["v1", "a"])?, parse_index(&["v2", "b"])?, parse_index(&["v3", "c"])?]);
        }
        if buffer.triangles.is_empty() {
            return Err(Error::invalid_input("irrlicht: compact mesh has no triangles"));
        }
        buffers.push(buffer);
    } else {
        return Err(Error::invalid_input("irrlicht: <mesh> has neither <buffers> nor <vertices>"));
    }
    if buffers.is_empty() {
        return Err(Error::invalid_input("irrlicht: mesh contains no buffers"));
    }
    if strict && materials.len() < buffers.len() {
        return Err(Error::invalid_input(format!(
            "irrlicht: {} buffer(s) reference materials but only {} were defined",
            buffers.len(),
            materials.len()
        )));
    }
    if materials.len() < buffers.len() {
        warnings.push(format!(
            "irrlicht: {} buffer(s) have no material entry; a default material was used",
            buffers.len() - materials.len()
        ));
    }
    Ok(IrrScene { buffers, materials, warnings })
}

fn irr_to_document(
    scene: &IrrScene,
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
) -> Result<(MeshDocument, ImportReport), Error> {
    let mut report = ImportReport::default();
    report.warnings = scene.warnings.clone();
    let mut document = MeshDocument::new();
    let mut used_definitions = BTreeSet::new();
    let mut used_objects = BTreeSet::new();
    let mut emitted_faces = 0usize;
    let mut skipped_faces = 0usize;
    let mut total_uvs = 0usize;
    let mut material_cache: BTreeMap<usize, u16> = BTreeMap::new();

    for (index, buffer) in scene.buffers.iter().enumerate() {
        let material = scene.materials.get(index);
        let name = material
            .map(|material| material.name.clone())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| format!("irr_buffer_{}", index + 1));
        let slot = if let Some(slot) = material_cache.get(&index) {
            *slot
        } else {
            let (base, roughness, texture) = match material {
                Some(material) => {
                    if strict {
                        if let Some(uri) = material.texture.as_deref() {
                            if resolve_texture_png(uri, resources).is_none() {
                                return Err(Error::invalid_input(format!(
                                    "irrlicht: material `{}` texture `{uri}` could not be resolved or decoded",
                                    material.name
                                )));
                            }
                        }
                    }
                    (srgb_rgba_to_linear(material.diffuse, material.alpha), 0.7, material.texture.as_deref())
                }
                None => (srgb_rgba_to_linear([0.8, 0.8, 0.8], 1.0), 0.7, None),
            };
            let texture = texture.map(|value| value.replace('\\', "/"));
            let texture = texture.as_deref();
            let slot = add_static_material(
                &mut document,
                &mut report,
                resources,
                &StaticMaterialSpec { name: &name, base_linear: base, roughness, double_sided: true, texture_uri: texture },
            )?;
            material_cache.insert(index, slot);
            slot
        };
        let mut mesh = Mesh::new();
        let mut vertex_ids = Vec::with_capacity(buffer.vertices.len());
        for vertex in &buffer.vertices {
            if !vertex.position.iter().all(|value| value.is_finite()) {
                return Err(Error::invalid_input(format!("irrlicht: buffer `{name}` has a non-finite vertex")));
            }
            vertex_ids.push(mesh.add_vertex(vertex.position));
        }
        let all_uvs = buffer.vertices.iter().all(|vertex| vertex.uv.is_some());
        let all_normals = buffer.vertices.iter().all(|vertex| vertex.normal.is_some());
        if !all_uvs && buffer.vertices.iter().any(|vertex| vertex.uv.is_some()) {
            report.warnings.push(format!("irrlicht: buffer `{name}` has partial texture coordinates; UVs were omitted"));
        }
        if !all_normals && buffer.vertices.iter().any(|vertex| vertex.normal.is_some()) {
            report.warnings.push(format!("irrlicht: buffer `{name}` has partial normals; source normals were omitted"));
        }
        let mut corner_uvs = Vec::new();
        let mut corner_normals = Vec::new();
        for triangle in &buffer.triangles {
            let ids = [
                vertex_ids[triangle[0] as usize],
                vertex_ids[triangle[1] as usize],
                vertex_ids[triangle[2] as usize],
            ];
            if ids[0] == ids[1] || ids[1] == ids[2] || ids[0] == ids[2] {
                if strict {
                    return Err(Error::invalid_input(format!("irrlicht: buffer `{name}` has a degenerate triangle")));
                }
                skipped_faces += 1;
                continue;
            }
            let face = mesh
                .add_face(&ids)
                .map_err(|error| Error::invalid_input(format!("irrlicht: buffer `{name}`: {}", error.message)))?;
            mesh.set_material(face, slot)?;
            for (corner, source) in triangle.iter().enumerate() {
                if all_uvs {
                    let uv = buffer.vertices[*source as usize].uv.expect("complete UVs");
                    corner_uvs.push(CornerUv { face, corner: corner as u32, uv: [uv[0], 1.0 - uv[1]] });
                }
                if all_normals {
                    let normal = buffer.vertices[*source as usize].normal.expect("complete normals");
                    corner_normals.push(CornerNormal { face, corner: corner as u32, normal });
                }
            }
            emitted_faces += 1;
        }
        if mesh.face_count() == 0 {
            report.warnings.push(format!("irrlicht: buffer `{name}` has no renderable triangles and was skipped"));
            continue;
        }
        if !corner_uvs.is_empty() {
            mesh.set_corner_uvs(&corner_uvs)?;
        }
        if !corner_normals.is_empty() {
            mesh.set_corner_normals(&corner_normals)?;
        }
        total_uvs += corner_uvs.len();
        let definition_name = dedupe_name(&name, &used_definitions);
        used_definitions.insert(definition_name.clone());
        let object_name = dedupe_name(&name, &used_objects);
        used_objects.insert(object_name.clone());
        let definition = document.add_definition(&definition_name, mesh)?;
        document.add_object(&object_name, definition, Affine3::IDENTITY)?;
    }
    if document.objects().is_empty() {
        return Err(Error::invalid_input("irrlicht: mesh has no renderable buffers"));
    }
    if skipped_faces > 0 {
        report.warnings.push(format!("irrlicht: skipped {skipped_faces} degenerate triangle(s)"));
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

/// Imports one Irrlicht `.irrmesh` document into a fresh project.
pub(crate) fn import_irrlicht_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    resource_root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let map = crate::static_util::resource_map(resource_root, resources);
    let text = decode_xml_text(bytes, "irrlicht")?;
    let scene = parse_irr_scene(&text, strict)?;
    irr_to_document(&scene, &map, strict)
}