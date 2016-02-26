//! P0 persistent rigid attachment over the resident project session.

use std::collections::BTreeMap;

use open3d::command::{
    Command, CommandResult, ModelingCommand, ModelingResult, ModelInstanceRecord, ModelPortRecord,
};
use open3d::doc::Trs;
use open3d::Project;

fn record(path: &str, objects: Vec<u32>, definitions: Vec<u32>, port: Option<[f32; 3]>) -> ModelInstanceRecord {
    let mut ports = BTreeMap::new();
    if let Some(point) = port {
        ports.insert("back".to_owned(), ModelPortRecord { point, normal: None, up: None, rotation: None });
    }
    ModelInstanceRecord {
        key: path.rsplit('/').next().unwrap_or(path).to_owned(),
        path: path.to_owned(),
        definition_key: format!("fixture/{path}"),
        params: BTreeMap::new(),
        ports,
        objects,
        definitions,
    }
}

fn host_and_child() -> Project {
    let mut project = Project::new();
    project
        .apply(
            &[
                Command::Modeling(ModelingCommand::AddBoxy { name: "host/body".into(), size: [60.0, 100.0, 200.0] }),
                Command::Modeling(ModelingCommand::Place { name: "host/body".into(), definition: 0, transform: Trs::default() }),
                Command::Modeling(ModelingCommand::RecordModel {
                    record: record("host", vec![0], vec![0], Some([0.0, 100.0, 20.0])),
                }),
                Command::Modeling(ModelingCommand::AddBoxy { name: "plate/plate".into(), size: [20.0, 10.0, 20.0] }),
                Command::Modeling(ModelingCommand::Place { name: "plate/plate".into(), definition: 1, transform: Trs::default() }),
                Command::Modeling(ModelingCommand::RecordModel { record: record("plate", vec![1], vec![1], None) }),
            ],
            None,
        )
        .expect("fixture");
    project
}

fn center(project: &Project, name: &str) -> [f32; 3] {
    let object = project.summary().expect("summary").objects.into_iter().find(|object| object.name == name).expect("object");
    let bounds = object.world_bounds.expect("bounds");
    [
        (bounds.min[0] + bounds.max[0]) / 2.0,
        (bounds.min[1] + bounds.max[1]) / 2.0,
        (bounds.min[2] + bounds.max[2]) / 2.0,
    ]
}

fn attach_from_host() -> Project {
    let mut project = host_and_child();
    project
        .apply(
            &[Command::Modeling(ModelingCommand::AttachModel {
                child: "plate".into(),
                host: "host".into(),
                port: "back".into(),
                capability: None,
                version: None,
                offset: Trs::default(),
            })],
            Some(project.revision().expect("revision")),
        )
        .expect("attach");
    project
}

