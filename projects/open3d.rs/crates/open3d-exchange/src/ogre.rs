//! Ogre 3D XML mesh (`.mesh.xml`) reader.
//!
//! Reads `<mesh>` `<sharedgeometry>` / per-submesh `<geometry>` vertex buffers
//! (positions, optional normals and first UV set), `<faces>` in triangle-list,
//! triangle-strip or triangle-fan form, and inline `<materials>` with
//! `colour_diffuse`, `colour_specular` power and texture file names. The reader
//! accepts UTF-8 and UTF-16 XML. Ogre is Y-up right-handed, so coordinates are
//! kept as authored; Ogre's top-left texture origin is converted to V-up and
//! vertex normals are used when complete.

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

fn parse_vec3_child(element: &XmlElement, name: &str, context: &str) -> Result<Option<[f32; 3]>, Error> {
    let Some(child) = element_children(element).find(|child| local_name(&child.name).eq_ignore_ascii_case(name)) else {
        return Ok(None);
    };
    Ok(Some([
        parse_f32_attr(child, "x", 0.0, context)?,
        parse_f32_attr(child, "y", 0.0, context)?,
        parse_f32_attr(child, "z", 0.0, context)?,
    ]))
}

fn parse_uv_child(element: &XmlElement, context: &str) -> Result<Option<[f32; 2]>, Error> {
    let Some(child) = element_children(element)
        .find(|child| local_name(&child.name).to_ascii_lowercase().starts_with("texcoord"))
    else {
        return Ok(None);
    };
    let u = parse_f32_attr(child, "u", 0.0, context)?;
    let v = parse_f32_attr(child, "v", 0.0, context)?;
    Ok(Some([u, v]))
}

#[derive(Clone, Debug, Default)]
struct OgreVertices {
    positions: Vec<[f32; 3]>,
    normals: Option<Vec<[f32; 3]>>,
    uvs: Option<Vec<[f32; 2]>>,
}

fn parse_vertex_buffers(container: &XmlElement, tag: &str) -> Result<OgreVertices, Error> {
    let mut positions: BTreeMap<usize, [f32; 3]> = BTreeMap::new();
    let mut normals: BTreeMap<usize, [f32; 3]> = BTreeMap::new();
    let mut uvs: BTreeMap<usize, [f32; 2]> = BTreeMap::new();
    let mut had_normals = false;
    let mut index = 0usize;
    for buffer in children_named(container, "vertexbuffer") {
        let start = index;
        for vertex in children_named(buffer, "vertex") {
            let context = format!("{tag}: vertex {index}");
            if let Some(position) = parse_vec3_child(vertex, "position", &context)? {
                positions.insert(index, position);
            }
            if let Some(normal) = parse_vec3_child(vertex, "normal", &context)? {
                had_normals = true;
                normals.insert(index, normal);
            }
            if let Some(uv) = parse_uv_child(vertex, &context)? {
                uvs.insert(index, uv);
            }
            index += 1;
        }
        if index == start {
            return Err(Error::invalid_input(format!("{tag}: vertexbuffer has no <vertex> entries")));
        }
    }
    let count = positions.len().max(normals.len()).max(uvs.len());
    if count == 0 {
        return Err(Error::invalid_input(format!("{tag}: vertex geometry is empty")));
    }
    let mut ordered_positions = Vec::with_capacity(count);
    for index in 0..count {
        let position = positions
            .get(&index)
            .copied()
            .ok_or_else(|| Error::invalid_input(format!("{tag}: vertex {index} has no position")))?;
        ordered_positions.push(position);
    }
    let complete_normals = if had_normals && normals.len() == count {
        let mut ordered = Vec::with_capacity(count);
        let mut valid = true;
        for index in 0..count {
            let normal = *normals
                .get(&index)
                .ok_or_else(|| Error::invalid_input(format!("{tag}: vertex {index} is missing a normal")))?;
            let length = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
            if !length.is_finite() || length < 1e-6 {
                valid = false;
                break;
            }
            ordered.push([normal[0] / length, normal[1] / length, normal[2] / length]);
        }
        if valid { Some(ordered) } else { None }
    } else {
        None
    };
    let complete_uvs = if !uvs.is_empty() && uvs.len() == count {
        let mut ordered = Vec::with_capacity(count);
        for index in 0..count {
            let uv = *uvs
                .get(&index)
                .ok_or_else(|| Error::invalid_input(format!("{tag}: vertex {index} is missing texcoords")))?;
            ordered.push([uv[0], 1.0 - uv[1]]);
        }
        Some(ordered)
    } else {
        None
    };
    Ok(OgreVertices { positions: ordered_positions, normals: complete_normals, uvs: complete_uvs })
}

