//! Modelling acceptance over the neutral core.
//!
//! A crate is created once, placed twice, edited once and then exported; every
//! number below is the millimetre the contract promises. The protocol is the
//! same one the Node surface forwards, so a green run here means the emitted
//! addon performs the same edit, not a parallel implementation of it.

use open3d::clip::{
    ClipDeclaration, LoopMode, MorphTrack, ObjectKey, ObjectTrack, RotationKey, RotationTrack, TimeWindow, TranslationKey,
    TranslationTrack, WeightKey,
};
use open3d::command::{
    AnimationCommand, BezierSpan, BoneSegment, Command, CommandResult, FaceSelection, FieldBasis, FieldMask, GaussianField, JointRecord,
    JointRole, ModelingCommand, ModelingResult, Morph, ProfileRow, Symmetry, TextureUsage, VertexId, VertexOffset, WeightedVertex,
};
use open3d::doc::{
    ApplyResult, CheckOptions, DiagnoseOptions, EvaluateOptions, ExportObjRequest, GlbOptions, MeshSummary, Trs, apply_commands,
    check_typed, diagnose_typed, evaluate_typed, export_glb_typed, export_obj_typed, new_document, stamp_typed, summary_typed,
    vertices_typed,
};
use open3d::review::{Camera, Pass, RenderClip, RenderPose, RenderRequest, RenderResult, ReviewOptions, pass_name};
use open3d::skeletal_animation::{JointDeclaration, RotationDeclaration, SkeletonDeclaration};
use media_mesh::AnchorSpec;
use serde_json::{Value, json};

/// Runs a typed batch and returns its canonical document, results and change set.
fn run(document: &str, commands: &[Command]) -> ApplyResult {
    apply_commands(document, commands, None).expect("the batch applies")
}

fn add_box(name: &str, size: f32) -> Command {
    Command::Modeling(ModelingCommand::AddBoxy { name: name.to_owned(), size: [size; 3] })
}

fn place(name: &str, definition: u32) -> Command {
    Command::Modeling(ModelingCommand::Place { name: name.to_owned(), definition, transform: Trs::default() })
}

fn placed_at(name: &str, definition: u32, translation: [f32; 3]) -> Command {
    Command::Modeling(ModelingCommand::Place {
        name: name.to_owned(),
        definition,
        transform: Trs { translation, ..Trs::default() },
    })
}

fn material(name: &str, color: &str) -> Command {
    Command::Modeling(ModelingCommand::AddMaterial { name: name.to_owned(), color: color.to_owned() })
}

fn boxed() -> String {
    let empty = new_document().expect("an empty document");
    run(&empty, &[add_box("crate", 100.0)]).document
}

fn summary(document: &str) -> open3d::doc::DocumentSummaryResult {
    summary_typed(document).expect("a summary")
}

fn near(value: f32, expected: f32, tolerance: f32) -> bool {
    (value - expected).abs() <= tolerance
}

fn joint(name: &str, parent: Option<&str>, head: [f32; 3], tail: [f32; 3]) -> JointDeclaration {
    JointDeclaration { name: name.to_owned(), parent: parent.map(str::to_owned), head, tail, up: [0.0, 0.0, 1.0], hinge: None }
}

fn joint_record(name: &str, parent: Option<&str>, head: [f32; 3], tail: [f32; 3]) -> JointRecord {
    JointRecord { name: name.to_owned(), parent: parent.map(str::to_owned), head, tail, up: [0.0, 0.0, 1.0], role: JointRole::Deform, hinge: None }
}

fn uniform_weights(document: &str, definition: u32, joint: u32) -> Vec<WeightedVertex> {
    vertices_typed(document, definition)
        .expect("vertices")
        .vertices
        .into_iter()
        .map(|vertex| WeightedVertex {
            vertex: VertexId(vertex.id),
            influences: vec![open3d::command::Influence { joint, weight: 1.0 }],
        })
        .collect()
}

fn preview(result: &CommandResult) -> &MeshSummary {
    let CommandResult::Modeling(result) = result else {
        panic!("result has no preview");
    };
    use ModelingResult::{
        AddBezierTube, AddBoxy, AddEllipsoid, AddEllipsoidPatch, AddEllipsoidShell, AddMesh, AddProfileGrid, AddRuledPatch, AddStrand,
        AddTube, AutoWeights, Bevel, Bridge, ClearUvs,
        ClearWeights, DeleteVertices, Extrude, GroupFaces, Inset, Loft, MarkSeams, Mirror, ModifierAdd, ModifierApply, ModifierRemove,
        ModifierReorder, ModifierUpdate, MorphAdd, MorphFieldAdd, MorphRemove, MorphRotateAdd, MorphWeight, MoveVertices, PaintWeights,
        SculptField, SetUvs, SetWeights, SmoothVertices, Sweep, Unwrap, Weld,
    };
    match result {
        AddBoxy(r) => &r.preview,
        AddMesh(r) => &r.preview,
        Loft(r) => &r.preview,
        Sweep(r) => &r.preview,
        AddTube(r) => &r.preview,
        AddProfileGrid(r) => &r.preview,
        AddEllipsoid(r) => &r.preview,
        AddStrand(r) => &r.preview,
        Bridge(r) => &r.preview,
        ClearUvs(r) => &r.preview,
        Mirror(r) => &r.preview,
        Weld(r) => &r.preview,
        AddBezierTube(r) => &r.preview,
        AddRuledPatch(r) => &r.preview,
        AddEllipsoidPatch(r) => &r.preview,
        AddEllipsoidShell(r) => &r.preview,
        MarkSeams(r) => &r.preview,
        Unwrap(r) => &r.preview,
        SetUvs(r) => &r.preview,
        SetWeights(r) => &r.preview,
        ClearWeights(r) => &r.preview,
        PaintWeights(r) => &r.preview,
        MorphAdd(r) => &r.preview,
        MorphWeight(r) => &r.preview,
        MorphRemove(r) => &r.preview,
        ModifierAdd(r) => &r.preview,
        ModifierRemove(r) => &r.preview,
        ModifierUpdate(r) => &r.preview,
        ModifierReorder(r) => &r.preview,
        ModifierApply(r) => &r.preview,
        Extrude(r) => &r.preview,
        Inset(r) => &r.preview,
        GroupFaces(r) => &r.preview,
        Bevel(r) => &r.preview,
        MoveVertices(r) => &r.preview,
        SmoothVertices(r) => &r.preview,
        DeleteVertices(r) => &r.preview,
        SculptField(r) => &r.preview,
        MorphFieldAdd(r) => &r.preview,
        MorphRotateAdd(r) => &r.preview,
        AutoWeights(r) => &r.preview,
        _ => panic!("result has no preview"),
    }
}

