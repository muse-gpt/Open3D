//! Third-party scene container wiring: `.blend`, `.ma`/`.mb`, `.unitypackage`,
//! `.max` and `.c4d`.
//!
//! The Boost readers own the binary/ASCII record stream, index checks, the
//! neutral source-id mapping and the loss report. This adapter only projects
//! retained facts onto the import report. A recognized but non-evaluable format
//! surfaces a diagnostic report (`evaluable = false`) instead of a fake empty
//! editable document; geometry, skeleton, skinning and animation projection
//! remain owned by the downstream scene stage.

use std::collections::BTreeMap;
use std::path::Path;

use data_binary_asset::{AssetCode, AssetError, BuildMode};
use media_types::Error;
use media_mesh::MeshDocument;

use crate::companion::CompanionLoss;

/// Which scene container the import recognized.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneFormat {
    /// Blender `.blend` binary.
    Blend,
    /// Maya ASCII `.ma`.
    MayaAscii,
    /// Maya binary `.mb`, recognized but not evaluable.
    MayaBinary,
    /// Unity package archive.
    UnityPackage,
    /// 3ds Max OLE2 compound document.
    Max,
    /// Cinema 4D binary candidate.
    C4d,
}

impl SceneFormat {
    /// Stable label used in reports and host surfaces.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Blend => "blend",
            Self::MayaAscii => "ma",
            Self::MayaBinary => "mb",
            Self::UnityPackage => "unitypackage",
            Self::Max => "max",
            Self::C4d => "c4d",
        }
    }
}

/// Structured report for a scene container that does not project onto an
/// editable mesh document in this static stage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneReport {
    /// Recognized container label.
    pub format: String,
    /// Whether the retained facts cover a complete, evaluable read.
    pub complete: bool,
    /// Whether this stage can evaluate the container's geometry; `false` for
    /// diagnostic-only reverse-engineered formats.
    pub evaluable: bool,
    /// Reader note or header summary retained from the source.
    pub note: String,
    /// Retained transform/object records.
    pub objects: usize,
    /// Retained mesh records.
    pub meshes: usize,
    /// Retained material records.
    pub materials: usize,
    /// Retained texture references.
    pub textures: usize,
    /// Retained vertex corners.
    pub vertices: usize,
    /// Retained polygon corners.
    pub faces: usize,
    /// Soft and fatal diagnostics recorded by the reader.
    pub losses: Vec<CompanionLoss>,
}

fn asset_error(error: &AssetError) -> Error {
    Error::invalid_input(format!("[{}] {}", error.wire_code(), error.message))
        .with_context("asset_code", error.code.tail())
}

fn collect_losses(soft: &[data_binary_asset::LossEntry], fatal: &[data_binary_asset::LossEntry]) -> Vec<CompanionLoss> {
    let mut losses: Vec<CompanionLoss> = soft
        .iter()
        .map(|entry| CompanionLoss { code: entry.code.clone(), message: entry.message.clone(), soft: true })
        .collect();
    losses.extend(
        fatal
            .iter()
            .map(|entry| CompanionLoss { code: entry.code.clone(), message: entry.message.clone(), soft: false }),
    );
    losses
}

fn report(
    format: SceneFormat,
    complete: bool,
    evaluable: bool,
    note: String,
    objects: usize,
    meshes: usize,
    materials: usize,
    textures: usize,
    vertices: usize,
    faces: usize,
    losses: Vec<CompanionLoss>,
) -> (MeshDocument, media_mesh::ImportReport, SceneReport) {
    let warnings: Vec<String> = losses.iter().map(loss_line).collect();
    let report = media_mesh::ImportReport {
        definitions: meshes,
        objects,
        materials,
        vertices,
        faces,
        uv_corners: 0,
        joints: 0,
        textures,
        animations: 0,
        warnings,
    };
    let scene = SceneReport {
        format: format.label().to_owned(),
        complete,
        evaluable,
        note,
        objects,
        meshes,
        materials,
        textures,
        vertices,
        faces,
        losses,
    };
    (MeshDocument::new(), report, scene)
}

fn loss_line(loss: &CompanionLoss) -> String {
    if loss.soft {
        format!("{}: {}", loss.code, loss.message)
    } else {
        format!("{}: {} (fatal)", loss.code, loss.message)
    }
}

