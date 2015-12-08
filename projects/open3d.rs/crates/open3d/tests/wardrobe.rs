//! P1b wardrobe rules over capability lists: the five acceptance examples.

use std::collections::BTreeMap;

use open3d::wardrobe::{
    apply_outfit, evaluate_outfit, Capability, Catalog, Evidence, FitSpec, Garment, InteractionRule, Outfit, WearStatus,
};

fn catalog() -> Catalog {
    let mut catalog = Catalog {
        body_capabilities: vec![Capability::new("shoulder", 1), Capability::new("hip", 1)],
        ..Catalog::default()
    };
    catalog.body_radius_mm.insert("torso".into(), 100.0);

    let mut hair_long = Garment::new("hair.long", "1");
    hair_long.covers = vec!["head".into()];
    hair_long.fit = Some(FitSpec { region: "torso".into(), order: 0, inner_gap_mm: 0.0, thickness_mm: 0.0, inner_range_mm: None });
    // Hair is not on the torso; only gives it face/neck coverage for the pair test.
    hair_long.fit = None;

    let mut collar = Garment::new("collar.high", "1");
    collar.requires = vec![Capability::new("shoulder", 1)];
    collar.covers = vec!["neck".into()];

    let mut hair_fluffy = Garment::new("hair.fluffy", "1");
    hair_fluffy.alternatives = vec!["hair.fluffy.tucked".into()];
    let mut hair_tucked = Garment::new("hair.fluffy.tucked", "1");
    hair_tucked.variant_of = Some("hair.fluffy".into());
    hair_tucked.variant_requires = vec!["hat".into()];
    hair_tucked.provides = vec![Capability::new("head.under-hat", 1)];
    let mut hat = Garment::new("hat", "1");
    hat.requires = vec![Capability::new("head.under-hat", 1)];

    let mut coat_sealed = Garment::new("coat.sealed", "1");
    coat_sealed.requires = vec![Capability::new("shoulder", 1)];
    coat_sealed.occupies = vec!["torso.upper".into()];
    coat_sealed.blocks = vec!["back.wing-root".into()];
    coat_sealed.alternatives = vec!["coat.open-back".into()];
    coat_sealed.fit = Some(FitSpec {
        region: "torso".into(),
        order: 2,
        inner_gap_mm: 4.0,
        thickness_mm: 2.0,
        inner_range_mm: None,
    });
    let mut coat_open = Garment::new("coat.open-back", "1");
    coat_open.variant_of = Some("coat.sealed".into());
    coat_open.requires = vec![Capability::new("shoulder", 1)];
    coat_open.occupies = vec!["torso.upper".into()];
    coat_open.covers = vec!["torso.upper".into()];
    let mut wing = Garment::new("wing", "1");
    wing.needs_free = vec!["back.wing-root".into()];

    let mut dress = Garment::new("dress", "1");
    dress.occupies = vec!["torso.upper".into(), "torso.lower".into()];
    let mut top = Garment::new("top", "1");
    top.occupies = vec!["torso.upper".into()];

    let mut shirt = Garment::new("shirt", "1");
    shirt.fit = Some(FitSpec {
        region: "torso".into(),
        order: 1,
        inner_gap_mm: 2.0,
        thickness_mm: 1.0,
        inner_range_mm: None,
    });
    shirt.covers = vec!["torso.inner".into()];
    let mut shirt_thick = Garment::new("shirt.thick", "1");
    shirt_thick.variant_of = Some("shirt".into());
    shirt_thick.fit = Some(FitSpec {
        region: "torso".into(),
        order: 1,
        inner_gap_mm: 2.0,
        thickness_mm: 3.0,
        inner_range_mm: None,
    });

    let mut strap = Garment::new("strap", "1");
    strap.fit = Some(FitSpec {
        region: "torso".into(),
        order: 3,
        inner_gap_mm: 0.0,
        thickness_mm: 2.0,
        inner_range_mm: Some((100.0, 110.0)),
    });

    for garment in [
        hair_long,
        collar,
        hair_fluffy,
        hair_tucked,
        hat,
        coat_sealed,
        coat_open,
        wing,
        dress,
        top,
        shirt,
        shirt_thick,
        strap,
    ] {
        catalog.add(garment);
    }
    catalog.interactions.push(InteractionRule {
        a: "hair.long".into(),
        b: "collar.high".into(),
        regions: vec!["nape".into()],
        actions: vec!["turn-head".into()],
    });
    catalog
}

fn worn(items: &[&str]) -> Outfit {
    Outfit { worn: items.iter().map(|item| (*item).to_owned()).collect(), ..Outfit::default() }
}

