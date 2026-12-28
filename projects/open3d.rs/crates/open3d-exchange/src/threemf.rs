//! Native 3MF (3D Manufacturing Format) package reader.
//!
//! A 3MF file is an OPC ZIP archive whose main model part is XML. This adapter
//! reads the core mesh, object/components tree, build transforms, units,
//! basematerials/colorgroup properties and texture2dgroup UVs. Color groups are
//! mapped to document material slots; texture groups bind the package image and
//! per-corner texture coordinates. Unknown extension resources are reported.

use std::collections::{BTreeMap, BTreeSet};

use boost_source::binary::MemorySource;
use data_binary_core::{Budget, BudgetTracker};
use data_text_xml::XmlValue;
use data_text_xml::ast::XmlElement;
use geometry::Affine3;
use media_mesh::{CornerUv, ImportReport, Mesh, MeshDocument, VertexId};
use media_types::Error;

use crate::static_util::{StaticMaterialSpec, add_static_material, dedupe_name, srgb_rgba_to_linear};

/// Imports one 3MF package into an editable document.
pub(crate) fn import_threemf_asset(bytes: &[u8], strict: bool) -> Result<(MeshDocument, ImportReport), Error> {
    if !bytes.starts_with(b"PK\x03\x04") {
        return Err(Error::invalid_input("3mf: package does not start with a ZIP local header"));
    }
    let package = ThreeMfPackage::open(bytes)?;
    let model_member = package.find_model_member()?;
    let model_bytes = package.read_member(model_member)?;
    let model_text = std::str::from_utf8(&model_bytes)
        .map_err(|error| Error::invalid_input(format!("3mf: model part is not UTF-8: {error}")))?;
    let root_value = data_text_xml::parse(model_text).map_err(|error| Error::invalid_input(format!("3mf: model XML: {error}")))?;
    let model = find_first_element(&root_value, "model")
        .ok_or_else(|| Error::invalid_input("3mf: model part has no <model> root element"))?;

    let unit_scale = parse_unit(model)?;
    let mut report = ImportReport::default();
    if let Some(required) = attr(model, "requiredextensions") {
        for extension in required.split_ascii_whitespace() {
            if !extension.is_empty() {
                report.warnings.push(format!("3mf: required extension `{extension}` is not implemented; its elements may be ignored"));
            }
        }
    }

    let mut resources_element: Option<&XmlElement> = None;
    let mut build_element: Option<&XmlElement> = None;
    for child in element_children(model) {
        match local_name(&child.name) {
            "resources" => resources_element = Some(child),
            "build" => build_element = Some(child),
            _ => {}
        }
    }
    let Some(resources_element) = resources_element else {
        return Err(Error::invalid_input("3mf: model has no <resources> element"));
    };
    let mut parsed = ParsedResources::default();
    parse_resources(resources_element, &mut parsed, &mut report)?;
    if parsed.objects.is_empty() {
        return Err(Error::invalid_input("3mf: model resources declare no objects"));
    }

    let mut placements: Vec<Placement> = Vec::new();
    if let Some(build) = build_element {
        for item in element_children(build) {
            if local_name(&item.name) != "item" {
                continue;
            }
            let Some(object_id) = attr(item, "objectid") else {
                return Err(Error::invalid_input("3mf: build item is missing objectid"));
            };
            let transform = parse_transform(attr(item, "transform"), "build item")?;
            let mut path = BTreeSet::new();
            instantiate(object_id, transform, None, 0, &parsed.objects, &mut placements, &mut path, strict, &mut report)?;
        }
    }
    if placements.is_empty() {
        // Some minimal writers omit <build>. Preview mode imports each top-level
        // mesh object at identity; strict mode refuses the malformed package.
        if strict {
            return Err(Error::invalid_input("3mf: build has no importable items"));
        }
        report.warnings.push("3mf: build section is empty; mesh objects were placed at identity".into());
        for (id, object) in &parsed.objects {
            if object.mesh.is_some() {
                placements.push(Placement {
                    object_id: id.clone(),
                    name: object.name.clone(),
                    transform: identity_transform(),
                    default_property: object.default_property.clone(),
                    double_sided: object.double_sided.unwrap_or(true),
                });
            }
        }
    }
    if placements.is_empty() {
        return Err(Error::invalid_input("3mf: package contains no renderable mesh objects"));
    }

    let images = package.image_resources();
    let mut document = MeshDocument::new();
    let mut material_slots: MaterialCache = MaterialCache::default();
    let materials_active = !parsed.groups.is_empty();
    let mut fallback_slots: BTreeMap<bool, u16> = BTreeMap::new();

    let mut used_definitions: BTreeSet<String> = BTreeSet::new();
    let mut used_objects: BTreeSet<String> = BTreeSet::new();
    let mut skipped_faces = 0usize;
    for placement in &placements {
        let object = parsed
            .objects
            .get(&placement.object_id)
            .ok_or_else(|| Error::invalid_input(format!("3mf: build references unknown object `{}`", placement.object_id)))?;
        let Some(mesh_def) = &object.mesh else { continue };
        let label = if placement.name.trim().is_empty() { format!("object_{}", object.id) } else { placement.name.trim().to_string() };
        let fallback_slot = if materials_active {
            if let Some(slot) = fallback_slots.get(&placement.double_sided) {
                Some(*slot)
            } else {
                let slot = add_static_material(
                    &mut document,
                    &mut report,
                    &images,
                    &StaticMaterialSpec {
                        name: "3mf_default",
                        base_linear: [0.72, 0.72, 0.72, 1.0],
                        roughness: 0.75,
                        double_sided: placement.double_sided,
                        texture_uri: None,
                    },
                )?;
                fallback_slots.insert(placement.double_sided, slot);
                Some(slot)
            }
        } else {
            None
        };
        let mut mesh = Mesh::new();
        let transform = placement.transform;
        let flip_winding = linear_determinant(&transform) < 0.0;
        let mut vertex_ids: Vec<VertexId> = Vec::with_capacity(mesh_def.vertices.len());
        for vertex in &mesh_def.vertices {
            let transformed = apply_transform(&transform, *vertex, unit_scale);
            if !transformed.iter().all(|value| value.is_finite()) {
                return Err(Error::invalid_input(format!("3mf: object `{label}` has a non-finite transformed vertex")));
            }
            vertex_ids.push(mesh.add_vertex(transformed));
        }
        let mut uv_samples: Vec<CornerUv> = Vec::new();
        let mut mixed_color_faces = 0usize;
        for (triangle_index, triangle) in mesh_def.triangles.iter().enumerate() {
            let order = if flip_winding { [triangle.v[0], triangle.v[2], triangle.v[1]] } else { triangle.v };
            if order.iter().any(|index| *index >= vertex_ids.len()) {
                return Err(Error::invalid_input(format!(
                    "3mf: object `{label}` triangle {triangle_index} references missing vertex"
                )));
            }
            let ids = [vertex_ids[order[0]], vertex_ids[order[1]], vertex_ids[order[2]]];
            if ids[0] == ids[1] || ids[1] == ids[2] || ids[0] == ids[2] {
                skipped_faces += 1;
                if strict {
                    return Err(Error::invalid_input(format!("3mf: object `{label}` triangle {triangle_index} is degenerate")));
                }
                continue;
            }
            let face = mesh.add_face(&ids).map_err(|error| Error::invalid_input(format!("3mf: object `{label}`: {}", error.message)))?;

            let effective_property = match (&triangle.property, &placement.default_property) {
                (Some(property), _) => Some(property.clone()),
                (None, Some(property)) => Some(property.clone()),
                (None, None) => None,
            };
            let slot = match effective_property {
                Some((pid, indices)) => match parsed.groups.get(&pid) {
                    Some(PropertyGroup::Colors(colors)) => {
                        let resolved = [indices[0], indices[1], indices[2]];
                        if resolved[0] != resolved[1] || resolved[0] != resolved[2] {
                            // Corner-varying colours are preserved on the first corner's
                            // slot because the document material model binds per face.
                            mixed_color_faces += 1;
                        }
                        let color = colors.get(resolved[0]).copied().ok_or_else(|| {
                            Error::invalid_input(format!("3mf: object `{label}` triangle {triangle_index} property index {} is out of range", resolved[0]))
                        })?;
                        Some(material_slots.color_slot(&mut document, &mut report, &images, color, placement.double_sided)?)
                    }
                    Some(PropertyGroup::Texture { texture_path, coords, texture_id }) => {
                        let path = match texture_path {
                            Some(path) => path.clone(),
                            None => match parsed.texture_paths.get(texture_id) {
                                Some(path) => path.clone(),
                                None => {
                                    if strict {
                                        return Err(Error::invalid_input(format!("3mf: texture2dgroup `{pid}` references unknown texture2d `{texture_id}`")));
                                    }
                                    report.warnings.push(format!("3mf: texture2dgroup `{pid}` references unknown texture2d `{texture_id}`"));
                                    String::new()
                                }
                            },
                        };
                        if !path.is_empty() {
                            let mut uvs = [[0.0f32; 2]; 3];
                            for (corner, property_index) in indices.iter().enumerate() {
                                let uv = coords.get(*property_index).copied().ok_or_else(|| {
                                    Error::invalid_input(format!("3mf: texture2dgroup `{pid}` index {property_index} is out of range"))
                                })?;
                                uvs[corner] = [uv[0], uv[1]];
                            }
                            // 3MF tex2coord coordinates use an upper-left origin; document corner UVs use V-up.
                            let uv_order = if flip_winding { [0usize, 2, 1] } else { [0usize, 1, 2] };
                            for corner in 0..3 {
                                let uv = uvs[uv_order[corner]];
                                uv_samples.push(CornerUv { face, corner: corner as u32, uv: [uv[0], 1.0 - uv[1]] });
                            }
                            if !images.contains_key(&path) {
                                if strict {
                                    return Err(Error::invalid_input(format!("3mf: texture `{path}` is missing from the package")));
                                }
                                report.warnings.push(format!("3mf: texture `{path}` is missing from the package"));
                            }
                            Some(material_slots.texture_slot(&mut document, &mut report, &images, &path, placement.double_sided)?)
                        } else {
                            fallback_slot
                        }
                    }
                    Some(PropertyGroup::Unsupported(kind)) => {
                        if strict {
                            return Err(Error::invalid_input(format!("3mf: property group `{pid}` ({kind}) is not supported")));
                        }
                        report.warnings.push(format!("3mf: property group `{pid}` ({kind}) is not supported; fallback material used"));
                        fallback_slot
                    }
                    None => {
                        if strict {
                            return Err(Error::invalid_input(format!("3mf: property group `{pid}` is not declared")));
                        }
                        report.warnings.push(format!("3mf: property group `{pid}` is not declared; fallback material used"));
                        fallback_slot
                    }
                },
                None => fallback_slot,
            };
            if let Some(slot) = slot {
                mesh.set_material(face, slot)?;
            }
        }
        if mesh.face_count() == 0 {
            report.warnings.push(format!("3mf: object `{label}` has no renderable faces and was skipped"));
            continue;
        }
        mesh.set_corner_uvs(&uv_samples)?;
        report.uv_corners += uv_samples.len();
        if mixed_color_faces > 0 {
            report.warnings.push(format!(
                "3mf: object `{label}` has {mixed_color_faces} triangle(s) with corner-varying colour indices; the first corner colour is used per face"
            ));
        }
        let definition_name = dedupe_name(&label, &used_definitions);
        used_definitions.insert(definition_name.clone());
        let object_name = dedupe_name(&label, &used_objects);
        used_objects.insert(object_name.clone());
        let definition = document.add_definition(&definition_name, mesh)?;
        document.add_object(&object_name, definition, Affine3::IDENTITY)?;
    }

    if document.objects().is_empty() {
        return Err(Error::invalid_input("3mf: package has no renderable mesh after expand"));
    }
    if skipped_faces > 0 {
        report.warnings.push(format!("3mf: skipped {skipped_faces} degenerate triangle(s)"));
    }
    report.definitions = document.definitions().len();
    report.objects = document.objects().len();
    report.materials = document.materials().len();
    report.vertices = document.definitions().iter().map(|entry| entry.mesh.vertices().count()).sum();
    report.faces = document.definitions().iter().map(|entry| entry.mesh.face_count()).sum();
    report.textures = document.textures().len();
    Ok((document, report))
}

