//! Native static 3D export writers: STL, PLY, OFF, OBJ, COLLADA, glTF JSON,
//! USDA and USDZ.
//!
//! Every writer exports the resolved scene of visible placements with object
//! transforms baked into world millimetres (glTF uses world metres). STL, PLY
//! and OFF carry geometry (and per-face base colours for PLY/OFF); OBJ/MTL,
//! COLLADA and glTF JSON carry objects, materials, UVs, normals and diffuse
//! texture resources; USDA/USDZ keep materials, UVs and the diffuse texture set
//! as external resources or stored ZIP members.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use geometry::Mat3;
use media_mesh::{EmissionMode, Face, MaterialAlphaMode, MeshDocument};
use media_types::Error;
use open3d_document::decode_document;
use serde_json::{Map, Value};

/// Static exchange formats this writer produces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StaticExportFormat {
    /// Binary STL triangle soup.
    Stl,
    /// Binary little-endian PLY with per-face RGBA colours.
    Ply,
    /// ASCII COFF with per-vertex and per-face RGBA colours.
    Off,
    /// Wavefront OBJ with a sidecar MTL library and diffuse textures.
    Obj,
    /// COLLADA 1.4.1 XML scene with materials, UVs, normals and textures.
    Dae,
    /// glTF 2.0 JSON scene with external binary buffer and diffuse textures.
    Gltf,
    /// 3D Manufacturing Format OPC package with colours, textures and UVs.
    ThreeMf,
    /// X3D XML scene with indexed face sets, materials, textures and normals.
    X3d,
    /// ASCII Universal Scene Description layer plus sidecar resources.
    Usda,
    /// Universal Scene Description ZIP package with the layer and textures.
    Usdz,
}

impl StaticExportFormat {
    /// Parses a lowercase format token.
    pub fn parse(format: &str) -> Result<Self, Error> {
        match format {
            "stl" => Ok(Self::Stl),
            "ply" => Ok(Self::Ply),
            "off" => Ok(Self::Off),
            "obj" => Ok(Self::Obj),
            "dae" => Ok(Self::Dae),
            "gltf" => Ok(Self::Gltf),
            "3mf" => Ok(Self::ThreeMf),
            "x3d" => Ok(Self::X3d),
            "usda" => Ok(Self::Usda),
            "usdz" => Ok(Self::Usdz),
            other => Err(Error::invalid_input(format!(
                "static export format `{other}` is not `stl`, `ply`, `off`, `obj`, `dae`, `gltf`, `3mf`, `x3d`, `usda` or `usdz`"
            ))),
        }
    }

    /// Canonical lowercase token.
    pub fn name(self) -> &'static str {
        match self {
            Self::Stl => "stl",
            Self::Ply => "ply",
            Self::Off => "off",
            Self::Obj => "obj",
            Self::Dae => "dae",
            Self::Gltf => "gltf",
            Self::ThreeMf => "3mf",
            Self::X3d => "x3d",
            Self::Usda => "usda",
            Self::Usdz => "usdz",
        }
    }
}

/// One explicit static-export bake, drop or omission entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StaticExportLoss {
    /// Stable machine code such as `animations-omitted`.
    pub code: String,
    /// Affected document, definition, material or placement.
    pub target: String,
    /// Human-readable explanation.
    pub detail: String,
}

/// One static export result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StaticExport {
    /// Format that produced these bytes.
    pub format: StaticExportFormat,
    /// File bytes; USDA is UTF-8 text.
    pub bytes: Vec<u8>,
    /// External resources keyed by the exact URI the file references.
    pub resources: BTreeMap<String, Vec<u8>>,
    /// Explicit bake, drop and omission entries for this export.
    pub losses: Vec<StaticExportLoss>,
}

struct ExportScene {
    parts: Vec<ScenePart>,
    object_count: usize,
    polygon_count: usize,
    triangulated_polygons: usize,
    multi_material_objects: usize,
    hidden_objects: usize,
    has_normals: bool,
    has_uvs: bool,
    used_materials: BTreeSet<u16>,
}

struct ScenePart {
    object_name: String,
    material: u16,
    positions: Vec<[f32; 3]>,
    polygons: Vec<ExportPolygon>,
}

struct ExportPolygon {
    indices: Vec<u32>,
    uvs: Vec<Option<[f32; 2]>>,
    normals: Vec<Option<[f32; 3]>>,
}

fn transform_normal(linear: &Mat3, normal: [f32; 3]) -> [f32; 3] {
    let transformed = match linear.normal_matrix() {
        Some(matrix) => matrix.apply(normal),
        None => linear.apply(normal),
    };
    let length = (transformed[0] * transformed[0] + transformed[1] * transformed[1] + transformed[2] * transformed[2]).sqrt();
    if length < 1.0e-12 {
        [0.0, 1.0, 0.0]
    } else {
        [transformed[0] / length, transformed[1] / length, transformed[2] / length]
    }
}

fn build_scene(document: &MeshDocument) -> Result<ExportScene, Error> {
    let document = open3d_modeling::model::resolve_models(document)?;
    let mut scene = ExportScene {
        parts: Vec::new(),
        object_count: 0,
        polygon_count: 0,
        triangulated_polygons: 0,
        multi_material_objects: 0,
        hidden_objects: 0,
        has_normals: false,
        has_uvs: false,
        used_materials: BTreeSet::new(),
    };
    for object in document.objects() {
        if !object.visible {
            scene.hidden_objects += 1;
            continue;
        }
        let mesh = document
            .evaluated_mesh(object.definition)?
            .ok_or_else(|| Error::invalid_input(format!("static export: no definition {}", object.definition.0)))?;
        let mut groups: BTreeMap<u16, Vec<&Face>> = BTreeMap::new();
        for face in mesh.faces() {
            let slot = object.material_overrides.get(&face.material).copied().unwrap_or(face.material);
            if slot as usize >= document.materials().len() {
                return Err(Error::invalid_input(format!(
                    "static export: object `{}` face {} points at missing material slot {slot}",
                    object.name, face.id.0
                )));
            }
            groups.entry(slot).or_default().push(face);
        }
        if groups.len() > 1 {
            scene.multi_material_objects += 1;
        }
        let flip = object.transform.m.determinant() < 0.0;
        for (slot, faces) in groups {
            let material = &document.materials()[slot as usize];
            let mut part = ScenePart {
                object_name: object.name.clone(),
                material: slot,
                positions: Vec::new(),
                polygons: Vec::new(),
            };
            let mut vertex_map: BTreeMap<u32, u32> = BTreeMap::new();
            for face in faces {
                let mut polygon = ExportPolygon {
                    indices: Vec::with_capacity(face.vertices.len()),
                    uvs: Vec::with_capacity(face.vertices.len()),
                    normals: Vec::with_capacity(face.vertices.len()),
                };
                for (corner, vertex_id) in face.vertices.iter().enumerate() {
                    let local = mesh
                        .position(*vertex_id)
                        .ok_or_else(|| Error::invalid_input(format!("static export: face {} names a missing vertex", face.id.0)))?;
                    let world = object.transform.apply_point(local);
                    if !world.iter().all(|value| value.is_finite()) {
                        return Err(Error::invalid_input(format!(
                            "static export: object `{}` produced a non-finite vertex",
                            object.name
                        )));
                    }
                    let index = if let Some(index) = vertex_map.get(&vertex_id.0) {
                        *index
                    } else {
                        let index = part.positions.len() as u32;
                        part.positions.push(world);
                        vertex_map.insert(vertex_id.0, index);
                        index
                    };
                    polygon.indices.push(index);
                    let uv = mesh.corner_uv(face.id, corner).map(|uv| match material.uv_transform {
                        Some(transform) => transform.apply(uv),
                        None => uv,
                    });
                    let normal = mesh
                        .corner_normal(face.id, corner)
                        .map(|normal| transform_normal(&object.transform.m, normal));
                    polygon.uvs.push(uv);
                    polygon.normals.push(normal);
                }
                if flip {
                    polygon.indices.reverse();
                    polygon.uvs.reverse();
                    polygon.normals.reverse();
                }
                if polygon.indices.len() > 3 {
                    scene.triangulated_polygons += 1;
                }
                scene.polygon_count += 1;
                if polygon.uvs.iter().all(Option::is_some) {
                    scene.has_uvs = true;
                }
                if polygon.normals.iter().all(Option::is_some) {
                    scene.has_normals = true;
                }
                part.polygons.push(polygon);
            }
            scene.used_materials.insert(slot);
            scene.object_count += 1;
            scene.parts.push(part);
        }
    }
    if scene.parts.is_empty() {
        return Err(Error::invalid_input("static export: the document has no visible placement"));
    }
    Ok(scene)
}

