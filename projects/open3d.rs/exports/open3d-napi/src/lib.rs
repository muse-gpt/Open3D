//! Node-API surface for Open3D.
//!
//! Thin binding only: every unit, axis, winding and identity rule lives in the
//! neutral `open3d` facade over `open3d-types`, and this crate owns only the
//! function signatures, the WAE value conversion and the error text. The
//! production dependency list is exactly `open3d` and `wae-napi`; host spelling
//! (`sourceRev`, `perMetre`) is produced by the WAE object macros at this
//! boundary, never in the shared Rust layer.
//!
//! The contract this surface guarantees before any modelling verb exists:
//!
//! - **Units and axes.** One millimetre is one unit, Y is up, +Z points at the
//!   viewer, and the basis is right-handed. The same numbers in an exported OBJ
//!   and in the source project mean the same length.
//! - **Local space.** A project stores every object in its own local space with
//!   an explicit pivot; world positions are always derived, never stored.
//! - **Stable identity.** Objects and mesh elements carry ids that survive
//!   reordering, so an override, a modifier stack or an external diff can name
//!   the same element across saves.
//!
//! `contractSurface` reports that frozen shape so a host can refuse an asset it
//! would misread instead of silently guessing.

#![deny(missing_docs)]

use std::collections::HashMap;


use open3d::command::{
    AnimationCommand, AnimationResult, AudioCommand, AudioResult, Axis, BezierSpan, BoneSegment, Command as CoreCommand, CommandResult,
    FaceSelection, FieldBasis, FieldMask, GaussianField, Hinge, Influence, JointRecord, JointRole, ModelingCommand, ModelingResult,
    Modifier, Morph, ProfileRow, Symmetry, TextureUsage, VertexId, VertexMove as CoreVertexMove, VertexOffset, UvSample as CoreUvSample, WeightedVertex,
};
use open3d::{audio, deform_library, hair_engine, Error, change, check, clip, contract as core, doc, review, rigid, skeletal_animation};
use std::sync::Mutex;

use media_audio::output::{AudioPlayer, LoopRange, PlaybackState};
use wae_napi::{Bytes, Nullable, NullableField, Result, class, function, object, register_module};

/// Library version used by `@wae/open-3d`.
#[function]
fn version() -> Result<String> {
    Ok(env!("CARGO_PKG_VERSION").to_owned())
}

/// Build provenance of this binary.
#[object(deny_unknown_fields)]
struct BuildInfo {
    /// Crate version.
    version: String,
    /// Commit the addon was compiled from (`unknown` outside a checkout).
    source_rev: String,
    /// Whether that tree had uncommitted changes.
    dirty: bool,
    /// Upstream geometry pin from the workspace manifest.
    geometry_rev: String,
    /// `debug` or `release`.
    profile: String,
    /// Whether this binary carries the real D3D12 preview channel.
    gpu_d3d12: bool,
}

/// Build provenance of this binary: crate version and source revision.
#[function(js_name = "build")]
fn build() -> Result<BuildInfo> {
    Ok(BuildInfo {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        source_rev: env!("OPEN3D_SOURCE_REV").to_owned(),
        dirty: env!("OPEN3D_SOURCE_DIRTY") == "true",
        geometry_rev: env!("OPEN3D_GEOMETRY_REV").to_owned(),
        profile: if cfg!(debug_assertions) { "debug" } else { "release" }.to_owned(),
        gpu_d3d12: cfg!(feature = "gpu-d3d12"),
    })
}

#[object(deny_unknown_fields)]
struct ContractUnits {
    name: String,
    per_metre: f64,
}

#[object(deny_unknown_fields)]
struct ContractSpace {
    stored: String,
    pivot: String,
    world_derived: bool,
}

#[object(deny_unknown_fields)]
struct ContractIdentity {
    objects: String,
    elements: String,
    reorder_stable: bool,
}

#[object(deny_unknown_fields)]
struct ContractFormats {
    export: Vec<String>,
    planned: Vec<String>,
}

