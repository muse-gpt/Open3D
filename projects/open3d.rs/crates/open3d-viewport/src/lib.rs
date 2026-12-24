//! Typed render and pick interface over the shared frame evaluation.
//!
//! Requests and results are native Rust values: cameras, projections, review
//! options and pass bytes cross the binding as typed data, never as JSON text.
//! Host spellings (`verticalSize`, `coveredPixels`) belong to the export
//! projections, not to this crate.

#![deny(missing_docs)]

use media_types::Error;

pub use media_viewport::{Bone, Camera, Pass, Projection, ReviewOptions, Shade};
pub use open3d_animation::{RenderClip, RenderPose};
pub use open3d_document::style;

use open3d_animation::doc::subject_document;
use open3d_document::style::Styling;
use open3d_document::decode_styled;

mod styled;

/// One review request: camera, frame, passes and optional pose or clip.
#[derive(Debug, Clone)]
pub struct RenderRequest {
    /// Where the camera stands and how it projects.
    pub camera: Camera,
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Optional pose applied for this picture only.
    pub pose: Option<RenderPose>,
    /// Optional stored clip sampled through its window.
    pub clip: Option<RenderClip>,
    /// Passes, colours, line width and depth range.
    pub options: ReviewOptions,
}

impl RenderRequest {
    /// A clay-only review through the given camera and frame size.
    #[must_use]
    pub fn new(camera: Camera, width: u32, height: u32) -> Self {
        Self { camera, width, height, pose: None, clip: None, options: ReviewOptions::default() }
    }
}

/// One rendered pass: which picture it is and its PNG bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderPassBytes {
    /// Which pass this picture is.
    pub pass: Pass,
    /// PNG bytes of the pass.
    pub png: Vec<u8>,
}

/// What one review produced, with raw PNG bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderResult {
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Pixels geometry reached.
    pub covered_pixels: usize,
    /// Revision the picture was drawn from.
    pub revision: u32,
    /// Requested passes in the order the core reports them.
    pub passes: Vec<RenderPassBytes>,
}

/// One pixel pick request in native form.
#[derive(Debug, Clone)]
pub struct PickRequest {
    /// Camera matching the picture.
    pub camera: Camera,
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Pixel column counted from the left edge.
    pub x: u32,
    /// Pixel row counted from the top edge.
    pub y: u32,
    /// Optional pose matching the picture.
    pub pose: Option<RenderPose>,
    /// Optional stored clip matching the picture.
    pub clip: Option<RenderClip>,
}

/// The frontmost surface found at a picked pixel.
#[derive(Debug, Clone, PartialEq)]
pub struct PickHit {
    /// Stable placement id, so a host selects the scene-tree row.
    pub object: u32,
    /// Placement name.
    pub name: String,
    /// Source definition the placement points at.
    pub definition: u32,
    /// Definition the evaluated view assigned.
    pub view_definition: Option<u32>,
    /// Whether the placement is visible.
    pub visible: bool,
    /// Effective material slot after overrides.
    pub material: u16,
    /// Depth in millimetres along the view axis.
    pub depth_mm: f32,
    /// World-space normal at the hit.
    pub normal: [f32; 3],
    /// Surface uv when the rasterised face carried coordinates.
    pub uv: Option<[f32; 2]>,
}

/// What one pixel pick answered.
#[derive(Debug, Clone, PartialEq)]
pub struct PickResult {
    /// Pixel column.
    pub x: u32,
    /// Pixel row.
    pub y: u32,
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Hit surface, or `None` on an empty pixel.
    pub hit: Option<PickHit>,
}

/// Canonical pass name used by hosts and the persisted protocol.
#[must_use]
pub fn pass_name(pass: Pass) -> &'static str {
    match pass {
        Pass::Clay => "clay",
        Pass::Wire => "wire",
        Pass::Checker => "checker",
        Pass::Material => "material",
        Pass::Toon => "toon",
        Pass::Bones => "bones",
        Pass::Weights => "weights",
        Pass::Normals => "normals",
        Pass::Depth => "depth",
        Pass::ObjectId => "objectId",
    }
}

