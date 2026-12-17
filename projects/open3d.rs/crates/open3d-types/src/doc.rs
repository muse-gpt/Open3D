//! Authoring protocol over the modelling document.
//!
//! The host owns the document as JSON text and hands it back with every call;
//! this module keeps no session state. [`apply_commands`] runs a typed command
//! batch against a private copy and returns the new document only when the whole
//! batch succeeded, so a rejected command can never leave a half-edited model
//! behind.
//!
//! Native values: lengths in millimetres, rotations as `[x, y, z, w]` unit
//! quaternions, scale strictly positive, and a transform that composes as
//! `translation · pivot · rotation · scale · -pivot`.

use std::collections::{BTreeMap, BTreeSet};

use geometry::{Affine3, Mat3, Quat, Vec3};
use media_mesh::{
    DOCUMENT_SCHEMA, CornerUv, DefinitionId, Edge, FaceId, FaceSelection, Mesh, MeshDocument, ModelInstanceRecord, ObjectId, ObjOptions,
    UnwrapOptions, VertexId, to_obj_with,
};
use crate::clip::ClipDeclaration;
use crate::command::{
    AutoWeightsResult, AssignMaterialResult, BevelResult, BezierTubeResult, ClipAddResult, ClipRemoveResult, Command, CommandResult,
    DeletedVerticesResult, DefinitionResult, FaceEditResult, ForgetModelResult, GroupFacesResult, MaterialResult, ModifierAddResult,
    ModifierApplyResult, ModifierRemoveResult, ModifierReorderResult, ModifierUpdateResult, MorphAddResult, MorphBakeResult,
    MorphRemoveResult, MorphWeightResult, MovedVerticesResult, OverrideMaterialResult, PaintedWeightsResult, PlacementResult,
    RecordModelResult, RemoveDefinitionResult, RemoveObjectResult, SculptFieldResult, SeamResult, SelectionResult, ShapeFieldLayer,
    ShowObjectResult, SkeletonClearResult,
    SkeletonSetResult, SmoothedVerticesResult, TextureAddResult, TextureAssignResult, UngroupFacesResult, UnwrapResult, UvWriteResult,
    WeightedResult, WorldPointResult,
};
use media_types::Error;
use serde_json::Value;

/// Plain differences below this many millimetres count as "the same spot".
const DEFAULT_TOLERANCE: f32 = 0.01;

/// Canonical JSON text of a fresh document: one neutral material, no geometry.
pub fn new_document() -> Result<String, Error> {
    MeshDocument::new().to_json()
}

/// Outcome of one accepted command batch.
#[derive(Debug, Clone)]
pub struct ApplyResult {
    /// Canonical JSON text of the document after the batch.
    pub document: String,
    /// One typed answer per command, in command order.
    pub results: Vec<CommandResult>,
    /// Revision the new document was saved at.
    pub revision: u32,
    /// Everything the batch changed relative to the input document.
    pub changes: media_mesh::ChangeSet,
}

/// Runs a typed batch of commands and returns the new text, answers, revision and change set.
///
/// A document or a previous result may be passed as the input: only the
/// `document` member of a result is read, so a host can feed the whole answer
/// of one call into the next. Any failing command aborts the batch and the
/// caller's text is untouched. `base` is the revision the caller believes it
/// is editing; a mismatch is refused as `stale_revision` so an outdated host
/// cannot overwrite work it never saw. `changes` is the full invalidation set
/// between the input document and the accepted result: direct writes, the
/// placements they affect, deletions, topology deltas and document-level data.
///
/// `document` stays canonical text so a host never has to parse and re-stringify
/// the whole model to keep its own copy in sync.
pub fn apply_commands(document: &str, commands: &[Command], base: Option<u32>) -> Result<ApplyResult, Error> {
    let mut document = decode_document(document)?;
    let before = document.clone();
    document.begin_edit(base)?;
    let mut results = Vec::with_capacity(commands.len());
    for (index, command) in commands.iter().enumerate() {
        let result = run(&mut document, command).map_err(|error| error.with_context("command", index.to_string()))?;
        results.push(result);
    }
    document.validate()?;
    let changes = document.changes_since(&before);
    let revision = document.revision;
    let text = document.to_json()?;
    Ok(ApplyResult { document: text, results, revision, changes })
}

/// Reports what changed between two revisions of a document.
pub fn diff_typed(before: &str, after: &str) -> Result<media_mesh::ChangeSet, Error> {
    let earlier = decode_document(before)?;
    let later = decode_document(after)?;
    Ok(later.changes_since(&earlier))
}

/// Gives restored content a newer revision and returns the canonical text.
///
/// An undo or a redo swaps the body back but the result is a new state, so the
/// revision moves forward instead of being reused. A revision that is not
/// strictly newer is refused as `stale_revision`.
pub fn stamp_typed(document: &str, revision: u32) -> Result<String, Error> {
    let mut document = decode_document(document)?;
    document.stamp(revision)?;
    document.to_json()
}

/// Exchange formats an asset import accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetFormat {
    /// Wavefront OBJ text.
    Obj,
    /// Binary glTF container.
    Glb,
}

impl AssetFormat {
    /// Parses the lowercase or uppercase format name used by hosts.
    pub fn parse(name: &str) -> Result<Self, Error> {
        match name.to_ascii_lowercase().as_str() {
            "obj" => Ok(Self::Obj),
            "glb" => Ok(Self::Glb),
            _ => Err(Error::invalid_input(format!("import format `{name}` is not `obj` or `glb`"))),
        }
    }
}

/// One imported project document and what the import carried.
#[derive(Clone, Debug)]
pub struct ImportedAsset {
    /// Canonical JSON text of the new document.
    pub document: String,
    /// Counts and warnings of the import.
    pub report: media_mesh::ImportReport,
}

/// Imports OBJ text or GLB bytes into a fresh document.
///
/// The answer is a new project at revision one; authoring history, modifiers
/// and hidden controllers are never invented, and dropped source features are
/// listed in the report instead of being silently discarded.
pub fn import_asset(format: AssetFormat, bytes: &[u8]) -> Result<ImportedAsset, Error> {
    let (mut document, report) = match format {
        AssetFormat::Obj => {
            let text = std::str::from_utf8(bytes).map_err(|error| Error::invalid_input(format!("obj: the file is not UTF-8: {error}")))?;
            media_mesh::import_obj(text)?
        }
        AssetFormat::Glb => media_mesh::import_glb(bytes)?,
    };
    document.stamp(1)?;
    Ok(ImportedAsset { document: document.to_json()?, report })
}

/// An axis-aligned bounding box in millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    /// Minimum corner.
    pub min: Vec3,
    /// Maximum corner.
    pub max: Vec3,
}

/// Counts a host panel can show without opening the geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocumentCounts {
    /// Number of definitions.
    pub definitions: usize,
    /// Number of placements.
    pub objects: usize,
    /// Number of visible placements.
    pub visible_objects: usize,
    /// Control-cage vertices across definitions.
    pub vertices: usize,
    /// Control-cage faces across definitions.
    pub faces: usize,
    /// Material slots.
    pub materials: usize,
    /// Embedded textures.
    pub textures: usize,
    /// Stored clips.
    pub clips: usize,
    /// Skeleton joints, zero when the document has no skeleton.
    pub joints: usize,
}

/// One definition's preview: counts and bounds, no pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct MeshSummary {
    /// Definition id.
    pub definition: u32,
    /// Definition name.
    pub name: String,
    /// Control-cage vertices.
    pub vertices: usize,
    /// Control-cage faces.
    pub faces: usize,
    /// Local bounds of the control cage.
    pub bounds: Bounds,
    /// Named face groups, sorted by name.
    pub groups: Vec<String>,
    /// Face corners with texture coordinates.
    pub uv_corners: usize,
    /// Edges marked as seams.
    pub seams: usize,
    /// Modifier layers in the stack.
    pub modifiers: usize,
    /// Faces after the stack is evaluated.
    pub evaluated_faces: usize,
    /// Vertices after the stack is evaluated.
    pub evaluated_vertices: usize,
    /// Whether the stack evaluates.
    pub stack_ok: bool,
    /// Whether the definition carries per-vertex skin weights.
    pub skinned: bool,
    /// Vertices with weights.
    pub weighted_vertices: usize,
    /// Shape keys.
    pub morphs: usize,
}

/// One material slot's summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterialSummary {
    /// Slot name.
    pub name: String,
    /// Base colour string.
    pub color: String,
    /// Base colour texture index when assigned.
    pub texture: Option<u16>,
    /// Normal texture index when assigned.
    pub normal_texture: Option<u16>,
    /// Metallic-roughness texture index when assigned.
    pub metallic_roughness_texture: Option<u16>,
}

/// One material slot override on a placement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaterialOverrideSummary {
    /// Slot the override applies to.
    pub slot: u16,
    /// Material slot used instead.
    pub material: u16,
}

/// One placement's summary.
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectSummary {
    /// Stable placement id.
    pub id: u32,
    /// Placement name.
    pub name: String,
    /// Source definition id.
    pub definition: u32,
    /// Whether the placement is visible.
    pub visible: bool,
    /// Per-placement material slot overrides, ascending by source slot.
    pub material_overrides: Vec<MaterialOverrideSummary>,
    /// Evaluated world bounds, or `None` when nothing visible was drawn.
    pub world_bounds: Option<Bounds>,
}

/// One document summary: counts, previews, materials, clips and placements.
#[derive(Debug, Clone, PartialEq)]
pub struct DocumentSummaryResult {
    /// Document schema namespace.
    pub schema: String,
    /// Document revision.
    pub revision: u32,
    /// Counts.
    pub counts: DocumentCounts,
    /// Definition previews in definition order.
    pub previews: Vec<MeshSummary>,
    /// Material slots in slot order.
    pub materials: Vec<MaterialSummary>,
    /// Clip names in insertion order.
    pub clips: Vec<String>,
    /// Placement summaries in placement order.
    pub objects: Vec<ObjectSummary>,
    /// Persisted model instance records in write order.
    pub models: Vec<ModelInstanceRecord>,
    /// World bounds of everything visible.
    pub world_bounds: Bounds,
}

fn bounds_of(aabb: geometry::Aabb3) -> Bounds {
    Bounds { min: aabb.min, max: aabb.max }
}

