//! Asset import and static export orchestration: OBJ, GLB, PMX and the loss report.
//!
//! The exchange domain only orchestrates Boost's data formats and the media
//! mappings; file selection belongs to the host. Stored clips reach the GLB
//! through the same animation evaluation every other surface reads.

#![deny(missing_docs)]

mod common;
mod ac3d;
mod amf;
mod ase;
mod blend;
mod b3d;
mod bvh;
mod capabilities;
mod collada;
mod companion;
mod dff;
mod directx;
mod dxf;
mod fbx;
mod fbx_motion;
mod fbx_skin;
mod irrlicht;
mod lwo;
mod max;
mod maya;
mod maya_anim;
mod maya_skin;
mod mdc;
mod md2;
mod md3;
mod md5mesh;
mod medit;
mod mdl;
mod ms3d;
mod nff;
mod off;
mod ogex;
mod ogre;
mod inventor;
mod pmd;
mod pov;
mod q2bsp;
mod q3bsp;
mod spatial;
mod ply;
mod pmx;
mod scene;
mod smd;
mod static_export;
mod static_util;
mod three_ds;
mod threemf;
mod unity;
mod usda;
mod usdz;
mod vox;
mod vtk;
mod web3d;
mod xgl;

use std::collections::BTreeMap;

use media_types::Error;
use open3d_document::decode_document;

use open3d_animation::clip::ClipDeclaration;

pub use capabilities::{CapabilityLevel, FormatCapability, format_capabilities, format_capability, format_capability_json};
pub use companion::{
    BindingConflictSummary, BindingSummary, CompanionBindingSummary, CompanionKind, CompanionLoss,
    CompanionReport, FirstPersonReport, MtoonReport, VrmReport, decode_texture, import_vmd,
    import_vmd_bound, import_vpd, import_vpd_bound, import_vrm_sidecar, VMD_DEFAULT_FRAMES_PER_SECOND,
};
pub use scene::{SceneFormat, SceneReport};
pub use static_export::{StaticExport, StaticExportFormat, StaticExportLoss, export_static_document, export_static_typed};
pub use companion::{prepare_vmd_clip, prepare_vpd_clip};
pub use fbx_motion::prepare_fbx_clip;
pub use bvh::{PreparedBvhMotion, prepare_bvh_clip_json, prepare_bvh_motion};
pub use maya_anim::{MayaSourceClipOptions, PreparedMayaSourceMotion, prepare_maya_source_clip_json, prepare_maya_source_motion};

/// Decodes the opaque native motion payload of a clip from a host command.
pub fn decode_fbx_motion(json: &str) -> Result<media_mesh::FbxMotion, Error> {
    serde_json::from_str(json).map_err(|error| Error::invalid_input(format!("fbx clip: {error}")))
}

/// Decodes a host-provided native VMD payload; the edit validates its tracks.
pub fn decode_vmd_motion(json: &str) -> Result<media_mesh::VmdMotion, Error> {
    serde_json::from_str(json).map_err(|error| Error::invalid_input(format!("vmd clip: {error}")))
}

/// Prepares a VRM Animation take and loss report for a target snapshot.
pub fn prepare_vrma_clip_json(target: &str, bytes: &[u8], name: &str, take: usize, strict: bool) -> Result<String, Error> {
    let doc = decode_document(target)?;
    let prepared = media_mesh::vrma::prepare_vrma(&doc, bytes, name, take, strict)?;
    serde_json::to_string(&prepared).map_err(|err| Error::invalid_input(format!("VRMA: {err}")))
}

/// Decodes a prepared time-based clip payload; the edit transaction validates its targets.
pub fn decode_timed_motion(json: &str) -> Result<media_mesh::TimedMotion, Error> {
    serde_json::from_str(json).map_err(|err| Error::invalid_input(format!("timed motion: {err}")))
}

/// Restores glTF morph target names from `extras.targetNames` after Boost's
/// static importer has materialized the deltas. Blender and other exporters
/// keep the only stable target identity in this extension; array order alone
/// is not a durable morph identity.
fn restore_gltf_morph_names(document: &mut media_mesh::MeshDocument, json: &serde_json::Value) -> Result<(), Error> {
    let Some(meshes) = json.get("meshes").and_then(serde_json::Value::as_array) else {
        return Ok(());
    };
    if meshes.is_empty() || document.definitions().is_empty() {
        return Ok(());
    }
    let nodes = json.get("nodes").and_then(serde_json::Value::as_array).cloned().unwrap_or_default();
    let scenes = json.get("scenes").and_then(serde_json::Value::as_array).cloned().unwrap_or_default();
    let scene_index = json.get("scene").and_then(serde_json::Value::as_u64).map(|value| value as usize);
    let roots: Vec<usize> = scene_index
        .and_then(|index| scenes.get(index))
        .or_else(|| scenes.first())
        .and_then(|scene| scene.get("nodes"))
        .and_then(serde_json::Value::as_array)
        .map(|items| items.iter().filter_map(serde_json::Value::as_u64).map(|value| value as usize).collect())
        .unwrap_or_else(|| {
            let mut has_parent = vec![false; nodes.len()];
            for node in &nodes {
                if let Some(children) = node.get("children").and_then(serde_json::Value::as_array) {
                    for child in children.iter().filter_map(serde_json::Value::as_u64) {
                        if let Some(slot) = has_parent.get_mut(child as usize) {
                            *slot = true;
                        }
                    }
                }
            }
            has_parent.iter().enumerate().filter_map(|(index, parent)| (!*parent).then_some(index)).collect()
        });
    let mut order = Vec::new();
    let mut visited_nodes = std::collections::HashSet::new();
    let mut pending: Vec<usize> = roots.into_iter().rev().collect();
    while let Some(node_index) = pending.pop() {
        if !visited_nodes.insert(node_index) {
            continue;
        }
        let Some(node) = nodes.get(node_index) else { continue };
        if let Some(mesh) = node.get("mesh").and_then(serde_json::Value::as_u64) {
            order.push(mesh as usize);
        }
        if let Some(children) = node.get("children").and_then(serde_json::Value::as_array) {
            for child in children.iter().rev().filter_map(serde_json::Value::as_u64) {
                pending.push(child as usize);
            }
        }
    }
    let mut used_names = std::collections::HashSet::new();
    let mut by_definition = std::collections::HashMap::new();
    for &mesh_index in &order {
        let Some(mesh) = meshes.get(mesh_index) else { continue };
        let base = mesh
            .get("name")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("mesh-{mesh_index}"));
        let name = if used_names.insert(base.clone()) {
            base
        } else {
            let alternate = format!("{base}-{mesh_index}");
            used_names.insert(alternate.clone());
            alternate
        };
        by_definition.entry(name).or_insert(mesh_index);
    }

    let definitions: Vec<(media_mesh::DefinitionId, String)> = document
        .definitions()
        .iter()
        .map(|definition| (definition.id, definition.name.clone()))
        .collect();
    for (definition, definition_name) in definitions {
        let mesh_index = by_definition
            .get(&definition_name)
            .copied()
            .or_else(|| document.definitions().iter().position(|candidate| candidate.id == definition))
            .and_then(|index| order.get(index).copied());
        let Some(mesh_index) = mesh_index else { continue };
        let Some(names) = meshes
            .get(mesh_index)
            .and_then(|mesh| mesh.get("extras"))
            .and_then(|extras| extras.get("targetNames"))
            .and_then(serde_json::Value::as_array)
        else {
            continue;
        };
        let existing: Vec<media_mesh::Morph> = document.morphs(definition).to_vec();
        if existing.is_empty() {
            continue;
        }
        for morph in &existing {
            document.remove_morph(definition, &morph.name)?;
        }
        let mut unique = std::collections::HashSet::new();
        for (index, mut morph) in existing.into_iter().enumerate() {
            let raw = names.get(index).and_then(serde_json::Value::as_str).map(str::trim).filter(|name| !name.is_empty());
            let mut name = raw.unwrap_or(&morph.name).to_owned();
            if !unique.insert(name.clone()) {
                let base = name.clone();
                let mut suffix = index;
                loop {
                    name = format!("{base}-{suffix}");
                    if unique.insert(name.clone()) {
                        break;
                    }
                    suffix += 1;
                }
            }
            morph.name = name;
            document.add_morph(definition, morph)?;
        }
    }
    Ok(())
}

/// Wire projection of a VMD model action bound to the target snapshot.
pub fn prepare_vmd_clip_json(target: &str, bytes: &[u8], name: &str) -> Result<String, Error> {
    let clip = prepare_vmd_clip(target, bytes, name)?;
    serde_json::to_string(&clip).map_err(|error| Error::invalid_input(format!("vmd clip: {error}")))
}

/// Host projection of a bound native FBX action in the clip wire format.
pub fn prepare_fbx_clip_json(target: &str, model: &[u8], action: &[u8], name: &str, stack: Option<&str>) -> Result<String, Error> {
    let clip = prepare_fbx_clip(target, model, action, name, stack)?;
    serde_json::to_string(&clip).map_err(|error| Error::invalid_input(format!("fbx clip: {error}")))
}

/// Host projection of a prepared VPD clip in the existing clip wire format.
pub fn prepare_vpd_clip_json(target: &str, bytes: &[u8], name: &str) -> Result<String, Error> {
    let clip = prepare_vpd_clip(target, bytes, name)?;
    serde_json::to_string(&clip).map_err(|error| Error::invalid_input(format!("vpd clip: {error}")))
}

/// Exchange formats an asset import accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetFormat {
    /// Wavefront OBJ text.
    Obj,
    /// Binary glTF container.
    Glb,
    /// PMX 2.0/2.1 static mesh container.
    Pmx,
    /// Standalone glTF 2.0 JSON with external buffers and images.
    Gltf,
    /// STL triangle mesh, binary or ASCII.
    Stl,
    /// Metasequoia MQO text document.
    Mqo,
    /// PMD 1.0 static mesh container.
    Pmd,
    /// FBX 7.x mesh and supported linear rig.
    Fbx,
    /// VRM 1.0/0.x avatar over a glTF carrier.
    Vrm,
    /// VMD companion motion data.
    Vmd,
    /// VPD companion pose data.
    Vpd,
    /// Blender `.blend` binary scene.
    Blend,
    /// Maya ASCII `.ma` scene.
    MayaAscii,
    /// Maya binary `.mb` scene, diagnostic only.
    MayaBinary,
    /// Unity package archive.
    UnityPackage,
    /// 3ds Max OLE2 compound document, diagnostic only.
    Max,
    /// Cinema 4D binary candidate, diagnostic only.
    C4d,
    /// COLLADA `.dae` XML scene, static, linear-blend skin and morph import.
    Collada,
    /// Stanford PLY polygon mesh, ASCII or binary little/big endian.
    Ply,
    /// Autodesk 3DS binary scene, static meshes and basic materials.
    ThreeDs,
    /// 3MF manufacturing package, XML core model with ZIP-part textures.
    ThreeMf,
    /// X3D XML scene graph, static meshes and materials.
    X3d,
    /// VRML97 text scene graph, static meshes and materials.
    Vrml,
    /// Geomview OFF polygon mesh, ASCII with common colour/normal/UV variants.
    Off,
    /// AC3D text scene with hierarchical groups, materials and textures.
    Ac3d,
    /// Additive Manufacturing Format XML (plain or ZIP-compressed).
    Amf,
    /// Milkshape 3D v4 binary static mesh with groups, materials and normals.
    Ms3d,
    /// ASCII Universal Scene Description layer with Mesh xforms and materials.
    Usda,
    /// AutoCAD ASCII DXF 3DFACE and polyface mesh entities.
    Dxf,
    /// MagicaVoxel `.vox` single-model voxel container.
    Vox,
    /// DirectX ASCII `.x` scene with Frame hierarchy, meshes and materials.
    DirectX,
    /// LightWave 3D LWO2 binary model with layers, polygons and surfaces.
    Lwo,
    /// Quake II MD2 binary static mesh and first frame.
    Md2,
    /// Autodesk 3ds Max ASCII Scene Export `.ase` static meshes.
    Ase,
    /// Valve StudioModel Data `.smd` reference mesh.
    Smd,
    /// Ogre `.mesh.xml` static mesh and materials.
    Ogre,
    /// Irrlicht `.irrmesh` static mesh and materials.
    Irrlicht,
    /// Quake III Arena MD3 binary model first frame.
    Md3,
    /// Doom 3 id Tech 4 `.md5mesh` bind-pose model.
    Md5Mesh,
    /// Blitz3D `.b3d` binary model bind pose.
    B3d,
    /// Quake I `.mdl` IDPO version 6 first frame with palette skin.
    Mdl,
    /// OpenGEX 3.0 OpenDDL text scene.
    Ogex,
    /// Open Inventor ASCII `.iv` scene graph.
    Inventor,
    /// POV-Ray text scene `mesh2` primitives.
    Pov,
    /// Neutral File Format text scene.
    Nff,
    /// XGL XML Geometry Language scene.
    Xgl,
    /// Quake III Arena IBSP version 46 map.
    Q3Bsp,
    /// VTK legacy ASCII PolyData mesh.
    Vtk,
    /// Medit ASCII mesh.
    Medit,
    /// Quake II IBSP version 38 map.
    Q2Bsp,
    /// RenderWare binary stream clump with static atomic geometry.
    Dff,
    /// Return to Castle Wolfenstein MDC static first frame.
    Mdc,
    /// USDZ archive wrapping an ASCII USDA layer and texture members.
    Usdz,
}

impl AssetFormat {
    /// Parses the lowercase or uppercase format name used by hosts.
    pub fn parse(name: &str) -> Result<Self, Error> {
        match name.to_ascii_lowercase().as_str() {
            "obj" => Ok(Self::Obj),
            "glb" => Ok(Self::Glb),
            "pmx" => Ok(Self::Pmx),
            "gltf" => Ok(Self::Gltf),
            "stl" => Ok(Self::Stl),
            "mqo" => Ok(Self::Mqo),
            "pmd" => Ok(Self::Pmd),
            "fbx" => Ok(Self::Fbx),
            "vrm" => Ok(Self::Vrm),
            "vmd" => Ok(Self::Vmd),
            "vpd" => Ok(Self::Vpd),
            "blend" => Ok(Self::Blend),
            "ma" => Ok(Self::MayaAscii),
            "mb" => Ok(Self::MayaBinary),
            "unitypackage" => Ok(Self::UnityPackage),
            "max" => Ok(Self::Max),
            "c4d" => Ok(Self::C4d),
            "dae" | "collada" => Ok(Self::Collada),
            "ply" => Ok(Self::Ply),
            "3ds" => Ok(Self::ThreeDs),
            "3mf" => Ok(Self::ThreeMf),
            "x3d" => Ok(Self::X3d),
            "wrl" | "vrml" => Ok(Self::Vrml),
            "off" => Ok(Self::Off),
            "ac" | "ac3d" => Ok(Self::Ac3d),
            "amf" => Ok(Self::Amf),
            "ms3d" => Ok(Self::Ms3d),
            "usda" => Ok(Self::Usda),
            "dxf" => Ok(Self::Dxf),
            "vox" => Ok(Self::Vox),
            "x" => Ok(Self::DirectX),
            "lwo" => Ok(Self::Lwo),
            "md2" => Ok(Self::Md2),
            "ase" => Ok(Self::Ase),
            "smd" => Ok(Self::Smd),
            "ogre" => Ok(Self::Ogre),
            "irrmesh" => Ok(Self::Irrlicht),
            "md3" => Ok(Self::Md3),
            "md5mesh" => Ok(Self::Md5Mesh),
            "b3d" => Ok(Self::B3d),
            "mdl" => Ok(Self::Mdl),
            "ogex" => Ok(Self::Ogex),
            "iv" | "inventor" => Ok(Self::Inventor),
            "pov" => Ok(Self::Pov),
            "nff" => Ok(Self::Nff),
            "xgl" => Ok(Self::Xgl),
            "q3bsp" | "q3" | "bsp" => Ok(Self::Q3Bsp),
            "vtk" => Ok(Self::Vtk),
            "medit" | "mesh" => Ok(Self::Medit),
            "q2bsp" | "q2" => Ok(Self::Q2Bsp),
            "dff" => Ok(Self::Dff),
            "mdc" => Ok(Self::Mdc),
            "usdz" => Ok(Self::Usdz),
            other => Err(Error::invalid_input(format!(
                "import format `{other}` is not `obj`, `glb`, `pmx`, `gltf`, `stl`, `mqo`, `pmd`, `fbx`, `vrm`, `vmd`, `vpd`, `blend`, `ma`, `mb`, `unitypackage`, `max`, `c4d`, `dae`, `ply`, `3ds`, `3mf`, `x3d`, `wrl`, `off`, `ac`, `amf`, `ms3d`, `usda`, `dxf`, `vox`, `x`, `lwo`, `md2`, `ase`, `smd`, `ogre`, `irrmesh`, `md3`, `md5mesh`, `b3d`, `mdl`, `ogex`, `iv`, `pov`, `nff`, `xgl`, `q3bsp`, `vtk`, `medit`, `q2bsp`, `dff`, `mdc` or `usdz`"
            ))),
        }
    }
}
/// One imported project document and what the import carried.
#[derive(Clone, Debug)]
pub struct ImportedAsset {
    /// Canonical JSON text of the new document.
    pub document: String,
    /// Counts and warnings of the import.
    pub report: media_mesh::ImportReport,
    /// Structured PMX report, present only for PMX imports.
    pub pmx: Option<pmx::PmxImportReport>,
    /// Structured VRM sidecar, present only for VRM imports.
    pub vrm: Option<VrmReport>,
    /// Structured VMD/VPD companion report, present only for companion imports.
    pub companion: Option<CompanionReport>,
    /// Structured third-party scene container report, present for scene imports.
    pub scene: Option<SceneReport>,
}

pub use pmx::{
    PmxBoneSummary, PmxFrameSummary, PmxImportReport, PmxJointSummary, PmxLossEntry, PmxMaterialSummary,
    PmxMorphSummary, PmxRigidSummary, PmxSourceMapping, PmxTextureSummary, PmxUnevaluated,
};
/// Imports OBJ text, GLB bytes or PMX bytes into a fresh document.
///
/// The answer is a new project at revision one; authoring history, modifiers
/// and hidden controllers are never invented, and dropped source features are
/// listed in the report instead of being silently discarded.
pub fn import_asset(format: AssetFormat, bytes: &[u8]) -> Result<ImportedAsset, Error> {
    import_asset_with_resources(format, bytes, &BTreeMap::new())
}

/// Imports OBJ text, GLB bytes or PMX bytes while resolving external buffers,
/// images and PMX textures from a resource map keyed by URI. A missing
/// resource is refused with the exact URI instead of silently dropping the
/// feature.
pub fn import_asset_with_resources(
    format: AssetFormat,
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
) -> Result<ImportedAsset, Error> {
    import_asset_with_strictness(format, bytes, resources, false, None)
}

/// Imports with an explicit strict/soft-preview mode and an optional source
/// asset path whose sibling files resolve through a filesystem resolver.
/// Readers use these options where applicable; preview mode may report partial results.
pub fn import_asset_with_strictness(
    format: AssetFormat,
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    source_path: Option<&str>,
) -> Result<ImportedAsset, Error> {
    import_asset_with_entry(format, bytes, resources, strict, source_path, None)
}