/// JavaScript projection of the frozen authoring contract.
#[object(deny_unknown_fields)]
struct ContractSurface {
    schema: String,
    units: ContractUnits,
    up: Vec<f32>,
    forward: Vec<f32>,
    right: Vec<f32>,
    handedness: String,
    space: ContractSpace,
    identity: ContractIdentity,
    formats: ContractFormats,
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

/// The frozen authoring contract a host must agree with before sending work.
#[function(js_name = "contractSurface")]
fn contract_surface() -> Result<ContractSurface> {
    Ok(core::contract_surface().into())
}

/// Canonical JSON text of a new, empty modelling document.
#[function(js_name = "docNew")]
fn doc_new() -> Result<String> {
    doc::new_document().map_err(native_error)
}

/// Optional request parameters for one command batch.
#[object(deny_unknown_fields)]
struct ApplyRequest {
    /// Revision the caller believes it is editing.
    base: Option<u32>,
}

/// Answer of one accepted command batch.
#[object]
struct ApplyAnswer {
    /// Canonical JSON text of the document after the batch.
    document: String,
    /// One answer per command, in command order.
    results: Vec<CommandResultDto>,
    /// Revision the new document was saved at.
    revision: u32,
    /// Everything the batch changed relative to the input document.
    changes: ChangeSetDto,
}

#[object(deny_unknown_fields)]
struct UvSampleDto {
    face: u32,
    corner: u32,
    uv: [f32; 2],
}

#[object(deny_unknown_fields)]
struct VertexMoveDto {
    vertex: u32,
    delta: [f32; 3],
}

#[object(deny_unknown_fields)]
struct ProfileRowDto {
    y: f32,
    rx: f32,
    rz: f32,
    zc: f32,
}

#[object(deny_unknown_fields)]
struct BezierSpanDto {
    points: [[f32; 3]; 4],
    weight: f32,
}

#[object(deny_unknown_fields)]
struct BoneSegmentDto {
    joint: u32,
    head: [f32; 3],
    tail: [f32; 3],
}

#[object(tag = "kind", deny_unknown_fields)]
enum FieldMaskDto {
    #[js_name = "all"]
    All,
    #[js_name = "ids"]
    Ids { ids: Vec<u32> },
    #[js_name = "bounds"]
    Bounds { min: Option<[f32; 3]>, max: Option<[f32; 3]> },
}

#[object(deny_unknown_fields)]
struct GaussianFieldDto {
    center: [f32; 3],
    sigma: [f32; 3],
    displacement: [f32; 3],
    mask: Option<FieldMaskDto>,
    basis: Option<String>,
    threshold: Option<f32>,
    symmetry: Option<String>,
}

#[object(tag = "kind", deny_unknown_fields)]
enum FaceSelectionDto {
    #[js_name = "ids"]
    Ids { ids: Vec<u32> },
    #[js_name = "group"]
    Group { name: String },
    #[js_name = "bounds"]
    Bounds { min: [f32; 3], max: [f32; 3] },
}

#[object(tag = "kind", deny_unknown_fields)]
enum ModifierDto {
    #[js_name = "bevel"]
    Bevel { edges: Vec<[u32; 2]>, width: f32, segments: Option<u32> },
    #[js_name = "mirror"]
    Mirror { axis: String, tolerance: Option<f32> },
    #[js_name = "subdivide"]
    Subdivide { levels: Option<u32> },
}

#[object(deny_unknown_fields)]
struct VertexOffsetDto {
    vertex: u32,
    offset: [f32; 3],
}

#[object(deny_unknown_fields)]
struct MorphDto {
    name: String,
    weight: Option<f32>,
    offsets: Option<Vec<VertexOffsetDto>>,
}

#[object(deny_unknown_fields)]
struct SkinInfluenceDto {
    joint: u32,
    weight: f32,
}

#[object(deny_unknown_fields)]
struct VertexWeightsDto {
    vertex: u32,
    influences: Option<Vec<SkinInfluenceDto>>,
}

#[object(deny_unknown_fields)]
struct JointRecordDto {
    name: String,
    parent: Option<String>,
    head: [f32; 3],
    tail: [f32; 3],
    up: [f32; 3],
    role: Option<String>,
    hinge: Option<HingeDto>,
}

#[object(deny_unknown_fields)]
struct ModelParamDto {
    name: String,
    number: Option<f32>,
    color: Option<String>,
}

#[object(deny_unknown_fields)]
struct ModelPortDto {
    name: String,
    point: [f32; 3],
    normal: Option<[f32; 3]>,
    up: Option<[f32; 3]>,
    rotation: Option<[f32; 4]>,
    capability: Option<String>,
    version: Option<u32>,
}

#[object(deny_unknown_fields)]
struct ModelRecordDto {
    key: String,
    path: String,
    definition_key: String,
    params: Vec<ModelParamDto>,
    ports: Vec<ModelPortDto>,
    objects: Vec<u32>,
    definitions: Vec<u32>,
    root: Option<TrsDto>,
    host: Option<String>,
    port: Option<String>,
    port_capability: Option<String>,
    port_version: Option<u32>,
    offset: Option<TrsDto>,
}

/// One resolved public port of a model instance.
#[object]
struct ModelGraphPortDto {
    name: String,
    point: [f32; 3],
    normal: Option<[f32; 3]>,
    up: Option<[f32; 3]>,
    rotation: Option<[f32; 4]>,
    capability: String,
    version: u32,
}

/// One model instance with derived world placement and resolved ports.
#[object]
struct ModelGraphEntryDto {
    key: String,
    path: String,
    definition_key: String,
    translation: [f32; 3],
    rotation: [f32; 4],
    host: Option<String>,
    port: Option<String>,
    port_capability: Option<String>,
    port_version: Option<u32>,
    ports: Vec<ModelGraphPortDto>,
}

/// One semantic body region with its frame and radius.
#[object(deny_unknown_fields)]
struct GarmentRegionDto {
    name: String,
    anchor: [f32; 3],
    axes_x: [f32; 3],
    axes_y: [f32; 3],
    axes_z: [f32; 3],
    radius_mm: f32,
}

/// One named body measurement in millimetres or a ratio.
#[object(deny_unknown_fields)]
struct GarmentMeasurementDto {
    name: String,
    value: f32,
}

/// One body mapped onto a shared family interface.
#[object(deny_unknown_fields)]
struct GarmentBodyDto {
    topology: String,
    revision: String,
    vertex_count: u32,
    regions: Vec<GarmentRegionDto>,
    measurements: Vec<GarmentMeasurementDto>,
}

/// One allowed measurement interval.
#[object(deny_unknown_fields)]
struct GarmentBoundDto {
    name: String,
    min: f32,
    max: f32,
}

/// One jointly forbidden measurement combination.
#[object(deny_unknown_fields)]
struct GarmentZoneDto {
    a: String,
    a_min: f32,
    a_max: f32,
    b: String,
    b_min: f32,
    b_max: f32,
    reason: String,
}

/// One family interface definition.
#[object(deny_unknown_fields)]
struct GarmentFamilyDto {
    id: String,
    interface_version: u32,
    regions: Vec<String>,
    measurement_bounds: Vec<GarmentBoundDto>,
    forbidden_measurements: Vec<GarmentZoneDto>,
}

/// Optional measurement scaling for one anchor offset.
#[object(deny_unknown_fields)]
struct GarmentScaleDto {
    measurement: String,
    baseline: f32,
    axis: u8,
}

/// One garment anchor rule.
#[object(deny_unknown_fields)]
struct GarmentAnchorDto {
    name: String,
    region: String,
    offset_mm: [f32; 3],
    scale_by: Option<GarmentScaleDto>,
}

/// One garment fit region with ease and thickness.
#[object(deny_unknown_fields)]
struct GarmentFitRegionDto {
    region: String,
    ease_mm: f32,
    thickness_mm: f32,
    inner_min_mm: Option<f32>,
    inner_max_mm: Option<f32>,
    order: u32,
}

/// One garment pattern shared by bodies of a family.
#[object(deny_unknown_fields)]
struct GarmentPatternDto {
    id: String,
    revision: String,
    interface_version: u32,
    anchors: Vec<GarmentAnchorDto>,
    fit_regions: Vec<GarmentFitRegionDto>,
    occupies: Vec<String>,
}

/// Fit request over one family, body and pattern.
#[object(deny_unknown_fields)]
struct GarmentFitRequestDto {
    family: GarmentFamilyDto,
    body: GarmentBodyDto,
    pattern: GarmentPatternDto,
}

/// One vertex binding in a shared garment mesh source.
#[object(deny_unknown_fields)]
struct GarmentMeshVertexDto {
    anchor: Option<String>,
    region: Option<String>,
    local: [f32; 3],
    order: Option<u32>,
    inner: bool,
}

/// One shared garment mesh source.
#[object(deny_unknown_fields)]
struct GarmentMeshSourceDto {
    id: String,
    revision: String,
    interface_version: u32,
    vertices: Vec<GarmentMeshVertexDto>,
    triangles: Vec<[u32; 3]>,
}

/// One geometry fit request carrying a shared garment mesh.
#[object(deny_unknown_fields)]
struct GarmentMeshFitRequestDto {
    family: GarmentFamilyDto,
    body: GarmentBodyDto,
    pattern: GarmentPatternDto,
    source: GarmentMeshSourceDto,
}

/// One derived garment mesh with actual world-space vertices.
#[object]
struct GarmentFittedMeshDto {
    pattern: String,
    pattern_revision: String,
    topology: String,
    body_revision: String,
    vertices: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,
}

/// One garment skin bone with bind and pose world frames.
#[object(deny_unknown_fields)]
struct GarmentSkinBoneDto {
    name: String,
    bind_origin: [f32; 3],
    bind_axes: [[f32; 3]; 3],
    pose_origin: [f32; 3],
    pose_axes: [[f32; 3]; 3],
}

/// One garment vertex bone weight.
#[object(deny_unknown_fields)]
struct GarmentSkinWeightDto {
    bone: String,
    weight: f32,
}

/// Independent garment skin weights.
#[object(deny_unknown_fields)]
struct GarmentSkinDto {
    bones: Vec<GarmentSkinBoneDto>,
    weights: Vec<Vec<GarmentSkinWeightDto>>,
}

/// Garment skinning request over a fitted garment and its own weights.
#[object(deny_unknown_fields)]
struct GarmentSkinRequestDto {
    fitted: GarmentFittedMeshDto,
    skin: GarmentSkinDto,
}

/// Skinned garment geometry readback.
#[object]
struct SkinnedGarmentMeshDto {
    pattern: String,
    pattern_revision: String,
    topology: String,
    body_revision: String,
    vertices: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,
    weight_sums: Vec<f32>,
}

/// One calibrated face control patch in host spelling.
#[object(deny_unknown_fields)]
struct FaceControlPatchDto {
    eye_spacing: Option<f64>,
    eye_size: Option<f64>,
    eye_corner_tilt: Option<f64>,
    mouth_width: Option<f64>,
    mouth_neutral_lift: Option<f64>,
    mouth_corner: Option<f64>,
    iris_color: Option<String>,
}

/// One face control validation request carrying an optional current identity.
#[object(deny_unknown_fields)]
struct FaceControlValidateRequestDto {
    patch: FaceControlPatchDto,
    current: Option<FaceControlPatchDto>,
}

/// One refit request carrying the previously fitted garment.
#[object(deny_unknown_fields)]
struct GarmentRefitRequestDto {
    family: GarmentFamilyDto,
    body: GarmentBodyDto,
    pattern: GarmentPatternDto,
    previous: GarmentFittedDto,
}

/// One derived fitted anchor.
#[object]
struct GarmentFittedAnchorDto {
    name: String,
    point: [f32; 3],
    axes_x: [f32; 3],
    axes_y: [f32; 3],
    axes_z: [f32; 3],
    region: String,
}

/// One derived fitted envelope.
#[object]
struct GarmentFittedRegionDto {
    region: String,
    order: u32,
    inner_mm: f32,
    outer_mm: f32,
}

/// Derived fit of one pattern on one body.
#[object]
struct GarmentFittedDto {
    pattern: String,
    pattern_revision: String,
    topology: String,
    body_revision: String,
    anchors: Vec<GarmentFittedAnchorDto>,
    regions: Vec<GarmentFittedRegionDto>,
}

/// One rigid fastener pinned to a fitted anchor.
#[object(deny_unknown_fields)]
struct GarmentFastenerDto {
    name: String,
    anchor: String,
    local_mm: [f32; 3],
}

/// One region thickness/ease constraint.
#[object(deny_unknown_fields)]
struct GarmentRegionConstraintDto {
    region: String,
    order: Option<u32>,
    min_thickness_mm: Option<f32>,
    max_thickness_mm: Option<f32>,
    min_ease_mm: Option<f32>,
    max_ease_mm: Option<f32>,
}

/// One forbidden joint projection guard.
#[object(deny_unknown_fields)]
struct GarmentProjectionGuardDto {
    joint_region: String,
    forbidden_anchors: Vec<String>,
    radius_mm: f32,
    reason: String,
}

/// Extra garment fitting rules over a fitted result.
#[object(deny_unknown_fields)]
struct GarmentRulesDto {
    fasteners: Vec<GarmentFastenerDto>,
    constraints: Vec<GarmentRegionConstraintDto>,
    projection_guards: Vec<GarmentProjectionGuardDto>,
}

/// One garment rules evaluation request.
#[object(deny_unknown_fields)]
struct GarmentRulesRequestDto {
    family: GarmentFamilyDto,
    body: GarmentBodyDto,
    pattern: GarmentPatternDto,
    fitted: GarmentFittedDto,
    rules: GarmentRulesDto,
}

/// One placed rigid fastener.
#[object]
struct GarmentFastenerPlacementDto {
    name: String,
    anchor: String,
    point: [f32; 3],
    axes_x: [f32; 3],
    axes_y: [f32; 3],
    axes_z: [f32; 3],
}

/// One readback of a region layer constraint.
#[object]
struct GarmentConstraintReadingDto {
    region: String,
    order: u32,
    ease_mm: f32,
    thickness_mm: f32,
}

/// Result of evaluating garment rules.
#[object]
struct GarmentRulesResultDto {
    fasteners: Vec<GarmentFastenerPlacementDto>,
    readings: Vec<GarmentConstraintReadingDto>,
}

/// Triangle surface mesh for garment/body collision checks.
#[object(deny_unknown_fields)]
struct GarmentSurfaceMeshDto {
    positions: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,
}

/// One intersecting triangle pair between two surfaces.
#[object]
struct GarmentTriangleIntersectionDto {
    a_triangle: u32,
    b_triangle: u32,
    segment: Option<[[f32; 3]; 2]>,
}

/// Combined point-containment and surface-crossing penetration report.
#[object]
struct GarmentPenetrationReportDto {
    body_vertices_inside: Vec<u32>,
    surface_intersections: Vec<GarmentTriangleIntersectionDto>,
    penetrated: bool,
}

/// Scalp control mesh for hair root rebinding.
#[object(deny_unknown_fields)]
struct HairScalpDto {
    positions: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,
}

/// One persistent hair root and guide.
#[object(deny_unknown_fields)]
struct HairStrandRootDto {
    name: String,
    face: u32,
    triangle: [u32; 3],
    barycentric: [f32; 3],
    guide: [[f32; 3]; 3],
    steps: u32,
    lock_length_mm: Option<f32>,
    layer_offset_mm: f32,
    width_axis: [f32; 3],
    widths: [f32; 2],
    twist_degrees: f32,
    splits: u32,
    split_spread_mm: f32,
    region: String,
    overlap_order: i32,
}

/// Hair engine evaluation request.
#[object(deny_unknown_fields)]
struct HairEngineRequestDto {
    scalp: HairScalpDto,
    roots: Vec<HairStrandRootDto>,
}

/// Two-bone motion proxy.
#[object]
struct HairMotionProxyDto {
    root: [f32; 3],
    mid: [f32; 3],
    tip: [f32; 3],
}

/// One child ribbon mesh and centerline.
#[object]
struct HairRibbonMeshDto {
    child_index: u32,
    points: Vec<[f32; 3]>,
    vertices: Vec<[f32; 3]>,
    faces: Vec<[u32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    flow: Vec<[f32; 3]>,
    arc_length_mm: f32,
    proxy: HairMotionProxyDto,
}

/// One evaluated hair strand.
#[object]
struct HairStrandSampleDto {
    name: String,
    region: String,
    face: u32,
    triangle: [u32; 3],
    barycentric: [f32; 3],
    points: Vec<[f32; 3]>,
    arc_length_mm: f32,
    proxy: HairMotionProxyDto,
    children: Vec<HairRibbonMeshDto>,
}

/// Hair engine evaluation result.
#[object]
struct HairEngineResultDto {
    strands: Vec<HairStrandSampleDto>,
    render_order: Vec<u32>,
}

/// One channel value entry.
#[object(deny_unknown_fields)]
struct ExpressionValueDto {
    channel: String,
    value: f32,
}

/// One emotion policy entry for one channel.
#[object(deny_unknown_fields)]
struct ExpressionPolicyDto {
    channel: String,
    policy: String,
    weight: Option<f32>,
}

/// One emotion layer over automatic expression sources.
#[object(deny_unknown_fields)]
struct ExpressionEmotionDto {
    policies: Vec<ExpressionPolicyDto>,
    contribution: Vec<ExpressionValueDto>,
}

/// One calibrated channel definition.
#[object(deny_unknown_fields)]
struct ExpressionCalibrationChannelDto {
    channel: String,
    neutral: f32,
    endpoint: f32,
    min: f32,
    max: f32,
}

/// One forbidden joint channel combination.
#[object(deny_unknown_fields)]
struct ExpressionForbiddenDto {
    a: String,
    a_min: f32,
    a_max: f32,
    b: String,
    b_min: f32,
    b_max: f32,
    reason: String,
}

/// Calibration state of one face.
#[object(deny_unknown_fields)]
struct ExpressionCalibrationDto {
    channels: Vec<ExpressionCalibrationChannelDto>,
    forbidden: Vec<ExpressionForbiddenDto>,
}

/// One expression resolution request.
#[object(deny_unknown_fields)]
struct ExpressionResolveRequestDto {
    manual: Vec<ExpressionValueDto>,
    auto: Vec<ExpressionValueDto>,
    emotions: Vec<ExpressionEmotionDto>,
    calibration: ExpressionCalibrationDto,
}

/// One resolved channel answer.
#[object]
struct ResolvedExpressionDto {
    channel: String,
    value: f32,
    source: String,
}

/// One capability id and version.
#[object(deny_unknown_fields)]
struct WardrobeCapabilityDto {
    id: String,
    version: u32,
}

/// One layer fit declaration.
#[object(deny_unknown_fields)]
struct WardrobeFitDto {
    region: String,
    order: u32,
    inner_gap_mm: f32,
    thickness_mm: f32,
    inner_min_mm: Option<f32>,
    inner_max_mm: Option<f32>,
}

/// One name/value pair used by maps that must cross the boundary as arrays.
#[object(deny_unknown_fields)]
struct WardrobeEntryDto {
    name: String,
    value: String,
}

/// One numeric map entry.
#[object(deny_unknown_fields)]
struct WardrobeNumberEntryDto {
    name: String,
    value: f32,
}

/// One evidence record.
#[object(deny_unknown_fields)]
struct WardrobeEvidenceDto {
    items: Vec<String>,
    revisions: Vec<WardrobeEntryDto>,
    actions: Vec<String>,
    regions: Vec<String>,
}

/// One interaction rule needing combined evidence.
#[object(deny_unknown_fields)]
struct WardrobeInteractionDto {
    a: String,
    b: String,
    regions: Vec<String>,
    actions: Vec<String>,
}

/// One garment declaration.
#[object(deny_unknown_fields)]
struct WardrobeGarmentDto {
    id: String,
    revision: String,
    requires: Vec<WardrobeCapabilityDto>,
    provides: Vec<WardrobeCapabilityDto>,
    occupies: Vec<String>,
    blocks: Vec<String>,
    needs_free: Vec<String>,
    covers: Vec<String>,
    part: Option<String>,
    variant_of: Option<String>,
    variant_requires: Vec<String>,
    alternatives: Vec<String>,
    fit: Option<WardrobeFitDto>,
}

/// One wardrobe catalog.
#[object(deny_unknown_fields)]
struct WardrobeCatalogDto {
    body_capabilities: Vec<WardrobeCapabilityDto>,
    body_radius_mm: Vec<WardrobeNumberEntryDto>,
    garments: Vec<WardrobeGarmentDto>,
    evidence: Vec<WardrobeEvidenceDto>,
    interactions: Vec<WardrobeInteractionDto>,
}

/// One outfit selection.
#[object(deny_unknown_fields)]
struct WardrobeOutfitDto {
    worn: Vec<String>,
    variants: Vec<WardrobeEntryDto>,
    locked: Vec<String>,
}

/// One structured wardrobe diagnostic.
#[object]
struct WardrobeDiagnosticDto {
    status: String,
    code: String,
    items: Vec<String>,
    region: Option<String>,
    capability: Option<String>,
    version: Option<u32>,
    actions: Vec<String>,
    range_min: Option<f32>,
    range_max: Option<f32>,
    actual_mm: Option<f32>,
    alternatives: Vec<String>,
    locked_by: Vec<String>,
    message: String,
}

/// One evaluated outfit report.
#[object]
struct WardrobeReportDto {
    status: String,
    active: Vec<String>,
    diagnostics: Vec<WardrobeDiagnosticDto>,
    envelopes_mm: Vec<WardrobeNumberEntryDto>,
    hidden_regions: Vec<String>,
    covered_regions: Vec<String>,
}

/// One outfit evaluation request.
#[object(deny_unknown_fields)]
struct WardrobeEvaluateRequestDto {
    outfit: WardrobeOutfitDto,
    catalog: WardrobeCatalogDto,
}

/// One outfit mutation plan.
#[object(deny_unknown_fields)]
struct WardrobeChangeDto {
    wear: Vec<String>,
    unwear: Vec<String>,
    variants: Vec<WardrobeEntryDto>,
    clear_variants: Vec<String>,
    lock: Vec<String>,
    unlock: Vec<String>,
}

/// One atomic outfit change request.
#[object(deny_unknown_fields)]
struct WardrobeApplyRequestDto {
    current: WardrobeOutfitDto,
    catalog: WardrobeCatalogDto,
    change: WardrobeChangeDto,
}

/// One atomic outfit change answer.
#[object]
struct WardrobeCommitDto {
    accepted: bool,
    status: String,
    undo_steps: u32,
    diagnostics: Vec<WardrobeDiagnosticDto>,
    outfit: WardrobeOutfitDto,
    report: WardrobeReportDto,
}

/// One main skeleton joint of a local chain state.
#[object(deny_unknown_fields)]
struct LocalChainMainJointDto {
    name: String,
    parent: Option<String>,
    head: [f32; 3],
    tail: [f32; 3],
    up: [f32; 3],
}

/// One local bone in an attachment chain declaration.
#[object(deny_unknown_fields)]
struct LocalChainJointDto {
    name: String,
    parent: Option<String>,
    head: [f32; 3],
    tail: [f32; 3],
    up: [f32; 3],
}

/// One attachment chain declaration.
#[object(deny_unknown_fields)]
struct LocalChainDto {
    owner: String,
    capability: String,
    version: u32,
    parent_joint: String,
    joints: Vec<LocalChainJointDto>,
}

/// One key of a local action track.
#[object(deny_unknown_fields)]
struct LocalChainKeyDto {
    frame: u32,
    degrees: f32,
}

/// One stored action track on an attachment local joint.
#[object(deny_unknown_fields)]
struct LocalChainTrackDto {
    owner: String,
    capability: String,
    version: u32,
    joint: String,
    keys: Vec<LocalChainKeyDto>,
}

/// Serializable local chain state shared by both bindings.
#[object(deny_unknown_fields)]
struct LocalChainStateDto {
    main_joints: Vec<LocalChainMainJointDto>,
    attached: Vec<LocalChainDto>,
    tracks: Vec<LocalChainTrackDto>,
}

/// One operation applied to a local chain state.
#[object(tag = "kind", deny_unknown_fields)]
enum LocalChainOperationDto {
    Attach { chain: LocalChainDto },
    Detach { owner: String },
    UpsertTrack { track: LocalChainTrackDto },
}

/// One local chain state request with an operation.
#[object(deny_unknown_fields)]
struct LocalChainApplyRequestDto {
    state: LocalChainStateDto,
    operation: LocalChainOperationDto,
}

/// One state change and its resolved track activation.
#[object]
struct LocalChainApplyDto {
    state: LocalChainStateDto,
    changed: bool,
    removed_joints: Vec<String>,
    active_tracks: Vec<String>,
    dormant_tracks: Vec<String>,
}

/// One resolved joint in the local chain skeleton.
#[object]
struct LocalChainResolvedJointDto {
    index: u32,
    name: String,
    local_name: String,
    owner: Option<String>,
    parent: Option<String>,
    head: [f32; 3],
    tail: [f32; 3],
    up: [f32; 3],
}

/// Resolved main and local joints with active and dormant tracks.
#[object]
struct LocalChainResolvedDto {
    main_count: u32,
    joints: Vec<LocalChainResolvedJointDto>,
    active_tracks: Vec<String>,
    dormant_tracks: Vec<String>,
}

/// One explicit wardrobe target declaration with the field it came from.
#[object(deny_unknown_fields)]
struct WardrobeTargetDeclarationDto {
    source: String,
    value: String,
}

/// One project-bound wardrobe plan request.
///
/// `target` is the primary declaration; `path` and `declarations` carry every
/// other explicit target the caller sent, so conflicting declarations are
/// refused natively instead of being resolved by precedence.
#[object(deny_unknown_fields)]
struct WardrobeProjectRequestDto {
    target: String,
    path: Option<String>,
    declarations: Option<Vec<WardrobeTargetDeclarationDto>>,
    catalog: WardrobeCatalogDto,
    change: WardrobeChangeDto,
}

/// One reserved outfit parameter entry to write on a model record.
#[object]
struct WardrobeProjectParamDto {
    name: String,
    number: Option<f32>,
    color: Option<String>,
}

/// One visible/hidden placement change produced by an outfit commit.
#[object]
struct WardrobeProjectVisibilityDto {
    object: u32,
    visible: bool,
}

/// One preview-only cleanup hint for stray outfit parameters on a non-root record.
#[object]
struct WardrobeMigrationDto {
    record: String,
    params: Vec<String>,
}

/// One project-bound wardrobe plan answer.
#[object]
struct WardrobeProjectPlanDto {
    target: String,
    accepted: bool,
    status: String,
    changed: bool,
    outcome: String,
    candidates: Vec<String>,
    diagnostics: Vec<WardrobeDiagnosticDto>,
    previous: WardrobeOutfitDto,
    outfit: WardrobeOutfitDto,
    report: WardrobeReportDto,
    params: Vec<WardrobeProjectParamDto>,
    visibility: Vec<WardrobeProjectVisibilityDto>,
    migrations: Vec<WardrobeMigrationDto>,
}

/// Partial material style update from JavaScript.
#[object(deny_unknown_fields)]
struct MaterialStylePatchDto {
    class: Option<String>,
    bands: Option<Vec<f32>>,
    band_gains: Option<Vec<f32>>,
    shadow_tint: Option<[f32; 3]>,
    rim_color: Option<[f32; 3]>,
    rim_strength: Option<f32>,
    rim_power: Option<f32>,
    specular_color: Option<[f32; 3]>,
    specular_strength: Option<f32>,
    specular_power: Option<f32>,
    emission: Option<[f32; 3]>,
    emission_strength: Option<f32>,
    backlight: Option<f32>,
    backlight_color: Option<[f32; 3]>,
    transparency_cutoff: Option<f32>,
    mask_floor: Option<f32>,
    double_sided: Option<bool>,
    face_shadow: Option<f32>,
    face_softness: Option<f32>,
    face_protect: Option<f32>,
    bang_strength: Option<f32>,
    hair_aniso: Option<f32>,
    hair_secondary: Option<f32>,
    hair_offset: Option<f32>,
    hair_root: Option<f32>,
    hair_tip: Option<f32>,
    hair_transmission: Option<f32>,
    eye_secondary: Option<bool>,
    physical_specular: Option<bool>,
    narrow_roughness: Option<f32>,
    narrow_weight: Option<f32>,
    wetness: Option<f32>,
    surface: Option<String>,
}

/// Partial outline update from JavaScript.
#[object(deny_unknown_fields)]
struct OutlinePatchDto {
    enabled: Option<bool>,
    color: Option<[u8; 3]>,
    width: Option<f32>,
    distance_scale: Option<f32>,
    reference_distance: Option<f32>,
    seams: Option<String>,
    min_depth: Option<f32>,
    max_depth: Option<f32>,
    show_silhouette: Option<bool>,
    show_object: Option<bool>,
    show_material: Option<bool>,
    show_group: Option<bool>,
    show_occluder: Option<bool>,
    aa: Option<bool>,
}

/// One face corner reference from JavaScript.
#[object(deny_unknown_fields)]
struct CornerRefDto {
    face: u32,
    corner: u32,
}

/// One absolute corner normal from JavaScript.
#[object(deny_unknown_fields)]
struct CornerNormalDto {
    face: u32,
    corner: u32,
    normal: [f32; 3],
}

/// One absolute vertex normal from JavaScript.
#[object(deny_unknown_fields)]
struct VertexNormalDto {
    vertex: u32,
    normal: [f32; 3],
}

/// One material style projection.
#[object]
struct MaterialStyleDto {
    class: String,
    bands: Vec<f32>,
    band_gains: Vec<f32>,
    shadow_tint: [f32; 3],
    rim_color: [f32; 3],
    rim_strength: f32,
    rim_power: f32,
    specular_color: [f32; 3],
    specular_strength: f32,
    specular_power: f32,
    emission: [f32; 3],
    emission_strength: f32,
    backlight: f32,
    backlight_color: [f32; 3],
    transparency_cutoff: f32,
    mask_floor: f32,
    double_sided: bool,
    face_shadow: f32,
    face_softness: f32,
    face_protect: f32,
    bang_strength: f32,
    hair_aniso: f32,
    hair_secondary: f32,
    hair_offset: f32,
    hair_root: f32,
    hair_tip: f32,
    hair_transmission: f32,
    eye_secondary: bool,
    physical_specular: bool,
    narrow_roughness: f32,
    narrow_weight: f32,
    wetness: f32,
    surface: Option<String>,
}

/// One texture binding projection.
#[object]
struct TextureBindingDto {
    texture: u16,
    wrap_u: String,
    wrap_v: String,
    filter: String,
    channel: Option<String>,
}

/// One outline style projection.
#[object]
struct OutlineStyleDto {
    enabled: bool,
    color: [u8; 3],
    width: f32,
    distance_scale: f32,
    reference_distance: f32,
    seams: String,
    show_silhouette: bool,
    show_object: bool,
    show_material: bool,
    show_group: bool,
    show_occluder: bool,
    aa: bool,
    min_depth: Option<f32>,
    max_depth: Option<f32>,
}

/// One custom normal validation report.
#[object]
struct NormalsReportDto {
    definition: Option<u32>,
    corners: usize,
    vertices: usize,
    flipped: usize,
    invalid: usize,
    unreferenced: usize,
    mean_alignment: f32,
}

/// One authoring command in JavaScript spelling, converted to the typed core enum.
#[object(tag = "kind", deny_unknown_fields)]
enum CommandDto {
    AddBoxy { name: String, size: [f32; 3] },
    AddMesh { name: String, positions: Vec<[f32; 3]>, faces: Vec<Vec<u32>> },
    Loft {
        name: String,
        sections: Vec<Vec<[f32; 3]>>,
        closed_profile: Option<bool>,
        cap_ends: Option<bool>,
    },
    Sweep {
        name: String,
        path: Vec<[f32; 3]>,
        profile: Vec<[f32; 2]>,
        up: Option<[f32; 3]>,
        scales: Option<Vec<f32>>,
        twist: Option<Vec<f32>>,
        cap_ends: Option<bool>,
    },
    AddTube {
        name: String,
        points: Vec<[f32; 3]>,
        radii: Vec<f32>,
        sides: Option<u32>,
        aspect: Option<f32>,
        up: Option<[f32; 3]>,
        cap_start: Option<bool>,
        cap_end: Option<bool>,
    },
    AddProfileGrid {
        name: String,
        profile: Vec<ProfileRowDto>,
        rows: Option<u32>,
        angles: Vec<f32>,
        closed_u: Option<bool>,
        caps: Option<bool>,
        cap_offset: Option<f32>,
        orient: Option<bool>,
    },
    AddEllipsoid {
        name: String,
        center: [f32; 3],
        radii: [f32; 3],
        rows: Option<u32>,
        columns: Option<u32>,
    },
    AddHairCard {
        name: String,
        definition: u32,
        face: u32,
        triangle: [u32; 3],
        barycentric: [f32; 3],
        guide: [[f32; 3]; 3],
        width_axis: [f32; 3],
        widths: [f32; 2],
        twist_degrees: f32,
        steps: u32,
    },
    AddStrand {
        name: String,
        p0: [f32; 3],
        p1: [f32; 3],
        p2: [f32; 3],
        p3: [f32; 3],
        steps: u32,
        width: f32,
        thickness: f32,
        taper_start: Option<f32>,
        taper_end: Option<f32>,
        up: Option<[f32; 3]>,
    },
    AddBezierTube {
        name: String,
        p0: [f32; 3],
        p1: [f32; 3],
        p2: [f32; 3],
        p3: [f32; 3],
        steps: u32,
        radii: Vec<f32>,
        sides: Option<u32>,
        aspect: Option<f32>,
        up: Option<[f32; 3]>,
        cap_start: Option<bool>,
        cap_end: Option<bool>,
    },
    AddRuledPatch {
        name: String,
        leading: Vec<BezierSpanDto>,
        trailing: Vec<BezierSpanDto>,
        rows: u32,
        columns: u32,
        billow: Option<[f32; 3]>,
        ramp: Option<f32>,
        flip: Option<bool>,
    },
    AddEllipsoidPatch {
        name: String,
        center: [f32; 3],
        radii: [f32; 3],
        cone_angle: f32,
        rings: u32,
        segments: u32,
    },
    AddEllipsoidShell {
        name: String,
        center: [f32; 3],
        outer: [f32; 3],
        inner: [f32; 3],
        theta_min: f32,
        theta_max: f32,
        columns: u32,
        rows: u32,
        edge_height: f32,
        edge_slope: f32,
        edge_power: f32,
        top_elevation: f32,
    },
    Bridge { definition: u32, a: Vec<u32>, b: Vec<u32> },
    MarkSeams { definition: u32, edges: Option<Vec<[u32; 2]>>, edges_of: Option<FaceSelectionDto> },
    Unwrap { definition: u32, padding: Option<f32>, resolution: Option<u32> },
    SetUvs { definition: u32, samples: Vec<UvSampleDto> },
    ClearUvs { definition: u32 },
    SetWeights { definition: u32, weights: Vec<VertexWeightsDto> },
    ClearWeights { definition: u32 },
    PaintWeights { definition: u32, joint: u32, point: [f32; 3], radius: f32, weight: f32 },
    MorphAdd { definition: u32, morph: MorphDto },
    MorphWeight { definition: u32, name: String, weight: f32 },
    MorphRemove { definition: u32, name: String },
    ModifierAdd { definition: u32, modifier: ModifierDto },
    ModifierUpdate { definition: u32, index: usize, modifier: ModifierDto },
    ModifierRemove { definition: u32, index: usize },
    ModifierReorder { definition: u32, from: usize, to: usize },
    ModifierApply { definition: u32, index: usize },
    Place { name: String, definition: u32, transform: Option<TrsDto> },
    TransformObject { object: u32, transform: TrsDto },
    ShowObject { object: u32, visible: bool },
    Extrude { definition: u32, point: [f32; 3], distance: f32, tolerance: Option<f32> },
    Inset { definition: u32, point: [f32; 3], amount: f32, tolerance: Option<f32> },
    Mirror { definition: u32, axis: String, tolerance: Option<f32> },
    Weld { definition: u32, tolerance: f32 },
    AddMaterial { name: String, color: String },
    MaterialUpdate {
        slot: u16,
        color: Option<String>,
        metallic_factor: Option<f32>,
        roughness_factor: Option<f32>,
        normal_scale: Option<f32>,
    },
    SkeletonSet { joints: Vec<JointRecordDto> },
    SkeletonClear,
    TextureAdd { name: String, media_type: Option<String>, data: String },
    TextureAssign { slot: u16, texture: Nullable<u16>, usage: Option<String> },
    ClipAdd { clip: ClipDto },
    ClipRemove { name: String },
    ConfigureAudio { numerator: u32, denominator: u32, sample_rate: u32, duration_frames: u32 },
    AudioAssetAdd { id: String, revision: Option<u32>, media_type: Option<String>, data: String },
    AudioAssetRemove { id: String },
    AudioTrackAdd { id: String, name: String, track_kind: String, gain: Option<f32>, muted: Option<bool> },
    AudioTrackUpdate { id: String, name: Option<String>, gain: Option<f32>, muted: Option<bool> },
    AudioTrackRemove { id: String },
    AudioClipAdd {
        track: String,
        id: String,
        asset: String,
        start_frame: u32,
        source_in: usize,
        source_out: usize,
        gain: Option<f32>,
        fade_in: Option<u32>,
        fade_out: Option<u32>,
        locked: Option<bool>,
    },
    AudioClipUpdate {
        track: String,
        clip: String,
        gain: Option<f32>,
        fade_in: Option<u32>,
        fade_out: Option<u32>,
        locked: Option<bool>,
    },
    AudioClipMove { track: String, clip: String, start_frame: u32 },
    AudioClipTrim { track: String, clip: String, start_frame: Option<u32>, source_in: Option<usize>, source_out: Option<usize> },
    AudioClipSplit { track: String, clip: String, at_frame: u32, new_clip: String },
    AudioClipRemove { track: String, clip: String },
    AudioInsertFrames { at_frame: u32, frames: u32 },
    RecordModel { record: ModelRecordDto },
    ForgetModel { path: String },
    RemoveObject { object: u32 },
    RemoveDefinition { definition: u32 },
    AssignMaterial {
        definition: u32,
        point: Option<[f32; 3]>,
        by: Option<FaceSelectionDto>,
        slot: u16,
        tolerance: Option<f32>,
    },
    OverrideMaterial { object: u32, slot: u16, material: NullableField<u16> },
    SelectFaces { definition: u32, by: FaceSelectionDto },
    GroupFaces { definition: u32, name: String, by: FaceSelectionDto },
    UngroupFaces { definition: u32, name: String },
    Bevel {
        definition: u32,
        width: f32,
        segments: Option<u32>,
        edges: Option<Vec<[u32; 2]>>,
        edges_of: Option<FaceSelectionDto>,
    },
    WorldPoint { object: u32, point: [f32; 3] },
    MoveVertices {
        definition: u32,
        vertices: Option<Vec<u32>>,
        delta: Option<[f32; 3]>,
        moves: Option<Vec<VertexMoveDto>>,
    },
    SmoothVertices { definition: u32, vertices: Vec<u32>, iterations: Option<u32>, strength: Option<f32> },
    DeleteVertices { definition: u32, vertices: Vec<u32> },
    AutoWeights {
        definition: u32,
        segments: Vec<BoneSegmentDto>,
        bias: f32,
        power: f32,
        max_influences: Option<u32>,
        threshold: Option<f32>,
        max_distance: Option<f32>,
        locked: Option<Vec<u32>>,
    },
    SculptField { definition: u32, fields: Vec<GaussianFieldDto> },
    MorphFieldAdd { definition: u32, name: String, weight: Option<f32>, fields: Vec<GaussianFieldDto> },
    MorphRotateAdd {
        definition: u32,
        name: String,
        pivot: [f32; 3],
        axis: [f32; 3],
        degrees: f32,
        weight: Option<f32>,
        mask: Option<FieldMaskDto>,
    },
    AttachModel {
        child: String,
        host: String,
        port: String,
        capability: Option<String>,
        version: Option<u32>,
        offset: Option<TrsDto>,
    },
    DetachModel { path: String },
    SetModelRoot { path: String, transform: TrsDto },
    SetModelPort { path: String, port: String, capability: String, version: Option<u32> },
    ConstructionDefine {
        name: String,
        parameters: String,
        operations: String,
        local_origin: Option<String>,
        selection_sets: Option<String>,
    },
    ConstructionSetParameter { definition: u32, name: String, value: f64 },
    ConstructionSetSelectionSets { definition: u32, selection_sets: String },
    ConstructionRemoveOperation { definition: u32, index: u32 },
    ConstructionReplaceOperation { definition: u32, index: u32, operation: String },
    ConstructionRemove { definition: u32 },
    DeformDefine { library_json: String },
    DeformSetValue { parameter: String, value: f64 },
    DeformReset,
    HairstyleDefine { asset_json: String },
    HairstyleReplace { asset_json: String },
    HairstyleMount,
    HairstyleUnmount,
    SetMaterialStyle { slot: u16, style: MaterialStylePatchDto },
    SetObjectMaterialStyle { object: u32, slot: u16, style: MaterialStylePatchDto },
    /// Removes one object's material override so it inherits the slot again.
    ClearObjectMaterialStyle { object: u32, slot: u16 },
    SetTextureBinding {
        slot: u16,
        usage: String,
        texture: Nullable<u16>,
        wrap_u: Option<String>,
        wrap_v: Option<String>,
        filter: Option<String>,
        channel: Option<String>,
    },
    SetOutline {
        enabled: Option<bool>,
        color: Option<[u8; 3]>,
        width: Option<f32>,
        distance_scale: Option<f32>,
        reference_distance: Option<f32>,
        seams: Option<String>,
        min_depth: Option<f32>,
        max_depth: Option<f32>,
        show_silhouette: Option<bool>,
        show_object: Option<bool>,
        show_material: Option<bool>,
        show_group: Option<bool>,
        show_occluder: Option<bool>,
        aa: Option<bool>,
    },
    SetMaterialOutline { slot: u16, outline: Option<OutlinePatchDto> },
    SetGroupOutline { definition: u32, group: String, outline: Option<OutlinePatchDto> },
    DefineSurfaceRegion { definition: u32, key: String, slot: u16, mask_usage: String, channel: String },
    SetSurfacePatch {
        id: String,
        object: u32,
        definition: u32,
        region: String,
        base_color: Option<[f32; 3]>,
        roughness: Option<f32>,
        specular_scale: Option<f32>,
        narrow_roughness: Option<f32>,
        narrow_weight: Option<f32>,
        face_protection: Option<f32>,
        diffuse_tint: Option<[f32; 3]>,
        diffuse_normal_blend: Option<f32>,
    },
    RemoveSurfacePatch { id: String },
    SetCornerNormals { definition: u32, normals: Vec<CornerNormalDto> },
    SetVertexNormals { definition: u32, normals: Vec<VertexNormalDto> },
    OffsetNormals { definition: u32, corners: Vec<CornerRefDto>, delta: [f32; 3] },
    RelaxNormals { definition: u32, corners: Option<Vec<CornerRefDto>>, iterations: Option<u32>, strength: Option<f32> },
    ClearNormals { definition: u32 },
    ValidateNormals { definition: Option<u32> },
}

fn axis_into_core(name: &str) -> Result<Axis> {
    match name {
        "x" => Ok(Axis::X),
        "y" => Ok(Axis::Y),
        "z" => Ok(Axis::Z),
        other => Err(native_error(Error::invalid_input(format!("unknown axis `{other}`, expected x, y or z")))),
    }
}

fn texture_usage_into_core(name: Option<String>) -> Result<TextureUsage> {
    match name.as_deref() {
        None | Some("base") => Ok(TextureUsage::Base),
        Some("normal") => Ok(TextureUsage::Normal),
        Some("metallic-roughness") => Ok(TextureUsage::MetallicRoughness),
        Some(other) => Err(native_error(Error::invalid_input(format!(
            "unknown texture usage `{other}`, expected base, normal or metallic-roughness"
        )))),
    }
}

fn joint_role_into_core(name: Option<String>) -> Result<JointRole> {
    match name.as_deref() {
        None | Some("deform") => Ok(JointRole::Deform),
        Some("helper") => Ok(JointRole::Helper),
        Some(other) => Err(native_error(Error::invalid_input(format!("unknown joint role `{other}`, expected deform or helper")))),
    }
}

fn field_basis_into_core(name: Option<String>) -> Result<FieldBasis> {
    match name.as_deref() {
        None | Some("rest") => Ok(FieldBasis::Rest),
        Some("current") => Ok(FieldBasis::Current),
        Some(other) => Err(native_error(Error::invalid_input(format!("unknown field basis `{other}`, expected rest or current")))),
    }
}

fn symmetry_into_core(name: Option<String>) -> Result<Symmetry> {
    match name.as_deref() {
        None | Some("none") => Ok(Symmetry::None),
        Some("mirror-x") => Ok(Symmetry::MirrorX),
        Some(other) => Err(native_error(Error::invalid_input(format!("unknown symmetry `{other}`, expected none or mirror-x")))),
    }
}

fn field_mask_into_core(mask: FieldMaskDto) -> FieldMask {
    match mask {
        FieldMaskDto::All => FieldMask::All,
        FieldMaskDto::Ids { ids } => FieldMask::Vertices { vertices: ids.into_iter().map(VertexId).collect() },
        FieldMaskDto::Bounds { min, max } => FieldMask::Bounds { min, max },
    }
}

fn gaussian_field_into_core(value: GaussianFieldDto) -> Result<GaussianField> {
    Ok(GaussianField {
        center: value.center,
        sigma: value.sigma,
        displacement: value.displacement,
        mask: value.mask.map(field_mask_into_core).unwrap_or(FieldMask::All),
        basis: field_basis_into_core(value.basis)?,
        threshold: value.threshold.unwrap_or(0.0),
        symmetry: symmetry_into_core(value.symmetry)?,
    })
}

fn trs_into_core(value: TrsDto) -> doc::Trs {
    doc::Trs {
        translation: value.translation.unwrap_or([0.0; 3]),
        rotation: value.rotation.unwrap_or([0.0, 0.0, 0.0, 1.0]),
        scale: value.scale.unwrap_or([1.0; 3]),
        pivot: value.pivot.unwrap_or([0.0; 3]),
    }
}

fn face_selection_into_core(value: FaceSelectionDto) -> FaceSelection {
    match value {
        FaceSelectionDto::Ids { ids } => FaceSelection::Ids { ids },
        FaceSelectionDto::Group { name } => FaceSelection::Group { name },
        FaceSelectionDto::Bounds { min, max } => FaceSelection::Bounds { min, max },
    }
}

fn modifier_into_core(value: ModifierDto) -> Result<Modifier> {
    Ok(match value {
        ModifierDto::Bevel { edges, width, segments } => Modifier::Bevel { edges, width, segments: segments.unwrap_or(1) },
        ModifierDto::Mirror { axis, tolerance } => Modifier::Mirror { axis: axis_into_core(&axis)?, tolerance: tolerance.unwrap_or(0.0) },
        ModifierDto::Subdivide { levels } => Modifier::Subdivide { levels: levels.unwrap_or(1) },
    })
}

fn morph_into_core(value: MorphDto) -> Morph {
    Morph {
        normal_offsets: Vec::new(),
        name: value.name,
        weight: value.weight.unwrap_or(0.0),
        offsets: value
            .offsets
            .unwrap_or_default()
            .into_iter()
            .map(|offset| VertexOffset { vertex: VertexId(offset.vertex), offset: offset.offset })
            .collect(),
    }
}

fn weights_into_core(value: VertexWeightsDto) -> WeightedVertex {
    WeightedVertex {
        vertex: VertexId(value.vertex),
        influences: value
            .influences
            .unwrap_or_default()
            .into_iter()
            .map(|influence| Influence { joint: influence.joint, weight: influence.weight })
            .collect(),
    }
}

fn joint_record_into_core(value: JointRecordDto) -> Result<JointRecord> {
    Ok(JointRecord {
        name: value.name,
        parent: value.parent,
        head: value.head,
        tail: value.tail,
        up: value.up,
        role: joint_role_into_core(value.role)?,
        hinge: value.hinge.map(|hinge| Hinge { axis: hinge.axis, low: hinge.low, high: hinge.high }),
    })
}

fn trs_dto(trs: doc::Trs) -> TrsDto {
    TrsDto {
        translation: Some(trs.translation),
        rotation: Some(trs.rotation),
        scale: Some(trs.scale),
        pivot: Some(trs.pivot),
    }
}

fn model_record_into_core(record: ModelRecordDto) -> Result<open3d::command::ModelInstanceRecord> {
    let mut params = std::collections::BTreeMap::new();
    for entry in record.params {
        if entry.name.trim().is_empty() {
            return Err(native_error(Error::invalid_input("model record parameter needs a name")));
        }
        if entry.name.starts_with("$o3d/") && entry.name != "$o3d/calibration" && !entry.name.starts_with("$o3d/outfit.") {
            continue;
        }
        let value = match (entry.number, entry.color) {
            (Some(number), None) => open3d::command::ModelParamValue::Number(number),
            (None, Some(color)) => open3d::command::ModelParamValue::Text(color),
            _ => {
                return Err(native_error(Error::invalid_input(format!(
                    "model record parameter `{}` needs exactly one number or color",
                    entry.name
                ))));
            }
        };
        params.insert(entry.name, value);
    }
    if let Some(root) = record.root {
        for (key, value) in open3d::modeling::model::root_entries(trs_into_core(root)) {
            params.insert(key, value);
        }
    }
    let mut ports = std::collections::BTreeMap::new();
    for port in record.ports {
        if port.name.trim().is_empty() {
            return Err(native_error(Error::invalid_input("model record port needs a name")));
        }
        if port.capability.is_some() || port.version.is_some() {
            let capability = port.capability.clone().unwrap_or_else(|| port.name.clone());
            for (key, value) in open3d::modeling::model::port_meta_entries(&port.name, &capability, port.version.unwrap_or(1)) {
                params.insert(key, value);
            }
        }
        ports.insert(
            port.name,
            open3d::command::ModelPortRecord { point: port.point, normal: port.normal, up: port.up, rotation: port.rotation },
        );
    }
    if let Some(host) = record.host {
        let port = record
            .port
            .ok_or_else(|| native_error(Error::invalid_input("model record names a host but no port")))?;
        let capability = record.port_capability.unwrap_or_else(|| port.clone());
        let version = record.port_version.unwrap_or(1);
        let offset = record.offset.map(trs_into_core).unwrap_or_default();
        for (key, value) in open3d::modeling::model::attachment_entries(&host, &port, &capability, version, offset) {
            params.insert(key, value);
        }
    }
    Ok(open3d::command::ModelInstanceRecord {
        key: record.key,
        path: record.path,
        definition_key: record.definition_key,
        params,
        ports,
        objects: record.objects,
        definitions: record.definitions,
    })
}

fn model_record_dto(record: open3d::command::ModelInstanceRecord) -> ModelRecordDto {
    let root = open3d::modeling::model::record_root(&record).ok().flatten().map(trs_dto);
    let attachment = open3d::modeling::model::record_attachment(&record).ok().flatten();
    let params = record
        .params
        .iter()
        .filter(|(name, _)| !name.starts_with("$o3d/") || name.as_str() == "$o3d/calibration" || name.starts_with("$o3d/outfit."))
        .map(|(name, value)| match value {
            open3d::command::ModelParamValue::Number(number) => ModelParamDto { name: name.clone(), number: Some(*number), color: None },
            open3d::command::ModelParamValue::Text(color) => ModelParamDto { name: name.clone(), number: None, color: Some(color.clone()) },
        })
        .collect();
    let ports = record
        .ports
        .iter()
        .map(|(name, port)| {
            let meta = open3d::modeling::model::declared_port_meta(&record, name).ok().flatten();
            ModelPortDto {
                name: name.clone(),
                point: port.point,
                normal: port.normal,
                up: port.up,
                rotation: port.rotation,
                capability: meta.as_ref().map(|(capability, _)| capability.clone()),
                version: meta.as_ref().map(|(_, version)| *version),
            }
        })
        .collect();
    ModelRecordDto {
        key: record.key,
        path: record.path,
        definition_key: record.definition_key,
        params,
        ports,
        objects: record.objects,
        definitions: record.definitions,
        root,
        host: attachment.as_ref().map(|entry| entry.host.clone()),
        port: attachment.as_ref().map(|entry| entry.port.clone()),
        port_capability: attachment.as_ref().map(|entry| entry.capability.clone()),
        port_version: attachment.as_ref().map(|entry| entry.version),
        offset: attachment.map(|entry| trs_dto(entry.offset)),
    }
}

fn style_patch_into_core(dto: MaterialStylePatchDto) -> Result<open3d::command::MaterialStylePatch> {
    Ok(open3d::command::MaterialStylePatch {
        class: dto.class.map(|name| open3d::command::ShadingClass::parse(&name)).transpose().map_err(native_error)?,
        bands: dto.bands,
        band_gains: dto.band_gains,
        shadow_tint: dto.shadow_tint,
        rim_color: dto.rim_color,
        rim_strength: dto.rim_strength,
        rim_power: dto.rim_power,
        specular_color: dto.specular_color,
        specular_strength: dto.specular_strength,
        specular_power: dto.specular_power,
        emission: dto.emission,
        emission_strength: dto.emission_strength,
        backlight: dto.backlight,
        backlight_color: dto.backlight_color,
        transparency_cutoff: dto.transparency_cutoff,
        mask_floor: dto.mask_floor,
        double_sided: dto.double_sided,
        face_shadow: dto.face_shadow,
        face_softness: dto.face_softness,
        face_protect: dto.face_protect,
        bang_strength: dto.bang_strength,
        hair_aniso: dto.hair_aniso,
        hair_secondary: dto.hair_secondary,
        hair_offset: dto.hair_offset,
        hair_root: dto.hair_root,
        hair_tip: dto.hair_tip,
        hair_transmission: dto.hair_transmission,
        eye_secondary: dto.eye_secondary,
        physical_specular: dto.physical_specular,
        narrow_roughness: dto.narrow_roughness,
        narrow_weight: dto.narrow_weight,
        wetness: dto.wetness,
        surface: dto.surface,
    })
}

fn outline_patch_into_core(dto: OutlinePatchDto) -> Result<open3d::command::OutlinePatch> {
    Ok(open3d::command::OutlinePatch {
        enabled: dto.enabled,
        color: dto.color,
        width: dto.width,
        distance_scale: dto.distance_scale,
        reference_distance: dto.reference_distance,
        seams: dto.seams.map(|name| open3d::command::OutlineSeams::parse(&name)).transpose().map_err(native_error)?,
        min_depth: dto.min_depth.map(Some),
        max_depth: dto.max_depth.map(Some),
        show_silhouette: dto.show_silhouette,
        show_object: dto.show_object,
        show_material: dto.show_material,
        show_group: dto.show_group,
        show_occluder: dto.show_occluder,
        aa: dto.aa,
    })
}

fn material_style_dto(style: open3d::command::MaterialStyle) -> MaterialStyleDto {
    MaterialStyleDto {
        class: style.class.name().to_owned(),
        bands: style.bands,
        band_gains: style.band_gains,
        shadow_tint: style.shadow_tint,
        rim_color: style.rim_color,
        rim_strength: style.rim_strength,
        rim_power: style.rim_power,
        specular_color: style.specular_color,
        specular_strength: style.specular_strength,
        specular_power: style.specular_power,
        emission: style.emission,
        emission_strength: style.emission_strength,
        backlight: style.backlight,
        backlight_color: style.backlight_color,
        transparency_cutoff: style.transparency_cutoff,
        mask_floor: style.mask_floor,
        double_sided: style.double_sided,
        face_shadow: style.face_shadow,
        face_softness: style.face_softness,
        face_protect: style.face_protect,
        bang_strength: style.bang_strength,
        hair_aniso: style.hair_aniso,
        hair_secondary: style.hair_secondary,
        hair_offset: style.hair_offset,
        hair_root: style.hair_root,
        hair_tip: style.hair_tip,
        hair_transmission: style.hair_transmission,
        eye_secondary: style.eye_secondary,
        physical_specular: style.physical_specular,
        narrow_roughness: style.narrow_roughness,
        narrow_weight: style.narrow_weight,
        wetness: style.wetness,
        surface: style.surface.clone(),
    }
}

fn texture_binding_dto(binding: open3d::command::TextureBinding) -> TextureBindingDto {
    TextureBindingDto {
        texture: binding.texture,
        wrap_u: binding.wrap_u.name().to_owned(),
        wrap_v: binding.wrap_v.name().to_owned(),
        filter: binding.filter.name().to_owned(),
        channel: binding.channel.map(|value| value.to_string()),
    }
}

fn outline_style_dto(style: open3d::command::OutlineStyle) -> OutlineStyleDto {
    OutlineStyleDto {
        enabled: style.enabled,
        color: style.color,
        width: style.width,
        distance_scale: style.distance_scale,
        reference_distance: style.reference_distance,
        seams: style.seams.name().to_owned(),
        show_silhouette: style.show_silhouette,
        show_object: style.show_object,
        show_material: style.show_material,
        show_group: style.show_group,
        show_occluder: style.show_occluder,
        aa: style.aa,
        min_depth: style.min_depth,
        max_depth: style.max_depth,
    }
}

fn command_into_core(value: CommandDto) -> Result<CoreCommand> {
    Ok(match value {
        CommandDto::AddBoxy { name, size } => CoreCommand::Modeling(ModelingCommand::AddBoxy { name, size }),
        CommandDto::AddMesh { name, positions, faces } => CoreCommand::Modeling(ModelingCommand::AddMesh { name, positions, faces }),
        CommandDto::Loft { name, sections, closed_profile, cap_ends } => CoreCommand::Modeling(ModelingCommand::Loft {
            name,
            sections,
            closed_profile: closed_profile.unwrap_or(true),
            cap_ends: cap_ends.unwrap_or(true),
        }),
        CommandDto::Sweep { name, path, profile, up, scales, twist, cap_ends } => CoreCommand::Modeling(ModelingCommand::Sweep {
            name,
            path,
            profile,
            up: up.unwrap_or([0.0, 1.0, 0.0]),
            scales: scales.unwrap_or_default(),
            twist: twist.unwrap_or_default(),
            cap_ends: cap_ends.unwrap_or(true),
        }),
        CommandDto::AddTube { name, points, radii, sides, aspect, up, cap_start, cap_end } => {
            CoreCommand::Modeling(ModelingCommand::AddTube { name, points, radii, sides, aspect, up, cap_start, cap_end })
        }
        CommandDto::AddProfileGrid { name, profile, rows, angles, closed_u, caps, cap_offset, orient } => {
            CoreCommand::Modeling(ModelingCommand::AddProfileGrid {
                name,
                profile: profile.into_iter().map(|row| ProfileRow { y: row.y, rx: row.rx, rz: row.rz, zc: row.zc }).collect(),
                rows,
                angles,
                closed_u,
                caps,
                cap_offset,
                orient,
            })
        }
        CommandDto::AddEllipsoid { name, center, radii, rows, columns } => {
            CoreCommand::Modeling(ModelingCommand::AddEllipsoid { name, center, radii, rows, columns })
        }
        CommandDto::AddHairCard { name, definition, face, triangle, barycentric, guide, width_axis, widths, twist_degrees, steps } => {
            let card = open3d::command::HairCard { face, triangle, barycentric, guide, width_axis, widths, twist_degrees, steps };
            CoreCommand::Modeling(ModelingCommand::AddHairCard { name, definition, card })
        }
        CommandDto::AddStrand { name, p0, p1, p2, p3, steps, width, thickness, taper_start, taper_end, up } => {
            CoreCommand::Modeling(ModelingCommand::AddStrand { name, p0, p1, p2, p3, steps, width, thickness, taper_start, taper_end, up })
        }
        CommandDto::AddBezierTube { name, p0, p1, p2, p3, steps, radii, sides, aspect, up, cap_start, cap_end } => {
            CoreCommand::Modeling(ModelingCommand::AddBezierTube { name, p0, p1, p2, p3, steps, radii, sides, aspect, up, cap_start, cap_end })
        }
        CommandDto::AddRuledPatch { name, leading, trailing, rows, columns, billow, ramp, flip } => {
            CoreCommand::Modeling(ModelingCommand::AddRuledPatch {
                name,
                leading: leading
                    .into_iter()
                    .map(|span| BezierSpan { points: span.points, weight: span.weight })
                    .collect(),
                trailing: trailing
                    .into_iter()
                    .map(|span| BezierSpan { points: span.points, weight: span.weight })
                    .collect(),
                rows,
                columns,
                billow,
                ramp,
                flip,
            })
        }
        CommandDto::AddEllipsoidPatch { name, center, radii, cone_angle, rings, segments } => {
            CoreCommand::Modeling(ModelingCommand::AddEllipsoidPatch { name, center, radii, cone_angle, rings, segments })
        }
        CommandDto::AddEllipsoidShell {
            name,
            center,
            outer,
            inner,
            theta_min,
            theta_max,
            columns,
            rows,
            edge_height,
            edge_slope,
            edge_power,
            top_elevation,
        } => CoreCommand::Modeling(ModelingCommand::AddEllipsoidShell {
            name,
            center,
            outer,
            inner,
            theta_min,
            theta_max,
            columns,
            rows,
            edge_height,
            edge_slope,
            edge_power,
            top_elevation,
        }),
        CommandDto::Bridge { definition, a, b } => CoreCommand::Modeling(ModelingCommand::Bridge { definition, a, b }),
        CommandDto::MarkSeams { definition, edges, edges_of } => {
            CoreCommand::Modeling(ModelingCommand::MarkSeams { definition, edges, edges_of: edges_of.map(face_selection_into_core) })
        }
        CommandDto::Unwrap { definition, padding, resolution } => CoreCommand::Modeling(ModelingCommand::Unwrap { definition, padding, resolution }),
        CommandDto::SetUvs { definition, samples } => CoreCommand::Modeling(ModelingCommand::SetUvs {
            definition,
            samples: samples
                .into_iter()
                .map(|sample| CoreUvSample { face: sample.face, corner: sample.corner, uv: sample.uv })
                .collect(),
        }),
        CommandDto::ClearUvs { definition } => CoreCommand::Modeling(ModelingCommand::ClearUvs { definition }),
        CommandDto::SetWeights { definition, weights } => {
            CoreCommand::Modeling(ModelingCommand::SetWeights { definition, weights: weights.into_iter().map(weights_into_core).collect() })
        }
        CommandDto::ClearWeights { definition } => CoreCommand::Modeling(ModelingCommand::ClearWeights { definition }),
        CommandDto::PaintWeights { definition, joint, point, radius, weight } => {
            CoreCommand::Modeling(ModelingCommand::PaintWeights { definition, joint, point, radius, weight })
        }
        CommandDto::MorphAdd { definition, morph } => CoreCommand::Modeling(ModelingCommand::MorphAdd { definition, morph: morph_into_core(morph) }),
        CommandDto::MorphWeight { definition, name, weight } => CoreCommand::Modeling(ModelingCommand::MorphWeight { definition, name, weight }),
        CommandDto::MorphRemove { definition, name } => CoreCommand::Modeling(ModelingCommand::MorphRemove { definition, name }),
        CommandDto::ModifierAdd { definition, modifier } => {
            CoreCommand::Modeling(ModelingCommand::ModifierAdd { definition, modifier: modifier_into_core(modifier)? })
        }
        CommandDto::ModifierUpdate { definition, index, modifier } => {
            CoreCommand::Modeling(ModelingCommand::ModifierUpdate { definition, index, modifier: modifier_into_core(modifier)? })
        }
        CommandDto::ModifierRemove { definition, index } => CoreCommand::Modeling(ModelingCommand::ModifierRemove { definition, index }),
        CommandDto::ModifierReorder { definition, from, to } => CoreCommand::Modeling(ModelingCommand::ModifierReorder { definition, from, to }),
        CommandDto::ModifierApply { definition, index } => CoreCommand::Modeling(ModelingCommand::ModifierApply { definition, index }),
        CommandDto::Place { name, definition, transform } => {
            CoreCommand::Modeling(ModelingCommand::Place { name, definition, transform: transform.map(trs_into_core).unwrap_or_default() })
        }
        CommandDto::TransformObject { object, transform } => {
            CoreCommand::Modeling(ModelingCommand::TransformObject { object, transform: trs_into_core(transform) })
        }
        CommandDto::ShowObject { object, visible } => CoreCommand::Modeling(ModelingCommand::ShowObject { object, visible }),
        CommandDto::Extrude { definition, point, distance, tolerance } => {
            CoreCommand::Modeling(ModelingCommand::Extrude { definition, point, distance, tolerance })
        }
        CommandDto::Inset { definition, point, amount, tolerance } => CoreCommand::Modeling(ModelingCommand::Inset { definition, point, amount, tolerance }),
        CommandDto::Mirror { definition, axis, tolerance } => {
            CoreCommand::Modeling(ModelingCommand::Mirror { definition, axis: axis_into_core(&axis)?, tolerance })
        }
        CommandDto::Weld { definition, tolerance } => CoreCommand::Modeling(ModelingCommand::Weld { definition, tolerance }),
        CommandDto::AddMaterial { name, color } => CoreCommand::Modeling(ModelingCommand::AddMaterial { name, color }),
        CommandDto::MaterialUpdate { slot, color, metallic_factor, roughness_factor, normal_scale } => {
            CoreCommand::Modeling(ModelingCommand::MaterialUpdate { slot, color, metallic_factor, roughness_factor, normal_scale })
        }
        CommandDto::SkeletonSet { joints } => CoreCommand::Animation(AnimationCommand::SkeletonSet {
            joints: joints.into_iter().map(joint_record_into_core).collect::<Result<Vec<_>>>()?,
        }),
        CommandDto::SkeletonClear => CoreCommand::Animation(AnimationCommand::SkeletonClear),
        CommandDto::TextureAdd { name, media_type, data } => CoreCommand::Modeling(ModelingCommand::TextureAdd { name, media_type, data }),
        CommandDto::TextureAssign { slot, texture, usage } => {
            CoreCommand::Modeling(ModelingCommand::TextureAssign { slot, texture: texture.0, usage: texture_usage_into_core(usage)? })
        }
        CommandDto::ClipAdd { clip } => CoreCommand::Animation(AnimationCommand::ClipAdd { clip: clip_into_core(clip)? }),
        CommandDto::ClipRemove { name } => CoreCommand::Animation(AnimationCommand::ClipRemove { name }),
        CommandDto::ConfigureAudio { numerator, denominator, sample_rate, duration_frames } => {
            CoreCommand::Audio(AudioCommand::ConfigureAudio { numerator, denominator, sample_rate, duration_frames })
        }
        CommandDto::AudioAssetAdd { id, revision, media_type, data } => {
            CoreCommand::Audio(AudioCommand::AudioAssetAdd { id, revision, media_type, data })
        }
        CommandDto::AudioAssetRemove { id } => CoreCommand::Audio(AudioCommand::AudioAssetRemove { id }),
        CommandDto::AudioTrackAdd { id, name, track_kind, gain, muted } => {
            CoreCommand::Audio(AudioCommand::AudioTrackAdd { id, name, kind: track_kind, gain, muted })
        }
        CommandDto::AudioTrackUpdate { id, name, gain, muted } => {
            CoreCommand::Audio(AudioCommand::AudioTrackUpdate { id, name, gain, muted })
        }
        CommandDto::AudioTrackRemove { id } => CoreCommand::Audio(AudioCommand::AudioTrackRemove { id }),
        CommandDto::AudioClipAdd {
            track,
            id,
            asset,
            start_frame,
            source_in,
            source_out,
            gain,
            fade_in,
            fade_out,
            locked,
        } => CoreCommand::Audio(AudioCommand::AudioClipAdd {
            track,
            id,
            asset,
            start_frame,
            source_in,
            source_out,
            gain,
            fade_in,
            fade_out,
            locked,
        }),
        CommandDto::AudioClipUpdate { track, clip, gain, fade_in, fade_out, locked } => {
            CoreCommand::Audio(AudioCommand::AudioClipUpdate { track, clip, gain, fade_in, fade_out, locked })
        }
        CommandDto::AudioClipMove { track, clip, start_frame } => {
            CoreCommand::Audio(AudioCommand::AudioClipMove { track, clip, start_frame })
        }
        CommandDto::AudioClipTrim { track, clip, start_frame, source_in, source_out } => {
            CoreCommand::Audio(AudioCommand::AudioClipTrim { track, clip, start_frame, source_in, source_out })
        }
        CommandDto::AudioClipSplit { track, clip, at_frame, new_clip } => {
            CoreCommand::Audio(AudioCommand::AudioClipSplit { track, clip, at_frame, new_clip })
        }
        CommandDto::AudioClipRemove { track, clip } => CoreCommand::Audio(AudioCommand::AudioClipRemove { track, clip }),
        CommandDto::AudioInsertFrames { at_frame, frames } => CoreCommand::Audio(AudioCommand::AudioInsertFrames { at_frame, frames }),
        CommandDto::RecordModel { record } => CoreCommand::Modeling(ModelingCommand::RecordModel { record: model_record_into_core(record)? }),
        CommandDto::ForgetModel { path } => CoreCommand::Modeling(ModelingCommand::ForgetModel { path }),
        CommandDto::RemoveObject { object } => CoreCommand::Modeling(ModelingCommand::RemoveObject { object }),
        CommandDto::RemoveDefinition { definition } => CoreCommand::Modeling(ModelingCommand::RemoveDefinition { definition }),
        CommandDto::AssignMaterial { definition, point, by, slot, tolerance } => CoreCommand::Modeling(ModelingCommand::AssignMaterial {
            definition,
            point,
            by: by.map(face_selection_into_core),
            slot,
            tolerance,
        }),
        CommandDto::OverrideMaterial { object, slot, material } => {
            CoreCommand::Modeling(ModelingCommand::OverrideMaterial { object, slot, material: material.0 })
        }
        CommandDto::SelectFaces { definition, by } => {
            CoreCommand::Modeling(ModelingCommand::SelectFaces { definition, by: face_selection_into_core(by) })
        }
        CommandDto::GroupFaces { definition, name, by } => {
            CoreCommand::Modeling(ModelingCommand::GroupFaces { definition, name, by: face_selection_into_core(by) })
        }
        CommandDto::UngroupFaces { definition, name } => CoreCommand::Modeling(ModelingCommand::UngroupFaces { definition, name }),
        CommandDto::Bevel { definition, width, segments, edges, edges_of } => CoreCommand::Modeling(ModelingCommand::Bevel {
            definition,
            width,
            segments: segments.unwrap_or(1),
            edges,
            edges_of: edges_of.map(face_selection_into_core),
        }),
        CommandDto::WorldPoint { object, point } => CoreCommand::Modeling(ModelingCommand::WorldPoint { object, point }),
        CommandDto::MoveVertices { definition, vertices, delta, moves } => CoreCommand::Modeling(ModelingCommand::MoveVertices {
            definition,
            vertices: vertices.unwrap_or_default(),
            delta,
            moves: moves.map(|moves| moves.into_iter().map(|entry| CoreVertexMove { vertex: entry.vertex, delta: entry.delta }).collect()),
        }),
        CommandDto::SmoothVertices { definition, vertices, iterations, strength } => {
            CoreCommand::Modeling(ModelingCommand::SmoothVertices { definition, vertices, iterations, strength })
        }
        CommandDto::DeleteVertices { definition, vertices } => CoreCommand::Modeling(ModelingCommand::DeleteVertices { definition, vertices }),
        CommandDto::AutoWeights { definition, segments, bias, power, max_influences, threshold, max_distance, locked } => {
            CoreCommand::Modeling(ModelingCommand::AutoWeights {
                definition,
                segments: segments
                    .into_iter()
                    .map(|segment| BoneSegment { joint: segment.joint, head: segment.head, tail: segment.tail })
                    .collect(),
                bias,
                power,
                max_influences,
                threshold,
                max_distance,
                locked,
            })
        }
        CommandDto::SculptField { definition, fields } => CoreCommand::Modeling(ModelingCommand::SculptField {
            definition,
            fields: fields.into_iter().map(gaussian_field_into_core).collect::<Result<Vec<_>>>()?,
        }),
        CommandDto::MorphFieldAdd { definition, name, weight, fields } => CoreCommand::Modeling(ModelingCommand::MorphFieldAdd {
            definition,
            name,
            weight,
            fields: fields.into_iter().map(gaussian_field_into_core).collect::<Result<Vec<_>>>()?,
        }),
        CommandDto::MorphRotateAdd { definition, name, pivot, axis, degrees, weight, mask } => CoreCommand::Modeling(ModelingCommand::MorphRotateAdd {
            definition,
            name,
            pivot,
            axis,
            degrees,
            weight,
            mask: mask.map(field_mask_into_core),
        }),
        CommandDto::AttachModel { child, host, port, capability, version, offset } => CoreCommand::Modeling(ModelingCommand::AttachModel {
            child,
            host,
            port,
            capability,
            version,
            offset: offset.map(trs_into_core).unwrap_or_default(),
        }),
        CommandDto::DetachModel { path } => CoreCommand::Modeling(ModelingCommand::DetachModel { path }),
        CommandDto::SetModelRoot { path, transform } => {
            CoreCommand::Modeling(ModelingCommand::SetModelRoot { path, transform: trs_into_core(transform) })
        }
        CommandDto::SetModelPort { path, port, capability, version } => CoreCommand::Modeling(ModelingCommand::SetModelPort {
            path,
            port,
            capability,
            version: version.unwrap_or(1),
        }),
        CommandDto::ConstructionDefine { name, parameters, operations, local_origin, selection_sets } => {
            let parameters = serde_json::from_str::<Vec<open3d::command::ConstructionParameter>>(&parameters)
                .map_err(|error| native_error(Error::invalid_input(format!("construction parameters: {error}"))))?;
            let operations = serde_json::from_str::<Vec<open3d::command::ConstructionOperation>>(&operations)
                .map_err(|error| native_error(Error::invalid_input(format!("construction operations: {error}"))))?;
            let local_origin = local_origin
                .map(|text| {
                    serde_json::from_str::<[open3d::command::LinearExpression; 3]>(&text)
                        .map_err(|error| native_error(Error::invalid_input(format!("construction local origin: {error}"))))
                })
                .transpose()?;
            let selection_sets = selection_sets
                .map(|text| {
                    serde_json::from_str::<std::collections::BTreeMap<String, Vec<u32>>>(&text)
                        .map_err(|error| native_error(Error::invalid_input(format!("construction selection sets: {error}"))))
                })
                .transpose()?;
            CoreCommand::Modeling(ModelingCommand::ConstructionDefine {
                name,
                parameters,
                operations,
                local_origin,
                selection_sets,
            })
        }
        CommandDto::ConstructionSetParameter { definition, name, value } => CoreCommand::Modeling(
            ModelingCommand::ConstructionSetParameter { definition, name, value: value as f32 },
        ),
        CommandDto::ConstructionSetSelectionSets { definition, selection_sets } => {
            let selection_sets = serde_json::from_str::<std::collections::BTreeMap<String, Vec<u32>>>(&selection_sets)
                .map_err(|error| native_error(Error::invalid_input(format!("construction selection sets: {error}"))))?;
            CoreCommand::Modeling(ModelingCommand::ConstructionSetSelectionSets { definition, selection_sets })
        }
        CommandDto::ConstructionRemoveOperation { definition, index } => CoreCommand::Modeling(
            ModelingCommand::ConstructionRemoveOperation { definition, index },
        ),
        CommandDto::ConstructionReplaceOperation { definition, index, operation } => {
            let operation = serde_json::from_str::<open3d::command::ConstructionOperation>(&operation)
                .map_err(|error| native_error(Error::invalid_input(format!("construction operation: {error}"))))?;
            CoreCommand::Modeling(ModelingCommand::ConstructionReplaceOperation { definition, index, operation })
        }
        CommandDto::ConstructionRemove { definition } => {
            CoreCommand::Modeling(ModelingCommand::ConstructionRemove { definition })
        }
        CommandDto::DeformDefine { library_json } => {
            let library = serde_json::from_str::<open3d::deform_library::DeformLibrary>(&library_json)
                .map_err(|error| native_error(Error::invalid_input(format!("deform library: {error}"))))?;
            CoreCommand::Modeling(ModelingCommand::DeformDefine { library })
        }
        CommandDto::DeformSetValue { parameter, value } => CoreCommand::Modeling(
            ModelingCommand::DeformSetValue { parameter, value: value as f32 },
        ),
        CommandDto::DeformReset => CoreCommand::Modeling(ModelingCommand::DeformReset),
        CommandDto::HairstyleDefine { asset_json } => {
            let asset = parse_hairstyle_asset(&asset_json)?;
            CoreCommand::Modeling(ModelingCommand::HairstyleDefine { asset })
        }
        CommandDto::HairstyleReplace { asset_json } => {
            let asset = parse_hairstyle_asset(&asset_json)?;
            CoreCommand::Modeling(ModelingCommand::HairstyleReplace { asset })
        }
        CommandDto::HairstyleMount => CoreCommand::Modeling(ModelingCommand::HairstyleMount),
        CommandDto::HairstyleUnmount => CoreCommand::Modeling(ModelingCommand::HairstyleUnmount),
        CommandDto::SetMaterialStyle { slot, style } => {
            CoreCommand::Modeling(ModelingCommand::SetMaterialStyle { slot, patch: style_patch_into_core(style)? })
        }
        CommandDto::SetObjectMaterialStyle { object, slot, style } => CoreCommand::Modeling(
            ModelingCommand::SetObjectMaterialStyle { object, slot, patch: style_patch_into_core(style)? },
        ),
        CommandDto::ClearObjectMaterialStyle { object, slot } => {
            CoreCommand::Modeling(ModelingCommand::ClearObjectMaterialStyle { object, slot })
        }
        CommandDto::SetTextureBinding { slot, usage, texture, wrap_u, wrap_v, filter, channel } => {
            let usage = open3d::command::TextureUsageStyle::parse(&usage).map_err(native_error)?;
            let patch = open3d::command::TextureBindingPatch {
                wrap_u: wrap_u.map(|name| open3d::command::WrapMode::parse(&name)).transpose().map_err(native_error)?,
                wrap_v: wrap_v.map(|name| open3d::command::WrapMode::parse(&name)).transpose().map_err(native_error)?,
                filter: filter.map(|name| open3d::command::FilterMode::parse(&name)).transpose().map_err(native_error)?,
                channel: match channel {
                    None => None,
                    Some(text) => {
                        let mut chars = text.chars();
                        match (chars.next(), chars.next()) {
                            (Some(value @ ('r' | 'g' | 'b' | 'a')), None) => Some(value),
                            _ => {
                                return Err(native_error(Error::invalid_input(format!(
                                    "styling: channel must be r, g, b or a, got `{text}`"
                                ))));
                            }
                        }
                    }
                },
            };
            CoreCommand::Modeling(ModelingCommand::SetTextureBinding { slot, usage, texture: texture.0, patch })
        }
        CommandDto::SetOutline { enabled, color, width, distance_scale, reference_distance, seams, min_depth, max_depth, show_silhouette, show_object, show_material, show_group, show_occluder, aa } => {
            let patch = open3d::command::OutlinePatch {
                enabled,
                color,
                width,
                distance_scale,
                reference_distance,
                seams: seams.map(|name| open3d::command::OutlineSeams::parse(&name)).transpose().map_err(native_error)?,
                min_depth: min_depth.map(Some),
                max_depth: max_depth.map(Some),
                show_silhouette,
                show_object,
                show_material,
                show_group,
                show_occluder,
                aa,
            };
            CoreCommand::Modeling(ModelingCommand::SetOutline { patch })
        }
        CommandDto::SetMaterialOutline { slot, outline } => CoreCommand::Modeling(ModelingCommand::SetMaterialOutline {
            slot,
            patch: outline.map(outline_patch_into_core).transpose()?,
        }),
        CommandDto::SetGroupOutline { definition, group, outline } => CoreCommand::Modeling(ModelingCommand::SetGroupOutline {
            definition,
            group,
            patch: outline.map(outline_patch_into_core).transpose()?,
        }),
        CommandDto::DefineSurfaceRegion { definition, key, slot, mask_usage, channel } => {
            let mask_usage = open3d::command::TextureUsageStyle::parse(&mask_usage).map_err(native_error)?;
            let channel = channel.chars().collect::<Vec<_>>();
            let channel = match channel.as_slice() {
                [one] if matches!(one.to_ascii_lowercase(), 'r' | 'g' | 'b' | 'a') => one.to_ascii_lowercase(),
                _ => return Err(native_error(Error::invalid_input("define-surface-region: channel must be one of r, g, b or a"))),
            };
            CoreCommand::Modeling(ModelingCommand::DefineSurfaceRegion { definition, key, slot, mask_usage, channel })
        }
        CommandDto::SetSurfacePatch {
            id,
            object,
            definition,
            region,
            base_color,
            roughness,
            specular_scale,
            narrow_roughness,
            narrow_weight,
            face_protection,
            diffuse_tint,
            diffuse_normal_blend,
        } => CoreCommand::Modeling(ModelingCommand::SetSurfacePatch {
            id,
            object,
            definition,
            region,
            patch: open3d::command::SurfaceResponse {
                base_color,
                roughness,
                specular_scale,
                narrow_roughness,
                narrow_weight,
                face_protection,
                diffuse_tint,
                diffuse_normal_blend,
            },
        }),
        CommandDto::RemoveSurfacePatch { id } => CoreCommand::Modeling(ModelingCommand::RemoveSurfacePatch { id }),
        CommandDto::SetCornerNormals { definition, normals } => CoreCommand::Modeling(ModelingCommand::SetCornerNormals {
            definition,
            normals: normals
                .into_iter()
                .map(|sample| open3d::command::CornerNormalSample { face: sample.face, corner: sample.corner, normal: sample.normal })
                .collect(),
        }),
        CommandDto::SetVertexNormals { definition, normals } => CoreCommand::Modeling(ModelingCommand::SetVertexNormals {
            definition,
            normals: normals
                .into_iter()
                .map(|sample| open3d::command::VertexNormalSample { vertex: sample.vertex, normal: sample.normal })
                .collect(),
        }),
        CommandDto::OffsetNormals { definition, corners, delta } => CoreCommand::Modeling(ModelingCommand::OffsetNormals {
            definition,
            corners: corners.into_iter().map(|corner| open3d::command::CornerRef { face: corner.face, corner: corner.corner }).collect(),
            delta,
        }),
        CommandDto::RelaxNormals { definition, corners, iterations, strength } => CoreCommand::Modeling(ModelingCommand::RelaxNormals {
            definition,
            corners: corners.map(|entries| {
                entries.into_iter().map(|corner| open3d::command::CornerRef { face: corner.face, corner: corner.corner }).collect()
            }),
            iterations,
            strength,
        }),
        CommandDto::ClearNormals { definition } => CoreCommand::Modeling(ModelingCommand::ClearNormals { definition }),
        CommandDto::ValidateNormals { definition } => CoreCommand::Modeling(ModelingCommand::ValidateNormals { definition }),
    })
}

/// Applies a batch of modelling commands and answers `{ document, results, revision, changes }`.
///
/// The batch is atomic: a failing command returns an error and no document, so
/// a host never receives a half-applied edit. Commands travel as decoded
/// JavaScript values rather than embedded JSON text, and the answer keeps the
/// new document as canonical text. An optional third argument
/// `{ base: revision }` declares the revision the caller is editing; a
/// mismatch is refused as `stale_revision`. The answer is a JavaScript object,
/// which is the same shape the browser module answers.
#[function(js_name = "docApply")]
fn doc_apply(document: String, commands: Vec<CommandDto>, request: Option<ApplyRequest>) -> Result<ApplyAnswer> {
    let mut decoded = Vec::with_capacity(commands.len());
    for command in commands {
        decoded.push(command_into_core(command)?);
    }
    let result = doc::apply_commands(&document, &decoded, request.and_then(|request| request.base)).map_err(native_error)?;
    Ok(ApplyAnswer {
        document: result.document,
        results: result.results.into_iter().map(command_result_dto).collect(),
        revision: result.revision,
        changes: change_set_dto(result.changes, result.styling),
    })
}

/// Resolved model instances: roots, attachments and world ports.
#[function(js_name = "docModelGraph")]
fn doc_model_graph(document: String) -> Result<Vec<ModelGraphEntryDto>> {
    let decoded = open3d::document::decode_document(&document).map_err(native_error)?;
    let models = open3d::modeling::model::resolved_models(&decoded).map_err(native_error)?;
    Ok(models
        .into_iter()
        .map(|model| ModelGraphEntryDto {
            key: model.key,
            path: model.path,
            definition_key: model.definition_key,
            translation: model.translation,
            rotation: model.rotation,
            host: model.host,
            port: model.port,
            port_capability: model.port_capability,
            port_version: model.port_version,
            ports: model
                .ports
                .into_values()
                .map(|port| ModelGraphPortDto {
                    name: port.name,
                    point: port.point,
                    normal: port.normal,
                    up: port.up,
                    rotation: port.rotation,
                    capability: port.capability,
                    version: port.version,
                })
                .collect(),
        })
        .collect())
}

fn garment_family_into_core(dto: GarmentFamilyDto) -> std::result::Result<open3d::garment::BodyFamily, Error> {
    let mut measurement_bounds = std::collections::BTreeMap::new();
    for entry in dto.measurement_bounds {
        measurement_bounds.insert(entry.name, (entry.min, entry.max));
    }
    Ok(open3d::garment::BodyFamily {
        id: dto.id,
        interface_version: dto.interface_version,
        regions: dto.regions,
        measurement_bounds,
        forbidden_measurements: dto
            .forbidden_measurements
            .into_iter()
            .map(|zone| open3d::garment::ForbiddenZone {
                a: zone.a,
                a_range: (zone.a_min, zone.a_max),
                b: zone.b,
                b_range: (zone.b_min, zone.b_max),
                reason: zone.reason,
            })
            .collect(),
    })
}

fn garment_body_into_core(dto: GarmentBodyDto) -> std::result::Result<open3d::garment::BodyMap, Error> {
    let mut regions = std::collections::BTreeMap::new();
    for entry in dto.regions {
        if regions.contains_key(&entry.name) {
            return Err(Error::invalid_input(format!("body region `{}` is declared twice", entry.name)));
        }
        regions.insert(
            entry.name,
            open3d::garment::RegionSample {
                anchor: entry.anchor,
                axes: [entry.axes_x, entry.axes_y, entry.axes_z],
                radius_mm: entry.radius_mm,
            },
        );
    }
    let mut measurements = std::collections::BTreeMap::new();
    for entry in dto.measurements {
        measurements.insert(entry.name, entry.value);
    }
    Ok(open3d::garment::BodyMap {
        topology: dto.topology,
        revision: dto.revision,
        vertex_count: dto.vertex_count as usize,
        regions,
        measurements,
    })
}

fn garment_pattern_into_core(dto: GarmentPatternDto) -> std::result::Result<open3d::garment::GarmentPattern, Error> {
    let mut anchors = Vec::with_capacity(dto.anchors.len());
    for anchor in dto.anchors {
        let scale_by = match anchor.scale_by {
            None => None,
            Some(scale) => {
                if scale.axis > 2 {
                    return Err(Error::invalid_input(format!("anchor `{}` scale axis {} is outside 0..=2", anchor.name, scale.axis)));
                }
                Some(open3d::garment::MeasurementScale {
                    measurement: scale.measurement,
                    baseline: scale.baseline,
                    axis: scale.axis as usize,
                })
            }
        };
        anchors.push(open3d::garment::AnchorRule {
            name: anchor.name,
            region: anchor.region,
            offset_mm: anchor.offset_mm,
            scale_by,
        });
    }
    let mut fit_regions = Vec::with_capacity(dto.fit_regions.len());
    for fit in dto.fit_regions {
        let inner_range_mm = match (fit.inner_min_mm, fit.inner_max_mm) {
            (None, None) => None,
            (Some(min), Some(max)) => Some((min, max)),
            _ => {
                return Err(Error::invalid_input(format!(
                    "fit region `{}` needs both inner_min_mm and inner_max_mm or neither",
                    fit.region
                )));
            }
        };
        fit_regions.push(open3d::garment::FitRegion {
            region: fit.region,
            ease_mm: fit.ease_mm,
            thickness_mm: fit.thickness_mm,
            inner_range_mm,
            order: fit.order,
        });
    }
    Ok(open3d::garment::GarmentPattern {
        id: dto.id,
        revision: dto.revision,
        interface_version: dto.interface_version,
        anchors,
        fit_regions,
        occupies: dto.occupies,
    })
}

/// Plans one project-bound wardrobe change against the target character record.
#[function(js_name = "wardrobeProjectPlan")]
fn wardrobe_project_plan(document: String, request: WardrobeProjectRequestDto) -> Result<WardrobeProjectPlanDto> {
    let decoded = open3d::document::decode_document(&document).map_err(native_error)?;
    let mut declared: Vec<(&str, &str)> = vec![("target", request.target.as_str())];
    if let Some(path) = request.path.as_deref() {
        declared.push(("path", path));
    }
    if let Some(entries) = &request.declarations {
        for entry in entries {
            declared.push((entry.source.as_str(), entry.value.as_str()));
        }
    }
    let target = open3d::wardrobe::reconcile_project_targets(declared).map_err(native_error)?;
    let catalog = wardrobe_catalog_into_core(request.catalog).map_err(native_error)?;
    let change = open3d::wardrobe::OutfitChange {
        wear: request.change.wear,
        unwear: request.change.unwear,
        variants: request.change.variants.into_iter().map(|entry| (entry.name, entry.value)).collect(),
        clear_variants: request.change.clear_variants,
        lock: request.change.lock,
        unlock: request.change.unlock,
    };
    let plan = open3d::wardrobe::plan_project_outfit(&decoded, &target, &catalog, &change).map_err(native_error)?;
    Ok(WardrobeProjectPlanDto {
        target: plan.target,
        accepted: plan.accepted,
        status: wardrobe_status_name(plan.status),
        changed: plan.changed,
        outcome: plan.outcome.name().to_owned(),
        candidates: plan.candidates,
        diagnostics: plan.diagnostics.into_iter().map(wardrobe_diagnostic_dto).collect(),
        previous: wardrobe_outfit_dto(plan.previous),
        outfit: wardrobe_outfit_dto(plan.outfit),
        report: wardrobe_report_dto(plan.report),
        params: plan
            .params
            .into_iter()
            .map(|entry| WardrobeProjectParamDto { name: entry.name, number: entry.number, color: entry.text })
            .collect(),
        visibility: plan
            .visibility
            .into_iter()
            .map(|entry| WardrobeProjectVisibilityDto { object: entry.object, visible: entry.visible })
            .collect(),
        migrations: plan
            .migrations
            .into_iter()
            .map(|entry| WardrobeMigrationDto { record: entry.record, params: entry.params })
            .collect(),
    })
}

fn face_control_patch_into_core(dto: FaceControlPatchDto) -> open3d::face_control::FaceControlPatch {
    open3d::face_control::FaceControlPatch {
        eye_spacing: dto.eye_spacing,
        eye_size: dto.eye_size,
        eye_corner_tilt: dto.eye_corner_tilt,
        mouth_width: dto.mouth_width,
        mouth_neutral_lift: dto.mouth_neutral_lift,
        mouth_corner: dto.mouth_corner,
        iris_color: dto.iris_color,
    }
}

/// Validates calibrated face controls with shared f32 precision, bounds and joint zones.
#[function(js_name = "faceValidateControls")]
fn face_validate_controls(request: FaceControlValidateRequestDto) -> Result<bool> {
    let patch = face_control_patch_into_core(request.patch);
    let current = request.current.map(face_control_patch_into_core).unwrap_or_default();
    open3d::face_control::validate_face_controls(&patch, &current).map_err(native_error)?;
    Ok(true)
}

fn garment_fitted_dto(fitted: open3d::garment::FittedGarment) -> GarmentFittedDto {
    GarmentFittedDto {
        pattern: fitted.pattern,
        pattern_revision: fitted.pattern_revision,
        topology: fitted.topology,
        body_revision: fitted.body_revision,
        anchors: fitted
            .anchors
            .into_iter()
            .map(|anchor| GarmentFittedAnchorDto {
                name: anchor.name,
                point: anchor.point,
                axes_x: anchor.axes[0],
                axes_y: anchor.axes[1],
                axes_z: anchor.axes[2],
                region: anchor.region,
            })
            .collect(),
        regions: fitted
            .regions
            .into_iter()
            .map(|region| GarmentFittedRegionDto {
                region: region.region,
                order: region.order,
                inner_mm: region.inner_mm,
                outer_mm: region.outer_mm,
            })
            .collect(),
    }
}

fn garment_fitted_into_core(dto: GarmentFittedDto) -> open3d::garment::FittedGarment {
    open3d::garment::FittedGarment {
        pattern: dto.pattern,
        pattern_revision: dto.pattern_revision,
        topology: dto.topology,
        body_revision: dto.body_revision,
        anchors: dto
            .anchors
            .into_iter()
            .map(|anchor| open3d::garment::FittedAnchor {
                name: anchor.name,
                point: anchor.point,
                axes: [anchor.axes_x, anchor.axes_y, anchor.axes_z],
                region: anchor.region,
            })
            .collect(),
        regions: dto
            .regions
            .into_iter()
            .map(|region| open3d::garment::FittedRegion {
                region: region.region,
                order: region.order,
                inner_mm: region.inner_mm,
                outer_mm: region.outer_mm,
            })
            .collect(),
    }
}

/// Fits one shared garment pattern to one body through its family interface.
#[function(js_name = "garmentFit")]
fn garment_fit(request: GarmentFitRequestDto) -> Result<GarmentFittedDto> {
    let family = garment_family_into_core(request.family).map_err(native_error)?;
    let body = garment_body_into_core(request.body).map_err(native_error)?;
    let pattern = garment_pattern_into_core(request.pattern).map_err(native_error)?;
    let fitted = open3d::garment::fit_garment(&family, &body, &pattern).map_err(native_error)?;
    Ok(garment_fitted_dto(fitted))
}

/// Evaluates persistent hair roots, arc-length resampling, locked lengths and motion proxies.
#[function(js_name = "hairEngineEvaluate")]
fn hair_engine_evaluate(request: HairEngineRequestDto) -> Result<HairEngineResultDto> {
    let scalp = hair_engine::HairScalpMesh {
        positions: request.scalp.positions,
        triangles: request.scalp.triangles,
    };
    let roots: Vec<hair_engine::HairStrandRoot> = request
        .roots
        .into_iter()
        .map(|root| hair_engine::HairStrandRoot {
            name: root.name,
            face: root.face,
            triangle: root.triangle,
            barycentric: root.barycentric,
            guide: root.guide,
            steps: root.steps,
            lock_length_mm: root.lock_length_mm,
            layer_offset_mm: root.layer_offset_mm,
            width_axis: root.width_axis,
            widths: root.widths,
            twist_degrees: root.twist_degrees,
            splits: root.splits,
            split_spread_mm: root.split_spread_mm,
            region: root.region,
            overlap_order: root.overlap_order,
        })
        .collect();
    let result = hair_engine::evaluate_hair_engine(&scalp, &roots).map_err(native_error)?;
    Ok(hair_engine_result_dto(result))
}

fn hair_engine_result_dto(result: hair_engine::HairEngineResult) -> HairEngineResultDto {
    HairEngineResultDto {
        strands: result
            .strands
            .into_iter()
            .map(|strand| HairStrandSampleDto {
                name: strand.name,
                region: strand.region,
                face: strand.face,
                triangle: strand.triangle,
                barycentric: strand.barycentric,
                points: strand.points,
                arc_length_mm: strand.arc_length_mm,
                proxy: HairMotionProxyDto {
                    root: strand.proxy.root,
                    mid: strand.proxy.mid,
                    tip: strand.proxy.tip,
                },
                children: strand
                    .children
                    .into_iter()
                    .map(|child| HairRibbonMeshDto {
                        child_index: child.child_index,
                        points: child.points,
                        vertices: child.vertices,
                        faces: child.faces,
                        normals: child.normals,
                        uvs: child.uvs,
                        flow: child.flow,
                        arc_length_mm: child.arc_length_mm,
                        proxy: HairMotionProxyDto {
                            root: child.proxy.root,
                            mid: child.proxy.mid,
                            tip: child.proxy.tip,
                        },
                    })
                    .collect(),
            })
            .collect(),
        render_order: result.render_order,
    }
}

/// Parses and validates one standalone hairstyle asset document JSON text.
#[function(js_name = "hairstyleParse")]
fn hairstyle_parse(text: String) -> Result<String> {
    let asset = parse_hairstyle_asset(&text)?;
    serde_json::to_string(&asset).map_err(|error| native_error(Error::invalid_input(format!("hairstyle: {error}"))))
}

/// Reads the saved project hairstyle asset and mount state from canonical text.
#[function(js_name = "hairstyleRead")]
fn hairstyle_read(document: String) -> Result<Option<String>> {
    let styled = open3d::document::doc::decode_styled(&document).map_err(native_error)?;
    styled
        .construction
        .hairstyle
        .map(|hairstyle| {
            serde_json::to_string(&hairstyle)
                .map_err(|error| native_error(Error::invalid_input(format!("hairstyle: {error}"))))
        })
        .transpose()
}

/// Evaluates the mounted project hairstyle against a current scalp mesh.
#[function(js_name = "hairstyleEvaluate")]
fn hairstyle_evaluate(document: String, scalp: HairScalpDto) -> Result<Option<HairEngineResultDto>> {
    let styled = open3d::document::doc::decode_styled(&document).map_err(native_error)?;
    let Some(hairstyle) = styled.construction.hairstyle else {
        return Ok(None);
    };
    if !hairstyle.mounted {
        return Ok(None);
    }
    let scalp = hair_engine::HairScalpMesh {
        positions: scalp.positions,
        triangles: scalp.triangles,
    };
    let result = hair_engine::evaluate_hairstyle_asset(&scalp, &hairstyle.asset).map_err(native_error)?;
    Ok(Some(hair_engine_result_dto(result)))
}

fn garment_surface_mesh_from_dto(mesh: GarmentSurfaceMeshDto) -> open3d::garment_collision::GarmentSurfaceMesh {
    open3d::garment_collision::GarmentSurfaceMesh {
        positions: mesh.positions,
        triangles: mesh.triangles,
    }
}

fn garment_intersection_dto(
    intersection: open3d::garment_collision::GarmentTriangleIntersection,
) -> GarmentTriangleIntersectionDto {
    GarmentTriangleIntersectionDto {
        a_triangle: intersection.a_triangle,
        b_triangle: intersection.b_triangle,
        segment: intersection.segment,
    }
}

/// Finds every real triangle-surface intersection between two garment or body meshes.
#[function(js_name = "garmentSurfaceIntersections")]
fn garment_surface_intersections(
    first: GarmentSurfaceMeshDto,
    second: GarmentSurfaceMeshDto,
) -> Result<Vec<GarmentTriangleIntersectionDto>> {
    let intersections = open3d::garment_collision::intersect_garment_surfaces(
        &garment_surface_mesh_from_dto(first),
        &garment_surface_mesh_from_dto(second),
    )
    .map_err(native_error)?;
    Ok(intersections.into_iter().map(garment_intersection_dto).collect())
}

/// Checks garment vertex containment and real body/garment surface intersections together.
#[function(js_name = "garmentPenetrationReport")]
fn garment_penetration_report(
    body: GarmentSurfaceMeshDto,
    garment: GarmentSurfaceMeshDto,
) -> Result<GarmentPenetrationReportDto> {
    let report = open3d::garment_collision::detect_garment_penetration(
        &garment_surface_mesh_from_dto(body),
        &garment_surface_mesh_from_dto(garment),
    )
    .map_err(native_error)?;
    Ok(GarmentPenetrationReportDto {
        penetrated: report.penetrated(),
        body_vertices_inside: report.body_vertices_inside,
        surface_intersections: report.surface_intersections.into_iter().map(garment_intersection_dto).collect(),
    })
}

/// Evaluates rigid fasteners, region constraints and joint projection guards over a fit.
#[function(js_name = "garmentEvaluateRules")]
fn garment_evaluate_rules(request: GarmentRulesRequestDto) -> Result<GarmentRulesResultDto> {
    let body = garment_body_into_core(request.body).map_err(native_error)?;
    let pattern = garment_pattern_into_core(request.pattern).map_err(native_error)?;
    let fitted = garment_fitted_into_core(request.fitted);
    let rules = open3d::garment_rules::GarmentFitRules {
        fasteners: request
            .rules
            .fasteners
            .into_iter()
            .map(|fastener| open3d::garment_rules::RigidFastener {
                name: fastener.name,
                anchor: fastener.anchor,
                local_mm: fastener.local_mm,
            })
            .collect(),
        constraints: request
            .rules
            .constraints
            .into_iter()
            .map(|constraint| open3d::garment_rules::GarmentRegionConstraint {
                region: constraint.region,
                order: constraint.order,
                min_thickness_mm: constraint.min_thickness_mm,
                max_thickness_mm: constraint.max_thickness_mm,
                min_ease_mm: constraint.min_ease_mm,
                max_ease_mm: constraint.max_ease_mm,
            })
            .collect(),
        projection_guards: request
            .rules
            .projection_guards
            .into_iter()
            .map(|guard| open3d::garment_rules::JointProjectionGuard {
                joint_region: guard.joint_region,
                forbidden_anchors: guard.forbidden_anchors,
                radius_mm: guard.radius_mm,
                reason: guard.reason,
            })
            .collect(),
    };
    let result = open3d::garment_rules::evaluate_garment_rules(&body, &pattern, &fitted, &rules).map_err(native_error)?;
    Ok(GarmentRulesResultDto {
        fasteners: result
            .fasteners
            .into_iter()
            .map(|fastener| GarmentFastenerPlacementDto {
                name: fastener.name,
                anchor: fastener.anchor,
                point: fastener.point,
                axes_x: fastener.axes[0],
                axes_y: fastener.axes[1],
                axes_z: fastener.axes[2],
            })
            .collect(),
        readings: result
            .readings
            .into_iter()
            .map(|reading| GarmentConstraintReadingDto {
                region: reading.region,
                order: reading.order,
                ease_mm: reading.ease_mm,
                thickness_mm: reading.thickness_mm,
            })
            .collect(),
    })
}

/// Fits a shared garment mesh source and returns its derived world-space vertices.
#[function(js_name = "garmentFitMesh")]
fn garment_fit_mesh(request: GarmentMeshFitRequestDto) -> Result<GarmentFittedMeshDto> {
    let family = garment_family_into_core(request.family).map_err(native_error)?;
    let body = garment_body_into_core(request.body).map_err(native_error)?;
    let pattern = garment_pattern_into_core(request.pattern).map_err(native_error)?;
    let source = open3d::garment_geometry::GarmentMeshSource {
        id: request.source.id,
        revision: request.source.revision,
        interface_version: request.source.interface_version,
        vertices: request
            .source
            .vertices
            .into_iter()
            .map(|vertex| open3d::garment_geometry::GarmentMeshVertex {
                anchor: vertex.anchor,
                region: vertex.region,
                local: vertex.local,
                order: vertex.order,
                inner: vertex.inner,
            })
            .collect(),
        triangles: request.source.triangles,
    };
    let fitted = open3d::garment_geometry::fit_garment_mesh(&family, &body, &pattern, &source).map_err(native_error)?;
    Ok(GarmentFittedMeshDto {
        pattern: fitted.pattern,
        pattern_revision: fitted.pattern_revision,
        topology: fitted.topology,
        body_revision: fitted.body_revision,
        vertices: fitted.vertices,
        triangles: fitted.triangles,
    })
}

/// Skins a fitted garment mesh with its own bone weights and world frames.
#[function(js_name = "garmentSkinMesh")]
fn garment_skin_mesh(request: GarmentSkinRequestDto) -> Result<SkinnedGarmentMeshDto> {
    let fitted = open3d::garment_geometry::FittedGarmentMesh {
        pattern: request.fitted.pattern,
        pattern_revision: request.fitted.pattern_revision,
        topology: request.fitted.topology,
        body_revision: request.fitted.body_revision,
        vertices: request.fitted.vertices,
        triangles: request.fitted.triangles,
    };
    let skin = open3d::garment_skin::GarmentSkin {
        bones: request
            .skin
            .bones
            .into_iter()
            .map(|bone| open3d::garment_skin::GarmentSkinBone {
                name: bone.name,
                bind_origin: bone.bind_origin,
                bind_axes: bone.bind_axes,
                pose_origin: bone.pose_origin,
                pose_axes: bone.pose_axes,
            })
            .collect(),
        weights: request
            .skin
            .weights
            .into_iter()
            .map(|influences| {
                influences
                    .into_iter()
                    .map(|weight| open3d::garment_skin::GarmentSkinWeight {
                        bone: weight.bone,
                        weight: weight.weight,
                    })
                    .collect()
            })
            .collect(),
    };
    let skinned = open3d::garment_skin::skin_garment_mesh(&fitted, &skin).map_err(native_error)?;
    Ok(SkinnedGarmentMeshDto {
        pattern: skinned.pattern,
        pattern_revision: skinned.pattern_revision,
        topology: skinned.topology,
        body_revision: skinned.body_revision,
        vertices: skinned.vertices,
        triangles: skinned.triangles,
        weight_sums: skinned.weight_sums,
    })
}

/// Re-derives one previously fitted garment after its body measurements changed.
#[function(js_name = "garmentRefit")]
fn garment_refit(request: GarmentRefitRequestDto) -> Result<GarmentFittedDto> {
    let family = garment_family_into_core(request.family).map_err(native_error)?;
    let body = garment_body_into_core(request.body).map_err(native_error)?;
    let pattern = garment_pattern_into_core(request.pattern).map_err(native_error)?;
    let previous = garment_fitted_into_core(request.previous);
    let fitted = open3d::garment::refit_garment(&family, &body, &pattern, &previous).map_err(native_error)?;
    Ok(garment_fitted_dto(fitted))
}

fn expression_channel_named(name: &str) -> std::result::Result<open3d::expression::ExpressionChannel, Error> {
    open3d::expression::ExpressionChannel::named(name)
}

fn expression_values_into_core(entries: Vec<ExpressionValueDto>) -> std::result::Result<std::collections::BTreeMap<open3d::expression::ExpressionChannel, f32>, Error> {
    let mut map = std::collections::BTreeMap::new();
    for entry in entries {
        map.insert(expression_channel_named(&entry.channel)?, entry.value);
    }
    Ok(map)
}

/// Resolves expression channels through manual, automatic, emotion and calibration rules.
#[function(js_name = "expressionResolve")]
fn expression_resolve(request: ExpressionResolveRequestDto) -> Result<Vec<ResolvedExpressionDto>> {
    let manual = expression_values_into_core(request.manual).map_err(native_error)?;
    let auto = expression_values_into_core(request.auto).map_err(native_error)?;
    let mut emotions = Vec::with_capacity(request.emotions.len());
    for layer in request.emotions {
        let mut policies = std::collections::BTreeMap::new();
        for entry in layer.policies {
            let channel = expression_channel_named(&entry.channel).map_err(native_error)?;
            let policy = match entry.policy.as_str() {
                "preserve" => open3d::expression::AutoPolicy::Preserve,
                "attenuate" => open3d::expression::AutoPolicy::Attenuate(
                    entry.weight.ok_or_else(|| native_error(Error::invalid_input("attenuate policy needs a weight")))?,
                ),
                "block" => open3d::expression::AutoPolicy::Block,
                other => {
                    return Err(native_error(Error::invalid_input(format!(
                        "unknown emotion policy `{other}`, expected preserve, attenuate or block"
                    ))));
                }
            };
            policies.insert(channel, policy);
        }
        let contribution = expression_values_into_core(layer.contribution).map_err(native_error)?;
        emotions.push(open3d::expression::EmotionLayer { policies, contribution });
    }
    let mut channels = std::collections::BTreeMap::new();
    for entry in request.calibration.channels {
        let channel = expression_channel_named(&entry.channel).map_err(native_error)?;
        channels.insert(
            channel,
            open3d::expression::ChannelCalibration { neutral: entry.neutral, endpoint: entry.endpoint, min: entry.min, max: entry.max },
        );
    }
    let mut forbidden = Vec::with_capacity(request.calibration.forbidden.len());
    for entry in request.calibration.forbidden {
        forbidden.push(open3d::expression::ForbiddenCombination {
            a: expression_channel_named(&entry.a).map_err(native_error)?,
            a_range: (entry.a_min, entry.a_max),
            b: expression_channel_named(&entry.b).map_err(native_error)?,
            b_range: (entry.b_min, entry.b_max),
            reason: entry.reason,
        });
    }
    let calibration = open3d::expression::ExpressionCalibration { channels, forbidden };
    let input = open3d::expression::PerformanceInput { manual, auto, emotions };
    let resolved = open3d::expression::resolve_expressions(&input, &calibration).map_err(native_error)?;
    Ok(resolved
        .channels
        .into_iter()
        .map(|(channel, answer)| ResolvedExpressionDto {
            channel: channel.name().to_owned(),
            value: answer.value,
            source: match answer.source {
                open3d::expression::ChannelSource::Manual => "manual",
                open3d::expression::ChannelSource::Auto => "auto",
                open3d::expression::ChannelSource::Emotion => "emotion",
            }
            .to_owned(),
        })
        .collect())
}

fn wardrobe_capability_into_core(dto: WardrobeCapabilityDto) -> open3d::wardrobe::Capability {
    open3d::wardrobe::Capability { id: dto.id, version: dto.version }
}

fn wardrobe_catalog_into_core(dto: WardrobeCatalogDto) -> std::result::Result<open3d::wardrobe::Catalog, Error> {
    let mut catalog = open3d::wardrobe::Catalog {
        body_capabilities: dto.body_capabilities.into_iter().map(wardrobe_capability_into_core).collect(),
        ..open3d::wardrobe::Catalog::default()
    };
    for entry in dto.body_radius_mm {
        catalog.body_radius_mm.insert(entry.name, entry.value);
    }
    for garment in dto.garments {
        let fit = match garment.fit {
            None => None,
            Some(fit) => {
                let inner_range_mm = match (fit.inner_min_mm, fit.inner_max_mm) {
                    (None, None) => None,
                    (Some(min), Some(max)) => Some((min, max)),
                    _ => {
                        return Err(Error::invalid_input(format!(
                            "wardrobe garment `{}` fit needs both inner_min_mm and inner_max_mm",
                            garment.id
                        )));
                    }
                };
                Some(open3d::wardrobe::FitSpec {
                    region: fit.region,
                    order: fit.order,
                    inner_gap_mm: fit.inner_gap_mm,
                    thickness_mm: fit.thickness_mm,
                    inner_range_mm,
                })
            }
        };
        catalog.garments.insert(
            garment.id.clone(),
            open3d::wardrobe::Garment {
                id: garment.id,
                revision: garment.revision,
                requires: garment.requires.into_iter().map(wardrobe_capability_into_core).collect(),
                provides: garment.provides.into_iter().map(wardrobe_capability_into_core).collect(),
                occupies: garment.occupies,
                blocks: garment.blocks,
                needs_free: garment.needs_free,
                covers: garment.covers,
                part: garment.part,
                variant_of: garment.variant_of,
                variant_requires: garment.variant_requires,
                alternatives: garment.alternatives,
                fit,
                deform_regions: Vec::new(),
            },
        );
    }
    for evidence in dto.evidence {
        let mut revisions = std::collections::BTreeMap::new();
        for entry in evidence.revisions {
            revisions.insert(entry.name, entry.value);
        }
        catalog.evidence.push(open3d::wardrobe::Evidence {
            items: evidence.items,
            revisions,
            actions: evidence.actions,
            regions: evidence.regions,
        });
    }
    for interaction in dto.interactions {
        catalog.interactions.push(open3d::wardrobe::InteractionRule {
            a: interaction.a,
            b: interaction.b,
            regions: interaction.regions,
            actions: interaction.actions,
        });
    }
    Ok(catalog)
}

fn wardrobe_outfit_into_core(dto: WardrobeOutfitDto) -> open3d::wardrobe::Outfit {
    open3d::wardrobe::Outfit {
        worn: dto.worn.into_iter().collect(),
        variants: dto.variants.into_iter().map(|entry| (entry.name, entry.value)).collect(),
        locked: dto.locked.into_iter().collect(),
    }
}

fn wardrobe_outfit_dto(outfit: open3d::wardrobe::Outfit) -> WardrobeOutfitDto {
    let mut variants: Vec<WardrobeEntryDto> = outfit.variants.into_iter().map(|(name, value)| WardrobeEntryDto { name, value }).collect();
    variants.sort_by(|a, b| a.name.cmp(&b.name));
    WardrobeOutfitDto { worn: outfit.worn.into_iter().collect(), variants, locked: outfit.locked.into_iter().collect() }
}

fn wardrobe_status_name(status: open3d::wardrobe::WearStatus) -> String {
    status.name().to_owned()
}

fn wardrobe_diagnostic_dto(diagnostic: open3d::wardrobe::WardrobeDiagnostic) -> WardrobeDiagnosticDto {
    let (range_min, range_max) = match diagnostic.range_mm {
        Some((min, max)) => (Some(min), Some(max)),
        None => (None, None),
    };
    WardrobeDiagnosticDto {
        status: wardrobe_status_name(diagnostic.status),
        code: diagnostic.code,
        items: diagnostic.items,
        region: diagnostic.region,
        capability: diagnostic.capability,
        version: diagnostic.version,
        actions: diagnostic.actions,
        range_min,
        range_max,
        actual_mm: diagnostic.actual_mm,
        alternatives: diagnostic.alternatives,
        locked_by: diagnostic.locked_by,
        message: diagnostic.message,
    }
}

fn wardrobe_report_dto(report: open3d::wardrobe::OutfitReport) -> WardrobeReportDto {
    let mut envelopes: Vec<WardrobeNumberEntryDto> =
        report.envelopes_mm.into_iter().map(|(name, value)| WardrobeNumberEntryDto { name, value }).collect();
    envelopes.sort_by(|a, b| a.name.cmp(&b.name));
    WardrobeReportDto {
        status: wardrobe_status_name(report.status),
        active: report.active,
        diagnostics: report.diagnostics.into_iter().map(wardrobe_diagnostic_dto).collect(),
        envelopes_mm: envelopes,
        hidden_regions: report.hidden_regions,
        covered_regions: report.covered_regions,
    }
}

/// Evaluates one outfit over a capability catalog.
#[function(js_name = "wardrobeEvaluate")]
fn wardrobe_evaluate(request: WardrobeEvaluateRequestDto) -> Result<WardrobeReportDto> {
    let catalog = wardrobe_catalog_into_core(request.catalog).map_err(native_error)?;
    let outfit = wardrobe_outfit_into_core(request.outfit);
    let report = open3d::wardrobe::evaluate_outfit(&outfit, &catalog).map_err(native_error)?;
    Ok(wardrobe_report_dto(report))
}

/// Applies one outfit change atomically and reports whether it was published.
#[function(js_name = "wardrobeApply")]
fn wardrobe_apply(request: WardrobeApplyRequestDto) -> Result<WardrobeCommitDto> {
    let catalog = wardrobe_catalog_into_core(request.catalog).map_err(native_error)?;
    let current = wardrobe_outfit_into_core(request.current);
    let change = request.change;
    let commit = open3d::wardrobe::apply_outfit(&current, &catalog, |next| {
        for item in change.unwear {
            next.worn.remove(&item);
        }
        for item in change.wear {
            next.worn.insert(item);
        }
        for entry in change.variants {
            next.variants.insert(entry.name, entry.value);
        }
        for base in change.clear_variants {
            next.variants.remove(&base);
        }
        for item in change.unlock {
            next.locked.remove(&item);
        }
        for item in change.lock {
            next.locked.insert(item);
        }
    })
    .map_err(native_error)?;
    Ok(WardrobeCommitDto {
        accepted: commit.accepted,
        status: wardrobe_status_name(commit.status),
        undo_steps: u32::from(commit.undo_steps),
        diagnostics: commit.diagnostics.into_iter().map(wardrobe_diagnostic_dto).collect(),
        outfit: wardrobe_outfit_dto(commit.outfit),
        report: wardrobe_report_dto(commit.report),
    })
}

fn local_chain_into_core(chain: LocalChainDto) -> open3d::local_chain::LocalChain {
    open3d::local_chain::LocalChain {
        owner: chain.owner,
        capability: chain.capability,
        version: chain.version,
        parent_joint: chain.parent_joint,
        joints: chain
            .joints
            .into_iter()
            .map(|joint| open3d::local_chain::ChainJoint {
                name: joint.name,
                parent: joint.parent,
                head: joint.head,
                tail: joint.tail,
                up: joint.up,
            })
            .collect(),
    }
}

fn local_chain_dto(chain: &open3d::local_chain::LocalChain) -> LocalChainDto {
    LocalChainDto {
        owner: chain.owner.clone(),
        capability: chain.capability.clone(),
        version: chain.version,
        parent_joint: chain.parent_joint.clone(),
        joints: chain
            .joints
            .iter()
            .map(|joint| LocalChainJointDto {
                name: joint.name.clone(),
                parent: joint.parent.clone(),
                head: joint.head,
                tail: joint.tail,
                up: joint.up,
            })
            .collect(),
    }
}

fn local_chain_track_into_core(track: LocalChainTrackDto) -> open3d::local_chain::LocalActionTrack {
    open3d::local_chain::LocalActionTrack {
        owner: track.owner,
        capability: track.capability,
        version: track.version,
        joint: track.joint,
        keys: track
            .keys
            .into_iter()
            .map(|key| open3d::local_chain::LocalActionKey { frame: key.frame, degrees: key.degrees })
            .collect(),
    }
}

fn local_chain_state_into_core(dto: LocalChainStateDto) -> std::result::Result<open3d::local_chain::LocalChainState, Error> {
    let main_joints = dto
        .main_joints
        .into_iter()
        .map(|joint| open3d::local_chain::MainJoint {
            name: joint.name,
            parent: joint.parent,
            head: joint.head,
            tail: joint.tail,
            up: joint.up,
        })
        .collect();
    let mut state = open3d::local_chain::LocalChainState::new(main_joints)?;
    for chain in dto.attached {
        state.attach(local_chain_into_core(chain))?;
    }
    for track in dto.tracks {
        state.upsert_track(local_chain_track_into_core(track))?;
    }
    Ok(state)
}

fn local_chain_state_dto(state: &open3d::local_chain::LocalChainState) -> LocalChainStateDto {
    LocalChainStateDto {
        main_joints: state
            .main_joints()
            .iter()
            .map(|joint| LocalChainMainJointDto {
                name: joint.name.clone(),
                parent: joint.parent.clone(),
                head: joint.head,
                tail: joint.tail,
                up: joint.up,
            })
            .collect(),
        attached: state.attached().values().map(local_chain_dto).collect(),
        tracks: state
            .tracks()
            .iter()
            .map(|track| LocalChainTrackDto {
                owner: track.owner.clone(),
                capability: track.capability.clone(),
                version: track.version,
                joint: track.joint.clone(),
                keys: track.keys.iter().map(|key| LocalChainKeyDto { frame: key.frame, degrees: key.degrees }).collect(),
            })
            .collect(),
    }
}

fn local_chain_resolved_dto(resolved: open3d::local_chain::ResolvedLocalSkeleton) -> LocalChainResolvedDto {
    LocalChainResolvedDto {
        main_count: resolved.main_count as u32,
        joints: resolved
            .joints
            .into_iter()
            .map(|joint| LocalChainResolvedJointDto {
                index: joint.index as u32,
                name: joint.name,
                local_name: joint.local_name,
                owner: joint.owner,
                parent: joint.parent,
                head: joint.head,
                tail: joint.tail,
                up: joint.up,
            })
            .collect(),
        active_tracks: resolved.active_tracks,
        dormant_tracks: resolved.dormant_tracks,
    }
}

/// Resolves main and attachment local joints and reports active or sleeping tracks.
#[function(js_name = "localChainResolve")]
fn local_chain_resolve(state: LocalChainStateDto) -> Result<LocalChainResolvedDto> {
    let state = local_chain_state_into_core(state).map_err(native_error)?;
    let resolved = state.resolve().map_err(native_error)?;
    Ok(local_chain_resolved_dto(resolved))
}

/// Applies one local chain attach, detach or track write and answers the next state.
#[function(js_name = "localChainApply")]
fn local_chain_apply(request: LocalChainApplyRequestDto) -> Result<LocalChainApplyDto> {
    let mut state = local_chain_state_into_core(request.state).map_err(native_error)?;
    let changed;
    let mut removed_joints = Vec::new();
    match request.operation {
        LocalChainOperationDto::Attach { chain } => {
            let report = state.attach(local_chain_into_core(chain)).map_err(native_error)?;
            changed = report.changed;
        }
        LocalChainOperationDto::Detach { owner } => {
            let report = state.detach(&owner).map_err(native_error)?;
            changed = report.changed;
            removed_joints = report.removed_joints;
        }
        LocalChainOperationDto::UpsertTrack { track } => {
            state.upsert_track(local_chain_track_into_core(track)).map_err(native_error)?;
            changed = true;
        }
    }
    let resolved = state.resolve().map_err(native_error)?;
    Ok(LocalChainApplyDto {
        state: local_chain_state_dto(&state),
        changed,
        removed_joints,
        active_tracks: resolved.active_tracks,
        dormant_tracks: resolved.dormant_tracks,
    })
}

/// Reports what changed between two document revisions.
#[function(js_name = "docDiff")]
fn doc_diff(before: String, after: String) -> Result<ChangeSetDto> {
    let (changes, styling) = doc::diff_report(&before, &after).map_err(native_error)?;
    Ok(change_set_dto(changes, styling))
}

/// Gives restored content a newer revision and answers the canonical text.
#[function(js_name = "docStamp")]
fn doc_stamp(document: String, request: Option<StampDto>) -> Result<String> {
    let revision = request.map(|request| request.revision).unwrap_or(0);
    doc::stamp_typed(&document, revision).map_err(native_error)
}

/// Ids, names, counts, previews and world bounds of a document.
#[function(js_name = "docSummary")]
fn doc_summary(document: String) -> Result<DocumentSummaryDto> {
    let result = doc::summary_typed(&document).map_err(native_error)?;
    Ok(DocumentSummaryDto {
        schema: result.schema,
        revision: result.revision,
        counts: DocumentCountsDto {
            definitions: result.counts.definitions,
            objects: result.counts.objects,
            visible_objects: result.counts.visible_objects,
            vertices: result.counts.vertices,
            faces: result.counts.faces,
            materials: result.counts.materials,
            textures: result.counts.textures,
            clips: result.counts.clips,
            joints: result.counts.joints,
        },
        previews: result
            .previews
            .into_iter()
            .map(|preview| MeshSummaryDto {
                definition: preview.definition,
                name: preview.name,
                vertices: preview.vertices,
                faces: preview.faces,
                bounds: BoundsDto { min: preview.bounds.min, max: preview.bounds.max },
                groups: preview.groups,
                uv_corners: preview.uv_corners,
                seams: preview.seams,
                modifiers: preview.modifiers,
                evaluated_faces: preview.evaluated_faces,
                evaluated_vertices: preview.evaluated_vertices,
                stack_ok: preview.stack_ok,
                skinned: preview.skinned,
                weighted_vertices: preview.weighted_vertices,
                morphs: preview.morphs,
            })
            .collect(),
        materials: result
            .materials
            .into_iter()
            .map(|slot| MaterialSummaryDto {
                name: slot.name,
                color: slot.color,
                texture: slot.texture,
                normal_texture: slot.normal_texture,
                metallic_roughness_texture: slot.metallic_roughness_texture,
            })
            .collect(),
        clips: result.clips,
        objects: result
            .objects
            .into_iter()
            .map(|object| ObjectSummaryDto {
                id: object.id,
                name: object.name,
                definition: object.definition,
                visible: object.visible,
                material_overrides: object
                    .material_overrides
                    .into_iter()
                    .map(|entry| MaterialOverrideDto { slot: entry.slot, material: entry.material })
                    .collect(),
                world_bounds: Nullable(object.world_bounds.map(|bounds| BoundsDto { min: bounds.min, max: bounds.max })),
            })
            .collect(),
        models: result.models.into_iter().map(model_record_dto).collect(),
        world_bounds: BoundsDto { min: result.world_bounds.min, max: result.world_bounds.max },
    })
}

/// Measured topology of one definition, or of every definition.
#[function(js_name = "docDiagnose")]
fn doc_diagnose(document: String, request: Option<DiagnoseRequestDto>) -> Result<DiagnoseResultDto> {
    let request = request.unwrap_or_default();
    let options = doc::DiagnoseOptions { definition: request.definition, tolerance: request.tolerance, stage: request.stage };
    let result = doc::diagnose_typed(&document, &options).map_err(native_error)?;
    Ok(DiagnoseResultDto {
        tolerance: result.tolerance,
        closed: result.closed,
        meshes: result
            .meshes
            .into_iter()
            .map(|mesh| MeshDiagnosisDto {
                definition: mesh.definition,
                name: mesh.name,
                stage: mesh.stage,
                modifiers: mesh.modifiers,
                closed: mesh.closed,
                boundary_edges: mesh.boundary_edges.into_iter().map(|edge| DiagnosedEdgeDto { a: edge.a, b: edge.b }).collect(),
                non_manifold_edges: mesh.non_manifold_edges.into_iter().map(|edge| DiagnosedEdgeDto { a: edge.a, b: edge.b }).collect(),
                degenerate_faces: mesh.degenerate_faces,
                duplicate_vertices: mesh.duplicate_vertices,
                dangling_faces: mesh.dangling_faces,
                surface_area: mesh.surface_area,
                signed_volume: mesh.signed_volume,
                bounds: BoundsDto { min: mesh.bounds_min, max: mesh.bounds_max },
            })
            .collect(),
    })
}

/// Lists the live vertices of one definition, so a host can bind weights by id.
#[function(js_name = "docVertices")]
fn doc_vertices(document: String, request: VerticesRequestDto) -> Result<VerticesResultDto> {
    let result = doc::vertices_typed(&document, request.definition).map_err(native_error)?;
    Ok(VerticesResultDto {
        definition: result.definition,
        vertices: result.vertices.into_iter().map(|vertex| VertexDto { id: vertex.id, position: vertex.position }).collect(),
    })
}

/// Static OBJ text of one definition, or of every visible placement merged.
#[function(js_name = "docExportObj")]
fn doc_export_obj(document: String, request: Option<ExportObjRequestDto>) -> Result<String> {
    let request = request
        .map(|request| doc::ExportObjRequest {
            definition: request.definition,
            name: request.name,
            precision: request.precision,
            stage: request.stage,
        })
        .unwrap_or_default();
    doc::export_obj_typed(&document, &request).map_err(native_error)
}

/// Evaluates the document at one instant and answers joints, morphs, placements
/// and deformed world-space vertices.
#[function(js_name = "docEvaluate")]
fn doc_evaluate(document: String, request: Option<EvaluateRequestDto>) -> Result<EvaluationDto> {
    let request = request.unwrap_or_default();
    let options = doc::EvaluateOptions {
        pose: request.pose.map(pose_into_core),
        clip: request.clip.map(|clip| review::RenderClip { fps: clip.fps, name: clip.name, frame: clip.frame }),
        fps: request.fps,
    };
    let result = doc::evaluate_typed(&document, &options).map_err(native_error)?;
    Ok(EvaluationDto {
        revision: result.revision,
        frame: Nullable(result.frame),
        fps: result.fps,
        time_seconds: Nullable(result.time_seconds),
        joints: result
            .joints
            .into_iter()
            .map(|joint| EvaluatedJointDto {
                name: joint.name,
                parent: Nullable(joint.parent),
                head: joint.head,
                tail: joint.tail,
                length: joint.length,
                rotation: joint.rotation,
                translation: joint.translation,
                world: joint.world,
            })
            .collect(),
        morphs: result
            .morphs
            .into_iter()
            .map(|morph| EvaluatedMorphDto { definition: morph.definition, morph: morph.morph, weight: morph.weight })
            .collect(),
        materials: result
            .materials
            .into_iter()
            .map(|slot| MaterialSummaryDto {
                name: slot.name,
                color: slot.color,
                texture: slot.texture,
                normal_texture: slot.normal_texture,
                metallic_roughness_texture: slot.metallic_roughness_texture,
            })
            .collect(),
        objects: result
            .objects
            .into_iter()
            .map(|object| EvaluatedObjectDto {
                id: object.id,
                name: object.name,
                source_definition: object.source_definition,
                visible: object.visible,
                definition: object.definition,
                transform: object.transform,
                offset: object.offset,
                vertices: object.vertices.map(|vertices| {
                    vertices.into_iter().map(|vertex| VertexDto { id: vertex.id, position: vertex.position }).collect()
                }),
            })
            .collect(),
    })
}

/// Checks the document at rest and at one instant; answers the health report.
#[function(js_name = "docCheck")]
fn doc_check(document: String, request: Option<CheckRequestDto>) -> Result<CheckReportDto> {
    let options = check_request_into_core(request.unwrap_or_default());
    let report = doc::check_typed(&document, &options).map_err(native_error)?;
    Ok(check_report_dto(report))
}

/// Renders the document through one camera and answers the passes as PNG bytes.
///
/// The request and the result are typed: the JavaScript projection maps
/// `verticalSize`, `coveredPixels` and pass bytes at this boundary, and the
/// core receives native camera and review option values.
#[function(js_name = "docRender")]
fn doc_render(document: String, request: RenderRequestDto) -> Result<RenderResultDto> {
    let mut request = request;
    let input = request.observation.take();
    let backend = input.as_ref().and_then(|value| value.backend.as_deref());
    let hardware = matches!(backend, Some("gpu"));
    if !hardware && backend.is_some() {
        return Err(native_error(Error::invalid_input("only backend \"gpu\" is a supported observation backend")));
    }
    let mut look = match input.as_ref().and_then(|value| value.look.clone()) {
        Some(dto) => Some(dto.into_core()?),
        None => None,
    };
    if let Some(rig) = input.as_ref().and_then(|value| value.studio.clone()) {
        if !hardware {
            return Err(native_error(Error::invalid_input("studio lighting is a hardware observation")));
        }
        if look.is_none() {
            look = Some(review::RenderLook::preset(None, 1).map_err(native_error)?);
        }
        let look = look.as_mut().unwrap_or_else(|| unreachable!("look was just resolved"));
        look.light_extent = rig.light_extent.unwrap_or(look.light_extent);
        look.key_strength = rig.key_strength.unwrap_or(look.key_strength);
        look.environment = rig.environment.unwrap_or(look.environment);
        look.shadows = rig.shadows.unwrap_or(look.shadows);
    }
    if let Some(name) = input.as_ref().and_then(|value| value.diagnostic.clone()) {
        if !hardware {
            return Err(native_error(Error::invalid_input("diagnostic output is a hardware observation")));
        }
        let index = match name.as_str() {
            "source-color" => 1,
            "base-color" => 2,
            "normal" => 3,
            "direct-diffuse" => 4,
            "indirect-diffuse" => 5,
            "broad-specular" => 6,
            "narrow-specular" => 7,
            "environment-specular" => 8,
            "visibility" => 9,
            "region-weight" => 10,
            "linear-hdr" => 11,
            "diffuse-normal" => 12,
            other => return Err(native_error(Error::invalid_input(format!("unknown GPU render diagnostic `{other}`")))),
        };
        if look.is_none() {
            look = Some(review::RenderLook::preset(None, 2).map_err(native_error)?);
        }
        look.as_mut().unwrap_or_else(|| unreachable!("look was just resolved")).diagnostic = index;
    }
    let gain = input.as_ref().and_then(|value| value.specular_scale);
    let samples = input.as_ref().and_then(|value| value.samples);
    if let Some(look) = look.as_mut() {
        if let Some(gain) = gain {
            look.specular_scale = gain;
        }
    } else if let Some(gain) = gain {
        if !hardware {
            return Err(native_error(Error::invalid_input("specular scale is applied through a render look")));
        }
        let mut base = review::RenderLook::preset(None, 1).map_err(native_error)?;
        base.specular_scale = gain;
        look = Some(base);
    }
    if !hardware && (samples.is_some() || look.is_some()) {
        return Err(native_error(Error::invalid_input("samples and look require backend \"gpu\"")));
    }
    if hardware {
        let look = match look {
            Some(look) => look,
            None => review::RenderLook::preset(None, 1).map_err(native_error)?,
        };
        if request.passes.as_ref().is_none_or(|passes| passes.is_empty()) {
            request.passes = Some(vec![review::pass_name(look.kind.pass()).to_owned()]);
        }
        let core = into_render_request(request)?;
        let render = review::render_gpu(&document, &core, samples.unwrap_or(4), look).map_err(native_error)?;
        let evidence = render.evidence;
        let mut dto = render_result_dto(render.image);
        dto.linear_rgba16f = render.linear_rgba16f.map(Bytes);
        dto.gpu = Some(GpuEvidenceDto {
            adapter: evidence.adapter,
            samples: evidence.samples,
            draws: evidence.draws,
            gpu_micros: evidence.gpu_micros,
            stages: evidence.stages,
            readback_bytes: evidence.readback_bytes,
            layers: evidence.layers,
            hdr: evidence.hdr,
            peak: evidence.peak,
            over_one: evidence.over_one,
            prepare_ms: evidence.prepare_ms,
            submit_ms: evidence.submit_ms,
            display_ms: evidence.display_ms,
            png_ms: evidence.png_ms,
        });
        return Ok(dto);
    }
    let core = into_render_request(request)?;
    let result = review::render_typed(&document, &core).map_err(native_error)?;
    Ok(render_result_dto(result))
}

/// Picks the frontmost surface at one pixel of the rendered frame.
#[function(js_name = "docPick")]
fn doc_pick(document: String, request: PickRequestDto) -> Result<PickResultDto> {
    let request = into_pick_request(request)?;
    let result = review::pick_typed(&document, &request).map_err(native_error)?;
    Ok(pick_result_dto(result))
}

/// Poses a declared skeleton and answers each joint's head, tail and length.
#[function(js_name = "skeletalAnimationPose")]
fn skeletal_animation_pose(request: PoseDto) -> Result<PoseResultDto> {
    let pose = pose_into_core(request);
    let result = skeletal_animation::pose_typed(&pose.skeleton, pose.clamp).map_err(native_error)?;
    Ok(PoseResultDto {
        joints: result
            .joints
            .into_iter()
            .map(|joint| PosedJointDto { name: joint.name, head: joint.head, tail: joint.tail, length: joint.length })
            .collect(),
        clamped: result.clamped,
    })
}

/// Deforms local positions with linear blend skinning under one pose.
#[function(js_name = "skeletalAnimationDeform")]
fn skeletal_animation_deform(request: DeformRequestDto) -> Result<DeformResultDto> {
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
    let result = skeletal_animation::deform_typed(&skeleton, clamp, node, &request.positions, &influences).map_err(native_error)?;
    Ok(DeformResultDto { positions: result.positions })
}

/// Deforms positions with skinning and joint-angle driven pose correctives.
#[function(js_name = "skeletalAnimationDeformWithCorrectives")]
fn skeletal_animation_deform_with_correctives(request: DeformRequestDto) -> Result<CorrectedDeformResultDto> {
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
    let mut correctives = Vec::new();
    for corrective in request.correctives.unwrap_or_default() {
        let space = match corrective.space.as_str() {
            "bind" => skeletal_animation::PoseCorrectiveSpace::Bind,
            "pose" => skeletal_animation::PoseCorrectiveSpace::Pose,
            other => return Err(native_error(Error::invalid_input(format!(
                "pose corrective `{}` has unknown space `{other}`; expected bind or pose",
                corrective.name
            )))),
        };
        correctives.push(skeletal_animation::PoseCorrectiveDeclaration {
            name: corrective.name,
            joint: corrective.joint,
            axis: corrective.axis,
            space,
            curve: corrective
                .curve
                .into_iter()
                .map(|key| skeletal_animation::PoseCorrectiveKey { degrees: key.degrees, weight: key.weight })
                .collect(),
            deltas: corrective.deltas,
        });
    }
    let result = skeletal_animation::deform_with_correctives_typed(
        &skeleton,
        clamp,
        node,
        &request.positions,
        &influences,
        &correctives,
    )
    .map_err(native_error)?;
    Ok(CorrectedDeformResultDto {
        positions: result.positions,
        correctives: result
            .correctives
            .into_iter()
            .map(|item| CorrectiveWeightDto { name: item.name, weight: item.weight })
            .collect(),
    })
}

fn deform_scope_from(value: &str) -> Result<deform_library::DeformScope> {
    match value {
        "body-proportion" => Ok(deform_library::DeformScope::BodyProportion),
        "identity" => Ok(deform_library::DeformScope::Identity),
        "expression-calibration" => Ok(deform_library::DeformScope::ExpressionCalibration),
        "performance" => Ok(deform_library::DeformScope::Performance),
        other => Err(native_error(Error::invalid_input(format!(
            "unknown deform scope `{other}`; expected body-proportion, identity, expression-calibration or performance"
        )))),
    }
}

/// Evaluates a signed-end shape deformation library under scope separation and limits.
#[function(js_name = "deformLibraryEvaluate")]
fn deform_library_evaluate(library: DeformLibraryDto, settings: Vec<DeformSettingDto>) -> Result<DeformEvaluationDto> {
    let mut parameters = Vec::new();
    for parameter in library.parameters {
        parameters.push(deform_library::DeformParameter {
            name: parameter.name,
            unit: parameter.unit,
            scope: deform_scope_from(&parameter.scope)?,
            range: parameter.range,
            default: parameter.default,
            positive: parameter.positive,
            negative: parameter.negative,
            source_to_render: parameter.source_to_render,
        });
    }
    let typed = deform_library::DeformLibrary {
        name: library.name,
        render_vertex_count: library.render_vertex_count,
        parameters,
        joint_limits: library
            .joint_limits
            .unwrap_or_default()
            .into_iter()
            .map(|limit| deform_library::DeformJointLimit {
                a: limit.a,
                b: limit.b,
                min_sum: limit.min_sum,
                max_sum: limit.max_sum,
            })
            .collect(),
        locked_vertices: library.locked_vertices.unwrap_or_default(),
    };
    let settings: Vec<deform_library::DeformSetting> = settings
        .into_iter()
        .map(|setting| deform_library::DeformSetting { name: setting.name, value: setting.value })
        .collect();
    let result = deform_library::evaluate_deform_library(&typed, &settings).map_err(native_error)?;
    Ok(DeformEvaluationDto {
        deltas: result.deltas,
        by_scope: result
            .by_scope
            .into_iter()
            .map(|scope| DeformScopeDeltasDto { scope: scope.scope.name().to_owned(), deltas: scope.deltas })
            .collect(),
        parameters: result
            .parameters
            .into_iter()
            .map(|parameter| EvaluatedDeformParameterDto {
                name: parameter.name,
                scope: parameter.scope.name().to_owned(),
                value: parameter.value,
                active: parameter.active,
            })
            .collect(),
        locked_vertices: result.locked_vertices,
    })
}

/// Reads the saved project deformation library, readings and evaluation from canonical text.
#[function(js_name = "deformLibraryRead")]
fn deform_library_read(document: String) -> Result<Option<String>> {
    let styled = open3d::document::decode_styled(&document).map_err(native_error)?;
    let Some(deform) = styled.construction.deform else {
        return Ok(None);
    };
    let evaluation = deform_library::evaluate_project_deform(&deform).map_err(native_error)?;
    Ok(Some(
        serde_json::json!({
            "library": deform.library,
            "settings": deform_library::project_deform_settings(&deform),
            "values": deform.values,
            "evaluation": evaluation,
        })
        .to_string(),
    ))
}

/// Solves a two-bone chain and reports the shortfall instead of stretching.
#[function(js_name = "skeletalAnimationInverseKinematics")]
fn skeletal_animation_inverse_kinematics(request: IkRequestDto) -> Result<IkSolutionDto> {
    let typed = skeletal_animation::InverseKinematicsRequest {
        head: request.head,
        joint: request.joint,
        end: request.end,
        target: request.target,
        pole: request.pole,
    };
    let solution = skeletal_animation::ik_typed(&typed).map_err(native_error)?;
    Ok(IkSolutionDto { elbow: solution.elbow, effector: solution.effector, reached: solution.reached, residual: solution.residual })
}

/// Samples a keyed clip at one frame and answers the turns a pose can take.
#[function(js_name = "skeletalAnimationSample")]
fn skeletal_animation_sample(request: SampleRequestDto) -> Result<SampleResultDto> {
    let clip = clip_into_core(request.clip)?;
    let frame = request.frame;
    let clamp = request.clamp.unwrap_or(true);
    let skeleton = skeleton_from(request.joints, None, None);
    let result = skeletal_animation::sample_typed(&skeleton.joints, &clip, frame, clamp).map_err(native_error)?;
    Ok(SampleResultDto {
        rotations: result
            .rotations
            .into_iter()
            .map(|rotation| SampledRotationDto { joint: rotation.joint, axis: rotation.axis, degrees: rotation.degrees })
            .collect(),
        clamped: result.clamped,
        frame: result.frame,
        length: result.length,
        loop_mode: clip::loop_mode_name(result.loop_mode).to_owned(),
    })
}

/// Transforms a batch of points and directions by one rigid frame.
#[function(js_name = "transformRigid")]
fn transform_rigid(request: TransformRigidRequestDto) -> Result<TransformRigidResultDto> {
    let typed = rigid::TransformRequest {
        frame: request.frame.into_core(),
        points: request.points.unwrap_or_default(),
        vectors: request.vectors.unwrap_or_default(),
    };
    let result = rigid::transform(&typed).map_err(native_error)?;
    Ok(TransformRigidResultDto { points: result.points, vectors: result.vectors })
}

/// Builds a unit quaternion from an axis and a turn in degrees.
#[function(js_name = "rotationFromAxisAngle")]
fn rotation_from_axis_angle(axis: [f32; 3], degrees: f32) -> Result<[f32; 4]> {
    rigid::rotation_from_axis_angle(axis, degrees).map_err(native_error)
}

/// Composes an outer rigid frame with a batch of inner frames.
#[function(js_name = "composeRigid")]
fn compose_rigid(request: ComposeRigidRequestDto) -> Result<ComposeRigidResultDto> {
    let typed = rigid::ComposeRequest {
        outer: request.outer.into_core(),
        inners: request.inners.unwrap_or_default().into_iter().map(RigidFrameDto::into_core).collect(),
    };
    let result = rigid::compose(&typed).map_err(native_error)?;
    Ok(ComposeRigidResultDto { frames: result.frames.into_iter().map(RigidFrameDto::from_core).collect() })
}

/// Writes the visible scene as one binary glTF and answers `{ bytes, glb }`.
#[function(js_name = "docExportGlb")]
fn doc_export_glb(document: String, request: Option<GlbOptionsDto>) -> Result<GlbExportDto> {
    let request = request.unwrap_or_default();
    let animations =
        request.animations.unwrap_or_default().into_iter().map(clip_into_core).collect::<Result<Vec<_>>>()?;
    let options = doc::GlbOptions {
        generator: request.generator,
        fps: request.fps.unwrap_or(24.0),
        animations,
        clips: request.clips.unwrap_or_default(),
    };
    let result = doc::export_glb_typed(&document, &options).map_err(native_error)?;
    Ok(GlbExportDto {
        bytes: result.glb.len(),
        glb: Bytes(result.glb),
        losses: result
            .losses
            .into_iter()
            .map(|entry| GlbLossDto {
                code: entry.code,
                disposition: entry.disposition.name().to_owned(),
                target: entry.target,
                detail: entry.detail,
            })
            .collect(),
    })
}

/// Writes the visible scene as one static format and answers bytes, resources and losses.
#[function(js_name = "docExportStatic")]
fn doc_export_static(document: String, format: String) -> Result<StaticExportDto> {
    let format = doc::StaticExportFormat::parse(&format).map_err(native_error)?;
    let result = doc::export_static_typed(&document, format).map_err(native_error)?;
    Ok(StaticExportDto {
        format: result.format.name().to_owned(),
        bytes: result.bytes.len(),
        data: Bytes(result.bytes),
        resources: result
            .resources
            .into_iter()
            .map(|(path, data)| StaticExportResourceDto { path, data: Bytes(data) })
            .collect(),
        losses: result
            .losses
            .into_iter()
            .map(|loss| StaticExportLossDto { code: loss.code, target: loss.target, detail: loss.detail })
            .collect(),
    })
}

/// Counts and warnings of one imported asset.
#[object]
struct ImportReportDto {
    definitions: usize,
    objects: usize,
    materials: usize,
    vertices: usize,
    faces: usize,
    uv_corners: usize,
    joints: usize,
    textures: usize,
    animations: usize,
    warnings: Vec<String>,
}

/// One external resource referenced by a glTF `uri`.
#[object(deny_unknown_fields)]
struct ImportResourceDto {
    path: String,
    bytes: Bytes,
}

/// One attributed PMX loss or unevaluated shortfall.
#[object]
struct PmxLossEntryDto {
    code: String,
    message: String,
    segment: Option<String>,
    resource_uri: Option<String>,
    soft: bool,
}

/// A section present in the PMX but not evaluated in this static stage.
#[object]
struct PmxUnevaluatedDto {
    name: String,
    declared_count: i32,
    reason: String,
}

/// Retained source values for one PMX material.
#[object]
struct PmxMaterialSummaryDto {
    source_index: u32,
    name_local: String,
    name_universal: String,
    diffuse: [f32; 4],
    specular: [f32; 3],
    specular_power: f32,
    ambient: [f32; 3],
    flags: u8,
    double_sided: bool,
    edge_color: [f32; 4],
    edge_size: f32,
    main_texture: i32,
    sphere_texture: i32,
    sphere_mode: String,
    toon_mode: String,
    toon_texture: i32,
    shared_toon: i32,
    comment: String,
    face_count: i32,
}

/// A referenced texture and its resolution status.
#[object]
struct PmxTextureSummaryDto {
    source_index: u32,
    stored_path: String,
    normalized_uri: String,
    format: String,
    resolved: bool,
}

/// Stable source-index mapping carried through save/re-open.
#[object]
struct PmxSourceMappingDto {
    vertices: Vec<u32>,
    materials: Vec<u32>,
    faces: Vec<u32>,
    textures: Vec<u32>,
}

/// Retained source facts for one PMX bone.
#[object]
struct PmxBoneSummaryDto {
    source_index: u32,
    name_local: String,
    name_universal: String,
    parent: i64,
    layer: i32,
    has_ik: bool,
    has_inherit: bool,
}

/// Retained source facts for one PMX morph entry list.
#[object]
struct PmxMorphSummaryDto {
    source_index: u32,
    name_local: String,
    kind: String,
    entry_count: i32,
}

/// Retained source facts for one PMX rigid body.
#[object]
struct PmxRigidSummaryDto {
    source_index: u32,
    name_local: String,
    shape: String,
    mass: f32,
    follow: String,
}

/// Retained source facts for one PMX joint.
#[object]
struct PmxJointSummaryDto {
    source_index: u32,
    name_local: String,
    rigid_a: i64,
    rigid_b: i64,
    joint_type: String,
}

/// Retained source facts for one PMX display frame.
#[object]
struct PmxFrameSummaryDto {
    source_index: u32,
    name_local: String,
    entry_count: i32,
}

/// Structured PMX import report attached to a PMX import.
#[object]
struct PmxImportReportDto {
    complete: bool,
    version: f32,
    version_partial: bool,
    soft_entries: Vec<PmxLossEntryDto>,
    fatal_entries: Vec<PmxLossEntryDto>,
    unevaluated: Vec<PmxUnevaluatedDto>,
    undecodable_formats: Vec<String>,
    materials: Vec<PmxMaterialSummaryDto>,
    textures: Vec<PmxTextureSummaryDto>,
    bones: Vec<PmxBoneSummaryDto>,
    morphs: Vec<PmxMorphSummaryDto>,
    rigid_bodies: Vec<PmxRigidSummaryDto>,
    joints: Vec<PmxJointSummaryDto>,
    display_frames: Vec<PmxFrameSummaryDto>,
    soft_body_count: i32,
    soft_body_state: String,
    mapping: PmxSourceMappingDto,
}

fn pmx_loss_entry_dto(entry: &doc::PmxLossEntry) -> PmxLossEntryDto {
    PmxLossEntryDto {
        code: entry.code.clone(),
        message: entry.message.clone(),
        segment: entry.segment.clone(),
        resource_uri: entry.resource_uri.clone(),
        soft: entry.soft,
    }
}

fn pmx_material_dto(material: &doc::PmxMaterialSummary) -> PmxMaterialSummaryDto {
    PmxMaterialSummaryDto {
        source_index: material.source_index,
        name_local: material.name_local.clone(),
        name_universal: material.name_universal.clone(),
        diffuse: material.diffuse,
        specular: material.specular,
        specular_power: material.specular_power,
        ambient: material.ambient,
        flags: material.flags,
        double_sided: material.double_sided,
        edge_color: material.edge_color,
        edge_size: material.edge_size,
        main_texture: material.main_texture as i32,
        sphere_texture: material.sphere_texture as i32,
        sphere_mode: material.sphere_mode.clone(),
        toon_mode: material.toon_mode.clone(),
        toon_texture: material.toon_texture as i32,
        shared_toon: material.shared_toon as i32,
        comment: material.comment.clone(),
        face_count: material.face_count,
    }
}

fn pmx_report_dto(report: &doc::PmxImportReport) -> PmxImportReportDto {
    PmxImportReportDto {
        complete: report.complete,
        version: report.version,
        version_partial: report.version_partial,
        soft_entries: report.soft_entries.iter().map(pmx_loss_entry_dto).collect(),
        fatal_entries: report.fatal_entries.iter().map(pmx_loss_entry_dto).collect(),
        unevaluated: report
            .unevaluated
            .iter()
            .map(|section| PmxUnevaluatedDto { name: section.name.clone(), declared_count: section.declared_count as i32, reason: section.reason.clone() })
            .collect(),
        undecodable_formats: report.undecodable_formats.clone(),
        materials: report.materials.iter().map(pmx_material_dto).collect(),
        textures: report
            .textures
            .iter()
            .map(|texture| PmxTextureSummaryDto {
                source_index: texture.source_index,
                stored_path: texture.stored_path.clone(),
                normalized_uri: texture.normalized_uri.clone(),
                format: texture.format.clone(),
                resolved: texture.resolved,
            })
            .collect(),
        bones: report
            .bones
            .iter()
            .map(|bone| PmxBoneSummaryDto {
                source_index: bone.source_index,
                name_local: bone.name_local.clone(),
                name_universal: bone.name_universal.clone(),
                parent: bone.parent,
                layer: bone.layer,
                has_ik: bone.has_ik,
                has_inherit: bone.has_inherit,
            })
            .collect(),
        morphs: report
            .morphs
            .iter()
            .map(|morph| PmxMorphSummaryDto {
                source_index: morph.source_index,
                name_local: morph.name_local.clone(),
                kind: morph.kind.clone(),
                entry_count: morph.entry_count as i32,
            })
            .collect(),
        rigid_bodies: report
            .rigid_bodies
            .iter()
            .map(|rigid| PmxRigidSummaryDto {
                source_index: rigid.source_index,
                name_local: rigid.name_local.clone(),
                shape: rigid.shape.clone(),
                mass: rigid.mass,
                follow: rigid.follow.clone(),
            })
            .collect(),
        joints: report
            .joints
            .iter()
            .map(|joint| PmxJointSummaryDto {
                source_index: joint.source_index,
                name_local: joint.name_local.clone(),
                rigid_a: joint.rigid_a,
                rigid_b: joint.rigid_b,
                joint_type: joint.joint_type.clone(),
            })
            .collect(),
        display_frames: report
            .display_frames
            .iter()
            .map(|frame| PmxFrameSummaryDto {
                source_index: frame.source_index,
                name_local: frame.name_local.clone(),
                entry_count: frame.entry_count as i32,
            })
            .collect(),
        soft_body_count: report.soft_body_count,
        soft_body_state: report.soft_body_state.clone(),
        mapping: PmxSourceMappingDto {
            vertices: report.mapping.vertices.clone(),
            materials: report.mapping.materials.clone(),
            faces: report.mapping.faces.clone(),
            textures: report.mapping.textures.clone(),
        },
    }
}

/// One companion binding conflict projected to the host.
#[object]
struct CompanionConflictDto {
    code: String,
    role: String,
    source_name: String,
    target_name: Option<String>,
    message: String,
}

/// Matched source/target pairs and conflicts for one role.
#[object]
struct CompanionBindingSummaryDto {
    matched_sources: Vec<u32>,
    matched_targets: Vec<u32>,
    conflicts: Vec<CompanionConflictDto>,
}

/// Structured VMD/VPD companion report projected to the host.
#[object]
struct CompanionReportDto {
    kind: String,
    complete: bool,
    bone_records: i32,
    expression_records: i32,
    camera_records: i32,
    duplicates: Vec<String>,
    losses: Vec<PmxLossEntryDto>,
    frames_per_second: f32,
    bones: CompanionBindingSummaryDto,
    morphs: CompanionBindingSummaryDto,
}

fn companion_binding_dto(binding: &doc::BindingSummary) -> CompanionBindingSummaryDto {
    CompanionBindingSummaryDto {
        matched_sources: binding.matched.iter().map(|(source, _)| *source as u32).collect(),
        matched_targets: binding.matched.iter().map(|(_, target)| *target as u32).collect(),
        conflicts: binding
            .conflicts
            .iter()
            .map(|conflict| CompanionConflictDto {
                code: conflict.code.clone(),
                role: conflict.role.clone(),
                source_name: conflict.source_name.clone(),
                target_name: conflict.target_name.clone(),
                message: conflict.message.clone(),
            })
            .collect(),
    }
}

/// Per-mesh first-person flag carried on the VRM first-person block.
#[object]
struct FirstPersonMeshFlagDto {
    mesh: u32,
    flag: String,
}

/// First-person settings retained from a legacy VRM block.
#[object]
struct FirstPersonDto {
    bone: Option<u32>,
    offset: Option<[f32; 3]>,
    mesh_flags: Vec<FirstPersonMeshFlagDto>,
}

/// One retained MToon material hint.
#[object]
struct MtoonDto {
    material: u32,
    shade_texture: Option<u32>,
    outline_mode: Option<String>,
    outline_width: Option<f32>,
    outline_color: Option<[f32; 4]>,
    rim_color: Option<[f32; 4]>,
    rim_lighting_mix: Option<f32>,
    emissive_color: Option<[f32; 3]>,
}

/// Structured VRM sidecar report attached to a VRM import.
#[object]
struct VrmReportDto {
    schema: String,
    name: Option<String>,
    authors: Vec<String>,
    humanoid_bones: usize,
    expressions: usize,
    has_look_at: bool,
    spring_bone_groups: usize,
    colliders: usize,
    has_first_person: bool,
    first_person: Option<FirstPersonDto>,
    mtoon_materials: usize,
    mtoon: Vec<MtoonDto>,
    unknown_extensions: Vec<String>,
    losses: Vec<String>,
}

/// Structured third-party scene container report attached to a scene import.
#[object]
struct SceneReportDto {
    format: String,
    complete: bool,
    evaluable: bool,
    note: String,
    objects: usize,
    meshes: usize,
    materials: usize,
    textures: usize,
    vertices: usize,
    faces: usize,
    losses: Vec<PmxLossEntryDto>,
}

fn first_person_dto(first: &doc::FirstPersonReport) -> FirstPersonDto {
    FirstPersonDto {
        bone: first.bone.map(|bone| bone as u32),
        offset: first.offset,
        mesh_flags: first
            .mesh_flags
            .iter()
            .map(|(mesh, flag)| FirstPersonMeshFlagDto { mesh: *mesh as u32, flag: flag.clone() })
            .collect(),
    }
}

fn mtoon_dto(mtoon: &doc::MtoonReport) -> MtoonDto {
    MtoonDto {
        material: mtoon.material as u32,
        shade_texture: mtoon.shade_texture.map(|texture| texture as u32),
        outline_mode: mtoon.outline_mode.clone(),
        outline_width: mtoon.outline_width,
        outline_color: mtoon.outline_color,
        rim_color: mtoon.rim_color,
        rim_lighting_mix: mtoon.rim_lighting_mix,
        emissive_color: mtoon.emissive_color,
    }
}

fn vrm_report_dto(report: &doc::VrmReport) -> VrmReportDto {
    VrmReportDto {
        schema: report.schema.clone(),
        name: report.name.clone(),
        authors: report.authors.clone(),
        humanoid_bones: report.humanoid_bones,
        expressions: report.expressions,
        has_look_at: report.has_look_at,
        spring_bone_groups: report.spring_bone_groups,
        colliders: report.colliders,
        has_first_person: report.has_first_person,
        first_person: report.first_person.as_ref().map(first_person_dto),
        mtoon_materials: report.mtoon_materials,
        mtoon: report.mtoon.iter().map(mtoon_dto).collect(),
        unknown_extensions: report.unknown_extensions.clone(),
        losses: report.losses.clone(),
    }
}

fn scene_report_dto(report: &doc::SceneReport) -> SceneReportDto {
    SceneReportDto {
        format: report.format.clone(),
        complete: report.complete,
        evaluable: report.evaluable,
        note: report.note.clone(),
        objects: report.objects,
        meshes: report.meshes,
        materials: report.materials,
        textures: report.textures,
        vertices: report.vertices,
        faces: report.faces,
        losses: report
            .losses
            .iter()
            .map(|entry| PmxLossEntryDto {
                code: entry.code.clone(),
                message: entry.message.clone(),
                segment: None,
                resource_uri: None,
                soft: entry.soft,
            })
            .collect(),
    }
}

fn companion_report_dto(report: &doc::CompanionReport) -> CompanionReportDto {
    CompanionReportDto {
        kind: match report.kind {
            doc::CompanionKind::Vmd => "Vmd".to_owned(),
            doc::CompanionKind::Vpd => "Vpd".to_owned(),
        },
        complete: report.complete,
        bone_records: report.bone_records as i32,
        expression_records: report.expression_records as i32,
        camera_records: report.camera_records as i32,
        duplicates: report.duplicates.clone(),
        losses: report.losses.iter().map(|loss| PmxLossEntryDto {
            code: loss.code.clone(),
            message: loss.message.clone(),
            segment: None,
            resource_uri: None,
            soft: loss.soft,
        }).collect(),
        frames_per_second: report.frames_per_second,
        bones: companion_binding_dto(&report.binding.bones),
        morphs: companion_binding_dto(&report.binding.morphs),
    }
}

/// Answer of one asset import: canonical document text and its report.
#[object]
struct ImportAssetAnswer {
    document: String,
    report: ImportReportDto,
    pmx: Option<PmxImportReportDto>,
    companion: Option<CompanionReportDto>,
    vrm: Option<VrmReportDto>,
    scene: Option<SceneReportDto>,
}

/// Imports an OBJ/GLB/PMX/glTF/STL/MQO/PMD/FBX asset as a fresh document with
/// optional external resources. `strict` rejects PMX/PMD/FBX shortfalls; the
/// default is a soft preview that lists its losses. `sourcePath` resolves
/// sibling files on disk.
#[function(js_name = "docImportAsset")]
fn doc_import_asset(format: String, bytes: Bytes, resources: Option<Vec<ImportResourceDto>>, strict: Option<bool>, source_path: Option<String>, asset_entry: Option<String>) -> Result<ImportAssetAnswer> {
    let format = doc::AssetFormat::parse(&format).map_err(native_error)?;
    let mut resolved = std::collections::BTreeMap::new();
    for entry in resources.unwrap_or_default() {
        if resolved.insert(entry.path.clone(), entry.bytes.0).is_some() {
            return Err(native_error(Error::invalid_input(format!("duplicate import resource `{}`", entry.path))));
        }
    }
    let imported = doc::import_asset_with_entry(format, &bytes.0, &resolved, strict.unwrap_or_default(), source_path.as_deref(), asset_entry.as_deref()).map_err(native_error)?;
    Ok(ImportAssetAnswer {
        document: imported.document,
        report: ImportReportDto {
            definitions: imported.report.definitions,
            objects: imported.report.objects,
            materials: imported.report.materials,
            vertices: imported.report.vertices,
            faces: imported.report.faces,
            uv_corners: imported.report.uv_corners,
            joints: imported.report.joints,
            textures: imported.report.textures,
            animations: imported.report.animations,
            warnings: imported.report.warnings,
        },
        pmx: imported.pmx.as_ref().map(pmx_report_dto),
        companion: imported.companion.as_ref().map(companion_report_dto),
        vrm: imported.vrm.as_ref().map(vrm_report_dto),
        scene: imported.scene.as_ref().map(scene_report_dto),
    })
}

/// Prepares a VRMA take for the target's saved humanoid map.
#[function(js_name = "docPrepareVrmaClip")]
fn doc_prepare_vrma_clip(target: String, bytes: Bytes, name: String, take: u32, strict: bool) -> Result<String> {
    open3d::exchange::prepare_vrma_clip_json(&target, &bytes.0, &name, take as usize, strict).map_err(native_error)
}

/// Prepares a BVH motion retargeted onto the target's skeleton.
#[function(js_name = "docPrepareBvhClip")]
fn doc_prepare_bvh_clip(
    target: String,
    bytes: Bytes,
    name: String,
    joint_map: Option<String>,
    position_scale: Option<f64>,
    strict: bool,
) -> Result<String> {
    open3d::exchange::prepare_bvh_clip_json(
        &target,
        &bytes.0,
        &name,
        joint_map.as_deref(),
        position_scale,
        strict,
    )
    .map_err(native_error)
}

/// Prepares a Maya source-scene evaluated motion bound to the target's skeleton.
#[function(js_name = "docPrepareMayaSourceClip")]
fn doc_prepare_maya_source_clip(
    target: String,
    bytes: Bytes,
    name: String,
    options_json: Option<String>,
) -> Result<String> {
    open3d::exchange::prepare_maya_source_clip_json(&target, &bytes.0, &name, options_json.as_deref()).map_err(native_error)
}

/// Prepares a native FBX action for its imported target rig.
#[function(js_name = "docPrepareFbxClip")]
fn doc_prepare_fbx_clip(target: String, model: Bytes, action: Bytes, name: String, stack: Option<String>) -> Result<String> {
    open3d::exchange::prepare_fbx_clip_json(&target, &model.0, &action.0, &name, stack.as_deref()).map_err(native_error)
}

/// Prepare an editable clip from a VPD pose for a PMX target snapshot.
#[function(js_name = "docPrepareVpdClip")]
fn doc_prepare_vpd_clip(target: String, bytes: Bytes, name: String) -> Result<String> {
    open3d::exchange::prepare_vpd_clip_json(&target, &bytes.0, &name).map_err(native_error)
}

#[function(js_name = "docPrepareVmdClip")]
fn doc_prepare_vmd_clip(target: String, bytes: Bytes, name: String) -> Result<String> {
    open3d::exchange::prepare_vmd_clip_json(&target, &bytes.0, &name).map_err(native_error)
}

/// One embedded audio asset and its measured shape.
#[object]
struct AudioAssetStateDto {
    id: String,
    revision: u32,
    media_type: String,
    bytes: usize,
    digest: String,
    sample_rate: u32,
    frames: usize,
}

/// One audio track with its clips.
#[object]
struct AudioTrackStateDto {
    id: String,
    name: String,
    track_kind: String,
    gain: f32,
    muted: bool,
    clips: Vec<AudioClipDto>,
}

/// Complete timeline audio state, or `state: null` before any timeline exists.
#[object]
struct AudioStateAnswer {
    state: Option<AudioStateDto>,
}

/// Timeline clock, embedded assets and tracks.
#[object]
struct AudioStateDto {
    numerator: u32,
    denominator: u32,
    sample_rate: u32,
    duration_frames: u32,
    total_samples: usize,
    assets: Vec<AudioAssetStateDto>,
    tracks: Vec<AudioTrackStateDto>,
}

/// Mix window and temporary monitoring overrides.
#[object(deny_unknown_fields)]
struct AudioMixRequestDto {
    start_frame: Option<u32>,
    end_frame: Option<u32>,
    monitor_gain: Option<f32>,
    solo_tracks: Option<Vec<String>>,
}

/// One mixed window of interleaved stereo samples.
#[object]
struct AudioMixResultDto {
    sample_rate: u32,
    start_sample: usize,
    end_sample: usize,
    channels: u16,
    samples: Vec<f32>,
}

/// Peak bins of one embedded audio asset.
#[object]
struct AudioWaveformDto {
    sample_rate: u32,
    frames: usize,
    peaks: Vec<f32>,
}

/// Exported WAV bytes and their length.
#[object]
struct AudioExportDto {
    bytes: usize,
    wav: Bytes,
}

/// Reads the timeline audio state; answers `{ state: null }` before configuration.
#[function(js_name = "audioState")]
fn audio_state(document: String) -> Result<AudioStateAnswer> {
    let state = audio::audio_state_typed(&document).map_err(native_error)?;
    Ok(AudioStateAnswer {
        state: state.map(|state| AudioStateDto {
            numerator: state.numerator,
            denominator: state.denominator,
            sample_rate: state.sample_rate,
            duration_frames: state.duration_frames,
            total_samples: state.total_samples,
            assets: state
                .assets
                .into_iter()
                .map(|asset| AudioAssetStateDto {
                    id: asset.id,
                    revision: asset.revision,
                    media_type: asset.media_type,
                    bytes: asset.bytes,
                    digest: asset.digest,
                    sample_rate: asset.sample_rate,
                    frames: asset.frames,
                })
                .collect(),
            tracks: state
                .tracks
                .into_iter()
                .map(|track| AudioTrackStateDto {
                    id: track.id,
                    name: track.name,
                    track_kind: track.track_kind.as_str().to_owned(),
                    gain: track.gain,
                    muted: track.muted,
                    clips: track.clips.into_iter().map(audio_clip_dto).collect(),
                })
                .collect(),
        }),
    })
}

/// Mixes a project frame window into interleaved stereo samples.
#[function(js_name = "audioMix")]
fn audio_mix(document: String, request: Option<AudioMixRequestDto>) -> Result<AudioMixResultDto> {
    let request = request.unwrap_or(AudioMixRequestDto {
        start_frame: None,
        end_frame: None,
        monitor_gain: None,
        solo_tracks: None,
    });
    let typed = audio::AudioMixRequest {
        start_frame: request.start_frame,
        end_frame: request.end_frame,
        monitor_gain: request.monitor_gain,
        solo_tracks: request.solo_tracks.unwrap_or_default(),
    };
    let result = audio::mix_audio_typed(&document, &typed).map_err(native_error)?;
    Ok(AudioMixResultDto {
        sample_rate: result.sample_rate,
        start_sample: result.start_sample,
        end_sample: result.end_sample,
        channels: result.channels,
        samples: result.samples,
    })
}

/// Exports the timeline audio with persistent mute, gain and fades as PCM16 WAV.
#[function(js_name = "audioExportWav")]
fn audio_export_wav(document: String) -> Result<AudioExportDto> {
    let wav = audio::export_audio_wav_typed(&document).map_err(native_error)?;
    Ok(AudioExportDto { bytes: wav.len(), wav: Bytes(wav) })
}

/// Summarizes one embedded asset's waveform into fixed peak bins.
#[function(js_name = "audioWaveform")]
fn audio_waveform(document: String, asset: String, bins: u32) -> Result<AudioWaveformDto> {
    let waveform = audio::audio_waveform_typed(&document, &asset, bins as usize).map_err(native_error)?;
    Ok(AudioWaveformDto {
        sample_rate: waveform.sample_rate,
        frames: waveform.frames,
        peaks: waveform.peaks,
    })
}

/// Native device playback request within the timeline frame window.
#[object(deny_unknown_fields)]
struct AudioPlaybackRequestDto {
    start_frame: Option<u32>,
    end_frame: Option<u32>,
    loop_enabled: Option<bool>,
    monitor_gain: Option<f32>,
    solo_tracks: Option<Vec<String>>,
}

/// Device playback snapshot: presented position, buffer lead and window bounds.
#[object]
struct AudioPlaybackStatusDto {
    state: String,
    position_frame: u32,
    buffered_frames: u32,
    total_frames: u32,
    window_start_frame: u32,
    window_end_frame: u32,
    loop_enabled: bool,
    finished: bool,
    error: Option<String>,
}

struct PlaybackSlot {
    player: AudioPlayer,
    base_frame: u32,
    end_frame: u32,
    window_samples: usize,
    loop_enabled: bool,
    total_frames: u32,
}

static PLAYBACK: Mutex<Option<PlaybackSlot>> = Mutex::new(None);

fn playback_state_name(state: PlaybackState) -> &'static str {
    match state {
        PlaybackState::Stopped => "stopped",
        PlaybackState::Playing => "playing",
        PlaybackState::Paused => "paused",
        PlaybackState::Finished => "finished",
    }
}

/// 窗口内的采样数换算为工程帧偏移；区间两端严格落在窗口首尾帧。
fn samples_to_frame_offset(slot: &PlaybackSlot, samples: usize) -> u32 {
    let span = slot.end_frame - slot.base_frame;
    if slot.window_samples == 0 {
        return 0;
    }
    let clamped = samples.min(slot.window_samples) as u64;
    ((clamped * u64::from(span)) / slot.window_samples as u64) as u32
}

/// 工程帧偏移换算为窗口内的采样偏移。
fn frame_offset_to_samples(slot: &PlaybackSlot, offset: u32) -> usize {
    let span = slot.end_frame - slot.base_frame;
    if span == 0 {
        return 0;
    }
    ((u64::from(offset) * slot.window_samples as u64) / u64::from(span)) as usize
}

fn playback_status(slot: &PlaybackSlot) -> AudioPlaybackStatusDto {
    let status = slot.player.status();
    let position = slot.base_frame.saturating_add(samples_to_frame_offset(slot, status.position_frame)).min(slot.end_frame);
    AudioPlaybackStatusDto {
        state: playback_state_name(status.state).to_owned(),
        position_frame: position,
        buffered_frames: samples_to_frame_offset(slot, status.buffered_frames),
        total_frames: slot.total_frames,
        window_start_frame: slot.base_frame,
        window_end_frame: slot.end_frame,
        loop_enabled: slot.loop_enabled,
        finished: status.finished,
        error: status.error,
    }
}

fn idle_playback_status() -> AudioPlaybackStatusDto {
    AudioPlaybackStatusDto {
        state: "stopped".to_owned(),
        position_frame: 0,
        buffered_frames: 0,
        total_frames: 0,
        window_start_frame: 0,
        window_end_frame: 0,
        loop_enabled: false,
        finished: false,
        error: None,
    }
}

fn playback_lock() -> Result<std::sync::MutexGuard<'static, Option<PlaybackSlot>>> {
    PLAYBACK.lock().map_err(|_| native_error(Error::media("the audio playback lock was poisoned")))
}

