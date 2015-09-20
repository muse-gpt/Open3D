//! Browser WebAssembly export for Open3D.
//!
//! Pure export: this crate owns only the function signatures, the WAE value
//! conversion and the error text. Every command, revision rule and evaluation
//! path lives in the `open3d` facade over `open3d-types`; the production
//! dependency list is exactly `open3d` and `wae-wasm`, so this crate names no
//! `wasm-bindgen` type or attribute and cannot drift from the N-API surface by
//! choosing its own conversion.
//!
//! Units, axes, winding and identity rules are the frozen contract reported by
//! `contractSurface`; nothing here re-implements them.

#![deny(missing_docs)]

use std::collections::HashMap;

use open3d::{Error, contract as core, doc, review, rigid, skeletal_animation};
use wae_wasm::{Bytes, JsValue, Nullable, json_text_to_js, wasm_function, wasm_object};

fn failure(error: Error) -> String {
    core::failure(&error)
}

fn answer(result: Result<String, Error>) -> Result<JsValue, String> {
    let text = result.map_err(failure)?;
    json_text_to_js(&text).map_err(|error| error.to_string())
}

/// Library version shared with the desktop addon.
#[wasm_function(js_name = "version")]
pub fn version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

/// Build provenance of this WebAssembly module.
#[wasm_object]
struct BuildInfo {
    /// Crate version.
    pub version: String,
    /// Commit the module was compiled from (`unknown` outside a checkout).
    pub source_rev: String,
    /// Whether that tree had uncommitted changes.
    pub dirty: bool,
    /// Upstream geometry pin from the workspace manifest.
    pub geometry_rev: String,
    /// `debug` or `release`.
    pub profile: String,
}

/// Build provenance of this WebAssembly module.
#[wasm_function(js_name = "build")]
fn build_info() -> Result<BuildInfo, String> {
    Ok(BuildInfo {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        source_rev: env!("OPEN3D_SOURCE_REV").to_owned(),
        dirty: env!("OPEN3D_SOURCE_DIRTY") == "true",
        geometry_rev: env!("OPEN3D_GEOMETRY_REV").to_owned(),
        profile: if cfg!(debug_assertions) { "debug" } else { "release" }.to_owned(),
    })
}

#[wasm_object]
struct ContractUnits {
    name: String,
    per_metre: f64,
}

#[wasm_object]
struct ContractSpace {
    stored: String,
    pivot: String,
    world_derived: bool,
}

#[wasm_object]
struct ContractIdentity {
    objects: String,
    elements: String,
    reorder_stable: bool,
}

#[wasm_object]
struct ContractFormats {
    export: Vec<String>,
    planned: Vec<String>,
}

/// Browser projection of the frozen authoring contract.
#[wasm_object]
struct ContractSurface {
    /// Contract schema namespace.
    pub schema: String,
    /// Length unit and its metre scale.
    pub units: ContractUnits,
    /// World up axis.
    pub up: Vec<f32>,
    /// World forward axis.
    pub forward: Vec<f32>,
    /// World right axis.
    pub right: Vec<f32>,
    /// Handedness of the world basis.
    pub handedness: String,
    /// Local-space rules.
    pub space: ContractSpace,
    /// Stable identity rules.
    pub identity: ContractIdentity,
    /// Export format coverage.
    pub formats: ContractFormats,
}

impl From<core::ContractSurface> for ContractSurface {
    fn from(value: core::ContractSurface) -> Self {
        Self {
            schema: value.schema,
            units: ContractUnits { name: value.units.name, per_metre: value.units.per_metre },
            up: value.up.to_vec(),
            forward: value.forward.to_vec(),
            right: value.right.to_vec(),
            handedness: value.handedness,
            space: ContractSpace {
                stored: value.space.stored,
                pivot: value.space.pivot,
                world_derived: value.space.world_derived,
            },
            identity: ContractIdentity {
                objects: value.identity.objects,
                elements: value.identity.elements,
                reorder_stable: value.identity.reorder_stable,
            },
            formats: ContractFormats { export: value.formats.export, planned: value.formats.planned },
        }
    }
}