#[derive(Clone, Debug)]
struct OgreMaterial {
    name: String,
    diffuse: [f32; 3],
    alpha: f32,
    roughness: f32,
    texture: Option<String>,
}

fn parse_value_color(element: &XmlElement, context: &str) -> Result<[f32; 4], Error> {
    if let Some(value) = attr(element, "value") {
        let values = parse_floats(value, context)?;
        if values.len() < 3 {
            return Err(Error::invalid_input(format!("{context}: colour needs at least three components")));
        }
        return Ok([values[0], values[1], values[2], values.get(3).copied().unwrap_or(1.0)]);
    }
    let r = parse_f32_attr(element, "r", 0.8, context)?;
    let g = parse_f32_attr(element, "g", 0.8, context)?;
    let b = parse_f32_attr(element, "b", 0.8, context)?;
    let a = parse_f32_attr(element, "a", 1.0, context)?;
    Ok([r, g, b, a])
}

fn parse_material(element: &XmlElement, index: usize, tag: &str) -> Result<OgreMaterial, Error> {
    let name = attr(element, "name")
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("ogre_material_{index}"));
    let context = format!("{tag}: material `{name}`");
    let diffuse = children_named(element, "colour_diffuse")
        .next()
        .map(|child| parse_value_color(child, &context))
        .transpose()?
        .unwrap_or([0.8, 0.8, 0.8, 1.0]);
    let roughness = children_named(element, "colour_specular")
        .next()
        .map(|child| -> Result<f32, Error> {
            let power = parse_f32_attr(child, "power", 32.0, &context)?;
            Ok((1.0 - (power / 128.0).clamp(0.0, 1.0) * 0.9).clamp(0.04, 1.0))
        })
        .transpose()?
        .unwrap_or(0.7);
    let texture = children_named(element, "texture")
        .find_map(|child| attr(child, "filename").or_else(|| attr(child, "name")))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    Ok(OgreMaterial {
        name,
        diffuse: [diffuse[0].clamp(0.0, 1.0), diffuse[1].clamp(0.0, 1.0), diffuse[2].clamp(0.0, 1.0)],
        alpha: diffuse[3].clamp(0.0, 1.0),
        roughness,
        texture,
    })
}

fn parse_face_index(element: &XmlElement, name: &str, tag: &str) -> Result<Option<u32>, Error> {
    let Some(raw) = attr(element, name) else { return Ok(None) };
    let value: i64 = raw
        .trim()
        .parse()
        .map_err(|_| Error::invalid_input(format!("{tag}: face {name} `{raw}` is not an integer")))?;
    if value < 0 || value > u32::MAX as i64 {
        return Err(Error::invalid_input(format!("{tag}: face {name} `{raw}` is out of range")));
    }
    Ok(Some(value as u32))
}

