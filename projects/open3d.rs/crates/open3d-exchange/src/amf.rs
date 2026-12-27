//! Native AMF (Additive Manufacturing Format) XML reader.
//!
//! AMF describes objects as indexed triangle meshes with per-material,
//! per-object, per-volume and per-triangle colour overrides, optionally placed
//! through nested constellations with delta/rotation/rm transforms. Plain XML
//! and ZIP-compressed `.amf` files are accepted. Colours are sRGB RGBA with the
//! AMF transparency channel (`a`, 0 opaque..1 transparent) converted to alpha.
//! Composite/graded materials, curvature normals and texture maps are reported
//! rather than fabricated.

use std::collections::{BTreeMap, BTreeSet};

use boost_source::binary::MemorySource;
use data_binary_core::{Budget, BudgetTracker};
use data_text_xml::XmlValue;
use data_text_xml::ast::XmlElement;
use geometry::Affine3;
use media_mesh::{ImportReport, Mesh, MeshDocument, VertexId};
use media_types::Error;

use crate::static_util::{StaticMaterialSpec, add_static_material, dedupe_name, srgb_rgba_to_linear};

/// sRGB colour with straight alpha, quantised for stable material caching.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct AmfColor {
    rgb: [u8; 3],
    alpha: u8,
}

const WHITE: AmfColor = AmfColor { rgb: [255, 255, 255], alpha: 255 };

impl AmfColor {
    fn from_channels(r: f32, g: f32, b: f32, transparency: f32) -> Self {
        let byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        Self {
            rgb: [byte(r), byte(g), byte(b)],
            alpha: byte(1.0 - transparency.clamp(0.0, 1.0)),
        }
    }

    fn into_linear(self) -> [f32; 4] {
        srgb_rgba_to_linear(
            [self.rgb[0] as f32 / 255.0, self.rgb[1] as f32 / 255.0, self.rgb[2] as f32 / 255.0],
            self.alpha as f32 / 255.0,
        )
    }

    fn name_suffix(self) -> String {
        format!("{:02x}{:02x}{:02x}{:02x}", self.rgb[0], self.rgb[1], self.rgb[2], self.alpha)
    }
}

#[derive(Clone, Copy, Debug)]
struct Mat3 {
    m: [[f32; 3]; 3],
}

impl Mat3 {
    fn identity() -> Self {
        Self { m: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] }
    }

    fn multiply(&self, other: &Self) -> Self {
        let mut result = [[0.0f32; 3]; 3];
        for row in 0..3 {
            for column in 0..3 {
                result[row][column] = (0..3).map(|k| self.m[row][k] * other.m[k][column]).sum();
            }
        }
        Self { m: result }
    }

    fn apply(&self, point: [f32; 3]) -> [f32; 3] {
        [
            self.m[0][0] * point[0] + self.m[0][1] * point[1] + self.m[0][2] * point[2],
            self.m[1][0] * point[0] + self.m[1][1] * point[1] + self.m[1][2] * point[2],
            self.m[2][0] * point[0] + self.m[2][1] * point[1] + self.m[2][2] * point[2],
        ]
    }

    fn determinant(&self) -> f32 {
        self.m[0][0] * (self.m[1][1] * self.m[2][2] - self.m[1][2] * self.m[2][1])
            - self.m[0][1] * (self.m[1][0] * self.m[2][2] - self.m[1][2] * self.m[2][0])
            + self.m[0][2] * (self.m[1][0] * self.m[2][1] - self.m[1][1] * self.m[2][0])
    }
}

/// Affine transform applied as `p' = linear * p + translation`.
#[derive(Clone, Copy, Debug)]
struct Affine {
    linear: Mat3,
    translation: [f32; 3],
}

impl Affine {
    fn identity() -> Self {
        Self { linear: Mat3::identity(), translation: [0.0; 3] }
    }

    fn compose(&self, child: &Self) -> Self {
        let linear = self.linear.multiply(&child.linear);
        let rotated = self.linear.apply(child.translation);
        Self {
            linear,
            translation: [
                rotated[0] + self.translation[0],
                rotated[1] + self.translation[1],
                rotated[2] + self.translation[2],
            ],
        }
    }

    fn apply(&self, point: [f32; 3]) -> [f32; 3] {
        let rotated = self.linear.apply(point);
        [
            rotated[0] + self.translation[0],
            rotated[1] + self.translation[1],
            rotated[2] + self.translation[2],
        ]
    }
}

