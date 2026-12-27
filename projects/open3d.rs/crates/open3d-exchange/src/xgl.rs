//! Native XGL (XML Geometry Language) scene importer.
//!
//! Reads the SGI XGL XML subset: `<WORLD>`, `<OBJECT>` with `<TRANSFORM>`
//! (forward/up/position/scale), inline or referenced `<MESH>`, `<P>`/`<N>`/
//! `<TC>`/`<MAT>`/`<TEXTURE>` definitions, `<PREF>`/`<TCREF>`/`<MATREF>`/
//! `<TEXTUREREF>`, triangles `<F>` with `<FV1..3>`, and inline
//! `<TEXTURERGB>`/`<TEXTURERGBA>` pixel data. XGL texture coordinates use an
//! upper-left origin and are flipped into the document's lower-left UV space.
//! Lines, points, patches' non-face elements, shade groups `<S>`, external
//! includes and `<INCLUDE>` references are not mapped.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use data_text_xml::XmlValue;
use data_text_xml::ast::XmlElement;
use geometry::Affine3;
use media_mesh::{CornerUv, ImportReport, Mesh, MeshDocument, VertexId};
use media_types::Error;

use crate::spatial::{Transform, normalize_or};
use crate::static_util::{
    StaticMaterialSpec, add_static_material, dedupe_name, resolve_texture_png, resource_map,
    srgb_rgba_to_linear,
};

fn local_name(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn tag(element: &XmlElement) -> &str {
    local_name(&element.name)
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

fn find_child<'a>(element: &'a XmlElement, name: &str) -> Option<&'a XmlElement> {
    element_children(element).find(|child| tag(child).eq_ignore_ascii_case(name))
}


fn root_element(value: &XmlValue) -> Option<&XmlElement> {
    match value {
        XmlValue::Element(element) => Some(element),
        XmlValue::Fragment(values) => values.iter().find_map(root_element),
        _ => None,
    }
}

fn element_text(element: &XmlElement) -> String {
    let mut text = String::new();
    for child in &element.children {
        if let XmlValue::Text(value) | XmlValue::CData(value) = child {
            text.push_str(value);
        }
    }
    text.trim().to_string()
}

fn parse_numbers(raw: &str, expected: usize, context: &str) -> Result<Vec<f32>, Error> {
    let mut values = Vec::new();
    for token in raw.split(|ch: char| ch.is_whitespace() || ch == ',') {
        if token.is_empty() {
            continue;
        }
        let value: f32 = token
            .parse()
            .map_err(|_| Error::invalid_input(format!("xgl: {context} value `{token}` is not a number")))?;
        if !value.is_finite() {
            return Err(Error::invalid_input(format!("xgl: {context} contains a non-finite number")));
        }
        values.push(value);
    }
    if values.len() != expected {
        return Err(Error::invalid_input(format!(
            "xgl: {context} expects {expected} number(s), found {}",
            values.len()
        )));
    }
    Ok(values)
}

fn parse_vec3(raw: &str, context: &str) -> Result<[f32; 3], Error> {
    let values = parse_numbers(raw, 3, context)?;
    Ok([values[0], values[1], values[2]])
}

fn parse_vec2(raw: &str, context: &str) -> Result<[f32; 2], Error> {
    let values = parse_numbers(raw, 2, context)?;
    Ok([values[0], values[1]])
}

fn element_vec3(element: &XmlElement, context: &str) -> Result<[f32; 3], Error> {
    parse_vec3(&element_text(element), context)
}

#[derive(Clone, Debug)]
struct XglMaterialDef {
    diffuse: [f32; 3],
    alpha: f32,
    shine: f32,
}

impl Default for XglMaterialDef {
    fn default() -> Self {
        Self { diffuse: [0.8, 0.8, 0.8], alpha: 1.0, shine: 0.0 }
    }
}

impl XglMaterialDef {
    fn key(&self) -> String {
        format!(
            "{:.6}:{:.6}:{:.6}:{:.6}:{:.6}",
            self.diffuse[0], self.diffuse[1], self.diffuse[2], self.alpha, self.shine
        )
    }
}

#[derive(Clone, Debug)]
struct XglTextureDef {
    resource_uri: String,
}

struct MeshDefs {
    positions: BTreeMap<String, [f32; 3]>,
    texcoords: BTreeMap<String, [f32; 2]>,
    materials: BTreeMap<String, XglMaterialDef>,
    textures: BTreeMap<String, XglTextureDef>,
}

