//! Node-API surface for Open3D.
//!
//! Thin binding only: the host sends authoring intent as JSON, this layer
//! deserializes it and hands it to the neutral mesh domain in `boost.rs`; every
//! unit, axis, winding and identity rule lives upstream and nothing here
//! re-implements, corrects or swallows it.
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

pub mod gui;

use open3d::{doc, skeletal_animation};
use wae::{CallContext, Env, JsValue, Result, function, register_module};

/// Library version used by `@wae/open-3d`.
#[function]
fn version(ctx: CallContext) -> Result<JsValue> {
    ctx.env().string(env!("CARGO_PKG_VERSION"))
}

/// Build provenance of this binary: crate version and source revision.
///
/// `sourceRev` is the commit the addon was compiled from (`unknown` when the
/// build ran outside a checkout) and `dirty` says whether that tree had
/// uncommitted changes. The upstream `geometry` revision is pinned in
/// `Cargo.lock`, not guessed here.
#[function]
fn build(ctx: CallContext) -> Result<JsValue> {
    json_to_js(
        ctx.env(),
        &serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "sourceRev": env!("OPEN3D_SOURCE_REV"),
            "dirty": env!("OPEN3D_SOURCE_DIRTY") == "true",
            "geometryRev": env!("OPEN3D_GEOMETRY_REV"),
            "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
        }),
    )
}

/// The frozen authoring contract a host must agree with before sending work.
///
/// Returns `{ units, up, forward, handedness, space, identity, formats }`. A
/// host that cannot honour the basis or the unit scale is expected to refuse
/// the asset; nothing downstream reinterprets it.
#[function(js_name = "contractSurface")]
fn contract_surface(ctx: CallContext) -> Result<JsValue> {
    json_to_js(
        ctx.env(),
        &serde_json::json!({
            "schema": "open-3d.contract/v0",
            "units": { "name": "millimetre", "perMetre": 1000.0 },
            "up": [0.0, 1.0, 0.0],
            "forward": [0.0, 0.0, 1.0],
            "right": [1.0, 0.0, 0.0],
            "handedness": "right",
            "space": { "stored": "local", "pivot": "explicit", "worldDerived": true },
            "identity": { "objects": "stable-id", "elements": "stable-id", "reorderStable": true },
            "formats": { "export": ["obj", "glb"], "planned": ["usdz"] },
        }),
    )
}

/// Canonical JSON text of a new, empty modelling document.
#[function(js_name = "docNew")]
fn doc_new(ctx: CallContext) -> Result<JsValue> {
    let text = doc::new_document().map_err(native_error)?;
    ctx.env().string(&text)
}

/// Applies a batch of modelling commands and answers `{ document, results, revision }`.
///
/// The batch is atomic: a failing command returns an error and no document, so
/// a host never receives a half-applied edit. An optional third argument
/// `{ "base": revision }` declares the revision the caller is editing; a
/// mismatch is refused as `stale_revision`.
#[function(js_name = "docApply")]
fn doc_apply(ctx: CallContext) -> Result<JsValue> {
    let document = ctx.arg(0)?.as_string()?;
    let commands = ctx.arg(1)?.as_string()?;
    let request = ctx.args().get(2).map(|value| value.as_string()).transpose()?;
    let base = match request.as_deref() {
        Some(text) => doc::decode_base(text).map_err(native_error)?,
        None => None,
    };
    let text = doc::apply(&document, &commands, base).map_err(native_error)?;
    ctx.env().string(&text)
}

/// Reports what changed between two document revisions as JSON text.
///
/// The answer is the change set `docApply` attaches to a batch; hosts use it
/// to compare revisions after undo, redo or reopening without re-deriving the
/// difference from summaries.
#[function(js_name = "docDiff")]
fn doc_diff(ctx: CallContext) -> Result<JsValue> {
    let before = ctx.arg(0)?.as_string()?;
    let after = ctx.arg(1)?.as_string()?;
    let text = doc::diff(&before, &after).map_err(native_error)?;
    ctx.env().string(&text)
}

/// Gives restored content a newer revision and answers the canonical text.
///
/// An undo or a redo swaps the body back, but the result is a new state: the
/// revision moves forward so a stale base is still refused afterwards.
#[function(js_name = "docStamp")]
fn doc_stamp(ctx: CallContext) -> Result<JsValue> {
    let document = ctx.arg(0)?.as_string()?;
    let request = optional_argument(&ctx, 1)?;
    let text = doc::stamp(&document, &request).map_err(native_error)?;
    ctx.env().string(&text)
}

/// Ids, names, counts, previews and world bounds of a document.
#[function(js_name = "docSummary")]
fn doc_summary(ctx: CallContext) -> Result<JsValue> {
    let document = ctx.arg(0)?.as_string()?;
    let text = doc::summary(&document).map_err(native_error)?;
    ctx.env().string(&text)
}

