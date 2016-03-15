//! Character map-binding acceptance: synthetic PNG fixtures drive the face-protect,
//! bang, hair-flow, root/tip and eye-catchlight slots.
//!
//! No face artwork or human reference is produced: every map is a small
//! procedurally generated RGBA PNG encoded in memory. The overlay still consumes
//! the single authoritative R1 review frame; these tests only read deterministic
//! pixels, UV channels and report values from that frame.

use open3d::command::{
    Command, CornerNormalSample, MaterialStylePatch, ModelingCommand, ShadingClass, TextureBindingPatch,
    TextureUsageStyle, UvSample,
};
use open3d::doc::{apply_commands, new_document};
use open3d::review::{Camera, Pass, RenderRequest, ReviewOptions, Shade, pass_name, render_typed};
use media_image::DecodeLimits;
use media_mesh::base64;

fn modeling(command: ModelingCommand) -> Command {
    Command::Modeling(command)
}

fn camera() -> Camera {
    Camera::orthographic([0.0, 0.0, 500.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 20.0).expect("a camera")
}

fn request(light: [f32; 3], ambient: f32, background: [u8; 3]) -> RenderRequest {
    RenderRequest {
        camera: camera(),
        width: 40,
        height: 40,
        pose: None,
        clip: None,
        options: ReviewOptions { passes: vec![Pass::Toon], shade: Shade { background, light, ambient, ..Shade::default() }, ..ReviewOptions::default() },
    }
}

struct Image {
    width: u32,
    rgba: Vec<u8>,
}

fn decode(result: &open3d::review::RenderResult) -> Image {
    let bytes = result.passes.iter().find(|e| pass_name(e.pass) == "toon").expect("toon").png.clone();
    let decoded = media_image::decode_png(&bytes, DecodeLimits::pixel_budget(1 << 24)).expect("a valid png");
    Image { width: decoded.bitmap.width, rgba: decoded.bitmap.rgba }
}

impl Image {
    fn pixel(&self, x: u32, y: u32) -> [u8; 3] {
        let off = (y as usize * self.width as usize + x as usize) * 4;
        [self.rgba[off], self.rgba[off + 1], self.rgba[off + 2]]
    }
}

fn png(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> String {
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            rgba.extend_from_slice(&f(x, y));
        }
    }
    let bytes = data_binary_png::encode_png(w, h, &rgba).expect("a png");
    base64::encode(&bytes)
}

/// The standard quad plus explicit UVs (`u` right, `v` up) so the synthetic maps
/// reach the same texels on the two sampled pixels.
fn quad_commands() -> Vec<Command> {
    vec![
        modeling(ModelingCommand::AddMesh {
            name: "quad".into(),
            positions: vec![[-10.0, -10.0, 0.0], [10.0, -10.0, 0.0], [10.0, 10.0, 0.0], [-10.0, 10.0, 0.0]],
            faces: vec![vec![0, 1, 2, 3]],
        }),
        modeling(ModelingCommand::Place { name: "quad".into(), definition: 0, transform: open3d::types::Trs::default() }),
        modeling(ModelingCommand::SetUvs {
            definition: 0,
            samples: vec![
                UvSample { face: 0, corner: 0, uv: [0.0, 0.0] },
                UvSample { face: 0, corner: 1, uv: [1.0, 0.0] },
                UvSample { face: 0, corner: 2, uv: [1.0, 1.0] },
                UvSample { face: 0, corner: 3, uv: [0.0, 1.0] },
            ],
        }),
    ]
}

fn add_texture(commands: &mut Vec<Command>, data: String) -> u16 {
    let index = commands.iter().filter(|c| matches!(c, Command::Modeling(ModelingCommand::TextureAdd { .. }))).count() as u16;
    commands.push(modeling(ModelingCommand::TextureAdd { name: format!("map-{index}"), media_type: Some("image/png".into()), data }));
    index
}

fn bind(commands: &mut Vec<Command>, index: u16, usage: TextureUsageStyle) {
    commands.push(modeling(ModelingCommand::SetTextureBinding {
        slot: 0,
        usage,
        texture: Some(index),
        patch: TextureBindingPatch::default(),
    }));
}

