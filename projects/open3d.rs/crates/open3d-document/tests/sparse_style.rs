//! Sparse object material overrides, legacy migration and styling-aware change reports.

use geometry::Affine3;
use media_mesh::{DefinitionId, Mesh, MeshDocument};
use open3d_document::change::{ChangeReport, StylingChange};
use open3d_document::doc::{decode_styled, diff_report, encode_styled};
use open3d_document::style::{MaterialStyle, MaterialStylePatch, ShadingClass, Styling};
use open3d_document::DocumentSession;

fn scene() -> (MeshDocument, u32, u32) {
    let mut document = MeshDocument::new();
    let definition = document.add_definition("crate", Mesh::boxy([100.0, 100.0, 100.0])).expect("definition");
    let left = document.add_object("left", definition, Affine3::IDENTITY).expect("left");
    let right = document.add_object("right", definition, Affine3::translate([300.0, 0.0, 0.0])).expect("right");
    (document, left.0, right.0)
}

#[test]
fn object_override_is_sparse_and_inherits_later_slot_edits() {
    let mut styling = Styling::default();
    styling
        .apply_material_style(0, &MaterialStylePatch { rim_strength: Some(0.2), ..MaterialStylePatch::default() })
        .expect("slot");
    styling
        .apply_object_style(7, 0, &MaterialStylePatch { rim_strength: Some(0.9), ..MaterialStylePatch::default() })
        .expect("object");
    let stored = styling.object_override(7, 0).expect("override stored");
    assert_eq!(stored.patch.rim_strength, Some(0.9));
    assert!(stored.patch.bands.is_none() && stored.patch.specular_strength.is_none(), "only the touched field is stored");

    // A later shared-slot edit still reaches the override for fields it never set.
    styling
        .apply_material_style(0, &MaterialStylePatch { rim_strength: Some(0.5), specular_strength: Some(0.8), ..MaterialStylePatch::default() })
        .expect("slot edit");
    let effective = styling.effective_style_for(7, 0);
    assert!((effective.rim_strength - 0.9).abs() < 1e-6, "the overridden field keeps the object value");
    assert!((effective.specular_strength - 0.8).abs() < 1e-6, "the untouched field follows the shared slot");
    assert!((styling.style_for(0).rim_strength - 0.5).abs() < 1e-6);
    assert!((styling.effective_style_for(8, 0).rim_strength - 0.5).abs() < 1e-6, "a sibling placement inherits the slot");

    // The stored record is sparse in JSON too.
    let value = styling.to_json_value();
    let stored_json = &value["objectMaterials"]["7"]["0"];
    assert!((stored_json["rimStrength"].as_f64().expect("rimStrength") - 0.9).abs() < 1e-6);
    assert!(stored_json.get("bands").is_none(), "unset fields are never frozen into the document");
    assert!(stored_json.get("specularStrength").is_none());

    // Round-tripping keeps the effective material and inheritance.
    let mut decoded = Styling::from_json_value(&value).expect("decode");
    assert_eq!(decoded.effective_style_for(7, 0), effective);
    assert!(decoded.clear_object_override(7, 0));
    assert!(decoded.object_override(7, 0).is_none());
    assert!((decoded.effective_style_for(7, 0).rim_strength - 0.5).abs() < 1e-6, "clearing returns to the shared slot");
}

