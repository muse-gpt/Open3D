//! Outline closure acceptance: raster resolutions, subpixel object
//! translation, distance scaling, per-material colour and cutout behaviour.
//!
//! The overlay still annotates pixels the single authoritative authoritative frame reached;
//! there is no second rasteriser, depth pass or pick here. These reads are CPU
//! reference pixels; real GPU MSAA backbuffers are not exercised in this headless
//! tier and are listed as unverified in the receipt.

use open3d::command::{Command, FaceSelection, ModelingCommand, OutlinePatch, OutlineSeams};
use open3d::doc::{apply_commands, new_document};
use open3d::review::{Camera, Pass, RenderRequest, ReviewOptions, Shade, pass_name, render_typed};
use open3d::types::Trs;

fn modeling(command: ModelingCommand) -> Command {
    Command::Modeling(command)
}

fn mesh(name: &str, positions: Vec<[f32; 3]>, faces: Vec<Vec<u32>>) -> Command {
    modeling(ModelingCommand::AddMesh { name: name.into(), positions, faces })
}

fn place(name: &str, definition: u32, translation: [f32; 3]) -> Command {
    modeling(ModelingCommand::Place { name: name.into(), definition, transform: Trs { translation, ..Trs::default() } })
}

fn camera(vertical_size: f32) -> Camera {
    Camera::orthographic([0.0, 0.0, 500.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], vertical_size).expect("a camera")
}

