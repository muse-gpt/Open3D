//! Native ASCII AutoCAD DXF (`.dxf`) reader for 3D surface entities.
//!
//! Parses the HEADER `$INSUNITS` unit code, the TABLES `LAYER` colours, and
//! `3DFACE` plus polyface-mesh `POLYLINE`/`VERTEX`/`SEQEND` entities in the
//! ENTITIES section. Layer/entity ACI and true-colour (`420`) colours become
//! per-face materials and faces are grouped into one document object per
//! layer. Coordinates are converted from the DXF Z-up WCS to the document's
//! Y-up millimetre space using `$INSUNITS` plus the proper rotation
//! `(x, y, z) -> (x, z, -y)` (unitless stays 1:1). Non-surface CAD entities and block inserts are
//! aggregated into warnings; binary DXF files are rejected explicitly.

use std::collections::{BTreeMap, BTreeSet};

use geometry::Affine3;
use media_mesh::{ImportReport, Mesh, MeshDocument, VertexId};
use media_types::Error;

use crate::static_util::{StaticMaterialSpec, add_static_material, dedupe_name, srgb_rgba_to_linear};

#[derive(Clone, Debug)]
struct DxfEntity {
    kind: String,
    pairs: Vec<(i32, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum DxfColorSpec {
    Aci { index: u8, layer_hint: Option<String> },
    TrueColor { rgb: [u8; 3] },
}

#[derive(Clone, Debug)]
struct DxfFace {
    corners: Vec<[f32; 3]>,
    color: DxfColorSpec,
}

#[derive(Default)]
struct DxfScene {
    insunits: Option<i32>,
    layers: BTreeMap<String, i32>,
    entities: Vec<DxfEntity>,
}

fn value_of<'a>(pairs: &'a [(i32, String)], code: i32) -> Option<&'a str> {
    pairs.iter().find(|(c, _)| *c == code).map(|(_, value)| value.trim())
}

fn f32_of(pairs: &[(i32, String)], code: i32) -> Result<Option<f32>, Error> {
    match value_of(pairs, code) {
        None => Ok(None),
        Some(text) => text
            .parse::<f32>()
            .map(Some)
            .map_err(|_| Error::invalid_input(format!("dxf: group code {code} is not a number: `{text}`"))),
    }
}

fn i32_of(pairs: &[(i32, String)], code: i32) -> Result<Option<i32>, Error> {
    match value_of(pairs, code) {
        None => Ok(None),
        Some(text) => text
            .parse::<i32>()
            .map(Some)
            .map_err(|_| Error::invalid_input(format!("dxf: group code {code} is not an integer: `{text}`"))),
    }
}

fn parse_pairs(text: &str) -> Result<Vec<(i32, String)>, Error> {
    let mut raw_lines: Vec<&str> = text.lines().map(|line| line.strip_suffix('\r').unwrap_or(line)).collect();
    while raw_lines.last().is_some_and(|line| line.trim().is_empty()) {
        raw_lines.pop();
    }
    if raw_lines.is_empty() {
        return Err(Error::invalid_input("dxf: file is empty"));
    }
    if raw_lines.len() % 2 != 0 {
        return Err(Error::invalid_input(format!(
            "dxf: odd line count {} in group-code/value stream",
            raw_lines.len()
        )));
    }
    let mut pairs = Vec::with_capacity(raw_lines.len() / 2);
    for chunk in raw_lines.chunks_exact(2) {
        let code_text = chunk[0].trim();
        let code = code_text
            .parse::<i32>()
            .map_err(|_| Error::invalid_input(format!("dxf: invalid group code `{code_text}`")))?;
        pairs.push((code, chunk[1].to_string()));
    }
    Ok(pairs)
}