/// Starts native device playback of the timeline audio over a frame window.
#[function(js_name = "audioPlaybackStart")]
fn audio_playback_start(document: String, request: Option<AudioPlaybackRequestDto>) -> Result<AudioPlaybackStatusDto> {
    let request = request.unwrap_or(AudioPlaybackRequestDto {
        start_frame: None,
        end_frame: None,
        loop_enabled: None,
        monitor_gain: None,
        solo_tracks: None,
    });
    let timeline = audio::audio_state_typed(&document).map_err(native_error)?;
    let Some(timeline) = timeline else {
        return Err(native_error(Error::invalid_input("the document has no audio timeline to play")));
    };
    let total_frames = timeline.duration_frames;
    let start_frame = request.start_frame.unwrap_or(0);
    let end_frame = request.end_frame.unwrap_or(total_frames);
    if start_frame >= end_frame || end_frame > total_frames {
        return Err(native_error(Error::invalid_input(format!(
            "playback window {start_frame}..{end_frame} must sit inside 0..{total_frames}"
        ))));
    }
    {
        let mut active = playback_lock()?;
        if let Some(slot) = active.take() {
            let _ = slot.player.stop();
        }
    }
    let mix = audio::mix_audio_typed(
        &document,
        &audio::AudioMixRequest {
            start_frame: Some(start_frame),
            end_frame: Some(end_frame),
            monitor_gain: request.monitor_gain,
            solo_tracks: request.solo_tracks.unwrap_or_default(),
        },
    )
    .map_err(native_error)?;
    let loop_enabled = request.loop_enabled.unwrap_or(false);
    let window_samples = mix.samples.len() / mix.channels.max(1) as usize;
    if window_samples == 0 {
        return Err(native_error(Error::invalid_input(format!(
            "playback window {start_frame}..{end_frame} rendered no samples"
        ))));
    }
    let loop_range = if loop_enabled {
        Some(LoopRange::new(0, window_samples, window_samples).map_err(native_error)?)
    }
    else {
        None
    };
    let player = media_audio::output::start_mixed(&mix.samples, mix.channels, mix.sample_rate, 0, loop_range).map_err(native_error)?;
    let slot = PlaybackSlot { player, base_frame: start_frame, end_frame, window_samples, loop_enabled, total_frames };
    let status = playback_status(&slot);
    *playback_lock()? = Some(slot);
    Ok(status)
}