#[test]
fn legacy_frozen_object_records_migrate_to_sparse_overrides() {
    // Old documents wrote every material field for an object override, even
    // when the object merely repeated its slot's values.
    let full = MaterialStyle::of(ShadingClass::Hair);
    let mut legacy = serde_json::Map::new();
    legacy.insert("class".into(), serde_json::json!("hair"));
    legacy.insert("bands".into(), serde_json::json!(full.bands));
    legacy.insert("bandGains".into(), serde_json::json!(full.band_gains));
    legacy.insert("rimStrength".into(), serde_json::json!(0.4));
    legacy.insert("rimPower".into(), serde_json::json!(full.rim_power));
    legacy.insert("specularStrength".into(), serde_json::json!(full.specular_strength));
    legacy.insert("specularPower".into(), serde_json::json!(full.specular_power));
    legacy.insert("doubleSided".into(), serde_json::json!(full.double_sided));
    legacy.insert("eyeSecondary".into(), serde_json::json!(full.eye_secondary));
    legacy.insert("physicalSpecular".into(), serde_json::json!(full.physical_specular));
    legacy.insert("narrowRoughness".into(), serde_json::json!(full.narrow_roughness));
    legacy.insert("narrowWeight".into(), serde_json::json!(full.narrow_weight));
    legacy.insert("wetness".into(), serde_json::json!(full.wetness));
    let styling_json = serde_json::json!({
        "materials": { "0": { "class": "hair", "rimStrength": 0.4 } },
        "objectMaterials": { "7": { "0": serde_json::Value::Object(legacy) } }
    });
    let mut styling = Styling::from_json_value(&styling_json).expect("legacy decode");
    // Every frozen field equals the slot base: nothing is overridden and later
    // slot edits flow through again.
    assert!(styling.object_override(7, 0).is_none(), "a frozen copy of the base becomes no override at all");
    styling
        .apply_material_style(0, &MaterialStylePatch { rim_strength: Some(0.55), ..MaterialStylePatch::default() })
        .expect("slot edit");
    assert!((styling.effective_style_for(7, 0).rim_strength - 0.55).abs() < 1e-6, "legacy freeze no longer blocks base edits");

    // A legacy record that really differed keeps only the differing fields.
    let mut differing = serde_json::Map::new();
    differing.insert("class".into(), serde_json::json!("hair"));
    differing.insert("bands".into(), serde_json::json!(full.bands));
    differing.insert("bandGains".into(), serde_json::json!(full.band_gains));
    differing.insert("rimStrength".into(), serde_json::json!(0.9));
    differing.insert("doubleSided".into(), serde_json::json!(full.double_sided));
    differing.insert("eyeSecondary".into(), serde_json::json!(full.eye_secondary));
    differing.insert("physicalSpecular".into(), serde_json::json!(full.physical_specular));
    differing.insert("narrowRoughness".into(), serde_json::json!(full.narrow_roughness));
    differing.insert("narrowWeight".into(), serde_json::json!(full.narrow_weight));
    differing.insert("wetness".into(), serde_json::json!(full.wetness));
    differing.insert("specularStrength".into(), serde_json::json!(full.specular_strength));
    differing.insert("specularPower".into(), serde_json::json!(full.specular_power));
    differing.insert("rimPower".into(), serde_json::json!(full.rim_power));
    let styling_json = serde_json::json!({
        "materials": { "0": { "class": "hair", "rimStrength": 0.4 } },
        "objectMaterials": { "7": { "0": serde_json::Value::Object(differing) } }
    });
    let migrated = Styling::from_json_value(&styling_json).expect("legacy decode");
    let stored = migrated.object_override(7, 0).expect("real difference survives");
    assert_eq!(stored.patch.rim_strength, Some(0.9));
    assert!(stored.patch.bands.is_none(), "equal fields are dropped from the migrated override");
    assert!((migrated.effective_style_for(7, 0).rim_strength - 0.9).abs() < 1e-6);
    assert!((migrated.effective_style_for(7, 0).band_gains[0] - full.band_gains[0]).abs() < 1e-6);
}

