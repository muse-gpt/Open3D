//! Resident session acceptance: atomic cross-domain batches, immutable
//! snapshots, resident viewport reads, history and close invalidation.

use open3d::command::{AudioCommand, Command, ModelingCommand};
use open3d::review::{Camera, Pass, RenderRequest, ReviewOptions};
use open3d::Project;

fn add_box_and_material() -> Project {
    let mut project = Project::new();
    project
        .apply(
            &[
                Command::Modeling(ModelingCommand::AddBoxy { name: "crate".into(), size: [100.0; 3] }),
                Command::Modeling(ModelingCommand::AddMaterial { name: "brass".into(), color: "#cc9933".into() }),
            ],
            None,
        )
        .expect("initial batch");
    project
}

#[test]
fn a_cross_domain_failure_leaves_revision_snapshot_and_history_untouched() {
    let mut project = add_box_and_material();
    assert_eq!(project.revision().expect("revision"), 1);
    let pinned = project.snapshot().expect("snapshot");
    // First command edits a material; second names an audio track that does not exist.
    let error = project
        .apply(
            &[
                Command::Modeling(ModelingCommand::MaterialUpdate { slot: 1, color: Some("#ff0000".into()), metallic_factor: None, roughness_factor: None, normal_scale: None }),
                Command::Audio(AudioCommand::AudioClipMove { track: "missing".into(), clip: "clip".into(), start_frame: 0 }),
            ],
            Some(1),
        )
        .expect_err("the missing track refuses the whole batch");
    assert_eq!(error.code(), "invalid_input");
    assert!(error.message.contains("audio"), "{}", error.message);
    assert!(error.context().iter().any(|(key, value)| *key == "command" && value == "1"), "{:?}", error.context());

    assert_eq!(project.revision().expect("revision"), 1, "the revision never moved");
    let summary = project.summary().expect("summary");
    assert_eq!(summary.materials[1].color, "#cc9933", "the earlier material edit was not published");
    assert_eq!(summary.counts.definitions, 1);
    let before = pinned.read().expect("old snapshot still readable");
    assert_eq!(before.revision, 1);
    assert_eq!(before.materials()[1].color, "#cc9933", "old snapshot body unchanged");
    assert!(!project.can_redo().expect("can redo"));

    // The original base is still accepted for a legal retry.
    let retried = project
        .apply(&[Command::Modeling(ModelingCommand::MaterialUpdate { slot: 1, color: Some("#ff0000".into()), metallic_factor: None, roughness_factor: None, normal_scale: None })], Some(1))
        .expect("the original base retries");
    assert_eq!(retried.revision, 2);
    assert_eq!(project.summary().expect("summary").materials[1].color, "#ff0000");
    assert_eq!(before.materials()[1].color, "#cc9933", "the pinned revision does not follow the edit");
    // Undo returns to the last published revision before the retry, not to a
    // half-applied state from the refused batch.
    let undone = project.undo(Some(2)).expect("undo retry");
    assert_eq!(undone.revision, 3);
    assert_eq!(project.summary().expect("summary").materials[1].color, "#cc9933", "no half-applied material survived");
    let undone = project.undo(Some(3)).expect("undo initial batch");
    assert_eq!(undone.revision, 4);
    assert_eq!(project.summary().expect("summary").counts.definitions, 0, "only the two published batches are in history");
}

#[test]
fn the_viewport_consumes_resident_snapshots_and_close_invalidates_handles() {
    let mut project = add_box_and_material();
    project
        .apply(&[Command::Modeling(ModelingCommand::Place { name: "crate-a".into(), definition: 0, transform: Default::default() })], Some(1))
        .expect("placement");
    let camera = Camera::orthographic([0.0, 0.0, 500.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 200.0).expect("a camera");
    let request = RenderRequest {
        camera,
        width: 48,
        height: 48,
        pose: None,
        clip: None,
        options: ReviewOptions { passes: vec![Pass::Clay], ..ReviewOptions::default() },
    };
    let before = project.render(&request).expect("resident render");
    assert_eq!(before.revision, 2);
    assert!(before.covered_pixels > 0);
    let pinned = project.snapshot().expect("pinned snapshot");
    // Edit the resident document; a render through the project follows it while
    // the pinned snapshot still renders the revision it was taken at.
    project
        .apply(
            &[Command::Modeling(ModelingCommand::TransformObject {
                object: 0,
                transform: open3d::doc::Trs { translation: [200.0, 0.0, 0.0], ..Default::default() },
            })],
            Some(2),
        )
        .expect("move out of frame");
    let after = project.render(&request).expect("resident render after edit");
    assert_eq!(after.revision, 3);
    assert_eq!(after.covered_pixels, 0, "the resident render sees the new placement");
    let pinned_render = open3d::review::render_document(pinned.read().expect("pinned"), &request).expect("pinned render");
    assert_eq!(pinned_render.revision, 2);
    assert_eq!(pinned_render.covered_pixels, before.covered_pixels, "the pinned snapshot keeps its own body");

    // Undo and redo claim newer revisions; a stale base is refused whole.
    let error = project.undo(Some(2)).expect_err("stale undo");
    assert_eq!(error.code(), "stale_revision");
    assert_eq!(project.revision().expect("revision"), 3);
    let undone = project.undo(Some(3)).expect("undo");
    assert_eq!(undone.revision, 4);
    assert_eq!(project.render(&request).expect("restored render").covered_pixels, before.covered_pixels);
    let redone = project.redo(Some(4)).expect("redo");
    assert_eq!(redone.revision, 5);

    // Explicit save and open is the only text codec boundary; history resets.
    let saved = project.save().expect("save");
    let reopened = Project::open(&saved).expect("open");
    assert_eq!(reopened.revision().expect("revision"), 5);
    assert!(!reopened.can_undo().expect("history reset"));
    assert!(!reopened.can_redo().expect("history reset"));

    let stale_snapshot = project.snapshot().expect("snapshot before close");
    project.close();
    assert_eq!(stale_snapshot.read().expect_err("closed snapshot").code(), "closed");
    assert_eq!(pinned.read().expect_err("closed session snapshot").code(), "closed");
    assert_eq!(project.revision().expect_err("closed project").code(), "closed");
    assert_eq!(project.apply(&[], None).expect_err("closed apply").code(), "closed");
    assert_eq!(project.undo(None).expect_err("closed undo").code(), "closed");
    assert_eq!(project.save().expect_err("closed save").code(), "closed");
}
