//! Styled material pass scalar PBR factor and normal-scale acceptance.
//!
//! These cases force a non-empty `Styling` so `Pass::Material` runs through the
//! styled overlay (`styled.rs`) rather than the neutral Boost pass, and pin that
//! `metallicFactor`, `roughnessFactor` and `normalScale` reach shading.

use std::collections::BTreeMap;

use geometry::Affine3;
use media_image::DecodeLimits;
use media_mesh::{FaceId, Mesh, MeshDocument, TextureUsage};
use media_viewport::{Camera, Pass, ReviewOptions, Shade};
use open3d::document::style::{DefinitionNormals, Styling};
use open3d::review::{RenderRequest, RenderResult, render_styled};

const WIDTH: u32 = 40;
const HEIGHT: u32 = 40;
const BACKGROUND: [u8; 3] = [10, 20, 30];

fn camera() -> Camera {
    Camera::orthographic([0.0, 0.0, 500.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 20.0).expect("a camera")
}

fn quad_document() -> (MeshDocument, u16) {
    let mut doc = MeshDocument::new();
    let slot = doc.add_material("surface", "#808080").expect("slot");
    let mut mesh = Mesh::default();
    let bl = mesh.add_vertex([-10.0, -10.0, 0.0]);
    let br = mesh.add_vertex([10.0, -10.0, 0.0]);
    let tr = mesh.add_vertex([10.0, 10.0, 0.0]);
    let tl = mesh.add_vertex([-10.0, 10.0, 0.0]);
    let face = mesh.add_face(&[bl, br, tr, tl]).expect("a quad");
    mesh.set_material(face, slot).expect("face material");
    for (corner, uv) in [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]].into_iter().enumerate() {
        mesh.set_corner_uv(FaceId(0), corner, uv).expect("corner uv");
    }
    let definition = doc.add_definition("quad", mesh).expect("definition");
    doc.add_object("quad", definition, Affine3::IDENTITY).expect("object");
    (doc, slot)
}

fn non_empty_styling() -> Styling {
    let mut normals = DefinitionNormals::default();
    for vertex in 0..4 {
        normals.vertices.insert(vertex, [0.0, 0.0, 1.0]);
    }
    Styling { normals: BTreeMap::from([(0, normals)]), ..Styling::default() }
}

fn render_material(doc: &MeshDocument, light: [f32; 3], ambient: f32) -> Vec<u8> {
    let result: RenderResult = render_styled(
        doc,
        &non_empty_styling(),
        &RenderRequest {
            camera: camera(),
            width: WIDTH,
            height: HEIGHT,
            pose: None,
            clip: None,
            options: ReviewOptions {
                passes: vec![Pass::Material],
                shade: Shade { background: BACKGROUND, light, ambient, ..Shade::default() },
                ..ReviewOptions::default()
            },
        },
    )
    .expect("a styled render");
    let png = result
        .passes
        .iter()
        .find(|entry| open3d::review::pass_name(entry.pass) == "material")
        .expect("material pass")
        .png
        .clone();
    media_image::decode_png(&png, DecodeLimits::pixel_budget(1 << 24)).expect("decode").bitmap.rgba
}

fn center_rgb(rgba: &[u8]) -> [u8; 3] {
    let offset = (20 * WIDTH as usize + 20) * 4;
    [rgba[offset], rgba[offset + 1], rgba[offset + 2]]
}

fn srgb_to_linear(byte: u8) -> f32 {
    let value = f32::from(byte) / 255.0;
    if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
}

fn linear_to_srgb(value: f32) -> u8 {
    let value = value.clamp(0.0, 1.0);
    let srgb = if value <= 0.003_130_8 { 12.92 * value } else { 1.055 * value.powf(1.0 / 2.4) - 0.055 };
    (srgb * 255.0).round() as u8
}

