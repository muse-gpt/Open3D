use media_mesh::{Mesh, MeshDocument};
use media_semantics::EvolutionStep;
use open3d_document::DocumentSession;

#[test]
fn open3d_evolution_is_explicit_replayable_and_undoable_without_touching_revision() {
    let mut session = DocumentSession::new();
    session
        .transact(None, |document: &mut MeshDocument| {
            let _ = document.add_definition("body", Mesh::boxy([4.0, 4.0, 4.0]))?;
            Ok(())
        })
        .expect("edit");
    let initial = session.run_state().expect("state").clone();
    let ticket = session.issue_ticket(&Default::default()).expect("ticket");
    assert_eq!(ticket.revision, 1);

    session.advance_evolution(EvolutionStep::AdvanceTime { to_millis: 250 }).expect("time");
    session.advance_evolution(EvolutionStep::SetWeight { channel: "morph/smile".to_owned(), value: 0.75 }).expect("weight");
    let state = session.run_state().expect("state").clone();
    assert_eq!(state.tick, 2);
    assert_eq!(state.time.millis(), 250);
    assert_eq!(state.weight("morph/smile"), 0.75);
    assert_eq!(session.revision().expect("revision"), 1, "运行状态推进不改文档修订");
    assert_eq!(session.issue_ticket(&Default::default()).expect("ticket").revision, 1);

    assert!(session.undo_evolution().expect("undo evolution"));
    assert_eq!(session.run_state().expect("state").tick, 1);
    assert_eq!(session.run_state().expect("state").weight("morph/smile"), 0.0);
    assert!(session.redo_evolution().expect("redo evolution"));
    assert_eq!(session.run_state().expect("state").weight("morph/smile"), 0.75);

    // 重复观察与读取不推进 tick。
    let _ = session.run_state().expect("read");
    assert_eq!(session.run_state().expect("read").tick, 2);

    session.close();
    assert!(session.run_state().is_err());
    assert!(session.advance_evolution(EvolutionStep::AdvanceTime { to_millis: 300 }).is_err());
    assert_eq!(initial.tick, 0);
}