#[test]
fn hair_and_high_collar_are_pending_until_turn_head_evidence_exists() {
    let catalog = catalog();
    let outfit = worn(&["hair.long", "collar.high"]);
    let report = evaluate_outfit(&outfit, &catalog).expect("evaluated");
    assert_eq!(report.status, WearStatus::Pending);
    let diagnostic = report.diagnostics.iter().find(|entry| entry.code == "missing-combination-evidence").expect("pending diagnostic");
    assert_eq!(diagnostic.region.as_deref(), Some("nape"));
    assert_eq!(diagnostic.actions, ["turn-head"]);
    let mut catalog_with_evidence = catalog.clone();
    catalog_with_evidence.evidence.push(Evidence {
        items: vec!["collar.high".into(), "hair.long".into()],
        revisions: BTreeMap::from([("hair.long".into(), "1".into()), ("collar.high".into(), "1".into())]),
        actions: vec!["turn-head".into()],
        regions: vec!["nape".into()],
    });
    let verified = evaluate_outfit(&outfit, &catalog_with_evidence).expect("evaluated");
    assert_eq!(verified.status, WearStatus::Verified);
}

#[test]
fn a_tucked_variant_is_scoped_to_the_hat_and_removing_it_restores_the_source_hair() {
    let catalog = catalog();
    let base = worn(&["hair.fluffy", "hat"]);
    let report = evaluate_outfit(&base, &catalog).expect("evaluated");
    assert_eq!(report.status, WearStatus::Incompatible);
    let diagnostic = report.diagnostics.iter().find(|entry| entry.code == "missing-capability").expect("capability diagnostic");
    assert!(diagnostic.alternatives.contains(&"hair.fluffy.tucked".to_owned()));
    assert_eq!(catalog.garments["hair.fluffy"].revision, "1", "source hair is never rewritten");

    let mut tucked = base.clone();
    tucked.variants.insert("hair.fluffy".into(), "hair.fluffy.tucked".into());
    let accepted = evaluate_outfit(&tucked, &catalog).expect("evaluated");
    assert_eq!(accepted.status, WearStatus::Verified);
    assert!(accepted.active.contains(&"hair.fluffy.tucked".to_owned()));
    assert!(!accepted.active.contains(&"hair.fluffy".to_owned()));

    let mut hat_removed = tucked.clone();
    hat_removed.worn.remove("hat");
    let restored = evaluate_outfit(&hat_removed, &catalog).expect("evaluated");
    assert_eq!(restored.status, WearStatus::Verified);
    assert!(restored.active.contains(&"hair.fluffy".to_owned()), "removing the hat restores the source hair");
    assert!(!restored.active.contains(&"hair.fluffy.tucked".to_owned()));
}

#[test]
fn a_sealed_back_offers_the_open_back_alternative_and_wing_occupies_the_same_change() {
    let catalog = catalog();
    let outfit = worn(&["coat.sealed", "wing"]);
    let report = evaluate_outfit(&outfit, &catalog).expect("evaluated");
    assert_eq!(report.status, WearStatus::Incompatible);
    let diagnostic = report.diagnostics.iter().find(|entry| entry.code == "blocked-region").expect("blocked diagnostic");
    assert_eq!(diagnostic.region.as_deref(), Some("back.wing-root"));
    assert_eq!(diagnostic.alternatives, ["coat.open-back"]);

    // Choosing the open-back variant replaces the coat in the same accepted step.
    let commit = apply_outfit(&outfit, &catalog, |next| {
        next.variants.insert("coat.sealed".into(), "coat.open-back".into());
    })
    .expect("applied");
    assert!(commit.accepted);
    assert_eq!(commit.undo_steps, 1);
    assert_eq!(commit.status, WearStatus::Verified);
    assert!(commit.report.active.contains(&"coat.open-back".to_owned()));
    assert!(commit.report.active.contains(&"wing".to_owned()));

    // Without a variant the original outfit stays whole.
    let refused = apply_outfit(&outfit, &catalog, |next| {
        next.worn.insert("hat".into());
    })
    .expect("evaluated");
    assert!(!refused.accepted);
    assert_eq!(refused.undo_steps, 0);
    assert_eq!(refused.outfit, outfit);
}