/// Imports a recognized scene container, returning an empty editable document
/// plus the structured scene report. Diagnostic-only formats do not fail the
/// import; their non-evaluable status is reported instead of being faked as a
/// complete mesh document.
pub fn import_scene(
    format: SceneFormat,
    bytes: &[u8],
    strict: bool,
    _resources: &BTreeMap<String, Vec<u8>>,
    _root: Option<&Path>,
) -> Result<(MeshDocument, media_mesh::ImportReport, SceneReport), Error> {
    let mode = if strict { BuildMode::Strict } else { BuildMode::Soft };
    match format {
        SceneFormat::Blend => {
            let doc = data_binary_blend::import_blend(bytes, mode).map_err(|error| asset_error(&error))?;
            let vertices = doc.meshes.iter().map(|mesh| mesh.vertices.len()).sum();
            let faces = doc.meshes.iter().map(|mesh| mesh.faces.len()).sum();
            let losses = collect_losses(&doc.losses.soft_entries, &doc.losses.fatal_entries);
            let complete = doc.losses.fatal_entries.is_empty();
            Ok(report(
                SceneFormat::Blend,
                complete,
                true,
                doc.probe.header_note,
                doc.objects.len(),
                doc.meshes.len(),
                doc.materials.len(),
                doc.textures.len(),
                vertices,
                faces,
                losses,
            ))
        }
        SceneFormat::MayaBinary => {
            // Recognized Maya binary: deterministic diagnostic only, never a
            // parsed mesh.
            let probe = data_binary_maya::probe(bytes).map_err(|error| asset_error(&error))?;
            let kind = match probe {
                data_binary_maya::MayaKind::Binary => "binary",
                data_binary_maya::MayaKind::Ascii => "ascii",
            };
            let note = format!("Maya `.mb` reverse format recognized as `{kind}`; not evaluable in this stage");
            Ok(report(SceneFormat::MayaBinary, false, false, note, 0, 0, 0, 0, 0, 0, Vec::new()))
        }
        SceneFormat::MayaAscii => {
            let doc = data_binary_maya::import_maya(bytes, mode).map_err(|error| asset_error(&error))?;
            let meshes = doc.nodes.iter().filter(|node| node.mesh.is_some()).count();
            let materials = doc.nodes.iter().filter(|node| !node.material_refs.is_empty()).count();
            let textures = doc.textures.len();
            let vertices = doc.nodes.iter().filter_map(|node| node.mesh.as_ref()).map(|mesh| mesh.vertices.len()).sum();
            let faces = doc.nodes.iter().filter_map(|node| node.mesh.as_ref()).map(|mesh| mesh.faces.len()).sum();
            let losses = collect_losses(&doc.losses.soft_entries, &doc.losses.fatal_entries);
            let complete = doc.losses.fatal_entries.is_empty();
            Ok(report(
                SceneFormat::MayaAscii,
                complete,
                true,
                format!("Maya ASCII {}", doc.version),
                doc.nodes.len(),
                meshes,
                materials,
                textures,
                vertices,
                faces,
                losses,
            ))
        }
        SceneFormat::UnityPackage => {
            let doc = data_binary_unitypackage::import_package(bytes, mode).map_err(|error| asset_error(&error))?;
            let textures = doc.assets.iter().filter(|asset| asset.kind == data_binary_unitypackage::AssetKind::Texture).count();
            let models = doc.assets.iter().filter(|asset| asset.kind == data_binary_unitypackage::AssetKind::Model).count();
            let losses = collect_losses(&doc.losses.soft_entries, &doc.losses.fatal_entries);
            let complete = doc.losses.fatal_entries.is_empty();
            Ok(report(
                SceneFormat::UnityPackage,
                complete,
                true,
                format!("{} archive member(s)", doc.member_count),
                models,
                0,
                0,
                textures,
                0,
                0,
                losses,
            ))
        }
        SceneFormat::Max => {
            let probe = match data_binary_max::import_max(bytes) {
                Ok(probe) => probe,
                Err(error) if matches!(error.code, AssetCode::UnsupportedVersion) => {
                    let losses = vec![CompanionLoss { code: error.wire_code(), message: error.message.clone(), soft: false }];
                    return Ok(report(SceneFormat::Max, false, false, error.message, 0, 0, 0, 0, 0, 0, losses));
                }
                Err(error) => return Err(asset_error(&error)),
            };
            let losses = Vec::new();
            Ok(report(
                SceneFormat::Max,
                probe.evaluable,
                probe.evaluable,
                probe.note,
                0,
                0,
                0,
                0,
                0,
                0,
                losses,
            ))
        }
        SceneFormat::C4d => {
            let probe = match data_binary_c4d::import_c4d(bytes) {
                Ok(probe) => probe,
                Err(error) if matches!(error.code, AssetCode::UnsupportedVersion) => {
                    let losses = vec![CompanionLoss { code: error.wire_code(), message: error.message.clone(), soft: false }];
                    return Ok(report(SceneFormat::C4d, false, false, error.message, 0, 0, 0, 0, 0, 0, losses));
                }
                Err(error) => return Err(asset_error(&error)),
            };
            let losses = Vec::new();
            Ok(report(
                SceneFormat::C4d,
                probe.evaluable,
                probe.evaluable,
                probe.note,
                0,
                0,
                0,
                0,
                0,
                0,
                losses,
            ))
        }
    }
}
