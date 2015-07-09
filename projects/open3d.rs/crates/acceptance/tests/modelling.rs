//! The first modelling chain, measured rather than asserted by the product.
//!
//! A crate is created once, placed twice, edited once and then exported; every
//! number below is the millimetre the contract promises. The protocol is the
//! same one the Node surface forwards, so a green run here means the emitted
//! addon performs the same edit, not a parallel implementation of it.

use open3d_napi::doc::{apply, diagnose, export_obj, new_document, stamp, summary};
use serde_json::Value;

/// Runs a batch and returns the new document text plus the per-command results.
fn run(document: &str, commands: &str) -> (String, Value) {
    let envelope: Value =
        serde_json::from_str(&apply(document, commands, None).expect("the batch applies")).expect("json");
    (envelope["document"].to_string(), envelope["results"].clone())
}

fn boxed() -> String {
    let empty = new_document().expect("an empty document");
    let (document, _) = run(&empty, r#"[{"kind":"add-boxy","name":"crate","size":[100,100,100]}]"#);
    document
}

fn counts(document: &str) -> Value {
    let summary: Value = serde_json::from_str(&summary(document).expect("a summary")).expect("json");
    summary["counts"].clone()
}

/// Millimetre comparison that ignores the last `f32` bits of a rotation.
fn near(value: &Value, expected: f64, tolerance: f64) -> bool {
    value.as_f64().is_some_and(|actual| (actual - expected).abs() <= tolerance)
}

#[test]
fn a_crate_placed_twice_keeps_one_definition_and_two_placements() {
    let document = boxed();
    let (document, results) = run(
        &document,
        r#"[
            {"kind":"place","name":"crate-a","definition":0},
            {"kind":"place","name":"crate-b","definition":0,"transform":{"translation":[300,0,0]}}
        ]"#,
    );
    assert_eq!(results[1]["worldBounds"]["min"][0].as_f64(), Some(250.0));
    assert_eq!(results[1]["worldBounds"]["max"][0].as_f64(), Some(350.0));
    let counts = counts(&document);
    assert_eq!(counts["definitions"].as_u64(), Some(1), "both placements draw one definition");
    assert_eq!(counts["objects"].as_u64(), Some(2));
    assert_eq!(counts["vertices"].as_u64(), Some(8), "the eight vertices are authored once");
}

#[test]
fn raising_the_shared_definition_reaches_every_placement() {
    let document = boxed();
    let (document, _) = run(
        &document,
        r#"[
            {"kind":"place","name":"crate-a","definition":0},
            {"kind":"place","name":"crate-b","definition":0,"transform":{"translation":[300,0,0]}}
        ]"#,
    );
    // Lift the +Y face by 40 mm: the edit belongs to the definition.
    let (document, results) = run(&document, r#"[{"kind":"extrude","definition":0,"point":[0,50,0],"distance":40}]"#);
    assert_eq!(results[0]["preview"]["bounds"]["max"][1].as_f64(), Some(90.0));
    let summary: Value = serde_json::from_str(&summary(&document).expect("a summary")).expect("json");
    for object in summary["objects"].as_array().expect("objects") {
        assert_eq!(object["worldBounds"]["max"][1].as_f64(), Some(90.0), "{object}");
    }
}

#[test]
fn moving_one_placement_leaves_the_other_alone() {
    let document = boxed();
    let (document, _) = run(
        &document,
        r#"[
            {"kind":"place","name":"crate-a","definition":0},
            {"kind":"place","name":"crate-b","definition":0,"transform":{"translation":[300,0,0]}}
        ]"#,
    );
    let before: Value = serde_json::from_str(&summary(&document).expect("a summary")).expect("json");
    let untouched = before["objects"][1]["worldBounds"].clone();
    let (document, results) = run(&document, r#"[{"kind":"transform-object","object":0,"transform":{"translation":[0,0,150]}}]"#);
    assert_eq!(results[0]["worldBounds"]["min"][2].as_f64(), Some(100.0));
    let after: Value = serde_json::from_str(&summary(&document).expect("a summary")).expect("json");
    assert_eq!(after["objects"][1]["worldBounds"], untouched, "the untouched placement is bit-identical");
}

