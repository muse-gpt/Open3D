//! Styling acceptance: cel classes, texture samplers, authored normals and outlines.
//!
//! Every scene is synthetic and every assertion is a pixel or report value the
//! contract makes deterministic: a camera sized so millimetres map to pixels
//! by hand, flat lighting directions, and tiny PNG fixtures.

use open3d::command::{
    Command, CornerNormalSample, CornerRef, FaceSelection, MaterialStylePatch, ModelingCommand, ModelingResult, OutlinePatch,
    OutlineSeams, ShadingClass, SurfaceResponse, TextureBindingPatch, TextureUsageStyle, UvSample, WrapMode, FilterMode,
};
use open3d::doc::{apply_commands, new_document, stamp_typed, summary_typed};
use open3d::review::{Camera, Pass, PickRequest, RenderRequest, RenderResult, ReviewOptions, Shade, pass_name, pick_typed, render_typed};
use open3d::types::Trs;
use serde_json::Value;

const CORNERS_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAFklEQVR4nGP4z8DwHwwZGP7//w9kAABHygj4/BTyWgAAAABJRU5ErkJggg==";
const HALF_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4//9/AwAJfAN+TrsbXQAAAABJRU5ErkJggg==";
const MASK_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNwcHD4DwADRAHA6ce2AgAAAABJRU5ErkJggg==";
const EMIT_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgYPj/HwADAgH/5ncLrgAAAABJRU5ErkJggg==";

fn run(document: &str, commands: &[Command]) -> String {
    apply_commands(document, commands, None).expect("the batch applies").document
}

fn modeling(command: ModelingCommand) -> Command {
    Command::Modeling(command)
}

fn mesh_command(name: &str, positions: Vec<[f32; 3]>, faces: Vec<Vec<u32>>) -> Command {
    modeling(ModelingCommand::AddMesh { name: name.to_owned(), positions, faces })
}

fn place(name: &str, definition: u32) -> Command {
    modeling(ModelingCommand::Place { name: name.to_owned(), definition, transform: Trs::default() })
}

fn place_at(name: &str, definition: u32, translation: [f32; 3]) -> Command {
    modeling(ModelingCommand::Place {
        name: name.to_owned(),
        definition,
        transform: Trs { translation, ..Trs::default() },
    })
}

fn color(slot: u16, hex: &str) -> Command {
    modeling(ModelingCommand::MaterialUpdate { slot, color: Some(hex.to_owned()), metallic_factor: None, roughness_factor: None, normal_scale: None })
}

/// A twenty-millimetre square filling the frame, with one quad and optional atlas.
fn quad_commands(with_uv: bool) -> Vec<Command> {
    let mut commands = vec![
        mesh_command("quad", vec![[-10.0, -10.0, 0.0], [10.0, -10.0, 0.0], [10.0, 10.0, 0.0], [-10.0, 10.0, 0.0]], vec![vec![0, 1, 2, 3]]),
        place("quad", 0),
        color(0, "#ffffff"),
    ];
    if with_uv {
        commands.push(modeling(ModelingCommand::SetUvs {
            definition: 0,
            samples: vec![
                UvSample { face: 0, corner: 0, uv: [0.0, 0.0] },
                UvSample { face: 0, corner: 1, uv: [1.0, 0.0] },
                UvSample { face: 0, corner: 2, uv: [1.0, 1.0] },
                UvSample { face: 0, corner: 3, uv: [0.0, 1.0] },
            ],
        }));
    }
    commands
}

fn quad(with_uv: bool) -> String {
    let empty = new_document().expect("new");
    run(&empty, &quad_commands(with_uv))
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
        options: ReviewOptions {
            passes,
            shade: Shade { background, light, ambient, ..Shade::default() },
            ..ReviewOptions::default()
        },
    }
}

fn straight() -> Camera {
    camera([0.0, 0.0, 500.0], 20.0)
}

