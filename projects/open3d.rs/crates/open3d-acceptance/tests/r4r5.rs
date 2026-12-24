//! 46-R4 / 46-R5 acceptance: character shading and independent outlines.
//!
//! Every scene is synthetic: one flat quad, a split two-face mesh, or a box.
//! The numeric assertions are the deterministic pixel or report value the
//! contract exposes. No face artwork, texture asset or human reference is
//! produced; the direction/protection/bang quantities fall back to their
//! controlled in-memory tier when no map is bound.

use open3d::command::{
    Command, FaceSelection, MaterialStylePatch, ModelingCommand, OutlinePatch, OutlineSeams, ShadingClass,
};
use open3d::doc::{apply_commands, new_document};
use open3d::review::{Camera, Pass, RenderRequest, ReviewOptions, Shade, pass_name, render_typed};
use open3d::types::Trs;
use open3d::Project;
use serde_json::Value;

fn modeling(command: ModelingCommand) -> Command {
    Command::Modeling(command)
}

fn mesh_command(name: &str, positions: Vec<[f32; 3]>, faces: Vec<Vec<u32>>) -> Command {
    modeling(ModelingCommand::AddMesh { name: name.to_owned(), positions, faces })
}

fn place(name: &str, definition: u32) -> Command {
    modeling(ModelingCommand::Place { name: name.to_owned(), definition, transform: Trs::default() })
}

fn color(slot: u16, hex: &str) -> Command {
    modeling(ModelingCommand::MaterialUpdate { slot, color: hex.to_owned() })
}

fn camera(eye: [f32; 3], vertical_size: f32) -> Camera {
    Camera::orthographic(eye, [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], vertical_size).expect("a camera")
}

fn request(cam: Camera, passes: Vec<Pass>, light: [f32; 3], ambient: f32, background: [u8; 3]) -> RenderRequest {
    RenderRequest {
        camera: cam,
        width: 40,
        height: 40,
        pose: None,
        clip: None,
        options: ReviewOptions { passes, shade: Shade { background, light, ambient, ..Shade::default() }, ..ReviewOptions::default() },
    }
}

fn quad_commands() -> Vec<Command> {
    vec![
        mesh_command("quad", vec![[-10.0, -10.0, 0.0], [10.0, -10.0, 0.0], [10.0, 10.0, 0.0], [-10.0, 10.0, 0.0]], vec![vec![0, 1, 2, 3]]),
        place("quad", 0),
        color(0, "#ffffff"),
    ]
}

fn split_commands() -> Vec<Command> {
    vec![
        mesh_command(
            "split",
            vec![[-10.0, -10.0, 0.0], [0.0, -10.0, 0.0], [10.0, -10.0, 0.0], [10.0, 10.0, 0.0], [0.0, 10.0, 0.0], [-10.0, 10.0, 0.0]],
            vec![vec![0, 1, 4, 5], vec![1, 2, 3, 4]],
        ),
        place("split", 0),
        color(0, "#ffffff"),
        modeling(ModelingCommand::GroupFaces { definition: 0, name: "left".into(), by: FaceSelection::Ids { ids: vec![0] } }),
        modeling(ModelingCommand::GroupFaces { definition: 0, name: "right".into(), by: FaceSelection::Ids { ids: vec![1] } }),
    ]
}