fn linear_to_srgb(channel: f32) -> f32 {
    let value = channel.clamp(0.0, 1.0);
    if value <= 0.003_130_8 {
        12.92 * value
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

fn material_srgb(slot: &media_mesh::MaterialSlot) -> [u8; 4] {
    let linear = slot.linear_base_color();
    [
        (linear_to_srgb(linear[0]) * 255.0).round() as u8,
        (linear_to_srgb(linear[1]) * 255.0).round() as u8,
        (linear_to_srgb(linear[2]) * 255.0).round() as u8,
        (linear[3].clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
}

fn gather_losses(
    document: &MeshDocument,
    format: StaticExportFormat,
    scene: &ExportScene,
    referenced_texture_used: bool,
) -> Vec<StaticExportLoss> {
    let mut losses = Vec::new();
    let mut push = |code: &str, target: &str, detail: String| {
        losses.push(StaticExportLoss { code: code.to_owned(), target: target.to_owned(), detail });
    };
    if scene.hidden_objects > 0 {
        push("hidden-objects-omitted", "objects", format!("{} hidden placement(s) omitted", scene.hidden_objects));
    }
    if !document.clips().is_empty() {
        push(
            "animations-omitted",
            "clips",
            format!("{} clip(s) not exported; static evaluated pose only", document.clips().len()),
        );
    }
    if document.skeleton().is_some() {
        push("skeleton-omitted", "skeleton", "skin weights and skeleton are not exported; geometry is baked at rest".to_owned());
    }
    if !document.models().is_empty() {
        push(
            "model-instances-baked",
            "models",
            format!("{} model instance record(s) resolved into geometry", document.models().len()),
        );
    }
    let materials = document.materials();
    let used = &scene.used_materials;
    let unused = materials.len().saturating_sub(used.len());
    let any_texture = materials.iter().any(|slot| {
        slot.texture.is_some()
            || slot.normal_texture.is_some()
            || slot.metallic_roughness_texture.is_some()
            || slot.emission.is_some_and(|emission| emission.texture.is_some())
            || slot.toon_layers.is_some_and(|layers| layers.ramp.is_some() || layers.sphere.is_some())
            || slot.mtoon.is_some_and(|mtoon| mtoon.shade_texture.is_some() || mtoon.shift_texture.is_some())
    });
    let any_surface = materials.iter().any(|slot| {
        slot.metallic_factor.is_some()
            || slot.roughness_factor.is_some()
            || slot.normal_texture.is_some()
            || slot.metallic_roughness_texture.is_some()
            || slot.normal_scale.is_some()
            || slot.alpha_mode != MaterialAlphaMode::Opaque
            || slot.double_sided
            || slot.emission.is_some()
            || slot.toon_layers.is_some()
            || slot.mtoon.is_some()
    });
    let any_uv_transform = materials.iter().any(|slot| slot.uv_transform.is_some());
    let any_base_alpha = materials.iter().any(|slot| slot.linear_base_color()[3] < 1.0);
    let any_alpha_mode = materials.iter().any(|slot| slot.alpha_mode != MaterialAlphaMode::Opaque);
    let any_non_diffuse_texture = materials.iter().any(|slot| {
        slot.normal_texture.is_some()
            || slot.metallic_roughness_texture.is_some()
            || slot.emission.is_some_and(|emission| emission.texture.is_some() || emission.mask.is_some())
            || slot.toon_layers.is_some_and(|layers| layers.ramp.is_some() || layers.sphere.is_some())
            || slot.mtoon.is_some_and(|mtoon| mtoon.shade_texture.is_some() || mtoon.shift_texture.is_some())
    });
    let any_obj_dae_reduced = materials.iter().any(|slot| {
        slot.metallic_factor.is_some()
            || slot.roughness_factor.is_some()
            || slot.normal_texture.is_some()
            || slot.metallic_roughness_texture.is_some()
            || slot.normal_scale.is_some()
            || slot.emission.is_some()
            || slot.toon_layers.is_some()
            || slot.mtoon.is_some()
    });
    let any_gltf_reduced = materials.iter().any(|slot| {
        slot.normal_texture.is_some()
            || slot.metallic_roughness_texture.is_some()
            || slot.normal_scale.is_some()
            || slot.emission.is_some_and(|emission| {
                emission.texture.is_some()
                    || emission.mask.is_some()
                    || !matches!(emission.mode, EmissionMode::Add | EmissionMode::GltfAdd)
                    || emission.color.iter().any(|channel| channel * emission.strength > 1.0)
            })
            || slot.toon_layers.is_some()
            || slot.mtoon.is_some()
    });
    let any_partial_normals = scene.parts.iter().any(|part| {
        let total: usize = part.polygons.iter().map(|polygon| polygon.indices.len()).sum();
        let present: usize = part
            .polygons
            .iter()
            .map(|polygon| polygon.normals.iter().filter(|normal| normal.is_some()).count())
            .sum();
        present > 0 && present < total
    });
    let any_partial_uvs = scene.parts.iter().any(|part| {
        let total: usize = part.polygons.iter().map(|polygon| polygon.indices.len()).sum();
        let present: usize = part
            .polygons
            .iter()
            .map(|polygon| polygon.uvs.iter().filter(|uv| uv.is_some()).count())
            .sum();
        present > 0 && present < total
    });
    let any_usd_reduced = materials.iter().any(|slot| {
        slot.normal_texture.is_some()
            || slot.metallic_roughness_texture.is_some()
            || slot.normal_scale.is_some()
            || slot.emission.is_some_and(|emission| {
                emission.texture.is_some() || emission.mask.is_some() || !matches!(emission.mode, EmissionMode::Add | EmissionMode::GltfAdd)
            })
            || slot.toon_layers.is_some()
            || slot.mtoon.is_some()
    });
    match format {
        StaticExportFormat::Stl => {
            push("materials-omitted", "materials", format!("{} material slot(s) reduced to geometry-only STL", materials.len()));
            if any_texture || referenced_texture_used {
                push("textures-omitted", "textures", format!("{} embedded texture(s) not exported", document.textures().len()));
            }
            if scene.has_uvs || any_uv_transform {
                push("uvs-omitted", "uvs", "UV coordinates are not carried by STL".to_owned());
            }
            if scene.has_normals {
                push("normals-recomputed", "normals", "authored corner normals are not carried by STL".to_owned());
            }
            if scene.triangulated_polygons > 0 {
                push(
                    "polygons-triangulated",
                    "geometry",
                    format!("{} polygon(s) with more than three corners fan-triangulated", scene.triangulated_polygons),
                );
            }
        }
        StaticExportFormat::Ply | StaticExportFormat::Off => {
            if any_texture || referenced_texture_used {
                push("textures-omitted", "textures", format!("{} embedded texture(s) not exported", document.textures().len()));
            }
            if any_surface {
                push(
                    "material-shading-reduced",
                    "materials",
                    "only base sRGB colour and alpha are baked; PBR factors, normal maps, double-sidedness and toon layers are omitted"
                        .to_owned(),
                );
            }
            if scene.has_uvs || any_uv_transform {
                push("uvs-omitted", "uvs", "UV coordinates are omitted by coloured face export".to_owned());
            }
            if scene.has_normals {
                push("normals-omitted", "normals", "authored corner normals are omitted by coloured face export".to_owned());
            }
        }
        StaticExportFormat::Obj | StaticExportFormat::Dae => {
            if any_obj_dae_reduced {
                push(
                    "material-shading-reduced",
                    "materials",
                    if format == StaticExportFormat::Obj {
                        "MTL carries base colour, opacity, double-sidedness and diffuse maps only; PBR factors, normal and metallic-roughness maps, emission and toon layers are omitted"
                            .to_owned()
                    } else {
                        "COLLADA profile_COMMON carries base colour, opacity, double-sidedness, diffuse maps and approximate shininess only; metallic, normal and metallic-roughness maps, emission and toon layers are omitted"
                            .to_owned()
                    },
                );
            }
            if any_non_diffuse_texture {
                push(
                    "textures-omitted",
                    "textures",
                    "normal, metallic-roughness, emission and toon textures are omitted; only base-colour diffuse maps are written"
                        .to_owned(),
                );
            }
            if any_uv_transform {
                push("uv-transform-baked", "uvs", "material UV scale and offset were baked into exported texture coordinates".to_owned());
            }
            if any_alpha_mode || any_base_alpha {
                push(
                    "alpha-mode-simplified",
                    "materials",
                    if format == StaticExportFormat::Obj {
                        "alpha mode and cutoff are omitted; opacity is written as MTL `d`".to_owned()
                    } else {
                        "alpha mode and cutoff are omitted; opacity is written as COLLADA transparency".to_owned()
                    },
                );
            }
            if unused > 0 {
                push(
                    "unused-materials-omitted",
                    "materials",
                    format!("{unused} material slot(s) not referenced by any visible face were omitted"),
                );
            }
        }
        StaticExportFormat::Gltf => {
            if any_gltf_reduced {
                push(
                    "material-shading-reduced",
                    "materials",
                    "glTF PBR carries base colour, opacity, double-sidedness, alpha mode, scalar roughness, metallic and scalar emission only; normal, metallic-roughness, emissive and toon textures and toon layers are omitted"
                        .to_owned(),
                );
            }
            if any_non_diffuse_texture {
                push(
                    "textures-omitted",
                    "textures",
                    "normal, metallic-roughness, emission and toon textures are omitted; only base-colour diffuse maps are written"
                        .to_owned(),
                );
            }
            if any_uv_transform {
                push("uv-transform-baked", "uvs", "material UV scale and offset were baked into exported texture coordinates".to_owned());
            }
            if any_partial_normals {
                push("normals-omitted", "normals", "primitives mixing mapped and unmapped corner normals omit normals for that primitive".to_owned());
            }
            if any_partial_uvs {
                push("uvs-omitted", "uvs", "primitives mixing mapped and unmapped corner UVs omit UVs for that primitive".to_owned());
            }
            if scene.triangulated_polygons > 0 {
                push(
                    "polygons-triangulated",
                    "geometry",
                    format!("{} polygon(s) with more than three corners fan-triangulated for glTF primitives", scene.triangulated_polygons),
                );
            }
            if unused > 0 {
                push(
                    "unused-materials-omitted",
                    "materials",
                    format!("{unused} material slot(s) not referenced by any visible face were omitted"),
                );
            }
        }
        StaticExportFormat::ThreeMf => {
            let mut texture_omitted = any_non_diffuse_texture;
            let mut uvs_omitted = false;
            let mut tint_reduced = false;
            for material_index in &scene.used_materials {
                let slot = &materials[*material_index as usize];
                let parts: Vec<&ScenePart> = scene.parts.iter().filter(|part| part.material == *material_index).collect();
                let has_any_uv = parts
                    .iter()
                    .any(|part| part.polygons.iter().any(|polygon| polygon.uvs.iter().any(Option::is_some)));
                let all_uvs = parts
                    .iter()
                    .all(|part| part.polygons.iter().all(|polygon| polygon.uvs.iter().all(Option::is_some)));
                let textured = slot.texture.is_some() && all_uvs;
                if slot.texture.is_some() && !all_uvs {
                    texture_omitted = true;
                }
                if textured {
                    let base = slot.linear_base_color();
                    if base[0] < 0.999 || base[1] < 0.999 || base[2] < 0.999 || base[3] < 1.0 {
                        tint_reduced = true;
                    }
                } else if has_any_uv {
                    uvs_omitted = true;
                }
            }
            if any_obj_dae_reduced || tint_reduced {
                push(
                    "material-shading-reduced",
                    "materials",
                    "3MF carries base sRGB colour, alpha, diffuse textures and UVs only; PBR factors, normal and metallic-roughness maps, emission, toon layers and base-colour tints over textures are omitted"
                        .to_owned(),
                );
            }
            if texture_omitted {
                push(
                    "textures-omitted",
                    "textures",
                    "only referenced base-colour textures with complete corner UVs are embedded; normal, metallic-roughness, emission and toon textures are omitted"
                        .to_owned(),
                );
            }
            if any_uv_transform {
                push("uv-transform-baked", "uvs", "material UV scale and offset were baked into exported texture coordinates".to_owned());
            }
            if any_alpha_mode || any_base_alpha {
                push(
                    "alpha-mode-simplified",
                    "materials",
                    "alpha mode and cutoff are omitted; opacity is written as 3MF displaycolor alpha".to_owned(),
                );
            }
            if uvs_omitted {
                push("uvs-omitted", "uvs", "UVs on materials without an exported diffuse texture are omitted by 3MF".to_owned());
            }
            if scene.has_normals {
                push("normals-omitted", "normals", "3MF has no authored normal channel; face normals are recomputed on import".to_owned());
            }
            if scene.triangulated_polygons > 0 {
                push(
                    "polygons-triangulated",
                    "geometry",
                    format!("{} polygon(s) with more than three corners fan-triangulated for 3MF triangles", scene.triangulated_polygons),
                );
            }
            if unused > 0 {
                push(
                    "unused-materials-omitted",
                    "materials",
                    format!("{unused} material slot(s) not referenced by any visible face were omitted"),
                );
            }
            let mut object_flags: BTreeMap<&str, Option<bool>> = BTreeMap::new();
            for part in &scene.parts {
                let value = materials[part.material as usize].double_sided;
                object_flags
                    .entry(part.object_name.as_str())
                    .and_modify(|existing| {
                        if *existing != Some(value) {
                            *existing = None;
                        }
                    })
                    .or_insert(Some(value));
            }
            if object_flags.values().any(|flag| flag.is_none()) {
                push(
                    "double-sided-simplified",
                    "materials",
                    "3MF object mixes single- and double-sided materials; its object metadata can only carry one flag, so mixed faces import double-sided".to_owned(),
                );
            }
        }
        StaticExportFormat::X3d => {
            let mut texture_omitted = any_non_diffuse_texture;
            let mut uvs_omitted = false;
            let mut normals_omitted = false;
            for material_index in &scene.used_materials {
                let slot = &materials[*material_index as usize];
                let parts: Vec<&ScenePart> = scene.parts.iter().filter(|part| part.material == *material_index).collect();
                let any_complete_uvs = parts
                    .iter()
                    .any(|part| part.polygons.iter().all(|polygon| polygon.uvs.iter().all(Option::is_some)));
                if slot.texture.is_some() && !any_complete_uvs {
                    texture_omitted = true;
                }
            }
            for part in &scene.parts {
                let total: usize = part.polygons.iter().map(|polygon| polygon.indices.len()).sum();
                let uv_present: usize = part
                    .polygons
                    .iter()
                    .map(|polygon| polygon.uvs.iter().filter(|uv| uv.is_some()).count())
                    .sum();
                if uv_present > 0 && uv_present < total {
                    uvs_omitted = true;
                }
                let normal_present: usize = part
                    .polygons
                    .iter()
                    .map(|polygon| polygon.normals.iter().filter(|normal| normal.is_some()).count())
                    .sum();
                if normal_present > 0 && normal_present < total {
                    normals_omitted = true;
                }
            }
            let any_x3d_reduced = materials.iter().any(|slot| {
                slot.metallic_factor.is_some()
                    || slot.normal_texture.is_some()
                    || slot.metallic_roughness_texture.is_some()
                    || slot.normal_scale.is_some()
                    || slot.emission.is_some()
                    || slot.toon_layers.is_some()
                    || slot.mtoon.is_some()
            });
            if any_x3d_reduced {
                push(
                    "material-shading-reduced",
                    "materials",
                    "X3D Material carries base colour, opacity and shininess-derived roughness only; metallic, normal and metallic-roughness maps, emission and toon layers are omitted"
                        .to_owned(),
                );
            }
            if texture_omitted {
                push(
                    "textures-omitted",
                    "textures",
                    "only referenced base-colour textures on shapes with complete corner UVs are written as ImageTexture; normal, metallic-roughness, emission and toon textures are omitted"
                        .to_owned(),
                );
            }
            if any_uv_transform {
                push("uv-transform-baked", "uvs", "material UV scale and offset were baked into exported texture coordinates".to_owned());
            }
            if any_alpha_mode || any_base_alpha {
                push(
                    "alpha-mode-simplified",
                    "materials",
                    "alpha mode and cutoff are omitted; opacity is written as X3D Material transparency".to_owned(),
                );
            }
            if uvs_omitted {
                push("uvs-omitted", "uvs", "shapes mixing mapped and unmapped corner UVs omit UVs for that shape".to_owned());
            }
            if normals_omitted {
                push("normals-omitted", "normals", "shapes mixing mapped and unmapped corner normals omit normals for that shape".to_owned());
            }
            if scene.multi_material_objects > 0 {
                push(
                    "object-split-by-material",
                    "objects",
                    format!("{} placement(s) with more than one material were split into one Shape per material", scene.multi_material_objects),
                );
            }
            if scene.triangulated_polygons > 0 {
                push(
                    "polygons-preserved",
                    "geometry",
                    format!("{} n-gon polygon(s) written as IndexedFaceSet polygons without triangulation", scene.triangulated_polygons),
                );
            }
            if materials.iter().any(|slot| !x3d_clean_identifier(&slot.name)) || scene.parts.iter().any(|part| !x3d_clean_identifier(&part.object_name)) {
                push("names-sanitized", "names", "material and object names were sanitized to valid X3D DEF identifiers".to_owned());
            }
            if unused > 0 {
                push(
                    "unused-materials-omitted",
                    "materials",
                    format!("{unused} material slot(s) not referenced by any visible face were omitted"),
                );
            }
        }
        StaticExportFormat::Usda | StaticExportFormat::Usdz => {
            if any_usd_reduced {
                push(
                    "material-shading-reduced",
                    "materials",
                    "UsdPreviewSurface carries diffuse colour, opacity, roughness, metallic and scalar emission only; normal, metallic-roughness, emissive and toon textures and toon layers are omitted"
                        .to_owned(),
                );
            }
            if any_uv_transform {
                push("uv-transform-baked", "uvs", "material UV scale and offset were baked into exported texture coordinates".to_owned());
            }
            if any_alpha_mode || any_base_alpha {
                push(
                    "alpha-mode-simplified",
                    "materials",
                    "material alpha is written as UsdPreviewSurface opacity and opacityThreshold".to_owned(),
                );
            }
            if scene.multi_material_objects > 0 {
                push(
                    "object-split-by-material",
                    "objects",
                    format!("{} placement(s) with more than one material were split into one mesh per material", scene.multi_material_objects),
                );
            }
            if unused > 0 {
                push(
                    "unused-materials-omitted",
                    "materials",
                    format!("{unused} material slot(s) not referenced by any visible face were omitted"),
                );
            }
            if scene.triangulated_polygons > 0 {
                push(
                    "polygons-preserved",
                    "geometry",
                    format!("{} n-gon polygon(s) written as UsdMesh polygons without triangulation", scene.triangulated_polygons),
                );
            }
        }
    }
    losses
}

// ---------- STL ----------

fn write_stl(scene: &ExportScene) -> Result<(Vec<u8>, usize), Error> {
    let mut triangle_count = 0usize;
    let mut skipped = 0usize;
    for part in &scene.parts {
        for polygon in &part.polygons {
            if polygon.indices.len() < 3 {
                continue;
            }
            let first = part.positions[polygon.indices[0] as usize];
            for tip in 1..polygon.indices.len() - 1 {
                let second = part.positions[polygon.indices[tip] as usize];
                let third = part.positions[polygon.indices[tip + 1] as usize];
                if triangle_normal(first, second, third).is_some() {
                    triangle_count += 1;
                } else {
                    skipped += 1;
                }
            }
        }
    }
    let count = u32::try_from(triangle_count).map_err(|_| Error::invalid_input("stl: too many triangles"))?;
    let mut bytes = Vec::with_capacity(84 + triangle_count * 50);
    let mut header = [0u8; 80];
    let label = b"Open3D native binary STL export";
    header[..label.len()].copy_from_slice(label);
    bytes.extend_from_slice(&header);
    bytes.extend_from_slice(&count.to_le_bytes());
    for part in &scene.parts {
        for polygon in &part.polygons {
            if polygon.indices.len() < 3 {
                continue;
            }
            let first = part.positions[polygon.indices[0] as usize];
            for tip in 1..polygon.indices.len() - 1 {
                let second = part.positions[polygon.indices[tip] as usize];
                let third = part.positions[polygon.indices[tip + 1] as usize];
                let Some(normal) = triangle_normal(first, second, third) else {
                    continue;
                };
                for value in normal {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
                for point in [first, second, third] {
                    for value in point {
                        bytes.extend_from_slice(&value.to_le_bytes());
                    }
                }
                bytes.extend_from_slice(&0u16.to_le_bytes());
            }
        }
    }
    Ok((bytes, skipped))
}

fn triangle_normal(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> Option<[f32; 3]> {
    let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let cross = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    let length = (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
    if length > 1.0e-12 {
        Some([cross[0] / length, cross[1] / length, cross[2] / length])
    } else {
        None
    }
}

// ---------- PLY ----------

fn write_ply(scene: &ExportScene, document: &MeshDocument) -> Result<Vec<u8>, Error> {
    let vertex_count: usize = scene.parts.iter().map(|part| part.positions.len()).sum();
    let face_count: usize = scene.parts.iter().map(|part| part.polygons.len()).sum();
    let mut out = String::new();
    writeln!(out, "ply").ok();
    writeln!(out, "format binary_little_endian 1.0").ok();
    writeln!(out, "element vertex {vertex_count}").ok();
    writeln!(out, "property float x").ok();
    writeln!(out, "property float y").ok();
    writeln!(out, "property float z").ok();
    writeln!(out, "element face {face_count}").ok();
    writeln!(out, "property list uchar int vertex_indices").ok();
    writeln!(out, "property uchar red").ok();
    writeln!(out, "property uchar green").ok();
    writeln!(out, "property uchar blue").ok();
    writeln!(out, "property uchar alpha").ok();
    writeln!(out, "end_header").ok();
    let mut bytes = out.into_bytes();
    for part in &scene.parts {
        for position in &part.positions {
            for value in position {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
    }
    let mut offset = 0i32;
    for part in &scene.parts {
        let color = material_srgb(&document.materials()[part.material as usize]);
        for polygon in &part.polygons {
            let count = u8::try_from(polygon.indices.len())
                .map_err(|_| Error::invalid_input("ply: polygon with more than 255 corners is not supported"))?;
            bytes.push(count);
            for index in &polygon.indices {
                bytes.extend_from_slice(&(offset + *index as i32).to_le_bytes());
            }
            bytes.extend_from_slice(&color);
        }
        offset += part.positions.len() as i32;
    }
    Ok(bytes)
}

// ---------- OFF ----------

fn off_float(value: f32) -> String {
    let mut text = format!("{value:.6}");
    while text.ends_with('0') {
        text.pop();
    }
    if text.ends_with('.') {
        text.pop();
    }
    if text == "-0" || text.is_empty() {
        text = "0".to_owned();
    }
    text
}

fn write_off(scene: &ExportScene, document: &MeshDocument) -> Result<Vec<u8>, Error> {
    let vertex_count: usize = scene.parts.iter().map(|part| part.positions.len()).sum();
    let face_count: usize = scene.parts.iter().map(|part| part.polygons.len()).sum();
    let mut out = String::new();
    writeln!(out, "COFF").ok();
    writeln!(out, "{vertex_count} {face_count} 0").ok();
    for part in &scene.parts {
        let color = material_srgb(&document.materials()[part.material as usize]);
        for position in &part.positions {
            writeln!(
                out,
                "{} {} {} {} {} {} {}",
                off_float(position[0]),
                off_float(position[1]),
                off_float(position[2]),
                off_float(color[0] as f32 / 255.0),
                off_float(color[1] as f32 / 255.0),
                off_float(color[2] as f32 / 255.0),
                off_float(color[3] as f32 / 255.0),
            )
            .ok();
        }
    }
    let mut offset = 0usize;
    for part in &scene.parts {
        let color = material_srgb(&document.materials()[part.material as usize]);
        for polygon in &part.polygons {
            write!(out, "{}", polygon.indices.len()).ok();
            for index in &polygon.indices {
                write!(out, " {}", offset + *index as usize).ok();
            }
            writeln!(
                out,
                " {} {} {} {}",
                off_float(color[0] as f32 / 255.0),
                off_float(color[1] as f32 / 255.0),
                off_float(color[2] as f32 / 255.0),
                off_float(color[3] as f32 / 255.0),
            )
            .ok();
        }
        offset += part.positions.len();
    }
    Ok(out.into_bytes())
}

// ---------- OBJ / MTL ----------

fn sanitize_obj_atom(raw: &str, fallback: &str) -> String {
    let mut text: String = raw
        .trim()
        .chars()
        .map(|character| if character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.') { character } else { '_' })
        .collect();
    if text.is_empty() || text.chars().all(|character| character == '_') {
        text = fallback.to_owned();
    }
    text
}

fn obj_material_name(raw: &str, fallback: &str, used: &mut BTreeSet<String>) -> String {
    let raw = if raw.trim().eq_ignore_ascii_case("default") { "default_material" } else { raw };
    let base = sanitize_obj_atom(raw, fallback);
    if used.insert(base.clone()) {
        return base;
    }
    let mut suffix = 2usize;
    loop {
        let candidate = format!("{base}_{suffix}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
    }
}

fn write_obj(scene: &ExportScene, document: &MeshDocument) -> Result<(Vec<u8>, BTreeMap<String, Vec<u8>>), Error> {
    let mut resources = BTreeMap::new();
    let mut material_names: BTreeMap<u16, String> = BTreeMap::new();
    let mut used_material_names = BTreeSet::new();
    for material_index in &scene.used_materials {
        let slot = &document.materials()[*material_index as usize];
        let name = obj_material_name(&slot.name, "Material", &mut used_material_names);
        material_names.insert(*material_index, name);
    }
    let mut texture_paths: BTreeMap<u16, String> = BTreeMap::new();
    let mut used_files = BTreeSet::new();
    for material_index in &scene.used_materials {
        let slot = &document.materials()[*material_index as usize];
        if let Some(texture_index) = slot.texture
            && !texture_paths.contains_key(&texture_index)
        {
            let texture = document
                .textures()
                .get(texture_index as usize)
                .ok_or_else(|| Error::invalid_input(format!("obj: material `{}` references missing texture {texture_index}", slot.name)))?;
            let file = sanitize_file_name(&texture.name, &mut used_files);
            let path = format!("textures/{file}");
            resources.insert(path.clone(), texture.bytes.clone());
            texture_paths.insert(texture_index, path);
        }
    }
    let mut mtl = String::new();
    writeln!(mtl, "# Open3D native MTL export").ok();
    for material_index in &scene.used_materials {
        let slot = &document.materials()[*material_index as usize];
        let name = &material_names[material_index];
        let base = slot.linear_base_color();
        writeln!(mtl, "newmtl {name}").ok();
        writeln!(
            mtl,
            "Kd {} {} {}",
            off_float(base[0].clamp(0.0, 1.0)),
            off_float(base[1].clamp(0.0, 1.0)),
            off_float(base[2].clamp(0.0, 1.0))
        )
        .ok();
        writeln!(mtl, "d {}", off_float(base[3].clamp(0.0, 1.0))).ok();
        writeln!(mtl, "illum {}", if slot.double_sided { 2 } else { 1 }).ok();
        if let Some(texture_index) = slot.texture
            && let Some(path) = texture_paths.get(&texture_index)
        {
            writeln!(mtl, "map_Kd {path}").ok();
        }
        writeln!(mtl).ok();
    }
    resources.insert("scene.mtl".to_owned(), mtl.into_bytes());

    let mut vertex_lines = Vec::new();
    let mut uv_lines = Vec::new();
    let mut normal_lines = Vec::new();
    let mut uv_indices: BTreeMap<[u32; 2], usize> = BTreeMap::new();
    let mut normal_indices: BTreeMap<[u32; 3], usize> = BTreeMap::new();
    let mut faces_by_part: Vec<(usize, Vec<String>)> = Vec::with_capacity(scene.parts.len());
    let mut vertex_offset = 0usize;
    for part in &scene.parts {
        for position in &part.positions {
            vertex_lines.push(format!("v {} {} {}", off_float(position[0]), off_float(position[1]), off_float(position[2])));
        }
        let mut faces = Vec::with_capacity(part.polygons.len());
        for polygon in &part.polygons {
            let mut tokens = Vec::with_capacity(polygon.indices.len());
            for (corner, index) in polygon.indices.iter().enumerate() {
                let vertex = vertex_offset + *index as usize + 1;
                let uv = polygon.uvs.get(corner).copied().flatten();
                let normal = polygon.normals.get(corner).copied().flatten();
                let uv_index = uv.map(|uv| {
                    let key = [uv[0].to_bits(), uv[1].to_bits()];
                    if let Some(index) = uv_indices.get(&key) {
                        *index
                    } else {
                        let index = uv_lines.len() + 1;
                        uv_lines.push(format!("vt {} {}", off_float(uv[0]), off_float(uv[1])));
                        uv_indices.insert(key, index);
                        index
                    }
                });
                let normal_index = normal.map(|normal| {
                    let key = [normal[0].to_bits(), normal[1].to_bits(), normal[2].to_bits()];
                    if let Some(index) = normal_indices.get(&key) {
                        *index
                    } else {
                        let index = normal_lines.len() + 1;
                        normal_lines.push(format!("vn {} {} {}", off_float(normal[0]), off_float(normal[1]), off_float(normal[2])));
                        normal_indices.insert(key, index);
                        index
                    }
                });
                tokens.push(match (uv_index, normal_index) {
                    (Some(uv), Some(normal)) => format!("{vertex}/{uv}/{normal}"),
                    (Some(uv), None) => format!("{vertex}/{uv}"),
                    (None, Some(normal)) => format!("{vertex}//{normal}"),
                    (None, None) => vertex.to_string(),
                });
            }
            faces.push(format!("f {}", tokens.join(" ")));
        }
        faces_by_part.push((part.material as usize, faces));
        vertex_offset += part.positions.len();
    }

    let mut out = String::new();
    writeln!(out, "# Open3D native OBJ export").ok();
    writeln!(out, "mtllib scene.mtl").ok();
    for line in &vertex_lines {
        writeln!(out, "{line}").ok();
    }
    for line in &uv_lines {
        writeln!(out, "{line}").ok();
    }
    for line in &normal_lines {
        writeln!(out, "{line}").ok();
    }
    let mut last_object: Option<&str> = None;
    for (part, (material, faces)) in scene.parts.iter().zip(&faces_by_part) {
        if last_object != Some(part.object_name.as_str()) {
            writeln!(out, "o {}", sanitize_obj_atom(&part.object_name, "Object")).ok();
            last_object = Some(part.object_name.as_str());
        }
        writeln!(out, "usemtl {}", material_names[&(*material as u16)]).ok();
        for face in faces {
            writeln!(out, "{face}").ok();
        }
    }
    Ok((out.into_bytes(), resources))
}

// ---------- COLLADA ----------

fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for character in raw.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(character),
        }
    }
    out
}

fn write_dae(scene: &ExportScene, document: &MeshDocument) -> Result<(Vec<u8>, BTreeMap<String, Vec<u8>>), Error> {
    let mut resources = BTreeMap::new();
    let mut texture_images: BTreeMap<u16, (String, String)> = BTreeMap::new();
    let mut used_files = BTreeSet::new();
    for material_index in &scene.used_materials {
        let slot = &document.materials()[*material_index as usize];
        if let Some(texture_index) = slot.texture
            && !texture_images.contains_key(&texture_index)
        {
            let texture = document
                .textures()
                .get(texture_index as usize)
                .ok_or_else(|| Error::invalid_input(format!("dae: material `{}` references missing texture {texture_index}", slot.name)))?;
            let file = sanitize_file_name(&texture.name, &mut used_files);
            let path = format!("textures/{file}");
            resources.insert(path.clone(), texture.bytes.clone());
            let image_id = format!("image_{}", texture_images.len());
            texture_images.insert(texture_index, (image_id, path));
        }
    }
    let mut groups: Vec<(String, Vec<&ScenePart>)> = Vec::new();
    for part in &scene.parts {
        if let Some((_, parts)) = groups.iter_mut().find(|(name, _)| *name == part.object_name) {
            parts.push(part);
        } else {
            groups.push((part.object_name.clone(), vec![part]));
        }
    }

    let mut out = String::new();
    writeln!(out, "<?xml version=\"1.0\" encoding=\"utf-8\"?>").ok();
    writeln!(out, "<COLLADA xmlns=\"http://www.collada.org/2005/11/COLLADASchema\" version=\"1.4.1\">").ok();
    writeln!(out, "  <asset>").ok();
    writeln!(out, "    <contributor><authoring_tool>Open3D native exporter</authoring_tool></contributor>").ok();
    writeln!(out, "    <unit name=\"millimeter\" meter=\"0.001\"/>").ok();
    writeln!(out, "    <up_axis>Y_UP</up_axis>").ok();
    writeln!(out, "  </asset>").ok();
    if !texture_images.is_empty() {
        writeln!(out, "  <library_images>").ok();
        for (image_id, path) in texture_images.values() {
            writeln!(out, "    <image id=\"{image_id}\"><init_from>{}</init_from></image>", xml_escape(path)).ok();
        }
        writeln!(out, "  </library_images>").ok();
    }
    writeln!(out, "  <library_effects>").ok();
    for material_index in &scene.used_materials {
        let slot = &document.materials()[*material_index as usize];
        let sid = *material_index as usize;
        let base = slot.linear_base_color();
        let srgb = [linear_to_srgb(base[0]), linear_to_srgb(base[1]), linear_to_srgb(base[2])];
        let roughness = slot.roughness_factor.unwrap_or(0.5).clamp(0.04, 1.0);
        let shininess = (2.0 / (roughness * roughness) - 2.0).clamp(0.0, 1000.0);
        let texture = slot.texture.and_then(|texture_index| texture_images.get(&texture_index));
        writeln!(out, "    <effect id=\"effect_{sid}\">").ok();
        writeln!(out, "      <profile_COMMON>").ok();
        if let Some((image_id, _)) = texture {
            writeln!(out, "        <newparam sid=\"surface_{sid}\"><surface type=\"2D\"><init_from>{image_id}</init_from></surface></newparam>").ok();
            writeln!(out, "        <newparam sid=\"sampler_{sid}\"><sampler2D><source>surface_{sid}</source></sampler2D></newparam>").ok();
        }
        writeln!(out, "        <technique sid=\"common\">").ok();
        writeln!(out, "          <phong>").ok();
        writeln!(out, "            <emission><color>0 0 0 1</color></emission>").ok();
        write!(
            out,
            "            <diffuse><color>{} {} {} 1</color>",
            usd_float(srgb[0]),
            usd_float(srgb[1]),
            usd_float(srgb[2])
        )
        .ok();
        if texture.is_some() {
            write!(out, "<texture texture=\"sampler_{sid}\" texcoord=\"UVSET0\"/>").ok();
        }
        writeln!(out, "</diffuse>").ok();
        writeln!(out, "            <specular><color>0.04 0.04 0.04 1</color></specular>").ok();
        writeln!(out, "            <shininess><float>{}</float></shininess>", usd_float(shininess)).ok();
        writeln!(out, "            <transparent opaque=\"A_ONE\"><color>1 1 1 1</color></transparent>").ok();
        writeln!(out, "            <transparency><float>{}</float></transparency>", usd_float(base[3].clamp(0.0, 1.0))).ok();
        if slot.double_sided {
            writeln!(out, "            <extra><technique profile=\"GOOGLEEARTH\"><double_sided>1</double_sided></technique></extra>").ok();
        }
        writeln!(out, "          </phong>").ok();
        writeln!(out, "        </technique>").ok();
        writeln!(out, "      </profile_COMMON>").ok();
        writeln!(out, "    </effect>").ok();
    }
    writeln!(out, "  </library_effects>").ok();
    writeln!(out, "  <library_materials>").ok();
    for material_index in &scene.used_materials {
        let slot = &document.materials()[*material_index as usize];
        let sid = *material_index as usize;
        writeln!(
            out,
            "    <material id=\"mat_{sid}\" name=\"{}\"><instance_effect url=\"#effect_{sid}\"/></material>",
            xml_escape(&slot.name)
        )
        .ok();
    }
    writeln!(out, "  </library_materials>").ok();
    writeln!(out, "  <library_geometries>").ok();
    for (group_index, (object_name, parts)) in groups.iter().enumerate() {
        let g = group_index + 1;
        let mut positions: Vec<[f32; 3]> = Vec::new();
        let mut part_offsets = Vec::with_capacity(parts.len());
        for part in parts {
            part_offsets.push(positions.len());
            positions.extend_from_slice(&part.positions);
        }
        writeln!(out, "    <geometry id=\"geom_{g}\" name=\"{}\">", xml_escape(object_name)).ok();
        writeln!(out, "      <mesh>").ok();
        writeln!(
            out,
            "        <source id=\"geom_{g}_pos\"><float_array id=\"geom_{g}_pos_arr\" count=\"{}\">",
            positions.len() * 3
        )
        .ok();
        for (index, point) in positions.iter().enumerate() {
            if index > 0 {
                write!(out, " ").ok();
            }
            write!(out, "{} {} {}", usd_float(point[0]), usd_float(point[1]), usd_float(point[2])).ok();
        }
        writeln!(out, "</float_array><technique_common><accessor source=\"#geom_{g}_pos_arr\" count=\"{}\" stride=\"3\"><param name=\"X\" type=\"float\"/><param name=\"Y\" type=\"float\"/><param name=\"Z\" type=\"float\"/></accessor></technique_common></source>", positions.len()).ok();
        writeln!(out, "        <vertices id=\"geom_{g}_vertices\"><input semantic=\"POSITION\" source=\"#geom_{g}_pos\"/></vertices>").ok();
        for (part_index, part) in parts.iter().enumerate() {
            let part_position_offset = part_offsets[part_index];
            let all_have_normals = !part.polygons.is_empty()
                && part
                    .polygons
                    .iter()
                    .all(|polygon| polygon.normals.len() == polygon.indices.len() && polygon.normals.iter().all(Option::is_some));
            let all_have_uvs = !part.polygons.is_empty()
                && part
                    .polygons
                    .iter()
                    .all(|polygon| polygon.uvs.len() == polygon.indices.len() && polygon.uvs.iter().all(Option::is_some));
            let corner_count: usize = part.polygons.iter().map(|polygon| polygon.indices.len()).sum();
            if all_have_normals {
                writeln!(
                    out,
                    "        <source id=\"geom_{g}_p{part_index}_norm\"><float_array id=\"geom_{g}_p{part_index}_norm_arr\" count=\"{}\">",
                    corner_count * 3
                )
                .ok();
                let mut first = true;
                for polygon in &part.polygons {
                    for normal in polygon.normals.iter().flatten() {
                        if !first {
                            write!(out, " ").ok();
                        }
                        first = false;
                        write!(out, "{} {} {}", usd_float(normal[0]), usd_float(normal[1]), usd_float(normal[2])).ok();
                    }
                }
                writeln!(
                    out,
                    "</float_array><technique_common><accessor source=\"#geom_{g}_p{part_index}_norm_arr\" count=\"{corner_count}\" stride=\"3\"><param name=\"X\" type=\"float\"/><param name=\"Y\" type=\"float\"/><param name=\"Z\" type=\"float\"/></accessor></technique_common></source>"
                )
                .ok();
            }
            if all_have_uvs {
                writeln!(
                    out,
                    "        <source id=\"geom_{g}_p{part_index}_uv\"><float_array id=\"geom_{g}_p{part_index}_uv_arr\" count=\"{}\">",
                    corner_count * 2
                )
                .ok();
                let mut first = true;
                for polygon in &part.polygons {
                    for uv in polygon.uvs.iter().flatten() {
                        if !first {
                            write!(out, " ").ok();
                        }
                        first = false;
                        write!(out, "{} {}", usd_float(uv[0]), usd_float(uv[1])).ok();
                    }
                }
                writeln!(
                    out,
                    "</float_array><technique_common><accessor source=\"#geom_{g}_p{part_index}_uv_arr\" count=\"{corner_count}\" stride=\"2\"><param name=\"S\" type=\"float\"/><param name=\"T\" type=\"float\"/></accessor></technique_common></source>"
                )
                .ok();
            }
            writeln!(out, "        <polylist material=\"sym_{}\" count=\"{}\">", part.material, part.polygons.len()).ok();
            writeln!(out, "          <input semantic=\"VERTEX\" source=\"#geom_{g}_vertices\" offset=\"0\"/>").ok();
            let mut offset = 1usize;
            if all_have_normals {
                writeln!(
                    out,
                    "          <input semantic=\"NORMAL\" source=\"#geom_{g}_p{part_index}_norm\" offset=\"{offset}\"/>"
                )
                .ok();
                offset += 1;
            }
            if all_have_uvs {
                writeln!(
                    out,
                    "          <input semantic=\"TEXCOORD\" source=\"#geom_{g}_p{part_index}_uv\" offset=\"{offset}\" set=\"0\"/>"
                )
                .ok();
            }
            write!(out, "          <vcount>").ok();
            for (index, polygon) in part.polygons.iter().enumerate() {
                if index > 0 {
                    write!(out, " ").ok();
                }
                write!(out, "{}", polygon.indices.len()).ok();
            }
            writeln!(out, "</vcount>").ok();
            write!(out, "          <p>").ok();
            let mut corner_cursor = 0usize;
            let mut first = true;
            for polygon in &part.polygons {
                for index in &polygon.indices {
                    if !first {
                        write!(out, " ").ok();
                    }
                    first = false;
                    write!(out, "{}", part_position_offset + *index as usize).ok();
                    if all_have_normals {
                        write!(out, " {corner_cursor}").ok();
                    }
                    if all_have_uvs {
                        write!(out, " {corner_cursor}").ok();
                    }
                    corner_cursor += 1;
                }
            }
            writeln!(out, "</p>").ok();
            writeln!(out, "        </polylist>").ok();
        }
        writeln!(out, "      </mesh>").ok();
        writeln!(out, "    </geometry>").ok();
    }
    writeln!(out, "  </library_geometries>").ok();
    writeln!(out, "  <library_visual_scenes>").ok();
    writeln!(out, "    <visual_scene id=\"Scene\" name=\"Scene\">").ok();
    for (group_index, (object_name, parts)) in groups.iter().enumerate() {
        let g = group_index + 1;
        writeln!(out, "      <node id=\"node_{g}\" name=\"{}\" type=\"NODE\">", xml_escape(object_name)).ok();
        writeln!(out, "        <instance_geometry url=\"#geom_{g}\">").ok();
        writeln!(out, "          <bind_material>").ok();
        writeln!(out, "            <technique_common>").ok();
        let mut seen_materials = BTreeSet::new();
        for part in parts {
            if seen_materials.insert(part.material) {
                writeln!(
                    out,
                    "              <instance_material symbol=\"sym_{}\" target=\"#mat_{}\"><bind_vertex_input semantic=\"UVSET0\" input_semantic=\"TEXCOORD\" input_set=\"0\"/></instance_material>",
                    part.material, part.material
                )
                .ok();
            }
        }
        writeln!(out, "            </technique_common>").ok();
        writeln!(out, "          </bind_material>").ok();
        writeln!(out, "        </instance_geometry>").ok();
        writeln!(out, "      </node>").ok();
    }
    writeln!(out, "    </visual_scene>").ok();
    writeln!(out, "  </library_visual_scenes>").ok();
    writeln!(out, "  <scene><instance_visual_scene url=\"#Scene\"/></scene>").ok();
    writeln!(out, "</COLLADA>").ok();
    Ok((out.into_bytes(), resources))
}

// ---------- glTF 2.0 JSON ----------

fn gltf_align4(bin: &mut Vec<u8>) {
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
}

fn gltf_buffer_view(bin: &mut Vec<u8>, views: &mut Vec<Value>, bytes: &[u8], target: u32) -> usize {
    gltf_align4(bin);
    let offset = bin.len();
    bin.extend_from_slice(bytes);
    views.push(serde_json::json!({
        "buffer": 0,
        "byteOffset": offset,
        "byteLength": bytes.len(),
        "target": target
    }));
    views.len() - 1
}

fn gltf_f32_bytes(values: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(values.len() * 4);
    for value in values {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

fn gltf_u32_bytes(values: &[u32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(values.len() * 4);
    for value in values {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

fn write_gltf(scene: &ExportScene, document: &MeshDocument) -> Result<(Vec<u8>, BTreeMap<String, Vec<u8>>), Error> {
    let mut resources = BTreeMap::new();
    let mut images: Vec<Value> = Vec::new();
    let mut textures_json: Vec<Value> = Vec::new();
    let mut texture_index_map: BTreeMap<u16, usize> = BTreeMap::new();
    let mut used_files = BTreeSet::new();
    let mut material_index_map: BTreeMap<u16, usize> = BTreeMap::new();
    let mut materials_json: Vec<Value> = Vec::new();
    for material_index in &scene.used_materials {
        let slot = &document.materials()[*material_index as usize];
        let base = slot.linear_base_color();
        let mut pbr = Map::new();
        pbr.insert("baseColorFactor".to_owned(), serde_json::json!(base));
        pbr.insert("metallicFactor".to_owned(), serde_json::json!(slot.metallic_factor.unwrap_or(1.0)));
        pbr.insert("roughnessFactor".to_owned(), serde_json::json!(slot.roughness_factor.unwrap_or(1.0)));
        if let Some(texture_index) = slot.texture {
            let gltf_texture = if let Some(existing) = texture_index_map.get(&texture_index) {
                *existing
            } else {
                let texture = document
                    .textures()
                    .get(texture_index as usize)
                    .ok_or_else(|| Error::invalid_input(format!("gltf: material `{}` references missing texture {texture_index}", slot.name)))?;
                let file = sanitize_file_name(&texture.name, &mut used_files);
                let path = format!("textures/{file}");
                resources.insert(path.clone(), texture.bytes.clone());
                let image_index = images.len();
                images.push(serde_json::json!({ "uri": path, "name": texture.name }));
                let gltf_texture = textures_json.len();
                textures_json.push(serde_json::json!({ "sampler": 0, "source": image_index }));
                texture_index_map.insert(texture_index, gltf_texture);
                gltf_texture
            };
            pbr.insert("baseColorTexture".to_owned(), serde_json::json!({ "index": gltf_texture }));
        }
        let mut material = Map::new();
        material.insert("name".to_owned(), serde_json::json!(slot.name));
        material.insert("pbrMetallicRoughness".to_owned(), Value::Object(pbr));
        material.insert("doubleSided".to_owned(), serde_json::json!(slot.double_sided));
        match slot.alpha_mode {
            MaterialAlphaMode::Opaque => {}
            MaterialAlphaMode::Mask => {
                material.insert("alphaMode".to_owned(), serde_json::json!("MASK"));
                material.insert("alphaCutoff".to_owned(), serde_json::json!(slot.alpha_cutoff.clamp(0.0, 1.0)));
            }
            MaterialAlphaMode::Blend => {
                material.insert("alphaMode".to_owned(), serde_json::json!("BLEND"));
            }
        }
        if let Some(emission) = slot.emission
            && emission.texture.is_none()
            && emission.mask.is_none()
            && matches!(emission.mode, EmissionMode::Add | EmissionMode::GltfAdd)
        {
            let strength = emission.strength.max(0.0);
            material.insert(
                "emissiveFactor".to_owned(),
                serde_json::json!([
                    (emission.color[0] * strength).clamp(0.0, 1.0),
                    (emission.color[1] * strength).clamp(0.0, 1.0),
                    (emission.color[2] * strength).clamp(0.0, 1.0)
                ]),
            );
        }
        material_index_map.insert(*material_index, materials_json.len());
        materials_json.push(Value::Object(material));
    }

    let mut groups: Vec<(String, Vec<&ScenePart>)> = Vec::new();
    for part in &scene.parts {
        if let Some((_, parts)) = groups.iter_mut().find(|(name, _)| *name == part.object_name) {
            parts.push(part);
        } else {
            groups.push((part.object_name.clone(), vec![part]));
        }
    }

    let mut bin: Vec<u8> = Vec::new();
    let mut views: Vec<Value> = Vec::new();
    let mut accessors: Vec<Value> = Vec::new();
    let mut meshes: Vec<Value> = Vec::new();
    let mut nodes: Vec<Value> = Vec::new();
    for (object_name, parts) in &groups {
        let mut primitives: Vec<Value> = Vec::new();
        for part in parts {
            let all_have_normals = !part.polygons.is_empty()
                && part
                    .polygons
                    .iter()
                    .all(|polygon| polygon.normals.len() == polygon.indices.len() && polygon.normals.iter().all(Option::is_some));
            let all_have_uvs = !part.polygons.is_empty()
                && part
                    .polygons
                    .iter()
                    .all(|polygon| polygon.uvs.len() == polygon.indices.len() && polygon.uvs.iter().all(Option::is_some));
            let mut lookup: BTreeMap<(usize, Option<[u32; 3]>, Option<[u32; 2]>), u32> = BTreeMap::new();
            let mut positions: Vec<f32> = Vec::new();
            let mut normals: Vec<f32> = Vec::new();
            let mut uvs: Vec<f32> = Vec::new();
            let mut indices: Vec<u32> = Vec::new();
            for polygon in &part.polygons {
                let mut corners: Vec<u32> = Vec::with_capacity(polygon.indices.len());
                for (corner, position_index) in polygon.indices.iter().enumerate() {
                    let position_index = *position_index as usize;
                    let point = *part
                        .positions
                        .get(position_index)
                        .ok_or_else(|| Error::invalid_input("gltf: polygon references a missing vertex"))?;
                    let normal = if all_have_normals {
                        polygon.normals.get(corner).and_then(|normal| *normal)
                    } else {
                        None
                    };
                    let uv = if all_have_uvs {
                        polygon.uvs.get(corner).and_then(|uv| *uv)
                    } else {
                        None
                    };
                    let normal_key = normal.map(|normal| [normal[0].to_bits(), normal[1].to_bits(), normal[2].to_bits()]);
                    let uv_key = uv.map(|uv| [uv[0].to_bits(), uv[1].to_bits()]);
                    let key = (position_index, normal_key, uv_key);
                    let vertex = if let Some(existing) = lookup.get(&key) {
                        *existing
                    } else {
                        let vertex = (positions.len() / 3) as u32;
                        positions.extend_from_slice(&[point[0] / 1000.0, point[1] / 1000.0, point[2] / 1000.0]);
                        if let Some(normal) = normal {
                            normals.extend_from_slice(&normal);
                        }
                        if let Some(uv) = uv {
                            uvs.extend_from_slice(&[uv[0], 1.0 - uv[1]]);
                        }
                        lookup.insert(key, vertex);
                        vertex
                    };
                    corners.push(vertex);
                }
                for tip in 1..corners.len().saturating_sub(1) {
                    indices.extend_from_slice(&[corners[0], corners[tip], corners[tip + 1]]);
                }
            }
            let vertex_count = positions.len() / 3;
            let mut min = [f32::INFINITY; 3];
            let mut max = [f32::NEG_INFINITY; 3];
            for chunk in positions.chunks_exact(3) {
                for axis in 0..3 {
                    min[axis] = min[axis].min(chunk[axis]);
                    max[axis] = max[axis].max(chunk[axis]);
                }
            }
            let position_view = gltf_buffer_view(&mut bin, &mut views, &gltf_f32_bytes(&positions), 34962);
            let position_accessor = accessors.len();
            accessors.push(serde_json::json!({
                "bufferView": position_view,
                "componentType": 5126,
                "count": vertex_count,
                "type": "VEC3",
                "min": min,
                "max": max
            }));
            let mut attributes = Map::new();
            attributes.insert("POSITION".to_owned(), serde_json::json!(position_accessor));
            if all_have_normals {
                let normal_view = gltf_buffer_view(&mut bin, &mut views, &gltf_f32_bytes(&normals), 34962);
                let normal_accessor = accessors.len();
                accessors.push(serde_json::json!({
                    "bufferView": normal_view,
                    "componentType": 5126,
                    "count": vertex_count,
                    "type": "VEC3"
                }));
                attributes.insert("NORMAL".to_owned(), serde_json::json!(normal_accessor));
            }
            if all_have_uvs {
                let uv_view = gltf_buffer_view(&mut bin, &mut views, &gltf_f32_bytes(&uvs), 34962);
                let uv_accessor = accessors.len();
                accessors.push(serde_json::json!({
                    "bufferView": uv_view,
                    "componentType": 5126,
                    "count": vertex_count,
                    "type": "VEC2"
                }));
                attributes.insert("TEXCOORD_0".to_owned(), serde_json::json!(uv_accessor));
            }
            let index_view = gltf_buffer_view(&mut bin, &mut views, &gltf_u32_bytes(&indices), 34963);
            let index_accessor = accessors.len();
            accessors.push(serde_json::json!({
                "bufferView": index_view,
                "componentType": 5125,
                "count": indices.len(),
                "type": "SCALAR"
            }));
            let mut primitive = Map::new();
            primitive.insert("attributes".to_owned(), Value::Object(attributes));
            primitive.insert("indices".to_owned(), serde_json::json!(index_accessor));
            if let Some(material) = material_index_map.get(&part.material) {
                primitive.insert("material".to_owned(), serde_json::json!(material));
            }
            primitives.push(Value::Object(primitive));
        }
        let mesh_index = meshes.len();
        meshes.push(serde_json::json!({ "name": object_name, "primitives": primitives }));
        nodes.push(serde_json::json!({ "name": object_name, "mesh": mesh_index }));
    }
    gltf_align4(&mut bin);
    let byte_length = bin.len();
    resources.insert("scene.bin".to_owned(), bin);

    let roots: Vec<usize> = (0..nodes.len()).collect();
    let mut root = Map::new();
    root.insert(
        "asset".to_owned(),
        serde_json::json!({ "version": "2.0", "generator": "Open3D native glTF exporter" }),
    );
    root.insert("scene".to_owned(), serde_json::json!(0));
    root.insert("scenes".to_owned(), serde_json::json!([{ "nodes": roots }]));
    root.insert("nodes".to_owned(), Value::Array(nodes));
    root.insert("meshes".to_owned(), Value::Array(meshes));
    root.insert("materials".to_owned(), Value::Array(materials_json));
    root.insert("accessors".to_owned(), Value::Array(accessors));
    root.insert("bufferViews".to_owned(), Value::Array(views));
    root.insert("buffers".to_owned(), serde_json::json!([{ "uri": "scene.bin", "byteLength": byte_length }]));
    if !images.is_empty() {
        root.insert("images".to_owned(), Value::Array(images));
        root.insert(
            "samplers".to_owned(),
            serde_json::json!([{ "magFilter": 9729, "minFilter": 9987, "wrapS": 10497, "wrapT": 10497 }]),
        );
        root.insert("textures".to_owned(), Value::Array(textures_json));
    }
    let bytes = serde_json::to_vec_pretty(&Value::Object(root))
        .map_err(|error| Error::invalid_input(format!("gltf: cannot serialize document: {error}")))?;
    Ok((bytes, resources))
}

// ---------- 3MF ----------

fn xml_escape_attr(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for character in raw.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            control if control.is_control() => {}
            other => out.push(other),
        }
    }
    out
}

struct ThreeMfTexture {
    texture_id: String,
    group_id: String,
    coords_map: BTreeMap<[u32; 2], usize>,
    coords: Vec<[f32; 2]>,
}

fn threemf_object_double_sided(parts: &[&ScenePart], document: &MeshDocument) -> Option<bool> {
    let first = parts.first()?;
    let materials = document.materials();
    let expected = materials[first.material as usize].double_sided;
    if parts.iter().all(|part| materials[part.material as usize].double_sided == expected) {
        Some(expected)
    } else {
        None
    }
}

fn write_threemf(scene: &ExportScene, document: &MeshDocument) -> Result<Vec<u8>, Error> {
    use std::fmt::Write as _;
    let materials = document.materials();
    let mut texture_slots: BTreeMap<u16, bool> = BTreeMap::new();
    for material_index in &scene.used_materials {
        let slot = &materials[*material_index as usize];
        let all_uvs = scene
            .parts
            .iter()
            .filter(|part| part.material == *material_index)
            .all(|part| part.polygons.iter().all(|polygon| polygon.uvs.iter().all(Option::is_some)));
        texture_slots.insert(*material_index, slot.texture.is_some() && all_uvs);
    }

    let mut next_id = 1u32;
    let mut allocate_id = || {
        let id = next_id;
        next_id += 1;
        id.to_string()
    };
    let color_slots: Vec<u16> = scene
        .used_materials
        .iter()
        .copied()
        .filter(|material_index| !texture_slots.get(material_index).copied().unwrap_or(false))
        .collect();
    let basematerials_id = if color_slots.is_empty() { None } else { Some(allocate_id()) };
    let color_indices: BTreeMap<u16, usize> = color_slots.iter().enumerate().map(|(index, slot)| (*slot, index)).collect();

    let mut texture_groups: BTreeMap<u16, ThreeMfTexture> = BTreeMap::new();
    let mut texture_members: BTreeMap<u16, String> = BTreeMap::new();
    let mut package_resources: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut used_files = BTreeSet::new();
    for material_index in &scene.used_materials {
        if !texture_slots.get(material_index).copied().unwrap_or(false) {
            continue;
        }
        let slot = &materials[*material_index as usize];
        let texture_index = slot
            .texture
            .ok_or_else(|| Error::invalid_input(format!("3mf: material `{}` lost its texture binding", slot.name)))?;
        let texture = document
            .textures()
            .get(texture_index as usize)
            .ok_or_else(|| Error::invalid_input(format!("3mf: material `{}` references missing texture {texture_index}", slot.name)))?;
        let file = sanitize_file_name(&texture.name, &mut used_files);
        let member = format!("3D/Textures/{file}");
        package_resources.insert(member.clone(), texture.bytes.clone());
        let texture_id = allocate_id();
        let group_id = allocate_id();
        let mut coords_map = BTreeMap::new();
        let mut coords = Vec::new();
        for part in scene.parts.iter().filter(|part| part.material == *material_index) {
            for polygon in &part.polygons {
                for uv in &polygon.uvs {
                    let uv = uv.ok_or_else(|| Error::invalid_input("3mf: texture corner is missing its UV coordinate"))?;
                    let key = [uv[0].to_bits(), (1.0f32 - uv[1]).to_bits()];
                    if !coords_map.contains_key(&key) {
                        coords_map.insert(key, coords.len());
                        coords.push([uv[0], 1.0f32 - uv[1]]);
                    }
                }
            }
        }
        texture_groups.insert(*material_index, ThreeMfTexture { texture_id, group_id, coords_map, coords });
        texture_members.insert(*material_index, member);
    }

    let mut object_groups: Vec<(String, Vec<&ScenePart>)> = Vec::new();
    for part in &scene.parts {
        if let Some((_, parts)) = object_groups.iter_mut().find(|(name, _)| *name == part.object_name) {
            parts.push(part);
        } else {
            object_groups.push((part.object_name.clone(), vec![part]));
        }
    }
    let object_id_start = next_id;

    let mut model = String::new();
    writeln!(model, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>").ok();
    writeln!(
        model,
        "<model unit=\"millimeter\" xml:lang=\"en-US\" xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\" xmlns:m=\"http://schemas.microsoft.com/3dmanufacturing/material/2015/02\">"
    )
    .ok();
    writeln!(model, "  <metadata name=\"Title\">Open3D</metadata>").ok();
    writeln!(model, "  <resources>").ok();
    if let Some(group_id) = &basematerials_id {
        writeln!(model, "    <basematerials id=\"{group_id}\">").ok();
        for material_index in &color_slots {
            let slot = &materials[*material_index as usize];
            let color = material_srgb(slot);
            writeln!(
                model,
                "      <base name=\"{}\" displaycolor=\"#{:02X}{:02X}{:02X}{:02X}\"/>",
                xml_escape_attr(&slot.name),
                color[0],
                color[1],
                color[2],
                color[3]
            )
            .ok();
        }
        writeln!(model, "    </basematerials>").ok();
    }
    for material_index in &scene.used_materials {
        let Some(texture) = texture_groups.get(material_index) else { continue };
        let member = texture_members.get(material_index).map(String::as_str).unwrap_or("");
        writeln!(model, "    <m:texture2d id=\"{}\" path=\"/{member}\"/>", texture.texture_id).ok();
        writeln!(model, "    <m:texture2dgroup id=\"{}\" texid=\"{}\">", texture.group_id, texture.texture_id).ok();
        for uv in &texture.coords {
            writeln!(model, "      <m:tex2coord u=\"{}\" v=\"{}\"/>", usd_float(uv[0]), usd_float(uv[1])).ok();
        }
        writeln!(model, "    </m:texture2dgroup>").ok();
    }
    for (object_index, (object_name, parts)) in object_groups.iter().enumerate() {
        let object_id = object_id_start as usize + object_index;
        writeln!(
            model,
            "    <object id=\"{object_id}\" name=\"{}\" type=\"model\">",
            xml_escape_attr(object_name)
        )
        .ok();
        if let Some(double_sided) = threemf_object_double_sided(parts, document) {
            writeln!(
                model,
                "      <metadatagroup><metadata name=\"open3d:doubleSided\">{}</metadata></metadatagroup>",
                if double_sided { 1 } else { 0 }
            )
            .ok();
        }
        writeln!(model, "      <mesh>").ok();
        writeln!(model, "        <vertices>").ok();
        for part in parts {
            for position in &part.positions {
                writeln!(
                    model,
                    "          <vertex x=\"{}\" y=\"{}\" z=\"{}\"/>",
                    usd_float(position[0]),
                    usd_float(position[1]),
                    usd_float(position[2])
                )
                .ok();
            }
        }
        writeln!(model, "        </vertices>").ok();
        writeln!(model, "        <triangles>").ok();
        let mut vertex_base = 0usize;
        for part in parts {
            let texture = if texture_slots.get(&part.material).copied().unwrap_or(false) {
                texture_groups.get(&part.material)
            } else {
                None
            };
            for polygon in &part.polygons {
                if polygon.indices.len() < 3 {
                    continue;
                }
                for tip in 1..polygon.indices.len() - 1 {
                    let corners = [0usize, tip, tip + 1];
                    let v1 = vertex_base + polygon.indices[corners[0]] as usize;
                    let v2 = vertex_base + polygon.indices[corners[1]] as usize;
                    let v3 = vertex_base + polygon.indices[corners[2]] as usize;
                    if let Some(texture) = texture {
                        let mut property = [0usize; 3];
                        for (position, corner) in corners.iter().enumerate() {
                            let uv = polygon.uvs[*corner]
                                .ok_or_else(|| Error::invalid_input("3mf: textured triangle corner is missing its UV coordinate"))?;
                            let key = [uv[0].to_bits(), (1.0f32 - uv[1]).to_bits()];
                            property[position] = *texture
                                .coords_map
                                .get(&key)
                                .ok_or_else(|| Error::invalid_input("3mf: textured triangle corner is missing its UV coordinate"))?;
                        }
                        writeln!(
                            model,
                            "          <triangle v1=\"{v1}\" v2=\"{v2}\" v3=\"{v3}\" pid=\"{}\" p1=\"{}\" p2=\"{}\" p3=\"{}\"/>",
                            texture.group_id, property[0], property[1], property[2]
                        )
                        .ok();
                    } else {
                        let group_id = basematerials_id
                            .as_ref()
                            .ok_or_else(|| Error::invalid_input("3mf: untextured triangle has no basematerials group"))?;
                        let property = *color_indices
                            .get(&part.material)
                            .ok_or_else(|| Error::invalid_input("3mf: triangle material has no basematerials entry"))?;
                        writeln!(
                            model,
                            "          <triangle v1=\"{v1}\" v2=\"{v2}\" v3=\"{v3}\" pid=\"{group_id}\" p1=\"{property}\" p2=\"{property}\" p3=\"{property}\"/>"
                        )
                        .ok();
                    }
                }
            }
            vertex_base += part.positions.len();
        }
        writeln!(model, "        </triangles>").ok();
        writeln!(model, "      </mesh>").ok();
        writeln!(model, "    </object>").ok();
    }
    writeln!(model, "  </resources>").ok();
    writeln!(model, "  <build>").ok();
    for object_index in 0..object_groups.len() {
        let object_id = object_id_start as usize + object_index;
        writeln!(model, "    <item objectid=\"{object_id}\"/>").ok();
    }
    writeln!(model, "  </build>").ok();
    writeln!(model, "</model>").ok();

    let content_types = concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
        "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\n",
        "  <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\n",
        "  <Default Extension=\"model\" ContentType=\"application/vnd.ms-package.3dmanufacturing-3dmodel+xml\"/>\n",
        "  <Default Extension=\"png\" ContentType=\"image/png\"/>\n",
        "  <Default Extension=\"jpg\" ContentType=\"image/jpeg\"/>\n",
        "  <Default Extension=\"jpeg\" ContentType=\"image/jpeg\"/>\n",
        "</Types>\n"
    );
    let relationships = concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
        "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\n",
        "  <Relationship Target=\"/3D/3dmodel.model\" Id=\"rel0\" Type=\"http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel\"/>\n",
        "</Relationships>\n"
    );
    let mut writer = data_binary_zip::ZipWriter::new();
    writer.push(data_binary_zip::ZipEntry::stored("[Content_Types].xml", content_types.as_bytes().to_vec()));
    writer.push(data_binary_zip::ZipEntry::stored("_rels/.rels", relationships.as_bytes().to_vec()));
    writer.push(data_binary_zip::ZipEntry::stored("3D/3dmodel.model", model.into_bytes()));
    for (path, data) in package_resources {
        writer.push(data_binary_zip::ZipEntry::stored(path, data));
    }
    writer.into_bytes().map_err(|error| Error::invalid_input(format!("3mf: {error}")))
}

// ---------- X3D ----------

fn x3d_clean_identifier(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed != raw {
        return false;
    }
    let mut characters = trimmed.chars();
    let first = characters.next().unwrap_or('\0');
    (first.is_ascii_alphabetic() || first == '_') && characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

fn write_x3d(scene: &ExportScene, document: &MeshDocument) -> Result<(Vec<u8>, BTreeMap<String, Vec<u8>>), Error> {
    use std::fmt::Write as _;
    let materials = document.materials();
    let mut used_names = BTreeSet::new();
    let mut material_defs: BTreeMap<u16, String> = BTreeMap::new();
    for material_index in &scene.used_materials {
        let slot = &materials[*material_index as usize];
        let identifier = sanitize_ident(&slot.name, "material", &mut used_names);
        material_defs.insert(*material_index, identifier);
    }
    let mut texture_paths: BTreeMap<u16, String> = BTreeMap::new();
    let mut resources: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut used_files = BTreeSet::new();
    for material_index in &scene.used_materials {
        let slot = &materials[*material_index as usize];
        let Some(texture_index) = slot.texture else { continue };
        let texture = document
            .textures()
            .get(texture_index as usize)
            .ok_or_else(|| Error::invalid_input(format!("x3d: material `{}` references missing texture {texture_index}", slot.name)))?;
        let file = sanitize_file_name(&texture.name, &mut used_files);
        let path = format!("textures/{file}");
        resources.insert(path.clone(), texture.bytes.clone());
        texture_paths.insert(*material_index, path);
    }

    let mut xml = String::new();
    writeln!(xml, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>").ok();
    writeln!(
        xml,
        "<X3D profile=\"Immersive\" version=\"3.3\" xmlns:xsd=\"http://www.w3.org/2001/XMLSchema-instance\" xsd:noNamespaceSchemaLocation=\"https://www.web3d.org/specifications/x3d-3.3.xsd\">"
    )
    .ok();
    writeln!(xml, "  <head>").ok();
    writeln!(xml, "    <meta name=\"generator\" content=\"Open3D native X3D exporter\"/>").ok();
    writeln!(xml, "  </head>").ok();
    writeln!(xml, "  <Scene>").ok();
    let mut emitted_materials: BTreeSet<u16> = BTreeSet::new();
    for part in &scene.parts {
        let slot = &materials[part.material as usize];
        let shape_def = sanitize_ident(&part.object_name, "shape", &mut used_names);
        let material_def = material_defs
            .get(&part.material)
            .ok_or_else(|| Error::invalid_input("x3d: part material has no identifier"))?;
        let polygons: Vec<&ExportPolygon> = part.polygons.iter().filter(|polygon| polygon.indices.len() >= 3).collect();
        let all_uvs = !polygons.is_empty() && polygons.iter().all(|polygon| polygon.uvs.iter().all(Option::is_some));
        let all_normals = !polygons.is_empty() && polygons.iter().all(|polygon| polygon.normals.iter().all(Option::is_some));
        let write_texture = slot.texture.is_some() && all_uvs && texture_paths.contains_key(&part.material);

        writeln!(xml, "    <Shape DEF=\"{shape_def}\">").ok();
        writeln!(xml, "      <Appearance>").ok();
        if emitted_materials.insert(part.material) {
            let base = slot.linear_base_color();
            let transparency = (1.0 - base[3].clamp(0.0, 1.0)).clamp(0.0, 1.0);
            let roughness = slot.roughness_factor.unwrap_or(1.0).clamp(0.04, 1.0);
            let shininess = ((1.0 - roughness) / 0.9).clamp(0.0, 1.0);
            writeln!(
                xml,
                "        <Material DEF=\"{material_def}\" diffuseColor=\"{} {} {}\" transparency=\"{}\" shininess=\"{}\"/>",
                usd_float(base[0].clamp(0.0, 1.0)),
                usd_float(base[1].clamp(0.0, 1.0)),
                usd_float(base[2].clamp(0.0, 1.0)),
                usd_float(transparency),
                usd_float(shininess)
            )
            .ok();
        } else {
            writeln!(xml, "        <Material USE=\"{material_def}\"/>").ok();
        }
        if write_texture
            && let Some(path) = texture_paths.get(&part.material)
        {
            writeln!(xml, "        <ImageTexture url=\"{}\"/>", xml_escape_attr(path)).ok();
        }
        writeln!(xml, "      </Appearance>").ok();
        let mut coord_index = String::new();
        for polygon in &polygons {
            for index in &polygon.indices {
                if !coord_index.is_empty() {
                    coord_index.push(' ');
                }
                write!(coord_index, "{index}").ok();
            }
            coord_index.push_str(" -1");
        }
        let mut points = String::new();
        for position in &part.positions {
            for value in [position[0] / 1000.0, position[1] / 1000.0, position[2] / 1000.0] {
                if !points.is_empty() {
                    points.push(' ');
                }
                points.push_str(&usd_float(value));
            }
        }
        let mut normal_vectors = String::new();
        let mut normal_index = String::new();
        if all_normals {
            let mut cursor = 0usize;
            for polygon in &polygons {
                for normal in &polygon.normals {
                    let normal = normal.ok_or_else(|| Error::invalid_input("x3d: mapped corner normal is missing"))?;
                    for value in normal {
                        if !normal_vectors.is_empty() {
                            normal_vectors.push(' ');
                        }
                        normal_vectors.push_str(&usd_float(value));
                    }
                    if !normal_index.is_empty() {
                        normal_index.push(' ');
                    }
                    write!(normal_index, "{cursor}").ok();
                    cursor += 1;
                }
                normal_index.push(' ');
                normal_index.push_str("-1");
            }
        }
        let mut uv_points = String::new();
        let mut uv_index = String::new();
        if all_uvs {
            let mut cursor = 0usize;
            for polygon in &polygons {
                for uv in &polygon.uvs {
                    let uv = uv.ok_or_else(|| Error::invalid_input("x3d: mapped corner UV is missing"))?;
                    for value in uv {
                        if !uv_points.is_empty() {
                            uv_points.push(' ');
                        }
                        uv_points.push_str(&usd_float(value));
                    }
                    if !uv_index.is_empty() {
                        uv_index.push(' ');
                    }
                    write!(uv_index, "{cursor}").ok();
                    cursor += 1;
                }
                uv_index.push(' ');
                uv_index.push_str("-1");
            }
        }
        let solid = if slot.double_sided { "false" } else { "true" };
        let mut face_set_attrs = format!("solid=\"{solid}\" normalPerVertex=\"false\" coordIndex=\"{}\"", coord_index.trim());
        if all_normals {
            write!(face_set_attrs, " normalIndex=\"{}\"", normal_index.trim()).ok();
        }
        if all_uvs {
            write!(face_set_attrs, " texCoordIndex=\"{}\"", uv_index.trim()).ok();
        }
        writeln!(xml, "      <IndexedFaceSet {face_set_attrs}>").ok();
        writeln!(xml, "        <Coordinate point=\"{}\"/>", points.trim()).ok();
        if all_normals {
            writeln!(xml, "        <Normal vector=\"{}\"/>", normal_vectors.trim()).ok();
        }
        if all_uvs {
            writeln!(xml, "        <TextureCoordinate point=\"{}\"/>", uv_points.trim()).ok();
        }
        writeln!(xml, "      </IndexedFaceSet>").ok();
        writeln!(xml, "    </Shape>").ok();
    }
    writeln!(xml, "  </Scene>").ok();
    writeln!(xml, "</X3D>").ok();
    Ok((xml.into_bytes(), resources))
}

// ---------- USDA / USDZ ----------

fn usd_float(value: f32) -> String {
    off_float(value)
}

fn sanitize_ident(raw: &str, fallback: &str, used: &mut BTreeSet<String>) -> String {
    let mut text: String = raw
        .trim()
        .chars()
        .map(|character| if character.is_ascii_alphanumeric() || character == '_' { character } else { '_' })
        .collect();
    if text.is_empty() || !text.as_bytes()[0].is_ascii_alphabetic() && text.as_bytes()[0] != b'_' {
        text = format!("{fallback}_{text}");
    }
    if text.is_empty() {
        text = fallback.to_owned();
    }
    if !used.insert(text.clone()) {
        let base = text.clone();
        let mut suffix = 2usize;
        loop {
            let candidate = format!("{base}_{suffix}");
            if used.insert(candidate.clone()) {
                text = candidate;
                break;
            }
            suffix += 1;
        }
    }
    text
}

fn sanitize_file_name(raw: &str, used: &mut BTreeSet<String>) -> String {
    let mut stem: String = raw
        .trim()
        .chars()
        .map(|character| if character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-') { character } else { '_' })
        .collect();
    if stem.is_empty() {
        stem = "texture".to_owned();
    }
    let lower = stem.to_ascii_lowercase();
    let base = if lower.ends_with(".png") { stem[..stem.len() - 4].to_owned() } else { stem };
    let base = if base.is_empty() { "texture".to_owned() } else { base };
    let mut name = format!("{base}.png");
    if !used.insert(name.clone()) {
        let mut suffix = 2usize;
        loop {
            let candidate = format!("{base}_{suffix}.png");
            if used.insert(candidate.clone()) {
                name = candidate;
                break;
            }
            suffix += 1;
        }
    }
    name
}

fn write_usda(
    scene: &ExportScene,
    document: &MeshDocument,
) -> Result<(Vec<u8>, BTreeMap<String, Vec<u8>>), Error> {
    let mut resources = BTreeMap::new();
    let mut texture_paths: BTreeMap<u16, String> = BTreeMap::new();
    let mut used_files = BTreeSet::new();
    for material_index in &scene.used_materials {
        let slot = &document.materials()[*material_index as usize];
        if let Some(texture_index) = slot.texture {
            let texture = document
                .textures()
                .get(texture_index as usize)
                .ok_or_else(|| Error::invalid_input(format!("usda: material `{}` references missing texture {texture_index}", slot.name)))?;
            let file = sanitize_file_name(&texture.name, &mut used_files);
            let path = format!("textures/{file}");
            resources.insert(path.clone(), texture.bytes.clone());
            texture_paths.insert(texture_index, path);
        }
    }
    let mut used_mesh_names = BTreeSet::new();
    let mut used_material_names = BTreeSet::new();
    let mut material_names: BTreeMap<u16, String> = BTreeMap::new();
    for material_index in &scene.used_materials {
        let slot = &document.materials()[*material_index as usize];
        let name = sanitize_ident(&slot.name, "Material", &mut used_material_names);
        material_names.insert(*material_index, name);
    }
    let mut out = String::new();
    writeln!(out, "#usda 1.0").ok();
    writeln!(out, "(").ok();
    writeln!(out, "    defaultPrim = \"World\"").ok();
    writeln!(out, "    metersPerUnit = 0.001").ok();
    writeln!(out, "    upAxis = \"Y\"").ok();
    writeln!(out, ")").ok();
    writeln!(out).ok();
    writeln!(out, "def Xform \"World\"").ok();
    writeln!(out, "{{").ok();
    for part in &scene.parts {
        let mesh_name = sanitize_ident(&part.object_name, "Mesh", &mut used_mesh_names);
        let material_name = &material_names[&part.material];
        writeln!(out, "    def Mesh \"{mesh_name}\"").ok();
        writeln!(out, "    {{").ok();
        write!(out, "        int[] faceVertexCounts = [").ok();
        for (index, polygon) in part.polygons.iter().enumerate() {
            if index > 0 {
                write!(out, ", ").ok();
            }
            write!(out, "{}", polygon.indices.len()).ok();
        }
        writeln!(out, "]").ok();
        write!(out, "        int[] faceVertexIndices = [").ok();
        let mut first = true;
        for polygon in &part.polygons {
            for index in &polygon.indices {
                if !first {
                    write!(out, ", ").ok();
                }
                first = false;
                write!(out, "{index}").ok();
            }
        }
        writeln!(out, "]").ok();
        write!(out, "        point3f[] points = [").ok();
        for (index, point) in part.positions.iter().enumerate() {
            if index > 0 {
                write!(out, ", ").ok();
            }
            write!(out, "({}, {}, {})", usd_float(point[0]), usd_float(point[1]), usd_float(point[2])).ok();
        }
        writeln!(out, "]").ok();
        if part.polygons.iter().all(|polygon| polygon.uvs.iter().all(Option::is_some)) {
            write!(out, "        texCoord2f[] primvars:st = [").ok();
            let mut first_uv = true;
            for polygon in &part.polygons {
                for uv in polygon.uvs.iter().flatten() {
                    if !first_uv {
                        write!(out, ", ").ok();
                    }
                    first_uv = false;
                    write!(out, "({}, {})", usd_float(uv[0]), usd_float(uv[1])).ok();
                }
            }
            writeln!(out, "] (").ok();
            writeln!(out, "            interpolation = \"faceVarying\"").ok();
            writeln!(out, "        )").ok();
        }
        if part.polygons.iter().all(|polygon| polygon.normals.iter().all(Option::is_some)) {
            write!(out, "        normal3f[] normals = [").ok();
            let mut first_normal = true;
            for polygon in &part.polygons {
                for normal in polygon.normals.iter().flatten() {
                    if !first_normal {
                        write!(out, ", ").ok();
                    }
                    first_normal = false;
                    write!(out, "({}, {}, {})", usd_float(normal[0]), usd_float(normal[1]), usd_float(normal[2])).ok();
                }
            }
            writeln!(out, "] (").ok();
            writeln!(out, "            interpolation = \"faceVarying\"").ok();
            writeln!(out, "        )").ok();
        }
        writeln!(out, "        uniform token subdivisionScheme = \"none\"").ok();
        let double_sided = if document.materials()[part.material as usize].double_sided { 1 } else { 0 };
        writeln!(out, "        uniform bool doubleSided = {double_sided}").ok();
        writeln!(out, "        rel material:binding = </World/Looks/{material_name}>").ok();
        writeln!(out, "    }}").ok();
    }
    writeln!(out, "    def Scope \"Looks\"").ok();
    writeln!(out, "    {{").ok();
    for material_index in &scene.used_materials {
        let slot = &document.materials()[*material_index as usize];
        let name = &material_names[material_index];
        let base = slot.linear_base_color();
        let roughness = slot.roughness_factor.unwrap_or(0.5).clamp(0.04, 1.0);
        let metallic = slot.metallic_factor.unwrap_or(0.0).clamp(0.0, 1.0);
        let opacity = base[3].clamp(0.0, 1.0);
        writeln!(out, "        def Material \"{name}\"").ok();
        writeln!(out, "        {{").ok();
        writeln!(out, "            token outputs:surface.connect = </World/Looks/{name}/PreviewSurface.outputs:surface>").ok();
        writeln!(out, "            def Shader \"PreviewSurface\"").ok();
        writeln!(out, "            {{").ok();
        writeln!(out, "                uniform token info:id = \"UsdPreviewSurface\"").ok();
        writeln!(
            out,
            "                color3f inputs:diffuseColor = ({}, {}, {})",
            usd_float(base[0].clamp(0.0, 1.0)),
            usd_float(base[1].clamp(0.0, 1.0)),
            usd_float(base[2].clamp(0.0, 1.0))
        )
        .ok();
        writeln!(out, "                float inputs:roughness = {}", usd_float(roughness)).ok();
        writeln!(out, "                float inputs:metallic = {}", usd_float(metallic)).ok();
        writeln!(out, "                float inputs:opacity = {}", usd_float(opacity)).ok();
        if slot.alpha_mode == MaterialAlphaMode::Mask {
            writeln!(out, "                float inputs:opacityThreshold = {}", usd_float(slot.alpha_cutoff.clamp(0.0, 1.0))).ok();
        }
        if let Some(emission) = slot.emission {
            let strength = emission.strength.max(0.0);
            writeln!(
                out,
                "                color3f inputs:emissiveColor = ({}, {}, {})",
                usd_float(emission.color[0] * strength),
                usd_float(emission.color[1] * strength),
                usd_float(emission.color[2] * strength)
            )
            .ok();
        }
        if let Some(texture_index) = slot.texture
            && let Some(path) = texture_paths.get(&texture_index)
        {
            writeln!(out, "                asset inputs:file = @{path}@").ok();
        }
        writeln!(out, "                token outputs:surface").ok();
        writeln!(out, "            }}").ok();
        writeln!(out, "        }}").ok();
    }
    writeln!(out, "    }}").ok();
    writeln!(out, "}}").ok();
    Ok((out.into_bytes(), resources))
}

/// Exports the visible scene of a resident document in one static format.
pub fn export_static_document(document: &MeshDocument, format: StaticExportFormat) -> Result<StaticExport, Error> {
    let scene = build_scene(document)?;
    let referenced_texture_used = scene.parts.iter().any(|part| document.materials()[part.material as usize].texture.is_some());
    let mut losses = gather_losses(document, format, &scene, referenced_texture_used);
    let (bytes, resources) = match format {
        StaticExportFormat::Stl => {
            let (bytes, skipped) = write_stl(&scene)?;
            if skipped > 0 {
                losses.push(StaticExportLoss {
                    code: "degenerate-triangles-omitted".to_owned(),
                    target: "geometry".to_owned(),
                    detail: format!("{skipped} zero-area triangle(s) omitted because STL facets require a non-zero unit normal"),
                });
            }
            (bytes, BTreeMap::new())
        }
        StaticExportFormat::Ply => (write_ply(&scene, document)?, BTreeMap::new()),
        StaticExportFormat::Off => (write_off(&scene, document)?, BTreeMap::new()),
        StaticExportFormat::Obj => write_obj(&scene, document)?,
        StaticExportFormat::Dae => write_dae(&scene, document)?,
        StaticExportFormat::Gltf => write_gltf(&scene, document)?,
        StaticExportFormat::ThreeMf => (write_threemf(&scene, document)?, BTreeMap::new()),
        StaticExportFormat::X3d => write_x3d(&scene, document)?,
        StaticExportFormat::Usda => write_usda(&scene, document)?,
        StaticExportFormat::Usdz => {
            let (usda, resources) = write_usda(&scene, document)?;
            let mut writer = data_binary_zip::ZipWriter::new();
            writer.push(data_binary_zip::ZipEntry::stored("model.usda", usda));
            for (path, data) in resources {
                writer.push(data_binary_zip::ZipEntry::stored(path, data));
            }
            let bytes = writer
                .into_bytes()
                .map_err(|error| Error::invalid_input(format!("usdz: {error}")))?;
            (bytes, BTreeMap::new())
        }
    };
    Ok(StaticExport { format, bytes, resources, losses })
}

/// Exports the visible scene as one static format; text decodes at the boundary.
pub fn export_static_typed(text: &str, format: StaticExportFormat) -> Result<StaticExport, Error> {
    let document = decode_document(text)?;
    export_static_document(&document, format)
}