//! P2a/P2b shared garment fitting: two topologies, one pattern, derived fits.

use std::collections::BTreeMap;

use open3d::garment::{
    fit_garment, refit_garment, AnchorRule, BodyFamily, BodyMap, FitRegion, ForbiddenZone, GarmentPattern, MeasurementScale,
    RegionSample,
};
use open3d::garment_geometry::{fit_garment_mesh, GarmentMeshSource, GarmentMeshVertex};

const IDENTITY: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

fn region(anchor: [f32; 3], radius_mm: f32) -> RegionSample {
    RegionSample { anchor, axes: IDENTITY, radius_mm }
}

fn family() -> BodyFamily {
    BodyFamily {
        id: "humanoid.v1".into(),
        interface_version: 1,
        regions: vec![
            "collar".into(),
            "shoulder.L".into(),
            "shoulder.R".into(),
            "armhole.L".into(),
            "armhole.R".into(),
            "cuff.L".into(),
            "cuff.R".into(),
            "chest".into(),
            "back".into(),
            "waist".into(),
        ],
        measurement_bounds: BTreeMap::from([("shoulderWidth".into(), (240.0, 400.0)), ("chestWidth".into(), (150.0, 260.0))]),
        forbidden_measurements: vec![ForbiddenZone {
            a: "shoulderWidth".into(),
            a_range: (360.0, 400.0),
            b: "chestWidth".into(),
            b_range: (150.0, 190.0),
            reason: "wide shoulders with a narrow chest exceed the armhole range".into(),
        }],
    }
}

fn body(topology: &str, vertex_count: usize, shoulder_width: f32, chest_width: f32) -> BodyMap {
    BodyMap {
        topology: topology.into(),
        revision: "1".into(),
        vertex_count,
        regions: BTreeMap::from([
            ("collar".into(), region([0.0, 160.0, 5.0], 45.0)),
            ("shoulder.L".into(), region([shoulder_width / 2.0, 150.0, 0.0], 35.0)),
            ("shoulder.R".into(), region([-shoulder_width / 2.0, 150.0, 0.0], 35.0)),
            ("armhole.L".into(), region([120.0, 130.0, 0.0], 40.0)),
            ("armhole.R".into(), region([-120.0, 130.0, 0.0], 40.0)),
            ("cuff.L".into(), region([170.0, 60.0, 0.0], 30.0)),
            ("cuff.R".into(), region([-170.0, 60.0, 0.0], 30.0)),
            ("chest".into(), region([0.0, 125.0, 12.0], chest_width / 2.0)),
            ("back".into(), region([0.0, 125.0, -12.0], chest_width / 2.0)),
            ("waist".into(), region([0.0, 85.0, 4.0], 90.0)),
        ]),
        measurements: BTreeMap::from([("shoulderWidth".into(), shoulder_width), ("chestWidth".into(), chest_width)]),
    }
}

fn coat() -> GarmentPattern {
    GarmentPattern {
        id: "garments/short-coat".into(),
        revision: "3".into(),
        interface_version: 1,
        anchors: vec![
            AnchorRule { name: "collar".into(), region: "collar".into(), offset_mm: [0.0, 0.0, 2.0], scale_by: None },
            AnchorRule {
                name: "strap.L".into(),
                region: "collar".into(),
                offset_mm: [50.0, 0.0, 4.0],
                scale_by: Some(MeasurementScale { measurement: "shoulderWidth".into(), baseline: 300.0, axis: 0 }),
            },
            AnchorRule {
                name: "strap.R".into(),
                region: "collar".into(),
                offset_mm: [-50.0, 0.0, 4.0],
                scale_by: Some(MeasurementScale { measurement: "shoulderWidth".into(), baseline: 300.0, axis: 0 }),
            },
            AnchorRule { name: "cuff.L".into(), region: "cuff.L".into(), offset_mm: [0.0, 0.0, 0.0], scale_by: None },
        ],
        fit_regions: vec![FitRegion {
            region: "chest".into(),
            ease_mm: 4.0,
            thickness_mm: 2.0,
            inner_range_mm: None,
            order: 1,
        }],
        occupies: vec!["torso.outer".into()],
    }
}

