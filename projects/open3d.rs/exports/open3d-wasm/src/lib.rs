//! Browser WebAssembly export for Open3D.
//!
//! Pure export: this crate owns only the `wasm-bindgen` signature, the JSON
//! conversion and error text. Every command, revision rule and evaluation path
//! lives in the `open3d` facade over `open3d-types`.
//!
//! Units, axes, winding and identity rules are the frozen contract reported by
//! `contractSurface`; nothing here re-implements them.

#![deny(missing_docs)]

use open3d::{doc, skeletal_animation};
use serde::Serialize;
use serde_json::Value;
use wasm_bindgen::prelude::*;

fn failure(error: media_types::Error) -> JsValue {
    let mut message = format!("{}: {}", error.code(), error.message);
    for (key, value) in error.context() {
        message.push_str(&format!(" ({key}={value})"));
    }
    JsValue::from_str(&message)
}

fn to_js(value: &Value) -> Result<JsValue, JsValue> {
    let serializer = serde_wasm_bindgen::Serializer::new().serialize_maps_as_objects(true);
    value.serialize(&serializer).map_err(|error| JsValue::from_str(&format!("bind_failed: {error}")))
}

fn answer(result: Result<String, media_types::Error>) -> Result<JsValue, JsValue> {
    let text = result.map_err(failure)?;
    let value: Value = serde_json::from_str(&text).map_err(|error| JsValue::from_str(&format!("invalid_json: {error}")))?;
    to_js(&value)
}

/// Library version shared with the desktop addon.
#[wasm_bindgen]
pub fn version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

/// Build provenance of this WebAssembly module.
#[wasm_bindgen(js_name = "build")]
pub fn build_info() -> Result<JsValue, JsValue> {
    let value = serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "sourceRev": env!("OPEN3D_SOURCE_REV"),
        "dirty": env!("OPEN3D_SOURCE_DIRTY") == "true",
        "geometryRev": env!("OPEN3D_GEOMETRY_REV"),
        "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
    });
    to_js(&value)
}

/// The frozen basis a host must agree with before sending authoring work.
#[wasm_bindgen(js_name = "contractSurface")]
pub fn contract_surface() -> Result<JsValue, JsValue> {
    let value = serde_json::json!({
        "schema": "open-3d.contract/v0",
        "units": { "name": "millimetre", "perMetre": 1000.0 },
        "up": [0.0, 1.0, 0.0],
        "forward": [0.0, 0.0, 1.0],
        "right": [1.0, 0.0, 0.0],
        "handedness": "right",
        "space": { "stored": "local", "pivot": "explicit", "worldDerived": true },
        "identity": { "objects": "stable-id", "elements": "stable-id", "reorderStable": true },
        "formats": { "export": ["obj", "glb"], "planned": ["usdz"] },
    });
    to_js(&value)
}

/// Canonical JSON text of a new, empty modelling document.
#[wasm_bindgen(js_name = "docNew")]
pub fn doc_new() -> Result<String, JsValue> {
    doc::new_document().map_err(failure)
}

/// Applies a batch of modelling commands atomically.
#[wasm_bindgen(js_name = "docApply")]
pub fn doc_apply(document: &str, commands: &str, request: Option<String>) -> Result<JsValue, JsValue> {
    let base = match request.as_deref() {
        Some(text) => doc::decode_base(text).map_err(failure)?,
        None => None,
    };
    answer(doc::apply(document, commands, base))
}

/// Reports what changed between two document revisions.
#[wasm_bindgen(js_name = "docDiff")]
pub fn doc_diff(before: &str, after: &str) -> Result<JsValue, JsValue> {
    answer(doc::diff(before, after))
}

/// Stamps restored content with a newer revision.
#[wasm_bindgen(js_name = "docStamp")]
pub fn doc_stamp(document: &str, request: Option<String>) -> Result<JsValue, JsValue> {
    let text = request.unwrap_or_else(|| "{}".to_owned());
    answer(doc::stamp(document, &text))
}