struct ThreeMfPackage {
    source: MemorySource,
    index: data_binary_zip::ZipArchiveIndex,
}

impl ThreeMfPackage {
    fn open(bytes: &[u8]) -> Result<Self, Error> {
        let source = MemorySource::from_bytes("threemf", bytes.to_vec());
        let index = data_binary_zip::index_zip(&source).map_err(|error| Error::invalid_input(format!("3mf: {error}")))?;
        Ok(Self { source, index })
    }

    fn member_name(member: &data_binary_zip::ZipMember) -> String {
        String::from_utf8_lossy(&member.raw_name).replace('\\', "/")
    }

    fn find_model_member(&self) -> Result<&data_binary_zip::ZipMember, Error> {
        let members: Vec<&data_binary_zip::ZipMember> = self.index.members.iter().filter(|member| !Self::member_name(member).ends_with('/')).collect();
        if let Some(exact) = members.iter().find(|member| Self::member_name(member).eq_ignore_ascii_case("3D/3dmodel.model")) {
            return Ok(*exact);
        }
        if let Some(model) = members.iter().find(|member| {
            let name = Self::member_name(member).to_ascii_lowercase();
            name.contains("3d/") && name.ends_with(".model")
        }) {
            return Ok(*model);
        }
        if let Some(model) = members.iter().find(|member| Self::member_name(member).to_ascii_lowercase().ends_with(".model")) {
            return Ok(*model);
        }
        Err(Error::invalid_input("3mf: package contains no `.model` part"))
    }

