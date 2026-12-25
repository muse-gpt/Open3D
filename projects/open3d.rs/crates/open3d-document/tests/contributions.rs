use media_semantics::TargetKey;
use open3d_document::style::{MaterialStylePatch, ShadingClass, Styling};
use open3d_document::SceneContributions;

#[test]
fn disabling_early_material_contribution_keeps_later_one_and_frozen_styling() {
    let mut contributions = SceneContributions::new();
    let class = contributions
        .add_material(0, MaterialStylePatch { class: Some(ShadingClass::Hair), ..MaterialStylePatch::default() })
        .expect("class patch");
    let rim = contributions
        .add_material(0, MaterialStylePatch { rim_strength: Some(0.77), ..MaterialStylePatch::default() })
        .expect("rim patch");

    let base = Styling::default();
    let (frozen, _) = contributions.apply(&base).expect("apply");
    assert_eq!(frozen.style_for(0).class, ShadingClass::Hair);
    assert!((frozen.style_for(0).rim_strength - 0.77).abs() < 1e-6);
    assert!(base.is_empty(), "冻结基样式不被改写");

    contributions.disable(class).expect("disable class");
    let (after, _) = contributions.apply(&base).expect("apply after disable");
    assert!((after.style_for(0).rim_strength - 0.77).abs() < 1e-6, "后续贡献仍生效");
    assert!((frozen.style_for(0).rim_strength - 0.77).abs() < 1e-6, "冻结副本保持原值");
    assert_eq!(frozen.style_for(0).class, ShadingClass::Hair);

    contributions.disable(rim).expect("disable rim");
    let (none, _) = contributions.apply(&base).expect("apply none");
    assert!((none.style_for(0).rim_strength - 0.77).abs() > 1e-6, "两条都停用后回到基样式");
}

#[test]
fn changed_contribution_only_impacts_its_target_and_rebind_moves_it() {
    let mut before = SceneContributions::new();
    let a = before.add_material(0, MaterialStylePatch { rim_strength: Some(0.5), ..MaterialStylePatch::default() }).expect("a");
    let _b = before
        .add_group_outline(3, "face", Some(Default::default()))
        .expect("group outline");

    let mut after = before.clone();
    after.disable(a).expect("disable");
    let impact = after.diff(&before);
    assert!(impact.contains_target(&TargetKey::try_new("material:0").unwrap()));
    assert!(!impact.contains_target(&TargetKey::try_new("definition:3/group:face").unwrap()));
    assert_eq!(impact.targets().count(), 1);

    let mut moved = before.clone();
    let old = moved.rebind(a, TargetKey::try_new("material:1").unwrap()).expect("rebind");
    assert_eq!(old.as_str(), "material:0");
    let (applied, impact) = moved.apply(&Styling::default()).expect("apply moved");
    assert!((applied.style_for(1).rim_strength - 0.5).abs() < 1e-6, "重绑后作用于新材质槽");
    assert!(impact.contains_target(&TargetKey::try_new("material:1").unwrap()));
    assert!(!impact.contains_target(&TargetKey::try_new("material:0").unwrap()));
}

#[test]
fn removed_material_contribution_restores_in_original_order() {
    let mut contributions = SceneContributions::new();
    let first = contributions.add_material(0, MaterialStylePatch { rim_strength: Some(0.25), ..MaterialStylePatch::default() }).expect("first");
    let second = contributions.add_material(0, MaterialStylePatch { rim_strength: Some(0.5), ..MaterialStylePatch::default() }).expect("second");
    let removed = contributions.remove(first).expect("remove");
    let (without, _) = contributions.apply(&Styling::default()).expect("apply without");
    assert!((without.style_for(0).rim_strength - 0.5).abs() < 1e-6);

    contributions.restore(removed).expect("restore");
    let (restored, _) = contributions.apply(&Styling::default()).expect("apply restored");
    assert!((restored.style_for(0).rim_strength - 0.5).abs() < 1e-6, "恢复后仍排在第二贡献之前");
    assert!(contributions.table().get(second).is_some());
}