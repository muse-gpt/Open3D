//! Third-party scene container wiring: `.blend`, `.ma`/`.mb`, `.unitypackage`,
//! `.max` and `.c4d`.
//!
//! Boost decodes the source records; Open3D projects the supported subset into
//! an editable scene and reports losses. A diagnostic-only container has no
//! geometry and explicitly reports that it cannot be evaluated.

use std::collections::BTreeMap;
use std::path::Path;

use data_binary_asset::{AssetCode, AssetError, BuildMode};
use media_mesh::MeshDocument;
use media_types::Error;

use crate::companion::CompanionLoss;

/// Which scene container the import recognized.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneFormat {
    /// Blender `.blend` binary.
    Blend,
    /// Maya ASCII `.ma`.
    MayaAscii,
    /// Maya binary `.mb` (saved FOR8 geometry).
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

/// Reports the source records and losses alongside the actual editable import.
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

fn collect_losses(
    soft: &[data_binary_asset::LossEntry],
    fatal: &[data_binary_asset::LossEntry],
) -> Vec<CompanionLoss> {
    let mut losses: Vec<CompanionLoss> = soft
        .iter()
        .map(|entry| CompanionLoss {
            code: entry.code.clone(),
            message: entry.message.clone(),
            soft: true,
        })
        .collect();
    losses.extend(fatal.iter().map(|entry| CompanionLoss {
        code: entry.code.clone(),
        message: entry.message.clone(),
        soft: false,
    }));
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

/// Imports the supported static scene subset and reports losses. A recognized
/// diagnostic-only container reports no editable geometry.
pub fn import_scene(
    format: SceneFormat,
    bytes: &[u8],
    strict: bool,
    resources: &BTreeMap<String, Vec<u8>>,
    root: Option<&Path>,
    asset_entry: Option<&str>,
) -> Result<(MeshDocument, media_mesh::ImportReport, SceneReport), Error> {
    let mode = if strict {
        BuildMode::Strict
    } else {
        BuildMode::Soft
    };
    match format {
        SceneFormat::Blend => {
            let doc = data_binary_blend::import_blend(bytes, mode)
                .map_err(|error| asset_error(&error))?;
            let mut losses = collect_losses(&doc.losses.soft_entries, &doc.losses.fatal_entries);
            for section in &doc.losses.unevaluated {
                losses.push(CompanionLoss {
                    code: format!("blend.unevaluated.{}", section.name),
                    message: section.reason.clone(),
                    soft: true,
                });
            }
            let mut warnings: Vec<_> = losses.iter().map(loss_line).collect();
            let existing = warnings.len();
            let (mesh, imported) = crate::blend::assemble(&doc, resources, strict, &mut warnings)?;
            losses.extend(
                warnings
                    .into_iter()
                    .skip(existing)
                    .map(|message| CompanionLoss {
                        code: "blend.projection".into(),
                        message,
                        soft: true,
                    }),
            );
            let scene = SceneReport {
                format: "blend".into(),
                complete: false,
                evaluable: true,
                note: doc.probe.header_note,
                objects: doc.objects.len(),
                meshes: doc.meshes.len(),
                materials: doc.materials.len(),
                textures: doc.textures.len(),
                vertices: doc.meshes.iter().map(|m| m.vertices.len()).sum(),
                faces: doc.meshes.iter().map(|m| m.faces.len()).sum(),
                losses,
            };
            Ok((mesh, imported, scene))
        }
        SceneFormat::MayaBinary | SceneFormat::MayaAscii => {
            let doc =
                data_binary_maya::import_maya(bytes, mode).map_err(|error| asset_error(&error))?;
            let mut losses = collect_losses(&doc.losses.soft_entries, &doc.losses.fatal_entries);
            for section in &doc.losses.unevaluated {
                losses.push(CompanionLoss {
                    code: format!("maya.unevaluated.{}", section.name),
                    message: if section.name == "skeleton" {
                        "Supported linear bind frames are imported; Maya control rigs and IK are not evaluated".into()
                    } else {
                        section.reason.clone()
                    },
                    soft: true,
                });
            }
            let mut warnings: Vec<_> = losses.iter().map(loss_line).collect();
            let existing = warnings.len();
            let (mesh, imported) = crate::maya::assemble(&doc, resources, root, strict, &mut warnings)?;
            losses.extend(
                warnings
                    .into_iter()
                    .skip(existing)
                    .map(|message| CompanionLoss {
                        code: "maya.projection".into(),
                        message,
                        soft: true,
                    }),
            );
            let scene = SceneReport {
                format: format.label().into(),
                complete: false,
                evaluable: true,
                note: format!("Maya {} {}", format.label(), doc.version),
                objects: doc.nodes.len(),
                meshes: doc.nodes.iter().filter(|n| n.mesh.is_some()).count(),
                materials: doc.mapping.materials.len(),
                textures: doc.textures.len(),
                vertices: doc
                    .nodes
                    .iter()
                    .filter_map(|n| n.mesh.as_ref())
                    .map(|m| m.vertices.len())
                    .sum(),
                faces: doc
                    .nodes
                    .iter()
                    .filter_map(|n| n.mesh.as_ref())
                    .map(|m| m.faces.len())
                    .sum(),
                losses,
            };
            Ok((mesh, imported, scene))
        }
        SceneFormat::UnityPackage => {
            let doc = data_binary_unitypackage::import_package(bytes, mode)
                .map_err(|error| asset_error(&error))?;
            use data_binary_unitypackage::AssetKind;
            let mut models = doc.assets.iter().filter(|a| a.kind == AssetKind::Model);
            let model = models
                .next()
                .ok_or_else(|| Error::unsupported("unitypackage: no model asset"))?;
            if models.next().is_some() || model.format_hint != "fbx" {
                return Err(Error::unsupported(
                    "unitypackage: preview requires exactly one FBX model asset",
                ));
            }
            let base = model.pathname.rsplit_once('/').map(|(p, _)| p);
            let mut names = BTreeMap::new();
            let mut files = BTreeMap::new();
            let textures = doc
                .assets
                .iter()
                .filter(|a| a.kind == AssetKind::Texture)
                .count();
            for asset in doc.assets.iter().filter(|a| a.kind == AssetKind::Texture) {
                let uri = base
                    .and_then(|p| asset.pathname.strip_prefix(p)?.strip_prefix('/'))
                    .unwrap_or(&asset.pathname);
                let leaf = uri.rsplit('/').next().unwrap_or(uri);
                names
                    .entry(leaf)
                    .and_modify(|v| *v = None)
                    .or_insert(Some(uri));
                if files
                    .insert(uri.to_owned(), asset.asset_bytes.clone())
                    .is_some()
                {
                    return Err(Error::invalid_input(format!(
                        "unitypackage: ambiguous texture URI {uri}"
                    )));
                }
            }
            // A bare FBX filename can be resolved across package folders only
            // when the entire package has exactly one candidate for that name.
            for (leaf, uri) in names {
                if let Some(uri) = uri
                    && leaf != uri
                    && !files.contains_key(leaf)
                {
                    files.insert(leaf.into(), files[uri].clone());
                }
            }
            let mut slots = BTreeMap::new();
            let (mut mesh, mut imported) = crate::fbx::import_fbx_with_slots(
                &model.asset_bytes, &files, strict, None, None, Some(&mut slots),
            )?;
            let mut losses = collect_losses(&doc.losses.soft_entries, &doc.losses.fatal_entries);
            let (remaps, poses) = crate::unity::apply(&mut mesh, &doc.assets, model, strict, &mut losses, asset_entry.map(|entry| (entry, &slots)))?;
            imported.materials = mesh.materials().len();
            imported.textures = mesh.textures().len();
            imported.animations += poses;
            let message = "Unity prefab hierarchy, visibility and scene placement, shader passes, controllers and other ModelImporter settings are not evaluated";
            losses.push(CompanionLoss {
                code: "unitypackage.project_semantics".into(),
                message: message.into(),
                soft: true,
            });
            imported.warnings.extend(losses.iter().map(loss_line));
            let scene = SceneReport {
                format: "unitypackage".into(),
                complete: false,
                evaluable: true,
                note: format!(
                    "{} archive member(s); FBX {}; {} {}, {} facial pose(s)",
                    doc.member_count, model.pathname, remaps, if asset_entry.is_some() { "prefab material binding(s)" } else { "model material remap(s)" }, poses
                ),
                objects: imported.objects,
                meshes: imported.definitions,
                materials: imported.materials,
                textures,
                vertices: imported.vertices,
                faces: imported.faces,
                losses,
            };
            Ok((mesh, imported, scene))
        }
        SceneFormat::Max => {
            let src = data_binary_max::import_scene(bytes, mode).map_err(|e| asset_error(&e))?;
            let mut warnings = src.warnings.clone();
            let (mesh, imported) = crate::max::assemble(&src, strict, &mut warnings)?;
            let losses = warnings
                .into_iter()
                .map(|message| CompanionLoss {
                    code: "max.static_projection".into(),
                    message,
                    soft: true,
                })
                .collect();
            let scene = SceneReport {
                format: "max".into(),
                complete: false,
                evaluable: true,
                note: format!("Max Scene root {:#06x}", src.version_tag),
                objects: src.nodes.len(),
                meshes: src.meshes.len(),
                materials: 0,
                textures: 0,
                vertices: src.meshes.iter().map(|m| m.positions.len()).sum(),
                faces: src.meshes.iter().map(|m| m.faces.len()).sum(),
                losses,
            };
            Ok((mesh, imported, scene))
        }
        SceneFormat::C4d => {
            let probe = match data_binary_c4d::import_c4d(bytes) {
                Ok(probe) => probe,
                Err(error) if matches!(error.code, AssetCode::UnsupportedVersion) => {
                    let losses = vec![CompanionLoss {
                        code: error.wire_code(),
                        message: error.message.clone(),
                        soft: false,
                    }];
                    return Ok(report(
                        SceneFormat::C4d,
                        false,
                        false,
                        error.message,
                        0,
                        0,
                        0,
                        0,
                        0,
                        0,
                        losses,
                    ));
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