fn png(result: &RenderResult, pass: &str) -> Vec<u8> {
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

fn style(commands: &mut Vec<Command>, slot: u16, patch: MaterialStylePatch) {
    commands.push(modeling(ModelingCommand::SetMaterialStyle { slot, patch }));
}

fn render(document: &str, cam: Camera, passes: Vec<Pass>, light: [f32; 3], ambient: f32, background: [u8; 3]) -> Image {
    let result = render_typed(document, &request(cam, passes, light, ambient, background)).expect("a render");
    decode(&png(&result, "toon"))
}

#[test]
fn shading_classes_produce_distinct_toon_pixels_and_parameters_apply() {
    let mut seen = Vec::new();
    for class in [ShadingClass::Classic, ShadingClass::Skin, ShadingClass::Hair, ShadingClass::Cloth, ShadingClass::Metal, ShadingClass::Eye] {
        let mut commands = quad_commands(false);
        style(&mut commands, 0, MaterialStylePatch { class: Some(class), ..MaterialStylePatch::default() });
        let document = run(&new_document().expect("new"), &commands);
        let image = render(&document, straight(), vec![Pass::Toon], [0.0, 1.0, 0.0], 0.0, [0, 0, 0]);
        let pixel = image.pixel(20, 20);
        assert!(seen.iter().all(|other| other != &pixel), "{} must not share another class pixel: {pixel:?}", class.name());
        seen.push(pixel);
        match class {
            ShadingClass::Classic => {
                assert!(pixel.iter().all(|value| value.abs_diff(212) <= 1), "classic shadow band is 0.66 linear: {pixel:?}");
            }
            ShadingClass::Skin => {
                assert!(pixel[0] > pixel[2] + 8, "skin shadow is warm: {pixel:?}");
                assert!(pixel[0].abs_diff(223) <= 2 && pixel[2].abs_diff(204) <= 2, "skin shadow uses its tint: {pixel:?}");
            }
            ShadingClass::Hair => assert!(pixel[2] > pixel[0], "hair shadow leans cool: {pixel:?}"),
            ShadingClass::Metal => assert!(pixel[0] < 180, "metal keeps a dark shadow band: {pixel:?}"),
            ShadingClass::Cloth | ShadingClass::Eye => {}
        }
    }
    assert_eq!(seen.len(), 6);

    // Rim, specular and emission are patchable and reach the picture.
    let cam = camera([300.0, 0.0, 300.0], 30.0);
    let render_with = |patch: MaterialStylePatch| -> [u8; 3] {
        let mut commands = quad_commands(false);
        commands.push(color(0, "#808080"));
        style(&mut commands, 0, MaterialStylePatch { class: Some(ShadingClass::Skin), ..MaterialStylePatch::default() });
        style(&mut commands, 0, patch);
        let document = run(&new_document().expect("new"), &commands);
        render(&document, cam, vec![Pass::Toon], [0.0, 0.0, 1.0], 1.0, [0, 0, 0]).pixel(20, 20)
    };
    let rim_off = render_with(MaterialStylePatch { rim_strength: Some(0.0), ..MaterialStylePatch::default() });
    let rim_on = render_with(MaterialStylePatch { rim_strength: Some(2.0), ..MaterialStylePatch::default() });
    assert!(rim_on[0] > rim_off[0], "rim brightens the edge-facing surface: {rim_on:?} vs {rim_off:?}");
    let spec_on = render_with(MaterialStylePatch { specular_strength: Some(1.0), specular_power: Some(8.0), ..MaterialStylePatch::default() });
    assert!(spec_on[0] > rim_off[0], "a specular lobe brightens the surface: {spec_on:?} vs {rim_off:?}");
    let emissive = render_with(MaterialStylePatch { emission: Some([0.0, 0.0, 0.5]), ..MaterialStylePatch::default() });
    assert!(emissive[2] > rim_off[2] + 40, "emission adds light: {emissive:?} vs {rim_off:?}");
}

#[test]
fn textures_sample_through_uvs_with_wrap_filter_and_alpha_cutoff() {
    let cam = straight();
    // Base atlas: red, green / blue, yellow. Full lighting keeps the texel colour.
    let mut commands = quad_commands(true);
    commands.push(modeling(ModelingCommand::TextureAdd { name: "corners".into(), media_type: Some("image/png".into()), data: CORNERS_PNG.into() }));
    commands.push(modeling(ModelingCommand::SetTextureBinding {
        slot: 0,
        usage: TextureUsageStyle::Base,
        texture: Some(0),
        patch: TextureBindingPatch::default(),
    }));
    let document = run(&new_document().expect("new"), &commands);
    let image = render(&document, cam, vec![Pass::Toon], [0.0, 0.0, 1.0], 1.0, [0, 0, 0]);
    // Sample well inside each texel so bilinear filtering does not blend the
    // wrapping neighbour across the 2x2 border.
    let top_left = image.pixel(10, 10);
    let top_right = image.pixel(30, 10);
    let bottom_left = image.pixel(10, 30);
    let bottom_right = image.pixel(30, 30);
    assert!(top_left[0] > 220 && top_left[1] < 40 && top_left[2] < 40, "v up puts red at the top-left: {top_left:?}");
    assert!(top_right[1] > 220 && top_right[0] < 40, "green at the top-right: {top_right:?}");
    assert!(bottom_left[2] > 220 && bottom_left[0] < 40, "blue at the bottom-left: {bottom_left:?}");
    assert!(bottom_right[0] > 220 && bottom_right[1] > 220 && bottom_right[2] < 40, "yellow at the bottom-right: {bottom_right:?}");
    // The material summary sees the neutral base texture through the binding.
    let summary = summary_typed(&document).expect("summary");
    assert_eq!(summary.materials[0].texture, Some(0), "the base binding reaches the neutral slot");

    // Wrap modes read different texels when uv runs past one.
    let wide_uv = |wrap: WrapMode| -> [u8; 3] {
        let mut commands = quad_commands(true);
        commands.push(modeling(ModelingCommand::TextureAdd { name: "corners".into(), media_type: Some("image/png".into()), data: CORNERS_PNG.into() }));
        commands.push(modeling(ModelingCommand::SetUvs {
            definition: 0,
            samples: vec![
                UvSample { face: 0, corner: 0, uv: [0.0, 0.0] },
                UvSample { face: 0, corner: 1, uv: [2.0, 0.0] },
                UvSample { face: 0, corner: 2, uv: [2.0, 2.0] },
                UvSample { face: 0, corner: 3, uv: [0.0, 2.0] },
            ],
        }));
        commands.push(modeling(ModelingCommand::SetTextureBinding {
            slot: 0,
            usage: TextureUsageStyle::Base,
            texture: Some(0),
            patch: TextureBindingPatch { wrap_u: Some(wrap), wrap_v: Some(wrap), ..TextureBindingPatch::default() },
        }));
        let document = run(&new_document().expect("new"), &commands);
        render(&document, cam, vec![Pass::Toon], [0.0, 0.0, 1.0], 1.0, [0, 0, 0]).pixel(25, 5)
    };
    let repeat = wide_uv(WrapMode::Repeat);
    let clamp = wide_uv(WrapMode::Clamp);
    let mirror = wide_uv(WrapMode::Mirror);
    assert!(repeat[0] > 200 && repeat[1] < 80, "repeat wraps (1.275,1.775) back to the red texel: {repeat:?}");
    assert!(clamp[1] > 200 && clamp[0] < 80, "clamp pins (1.275,1.775) to the green texel: {clamp:?}");
    assert!(mirror[0] > 200 && mirror[1] > 200 && mirror[2] < 80, "mirror reflects to the yellow texel: {mirror:?}");

    // Nearest against linear at a texel boundary.
    let filter_pixel = |filter: FilterMode| -> [u8; 3] {
        let mut commands = quad_commands(true);
        commands.push(modeling(ModelingCommand::TextureAdd { name: "corners".into(), media_type: Some("image/png".into()), data: CORNERS_PNG.into() }));
        commands.push(modeling(ModelingCommand::SetTextureBinding {
            slot: 0,
            usage: TextureUsageStyle::Base,
            texture: Some(0),
            patch: TextureBindingPatch { filter: Some(filter), ..TextureBindingPatch::default() },
        }));
        let document = run(&new_document().expect("new"), &commands);
        render(&document, cam, vec![Pass::Toon], [0.0, 0.0, 1.0], 1.0, [0, 0, 0]).pixel(20, 10)
    };
    let nearest = filter_pixel(FilterMode::Nearest);
    let linear = filter_pixel(FilterMode::Linear);
    assert!(nearest[1] > 200 && nearest[0] < 60, "nearest picks the green texel: {nearest:?}");
    assert!(linear[0] > 80 && linear[1] > 80, "linear blends red and green across the boundary: {linear:?}");

    // A half-transparent map is discarded by a higher threshold and kept by a lower one.
    let cutoff_pixel = |cutoff: f32| -> [u8; 3] {
        let mut commands = quad_commands(true);
        commands.push(modeling(ModelingCommand::TextureAdd { name: "half".into(), media_type: Some("image/png".into()), data: HALF_PNG.into() }));
        commands.push(modeling(ModelingCommand::SetTextureBinding {
            slot: 0,
            usage: TextureUsageStyle::Base,
            texture: Some(0),
            patch: TextureBindingPatch::default(),
        }));
        style(&mut commands, 0, MaterialStylePatch { transparency_cutoff: Some(cutoff), ..MaterialStylePatch::default() });
        let document = run(&new_document().expect("new"), &commands);
        render(&document, cam, vec![Pass::Toon], [0.0, 0.0, 1.0], 1.0, [10, 20, 30]).pixel(20, 20)
    };
    assert_eq!(cutoff_pixel(0.6), [10, 20, 30], "alpha 0.5 below cutoff 0.6 is discarded to the background");
    assert!(cutoff_pixel(0.4)[0] > 200, "alpha 0.5 above cutoff 0.4 keeps the white texel");

    // Mask and emission maps reach the styled shading.
    let mut mask_commands = quad_commands(true);
    mask_commands.push(modeling(ModelingCommand::TextureAdd { name: "mask".into(), media_type: Some("image/png".into()), data: MASK_PNG.into() }));
    mask_commands.push(modeling(ModelingCommand::SetTextureBinding {
        slot: 0,
        usage: TextureUsageStyle::Mask,
        texture: Some(0),
        patch: TextureBindingPatch::default(),
    }));
    let mask_document = run(&new_document().expect("new"), &mask_commands);
    let mask_pixel = render(&mask_document, cam, vec![Pass::Toon], [0.0, 0.0, 1.0], 1.0, [0, 0, 0]).pixel(20, 20);
    assert!(mask_pixel[0] < 220, "the 64/255 mask lowers the local value: {mask_pixel:?}");

    let mut emit_commands = quad_commands(true);
    emit_commands.push(modeling(ModelingCommand::TextureAdd { name: "emit".into(), media_type: Some("image/png".into()), data: EMIT_PNG.into() }));
    emit_commands.push(modeling(ModelingCommand::SetTextureBinding {
        slot: 0,
        usage: TextureUsageStyle::Emission,
        texture: Some(0),
        patch: TextureBindingPatch::default(),
    }));
    emit_commands.push(color(0, "#000000"));
    let emit_document = run(&new_document().expect("new"), &emit_commands);
    let emit_pixel = render(&emit_document, cam, vec![Pass::Toon], [0.0, 0.0, 1.0], 1.0, [0, 0, 0]).pixel(20, 20);
    assert!(emit_pixel[2] > 200 && emit_pixel[0] < 40, "an emission map adds its blue texel: {emit_pixel:?}");
}

#[test]
fn custom_normals_drive_shading_normals_pick_and_relaxation() {
    let cam = straight();
    // Authored corner normals tilt the flat quad towards the key light.
    let mut commands = quad_commands(false);
    commands.push(modeling(ModelingCommand::SetCornerNormals {
        definition: 0,
        normals: (0..4).map(|corner| CornerNormalSample { face: 0, corner, normal: [1.0, 0.0, 0.0] }).collect(),
    }));
    let document = run(&new_document().expect("new"), &commands);
    let plain = render(&quad(false), cam, vec![Pass::Toon], [1.0, 0.0, 0.0], 0.0, [0, 0, 0]).pixel(20, 20);
    let tilted = render(&document, cam, vec![Pass::Toon], [1.0, 0.0, 0.0], 0.0, [0, 0, 0]).pixel(20, 20);
    assert!(tilted[0] > plain[0] + 20, "the authored normal receives the key light: {tilted:?} vs {plain:?}");

    let normals_result = render_typed(&document, &request(cam, vec![Pass::Normals], [0.0, 0.0, 1.0], 0.32, [0, 0, 0])).expect("normals");
    let normals = decode(&png(&normals_result, "normals"));
    let normal_pixel = normals.pixel(20, 20);
    assert!(normal_pixel[0] > 250 && normal_pixel[1].abs_diff(128) <= 2 && normal_pixel[2].abs_diff(128) <= 2, "the normal pass shows +X: {normal_pixel:?}");

    let pick = pick_typed(
        &document,
        &PickRequest { camera: cam, width: 40, height: 40, x: 20, y: 20, pose: None, clip: None },
    )
    .expect("pick");
    let hit = pick.hit.expect("a hit");
    assert!(hit.normal[0] > 0.99, "pick speaks the authored normal: {:?}", hit.normal);

    // Local offset changes only the selected corner; validation counts the flip.
    let mut offset_commands = quad_commands(false);
    offset_commands.push(modeling(ModelingCommand::SetCornerNormals {
        definition: 0,
        normals: vec![CornerNormalSample { face: 0, corner: 0, normal: [0.0, 1.0, 0.0] }],
    }));
    offset_commands.push(modeling(ModelingCommand::OffsetNormals {
        definition: 0,
        corners: vec![CornerRef { face: 0, corner: 0 }],
        delta: [0.0, 0.0, -2.0],
    }));
    let mut offset_document = new_document().expect("new");
    let result = apply_commands(&offset_document, &offset_commands, None).expect("offset");
    offset_document = result.document;
    let offset_normals = render_typed(&offset_document, &request(cam, vec![Pass::Normals], [0.0, 0.0, 1.0], 0.32, [0, 0, 0])).expect("normals");
    let offset_image = decode(&png(&offset_normals, "normals"));
    let corner_pixel = offset_image.pixel(1, 38);
    assert!(corner_pixel[2] < 150, "the offset corner points away from +Z: {corner_pixel:?}");
    let validate = apply_commands(&offset_document, &[modeling(ModelingCommand::ValidateNormals { definition: Some(0) })], None).expect("validate");
    let open3d::command::CommandResult::Modeling(ModelingResult::ValidateNormals(report)) = &validate.results[0]
    else {
        panic!("validate answer");
    };
    assert_eq!(report.flipped, 1, "the flipped corner is reported");
    assert!(report.corners >= 1);

    // Relaxation pulls a flipped corner back towards its shared-vertex neighbours.
    let wedge = run(
        &new_document().expect("new"),
        &[
            mesh_command(
                "wedge",
                vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0], [0.0, 0.0, 10.0]],
                vec![vec![0, 1, 2], vec![0, 2, 3]],
            ),
            place("wedge", 0),
            color(0, "#ffffff"),
            modeling(ModelingCommand::SetCornerNormals {
                definition: 0,
                normals: vec![CornerNormalSample { face: 0, corner: 0, normal: [0.0, 0.0, -1.0] }],
            }),
        ],
    );
    let before = apply_commands(&wedge, &[modeling(ModelingCommand::ValidateNormals { definition: Some(0) })], None).expect("validate");
    let open3d::command::CommandResult::Modeling(ModelingResult::ValidateNormals(before_report)) = &before.results[0]
    else {
        panic!("validate answer");
    };
    assert_eq!(before_report.flipped, 1, "the flipped corner is reported");
    let relaxed = apply_commands(
        &wedge,
        &[modeling(ModelingCommand::RelaxNormals {
            definition: 0,
            corners: Some(vec![CornerRef { face: 0, corner: 0 }]),
            iterations: Some(32),
            strength: Some(1.0),
        })],
        None,
    )
    .expect("relax");
    let relaxed_report = apply_commands(&relaxed.document, &[modeling(ModelingCommand::ValidateNormals { definition: Some(0) })], None).expect("validate");
    let open3d::command::CommandResult::Modeling(ModelingResult::ValidateNormals(report_after)) = &relaxed_report.results[0]
    else {
        panic!("validate answer");
    };
    assert_eq!(report_after.flipped, 0, "relaxation removes the flipped corner");
    assert!(
        report_after.mean_alignment > before_report.mean_alignment,
        "relaxation improves alignment: {} -> {}",
        before_report.mean_alignment,
        report_after.mean_alignment
    );

    // Invalid selections and degenerate normals are refused.
    let error = apply_commands(
        &quad(false),
        &[modeling(ModelingCommand::SetCornerNormals {
            definition: 0,
            normals: vec![CornerNormalSample { face: 7, corner: 0, normal: [0.0, 0.0, 1.0] }],
        })],
        None,
    )
    .expect_err("missing face");
    assert!(error.message.contains("face 7"), "{}", error.message);
    let error = apply_commands(
        &quad(false),
        &[modeling(ModelingCommand::SetVertexNormals {
            definition: 0,
            normals: vec![open3d::command::VertexNormalSample { vertex: 0, normal: [0.0, 0.0, 0.0] }],
        })],
        None,
    )
    .expect_err("zero normal");
    assert!(error.message.contains("zero vector"), "{}", error.message);
    let cleared = apply_commands(&relaxed.document, &[modeling(ModelingCommand::ClearNormals { definition: 0 })], None).expect("clear");
    assert!(!cleared.document.contains("\"normals\""), "clearing removes the authored normals");
}

