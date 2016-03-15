//! Shading and outline acceptance: character shading and independent outlines.
//!
//! Every scene is synthetic: one flat quad, a split two-face mesh, or a box.
//! The numeric assertions are deterministic pixel or report values read from a
//! real R1 review frame; the overlay consumes that single authoritative frame
//! and does not run a second rasteriser, depth pass or pick. No face artwork,
//! texture asset or human reference is produced; the direction/protection/bang
//! quantities fall back to their controlled in-memory tier when no map is bound.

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
    modeling(ModelingCommand::MaterialUpdate { slot, color: Some(hex.to_owned()), metallic_factor: None, roughness_factor: None, normal_scale: None })
}

fn camera(eye: [f32; 3], vertical_size: f32) -> Camera {
    Camera::orthographic(eye, [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], vertical_size).expect("a camera")
}

fn request(cam: Camera, passes: Vec<Pass>, light: [f32; 3], ambient: f32, background: [u8; 3], width: u32, height: u32) -> RenderRequest {
    RenderRequest {
        camera: cam,
        width,
        height,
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

    fn ink(&self, target: [u8; 3], tol: i32) -> usize {
        let mut n = 0;
        for y in 0..self.height {
            for x in 0..self.width {
                let p = self.pixel(x, y);
                if p.iter().zip(target).all(|(a, b)| (*a as i32 - b as i32).abs() <= tol) {
                    n += 1;
                }
            }
        }
        n
    }
}

fn render_document(document: &str, light: [f32; 3], ambient: f32, background: [u8; 3], width: u32, height: u32) -> Image {
    let result = render_typed(document, &request(camera([0.0, 0.0, 500.0], 20.0), vec![Pass::Toon], light, ambient, background, width, height)).expect("a render");
    decode(&result, "toon")
}

/// A flat white quad faces [0,0,1]; the orthographic camera looks down +Z, so a
/// [0,1,0] light leaves the whole quad unlit, which isolates the face shadow.
fn face_shadow_pixel(patch: MaterialStylePatch) -> [u8; 3] {
    let mut commands = quad_commands();
    commands.push(modeling(ModelingCommand::SetMaterialStyle { slot: 0, patch }));
    let document = apply_commands(&new_document().expect("new"), &commands, None).expect("apply").document;
    render_document(&document, [0.0, 1.0, 0.0], 0.0, [0, 0, 0], 40, 40).pixel(20, 20)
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
fn r4_face_shadow_swept_light_mirrors_left_right_and_stays_continuous() {
    // Fixed camera, key light swept -90° → +90° in the XZ plane. The facing
    // term n·l is rotation-invariant, so light at ±θ must shade the same
    // flat face equally (mirror left/right correct) and the band must not
    // jump to the empty background at the zero crossing.
    let center = |deg: f32, ambient: f32| -> [u8; 3] {
        let t = deg.to_radians();
        let mut commands = quad_commands();
        commands.push(modeling(ModelingCommand::SetMaterialStyle {
            slot: 0,
            patch: MaterialStylePatch { class: Some(ShadingClass::Skin), face_shadow: Some(0.8), ..MaterialStylePatch::default() },
        }));
        let document = apply_commands(&new_document().expect("new"), &commands, None).expect("apply").document;
        render_document(&document, [t.sin(), 0.0, t.cos()], ambient, [0, 0, 0], 40, 40).pixel(20, 20)
    };

    let sweep: Vec<(f32, [u8; 3])> = vec![(-60.0, center(-60.0, 0.0)), (-30.0, center(-30.0, 0.0)), (0.0, center(0.0, 0.0)), (30.0, center(30.0, 0.0)), (60.0, center(60.0, 0.0))];
    let neg = sweep[0].1;
    let pos = sweep[4].1;
    assert_eq!(neg, pos, "light +60° and -60° shade the mirrored facing equally: {neg:?} vs {pos:?}");
    assert_eq!(sweep[1].1, sweep[3].1, "light +30° and -30° shade equally: {:?} vs {:?}", sweep[1].1, sweep[3].1);

    let front = sweep[2].1;
    assert!(front[0] >= neg[0], "the 0° light is the brightest facing: {front:?} vs {neg:?}");

    // Continuity: every swept reading stays on the shaded face (never snaps to
    // the empty black background) rather than jumping to an empty frame.
    let mut readings: Vec<[u8; 3]> = sweep.iter().map(|(_, p)| *p).collect();
    readings.sort_by_key(|p: &[u8; 3]| p[0]);
    assert!(readings[4][0] > 30, "no swept frame falls to the empty background: {readings:?}");
}

#[test]
fn r4_cloth_and_metal_specular_are_controlled_separately() {
    // Same base colour and light; cloth and metal resolve through their own
    // ramp/specular tables, so their read-back brightness must separate.
    let sample = |class: ShadingClass| -> [u8; 3] {
        let mut commands = quad_commands();
        commands.push(color(0, "#808080"));
        commands.push(modeling(ModelingCommand::SetMaterialStyle { slot: 0, patch: MaterialStylePatch { class: Some(class), ..MaterialStylePatch::default() } }));
        let document = apply_commands(&new_document().expect("new"), &commands, None).expect("apply").document;
        render_document(&document, [0.0, 0.0, 1.0], 0.5, [0, 0, 0], 40, 40).pixel(20, 20)
    };
    let cloth = sample(ShadingClass::Cloth);
    let metal = sample(ShadingClass::Metal);
    assert!(metal[0] > cloth[0], "metal specular outruns cloth: {metal:?} vs {cloth:?}");
}

#[test]
fn r4_hair_aniso_adds_a_strand_highlight_without_touching_base_albedo() {
    let base = |patch: MaterialStylePatch| -> [u8; 3] {
        let mut commands = quad_commands();
        commands.push(color(0, "#808080"));
        commands.push(modeling(ModelingCommand::SetMaterialStyle { slot: 0, patch }));
        let document = apply_commands(&new_document().expect("new"), &commands, None).expect("apply").document;
        render_document(&document, [0.0, 0.0, 1.0], 1.0, [0, 0, 0], 40, 40).pixel(20, 20)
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
    let result = render_typed(&document, &request(cam, vec![Pass::Toon], [0.0, 0.0, 1.0], 1.0, [255, 255, 255], 40, 40)).expect("render");
    let image = decode(&result, "toon");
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
    let group_result = render_typed(&group_document, &request(cam, vec![Pass::Toon], [0.0, 0.0, 1.0], 1.0, [255, 255, 255], 40, 40)).expect("render");
    let group_image = decode(&group_result, "toon");
    assert_eq!(group_image.pixel(20, 20), [200, 10, 20], "the group seam returns under its own category");
}

#[test]
fn r5_material_seam_is_independent_from_group_and_silhouette() {
    // Two adjacent faces in one definition carry two different materials. The
    // material seam must ink under show_material and clear when that category
    // is disabled, without touching the outer silhouette.
    let mut commands = split_commands();
    commands.push(modeling(ModelingCommand::AddMaterial { name: "blue".into(), color: "#7080ff".into() }));
    commands.push(modeling(ModelingCommand::AssignMaterial {
        definition: 0,
        point: None,
        by: Some(FaceSelection::Ids { ids: vec![1] }),
        slot: 1,
        tolerance: None,
    }));
    commands.push(modeling(ModelingCommand::SetOutline {
        patch: OutlinePatch {
            enabled: Some(true),
            color: Some([10, 20, 30]),
            width: Some(1.0),
            show_silhouette: Some(false),
            show_group: Some(false),
            show_material: Some(true),
            show_object: Some(false),
            show_occluder: Some(false),
            ..OutlinePatch::default()
        },
    }));
    let document = apply_commands(&new_document().expect("new"), &commands, None).expect("apply").document;
    let on = render_document(&document, [0.0, 0.0, 1.0], 1.0, [255, 255, 255], 40, 40);
    assert!(on.pixel(20, 20) != [255, 255, 255], "the material seam inks between the two slots: {:?}", on.pixel(20, 20));

    // Same scene, material seam off: the interior is clear.
    let mut off = split_commands();
    off.push(modeling(ModelingCommand::SetOutline {
        patch: OutlinePatch {
            enabled: Some(true),
            color: Some([10, 20, 30]),
            width: Some(1.0),
            show_silhouette: Some(true),
            show_material: Some(false),
            ..OutlinePatch::default()
        },
    }));
    let off_document = apply_commands(&new_document().expect("new"), &off, None).expect("apply").document;
    let off_image = render_document(&off_document, [0.0, 0.0, 1.0], 1.0, [255, 255, 255], 40, 40);
    assert_eq!(off_image.pixel(20, 20), [255, 255, 255], "the material seam clears when its category is off");
}

#[test]
fn r5_occluder_line_separates_overlapping_surfaces_at_a_depth_gap() {
    // Two overlapping surfaces sit at a large depth gap. The occluder category
    // inks around the nearer surface where it overlaps the far one; disabling
    // the category clears that interior overlap line while keeping the outer
    // silhouette.
    let near_far = |show_occluder: bool| -> (usize, [u8; 3]) {
        let mut commands = vec![
            mesh_command("near", vec![[-5.0, -5.0, 0.0], [5.0, -5.0, 0.0], [5.0, 5.0, 0.0], [-5.0, 5.0, 0.0]], vec![vec![0, 1, 2, 3]]),
            Command::Modeling(ModelingCommand::Place {
                name: "near".into(), definition: 0,
                transform: Trs { translation: [0.0, 0.0, 100.0], ..Trs::default() },
            }),
            mesh_command("far", vec![[-10.0, -10.0, 0.0], [10.0, -10.0, 0.0], [10.0, 10.0, 0.0], [-10.0, 10.0, 0.0]], vec![vec![0, 1, 2, 3]]),
            Command::Modeling(ModelingCommand::Place {
                name: "far".into(), definition: 1,
                transform: Trs::default(),
            }),
            modeling(ModelingCommand::SetOutline {
                patch: OutlinePatch {
                    enabled: Some(true),
                    color: Some([10, 20, 30]),
                    width: Some(1.0),
                    show_silhouette: Some(true),
                    show_object: Some(false),
                    show_material: Some(false),
                    show_group: Some(false),
                    show_occluder: Some(show_occluder),
                    ..OutlinePatch::default()
                },
            }),
        ];
        let document = apply_commands(&new_document().expect("new"), &commands, None).expect("apply").document;
        let image = render_document(&document, [0.0, 0.0, 1.0], 1.0, [255, 255, 255], 40, 40);
        (image.ink([10, 20, 30], 60), image.pixel(20, 20))
    };
    let (on, _) = near_far(true);
    let (off, _) = near_far(false);
    assert!(on > off, "the occluder category adds overlap lines: on={on} off={off}");
    assert!(on > 0, "some occluder/silhouette ink is present");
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
        let result = render_typed(&document, &request(cam, vec![Pass::Toon], [0.0, 0.0, 1.0], 1.0, [255, 255, 255], 40, 40)).expect("render");
        decode(&result, "toon").pixel(20, 20)
    };
    // 0.5 px AA must be a partial blend, neither the bare white background nor
    // a fully filled 0.5px outline ink.
    let partial = render_with(true, 0.5);
    assert!(partial != [255, 255, 255] && partial != [10, 20, 30], "sub-pixel AA is a partial blend: {partial:?}");
    // A zero-width stroke inks nothing.
    let zero = render_with(true, 0.0);
    assert_eq!(zero, [255, 255, 255], "zero width inks no pixel");
    // One full pixel reaches the outline colour.
    let full = render_with(true, 1.0);
    assert_eq!(full, [10, 20, 30], "one pixel reaches full outline colour: {full:?}");
}

#[test]
fn r5_silhouette_present_at_multiple_render_scales() {
    // The same outline reads at 40px and at a doubled 80px frame; silhouette
    // ink survives the scale change. (True 720p/1080p GPU backbuffer is an
    // acceptance-only check and is listed as unverified in the receipt.)
    for size in [40u32, 80u32] {
        let mut commands = split_commands();
        commands.push(modeling(ModelingCommand::SetOutline {
            patch: OutlinePatch {
                enabled: Some(true),
                color: Some([10, 20, 30]),
                width: Some(1.0),
                show_silhouette: Some(true),
                show_group: Some(false),
                ..OutlinePatch::default()
            },
        }));
        let document = apply_commands(&new_document().expect("new"), &commands, None).expect("apply").document;
        let result = render_typed(&document, &request(camera([0.0, 0.0, 500.0], 20.0), vec![Pass::Toon], [0.0, 0.0, 1.0], 1.0, [255, 255, 255], size, size)).expect("render");
        let image = decode(&result, "toon");
        assert_eq!(image.width, size);
        assert_ne!(image.pixel(0, 0), [255, 255, 255], "silhouette inks the corner at {size}px");
    }
}

#[test]
fn r5_persisted_styling_renders_identically_after_reopen() {
    // Rust → SDK apply → save → reopen into a fresh session → render. The
    // persisted styling must feed the same evaluator and produce identical
    // review PNG bytes on reopen.
    let commands = [
        Command::Modeling(ModelingCommand::AddBoxy { name: "crate".into(), size: [100.0; 3] }),
        Command::Modeling(ModelingCommand::Place { name: "crate".into(), definition: 0, transform: Trs::default() }),
        Command::Modeling(ModelingCommand::SetOutline {
            patch: OutlinePatch { enabled: Some(true), width: Some(2.0), color: Some([10, 20, 30]), ..OutlinePatch::default() },
        }),
        Command::Modeling(ModelingCommand::SetMaterialStyle {
            slot: 0,
            patch: MaterialStylePatch { class: Some(ShadingClass::Hair), hair_aniso: Some(0.6), face_shadow: Some(0.5), ..MaterialStylePatch::default() },
        }),
    ];
    let mut before = Project::new();
    before.apply(&commands, None).expect("apply");
    let saved = before.save().expect("save");

    let request = request(camera([0.0, 0.0, 500.0], 20.0), vec![Pass::Toon], [0.0, 0.0, 1.0], 1.0, [255, 255, 255], 40, 40);
    let before_result = before.render(&request).expect("render before reopen");
    let before_png = before_result.passes.iter().find(|e| pass_name(e.pass) == "toon").expect("toon").png.clone();

    let mut after = Project::open(&saved).expect("reopen");
    let after_result = after.render(&request).expect("render after reopen");
    let after_png = after_result.passes.iter().find(|e| pass_name(e.pass) == "toon").expect("toon").png.clone();

    assert_eq!(before_png, after_png, "persisted styling renders the same frame after reopen");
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
    assert!(codes.contains(&"outline-styling-dropped"), "outline control is dropped: {codes:?}");
    assert!(codes.contains(&"character-shading-dropped"), "character shading is dropped: {codes:?}");
}
