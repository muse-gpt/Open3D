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
            "formats": { "export": ["obj"], "planned": ["gltf", "glb"] },
        }),
    )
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

register_module![version, build, contract_surface];