#[test]
fn outlines_follow_material_group_distance_colour_width_and_switch() {
    let cam = straight();
    let split_commands = || -> Vec<Command> {
        vec![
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
            color(0, "#ffffff"),
            modeling(ModelingCommand::GroupFaces { definition: 0, name: "left".into(), by: FaceSelection::Ids { ids: vec![0] } }),
            modeling(ModelingCommand::GroupFaces { definition: 0, name: "right".into(), by: FaceSelection::Ids { ids: vec![1] } }),
        ]
    };
    let ink = |document: &str| -> Image {
        render(document, cam, vec![Pass::Toon], [0.0, 0.0, 1.0], 1.0, [255, 255, 255])
    };
    // Objects mode: the group seam stays clean, only the frame silhouette inks.
    let mut commands = split_commands();
    commands.push(modeling(ModelingCommand::SetOutline {
        patch: OutlinePatch {
            enabled: Some(true),
            color: Some([10, 20, 30]),
            width: Some(1.0),
            seams: Some(OutlineSeams::Objects),
            ..OutlinePatch::default()
        },
    }));
    let objects_doc = run(&new_document().expect("new"), &commands);
    let objects_image = ink(&objects_doc);
    assert_eq!(objects_image.pixel(20, 20), [255, 255, 255], "the interior group seam is not inked in objects mode");

    // Groups mode with a group colour draws the seam.
    let mut commands = split_commands();
    commands.push(modeling(ModelingCommand::SetOutline {
        patch: OutlinePatch {
            enabled: Some(true),
            color: Some([200, 10, 20]),
            width: Some(2.0),
            seams: Some(OutlineSeams::Groups),
            ..OutlinePatch::default()
        },
    }));
    let group_doc = run(&new_document().expect("new"), &commands);
    let group_image = ink(&group_doc);
    assert_eq!(group_image.pixel(20, 20), [200, 10, 20], "the group seam takes the outline colour");

    // Disabling one group suppresses the seam on both sides.
    let mut commands = split_commands();
    commands.push(modeling(ModelingCommand::SetOutline {
        patch: OutlinePatch { enabled: Some(true), color: Some([200, 10, 20]), width: Some(2.0), seams: Some(OutlineSeams::Groups), ..OutlinePatch::default() },
    }));
    commands.push(modeling(ModelingCommand::SetGroupOutline {
        definition: 0,
        group: "left".into(),
        patch: Some(OutlinePatch { enabled: Some(false), ..OutlinePatch::default() }),
    }));
    let suppressed = run(&new_document().expect("new"), &commands);
    assert_eq!(ink(&suppressed).pixel(20, 20), [255, 255, 255], "a disabled group suppresses its seam");

    // A group override colours and thickens its seam independently.
    let mut commands = split_commands();
    commands.push(modeling(ModelingCommand::SetOutline {
        patch: OutlinePatch { enabled: Some(true), color: Some([200, 10, 20]), width: Some(1.0), seams: Some(OutlineSeams::Groups), ..OutlinePatch::default() },
    }));
    commands.push(modeling(ModelingCommand::SetGroupOutline {
        definition: 0,
        group: "right".into(),
        patch: Some(OutlinePatch { color: Some([0, 180, 40]), width: Some(3.0), ..OutlinePatch::default() }),
    }));
    let overridden = run(&new_document().expect("new"), &commands);
    let overridden_image = ink(&overridden);
    assert_eq!(overridden_image.pixel(20, 20), [0, 180, 40], "the group override owns the seam colour");
    assert_eq!(overridden_image.pixel(21, 20), [0, 180, 40], "the thicker group outline covers the next pixel");

    // Per-material colour and switch.
    let mut material_commands = split_commands();
    material_commands.push(modeling(ModelingCommand::AddMaterial { name: "r".into(), color: "#ffffff".into() }));
    material_commands.push(modeling(ModelingCommand::AssignMaterial {
        definition: 0,
        point: None,
        by: Some(FaceSelection::Ids { ids: vec![1] }),
        slot: 1,
        tolerance: None,
    }));
    material_commands.push(modeling(ModelingCommand::SetOutline {
        patch: OutlinePatch { enabled: Some(true), color: Some([5, 6, 7]), width: Some(2.0), seams: Some(OutlineSeams::Materials), ..OutlinePatch::default() },
    }));
    material_commands.push(modeling(ModelingCommand::SetMaterialOutline {
        slot: 1,
        patch: Some(OutlinePatch { color: Some([0, 0, 255]), width: Some(2.0), ..OutlinePatch::default() }),
    }));
    let material_doc = run(&new_document().expect("new"), &material_commands);
    assert_eq!(ink(&material_doc).pixel(20, 20), [0, 0, 255], "the material override owns the seam colour");
    material_commands.push(modeling(ModelingCommand::SetMaterialOutline {
        slot: 1,
        patch: Some(OutlinePatch { enabled: Some(false), ..OutlinePatch::default() }),
    }));
    let disabled_material = run(&new_document().expect("new"), &material_commands);
    assert_eq!(ink(&disabled_material).pixel(20, 20), [255, 255, 255], "a disabled material suppresses its seam");

    // Distance scaling widens the stroke as the plane comes closer.
    let black_count = |document: &str| -> usize {
        let image = ink(document);
        let mut count = 0;
        for y in 0..image.height {
            for x in 0..image.width {
                if image.pixel(x, y) == [0, 0, 0] {
                    count += 1;
                }
            }
        }
        count
    };
    let mut depth_commands = quad_commands(false);
    depth_commands.push(place_at("near", 0, [0.0, 0.0, 500.0]));
    depth_commands.push(modeling(ModelingCommand::SetOutline {
        patch: OutlinePatch {
            enabled: Some(true),
            color: Some([0, 0, 0]),
            width: Some(2.0),
            distance_scale: Some(1.0),
            reference_distance: Some(1000.0),
            seams: Some(OutlineSeams::Objects),
            ..OutlinePatch::default()
        },
    }));
    let scaled_doc = run(&new_document().expect("new"), &depth_commands);
    let mut unscaled_commands = quad_commands(false);
    unscaled_commands.push(place_at("near", 0, [0.0, 0.0, 500.0]));
    unscaled_commands.push(modeling(ModelingCommand::SetOutline {
        patch: OutlinePatch {
            enabled: Some(true),
            color: Some([0, 0, 0]),
            width: Some(2.0),
            distance_scale: Some(0.0),
            seams: Some(OutlineSeams::Objects),
            ..OutlinePatch::default()
        },
    }));
    let unscaled_doc = run(&new_document().expect("new"), &unscaled_commands);
    assert!(black_count(&scaled_doc) > black_count(&unscaled_doc), "a nearer plane draws a wider stroke");

    // A view-distance window switches outlines off beyond its far depth.
    let mut range_commands = quad_commands(false);
    range_commands.push(modeling(ModelingCommand::SetOutline {
        patch: OutlinePatch {
            enabled: Some(true),
            color: Some([0, 0, 0]),
            width: Some(2.0),
            seams: Some(OutlineSeams::Objects),
            max_depth: Some(Some(600.0)),
            ..OutlinePatch::default()
        },
    }));
    let range_at_zero = run(&new_document().expect("new"), &range_commands);
    assert!(black_count(&range_at_zero) > 0, "depth 500 is inside maxDepth 600, so the frame edge inks");
    let range_far = run(
        &new_document().expect("new"),
        &[mesh_command("far", vec![[-10.0, -10.0, 0.0], [10.0, -10.0, 0.0], [10.0, 10.0, 0.0], [-10.0, 10.0, 0.0]], vec![vec![0, 1, 2, 3]]),
          place_at("far", 0, [0.0, 0.0, -200.0]),
          color(0, "#ffffff"),
          modeling(ModelingCommand::SetOutline {
              patch: OutlinePatch { enabled: Some(true), color: Some([0, 0, 0]), width: Some(2.0), seams: Some(OutlineSeams::Objects), max_depth: Some(Some(600.0)), ..OutlinePatch::default() },
          })],
    );
    assert_eq!(black_count(&range_far), 0, "depth 700 is past maxDepth 600, so nothing inks");

    // Off is off.
    let mut off_commands = split_commands();
    off_commands.push(modeling(ModelingCommand::SetOutline { patch: OutlinePatch { enabled: Some(false), ..OutlinePatch::default() } }));
    let off_doc = run(&new_document().expect("new"), &off_commands);
    assert_eq!(
        off_doc.contains("\"styling\""),
        true,
        "an explicit outline switch persists even when all other styling is default"
    );
    let mut off_plain = quad_commands(false);
    off_plain.push(modeling(ModelingCommand::SetOutline { patch: OutlinePatch { enabled: Some(false), ..OutlinePatch::default() } }));
    let off_plain_doc = run(&new_document().expect("new"), &off_plain);
    let off_image = render(&off_plain_doc, cam, vec![Pass::Toon], [0.0, 0.0, 1.0], 1.0, [255, 255, 255]);
    assert_eq!(off_image.pixel(0, 0), [255, 255, 255], "no outline inks the frame edge when switched off");
}