impl MeshDefs {
    fn new() -> Self {
        Self {
            positions: BTreeMap::new(),
            texcoords: BTreeMap::new(),
            materials: BTreeMap::new(),
            textures: BTreeMap::new(),
        }
    }
}

struct Context {
    document: MeshDocument,
    report: ImportReport,
    resources: BTreeMap<String, Vec<u8>>,
    material_cache: BTreeMap<String, u16>,
    material_counter: usize,
    texture_counter: usize,
    object_counter: usize,
    used_definitions: BTreeSet<String>,
    used_objects: BTreeSet<String>,
    emitted_faces: usize,
    uv_corners: usize,
}

impl Context {
    fn parse_material(element: &XmlElement, strict: bool) -> Result<XglMaterialDef, Error> {
        let diffuse = if let Some(child) = find_child(element, "DIFF") {
            let values = parse_numbers(&element_text(child), 3, "MAT <DIFF>")?;
            [values[0], values[1], values[2]]
        } else if strict {
            return Err(Error::invalid_input("xgl: <MAT> is missing its required <DIFF> colour"));
        } else {
            [0.8, 0.8, 0.8]
        };
        if let Some(child) = find_child(element, "AMB") {
            // Required by the specification; parsed for validation only.
            let _ = parse_numbers(&element_text(child), 3, "MAT <AMB>")?;
        } else if strict {
            return Err(Error::invalid_input("xgl: <MAT> is missing its required <AMB> colour"));
        }
        let alpha = if let Some(child) = find_child(element, "ALPHA") {
            let value: f32 = element_text(child)
                .parse()
                .map_err(|_| Error::invalid_input("xgl: MAT <ALPHA> is not a number"))?;
            if !value.is_finite() {
                return Err(Error::invalid_input("xgl: MAT <ALPHA> is not finite"));
            }
            value.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let shine = if let Some(child) = find_child(element, "SHINE") {
            let value: f32 = element_text(child)
                .parse()
                .map_err(|_| Error::invalid_input("xgl: MAT <SHINE> is not a number"))?;
            if !value.is_finite() {
                return Err(Error::invalid_input("xgl: MAT <SHINE> is not finite"));
            }
            value.clamp(0.0, 128.0)
        } else {
            0.0
        };
        if let Some(child) = find_child(element, "SPEC") {
            let _ = parse_numbers(&element_text(child), 3, "MAT <SPEC>")?;
        }
        if let Some(child) = find_child(element, "EMISS") {
            let _ = parse_numbers(&element_text(child), 3, "MAT <EMISS>")?;
        }
        Ok(XglMaterialDef {
            diffuse: [diffuse[0].clamp(0.0, 1.0), diffuse[1].clamp(0.0, 1.0), diffuse[2].clamp(0.0, 1.0)],
            alpha,
            shine,
        })
    }

    fn parse_texture(element: &XmlElement, strict: bool, context: &mut Context) -> Result<XglTextureDef, Error> {
        let pixel_elem = find_child(element, "TEXTURERGBA")
            .map(|child| (child, 4usize))
            .or_else(|| find_child(element, "TEXTURERGB").map(|child| (child, 3usize)));
        let Some((pixel_elem, channels)) = pixel_elem else {
            return Err(Error::invalid_input(
                "xgl: <TEXTURE> must contain inline <TEXTURERGBA> or <TEXTURERGB> pixels",
            ));
        };
        let width_raw = attr(pixel_elem, "WIDTH")
            .ok_or_else(|| Error::invalid_input("xgl: texture pixel data is missing WIDTH"))?;
        let height_raw = attr(pixel_elem, "HEIGHT")
            .ok_or_else(|| Error::invalid_input("xgl: texture pixel data is missing HEIGHT"))?;
        let width: u32 = width_raw
            .trim()
            .parse()
            .map_err(|_| Error::invalid_input(format!("xgl: texture WIDTH `{width_raw}` is not an integer")))?;
        let height: u32 = height_raw
            .trim()
            .parse()
            .map_err(|_| Error::invalid_input(format!("xgl: texture HEIGHT `{height_raw}` is not an integer")))?;
        if width == 0 || height == 0 || width > 4096 || height > 4096 {
            return Err(Error::invalid_input(format!(
                "xgl: texture dimensions {width}x{height} are outside the supported 1..=4096 range"
            )));
        }
        let hex: String = element_text(pixel_elem).chars().filter(|ch| !ch.is_whitespace()).collect();
        let digits = channels * 2;
        let expected = width as usize * height as usize * digits;
        if hex.len() != expected {
            return Err(Error::invalid_input(format!(
                "xgl: texture has {} hex digit(s), expected {expected} for {width}x{height}",
                hex.len()
            )));
        }
        let bytes = hex.as_bytes();
        let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
        let mut index = 0usize;
        while index < bytes.len() {
            let mut channel = [0u8; 4];
            for (slot, item) in channel.iter_mut().enumerate().take(channels) {
                let pair = &bytes[index + slot * 2..index + slot * 2 + 2];
                let text = std::str::from_utf8(pair)
                    .map_err(|_| Error::invalid_input("xgl: texture hex data is not ASCII"))?;
                *item = u8::from_str_radix(text, 16)
                    .map_err(|_| Error::invalid_input(format!("xgl: texture hex byte `{text}` is invalid")))?;
            }
            rgba.extend_from_slice(&channel);
            index += digits;
        }
        context.texture_counter += 1;
        let uri = format!("xgl_texture_{}.png", context.texture_counter);
        let png = data_binary_png::encode_png(width, height, &rgba)
            .map_err(|error| Error::invalid_input(format!("xgl: failed to encode texture PNG: {error}")))?;
        context.resources.insert(uri.clone(), png);
        if strict {
            // Decoding the freshly encoded image validates the pixel payload.
            if resolve_texture_png(&uri, &context.resources).is_none() {
                return Err(Error::invalid_input(format!("xgl: inline texture `{uri}` failed to decode")));
            }
        }
        Ok(XglTextureDef { resource_uri: uri })
    }

    fn material_slot(
        &mut self,
        material: &XglMaterialDef,
        texture: Option<&XglTextureDef>,
        double_sided: bool,
    ) -> Result<u16, Error> {
        let key = format!(
            "{}|{}|{}",
            material.key(),
            texture.map(|item| item.resource_uri.as_str()).unwrap_or("-"),
            double_sided
        );
        if let Some(slot) = self.material_cache.get(&key) {
            return Ok(*slot);
        }
        self.material_counter += 1;
        let name = format!("xgl_material_{}", self.material_counter);
        let base_linear = srgb_rgba_to_linear(material.diffuse, material.alpha);
        let roughness = (1.0 - 0.9 * (material.shine / 128.0).clamp(0.0, 1.0)).clamp(0.04, 1.0);
        let texture_uri = texture.map(|item| item.resource_uri.as_str());
        let slot = add_static_material(
            &mut self.document,
            &mut self.report,
            &self.resources,
            &StaticMaterialSpec {
                name: &name,
                base_linear,
                roughness,
                double_sided,
                texture_uri,
            },
        )?;
        self.material_cache.insert(key, slot);
        Ok(slot)
    }
}

fn collect_defs(element: &XmlElement, defs: &mut MeshDefs, context: &mut Context, strict: bool) -> Result<(), Error> {
    for child in element_children(element) {
        let name = tag(child);
        if name.eq_ignore_ascii_case("F") || name.eq_ignore_ascii_case("OBJECT") {
            continue;
        }
        if let Some(id) = attr(child, "ID") {
            let id = id.trim().to_string();
            if name.eq_ignore_ascii_case("P") {
                let text = element_text(child);
                if !text.is_empty() {
                    let value = parse_vec3(&text, &format!("<P ID={id}>"))?;
                    defs.positions.insert(id, value);
                }
            } else if name.eq_ignore_ascii_case("N") {
                let text = element_text(child);
                if !text.is_empty() {
                    let _ = parse_vec3(&text, &format!("<N ID={id}>"))?;
                }
            } else if name.eq_ignore_ascii_case("TC") {
                let text = element_text(child);
                if !text.is_empty() {
                    let value = parse_vec2(&text, &format!("<TC ID={id}>"))?;
                    defs.texcoords.insert(id, value);
                }
            } else if name.eq_ignore_ascii_case("MAT") {
                let value = Context::parse_material(child, strict)?;
                defs.materials.insert(id, value);
            } else if name.eq_ignore_ascii_case("TEXTURE") {
                let value = Context::parse_texture(child, strict, context)?;
                defs.textures.insert(id, value);
            }
        }
        collect_defs(child, defs, context, strict)?;
    }
    Ok(())
}

fn lookup_def<'a, T>(defs: &'a BTreeMap<String, T>, id: &str, what: &str, strict: bool) -> Result<Option<&'a T>, Error> {
    if let Some(value) = defs.get(id.trim()) {
        return Ok(Some(value));
    }
    if strict {
        return Err(Error::invalid_input(format!("xgl: {what} reference `{id}` is not defined in this mesh")));
    }
    Ok(None)
}

