//! Typed render and pick interface over the shared frame evaluation.
//!
//! Requests and results are native Rust values: cameras, projections, review
//! options and pass bytes cross the binding as typed data, never as JSON text.
//! Host spellings (`verticalSize`, `coveredPixels`) belong to the export
//! projections, not to this crate.
//!
//! ## Single-frame contract
//!
//! Projection, near/far clipping, perspective-correct interpolation, depth,
//! back-face culling, MASK discarding, object and material ids, normals, UVs
//! and weights are evaluated in one place: the Boost `media_viewport` rasteriser
//! (`render_document_with`). This crate holds no second evaluator of its own.
//!
//! Every channel read from one picture comes from one rasterisation of that
//! same subject. The render path encodes its pass images from the frame its
//! evaluation produced; the pick path reads the authority channels from its
//! evaluation of the identical subject. The Boost evaluator is deterministic
//! and side-effect free, so two evaluations of the identical subject agree.
//!
//! The neutral frame is the sole authority for:
//!
//! * visibility and coverage (`covered_pixels`): the frame's depth buffer; a
//!   pixel the evaluator never reached reports [`NO_OBJECT`];
//! * the object id, material slot, depth, normal and UV returned by a pick:
//!   the frame's per-pixel channels at that pixel, so a hit always lands on the
//!   surface the picture drew.
//!
//! ### Transparent layers
//!
//! The authority channels record the frontmost fragment that survived the near
//! and far planes, back-face culling and MASK discard. A BLEND fragment does not
//! create a separate pick target: a blend layer behind any recorded fragment is
//! not picked, and a blend layer that is the frontmost fragment is picked by its
//! recorded object, material, depth, normal and UV. The material pass then
//! composites blend layers far-to-near over the opaque fragment; that composite
//! does not change which surface a pixel picks. Coverage counts every pixel
//! reached by a non-discarded fragment, opaque or blend.
//!
//! ### Styled extension contract
//!
//! A future styled layer must shade pixels already present in the neutral frame.
//! It must not rasterise a second copy of the scene to decide visibility,
//! coverage, object id, material, depth, normal or UV, and it must not report
//! pick or coverage from its own buffers. If a styled pass overlays independent
//! inking, it sits on top of the neutral picture but the authority channels
//! stay those of the neutral frame.

#![deny(missing_docs)]

use media_mesh::{DefinitionId, MeshDocument};
use media_types::Error;

pub use media_viewport::{Bone, Camera, NO_OBJECT, Pass, Projection, ReviewOptions, Shade};
/// Shared direct-light microfacet shading, re-exported for consumers.
pub use media_viewport::microfacet;
pub use open3d_animation::{RenderClip, RenderPose};

use open3d_animation::doc::subject_document;
use open3d_document::decode_styled;
use open3d_document::style::Styling;

mod styled;
#[cfg(all(windows, feature = "gpu-d3d12"))]
mod gpu;

/// Resident texture decode / upload / cache-hit counters plus resident payload bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextureUsage {
    /// Raw embedded streams decoded into bitmaps.
    pub decoded: u32,
    /// Resident slots filled after a decode.
    pub uploaded: u32,
    /// Resident bitmaps handed back on a cache hit.
    pub readbacks: u32,
    /// Decoded RGBA payload bytes kept between frames.
    pub resident_bytes: usize,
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
        Pass::LayeredSpecular => "layeredSpecular",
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
        "layeredSpecular" | "layered-specular" => Pass::LayeredSpecular,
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

/// Resolves attached models and evaluates the posed or clipped subject once.
///
/// Both the render path and the pick path go through this, so a picture and a
/// hit are evaluated from the same subject. The rasterisation itself stays in
/// Boost; this only resolves the model layer and applies the pose or clip.
fn evaluated_subject(
    document: &MeshDocument,
    pose: Option<&RenderPose>,
    clip: Option<&RenderClip>,
) -> Result<MeshDocument, Error> {
    let resolved = open3d_modeling::model::resolve_models(document)?;
    subject_document(&resolved, pose, clip)
}

/// Rasterises the evaluated subject through the Boost evaluator once.
///
/// This is the single frame the neutral channels come from. Tests read it to
/// verify visibility, coverage, object id, material, depth, normal and UV off
/// one evaluation; host-facing render and pick keep their own Boost entry
/// points so pass images and pick results stay byte-compatible.
fn neutral_frame(
    subject: &MeshDocument,
    camera: &Camera,
    width: u32,
    height: u32,
    weight_joint: Option<u32>,
) -> Result<media_viewport::Render, Error> {
    media_viewport::render_document_with(subject, camera, width, height, weight_joint)
}

/// Renders one resident revision through one camera and returns the pass bytes.
pub fn render_document(document: &MeshDocument, request: &RenderRequest) -> Result<RenderResult, Error> {
    let subject = evaluated_subject(document, request.pose.as_ref(), request.clip.as_ref())?;
    let review = media_viewport::review(&subject, &request.camera, request.width, request.height, &request.options)?;
    let mut passes = Vec::new();
    for pass in review.passes() {
        if let Some(png) = review.png(pass)? {
            passes.push(RenderPassBytes { pass, png });
        }
    }
    Ok(RenderResult { width: review.width, height: review.height, covered_pixels: review.covered, revision: document.revision, passes })
}