fn pass_bytes(result: &RenderResult, name: &str) -> Vec<u8> {
    result
        .passes
        .iter()
        .find(|pass| pass_name(pass.pass) == name)
        .map_or_else(|| panic!("no {name} pass"), |pass| pass.png.clone())
}

fn glb_header(glb: &[u8]) -> Value {
    assert_eq!(&glb[0..4], b"glTF");
    let json_len = u32::from_le_bytes(glb[12..16].try_into().expect("length")) as usize;
    serde_json::from_slice(&glb[20..20 + json_len]).expect("glTF json")
}

#[test]
fn a_crate_placed_twice_keeps_one_definition_and_two_placements() {
    let document = boxed();
    let applied = run(&document, &[place("crate-a", 0), placed_at("crate-b", 0, [300.0, 0.0, 0.0])]);
    let CommandResult::Modeling(ModelingResult::Place(second)) = &applied.results[1]
    else {
        panic!("place result");
    };
    let bounds = second.world_bounds.expect("world bounds");
    assert_eq!(bounds.min[0], 250.0);
    assert_eq!(bounds.max[0], 350.0);
    let counts = summary(&applied.document).counts;
    assert_eq!(counts.definitions, 1, "both placements draw one definition");
    assert_eq!(counts.objects, 2);
    assert_eq!(counts.vertices, 8, "the eight vertices are authored once");
}

#[test]
fn raising_the_shared_definition_reaches_every_placement() {
    let document = boxed();
    let placed = run(&document, &[place("crate-a", 0), placed_at("crate-b", 0, [300.0, 0.0, 0.0])]);
    // Lift the +Y face by 40 mm: the edit belongs to the definition.
    let applied = run(
        &placed.document,
        &[Command::Modeling(ModelingCommand::Extrude { definition: 0, point: [0.0, 50.0, 0.0], distance: 40.0, tolerance: None })],
    );
    let CommandResult::Modeling(ModelingResult::Extrude(result)) = &applied.results[0]
    else {
        panic!("extrude result");
    };
    assert_eq!(result.preview.bounds.max[1], 90.0);
    let report = summary(&applied.document);
    for object in &report.objects {
        assert_eq!(object.world_bounds.expect("bounds").max[1], 90.0, "{}", object.name);
    }
}

#[test]
fn moving_one_placement_leaves_the_other_alone() {
    let document = boxed();
    let placed = run(&document, &[place("crate-a", 0), placed_at("crate-b", 0, [300.0, 0.0, 0.0])]);
    let before = summary(&placed.document).objects[1].world_bounds;
    let moved = run(
        &placed.document,
        &[Command::Modeling(ModelingCommand::TransformObject {
            object: 0,
            transform: Trs { translation: [0.0, 0.0, 150.0], ..Trs::default() },
        })],
    );
    let CommandResult::Modeling(ModelingResult::TransformObject(result)) = &moved.results[0]
    else {
        panic!("transform result");
    };
    assert_eq!(result.world_bounds.expect("bounds").min[2], 100.0);
    let after = summary(&moved.document);
    assert_eq!(after.objects[1].world_bounds, before, "the untouched placement is bit-identical");
}

#[test]
fn a_hinged_placement_lands_on_hand_computed_bounds() {
    let document = boxed();
    // Hinge along the edge through (0, -50, 50) and swing 90 degrees about +X.
    let applied = run(
        &document,
        &[Command::Modeling(ModelingCommand::Place {
            name: "lid".into(),
            definition: 0,
            transform: Trs {
                translation: [0.0, 0.0, 0.0],
                rotation: [0.707_106_77, 0.0, 0.0, 0.707_106_77],
                scale: [1.0; 3],
                pivot: [0.0, -50.0, 50.0],
            },
        })],
    );
    let CommandResult::Modeling(ModelingResult::Place(result)) = &applied.results[0]
    else {
        panic!("place result");
    };
    let bounds = result.world_bounds.expect("world bounds");
    assert!(near(bounds.min[1], -50.0, 1e-3), "{bounds:?}");
    assert!(near(bounds.max[1], 50.0, 1e-3), "the lid stands upright: {bounds:?}");
    assert!(near(bounds.min[2], 50.0, 1e-3), "it stops on the hinge plane: {bounds:?}");
    assert!(near(bounds.max[2], 150.0, 1e-3), "it rises 100 mm: {bounds:?}");
    assert!(near(bounds.min[0], -50.0, 1e-3), "the hinge keeps its own span: {bounds:?}");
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
    let placed = run(&document, &[place("crate-a", 0), placed_at("crate-b", 0, [300.0, 0.0, 0.0])]);
    let obj = export_obj_typed(&placed.document, &ExportObjRequest::default()).expect("an export");
    assert_eq!(obj.lines().filter(|line| line.starts_with("v ")).count(), 16);
    assert!(obj.contains("v 350.000000"), "the far placement is baked in: {obj}");
}

#[test]
fn a_material_slot_reaches_the_export_as_a_usemtl_group() {
    let document = boxed();
    let added = run(&document, &[material("brass", "#cc9933")]);
    let CommandResult::Modeling(ModelingResult::AddMaterial(slot)) = &added.results[0]
    else {
        panic!("material result");
    };
    assert_eq!(slot.slot, 1, "the neutral slot keeps index zero");
    let assigned = run(
        &added.document,
        &[Command::Modeling(ModelingCommand::AssignMaterial {
            definition: 0,
            point: Some([0.0, 50.0, 0.0]),
            by: None,
            slot: 1,
            tolerance: None,
        })],
    );
    let obj = export_obj_typed(&assigned.document, &ExportObjRequest { definition: Some(0), ..ExportObjRequest::default() })
        .expect("an export");
    assert!(obj.contains("usemtl brass"), "{obj}");
}

#[test]
fn ids_keep_growing_after_a_save_and_reload() {
    let document = boxed();
    let saved: Value = serde_json::from_str(&document).expect("json");
    assert_eq!(saved["schema"].as_str(), Some("open-3d.doc/v0"));
    let reloaded = saved.to_string();
    let applied =
        run(&reloaded, &[Command::Modeling(ModelingCommand::AddBoxy { name: "lid".into(), size: [100.0, 20.0, 100.0] })]);
    let CommandResult::Modeling(ModelingResult::AddBoxy(result)) = &applied.results[0]
    else {
        panic!("boxy result");
    };
    assert_eq!(result.definition, 1, "a re-opened document never reuses an id");
    assert_eq!(summary(&applied.document).counts.objects, 0);
}

