//! PMX static import: project the Boost neutral PMX scene onto an editable
//! Open3D document.
//!
//! The Boost `data-binary-pmx` reader owns the container layout, bounds,
//! index checks, source mapping and loss report. This module only maps its
//! records onto the neutral mesh document: one definition, one placement,
//! one material slot per source material and embedded textures. Source
//! values the current shading surface cannot represent are kept in the PMX
//! report and listed as unexecuted; they are never folded into a fixed mask
//! threshold. Parent hierarchy, linear skin and vertex morphs project into
//! the shared evaluator. Additional PMX constraints and physics are reported.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use data_binary_pmx::{
    BoneRecord, BoneTail, BuildMode, DeformType, DisplayFrameRecord, ImageFormat, JointRecord, MaterialRecord, MemoryResolver,
    MorphRecord, MorphType, ResourceResolver, RigidBodyRecord, SphereMode, ToonMode, normalize_uri,
};
use geometry::{Vec3, add3, dot3, length3, sub3, normalize3};
use media_skeletal_animation::JointRecord as RigJoint;
use media_types::Error;
use media_mesh::{CornerNormal, CornerUv, DefinitionId, Influence, MaterialAlphaMode, Mesh, MeshDocument, Morph, SphereBlend, TextureUsage, ToonLayers, VertexId, VertexOffset, WeightedVertex};

/// Filesystem-backed PMX resource resolver: every file under the source asset
/// directory is keyed by its normalized package-relative URI. Path traversal
/// and absolute shapes are rejected by the shared URI normalizer; basename
/// ambiguity is refused by the shared disambiguation instead of guessing.
struct FsResolver {
    entries: BTreeMap<String, Vec<u8>>,
    keys: Vec<String>,
}

fn walk_fs_resolver(dir: &Path, root: &Path, entries: &mut BTreeMap<String, Vec<u8>>, keys: &mut Vec<String>) -> Result<(), Error> {
    for entry in std::fs::read_dir(dir).map_err(|error| Error::invalid_input(format!("pmx: cannot read `{}`: {error}", dir.display())))? {
        let entry = entry.map_err(|error| Error::invalid_input(format!("pmx: cannot read directory entry: {error}")))?;
        let path = entry.path();
        if path.is_dir() {
            walk_fs_resolver(&path, root, entries, keys)?;
            continue;
        }
        let relative = path.strip_prefix(root).map_err(|error| Error::invalid_input(format!("pmx: resource path escapes the asset directory: {error}")))?;
        let uri = normalize_uri(&relative.to_string_lossy()).map_err(pmx_error)?;
        let bytes = std::fs::read(&path).map_err(|error| Error::invalid_input(format!("pmx: cannot read `{}`: {error}", path.display())))?;
        if entries.insert(uri.clone(), bytes).is_some() {
            return Err(Error::invalid_input(format!("pmx: duplicate normalized resource `{uri}`")));
        }
        keys.push(uri);
    }
    Ok(())
}

fn fs_resolver(root: &Path) -> Result<FsResolver, Error> {
    let mut entries = BTreeMap::new();
    let mut keys = Vec::new();
    walk_fs_resolver(root, root, &mut entries, &mut keys)?;
    Ok(FsResolver { entries, keys })
}

impl ResourceResolver for FsResolver {
    fn resolve<'a>(&'a self, normalized_uri: &str) -> Option<&'a [u8]> {
        self.entries.get(normalized_uri).map(Vec::as_slice)
    }

    fn normalized_keys(&self) -> &[String] {
        &self.keys
    }
}

/// Stable source-index mapping carried through save/re-open.
#[derive(Clone, Debug, PartialEq, Eq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct PmxSourceMapping {
    /// Original PMX vertex index per document vertex, in document order.
    pub vertices: Vec<u32>,
    /// Original PMX material index per document material.
    pub materials: Vec<u32>,
    /// Original PMX face index per document face.
    pub faces: Vec<u32>,
    /// Original PMX texture index per document texture.
    pub textures: Vec<u32>,
}

/// One attributed PMX loss or unevaluated shortfall, kept structured instead of
/// being flattened into a bare string.
#[derive(Clone, Debug, PartialEq, Eq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct PmxLossEntry {
    /// Stable machine-readable code.
    pub code: String,
    /// Human-readable description.
    pub message: String,
    /// Source segment the entry lives in, if any.
    pub segment: Option<String>,
    /// Resource URI the entry is attached to, if any.
    pub resource_uri: Option<String>,
    /// Whether this is a recoverable soft shortfall.
    pub soft: bool,
}