fn parse_dxf_scene(text: &str) -> Result<DxfScene, Error> {
    let pairs = parse_pairs(text)?;
    let mut scene = DxfScene::default();
    let mut index = 0usize;
    let mut sections = 0usize;
    while index < pairs.len() {
        if pairs[index].0 == 0 && pairs[index].1.trim().eq_ignore_ascii_case("SECTION") {
            if index + 1 >= pairs.len() || pairs[index + 1].0 != 2 {
                return Err(Error::invalid_input("dxf: SECTION is not followed by a section name"));
            }
            let name = pairs[index + 1].1.trim().to_ascii_uppercase();
            let body_start = index + 2;
            let mut end = body_start;
            while end < pairs.len() && !(pairs[end].0 == 0 && pairs[end].1.trim().eq_ignore_ascii_case("ENDSEC")) {
                end += 1;
            }
            if end >= pairs.len() {
                return Err(Error::invalid_input(format!("dxf: section `{name}` has no ENDSEC")));
            }
            let body = &pairs[body_start..end];
            match name.as_str() {
                "HEADER" => {
                    let mut cursor = 0usize;
                    while cursor < body.len() {
                        if body[cursor].0 == 9 && body[cursor].1.trim() == "$INSUNITS" {
                            let mut probe = cursor + 1;
                            while probe < body.len() && body[probe].0 != 9 {
                                if body[probe].0 == 70 {
                                    scene.insunits = Some(body[probe].1.trim().parse::<i32>().map_err(|_| {
                                        Error::invalid_input(format!(
                                            "dxf: $INSUNITS value `{}` is not an integer",
                                            body[probe].1.trim()
                                        ))
                                    })?);
                                    break;
                                }
                                probe += 1;
                            }
                        }
                        cursor += 1;
                    }
                }
                "TABLES" => {
                    let mut cursor = 0usize;
                    while cursor < body.len() {
                        if body[cursor].0 == 0 && body[cursor].1.trim().eq_ignore_ascii_case("LAYER") {
                            let start = cursor + 1;
                            let mut stop = start;
                            while stop < body.len() && body[stop].0 != 0 {
                                stop += 1;
                            }
                            let record = &body[start..stop];
                            let layer_name = value_of(record, 2).unwrap_or("").trim().to_string();
                            if !layer_name.is_empty() {
                                let color = i32_of(record, 62)?.unwrap_or(7);
                                scene.layers.insert(layer_name, color);
                            }
                            cursor = stop;
                        } else {
                            cursor += 1;
                        }
                    }
                }
                "ENTITIES" => {
                    let mut cursor = 0usize;
                    while cursor < body.len() {
                        if body[cursor].0 != 0 {
                            cursor += 1;
                            continue;
                        }
                        let kind = body[cursor].1.trim().to_ascii_uppercase();
                        let start = cursor + 1;
                        let mut stop = start;
                        while stop < body.len() && body[stop].0 != 0 {
                            stop += 1;
                        }
                        scene.entities.push(DxfEntity { kind, pairs: body[start..stop].to_vec() });
                        cursor = stop;
                    }
                }
                _ => {}
            }
            sections += 1;
            index = end + 1;
        } else {
            index += 1;
        }
    }
    if sections == 0 || scene.entities.is_empty() {
        return Err(Error::invalid_input("dxf: file has no ENTITIES section with entities"));
    }
    Ok(scene)
}