#[test]
fn a_restored_document_claims_a_newer_revision_and_keeps_its_body() {
    let document = boxed();
    let stamped: Value = serde_json::from_str(&stamp_typed(&document, 5).expect("a newer revision")).expect("json");
    assert_eq!(stamped["revision"].as_u64(), Some(5));
    assert_eq!(stamped["definitions"].as_array().map(Vec::len), Some(1), "the body is untouched");
    let error = stamp_typed(&document, 0).expect_err("a revision never moves backwards");
    assert_eq!(error.code(), "stale_revision");
    let error = apply_commands(&stamped.to_string(), &[add_box("lid", 10.0)], Some(1)).expect_err("the old base is still stale");
    assert_eq!(error.code(), "stale_revision", "restoring content never revives an old base");
}

#[test]
fn the_box_offers_its_six_sides_and_a_named_region_round_trips() {
    let document = boxed();
    // `+y` is the fifth face the box declares, and the only one facing up.
    let selected = run(
        &document,
        &[Command::Modeling(ModelingCommand::SelectFaces { definition: 0, by: FaceSelection::Group { name: "+y".into() } })],
    );
    let CommandResult::Modeling(ModelingResult::SelectFaces(result)) = &selected.results[0]
    else {
        panic!("selection result");
    };
    assert_eq!(result.faces.first().copied(), Some(4));
    assert_eq!(summary(&selected.document).previews[0].groups.len(), 6, "all six sides are named");

    let grouped = run(
        &selected.document,
        &[Command::Modeling(ModelingCommand::GroupFaces {
            definition: 0,
            name: "lid".into(),
            by: FaceSelection::Ids { ids: vec![4] },
        })],
    );
    let CommandResult::Modeling(ModelingResult::GroupFaces(result)) = &grouped.results[0]
    else {
        panic!("group result");
    };
    assert_eq!(result.name, "lid");
    assert!(result.preview.groups.iter().any(|name| name == "lid"), "the preview lists the new region");

    let by_bounds = run(
        &grouped.document,
        &[Command::Modeling(ModelingCommand::SelectFaces {
            definition: 0,
            by: FaceSelection::Bounds { min: [-60.0, 40.0, -60.0], max: [60.0, 60.0, 60.0] },
        })],
    );
    let CommandResult::Modeling(ModelingResult::SelectFaces(result)) = &by_bounds.results[0]
    else {
        panic!("selection result");
    };
    assert_eq!(result.faces.first().copied(), Some(4), "a box around the top picks the top side");
    let by_name = run(
        &by_bounds.document,
        &[Command::Modeling(ModelingCommand::SelectFaces { definition: 0, by: FaceSelection::Group { name: "lid".into() } })],
    );
    let CommandResult::Modeling(ModelingResult::SelectFaces(result)) = &by_name.results[0]
    else {
        panic!("selection result");
    };
    assert_eq!(result.faces.first().copied(), Some(4), "the named region still points at the same face");

    let ungrouped =
        run(&by_name.document, &[Command::Modeling(ModelingCommand::UngroupFaces { definition: 0, name: "lid".into() })]);
    let CommandResult::Modeling(ModelingResult::UngroupFaces(result)) = &ungrouped.results[0]
    else {
        panic!("ungroup result");
    };
    assert!(result.removed);
    let error = apply_commands(
        &ungrouped.document,
        &[Command::Modeling(ModelingCommand::SelectFaces { definition: 0, by: FaceSelection::Group { name: "lid".into() } })],
        None,
    )
    .expect_err("the name is gone");
    assert!(error.message.contains("no face group"), "{}", error.message);
}

