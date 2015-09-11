//! Browser WebAssembly export for Open3D.
//!
//! Pure export: this crate owns only the function signatures, the JSON
//! conversion and error text. Every command, revision rule and evaluation path
//! lives in the `open3d` facade over `open3d-types`. The typed exports come
//! from `wae-wasm`, so this crate names no `wasm-bindgen` type or attribute and
//! cannot drift from the N-API surface by choosing its own conversion.
//!
//! Units, axes, winding and identity rules are the frozen contract reported by
//! `contractSurface`; nothing here re-implements them.

#![deny(missing_docs)]

use open3d::{doc, skeletal_animation};
use serde_json::Value;
use wae_wasm::{JsValue, wasm_function};

fn failure(error: media_types::Error) -> String {
    open3d_binding::failure(&error)
}

fn to_js(value: &Value) -> Result<JsValue, String> {
    wae_wasm::json_to_js(value).map_err(|error| format!("bind_failed: {error}"))
}

fn answer(result: Result<String, media_types::Error>) -> Result<JsValue, String> {
    let text = result.map_err(failure)?;
    let value: Value = serde_json::from_str(&text).map_err(|error| format!("invalid_json: {error}"))?;
    to_js(&value)
}

/// Library version shared with the desktop addon.
#[wasm_function(js_name = "version")]
pub fn version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

/// Build provenance of this WebAssembly module.
#[wasm_function(js_name = "build")]
pub fn build_info() -> Result<JsValue, String> {
    to_js(&serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "sourceRev": env!("OPEN3D_SOURCE_REV"),
        "dirty": env!("OPEN3D_SOURCE_DIRTY") == "true",
        "geometryRev": env!("OPEN3D_GEOMETRY_REV"),
        "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
    }))
}

/// The frozen basis a host must agree with before sending authoring work.
#[wasm_function(js_name = "contractSurface")]
pub fn contract_surface() -> Result<JsValue, String> {
    to_js(&open3d_binding::contract_surface())
}

/// Canonical JSON text of a new, empty modelling document.
#[wasm_function(js_name = "docNew")]
pub fn doc_new() -> Result<String, String> {
    doc::new_document().map_err(failure)
}

/// Applies a batch of modelling commands atomically.
#[wasm_function(js_name = "docApply")]
pub fn doc_apply(document: String, commands: String, request: Option<String>) -> Result<JsValue, String> {
    let base = match request.as_deref() {
        Some(text) => doc::decode_base(text).map_err(failure)?,
        None => None,
    };
    answer(doc::apply(&document, &commands, base))
}

/// Reports what changed between two document revisions.
#[wasm_function(js_name = "docDiff")]
pub fn doc_diff(before: String, after: String) -> Result<JsValue, String> {
    answer(doc::diff(&before, &after))
}

/// Stamps restored content with a newer revision.
#[wasm_function(js_name = "docStamp")]
pub fn doc_stamp(document: String, request: Option<String>) -> Result<JsValue, String> {
    let text = request.unwrap_or_else(|| "{}".to_owned());
    answer(doc::stamp(&document, &text))
}

/// Ids, names, counts, previews and world bounds of a document.
#[wasm_function(js_name = "docSummary")]
pub fn doc_summary(document: String) -> Result<JsValue, String> {
    answer(doc::summary(&document))
}

/// Measured topology and deformation health of a document.
#[wasm_function(js_name = "docDiagnose")]
pub fn doc_diagnose(document: String, request: Option<String>) -> Result<JsValue, String> {
    let text = request.unwrap_or_else(|| "{}".to_owned());
    answer(doc::diagnose(&document, &text))
}

/// Live vertices of one definition.
#[wasm_function(js_name = "docVertices")]
pub fn doc_vertices(document: String, request: String) -> Result<JsValue, String> {
    answer(doc::vertices(&document, &request))
}

/// OBJ text of one definition or of the merged visible placements.
#[wasm_function(js_name = "docExportObj")]
pub fn doc_export_obj(document: String, request: Option<String>) -> Result<String, String> {
    let text = request.unwrap_or_else(|| "{}".to_owned());
    doc::export_obj(&document, &text).map_err(failure)
}

/// Renders the document into the requested PNG passes.
#[wasm_function(js_name = "docRender")]
pub fn doc_render(document: String, request: String) -> Result<JsValue, String> {
    answer(doc::render(&document, &request))
}

/// Evaluates joints, morphs and deformed vertices at one instant.
#[wasm_function(js_name = "docEvaluate")]
pub fn doc_evaluate(document: String, request: Option<String>) -> Result<JsValue, String> {
    let text = request.unwrap_or_else(|| "{}".to_owned());
    answer(doc::evaluate(&document, &text))
}

/// Checks the document at rest and at one instant.
#[wasm_function(js_name = "docCheck")]
pub fn doc_check(document: String, request: Option<String>) -> Result<JsValue, String> {
    let text = request.unwrap_or_else(|| "{}".to_owned());
    answer(doc::check(&document, &text))
}

/// Picks the frontmost surface at one pixel.
#[wasm_function(js_name = "docPick")]
pub fn doc_pick(document: String, request: String) -> Result<JsValue, String> {
    answer(doc::pick(&document, &request))
}

/// Writes the visible scene as one binary glTF.
#[wasm_function(js_name = "docExportGlb")]
pub fn doc_export_glb(document: String, request: Option<String>) -> Result<String, String> {
    let text = request.unwrap_or_else(|| "{}".to_owned());
    doc::export_glb(&document, &text).map_err(failure)
}

/// Poses a declared skeleton.
#[wasm_function(js_name = "skeletalAnimationPose")]
pub fn skeletal_animation_pose(request: String) -> Result<JsValue, String> {
    answer(skeletal_animation::pose(&request))
}

/// Deforms local positions under a declared pose.
#[wasm_function(js_name = "skeletalAnimationDeform")]
pub fn skeletal_animation_deform(request: String) -> Result<JsValue, String> {
    answer(skeletal_animation::deform(&request))
}

/// Solves a two-bone chain.
#[wasm_function(js_name = "skeletalAnimationInverseKinematics")]
pub fn skeletal_animation_inverse_kinematics(request: String) -> Result<JsValue, String> {
    answer(skeletal_animation::ik(&request))
}

/// Samples a keyed clip.
#[wasm_function(js_name = "skeletalAnimationSample")]
pub fn skeletal_animation_sample(request: String) -> Result<JsValue, String> {
    answer(skeletal_animation::sample(&request))
}

/// Transforms a batch of points and directions by one rigid frame.
#[wasm_function(js_name = "transformRigid")]
pub fn transform_rigid(request: String) -> Result<JsValue, String> {
    answer(doc::transform_rigid(&request))
}

/// Composes an outer rigid frame with a batch of inner frames.
#[wasm_function(js_name = "composeRigid")]
pub fn compose_rigid(request: String) -> Result<JsValue, String> {
    answer(doc::compose_rigid(&request))
}