/// A section present in the PMX but not evaluated in this static stage.
#[derive(Clone, Debug, PartialEq, Eq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct PmxUnevaluated {
    /// Section name (`bone`, `morph`, `rigid_body`).
    pub name: String,
    /// Declared record count from the PMX.
    pub declared_count: i64,
    /// Why the section is unevaluated in this stage.
    pub reason: String,
}

/// Retained source values for one PMX material. Fields without a current
/// shading slot are kept here for audit; no uniform fallback threshold is
/// applied to them.
#[derive(Clone, Debug, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct PmxMaterialSummary {
    /// Original PMX material index.
    pub source_index: u32,
    /// Local-language material name.
    pub name_local: String,
    /// Universal-language material name.
    pub name_universal: String,
    /// Diffuse colour, RGBA.
    pub diffuse: [f32; 4],
    /// Specular colour.
    pub specular: [f32; 3],
    /// Specular strength.
    pub specular_power: f32,
    /// Ambient colour.
    pub ambient: [f32; 3],
    /// Raw drawing-flag byte, retained as stored.
    pub flags: u8,
    /// Derived double-sided flag.
    pub double_sided: bool,
    /// Outline colour, RGBA.
    pub edge_color: [f32; 4],
    /// Outline width.
    pub edge_size: f32,
    /// Main texture index, `-1` when absent.
    pub main_texture: i64,
    /// Sphere texture index, `-1` when absent.
    pub sphere_texture: i64,
    /// Sphere blend mode label.
    pub sphere_mode: String,
    /// Toon reference mode label.
    pub toon_mode: String,
    /// Independent toon texture index, `-1` when shared or absent.
    pub toon_texture: i64,
    /// Shared toon table index when shared, otherwise `-1`.
    pub shared_toon: i64,
    /// Material memo string.
    pub comment: String,
    /// Number of face indices in this material's range.
    pub face_count: i32,
}

/// A referenced texture and its resolution status.
#[derive(Clone, Debug, PartialEq, Eq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct PmxTextureSummary {
    /// Original PMX texture index.
    pub source_index: u32,
    /// Path exactly as stored in the PMX.
    pub stored_path: String,
    /// Normalized package-relative URI used for resolution.
    pub normalized_uri: String,
    /// Detected image container label.
    pub format: String,
    /// Whether the resource bytes were resolved.
    pub resolved: bool,
}

/// Retained source facts for one PMX bone. The skeleton is projected onto the
/// editable document as unevaluated; this summary audits the retained record
/// only and does not imply a bound skeleton, wardrobe or morph controller.
#[derive(Clone, Debug, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct PmxBoneSummary {
    /// Original PMX bone index.
    pub source_index: u32,
    /// Local-language bone name.
    pub name_local: String,
    /// Universal-language bone name.
    pub name_universal: String,
    /// Parent bone index, `-1` for a root.
    pub parent: i64,
    /// Bone display layer.
    pub layer: i32,
    /// Whether the record carries an IK chain.
    pub has_ik: bool,
    /// Whether the record inherits rotation/translation from another bone.
    pub has_inherit: bool,
}

/// Retained source facts for one PMX morph entry list.
#[derive(Clone, Debug, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct PmxMorphSummary {
    /// Original PMX morph index.
    pub source_index: u32,
    /// Local-language morph name.
    pub name_local: String,
    /// Morph kind label (group/vertex/bone/uv/material/flip/impulse).
    pub kind: String,
    /// Number of retained entries in the morph.
    pub entry_count: usize,
}

/// Retained source facts for one PMX rigid body.
#[derive(Clone, Debug, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct PmxRigidSummary {
    /// Original PMX rigid body index.
    pub source_index: u32,
    /// Local-language rigid name.
    pub name_local: String,
    /// Collision shape label.
    pub shape: String,
    /// Mass; non-negative.
    pub mass: f32,
    /// Follow mode label.
    pub follow: String,
}

/// Retained source facts for one PMX joint.
#[derive(Clone, Debug, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct PmxJointSummary {
    /// Original PMX joint index.
    pub source_index: u32,
    /// Local-language joint name.
    pub name_local: String,
    /// Rigid body the joint attaches on the A side.
    pub rigid_a: i64,
    /// Rigid body the joint attaches on the B side.
    pub rigid_b: i64,
    /// Joint type label.
    pub joint_type: String,
}