#[test]
fn a_rim_bevel_keeps_the_crate_closed_and_stays_inside_the_box() {
    let document = boxed();
    let applied = run(
        &document,
        &[Command::Modeling(ModelingCommand::Bevel {
            definition: 0,
            width: 5.0,
            segments: 1,
            edges: None,
            edges_of: Some(FaceSelection::Group { name: "+y".into() }),
        })],
    );
    let CommandResult::Modeling(ModelingResult::Bevel(result)) = &applied.results[0]
    else {
        panic!("bevel result");
    };
    assert_eq!(result.edges, 4, "the top rim has four edges");
    assert_eq!(result.preview.faces, 10, "six faces and four strips");
    assert_eq!(result.preview.bounds.max[1], 50.0, "a chamfer never grows the box");
    let report = diagnose_typed(&applied.document, &DiagnoseOptions::default()).expect("a diagnosis");
    assert!(report.closed, "{report:?}");

    let error = apply_commands(
        &applied.document,
        &[Command::Modeling(ModelingCommand::Bevel {
            definition: 0,
            width: 2.0,
            segments: 2,
            edges: None,
            edges_of: Some(FaceSelection::Group { name: "+y".into() }),
        })],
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
    let placed = run(
        &document,
        &[
            place("flat", 0),
            Command::Modeling(ModelingCommand::Place {
                name: "lid".into(),
                definition: 0,
                transform: Trs { rotation: [-sin, 0.0, 0.0, cos], ..Trs::default() },
            }),
        ],
    );
    let CommandResult::Modeling(ModelingResult::Place(flat)) = &placed.results[0]
    else {
        panic!("place result");
    };
    let CommandResult::Modeling(ModelingResult::Place(lid)) = &placed.results[1]
    else {
        panic!("place result");
    };
    assert_eq!((flat.object, lid.object), (0, 1), "the box added no object, so the placements take the first two ids");
    let posed = run(
        &placed.document,
        &[Command::Modeling(ModelingCommand::WorldPoint { object: lid.object, point: [0.0, 0.0, 200.0] })],
    );
    let CommandResult::Modeling(ModelingResult::WorldPoint(point)) = &posed.results[0]
    else {
        panic!("world-point result");
    };
    assert!(near(point.point[0], 0.0, 1e-3), "{:?}", point.point);
    assert!(near(point.point[1], 200.0, 1e-3), "the front edge swings up: {:?}", point.point);
    assert!(near(point.point[2], 0.0, 1e-3), "{:?}", point.point);
    // A hinge is a placement, not a definition edit: the flat copy under it stays put.
    let still = run(
        &placed.document,
        &[Command::Modeling(ModelingCommand::WorldPoint { object: flat.object, point: [0.0, 0.0, 200.0] })],
    );
    let CommandResult::Modeling(ModelingResult::WorldPoint(origin)) = &still.results[0]
    else {
        panic!("world-point result");
    };
    assert!(
        near(origin.point[1], 0.0, 1e-3) && near(origin.point[2], 200.0, 1e-3),
        "the unrotated placement does not move: {:?}",
        origin.point
    );
    let error = apply_commands(
        &placed.document,
        &[Command::Modeling(ModelingCommand::WorldPoint { object: 9, point: [0.0, 0.0, 200.0] })],
        None,
    )
    .expect_err("an object that does not exist is refused");
    assert!(error.message.contains("no object 9"), "{}", error.message);
}

#[test]
fn a_refused_command_names_the_command_index() {
    let document = boxed();
    let error = apply_commands(
        &document,
        &[Command::Modeling(ModelingCommand::Extrude { definition: 0, point: [0.0, 900.0, 0.0], distance: 5.0, tolerance: None })],
        None,
    )
    .expect_err("no such face");
    assert_eq!(error.code(), "invalid_input");
    assert!(error.message.contains("900"), "{}", error.message);
    assert!(error.context().iter().any(|(key, _)| *key == "command"), "{:?}", error.context());
}

#[test]
fn an_edit_based_on_an_old_revision_is_refused_whole() {
    let document = boxed();
    let revision = summary(&document).revision;
    assert_eq!(revision, 1, "the box batch already moved the revision");
    let error = apply_commands(&document, &[add_box("lid", 10.0)], Some(0)).expect_err("stale base");
    assert_eq!(error.code(), "stale_revision");
    assert!(error.message.contains("revision 1"), "the message names the current revision: {}", error.message);

    let accepted = apply_commands(&document, &[add_box("lid", 10.0)], Some(1)).expect("current base");
    assert_eq!(accepted.revision, 2, "an accepted batch moves the revision once");
    assert_eq!(summary(&accepted.document).revision, 2, "the document carries the revision it was saved at");
    assert_eq!(summary(&accepted.document).counts.definitions, 2);
}

/// A rigged crate (object 0) with a shape key plus an unskinned prop (object 1)
/// and one clip that moves every channel.
fn staged_document() -> String {
    let document = boxed();
    let weights = uniform_weights(&document, 0, 0);
    let clip = ClipDeclaration {
        fbx_motion: None,
        vmd_motion: None,
        timed_motion: None,
        binary_expression: false,
        expression_overrides: None,
        material_poses: Vec::new(),
        name: "mix".into(),
        length: 8,
        loop_mode: LoopMode::Once,
        window: Some(TimeWindow::once(10, 8)),
        tracks: vec![RotationTrack {
            joint: "root".into(),
            keys: vec![
                RotationKey { at: 0, axis: [0.0, 0.0, 1.0], degrees: 0.0, ease: Default::default(), curve: None },
                RotationKey { at: 8, axis: [0.0, 0.0, 1.0], degrees: 90.0, ease: Default::default(), curve: None },
            ],
        }],
        translations: vec![TranslationTrack {
            joint: "root".into(),
            keys: vec![
                TranslationKey { at: 0, offset: [0.0, 0.0, 0.0], ease: Default::default(), curve: None },
                TranslationKey { at: 8, offset: [0.0, 0.0, 80.0], ease: Default::default(), curve: None },
            ],
        }],
        objects: vec![ObjectTrack {
            object: "prop".into(),
            keys: vec![
                ObjectKey { at: 0, offset: [0.0, 0.0, 0.0], ease: Default::default(), curve: None },
                ObjectKey { at: 8, offset: [20.0, 0.0, 0.0], ease: Default::default(), curve: None },
            ],
        }],
        morphs: vec![MorphTrack {
            definition: 0,
            morph: "lift".into(),
            keys: vec![
                WeightKey { at: 0, weight: 0.0, ease: Default::default(), curve: None },
                WeightKey { at: 8, weight: 1.0, ease: Default::default(), curve: None },
            ],
        }],
    };
    run(
        &document,
        &[
            place("part", 0),
            Command::Modeling(ModelingCommand::AddBoxy { name: "prop".into(), size: [20.0, 20.0, 20.0] }),
            placed_at("prop", 1, [300.0, 0.0, 0.0]),
            Command::Animation(AnimationCommand::SkeletonSet {
                joints: vec![joint_record("root", None, [0.0, 0.0, 0.0], [0.0, 100.0, 0.0])],
            }),
            Command::Modeling(ModelingCommand::SetWeights { definition: 0, weights }),
            Command::Modeling(ModelingCommand::MorphAdd {
                definition: 0,
                morph: Morph {
                    normal_offsets: Vec::new(),
                    name: "lift".into(),
                    weight: 0.0,
                    offsets: vec![
                        VertexOffset { vertex: VertexId(4), offset: [0.0, 10.0, 0.0] },
                        VertexOffset { vertex: VertexId(5), offset: [0.0, 10.0, 0.0] },
                        VertexOffset { vertex: VertexId(6), offset: [0.0, 10.0, 0.0] },
                        VertexOffset { vertex: VertexId(7), offset: [0.0, 10.0, 0.0] },
                    ],
                },
            }),
            Command::Animation(AnimationCommand::ClipAdd { clip }),
        ],
    )
    .document
}

#[test]
fn a_stored_clip_evaluates_rotation_translation_morph_and_placement() {
    let document = staged_document();
    let revision = summary(&document).revision;
    let report = evaluate_typed(
        &document,
        &EvaluateOptions { pose: None, clip: Some(RenderClip { fps: None, name: "mix".into(), frame: 14.0 }), fps: Some(24.0) },
    )
    .expect("an evaluation");
    assert_eq!(report.revision, revision, "an evaluation never edits the document");
    assert_eq!(report.frame, Some(14.0));
    assert_eq!(report.fps, 24.0);
    assert!(near(report.time_seconds.expect("seconds"), 14.0 / 24.0, 1e-5));
    let joint = &report.joints[0];
    assert_eq!(joint.name, "root");
    // Window frame 14 is local frame 4: 45 degrees, 40 mm up, half morph, 10 mm slide.
    assert!(near(joint.rotation[2], (std::f32::consts::FRAC_PI_8).sin(), 1e-5), "{joint:?}");
    assert!(near(joint.rotation[3], (std::f32::consts::FRAC_PI_8).cos(), 1e-5));
    assert!(near(joint.translation[2], 40.0, 1e-4), "{joint:?}");
    assert!(near(joint.head[2], 40.0, 1e-4), "the translation lifts the joint: {joint:?}");
    assert!(near(joint.tail[0], -70.710_68, 1e-3) && near(joint.tail[1], 70.710_68, 1e-3), "{joint:?}");
    let morph = &report.morphs[0];
    assert_eq!(morph.definition, 0);
    assert_eq!(morph.morph, "lift");
    assert!(near(morph.weight, 0.5, 1e-5), "{morph:?}");
    let prop = report.objects.iter().find(|entry| entry.name == "prop").expect("prop");
    assert_eq!(prop.id, 1);
    assert_eq!(prop.source_definition, 1);
    assert!(near(prop.offset.expect("offset")[0], 10.0, 1e-5), "{prop:?}");
    assert!(near(prop.transform.as_ref().expect("transform")[12], 310.0, 1e-4), "placement transform carries the offset: {prop:?}");
    let part = report.objects.iter().find(|entry| entry.name == "part").expect("part");
    assert_eq!(part.id, 0);
    let corner = part.vertices.as_ref().expect("vertices").iter().find(|vertex| vertex.id == 0).expect("vertex 0");
    // Local (-50,-50,-50), turned 45 degrees about +Z, lifted 40 mm.
    assert!(near(corner.position[0], 0.0, 1e-3), "{corner:?}");
    assert!(near(corner.position[1], -70.710_68, 1e-3), "{corner:?}");
    assert!(near(corner.position[2], -10.0, 1e-3), "{corner:?}");
    // A rest evaluation answers the same joints at rest and no morph override.
    let rest = evaluate_typed(&document, &EvaluateOptions::default()).expect("a rest evaluation");
    assert_eq!(rest.frame, None);
    assert_eq!(rest.joints.len(), 1);
    assert_eq!(rest.joints[0].translation, [0.0, 0.0, 0.0]);
    assert!(near(rest.morphs[0].weight, 0.0, 1e-6));
    // Errors name the problem instead of clamping or dropping channels.
    let outside = evaluate_typed(
        &document,
        &EvaluateOptions { pose: None, clip: Some(RenderClip { fps: None, name: "mix".into(), frame: 9.0 }), fps: None },
    )
    .expect_err("before the window");
    assert!(outside.message.contains("outside the window"), "{}", outside.message);
    let both = evaluate_typed(
        &document,
        &EvaluateOptions {
            pose: Some(RenderPose::new(SkeletonDeclaration { joints: Vec::new(), rotations: Vec::new(), translations: Vec::new() })),
            clip: Some(RenderClip { fps: None, name: "mix".into(), frame: 14.0 }),
            fps: None,
        },
    )
    .expect_err("a pose and a clip are exclusive");
    assert!(both.message.contains("not both"), "{}", both.message);
}

#[test]
fn a_clip_render_applies_every_channel_and_matches_the_pose_entry() {
    let document = staged_document();
    let camera = Camera::orthographic([0.0, 0.0, 5000.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 1000.0).expect("a camera");
    let request = |clip: Option<RenderClip>, pose: Option<RenderPose>| RenderRequest {
        camera,
        width: 48,
        height: 48,
        pose,
        clip,
        options: ReviewOptions { passes: vec![Pass::Clay], ..ReviewOptions::default() },
    };
    let rest = open3d::review::render_typed(&document, &request(None, None)).expect("a rest render");
    let posed = open3d::review::render_typed(&document, &request(Some(RenderClip { fps: None, name: "mix".into(), frame: 14.0 }), None))
        .expect("a clip render");
    assert_eq!(posed.revision, rest.revision, "a picture never edits the document");
    assert!(posed.covered_pixels > 0);
    assert_ne!(pass_bytes(&posed, "clay"), pass_bytes(&rest, "clay"), "every channel reaches the picture");
    // A rotation-only stored clip and the explicit pose entry reach one picture.
    let wave = ClipDeclaration {
        fbx_motion: None,
        vmd_motion: None,
        timed_motion: None,
        binary_expression: false,
        expression_overrides: None,
        material_poses: Vec::new(),
        name: "wave".into(),
        length: 4,
        loop_mode: LoopMode::Once,
        window: Some(TimeWindow::once(10, 4)),
        tracks: vec![RotationTrack {
            joint: "root".into(),
            keys: vec![
                RotationKey { at: 0, axis: [0.0, 0.0, 1.0], degrees: 0.0, ease: Default::default(), curve: None },
                RotationKey { at: 4, axis: [0.0, 0.0, 1.0], degrees: 90.0, ease: Default::default(), curve: None },
            ],
        }],
        translations: Vec::new(),
        objects: Vec::new(),
        morphs: Vec::new(),
    };
    let rotated = run(&document, &[Command::Animation(AnimationCommand::ClipAdd { clip: wave })]).document;
    let by_clip = open3d::review::render_typed(&rotated, &request(Some(RenderClip { fps: None, name: "wave".into(), frame: 12.0 }), None))
        .expect("a clip render");
    let pose = RenderPose::new(SkeletonDeclaration {
        joints: vec![joint("root", None, [0.0, 0.0, 0.0], [0.0, 100.0, 0.0])],
        rotations: vec![RotationDeclaration { joint: "root".into(), axis: [0.0, 0.0, 1.0], degrees: 45.0 }],
        translations: Vec::new(),
    });
    let by_pose = open3d::review::render_typed(&rotated, &request(None, Some(pose))).expect("a pose render");
    assert_eq!(pass_bytes(&by_clip, "clay"), pass_bytes(&by_pose, "clay"), "clip and pose share one evaluation");
}

#[test]
fn a_posed_view_keeps_material_slots_textures_and_object_ids() {
    let document = staged_document();
    let applied = run(
        &document,
        &[
            material("ember", "#c04040"),
            Command::Modeling(ModelingCommand::AssignMaterial {
                definition: 1,
                point: None,
                by: Some(FaceSelection::Bounds { min: [-1e6, -1e6, -1e6], max: [1e6, 1e6, 1e6] }),
                slot: 1,
                tolerance: None,
            }),
            Command::Modeling(ModelingCommand::TextureAdd {
                name: "clay".into(),
                media_type: None,
                data: "iVBORw0KGgoAAAANSUhEUgAAAAMAAAADCAYAAABWKLW/AAAAFklEQVR42mP8z8BQz0AEYBxVSF+FABJADveWkH6oAAAAAElFTkSuQmCC".into(),
            }),
            Command::Modeling(ModelingCommand::TextureAssign { slot: 1, texture: Some(0), usage: TextureUsage::Base }),
        ],
    );
    let parsed = media_mesh::MeshDocument::from_json(&applied.document).expect("a neutral document");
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
            clip: Some(RenderClip { fps: None, name: "mix".into(), frame: 14.0 }),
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
            clip: Some(RenderClip { fps: None, name: "mix".into(), frame: 14.0 }),
            pose: Some(RenderPose::new(SkeletonDeclaration { joints: vec![], rotations: vec![], translations: vec![] })),
            ..CheckOptions::default()
        }
    )
    .is_err());
}