#[test]
fn one_garment_source_fits_two_different_topologies_and_a_third_identity_without_copies() {
    let family = family();
    let pattern = coat();
    let source_snapshot = pattern.clone();
    let body_a = body("topology-a", 1200, 300.0, 200.0);
    let mut body_b = body("topology-b", 2400, 300.0, 200.0);
    body_b.regions.get_mut("cuff.L").expect("cuff").anchor = [165.0, 62.0, -2.0];
    body_b.revision = "7".into();

    let fit_a = fit_garment(&family, &body_a, &pattern).expect("fit A");
    let fit_b = fit_garment(&family, &body_b, &pattern).expect("fit B");
    assert_eq!(fit_a.pattern, fit_b.pattern, "both fits share one garment source");
    assert_eq!(fit_a.pattern_revision, pattern.revision);
    assert_ne!(fit_a.topology, fit_b.topology, "each fit records its own topology");
    assert_eq!(fit_a.anchors[3].point, [170.0, 60.0, 0.0]);
    assert_eq!(fit_b.anchors[3].point, [165.0, 62.0, -2.0], "the B topology maps its own cuff region");

    // A third identity using either topology gets a derived fit without
    // touching the garment source.
    let third = fit_garment(&family, &body_b, &pattern).expect("third identity");
    assert_eq!(third, fit_b);
    assert_eq!(pattern, source_snapshot, "fitting never rewrites the garment source");
}

#[test]
fn shoulder_width_measurements_refit_derived_anchors_and_respect_joint_zones() {
    let family = family();
    let pattern = coat();
    let low = fit_garment(&family, &body("topology-a", 1200, 240.0, 200.0), &pattern).expect("low");
    let mid = fit_garment(&family, &body("topology-a", 1200, 300.0, 200.0), &pattern).expect("mid");
    let high = fit_garment(&family, &body("topology-a", 1200, 360.0, 200.0), &pattern).expect("high");
    let near = |actual: f32, expected: f32| assert!((actual - expected).abs() < 1e-4, "{actual} vs {expected}");
    near(low.anchors[1].point[0], 40.0);
    near(mid.anchors[1].point[0], 50.0);
    near(high.anchors[1].point[0], 60.0);
    near(low.anchors[2].point[0], -40.0);
    near(high.anchors[2].point[0], -60.0);

    // A legal shoulder value with a narrow chest enters the joint forbidden zone.
    let error = fit_garment(&family, &body("topology-a", 1200, 380.0, 170.0), &pattern).expect_err("forbidden zone");
    assert!(error.message.contains("jointly forbidden zone"), "{}", error.message);
    assert!(error.context().iter().any(|(key, value)| *key == "measurement" && value == "shoulderWidth"));

    // Outside the family measurement bounds is refused.
    let error = fit_garment(&family, &body("topology-a", 1200, 420.0, 200.0), &pattern).expect_err("out of bounds");
    assert!(error.message.contains("shoulderWidth"), "{}", error.message);
}

#[test]
fn wear_then_edit_and_edit_then_wear_reach_the_same_derived_fit() {
    let family = family();
    let pattern = coat();
    let before = body("topology-a", 1200, 300.0, 200.0);
    let mut after = before.clone();
    after.measurements.insert("shoulderWidth".into(), 350.0);
    after.regions.get_mut("shoulder.L").expect("shoulder").anchor[0] = 175.0;
    after.regions.get_mut("shoulder.R").expect("shoulder").anchor[0] = -175.0;

    let worn_then_edited = fit_garment(&family, &before, &pattern).expect("initial fit");
    let refit = refit_garment(&family, &after, &pattern, &worn_then_edited).expect("refit");
    let edited_then_worn = fit_garment(&family, &after, &pattern).expect("direct fit");
    assert_eq!(refit, edited_then_worn, "both operation orders converge on one derived state");
    assert_eq!(refit.anchors[1].point[0], 50.0 * 350.0 / 300.0);
    assert_eq!(refit.regions[0].inner_mm, 104.0, "chest radius 100 plus 4 mm ease");
    assert_eq!(refit.regions[0].outer_mm, 106.0);

    // Fitting a different pattern revision through an old fitted result is refused.
    let mut revised = pattern.clone();
    revised.revision = "4".into();
    let error = refit_garment(&family, &after, &revised, &worn_then_edited).expect_err("stale pattern");
    assert!(error.message.contains("revision"), "{}", error.message);
}