#[test]
fn styled_material_untextured_scalar_factors_drive_the_pbr_lobe() {
    let (base, slot) = quad_document();
    let light = [0.3_f32, 0.2_f32, 0.932_737_9_f32];
    let ambient = 0.4_f32;

    let mut smooth_metal = base.clone();
    smooth_metal.set_material_pbr_factors(slot, Some(0.9), Some(0.08), None).expect("factors");
    let mut rough_metal = base.clone();
    rough_metal.set_material_pbr_factors(slot, Some(0.9), Some(0.62), None).expect("factors");
    let mut dielectric_smooth = base.clone();
    dielectric_smooth.set_material_pbr_factors(slot, Some(0.0), Some(0.08), None).expect("factors");
    let mut dielectric_rough = base.clone();
    dielectric_rough.set_material_pbr_factors(slot, Some(0.0), Some(0.9), None).expect("factors");

    let m0 = center_rgb(&render_material(&smooth_metal, light, ambient));
    let m1 = center_rgb(&render_material(&rough_metal, light, ambient));
    let d0 = center_rgb(&render_material(&dielectric_smooth, light, ambient));
    let d1 = center_rgb(&render_material(&dielectric_rough, light, ambient));

    assert_ne!(m0, m1, "metal roughness 0.08 and 0.62 must differ on a surface facing the light");
    assert_ne!(d0, d1, "dielectric roughness 0.08 and 0.9 must differ");
    // Metallic albedo darkens diffuse relative to the matte non-PBR path.
    let matte = center_rgb(&render_material(&base, light, ambient));
    assert!(m0[0] < matte[0] && m1[0] > m0[0], "metallic diffuse attenuation is active: m0={m0:?} m1={m1:?} matte={matte:?}");

    // Independent scalar formula check at the quad centre where normal = +Z.
    let ln = (light[0] * light[0] + light[1] * light[1] + light[2] * light[2]).sqrt();
    let n = [0.0_f32, 0.0, 1.0];
    let l = [light[0] / ln, light[1] / ln, light[2] / ln];
    let half = {
        let h = [l[0] + 0.0, l[1] + 0.0, l[2] + 1.0];
        let hl = (h[0] * h[0] + h[1] * h[1] + h[2] * h[2]).sqrt();
        [h[0] / hl, h[1] / hl, h[2] / hl]
    };
    let facing = n[0] * l[0] + n[1] * l[1] + n[2] * l[2];
    let intensity = ambient + (1.0 - ambient) * facing;
    let base_lin = [srgb_to_linear(0x80); 3];
    let ndh = (n[0] * half[0] + n[1] * half[1] + n[2] * half[2]).max(0.0);
    for (roughness, metallic, actual) in [(0.08_f32, 0.9_f32, m0), (0.62, 0.9, m1), (0.08, 0.0, d0), (0.9, 0.0, d1)] {
        let shininess = (2.0 / roughness.powi(4) - 2.0).clamp(1.0, 2048.0);
        let specular = ndh.powf(shininess);
        let expected = [
            linear_to_srgb(base_lin[0] * intensity * (1.0 - metallic * 0.85) + specular * (base_lin[0] * metallic + 0.04 * (1.0 - metallic))),
            linear_to_srgb(base_lin[1] * intensity * (1.0 - metallic * 0.85) + specular * (base_lin[1] * metallic + 0.04 * (1.0 - metallic))),
            linear_to_srgb(base_lin[2] * intensity * (1.0 - metallic * 0.85) + specular * (base_lin[2] * metallic + 0.04 * (1.0 - metallic))),
        ];
        assert_eq!(actual, expected, "roughness={roughness} metallic={metallic}");
    }
}

#[test]
fn styled_material_factors_multiply_metallic_roughness_texture_channels() {
    let (mut doc, slot) = quad_document();
    let mut mr_rgba = Vec::new();
    for _ in 0..4 {
        mr_rgba.extend_from_slice(&[0, 128, 255, 255]);
    }
    let mr_png = data_binary_png::encode_png(2, 2, &mr_rgba).expect("png");
    let tex = doc.add_texture("mr", "image/png", mr_png).expect("texture");
    doc.assign_texture_usage(slot, Some(tex), TextureUsage::MetallicRoughness).expect("mr binding");

    let light = [0.5_f32, 0.0, 0.866_025_4_f32];
    doc.set_material_pbr_factors(slot, Some(0.5), Some(0.5), None).expect("scaled factors");
    let scaled = center_rgb(&render_material(&doc, light, 0.5));

    doc.set_material_pbr_factors(slot, Some(1.0), Some(1.0), None).expect("unit factors");
    let unit = center_rgb(&render_material(&doc, light, 0.5));

    assert_ne!(scaled, unit, "0.5 factors must change an MR-mapped pixel");
    assert!(scaled[0] > unit[0], "halving roughness tightens the highlight at the half vector: {scaled:?} vs {unit:?}");
}

#[test]
fn styled_material_normal_scale_scales_normal_map_xy_tilt() {
    let (mut doc, slot) = quad_document();
    let tilt = [152_u8, 128, 248, 255];
    let nrm_png = data_binary_png::encode_png(2, 2, &tilt.repeat(4)).expect("png");
    let tex = doc.add_texture("normal", "image/png", nrm_png).expect("texture");
    doc.assign_texture_usage(slot, Some(tex), TextureUsage::Normal).expect("normal binding");

    let light = [0.42_f32, 0.0, 0.907_47_f32];
    doc.set_material_pbr_factors(slot, None, None, Some(0.0)).expect("scale 0");
    let zero = center_rgb(&render_material(&doc, light, 0.2));
    doc.set_material_pbr_factors(slot, None, None, Some(1.0)).expect("scale 1");
    let one = center_rgb(&render_material(&doc, light, 0.2));
    doc.set_material_pbr_factors(slot, None, None, Some(2.0)).expect("scale 2");
    let two = center_rgb(&render_material(&doc, light, 0.2));

    assert_ne!(zero, one, "normalScale=1 tilts the normal relative to normalScale=0: {zero:?} vs {one:?}");
    assert_ne!(one, two, "normalScale=2 tilts further than normalScale=1: {one:?} vs {two:?}");
    assert!(two[0] > one[0] && one[0] > zero[0], "positive X tangent tilt increases facing with +X light: {zero:?}, {one:?}, {two:?}");

    // Default normalScale (None) must equal scale=1.
    doc.set_material_pbr_factors(slot, None, None, None).expect("default scale");
    let default = center_rgb(&render_material(&doc, light, 0.2));
    assert_eq!(default, one, "omitted normalScale defaults to 1.0");
}