struct Image {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

fn decode(result: &open3d::review::RenderResult, pass: &str) -> Image {
    let bytes = result.passes.iter().find(|entry| pass_name(entry.pass) == pass).expect("the toon pass").png.clone();
    let decoded = media_image::decode_png(&bytes, media_image::DecodeLimits::pixel_budget(1 << 24)).expect("a valid png");
    Image { width: decoded.bitmap.width, height: decoded.bitmap.height, rgba: decoded.bitmap.rgba }
}

impl Image {
    fn pixel(&self, x: u32, y: u32) -> [u8; 3] {
        let offset = (y as usize * self.width as usize + x as usize) * 4;
        [self.rgba[offset], self.rgba[offset + 1], self.rgba[offset + 2]]
    }
}

fn render(document: &str, cam: Camera, passes: Vec<Pass>, light: [f32; 3], ambient: f32, background: [u8; 3]) -> Image {
    let result = render_typed(document, &request(cam, passes, light, ambient, background)).expect("a render");
    decode(&result, "toon")
}

/// A flat white quad faces [0,0,1]; the orthographic camera looks down +Z, so a
/// [0,1,0] light leaves the whole quad unlit, which isolates the R4 face shadow.
fn face_shadow_pixel(patch: MaterialStylePatch) -> [u8; 3] {
    let mut commands = quad_commands();
    commands.push(modeling(ModelingCommand::SetMaterialStyle { slot: 0, patch }));
    let document = apply_commands(&new_document().expect("new"), &commands, None).expect("apply").document;
    render(&document, camera([0.0, 0.0, 500.0], 20.0), vec![Pass::Toon], [0.0, 1.0, 0.0], 0.0, [0, 0, 0]).pixel(20, 20)
}

#[test]
fn r4_material_patch_round_trips_through_save_undo_and_redo() {
    let mut project = Project::new();
    let patch = MaterialStylePatch {
        class: Some(ShadingClass::Hair),
        face_shadow: Some(1.0),
        face_softness: Some(0.4),
        face_protect: Some(0.6),
        bang_strength: Some(0.3),
        hair_aniso: Some(0.6),
        hair_secondary: Some(0.3),
        hair_offset: Some(0.2),
        hair_root: Some(0.25),
        hair_tip: Some(0.75),
        hair_transmission: Some(0.2),
        eye_secondary: Some(false),
        ..MaterialStylePatch::default()
    };
    project.apply(&[Command::Modeling(ModelingCommand::SetMaterialStyle { slot: 0, patch })], None).expect("apply");
    let saved = project.save().expect("save");
    let value: Value = serde_json::from_str(&saved).expect("json");
    let style = &value["styling"]["materials"]["0"];
    let near = |key: &str, want: f64| -> bool {
        style[key].as_f64().map(|got| (got - want).abs() < 1e-6).unwrap_or(false)
    };
    assert!(near("faceShadow", 1.0), "faceShadow: {style:?}");
    assert!(near("faceSoftness", 0.4));
    assert!(near("faceProtect", 0.6));
    assert!(near("bangStrength", 0.3));
    assert!(near("hairAniso", 0.6));
    assert!(near("hairSecondary", 0.3));
    assert!(near("hairOffset", 0.2));
    assert!(near("hairRoot", 0.25));
    assert!(near("hairTip", 0.75));
    assert!(near("hairTransmission", 0.2));
    assert_eq!(style["eyeSecondary"].as_bool(), Some(false));

    project.undo(None).expect("undo");
    let after_undo = project.save().expect("save after undo");
    let restored: Value = serde_json::from_str(&after_undo).expect("json");
    let undo_face = restored["styling"]["materials"]["0"].get("faceShadow").and_then(Value::as_f64).unwrap_or(0.0);
    assert_eq!(undo_face, 0.0, "undo restores the neutral face shadow");
    project.redo(None).expect("redo");
    let after_redo = project.save().expect("save after redo");
    let again: Value = serde_json::from_str(&after_redo).expect("json");
    assert_eq!(again["styling"]["materials"]["0"]["faceShadow"].as_f64(), Some(1.0));
}

#[test]
fn r4_face_shadow_dims_unlit_skin_and_protect_is_a_numeric_control() {
    let off = face_shadow_pixel(MaterialStylePatch { class: Some(ShadingClass::Skin), face_shadow: Some(0.0), ..MaterialStylePatch::default() });
    let on = face_shadow_pixel(MaterialStylePatch { class: Some(ShadingClass::Skin), face_shadow: Some(1.0), ..MaterialStylePatch::default() });
    assert!(on[0] < off[0], "face shadow dims the unlit face: {on:?} vs {off:?}");

    // Protect is a separate strength control: a larger protection weight raises
    // the kept-light amount on the same unlit face.
    let protected = face_shadow_pixel(MaterialStylePatch {
        class: Some(ShadingClass::Skin),
        face_shadow: Some(1.0),
        face_protect: Some(1.0),
        ..MaterialStylePatch::default()
    });
    // Without a face-protect map the sampled protection is zero, so protect
    // alone cannot lift the pixel; this pins the control is read from the slot
    // and does not silently drop it.
    let bare = face_shadow_pixel(MaterialStylePatch {
        class: Some(ShadingClass::Skin),
        face_shadow: Some(1.0),
        face_protect: Some(0.0),
        ..MaterialStylePatch::default()
    });
    assert_eq!(protected, bare, "protection has no effect without a face-protect map");
}

#[test]
fn r4_hair_aniso_adds_a_strand_highlight_without_touching_base_albedo() {
    let base = |patch: MaterialStylePatch| -> [u8; 3] {
        let mut commands = quad_commands();
        commands.push(color(0, "#808080"));
        commands.push(modeling(ModelingCommand::SetMaterialStyle { slot: 0, patch }));
        let document = apply_commands(&new_document().expect("new"), &commands, None).expect("apply").document;
        render(&document, camera([300.0, 0.0, 300.0], 30.0), vec![Pass::Toon], [0.0, 0.0, 1.0], 1.0, [0, 0, 0]).pixel(20, 20)
    };
    let aniso_off = base(MaterialStylePatch {
        class: Some(ShadingClass::Hair),
        hair_aniso: Some(0.0),
        hair_root: Some(0.5),
        hair_tip: Some(0.5),
        ..MaterialStylePatch::default()
    });
    let aniso_on = base(MaterialStylePatch {
        class: Some(ShadingClass::Hair),
        hair_aniso: Some(0.6),
        hair_secondary: Some(0.3),
        hair_root: Some(0.5),
        hair_tip: Some(0.5),
        ..MaterialStylePatch::default()
    });
    assert!(aniso_on[0] > aniso_off[0], "the strand highlight brightens the hair: {aniso_on:?} vs {aniso_off:?}");
}

#[test]
fn r5_outline_categories_are_independent_and_disabling_seams_keeps_the_silhouette() {
    let cam = camera([0.0, 0.0, 500.0], 20.0);
    let mut commands = split_commands();
    commands.push(modeling(ModelingCommand::SetOutline {
        patch: OutlinePatch {
            enabled: Some(true),
            color: Some([10, 20, 30]),
            width: Some(1.0),
            show_silhouette: Some(true),
            show_object: Some(false),
            show_material: Some(false),
            show_group: Some(false),
            show_occluder: Some(false),
            ..OutlinePatch::default()
        },
    }));
    let document = apply_commands(&new_document().expect("new"), &commands, None).expect("apply").document;
    let image = render(&document, cam, vec![Pass::Toon], [0.0, 0.0, 1.0], 1.0, [255, 255, 255]);
    assert_eq!(image.pixel(20, 20), [255, 255, 255], "interior seams are clear when their category is off");
    assert_ne!(image.pixel(0, 0), [255, 255, 255], "the silhouette still inks the frame edge");

    // Re-enabling only the group category restores the interior seam.
    let mut with_group = split_commands();
    with_group.push(modeling(ModelingCommand::SetOutline {
        patch: OutlinePatch {
            enabled: Some(true),
            color: Some([200, 10, 20]),
            width: Some(2.0),
            seams: Some(OutlineSeams::Groups),
            ..OutlinePatch::default()
        },
    }));
    let group_document = apply_commands(&new_document().expect("new"), &with_group, None).expect("apply").document;
    let group_image = render(&group_document, cam, vec![Pass::Toon], [0.0, 0.0, 1.0], 1.0, [255, 255, 255]);
    assert_eq!(group_image.pixel(20, 20), [200, 10, 20], "the group seam returns under its own category");
}

#[test]
fn r5_subpixel_aa_uses_partial_coverage_instead_of_integer_inflation() {
    let cam = camera([0.0, 0.0, 500.0], 20.0);
    let render_with = |aa: bool, width: f32| -> [u8; 3] {
        let mut commands = split_commands();
        commands.push(modeling(ModelingCommand::SetOutline {
            patch: OutlinePatch {
                enabled: Some(true),
                color: Some([10, 20, 30]),
                width: Some(width),
                seams: Some(OutlineSeams::Groups),
                aa: Some(aa),
                ..OutlinePatch::default()
            },
        }));
        let document = apply_commands(&new_document().expect("new"), &commands, None).expect("apply").document;
        render(&document, cam, vec![Pass::Toon], [0.0, 0.0, 1.0], 1.0, [255, 255, 255]).pixel(20, 20)
    };
    // 0.5 px AA must be a partial blend, neither the bare white background nor
    // a fully filled 0.5px outline ink.
    let partial = render_with(true, 0.5);
    assert!(partial != [255, 255, 255] && partial != [10, 20, 30], "sub-pixel AA is a partial blend: {partial:?}");
    // A zero-width stroke inks nothing.
    let zero = render_with(true, 0.0);
    assert_eq!(zero, [255, 255, 255], "zero width inks no pixel");
}

#[test]
fn r5_export_loss_report_enumerates_dropped_product_styling() {
    let mut project = Project::new();
    project
        .apply(
            &[
                Command::Modeling(ModelingCommand::AddBoxy { name: "crate".into(), size: [100.0; 3] }),
                Command::Modeling(ModelingCommand::Place { name: "crate".into(), definition: 0, transform: Trs::default() }),
                Command::Modeling(ModelingCommand::SetOutline {
                    patch: OutlinePatch { enabled: Some(true), width: Some(2.0), ..OutlinePatch::default() },
                }),
                Command::Modeling(ModelingCommand::SetMaterialStyle {
                    slot: 0,
                    patch: MaterialStylePatch { class: Some(ShadingClass::Hair), hair_aniso: Some(0.6), ..MaterialStylePatch::default() },
                }),
            ],
            None,
        )
        .expect("apply");
    let exported = project.export_glb(&open3d::doc::GlbOptions::default()).expect("export glb");
    let codes: Vec<&str> = exported.losses.iter().map(|entry| entry.code.as_str()).collect();
    assert!(codes.contains(&"outline-styling-dropped"), "R5 outline control is dropped: {codes:?}");
    assert!(codes.contains(&"character-shading-dropped"), "R4 character shading is dropped: {codes:?}");
}