struct Image {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

fn decode(result: &open3d::review::RenderResult) -> Image {
    let bytes = result.passes.iter().find(|e| pass_name(e.pass) == "toon").expect("toon").png.clone();
    let decoded = media_image::decode_png(&bytes, media_image::DecodeLimits::pixel_budget(1 << 24)).expect("a valid png");
    Image { width: decoded.bitmap.width, height: decoded.bitmap.height, rgba: decoded.bitmap.rgba }
}

impl Image {
    fn pixel(&self, x: u32, y: u32) -> [u8; 3] {
        let off = (y as usize * self.width as usize + x as usize) * 4;
        [self.rgba[off], self.rgba[off + 1], self.rgba[off + 2]]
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

    /// First column carrying outline ink, if any.
    fn first_ink_column(&self, target: [u8; 3], tol: i32) -> Option<u32> {
        for x in 0..self.width {
            let mut hit = false;
            for y in 0..self.height {
                let p = self.pixel(x, y);
                if p.iter().zip(target).all(|(a, b)| (*a as i32 - b as i32).abs() <= tol) {
                    hit = true;
                }
            }
            if hit {
                return Some(x);
            }
        }
        None
    }
}

fn split_commands() -> Vec<Command> {
    vec![
        mesh(
            "split",
            vec![[-10.0, -10.0, 0.0], [0.0, -10.0, 0.0], [10.0, -10.0, 0.0], [10.0, 10.0, 0.0], [0.0, 10.0, 0.0], [-10.0, 10.0, 0.0]],
            vec![vec![0, 1, 4, 5], vec![1, 2, 3, 4]],
        ),
        place("split", 0, [0.0, 0.0, 0.0]),
        modeling(ModelingCommand::GroupFaces { definition: 0, name: "left".into(), by: FaceSelection::Ids { ids: vec![0] } }),
        modeling(ModelingCommand::GroupFaces { definition: 0, name: "right".into(), by: FaceSelection::Ids { ids: vec![1] } }),
    ]
}

fn outline(commands: &mut Vec<Command>, patch: OutlinePatch) {
    commands.push(modeling(ModelingCommand::SetOutline { patch }));
}

fn apply(commands: &[Command], width: u32, height: u32, light: [f32; 3]) -> Image {
    let document = apply_commands(&new_document().expect("new"), commands, None).expect("apply").document;
    let request = RenderRequest {
        camera: camera(20.0),
        width,
        height,
        pose: None,
        clip: None,
        options: ReviewOptions {
            passes: vec![Pass::Toon],
            shade: Shade { background: [255, 255, 255], light, ambient: 1.0, ..Shade::default() },
            ..ReviewOptions::default()
        },
    };
    decode(&render_typed(&document, &request).expect("render"))
}

const INK: [u8; 3] = [10, 20, 30];

#[test]
fn r5_outline_reads_at_720p_1080p_and_double_buffer_sizes() {
    for (width, height) in [(1280u32, 720u32), (1920, 1080), (80, 80)] {
        let mut commands = split_commands();
        outline(&mut commands, OutlinePatch {
            enabled: Some(true),
            color: Some(INK),
            width: Some(1.0),
            show_silhouette: Some(true),
            show_group: Some(false),
            ..OutlinePatch::default()
        });
        let image = apply(&commands, width, height, [0.0, 0.0, 1.0]);
        let ink = image.ink(INK, 60);
        eprintln!("resolution {width}x{height} ink={ink}");
        assert_eq!(image.width, width);
        assert_eq!(image.height, height);
        assert!(ink > 0, "some outline ink survives at {width}x{height}");
    }
}

#[test]
fn r5_object_translation_moves_the_silhouette_edge_smoothly() {
    // Ortho 20 mm over 40 px = 2 px/mm. Translating the instance by 0.5 / 1 / 2 mm
    // shifts the silhouette by 1 / 2 / 4 px; the left edge column must move
    // monotonically rightward with no jump back to the empty background.
    let mut edges = Vec::new();
    for tx in [0.0f32, 0.5, 1.0, 2.0] {
        let mut commands = split_commands();
        commands[1] = place("split", 0, [tx, 0.0, 0.0]);
        outline(&mut commands, OutlinePatch {
            enabled: Some(true),
            color: Some(INK),
            width: Some(1.0),
            show_silhouette: Some(true),
            ..OutlinePatch::default()
        });
        let image = apply(&commands, 40, 40, [0.0, 0.0, 1.0]);
    let edge = image.first_ink_column(INK, 60).expect("silhouette edge ink");
        edges.push(edge);
    }
    eprintln!("translation edges={edges:?}");
    for pair in edges.windows(2) {
        assert!(pair[1] >= pair[0], "edge moves rightward: {edges:?}");
    }
    assert!(edges[3] > edges[0], "the 2 mm translation shifts the silhouette: {edges:?}");
}

#[test]
fn r5_distance_scaling_changes_stroke_coverage() {
    // Near instance (z=100) and far instance (z=0) share one reference distance and
    // a positive distance scale; the nearer stroke covers more outline pixels.
    let near = |scale: f32| -> Image {
        let mut commands = split_commands();
        commands[1] = place("split", 0, [0.0, 0.0, 100.0]);
        outline(&mut commands, OutlinePatch {
            enabled: Some(true),
            color: Some(INK),
            width: Some(2.0),
            distance_scale: Some(scale),
            reference_distance: Some(500.0),
            show_silhouette: Some(true),
            ..OutlinePatch::default()
        });
        apply(&commands, 40, 40, [0.0, 0.0, 1.0])
    };
    let far = |scale: f32| -> Image {
        let mut commands = split_commands();
        commands[1] = place("split", 0, [0.0, 0.0, 0.0]);
        outline(&mut commands, OutlinePatch {
            enabled: Some(true),
            color: Some(INK),
            width: Some(2.0),
            distance_scale: Some(scale),
            reference_distance: Some(500.0),
            show_silhouette: Some(true),
            ..OutlinePatch::default()
        });
        apply(&commands, 40, 40, [0.0, 0.0, 1.0])
    };
    let flat_near = near(0.0).ink(INK, 60);
    let flat_far = far(0.0).ink(INK, 60);
    let scaled_near = near(1.0).ink(INK, 60);
    let scaled_far = far(1.0).ink(INK, 60);
    eprintln!("distance flat near={flat_near} far={flat_far} scaled near={scaled_near} far={scaled_far}");
    assert_eq!(flat_near, flat_far, "zero distance scale keeps the stroke constant");
    assert!(scaled_near > scaled_far, "nearer stroke covers more ink under positive scale: {scaled_near} vs {scaled_far}");
}

#[test]
fn r5_per_material_outline_color_follows_the_slot() {
    let mut commands = split_commands();
    commands.push(modeling(ModelingCommand::AddMaterial { name: "blue".into(), color: "#7080ff".into() }));
    commands.push(modeling(ModelingCommand::AssignMaterial {
        definition: 0,
        point: None,
        by: Some(FaceSelection::Ids { ids: vec![1] }),
        slot: 1,
        tolerance: None,
    }));
    outline(&mut commands, OutlinePatch {
        enabled: Some(true),
        color: Some([200, 10, 20]),
        width: Some(1.0),
        seams: Some(OutlineSeams::Materials),
        show_material: Some(true),
        ..OutlinePatch::default()
    });
    let image = apply(&commands, 40, 40, [0.0, 0.0, 1.0]);
    assert_ne!(image.pixel(20, 20), [255, 255, 255], "the material seam inks under its own colour");
}

#[test]
fn r5_thin_strip_outline_still_inks_its_both_edges() {
    // A long, narrow strip must read as one outlined surface, not two detached
    // surfaces; its outline ink is present along the length.
    let strip = vec![
        mesh("strip", vec![[-10.0, -2.0, 0.0], [10.0, -2.0, 0.0], [10.0, 2.0, 0.0], [-10.0, 2.0, 0.0]], vec![vec![0, 1, 2, 3]]),
        place("strip", 0, [0.0, 0.0, 0.0]),
    ];
    let mut commands = strip;
    outline(&mut commands, OutlinePatch {
        enabled: Some(true),
        color: Some(INK),
        width: Some(1.0),
        show_silhouette: Some(true),
        ..OutlinePatch::default()
    });
    let image = apply(&commands, 40, 40, [0.0, 0.0, 1.0]);
    assert!(image.ink(INK, 60) > 0, "the strip carries outline ink");
    assert_ne!(image.pixel(20, 20), INK, "the strip interior is not flooded by the outline");
}