#[test]
fn a_placement_material_override_survives_summary_render_and_glb() {
    let document = boxed();
    let placed = run(
        &document,
        &[place("crate-a", 0), placed_at("crate-b", 0, [300.0, 0.0, 0.0]), material("ember", "#ff0000")],
    )
    .document;
    let overridden = run(
        &placed,
        &[Command::Modeling(ModelingCommand::OverrideMaterial { object: 1, slot: 0, material: Some(1) })],
    );
    let CommandResult::Modeling(ModelingResult::OverrideMaterial(result)) = &overridden.results[0]
    else {
        panic!("override result");
    };
    assert_eq!(result.material, Some(1));
    let report = summary(&overridden.document);
    assert!(report.objects[0].material_overrides.is_empty());
    assert_eq!(report.objects[1].material_overrides.len(), 1);
    assert_eq!((report.objects[1].material_overrides[0].slot, report.objects[1].material_overrides[0].material), (0, 1));
    let camera = Camera::orthographic([150.0, 0.0, 5000.0], [150.0, 0.0, 0.0], [0.0, 1.0, 0.0], 200.0).expect("a camera");
    let request = RenderRequest {
        camera,
        width: 128,
        height: 64,
        pose: None,
        clip: None,
        options: ReviewOptions { passes: vec![Pass::Material], ..ReviewOptions::default() },
    };
    let with_override = open3d::review::render_typed(&overridden.document, &request).expect("a render");
    let cleared =
        run(&overridden.document, &[Command::Modeling(ModelingCommand::OverrideMaterial { object: 1, slot: 0, material: None })]).document;
    let without = open3d::review::render_typed(&cleared, &request).expect("a render");
    assert_ne!(
        pass_bytes(&with_override, "material"),
        pass_bytes(&without, "material"),
        "the override paints only one placement"
    );
    let exported = export_glb_typed(&overridden.document, &GlbOptions::default()).expect("a glb");
    let header = glb_header(&exported.glb);
    assert_eq!(header["meshes"].as_array().map(Vec::len), Some(2), "the override gets a material variant mesh");
    let error = apply_commands(
        &overridden.document,
        &[Command::Modeling(ModelingCommand::OverrideMaterial { object: 1, slot: 0, material: Some(9) })],
        None,
    )
    .expect_err("no such slot");
    assert!(error.message.contains("material slot 9"), "{}", error.message);
}