/// Retained source facts for one PMX display frame.
#[derive(Clone, Debug, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct PmxFrameSummary {
    /// Original PMX display frame index.
    pub source_index: u32,
    /// Local-language frame name.
    pub name_local: String,
    /// Number of bone/morph references in the frame.
    pub entry_count: usize,
}

/// Structured PMX import report, attached to a document imported from PMX.
#[derive(Clone, Debug, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct PmxImportReport {
    /// Whether the document is complete versus a soft preview.
    pub complete: bool,
    /// Declared file version.
    pub version: f32,
    /// Whether this version is only partially evaluable.
    pub version_partial: bool,
    /// Recoverable shortfalls and missing optional resources.
    pub soft_entries: Vec<PmxLossEntry>,
    /// Fatal losses that blocked a complete document in strict mode.
    pub fatal_entries: Vec<PmxLossEntry>,
    /// Sections retained as source data but not evaluated.
    pub unevaluated: Vec<PmxUnevaluated>,
    /// Texture containers the shared decoders cannot decode yet.
    pub undecodable_formats: Vec<String>,
    /// Per-material retained source values.
    pub materials: Vec<PmxMaterialSummary>,
    /// Per-texture resolution status.
    pub textures: Vec<PmxTextureSummary>,
    /// Retained bone records (unevaluated skeleton).
    pub bones: Vec<PmxBoneSummary>,
    /// Retained morph records (unevaluated shape keys).
    pub morphs: Vec<PmxMorphSummary>,
    /// Retained rigid body records (unevaluated physics).
    pub rigid_bodies: Vec<PmxRigidSummary>,
    /// Retained joint records (unevaluated physics).
    pub joints: Vec<PmxJointSummary>,
    /// Retained display frame records.
    pub display_frames: Vec<PmxFrameSummary>,
    /// Declared PMX 2.1 soft-body record count.
    pub soft_body_count: i32,
    /// Whether the soft-body table was absent or retained but unevaluated.
    pub soft_body_state: String,
    /// Stable source-index mapping.
    pub mapping: PmxSourceMapping,
}

fn pmx_error(error: data_binary_pmx::PmxError) -> Error {
    error.into_media_error()
}

fn color_hex(rgba: [f32; 4]) -> String {
    let channel = |value: f32| -> u8 {
        let value = if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 };
        let srgb = if value <= 0.003_130_8 { 12.92 * value } else { 1.055 * value.powf(1.0 / 2.4) - 0.055 };
        (srgb.clamp(0.0, 1.0) * 255.0).round() as u8
    };
    let [r, g, b, a] = rgba;
    let alpha = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
    if alpha >= 255 {
        format!("#{:02x}{:02x}{:02x}", channel(r), channel(g), channel(b))
    } else {
        format!("#{:02x}{:02x}{:02x}{:02x}", channel(r), channel(g), channel(b), alpha)
    }
}

fn loss_entry(entry: &data_binary_pmx::LossEntry) -> PmxLossEntry {
    PmxLossEntry {
        code: entry.code.clone(),
        message: entry.message.clone(),
        segment: entry.segment.clone(),
        resource_uri: entry.resource_uri.clone(),
        soft: entry.soft,
    }
}

fn loss_entry_line(entry: &data_binary_pmx::LossEntry) -> String {
    let context = match (&entry.segment, &entry.resource_uri) {
        (Some(segment), Some(uri)) => format!("segment {segment}, resource {uri}"),
        (Some(segment), None) => format!("segment {segment}"),
        (None, Some(uri)) => format!("resource {uri}"),
        (None, None) => String::new(),
    };
    if context.is_empty() {
        format!("[{}] {}", entry.code, entry.message)
    } else {
        format!("[{}] {} ({context})", entry.code, entry.message)
    }
}