fn parse_transform(element: Option<&XmlElement>, strict: bool) -> Result<Transform, Error> {
    let Some(element) = element else {
        return Ok(Transform::identity());
    };
    let forward = match find_child(element, "FORWARD") {
        Some(child) => normalize_or(element_vec3(child, "<FORWARD>")?, [0.0, 0.0, 1.0]),
        None if strict => return Err(Error::invalid_input("xgl: <TRANSFORM> is missing <FORWARD>")),
        None => [0.0, 0.0, 1.0],
    };
    let up = match find_child(element, "UP") {
        Some(child) => normalize_or(element_vec3(child, "<UP>")?, [0.0, 1.0, 0.0]),
        None if strict => return Err(Error::invalid_input("xgl: <TRANSFORM> is missing <UP>")),
        None => [0.0, 1.0, 0.0],
    };
    let position = match find_child(element, "POSITION") {
        Some(child) => element_vec3(child, "<POSITION>")?,
        None => [0.0, 0.0, 0.0],
    };
    let scale = match find_child(element, "SCALE") {
        Some(child) => {
            let raw = element_text(child);
            let value: f32 = raw
                .parse()
                .map_err(|_| Error::invalid_input(format!("xgl: <SCALE> value `{raw}` is not a number")))?;
            if !value.is_finite() || value <= 0.0 {
                return Err(Error::invalid_input("xgl: <SCALE> must be a finite positive number"));
            }
            value
        }
        None => 1.0,
    };
    let right = normalize_or(
        [
            up[1] * forward[2] - up[2] * forward[1],
            up[2] * forward[0] - up[0] * forward[2],
            up[0] * forward[1] - up[1] * forward[0],
        ],
        [1.0, 0.0, 0.0],
    );
    let up_ortho = normalize_or(
        [
            forward[1] * right[2] - forward[2] * right[1],
            forward[2] * right[0] - forward[0] * right[2],
            forward[0] * right[1] - forward[1] * right[0],
        ],
        [0.0, 1.0, 0.0],
    );
    if strict && up_ortho.iter().zip(up.iter()).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max) > 0.05 {
        return Err(Error::invalid_input("xgl: <TRANSFORM> forward and up vectors are degenerate"));
    }
    Ok(Transform {
        linear: [
            [right[0] * scale, up_ortho[0] * scale, forward[0] * scale],
            [right[1] * scale, up_ortho[1] * scale, forward[1] * scale],
            [right[2] * scale, up_ortho[2] * scale, forward[2] * scale],
        ],
        translation: position,
    })
}

