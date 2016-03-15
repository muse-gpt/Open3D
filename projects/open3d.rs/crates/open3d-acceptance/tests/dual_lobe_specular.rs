//! Dual-lobe specular acceptance: dual reflection peaks, region mask weighting, wetness
//! overlay, missing-map diagnostics and reopen determinism.

use data_binary_png::encode_png;
use media_mesh::base64::encode as base64_encode;
use open3d::command::{Command, MaterialStylePatch, ModelingCommand, ShadingClass, TextureBindingPatch, TextureUsageStyle};
use open3d::doc::{apply_commands, new_document};
use open3d::review::{Camera, Pass, RenderRequest, ReviewOptions, Shade, pass_name, render_typed};

const SIZE: u32 = 24;

fn modeling(command: ModelingCommand) -> Command {
    Command::Modeling(command)
}

fn quad_commands() -> Vec<Command> {
    vec![
        modeling(ModelingCommand::AddMesh {
            name: "quad".into(),
            positions: vec![[-10.0, -10.0, 0.0], [10.0, -10.0, 0.0], [10.0, 10.0, 0.0], [-10.0, 10.0, 0.0]],
            faces: vec![vec![0, 1, 2, 3]],
        }),
        modeling(ModelingCommand::Place { name: "quad".into(), definition: 0, transform: Default::default() }),
        modeling(ModelingCommand::MaterialUpdate { slot: 0, color: Some("#ffffff".into()), metallic_factor: None, roughness_factor: None, normal_scale: None }),
        modeling(ModelingCommand::SetUvs {
            definition: 0,
            samples: vec![
                open3d::command::UvSample { face: 0, corner: 0, uv: [0.0, 0.0] },
                open3d::command::UvSample { face: 0, corner: 1, uv: [1.0, 0.0] },
                open3d::command::UvSample { face: 0, corner: 2, uv: [1.0, 1.0] },
                open3d::command::UvSample { face: 0, corner: 3, uv: [0.0, 1.0] },
            ],
        }),
    ]
}

fn texture(name: &str, width: u32, height: u32, rgba: &[u8]) -> Command {
    let data = base64_encode(&encode_png(width, height, rgba).expect("png"));
    modeling(ModelingCommand::TextureAdd { name: name.into(), media_type: Some("image/png".into()), data })
}

fn bind(usage: TextureUsageStyle, texture: u16) -> Command {
    modeling(ModelingCommand::SetTextureBinding { slot: 0, usage, texture: Some(texture), patch: TextureBindingPatch::default() })
}

fn style(patch: MaterialStylePatch) -> Command {
    modeling(ModelingCommand::SetMaterialStyle { slot: 0, patch })
}

fn build(commands: &[Command]) -> String {
    apply_commands(&new_document().expect("new"), commands, None).expect("apply").document
}

