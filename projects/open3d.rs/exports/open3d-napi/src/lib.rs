//! Node-API surface for Open3D.
//!
//! Thin binding only: every unit, axis, winding and identity rule lives in the
//! neutral `open3d` facade over `open3d-types`, and this crate owns only the
//! function signatures, the WAE value conversion and the error text. The
//! production dependency list is exactly `open3d` and `wae-napi`; host spelling
//! (`sourceRev`, `perMetre`) is produced by the WAE object macros at this
//! boundary, never in the shared Rust layer.
//!
//! The contract this surface guarantees before any modelling verb exists:
//!
//! - **Units and axes.** One millimetre is one unit, Y is up, +Z points at the
//!   viewer, and the basis is right-handed. The same numbers in an exported OBJ
//!   and in the source project mean the same length.
//! - **Local space.** A project stores every object in its own local space with
//!   an explicit pivot; world positions are always derived, never stored.
//! - **Stable identity.** Objects and mesh elements carry ids that survive
//!   reordering, so an override, a modifier stack or an external diff can name
//!   the same element across saves.
//!
//! `contractSurface` reports that frozen shape so a host can refuse an asset it
//! would misread instead of silently guessing.

#![deny(missing_docs)]

use open3d::{Error, contract as core, doc, skeletal_animation};
use wae_napi::{CallContext, JsValue, Result, function, json_text_to_js, object, register_module};

/// Library version used by `@wae/open-3d`.
#[function]
fn version() -> Result<String> {
    Ok(env!("CARGO_PKG_VERSION").to_owned())
}

/// Build provenance of this binary.
#[object]
struct BuildInfo {
    /// Crate version.
    version: String,
    /// Commit the addon was compiled from (`unknown` outside a checkout).
    source_rev: String,
    /// Whether that tree had uncommitted changes.
    dirty: bool,
    /// Upstream geometry pin from the workspace manifest.
    geometry_rev: String,
    /// `debug` or `release`.
    profile: String,
}

/// Build provenance of this binary: crate version and source revision.
#[function(js_name = "build")]
fn build() -> Result<BuildInfo> {
    Ok(BuildInfo {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        source_rev: env!("OPEN3D_SOURCE_REV").to_owned(),
        dirty: env!("OPEN3D_SOURCE_DIRTY") == "true",
        geometry_rev: env!("OPEN3D_GEOMETRY_REV").to_owned(),
        profile: if cfg!(debug_assertions) { "debug" } else { "release" }.to_owned(),
    })
}

#[object]
struct ContractUnits {
    name: String,
    per_metre: f64,
}

#[object]
struct ContractSpace {
    stored: String,
    pivot: String,
    world_derived: bool,
}

#[object]
struct ContractIdentity {
    objects: String,
    elements: String,
    reorder_stable: bool,
}

#[object]
struct ContractFormats {
    export: Vec<String>,
    planned: Vec<String>,
}

/// JavaScript projection of the frozen authoring contract.
#[object]
struct ContractSurface {
    schema: String,
    units: ContractUnits,
    up: Vec<f32>,
    forward: Vec<f32>,
    right: Vec<f32>,
    handedness: String,
    space: ContractSpace,
    identity: ContractIdentity,
    formats: ContractFormats,
}

impl From<core::ContractSurface> for ContractSurface {
    fn from(value: core::ContractSurface) -> Self {
        Self {
            schema: value.schema,
            units: ContractUnits { name: value.units.name, per_metre: value.units.per_metre },
            up: value.up.to_vec(),
            forward: value.forward.to_vec(),
            right: value.right.to_vec(),
            handedness: value.handedness,
            space: ContractSpace {
                stored: value.space.stored,
                pivot: value.space.pivot,
                world_derived: value.space.world_derived,
            },
            identity: ContractIdentity {
                objects: value.identity.objects,
                elements: value.identity.elements,
                reorder_stable: value.identity.reorder_stable,
            },
            formats: ContractFormats { export: value.formats.export, planned: value.formats.planned },
        }
    }
}

/// The frozen authoring contract a host must agree with before sending work.
#[function(js_name = "contractSurface")]
fn contract_surface() -> Result<ContractSurface> {
    Ok(core::contract_surface().into())
}

/// Canonical JSON text of a new, empty modelling document.
#[function(js_name = "docNew")]
fn doc_new() -> Result<String> {
    doc::new_document().map_err(native_error)
}

/// Applies a batch of modelling commands and answers `{ document, results, revision, changes }`.
///
/// The batch is atomic: a failing command returns an error and no document, so
/// a host never receives a half-applied edit. An optional third argument
/// `{ "base": revision }` declares the revision the caller is editing; a
/// mismatch is refused as `stale_revision`. The answer is a JavaScript object,
/// which is the same shape the browser module answers.
#[function(js_name = "docApply")]
fn doc_apply(ctx: CallContext, document: String, commands: String, request: Option<String>) -> Result<JsValue> {
    let base = match request.as_deref() {
        Some(text) => doc::decode_base(text).map_err(native_error)?,
        None => None,
    };
    let text = doc::apply(&document, &commands, base).map_err(native_error)?;
    json_text_to_js(ctx.env(), &text)
}