fn resolve_face_vertex(
    face_vertex: &XmlElement,
    defs: &MeshDefs,
    strict: bool,
    corner_index: usize,
) -> Result<([f32; 3], Option<[f32; 2]>), Error> {
    let position = if let Some(pref) = find_child(face_vertex, "PREF") {
        let id = element_text(pref);
        lookup_def(&defs.positions, &id, "<PREF>", strict)?
            .copied()
            .ok_or_else(|| Error::invalid_input(format!("xgl: face corner {corner_index} has an unresolved <PREF> `{id}`")))?
    } else if let Some(p) = find_child(face_vertex, "P") {
        let text = element_text(p);
        if !text.is_empty() {
            parse_vec3(&text, &format!("face corner {corner_index} <P>"))?
        } else if let Some(id) = attr(p, "ID") {
            *lookup_def(&defs.positions, id, "<P ID>", strict)?
                .ok_or_else(|| Error::invalid_input(format!("xgl: face corner {corner_index} has an unresolved <P ID={id}>")))?
        } else {
            return Err(Error::invalid_input(format!("xgl: face corner {corner_index} has an empty <P>")));
        }
    } else {
        return Err(Error::invalid_input(format!("xgl: face corner {corner_index} is missing <P> or <PREF>")));
    };
    let uv = if let Some(tcref) = find_child(face_vertex, "TCREF") {
        let id = element_text(tcref);
        Some(
            *lookup_def(&defs.texcoords, &id, "<TCREF>", strict)?
                .ok_or_else(|| Error::invalid_input(format!("xgl: face corner {corner_index} has an unresolved <TCREF> `{id}`")))?,
        )
    } else if let Some(tc) = find_child(face_vertex, "TC") {
        let text = element_text(tc);
        if !text.is_empty() {
            Some(parse_vec2(&text, &format!("face corner {corner_index} <TC>"))?)
        } else if let Some(id) = attr(tc, "ID") {
            Some(
                *lookup_def(&defs.texcoords, id, "<TC ID>", strict)?
                    .ok_or_else(|| Error::invalid_input(format!("xgl: face corner {corner_index} has an unresolved <TC ID={id}>")))?,
            )
        } else {
            None
        }
    } else {
        None
    };
    Ok((position, uv))
}