/// The frozen basis a host must agree with before sending authoring work.
#[wasm_function(js_name = "contractSurface")]
fn contract_surface() -> Result<ContractSurface, String> {
    Ok(core::contract_surface().into())
}

/// Canonical JSON text of a new, empty modelling document.
#[wasm_function(js_name = "docNew")]
pub fn doc_new() -> Result<String, String> {
    doc::new_document().map_err(failure)
}

/// Applies a batch of modelling commands atomically.
#[wasm_function(js_name = "docApply")]
pub fn doc_apply(document: String, commands: String, request: Option<String>) -> Result<JsValue, String> {
    let base = match request.as_deref() {
        Some(text) => doc::decode_base(text).map_err(failure)?,
        None => None,
    };
    answer(doc::apply(&document, &commands, base))
}

/// Reports what changed between two document revisions.
#[wasm_function(js_name = "docDiff")]
pub fn doc_diff(before: String, after: String) -> Result<JsValue, String> {
    answer(doc::diff(&before, &after))
}

/// Stamps restored content with a newer revision.
#[wasm_function(js_name = "docStamp")]
fn doc_stamp(document: String, request: Option<StampDto>) -> Result<String, String> {
    let revision = request.map(|request| request.revision).unwrap_or(0);
    doc::stamp_typed(&document, revision).map_err(failure)
}

/// Ids, names, counts, previews and world bounds of a document.
#[wasm_function(js_name = "docSummary")]
pub fn doc_summary(document: String) -> Result<JsValue, String> {
    answer(doc::summary(&document))
}

/// Measured topology and deformation health of a document.
#[wasm_function(js_name = "docDiagnose")]
pub fn doc_diagnose(document: String, request: Option<String>) -> Result<JsValue, String> {
    let text = request.unwrap_or_else(|| "{}".to_owned());
    answer(doc::diagnose(&document, &text))
}

/// Live vertices of one definition.
#[wasm_function(js_name = "docVertices")]
fn doc_vertices(document: String, request: VerticesRequestDto) -> Result<VerticesResultDto, String> {
    let result = doc::vertices_typed(&document, request.definition).map_err(failure)?;
    Ok(VerticesResultDto {
        definition: result.definition,
        vertices: result.vertices.into_iter().map(|vertex| VertexDto { id: vertex.id, position: vertex.position }).collect(),
    })
}

/// OBJ text of one definition or of the merged visible placements.
#[wasm_function(js_name = "docExportObj")]
fn doc_export_obj(document: String, request: Option<ExportObjRequestDto>) -> Result<String, String> {
    let request = request
        .map(|request| doc::ExportObjRequest {
            definition: request.definition,
            name: request.name,
            precision: request.precision,
            stage: request.stage,
        })
        .unwrap_or_default();
    doc::export_obj_typed(&document, &request).map_err(failure)
}

/// Renders the document into the requested PNG passes.
#[wasm_function(js_name = "docRender")]
fn doc_render(document: String, request: RenderRequestDto) -> Result<RenderResultDto, String> {
    let request = into_render_request(request)?;
    let result = review::render_typed(&document, &request).map_err(failure)?;
    Ok(render_result_dto(result))
}

/// Evaluates joints, morphs and deformed vertices at one instant.
#[wasm_function(js_name = "docEvaluate")]
pub fn doc_evaluate(document: String, request: Option<String>) -> Result<JsValue, String> {
    let text = request.unwrap_or_else(|| "{}".to_owned());
    answer(doc::evaluate(&document, &text))
}

/// Checks the document at rest and at one instant.
#[wasm_function(js_name = "docCheck")]
pub fn doc_check(document: String, request: Option<String>) -> Result<JsValue, String> {
    let text = request.unwrap_or_else(|| "{}".to_owned());
    answer(doc::check(&document, &text))
}