fn apply(commands: &[Command]) -> String {
    apply_commands(&new_document().expect("new"), commands, None).expect("apply").document
}

#[test]
fn r4_protect_map_lifts_the_protected_half_of_the_unlit_face() {
    // Light [0,1,0] leaves the +Z normal facing zero. The protect map holds 255 on
    // the left half and 0 on the right: the protected half keeps the ramp gain
    // while the unprotected half falls to the face shadow.
    let map = png(2, 2, |x, _| [if x == 0 { 255 } else { 0 }, 255, 255, 255]);
    let mut commands = quad_commands();
    commands.push(modeling(ModelingCommand::MaterialUpdate { slot: 0, color: Some("#ffffff".into()), metallic_factor: None, roughness_factor: None, normal_scale: None }));
    commands.push(modeling(ModelingCommand::SetMaterialStyle {
        slot: 0,
        patch: MaterialStylePatch {
            class: Some(ShadingClass::Skin),
            face_shadow: Some(1.0),
            face_protect: Some(1.0),
            ..MaterialStylePatch::default()
        },
    }));
    let tex = add_texture(&mut commands, map);
    bind(&mut commands, tex, TextureUsageStyle::FaceProtect);
    let document = apply(&commands);
    let image = decode(&render_typed(&document, &request([0.0, 1.0, 0.0], 0.0, [0, 0, 0])).expect("render"));
    let left = image.pixel(10, 20);
    let right = image.pixel(30, 20);
    eprintln!("protect left={left:?} right={right:?}");
    assert!(left[0] > right[0], "protected half keeps light: {left:?} vs {right:?}");
    assert!(right[0] < 40, "unprotected half falls to the shadow: {right:?}");
}

#[test]
fn r4_bang_map_dims_the_band_where_it_falls() {
    // A full protect map neutralises the base face shadow so only the bang
    // projection dims the band. Bang mask 255 on the top band (v>0.5), 0 below.
    let protect = png(2, 2, |_, _| [255, 255, 255, 255]);
    let bang = png(2, 2, |_, y| [if y == 0 { 255 } else { 0 }, 255, 255, 255]);
    let mut commands = quad_commands();
    commands.push(modeling(ModelingCommand::MaterialUpdate { slot: 0, color: Some("#ffffff".into()), metallic_factor: None, roughness_factor: None, normal_scale: None }));
    commands.push(modeling(ModelingCommand::SetMaterialStyle {
        slot: 0,
        patch: MaterialStylePatch {
            class: Some(ShadingClass::Skin),
            face_shadow: Some(1.0),
            face_protect: Some(1.0),
            bang_strength: Some(1.0),
            ..MaterialStylePatch::default()
        },
    }));
    let protect_tex = add_texture(&mut commands, protect);
    let bang_tex = add_texture(&mut commands, bang);
    bind(&mut commands, protect_tex, TextureUsageStyle::FaceProtect);
    bind(&mut commands, bang_tex, TextureUsageStyle::BangMask);
    let document = apply(&commands);
    let image = decode(&render_typed(&document, &request([0.0, 1.0, 0.0], 0.0, [0, 0, 0])).expect("render"));
    let top = image.pixel(20, 10);
    let bottom = image.pixel(20, 30);
    eprintln!("bang top={top:?} bottom={bottom:?}");
    assert!(top[0] < bottom[0], "bang band is dimmed: {top:?} vs {bottom:?}");
}

