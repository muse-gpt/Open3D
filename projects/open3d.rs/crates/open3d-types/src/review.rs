//! Typed render and pick interface shared by every export.
//!
//! Requests and results are native Rust values: cameras, projections, review
//! options and pass bytes cross the binding as typed data, never as JSON text.
//! Host spellings (`verticalSize`, `coveredPixels`) belong to the export
//! projections, not to this module.

use media_types::Error;

pub use media_viewport::{Bone, Camera, Pass, Projection, ReviewOptions, Shade};

use crate::doc;
use crate::skeletal_animation::SkeletonDeclaration;

/// A pose applied to skinned definitions for one picture.
#[derive(Debug, Clone)]
pub struct RenderPose {
    /// Declared joints and the turns or translations to apply.
    pub skeleton: SkeletonDeclaration,
    /// Clamp hinged joints to their range.
    pub clamp: bool,
}

impl RenderPose {
    /// A pose that clamps hinged joints, the wire default.
    #[must_use]
    pub fn new(skeleton: SkeletonDeclaration) -> Self {
        Self { skeleton, clamp: true }
    }
}

/// One stored clip sampled at a project frame.
#[derive(Debug, Clone)]
pub struct RenderClip {
    /// Clip name stored in the document.
    pub name: String,
    /// Project frame mapped through the clip window.
    pub frame: f32,
}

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

/// Renders one revision through one camera and returns the pass bytes.
pub fn render_typed(document: &str, request: &RenderRequest) -> Result<RenderResult, Error> {
    let document = doc::decode_document(document)?;
    let subject = doc::subject_document(&document, request.pose.as_ref(), request.clip.as_ref())?;
    let review = media_viewport::review(&subject, &request.camera, request.width, request.height, &request.options)?;
    let mut passes = Vec::new();
    for pass in review.passes() {
        if let Some(png) = review.png(pass)? {
            passes.push(RenderPassBytes { pass, png });
        }
    }
    Ok(RenderResult { width: review.width, height: review.height, covered_pixels: review.covered, revision: document.revision, passes })
}

/// Picks the frontmost surface at one pixel through the same camera and view.
pub fn pick_typed(document: &str, request: &PickRequest) -> Result<PickResult, Error> {
    let document = doc::decode_document(document)?;
    if request.width == 0 || request.height == 0 || request.x >= request.width || request.y >= request.height {
        return Err(Error::invalid_input(format!(
            "pick: pixel ({}, {}) is outside a {}x{} frame",
            request.x, request.y, request.width, request.height
        )));
    }
    let subject = doc::subject_document(&document, request.pose.as_ref(), request.clip.as_ref())?;
    let render = media_viewport::render_document(&subject, &request.camera, request.width, request.height)?;
    let index = request.y as usize * request.width as usize + request.x as usize;
    let object_id = render.object_ids[index];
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
            material: render.materials[index],
            depth_mm: render.depth_mm[index],
            normal: render.normals[index],
            uv: if render.uv_covered[index] { Some(render.uvs[index]) } else { None },
        })
    };
    Ok(PickResult { x: request.x, y: request.y, width: request.width, height: request.height, hit })
}