#[test]
fn typed_commands_run_a_batch_and_keep_the_document_canonical() {
    let document = new_document().expect("an empty document");
    let typed = apply_commands(&document, &[add_box("crate", 100.0), place("crate-a", 0)], None).expect("a typed batch");
    let CommandResult::Modeling(ModelingResult::AddBoxy(boxy)) = &typed.results[0]
    else {
        panic!("boxy result");
    };
    assert_eq!(boxy.definition, 0);
    assert_eq!(boxy.preview.faces, 6, "a box has six faces");
    let CommandResult::Modeling(ModelingResult::Place(placed)) = &typed.results[1]
    else {
        panic!("place result");
    };
    assert_eq!(placed.object, 0);
    let reopened = summary(&typed.document);
    assert_eq!((reopened.counts.definitions, reopened.counts.objects), (1, 1));
    let same = apply_commands(&typed.document, &[], Some(typed.revision)).expect("an empty batch on the same base");
    assert_eq!(same.revision, typed.revision + 1, "an accepted batch moves the revision once");
    assert_eq!(summary(&same.document).counts.definitions, 1);
}

#[test]
fn smoothing_a_fan_pulls_the_centre_towards_its_neighbors() {
    let document = new_document().expect("an empty document");
    let applied = run(
        &document,
        &[
            Command::Modeling(ModelingCommand::AddMesh {
                name: "fan".into(),
                positions: vec![[0.0, 10.0, 0.0], [-10.0, 0.0, -10.0], [10.0, 0.0, -10.0], [10.0, 0.0, 10.0], [-10.0, 0.0, 10.0]],
                faces: vec![vec![0, 1, 2], vec![0, 2, 3], vec![0, 3, 4], vec![0, 4, 1]],
            }),
            Command::Modeling(ModelingCommand::SmoothVertices { definition: 0, vertices: vec![0], iterations: Some(2), strength: Some(0.5) }),
        ],
    );
    let CommandResult::Modeling(ModelingResult::SmoothVertices(result)) = &applied.results[1]
    else {
        panic!("smooth result");
    };
    assert_eq!(result.smoothed, 1);
    assert_eq!(result.iterations, 2);
    let answered = vertices_typed(&applied.document, 0).expect("vertices");
    let positions = &answered.vertices;
    assert_eq!(positions[0].id, 0);
    assert!((positions[0].position[1] - 2.5).abs() < 1e-4, "10 -> 5 -> 2.5");
    assert_eq!(positions[1].position, [-10.0, 0.0, -10.0], "other vertices stay put");
    let error = apply_commands(
        &applied.document,
        &[Command::Modeling(ModelingCommand::SmoothVertices { definition: 0, vertices: vec![0], iterations: None, strength: Some(2.0) })],
        None,
    )
    .expect_err("strength above one is refused");
    assert!(error.message.contains("outside [0, 1]"), "{}", error.message);
    let error = apply_commands(
        &applied.document,
        &[Command::Modeling(ModelingCommand::SmoothVertices { definition: 0, vertices: vec![99], iterations: None, strength: None })],
        None,
    )
    .expect_err("a missing vertex is refused");
    assert!(error.message.contains("does not exist"), "{}", error.message);
}

