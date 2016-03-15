//! Microfacet specular acceptance: shared microfacet specular wired into both styled passes
//! and guarded by an explicit opt-in so earlier documents keep their pixels.

use data_binary_png::encode_png;
use media_mesh::base64::encode as base64_encode;
use open3d::review::microfacet::{DirectLight, ReflectionLobe, dielectric_f0, diffuse_lambert, shade_direct};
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

fn texture(name: &str, rgba: [u8; 4]) -> Command {
    let data = base64_encode(&encode_png(1, 1, &rgba).expect("a png"));
    modeling(ModelingCommand::TextureAdd { name: name.into(), media_type: Some("image/png".into()), data })
}

fn bind(usage: TextureUsageStyle, texture: u16) -> Command {
    modeling(ModelingCommand::SetTextureBinding { slot: 0, usage, texture: Some(texture), patch: TextureBindingPatch::default() })
}

fn build(commands: &[Command]) -> String {
    apply_commands(&new_document().expect("new"), commands, None).expect("apply").document
}

fn render(document: &str, passes: Vec<Pass>) -> open3d::review::RenderResult {
    let camera = Camera::orthographic([0.0, 0.0, 500.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 20.0).expect("camera");
    let request = RenderRequest {
        camera,
        width: SIZE,
        height: SIZE,
        pose: None,
        clip: None,
        options: ReviewOptions {
            passes,
            shade: Shade { background: [10, 10, 10], light: [0.0, 0.0, 1.0], ambient: 0.0, ..Shade::default() },
            ..ReviewOptions::default()
        },
    };
    render_typed(document, &request).expect("render")
}

fn center(result: &open3d::review::RenderResult, pass: &str) -> [u8; 3] {
    let png = &result.passes.iter().find(|entry| pass_name(entry.pass) == pass).expect("pass").png;
    let bitmap = media_image::decode_png(png, media_image::DecodeLimits::pixel_budget(1 << 24)).expect("png").bitmap;
    let offset = ((SIZE / 2) * bitmap.width + SIZE / 2) as usize * 4;
    [bitmap.rgba[offset], bitmap.rgba[offset + 1], bitmap.rgba[offset + 2]]
}

fn skin_quad(roughness: f32, physical: Option<bool>, class: ShadingClass) -> String {
    let mut commands = quad_commands();
    commands.push(texture("base", [240, 200, 180, 255]));
    commands.push(texture("rough", [(roughness * 255.0).round() as u8, 0, 0, 255]));
    commands.push(bind(TextureUsageStyle::Base, 0));
    commands.push(bind(TextureUsageStyle::Roughness, 1));
    commands.push(modeling(ModelingCommand::SetMaterialStyle {
        slot: 0,
        patch: MaterialStylePatch {
            class: Some(class),
            specular_strength: Some(0.25),
            bands: Some(vec![]),
            band_gains: Some(vec![1.0]),
            shadow_tint: Some([1.0, 1.0, 1.0]),
            rim_strength: Some(0.0),
            backlight: Some(0.0),
            emission_strength: Some(0.0),
            physical_specular: physical,
            ..MaterialStylePatch::default()
        },
    }));
    build(&commands)
}

#[test]
fn physical_specular_consumes_roughness_in_both_passes_and_keeps_the_legacy_default() {
    // Legacy path: omitting the flag and setting it false give identical bytes.
    for pass in [Pass::Toon, Pass::Material] {
        let passes = vec![pass];
        let omitted = render(&skin_quad(0.3, None, ShadingClass::Skin), passes.clone());
        let explicit_false = render(&skin_quad(0.3, Some(false), ShadingClass::Skin), passes.clone());
        assert_eq!(
            center(&omitted, pass_name(pass)),
            center(&explicit_false, pass_name(pass)),
            "default physicalSpecular must keep legacy pixels"
        );

        // Opt-in path: changing the roughness map moves the highlight while
        // the diffuse share (Fresnel at N·V = 1) stays fixed.
        let smooth = render(&skin_quad(0.2, Some(true), ShadingClass::Skin), passes.clone());
        let rough = render(&skin_quad(0.7, Some(true), ShadingClass::Skin), passes.clone());
        let legacy = center(&omitted, pass_name(pass));
        let smooth_px = center(&smooth, pass_name(pass));
        let rough_px = center(&rough, pass_name(pass));
        println!("PHYSICAL pass={} legacy={legacy:?} smooth={smooth_px:?} rough={rough_px:?}", pass_name(pass));
        let smooth_sum: u32 = smooth_px.iter().map(|v| u32::from(*v)).sum();
        let rough_sum: u32 = rough_px.iter().map(|v| u32::from(*v)).sum();
        assert!(
            smooth_sum > rough_sum,
            "smooth roughness must produce a tighter/brighter highlight in {}: {smooth_px:?} vs {rough_px:?}",
            pass_name(pass)
        );
        assert_ne!(smooth_px, rough_px);
        assert_ne!(smooth_px, legacy);
        assert_ne!(rough_px, legacy);
    }
}

#[test]
fn physical_specular_round_trips_through_the_document_json() {
    let document = skin_quad(0.25, Some(true), ShadingClass::Cloth);
    assert!(document.contains("\"physicalSpecular\":true"), "document must record the opt-in");
    // `render_typed` receives the serialized document, so a successful render
    // proves the field survives JSON serialization and parsing.
    let physical = center(&render(&document, vec![Pass::Material]), "material");
    let legacy = center(&render(&skin_quad(0.25, None, ShadingClass::Cloth), vec![Pass::Material]), "material");
    assert_ne!(physical, legacy);
    // Without the flag the class default (off) is serialized.
    let rebuilt = skin_quad(0.25, None, ShadingClass::Cloth);
    assert!(rebuilt.contains("\"physicalSpecular\":false"));
}

/// Independent double-precision hemisphere quadrature over the public Boost
/// model: total reflected energy never exceeds incident energy.
#[test]
fn open3d_acceptance_hemisphere_energy_stays_below_incident() {
    let f0 = [f64::from(dielectric_f0(1.5)) as f32; 3];
    for roughness in [0.2f32, 0.6] {
        for cos_v in [1.0f64, 0.4] {
            let polar = 512usize;
            let azimuth = 32usize;
            let sin_v = (1.0f64 - cos_v * cos_v).sqrt();
            let view = [sin_v as f32, 0.0, cos_v as f32];
            let d_theta = std::f64::consts::FRAC_PI_2 / polar as f64;
            let d_phi = 2.0 * std::f64::consts::PI / azimuth as f64;
            let mut total = 0.0f64;
            for i in 0..polar {
                let theta = (i as f64 + 0.5) * d_theta;
                let (sin_t, cos_t) = (theta.sin(), theta.cos());
                for j in 0..azimuth {
                    let phi = (j as f64 + 0.5) * d_phi;
                    let light = [(sin_t * phi.cos()) as f32, (sin_t * phi.sin()) as f32, cos_t as f32];
                    let shading = shade_direct(&DirectLight {
                        normal: [0.0, 0.0, 1.0],
                        view,
                        light,
                        base_color: [1.0; 3],
                        f0,
                        roughness,
                        lobes: &[ReflectionLobe::full(roughness)],
                    });
                    let diffuse = diffuse_lambert([1.0; 3], &shading);
                    total += (f64::from(shading.specular[0]) + f64::from(diffuse[0])) * sin_t * d_theta * d_phi;
                }
            }
            println!("OPEN3D_ENERGY roughness={roughness} cos={cos_v} total={total:.6}");
            assert!(total <= 1.0 + 1e-4, "reflected energy {total} exceeded incident for roughness {roughness} cos {cos_v}");
        }
    }
}