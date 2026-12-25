use geometry::Affine3;
use media_mesh::{Mesh, MeshDocument};
use open3d_document::{DocumentSession, SceneSemantics};

fn document_with_two_definitions() -> (MeshDocument, media_mesh::DefinitionId, media_mesh::DefinitionId) {
    let mut document = MeshDocument::new();
    let body = document.add_definition("body", Mesh::boxy([10.0, 10.0, 10.0])).expect("body");
    let alt = document.add_definition("alt", Mesh::boxy([20.0, 20.0, 20.0])).expect("alt");
    (document, body, alt)
}

#[test]
fn shared_definition_rebind_of_a_leaves_b_unchanged() {
    let (mut document, body, alt) = document_with_two_definitions();
    let a = document.add_object("A", body, Affine3::IDENTITY).expect("A");
    let b = document.add_object("B", body, Affine3::IDENTITY).expect("B");
    let mut semantics = SceneSemantics::new();
    let use_a = semantics.bind_object(&document, a).expect("bind A");
    let use_b = semantics.bind_object(&document, b).expect("bind B");
    assert_ne!(use_a, use_b);
    assert_eq!(semantics.effective_definition(a).expect("A def"), body);
    assert_eq!(semantics.effective_definition(b).expect("B def"), body);

    semantics.rebind_object(&document, a, alt).expect("rebind A");
    assert_eq!(semantics.effective_definition(a).expect("A def"), alt);
    assert_eq!(semantics.effective_definition(b).expect("B def"), body, "B 仍指向旧定义");
    assert_eq!(
        semantics.use_record(b).expect("B record").definition.revision,
        media_semantics::DefinitionRevision::first(),
        "B 仍钉在首次发布的修订"
    );
    assert_eq!(document.object(a).expect("object A").definition, body, "A1 不改写领域 Object.definition");
}

#[test]
fn duplicate_object_gets_fresh_use_that_survives_source_rebind_and_removal_is_final() {
    let (mut document, body, alt) = document_with_two_definitions();
    let a = document.add_object("A", body, Affine3::IDENTITY).expect("A");
    let c = document.add_object("A copy", body, Affine3::IDENTITY).expect("copy");
    let mut semantics = SceneSemantics::new();
    let use_a = semantics.bind_object(&document, a).expect("bind A");
    let use_c = semantics.duplicate_for_object(a, c).expect("duplicate");
    assert!(use_c.get() > use_a.get());
    assert_eq!(
        semantics.use_record(a).unwrap().definition,
        semantics.use_record(c).unwrap().definition,
        "复制共享同一修订"
    );

    semantics.rebind_object(&document, a, alt).expect("rebind A");
    assert_eq!(semantics.effective_definition(c).expect("C def"), body);

    semantics.remove_object(c).expect("remove C");
    let d = document.add_object("D", body, Affine3::IDENTITY).expect("D");
    let use_d = semantics.bind_object(&document, d).expect("bind D");
    assert!(use_d.get() > use_c.get(), "删除后的使用身份不得复用");
    assert!(semantics.effective_definition(c).is_err());
}

#[test]
fn identities_survive_session_save_and_reopen() {
    let mut session = DocumentSession::new();
    let (use_a, use_b, a, b, alt) = session
        .transact_semantic(None, |document, _, semantics| {
            let body = document.add_definition("body", Mesh::boxy([10.0, 10.0, 10.0]))?;
            let alt = document.add_definition("alt", Mesh::boxy([20.0, 20.0, 20.0]))?;
            let a = document.add_object("A", body, Affine3::IDENTITY)?;
            let b = document.add_object("B", body, Affine3::IDENTITY)?;
            let use_a = semantics.bind_object(document, a)?;
            let use_b = semantics.bind_object(document, b)?;
            Ok((use_a, use_b, a, b, alt))
        })
        .expect("transact")
        .result;

    let saved = session.save().expect("save");
    assert!(saved.contains("\"semantics\""), "身份扩展随文档保存");
    let mut reopened = DocumentSession::open(&saved).expect("reopen");
    let snapshot = reopened.snapshot().expect("snapshot");
    let (document, _, semantics) = snapshot.read_semantic().expect("read");
    assert_eq!(semantics.object_use(a), Some(use_a));
    assert_eq!(semantics.object_use(b), Some(use_b));
    assert_eq!(semantics.effective_definition(a).expect("A def").0, 0, "首份定义为 DefinitionId(0)");
    assert!(semantics.diagnose().is_clean());

    reopened
        .transact_semantic(Some(1), |document, _, semantics| semantics.rebind_object(document, a, alt))
        .expect("rebind through session");
    let snapshot = reopened.snapshot().expect("snapshot");
    assert_eq!(snapshot.read_semantic().expect("read").2.effective_definition(a).expect("A def"), alt);
}

#[test]
fn stale_revision_is_diagnosed_without_mutating_use() {
    let (mut document, body, _) = document_with_two_definitions();
    let a = document.add_object("A", body, Affine3::IDENTITY).expect("A");
    let mut semantics = SceneSemantics::new();
    semantics.bind_object(&document, a).expect("bind A");
    semantics.publish_definition(&document, body).expect("new revision");
    let report = semantics.diagnose();
    assert_eq!(report.stale().count(), 1);
    assert_eq!(semantics.effective_definition(a).expect("A def"), body);
}
#[test]
fn session_resolves_and_rebinds_through_use_table() {
    let mut session = DocumentSession::new();
    let (a, b, body, alt) = session
        .transact_semantic(None, |document, _, semantics| {
            let body = document.add_definition("body", Mesh::boxy([10.0, 10.0, 10.0]))?;
            let alt = document.add_definition("alt", Mesh::boxy([20.0, 20.0, 20.0]))?;
            let a = document.add_object("A", body, Affine3::IDENTITY)?;
            let b = document.add_object("B", body, Affine3::IDENTITY)?;
            semantics.bind_object(document, a)?;
            semantics.bind_object(document, b)?;
            Ok((a, b, body, alt))
        })
        .expect("seed")
        .result;
    assert_eq!(session.effective_definition(a).expect("A"), body);
    session.rebind_object(Some(1), a, alt).expect("rebind");
    assert_eq!(session.effective_definition(a).expect("A"), alt);
    assert_eq!(session.effective_definition(b).expect("B"), body);
    let resolved = session.resolved_objects().expect("resolved");
    assert_eq!(resolved.len(), 2);
    let snapshot = session.snapshot().expect("snapshot");
    let (document, _, _) = snapshot.read_semantic().expect("read");
    assert_eq!(document.object(a).expect("A").definition, body, "领域 Object.definition 仍保留源字段，读取以 resolved 路径为准");
}