/// Bakes the persisted authored/vertex normal overrides onto a cloned subject
/// mesh before evaluation.
///
/// Priority on every corner: styling corner override → styling vertex override
/// → the mesh's imported raw corner normal → (Boost's geometric fallback once
/// evaluated). The authored normals live in the styling extension, so they are
/// copied onto the evaluated clone only; the resident document is untouched.
fn bake_styling_normals(subject: &mut MeshDocument, styling: &Styling) -> Result<(), Error> {
    for (&definition, normals) in &styling.normals {
        let Some(mesh) = subject.definition_mesh(DefinitionId(definition))
        else {
            continue;
        };
        let mut baked = mesh.clone();
        let mut updates: Vec<(media_mesh::FaceId, usize, [f32; 3])> = Vec::new();
        for face in baked.faces() {
            for (corner, vertex) in face.vertices.iter().enumerate() {
                let authored = normals
                    .corners
                    .get(&(face.id.0, corner as u32))
                    .copied()
                    .or_else(|| normals.vertices.get(&vertex.0).copied())
                    .or_else(|| baked.corner_normal(face.id, corner));
                if let Some(normal) = authored {
                    updates.push((face.id, corner, normal));
                }
            }
        }
        for (face, corner, normal) in updates {
            baked.set_corner_normal(face, corner, normal)?;
        }
        subject.set_definition_mesh(DefinitionId(definition), baked)?;
    }
    // Bake per-slot product visibility flags onto the evaluated clone so the
    // Boost single pass owns MASK discard and double-sided culling. A style that
    // sets a positive threshold overrides to Mask; an unset threshold leaves the
    // source material's alpha mode, cutoff and side inherited.
    let slots: Vec<(u16, f32, bool)> = subject
        .materials()
        .iter()
        .enumerate()
        .map(|(index, _)| {
            let slot = index as u16;
            let style = styling.style_for(slot);
            (slot, style.transparency_cutoff, style.double_sided)
        })
        .collect();
    for (slot, cutoff, double_sided) in slots {
        if cutoff > 0.0 {
            subject.set_material_surface(slot, media_mesh::MaterialAlphaMode::Mask, cutoff, double_sided)?;
        }
    }
    Ok(())
}

/// Encodes one review into the pass-byte result.
fn encode_review(review: media_viewport::Review, revision: u32) -> Result<RenderResult, Error> {
    let mut passes = Vec::new();
    for pass in review.passes() {
        if let Some(png) = review.png(pass)? {
            passes.push(RenderPassBytes { pass, png });
        }
    }
    Ok(RenderResult { width: review.width, height: review.height, covered_pixels: review.covered, revision, passes })
}

/// One resident evaluation the session keeps to serve repeated hot picks and
/// relights without running the visibility evaluator a second time.
///
/// The bundled [`media_viewport::Evaluated`] is the single authority frame; the
/// session reuses it for every pixel query and pass shade that match the same
/// revision, camera, frame size, pose, clip and review options. It never holds
/// a second rasterisation.
#[derive(Clone, Debug)]
pub struct StyledEvaluation {
    resolved: MeshDocument,
    subject: MeshDocument,
    feed: MeshDocument,
    evaluated: media_viewport::Evaluated,
    styled: bool,
    registry: std::cell::RefCell<styled::TextureRegistry>,
}

/// Subject prepared before any camera-dependent visibility evaluation.
///
/// Resolves the model layer, applies pose/clip and bakes authored normal
/// overrides once. Changing only the camera or the visibility options reuses
/// this identity-stage result and runs the Boost visibility evaluator alone.
#[derive(Clone, Debug)]
pub struct PreparedSubject {
    resolved: MeshDocument,
    subject: MeshDocument,
    feed: MeshDocument,
    styled: bool,
}

/// Resolves the model layer, applies the pose or clip and bakes authored
/// normal overrides into one reusable subject.
pub fn prepare_styled(
    document: &MeshDocument,
    styling: &Styling,
    pose: Option<&RenderPose>,
    clip: Option<&RenderClip>,
) -> Result<PreparedSubject, Error> {
    let resolved = open3d_modeling::model::resolve_models(document)?;
    let subject = subject_document(&resolved, pose, clip)?;
    let styled = !styling.is_empty();
    let feed = if styled {
        let mut baked = subject.clone();
        bake_styling_normals(&mut baked, styling)?;
        baked
    } else {
        subject.clone()
    };
    Ok(PreparedSubject { resolved, subject, feed, styled })
}

impl PreparedSubject {
    /// Whether the prepared subject carries a styled normal feed.
    #[must_use]
    pub fn is_styled(&self) -> bool {
        self.styled
    }

    /// Rebakes only the styled normal feed from the retained subject; geometry
    /// and skin work are untouched when styles are added or cleared.
    pub fn refresh_styling(&mut self, document: &MeshDocument, styling: &Styling) -> Result<(), Error> {
        self.feed = self.subject.clone();
        self.styled = !styling.is_empty();
        if self.styled {
            bake_styling_normals(&mut self.feed, styling)?;
        }
        self.refresh_appearance(document)?;
        Ok(())
    }

