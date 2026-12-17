//! Authoring protocol over the modelling document.
//!
//! The host owns the document as JSON text and hands it back with every call;
//! this module keeps no session state. [`apply`] decodes a batch of commands,
//! runs them against a private copy and returns the new document only when the
//! whole batch succeeded, so a rejected command can never leave a half-edited
//! model behind.
//!
//! Wire values: lengths in millimetres, rotations as `[x, y, z, w]` unit
//! quaternions, scale strictly positive, and a transform that composes as
//! `translation · pivot · rotation · scale · -pivot`.

use std::collections::{BTreeMap, BTreeSet};

use geometry::{Affine3, Mat3, Quat, Vec3};
use media_mesh::{
    Axis, DOCUMENT_SCHEMA, CornerUv, DefinitionId, Edge, FaceId, FaceSelection, Mesh, MeshDocument, Modifier, Morph, ObjectId,
    ObjOptions, UnwrapOptions, VertexId, WeightedVertex, to_obj_with,
};
use crate::clip::ClipDeclaration;
use crate::command::{Command, UvSample as CommandUvSample, VertexMove as CommandVertexMove};
use media_skeletal_animation::JointRecord;
use media_types::Error;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{Value, json};

/// Plain differences below this many millimetres count as "the same spot".
const DEFAULT_TOLERANCE: f32 = 0.01;

/// Canonical JSON text of a fresh document: one neutral material, no geometry.
pub fn new_document() -> Result<String, Error> {
    MeshDocument::new().to_json()
}

/// Decoded JSON value used by authoring command payloads and answers.
///
/// Commands and their per-command answers still carry protocol-defined JSON
/// fields; keeping the alias here lets exports accept and return them without
/// naming a serialization crate of their own.
pub type CommandValue = serde_json::Value;

/// Outcome of one accepted command batch.
#[derive(Debug, Clone)]
pub struct ApplyResult {
    /// Canonical JSON text of the document after the batch.
    pub document: String,
    /// One answer per command, in command order.
    pub results: Vec<Value>,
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

/// Decodes a batch of textual wire commands and runs them through [`apply_commands`].
///
/// This adapter keeps the persisted protocol's command spelling at the input
/// edge; core execution only sees typed [`Command`] values.
pub fn apply_typed(document: &str, commands: &[CommandValue], base: Option<u32>) -> Result<ApplyResult, Error> {
    let mut decoded = Vec::with_capacity(commands.len());
    for command in commands {
        decoded.push(decode_command(command)?);
    }
    apply_commands(document, &decoded, base)
}

/// Runs a batch of commands given as JSON text and returns the same envelope as JSON text.
///
/// This is the file/text adapter over [`apply_typed`]; exports accept decoded
/// command values and answer typed fields directly.
pub fn apply(document: &str, commands: &str, base: Option<u32>) -> Result<String, Error> {
    let commands: Vec<Value> =
        serde_json::from_str(commands).map_err(|error| Error::invalid_input(format!("commands: {error}")))?;
    let result = apply_typed(document, &commands, base)?;
    let document: Value = serde_json::from_str(&result.document).map_err(|error| Error::invalid_input(format!("document: {error}")))?;
    Ok(json!({
        "document": document,
        "results": result.results,
        "revision": result.revision,
        "changes": result.changes,
    })
    .to_string())
}

/// Reports what changed between two revisions of a document.
pub fn diff_typed(before: &str, after: &str) -> Result<media_mesh::ChangeSet, Error> {
    let earlier = decode_document(before)?;
    let later = decode_document(after)?;
    Ok(later.changes_since(&earlier))
}

/// Reports what changed between two revisions of a document.
///
/// Both texts must be readable documents. The answer is the same change set
/// `apply` attaches to a batch, so undo, redo and comparisons across a reload
/// use one definition of "what changed".
pub fn diff(before: &str, after: &str) -> Result<String, Error> {
    let changes = diff_typed(before, after)?;
    serde_json::to_string(&changes).map_err(|error| Error::invalid_input(format!("changes: {error}")))
}

/// Gives restored content a newer revision and returns the canonical text.
pub fn stamp_typed(document: &str, revision: u32) -> Result<String, Error> {
    let mut document = decode_document(document)?;
    document.stamp(revision)?;
    document.to_json()
}

/// Gives restored content a newer revision and returns the canonical text.
///
/// An undo or a redo swaps the body back but the result is a new state, so the
/// revision moves forward instead of being reused. A revision that is not
/// strictly newer is refused as `stale_revision`.
pub fn stamp(document: &str, request: &str) -> Result<String, Error> {
    let request: StampRequest = decode_request(request)?;
    stamp_typed(document, request.revision)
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
        world_bounds: bounds_of(document.evaluated_world_bounds()?),
    })
}

