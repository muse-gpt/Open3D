//! 53-G0 acceptance: per-pixel view direction, tangent handedness, and the
//! frozen 787f48d Toon / Material baseline.
//!
//! The baseline fixtures are synthetic quads rendered with the canonical
//! orthographic camera of the 46-R4/R5 tests. `cargo test` compares the live
//! PNG bytes against the files captured from the untouched 787f48d + Boost
//! 77fcd9c baseline before any G0 source change, plus the recorded SHA-256.
//! Set `OPEN3D_53_G0_CAPTURE=1` only on that pristine baseline to (re)write
//! the files.

use std::path::PathBuf;

use data_binary_png::encode_png;
use data_checksum::sha2::Sha256;
use media_mesh::base64::encode as base64_encode;
use open3d::command::{
    Command, MaterialStylePatch, ModelingCommand, OutlinePatch, OutlineSeams, ShadingClass, TextureBindingPatch,
    TextureUsageStyle,
};
use open3d::doc::{apply_commands, new_document};
use open3d::review::{
    Camera, Pass, PickRequest, RenderRequest, ReviewOptions, Shade, pass_name, pick_typed, render_typed,
};
use open3d::types::Trs;

const SIZE: u32 = 40;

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

fn style(patch: MaterialStylePatch) -> Command {
    modeling(ModelingCommand::SetMaterialStyle { slot: 0, patch })
}

fn texture(name: &str, width: u32, height: u32, rgba: &[u8]) -> Command {
    let data = base64_encode(&encode_png(width, height, rgba).expect("a png"));
    modeling(ModelingCommand::TextureAdd { name: name.to_owned(), media_type: Some("image/png".into()), data })
}

fn bind(usage: TextureUsageStyle, slot: u16) -> Command {
    modeling(ModelingCommand::SetTextureBinding {
        slot: 0,
        usage,
        texture: Some(slot),
        patch: TextureBindingPatch::default(),
    })
}

