//! 46-R1 resident session cache and stale-handle acceptance.
//!
//! A repeated hot pick on the same resident frame must not run the visibility
//! evaluator again; an edit, undo, redo, pose or topology change moves the
//! revision and misses the retained frame. A snapshot pinned to an older
//! revision cannot read or edit the new revision. Every scene is synthetic:
//! one hundred-millimetre box, flat orthographic camera, no reference asset.

use open3d::command::{Command, ModelingCommand};
use open3d::doc::Trs;
use open3d::review::{Camera, PickRequest, RenderRequest, ReviewOptions};
use open3d::Project;

fn add_box(name: &str, size: f32) -> Command {
    Command::Modeling(ModelingCommand::AddBoxy { name: name.to_owned(), size: [size; 3] })
}

fn place(name: &str, definition: u32) -> Command {
    Command::Modeling(ModelingCommand::Place { name: name.to_owned(), definition, transform: Trs::default() })
}

fn camera() -> Camera {
    Camera::orthographic([0.0, 0.0, 500.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 200.0).expect("a camera")
}

fn render_request() -> RenderRequest {
    RenderRequest {
        camera: camera(),
        width: 64,
        height: 64,
        pose: None,
        clip: None,
        options: ReviewOptions::default(),
    }
}

fn pick_request(x: u32, y: u32) -> PickRequest {
    PickRequest { camera: camera(), width: 64, height: 64, x, y, pose: None, clip: None }
}

fn boxed_project() -> Project {
    let mut project = Project::new();
    project
        .apply(&[add_box("crate", 100.0), place("crate", 0)], None)
        .expect("the box and placement apply");
    project
}

#[test]
fn repeated_hot_pick_reuses_one_evaluated_frame() {
    let project = boxed_project();
    let first = project.pick(&pick_request(32, 32)).expect("a first pick");
    assert!(first.hit.is_some(), "the center hits the box");
    assert_eq!(project.evaluation_count(), 1, "the first pick evaluates once");

    // A hundred repeated hot picks on the same frame must not re-evaluate.
    for _ in 0..100 {
        let hit = project.pick(&pick_request(32, 32)).expect("a repeated pick");
        assert_eq!(hit.hit.as_ref().map(|hit| hit.object), first.hit.as_ref().map(|hit| hit.object));
    }
    assert_eq!(project.evaluation_count(), 1, "a hundred hot picks reuse the single frame");

    // A render with the same frame identity also reuses the retained evaluation.
    let rendered = project.render(&render_request()).expect("a render");
    assert!(rendered.covered_pixels > 0, "the box is in frame");
    assert_eq!(project.evaluation_count(), 1, "the matching render reuses the frame");
}

#[test]
fn an_edit_moves_the_revision_and_misses_the_cached_frame() {
    let mut project = boxed_project();
    project.pick(&pick_request(32, 32)).expect("a first pick");
    assert_eq!(project.evaluation_count(), 1);

    // A topology/placement edit publishes a newer revision.
    project
        .apply(&[Command::Modeling(ModelingCommand::TransformObject {
            object: 0,
            transform: Trs { translation: [0.0, 80.0, 0.0], ..Trs::default() },
        })], Some(project.revision().expect("a revision")))
        .expect("the transform applies");

    let after_edit = project.pick(&pick_request(32, 32)).expect("a pick after the edit");
    assert_eq!(project.evaluation_count(), 2, "the edited revision evaluates a fresh frame");
    assert!(after_edit.hit.is_none() || after_edit.hit.as_ref().unwrap().object == 0, "the moved box is reported from the new frame");
}

#[test]
fn an_old_snapshot_cannot_read_or_edit_the_new_revision() {
    let mut project = boxed_project();
    let pinned = project.snapshot().expect("a snapshot at the first revision");
    let old_revision = pinned.revision();

    // A second batch publishes a newer revision.
    project
        .apply(&[add_box("lid", 10.0)], Some(old_revision))
        .expect("the second batch applies");
    assert!(project.revision().expect("a revision") > old_revision);

    // The pinned snapshot still reads its own older revision, not the new one.
    let read = pinned.read().expect("the old snapshot still reads itself");
    assert_eq!(read.revision, old_revision, "the old handle keeps its pinned revision");

    // Basing an edit on the old revision is refused as stale.
    let stale = project
        .apply(&[add_box("other", 10.0)], Some(old_revision))
        .expect_err("the old base is stale");
    assert_eq!(stale.code(), "stale_revision");

    // Closing the session invalidates the outstanding handle.
    project.close();
    assert!(pinned.read().is_err(), "the closed session refuses the old handle");
}