fn face_triangles(submesh: &XmlElement, tag: &str, vertex_count: usize) -> Result<Vec<[u32; 3]>, Error> {
    let operation = attr(submesh, "operationtype").unwrap_or("triangle_list").trim().to_ascii_lowercase();
    let mut triangles = Vec::new();
    let Some(faces) = children_named(submesh, "faces").next() else {
        return Err(Error::invalid_input(format!("{tag}: submesh has no <faces> element")));
    };
    let validate = |index: u32, context: &str| -> Result<u32, Error> {
        if index as usize >= vertex_count {
            return Err(Error::invalid_input(format!("{context}: face vertex {index} is out of range for {vertex_count} vertices")));
        }
        Ok(index)
    };
    match operation.as_str() {
        "triangle_list" => {
            for (face_index, face) in children_named(faces, "face").enumerate() {
                let v1 = parse_face_index(face, "v1", tag)?.ok_or_else(|| Error::invalid_input(format!("{tag}: face {face_index} has no v1")))?;
                let v2 = parse_face_index(face, "v2", tag)?.ok_or_else(|| Error::invalid_input(format!("{tag}: face {face_index} has no v2")))?;
                let v3 = parse_face_index(face, "v3", tag)?.ok_or_else(|| Error::invalid_input(format!("{tag}: face {face_index} has no v3")))?;
                triangles.push([
                    validate(v1, tag)?,
                    validate(v2, tag)?,
                    validate(v3, tag)?,
                ]);
            }
        }
        "triangle_strip" | "triangle_fan" => {
            let mut sequence = Vec::new();
            for (face_index, face) in children_named(faces, "face").enumerate() {
                let v1 = parse_face_index(face, "v1", tag)?.ok_or_else(|| Error::invalid_input(format!("{tag}: face {face_index} has no v1")))?;
                sequence.push(validate(v1, tag)?);
                if let Some(v2) = parse_face_index(face, "v2", tag)? {
                    sequence.push(validate(v2, tag)?);
                }
                if let Some(v3) = parse_face_index(face, "v3", tag)? {
                    sequence.push(validate(v3, tag)?);
                }
            }
            if sequence.len() < 3 {
                return Err(Error::invalid_input(format!("{tag}: {operation} needs at least three vertices")));
            }
            if operation == "triangle_fan" {
                for index in 1..sequence.len() - 1 {
                    triangles.push([sequence[0], sequence[index], sequence[index + 1]]);
                }
            } else {
                for index in 0..sequence.len() - 2 {
                    if index % 2 == 0 {
                        triangles.push([sequence[index], sequence[index + 1], sequence[index + 2]]);
                    } else {
                        triangles.push([sequence[index + 1], sequence[index], sequence[index + 2]]);
                    }
                }
            }
        }
        other => {
            return Err(Error::invalid_input(format!("{tag}: unsupported operationtype `{other}`")));
        }
    }
    Ok(triangles)
}

struct OgreSubmesh {
    material: String,
    vertices: OgreVertices,
    triangles: Vec<[u32; 3]>,
    fallback_texture: Option<String>,
}