#[test]
fn a_locked_top_is_never_replaced_automatically_by_a_dress() {
    let catalog = catalog();
    let mut outfit = worn(&["top"]);
    outfit.locked.insert("top".into());
    let mut target = worn(&["dress", "top"]);
    target.locked.insert("top".into());
    let report = evaluate_outfit(&target, &catalog).expect("evaluated");
    assert_eq!(report.status, WearStatus::Incompatible);
    let locked = report.diagnostics.iter().find(|entry| entry.code == "locked-occupancy").expect("locked diagnostic");
    assert_eq!(locked.locked_by, ["top"]);
    assert!(locked.alternatives.is_empty(), "a locked item is not silently replaced");

    let commit = apply_outfit(&outfit, &catalog, |next| {
        next.worn.insert("dress".into());
    })
    .expect("evaluated");
    assert!(!commit.accepted);
    assert_eq!(commit.outfit, outfit);
    assert_eq!(commit.undo_steps, 0);

    let unlocked = apply_outfit(&commit.outfit, &catalog, |next| {
        next.locked.clear();
        next.worn.remove("top");
        next.worn.insert("dress".into());
    })
    .expect("applied");
    assert!(unlocked.accepted);
    assert_eq!(unlocked.undo_steps, 1);
    assert_eq!(unlocked.status, WearStatus::Verified);
}

#[test]
fn missing_sources_and_reverting_to_the_original_set_are_explicit() {
    let catalog = catalog();
    let original = worn(&["shirt", "coat.sealed"]);
    let missing = worn(&["shirt", "ghost"]);
    let error = evaluate_outfit(&missing, &catalog).expect_err("missing garment source is refused");
    assert!(error.to_string().contains("ghost"), "{error}");

    let bad_variant = Outfit {
        worn: ["coat.sealed".into()].into_iter().collect(),
        variants: BTreeMap::from([("coat.sealed".into(), "ghost.variant".into())]),
        ..Outfit::default()
    };
    let error = evaluate_outfit(&bad_variant, &catalog).expect_err("missing variant source is refused");
    assert!(error.to_string().contains("ghost.variant"), "{error}");
    let mismatched = Outfit {
        worn: ["shirt".into()].into_iter().collect(),
        variants: BTreeMap::from([("shirt".into(), "coat.open-back".into())]),
        ..Outfit::default()
    };
    let error = evaluate_outfit(&mismatched, &catalog).expect_err("wrong base variant is refused");
    assert!(error.to_string().contains("does not belong"), "{error}");

    let applied = apply_outfit(&original, &catalog, |outfit| {
        outfit.variants.insert("coat.sealed".into(), "coat.open-back".into());
    })
    .expect("open-back variant accepted");
    assert!(applied.accepted);
    assert_eq!(applied.undo_steps, 1);
    assert_eq!(applied.outfit.variants.get("coat.sealed").map(String::as_str), Some("coat.open-back"));

    let reverted = apply_outfit(&applied.outfit, &catalog, |outfit| {
        outfit.variants.remove("coat.sealed");
    })
    .expect("reverted set accepted");
    assert!(reverted.accepted);
    assert_eq!(reverted.undo_steps, 1);
    assert_eq!(reverted.outfit, original, "reverting restores the exact original outfit");

    let pending = apply_outfit(&worn(&["hair.long"]), &catalog, |outfit| {
        outfit.worn.insert("collar.high".into());
    })
    .expect("pending combination accepted as draft");
    assert!(pending.accepted);
    assert_eq!(pending.status, WearStatus::Pending, "a pending draft is never reported as verified");
    assert_eq!(pending.outfit, worn(&["hair.long", "collar.high"]));
}

#[test]
fn changing_an_inner_shirt_refits_layers_and_rolls_the_whole_set_back_on_a_strap_range() {
    let catalog = catalog();
    let outfit = worn(&["shirt", "coat.sealed", "strap"]);
    let base = evaluate_outfit(&outfit, &catalog).expect("evaluated");
    assert_eq!(base.status, WearStatus::Verified);
    // Body 100 + shirt gap 2 + thickness 1 -> 103; coat gap 4 -> inner 107, outer 109.
    assert!((base.envelopes_mm["torso"] - 111.0).abs() < 1e-4, "{:?}", base.envelopes_mm);
    assert!((base.envelopes_mm["torso"] - 100.0 - 2.0 - 1.0 - 4.0 - 2.0 - 0.0 - 2.0).abs() < 1e-4);

    // A thicker inner shirt pushes the strap past its valid range; refuse whole.
    let refused = apply_outfit(&outfit, &catalog, |next| {
        next.variants.insert("shirt".into(), "shirt.thick".into());
    })
    .expect("evaluated");
    assert!(!refused.accepted, "the whole outfit rolls back");
    assert_eq!(refused.undo_steps, 0);
    assert_eq!(refused.outfit, outfit, "no partial inner-shirt replacement survives");
    let range = refused.diagnostics.iter().find(|entry| entry.code == "fit-range").expect("fit diagnostic");
    assert_eq!(range.region.as_deref(), Some("torso"));
    assert_eq!(range.range_mm, Some((100.0, 110.0)));
    assert!(range.actual_mm.expect("observed") > 110.0);
}