/// Parses a pass name; the legacy `beauty` alias still names clay.
pub fn pass_named(name: &str) -> Result<Pass, Error> {
    Ok(match name {
        "clay" | "beauty" => Pass::Clay,
        "wire" => Pass::Wire,
        "checker" => Pass::Checker,
        "material" => Pass::Material,
        "toon" => Pass::Toon,
        "bones" => Pass::Bones,
        "weights" => Pass::Weights,
        "normals" => Pass::Normals,
        "depth" => Pass::Depth,
        "objectId" => Pass::ObjectId,
        other => return Err(Error::invalid_input(format!("unknown pass `{other}`"))),
    })
}

/// Parses an optional pass list; absent asks for the clay pass alone.
pub fn passes_named(names: Option<&[String]>) -> Result<Vec<Pass>, Error> {
    match names {
        None => Ok(vec![Pass::Clay]),
        Some(names) => names.iter().map(|name| pass_named(name)).collect(),
    }
}

/// Builds a projection from tagged parts; fields that do not match the kind are refused.
pub fn projection(kind: &str, vertical_size: Option<f32>, vertical_fov_degrees: Option<f32>) -> Result<Projection, Error> {
    match kind {
        "orthographic" => {
            if vertical_fov_degrees.is_some() {
                return Err(Error::invalid_input("orthographic projection takes verticalSize, not verticalFovDegrees"));
            }
            let vertical_size = vertical_size.ok_or_else(|| Error::invalid_input("orthographic projection needs verticalSize"))?;
            Ok(Projection::Orthographic { vertical_size })
        }
        "perspective" => {
            if vertical_size.is_some() {
                return Err(Error::invalid_input("perspective projection takes verticalFovDegrees, not verticalSize"));
            }
            let vertical_fov_degrees = vertical_fov_degrees.ok_or_else(|| Error::invalid_input("perspective projection needs verticalFovDegrees"))?;
            Ok(Projection::Perspective { vertical_fov_degrees })
        }
        other => Err(Error::invalid_input(format!(
            "camera projection kind must be `orthographic` or `perspective`, got `{other}`"
        ))),
    }
}

/// Builds and validates a camera from plain parts; absent fields take the wire defaults.
pub fn camera(
    eye: [f32; 3],
    target: [f32; 3],
    up: Option<[f32; 3]>,
    projection: Projection,
    near: Option<f32>,
    far: Option<f32>,
) -> Result<Camera, Error> {
    let up = up.unwrap_or([0.0, 1.0, 0.0]);
    let built = match projection {
        Projection::Orthographic { vertical_size } => Camera::orthographic(eye, target, up, vertical_size)?,
        Projection::Perspective { vertical_fov_degrees } => Camera::perspective(eye, target, up, vertical_fov_degrees)?,
    };
    if near.is_none() && far.is_none() {
        return Ok(built);
    }
    built.with_clip(near.unwrap_or(built.near), far.unwrap_or(built.far))
}

/// Renders one resident revision through one camera and returns the pass bytes.
pub fn render_document(document: &media_mesh::MeshDocument, request: &RenderRequest) -> Result<RenderResult, Error> {
    render_styled(document, &Styling::default(), request)
}

/// Renders one resident revision with its Open3D styling through one camera.
///
/// Passes unaffected by styling come from the neutral viewport; the material
/// and toon passes, plus clay, checker and normals when custom normals exist,
/// are shaded by the styled renderer from the same pose or clip evaluation.
pub fn render_styled(
    document: &media_mesh::MeshDocument,
    styling: &Styling,
    request: &RenderRequest,
) -> Result<RenderResult, Error> {
    let resolved = open3d_modeling::model::resolve_models(document)?;
    let document = &resolved;
    let subject = subject_document(document, request.pose.as_ref(), request.clip.as_ref())?;
    let mut review = media_viewport::review(&subject, &request.camera, request.width, request.height, &request.options)?;
    if !styling.is_empty() {
        let images = styled::render_passes(&subject, styling, &request.camera, request.width, request.height, &request.options)?;
        for (pass, image) in images {
            review.images.insert(pass, image);
        }
    }
    let mut passes = Vec::new();
    for pass in review.passes() {
        if let Some(png) = review.png(pass)? {
            passes.push(RenderPassBytes { pass, png });
        }
    }
    Ok(RenderResult { width: review.width, height: review.height, covered_pixels: review.covered, revision: document.revision, passes })
}