#[test]
fn missing_measurements_ambiguous_layers_and_degenerate_regions_are_refused() {
    let family = family();
    let pattern = coat();

    let mut no_measurement = body("topology-a", 1200, 300.0, 200.0);
    no_measurement.measurements.remove("shoulderWidth");
    let error = fit_garment(&family, &no_measurement, &pattern).expect_err("missing measurement");
    assert!(error.message.contains("missing body measurement `shoulderWidth`"), "{}", error.message);
    assert!(error.context().iter().any(|(key, value)| *key == "measurement" && value == "shoulderWidth"));

    let mut duplicate_order = pattern.clone();
    duplicate_order.fit_regions.push(duplicate_order.fit_regions[0].clone());
    let error = fit_garment(&family, &body("topology-a", 1200, 300.0, 200.0), &duplicate_order).expect_err("same-layer ambiguity");
    assert!(error.message.contains("duplicate layer order 1"), "{}", error.message);
    assert!(error.context().iter().any(|(key, value)| *key == "order" && value == "1"));

    let mut duplicate_anchor = pattern.clone();
    duplicate_anchor.anchors.push(duplicate_anchor.anchors[0].clone());
    let error = fit_garment(&family, &body("topology-a", 1200, 300.0, 200.0), &duplicate_anchor).expect_err("duplicate anchor");
    assert!(error.message.contains("duplicate anchor `collar`"), "{}", error.message);

    let mut degenerate = body("topology-a", 1200, 300.0, 200.0);
    degenerate.regions.get_mut("chest").expect("chest").radius_mm = 0.0;
    let error = fit_garment(&family, &degenerate, &pattern).expect_err("degenerate region");
    assert!(error.message.contains("degenerate"), "{}", error.message);
    assert!(error.context().iter().any(|(key, value)| *key == "region" && value == "chest"));
    let mut collapsed = body("topology-a", 1200, 300.0, 200.0);
    collapsed.regions.get_mut("chest").expect("chest").axes = [[1.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
    let error = fit_garment(&family, &collapsed, &pattern).expect_err("dependent axes");
    assert!(error.message.contains("degenerate"), "{}", error.message);

    let vertex = |anchor: Option<&str>, region: Option<&str>| GarmentMeshVertex {
        anchor: anchor.map(str::to_owned),
        region: region.map(str::to_owned),
        local: [0.0, 0.0, 0.0],
        order: None,
        inner: false,
    };
    let source = |vertices: Vec<GarmentMeshVertex>, triangles: Vec<[u32; 3]>| GarmentMeshSource {
        id: "garments/test".into(),
        revision: "1".into(),
        interface_version: 1,
        vertices,
        triangles,
    };
    let body_a = body("topology-a", 1200, 300.0, 200.0);
    let both = source(vec![vertex(Some("collar"), Some("chest"))], vec![]);
    let error = fit_garment_mesh(&family, &body_a, &pattern, &both).expect_err("both bindings");
    assert!(error.message.contains("both an anchor and a region"), "{}", error.message);
    let degenerate_triangle = source(vec![vertex(Some("collar"), None), vertex(Some("cuff.L"), None)], vec![[0, 0, 1]]);
    let error = fit_garment_mesh(&family, &body_a, &pattern, &degenerate_triangle).expect_err("degenerate triangle");
    assert!(error.message.contains("degenerate"), "{}", error.message);
}

#[test]
fn layered_envelopes_follow_the_declared_thickness_formula() {
    let family = family();
    let body = body("topology-a", 1200, 300.0, 200.0);
    let mut inner = coat();
    inner.id = "garments/inner".into();
    inner.fit_regions = vec![FitRegion {
        region: "chest".into(),
        ease_mm: 2.0,
        thickness_mm: 1.0,
        inner_range_mm: None,
        order: 1,
    }];
    let outer = coat();
    let fit_inner = fit_garment(&family, &body, &inner).expect("inner");
    let fit_outer_alone = fit_garment(&family, &body, &outer).expect("outer alone");
    assert_eq!(fit_inner.regions[0].outer_mm, 103.0);
    assert_eq!(fit_outer_alone.regions[0].inner_mm, 104.0, "without the inner shirt the coat starts at 104 mm");
    assert_eq!(fit_outer_alone.regions[0].outer_mm, 106.0);
}