/// Imports PMX bytes into a fresh editable document.
///
/// `resources` maps normalized package-relative URIs to texture bytes. When
/// `root` is present, sibling files under that directory are resolved through a
/// filesystem resolver instead. When `strict` is true any soft or hard
/// shortfall rejects the import; otherwise a read-only preview is produced
/// with its losses listed.
///
/// # Errors
/// A malformed container, an out-of-range index, an unresolved required
/// resource, a cancellation, a budget limit or a strict-mode rejection is
/// mapped to the shared `media-types` error with segment, source index and
/// URI context preserved.
pub fn import_pmx_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    root: Option<&Path>,
) -> Result<(MeshDocument, media_mesh::ImportReport, PmxImportReport), Error> {
    let memory: MemoryResolver;
    let filesystem: FsResolver;
    let resolver: &dyn ResourceResolver = match root {
        Some(root) => {
            filesystem = fs_resolver(root)?;
            &filesystem
        }
        None => {
            memory = MemoryResolver::from_map(resources.clone()).map_err(pmx_error)?;
            &memory
        }
    };
    let mode = if strict { BuildMode::Strict } else { BuildMode::SoftPreview };
    let imported = data_binary_pmx::import_pmx(bytes, resolver, mode).map_err(pmx_error)?;

    let mut mesh = Mesh::new();
    let vertex_ids: Vec<media_mesh::VertexId> = imported
        .vertices
        .iter()
        .map(|vertex| mesh.add_vertex([vertex.position[0], vertex.position[1], -vertex.position[2]]))
        .collect();

    let mut uv_samples: Vec<CornerUv> = Vec::new();
    let mut normal_samples: Vec<CornerNormal> = Vec::new();
    let mut live_faces: Vec<(media_mesh::FaceId, i64)> = Vec::with_capacity(imported.faces.len());

    let mut source_faces = Vec::with_capacity(imported.faces.len());
    for face in &imported.faces {
        if face.degenerate && !strict {
            continue;
        }
        source_faces.push(face.source_index);
        let mut corners = [0u32; 3];
        let mut loop_ids = Vec::with_capacity(3);
        for (slot, &corner) in [face.corners[0], face.corners[2], face.corners[1]].iter().enumerate() {
            let Some(vertex) = vertex_ids.get(corner as usize) else {
                return Err(Error::invalid_input(format!("pmx: face {} references missing vertex {corner}", face.source_index)));
            };
            corners[slot] = corner;
            loop_ids.push(*vertex);
        }
        let face_id = mesh
            .add_face(&loop_ids)
            .map_err(|error| Error::invalid_input(format!("pmx: face {}: {}", face.source_index, error.message)))?;
        for (corner, vertex_index) in corners.iter().enumerate() {
            let Some(vertex) = imported.vertices.get(*vertex_index as usize) else { continue };
            uv_samples.push(CornerUv { face: face_id, corner: corner as u32, uv: [vertex.uv[0], 1.0 - vertex.uv[1]] });
            if vertex.normal.iter().all(|value| value.is_finite()) && vertex.normal.iter().map(|v| v * v).sum::<f32>() > 1e-12 {
                normal_samples.push(CornerNormal { face: face_id, corner: corner as u32, normal: [vertex.normal[0], vertex.normal[1], -vertex.normal[2]] });
            }
        }
        live_faces.push((face_id, face.material));
    }

    if live_faces.is_empty() {
        return Err(Error::invalid_input("pmx: the file has no live triangle faces"));
    }

    if !uv_samples.is_empty() {
        mesh.set_corner_uvs(&uv_samples)?;
    }
    if !normal_samples.is_empty() {
        mesh.set_corner_normals(&normal_samples)?;
    }

    let mut document = MeshDocument::new();

    // Keep original PNGs; package other decoded pixels in the document's PNG
    // storage format without changing their material role or UVs.
    let mut texture_warnings: Vec<String> = Vec::new();
    let mut texture_slots: Vec<Option<u16>> = Vec::with_capacity(imported.textures.len());
    let mut has_alpha: Vec<Option<bool>> = Vec::with_capacity(imported.textures.len());
    for texture in &imported.textures {
        has_alpha.push(texture.pixels.as_ref().map(|pixels| pixels.rgba.chunks_exact(4).any(|pixel| pixel[3] != 255)));
        let png = if let Some(pixels) = &texture.pixels {
            if texture.format == ImageFormat::Png {
                resolver.resolve(&texture.normalized_uri).map(<[u8]>::to_vec)
            } else {
                Some(data_binary_png::encode_png(pixels.width, pixels.height, &pixels.rgba)
                    .map_err(|error| Error::invalid_input(format!("pmx: texture {}: {error}", texture.normalized_uri)))?)
            }
        } else {
            None
        };
        let slot = if let Some(png) = png {
            let name = if texture.stored_path.is_empty() { &texture.normalized_uri } else { &texture.stored_path };
            let existing = document.textures().iter().position(|value| value.media_type == "image/png" && value.bytes == png);
            if let Some(existing) = existing {
                Some(existing as u16)
            } else {
                let unique = format!("pmx:{}:{name}", texture.source_index);
                Some(document.add_texture(&unique, "image/png", png)?)
            }
        } else {
            if texture.resolved {
                texture_warnings.push(format!("[pmx.texture.not-applied] {} ({})", texture.normalized_uri, texture.format.as_str()));
            }
            None
        };
        texture_slots.push(slot);
    }

    let mut material_slots: Vec<u16> = Vec::with_capacity(imported.materials.len());
    let mut material_summaries: Vec<PmxMaterialSummary> = Vec::with_capacity(imported.materials.len());
    let mut retained = BTreeSet::new();
    let mut projected = BTreeSet::new();
    for material in &imported.materials {
        let name = material.name_local.trim();
        let name = if name.is_empty() { material.name_universal.trim() } else { name };
        let name = if name.is_empty() { "material" } else { name };
        let unique;
        let name = if document.materials().iter().any(|m| m.name == name) {
            unique = format!("pmx:{}:{name}", material.source_index);
            &unique
        } else { name };
        let slot = document.add_material(name, &color_hex(material.diffuse))?;
        document.set_material_base_factor(slot, Some(material.diffuse))?;
        let translucent_map = has_alpha.get(material.main_texture as usize).copied().flatten() == Some(true);
        let alpha_mode = if material.diffuse[3] < 1.0 || translucent_map { MaterialAlphaMode::Blend } else { MaterialAlphaMode::Opaque };
        document.set_material_surface(slot, alpha_mode, 0.5, material.double_sided)?;
        if material.main_texture >= 0 {
            if let Some(Some(texture_slot)) = texture_slots.get(material.main_texture as usize) {
                document.assign_texture_usage(slot, Some(*texture_slot), TextureUsage::Base)?;
            }
        }
        let mut layer = |index: i64, code: &'static str, supported: bool| {
            let source = imported.textures.get(index as usize)?;
            let binding = if supported && has_alpha.get(index as usize) == Some(&Some(false)) {
                texture_slots.get(index as usize).copied().flatten()
            } else { None };
            let key = (code, source.normalized_uri.clone());
            if binding.is_some() {
                projected.insert(key);
            } else {
                retained.insert(key);
            }
            binding
        };
        let sphere_mode = match material.sphere_mode {
            SphereMode::Multiply => Some(SphereBlend::Multiply),
            SphereMode::Additive => Some(SphereBlend::Add),
            _ => None,
        };
        let sphere = layer(material.sphere_texture, "pmx.material.sphere-retained", sphere_mode.is_some()).zip(sphere_mode);
        let ramp = layer(material.toon_texture, "pmx.material.toon-independent-retained", material.toon_mode == ToonMode::Independent);
        document.set_material_toon_layers(slot, ToonLayers { ramp, sphere })?;
        if sphere.is_some() || ramp.is_some() {
            texture_warnings.push(format!("[pmx.material.toon-preview] {name}: rendered source colour layers in CPU Toon; MMD lighting and shadows are not replicated"));
        }
        material_slots.push(slot);
        material_summaries.push(material_summary(material));
    }

    for (face_id, material_index) in &live_faces {
        if let Some(slot) = material_slots.get(*material_index as usize) {
            mesh.set_material(*face_id, *slot)?;
        }
    }

    let model_name = imported.info.name_local.trim();
    let model_name = if model_name.is_empty() { imported.info.name_universal.trim() } else { model_name };
    let model_name = if model_name.is_empty() { "pmx-import" } else { model_name };
    let definition = document.add_definition(model_name, mesh)?;
    document.add_object(model_name, definition, geometry::Affine3::IDENTITY)?;

    let mut warnings = texture_warnings;
    let (rigged, vertex_morphs) = project_performance(&mut document, definition, &imported.bones, &imported.vertices,
        &vertex_ids, &imported.morphs, strict, &mut warnings)?;
    let has_extra_bones = imported.bones.iter().any(has_extra_bone_features);
    let mut losses = imported.losses.clone();
    losses.soft_entries.retain(|entry| entry.resource_uri.as_ref().is_none_or(|uri| {
        let key = (entry.code.as_str(), uri.clone());
        !projected.contains(&key) || retained.contains(&key)
    }));
    losses.unevaluated.retain(|section|
        (section.name != "bone" || !rigged || has_extra_bones)
        && (section.name != "morph" || vertex_morphs != imported.morphs.len() || vertex_morphs == 0));
    if rigged && has_extra_bones {
        if let Some(section) = losses.unevaluated.iter_mut().find(|section| section.name == "bone") {
            section.declared_count = imported.bones.iter().filter(|bone| has_extra_bone_features(bone)).count() as i64;
            section.reason = "parent hierarchy and linear weights were applied; PMX constraints and local axes were not".into();
        }
    }
    if vertex_morphs > 0 {
        if let Some(section) = losses.unevaluated.iter_mut().find(|section| section.name == "morph") {
            section.declared_count = (imported.morphs.len() - vertex_morphs) as i64;
            section.reason = "vertex shape keys were applied; remaining PMX morph records lack an editable projection".into();
        }
    }
    warnings.extend(collect_warnings(&losses));
    if live_faces.len() != imported.faces.len() {
        warnings.push(format!("pmx: skipped {} degenerate faces; mapping contains live source indices", imported.faces.len() - live_faces.len()));
    }
    let report = media_mesh::ImportReport {
        definitions: document.definitions().len(),
        objects: document.objects().len(),
        materials: document.materials().len(),
        vertices: vertex_ids.len(),
        faces: live_faces.len(),
        uv_corners: uv_samples.len(),
        joints: document.skeleton().map_or(0, |skeleton| skeleton.len()),
        textures: document.textures().len(),
        animations: 0,
        warnings,
    };

    let pmx_report = PmxImportReport {
        complete: imported.complete,
        version: imported.header.version,
        version_partial: imported.header.version_partial,
        soft_entries: losses.soft_entries.iter().map(loss_entry).collect(),
        fatal_entries: imported.losses.fatal_entries.iter().map(loss_entry).collect(),
        unevaluated: losses
            .unevaluated
            .iter()
            .map(|section| PmxUnevaluated { name: section.name.clone(), declared_count: section.declared_count, reason: section.reason.clone() })
            .collect(),
        undecodable_formats: imported.losses.undecodable_formats.clone(),
        materials: material_summaries,
        textures: imported
            .textures
            .iter()
            .map(|texture| PmxTextureSummary {
                source_index: texture.source_index,
                stored_path: texture.stored_path.clone(),
                normalized_uri: texture.normalized_uri.clone(),
                format: texture.format.as_str().to_owned(),
                resolved: texture.resolved,
            })
            .collect(),
        bones: imported.bones.iter().map(bone_summary).collect(),
        morphs: imported.morphs.iter().map(morph_summary).collect(),
        rigid_bodies: imported.rigid_bodies.iter().map(rigid_summary).collect(),
        joints: imported.joints.iter().map(joint_summary).collect(),
        display_frames: imported.display_frames.iter().map(frame_summary).collect(),
        soft_body_count: imported.soft_body_count,
        soft_body_state: format!("{:?}", imported.soft_body_state),
        mapping: PmxSourceMapping {
            vertices: imported.mapping.vertices.clone(),
            materials: imported.mapping.materials.clone(),
            faces: source_faces,
            textures: imported.mapping.textures.clone(),
        },
    };

    Ok((document, report, pmx_report))
}