/// Measured topology of one definition, or of every definition.
#[function(js_name = "docDiagnose")]
fn doc_diagnose(ctx: CallContext) -> Result<JsValue> {
    let document = ctx.arg(0)?.as_string()?;
    let request = optional_argument(&ctx, 1)?;
    let text = doc::diagnose(&document, &request).map_err(native_error)?;
    ctx.env().string(&text)
}

/// Lists the live vertices of one definition, so a host can bind weights by id.
#[function(js_name = "docVertices")]
fn doc_vertices(ctx: CallContext) -> Result<JsValue> {
    let document = ctx.arg(0)?.as_string()?;
    let request = ctx.arg(1)?.as_string()?;
    let text = doc::vertices(&document, &request).map_err(native_error)?;
    ctx.env().string(&text)
}

/// Static OBJ text of one definition, or of every visible placement merged.
#[function(js_name = "docExportObj")]
fn doc_export_obj(ctx: CallContext) -> Result<JsValue> {
    let document = ctx.arg(0)?.as_string()?;
    let request = optional_argument(&ctx, 1)?;
    let text = doc::export_obj(&document, &request).map_err(native_error)?;
    ctx.env().string(&text)
}

/// Evaluates the document at one instant and answers joints, morphs, placements
/// and deformed world-space vertices as JSON text.
#[function(js_name = "docEvaluate")]
fn doc_evaluate(ctx: CallContext) -> Result<JsValue> {
    let document = ctx.arg(0)?.as_string()?;
    let request = optional_argument(&ctx, 1)?;
    let text = doc::evaluate(&document, &request).map_err(native_error)?;
    ctx.env().string(&text)
}

/// Checks the document at rest and at one instant; answers the health report.
#[function(js_name = "docCheck")]
fn doc_check(ctx: CallContext) -> Result<JsValue> {
    let document = ctx.arg(0)?.as_string()?;
    let request = optional_argument(&ctx, 1)?;
    let text = doc::check(&document, &request).map_err(native_error)?;
    ctx.env().string(&text)
}

/// Renders the document through one camera and answers the passes as base64 PNG.
///
/// The request carries the camera, the frame size and the passes to produce.
/// Depth is millimetres along the view axis, so a host can check the picture by
/// arithmetic; only visible placements contribute.
#[function(js_name = "docRender")]
fn doc_render(ctx: CallContext) -> Result<JsValue> {
    let document = ctx.arg(0)?.as_string()?;
    let request = ctx.arg(1)?.as_string()?;
    let text = doc::render(&document, &request).map_err(native_error)?;
    ctx.env().string(&text)
}

/// Picks the frontmost surface at one pixel of the rendered frame.
///
/// The request is `{ camera, width, height, x, y, pose?, clip? }`; the answer
/// names the stable placement id, its definition, effective material slot,
/// depth in millimetres, world normal and uv when one was rasterised.
#[function(js_name = "docPick")]
fn doc_pick(ctx: CallContext) -> Result<JsValue> {
    let document = ctx.arg(0)?.as_string()?;
    let request = ctx.arg(1)?.as_string()?;
    let text = doc::pick(&document, &request).map_err(native_error)?;
    ctx.env().string(&text)
}

/// Poses a declared skeleton and answers each joint's head, tail and length.
///
/// A rotation is given as an axis and an angle in the joint's own rest space, so
/// nothing here can rewrite the rest pose.
#[function(js_name = "skeletalAnimationPose")]
fn skeletal_animation_pose(ctx: CallContext) -> Result<JsValue> {
    let request = ctx.arg(0)?.as_string()?;
    let text = skeletal_animation::pose(&request).map_err(native_error)?;
    ctx.env().string(&text)
}

/// Deforms local positions with linear blend skinning under one pose.
#[function(js_name = "skeletalAnimationDeform")]
fn skeletal_animation_deform(ctx: CallContext) -> Result<JsValue> {
    let request = ctx.arg(0)?.as_string()?;
    let text = skeletal_animation::deform(&request).map_err(native_error)?;
    ctx.env().string(&text)
}

/// Solves a two-bone chain and reports the shortfall instead of stretching.
#[function(js_name = "skeletalAnimationInverseKinematics")]
fn skeletal_animation_inverse_kinematics(ctx: CallContext) -> Result<JsValue> {
    let request = ctx.arg(0)?.as_string()?;
    let text = skeletal_animation::ik(&request).map_err(native_error)?;
    ctx.env().string(&text)
}

/// Samples a keyed clip at one frame and answers the turns a pose can take.
///
/// The answer is axis-and-angle rotations for every joint the clip actually
/// moves, so it feeds straight back into `skeletalAnimationPose`,
/// `skeletalAnimationDeform` or a render.
#[function(js_name = "skeletalAnimationSample")]
fn skeletal_animation_sample(ctx: CallContext) -> Result<JsValue> {
    let request = ctx.arg(0)?.as_string()?;
    let text = skeletal_animation::sample(&request).map_err(native_error)?;
    ctx.env().string(&text)
}