#[test]
fn a_hinged_placement_lands_on_hand_computed_bounds() {
    let document = boxed();
    // Hinge along the edge through (0, -50, 50) and swing 90 degrees about +X.
    let (_document, results) = run(
        &document,
        r#"[{"kind":"place","name":"lid","definition":0,"transform":{
            "translation":[0,0,0],
            "rotation":[0.70710677,0,0,0.70710677],
            "pivot":[0,-50,50]
        }}]"#,
    );
    let bounds = &results[0]["worldBounds"];
    assert!(near(&bounds["min"][1], -50.0, 1e-3), "{bounds}");
    assert!(near(&bounds["max"][1], 50.0, 1e-3), "the lid stands upright: {bounds}");
    assert!(near(&bounds["min"][2], 50.0, 1e-3), "it stops on the hinge plane: {bounds}");
    assert!(near(&bounds["max"][2], 150.0, 1e-3), "it rises 100 mm: {bounds}");
    assert!(near(&bounds["min"][0], -50.0, 1e-3), "the hinge keeps its own span: {bounds}");
}

#[test]
fn a_closed_box_is_measured_closed_with_the_expected_area_and_volume() {
    let document = boxed();
    let report: Value = serde_json::from_str(&diagnose(&document, "{}").expect("a diagnosis")).expect("json");
    assert_eq!(report["closed"].as_bool(), Some(true), "{report}");
    let mesh = &report["meshes"][0];
    assert!(near(&mesh["surfaceArea"], 60_000.0, 1e-3), "six 100 mm faces: {mesh}");
    // The sign is the contract: a positive volume means the winding is outward,
    // and one `f32` unit of a million is 1/16 mm³.
    assert!(near(&mesh["signedVolume"], 1_000_000.0, 1.0), "positive winding is outward: {mesh}");
    assert_eq!(mesh["boundaryEdges"].as_array().map(Vec::len), Some(0));
}