/// Reads or drives the active native audio playback.
#[function(js_name = "audioPlaybackControl")]
fn audio_playback_control(action: String, frame: Option<u32>) -> Result<AudioPlaybackStatusDto> {
    let mut active = playback_lock()?;
    let Some(slot) = active.as_mut() else {
        if action == "status" || action == "stop" {
            return Ok(idle_playback_status());
        }
        return Err(native_error(Error::invalid_input("no audio playback is active")));
    };
    match action.as_str() {
        "status" => Ok(playback_status(slot)),
        "pause" => {
            slot.player.pause().map_err(native_error)?;
            Ok(playback_status(slot))
        }
        "resume" => {
            slot.player.resume().map_err(native_error)?;
            Ok(playback_status(slot))
        }
        "seek" => {
            let target = frame.ok_or_else(|| native_error(Error::invalid_input("audio playback seek needs a `frame`")))?;
            if target < slot.base_frame || target >= slot.end_frame {
                return Err(native_error(Error::invalid_input(format!(
                    "playback seek frame {target} must sit inside {}..{}",
                    slot.base_frame, slot.end_frame
                ))));
            }
            slot.player.seek(frame_offset_to_samples(slot, target - slot.base_frame)).map_err(native_error)?;
            Ok(playback_status(slot))
        }
        "loop-on" => {
            let window_samples = slot.window_samples;
            let range = LoopRange::new(0, window_samples, window_samples).map_err(native_error)?;
            slot.player.set_loop(Some(range)).map_err(native_error)?;
            slot.loop_enabled = true;
            Ok(playback_status(slot))
        }
        "loop-off" => {
            slot.player.set_loop(None).map_err(native_error)?;
            slot.loop_enabled = false;
            Ok(playback_status(slot))
        }
        "stop" => {
            let slot = active.take().expect("checked active slot");
            let total_frames = slot.total_frames;
            let base_frame = slot.base_frame;
            let end_frame = slot.end_frame;
            let loop_enabled = slot.loop_enabled;
            let _ = slot.player.stop();
            Ok(AudioPlaybackStatusDto {
                state: "stopped".to_owned(),
                position_frame: base_frame,
                buffered_frames: 0,
                total_frames,
                window_start_frame: base_frame,
                window_end_frame: end_frame,
                loop_enabled,
                finished: false,
                error: None,
            })
        }
        other => Err(native_error(Error::invalid_input(format!("unknown audio playback action `{other}`")))),
    }
}