/// Reports what changed between two document revisions as JSON text.
#[function(js_name = "docDiff")]
fn doc_diff(before: String, after: String) -> Result<String> {
    doc::diff(&before, &after).map_err(native_error)
}

/// Gives restored content a newer revision and answers the canonical text.
#[function(js_name = "docStamp")]
fn doc_stamp(document: String, request: Option<String>) -> Result<String> {
    let request = request.unwrap_or_else(|| "{}".to_owned());
    doc::stamp(&document, &request).map_err(native_error)
}

/// Ids, names, counts, previews and world bounds of a document.
#[function(js_name = "docSummary")]
fn doc_summary(document: String) -> Result<String> {
    doc::summary(&document).map_err(native_error)
}

/// Measured topology of one definition, or of every definition.
#[function(js_name = "docDiagnose")]
fn doc_diagnose(document: String, request: Option<String>) -> Result<String> {
    let request = request.unwrap_or_else(|| "{}".to_owned());
    doc::diagnose(&document, &request).map_err(native_error)
}

/// Lists the live vertices of one definition, so a host can bind weights by id.
#[function(js_name = "docVertices")]
fn doc_vertices(document: String, request: String) -> Result<String> {
    doc::vertices(&document, &request).map_err(native_error)
}

/// Static OBJ text of one definition, or of every visible placement merged.
#[function(js_name = "docExportObj")]
fn doc_export_obj(document: String, request: Option<String>) -> Result<String> {
    let request = request.unwrap_or_else(|| "{}".to_owned());
    doc::export_obj(&document, &request).map_err(native_error)
}

/// Evaluates the document at one instant and answers joints, morphs, placements
/// and deformed world-space vertices as JSON text.
#[function(js_name = "docEvaluate")]
fn doc_evaluate(document: String, request: Option<String>) -> Result<String> {
    let request = request.unwrap_or_else(|| "{}".to_owned());
    doc::evaluate(&document, &request).map_err(native_error)
}

/// Checks the document at rest and at one instant; answers the health report.
#[function(js_name = "docCheck")]
fn doc_check(document: String, request: Option<String>) -> Result<String> {
    let request = request.unwrap_or_else(|| "{}".to_owned());
    doc::check(&document, &request).map_err(native_error)
}

/// Renders the document through one camera and answers the passes as base64 PNG.
#[function(js_name = "docRender")]
fn doc_render(document: String, request: String) -> Result<String> {
    doc::render(&document, &request).map_err(native_error)
}

/// Picks the frontmost surface at one pixel of the rendered frame.
#[function(js_name = "docPick")]
fn doc_pick(document: String, request: String) -> Result<String> {
    doc::pick(&document, &request).map_err(native_error)
}

/// Poses a declared skeleton and answers each joint's head, tail and length.
#[function(js_name = "skeletalAnimationPose")]
fn skeletal_animation_pose(request: String) -> Result<String> {
    skeletal_animation::pose(&request).map_err(native_error)
}

/// Deforms local positions with linear blend skinning under one pose.
#[function(js_name = "skeletalAnimationDeform")]
fn skeletal_animation_deform(request: String) -> Result<String> {
    skeletal_animation::deform(&request).map_err(native_error)
}

/// Solves a two-bone chain and reports the shortfall instead of stretching.
#[function(js_name = "skeletalAnimationInverseKinematics")]
fn skeletal_animation_inverse_kinematics(request: String) -> Result<String> {
    skeletal_animation::ik(&request).map_err(native_error)
}

/// Samples a keyed clip at one frame and answers the turns a pose can take.
#[function(js_name = "skeletalAnimationSample")]
fn skeletal_animation_sample(request: String) -> Result<String> {
    skeletal_animation::sample(&request).map_err(native_error)
}

/// Transforms a batch of points and directions by one rigid frame.
#[function(js_name = "transformRigid")]
fn transform_rigid(input: String) -> Result<String> {
    doc::transform_rigid(&input).map_err(native_error)
}

/// Composes an outer rigid frame with a batch of inner frames.
#[function(js_name = "composeRigid")]
fn compose_rigid(input: String) -> Result<String> {
    doc::compose_rigid(&input).map_err(native_error)
}

/// Writes the visible scene as one binary glTF and answers `{ bytes, glb }`.
#[function(js_name = "docExportGlb")]
fn doc_export_glb(document: String, request: Option<String>) -> Result<String> {
    let request = request.unwrap_or_else(|| "{}".to_owned());
    doc::export_glb(&document, &request).map_err(native_error)
}

/// Surfaces a domain failure with its stable code and structured facts.
fn native_error(error: Error) -> wae_napi::Error {
    wae_napi::Error::new(core::failure(&error)).code(error.code().to_owned())
}

register_module![
    version,
    build,
    contract_surface,
    doc_new,
    doc_apply,
    doc_diff,
    doc_stamp,
    doc_summary,
    doc_diagnose,
    transform_rigid,
    compose_rigid,
    doc_vertices,
    doc_export_obj,
    doc_evaluate,
    doc_check,
    doc_render,
    doc_pick,
    skeletal_animation_pose,
    skeletal_animation_deform,
    skeletal_animation_inverse_kinematics,
    skeletal_animation_sample,
    doc_export_glb
];