/// Ids, names, counts, previews and world bounds of a document.
#[wasm_bindgen(js_name = "docSummary")]
pub fn doc_summary(document: &str) -> Result<JsValue, JsValue> {
    answer(doc::summary(document))
}

/// Measured topology and deformation health of a document.
#[wasm_bindgen(js_name = "docDiagnose")]
pub fn doc_diagnose(document: &str, request: Option<String>) -> Result<JsValue, JsValue> {
    let text = request.unwrap_or_else(|| "{}".to_owned());
    answer(doc::diagnose(document, &text))
}

/// Live vertices of one definition.
#[wasm_bindgen(js_name = "docVertices")]
pub fn doc_vertices(document: &str, request: &str) -> Result<JsValue, JsValue> {
    answer(doc::vertices(document, request))
}

/// OBJ text of one definition or of the merged visible placements.
#[wasm_bindgen(js_name = "docExportObj")]
pub fn doc_export_obj(document: &str, request: Option<String>) -> Result<String, JsValue> {
    let text = request.unwrap_or_else(|| "{}".to_owned());
    doc::export_obj(document, &text).map_err(failure)
}

/// Renders the document into the requested PNG passes.
#[wasm_bindgen(js_name = "docRender")]
pub fn doc_render(document: &str, request: &str) -> Result<JsValue, JsValue> {
    answer(doc::render(document, request))
}

/// Evaluates joints, morphs and deformed vertices at one instant.
#[wasm_bindgen(js_name = "docEvaluate")]
pub fn doc_evaluate(document: &str, request: Option<String>) -> Result<JsValue, JsValue> {
    let text = request.unwrap_or_else(|| "{}".to_owned());
    answer(doc::evaluate(document, &text))
}

/// Checks the document at rest and at one instant.
#[wasm_bindgen(js_name = "docCheck")]
pub fn doc_check(document: &str, request: Option<String>) -> Result<JsValue, JsValue> {
    let text = request.unwrap_or_else(|| "{}".to_owned());
    answer(doc::check(document, &text))
}

/// Picks the frontmost surface at one pixel.
#[wasm_bindgen(js_name = "docPick")]
pub fn doc_pick(document: &str, request: &str) -> Result<JsValue, JsValue> {
    answer(doc::pick(document, request))
}

/// Writes the visible scene as one binary glTF.
#[wasm_bindgen(js_name = "docExportGlb")]
pub fn doc_export_glb(document: &str, request: Option<String>) -> Result<String, JsValue> {
    let text = request.unwrap_or_else(|| "{}".to_owned());
    doc::export_glb(document, &text).map_err(failure)
}

/// Poses a declared skeleton.
#[wasm_bindgen(js_name = "skeletalAnimationPose")]
pub fn skeletal_animation_pose(request: &str) -> Result<JsValue, JsValue> {
    answer(skeletal_animation::pose(request))
}

/// Deforms local positions under a declared pose.
#[wasm_bindgen(js_name = "skeletalAnimationDeform")]
pub fn skeletal_animation_deform(request: &str) -> Result<JsValue, JsValue> {
    answer(skeletal_animation::deform(request))
}

/// Solves a two-bone chain.
#[wasm_bindgen(js_name = "skeletalAnimationInverseKinematics")]
pub fn skeletal_animation_inverse_kinematics(request: &str) -> Result<JsValue, JsValue> {
    answer(skeletal_animation::ik(request))
}

/// Samples a keyed clip.
#[wasm_bindgen(js_name = "skeletalAnimationSample")]
pub fn skeletal_animation_sample(request: &str) -> Result<JsValue, JsValue> {
    answer(skeletal_animation::sample(request))
}

/// Transforms a batch of points and directions by one rigid frame.
#[wasm_bindgen(js_name = "transformRigid")]
pub fn transform_rigid(request: &str) -> Result<JsValue, JsValue> {
    answer(doc::transform_rigid(request))
}

/// Composes an outer rigid frame with a batch of inner frames.
#[wasm_bindgen(js_name = "composeRigid")]
pub fn compose_rigid(request: &str) -> Result<JsValue, JsValue> {
    answer(doc::compose_rigid(request))
}