fn aci_rgb(index: u8) -> ([u8; 3], bool) {
    match index {
        1 => ([255, 0, 0], false),
        2 => ([255, 255, 0], false),
        3 => ([0, 255, 0], false),
        4 => ([0, 255, 255], false),
        5 => ([0, 0, 255], false),
        6 => ([255, 0, 255], false),
        7 => ([255, 255, 255], false),
        8 => ([128, 128, 128], false),
        9 => ([192, 192, 192], false),
        250 => ([51, 51, 51], false),
        251 => ([91, 91, 91], false),
        252 => ([132, 132, 132], false),
        253 => ([173, 173, 173], false),
        254 => ([214, 214, 214], false),
        255 => ([255, 255, 255], false),
        10..=249 => {
            // ACI 10..249 is a 24-hue wheel with ten saturation/value steps per
            // hue. Local Open3D does not ship AutoCAD's exact lookup table, so
            // the wheel is reconstructed from hue and step and marked approximate.
            let hue_step = ((index - 10) / 10) as f32;
            let variant = ((index - 10) % 10) as f32;
            let hue = hue_step * 15.0;
            let sector = (hue / 60.0).floor();
            let fraction = (hue / 60.0) - sector;
            let base = match sector as i32 {
                0 => [1.0, fraction, 0.0],
                1 => [1.0 - fraction, 1.0, 0.0],
                2 => [0.0, 1.0, fraction],
                3 => [0.0, 1.0 - fraction, 1.0],
                4 => [fraction, 0.0, 1.0],
                _ => [1.0, 0.0, 1.0 - fraction],
            };
            // Five shade/tint pairs matching the ten-step ACI block layout.
            let (value, tint) = match (variant as i32) / 2 {
                0 => (1.0, 0.35),
                1 => (0.8, 0.0),
                2 => (0.6, 0.0),
                3 => (0.4, 0.0),
                _ => (0.22, 0.0),
            };
            let mixed = if (variant as i32) % 2 == 1 { tint } else { 0.0 };
            let rgb = base.map(|channel| {
                let value = channel * value;
                ((value + (1.0 - value) * mixed).clamp(0.0, 1.0) * 255.0).round() as u8
            });
            (rgb, true)
        }
        _ => ([200, 200, 200], true),
    }
}

fn resolve_color(spec: &DxfColorSpec) -> ([u8; 3], Option<String>, bool) {
    match spec {
        DxfColorSpec::TrueColor { rgb } => (*rgb, None, false),
        DxfColorSpec::Aci { index, layer_hint } => {
            let (rgb, approximate) = aci_rgb(*index);
            (rgb, layer_hint.clone(), approximate)
        }
    }
}

fn entity_color(entity: &DxfEntity, scene: &DxfScene, layer: &str) -> Result<DxfColorSpec, Error> {
    if let Some(truecolor) = i32_of(&entity.pairs, 420)? {
        let value = (truecolor as i64) & 0xFF_FFFF;
        return Ok(DxfColorSpec::TrueColor {
            rgb: [((value >> 16) & 0xFF) as u8, ((value >> 8) & 0xFF) as u8, (value & 0xFF) as u8],
        });
    }
    if let Some(code) = i32_of(&entity.pairs, 62)? {
        if code != 256 && code != 0 {
            let index = code.unsigned_abs().clamp(1, 255) as u8;
            return Ok(DxfColorSpec::Aci { index, layer_hint: None });
        }
    }
    let layer_code = scene.layers.get(layer).copied().unwrap_or(7);
    let index = layer_code.unsigned_abs().clamp(1, 255) as u8;
    Ok(DxfColorSpec::Aci { index, layer_hint: Some(layer.to_string()) })
}

fn unit_scale(insunits: Option<i32>) -> Result<f32, Option<i32>> {
    let Some(code) = insunits else { return Ok(1.0) };
    let scale = match code {
        0 => 1.0,                // unitless
        1 => 25.4,               // inches
        2 => 304.8,              // feet
        3 => 1_609_344.0,        // miles
        4 => 1.0,                // millimetres
        5 => 10.0,               // centimetres
        6 => 1000.0,             // metres
        7 => 1_000_000.0,        // kilometres
        8 => 0.0000254,          // microinches
        9 => 0.0254,             // mils
        10 => 914.4,             // yards
        13 => 0.001,             // microns
        14 => 100.0,             // decimetres
        15 => 10_000.0,          // decametres
        16 => 100_000.0,         // hectometres
        _ => return Err(Some(code)),
    };
    Ok(scale)
}

fn read_xyz(pairs: &[(i32, String)], x_code: i32, y_code: i32, z_code: i32) -> Result<[f32; 3], Error> {
    let x = f32_of(pairs, x_code)?.ok_or_else(|| Error::invalid_input(format!("dxf: missing group code {x_code}")))?;
    let y = f32_of(pairs, y_code)?.ok_or_else(|| Error::invalid_input(format!("dxf: missing group code {y_code}")))?;
    let z = f32_of(pairs, z_code)?.unwrap_or(0.0);
    Ok([x, y, z])
}