/// Renders document text through one camera; explicit file operations decode here.
pub fn render_typed(document: &str, request: &RenderRequest) -> Result<RenderResult, Error> {
    let styled = decode_styled(document)?;
    render_styled(&styled.document, &styled.styling, request)
}

/// Picks the frontmost surface at one pixel of a resident revision.
pub fn pick_document(document: &media_mesh::MeshDocument, request: &PickRequest) -> Result<PickResult, Error> {
    pick_styled(document, &Styling::default(), request)
}

/// Picks the frontmost surface at one pixel using the styled geometry buffers.
///
/// The returned normal honours authored custom normals, so a pick agrees with
/// the styled shading that drew the pixel.
pub fn pick_styled(document: &media_mesh::MeshDocument, styling: &Styling, request: &PickRequest) -> Result<PickResult, Error> {
    let resolved = open3d_modeling::model::resolve_models(document)?;
    let document = &resolved;
    if request.width == 0 || request.height == 0 || request.x >= request.width || request.y >= request.height {
        return Err(Error::invalid_input(format!(
            "pick: pixel ({}, {}) is outside a {}x{} frame",
            request.x, request.y, request.width, request.height
        )));
    }
    let subject = subject_document(document, request.pose.as_ref(), request.clip.as_ref())?;
    let (object_id, material, depth_mm, normal, uv) = if styling.is_empty() {
        let render = media_viewport::render_document(&subject, &request.camera, request.width, request.height)?;
        let index = request.y as usize * request.width as usize + request.x as usize;
        (render.object_ids[index], render.materials[index], render.depth_mm[index], render.normals[index], if render.uv_covered[index] { Some(render.uvs[index]) } else { None })
    }
    else {
        styled::pick_from_styled(&subject, styling, &request.camera, request.width, request.height, request.x, request.y)?
    };
    let hit = if object_id == media_viewport::NO_OBJECT {
        None
    }
    else {
        let object = document
            .objects()
            .iter()
            .find(|object| object.id.0 == object_id)
            .ok_or_else(|| Error::invalid_input(format!("pick: object {object_id} is not in the document")))?;
        let view_definition = subject.object(object.id).map(|viewed| viewed.definition.0);
        Some(PickHit {
            object: object.id.0,
            name: object.name.clone(),
            definition: object.definition.0,
            view_definition,
            visible: object.visible,
            material,
            depth_mm,
            normal,
            uv,
        })
    };
    Ok(PickResult { x: request.x, y: request.y, width: request.width, height: request.height, hit })
}

/// Picks document text; explicit file operations decode here.
pub fn pick_typed(document: &str, request: &PickRequest) -> Result<PickResult, Error> {
    let styled = decode_styled(document)?;
    pick_styled(&styled.document, &styled.styling, request)
}

#[cfg(test)]
mod tests {
    use super::*;
    use geometry::Vec3;
    use media_mesh::{FaceSelection, Influence, VertexId};
    use open3d_animation::clip::{ClipDeclaration, LoopMode, ObjectKey, ObjectTrack, RotationKey, RotationTrack, TimeWindow};
    use open3d_animation::command::{AnimationCommand, JointRecord, JointRole};
    use open3d_animation::doc::run_animation;
    use open3d_animation::skeletal::{JointDeclaration, SkeletonDeclaration};
    use open3d_document::{decode_document, new_document};
    use open3d_modeling::command::{ModelingCommand, WeightedVertex};
    use open3d_modeling::doc::run_modeling;
    use open3d_types::Trs;

    enum TestCommand {
        Modeling(ModelingCommand),
        Animation(AnimationCommand),
    }