/// Imports with an optional package-relative entry. For FBX it is the model
/// resource path; for Unity packages it selects the exact prefab material table.
pub fn import_asset_with_entry(
    format: AssetFormat,
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    source_path: Option<&str>,
    asset_entry: Option<&str>,
) -> Result<ImportedAsset, Error> {
    if asset_entry.is_some() && (!matches!(format, AssetFormat::Fbx | AssetFormat::UnityPackage) || format == AssetFormat::Fbx && source_path.is_some()) {
        return Err(Error::invalid_input("asset entry requires an in-memory FBX or a Unity package"));
    }
    let resource_root = source_path.map(std::path::Path::new).and_then(|path| path.parent());
    let on_disk = |resources: &BTreeMap<String, Vec<u8>>| -> Result<BTreeMap<String, Vec<u8>>, Error> {
        common::fs_map(resource_root, resources)
    };
    let (mut document, report, pmx, vrm, companion, scene) = match format {
        AssetFormat::Obj => {
            let text = std::str::from_utf8(bytes).map_err(|error| Error::invalid_input(format!("obj: the file is not UTF-8: {error}")))?;
            // Keep the legacy resource-free OBJ path when there are no companion
            // files or source directory to resolve against; otherwise the MTL
            // library and its maps are resolved through the resource set.
            let (document, report) = if resources.is_empty() && resource_root.is_none() {
                media_mesh::import_obj(text)?
            } else {
                let map = on_disk(resources)?;
                media_mesh::import_obj_with_resources(text, &map)?
            };
            (document, report, None, None, None, None)
        }
        AssetFormat::Glb => {
            let (mut document, report) = media_mesh::import_glb_with_resources(bytes, resources)?;
            if let Ok(chunks) = data_binary_glb::read(bytes) {
                if let Ok(json_text) = chunks.json_text() {
                    if let Ok(json) = serde_json::from_str::<serde_json::Value>(&json_text) {
                        restore_gltf_morph_names(&mut document, &json)?;
                    }
                }
            }
            (document, report, None, None, None, None)
        }
        AssetFormat::Pmx => {
            let (document, report, pmx) = pmx::import_pmx_asset(bytes, resources, strict, resource_root)?;
            (document, report, Some(pmx), None, None, None)
        }
        AssetFormat::Gltf => {
            let text = std::str::from_utf8(bytes).map_err(|error| Error::invalid_input(format!("gltf: the file is not UTF-8: {error}")))?;
            let map = on_disk(resources)?;
            let (mut document, report) = media_mesh::import_gltf(text, &map)?;
            if let Ok(json) = serde_json::from_str::<serde_json::Value>(text) {
                restore_gltf_morph_names(&mut document, &json)?;
            }
            (document, report, None, None, None, None)
        }
        AssetFormat::Stl => {
            let (document, report) = media_mesh::import_stl(bytes)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Mqo => {
            let map = on_disk(resources)?;
            let (document, report) = media_mesh::import_mqo_bytes(bytes, &map, strict)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Pmd => {
            let (document, report) = pmd::import_pmd_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Fbx => {
            let (document, report) = fbx::import_fbx_asset(bytes, resources, strict, resource_root, asset_entry)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Vrm => {
            let chunks = data_binary_glb::read(bytes).map_err(|source| Error::invalid_input(source.to_string()))?;
            let json_text = chunks.json_text().map_err(|source| Error::invalid_input(source.to_string()))?;
            let map = on_disk(resources)?;
            let source = data_text_vrm::import_vrm(json_text)?;
            let (mut document, mut report, source_map) = media_mesh::import::import_vrm_carrier(bytes, &map, &source, strict)?;
            let (vrm, poses) = companion::project_vrm_expressions(&source, &mut document, &source_map, strict)?;
            report.animations += poses;
            (document, report, None, Some(vrm), None, None)
        }
        AssetFormat::Vmd => {
            let companion = import_vmd(bytes, strict)?;
            let document = media_mesh::MeshDocument::new();
            let report = media_mesh::ImportReport::default();
            (document, report, None, None, Some(companion), None)
        }
        AssetFormat::Vpd => {
            let companion = import_vpd(bytes, strict)?;
            let document = media_mesh::MeshDocument::new();
            let report = media_mesh::ImportReport::default();
            (document, report, None, None, Some(companion), None)
        }
        AssetFormat::Collada => {
            let (document, report) = collada::import_collada_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Ply => {
            let (document, report) = ply::import_ply_asset(bytes, strict)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::ThreeDs => {
            let map = on_disk(resources)?;
            let (document, report) = three_ds::import_three_ds_asset(bytes, &map, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::ThreeMf => {
            let (document, report) = threemf::import_threemf_asset(bytes, strict)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::X3d => {
            let map = on_disk(resources)?;
            let (document, report) = web3d::import_x3d_asset(bytes, &map, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Vrml => {
            let map = on_disk(resources)?;
            let (document, report) = web3d::import_vrml_asset(bytes, &map, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Off => {
            let (document, report) = off::import_off_asset(bytes, strict)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Ac3d => {
            let (document, report) = ac3d::import_ac3d_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Amf => {
            let (document, report) = amf::import_amf_asset(bytes, strict)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Ms3d => {
            let (document, report) = ms3d::import_ms3d_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Usda => {
            let (document, report) = usda::import_usda_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Dxf => {
            let (document, report) = dxf::import_dxf_asset(bytes, strict)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Vox => {
            let (document, report) = vox::import_vox_asset(bytes, strict)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::DirectX => {
            let (document, report) = directx::import_directx_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Lwo => {
            let (document, report) = lwo::import_lwo_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Md2 => {
            let (document, report) = md2::import_md2_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Ase => {
            let (document, report) = ase::import_ase_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Smd => {
            let (document, report) = smd::import_smd_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Ogre => {
            let (document, report) = ogre::import_ogre_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Irrlicht => {
            let (document, report) = irrlicht::import_irrlicht_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Md3 => {
            let (document, report) = md3::import_md3_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Md5Mesh => {
            let (document, report) = md5mesh::import_md5mesh_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::B3d => {
            let (document, report) = b3d::import_b3d_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Mdl => {
            let (document, report) = mdl::import_mdl_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Ogex => {
            let (document, report) = ogex::import_ogex_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Inventor => {
            let (document, report) = inventor::import_inventor_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Pov => {
            let (document, report) = pov::import_pov_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Nff => {
            let (document, report) = nff::import_nff_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Xgl => {
            let (document, report) = xgl::import_xgl_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Q3Bsp => {
            let (document, report) = q3bsp::import_q3bsp_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Vtk => {
            let (document, report) = vtk::import_vtk_asset(bytes, strict)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Medit => {
            let (document, report) = medit::import_medit_asset(bytes, strict)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Q2Bsp => {
            let (document, report) = q2bsp::import_q2bsp_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Dff => {
            let (document, report) = dff::import_dff_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Mdc => {
            let (document, report) = mdc::import_mdc_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Usdz => {
            let (document, report) = usdz::import_usdz_asset(bytes, resources, strict, resource_root)?;
            (document, report, None, None, None, None)
        }
        AssetFormat::Blend | AssetFormat::MayaAscii | AssetFormat::MayaBinary | AssetFormat::UnityPackage | AssetFormat::Max | AssetFormat::C4d => {
            let scene_format = match format {
                AssetFormat::Blend => SceneFormat::Blend,
                AssetFormat::MayaAscii => SceneFormat::MayaAscii,
                AssetFormat::MayaBinary => SceneFormat::MayaBinary,
                AssetFormat::UnityPackage => SceneFormat::UnityPackage,
                AssetFormat::Max => SceneFormat::Max,
                AssetFormat::C4d => SceneFormat::C4d,
                _ => unreachable!("scene dispatch only reaches the six scene formats"),
            };
            let (document, report, scene) = scene::import_scene(scene_format, bytes, strict, resources, resource_root, asset_entry)?;
            (document, report, None, None, None, Some(scene))
        }
    };
    document.stamp(1)?;
    Ok(ImportedAsset { document: document.to_json()?, report, pmx, vrm, companion, scene })
}
/// Checks the document at rest and at one evaluated instant, answering a report.
///
/// The report carries topology, weights, morphs, rest-pose binding error, hinge
/// limit violations, edge strain, flipped or collapsed faces and tracked anchor
/// displacements. `findings` lists every problem; only `error` findings make
/// `ok` false.
/// Options of one binary glTF export in native form.
#[derive(Debug, Clone)]
pub struct GlbOptions {
    /// Optional generator string stored in the glTF asset.
    pub generator: Option<String>,
    /// Frames per second used to turn key frames into glTF seconds.
    pub fps: f32,
    /// Clips baked into the file; each one needs the document skeleton.
    pub animations: Vec<ClipDeclaration>,
    /// Names of clips stored in the document to bake as well.
    pub clips: Vec<String>,
}

impl Default for GlbOptions {
    fn default() -> Self {
        Self { generator: None, fps: 24.0, animations: Vec::new(), clips: Vec::new() }
    }
}

/// How one source feature is affected by a binary glTF export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlbLossDisposition {
    /// The feature is folded into exported data and is no longer editable.
    Baked,
    /// The feature has no exported representation and is dropped.
    Dropped,
    /// The feature is intentionally not written to this file.
    Omitted,
}

impl GlbLossDisposition {
    /// Canonical lowercase name used by hosts.
    pub fn name(self) -> &'static str {
        match self {
            Self::Baked => "baked",
            Self::Dropped => "dropped",
            Self::Omitted => "omitted",
        }
    }
}

/// One explicit bake or loss entry of a binary glTF export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlbLoss {
    /// Stable machine code.
    pub code: String,
    /// Whether the feature was baked, dropped or omitted.
    pub disposition: GlbLossDisposition,
    /// Affected definition, object, clip or model path.
    pub target: String,
    /// Human-readable explanation.
    pub detail: String,
}

fn collect_glb_losses(document: &media_mesh::MeshDocument, options: &GlbOptions) -> Vec<GlbLoss> {
    let mut losses = Vec::new();
    for definition in document.definitions() {
        if definition.modifiers.is_empty() {
            continue;
        }
        losses.push(GlbLoss {
            code: "modifier-baked".into(),
            disposition: GlbLossDisposition::Baked,
            target: definition.name.clone(),
            detail: format!(
                "{} modifier layer(s) baked into exported triangles and no longer editable in glTF",
                definition.modifiers.len()
            ),
        });
        if !definition.morphs.is_empty() {
            losses.push(GlbLoss {
                code: "morph-targets-dropped".into(),
                disposition: GlbLossDisposition::Dropped,
                target: definition.name.clone(),
                detail: format!(
                    "{} shape key(s) dropped because the modifier stack changes topology",
                    definition.morphs.len()
                ),
            });
        }
    }
    for object in document.objects() {
        if !object.visible {
            losses.push(GlbLoss {
                code: "hidden-object-omitted".into(),
                disposition: GlbLossDisposition::Omitted,
                target: object.name.clone(),
                detail: "hidden placement was not written to the visible scene".into(),
            });
        }
    }
    for clip in document.clips() {
        if !options.clips.iter().any(|name| name == &clip.name) {
            losses.push(GlbLoss {
                code: "clip-not-baked".into(),
                disposition: GlbLossDisposition::Omitted,
                target: clip.name.clone(),
                detail: "stored clip was not requested for this export".into(),
            });
        }
    }
    for model in document.models() {
        losses.push(GlbLoss {
            code: "model-instance-baked".into(),
            disposition: GlbLossDisposition::Baked,
            target: model.path.clone(),
            detail: "model parameters, ports and outfit state are authoring data outside glTF".into(),
        });
    }
    if document.audio().is_some() {
        losses.push(GlbLoss {
            code: "audio-omitted".into(),
            disposition: GlbLossDisposition::Omitted,
            target: "audio".into(),
            detail: "audio timeline is not written into binary glTF".into(),
        });
    }
    losses
}

/// Product character controls have no glTF representation; enumerate the
/// product-only styling that a binary GLB export drops. Mesh losses come from
/// [`collect_glb_losses`]; the host appends this to the same report.
#[must_use]
pub fn styling_export_losses(styling: &open3d_document::style::Styling) -> Vec<GlbLoss> {
    let mut losses = Vec::new();
    let outline = styling.outline_style();
    if outline.enabled {
        losses.push(GlbLoss {
            code: "outline-styling-dropped".into(),
            disposition: GlbLossDisposition::Dropped,
            target: "outline".into(),
            detail: "outline categories, sub-pixel width, distance scale, local colour and anti-aliasing are product styling not represented in glTF".into(),
        });
    }
    let mut character = false;
    let mut layered = false;
    for style in styling.materials.values() {
        if style.physical_specular || style.narrow_weight.abs() > 1e-6 || style.wetness.abs() > 1e-6 {
            layered = true;
        }
        if style.face_shadow.abs() > 1e-6
            || style.face_softness.abs() > 1e-6
            || style.face_protect.abs() > 1e-6
            || style.bang_strength.abs() > 1e-6
            || style.hair_aniso.abs() > 1e-6
            || style.hair_secondary.abs() > 1e-6
            || style.hair_offset.abs() > 1e-6
            || style.hair_root.abs() > 1e-6
            || style.hair_tip.abs() > 1e-6
            || style.hair_transmission.abs() > 1e-6
            || style.eye_secondary
        {
            character = true;
            break;
        }
    }
    if character {
        losses.push(GlbLoss {
            code: "character-shading-dropped".into(),
            disposition: GlbLossDisposition::Dropped,
            target: "material".into(),
            detail: "face shadow, protection, bang projection, hair anisotropic highlight, root/tip mask and eye secondary highlight are product styling not represented in glTF".into(),
        });
    }
    if !styling.object_styles.is_empty() {
        layered = true;
        losses.push(GlbLoss {
            code: "object-material-override-dropped".into(),
            disposition: GlbLossDisposition::Dropped,
            target: "objectMaterials".into(),
            detail: "Surface per-object material overrides are product styling not represented in glTF".into(),
        });
    }
    if layered {
        losses.push(GlbLoss {
            code: "layered-specular-dropped".into(),
            disposition: GlbLossDisposition::Dropped,
            target: "material".into(),
            detail: "Surface physical dual-lobe specular, narrow roughness/weight and runtime wetness are product styling not represented in glTF".into(),
        });
    }
    losses
}

/// One binary glTF export result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlbExport {
    /// Complete GLB bytes.
    pub glb: Vec<u8>,
    /// Explicit bake, drop and omission entries for this export.
    pub losses: Vec<GlbLoss>,
}

/// Writes the visible scene of a resident document as one binary glTF.
pub fn export_glb_document(document: &media_mesh::MeshDocument, options: &GlbOptions) -> Result<GlbExport, Error> {
    let losses = collect_glb_losses(document, options);
    let resolved = open3d_modeling::model::resolve_models(document)?;
    let document = &resolved;
    let mut clips: Vec<&ClipDeclaration> = options.animations.iter().collect();
    for name in &options.clips {
        // A stored clip is looked up by name, so the same document that saved it
        // exports it without the host restating every key.
        let clip = document
            .clip(name)
            .ok_or_else(|| Error::invalid_input(format!("the document has no clip `{name}`")))?;
        clips.push(clip);
    }
    let mut animations = Vec::with_capacity(clips.len());
    for clip in clips {
        animations.push(open3d_animation::skeletal::glb_animation(clip, document.skeleton())?);
    }
    let export = media_mesh::model_exchange::BinaryGltfExportOptions {
        generator: options.generator.clone(),
        frames_per_second: options.fps,
        animations,
    };
    let glb = media_mesh::model_exchange::write_binary_gltf(document, &export)?;
    Ok(GlbExport { glb, losses })
}

/// Writes the visible scene as one binary glTF; text decodes at the boundary.
pub fn export_glb_typed(text: &str, options: &GlbOptions) -> Result<GlbExport, Error> {
    let document = decode_document(text)?;
    export_glb_document(&document, options)
}

#[cfg(test)]
mod tests {
    use super::*;
    use open3d_document::{decode_document, new_document};
    use open3d_modeling::command::{ModelingCommand, ModelingResult};
    use open3d_modeling::doc::{diagnose_typed, export_obj_typed, run_modeling, summary_typed, DiagnoseOptions, ExportObjRequest};
    use open3d_types::Trs;

    struct Applied {
        document: String,
        results: Vec<ModelingResult>,
    }

    fn run(document: &str, commands: &[ModelingCommand]) -> Applied {
        let mut document = decode_document(document).expect("decode");
        document.begin_edit(None).expect("begin");
        let mut results = Vec::with_capacity(commands.len());
        for command in commands {
            results.push(run_modeling(&mut document, command).expect("the command applies"));
        }
        document.validate().expect("validate");
        let text = document.to_json().expect("json");
        Applied { document: text, results }
    }

    #[test]
    fn an_obj_import_becomes_a_fresh_placed_document() {
        let text = "o lid\nv 0 0 0\nv 10 0 0\nv 10 10 0\nv 0 10 0\nvt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\nusemtl brass\nf 1/1 2/2 3/3 4/4\n";
        let imported = import_asset(AssetFormat::Obj, text.as_bytes()).expect("an obj imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.uv_corners, 4);
        let summary = summary_typed(&imported.document).expect("summary");
        assert_eq!(summary.revision, 1, "an import starts a new project");
        assert_eq!(summary.counts.definitions, 1);
        assert_eq!(summary.counts.objects, 1);
        assert_eq!(summary.materials[1].name, "brass");
        assert_eq!(summary.previews[0].uv_corners, 4);
        let error = AssetFormat::parse("xyz").expect_err("an unknown format is refused");
        assert!(error.message.contains("xyz"), "{}", error.message);
    }

    #[test]
    fn a_plane_unwraps_through_the_protocol_and_exports_texture_coordinates() {
        let empty = new_document().expect("new");
        let plane = ModelingCommand::AddMesh {
            name: "plane".into(),
            positions: vec![
                [0.0, 0.0, 0.0],
                [10.0, 0.0, 0.0],
                [20.0, 0.0, 0.0],
                [20.0, 10.0, 0.0],
                [10.0, 10.0, 0.0],
                [0.0, 10.0, 0.0],
            ],
            faces: vec![vec![0, 1, 4, 5], vec![1, 2, 3, 4]],
        };
        let applied = run(&empty, &[plane]);
        let seamed = run(&applied.document, &[ModelingCommand::MarkSeams { definition: 0, edges: Some(vec![[1, 4]]), edges_of: None }]);
        let unwrapped = run(&seamed.document, &[ModelingCommand::Unwrap { definition: 0, padding: Some(2.0), resolution: Some(64) }]);
        let ModelingResult::Unwrap(report) = &unwrapped.results[0]
        else {
            panic!("unwrap result");
        };
        assert_eq!(report.islands, 2, "the seam splits the plane in two");
        assert!(report.missing.is_empty());
        assert_eq!(report.overlap_cells, 0);
        assert_eq!(report.preview.uv_corners, 8, "two quads with four corners each");
        let obj = export_obj_typed(&unwrapped.document, &ExportObjRequest { definition: Some(0), ..ExportObjRequest::default() }).expect("an obj");
        assert_eq!(obj.lines().filter(|line| line.starts_with("vt ")).count(), 8, "each island keeps its own corners");
        assert!(
            obj.lines().filter(|line| line.starts_with("f ")).all(|line| line.split_whitespace().skip(1).all(|token| token.contains('/'))),
            "every face corner references a texture index"
        );
    }

    #[test]
    fn a_modifier_stack_arrives_through_the_protocol_and_the_export_follows_it() {
        let empty = new_document().expect("new");
        let boxed = run(&empty, &[ModelingCommand::AddBoxy { name: "crate".into(), size: [10.0, 10.0, 10.0] }]).document;
        let added = run(&boxed, &[ModelingCommand::ModifierAdd { definition: 0, modifier: media_mesh::Modifier::Subdivide { levels: 1 } }]);
        let ModelingResult::ModifierAdd(result) = &added.results[0]
        else {
            panic!("modifier-add result");
        };
        assert_eq!(result.index, 0);
        assert_eq!(result.modifiers, 1);
        assert_eq!(result.preview.faces, 6, "the cage keeps six faces");
        assert_eq!(result.preview.evaluated_faces, 24);
        assert!(result.preview.stack_ok);
        let evaluated = export_obj_typed(&added.document, &ExportObjRequest { definition: Some(0), ..ExportObjRequest::default() })
            .expect("an evaluated obj");
        assert_eq!(evaluated.lines().filter(|line| line.starts_with("f ")).count(), 24, "the export is the evaluated mesh");
        let control = export_obj_typed(
            &added.document,
            &ExportObjRequest { definition: Some(0), stage: Some("control".to_owned()), ..ExportObjRequest::default() },
        )
        .expect("a cage obj");
        assert_eq!(control.lines().filter(|line| line.starts_with("f ")).count(), 6);
        let report = diagnose_typed(&added.document, &DiagnoseOptions::default()).expect("diagnose");
        assert_eq!(report.meshes[0].stage, "evaluated");
        assert!(report.meshes[0].closed);
        let baked = run(&added.document, &[ModelingCommand::ModifierApply { definition: 0, index: 0 }]);
        let ModelingResult::ModifierApply(apply_result) = &baked.results[0]
        else {
            panic!("modifier-apply result");
        };
        assert_eq!(apply_result.modifiers, 0);
        assert_eq!(apply_result.preview.faces, 24, "the cage is now the evaluated mesh");
        let removed = run(&added.document, &[ModelingCommand::ModifierRemove { definition: 0, index: 0 }]);
        let ModelingResult::ModifierRemove(remove_result) = &removed.results[0]
        else {
            panic!("modifier-remove result");
        };
        assert_eq!(remove_result.removed, "subdivide");
    }

    #[test]
    fn the_scene_exports_as_one_binary_gltf() {
        let empty = new_document().expect("new");
        let applied = run(
            &empty,
            &[
                ModelingCommand::AddBoxy { name: "crate".into(), size: [1000.0, 1000.0, 1000.0] },
                ModelingCommand::Place { name: "crate-a".into(), definition: 0, transform: Trs::default() },
                ModelingCommand::Place {
                    name: "crate-b".into(),
                    definition: 0,
                    transform: Trs { translation: [1000.0, 0.0, 0.0], ..Trs::default() },
                },
            ],
        );
        let exported = export_glb_typed(&applied.document, &GlbOptions::default()).expect("a glb");
        assert!(exported.glb.len() > 100, "{} bytes", exported.glb.len());
        assert_eq!(&exported.glb[0..4], b"glTF", "the file starts with the GLB magic");
        let error = export_glb_typed(&new_document().expect("new"), &GlbOptions::default()).expect_err("an empty scene is refused");
        assert!(error.message.contains("no visible placement"), "{}", error.message);
    }

    #[test]
    fn glb_export_reports_baked_morphs_hidden_objects_and_clean_scenes() {        let mut document = media_mesh::MeshDocument::new();
        let definition = document.add_definition("crate", media_mesh::Mesh::boxy([10.0, 10.0, 10.0])).expect("box");
        let vertex = document.definition_mesh(definition).expect("cage").vertices().next().expect("vertex").id;
        document.add_modifier(definition, media_mesh::Modifier::Subdivide { levels: 1 }).expect("modifier");
        document
            .add_morph(
                definition,
                media_mesh::Morph { normal_offsets: Vec::new(), name: "lift".into(), weight: 0.0, offsets: vec![media_mesh::VertexOffset { vertex, offset: [0.0, 5.0, 0.0] }] },
            )
            .expect("morph");
        document.add_object("crate-visible", definition, geometry::Affine3::IDENTITY).expect("visible");
        let hidden = document.add_object("crate-hidden", definition, geometry::Affine3::IDENTITY).expect("hidden");
        document.set_object_visible(hidden, false).expect("hide");
        let exported = export_glb_document(&document, &GlbOptions::default()).expect("a glb");
        let codes: Vec<&str> = exported.losses.iter().map(|entry| entry.code.as_str()).collect();
        assert!(codes.contains(&"modifier-baked"), "{codes:?}");
        assert!(codes.contains(&"morph-targets-dropped"), "{codes:?}");
        assert!(codes.contains(&"hidden-object-omitted"), "{codes:?}");
        assert!(
            exported.losses.iter().any(|entry| entry.code == "modifier-baked" && entry.disposition.name() == "baked"),
            "{:?}",
            exported.losses
        );
        assert!(
            exported.losses.iter().any(|entry| entry.code == "hidden-object-omitted" && entry.target == "crate-hidden"),
            "{:?}",
            exported.losses
        );

        let mut clean = media_mesh::MeshDocument::new();
        let plain = clean.add_definition("crate", media_mesh::Mesh::boxy([10.0, 10.0, 10.0])).expect("box");
        clean.add_object("crate-a", plain, geometry::Affine3::IDENTITY).expect("object");
        let exported = export_glb_document(&clean, &GlbOptions::default()).expect("a glb");
        assert_eq!(exported.losses.is_empty(), true, "a plain scene has no losses: {:?}", exported.losses);
    }

    // ---------- PMX fixture writer (tiny numeric bytes, no reference asset) ----------

    struct PmxFixture {
        version: f32,
        flags: u8,
        main_texture: i64,
        faces: Vec<[u32; 3]>,
        texture: String,
        deform: u8,
    }

    impl Default for PmxFixture {
        fn default() -> Self {
            Self {
                version: 2.0,
                flags: 0,
                main_texture: 0,
                faces: vec![[0, 1, 2]],
                texture: "tex/a.png".into(),
                deform: 0,
            }
        }
    }

    fn pmx_put_string(buf: &mut Vec<u8>, text: &str) {
        let bytes = text.as_bytes();
        buf.extend_from_slice(&(bytes.len() as i32).to_le_bytes());
        buf.extend_from_slice(bytes);
    }

    fn pmx_put_i32(buf: &mut Vec<u8>, value: i64) {
        buf.extend_from_slice(&(value as i32).to_le_bytes());
    }

    fn pmx_encode(fixture: &PmxFixture) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"PMX ");
        buf.extend_from_slice(&fixture.version.to_le_bytes());
        buf.push(8); // PMX globals length
        buf.push(1); // UTF-8
        buf.push(0); // additional UV channels
        buf.extend_from_slice(&[4, 4, 4, 4, 4, 4]); // vertex/texture/bone index sizes
        for name in ["name", "universal", "comment-l", "comment-u"] {
            pmx_put_string(&mut buf, name);
        }

        // Vertices: 0, 0, 0 / 1, 0, 0 / 0, 1, 0; normal Z; UV 0/0, 1/0, 0/1.
        let positions = [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let uvs = [[0.0f32, 0.0], [1.0, 0.0], [0.0, 1.0]];
        pmx_put_i32(&mut buf, 3);
        for (index, position) in positions.iter().enumerate() {
            for component in *position {
                buf.extend_from_slice(&component.to_le_bytes());
            }
            for component in [0.0f32, 0.0, 1.0] {
                buf.extend_from_slice(&component.to_le_bytes());
            }
            for component in uvs[index] {
                buf.extend_from_slice(&component.to_le_bytes());
            }
            buf.push(fixture.deform);
            buf.extend_from_slice(&(-1i32).to_le_bytes()); // bone index -1
            buf.extend_from_slice(&0.5f32.to_le_bytes()); // edge weight
        }

        // Faces.
        pmx_put_i32(&mut buf, fixture.faces.len() as i64 * 3);
        for face in &fixture.faces {
            for corner in face {
                buf.extend_from_slice(&(*corner as u32).to_le_bytes());
            }
        }

        // Textures.
        pmx_put_i32(&mut buf, 1);
        pmx_put_string(&mut buf, &fixture.texture);

        // Materials.
        pmx_put_i32(&mut buf, 1);
        pmx_put_string(&mut buf, "mat-l");
        pmx_put_string(&mut buf, "mat-u");
        for component in [0.2f32, 0.3, 0.4, 1.0] {
            buf.extend_from_slice(&component.to_le_bytes());
        }
        for component in [0.1f32, 0.1, 0.1] {
            buf.extend_from_slice(&component.to_le_bytes());
        }
        buf.extend_from_slice(&1.0f32.to_le_bytes()); // specular power
        for component in [0.05f32, 0.05, 0.05] {
            buf.extend_from_slice(&component.to_le_bytes());
        }
        buf.push(fixture.flags);
        for component in [0.0f32, 0.0, 0.0, 1.0] {
            buf.extend_from_slice(&component.to_le_bytes());
        }
        buf.extend_from_slice(&0.02f32.to_le_bytes()); // edge size
        buf.extend_from_slice(&(fixture.main_texture as i32).to_le_bytes());
        buf.extend_from_slice(&(-1i32).to_le_bytes()); // sphere texture
        buf.push(0); // sphere mode none
        buf.push(0); // independent toon
        buf.extend_from_slice(&(-1i32).to_le_bytes()); // toon texture
        pmx_put_string(&mut buf, "mat-comment");
        pmx_put_i32(&mut buf, fixture.faces.len() as i64 * 3);

        // Unevaluated section counts: bone, morph, display frame, rigid body,
        // joint, soft body. All retained records are left at zero in the fixture.
        pmx_put_i32(&mut buf, 0);
        pmx_put_i32(&mut buf, 0);
        pmx_put_i32(&mut buf, 0);
        pmx_put_i32(&mut buf, 0);
        pmx_put_i32(&mut buf, 0);
        pmx_put_i32(&mut buf, 0);
        buf
    }

    fn pmx_png_stub() -> Vec<u8> {
        data_binary_png::encode_png(1, 1, &[10, 20, 30, 255]).expect("a 1x1 PNG")
    }

    /// Non-empty synthetic PMX: two bones, one vertex morph, one display frame,
    /// one rigid body and one joint. Mirrors the Boost neutral round-trip fixture
    /// so the Open3D projection can be checked against hand-computed truth.
    fn pmx_encode_with_skeleton() -> Vec<u8> {
        let mut buf = Vec::new();
        let f32 = |b: &mut Vec<u8>, v: f32| b.extend_from_slice(&v.to_le_bytes());
        let i32 = |b: &mut Vec<u8>, v: i32| b.extend_from_slice(&v.to_le_bytes());
        let string = |b: &mut Vec<u8>, text: &str| {
            i32(b, text.len() as i32);
            b.extend_from_slice(text.as_bytes());
        };

        buf.extend_from_slice(b"PMX ");
        f32(&mut buf, 2.0);
        buf.push(8); // PMX globals length
        buf.push(1); // UTF-8
        buf.push(0); // additional UV
        for _ in 0..6 {
            buf.push(4); // index sizes: vertex/texture/material/bone/morph/rigid
        }
        for _ in 0..4 {
            string(&mut buf, "");
        }

        // Three vertices forming one non-degenerate face.
        let positions = [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let uvs = [[0.0f32, 0.0], [1.0, 0.0], [0.0, 1.0]];
        i32(&mut buf, 3);
        for (index, position) in positions.iter().enumerate() {
            for c in *position {
                f32(&mut buf, c);
            }
            for c in [0.0f32, 0.0, 1.0] {
                f32(&mut buf, c);
            }
            for c in uvs[index] {
                f32(&mut buf, c);
            }
            buf.push(0); // deform BDEF1
            i32(&mut buf, 0); // bone 0
            f32(&mut buf, 0.5); // edge weight
        }

        // One face.
        i32(&mut buf, 3);
        for corner in [0u32, 1, 2] {
            buf.extend_from_slice(&corner.to_le_bytes());
        }

        // No textures.
        i32(&mut buf, 0);

        // One material.
        i32(&mut buf, 1);
        string(&mut buf, "");
        string(&mut buf, "");
        for c in [0.2f32, 0.2, 0.2, 1.0] {
            f32(&mut buf, c);
        }
        for c in [0.1f32, 0.1, 0.1] {
            f32(&mut buf, c);
        }
        f32(&mut buf, 1.0);
        for c in [0.05f32, 0.05, 0.05] {
            f32(&mut buf, c);
        }
        buf.push(0); // flags
        for c in [0.0f32, 0.0, 0.0, 1.0] {
            f32(&mut buf, c);
        }
        f32(&mut buf, 0.02);
        i32(&mut buf, -1);
        i32(&mut buf, -1);
        buf.push(0);
        buf.push(0);
        i32(&mut buf, -1);
        string(&mut buf, "");
        i32(&mut buf, 3);

        // Two bones: root, then child inheriting root.
        i32(&mut buf, 2);
        string(&mut buf, "center");
        string(&mut buf, "center");
        for c in [0.0f32, 0.0, 0.0] {
            f32(&mut buf, c);
        }
        i32(&mut buf, -1); // parent
        i32(&mut buf, 0); // layer
        buf.push(0);
        buf.push(0);
        for c in [0.0f32, 0.0, 10.0] {
            f32(&mut buf, c);
        }
        string(&mut buf, "upper");
        string(&mut buf, "upper");
        for c in [0.0f32, 10.0, 0.0] {
            f32(&mut buf, c);
        }
        i32(&mut buf, 0); // parent
        i32(&mut buf, 0);
        buf.push(0);
        buf.push(0);
        for c in [0.0f32, 0.0, 10.0] {
            f32(&mut buf, c);
        }

        // One vertex morph.
        i32(&mut buf, 1);
        string(&mut buf, "face");
        string(&mut buf, "face");
        buf.push(1); // panel
        buf.push(1); // Vertex morph
        i32(&mut buf, 1);
        buf.extend_from_slice(&0u32.to_le_bytes());
        for c in [1.0f32, -2.0, 3.0] {
            f32(&mut buf, c);
        }

        // One display frame.
        i32(&mut buf, 1);
        string(&mut buf, "frame");
        string(&mut buf, "frame");
        buf.push(0); // special
        i32(&mut buf, 1);
        buf.push(0); // Bone kind
        i32(&mut buf, 0);

        // One rigid body.
        i32(&mut buf, 1);
        string(&mut buf, "rigid");
        string(&mut buf, "rigid");
        i32(&mut buf, -1); // bone
        buf.push(1); // group
        buf.extend_from_slice(&0xffffu16.to_le_bytes());
        buf.push(1); // Box
        for c in [10.0f32, 10.0, 10.0] {
            f32(&mut buf, c);
        }
        for c in [0.0f32, 0.0, 0.0] {
            f32(&mut buf, c);
        }
        for c in [0.0f32, 0.0, 0.0] {
            f32(&mut buf, c);
        }
        f32(&mut buf, 1.0); // mass
        f32(&mut buf, 0.0);
        f32(&mut buf, 0.0);
        f32(&mut buf, 0.0);
        f32(&mut buf, 0.0);
        buf.push(1); // Physics follow

        // One spring 6DOF joint.
        i32(&mut buf, 1);
        string(&mut buf, "joint");
        string(&mut buf, "joint");
        buf.push(0); // Spring 6DOF
        i32(&mut buf, 0);
        i32(&mut buf, 0);
        for c in [0.0f32; 3] {
            f32(&mut buf, c);
        }
        for c in [0.0f32; 3] {
            f32(&mut buf, c);
        }
        for c in [-10.0f32; 3] {
            f32(&mut buf, c);
        }
        for c in [10.0f32; 3] {
            f32(&mut buf, c);
        }
        for c in [-0.5f32; 3] {
            f32(&mut buf, c);
        }
        for c in [0.5f32; 3] {
            f32(&mut buf, c);
        }
        for c in [0.0f32; 3] {
            f32(&mut buf, c);
        }
        for c in [0.0f32; 3] {
            f32(&mut buf, c);
        }

        // No soft bodies.
        i32(&mut buf, 0);
        buf
    }

    #[test]
    fn a_pmx_imports_its_vertices_faces_material_and_source_mapping() {
        let bytes = pmx_encode(&PmxFixture::default());
        let mut resources = BTreeMap::new();
        resources.insert("tex/a.png".to_owned(), pmx_png_stub());
        let imported = import_asset_with_strictness(AssetFormat::Pmx, &bytes, &resources, false, None).expect("pmx imports");

        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.materials, 2, "the neutral default slot plus the imported material");
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
        assert_eq!(imported.report.uv_corners, 3);

        let pmx = imported.pmx.expect("pmx report attached");
        assert!(pmx.complete);
        assert_eq!(pmx.version, 2.0);
        assert!(!pmx.version_partial);
        assert_eq!(pmx.mapping.vertices, vec![0u32, 1, 2]);
        assert_eq!(pmx.mapping.materials, vec![0u32]);
        assert_eq!(pmx.mapping.faces, vec![0u32]);
        assert_eq!(pmx.mapping.textures, vec![0u32]);
        let material = &pmx.materials[0];
        assert!((material.diffuse[0] - 0.2).abs() < 1e-6);
        assert!((material.diffuse[1] - 0.3).abs() < 1e-6);
        assert!(!material.double_sided);
        assert_eq!(material.main_texture, 0);
        assert_eq!(material.sphere_texture, -1);
        assert_eq!(material.comment, "mat-comment");
        let texture = &pmx.textures[0];
        assert_eq!(texture.stored_path, "tex/a.png");
        assert_eq!(texture.normalized_uri, "tex/a.png");
        assert!(texture.resolved);
        assert_eq!(
            pmx.unevaluated.iter().map(|section| section.name.as_str()).collect::<Vec<_>>(),
            vec!["bone", "morph", "rigid_body", "joint", "soft_body"]
        );
        assert_eq!(pmx.bones.len(), 0);
        assert_eq!(pmx.morphs.len(), 0);
        assert_eq!(pmx.rigid_bodies.len(), 0);
        assert_eq!(pmx.joints.len(), 0);
        assert_eq!(pmx.display_frames.len(), 0);
        assert_eq!(pmx.soft_body_count, 0);
        assert_eq!(pmx.soft_body_state, "NotPresent");

        let summary = summary_typed(&imported.document).expect("summary");
        assert_eq!(summary.revision, 1);
        assert_eq!(summary.counts.vertices, 3);
        assert_eq!(summary.counts.faces, 1);
    }

    #[test]
    fn pmx_skeleton_morph_rigid_joint_records_pass_through_to_the_report() {
        let bytes = pmx_encode_with_skeleton();
        let imported = import_asset_with_strictness(AssetFormat::Pmx, &bytes, &BTreeMap::new(), false, None)
            .expect("pmx with skeleton imports");
        let pmx = imported.pmx.expect("pmx report attached");

        // Retained records project onto structured summaries.
        assert_eq!(pmx.bones.len(), 2);
        assert_eq!(pmx.bones[0].name_local, "center");
        assert_eq!(pmx.bones[0].parent, -1);
        assert_eq!(pmx.bones[0].layer, 0);
        assert!(!pmx.bones[0].has_ik);
        assert!(!pmx.bones[0].has_inherit);
        assert_eq!(pmx.bones[1].name_local, "upper");
        assert_eq!(pmx.bones[1].parent, 0);

        assert_eq!(pmx.morphs.len(), 1);
        assert_eq!(pmx.morphs[0].name_local, "face");
        assert_eq!(pmx.morphs[0].kind, "Vertex");
        assert_eq!(pmx.morphs[0].entry_count, 1);

        assert_eq!(pmx.display_frames.len(), 1);
        assert_eq!(pmx.display_frames[0].name_local, "frame");
        assert_eq!(pmx.display_frames[0].entry_count, 1);

        assert_eq!(pmx.rigid_bodies.len(), 1);
        assert_eq!(pmx.rigid_bodies[0].name_local, "rigid");
        assert_eq!(pmx.rigid_bodies[0].shape, "Box");
        assert_eq!(pmx.rigid_bodies[0].mass, 1.0);
        assert_eq!(pmx.rigid_bodies[0].follow, "Physics");

        assert_eq!(pmx.joints.len(), 1);
        assert_eq!(pmx.joints[0].name_local, "joint");
        assert_eq!(pmx.joints[0].rigid_a, 0);
        assert_eq!(pmx.joints[0].rigid_b, 0);
        assert_eq!(pmx.joints[0].joint_type, "SpringSixDof");

        assert_eq!(pmx.soft_body_count, 0);
        assert_eq!(pmx.soft_body_state, "NotPresent");

        // This file's simple hierarchy and vertex morph are projected. Physics
        // remains separate from the editable deformation path.
        let names: Vec<_> = pmx.unevaluated.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["rigid_body", "joint", "soft_body"]);
        assert_eq!(imported.report.joints, 2);
    }

    #[test]
    fn pmx_clip_roundtrips_and_evaluates_skin_and_expression_together() {
        let imported = import_asset(AssetFormat::Pmx, &pmx_encode_with_skeleton()).expect("PMX imports");
        let mut document = decode_document(&imported.document).expect("editable document");
        let original = document.clone();
        let definition = document.definitions()[0].id;
        assert_eq!(document.weights(definition).len(), 3);
        document.add_clip(media_mesh::ClipRecord {
            fbx_motion: None,
            vmd_motion: None,
            timed_motion: None,
            binary_expression: false,
            expression_overrides: None,
            material_poses: Vec::new(),
            name: "performance".into(), length: 2, window: None, loop_mode: Default::default(), tracks: vec![], objects: vec![],
            translations: vec![media_mesh::TranslationTrack { joint: "center".into(), keys: vec![
                media_mesh::TranslationKey { at: 0, offset: [0.0; 3], ease: Default::default(), curve: None },
                media_mesh::TranslationKey { at: 2, offset: [2.0, 0.0, 0.0], ease: Default::default(), curve: None },
            ] }],
            morphs: vec![media_mesh::MorphTrack { definition: definition.0, morph: "face".into(), keys: vec![
                media_mesh::WeightKey { at: 0, weight: 0.0, ease: Default::default(), curve: None },
                media_mesh::WeightKey { at: 2, weight: 1.0, ease: Default::default(), curve: None },
            ] }],
        }).expect("author a clip");
        let document = decode_document(&document.to_json().unwrap()).expect("reopen");
        for (frame, expected) in [(0.0, [0.0, 0.0, 0.0]), (1.0, [1.5, -1.0, -1.5]), (2.0, [3.0, -2.0, -3.0])] {
            let posed = open3d_animation::doc::clip_document(&document, &open3d_animation::doc::RenderClip { fps: None, name: "performance".into(), frame }).unwrap();
            let mesh = posed.definition_mesh(posed.objects()[0].definition).unwrap();
            let point = mesh.position(media_mesh::VertexId(0)).unwrap();
            assert!(geometry::distance3(point, expected) < 1e-5, "frame {frame}: {point:?}");
            assert_eq!(posed.objects()[0].id, original.objects()[0].id);
        }
        assert_eq!(document.definition_mesh(definition).unwrap().position(media_mesh::VertexId(0)), Some([0.0; 3]));
    }

    #[test]
    fn vpd_binds_the_pose_to_the_existing_pmx_without_overwriting() {
        let imported = import_asset(AssetFormat::Pmx, &pmx_encode_with_skeleton()).unwrap();
        let bytes = b"Vocaloid Pose Data file\n\nmodel.pmx;\n1;\nBone0{center\n 2,0,0;\n 0,0,0,1;\n}\nMorph0{face\n 0.5;\n}\n";
        let clip = prepare_vpd_clip(&imported.document, bytes, "pose").unwrap();
        let mut document = decode_document(&imported.document).unwrap();
        assert!(document.clips().is_empty());
        document.add_clip(clip).unwrap();
        let saved = document.to_json().unwrap();
        assert!(prepare_vpd_clip(&saved, bytes, "pose").is_err());
        let wrong_bone = std::str::from_utf8(bytes).unwrap().replace("center", "missing-bone");
        assert!(prepare_vpd_clip(&saved, wrong_bone.as_bytes(), "other pose").is_err());
        let reopened = decode_document(&saved).unwrap();
        let posed = open3d_animation::doc::clip_document(&reopened, &open3d_animation::doc::RenderClip { fps: None, name: "pose".into(), frame: 0.0 }).unwrap();
        let mesh = posed.definition_mesh(posed.objects()[0].definition).unwrap();
        assert_eq!(mesh.position(media_mesh::VertexId(0)), Some([2.5, -1.0, -1.5]));
        assert_eq!(reopened.revision, 1);
    }

    #[test]
    fn pmx_tga_reaches_the_editable_material_with_original_alpha() {
        let fixture = PmxFixture { texture: "tex/base.tga".into(), ..PmxFixture::default() };
        // One uncompressed top-origin BGRA texel, from the TGA layout.
        let tex = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 32, 0x28, 57, 24, 123, 64];
        let resources = BTreeMap::from([(fixture.texture.clone(), tex)]);
        let imported = import_asset_with_resources(AssetFormat::Pmx, &pmx_encode(&fixture), &resources).unwrap();
        let document = decode_document(&imported.document).unwrap();
        assert_eq!(imported.report.textures, 1);
        let pixels = media_image::decode_png(&document.textures()[0].bytes, media_image::DecodeLimits::pixel_budget(1)).unwrap();
        assert_eq!(pixels.bitmap.rgba, [123, 24, 57, 64]);
        assert_eq!(document.materials()[1].texture, Some(0));
    }

    #[test]
    fn pmx_double_side_flag_and_strict_rejection_are_retained() {
        let double = PmxFixture { flags: 1, ..PmxFixture::default() };
        let bytes = pmx_encode(&double);
        let mut resources = BTreeMap::new();
        resources.insert("tex/a.png".to_owned(), pmx_png_stub());
        let imported = import_asset_with_strictness(AssetFormat::Pmx, &bytes, &resources, false, None).expect("pmx imports");
        assert!(imported.pmx.expect("pmx").materials[0].double_sided);

        // Strict mode refuses the same file when its texture is absent.
        let empty = BTreeMap::new();
        let strict = import_asset_with_strictness(AssetFormat::Pmx, &bytes, &empty, true, None);
        assert!(strict.is_err(), "strict mode rejects a missing required resource");

        // Soft preview keeps the document but marks it incomplete.
        let preview = import_asset_with_strictness(AssetFormat::Pmx, &bytes, &empty, false, None).expect("soft preview");
        let pmx = preview.pmx.expect("pmx");
        assert!(!pmx.complete);
        assert!(pmx.soft_entries.iter().any(|entry| entry.code == "pmx.resource.unavailable"));
    }

    #[test]
    fn pmx_sibling_files_resolve_from_the_asset_directory() {
        let bytes = pmx_encode(&PmxFixture::default());
        let root = std::env::temp_dir().join(format!("open3d-pmx-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let texture_dir = root.join("tex");
        std::fs::create_dir_all(&texture_dir).expect("texture directory");
        std::fs::write(root.join("model.pmx"), &bytes).expect("pmx file");
        std::fs::write(texture_dir.join("a.png"), pmx_png_stub()).expect("texture file");

        let imported = import_asset_with_strictness(
            AssetFormat::Pmx,
            &bytes,
            &BTreeMap::new(),
            false,
            Some(root.join("model.pmx").to_str().expect("path")),
        )
        .expect("filesystem resolver imports");
        let pmx = imported.pmx.expect("pmx");
        assert!(pmx.textures[0].resolved, "the sibling texture resolves through the asset directory");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pmx_rejects_foreign_magic_and_truncated_input() {
        let bytes = pmx_encode(&PmxFixture::default());
        assert!(import_asset(AssetFormat::Pmx, b"NOTPMX bytes").is_err());
        assert!(import_asset(AssetFormat::Pmx, &bytes[..4]).is_err());
        assert!(import_asset(AssetFormat::Pmx, &bytes[..bytes.len() / 2]).is_err());
    }

    // ---------- STL fixture writer (one hand-written binary facet) ----------

    fn stl_binary_one_triangle() -> Vec<u8> {
        let mut buf = Vec::with_capacity(84 + 50);
        buf.extend_from_slice(&[0u8; 80]); // 80-byte header
        buf.extend_from_slice(&1u32.to_le_bytes()); // facet count
        for value in [0.0f32, 0.0, 1.0, 0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 0.0, 10.0, 0.0] {
            buf.extend_from_slice(&value.to_le_bytes());
        }
        buf.extend_from_slice(&0u16.to_le_bytes()); // attribute byte count
        buf
    }

    #[test]
    fn stl_binary_and_ascii_import_through_the_shared_channel() {
        let binary = stl_binary_one_triangle();
        let imported = import_asset(AssetFormat::Stl, &binary).expect("binary stl imports");
        assert_eq!(imported.report.faces, 1);
        assert_eq!(imported.report.vertices, 3);

        let ascii = "solid plate\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 20 0 0\nvertex 0 20 0\nendloop\nendfacet\nendsolid plate\n";
        let imported = import_asset(AssetFormat::Stl, ascii.as_bytes()).expect("ascii stl imports");
        assert_eq!(imported.report.faces, 1);
        assert_eq!(imported.report.vertices, 3);
    }

    #[test]
    fn stl_rejects_non_stl_and_truncated_input() {
        assert!(import_asset(AssetFormat::Stl, b"plain text, not a mesh").is_err());
        let binary = stl_binary_one_triangle();
        assert!(import_asset(AssetFormat::Stl, &binary[..20]).is_err());
    }

    // ---------- MQO fixture ----------

    #[test]
    fn mqo_imports_two_objects_and_a_shared_material() {
        let text = "Metasequoia Ver 3.0\n\
            Material \"brass\"\n\
            color 0.8 0.4 0.2\n\
            alpha 0.5\n\
            Object \"cube\"\n\
            vertex 3\n\
            0 0 0\n\
            10 0 0\n\
            0 10 0\n\
            face 1\n\
            3 0 1 2 m0\n\
            Object \"lid\"\n\
            vertex 3\n\
            0 0 0\n\
            20 0 0\n\
            0 20 0\n\
            face 1\n\
            3 0 1 2 m0\n\
            Eof\n";
        let imported = import_asset(AssetFormat::Mqo, text.as_bytes()).expect("mqo imports");
        assert_eq!(imported.report.definitions, 2);
        assert_eq!(imported.report.objects, 2);
        assert_eq!(imported.report.vertices, 6);
        assert_eq!(imported.report.faces, 2);
    }

    #[test]
    fn mqo_refuses_a_non_mqo_header() {
        let error = import_asset(AssetFormat::Mqo, "plain text, not a mesh".as_bytes()).expect_err("not mqo");
        assert_eq!(error.code(), "invalid_input");
    }

    // ---------- OBJ + MTL companion resources ----------

    #[test]
    fn obj_mtl_imports_color_opacity_and_diffuse_map() {
        let obj = "o lid\nmtllib materials.mtl\nv 0 0 0\nv 10 0 0\nv 10 10 0\nv 0 10 0\nvt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\nusemtl brass\nf 1/1 2/2 3/3 4/4\n";
        let mtl = "newmtl brass\nKd 0.8 0.4 0.2\nd 0.5\nmap_Kd textures/brass.png\n";
        let png = pmx_png_stub();
        let mut resources = BTreeMap::new();
        resources.insert("materials.mtl".to_owned(), mtl.as_bytes().to_vec());
        resources.insert("textures/brass.png".to_owned(), png.clone());
        let imported = import_asset_with_strictness(AssetFormat::Obj, obj.as_bytes(), &resources, false, None).expect("obj with mtl");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.materials, 2, "the neutral slot plus brass");

        // Without any companion resource or source path the legacy OBJ path keeps
        // ignoring the mtllib name and does not resolve the texture.
        let legacy = import_asset(AssetFormat::Obj, obj.as_bytes()).expect("legacy obj");
        assert!(legacy.report.warnings.is_empty(), "{:?}", legacy.report.warnings);
    }

    #[test]
    fn obj_mtl_refuses_a_missing_library() {
        let obj = "o lid\nmtllib materials.mtl\nv 0 0 0\nv 10 0 0\nv 10 10 0\nf 1 2 3\n";
        let error =
            import_asset_with_strictness(AssetFormat::Obj, obj.as_bytes(), &BTreeMap::new(), false, Some("model.obj"))
                .expect_err("missing mtl");
        assert!(error.message.contains("materials.mtl"), "{}", error.message);
    }

    // ---------- standalone glTF external buffer ----------

    fn gltf_positions_bin() -> Vec<u8> {
        let mut bin = Vec::new();
        for value in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
            bin.extend_from_slice(&value.to_le_bytes());
        }
        bin
    }

    #[test]
    fn standalone_gltf_imports_the_external_buffer() {
        let bin = gltf_positions_bin();
        let json = "{\"asset\":{\"version\":\"2.0\"},\"scene\":0,\"scenes\":[{\"nodes\":[0]}],\
            \"nodes\":[{\"mesh\":0}],\"meshes\":[{\"primitives\":[{\"attributes\":{\"POSITION\":0}}]}],\
            \"accessors\":[{\"bufferView\":0,\"componentType\":5126,\"count\":3,\"type\":\"VEC3\",\"min\":[0,0,0],\"max\":[1,1,0]}],\
            \"bufferViews\":[{\"buffer\":0,\"byteOffset\":0,\"byteLength\":36,\"target\":34962}],\
            \"buffers\":[{\"uri\":\"mesh.bin\",\"byteLength\":36}]}";
        let mut resources = BTreeMap::new();
        resources.insert("mesh.bin".to_owned(), bin);
        let imported = import_asset_with_strictness(AssetFormat::Gltf, json.as_bytes(), &resources, false, None).expect("external gltf");
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);

        // A missing external buffer is a stable error, not a silent empty mesh.
        let missing = import_asset_with_strictness(AssetFormat::Gltf, json.as_bytes(), &BTreeMap::new(), false, None);
        assert!(missing.is_err());
    }

    // ---------- PMD minimal fixture ----------

    fn pmd_fixed(len: usize, text: &str) -> Vec<u8> {
        let mut bytes = vec![0u8; len];
        let raw = text.as_bytes();
        bytes[..raw.len()].copy_from_slice(&raw[..raw.len().min(len)]);
        bytes
    }

    fn pmd_encode() -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"Pmd");
        buf.extend_from_slice(&1.0f32.to_le_bytes());
        buf.extend_from_slice(&pmd_fixed(20, "model"));
        buf.extend_from_slice(&pmd_fixed(256, "comment"));

        buf.extend_from_slice(&3i32.to_le_bytes());
        for (position, uv) in [
            ([0.0f32, 0.0, 0.0], [0.0f32, 0.0]),
            ([1.0, 0.0, 0.0], [1.0, 0.0]),
            ([0.0, 1.0, 0.0], [0.0, 1.0]),
        ] {
            for component in position {
                buf.extend_from_slice(&component.to_le_bytes());
            }
            for component in [0.0f32, 0.0, 1.0] {
                buf.extend_from_slice(&component.to_le_bytes());
            }
            for component in uv {
                buf.extend_from_slice(&component.to_le_bytes());
            }
            buf.extend_from_slice(&(-1i16).to_le_bytes());
            buf.extend_from_slice(&(-1i16).to_le_bytes());
            buf.push(100);
            buf.push(0);
        }

        buf.extend_from_slice(&3i32.to_le_bytes());
        for corner in [0u16, 1, 2] {
            buf.extend_from_slice(&corner.to_le_bytes());
        }

        buf.extend_from_slice(&1i32.to_le_bytes());
        for component in [0.2f32, 0.3, 0.4, 1.0] {
            buf.extend_from_slice(&component.to_le_bytes());
        }
        for component in [0.1f32, 0.1, 0.1] {
            buf.extend_from_slice(&component.to_le_bytes());
        }
        buf.extend_from_slice(&1.0f32.to_le_bytes());
        for component in [0.05f32, 0.05, 0.05] {
            buf.extend_from_slice(&component.to_le_bytes());
        }
        buf.extend_from_slice(&pmd_fixed(200, "tex/a.png"));
        buf.extend_from_slice(&pmd_fixed(200, ""));
        buf.push(0); // sphere mode
        buf.push(0); // toon
        buf.push(0); // edge
        buf.push(0); // membrane
        buf.extend_from_slice(&1i32.to_le_bytes()); // face count
        buf.extend_from_slice(&0i16.to_le_bytes()); // bone count
        buf
    }

    #[test]
    fn pmd_static_imports_vertices_faces_and_material() {
        let bytes = pmd_encode();
        let mut resources = BTreeMap::new();
        resources.insert("tex/a.png".to_owned(), pmx_png_stub());
        let imported = import_asset_with_strictness(AssetFormat::Pmd, &bytes, &resources, false, None).expect("pmd imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
        assert_eq!(imported.report.materials, 2, "the neutral slot plus the PMD material");
    }

    #[test]
    fn pmd_rejects_foreign_magic_and_truncated_input() {
        let bytes = pmd_encode();
        assert!(import_asset(AssetFormat::Pmd, b"NOTPMD bytes").is_err());
        assert!(import_asset(AssetFormat::Pmd, &bytes[..8]).is_err());
        assert!(import_asset(AssetFormat::Pmd, &bytes[..bytes.len() / 2]).is_err());
    }

    // ---------- FBX minimal ASCII fixture ----------

    #[test]
    fn fbx_ascii_static_imports_the_geometry() {
        let text = "; FBX 7.3.0 project file\nFBXHeaderExtension:  {\n}\nObjects:  {\n    Geometry: 200, \"Box\", \"\" {\n        Vertices: * { a: 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0 }\n        PolygonVertexIndex: * { a: 0, 1, 2 }\n    }\n}\nConnections:  {\n    C: \"OO\", 200, 100, \"\" {\n    }\n}\n";
        let imported = import_asset_with_strictness(AssetFormat::Fbx, text.as_bytes(), &BTreeMap::new(), false, None).expect("fbx ascii imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
    }

    #[test]
    fn fbx_bind_pose_and_package_texture_survive_reopening_and_move_the_same_mesh() {
        let source = r#"; FBX 7.3.0 project file
Objects: {
    Model: 10, "Mesh", "Mesh" {
    }
    Model: 20, "Root", "LimbNode" {
    }
    Geometry: 30, "Triangle", "Mesh" {
        Vertices: *9 { a: 0.0,0.0,0.0, 1.0,0.0,0.0, 0.0,1.0,0.0 }
        PolygonVertexIndex: *3 { a: 0,1,-3 }
    }
    Deformer: 40, "Linear Skin", "Skin" {
        SkinningType: "Linear"
    }
    Deformer: 50, "Root Cluster", "Cluster" {
        Mode: "Total1"
        Indexes: *3 { a: 0,1,2 }
        Weights: *3 { a: 1.0,1.0,1.0 }
        Transform: *16 { a: 1.0,0.0,0.0,0.0, 0.0,1.0,0.0,0.0, 0.0,0.0,1.0,0.0, 3.0,0.0,0.0,1.0 }
        TransformLink: *16 { a: 1.0,0.0,0.0,0.0, 0.0,1.0,0.0,0.0, 0.0,0.0,1.0,0.0, 2.0,0.0,0.0,1.0 }
    }
    Deformer: 51, "Empty cluster", "Cluster" {
        Mode: "Additive"
    }
    Pose: 60, "BindPose", "BindPose" {
        PoseNode: {
            Node: 10
            Matrix: *16 { a: 1.0,0.0,0.0,0.0, 0.0,1.0,0.0,0.0, 0.0,0.0,1.0,0.0, 5.0,0.0,0.0,1.0 }
        }
    }
    Material: 70, "Source surface", "" {
    }
    Texture: 80, "Source color", "" {
        RelativeFilename: "../Textures/色.png"
    }
}
Connections: {
    C: "OO", 30, 10, "" {
    }
    C: "OO", 40, 30, "" {
    }
    C: "OO", 50, 40, "" {
    }
    C: "OO", 51, 40, "" {
    }
    C: "OO", 20, 51, "" {
    }
    C: "OO", 20, 50, "" {
    }
    C: "OO", 70, 10, "" {
    }
    C: "OP", 80, 70, "DiffuseColor" {
    }
}
"#;
        let rgba = [40, 80, 160, 127];
        let png = data_binary_png::encode_png(1, 1, &rgba).unwrap();
        let resources = BTreeMap::from([("Textures/色.png".into(), png)]);
        let imported = import_asset_with_entry(AssetFormat::Fbx, source.as_bytes(), &resources, false, None, Some("Models/馬.fbx")).unwrap();
        assert_eq!((imported.report.joints, imported.report.textures), (1, 1), "{:?}", imported.report.warnings);
        let mut doc = decode_document(&imported.document).unwrap();
        let texture = &doc.textures()[0];
        assert_eq!(crate::decode_texture("source.png", &texture.bytes).unwrap().rgba.as_slice(), &rgba);
        assert_eq!(doc.materials()[1].alpha_mode, media_mesh::MaterialAlphaMode::Blend);
        assert_eq!(doc.objects()[0].transform.t, [50., 0., 0.]);
        assert_eq!(doc.skeleton().unwrap().joints()[0].head, [20., 0., 0.]);
        assert_eq!(doc.definitions()[0].weights.len(), 3);
        let clip = media_mesh::ClipRecord {
            fbx_motion: None,
            vmd_motion: None,
            timed_motion: None,
            binary_expression: false,
            expression_overrides: None,
            material_poses: Vec::new(),
            name: "turn".into(), length: 2, window: None, loop_mode: Default::default(), translations: vec![], morphs: vec![], objects: vec![],
            tracks: vec![media_mesh::RotationTrack { joint: "Root".into(), keys: [0, 2].into_iter().map(|at| media_mesh::RotationKey {
                at, axis: [0.,0.,1.], degrees: at as f32 * 45., ease: Default::default(), curve: None,
            }).collect() }],
        };
        doc.add_clip(clip).unwrap();
        let doc = decode_document(&doc.to_json().unwrap()).unwrap();
        for (frame, expected) in [(0., [50.,0.,0.]), (2., [20.,30.,0.])] {
            let view = doc.evaluated_view(&doc.evaluate_clip("turn", frame).unwrap()).unwrap();
            let point = view.definition_mesh(view.objects()[0].definition).unwrap().position(media_mesh::VertexId(0)).unwrap();
            assert!(geometry::distance3(point, expected) < 1e-4, "{point:?}");
        }
        let action = r#"; FBX 7.3.0 project file
Objects: {
    Model: 802, "Root", "LimbNode" {
    }
    AnimationStack: 803, "Take", "" {
        Properties70: {
            P: "LocalStart", "KTime", "Time", "", 0
            P: "LocalStop", "KTime", "Time", "", 46186158000
        }
    }
    AnimationLayer: 804, "Base", "" {
    }
    AnimationCurveNode: 805, "T", "" {
    }
    AnimationCurve: 806, "TX", "" {
        KeyTime: *2 { a: 0, 46186158000 }
        KeyValueFloat: *2 { a: 2.0, 10.0 }
        KeyAttrFlags: *1 { a: 4 }
        KeyAttrDataFloat: *4 { a: 0.0, 0.0, 0.0, 0.0 }
        KeyAttrRefCount: *1 { a: 2 }
    }
}
Connections: {
    C: "OO", 804, 803, ""
    C: "OO", 805, 804, ""
    C: "OP", 805, 802, "Lcl Translation"
    C: "OP", 806, 805, "d|X"
}
"#;
        let mut doc = decode_document(&imported.document).unwrap();
        let clip = prepare_fbx_clip(&imported.document, source.as_bytes(), action.as_bytes(), "original", Some("Take")).unwrap();
        assert_eq!(clip.length, 30);
        doc.add_clip(clip).unwrap();
        let mut records = doc.skeleton_records();
        records[0].head[0] += 1.0;
        assert!(doc.set_skeleton(&records).is_err());
        let doc = decode_document(&doc.to_json().unwrap()).unwrap();
        let state = doc.evaluate_clip_at_rate("original", 6.0, Some(24.0)).unwrap();
        let world = state.joint_world().unwrap().unwrap();
        assert!((world[0].t[0] - 40.).abs() < 1e-4);
        let view = doc.evaluated_view(&state).unwrap();
        let point = view.definition_mesh(view.objects()[0].definition).unwrap().position(media_mesh::VertexId(0)).unwrap();
        assert!(geometry::distance3(point, [70., 0., 0.]) < 1e-4, "{point:?}");
        assert!(prepare_fbx_clip(&imported.document, source.as_bytes(), action.replace("\"Root\"", "\"Wrong\"").as_bytes(), "unbound", None).is_err());
        let nonlinear = source.replace("SkinningType: \"Linear\"", "SkinningType: \"DualQuaternion\"");
        let preview = import_asset_with_entry(AssetFormat::Fbx, nonlinear.as_bytes(), &resources, false, None, Some("Models/馬.fbx")).unwrap();
        assert_eq!(preview.report.joints, 0);
        assert!(preview.report.warnings.iter().any(|warning| warning.contains("DualQuaternion")));
    }


    #[test]
    fn fbx_shape_channel_defaults_and_corner_normals_survive_round_trip() {
        let source = r#"; FBX 7.3.0 project file
Objects: {
    Geometry: 10, "Face", "Mesh" {
        Vertices: *9 { a: 0.0,0.0,0.0, 1.0,0.0,0.0, 0.0,1.0,0.0 }
        PolygonVertexIndex: *3 { a: 0,1,-3 }
        LayerElementNormal: 0 {
            MappingInformationType: "ByPolygonVertex"
            ReferenceInformationType: "Direct"
            Normals: *9 { a: 0.0,0.0,1.0, 0.0,0.0,1.0, 0.0,0.0,1.0 }
        }
    }
    Deformer: 20, "Shapes", "BlendShape" {
    }
    Deformer: 30, "Blink", "BlendShapeChannel" {
        DeformPercent: 25.0
        FullWeights: *1 { a: 50.0 }
    }
    Geometry: 40, "Target name", "Shape" {
        Indexes: *1 { a: 0 }
        Vertices: *3 { a: 0,4,0 }
        Normals: *3 { a: 0,2,0 }
    }
}
Connections: {
    C: "OO", 20, 10
    C: "OO", 30, 20
    C: "OO", 40, 30
}
"#;
        let load = |source: &str| import_asset(AssetFormat::Fbx, source.as_bytes());
        let model = load(source).unwrap();
        let doc = decode_document(&model.document).unwrap();
        let definition = &doc.definitions()[0];
        assert!(!model.report.warnings.iter().any(|warning| warning.contains("not evaluated")));
        assert_eq!(definition.morphs[0].name, "Blink");
        assert_eq!(definition.morphs[0].weight, 0.5);
        let mesh = doc.evaluated_mesh(definition.id).unwrap().unwrap();
        assert_eq!(mesh.position(media_mesh::VertexId(0)), Some([0., 2., 0.]));
        let face = mesh.faces().next().unwrap().id;
        let root = 0.5f32.sqrt();
        assert!(geometry::distance3(mesh.corner_normal(face, 0).unwrap(), [0., root, root]) < 1e-6);
        assert_eq!(mesh.corner_normal(face, 1), Some([0., 0., 1.]));
        assert!(load(&source.replace("Indexes: *1 { a: 0 }", "Indexes: *1 { a: 7 }")).is_err());
    }

    #[test]
    fn fbx_rejects_a_foreign_header() {
        assert!(import_asset(AssetFormat::Fbx, b"not an fbx at all, just text padding").is_err());
    }

    #[test]
    fn unknown_format_error_lists_the_i4_formats() {
        let error = AssetFormat::parse("xyz").expect_err("an unknown format is refused");
        assert!(error.message.contains("dae"), "{}", error.message);
        assert!(error.message.contains("gltf"), "{}", error.message);
        assert!(error.message.contains("stl"), "{}", error.message);
        assert!(error.message.contains("mqo"), "{}", error.message);
        assert!(error.message.contains("pmd"), "{}", error.message);
        assert!(error.message.contains("fbx"), "{}", error.message);
        assert!(error.message.contains("vrm"), "{}", error.message);
        assert!(error.message.contains("vmd"), "{}", error.message);
        assert!(error.message.contains("vpd"), "{}", error.message);
    }

    // ---------- VRM sidecar over a GLB carrier ----------

    fn vrm_glb_carrier(embedded: bool) -> (Vec<u8>, BTreeMap<String, Vec<u8>>) {
        let json = r#"{
          "asset": { "version": "2.0" },
          "extensions": {
            "VRM": {
              "meta": { "name": "Test", "version": "1.0", "authors": ["A"], "thumbnailImage": 0 },
              "humanoid": { "humanoidBones": [{ "bone": "hips", "node": 0 }] },
              "expressions": { "preset": { "aa": { "meshes": [{ "mesh": 0, "blendShapeIndex": 0 }] } } },
              "lookAt": { "type": "headBone", "offsetFromHeadBone": [0, 0.1, 0], "rangeHorizontalInner": 10 },
              "springBone": { "boneGroups": [{ "name": "hair", "bones": [1], "colliderGroups": [0] }] }
            }
          },
          "scenes": [{ "nodes": [0] }],
          "nodes": [{ "mesh": 0 }],
          "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0 } }] }],
          "accessors": [{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0] }],
          "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": 36, "target": 34962 }],
          "buffers": [{ "uri": "mesh.bin", "byteLength": 36 }]
        }"#;
        let bin: Vec<u8> = [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
            .into_iter().flat_map(f32::to_le_bytes).collect();
        if embedded {
            let json = json.replace(r#""uri": "mesh.bin", "#, "");
            (data_binary_glb::write(json.as_bytes(), &bin).expect("glb carrier"), BTreeMap::new())
        } else {
            (data_binary_glb::write(json.as_bytes(), &[]).expect("glb carrier"), BTreeMap::from([("mesh.bin".into(), bin)]))
        }
    }

    #[test]
    fn vrm_import_keeps_the_sidecar_facts() {
        let (glb, resources) = vrm_glb_carrier(false);
        let imported = import_asset_with_strictness(AssetFormat::Vrm, &glb, &resources, false, None).expect("vrm imports");
        let vrm = imported.vrm.expect("vrm sidecar attached");
        assert_eq!(vrm.schema, "1.0");
        assert_eq!(vrm.name.as_deref(), Some("Test"));
        assert_eq!(vrm.authors, vec!["A"]);
        assert_eq!(vrm.humanoid_bones, 1);
        assert_eq!(vrm.expressions, 1);
        assert!(vrm.has_look_at);
        assert_eq!(vrm.spring_bone_groups, 1);
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
    }

    #[test]
    fn vrm_reads_the_embedded_bin_without_companion_files() {
        let (glb, _) = vrm_glb_carrier(true);
        let embedded = import_asset(AssetFormat::Vrm, &glb).expect("self-contained VRM imports");
        let (external, resources) = vrm_glb_carrier(false);
        let external = import_asset_with_resources(AssetFormat::Vrm, &external, &resources).expect("external VRM imports");
        assert_eq!(embedded.document, external.document);
        assert_eq!(embedded.vrm, external.vrm);
        assert_eq!(embedded.report.faces, 1);
    }

    #[test]
    fn legacy_material_expression_resolves_exact_source_name_and_is_atomic() {
        let (carrier, _) = vrm_glb_carrier(true);
        let carrier = data_binary_glb::read(&carrier).unwrap();
        let mut json: serde_json::Value = serde_json::from_slice(carrier.json).unwrap();
        json["materials"] = serde_json::json!([{ "name": "Face" }]);
        json["meshes"][0]["primitives"][0]["material"] = serde_json::json!(0);
        json["extensions"]["VRM"] = serde_json::json!({
            "specVersion":"0.0", "materialProperties":[{"name":"Face","shader":"VRM/MToon",
                "floatProperties":{"_OutlineWidthMode":1,"_OutlineWidth":0.1},
                "vectorProperties":{"_MainTex":[0.125,0.25,1.25,1.5]}}],
            "blendShapeMaster":{"blendShapeGroups":[{"name":"Tint","materialValues":[
                {"materialName":"Face","propertyName":"_Color","targetValue":[0.5,0.25,1,0.75]},
                {"materialName":"Face","propertyName":"_EmissionColor","targetValue":[2,0.125,0,1]},
                {"materialName":"Face","propertyName":"_OutlineColor","targetValue":[0,1,0,1]},
                {"materialName":"Face","propertyName":"_MainTex_ST_S","targetValue":[0.5,0,0.375,0]},
                {"materialName":"Face","propertyName":"_MainTex_ST_T","targetValue":[0,2,0,-0.25]}
            ]}]}
        });
        let make = |json: &serde_json::Value| data_binary_glb::write(json.to_string().as_bytes(), carrier.binary.unwrap()).unwrap();
        let imported = import_asset_with_strictness(AssetFormat::Vrm, &make(&json), &BTreeMap::new(), true, None).unwrap();
        let doc = media_mesh::MeshDocument::from_json(&imported.document).unwrap();
        let clip = doc.clip("VRM:Tint").unwrap();
        let slot = usize::from(clip.material_poses[0].slot);
        let state = doc.evaluate_clip("VRM:Tint", 0.).unwrap();
        let pose = doc.evaluated_view(&state).unwrap();
        let surface = &pose.materials()[slot];
        let [r,g,b,a] = surface.linear_base_color();
        assert!((r - 0.21404114).abs() < 1e-6 && (g - 0.05087609).abs() < 1e-6);
        assert_eq!((b, a), (1.0, 0.75));
        assert_eq!(surface.emission.unwrap().color, [2., 0.125, 0.]);
        assert_eq!(surface.mtoon.unwrap().outline.unwrap().color, [0., 1., 0.]);
        assert_eq!(surface.uv_transform.unwrap().apply([0.25, 0.75]), [0.5, 1.25]);
        assert_ne!(doc.materials()[slot].linear_base_color(), surface.linear_base_color());
        assert_ne!(doc.materials()[slot].uv_transform, surface.uv_transform);

        let mut bad = json.clone();
        bad["materials"].as_array_mut().unwrap().push(serde_json::json!({ "name": "Face" }));
        let bytes = make(&bad);
        let import = |strict| import_asset_with_strictness(AssetFormat::Vrm, &bytes, &BTreeMap::new(), strict, None);
        assert!(import(true).err().unwrap().message.contains("ambiguous"));
        let preview = import(false).unwrap();
        assert_eq!(preview.report.animations, 0);
        assert!(preview.vrm.unwrap().losses.iter().any(|loss| loss.contains("Tint") && loss.contains("ambiguous")));
        assert!(media_mesh::MeshDocument::from_json(&preview.document).unwrap().clip("VRM:Tint").is_none());

        let mut partial = json;
        let binds = partial["extensions"]["VRM"]["blendShapeMaster"]["blendShapeGroups"][0]["materialValues"].as_array_mut().unwrap();
        binds.pop();
        let imported = import_asset(AssetFormat::Vrm, &make(&partial)).unwrap();
        let textureless = media_mesh::MeshDocument::from_json(&imported.document).unwrap();
        let uv = textureless.clip("VRM:Tint").unwrap().material_poses[0].uv_transform.unwrap();
        let rest_uv = textureless.materials()[slot].uv_transform.unwrap();
        assert_eq!(rest_uv.apply([0.25, 0.25]), [0.4375, 0.625]);
        assert_eq!(uv.apply([0.25, 0.25]), [0.5, 0.625]);

        partial["images"] = serde_json::json!([{ "uri": "mask.png" }]);
        partial["textures"] = serde_json::json!([{ "source": 0 }]);
        partial["extensions"]["VRM"]["materialProperties"][0]["textureProperties"] =
            serde_json::json!({"_MainTex":0,"_OutlineWidthTexture":0});
        let resources = BTreeMap::from([("mask.png".to_owned(), pmx_png_stub())]);
        let imported = import_asset_with_resources(AssetFormat::Vrm, &make(&partial), &resources).unwrap();
        let textured = media_mesh::MeshDocument::from_json(&imported.document).unwrap();
        let posed = textured.evaluated_view(&textured.evaluate_clip("VRM:Tint", 0.).unwrap()).unwrap();
        for (material, expected_uv) in [(&textured.materials()[slot], rest_uv), (&posed.materials()[slot], uv)] {
            let mask = material.mtoon.unwrap().outline.unwrap().mask.unwrap();
            assert!(mask.legacy_red);
            assert_eq!(material.texture, Some(mask.texture));
            assert_eq!(material.uv_transform, Some(expected_uv));
            // Outline mask transforms use top-left UV: v=.75 corresponds to bottom-left v=.25.
            let [u, v] = mask.transform.apply([0.25, 0.75]);
            assert_eq!([u, 1.0 - v], expected_uv.apply([0.25, 0.25]));
        }
    }

    #[test]
    fn vrm10_binds_a_custom_expression_by_source_node_and_morph_index() {
        let json = serde_json::json!({
            "asset": { "version": "2.0" },
            "extensions": { "VRMC_vrm": { "specVersion": "1.0", "expressions": {
                "custom": { "upperLip": { "morphTargetBinds": [{ "node": 2, "index": 0, "weight": 0.25 }] } },
                "preset": { "happy": { "morphTargetBinds": [{ "node": 1, "index": 0, "weight": 0.6 }],
                    "materialColorBinds": [{ "material": 0, "type": "color", "targetValue": [1,0,0,0.5] },
                        { "material": 0, "type": "emissionColor", "targetValue": [0,0.25,0.5,0] },
                        { "material": 0, "type": "shadeColor", "targetValue": [0.25,0.5,0.75,1] }],
                    "textureTransformBinds": [{ "material": 0, "offset": [0.25,0.125] }] },
                    "blink": { "textureTransformBinds": [{ "material": 0, "scale": [0.5,0.25] }] } }
            } } },
            "scenes": [{ "nodes": [0, 2, 1] }],
            "nodes": [{ "name": "Parent" }, { "name": "Same", "mesh": 0 }, { "name": "Same", "mesh": 1 }],
            "materials": [{ "name": "default", "pbrMetallicRoughness": {
                "baseColorFactor": [0.4793202,0.4793202,0.5088813,1]
            }, "emissiveFactor": [0.1,0.2,0.3],
            "extensions": { "KHR_materials_unlit": {}, "KHR_materials_emissive_strength": { "emissiveStrength": 2 },
                "VRMC_materials_mtoon": { "specVersion": "1.0", "shadeColorFactor": [0.1,0.2,0.3], "shadingToonyFactor": 1 } } }],
            "meshes": [
                { "primitives": [{ "attributes": { "POSITION": 0 }, "material": 0, "targets": [{ "POSITION": 1 }] }] },
                { "primitives": [{ "attributes": { "POSITION": 0 }, "targets": [{ "POSITION": 1 }] }] }
            ],
            "accessors": [
                { "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0,0,0], "max": [1,1,0] },
                { "bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0,0,0], "max": [0,0,1] }
            ],
            "bufferViews": [{ "buffer": 0, "byteLength": 36 }, { "buffer": 0, "byteOffset": 36, "byteLength": 36 }],
            "buffers": [{ "byteLength": 72 }]
        });
        let bin: Vec<_> = [0.0f32, 0., 0., 1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0., 0., 0., 0.]
            .into_iter().flat_map(f32::to_le_bytes).collect();
        let make = |json: &serde_json::Value| data_binary_glb::write(json.to_string().as_bytes(), &bin).unwrap();
        let imported = import_asset(AssetFormat::Vrm, &make(&json)).expect("VRM pose");
        assert_eq!(imported.report.animations, 3);
        let doc = media_mesh::MeshDocument::from_json(&imported.document).expect("reopen");
        let pose = doc.clip("VRM:upperLip").unwrap();
        assert_eq!(pose.name, "VRM:upperLip");
        let target = doc.definitions().iter().find(|definition| definition.name == "mesh-1").unwrap();
        assert_eq!(pose.morphs[0].definition, target.id.0);
        assert_eq!(pose.morphs[0].keys[0].weight, 0.25);
        let happy = doc.clip("VRM:happy").unwrap();
        let slot = usize::from(happy.material_poses[0].slot);
        // Explicit material 0 must not alias the carrier's implicit default.
        assert_ne!(slot, 0);
        assert_eq!(doc.materials()[slot].emission.unwrap().strength, 2.0);
        let acted = doc.evaluated_view(&doc.evaluate_clip("VRM:happy", 0.0).unwrap()).unwrap();
        let surface = &acted.materials()[slot];
        assert_eq!(surface.base_color_factor, Some([1., 0., 0., 0.5]));
        assert_eq!(surface.emission.unwrap().color, [0., 0.25, 0.5]);
        assert_eq!(surface.mtoon.unwrap().shade_color, [0.25, 0.5, 0.75]);
        assert_eq!(doc.materials()[slot].mtoon.unwrap().shade_color, [0.1, 0.2, 0.3]);
        assert_eq!(surface.emission.unwrap().strength, 2.0);
        assert_eq!(surface.uv_transform.unwrap().apply([0.125, 0.5]), [0.375, 0.375]);
        assert_ne!(doc.materials()[slot].base_color_factor, surface.base_color_factor);
        assert_eq!(doc.materials()[slot].uv_transform, None);
        let blink = doc.clip("VRM:blink").unwrap();
        assert!(blink.morphs.is_empty());
        assert_eq!(blink.material_poses[0].uv_transform.unwrap().apply([0.125, 0.5]), [0.0625, 0.875]);
        assert!(open3d_animation::skeletal::glb_animation(happy, None).unwrap_err().message.contains("material pose"));

        let mut bad = json.clone();
        bad["extensions"]["VRMC_vrm"]["expressions"]["preset"]["happy"]["materialColorBinds"][0]["material"] = serde_json::json!(99);
        let bytes = make(&bad);
        assert!(import_asset_with_strictness(AssetFormat::Vrm, &bytes, &BTreeMap::new(), true, None).is_err());
        let preview = import_asset_with_strictness(AssetFormat::Vrm, &bytes, &BTreeMap::new(), false, None).unwrap();
        assert_eq!(preview.report.animations, 2);
        assert!(preview.vrm.unwrap().losses.iter().any(|loss| loss.contains("happy") && loss.contains("material 99")));

        let mut shared = json;
        shared["nodes"][1]["mesh"] = serde_json::json!(1);
        let bytes = make(&shared);
        assert!(import_asset_with_strictness(AssetFormat::Vrm, &bytes, &BTreeMap::new(), true, None).is_err());
        let preview = import_asset_with_strictness(AssetFormat::Vrm, &bytes, &BTreeMap::new(), false, None).unwrap();
        assert_eq!(preview.report.animations, 1);
        assert!(preview.vrm.unwrap().losses.iter().any(|loss| loss.contains("shares a morph definition")));
    }

    #[test]
    fn scene_format_names_roundtrip() {
        for (label, expected) in [
            ("blend", AssetFormat::Blend),
            ("ma", AssetFormat::MayaAscii),
            ("mb", AssetFormat::MayaBinary),
            ("unitypackage", AssetFormat::UnityPackage),
            ("max", AssetFormat::Max),
            ("c4d", AssetFormat::C4d),
            ("dae", AssetFormat::Collada),
        ] {
            assert_eq!(AssetFormat::parse(label).expect(label), expected);
        }
    }

    #[test]
    fn vrm_0x_sidecar_keeps_colliders_first_person_and_mtoon() {
        let json = r#"{
          "extensions": {
            "VRMMeta": { "title": "Legacy", "author": "Z" },
            "VRMHumanoid": { "bones": [{ "bone": "hips", "node": 0 }] },
            "VRMSpringBone": { "springBoneGroups": [{ "bones": [2], "colliders": [
              { "node": 3, "shape": { "sphere": { "offset": [0, 1, 0], "radius": 0.2 } } },
              { "node": 4, "shape": { "capsule": { "offset": [0, 0, 0], "radius": 0.1, "height": 1.0, "direction": [0, 1, 0] } } }
            ] }] },
            "VRMFirstPerson": { "firstPersonBone": 5, "firstPersonBoneOffset": [0, 0.1, 0], "firstPersonMesh": [{ "mesh": 6, "firstPersonFlag": "Auto" }] }
          },
          "materials": [{ "extensions": { "VRMC_materials_mtoon": { "shadeTexture": 2, "outlineWidth": 0.02, "rimLightingMix": 0.3, "emissiveColor": [0.1, 0.1, 0.1] } } }]
        }"#;
        let vrm = import_vrm_sidecar(json).expect("vrm 0.x sidecar parses");
        assert_eq!(vrm.schema, "0.x");
        assert_eq!(vrm.colliders, 2);
        assert!(vrm.has_first_person);
        let first = vrm.first_person.expect("first person retained");
        assert_eq!(first.bone, Some(5));
        assert_eq!(first.mesh_flags, vec![(6, "Auto".to_owned())]);
        assert_eq!(vrm.mtoon_materials, 1);
        let mtoon = &vrm.mtoon[0];
        assert_eq!(mtoon.shade_texture, Some(2));
        assert_eq!(mtoon.outline_width, Some(0.02));
        assert_eq!(mtoon.rim_lighting_mix, Some(0.3));
        assert_eq!(mtoon.emissive_color, Some([0.1, 0.1, 0.1]));
    }

    #[test]
    fn maya_ascii_places_triangle_under_the_authored_parent() {
        let source = br#"//Maya ASCII 2023 scene
createNode transform -n "root";
setAttr ".t" -type "double3" 1 2 3;
createNode mesh -n "surface" -p "root";
setAttr ".vt[0:2]" -type "float3" 0 0 0 1 0 0 0 1 0;
setAttr ".ed[0:2]" 0 1 0 2 1 0 2 0 0;
setAttr ".fc[0]" -type "polyFaces" f 3 0 -2 2;
"#;
        let result = import_asset(AssetFormat::MayaAscii, source).expect("triangle");
        assert_eq!(result.report.objects, 1);
        assert_eq!(result.report.faces, 1);
        let scene = result.scene.unwrap();
        assert!(scene.evaluable);
        assert!(!scene.complete);
        let doc = media_mesh::MeshDocument::from_json(&result.document).expect("reopen");
        assert_eq!(doc.objects()[0].transform.t, [10., 20., 30.]);
    }

    #[test]
    fn maya_ascii_diffuse_follows_the_exact_whole_mesh_binding() {
        let source = r#"//Maya ASCII 2023 scene
createNode mesh -n "surface";
setAttr ".vt[0:2]" -type "float3" 0 0 0 1 0 0 0 1 0;
setAttr ".ed[0:2]" 0 1 0 2 1 0 2 0 0;
setAttr ".fc[0]" -type "polyFaces" f 3 0 -2 2;
createNode shadingEngine -n "faceSG";
createNode phong -n "facePhong";
setAttr ".dc" 0.5;
setAttr ".c" -type "float3" 0.1 0.2 0.3;
createNode file -n "faceFile";
setAttr ".ftn" -type "string" "X:/original/paint/face.png";
connectAttr "surface.iog[0]" "faceSG.dsm[0]";
connectAttr "facePhong.oc" "faceSG.ss";
connectAttr "faceFile.oc" "facePhong.c";
"#;
        let resources = BTreeMap::from([("X:/original/paint/face.png".to_owned(), pmx_png_stub())]);
        let read = |text: &str, resources: &BTreeMap<String, Vec<u8>>, strict| {
            import_asset_with_strictness(AssetFormat::MayaAscii, text.as_bytes(), resources, strict, None)
        };
        let imported = read(source, &resources, true).unwrap();
        assert_eq!((imported.report.objects, imported.report.faces, imported.report.textures), (1, 1, 1));
        let doc = media_mesh::MeshDocument::from_json(&imported.document).unwrap();
        let mesh = &doc.definitions()[0].mesh;
        let face = mesh.faces().next().unwrap();
        let material = &doc.materials()[usize::from(face.material)];
        assert_eq!(material.linear_base_color(), [0.5, 0.5, 0.5, 1.]);
        assert_eq!(material.texture, Some(0));

        let basename = BTreeMap::from([("face.png".to_owned(), pmx_png_stub())]);
        let missing = read(source, &basename, true).err().unwrap();
        assert!(missing.message.contains("X:/original/paint/face.png"));
        let preview = read(source, &basename, false).unwrap();
        assert_eq!(preview.report.textures, 0);
        assert!(preview.report.warnings.iter().any(|w| w.contains("missing companion")));

        let component = source.replace("surface.iog[0]", "surface.iog[0].og[2]");
        let preview = read(&component, &resources, false).unwrap();
        assert_eq!((preview.report.faces, preview.report.textures), (1, 0));
        assert!(preview.report.warnings.iter().any(|w| w.contains("missing or ambiguous mesh object-group identity")));
        assert!(read(&component, &resources, true).is_err());
    }

    #[test]
    fn maya_ascii_binds_shared_joints_across_parts_and_isolates_bad_cages() {
        let part = |parent_t: &str, cage: &str, skin: &str, drawn: &str, extra: &str, w0: &str| format!(
            "createNode transform -n \"{parent_t}\";\n\
             createNode mesh -n \"{cage}\" -p \"{parent_t}\";\nsetAttr \".io\" yes;\n\
             setAttr \".vt[0:2]\" -type \"float3\" 0 0 0 1 0 0 0 1 0;\n\
             setAttr \".ed[0:2]\" 0 1 0 2 1 0 2 0 0;\n\
             setAttr \".fc[0]\" -type \"polyFaces\" f 3 0 -2 2;\n\
             createNode skinCluster -n \"{skin}\";\n{extra}\
             setAttr \".gm\" -type \"matrix\" 1 0 0 0 0 1 0 0 0 0 1 0 0 0 0 1;\n\
             setAttr \".pm[0]\" -type \"matrix\" 1 0 0 0 0 1 0 0 0 0 1 0 0 -10 0 1;\n\
             setAttr \".pm[1]\" -type \"matrix\" 1 0 0 0 0 1 0 0 0 0 1 0 0 -20 0 1;\n\
             setAttr \".wl[0:2].w\" {w0};\n\
             createNode mesh -n \"{drawn}\" -p \"{parent_t}\";\n\
             connectAttr \"{cage}.o\" \"{skin}.ip[0].ig\";\n\
             connectAttr \"{skin}.og[0]\" \"{drawn}.i\";\n\
             connectAttr \"ja.wm\" \"{skin}.ma[0]\";\n\
             connectAttr \"jb.wm\" \"{skin}.ma[1]\";\n"
        );
        let source = format!(
            "//Maya ASCII 2023 scene\n\
             createNode joint -n \"ja\";\n\
             setAttr \".bps\" -type \"matrix\" 1 0 0 0 0 1 0 0 0 0 1 0 0 10 0 1;\n\
             createNode joint -n \"jb\" -p \"ja\";\n\
             setAttr \".bps\" -type \"matrix\" 1 0 0 0 0 1 0 0 0 0 1 0 0 20 0 1;\n"
        ) + &part("t1", "cage1", "skinA", "drawn1", "setAttr \".skm\" -1;\n", "1 0 1 2 0 0.5 1 0.5 1 1 1")
            + &part("t2", "cage2", "skinB", "drawn2", "", "2 0 0.25 1 0.75 1 0 1 1 1 1");

        let read = |text: &str, strict: bool| {
            import_asset_with_strictness(AssetFormat::MayaAscii, text.as_bytes(), &BTreeMap::new(), strict, None)
        };
        let imported = read(&source, true).expect("both parts bind in strict mode");
        assert_eq!((imported.report.objects, imported.report.joints), (2, 2));
        let doc = media_mesh::MeshDocument::from_json(&imported.document).unwrap();
        let records = doc.skeleton_records();
        let ja = records.iter().position(|j| j.name == "ja").unwrap() as u32;
        let jb = records.iter().position(|j| j.name == "jb").unwrap() as u32;
        assert_eq!(records[jb as usize].head, [0., 200., 0.]);
        for def in doc.definitions() {
            let weights = doc.weights(def.id);
            assert_eq!(weights.len(), 3);
        }
        let d1 = doc.definitions().iter().find(|d| d.name.starts_with("drawn1 ")).unwrap();
        let w1 = doc.weights(d1.id);
        assert_eq!(w1[0].influences[0].joint, ja);
        assert_eq!(w1[2].influences[0].joint, jb);

        let split_at = source.find("createNode skinCluster -n \"skinB\";").unwrap();
        let split_at = split_at + source[split_at..].find("setAttr \".gm\"").unwrap();
        let mut gm_bad = source.clone().into_bytes();
        let target = b"setAttr \".gm\" -type \"matrix\" 1 0 0 0 0 1 0 0 0 0 1 0 0 0 0 1;";
        let repl = b"setAttr \".gm\" -type \"matrix\" 1 0 0 0 0 1 0 0 0 0 1 0 5 0 0 1;";
        gm_bad.splice(split_at..split_at + target.len(), repl.iter().copied());
        let gm_bad = String::from_utf8(gm_bad).unwrap();
        let soft = read(&gm_bad, false).expect("soft keeps valid part");
        assert_eq!(soft.report.objects, 2);
        let sdoc = media_mesh::MeshDocument::from_json(&soft.document).unwrap();
        let s_d1 = sdoc.definitions().iter().find(|d| d.name.starts_with("drawn1 ")).unwrap();
        let s_d2 = sdoc.definitions().iter().find(|d| d.name.starts_with("drawn2 ")).unwrap();
        assert!(!sdoc.weights(s_d1.id).is_empty());
        assert!(sdoc.weights(s_d2.id).is_empty());
        assert!(soft.report.warnings.iter().any(|w| w.contains("geometry bind matrix disagrees")));
        assert!(read(&gm_bad, true).is_err());

        let nonlinear = source.replace(
            "createNode skinCluster -n \"skinA\";\nsetAttr \".skm\" -1;",
            "createNode skinCluster -n \"skinA\";\nsetAttr \".skm\" 1;",
        );
        assert!(read(&nonlinear, false).is_ok());
        assert!(read(&nonlinear, true).is_err());
    }

    #[test]
    fn scene_dispatch_does_not_panic_on_foreign_bytes() {
        let bytes = vec![0u8; 16];
        for format in [AssetFormat::Max, AssetFormat::C4d, AssetFormat::MayaBinary] {
            let _ = import_asset_with_strictness(format, &bytes, &BTreeMap::new(), false, None);
        }
    }

    #[test]
    fn vrm_rejects_a_plain_glb_without_vrm() {
        let json = r#"{ "asset": { "version": "2.0" }, "scene": 0, "scenes": [{ "nodes": [] }], "nodes": [] }"#;
        let glb = data_binary_glb::write(json.as_bytes(), &[]).expect("glb");
        assert!(import_asset(AssetFormat::Vrm, &glb).is_err());
    }

    #[test]
    fn vpd_companion_imports_bone_and_expression_poses() {
        let text = "Vocaloid Pose Data file\nmodel\nbone1\n1.0, 2.0, 3.0, 0.0, 0.0, 0.0, 1.0\neye\n0.5\n";
        let imported = import_asset(AssetFormat::Vpd, text.as_bytes()).expect("vpd imports");
        let companion = imported.companion.expect("companion report attached");
        assert_eq!(companion.kind, CompanionKind::Vpd);
        assert_eq!(companion.bone_records, 1);
        assert_eq!(companion.expression_records, 1);
        assert!(companion.complete);
        assert_eq!(companion.camera_records, 0);
    }

    #[test]
    fn vpd_rejects_a_foreign_signature() {
        let bytes = b"NOTAPOSE DATA\nmodel\nbone1\n1, 2, 3, 0, 0, 0, 1\n";
        assert!(import_asset(AssetFormat::Vpd, bytes).is_err());
    }

    // ---------- VMD companion ----------

    fn vmd_fixture() -> Vec<u8> {
        let mut buf = Vec::new();
        let signature = "Vocaloid Motion Data 0002";
        let mut sig = vec![0u8; 30];
        sig[..signature.len()].copy_from_slice(signature.as_bytes());
        buf.extend_from_slice(&sig);
        let mut name = vec![0u8; 20];
        name[..5].copy_from_slice(b"model");
        buf.extend_from_slice(&name);

        // One bone keyframe.
        buf.extend_from_slice(&1i32.to_le_bytes());
        let mut bone = vec![0u8; 15];
        bone[..5].copy_from_slice(b"bone1");
        buf.extend_from_slice(&bone);
        buf.extend_from_slice(&0i32.to_le_bytes());
        for v in [1.0f32, 2.0, 3.0] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        for v in [0.0f32, 0.0, 0.0, 1.0] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        buf.extend_from_slice(&[7u8; 64]);

        // One expression keyframe.
        buf.extend_from_slice(&1i32.to_le_bytes());
        let mut expr = vec![0u8; 15];
        expr[..3].copy_from_slice(b"eye");
        buf.extend_from_slice(&expr);
        buf.extend_from_slice(&10i32.to_le_bytes());
        buf.extend_from_slice(&0.5f32.to_le_bytes());

        // No camera track.
        buf.extend_from_slice(&0i32.to_le_bytes());
        buf
    }

    #[test]
    fn vmd_binds_source_clock_and_four_independent_curves() {
        let target = import_asset(AssetFormat::Pmx, &pmx_encode_with_skeleton()).unwrap();
        let mut bytes = vmd_fixture();
        let mut first = bytes[54..165].to_vec();
        first[..15].fill(0);
        first[..6].copy_from_slice(b"center");
        first[19..31].fill(0);
        let mut last = first.clone();
        last[15..19].copy_from_slice(&30i32.to_le_bytes());
        for (i, value) in [8.0f32, 8.0, 8.0, 0.0, 0.0, 1.0, 0.0].into_iter().enumerate() {
            last[19 + i * 4..23 + i * 4].copy_from_slice(&value.to_le_bytes());
        }
        // At halfway the x-axis is t³, y is linear, z is 1-(1-t)³,
        // and the rotation uses a separate t³. X(t) is approximately t.
        last[47..63].copy_from_slice(&[42, 42, 42, 42, 0, 42, 127, 0, 85, 85, 85, 85, 0, 85, 127, 0]);
        bytes[50..54].copy_from_slice(&2i32.to_le_bytes());
        bytes.splice(54..165, last.iter().chain(&first).copied());
        bytes[280..295].fill(0);
        bytes[280..284].copy_from_slice(b"face");
        let clip = prepare_vmd_clip(&target.document, &bytes, "source").unwrap();
        assert_eq!(clip.source_fps(), Some(30.));
        assert_eq!(clip.length, 30);
        let mut document = decode_document(&target.document).unwrap();
        document.add_clip(clip).unwrap();
        let doc = decode_document(&document.to_json().unwrap()).unwrap();
        let point = |frame, fps| {
            let state = doc.evaluate_clip_at_rate("source", frame, fps).unwrap();
            let joint = doc.skeleton().unwrap().joint_by_name("center").unwrap();
            let angle = state.pose.rotation(joint).w;
            let weight = *state.morph_weights.values().next().unwrap();
            (state.pose.translation(joint), angle, weight)
        };
        assert_eq!(point(15.0, None), point(12.0, Some(24.)));
        let (position, q_w, weight) = point(15.0, None);
        assert!(geometry::distance3(position, [1., 4., -7.]) < 1e-4, "{position:?}");
        assert!((q_w - (std::f32::consts::PI / 16.).cos()).abs() < 1e-4, "{q_w}");
        assert_eq!(weight, 0.5);
        assert_eq!(point(30.0, None).0, [8., 8., -8.]);
        assert!(prepare_vmd_clip(&doc.to_json().unwrap(), &bytes, "source").is_err());
        let mut missing = bytes.clone();
        missing[54..60].copy_from_slice(b"absent");
        assert!(prepare_vmd_clip(&target.document, &missing, "other").unwrap_err().message.contains("missing bone"));
        let mut duplicate = bytes;
        duplicate[69..73].fill(0);
        assert!(prepare_vmd_clip(&target.document, &duplicate, "other").unwrap_err().message.contains("conflicting keys"));
    }

    #[test]
    fn vmd_companion_imports_bone_expression_and_camera_counts() {
        let bytes = vmd_fixture();
        let imported = import_asset(AssetFormat::Vmd, &bytes).expect("vmd imports");
        let companion = imported.companion.expect("companion report attached");
        assert_eq!(companion.kind, CompanionKind::Vmd);
        assert_eq!(companion.bone_records, 1);
        assert_eq!(companion.expression_records, 1);
        assert_eq!(companion.camera_records, 0);
        assert!(companion.complete);
    }

    #[test]
    fn vmd_rejects_a_foreign_signature() {
        assert!(import_asset(AssetFormat::Vmd, b"NOT A VMD FILE PADDING PADDING").is_err());
    }

    /// VMD fixture aligned to the PMX skeleton/morph names: bone `upper`,
    /// expression `face`, with a hand-written 64-byte curve block.
    fn vmd_aligned_fixture() -> Vec<u8> {
        let mut buf = Vec::new();
        let signature = "Vocaloid Motion Data 0002";
        let mut sig = vec![0u8; 30];
        sig[..signature.len()].copy_from_slice(signature.as_bytes());
        buf.extend_from_slice(&sig);
        let mut name = vec![0u8; 20];
        name[..5].copy_from_slice(b"model");
        buf.extend_from_slice(&name);

        buf.extend_from_slice(&1i32.to_le_bytes());
        let mut bone = vec![0u8; 15];
        bone[..5].copy_from_slice(b"upper");
        buf.extend_from_slice(&bone);
        buf.extend_from_slice(&0i32.to_le_bytes());
        for v in [1.0f32, 2.0, 3.0] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        for v in [0.0f32, 0.0, 0.0, 1.0] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        buf.extend_from_slice(&[7u8; 64]);

        buf.extend_from_slice(&1i32.to_le_bytes());
        let mut expr = vec![0u8; 15];
        expr[..4].copy_from_slice(b"face");
        buf.extend_from_slice(&expr);
        buf.extend_from_slice(&10i32.to_le_bytes());
        buf.extend_from_slice(&0.5f32.to_le_bytes());

        buf.extend_from_slice(&0i32.to_le_bytes());
        buf
    }

    #[test]
    fn vmd_binds_pmx_names_and_reads_back_each_curve_byte() {
        use data_binary_pmx::BuildMode;

        let bytes = vmd_aligned_fixture();

        // Direct Boost readback: the retained 64-byte interpolation block is
        // carried through unchanged, byte for byte.
        let document = data_binary_vmd::import_vmd(&bytes, BuildMode::SoftPreview).expect("vmd parses");
        assert_eq!(document.bone_keyframes[0].interpolation, [7u8; 64]);
        assert_eq!(document.bone_keyframes[0].frame, 0);
        assert_eq!(document.expression_keyframes[0].weight, 0.5);

        // PMX-derived target names drive the companion binding.
        let report = import_vmd_bound(
            &bytes,
            false,
            &["center".to_owned(), "upper".to_owned()],
            &["face".to_owned()],
        )
        .expect("vmd bound");
        assert_eq!(report.kind, CompanionKind::Vmd);
        assert_eq!(report.frames_per_second, VMD_DEFAULT_FRAMES_PER_SECOND);
        assert_eq!(report.binding.bones.matched, vec![(0, 1)]);
        assert_eq!(report.binding.morphs.matched, vec![(0, 0)]);
        assert!(report.binding.bones.conflicts.is_empty());
        assert!(report.binding.morphs.conflicts.is_empty());

        // A missing target stays a conflict on the bone role; morph still binds.
        let partial = import_vmd_bound(&bytes, false, &["toe".to_owned()], &["face".to_owned()]).expect("partial");
        assert!(partial.binding.bones.matched.is_empty());
        assert_eq!(partial.binding.bones.conflicts[0].code, "motion.missing-target");
        assert_eq!(partial.binding.morphs.matched, vec![(0, 0)]);

        // Structured report serializes and deserializes without losing facts.
        let json = serde_json::to_string(&report).expect("vmd report serializes");
        let back: CompanionReport = serde_json::from_str(&json).expect("vmd report round trip");
        assert_eq!(back, report);
    }

    #[test]
    fn vpd_binds_pmx_bone_and_morph_poses_through_the_report() {
        use data_binary_pmx::BuildMode;

        let text = "Vocaloid Pose Data file\nmodel\nupper\n1.0, 2.0, 3.0, 0.0, 0.0, 0.0, 1.0\nface\n0.5\n";
        let bytes = text.as_bytes();

        let document = data_binary_vpd::import_vpd(bytes, BuildMode::SoftPreview).expect("vpd parses");
        assert_eq!(document.bone_poses[0].name, "upper");
        assert_eq!(document.bone_poses[0].position, [1.0, 2.0, 3.0]);
        assert_eq!(document.expression_poses[0].weight, 0.5);

        let report = import_vpd_bound(
            bytes,
            false,
            &["center".to_owned(), "upper".to_owned()],
            &["face".to_owned()],
        )
        .expect("vpd bound");
        assert_eq!(report.kind, CompanionKind::Vpd);
        assert_eq!(report.frames_per_second, 0.0, "a pose has no frame timeline");
        assert_eq!(report.binding.bones.matched, vec![(0, 1)]);
        assert_eq!(report.binding.morphs.matched, vec![(0, 0)]);
        assert!(report.binding.bones.conflicts.is_empty());

        let json = serde_json::to_string(&report).expect("vpd report serializes");
        let back: CompanionReport = serde_json::from_str(&json).expect("vpd report round trip");
        assert_eq!(back, report);
    }

    #[test]
    fn pmx_report_six_summaries_and_soft_body_state_serialize() {
        let bytes = pmx_encode_with_skeleton();
        let imported = import_asset_with_strictness(AssetFormat::Pmx, &bytes, &BTreeMap::new(), false, None)
            .expect("pmx with skeleton imports");
        let pmx = imported.pmx.expect("pmx report attached");

        // Every retained summary category survives a JSON round trip.
        assert_eq!(pmx.bones.len(), 2);
        assert_eq!(pmx.morphs.len(), 1);
        assert_eq!(pmx.rigid_bodies.len(), 1);
        assert_eq!(pmx.joints.len(), 1);
        assert_eq!(pmx.display_frames.len(), 1);
        assert_eq!(pmx.materials.len(), 1);
        assert_eq!(pmx.soft_body_count, 0);
        assert_eq!(pmx.soft_body_state, "NotPresent");

        let json = serde_json::to_string(&pmx).expect("pmx report serializes");
        let back: PmxImportReport = serde_json::from_str(&json).expect("pmx report round trip");
        assert_eq!(back, pmx);
    }

    // ---------- shared texture dispatch ----------

    #[test]
    fn texture_dispatch_decodes_png_and_rejects_unknown_extension() {
        let png = data_binary_png::encode_png(1, 1, &[10, 20, 30, 255]).expect("png stub");
        let bitmap = decode_texture("textures/a.png", &png).expect("png decodes");
        assert_eq!((bitmap.width, bitmap.height), (1, 1));
        let error = decode_texture("textures/a.xyz", &png).expect_err("unknown texture");
        assert!(error.message.contains("xyz"), "{}", error.message);
    }

    #[test]
    fn texture_dispatch_decodes_tga_through_blender_mixed_separators() {
        // Uncompressed 1x1, 24-bit BGR TGA, top-left origin.
        let bytes = [0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 24, 32, 30, 20, 10];
        let bitmap = decode_texture(r"//tex\eye.TGA", &bytes).expect("Blender's path still names a TGA");
        assert_eq!((bitmap.width, bitmap.height, bitmap.rgba.as_slice()), (1, 1, [10, 20, 30, 255].as_slice()));
    }

    #[test]
    fn texture_dispatch_routes_raster_formats_to_shared_decoders() {
        // Empty bytes must reach the format decoder and fail with a stable
        // decoder error rather than a wrong-signature or an empty bitmap.
        for uri in ["tga/blank.tga", "bmp/blank.bmp", "dds/blank.dds", "psd/blank.psd", "exr/blank.exr"] {
            let error = decode_texture(uri, &[]).expect_err("empty texture rejected");
            assert!(error.message.contains("texture_uri") || error.code() == "media", "{}", error.message);
        }
    }

    // ---------- PLY / 3DS / 3MF native static formats ----------

    #[test]
    fn ply_ascii_reads_vertices_colors_normals_uvs_and_triangles() {
        let text = "ply\nformat ascii 1.0\ncomment sample\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nproperty float nx\nproperty float ny\nproperty float nz\nproperty float s\nproperty float t\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n0 0 0 255 0 0 0 0 1 0 0\n1 0 0 255 0 0 0 0 1 1 0\n0 1 0 255 0 0 0 0 1 0 1\n3 0 1 2\n";
        let imported = import_asset(AssetFormat::Ply, text.as_bytes()).expect("ascii ply imports");
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
        assert_eq!(imported.report.uv_corners, 3);
        assert_eq!(imported.report.materials, 3, "{}", imported.document); // document default + fallback + red slot
        assert!(imported.document.contains("ply_rgb_ffff0000") || imported.document.contains("ply_rgb_ff0000ff"), "material emitted");
        let strict = import_asset_with_strictness(AssetFormat::Ply, text.as_bytes(), &BTreeMap::new(), true, None).expect("strict accepts valid ply");
        assert_eq!(strict.report.faces, 1);
    }

    #[test]
    fn ply_binary_little_and_big_endian_agree() {
        fn build(little: bool) -> Vec<u8> {
            let mut bytes = format!("ply\nformat {} 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n", if little { "binary_little_endian" } else { "binary_big_endian" }).into_bytes();
            let positions: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 2.0, 0.0]];
            for (index, position) in positions.iter().enumerate() {
                for axis in 0..3 {
                    let raw = if little { position[axis].to_le_bytes() } else { position[axis].to_be_bytes() };
                    bytes.extend_from_slice(&raw);
                }
                bytes.extend_from_slice(&[10, 20 + index as u8 * 20, 30]);
            }
            bytes.push(3);
            for index in [0i32, 1, 2] {
                let raw = if little { index.to_le_bytes() } else { index.to_be_bytes() };
                bytes.extend_from_slice(&raw);
            }
            bytes
        }
        for little in [true, false] {
            let imported = import_asset(AssetFormat::Ply, &build(little)).expect("binary ply imports");
            assert_eq!((imported.report.vertices, imported.report.faces), (3, 1));
            // Each vertex has a different colour, so per-face uniform-colour mapping falls back.
            assert!(imported.report.warnings.iter().any(|warning| warning.contains("vertex colour")), "{:?}", imported.report.warnings);
        }
    }

    #[test]
    fn ply_strict_rejects_out_of_range_face_and_preview_reports_it() {
        let text = "ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nelement face 2\nproperty list uchar int vertex_indices\nend_header\n0 0 0\n1 0 0\n0 1 0\n3 0 1 2\n3 0 1 9\n";
        let error = import_asset_with_strictness(AssetFormat::Ply, text.as_bytes(), &BTreeMap::new(), true, None).expect_err("strict rejects bad index");
        assert!(error.message.contains("vertex 9"), "{}", error.message);
        let preview = import_asset_with_strictness(AssetFormat::Ply, text.as_bytes(), &BTreeMap::new(), false, None).expect_err("preview also rejects a structurally broken face index");
        assert!(preview.message.contains("vertex 9"), "{}", preview.message);
    }

    fn chunk3ds(id: u16, data: Vec<u8>) -> Vec<u8> {
        let mut out = Vec::with_capacity(6 + data.len());
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&(6u32 + data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
        out
    }

    fn cstring(text: &str) -> Vec<u8> {
        let mut out = text.as_bytes().to_vec();
        out.push(0);
        out
    }

    fn three_ds_fixture() -> Vec<u8> {
        // Build editor chunks.
        let mut red = Vec::new();
        red.extend(chunk3ds(0xA000, cstring("RedMat")));
        let mut color = Vec::new();
        for value in [1.0f32, 0.2, 0.2] {
            color.extend_from_slice(&value.to_le_bytes());
        }
        red.extend(chunk3ds(0xA020, chunk3ds(0x0010, color)));
        let red_chunk = chunk3ds(0xAFFF, red);

        let mut tex = Vec::new();
        tex.extend(chunk3ds(0xA000, cstring("TexMat")));
        let mut texcolor = Vec::new();
        for value in [1.0f32, 1.0, 1.0] {
            texcolor.extend_from_slice(&value.to_le_bytes());
        }
        tex.extend(chunk3ds(0xA020, chunk3ds(0x0010, texcolor)));
        let mut texname = cstring("tex.png");
        let mut texmap = Vec::new();
        texmap.append(&mut texname);
        tex.extend(chunk3ds(0xA200, chunk3ds(0xA300, texmap)));
        let tex_chunk = chunk3ds(0xAFFF, tex);

        let mut vertices = Vec::new();
        vertices.extend_from_slice(&4u16.to_le_bytes());
        for value in [-1.0f32, -1.0, 0.0, 1.0, -1.0, 0.0, 1.0, 1.0, 0.0, -1.0, 1.0, 0.0] {
            vertices.extend_from_slice(&value.to_le_bytes());
        }
        let mut faces = Vec::new();
        faces.extend_from_slice(&2u16.to_le_bytes());
        for tri in [[0u16, 1, 2], [0, 2, 3]] {
            for index in tri {
                faces.extend_from_slice(&index.to_le_bytes());
            }
            faces.extend_from_slice(&0u16.to_le_bytes());
        }
        let mut mapping = Vec::new();
        mapping.extend_from_slice(&4u16.to_le_bytes());
        for uv in [[0.0f32, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]] {
            mapping.extend_from_slice(&uv[0].to_le_bytes());
            mapping.extend_from_slice(&uv[1].to_le_bytes());
        }
        let mut matrix = Vec::new();
        for value in [1.0f32, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 10.0, 0.0, 0.0] {
            matrix.extend_from_slice(&value.to_le_bytes());
        }
        let mut trimesh = Vec::new();
        trimesh.extend(chunk3ds(0x4110, vertices));
        trimesh.extend(chunk3ds(0x4120, faces));
        trimesh.extend(chunk3ds(0x4130, {
            let mut data = cstring("RedMat");
            data.extend_from_slice(&1u16.to_le_bytes());
            data.extend_from_slice(&0u16.to_le_bytes());
            data
        }));
        trimesh.extend(chunk3ds(0x4130, {
            let mut data = cstring("TexMat");
            data.extend_from_slice(&1u16.to_le_bytes());
            data.extend_from_slice(&1u16.to_le_bytes());
            data
        }));
        trimesh.extend(chunk3ds(0x4140, mapping));
        trimesh.extend(chunk3ds(0x4160, matrix));
        let mut object = cstring("Panel");
        object.extend(chunk3ds(0x4100, trimesh));
        let object_chunk = chunk3ds(0x4000, object);

        let mut editor = Vec::new();
        editor.extend(red_chunk);
        editor.extend(tex_chunk);
        editor.extend(object_chunk);
        let mut root = Vec::new();
        root.extend(chunk3ds(0x0002, 3u32.to_le_bytes().to_vec()));
        root.extend(chunk3ds(0x3D3D, editor));
        chunk3ds(0x4D4D, root)
    }

    #[test]
    fn three_ds_reads_mesh_material_texture_uv_and_transform() {
        let png = data_binary_png::encode_png(1, 1, &[255, 128, 0, 255]).unwrap();
        let mut resources = BTreeMap::new();
        resources.insert("tex.png".to_string(), png);
        let imported = import_asset_with_resources(AssetFormat::ThreeDs, &three_ds_fixture(), &resources).expect("3ds imports");
        assert_eq!(imported.report.vertices, 4);
        assert_eq!(imported.report.faces, 2);
        assert_eq!(imported.report.materials, 4); // document default + fallback + two source materials
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 6);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        // 3DS mapping coordinates are already bottom-left based; the parser must not flip V.
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("3ds document json");
        let uv = &doc["definitions"][0]["mesh"]["corner_uvs"];
        // Face 0 flips [0,1,2] to [0,2,1]; source mapping for vertex 0 is (0,0), vertex 2 is (1,1), vertex 1 is (1,0).
        let pair = |corner: usize| (uv[corner]["uv"][0].as_f64().unwrap(), uv[corner]["uv"][1].as_f64().unwrap());
        assert_eq!(pair(0), (0.0, 0.0));
        assert_eq!(pair(1), (1.0, 1.0));
        assert_eq!(pair(2), (1.0, 0.0));
        let strict = import_asset_with_strictness(AssetFormat::ThreeDs, &three_ds_fixture(), &resources, true, None).expect("strict 3ds");
        assert_eq!(strict.report.faces, 2);
        assert!(import_asset(AssetFormat::ThreeDs, b"not a 3ds file").is_err());
    }

    fn three_mf_fixture() -> Vec<u8> {
        let model = r##"<?xml version="1.0" encoding="UTF-8"?>
<model unit="centimeter" xml:lang="en-US" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">
 <resources>
  <texture2d id="1" path="/3D/Textures/checker.png"/>
  <texture2dgroup id="2" texid="1">
   <tex2coord u="0" v="0"/><tex2coord u="1" v="0"/><tex2coord u="1" v="1"/><tex2coord u="0" v="1"/>
  </texture2dgroup>
  <basematerials id="3">
   <base name="Red" displaycolor="#FF0000"/>
   <base name="Blue" displaycolor="#0000FF80"/>
  </basematerials>
  <object id="10" type="model" name="Quad" pid="3" pindex="0">
   <mesh>
    <vertices><vertex x="0" y="0" z="0"/><vertex x="10" y="0" z="0"/><vertex x="10" y="10" z="0"/><vertex x="0" y="10" z="0"/></vertices>
    <triangles><triangle v1="0" v2="1" v3="2" pid="3" p1="0"/><triangle v1="0" v2="2" v3="3" pid="3" p1="1"/></triangles>
   </mesh>
  </object>
  <object id="11" type="model" name="Textured">
   <mesh>
    <vertices><vertex x="-1" y="-1" z="1"/><vertex x="0" y="0" z="1"/><vertex x="4" y="0" z="1"/><vertex x="4" y="4" z="1"/></vertices>
    <triangles><triangle v1="1" v2="2" v3="3" pid="2" p1="0" p2="1" p3="2"/></triangles>
   </mesh>
  </object>
  <object id="12" type="model" name="Group">
   <components>
    <component objectid="10" transform="1 0 0 0 1 0 0 0 1 10 0 0"/>
    <component objectid="11" transform="0 1 0 -1 0 0 0 0 1 0 20 0"/>
   </components>
  </object>
 </resources>
 <build><item objectid="12" transform="1 0 0 0 1 0 0 0 1 5 0 0"/></build>
</model>"##;
        let png = data_binary_png::encode_png(2, 2, &[255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255]).unwrap();
        let mut writer = data_binary_zip::ZipWriter::default();
        writer.push(data_binary_zip::ZipEntry::stored("3D/3dmodel.model", model.as_bytes().to_vec()));
        writer.push(data_binary_zip::ZipEntry::deflated("3D/Textures/checker.png", png));
        writer.into_bytes().expect("zip fixture")
    }

    #[test]
    fn threemf_reads_units_components_materials_and_package_texture() {
        let imported = import_asset(AssetFormat::ThreeMf, &three_mf_fixture()).expect("3mf imports");
        assert_eq!(imported.report.definitions, 2);
        assert_eq!(imported.report.objects, 2);
        assert_eq!(imported.report.vertices, 8);
        assert_eq!(imported.report.faces, 3);
        assert_eq!(imported.report.uv_corners, 3);
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.materials, 5); // document default + fallback + two colours + texture
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        // Textured triangle uses vertices 1..3, so UV ordering must follow face corners rather than vertex IDs.
        // 3MF UVs start at the upper-left; document corner UVs are V-up.
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("3mf document json");
        let uv = &doc["definitions"][1]["mesh"]["corner_uvs"];
        assert_eq!(uv.as_array().map(|items| items.len()), Some(3));
        let pair = |corner: usize| (uv[corner]["uv"][0].as_f64().unwrap(), uv[corner]["uv"][1].as_f64().unwrap());
        assert_eq!(pair(0), (0.0, 1.0));
        assert_eq!(pair(1), (1.0, 1.0));
        assert_eq!(pair(2), (1.0, 0.0));
        let strict = import_asset_with_strictness(AssetFormat::ThreeMf, &three_mf_fixture(), &BTreeMap::new(), true, None).expect("strict 3mf");
        assert_eq!(strict.report.faces, 3);
        assert!(import_asset(AssetFormat::ThreeMf, b"not a zip").is_err());
    }

    #[test]
    fn format_parse_accepts_the_new_asset_formats() {
        assert_eq!(AssetFormat::parse("ply").unwrap(), AssetFormat::Ply);
        assert_eq!(AssetFormat::parse("3DS").unwrap(), AssetFormat::ThreeDs);
        assert_eq!(AssetFormat::parse("3mf").unwrap(), AssetFormat::ThreeMf);
        assert_eq!(AssetFormat::parse("x3d").unwrap(), AssetFormat::X3d);
        assert_eq!(AssetFormat::parse("wrl").unwrap(), AssetFormat::Vrml);
        assert_eq!(AssetFormat::parse("vrml").unwrap(), AssetFormat::Vrml);
        assert_eq!(AssetFormat::parse("off").unwrap(), AssetFormat::Off);
        assert_eq!(AssetFormat::parse("ac").unwrap(), AssetFormat::Ac3d);
        assert_eq!(AssetFormat::parse("AC3D").unwrap(), AssetFormat::Ac3d);
        assert_eq!(AssetFormat::parse("amf").unwrap(), AssetFormat::Amf);
        assert_eq!(AssetFormat::parse("ms3d").unwrap(), AssetFormat::Ms3d);
    }

    // ---------- X3D / VRML97 / OFF native static formats ----------

    #[test]
    fn x3d_reads_transform_def_use_material_texture_and_uvs() {
        let png = data_binary_png::encode_png(1, 1, &[255, 128, 0, 255]).unwrap();
        let mut resources = BTreeMap::new();
        resources.insert("tex.png".to_string(), png);
        let text = r##"<?xml version="1.0" encoding="UTF-8"?>
<X3D profile="Immersive" version="3.3">
 <Scene>
  <Transform DEF="Moved" translation="0.1 0 0">
   <Shape DEF="Cube">
    <Appearance><Material DEF="Red" diffuseColor="1 0.1 0.1"/></Appearance>
    <Box size="0.2 0.2 0.2"/>
   </Shape>
   <Shape>
    <Appearance>
     <Material USE="Red"/>
     <ImageTexture url="tex.png"/>
    </Appearance>
    <IndexedFaceSet coordIndex="0 1 2 3 -1">
     <Coordinate DEF="QuadCoords" point="-0.1 -0.1 0 0.1 -0.1 0 0.1 0.1 0 -0.1 0.1 0"/>
     <TextureCoordinate point="0 0 1 0 1 1 0 1"/>
     <Normal vector="0 0 1 0 0 1 0 0 1 0 0 1"/>
    </IndexedFaceSet>
   </Shape>
  </Transform>
  <Shape USE="Cube"/>
 </Scene>
</X3D>"##;
        let imported = import_asset_with_resources(AssetFormat::X3d, text.as_bytes(), &resources).expect("x3d imports");
        assert_eq!(imported.report.definitions, 3);
        assert_eq!(imported.report.objects, 3);
        assert_eq!(imported.report.vertices, 52);
        assert_eq!(imported.report.faces, 26);
        assert_eq!(imported.report.materials, 3); // document default + red + textured red
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 78);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let strict = import_asset_with_strictness(AssetFormat::X3d, text.as_bytes(), &resources, true, None).expect("strict x3d");
        assert_eq!(strict.report.faces, 26);
        let missing = import_asset_with_strictness(AssetFormat::X3d, text.as_bytes(), &BTreeMap::new(), true, None).expect_err("strict requires texture");
        assert!(missing.message.contains("tex.png"), "{}", missing.message);
        assert!(import_asset(AssetFormat::X3d, b"<X3D><Scene><Shape></Scene></X3D>").is_err());
    }

    #[test]
    fn x3d_transform_rotation_scale_and_primitives_apply() {
        let text = r##"<X3D version="3.3"><Scene>
 <Transform translation="0 0.1 0" rotation="0 0 1 1.5707964" scale="1 0.5 1">
  <Shape><Appearance><Material diffuseColor="0.2 0.8 0.2"/></Appearance><Box size="0.4 0.2 0.2"/></Shape>
 </Transform>
 <Shape><Appearance><Material diffuseColor="0.8 0.8 0.2"/></Appearance><Sphere radius="0.05"/></Shape>
 <Shape><Appearance><Material diffuseColor="0.2 0.2 0.8"/></Appearance><Cylinder radius="0.05" height="0.2"/></Shape>
 <Shape><Appearance><Material diffuseColor="0.8 0.2 0.8"/></Appearance><Cone bottomRadius="0.05" height="0.2"/></Shape>
</Scene></X3D>"##;
        let imported = import_asset(AssetFormat::X3d, text.as_bytes()).expect("x3d primitives import");
        assert_eq!(imported.report.objects, 4);
        assert!(imported.report.faces > 80, "primitives emit triangles: {}", imported.report.faces);
        assert_eq!(imported.report.materials, 5); // document default + four primitive materials
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("x3d doc json");
        let mesh = &doc["definitions"][0]["mesh"];
        let vertices = mesh["vertices"].as_array().expect("vertices");
        let coordinate = |vertex: &serde_json::Value| -> [f64; 3] {
            if let Some(array) = vertex.as_array() {
                [array[0].as_f64().unwrap(), array[1].as_f64().unwrap(), array[2].as_f64().unwrap()]
            } else {
                [
                    vertex["position"][0].as_f64().unwrap(),
                    vertex["position"][1].as_f64().unwrap(),
                    vertex["position"][2].as_f64().unwrap(),
                ]
            }
        };
        let xs: Vec<f64> = vertices.iter().map(|vertex| coordinate(vertex)[0]).collect();
        let ys: Vec<f64> = vertices.iter().map(|vertex| coordinate(vertex)[1]).collect();
        // size 0.4 x 0.2; scale Y 0.5 gives 0.4 x 0.1; rotate 90 deg about Z swaps
        // the axes to 0.1 x 0.4 (100 x 400 mm), then +100 mm Y translation.
        let min_x = xs.iter().copied().fold(f64::INFINITY, f64::min);
        let max_x = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let min_y = ys.iter().copied().fold(f64::INFINITY, f64::min);
        let max_y = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        assert!((max_x - min_x - 100.0).abs() < 1.0, "x extent {} ({min_x}..{max_x})", max_x - min_x);
        assert!((max_y - min_y - 400.0).abs() < 1.0, "y extent {} ({min_y}..{max_y})", max_y - min_y);
        assert!((min_y + 100.0).abs() < 1.0 && (max_y - 300.0).abs() < 1.0, "translation moved box to y {min_y}..{max_y}");
    }

    #[test]
    fn vrml_reads_def_use_transform_materials_and_indexed_face_set() {
        let png = data_binary_png::encode_png(1, 1, &[255, 128, 0, 255]).unwrap();
        let mut resources = BTreeMap::new();
        resources.insert("tex.png".to_string(), png);
        let text = r#"#VRML V2.0 utf8
DEF RedMat Material { diffuseColor 1 0.1 0.1 }
DEF TX ImageTexture { url "tex.png" }
DEF QuadGeo IndexedFaceSet {
 coord Coordinate { point [ -0.1 -0.1 0, 0.1 -0.1 0, 0.1 0.1 0, -0.1 0.1 0 ] }
 coordIndex [ 0 1 2 3 -1 ]
 texCoord TextureCoordinate { point [ 0 0, 1 0, 1 1, 0 1 ] }
 normal Normal { vector [ 0 0 1, 0 0 1, 0 0 1, 0 0 1 ] }
}
Shape {
 appearance Appearance { material USE RedMat texture USE TX }
 geometry USE QuadGeo
}
Transform {
 translation 0.2 0 0
 children [ Shape {
  appearance Appearance { material Material { diffuseColor 0 1 0 } }
  geometry Box { size 0.1 0.1 0.1 }
 } ]
}
"#;
        let imported = import_asset_with_resources(AssetFormat::Vrml, text.as_bytes(), &resources).expect("vrml imports");
        assert_eq!(imported.report.objects, 2);
        assert_eq!(imported.report.vertices, 28);
        assert_eq!(imported.report.faces, 14);
        assert_eq!(imported.report.materials, 3); // document default + textured red + green box
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 42);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("vrml doc json");
        let bounds = &doc["definitions"][1]["mesh"]["vertices"];
        assert!(bounds.as_array().is_some());
        let strict = import_asset_with_strictness(AssetFormat::Vrml, text.as_bytes(), &resources, true, None).expect("strict vrml");
        assert_eq!(strict.report.faces, 14);
        assert!(import_asset(AssetFormat::Vrml, b"not vrml").is_err());
    }

    #[test]
    fn off_reads_plain_coff_and_stnoff_variants() {
        let plain = "OFF 4 1 0\n0 0 0\n2 0 0\n2 2 0\n0 2 0\n4 0 1 2 3\n";
        let imported = import_asset(AssetFormat::Off, plain.as_bytes()).expect("plain off imports");
        assert_eq!((imported.report.vertices, imported.report.faces, imported.report.materials), (4, 2, 1));
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);

        let coff = "COFF\n4 2 0\n0 0 0 1 0 0 1\n1 0 0 1 0 0 1\n1 1 0 1 0 0 1\n0 1 0 1 0 0 1\n3 0 1 2 0 1 0 0.25\n3 0 2 3 0 1 0 0.25\n";
        let colored = import_asset(AssetFormat::Off, coff.as_bytes()).expect("coff imports");
        assert_eq!((colored.report.vertices, colored.report.faces), (4, 2));
        assert_eq!(colored.report.materials, 3); // document default + fallback + face green
        assert!(colored.report.warnings.is_empty(), "{:?}", colored.report.warnings);
        let strict_colored = import_asset_with_strictness(AssetFormat::Off, coff.as_bytes(), &BTreeMap::new(), true, None).expect("strict coff");
        assert_eq!(strict_colored.report.faces, 2);

        let stnoff = "STNOFF\n3 1 0\n0 0 0 0 0 1 0 0\n1 0 0 0 0 1 1 0\n0 1 0 0 0 1 0 1\n3 0 1 2\n";
        let attributed = import_asset(AssetFormat::Off, stnoff.as_bytes()).expect("stnoff imports");
        assert_eq!((attributed.report.vertices, attributed.report.faces, attributed.report.uv_corners), (3, 1, 3));
        assert!(attributed.report.warnings.is_empty(), "{:?}", attributed.report.warnings);

        let bad = "OFF\n3 1 0\n0 0 0\n1 0 0\n0 1 0\n3 0 1 9\n";
        let error = import_asset(AssetFormat::Off, bad.as_bytes()).expect_err("missing vertex rejected");
        assert!(error.message.contains("vertex 9"), "{}", error.message);
        assert!(import_asset(AssetFormat::Off, b"4OFF\n4 1 0\n").is_err());
    }

    // ---------- AC3D / AMF / MS3D native static formats ----------

    #[test]
    fn ac3d_reads_group_transform_material_texture_and_uvs() {
        let png = data_binary_png::encode_png(1, 1, &[255, 128, 0, 255]).unwrap();
        let mut resources = BTreeMap::new();
        resources.insert("tex.png".to_string(), png);
        let text = r#"AC3D 2.0
MATERIAL "RedPaint" rgb 1 0.1 0.1 amb 0.2 0.2 0.2 emis 0 0 0 spec 0.5 0.5 0.5 shi 64 trans 0
OBJECT world
name "Root"
kids 1
OBJECT group
name "MovedGroup"
loc 10 0 0
kids 1
OBJECT poly
name "Panel"
texture "tex.png"
texrep 2 1
texoff 0.25 0.5
numvert 3
0 0 0
1 0 0
0 1 0
numsurf 1
SURF 0x10
mat 0
refs 3
0 0 0
1 1 0
2 0 1
kids 0
"#;
        let imported = import_asset_with_resources(AssetFormat::Ac3d, text.as_bytes(), &resources).expect("ac3d imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
        assert_eq!(imported.report.materials, 2); // document default + textured red paint
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 3);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("ac3d doc json");
        let mesh = &doc["definitions"][0]["mesh"];
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        for vertex in mesh["vertices"].as_array().expect("vertices") {
            let x = if let Some(array) = vertex.as_array() {
                array[0].as_f64().expect("x")
            } else {
                vertex["position"][0].as_f64().expect("x")
            };
            min_x = min_x.min(x);
            max_x = max_x.max(x);
        }
        assert!((min_x - 10.0).abs() < 1.0e-4 && (max_x - 11.0).abs() < 1.0e-4, "group loc should shift x, got {min_x}..{max_x}");
        let face_uv = &mesh["corner_uvs"][0]["uv"];
        assert!((face_uv[0].as_f64().unwrap() - 0.25).abs() < 1.0e-4);
        assert!((face_uv[1].as_f64().unwrap() - 0.5).abs() < 1.0e-4);
        let strict = import_asset_with_strictness(AssetFormat::Ac3d, text.as_bytes(), &resources, true, None).expect("strict ac3d");
        assert_eq!(strict.report.faces, 1);
        let missing = import_asset_with_strictness(AssetFormat::Ac3d, text.as_bytes(), &BTreeMap::new(), true, None)
            .expect_err("strict ac3d requires texture");
        assert!(missing.message.contains("tex.png"), "{}", missing.message);
        let line = "AC3D 2.0\nOBJECT poly\nname \"Mixed\"\nnumvert 3\n0 0 0\n1 0 0\n0 1 0\nnumsurf 2\nSURF 0x11\nrefs 2\n0\n1\nSURF 0x10\nrefs 3\n0\n1\n2\nkids 0\n";
        let line_imported = import_asset(AssetFormat::Ac3d, line.as_bytes()).expect("line surface skips and polygon imports");
        assert_eq!(line_imported.report.faces, 1);
        assert!(import_asset(AssetFormat::Ac3d, b"not ac3d").is_err());
    }

    #[test]
    fn amf_reads_units_color_precedence_and_nested_constellations() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<amf unit="inch" version="1.1">
 <material id="1">
  <metadata type="name">OceanBlue</metadata>
  <color><r>0.1</r><g>0.2</g><b>0.9</b><a>0</a></color>
 </material>
 <object id="1">
  <metadata type="name">Quad</metadata>
  <mesh>
   <vertices>
    <vertex><coordinates><x>0</x><y>0</y><z>0</z></coordinates></vertex>
    <vertex><coordinates><x>0.4</x><y>0</y><z>0</z></coordinates></vertex>
    <vertex><coordinates><x>0.4</x><y>0.4</y><z>0</z></coordinates></vertex>
    <vertex><coordinates><x>0</x><y>0.4</y><z>0</z></coordinates></vertex>
   </vertices>
   <volume materialid="1">
    <triangle><v1>0</v1><v2>1</v2><v3>2</v3></triangle>
    <triangle><v1>0</v1><v2>2</v2><v3>3</v3>
     <color><r>1</r><g>0</g><b>0</b></color>
    </triangle>
   </volume>
  </mesh>
 </object>
 <object id="2">
  <metadata type="name">FadedGreen</metadata>
  <color><r>0</r><g>1</g><b>0</b><a>0.5</a></color>
  <mesh>
   <vertices>
    <vertex><coordinates><x>0</x><y>0</y><z>0</z></coordinates></vertex>
    <vertex><coordinates><x>0.3</x><y>0</y><z>0</z></coordinates></vertex>
    <vertex><coordinates><x>0</x><y>0.3</y><z>0</z></coordinates></vertex>
   </vertices>
   <volume>
    <triangle><v1>0</v1><v2>1</v2><v3>2</v3></triangle>
   </volume>
  </mesh>
 </object>
 <constellation id="10">
  <instance objectid="1" delta="1 0 0"/>
 </constellation>
 <constellation id="11">
  <instance objectid="10" r="0 0 90"/>
  <instance objectid="2" delta="0 0 1"/>
 </constellation>
</amf>"#;
        let imported = import_asset(AssetFormat::Amf, xml.as_bytes()).expect("amf imports");
        assert_eq!(imported.report.definitions, 2);
        assert_eq!(imported.report.objects, 2);
        assert_eq!(imported.report.vertices, 7);
        assert_eq!(imported.report.faces, 3);
        assert_eq!(imported.report.materials, 4); // default + blue + red + green
        assert_eq!(imported.report.textures, 0);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("amf doc json");
        let definitions = doc["definitions"].as_array().expect("definitions");
        let quad = definitions.iter().find(|entry| entry["name"] == "Quad").expect("quad definition");
        let quad_vertices = quad["mesh"]["vertices"].as_array().expect("vertices");
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for vertex in quad_vertices {
            let coordinate = |axis: usize| -> f64 {
                if let Some(array) = vertex.as_array() {
                    array[axis].as_f64().unwrap()
                } else {
                    vertex["position"][axis].as_f64().unwrap()
                }
            };
            let x = coordinate(0);
            let y = coordinate(1);
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
        // 0.4 inch = 10.16 mm; outer constellation rotates 90 deg about Z and
        // the inner translation 1 inch becomes +25.4 mm on Y.
        assert!((min_x + 10.16).abs() < 0.01 && max_x.abs() < 0.01, "x bounds {min_x}..{max_x}");
        assert!((min_y - 25.4).abs() < 0.01 && (max_y - 35.56).abs() < 0.01, "y bounds {min_y}..{max_y}");
        let names: Vec<&str> = doc["materials"].as_array().expect("materials").iter().filter_map(|m| m["name"].as_str()).collect();
        assert!(names.contains(&"OceanBlue"), "material names: {names:?}");
        let green = doc["materials"].as_array().expect("materials").iter().find(|m| m["name"].as_str().is_some_and(|name| name.starts_with("amf_rgba_00ff0080"))).expect("faded green material");
        assert!((green["baseColorFactor"][3].as_f64().unwrap() - 0.50196).abs() < 0.01, "alpha {}", green["baseColorFactor"][3]);
        let strict = import_asset_with_strictness(AssetFormat::Amf, xml.as_bytes(), &BTreeMap::new(), true, None).expect("strict amf");
        assert_eq!(strict.report.faces, 3);
        let cyclic = r#"<amf><object id="1"><mesh><vertices><vertex><coordinates><x>0</x><y>0</y><z>0</z></coordinates></vertex></vertices><volume><triangle><v1>0</v1><v2>0</v2><v3>0</v3></triangle></volume></mesh></object><constellation id="a"><instance objectid="b"/></constellation><constellation id="b"><instance objectid="a"/></constellation></amf>"#;
        assert!(import_asset(AssetFormat::Amf, cyclic.as_bytes()).is_err());
        assert!(import_asset(AssetFormat::Amf, b"<not-amf/>").is_err());
    }

    #[test]
    fn ms3d_reads_binary_groups_materials_normals_uvs_and_animation_note() {
        let png = data_binary_png::encode_png(1, 1, &[255, 128, 0, 255]).unwrap();
        let mut resources = BTreeMap::new();
        resources.insert("tex.png".to_string(), png);
        let mut bytes: Vec<u8> = Vec::new();
        bytes.extend_from_slice(b"MS3D000000");
        bytes.extend_from_slice(&4i32.to_le_bytes());
        // 4 vertices.
        bytes.extend_from_slice(&4u16.to_le_bytes());
        let vertices: [[f32; 3]; 4] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]];
        for vertex in vertices {
            bytes.push(0);
            for value in vertex {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
            bytes.push(0xff); // boneId -1
            bytes.push(0);
        }
        // 2 triangles.
        bytes.extend_from_slice(&2u16.to_le_bytes());
        let triangles: [[u16; 3]; 2] = [[0, 1, 2], [0, 2, 3]];
        for (index, indices) in triangles.iter().enumerate() {
            bytes.extend_from_slice(&0u16.to_le_bytes());
            for vertex in indices {
                bytes.extend_from_slice(&vertex.to_le_bytes());
            }
            for _ in 0..3 {
                for normal in [0.0f32, 0.0, 1.0] {
                    bytes.extend_from_slice(&normal.to_le_bytes());
                }
            }
            let s = if index == 0 { [0.0f32, 1.0, 1.0] } else { [0.0, 1.0, 0.0] };
            let t = if index == 0 { [0.0f32, 0.0, 1.0] } else { [0.0, 1.0, 1.0] };
            for value in s {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
            for value in t {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
            bytes.push(1); // smoothing group
            bytes.push(0); // group index
        }
        // 1 group with 2 triangles and material 0.
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.push(0);
        let mut name = [0u8; 32];
        name[..5].copy_from_slice(b"Panel");
        bytes.extend_from_slice(&name);
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.push(0); // materialIndex 0
        // 1 material.
        bytes.extend_from_slice(&1u16.to_le_bytes());
        let mut material_name = [0u8; 32];
        material_name[..8].copy_from_slice(b"Painted!");
        bytes.extend_from_slice(&material_name);
        for rgba in [[0.2f32, 0.2, 0.2, 1.0], [0.8, 0.2, 0.1, 1.0], [0.5, 0.5, 0.5, 1.0], [0.0, 0.0, 0.0, 1.0]] {
            for value in rgba {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        bytes.extend_from_slice(&64.0f32.to_le_bytes()); // shininess
        bytes.extend_from_slice(&0.25f32.to_le_bytes()); // transparency
        bytes.push(0); // mode
        let mut texture = [0u8; 128];
        texture[..7].copy_from_slice(b"tex.png");
        bytes.extend_from_slice(&texture);
        bytes.extend_from_slice(&[0u8; 128]); // no alphamap
        // Animation footer: 1 joint, 10 frames at 24 fps, one 93-byte joint record.
        bytes.extend_from_slice(&24.0f32.to_le_bytes());
        bytes.extend_from_slice(&0.0f32.to_le_bytes());
        bytes.extend_from_slice(&10i32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.push(0);
        let mut joint_name = [0u8; 32];
        joint_name[..4].copy_from_slice(b"Root");
        bytes.extend_from_slice(&joint_name);
        bytes.extend_from_slice(&[0u8; 32]); // parent name
        bytes.extend_from_slice(&[0u8; 24]); // rotation + translation
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());

        let imported = import_asset_with_resources(AssetFormat::Ms3d, &bytes, &resources).expect("ms3d imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 4);
        assert_eq!(imported.report.faces, 2);
        assert_eq!(imported.report.uv_corners, 6);
        assert_eq!(imported.report.materials, 2); // document default + Painted!
        assert_eq!(imported.report.textures, 1);
        assert!(imported.report.warnings.iter().any(|warning| warning.contains("skeleton and animation tracks are not mapped")), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("ms3d doc json");
        let material = doc["materials"].as_array().expect("materials").iter().find(|m| m["name"] == "Painted!").expect("material");
        assert!((material["baseColorFactor"][3].as_f64().unwrap() - 0.75).abs() < 0.01, "alpha {}", material["baseColorFactor"][3]);
        let mesh = &doc["definitions"][0]["mesh"];
        assert_eq!(mesh["corner_uvs"].as_array().map(|items| items.len()), Some(6));
        assert_eq!(mesh["corner_normals"].as_array().map(|items| items.len()), Some(6));
        let strict = import_asset_with_strictness(AssetFormat::Ms3d, &bytes, &resources, true, None).expect("strict ms3d");
        assert_eq!(strict.report.faces, 2);
        assert!(import_asset_with_strictness(AssetFormat::Ms3d, &bytes, &BTreeMap::new(), true, None).is_err());
        let mut bad = bytes.clone();
        bad[..10].copy_from_slice(b"MS3D999999");
        assert!(import_asset(AssetFormat::Ms3d, &bad).is_err());
    }

    // ---------- USDA / DXF / VOX native static formats ----------

    fn vertex_bounds(doc: &serde_json::Value, definition_name: &str) -> ([f64; 3], [f64; 3]) {
        let definitions = doc["definitions"].as_array().expect("definitions");
        let entry = definitions
            .iter()
            .find(|entry| entry["name"] == definition_name)
            .unwrap_or_else(|| panic!("definition `{definition_name}` not found"));
        let mut min = [f64::INFINITY; 3];
        let mut max = [f64::NEG_INFINITY; 3];
        for vertex in entry["mesh"]["vertices"].as_array().expect("vertices") {
            for axis in 0..3 {
                let value = if let Some(array) = vertex.as_array() {
                    array[axis].as_f64().expect("coordinate")
                } else {
                    vertex["position"][axis].as_f64().expect("coordinate")
                };
                min[axis] = min[axis].min(value);
                max[axis] = max[axis].max(value);
            }
        }
        (min, max)
    }

    #[test]
    fn usda_reads_xforms_materials_texture_and_display_color() {
        let png = data_binary_png::encode_png(1, 1, &[255, 128, 0, 255]).unwrap();
        let mut resources = BTreeMap::new();
        resources.insert("tex.png".to_string(), png);
        let text = r#"#usda 1.0
(
    metersPerUnit = 0.001
    upAxis = "Z"
)

def Xform "World"
{
    def Xform "Moved"
    {
        double3 xformOp:translate = (10, 20, 30)
        float3 xformOp:rotateXYZ = (0, 0, 90)
        float3 xformOp:scale = (2, 2, 2)
        uniform token[] xformOpOrder = ["xformOp:translate", "xformOp:rotateXYZ", "xformOp:scale"]

        def Mesh "Tri"
        {
            int[] faceVertexCounts = [3]
            int[] faceVertexIndices = [0, 1, 2]
            point3f[] points = [(0, 0, 0), (1, 0, 0), (0, 1, 0)]
            rel material:binding = </World/Looks/Paint>
        }
    }

    def Mesh "TexQuad"
    {
        int[] faceVertexCounts = [4]
        int[] faceVertexIndices = [0, 1, 2, 3]
        point3f[] points = [(0, 0, 0), (4, 0, 0), (4, 0, 3), (0, 0, 3)]
        normal3f[] normals = [(0, -1, 0), (0, -1, 0), (0, -1, 0), (0, -1, 0)] ( interpolation = "faceVarying" )
        texCoord2f[] primvars:st = [(0, 0), (1, 0), (1, 1), (0, 1)] ( interpolation = "faceVarying" )
        rel material:binding = </World/Looks/Textured>
    }

    def Mesh "TintTri"
    {
        int[] faceVertexCounts = [3]
        int[] faceVertexIndices = [0, 1, 2]
        point3f[] points = [(0, 0, 0), (2, 0, 0), (0, 0, 2)]
        color3f[] primvars:displayColor = [(0.9, 0.5, 0.1)]
    }

    def Scope "Looks"
    {
        def Material "Paint"
        {
            token outputs:surface.connect = </World/Looks/Paint/PreviewSurface.outputs:surface>
            def Shader "PreviewSurface"
            {
                uniform token info:id = "UsdPreviewSurface"
                color3f inputs:diffuseColor = (0.2, 0.4, 0.6)
                float inputs:roughness = 0.25
                float inputs:opacity = 0.5
            }
        }
        def Material "Textured"
        {
            token outputs:surface.connect = </World/Looks/Textured/PreviewSurface.outputs:surface>
            def Shader "PreviewSurface"
            {
                uniform token info:id = "UsdPreviewSurface"
                color3f inputs:diffuseColor = (1, 1, 1)
                asset inputs:file = @tex.png@ ( colorSpace = "sRGB" )
                float inputs:roughness = 0.4
            }
        }
    }
}
"#;
        let imported = import_asset_with_resources(AssetFormat::Usda, text.as_bytes(), &resources).expect("usda imports");
        assert_eq!(imported.report.definitions, 3);
        assert_eq!(imported.report.objects, 3);
        assert_eq!(imported.report.vertices, 10);
        assert_eq!(imported.report.faces, 4);
        assert_eq!(imported.report.materials, 4); // default + Paint + Textured + display tint
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 6);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("usda doc json");
        let (min, max) = vertex_bounds(&doc, "Tri");
        // T*R*S with (2,2,2), 90deg Z, (10,20,30): p0=(10,20,30), p1=(10,22,30), p2=(8,20,30);
        // Z-up to Y-up: (x, z, -y) -> X 8..10, Y 30, Z -22..-20.
        assert!((min[0] - 8.0).abs() < 1e-4 && (max[0] - 10.0).abs() < 1e-4, "x {min:?}..{max:?}");
        assert!((min[1] - 30.0).abs() < 1e-4 && (max[1] - 30.0).abs() < 1e-4, "y {min:?}..{max:?}");
        assert!((min[2] + 22.0).abs() < 1e-4 && (max[2] + 20.0).abs() < 1e-4, "z {min:?}..{max:?}");
        let materials = doc["materials"].as_array().expect("materials");
        let paint = materials.iter().find(|m| m["name"] == "Paint").expect("Paint material");
        assert!((paint["baseColorFactor"][3].as_f64().unwrap() - 0.5).abs() < 1e-3);
        assert!((paint["baseColorFactor"][1].as_f64().unwrap() - 0.4).abs() < 1e-3);
        let textures = doc["textures"].as_array().expect("textures");
        assert_eq!(textures.len(), 1);
        let strict = import_asset_with_strictness(AssetFormat::Usda, text.as_bytes(), &resources, true, None).expect("strict usda");
        assert_eq!(strict.report.faces, 4);
        let missing = import_asset_with_strictness(AssetFormat::Usda, text.as_bytes(), &BTreeMap::new(), true, None)
            .expect_err("strict usda requires texture");
        assert!(missing.message.contains("tex.png"), "{}", missing.message);
        let soft_missing = import_asset(AssetFormat::Usda, text.as_bytes()).expect("soft usda with missing texture");
        assert!(soft_missing.report.warnings.iter().any(|warning| warning.contains("tex.png")), "{:?}", soft_missing.report.warnings);
        assert!(import_asset(AssetFormat::Usda, b"PXR-USDC\x00\x00").is_err());
        assert!(import_asset(AssetFormat::Usda, b"not usda").is_err());
        let animated = text.replace(
            "point3f[] points = [(0, 0, 0), (1, 0, 0), (0, 1, 0)]",
            "point3f[] points = [(0, 0, 0), (1, 0, 0), (0, 1, 0)]\n            point3f[] points.timeSamples = { 0: [(0, 0, 0), (1, 0, 0), (0, 1, 0)] }",
        );
        let warned = import_asset_with_resources(AssetFormat::Usda, animated.as_bytes(), &resources).expect("animated usda");
        assert!(warned.report.warnings.iter().any(|warning| warning.contains("time-sampled")), "{:?}", warned.report.warnings);
    }

    #[test]
    fn usda_composes_sublayers_and_refuses_missing_ones_in_strict_mode() {
        let parent = r#"#usda 1.0
(
    subLayers = [
        @child.usda@
    ]
)

def Mesh "Local"
{
    int[] faceVertexCounts = [3]
    int[] faceVertexIndices = [0, 1, 2]
    point3f[] points = [(0, 0, 0), (1, 0, 0), (0, 1, 0)]
}
"#;
        let child = r#"#usda 1.0

def Mesh "Child"
{
    int[] faceVertexCounts = [3]
    int[] faceVertexIndices = [0, 1, 2]
    point3f[] points = [(0, 0, 0), (1, 0, 0), (0, 1, 0)]
}
"#;
        let names = |document: &str| -> Vec<String> {
            let doc: serde_json::Value = serde_json::from_str(document).expect("usda doc json");
            doc["definitions"]
                .as_array()
                .expect("definitions")
                .iter()
                .filter_map(|entry| entry["name"].as_str().map(str::to_owned))
                .collect()
        };
        // Each layer alone reads only its own mesh.
        let solo = import_asset_with_resources(AssetFormat::Usda, parent.as_bytes(), &BTreeMap::new()).expect("parent alone");
        assert_eq!(names(&solo.document), vec!["Local".to_owned()]);
        let solo_child = import_asset_with_resources(AssetFormat::Usda, child.as_bytes(), &BTreeMap::new()).expect("child alone");
        assert_eq!(names(&solo_child.document), vec!["Child".to_owned()]);

        // Declared but missing sub-layer: strict refuses with the asset name; non-strict warns.
        let missing = import_asset_with_strictness(AssetFormat::Usda, parent.as_bytes(), &BTreeMap::new(), true, None)
            .expect_err("strict usda refuses a missing sub-layer");
        assert!(missing.message.contains("child.usda"), "{}", missing.message);
        let warned = import_asset_with_resources(AssetFormat::Usda, parent.as_bytes(), &BTreeMap::new()).expect("soft missing");
        assert!(warned.report.warnings.iter().any(|warning| warning.contains("child.usda")), "{:?}", warned.report.warnings);

        // Provided sub-layer: both meshes are composed and nothing is warning.
        let mut resources = BTreeMap::new();
        resources.insert("child.usda".to_owned(), child.as_bytes().to_vec());
        let composed = import_asset_with_strictness(AssetFormat::Usda, parent.as_bytes(), &resources, true, None)
            .expect("composed sub-layer");
        assert_eq!(composed.report.faces, 2, "{:?}", composed.report);
        assert!(composed.report.warnings.is_empty(), "{:?}", composed.report.warnings);
        let mut composed_names = names(&composed.document);
        composed_names.sort();
        assert_eq!(composed_names, vec!["Child".to_owned(), "Local".to_owned()]);
    }

    #[test]
    fn dxf_reads_3dface_polyface_units_layers_and_truecolor() {
        let text = r#"0
SECTION
2
HEADER
9
$INSUNITS
70
1
0
ENDSEC
0
SECTION
2
TABLES
0
TABLE
2
LAYER
0
LAYER
2
RedLayer
70
0
62
1
0
LAYER
2
GreenLayer
70
0
62
3
0
ENDTAB
0
ENDSEC
0
SECTION
2
ENTITIES
0
3DFACE
8
RedLayer
10
0
20
0
30
0
11
2
21
0
31
0
12
2
22
0
32
4
13
0
23
0
33
4
0
POLYLINE
8
GreenLayer
66
1
70
72
0
VERTEX
8
GreenLayer
70
64
10
0
20
0
30
0
0
VERTEX
8
GreenLayer
70
64
10
1
20
0
30
0
0
VERTEX
8
GreenLayer
70
64
10
0
20
1
30
0
0
VERTEX
8
GreenLayer
70
128
71
1
72
2
73
-3
0
SEQEND
8
GreenLayer
0
3DFACE
8
RedLayer
420
3108822
10
0
20
0
30
0
11
1
21
0
31
0
12
1
22
0
32
1
13
0
23
0
33
1
0
ENDSEC
0
EOF
"#;
        let imported = import_asset(AssetFormat::Dxf, text.as_bytes()).expect("dxf imports");
        assert_eq!(imported.report.definitions, 2);
        assert_eq!(imported.report.objects, 2);
        assert_eq!(imported.report.vertices, 4 + 3 + 4);
        assert_eq!(imported.report.faces, 2 + 1 + 2);
        assert_eq!(imported.report.materials, 4); // default + RedLayer + GreenLayer + true colour
        assert_eq!(imported.report.textures, 0);
        assert_eq!(imported.report.uv_corners, 0);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("dxf doc json");
        let (min, max) = vertex_bounds(&doc, "RedLayer");
        // Inches -> 25.4 mm; Z-up (0,0,4) -> Y 101.6 mm; negative index abs() keeps the polyface triangle.
        assert!((min[0] - 0.0).abs() < 1e-3 && (max[0] - 50.8).abs() < 1e-3, "x {min:?}..{max:?}");
        assert!((max[1] - 101.6).abs() < 1e-3, "y {min:?}..{max:?}");
        let names: Vec<&str> = doc["materials"].as_array().expect("materials").iter().filter_map(|m| m["name"].as_str()).collect();
        assert!(names.contains(&"RedLayer") && names.contains(&"GreenLayer"), "{names:?}");
        assert!(names.iter().any(|name| name.starts_with("dxf_rgba_2f6fd6")), "{names:?}");
        let strict = import_asset_with_strictness(AssetFormat::Dxf, text.as_bytes(), &BTreeMap::new(), true, None).expect("strict dxf");
        assert_eq!(strict.report.faces, 5);
        assert!(import_asset(AssetFormat::Dxf, b"AutoCAD Binary DXF\r\n\x1a\x00rest").is_err());
        let with_extra = text.replace(
            "0\nENDSEC\n0\nEOF",
            "0\nLINE\n8\nRedLayer\n10\n0\n20\n0\n30\n0\n11\n1\n21\n0\n31\n0\n0\nENDSEC\n0\nEOF",
        );
        let warned = import_asset(AssetFormat::Dxf, with_extra.as_bytes()).expect("dxf with line");
        assert!(warned.report.warnings.iter().any(|warning| warning.contains("LINE x1")), "{:?}", warned.report.warnings);
    }

    fn vox_chunk_bytes(id: &[u8; 4], content: &[u8], children: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(id);
        out.extend_from_slice(&(content.len() as i32).to_le_bytes());
        out.extend_from_slice(&(children.len() as i32).to_le_bytes());
        out.extend_from_slice(content);
        out.extend_from_slice(children);
        out
    }

    fn vox_showcase_bytes(include_scene_chunk: bool, two_models: bool) -> Vec<u8> {
        let mut palette = vec![0u8; 256 * 4];
        palette[0..4].copy_from_slice(&[255, 0, 0, 255]); // voxel colour index 1
        let mut children = Vec::new();
        let mut push_model = |children: &mut Vec<u8>| {
            let size = [2i32, 2, 2];
            let mut size_bytes = Vec::new();
            for axis in size {
                size_bytes.extend_from_slice(&axis.to_le_bytes());
            }
            children.extend(vox_chunk_bytes(b"SIZE", &size_bytes, &[]));
            let voxels = [([0u8, 0, 0, 1u8]), ([1u8, 0, 0, 1u8])];
            let mut xyzi = Vec::new();
            xyzi.extend_from_slice(&(voxels.len() as i32).to_le_bytes());
            for voxel in voxels {
                xyzi.extend_from_slice(&voxel);
            }
            children.extend(vox_chunk_bytes(b"XYZI", &xyzi, &[]));
        };
        push_model(&mut children);
        if two_models {
            push_model(&mut children);
        }
        children.extend(vox_chunk_bytes(b"RGBA", &palette, &[]));
        if include_scene_chunk {
            children.extend(vox_chunk_bytes(b"nTRN", &[0, 0, 0, 0], &[]));
        }
        let main = vox_chunk_bytes(b"MAIN", &[], &children);
        let mut bytes = b"VOX ".to_vec();
        bytes.extend_from_slice(&150i32.to_le_bytes());
        bytes.extend_from_slice(&main);
        bytes
    }

    #[test]
    fn vox_reads_palette_culling_and_axis_mapping() {
        let bytes = vox_showcase_bytes(false, false);
        let imported = import_asset(AssetFormat::Vox, &bytes).expect("vox imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 40); // 10 exposed faces x 4 corners
        assert_eq!(imported.report.faces, 20); // 10 exposed quads x 2 triangles
        assert_eq!(imported.report.materials, 2); // default + palette red
        assert_eq!(imported.report.textures, 0);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("vox doc json");
        let (min, max) = vertex_bounds(&doc, "voxel_model");
        // Voxel coords 0..2 X, 0..1 Y (layer) -> doc Z 0..-1; Z-up layer 0..1 -> doc Y 0..1.
        assert!((min[0] - 0.0).abs() < 1e-4 && (max[0] - 2.0).abs() < 1e-4, "x {min:?}..{max:?}");
        assert!((min[1] - 0.0).abs() < 1e-4 && (max[1] - 1.0).abs() < 1e-4, "y {min:?}..{max:?}");
        assert!((min[2] + 1.0).abs() < 1e-4 && max[2].abs() < 1e-4, "z {min:?}..{max:?}");
        let material = doc["materials"].as_array().expect("materials").iter().find(|m| m["name"] == "vox_rgba_ff0000ff").expect("palette red material");
        assert!(material["baseColorFactor"][0].as_f64().unwrap() > 0.99);
        let strict = import_asset_with_strictness(AssetFormat::Vox, &bytes, &BTreeMap::new(), true, None).expect("strict vox");
        assert_eq!(strict.report.faces, 20);
        let warned = import_asset(AssetFormat::Vox, &vox_showcase_bytes(true, false)).expect("vox with scene chunk");
        assert!(warned.report.warnings.iter().any(|warning| warning.contains("scene graph")), "{:?}", warned.report.warnings);
        assert!(import_asset(AssetFormat::Vox, &vox_showcase_bytes(false, true)).is_err());
        let mut no_palette = bytes.clone();
        let rgba_offset = no_palette.windows(4).position(|window| window == b"RGBA").expect("rgba chunk");
        no_palette[rgba_offset..rgba_offset + 4].copy_from_slice(b"JUNK");
        assert!(import_asset(AssetFormat::Vox, &no_palette).is_err());
        assert!(import_asset(AssetFormat::Vox, b"VOX ").is_err());
    }

    #[test]
    fn directx_reads_frame_translation_materials_and_texture_coordinates() {
        let text = b"xof 0302txt 0064\n\
Frame QuadPlace {\n\
 FrameTransformMatrix { 1,0,0,0, 0,1,0,0, 0,0,1,0, 10,20,30,1;; }\n\
 Mesh Quad {\n\
  4;\n\
  -1;-1;0;, 1;-1;0;, 1;1;0;, -1;1;0;,\n\
  1;\n\
  4; 0,1,2,3;,\n\
  MeshMaterialList { 1; 1; 0;\n\
   Material Paint { 0.8;0.2;0.1;1;; 10;; 0;0;0;; 0;0;0;; TextureFilename { \"tex.png\"; } }\n\
  }\n\
  MeshTextureCoords { 4; 0;1;, 1;1;, 1;0;, 0;0;, }\n\
 }\n\
}\n";
        let resources: BTreeMap<String, Vec<u8>> = [("tex.png".to_string(), pmx_png_stub())].into_iter().collect();
        let imported = import_asset_with_strictness(AssetFormat::DirectX, text, &resources, false, None).expect("x imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 4);
        assert_eq!(imported.report.faces, 2);
        assert_eq!(imported.report.materials, 2);
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 6);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("x doc json");
        let (min, max) = vertex_bounds(&doc, "Quad");
        for (actual, expected) in min.iter().zip([9.0, 19.0, -30.0]) {
            assert!((actual - expected).abs() < 1e-4, "{min:?}");
        }
        for (actual, expected) in max.iter().zip([11.0, 21.0, -30.0]) {
            assert!((actual - expected).abs() < 1e-4, "{max:?}");
        }
        assert!(import_asset_with_strictness(AssetFormat::DirectX, text, &BTreeMap::new(), true, None).is_err());
        assert!(import_asset(AssetFormat::DirectX, b"xof 0302bin 0064").is_err());
    }

    fn lwo_sub(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(tag);
        out.extend_from_slice(&(body.len() as u16).to_be_bytes());
        out.extend_from_slice(body);
        if body.len() % 2 == 1 {
            out.push(0);
        }
        out
    }

    fn lwo_chunk(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(tag);
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(body);
        if body.len() % 2 == 1 {
            out.push(0);
        }
        out
    }

    fn lwo_s0(text: &str) -> Vec<u8> {
        let mut raw = text.as_bytes().to_vec();
        raw.push(0);
        if raw.len() % 2 == 1 {
            raw.push(0);
        }
        raw
    }

    fn lwo_f32(values: &[f32]) -> Vec<u8> {
        values.iter().flat_map(|value| value.to_be_bytes()).collect()
    }

    #[test]
    fn lwo2_reads_layers_surfaces_clips_and_uv_maps() {
        let mut pnts = Vec::new();
        for point in [[-10.0f32, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 20.0, 0.0], [-10.0, 20.0, 0.0]] {
            pnts.extend_from_slice(&lwo_f32(&point));
        }
        let mut pols = b"FACE".to_vec();
        pols.extend_from_slice(&4u16.to_be_bytes());
        for vertex in 0..4u16 {
            pols.extend_from_slice(&vertex.to_be_bytes());
        }
        let mut ptag = b"SURF".to_vec();
        ptag.extend_from_slice(&0u16.to_be_bytes());
        ptag.extend_from_slice(&0u16.to_be_bytes());
        let mut vmap = b"TXUV".to_vec();
        vmap.extend_from_slice(&2u16.to_be_bytes());
        vmap.extend_from_slice(&lwo_s0("UVMap"));
        for (vertex, uv) in [[0.0f32, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]].iter().enumerate() {
            vmap.extend_from_slice(&(vertex as u16).to_be_bytes());
            vmap.extend_from_slice(&lwo_f32(uv));
        }
        let mut clip_body = 1u32.to_be_bytes().to_vec();
        clip_body.extend_from_slice(&lwo_sub(b"STIL", &lwo_s0("tex.png")));
        let mut colr = lwo_f32(&[0.8, 0.2, 0.1]);
        colr.extend_from_slice(&0u16.to_be_bytes());
        let mut diff = lwo_f32(&[1.0]);
        diff.extend_from_slice(&0u16.to_be_bytes());
        let mut cntr = lwo_f32(&[0.0, 0.0, 0.0]);
        cntr.extend_from_slice(&0u16.to_be_bytes());
        let mut imap = lwo_s0("\u{80}");
        imap.extend_from_slice(&lwo_sub(b"CHAN", b"COLR"));
        imap.extend_from_slice(&lwo_sub(b"ENAB", &1u16.to_be_bytes()));
        let mut blok = lwo_sub(b"IMAP", &imap);
        blok.extend_from_slice(&lwo_sub(b"TMAP", &lwo_sub(b"CNTR", &cntr)));
        blok.extend_from_slice(&lwo_sub(b"IMAG", &1u16.to_be_bytes()));
        blok.extend_from_slice(&lwo_sub(b"VMAP", &lwo_s0("UVMap")));
        let mut surf = lwo_s0("Paint");
        surf.extend_from_slice(&lwo_s0(""));
        surf.extend_from_slice(&lwo_sub(b"COLR", &colr));
        surf.extend_from_slice(&lwo_sub(b"DIFF", &diff));
        surf.extend_from_slice(&lwo_sub(b"BLOK", &blok));
        let mut layr = vec![0u8; 16];
        layr.extend_from_slice(&lwo_s0("Quad"));
        let mut body = b"LWO2".to_vec();
        body.extend_from_slice(&lwo_chunk(b"TAGS", &lwo_s0("Paint")));
        body.extend_from_slice(&lwo_chunk(b"CLIP", &clip_body));
        body.extend_from_slice(&lwo_chunk(b"LAYR", &layr));
        body.extend_from_slice(&lwo_chunk(b"PNTS", &pnts));
        body.extend_from_slice(&lwo_chunk(b"POLS", &pols));
        body.extend_from_slice(&lwo_chunk(b"PTAG", &ptag));
        body.extend_from_slice(&lwo_chunk(b"VMAP", &vmap));
        body.extend_from_slice(&lwo_chunk(b"SURF", &surf));
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"FORM");
        bytes.extend_from_slice(&(body.len() as u32).to_be_bytes());
        bytes.extend_from_slice(&body);
        let resources: BTreeMap<String, Vec<u8>> = [("tex.png".to_string(), pmx_png_stub())].into_iter().collect();
        let imported = import_asset_with_strictness(AssetFormat::Lwo, &bytes, &resources, false, None).expect("lwo imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 4);
        assert_eq!(imported.report.faces, 2);
        assert_eq!(imported.report.materials, 2);
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 6);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("lwo doc json");
        let (min, max) = vertex_bounds(&doc, "Quad");
        assert!(min.iter().zip([-10.0, 0.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{min:?}");
        assert!(max.iter().zip([10.0, 20.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{max:?}");
        assert!(import_asset_with_strictness(AssetFormat::Lwo, &bytes, &BTreeMap::new(), true, None).is_err());
        assert!(import_asset(AssetFormat::Lwo, b"FORM\0\0\0\x04LWOB").is_err());
    }

    #[test]
    fn md2_reads_quantized_first_frame_skin_and_st_coordinates() {
        let mut bytes = vec![0u8; 68];
        bytes[0..4].copy_from_slice(b"IDP2");
        let put_i32 = |bytes: &mut Vec<u8>, offset: usize, value: i32| bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        for (offset, value) in [
            (4, 8), (8, 16), (12, 16), (16, 52), (20, 1), (24, 3), (28, 3), (32, 1),
            (36, 0), (40, 1), (44, 68), (48, 132), (52, 144), (56, 156), (60, 0), (64, 208),
        ] {
            put_i32(&mut bytes, offset, value);
        }
        let mut skin = vec![0u8; 64];
        skin[..7].copy_from_slice(b"tex.png");
        bytes.extend_from_slice(&skin);
        for (s, t) in [(0u16, 0u16), (16, 0), (0, 16)] {
            bytes.extend_from_slice(&s.to_le_bytes());
            bytes.extend_from_slice(&t.to_le_bytes());
        }
        for value in [0u16, 2, 1, 0, 1, 2] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        let mut frame = vec![0u8; 52];
        for (index, value) in [1.0f32, 1.0, 1.0, 0.0, 0.0, 0.0].iter().enumerate() {
            frame[index * 4..index * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
        frame[24..29].copy_from_slice(b"frame");
        frame[40..52].copy_from_slice(&[0, 0, 0, 0, 10, 0, 0, 0, 0, 0, 10, 0]);
        bytes.extend_from_slice(&frame);
        let resources: BTreeMap<String, Vec<u8>> = [("tex.png".to_string(), pmx_png_stub())].into_iter().collect();
        let imported = import_asset_with_strictness(AssetFormat::Md2, &bytes, &resources, false, None).expect("md2 imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
        assert_eq!(imported.report.materials, 2);
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 3);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("md2 doc json");
        let (min, max) = vertex_bounds(&doc, "md2_model");
        assert!(min.iter().zip([0.0, 0.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{min:?}");
        assert!(max.iter().zip([10.0, 10.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{max:?}");
        assert!(import_asset_with_strictness(AssetFormat::Md2, &bytes, &BTreeMap::new(), true, None).is_err());
        assert!(import_asset(AssetFormat::Md2, b"IDP3").is_err());
    }

    #[test]
    fn ase_reads_geometry_material_and_texture_coordinates() {
        let text = b"*3DSMAX_ASCIIEXPORT 200\n\
*MATERIAL_LIST {\n\
 *MATERIAL_COUNT 1\n\
 *MATERIAL 0 {\n\
  *MATERIAL_NAME \"Paint\"\n\
  *MATERIAL_DIFFUSE 0.8 0.2 0.1\n\
  *MAP_DIFFUSE {\n\
   *BITMAP \"tex.png\"\n\
  }\n\
 }\n\
}\n\
*GEOMOBJECT {\n\
 *NODE_NAME \"Tri\"\n\
 *NODE_TM {\n\
  *TM_ROW0 1 0 0\n\
  *TM_ROW1 0 1 0\n\
  *TM_ROW2 0 0 1\n\
  *TM_ROW3 0 0 0\n\
 }\n\
 *MESH {\n\
  *MESH_NUMVERTEX 3\n\
  *MESH_NUMFACES 1\n\
  *MESH_VERTEX 0 0 0 0\n\
  *MESH_VERTEX 1 10 0 0\n\
  *MESH_VERTEX 2 0 0 10\n\
  *MESH_FACE 0: A: 0 B: 1 C: 2 *MESH_MTLID 0\n\
  *MESH_NUMTVERTEX 3\n\
  *MESH_TVERT 0 0 0 0\n\
  *MESH_TVERT 1 1 0 0\n\
  *MESH_TVERT 2 0 1 0\n\
  *MESH_NUMTVFACES 1\n\
  *MESH_TVFACE 0: 0 1 2\n\
 }\n\
}\n";
        let resources: BTreeMap<String, Vec<u8>> = [("tex.png".to_string(), pmx_png_stub())].into_iter().collect();
        let imported = import_asset_with_strictness(AssetFormat::Ase, text, &resources, false, None).expect("ase imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
        assert_eq!(imported.report.materials, 2);
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 3);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("ase doc json");
        let (min, max) = vertex_bounds(&doc, "Tri");
        assert!(min.iter().zip([0.0, 0.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{min:?}");
        assert!(max.iter().zip([10.0, 10.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{max:?}");
        assert!(import_asset_with_strictness(AssetFormat::Ase, text, &BTreeMap::new(), true, None).is_err());
        assert!(import_asset(AssetFormat::Ase, b"*3DSMAX_ASCIIEXPORT 200\n").is_err());
    }

    #[test]
    fn smd_reads_reference_triangles_normals_and_top_left_uvs() {
        let text = b"version 1\n\
nodes\n\
0 \"root\" -1\n\
end\n\
triangles\n\
tex.png\n\
0 0 0 0 0 -1 0 0 1\n\
0 0 0 10 0 -1 0 0 0\n\
0 10 0 0 0 -1 0 1 1\n\
end\n";
        let resources: BTreeMap<String, Vec<u8>> = [("tex.png".to_string(), pmx_png_stub())].into_iter().collect();
        let imported = import_asset_with_strictness(AssetFormat::Smd, text, &resources, false, None).expect("smd imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
        assert_eq!(imported.report.materials, 2);
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 3);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("smd doc json");
        let (min, max) = vertex_bounds(&doc, "smd_ref");
        assert!(min.iter().zip([0.0, 0.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{min:?}");
        assert!(max.iter().zip([10.0, 10.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{max:?}");
        assert!(import_asset_with_strictness(AssetFormat::Smd, text, &BTreeMap::new(), true, None).is_err());
        assert!(import_asset(AssetFormat::Smd, b"triangles\nend\n").is_err());
    }

    #[test]
    fn ogre_reads_submesh_geometry_materials_and_top_left_uvs() {
        let text = b"<mesh>\n\
 <submeshes>\n\
  <submesh material=\"Paint\" usesharedvertices=\"false\" operationtype=\"triangle_list\">\n\
   <geometry vertexcount=\"3\">\n\
    <vertexbuffer>\n\
     <vertex><position x=\"0\" y=\"0\" z=\"0\"/><texcoord u=\"0\" v=\"1\"/></vertex>\n\
     <vertex><position x=\"10\" y=\"0\" z=\"0\"/><texcoord u=\"1\" v=\"1\"/></vertex>\n\
     <vertex><position x=\"0\" y=\"10\" z=\"0\"/><texcoord u=\"0\" v=\"0\"/></vertex>\n\
    </vertexbuffer>\n\
   </geometry>\n\
   <faces count=\"1\"><face v1=\"0\" v2=\"1\" v3=\"2\"/></faces>\n\
  </submesh>\n\
 </submeshes>\n\
 <materials>\n\
  <material name=\"Paint\"><colour_diffuse value=\"0.8 0.2 0.1 1.0\"/><texture filename=\"tex.png\"/></material>\n\
 </materials>\n\
</mesh>\n";
        let resources: BTreeMap<String, Vec<u8>> = [("tex.png".to_string(), pmx_png_stub())].into_iter().collect();
        let imported = import_asset_with_strictness(AssetFormat::Ogre, text, &resources, false, None).expect("ogre imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
        assert_eq!(imported.report.materials, 2);
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 3);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("ogre doc json");
        let (min, max) = vertex_bounds(&doc, "Paint");
        assert!(min.iter().zip([0.0, 0.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{min:?}");
        assert!(max.iter().zip([10.0, 10.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{max:?}");
        assert!(import_asset_with_strictness(AssetFormat::Ogre, text, &BTreeMap::new(), true, None).is_err());
        let utf16: Vec<u8> = std::iter::once(0xFFu8).chain(std::iter::once(0xFE)).chain(text.iter().flat_map(|byte| [*byte, 0])).collect();
        let decoded = import_asset_with_resources(AssetFormat::Ogre, &utf16, &resources).expect("utf16 ogre");
        assert_eq!(decoded.report.faces, 1);
    }

    #[test]
    fn irrlicht_reads_buffers_materials_and_mirrors_z() {
        let text = b"<mesh>\n\
 <buffers>\n\
  <buffer>\n\
   <vertices>\n\
    <vertex position=\"0 0 0\" tcoords=\"0 1\"/>\n\
    <vertex position=\"10 0 0\" tcoords=\"1 1\"/>\n\
    <vertex position=\"0 10 0\" tcoords=\"0 0\"/>\n\
   </vertices>\n\
   <indices><index>0</index><index>1</index><index>2</index></indices>\n\
  </buffer>\n\
 </buffers>\n\
 <materials>\n\
  <material name=\"Paint\"><diffuse value=\"0.8 0.2 0.1 1.0\"/><texture filename=\"tex.png\"/></material>\n\
 </materials>\n\
</mesh>\n";
        let resources: BTreeMap<String, Vec<u8>> = [("tex.png".to_string(), pmx_png_stub())].into_iter().collect();
        let imported = import_asset_with_strictness(AssetFormat::Irrlicht, text, &resources, false, None).expect("irrlicht imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
        assert_eq!(imported.report.materials, 2);
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 3);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("irrlicht doc json");
        let (min, max) = vertex_bounds(&doc, "Paint");
        assert!(min.iter().zip([0.0, 0.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{min:?}");
        assert!(max.iter().zip([10.0, 10.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{max:?}");
        assert!(import_asset_with_strictness(AssetFormat::Irrlicht, text, &BTreeMap::new(), true, None).is_err());
        assert!(import_asset(AssetFormat::Irrlicht, b"<mesh/>").is_err());
    }

    #[test]
    fn md3_reads_quantized_first_frame_shader_and_st_coordinates() {
        let put_i32 = |bytes: &mut [u8], offset: usize, value: i32| bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        let mut surface = vec![0u8; 236];
        surface[0..4].copy_from_slice(b"IDP3");
        surface[4..7].copy_from_slice(b"Tri");
        for (offset, value) in [(72, 1), (76, 1), (80, 3), (84, 1), (88, 108), (92, 120), (96, 188), (100, 212), (104, 236)] {
            put_i32(&mut surface, offset, value);
        }
        for (index, value) in [0i32, 2, 1].iter().enumerate() {
            put_i32(&mut surface, 108 + index * 4, *value);
        }
        surface[120..123].copy_from_slice(b"tex");
        for (index, (s, t)) in [(0.0f32, 1.0f32), (1.0, 1.0), (0.0, 0.0)].iter().enumerate() {
            surface[188 + index * 8..188 + index * 8 + 4].copy_from_slice(&s.to_le_bytes());
            surface[192 + index * 8..192 + index * 8 + 4].copy_from_slice(&t.to_le_bytes());
        }
        for (index, xyz) in [[0i16, 0, 0], [640, 0, 0], [0, 0, 640]].iter().enumerate() {
            for (axis, value) in xyz.iter().enumerate() {
                surface[212 + index * 8 + axis * 2..212 + index * 8 + axis * 2 + 2].copy_from_slice(&value.to_le_bytes());
            }
        }
        let mut header = vec![0u8; 108];
        header[0..4].copy_from_slice(b"IDP3");
        put_i32(&mut header, 4, 15);
        header[8..11].copy_from_slice(b"Tri");
        for (offset, value) in [(76, 1), (84, 1), (92, 108), (100, 164), (104, 400)] {
            put_i32(&mut header, offset, value);
        }
        let mut bytes = header;
        bytes.extend_from_slice(&vec![0u8; 56]);
        bytes.extend_from_slice(&surface);
        assert_eq!(bytes.len(), 400);
        let resources: BTreeMap<String, Vec<u8>> = [("tex.png".to_string(), pmx_png_stub())].into_iter().collect();
        let imported = import_asset_with_strictness(AssetFormat::Md3, &bytes, &resources, false, None).expect("md3 imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
        assert_eq!(imported.report.materials, 2);
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 3);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("md3 doc json");
        let (min, max) = vertex_bounds(&doc, "Tri");
        assert!(min.iter().zip([0.0, 0.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{min:?}");
        assert!(max.iter().zip([10.0, 10.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{max:?}");
        assert!(import_asset_with_strictness(AssetFormat::Md3, &bytes, &BTreeMap::new(), true, None).is_err());
        assert!(import_asset(AssetFormat::Md3, b"IDP3").is_err());
    }

    #[test]
    fn md5mesh_reads_joint_weights_geometry_and_top_left_uvs() {
        let text = b"MD5Version 10\n\
commandline \"\"\n\
numJoints 2\n\
numMeshes 1\n\
joints {\n\
 \"root\" -1 ( 0 0 0 ) ( 0 0 0 )\n\
 \"shift\" 0 ( 0 10 0 ) ( 0 0 0 )\n\
}\n\
mesh {\n\
 shader \"tex\"\n\
 numverts 4\n\
 vert 0 ( 0 1 ) 0 1\n\
 vert 1 ( 1 1 ) 1 1\n\
 vert 2 ( 1 0 ) 2 1\n\
 vert 3 ( 0 0 ) 3 1\n\
 numtris 2\n\
 tri 0 0 1 2\n\
 tri 1 0 2 3\n\
 numweights 4\n\
 weight 0 1 1.0 ( 0 -10 0 )\n\
 weight 1 1 1.0 ( 10 -10 0 )\n\
 weight 2 1 1.0 ( 10 0 0 )\n\
 weight 3 1 1.0 ( 0 0 0 )\n\
}\n";
        let resources: BTreeMap<String, Vec<u8>> = [("tex.png".to_string(), pmx_png_stub())].into_iter().collect();
        let imported = import_asset_with_strictness(AssetFormat::Md5Mesh, text, &resources, false, None).expect("md5mesh imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 4);
        assert_eq!(imported.report.faces, 2);
        assert_eq!(imported.report.materials, 2);
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 6);
        assert_eq!(imported.report.joints, 2);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("md5mesh doc json");
        let (min, max) = vertex_bounds(&doc, "tex");
        assert!(min.iter().zip([0.0, 0.0, -10.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{min:?}");
        assert!(max.iter().zip([10.0, 0.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{max:?}");
        assert!(import_asset_with_strictness(AssetFormat::Md5Mesh, text, &BTreeMap::new(), true, None).is_err());
        assert!(import_asset(AssetFormat::Md5Mesh, b"MD5Version 9\n").is_err());
    }

    #[test]
    fn b3d_reads_node_transform_mesh_material_and_normals() {
        let put_i32 = |bytes: &mut Vec<u8>, value: i32| bytes.extend_from_slice(&value.to_le_bytes());
        let put_f32 = |bytes: &mut Vec<u8>, value: f32| bytes.extend_from_slice(&value.to_le_bytes());
        let cstr = |bytes: &mut Vec<u8>, text: &str| {
            bytes.extend_from_slice(text.as_bytes());
            bytes.push(0);
        };
        let chunk = |tag: &[u8; 4], payload: Vec<u8>| {
            let mut out = Vec::with_capacity(payload.len() + 8);
            out.extend_from_slice(tag);
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&payload);
            out
        };
        let mut texs = Vec::new();
        cstr(&mut texs, "tex.png");
        put_i32(&mut texs, 0);
        put_i32(&mut texs, 0);
        for value in [0.0f32, 0.0, 1.0, 1.0, 0.0] {
            put_f32(&mut texs, value);
        }
        let mut brus = Vec::new();
        put_i32(&mut brus, 1);
        cstr(&mut brus, "Paint");
        for value in [0.8f32, 0.2, 0.1, 1.0, 0.25] {
            put_f32(&mut brus, value);
        }
        put_i32(&mut brus, 1);
        put_i32(&mut brus, 0);
        put_i32(&mut brus, 0);
        let mut vrts = Vec::new();
        for value in [1i32, 1, 2] {
            put_i32(&mut vrts, value);
        }
        for (pos, normal, uv) in [
            ([10.0f32, 0.0, 0.0], [0.0f32, 0.0, -1.0], [0.0f32, 1.0]),
            ([0.0, 0.0, 0.0], [0.0, 0.0, -1.0], [1.0, 1.0]),
            ([10.0, 10.0, 0.0], [0.0, 0.0, -1.0], [0.0, 0.0]),
        ] {
            for value in pos {
                put_f32(&mut vrts, value);
            }
            for value in normal {
                put_f32(&mut vrts, value);
            }
            for value in uv {
                put_f32(&mut vrts, value);
            }
        }
        let mut tris = Vec::new();
        for value in [0i32, 0, 1, 2] {
            put_i32(&mut tris, value);
        }
        let mut mesh = Vec::new();
        put_i32(&mut mesh, 0);
        mesh.extend_from_slice(&chunk(b"VRTS", vrts));
        mesh.extend_from_slice(&chunk(b"TRIS", tris));
        let mut node = Vec::new();
        cstr(&mut node, "Tri");
        for value in [0.0f32, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0] {
            put_f32(&mut node, value);
        }
        node.extend_from_slice(&chunk(b"MESH", mesh));
        let mut root = Vec::new();
        put_i32(&mut root, 1);
        root.extend_from_slice(&chunk(b"TEXS", texs));
        root.extend_from_slice(&chunk(b"BRUS", brus));
        root.extend_from_slice(&chunk(b"NODE", node));
        let bytes = chunk(b"BB3D", root);
        let resources: BTreeMap<String, Vec<u8>> = [("tex.png".to_string(), pmx_png_stub())].into_iter().collect();
        let imported = import_asset_with_strictness(AssetFormat::B3d, &bytes, &resources, false, None).expect("b3d imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
        assert_eq!(imported.report.materials, 2);
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 3);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("b3d doc json");
        let (min, max) = vertex_bounds(&doc, "Tri");
        assert!(min.iter().zip([0.0, 0.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{min:?}");
        assert!(max.iter().zip([10.0, 10.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{max:?}");
        assert!(import_asset_with_strictness(AssetFormat::B3d, &bytes, &BTreeMap::new(), true, None).is_err());
        assert!(import_asset(AssetFormat::B3d, b"<mesh>").is_err());
    }

    #[test]
    fn mdl_reads_quake_skin_palette_frame_and_triangles() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"IDPO");
        bytes.extend_from_slice(&6i32.to_le_bytes());
        for value in [1.0f32, 1.0, 1.0, 0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 0.0] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        for value in [1i32, 1, 1, 3, 1, 1, 0, 0] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(&0.0f32.to_le_bytes());
        assert_eq!(bytes.len(), 84);
        bytes.extend_from_slice(&0i32.to_le_bytes());
        bytes.push(1);
        for (onseam, s, t) in [(0i32, 0i32, 0i32), (0, 0, 0), (0, 0, 0)] {
            bytes.extend_from_slice(&onseam.to_le_bytes());
            bytes.extend_from_slice(&s.to_le_bytes());
            bytes.extend_from_slice(&t.to_le_bytes());
        }
        for value in [1i32, 0, 2, 1] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(&0i32.to_le_bytes());
        bytes.extend_from_slice(&[0u8; 8]);
        bytes.extend_from_slice(&[0u8; 16]);
        for pos in [[0i32, 0, 0, 0], [10, 0, 0, 0], [0, 10, 0, 0]] {
            for value in pos {
                bytes.push(value as u8);
            }
        }
        let mut palette = vec![0u8; 768];
        palette[3] = 255;
        let resources: BTreeMap<String, Vec<u8>> =
            [("palette.lmp".to_string(), palette)].into_iter().collect();
        let imported = import_asset_with_strictness(AssetFormat::Mdl, &bytes, &resources, false, None).expect("mdl imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
        assert_eq!(imported.report.materials, 2);
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 3);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("mdl doc json");
        let (min, max) = vertex_bounds(&doc, "mdl_model");
        assert!(min.iter().zip([0.0, 0.0, -10.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{min:?}");
        assert!(max.iter().zip([10.0, 0.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{max:?}");
        assert!(import_asset_with_strictness(AssetFormat::Mdl, &bytes, &BTreeMap::new(), true, None).is_err());
        assert!(import_asset(AssetFormat::Mdl, b"IDST").is_err());
    }

    #[test]
    fn ogex_reads_metric_transform_material_and_uvs() {
        let text = b"Metric (key = \"distance\") { float { 0.001 } }\n\
Metric (key = \"up\") { string { \"y\" } }\n\
Material $mat {\n\
  Name { string { \"Paint\" } }\n\
  Color (attrib = \"diffuse\") { float[3] { {1, 0, 0} } }\n\
  Texture (attrib = \"diffuse\") { string { \"tex.png\" } }\n\
}\n\
GeometryObject $geo {\n\
  Name { string { \"Tri\" } }\n\
  Mesh (primitive = \"triangles\") {\n\
    VertexArray (attrib = \"position\") { float[3] { {0, 0, 0}, {10, 0, 0}, {0, 10, 0} } }\n\
    VertexArray (attrib = \"texcoord\") { float[2] { {0, 0}, {1, 0}, {0, 1} } }\n\
    IndexArray { uint32[3] { {0, 1, 2} } }\n\
  }\n\
}\n\
GeometryNode $node {\n\
  Name { string { \"Tri\" } }\n\
  ObjectRef { ref { $geo } }\n\
  MaterialRef { ref { $mat } }\n\
  Transform { float[12] { {1, 0, 0}, {0, 1, 0}, {0, 0, 1}, {5, 0, 0} } }\n\
}\n";
        let resources: BTreeMap<String, Vec<u8>> = [("tex.png".to_string(), pmx_png_stub())].into_iter().collect();
        let imported = import_asset_with_strictness(AssetFormat::Ogex, text, &resources, false, None).expect("ogex imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
        assert_eq!(imported.report.materials, 2);
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 3);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("ogex doc json");
        let (min, max) = vertex_bounds(&doc, "Tri");
        assert!(min.iter().zip([5.0, 0.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{min:?}");
        assert!(max.iter().zip([15.0, 10.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{max:?}");
        assert!(import_asset_with_strictness(AssetFormat::Ogex, text, &BTreeMap::new(), true, None).is_err());
        assert!(import_asset(AssetFormat::Ogex, b"GeometryObject $broken { }").is_err());
    }

    #[test]
    fn inventor_reads_ascii_scene_graph_and_rejects_binary_header() {
        let text = b"#Inventor V2.1 ascii\n\
Separator \"Tri\" {\n\
  Transform { translation 5 0 0 }\n\
  Material { diffuseColor 1 0 0 shininess 0.2 }\n\
  Texture2 { filename \"tex.png\" }\n\
  Coordinate3 { point [ 0 0 0, 10 0 0, 0 10 0 ] }\n\
  TextureCoordinate2 { point [ 0 0, 1 0, 0 1 ] }\n\
  IndexedFaceSet { coordIndex [ 0, 1, 2, -1 ] textureCoordIndex [ 0, 1, 2, -1 ] }\n\
}\n";
        let resources: BTreeMap<String, Vec<u8>> = [("tex.png".to_string(), pmx_png_stub())].into_iter().collect();
        let imported = import_asset_with_strictness(AssetFormat::Inventor, text, &resources, false, None).expect("inventor imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
        assert_eq!(imported.report.materials, 2);
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 3);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("inventor doc json");
        let (min, max) = vertex_bounds(&doc, "Tri");
        assert!(min.iter().zip([5.0, 0.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{min:?}");
        assert!(max.iter().zip([15.0, 10.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{max:?}");
        assert!(import_asset_with_strictness(AssetFormat::Inventor, text, &BTreeMap::new(), true, None).is_err());
        assert!(import_asset(AssetFormat::Inventor, b"#Inventor V2.1 binary\n").is_err());
        assert!(import_asset(AssetFormat::Inventor, b"not an inventor file").is_err());
    }

    #[test]
    fn pov_reads_mesh2_texture_lists_and_translates_modifiers() {
        let text = b"mesh2 {\n\
  vertex_vectors { 3, <0, 0, 0>, <10, 0, 0>, <0, 10, 0> }\n\
  uv_vectors { 3, <0, 0>, <1, 0>, <0, 1> }\n\
  texture_list { 1, texture { pigment { rgb <1, 0, 0> image_map { png \"tex.png\" } } finish { phong 0.2 } } }\n\
  face_indices { 1, <0, 1, 2>, 0 }\n\
}\n\
translate <5, 0, 0>\n";
        let resources: BTreeMap<String, Vec<u8>> = [("tex.png".to_string(), pmx_png_stub())].into_iter().collect();
        let imported = import_asset_with_strictness(AssetFormat::Pov, text, &resources, false, None).expect("pov imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
        assert_eq!(imported.report.materials, 2);
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 3);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("pov doc json");
        let (min, max) = vertex_bounds(&doc, "pov_mesh2_1");
        assert!(min.iter().zip([5.0, 0.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{min:?}");
        assert!(max.iter().zip([15.0, 10.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{max:?}");
        assert!(import_asset_with_strictness(AssetFormat::Pov, text, &BTreeMap::new(), true, None).is_err());
        assert!(import_asset(AssetFormat::Pov, b"sphere { <0,0,0>, 1 }").is_err());
    }

    #[test]
    fn nff_reads_surface_polygon_and_block_dialect() {
        let text = b"# NFF fixture\n/* block comment */\nf 1 0 0 0.8 0.2 16 0 1\np 3 0 0 0 10 0 0 0 10 0\n";
        let imported = import_asset_with_strictness(AssetFormat::Nff, text, &BTreeMap::new(), true, None).expect("nff imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
        assert_eq!(imported.report.materials, 2);
        assert_eq!(imported.report.textures, 0);
        assert_eq!(imported.report.uv_corners, 0);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("nff doc json");
        let (min, max) = vertex_bounds(&doc, "nff_surface_1");
        assert!(min.iter().zip([0.0, 0.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{min:?}");
        assert!(max.iter().zip([10.0, 10.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{max:?}");
        assert!(import_asset(AssetFormat::Nff, b"f 1 0 0 0.8 0.2 16 0 1\np 2 0 0 0 1 0 0\n").is_err());

        let block = b"f 0 1 0 0.8 0 10 0 1\nvertices 3\n0 0 0\n4 0 0\n0 4 0\ntriangle 0 1 2\n";
        let imported = import_asset_with_strictness(AssetFormat::Nff, block, &BTreeMap::new(), true, None).expect("block nff imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("block nff doc json");
        let (_, max) = vertex_bounds(&doc, "nff_surface_1");
        assert!(max.iter().zip([4.0, 4.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{max:?}");

        let primitives = b"f 0 1 0 0.8 0.2 16 0 1\ns 0 0 0 5\nc 0 0 0 3 0 10 0 0\n";
        let imported = import_asset_with_strictness(AssetFormat::Nff, primitives, &BTreeMap::new(), true, None).expect("primitive nff imports");
        assert_eq!(imported.report.objects, 1);
        assert!(imported.report.faces > 40, "{}", imported.report.faces);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
    }

    #[test]
    fn xgl_reads_xml_objects_inline_texture_and_uvs() {
        let text = br#"<?xml version="1.0"?>
<WORLD>
  <BACKGROUND><BACKCOLOR>1,1,1</BACKCOLOR></BACKGROUND>
  <LIGHTING><AMBIENT>0,0,0</AMBIENT></LIGHTING>
  <OBJECT>
    <NAME>Tri</NAME>
    <TRANSFORM>
      <FORWARD>0,0,1</FORWARD>
      <UP>0,1,0</UP>
      <POSITION>5,0,0</POSITION>
      <SCALE>1</SCALE>
    </TRANSFORM>
    <MESH>
      <MAT ID="0">
        <AMB>0,0,0</AMB>
        <DIFF>1,0,0</DIFF>
        <SHINE>64</SHINE>
        <ALPHA>1</ALPHA>
      </MAT>
      <TEXTURE ID="0">
        <TEXTURERGB WIDTH="1" HEIGHT="1">FF0000</TEXTURERGB>
      </TEXTURE>
      <P ID="0">0,0,0</P>
      <P ID="1">10,0,0</P>
      <P ID="2">0,10,0</P>
      <TC ID="0">0,1</TC>
      <TC ID="1">1,1</TC>
      <TC ID="2">0,0</TC>
      <F>
        <MATREF>0</MATREF>
        <TEXTUREREF>0</TEXTUREREF>
        <FV1><PREF>0</PREF><TCREF>0</TCREF></FV1>
        <FV2><PREF>1</PREF><TCREF>1</TCREF></FV2>
        <FV3><PREF>2</PREF><TCREF>2</TCREF></FV3>
      </F>
    </MESH>
  </OBJECT>
</WORLD>"#;
        let imported = import_asset_with_strictness(AssetFormat::Xgl, text, &BTreeMap::new(), true, None).expect("xgl imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
        assert_eq!(imported.report.materials, 2);
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 3);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("xgl doc json");
        let (min, max) = vertex_bounds(&doc, "Tri");
        assert!(min.iter().zip([5.0, 0.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{min:?}");
        assert!(max.iter().zip([15.0, 10.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{max:?}");
        assert!(import_asset(AssetFormat::Xgl, b"<WORLD/>").is_err());
        assert!(import_asset(AssetFormat::Xgl, b"not xml").is_err());
    }

    #[test]
    fn q3bsp_reads_ibsp46_mesh_face_and_swaps_axes() {
        fn push_f32(bytes: &mut Vec<u8>, value: f32) {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        let mut texture = vec![0u8; 72];
        texture[..12].copy_from_slice(b"textures/tex");
        let mut vertexes = Vec::new();
        for (position, uv) in [
            ([0.0f32, 0.0, 0.0], [0.0f32, 1.0]),
            ([10.0, 0.0, 0.0], [1.0, 1.0]),
            ([0.0, 0.0, 10.0], [0.0, 0.0]),
        ] {
            for value in position {
                push_f32(&mut vertexes, value);
            }
            for value in uv {
                push_f32(&mut vertexes, value);
            }
            push_f32(&mut vertexes, 0.0);
            push_f32(&mut vertexes, 0.0);
            for value in [0.0f32, 0.0, 1.0] {
                push_f32(&mut vertexes, value);
            }
            vertexes.extend_from_slice(&[255, 255, 255, 255]);
        }
        let mut meshverts = Vec::new();
        for offset in [0i32, 1, 2] {
            meshverts.extend_from_slice(&offset.to_le_bytes());
        }
        let mut face = Vec::new();
        for value in [0i32, -1, 3, 0, 3, 0, 3, 0] {
            face.extend_from_slice(&value.to_le_bytes());
        }
        face.extend_from_slice(&[0u8; 72]);
        let lumps: [(&[u8], usize); 4] = [(&texture, 1), (&vertexes, 10), (&meshverts, 11), (&face, 13)];
        let mut data = Vec::new();
        data.extend_from_slice(b"IBSP");
        data.extend_from_slice(&46i32.to_le_bytes());
        for _ in 0..17 {
            data.extend_from_slice(&[0u8; 8]);
        }
        let mut offsets = [0usize; 17];
        let mut lengths = [0usize; 17];
        let mut cursor = 8 + 17 * 8;
        for (bytes, index) in lumps {
            offsets[index] = cursor;
            lengths[index] = bytes.len();
            data.extend_from_slice(bytes);
            cursor += bytes.len();
        }
        for index in 0..17 {
            let offset_pos = 8 + index * 8;
            data[offset_pos..offset_pos + 4].copy_from_slice(&(offsets[index] as u32).to_le_bytes());
            data[offset_pos + 4..offset_pos + 8].copy_from_slice(&(lengths[index] as u32).to_le_bytes());
        }
        let resources: BTreeMap<String, Vec<u8>> = [("tex.png".to_string(), pmx_png_stub())].into_iter().collect();
        let imported = import_asset_with_strictness(AssetFormat::Q3Bsp, &data, &resources, true, None).expect("q3bsp imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
        assert_eq!(imported.report.materials, 2);
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 3);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("q3bsp doc json");
        let (min, max) = vertex_bounds(&doc, "q3bsp_tex_face_0");
        assert!(min.iter().zip([0.0, 0.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{min:?}");
        assert!(max.iter().zip([10.0, 10.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{max:?}");
        assert!(import_asset_with_strictness(AssetFormat::Q3Bsp, &data, &BTreeMap::new(), true, None).is_err());
        assert!(import_asset(AssetFormat::Q3Bsp, b"NOTQ").is_err());
        let mut wrong_version = data.clone();
        wrong_version[4..8].copy_from_slice(&47i32.to_le_bytes());
        assert!(import_asset(AssetFormat::Q3Bsp, &wrong_version).is_err());
    }

    #[test]
    fn vtk_reads_polydata_polygons_and_cell_colors() {
        let text = br#"# vtk DataFile Version 3.0
vtk fixture
ASCII
DATASET POLYDATA
POINTS 4 float
0 0 0 10 0 0 10 10 0 0 10 0
POLYGONS 1 5
4 0 1 2 3
CELL_DATA 1
COLOR_SCALARS colors 3
1 0 0
"#;
        let imported = import_asset_with_strictness(AssetFormat::Vtk, text, &BTreeMap::new(), true, None)
            .expect("vtk imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 4);
        assert_eq!(imported.report.faces, 2);
        assert_eq!(imported.report.materials, 2);
        assert_eq!(imported.report.uv_corners, 0);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("vtk doc json");
        let (min, max) = vertex_bounds(&doc, "vtk_mesh");
        assert!(min.iter().zip([0.0, 0.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{min:?}");
        assert!(max.iter().zip([10.0, 10.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{max:?}");
        let binary = b"# vtk DataFile Version 3.0\nt\nBINARY\nDATASET POLYDATA\n";
        assert!(import_asset(AssetFormat::Vtk, binary).is_err());
        assert!(import_asset(
            AssetFormat::Vtk,
            b"# vtk DataFile Version 3.0\nt\nASCII\nDATASET STRUCTURED_POINTS\n"
        )
        .is_err());
    }

    #[test]
    fn medit_reads_vertices_triangles_and_quadrilaterals() {
        let text = br#"MeshVersionFormatted 1
# medit fixture
Dimension 3
Vertices 4
0 0 0 1
10 0 0 1
10 10 0 1
0 10 0 1
Triangles 2
1 2 3 1
1 3 4 1
End
"#;
        let imported = import_asset_with_strictness(AssetFormat::Medit, text, &BTreeMap::new(), true, None)
            .expect("medit imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 4);
        assert_eq!(imported.report.faces, 2);
        assert_eq!(imported.report.materials, 1);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("medit doc json");
        let (_, max) = vertex_bounds(&doc, "medit_mesh");
        assert!(max.iter().zip([10.0, 10.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{max:?}");
        let quads = b"MeshVersionFormatted 1\nDimension 3\nVertices 4\n0 0 0 0\n10 0 0 0\n10 10 0 0\n0 10 0 0\nQuadrilaterals 1\n1 2 3 4 0\nEnd\n";
        let quad = import_asset_with_strictness(AssetFormat::Medit, quads, &BTreeMap::new(), true, None)
            .expect("quad medit imports");
        assert_eq!(quad.report.faces, 2);
        assert!(import_asset(AssetFormat::Medit, b"MeshVersionFormatted 1\nDimension 4\nVertices 0\nEnd\n").is_err());
        assert!(import_asset(AssetFormat::Medit, b"0 0 0 0").is_err());
    }

    #[test]
    fn q2bsp_reads_ibsp38_faces_and_swaps_axes() {
        fn push_f32(bytes: &mut Vec<u8>, value: f32) {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        let mut vertexes = Vec::new();
        for position in [[0.0f32, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 0.0, 10.0]] {
            for value in position {
                push_f32(&mut vertexes, value);
            }
        }
        let mut texinfo = vec![0u8; 76];
        for (offset, value) in [(0usize, 0.0f32), (12, 0.5), (16, 0.0), (28, 0.5)] {
            let bytes = value.to_le_bytes();
            texinfo[offset..offset + 4].copy_from_slice(&bytes);
        }
        texinfo[40..52].copy_from_slice(b"textures/tex");
        let mut face = vec![0u8; 20];
        face[4..8].copy_from_slice(&0u32.to_le_bytes());
        face[8..10].copy_from_slice(&3u16.to_le_bytes());
        face[10..12].copy_from_slice(&0u16.to_le_bytes());
        let mut edges = Vec::new();
        for pair in [[0u16, 1], [1, 2], [2, 0]] {
            edges.extend_from_slice(&pair[0].to_le_bytes());
            edges.extend_from_slice(&pair[1].to_le_bytes());
        }
        let mut surfedges = Vec::new();
        for value in [0i32, 1, 2] {
            surfedges.extend_from_slice(&value.to_le_bytes());
        }
        let lumps: [(&[u8], usize); 5] = [
            (&vertexes, 2),
            (&texinfo, 5),
            (&face, 6),
            (&edges, 11),
            (&surfedges, 12),
        ];
        let mut data = vec![0u8; 8 + 19 * 8];
        data[..4].copy_from_slice(b"IBSP");
        data[4..8].copy_from_slice(&38i32.to_le_bytes());
        let mut cursor = 8 + 19 * 8;
        for (bytes, index) in lumps {
            data[8 + index * 8..8 + index * 8 + 4].copy_from_slice(&(cursor as u32).to_le_bytes());
            data[8 + index * 8 + 4..8 + index * 8 + 8].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
            data.extend_from_slice(bytes);
            cursor += bytes.len();
        }
        let resources: BTreeMap<String, Vec<u8>> = [("tex.png".to_string(), pmx_png_stub())].into_iter().collect();
        let imported = import_asset_with_strictness(AssetFormat::Q2Bsp, &data, &resources, true, None)
            .expect("q2bsp imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
        assert_eq!(imported.report.materials, 2);
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 3);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("q2bsp doc json");
        let (min, max) = vertex_bounds(&doc, "q2bsp_tex_face_0");
        assert!(min.iter().zip([0.0, 0.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{min:?}");
        assert!(max.iter().zip([10.0, 10.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{max:?}");
        assert!(import_asset_with_strictness(AssetFormat::Q2Bsp, &data, &BTreeMap::new(), true, None).is_err());
        assert!(import_asset(AssetFormat::Q2Bsp, b"NOTQ").is_err());
        let mut wrong_version = data.clone();
        wrong_version[4..8].copy_from_slice(&46i32.to_le_bytes());
        assert!(import_asset(AssetFormat::Q2Bsp, &wrong_version).is_err());
    }

    #[test]
    fn dff_reads_rw_clump_atomic_geometry() {
        fn chunk(id: u32, version: u32, payload: &[u8]) -> Vec<u8> {
            let mut out = Vec::with_capacity(12 + payload.len());
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&version.to_le_bytes());
            out.extend_from_slice(payload);
            out
        }
        let rw_version = 0x1803_FFFFu32;
        let mut geom_struct = Vec::new();
        geom_struct.extend_from_slice(&0u16.to_le_bytes());
        geom_struct.push(0);
        geom_struct.push(0);
        geom_struct.extend_from_slice(&1u32.to_le_bytes());
        geom_struct.extend_from_slice(&3u32.to_le_bytes());
        geom_struct.extend_from_slice(&1u32.to_le_bytes());
        for value in [1u16, 0, 0, 2] {
            geom_struct.extend_from_slice(&value.to_le_bytes());
        }
        for value in [0.0f32, 0.0, 0.0, 10.0] {
            geom_struct.extend_from_slice(&value.to_le_bytes());
        }
        geom_struct.extend_from_slice(&1u32.to_le_bytes());
        geom_struct.extend_from_slice(&0u32.to_le_bytes());
        for point in [[0.0f32, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0]] {
            for value in point {
                geom_struct.extend_from_slice(&value.to_le_bytes());
            }
        }
        let mut material_struct = Vec::new();
        material_struct.extend_from_slice(&0u32.to_le_bytes());
        material_struct.extend_from_slice(&[255, 0, 0, 255]);
        material_struct.extend_from_slice(&0u32.to_le_bytes());
        material_struct.extend_from_slice(&0u32.to_le_bytes());
        for value in [1.0f32, 0.0, 1.0] {
            material_struct.extend_from_slice(&value.to_le_bytes());
        }
        let material = chunk(0x0007, rw_version, &chunk(0x0001, rw_version, &material_struct));
        let mut mat_list_struct = Vec::new();
        mat_list_struct.extend_from_slice(&1u32.to_le_bytes());
        mat_list_struct.extend_from_slice(&(-1i32).to_le_bytes());
        let mut mat_list = chunk(0x0001, rw_version, &mat_list_struct);
        mat_list.extend_from_slice(&material);
        let mut geometry = chunk(0x0001, rw_version, &geom_struct);
        geometry.extend_from_slice(&chunk(0x0008, rw_version, &mat_list));
        let geometry = chunk(0x000F, rw_version, &geometry);
        let mut geom_list_struct = Vec::new();
        geom_list_struct.extend_from_slice(&1u32.to_le_bytes());
        let mut geom_list = chunk(0x0001, rw_version, &geom_list_struct);
        geom_list.extend_from_slice(&geometry);
        let geom_list = chunk(0x001A, rw_version, &geom_list);

        let mut frame_struct = Vec::new();
        frame_struct.extend_from_slice(&1u32.to_le_bytes());
        for value in [1.0f32, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0] {
            frame_struct.extend_from_slice(&value.to_le_bytes());
        }
        frame_struct.extend_from_slice(&(-1i32).to_le_bytes());
        frame_struct.extend_from_slice(&0u32.to_le_bytes());
        let frame_list = chunk(0x000E, rw_version, &chunk(0x0001, rw_version, &frame_struct));

        let mut atomic_struct = Vec::new();
        for value in [0u32, 0, 0, 0] {
            atomic_struct.extend_from_slice(&value.to_le_bytes());
        }
        let atomic = chunk(0x0014, rw_version, &chunk(0x0001, rw_version, &atomic_struct));

        let mut clump_struct = Vec::new();
        clump_struct.extend_from_slice(&1u32.to_le_bytes());
        let mut clump = chunk(0x0001, rw_version, &clump_struct);
        clump.extend_from_slice(&frame_list);
        clump.extend_from_slice(&geom_list);
        clump.extend_from_slice(&atomic);
        let data = chunk(0x0010, rw_version, &clump);

        let imported = import_asset_with_strictness(AssetFormat::Dff, &data, &BTreeMap::new(), true, None)
            .expect("dff imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
        assert_eq!(imported.report.materials, 2);
        assert_eq!(imported.report.textures, 0);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("dff doc json");
        let (min, max) = vertex_bounds(&doc, "dff_atomic_1");
        assert!(min.iter().zip([0.0, 0.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{min:?}");
        assert!(max.iter().zip([10.0, 10.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{max:?}");
        assert!(import_asset_with_strictness(AssetFormat::Dff, b"NOTD", &BTreeMap::new(), true, None).is_err());
        let bad = chunk(0x0010, rw_version, &chunk(0x0001, rw_version, &0u32.to_le_bytes()));
        assert!(import_asset_with_strictness(AssetFormat::Dff, &bad, &BTreeMap::new(), true, None).is_err());
    }

    #[test]
    fn mdc_reads_idpc_frame_and_compressed_vertices() {
        let mut surface = vec![0u8; 124];
        surface[0..4].copy_from_slice(&7u32.to_le_bytes());
        surface[4..7].copy_from_slice(b"tri");
        surface[72..76].copy_from_slice(&1u32.to_le_bytes());
        surface[76..80].copy_from_slice(&1u32.to_le_bytes());
        surface[80..84].copy_from_slice(&1u32.to_le_bytes());
        surface[84..88].copy_from_slice(&3u32.to_le_bytes());
        surface[88..92].copy_from_slice(&1u32.to_le_bytes());
        let mut body = Vec::new();
        let ofs_triangles = 124 + body.len();
        for value in [0u32, 2, 1] {
            body.extend_from_slice(&value.to_le_bytes());
        }
        let ofs_shaders = 124 + body.len();
        body.extend_from_slice(&vec![0u8; 68]);
        let ofs_tex_coords = 124 + body.len();
        for uv in [[0.0f32, 0.0], [1.0, 0.0], [0.0, 1.0]] {
            for value in uv {
                body.extend_from_slice(&value.to_le_bytes());
            }
        }
        let ofs_base = 124 + body.len();
        for point in [[0i16, 0, 0], [640, 0, 0], [0, -640, 0]] {
            for value in point {
                body.extend_from_slice(&value.to_le_bytes());
            }
            body.extend_from_slice(&0u16.to_le_bytes());
        }
        let ofs_comp = 124 + body.len();
        for _ in 0..3 {
            body.extend_from_slice(&[127, 127, 127, 0]);
        }
        let ofs_frame_base = 124 + body.len();
        body.extend_from_slice(&0u16.to_le_bytes());
        let ofs_frame_comp = 124 + body.len();
        body.extend_from_slice(&0u16.to_le_bytes());
        let ofs_end = 124 + body.len();
        for (offset, value) in [
            (92usize, ofs_triangles),
            (96, ofs_shaders),
            (100, ofs_tex_coords),
            (104, ofs_base),
            (108, ofs_comp),
            (112, ofs_frame_base),
            (116, ofs_frame_comp),
            (120, ofs_end),
        ] {
            surface[offset..offset + 4].copy_from_slice(&(value as u32).to_le_bytes());
        }
        let ofs_frame_infos = 108usize;
        let ofs_surfaces = 108 + 56;
        let mut header = vec![0u8; 108];
        header[..4].copy_from_slice(b"IDPC");
        header[4..8].copy_from_slice(&2u32.to_le_bytes());
        header[8..11].copy_from_slice(b"tri");
        header[76..80].copy_from_slice(&1u32.to_le_bytes());
        header[84..88].copy_from_slice(&1u32.to_le_bytes());
        header[92..96].copy_from_slice(&(ofs_frame_infos as u32).to_le_bytes());
        header[104..108].copy_from_slice(&(ofs_surfaces as u32).to_le_bytes());
        let mut frame_info = vec![0u8; 56];
        // localOrigin at byte 24 is zero; radius 100 at byte 36.
        frame_info[36..40].copy_from_slice(&100.0f32.to_le_bytes());
        let mut data = header;
        data.extend_from_slice(&frame_info);
        data.extend_from_slice(&surface);
        data.extend_from_slice(&body);

        let imported = import_asset_with_strictness(AssetFormat::Mdc, &data, &BTreeMap::new(), true, None)
            .expect("mdc imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
        assert_eq!(imported.report.materials, 2);
        assert_eq!(imported.report.textures, 0);
        assert_eq!(imported.report.uv_corners, 3);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("mdc doc json");
        let (min, max) = vertex_bounds(&doc, "tri");
        assert!(min.iter().zip([0.0, 0.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{min:?}");
        assert!(max.iter().zip([10.0, 0.0, 10.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{max:?}");
        assert!(import_asset_with_strictness(AssetFormat::Mdc, b"NOTM", &BTreeMap::new(), true, None).is_err());
        let mut wrong_version = data.clone();
        wrong_version[4..8].copy_from_slice(&3u32.to_le_bytes());
        assert!(import_asset_with_strictness(AssetFormat::Mdc, &wrong_version, &BTreeMap::new(), true, None).is_err());
    }

    fn zip_store(entries: &[(&str, &[u8])]) -> Vec<u8> {
        fn crc32(bytes: &[u8]) -> u32 {
            let mut crc = 0xFFFF_FFFFu32;
            for &byte in bytes {
                crc ^= byte as u32;
                for _ in 0..8 {
                    let mask = (crc & 1).wrapping_neg();
                    crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
                }
            }
            !crc
        }
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, bytes) in entries {
            let name_bytes = name.as_bytes();
            let crc = crc32(bytes);
            let offset = out.len() as u32;
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(bytes);

            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            central.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name_bytes);
        }
        let cd_offset = out.len() as u32;
        let cd_size = central.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn usdz_reads_zip_wrapped_usda_layer_and_texture_member() {
        let layer = r#"#usda 1.0
(
    defaultPrim = "World"
    metersPerUnit = 0.001
    upAxis = "Y"
)

def Xform "World"
{
    def Mesh "Tri"
    {
        int[] faceVertexCounts = [3]
        int[] faceVertexIndices = [0, 1, 2]
        point3f[] points = [(0, 0, 0), (10, 0, 0), (0, 10, 0)]
        texCoord2f[] primvars:st = [(0, 0), (1, 0), (0, 1)] (
            interpolation = "faceVarying"
        )
        rel material:binding = </World/Looks/PanelMat>
    }

    def Scope "Looks"
    {
        def Material "PanelMat"
        {
            token outputs:surface.connect = </World/Looks/PanelMat/PreviewSurface.outputs:surface>
            def Shader "PreviewSurface"
            {
                uniform token info:id = "UsdPreviewSurface"
                color3f inputs:diffuseColor = (1, 1, 1)
                asset inputs:file = @texts/tex.png@ (
                    colorSpace = "sRGB"
                )
                float inputs:roughness = 0.5
            }
        }
    }
}
"#;
        let png = pmx_png_stub();
        let data = zip_store(&[("model.usda", layer.as_bytes()), ("texts/tex.png", &png)]);
        let imported = import_asset_with_strictness(AssetFormat::Usdz, &data, &BTreeMap::new(), true, None)
            .expect("usdz imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.vertices, 3);
        assert_eq!(imported.report.faces, 1);
        assert_eq!(imported.report.materials, 2);
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 3);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("usdz doc json");
        let (min, max) = vertex_bounds(&doc, "Tri");
        assert!(min.iter().zip([0.0, 0.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{min:?}");
        assert!(max.iter().zip([10.0, 10.0, 0.0]).all(|(a, b)| (a - b).abs() < 1e-4), "{max:?}");
        assert!(import_asset_with_strictness(AssetFormat::Usdz, b"NOTZ", &BTreeMap::new(), true, None).is_err());
        let binary_layer = zip_store(&[("model.usdc", b"PXR-USDC")]);
        assert!(import_asset_with_strictness(AssetFormat::Usdz, &binary_layer, &BTreeMap::new(), true, None).is_err());
    }

    fn static_test_document() -> media_mesh::MeshDocument {
        use media_mesh::{Mesh, MeshDocument};
        let mut document = MeshDocument::new();
        let mut mesh = Mesh::boxy([20.0, 20.0, 20.0]);
        let slot = document.add_material("paint", "#e62828").expect("paint material");
        for face in mesh.faces().map(|face| face.id).collect::<Vec<_>>() {
            mesh.set_material(face, slot).expect("assign face material");
        }
        let definition = document.add_definition("crate", mesh).expect("definition");
        document
            .add_object("crate-a", definition, geometry::Affine3::translate([80.0, 35.0, 0.0]))
            .expect("placement");
        document
    }

    fn assert_bounds_close(min: &[f64; 3], max: &[f64; 3], expected_min: [f64; 3], expected_max: [f64; 3]) {
        assert!(min.iter().zip(expected_min).all(|(a, b)| (a - b).abs() < 1e-3), "min {min:?}");
        assert!(max.iter().zip(expected_max).all(|(a, b)| (a - b).abs() < 1e-3), "max {max:?}");
    }

    fn first_definition_name(document: &serde_json::Value) -> String {
        document["definitions"][0]["name"].as_str().expect("definition name").to_owned()
    }

    #[test]
    fn static_stl_ply_and_off_exports_roundtrip_geometry_colour_and_transform() {
        let document = static_test_document();
        let expected_min = [70.0, 25.0, -10.0];
        let expected_max = [90.0, 45.0, 10.0];

        let stl = export_static_document(&document, StaticExportFormat::Stl).expect("stl export");
        assert_eq!(stl.format, StaticExportFormat::Stl);
        assert!(stl.resources.is_empty());
        assert!(stl.losses.iter().any(|loss| loss.code == "materials-omitted"));
        assert_eq!(&stl.bytes[..5], b"Open3");
        let triangles = u32::from_le_bytes([stl.bytes[80], stl.bytes[81], stl.bytes[82], stl.bytes[83]]);
        assert_eq!(triangles, 12);
        let imported = import_asset(AssetFormat::Stl, &stl.bytes).expect("stl roundtrip");
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("stl json");
        let (min, max) = vertex_bounds(&doc, &first_definition_name(&doc));
        assert_bounds_close(&min, &max, expected_min, expected_max);
        assert_eq!(imported.report.faces, 12);

        let ply = export_static_document(&document, StaticExportFormat::Ply).expect("ply export");
        assert!(ply.bytes.starts_with(b"ply\nformat binary_little_endian 1.0"));
        assert!(ply.losses.iter().all(|loss| loss.code != "materials-omitted"));
        let imported = import_asset(AssetFormat::Ply, &ply.bytes).expect("ply roundtrip");
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("ply json");
        let (min, max) = vertex_bounds(&doc, &first_definition_name(&doc));
        assert_bounds_close(&min, &max, expected_min, expected_max);
        assert_eq!(imported.report.faces, 12, "PLY polygons fan-triangulate on import");
        assert_eq!(imported.report.materials, 3, "default, neutral fallback and baked face colour");

        let off = export_static_document(&document, StaticExportFormat::Off).expect("off export");
        assert!(off.bytes.starts_with(b"COFF\n"));
        let imported = import_asset(AssetFormat::Off, &off.bytes).expect("off roundtrip");
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("off json");
        let (min, max) = vertex_bounds(&doc, &first_definition_name(&doc));
        assert_bounds_close(&min, &max, expected_min, expected_max);
        assert_eq!(imported.report.faces, 12, "OFF fan-triangulates polygons on import");
        assert_eq!(imported.report.materials, 3, "default, neutral fallback and baked face colour");
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
    }

    #[test]
    fn stl_export_skips_zero_area_triangles_and_reports_loss() {
        use media_mesh::{Mesh, MeshDocument};
        let mut document = MeshDocument::new();
        let mut mesh = Mesh::new();
        let points = [[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [4.0, 0.0, 0.0], [0.0, 2.0, 0.0], [2.0, 2.0, 0.0]];
        let ids: Vec<_> = points.iter().map(|point| mesh.add_vertex(*point)).collect();
        mesh.add_face(&[ids[0], ids[1], ids[2]]).expect("collinear face");
        mesh.add_face(&[ids[0], ids[3], ids[4]]).expect("solid face");
        let definition = document.add_definition("mixed", mesh).expect("definition");
        document.add_object("mixed-a", definition, geometry::Affine3::translate([0.0, 0.0, 0.0])).expect("placement");
        let stl = export_static_document(&document, StaticExportFormat::Stl).expect("stl export");
        let triangles = u32::from_le_bytes([stl.bytes[80], stl.bytes[81], stl.bytes[82], stl.bytes[83]]);
        assert_eq!(triangles, 1, "collinear facet omitted");
        assert_eq!(stl.bytes.len(), 84 + 50);
        let loss = stl
            .losses
            .iter()
            .find(|loss| loss.code == "degenerate-triangles-omitted")
            .expect("degenerate loss");
        assert!(loss.detail.contains("1 zero-area"), "{}", loss.detail);
        let imported = import_asset(AssetFormat::Stl, &stl.bytes).expect("stl roundtrip");
        assert_eq!(imported.report.faces, 1);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
    }

    #[test]
    fn usda_and_usdz_exports_roundtrip_materials_uvs_and_textures() {
        use media_mesh::{Mesh, MeshDocument};
        let mut document = MeshDocument::new();
        let texture = document.add_texture("panel", "image/png", pmx_png_stub()).expect("texture");
        let material = document.add_material("paint", "#ffffff").expect("material");
        document.assign_texture(material, Some(texture)).expect("bind texture");
        document.set_material_pbr_factors(material, Some(0.25), Some(0.6), None).expect("pbr");
        document
            .set_material_surface(material, media_mesh::MaterialAlphaMode::Opaque, 0.5, true)
            .expect("surface");
        document
            .set_material_emission(
                material,
                Some(media_mesh::EmissionLayer {
                    texture: None,
                    mask: None,
                    color: [0.2, 0.3, 0.4],
                    strength: 2.0,
                    mode: media_mesh::EmissionMode::GltfAdd,
                }),
            )
            .expect("emission");
        let mut mesh = Mesh::new();
        let ids: Vec<_> = [[0.0, 0.0, 0.0], [20.0, 0.0, 0.0], [20.0, 20.0, 0.0], [0.0, 20.0, 0.0]]
            .iter()
            .map(|point| mesh.add_vertex(*point))
            .collect();
        let face = mesh.add_face(&ids).expect("face");
        for (corner, uv) in [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]].into_iter().enumerate() {
            mesh.set_corner_uv(face, corner, uv).expect("uv");
        }
        mesh.set_material(face, material).expect("face material");
        let definition = document.add_definition("panel", mesh).expect("definition");
        document
            .add_object("panel-a", definition, geometry::Affine3::translate([30.0, 10.0, 5.0]))
            .expect("placement");
        let expected_min = [30.0, 10.0, 5.0];
        let expected_max = [50.0, 30.0, 5.0];

        let usda = export_static_document(&document, StaticExportFormat::Usda).expect("usda export");
        let text = String::from_utf8(usda.bytes.clone()).expect("usda text");
        assert!(text.starts_with("#usda 1.0"));
        assert!(text.contains("def Mesh \"panel_a\""), "{text}");
        assert!(text.contains("def Material \"paint\""));
        assert!(text.contains("uniform bool doubleSided = 1"), "{text}");
        assert!(text.contains("color3f inputs:emissiveColor = (0.4, 0.6, 0.8)"), "{text}");
        assert!(text.contains("asset inputs:file = @textures/panel.png@"));
        assert_eq!(usda.resources.len(), 1);
        assert!(usda.resources.contains_key("textures/panel.png"));
        let imported =
            import_asset_with_resources(AssetFormat::Usda, &usda.bytes, &usda.resources).expect("usda roundtrip");
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("usda json");
        let (min, max) = vertex_bounds(&doc, &first_definition_name(&doc));
        assert_bounds_close(&min, &max, expected_min, expected_max);
        assert_eq!(imported.report.faces, 2, "USDA quads triangulate on import");
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 6);
        assert_eq!(imported.report.materials, 2);
        let materials = doc["materials"].as_array().expect("materials");
        assert!(materials.iter().any(|slot| slot["name"] == "paint"), "{materials:?}");

        let usdz = export_static_document(&document, StaticExportFormat::Usdz).expect("usdz export");
        assert!(usdz.resources.is_empty(), "USDZ resources are stored inside the archive");
        assert!(usdz.bytes.starts_with(b"PK\x03\x04"));
        let imported = import_asset_with_strictness(AssetFormat::Usdz, &usdz.bytes, &BTreeMap::new(), true, None)
            .expect("usdz roundtrip");
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("usdz json");
        let (min, max) = vertex_bounds(&doc, &first_definition_name(&doc));
        assert_bounds_close(&min, &max, expected_min, expected_max);
        assert_eq!(imported.report.faces, 2, "USDZ quads triangulate on import");
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 6);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
    }

    #[test]
    fn obj_mtl_and_collada_exports_roundtrip_materials_uvs_normals_and_textures() {
        use media_mesh::{Mesh, MeshDocument};
        let mut document = MeshDocument::new();
        let texture = document.add_texture("panel", "image/png", pmx_png_stub()).expect("texture");
        let material = document.add_material("paint", "#336699").expect("material");
        document.assign_texture(material, Some(texture)).expect("bind texture");
        document.set_material_base_factor(material, Some([0.2, 0.4, 0.8, 0.75])).expect("base factor");
        document.set_material_pbr_factors(material, Some(0.25), Some(0.6), None).expect("pbr");
        document
            .set_material_surface(material, media_mesh::MaterialAlphaMode::Blend, 0.5, true)
            .expect("surface");
        let mut mesh = Mesh::new();
        let ids: Vec<_> = [[0.0, 0.0, 0.0], [20.0, 0.0, 0.0], [20.0, 20.0, 0.0], [0.0, 20.0, 0.0]]
            .iter()
            .map(|point| mesh.add_vertex(*point))
            .collect();
        let face = mesh.add_face(&ids).expect("face");
        for (corner, uv) in [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]].into_iter().enumerate() {
            mesh.set_corner_uv(face, corner, uv).expect("uv");
            mesh.set_corner_normal(face, corner, [0.0, 0.0, 1.0]).expect("normal");
        }
        mesh.set_material(face, material).expect("face material");
        let definition = document.add_definition("panel", mesh).expect("definition");
        document
            .add_object("panel-a", definition, geometry::Affine3::translate([30.0, 10.0, 5.0]))
            .expect("placement");
        let expected_min = [30.0, 10.0, 5.0];
        let expected_max = [50.0, 30.0, 5.0];

        let obj = export_static_document(&document, StaticExportFormat::Obj).expect("obj export");
        let text = String::from_utf8(obj.bytes.clone()).expect("obj text");
        assert!(text.starts_with("# Open3D native OBJ export\nmtllib scene.mtl\n"), "{text}");
        assert!(text.contains("\nvt "), "{text}");
        assert!(text.contains("\nvn 0 0 1"), "{text}");
        assert!(text.contains("usemtl paint"), "{text}");
        assert!(text.contains("\nf 1/1/1 2/2/1 3/3/1 4/4/1\n"), "{text}");
        assert_eq!(obj.resources.len(), 2, "{:?}", obj.resources.keys().collect::<Vec<_>>());
        let mtl = String::from_utf8(obj.resources["scene.mtl"].clone()).expect("mtl text");
        assert!(mtl.contains("newmtl paint"), "{mtl}");
        assert!(mtl.contains("Kd 0.2 0.4 0.8"), "{mtl}");
        assert!(mtl.contains("d 0.75"), "{mtl}");
        assert!(mtl.contains("illum 2"), "{mtl}");
        assert!(mtl.contains("map_Kd textures/panel.png"), "{mtl}");
        assert!(obj.resources.contains_key("textures/panel.png"));
        let codes: Vec<&str> = obj.losses.iter().map(|loss| loss.code.as_str()).collect();
        assert!(codes.contains(&"material-shading-reduced"), "{codes:?}");
        assert!(codes.contains(&"alpha-mode-simplified"), "{codes:?}");
        let imported = import_asset_with_resources(AssetFormat::Obj, &obj.bytes, &obj.resources).expect("obj roundtrip");
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("obj json");
        let (min, max) = vertex_bounds(&doc, &first_definition_name(&doc));
        assert_bounds_close(&min, &max, expected_min, expected_max);
        assert_eq!(imported.report.faces, 1, "OBJ keeps its quad");
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 4);
        assert_eq!(imported.report.materials, 2);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let slots = doc["materials"].as_array().expect("obj materials");
        let paint = slots.iter().find(|slot| slot["name"] == "paint").expect("paint material");
        assert_eq!(paint["alphaMode"], "BLEND");
        assert_eq!(paint["doubleSided"], true);
        assert_eq!(paint["texture"], 0);
        let factor = paint["baseColorFactor"].as_array().expect("obj factor");
        for (actual, expected) in factor.iter().zip([0.2, 0.4, 0.8, 0.75]) {
            assert!((actual.as_f64().expect("number") - expected).abs() < 1e-4, "{factor:?}");
        }

        let dae = export_static_document(&document, StaticExportFormat::Dae).expect("dae export");
        let text = String::from_utf8(dae.bytes.clone()).expect("dae text");
        assert!(text.starts_with("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<COLLADA "), "{text}");
        assert!(text.contains("<unit name=\"millimeter\" meter=\"0.001\"/>"), "{text}");
        assert!(text.contains("<up_axis>Y_UP</up_axis>"), "{text}");
        assert!(text.contains("<geometry id=\"geom_1\" name=\"panel-a\">"), "{text}");
        assert!(text.contains("<polylist material=\"sym_1\" count=\"1\">"), "{text}");
        assert!(text.contains("<input semantic=\"NORMAL\""), "{text}");
        assert!(text.contains("<input semantic=\"TEXCOORD\""), "{text}");
        assert!(text.contains("<double_sided>1</double_sided>"), "{text}");
        assert!(text.contains("<init_from>textures/panel.png</init_from>"), "{text}");
        assert_eq!(dae.resources.len(), 1);
        assert!(dae.resources.contains_key("textures/panel.png"));
        let codes: Vec<&str> = dae.losses.iter().map(|loss| loss.code.as_str()).collect();
        assert!(codes.contains(&"material-shading-reduced"), "{codes:?}");
        assert!(codes.contains(&"alpha-mode-simplified"), "{codes:?}");
        let imported = import_asset_with_resources(AssetFormat::Collada, &dae.bytes, &dae.resources).expect("dae roundtrip");
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("dae json");
        let (min, max) = vertex_bounds(&doc, &first_definition_name(&doc));
        assert_bounds_close(&min, &max, expected_min, expected_max);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.faces, 2, "COLLADA quads triangulate on import");
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 6);
        assert_eq!(imported.report.materials, 2);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let slots = doc["materials"].as_array().expect("dae materials");
        let paint = slots.iter().find(|slot| slot["name"] == "paint").expect("paint material");
        assert_eq!(paint["alphaMode"], "BLEND");
        assert_eq!(paint["doubleSided"], true);
        assert_eq!(paint["texture"], 0);
        let factor = paint["baseColorFactor"].as_array().expect("dae factor");
        for (actual, expected) in factor.iter().zip([0.2, 0.4, 0.8, 0.75]) {
            assert!((actual.as_f64().expect("number") - expected).abs() < 2e-3, "{factor:?}");
        }
        let roughness = paint["roughnessFactor"].as_f64().expect("dae roughness");
        assert!((roughness - 0.6).abs() < 1e-3, "{roughness}");

        let gltf = export_static_document(&document, StaticExportFormat::Gltf).expect("gltf export");
        let json: serde_json::Value = serde_json::from_slice(&gltf.bytes).expect("gltf json");
        assert_eq!(json["asset"]["version"], "2.0");
        assert_eq!(json["buffers"][0]["uri"], "scene.bin");
        assert_eq!(json["nodes"][0]["name"], "panel-a");
        assert_eq!(json["materials"][0]["name"], "paint");
        assert_eq!(json["materials"][0]["alphaMode"], "BLEND");
        assert_eq!(json["materials"][0]["doubleSided"], true);
        let json_metallic = json["materials"][0]["pbrMetallicRoughness"]["metallicFactor"].as_f64().expect("json metallic");
        assert!((json_metallic - 0.25).abs() < 1e-5, "{json_metallic}");
        let json_roughness = json["materials"][0]["pbrMetallicRoughness"]["roughnessFactor"].as_f64().expect("json roughness");
        assert!((json_roughness - 0.6).abs() < 1e-5, "{json_roughness}");
        assert!(json["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["index"].is_u64());
        let attributes = &json["meshes"][0]["primitives"][0]["attributes"];
        assert!(attributes["POSITION"].is_u64(), "{json}");
        assert!(attributes["NORMAL"].is_u64(), "{json}");
        assert!(attributes["TEXCOORD_0"].is_u64(), "{json}");
        assert_eq!(gltf.resources.len(), 2, "{:?}", gltf.resources.keys().collect::<Vec<_>>());
        assert!(gltf.resources.contains_key("scene.bin"));
        assert!(gltf.resources.contains_key("textures/panel.png"));
        let codes: Vec<&str> = gltf.losses.iter().map(|loss| loss.code.as_str()).collect();
        assert!(!codes.contains(&"material-shading-reduced"), "{codes:?}");
        assert!(codes.contains(&"polygons-triangulated"), "{codes:?}");
        assert!(codes.contains(&"unused-materials-omitted"), "{codes:?}");
        let imported = import_asset_with_resources(AssetFormat::Gltf, &gltf.bytes, &gltf.resources).expect("gltf roundtrip");
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("gltf json document");
        let (min, max) = vertex_bounds(&doc, &first_definition_name(&doc));
        assert_bounds_close(&min, &max, expected_min, expected_max);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.faces, 2, "glTF primitives triangulate on import");
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 6);
        assert_eq!(imported.report.materials, 2);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let slots = doc["materials"].as_array().expect("gltf materials");
        let paint = slots.iter().find(|slot| slot["name"] == "paint").expect("gltf paint material");
        assert_eq!(paint["alphaMode"], "BLEND");
        assert_eq!(paint["doubleSided"], true);
        assert_eq!(paint["texture"], 0);
        let roughness = paint["roughnessFactor"].as_f64().expect("gltf roughness");
        assert!((roughness - 0.6).abs() < 1e-4, "{roughness}");
        let metallic = paint["metallicFactor"].as_f64().expect("gltf metallic");
        assert!((metallic - 0.25).abs() < 1e-4, "{metallic}");
    }

    #[test]
    fn threemf_export_roundtrips_colours_textures_and_uvs() {
        use media_mesh::{Mesh, MeshDocument};
        let mut document = MeshDocument::new();
        let texture = document.add_texture("panel", "image/png", pmx_png_stub()).expect("texture");
        let paint = document.add_material("paint", "#ffffff").expect("material");
        document.assign_texture(paint, Some(texture)).expect("bind texture");
        document
            .set_material_surface(paint, media_mesh::MaterialAlphaMode::Opaque, 0.5, true)
            .expect("double-sided paint");
        let solid = document.add_material("solid", "#cc3344").expect("solid material");
        document
            .set_material_surface(solid, media_mesh::MaterialAlphaMode::Opaque, 0.5, false)
            .expect("single-sided solid");
        let mut mesh = Mesh::new();
        let textured: Vec<_> = [[0.0, 0.0, 0.0], [20.0, 0.0, 0.0], [20.0, 20.0, 0.0], [0.0, 20.0, 0.0]]
            .iter()
            .map(|point| mesh.add_vertex(*point))
            .collect();
        let face = mesh.add_face(&textured).expect("textured face");
        for (corner, uv) in [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]].into_iter().enumerate() {
            mesh.set_corner_uv(face, corner, uv).expect("uv");
            mesh.set_corner_normal(face, corner, [0.0, 0.0, 1.0]).expect("normal");
        }
        mesh.set_material(face, paint).expect("face material");
        let plain: Vec<_> = [[40.0, 0.0, 0.0], [60.0, 0.0, 0.0], [60.0, 20.0, 0.0], [40.0, 20.0, 0.0]]
            .iter()
            .map(|point| mesh.add_vertex(*point))
            .collect();
        let second = mesh.add_face(&plain).expect("solid face");
        mesh.set_material(second, solid).expect("solid material");
        let definition = document.add_definition("panel", mesh).expect("definition");
        document
            .add_object("panel-a", definition, geometry::Affine3::translate([30.0, 10.0, 5.0]))
            .expect("placement");
        let expected_min = [30.0, 10.0, 5.0];
        let expected_max = [90.0, 30.0, 5.0];

        let package = export_static_document(&document, StaticExportFormat::ThreeMf).expect("3mf export");
        assert_eq!(package.format.name(), "3mf");
        assert!(package.resources.is_empty(), "3MF resources are stored inside the package");
        assert!(package.bytes.starts_with(b"PK\x03\x04"));
        let codes: Vec<&str> = package.losses.iter().map(|loss| loss.code.as_str()).collect();
        assert!(!codes.contains(&"material-shading-reduced"), "{codes:?}");
        assert!(codes.contains(&"normals-omitted"), "{codes:?}");
        assert!(codes.contains(&"polygons-triangulated"), "{codes:?}");
        assert!(codes.contains(&"unused-materials-omitted"), "{codes:?}");
        assert!(codes.contains(&"double-sided-simplified"), "{codes:?}");
        let imported = import_asset_with_strictness(AssetFormat::ThreeMf, &package.bytes, &BTreeMap::new(), true, None)
            .expect("3mf roundtrip");
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("3mf json");
        let (min, max) = vertex_bounds(&doc, &first_definition_name(&doc));
        assert_bounds_close(&min, &max, expected_min, expected_max);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.faces, 4, "3MF triangle meshes triangulate the two quads");
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 6);
        assert_eq!(imported.report.materials, 4, "default, fallback, base colour and texture materials");
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let slots = doc["materials"].as_array().expect("3mf materials");
        let textured_slot = slots.iter().find(|slot| slot["texture"] == 0).expect("textured material");
        assert_eq!(textured_slot["doubleSided"], true);
        let colour_slot = slots
            .iter()
            .find(|slot| slot["name"].as_str().is_some_and(|name| name.starts_with("3mf_rgba_")))
            .expect("colour material");
        let factor = colour_slot["baseColorFactor"].as_array().expect("3mf colour factor");
        for (actual, expected) in factor.iter().zip([0.6038274f64, 0.033104762, 0.057805434, 1.0]) {
            assert!((actual.as_f64().expect("number") - expected).abs() < 1e-4, "{factor:?}");
        }
    }

    #[test]
    fn x3d_export_roundtrips_polygons_materials_textures_and_normals() {
        use media_mesh::{Mesh, MeshDocument};
        let mut document = MeshDocument::new();
        let texture = document.add_texture("panel", "image/png", pmx_png_stub()).expect("texture");
        let material = document.add_material("paint", "#336699").expect("material");
        document.assign_texture(material, Some(texture)).expect("bind texture");
        document.set_material_base_factor(material, Some([0.2, 0.4, 0.8, 0.75])).expect("base factor");
        document.set_material_pbr_factors(material, Some(0.25), Some(0.6), None).expect("pbr");
        document
            .set_material_surface(material, media_mesh::MaterialAlphaMode::Blend, 0.5, true)
            .expect("surface");
        let mut mesh = Mesh::new();
        let ids: Vec<_> = [[0.0, 0.0, 0.0], [20.0, 0.0, 0.0], [20.0, 20.0, 0.0], [0.0, 20.0, 0.0]]
            .iter()
            .map(|point| mesh.add_vertex(*point))
            .collect();
        let face = mesh.add_face(&ids).expect("face");
        for (corner, uv) in [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]].into_iter().enumerate() {
            mesh.set_corner_uv(face, corner, uv).expect("uv");
            mesh.set_corner_normal(face, corner, [0.0, 0.0, 1.0]).expect("normal");
        }
        mesh.set_material(face, material).expect("face material");
        let definition = document.add_definition("panel", mesh).expect("definition");
        document
            .add_object("panel-a", definition, geometry::Affine3::translate([30.0, 10.0, 5.0]))
            .expect("placement");
        let expected_min = [30.0, 10.0, 5.0];
        let expected_max = [50.0, 30.0, 5.0];

        let exported = export_static_document(&document, StaticExportFormat::X3d).expect("x3d export");
        assert_eq!(exported.format.name(), "x3d");
        let text = String::from_utf8(exported.bytes.clone()).expect("x3d text");
        assert!(text.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"), "{text}");
        assert!(text.contains("<X3D profile=\"Immersive\" version=\"3.3\""), "{text}");
        assert!(text.contains("<Shape DEF=\"panel_a\">"), "{text}");
        assert!(text.contains("<Material DEF=\"paint\" diffuseColor=\"0.2 0.4 0.8\" transparency=\"0.25\""), "{text}");
        assert!(text.contains("coordIndex=\"0 1 2 3 -1\""), "{text}");
        assert!(text.contains("<Normal vector=\"0 0 1 0 0 1 0 0 1 0 0 1\"/>"), "{text}");
        assert!(text.contains("<TextureCoordinate point=\"0 0 1 0 1 1 0 1\"/>"), "{text}");
        assert_eq!(exported.resources.len(), 1);
        assert!(exported.resources.contains_key("textures/panel.png"));
        let codes: Vec<&str> = exported.losses.iter().map(|loss| loss.code.as_str()).collect();
        assert!(codes.contains(&"material-shading-reduced"), "{codes:?}");
        assert!(codes.contains(&"alpha-mode-simplified"), "{codes:?}");
        assert!(codes.contains(&"polygons-preserved"), "{codes:?}");
        assert!(codes.contains(&"names-sanitized"), "{codes:?}");
        assert!(codes.contains(&"unused-materials-omitted"), "{codes:?}");
        let imported = import_asset_with_strictness(AssetFormat::X3d, &exported.bytes, &exported.resources, true, None)
            .expect("x3d roundtrip");
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("x3d json");
        let (min, max) = vertex_bounds(&doc, &first_definition_name(&doc));
        assert_bounds_close(&min, &max, expected_min, expected_max);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.faces, 2, "X3D IndexedFaceSet quads triangulate on import");
        assert_eq!(imported.report.textures, 1);
        assert_eq!(imported.report.uv_corners, 6);
        assert_eq!(imported.report.materials, 2);
        assert!(imported.report.warnings.is_empty(), "{:?}", imported.report.warnings);
        let slots = doc["materials"].as_array().expect("x3d materials");
        let paint = slots.iter().find(|slot| slot["name"] == "paint").expect("x3d paint material");
        assert_eq!(paint["doubleSided"], true);
        assert_eq!(paint["texture"], 0);
        let factor = paint["baseColorFactor"].as_array().expect("x3d factor");
        for (actual, expected) in factor.iter().zip([0.2, 0.4, 0.8, 0.75]) {
            assert!((actual.as_f64().expect("number") - expected).abs() < 2e-3, "{factor:?}");
        }
        let roughness = paint["roughnessFactor"].as_f64().expect("x3d roughness");
        assert!((roughness - 0.6).abs() < 1e-3, "{roughness}");
    }

    #[test]
    fn static_export_preserves_single_sided_material_roundtrip() {
        use media_mesh::{Mesh, MeshDocument};
        let mut document = MeshDocument::new();
        let texture = document.add_texture("panel", "image/png", pmx_png_stub()).expect("texture");
        let material = document.add_material("single", "#ffffff").expect("material");
        document.assign_texture(material, Some(texture)).expect("bind texture");
        document
            .set_material_surface(material, media_mesh::MaterialAlphaMode::Opaque, 0.5, false)
            .expect("single-sided surface");
        let mut mesh = Mesh::new();
        let ids: Vec<_> = [[0.0, 0.0, 0.0], [20.0, 0.0, 0.0], [20.0, 20.0, 0.0], [0.0, 20.0, 0.0]]
            .iter()
            .map(|point| mesh.add_vertex(*point))
            .collect();
        let face = mesh.add_face(&ids).expect("face");
        for (corner, uv) in [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]].into_iter().enumerate() {
            mesh.set_corner_uv(face, corner, uv).expect("uv");
        }
        mesh.set_material(face, material).expect("face material");
        let definition = document.add_definition("panel", mesh).expect("definition");
        document
            .add_object("panel-a", definition, geometry::Affine3::IDENTITY)
            .expect("placement");

        let usda = export_static_document(&document, StaticExportFormat::Usda).expect("usda export");
        let text = String::from_utf8(usda.bytes.clone()).expect("usda text");
        assert!(text.contains("uniform bool doubleSided = 0"), "{text}");
        let imported =
            import_asset_with_resources(AssetFormat::Usda, &usda.bytes, &usda.resources).expect("usda roundtrip");
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("usda json");
        let single = doc["materials"]
            .as_array()
            .expect("materials")
            .iter()
            .find(|slot| slot["name"] == "single")
            .expect("usda single material");
        assert_eq!(single["doubleSided"], false);

        let usdz = export_static_document(&document, StaticExportFormat::Usdz).expect("usdz export");
        let imported = import_asset_with_strictness(AssetFormat::Usdz, &usdz.bytes, &BTreeMap::new(), true, None)
            .expect("usdz roundtrip");
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("usdz json");
        let single = doc["materials"]
            .as_array()
            .expect("materials")
            .iter()
            .find(|slot| slot["name"] == "single")
            .expect("usdz single material");
        assert_eq!(single["doubleSided"], false);

        let x3d = export_static_document(&document, StaticExportFormat::X3d).expect("x3d export");
        let text = String::from_utf8(x3d.bytes.clone()).expect("x3d text");
        assert!(text.contains("solid=\"true\""), "{text}");
        let imported =
            import_asset_with_strictness(AssetFormat::X3d, &x3d.bytes, &x3d.resources, true, None).expect("x3d roundtrip");
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("x3d json");
        let single = doc["materials"]
            .as_array()
            .expect("materials")
            .iter()
            .find(|slot| slot["name"] == "single")
            .expect("x3d single material");
        assert_eq!(single["doubleSided"], false);

        let package = export_static_document(&document, StaticExportFormat::ThreeMf).expect("3mf export");
        let codes: Vec<&str> = package.losses.iter().map(|loss| loss.code.as_str()).collect();
        assert!(!codes.contains(&"double-sided-simplified"), "{codes:?}");
        let imported = import_asset_with_strictness(AssetFormat::ThreeMf, &package.bytes, &BTreeMap::new(), true, None)
            .expect("3mf roundtrip");
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("3mf json");
        let single = doc["materials"]
            .as_array()
            .expect("materials")
            .iter()
            .find(|slot| slot["texture"] == 0)
            .expect("3mf textured material");
        assert_eq!(single["doubleSided"], false);

        let obj = export_static_document(&document, StaticExportFormat::Obj).expect("obj export");
        let imported =
            import_asset_with_resources(AssetFormat::Obj, &obj.bytes, &obj.resources).expect("obj roundtrip");
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("obj json");
        let single = doc["materials"]
            .as_array()
            .expect("materials")
            .iter()
            .find(|slot| slot["name"] == "single")
            .expect("obj single material");
        assert_eq!(single["doubleSided"], false);

        let dae = export_static_document(&document, StaticExportFormat::Dae).expect("dae export");
        let imported =
            import_asset_with_resources(AssetFormat::Collada, &dae.bytes, &dae.resources).expect("dae roundtrip");
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("dae json");
        let single = doc["materials"]
            .as_array()
            .expect("materials")
            .iter()
            .find(|slot| slot["name"] == "single")
            .expect("dae single material");
        assert_eq!(single["doubleSided"], false);

        let gltf = export_static_document(&document, StaticExportFormat::Gltf).expect("gltf export");
        let imported =
            import_asset_with_resources(AssetFormat::Gltf, &gltf.bytes, &gltf.resources).expect("gltf roundtrip");
        let doc: serde_json::Value = serde_json::from_str(&imported.document).expect("gltf json");
        let single = doc["materials"]
            .as_array()
            .expect("materials")
            .iter()
            .find(|slot| slot["name"] == "single")
            .expect("gltf single material");
        assert_eq!(single["doubleSided"], false);
    }

    #[test]
    fn static_export_rejects_empty_scenes_and_unknown_formats() {
        let empty = new_document().expect("new");
        let error = export_static_typed(&empty, StaticExportFormat::Usda).expect_err("empty scene is refused");
        assert!(error.message.contains("no visible placement"), "{}", error.message);
        let error = StaticExportFormat::parse("fbx").expect_err("unknown format");
        assert!(error.message.contains("fbx"), "{}", error.message);
        assert_eq!(StaticExportFormat::parse("usdz").expect("usdz").name(), "usdz");
        assert_eq!(StaticExportFormat::parse("obj").expect("obj").name(), "obj");
        assert_eq!(StaticExportFormat::parse("dae").expect("dae").name(), "dae");
        assert_eq!(StaticExportFormat::parse("gltf").expect("gltf").name(), "gltf");
        assert_eq!(StaticExportFormat::parse("3mf").expect("3mf").name(), "3mf");
        assert_eq!(StaticExportFormat::parse("x3d").expect("x3d").name(), "x3d");
    }
}