/// Ids, names, counts and world bounds a host panel can show without geometry.
pub fn summary_typed(document: &str) -> Result<DocumentSummaryResult, Error> {
    let document = decode_document(document)?;
    let counts = document.summary();
    let mut objects = Vec::with_capacity(document.objects().len());
    for object in document.objects() {
        objects.push(ObjectSummary {
            id: object.id.0,
            name: object.name.clone(),
            definition: object.definition.0,
            visible: object.visible,
            material_overrides: object
                .material_overrides
                .iter()
                .map(|(slot, material)| MaterialOverrideSummary { slot: *slot, material: *material })
                .collect(),
            world_bounds: document.evaluated_object_bounds(object.id)?.map(bounds_of),
        });
    }
    let previews = document
        .previews()
        .into_iter()
        .map(|preview| MeshSummary {
            definition: preview.definition.0,
            name: preview.name,
            vertices: preview.vertices,
            faces: preview.faces,
            bounds: bounds_of(preview.bounds),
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
        .collect();
    let materials = document
        .materials()
        .iter()
        .map(|slot| MaterialSummary {
            name: slot.name.clone(),
            color: slot.color.clone(),
            texture: slot.texture,
            normal_texture: slot.normal_texture,
            metallic_roughness_texture: slot.metallic_roughness_texture,
        })
        .collect();
    Ok(DocumentSummaryResult {
        schema: DOCUMENT_SCHEMA.to_owned(),
        revision: document.revision,
        counts: DocumentCounts {
            definitions: counts.definitions,
            objects: counts.objects,
            visible_objects: counts.visible_objects,
            vertices: counts.vertices,
            faces: counts.faces,
            materials: counts.materials,
            textures: counts.textures,
            clips: counts.clips,
            joints: document.skeleton().map_or(0, media_skeletal_animation::Skeleton::len),
        },
        previews,
        materials,
        clips: document.clips().iter().map(|clip| clip.name.clone()).collect(),
        objects,
        models: document.models().to_vec(),
        world_bounds: bounds_of(document.evaluated_world_bounds()?),
    })
}

/// What to diagnose: which definition, which tolerance and which stage.
#[derive(Debug, Clone, Default)]
pub struct DiagnoseOptions {
    /// Restrict the measurement to one definition.
    pub definition: Option<u32>,
    /// Distance below which two vertices count as the same point.
    pub tolerance: Option<f32>,
    /// Measure the evaluated mesh (the default) or the control cage.
    pub stage: Option<String>,
}

/// A diagnosed edge between two vertex ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiagnosedEdge {
    /// First vertex id.
    pub a: u32,
    /// Second vertex id.
    pub b: u32,
}

/// Measured topology and scale of one definition.
#[derive(Debug, Clone, PartialEq)]
pub struct MeshDiagnosis {
    /// Definition id.
    pub definition: u32,
    /// Definition name.
    pub name: String,
    /// Stage measured: `evaluated` or `control`.
    pub stage: String,
    /// Number of modifier layers in the stack.
    pub modifiers: usize,
    /// Whether the mesh is a closed, manifold, area-bearing body.
    pub closed: bool,
    /// Edges used by exactly one face.
    pub boundary_edges: Vec<DiagnosedEdge>,
    /// Edges used by three or more faces.
    pub non_manifold_edges: Vec<DiagnosedEdge>,
    /// Faces with fewer than three corners, a repeated corner or no area.
    pub degenerate_faces: Vec<u32>,
    /// Groups of vertices closer than the queried tolerance.
    pub duplicate_vertices: Vec<Vec<u32>>,
    /// Faces that reference a missing or dead vertex.
    pub dangling_faces: Vec<u32>,
    /// Surface area in square millimetres.
    pub surface_area: f32,
    /// Signed volume in cubic millimetres.
    pub signed_volume: f32,
    /// Minimum corner of the local bounds.
    pub bounds_min: Vec3,
    /// Maximum corner of the local bounds.
    pub bounds_max: Vec3,
}

/// Result of diagnosing a document or one definition.
#[derive(Debug, Clone, PartialEq)]
pub struct DiagnoseResult {
    /// Tolerance used for duplicate detection.
    pub tolerance: f32,
    /// Whether every measured mesh is a closed body.
    pub closed: bool,
    /// One entry per measured definition.
    pub meshes: Vec<MeshDiagnosis>,
}

/// Measures one or every definition with the native diagnostics API.
pub fn diagnose_typed(document: &str, options: &DiagnoseOptions) -> Result<DiagnoseResult, Error> {
    let document = decode_document(document)?;
    let tolerance = options.tolerance.unwrap_or(1e-3).max(0.0);
    let mut meshes = Vec::new();
    for definition in document.definitions() {
        if options.definition.is_some_and(|only| only != definition.id.0) {
            continue;
        }
        let stage = options.stage.as_deref().unwrap_or("evaluated");
        let mesh = stage_mesh(&document, definition.id, options.stage.as_deref())?;
        let facts = mesh.diagnose(tolerance);
        let bounds = mesh.bounds();
        meshes.push(MeshDiagnosis {
            definition: definition.id.0,
            name: definition.name.clone(),
            stage: stage.to_owned(),
            modifiers: definition.modifiers.len(),
            closed: facts.is_closed_body(),
            boundary_edges: facts.boundary_edges.iter().map(|edge| DiagnosedEdge { a: edge.a.0, b: edge.b.0 }).collect(),
            non_manifold_edges: facts.non_manifold_edges.iter().map(|edge| DiagnosedEdge { a: edge.a.0, b: edge.b.0 }).collect(),
            degenerate_faces: facts.degenerate_faces.iter().map(|face| face.0).collect(),
            duplicate_vertices: facts.duplicate_vertices.iter().map(|group| group.iter().map(|vertex| vertex.0).collect()).collect(),
            dangling_faces: facts.dangling_faces.iter().map(|face| face.0).collect(),
            surface_area: mesh.surface_area(),
            signed_volume: mesh.signed_volume(),
            bounds_min: bounds.min,
            bounds_max: bounds.max,
        });
    }
    if let Some(only) = options.definition {
        if meshes.is_empty() {
            return Err(Error::invalid_input(format!("no definition {only}")));
        }
    }
    let closed = meshes.iter().all(|mesh| mesh.closed);
    Ok(DiagnoseResult { tolerance, closed, meshes })
}

/// One live vertex: stable id and local position in millimetres.
#[derive(Debug, Clone, PartialEq)]
pub struct VertexRecord {
    /// Stable vertex id.
    pub id: u32,
    /// Local position in millimetres.
    pub position: Vec3,
}

/// Live vertices of one definition.
#[derive(Debug, Clone, PartialEq)]
pub struct VerticesResult {
    /// Definition the vertices belong to.
    pub definition: u32,
    /// Vertices in id order.
    pub vertices: Vec<VertexRecord>,
}

/// Lists the live vertices of one definition, so a host can bind weights by id.
pub fn vertices_typed(document: &str, definition: u32) -> Result<VerticesResult, Error> {
    let document = decode_document(document)?;
    let id = DefinitionId(definition);
    let mesh = document.definition_mesh(id).ok_or_else(|| Error::invalid_input(format!("no definition {}", id.0)))?;
    Ok(VerticesResult {
        definition: id.0,
        vertices: mesh.vertices().map(|vertex| VertexRecord { id: vertex.id.0, position: vertex.position }).collect(),
    })
}

/// What a static OBJ export needs: which definition, name and stage.
#[derive(Debug, Clone, Default)]
pub struct ExportObjRequest {
    /// Definition to export; absent merges every visible placement.
    pub definition: Option<u32>,
    /// Optional `o` name line.
    pub name: Option<String>,
    /// Coordinate digits; six keeps a millimetre mesh exact enough to re-read.
    pub precision: Option<usize>,
    /// Export the evaluated mesh (the default) or the control cage.
    pub stage: Option<String>,
}

/// Static OBJ text of one definition, or of every visible placement merged.
pub fn export_obj_typed(document: &str, request: &ExportObjRequest) -> Result<String, Error> {
    let document = decode_document(document)?;
    let materials = document.materials().iter().map(|slot| slot.name.clone()).collect::<Vec<_>>();
    let options = ObjOptions { name: request.name.clone(), materials, precision: request.precision };
    let mesh = match request.definition {
        Some(id) => stage_mesh(&document, DefinitionId(id), request.stage.as_deref())?,
        None => merged(&document)?,
    };
    Ok(to_obj_with(&mesh, &options))
}

/// 按 `stage` 取控制笼或求值网格；缺省是求值网格。
fn stage_mesh(document: &MeshDocument, id: DefinitionId, stage: Option<&str>) -> Result<Mesh, Error> {
    match stage.unwrap_or("evaluated") {
        "evaluated" => document.evaluated_mesh(id)?.ok_or_else(|| Error::invalid_input(format!("no definition {}", id.0))),
        "control" => Ok(mesh_of(document, id)?.clone()),
        other => Err(Error::invalid_input(format!("stage `{other}` is neither `control` nor `evaluated`"))),
    }
}

/// A copy of the document with every visible placement baked and posed.
///
/// The pose is applied to the control cage, then the definition's modifier stack
/// runs on the deformed cage, so a review is the same shape a host would export.
/// The neutral evaluator keeps object ids, material slots and embedded textures,
/// so material and object-id passes still name the original objects.
fn pose_document(document: &MeshDocument, request: &crate::review::RenderPose) -> Result<MeshDocument, Error> {
    let (skeleton, pose) = crate::skeletal_animation::posed(&request.skeleton, request.clamp)?;
    let state = media_mesh::EvaluatedState {
        skeleton: Some(skeleton),
        pose,
        object_offsets: BTreeMap::new(),
        morph_weights: BTreeMap::new(),
    };
    document.evaluated_view(&state)
}

/// A copy of the document evaluated at one frame of a stored clip.
///
/// Every channel the clip carries is applied on one clock: joint turns and
/// translations, placement offsets and shape-key weights, mapped through the
/// clip's time window and loop mode by the neutral evaluator.
fn clip_document(document: &MeshDocument, request: &crate::review::RenderClip) -> Result<MeshDocument, Error> {
    let state = document.evaluate_clip(&request.name, request.frame)?;
    document.evaluated_view(&state)
}

/// What to evaluate: a pose or clip at a frame, and the frame rate.
#[derive(Debug, Clone, Default)]
pub struct EvaluateOptions {
    /// Optional declared pose.
    pub pose: Option<crate::review::RenderPose>,
    /// Optional stored clip sampled through its window.
    pub clip: Option<crate::review::RenderClip>,
    /// Frames per second used to turn the frame number into seconds; defaults to 24.
    pub fps: Option<f32>,
}

/// One joint in an evaluation: rest-space endpoints, local turn and world matrix.
#[derive(Debug, Clone, PartialEq)]
pub struct EvaluatedJoint {
    /// Joint name.
    pub name: String,
    /// Parent joint name, `None` for a root.
    pub parent: Option<String>,
    /// World head in millimetres.
    pub head: Vec3,
    /// World tail in millimetres.
    pub tail: Vec3,
    /// Bone length in millimetres.
    pub length: f32,
    /// Local turn in `[x, y, z, w]` order.
    pub rotation: [f32; 4],
    /// Local translation offset in millimetres.
    pub translation: Vec3,
    /// World transform as a column-major 4×4 array.
    pub world: Vec<f32>,
}

/// One shape key and the weight the evaluation used.
#[derive(Debug, Clone, PartialEq)]
pub struct EvaluatedMorph {
    /// Definition id.
    pub definition: u32,
    /// Shape-key name.
    pub morph: String,
    /// Effective weight.
    pub weight: f32,
}

/// One placement and its evaluated world-space geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct EvaluatedObject {
    /// Stable placement id.
    pub id: u32,
    /// Placement name.
    pub name: String,
    /// Source definition id.
    pub source_definition: u32,
    /// Whether the placement is visible.
    pub visible: bool,
    /// Definition the evaluated view assigned, present for visible placements.
    pub definition: Option<u32>,
    /// Rest placement transform plus any clip offset, column-major 4×4.
    pub transform: Option<Vec<f32>>,
    /// Placement translation offset from the clip in millimetres.
    pub offset: Option<Vec3>,
    /// Deformed world-space vertices, absent for hidden placements.
    pub vertices: Option<Vec<VertexRecord>>,
}

/// The complete state at one instant of one revision.
#[derive(Debug, Clone, PartialEq)]
pub struct EvaluationResult {
    /// Document revision.
    pub revision: u32,
    /// Sampled clip frame, or `None` outside clip evaluation.
    pub frame: Option<f32>,
    /// Frames per second used for `time_seconds`.
    pub fps: f32,
    /// Frame time in seconds, or `None` outside clip evaluation.
    pub time_seconds: Option<f32>,
    /// Joints in declaration order.
    pub joints: Vec<EvaluatedJoint>,
    /// Shape keys across definitions.
    pub morphs: Vec<EvaluatedMorph>,
    /// Material slots the evaluated view carries.
    pub materials: Vec<MaterialSummary>,
    /// Placements in document order.
    pub objects: Vec<EvaluatedObject>,
}

/// Evaluates the document at one instant and answers the complete native state.
pub fn evaluate_typed(document: &str, options: &EvaluateOptions) -> Result<EvaluationResult, Error> {
    let document = decode_document(document)?;
    let fps = options.fps.unwrap_or_else(default_fps);
    if !(fps.is_finite() && fps > 0.0) {
        return Err(Error::invalid_input(format!("evaluate: {fps} frames per second is not a rate")));
    }
    let (state, frame) = match (&options.pose, &options.clip) {
        (Some(_), Some(_)) => return Err(Error::invalid_input("evaluate takes a pose or a clip, not both")),
        (Some(pose), None) => {
            let (skeleton, solved) = crate::skeletal_animation::posed(&pose.skeleton, pose.clamp)?;
            (
                media_mesh::EvaluatedState {
                    skeleton: Some(skeleton),
                    pose: solved,
                    object_offsets: BTreeMap::new(),
                    morph_weights: BTreeMap::new(),
                },
                None,
            )
        }
        (None, Some(clip)) => (document.evaluate_clip(&clip.name, clip.frame)?, Some(clip.frame)),
        (None, None) => {
            let skeleton = document.skeleton().cloned();
            let pose = skeleton.as_ref().map_or_else(media_skeletal_animation::Pose::default, media_skeletal_animation::Pose::rest);
            (media_mesh::EvaluatedState { skeleton, pose, object_offsets: BTreeMap::new(), morph_weights: BTreeMap::new() }, None)
        }
    };
    let view = document.evaluated_view(&state)?;
    let mut joints = Vec::new();
    if let Some(skeleton) = &state.skeleton {
        let world = skeleton.world(&state.pose)?;
        let ends = skeleton.endpoints(&world);
        for (index, joint) in skeleton.joints().iter().enumerate() {
            let rotation = state.pose.rotation(joint.id);
            joints.push(EvaluatedJoint {
                name: joint.name.clone(),
                parent: joint.parent.and_then(|parent| skeleton.joint(parent)).map(|parent| parent.name.clone()),
                head: ends[index].head,
                tail: ends[index].tail,
                length: joint.length(),
                rotation: [rotation.x, rotation.y, rotation.z, rotation.w],
                translation: state.pose.translation(joint.id),
                world: matrix_columns(&world[index]),
            });
        }
    }
    let mut morphs = Vec::new();
    for definition in document.definitions() {
        for morph in &definition.morphs {
            let weight = state.morph_weights.get(&(definition.id, morph.name.clone())).copied().unwrap_or(morph.weight);
            morphs.push(EvaluatedMorph { definition: definition.id.0, morph: morph.name.clone(), weight });
        }
    }
    let mut objects = Vec::with_capacity(document.objects().len());
    for object in document.objects() {
        let mut evaluation = EvaluatedObject {
            id: object.id.0,
            name: object.name.clone(),
            source_definition: object.definition.0,
            visible: object.visible,
            definition: None,
            transform: None,
            offset: None,
            vertices: None,
        };
        if let Some(viewed) = view.object(object.id) {
            evaluation.definition = Some(viewed.definition.0);
            let offset = state.object_offsets.get(&object.id).copied().unwrap_or([0.0, 0.0, 0.0]);
            let placed = Affine3 { m: object.transform.m, t: [object.transform.t[0] + offset[0], object.transform.t[1] + offset[1], object.transform.t[2] + offset[2]] };
            evaluation.transform = Some(matrix_columns(&placed));
            evaluation.offset = Some(offset);
            if let Some(mesh) = view.definition_mesh(viewed.definition) {
                evaluation.vertices = Some(
                    mesh.vertices().map(|vertex| VertexRecord { id: vertex.id.0, position: vertex.position }).collect(),
                );
            }
        }
        objects.push(evaluation);
    }
    let materials = view
        .materials()
        .iter()
        .map(|slot| MaterialSummary {
            name: slot.name.clone(),
            color: slot.color.clone(),
            texture: slot.texture,
            normal_texture: slot.normal_texture,
            metallic_roughness_texture: slot.metallic_roughness_texture,
        })
        .collect();
    let time_seconds = frame.map(|frame| frame / fps);
    Ok(EvaluationResult { revision: document.revision, frame, fps, time_seconds, joints, morphs, materials, objects })
}

/// Builds the document the viewport actually draws: a posed or clipped view,
/// or the rest view with per-placement material overrides baked. Render and
/// pick share this so a hit always lands on the same surface as the picture.
pub(crate) fn subject_document(
    document: &MeshDocument,
    pose: Option<&crate::review::RenderPose>,
    clip: Option<&crate::review::RenderClip>,
) -> Result<MeshDocument, Error> {
    match (pose, clip) {
        (Some(_), Some(_)) => Err(Error::invalid_input("a render takes a pose or a clip, not both")),
        (Some(pose), None) => pose_document(document, pose),
        (None, Some(clip)) => clip_document(document, clip),
        (None, None) => {
            if document.objects().iter().any(|object| !object.material_overrides.is_empty()) {
                let skeleton = document.skeleton().cloned();
                let pose = skeleton.as_ref().map_or_else(media_skeletal_animation::Pose::default, media_skeletal_animation::Pose::rest);
                let state = media_mesh::EvaluatedState {
                    skeleton,
                    pose,
                    object_offsets: BTreeMap::new(),
                    morph_weights: BTreeMap::new(),
                };
                document.evaluated_view(&state)
            }
            else {
                Ok(document.clone())
            }
        }
    }
}

/// A 4×4 column-major matrix for a JSON answer, matching glTF's layout.
fn matrix_columns(transform: &Affine3) -> Vec<f32> {
    let mut out = Vec::with_capacity(16);
    for column in transform.basis() {
        out.extend_from_slice(&[column[0], column[1], column[2], 0.0]);
    }
    out.extend_from_slice(&[transform.t[0], transform.t[1], transform.t[2], 1.0]);
    out
}