fn render(document: &str) -> open3d::review::RenderResult {
    let camera = Camera::orthographic([0.0, 0.0, 500.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 20.0).expect("camera");
    let request = RenderRequest {
        camera,
        width: SIZE,
        height: SIZE,
        pose: None,
        clip: None,
        options: ReviewOptions {
            passes: vec![Pass::Material],
            shade: Shade { background: [10, 10, 10], light: [0.0, 0.0, 1.0], ambient: 0.0, ..Shade::default() },
            ..ReviewOptions::default()
        },
    };
    render_typed(document, &request).expect("render")
}

fn pixels(result: &open3d::review::RenderResult) -> Vec<u8> {
    let png = &result.passes.iter().find(|entry| pass_name(entry.pass) == "material").expect("pass").png;
    media_image::decode_png(png, media_image::DecodeLimits::pixel_budget(1 << 24)).expect("png").bitmap.rgba
}

fn pixel(rgba: &[u8], x: u32, y: u32, width: u32) -> [u8; 3] {
    let offset = (y * width + x) as usize * 4;
    [rgba[offset], rgba[offset + 1], rgba[offset + 2]]
}

fn surface_document(narrow_weight: f32, narrow_roughness: f32, wetness: f32, mask: Option<&[u8]>) -> String {
    let mut commands = quad_commands();
    commands.push(texture("base", 1, 1, &[240, 200, 180, 255]));
    commands.push(texture("rough", 1, 1, &[128, 0, 0, 255]));
    commands.push(bind(TextureUsageStyle::Base, 0));
    commands.push(bind(TextureUsageStyle::Roughness, 1));
    if let Some(bytes) = mask {
        commands.push(texture("mask", 2, 1, bytes));
        commands.push(bind(TextureUsageStyle::Mask, 2));
    }
    commands.push(style(MaterialStylePatch {
        class: Some(ShadingClass::Skin),
        specular_strength: Some(0.001),
        bands: Some(vec![]),
        band_gains: Some(vec![1.0]),
        shadow_tint: Some([1.0, 1.0, 1.0]),
        rim_strength: Some(0.0),
        backlight: Some(0.0),
        emission_strength: Some(0.0),
        physical_specular: Some(true),
        narrow_roughness: Some(narrow_roughness),
        narrow_weight: Some(narrow_weight),
        wetness: Some(wetness),
        ..MaterialStylePatch::default()
    }));
    build(&commands)
}

#[test]
fn narrow_peak_and_wetness_change_spec_and_reopen_is_exact() {
    let mask_full = [255u8, 0, 0, 255, 255, 0, 0, 255];
    let single = surface_document(0.0, 0.25, 0.0, Some(&mask_full));
    let dual = surface_document(0.4, 0.08, 0.0, Some(&mask_full));
    let wet = surface_document(0.4, 0.08, 1.0, Some(&mask_full));
    let single_rgba = pixels(&render(&single));
    let dual_rgba = pixels(&render(&dual));
    let wet_rgba = pixels(&render(&wet));
    let single_px = pixel(&single_rgba, SIZE / 2, SIZE / 2, SIZE);
    let dual_px = pixel(&dual_rgba, SIZE / 2, SIZE / 2, SIZE);
    let wet_px = pixel(&wet_rgba, SIZE / 2, SIZE / 2, SIZE);
    let sum = |rgba: &[u8]| -> u64 { rgba.iter().map(|v| u64::from(*v)).sum() };
    let differing = |a: &[u8], b: &[u8]| -> usize { a.iter().zip(b).filter(|(x, y)| x != y).count() };
    println!(
        "Dual-lobe single={single_px:?} dual={dual_px:?} wet={wet_px:?} diff_single_dual={} diff_dual_wet={} sum_single={} sum_dual={} sum_wet={}",
        differing(&single_rgba, &dual_rgba),
        differing(&dual_rgba, &wet_rgba),
        sum(&single_rgba),
        sum(&dual_rgba),
        sum(&wet_rgba)
    );
    assert!(differing(&single_rgba, &dual_rgba) > 0, "adding the narrow peak must move the highlight");
    assert!(differing(&dual_rgba, &wet_rgba) > 0, "wetness must move the highlight");
    assert_ne!(sum(&wet_rgba), sum(&dual_rgba), "wetness changes the highlight energy");

    // Reopen/undo determinism: rendering the saved document and restoring the
    // authored parameters reproduce every channel byte-for-byte.
    let reopened = render(&single);
    let mut restored_commands = quad_commands();
    restored_commands.extend([
        texture("base", 1, 1, &[240, 200, 180, 255]),
        texture("rough", 1, 1, &[128, 0, 0, 255]),
        bind(TextureUsageStyle::Base, 0),
        bind(TextureUsageStyle::Roughness, 1),
        texture("mask", 2, 1, &mask_full),
        bind(TextureUsageStyle::Mask, 2),
        style(MaterialStylePatch {
            class: Some(ShadingClass::Skin),
            specular_strength: Some(0.001),
            bands: Some(vec![]),
            band_gains: Some(vec![1.0]),
            shadow_tint: Some([1.0, 1.0, 1.0]),
            rim_strength: Some(0.0),
            backlight: Some(0.0),
            emission_strength: Some(0.0),
            physical_specular: Some(true),
            narrow_roughness: Some(0.25),
            narrow_weight: Some(0.0),
            wetness: Some(0.0),
            ..MaterialStylePatch::default()
        }),
    ]);
    let restored = build(&restored_commands);
    assert_eq!(pixels(&render(&single)), pixels(&reopened));
    assert_eq!(pixels(&render(&single)), pixels(&render(&restored)));
}

#[test]
fn region_mask_weighs_the_narrow_peak_per_pixel() {
    // Left half mask 0 (no narrow peak), right half mask 255 (full narrow peak).
    let half = [0u8, 0, 0, 255, 255, 0, 0, 255];
    let document = surface_document(0.5, 0.06, 0.0, Some(&half));
    let rgba = pixels(&render(&document));
    let left = pixel(&rgba, 3, SIZE / 2, SIZE);
    let right = pixel(&rgba, SIZE - 4, SIZE / 2, SIZE);
    let left_sum: u64 = (0..SIZE).map(|y| (0..SIZE / 2).map(|x| { let p = pixel(&rgba, x, y, SIZE); u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2]) }).sum::<u64>()).sum();
    let right_sum: u64 = (0..SIZE).map(|y| (SIZE / 2..SIZE).map(|x| { let p = pixel(&rgba, x, y, SIZE); u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2]) }).sum::<u64>()).sum();
    println!("Dual-lobe REGION left={left:?} right={right:?} left_sum={left_sum} right_sum={right_sum}");
    assert_ne!(left_sum, right_sum, "mask weight must separate the two halves");
}