#[test]
fn styling_only_edits_report_a_non_empty_change_set() {
    let (document, left, _right) = scene();
    let mut styling = Styling::default();
    styling
        .apply_material_style(0, &MaterialStylePatch { rim_strength: Some(0.2), ..MaterialStylePatch::default() })
        .expect("slot");
    let before = encode_styled(&document, &styling).expect("before");
    styling
        .apply_object_style(left, 0, &MaterialStylePatch { class: Some(ShadingClass::Metal), rim_strength: Some(0.9), ..MaterialStylePatch::default() })
        .expect("object override");
    let after = encode_styled(&document, &styling).expect("after");

    let (changes, styling_change) = diff_report(&before, &after).expect("diff");
    assert!(changes.definitions.is_empty() && changes.objects.len() == 1, "{:?}", changes.objects);
    assert_eq!(changes.objects[0].id, left);
    assert!(changes.objects[0].reasons.contains(&media_mesh::ObjectReason::MaterialOverride));
    assert_eq!(changes.affected, vec![left], "only the overridden placement is invalidated");
    assert_eq!(styling_change.object_styles.len(), 1);
    assert_eq!(styling_change.object_styles[0].object, left);
    assert_eq!(styling_change.object_styles[0].slot, 0);
    assert!(styling_change.material_slots.is_empty());
    let decoded_after = decode_styled(&after).expect("decode");
    let decoded_before = decode_styled(&before).expect("decode before");
    let report = ChangeReport::between(
        &decoded_before.document,
        &decoded_before.styling,
        &decoded_before.semantics,
        &decoded_after.document,
        &decoded_after.styling,
        &decoded_after.semantics,
    );
    assert_eq!(report.changes, changes);
    assert_eq!(report.styling, styling_change);
}

#[test]
fn slot_outline_and_normal_style_edits_reach_the_change_report() {
    let (document, left, right) = scene();
    let mut before_text = encode_styled(&document, &Styling::default()).expect("plain");
    let mut styling = Styling::default();
    styling.apply_outline(&open3d_document::style::OutlinePatch { width: Some(1.5), ..Default::default() }).expect("outline");
    let after_text = encode_styled(&document, &styling).expect("outline");
    let (changes, styling_change) = diff_report(&before_text, &after_text).expect("diff");
    assert!(styling_change.outline);
    assert_eq!(changes.affected, vec![left, right], "outline edits invalidate every placement");
    assert!(changes.definitions.is_empty() && changes.objects.is_empty());

    let mut slot_styling = Styling::default();
    slot_styling
        .apply_material_style(0, &MaterialStylePatch { rim_strength: Some(0.7), ..MaterialStylePatch::default() })
        .expect("slot");
    let slot_text = encode_styled(&document, &slot_styling).expect("slot");
    before_text = after_text;
    let (changes, styling_change) = diff_report(&before_text, &slot_text).expect("diff slot");
    assert_eq!(styling_change.material_slots, vec![0]);
    assert_eq!(changes.affected, vec![left, right], "both placements paint the edited slot");
    assert_eq!(changes.materials.len(), 1);
    assert_eq!(changes.materials[0].slot, 0);
    assert_eq!(changes.materials[0].change, media_mesh::PresenceChange::Changed);
}

#[test]
fn a_session_style_command_reports_styling_without_mesh_changes() {
    let (document, left, _right) = scene();
    let text = encode_styled(&document, &Styling::default()).expect("text");
    let mut session = DocumentSession::open(&text).expect("open");
    let commit = session
        .transact_styled(None, |_document, styling| {
            styling.apply_object_style(left, 0, &MaterialStylePatch { wetness: Some(0.6), ..MaterialStylePatch::default() })
        })
        .expect("style commit");
    assert!(commit.changes.definitions.is_empty());
    assert_eq!(commit.changes.affected, vec![left]);
    assert_eq!(commit.styling.object_styles.len(), 1);
    assert_eq!(commit.styling.object_styles[0].object, left);
    assert!(commit.changes.objects.iter().any(|entry| entry.id == left && entry.reasons.contains(&media_mesh::ObjectReason::MaterialOverride)));
    let undone = session.undo(None).expect("undo");
    assert_eq!(undone.changes.affected, vec![left], "undoing the style edit invalidates the same placement");
    assert!(undone.styling.object_styles.iter().any(|entry| entry.object == left));
    let _ = StylingChange::default().is_empty();
    let _ = DefinitionId(0);
}