/// Surfaces a domain failure with its stable code and structured facts.
fn native_error(error: Error) -> wae_napi::Error {
    wae_napi::Error::new(core::failure(&error)).code(error.code().to_owned())
}

/// JavaScript projection of one typed command answer.
///
/// Every command kind answers with the same flat record and omits the members
/// it does not use, matching the grouped result interfaces of the TypeScript
/// author surface.
#[derive(Default)]
#[object]
struct CommandResultDto {
    kind: String,
    definition: Option<u32>,
    preview: Option<MeshSummaryDto>,
    samples: Option<Vec<[f32; 3]>>,
    seams: Option<usize>,
    islands: Option<usize>,
    #[js_name = "faces"]
    faces_count: Option<usize>,
    #[js_name = "faces"]
    faces_list: Option<Vec<u32>>,
    missing: Option<Vec<u32>>,
    outside: Option<usize>,
    flipped: Option<Vec<u32>>,
    overlap_cells: Option<usize>,
    resolution: Option<u32>,
    corners: Option<usize>,
    weighted: Option<usize>,
    painted: Option<usize>,
    index: Option<usize>,
    weight: Option<f32>,
    name: Option<String>,
    parameters_json: Option<String>,
    deform_json: Option<String>,
    hairstyle_json: Option<String>,
    operations: Option<usize>,
    offsets: Option<usize>,
    modifiers: Option<usize>,
    #[js_name = "removed"]
    removed_name: Option<String>,
    #[js_name = "removed"]
    removed_flag: Option<bool>,
    from: Option<usize>,
    to: Option<usize>,
    object: Option<u32>,
    world_bounds: Option<BoundsDto>,
    visible: Option<bool>,
    face: Option<Nullable<u32>>,
    slot: Option<u16>,
    color: Option<String>,
    joints: Option<usize>,
    records: Option<Vec<JointRecordDto>>,
    texture: Option<Nullable<u16>>,
    bytes: Option<usize>,
    usage: Option<String>,
    clips: Option<usize>,
    material: Option<Nullable<u16>>,
    bound: Option<usize>,
    unbound: Option<Vec<u32>>,
    locked: Option<usize>,
    trimmed: Option<usize>,
    layers: Option<Vec<ShapeFieldLayerDto>>,
    affected: Option<usize>,
    edges: Option<usize>,
    point: Option<[f32; 3]>,
    moved: Option<usize>,
    smoothed: Option<usize>,
    iterations: Option<u32>,
    deleted: Option<usize>,
    path: Option<String>,
    models: Option<usize>,
    child: Option<String>,
    host: Option<String>,
    port: Option<String>,
    capability: Option<String>,
    version: Option<u32>,
    numerator: Option<u32>,
    denominator: Option<u32>,
    sample_rate: Option<u32>,
    duration_frames: Option<u32>,
    total_samples: Option<usize>,
    id: Option<String>,
    revision: Option<u32>,
    frames: Option<usize>,
    digest: Option<String>,
    assets: Option<usize>,
    track: Option<String>,
    track_kind: Option<String>,
    gain: Option<f32>,
    muted: Option<bool>,
    asset: Option<String>,
    start_frame: Option<u32>,
    start_sample: Option<usize>,
    source_in: Option<usize>,
    source_out: Option<usize>,
    fade_in: Option<u32>,
    fade_out: Option<u32>,
    #[js_name = "locked"]
    locked_flag: Option<bool>,
    locked_clips: Option<Vec<String>>,
    left: Option<AudioClipDto>,
    right: Option<AudioClipDto>,
    tracks: Option<usize>,
    binding: Option<TextureBindingDto>,
    style: Option<MaterialStyleDto>,
    outline: Option<OutlineStyleDto>,
    group: Option<String>,
    region: Option<String>,
    surface: Option<String>,
    #[js_name = "vertices"]
    vertices_count: Option<usize>,
    normals: Option<NormalsReportDto>,
}