#[test]
fn narrow_peak_without_mask_reports_slot_and_usage() {
    let mut commands = quad_commands();
    commands.push(texture("base", 1, 1, &[240, 200, 180, 255]));
    commands.push(bind(TextureUsageStyle::Base, 0));
    commands.push(style(MaterialStylePatch {
        physical_specular: Some(true),
        narrow_weight: Some(0.3),
        ..MaterialStylePatch::default()
    }));
    let error = apply_commands(&new_document().expect("new"), &commands, None).expect_err("missing mask must be refused");
    let message = format!("{error}");
    println!("Dual-lobe DIAGNOSTIC {message}");
    assert!(message.contains("slot 0"), "diagnostic names the slot: {message}");
    assert!(message.contains("mask"), "diagnostic names the usage: {message}");
}

#[test]
fn object_material_patch_changes_one_instance_and_persists() {
    let transform = |x: f32| open3d::doc::Trs {
        translation: [x, 0.0, 0.0],
        scale: [0.4, 0.4, 0.4],
        ..open3d::doc::Trs::default()
    };
    let mut commands = vec![
        modeling(ModelingCommand::AddMesh {
            name: "quad".into(),
            positions: vec![[-10.0, -10.0, 0.0], [10.0, -10.0, 0.0], [10.0, 10.0, 0.0], [-10.0, 10.0, 0.0]],
            faces: vec![vec![0, 1, 2, 3]],
        }),
        modeling(ModelingCommand::Place { name: "left".into(), definition: 0, transform: transform(-5.0) }),
        modeling(ModelingCommand::Place { name: "right".into(), definition: 0, transform: transform(5.0) }),
        modeling(ModelingCommand::MaterialUpdate { slot: 0, color: Some("#ffffff".into()), metallic_factor: None, roughness_factor: None, normal_scale: None }),
        modeling(ModelingCommand::SetUvs {
            definition: 0,
            samples: vec![
                open3d::command::UvSample { face: 0, corner: 0, uv: [0.0, 0.0] },
                open3d::command::UvSample { face: 0, corner: 1, uv: [1.0, 0.0] },
                open3d::command::UvSample { face: 0, corner: 2, uv: [1.0, 1.0] },
                open3d::command::UvSample { face: 0, corner: 3, uv: [0.0, 1.0] },
            ],
        }),
        texture("base", 1, 1, &[240, 200, 180, 255]),
        texture("rough", 1, 1, &[128, 0, 0, 255]),
        texture("mask", 1, 1, &[255, 0, 0, 255]),
        bind(TextureUsageStyle::Base, 0),
        bind(TextureUsageStyle::Roughness, 1),
        bind(TextureUsageStyle::Mask, 2),
        style(MaterialStylePatch {
            class: Some(ShadingClass::Skin),
            specular_strength: Some(0.001),
            bands: Some(vec![]),
            band_gains: Some(vec![1.0]),
            shadow_tint: Some([1.0, 1.0, 1.0]),
            rim_strength: Some(0.0),
            backlight: Some(0.0),
            emission_strength: Some(0.0),
            physical_specular: Some(true),
            narrow_roughness: Some(0.08),
            narrow_weight: Some(0.0),
            wetness: Some(0.0),
            ..MaterialStylePatch::default()
        }),
    ];
    let _ = &mut commands;
    let built = build(&commands);
    let styled = open3d_document::decode_styled(&built).expect("decode styled");
    let right_object = styled.document.objects().iter().find(|object| object.transform.t[0] > 0.0).expect("right object").id.0;
    let mut contributions = open3d_document::SceneContributions::new();
    contributions
        .add_object_material(right_object, 0, MaterialStylePatch { narrow_weight: Some(0.9), ..MaterialStylePatch::default() })
        .expect("object patch");
    let (styling, _) = contributions.apply(&styled.styling).expect("apply");
    assert!(!styling.is_empty());
    let patched = open3d_document::encode_styled_full(&styled.document, &styling, &styled.semantics).expect("encode");
    assert!(patched.contains("objectMaterials"), "object override persists in styling");
    let losses = open3d::doc::styling_export_losses(&styling);
    let loss_codes: Vec<&str> = losses.iter().map(|loss| loss.code.as_str()).collect();
    println!("Dual-lobe LOSSES {loss_codes:?}");
    assert!(loss_codes.contains(&"layered-specular-dropped"), "dual-lobe/wetness loss is reported: {loss_codes:?}");
    assert!(loss_codes.contains(&"object-material-override-dropped"), "instance override loss is reported: {loss_codes:?}");

    let half_sum = |rgba: &[u8], right: bool| -> u64 {
        (0..SIZE)
            .map(|y| {
                let range = if right { SIZE / 2..SIZE } else { 0..SIZE / 2 };
                range.map(|x| pixel(rgba, x, y, SIZE).iter().map(|v| u64::from(*v)).sum::<u64>()).sum::<u64>()
            })
            .sum()
    };
    let base_rgba = pixels(&render(&built));
    let patched_rgba = pixels(&render(&patched));
    let reopened = open3d_document::decode_styled(&patched).expect("reopen");
    assert_eq!(reopened.styling.object_style(right_object, 0).expect("override survives").narrow_weight, 0.9);
    let reopened_text =
        open3d_document::encode_styled_full(&reopened.document, &reopened.styling, &reopened.semantics).expect("re-encode");
    assert_eq!(pixels(&render(&patched)), pixels(&render(&reopened_text)), "instance override is byte-exact after reopen");
    println!(
        "Dual-lobe INSTANCE base_left={} base_right={} patched_left={} patched_right={}",
        half_sum(&base_rgba, false),
        half_sum(&base_rgba, true),
        half_sum(&patched_rgba, false),
        half_sum(&patched_rgba, true)
    );
    assert_eq!(half_sum(&base_rgba, false), half_sum(&base_rgba, true), "shared slot is symmetric before the patch");
    assert_ne!(half_sum(&patched_rgba, false), half_sum(&patched_rgba, true), "only the patched instance changes");
    assert_eq!(half_sum(&base_rgba, false), half_sum(&patched_rgba, false), "unpatched instance keeps the shared slot");
}