fn face_material(face: &XmlElement, defs: &MeshDefs, strict: bool) -> Result<XglMaterialDef, Error> {
    if let Some(mat) = find_child(face, "MAT") {
        return Context::parse_material(mat, strict);
    }
    if let Some(matref) = find_child(face, "MATREF") {
        let id = element_text(matref);
        if let Some(material) = lookup_def(&defs.materials, &id, "<MATREF>", strict)? {
            return Ok(material.clone());
        }
    }
    if strict {
        return Err(Error::invalid_input("xgl: <F> is missing its required <MAT> or <MATREF>"));
    }
    Ok(XglMaterialDef::default())
}

fn face_texture(
    face: &XmlElement,
    defs: &MeshDefs,
    context: &mut Context,
    strict: bool,
) -> Result<Option<XglTextureDef>, Error> {
    if let Some(texture) = find_child(face, "TEXTURE") {
        return Ok(Some(Context::parse_texture(texture, strict, context)?));
    }
    if let Some(textureref) = find_child(face, "TEXTUREREF") {
        let id = element_text(textureref);
        if let Some(texture) = lookup_def(&defs.textures, &id, "<TEXTUREREF>", strict)? {
            return Ok(Some(texture.clone()));
        }
    }
    Ok(None)
}

fn collect_faces<'a>(element: &'a XmlElement, faces: &mut Vec<&'a XmlElement>) {
    for child in element_children(element) {
        if tag(child).eq_ignore_ascii_case("F") {
            faces.push(child);
        } else {
            collect_faces(child, faces);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn build_mesh_object(
    mesh_element: &XmlElement,
    world: Transform,
    name: &str,
    context: &mut Context,
    strict: bool,
) -> Result<(), Error> {
    let mut defs = MeshDefs::new();
    collect_defs(mesh_element, &mut defs, context, strict)?;
    let double_sided = find_child(mesh_element, "SURFACE").is_some();
    let mut faces = Vec::new();
    collect_faces(mesh_element, &mut faces);
    if faces.is_empty() {
        if strict {
            return Err(Error::invalid_input(format!("xgl: mesh `{name}` contains no <F> faces")));
        }
        context.report.warnings.push(format!("xgl: mesh `{name}` contains no <F> faces and was skipped"));
        return Ok(());
    }
    let flip = world.determinant() < 0.0;
    let mut draft = Mesh::new();
    let mut vertex_map: BTreeMap<[u32; 3], VertexId> = BTreeMap::new();
    let mut uvs: Vec<CornerUv> = Vec::new();
    let mut emitted = 0usize;

    for (face_index, face) in faces.iter().enumerate() {
        let mut corners = Vec::with_capacity(3);
        for (corner_index, fv_name) in ["FV1", "FV2", "FV3"].iter().enumerate() {
            let fv = find_child(face, fv_name).ok_or_else(|| {
                Error::invalid_input(format!("xgl: face {face_index} in mesh `{name}` is missing <{fv_name}>"))
            })?;
            corners.push(resolve_face_vertex(fv, &defs, strict, corner_index)?);
        }
        let material = face_material(face, &defs, strict)?;
        let texture = face_texture(face, &defs, context, strict)?;
        if texture.is_some() && corners.iter().any(|(_, uv)| uv.is_none()) {
            if strict {
                return Err(Error::invalid_input(format!(
                    "xgl: face {face_index} in mesh `{name}` uses a texture without texture coordinates"
                )));
            }
            context.report.warnings.push(format!(
                "xgl: face {face_index} in mesh `{name}` uses a texture without complete texture coordinates"
            ));
        }
        let slot = context.material_slot(&material, texture.as_ref(), double_sided)?;
        let mut order = [0usize, 1, 2];
        if flip {
            order = [0, 2, 1];
        }
        let mut ids = [VertexId(0); 3];
        for (output_corner, &source_corner) in order.iter().enumerate() {
            let local = corners[source_corner].0;
            let world_point = world.apply_point(local);
            if !world_point.iter().all(|value| value.is_finite()) {
                return Err(Error::invalid_input(format!("xgl: mesh `{name}` has a non-finite vertex")));
            }
            let key = [world_point[0].to_bits(), world_point[1].to_bits(), world_point[2].to_bits()];
            let id = if let Some(existing) = vertex_map.get(&key) {
                *existing
            } else {
                let id = draft.add_vertex(world_point);
                vertex_map.insert(key, id);
                id
            };
            ids[output_corner] = id;
        }
        if ids[0] == ids[1] || ids[1] == ids[2] || ids[0] == ids[2] {
            if strict {
                return Err(Error::invalid_input(format!("xgl: face {face_index} in mesh `{name}` is degenerate")));
            }
            context.report.warnings.push(format!("xgl: face {face_index} in mesh `{name}` is degenerate and was skipped"));
            continue;
        }
        let output_face = draft
            .add_face(&ids)
            .map_err(|error| Error::invalid_input(format!("xgl: mesh `{name}`: {}", error.message)))?;
        draft.set_material(output_face, slot)?;
        for (output_corner, &source_corner) in order.iter().enumerate() {
            if let Some(uv) = corners[source_corner].1 {
                // XGL TC (0,0) is the upper-left texel; documents use lower-left.
                uvs.push(CornerUv { face: output_face, corner: output_corner as u32, uv: [uv[0], 1.0 - uv[1]] });
            }
        }
        emitted += 1;
    }
    if emitted == 0 {
        context.report.warnings.push(format!("xgl: mesh `{name}` has no renderable faces and was skipped"));
        return Ok(());
    }
    if !uvs.is_empty() {
        draft.set_corner_uvs(&uvs)?;
    }
    context.uv_corners += uvs.len();
    context.emitted_faces += emitted;
    let definition_name = dedupe_name(name, &context.used_definitions);
    context.used_definitions.insert(definition_name.clone());
    let object_name = dedupe_name(name, &context.used_objects);
    context.used_objects.insert(object_name.clone());
    let definition = context.document.add_definition(&definition_name, draft)?;
    context.document.add_object(&object_name, definition, Affine3::IDENTITY)?;
    Ok(())
}

fn next_object_name(element: &XmlElement, context: &mut Context) -> String {
    if let Some(name_element) = find_child(element, "NAME") {
        let text = element_text(name_element);
        if !text.is_empty() {
            return text;
        }
    }
    context.object_counter += 1;
    format!("xgl_object_{}", context.object_counter)
}

fn visit_object(
    element: &XmlElement,
    parent: Transform,
    context: &mut Context,
    strict: bool,
    mesh_defs: &BTreeMap<String, &XmlElement>,
    object_defs: &BTreeMap<String, &XmlElement>,
    depth: usize,
) -> Result<(), Error> {
    if depth > 64 {
        return Err(Error::invalid_input("xgl: object hierarchy exceeds 64 levels (recursive reference?)"));
    }
    let local = parse_transform(find_child(element, "TRANSFORM"), strict)?;
    let world = parent.compose(&local);
    let name = next_object_name(element, context);
    if let Some(mesh) = find_child(element, "MESH") {
        build_mesh_object(mesh, world, &name, context, strict)?;
    } else if let Some(meshref) = find_child(element, "MESHREF") {
        let id = element_text(meshref);
        let mesh = mesh_defs
            .get(id.trim())
            .ok_or_else(|| Error::invalid_input(format!("xgl: <MESHREF> `{id}` is not defined")))?;
        build_mesh_object(mesh, world, &name, context, strict)?;
    }
    for child in element_children(element) {
        let child_tag = tag(child);
        if child_tag.eq_ignore_ascii_case("OBJECT") {
            visit_object(child, world, context, strict, mesh_defs, object_defs, depth + 1)?;
        } else if child_tag.eq_ignore_ascii_case("OBJECTREF") {
            let id = element_text(child);
            let target = object_defs
                .get(id.trim())
                .ok_or_else(|| Error::invalid_input(format!("xgl: <OBJECTREF> `{id}` is not defined")))?;
            visit_object(target, world, context, strict, mesh_defs, object_defs, depth + 1)?;
        }
    }
    Ok(())
}

fn collect_defined_refs<'a>(
    element: &'a XmlElement,
    mesh_defs: &mut BTreeMap<String, &'a XmlElement>,
    object_defs: &mut BTreeMap<String, &'a XmlElement>,
) {
    for child in element_children(element) {
        let name = tag(child);
        if let Some(id) = attr(child, "ID") {
            if name.eq_ignore_ascii_case("MESH") {
                mesh_defs.entry(id.trim().to_string()).or_insert(child);
            } else if name.eq_ignore_ascii_case("OBJECT") {
                object_defs.entry(id.trim().to_string()).or_insert(child);
            }
        }
        collect_defined_refs(child, mesh_defs, object_defs);
    }
}

fn visit_world(
    element: &XmlElement,
    parent: Transform,
    context: &mut Context,
    strict: bool,
    mesh_defs: &BTreeMap<String, &XmlElement>,
    object_defs: &BTreeMap<String, &XmlElement>,
) -> Result<(), Error> {
    for child in element_children(element) {
        let child_tag = tag(child);
        if child_tag.eq_ignore_ascii_case("OBJECT") {
            visit_object(child, parent, context, strict, mesh_defs, object_defs, 0)?;
        } else if child_tag.eq_ignore_ascii_case("OBJECTREF") {
            let id = element_text(child);
            let target = object_defs
                .get(id.trim())
                .ok_or_else(|| Error::invalid_input(format!("xgl: <OBJECTREF> `{id}` is not defined")))?;
            visit_object(target, parent, context, strict, mesh_defs, object_defs, 1)?;
        } else if child_tag.eq_ignore_ascii_case("MESH") {
            let name = if let Some(id) = attr(child, "ID") {
                format!("xgl_mesh_{}", id.trim())
            } else {
                context.object_counter += 1;
                format!("xgl_object_{}", context.object_counter)
            };
            build_mesh_object(child, parent, &name, context, strict)?;
        }
    }
    Ok(())
}

/// Imports one XGL XML scene into a fresh project.
pub(crate) fn import_xgl_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    resource_root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let text = std::str::from_utf8(bytes)
        .map_err(|error| Error::invalid_input(format!("xgl: file is not UTF-8: {error}")))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let value = data_text_xml::parse(text).map_err(|error| Error::invalid_input(format!("xgl: XML: {error}")))?;
    let xml_root = root_element(&value).ok_or_else(|| Error::invalid_input("xgl: XML has no root element"))?;
    let world = if tag(xml_root).eq_ignore_ascii_case("WORLD") {
        xml_root
    } else {
        let mut found = None;
        fn find_world<'a>(element: &'a XmlElement, found: &mut Option<&'a XmlElement>) {
            if found.is_some() {
                return;
            }
            if tag(element).eq_ignore_ascii_case("WORLD") {
                *found = Some(element);
                return;
            }
            for child in element_children(element) {
                find_world(child, found);
            }
        }
        find_world(xml_root, &mut found);
        found.ok_or_else(|| Error::invalid_input("xgl: XML does not contain a <WORLD> element"))?
    };
    let mut mesh_defs = BTreeMap::new();
    let mut object_defs = BTreeMap::new();
    collect_defined_refs(world, &mut mesh_defs, &mut object_defs);
    let map = resource_map(resource_root, resources);
    let mut context = Context {
        document: MeshDocument::new(),
        report: ImportReport::default(),
        resources: map,
        material_cache: BTreeMap::new(),
        material_counter: 0,
        texture_counter: 0,
        object_counter: 0,
        used_definitions: BTreeSet::new(),
        used_objects: BTreeSet::new(),
        emitted_faces: 0,
        uv_corners: 0,
    };
    visit_world(world, Transform::identity(), &mut context, strict, &mesh_defs, &object_defs)?;
    if context.document.objects().is_empty() {
        return Err(Error::invalid_input("xgl: scene has no renderable <MESH> faces"));
    }
    let document = context.document;
    let mut report = context.report;
    report.definitions = document.definitions().len();
    report.objects = document.objects().len();
    report.materials = document.materials().len();
    report.vertices = document.definitions().iter().map(|entry| entry.mesh.vertices().count()).sum();
    report.faces = context.emitted_faces;
    report.uv_corners = context.uv_corners;
    report.textures = document.textures().len();
    Ok((document, report))
}