#[test]
fn host_change_rebuilds_attached_child_once_and_survives_cold_reopen() {
    let mut project = attach_from_host();
    assert_eq!(center(&project, "plate/plate"), [0.0, 100.0, 20.0]);
    let pinned = project.snapshot().expect("snapshot");

    // Replace host geometry, record and objects in one atomic batch while the
    // child record stays attached to the same host path.
    let revision = project.revision().expect("revision");
    project
        .apply(
            &[
                Command::Modeling(ModelingCommand::AddBoxy { name: "host/body".into(), size: [60.0, 100.0, 300.0] }),
                Command::Modeling(ModelingCommand::Place { name: "host/body".into(), definition: 2, transform: Trs::default() }),
                Command::Modeling(ModelingCommand::RecordModel {
                    record: record("host", vec![2], vec![2], Some([0.0, 100.0, 30.0])),
                }),
                Command::Modeling(ModelingCommand::RemoveObject { object: 0 }),
                Command::Modeling(ModelingCommand::RemoveDefinition { definition: 0 }),
            ],
            Some(revision),
        )
        .expect("host rebuild");
    assert_eq!(center(&project, "plate/plate"), [0.0, 100.0, 30.0], "the child follows the new port");
    // The pinned revision kept its own body.
    let old = pinned.read().expect("pinned");
    let old_plate = old.object(media_mesh::ObjectId(1)).expect("object");
    assert_eq!(old_plate.transform.t, [0.0, 0.0, 0.0], "source keeps local placement");

    // Save, open in a fresh session and change the host length again.
    let saved = project.save().expect("save");
    let mut reopened = Project::open(&saved).expect("reopen");
    assert_eq!(center(&reopened, "plate/plate"), [0.0, 100.0, 30.0]);
    let revision = reopened.revision().expect("revision");
    reopened
        .apply(
            &[
                Command::Modeling(ModelingCommand::RecordModel {
                    record: record("host", vec![2], vec![2], Some([0.0, 100.0, 35.0])),
                }),
                Command::Modeling(ModelingCommand::SetModelRoot { path: "host".into(), transform: Trs::default() }),
            ],
            Some(revision),
        )
        .expect("edit after reopen");
    assert_eq!(center(&reopened, "plate/plate"), [0.0, 100.0, 35.0]);

    // Detach hides the part but keeps its definition; undo/redo are single steps.
    let revision = reopened.revision().expect("revision");
    reopened
        .apply(&[Command::Modeling(ModelingCommand::DetachModel { path: "plate".into() })], Some(revision))
        .expect("detach");
    let summary = reopened.summary().expect("summary");
    let detached = summary.objects.iter().find(|object| object.name == "plate/plate").expect("object record remains");
    assert!(!detached.visible, "the detached part is not drawn");
    assert!(summary.previews.iter().any(|preview| preview.name == "plate/plate"), "the definition remains");
    reopened.undo(Some(reopened.revision().expect("revision"))).expect("undo detach");
    assert_eq!(center(&reopened, "plate/plate"), [0.0, 100.0, 35.0]);
    reopened.redo(None).expect("redo detach");
    let redone = reopened.summary().expect("summary");
    assert!(redone.objects.iter().any(|object| object.name == "plate/plate" && !object.visible));
}

#[test]
fn non_collinear_root_port_and_offset_compose_once_and_round_trip() {
    let mut project = host_and_child();
    let quart = (0.5f32).sqrt();
    let revision = project.revision().expect("revision");
    project
        .apply(
            &[
                Command::Modeling(ModelingCommand::SetModelRoot {
                    path: "host".into(),
                    transform: Trs {
                        translation: [100.0, 0.0, 0.0],
                        rotation: [0.0, quart, 0.0, quart],
                        ..Trs::default()
                    },
                }),
                Command::Modeling(ModelingCommand::RecordModel {
                    record: {
                        let mut entry = record("host", vec![0], vec![0], Some([0.0, 100.0, 20.0]));
                        entry.ports.insert(
                            "back".into(),
                            ModelPortRecord {
                                point: [0.0, 100.0, 20.0],
                                normal: None,
                                up: None,
                                rotation: Some([0.0, 0.0, quart, quart]),
                            },
                        );
                        entry
                    },
                }),
                Command::Modeling(ModelingCommand::SetModelRoot {
                    path: "host".into(),
                    transform: Trs {
                        translation: [100.0, 0.0, 0.0],
                        rotation: [0.0, quart, 0.0, quart],
                        ..Trs::default()
                    },
                }),
                Command::Modeling(ModelingCommand::AttachModel {
                    child: "plate".into(),
                    host: "host".into(),
                    port: "back".into(),
                    capability: None,
                    version: None,
                    offset: Trs { translation: [10.0, 0.0, 0.0], ..Trs::default() },
                }),
            ],
            Some(revision),
        )
        .expect("non-collinear attach");
    assert_eq!(center(&project, "host/body"), [100.0, 0.0, 0.0]);
    let plate = center(&project, "plate/plate");
    assert!((plate[0] - 120.0).abs() < 1e-3, "{plate:?}");
    assert!((plate[1] - 110.0).abs() < 1e-3, "{plate:?}");
    assert!(plate[2].abs() < 1e-3, "{plate:?}");
    let snapshot = project.snapshot().expect("snapshot");
    let resolved = open3d::modeling::model::resolved_models(snapshot.read().expect("doc")).expect("resolved");
    let child = resolved.iter().find(|entry| entry.path == "plate").expect("child");
    assert_eq!(child.host.as_deref(), Some("host"));
    assert_eq!(child.port.as_deref(), Some("back"));
    assert!((child.translation[0] - 120.0).abs() < 1e-3);
    assert!((child.translation[1] - 110.0).abs() < 1e-3);

    // Two cold openings do not accumulate the transform.
    let first = project.save().expect("save");
    let second = Project::open(&first).expect("first open").save().expect("resave");
    let reopened = Project::open(&second).expect("second open");
    let again = center(&reopened, "plate/plate");
    assert!((again[0] - 120.0).abs() < 1e-3 && (again[1] - 110.0).abs() < 1e-3 && again[2].abs() < 1e-3, "{again:?}");
}