/// What to check: a declared pose or stored clip, tracked anchors and tolerance.
#[derive(Debug, Clone, Default)]
pub struct CheckOptions {
    /// Optional pose applied for this check.
    pub pose: Option<crate::review::RenderPose>,
    /// Optional stored clip sampled through its window.
    pub clip: Option<crate::review::RenderClip>,
    /// Landmark vertices tracked by placement name and vertex id.
    pub anchors: Vec<media_mesh::AnchorSpec>,
    /// Allowed rest-pose binding drift in millimetres; defaults to 0.01.
    pub rest_tolerance_mm: Option<f32>,
}

/// Checks the document at rest and at one evaluated instant, answering a report.
pub fn check_typed(document: &str, options: &CheckOptions) -> Result<media_mesh::CheckReport, Error> {
    let document = decode_document(document)?;
    let state = match (&options.pose, &options.clip) {
        (Some(_), Some(_)) => return Err(Error::invalid_input("check takes a pose or a clip, not both")),
        (Some(pose), None) => {
            let (skeleton, solved) = crate::skeletal_animation::posed(&pose.skeleton, pose.clamp)?;
            media_mesh::EvaluatedState {
                skeleton: Some(skeleton),
                pose: solved,
                object_offsets: BTreeMap::new(),
                morph_weights: BTreeMap::new(),
            }
        }
        (None, Some(clip)) => document.evaluate_clip(&clip.name, clip.frame)?,
        (None, None) => {
            let skeleton = document.skeleton().cloned();
            let pose = skeleton.as_ref().map_or_else(media_skeletal_animation::Pose::default, media_skeletal_animation::Pose::rest);
            media_mesh::EvaluatedState { skeleton, pose, object_offsets: BTreeMap::new(), morph_weights: BTreeMap::new() }
        }
    };
    let tolerance = options.rest_tolerance_mm.unwrap_or(0.01);
    media_mesh::check_document(&document, &state, &options.anchors, tolerance)
}

/// Checks the document at rest and at one evaluated instant, answering a report.
///
/// The report carries topology, weights, morphs, rest-pose binding error, hinge
/// limit violations, edge strain, flipped or collapsed faces and tracked anchor
/// displacements. `findings` lists every problem; only `error` findings make
/// `ok` false.
/// Options of one binary glTF export in native form.
#[derive(Debug, Clone)]
pub struct GlbOptions {
    /// Optional generator string stored in the glTF asset.
    pub generator: Option<String>,
    /// Frames per second used to turn key frames into glTF seconds.
    pub fps: f32,
    /// Clips baked into the file; each one needs the document skeleton.
    pub animations: Vec<ClipDeclaration>,
    /// Names of clips stored in the document to bake as well.
    pub clips: Vec<String>,
}

impl Default for GlbOptions {
    fn default() -> Self {
        Self { generator: None, fps: 24.0, animations: Vec::new(), clips: Vec::new() }
    }
}

/// One binary glTF export result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlbExport {
    /// Complete GLB bytes.
    pub glb: Vec<u8>,
}

/// Writes the visible scene as one binary glTF.
pub fn export_glb_typed(document: &str, options: &GlbOptions) -> Result<GlbExport, Error> {
    let document = decode_document(document)?;
    let mut clips: Vec<&ClipDeclaration> = options.animations.iter().collect();
    for name in &options.clips {
        // A stored clip is looked up by name, so the same document that saved it
        // exports it without the host restating every key.
        let clip = document
            .clip(name)
            .ok_or_else(|| Error::invalid_input(format!("the document has no clip `{name}`")))?;
        clips.push(clip);
    }
    let mut animations = Vec::with_capacity(clips.len());
    for clip in clips {
        animations.push(crate::skeletal_animation::glb_animation(clip, document.skeleton())?);
    }
    let export = media_mesh::model_exchange::BinaryGltfExportOptions {
        generator: options.generator.clone(),
        frames_per_second: options.fps,
        animations,
    };
    let glb = media_mesh::model_exchange::write_binary_gltf(&document, &export)?;
    Ok(GlbExport { glb })
}