    /// Refreshes material appearance and per-object material overrides on the
    /// prepared feed without resolving models or rebuilding geometry/skin.
    pub fn refresh_appearance(&mut self, document: &MeshDocument) -> Result<(), Error> {
        for (index, material) in document.materials().iter().enumerate() {
            let slot = u16::try_from(index).map_err(|_| Error::invalid_input("material slot index exceeds u16"))?;
            if index >= self.feed.materials().len() {
                self.feed.add_material(&material.name, &material.color)?;
            }
            self.feed.update_material(slot, &material.color)?;
            self.feed.set_material_base_factor(slot, material.base_color_factor)?;
            self.feed.set_material_pbr_factors(slot, material.metallic_factor, material.roughness_factor, material.normal_scale)?;
            self.feed.set_material_surface(slot, material.alpha_mode, material.alpha_cutoff, material.double_sided)?;
        }
        let previous: Vec<(media_mesh::ObjectId, Vec<u16>)> = self
            .feed
            .objects()
            .iter()
            .map(|object| (object.id, object.material_overrides.keys().copied().collect()))
            .collect();
        for (id, slots) in previous {
            for slot in slots {
                self.feed.set_material_override(id, slot, None)?;
            }
        }
        for object in document.objects() {
            for (&slot, &target) in &object.material_overrides {
                self.feed.set_material_override(object.id, slot, Some(target))?;
            }
        }
        Ok(())
    }

    /// Runs the single camera/size-dependent visibility evaluation on this
    /// already prepared subject.
    pub fn evaluate(&self, camera: &Camera, width: u32, height: u32, options: &ReviewOptions) -> Result<StyledEvaluation, Error> {
        let evaluated = media_viewport::evaluate(&self.feed, camera, width, height, options, &media_viewport::StyleOverrides::inherited())?;
        Ok(StyledEvaluation {
            resolved: self.resolved.clone(),
            subject: self.subject.clone(),
            feed: self.feed.clone(),
            evaluated,
            styled: self.styled,
            registry: std::cell::RefCell::default(),
        })
    }
}

/// Resolves the model layer, applies the pose or clip, bakes authored normal
/// overrides and runs the single Boost visibility evaluation once.
///
/// An empty styling feeds the posed subject straight to the neutral evaluator; a
/// non-empty styling bakes its authored normals onto a cloned subject first. The
/// returned handle keeps the resident texture registry for later relights.
pub fn evaluate_styled(
    document: &MeshDocument,
    styling: &Styling,
    camera: &Camera,
    width: u32,
    height: u32,
    pose: Option<&RenderPose>,
    clip: Option<&RenderClip>,
    options: &ReviewOptions,
) -> Result<StyledEvaluation, Error> {
    prepare_styled(document, styling, pose, clip)?.evaluate(camera, width, height, options)
}

/// Shades the requested passes from one already-evaluated frame.
///
/// The styled overlay only annotates pixels the authority frame reached; it
/// never re-rasterises or picks a second copy of the scene. The resident texture
/// registry is reused across repeated renders of the same retained frame.
pub fn render_evaluation(evaluation: &StyledEvaluation, styling: &Styling, request: &RenderRequest) -> Result<RenderResult, Error> {
    let mut review = evaluation.evaluated.review.clone();
    if evaluation.styled {
        let images = styled::render_passes(
            &evaluation.feed,
            styling,
            &evaluation.evaluated.frame,
            &request.options,
            &mut evaluation.registry.borrow_mut(),
        )?;
        for (pass, image) in images {
            review.images.insert(pass, image);
        }
    }
    encode_review(review, evaluation.resolved.revision)
}

/// Drops device-owned GPU resources only.
///
/// CPU prepared subjects, visibility frames and texture bitmaps are untouched;
/// the next GPU request creates a fresh device and re-uploads its resources.
pub fn invalidate_gpu_device() {
    #[cfg(all(windows, feature = "gpu-d3d12"))]
    gpu::invalidate_device();
}

/// Resident texture usage of the retained frame: decode / upload / readback
/// counts and decoded RGBA payload bytes kept between frames.
impl StyledEvaluation {
    /// Resident texture decode / upload / readback counts and payload bytes.
    #[must_use]
    pub fn texture_usage(&self) -> TextureUsage {
        let usage = self.registry.borrow().usage();
        TextureUsage {
            decoded: usage.decoded,
            uploaded: usage.uploaded,
            readbacks: usage.readbacks,
            resident_bytes: usage.resident_bytes,
        }
    }
}

/// Renders one resident revision with its Open3D styling through one camera.
///
/// An empty styling routes to the neutral Boost evaluation, whose own single
/// pass owns visibility, MASK discard, blending and coverage. A non-empty
/// styling bakes its authored normals onto the cloned subject, runs the one
/// Boost evaluation to obtain the review and the read-only authoritative
/// frame, and shades the product passes on top of that frame; the styled
/// overlay never rasterises or picks a second copy of the scene.
pub fn render_styled(
    document: &MeshDocument,
    styling: &Styling,
    request: &RenderRequest,
) -> Result<RenderResult, Error> {
    let evaluation = evaluate_styled(
        document,
        styling,
        &request.camera,
        request.width,
        request.height,
        request.pose.as_ref(),
        request.clip.as_ref(),
        &request.options,
    )?;
    render_evaluation(&evaluation, styling, request)
}

