//! Persistent construction authoring acceptance.
//!
//! A parametric panel stores its named dimensions and operations beside the
//! evaluated mesh, survives save/reopen, and refuses out-of-range edits without
//! moving the document revision.

use std::collections::BTreeMap;

use open3d::command::{
    Command, ConstructionOperation, ConstructionParameter, LinearExpression, ModelingCommand, ModelingResult,
};
use open3d::Project;

fn expr_parameter(name: &str) -> LinearExpression {
    LinearExpression { constant: 0.0, terms: BTreeMap::from([(name.to_owned(), 1.0)]) }
}

fn constant(value: f32) -> LinearExpression {
    LinearExpression { constant: value, terms: BTreeMap::new() }
}

fn define_panel(width: f32) -> Command {
    Command::Modeling(ModelingCommand::ConstructionDefine {
        name: "vent-panel".to_owned(),
        parameters: vec![ConstructionParameter { name: "width".to_owned(), value: width, min: 50.0, max: 200.0, unit: "mm".to_owned() }],
        operations: vec![
            ConstructionOperation::Box {
                size: [expr_parameter("width"), constant(80.0), constant(2.0)],
                center: [constant(0.0), constant(0.0), constant(0.0)],
            },
            ConstructionOperation::CutBoxThrough {
                axis: "z".to_owned(),
                min: [constant(-10.0), constant(-5.0)],
                max: [constant(10.0), constant(5.0)],
            },
        ],
        local_origin: None,
        selection_sets: None,
    })
}

fn definition_of(result: &open3d::command::CommandResult) -> u32 {
    match result {
        open3d::command::CommandResult::Modeling(ModelingResult::ConstructionDefine(r)) => r.definition,
        other => panic!("unexpected result: {other:?}"),
    }
}

#[test]
fn construction_source_survives_save_and_parameter_change_is_persistent() {
    let mut project = Project::new();
    let applied = project.apply(&[define_panel(100.0)], None).expect("define panel");
    let definition = definition_of(&applied.results[0]);
    let preview = match &applied.results[0] {
        open3d::command::CommandResult::Modeling(ModelingResult::ConstructionDefine(r)) => r.preview.clone(),
        _ => unreachable!(),
    };
    assert!((preview.bounds.max[0] - 50.0).abs() < 1e-3, "{:?}", preview.bounds);
    assert!((preview.bounds.min[0] + 50.0).abs() < 1e-3, "{:?}", preview.bounds);

    let saved = project.save().expect("save construction project");
    assert!(saved.contains("\"construction\""), "construction source is persisted");
    assert!(saved.contains("\"width\""), "named parameter is persisted");

    let mut reopened = Project::open(&saved).expect("reopen construction project");
    let edited = reopened
        .apply(
            &[Command::Modeling(ModelingCommand::ConstructionSetParameter { definition, name: "width".to_owned(), value: 120.0 })],
            None,
        )
        .expect("change width");
    match &edited.results[0] {
        open3d::command::CommandResult::Modeling(ModelingResult::ConstructionSetParameter(r)) => {
            assert!((r.preview.bounds.min[0] + 60.0).abs() < 1e-3, "{:?}", r.preview.bounds);
            assert!((r.preview.bounds.max[0] - 60.0).abs() < 1e-3, "{:?}", r.preview.bounds);
            assert_eq!(r.parameters[0].value, 120.0);
        }
        other => panic!("unexpected result: {other:?}"),
    }
    let after_save = reopened.save().expect("save changed panel");
    assert!(after_save.contains("120.0"), "changed parameter is written to the source");

    let revision = reopened.revision().expect("revision");
    let refused = reopened.apply(
        &[Command::Modeling(ModelingCommand::ConstructionSetParameter { definition, name: "width".to_owned(), value: 20.0 })],
        None,
    );
    assert!(refused.is_err(), "out-of-range width is refused");
    assert_eq!(reopened.revision().expect("revision after refusal"), revision, "refusal writes nothing");

    // Dropping the source keeps the evaluated mesh as a static definition.
    let dropped = reopened
        .apply(&[Command::Modeling(ModelingCommand::ConstructionRemove { definition })], None)
        .expect("remove source");
    match &dropped.results[0] {
        open3d::command::CommandResult::Modeling(ModelingResult::ConstructionRemove(r)) => {
            assert!(r.removed);
            assert!((r.preview.bounds.max[0] - 60.0).abs() < 1e-3);
        }
        other => panic!("unexpected result: {other:?}"),
    }
    assert!(!reopened.save().expect("save static").contains("\"construction\""));
}