    fn m(command: ModelingCommand) -> TestCommand {
        TestCommand::Modeling(command)
    }

    fn a(command: AnimationCommand) -> TestCommand {
        TestCommand::Animation(command)
    }

    fn try_run(document: &str, commands: &[TestCommand]) -> Result<String, Error> {
        let mut document = decode_document(document)?;
        document.begin_edit(None)?;
        for (index, command) in commands.iter().enumerate() {
            let result = match command {
                TestCommand::Modeling(inner) => run_modeling(&mut document, inner).map(|_| ()),
                TestCommand::Animation(inner) => run_animation(&mut document, inner).map(|_| ()),
            };
            result.map_err(|error| error.with_context("command", index.to_string()))?;
        }
        document.validate()?;
        document.to_json()
    }

    fn run(document: &str, commands: &[TestCommand]) -> String {
        try_run(document, commands).expect("the batch applies")
    }

    fn boxed() -> String {
        let empty = new_document().expect("new");
        run(&empty, &[m(ModelingCommand::AddBoxy { name: "crate".into(), size: [100.0, 100.0, 100.0] })])
    }

    fn joint(name: &str, parent: Option<&str>, head: Vec3, tail: Vec3) -> JointDeclaration {
        JointDeclaration { name: name.into(), parent: parent.map(str::to_owned), head, tail, up: [0.0, 0.0, 1.0], hinge: None }
    }

    fn joint_record(name: &str, parent: Option<&str>, head: Vec3, tail: Vec3) -> JointRecord {
        JointRecord { name: name.into(), parent: parent.map(str::to_owned), head, tail, up: [0.0, 0.0, 1.0], role: JointRole::Deform, hinge: None }
    }

    fn uniform_weights(document: &str, definition: u32, joint: u32) -> Vec<WeightedVertex> {
        open3d_modeling::doc::vertices_typed(document, definition)
            .expect("vertices")
            .vertices
            .into_iter()
            .map(|vertex| WeightedVertex {
                vertex: VertexId(vertex.id),
                influences: vec![Influence { joint, weight: 1.0 }],
            })
            .collect()
    }

    fn pass_bytes(result: &RenderResult, name: &str) -> Vec<u8> {
        result
            .passes
            .iter()
            .find(|pass| pass_name(pass.pass) == name)
            .map_or_else(|| panic!("no {name} pass"), |pass| pass.png.clone())
    }