fn project_vector([x, y, z]: Vec3) -> Vec3 { [x, y, -z] }

fn has_extra_bone_features(bone: &BoneRecord) -> bool {
    bone.ik.is_some() || bone.inherit.is_some() || bone.external_parent.is_some() || bone.fixed_axis.is_some() || bone.local_coord.is_some()
}

fn source_name(local: &str, universal: &str, kind: &str, index: u32, used: &mut std::collections::BTreeSet<String>) -> String {
    let base = match (local.trim(), universal.trim()) { ("", "") => format!("{kind}-{index}"), ("", value) | (value, _) => value.to_owned() };
    let mut name = base.clone();
    for suffix in 0.. {
        if used.insert(name.clone()) { return name; }
        name = format!("{base} [PMX {index}:{suffix}]");
    }
    unreachable!()
}

fn project_performance(
    document: &mut MeshDocument, definition: DefinitionId, bones: &[BoneRecord], vertices: &[data_binary_pmx::VertexRecord],
    vertex_ids: &[VertexId], morphs: &[MorphRecord], strict: bool, warnings: &mut Vec<String>,
) -> Result<(bool, usize), Error> {
    // Parent order is independent of PMX's deformation order. The latter is
    // only relevant when evaluating constraints, which are reported separately.
    let mut children = vec![Vec::new(); bones.len()];
    let mut order = Vec::with_capacity(bones.len());
    for (index, bone) in bones.iter().enumerate() {
        if bone.parent == -1 { order.push(index); }
        else if let Some(bucket) = children.get_mut(bone.parent as usize) { bucket.push(index); }
        else { return Err(Error::invalid_input("pmx: bone parent is out of range")); }
    }
    let mut cursor = 0;
    while cursor < order.len() { order.extend(&children[order[cursor]]); cursor += 1; }
    if order.len() != bones.len() { return Err(Error::invalid_input("pmx: cyclic bone hierarchy")); }
    let mut used_names = Default::default();
    let names: Vec<_> = bones.iter().map(|b| source_name(&b.name_local, &b.name_universal, "bone", b.source_index, &mut used_names)).collect();
    let mut remap = vec![0; bones.len()];
    let mut joints = Vec::with_capacity(bones.len());
    for &index in &order {
        let bone = &bones[index];
        let head = project_vector(bone.position);
        let tail = match bone.tail {
            BoneTail::Indexed(other) => bones.get(other as usize).map(|b| project_vector(b.position)),
            BoneTail::Offset(offset) => Some(add3(head, project_vector(offset))),
        }.filter(|tail| length3(sub3(*tail, head)) > 1e-5).unwrap_or_else(|| add3(head, [0.0, 1.0, 0.0]));
        let axis = normalize3(sub3(tail, head)).ok_or_else(|| Error::invalid_input("pmx: bone has invalid axis"))?;
        let up = if dot3(axis, [0.0, 0.0, 1.0]).abs() < 0.99 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
        remap[index] = joints.len() as u32;
        joints.push(RigJoint { name: names[index].clone(), parent: names.get(bone.parent as usize).cloned(), head, tail, up, role: Default::default(), hinge: None });
    }
    let mut rigged = false;
    if !joints.is_empty() {
        document.set_skeleton(&joints)?;
        let unsupported = vertices.iter().filter(|v| !data_binary_pmx::skin_evaluable(v.deform.deform_type)).count();
        if unsupported > 0 {
            let message = format!("[pmx.skin.unsupported] {unsupported} vertices use SDEF/QDEF; mesh was left unbound");
            if strict { return Err(Error::unsupported(message)); }
            warnings.push(message);
        } else {
            let weights: Result<Vec<_>, Error> = vertices.iter().zip(vertex_ids).map(|(v, &vertex)| {
                let deform = &v.deform;
                let slots = match deform.deform_type {
                    DeformType::Bdef1 => vec![1.0],
                    DeformType::Bdef2 => vec![deform.weights[0], 1.0 - deform.weights[0]],
                    DeformType::Bdef4 => deform.weights.clone(),
                    _ => unreachable!("nonlinear vertices were excluded"),
                };
                let mut merged = BTreeMap::new();
                for (&bone, weight) in deform.bones.iter().zip(slots) {
                    if weight == 0.0 { continue; }
                    if !weight.is_finite() || weight < 0.0 || weight > 1.0 { return Err(Error::invalid_input(format!("pmx: invalid weight on vertex {}", v.source_index))); }
                    let joint = *remap.get(bone as usize).ok_or_else(|| Error::invalid_input(format!("pmx: missing weighted bone at vertex {}", v.source_index)))?;
                    *merged.entry(joint).or_insert(0.0) += weight;
                }
                Ok(WeightedVertex { vertex, influences: merged.into_iter().map(|(joint, weight)| Influence { joint, weight }).collect() })
            }).collect();
            match weights.and_then(|weights| document.set_weights(definition, weights)) {
                Ok(()) => rigged = true,
                Err(error) if strict => return Err(error),
                Err(error) => warnings.push(format!("[pmx.skin.unbound] {}", error.message)),
            }
        }
        let count = bones.iter().filter(|bone| has_extra_bone_features(bone)).count();
        if count > 0 { warnings.push(format!("[pmx.bone.constraints-not-applied] {count} bones have unsupported constraints or local axes")); }
    }
    let mut count = 0;
    let mut names = Default::default();
    for morph in morphs.iter().filter(|m| m.kind == MorphType::Vertex) {
        let mut by_vertex = BTreeMap::new();
        for (index, offset) in morph.vertex_entries() {
            let vertex = *vertex_ids.get(index as usize).ok_or_else(|| Error::invalid_input(format!("pmx: invalid vertex in morph {}", morph.source_index)))?;
            let current = by_vertex.entry(vertex).or_insert([0.0; 3]);
            *current = add3(*current, project_vector(offset));
        }
        if by_vertex.is_empty() { continue; }
        let name = source_name(&morph.name_local, &morph.name_universal, "morph", morph.source_index, &mut names);
        document.add_morph(definition, Morph { normal_offsets: Vec::new(), name, weight: 0.0, offsets: by_vertex.into_iter().map(|(vertex, offset)| VertexOffset { vertex, offset }).collect() })?;
        count += 1;
    }
    if count != morphs.len() { warnings.push(format!("[pmx.morph.not-applied] {} morphs lack an editable projection", morphs.len() - count)); }
    Ok((rigged, count))
}