#[test]
fn a_gaussian_shape_field_uses_the_standard_kernel_and_masks() {
    let document = new_document().expect("an empty document");
    let add = Command::Modeling(ModelingCommand::AddMesh {
        name: "sample".into(),
        positions: vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0], [100.0, 0.0, 0.0]],
        faces: vec![vec![0, 1, 2]],
    });
    let field = GaussianField {
        center: [0.0, 0.0, 0.0],
        sigma: [10.0, 10.0, 10.0],
        displacement: [0.0, 0.0, 10.0],
        mask: FieldMask::All,
        basis: FieldBasis::Rest,
        threshold: 0.01,
        symmetry: Symmetry::None,
    };
    let result = apply_commands(
        &document,
        &[add, Command::Modeling(ModelingCommand::SculptField { definition: 0, fields: vec![field.clone()] })],
        None,
    )
    .expect("a field");
    let CommandResult::Modeling(ModelingResult::SculptField(sculpt)) = &result.results[1]
    else {
        panic!("sculpt result");
    };
    assert_eq!(sculpt.affected, 3);
    assert_eq!(sculpt.layers[0].affected, 3);
    let answered = vertices_typed(&result.document, 0).expect("vertices");
    let positions = &answered.vertices;
    assert!((positions[0].position[2] - 10.0).abs() < 1e-4, "centre peak is one");
    let expected = 10.0 * (-0.5f32).exp();
    assert!((positions[1].position[2] - expected).abs() < 1e-4, "one sigma half decay");

    let masked = GaussianField {
        mask: FieldMask::Bounds { min: Some([5.0, -1.0, -1.0]), max: None },
        ..field.clone()
    };
    let masked = apply_commands(
        &result.document,
        &[Command::Modeling(ModelingCommand::SculptField { definition: 0, fields: vec![masked] })],
        None,
    )
    .expect("a masked field");
    let CommandResult::Modeling(ModelingResult::SculptField(sculpt)) = &masked.results[0]
    else {
        panic!("sculpt result");
    };
    assert_eq!(sculpt.affected, 1, "only the vertex inside the box moves");

    let morph = apply_commands(
        &result.document,
        &[Command::Modeling(ModelingCommand::MorphFieldAdd {
            definition: 0,
            name: "lift".into(),
            weight: None,
            fields: vec![field.clone()],
        })],
        None,
    )
    .expect("a morph field");
    let CommandResult::Modeling(ModelingResult::MorphFieldAdd(baked)) = &morph.results[0]
    else {
        panic!("morph-field result");
    };
    assert_eq!(baked.index, 0);
    assert_eq!(baked.offsets, 3, "threshold drops the far vertex");

    let bad = GaussianField { sigma: [0.0, 10.0, 10.0], ..field };
    let error = apply_commands(
        &result.document,
        &[Command::Modeling(ModelingCommand::SculptField { definition: 0, fields: vec![bad] })],
        None,
    )
    .expect_err("zero sigma is refused");
    assert!(error.message.contains("sigma.x"), "{}", error.message);
}

#[test]
fn a_rotation_morph_bakes_a_rigid_turn_into_a_shape_key() {
    let document = new_document().expect("an empty document");
    let add = Command::Modeling(ModelingCommand::AddMesh {
        name: "lid".into(),
        positions: vec![[10.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 10.0, 0.0]],
        faces: vec![vec![0, 1, 2]],
    });
    let result = apply_commands(
        &document,
        &[
            add,
            Command::Modeling(ModelingCommand::MorphRotateAdd {
                definition: 0,
                name: "blink".into(),
                pivot: [0.0, 0.0, 0.0],
                axis: [0.0, 0.0, 1.0],
                degrees: 90.0,
                weight: None,
                mask: None,
            }),
        ],
        None,
    )
    .expect("a rotation morph");
    let CommandResult::Modeling(ModelingResult::MorphRotateAdd(baked)) = &result.results[1]
    else {
        panic!("morph-rotate result");
    };
    assert_eq!(baked.index, 0);
    assert_eq!(baked.offsets, 2, "the pivot vertex stays put");
    assert_eq!(baked.preview.morphs, 1);
    let error = apply_commands(
        &result.document,
        &[Command::Modeling(ModelingCommand::MorphRotateAdd {
            definition: 0,
            name: "bad".into(),
            pivot: [0.0, 0.0, 0.0],
            axis: [0.0, 0.0, 0.0],
            degrees: 90.0,
            weight: None,
            mask: None,
        })],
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
            Command::Modeling(ModelingCommand::AddTube {
                name: "horn".into(),
                points: vec![[0.0, 0.0, 0.0], [0.0, 20.0, 0.0]],
                radii: vec![2.0, 1.0],
                sides: None,
                aspect: None,
                up: None,
                cap_start: None,
                cap_end: None,
            }),
            Command::Modeling(ModelingCommand::AddEllipsoid {
                name: "eye".into(),
                center: [0.0, 0.0, 0.0],
                radii: [4.0, 5.0, 6.0],
                rows: None,
                columns: None,
            }),
            Command::Modeling(ModelingCommand::AddStrand {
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
            }),
            Command::Modeling(ModelingCommand::AddBezierTube {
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
            }),
        ],
        None,
    )
    .expect("procedural commands");
    assert_eq!(preview(&result.results[0]).vertices, 18, "two octagons and two cap centres");
    assert_eq!(preview(&result.results[1]).vertices, 146, "nine rings of sixteen and two poles");
    assert_eq!(preview(&result.results[2]).vertices, 58);
    assert_eq!(preview(&result.results[2]).faces, 64, "six bands of eight and two caps");
    let CommandResult::Modeling(ModelingResult::AddBezierTube(tube)) = &result.results[3]
    else {
        panic!("bezier tube result");
    };
    assert_eq!(tube.samples.len(), 5);
    assert_eq!(tube.samples[0], [0.0, 0.0, 0.0]);
    assert!((tube.samples[2][0] - 2.5).abs() < 1e-4, "{:?}", tube.samples);
    assert!((tube.samples[2][1] - 3.75).abs() < 1e-4, "{:?}", tube.samples);

    let error = apply_commands(
        &document,
        &[Command::Modeling(ModelingCommand::AddEllipsoid {
            name: "bad".into(),
            center: [0.0; 3],
            radii: [1.0, 0.0, 1.0],
            rows: None,
            columns: None,
        })],
        None,
    )
    .expect_err("zero radius is refused");
    assert!(error.message.contains("radii"), "{}", error.message);
    let error = apply_commands(
        &document,
        &[Command::Modeling(ModelingCommand::AddTube {
            name: "bad".into(),
            points: vec![[0.0, 0.0, 0.0], [0.0, 10.0, 0.0]],
            radii: vec![1.0],
            sides: None,
            aspect: None,
            up: None,
            cap_start: None,
            cap_end: None,
        })],
        None,
    )
    .expect_err("radii count must match points");
    assert!(error.message.contains("half widths"), "{}", error.message);
    let error = apply_commands(
        &document,
        &[Command::Modeling(ModelingCommand::AddStrand {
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
        })],
        None,
    )
    .expect_err("zero steps is refused");
    assert!(error.message.contains("steps"), "{}", error.message);
}

