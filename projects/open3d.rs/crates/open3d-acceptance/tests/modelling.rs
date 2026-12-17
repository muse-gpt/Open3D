//! The first modelling chain, measured rather than asserted by the product.
//!
//! A crate is created once, placed twice, edited once and then exported; every
//! number below is the millimetre the contract promises. The protocol is the
//! same one the Node surface forwards, so a green run here means the emitted
//! addon performs the same edit, not a parallel implementation of it.

use open3d::command::{
    BoneSegment, Command, FieldBasis, FieldMask, GaussianField, JointRecord, JointRole, ProfileRow, Symmetry,
};
use open3d::doc::{
    CheckOptions, DiagnoseOptions, ExportObjRequest, Trs, apply, apply_commands, check_typed, diagnose_typed, evaluate, export_glb,
    export_obj_typed, new_document, render, stamp_typed, summary, vertices_typed,
};
use open3d::review::{RenderClip, RenderPose};
use open3d::skeletal_animation::SkeletonDeclaration;
use media_mesh::AnchorSpec;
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
    let report = diagnose_typed(&document, &DiagnoseOptions::default()).expect("a diagnosis");
    assert!(report.closed, "{report:?}");
    let mesh = &report.meshes[0];
    assert!((mesh.surface_area - 60_000.0).abs() < 0.5, "six 100 mm faces: {mesh:?}");
    // The sign is the contract: a positive volume means the winding is outward,
    // and one `f32` unit of a million is 1/16 mm³.
    assert!((mesh.signed_volume - 1_000_000.0).abs() < 1.0, "positive winding is outward: {mesh:?}");
    assert!(mesh.boundary_edges.is_empty());
}

#[test]
fn obj_export_writes_millimetres_with_stable_vertex_order() {
    let document = boxed();
    let request = ExportObjRequest { definition: Some(0), name: Some("crate".to_owned()), ..ExportObjRequest::default() };
    let obj = export_obj_typed(&document, &request).expect("an export");
    assert!(obj.starts_with("o crate\n"), "{obj}");
    assert_eq!(obj.lines().filter(|line| line.starts_with("v ")).count(), 8);
    assert_eq!(obj.lines().filter(|line| line.starts_with("f ")).count(), 6);
    assert!(obj.contains("v -50.000000"), "the numbers are millimetres: {obj}");

    // Re-running the same export must produce the same bytes.
    assert_eq!(obj, export_obj_typed(&document, &request).expect("an export"));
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
    let obj = export_obj_typed(&document, &ExportObjRequest::default()).expect("an export");
    assert_eq!(obj.lines().filter(|line| line.starts_with("v ")).count(), 16);
    assert!(obj.contains("v 350.000000"), "the far placement is baked in: {obj}");
}