#[test]
fn styling_persists_beside_neutral_fields_and_round_trips() {
    let mut commands = quad_commands(true);
    style(&mut commands, 0, MaterialStylePatch { class: Some(ShadingClass::Metal), rim_strength: Some(0.5), ..MaterialStylePatch::default() });
    commands.push(modeling(ModelingCommand::TextureAdd { name: "mask".into(), media_type: Some("image/png".into()), data: MASK_PNG.into() }));
    commands.push(modeling(ModelingCommand::SetTextureBinding {
        slot: 0,
        usage: TextureUsageStyle::Mask,
        texture: Some(0),
        patch: TextureBindingPatch { wrap_u: Some(WrapMode::Clamp), channel: Some('g'), ..TextureBindingPatch::default() },
    }));
    let document = run(&new_document().expect("new"), &commands);
    let value: Value = serde_json::from_str(&document).expect("json");
    assert_eq!(value.get("schema").and_then(Value::as_str), Some("open-3d.doc/v0"), "neutral fields stay at the top");
    assert!(value.get("materials").is_some(), "neutral material slots stay at the top");
    assert_eq!(value.get("styling").and_then(|styling| styling.get("materials")).and_then(|materials| materials.get("0")).and_then(|style| style.get("class")).and_then(Value::as_str), Some("metal"));
    let restamped = stamp_typed(&document, 7).expect("stamp");
    assert!(restamped.contains("\"styling\""), "stamping keeps styling");
    let summary = summary_typed(&restamped).expect("summary");
    assert_eq!(summary.revision, 7);
    assert_eq!(summary.counts.definitions, 1);
    // Rendering the reopened text is deterministic and reflects the style.
    let cam = straight();
    let first = render_typed(&document, &request(cam, vec![Pass::Toon], [0.0, 0.0, 1.0], 1.0, [0, 0, 0])).expect("render");
    let second = render_typed(&restamped, &request(cam, vec![Pass::Toon], [0.0, 0.0, 1.0], 1.0, [0, 0, 0])).expect("render");
    assert_eq!(png(&first, "toon"), png(&second, "toon"), "persisted styling renders the same bytes");
    // A document without styling keeps its old canonical bytes.
    let plain = quad(false);
    assert!(!plain.contains("\"styling\""), "unstyled documents omit the extension");
}