    #[test]
    fn a_render_samples_a_stored_clip_through_its_window() {
        let document = boxed();
        let placed = run(&document, &[m(ModelingCommand::Place { name: "crate".into(), definition: 0, transform: Trs::default() })]);
        let weights = uniform_weights(&placed, 0, 0);
        let wave = ClipDeclaration {
            name: "wave".into(),
            length: 4,
            loop_mode: LoopMode::Once,
            window: Some(TimeWindow::once(10, 4)),
            tracks: vec![RotationTrack {
                joint: "root".into(),
                keys: vec![
                    RotationKey { at: 0, axis: [0.0, 0.0, 1.0], degrees: 0.0, ease: Default::default(), curve: None },
                    RotationKey { at: 4, axis: [0.0, 0.0, 1.0], degrees: 90.0, ease: Default::default(), curve: None },
                ],
            }],
            translations: Vec::new(),
            objects: Vec::new(),
            morphs: Vec::new(),
        };
        let stored = run(
            &placed,
            &[
                a(AnimationCommand::SkeletonSet { joints: vec![joint_record("root", None, [0.0, 0.0, 0.0], [0.0, 50.0, 0.0])] }),
                m(ModelingCommand::SetWeights { definition: 0, weights }),
                a(AnimationCommand::ClipAdd { clip: wave }),
            ],
        );
        let camera = Camera::orthographic([0.0, 0.0, 500.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 200.0).expect("a camera");
        let request = |clip: Option<RenderClip>, pose: Option<RenderPose>| RenderRequest {
            camera,
            width: 32,
            height: 32,
            pose,
            clip,
            options: ReviewOptions { passes: vec![Pass::Clay], ..ReviewOptions::default() },
        };
        // Project frame twelve is local frame two under the window, so the crate
        // turns forty-five degrees; the same picture must come from an explicit
        // pose, which is the equivalence this path has to keep.
        let by_clip = render_typed(&stored, &request(Some(RenderClip { name: "wave".into(), frame: 12.0 }), None)).expect("a render");
        let posed = RenderPose::new(SkeletonDeclaration {
            joints: vec![joint("root", None, [0.0, 0.0, 0.0], [0.0, 50.0, 0.0])],
            rotations: vec![open3d_animation::skeletal::RotationDeclaration { joint: "root".into(), axis: [0.0, 0.0, 1.0], degrees: 45.0 }],
            translations: Vec::new(),
        });
        let by_pose = render_typed(&stored, &request(None, Some(posed))).expect("a render");
        assert_eq!(pass_bytes(&by_clip, "clay"), pass_bytes(&by_pose, "clay"), "the clip and the pose reach the same picture");
        assert_eq!(by_clip.revision, by_pose.revision, "a render never edits the document");
        // A frame before the window, a clip that moves placements and a request
        // that asks for both a pose and a clip are all refused.
        let error = render_typed(&stored, &request(Some(RenderClip { name: "wave".into(), frame: 9.0 }), None))
            .expect_err("before the window");
        assert!(error.message.contains("outside the window"), "{}", error.message);
        let both = RenderPose::new(SkeletonDeclaration { joints: Vec::new(), rotations: Vec::new(), translations: Vec::new() });
        let error = render_typed(&stored, &request(Some(RenderClip { name: "wave".into(), frame: 11.0 }), Some(both)))
            .expect_err("both");
        assert!(error.message.contains("not both"), "{}", error.message);
        let hop = ClipDeclaration {
            name: "hop".into(),
            length: 4,
            loop_mode: LoopMode::Once,
            window: None,
            tracks: Vec::new(),
            translations: Vec::new(),
            objects: vec![ObjectTrack {
                object: "crate".into(),
                keys: vec![ObjectKey { at: 0, offset: [0.0, 10.0, 0.0], ease: Default::default(), curve: None }],
            }],
            morphs: Vec::new(),
        };
        let with_hop = run(&stored, &[a(AnimationCommand::ClipAdd { clip: hop })]);
        let hopped = render_typed(&with_hop, &request(Some(RenderClip { name: "hop".into(), frame: 1.0 }), None))
            .expect("a clip that moves a placement renders");
        let still = render_typed(&stored, &request(None, None)).expect("rest");
        assert_ne!(pass_bytes(&hopped, "clay"), pass_bytes(&still, "clay"), "a placement channel reaches the picture");
    }

    #[test]
    fn a_pixel_pick_names_the_frontmost_placement_under_the_same_camera() {
        let empty = new_document().expect("new");
        let placed = run(
            &empty,
            &[
                m(ModelingCommand::AddBoxy { name: "near".into(), size: [100.0, 100.0, 40.0] }),
                m(ModelingCommand::Place {
                    name: "near".into(),
                    definition: 0,
                    transform: Trs { translation: [0.0, 0.0, 60.0], ..Trs::default() },
                }),
                m(ModelingCommand::AddBoxy { name: "far".into(), size: [100.0, 100.0, 100.0] }),
                m(ModelingCommand::Place { name: "far".into(), definition: 1, transform: Trs::default() }),
                m(ModelingCommand::AddMaterial { name: "brass".into(), color: "#cc9933".into() }),
                m(ModelingCommand::AssignMaterial {
                    definition: 0,
                    point: None,
                    by: Some(FaceSelection::Bounds { min: [-60.0, -60.0, -30.0], max: [60.0, 60.0, 30.0] }),
                    slot: 1,
                    tolerance: None,
                }),
            ],
        );
        let camera = || {
            media_viewport::Camera::orthographic([0.0, 0.0, 500.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 200.0).expect("a camera")
        };
        let probe = |text: &str, x: u32, y: u32, clip: Option<(&str, f32)>| -> PickResult {
            pick_typed(
                text,
                &PickRequest {
                    camera: camera(),
                    width: 64,
                    height: 64,
                    x,
                    y,
                    pose: None,
                    clip: clip.map(|(name, frame)| RenderClip { name: name.to_owned(), frame }),
                },
            )
            .expect("pick")
        };
        let front = probe(&placed, 32, 32, None).hit.expect("a hit");
        assert_eq!(front.name, "near");
        assert_eq!(front.object, 0);
        assert_eq!(front.material, 1, "the effective material slot comes back");
        assert!((420.0..=421.0).contains(&front.depth_mm), "the near plate front sits 420 mm away: {}", front.depth_mm);
        assert!(probe(&placed, 2, 2, None).hit.is_none(), "an empty pixel has no hit");

        let hidden = run(&placed, &[m(ModelingCommand::ShowObject { object: 0, visible: false })]);
        let back = probe(&hidden, 32, 32, None).hit.expect("a hit");
        assert_eq!(back.name, "far", "hiding the near plate exposes the far one");
        assert_eq!(back.object, 1);
        assert_eq!(back.material, 0);

        let moved = run(
            &placed,
            &[m(ModelingCommand::TransformObject {
                object: 0,
                transform: Trs { translation: [0.0, 80.0, 60.0], ..Trs::default() },
            })],
        );
        assert_eq!(probe(&moved, 32, 32, None).hit.expect("a hit").name, "far", "the moved plate no longer covers the centre");
        assert_eq!(probe(&moved, 32, 14, None).hit.expect("a hit").name, "near", "the lifted plate is hit where it moved to");

        let error = pick_typed(
            &placed,
            &PickRequest { camera: camera(), width: 64, height: 64, x: 64, y: 0, pose: None, clip: None },
        )
        .expect_err("outside");
        assert!(error.message.contains("outside"), "{}", error.message);

        // Non-uniform scale widens the plate past its unscaled silhouette; a
        // pixel outside the unscaled half-width still hits it once scaled.
        let scaled = run(
            &empty,
            &[
                m(ModelingCommand::AddBoxy { name: "plate".into(), size: [100.0, 100.0, 40.0] }),
                m(ModelingCommand::Place {
                    name: "plate".into(),
                    definition: 0,
                    transform: Trs { translation: [0.0, 0.0, 60.0], scale: [2.0, 0.5, 1.0], ..Trs::default() },
                }),
                m(ModelingCommand::AddBoxy { name: "back".into(), size: [300.0, 300.0, 10.0] }),
                m(ModelingCommand::Place {
                    name: "back".into(),
                    definition: 1,
                    transform: Trs { translation: [0.0, 0.0, -40.0], ..Trs::default() },
                }),
            ],
        );
        assert_eq!(
            probe(&scaled, 50, 32, None).hit.expect("a hit").name,
            "plate",
            "the scaled silhouette is hit where the unscaled one would miss"
        );
        assert_eq!(
            probe(&scaled, 32, 14, None).hit.expect("a hit").name,
            "back",
            "the squashed vertical axis no longer reaches y = 55"
        );

        // Clicking a moving placement follows the evaluated clip frame.
        let hop = ClipDeclaration {
            name: "hop".into(),
            length: 4,
            loop_mode: LoopMode::Once,
            window: None,
            tracks: Vec::new(),
            translations: Vec::new(),
            objects: vec![ObjectTrack {
                object: "near".into(),
                keys: vec![
                    ObjectKey { at: 0, offset: [0.0, 0.0, 0.0], ease: Default::default(), curve: None },
                    ObjectKey { at: 4, offset: [0.0, 160.0, 0.0], ease: Default::default(), curve: None },
                ],
            }],
            morphs: Vec::new(),
        };
        let animated = run(&placed, &[a(AnimationCommand::ClipAdd { clip: hop })]);
        assert_eq!(probe(&animated, 32, 32, Some(("hop", 0.0))).hit.expect("a hit").name, "near", "frame zero still hits the plate");
        assert_eq!(
            probe(&animated, 32, 32, Some(("hop", 2.0))).hit.expect("a hit").name,
            "far",
            "the animated plate leaves the centre pixel"
        );
        assert_eq!(
            probe(&animated, 32, 14, Some(("hop", 2.0))).hit.expect("a hit").name,
            "near",
            "the clip position is where the plate is now hit"
        );
    }

    #[test]
    fn a_render_answers_one_png_per_requested_pass() {
        let document = boxed();
        let placed = run(&document, &[m(ModelingCommand::Place { name: "crate".into(), definition: 0, transform: Trs::default() })]);
        let camera = Camera::orthographic([0.0, 0.0, 5000.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 2000.0).expect("a camera");
        let result = render_typed(
            &placed,
            &RenderRequest {
                camera,
                width: 64,
                height: 48,
                pose: None,
                clip: None,
                options: ReviewOptions { passes: vec![Pass::Clay, Pass::Depth], ..ReviewOptions::default() },
            },
        )
        .expect("a render");
        assert_eq!(result.width, 64);
        assert_eq!(result.height, 48);
        assert_eq!(result.revision, 2, "the render reports the revision it drew");
        assert!(result.covered_pixels > 0, "the crate is in frame");
        assert_eq!(result.passes.len(), 2);
        let clay = pass_bytes(&result, "clay");
        assert!(clay.starts_with(&[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n']), "PNG signature");
        assert!(!pass_bytes(&result, "depth").is_empty());
        assert!(result.passes.iter().all(|pass| pass_name(pass.pass) != "wire"), "an unrequested pass is absent");
    }

    #[test]
    fn a_render_refuses_a_camera_that_cannot_see() {
        let document = boxed();
        let error = Camera::orthographic([0.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 2000.0)
            .expect_err("eye and target are the same");
        assert!(error.message.contains("same point"), "{}", error.message);
        let camera = Camera::perspective([0.0, 0.0, 5000.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 40.0).expect("a camera");
        let error = render_typed(
            &document,
            &RenderRequest { camera, width: 32, height: 9000, pose: None, clip: None, options: ReviewOptions::default() },
        )
        .expect_err("the frame is too large");
        assert!(error.message.contains("frame"), "{}", error.message);
    }

    #[test]
    fn a_posed_render_deforms_the_crate_without_rewriting_it() {
        // Bind every corner of the crate to one bone that runs through its middle.
        let document = boxed();
        let placed = run(&document, &[m(ModelingCommand::Place { name: "crate".into(), definition: 0, transform: Trs::default() })]);
        let weights = uniform_weights(&placed, 0, 0);
        let bound = run(&placed, &[m(ModelingCommand::SetWeights { definition: 0, weights })]);
        let camera = Camera::orthographic([0.0, 0.0, 5000.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 2000.0).expect("a camera");
        let rest_request = RenderRequest::new(camera, 64, 64);
        let pose = RenderPose::new(SkeletonDeclaration {
            joints: vec![joint("spine", None, [0.0, 0.0, 0.0], [0.0, 100.0, 0.0])],
            rotations: vec![open3d_animation::skeletal::RotationDeclaration { joint: "spine".into(), axis: [0.0, 0.0, 1.0], degrees: 30.0 }],
            translations: Vec::new(),
        });
        let posed_request = RenderRequest { pose: Some(pose), ..rest_request.clone() };
        let rest_answer = render_typed(&bound, &rest_request).expect("a rest render");
        let posed_answer = render_typed(&bound, &posed_request).expect("a posed render");
        assert_ne!(pass_bytes(&rest_answer, "clay"), pass_bytes(&posed_answer, "clay"), "the pose changes the picture");
        assert_eq!(posed_answer.revision, rest_answer.revision, "a picture is never an edit");
        // A vertex outside the skeleton is refused instead of silently ignored.
        let out_of_range = bound.replace("\"joint\":0", "\"joint\":7");
        let error = render_typed(&out_of_range, &posed_request).expect_err("joint 7 does not exist");
        assert!(error.message.contains("joint 7 of 1"), "{}", error.message);
    }
}