#[derive(Clone, Debug)]
struct AmfMaterialDef {
    color: AmfColor,
}

#[derive(Clone, Debug)]
struct AmfTriangle {
    vertices: [usize; 3],
    color: Option<AmfColor>,
}

#[derive(Clone, Debug)]
struct AmfObjectDef {
    id: String,
    name: String,
    vertices: Vec<[f32; 3]>,
    triangles: Vec<AmfTriangle>,
}

#[derive(Clone, Debug)]
struct AmfInstance {
    target: String,
    transform: Affine,
}

#[derive(Clone, Debug)]
struct AmfConstellation {
    id: String,
    instances: Vec<AmfInstance>,
}

struct AmfPlacement {
    object_id: String,
    transform: Affine,
}

struct AmfScene {
    objects: Vec<AmfObjectDef>,
    object_index: BTreeMap<String, usize>,
    constellations: Vec<AmfConstellation>,
    constellation_index: BTreeMap<String, usize>,
    placements: Vec<AmfPlacement>,
    name_hints: BTreeMap<AmfColor, String>,
    warnings: Vec<String>,
    material_references: usize,
}

/// Imports one plain or ZIP-compressed AMF package into an editable document.
pub(crate) fn import_amf_asset(bytes: &[u8], strict: bool) -> Result<(MeshDocument, ImportReport), Error> {
    let xml_bytes;
    let text = if bytes.starts_with(b"PK\x03\x04") { xml_bytes = read_amf_zip_member(bytes)?; std::str::from_utf8(&xml_bytes)
        .map_err(|error| Error::invalid_input(format!("amf: compressed member is not UTF-8: {error}")))?
    } else {
        std::str::from_utf8(bytes).map_err(|error| Error::invalid_input(format!("amf: file is not UTF-8: {error}")))?
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let value = data_text_xml::parse(text).map_err(|error| Error::invalid_input(format!("amf: XML: {error}")))?;
    let root = root_element(&value).ok_or_else(|| Error::invalid_input("amf: XML document has no root element"))?;
    if !local_name(&root.name).eq_ignore_ascii_case("amf") {
        return Err(Error::invalid_input(format!(
            "amf: expected an <amf> root element, found <{}>",
            root.name
        )));
    }
    let unit_scale = amf_unit_scale(xml_attr(root, "unit"), strict)?;
    let scene = parse_amf_scene(root, unit_scale, strict)?;
    build_amf_document(scene, strict)
}

fn read_amf_zip_member(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    let source = MemorySource::from_bytes("amf", bytes.to_vec());
    let index = data_binary_zip::index_zip(&source).map_err(|error| Error::invalid_input(format!("amf: {error}")))?;
    let mut candidates: Vec<String> = Vec::new();
    for member in &index.members {
        let name = String::from_utf8_lossy(&member.raw_name).replace('\\', "/");
        if name.ends_with('/') {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".amf") || lower.ends_with(".xml") {
            candidates.push(name);
        }
    }
    let chosen = candidates
        .iter()
        .find(|name| name.to_ascii_lowercase().ends_with(".amf"))
        .or_else(|| candidates.first())
        .ok_or_else(|| Error::invalid_input("amf: compressed package has no `.amf` member"))?;
    let member = index
        .members
        .iter()
        .find(|member| String::from_utf8_lossy(&member.raw_name).replace('\\', "/") == *chosen)
        .ok_or_else(|| Error::invalid_input("amf: internal member lookup failed"))?;
    let mut ledger = BudgetTracker::new(Budget {
        max_read_bytes: 512 * 1024 * 1024,
        max_decoded_bytes: 512 * 1024 * 1024,
        max_container_members: 65_536,
        ..Default::default()
    });
    data_binary_zip::read_member_payload(source, member, &mut ledger)
        .map_err(|error| Error::invalid_input(format!("amf: member `{chosen}`: {error}")))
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

fn xml_attr<'a>(element: &'a XmlElement, name: &str) -> Option<&'a str> {
    element
        .attributes
        .iter()
        .find(|attribute| local_name(&attribute.name).eq_ignore_ascii_case(name))
        .map(|attribute| attribute.value.as_str())
}

fn element_children<'a>(element: &'a XmlElement) -> impl Iterator<Item = &'a XmlElement> {
    element.children.iter().filter_map(XmlValue::as_element)
}