    fn read_member(&self, member: &data_binary_zip::ZipMember) -> Result<Vec<u8>, Error> {
        let mut ledger = BudgetTracker::new(Budget {
            max_read_bytes: 512 * 1024 * 1024,
            max_decoded_bytes: 512 * 1024 * 1024,
            max_container_members: 65_536,
            ..Default::default()
        });
        data_binary_zip::read_member_payload(self.source.clone(), member, &mut ledger)
            .map_err(|error| Error::invalid_input(format!("3mf: member `{}`: {error}", Self::member_name(member))))
    }

    fn image_resources(&self) -> BTreeMap<String, Vec<u8>> {
        let mut images = BTreeMap::new();
        for member in &self.index.members {
            let name = Self::member_name(member);
            if name.ends_with('/') {
                continue;
            }
            let lower = name.to_ascii_lowercase();
            if !(lower.ends_with(".png") || lower.ends_with(".jpg") || lower.ends_with(".jpeg") || lower.ends_with(".bmp") || lower.ends_with(".tga")) {
                continue;
            }
            if let Ok(bytes) = self.read_member(member) {
                let key = name.trim_start_matches('/').to_string();
                images.insert(key.clone(), bytes.clone());
                images.insert(name.clone(), bytes);
            }
        }
        images
    }
}