#[test]
fn r4_hair_flow_rotation_leaves_the_base_albedo_unchanged() {
    // Two flow fields rotated 90°: A = (u+1), B = (v+1). The strand direction
    // only moves the anisotropic lobe; the base colour must read identically.
    let flow_a = png(2, 2, |_, _| [255, 128, 255, 255]);
    let flow_b = png(2, 2, |_, _| [128, 255, 255, 255]);
    let sample = |map: String| -> [u8; 3] {
        let mut commands = quad_commands();
        commands.push(modeling(ModelingCommand::MaterialUpdate { slot: 0, color: Some("#808080".into()), metallic_factor: None, roughness_factor: None, normal_scale: None }));
        commands.push(modeling(ModelingCommand::SetMaterialStyle {
            slot: 0,
            patch: MaterialStylePatch {
                class: Some(ShadingClass::Hair),
                hair_aniso: Some(0.6),
                hair_root: Some(0.5),
                hair_tip: Some(0.5),
                ..MaterialStylePatch::default()
            },
        }));
        let flow_tex = add_texture(&mut commands, map);
        bind(&mut commands, flow_tex, TextureUsageStyle::HairFlow);
        let document = apply(&commands);
        decode(&render_typed(&document, &request([0.0, 0.0, 1.0], 1.0, [0, 0, 0])).expect("render")).pixel(20, 20)
    };
    let a = sample(flow_a);
    let b = sample(flow_b);
    eprintln!("flow a={a:?} b={b:?}");
    assert_eq!(a, b, "a 90° flow rotation does not touch the base albedo: {a:?} vs {b:?}");
}

#[test]
fn r4_root_tip_mask_gates_the_strand_highlight_along_the_strand() {
    // Green channel grows from root (v=0) to tip (v=1). The tip side carries the
    // root/tip enhancement, so the tip pixel reads brighter than the root side.
    let map = png(2, 2, |_, y| [255, if y == 0 { 255 } else { 0 }, 255, 255]);
    let mut commands = quad_commands();
    commands.push(modeling(ModelingCommand::MaterialUpdate { slot: 0, color: Some("#808080".into()), metallic_factor: None, roughness_factor: None, normal_scale: None }));
    commands.push(modeling(ModelingCommand::SetMaterialStyle {
        slot: 0,
        patch: MaterialStylePatch {
            class: Some(ShadingClass::Hair),
            hair_aniso: Some(0.6),
            hair_root: Some(0.2),
            hair_tip: Some(0.8),
            ..MaterialStylePatch::default()
        },
    }));
    let mask_tex = add_texture(&mut commands, map);
    bind(&mut commands, mask_tex, TextureUsageStyle::HairMask);
    let document = apply(&commands);
    let image = decode(&render_typed(&document, &request([0.0, 0.0, 1.0], 1.0, [0, 0, 0])).expect("render"));
    let tip = image.pixel(20, 10);
    let root = image.pixel(20, 30);
    eprintln!("root-tip tip={tip:?} root={root:?}");
    assert!(tip[0] >= root[0], "tip side keeps the strand enhancement: {tip:?} vs {root:?}");
}

#[test]
fn r4_eye_catchlight_toggle_changes_the_center_pixel() {
    // Tilted authored normal puts the broad glint term off the primary specular.
    // The secondary eye glint toggles on/off without touching the base ramp.
    let sample = |secondary: bool| -> [u8; 3] {
        let mut commands = quad_commands();
        commands.push(modeling(ModelingCommand::MaterialUpdate { slot: 0, color: Some("#202020".into()), metallic_factor: None, roughness_factor: None, normal_scale: None }));
        commands.push(modeling(ModelingCommand::SetCornerNormals {
            definition: 0,
            normals: (0..4).map(|corner| CornerNormalSample { face: 0, corner, normal: [1.0, 0.0, 0.0] }).collect(),
        }));
        commands.push(modeling(ModelingCommand::SetMaterialStyle {
            slot: 0,
            patch: MaterialStylePatch {
                class: Some(ShadingClass::Eye),
                specular_strength: Some(0.6),
                eye_secondary: Some(secondary),
                ..MaterialStylePatch::default()
            },
        }));
        let document = apply(&commands);
        decode(&render_typed(&document, &request([0.0, 0.0, 1.0], 0.2, [0, 0, 0])).expect("render")).pixel(20, 20)
    };
    let on = sample(true);
    let off = sample(false);
    eprintln!("eye glint on={on:?} off={off:?}");
    assert!(on[0] > off[0], "secondary eye glint brightens the eye: {on:?} vs {off:?}");
}