#[test]
fn auto_weights_bind_a_mesh_by_inverse_distance_with_diagnostics() {
    let document = new_document().expect("an empty document");
    let joints = vec![
        joint_record("root", None, [0.0, 0.0, 0.0], [0.0, 10.0, 0.0]),
        joint_record("tip", Some("root"), [0.0, 10.0, 0.0], [0.0, 20.0, 0.0]),
    ];
    let segments = vec![
        BoneSegment { joint: 0, head: [-120.0, 0.0, 0.0], tail: [-80.0, 0.0, 0.0] },
        BoneSegment { joint: 1, head: [80.0, 0.0, 0.0], tail: [120.0, 0.0, 0.0] },
    ];
    let result = apply_commands(
        &document,
        &[
            add_box("blob", 100.0),
            Command::Animation(AnimationCommand::SkeletonSet { joints }),
            Command::Modeling(ModelingCommand::AutoWeights {
                definition: 0,
                segments: segments.clone(),
                bias: 5.0,
                power: 2.0,
                max_influences: Some(1),
                threshold: None,
                max_distance: None,
                locked: None,
            }),
        ],
        None,
    )
    .expect("auto weights");
    let CommandResult::Modeling(ModelingResult::AutoWeights(bound)) = &result.results[2]
    else {
        panic!("auto-weights result");
    };
    assert_eq!(bound.bound, 8);
    assert!(bound.unbound.is_empty());
    assert_eq!(bound.locked, 0);
    assert!(bound.preview.skinned);
    assert_eq!(bound.preview.weighted_vertices, 8);

    let error = apply_commands(
        &result.document,
        &[Command::Modeling(ModelingCommand::AutoWeights {
            definition: 0,
            segments: segments.clone(),
            bias: 5.0,
            power: 2.0,
            max_influences: None,
            threshold: None,
            max_distance: Some(1.0),
            locked: None,
        })],
        None,
    )
    .expect_err("unreachable vertices are reported");
    assert!(error.message.contains("unbound"), "{}", error.message);
    let error = apply_commands(
        &result.document,
        &[Command::Modeling(ModelingCommand::AutoWeights {
            definition: 0,
            segments: vec![BoneSegment { joint: 9, head: [0.0, 0.0, 0.0], tail: [0.0, 10.0, 0.0] }],
            bias: 5.0,
            power: 2.0,
            max_influences: None,
            threshold: None,
            max_distance: None,
            locked: None,
        })],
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
        &[Command::Modeling(ModelingCommand::AddProfileGrid {
            name: "shell".into(),
            profile: profile.clone(),
            rows: Some(5),
            angles: angles.clone(),
            closed_u: Some(true),
            caps: Some(true),
            cap_offset: Some(4.0),
            orient: Some(true),
        })],
        None,
    )
    .expect("a profile grid");
    assert_eq!(preview(&result.results[0]).vertices, 5 * 8 + 2);
    assert_eq!(preview(&result.results[0]).faces, 4 * 8 + 2 * 8);

    let error = apply_commands(
        &document,
        &[Command::Modeling(ModelingCommand::AddProfileGrid {
            name: "bad".into(),
            profile,
            rows: None,
            angles,
            closed_u: Some(false),
            caps: Some(true),
            cap_offset: None,
            orient: None,
        })],
        None,
    )
    .expect_err("caps need a closed ring");
    assert!(error.message.contains("closed"), "{}", error.message);
}

#[test]
fn a_stored_clip_exports_as_a_valid_glb_animation() {
    let document = staged_document();
    let exported = export_glb_typed(
        &document,
        &GlbOptions { generator: Some("acceptance".into()), fps: 24.0, animations: Vec::new(), clips: vec!["mix".into()] },
    )
    .expect("an export");
    let bytes = exported.glb;
    let header = glb_header(&bytes);
    assert_eq!(header["asset"]["generator"], "acceptance");
    assert_eq!(header["scenes"][0]["nodes"], json!([0, 1, 2]), "root joint and two placements");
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

#[test]
fn patch_commands_build_ruled_caps_and_shells() {
    let document = new_document().expect("empty");
    let applied = run(
        &document,
        &[
            Command::Modeling(ModelingCommand::AddRuledPatch {
                name: "membrane".into(),
                leading: vec![BezierSpan {
                    points: [[0.0, 0.0, 0.0], [0.0, 0.0, 0.0], [20.0, 0.0, 0.0], [20.0, 0.0, 0.0]],
                    weight: 1.0,
                }],
                trailing: vec![BezierSpan {
                    points: [[0.0, 10.0, 0.0], [0.0, 10.0, 0.0], [20.0, 10.0, 0.0], [20.0, 10.0, 0.0]],
                    weight: 1.0,
                }],
                rows: 5,
                columns: 5,
                billow: Some([0.0, 0.0, -8.0]),
                ramp: Some(1.0),
                flip: None,
            }),
            Command::Modeling(ModelingCommand::AddEllipsoidPatch {
                name: "iris".into(),
                center: [0.0, 0.0, 63.0],
                radii: [20.0, 20.0, 8.0],
                cone_angle: 0.52,
                rings: 3,
                segments: 24,
            }),
            Command::Modeling(ModelingCommand::AddEllipsoidShell {
                name: "lid".into(),
                center: [0.0, 0.0, 63.0],
                outer: [24.0, 24.0, 10.0],
                inner: [22.0, 22.0, 9.0],
                theta_min: -1.0,
                theta_max: 1.0,
                columns: 15,
                rows: 4,
                edge_height: 0.5,
                edge_slope: 0.92,
                edge_power: 1.55,
                top_elevation: 1.52,
            }),
        ],
    );
    assert_eq!(preview(&applied.results[0]).vertices, 25);
    assert_eq!(preview(&applied.results[0]).faces, 16);
    assert!(preview(&applied.results[0]).bounds.min[2] < -7.0, "the middle billows away from the chord");
    assert_eq!(preview(&applied.results[1]).vertices, 1 + 3 * 24);
    assert_eq!(preview(&applied.results[1]).faces, 3 * 24);
    assert_eq!(preview(&applied.results[2]).vertices, 2 * 4 * 15);
    assert_eq!(preview(&applied.results[2]).faces, 2 * 3 * 14 + 2 * 14 + 2 * 3);
    let report = diagnose_typed(&applied.document, &DiagnoseOptions { definition: Some(2), ..DiagnoseOptions::default() })
        .expect("diagnose");
    assert!(report.closed, "the shell is closed: {report:?}");
}