/// One typed command of a batch, executed against a private document copy.
fn run(document: &mut MeshDocument, command: &Command) -> Result<CommandResult, Error> {
    match command {
        Command::AddBoxy { name, size } => {
            let id = document.add_definition(name, Mesh::boxy(*size))?;
            Ok(CommandResult::AddBoxy(definition_result(document, id)?))
        }
        Command::AddMesh { name, positions, faces } => {
            let mesh = Mesh::from_indexed(positions, faces)?;
            let id = document.add_definition(name, mesh)?;
            Ok(CommandResult::AddMesh(definition_result(document, id)?))
        }
        Command::Loft { name, sections, closed_profile, cap_ends } => {
            let mesh = Mesh::loft(sections, *closed_profile, *cap_ends)?;
            let id = document.add_definition(name, mesh)?;
            Ok(CommandResult::Loft(definition_result(document, id)?))
        }
        Command::Sweep { name, path, profile, up, scales, twist, cap_ends } => {
            let mesh = Mesh::sweep(path, profile, *up, scales, twist, *cap_ends)?;
            let id = document.add_definition(name, mesh)?;
            Ok(CommandResult::Sweep(definition_result(document, id)?))
        }
        Command::AddTube { name, points, radii, sides, aspect, up, cap_start, cap_end } => {
            let options = media_mesh::surface::TubeOptions {
                sides: sides.unwrap_or(8),
                aspect: aspect.unwrap_or(1.0),
                up: up.unwrap_or([0.0, 0.0, 1.0]),
                cap_start: cap_start.unwrap_or(true),
                cap_end: cap_end.unwrap_or(true),
            };
            let mesh = media_mesh::surface::tube(points, radii, options)?;
            let id = document.add_definition(name, mesh)?;
            Ok(CommandResult::AddTube(definition_result(document, id)?))
        }
        Command::AddProfileGrid { name, profile, rows, angles, closed_u, caps, cap_offset, orient } => {
            let options = media_mesh::surface::ProfileGridOptions {
                rows: rows.unwrap_or(0),
                angles: angles.clone(),
                closed_u: closed_u.unwrap_or(true),
                caps: caps.unwrap_or(false),
                cap_offset: cap_offset.unwrap_or(0.0),
                orient: orient.unwrap_or(false),
            };
            let mesh = media_mesh::surface::profile_grid(profile, &options)?;
            let id = document.add_definition(name, mesh)?;
            Ok(CommandResult::AddProfileGrid(definition_result(document, id)?))
        }
        Command::AddEllipsoid { name, center, radii, rows, columns } => {
            let mesh = media_mesh::surface::ellipsoid(*center, *radii, rows.unwrap_or(10), columns.unwrap_or(16))?;
            let id = document.add_definition(name, mesh)?;
            Ok(CommandResult::AddEllipsoid(definition_result(document, id)?))
        }
        Command::AddStrand { name, p0, p1, p2, p3, steps, width, thickness, taper_start, taper_end, up } => {
            let mesh = media_mesh::surface::strand(
                [*p0, *p1, *p2, *p3],
                *steps,
                *width,
                *thickness,
                taper_start.unwrap_or(0.85),
                taper_end.unwrap_or(0.04),
                up.unwrap_or([1.0, 0.0, 0.0]),
            )?;
            let id = document.add_definition(name, mesh)?;
            Ok(CommandResult::AddStrand(definition_result(document, id)?))
        }
        Command::AddBezierTube { name, p0, p1, p2, p3, steps, radii, sides, aspect, up, cap_start, cap_end } => {
            let options = media_mesh::surface::TubeOptions {
                sides: sides.unwrap_or(8),
                aspect: aspect.unwrap_or(1.0),
                up: up.unwrap_or([0.0, 0.0, 1.0]),
                cap_start: cap_start.unwrap_or(true),
                cap_end: cap_end.unwrap_or(true),
            };
            let (mesh, samples) = media_mesh::surface::bezier_tube([*p0, *p1, *p2, *p3], *steps, radii, options)?;
            let id = document.add_definition(name, mesh)?;
            Ok(CommandResult::AddBezierTube(BezierTubeResult { definition: id.0, preview: preview(document, id)?, samples }))
        }
        Command::AddRuledPatch { name, leading, trailing, rows, columns, billow, ramp, flip } => {
            let options = media_mesh::surface::RuledPatchOptions {
                rows: *rows,
                columns: *columns,
                billow: billow.unwrap_or([0.0; 3]),
                ramp: ramp.unwrap_or(1.0),
                flip: flip.unwrap_or(false),
            };
            let mesh = media_mesh::surface::ruled_patch(leading, trailing, options)?;
            let id = document.add_definition(name, mesh)?;
            Ok(CommandResult::AddRuledPatch(definition_result(document, id)?))
        }
        Command::AddEllipsoidPatch { name, center, radii, cone_angle, rings, segments } => {
            let mesh = media_mesh::surface::ellipsoid_patch(*center, *radii, *cone_angle, *rings, *segments)?;
            let id = document.add_definition(name, mesh)?;
            Ok(CommandResult::AddEllipsoidPatch(definition_result(document, id)?))
        }
        Command::AddEllipsoidShell {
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
        } => {
            let options = media_mesh::surface::EllipsoidShellOptions {
                center: *center,
                outer: *outer,
                inner: *inner,
                theta_min: *theta_min,
                theta_max: *theta_max,
                columns: *columns,
                rows: *rows,
                edge_height: *edge_height,
                edge_slope: *edge_slope,
                edge_power: *edge_power,
                top_elevation: *top_elevation,
            };
            let mesh = media_mesh::surface::ellipsoid_shell(&options)?;
            let id = document.add_definition(name, mesh)?;
            Ok(CommandResult::AddEllipsoidShell(definition_result(document, id)?))
        }
        Command::Bridge { definition, a, b } => {
            let id = DefinitionId(*definition);
            let mut mesh = document
                .definition_mesh(id)
                .ok_or_else(|| Error::invalid_input(format!("no definition {}", id.0)))?
                .clone();
            let a: Vec<VertexId> = a.iter().copied().map(VertexId).collect();
            let b: Vec<VertexId> = b.iter().copied().map(VertexId).collect();
            let _ = mesh.bridge(&a, &b)?;
            document.set_definition_mesh(id, mesh)?;
            Ok(CommandResult::Bridge(definition_result(document, id)?))
        }
        Command::MarkSeams { definition, edges, edges_of } => {
            let id = DefinitionId(*definition);
            let mut mesh = document
                .definition_mesh(id)
                .ok_or_else(|| Error::invalid_input(format!("no definition {}", id.0)))?
                .clone();
            let edges = match (edges, edges_of) {
                (Some(pairs), None) => {
                    pairs.iter().map(|[a, b]| Edge::new(VertexId(*a), VertexId(*b))).collect::<Vec<_>>()
                }
                (None, Some(selection)) => boundary_edges(&mesh, selection)?,
                _ => return Err(Error::invalid_input("mark-seams takes either `edges` or `edgesOf`, not both")),
            };
            mesh.mark_seams(&edges)?;
            document.set_definition_mesh(id, mesh)?;
            Ok(CommandResult::MarkSeams(SeamResult { definition: id.0, seams: edges.len(), preview: preview(document, id)? }))
        }
        Command::Unwrap { definition, padding, resolution } => {
            let id = DefinitionId(*definition);
            let mut mesh = document
                .definition_mesh(id)
                .ok_or_else(|| Error::invalid_input(format!("no definition {}", id.0)))?
                .clone();
            let options = UnwrapOptions {
                padding: padding.unwrap_or(4.0),
                resolution: resolution.unwrap_or(1024),
            };
            let report = mesh.unwrap(&options)?;
            document.set_definition_mesh(id, mesh)?;
            Ok(CommandResult::Unwrap(UnwrapResult {
                definition: id.0,
                islands: report.islands,
                faces: report.faces,
                missing: report.missing.iter().map(|face| face.0).collect(),
                outside: report.outside,
                flipped: report.flipped.iter().map(|face| face.0).collect(),
                overlap_cells: report.overlap_cells,
                resolution: report.resolution,
                preview: preview(document, id)?,
            }))
        }
        Command::SetUvs { definition, samples } => {
            let id = DefinitionId(*definition);
            let mut mesh = document
                .definition_mesh(id)
                .ok_or_else(|| Error::invalid_input(format!("no definition {}", id.0)))?
                .clone();
            let samples: Vec<CornerUv> =
                samples.iter().map(|sample| CornerUv { face: FaceId(sample.face), corner: sample.corner, uv: sample.uv }).collect();
            mesh.set_corner_uvs(&samples)?;
            document.set_definition_mesh(id, mesh)?;
            Ok(CommandResult::SetUvs(UvWriteResult { definition: id.0, corners: samples.len(), preview: preview(document, id)? }))
        }
        Command::ClearUvs { definition } => {
            let id = DefinitionId(*definition);
            let mut mesh = document
                .definition_mesh(id)
                .ok_or_else(|| Error::invalid_input(format!("no definition {}", id.0)))?
                .clone();
            mesh.clear_corner_uvs();
            document.set_definition_mesh(id, mesh)?;
            Ok(CommandResult::ClearUvs(definition_result(document, id)?))
        }
        Command::SetWeights { definition, weights } => {
            let id = DefinitionId(*definition);
            document.set_weights(id, weights.clone())?;
            Ok(CommandResult::SetWeights(WeightedResult {
                definition: id.0,
                weighted: document.weights(id).len(),
                preview: preview(document, id)?,
            }))
        }
        Command::ClearWeights { definition } => {
            let id = DefinitionId(*definition);
            document.clear_weights(id)?;
            Ok(CommandResult::ClearWeights(WeightedResult { definition: id.0, weighted: 0, preview: preview(document, id)? }))
        }
        Command::PaintWeights { definition, joint, point, radius, weight } => {
            let id = DefinitionId(*definition);
            let painted = document.paint_weights(id, *joint, *point, *radius, *weight)?;
            Ok(CommandResult::PaintWeights(PaintedWeightsResult { definition: id.0, painted, preview: preview(document, id)? }))
        }
        Command::MorphAdd { definition, morph } => {
            let id = DefinitionId(*definition);
            let index = document.add_morph(id, morph.clone())?;
            Ok(CommandResult::MorphAdd(MorphAddResult { definition: id.0, index, preview: preview(document, id)? }))
        }
        Command::MorphWeight { definition, name, weight } => {
            let id = DefinitionId(*definition);
            let weight = document.set_morph_weight(id, name, *weight)?;
            Ok(CommandResult::MorphWeight(MorphWeightResult { definition: id.0, weight, preview: preview(document, id)? }))
        }
        Command::MorphRemove { definition, name } => {
            let id = DefinitionId(*definition);
            let removed = document.remove_morph(id, name)?;
            Ok(CommandResult::MorphRemove(MorphRemoveResult { definition: id.0, name: removed.name, preview: preview(document, id)? }))
        }
        Command::ModifierAdd { definition, modifier } => {
            let id = DefinitionId(*definition);
            let index = document.add_modifier(id, modifier.clone())?;
            Ok(CommandResult::ModifierAdd(ModifierAddResult {
                definition: id.0,
                index,
                modifiers: modifier_count(document, id),
                preview: preview(document, id)?,
            }))
        }
        Command::ModifierRemove { definition, index } => {
            let id = DefinitionId(*definition);
            let removed = document.remove_modifier(id, *index)?;
            Ok(CommandResult::ModifierRemove(ModifierRemoveResult {
                definition: id.0,
                removed: removed.kind().to_owned(),
                modifiers: modifier_count(document, id),
                preview: preview(document, id)?,
            }))
        }
        Command::ModifierUpdate { definition, index, modifier } => {
            let id = DefinitionId(*definition);
            document.update_modifier(id, *index, modifier.clone())?;
            Ok(CommandResult::ModifierUpdate(ModifierUpdateResult {
                definition: id.0,
                index: *index,
                modifiers: modifier_count(document, id),
                preview: preview(document, id)?,
            }))
        }
        Command::ModifierReorder { definition, from, to } => {
            let id = DefinitionId(*definition);
            document.reorder_modifier(id, *from, *to)?;
            Ok(CommandResult::ModifierReorder(ModifierReorderResult {
                definition: id.0,
                from: *from,
                to: *to,
                preview: preview(document, id)?,
            }))
        }
        Command::ModifierApply { definition, index } => {
            let id = DefinitionId(*definition);
            document.apply_modifier(id, *index)?;
            Ok(CommandResult::ModifierApply(ModifierApplyResult {
                definition: id.0,
                modifiers: modifier_count(document, id),
                preview: preview(document, id)?,
            }))
        }
        Command::Place { name, definition, transform } => {
            let transform = transform.affine()?;
            let id = document.add_object(name, DefinitionId(*definition), transform)?;
            Ok(CommandResult::Place(PlacementResult { object: id.0, world_bounds: bounds_of_opt(document.object_world_bounds(id)) }))
        }
        Command::TransformObject { object, transform } => {
            let id = ObjectId(*object);
            document.set_object_transform(id, transform.affine()?)?;
            Ok(CommandResult::TransformObject(PlacementResult {
                object: id.0,
                world_bounds: bounds_of_opt(document.object_world_bounds(id)),
            }))
        }
        Command::ShowObject { object, visible } => {
            let id = ObjectId(*object);
            document.set_object_visible(id, *visible)?;
            Ok(CommandResult::ShowObject(ShowObjectResult { object: id.0, visible: *visible }))
        }
        Command::Extrude { definition, point, distance, tolerance } => {
            let (mesh, face) = face_of(document, *definition, *point, *tolerance)?;
            let edited = mesh.extrude_faces(&[face], *distance)?;
            let id = DefinitionId(*definition);
            document.set_definition_mesh(id, edited)?;
            Ok(CommandResult::Extrude(FaceEditResult { definition: id.0, face: face.0, preview: preview(document, id)? }))
        }
        Command::Inset { definition, point, amount, tolerance } => {
            let (mesh, face) = face_of(document, *definition, *point, *tolerance)?;
            let edited = mesh.inset_face(face, *amount)?;
            let id = DefinitionId(*definition);
            document.set_definition_mesh(id, edited)?;
            Ok(CommandResult::Inset(FaceEditResult { definition: id.0, face: face.0, preview: preview(document, id)? }))
        }
        Command::Mirror { definition, axis, tolerance } => {
            let id = DefinitionId(*definition);
            let mesh = mesh_of(document, id)?.clone();
            let mirrored = mesh.mirror(*axis, tolerance.unwrap_or(DEFAULT_TOLERANCE))?;
            document.set_definition_mesh(id, mirrored)?;
            Ok(CommandResult::Mirror(definition_result(document, id)?))
        }
        Command::Weld { definition, tolerance } => {
            let id = DefinitionId(*definition);
            let mesh = mesh_of(document, id)?.clone();
            let welded = mesh.weld(*tolerance);
            document.set_definition_mesh(id, welded)?;
            Ok(CommandResult::Weld(definition_result(document, id)?))
        }
        Command::AddMaterial { name, color } => {
            let slot = document.add_material(name, color)?;
            Ok(CommandResult::AddMaterial(MaterialResult { slot, name: name.clone(), color: color.clone() }))
        }
        Command::MaterialUpdate { slot, color } => {
            document.update_material(*slot, color)?;
            let name = document.materials().get(*slot as usize).map_or_else(String::new, |material| material.name.clone());
            Ok(CommandResult::MaterialUpdate(MaterialResult { slot: *slot, name, color: color.clone() }))
        }
        Command::SkeletonSet { joints } => {
            document.set_skeleton(joints)?;
            let joints = document.skeleton().map_or(0, media_skeletal_animation::Skeleton::len);
            Ok(CommandResult::SkeletonSet(SkeletonSetResult { joints, records: document.skeleton_records() }))
        }
        Command::SkeletonClear => {
            document.clear_skeleton()?;
            Ok(CommandResult::SkeletonClear(SkeletonClearResult { joints: 0 }))
        }
        Command::TextureAdd { name, media_type, data } => {
            let bytes = media_mesh::base64::decode(data)
                .map_err(|error| Error::invalid_input(format!("texture `{name}`: {error}")))?;
            let media_type = media_type.clone().unwrap_or_else(|| "image/png".to_owned());
            let texture = document.add_texture(name, &media_type, bytes)?;
            let bytes = document.textures().get(texture as usize).map_or(0, |entry| entry.bytes.len());
            Ok(CommandResult::TextureAdd(TextureAddResult { texture, name: name.clone(), bytes }))
        }
        Command::TextureAssign { slot, texture, usage } => {
            document.assign_texture_usage(*slot, *texture, *usage)?;
            Ok(CommandResult::TextureAssign(TextureAssignResult { slot: *slot, texture: *texture, usage: *usage }))
        }
        Command::ClipAdd { clip } => {
            let name = clip.name.clone();
            document.add_clip(clip.clone())?;
            Ok(CommandResult::ClipAdd(ClipAddResult { name, clips: document.clips().len() }))
        }
        Command::ClipRemove { name } => {
            document.remove_clip(name)?;
            Ok(CommandResult::ClipRemove(ClipRemoveResult { removed: name.clone(), clips: document.clips().len() }))
        }
        Command::ConfigureAudio { numerator, denominator, sample_rate, duration_frames } => {
            let result =
                crate::audio::configure_audio(document, *numerator, *denominator, *sample_rate, *duration_frames)?;
            Ok(CommandResult::ConfigureAudio(result))
        }
        Command::AudioAssetAdd { id, revision, media_type, data } => {
            let result = crate::audio::audio_asset_add(document, id.clone(), *revision, media_type.clone(), data)?;
            Ok(CommandResult::AudioAssetAdd(result))
        }
        Command::AudioAssetRemove { id } => {
            Ok(CommandResult::AudioAssetRemove(crate::audio::audio_asset_remove(document, id.clone())?))
        }
        Command::AudioTrackAdd { id, name, kind, gain, muted } => {
            let result = crate::audio::audio_track_add(document, id.clone(), name.clone(), kind.clone(), *gain, *muted)?;
            Ok(CommandResult::AudioTrackAdd(result))
        }
        Command::AudioTrackUpdate { id, name, gain, muted } => {
            let result = crate::audio::audio_track_update(document, id.clone(), name.clone(), *gain, *muted)?;
            Ok(CommandResult::AudioTrackUpdate(result))
        }
        Command::AudioTrackRemove { id } => {
            Ok(CommandResult::AudioTrackRemove(crate::audio::audio_track_remove(document, id.clone())?))
        }
        Command::AudioClipAdd {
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
        } => {
            let result = crate::audio::audio_clip_add(
                document,
                track.clone(),
                id.clone(),
                asset.clone(),
                *start_frame,
                *source_in,
                *source_out,
                *gain,
                *fade_in,
                *fade_out,
                *locked,
            )?;
            Ok(CommandResult::AudioClipAdd(result))
        }
        Command::AudioClipUpdate { track, clip, gain, fade_in, fade_out, locked } => {
            let result =
                crate::audio::audio_clip_update(document, track.clone(), clip.clone(), *gain, *fade_in, *fade_out, *locked)?;
            Ok(CommandResult::AudioClipUpdate(result))
        }
        Command::AudioClipMove { track, clip, start_frame } => {
            let result = crate::audio::audio_clip_move(document, track.clone(), clip.clone(), *start_frame)?;
            Ok(CommandResult::AudioClipMove(result))
        }
        Command::AudioClipTrim { track, clip, start_frame, source_in, source_out } => {
            let result =
                crate::audio::audio_clip_trim(document, track.clone(), clip.clone(), *start_frame, *source_in, *source_out)?;
            Ok(CommandResult::AudioClipTrim(result))
        }
        Command::AudioClipSplit { track, clip, at_frame, new_clip } => {
            let result = crate::audio::audio_clip_split(document, track.clone(), clip.clone(), *at_frame, new_clip.clone())?;
            Ok(CommandResult::AudioClipSplit(result))
        }
        Command::AudioClipRemove { track, clip } => {
            let result = crate::audio::audio_clip_remove(document, track.clone(), clip.clone())?;
            Ok(CommandResult::AudioClipRemove(result))
        }
        Command::AudioInsertFrames { at_frame, frames } => {
            let result = crate::audio::audio_insert_frames(document, *at_frame, *frames)?;
            Ok(CommandResult::AudioInsertFrames(result))
        }
        Command::RecordModel { record } => {
            document.upsert_model(record.clone())?;
            Ok(CommandResult::RecordModel(RecordModelResult { path: record.path.clone(), models: document.models().len() }))
        }
        Command::ForgetModel { path } => {
            let removed = document.remove_model(path);
            Ok(CommandResult::ForgetModel(ForgetModelResult { path: path.clone(), removed, models: document.models().len() }))
        }
        Command::RemoveObject { object } => {
            let removed = document.remove_object(ObjectId(*object))?;
            Ok(CommandResult::RemoveObject(RemoveObjectResult { object: removed.id.0, name: removed.name }))
        }
        Command::RemoveDefinition { definition } => {
            let removed = document.remove_definition(DefinitionId(*definition))?;
            Ok(CommandResult::RemoveDefinition(RemoveDefinitionResult { definition: removed.id.0, name: removed.name }))
        }
        Command::OverrideMaterial { object, slot, material } => {
            let id = ObjectId(*object);
            let material = document.set_material_override(id, *slot, *material)?;
            Ok(CommandResult::OverrideMaterial(OverrideMaterialResult { object: id.0, slot: *slot, material }))
        }
        Command::AssignMaterial { definition, point, by, slot, tolerance } => {
            let id = DefinitionId(*definition);
            let mesh = mesh_of(document, id)?;
            let faces: Vec<FaceId> = match (point, by) {
                (Some(point), None) => vec![face_of(document, *definition, *point, *tolerance)?.1],
                (None, Some(by)) => mesh.select_faces(by)?,
                _ => return Err(Error::invalid_input("assign-material takes either `point` or `by`, not both")),
            };
            let mut edited = mesh.clone();
            for face in &faces {
                edited.set_material(*face, *slot)?;
            }
            document.set_definition_mesh(id, edited)?;
            let ids: Vec<u32> = faces.iter().map(|face| face.0).collect();
            Ok(CommandResult::AssignMaterial(AssignMaterialResult {
                definition: id.0,
                face: ids.first().copied(),
                faces: ids,
                slot: *slot,
            }))
        }
        Command::SelectFaces { definition, by } => {
            let mesh = mesh_of(document, DefinitionId(*definition))?;
            let faces = mesh.select_faces(by)?;
            Ok(CommandResult::SelectFaces(SelectionResult {
                definition: *definition,
                faces: faces.iter().map(|face| face.0).collect(),
            }))
        }
        Command::GroupFaces { definition, name, by } => {
            let id = DefinitionId(*definition);
            let mesh = mesh_of(document, id)?;
            let faces = mesh.select_faces(by)?;
            let mut edited = mesh.clone();
            edited.set_face_group(name, &faces)?;
            document.set_definition_mesh(id, edited)?;
            Ok(CommandResult::GroupFaces(GroupFacesResult {
                definition: id.0,
                name: name.clone(),
                faces: faces.iter().map(|face| face.0).collect(),
                preview: preview(document, id)?,
            }))
        }
        Command::UngroupFaces { definition, name } => {
            let id = DefinitionId(*definition);
            let mesh = mesh_of(document, id)?;
            let mut edited = mesh.clone();
            let removed = edited.remove_face_group(name);
            document.set_definition_mesh(id, edited)?;
            Ok(CommandResult::UngroupFaces(UngroupFacesResult { definition: id.0, name: name.clone(), removed }))
        }
        Command::WorldPoint { object, point } => {
            let id = ObjectId(*object);
            let point = document
                .object_world_point(id, *point)
                .ok_or_else(|| Error::invalid_input(format!("no object {}", id.0)))?;
            Ok(CommandResult::WorldPoint(WorldPointResult { object: id.0, point }))
        }
        Command::MoveVertices { definition, vertices, delta, moves } => {
            let id = DefinitionId(*definition);
            let mesh = mesh_of(document, id)?.clone();
            // Either one shared delta for the listed vertices or a per-vertex
            // stroke list; giving both or neither is refused.
            let moves: Vec<(VertexId, Vec3)> = match (delta, moves) {
                (Some(delta), None) => {
                    if !delta.iter().all(|value| value.is_finite()) {
                        return Err(Error::invalid_input("move-vertices: the delta is not a finite vector"));
                    }
                    vertices.iter().map(|vertex| (VertexId(*vertex), *delta)).collect()
                }
                (None, Some(moves)) => {
                    if moves.iter().any(|entry| !entry.delta.iter().all(|value| value.is_finite())) {
                        return Err(Error::invalid_input("move-vertices: a move delta is not a finite vector"));
                    }
                    moves.iter().map(|entry| (VertexId(entry.vertex), entry.delta)).collect()
                }
                _ => return Err(Error::invalid_input("move-vertices takes either `delta` or `moves`, not both")),
            };
            if moves.is_empty() {
                return Err(Error::invalid_input("move-vertices has no vertices to move"));
            }
            let mut mesh = mesh;
            for (vertex, delta) in &moves {
                let position = mesh
                    .position(*vertex)
                    .ok_or_else(|| Error::invalid_input(format!("vertex {} does not exist", vertex.0)))?;
                mesh.set_position(*vertex, [position[0] + delta[0], position[1] + delta[1], position[2] + delta[2]])?;
            }
            document.set_definition_mesh(id, mesh)?;
            Ok(CommandResult::MoveVertices(MovedVerticesResult { definition: id.0, moved: moves.len(), preview: preview(document, id)? }))
        }
        Command::SmoothVertices { definition, vertices, iterations, strength } => {
            let id = DefinitionId(*definition);
            let strength = strength.unwrap_or(0.5);
            let iterations = iterations.unwrap_or(1);
            let mut mesh = mesh_of(document, id)?.clone();
            let selected: BTreeSet<u32> = vertices.iter().copied().collect();
            let ids: Vec<VertexId> = selected.iter().copied().map(VertexId).collect();
            mesh.smooth_vertices(&ids, strength, iterations)?;
            document.set_definition_mesh(id, mesh)?;
            Ok(CommandResult::SmoothVertices(SmoothedVerticesResult {
                definition: id.0,
                smoothed: selected.len(),
                iterations,
                preview: preview(document, id)?,
            }))
        }
        Command::DeleteVertices { definition, vertices } => {
            let id = DefinitionId(*definition);
            let mut mesh = mesh_of(document, id)?.clone();
            for vertex in vertices {
                mesh.remove_vertex(VertexId(*vertex))?;
            }
            // A topology change that drops a vertex still referenced by a
            // binding or a shape key is refused whole by the definition check.
            document.set_definition_mesh(id, mesh)?;
            Ok(CommandResult::DeleteVertices(DeletedVerticesResult {
                definition: id.0,
                deleted: vertices.len(),
                preview: preview(document, id)?,
            }))
        }
        Command::Bevel { definition, width, segments, edges, edges_of } => {
            let id = DefinitionId(*definition);
            let mesh = mesh_of(document, id)?.clone();
            let edges = match (edges, edges_of) {
                (Some(pairs), None) => {
                    let mut edges = Vec::with_capacity(pairs.len());
                    for [a, b] in pairs {
                        edges.push(Edge::new(VertexId(*a), VertexId(*b)));
                    }
                    edges
                }
                (None, Some(by)) => {
                    let mut edges = std::collections::BTreeSet::new();
                    for face in mesh.select_faces(by)? {
                        let loop_ids = mesh.face(face).ok_or_else(|| Error::invalid_input(format!("no face {}", face.0)))?.vertices.clone();
                        for index in 0..loop_ids.len() {
                            edges.insert(Edge::new(loop_ids[index], loop_ids[(index + 1) % loop_ids.len()]));
                        }
                    }
                    edges.into_iter().collect()
                }
                (Some(_), Some(_)) => {
                    return Err(Error::invalid_input("bevel takes `edges` or `edgesOf`, not both"))
                }
                (None, None) => return Err(Error::invalid_input("bevel needs `edges` or `edgesOf`")),
            };
            let count = edges.len();
            let beveled = mesh.bevel_edges(&edges, *width, *segments)?;
            document.set_definition_mesh(id, beveled)?;
            Ok(CommandResult::Bevel(BevelResult { definition: id.0, edges: count, preview: preview(document, id)? }))
        }
        Command::SculptField { definition, fields } => {
            let id = DefinitionId(*definition);
            let mut mesh = mesh_of(document, id)?.clone();
            let layers = media_mesh::field::apply_fields(&mut mesh, fields)?;
            document.set_definition_mesh(id, mesh)?;
            let affected = layers.iter().map(|layer| layer.affected).sum::<usize>();
            let layers = layers
                .iter()
                .map(|layer| ShapeFieldLayer { affected: layer.affected, max_displacement: layer.max_displacement })
                .collect();
            Ok(CommandResult::SculptField(SculptFieldResult { definition: id.0, affected, layers, preview: preview(document, id)? }))
        }
        Command::MorphFieldAdd { definition, name, weight, fields } => {
            let id = DefinitionId(*definition);
            let mesh = mesh_of(document, id)?;
            let morph = media_mesh::field::morph_from_fields(mesh, name, weight.unwrap_or(0.0), fields)?;
            let offsets = morph.offsets.len();
            let index = document.add_morph(id, morph)?;
            Ok(CommandResult::MorphFieldAdd(MorphBakeResult { definition: id.0, index, offsets, preview: preview(document, id)? }))
        }
        Command::AutoWeights { definition, segments, bias, power, max_influences, threshold, max_distance, locked } => {
            let id = DefinitionId(*definition);
            let mesh = mesh_of(document, id)?.clone();
            let joint_count = document
                .skeleton()
                .ok_or_else(|| Error::invalid_input("auto-weights needs a document skeleton"))?
                .len() as u32;
            for segment in segments {
                if segment.joint >= joint_count {
                    return Err(Error::invalid_input(format!(
                        "auto-weights: bone segment names joint {} of {joint_count}",
                        segment.joint
                    )));
                }
            }
            let options = media_mesh::AutoWeightOptions {
                bias: *bias,
                power: *power,
                max_influences: max_influences.map(|value| value as usize).unwrap_or(media_mesh::MAX_INFLUENCES),
                threshold: threshold.unwrap_or(0.0),
                max_distance: *max_distance,
                locked: locked.iter().flatten().map(|id| media_mesh::VertexId(*id)).collect(),
            };
            let (weights, report) = media_mesh::auto_weights(&mesh, segments, document.weights(id), &options)?;
            if !report.unbound.is_empty() {
                let shown: Vec<String> = report.unbound.iter().take(8).map(u32::to_string).collect();
                let more = if report.unbound.len() > shown.len() {
                    format!(" and {} more", report.unbound.len() - shown.len())
                }
                else {
                    String::new()
                };
                return Err(Error::invalid_input(format!(
                    "auto-weights left {} vertices unbound: {}{more}",
                    report.unbound.len(),
                    shown.join(", ")
                )));
            }
            let bound = report.bound;
            let locked_count = report.locked;
            let trimmed = report.trimmed;
            let unbound = report.unbound;
            document.set_weights(id, weights)?;
            Ok(CommandResult::AutoWeights(AutoWeightsResult {
                definition: id.0,
                bound,
                unbound,
                locked: locked_count,
                trimmed,
                preview: preview(document, id)?,
            }))
        }
        Command::MorphRotateAdd { definition, name, pivot, axis, degrees, weight, mask } => {
            let id = DefinitionId(*definition);
            let mesh = mesh_of(document, id)?;
            let mask = mask.clone().unwrap_or(media_mesh::FieldMask::All);
            let morph = media_mesh::field::morph_rotation(mesh, name, weight.unwrap_or(0.0), *pivot, *axis, *degrees, &mask)?;
            let offsets = morph.offsets.len();
            let index = document.add_morph(id, morph)?;
            Ok(CommandResult::MorphRotateAdd(MorphBakeResult { definition: id.0, index, offsets, preview: preview(document, id)? }))
        }
    }
}