/// Ids, names, counts and world bounds a host panel can show without geometry.
pub fn summary(document: &str) -> Result<String, Error> {
    let result = summary_typed(document)?;
    let bounds = |bounds: Bounds| json!({ "min": bounds.min, "max": bounds.max });
    let previews: Vec<Value> = result
        .previews
        .iter()
        .map(|preview| {
            json!({
                "definition": preview.definition,
                "name": preview.name,
                "vertices": preview.vertices,
                "faces": preview.faces,
                "bounds": bounds(preview.bounds),
                "groups": preview.groups,
                "uvCorners": preview.uv_corners,
                "seams": preview.seams,
                "modifiers": preview.modifiers,
                "evaluatedFaces": preview.evaluated_faces,
                "evaluatedVertices": preview.evaluated_vertices,
                "stackOk": preview.stack_ok,
                "skinned": preview.skinned,
                "weightedVertices": preview.weighted_vertices,
                "morphs": preview.morphs,
            })
        })
        .collect();
    let materials: Vec<Value> = result
        .materials
        .iter()
        .map(|slot| {
            let mut object = json!({ "name": slot.name, "color": slot.color });
            if let Some(texture) = slot.texture {
                object["texture"] = json!(texture);
            }
            if let Some(texture) = slot.normal_texture {
                object["normalTexture"] = json!(texture);
            }
            if let Some(texture) = slot.metallic_roughness_texture {
                object["metallicRoughnessTexture"] = json!(texture);
            }
            object
        })
        .collect();
    let objects: Vec<Value> = result
        .objects
        .iter()
        .map(|object| {
            json!({
                "id": object.id,
                "name": object.name,
                "definition": object.definition,
                "visible": object.visible,
                "materialOverrides": object
                    .material_overrides
                    .iter()
                    .map(|entry| json!({ "slot": entry.slot, "material": entry.material }))
                    .collect::<Vec<_>>(),
                "worldBounds": object.world_bounds.map(bounds),
            })
        })
        .collect();
    Ok(json!({
        "schema": result.schema,
        "revision": result.revision,
        "counts": {
            "definitions": result.counts.definitions,
            "objects": result.counts.objects,
            "visibleObjects": result.counts.visible_objects,
            "vertices": result.counts.vertices,
            "faces": result.counts.faces,
            "materials": result.counts.materials,
            "textures": result.counts.textures,
            "clips": result.counts.clips,
            "joints": result.counts.joints,
        },
        "previews": previews,
        "materials": materials,
        "clips": result.clips,
        "objects": objects,
        "worldBounds": bounds(result.world_bounds),
    })
    .to_string())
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

/// Measures one definition (or every definition) instead of presuming it.
///
/// Returns boundary and non-manifold edges, degenerate and dangling faces,
/// duplicate vertices, plus surface area and signed volume per mesh. A closed
/// body is therefore a measurement, not a promise.
pub fn diagnose(document: &str, request: &str) -> Result<String, Error> {
    let request: DiagnoseRequest = decode_request(request)?;
    let options = DiagnoseOptions { definition: request.definition, tolerance: request.tolerance, stage: request.stage };
    let result = diagnose_typed(document, &options)?;
    let meshes: Vec<Value> = result
        .meshes
        .iter()
        .map(|mesh| {
            let edges = |edges: &[DiagnosedEdge]| edges.iter().map(|edge| json!({ "a": edge.a, "b": edge.b })).collect::<Vec<_>>();
            json!({
                "definition": mesh.definition,
                "name": mesh.name,
                "stage": mesh.stage,
                "modifiers": mesh.modifiers,
                "closed": mesh.closed,
                "boundaryEdges": edges(&mesh.boundary_edges),
                "nonManifoldEdges": edges(&mesh.non_manifold_edges),
                "degenerateFaces": mesh.degenerate_faces,
                "duplicateVertices": mesh.duplicate_vertices,
                "danglingFaces": mesh.dangling_faces,
                "surfaceArea": mesh.surface_area,
                "signedVolume": mesh.signed_volume,
                "bounds": { "min": mesh.bounds_min, "max": mesh.bounds_max },
            })
        })
        .collect();
    Ok(json!({ "tolerance": result.tolerance, "closed": result.closed, "meshes": meshes }).to_string())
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

/// Lists the live vertices of one definition, so a host can bind weights by id.
///
/// Positions are local millimetres; the ids are the same stable ids the commands
/// answer with, so a weight set written now keeps pointing at the same corners.
pub fn vertices(document: &str, request: &str) -> Result<String, Error> {
    let request: VerticesRequest = decode_request(request)?;
    let result = vertices_typed(document, request.definition)?;
    let vertices: Vec<Value> = result.vertices.iter().map(|vertex| json!({ "id": vertex.id, "position": vertex.position })).collect();
    Ok(json!({ "definition": result.definition, "vertices": vertices }).to_string())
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

/// Static OBJ text of one definition, or of every visible placement merged.
///
/// A merged export bakes each object transform into its copy of the definition
/// and emits one mesh, which is what a static consumer can read. Positions stay
/// in millimetres exactly as authored.
pub fn export_obj(document: &str, request: &str) -> Result<String, Error> {
    let request: ExportRequest = decode_request(request)?;
    export_obj_typed(
        document,
        &ExportObjRequest {
            definition: request.definition,
            name: request.name,
            precision: request.precision,
            stage: request.stage,
        },
    )
}

/// 按 `stage` 取控制笼或求值网格；缺省是求值网格。
fn stage_mesh(document: &MeshDocument, id: DefinitionId, stage: Option<&str>) -> Result<Mesh, Error> {
    match stage.unwrap_or("evaluated") {
        "evaluated" => document.evaluated_mesh(id)?.ok_or_else(|| Error::invalid_input(format!("no definition {}", id.0))),
        "control" => Ok(mesh_of(document, id)?.clone()),
        other => Err(Error::invalid_input(format!("stage `{other}` is neither `control` nor `evaluated`"))),
    }
}

/// Renders the document through one camera and answers the requested passes.
///
/// The answer is `{ width, height, coveredPixels, revision, images }` where
/// `images` maps a pass name to base64 PNG. Depth is millimetres along the view
/// axis, so a caller can check the picture with arithmetic instead of trusting
/// the rasteriser; only visible placements contribute. A request may carry a
/// pose: skinned cages are then deformed for the picture alone, and the document
/// is never rewritten.
pub fn render(document: &str, request: &str) -> Result<String, Error> {
    let request: RenderRequestJson = decode_request(request)?;
    let typed = crate::review::RenderRequest {
        camera: request.camera,
        width: request.width,
        height: request.height,
        pose: request.pose.map(crate::review::RenderPose::from),
        clip: request.clip.map(crate::review::RenderClip::from),
        options: request.options,
    };
    let result = crate::review::render_typed(document, &typed)?;
    let mut images = serde_json::Map::new();
    for pass in result.passes {
        images.insert(crate::review::pass_name(pass.pass).to_owned(), Value::String(base64(&pass.png)));
    }
    Ok(json!({
        "width": result.width,
        "height": result.height,
        "coveredPixels": result.covered_pixels,
        "revision": result.revision,
        "images": images,
    })
    .to_string())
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

/// Evaluates the document at one instant and answers the complete state.
///
/// A request carries either a declared pose, a stored clip with its project
/// frame, or nothing for the rest state. The answer names the revision, joint
/// world transforms and endpoints, the effective morph weights, the placement
/// transforms and every visible placement's deformed world-space vertices, so a
/// host compares joints and vertices instead of trusting a screenshot. Matrix
/// columns are column-major 4×4 arrays, the same layout glTF uses.
pub fn evaluate(document: &str, request: &str) -> Result<String, Error> {
    let request: EvaluateRequest = decode_request(request)?;
    let options = EvaluateOptions {
        pose: request.pose.map(crate::review::RenderPose::from),
        clip: request.clip.map(crate::review::RenderClip::from),
        fps: request.fps,
    };
    let result = evaluate_typed(document, &options)?;
    let joints: Vec<Value> = result
        .joints
        .iter()
        .map(|joint| {
            json!({
                "name": joint.name,
                "parent": joint.parent,
                "head": joint.head,
                "tail": joint.tail,
                "length": joint.length,
                "rotation": joint.rotation,
                "translation": joint.translation,
                "world": joint.world,
            })
        })
        .collect();
    let morphs: Vec<Value> = result
        .morphs
        .iter()
        .map(|morph| json!({ "definition": morph.definition, "morph": morph.morph, "weight": morph.weight }))
        .collect();
    let materials: Vec<Value> = result
        .materials
        .iter()
        .map(|slot| {
            let mut object = json!({ "name": slot.name, "color": slot.color });
            if let Some(texture) = slot.texture {
                object["texture"] = json!(texture);
            }
            if let Some(texture) = slot.normal_texture {
                object["normalTexture"] = json!(texture);
            }
            if let Some(texture) = slot.metallic_roughness_texture {
                object["metallicRoughnessTexture"] = json!(texture);
            }
            object
        })
        .collect();
    let objects: Vec<Value> = result
        .objects
        .iter()
        .map(|object| {
            let mut entry = serde_json::Map::new();
            entry.insert("id".to_owned(), json!(object.id));
            entry.insert("name".to_owned(), json!(object.name));
            entry.insert("sourceDefinition".to_owned(), json!(object.source_definition));
            entry.insert("visible".to_owned(), json!(object.visible));
            if let Some(definition) = object.definition {
                entry.insert("definition".to_owned(), json!(definition));
            }
            if let Some(transform) = &object.transform {
                entry.insert("transform".to_owned(), json!(transform));
            }
            if let Some(offset) = &object.offset {
                entry.insert("offset".to_owned(), json!(offset));
            }
            if let Some(vertices) = &object.vertices {
                let list: Vec<Value> = vertices.iter().map(|vertex| json!({ "id": vertex.id, "position": vertex.position })).collect();
                entry.insert("vertices".to_owned(), json!(list));
            }
            Value::Object(entry)
        })
        .collect();
    Ok(json!({
        "revision": result.revision,
        "frame": result.frame,
        "fps": result.fps,
        "timeSeconds": result.time_seconds,
        "joints": joints,
        "morphs": morphs,
        "materials": materials,
        "objects": objects,
    })
    .to_string())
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

/// Picks the frontmost surface at one pixel through the same camera and
/// evaluated view the picture used.
///
/// The request carries `{ camera, width, height, x, y, pose?, clip? }`; pixel
/// `(x, y)` is counted from the top-left, matching `docRender`. The answer is
/// `{ x, y, width, height, hit }` where `hit` is `null` on an empty pixel or
/// `{ object, name, definition, viewDefinition, material, depthMm, normal, uv }`.
/// Object ids are the document's stable placement ids, so a host can select the
/// scene-tree row without trusting display colours.
pub fn pick(document: &str, request: &str) -> Result<String, Error> {
    let request: PickRequestJson = decode_request(request)?;
    let typed = crate::review::PickRequest {
        camera: request.camera,
        width: request.width,
        height: request.height,
        x: request.x,
        y: request.y,
        pose: request.pose.map(crate::review::RenderPose::from),
        clip: request.clip.map(crate::review::RenderClip::from),
    };
    let result = crate::review::pick_typed(document, &typed)?;
    let hit = match &result.hit {
        None => Value::Null,
        Some(hit) => json!({
            "object": hit.object,
            "name": &hit.name,
            "definition": hit.definition,
            "viewDefinition": hit.view_definition,
            "visible": hit.visible,
            "material": hit.material,
            "depthMm": hit.depth_mm,
            "normal": hit.normal,
            "uv": match hit.uv { Some(uv) => json!(uv), None => Value::Null },
        }),
    };
    Ok(json!({ "x": result.x, "y": result.y, "width": result.width, "height": result.height, "hit": hit }).to_string())
}

/// One pixel pick request; frame size and coordinates match the render request.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PickRequestJson {
    camera: media_viewport::Camera,
    width: u32,
    height: u32,
    x: u32,
    y: u32,
    #[serde(default)]
    pose: Option<RenderPoseJson>,
    #[serde(default)]
    clip: Option<RenderClipJson>,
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
pub fn check(document: &str, request: &str) -> Result<String, Error> {
    let request: CheckRequest = decode_request(request)?;
    let options = CheckOptions {
        pose: request.pose.map(crate::review::RenderPose::from),
        clip: request.clip.map(crate::review::RenderClip::from),
        anchors: request.anchors,
        rest_tolerance_mm: request.rest_tolerance_mm,
    };
    let report = check_typed(document, &options)?;
    serde_json::to_string(&report).map_err(|error| Error::invalid_input(format!("check: {error}")))
}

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

/// Writes the visible scene as one binary glTF and answers `{ bytes, glb }`.
///
/// The file is self-contained: one JSON chunk, one binary chunk and positions in
/// metres. The answer carries base64 because the binding surface is JSON text.
pub fn export_glb(document: &str, request: &str) -> Result<String, Error> {
    let request: GlbRequest = decode_request(request)?;
    let options = GlbOptions {
        generator: request.generator,
        fps: request.fps,
        animations: request.animations,
        clips: request.clips,
    };
    let result = export_glb_typed(document, &options)?;
    Ok(json!({ "bytes": result.glb.len(), "glb": base64(&result.glb) }).to_string())
}

/// Encodes bytes as standard base64 so a JSON answer can carry PNG data.
///
/// The binding surface is JSON text on purpose: a host in any language can call
/// it, and a still frame is small enough that the 33% expansion does not matter.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = u32::from(chunk[0]);
        let second = chunk.get(1).copied().map_or(0, u32::from);
        let third = chunk.get(2).copied().map_or(0, u32::from);
        let packed = (first << 16) | (second << 8) | third;
        text.push(char::from(ALPHABET[(packed >> 18) as usize & 0x3f]));
        text.push(char::from(ALPHABET[(packed >> 12) as usize & 0x3f]));
        text.push(if chunk.len() > 1 { char::from(ALPHABET[(packed >> 6) as usize & 0x3f]) } else { '=' });
        text.push(if chunk.len() > 2 { char::from(ALPHABET[packed as usize & 0x3f]) } else { '=' });
    }
    text
}

/// Decodes one textual wire command into the typed [`Command`] model.
///
/// Keys are checked against [`members`] before decode, so a misspelt member is
/// an error instead of a silently defaulted value; this is the only place the
/// persisted command spelling is read.
fn decode_command(command: &Value) -> Result<Command, Error> {
    let kind = command
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::invalid_input("every command needs a string `kind`"))?;
    let allowed = members(kind).ok_or_else(|| Error::invalid_input(format!("unknown command kind `{kind}`")))?;
    let object = command.as_object().ok_or_else(|| Error::invalid_input("a command is an object"))?;
    for key in object.keys() {
        if !allowed.iter().any(|member| *member == key.as_str()) {
            return Err(Error::invalid_input(format!("`{kind}` has no `{key}` member")));
        }
    }
    Ok(match kind {
        "add-boxy" => {
            let wire: AddBoxy = decode(command)?;
            Command::AddBoxy { name: wire.name, size: wire.size }
        }
        "add-mesh" => {
            let wire: AddMesh = decode(command)?;
            Command::AddMesh { name: wire.name, positions: wire.positions, faces: wire.faces }
        }
        "loft" => {
            let wire: Loft = decode(command)?;
            Command::Loft {
                name: wire.name,
                sections: wire.sections,
                closed_profile: wire.closed_profile,
                cap_ends: wire.cap_ends,
            }
        }
        "sweep" => {
            let wire: Sweep = decode(command)?;
            Command::Sweep {
                name: wire.name,
                path: wire.path,
                profile: wire.profile,
                up: wire.up,
                scales: wire.scales,
                twist: wire.twist,
                cap_ends: wire.cap_ends,
            }
        }
        "bridge" => {
            let wire: Bridge = decode(command)?;
            Command::Bridge { definition: wire.definition, a: wire.a, b: wire.b }
        }
        "mark-seams" => {
            let wire: MarkSeams = decode(command)?;
            Command::MarkSeams { definition: wire.definition, edges: wire.edges, edges_of: wire.edges_of }
        }
        "unwrap" => {
            let wire: Unwrap = decode(command)?;
            Command::Unwrap { definition: wire.definition, padding: wire.padding, resolution: wire.resolution }
        }
        "set-uvs" => {
            let wire: SetUvs = decode(command)?;
            Command::SetUvs {
                definition: wire.definition,
                samples: wire
                    .samples
                    .into_iter()
                    .map(|sample| CommandUvSample { face: sample.face, corner: sample.corner, uv: sample.uv })
                    .collect(),
            }
        }
        "clear-uvs" => {
            let wire: ClearUvs = decode(command)?;
            Command::ClearUvs { definition: wire.definition }
        }
        "set-weights" => {
            let wire: SetWeights = decode(command)?;
            Command::SetWeights { definition: wire.definition, weights: wire.weights }
        }
        "clear-weights" => {
            let wire: ClearWeights = decode(command)?;
            Command::ClearWeights { definition: wire.definition }
        }
        "paint-weights" => {
            let wire: PaintWeights = decode(command)?;
            Command::PaintWeights {
                definition: wire.definition,
                joint: wire.joint,
                point: wire.point,
                radius: wire.radius,
                weight: wire.weight,
            }
        }
        "morph-add" => {
            let wire: MorphAdd = decode(command)?;
            Command::MorphAdd { definition: wire.definition, morph: wire.morph }
        }
        "morph-weight" => {
            let wire: MorphWeight = decode(command)?;
            Command::MorphWeight { definition: wire.definition, name: wire.name, weight: wire.weight }
        }
        "morph-remove" => {
            let wire: MorphRemove = decode(command)?;
            Command::MorphRemove { definition: wire.definition, name: wire.name }
        }
        "modifier-add" => {
            let wire: ModifierAdd = decode(command)?;
            Command::ModifierAdd { definition: wire.definition, modifier: wire.modifier }
        }
        "modifier-update" => {
            let wire: ModifierUpdate = decode(command)?;
            Command::ModifierUpdate { definition: wire.definition, index: wire.index, modifier: wire.modifier }
        }
        "modifier-remove" => {
            let wire: ModifierIndex = decode(command)?;
            Command::ModifierRemove { definition: wire.definition, index: wire.index }
        }
        "modifier-reorder" => {
            let wire: ModifierReorder = decode(command)?;
            Command::ModifierReorder { definition: wire.definition, from: wire.from, to: wire.to }
        }
        "modifier-apply" => {
            let wire: ModifierIndex = decode(command)?;
            Command::ModifierApply { definition: wire.definition, index: wire.index }
        }
        "place" => {
            let wire: Place = decode(command)?;
            Command::Place { name: wire.name, definition: wire.definition, transform: wire.transform }
        }
        "transform-object" => {
            let wire: TransformObject = decode(command)?;
            Command::TransformObject { object: wire.object, transform: wire.transform }
        }
        "show-object" => {
            let wire: ShowObject = decode(command)?;
            Command::ShowObject { object: wire.object, visible: wire.visible }
        }
        "extrude" => {
            let wire: Extrude = decode(command)?;
            Command::Extrude { definition: wire.definition, point: wire.point, distance: wire.distance, tolerance: wire.tolerance }
        }
        "inset" => {
            let wire: Inset = decode(command)?;
            Command::Inset { definition: wire.definition, point: wire.point, amount: wire.amount, tolerance: wire.tolerance }
        }
        "mirror" => {
            let wire: Mirror = decode(command)?;
            Command::Mirror { definition: wire.definition, axis: wire.axis, tolerance: wire.tolerance }
        }
        "weld" => {
            let wire: Weld = decode(command)?;
            Command::Weld { definition: wire.definition, tolerance: wire.tolerance }
        }
        "add-material" => {
            let wire: AddMaterial = decode(command)?;
            Command::AddMaterial { name: wire.name, color: wire.color }
        }
        "skeleton-set" => {
            let wire: SkeletonSet = decode(command)?;
            Command::SkeletonSet { joints: wire.joints }
        }
        "skeleton-clear" => Command::SkeletonClear,
        "texture-add" => {
            let wire: TextureAdd = decode(command)?;
            Command::TextureAdd { name: wire.name, media_type: wire.media_type, data: wire.data }
        }
        "texture-assign" => {
            let wire: TextureAssign = decode(command)?;
            Command::TextureAssign { slot: wire.slot, texture: wire.texture, usage: wire.usage.into() }
        }
        "clip-add" => {
            let wire: ClipAdd = decode(command)?;
            Command::ClipAdd { clip: wire.clip }
        }
        "clip-remove" => {
            let wire: ClipRemove = decode(command)?;
            Command::ClipRemove { name: wire.name }
        }
        "override-material" => {
            let wire: OverrideMaterial = decode(command)?;
            Command::OverrideMaterial { object: wire.object, slot: wire.slot, material: wire.material }
        }
        "assign-material" => {
            let wire: AssignMaterial = decode(command)?;
            Command::AssignMaterial {
                definition: wire.definition,
                point: wire.point,
                by: wire.by,
                slot: wire.slot,
                tolerance: wire.tolerance,
            }
        }
        "select-faces" => {
            let wire: SelectFaces = decode(command)?;
            Command::SelectFaces { definition: wire.definition, by: wire.by }
        }
        "group-faces" => {
            let wire: GroupFaces = decode(command)?;
            Command::GroupFaces { definition: wire.definition, name: wire.name, by: wire.by }
        }
        "ungroup-faces" => {
            let wire: UngroupFaces = decode(command)?;
            Command::UngroupFaces { definition: wire.definition, name: wire.name }
        }
        "world-point" => {
            let wire: WorldPoint = decode(command)?;
            Command::WorldPoint { object: wire.object, point: wire.point }
        }
        "move-vertices" => {
            let wire: MoveVertices = decode(command)?;
            Command::MoveVertices {
                definition: wire.definition,
                vertices: wire.vertices,
                delta: wire.delta,
                moves: wire
                    .moves
                    .map(|moves| moves.into_iter().map(|entry| CommandVertexMove { vertex: entry.vertex, delta: entry.delta }).collect()),
            }
        }
        "smooth-vertices" => {
            let wire: SmoothVertices = decode(command)?;
            Command::SmoothVertices {
                definition: wire.definition,
                vertices: wire.vertices,
                iterations: wire.iterations,
                strength: wire.strength,
            }
        }
        "delete-vertices" => {
            let wire: DeleteVertices = decode(command)?;
            Command::DeleteVertices { definition: wire.definition, vertices: wire.vertices }
        }
        "bevel" => {
            let wire: Bevel = decode(command)?;
            Command::Bevel {
                definition: wire.definition,
                width: wire.width,
                segments: wire.segments,
                edges: wire.edges,
                edges_of: wire.edges_of,
            }
        }
        _ => return Err(Error::invalid_input(format!("unknown command kind `{kind}`"))),
    })
}

/// One typed command of a batch, executed against a private document copy.
fn run(document: &mut MeshDocument, command: &Command) -> Result<Value, Error> {
    match command {
        Command::AddBoxy { name, size } => {
            let id = document.add_definition(name, Mesh::boxy(*size))?;
            Ok(json!({ "definition": id.0, "preview": preview(document, id)? }))
        }
        Command::AddMesh { name, positions, faces } => {
            let mesh = Mesh::from_indexed(positions, faces)?;
            let id = document.add_definition(name, mesh)?;
            Ok(json!({ "definition": id.0, "preview": preview(document, id)? }))
        }
        Command::Loft { name, sections, closed_profile, cap_ends } => {
            let mesh = Mesh::loft(sections, *closed_profile, *cap_ends)?;
            let id = document.add_definition(name, mesh)?;
            Ok(json!({ "definition": id.0, "preview": preview(document, id)? }))
        }
        Command::Sweep { name, path, profile, up, scales, twist, cap_ends } => {
            let mesh = Mesh::sweep(path, profile, *up, scales, twist, *cap_ends)?;
            let id = document.add_definition(name, mesh)?;
            Ok(json!({ "definition": id.0, "preview": preview(document, id)? }))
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
            Ok(json!({ "definition": id.0, "preview": preview(document, id)? }))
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
            Ok(json!({ "definition": id.0, "preview": preview(document, id)? }))
        }
        Command::AddEllipsoid { name, center, radii, rows, columns } => {
            let mesh = media_mesh::surface::ellipsoid(*center, *radii, rows.unwrap_or(10), columns.unwrap_or(16))?;
            let id = document.add_definition(name, mesh)?;
            Ok(json!({ "definition": id.0, "preview": preview(document, id)? }))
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
            Ok(json!({ "definition": id.0, "preview": preview(document, id)? }))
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
            Ok(json!({ "definition": id.0, "samples": samples, "preview": preview(document, id)? }))
        }
        Command::Bridge { definition, a, b } => {
            let id = DefinitionId(*definition);
            let mut mesh = document
                .definition_mesh(id)
                .ok_or_else(|| Error::invalid_input(format!("no definition {}", id.0)))?
                .clone();
            let a: Vec<VertexId> = a.iter().copied().map(VertexId).collect();
            let b: Vec<VertexId> = b.iter().copied().map(VertexId).collect();
            let faces = mesh.bridge(&a, &b)?;
            document.set_definition_mesh(id, mesh)?;
            Ok(json!({ "definition": id.0, "faces": faces.len(), "preview": preview(document, id)? }))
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
            Ok(json!({ "definition": id.0, "seams": edges.len(), "preview": preview(document, id)? }))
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
            Ok(json!({
                "definition": id.0,
                "islands": report.islands,
                "faces": report.faces,
                "missing": report.missing,
                "outside": report.outside,
                "flipped": report.flipped,
                "overlapCells": report.overlap_cells,
                "resolution": report.resolution,
                "preview": preview(document, id)?,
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
            Ok(json!({ "definition": id.0, "corners": samples.len(), "preview": preview(document, id)? }))
        }
        Command::ClearUvs { definition } => {
            let id = DefinitionId(*definition);
            let mut mesh = document
                .definition_mesh(id)
                .ok_or_else(|| Error::invalid_input(format!("no definition {}", id.0)))?
                .clone();
            mesh.clear_corner_uvs();
            document.set_definition_mesh(id, mesh)?;
            Ok(json!({ "definition": id.0, "preview": preview(document, id)? }))
        }
        Command::SetWeights { definition, weights } => {
            let id = DefinitionId(*definition);
            document.set_weights(id, weights.clone())?;
            Ok(json!({ "definition": id.0, "weighted": document.weights(id).len(), "preview": preview(document, id)? }))
        }
        Command::ClearWeights { definition } => {
            let id = DefinitionId(*definition);
            document.clear_weights(id)?;
            Ok(json!({ "definition": id.0, "weighted": 0, "preview": preview(document, id)? }))
        }
        Command::PaintWeights { definition, joint, point, radius, weight } => {
            let id = DefinitionId(*definition);
            let painted = document.paint_weights(id, *joint, *point, *radius, *weight)?;
            Ok(json!({ "definition": id.0, "painted": painted, "preview": preview(document, id)? }))
        }
        Command::MorphAdd { definition, morph } => {
            let id = DefinitionId(*definition);
            let index = document.add_morph(id, morph.clone())?;
            Ok(json!({ "definition": id.0, "index": index, "preview": preview(document, id)? }))
        }
        Command::MorphWeight { definition, name, weight } => {
            let id = DefinitionId(*definition);
            let weight = document.set_morph_weight(id, name, *weight)?;
            Ok(json!({ "definition": id.0, "weight": weight, "preview": preview(document, id)? }))
        }
        Command::MorphRemove { definition, name } => {
            let id = DefinitionId(*definition);
            let removed = document.remove_morph(id, name)?;
            Ok(json!({ "definition": id.0, "name": removed.name, "preview": preview(document, id)? }))
        }
        Command::ModifierAdd { definition, modifier } => {
            let id = DefinitionId(*definition);
            let index = document.add_modifier(id, modifier.clone())?;
            Ok(json!({
                "definition": id.0,
                "index": index,
                "modifiers": document.definition(id).map_or(0, |definition| definition.modifiers.len()),
                "preview": preview(document, id)?,
            }))
        }
        Command::ModifierRemove { definition, index } => {
            let id = DefinitionId(*definition);
            let removed = document.remove_modifier(id, *index)?;
            Ok(json!({
                "definition": id.0,
                "removed": removed.kind(),
                "modifiers": document.definition(id).map_or(0, |definition| definition.modifiers.len()),
                "preview": preview(document, id)?,
            }))
        }
        Command::ModifierUpdate { definition, index, modifier } => {
            let id = DefinitionId(*definition);
            document.update_modifier(id, *index, modifier.clone())?;
            Ok(json!({
                "definition": id.0,
                "index": *index,
                "modifiers": document.definition(id).map_or(0, |definition| definition.modifiers.len()),
                "preview": preview(document, id)?,
            }))
        }
        Command::ModifierReorder { definition, from, to } => {
            let id = DefinitionId(*definition);
            document.reorder_modifier(id, *from, *to)?;
            Ok(json!({
                "definition": id.0,
                "from": *from,
                "to": *to,
                "preview": preview(document, id)?,
            }))
        }
        Command::ModifierApply { definition, index } => {
            let id = DefinitionId(*definition);
            document.apply_modifier(id, *index)?;
            Ok(json!({
                "definition": id.0,
                "modifiers": document.definition(id).map_or(0, |definition| definition.modifiers.len()),
                "preview": preview(document, id)?,
            }))
        }
        Command::Place { name, definition, transform } => {
            let transform = transform.affine()?;
            let id = document.add_object(name, DefinitionId(*definition), transform)?;
            Ok(json!({ "object": id.0, "worldBounds": document.object_world_bounds(id) }))
        }
        Command::TransformObject { object, transform } => {
            let id = ObjectId(*object);
            document.set_object_transform(id, transform.affine()?)?;
            Ok(json!({ "object": id.0, "worldBounds": document.object_world_bounds(id) }))
        }
        Command::ShowObject { object, visible } => {
            let id = ObjectId(*object);
            document.set_object_visible(id, *visible)?;
            Ok(json!({ "object": id.0, "visible": *visible }))
        }
        Command::Extrude { definition, point, distance, tolerance } => {
            let (mesh, face) = face_of(document, *definition, *point, *tolerance)?;
            let edited = mesh.extrude_faces(&[face], *distance)?;
            let id = DefinitionId(*definition);
            document.set_definition_mesh(id, edited)?;
            Ok(json!({ "definition": id.0, "face": face.0, "preview": preview(document, id)? }))
        }
        Command::Inset { definition, point, amount, tolerance } => {
            let (mesh, face) = face_of(document, *definition, *point, *tolerance)?;
            let edited = mesh.inset_face(face, *amount)?;
            let id = DefinitionId(*definition);
            document.set_definition_mesh(id, edited)?;
            Ok(json!({ "definition": id.0, "face": face.0, "preview": preview(document, id)? }))
        }
        Command::Mirror { definition, axis, tolerance } => {
            let id = DefinitionId(*definition);
            let mesh = mesh_of(document, id)?.clone();
            let mirrored = mesh.mirror(*axis, tolerance.unwrap_or(DEFAULT_TOLERANCE))?;
            document.set_definition_mesh(id, mirrored)?;
            Ok(json!({ "definition": id.0, "preview": preview(document, id)? }))
        }
        Command::Weld { definition, tolerance } => {
            let id = DefinitionId(*definition);
            let mesh = mesh_of(document, id)?.clone();
            let welded = mesh.weld(*tolerance);
            document.set_definition_mesh(id, welded)?;
            Ok(json!({ "definition": id.0, "preview": preview(document, id)? }))
        }
        Command::AddMaterial { name, color } => {
            let slot = document.add_material(name, color)?;
            Ok(json!({ "slot": slot, "name": name, "color": color }))
        }
        Command::SkeletonSet { joints } => {
            document.set_skeleton(joints)?;
            let joints = document.skeleton().map_or(0, media_skeletal_animation::Skeleton::len);
            Ok(json!({ "joints": joints, "records": document.skeleton_records() }))
        }
        Command::SkeletonClear => {
            document.clear_skeleton()?;
            Ok(json!({ "joints": 0 }))
        }
        Command::TextureAdd { name, media_type, data } => {
            let bytes = media_mesh::base64::decode(data)
                .map_err(|error| Error::invalid_input(format!("texture `{name}`: {error}")))?;
            let media_type = media_type.clone().unwrap_or_else(|| "image/png".to_owned());
            let index = document.add_texture(name, &media_type, bytes)?;
            Ok(json!({
                "texture": index,
                "name": name,
                "bytes": document.textures().get(index as usize).map_or(0, |texture| texture.bytes.len()),
            }))
        }
        Command::TextureAssign { slot, texture, usage } => {
            document.assign_texture_usage(*slot, *texture, *usage)?;
            Ok(json!({ "slot": *slot, "texture": *texture, "usage": usage_name(*usage) }))
        }
        Command::ClipAdd { clip } => {
            let name = clip.name.clone();
            document.add_clip(clip.clone())?;
            Ok(json!({ "name": name, "clips": document.clips().len() }))
        }
        Command::ClipRemove { name } => {
            document.remove_clip(name)?;
            Ok(json!({ "removed": name, "clips": document.clips().len() }))
        }
        Command::OverrideMaterial { object, slot, material } => {
            let id = ObjectId(*object);
            let material = document.set_material_override(id, *slot, *material)?;
            Ok(json!({ "object": id.0, "slot": *slot, "material": material }))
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
            Ok(json!({ "definition": id.0, "face": ids.first(), "faces": ids, "slot": *slot }))
        }
        Command::SelectFaces { definition, by } => {
            let mesh = mesh_of(document, DefinitionId(*definition))?;
            let faces = mesh.select_faces(by)?;
            Ok(json!({ "definition": *definition, "faces": faces.iter().map(|face| face.0).collect::<Vec<_>>() }))
        }
        Command::GroupFaces { definition, name, by } => {
            let id = DefinitionId(*definition);
            let mesh = mesh_of(document, id)?;
            let faces = mesh.select_faces(by)?;
            let mut edited = mesh.clone();
            edited.set_face_group(name, &faces)?;
            document.set_definition_mesh(id, edited)?;
            Ok(json!({
                "definition": id.0,
                "name": name,
                "faces": faces.iter().map(|face| face.0).collect::<Vec<_>>(),
                "preview": preview(document, id)?,
            }))
        }
        Command::UngroupFaces { definition, name } => {
            let id = DefinitionId(*definition);
            let mesh = mesh_of(document, id)?;
            let mut edited = mesh.clone();
            let removed = edited.remove_face_group(name);
            document.set_definition_mesh(id, edited)?;
            Ok(json!({ "definition": id.0, "name": name, "removed": removed }))
        }
        Command::WorldPoint { object, point } => {
            let id = ObjectId(*object);
            let point = document
                .object_world_point(id, *point)
                .ok_or_else(|| Error::invalid_input(format!("no object {}", id.0)))?;
            Ok(json!({ "object": id.0, "point": point }))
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
            Ok(json!({ "definition": id.0, "moved": moves.len(), "preview": preview(document, id)? }))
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
            Ok(json!({ "definition": id.0, "smoothed": selected.len(), "iterations": iterations, "preview": preview(document, id)? }))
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
            Ok(json!({ "definition": id.0, "deleted": vertices.len(), "preview": preview(document, id)? }))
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
            Ok(json!({ "definition": id.0, "edges": count, "preview": preview(document, id)? }))
        }
        Command::SculptField { definition, fields } => {
            let id = DefinitionId(*definition);
            let mut mesh = mesh_of(document, id)?.clone();
            let layers = media_mesh::field::apply_fields(&mut mesh, fields)?;
            document.set_definition_mesh(id, mesh)?;
            let affected = layers.iter().map(|layer| layer.affected).sum::<usize>();
            let layers: Vec<Value> = layers
                .iter()
                .map(|layer| json!({ "affected": layer.affected, "maxDisplacement": layer.max_displacement }))
                .collect();
            Ok(json!({ "definition": id.0, "affected": affected, "layers": layers, "preview": preview(document, id)? }))
        }
        Command::MorphFieldAdd { definition, name, weight, fields } => {
            let id = DefinitionId(*definition);
            let mesh = mesh_of(document, id)?;
            let morph = media_mesh::field::morph_from_fields(mesh, name, weight.unwrap_or(0.0), fields)?;
            let offsets = morph.offsets.len();
            let index = document.add_morph(id, morph)?;
            Ok(json!({ "definition": id.0, "index": index, "offsets": offsets, "preview": preview(document, id)? }))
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
            Ok(json!({
                "definition": id.0,
                "bound": bound,
                "unbound": unbound,
                "locked": locked_count,
                "trimmed": trimmed,
                "preview": preview(document, id)?,
            }))
        }
        Command::MorphRotateAdd { definition, name, pivot, axis, degrees, weight, mask } => {
            let id = DefinitionId(*definition);
            let mesh = mesh_of(document, id)?;
            let mask = mask.clone().unwrap_or(media_mesh::FieldMask::All);
            let morph = media_mesh::field::morph_rotation(mesh, name, weight.unwrap_or(0.0), *pivot, *axis, *degrees, &mask)?;
            let offsets = morph.offsets.len();
            let index = document.add_morph(id, morph)?;
            Ok(json!({ "definition": id.0, "index": index, "offsets": offsets, "preview": preview(document, id)? }))
        }
    }
}

/// Canonical wire name of one texture map.
fn usage_name(usage: media_mesh::TextureUsage) -> &'static str {
    match usage {
        media_mesh::TextureUsage::Base => "base",
        media_mesh::TextureUsage::Normal => "normal",
        media_mesh::TextureUsage::MetallicRoughness => "metallic-roughness",
    }
}

/// Members each command accepts; `kind` is always one of them.
fn members(kind: &str) -> Option<&'static [&'static str]> {
    Some(match kind {
        "add-boxy" => &["kind", "name", "size"],
        "add-mesh" => &["kind", "name", "positions", "faces"],
        "loft" => &["kind", "name", "sections", "closedProfile", "capEnds"],
        "sweep" => &["kind", "name", "path", "profile", "up", "scales", "twist", "capEnds"],
        "bridge" => &["kind", "definition", "a", "b"],
        "mark-seams" => &["kind", "definition", "edges", "edgesOf"],
        "unwrap" => &["kind", "definition", "padding", "resolution"],
        "set-uvs" => &["kind", "definition", "samples"],
        "clear-uvs" => &["kind", "definition"],
        "set-weights" => &["kind", "definition", "weights"],
        "clear-weights" => &["kind", "definition"],
        "paint-weights" => &["kind", "definition", "joint", "point", "radius", "weight"],
        "morph-add" => &["kind", "definition", "morph"],
        "morph-weight" => &["kind", "definition", "name", "weight"],
        "morph-remove" => &["kind", "definition", "name"],
        "modifier-add" => &["kind", "definition", "modifier"],
        "modifier-update" => &["kind", "definition", "index", "modifier"],
        "modifier-remove" => &["kind", "definition", "index"],
        "modifier-reorder" => &["kind", "definition", "from", "to"],
        "modifier-apply" => &["kind", "definition", "index"],
        "place" => &["kind", "name", "definition", "transform"],
        "transform-object" => &["kind", "object", "transform"],
        "show-object" => &["kind", "object", "visible"],
        "extrude" => &["kind", "definition", "point", "distance", "tolerance"],
        "inset" => &["kind", "definition", "point", "amount", "tolerance"],
        "mirror" => &["kind", "definition", "axis", "tolerance"],
        "weld" => &["kind", "definition", "tolerance"],
        "add-material" => &["kind", "name", "color"],
        "skeleton-set" => &["kind", "joints"],
        "skeleton-clear" => &["kind"],
        "texture-add" => &["kind", "name", "mediaType", "data"],
        "texture-assign" => &["kind", "slot", "texture", "usage"],
        "clip-add" => &["kind", "clip"],
        "clip-remove" => &["kind", "name"],
        "assign-material" => &["kind", "definition", "point", "by", "slot", "tolerance"],
        "override-material" => &["kind", "object", "slot", "material"],
        "select-faces" => &["kind", "definition", "by"],
        "group-faces" => &["kind", "definition", "name", "by"],
        "ungroup-faces" => &["kind", "definition", "name"],
        "bevel" => &["kind", "definition", "width", "segments", "edges", "edgesOf"],
        "world-point" => &["kind", "object", "point"],
        "move-vertices" => &["kind", "definition", "vertices", "delta", "moves"],
        "smooth-vertices" => &["kind", "definition", "vertices", "iterations", "strength"],
        "delete-vertices" => &["kind", "definition", "vertices"],
        _ => return None,
    })
}

fn preview(document: &MeshDocument, definition: DefinitionId) -> Result<Value, Error> {
    let found = document
        .previews()
        .into_iter()
        .find(|preview| preview.definition == definition)
        .ok_or_else(|| Error::invalid_input(format!("no definition {}", definition.0)))?;
    serde_json::to_value(found).map_err(|error| Error::invalid_input(error.to_string()))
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

fn decode<T: DeserializeOwned>(command: &Value) -> Result<T, Error> {
    serde_json::from_value(command.clone()).map_err(|error| Error::invalid_input(error.to_string()))
}

fn decode_request<T: DeserializeOwned>(request: &str) -> Result<T, Error> {
    serde_json::from_str(request).map_err(|error| Error::invalid_input(format!("request: {error}")))
}

/// A rigid frame on the wire: millimetres and an `[x, y, z, w]` unit quaternion.
#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RigidFrame {
    /// Translation in millimetres; defaults to zero.
    #[serde(default)]
    pub translation: Vec3,
    /// Rotation as an `[x, y, z, w]` quaternion; defaults to the identity.
    #[serde(default = "identity_rotation")]
    pub rotation: [f32; 4],
}

fn identity_rotation() -> [f32; 4] {
    [0.0, 0.0, 0.0, 1.0]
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RigidTransformRequest {
    frame: RigidFrame,
    #[serde(default)]
    points: Vec<Vec3>,
    #[serde(default)]
    vectors: Vec<Vec3>,
}

/// Transforms a batch of points and directions by one rigid frame.
///
/// Directions ignore translation. The whole batch crosses the boundary once, so
/// a model that assembles hundreds of joints does not pay one call per point.
pub fn transform_rigid(input: &str) -> Result<String, Error> {
    let request: RigidTransformRequest =
        serde_json::from_str(input).map_err(|error| Error::invalid_input(format!("transform request: {error}")))?;
    let typed = crate::rigid::TransformRequest { frame: request.frame, points: request.points, vectors: request.vectors };
    let result = crate::rigid::transform(&typed)?;
    Ok(json!({ "points": result.points, "vectors": result.vectors }).to_string())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ComposeRigidRequest {
    outer: RigidFrame,
    #[serde(default)]
    inners: Vec<RigidFrame>,
}

/// Composes an outer rigid frame with a batch of inner frames.
///
/// The result applies the inner frame first, then the outer one: translation is
/// `outer.rotation * inner.translation + outer.translation`, and the rotation is
/// `outer.rotation * inner.rotation`.
pub fn compose_rigid(input: &str) -> Result<String, Error> {
    let request: ComposeRigidRequest =
        serde_json::from_str(input).map_err(|error| Error::invalid_input(format!("compose request: {error}")))?;
    let typed = crate::rigid::ComposeRequest { outer: request.outer, inners: request.inners };
    let result = crate::rigid::compose(&typed)?;
    let frames: Vec<Value> =
        result.frames.iter().map(|frame| json!({ "translation": frame.translation, "rotation": frame.rotation })).collect();
    Ok(json!({ "frames": frames }).to_string())
}

/// A local transform: translation, pivot, rotation and scale.
///
/// The pivot form is the one the authoring contract states:
/// `T(translation) · T(pivot) · R · S · T(−pivot)`.
#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase", default)]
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddBoxy {
    name: String,
    size: Vec3,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddMesh {
    name: String,
    /// Local positions in millimetres.
    positions: Vec<Vec3>,
    /// Face loops as indexes into `positions`.
    faces: Vec<Vec<u32>>,
}

fn capped() -> bool {
    true
}

fn up_hint() -> Vec3 {
    [0.0, 1.0, 0.0]
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Loft {
    name: String,
    /// Ordered rings, each with the same corner count and winding.
    sections: Vec<Vec<Vec3>>,
    /// A closed profile becomes a tube; an open one stays a sheet.
    #[serde(default = "capped")]
    closed_profile: bool,
    /// Caps both ends of a closed profile.
    #[serde(default = "capped")]
    cap_ends: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sweep {
    name: String,
    /// Path the profile travels along, in millimetres.
    path: Vec<Vec3>,
    /// Closed outline in profile space: x across, y up.
    profile: Vec<[f32; 2]>,
    /// Roll reference; it only has to stay off the path.
    #[serde(default = "up_hint")]
    up: Vec3,
    /// One scale per path point; empty means all one.
    #[serde(default)]
    scales: Vec<f32>,
    /// One twist per path point, in degrees; empty means all zero.
    #[serde(default)]
    twist: Vec<f32>,
    /// Caps both ends of the swept tube.
    #[serde(default = "capped")]
    cap_ends: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Bridge {
    definition: u32,
    /// First ordered ring, by vertex id.
    a: Vec<u32>,
    /// Second ordered ring, same length and facing the first.
    b: Vec<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MarkSeams {
    definition: u32,
    /// Explicit endpoint pairs.
    #[serde(default)]
    edges: Option<Vec<[u32; 2]>>,
    /// The boundary edges of a face region.
    #[serde(default)]
    edges_of: Option<FaceSelection>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Unwrap {
    definition: u32,
    /// Atlas padding in pixels at `resolution`.
    #[serde(default)]
    padding: Option<f32>,
    /// Resolution the padding and the overlap check are measured at.
    #[serde(default)]
    resolution: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetUvs {
    definition: u32,
    samples: Vec<WireUvSample>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireUvSample {
    face: u32,
    corner: u32,
    uv: [f32; 2],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClearUvs {
    definition: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetWeights {
    definition: u32,
    /// One record per live vertex; the binding has to cover all of them.
    weights: Vec<WeightedVertex>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClearWeights {
    definition: u32,
}

/// One brush stroke in the definition's own space.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PaintWeights {
    definition: u32,
    /// Joint whose weight the stroke writes.
    joint: u32,
    /// Brush centre, in local millimetres.
    point: Vec3,
    /// Reach of the stroke, in millimetres.
    radius: f32,
    /// Target weight at the centre, from 0 to 1.
    weight: f32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MorphAdd {
    definition: u32,
    /// The shape key to append.
    morph: Morph,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MorphWeight {
    definition: u32,
    name: String,
    weight: f32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MorphRemove {
    definition: u32,
    name: String,
}

/// One query: which definition to list vertices for.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct VerticesRequest {
    definition: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModifierAdd {
    definition: u32,
    /// The stack layer to append.
    modifier: Modifier,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModifierIndex {
    definition: u32,
    index: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModifierUpdate {
    definition: u32,
    index: usize,
    modifier: media_mesh::Modifier,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModifierReorder {
    definition: u32,
    from: usize,
    to: usize,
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Place {
    name: String,
    definition: u32,
    #[serde(default)]
    transform: Trs,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransformObject {
    object: u32,
    #[serde(default)]
    transform: Trs,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShowObject {
    object: u32,
    visible: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Extrude {
    definition: u32,
    point: Vec3,
    distance: f32,
    #[serde(default)]
    tolerance: Option<f32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Inset {
    definition: u32,
    point: Vec3,
    amount: f32,
    #[serde(default)]
    tolerance: Option<f32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Mirror {
    definition: u32,
    axis: Axis,
    #[serde(default)]
    tolerance: Option<f32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Weld {
    definition: u32,
    tolerance: f32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddMaterial {
    name: String,
    color: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SkeletonSet {
    /// Joint records: parents by name, in the order they are numbered.
    joints: Vec<JointRecord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TextureAdd {
    name: String,
    /// Media type; only `image/png` is written, and that is the default.
    #[serde(default)]
    media_type: Option<String>,
    /// The file bytes as standard base64.
    data: String,
}

/// Which map a `texture-assign` fills.
#[derive(Deserialize, Clone, Copy, Debug, Default)]
#[serde(rename_all = "kebab-case")]
enum TextureUsageName {
    /// Base colour, the default so an old command keeps its meaning.
    #[default]
    Base,
    /// Tangent-space normal map.
    Normal,
    /// Metallic and roughness, which glTF reads from the blue and green channels.
    MetallicRoughness,
}

impl From<TextureUsageName> for media_mesh::TextureUsage {
    fn from(name: TextureUsageName) -> Self {
        match name {
            TextureUsageName::Base => Self::Base,
            TextureUsageName::Normal => Self::Normal,
            TextureUsageName::MetallicRoughness => Self::MetallicRoughness,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TextureAssign {
    slot: u16,
    /// Texture index, or `null` to go back to the plain colour.
    #[serde(default)]
    texture: Option<u16>,
    /// Which map to fill: base colour when omitted.
    #[serde(default)]
    usage: TextureUsageName,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClipAdd {
    /// The clip as the document stores it.
    clip: ClipDeclaration,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClipRemove {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssignMaterial {
    definition: u32,
    /// A local point inside the face to assign, or a face selection.
    #[serde(default)]
    point: Option<Vec3>,
    #[serde(default)]
    by: Option<FaceSelection>,
    slot: u16,
    #[serde(default)]
    tolerance: Option<f32>,
}

/// One per-placement material override; `material: null` clears it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OverrideMaterial {
    object: u32,
    slot: u16,
    #[serde(default)]
    material: Option<u16>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SelectFaces {
    definition: u32,
    /// Face ids, a named group, or a local-space box.
    by: FaceSelection,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroupFaces {
    definition: u32,
    name: String,
    /// The region to store under `name`.
    by: FaceSelection,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UngroupFaces {
    definition: u32,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Bevel {
    definition: u32,
    width: f32,
    #[serde(default = "one_segment")]
    segments: u32,
    /// Explicit endpoint pairs, in author order.
    #[serde(default)]
    edges: Option<Vec<[u32; 2]>>,
    /// The boundary edges of a face region, so a rim needs no id list.
    #[serde(default)]
    edges_of: Option<FaceSelection>,
}

fn one_segment() -> u32 {
    1
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorldPoint {
    object: u32,
    /// Point in the object's own local space, in millimetres.
    point: Vec3,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireVertexMove {
    vertex: u32,
    delta: Vec3,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MoveVertices {
    definition: u32,
    /// Live vertex ids; every one moves by `delta`, or by its own entry in `moves`.
    #[serde(default)]
    vertices: Vec<u32>,
    #[serde(default)]
    delta: Option<Vec3>,
    #[serde(default)]
    moves: Option<Vec<WireVertexMove>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SmoothVertices {
    definition: u32,
    vertices: Vec<u32>,
    #[serde(default)]
    iterations: Option<u32>,
    #[serde(default)]
    strength: Option<f32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeleteVertices {
    definition: u32,
    /// Live vertex ids to remove together with the faces that use them.
    vertices: Vec<u32>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct DiagnoseRequest {
    definition: Option<u32>,
    tolerance: Option<f32>,
    /// `evaluated` (the default) or `control`.
    stage: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct StampRequest {
    /// Revision the restored content claims.
    revision: u32,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct ExportRequest {
    definition: Option<u32>,
    name: Option<String>,
    precision: Option<usize>,
    /// `evaluated` (the default) or `control`.
    stage: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct GlbRequest {
    /// Optional generator string stored in the glTF asset.
    generator: Option<String>,
    /// Frames per second used to turn key frames into glTF seconds.
    #[serde(default = "default_fps")]
    fps: f32,
    /// Clips to bake into the file; each one needs the document skeleton.
    #[serde(default)]
    animations: Vec<ClipDeclaration>,
    /// Names of clips stored in the document to bake as well.
    #[serde(default)]
    clips: Vec<String>,
}

fn default_fps() -> f32 {
    24.0
}

/// One review request: a camera, a frame size and the passes to produce.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenderRequestJson {
    /// Where the camera stands and how it projects.
    camera: media_viewport::Camera,
    /// Frame width in pixels.
    width: u32,
    /// Frame height in pixels.
    height: u32,
    /// Optional pose applied to skinned definitions for this picture only.
    #[serde(default)]
    pose: Option<RenderPoseJson>,
    /// Optional stored clip, sampled at a project frame through its window.
    #[serde(default)]
    clip: Option<RenderClipJson>,
    /// Passes, colours, line width and depth range, flattened into this object.
    #[serde(flatten)]
    options: media_viewport::ReviewOptions,
}

/// One stored clip sampled at a project frame.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenderClipJson {
    name: String,
    /// Project frame; a clip with a window maps it to one of its own frames.
    frame: f32,
}

impl From<RenderClipJson> for crate::review::RenderClip {
    fn from(value: RenderClipJson) -> Self {
        Self { name: value.name, frame: value.frame }
    }
}

impl From<RenderPoseJson> for crate::review::RenderPose {
    fn from(value: RenderPoseJson) -> Self {
        Self { skeleton: value.skeleton, clamp: value.clamp }
    }
}

/// One review pose: a declared skeleton plus the rotations to apply.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenderPoseJson {
    #[serde(flatten)]
    skeleton: crate::skeletal_animation::SkeletonDeclaration,
    /// Clamp hinged joints to their range; defaults to true.
    #[serde(default = "clamping")]
    clamp: bool,
}

/// One evaluation request: a declared pose, a stored clip at a project frame,
/// or neither for the rest state.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EvaluateRequest {
    #[serde(default)]
    pose: Option<RenderPoseJson>,
    #[serde(default)]
    clip: Option<RenderClipJson>,
    /// Frames per second used for `timeSeconds`; defaults to 24.
    #[serde(default)]
    fps: Option<f32>,
}

/// One health-check request: a pose, a stored clip or rest, plus anchors.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckRequest {
    #[serde(default)]
    pose: Option<RenderPoseJson>,
    #[serde(default)]
    clip: Option<RenderClipJson>,
    #[serde(default)]
    anchors: Vec<media_mesh::AnchorSpec>,
    /// Allowed rest-pose binding drift in millimetres; defaults to 0.01.
    #[serde(default)]
    rest_tolerance_mm: Option<f32>,
}

fn clamping() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed() -> String {
        let empty = new_document().expect("new");
        let applied = apply(&empty, r#"[{"kind":"add-boxy","name":"crate","size":[100,100,100]}]"#, None).expect("add");
        let envelope: Value = serde_json::from_str(&applied).expect("envelope");
        envelope["document"].to_string()
    }

    #[test]
    fn a_skeleton_arrives_through_the_protocol_and_bounds_the_weights() {
        let document = boxed();
        let placed = apply(&document, r#"[{"kind":"place","name":"crate","definition":0}]"#, None).expect("place");
        let command = r#"[{"kind":"skeleton-set","joints":[{"name":"root","head":[0,0,0],"tail":[0,50,0],"up":[0,0,1]}]}]"#;
        let bound = apply(&placed, command, None).expect("a skeleton");
        let answer: Value = serde_json::from_str(&bound).expect("json");
        assert_eq!(answer["results"][0]["joints"].as_u64(), Some(1));
        assert_eq!(answer["results"][0]["records"][0]["name"].as_str(), Some("root"), "the records come back");
        let counts: Value = serde_json::from_str(&summary(&bound).expect("a summary")).expect("json");
        assert_eq!(counts["counts"]["joints"].as_u64(), Some(1));
        // A binding that names a joint outside the skeleton is refused.
        let vertices: Value = serde_json::from_str(&vertices(&bound, r#"{"definition":0}"#).expect("vertices")).expect("json");
        let bad: Vec<Value> = vertices["vertices"]
            .as_array()
            .expect("a list")
            .iter()
            .map(|vertex| json!({ "vertex": vertex["id"], "influences": [{ "joint": 3, "weight": 1.0 }] }))
            .collect();
        let weights = json!([{ "kind": "set-weights", "definition": 0, "weights": bad }]).to_string();
        let error = apply(&bound, &weights, None).expect_err("joint three does not exist");
        assert!(error.message.contains("joint 3 of 1"), "{}", error.message);
        // The skeleton cannot be dropped while a binding still names it.
        let good: Vec<Value> = vertices["vertices"]
            .as_array()
            .expect("a list")
            .iter()
            .map(|vertex| json!({ "vertex": vertex["id"], "influences": [{ "joint": 0, "weight": 1.0 }] }))
            .collect();
        let weights = json!([{ "kind": "set-weights", "definition": 0, "weights": good }]).to_string();
        let rigged = apply(&bound, &weights, None).expect("a binding");
        let error = apply(&rigged, r#"[{"kind":"skeleton-clear"}]"#, None).expect_err("the weights still need names");
        assert!(error.message.contains("still carries weights"), "{}", error.message);
        let cleared = apply(&rigged, r#"[{"kind":"clear-weights","definition":0},{"kind":"skeleton-clear"}]"#, None).expect("both go");
        let counts: Value = serde_json::from_str(&summary(&cleared).expect("a summary")).expect("json");
        assert_eq!(counts["counts"]["joints"].as_u64(), Some(0));
    }

    #[test]
    fn a_texture_arrives_through_the_protocol_and_reaches_the_glb() {
        let document = boxed();
        let placed = apply(
            &document,
            r#"[{"kind":"place","name":"crate","definition":0},{"kind":"unwrap","definition":0,"resolution":64}]"#,
            None,
        )
        .expect("place");
        let png = media_mesh::base64::encode(&[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', 5, 6]);
        let command = json!([{ "kind": "texture-add", "name": "checker", "data": png }]).to_string();
        let textured = apply(&placed, &command, None).expect("a texture");
        let answer: Value = serde_json::from_str(&textured).expect("json");
        assert_eq!(answer["results"][0]["texture"].as_u64(), Some(0));
        assert_eq!(answer["results"][0]["bytes"].as_u64(), Some(10), "the decoded length is reported");
        let assigned = apply(&textured, r#"[{"kind":"texture-assign","slot":0,"texture":0}]"#, None).expect("an assignment");
        let counts: Value = serde_json::from_str(&summary(&assigned).expect("a summary")).expect("json");
        assert_eq!(counts["counts"]["textures"].as_u64(), Some(1));
        // A payload that is not base64 is refused before it can become a texture.
        let broken = json!([{ "kind": "texture-add", "name": "bad", "data": "not base64!" }]).to_string();
        let error = apply(&placed, &broken, None).expect_err("not base64");
        assert!(error.message.contains("base64"), "{}", error.message);
        // The bytes reach the file as one glTF image.
        let glb: Value = serde_json::from_str(&export_glb(&assigned, "{}").expect("a glb")).expect("json");
        let text = glb["glb"].as_str().expect("base64 bytes");
        let bytes = media_mesh::base64::decode(text).expect("the glb decodes");
        let json_len = u32::from_le_bytes(bytes[12..16].try_into().expect("length")) as usize;
        let header: Value = serde_json::from_slice(&bytes[20..20 + json_len]).expect("json chunk");
        assert_eq!(header["images"].as_array().map(Vec::len), Some(1));
        assert_eq!(header["images"][0]["mimeType"], "image/png");
        assert_eq!(header["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["index"], json!(0));
    }

    #[test]
    fn a_map_is_assigned_by_usage_and_written_where_gltf_keeps_it() {
        let document = boxed();
        let placed = apply(
            &document,
            r#"[{"kind":"place","name":"crate","definition":0},{"kind":"unwrap","definition":0,"resolution":64}]"#,
            None,
        )
        .expect("place");
        let png = |tag: u8| media_mesh::base64::encode(&[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', tag]);
        let added = json!([
            { "kind": "texture-add", "name": "clay", "data": png(1) },
            { "kind": "texture-add", "name": "grain", "data": png(2) },
        ])
        .to_string();
        let textured = apply(&placed, &added, None).expect("two textures");
        let commands = r#"[
            {"kind":"texture-assign","slot":0,"texture":0},
            {"kind":"texture-assign","slot":0,"texture":1,"usage":"normal"}
        ]"#;
        let mapped = apply(&textured, commands, None).expect("two assignments");
        let answer: Value = serde_json::from_str(&mapped).expect("json");
        assert_eq!(answer["results"][0]["usage"], "base", "an omitted usage means base colour");
        assert_eq!(answer["results"][1]["usage"], "normal");
        let counts: Value = serde_json::from_str(&summary(&mapped).expect("a summary")).expect("json");
        assert_eq!(counts["materials"][0]["texture"].as_u64(), Some(0));
        assert_eq!(counts["materials"][0]["normalTexture"].as_u64(), Some(1));
        // The normal map goes to the material root, the base map stays in `pbrMetallicRoughness`.
        let glb: Value = serde_json::from_str(&export_glb(&mapped, "{}").expect("a glb")).expect("json");
        let bytes = media_mesh::base64::decode(glb["glb"].as_str().expect("base64 bytes")).expect("the glb decodes");
        let json_len = u32::from_le_bytes(bytes[12..16].try_into().expect("length")) as usize;
        let header: Value = serde_json::from_slice(&bytes[20..20 + json_len]).expect("json chunk");
        assert_eq!(header["materials"][0]["normalTexture"]["index"], json!(1));
        assert_eq!(header["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["index"], json!(0));
        let error =
            apply(&mapped, r#"[{"kind":"texture-assign","slot":0,"texture":9,"usage":"metallic-roughness"}]"#, None).expect_err("no such texture");
        assert!(error.message.contains("texture 9 does not exist"), "{}", error.message);
    }

    #[test]
    fn a_batch_edits_the_document_and_reports_what_it_created() {
        let empty = new_document().expect("new");
        let envelope: Value = serde_json::from_str(
            &apply(&empty, r#"[
                {"kind":"add-boxy","name":"crate","size":[100,100,100]},
                {"kind":"place","name":"crate-a","definition":0},
                {"kind":"place","name":"crate-b","definition":0,"transform":{"translation":[300,0,0]}},
                {"kind":"show-object","object":1,"visible":false}
            ]"#, None)
            .expect("apply"),
        )
        .expect("json");
        assert_eq!(envelope["results"][0]["preview"]["faces"].as_u64(), Some(6));
        assert_eq!(envelope["results"][1]["object"].as_u64(), Some(0));
        assert_eq!(envelope["results"][2]["worldBounds"]["min"][0].as_f64(), Some(250.0));
        let document = &envelope["document"];
        assert_eq!(document["schema"].as_str(), Some(DOCUMENT_SCHEMA));
        assert_eq!(document["objects"][1]["visible"].as_bool(), Some(false));
    }

    #[test]
    fn a_failing_command_leaves_the_callers_document_untouched() {
        let document = boxed();
        let before = document.clone();
        let failed = apply(&document, r#"[{"kind":"extrude","definition":0,"point":[0,500,0],"distance":10}]"#, None);
        assert!(failed.is_err(), "a point off the mesh is refused: {failed:?}");
        assert_eq!(document, before);
    }

    #[test]
    fn a_misspelt_member_is_refused_instead_of_defaulted() {
        let document = boxed();
        let failed = apply(&document, r#"[{"kind":"place","name":"a","definition":0,"translation":[1,0,0]}]"#, None);
        let error = failed.expect_err("translation belongs inside transform");
        assert!(error.message.contains("translation"), "{}", error.message);
    }

    #[test]
    fn an_unknown_kind_is_refused() {
        let document = boxed();
        let error = apply(&document, r#"[{"kind":"sculpt"}]"#, None).expect_err("unknown kind");
        assert!(error.message.contains("sculpt"), "{}", error.message);
    }

    #[test]
    fn a_result_may_be_fed_back_as_the_document() {
        let document = boxed();
        let envelope = apply(&document, r##"[{"kind":"add-material","name":"brass","color":"#cc9933"}]"##, None).expect("apply");
        let summary: Value = serde_json::from_str(&summary(&envelope).expect("summary")).expect("json");
        assert_eq!(summary["counts"]["materials"].as_u64(), Some(2));
        assert_eq!(summary["revision"].as_u64(), Some(2), "the batch moved the revision");
    }

    #[test]
    fn an_edit_based_on_an_old_revision_is_refused() {
        let document = boxed();
        let revision = serde_json::from_str::<Value>(&document).expect("json")["revision"].as_u64().expect("revision");
        assert_eq!(revision, 1, "the box batch already moved the revision");
        let stale = apply(&document, r##"[{"kind":"add-material","name":"brass","color":"#cc9933"}]"##, Some(0));
        let error = stale.expect_err("an edit based on revision 0 is stale");
        assert_eq!(error.code(), "stale_revision");
        assert!(error.message.contains("revision 1"), "{}", error.message);
        let accepted = apply(&document, r##"[{"kind":"add-material","name":"brass","color":"#cc9933"}]"##, Some(1));
        assert!(accepted.is_ok(), "an edit based on the current revision is accepted: {accepted:?}");
    }

    #[test]
    fn an_edit_reports_direct_writes_affected_placements_and_diff_agrees() {
        let document = boxed();
        let placed = apply(
            &document,
            r#"[{"kind":"place","name":"crate-a","definition":0},{"kind":"place","name":"crate-b","definition":0,"transform":{"translation":[300,0,0]}}]"#,
            None,
        )
        .expect("place");
        let placed_envelope: Value = serde_json::from_str(&placed).expect("envelope");
        assert_eq!(placed_envelope["changes"]["affected"], serde_json::json!([0, 1]));
        assert_eq!(placed_envelope["changes"]["objects"][0]["reasons"], serde_json::json!(["added"]));
        let base = placed_envelope["document"].to_string();

        let moved = apply(&base, r#"[{"kind":"transform-object","object":0,"transform":{"translation":[0,0,150]}}]"#, Some(2)).expect("move");
        let moved_envelope: Value = serde_json::from_str(&moved).expect("envelope");
        assert_eq!(moved_envelope["changes"]["definitions"], serde_json::json!([]));
        assert_eq!(moved_envelope["changes"]["objects"][0]["reasons"], serde_json::json!(["transform"]));
        assert_eq!(moved_envelope["changes"]["affected"], serde_json::json!([0]));
        let after = moved_envelope["document"].to_string();

        let bevelled = apply(
            &after,
            r#"[{"kind":"modifier-add","definition":0,"modifier":{"kind":"bevel","edges":[[3,7],[7,6],[6,2],[2,3]],"width":4,"segments":1}}]"#,
            Some(3),
        )
        .expect("bevel");
        let bevel_envelope: Value = serde_json::from_str(&bevelled).expect("envelope");
        assert_eq!(bevel_envelope["changes"]["definitions"][0]["reasons"], serde_json::json!(["modifiers"]));
        assert_eq!(bevel_envelope["changes"]["affected"], serde_json::json!([0, 1]));
        assert_eq!(bevel_envelope["changes"]["objects"], serde_json::json!([]));

        let diffed: Value = serde_json::from_str(&diff(&after, &bevel_envelope["document"].to_string()).expect("diff")).expect("json");
        assert_eq!(diffed, bevel_envelope["changes"]);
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
        let loft = r#"[{"kind":"loft","name":"trunk","sections":[
            [[-10,0,-10],[-10,0,10],[10,0,10],[10,0,-10]],
            [[-12,50,-12],[-12,50,12],[12,50,12],[12,50,-12]],
            [[-8,100,-8],[-8,100,8],[8,100,8],[8,100,-8]]
        ]}]"#;
        let applied = apply(&empty, loft, None).expect("loft");
        let envelope: Value = serde_json::from_str(&applied).expect("json");
        assert_eq!(envelope["results"][0]["preview"]["faces"].as_u64(), Some(10), "eight bands and two caps");
        let document = envelope["document"].to_string();
        let report: Value = serde_json::from_str(&diagnose(&document, "{}").expect("diagnose")).expect("json");
        assert_eq!(report["closed"].as_bool(), Some(true), "a capped loft is a closed body");
        let error =
            apply(&document, r#"[{"kind":"bridge","definition":0,"a":[0,1,2,3],"b":[4,5,6]}]"#, None).expect_err("uneven rings");
        assert!(error.message.contains("same length"), "{}", error.message);
        let sweep = r#"[{"kind":"sweep","name":"horn","path":[[0,0,0],[0,40,0],[0,80,0]],
            "profile":[[-5,-5],[-5,5],[5,5],[5,-5]],"up":[0,0,1],"scales":[1,0.5,0.2]}]"#;
        let envelope: Value = serde_json::from_str(&apply(&document, sweep, None).expect("sweep")).expect("json");
        assert_eq!(envelope["results"][0]["preview"]["name"].as_str(), Some("horn"));
        assert_eq!(envelope["results"][0]["preview"]["faces"].as_u64(), Some(10), "two bands of four and two caps");
    }

    #[test]
    fn a_plane_unwraps_through_the_protocol_and_exports_texture_coordinates() {
        let empty = new_document().expect("new");
        let plane = r#"[{"kind":"add-mesh","name":"plane","positions":[[0,0,0],[10,0,0],[20,0,0],[20,10,0],[10,10,0],[0,10,0]],
            "faces":[[0,1,4,5],[1,2,3,4]]}]"#;
        let applied = apply(&empty, plane, None).expect("a plane");
        let applied = apply(&applied, r#"[{"kind":"mark-seams","definition":0,"edges":[[1,4]]}]"#, None).expect("a seam");
        let unwrapped = apply(&applied, r#"[{"kind":"unwrap","definition":0,"padding":2,"resolution":64}]"#, None)
            .expect("an unwrap");
        let envelope: Value = serde_json::from_str(&unwrapped).expect("json");
        let report = &envelope["results"][0];
        assert_eq!(report["islands"].as_u64(), Some(2), "the seam splits the plane in two");
        assert_eq!(report["missing"].as_array().map(Vec::len), Some(0));
        assert_eq!(report["overlapCells"].as_u64(), Some(0));
        assert_eq!(report["preview"]["uvCorners"].as_u64(), Some(8), "two quads with four corners each");
        let obj = export_obj(&unwrapped, r#"{"definition":0}"#).expect("an obj");
        assert_eq!(obj.lines().filter(|line| line.starts_with("vt ")).count(), 8, "each island keeps its own corners");
        assert!(
            obj.lines().filter(|line| line.starts_with("f ")).all(|line| line.split_whitespace().skip(1).all(|token| token.contains('/'))),
            "every face corner references a texture index"
        );
    }

    #[test]
    fn a_bad_uv_sample_leaves_the_definition_untouched() {
        let empty = new_document().expect("new");
        let applied = apply(&empty, r#"[{"kind":"add-boxy","name":"crate","size":[10,10,10]}]"#, None).expect("a box");
        let error = apply(
            &applied,
            r#"[{"kind":"set-uvs","definition":0,"samples":[{"face":0,"corner":1,"uv":[0.5,0.5]},{"face":9,"corner":0,"uv":[0,0]}]}]"#,
            None,
        )
        .expect_err("the second sample names no face");
        assert!(error.message.contains("no face"), "{}", error.message);
        let summary: Value = serde_json::from_str(&summary(&applied).expect("summary")).expect("json");
        assert_eq!(summary["previews"][0]["uvCorners"].as_u64(), Some(0), "the refused batch wrote nothing");
    }

    #[test]
    fn a_modifier_stack_arrives_through_the_protocol_and_the_export_follows_it() {
        let empty = new_document().expect("new");
        let boxed = apply(&empty, r#"[{"kind":"add-boxy","name":"crate","size":[10,10,10]}]"#, None).expect("a box");
        let added = apply(&boxed, r#"[{"kind":"modifier-add","definition":0,"modifier":{"kind":"subdivide","levels":1}}]"#, None)
            .expect("a layer");
        let envelope: Value = serde_json::from_str(&added).expect("json");
        assert_eq!(envelope["results"][0]["index"].as_u64(), Some(0));
        assert_eq!(envelope["results"][0]["modifiers"].as_u64(), Some(1));
        assert_eq!(envelope["results"][0]["preview"]["faces"].as_u64(), Some(6), "the cage keeps six faces");
        assert_eq!(envelope["results"][0]["preview"]["evaluatedFaces"].as_u64(), Some(24));
        assert_eq!(envelope["results"][0]["preview"]["stackOk"].as_bool(), Some(true));
        let document = envelope["document"].to_string();
        let evaluated = export_obj(&document, r#"{"definition":0}"#).expect("an evaluated obj");
        assert_eq!(evaluated.lines().filter(|line| line.starts_with("f ")).count(), 24, "the export is the evaluated mesh");
        let control = export_obj(&document, r#"{"definition":0,"stage":"control"}"#).expect("a cage obj");
        assert_eq!(control.lines().filter(|line| line.starts_with("f ")).count(), 6);
        let report: Value = serde_json::from_str(&diagnose(&document, "{}").expect("diagnose")).expect("json");
        assert_eq!(report["meshes"][0]["stage"].as_str(), Some("evaluated"));
        assert_eq!(report["meshes"][0]["closed"].as_bool(), Some(true));
        let baked = apply(&document, r#"[{"kind":"modifier-apply","definition":0,"index":0}]"#, None).expect("bake");
        let envelope: Value = serde_json::from_str(&baked).expect("json");
        assert_eq!(envelope["results"][0]["modifiers"].as_u64(), Some(0));
        assert_eq!(envelope["results"][0]["preview"]["faces"].as_u64(), Some(24), "the cage is now the evaluated mesh");
        let removed = apply(&document, r#"[{"kind":"modifier-remove","definition":0,"index":0}]"#, None).expect("remove");
        let envelope: Value = serde_json::from_str(&removed).expect("json");
        assert_eq!(envelope["results"][0]["removed"].as_str(), Some("subdivide"));
    }

    #[test]
    fn a_modifier_that_cannot_evaluate_is_refused_whole() {
        let empty = new_document().expect("new");
        let boxed = apply(&empty, r#"[{"kind":"add-boxy","name":"crate","size":[10,10,10]}]"#, None).expect("a box");
        let error =
            apply(&boxed, r#"[{"kind":"modifier-add","definition":0,"modifier":{"kind":"subdivide","levels":4}}]"#, None)
                .expect_err("four levels is too many");
        assert!(error.message.contains("levels"), "{}", error.message);
        let summary: Value = serde_json::from_str(&summary(&boxed).expect("summary")).expect("json");
        assert_eq!(summary["previews"][0]["modifiers"].as_u64(), Some(0), "the refused layer was not kept");
    }

    #[test]
    fn the_scene_exports_as_one_binary_gltf() {
        let empty = new_document().expect("new");
        let applied = apply(
            &empty,
            r#"[{"kind":"add-boxy","name":"crate","size":[1000,1000,1000]},
                {"kind":"place","name":"crate-a","definition":0},
                {"kind":"place","name":"crate-b","definition":0,"transform":{"translation":[1000,0,0]}}]"#,
            None,
        )
        .expect("a scene");
        let answer: Value = serde_json::from_str(&export_glb(&applied, "{}").expect("a glb")).expect("json");
        assert!(answer["bytes"].as_u64().expect("a byte count") > 100, "{answer}");
        assert!(answer["glb"].as_str().expect("a payload").starts_with("Z2xURg"), "the payload starts with the GLB magic");
        let empty_document = new_document().expect("new");
        let error = export_glb(&empty_document, "{}").expect_err("an empty scene is refused");
        assert!(error.message.contains("no visible placement"), "{}", error.message);
    }

    #[test]
    fn a_clip_moves_a_joint_and_a_shape_key_through_the_export() {
        let document = boxed();
        let bound = (0..8).map(|vertex| json!({ "vertex": vertex, "influences": [{ "joint": 0, "weight": 1 }] })).collect::<Vec<_>>();
        let commands = json!([
            { "kind": "place", "name": "crate", "definition": 0 },
            { "kind": "skeleton-set", "joints": [{ "name": "root", "head": [0, -50, 0], "tail": [0, 50, 0], "up": [0, 0, 1] }] },
            { "kind": "set-weights", "definition": 0, "weights": bound },
            { "kind": "morph-add", "definition": 0, "morph": { "name": "puff", "weight": 0.25, "offsets": [
                { "vertex": 0, "offset": [0, 100, 0] },
                { "vertex": 1, "offset": [0, 100, 0] }
            ] } }
        ])
        .to_string();
        let shaped = apply(&document, &commands, None).expect("a shaped placement");
        let request = json!({
            "fps": 24,
            "animations": [{
                "name": "nod",
                "length": 4,
                "tracks": [],
                "translations": [{ "joint": "root", "keys": [
                    { "at": 0, "offset": [0, 0, 0] },
                    { "at": 4, "offset": [0, 250, 0] }
                ] }],
                "morphs": [{ "definition": 0, "morph": "puff", "keys": [
                    { "at": 0, "weight": 0 },
                    { "at": 4, "weight": 1 }
                ] }]
            }]
        })
        .to_string();
        let answer: Value = serde_json::from_str(&export_glb(&shaped, &request).expect("a glb")).expect("json");
        let bytes = media_mesh::base64::decode(answer["glb"].as_str().expect("a payload")).expect("the glb decodes");
        let json_len = u32::from_le_bytes(bytes[12..16].try_into().expect("length")) as usize;
        let header: Value = serde_json::from_slice(&bytes[20..20 + json_len]).expect("json chunk");
        let animation = &header["animations"][0];
        let paths: Vec<&str> = animation["channels"].as_array().expect("channels").iter().map(|channel| channel["target"]["path"].as_str().expect("a path")).collect();
        assert_eq!(paths, vec!["translation", "weights"], "one channel per keyed property");
        // Read the sampler outputs straight out of the binary chunk.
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
        let typo = json!({ "animations": [{ "name": "nod", "length": 4, "tracks": [], "morphs": [
            { "definition": 0, "morph": "shut", "keys": [{ "at": 0, "weight": 0 }] }
        ] }] })
        .to_string();
        let error = export_glb(&shaped, &typo).expect_err("no such morph");
        assert!(error.message.contains("unknown morph"), "{}", error.message);
    }

    #[test]
    fn a_clip_is_stored_in_the_document_and_exported_by_name() {
        let document = boxed();
        let bound = (0..8).map(|vertex| json!({ "vertex": vertex, "influences": [{ "joint": 0, "weight": 1 }] })).collect::<Vec<_>>();
        let clip = json!({
            "name": "nod",
            "length": 4,
            "loopMode": "once",
            "window": { "start": 12, "len": 4, "loopMode": "once" },
            "tracks": [],
            "translations": [{ "joint": "root", "keys": [{ "at": 0, "offset": [0, 0, 0] }, { "at": 4, "offset": [0, 100, 0] }] }],
            "objects": [{ "object": "prop", "keys": [{ "at": 0, "offset": [0, 0, 0] }, { "at": 4, "offset": [0, 25, 0] }] }],
            "morphs": [{ "definition": 0, "morph": "puff", "keys": [{ "at": 0, "weight": 0 }, { "at": 4, "weight": 1 }] }]
        });
        let commands = json!([
            { "kind": "place", "name": "crate", "definition": 0 },
            { "kind": "skeleton-set", "joints": [{ "name": "root", "head": [0, 0, 0], "tail": [0, 50, 0], "up": [0, 0, 1] }] },
            { "kind": "set-weights", "definition": 0, "weights": bound },
            { "kind": "morph-add", "definition": 0, "morph": { "name": "puff", "weight": 0.0, "offsets": [{ "vertex": 0, "offset": [0, 10, 0] }] } },
            { "kind": "add-boxy", "name": "prop", "size": [20, 20, 20] },
            { "kind": "place", "name": "prop", "definition": 1, "transform": { "translation": [300, 0, 0] } },
            { "kind": "clip-add", "clip": clip.clone() }
        ])
        .to_string();
        let stored = apply(&document, &commands, None).expect("a stored clip");
        let answer: Value = serde_json::from_str(&stored).expect("json");
        assert_eq!(answer["results"][6]["name"], "nod");
        assert_eq!(answer["results"][6]["clips"].as_u64(), Some(1));
        let summary_json: Value = serde_json::from_str(&summary(&stored).expect("summary")).expect("json");
        assert_eq!(summary_json["counts"]["clips"].as_u64(), Some(1));
        assert_eq!(summary_json["clips"], json!(["nod"]), "the summary names the clips");
        // The file can name the stored clip instead of restating its keys.
        let glb: Value = serde_json::from_str(&export_glb(&stored, r#"{"clips":["nod"]}"#).expect("a glb")).expect("json");
        let bytes = media_mesh::base64::decode(glb["glb"].as_str().expect("payload")).expect("decode");
        let json_len = u32::from_le_bytes(bytes[12..16].try_into().expect("length")) as usize;
        let header: Value = serde_json::from_slice(&bytes[20..20 + json_len]).expect("json chunk");
        let paths: Vec<&str> = header["animations"][0]["channels"]
            .as_array()
            .expect("channels")
            .iter()
            .map(|channel| channel["target"]["path"].as_str().expect("a path"))
            .collect();
        assert_eq!(paths, vec!["translation", "translation", "weights"], "a stored clip exports every channel");
        // An unknown name and a duplicate clip are refused, and removal clears it.
        let error = export_glb(&stored, r#"{"clips":["swing"]}"#).expect_err("no such clip");
        assert!(error.message.contains("no clip `swing`"), "{}", error.message);
        let error = apply(&stored, &json!([{ "kind": "clip-add", "clip": clip }]).to_string(), None).expect_err("the clip name is taken");
        assert!(error.message.contains("declared twice"), "{}", error.message);
        let removed = apply(&stored, r#"[{"kind":"clip-remove","name":"nod"}]"#, None).expect("remove");
        let summary_json: Value = serde_json::from_str(&summary(&removed).expect("summary")).expect("json");
        assert_eq!(summary_json["counts"]["clips"].as_u64(), Some(0));
        assert!(summary_json["clips"].as_array().is_some_and(Vec::is_empty));
    }

    #[test]
    fn a_render_samples_a_stored_clip_through_its_window() {
        let document = boxed();
        let bound = (0..8).map(|vertex| json!({ "vertex": vertex, "influences": [{ "joint": 0, "weight": 1 }] })).collect::<Vec<_>>();
        let commands = json!([
            { "kind": "place", "name": "crate", "definition": 0 },
            { "kind": "skeleton-set", "joints": [{ "name": "root", "head": [0, 0, 0], "tail": [0, 50, 0], "up": [0, 0, 1] }] },
            { "kind": "set-weights", "definition": 0, "weights": bound },
            { "kind": "clip-add", "clip": {
                "name": "wave",
                "length": 4,
                "loopMode": "once",
                "window": { "start": 10, "len": 4, "loopMode": "once" },
                "tracks": [{ "joint": "root", "keys": [
                    { "at": 0, "axis": [0, 0, 1], "degrees": 0 },
                    { "at": 4, "axis": [0, 0, 1], "degrees": 90 }
                ] }]
            } }
        ])
        .to_string();
        let stored = apply(&document, &commands, None).expect("a stored clip");
        let camera = json!({ "eye": [0, 0, 500], "target": [0, 0, 0], "projection": { "kind": "orthographic", "verticalSize": 200 } });
        // Project frame twelve is local frame two under the window, so the crate
        // turns forty-five degrees; the same picture must come from an explicit
        // pose, which is the equivalence this path has to keep.
        let clipped = json!({ "camera": camera, "width": 32, "height": 32, "passes": ["clay"], "clip": { "name": "wave", "frame": 12 } }).to_string();
        let by_clip: Value = serde_json::from_str(&render(&stored, &clipped).expect("a render")).expect("json");
        let posed = json!({ "camera": camera, "width": 32, "height": 32, "passes": ["clay"], "pose": {
            "joints": [{ "name": "root", "head": [0, 0, 0], "tail": [0, 50, 0], "up": [0, 0, 1] }],
            "rotations": [{ "joint": "root", "axis": [0, 0, 1], "degrees": 45 }]
        } }).to_string();
        let by_pose: Value = serde_json::from_str(&render(&stored, &posed).expect("a render")).expect("json");
        assert_eq!(by_clip["images"]["clay"], by_pose["images"]["clay"], "the clip and the pose reach the same picture");
        assert_eq!(by_clip["revision"], by_pose["revision"], "a render never edits the document");
        // A frame before the window, a clip that moves placements and a request
        // that asks for both a pose and a clip are all refused.
        let early = json!({ "camera": camera, "width": 32, "height": 32, "passes": ["clay"], "clip": { "name": "wave", "frame": 9 } }).to_string();
        let error = render(&stored, &early).expect_err("before the window");
        assert!(error.message.contains("outside the window"), "{}", error.message);
        let both = json!({ "camera": camera, "width": 32, "height": 32, "passes": ["clay"], "clip": { "name": "wave", "frame": 11 }, "pose": { "joints": [] } }).to_string();
        let error = render(&stored, &both).expect_err("both");
        assert!(error.message.contains("not both"), "{}", error.message);
        let with_hop = apply(
            &stored,
            r#"[{"kind":"clip-add","clip":{"name":"hop","length":4,"tracks":[],"objects":[{"object":"crate","keys":[{"at":0,"offset":[0,10,0]}]}]}}]"#,
            None,
        )
        .expect("a clip that moves the crate");
        let by_hop = json!({ "camera": camera, "width": 32, "height": 32, "passes": ["clay"], "clip": { "name": "hop", "frame": 1 } }).to_string();
        let hopped: Value = serde_json::from_str(&render(&with_hop, &by_hop).expect("a clip that moves a placement renders")).expect("json");
        let still = render(&stored, &json!({ "camera": camera, "width": 32, "height": 32, "passes": ["clay"] }).to_string()).expect("rest");
        let still: Value = serde_json::from_str(&still).expect("json");
        assert_ne!(hopped["images"]["clay"], still["images"]["clay"], "a placement channel reaches the picture");
    }

    #[test]
    fn a_pixel_pick_names_the_frontmost_placement_under_the_same_camera() {
        let empty = new_document().expect("new");
        let placed = apply(
            &empty,
            r##"[{"kind":"add-boxy","name":"near","size":[100,100,40]},{"kind":"place","name":"near","definition":0,"transform":{"translation":[0,0,60]}},
                {"kind":"add-boxy","name":"far","size":[100,100,100]},{"kind":"place","name":"far","definition":1},
                {"kind":"add-material","name":"brass","color":"#cc9933"},
                {"kind":"assign-material","definition":0,"by":{"kind":"bounds","min":[-60,-60,-30],"max":[60,60,30]},"slot":1}]"##,
            None,
        )
        .expect("place");
        let camera = json!({ "eye": [0, 0, 500], "target": [0, 0, 0], "projection": { "kind": "orthographic", "verticalSize": 200 } });
        let probe = |text: &str, body: Value| -> Value {
            serde_json::from_str(&pick(text, &body.to_string()).expect("pick")).expect("json")
        };
        let front = probe(&placed, json!({ "camera": camera, "width": 64, "height": 64, "x": 32, "y": 32 }));
        assert_eq!(front["hit"]["name"], "near");
        assert_eq!(front["hit"]["object"], 0);
        assert_eq!(front["hit"]["material"], 1, "the effective material slot comes back");
        let depth = front["hit"]["depthMm"].as_f64().expect("depth");
        assert!((420.0..=421.0).contains(&depth), "the near plate front sits 420 mm away: {depth}");
        let corner = probe(&placed, json!({ "camera": camera, "width": 64, "height": 64, "x": 2, "y": 2 }));
        assert!(corner["hit"].is_null(), "an empty pixel has no hit");

        let hidden = apply(&placed, r#"[{"kind":"show-object","object":0,"visible":false}]"#, None).expect("hide");
        let back = probe(&hidden, json!({ "camera": camera, "width": 64, "height": 64, "x": 32, "y": 32 }));
        assert_eq!(back["hit"]["name"], "far", "hiding the near plate exposes the far one");
        assert_eq!(back["hit"]["object"], 1);
        assert_eq!(back["hit"]["material"], 0);

        let moved = apply(&placed, r#"[{"kind":"transform-object","object":0,"transform":{"translation":[0,80,60]}}]"#, None).expect("move");
        let low = probe(&moved, json!({ "camera": camera, "width": 64, "height": 64, "x": 32, "y": 32 }));
        assert_eq!(low["hit"]["name"], "far", "the moved plate no longer covers the centre");
        let high = probe(&moved, json!({ "camera": camera, "width": 64, "height": 64, "x": 32, "y": 14 }));
        assert_eq!(high["hit"]["name"], "near", "the lifted plate is hit where it moved to");

        let error = pick(&placed, &json!({ "camera": camera, "width": 64, "height": 64, "x": 64, "y": 0 }).to_string()).expect_err("outside");
        assert!(error.message.contains("outside"), "{}", error.message);

        // Non-uniform scale widens the plate past its unscaled silhouette; a
        // pixel outside the unscaled half-width still hits it once scaled.
        let scaled = apply(
            &empty,
            r#"[{"kind":"add-boxy","name":"plate","size":[100,100,40]},
                {"kind":"place","name":"plate","definition":0,"transform":{"translation":[0,0,60],"scale":[2,0.5,1]}},
                {"kind":"add-boxy","name":"back","size":[300,300,10]},
                {"kind":"place","name":"back","definition":1,"transform":{"translation":[0,0,-40]}}]"#,
            None,
        )
        .expect("scaled plate");
        let wide = probe(&scaled, json!({ "camera": camera, "width": 64, "height": 64, "x": 50, "y": 32 }));
        assert_eq!(wide["hit"]["name"], "plate", "the scaled silhouette is hit where the unscaled one would miss");
        let wrong_axis = probe(&scaled, json!({ "camera": camera, "width": 64, "height": 64, "x": 32, "y": 14 }));
        assert_eq!(wrong_axis["hit"]["name"], "back", "the squashed vertical axis no longer reaches y = 55");

        // Clicking a moving placement follows the evaluated clip frame.
        let animated = apply(
            &placed,
            r#"[{"kind":"clip-add","clip":{"name":"hop","length":4,"tracks":[],"objects":[{"object":"near","keys":[{"at":0,"offset":[0,0,0]},{"at":4,"offset":[0,160,0]}]}]}}]"#,
            None,
        )
        .expect("a hop clip");
        let start = probe(&animated, json!({ "camera": camera, "width": 64, "height": 64, "x": 32, "y": 32, "clip": { "name": "hop", "frame": 0 } }));
        assert_eq!(start["hit"]["name"], "near", "frame zero still hits the plate");
        let moved_clip = probe(&animated, json!({ "camera": camera, "width": 64, "height": 64, "x": 32, "y": 32, "clip": { "name": "hop", "frame": 2 } }));
        assert_eq!(moved_clip["hit"]["name"], "far", "the animated plate leaves the centre pixel");
        let lifted_clip = probe(&animated, json!({ "camera": camera, "width": 64, "height": 64, "x": 32, "y": 14, "clip": { "name": "hop", "frame": 2 } }));
        assert_eq!(lifted_clip["hit"]["name"], "near", "the clip position is where the plate is now hit");
    }

    #[test]
    fn a_render_answers_one_png_per_requested_pass() {
        let document = boxed();
        let placed = apply(&document, r#"[{"kind":"place","name":"crate","definition":0}]"#, None).expect("place");
        let request = r#"{
            "camera": {"eye": [0, 0, 5000], "target": [0, 0, 0], "projection": {"kind": "orthographic", "verticalSize": 2000}},
            "width": 64,
            "height": 48,
            "passes": ["clay", "depth"]
        }"#;
        let answer: Value = serde_json::from_str(&render(&placed, request).expect("a render")).expect("json");
        assert_eq!(answer["width"].as_u64(), Some(64));
        assert_eq!(answer["height"].as_u64(), Some(48));
        assert_eq!(answer["revision"].as_u64(), Some(2), "the render reports the revision it drew");
        assert!(answer["coveredPixels"].as_u64().expect("coverage") > 0, "the crate is in frame");
        let images = answer["images"].as_object().expect("images");
        assert_eq!(images.len(), 2);
        assert!(images["clay"].as_str().expect("clay").starts_with("iVBORw0KGgo"), "PNG signature in base64");
        assert!(images["depth"].is_string());
        assert!(images.get("wire").is_none(), "an unrequested pass is absent");
    }

    #[test]
    fn a_render_refuses_a_camera_that_cannot_see() {
        let document = boxed();
        let request = r#"{"camera":{"eye":[0,0,0],"target":[0,0,0],"projection":{"kind":"orthographic","verticalSize":2000}},"width":32,"height":32}"#;
        let error = render(&document, request).expect_err("eye and target are the same");
        assert!(error.message.contains("same point"), "{}", error.message);
        let request = r#"{"camera":{"eye":[0,0,5000],"target":[0,0,0],"projection":{"kind":"perspective","verticalFovDegrees":40}},"width":32,"height":9000}"#;
        let error = render(&document, request).expect_err("the frame is too large");
        assert!(error.message.contains("frame"), "{}", error.message);
    }

    #[test]
    fn a_posed_render_deforms_the_crate_without_rewriting_it() {
        // Bind every corner of the crate to one bone that runs through its middle.
        let document = boxed();
        let placed = apply(&document, r#"[{"kind":"place","name":"crate","definition":0}]"#, None).expect("place");
        let vertices: Value = serde_json::from_str(&vertices(&placed, r#"{"definition":0}"#).expect("vertices")).expect("json");
        let weights: Vec<Value> = vertices["vertices"]
            .as_array()
            .expect("a list")
            .iter()
            .map(|vertex| json!({ "vertex": vertex["id"], "influences": [{ "joint": 0, "weight": 1.0 }] }))
            .collect();
        let bound = apply(&placed, &json!([{ "kind": "set-weights", "definition": 0, "weights": weights }]).to_string(), None).expect("weights");
        let camera = r#""camera": {"eye": [0, 0, 5000], "target": [0, 0, 0], "projection": {"kind": "orthographic", "verticalSize": 2000}}"#;
        let rest = format!(r#"{{{camera}, "width": 64, "height": 64, "passes": ["clay"]}}"#);
        let posed = format!(
            r#"{{{camera}, "width": 64, "height": 64, "passes": ["clay"],
                "pose": {{"joints": [{{"name": "spine", "head": [0, 0, 0], "tail": [0, 100, 0], "up": [0, 0, 1]}}],
                "rotations": [{{"joint": "spine", "axis": [0, 0, 1], "degrees": 30}}], "clamp": true}}}}"#
        );
        let rest_answer: Value = serde_json::from_str(&render(&bound, &rest).expect("a rest render")).expect("json");
        let posed_answer: Value = serde_json::from_str(&render(&bound, &posed).expect("a posed render")).expect("json");
        assert_ne!(rest_answer["images"]["clay"], posed_answer["images"]["clay"], "the pose changes the picture");
        assert_eq!(posed_answer["revision"], rest_answer["revision"], "a picture is never an edit");
        // A vertex outside the skeleton is refused instead of silently ignored.
        let out_of_range = bound.replace("\"joint\":0", "\"joint\":7");
        let error = render(&out_of_range, &posed).expect_err("joint 7 does not exist");
        assert!(error.message.contains("joint 7 of 1"), "{}", error.message);
    }

    #[test]
    fn a_rigid_batch_rotates_points_and_only_turns_directions() {
        let request = json!({
            "frame": { "translation": [10.0, 20.0, 30.0], "rotation": [0.0, 0.0, std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2] },
            "points": [[1.0, 0.0, 0.0]],
            "vectors": [[1.0, 0.0, 0.0]],
        });
        let answer: Value = serde_json::from_str(&transform_rigid(&request.to_string()).expect("a batch")).expect("json");
        let point = answer["points"][0].as_array().expect("a point");
        assert!((point[0].as_f64().unwrap() - 10.0).abs() < 1e-4);
        assert!((point[1].as_f64().unwrap() - 21.0).abs() < 1e-4);
        assert!((point[2].as_f64().unwrap() - 30.0).abs() < 1e-4);
        let vector = answer["vectors"][0].as_array().expect("a vector");
        assert!(vector[0].as_f64().unwrap().abs() < 1e-4, "a direction ignores translation");
        assert!((vector[1].as_f64().unwrap() - 1.0).abs() < 1e-4);
        let refused = transform_rigid(r#"{"frame":{"translation":[0,0,0],"rotation":[0,0,0,0]},"points":[[0,0,0]]}"#);
        assert!(refused.is_ok(), "a zero quaternion normalises away instead of failing");
    }

    #[test]
    fn composing_a_batch_applies_the_outer_frame_last() {
        let request = json!({
            "outer": { "translation": [100.0, 0.0, 0.0], "rotation": [0.0, 0.0, std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2] },
            "inners": [{ "translation": [10.0, 0.0, 0.0], "rotation": [0.0, 0.0, 0.0, 1.0] }],
        });
        let answer: Value = serde_json::from_str(&compose_rigid(&request.to_string()).expect("composed")).expect("json");
        let frame = &answer["frames"][0];
        let translation = frame["translation"].as_array().expect("translation");
        assert!((translation[0].as_f64().unwrap() - 100.0).abs() < 1e-4);
        assert!((translation[1].as_f64().unwrap() - 10.0).abs() < 1e-4);
        let rotation = frame["rotation"].as_array().expect("rotation");
        assert!((rotation[3].as_f64().unwrap() - f64::from(std::f32::consts::FRAC_1_SQRT_2)).abs() < 1e-4, "the outer turn survives");
    }
}