fn parse_mesh_xml(text: &str, strict: bool) -> Result<(Vec<OgreSubmesh>, BTreeMap<String, OgreMaterial>, Vec<String>), Error> {
    let value = data_text_xml::parse(text).map_err(|error| Error::invalid_input(format!("ogre: XML: {error}")))?;
    let root = root_element(&value).ok_or_else(|| Error::invalid_input("ogre: XML document has no root element"))?;
    if !local_name(&root.name).eq_ignore_ascii_case("mesh") {
        return Err(Error::invalid_input(format!("ogre: expected <mesh> root, found <{}>", root.name)));
    }
    let mut warnings = Vec::new();
    for tag in ["skeletonlink", "boneassignments", "poses", "animations", "levelofdetail", "extremes"] {
        let count = children_named(root, tag).count();
        if count > 0 {
            warnings.push(format!("ogre: <{tag}> is not imported"));
        }
    }
    let mut materials = BTreeMap::new();
    if let Some(list) = children_named(root, "materials").next() {
        for (index, material) in children_named(list, "material").enumerate() {
            let parsed = parse_material(material, index, "ogre")?;
            materials.insert(parsed.name.clone(), parsed);
        }
    }
    let shared = if let Some(shared) = children_named(root, "sharedgeometry").next() {
        let vertices = parse_vertex_buffers(shared, "ogre sharedgeometry")?;
        if let Some(raw) = attr(shared, "vertexcount") {
            let declared: usize = raw
                .trim()
                .parse()
                .map_err(|_| Error::invalid_input("ogre: sharedgeometry vertexcount is not an integer"))?;
            if declared != vertices.positions.len() {
                return Err(Error::invalid_input(format!(
                    "ogre: sharedgeometry vertexcount is {declared} but {} vertices were read",
                    vertices.positions.len()
                )));
            }
        }
        Some(vertices)
    } else {
        None
    };
    let mut submeshes = Vec::new();
    let Some(submesh_list) = children_named(root, "submeshes").next() else {
        return Err(Error::invalid_input("ogre: <mesh> has no <submeshes> element"));
    };
    for (index, submesh) in children_named(submesh_list, "submesh").enumerate() {
        let uses_shared = attr(submesh, "usesharedvertices").map(str::trim).unwrap_or("true");
        let uses_shared = !(uses_shared.eq_ignore_ascii_case("false") || uses_shared == "0");
        let vertices = if uses_shared {
            shared.clone().ok_or_else(|| Error::invalid_input(format!("ogre: submesh {index} uses shared vertices but <sharedgeometry> is missing")))?
        } else {
            let geometry = children_named(submesh, "geometry").next().ok_or_else(|| {
                Error::invalid_input(format!("ogre: submesh {index} does not use shared vertices and has no <geometry>"))
            })?;
            let vertices = parse_vertex_buffers(geometry, &format!("ogre submesh {index} geometry"))?;
            if let Some(raw) = attr(geometry, "vertexcount") {
                let declared: usize = raw
                    .trim()
                    .parse()
                    .map_err(|_| Error::invalid_input(format!("ogre: submesh {index} geometry vertexcount is not an integer")))?;
                if declared != vertices.positions.len() {
                    return Err(Error::invalid_input(format!(
                        "ogre: submesh {index} geometry vertexcount is {declared} but {} vertices were read",
                        vertices.positions.len()
                    )));
                }
            }
            vertices
        };
        let triangles = face_triangles(submesh, &format!("ogre submesh {index}"), vertices.positions.len())?;
        let fallback_texture = children_named(submesh, "textures")
            .flat_map(|list| children_named(list, "texture"))
            .find_map(|texture| attr(texture, "filename").or_else(|| attr(texture, "name")))
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let material = attr(submesh, "material").map(str::trim).unwrap_or("").to_string();
        if strict && !material.is_empty() && !materials.contains_key(&material) {
            return Err(Error::invalid_input(format!("ogre: submesh {index} references undefined material `{material}`")));
        }
        submeshes.push(OgreSubmesh { material, vertices, triangles, fallback_texture });
    }
    if submeshes.is_empty() {
        return Err(Error::invalid_input("ogre: mesh contains no submeshes"));
    }
    Ok((submeshes, materials, warnings))
}