/// Transforms a batch of points and directions by one rigid frame.
///
/// The argument is JSON `{ frame, points, vectors }`; the answer is
/// `{ points, vectors }` in the same order. Directions ignore translation and
/// the whole batch crosses the boundary once.
#[function(js_name = "transformRigid")]
fn transform_rigid(ctx: CallContext) -> Result<JsValue> {
    let input = ctx.arg(0)?.as_string()?;
    let text = doc::transform_rigid(&input).map_err(native_error)?;
    ctx.env().string(&text)
}

/// Composes an outer rigid frame with a batch of inner frames.
///
/// The argument is JSON `{ outer, inners }`; the answer is `{ frames }`, where
/// the inner frame applies first.
#[function(js_name = "composeRigid")]
fn compose_rigid(ctx: CallContext) -> Result<JsValue> {
    let input = ctx.arg(0)?.as_string()?;
    let text = doc::compose_rigid(&input).map_err(native_error)?;
    ctx.env().string(&text)
}

/// Writes the visible scene as one binary glTF and answers `{ bytes, glb }`.
#[function(js_name = "docExportGlb")]
fn doc_export_glb(ctx: CallContext) -> Result<JsValue> {
    let document = ctx.arg(0)?.as_string()?;
    let request = optional_argument(&ctx, 1)?;
    let text = doc::export_glb(&document, &request).map_err(native_error)?;
    ctx.env().string(&text)
}

/// A positional string argument, or `{}` when the caller omitted it.
fn optional_argument(ctx: &CallContext, index: usize) -> Result<String> {
    ctx.args().get(index).map(|value| value.as_string()).transpose().map(|value| value.unwrap_or_else(|| "{}".to_owned()))
}

/// Surfaces a domain failure with its stable code and structured facts.
fn native_error(error: media_types::Error) -> wae::Error {
    let mut message = format!("{}: {}", error.code(), error.message);
    for (key, value) in error.context() {
        message.push_str(&format!(" ({key}={value})"));
    }
    wae::Error::new(message)
}

/// Converts a serde value into a JavaScript value for the calling environment.
fn json_to_js(env: Env, value: &serde_json::Value) -> Result<JsValue> {
    match value {
        serde_json::Value::Null => env.null(),
        serde_json::Value::Bool(inner) => env.boolean(*inner),
        serde_json::Value::Number(number) => {
            if let Some(integer) = number.as_i64() {
                env.int64(integer)
            } else {
                env.double(number.as_f64().unwrap_or(0.0))
            }
        }
        serde_json::Value::String(text) => env.string(text),
        serde_json::Value::Array(items) => {
            let array = env.array_with_length(items.len())?;
            for (index, item) in items.iter().enumerate() {
                array.set_element(index as u32, json_to_js(env, item)?)?;
            }
            Ok(array)
        }
        serde_json::Value::Object(map) => {
            let object = env.object()?;
            for (key, item) in map {
                object.set_named(key, json_to_js(env, item)?)?;
            }
            Ok(object)
        }
    }
}

/// Opens the desktop workbench window.
///
/// The argument is a JSON string `{ contentDir, title?, sessionId? }`. Answers
/// `{ opened, reason?, title?, sessionId? }`; an already open window is refused
/// with `gui_already_open` instead of being replaced.
#[function(js_name = "openGui")]
fn open_gui(ctx: CallContext) -> Result<JsValue> {
    let options = ctx.arg(0)?.as_string()?;
    let text = gui::open(&options)?;
    ctx.env().string(&text)
}

/// Pumps one batch of window messages and answers pending page requests.
///
/// Answers a JSON array of requests while the window lives, or `null` once the
/// window is gone and no request remains. The main package owns the session and
/// answers each request through `guiReply`.
#[function(js_name = "pumpEvents")]
fn pump_events(ctx: CallContext) -> Result<JsValue> {
    match gui::pump()? {
        Some(text) => ctx.env().string(&text),
        None => Ok(ctx.env().null()?),
    }
}

/// Posts one JSON reply back to the workbench page.
#[function(js_name = "guiReply")]
fn gui_reply(ctx: CallContext) -> Result<JsValue> {
    let message = ctx.arg(0)?.as_string()?;
    gui::reply_message(&message)?;
    Ok(ctx.env().null()?)
}

/// Closes the workbench window and releases its session.
#[function(js_name = "closeGui")]
fn close_gui(ctx: CallContext) -> Result<JsValue> {
    gui::close();
    Ok(ctx.env().null()?)
}

/// Whether a workbench window is currently open.
#[function(js_name = "isGuiOpen")]
fn is_gui_open(ctx: CallContext) -> Result<JsValue> {
    ctx.env().boolean(gui::is_alive())
}

register_module![
    version,
    build,
    contract_surface,
    open_gui,
    pump_events,
    gui_reply,
    close_gui,
    is_gui_open,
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