fn non_degenerate(corners: &[[f32; 3]]) -> bool {
    if corners.len() < 3 {
        return false;
    }
    let a = corners[0];
    let b = corners[1];
    let c = corners[2];
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let cross = [
        ab[1] * ac[2] - ab[2] * ac[1],
        ab[2] * ac[0] - ab[0] * ac[2],
        ab[0] * ac[1] - ab[1] * ac[0],
    ];
    let norm = (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
    norm > 1.0e-9
}

fn push_layer_face(
    layer_faces: &mut BTreeMap<String, Vec<DxfFace>>,
    layer: &str,
    corners: Vec<[f32; 3]>,
    color: DxfColorSpec,
    skipped_degenerate: &mut usize,
    strict: bool,
) -> Result<(), Error> {
    if !non_degenerate(&corners) {
        *skipped_degenerate += 1;
        if strict {
            return Err(Error::invalid_input(format!("dxf: layer `{layer}` contains a degenerate 3D face")));
        }
        return Ok(());
    }
    layer_faces.entry(layer.to_string()).or_default().push(DxfFace { corners, color });
    Ok(())
}

/// Imports one ASCII DXF file's 3D face and polyface mesh entities.
pub(crate) fn import_dxf_asset(bytes: &[u8], strict: bool) -> Result<(MeshDocument, ImportReport), Error> {
    if bytes.starts_with(b"AutoCAD Binary DXF") {
        return Err(Error::invalid_input("dxf: binary DXF is not supported; export ASCII DXF"));
    }
    let text = std::str::from_utf8(bytes).map_err(|error| Error::invalid_input(format!("dxf: file is not UTF-8: {error}")))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let scene = parse_dxf_scene(text)?;
    let mut report = ImportReport::default();
    let scale = match unit_scale(scene.insunits) {
        Ok(scale) => scale,
        Err(Some(code)) => {
            report.warnings.push(format!("dxf: unknown $INSUNITS code {code}; coordinates were kept 1:1"));
            1.0
        }
        Err(None) => 1.0,
    };

    let mut layer_faces: BTreeMap<String, Vec<DxfFace>> = BTreeMap::new();
    let mut skipped_degenerate = 0usize;
    let mut skipped_polylines = 0usize;
    let mut unsupported_types: BTreeMap<String, usize> = BTreeMap::new();
    let mut inserts = 0usize;
    let mut entities_used = 0usize;

    let mut index = 0usize;
    while index < scene.entities.len() {
        let entity = &scene.entities[index];
        match entity.kind.as_str() {
            "3DFACE" => {
                let layer = value_of(&entity.pairs, 8).unwrap_or("0").trim().to_string();
                let color = entity_color(entity, &scene, &layer)?;
                let p0 = read_xyz(&entity.pairs, 10, 20, 30)?;
                let p1 = read_xyz(&entity.pairs, 11, 21, 31)?;
                let p2 = read_xyz(&entity.pairs, 12, 22, 32)?;
                let p3 = read_xyz(&entity.pairs, 13, 23, 33).unwrap_or(p2);
                let corners = if p3 == p2 || p3 == p0 {
                    vec![p0, p1, p2]
                } else if p2 == p0 || p2 == p1 {
                    vec![p0, p1, p3]
                } else {
                    vec![p0, p1, p2, p3]
                };
                push_layer_face(
                    &mut layer_faces,
                    &layer,
                    corners,
                    color,
                    &mut skipped_degenerate,
                    strict,
                )?;
                entities_used += 1;
                index += 1;
            }
            "POLYLINE" => {
                let flags = i32_of(&entity.pairs, 70)?.unwrap_or(0);
                let layer = value_of(&entity.pairs, 8).unwrap_or("0").trim().to_string();
                let color = entity_color(entity, &scene, &layer)?;
                let mut node_points: Vec<[f32; 3]> = Vec::new();
                let mut raw_faces: Vec<Vec<i32>> = Vec::new();
                let mut probe = index + 1;
                let mut terminated = false;
                while probe < scene.entities.len() {
                    let next = &scene.entities[probe];
                    match next.kind.as_str() {
                        "VERTEX" => {
                            let vflags = i32_of(&next.pairs, 70)?.unwrap_or(0);
                            if vflags & 128 != 0 {
                                let mut refs = Vec::new();
                                for code in [71, 72, 73, 74] {
                                    if let Some(value) = i32_of(&next.pairs, code)? {
                                        if value != 0 {
                                            refs.push(value);
                                        }
                                    }
                                }
                                raw_faces.push(refs);
                            } else {
                                node_points.push(read_xyz(&next.pairs, 10, 20, 30)?);
                            }
                            probe += 1;
                        }
                        "SEQEND" => {
                            terminated = true;
                            probe += 1;
                            break;
                        }
                        other => {
                            return Err(Error::invalid_input(format!(
                                "dxf: POLYLINE sequence was interrupted by `{other}` before SEQEND"
                            )));
                        }
                    }
                }
                if !terminated {
                    report.warnings.push(format!(
                        "dxf: POLYLINE on layer `{layer}` has no SEQEND; its collected vertices were used"
                    ));
                }
                if flags & 64 == 0 {
                    skipped_polylines += 1;
                    index = probe;
                    continue;
                }
                let mut layer_faces_for_mesh = Vec::new();
                for refs in raw_faces {
                    let mut corners = Vec::with_capacity(refs.len());
                    let mut valid = refs.len() >= 3;
                    for reference in refs {
                        let ordinal = reference.unsigned_abs() as usize;
                        if ordinal == 0 || ordinal > node_points.len() {
                            valid = false;
                            break;
                        }
                        corners.push(node_points[ordinal - 1]);
                    }
                    if !valid {
                        skipped_degenerate += 1;
                        if strict {
                            return Err(Error::invalid_input(format!(
                                "dxf: polyface mesh on layer `{layer}` references a missing vertex"
                            )));
                        }
                        continue;
                    }
                    if corners.len() == 4 && corners[3] == corners[0] {
                        corners.pop();
                    }
                    if !non_degenerate(&corners) {
                        skipped_degenerate += 1;
                        if strict {
                            return Err(Error::invalid_input(format!(
                                "dxf: polyface mesh on layer `{layer}` contains a degenerate face"
                            )));
                        }
                        continue;
                    }
                    layer_faces_for_mesh.push(DxfFace { corners, color: color.clone() });
                }
                if let Some(target) = layer_faces.get_mut(&layer) {
                    target.extend(layer_faces_for_mesh);
                } else if !layer_faces_for_mesh.is_empty() {
                    layer_faces.insert(layer.clone(), layer_faces_for_mesh);
                }
                entities_used += 1;
                index = probe;
            }
            "VERTEX" | "SEQEND" => {
                unsupported_types_inc(&mut unsupported_types, &format!("orphan {}", entity.kind));
                index += 1;
            }
            "INSERT" => {
                inserts += 1;
                index += 1;
            }
            other => {
                unsupported_types_inc(&mut unsupported_types, other);
                index += 1;
            }
        }
    }
    if inserts > 0 {
        report.warnings.push(format!("dxf: {inserts} INSERT block reference(s) are not mapped"));
    }
    if !unsupported_types.is_empty() {
        let details = unsupported_types
            .iter()
            .map(|(kind, count)| format!("{kind} x{count}"))
            .collect::<Vec<_>>()
            .join(", ");
        report.warnings.push(format!("dxf: non-surface entities skipped ({details})"));
    }
    if skipped_polylines > 0 {
        report.warnings.push(format!("dxf: skipped {skipped_polylines} non-polyface POLYLINE entity(ies)"));
    }
    if entities_used == 0 || layer_faces.is_empty() {
        return Err(Error::invalid_input("dxf: no 3DFACE or polyface mesh entities were found"));
    }

    let mut document = MeshDocument::new();
    let mut material_cache: BTreeMap<(DxfColorSpec, Option<String>), u16> = BTreeMap::new();
    let mut approximate_warned = BTreeSet::new();
    let mut used_definitions = BTreeSet::new();
    let mut used_objects = BTreeSet::new();
    let mut total_vertices = 0usize;
    let mut total_faces = 0usize;
    let mut empty_layers = 0usize;

    for (layer, faces) in &layer_faces {
        if faces.is_empty() {
            empty_layers += 1;
            continue;
        }
        let mut mesh = Mesh::new();
        for face in faces {
            let (rgb, hint, approximate) = resolve_color(&face.color);
            if approximate && approximate_warned.insert(rgb) {
                report.warnings.push(format!(
                    "dxf: ACI colour {} uses an approximate hue-wheel RGB value",
                    match &face.color {
                        DxfColorSpec::Aci { index, .. } => *index as i32,
                        DxfColorSpec::TrueColor { .. } => 0,
                    }
                ));
            }
            let key = (face.color.clone(), hint.clone());
            let slot = if let Some(existing) = material_cache.get(&key) {
                *existing
            } else {
                let name = if let Some(hint_name) = &hint {
                    hint_name.clone()
                } else if matches!(&face.color, DxfColorSpec::TrueColor { .. }) {
                    format!("dxf_rgba_{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
                } else if let DxfColorSpec::Aci { index, .. } = &face.color {
                    format!("dxf_aci_{index}")
                } else {
                    "dxf_material".to_string()
                };
                let linear = srgb_rgba_to_linear(
                    [rgb[0] as f32 / 255.0, rgb[1] as f32 / 255.0, rgb[2] as f32 / 255.0],
                    1.0,
                );
                let created = add_static_material(
                    &mut document,
                    &mut report,
                    &BTreeMap::new(),
                    &StaticMaterialSpec {
                        name: &name,
                        base_linear: linear,
                        roughness: 0.75,
                        double_sided: true,
                        texture_uri: None,
                    },
                )?;
                material_cache.insert(key, created);
                created
            };
            let mut corners: Vec<VertexId> = Vec::with_capacity(face.corners.len());
            for corner in &face.corners {
                let scaled = [corner[0] * scale, corner[2] * scale, -corner[1] * scale];
                if !scaled.iter().all(|value| value.is_finite()) {
                    return Err(Error::invalid_input(format!(
                        "dxf: layer `{layer}` produced a non-finite transformed vertex"
                    )));
                }
                corners.push(mesh.add_vertex(scaled));
            }
            total_vertices += corners.len();
            for corner in 1..corners.len() - 1 {
                let triangle = [corners[0], corners[corner], corners[corner + 1]];
                if triangle[0] == triangle[1] || triangle[1] == triangle[2] || triangle[0] == triangle[2] {
                    skipped_degenerate += 1;
                    continue;
                }
                let face_id = mesh
                    .add_face(&triangle)
                    .map_err(|error| Error::invalid_input(format!("dxf: layer `{layer}`: {}", error.message)))?;
                mesh.set_material(face_id, slot)?;
                total_faces += 1;
            }
        }
        if mesh.face_count() == 0 {
            empty_layers += 1;
            continue;
        }
        let label = if layer.trim().is_empty() { "dxf_layer_0" } else { layer.trim() };
        let definition_name = dedupe_name(label, &used_definitions);
        used_definitions.insert(definition_name.clone());
        let object_name = dedupe_name(label, &used_objects);
        used_objects.insert(object_name.clone());
        let definition = document.add_definition(&definition_name, mesh)?;
        document.add_object(&object_name, definition, Affine3::IDENTITY)?;
    }
    if document.objects().is_empty() {
        return Err(Error::invalid_input("dxf: no renderable 3D faces remain after filtering"));
    }
    if empty_layers > 0 {
        report.warnings.push(format!("dxf: {empty_layers} layer(s) had no renderable faces"));
    }
    if skipped_degenerate > 0 {
        report.warnings.push(format!("dxf: skipped {skipped_degenerate} degenerate face(s)"));
    }
    report.definitions = document.definitions().len();
    report.objects = document.objects().len();
    report.materials = document.materials().len();
    report.vertices = total_vertices;
    report.faces = total_faces;
    report.uv_corners = 0;
    report.textures = 0;
    Ok((document, report))
}

fn unsupported_types_inc(map: &mut BTreeMap<String, usize>, kind: &str) {
    *map.entry(kind.to_string()).or_insert(0) += 1;
}