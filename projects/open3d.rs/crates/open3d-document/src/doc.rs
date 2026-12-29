//! Document ownership: canonical JSON text, transactions, revisions and diffs.
//!
//! The host owns the document as JSON text and hands it back with every call;
//! this crate decodes it, opens an edit, stamps revisions and reports what a
//! batch changed. It never runs a domain command itself.

use media_mesh::MeshDocument;
use media_types::Error;
use serde_json::Value;

use crate::construction::Construction;
use crate::semantics::SceneSemantics;
use crate::style::Styling;

/// One decoded document together with its Open3D extensions.
#[derive(Debug, Clone, PartialEq)]
pub struct StyledDocument {
    /// Neutral mesh document.
    pub document: MeshDocument,
    /// Product styling extension; empty when the document carries none.
    pub styling: Styling,
    /// Neutral definition/use identities; empty when none are bound.
    pub semantics: SceneSemantics,
    /// Author-side construction records; empty when geometries are static.
    pub construction: Construction,
}

/// Canonical JSON text of a fresh document: one neutral material, no geometry.
pub fn new_document() -> Result<String, Error> {
    MeshDocument::new().to_json()
}
/// Reports what changed between two revisions of a document, including the
/// styling scope and identity differences the neutral mesh diff cannot see.
pub fn diff_report(before: &str, after: &str) -> Result<(media_mesh::ChangeSet, crate::change::StylingChange), Error> {
    let earlier = decode_styled(before)?;
    let later = decode_styled(after)?;
    let report = crate::change::ChangeReport::between(
        &earlier.document,
        &earlier.styling,
        &earlier.semantics,
        &later.document,
        &later.styling,
        &later.semantics,
    );
    Ok((report.changes, report.styling))
}
/// Reports what changed between two revisions of a document.
pub fn diff_typed(before: &str, after: &str) -> Result<media_mesh::ChangeSet, Error> {
    diff_report(before, after).map(|(changes, _)| changes)
}
/// Gives restored content a newer revision and returns the canonical text.
///
/// An undo or a redo swaps the body back but the result is a new state, so the
/// revision moves forward instead of being reused. A revision that is not
/// strictly newer is refused as `stale_revision`. Styling rides along unchanged.
pub fn stamp_typed(document: &str, revision: u32) -> Result<String, Error> {
    let StyledDocument { mut document, styling, semantics, construction } = decode_styled(document)?;
    document.stamp(revision)?;
    encode_styled_full_with(&document, &styling, &semantics, &construction)
}
/// Accepts a bare document or the result of a previous call, dropping styling.
pub fn decode_document(text: &str) -> Result<MeshDocument, Error> {
    decode_styled(text).map(|styled| styled.document)
}
/// Accepts a bare document or the result of a previous call, keeping styling.
pub fn decode_styled(text: &str) -> Result<StyledDocument, Error> {
    let value: Value = serde_json::from_str(text).map_err(|error| Error::invalid_input(format!("document: {error}")))?;
    let mut value = if value.get("schema").is_some() {
        value
    } else {
        value
            .get("document")
            .cloned()
            .ok_or_else(|| Error::invalid_input("document: expected a document, or a call result carrying one"))?
    };
    let styling = match value.as_object_mut().and_then(|object| object.remove("styling")) {
        Some(entry) => Styling::from_json_value(&entry)?,
        None => Styling::default(),
    };
    let semantics = SceneSemantics::from_json_value(value.as_object().and_then(|object| object.get("semantics")))?;
    let construction = Construction::from_json_value(value.as_object().and_then(|object| object.get("construction")))?;
    if let Some(object) = value.as_object_mut() {
        object.remove("semantics");
        object.remove("construction");
    }
    let document = MeshDocument::from_json(&value.to_string())?;
    Ok(StyledDocument { document, styling, semantics, construction })
}
/// Serialises a document and, when present, its styling extension.
///
/// An empty styling is omitted, so unstyled documents keep the exact canonical
/// bytes the neutral document writer produces.
pub fn encode_styled(document: &MeshDocument, styling: &Styling) -> Result<String, Error> {
    encode_styled_full(document, styling, &SceneSemantics::default())
}

/// Serialises a document with its styling and neutral identity extensions.
///
/// Empty extensions are omitted so a plain document keeps canonical bytes.
pub fn encode_styled_full(document: &MeshDocument, styling: &Styling, semantics: &SceneSemantics) -> Result<String, Error> {
    encode_styled_full_with(document, styling, semantics, &Construction::default())
}

/// Serialises a document with all product extensions, omitting empty ones.
///
/// `construction` is the editable source of parametric definitions; it is an
/// additive top-level member beside `styling` and `semantics`.
pub fn encode_styled_full_with(
    document: &MeshDocument,
    styling: &Styling,
    semantics: &SceneSemantics,
    construction: &Construction,
) -> Result<String, Error> {
    let text = document.to_json()?;
    let styling_text = if styling.is_empty() { None } else { Some(styling.to_json_text()?) };
    let semantics_text = semantics.to_json_text()?;
    let construction_text = if construction.is_empty() { None } else { Some(construction.to_json_text()?) };
    if styling_text.is_none() && semantics_text.is_none() && construction_text.is_none() {
        return Ok(text);
    }
    let trimmed = text.trim_end();
    let Some(body) = trimmed.strip_suffix('}') else {
        return Err(Error::invalid_input("document: canonical text is not a JSON object"));
    };
    let mut extension = String::new();
    if let Some(styling_text) = styling_text {
        extension.push_str(&format!(",\"styling\":{styling_text}"));
    }
    if let Some(semantics_text) = semantics_text {
        extension.push_str(&format!(",\"semantics\":{semantics_text}"));
    }
    if let Some(construction_text) = construction_text {
        extension.push_str(&format!(",\"construction\":{construction_text}"));
    }
    Ok(format!("{body}{extension}}}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::{MaterialStylePatch, ShadingClass};

    #[test]
    fn styling_round_trips_beside_the_neutral_document_fields() {
        let base = new_document().expect("new");
        let mut document = MeshDocument::from_json(&base).expect("parse");
        document.begin_edit(None).expect("edit");
        let mut styling = Styling::default();
        styling
            .apply_material_style(0, &MaterialStylePatch { class: Some(ShadingClass::Hair), ..MaterialStylePatch::default() })
            .expect("style");
        let text = encode_styled(&document, &styling).expect("encode");
        let value: Value = serde_json::from_str(&text).expect("json");
        assert!(value.get("schema").is_some(), "neutral fields stay at the top level");
        assert_eq!(value.get("revision").and_then(Value::as_u64), Some(1));
        assert!(value.get("styling").is_some(), "styling is the additive member");
        let decoded = decode_styled(&text).expect("decode");
        assert_eq!(decoded.document, document);
        assert_eq!(decoded.styling, styling);
        assert_eq!(decode_document(&text).expect("plain decode"), document);
    }

    #[test]
    fn an_unstyled_document_keeps_its_canonical_bytes() {
        let base = new_document().expect("new");
        let document = MeshDocument::from_json(&base).expect("parse");
        assert_eq!(encode_styled(&document, &Styling::default()).expect("encode"), document.to_json().expect("json"));
    }
}