#[object]
struct AudioClipDto {
    track: String,
    id: String,
    asset: String,
    start_frame: u32,
    start_sample: usize,
    source_in: usize,
    source_out: usize,
    gain: f32,
    fade_in: u32,
    fade_out: u32,
    locked: bool,
}

#[object]
struct ShapeFieldLayerDto {
    affected: usize,
    max_displacement: f32,
}

fn bounds_dto(bounds: doc::Bounds) -> BoundsDto {
    BoundsDto { min: bounds.min, max: bounds.max }
}

fn deform_result_json(result: &open3d::command::ProjectDeformResult) -> String {
    serde_json::json!({
        "library": result.library,
        "settings": result.settings,
        "evaluation": result.evaluation,
    })
    .to_string()
}

fn parse_hairstyle_asset(json: &str) -> Result<open3d::hairstyle::HairstyleAsset> {
    let asset = serde_json::from_str::<open3d::hairstyle::HairstyleAsset>(json)
        .map_err(|error| native_error(Error::invalid_input(format!("hairstyle: {error}"))))?;
    asset.validate().map_err(native_error)?;
    Ok(asset)
}

fn hairstyle_result_json(result: &open3d::command::ProjectHairstyleResult) -> String {
    serde_json::to_string(&result.hairstyle).expect("hairstyle result serializes")
}

fn summary_dto(summary: doc::MeshSummary) -> MeshSummaryDto {
    MeshSummaryDto {
        definition: summary.definition,
        name: summary.name,
        vertices: summary.vertices,
        faces: summary.faces,
        bounds: bounds_dto(summary.bounds),
        groups: summary.groups,
        uv_corners: summary.uv_corners,
        seams: summary.seams,
        modifiers: summary.modifiers,
        evaluated_faces: summary.evaluated_faces,
        evaluated_vertices: summary.evaluated_vertices,
        stack_ok: summary.stack_ok,
        skinned: summary.skinned,
        weighted_vertices: summary.weighted_vertices,
        morphs: summary.morphs,
    }
}

fn joint_record_dto(record: JointRecord) -> JointRecordDto {
    JointRecordDto {
        name: record.name,
        parent: record.parent,
        head: record.head,
        tail: record.tail,
        up: record.up,
        role: Some(open3d::command::joint_role_name(record.role).to_owned()),
        hinge: record.hinge.map(|hinge| HingeDto { axis: hinge.axis, low: hinge.low, high: hinge.high }),
    }
}

fn definition_result_dto(kind: &str, result: open3d::command::DefinitionResult) -> CommandResultDto {
    CommandResultDto {
        kind: kind.to_owned(),
        definition: Some(result.definition),
        preview: Some(summary_dto(result.preview)),
        ..CommandResultDto::default()
    }
}

fn audio_clip_dto(clip: open3d::command::AudioClipResult) -> AudioClipDto {
    AudioClipDto {
        track: clip.track,
        id: clip.id,
        asset: clip.asset,
        start_frame: clip.start_frame,
        start_sample: clip.start_sample,
        source_in: clip.source_in,
        source_out: clip.source_out,
        gain: clip.gain,
        fade_in: clip.fade_in,
        fade_out: clip.fade_out,
        locked: clip.locked,
    }
}

fn fill_audio_clip_result(out: &mut CommandResultDto, kind: &str, clip: open3d::command::AudioClipResult) {
    out.kind = kind.to_owned();
    out.track = Some(clip.track.clone());
    out.id = Some(clip.id.clone());
    out.asset = Some(clip.asset.clone());
    out.start_frame = Some(clip.start_frame);
    out.start_sample = Some(clip.start_sample);
    out.source_in = Some(clip.source_in);
    out.source_out = Some(clip.source_out);
    out.gain = Some(clip.gain);
    out.fade_in = Some(clip.fade_in);
    out.fade_out = Some(clip.fade_out);
    out.locked_flag = Some(clip.locked);
}

fn audio_track_result_dto(kind: &str, track: open3d::command::AudioTrackResult) -> CommandResultDto {
    CommandResultDto {
        kind: kind.to_owned(),
        id: Some(track.id),
        name: Some(track.name),
        track_kind: Some(track.track_kind.as_str().to_owned()),
        gain: Some(track.gain),
        muted: Some(track.muted),
        clips: Some(track.clips),
        ..CommandResultDto::default()
    }
}

