use std::collections::BTreeMap;

use media_mesh::{Mesh, MeshDocument};
use media_semantics::{ObservationRequest, ViewSpec};
use open3d_document::DocumentSession;

#[test]
fn ticket_pins_revision_and_session_lifecycle() {
    let mut session = DocumentSession::new();
    session
        .transact(None, |document: &mut MeshDocument| {
            let _ = document.add_definition("body", Mesh::boxy([1.0, 1.0, 1.0]))?;
            Ok(())
        })
        .expect("edit");
    let ticket = session.issue_ticket(&ObservationRequest::default()).expect("ticket");
    assert_eq!(ticket.revision, 1);

    let view_only = session
        .issue_ticket(&ObservationRequest { view: ViewSpec { lod: 2, ..ViewSpec::default() }, ..ObservationRequest::default() })
        .expect("view ticket");
    assert_eq!(view_only.revision, 1, "切换 LOD/视图不修改 revision");
    assert_eq!(session.revision().expect("revision"), 1);

    session
        .transact(Some(1), |document: &mut MeshDocument| {
            let _ = document.add_definition("alt", Mesh::boxy([2.0, 2.0, 2.0]))?;
            Ok(())
        })
        .expect("second edit");
    let err = session.bind_observation(ticket, BTreeMap::from([("color".to_owned(), "rgba")])).unwrap_err();
    assert!(err.message.contains("StaleRevision"), "旧修订票据失效: {}", err.message);

    let fresh = session.issue_ticket(&ObservationRequest::default()).expect("fresh");
    assert_eq!(fresh.revision, 2);
    let bound = session.bind_observation(fresh.clone(), BTreeMap::from([("color".to_owned(), "rgba")])).expect("bind");
    assert_eq!(bound.ticket, fresh);

    session.close();
    let err = session.bind_observation(fresh, BTreeMap::from([("color".to_owned(), "rgba")])).unwrap_err();
    assert!(err.message.to_lowercase().contains("closed"), "关闭后旧票据稳定失败: {}", err.message);
    assert!(session.issue_ticket(&ObservationRequest::default()).is_err());
}

#[test]
fn undo_redo_advances_tickets_and_snapshot_close_is_independent() {
    let mut session = DocumentSession::new();
    let ticket0 = session.issue_ticket(&ObservationRequest::default()).expect("t0");
    session
        .transact(None, |document: &mut MeshDocument| {
            let _ = document.add_definition("body", Mesh::boxy([1.0, 1.0, 1.0]))?;
            Ok(())
        })
        .expect("edit");
    let snapshot = session.snapshot().expect("snap");
    assert!(session.bind_observation(ticket0, BTreeMap::from([("color".to_owned(), 1_u8)])).is_err());
    session.undo(Some(1)).expect("undo");
    let ticket = session.issue_ticket(&ObservationRequest::default()).expect("ticket");
    assert_eq!(ticket.revision, session.revision().expect("rev"));
    snapshot.dispose();
    let err = snapshot.read_semantic().unwrap_err();
    assert!(err.message.contains("disposed"), "已释放快照稳定失败: {}", err.message);
}