fn definition_result(document: &MeshDocument, id: DefinitionId) -> Result<DefinitionResult, Error> {
    Ok(DefinitionResult { definition: id.0, preview: preview(document, id)? })
}

fn modifier_count(document: &MeshDocument, id: DefinitionId) -> usize {
    document.definition(id).map_or(0, |definition| definition.modifiers.len())
}

fn bounds_of_opt(bounds: Option<geometry::Aabb3>) -> Option<Bounds> {
    bounds.map(bounds_of)
}

fn preview(document: &MeshDocument, definition: DefinitionId) -> Result<MeshSummary, Error> {
    let found = document
        .previews()
        .into_iter()
        .find(|preview| preview.definition == definition)
        .ok_or_else(|| Error::invalid_input(format!("no definition {}", definition.0)))?;
    Ok(MeshSummary {
        definition: found.definition.0,
        name: found.name,
        vertices: found.vertices,
        faces: found.faces,
        bounds: bounds_of(found.bounds),
        groups: found.groups,
        uv_corners: found.uv_corners,
        seams: found.seams,
        modifiers: found.modifiers,
        evaluated_faces: found.evaluated_faces,
        evaluated_vertices: found.evaluated_vertices,
        stack_ok: found.stack_ok,
        skinned: found.skinned,
        weighted_vertices: found.weighted_vertices,
        morphs: found.morphs,
    })
}

fn mesh_of(document: &MeshDocument, definition: DefinitionId) -> Result<&Mesh, Error> {
    document.definition_mesh(definition).ok_or_else(|| Error::invalid_input(format!("no definition {}", definition.0)))
}

/// The mesh and the one face containing `point`, or a refusal naming the point.
fn face_of(document: &MeshDocument, definition: u32, point: Vec3, tolerance: Option<f32>) -> Result<(&Mesh, media_mesh::FaceId), Error> {
    let id = DefinitionId(definition);
    let mesh = mesh_of(document, id)?;
    let face = mesh
        .face_at(point, tolerance.unwrap_or(DEFAULT_TOLERANCE))
        .ok_or_else(|| Error::invalid_input(format!("no face of definition {definition} passes through {point:?}")))?;
    Ok((mesh, face))
}

/// Every visible placement baked into one mesh, in millimetres.
fn merged(document: &MeshDocument) -> Result<Mesh, Error> {
    let mut merged = Mesh::new();
    for object in document.objects().iter().filter(|object| object.visible) {
        let mut mesh = document
            .evaluated_mesh(object.definition)?
            .ok_or_else(|| Error::invalid_input(format!("no definition {}", object.definition.0)))?;
        mesh.transform(&object.transform)?;
        let mut remap: BTreeMap<VertexId, VertexId> = BTreeMap::new();
        for vertex in mesh.vertices() {
            let position = mesh
                .position(vertex.id)
                .ok_or_else(|| Error::invalid_input("a placed vertex has no position"))?;
            remap.insert(vertex.id, merged.add_vertex(position));
        }
        for face in mesh.faces() {
            let corners: Vec<VertexId> = face.vertices.iter().filter_map(|id| remap.get(id).copied()).collect();
            if corners.len() < 3 {
                continue;
            }
            let added = merged.add_face(&corners)?;
            if face.material != 0 {
                merged.set_material(added, face.material)?;
            }
        }
    }
    Ok(merged)
}

/// Accepts a bare document or the result of a previous call.
pub(crate) fn decode_document(text: &str) -> Result<MeshDocument, Error> {
    let value: Value = serde_json::from_str(text).map_err(|error| Error::invalid_input(format!("document: {error}")))?;
    let value = if value.get("schema").is_some() {
        value
    } else {
        value
            .get("document")
            .cloned()
            .ok_or_else(|| Error::invalid_input("document: expected a document, or a call result carrying one"))?
    };
    MeshDocument::from_json(&value.to_string())
}

/// A rigid frame: millimetres and an `[x, y, z, w]` unit quaternion.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RigidFrame {
    /// Translation in millimetres.
    pub translation: Vec3,
    /// Rotation as an `[x, y, z, w]` quaternion.
    pub rotation: [f32; 4],
}

impl RigidFrame {
    pub(crate) fn quat(self) -> Quat {
        Quat { w: self.rotation[3], x: self.rotation[0], y: self.rotation[1], z: self.rotation[2] }
    }

    pub(crate) fn from_quat(translation: Vec3, quat: Quat) -> Self {
        Self { translation, rotation: [quat.x, quat.y, quat.z, quat.w] }
    }

    pub(crate) fn finite(self) -> Result<Self, Error> {
        if self.translation.iter().all(|value| value.is_finite()) && self.rotation.iter().all(|value| value.is_finite()) {
            Ok(self)
        }
        else {
            Err(Error::invalid_input("a rigid frame member is not a finite number"))
        }
    }
}

/// A local transform: translation, pivot, rotation and scale.
///
/// The pivot form is the one the authoring contract states:
/// `T(translation) · T(pivot) · R · S · T(−pivot)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trs {
    /// Translation in millimetres.
    pub translation: Vec3,
    /// Rotation as an `[x, y, z, w]` quaternion.
    pub rotation: [f32; 4],
    /// Positive scale on each axis.
    pub scale: Vec3,
    /// Pivot in millimetres.
    pub pivot: Vec3,
}

impl Default for Trs {
    fn default() -> Self {
        Self { translation: [0.0; 3], rotation: [0.0, 0.0, 0.0, 1.0], scale: [1.0; 3], pivot: [0.0; 3] }
    }
}

impl Trs {
    pub(crate) fn affine(&self) -> Result<Affine3, Error> {
        let finite = self.translation.iter().all(|value| value.is_finite())
            && self.rotation.iter().all(|value| value.is_finite())
            && self.scale.iter().all(|value| value.is_finite())
            && self.pivot.iter().all(|value| value.is_finite());
        if !finite {
            return Err(Error::invalid_input("a transform member is not a finite number"));
        }
        if self.scale.iter().any(|value| *value <= 1e-6) {
            return Err(Error::invalid_input("scale must be positive on every axis, mirroring is not a transform"));
        }
        let [x, y, z, w] = self.rotation;
        let length = (x * x + y * y + z * z + w * w).sqrt();
        if !(length > 1e-6) {
            return Err(Error::invalid_input("rotation quaternion is zero"));
        }
        let rotation = Quat { w: w / length, x: x / length, y: y / length, z: z / length };
        let scale = Mat3 {
            x: [self.scale[0], 0.0, 0.0],
            y: [0.0, self.scale[1], 0.0],
            z: [0.0, 0.0, self.scale[2]],
        };
        let inner = Affine3 { m: rotation.to_mat3().then(&scale), t: [0.0; 3] };
        let pivoted = Affine3::around_pivot(self.pivot, &inner);
        Ok(Affine3::translate(self.translation).then(&pivoted))
    }
}

/// The edges a face region uses exactly once: its own outline.
fn boundary_edges(mesh: &Mesh, selection: &FaceSelection) -> Result<Vec<Edge>, Error> {
    let mut counts: BTreeMap<Edge, usize> = BTreeMap::new();
    for id in mesh.select_faces(selection)? {
        let Some(face) = mesh.face(id)
        else {
            continue;
        };
        for corner in 0..face.vertices.len() {
            let edge = Edge::new(face.vertices[corner], face.vertices[(corner + 1) % face.vertices.len()]);
            *counts.entry(edge).or_default() += 1;
        }
    }
    Ok(counts.into_iter().filter(|(_, count)| *count == 1).map(|(edge, _)| edge).collect())
}

