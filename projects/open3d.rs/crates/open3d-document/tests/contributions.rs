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

#[test]
fn object_material_patch_isolates_one_instance_and_falls_back_to_the_slot() {
    let mut contributions = SceneContributions::new();
    let base = Styling::default();
    let slot_patch = MaterialStylePatch { rim_strength: Some(0.2), ..MaterialStylePatch::default() };
    let object_patch = MaterialStylePatch { rim_strength: Some(0.9), ..MaterialStylePatch::default() };
    contributions.add_material(0, slot_patch).expect("slot");
    let object = contributions.add_object_material(7, 0, object_patch).expect("object");

    let (applied, _) = contributions.apply(&base).expect("apply");
    assert!((applied.style_for(0).rim_strength - 0.2).abs() < 1e-6, "槽级样式保持共享");
    assert!((applied.object_style(7, 0).expect("object style").rim_strength - 0.9).abs() < 1e-6);
    assert!(applied.object_style(8, 0).is_none(), "另一个同定义实例不受影响");

    contributions.disable(object).expect("disable");
    let (disabled, _) = contributions.apply(&base).expect("apply disabled");
    assert!(disabled.object_style(7, 0).is_none(), "停用后回到共享槽样式");
}

#[test]
fn shared_surface_definition_round_trips_without_touching_legacy_documents() {
    use open3d_document::style::{Surface, SurfaceRegion, TextureUsageStyle};
    let mut styling = Styling::default();
    styling.surfaces.insert(
        "skin".into(),
        Surface {
            base_color: [0.8, 0.6, 0.5],
            roughness: 0.35,
            physical_specular: true,
            narrow_roughness: 0.08,
            narrow_weight: 0.6,
            diffuse_model: "soft".into(),
            scattering: 0.15,
            regions: vec![SurfaceRegion {
                name: "cheek".into(),
                gloss: Some(0.7),
                wetness: None,
                mask_usage: Some(TextureUsageStyle::Mask),
                mask_channel: Some('g'),
                base_color: Some([0.9, 0.8, 0.7]),
                roughness: Some(0.3),
                specular_scale: Some(1.5),
                narrow_roughness: Some(0.12),
                narrow_weight: Some(0.45),
                face_protection: Some(0.25),
                diffuse_tint: Some([1.0, 0.5, 0.25]),
                diffuse_normal_blend: Some(0.4),
                patch: Some("cheek-blush".into()),
            }],
        },
    );
    let json = styling.to_json_value();
    let back = Styling::from_json_value(&json).expect("surface decode");
    assert_eq!(back, styling);
    assert!(Styling::default().is_empty(), "no surface keeps legacy emptiness");

    styling.materials.insert(
        0,
        open3d_document::style::MaterialStyle { surface: Some("skin".into()), ..Default::default() },
    );
    let json = styling.to_json_value();
    let back = Styling::from_json_value(&json).expect("material surface decode");
    assert_eq!(back.materials.get(&0).and_then(|style| style.surface.as_deref()), Some("skin"));
    let resolved = back.style_for(0);
    assert!(resolved.physical_specular);
    assert_eq!(resolved.narrow_weight, 0.6);
    assert_eq!(resolved.narrow_roughness, 0.08);
}