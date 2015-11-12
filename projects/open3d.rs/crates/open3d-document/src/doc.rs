//! Document ownership: canonical JSON text, transactions, revisions and diffs.
//!
//! The host owns the document as JSON text and hands it back with every call;
//! this crate decodes it, opens an edit, stamps revisions and reports what a
//! batch changed. It never runs a domain command itself.

use media_mesh::MeshDocument;
use media_types::Error;
use serde_json::Value;

/// Canonical JSON text of a fresh document: one neutral material, no geometry.
pub fn new_document() -> Result<String, Error> {
    MeshDocument::new().to_json()
}
/// Reports what changed between two revisions of a document.
pub fn diff_typed(before: &str, after: &str) -> Result<media_mesh::ChangeSet, Error> {
    let earlier = decode_document(before)?;
    let later = decode_document(after)?;
    Ok(later.changes_since(&earlier))
}
/// Gives restored content a newer revision and returns the canonical text.
///
/// An undo or a redo swaps the body back but the result is a new state, so the
/// revision moves forward instead of being reused. A revision that is not
/// strictly newer is refused as `stale_revision`.
pub fn stamp_typed(document: &str, revision: u32) -> Result<String, Error> {
    let mut document = decode_document(document)?;
    document.stamp(revision)?;
    document.to_json()
}
/// Accepts a bare document or the result of a previous call.
pub fn decode_document(text: &str) -> Result<MeshDocument, Error> {
    let value: Value = serde_json::from_str(text).map_err(|error| Error::invalid_input(format!("document: {error}")))?;
    let value = if value.get("schema").is_some() {
        value
    } else {
        value
            .get("document")
            .cloned()
            .ok_or_else(|| Error::invalid_input("document: expected a document, or a call result carrying one"))?
    };
    MeshDocument::from_json(&value.to_string())
}