/// Picks the frontmost surface at one pixel.
#[wasm_function(js_name = "docPick")]
fn doc_pick(document: String, request: PickRequestDto) -> Result<PickResultDto, String> {
    let request = into_pick_request(request)?;
    let result = review::pick_typed(&document, &request).map_err(failure)?;
    Ok(pick_result_dto(result))
}

/// Writes the visible scene as one binary glTF.
#[wasm_function(js_name = "docExportGlb")]
pub fn doc_export_glb(document: String, request: Option<String>) -> Result<String, String> {
    let text = request.unwrap_or_else(|| "{}".to_owned());
    doc::export_glb(&document, &text).map_err(failure)
}

/// Poses a declared skeleton.
#[wasm_function(js_name = "skeletalAnimationPose")]
fn skeletal_animation_pose(request: PoseDto) -> Result<PoseResultDto, String> {
    let pose = pose_into_core(request);
    let result = skeletal_animation::pose_typed(&pose.skeleton, pose.clamp).map_err(failure)?;
    Ok(PoseResultDto {
        joints: result
            .joints
            .into_iter()
            .map(|joint| PosedJointDto { name: joint.name, head: joint.head, tail: joint.tail, length: joint.length })
            .collect(),
        clamped: result.clamped,
    })
}

/// Deforms local positions under a declared pose.
#[wasm_function(js_name = "skeletalAnimationDeform")]
fn skeletal_animation_deform(request: DeformRequestDto) -> Result<DeformResultDto, String> {
    let skeleton = skeleton_from(request.joints, request.rotations, request.translations);
    let clamp = request.clamp.unwrap_or(true);
    let node = request
        .node
        .map(|node| doc::Trs {
            translation: node.translation.unwrap_or([0.0; 3]),
            rotation: node.rotation.unwrap_or([0.0, 0.0, 0.0, 1.0]),
            scale: node.scale.unwrap_or([1.0; 3]),
            pivot: node.pivot.unwrap_or([0.0; 3]),
        })
        .unwrap_or_default();
    let influences: Vec<Vec<skeletal_animation::InfluenceDeclaration>> = request
        .influences
        .into_iter()
        .map(|links| {
            links
                .into_iter()
                .map(|link| skeletal_animation::InfluenceDeclaration { joint: link.joint, weight: link.weight })
                .collect()
        })
        .collect();
    let result = skeletal_animation::deform_typed(&skeleton, clamp, node, &request.positions, &influences).map_err(failure)?;
    Ok(DeformResultDto { positions: result.positions })
}

/// Solves a two-bone chain.
#[wasm_function(js_name = "skeletalAnimationInverseKinematics")]
fn skeletal_animation_inverse_kinematics(request: IkRequestDto) -> Result<IkSolutionDto, String> {
    let typed = skeletal_animation::InverseKinematicsRequest {
        head: request.head,
        joint: request.joint,
        end: request.end,
        target: request.target,
        pole: request.pole,
    };
    let solution = skeletal_animation::ik_typed(&typed).map_err(failure)?;
    Ok(IkSolutionDto { elbow: solution.elbow, effector: solution.effector, reached: solution.reached, residual: solution.residual })
}

/// Samples a keyed clip.
#[wasm_function(js_name = "skeletalAnimationSample")]
pub fn skeletal_animation_sample(request: String) -> Result<JsValue, String> {
    answer(skeletal_animation::sample(&request))
}

/// Transforms a batch of points and directions by one rigid frame.
#[wasm_function(js_name = "transformRigid")]
fn transform_rigid(request: TransformRigidRequestDto) -> Result<TransformRigidResultDto, String> {
    let typed = rigid::TransformRequest {
        frame: request.frame.into_core(),
        points: request.points.unwrap_or_default(),
        vectors: request.vectors.unwrap_or_default(),
    };
    let result = rigid::transform(&typed).map_err(failure)?;
    Ok(TransformRigidResultDto { points: result.points, vectors: result.vectors })
}