#[derive(Default)]
struct ParsedResources {
    objects: BTreeMap<String, ObjectDef>,
    groups: BTreeMap<String, PropertyGroup>,
    texture_paths: BTreeMap<String, String>,
}

struct ObjectDef {
    id: String,
    name: String,
    mesh: Option<MeshDef>,
    components: Vec<ComponentRef>,
    default_property: Option<(String, [usize; 3])>,
    double_sided: Option<bool>,
}

struct MeshDef {
    vertices: Vec<[f32; 3]>,
    triangles: Vec<TriangleDef>,
}

struct TriangleDef {
    v: [usize; 3],
    property: Option<(String, [usize; 3])>,
}

struct ComponentRef {
    object_id: String,
    transform: Transform,
    default_property: Option<(String, [usize; 3])>,
}

enum PropertyGroup {
    Colors(Vec<[u8; 4]>),
    Texture { texture_id: String, texture_path: Option<String>, coords: Vec<[f32; 2]> },
    Unsupported(&'static str),
}

#[derive(Default)]
struct MaterialCache {
    colors: BTreeMap<([u8; 4], bool), u16>,
    textures: BTreeMap<(String, bool), u16>,
}

impl MaterialCache {
    fn color_slot(
        &mut self,
        document: &mut MeshDocument,
        report: &mut ImportReport,
        images: &BTreeMap<String, Vec<u8>>,
        color: [u8; 4],
        double_sided: bool,
    ) -> Result<u16, Error> {
        if let Some(slot) = self.colors.get(&(color, double_sided)) {
            return Ok(*slot);
        }
        let linear = srgb_rgba_to_linear([color[0] as f32 / 255.0, color[1] as f32 / 255.0, color[2] as f32 / 255.0], color[3] as f32 / 255.0);
        let name = format!("3mf_rgba_{:02x}{:02x}{:02x}{:02x}", color[0], color[1], color[2], color[3]);
        let slot = add_static_material(
            document,
            report,
            images,
            &StaticMaterialSpec { name: &name, base_linear: linear, roughness: 0.75, double_sided, texture_uri: None },
        )?;
        self.colors.insert((color, double_sided), slot);
        Ok(slot)
    }