fn material_summary(material: &MaterialRecord) -> PmxMaterialSummary {
    PmxMaterialSummary {
        source_index: material.source_index,
        name_local: material.name_local.clone(),
        name_universal: material.name_universal.clone(),
        diffuse: material.diffuse,
        specular: material.specular,
        specular_power: material.specular_power,
        ambient: material.ambient,
        flags: material.flags,
        double_sided: material.double_sided,
        edge_color: material.edge_color,
        edge_size: material.edge_size,
        main_texture: material.main_texture,
        sphere_texture: material.sphere_texture,
        sphere_mode: format!("{:?}", material.sphere_mode),
        toon_mode: format!("{:?}", material.toon_mode),
        toon_texture: material.toon_texture,
        shared_toon: material.shared_toon,
        comment: material.comment.clone(),
        face_count: material.face_count,
    }
}

fn bone_summary(bone: &BoneRecord) -> PmxBoneSummary {
    PmxBoneSummary {
        source_index: bone.source_index,
        name_local: bone.name_local.clone(),
        name_universal: bone.name_universal.clone(),
        parent: bone.parent,
        layer: bone.layer,
        has_ik: bone.ik.is_some(),
        has_inherit: bone.inherit.is_some(),
    }
}

fn morph_summary(morph: &MorphRecord) -> PmxMorphSummary {
    PmxMorphSummary {
        source_index: morph.source_index,
        name_local: morph.name_local.clone(),
        kind: format!("{:?}", morph.kind),
        entry_count: morph.entries.len(),
    }
}

