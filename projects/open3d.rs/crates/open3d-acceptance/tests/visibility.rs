//! 46-R2 transparent-policy acceptance: MASK boundary levels, zero-alpha ghosts,
//! OPAQUE alpha ignore and BLEND layering.
//!
//! Every scene is synthetic: two twenty-millimetre quads on one orthographic
//! camera, flat lighting, hand-computed RGB readings. No reference model, GLB or
//! texture asset is required. These cases pin the contract the R1/R2 authority
//! frame must satisfy; the numbers come from the task book §46-R2.

use geometry::Affine3;
use media_image::DecodeLimits;
use media_mesh::{MaterialAlphaMode, Mesh, MeshDocument};
use media_viewport::{Camera, Pass, ReviewOptions, Shade};
use open3d::document::style::Styling;
use open3d::review::{PickRequest, PickResult, RenderRequest, RenderResult, pick_styled, render_styled};

const WIDTH: u32 = 40;
const HEIGHT: u32 = 40;
const CENTER_X: u32 = 20;
const CENTER_Y: u32 = 20;
const BACKGROUND: [u8; 3] = [10, 20, 30];

fn camera() -> Camera {
    Camera::orthographic([0.0, 0.0, 500.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 20.0).expect("a camera")
}

fn quad(material: u16) -> Mesh {
    let mut mesh = Mesh::default();
    let bl = mesh.add_vertex([-10.0, -10.0, 0.0]);
    let br = mesh.add_vertex([10.0, -10.0, 0.0]);
    let tr = mesh.add_vertex([10.0, 10.0, 0.0]);
    let tl = mesh.add_vertex([-10.0, 10.0, 0.0]);
    let face = mesh.add_face(&[bl, br, tr, tl]).expect("a quad");
    mesh.set_material(face, material).expect("face material");
    mesh
}

fn surface(doc: &mut MeshDocument, slot: u16, mode: MaterialAlphaMode, alpha: f32, cutoff: f32, rgb: [f32; 3]) {
    doc.set_material_surface(slot, mode, cutoff, false).expect("surface");
    doc.set_material_base_factor(slot, Some([rgb[0], rgb[1], rgb[2], alpha])).expect("base factor");
}

/// One red near quad at z=100 over a blue opaque far quad at z=0.
fn two_layer(near_mode: MaterialAlphaMode, near_alpha: f32, near_cutoff: f32) -> (MeshDocument, u32, u32) {
    let mut doc = MeshDocument::new();
    let near_slot = doc.add_material("near", "#ff0000").expect("near slot");
    let far_slot = doc.add_material("far", "#0000ff").expect("far slot");
    surface(&mut doc, near_slot, near_mode, near_alpha, near_cutoff, [1.0, 0.0, 0.0]);
    surface(&mut doc, far_slot, MaterialAlphaMode::Opaque, 1.0, 0.5, [0.0, 0.0, 1.0]);
    let near_def = doc.add_definition("near", quad(near_slot)).expect("near definition");
    let far_def = doc.add_definition("far", quad(far_slot)).expect("far definition");
    let near = doc.add_object("near", near_def, Affine3::translate([0.0, 0.0, 100.0])).expect("near object");
    let far = doc.add_object("far", far_def, Affine3::translate([0.0, 0.0, 0.0])).expect("far object");
    (doc, near.0, far.0)
}

/// A single red quad, so an empty pixel reads the background.
fn single_layer(mode: MaterialAlphaMode, alpha: f32, cutoff: f32) -> MeshDocument {
    let mut doc = MeshDocument::new();
    let slot = doc.add_material("red", "#ff0000").expect("slot");
    surface(&mut doc, slot, mode, alpha, cutoff, [1.0, 0.0, 0.0]);
    let def = doc.add_definition("red", quad(slot)).expect("definition");
    doc.add_object("red", def, Affine3::translate([0.0, 0.0, 100.0])).expect("object");
    doc
}

fn request(passes: Vec<Pass>) -> RenderRequest {
    RenderRequest {
        camera: camera(),
        width: WIDTH,
        height: HEIGHT,
        pose: None,
        clip: None,
        options: ReviewOptions {
            passes,
            shade: Shade { background: BACKGROUND, light: [0.0, 0.0, 1.0], ambient: 1.0, ..Shade::default() },
            ..ReviewOptions::default()
        },
    }
}

fn render(doc: &MeshDocument, passes: Vec<Pass>) -> RenderResult {
    render_styled(doc, &Styling::default(), &request(passes)).expect("a render")
}

fn pick(doc: &MeshDocument) -> PickResult {
    pick_styled(
        doc,
        &Styling::default(),
        &PickRequest { camera: camera(), width: WIDTH, height: HEIGHT, x: CENTER_X, y: CENTER_Y, pose: None, clip: None },
    )
    .expect("a pick")
}

struct Image {
    rgba: Vec<u8>,
}

fn png<'a>(result: &'a RenderResult, pass: &str) -> &'a [u8] {
    result
        .passes
        .iter()
        .find(|entry| open3d::review::pass_name(entry.pass) == pass)
        .unwrap_or_else(|| panic!("missing {pass} pass"))
        .png
        .as_slice()
}

fn decode(bytes: &[u8]) -> Image {
    let decoded = media_image::decode_png(bytes, DecodeLimits::pixel_budget(1 << 24)).expect("a valid png");
    Image { rgba: decoded.bitmap.rgba }
}