    fn texture_slot(
        &mut self,
        document: &mut MeshDocument,
        report: &mut ImportReport,
        images: &BTreeMap<String, Vec<u8>>,
        path: &str,
        double_sided: bool,
    ) -> Result<u16, Error> {
        if let Some(slot) = self.textures.get(&(path.to_string(), double_sided)) {
            return Ok(*slot);
        }
        let clean_path = path.trim_start_matches('/').to_string();
        let basename = clean_path.rsplit('/').next().unwrap_or("texture");
        let slot = add_static_material(
            document,
            report,
            images,
            &StaticMaterialSpec {
                name: &format!("3mf_{basename}"),
                base_linear: [1.0, 1.0, 1.0, 1.0],
                roughness: 0.7,
                double_sided,
                texture_uri: Some(&clean_path),
            },
        )?;
        self.textures.insert((path.to_string(), double_sided), slot);
        self.textures.insert((clean_path, double_sided), slot);
        Ok(slot)
    }
}

struct Placement {
    object_id: String,
    name: String,
    transform: Transform,
    default_property: Option<(String, [usize; 3])>,
    double_sided: bool,
}

type Transform = [f32; 12];

fn identity_transform() -> Transform {
    [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]
}

fn parse_unit(model: &XmlElement) -> Result<f32, Error> {
    let Some(unit) = attr(model, "unit") else { return Ok(1.0) };
    let scale = match unit.to_ascii_lowercase().as_str() {
        "micron" => 0.001,
        "millimeter" => 1.0,
        "centimeter" => 10.0,
        "inch" => 25.4,
        "foot" => 304.8,
        "meter" => 1000.0,
        other => return Err(Error::invalid_input(format!("3mf: unsupported unit `{other}`"))),
    };
    Ok(scale)
}

fn parse_resources(resources: &XmlElement, parsed: &mut ParsedResources, report: &mut ImportReport) -> Result<(), Error> {
    let mut pending_texture_groups: Vec<(String, String, Vec<[f32; 2]>)> = Vec::new();
    for child in element_children(resources) {
        match local_name(&child.name) {
            "basematerials" => {
                let id = attr(child, "id").ok_or_else(|| Error::invalid_input("3mf: basematerials is missing id"))?.to_string();
                let mut colors = Vec::new();
                for base in element_children(child) {
                    if local_name(&base.name) != "base" {
                        continue;
                    }
                    let color = attr(base, "displaycolor")
                        .ok_or_else(|| Error::invalid_input(format!("3mf: basematerials `{id}` entry is missing displaycolor")))
                        .and_then(parse_hex_color)?;
                    colors.push(color);
                }
                parsed.groups.insert(id, PropertyGroup::Colors(colors));
            }
            "colorgroup" => {
                let id = attr(child, "id").ok_or_else(|| Error::invalid_input("3mf: colorgroup is missing id"))?.to_string();
                let mut colors = Vec::new();
                for entry in element_children(child) {
                    if local_name(&entry.name) != "color" {
                        continue;
                    }
                    let color = attr(entry, "color").ok_or_else(|| Error::invalid_input(format!("3mf: colorgroup `{id}` entry is missing color")))?;
                    colors.push(parse_hex_color(color)?);
                }
                parsed.groups.insert(id, PropertyGroup::Colors(colors));
            }
            "texture2d" => {
                if let Some(id) = attr(child, "id") {
                    if let Some(path) = attr(child, "path") {
                        parsed.texture_paths.insert(id.to_string(), path.trim_start_matches('/').replace('\\', "/"));
                    }
                }
            }
            "texture2dgroup" => {
                let id = attr(child, "id").ok_or_else(|| Error::invalid_input("3mf: texture2dgroup is missing id"))?.to_string();
                let texid = attr(child, "texid").ok_or_else(|| Error::invalid_input(format!("3mf: texture2dgroup `{id}` is missing texid")))?.to_string();
                let mut coords = Vec::new();
                for coord in element_children(child) {
                    if local_name(&coord.name) != "tex2coord" {
                        continue;
                    }
                    let u = attr(coord, "u").and_then(|text| text.parse::<f32>().ok()).ok_or_else(|| Error::invalid_input(format!("3mf: texture2dgroup `{id}` has an invalid u value")))?;
                    let v = attr(coord, "v").and_then(|text| text.parse::<f32>().ok()).ok_or_else(|| Error::invalid_input(format!("3mf: texture2dgroup `{id}` has an invalid v value")))?;
                    coords.push([u, v]);
                }
                pending_texture_groups.push((id, texid, coords));
            }
            "object" => {
                let object = parse_object(child, report)?;
                if parsed.objects.contains_key(&object.id) {
                    return Err(Error::invalid_input(format!("3mf: object id `{}` is declared twice", object.id)));
                }
                parsed.objects.insert(object.id.clone(), object);
            }
            "composite" | "multiproperties" => {
                if let Some(id) = attr(child, "id") {
                    parsed.groups.insert(id.to_string(), PropertyGroup::Unsupported("composite properties"));
                }
            }
            "metadatagroup" | "slice" | "beamset" | "triangleset" => {}
            other => {
                report.warnings.push(format!("3mf: resource element `{other}` is not mapped"));
            }
        }
    }
    for (id, texid, coords) in pending_texture_groups {
        let texture_path = parsed.texture_paths.get(&texid).cloned();
        parsed.groups.insert(id, PropertyGroup::Texture { texture_id: texid, texture_path, coords });
    }
    Ok(())
}

fn parse_object(element: &XmlElement, report: &mut ImportReport) -> Result<ObjectDef, Error> {
    let id = attr(element, "id").ok_or_else(|| Error::invalid_input("3mf: object is missing id"))?.to_string();
    let name = attr(element, "name").unwrap_or("").to_string();
    let default_property = match attr(element, "pid") {
        Some(pid) => {
            let index = attr(element, "pindex").and_then(|text| text.parse::<usize>().ok()).unwrap_or(0);
            Some((pid.to_string(), [index, index, index]))
        }
        None => None,
    };
    let mut object = ObjectDef {
        id,
        name,
        mesh: None,
        components: Vec::new(),
        default_property,
        double_sided: None,
    };
    for child in element_children(element) {
        match local_name(&child.name) {
            "metadatagroup" => {
                for metadata in element_children(child) {
                    if !local_name(&metadata.name).eq_ignore_ascii_case("metadata") {
                        continue;
                    }
                    if !attr(metadata, "name").is_some_and(|name| name.eq_ignore_ascii_case("open3d:doubleSided")) {
                        continue;
                    }
                    let value = element_text(metadata);
                    object.double_sided = match value.trim().to_ascii_lowercase().as_str() {
                        "0" | "false" => Some(false),
                        "1" | "true" => Some(true),
                        _ => None,
                    };
                }
            }
            "mesh" => {
                object.mesh = Some(parse_mesh(child, report)?);
            }
            "components" => {
                for component in element_children(child) {
                    if local_name(&component.name) != "component" {
                        continue;
                    }
                    let object_id = attr(component, "objectid").ok_or_else(|| Error::invalid_input("3mf: component is missing objectid"))?.to_string();
                    let transform = parse_transform(attr(component, "transform"), "component")?;
                    let default_property = match attr(component, "pid") {
                        Some(pid) => {
                            let index = attr(component, "pindex").and_then(|text| text.parse::<usize>().ok()).unwrap_or(0);
                            Some((pid.to_string(), [index, index, index]))
                        }
                        None => None,
                    };
                    object.components.push(ComponentRef { object_id, transform, default_property });
                }
            }
            _ => {}
        }
    }
    Ok(object)
}

fn parse_mesh(element: &XmlElement, report: &mut ImportReport) -> Result<MeshDef, Error> {
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    for child in element_children(element) {
        match local_name(&child.name) {
            "vertices" => {
                for vertex in element_children(child) {
                    if local_name(&vertex.name) != "vertex" {
                        continue;
                    }
                    let x = parse_required_f32(vertex, "x", "vertex")?;
                    let y = parse_required_f32(vertex, "y", "vertex")?;
                    let z = parse_required_f32(vertex, "z", "vertex")?;
                    vertices.push([x, y, z]);
                }
            }
            "triangles" => {
                for triangle in element_children(child) {
                    if local_name(&triangle.name) != "triangle" {
                        continue;
                    }
                    let v1 = parse_index_attr(triangle, "v1", "triangle")?;
                    let v2 = parse_index_attr(triangle, "v2", "triangle")?;
                    let v3 = parse_index_attr(triangle, "v3", "triangle")?;
                    let property = match attr(triangle, "pid") {
                        Some(pid) => {
                            let p1 = attr(triangle, "p1").and_then(|text| text.parse::<usize>().ok()).unwrap_or(0);
                            let p2 = attr(triangle, "p2").and_then(|text| text.parse::<usize>().ok()).unwrap_or(p1);
                            let p3 = attr(triangle, "p3").and_then(|text| text.parse::<usize>().ok()).unwrap_or(p1);
                            Some((pid.to_string(), [p1, p2, p3]))
                        }
                        None => None,
                    };
                    triangles.push(TriangleDef { v: [v1, v2, v3], property });
                }
            }
            _ => {}
        }
    }
    if vertices.is_empty() || triangles.is_empty() {
        report.warnings.push("3mf: mesh element has no vertices or no triangles".into());
    }
    Ok(MeshDef { vertices, triangles })
}

fn parse_required_f32(element: &XmlElement, name: &str, context: &str) -> Result<f32, Error> {
    let value = attr(element, name).ok_or_else(|| Error::invalid_input(format!("3mf: {context} is missing `{name}`")))?;
    let parsed = value.parse::<f32>().map_err(|_| Error::invalid_input(format!("3mf: {context} has invalid `{name}` value `{value}`")))?;
    if !parsed.is_finite() {
        return Err(Error::invalid_input(format!("3mf: {context} `{name}` is not finite")));
    }
    Ok(parsed)
}

fn parse_index_attr(element: &XmlElement, name: &str, context: &str) -> Result<usize, Error> {
    let value = attr(element, name).ok_or_else(|| Error::invalid_input(format!("3mf: {context} is missing `{name}`")))?;
    value.parse::<usize>().map_err(|_| Error::invalid_input(format!("3mf: {context} has invalid `{name}` value `{value}`")))
}

fn parse_transform(text: Option<&str>, context: &str) -> Result<Transform, Error> {
    let Some(text) = text else { return Ok(identity_transform()) };
    let values: Vec<f32> = text
        .split_ascii_whitespace()
        .map(|token| token.parse::<f32>().map_err(|_| Error::invalid_input(format!("3mf: {context} transform token `{token}` is not numeric"))))
        .collect::<Result<_, _>>()?;
    if values.len() != 12 || !values.iter().all(|value| value.is_finite()) {
        return Err(Error::invalid_input(format!("3mf: {context} transform needs 12 finite numbers, found {}", values.len())));
    }
    let mut transform = [0.0f32; 12];
    transform.copy_from_slice(&values);
    Ok(transform)
}

fn linear_determinant(matrix: &Transform) -> f32 {
    matrix[0] * (matrix[4] * matrix[8] - matrix[7] * matrix[5])
        - matrix[3] * (matrix[1] * matrix[8] - matrix[7] * matrix[2])
        + matrix[6] * (matrix[1] * matrix[5] - matrix[4] * matrix[2])
}

fn apply_transform(matrix: &Transform, point: [f32; 3], unit_scale: f32) -> [f32; 3] {
    let x = matrix[0] * point[0] + matrix[3] * point[1] + matrix[6] * point[2] + matrix[9];
    let y = matrix[1] * point[0] + matrix[4] * point[1] + matrix[7] * point[2] + matrix[10];
    let z = matrix[2] * point[0] + matrix[5] * point[1] + matrix[8] * point[2] + matrix[11];
    [x * unit_scale, y * unit_scale, z * unit_scale]
}

/// Returns `after(before(p))` for two affine transforms in 3MF row-vector layout.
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

#[allow(clippy::too_many_arguments)]
fn instantiate(
    object_id: &str,
    transform: Transform,
    override_property: Option<(String, [usize; 3])>,
    depth: usize,
    objects: &BTreeMap<String, ObjectDef>,
    placements: &mut Vec<Placement>,
    path: &mut BTreeSet<String>,
    strict: bool,
    report: &mut ImportReport,
) -> Result<(), Error> {
    if depth > 32 {
        return Err(Error::invalid_input("3mf: component nesting exceeds 32 levels"));
    }
    let Some(object) = objects.get(object_id) else {
        if strict {
            return Err(Error::invalid_input(format!("3mf: component references unknown object `{object_id}`")));
        }
        report.warnings.push(format!("3mf: component references unknown object `{object_id}` and was skipped"));
        return Ok(());
    };
    if !path.insert(object_id.to_string()) {
        return Err(Error::invalid_input(format!("3mf: component cycle reaches object `{object_id}`")));
    }
    let effective_property = override_property.clone().or_else(|| object.default_property.clone());
    if object.mesh.is_some() {
        placements.push(Placement {
            object_id: object.id.clone(),
            name: object.name.clone(),
            transform,
            default_property: effective_property.clone(),
            double_sided: object.double_sided.unwrap_or(true),
        });
    }
    for component in &object.components {
        let child_transform = compose_transform(&transform, &component.transform);
        let child_property = component.default_property.clone().or_else(|| effective_property.clone());
        instantiate(&component.object_id, child_transform, child_property, depth + 1, objects, placements, path, strict, report)?;
    }
    path.remove(object_id);
    Ok(())
}

fn parse_hex_color(text: &str) -> Result<[u8; 4], Error> {
    let trimmed = text.trim();
    let Some(hex) = trimmed.strip_prefix('#') else {
        return Err(Error::invalid_input(format!("3mf: colour `{text}` is missing '#'")));
    };
    if hex.len() != 6 && hex.len() != 8 {
        return Err(Error::invalid_input(format!("3mf: colour `{text}` must have 6 or 8 hex digits")));
    }
    let byte = |range: std::ops::Range<usize>| -> Result<u8, Error> {
        u8::from_str_radix(&hex[range], 16).map_err(|_| Error::invalid_input(format!("3mf: colour `{text}` is not hexadecimal")))
    };
    Ok([byte(0..2)?, byte(2..4)?, byte(4..6)?, if hex.len() == 8 { byte(6..8)? } else { 255 }])
}

fn local_name(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn element_text(element: &XmlElement) -> String {
    fn collect(value: &XmlValue, out: &mut String) {
        match value {
            XmlValue::Text(text) | XmlValue::CData(text) => out.push_str(text),
            XmlValue::Element(child) => {
                for value in &child.children {
                    collect(value, out);
                }
            }
            XmlValue::Fragment(values) => {
                for value in values {
                    collect(value, out);
                }
            }
            _ => {}
        }
    }
    let mut out = String::new();
    for value in &element.children {
        collect(value, &mut out);
    }
    out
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

fn find_first_element<'a>(value: &'a XmlValue, name: &str) -> Option<&'a XmlElement> {
    match value {
        XmlValue::Element(element) => {
            if local_name(&element.name) == name {
                return Some(element);
            }
            for child in &element.children {
                if let Some(found) = find_first_element(child, name) {
                    return Some(found);
                }
            }
            None
        }
        XmlValue::Fragment(values) => values.iter().find_map(|child| find_first_element(child, name)),
        _ => None,
    }
}