/// A twenty-millimetre square facing +Z with the four corner UVs.
fn quad_commands() -> Vec<Command> {
    vec![
        mesh_command(
            "quad",
            vec![[-10.0, -10.0, 0.0], [10.0, -10.0, 0.0], [10.0, 10.0, 0.0], [-10.0, 10.0, 0.0]],
            vec![vec![0, 1, 2, 3]],
        ),
        place("quad", 0),
        color(0, "#ffffff"),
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

fn build(commands: &[Command]) -> String {
    apply_commands(&new_document().expect("new"), commands, None).expect("apply").document
}

fn straight() -> Camera {
    Camera::orthographic([0.0, 0.0, 500.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 20.0).expect("a camera")
}

fn request(cam: Camera, passes: Vec<Pass>, light: [f32; 3], ambient: f32, background: [u8; 3]) -> RenderRequest {
    RenderRequest {
        camera: cam,
        width: SIZE,
        height: SIZE,
        pose: None,
        clip: None,
        options: ReviewOptions { passes, shade: Shade { background, light, ambient, ..Shade::default() }, ..ReviewOptions::default() },
    }
}

fn png_of(result: &open3d::review::RenderResult, pass: &str) -> Vec<u8> {
    result
        .passes
        .iter()
        .find(|entry| pass_name(entry.pass) == pass)
        .unwrap_or_else(|| panic!("missing {pass} pass"))
        .png
        .clone()
}

struct Image {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

fn decode(bytes: &[u8]) -> Image {
    let decoded = media_image::decode_png(bytes, media_image::DecodeLimits::pixel_budget(1 << 24)).expect("a valid png");
    let bitmap = decoded.bitmap;
    Image { width: bitmap.width, height: bitmap.height, rgba: bitmap.rgba }
}

impl Image {
    fn pixel(&self, x: u32, y: u32) -> [u8; 3] {
        let offset = (y as usize * self.width as usize + x as usize) * 4;
        [self.rgba[offset], self.rgba[offset + 1], self.rgba[offset + 2]]
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn sha256(bytes: &[u8]) -> String {
    hex(Sha256::digest(bytes).as_slice())
}

// ---------------------------------------------------------------------------
// Frozen 787f48d Toon / Material baseline
// ---------------------------------------------------------------------------

struct Fixture {
    name: &'static str,
    document: String,
    request: RenderRequest,
    pass: &'static str,
}

fn baseline_fixtures() -> Vec<Fixture> {
    // 2x2 base atlas in warm skin tones.
    let base: Vec<u8> = [
        [230u8, 190, 170], [205, 165, 145], [182, 142, 122], [214, 174, 154],
    ]
    .iter()
    .flat_map(|rgb| [rgb[0], rgb[1], rgb[2], 255])
    .collect();
    // 2x2 tangent-space normal map: mild +X / -Y / +Y tilts, z < 255 so the
    // renormalisation path is exercised.
    let normal: Vec<u8> = [
        [160u8, 96, 220], [96, 160, 220], [160, 160, 220], [128, 128, 235],
    ]
    .iter()
    .flat_map(|rgb| [rgb[0], rgb[1], rgb[2], 255])
    .collect();
    let protect: Vec<u8> = [96u8, 192, 64, 160].iter().flat_map(|r| [*r, 0, 0, 255]).collect();
    let bang: Vec<u8> = [16u8, 120, 200, 72].iter().flat_map(|r| [*r, 0, 0, 255]).collect();
    let flow: Vec<u8> = [[190u8, 110], [150, 150], [120, 170], [170, 130]]
        .iter()
        .flat_map(|p| [p[0], p[1], 0, 255])
        .collect();
    let hair_mask: Vec<u8> = [40u8, 120, 200, 240].iter().flat_map(|g| [0, *g, 0, 255]).collect();
    let packed: Vec<u8> = [
        [0u8, 90, 0], [0, 150, 255], [0, 210, 120], [0, 120, 40],
    ]
    .iter()
    .flat_map(|p| [p[0], p[1], p[2], 255])
    .collect();
    let roughness: Vec<u8> = [96u8, 160, 220, 128].iter().flat_map(|r| [*r, 0, 0, 255]).collect();
    let emission: Vec<u8> = [[40u8, 28, 12], [60, 36, 18], [20, 16, 10], [90, 60, 20]]
        .iter()
        .flat_map(|p| [p[0], p[1], p[2], 255])
        .collect();
    // One texel is fully transparent so the cutoff path owns a hole in the
    // outline / Material baseline too.
    let holed: Vec<u8> = [
        [230u8, 190, 170, 255], [230, 190, 170, 0], [205, 165, 145, 255], [214, 174, 154, 255],
    ]
    .iter()
    .flat_map(|p| [p[0], p[1], p[2], p[3]])
    .collect();

    let mut fixtures = Vec::new();

    // 1. Toon skin: R4 face shadow, protection, bang, rim, specular, emission.
    let mut commands = quad_commands();
    commands.push(texture("skin-base", 2, 2, &base));
    commands.push(texture("skin-normal", 2, 2, &normal));
    commands.push(texture("skin-protect", 2, 2, &protect));
    commands.push(texture("skin-bang", 2, 2, &bang));
    commands.push(texture("skin-emission", 2, 2, &emission));
    commands.push(texture("skin-rough", 2, 2, &roughness));
    commands.push(bind(TextureUsageStyle::Base, 0));
    commands.push(bind(TextureUsageStyle::Normal, 1));
    commands.push(bind(TextureUsageStyle::FaceProtect, 2));
    commands.push(bind(TextureUsageStyle::BangMask, 3));
    commands.push(bind(TextureUsageStyle::Emission, 4));
    commands.push(bind(TextureUsageStyle::Roughness, 5));
    commands.push(style(MaterialStylePatch {
        class: Some(ShadingClass::Skin),
        face_shadow: Some(0.8),
        face_softness: Some(0.35),
        face_protect: Some(0.6),
        bang_strength: Some(0.25),
        rim_strength: Some(0.7),
        rim_power: Some(3.0),
        specular_strength: Some(0.6),
        specular_power: Some(24.0),
        emission: Some([0.05, 0.04, 0.03]),
        emission_strength: Some(0.5),
        backlight: Some(0.2),
        ..MaterialStylePatch::default()
    }));
    fixtures.push(Fixture {
        name: "toon-skin",
        document: build(&commands),
        request: request(straight(), vec![Pass::Toon], [0.4, 0.3, 0.86], 0.25, [18, 22, 30]),
        pass: "toon",
    });

    // 2. Toon hair: anisotropic strand lobes, flow direction, transmission.
    let mut commands = quad_commands();
    commands.push(texture("hair-base", 2, 2, &base));
    commands.push(texture("hair-normal", 2, 2, &normal));
    commands.push(texture("hair-flow", 2, 2, &flow));
    commands.push(texture("hair-mask", 2, 2, &hair_mask));
    commands.push(bind(TextureUsageStyle::Base, 0));
    commands.push(bind(TextureUsageStyle::Normal, 1));
    commands.push(bind(TextureUsageStyle::HairFlow, 2));
    commands.push(bind(TextureUsageStyle::HairMask, 3));
    commands.push(style(MaterialStylePatch {
        class: Some(ShadingClass::Hair),
        hair_aniso: Some(0.7),
        hair_secondary: Some(0.35),
        hair_offset: Some(0.15),
        hair_root: Some(0.3),
        hair_tip: Some(0.8),
        hair_transmission: Some(0.25),
        rim_strength: Some(0.5),
        rim_power: Some(2.5),
        specular_strength: Some(0.4),
        specular_power: Some(32.0),
        ..MaterialStylePatch::default()
    }));
    fixtures.push(Fixture {
        name: "toon-hair",
        document: build(&commands),
        request: request(straight(), vec![Pass::Toon], [0.3, 0.5, 0.81], 0.3, [12, 14, 20]),
        pass: "toon",
    });

    // 3. Toon eye: secondary catchlight enabled.
    let mut commands = quad_commands();
    commands.push(texture("eye-base", 2, 2, &base));
    commands.push(texture("eye-normal", 2, 2, &normal));
    commands.push(bind(TextureUsageStyle::Base, 0));
    commands.push(bind(TextureUsageStyle::Normal, 1));
    commands.push(style(MaterialStylePatch {
        class: Some(ShadingClass::Eye),
        eye_secondary: Some(true),
        rim_strength: Some(0.4),
        rim_power: Some(4.0),
        specular_strength: Some(0.8),
        specular_power: Some(16.0),
        emission: Some([0.02, 0.01, 0.03]),
        emission_strength: Some(0.4),
        ..MaterialStylePatch::default()
    }));
    fixtures.push(Fixture {
        name: "toon-eye",
        document: build(&commands),
        request: request(straight(), vec![Pass::Toon], [0.2, 0.2, 0.96], 0.2, [10, 10, 16]),
        pass: "toon",
    });

    // 4. Material pass: packed metallic-roughness map, normal map, emission.
    let mut commands = quad_commands();
    commands.push(texture("mat-base", 2, 2, &base));
    commands.push(texture("mat-normal", 2, 2, &normal));
    commands.push(texture("mat-packed", 2, 2, &packed));
    commands.push(bind(TextureUsageStyle::Base, 0));
    commands.push(bind(TextureUsageStyle::Normal, 1));
    commands.push(bind(TextureUsageStyle::MetallicRoughness, 2));
    commands.push(style(MaterialStylePatch {
        emission: Some([0.03, 0.02, 0.01]),
        emission_strength: Some(0.4),
        specular_strength: Some(0.25),
        specular_power: Some(18.0),
        ..MaterialStylePatch::default()
    }));
    fixtures.push(Fixture {
        name: "material",
        document: build(&commands),
        request: request(straight(), vec![Pass::Material], [0.35, 0.25, 0.9], 0.2, [14, 16, 22]),
        pass: "material",
    });

    // 5. Material pass with alpha blend against the background.
    let mut commands = quad_commands();
    commands.push(texture("blend-base", 2, 2, &holed));
    commands.push(texture("blend-rough", 2, 2, &roughness));
    commands.push(bind(TextureUsageStyle::Base, 0));
    commands.push(bind(TextureUsageStyle::Roughness, 1));
    commands.push(style(MaterialStylePatch {
        emission: Some([0.01, 0.01, 0.01]),
        emission_strength: Some(0.3),
        ..MaterialStylePatch::default()
    }));
    fixtures.push(Fixture {
        name: "material-blend",
        document: build(&commands),
        request: request(straight(), vec![Pass::Material], [0.4, 0.2, 0.88], 0.3, [10, 20, 30]),
        pass: "material",
    });

    // 6. Toon outlines over two face groups, with a transparent hole.
    let mut commands = vec![
        mesh_command(
            "split",
            vec![
                [-10.0, -10.0, 0.0],
                [0.0, -10.0, 0.0],
                [10.0, -10.0, 0.0],
                [10.0, 10.0, 0.0],
                [0.0, 10.0, 0.0],
                [-10.0, 10.0, 0.0],
            ],
            vec![vec![0, 1, 4, 5], vec![1, 2, 3, 4]],
        ),
        place("split", 0),
        color(0, "#d8b4a0"),
        modeling(ModelingCommand::SetUvs {
            definition: 0,
            samples: vec![
                open3d::command::UvSample { face: 0, corner: 0, uv: [0.0, 0.0] },
                open3d::command::UvSample { face: 0, corner: 1, uv: [0.5, 0.0] },
                open3d::command::UvSample { face: 0, corner: 2, uv: [0.5, 1.0] },
                open3d::command::UvSample { face: 0, corner: 3, uv: [0.0, 1.0] },
                open3d::command::UvSample { face: 1, corner: 0, uv: [0.5, 0.0] },
                open3d::command::UvSample { face: 1, corner: 1, uv: [1.0, 0.0] },
                open3d::command::UvSample { face: 1, corner: 2, uv: [1.0, 1.0] },
                open3d::command::UvSample { face: 1, corner: 3, uv: [0.5, 1.0] },
            ],
        }),
        modeling(ModelingCommand::GroupFaces { definition: 0, name: "left".into(), by: open3d::command::FaceSelection::Ids { ids: vec![0] } }),
        modeling(ModelingCommand::GroupFaces { definition: 0, name: "right".into(), by: open3d::command::FaceSelection::Ids { ids: vec![1] } }),
        texture("outline-base", 2, 2, &base),
        bind(TextureUsageStyle::Base, 0),
        style(MaterialStylePatch {
            class: Some(ShadingClass::Cloth),
            transparency_cutoff: Some(0.5),
            rim_strength: Some(0.5),
            rim_power: Some(2.0),
            ..MaterialStylePatch::default()
        }),
        modeling(ModelingCommand::SetOutline {
            patch: OutlinePatch {
                enabled: Some(true),
                color: Some([20, 18, 30]),
                width: Some(2.0),
                seams: Some(OutlineSeams::Groups),
                ..OutlinePatch::default()
            },
        }),
    ];
    // Put the hole on the second face: a fully transparent texel in the
    // right-hand half of the atlas (u in [0.5,1) stays on the scaled corner
    // UVs), so the hole is deterministic in the middle of the right face.
    commands.push(texture("outline-hole", 2, 2, &holed));
    commands.push(bind(TextureUsageStyle::Mask, 1));
    fixtures.push(Fixture {
        name: "toon-outline",
        document: build(&commands),
        request: request(straight(), vec![Pass::Toon], [0.3, 0.4, 0.86], 0.3, [255, 255, 255]),
        pass: "toon",
    });

    fixtures
}

fn baseline_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("baselines").join("53-g0")
}

/// The frozen baseline captured from the untouched 787f48d + Boost 77fcd9c
/// sources before G0 changed any source. PNG SHA-256 in fixture order.
const BASELINE_SHA256: &[(&str, &str)] = &[
    ("toon-skin", "c500c6e92d290290c2e1c900ac9961ce37a15a9fe8425e172bdc11e3430c77e1"),
    ("toon-hair", "da6c0ba5d848624b19649957baf7564d259672cde5e43827606b85c4115248ae"),
    ("toon-eye", "fe3201387e37ee89615307e780a1c61cece30dd00edf46cc86593b2dc4fbb212"),
    ("material", "7fc7afc291f662384848ba9ad7af393433767b994791c03b761b0c0068898303"),
    ("material-blend", "09a7e33089267c2dfe8cbc3371b634c24fd2dee4dd363f7dd9dcde5130afbd68"),
    ("toon-outline", "b04a616b33d5b11b701aaed48bc121ba0ef6ad94c5081dcf5e17d3e72b024b52"),
];

#[test]
fn old_toon_and_material_match_the_787f48d_baseline_bytes() {
    let capture = std::env::var("OPEN3D_53_G0_CAPTURE").is_ok();
    let dir = baseline_dir();
    if capture {
        std::fs::create_dir_all(&dir).expect("baseline dir");
    }
    let mut seen = Vec::new();
    for fixture in baseline_fixtures() {
        let result = render_typed(&fixture.document, &fixture.request).expect("a render");
        let live = png_of(&result, fixture.pass);
        let path = dir.join(format!("{}.png", fixture.name));
        if capture {
            std::fs::write(&path, &live).expect("write baseline");
            println!("CAPTURE {} {} {}", fixture.name, live.len(), sha256(&live));
        } else {
            let frozen = std::fs::read(&path).unwrap_or_else(|error| panic!("missing baseline {}: {error}", path.display()));
            let live_hash = sha256(&live);
            let frozen_hash = sha256(&frozen);
            assert_eq!(
                live, frozen,
                "{} changed against the 787f48d baseline: live sha256 {live_hash}, frozen {frozen_hash}",
                fixture.name
            );
            let expected = BASELINE_SHA256
                .iter()
                .find(|(name, _)| *name == fixture.name)
                .map(|(_, hash)| *hash)
                .unwrap_or_else(|| panic!("no recorded hash for {}", fixture.name));
            assert_eq!(live_hash, expected, "{} recorded sha256", fixture.name);
            println!("BASELINE {} bytes={} sha256={}", fixture.name, live.len(), live_hash);
        }
        seen.push(fixture.name);
    }
    if !capture {
        assert_eq!(seen.len(), BASELINE_SHA256.len());
    }
}

// ---------------------------------------------------------------------------
// Per-pixel view direction
// ---------------------------------------------------------------------------

fn perspective() -> Camera {
    Camera::perspective([0.0, 0.0, 60.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 30.0).expect("a camera")
}

fn spec_pixel(document: &str, cam: Camera, light: [f32; 3], x: u32) -> [u8; 3] {
    let result = render_typed(document, &request(cam, vec![Pass::Toon], light, 0.0, [0, 0, 0])).expect("a render");
    decode(&png_of(&result, "toon")).pixel(x, SIZE / 2)
}

/// Hand pinhole reconstruction for a square frame: pixel centre → ray → plane
/// z = 0 → unit view vector toward the eye. Independent of Boost and Open3D.
fn pinhole_view(eye: [f64; 3], fov_deg: f64, pixel: [f64; 2], side: f64, plane_z: f64) -> [f64; 3] {
    let tan = (fov_deg.to_radians() / 2.0).tan();
    let nx = 2.0 * pixel[0] / side - 1.0;
    let ny = 1.0 - 2.0 * pixel[1] / side;
    // Camera looks down -Z, up +Y, right +X, so the ray direction is
    // normalize([nx*tan, ny*tan, -1]).
    let ray = [nx * tan, ny * tan, -1.0];
    let t = (plane_z - eye[2]) / ray[2];
    let point = [eye[0] + ray[0] * t, eye[1] + ray[1] * t, plane_z];
    let view = [eye[0] - point[0], eye[1] - point[1], eye[2] - point[2]];
    let length = (view[0] * view[0] + view[1] * view[1] + view[2] * view[2]).sqrt();
    [view[0] / length, view[1] / length, view[2] / length]
}

fn reflect_off_z(view: [f64; 3]) -> [f64; 3] {
    // R = reflect(-V, N) with N = +Z = 2(N·V)N − V.
    [-view[0], -view[1], view[2]]
}

fn angle_deg(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    dot.clamp(-1.0, 1.0).acos().to_degrees()
}

fn half_dot_z(light: [f64; 3], view: [f64; 3]) -> f64 {
    let h = [light[0] + view[0], light[1] + view[1], light[2] + view[2]];
    let length = (h[0] * h[0] + h[1] * h[1] + h[2] * h[2]).sqrt();
    h[2] / length
}

#[test]
fn perspective_view_is_per_pixel_while_orthographic_stays_constant() {
    // Flat grey quad, no ramp tint, zero ambient: the pixel is
    // intensity * base + spec with spec = specular_strength * (N·H)^power.
    let mut commands = quad_commands();
    commands.push(color(0, "#808080"));
    commands.push(style(MaterialStylePatch {
        class: Some(ShadingClass::Classic),
        rim_strength: Some(0.0),
        specular_strength: Some(1.0),
        specular_power: Some(24.0),
        emission: Some([0.0, 0.0, 0.0]),
        emission_strength: Some(0.0),
        ..MaterialStylePatch::default()
    }));
    let document = build(&commands);
    let light = [0.8f32, 0.0, 0.6];

    // Hand pinhole: quad spans ±10 mm at z = 0, eye at z = 60, 32 px frame.
    let side = 32.0;
    let left_px = 8.0;
    let right_px = 22.0;
    let view_left = pinhole_view([0.0, 0.0, 60.0], 30.0, [left_px + 0.5, 16.5], side, 0.0);
    let view_right = pinhole_view([0.0, 0.0, 60.0], 30.0, [right_px + 0.5, 16.5], side, 0.0);
    let r_left = reflect_off_z(view_left);
    let r_right = reflect_off_z(view_right);
    let spread = angle_deg(r_left, r_right);
    assert!(spread > 0.5, "pinhole reflections at the two points must separate: {spread}°");
    let ndl = 0.6f64; // N·L for this light
    let hand_spec_left = half_dot_z([0.8, 0.0, 0.6], view_left).powf(24.0);
    let hand_spec_right = half_dot_z([0.8, 0.0, 0.6], view_right).powf(24.0);
    assert!(hand_spec_right > hand_spec_left, "hand pinhole: right {hand_spec_right} > left {hand_spec_left}");
    assert!(ndl > 0.0);

    let perspective_cam = |eye: [f32; 3]| {
        Camera::perspective(eye, [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 30.0).expect("a camera")
    };
    let _ = perspective;
    let mut req = request(perspective_cam([0.0, 0.0, 60.0]), vec![Pass::Toon], light, 0.0, [0, 0, 0]);
    req.width = 32;
    req.height = 32;
    let result = render_typed(&document, &req).expect("a render");
    let image = decode(&png_of(&result, "toon"));
    let centre = image.pixel(16, 16)[0];
    let left = image.pixel(8, 16)[0];
    let right = image.pixel(22, 16)[0];
    println!(
        "READING perspective spread={spread:.3}deg hand_spec left={hand_spec_left:.6} right={hand_spec_right:.6} bytes left={left} centre={centre} right={right}"
    );
    assert!(
        left < centre && centre < right,
        "perspective per-pixel view must order left < centre < right from the hand pinhole: left={left} centre={centre} right={right}"
    );

    // Orthographic: the same two points share one view vector, the reflection
    // angle is zero, and every pixel reads the same byte.
    let ortho_spread = {
        let view = [0.0f64, 0.0, 1.0];
        angle_deg(reflect_off_z(view), reflect_off_z(view))
    };
    assert!(ortho_spread <= 0.5, "orthographic reflections coincide: {ortho_spread}°");
    let mut req = request(straight(), vec![Pass::Toon], light, 0.0, [0, 0, 0]);
    req.width = 32;
    req.height = 32;
    let result = render_typed(&document, &req).expect("a render");
    let image = decode(&png_of(&result, "toon"));
    let left = image.pixel(8, 16);
    let centre = image.pixel(16, 16);
    let right = image.pixel(22, 16);
    assert_eq!(left, centre, "orthographic view is constant across the quad: {left:?} vs {centre:?}");
    assert_eq!(centre, right, "orthographic view is constant across the quad: {centre:?} vs {right:?}");
    println!("READING orthographic spread={ortho_spread:.3}deg bytes left={left:?} centre={centre:?} right={right:?}");
    let _ = spec_pixel;
}

// ---------------------------------------------------------------------------
// Tangent handedness with mirrored UVs
// ---------------------------------------------------------------------------

fn normal_map_document(texel: [u8; 4], mirrored_u: bool) -> String {
    let mut commands = quad_commands();
    if mirrored_u {
        commands.retain(|command| !matches!(command, Command::Modeling(ModelingCommand::SetUvs { .. })));
        commands.push(modeling(ModelingCommand::SetUvs {
            definition: 0,
            samples: vec![
                open3d::command::UvSample { face: 0, corner: 0, uv: [1.0, 0.0] },
                open3d::command::UvSample { face: 0, corner: 1, uv: [0.0, 0.0] },
                open3d::command::UvSample { face: 0, corner: 2, uv: [0.0, 1.0] },
                open3d::command::UvSample { face: 0, corner: 3, uv: [1.0, 1.0] },
            ],
        }));
    }
    commands.push(texture("map", 1, 1, &texel));
    commands.push(bind(TextureUsageStyle::Normal, 0));
    commands.push(color(0, "#808080"));
    // Non-empty styling so the Open3D Material path (shade_material) is used.
    commands.push(style(MaterialStylePatch { emission: Some([0.0, 0.0, 0.0]), emission_strength: Some(0.0), ..MaterialStylePatch::default() }));
    build(&commands)
}

fn material_pixel(document: &str, light: [f32; 3]) -> [u8; 3] {
    let result = render_typed(document, &request(straight(), vec![Pass::Material], light, 0.1, [0, 0, 0])).expect("a render");
    decode(&png_of(&result, "material")).pixel(SIZE / 2, SIZE / 2)
}

#[test]
fn mirrored_uv_keeps_the_normal_map_green_axis_and_mirrors_the_red_axis() {
    // Green channel only: texel tilts the normal toward +V. Mirrored U flips
    // the interpolated tangent, so the bitangent needs its handedness sign;
    // without it the mirrored quad would light up from -Y instead of +Y.
    let green_tilt = [128u8, 210, 128, 255];
    let normal_uv = normal_map_document(green_tilt, false);
    let mirrored_uv = normal_map_document(green_tilt, true);
    let normal_up = material_pixel(&normal_uv, [0.0, 1.0, 0.0]);
    let mirrored_up = material_pixel(&mirrored_uv, [0.0, 1.0, 0.0]);
    let normal_down = material_pixel(&normal_uv, [0.0, -1.0, 0.0]);
    let mirrored_down = material_pixel(&mirrored_uv, [0.0, -1.0, 0.0]);
    assert_eq!(normal_up, mirrored_up, "+V tilt lights equally on both UV layouts: {normal_up:?} vs {mirrored_up:?}");
    assert_eq!(normal_down, mirrored_down, "-V tilt lights equally on both layouts: {normal_down:?} vs {mirrored_down:?}");
    println!("READING mirrored green tilt: normal up={normal_up:?} mirrored up={mirrored_up:?} normal down={normal_down:?} mirrored down={mirrored_down:?}");
    assert!(mirrored_up[0] > mirrored_down[0] + 40, "the mirrored quad keeps +V on the green axis: up={mirrored_up:?} down={mirrored_down:?}");

    // Red channel only: texel tilts toward +U. Mirroring U inverts the world
    // tangent, so the same texel tilts toward -X on the mirrored quad; the
    // mirrored layout under +X light equals the normal layout under -X light.
    let red_tilt = [210u8, 128, 128, 255];
    let normal_uv = normal_map_document(red_tilt, false);
    let mirrored_uv = normal_map_document(red_tilt, true);
    let normal_plus_x = material_pixel(&normal_uv, [1.0, 0.0, 0.0]);
    let normal_minus_x = material_pixel(&normal_uv, [-1.0, 0.0, 0.0]);
    let mirrored_plus_x = material_pixel(&mirrored_uv, [1.0, 0.0, 0.0]);
    let mirrored_minus_x = material_pixel(&mirrored_uv, [-1.0, 0.0, 0.0]);
    assert!(normal_plus_x[0] > normal_minus_x[0] + 40, "normal UV tilts +X: {normal_plus_x:?} vs {normal_minus_x:?}");
    assert!(mirrored_minus_x[0] > mirrored_plus_x[0] + 40, "mirrored UV tilts -X: {mirrored_minus_x:?} vs {mirrored_plus_x:?}");
    assert_eq!(normal_plus_x, mirrored_minus_x, "mirror symmetry: {normal_plus_x:?} vs {mirrored_minus_x:?}");
    assert_eq!(normal_minus_x, mirrored_plus_x, "mirror symmetry: {normal_minus_x:?} vs {mirrored_plus_x:?}");
    println!(
        "READING mirrored red tilt: normal +X={normal_plus_x:?} -X={normal_minus_x:?} mirrored +X={mirrored_plus_x:?} -X={mirrored_minus_x:?}"
    );
}

// ---------------------------------------------------------------------------
// Appearance switching never moves visibility channels
// ---------------------------------------------------------------------------

#[test]
fn switching_between_toon_and_material_keeps_visibility_and_pick_identical() {
    // Quad with a base atlas whose second texel is fully transparent, cut by
    // the styled alpha cutoff so one quadrant is a real hole in the frame.
    // Right-hand atlas column is fully transparent: with the 0.5 cutoff the
    // right half of the quad is a real hole in the shared frame.
    let atlas: Vec<u8> = [
        [220u8, 120, 90, 255], [220, 120, 90, 0], [90, 140, 220, 255], [200, 200, 90, 0],
    ]
    .iter()
    .flat_map(|p| [p[0], p[1], p[2], p[3]])
    .collect();
    let mut commands = quad_commands();
    commands.push(texture("hole-atlas", 2, 2, &atlas));
    commands.push(bind(TextureUsageStyle::Base, 0));
    commands.push(style(MaterialStylePatch {
        class: Some(ShadingClass::Skin),
        transparency_cutoff: Some(0.5),
        rim_strength: Some(0.6),
        rim_power: Some(2.0),
        specular_strength: Some(0.5),
        specular_power: Some(20.0),
        ..MaterialStylePatch::default()
    }));
    let document = build(&commands);

    let toon_request = request(straight(), vec![Pass::Toon, Pass::Depth, Pass::ObjectId], [0.3, 0.2, 0.93], 0.2, [10, 20, 30]);
    let material_request = request(straight(), vec![Pass::Material, Pass::Depth, Pass::ObjectId], [0.3, 0.2, 0.93], 0.2, [10, 20, 30]);
    let toon = render_typed(&document, &toon_request).expect("toon");
    let material = render_typed(&document, &material_request).expect("material");
    assert_eq!(toon.covered_pixels, material.covered_pixels, "coverage is owned by the shared frame");
    assert_ne!(png_of(&toon, "toon"), png_of(&material, "material"), "the two appearances do differ");
    for channel in ["depth", "objectId"] {
        assert_eq!(png_of(&toon, channel), png_of(&material, channel), "{channel} pass is shared by both appearances");
    }

    // Every pixel picks the same hit under both appearances and through the
    // neutral path; the transparent quadrant is a hole (no hit, background).
    let solid_toon = decode(&png_of(&toon, "toon"));
    let solid_material = decode(&png_of(&material, "material"));
    let mut hole_pixels = 0;
    let mut solid_pixels = 0;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let pick_request = PickRequest { camera: straight(), width: SIZE, height: SIZE, x, y, pose: None, clip: None };
            let styled_pick = pick_typed(&document, &pick_request).expect("pick");
            if let Some(hit) = &styled_pick.hit {
                solid_pixels += 1;
                assert!((hit.depth_mm - 500.0).abs() < 1e-3, "depth at ({x},{y}) stays 500 mm: {}", hit.depth_mm);
                assert_eq!(hit.material, 0);
                assert!(solid_pick_matches_plain(&document, &pick_request));
            } else {
                hole_pixels += 1;
                assert_eq!(solid_toon.pixel(x, y), [10, 20, 30], "toon shows background in the hole at ({x},{y})");
                assert_eq!(solid_material.pixel(x, y), [10, 20, 30], "material shows background in the hole at ({x},{y})");
            }
        }
    }
    println!(
        "READING visibility switch covered toon={} material={} hole={hole_pixels} solid={solid_pixels} depth/objectId png equal=true",
        toon.covered_pixels, material.covered_pixels
    );
    assert!(hole_pixels > 200 && solid_pixels > 200, "the frame has both a real hole and solid area: hole={hole_pixels} solid={solid_pixels}");
    let hole_probe = PickRequest { camera: straight(), width: SIZE, height: SIZE, x: 30, y: 10, pose: None, clip: None };
    assert!(pick_typed(&document, &hole_probe).expect("pick").hit.is_none(), "right atlas half is a transparent hole");
    let solid_probe = PickRequest { camera: straight(), width: SIZE, height: SIZE, x: 10, y: 10, pose: None, clip: None };
    assert!(pick_typed(&document, &solid_probe).expect("pick").hit.is_some(), "left atlas half stays solid");

    // The neutral (unstyled, untextured) path answers the same pick at a solid
    // pixel, so the styled appearance never moves what is under the cursor.
    let plain = build(&quad_commands_no_style());
    for (x, y) in [(5, 5), (10, 30), (15, 20)] {
        let pick_request = PickRequest { camera: straight(), width: SIZE, height: SIZE, x, y, pose: None, clip: None };
        assert_eq!(pick_typed(&document, &pick_request).expect("styled pick"), pick_typed(&plain, &pick_request).expect("plain pick"));
    }
}

fn solid_pick_matches_plain(document: &str, pick_request: &PickRequest) -> bool {
    let plain = build(&quad_commands_no_style());
    pick_typed(document, pick_request).expect("styled pick") == pick_typed(&plain, pick_request).expect("plain pick")
}

fn quad_commands_no_style() -> Vec<Command> {
    let mut commands = vec![
        mesh_command(
            "quad",
            vec![[-10.0, -10.0, 0.0], [10.0, -10.0, 0.0], [10.0, 10.0, 0.0], [-10.0, 10.0, 0.0]],
            vec![vec![0, 1, 2, 3]],
        ),
        place("quad", 0),
        color(0, "#808080"),
    ];
    commands.push(modeling(ModelingCommand::SetUvs {
        definition: 0,
        samples: vec![
            open3d::command::UvSample { face: 0, corner: 0, uv: [0.0, 0.0] },
            open3d::command::UvSample { face: 0, corner: 1, uv: [1.0, 0.0] },
            open3d::command::UvSample { face: 0, corner: 2, uv: [1.0, 1.0] },
            open3d::command::UvSample { face: 0, corner: 3, uv: [0.0, 1.0] },
        ],
    }));
    commands
}