impl Image {
    fn pixel(&self, x: u32, y: u32) -> [u8; 3] {
        let offset = (y as usize * WIDTH as usize + x as usize) * 4;
        [self.rgba[offset], self.rgba[offset + 1], self.rgba[offset + 2]]
    }

    fn count_non_background(&self) -> usize {
        let mut count = 0;
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                if self.pixel(x, y) != BACKGROUND {
                    count += 1;
                }
            }
        }
        count
    }
}

#[test]
fn mask_045_five_levels_keep_or_discard_the_near_layer() {
    // MASK cutoff 0.45: alpha < cutoff discarded; alpha == cutoff kept.
    let cases: &[(f32, bool)] = &[
        (0.0, false),
        (0.44, false),
        (0.45, true),
        (0.46, true),
        (1.0, true),
    ];
    for &(alpha, keeps_near) in cases {
        let (doc, near, _far) = two_layer(MaterialAlphaMode::Mask, alpha, 0.45);
        let owns_near = pick(&doc).hit.as_ref().is_some_and(|hit| hit.object == near);
        assert_eq!(owns_near, keeps_near, "MASK alpha {alpha}: ownership");
        let image = decode(png(&render(&doc, vec![Pass::Material]), "material"));
        let center = image.pixel(CENTER_X, CENTER_Y);
        if keeps_near {
            assert!(center[0] > 150 && center[2] < 80, "alpha {alpha} keeps the red near layer: {center:?}");
        } else {
            assert!(center[2] > 150 && center[0] < 80, "alpha {alpha} discards to the blue far layer: {center:?}");
        }
    }
}

#[test]
fn zero_alpha_leaves_no_pixel_and_no_hit_for_default_and_explicit_cutoff() {
    for cutoff in [0.5, 0.45] {
        let masked = single_layer(MaterialAlphaMode::Mask, 0.0, cutoff);
        let mask_image = decode(png(&render(&masked, vec![Pass::Material]), "material"));
        assert_eq!(mask_image.count_non_background(), 0, "MASK cutoff {cutoff}: ghost pixels");
        assert!(pick(&masked).hit.is_none(), "MASK cutoff {cutoff}: ghost hit");
    }

    let blended = single_layer(MaterialAlphaMode::Blend, 0.0, 0.5);
    let blend_image = decode(png(&render(&blended, vec![Pass::Material]), "material"));
    assert_eq!(blend_image.count_non_background(), 0, "BLEND alpha 0: ghost pixels");
    assert!(pick(&blended).hit.is_none(), "BLEND alpha 0: ghost hit");
}

#[test]
fn opaque_ignores_the_base_color_alpha() {
    let (doc, near, _far) = two_layer(MaterialAlphaMode::Opaque, 0.05, 0.5);
    let hit = pick(&doc).hit.expect("the opaque near layer owns the pixel");
    assert_eq!(hit.object, near, "OPAQUE keeps the near placement");
    let image = decode(png(&render(&doc, vec![Pass::Material]), "material"));
    let center = image.pixel(CENTER_X, CENTER_Y);
    assert!(center[0] > 150 && center[2] < 80, "OPAQUE ignores alpha 0.05: {center:?}");
}

#[test]
fn blend_half_red_over_blue_matches_the_hand_mixed_pixel() {
    let (doc, _near, _far) = two_layer(MaterialAlphaMode::Blend, 0.5, 0.5);
    let image = decode(png(&render(&doc, vec![Pass::Material]), "material"));
    let center = image.pixel(CENTER_X, CENTER_Y);
    // Linear 0.5/0.5 mix of red and blue, then sRGB encode: each channel ~188.
    assert!((center[0] as i32 - 188).abs() <= 4, "red channel: {center:?}");
    assert!(center[1] < 10, "green channel stays dark: {center:?}");
    assert!((center[2] as i32 - 188).abs() <= 4, "blue channel: {center:?}");
}

#[test]
fn blend_reads_the_back_layer_not_the_background_whichever_order_was_submitted() {
    for near_first in [true, false] {
        let mut doc = MeshDocument::new();
        let near_slot = doc.add_material("near", "#ff0000").expect("near slot");
        let far_slot = doc.add_material("far", "#0000ff").expect("far slot");
        surface(&mut doc, near_slot, MaterialAlphaMode::Blend, 0.5, 0.5, [1.0, 0.0, 0.0]);
        surface(&mut doc, far_slot, MaterialAlphaMode::Opaque, 1.0, 0.5, [0.0, 0.0, 1.0]);
        let near_def = doc.add_definition("near", quad(near_slot)).expect("near definition");
        let far_def = doc.add_definition("far", quad(far_slot)).expect("far definition");
        if near_first {
            doc.add_object("near", near_def, Affine3::translate([0.0, 0.0, 100.0])).expect("near");
            doc.add_object("far", far_def, Affine3::translate([0.0, 0.0, 0.0])).expect("far");
        } else {
            doc.add_object("far", far_def, Affine3::translate([0.0, 0.0, 0.0])).expect("far");
            doc.add_object("near", near_def, Affine3::translate([0.0, 0.0, 100.0])).expect("near");
        }
        let image = decode(png(&render(&doc, vec![Pass::Material]), "material"));
        let center = image.pixel(CENTER_X, CENTER_Y);
        assert!(center[2] > 60, "submission order {near_first}: blends over the back layer, not background: {center:?}");
    }
}