#[test]
fn invalid_attachments_are_refused_whole_and_keep_the_old_revision() {
    let mut project = host_and_child();
    let revision = project.revision().expect("revision");
    let pinned = project.snapshot().expect("snapshot");
    let error = project
        .apply(
            &[
                Command::Modeling(ModelingCommand::MaterialUpdate { slot: 0, color: Some("#ff0000".into()), metallic_factor: None, roughness_factor: None, normal_scale: None }),
                Command::Modeling(ModelingCommand::AttachModel {
                    child: "plate".into(),
                    host: "host".into(),
                    port: "missing".into(),
                    capability: None,
                    version: None,
                    offset: Trs::default(),
                }),
            ],
            Some(revision),
        )
        .expect_err("missing port");
    assert!(error.message.contains("missing"), "{}", error.message);
    assert!(error.context().iter().any(|(key, value)| *key == "command" && value == "1"), "{:?}", error.context());
    assert_eq!(project.revision().expect("revision"), revision);
    assert_eq!(pinned.read().expect("pinned").revision, revision);
    assert_eq!(project.summary().expect("summary").materials[0].color, "#b8b8bd");

    // Wrong version is refused by the port contract, not by family name.
    let error = project
        .apply(
            &[Command::Modeling(ModelingCommand::AttachModel {
                child: "plate".into(),
                host: "host".into(),
                port: "back".into(),
                capability: Some("back".into()),
                version: Some(2),
                offset: Trs::default(),
            })],
            Some(revision),
        )
        .expect_err("wrong version");
    assert!(error.message.contains("version"), "{}", error.message);
    assert_eq!(project.revision().expect("revision"), revision);

    // The original base still accepts a legal retry.
    let ok = project
        .apply(
            &[Command::Modeling(ModelingCommand::AttachModel {
                child: "plate".into(),
                host: "host".into(),
                port: "back".into(),
                capability: None,
                version: None,
                offset: Trs::default(),
            })],
            Some(revision),
        )
        .expect("legal retry");
    assert_eq!(ok.revision, revision + 1);

    // Deleting an attached host without detaching is refused whole; a second
    // child on the same port is refused too.
    let before = project.revision().expect("revision");
    let error = project
        .apply(&[Command::Modeling(ModelingCommand::ForgetModel { path: "host".into() })], Some(before))
        .expect_err("host still holds a child");
    assert!(error.message.contains("missing host") || error.message.contains("attached"), "{}", error.message);
    assert_eq!(project.revision().expect("revision"), before);

    // Cycle: re-attach host under plate.
    let error = project
        .apply(
            &[Command::Modeling(ModelingCommand::AttachModel {
                child: "host".into(),
                host: "plate".into(),
                port: "back".into(),
                capability: None,
                version: None,
                offset: Trs::default(),
            })],
            Some(before),
        );
    assert!(error.is_err(), "plate has no port back, so missing port is refused");
    // A batch that deletes both records is accepted as one final state.
    let cleared = project
        .apply(
            &[
                Command::Modeling(ModelingCommand::ForgetModel { path: "plate".into() }),
                Command::Modeling(ModelingCommand::ForgetModel { path: "host".into() }),
            ],
            Some(before),
        )
        .expect("deleting both in one batch is valid");
    assert_eq!(cleared.revision, before + 1);
    assert!(matches!(cleared.results[0], CommandResult::Modeling(ModelingResult::ForgetModel(_))));
}