fn covered_scene(narrow_weight: f32, cloth_wetness: f32) -> Vec<u8> {
    let place = |z: f32| open3d::doc::Trs { translation: [0.0, 0.0, z], ..open3d::doc::Trs::default() };
    let commands = vec![
        modeling(ModelingCommand::AddMesh {
            name: "quad".into(),
            positions: vec![[-10.0, -10.0, 0.0], [10.0, -10.0, 0.0], [10.0, 10.0, 0.0], [-10.0, 10.0, 0.0]],
            faces: vec![vec![0, 1, 2, 3]],
        }),
        modeling(ModelingCommand::Place { name: "skin".into(), definition: 0, transform: place(-2.0) }),
        modeling(ModelingCommand::Place { name: "cloth".into(), definition: 0, transform: place(0.0) }),
        modeling(ModelingCommand::MaterialUpdate { slot: 0, color: Some("#ffffff".into()), metallic_factor: None, roughness_factor: None, normal_scale: None }),
        modeling(ModelingCommand::SetUvs {
            definition: 0,
            samples: vec![
                open3d::command::UvSample { face: 0, corner: 0, uv: [0.0, 0.0] },
                open3d::command::UvSample { face: 0, corner: 1, uv: [1.0, 0.0] },
                open3d::command::UvSample { face: 0, corner: 2, uv: [1.0, 1.0] },
                open3d::command::UvSample { face: 0, corner: 3, uv: [0.0, 1.0] },
            ],
        }),
        texture("base", 1, 1, &[240, 200, 180, 255]),
        texture("rough", 1, 1, &[128, 0, 0, 255]),
        texture("mask", 1, 1, &[255, 0, 0, 255]),
        bind(TextureUsageStyle::Base, 0),
        bind(TextureUsageStyle::Roughness, 1),
        bind(TextureUsageStyle::Mask, 2),
        style(MaterialStylePatch {
            class: Some(ShadingClass::Skin),
            specular_strength: Some(0.001),
            bands: Some(vec![]),
            band_gains: Some(vec![1.0]),
            shadow_tint: Some([1.0, 1.0, 1.0]),
            rim_strength: Some(0.0),
            backlight: Some(0.0),
            emission_strength: Some(0.0),
            physical_specular: Some(true),
            narrow_roughness: Some(0.08),
            narrow_weight: Some(narrow_weight),
            wetness: Some(0.0),
            ..MaterialStylePatch::default()
        }),
    ];
    let built = build(&commands);
    let styled = open3d_document::decode_styled(&built).expect("decode");
    let cloth = styled.document.objects().iter().find(|object| object.transform.t[2] > -1.0).expect("cloth object").id.0;
    let mut contributions = open3d_document::SceneContributions::new();
    contributions
        .add_object_material(
            cloth,
            0,
            MaterialStylePatch { narrow_weight: Some(0.0), wetness: Some(cloth_wetness), ..MaterialStylePatch::default() },
        )
        .expect("cloth override");
    let (styling, _) = contributions.apply(&styled.styling).expect("apply");
    let text = open3d_document::encode_styled_full(&styled.document, &styling, &styled.semantics).expect("encode");
    pixels(&render(&text))
}