/// Renders document text through one camera; explicit file operations decode here.
pub fn render_typed(document: &str, request: &RenderRequest) -> Result<RenderResult, Error> {
    let styled = decode_styled(document)?;
    render_styled(&styled.document, &styled.styling, request)
}

/// Picks the frontmost surface at one pixel of a resident revision.
///
/// The hit is read from the same Boost frame authority channels described in
/// the module docs: the frontmost non-discarded fragment at the pixel.
pub fn pick_document(document: &MeshDocument, request: &PickRequest) -> Result<PickResult, Error> {
    if request.width == 0 || request.height == 0 || request.x >= request.width || request.y >= request.height {
        return Err(Error::invalid_input(format!(
            "pick: pixel ({}, {}) is outside a {}x{} frame",
            request.x, request.y, request.width, request.height
        )));
    }
    let resolved = open3d_modeling::model::resolve_models(document)?;
    let subject = subject_document(&resolved, request.pose.as_ref(), request.clip.as_ref())?;
    let render = neutral_frame(&subject, &request.camera, request.width, request.height, None)?;
    let index = request.y as usize * request.width as usize + request.x as usize;
    let object_id = render.object_ids[index];
    let hit = if object_id == NO_OBJECT {
        None
    }
    else {
        let object = resolved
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

/// Picks the frontmost surface at one pixel from one already-evaluated frame.
///
/// The object, material, depth, normal and UV are the frame's authority channels
/// for that pixel. The styled overlay owns no pick target of its own.
pub fn pick_evaluation(evaluation: &StyledEvaluation, request: &PickRequest) -> Result<PickResult, Error> {
    if request.width == 0 || request.height == 0 || request.x >= request.width || request.y >= request.height {
        return Err(Error::invalid_input(format!(
            "pick: pixel ({}, {}) is outside a {}x{} frame",
            request.x, request.y, request.width, request.height
        )));
    }
    let index = request.y as usize * request.width as usize + request.x as usize;
    let frame = &evaluation.evaluated.frame;
    let object_id = frame.object_at(index);
    let material = frame.material_at(index);
    // Zero-alpha BLEND fragments are already dropped by the Boost shared
    // evaluator: they are neither a pixel surface nor a fragment-table entry,
    // so the frame's NO_OBJECT / NO_MATERIAL / infinite depth already mean
    // "no valid surface". The product side does not re-judge alpha here.
    let depth_mm = frame.depth_at(index);
    let normal = frame.normal_at(index);
    let uv = frame.uv_at(index);
    let hit = if object_id == NO_OBJECT {
        None
    }
    else {
        let object = evaluation
            .resolved
            .objects()
            .iter()
            .find(|object| object.id.0 == object_id)
            .ok_or_else(|| Error::invalid_input(format!("pick: object {object_id} is not in the document")))?;
        let view_definition = evaluation.subject.object(object.id).map(|viewed| viewed.definition.0);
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

/// Picks the frontmost surface at one pixel from the single authoritative frame.
///
/// An empty styling reads the neutral evaluation; a non-empty styling bakes its
/// authored normals onto the cloned subject and evaluates the same single pass,
/// so a pick agrees with the styled shading that drew the pixel.
pub fn pick_styled(document: &MeshDocument, styling: &Styling, request: &PickRequest) -> Result<PickResult, Error> {
    let evaluation = evaluate_styled(
        document,
        styling,
        &request.camera,
        request.width,
        request.height,
        request.pose.as_ref(),
        request.clip.as_ref(),
        &ReviewOptions::default(),
    )?;
    pick_evaluation(&evaluation, request)
}

/// Picks document text; explicit file operations decode here.
pub fn pick_typed(document: &str, request: &PickRequest) -> Result<PickResult, Error> {
    let styled = decode_styled(document)?;
    pick_styled(&styled.document, &styled.styling, request)
}

/// Evidence from the hardware device that rasterised the preview.
#[derive(Debug, Clone)]
pub struct GpuEvidence {
    /// Actual DXGI adapter name.
    pub adapter: String,
    /// Actual colour and depth sample count.
    pub samples: u32,
    /// Submitted indexed draws.
    pub draws: u32,
    /// Device time around raster, resolve and copy, when supported.
    pub gpu_micros: Option<f64>,
    /// GPU microseconds in raster/composite, resolve, post, and readback copy.
    pub stages: Option<[f64; 4]>,
    /// Unpadded linear RGBA16 readback bytes.
    pub readback_bytes: usize,
    /// Layer pass budget used by the depth-peeling pipeline.
    pub layers: u32,
    /// True for linear floating-point colour targets and resolve.
    pub hdr: bool,
    /// Peak component of the reconstructed linear frame.
    pub peak: f32,
    /// Pixels with a linear component above one before exposure.
    pub over_one: usize,
    /// CPU scene preparation duration.
    pub prepare_ms: f64,
    /// Host GPU submission and synchronous readback duration.
    pub submit_ms: f64,
    /// Host display conversion duration.
    pub display_ms: f64,
    /// Host PNG encoding duration.
    pub png_ms: f64,
}

/// GPU-rendered image and its execution evidence.
#[derive(Debug, Clone)]
pub struct GpuRender {
    /// PNG result under the requested observation.
    pub image: RenderResult,
    /// Device execution evidence.
    pub evidence: GpuEvidence,
    /// Optional unclipped linear RGBA16F readback in little-endian byte order.
    pub linear_rgba16f: Option<Vec<u8>>,
}

/// Appearance family used for an observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookKind {
    /// Byte-compatible original GPU preview.
    Legacy,
    /// Discrete bands and authored outline-friendly shading.
    Toon,
    /// Broad and narrow highlight lobes for the Korean character look.
    Korean,
    /// Continuous microfacet shading with the anime base colours preserved.
    SemiRealistic,
}

impl LookKind {
    /// PNG pass used for this appearance.
    pub fn pass(self) -> Pass {
        match self {
            Self::Legacy | Self::Toon => Pass::Toon,
            Self::Korean => Pass::LayeredSpecular,
            Self::SemiRealistic => Pass::Material,
        }
    }
}

/// Versioned appearance selection; lighting controls are per observation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderLook {
    /// Appearance contract version; v1 retains the original render.
    pub version: u32,
    /// GPU diagnostic output index; zero is the final image.
    pub diagnostic: u32,
    /// Enables key-light shadow mapping.
    pub shadows: bool,
    /// Selected appearance family.
    pub kind: LookKind,
    /// Rectangle half-width and half-height, in tangent-angle units.
    pub light_extent: [f32; 2],
    /// Key irradiance, before exposure.
    pub key_strength: f32,
    /// Reflected studio environment intensity.
    pub environment: f32,
    /// Exposure multiplier of the resolved linear frame.
    pub exposure: f32,
    /// Enables the fitted ACES display curve.
    pub tone_mapping: bool,
    /// Toon light band count (2–5).
    pub bands: u8,
    /// Linear tint of Toon shadows.
    pub shadow_tint: [f32; 3],
    /// Additive Toon rim intensity.
    pub rim: f32,
    /// Inward silhouette width in pixels (Toon only).
    pub outline: f32,
    /// Strength of the resolved-linear bright pass.
    pub bloom: f32,
    /// Linear tint of physical highlights.
    pub highlight_tint: [f32; 3],
    /// Global multiplier of the authored dielectric contribution.
    pub specular_scale: f32,
    /// Optional broad roughness, narrow roughness and narrow weight overrides.
    pub lobes: [Option<f32>; 3],
    /// Optional face protection override for skin surfaces.
    pub face_protection: Option<f32>,
}

impl RenderLook {
    /// Resolves a named v1 preset. An omitted look uses the existing GPU preview.
    pub fn preset(kind: Option<&str>, version: u32) -> Result<Self, Error> {
        if !matches!(version, 1 | 2) || (version == 2 && kind.is_none()) {
            return Err(Error::invalid_input("unsupported render look version"));
        }
        let kind = match kind {
            None => LookKind::Legacy,
            Some("toon" | "toon-default") => LookKind::Toon,
            Some("korean" | "korean-character") => LookKind::Korean,
            Some("semiRealistic" | "semi-realistic-anime") => LookKind::SemiRealistic,
            Some(other) => return Err(Error::invalid_input(format!("unknown render look `{other}`"))),
        };
        Ok(Self {
            version,
            diagnostic: 0,
            shadows: version == 2,
            kind,
            light_extent: if kind == LookKind::Korean { [0.09, 0.18] } else { [0.21, 0.28] },
            key_strength: 2.2,
            environment: 0.32,
            exposure: 1.0,
            tone_mapping: kind == LookKind::SemiRealistic,
            bands: 3,
            shadow_tint: [0.91, 0.93, 1.0],
            rim: 0.065,
            outline: 0.0,
            bloom: 0.0,
            highlight_tint: [1.0; 3],
            specular_scale: 1.0,
            lobes: [None; 3],
            face_protection: None,
        })
    }

    #[must_use]
    fn validate(self) -> Result<Self, Error> {
        let bound = |v: f32, lo, hi| (lo..=hi).contains(&v);
        if self.diagnostic > 12
            || ((self.diagnostic != 0 || self.shadows) && self.version != 2)
            || (self.kind == LookKind::Toon && matches!(self.diagnostic, 4..=8))
        {
            return Err(Error::invalid_input("unsupported diagnostic or shadow option for this render look"));
        }
        if !self.light_extent.into_iter().all(|v| bound(v, 0.0, 2.0))
            || !bound(self.key_strength, 0.0, 32.0)
            || !bound(self.environment, 0.0, 8.0)
            || !bound(self.exposure, 0.01, 8.0)
            || !bound(self.specular_scale, 0.0, 4.0)
            || !(2..=5).contains(&self.bands)
            || !bound(self.rim, 0.0, 1.0)
            || !bound(self.outline, 0.0, 3.0)
            || !bound(self.bloom, 0.0, 1.0)
            || !self.shadow_tint.into_iter().chain(self.highlight_tint).all(|v| bound(v, 0.0, 1.0))
            || self
                .lobes
                .into_iter()
                .enumerate()
                .any(|(i, v)| v.is_some_and(|x| !bound(x, if i < 2 { 0.04 } else { 0.0 }, 1.0)))
            || self.face_protection.is_some_and(|v| !bound(v, 0.0, 1.0))
        {
            return Err(Error::invalid_input("invalid or non-finite render look parameter"));
        }
        Ok(self)
    }
}

/// Renders one appearance pass on a real hardware GPU, with no CPU fallback.
pub fn render_gpu(document: &str, request: &RenderRequest, samples: u32, look: RenderLook) -> Result<GpuRender, Error> {
    if request.options.passes != [look.kind.pass()] || !matches!(samples, 1 | 4) {
        return Err(Error::unsupported("GPU requires the pass corresponding to its look, and 1 or 4 samples"));
    }
    let look = look.validate()?;
    #[cfg(all(windows, feature = "gpu-d3d12"))]
    {
        gpu::draw(document, request, samples, look)
    }
    #[cfg(not(all(windows, feature = "gpu-d3d12")))]
    {
        let _ = (document, request, samples, look);
        Err(gpu_unavailable("requires a Windows build with gpu-d3d12"))
    }
}

/// Reports an unavailable hardware renderer without a software fallback.
#[must_use]
pub fn gpu_unavailable(message: impl Into<String>) -> Error {
    Error { code: "gpu_unavailable", message: message.into(), context: Vec::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use geometry::Vec3;
    use media_mesh::{FaceSelection, Influence, MaterialAlphaMode, Mesh, MeshDocument, VertexId};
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
            fbx_motion: None,
            vmd_motion: None,
            timed_motion: None,
            binary_expression: false,
            expression_overrides: None,
            material_poses: Vec::new(),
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
        let by_clip = render_typed(&stored, &request(Some(RenderClip { fps: None, name: "wave".into(), frame: 12.0 }), None)).expect("a render");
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
        let error = render_typed(&stored, &request(Some(RenderClip { fps: None, name: "wave".into(), frame: 9.0 }), None))
            .expect_err("before the window");
        assert!(error.message.contains("outside the window"), "{}", error.message);
        let both = RenderPose::new(SkeletonDeclaration { joints: Vec::new(), rotations: Vec::new(), translations: Vec::new() });
        let error = render_typed(&stored, &request(Some(RenderClip { fps: None, name: "wave".into(), frame: 11.0 }), Some(both)))
            .expect_err("both");
        assert!(error.message.contains("not both"), "{}", error.message);
        let hop = ClipDeclaration {
            fbx_motion: None,
            vmd_motion: None,
            timed_motion: None,
            binary_expression: false,
            expression_overrides: None,
            material_poses: Vec::new(),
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
        let hopped = render_typed(&with_hop, &request(Some(RenderClip { fps: None, name: "hop".into(), frame: 1.0 }), None))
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
                    clip: clip.map(|(name, frame)| RenderClip { fps: None, name: name.to_owned(), frame }),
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
            fbx_motion: None,
            vmd_motion: None,
            timed_motion: None,
            binary_expression: false,
            expression_overrides: None,
            material_poses: Vec::new(),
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

    // ----- R1: single-frame visibility, coverage, pick and transparent policy -----

    use geometry::Affine3;

    fn ortho_camera() -> Camera {
        Camera::orthographic([0.0, 0.0, 500.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 40.0).expect("a camera")
    }

    /// One XY quad facing +Z; `reversed` turns the loop against the front winding.
    fn quad_mesh(reversed: bool, material: u16) -> Mesh {
        let mut mesh = Mesh::default();
        let bl = mesh.add_vertex([-10.0, -10.0, 0.0]);
        let br = mesh.add_vertex([10.0, -10.0, 0.0]);
        let tr = mesh.add_vertex([10.0, 10.0, 0.0]);
        let tl = mesh.add_vertex([-10.0, 10.0, 0.0]);
        let loop_ids = if reversed { vec![bl, tl, tr, br] } else { vec![bl, br, tr, tl] };
        let face = mesh.add_face(&loop_ids).expect("a quad");
        mesh.set_material(face, material).expect("face material");
        mesh
    }

    /// Evaluates the shared neutral frame off a bare document for channel checks.
    fn frame_of(document: &MeshDocument, camera: &Camera, width: u32, height: u32) -> Result<media_viewport::Render, Error> {
        let subject = evaluated_subject(document, None, None)?;
        neutral_frame(&subject, camera, width, height, None)
    }

    #[test]
    fn front_layer_owns_channels_and_pick_while_back_layer_stays_hidden() {
        let mut document = MeshDocument::new();
        let red_slot = document.add_material("red", "#ff0000").expect("red slot");
        let blue_slot = document.add_material("blue", "#0000ff").expect("blue slot");
        let red = document.add_definition("red", quad_mesh(false, red_slot)).expect("red definition");
        let blue = document.add_definition("blue", quad_mesh(false, blue_slot)).expect("blue definition");
        let near = document.add_object("near", red, Affine3::translate([0.0, 0.0, 100.0])).expect("near object");
        let _far = document.add_object("far", blue, Affine3::translate([0.0, 0.0, 0.0])).expect("far object");

        let camera = ortho_camera();
        let frame = frame_of(&document, &camera, 32, 32).expect("frame");
        let center = 16 * 32 + 16;
        assert_eq!(frame.object_ids[center], near.0, "center hits the near layer");
        assert_eq!(frame.materials[center], red_slot, "center reads the near material");
        assert!((399.0..=401.0).contains(&frame.depth_mm[center]), "near depth ~400: {}", frame.depth_mm[center]);
        let covered: usize = frame.object_ids.iter().filter(|id| **id != NO_OBJECT).count();
        assert_eq!(frame.covered, covered, "coverage counts exactly the non-empty pixels");

        let subject = evaluated_subject(&document, None, None).expect("subject");
        let image = frame.material(&subject, &Shade { ambient: 1.0, ..Shade::default() });
        let color = center * 4;
        assert!(image[color] > image[color + 2], "the material colour is the red front, not the blue back");

        let hit = pick_document(&document, &PickRequest { camera, width: 32, height: 32, x: 16, y: 16, pose: None, clip: None })
            .expect("center pick")
            .hit
            .expect("a center hit");
        assert_eq!(hit.object, near.0);
        assert_eq!(hit.name, "near");
        assert_eq!(hit.material, red_slot);
        assert!((399.0..=401.0).contains(&hit.depth_mm));

        let empty = pick_document(
            &document,
            &PickRequest { camera: ortho_camera(), width: 32, height: 32, x: 0, y: 0, pose: None, clip: None },
        )
        .expect("corner pick");
        assert!(empty.hit.is_none(), "an empty pixel has no hit");
    }

    #[test]
    fn swapping_submission_order_keeps_the_same_frontmost_frame() {
        let build = |near_first: bool| -> MeshDocument {
            let mut document = MeshDocument::new();
            let red_slot = document.add_material("red", "#ff0000").expect("red slot");
            let blue_slot = document.add_material("blue", "#0000ff").expect("blue slot");
            let red = document.add_definition("red", quad_mesh(false, red_slot)).expect("red definition");
            let blue = document.add_definition("blue", quad_mesh(false, blue_slot)).expect("blue definition");
            let near = Affine3::translate([0.0, 0.0, 100.0]);
            let far = Affine3::translate([0.0, 0.0, 0.0]);
            if near_first {
                document.add_object("near", red, near).expect("near object");
                document.add_object("far", blue, far).expect("far object");
            } else {
                document.add_object("far", blue, far).expect("far object");
                document.add_object("near", red, near).expect("near object");
            }
            document
        };
        let first = frame_of(&build(true), &ortho_camera(), 32, 32).expect("first frame");
        let second = frame_of(&build(false), &ortho_camera(), 32, 32).expect("second frame");
        let center = 16 * 32 + 16;
        assert_eq!(second.materials[center], first.materials[center], "depth decides the material, not submission order");
        assert!((second.depth_mm[center] - first.depth_mm[center]).abs() < 1e-4, "depth agrees");
        assert_eq!(second.covered, first.covered, "coverage agrees");
    }

    #[test]
    fn reversed_winding_is_culled_single_sided_kept_double_sided() {
        let mut document = MeshDocument::new();
        let slot = document.add_material("red", "#ff0000").expect("slot");
        let def = document.add_definition("sheet", quad_mesh(true, slot)).expect("definition");
        let object = document.add_object("sheet", def, Affine3::IDENTITY).expect("object");
        document.set_material_surface(slot, MaterialAlphaMode::Opaque, 0.5, false).expect("surface");

        let single = frame_of(&document, &ortho_camera(), 32, 32).expect("single-sided frame");
        let center = 16 * 32 + 16;
        assert_eq!(single.object_ids[center], NO_OBJECT, "single-sided reversed loop is culled");
        assert_eq!(single.covered, 0, "the culled sheet covers nothing");

        document.set_material_surface(slot, MaterialAlphaMode::Opaque, 0.5, true).expect("double sided");
        let double = frame_of(&document, &ortho_camera(), 32, 32).expect("double-sided frame");
        assert_eq!(double.object_ids[center], object.0, "double-sided reversed loop stays visible");
        assert!(double.covered > 0, "the double-sided sheet covers pixels");
    }

    #[test]
    fn mask_at_half_cutoff_discards_low_alpha_keeps_high_alpha() {
        let mut document = MeshDocument::new();
        let near_slot = document.add_material("near", "#ff0000").expect("near slot");
        let far_slot = document.add_material("far", "#0000ff").expect("far slot");
        let near_def = document.add_definition("near", quad_mesh(false, near_slot)).expect("near definition");
        let far_def = document.add_definition("far", quad_mesh(false, far_slot)).expect("far definition");
        let near = document.add_object("near", near_def, Affine3::translate([0.0, 0.0, 100.0])).expect("near object");
        let far = document.add_object("far", far_def, Affine3::translate([0.0, 0.0, 0.0])).expect("far object");
        document.set_material_surface(near_slot, MaterialAlphaMode::Mask, 0.5, false).expect("mask cutoff");

        let camera = ortho_camera();
        document.set_material_base_factor(near_slot, Some([1.0, 0.0, 0.0, 0.25])).expect("low alpha");
        let low = frame_of(&document, &camera, 32, 32).expect("low-alpha frame");
        let center = 16 * 32 + 16;
        assert_eq!(low.object_ids[center], far.0, "0.25 alpha is masked away");
        assert_eq!(low.materials[center], far_slot, "the far blue shows through");

        document.set_material_base_factor(near_slot, Some([1.0, 0.0, 0.0, 0.75])).expect("high alpha");
        let high = frame_of(&document, &camera, 32, 32).expect("high-alpha frame");
        assert_eq!(high.object_ids[center], near.0, "0.75 alpha survives the cutoff");
        assert_eq!(high.materials[center], near_slot);
    }

    #[test]
    fn blend_layer_composites_over_opaque_instead_of_keeping_only_nearest() {
        let mut document = MeshDocument::new();
        let near_slot = document.add_material("near", "#ff0000").expect("near slot");
        let far_slot = document.add_material("far", "#0000ff").expect("far slot");
        let near_def = document.add_definition("near", quad_mesh(false, near_slot)).expect("near definition");
        let far_def = document.add_definition("far", quad_mesh(false, far_slot)).expect("far definition");
        let near = document.add_object("near", near_def, Affine3::translate([0.0, 0.0, 100.0])).expect("near object");
        let _far = document.add_object("far", far_def, Affine3::translate([0.0, 0.0, 0.0])).expect("far object");
        document.set_material_surface(near_slot, MaterialAlphaMode::Blend, 0.5, false).expect("blend");
        document.set_material_base_factor(near_slot, Some([1.0, 0.0, 0.0, 0.5])).expect("red alpha");

        let camera = ortho_camera();
        let subject = evaluated_subject(&document, None, None).expect("subject");
        let frame = neutral_frame(&subject, &camera, 32, 32, None).expect("frame");
        let center = 16 * 32 + 16;
        assert_eq!(frame.object_ids[center], near.0, "the blend fragment owns the frontmost pick channel");

        let shade = Shade { ambient: 1.0, ..Shade::default() };
        let image = frame.material(&subject, &shade);
        let offset = center * 4;
        // Linear half-red over half-blue: [0.5, 0, 0.5] -> sRGB 188/0/188.
        assert_eq!(image[offset], 188, "R is half red over blue");
        assert_eq!(image[offset + 1], 0, "G stays zero");
        assert_eq!(image[offset + 2], 188, "B is half blue over red");
        assert_eq!(image[offset + 3], 255, "opaque output alpha");
    }

    #[test]
    fn layer_in_front_of_the_near_plane_is_clipped() {
        let mut document = MeshDocument::new();
        let slot = document.add_material("red", "#ff0000").expect("slot");
        let def = document.add_definition("sheet", quad_mesh(false, slot)).expect("definition");
        document.add_object("sheet", def, Affine3::translate([0.0, 0.0, 450.0])).expect("object");
        // Eye at 500, near 100: the sheet at z=450 sits 50 mm away, inside the near plane.
        let camera = Camera::orthographic([0.0, 0.0, 500.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 40.0)
            .expect("camera")
            .with_clip(100.0, 100_000.0)
            .expect("clip");
        let frame = frame_of(&document, &camera, 32, 32).expect("frame");
        assert_eq!(frame.covered, 0, "the near-plane layer is clipped");
        let pick = pick_document(
            &document,
            &PickRequest { camera, width: 32, height: 32, x: 16, y: 16, pose: None, clip: None },
        )
        .expect("center pick");
        assert!(pick.hit.is_none(), "the clipped layer cannot be picked");
    }

    #[test]
    fn coplanar_tie_keeps_the_first_submitted_surface() {
        let mut document = MeshDocument::new();
        let first_slot = document.add_material("first", "#ff0000").expect("first slot");
        let second_slot = document.add_material("second", "#0000ff").expect("second slot");
        let first_def = document.add_definition("first", quad_mesh(false, first_slot)).expect("first definition");
        let second_def = document.add_definition("second", quad_mesh(false, second_slot)).expect("second definition");
        let first = document.add_object("first", first_def, Affine3::translate([0.0, 0.0, 100.0])).expect("first object");
        let _second = document.add_object("second", second_def, Affine3::translate([0.0, 0.0, 100.0])).expect("second object");

        let frame = frame_of(&document, &ortho_camera(), 32, 32).expect("frame");
        let center = 16 * 32 + 16;
        assert_eq!(frame.object_ids[center], first.0, "strict equal depth keeps the first submitted");
        assert_eq!(frame.materials[center], first_slot);
    }

    #[test]
    fn default_options_keep_the_neutral_picture_and_coverage() {
        let mut document = MeshDocument::new();
        let slot = document.add_material("red", "#ff0000").expect("slot");
        let def = document.add_definition("sheet", quad_mesh(false, slot)).expect("definition");
        document.add_object("sheet", def, Affine3::translate([0.0, 0.0, 100.0])).expect("object");
        let camera = ortho_camera();
        let request = RenderRequest {
            camera,
            width: 32,
            height: 32,
            pose: None,
            clip: None,
            options: ReviewOptions { passes: vec![Pass::Material, Pass::ObjectId], ..ReviewOptions::default() },
        };
        let result = render_document(&document, &request).expect("render");
        let subject = evaluated_subject(&document, None, None).expect("subject");
        let frame = neutral_frame(&subject, &camera, 32, 32, None).expect("frame");
        assert_eq!(result.covered_pixels, frame.covered, "reported coverage matches the neutral frame");
        assert!(result.covered_pixels > 0, "the sheet is in frame");
        assert_eq!(result.passes.len(), 2, "one PNG per requested pass");
    }
}