#[test]
fn a_material_slot_reaches_the_export_as_a_usemtl_group() {
    let document = boxed();
    let (document, results) = run(&document, r##"[{"kind":"add-material","name":"brass","color":"#cc9933"}]"##);
    assert_eq!(results[0]["slot"].as_u64(), Some(1), "the neutral slot keeps index zero");
    let (document, _) = run(&document, r#"[{"kind":"assign-material","definition":0,"point":[0,50,0],"slot":1}]"#);
    let obj = export_obj_typed(&document, &ExportObjRequest { definition: Some(0), ..ExportObjRequest::default() })
        .expect("an export");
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
    let stamped: Value = serde_json::from_str(&stamp_typed(&document, 5).expect("a newer revision")).expect("json");
    assert_eq!(stamped["revision"].as_u64(), Some(5));
    assert_eq!(stamped["definitions"].as_array().map(Vec::len), Some(1), "the body is untouched");
    let error = stamp_typed(&document, 0).expect_err("a revision never moves backwards");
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
    let report = diagnose_typed(&document, &DiagnoseOptions::default()).expect("a diagnosis");
    assert!(report.closed, "{report:?}");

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

/// A rigged crate (object 0) with a shape key plus an unskinned prop (object 1)
/// and one clip that moves every channel.
fn staged_document() -> String {
    let document = boxed();
    let (document, _) = run(
        &document,
        r#"[
            {"kind":"place","name":"part","definition":0},
            {"kind":"add-boxy","name":"prop","size":[20,20,20]},
            {"kind":"place","name":"prop","definition":1,"transform":{"translation":[300,0,0]}},
            {"kind":"skeleton-set","joints":[{"name":"root","head":[0,0,0],"tail":[0,100,0],"up":[0,0,1]}]},
            {"kind":"set-weights","definition":0,"weights":[
                {"vertex":0,"influences":[{"joint":0,"weight":1}]},
                {"vertex":1,"influences":[{"joint":0,"weight":1}]},
                {"vertex":2,"influences":[{"joint":0,"weight":1}]},
                {"vertex":3,"influences":[{"joint":0,"weight":1}]},
                {"vertex":4,"influences":[{"joint":0,"weight":1}]},
                {"vertex":5,"influences":[{"joint":0,"weight":1}]},
                {"vertex":6,"influences":[{"joint":0,"weight":1}]},
                {"vertex":7,"influences":[{"joint":0,"weight":1}]}
            ]},
            {"kind":"morph-add","definition":0,"morph":{"name":"lift","weight":0,"offsets":[
                {"vertex":4,"offset":[0,10,0]},{"vertex":5,"offset":[0,10,0]},
                {"vertex":6,"offset":[0,10,0]},{"vertex":7,"offset":[0,10,0]}
            ]}},
            {"kind":"clip-add","clip":{
                "name":"mix","length":8,"loopMode":"once","window":{"start":10,"len":8,"loopMode":"once"},
                "tracks":[{"joint":"root","keys":[
                    {"at":0,"axis":[0,0,1],"degrees":0},{"at":8,"axis":[0,0,1],"degrees":90}
                ]}],
                "translations":[{"joint":"root","keys":[
                    {"at":0,"offset":[0,0,0]},{"at":8,"offset":[0,0,80]}
                ]}],
                "objects":[{"object":"prop","keys":[
                    {"at":0,"offset":[0,0,0]},{"at":8,"offset":[20,0,0]}
                ]}],
                "morphs":[{"definition":0,"morph":"lift","keys":[
                    {"at":0,"weight":0},{"at":8,"weight":1}
                ]}]
            }}
        ]"#,
    );
    document
}

#[test]
fn a_stored_clip_evaluates_rotation_translation_morph_and_placement() {
    let document = staged_document();
    let revision = serde_json::from_str::<Value>(&document).expect("json")["revision"].as_u64().expect("revision");
    let report: Value =
        serde_json::from_str(&evaluate(&document, r#"{"clip":{"name":"mix","frame":14},"fps":24}"#).expect("an evaluation")).expect("json");
    assert_eq!(report["revision"].as_u64(), Some(revision), "an evaluation never edits the document");
    assert_eq!(report["frame"].as_f64(), Some(14.0));
    assert_eq!(report["fps"].as_f64(), Some(24.0));
    assert!(near(&report["timeSeconds"], 14.0 / 24.0, 1e-5));
    let joint = &report["joints"][0];
    assert_eq!(joint["name"].as_str(), Some("root"));
    // Window frame 14 is local frame 4: 45 degrees, 40 mm up, half morph, 10 mm slide.
    assert!(near(&joint["rotation"][2], (std::f32::consts::FRAC_PI_8).sin() as f64, 1e-5), "{joint}");
    assert!(near(&joint["rotation"][3], (std::f32::consts::FRAC_PI_8).cos() as f64, 1e-5));
    assert!(near(&joint["translation"][2], 40.0, 1e-4), "{joint}");
    assert!(near(&joint["head"][2], 40.0, 1e-4), "the translation lifts the joint: {joint}");
    assert!(near(&joint["tail"][0], -70.710_68, 1e-3) && near(&joint["tail"][1], 70.710_68, 1e-3), "{joint}");
    let morph = &report["morphs"][0];
    assert_eq!(morph["definition"].as_u64(), Some(0));
    assert_eq!(morph["morph"].as_str(), Some("lift"));
    assert!(near(&morph["weight"], 0.5, 1e-5), "{morph}");
    let prop = report["objects"].as_array().expect("objects").iter().find(|entry| entry["name"] == "prop").expect("prop");
    assert_eq!(prop["id"].as_u64(), Some(1));
    assert_eq!(prop["sourceDefinition"].as_u64(), Some(1));
    assert!(near(&prop["offset"][0], 10.0, 1e-5), "{prop}");
    assert!(near(&prop["transform"][12], 310.0, 1e-4), "placement transform carries the offset: {prop}");
    let part = report["objects"].as_array().expect("objects").iter().find(|entry| entry["name"] == "part").expect("part");
    assert_eq!(part["id"].as_u64(), Some(0));
    let corner = part["vertices"].as_array().expect("vertices").iter().find(|vertex| vertex["id"] == 0).expect("vertex 0");
    // Local (-50,-50,-50), turned 45 degrees about +Z, lifted 40 mm.
    assert!(near(&corner["position"][0], 0.0, 1e-3), "{corner}");
    assert!(near(&corner["position"][1], -70.710_68, 1e-3), "{corner}");
    assert!(near(&corner["position"][2], -10.0, 1e-3), "{corner}");
    // A rest evaluation answers the same joints at rest and no morph override.
    let rest: Value = serde_json::from_str(&evaluate(&document, "{}").expect("a rest evaluation")).expect("json");
    assert_eq!(rest["frame"], Value::Null);
    assert_eq!(rest["joints"].as_array().map(Vec::len), Some(1));
    assert_eq!(rest["joints"][0]["translation"], serde_json::json!([0.0, 0.0, 0.0]));
    assert!(near(&rest["morphs"][0]["weight"], 0.0, 1e-6));
    // Errors name the problem instead of clamping or dropping channels.
    let outside = evaluate(&document, r#"{"clip":{"name":"mix","frame":9}}"#).expect_err("before the window");
    assert!(outside.message.contains("outside the window"), "{}", outside.message);
    let both = evaluate(
        &document,
        r#"{"clip":{"name":"mix","frame":14},"pose":{"joints":[],"rotations":[]}}"#,
    )
    .expect_err("a pose and a clip are exclusive");
    assert!(both.message.contains("not both"), "{}", both.message);
}

#[test]
fn a_clip_render_applies_every_channel_and_matches_the_pose_entry() {
    let document = staged_document();
    let camera = serde_json::json!({
        "eye": [0, 0, 5000],
        "target": [0, 0, 0],
        "projection": { "kind": "orthographic", "verticalSize": 1000 }
    });
    let rest: Value = serde_json::from_str(
        &render(&document, &serde_json::json!({ "camera": camera, "width": 48, "height": 48, "passes": ["clay"] }).to_string())
            .expect("a rest render"),
    )
    .expect("json");
    let posed: Value = serde_json::from_str(
        &render(
            &document,
            &serde_json::json!({
                "camera": camera, "width": 48, "height": 48, "passes": ["clay"],
                "clip": { "name": "mix", "frame": 14 }
            })
            .to_string(),
        )
        .expect("a clip render"),
    )
    .expect("json");
    assert_eq!(posed["revision"].as_u64(), rest["revision"].as_u64(), "a picture never edits the document");
    assert!(posed["coveredPixels"].as_u64().unwrap_or(0) > 0);
    assert_ne!(posed["images"]["clay"], rest["images"]["clay"], "every channel reaches the picture");
    // A rotation-only stored clip and the explicit pose entry reach one picture.
    let (rotated, _) = run(
        &document,
        r#"[{"kind":"clip-add","clip":{"name":"wave","length":4,"loopMode":"once",
            "window":{"start":10,"len":4,"loopMode":"once"},
            "tracks":[{"joint":"root","keys":[
                {"at":0,"axis":[0,0,1],"degrees":0},{"at":4,"axis":[0,0,1],"degrees":90}]}]}}]"#,
    );
    let by_clip: Value = serde_json::from_str(
        &render(
            &rotated,
            &serde_json::json!({
                "camera": camera, "width": 48, "height": 48, "passes": ["clay"],
                "clip": { "name": "wave", "frame": 12 }
            })
            .to_string(),
        )
        .expect("a clip render"),
    )
    .expect("json");
    let by_pose: Value = serde_json::from_str(
        &render(
            &rotated,
            &serde_json::json!({
                "camera": camera, "width": 48, "height": 48, "passes": ["clay"],
                "pose": {
                    "joints": [{"name":"root","head":[0,0,0],"tail":[0,100,0],"up":[0,0,1]}],
                    "rotations": [{"joint":"root","axis":[0,0,1],"degrees":45}]
                }
            })
            .to_string(),
        )
        .expect("a pose render"),
    )
    .expect("json");
    assert_eq!(by_clip["images"]["clay"], by_pose["images"]["clay"], "clip and pose share one evaluation");
}

#[test]
fn a_posed_view_keeps_material_slots_textures_and_object_ids() {
    let document = staged_document();
    let (document, _) = run(
        &document,
        r##"[
            {"kind":"add-material","name":"ember","color":"#c04040"},
            {"kind":"assign-material","definition":1,"by":{"kind":"bounds","min":[-1e6,-1e6,-1e6],"max":[1e6,1e6,1e6]},"slot":1},
            {"kind":"texture-add","name":"clay","data":"iVBORw0KGgoAAAANSUhEUgAAAAMAAAADCAYAAABWKLW/AAAAFklEQVR42mP8z8BQz0AEYBxVSF+FABJADveWkH6oAAAAAElFTkSuQmCC"},
            {"kind":"texture-assign","slot":1,"texture":0}
        ]"##,
    );
    let parsed = media_mesh::MeshDocument::from_json(&document).expect("a neutral document");
    let state = parsed.evaluate_clip("mix", 14.0).expect("a state");
    let view = parsed.evaluated_view(&state).expect("a posed view");
    assert_eq!(view.objects().len(), parsed.objects().iter().filter(|object| object.visible).count());
    let part = view.objects().iter().find(|object| object.name == "part").expect("part");
    let prop = view.objects().iter().find(|object| object.name == "prop").expect("prop");
    assert_eq!((part.id.0, prop.id.0), (0, 1), "object ids survive evaluation");
    assert_eq!(part.transform, geometry::Affine3::IDENTITY, "posed geometry is world-baked");
    assert_eq!(view.materials(), parsed.materials(), "every material slot and its texture index survives");
    assert_eq!(view.textures(), parsed.textures(), "embedded bytes survive");
    assert_eq!(view.materials()[1].texture, Some(0), "the assigned map is still on slot one");
    // The neutral viewport reads the original ids and material slots through the
    // posed view: the prop moved 10 mm yet still picks as object 1 on slot 1.
    let camera = media_viewport::Camera::orthographic([300.0, 0.0, 5000.0], [300.0, 0.0, 0.0], [0.0, 1.0, 0.0], 200.0).expect("a camera");
    let picture = media_viewport::render_document_with(&view, &camera, 64, 64, None).expect("a render");
    assert!(picture.covered > 0, "the prop is in frame");
    assert!(picture.object_ids.iter().any(|id| *id == 1), "picked pixels name the original object id");
    assert!(picture.object_ids.iter().all(|id| *id != 0), "the crate turned and slid out of this tight frame");
    assert!(picture.materials.iter().any(|slot| *slot == 1), "drawn pixels keep the original material slot");
}

#[test]
fn a_health_check_reports_rest_error_strain_and_anchor_slide() {
    let document = staged_document();
    let corner = AnchorSpec { name: "corner".into(), object: "part".into(), vertex: 0 };
    let rest = check_typed(&document, &CheckOptions { anchors: vec![corner.clone()], ..CheckOptions::default() })
        .expect("a rest check");
    assert!(rest.ok, "rest findings: {:?}", rest.findings);
    assert!(rest.rest.max_error_mm.abs() < 1e-3, "rest restores the placed cage: {:?}", rest.rest);
    assert_eq!(rest.rest.objects, 2);
    assert!(rest.weights.valid);
    assert_eq!(rest.weights.bound_vertices, 8);
    assert_eq!(rest.morphs.len(), 1);
    assert!((rest.strain.max_stretch - 1.0).abs() < 1e-5, "rest has no strain");
    assert_eq!(rest.strain.flipped_faces, 0);
    assert!(rest.anchors[0].displacement_mm.abs() < 1e-4, "the rest anchor does not move");
    // Window frame 14 is local frame 4: the root turns 45 degrees, lifts 40 mm
    // and the shape key opens halfway, so the anchor slides and edges stretch.
    let posed = check_typed(
        &document,
        &CheckOptions {
            clip: Some(RenderClip { name: "mix".into(), frame: 14.0 }),
            anchors: vec![corner],
            ..CheckOptions::default()
        },
    )
    .expect("a posed check");
    assert!(posed.ok, "a 45 degree free joint passes: {:?}", posed.findings);
    assert!(posed.anchors[0].displacement_mm > 10.0, "anchor slide: {:?}", posed.anchors[0]);
    assert!(posed.strain.max_stretch > 1.0, "the morph strains edges: {:?}", posed.strain);
    assert_eq!(posed.strain.degenerate_faces, 0);
    assert_eq!(posed.revision, rest.revision);
    assert!(check_typed(
        &document,
        &CheckOptions {
            anchors: vec![AnchorSpec { name: "x".into(), object: "ghost".into(), vertex: 0 }],
            ..CheckOptions::default()
        }
    )
    .is_err());
    assert!(check_typed(
        &document,
        &CheckOptions {
            clip: Some(RenderClip { name: "mix".into(), frame: 14.0 }),
            pose: Some(RenderPose {
                skeleton: SkeletonDeclaration { joints: vec![], rotations: vec![], translations: vec![] },
                clamp: true,
            }),
            ..CheckOptions::default()
        }
    )
    .is_err());
}

#[test]
fn a_placement_material_override_survives_summary_render_and_glb() {
    let document = boxed();
    let (document, _) = run(
        &document,
        r##"[
            {"kind":"place","name":"crate-a","definition":0},
            {"kind":"place","name":"crate-b","definition":0,"transform":{"translation":[300,0,0]}},
            {"kind":"add-material","name":"ember","color":"#ff0000"}
        ]"##,
    );
    let (overridden, results) = run(&document, r#"[{"kind":"override-material","object":1,"slot":0,"material":1}]"#);
    assert_eq!(results[0]["material"].as_u64(), Some(1));
    let summary_json: Value = serde_json::from_str(&summary(&overridden).expect("summary")).expect("json");
    assert_eq!(summary_json["objects"][0]["materialOverrides"], serde_json::json!([]));
    assert_eq!(summary_json["objects"][1]["materialOverrides"], serde_json::json!([{"slot":0,"material":1}]));
    let camera = serde_json::json!({
        "eye": [150, 0, 5000], "target": [150, 0, 0],
        "projection": { "kind": "orthographic", "verticalSize": 200 }
    });
    let with_override: Value = serde_json::from_str(
        &render(&overridden, &serde_json::json!({ "camera": camera, "width": 128, "height": 64, "passes": ["material"] }).to_string())
            .expect("a render"),
    )
    .expect("json");
    let cleared = apply(&overridden, r#"[{"kind":"override-material","object":1,"slot":0}]"#, None).expect("clear");
    let cleared: Value = serde_json::from_str(&cleared).expect("json");
    let without: Value = serde_json::from_str(
        &render(&cleared["document"].to_string(), &serde_json::json!({ "camera": camera, "width": 128, "height": 64, "passes": ["material"] }).to_string())
            .expect("a render"),
    )
    .expect("json");
    assert_ne!(with_override["images"]["material"], without["images"]["material"], "the override paints only one placement");
    let glb: Value = serde_json::from_str(&export_glb(&overridden, "{}").expect("a glb")).expect("json");
    let bytes = media_mesh::base64::decode(glb["glb"].as_str().expect("payload")).expect("decode");
    let json_len = u32::from_le_bytes(bytes[12..16].try_into().expect("length")) as usize;
    let header: Value = serde_json::from_slice(&bytes[20..20 + json_len]).expect("json chunk");
    assert_eq!(header["meshes"].as_array().map(Vec::len), Some(2), "the override gets a material variant mesh");
    let error = apply(&overridden, r#"[{"kind":"override-material","object":1,"slot":0,"material":9}]"#, None).expect_err("no such slot");
    assert!(error.message.contains("material slot 9"), "{}", error.message);
}

#[test]
fn typed_commands_run_the_same_batch_without_wire_text() {
    let document = new_document().expect("an empty document");
    let typed = apply_commands(
        &document,
        &[
            Command::AddBoxy { name: "crate".into(), size: [100.0, 100.0, 100.0] },
            Command::Place { name: "crate-a".into(), definition: 0, transform: Trs::default() },
        ],
        None,
    )
    .expect("a typed batch");
    let wire: Value = serde_json::from_str(&apply(&document, r#"[{"kind":"add-boxy","name":"crate","size":[100,100,100]},{"kind":"place","name":"crate-a","definition":0}]"#, None).expect("a wire batch")).expect("json");
    let wire_document = wire["document"].to_string();
    assert_eq!(typed.revision, wire["revision"].as_u64().map(|value| value as u32).unwrap_or(0));
    assert_eq!(typed.results, wire["results"].as_array().cloned().unwrap_or_default());
    let typed_summary: Value = serde_json::from_str(&summary(&typed.document).expect("typed summary")).expect("json");
    let wire_summary: Value = serde_json::from_str(&summary(&wire_document).expect("wire summary")).expect("json");
    assert_eq!(typed_summary, wire_summary, "typed and wire batches produce the same document");
}

#[test]
fn smoothing_a_fan_pulls_the_centre_towards_its_neighbors() {
    let document = new_document().expect("an empty document");
    let (document, results) = run(
        &document,
        r#"[
            {"kind":"add-mesh","name":"fan","positions":[[0,10,0],[-10,0,-10],[10,0,-10],[10,0,10],[-10,0,10]],"faces":[[0,1,2],[0,2,3],[0,3,4],[0,4,1]]},
            {"kind":"smooth-vertices","definition":0,"vertices":[0],"strength":0.5,"iterations":2}
        ]"#,
    );
    assert_eq!(results[1]["smoothed"].as_u64(), Some(1));
    assert_eq!(results[1]["iterations"].as_u64(), Some(2));
    let answered = vertices_typed(&document, 0).expect("vertices");
    let positions = &answered.vertices;
    assert_eq!(positions[0].id, 0);
    assert!((positions[0].position[1] - 2.5).abs() < 1e-4, "10 -> 5 -> 2.5");
    assert_eq!(positions[1].position, [-10.0, 0.0, -10.0], "other vertices stay put");
    let error = apply(&document, r#"[{"kind":"smooth-vertices","definition":0,"vertices":[0],"strength":2.0}]"#, None)
        .expect_err("strength above one is refused");
    assert!(error.message.contains("outside [0, 1]"), "{}", error.message);
    let error = apply(&document, r#"[{"kind":"smooth-vertices","definition":0,"vertices":[99]}]"#, None)
        .expect_err("a missing vertex is refused");
    assert!(error.message.contains("does not exist"), "{}", error.message);
}

#[test]
fn a_gaussian_shape_field_uses_the_standard_kernel_and_masks() {
    let document = new_document().expect("an empty document");
    let add = Command::AddMesh {
        name: "sample".into(),
        positions: vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0], [100.0, 0.0, 0.0]],
        faces: vec![vec![0, 1, 2]],
    };
    let field = GaussianField {
        center: [0.0, 0.0, 0.0],
        sigma: [10.0, 10.0, 10.0],
        displacement: [0.0, 0.0, 10.0],
        mask: FieldMask::All,
        basis: FieldBasis::Rest,
        threshold: 0.01,
        symmetry: Symmetry::None,
    };
    let result =
        apply_commands(&document, &[add, Command::SculptField { definition: 0, fields: vec![field.clone()] }], None).expect("a field");
    assert_eq!(result.results[1]["affected"].as_u64(), Some(3));
    assert_eq!(result.results[1]["layers"][0]["affected"].as_u64(), Some(3));
    let answered = vertices_typed(&result.document, 0).expect("vertices");
    let positions = &answered.vertices;
    assert!((positions[0].position[2] - 10.0).abs() < 1e-4, "centre peak is one");
    let expected = 10.0 * (-0.5f32).exp();
    assert!((positions[1].position[2] - expected).abs() < 1e-4, "one sigma half decay");

    let masked = GaussianField {
        mask: FieldMask::Bounds { min: Some([5.0, -1.0, -1.0]), max: None },
        ..field.clone()
    };
    let masked = apply_commands(&result.document, &[Command::SculptField { definition: 0, fields: vec![masked] }], None)
        .expect("a masked field");
    assert_eq!(masked.results[0]["affected"].as_u64(), Some(1), "only the vertex inside the box moves");

    let morph = apply_commands(
        &result.document,
        &[Command::MorphFieldAdd { definition: 0, name: "lift".into(), weight: None, fields: vec![field.clone()] }],
        None,
    )
    .expect("a morph field");
    assert_eq!(morph.results[0]["index"].as_u64(), Some(0));
    assert_eq!(morph.results[0]["offsets"].as_u64(), Some(3), "threshold drops the far vertex");

    let bad = GaussianField { sigma: [0.0, 10.0, 10.0], ..field };
    let error = apply_commands(&result.document, &[Command::SculptField { definition: 0, fields: vec![bad] }], None)
        .expect_err("zero sigma is refused");
    assert!(error.message.contains("sigma.x"), "{}", error.message);
}

#[test]
fn a_rotation_morph_bakes_a_rigid_turn_into_a_shape_key() {
    let document = new_document().expect("an empty document");
    let add = Command::AddMesh {
        name: "lid".into(),
        positions: vec![[10.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 10.0, 0.0]],
        faces: vec![vec![0, 1, 2]],
    };
    let result = apply_commands(
        &document,
        &[
            add,
            Command::MorphRotateAdd {
                definition: 0,
                name: "blink".into(),
                pivot: [0.0, 0.0, 0.0],
                axis: [0.0, 0.0, 1.0],
                degrees: 90.0,
                weight: None,
                mask: None,
            },
        ],
        None,
    )
    .expect("a rotation morph");
    assert_eq!(result.results[1]["index"].as_u64(), Some(0));
    assert_eq!(result.results[1]["offsets"].as_u64(), Some(2), "the pivot vertex stays put");
    assert_eq!(result.results[1]["preview"]["morphs"].as_u64(), Some(1));
    let error = apply_commands(
        &result.document,
        &[Command::MorphRotateAdd {
            definition: 0,
            name: "bad".into(),
            pivot: [0.0, 0.0, 0.0],
            axis: [0.0, 0.0, 0.0],
            degrees: 90.0,
            weight: None,
            mask: None,
        }],
        None,
    )
    .expect_err("a zero axis is refused");
    assert!(error.message.contains("axis"), "{}", error.message);
}

#[test]
fn procedural_commands_build_closed_tubes_strands_and_ellipsoids() {
    let document = new_document().expect("an empty document");
    let result = apply_commands(
        &document,
        &[
            Command::AddTube {
                name: "horn".into(),
                points: vec![[0.0, 0.0, 0.0], [0.0, 20.0, 0.0]],
                radii: vec![2.0, 1.0],
                sides: None,
                aspect: None,
                up: None,
                cap_start: None,
                cap_end: None,
            },
            Command::AddEllipsoid {
                name: "eye".into(),
                center: [0.0, 0.0, 0.0],
                radii: [4.0, 5.0, 6.0],
                rows: None,
                columns: None,
            },
            Command::AddStrand {
                name: "lock".into(),
                p0: [0.0, 0.0, 0.0],
                p1: [0.0, 10.0, 0.0],
                p2: [10.0, 10.0, 0.0],
                p3: [10.0, 0.0, 0.0],
                steps: 6,
                width: 2.0,
                thickness: 1.0,
                taper_start: None,
                taper_end: None,
                up: None,
            },
            Command::AddBezierTube {
                name: "horn2".into(),
                p0: [0.0, 0.0, 0.0],
                p1: [0.0, 5.0, 0.0],
                p2: [5.0, 5.0, 0.0],
                p3: [5.0, 0.0, 0.0],
                steps: 4,
                radii: vec![1.0; 5],
                sides: None,
                aspect: None,
                up: None,
                cap_start: None,
                cap_end: None,
            },
        ],
        None,
    )
    .expect("procedural commands");
    assert_eq!(result.results[0]["preview"]["vertices"].as_u64(), Some(18), "two octagons and two cap centres");
    assert_eq!(result.results[1]["preview"]["vertices"].as_u64(), Some(146), "nine rings of sixteen and two poles");
    assert_eq!(result.results[2]["preview"]["vertices"].as_u64(), Some(58));
    assert_eq!(result.results[2]["preview"]["faces"].as_u64(), Some(64), "six bands of eight and two caps");
    let samples = result.results[3]["samples"].as_array().expect("centreline samples");
    assert_eq!(samples.len(), 5);
    assert_eq!(samples[0], serde_json::json!([0.0, 0.0, 0.0]));
    assert!((samples[2][0].as_f64().expect("x") - 2.5).abs() < 1e-4, "{samples:?}");
    assert!((samples[2][1].as_f64().expect("y") - 3.75).abs() < 1e-4, "{samples:?}");

    let error = apply_commands(
        &document,
        &[Command::AddEllipsoid { name: "bad".into(), center: [0.0; 3], radii: [1.0, 0.0, 1.0], rows: None, columns: None }],
        None,
    )
    .expect_err("zero radius is refused");
    assert!(error.message.contains("radii"), "{}", error.message);
    let error = apply_commands(
        &document,
        &[Command::AddTube {
            name: "bad".into(),
            points: vec![[0.0, 0.0, 0.0], [0.0, 10.0, 0.0]],
            radii: vec![1.0],
            sides: None,
            aspect: None,
            up: None,
            cap_start: None,
            cap_end: None,
        }],
        None,
    )
    .expect_err("radii count must match points");
    assert!(error.message.contains("half widths"), "{}", error.message);
    let error = apply_commands(
        &document,
        &[Command::AddStrand {
            name: "bad".into(),
            p0: [0.0, 0.0, 0.0],
            p1: [0.0, 1.0, 0.0],
            p2: [1.0, 1.0, 0.0],
            p3: [1.0, 0.0, 0.0],
            steps: 0,
            width: 1.0,
            thickness: 1.0,
            taper_start: None,
            taper_end: None,
            up: None,
        }],
        None,
    )
    .expect_err("zero steps is refused");
    assert!(error.message.contains("steps"), "{}", error.message);
}

#[test]
fn auto_weights_bind_a_mesh_by_inverse_distance_with_diagnostics() {
    let document = new_document().expect("an empty document");
    let joints = vec![
        JointRecord {
            name: "root".into(),
            parent: None,
            head: [0.0, 0.0, 0.0],
            tail: [0.0, 10.0, 0.0],
            up: [0.0, 0.0, 1.0],
            role: JointRole::Deform,
            hinge: None,
        },
        JointRecord {
            name: "tip".into(),
            parent: Some("root".into()),
            head: [0.0, 10.0, 0.0],
            tail: [0.0, 20.0, 0.0],
            up: [0.0, 0.0, 1.0],
            role: JointRole::Deform,
            hinge: None,
        },
    ];
    let segments = vec![
        BoneSegment { joint: 0, head: [-120.0, 0.0, 0.0], tail: [-80.0, 0.0, 0.0] },
        BoneSegment { joint: 1, head: [80.0, 0.0, 0.0], tail: [120.0, 0.0, 0.0] },
    ];
    let result = apply_commands(
        &document,
        &[
            Command::AddBoxy { name: "blob".into(), size: [100.0, 100.0, 100.0] },
            Command::SkeletonSet { joints },
            Command::AutoWeights {
                definition: 0,
                segments: segments.clone(),
                bias: 5.0,
                power: 2.0,
                max_influences: Some(1),
                threshold: None,
                max_distance: None,
                locked: None,
            },
        ],
        None,
    )
    .expect("auto weights");
    assert_eq!(result.results[2]["bound"].as_u64(), Some(8));
    assert_eq!(result.results[2]["unbound"].as_array().map(Vec::len), Some(0));
    assert_eq!(result.results[2]["locked"].as_u64(), Some(0));
    assert_eq!(result.results[2]["preview"]["skinned"].as_bool(), Some(true));
    assert_eq!(result.results[2]["preview"]["weightedVertices"].as_u64(), Some(8));

    let error = apply_commands(
        &result.document,
        &[Command::AutoWeights {
            definition: 0,
            segments: segments.clone(),
            bias: 5.0,
            power: 2.0,
            max_influences: None,
            threshold: None,
            max_distance: Some(1.0),
            locked: None,
        }],
        None,
    )
    .expect_err("unreachable vertices are reported");
    assert!(error.message.contains("unbound"), "{}", error.message);
    let error = apply_commands(
        &result.document,
        &[Command::AutoWeights {
            definition: 0,
            segments: vec![BoneSegment { joint: 9, head: [0.0, 0.0, 0.0], tail: [0.0, 10.0, 0.0] }],
            bias: 5.0,
            power: 2.0,
            max_influences: None,
            threshold: None,
            max_distance: None,
            locked: None,
        }],
        None,
    )
    .expect_err("a segment outside the skeleton is refused");
    assert!(error.message.contains("joint 9"), "{}", error.message);
}

#[test]
fn a_profile_grid_command_samples_keys_and_caps_ends() {
    let document = new_document().expect("an empty document");
    let angles: Vec<f32> = (0..8).map(|index| std::f32::consts::TAU * index as f32 / 8.0).collect();
    let profile = vec![
        ProfileRow { y: -50.0, rx: 10.0, rz: 12.0, zc: 0.0 },
        ProfileRow { y: 0.0, rx: 20.0, rz: 22.0, zc: -1.0 },
        ProfileRow { y: 50.0, rx: 8.0, rz: 9.0, zc: -2.0 },
    ];
    let result = apply_commands(
        &document,
        &[Command::AddProfileGrid {
            name: "shell".into(),
            profile: profile.clone(),
            rows: Some(5),
            angles: angles.clone(),
            closed_u: Some(true),
            caps: Some(true),
            cap_offset: Some(4.0),
            orient: Some(true),
        }],
        None,
    )
    .expect("a profile grid");
    assert_eq!(result.results[0]["preview"]["vertices"].as_u64(), Some(5 * 8 + 2));
    assert_eq!(result.results[0]["preview"]["faces"].as_u64(), Some(4 * 8 + 2 * 8));

    let error = apply_commands(
        &document,
        &[Command::AddProfileGrid {
            name: "bad".into(),
            profile,
            rows: None,
            angles,
            closed_u: Some(false),
            caps: Some(true),
            cap_offset: None,
            orient: None,
        }],
        None,
    )
    .expect_err("caps need a closed ring");
    assert!(error.message.contains("closed"), "{}", error.message);
}

#[test]
fn a_stored_clip_exports_as_a_valid_glb_animation() {
    let document = staged_document();
    let answer: Value =
        serde_json::from_str(&export_glb(&document, r#"{"clips":["mix"],"fps":24,"generator":"acceptance"}"#).expect("an export"))
            .expect("json");
    let bytes = media_mesh::base64::decode(answer["glb"].as_str().expect("glb text")).expect("base64");
    assert_eq!(&bytes[0..4], b"glTF");
    let json_len = u32::from_le_bytes(bytes[12..16].try_into().expect("length")) as usize;
    let header: Value = serde_json::from_slice(&bytes[20..20 + json_len]).expect("glTF json");
    assert_eq!(header["asset"]["generator"], "acceptance");
    assert_eq!(header["scenes"][0]["nodes"], serde_json::json!([0, 1, 2]), "root joint and two placements");
    let animation = &header["animations"][0];
    assert_eq!(animation["name"], "mix");
    let paths: Vec<&str> =
        animation["channels"].as_array().expect("channels").iter().map(|channel| channel["target"]["path"].as_str().expect("path")).collect();
    assert_eq!(paths, ["rotation", "translation", "translation", "weights"], "one channel per keyed property");
    // Every animation input accessor has single-component bounds and no buffer target.
    for sampler in animation["samplers"].as_array().expect("samplers") {
        let input = &header["accessors"][sampler["input"].as_u64().expect("input") as usize];
        assert_eq!(input["min"].as_array().map(Vec::len), Some(1), "scalar bounds: {input}");
        assert_eq!(input["max"].as_array().map(Vec::len), Some(1), "scalar bounds: {input}");
        let view = &header["bufferViews"][input["bufferView"].as_u64().expect("view") as usize];
        assert_eq!(view.get("target"), None, "animation input carries no buffer target");
    }
}