fn rigid_summary(rigid: &RigidBodyRecord) -> PmxRigidSummary {
    PmxRigidSummary {
        source_index: rigid.source_index,
        name_local: rigid.name_local.clone(),
        shape: format!("{:?}", rigid.shape),
        mass: rigid.mass,
        follow: format!("{:?}", rigid.follow),
    }
}

fn joint_summary(joint: &JointRecord) -> PmxJointSummary {
    PmxJointSummary {
        source_index: joint.source_index,
        name_local: joint.name_local.clone(),
        rigid_a: joint.rigid_a,
        rigid_b: joint.rigid_b,
        joint_type: format!("{:?}", joint.joint_type),
    }
}

fn frame_summary(frame: &DisplayFrameRecord) -> PmxFrameSummary {
    PmxFrameSummary {
        source_index: frame.source_index,
        name_local: frame.name_local.clone(),
        entry_count: frame.entries.len(),
    }
}

fn collect_warnings(losses: &data_binary_pmx::model::LossReport) -> Vec<String> {
    let mut warnings: Vec<String> = Vec::new();
    for entry in &losses.soft_entries {
        warnings.push(loss_entry_line(entry));
    }
    for entry in &losses.fatal_entries {
        warnings.push(loss_entry_line(entry));
    }
    for section in &losses.unevaluated {
        warnings.push(format!("{}: {} record(s) not evaluated: {}", section.name, section.declared_count, section.reason));
    }
    for entry in &losses.undecodable_formats {
        warnings.push(format!("texture container `{entry}` is not decoded by the shared image stage"));
    }
    warnings
}