/// Composes an outer rigid frame with a batch of inner frames.
#[wasm_function(js_name = "composeRigid")]
fn compose_rigid(request: ComposeRigidRequestDto) -> Result<ComposeRigidResultDto, String> {
    let typed = rigid::ComposeRequest {
        outer: request.outer.into_core(),
        inners: request.inners.unwrap_or_default().into_iter().map(RigidFrameDto::into_core).collect(),
    };
    let result = rigid::compose(&typed).map_err(failure)?;
    Ok(ComposeRigidResultDto { frames: result.frames.into_iter().map(RigidFrameDto::from_core).collect() })
}

#[wasm_object]
struct StampDto {
    revision: u32,
}

#[wasm_object]
struct VerticesRequestDto {
    definition: u32,
}

#[wasm_object]
struct VertexDto {
    id: u32,
    position: [f32; 3],
}

#[wasm_object]
struct VerticesResultDto {
    definition: u32,
    vertices: Vec<VertexDto>,
}

#[wasm_object]
struct ExportObjRequestDto {
    definition: Option<u32>,
    name: Option<String>,
    precision: Option<usize>,
    stage: Option<String>,
}

#[wasm_object]
struct RigidFrameDto {
    translation: Option<[f32; 3]>,
    rotation: Option<[f32; 4]>,
}

impl RigidFrameDto {
    fn into_core(self) -> rigid::RigidFrame {
        rigid::RigidFrame {
            translation: self.translation.unwrap_or([0.0, 0.0, 0.0]),
            rotation: self.rotation.unwrap_or([0.0, 0.0, 0.0, 1.0]),
        }
    }

    fn from_core(value: rigid::RigidFrame) -> Self {
        Self { translation: Some(value.translation), rotation: Some(value.rotation) }
    }
}

#[wasm_object]
struct TransformRigidRequestDto {
    frame: RigidFrameDto,
    points: Option<Vec<[f32; 3]>>,
    vectors: Option<Vec<[f32; 3]>>,
}

#[wasm_object]
struct TransformRigidResultDto {
    points: Vec<[f32; 3]>,
    vectors: Vec<[f32; 3]>,
}

#[wasm_object]
struct ComposeRigidRequestDto {
    outer: RigidFrameDto,
    inners: Option<Vec<RigidFrameDto>>,
}

#[wasm_object]
struct ComposeRigidResultDto {
    frames: Vec<RigidFrameDto>,
}

#[wasm_object]
struct ProjectionDto {
    kind: String,
    vertical_size: Option<f32>,
    vertical_fov_degrees: Option<f32>,
}

#[wasm_object]
struct CameraDto {
    eye: [f32; 3],
    target: [f32; 3],
    up: Option<[f32; 3]>,
    projection: ProjectionDto,
    near: Option<f32>,
    far: Option<f32>,
}

#[wasm_object]
struct ShadeDto {
    background: Option<[u8; 3]>,
    clay: Option<[u8; 3]>,
    light: Option<[f32; 3]>,
    ambient: Option<f32>,
}

#[wasm_object]
struct BoneDto {
    head: [f32; 3],
    tail: [f32; 3],
}

#[wasm_object]
struct HingeDto {
    axis: [f32; 3],
    low: f32,
    high: f32,
}

#[wasm_object]
struct JointDto {
    name: String,
    parent: Option<String>,
    head: [f32; 3],
    tail: [f32; 3],
    up: [f32; 3],
    hinge: Option<HingeDto>,
}

#[wasm_object]
struct RotationDto {
    joint: String,
    axis: [f32; 3],
    degrees: f32,
}

#[wasm_object]
struct TranslationDto {
    joint: String,
    offset: [f32; 3],
}