fn command_result_dto(result: CommandResult) -> CommandResultDto {
    let mut out = CommandResultDto::default();
    match result {
        CommandResult::Modeling(ModelingResult::AddBoxy(r)) => return definition_result_dto("add-boxy", r),
        CommandResult::Modeling(ModelingResult::AddMesh(r)) => return definition_result_dto("add-mesh", r),
        CommandResult::Modeling(ModelingResult::Loft(r)) => return definition_result_dto("loft", r),
        CommandResult::Modeling(ModelingResult::Sweep(r)) => return definition_result_dto("sweep", r),
        CommandResult::Modeling(ModelingResult::AddTube(r)) => return definition_result_dto("add-tube", r),
        CommandResult::Modeling(ModelingResult::AddProfileGrid(r)) => return definition_result_dto("add-profile-grid", r),
        CommandResult::Modeling(ModelingResult::AddRuledPatch(r)) => return definition_result_dto("add-ruled-patch", r),
        CommandResult::Modeling(ModelingResult::AddEllipsoidPatch(r)) => return definition_result_dto("add-ellipsoid-patch", r),
        CommandResult::Modeling(ModelingResult::AddEllipsoidShell(r)) => return definition_result_dto("add-ellipsoid-shell", r),
        CommandResult::Modeling(ModelingResult::AddEllipsoid(r)) => return definition_result_dto("add-ellipsoid", r),
        CommandResult::Modeling(ModelingResult::AddHairCard(r)) => return definition_result_dto("add-hair-card", r),
        CommandResult::Modeling(ModelingResult::AddStrand(r)) => return definition_result_dto("add-strand", r),
        CommandResult::Modeling(ModelingResult::Bridge(r)) => return definition_result_dto("bridge", r),
        CommandResult::Modeling(ModelingResult::ClearUvs(r)) => return definition_result_dto("clear-uvs", r),
        CommandResult::Modeling(ModelingResult::Mirror(r)) => return definition_result_dto("mirror", r),
        CommandResult::Modeling(ModelingResult::Weld(r)) => return definition_result_dto("weld", r),
        CommandResult::Modeling(ModelingResult::AddBezierTube(r)) => {
            out.kind = "add-bezier-tube".to_owned();
            out.definition = Some(r.definition);
            out.preview = Some(summary_dto(r.preview));
            out.samples = Some(r.samples);
        }
        CommandResult::Modeling(ModelingResult::MarkSeams(r)) => {
            out.kind = "mark-seams".to_owned();
            out.definition = Some(r.definition);
            out.seams = Some(r.seams);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::Unwrap(r)) => {
            out.kind = "unwrap".to_owned();
            out.definition = Some(r.definition);
            out.islands = Some(r.islands);
            out.faces_count = Some(r.faces);
            out.missing = Some(r.missing);
            out.outside = Some(r.outside);
            out.flipped = Some(r.flipped);
            out.overlap_cells = Some(r.overlap_cells);
            out.resolution = Some(r.resolution);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::SetUvs(r)) => {
            out.kind = "set-uvs".to_owned();
            out.definition = Some(r.definition);
            out.corners = Some(r.corners);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::SetWeights(r)) => {
            out.kind = "set-weights".to_owned();
            out.definition = Some(r.definition);
            out.weighted = Some(r.weighted);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::ClearWeights(r)) => {
            out.kind = "clear-weights".to_owned();
            out.definition = Some(r.definition);
            out.weighted = Some(r.weighted);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::PaintWeights(r)) => {
            out.kind = "paint-weights".to_owned();
            out.definition = Some(r.definition);
            out.painted = Some(r.painted);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::MorphAdd(r)) => {
            out.kind = "morph-add".to_owned();
            out.definition = Some(r.definition);
            out.index = Some(r.index);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::MorphWeight(r)) => {
            out.kind = "morph-weight".to_owned();
            out.definition = Some(r.definition);
            out.weight = Some(r.weight);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::MorphRemove(r)) => {
            out.kind = "morph-remove".to_owned();
            out.definition = Some(r.definition);
            out.name = Some(r.name);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::ModifierAdd(r)) => {
            out.kind = "modifier-add".to_owned();
            out.definition = Some(r.definition);
            out.index = Some(r.index);
            out.modifiers = Some(r.modifiers);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::ModifierRemove(r)) => {
            out.kind = "modifier-remove".to_owned();
            out.definition = Some(r.definition);
            out.removed_name = Some(r.removed);
            out.modifiers = Some(r.modifiers);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::ModifierUpdate(r)) => {
            out.kind = "modifier-update".to_owned();
            out.definition = Some(r.definition);
            out.index = Some(r.index);
            out.modifiers = Some(r.modifiers);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::ModifierReorder(r)) => {
            out.kind = "modifier-reorder".to_owned();
            out.definition = Some(r.definition);
            out.from = Some(r.from);
            out.to = Some(r.to);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::ModifierApply(r)) => {
            out.kind = "modifier-apply".to_owned();
            out.definition = Some(r.definition);
            out.modifiers = Some(r.modifiers);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::Place(r)) => {
            out.kind = "place".to_owned();
            out.object = Some(r.object);
            out.world_bounds = r.world_bounds.map(bounds_dto);
        }
        CommandResult::Modeling(ModelingResult::TransformObject(r)) => {
            out.kind = "transform-object".to_owned();
            out.object = Some(r.object);
            out.world_bounds = r.world_bounds.map(bounds_dto);
        }
        CommandResult::Modeling(ModelingResult::ShowObject(r)) => {
            out.kind = "show-object".to_owned();
            out.object = Some(r.object);
            out.visible = Some(r.visible);
        }
        CommandResult::Modeling(ModelingResult::Extrude(r)) => {
            out.kind = "extrude".to_owned();
            out.definition = Some(r.definition);
            out.face = Some(Nullable(Some(r.face)));
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::Inset(r)) => {
            out.kind = "inset".to_owned();
            out.definition = Some(r.definition);
            out.face = Some(Nullable(Some(r.face)));
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::AddMaterial(r)) => {
            out.kind = "add-material".to_owned();
            out.slot = Some(r.slot);
            out.name = Some(r.name);
            out.color = Some(r.color);
        }
        CommandResult::Modeling(ModelingResult::MaterialUpdate(r)) => {
            out.kind = "material-update".to_owned();
            out.slot = Some(r.slot);
            out.name = Some(r.name);
            out.color = Some(r.color);
        }
        CommandResult::Animation(AnimationResult::SkeletonSet(r)) => {
            out.kind = "skeleton-set".to_owned();
            out.joints = Some(r.joints);
            out.records = Some(r.records.into_iter().map(joint_record_dto).collect());
        }
        CommandResult::Animation(AnimationResult::SkeletonClear(r)) => {
            out.kind = "skeleton-clear".to_owned();
            out.joints = Some(r.joints);
        }
        CommandResult::Modeling(ModelingResult::TextureAdd(r)) => {
            out.kind = "texture-add".to_owned();
            out.texture = Some(Nullable(Some(r.texture)));
            out.name = Some(r.name);
            out.bytes = Some(r.bytes);
        }
        CommandResult::Modeling(ModelingResult::TextureAssign(r)) => {
            out.kind = "texture-assign".to_owned();
            out.slot = Some(r.slot);
            out.texture = Some(Nullable(r.texture));
            out.usage = Some(open3d::command::texture_usage_name(r.usage).to_owned());
        }
        CommandResult::Animation(AnimationResult::ClipAdd(r)) => {
            out.kind = "clip-add".to_owned();
            out.name = Some(r.name);
            out.clips = Some(r.clips);
        }
        CommandResult::Animation(AnimationResult::ClipRemove(r)) => {
            out.kind = "clip-remove".to_owned();
            out.removed_name = Some(r.removed);
            out.clips = Some(r.clips);
        }
        CommandResult::Audio(AudioResult::ConfigureAudio(r)) => {
            out.kind = "configure-audio".to_owned();
            out.numerator = Some(r.numerator);
            out.denominator = Some(r.denominator);
            out.sample_rate = Some(r.sample_rate);
            out.duration_frames = Some(r.duration_frames);
            out.total_samples = Some(r.total_samples);
        }
        CommandResult::Audio(AudioResult::AudioAssetAdd(r)) => {
            out.kind = "audio-asset-add".to_owned();
            out.id = Some(r.id);
            out.revision = Some(r.revision);
            out.bytes = Some(r.bytes);
            out.sample_rate = Some(r.sample_rate);
            out.frames = Some(r.frames);
            out.digest = Some(r.digest);
            out.assets = Some(r.assets);
        }
        CommandResult::Audio(AudioResult::AudioAssetRemove(r)) => {
            out.kind = "audio-asset-remove".to_owned();
            out.removed_name = Some(r.removed);
            out.assets = Some(r.assets);
        }
        CommandResult::Audio(AudioResult::AudioTrackAdd(r)) => return audio_track_result_dto("audio-track-add", r),
        CommandResult::Audio(AudioResult::AudioTrackUpdate(r)) => return audio_track_result_dto("audio-track-update", r),
        CommandResult::Audio(AudioResult::AudioTrackRemove(r)) => {
            out.kind = "audio-track-remove".to_owned();
            out.removed_name = Some(r.removed);
            out.tracks = Some(r.tracks);
        }
        CommandResult::Audio(AudioResult::AudioClipAdd(r)) => fill_audio_clip_result(&mut out, "audio-clip-add", r),
        CommandResult::Audio(AudioResult::AudioClipUpdate(r)) => fill_audio_clip_result(&mut out, "audio-clip-update", r),
        CommandResult::Audio(AudioResult::AudioClipMove(r)) => fill_audio_clip_result(&mut out, "audio-clip-move", r),
        CommandResult::Audio(AudioResult::AudioClipTrim(r)) => fill_audio_clip_result(&mut out, "audio-clip-trim", r),
        CommandResult::Audio(AudioResult::AudioClipSplit(r)) => {
            out.kind = "audio-clip-split".to_owned();
            out.track = Some(r.track);
            out.left = Some(audio_clip_dto(r.left));
            out.right = Some(audio_clip_dto(r.right));
        }
        CommandResult::Audio(AudioResult::AudioClipRemove(r)) => {
            out.kind = "audio-clip-remove".to_owned();
            out.track = Some(r.track);
            out.removed_name = Some(r.removed);
            out.clips = Some(r.clips);
        }
        CommandResult::Audio(AudioResult::AudioInsertFrames(r)) => {
            out.kind = "audio-insert-frames".to_owned();
            out.duration_frames = Some(r.duration_frames);
            out.total_samples = Some(r.total_samples);
            out.moved = Some(r.moved);
            out.locked_clips = Some(r.locked_clips);
        }
        CommandResult::Modeling(ModelingResult::RecordModel(r)) => {
            out.kind = "record-model".to_owned();
            out.path = Some(r.path);
            out.models = Some(r.models);
        }
        CommandResult::Modeling(ModelingResult::ForgetModel(r)) => {
            out.kind = "forget-model".to_owned();
            out.path = Some(r.path);
            out.removed_flag = Some(r.removed);
            out.models = Some(r.models);
        }
        CommandResult::Modeling(ModelingResult::RemoveObject(r)) => {
            out.kind = "remove-object".to_owned();
            out.object = Some(r.object);
            out.name = Some(r.name);
        }
        CommandResult::Modeling(ModelingResult::RemoveDefinition(r)) => {
            out.kind = "remove-definition".to_owned();
            out.definition = Some(r.definition);
            out.name = Some(r.name);
        }
        CommandResult::Modeling(ModelingResult::AssignMaterial(r)) => {
            out.kind = "assign-material".to_owned();
            out.definition = Some(r.definition);
            out.face = Some(Nullable(r.face));
            out.faces_list = Some(r.faces);
            out.slot = Some(r.slot);
        }
        CommandResult::Modeling(ModelingResult::OverrideMaterial(r)) => {
            out.kind = "override-material".to_owned();
            out.object = Some(r.object);
            out.slot = Some(r.slot);
            out.material = Some(Nullable(r.material));
        }
        CommandResult::Modeling(ModelingResult::SelectFaces(r)) => {
            out.kind = "select-faces".to_owned();
            out.definition = Some(r.definition);
            out.faces_list = Some(r.faces);
        }
        CommandResult::Modeling(ModelingResult::GroupFaces(r)) => {
            out.kind = "group-faces".to_owned();
            out.definition = Some(r.definition);
            out.name = Some(r.name);
            out.faces_list = Some(r.faces);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::UngroupFaces(r)) => {
            out.kind = "ungroup-faces".to_owned();
            out.definition = Some(r.definition);
            out.name = Some(r.name);
            out.removed_flag = Some(r.removed);
        }
        CommandResult::Modeling(ModelingResult::Bevel(r)) => {
            out.kind = "bevel".to_owned();
            out.definition = Some(r.definition);
            out.edges = Some(r.edges);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::WorldPoint(r)) => {
            out.kind = "world-point".to_owned();
            out.object = Some(r.object);
            out.point = Some(r.point);
        }
        CommandResult::Modeling(ModelingResult::MoveVertices(r)) => {
            out.kind = "move-vertices".to_owned();
            out.definition = Some(r.definition);
            out.moved = Some(r.moved);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::SmoothVertices(r)) => {
            out.kind = "smooth-vertices".to_owned();
            out.definition = Some(r.definition);
            out.smoothed = Some(r.smoothed);
            out.iterations = Some(r.iterations);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::DeleteVertices(r)) => {
            out.kind = "delete-vertices".to_owned();
            out.definition = Some(r.definition);
            out.deleted = Some(r.deleted);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::SculptField(r)) => {
            out.kind = "sculpt-field".to_owned();
            out.definition = Some(r.definition);
            out.affected = Some(r.affected);
            out.layers = Some(
                r.layers.into_iter().map(|layer| ShapeFieldLayerDto { affected: layer.affected, max_displacement: layer.max_displacement }).collect(),
            );
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::MorphFieldAdd(r)) => {
            out.kind = "morph-field-add".to_owned();
            out.definition = Some(r.definition);
            out.index = Some(r.index);
            out.offsets = Some(r.offsets);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::MorphRotateAdd(r)) => {
            out.kind = "morph-rotate-add".to_owned();
            out.definition = Some(r.definition);
            out.index = Some(r.index);
            out.offsets = Some(r.offsets);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::AutoWeights(r)) => {
            out.kind = "auto-weights".to_owned();
            out.definition = Some(r.definition);
            out.bound = Some(r.bound);
            out.unbound = Some(r.unbound);
            out.locked = Some(r.locked);
            out.trimmed = Some(r.trimmed);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::AttachModel(r)) => {
            out.kind = "attach-model".to_owned();
            out.child = Some(r.child);
            out.host = Some(r.host);
            out.port = Some(r.port);
            out.capability = Some(r.capability);
            out.version = Some(r.version);
        }
        CommandResult::Modeling(ModelingResult::DetachModel(r)) => {
            out.kind = "detach-model".to_owned();
            out.path = Some(r.path);
            out.removed_flag = Some(r.detached);
        }
        CommandResult::Modeling(ModelingResult::SetModelRoot(r)) => {
            out.kind = "set-model-root".to_owned();
            out.path = Some(r.path);
        }
        CommandResult::Modeling(ModelingResult::SetModelPort(r)) => {
            out.kind = "set-model-port".to_owned();
            out.path = Some(r.path);
        }
        CommandResult::Modeling(ModelingResult::ConstructionDefine(r)) => {
            out.kind = "construction-define".to_owned();
            out.definition = Some(r.definition);
            out.name = Some(r.name);
            out.parameters_json = Some(serde_json::to_string(&r.parameters).unwrap_or_else(|_| "[]".to_owned()));
            out.operations = Some(r.operations);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::ConstructionSetParameter(r)) => {
            out.kind = "construction-set-parameter".to_owned();
            out.definition = Some(r.definition);
            out.name = Some(r.name);
            out.parameters_json = Some(serde_json::to_string(&r.parameters).unwrap_or_else(|_| "[]".to_owned()));
            out.operations = Some(r.operations);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::ConstructionSetSelectionSets(r)) => {
            out.kind = "construction-set-selection-sets".to_owned();
            out.definition = Some(r.definition);
            out.name = Some(r.name);
            out.parameters_json = Some(serde_json::to_string(&r.parameters).unwrap_or_else(|_| "[]".to_owned()));
            out.operations = Some(r.operations);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::ConstructionRemoveOperation(r)) => {
            out.kind = "construction-remove-operation".to_owned();
            out.definition = Some(r.definition);
            out.name = Some(r.name);
            out.parameters_json = Some(serde_json::to_string(&r.parameters).unwrap_or_else(|_| "[]".to_owned()));
            out.operations = Some(r.operations);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::ConstructionReplaceOperation(r)) => {
            out.kind = "construction-replace-operation".to_owned();
            out.definition = Some(r.definition);
            out.name = Some(r.name);
            out.parameters_json = Some(serde_json::to_string(&r.parameters).unwrap_or_else(|_| "[]".to_owned()));
            out.operations = Some(r.operations);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::ConstructionRemove(r)) => {
            out.kind = "construction-remove".to_owned();
            out.definition = Some(r.definition);
            out.removed_flag = Some(r.removed);
            out.preview = Some(summary_dto(r.preview));
        }
        CommandResult::Modeling(ModelingResult::DeformDefine(r)) => {
            out.kind = "deform-define".to_owned();
            out.deform_json = Some(deform_result_json(&r));
        }
        CommandResult::Modeling(ModelingResult::DeformSetValue(r)) => {
            out.kind = "deform-set-value".to_owned();
            out.deform_json = Some(deform_result_json(&r));
        }
        CommandResult::Modeling(ModelingResult::DeformReset(r)) => {
            out.kind = "deform-reset".to_owned();
            out.deform_json = Some(deform_result_json(&r));
        }
        CommandResult::Modeling(ModelingResult::HairstyleDefine(r)) => {
            out.kind = "hairstyle-define".to_owned();
            out.hairstyle_json = Some(hairstyle_result_json(&r));
        }
        CommandResult::Modeling(ModelingResult::HairstyleReplace(r)) => {
            out.kind = "hairstyle-replace".to_owned();
            out.hairstyle_json = Some(hairstyle_result_json(&r));
        }
        CommandResult::Modeling(ModelingResult::HairstyleMount(r)) => {
            out.kind = "hairstyle-mount".to_owned();
            out.hairstyle_json = Some(hairstyle_result_json(&r));
        }
        CommandResult::Modeling(ModelingResult::HairstyleUnmount(r)) => {
            out.kind = "hairstyle-unmount".to_owned();
            out.hairstyle_json = Some(hairstyle_result_json(&r));
        }
        CommandResult::Modeling(ModelingResult::SetMaterialStyle(r)) => {
            out.kind = "set-material-style".to_owned();
            out.slot = Some(r.slot);
            out.style = Some(material_style_dto(r.style));
        }
        CommandResult::Modeling(ModelingResult::SetTextureBinding(r)) => {
            out.kind = "set-texture-binding".to_owned();
            out.slot = Some(r.slot);
            out.usage = Some(r.usage.name().to_owned());
            out.texture = Some(Nullable(r.binding.as_ref().map(|binding| binding.texture)));
            out.binding = r.binding.map(texture_binding_dto);
        }
        CommandResult::Modeling(ModelingResult::SetOutline(r)) => {
            out.kind = "set-outline".to_owned();
            out.outline = Some(outline_style_dto(r.style));
        }
        CommandResult::Modeling(ModelingResult::SetMaterialOutline(r)) => {
            out.kind = "set-material-outline".to_owned();
            out.slot = Some(r.slot);
            out.outline = r.style.map(outline_style_dto);
        }
        CommandResult::Modeling(ModelingResult::SetGroupOutline(r)) => {
            out.kind = "set-group-outline".to_owned();
            out.definition = Some(r.definition);
            out.group = Some(r.group);
            out.outline = r.style.map(outline_style_dto);
        }
        CommandResult::Modeling(ModelingResult::DefineSurfaceRegion(r)) => {
            out.kind = "define-surface-region".to_owned();
            out.definition = Some(r.definition);
            out.surface = Some(r.surface);
            out.region = Some(r.region);
        }
        CommandResult::Modeling(ModelingResult::SetSurfacePatch(r)) => {
            out.kind = "set-surface-patch".to_owned();
            out.id = Some(r.id);
            out.surface = Some(r.surface);
            out.region = Some(r.region);
        }
        CommandResult::Modeling(ModelingResult::RemoveSurfacePatch(r)) => {
            out.kind = "remove-surface-patch".to_owned();
            out.id = Some(r.id);
            out.removed_flag = Some(r.removed);
        }
        CommandResult::Modeling(ModelingResult::SetCornerNormals(r)) => {
            out.kind = "set-corner-normals".to_owned();
            out.definition = Some(r.definition);
            out.corners = Some(r.corners);
            out.vertices_count = Some(r.vertices);
        }
        CommandResult::Modeling(ModelingResult::SetVertexNormals(r)) => {
            out.kind = "set-vertex-normals".to_owned();
            out.definition = Some(r.definition);
            out.corners = Some(r.corners);
            out.vertices_count = Some(r.vertices);
        }
        CommandResult::Modeling(ModelingResult::OffsetNormals(r)) => {
            out.kind = "offset-normals".to_owned();
            out.definition = Some(r.definition);
            out.corners = Some(r.corners);
            out.vertices_count = Some(r.vertices);
        }
        CommandResult::Modeling(ModelingResult::RelaxNormals(r)) => {
            out.kind = "relax-normals".to_owned();
            out.definition = Some(r.definition);
            out.corners = Some(r.corners);
            out.vertices_count = Some(r.vertices);
        }
        CommandResult::Modeling(ModelingResult::ClearNormals(r)) => {
            out.kind = "clear-normals".to_owned();
            out.definition = Some(r.definition);
            out.corners = Some(r.corners);
            out.vertices_count = Some(r.vertices);
        }
        CommandResult::Modeling(ModelingResult::ValidateNormals(r)) => {
            out.kind = "validate-normals".to_owned();
            out.normals = Some(NormalsReportDto {
                definition: r.definition,
                corners: r.corners,
                vertices: r.vertices,
                flipped: r.flipped,
                invalid: r.invalid,
                unreferenced: r.unreferenced,
                mean_alignment: r.mean_alignment,
            });
        }
    }
    out
}

#[derive(Default)]
#[object]
struct DocumentCountsDto {
    definitions: usize,
    objects: usize,
    visible_objects: usize,
    vertices: usize,
    faces: usize,
    materials: usize,
    textures: usize,
    clips: usize,
    joints: usize,
}

#[object]
struct MeshSummaryDto {
    definition: u32,
    name: String,
    vertices: usize,
    faces: usize,
    bounds: BoundsDto,
    groups: Vec<String>,
    uv_corners: usize,
    seams: usize,
    modifiers: usize,
    evaluated_faces: usize,
    evaluated_vertices: usize,
    stack_ok: bool,
    skinned: bool,
    weighted_vertices: usize,
    morphs: usize,
}

#[object]
struct MaterialSummaryDto {
    name: String,
    color: String,
    texture: Option<u16>,
    normal_texture: Option<u16>,
    metallic_roughness_texture: Option<u16>,
}

#[object]
struct MaterialOverrideDto {
    slot: u16,
    material: u16,
}

#[object]
struct ObjectSummaryDto {
    id: u32,
    name: String,
    definition: u32,
    visible: bool,
    material_overrides: Vec<MaterialOverrideDto>,
    world_bounds: Nullable<BoundsDto>,
}

#[object]
struct DocumentSummaryDto {
    schema: String,
    revision: u32,
    counts: DocumentCountsDto,
    previews: Vec<MeshSummaryDto>,
    materials: Vec<MaterialSummaryDto>,
    clips: Vec<String>,
    objects: Vec<ObjectSummaryDto>,
    models: Vec<ModelRecordDto>,
    world_bounds: BoundsDto,
}

#[derive(Default)]
#[object(deny_unknown_fields)]
struct DiagnoseRequestDto {
    definition: Option<u32>,
    tolerance: Option<f32>,
    stage: Option<String>,
}

#[object]
struct DiagnosedEdgeDto {
    a: u32,
    b: u32,
}

#[object]
struct BoundsDto {
    min: [f32; 3],
    max: [f32; 3],
}

#[object]
struct MeshDiagnosisDto {
    definition: u32,
    name: String,
    stage: String,
    modifiers: usize,
    closed: bool,
    boundary_edges: Vec<DiagnosedEdgeDto>,
    non_manifold_edges: Vec<DiagnosedEdgeDto>,
    degenerate_faces: Vec<u32>,
    duplicate_vertices: Vec<Vec<u32>>,
    dangling_faces: Vec<u32>,
    surface_area: f32,
    signed_volume: f32,
    bounds: BoundsDto,
}

#[object]
struct DiagnoseResultDto {
    tolerance: f32,
    closed: bool,
    meshes: Vec<MeshDiagnosisDto>,
}

#[derive(Default)]
#[object(deny_unknown_fields)]
struct EvaluateRequestDto {
    pose: Option<PoseDto>,
    clip: Option<RenderClipDto>,
    fps: Option<f32>,
}

#[object]
struct EvaluatedJointDto {
    name: String,
    parent: Nullable<String>,
    head: [f32; 3],
    tail: [f32; 3],
    length: f32,
    rotation: [f32; 4],
    translation: [f32; 3],
    world: Vec<f32>,
}

#[object]
struct EvaluatedMorphDto {
    definition: u32,
    morph: String,
    weight: f32,
}

#[object]
struct EvaluatedObjectDto {
    id: u32,
    name: String,
    source_definition: u32,
    visible: bool,
    definition: Option<u32>,
    transform: Option<Vec<f32>>,
    offset: Option<[f32; 3]>,
    vertices: Option<Vec<VertexDto>>,
}

#[object]
struct EvaluationDto {
    revision: u32,
    frame: Nullable<f32>,
    fps: f32,
    time_seconds: Nullable<f32>,
    joints: Vec<EvaluatedJointDto>,
    morphs: Vec<EvaluatedMorphDto>,
    materials: Vec<MaterialSummaryDto>,
    objects: Vec<EvaluatedObjectDto>,
}

#[object(deny_unknown_fields)]
struct AnchorDto {
    name: String,
    object: String,
    vertex: u32,
}

#[derive(Default)]
#[object(deny_unknown_fields)]
struct CheckRequestDto {
    pose: Option<PoseDto>,
    clip: Option<RenderClipDto>,
    anchors: Option<Vec<AnchorDto>>,
    rest_tolerance_mm: Option<f32>,
}

#[object]
struct CheckFindingDto {
    code: String,
    severity: String,
    message: String,
    object: Option<String>,
    definition: Option<u32>,
    joint: Option<String>,
}

#[object]
struct TopologyCheckDto {
    definition: u32,
    name: String,
    closed: bool,
    boundary_edges: usize,
    non_manifold_edges: usize,
    degenerate_faces: usize,
    duplicate_vertices: usize,
    dangling_faces: usize,
    surface_area: f32,
    signed_volume: f32,
}

#[object]
struct WeightsCheckDto {
    skinned_definitions: usize,
    bound_vertices: usize,
    max_sum_error: f32,
    max_influences: usize,
    valid: bool,
}

#[object]
struct MorphCheckDto {
    definition: u32,
    name: String,
    weight: f32,
    moved_vertices: usize,
    valid: bool,
}

#[object]
struct RestCheckDto {
    tolerance_mm: f32,
    objects: usize,
    max_error_mm: f32,
    max_error_object: String,
    max_error_vertex: u32,
}

#[object]
struct LimitCheckDto {
    joint: String,
    degrees: f32,
    low: f32,
    high: f32,
}

#[object]
struct StrainCheckDto {
    objects: usize,
    max_stretch: f32,
    min_stretch: f32,
    max_stretch_object: String,
    max_stretch_edge: [u32; 2],
    min_area_mm2: f32,
    flipped_faces: usize,
    degenerate_faces: usize,
}

#[object]
struct AnchorCheckDto {
    name: String,
    object: String,
    vertex: u32,
    rest_mm: [f32; 3],
    posed_mm: [f32; 3],
    displacement_mm: f32,
}

#[object]
struct CheckReportDto {
    revision: u32,
    ok: bool,
    topology: Vec<TopologyCheckDto>,
    weights: WeightsCheckDto,
    morphs: Vec<MorphCheckDto>,
    rest: RestCheckDto,
    limits: Vec<LimitCheckDto>,
    strain: StrainCheckDto,
    anchors: Vec<AnchorCheckDto>,
    findings: Vec<CheckFindingDto>,
}

#[object]
struct IdDeltaDto {
    before: usize,
    after: usize,
    kept: usize,
    added: Vec<u32>,
    removed: Vec<u32>,
}

#[object]
struct TopologyDeltaDto {
    vertices: IdDeltaDto,
    faces: IdDeltaDto,
}

#[object]
struct DefinitionChangeDto {
    id: u32,
    kind: String,
    reasons: Vec<String>,
    name: String,
    topology: Option<TopologyDeltaDto>,
}

#[object]
struct ObjectChangeDto {
    id: u32,
    kind: String,
    reasons: Vec<String>,
    name: String,
}

#[object]
struct MaterialChangeDto {
    slot: u32,
    name: String,
    change: String,
}

#[object]
struct TextureChangeDto {
    index: u32,
    name: String,
    change: String,
}

#[object]
struct ClipChangeDto {
    name: String,
    change: String,
}

/// One object/slot override that changed in a styling report.
#[object]
struct ObjectStyleChangeDto {
    object: u32,
    slot: u16,
}

/// Styling scope of one edit.
#[object]
struct StylingChangeDto {
    material_slots: Vec<u16>,
    object_styles: Vec<ObjectStyleChangeDto>,
    surfaces: bool,
    bindings: bool,
    outline: bool,
    material_outlines: bool,
    group_outlines: bool,
    normals: bool,
    display: bool,
}

#[object]
struct ChangeSetDto {
    definitions: Vec<DefinitionChangeDto>,
    objects: Vec<ObjectChangeDto>,
    affected: Vec<u32>,
    materials: Vec<MaterialChangeDto>,
    textures: Vec<TextureChangeDto>,
    skeleton: Option<String>,
    clips: Vec<ClipChangeDto>,
    audio: Option<String>,
    models: Option<String>,
    styling: StylingChangeDto,
}

#[object(deny_unknown_fields)]
struct StampDto {
    revision: u32,
}

#[object(deny_unknown_fields)]
struct VerticesRequestDto {
    definition: u32,
}

#[object(deny_unknown_fields)]
struct VertexDto {
    id: u32,
    position: [f32; 3],
}

#[object(deny_unknown_fields)]
struct VerticesResultDto {
    definition: u32,
    vertices: Vec<VertexDto>,
}

#[object(deny_unknown_fields)]
struct ExportObjRequestDto {
    definition: Option<u32>,
    name: Option<String>,
    precision: Option<usize>,
    stage: Option<String>,
}

#[object(deny_unknown_fields)]
struct CurveDto {
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
}

#[object(deny_unknown_fields)]
struct RotationKeyDto {
    at: i32,
    axis: [f32; 3],
    degrees: f32,
    ease: Option<String>,
    curve: Option<CurveDto>,
}

#[object(deny_unknown_fields)]
struct RotationTrackDto {
    joint: String,
    keys: Vec<RotationKeyDto>,
}

#[object(deny_unknown_fields)]
struct TranslationKeyDto {
    at: i32,
    offset: [f32; 3],
    ease: Option<String>,
    curve: Option<CurveDto>,
}

#[object(deny_unknown_fields)]
struct TranslationTrackDto {
    joint: String,
    keys: Vec<TranslationKeyDto>,
}

#[object(deny_unknown_fields)]
struct WeightKeyDto {
    at: i32,
    weight: f32,
    ease: Option<String>,
    curve: Option<CurveDto>,
}

#[object(deny_unknown_fields)]
struct MorphTrackDto {
    definition: u32,
    morph: String,
    keys: Vec<WeightKeyDto>,
}

#[object(deny_unknown_fields)]
struct ObjectKeyDto {
    at: i32,
    offset: [f32; 3],
    ease: Option<String>,
    curve: Option<CurveDto>,
}

#[object(deny_unknown_fields)]
struct ObjectTrackDto {
    object: String,
    keys: Vec<ObjectKeyDto>,
}

#[object(deny_unknown_fields)]
struct ClipWindowDto {
    start: u32,
    len: u32,
    loop_mode: Option<String>,
}

#[object(deny_unknown_fields)]
struct ClipDto {
    fbx_motion_json: Option<String>,
    vmd_motion_json: Option<String>,
    timed_motion_json: Option<String>,
    name: String,
    length: i32,
    loop_mode: Option<String>,
    window: Option<ClipWindowDto>,
    tracks: Option<Vec<RotationTrackDto>>,
    translations: Option<Vec<TranslationTrackDto>>,
    objects: Option<Vec<ObjectTrackDto>>,
    morphs: Option<Vec<MorphTrackDto>>,
}

#[object(deny_unknown_fields)]
struct SampleRequestDto {
    joints: Vec<JointDto>,
    clip: ClipDto,
    frame: f32,
    clamp: Option<bool>,
}

#[object(deny_unknown_fields)]
struct SampledRotationDto {
    joint: String,
    axis: [f32; 3],
    degrees: f32,
}

#[object(deny_unknown_fields)]
struct SampleResultDto {
    rotations: Vec<SampledRotationDto>,
    clamped: Vec<String>,
    frame: f32,
    length: i32,
    loop_mode: String,
}

#[derive(Default)]
#[object(deny_unknown_fields)]
struct GlbOptionsDto {
    generator: Option<String>,
    fps: Option<f32>,
    animations: Option<Vec<ClipDto>>,
    clips: Option<Vec<String>>,
}

#[object(deny_unknown_fields)]
struct GlbLossDto {
    code: String,
    disposition: String,
    target: String,
    detail: String,
}

#[object(deny_unknown_fields)]
struct GlbExportDto {
    bytes: usize,
    glb: Bytes,
    losses: Vec<GlbLossDto>,
}

/// One external resource of a static export.
#[object(deny_unknown_fields)]
struct StaticExportResourceDto {
    path: String,
    data: Bytes,
}

/// One explicit static-export loss entry.
#[object(deny_unknown_fields)]
struct StaticExportLossDto {
    code: String,
    target: String,
    detail: String,
}

/// One static export result with bytes, external resources and losses.
#[object(deny_unknown_fields)]
struct StaticExportDto {
    format: String,
    bytes: usize,
    data: Bytes,
    resources: Vec<StaticExportResourceDto>,
    losses: Vec<StaticExportLossDto>,
}

#[object(deny_unknown_fields)]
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

#[object(deny_unknown_fields)]
struct TransformRigidRequestDto {
    frame: RigidFrameDto,
    points: Option<Vec<[f32; 3]>>,
    vectors: Option<Vec<[f32; 3]>>,
}

#[object(deny_unknown_fields)]
struct TransformRigidResultDto {
    points: Vec<[f32; 3]>,
    vectors: Vec<[f32; 3]>,
}

#[object(deny_unknown_fields)]
struct ComposeRigidRequestDto {
    outer: RigidFrameDto,
    inners: Option<Vec<RigidFrameDto>>,
}

#[object(deny_unknown_fields)]
struct ComposeRigidResultDto {
    frames: Vec<RigidFrameDto>,
}

#[object(deny_unknown_fields)]
struct ProjectionDto {
    kind: String,
    vertical_size: Option<f32>,
    vertical_fov_degrees: Option<f32>,
}

#[object(deny_unknown_fields)]
struct CameraDto {
    eye: [f32; 3],
    target: [f32; 3],
    up: Option<[f32; 3]>,
    projection: ProjectionDto,
    near: Option<f32>,
    far: Option<f32>,
}

#[object(deny_unknown_fields)]
struct ShadeDto {
    background: Option<[u8; 3]>,
    clay: Option<[u8; 3]>,
    light: Option<[f32; 3]>,
    ambient: Option<f32>,
}

#[object(deny_unknown_fields)]
struct BoneDto {
    head: [f32; 3],
    tail: [f32; 3],
}

#[object(deny_unknown_fields)]
struct HingeDto {
    axis: [f32; 3],
    low: f32,
    high: f32,
}

#[object(deny_unknown_fields)]
struct JointDto {
    name: String,
    parent: Option<String>,
    head: [f32; 3],
    tail: [f32; 3],
    up: [f32; 3],
    hinge: Option<HingeDto>,
}

#[object(deny_unknown_fields)]
struct RotationDto {
    joint: String,
    axis: [f32; 3],
    degrees: f32,
}

#[object(deny_unknown_fields)]
struct TranslationDto {
    joint: String,
    offset: [f32; 3],
}

#[object(deny_unknown_fields)]
struct PoseDto {
    joints: Vec<JointDto>,
    rotations: Option<Vec<RotationDto>>,
    translations: Option<Vec<TranslationDto>>,
    clamp: Option<bool>,
}

#[object(deny_unknown_fields)]
struct RenderClipDto {
    fps: Option<f32>,
    name: String,
    frame: f32,
}

/// Non-persistent observation contributions for one render answer.
///
/// Only `backend: "gpu"` consumes `look`, `studio`, `samples` and `diagnostic`;
/// the software path keeps ignoring them so a host cannot silently ask for a
/// hardware appearance and receive a CPU raster.
#[object(deny_unknown_fields)]
struct RenderObservationDto {
    backend: Option<String>,
    samples: Option<u32>,
    look: Option<RenderLookDto>,
    studio: Option<RenderStudioDto>,
    diagnostic: Option<String>,
    specular_scale: Option<f32>,
}

/// Studio rig fed to the hardware appearance pass.
#[derive(Clone)]
#[object(deny_unknown_fields)]
struct RenderStudioDto {
    light_extent: Option<[f32; 2]>,
    key_strength: Option<f32>,
    environment: Option<f32>,
    shadows: Option<bool>,
}

/// Versioned appearance preset; the core resolves the family and defaults.
#[derive(Clone)]
#[object(deny_unknown_fields)]
struct RenderLookDto {
    kind: String,
    version: u32,
    exposure: Option<f32>,
    tone_mapping: Option<bool>,
    bands: Option<u32>,
    shadow_tint: Option<[f32; 3]>,
    rim: Option<f32>,
    outline: Option<f32>,
    bloom: Option<f32>,
    highlight_tint: Option<[f32; 3]>,
    broad_roughness: Option<f32>,
    narrow_roughness: Option<f32>,
    narrow_weight: Option<f32>,
    face_protection: Option<f32>,
}

impl RenderLookDto {
    fn into_core(self) -> Result<review::RenderLook> {
        let mut look = review::RenderLook::preset(Some(&self.kind), self.version).map_err(native_error)?;
        if matches!(look.kind, review::LookKind::Toon) {
            if self.broad_roughness.is_some() || self.narrow_roughness.is_some() || self.narrow_weight.is_some() || self.highlight_tint.is_some() {
                return Err(native_error(Error::unsupported("physical highlight controls require a physical look")));
            }
        } else if self.bands.is_some() || self.shadow_tint.is_some() || self.rim.is_some() || self.outline.is_some() {
            return Err(native_error(Error::unsupported("bands, shadow tint, outline and rim are Toon controls")));
        }
        look.exposure = self.exposure.unwrap_or(look.exposure);
        look.tone_mapping = self.tone_mapping.unwrap_or(look.tone_mapping);
        if let Some(bands) = self.bands {
            look.bands = u8::try_from(bands).map_err(|_| native_error(Error::invalid_input("invalid band count")))?;
        }
        look.shadow_tint = self.shadow_tint.unwrap_or(look.shadow_tint);
        look.rim = self.rim.unwrap_or(look.rim);
        look.outline = self.outline.unwrap_or(look.outline);
        look.bloom = self.bloom.unwrap_or(look.bloom);
        look.highlight_tint = self.highlight_tint.unwrap_or(look.highlight_tint);
        look.lobes = [self.broad_roughness, self.narrow_roughness, self.narrow_weight];
        look.face_protection = self.face_protection;
        Ok(look)
    }
}

/// Device evidence for a frame that really ran on hardware.
#[object(deny_unknown_fields)]
struct GpuEvidenceDto {
    adapter: String,
    samples: u32,
    draws: u32,
    gpu_micros: Option<f64>,
    stages: Option<[f64; 4]>,
    readback_bytes: usize,
    layers: u32,
    hdr: bool,
    peak: f32,
    over_one: usize,
    prepare_ms: f64,
    submit_ms: f64,
    display_ms: f64,
    png_ms: f64,
}

#[object(deny_unknown_fields)]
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
    clip: Option<RenderClipDto>,
    observation: Option<RenderObservationDto>,
}

#[object(deny_unknown_fields)]
struct RenderResultDto {
    width: u32,
    height: u32,
    covered_pixels: usize,
    revision: u32,
    images: HashMap<String, Bytes>,
    gpu: Option<GpuEvidenceDto>,
    linear_rgba16f: Option<Bytes>,
}

#[object(deny_unknown_fields)]
struct PickRequestDto {
    camera: CameraDto,
    width: u32,
    height: u32,
    x: u32,
    y: u32,
    pose: Option<PoseDto>,
    clip: Option<RenderClipDto>,
}

#[object(deny_unknown_fields)]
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

#[object(deny_unknown_fields)]
struct PickResultDto {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    hit: Nullable<PickHitDto>,
}

fn id_delta_dto(delta: change::IdDelta) -> IdDeltaDto {
    IdDeltaDto { before: delta.before, after: delta.after, kept: delta.kept, added: delta.added, removed: delta.removed }
}

fn change_set_dto(changes: change::ChangeSet, styling: change::StylingChange) -> ChangeSetDto {
    ChangeSetDto {
        styling: StylingChangeDto {
            material_slots: styling.material_slots,
            object_styles: styling.object_styles.into_iter().map(|entry| ObjectStyleChangeDto { object: entry.object, slot: entry.slot }).collect(),
            surfaces: styling.surfaces,
            bindings: styling.bindings,
            outline: styling.outline,
            material_outlines: styling.material_outlines,
            group_outlines: styling.group_outlines,
            normals: styling.normals,
            display: styling.display,
        },
        definitions: changes
            .definitions
            .into_iter()
            .map(|item| DefinitionChangeDto {
                id: item.id,
                kind: change::presence_name(item.kind).to_owned(),
                reasons: item.reasons.into_iter().map(|reason| change::definition_reason_name(reason).to_owned()).collect(),
                name: item.name,
                topology: item.topology.map(|topology| TopologyDeltaDto {
                    vertices: id_delta_dto(topology.vertices),
                    faces: id_delta_dto(topology.faces),
                }),
            })
            .collect(),
        objects: changes
            .objects
            .into_iter()
            .map(|item| ObjectChangeDto {
                id: item.id,
                kind: change::presence_name(item.kind).to_owned(),
                reasons: item.reasons.into_iter().map(|reason| change::object_reason_name(reason).to_owned()).collect(),
                name: item.name,
            })
            .collect(),
        affected: changes.affected,
        materials: changes
            .materials
            .into_iter()
            .map(|item| MaterialChangeDto { slot: item.slot, name: item.name, change: change::presence_name(item.change).to_owned() })
            .collect(),
        textures: changes
            .textures
            .into_iter()
            .map(|item| TextureChangeDto { index: item.index, name: item.name, change: change::presence_name(item.change).to_owned() })
            .collect(),
        skeleton: changes.skeleton.map(|value| change::presence_name(value).to_owned()),
        clips: changes
            .clips
            .into_iter()
            .map(|item| ClipChangeDto { name: item.name, change: change::presence_name(item.change).to_owned() })
            .collect(),
        audio: changes.audio.map(|value| change::presence_name(value).to_owned()),
        models: changes.models.map(|value| change::presence_name(value).to_owned()),
    }
}

