//! 62-D layered cache, counters, observation tickets and device-loss acceptance.

use media_image::DecodeLimits;
use open3d::command::{Command, ModelingCommand};
use open3d::doc::{EvaluateOptions, EvolutionStep, ExportObjRequest, ObservationRequest, Trs};
use open3d::document::style::MaterialStylePatch;
use open3d::review::{Camera, Pass, PickRequest, RenderRequest, ReviewOptions, pass_name};
use open3d::Project;

fn add_box(name: &str, size: f32) -> Command {
    Command::Modeling(ModelingCommand::AddBoxy { name: name.to_owned(), size: [size; 3] })
}

fn place(name: &str, definition: u32) -> Command {
    Command::Modeling(ModelingCommand::Place { name: name.to_owned(), definition, transform: Trs::default() })
}

fn camera(eye: [f32; 3]) -> Camera {
    Camera::orthographic(eye, [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 200.0).expect("a camera")
}

fn render_request(camera: Camera) -> RenderRequest {
    RenderRequest { camera, width: 64, height: 64, pose: None, clip: None, options: ReviewOptions::default() }
}

fn pick_request(camera: Camera, x: u32, y: u32) -> PickRequest {
    PickRequest { camera, width: 64, height: 64, x, y, pose: None, clip: None }
}

fn styled_project() -> Project {
    let mut project = Project::new();
    project.apply(&[add_box("crate", 100.0), place("crate", 0)], None).expect("box and placement");
    project
        .apply(
            &[Command::Modeling(ModelingCommand::SetMaterialStyle {
                slot: 0,
                patch: MaterialStylePatch { specular_strength: Some(0.6), rim_strength: Some(0.2), ..MaterialStylePatch::default() },
            })],
            None,
        )
        .expect("base style");
    project
}

#[test]
fn repeated_picks_and_relights_keep_geometry_and_visibility() {
    let project = styled_project();
    let front = camera([0.0, 0.0, 500.0]);
    project.render(&render_request(front)).expect("first render");
    let c0 = project.counters();
    assert_eq!(c0.geometry_builds, 1);
    assert_eq!(c0.visibility_evaluations, 1);
    assert_eq!(c0.material_resolves, 1);

    for _ in 0..50 {
        let hit = project.pick(&pick_request(front, 32, 32)).expect("repeated pick");
        assert_eq!(hit.hit.as_ref().map(|h| h.object), Some(0));
    }
    let c1 = project.counters();
    assert_eq!(c1.geometry_builds, c0.geometry_builds, "picks reuse prepared subject");
    assert_eq!(c1.visibility_evaluations, c0.visibility_evaluations, "picks reuse visibility frame");
    assert_eq!(c1.skin_evaluations, c0.skin_evaluations);
    project.render(&render_request(front)).expect("relight");
    let c2 = project.counters();
    assert_eq!(c2.visibility_evaluations, c1.visibility_evaluations, "relight reuses frame");
    assert_eq!(c2.geometry_builds, c1.geometry_builds);
    assert_eq!(c2.material_resolves, c1.material_resolves + 1);
}

#[test]
fn specular_style_edit_only_resolves_materials() {
    let mut project = styled_project();
    let front = camera([0.0, 0.0, 500.0]);
    project.render(&render_request(front)).expect("baseline render");
    let before = project.counters();
    project
        .apply(
            &[Command::Modeling(ModelingCommand::SetMaterialStyle {
                slot: 0,
                patch: MaterialStylePatch { specular_strength: Some(0.95), ..MaterialStylePatch::default() },
            })],
            None,
        )
        .expect("specular-only style edit");
    project.render(&render_request(front)).expect("styled render");
    let after = project.counters();
    assert_eq!(after.geometry_builds, before.geometry_builds, "geometry not rebuilt");
    assert_eq!(after.assembly_evaluations, before.assembly_evaluations);
    assert_eq!(after.rig_evaluations, before.rig_evaluations);
    assert_eq!(after.skin_evaluations, before.skin_evaluations, "skin not re-evaluated");
    assert_eq!(after.visibility_evaluations, before.visibility_evaluations, "visibility frame reused");
    assert_eq!(after.material_resolves, before.material_resolves + 1, "only appearance resolved");
}

#[test]
fn camera_move_only_recomputes_visibility() {
    let project = styled_project();
    project.render(&render_request(camera([0.0, 0.0, 500.0]))).expect("front render");
    let before = project.counters();
    let side = camera([500.0, 0.0, 0.0]);
    project.render(&render_request(side)).expect("side render");
    let after = project.counters();
    for (name, lhs, rhs) in [
        ("geometry", after.geometry_builds, before.geometry_builds),
        ("assembly", after.assembly_evaluations, before.assembly_evaluations),
        ("rig", after.rig_evaluations, before.rig_evaluations),
        ("skin", after.skin_evaluations, before.skin_evaluations),
    ] {
        assert_eq!(lhs, rhs, "{name} identity stage reused on camera move");
    }
    assert_eq!(after.visibility_evaluations, before.visibility_evaluations + 1, "only visibility recomputed");
    assert_eq!(after.material_resolves, before.material_resolves + 1);
    project.pick(&pick_request(side, 32, 32)).expect("pick after move");
    assert_eq!(project.counters().visibility_evaluations, after.visibility_evaluations);
}

#[test]
fn observation_ticket_binds_channels_and_reads_do_not_advance_playback() {
    let mut project = styled_project();
    let ticket = project.issue_observation(&ObservationRequest { channels: vec!["color".into(), "depth".into(), "id".into(), "pick".into()], ..ObservationRequest::default() }).expect("ticket");
    project.check_observation(&ticket).expect("fresh ticket is valid");
    let outputs: std::collections::BTreeMap<String, &str> =
        ["color", "depth", "id", "pick"].into_iter().map(|name| (name.to_owned(), "sample")).collect();
    let bound = project.bind_observation(&ticket, outputs.clone()).expect("matching channels bind");
    assert_eq!(bound.channels.len(), 4);
    let mut missing = outputs.clone();
    missing.remove("depth");
    assert!(project.bind_observation(&ticket, missing).is_err(), "missing channel refused");
    let mut extra = outputs.clone();
    extra.insert("extra".to_owned(), "x");
    assert!(project.bind_observation(&ticket, extra).is_err(), "unexpected channel refused");

    // Explicit playback advance, then only read/preview/export operations.
    project.advance_evolution(EvolutionStep::AdvanceTime { to_millis: 250 }).expect("advance time");
    let state_before = project.run_state().expect("run state");
    let front = camera([0.0, 0.0, 500.0]);
    let first = project.render(&render_request(front)).expect("preview");
    let second_project = &project;
    assert_eq!(first.revision, project.revision().expect("revision"));
    let hit = second_project.pick(&pick_request(front, 32, 32)).expect("pick");
    assert_eq!(hit.hit.as_ref().map(|h| h.object), Some(0));
    project.check(&Default::default()).expect("check");
    project.summary().expect("summary");
    project.evaluate(&EvaluateOptions::default()).expect("evaluate");
    project.export_obj(&ExportObjRequest::default()).expect("export");
    assert_eq!(project.run_state().expect("run state"), state_before, "reads, preview, export and check do not advance playback");
    assert!(project.check_observation(&ticket).is_ok(), "read-only operations keep the ticket valid");

    // An edit moves the revision and expires the ticket.
    project.apply(&[Command::Modeling(ModelingCommand::TransformObject { object: 0, transform: Trs { translation: [0.0, 5.0, 0.0], ..Trs::default() } })], None).expect("edit");
    assert!(project.check_observation(&ticket).is_err(), "stale ticket refused");
}

#[test]
fn one_observation_ticket_keeps_color_depth_id_pick_and_measure_consistent() {
    let project = styled_project();
    let front = camera([0.0, 0.0, 500.0]);
    let request = RenderRequest {
        options: ReviewOptions { passes: vec![Pass::Material, Pass::Depth, Pass::ObjectId], ..ReviewOptions::default() },
        ..render_request(front)
    };
    let ticket = project
        .issue_observation(&ObservationRequest {
            channels: vec!["color".into(), "depth".into(), "id".into(), "pick".into(), "measure".into()],
            ..ObservationRequest::default()
        })
        .expect("ticket");
    let first = project.render(&request).expect("first read under ticket");
    let second = project.render(&request).expect("second read under ticket");
    let bytes = |result: &open3d::review::RenderResult, channel: &str| {
        result.passes.iter().find(|entry| pass_name(entry.pass) == channel).expect(channel).png.clone()
    };
    assert_eq!(bytes(&first, "material"), bytes(&second, "material"), "color is stable within the ticket");
    assert_eq!(bytes(&first, "depth"), bytes(&second, "depth"), "depth is stable within the ticket");
    assert_eq!(bytes(&first, "objectId"), bytes(&second, "objectId"), "object id is stable within the ticket");

    let decode = |result: &open3d::review::RenderResult, channel: &str| {
        let decoded = media_image::decode_png(&bytes(result, channel), DecodeLimits::pixel_budget(1 << 24)).expect("valid png");
        let width = decoded.bitmap.width;
        let off = (32usize * width as usize + 32usize) * 4;
        [decoded.bitmap.rgba[off], decoded.bitmap.rgba[off + 1], decoded.bitmap.rgba[off + 2], decoded.bitmap.rgba[off + 3]]
    };
    let color = decode(&first, "material");
    let depth = decode(&first, "depth");
    let id = decode(&first, "objectId");
    assert_ne!(color, [0, 0, 0, 0], "center pixel carries color");
    assert!(depth[0] != 0 || depth[1] != 0 || depth[2] != 0, "center pixel carries depth");
    assert!(id[0] != 0 || id[1] != 0 || id[2] != 0, "center pixel carries object id");

    let hit = project.pick(&pick_request(front, 32, 32)).expect("pick under ticket");
    let hit = hit.hit.expect("the crate covers the center");
    let summary = project.summary().expect("summary");
    let bounds = summary.objects[0].world_bounds.as_ref().expect("placed crate bounds");
    assert_eq!(hit.object, 0);
    assert!(hit.depth_mm.is_finite() && (hit.depth_mm - 450.0).abs() < 1.0, "measured front depth matches the 500 mm camera distance minus the 50 mm face");
    assert!((bounds.min[2] + 50.0).abs() < 1.0 && (bounds.max[2] - 50.0).abs() < 1.0, "measured bounds agree with the picked geometry");

    let outputs: std::collections::BTreeMap<String, String> = [
        ("color", format!("{color:?}")),
        ("depth", format!("{depth:?}")),
        ("id", format!("{id:?}")),
        ("pick", format!("{}:{}", hit.object, hit.name)),
        ("measure", format!("{:.3}:{}", hit.depth_mm, summary.counts.vertices)),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value))
    .collect();
    let bound = project.bind_observation(&ticket, outputs).expect("all five channels bind one ticket");
    assert_eq!(bound.channels.len(), 5);
    assert!(project.check_observation(&ticket).is_ok(), "reads keep the ticket valid");
}

#[test]
fn device_loss_only_invalidates_device_resources() {
    let mut project = styled_project();
    let front = camera([0.0, 0.0, 500.0]);
    project.render(&render_request(front)).expect("baseline render");
    let before = project.counters();
    let generation = project.device_generation();
    project.device_lost();
    assert_eq!(project.device_generation(), generation + 1);
    let after_loss = project.counters();
    assert_eq!(after_loss, before, "device loss does not drop or recompute CPU cache entries");
    project.render(&render_request(front)).expect("render after device loss");
    let after = project.counters();
    assert_eq!(after.geometry_builds, before.geometry_builds, "CPU geometry cache survives device loss");
    assert_eq!(after.visibility_evaluations, before.visibility_evaluations, "CPU visibility frame survives device loss");
    assert_eq!(after.material_resolves, before.material_resolves + 1);
}