fn ogre_to_document(
    submeshes: &[OgreSubmesh],
    materials: &BTreeMap<String, OgreMaterial>,
    warnings: Vec<String>,
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
) -> Result<(MeshDocument, ImportReport), Error> {
    let mut report = ImportReport::default();
    report.warnings = warnings;
    let mut document = MeshDocument::new();
    let mut material_cache: BTreeMap<String, u16> = BTreeMap::new();
    let mut used_definitions = BTreeSet::new();
    let mut used_objects = BTreeSet::new();
    let mut emitted_faces = 0usize;
    let mut skipped_faces = 0usize;
    let mut total_uvs = 0usize;

    for (index, submesh) in submeshes.iter().enumerate() {
        let name = if submesh.material.trim().is_empty() {
            format!("ogre_submesh_{}", index + 1)
        } else {
            submesh.material.trim().to_string()
        };
        let material_spec = materials.get(&submesh.material);
        let texture = material_spec
            .and_then(|material| material.texture.clone())
            .or_else(|| submesh.fallback_texture.clone());
        let cache_key = format!("{}|{}", submesh.material, texture.as_deref().unwrap_or(""));
        let slot = if let Some(slot) = material_cache.get(&cache_key) {
            *slot
        } else {
            if strict {
                if let Some(uri) = texture.as_deref() {
                    if resolve_texture_png(uri, resources).is_none() {
                        return Err(Error::invalid_input(format!(
                            "ogre: material `{name}` texture `{uri}` could not be resolved or decoded"
                        )));
                    }
                }
            }
            let (base, roughness) = match material_spec {
                Some(material) => (srgb_rgba_to_linear(material.diffuse, material.alpha), material.roughness),
                None => (srgb_rgba_to_linear([0.8, 0.8, 0.8], 1.0), 0.7),
            };
            if material_spec.is_none() && !submesh.material.trim().is_empty() && !strict {
                report.warnings.push(format!(
                    "ogre: submesh {index} references undefined material `{}`; a default material was used",
                    submesh.material
                ));
            }
            let slot = add_static_material(
                &mut document,
                &mut report,
                resources,
                &StaticMaterialSpec {
                    name: &name,
                    base_linear: base,
                    roughness,
                    double_sided: true,
                    texture_uri: texture.as_deref(),
                },
            )?;
            material_cache.insert(cache_key, slot);
            slot
        };
        let mut mesh = Mesh::new();
        let mut vertex_ids = Vec::with_capacity(submesh.vertices.positions.len());
        for position in &submesh.vertices.positions {
            if !position.iter().all(|value| value.is_finite()) {
                return Err(Error::invalid_input(format!("ogre: submesh `{name}` has a non-finite vertex")));
            }
            vertex_ids.push(mesh.add_vertex(*position));
        }
        let mut corner_uvs = Vec::new();
        let mut corner_normals = Vec::new();
        for triangle in &submesh.triangles {
            let ids = [
                vertex_ids[triangle[0] as usize],
                vertex_ids[triangle[1] as usize],
                vertex_ids[triangle[2] as usize],
            ];
            if ids[0] == ids[1] || ids[1] == ids[2] || ids[0] == ids[2] {
                if strict {
                    return Err(Error::invalid_input(format!("ogre: submesh `{name}` has a degenerate face")));
                }
                skipped_faces += 1;
                continue;
            }
            let face = mesh
                .add_face(&ids)
                .map_err(|error| Error::invalid_input(format!("ogre: submesh `{name}`: {}", error.message)))?;
            mesh.set_material(face, slot)?;
            for (corner, source) in triangle.iter().enumerate() {
                if let Some(uvs) = &submesh.vertices.uvs {
                    corner_uvs.push(CornerUv { face, corner: corner as u32, uv: uvs[*source as usize] });
                }
                if let Some(normals) = &submesh.vertices.normals {
                    corner_normals.push(CornerNormal { face, corner: corner as u32, normal: normals[*source as usize] });
                }
            }
            emitted_faces += 1;
        }
        if mesh.face_count() == 0 {
            report.warnings.push(format!("ogre: submesh `{name}` has no renderable faces and was skipped"));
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
        return Err(Error::invalid_input("ogre: mesh has no renderable submeshes"));
    }
    if skipped_faces > 0 {
        report.warnings.push(format!("ogre: skipped {skipped_faces} degenerate face(s)"));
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

/// Imports one Ogre `.mesh.xml` document into a fresh project.
pub(crate) fn import_ogre_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    resource_root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let map = crate::static_util::resource_map(resource_root, resources);
    let text = decode_xml_text(bytes, "ogre")?;
    let (submeshes, materials, warnings) = parse_mesh_xml(&text, strict)?;
    ogre_to_document(&submeshes, &materials, warnings, &map, strict)
}