fn check_request_into_core(request: CheckRequestDto) -> doc::CheckOptions {
    doc::CheckOptions {
        pose: request.pose.map(pose_into_core),
        clip: request.clip.map(|clip| review::RenderClip { fps: clip.fps, name: clip.name, frame: clip.frame }),
        anchors: request
            .anchors
            .unwrap_or_default()
            .into_iter()
            .map(|anchor| check::AnchorSpec { name: anchor.name, object: anchor.object, vertex: anchor.vertex })
            .collect(),
        rest_tolerance_mm: request.rest_tolerance_mm,
    }
}

fn check_report_dto(report: check::CheckReport) -> CheckReportDto {
    CheckReportDto {
        revision: report.revision,
        ok: report.ok,
        topology: report
            .topology
            .into_iter()
            .map(|item| TopologyCheckDto {
                definition: item.definition,
                name: item.name,
                closed: item.closed,
                boundary_edges: item.boundary_edges,
                non_manifold_edges: item.non_manifold_edges,
                degenerate_faces: item.degenerate_faces,
                duplicate_vertices: item.duplicate_vertices,
                dangling_faces: item.dangling_faces,
                surface_area: item.surface_area,
                signed_volume: item.signed_volume,
            })
            .collect(),
        weights: WeightsCheckDto {
            skinned_definitions: report.weights.skinned_definitions,
            bound_vertices: report.weights.bound_vertices,
            max_sum_error: report.weights.max_sum_error,
            max_influences: report.weights.max_influences,
            valid: report.weights.valid,
        },
        morphs: report
            .morphs
            .into_iter()
            .map(|item| MorphCheckDto {
                definition: item.definition,
                name: item.name,
                weight: item.weight,
                moved_vertices: item.moved_vertices,
                valid: item.valid,
            })
            .collect(),
        rest: RestCheckDto {
            tolerance_mm: report.rest.tolerance_mm,
            objects: report.rest.objects,
            max_error_mm: report.rest.max_error_mm,
            max_error_object: report.rest.max_error_object,
            max_error_vertex: report.rest.max_error_vertex,
        },
        limits: report
            .limits
            .into_iter()
            .map(|item| LimitCheckDto { joint: item.joint, degrees: item.degrees, low: item.low, high: item.high })
            .collect(),
        strain: StrainCheckDto {
            objects: report.strain.objects,
            max_stretch: report.strain.max_stretch,
            min_stretch: report.strain.min_stretch,
            max_stretch_object: report.strain.max_stretch_object,
            max_stretch_edge: report.strain.max_stretch_edge,
            min_area_mm2: report.strain.min_area_mm2,
            flipped_faces: report.strain.flipped_faces,
            degenerate_faces: report.strain.degenerate_faces,
        },
        anchors: report
            .anchors
            .into_iter()
            .map(|item| AnchorCheckDto {
                name: item.name,
                object: item.object,
                vertex: item.vertex,
                rest_mm: item.rest_mm,
                posed_mm: item.posed_mm,
                displacement_mm: item.displacement_mm,
            })
            .collect(),
        findings: report
            .findings
            .into_iter()
            .map(|item| CheckFindingDto {
                code: item.code,
                severity: item.severity,
                message: item.message,
                object: item.object,
                definition: item.definition,
                joint: item.joint,
            })
            .collect(),
    }
}

fn curve_into_core(curve: CurveDto) -> clip::Curve {
    clip::Curve { x1: curve.x1, y1: curve.y1, x2: curve.x2, y2: curve.y2 }
}

fn ease_from(name: Option<String>) -> Result<clip::Ease> {
    match name {
        None => Ok(clip::Ease::Linear),
        Some(name) => clip::ease_named(&name).map_err(native_error),
    }
}

fn loop_mode_from(name: Option<String>) -> Result<clip::LoopMode> {
    match name {
        None => Ok(clip::LoopMode::Once),
        Some(name) => clip::loop_mode_named(&name).map_err(native_error),
    }
}

fn clip_into_core(value: ClipDto) -> Result<clip::ClipDeclaration> {
    let window = match value.window {
        None => None,
        Some(window) => Some(clip::TimeWindow { start: window.start, len: window.len, loop_mode: loop_mode_from(window.loop_mode)? }),
    };
    let mut tracks = Vec::new();
    for track in value.tracks.unwrap_or_default() {
        let mut keys = Vec::with_capacity(track.keys.len());
        for key in track.keys {
            keys.push(clip::RotationKey {
                at: key.at,
                axis: key.axis,
                degrees: key.degrees,
                ease: ease_from(key.ease)?,
                curve: key.curve.map(curve_into_core),
            });
        }
        tracks.push(clip::RotationTrack { joint: track.joint, keys });
    }
    let mut translations = Vec::new();
    for track in value.translations.unwrap_or_default() {
        let mut keys = Vec::with_capacity(track.keys.len());
        for key in track.keys {
            keys.push(clip::TranslationKey {
                at: key.at,
                offset: key.offset,
                ease: ease_from(key.ease)?,
                curve: key.curve.map(curve_into_core),
            });
        }
        translations.push(clip::TranslationTrack { joint: track.joint, keys });
    }
    let mut objects = Vec::new();
    for track in value.objects.unwrap_or_default() {
        let mut keys = Vec::with_capacity(track.keys.len());
        for key in track.keys {
            keys.push(clip::ObjectKey {
                at: key.at,
                offset: key.offset,
                ease: ease_from(key.ease)?,
                curve: key.curve.map(curve_into_core),
            });
        }
        objects.push(clip::ObjectTrack { object: track.object, keys });
    }
    let mut morphs = Vec::new();
    for track in value.morphs.unwrap_or_default() {
        let mut keys = Vec::with_capacity(track.keys.len());
        for key in track.keys {
            keys.push(clip::WeightKey { at: key.at, weight: key.weight, ease: ease_from(key.ease)?, curve: key.curve.map(curve_into_core) });
        }
        morphs.push(clip::MorphTrack { definition: track.definition, morph: track.morph, keys });
    }
    Ok(clip::ClipDeclaration {
        fbx_motion: value.fbx_motion_json.as_deref().map(open3d::exchange::decode_fbx_motion).transpose().map_err(native_error)?,
        vmd_motion: value.vmd_motion_json.as_deref().map(open3d::exchange::decode_vmd_motion).transpose().map_err(native_error)?,
        timed_motion: value.timed_motion_json.as_deref().map(open3d::exchange::decode_timed_motion).transpose().map_err(native_error)?,
        binary_expression: false,
        expression_overrides: None,
        material_poses: Vec::new(),
        name: value.name,
        length: value.length,
        loop_mode: loop_mode_from(value.loop_mode)?,
        window,
        tracks,
        translations,
        objects,
        morphs,
    })
}

impl CameraDto {
    fn into_core(self) -> Result<review::Camera> {
        let projection = review::projection(&self.projection.kind, self.projection.vertical_size, self.projection.vertical_fov_degrees)
            .map_err(native_error)?;
        review::camera(self.eye, self.target, self.up, projection, self.near, self.far).map_err(native_error)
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

#[object(deny_unknown_fields)]
struct PosedJointDto {
    name: String,
    head: [f32; 3],
    tail: [f32; 3],
    length: f32,
}

#[object(deny_unknown_fields)]
struct PoseResultDto {
    joints: Vec<PosedJointDto>,
    clamped: Vec<String>,
}

#[object(deny_unknown_fields)]
struct InfluenceDto {
    joint: String,
    weight: f32,
}

#[object(deny_unknown_fields)]
struct TrsDto {
    translation: Option<[f32; 3]>,
    rotation: Option<[f32; 4]>,
    scale: Option<[f32; 3]>,
    pivot: Option<[f32; 3]>,
}

#[object(deny_unknown_fields)]
struct DeformRequestDto {
    joints: Vec<JointDto>,
    rotations: Option<Vec<RotationDto>>,
    translations: Option<Vec<TranslationDto>>,
    clamp: Option<bool>,
    node: Option<TrsDto>,
    positions: Vec<[f32; 3]>,
    influences: Vec<Vec<InfluenceDto>>,
    correctives: Option<Vec<PoseCorrectiveDto>>,
}

#[object(deny_unknown_fields)]
struct DeformResultDto {
    positions: Vec<[f32; 3]>,
}

#[object(deny_unknown_fields)]
struct PoseCorrectiveKeyDto {
    degrees: f32,
    weight: f32,
}

#[object(deny_unknown_fields)]
struct PoseCorrectiveDto {
    name: String,
    joint: String,
    axis: [f32; 3],
    space: String,
    curve: Vec<PoseCorrectiveKeyDto>,
    deltas: Vec<[f32; 3]>,
}

#[object(deny_unknown_fields)]
struct CorrectiveWeightDto {
    name: String,
    weight: f32,
}

#[object(deny_unknown_fields)]
struct CorrectedDeformResultDto {
    positions: Vec<[f32; 3]>,
    correctives: Vec<CorrectiveWeightDto>,
}

#[object(deny_unknown_fields)]
struct DeformParameterDto {
    name: String,
    unit: String,
    scope: String,
    range: [f32; 2],
    default: f32,
    positive: Vec<[f32; 3]>,
    negative: Vec<[f32; 3]>,
    source_to_render: Vec<u32>,
}

#[object(deny_unknown_fields)]
struct DeformJointLimitDto {
    a: String,
    b: String,
    min_sum: f32,
    max_sum: f32,
}

#[object(deny_unknown_fields)]
struct DeformLibraryDto {
    name: String,
    render_vertex_count: u32,
    parameters: Vec<DeformParameterDto>,
    joint_limits: Option<Vec<DeformJointLimitDto>>,
    locked_vertices: Option<Vec<u32>>,
}

#[object(deny_unknown_fields)]
struct DeformSettingDto {
    name: String,
    value: f32,
}

#[object(deny_unknown_fields)]
struct DeformScopeDeltasDto {
    scope: String,
    deltas: Vec<[f32; 3]>,
}

#[object(deny_unknown_fields)]
struct EvaluatedDeformParameterDto {
    name: String,
    scope: String,
    value: f32,
    active: bool,
}

#[object(deny_unknown_fields)]
struct DeformEvaluationDto {
    deltas: Vec<[f32; 3]>,
    by_scope: Vec<DeformScopeDeltasDto>,
    parameters: Vec<EvaluatedDeformParameterDto>,
    locked_vertices: Vec<u32>,
}

#[object(deny_unknown_fields)]
struct IkRequestDto {
    head: [f32; 3],
    joint: [f32; 3],
    end: [f32; 3],
    target: [f32; 3],
    pole: [f32; 3],
}

#[object(deny_unknown_fields)]
struct IkSolutionDto {
    elbow: [f32; 3],
    effector: [f32; 3],
    reached: bool,
    residual: f32,
}

fn into_render_request(request: RenderRequestDto) -> Result<review::RenderRequest> {
    let camera = request.camera.into_core()?;
    let passes = review::passes_named(request.passes.as_deref()).map_err(native_error)?;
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
        clip: request.clip.map(|clip| review::RenderClip { fps: clip.fps, name: clip.name, frame: clip.frame }),
        options,
    })
}

fn into_pick_request(request: PickRequestDto) -> Result<review::PickRequest> {
    Ok(review::PickRequest {
        camera: request.camera.into_core()?,
        width: request.width,
        height: request.height,
        x: request.x,
        y: request.y,
        pose: request.pose.map(pose_into_core),
        clip: request.clip.map(|clip| review::RenderClip { fps: clip.fps, name: clip.name, frame: clip.frame }),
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
        gpu: None,
        linear_rgba16f: None,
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

/// Opaque credential of one resident project session state.
#[object(deny_unknown_fields)]
struct SessionCredentialDto {
    /// Session identity (`session-<n>`); a reopen yields a different value.
    project: String,
    /// Session generation, moved on close.
    generation: u32,
    /// Monotonic state serial; every accepted state move consumes one.
    serial: f64,
    /// Document revision this state carries.
    revision: u32,
    /// Live transaction candidate (`candidate-<n>`) or `null` for committed state.
    candidate: Option<String>,
}

/// Host request for one immutable observation ticket.
#[object]
struct ObservationTicketRequestDto {
    channels: Option<Vec<String>>,
    backend: Option<String>,
}

impl Default for ObservationTicketRequestDto {
    fn default() -> Self {
        Self { channels: None, backend: None }
    }
}

/// Issued ticket plus the fixed session revision.
#[object]
struct ObservationTicketDto {
    revision: u32,
    ticket_revision: u32,
    channels: Vec<String>,
    ticket: String,
}

/// Actual work counters of the resident session's layered caches.
#[object]
struct SessionCountersDto {
    geometry_builds: f64,
    assembly_evaluations: f64,
    rig_evaluations: f64,
    skin_evaluations: f64,
    visibility_evaluations: f64,
    material_resolves: f64,
    texture_decodes: f64,
    gpu_uploads: f64,
    gpu_readbacks: f64,
}

fn session_counters_to_dto(counters: open3d::EvaluationCounters) -> SessionCountersDto {
    SessionCountersDto {
        geometry_builds: counters.geometry_builds as f64,
        assembly_evaluations: counters.assembly_evaluations as f64,
        rig_evaluations: counters.rig_evaluations as f64,
        skin_evaluations: counters.skin_evaluations as f64,
        visibility_evaluations: counters.visibility_evaluations as f64,
        material_resolves: counters.material_resolves as f64,
        texture_decodes: counters.texture_decodes as f64,
        gpu_uploads: counters.gpu_uploads as f64,
        gpu_readbacks: counters.gpu_readbacks as f64,
    }
}

/// One accepted command batch or undo/redo step on a resident project session.
#[object]
struct SessionAnswer {
    /// Canonical text of the author-visible document after the step.
    document: String,
    /// One typed answer per command, in command order.
    results: Vec<CommandResultDto>,
    /// Revision the step produced.
    revision: u32,
    /// Styling- and semantics-aware invalidation set of the step.
    changed: ChangeSetDto,
    /// Credential of the state the step produced.
    credential: SessionCredentialDto,
}

/// Pinned snapshot handle of a resident project session.
#[object]
struct SessionSnapshotDto {
    /// Opaque snapshot handle for later reads/restores.
    id: u32,
    /// Pinned revision.
    revision: u32,
    /// Canonical text at the pinned revision.
    text: String,
}

fn session_credential_to_dto(credential: open3d::doc::SessionCredential) -> SessionCredentialDto {
    SessionCredentialDto {
        project: format!("session-{}", credential.session),
        generation: credential.generation,
        serial: credential.serial as f64,
        revision: credential.revision,
        candidate: credential.candidate.map(|id| format!("candidate-{id}")),
    }
}

fn session_id_from_dto(dto: &SessionCredentialDto) -> Result<open3d::doc::SessionCredential> {
    let session = dto
        .project
        .strip_prefix("session-")
        .and_then(|digits| digits.parse::<u64>().ok())
        .ok_or_else(|| wae_napi::Error::new(format!("credential names unknown session `{}`", dto.project)).code("stale_session"))?;
    if !dto.serial.is_finite() || dto.serial < 0.0 || dto.serial.fract() != 0.0 {
        return Err(wae_napi::Error::invalid_input(format!("credential serial {} is not a non-negative integer", dto.serial)));
    }
    let candidate = match dto.candidate.as_deref() {
        None => None,
        Some(text) => Some(
            text.strip_prefix("candidate-")
                .and_then(|digits| digits.parse::<u64>().ok())
                .ok_or_else(|| wae_napi::Error::new(format!("credential names unknown candidate `{text}`")).code("stale_revision"))?,
        ),
    };
    Ok(open3d::doc::SessionCredential {
        session,
        generation: dto.generation,
        serial: dto.serial as u64,
        revision: dto.revision,
        candidate,
    })
}

/// Resident project session: one authoritative Rust document with history,
/// candidates, snapshots, undo/redo and save bytes owned by the live session.
struct ProjectSession {
    inner: open3d::Project,
    snapshots: HashMap<u32, open3d::doc::Snapshot>,
    next_snapshot: u32,
}

impl ProjectSession {
    fn decode_commands(&self, commands: Vec<CommandDto>) -> Result<Vec<CoreCommand>> {
        let mut decoded = Vec::with_capacity(commands.len());
        for command in commands {
            decoded.push(command_into_core(command)?);
        }
        Ok(decoded)
    }

    fn answer(&self, results: Vec<CommandResultDto>, revision: u32, changed: ChangeSetDto) -> Result<SessionAnswer> {
        Ok(SessionAnswer {
            document: self.inner.view_save().map_err(native_error)?,
            results,
            revision,
            changed,
            credential: session_credential_to_dto(self.inner.credential().map_err(native_error)?),
        })
    }

    }

#[class]
impl ProjectSession {
    /// Opens `text` when supplied, otherwise creates an empty project session.
    #[constructor]
    fn new(text: Option<String>) -> Result<Self> {
        let inner = match text {
            Some(text) => open3d::Project::open(&text).map_err(native_error)?,
            None => open3d::Project::new(),
        };
        Ok(Self { inner, snapshots: HashMap::new(), next_snapshot: 0 })
    }

    /// Credential of the author-visible state (candidate while one is open).
    #[method]
    fn credential(&self) -> Result<SessionCredentialDto> {
        Ok(session_credential_to_dto(self.inner.credential().map_err(native_error)?))
    }

    /// Author-visible revision.
    #[method]
    fn revision(&self) -> Result<u32> {
        self.inner.view_revision().map_err(native_error)
    }

    /// Whether a committed transaction can be undone.
    #[method]
    fn can_undo(&self) -> Result<bool> {
        self.inner.can_undo().map_err(native_error)
    }

    /// Whether a committed transaction can be redone.
    #[method]
    fn can_redo(&self) -> Result<bool> {
        self.inner.can_redo().map_err(native_error)
    }

    /// Whether a live transaction candidate is open.
    #[method]
    fn has_candidate(&self) -> Result<bool> {
        Ok(self.inner.has_candidate())
    }

    /// Canonical author-visible text (candidate while one is open).
    #[method]
    fn current_text(&self) -> Result<String> {
        self.inner.view_save().map_err(native_error)
    }

    /// Canonical committed text; candidates and undo history are never included.
    #[method]
    fn committed_text(&self) -> Result<String> {
        self.inner.save().map_err(native_error)
    }

    /// Applies one batch checked against an optional bare revision.
    #[method]
    fn apply(&mut self, commands: Vec<CommandDto>, base: Option<u32>) -> Result<SessionAnswer> {
        let decoded = self.decode_commands(commands)?;
        let result = self.inner.apply(&decoded, base).map_err(native_error)?;
        let results = result.results.into_iter().map(command_result_dto).collect();
        self.answer(results, result.revision, change_set_dto(result.changes, result.styling))
    }

    /// Applies one batch checked against a full opaque credential.
    #[method]
    fn apply_credential(&mut self, commands: Vec<CommandDto>, base: SessionCredentialDto) -> Result<SessionAnswer> {
        let expected = session_id_from_dto(&base)?;
        self.inner.check_credential(&expected).map_err(native_error)?;
        let decoded = self.decode_commands(commands)?;
        let result = self.inner.apply(&decoded, None).map_err(native_error)?;
        let results = result.results.into_iter().map(command_result_dto).collect();
        self.answer(results, result.revision, change_set_dto(result.changes, result.styling))
    }

    /// Previews a batch on the current text without touching committed state.
    #[method]
    fn preview(&self, commands: Vec<CommandDto>, base: Option<u32>) -> Result<ApplyAnswer> {
        let decoded = self.decode_commands(commands)?;
        let text = self.inner.view_save().map_err(native_error)?;
        let result = doc::apply_commands(&text, &decoded, base).map_err(native_error)?;
        Ok(ApplyAnswer {
            document: result.document,
            results: result.results.into_iter().map(command_result_dto).collect(),
            revision: result.revision,
            changes: change_set_dto(result.changes, result.styling),
        })
    }

    /// Applies a batch after confirming the supplied credential.
    #[method]
    fn confirm(&mut self, commands: Vec<CommandDto>, credential: SessionCredentialDto) -> Result<SessionAnswer> {
        self.apply_credential(commands, credential)
    }

    /// Undoes one committed batch checked against an optional bare revision.
    #[method]
    fn undo(&mut self, base: Option<u32>) -> Result<SessionAnswer> {
        let step = self.inner.undo(base).map_err(native_error)?;
        self.answer(Vec::new(), step.revision, change_set_dto(step.changes, step.styling))
    }

    /// Undoes one committed batch checked against a full credential.
    #[method]
    fn undo_credential(&mut self, base: SessionCredentialDto) -> Result<SessionAnswer> {
        let expected = session_id_from_dto(&base)?;
        self.inner.check_credential(&expected).map_err(native_error)?;
        let step = self.inner.undo(None).map_err(native_error)?;
        self.answer(Vec::new(), step.revision, change_set_dto(step.changes, step.styling))
    }

    /// Redoes one committed batch checked against an optional bare revision.
    #[method]
    fn redo(&mut self, base: Option<u32>) -> Result<SessionAnswer> {
        let step = self.inner.redo(base).map_err(native_error)?;
        self.answer(Vec::new(), step.revision, change_set_dto(step.changes, step.styling))
    }

    /// Redoes one committed batch checked against a full credential.
    #[method]
    fn redo_credential(&mut self, base: SessionCredentialDto) -> Result<SessionAnswer> {
        let expected = session_id_from_dto(&base)?;
        self.inner.check_credential(&expected).map_err(native_error)?;
        let step = self.inner.redo(None).map_err(native_error)?;
        self.answer(Vec::new(), step.revision, change_set_dto(step.changes, step.styling))
    }

    /// Opens an isolated live candidate over committed state.
    #[method]
    fn begin_transaction(&mut self) -> Result<SessionCredentialDto> {
        Ok(session_credential_to_dto(self.inner.begin_transaction().map_err(native_error)?))
    }

    /// Publishes the live candidate as one undo step and returns its committed credential.
    #[method]
    fn commit_transaction(&mut self) -> Result<SessionCredentialDto> {
        self.inner.commit_transaction().map_err(native_error)?;
        Ok(session_credential_to_dto(self.inner.credential().map_err(native_error)?))
    }

    /// Discards the live candidate and invalidates its snapshots.
    #[method]
    fn rollback_transaction(&mut self) -> Result<SessionCredentialDto> {
        self.inner.rollback_transaction().map_err(native_error)?;
        Ok(session_credential_to_dto(self.inner.credential().map_err(native_error)?))
    }

    /// Pins the committed revision as a native snapshot handle.
    #[method]
    fn snapshot(&mut self) -> Result<SessionSnapshotDto> {
        let snapshot = self.inner.snapshot().map_err(native_error)?;
        let revision = snapshot.revision();
        let text = snapshot.text().map_err(native_error)?;
        self.next_snapshot = self.next_snapshot.wrapping_add(1);
        let id = self.next_snapshot;
        self.snapshots.insert(id, snapshot);
        Ok(SessionSnapshotDto { id, revision, text })
    }

    /// Pins the live candidate as a native snapshot handle.
    #[method]
    fn snapshot_candidate(&mut self) -> Result<SessionSnapshotDto> {
        let snapshot = self.inner.snapshot_candidate().map_err(native_error)?;
        let revision = snapshot.revision();
        let text = snapshot.text().map_err(native_error)?;
        self.next_snapshot = self.next_snapshot.wrapping_add(1);
        let id = self.next_snapshot;
        self.snapshots.insert(id, snapshot);
        Ok(SessionSnapshotDto { id, revision, text })
    }

    /// Checks that a native snapshot handle is still readable and returns its text.
    #[method]
    fn snapshot_text(&self, id: u32) -> Result<String> {
        let snapshot = self.snapshots.get(&id).ok_or_else(|| wae_napi::Error::invalid_input("snapshot handle is not live"))?;
        snapshot.text().map_err(native_error)
    }

    /// Releases a native snapshot handle.
    #[method]
    fn dispose_snapshot(&mut self, id: u32) -> Result<()> {
        if let Some(snapshot) = self.snapshots.remove(&id) {
            snapshot.dispose();
        }
        Ok(())
    }

    /// Restores the live candidate to a snapshot it pinned earlier.
    #[method]
    fn restore_candidate(&mut self, snapshot_id: u32) -> Result<SessionCredentialDto> {
        let snapshot = self
            .snapshots
            .get(&snapshot_id)
            .ok_or_else(|| wae_napi::Error::invalid_input("snapshot handle is not live"))?
            .clone();
        Ok(session_credential_to_dto(self.inner.restore_candidate(&snapshot).map_err(native_error)?))
    }

    /// Canonical committed text for an explicit save.
    #[method]
    fn save(&self) -> Result<String> {
        self.inner.save().map_err(native_error)
    }

    /// Reports what changed between two document revisions.
    #[method]
    fn change(&self, before: String, after: String) -> Result<ChangeSetDto> {
        let (changes, styling) = doc::diff_report(&before, &after).map_err(native_error)?;
        Ok(change_set_dto(changes, styling))
    }

    /// Issues an immutable observation ticket fixed to this session revision.
    #[method]
    fn issue_observation(&self, request: Option<ObservationTicketRequestDto>) -> Result<ObservationTicketDto> {
        let request = request.unwrap_or_default();
        let mut native = open3d::doc::ObservationRequest::default();
        if let Some(channels) = request.channels {
            native.channels = channels;
        }
        if let Some(backend) = request.backend {
            native.backend = match backend.as_str() {
                "cpu" => open3d::doc::BackendSpec::cpu(),
                "gpu" => open3d::doc::BackendSpec { name: "d3d12".into(), gpu: true, degraded: false },
                other => return Err(native_error(Error::invalid_input(format!("unsupported observation backend {other:?}"))))
            };
        }
        let observation = self.inner.issue_observation(&native).map_err(native_error)?;
        Ok(ObservationTicketDto {
            revision: observation.revision,
            ticket_revision: observation.ticket_revision,
            channels: observation.ticket.channels.clone(),
            ticket: serde_json::to_string(&observation.ticket).map_err(|error| native_error(Error::invalid_input(error.to_string())))?,
        })
    }

    /// Refuses stale, closed or malformed observation tickets.
    #[method]
    fn check_observation(&self, ticket: String) -> Result<()> {
        let ticket: open3d::doc::ObservationTicket = serde_json::from_str(&ticket)
            .map_err(|error| native_error(Error::invalid_input(format!("invalid observation ticket: {error}"))))?;
        let revision = ticket.revision;
        let observation = open3d::session::ProjectObservation { revision, ticket_revision: revision, ticket };
        self.inner.check_observation(&observation).map_err(native_error)
    }

    /// Nine actual cache/evaluation work counters for incremental evidence.
    #[method]
    fn counters(&self) -> Result<SessionCountersDto> {
        Ok(session_counters_to_dto(self.inner.counters()))
    }

    /// Renders the resident author-visible revision through the layered CPU
    /// cache or the hardware GPU observation path. Both share this session's
    /// cache and work counters.
    #[method]
    fn render(&self, request: RenderRequestDto) -> Result<RenderResultDto> {
        let mut request = request;
        let input = request.observation.take();
        let backend = input.as_ref().and_then(|value| value.backend.as_deref());
        let hardware = matches!(backend, Some("gpu"));
        if !hardware && backend.is_some() {
            return Err(native_error(Error::invalid_input("only backend \"gpu\" is a supported observation backend")));
        }
        if hardware {
            let mut look = match input.as_ref().and_then(|value| value.look.clone()) {
                Some(dto) => Some(dto.into_core()?),
                None => None,
            };
            if let Some(rig) = input.as_ref().and_then(|value| value.studio.clone()) {
                if look.is_none() {
                    look = Some(review::RenderLook::preset(None, 1).map_err(native_error)?);
                }
                let look = look.as_mut().unwrap_or_else(|| unreachable!("look was just resolved"));
                look.light_extent = rig.light_extent.unwrap_or(look.light_extent);
                look.key_strength = rig.key_strength.unwrap_or(look.key_strength);
                look.environment = rig.environment.unwrap_or(look.environment);
                look.shadows = rig.shadows.unwrap_or(look.shadows);
            }
            if let Some(name) = input.as_ref().and_then(|value| value.diagnostic.clone()) {
                let index = match name.as_str() {
                    "source-color" => 1,
                    "base-color" => 2,
                    "normal" => 3,
                    "direct-diffuse" => 4,
                    "indirect-diffuse" => 5,
                    "broad-specular" => 6,
                    "narrow-specular" => 7,
                    "environment-specular" => 8,
                    "visibility" => 9,
                    "region-weight" => 10,
                    "linear-hdr" => 11,
                    "diffuse-normal" => 12,
                    other => return Err(native_error(Error::invalid_input(format!("unknown GPU render diagnostic `{other}`")))),
                };
                if look.is_none() {
                    look = Some(review::RenderLook::preset(None, 2).map_err(native_error)?);
                }
                look.as_mut().unwrap_or_else(|| unreachable!("look was just resolved")).diagnostic = index;
            }
            let gain = input.as_ref().and_then(|value| value.specular_scale);
            let samples = input.as_ref().and_then(|value| value.samples);
            if let Some(look) = look.as_mut() {
                if let Some(gain) = gain {
                    look.specular_scale = gain;
                }
            } else if let Some(gain) = gain {
                let mut base = review::RenderLook::preset(None, 1).map_err(native_error)?;
                base.specular_scale = gain;
                look = Some(base);
            }
            let look = match look {
                Some(look) => look,
                None => review::RenderLook::preset(None, 1).map_err(native_error)?,
            };
            if request.passes.as_ref().is_none_or(|passes| passes.is_empty()) {
                request.passes = Some(vec![review::pass_name(look.kind.pass()).to_owned()]);
            }
            let core = into_render_request(request)?;
            let render = self.inner.render_gpu(&core, samples.unwrap_or(4), look).map_err(native_error)?;
            let evidence = render.evidence;
            let mut dto = render_result_dto(render.image);
            dto.linear_rgba16f = render.linear_rgba16f.map(Bytes);
            dto.gpu = Some(GpuEvidenceDto {
                adapter: evidence.adapter,
                samples: evidence.samples,
                draws: evidence.draws,
                gpu_micros: evidence.gpu_micros,
                stages: evidence.stages,
                readback_bytes: evidence.readback_bytes,
                layers: evidence.layers,
                hdr: evidence.hdr,
                peak: evidence.peak,
                over_one: evidence.over_one,
                prepare_ms: evidence.prepare_ms,
                submit_ms: evidence.submit_ms,
                display_ms: evidence.display_ms,
                png_ms: evidence.png_ms,
            });
            return Ok(dto);
        }
        let core = into_render_request(request)?;
        let result = self.inner.render(&core).map_err(native_error)?;
        Ok(render_result_dto(result))
    }

    /// Picks from the resident layered visibility frame.
    #[method]
    fn pick(&self, request: PickRequestDto) -> Result<PickResultDto> {
        let core = into_pick_request(request)?;
        let result = self.inner.pick(&core).map_err(native_error)?;
        Ok(pick_result_dto(result))
    }

    /// Refuses later calls and invalidates snapshots and live candidates.
    #[method]
    fn close(&mut self) -> Result<()> {
        self.inner.close();
        Ok(())
    }
}

register_module![
    version,
    build,
    contract_surface,
    doc_new,
    doc_apply,
    doc_diff,
    doc_stamp,
    doc_summary,
    doc_model_graph,
    doc_diagnose,
    garment_fit,
    garment_fit_mesh,
    garment_skin_mesh,
    garment_evaluate_rules,
    garment_surface_intersections,
    garment_penetration_report,
    hair_engine_evaluate,
    hairstyle_parse,
    hairstyle_read,
    hairstyle_evaluate,
    garment_refit,
    face_validate_controls,
    expression_resolve,
    wardrobe_evaluate,
    wardrobe_apply,
    wardrobe_project_plan,
    local_chain_resolve,
    local_chain_apply,
    transform_rigid,
    rotation_from_axis_angle,
    compose_rigid,
    doc_vertices,
    doc_export_obj,
    doc_evaluate,
    doc_check,
    doc_render,
    doc_pick,
    skeletal_animation_pose,
    skeletal_animation_deform,
    skeletal_animation_deform_with_correctives,
    deform_library_evaluate,
    deform_library_read,
    skeletal_animation_inverse_kinematics,
    skeletal_animation_sample,
    doc_export_glb,
    doc_export_static,
    doc_import_asset,
    doc_prepare_vpd_clip,
    doc_prepare_vmd_clip,
    doc_prepare_vrma_clip,
    doc_prepare_bvh_clip,
    doc_prepare_maya_source_clip,
    doc_prepare_fbx_clip,
    audio_state,
    audio_mix,
    audio_export_wav,
    audio_waveform,
    audio_playback_start,
    audio_playback_control;
    ProjectSession
];