#[test]
fn covering_cloth_hides_the_skin_narrow_peak_and_has_its_own_wetness() {
    let skin_off = covered_scene(0.0, 0.0);
    let skin_on = covered_scene(1.0, 0.0);
    let cloth_wet = covered_scene(1.0, 1.0);
    let diff = |a: &[u8], b: &[u8]| a.iter().zip(b).filter(|(x, y)| x != y).count();
    println!(
        "Dual-lobe COVER cloth_dp_with_skin_toggle={} cloth_wet_diff={}",
        diff(&skin_off, &skin_on),
        diff(&skin_on, &cloth_wet)
    );
    assert_eq!(skin_off, skin_on, "hidden skin narrow peak must not leak through covering cloth");
    assert_ne!(skin_on, cloth_wet, "cloth's own wetness still changes the visible cloth");
}

#[test]
fn object_material_command_round_trip_and_diagnostics() {
    let base = surface_document(0.4, 0.08, 0.0, Some(&[255, 0, 0, 255, 255, 0, 0, 255]));
    let styled = open3d_document::decode_styled(&base).expect("decode");
    let object = styled.document.objects()[0].id.0;
    let patch = MaterialStylePatch { wetness: Some(1.0), ..MaterialStylePatch::default() };
    let command = Command::Modeling(ModelingCommand::SetObjectMaterialStyle { object, slot: 0, patch: patch.clone() });
    let out = apply_commands(&base, &[command.clone()], None).expect("object command");
    assert!(out.document.contains("objectMaterials"));
    assert!(pixels(&render(&out.document)) != pixels(&render(&base)), "instance wetness changes pixels");
    let reopened = open3d_document::decode_styled(&out.document).expect("reopen");
    assert_eq!(reopened.styling.object_style(object, 0).expect("persisted").wetness, 1.0);
    let undone = apply_commands(&base, &[modeling(ModelingCommand::SetObjectMaterialStyle {
        object, slot: 0, patch: MaterialStylePatch { wetness: Some(0.0), ..MaterialStylePatch::default() },
    })], None).expect("undo-like reset");
    assert!(pixels(&render(&undone.document)) == pixels(&render(&base)), "resetting wetness restores base pixels");

    let missing = apply_commands(&base, &[modeling(ModelingCommand::SetObjectMaterialStyle { object: 9999, slot: 0, patch })], None)
        .expect_err("unknown object refused");
    assert!(format!("{missing}").contains("object 9999"), "diagnostic names the missing object: {missing}");
    let no_mask = surface_document(0.0, 0.08, 0.0, None);
    let no_mask_object = open3d_document::decode_styled(&no_mask).expect("decode no mask").document.objects()[0].id.0;
    let narrow = MaterialStylePatch { narrow_weight: Some(0.5), ..MaterialStylePatch::default() };
    let message = format!("{}", apply_commands(&no_mask, &[modeling(ModelingCommand::SetObjectMaterialStyle {
        object: no_mask_object, slot: 0, patch: narrow,
    })], None).expect_err("missing mask refused"));
    assert!(message.contains("mask") && message.contains(&format!("object {no_mask_object}")), "diagnostic names object and usage: {message}");
}