#[test]
fn obj_export_writes_millimetres_with_stable_vertex_order() {
    let document = boxed();
    let obj = export_obj(&document, r#"{"definition":0,"name":"crate"}"#).expect("an export");
    assert!(obj.starts_with("o crate\n"), "{obj}");
    assert_eq!(obj.lines().filter(|line| line.starts_with("v ")).count(), 8);
    assert_eq!(obj.lines().filter(|line| line.starts_with("f ")).count(), 6);
    assert!(obj.contains("v -50.000000"), "the numbers are millimetres: {obj}");

    // Re-running the same export must produce the same bytes.
    assert_eq!(obj, export_obj(&document, r#"{"definition":0,"name":"crate"}"#).expect("an export"));
}

#[test]
fn a_merged_export_bakes_each_placement_into_its_own_copy() {
    let document = boxed();
    let (document, _) = run(
        &document,
        r#"[
            {"kind":"place","name":"crate-a","definition":0},
            {"kind":"place","name":"crate-b","definition":0,"transform":{"translation":[300,0,0]}}
        ]"#,
    );
    let obj = export_obj(&document, "{}").expect("an export");
    assert_eq!(obj.lines().filter(|line| line.starts_with("v ")).count(), 16);
    assert!(obj.contains("v 350.000000"), "the far placement is baked in: {obj}");
}

#[test]
fn a_material_slot_reaches_the_export_as_a_usemtl_group() {
    let document = boxed();
    let (document, results) = run(&document, r##"[{"kind":"add-material","name":"brass","color":"#cc9933"}]"##);
    assert_eq!(results[0]["slot"].as_u64(), Some(1), "the neutral slot keeps index zero");
    let (document, _) = run(&document, r#"[{"kind":"assign-material","definition":0,"point":[0,50,0],"slot":1}]"#);
    let obj = export_obj(&document, r#"{"definition":0}"#).expect("an export");
    assert!(obj.contains("usemtl brass"), "{obj}");
}

#[test]
fn ids_keep_growing_after_a_save_and_reload() {
    let document = boxed();
    let saved: Value = serde_json::from_str(&document).expect("json");
    assert_eq!(saved["schema"].as_str(), Some("open-3d.doc/v0"));
    let reloaded = saved.to_string();
    let (document, results) = run(&reloaded, r#"[{"kind":"add-boxy","name":"lid","size":[100,20,100]}]"#);
    assert_eq!(results[0]["definition"].as_u64(), Some(1), "a re-opened document never reuses an id");
    assert_eq!(counts(&document)["objects"].as_u64(), Some(0));
}

#[test]
fn a_restored_document_claims_a_newer_revision_and_keeps_its_body() {
    let document = boxed();
    let stamped: Value = serde_json::from_str(&stamp(&document, r#"{"revision":5}"#).expect("a newer revision")).expect("json");
    assert_eq!(stamped["revision"].as_u64(), Some(5));
    assert_eq!(stamped["definitions"].as_array().map(Vec::len), Some(1), "the body is untouched");
    let error = stamp(&document, r#"{"revision":0}"#).expect_err("a revision never moves backwards");
    assert_eq!(error.code(), "stale_revision");
    let error = apply(&stamped.to_string(), r#"[{"kind":"add-boxy","name":"lid","size":[10,10,10]}]"#, Some(1)).expect_err("the old base is still stale");
    assert_eq!(error.code(), "stale_revision", "restoring content never revives an old base");
}

#[test]
fn the_box_offers_its_six_sides_and_a_named_region_round_trips() {
    let document = boxed();
    // `+y` is the fifth face the box declares, and the only one facing up.
    let (document, results) = run(&document, r#"[{"kind":"select-faces","definition":0,"by":{"kind":"group","name":"+y"}}]"#);
    assert_eq!(results[0]["faces"][0].as_u64(), Some(4));
    let summary: Value = serde_json::from_str(&summary(&document).expect("a summary")).expect("json");
    assert_eq!(summary["previews"][0]["groups"].as_array().map(Vec::len), Some(6), "all six sides are named");

    let (document, results) = run(&document, r#"[{"kind":"group-faces","definition":0,"name":"lid","by":{"kind":"ids","ids":[4]}}]"#);
    assert_eq!(results[0]["name"].as_str(), Some("lid"));
    assert!(
        results[0]["preview"]["groups"].as_array().is_some_and(|groups| groups.iter().any(|name| name == "lid")),
        "the preview lists the new region: {}",
        results[0]["preview"]
    );

    let (document, results) = run(&document, r#"[{"kind":"select-faces","definition":0,"by":{"kind":"bounds","min":[-60,40,-60],"max":[60,60,60]}}]"#);
    assert_eq!(results[0]["faces"][0].as_u64(), Some(4), "a box around the top picks the top side");
    let (document, results) = run(&document, r#"[{"kind":"select-faces","definition":0,"by":{"kind":"group","name":"lid"}}]"#);
    assert_eq!(results[0]["faces"][0].as_u64(), Some(4), "the named region still points at the same face");

    let (document, results) = run(&document, r#"[{"kind":"ungroup-faces","definition":0,"name":"lid"}]"#);
    assert_eq!(results[0]["removed"].as_bool(), Some(true));
    let error = apply(&document, r#"[{"kind":"select-faces","definition":0,"by":{"kind":"group","name":"lid"}}]"#, None)
        .expect_err("the name is gone");
    assert!(error.message.contains("no face group"), "{}", error.message);
}

#[test]
fn a_rim_bevel_keeps_the_crate_closed_and_stays_inside_the_box() {
    let document = boxed();
    let (document, results) = run(&document, r#"[{"kind":"bevel","definition":0,"width":5,"edgesOf":{"kind":"group","name":"+y"}}]"#);
    assert_eq!(results[0]["edges"].as_u64(), Some(4), "the top rim has four edges");
    assert_eq!(results[0]["preview"]["faces"].as_u64(), Some(10), "six faces and four strips");
    assert_eq!(results[0]["preview"]["bounds"]["max"][1].as_f64(), Some(50.0), "a chamfer never grows the box");
    let report: Value = serde_json::from_str(&diagnose(&document, "{}").expect("a diagnosis")).expect("json");
    assert_eq!(report["closed"].as_bool(), Some(true), "{report}");

    let error = apply(
        &document,
        r#"[{"kind":"bevel","definition":0,"width":2,"segments":2,"edgesOf":{"kind":"group","name":"+y"}}]"#,
        None,
    )
    .expect_err("a rounded bevel is not implemented");
    assert!(error.message.contains("rounded bevel"), "{}", error.message);
}

#[test]
fn a_hinge_swing_matches_the_hand_computed_world_point() {
    let document = boxed();
    // D1's hinge: the axis sits at the object origin, the lid's front edge is
    // 200 mm along +Z, and a -90 degree turn about +X lands it at (0, 200, 0).
    let (sin, cos) = std::f32::consts::FRAC_PI_4.sin_cos();
    let (document, placed) = run(
        &document,
        &format!(
            r#"[{{"kind":"place","name":"flat","definition":0}},{{"kind":"place","name":"lid","definition":0,"transform":{{"rotation":[{},0,0,{}]}}}}]"#,
            -sin, cos
        ),
    );
    let flat = placed[0]["object"].as_u64().expect("the first placement answers its object") as u32;
    let lid = placed[1]["object"].as_u64().expect("the second placement answers its object") as u32;
    assert_eq!((flat, lid), (0, 1), "the box added no object, so the placements take the first two ids");
    let (_, results) = run(&document, &format!(r#"[{{"kind":"world-point","object":{lid},"point":[0,0,200]}}]"#));
    let point = &results[0]["point"];
    assert!(near(&point[0], 0.0, 1e-3), "{point}");
    assert!(near(&point[1], 200.0, 1e-3), "the front edge swings up: {point}");
    assert!(near(&point[2], 0.0, 1e-3), "{point}");
    // A hinge is a placement, not a definition edit: the flat copy under it stays put.
    let (_, still) = run(&document, &format!(r#"[{{"kind":"world-point","object":{flat},"point":[0,0,200]}}]"#));
    let origin = &still[0]["point"];
    assert!(near(&origin[1], 0.0, 1e-3) && near(&origin[2], 200.0, 1e-3), "the unrotated placement does not move: {origin}");
    let error = apply(&document, r#"[{"kind":"world-point","object":9,"point":[0,0,200]}]"#, None)
        .expect_err("an object that does not exist is refused");
    assert!(error.message.contains("no object 9"), "{}", error.message);
}

#[test]
fn a_refused_command_names_the_command_index() {
    let document = boxed();
    let error = apply(&document, r#"[{"kind":"extrude","definition":0,"point":[0,900,0],"distance":5}]"#, None).expect_err("no such face");
    assert_eq!(error.code(), "invalid_input");
    assert!(error.message.contains("900"), "{}", error.message);
    assert!(error.context().iter().any(|(key, _)| *key == "command"), "{:?}", error.context());
}

#[test]
fn an_edit_based_on_an_old_revision_is_refused_whole() {
    let document = boxed();
    let revision = serde_json::from_str::<Value>(&document).expect("json")["revision"].as_u64().expect("revision");
    assert_eq!(revision, 1, "the box batch already moved the revision");
    let error = apply(&document, r#"[{"kind":"add-boxy","name":"lid","size":[10,10,10]}]"#, Some(0)).expect_err("stale base");
    assert_eq!(error.code(), "stale_revision");
    assert!(error.message.contains("revision 1"), "the message names the current revision: {}", error.message);

    let accepted: Value =
        serde_json::from_str(&apply(&document, r#"[{"kind":"add-boxy","name":"lid","size":[10,10,10]}]"#, Some(1)).expect("current base"))
            .expect("json");
    assert_eq!(accepted["revision"].as_u64(), Some(2), "an accepted batch moves the revision once");
    assert_eq!(accepted["document"]["revision"].as_u64(), Some(2), "the document carries the revision it was saved at");
    assert_eq!(counts(&accepted["document"].to_string())["definitions"].as_u64(), Some(2));
}