fn default_fps() -> f32 {
    24.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip::{
        ClipDeclaration, LoopMode, MorphTrack, ObjectKey, ObjectTrack, RotationKey, RotationTrack, TranslationKey, TranslationTrack,
        WeightKey,
    };
    use crate::change::{definition_reason_name, object_reason_name};
    use crate::command::{JointRecord, JointRole, TextureUsage, WeightedVertex};
    use crate::review::{RenderClip, RenderPose, RenderRequest, RenderResult, pass_name};
    use crate::skeletal_animation::{JointDeclaration, RotationDeclaration, SkeletonDeclaration};
    use media_viewport::{Camera, Pass, ReviewOptions};
    use serde_json::json;

    fn run(document: &str, commands: &[Command]) -> ApplyResult {
        apply_commands(document, commands, None).expect("the batch applies")
    }

    fn boxed() -> String {
        let empty = new_document().expect("new");
        run(&empty, &[Command::AddBoxy { name: "crate".into(), size: [100.0, 100.0, 100.0] }]).document
    }

    fn joint(name: &str, parent: Option<&str>, head: Vec3, tail: Vec3) -> JointDeclaration {
        JointDeclaration { name: name.into(), parent: parent.map(str::to_owned), head, tail, up: [0.0, 0.0, 1.0], hinge: None }
    }

    fn joint_record(name: &str, parent: Option<&str>, head: Vec3, tail: Vec3) -> JointRecord {
        JointRecord { name: name.into(), parent: parent.map(str::to_owned), head, tail, up: [0.0, 0.0, 1.0], role: JointRole::Deform, hinge: None }
    }

    fn uniform_weights(document: &str, definition: u32, joint: u32) -> Vec<WeightedVertex> {
        vertices_typed(document, definition)
            .expect("vertices")
            .vertices
            .into_iter()
            .map(|vertex| WeightedVertex {
                vertex: VertexId(vertex.id),
                influences: vec![media_mesh::Influence { joint, weight: 1.0 }],
            })
            .collect()
    }

    fn glb_header(glb: &[u8]) -> Value {
        assert_eq!(&glb[0..4], b"glTF");
        let json_len = u32::from_le_bytes(glb[12..16].try_into().expect("length")) as usize;
        serde_json::from_slice(&glb[20..20 + json_len]).expect("json chunk")
    }

    fn pass_bytes(result: &RenderResult, name: &str) -> Vec<u8> {
        result
            .passes
            .iter()
            .find(|pass| pass_name(pass.pass) == name)
            .map_or_else(|| panic!("no {name} pass"), |pass| pass.png.clone())
    }

    fn definition_reasons(change: &media_mesh::DefinitionChange) -> Vec<&'static str> {
        change.reasons.iter().map(|reason| definition_reason_name(*reason)).collect()
    }

    fn object_reasons(change: &media_mesh::ObjectChange) -> Vec<&'static str> {
        change.reasons.iter().map(|reason| object_reason_name(*reason)).collect()
    }

    #[test]
    fn an_obj_import_becomes_a_fresh_placed_document() {
        let text = "o lid\nv 0 0 0\nv 10 0 0\nv 10 10 0\nv 0 10 0\nvt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\nusemtl brass\nf 1/1 2/2 3/3 4/4\n";
        let imported = import_asset(AssetFormat::Obj, text.as_bytes()).expect("an obj imports");
        assert_eq!(imported.report.definitions, 1);
        assert_eq!(imported.report.objects, 1);
        assert_eq!(imported.report.uv_corners, 4);
        let summary = summary_typed(&imported.document).expect("summary");
        assert_eq!(summary.revision, 1, "an import starts a new project");
        assert_eq!(summary.counts.definitions, 1);
        assert_eq!(summary.counts.objects, 1);
        assert_eq!(summary.materials[1].name, "brass");
        assert_eq!(summary.previews[0].uv_corners, 4);
        let error = AssetFormat::parse("dae").expect_err("an unknown format is refused");
        assert!(error.message.contains("dae"), "{}", error.message);
    }

    #[test]
    fn a_skeleton_arrives_through_the_protocol_and_bounds_the_weights() {
        let document = boxed();
        let placed = run(&document, &[Command::Place { name: "crate".into(), definition: 0, transform: Trs::default() }]).document;
        let bound =
            run(&placed, &[Command::SkeletonSet { joints: vec![joint_record("root", None, [0.0, 0.0, 0.0], [0.0, 50.0, 0.0])] }]);
        let CommandResult::SkeletonSet(result) = &bound.results[0]
        else {
            panic!("skeleton-set result");
        };
        assert_eq!(result.joints, 1);
        assert_eq!(result.records[0].name, "root", "the records come back");
        assert_eq!(summary_typed(&bound.document).expect("summary").counts.joints, 1);
        // A binding that names a joint outside the skeleton is refused.
        let vertices = vertices_typed(&bound.document, 0).expect("vertices");
        let bad: Vec<WeightedVertex> = vertices
            .vertices
            .iter()
            .map(|vertex| WeightedVertex { vertex: VertexId(vertex.id), influences: vec![media_mesh::Influence { joint: 3, weight: 1.0 }] })
            .collect();
        let error = apply_commands(&bound.document, &[Command::SetWeights { definition: 0, weights: bad }], None)
            .expect_err("joint three does not exist");
        assert!(error.message.contains("joint 3 of 1"), "{}", error.message);
        // The skeleton cannot be dropped while a binding still names it.
        let weights = uniform_weights(&bound.document, 0, 0);
        let rigged = run(&bound.document, &[Command::SetWeights { definition: 0, weights }]).document;
        let error = apply_commands(&rigged, &[Command::SkeletonClear], None).expect_err("the weights still need names");
        assert!(error.message.contains("still carries weights"), "{}", error.message);
        let cleared = run(&rigged, &[Command::ClearWeights { definition: 0 }, Command::SkeletonClear]).document;
        assert_eq!(summary_typed(&cleared).expect("summary").counts.joints, 0);
    }

    #[test]
    fn a_texture_arrives_through_the_protocol_and_reaches_the_glb() {
        let document = boxed();
        let placed = run(
            &document,
            &[
                Command::Place { name: "crate".into(), definition: 0, transform: Trs::default() },
                Command::Unwrap { definition: 0, padding: None, resolution: Some(64) },
            ],
        )
        .document;
        let png = media_mesh::base64::encode(&[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', 5, 6]);
        let textured = run(&placed, &[Command::TextureAdd { name: "checker".into(), media_type: None, data: png }]);
        let CommandResult::TextureAdd(result) = &textured.results[0]
        else {
            panic!("texture-add result");
        };
        assert_eq!(result.texture, 0);
        assert_eq!(result.bytes, 10, "the decoded length is reported");
        let assigned = run(
            &textured.document,
            &[Command::TextureAssign { slot: 0, texture: Some(0), usage: TextureUsage::Base }],
        )
        .document;
        assert_eq!(summary_typed(&assigned).expect("summary").counts.textures, 1);
        // A payload that is not base64 is refused before it can become a texture.
        let error =
            apply_commands(&placed, &[Command::TextureAdd { name: "bad".into(), media_type: None, data: "not base64!".into() }], None)
                .expect_err("not base64");
        assert!(error.message.contains("base64"), "{}", error.message);
        // The bytes reach the file as one glTF image.
        let exported = export_glb_typed(&assigned, &GlbOptions::default()).expect("a glb");
        let header = glb_header(&exported.glb);
        assert_eq!(header["images"].as_array().map(Vec::len), Some(1));
        assert_eq!(header["images"][0]["mimeType"], "image/png");
        assert_eq!(header["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["index"], json!(0));
    }

    #[test]
    fn a_map_is_assigned_by_usage_and_written_where_gltf_keeps_it() {
        let document = boxed();
        let placed = run(
            &document,
            &[
                Command::Place { name: "crate".into(), definition: 0, transform: Trs::default() },
                Command::Unwrap { definition: 0, padding: None, resolution: Some(64) },
            ],
        )
        .document;
        let png = |tag: u8| media_mesh::base64::encode(&[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', tag]);
        let textured = run(
            &placed,
            &[
                Command::TextureAdd { name: "clay".into(), media_type: None, data: png(1) },
                Command::TextureAdd { name: "grain".into(), media_type: None, data: png(2) },
            ],
        )
        .document;
        let mapped = run(
            &textured,
            &[
                Command::TextureAssign { slot: 0, texture: Some(0), usage: TextureUsage::Base },
                Command::TextureAssign { slot: 0, texture: Some(1), usage: TextureUsage::Normal },
            ],
        );
        let CommandResult::TextureAssign(first) = &mapped.results[0]
        else {
            panic!("texture-assign result");
        };
        assert_eq!(first.usage, TextureUsage::Base, "an omitted usage means base colour");
        let CommandResult::TextureAssign(second) = &mapped.results[1]
        else {
            panic!("texture-assign result");
        };
        assert_eq!(second.usage, TextureUsage::Normal);
        let summary = summary_typed(&mapped.document).expect("summary");
        assert_eq!(summary.materials[0].texture, Some(0));
        assert_eq!(summary.materials[0].normal_texture, Some(1));
        // The normal map goes to the material root, the base map stays in `pbrMetallicRoughness`.
        let exported = export_glb_typed(&mapped.document, &GlbOptions::default()).expect("a glb");
        let header = glb_header(&exported.glb);
        assert_eq!(header["materials"][0]["normalTexture"]["index"], json!(1));
        assert_eq!(header["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["index"], json!(0));
        let error =
            apply_commands(&mapped.document, &[Command::TextureAssign { slot: 0, texture: Some(9), usage: TextureUsage::MetallicRoughness }], None)
                .expect_err("no such texture");
        assert!(error.message.contains("texture 9 does not exist"), "{}", error.message);
    }

    #[test]
    fn a_batch_edits_the_document_and_reports_what_it_created() {
        let empty = new_document().expect("new");
        let applied = run(
            &empty,
            &[
                Command::AddBoxy { name: "crate".into(), size: [100.0, 100.0, 100.0] },
                Command::Place { name: "crate-a".into(), definition: 0, transform: Trs::default() },
                Command::Place {
                    name: "crate-b".into(),
                    definition: 0,
                    transform: Trs { translation: [300.0, 0.0, 0.0], ..Trs::default() },
                },
                Command::ShowObject { object: 1, visible: false },
            ],
        );
        let CommandResult::AddBoxy(boxy) = &applied.results[0]
        else {
            panic!("boxy result");
        };
        assert_eq!(boxy.preview.faces, 6);
        let CommandResult::Place(first) = &applied.results[1]
        else {
            panic!("place result");
        };
        assert_eq!(first.object, 0);
        let CommandResult::Place(second) = &applied.results[2]
        else {
            panic!("place result");
        };
        assert_eq!(second.world_bounds.expect("bounds").min[0], 250.0);
        let document: Value = serde_json::from_str(&applied.document).expect("json");
        assert_eq!(document["schema"].as_str(), Some(DOCUMENT_SCHEMA));
        assert_eq!(document["objects"][1]["visible"].as_bool(), Some(false));
    }

    #[test]
    fn a_failing_command_leaves_the_callers_document_untouched() {
        let document = boxed();
        let before = document.clone();
        let failed = apply_commands(
            &document,
            &[Command::Extrude { definition: 0, point: [0.0, 500.0, 0.0], distance: 10.0, tolerance: None }],
            None,
        );
        assert!(failed.is_err(), "a point off the mesh is refused: {failed:?}");
        assert_eq!(document, before);
    }

    #[test]
    fn conflicting_arguments_are_refused_and_leave_the_document_untouched() {
        let document = boxed();
        let error = apply_commands(
            &document,
            &[Command::AssignMaterial {
                definition: 0,
                point: Some([0.0, 50.0, 0.0]),
                by: Some(FaceSelection::Ids { ids: vec![4] }),
                slot: 1,
                tolerance: None,
            }],
            None,
        )
        .expect_err("point and by are exclusive");
        assert!(error.message.contains("not both"), "{}", error.message);
    }

    #[test]
    fn a_result_may_be_fed_back_as_the_document() {
        let document = boxed();
        let applied = run(&document, &[Command::AddMaterial { name: "brass".into(), color: "#cc9933".into() }]);
        assert_eq!(summary_typed(&applied.document).expect("summary").counts.materials, 2);
        assert_eq!(applied.revision, 2, "the batch moved the revision");
        let envelope = json!({
            "document": serde_json::from_str::<Value>(&applied.document).expect("document"),
            "revision": applied.revision,
        });
        assert_eq!(summary_typed(&envelope.to_string()).expect("an envelope carries a document").revision, 2);
    }

    #[test]
    fn a_material_slot_can_be_recoloured_in_place() {
        let document = boxed();
        let added = run(&document, &[Command::AddMaterial { name: "brass".into(), color: "#cc9933".into() }]);
        let slot = match &added.results[0] {
            CommandResult::AddMaterial(result) => result.slot,
            other => panic!("unexpected result {other:?}"),
        };
        let updated = run(&added.document, &[Command::MaterialUpdate { slot, color: "#336699".into() }]);
        match &updated.results[0] {
            CommandResult::MaterialUpdate(result) => {
                assert_eq!(result.slot, slot);
                assert_eq!(result.name, "brass");
                assert_eq!(result.color, "#336699");
            }
            other => panic!("unexpected result {other:?}"),
        }
        let summary = summary_typed(&updated.document).expect("summary");
        assert_eq!(summary.counts.materials, 2, "updating keeps the existing slot");
        assert!(summary.materials.iter().any(|material| material.name == "brass" && material.color == "#336699"));
        let refused = apply_commands(&updated.document, &[Command::MaterialUpdate { slot: 9, color: "#112233".into() }], None);
        assert!(refused.is_err(), "an unknown slot is refused");
    }

    #[test]
    fn an_edit_based_on_an_old_revision_is_refused() {
        let document = boxed();
        let revision = summary_typed(&document).expect("summary").revision;
        assert_eq!(revision, 1, "the box batch already moved the revision");
        let error = apply_commands(
            &document,
            &[Command::AddMaterial { name: "brass".into(), color: "#cc9933".into() }],
            Some(0),
        )
        .expect_err("an edit based on revision 0 is stale");
        assert_eq!(error.code(), "stale_revision");
        assert!(error.message.contains("revision 1"), "{}", error.message);
        let accepted = apply_commands(
            &document,
            &[Command::AddMaterial { name: "brass".into(), color: "#cc9933".into() }],
            Some(1),
        );
        assert!(accepted.is_ok(), "an edit based on the current revision is accepted: {accepted:?}");
    }

    #[test]
    fn an_edit_reports_direct_writes_affected_placements_and_diff_agrees() {
        let document = boxed();
        let placed = run(
            &document,
            &[
                Command::Place { name: "crate-a".into(), definition: 0, transform: Trs::default() },
                Command::Place {
                    name: "crate-b".into(),
                    definition: 0,
                    transform: Trs { translation: [300.0, 0.0, 0.0], ..Trs::default() },
                },
            ],
        );
        assert_eq!(placed.changes.affected, vec![0, 1]);
        assert_eq!(object_reasons(&placed.changes.objects[0]), vec!["added"]);
        let moved = apply_commands(
            &placed.document,
            &[Command::TransformObject {
                object: 0,
                transform: Trs { translation: [0.0, 0.0, 150.0], ..Trs::default() },
            }],
            Some(2),
        )
        .expect("move");
        assert!(moved.changes.definitions.is_empty());
        assert_eq!(object_reasons(&moved.changes.objects[0]), vec!["transform"]);
        assert_eq!(moved.changes.affected, vec![0]);
        let bevelled = apply_commands(
            &moved.document,
            &[Command::ModifierAdd {
                definition: 0,
                modifier: media_mesh::Modifier::Bevel { edges: vec![[3, 7], [7, 6], [6, 2], [2, 3]], width: 4.0, segments: 1 },
            }],
            Some(3),
        )
        .expect("bevel");
        assert_eq!(definition_reasons(&bevelled.changes.definitions[0]), vec!["modifiers"]);
        assert_eq!(bevelled.changes.affected, vec![0, 1]);
        assert!(bevelled.changes.objects.is_empty());
        assert_eq!(diff_typed(&moved.document, &bevelled.document).expect("diff"), bevelled.changes);
    }

    #[test]
    fn a_transform_reads_as_translation_pivot_rotation_scale() {
        // Turn 90 degrees about +X around the pivot, then move 10 mm up.
        let trs = Trs {
            translation: [0.0, 10.0, 0.0],
            rotation: [0.707_106_77, 0.0, 0.0, 0.707_106_77],
            scale: [1.0, 1.0, 1.0],
            pivot: [0.0, 0.0, 50.0],
        };
        let world = trs.affine().expect("affine").apply_point([0.0, 0.0, 0.0]);
        // The pivot keeps (0, 0, 50) still, so the origin, 50 mm below it on -Z,
        // swings to 50 mm above it on +Y, and the translation adds another 10.
        assert!((world[1] - 60.0).abs() < 1e-3, "{world:?}");
        assert!((world[2] - 50.0).abs() < 1e-3, "{world:?}");
    }

    #[test]
    fn a_mirroring_scale_is_refused_rather_than_flipping_winding() {
        let trs = Trs { scale: [-1.0, 1.0, 1.0], ..Trs::default() };
        let error = trs.affine().expect_err("negative scale");
        assert!(error.message.contains("mirroring"), "{}", error.message);
    }

    #[test]
    fn a_loft_arrives_closed_and_a_bridge_refuses_uneven_rings() {
        let empty = new_document().expect("new");
        let loft = Command::Loft {
            name: "trunk".into(),
            sections: vec![
                vec![[-10.0, 0.0, -10.0], [-10.0, 0.0, 10.0], [10.0, 0.0, 10.0], [10.0, 0.0, -10.0]],
                vec![[-12.0, 50.0, -12.0], [-12.0, 50.0, 12.0], [12.0, 50.0, 12.0], [12.0, 50.0, -12.0]],
                vec![[-8.0, 100.0, -8.0], [-8.0, 100.0, 8.0], [8.0, 100.0, 8.0], [8.0, 100.0, -8.0]],
            ],
            closed_profile: true,
            cap_ends: true,
        };
        let applied = run(&empty, &[loft]);
        let CommandResult::Loft(result) = &applied.results[0]
        else {
            panic!("loft result");
        };
        assert_eq!(result.preview.faces, 10, "eight bands and two caps");
        let report = diagnose_typed(&applied.document, &DiagnoseOptions::default()).expect("diagnose");
        assert!(report.closed, "a capped loft is a closed body");
        let error =
            apply_commands(&applied.document, &[Command::Bridge { definition: 0, a: vec![0, 1, 2, 3], b: vec![4, 5, 6] }], None)
                .expect_err("uneven rings");
        assert!(error.message.contains("same length"), "{}", error.message);
        let sweep = Command::Sweep {
            name: "horn".into(),
            path: vec![[0.0, 0.0, 0.0], [0.0, 40.0, 0.0], [0.0, 80.0, 0.0]],
            profile: vec![[-5.0, -5.0], [-5.0, 5.0], [5.0, 5.0], [5.0, -5.0]],
            up: [0.0, 0.0, 1.0],
            scales: vec![1.0, 0.5, 0.2],
            twist: Vec::new(),
            cap_ends: true,
        };
        let swept = run(&applied.document, &[sweep]);
        let CommandResult::Sweep(result) = &swept.results[0]
        else {
            panic!("sweep result");
        };
        assert_eq!(result.preview.name, "horn");
        assert_eq!(result.preview.faces, 10, "two bands of four and two caps");
    }

    #[test]
    fn a_plane_unwraps_through_the_protocol_and_exports_texture_coordinates() {
        let empty = new_document().expect("new");
        let plane = Command::AddMesh {
            name: "plane".into(),
            positions: vec![
                [0.0, 0.0, 0.0],
                [10.0, 0.0, 0.0],
                [20.0, 0.0, 0.0],
                [20.0, 10.0, 0.0],
                [10.0, 10.0, 0.0],
                [0.0, 10.0, 0.0],
            ],
            faces: vec![vec![0, 1, 4, 5], vec![1, 2, 3, 4]],
        };
        let applied = run(&empty, &[plane]);
        let seamed = run(&applied.document, &[Command::MarkSeams { definition: 0, edges: Some(vec![[1, 4]]), edges_of: None }]);
        let unwrapped = run(
            &seamed.document,
            &[Command::Unwrap { definition: 0, padding: Some(2.0), resolution: Some(64) }],
        );
        let CommandResult::Unwrap(report) = &unwrapped.results[0]
        else {
            panic!("unwrap result");
        };
        assert_eq!(report.islands, 2, "the seam splits the plane in two");
        assert!(report.missing.is_empty());
        assert_eq!(report.overlap_cells, 0);
        assert_eq!(report.preview.uv_corners, 8, "two quads with four corners each");
        let obj =
            export_obj_typed(&unwrapped.document, &ExportObjRequest { definition: Some(0), ..ExportObjRequest::default() }).expect("an obj");
        assert_eq!(obj.lines().filter(|line| line.starts_with("vt ")).count(), 8, "each island keeps its own corners");
        assert!(
            obj.lines().filter(|line| line.starts_with("f ")).all(|line| line.split_whitespace().skip(1).all(|token| token.contains('/'))),
            "every face corner references a texture index"
        );
    }

    #[test]
    fn a_bad_uv_sample_leaves_the_definition_untouched() {
        let empty = new_document().expect("new");
        let applied = run(&empty, &[Command::AddBoxy { name: "crate".into(), size: [10.0, 10.0, 10.0] }]);
        let error = apply_commands(
            &applied.document,
            &[Command::SetUvs {
                definition: 0,
                samples: vec![
                    crate::command::UvSample { face: 0, corner: 1, uv: [0.5, 0.5] },
                    crate::command::UvSample { face: 9, corner: 0, uv: [0.0, 0.0] },
                ],
            }],
            None,
        )
        .expect_err("the second sample names no face");
        assert!(error.message.contains("no face"), "{}", error.message);
        assert_eq!(summary_typed(&applied.document).expect("summary").previews[0].uv_corners, 0, "the refused batch wrote nothing");
    }

    #[test]
    fn a_modifier_stack_arrives_through_the_protocol_and_the_export_follows_it() {
        let empty = new_document().expect("new");
        let boxed = run(&empty, &[Command::AddBoxy { name: "crate".into(), size: [10.0, 10.0, 10.0] }]).document;
        let added = run(&boxed, &[Command::ModifierAdd { definition: 0, modifier: media_mesh::Modifier::Subdivide { levels: 1 } }]);
        let CommandResult::ModifierAdd(result) = &added.results[0]
        else {
            panic!("modifier-add result");
        };
        assert_eq!(result.index, 0);
        assert_eq!(result.modifiers, 1);
        assert_eq!(result.preview.faces, 6, "the cage keeps six faces");
        assert_eq!(result.preview.evaluated_faces, 24);
        assert!(result.preview.stack_ok);
        let evaluated = export_obj_typed(&added.document, &ExportObjRequest { definition: Some(0), ..ExportObjRequest::default() })
            .expect("an evaluated obj");
        assert_eq!(evaluated.lines().filter(|line| line.starts_with("f ")).count(), 24, "the export is the evaluated mesh");
        let control = export_obj_typed(
            &added.document,
            &ExportObjRequest { definition: Some(0), stage: Some("control".to_owned()), ..ExportObjRequest::default() },
        )
        .expect("a cage obj");
        assert_eq!(control.lines().filter(|line| line.starts_with("f ")).count(), 6);
        let report = diagnose_typed(&added.document, &DiagnoseOptions::default()).expect("diagnose");
        assert_eq!(report.meshes[0].stage, "evaluated");
        assert!(report.meshes[0].closed);
        let baked = run(&added.document, &[Command::ModifierApply { definition: 0, index: 0 }]);
        let CommandResult::ModifierApply(apply_result) = &baked.results[0]
        else {
            panic!("modifier-apply result");
        };
        assert_eq!(apply_result.modifiers, 0);
        assert_eq!(apply_result.preview.faces, 24, "the cage is now the evaluated mesh");
        let removed = run(&added.document, &[Command::ModifierRemove { definition: 0, index: 0 }]);
        let CommandResult::ModifierRemove(remove_result) = &removed.results[0]
        else {
            panic!("modifier-remove result");
        };
        assert_eq!(remove_result.removed, "subdivide");
    }

    #[test]
    fn a_modifier_that_cannot_evaluate_is_refused_whole() {
        let empty = new_document().expect("new");
        let boxed = run(&empty, &[Command::AddBoxy { name: "crate".into(), size: [10.0, 10.0, 10.0] }]).document;
        let error = apply_commands(
            &boxed,
            &[Command::ModifierAdd { definition: 0, modifier: media_mesh::Modifier::Subdivide { levels: 4 } }],
            None,
        )
        .expect_err("four levels is too many");
        assert!(error.message.contains("levels"), "{}", error.message);
        assert_eq!(summary_typed(&boxed).expect("summary").previews[0].modifiers, 0, "the refused layer was not kept");
    }

    #[test]
    fn the_scene_exports_as_one_binary_gltf() {
        let empty = new_document().expect("new");
        let applied = run(
            &empty,
            &[
                Command::AddBoxy { name: "crate".into(), size: [1000.0, 1000.0, 1000.0] },
                Command::Place { name: "crate-a".into(), definition: 0, transform: Trs::default() },
                Command::Place {
                    name: "crate-b".into(),
                    definition: 0,
                    transform: Trs { translation: [1000.0, 0.0, 0.0], ..Trs::default() },
                },
            ],
        );
        let exported = export_glb_typed(&applied.document, &GlbOptions::default()).expect("a glb");
        assert!(exported.glb.len() > 100, "{} bytes", exported.glb.len());
        assert_eq!(&exported.glb[0..4], b"glTF", "the file starts with the GLB magic");
        let error = export_glb_typed(&new_document().expect("new"), &GlbOptions::default()).expect_err("an empty scene is refused");
        assert!(error.message.contains("no visible placement"), "{}", error.message);
    }

    #[test]
    fn a_clip_moves_a_joint_and_a_shape_key_through_the_export() {
        let document = boxed();
        let placed = run(&document, &[Command::Place { name: "crate".into(), definition: 0, transform: Trs::default() }]).document;
        let weights = uniform_weights(&placed, 0, 0);
        let shaped = run(
            &placed,
            &[
                Command::SkeletonSet { joints: vec![joint_record("root", None, [0.0, -50.0, 0.0], [0.0, 50.0, 0.0])] },
                Command::SetWeights { definition: 0, weights },
                Command::MorphAdd {
                    definition: 0,
                    morph: media_mesh::Morph {
                        name: "puff".into(),
                        weight: 0.25,
                        offsets: vec![
                            media_mesh::VertexOffset { vertex: VertexId(0), offset: [0.0, 100.0, 0.0] },
                            media_mesh::VertexOffset { vertex: VertexId(1), offset: [0.0, 100.0, 0.0] },
                        ],
                    },
                },
            ],
        )
        .document;
        let clip = ClipDeclaration {
            name: "nod".into(),
            length: 4,
            loop_mode: LoopMode::Once,
            window: None,
            tracks: Vec::new(),
            translations: vec![TranslationTrack {
                joint: "root".into(),
                keys: vec![
                    TranslationKey { at: 0, offset: [0.0, 0.0, 0.0], ease: Default::default(), curve: None },
                    TranslationKey { at: 4, offset: [0.0, 250.0, 0.0], ease: Default::default(), curve: None },
                ],
            }],
            objects: Vec::new(),
            morphs: vec![MorphTrack {
                definition: 0,
                morph: "puff".into(),
                keys: vec![
                    WeightKey { at: 0, weight: 0.0, ease: Default::default(), curve: None },
                    WeightKey { at: 4, weight: 1.0, ease: Default::default(), curve: None },
                ],
            }],
        };
        let options = GlbOptions { generator: None, fps: 24.0, animations: vec![clip.clone()], clips: Vec::new() };
        let exported = export_glb_typed(&shaped, &options).expect("a glb");
        let bytes = exported.glb;
        let header = glb_header(&bytes);
        let animation = &header["animations"][0];
        let paths: Vec<&str> = animation["channels"]
            .as_array()
            .expect("channels")
            .iter()
            .map(|channel| channel["target"]["path"].as_str().expect("a path"))
            .collect();
        assert_eq!(paths, vec!["translation", "weights"], "one channel per keyed property");
        // Read the sampler outputs straight out of the binary chunk.
        let json_len = u32::from_le_bytes(bytes[12..16].try_into().expect("length")) as usize;
        let bin_start = 20 + json_len + 8;
        let floats = |sampler: &Value, components: usize| -> Vec<f32> {
            let accessor = &header["accessors"][sampler["output"].as_u64().expect("an output") as usize];
            let view = &header["bufferViews"][accessor["bufferView"].as_u64().expect("a view") as usize];
            let start = bin_start + view["byteOffset"].as_u64().expect("an offset") as usize;
            let count = accessor["count"].as_u64().expect("a count") as usize;
            (0..count * components)
                .map(|index| f32::from_le_bytes(bytes[start + index * 4..start + index * 4 + 4].try_into().expect("four bytes")))
                .collect()
        };
        let translation = floats(&animation["samplers"][0], 3);
        let rest = -0.05f32;
        assert!((translation[1] - rest).abs() < 1e-6, "frame zero keeps the rest translation: {translation:?}");
        assert!((translation[2 * 3 + 1] - (rest + 0.125)).abs() < 1e-6, "half the lift at frame two: {translation:?}");
        assert!((translation[4 * 3 + 1] - (rest + 0.25)).abs() < 1e-6, "250 mm up is a quarter of a metre: {translation:?}");
        let weights = floats(&animation["samplers"][1], 1);
        assert!((weights[0]).abs() < 1e-6 && (weights[4] - 1.0).abs() < 1e-6, "the key closes and opens: {weights:?}");
        // A typo is refused rather than written as a channel that names nothing.
        let mut typo = clip;
        typo.morphs[0].morph = "shut".into();
        let error = export_glb_typed(&shaped, &GlbOptions { animations: vec![typo], ..GlbOptions::default() })
            .expect_err("no such morph");
        assert!(error.message.contains("unknown morph"), "{}", error.message);
    }

    #[test]
    fn a_clip_is_stored_in_the_document_and_exported_by_name() {
        let document = boxed();
        let placed = run(&document, &[Command::Place { name: "crate".into(), definition: 0, transform: Trs::default() }]).document;
        let weights = uniform_weights(&placed, 0, 0);
        let clip = ClipDeclaration {
            name: "nod".into(),
            length: 4,
            loop_mode: LoopMode::Once,
            window: Some(crate::clip::TimeWindow::once(12, 4)),
            tracks: Vec::new(),
            translations: vec![TranslationTrack {
                joint: "root".into(),
                keys: vec![
                    TranslationKey { at: 0, offset: [0.0, 0.0, 0.0], ease: Default::default(), curve: None },
                    TranslationKey { at: 4, offset: [0.0, 100.0, 0.0], ease: Default::default(), curve: None },
                ],
            }],
            objects: vec![ObjectTrack {
                object: "prop".into(),
                keys: vec![
                    ObjectKey { at: 0, offset: [0.0, 0.0, 0.0], ease: Default::default(), curve: None },
                    ObjectKey { at: 4, offset: [0.0, 25.0, 0.0], ease: Default::default(), curve: None },
                ],
            }],
            morphs: vec![MorphTrack {
                definition: 0,
                morph: "puff".into(),
                keys: vec![
                    WeightKey { at: 0, weight: 0.0, ease: Default::default(), curve: None },
                    WeightKey { at: 4, weight: 1.0, ease: Default::default(), curve: None },
                ],
            }],
        };
        let stored = run(
            &placed,
            &[
                Command::SkeletonSet { joints: vec![joint_record("root", None, [0.0, 0.0, 0.0], [0.0, 50.0, 0.0])] },
                Command::SetWeights { definition: 0, weights },
                Command::MorphAdd {
                    definition: 0,
                    morph: media_mesh::Morph {
                        name: "puff".into(),
                        weight: 0.0,
                        offsets: vec![media_mesh::VertexOffset { vertex: VertexId(0), offset: [0.0, 10.0, 0.0] }],
                    },
                },
                Command::AddBoxy { name: "prop".into(), size: [20.0, 20.0, 20.0] },
                Command::Place {
                    name: "prop".into(),
                    definition: 1,
                    transform: Trs { translation: [300.0, 0.0, 0.0], ..Trs::default() },
                },
                Command::ClipAdd { clip: clip.clone() },
            ],
        );
        let CommandResult::ClipAdd(added) = &stored.results[5]
        else {
            panic!("clip-add result");
        };
        assert_eq!(added.name, "nod");
        assert_eq!(added.clips, 1);
        let summary = summary_typed(&stored.document).expect("summary");
        assert_eq!(summary.counts.clips, 1);
        assert_eq!(summary.clips, vec!["nod"], "the summary names the clips");
        // The file can name the stored clip instead of restating its keys.
        let exported =
            export_glb_typed(&stored.document, &GlbOptions { clips: vec!["nod".into()], ..GlbOptions::default() }).expect("a glb");
        let header = glb_header(&exported.glb);
        let paths: Vec<&str> = header["animations"][0]["channels"]
            .as_array()
            .expect("channels")
            .iter()
            .map(|channel| channel["target"]["path"].as_str().expect("a path"))
            .collect();
        assert_eq!(paths, vec!["translation", "translation", "weights"], "a stored clip exports every channel");
        // An unknown name and a duplicate clip are refused, and removal clears it.
        let error = export_glb_typed(&stored.document, &GlbOptions { clips: vec!["swing".into()], ..GlbOptions::default() })
            .expect_err("no such clip");
        assert!(error.message.contains("no clip `swing`"), "{}", error.message);
        let error =
            apply_commands(&stored.document, &[Command::ClipAdd { clip: clip.clone() }], None).expect_err("the clip name is taken");
        assert!(error.message.contains("declared twice"), "{}", error.message);
        let removed = run(&stored.document, &[Command::ClipRemove { name: "nod".into() }]).document;
        let summary = summary_typed(&removed).expect("summary");
        assert_eq!(summary.counts.clips, 0);
        assert!(summary.clips.is_empty());
    }

    #[test]
    fn a_render_samples_a_stored_clip_through_its_window() {
        let document = boxed();
        let placed = run(&document, &[Command::Place { name: "crate".into(), definition: 0, transform: Trs::default() }]).document;
        let weights = uniform_weights(&placed, 0, 0);
        let wave = ClipDeclaration {
            name: "wave".into(),
            length: 4,
            loop_mode: LoopMode::Once,
            window: Some(crate::clip::TimeWindow::once(10, 4)),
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
                Command::SkeletonSet { joints: vec![joint_record("root", None, [0.0, 0.0, 0.0], [0.0, 50.0, 0.0])] },
                Command::SetWeights { definition: 0, weights },
                Command::ClipAdd { clip: wave },
            ],
        )
        .document;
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
        let by_clip =
            crate::review::render_typed(&stored, &request(Some(RenderClip { name: "wave".into(), frame: 12.0 }), None)).expect("a render");
        let posed = RenderPose::new(SkeletonDeclaration {
            joints: vec![joint("root", None, [0.0, 0.0, 0.0], [0.0, 50.0, 0.0])],
            rotations: vec![RotationDeclaration { joint: "root".into(), axis: [0.0, 0.0, 1.0], degrees: 45.0 }],
            translations: Vec::new(),
        });
        let by_pose = crate::review::render_typed(&stored, &request(None, Some(posed))).expect("a render");
        assert_eq!(pass_bytes(&by_clip, "clay"), pass_bytes(&by_pose, "clay"), "the clip and the pose reach the same picture");
        assert_eq!(by_clip.revision, by_pose.revision, "a render never edits the document");
        // A frame before the window, a clip that moves placements and a request
        // that asks for both a pose and a clip are all refused.
        let error = crate::review::render_typed(&stored, &request(Some(RenderClip { name: "wave".into(), frame: 9.0 }), None))
            .expect_err("before the window");
        assert!(error.message.contains("outside the window"), "{}", error.message);
        let both = RenderPose::new(SkeletonDeclaration { joints: Vec::new(), rotations: Vec::new(), translations: Vec::new() });
        let error = crate::review::render_typed(&stored, &request(Some(RenderClip { name: "wave".into(), frame: 11.0 }), Some(both)))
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
        let with_hop = run(&stored, &[Command::ClipAdd { clip: hop }]).document;
        let hopped = crate::review::render_typed(&with_hop, &request(Some(RenderClip { name: "hop".into(), frame: 1.0 }), None))
            .expect("a clip that moves a placement renders");
        let still = crate::review::render_typed(&stored, &request(None, None)).expect("rest");
        assert_ne!(pass_bytes(&hopped, "clay"), pass_bytes(&still, "clay"), "a placement channel reaches the picture");
    }

    #[test]
    fn a_pixel_pick_names_the_frontmost_placement_under_the_same_camera() {
        let empty = new_document().expect("new");
        let placed = run(
            &empty,
            &[
                Command::AddBoxy { name: "near".into(), size: [100.0, 100.0, 40.0] },
                Command::Place {
                    name: "near".into(),
                    definition: 0,
                    transform: Trs { translation: [0.0, 0.0, 60.0], ..Trs::default() },
                },
                Command::AddBoxy { name: "far".into(), size: [100.0, 100.0, 100.0] },
                Command::Place { name: "far".into(), definition: 1, transform: Trs::default() },
                Command::AddMaterial { name: "brass".into(), color: "#cc9933".into() },
                Command::AssignMaterial {
                    definition: 0,
                    point: None,
                    by: Some(FaceSelection::Bounds { min: [-60.0, -60.0, -30.0], max: [60.0, 60.0, 30.0] }),
                    slot: 1,
                    tolerance: None,
                },
            ],
        )
        .document;
        let camera = || {
            media_viewport::Camera::orthographic([0.0, 0.0, 500.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 200.0).expect("a camera")
        };
        let probe = |text: &str, x: u32, y: u32, clip: Option<(&str, f32)>| -> crate::review::PickResult {
            crate::review::pick_typed(
                text,
                &crate::review::PickRequest {
                    camera: camera(),
                    width: 64,
                    height: 64,
                    x,
                    y,
                    pose: None,
                    clip: clip.map(|(name, frame)| crate::review::RenderClip { name: name.to_owned(), frame }),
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

        let hidden = run(&placed, &[Command::ShowObject { object: 0, visible: false }]).document;
        let back = probe(&hidden, 32, 32, None).hit.expect("a hit");
        assert_eq!(back.name, "far", "hiding the near plate exposes the far one");
        assert_eq!(back.object, 1);
        assert_eq!(back.material, 0);

        let moved = run(
            &placed,
            &[Command::TransformObject {
                object: 0,
                transform: Trs { translation: [0.0, 80.0, 60.0], ..Trs::default() },
            }],
        )
        .document;
        assert_eq!(probe(&moved, 32, 32, None).hit.expect("a hit").name, "far", "the moved plate no longer covers the centre");
        assert_eq!(probe(&moved, 32, 14, None).hit.expect("a hit").name, "near", "the lifted plate is hit where it moved to");

        let error = crate::review::pick_typed(
            &placed,
            &crate::review::PickRequest { camera: camera(), width: 64, height: 64, x: 64, y: 0, pose: None, clip: None },
        )
        .expect_err("outside");
        assert!(error.message.contains("outside"), "{}", error.message);

        // Non-uniform scale widens the plate past its unscaled silhouette; a
        // pixel outside the unscaled half-width still hits it once scaled.
        let scaled = run(
            &empty,
            &[
                Command::AddBoxy { name: "plate".into(), size: [100.0, 100.0, 40.0] },
                Command::Place {
                    name: "plate".into(),
                    definition: 0,
                    transform: Trs { translation: [0.0, 0.0, 60.0], scale: [2.0, 0.5, 1.0], ..Trs::default() },
                },
                Command::AddBoxy { name: "back".into(), size: [300.0, 300.0, 10.0] },
                Command::Place {
                    name: "back".into(),
                    definition: 1,
                    transform: Trs { translation: [0.0, 0.0, -40.0], ..Trs::default() },
                },
            ],
        )
        .document;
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
        let animated = run(&placed, &[Command::ClipAdd { clip: hop }]).document;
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
        let placed = run(&document, &[Command::Place { name: "crate".into(), definition: 0, transform: Trs::default() }]).document;
        let camera = Camera::orthographic([0.0, 0.0, 5000.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 2000.0).expect("a camera");
        let result = crate::review::render_typed(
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
        let error = crate::review::render_typed(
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
        let placed = run(&document, &[Command::Place { name: "crate".into(), definition: 0, transform: Trs::default() }]).document;
        let weights = uniform_weights(&placed, 0, 0);
        let bound = run(&placed, &[Command::SetWeights { definition: 0, weights }]).document;
        let camera = Camera::orthographic([0.0, 0.0, 5000.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 2000.0).expect("a camera");
        let rest_request = RenderRequest::new(camera, 64, 64);
        let pose = RenderPose::new(SkeletonDeclaration {
            joints: vec![joint("spine", None, [0.0, 0.0, 0.0], [0.0, 100.0, 0.0])],
            rotations: vec![RotationDeclaration { joint: "spine".into(), axis: [0.0, 0.0, 1.0], degrees: 30.0 }],
            translations: Vec::new(),
        });
        let posed_request = RenderRequest { pose: Some(pose), ..rest_request.clone() };
        let rest_answer = crate::review::render_typed(&bound, &rest_request).expect("a rest render");
        let posed_answer = crate::review::render_typed(&bound, &posed_request).expect("a posed render");
        assert_ne!(pass_bytes(&rest_answer, "clay"), pass_bytes(&posed_answer, "clay"), "the pose changes the picture");
        assert_eq!(posed_answer.revision, rest_answer.revision, "a picture is never an edit");
        // A vertex outside the skeleton is refused instead of silently ignored.
        let out_of_range = bound.replace("\"joint\":0", "\"joint\":7");
        let error = crate::review::render_typed(&out_of_range, &posed_request).expect_err("joint 7 does not exist");
        assert!(error.message.contains("joint 7 of 1"), "{}", error.message);
    }

    #[test]
    fn a_rigid_batch_rotates_points_and_only_turns_directions() {
        let frame = RigidFrame {
            translation: [10.0, 20.0, 30.0],
            rotation: [0.0, 0.0, std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2],
        };
        let answer = crate::rigid::transform(&crate::rigid::TransformRequest {
            frame,
            points: vec![[1.0, 0.0, 0.0]],
            vectors: vec![[1.0, 0.0, 0.0]],
        })
        .expect("a batch");
        let point = answer.points[0];
        assert!((point[0] - 10.0).abs() < 1e-4, "{point:?}");
        assert!((point[1] - 21.0).abs() < 1e-4, "{point:?}");
        assert!((point[2] - 30.0).abs() < 1e-4, "{point:?}");
        let vector = answer.vectors[0];
        assert!(vector[0].abs() < 1e-4, "a direction ignores translation");
        assert!((vector[1] - 1.0).abs() < 1e-4);
        let zero = crate::rigid::transform(&crate::rigid::TransformRequest {
            frame: RigidFrame { translation: [0.0; 3], rotation: [0.0; 4] },
            points: vec![[0.0; 3]],
            vectors: Vec::new(),
        });
        assert!(zero.is_ok(), "a zero quaternion normalises away instead of failing");
    }

    #[test]
    fn composing_a_batch_applies_the_outer_frame_last() {
        let outer = RigidFrame {
            translation: [100.0, 0.0, 0.0],
            rotation: [0.0, 0.0, std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2],
        };
        let inner = RigidFrame { translation: [10.0, 0.0, 0.0], rotation: [0.0, 0.0, 0.0, 1.0] };
        let answer = crate::rigid::compose(&crate::rigid::ComposeRequest { outer, inners: vec![inner] }).expect("composed");
        let frame = answer.frames[0];
        assert!((frame.translation[0] - 100.0).abs() < 1e-4, "{:?}", frame.translation);
        assert!((frame.translation[1] - 10.0).abs() < 1e-4, "{:?}", frame.translation);
        assert!(
            (frame.rotation[3] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-4,
            "the outer turn survives: {:?}",
            frame.rotation
        );
    }
}