fn find_child<'a>(element: &'a XmlElement, name: &str) -> Option<&'a XmlElement> {
    element_children(element).find(|child| local_name(&child.name).eq_ignore_ascii_case(name))
}

fn child_text(element: &XmlElement, name: &str) -> Option<String> {
    let child = find_child(element, name)?;
    let mut text = String::new();
    for value in &child.children {
        match value {
            XmlValue::Text(chunk) | XmlValue::CData(chunk) => text.push_str(chunk),
            _ => {}
        }
    }
    Some(text.trim().to_string())
}

fn metadata_name(element: &XmlElement) -> Option<String> {
    for child in element_children(element) {
        if !local_name(&child.name).eq_ignore_ascii_case("metadata") {
            continue;
        }
        let kind = xml_attr(child, "type").unwrap_or("");
        if kind.eq_ignore_ascii_case("name") {
            let mut text = String::new();
            for value in &child.children {
                if let XmlValue::Text(chunk) | XmlValue::CData(chunk) = value {
                    text.push_str(chunk);
                }
            }
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn parse_f32(text: &str, context: &str) -> Result<f32, Error> {
    let value = text
        .trim()
        .parse::<f32>()
        .map_err(|_| Error::invalid_input(format!("{context}: `{}` is not a number", text.trim())))?;
    if !value.is_finite() {
        return Err(Error::invalid_input(format!("{context}: `{}` is not finite", text.trim())));
    }
    Ok(value)
}

fn parse_float_list(text: &str, expected: usize, context: &str) -> Result<Vec<f32>, Error> {
    let values: Vec<&str> = text
        .split(|character: char| character.is_ascii_whitespace() || character == ',')
        .filter(|token| !token.is_empty())
        .collect();
    if values.len() != expected {
        return Err(Error::invalid_input(format!(
            "{context}: expected {expected} numbers, found {}",
            values.len()
        )));
    }
    values.iter().map(|token| parse_f32(token, context)).collect()
}

fn amf_unit_scale(unit: Option<&str>, strict: bool) -> Result<f32, Error> {
    let normalized = unit.unwrap_or("millimeter").trim().to_ascii_lowercase();
    let scale = match normalized.as_str() {
        "millimeter" | "millimetre" | "millimeters" | "millimetres" | "mm" => 1.0,
        "micron" | "micrometer" | "micrometre" | "micrometers" | "micrometres" | "um" => 0.001,
        "inch" | "inches" | "in" => 25.4,
        "foot" | "feet" | "ft" => 304.8,
        "meter" | "metre" | "meters" | "metres" | "m" => 1000.0,
        other => {
            if strict {
                return Err(Error::invalid_input(format!("amf: unsupported unit `{other}`")));
            }
            return Ok(1.0);
        }
    };
    Ok(scale)
}

fn parse_amf_color(element: &XmlElement, context: &str) -> Result<AmfColor, Error> {
    let read = |name: &str, fallback: f32| -> Result<f32, Error> {
        match child_text(element, name) {
            Some(text) if !text.is_empty() => parse_f32(&text, &format!("{context}.{name}")),
            _ => Ok(fallback),
        }
    };
    let r = read("r", 0.0)?;
    let g = read("g", 0.0)?;
    let b = read("b", 0.0)?;
    let transparency = read("a", 0.0)?;
    Ok(AmfColor::from_channels(r, g, b, transparency))
}

fn direct_color(element: &XmlElement, context: &str) -> Result<Option<AmfColor>, Error> {
    let color_element = element_children(element)
        .find(|child| {
            let name = local_name(&child.name);
            name.eq_ignore_ascii_case("color") || name.eq_ignore_ascii_case("colour")
        });
    match color_element {
        Some(child) => Ok(Some(parse_amf_color(child, context)?)),
        None => Ok(None),
    }
}

fn rotation_degrees(x: f32, y: f32, z: f32) -> Mat3 {
    // AMF applies rotation first about X, then Y, then Z (column-vector Rz*Ry*Rx).
    let (sx, cx) = x.to_radians().sin_cos();
    let (sy, cy) = y.to_radians().sin_cos();
    let (sz, cz) = z.to_radians().sin_cos();
    let rx = Mat3 { m: [[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]] };
    let ry = Mat3 { m: [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]] };
    let rz = Mat3 { m: [[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]] };
    rz.multiply(&ry).multiply(&rx)
}

fn parse_amf_scene(root: &XmlElement, unit_scale: f32, strict: bool) -> Result<AmfScene, Error> {
    let mut warnings: Vec<String> = Vec::new();
    let mut name_hints: BTreeMap<AmfColor, String> = BTreeMap::new();
    let mut materials: BTreeMap<String, AmfMaterialDef> = BTreeMap::new();
    let mut texture_warned = false;
    let mut composite_warned = false;

    for child in element_children(root) {
        let name = local_name(&child.name);
        if name.eq_ignore_ascii_case("texture") {
            if !texture_warned {
                texture_warned = true;
                warnings.push("amf: texture maps are not mapped; only solid colours are imported".into());
            }
            continue;
        }
        if !name.eq_ignore_ascii_case("material") {
            continue;
        }
        let Some(id) = xml_attr(child, "id").map(str::trim).filter(|id| !id.is_empty()) else {
            warnings.push("amf: material without an id was skipped".into());
            continue;
        };
        if id == "0" {
            continue;
        }
        if element_children(child).any(|item| local_name(&item.name).eq_ignore_ascii_case("composite")) && !composite_warned {
            composite_warned = true;
            warnings.push("amf: composite or graded materials are not blended; the base colour was used".into());
        }
        let color = direct_color(child, &format!("amf material `{id}` color"))?.unwrap_or(WHITE);
        let display = metadata_name(child).unwrap_or_else(|| format!("amf_material_{id}"));
        name_hints.entry(color).or_insert_with(|| display.clone());
        materials.insert(id.to_string(), AmfMaterialDef { color });
    }

    let mut objects: Vec<AmfObjectDef> = Vec::new();
    let mut object_index: BTreeMap<String, usize> = BTreeMap::new();
    let mut constellations: Vec<AmfConstellation> = Vec::new();
    let mut constellation_index: BTreeMap<String, usize> = BTreeMap::new();
    let mut normal_warned = false;
    let mut vertex_color_mixed_warned = false;
    let mut texture_coords_warned = false;
    let mut material_references = 0usize;

    for child in element_children(root) {
        let name = local_name(&child.name);
        if name.eq_ignore_ascii_case("constellation") {
            let Some(id) = xml_attr(child, "id").map(str::trim).filter(|id| !id.is_empty()) else {
                return Err(Error::invalid_input("amf: constellation is missing its id"));
            };
            let mut instances = Vec::new();
            for item in element_children(child) {
                if !local_name(&item.name).eq_ignore_ascii_case("instance") {
                    continue;
                }
                let Some(target) = xml_attr(item, "objectid").map(str::trim).filter(|target| !target.is_empty()) else {
                    return Err(Error::invalid_input(format!("amf: constellation `{id}` has an instance without objectid")));
                };
                let mut translation = [0.0f32; 3];
                if let Some(delta) = xml_attr(item, "delta") {
                    let values = parse_float_list(delta, 3, &format!("amf constellation `{id}` instance delta"))?;
                    translation = [values[0] * unit_scale, values[1] * unit_scale, values[2] * unit_scale];
                }
                let linear = if let Some(rm) = xml_attr(item, "rm") {
                    let values = parse_float_list(rm, 9, &format!("amf constellation `{id}` instance rm"))?;
                    Mat3 {
                        m: [[values[0], values[1], values[2]], [values[3], values[4], values[5]], [values[6], values[7], values[8]]],
                    }
                } else if let Some(rotation) = xml_attr(item, "r") {
                    let values = parse_float_list(rotation, 3, &format!("amf constellation `{id}` instance r"))?;
                    rotation_degrees(values[0], values[1], values[2])
                } else {
                    Mat3::identity()
                };
                instances.push(AmfInstance { target: target.to_string(), transform: Affine { linear, translation } });
            }
            if constellation_index.contains_key(id) {
                return Err(Error::invalid_input(format!("amf: duplicate constellation id `{id}`")));
            }
            constellation_index.insert(id.to_string(), constellations.len());
            constellations.push(AmfConstellation { id: id.to_string(), instances });
            continue;
        }
        if !name.eq_ignore_ascii_case("object") {
            continue;
        }
        let Some(id) = xml_attr(child, "id").map(str::trim).filter(|id| !id.is_empty()) else {
            return Err(Error::invalid_input("amf: object is missing its id"));
        };
        if object_index.contains_key(id) {
            return Err(Error::invalid_input(format!("amf: duplicate object id `{id}`")));
        }
        let object_name = metadata_name(child).unwrap_or_else(|| format!("object_{id}"));
        let object_color = direct_color(child, &format!("amf object `{id}` color"))?;
        let Some(mesh_element) = find_child(child, "mesh") else {
            warnings.push(format!("amf: object `{id}` has no <mesh> and was skipped"));
            continue;
        };
        let Some(vertices_element) = find_child(mesh_element, "vertices") else {
            warnings.push(format!("amf: object `{id}` has no <vertices> and was skipped"));
            continue;
        };
        let mut vertices: Vec<[f32; 3]> = Vec::new();
        let mut vertex_colors: Vec<Option<AmfColor>> = Vec::new();
        for vertex_element in element_children(vertices_element) {
            if !local_name(&vertex_element.name).eq_ignore_ascii_case("vertex") {
                continue;
            }
            if find_child(vertex_element, "normal").is_some() && !normal_warned {
                normal_warned = true;
                warnings.push("amf: vertex curvature normals are not interpolated".into());
            }
            let Some(coordinates) = find_child(vertex_element, "coordinates") else {
                return Err(Error::invalid_input(format!("amf: object `{id}` vertex has no coordinates")));
            };
            let read_coord = |axis: &str| -> Result<f32, Error> {
                let text = child_text(coordinates, axis)
                    .ok_or_else(|| Error::invalid_input(format!("amf: object `{id}` coordinates lack <{axis}>")))?;
                let value = parse_f32(&text, &format!("amf object `{id}` coordinate {axis}"))?;
                Ok(value * unit_scale)
            };
            vertices.push([read_coord("x")?, read_coord("y")?, read_coord("z")?]);
            vertex_colors.push(direct_color(vertex_element, &format!("amf object `{id}` vertex color"))?);
        }
        if vertices.is_empty() {
            warnings.push(format!("amf: object `{id}` has no vertices and was skipped"));
            continue;
        }

        let mut triangles: Vec<AmfTriangle> = Vec::new();
        let mut volume_count = 0usize;
        for volume in element_children(mesh_element) {
            if !local_name(&volume.name).eq_ignore_ascii_case("volume") {
                continue;
            }
            volume_count += 1;
            let volume_color = direct_color(volume, &format!("amf object `{id}` volume color"))?;
            let material_color = match xml_attr(volume, "materialid").map(str::trim).filter(|value| !value.is_empty()) {
                Some("0") => {
                    warnings.push(format!("amf: object `{id}` volume references void material 0"));
                    None
                }
                Some(material_id) => {
                    material_references += 1;
                    match materials.get(material_id) {
                        Some(material) => Some(material.color),
                        None => {
                            if strict {
                                return Err(Error::invalid_input(format!(
                                    "amf: object `{id}` volume references unknown material `{material_id}`"
                                )));
                            }
                            warnings.push(format!(
                                "amf: object `{id}` volume references unknown material `{material_id}`"
                            ));
                            None
                        }
                    }
                }
                None => None,
            };
            let fallback_color = volume_color.or(object_color).or(material_color);
            for triangle_element in element_children(volume) {
                if !local_name(&triangle_element.name).eq_ignore_ascii_case("triangle") {
                    continue;
                }
                let read_index = |key: &str| -> Result<usize, Error> {
                    let text = child_text(&triangle_element, key)
                        .ok_or_else(|| Error::invalid_input(format!("amf: object `{id}` triangle lacks <{key}>")))?;
                    let value = text
                        .parse::<usize>()
                        .map_err(|_| Error::invalid_input(format!("amf: object `{id}` triangle <{key}> `{text}` is not an index")))?;
                    if value >= vertices.len() {
                        return Err(Error::invalid_input(format!(
                            "amf: object `{id}` triangle references vertex {value} but only {} are declared",
                            vertices.len()
                        )));
                    }
                    Ok(value)
                };
                let v1 = read_index("v1")?;
                let v2 = read_index("v2")?;
                let v3 = read_index("v3")?;
                if element_children(&triangle_element).any(|item| {
                    let name = local_name(&item.name).to_ascii_lowercase();
                    name == "utex1" || name == "utex2" || name == "utex3" || name == "vtex1" || name == "vtex2" || name == "vtex3"
                }) && !texture_coords_warned
                {
                    texture_coords_warned = true;
                    warnings.push("amf: triangle texture coordinates are not mapped".into());
                }
                let triangle_color = direct_color(&triangle_element, &format!("amf object `{id}` triangle color"))?;
                let corner_colors = [vertex_colors[v1], vertex_colors[v2], vertex_colors[v3]];
                let uniform_vertex_color = match corner_colors {
                    [Some(a), Some(b), Some(c)] if a == b && b == c => Some(a),
                    [a, b, c] if a.is_some() || b.is_some() || c.is_some() => {
                        if !vertex_color_mixed_warned {
                            vertex_color_mixed_warned = true;
                            warnings.push(
                                "amf: per-vertex colour gradients are not interpolated; a flat material was used".into(),
                            );
                        }
                        None
                    }
                    _ => None,
                };
                let color = triangle_color.or(uniform_vertex_color).or(fallback_color);
                triangles.push(AmfTriangle { vertices: [v1, v2, v3], color });
            }
        }
        if volume_count == 0 || triangles.is_empty() {
            warnings.push(format!("amf: object `{id}` has no triangles and was skipped"));
            continue;
        }
        object_index.insert(id.to_string(), objects.len());
        objects.push(AmfObjectDef { id: id.to_string(), name: object_name, vertices, triangles });
    }

    if objects.is_empty() {
        return Err(Error::invalid_input("amf: file declares no renderable objects"));
    }

    let mut placements = Vec::new();
    if constellations.is_empty() {
        for object in &objects {
            placements.push(AmfPlacement { object_id: object.id.clone(), transform: Affine::identity() });
        }
    } else {
        let mut referenced_constellations: BTreeSet<String> = BTreeSet::new();
        for constellation in &constellations {
            for instance in &constellation.instances {
                if constellation_index.contains_key(&instance.target) {
                    referenced_constellations.insert(instance.target.clone());
                }
            }
        }
        for constellation in &constellations {
            if referenced_constellations.contains(&constellation.id) {
                continue;
            }
            let mut stack = BTreeSet::new();
            place_constellation(
                &constellation.id,
                Affine::identity(),
                &constellations,
                &constellation_index,
                &objects,
                &object_index,
                &mut placements,
                0,
                &mut stack,
            )?;
        }
        if placements.is_empty() {
            return Err(Error::invalid_input("amf: constellations do not place any renderable object"));
        }
        let placed: BTreeSet<&str> = placements.iter().map(|placement| placement.object_id.as_str()).collect();
        let orphaned = objects.iter().filter(|object| !placed.contains(object.id.as_str())).count();
        if orphaned > 0 {
            warnings.push(format!("amf: {orphaned} object(s) are not referenced by any constellation and were not imported"));
        }
    }

    Ok(AmfScene {
        objects,
        object_index,
        constellations,
        constellation_index,
        placements,
        name_hints,
        warnings,
        material_references,
    })
}

#[allow(clippy::too_many_arguments)]
fn place_constellation(
    constellation_id: &str,
    parent: Affine,
    constellations: &[AmfConstellation],
    constellation_index: &BTreeMap<String, usize>,
    objects: &[AmfObjectDef],
    object_index: &BTreeMap<String, usize>,
    placements: &mut Vec<AmfPlacement>,
    depth: usize,
    stack: &mut BTreeSet<String>,
) -> Result<(), Error> {
    if depth > 64 {
        return Err(Error::invalid_input("amf: constellation nesting exceeds 64 levels"));
    }
    if !stack.insert(constellation_id.to_string()) {
        return Err(Error::invalid_input(format!(
            "amf: constellation `{constellation_id}` participates in a cycle"
        )));
    }
    let constellation = &constellations[*constellation_index
        .get(constellation_id)
        .ok_or_else(|| Error::invalid_input(format!("amf: unknown constellation `{constellation_id}`")))?];
    for instance in &constellation.instances {
        let world = parent.compose(&instance.transform);
        if let Some(index) = constellation_index.get(&instance.target) {
            let _ = index;
            place_constellation(
                &instance.target,
                world,
                constellations,
                constellation_index,
                objects,
                object_index,
                placements,
                depth + 1,
                stack,
            )?;
        } else if let Some(index) = object_index.get(&instance.target) {
            let _ = &objects[*index];
            placements.push(AmfPlacement { object_id: instance.target.clone(), transform: world });
        } else {
            return Err(Error::invalid_input(format!(
                "amf: constellation `{constellation_id}` instance references unknown object or constellation `{}`",
                instance.target
            )));
        }
    }
    stack.remove(constellation_id);
    Ok(())
}

fn build_amf_document(scene: AmfScene, strict: bool) -> Result<(MeshDocument, ImportReport), Error> {
    if scene.placements.is_empty() {
        return Err(Error::invalid_input("amf: file has no renderable placements"));
    }
    let mut report = ImportReport::default();
    report.warnings.extend(scene.warnings);
    let _ = (&scene.constellations, &scene.constellation_index, &scene.object_index, scene.material_references);
    let mut document = MeshDocument::new();
    let mut material_cache: BTreeMap<AmfColor, u16> = BTreeMap::new();
    let mut used_definitions = BTreeSet::new();
    let mut used_objects = BTreeSet::new();
    let mut skipped_faces = 0usize;
    let mut emitted_faces = 0usize;

    for placement in &scene.placements {
        let object = scene
            .objects
            .iter()
            .find(|object| object.id == placement.object_id)
            .ok_or_else(|| Error::invalid_input(format!("amf: unknown object `{}`", placement.object_id)))?;
        let label = if object.name.trim().is_empty() {
            format!("object_{}", object.id)
        } else {
            object.name.trim().to_string()
        };
        let flip_winding = placement.transform.linear.determinant() < 0.0;
        let mut mesh = Mesh::new();
        let mut vertex_ids: Vec<VertexId> = Vec::with_capacity(object.vertices.len());
        for vertex in &object.vertices {
            let world = placement.transform.apply(*vertex);
            if !world.iter().all(|value| value.is_finite()) {
                return Err(Error::invalid_input(format!("amf: object `{label}` produced a non-finite vertex")));
            }
            vertex_ids.push(mesh.add_vertex(world));
        }
        let mut shape_skipped = 0usize;
        for triangle in &object.triangles {
            let mut ids = [vertex_ids[triangle.vertices[0]], vertex_ids[triangle.vertices[1]], vertex_ids[triangle.vertices[2]]];
            if flip_winding {
                ids.swap(1, 2);
            }
            if ids[0] == ids[1] || ids[1] == ids[2] || ids[0] == ids[2] {
                shape_skipped += 1;
                if strict {
                    return Err(Error::invalid_input(format!("amf: object `{label}` contains a degenerate triangle")));
                }
                continue;
            }
            let face = mesh
                .add_face(&ids)
                .map_err(|error| Error::invalid_input(format!("amf: object `{label}`: {}", error.message)))?;
            if let Some(color) = triangle.color {
                let slot = if let Some(slot) = material_cache.get(&color) {
                    *slot
                } else {
                    let base_name = scene
                        .name_hints
                        .get(&color)
                        .cloned()
                        .unwrap_or_else(|| format!("amf_rgba_{}", color.name_suffix()));
                    let slot = add_static_material(
                        &mut document,
                        &mut report,
                        &BTreeMap::new(),
                        &StaticMaterialSpec {
                            name: &base_name,
                            base_linear: color.into_linear(),
                            roughness: 0.75,
                            double_sided: true,
                            texture_uri: None,
                        },
                    )?;
                    material_cache.insert(color, slot);
                    slot
                };
                mesh.set_material(face, slot)?;
            }
            emitted_faces += 1;
        }
        skipped_faces += shape_skipped;
        if mesh.face_count() == 0 {
            report.warnings.push(format!("amf: object `{label}` has no renderable triangles and was skipped"));
            continue;
        }
        let definition_name = dedupe_name(&label, &used_definitions);
        used_definitions.insert(definition_name.clone());
        let object_name = dedupe_name(&label, &used_objects);
        used_objects.insert(object_name.clone());
        let definition = document.add_definition(&definition_name, mesh)?;
        document.add_object(&object_name, definition, Affine3::IDENTITY)?;
    }
    if document.objects().is_empty() {
        return Err(Error::invalid_input("amf: file has no renderable mesh objects"));
    }
    if skipped_faces > 0 {
        report.warnings.push(format!("amf: skipped {skipped_faces} degenerate triangle(s)"));
    }
    report.definitions = document.definitions().len();
    report.objects = document.objects().len();
    report.materials = document.materials().len();
    report.vertices = document.definitions().iter().map(|entry| entry.mesh.vertices().count()).sum();
    report.faces = emitted_faces;
    report.textures = document.textures().len();
    Ok((document, report))
}