#[test]
fn accepted_style_matrix_keeps_geometry_and_survives_undo_and_cold_reopen() {
    use open3d_document::encode_styled_full;
    use open3d_document::SceneSemantics;

    let (document, left, right) = scene();
    let baseline_geometry = {
        let mut value: serde_json::Value = serde_json::from_str(&document.to_json().expect("geometry json")).expect("parse");
        value.as_object_mut().expect("object").remove("revision");
        value
    };
    let text = encode_styled(&document, &Styling::default()).expect("styled");
    let mut session = DocumentSession::open(&text).expect("open");
    let slot_style = |rim: f32, specular: f32| MaterialStylePatch {
        rim_strength: Some(rim),
        specular_strength: Some(specular),
        ..MaterialStylePatch::default()
    };
    let read = |session: &DocumentSession| -> (f32, f32, f32, f32) {
        let snapshot = session.snapshot().expect("snapshot");
        let (_document, styling) = snapshot.read_styled().expect("read");
        let a = styling.effective_style_for(left, 0);
        let b = styling.effective_style_for(right, 0);
        (a.rim_strength, a.specular_strength, b.rim_strength, b.specular_strength)
    };
    let schema_text = |session: &DocumentSession| -> String {
        let snapshot = session.snapshot().expect("snapshot");
        let (doc, styling, semantics) = snapshot.read_semantic().expect("read semantic");
        encode_styled_full(doc, styling, semantics).expect("encode")
    };
    // Shared initial values 0.6 / 0.6 for both placements.
    let initial = session
        .transact_styled(None, |_document, styling| styling.apply_material_style(0, &slot_style(0.6, 0.6)))
        .expect("initial slot style");
    assert_eq!(read(&session), (0.6, 0.6, 0.6, 0.6));
    assert!(initial.changes.objects.is_empty(), "a shared slot edit reports no geometry change");
    assert!(initial.changes.materials.iter().any(|entry| entry.slot == 0 && entry.change == media_mesh::PresenceChange::Changed));

    // Only A changes: 0 / 0.6.
    let only_a = session
        .transact_styled(None, |_document, styling| styling.apply_object_style(left, 0, &slot_style(0.0, 0.0)))
        .expect("override A");
    assert_eq!(read(&session), (0.0, 0.0, 0.6, 0.6));
    assert!(only_a.changes.affected.contains(&left) && !only_a.changes.affected.contains(&right));
    assert!(only_a.styling.object_styles.iter().any(|entry| entry.object == left && entry.slot == 0));

    // Shared slot changes: A keeps its explicit zero, B inherits 0.4.
    session
        .transact_styled(None, |_document, styling| styling.apply_material_style(0, &slot_style(0.4, 0.4)))
        .expect("shared slot");
    assert_eq!(read(&session), (0.0, 0.0, 0.4, 0.4));

    // Clear A's contribution: A inherits 0.4 too.
    let cleared = session
        .transact_styled(None, |_document, styling| {
            let _removed = styling.clear_object_override(left, 0);
            Ok::<(), media_types::Error>(())
        })
        .expect("clear A");
    assert_eq!(read(&session), (0.4, 0.4, 0.4, 0.4));
    assert!(cleared.styling.object_styles.iter().any(|entry| entry.object == left));
    let after_clear_text = schema_text(&session);

    // Undo the clear: A returns to its explicit zero while B stays 0.4.
    session.undo(None).expect("undo clear");
    assert_eq!(read(&session), (0.0, 0.0, 0.4, 0.4));

    // Cold reopen carries the exact same answers.
    let reopen_text = schema_text(&session);
    let reopened = DocumentSession::open(&reopen_text).expect("reopen");
    assert_eq!(read(&reopened), (0.0, 0.0, 0.4, 0.4));

    // The cleared state also reopens exactly as its own state.
    let reopened_cleared = DocumentSession::open(&after_clear_text).expect("reopen cleared");
    assert_eq!(read(&reopened_cleared), (0.4, 0.4, 0.4, 0.4));

    // No style command touched geometry bytes.
    let snapshot = session.snapshot().expect("snapshot");
    let (doc, _styling, _semantics) = snapshot.read_semantic().expect("read semantic");
    let mut final_geometry: serde_json::Value = serde_json::from_str(&doc.to_json().expect("geometry json")).expect("parse");
    final_geometry.as_object_mut().expect("object").remove("revision");
    assert_eq!(final_geometry, baseline_geometry, "style edits never recompute geometry");
    let _ = SceneSemantics::default();
}

