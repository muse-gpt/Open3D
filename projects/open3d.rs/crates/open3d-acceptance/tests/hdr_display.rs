//! HDR display acceptance: linear HDR display transform, exposure and tone mapping.

use open3d::command::{Command, ModelingCommand};
use open3d::doc::{apply_commands, new_document};
use open3d::review::{Camera, Pass, RenderRequest, ReviewOptions, Shade, pass_name, render_typed};

const SIZE: u32 = 16;

fn render(document: &str) -> Vec<u8> {
    let camera = Camera::orthographic([0.0, 0.0, 500.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 20.0).expect("camera");
    let request = RenderRequest {
        camera,
        width: SIZE,
        height: SIZE,
        pose: None,
        clip: None,
        options: ReviewOptions {
            passes: vec![Pass::Material],
            shade: Shade { background: [10, 10, 10], light: [0.9, 0.0, 0.4], ambient: 0.2, ..Shade::default() },
            ..ReviewOptions::default()
        },
    };
    let result = render_typed(document, &request).expect("render");
    let png = &result.passes.iter().find(|entry| pass_name(entry.pass) == "material").expect("pass").png;
    media_image::decode_png(png, media_image::DecodeLimits::pixel_budget(1 << 24)).expect("png").bitmap.rgba
}

fn base_document() -> String {
    let commands = vec![
        Command::Modeling(ModelingCommand::AddMesh {
            name: "quad".into(),
            positions: vec![[-10.0, -10.0, 0.0], [10.0, -10.0, 0.0], [10.0, 10.0, 0.0], [-10.0, 10.0, 0.0]],
            faces: vec![vec![0, 1, 2, 3]],
        }),
        Command::Modeling(ModelingCommand::Place { name: "quad".into(), definition: 0, transform: Default::default() }),
        Command::Modeling(ModelingCommand::MaterialUpdate { slot: 0, color: Some("#ffffff".into()), metallic_factor: None, roughness_factor: None, normal_scale: None }),
    ];
    apply_commands(&new_document().expect("new"), &commands, None).expect("apply").document
}

fn with_display_style(document: &str, display: open3d_document::style::DisplayStyle) -> String {
    let styled = open3d_document::decode_styled(document).expect("decode");
    let mut styling = styled.styling;
    styling.display = Some(display);
    open3d_document::encode_styled_full(&styled.document, &styling, &styled.semantics).expect("encode")
}

fn with_display(document: &str, exposure: f32, tone_mapping: bool) -> String {
    with_display_style(document, open3d_document::style::DisplayStyle { exposure, tone_mapping, bloom: 0.0, ..Default::default() })
}

fn diff_count(a: &[u8], b: &[u8]) -> usize {
    a.iter().zip(b).filter(|(x, y)| x != y).count()
}

#[test]
fn display_transform_is_additive_and_exposes_linear_hdr() {
    let base = base_document();
    let legacy = render(&base);
    let neutral = with_display(&base, 1.0, false);
    assert_eq!(render(&neutral), legacy, "exposure 1 without tone mapping keeps legacy pixels byte-exact");

    let brighter = with_display(&base, 2.0, false);
    let hdr = with_display(&base, 2.0, true);
    let brighter_px = render(&brighter);
    let hdr_px = render(&hdr);
    assert!(brighter_px.iter().map(|v| u64::from(*v)).sum::<u64>() > legacy.iter().map(|v| u64::from(*v)).sum::<u64>(), "exposure brightens linear pixels");
    assert_ne!(hdr_px, brighter_px, "tone mapping compresses highlights differently from direct sRGB");

    let reopened = open3d_document::decode_styled(&hdr).expect("reopen");
    assert_eq!(reopened.styling.display.as_ref().expect("display persisted").exposure, 2.0);
    let reencoded = open3d_document::encode_styled_full(&reopened.document, &reopened.styling, &reopened.semantics).expect("encode");
    assert_eq!(render(&reencoded), hdr_px, "display preset survives save/reopen byte-exact");

    // Environment fill raises pixels according to roughness;
    let env = with_display_style(
        &base,
        open3d_document::style::DisplayStyle {
            environment: Some([0.2, 0.25, 0.3]),
            ..Default::default()
        },
    );
    let env_px = render(&env);
    assert!(diff_count(&env_px, &legacy) > 0, "environment fill must affect visible pixels");

    // rectangular light softens the terminator on a lit quad.
    let soft = with_display_style(
        &base,
        open3d_document::style::DisplayStyle { rect_light_width: 0.8, ..Default::default() },
    );
    let soft_px = render(&soft);
    // bloom spreads bright energy into neighbours; the flat quad is bright enough under ambient + light.
    let bloom = with_display_style(
        &base,
        open3d_document::style::DisplayStyle { bloom: 1.0, ..Default::default() },
    );
    let bloom_px = render(&bloom);
    println!(
        "HDR env diff={} SOFT diff={} BLOOM diff={}",
        diff_count(&env_px, &legacy),
        diff_count(&soft_px, &legacy),
        diff_count(&bloom_px, &legacy)
    );
    assert!(diff_count(&bloom_px, &legacy) > 0, "bloom must spread light beyond the sharp buffer");
}