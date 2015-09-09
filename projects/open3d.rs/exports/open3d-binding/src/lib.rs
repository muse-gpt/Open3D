//! Host-facing contract shared by the N-API and WebAssembly exports.
//!
//! Both exports answer the same JavaScript shape and the same error text. The
//! description lives here once, so a host reads one contract and a divergence
//! becomes a compile error in both bindings instead of a runtime difference in
//! one of them.
//!
//! This is an export-layer crate on purpose: its keys are the JavaScript wire
//! spelling (`perMetre`, `coveredPixels`), which the Rust core never uses. The
//! document, command and evaluation semantics stay in `open3d-types`.

#![deny(missing_docs)]

use media_types::Error;

/// The frozen authoring contract a host must agree with before sending work.
///
/// Keys are the JavaScript spelling every binding answers; a host that cannot
/// honour the basis or the unit scale is expected to refuse the asset.
#[must_use]
pub fn contract_surface() -> serde_json::Value {
    serde_json::json!({
        "schema": "open-3d.contract/v0",
        "units": { "name": "millimetre", "perMetre": 1000.0 },
        "up": [0.0, 1.0, 0.0],
        "forward": [0.0, 0.0, 1.0],
        "right": [1.0, 0.0, 0.0],
        "handedness": "right",
        "space": { "stored": "local", "pivot": "explicit", "worldDerived": true },
        "identity": { "objects": "stable-id", "elements": "stable-id", "reorderStable": true },
        "formats": { "export": ["obj", "glb"], "planned": ["usdz"] },
    })
}

/// One host-readable failure: `code: message (key=value)`.
///
/// Both bindings throw exactly this text, so a host matches one spelling no
/// matter which target answered. Context keys are the stable core names.
#[must_use]
pub fn failure(error: &Error) -> String {
    let mut message = format!("{}: {}", error.code(), error.message);
    for (key, value) in error.context() {
        message.push_str(&format!(" ({key}={value})"));
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_contract_keeps_the_javascript_spelling() {
        let contract = contract_surface();
        assert_eq!(contract["schema"], "open-3d.contract/v0");
        assert_eq!(contract["units"]["perMetre"], 1000.0);
        assert_eq!(contract["space"]["worldDerived"], true);
        assert!(contract.get("per_metre").is_none(), "the wire spelling is camelCase");
    }

    #[test]
    fn a_failure_names_its_code_and_context() {
        let mut error = Error::invalid_input("expected a mesh");
        error = error.with_context("definition", "3");
        let text = failure(&error);
        assert!(text.starts_with(&format!("{}: ", error.code())), "{text}");
        assert!(text.contains("expected a mesh"), "{text}");
        assert!(text.contains("(definition=3)"), "{text}");
    }
}