#[wasm_object]
struct PoseDto {
    joints: Vec<JointDto>,
    rotations: Option<Vec<RotationDto>>,
    translations: Option<Vec<TranslationDto>>,
    clamp: Option<bool>,
}

#[wasm_object]
struct ClipDto {
    name: String,
    frame: f32,
}

#[wasm_object]
struct RenderRequestDto {
    camera: CameraDto,
    width: u32,
    height: u32,
    passes: Option<Vec<String>>,
    shade: Option<ShadeDto>,
    line: Option<[u8; 3]>,
    line_width: Option<f32>,
    bones: Option<Vec<BoneDto>>,
    bone: Option<[u8; 3]>,
    bone_width: Option<f32>,
    weight_joint: Option<u32>,
    depth_range: Option<[f32; 2]>,
    pose: Option<PoseDto>,
    clip: Option<ClipDto>,
}

#[wasm_object]
struct RenderResultDto {
    width: u32,
    height: u32,
    covered_pixels: usize,
    revision: u32,
    images: HashMap<String, Bytes>,
}

#[wasm_object]
struct PickRequestDto {
    camera: CameraDto,
    width: u32,
    height: u32,
    x: u32,
    y: u32,
    pose: Option<PoseDto>,
    clip: Option<ClipDto>,
}

#[wasm_object]
struct PickHitDto {
    object: u32,
    name: String,
    definition: u32,
    view_definition: Option<u32>,
    visible: bool,
    material: u16,
    depth_mm: f32,
    normal: [f32; 3],
    uv: Nullable<[f32; 2]>,
}

#[wasm_object]
struct PickResultDto {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    hit: Nullable<PickHitDto>,
}

impl CameraDto {
    fn into_core(self) -> Result<review::Camera, String> {
        let projection = review::projection(&self.projection.kind, self.projection.vertical_size, self.projection.vertical_fov_degrees)
            .map_err(failure)?;
        review::camera(self.eye, self.target, self.up, projection, self.near, self.far).map_err(failure)
    }
}

fn skeleton_from(
    joints: Vec<JointDto>,
    rotations: Option<Vec<RotationDto>>,
    translations: Option<Vec<TranslationDto>>,
) -> skeletal_animation::SkeletonDeclaration {
    skeletal_animation::SkeletonDeclaration {
        joints: joints
            .into_iter()
            .map(|joint| skeletal_animation::JointDeclaration {
                name: joint.name,
                parent: joint.parent,
                head: joint.head,
                tail: joint.tail,
                up: joint.up,
                hinge: joint
                    .hinge
                    .map(|hinge| skeletal_animation::HingeDeclaration { axis: hinge.axis, low: hinge.low, high: hinge.high }),
            })
            .collect(),
        rotations: rotations
            .unwrap_or_default()
            .into_iter()
            .map(|rotation| skeletal_animation::RotationDeclaration {
                joint: rotation.joint,
                axis: rotation.axis,
                degrees: rotation.degrees,
            })
            .collect(),
        translations: translations
            .unwrap_or_default()
            .into_iter()
            .map(|translation| skeletal_animation::TranslationDeclaration {
                joint: translation.joint,
                offset: translation.offset,
            })
            .collect(),
    }
}

fn pose_into_core(value: PoseDto) -> review::RenderPose {
    review::RenderPose {
        skeleton: skeleton_from(value.joints, value.rotations, value.translations),
        clamp: value.clamp.unwrap_or(true),
    }
}

#[wasm_object]
struct PosedJointDto {
    name: String,
    head: [f32; 3],
    tail: [f32; 3],
    length: f32,
}

#[wasm_object]
struct PoseResultDto {
    joints: Vec<PosedJointDto>,
    clamped: Vec<String>,
}

#[wasm_object]
struct InfluenceDto {
    joint: String,
    weight: f32,
}

#[wasm_object]
struct TrsDto {
    translation: Option<[f32; 3]>,
    rotation: Option<[f32; 4]>,
    scale: Option<[f32; 3]>,
    pivot: Option<[f32; 3]>,
}

