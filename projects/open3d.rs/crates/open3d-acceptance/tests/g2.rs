//! 53-G2 acceptance: dual reflection peaks, region mask weighting, wetness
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
        modeling(ModelingCommand::MaterialUpdate { slot: 0, color: "#ffffff".into() }),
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
        "G2 single={single_px:?} dual={dual_px:?} wet={wet_px:?} diff_single_dual={} diff_dual_wet={} sum_single={} sum_dual={} sum_wet={}",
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
    println!("G2 REGION left={left:?} right={right:?} left_sum={left_sum} right_sum={right_sum}");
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
    println!("G2 DIAGNOSTIC {message}");
    assert!(message.contains("slot 0"), "diagnostic names the slot: {message}");
    assert!(message.contains("mask"), "diagnostic names the usage: {message}");
}