/// : a surface region belongs to the definition, is addressed by name, and a
/// surface response only writes local values inside that region. Names are never
/// guessed: an unknown or ambiguous region is an error, a removal clears exactly
/// the response one id authored, and everything survives the persisted text.
#[test]
fn surface_regions_author_local_responses_by_name() {
    let commands = vec![
        modeling(ModelingCommand::TextureAdd { name: "stockings-mask".into(), media_type: Some("image/png".into()), data: MASK_PNG.into() }),
        modeling(ModelingCommand::SetTextureBinding {
            slot: 0,
            usage: TextureUsageStyle::Mask,
            texture: Some(0),
            patch: TextureBindingPatch::default(),
        }),
        modeling(ModelingCommand::DefineSurfaceRegion { definition: 0, key: "stockings".into(), slot: 0, mask_usage: TextureUsageStyle::Mask, channel: 'r' }),
    ];
    let answer = apply_commands(&quad(true), &commands, None).expect("the region declares");
    let open3d::command::CommandResult::Modeling(ModelingResult::DefineSurfaceRegion(declared)) = &answer.results[2] else {
        panic!("a declaration answers with the region it wrote");
    };
    assert_eq!(declared.definition, 0);
    assert_eq!(declared.surface, "definition:0", "the shared surface belongs to the definition");
    assert_eq!(declared.region, "stockings");
    assert_eq!(declared.declared.mask_channel, Some('r'));
    assert_eq!(declared.declared.mask_usage, Some(TextureUsageStyle::Mask));
    assert_eq!(declared.declared.patch, None, "a fresh region carries no authored response");
    assert_eq!(declared.declared.roughness, None);
    assert_eq!(declared.declared.base_color, None);

    // One response writes local values and remembers the id that authored them.
    let answer = apply_commands(
        &answer.document,
        &[modeling(ModelingCommand::SetSurfacePatch {
            id: "opaque-white-stockings".into(),
            object: 0,
            definition: 0,
            region: "stockings".into(),
            patch: SurfaceResponse {
                base_color: Some([0.88, 0.91, 0.95]),
                roughness: Some(0.72),
                specular_scale: Some(0.16),
                ..SurfaceResponse::default()
            },
        })],
        None,
    )
    .expect("the response applies");
    let open3d::command::CommandResult::Modeling(ModelingResult::SetSurfacePatch(patched)) = &answer.results[0] else {
        panic!("a response answers with the region it wrote");
    };
    assert_eq!(patched.id, "opaque-white-stockings");
    assert_eq!(patched.surface, "definition:0");
    assert_eq!(patched.region, "stockings");
    assert_eq!(patched.patched.patch.as_deref(), Some("opaque-white-stockings"));
    assert_eq!(patched.patched.base_color, Some([0.88, 0.91, 0.95]));
    assert_eq!(patched.patched.roughness, Some(0.72));
    assert_eq!(patched.patched.specular_scale, Some(0.16));
    assert_eq!(patched.patched.mask_channel, Some('r'), "the region keeps its own mask binding");
    let authored = answer.document;

    // The response is persisted data, not a render-time argument.
    let value: Value = serde_json::from_str(&authored).expect("json");
    let region = value
        .get("styling")
        .and_then(|styling| styling.get("surfaces"))
        .and_then(|surfaces| surfaces.get("definition:0"))
        .and_then(|surface| surface.get("regions"))
        .and_then(Value::as_array)
        .and_then(|regions| regions.iter().find(|region| region.get("name").and_then(Value::as_str) == Some("stockings")))
        .expect("the persisted surface carries the region");
    assert_eq!(region.get("patch").and_then(Value::as_str), Some("opaque-white-stockings"));
    assert!((region.get("roughness").and_then(Value::as_f64).expect("roughness") - 0.72).abs() < 1e-6);
    let reopened = stamp_typed(&authored, 9).expect("the authored text reopens");
    let reread: Value = serde_json::from_str(&reopened).expect("reopened json");
    assert!(
        (reread
            .get("styling")
            .and_then(|styling| styling.get("surfaces"))
            .and_then(|surfaces| surfaces.get("definition:0"))
            .and_then(|surface| surface.get("regions"))
            .and_then(Value::as_array)
            .and_then(|regions| regions.iter().find(|region| region.get("name").and_then(Value::as_str) == Some("stockings")))
            .and_then(|region| region.get("specularScale"))
            .and_then(Value::as_f64)
            .expect("persisted specular scale")
            - 0.16)
            .abs()
            < 1e-6,
        "a batch on the reopened text still sees the authored response"
    );

    // Removing one id returns the region to inheriting the surface, keeping the mask.
    let answer = apply_commands(
        &authored,
        &[modeling(ModelingCommand::RemoveSurfacePatch { id: "opaque-white-stockings".into() })],
        None,
    )
    .expect("the removal applies");
    let open3d::command::CommandResult::Modeling(ModelingResult::RemoveSurfacePatch(removed)) = &answer.results[0] else {
        panic!("a removal answers whether the id existed");
    };
    assert!(removed.removed);
    assert_eq!(removed.id, "opaque-white-stockings");
    let cleared = run(
        &answer.document,
        &[modeling(ModelingCommand::DefineSurfaceRegion { definition: 0, key: "stockings".into(), slot: 0, mask_usage: TextureUsageStyle::Mask, channel: 'g' })],
    );
    let cleared: Value = serde_json::from_str(&cleared).expect("json");
    let region = cleared
        .get("styling")
        .and_then(|styling| styling.get("surfaces"))
        .and_then(|surfaces| surfaces.get("definition:0"))
        .and_then(|surface| surface.get("regions"))
        .and_then(Value::as_array)
        .expect("regions");
    assert_eq!(region.len(), 1, "re-declaring a name replaces it instead of duplicating");
    let region = &region[0];
    assert_eq!(region.get("maskChannel").and_then(Value::as_str), Some("g"));
    assert_eq!(region.get("patch"), None, "a re-declaration is a fresh start");
    assert_eq!(region.get("roughness"), None, "a re-declaration drops the old response");

    // Unknown ids and unknown or ambiguous region names are errors, never guesses.
    let missing = apply_commands(
        &quad(true),
        &[modeling(ModelingCommand::RemoveSurfacePatch { id: "never-authored".into() })],
        None,
    )
    .expect("a batch with nothing to clear still applies");
    let open3d::command::CommandResult::Modeling(ModelingResult::RemoveSurfacePatch(removed)) = &missing.results[0] else {
        panic!("a removal answers whether the id existed");
    };
    assert!(!removed.removed, "an id no region carries reports false");

    let unknown = apply_commands(
        &quad(true),
        &[modeling(ModelingCommand::SetSurfacePatch {
            id: "stray".into(),
            object: 0,
            definition: 0,
            region: "no-such-region".into(),
            patch: SurfaceResponse { roughness: Some(0.5), ..SurfaceResponse::default() },
        })],
        None,
    );
    assert!(matches!(unknown, Err(error) if error.message.contains("no surface declares the region")));

    let ambiguous = apply_commands(
        &quad(true),
        &[
            modeling(ModelingCommand::AddMesh { name: "second".into(), positions: vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 10.0, 0.0]], faces: vec![vec![0, 1, 2]] }),
            modeling(ModelingCommand::AddMaterial { name: "second-skin".into(), color: "#ffffff".into() }),
            modeling(ModelingCommand::DefineSurfaceRegion { definition: 0, key: "stockings".into(), slot: 0, mask_usage: TextureUsageStyle::Mask, channel: 'r' }),
            modeling(ModelingCommand::DefineSurfaceRegion { definition: 1, key: "stockings".into(), slot: 1, mask_usage: TextureUsageStyle::Mask, channel: 'r' }),
        ],
        None,
    )
    .expect("two definitions may each declare the name");
    let ambiguous = apply_commands(
        &ambiguous.document,
        &[modeling(ModelingCommand::SetSurfacePatch {
            id: "which-one".into(),
            object: 0,
            definition: 0,
            region: "stockings".into(),
            patch: SurfaceResponse { roughness: Some(0.5), ..SurfaceResponse::default() },
        })],
        None,
    );
    assert!(
        matches!(ambiguous, Err(error) if error.message.contains("is declared by 2 surfaces")),
        "an ambiguous region name is refused instead of resolved by ordering"
    );
}