#[wasm_object]
struct DeformRequestDto {
    joints: Vec<JointDto>,
    rotations: Option<Vec<RotationDto>>,
    translations: Option<Vec<TranslationDto>>,
    clamp: Option<bool>,
    node: Option<TrsDto>,
    positions: Vec<[f32; 3]>,
    influences: Vec<Vec<InfluenceDto>>,
}

#[wasm_object]
struct DeformResultDto {
    positions: Vec<[f32; 3]>,
}

#[wasm_object]
struct IkRequestDto {
    head: [f32; 3],
    joint: [f32; 3],
    end: [f32; 3],
    target: [f32; 3],
    pole: [f32; 3],
}

#[wasm_object]
struct IkSolutionDto {
    elbow: [f32; 3],
    effector: [f32; 3],
    reached: bool,
    residual: f32,
}

fn into_render_request(request: RenderRequestDto) -> Result<review::RenderRequest, String> {
    let camera = request.camera.into_core()?;
    let passes = review::passes_named(request.passes.as_deref()).map_err(failure)?;
    let mut options = review::ReviewOptions { passes, ..review::ReviewOptions::default() };
    if let Some(shade) = request.shade {
        let default = review::Shade::default();
        options.shade.background = shade.background.unwrap_or(default.background);
        options.shade.clay = shade.clay.unwrap_or(default.clay);
        options.shade.light = shade.light.unwrap_or(default.light);
        options.shade.ambient = shade.ambient.unwrap_or(default.ambient);
    }
    if let Some(line) = request.line {
        options.line = line;
    }
    if let Some(line_width) = request.line_width {
        options.line_width = line_width;
    }
    if let Some(bones) = request.bones {
        options.bones = bones.into_iter().map(|bone| review::Bone { head: bone.head, tail: bone.tail }).collect();
    }
    if let Some(bone) = request.bone {
        options.bone = bone;
    }
    if let Some(bone_width) = request.bone_width {
        options.bone_width = bone_width;
    }
    if let Some(weight_joint) = request.weight_joint {
        options.weight_joint = weight_joint;
    }
    if let Some(depth_range) = request.depth_range {
        options.depth_range = Some(depth_range);
    }
    Ok(review::RenderRequest {
        camera,
        width: request.width,
        height: request.height,
        pose: request.pose.map(pose_into_core),
        clip: request.clip.map(|clip| review::RenderClip { name: clip.name, frame: clip.frame }),
        options,
    })
}

fn into_pick_request(request: PickRequestDto) -> Result<review::PickRequest, String> {
    Ok(review::PickRequest {
        camera: request.camera.into_core()?,
        width: request.width,
        height: request.height,
        x: request.x,
        y: request.y,
        pose: request.pose.map(pose_into_core),
        clip: request.clip.map(|clip| review::RenderClip { name: clip.name, frame: clip.frame }),
    })
}

fn render_result_dto(result: review::RenderResult) -> RenderResultDto {
    let mut images = HashMap::with_capacity(result.passes.len());
    for pass in result.passes {
        images.insert(review::pass_name(pass.pass).to_owned(), Bytes(pass.png));
    }
    RenderResultDto {
        width: result.width,
        height: result.height,
        covered_pixels: result.covered_pixels,
        revision: result.revision,
        images,
    }
}

fn pick_result_dto(result: review::PickResult) -> PickResultDto {
    PickResultDto {
        x: result.x,
        y: result.y,
        width: result.width,
        height: result.height,
        hit: Nullable(result.hit.map(|hit| PickHitDto {
            object: hit.object,
            name: hit.name,
            definition: hit.definition,
            view_definition: hit.view_definition,
            visible: hit.visible,
            material: hit.material,
            depth_mm: hit.depth_mm,
            normal: hit.normal,
            uv: Nullable(hit.uv),
        })),
    }
}
