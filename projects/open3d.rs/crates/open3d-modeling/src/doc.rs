//! Modelling operations over the document: summaries, diagnostics, vertices and static exports.
//!
//! [`run_modeling`] executes one typed modelling command against the caller's private
//! document copy; the batch wrapper lives in the facade. Nothing here commits a
//! transaction on its own.

use std::collections::{BTreeMap, BTreeSet};

use geometry::Vec3;
use media_mesh::{DOCUMENT_SCHEMA, CornerUv, DefinitionId, Edge, FaceId, FaceSelection, Mesh, MeshDocument, ModelInstanceRecord, ObjectId, ObjOptions, UnwrapOptions, VertexId, to_obj_with};
use media_types::Error;
use open3d_document::construction::{Construction, ConstructionDefinition, LinearExpression};
use open3d_document::deform::ProjectDeform;
use open3d_document::hairstyle::ProjectHairstyle;
use open3d_document::decode_document;
use crate::deform_library::{evaluate_project_deform, project_deform_settings};
use open3d_types::{Bounds, MaterialSummary, VertexRecord};

use crate::command::{AssignMaterialResult, AttachModelResult, AutoWeightsResult, BevelResult, BezierTubeResult, ConstructionRemovedResult, ConstructionResult, DeletedVerticesResult, DefinitionResult, DetachModelResult, FaceEditResult, ForgetModelResult, GroupFacesResult, MaterialResult, ModelPathResult, ModelingCommand, ModelingResult, ModifierAddResult, ModifierApplyResult, ModifierRemoveResult, ModifierReorderResult, ModifierUpdateResult, MorphAddResult, MorphBakeResult, MorphRemoveResult, MorphWeightResult, MovedVerticesResult, OverrideMaterialResult, PaintedWeightsResult, PlacementResult, RecordModelResult, RemoveDefinitionResult, RemoveObjectResult, SculptFieldResult, SeamResult, SelectionResult, ShapeFieldLayer, ShowObjectResult, SmoothedVerticesResult, TextureAddResult, TextureAssignResult, UngroupFacesResult, UnwrapResult, UvWriteResult, WeightedResult, WorldPointResult, ProjectDeformResult, ProjectHairstyleResult};

/// Plain differences below this many millimetres count as "the same spot".
const DEFAULT_TOLERANCE: f32 = 0.01;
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
/// Ids, names, counts and world bounds of a resident document.
pub fn summary_document(document: &MeshDocument) -> Result<DocumentSummaryResult, Error> {
    let resolved = crate::model::resolve_models(document)?;
    let document = &resolved;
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

/// Ids, names, counts and world bounds a host panel can show; text decodes at the boundary.
pub fn summary_typed(text: &str) -> Result<DocumentSummaryResult, Error> {
    let document = decode_document(text)?;
    summary_document(&document)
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

/// Measures one or every definition of a resident document.
pub fn diagnose_document(document: &MeshDocument, options: &DiagnoseOptions) -> Result<DiagnoseResult, Error> {
    let tolerance = options.tolerance.unwrap_or(1e-3).max(0.0);
    let mut meshes = Vec::new();
    for definition in document.definitions() {
        if options.definition.is_some_and(|only| only != definition.id.0) {
            continue;
        }
        let stage = options.stage.as_deref().unwrap_or("evaluated");
        let mesh = stage_mesh(document, definition.id, options.stage.as_deref())?;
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

/// Measures one or every definition; text decodes at the boundary.
pub fn diagnose_typed(text: &str, options: &DiagnoseOptions) -> Result<DiagnoseResult, Error> {
    let document = decode_document(text)?;
    diagnose_document(&document, options)
}
/// Live vertices of one definition.
#[derive(Debug, Clone, PartialEq)]
pub struct VerticesResult {
    /// Definition the vertices belong to.
    pub definition: u32,
    /// Vertices in id order.
    pub vertices: Vec<VertexRecord>,
}
/// Lists the live vertices of one definition in a resident document.
pub fn vertices_document(document: &MeshDocument, definition: u32) -> Result<VerticesResult, Error> {
    let id = DefinitionId(definition);
    let mesh = document.definition_mesh(id).ok_or_else(|| Error::invalid_input(format!("no definition {}", id.0)))?;
    Ok(VerticesResult {
        definition: id.0,
        vertices: mesh.vertices().map(|vertex| VertexRecord { id: vertex.id.0, position: vertex.position }).collect(),
    })
}

/// Lists the live vertices of one definition; text decodes at the boundary.
pub fn vertices_typed(text: &str, definition: u32) -> Result<VerticesResult, Error> {
    let document = decode_document(text)?;
    vertices_document(&document, definition)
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

/// Static OBJ text of one definition, or of every visible placement merged, from a resident document.
pub fn export_obj_document(document: &MeshDocument, request: &ExportObjRequest) -> Result<String, Error> {
    let resolved = crate::model::resolve_models(document)?;
    let document = &resolved;
    let materials = document.materials().iter().map(|slot| slot.name.clone()).collect::<Vec<_>>();
    let options = ObjOptions { name: request.name.clone(), materials, precision: request.precision };
    let mesh = match request.definition {
        Some(id) => stage_mesh(document, DefinitionId(id), request.stage.as_deref())?,
        None => merged(document)?,
    };
    Ok(to_obj_with(&mesh, &options))
}

/// Static OBJ text of one definition; text decodes at the boundary.
pub fn export_obj_typed(text: &str, request: &ExportObjRequest) -> Result<String, Error> {
    let document = decode_document(text)?;
    export_obj_document(&document, request)
}
/// 按 `stage` 取控制笼或求值网格；缺省是求值网格。
pub fn stage_mesh(document: &MeshDocument, id: DefinitionId, stage: Option<&str>) -> Result<Mesh, Error> {
    match stage.unwrap_or("evaluated") {
        "evaluated" => document.evaluated_mesh(id)?.ok_or_else(|| Error::invalid_input(format!("no definition {}", id.0))),
        "control" => Ok(mesh_of(document, id)?.clone()),
        other => Err(Error::invalid_input(format!("stage `{other}` is neither `control` nor `evaluated`"))),
    }
}
/// One typed modelling command of a batch, executed against a private document copy.
///
/// # Errors
/// Domain refusals pass through with the command's own code and context.
pub fn run_modeling(document: &mut MeshDocument, command: &ModelingCommand) -> Result<ModelingResult, Error> {
    let mut styling = open3d_document::style::Styling::default();
    run_modeling_styled(document, &mut styling, command)
}

/// Runs one modelling command against a document and its persistent styling extension.
///
/// Styling commands update `styling` in place; neutral geometry, material and
/// texture commands run unchanged. The caller decides when the pair is saved
/// and whether the batch is committed.
///
/// # Errors
/// Domain refusals pass through with the command's own code and context.
pub fn run_modeling_styled(
    document: &mut MeshDocument,
    styling: &mut open3d_document::style::Styling,
    command: &ModelingCommand,
) -> Result<ModelingResult, Error> {
    let mut construction = Construction::default();
    run_modeling_extended(document, styling, &mut construction, command)
}

/// Runs one modelling command against the document, styling and persistent
/// construction records. Construction commands read and update the source
/// records and write their evaluated mesh into the neutral document.
///
/// # Errors
/// Domain refusals pass through with the command's own code and context.
pub fn run_modeling_extended(
    document: &mut MeshDocument,
    styling: &mut open3d_document::style::Styling,
    construction: &mut Construction,
    command: &ModelingCommand,
) -> Result<ModelingResult, Error> {
    if let Some(result) = crate::styling::try_run_style_command(document, styling, command)? {
        return Ok(result);
    }
    match command {
        ModelingCommand::ConstructionDefine { name, parameters, operations, local_origin, selection_sets } => {
            let record = ConstructionDefinition {
                name: name.clone(),
                parameters: parameters.clone(),
                operations: operations.clone(),
                version: 1,
                local_origin: local_origin.clone().unwrap_or_else(|| [LinearExpression::default(), LinearExpression::default(), LinearExpression::default()]),
                selection_sets: selection_sets.clone().unwrap_or_default(),
            };
            let check = Construction { definitions: BTreeMap::from([(0, record.clone())]), deform: None, hairstyle: None };
            check.validate()?;
            let mesh = crate::construction::evaluate(&record)?;
            let id = document.add_definition(name, mesh)?;
            construction.definitions.insert(id.0, record);
            let record = construction.definitions.get(&id.0).expect("inserted");
            return Ok(ModelingResult::ConstructionDefine(ConstructionResult {
                definition: id.0,
                name: record.name.clone(),
                parameters: record.parameters.clone(),
                operations: record.operations.len(),
                preview: preview(document, id)?,
            }));
        }
        ModelingCommand::ConstructionSetParameter { definition, name, value } => {
            let id = DefinitionId(*definition);
            let Some(record) = construction.definitions.get(&id.0).cloned() else {
                return Err(Error::invalid_input(format!("definition {} carries no persistent construction", id.0)));
            };
            let mut updated = record.clone();
            updated.set_parameter(name, *value)?;
            let mesh = crate::construction::evaluate(&updated)?;
            document.set_definition_mesh(id, mesh)?;
            construction.definitions.insert(id.0, updated);
            let record = construction.definitions.get(&id.0).expect("updated");
            return Ok(ModelingResult::ConstructionSetParameter(ConstructionResult {
                definition: id.0,
                name: record.name.clone(),
                parameters: record.parameters.clone(),
                operations: record.operations.len(),
                preview: preview(document, id)?,
            }));
        }
        ModelingCommand::ConstructionSetSelectionSets { definition, selection_sets } => {
            let id = DefinitionId(*definition);
            let Some(record) = construction.definitions.get(&id.0).cloned() else {
                return Err(Error::invalid_input(format!("definition {} carries no persistent construction", id.0)));
            };
            let mut updated = record.clone();
            updated.set_selection_sets(selection_sets.clone())?;
            let check = Construction { definitions: BTreeMap::from([(id.0, updated.clone())]), deform: None, hairstyle: None };
            check.validate()?;
            construction.definitions.insert(id.0, updated);
            let record = construction.definitions.get(&id.0).expect("updated");
            return Ok(ModelingResult::ConstructionSetSelectionSets(ConstructionResult {
                definition: id.0,
                name: record.name.clone(),
                parameters: record.parameters.clone(),
                operations: record.operations.len(),
                preview: preview(document, id)?,
            }));
        }
        ModelingCommand::ConstructionRemoveOperation { definition, index } => {
            let id = DefinitionId(*definition);
            let Some(record) = construction.definitions.get(&id.0).cloned() else {
                return Err(Error::invalid_input(format!("definition {} carries no persistent construction", id.0)));
            };
            let mut updated = record.clone();
            updated.remove_operation(*index)?;
            let check = Construction { definitions: BTreeMap::from([(id.0, updated.clone())]), deform: None, hairstyle: None };
            check.validate()?;
            let mesh = crate::construction::evaluate(&updated)?;
            document.set_definition_mesh(id, mesh)?;
            construction.definitions.insert(id.0, updated);
            let record = construction.definitions.get(&id.0).expect("updated");
            return Ok(ModelingResult::ConstructionRemoveOperation(ConstructionResult {
                definition: id.0,
                name: record.name.clone(),
                parameters: record.parameters.clone(),
                operations: record.operations.len(),
                preview: preview(document, id)?,
            }));
        }
        ModelingCommand::ConstructionReplaceOperation { definition, index, operation } => {
            let id = DefinitionId(*definition);
            let Some(record) = construction.definitions.get(&id.0).cloned() else {
                return Err(Error::invalid_input(format!("definition {} carries no persistent construction", id.0)));
            };
            let mut updated = record.clone();
            updated.replace_operation(*index, operation.clone())?;
            let check = Construction { definitions: BTreeMap::from([(id.0, updated.clone())]), deform: None, hairstyle: None };
            check.validate()?;
            let mesh = crate::construction::evaluate(&updated)?;
            document.set_definition_mesh(id, mesh)?;
            construction.definitions.insert(id.0, updated);
            let record = construction.definitions.get(&id.0).expect("updated");
            return Ok(ModelingResult::ConstructionReplaceOperation(ConstructionResult {
                definition: id.0,
                name: record.name.clone(),
                parameters: record.parameters.clone(),
                operations: record.operations.len(),
                preview: preview(document, id)?,
            }));
        }
        ModelingCommand::ConstructionRemove { definition } => {
            let id = DefinitionId(*definition);
            let removed = construction.definitions.remove(&id.0).is_some();
            return Ok(ModelingResult::ConstructionRemove(ConstructionRemovedResult {
                definition: id.0,
                removed,
                preview: preview(document, id)?,
            }));
        }
        ModelingCommand::DeformDefine { library } => {
            let deform = ProjectDeform { library: library.clone(), values: BTreeMap::new() };
            let evaluation = evaluate_project_deform(&deform)?;
            construction.deform = Some(deform.clone());
            return Ok(ModelingResult::DeformDefine(ProjectDeformResult {
                library: deform.library.name.clone(),
                settings: project_deform_settings(&deform),
                evaluation,
            }));
        }
        ModelingCommand::DeformSetValue { parameter, value } => {
            let Some(mut deform) = construction.deform.clone() else {
                return Err(Error::invalid_input("project carries no saved deformation library; define one first"));
            };
            let Some(declared) = deform.library.parameters.iter().find(|entry| entry.name == *parameter).cloned() else {
                return Err(Error::invalid_input(format!("deform setting names the unknown parameter `{parameter}`")));
            };
            if *value == declared.default {
                deform.values.remove(parameter);
            } else {
                deform.values.insert(parameter.clone(), *value);
            }
            let evaluation = evaluate_project_deform(&deform)?;
            construction.deform = Some(deform.clone());
            return Ok(ModelingResult::DeformSetValue(ProjectDeformResult {
                library: deform.library.name.clone(),
                settings: project_deform_settings(&deform),
                evaluation,
            }));
        }
        ModelingCommand::DeformReset => {
            let Some(mut deform) = construction.deform.clone() else {
                return Err(Error::invalid_input("project carries no saved deformation library; define one first"));
            };
            deform.values.clear();
            let evaluation = evaluate_project_deform(&deform)?;
            construction.deform = Some(deform.clone());
            return Ok(ModelingResult::DeformReset(ProjectDeformResult {
                library: deform.library.name.clone(),
                settings: project_deform_settings(&deform),
                evaluation,
            }));
        }
        ModelingCommand::HairstyleDefine { asset } => {
            asset.validate()?;
            if construction.hairstyle.is_some() {
                return Err(Error::invalid_input(
                    "project already carries a hairstyle asset; replace it explicitly",
                ));
            }
            let hairstyle = ProjectHairstyle { asset: asset.clone(), mounted: false };
            construction.hairstyle = Some(hairstyle.clone());
            return Ok(ModelingResult::HairstyleDefine(ProjectHairstyleResult { hairstyle }));
        }
        ModelingCommand::HairstyleReplace { asset } => {
            asset.validate()?;
            let Some(current) = construction.hairstyle.as_ref() else {
                return Err(Error::invalid_input(
                    "project carries no hairstyle asset; define one before replacing it",
                ));
            };
            let hairstyle = ProjectHairstyle { asset: asset.clone(), mounted: current.mounted };
            construction.hairstyle = Some(hairstyle.clone());
            return Ok(ModelingResult::HairstyleReplace(ProjectHairstyleResult { hairstyle }));
        }
        ModelingCommand::HairstyleMount => {
            let Some(mut hairstyle) = construction.hairstyle.clone() else {
                return Err(Error::invalid_input(
                    "project carries no hairstyle asset; define one before mounting it",
                ));
            };
            hairstyle.mounted = true;
            construction.hairstyle = Some(hairstyle.clone());
            return Ok(ModelingResult::HairstyleMount(ProjectHairstyleResult { hairstyle }));
        }
        ModelingCommand::HairstyleUnmount => {
            let Some(mut hairstyle) = construction.hairstyle.clone() else {
                return Err(Error::invalid_input(
                    "project carries no hairstyle asset; define one before unmounting it",
                ));
            };
            hairstyle.mounted = false;
            construction.hairstyle = Some(hairstyle.clone());
            return Ok(ModelingResult::HairstyleUnmount(ProjectHairstyleResult { hairstyle }));
        }
        _ => {}
    }
    run_modeling_neutral(document, command)
}

fn run_modeling_neutral(document: &mut MeshDocument, command: &ModelingCommand) -> Result<ModelingResult, Error> {
    match command {
        ModelingCommand::ConstructionDefine { .. }
        | ModelingCommand::ConstructionSetParameter { .. }
        | ModelingCommand::ConstructionSetSelectionSets { .. }
        | ModelingCommand::ConstructionRemoveOperation { .. }
        | ModelingCommand::ConstructionReplaceOperation { .. }
        | ModelingCommand::ConstructionRemove { .. }
        | ModelingCommand::DeformDefine { .. }
        | ModelingCommand::DeformSetValue { .. }
        | ModelingCommand::DeformReset
        | ModelingCommand::HairstyleDefine { .. }
        | ModelingCommand::HairstyleReplace { .. }
        | ModelingCommand::HairstyleMount
        | ModelingCommand::HairstyleUnmount => {
            Err(Error::invalid_input("construction command requires a persistent construction context"))
        }
        ModelingCommand::AddBoxy { name, size } => {
            let id = document.add_definition(name, Mesh::boxy(*size))?;
            Ok(ModelingResult::AddBoxy(definition_result(document, id)?))
        }
        ModelingCommand::AddMesh { name, positions, faces } => {
            let mesh = Mesh::from_indexed(positions, faces)?;
            let id = document.add_definition(name, mesh)?;
            Ok(ModelingResult::AddMesh(definition_result(document, id)?))
        }
        ModelingCommand::Loft { name, sections, closed_profile, cap_ends } => {
            let mesh = Mesh::loft(sections, *closed_profile, *cap_ends)?;
            let id = document.add_definition(name, mesh)?;
            Ok(ModelingResult::Loft(definition_result(document, id)?))
        }
        ModelingCommand::Sweep { name, path, profile, up, scales, twist, cap_ends } => {
            let mesh = Mesh::sweep(path, profile, *up, scales, twist, *cap_ends)?;
            let id = document.add_definition(name, mesh)?;
            Ok(ModelingResult::Sweep(definition_result(document, id)?))
        }
        ModelingCommand::AddTube { name, points, radii, sides, aspect, up, cap_start, cap_end } => {
            let options = media_mesh::surface::TubeOptions {
                sides: sides.unwrap_or(8),
                aspect: aspect.unwrap_or(1.0),
                up: up.unwrap_or([0.0, 0.0, 1.0]),
                cap_start: cap_start.unwrap_or(true),
                cap_end: cap_end.unwrap_or(true),
            };
            let mesh = media_mesh::surface::tube(points, radii, options)?;
            let id = document.add_definition(name, mesh)?;
            Ok(ModelingResult::AddTube(definition_result(document, id)?))
        }
        ModelingCommand::AddProfileGrid { name, profile, rows, angles, closed_u, caps, cap_offset, orient } => {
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
            Ok(ModelingResult::AddProfileGrid(definition_result(document, id)?))
        }
        ModelingCommand::AddEllipsoid { name, center, radii, rows, columns } => {
            let mesh = media_mesh::surface::ellipsoid(*center, *radii, rows.unwrap_or(10), columns.unwrap_or(16))?;
            let id = document.add_definition(name, mesh)?;
            Ok(ModelingResult::AddEllipsoid(definition_result(document, id)?))
        }
        ModelingCommand::AddHairCard { name, definition, card } => {
            let scalp = document.definition_mesh(DefinitionId(*definition))
                .ok_or_else(|| Error::invalid_input("hair card: missing scalp definition"))?;
            let mesh = card.evaluate(scalp)?;
            let id = document.add_definition(name, mesh)?;
            Ok(ModelingResult::AddHairCard(definition_result(document, id)?))
        }
        ModelingCommand::AddStrand { name, p0, p1, p2, p3, steps, width, thickness, taper_start, taper_end, up } => {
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
            Ok(ModelingResult::AddStrand(definition_result(document, id)?))
        }
        ModelingCommand::AddBezierTube { name, p0, p1, p2, p3, steps, radii, sides, aspect, up, cap_start, cap_end } => {
            let options = media_mesh::surface::TubeOptions {
                sides: sides.unwrap_or(8),
                aspect: aspect.unwrap_or(1.0),
                up: up.unwrap_or([0.0, 0.0, 1.0]),
                cap_start: cap_start.unwrap_or(true),
                cap_end: cap_end.unwrap_or(true),
            };
            let (mesh, samples) = media_mesh::surface::bezier_tube([*p0, *p1, *p2, *p3], *steps, radii, options)?;
            let id = document.add_definition(name, mesh)?;
            Ok(ModelingResult::AddBezierTube(BezierTubeResult { definition: id.0, preview: preview(document, id)?, samples }))
        }
        ModelingCommand::AddRuledPatch { name, leading, trailing, rows, columns, billow, ramp, flip } => {
            let options = media_mesh::surface::RuledPatchOptions {
                rows: *rows,
                columns: *columns,
                billow: billow.unwrap_or([0.0; 3]),
                ramp: ramp.unwrap_or(1.0),
                flip: flip.unwrap_or(false),
            };
            let mesh = media_mesh::surface::ruled_patch(leading, trailing, options)?;
            let id = document.add_definition(name, mesh)?;
            Ok(ModelingResult::AddRuledPatch(definition_result(document, id)?))
        }
        ModelingCommand::AddEllipsoidPatch { name, center, radii, cone_angle, rings, segments } => {
            let mesh = media_mesh::surface::ellipsoid_patch(*center, *radii, *cone_angle, *rings, *segments)?;
            let id = document.add_definition(name, mesh)?;
            Ok(ModelingResult::AddEllipsoidPatch(definition_result(document, id)?))
        }
        ModelingCommand::AddEllipsoidShell {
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
            Ok(ModelingResult::AddEllipsoidShell(definition_result(document, id)?))
        }
        ModelingCommand::Bridge { definition, a, b } => {
            let id = DefinitionId(*definition);
            let mut mesh = document
                .definition_mesh(id)
                .ok_or_else(|| Error::invalid_input(format!("no definition {}", id.0)))?
                .clone();
            let a: Vec<VertexId> = a.iter().copied().map(VertexId).collect();
            let b: Vec<VertexId> = b.iter().copied().map(VertexId).collect();
            let _ = mesh.bridge(&a, &b)?;
            document.set_definition_mesh(id, mesh)?;
            Ok(ModelingResult::Bridge(definition_result(document, id)?))
        }
        ModelingCommand::MarkSeams { definition, edges, edges_of } => {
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
            Ok(ModelingResult::MarkSeams(SeamResult { definition: id.0, seams: edges.len(), preview: preview(document, id)? }))
        }
        ModelingCommand::Unwrap { definition, padding, resolution } => {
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
            Ok(ModelingResult::Unwrap(UnwrapResult {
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
        ModelingCommand::SetUvs { definition, samples } => {
            let id = DefinitionId(*definition);
            let mut mesh = document
                .definition_mesh(id)
                .ok_or_else(|| Error::invalid_input(format!("no definition {}", id.0)))?
                .clone();
            let samples: Vec<CornerUv> =
                samples.iter().map(|sample| CornerUv { face: FaceId(sample.face), corner: sample.corner, uv: sample.uv }).collect();
            mesh.set_corner_uvs(&samples)?;
            document.set_definition_mesh(id, mesh)?;
            Ok(ModelingResult::SetUvs(UvWriteResult { definition: id.0, corners: samples.len(), preview: preview(document, id)? }))
        }
        ModelingCommand::ClearUvs { definition } => {
            let id = DefinitionId(*definition);
            let mut mesh = document
                .definition_mesh(id)
                .ok_or_else(|| Error::invalid_input(format!("no definition {}", id.0)))?
                .clone();
            mesh.clear_corner_uvs();
            document.set_definition_mesh(id, mesh)?;
            Ok(ModelingResult::ClearUvs(definition_result(document, id)?))
        }
        ModelingCommand::SetWeights { definition, weights } => {
            let id = DefinitionId(*definition);
            document.set_weights(id, weights.clone())?;
            Ok(ModelingResult::SetWeights(WeightedResult {
                definition: id.0,
                weighted: document.weights(id).len(),
                preview: preview(document, id)?,
            }))
        }
        ModelingCommand::ClearWeights { definition } => {
            let id = DefinitionId(*definition);
            document.clear_weights(id)?;
            Ok(ModelingResult::ClearWeights(WeightedResult { definition: id.0, weighted: 0, preview: preview(document, id)? }))
        }
        ModelingCommand::PaintWeights { definition, joint, point, radius, weight } => {
            let id = DefinitionId(*definition);
            let painted = document.paint_weights(id, *joint, *point, *radius, *weight)?;
            Ok(ModelingResult::PaintWeights(PaintedWeightsResult { definition: id.0, painted, preview: preview(document, id)? }))
        }
        ModelingCommand::MorphAdd { definition, morph } => {
            let id = DefinitionId(*definition);
            let index = document.add_morph(id, morph.clone())?;
            Ok(ModelingResult::MorphAdd(MorphAddResult { definition: id.0, index, preview: preview(document, id)? }))
        }
        ModelingCommand::MorphWeight { definition, name, weight } => {
            let id = DefinitionId(*definition);
            let weight = document.set_morph_weight(id, name, *weight)?;
            Ok(ModelingResult::MorphWeight(MorphWeightResult { definition: id.0, weight, preview: preview(document, id)? }))
        }
        ModelingCommand::MorphRemove { definition, name } => {
            let id = DefinitionId(*definition);
            let removed = document.remove_morph(id, name)?;
            Ok(ModelingResult::MorphRemove(MorphRemoveResult { definition: id.0, name: removed.name, preview: preview(document, id)? }))
        }
        ModelingCommand::ModifierAdd { definition, modifier } => {
            let id = DefinitionId(*definition);
            let index = document.add_modifier(id, modifier.clone())?;
            Ok(ModelingResult::ModifierAdd(ModifierAddResult {
                definition: id.0,
                index,
                modifiers: modifier_count(document, id),
                preview: preview(document, id)?,
            }))
        }
        ModelingCommand::ModifierRemove { definition, index } => {
            let id = DefinitionId(*definition);
            let removed = document.remove_modifier(id, *index)?;
            Ok(ModelingResult::ModifierRemove(ModifierRemoveResult {
                definition: id.0,
                removed: removed.kind().to_owned(),
                modifiers: modifier_count(document, id),
                preview: preview(document, id)?,
            }))
        }
        ModelingCommand::ModifierUpdate { definition, index, modifier } => {
            let id = DefinitionId(*definition);
            document.update_modifier(id, *index, modifier.clone())?;
            Ok(ModelingResult::ModifierUpdate(ModifierUpdateResult {
                definition: id.0,
                index: *index,
                modifiers: modifier_count(document, id),
                preview: preview(document, id)?,
            }))
        }
        ModelingCommand::ModifierReorder { definition, from, to } => {
            let id = DefinitionId(*definition);
            document.reorder_modifier(id, *from, *to)?;
            Ok(ModelingResult::ModifierReorder(ModifierReorderResult {
                definition: id.0,
                from: *from,
                to: *to,
                preview: preview(document, id)?,
            }))
        }
        ModelingCommand::ModifierApply { definition, index } => {
            let id = DefinitionId(*definition);
            document.apply_modifier(id, *index)?;
            Ok(ModelingResult::ModifierApply(ModifierApplyResult {
                definition: id.0,
                modifiers: modifier_count(document, id),
                preview: preview(document, id)?,
            }))
        }
        ModelingCommand::Place { name, definition, transform } => {
            let transform = transform.affine()?;
            let id = document.add_object(name, DefinitionId(*definition), transform)?;
            Ok(ModelingResult::Place(PlacementResult { object: id.0, world_bounds: bounds_of_opt(document.object_world_bounds(id)) }))
        }
        ModelingCommand::TransformObject { object, transform } => {
            let id = ObjectId(*object);
            document.set_object_transform(id, transform.affine()?)?;
            Ok(ModelingResult::TransformObject(PlacementResult {
                object: id.0,
                world_bounds: bounds_of_opt(document.object_world_bounds(id)),
            }))
        }
        ModelingCommand::ShowObject { object, visible } => {
            let id = ObjectId(*object);
            document.set_object_visible(id, *visible)?;
            Ok(ModelingResult::ShowObject(ShowObjectResult { object: id.0, visible: *visible }))
        }
        ModelingCommand::Extrude { definition, point, distance, tolerance } => {
            let (mesh, face) = face_of(document, *definition, *point, *tolerance)?;
            let edited = mesh.extrude_faces(&[face], *distance)?;
            let id = DefinitionId(*definition);
            document.set_definition_mesh(id, edited)?;
            Ok(ModelingResult::Extrude(FaceEditResult { definition: id.0, face: face.0, preview: preview(document, id)? }))
        }
        ModelingCommand::Inset { definition, point, amount, tolerance } => {
            let (mesh, face) = face_of(document, *definition, *point, *tolerance)?;
            let edited = mesh.inset_face(face, *amount)?;
            let id = DefinitionId(*definition);
            document.set_definition_mesh(id, edited)?;
            Ok(ModelingResult::Inset(FaceEditResult { definition: id.0, face: face.0, preview: preview(document, id)? }))
        }
        ModelingCommand::Mirror { definition, axis, tolerance } => {
            let id = DefinitionId(*definition);
            let mesh = mesh_of(document, id)?.clone();
            let mirrored = mesh.mirror(*axis, tolerance.unwrap_or(DEFAULT_TOLERANCE))?;
            document.set_definition_mesh(id, mirrored)?;
            Ok(ModelingResult::Mirror(definition_result(document, id)?))
        }
        ModelingCommand::Weld { definition, tolerance } => {
            let id = DefinitionId(*definition);
            let mesh = mesh_of(document, id)?.clone();
            let welded = mesh.weld(*tolerance);
            document.set_definition_mesh(id, welded)?;
            Ok(ModelingResult::Weld(definition_result(document, id)?))
        }
        ModelingCommand::AddMaterial { name, color } => {
            let slot = document.add_material(name, color)?;
            Ok(ModelingResult::AddMaterial(MaterialResult { slot, name: name.clone(), color: color.clone() }))
        }
        ModelingCommand::MaterialUpdate { slot, color, metallic_factor, roughness_factor, normal_scale } => {
            let (old_metallic, old_roughness, old_normal) = match document.materials().get(usize::from(*slot)) {
                Some(existing) => (existing.metallic_factor, existing.roughness_factor, existing.normal_scale),
                None => (None, None, None),
            };
            document.set_material_pbr_factors(
                *slot,
                (*metallic_factor).or(old_metallic),
                (*roughness_factor).or(old_roughness),
                (*normal_scale).or(old_normal),
            )?;
            if let Some(color) = color {
                document.update_material(*slot, color)?;
            }
            let entry = document.materials().get(usize::from(*slot));
            let name = entry.map_or_else(String::new, |material| material.name.clone());
            let color = entry.map_or_else(String::new, |material| material.color.clone());
            Ok(ModelingResult::MaterialUpdate(MaterialResult { slot: *slot, name, color }))
        }
        ModelingCommand::TextureAdd { name, media_type, data } => {
            let bytes = media_mesh::base64::decode(data)
                .map_err(|error| Error::invalid_input(format!("texture `{name}`: {error}")))?;
            let media_type = media_type.clone().unwrap_or_else(|| "image/png".to_owned());
            let texture = document.add_texture(name, &media_type, bytes)?;
            let bytes = document.textures().get(texture as usize).map_or(0, |entry| entry.bytes.len());
            Ok(ModelingResult::TextureAdd(TextureAddResult { texture, name: name.clone(), bytes }))
        }
        ModelingCommand::TextureAssign { slot, texture, usage } => {
            document.assign_texture_usage(*slot, *texture, *usage)?;
            Ok(ModelingResult::TextureAssign(TextureAssignResult { slot: *slot, texture: *texture, usage: *usage }))
        }
        ModelingCommand::RecordModel { record } => {
            document.upsert_model(record.clone())?;
            Ok(ModelingResult::RecordModel(RecordModelResult { path: record.path.clone(), models: document.models().len() }))
        }
        ModelingCommand::ForgetModel { path } => {
            let removed = document.remove_model(path);
            Ok(ModelingResult::ForgetModel(ForgetModelResult { path: path.clone(), removed, models: document.models().len() }))
        }
        ModelingCommand::AttachModel { child, host, port, capability, version, offset } => {
            let attached = crate::model::attach_model(
                document,
                child,
                host,
                port,
                capability.as_deref(),
                *version,
                *offset,
            )?;
            Ok(ModelingResult::AttachModel(AttachModelResult {
                child: attached.child,
                host: attached.host,
                port: attached.port,
                capability: attached.capability,
                version: attached.version,
            }))
        }
        ModelingCommand::DetachModel { path } => {
            crate::model::detach_model(document, path)?;
            Ok(ModelingResult::DetachModel(DetachModelResult { path: path.clone(), detached: true }))
        }
        ModelingCommand::SetModelRoot { path, transform } => {
            crate::model::set_model_root(document, path, *transform)?;
            Ok(ModelingResult::SetModelRoot(ModelPathResult { path: path.clone() }))
        }
        ModelingCommand::SetModelPort { path, port, capability, version } => {
            crate::model::set_model_port(document, path, port, capability, *version)?;
            Ok(ModelingResult::SetModelPort(ModelPathResult { path: path.clone() }))
        }
        ModelingCommand::RemoveObject { object } => {
            let removed = document.remove_object(ObjectId(*object))?;
            Ok(ModelingResult::RemoveObject(RemoveObjectResult { object: removed.id.0, name: removed.name }))
        }
        ModelingCommand::RemoveDefinition { definition } => {
            let removed = document.remove_definition(DefinitionId(*definition))?;
            Ok(ModelingResult::RemoveDefinition(RemoveDefinitionResult { definition: removed.id.0, name: removed.name }))
        }
        ModelingCommand::OverrideMaterial { object, slot, material } => {
            let id = ObjectId(*object);
            let material = document.set_material_override(id, *slot, *material)?;
            Ok(ModelingResult::OverrideMaterial(OverrideMaterialResult { object: id.0, slot: *slot, material }))
        }
        ModelingCommand::AssignMaterial { definition, point, by, slot, tolerance } => {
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
            Ok(ModelingResult::AssignMaterial(AssignMaterialResult {
                definition: id.0,
                face: ids.first().copied(),
                faces: ids,
                slot: *slot,
            }))
        }
        ModelingCommand::SelectFaces { definition, by } => {
            let mesh = mesh_of(document, DefinitionId(*definition))?;
            let faces = mesh.select_faces(by)?;
            Ok(ModelingResult::SelectFaces(SelectionResult {
                definition: *definition,
                faces: faces.iter().map(|face| face.0).collect(),
            }))
        }
        ModelingCommand::GroupFaces { definition, name, by } => {
            let id = DefinitionId(*definition);
            let mesh = mesh_of(document, id)?;
            let faces = mesh.select_faces(by)?;
            let mut edited = mesh.clone();
            edited.set_face_group(name, &faces)?;
            document.set_definition_mesh(id, edited)?;
            Ok(ModelingResult::GroupFaces(GroupFacesResult {
                definition: id.0,
                name: name.clone(),
                faces: faces.iter().map(|face| face.0).collect(),
                preview: preview(document, id)?,
            }))
        }
        ModelingCommand::UngroupFaces { definition, name } => {
            let id = DefinitionId(*definition);
            let mesh = mesh_of(document, id)?;
            let mut edited = mesh.clone();
            let removed = edited.remove_face_group(name);
            document.set_definition_mesh(id, edited)?;
            Ok(ModelingResult::UngroupFaces(UngroupFacesResult { definition: id.0, name: name.clone(), removed }))
        }
        ModelingCommand::WorldPoint { object, point } => {
            let id = ObjectId(*object);
            let point = document
                .object_world_point(id, *point)
                .ok_or_else(|| Error::invalid_input(format!("no object {}", id.0)))?;
            Ok(ModelingResult::WorldPoint(WorldPointResult { object: id.0, point }))
        }
        ModelingCommand::MoveVertices { definition, vertices, delta, moves } => {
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
            Ok(ModelingResult::MoveVertices(MovedVerticesResult { definition: id.0, moved: moves.len(), preview: preview(document, id)? }))
        }
        ModelingCommand::SmoothVertices { definition, vertices, iterations, strength } => {
            let id = DefinitionId(*definition);
            let strength = strength.unwrap_or(0.5);
            let iterations = iterations.unwrap_or(1);
            let mut mesh = mesh_of(document, id)?.clone();
            let selected: BTreeSet<u32> = vertices.iter().copied().collect();
            let ids: Vec<VertexId> = selected.iter().copied().map(VertexId).collect();
            mesh.smooth_vertices(&ids, strength, iterations)?;
            document.set_definition_mesh(id, mesh)?;
            Ok(ModelingResult::SmoothVertices(SmoothedVerticesResult {
                definition: id.0,
                smoothed: selected.len(),
                iterations,
                preview: preview(document, id)?,
            }))
        }
        ModelingCommand::DeleteVertices { definition, vertices } => {
            let id = DefinitionId(*definition);
            let mut mesh = mesh_of(document, id)?.clone();
            for vertex in vertices {
                mesh.remove_vertex(VertexId(*vertex))?;
            }
            // A topology change that drops a vertex still referenced by a
            // binding or a shape key is refused whole by the definition check.
            document.set_definition_mesh(id, mesh)?;
            Ok(ModelingResult::DeleteVertices(DeletedVerticesResult {
                definition: id.0,
                deleted: vertices.len(),
                preview: preview(document, id)?,
            }))
        }
        ModelingCommand::Bevel { definition, width, segments, edges, edges_of } => {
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
            Ok(ModelingResult::Bevel(BevelResult { definition: id.0, edges: count, preview: preview(document, id)? }))
        }
        ModelingCommand::SculptField { definition, fields } => {
            let id = DefinitionId(*definition);
            let mut mesh = mesh_of(document, id)?.clone();
            let layers = media_mesh::field::apply_fields(&mut mesh, fields)?;
            document.set_definition_mesh(id, mesh)?;
            let affected = layers.iter().map(|layer| layer.affected).sum::<usize>();
            let layers = layers
                .iter()
                .map(|layer| ShapeFieldLayer { affected: layer.affected, max_displacement: layer.max_displacement })
                .collect();
            Ok(ModelingResult::SculptField(SculptFieldResult { definition: id.0, affected, layers, preview: preview(document, id)? }))
        }
        ModelingCommand::MorphFieldAdd { definition, name, weight, fields } => {
            let id = DefinitionId(*definition);
            let mesh = mesh_of(document, id)?;
            let morph = media_mesh::field::morph_from_fields(mesh, name, weight.unwrap_or(0.0), fields)?;
            let offsets = morph.offsets.len();
            let index = document.add_morph(id, morph)?;
            Ok(ModelingResult::MorphFieldAdd(MorphBakeResult { definition: id.0, index, offsets, preview: preview(document, id)? }))
        }
        ModelingCommand::AutoWeights { definition, segments, bias, power, max_influences, threshold, max_distance, locked } => {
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
                max_influences: max_influences.map(|value| value as usize).unwrap_or(media_mesh::MAX_AUTO_INFLUENCES),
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
            Ok(ModelingResult::AutoWeights(AutoWeightsResult {
                definition: id.0,
                bound,
                unbound,
                locked: locked_count,
                trimmed,
                preview: preview(document, id)?,
            }))
        }
        ModelingCommand::MorphRotateAdd { definition, name, pivot, axis, degrees, weight, mask } => {
            let id = DefinitionId(*definition);
            let mesh = mesh_of(document, id)?;
            let mask = mask.clone().unwrap_or(media_mesh::FieldMask::All);
            let morph = media_mesh::field::morph_rotation(mesh, name, weight.unwrap_or(0.0), *pivot, *axis, *degrees, &mask)?;
            let offsets = morph.offsets.len();
            let index = document.add_morph(id, morph)?;
            Ok(ModelingResult::MorphRotateAdd(MorphBakeResult { definition: id.0, index, offsets, preview: preview(document, id)? }))
        }
        _ => Err(Error::invalid_input("styling command requires a styled document context")),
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
pub fn merged(document: &MeshDocument) -> Result<Mesh, Error> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{ModelingCommand, ModelingResult};
    use open3d_document::{diff_typed, new_document};
    use open3d_document::change::{definition_reason_name, object_reason_name};
    use open3d_types::Trs;
    use serde_json::{json, Value};

    #[derive(Debug)]
    struct Applied {
        document: String,
        results: Vec<ModelingResult>,
        revision: u32,
        changes: media_mesh::ChangeSet,
    }

    fn try_apply(document: &str, commands: &[ModelingCommand], base: Option<u32>) -> Result<Applied, Error> {
        let mut document = decode_document(document)?;
        let before = document.clone();
        document.begin_edit(base)?;
        let mut results = Vec::with_capacity(commands.len());
        for (index, command) in commands.iter().enumerate() {
            let result = run_modeling(&mut document, command).map_err(|error| error.with_context("command", index.to_string()))?;
            results.push(result);
        }
        document.validate()?;
        let changes = document.changes_since(&before);
        let revision = document.revision;
        let text = document.to_json()?;
        Ok(Applied { document: text, results, revision, changes })
    }

    fn run(document: &str, commands: &[ModelingCommand]) -> Applied {
        try_apply(document, commands, None).expect("the batch applies")
    }

    fn boxed() -> String {
        let empty = new_document().expect("new");
        run(&empty, &[ModelingCommand::AddBoxy { name: "crate".into(), size: [100.0, 100.0, 100.0] }]).document
    }

    fn definition_reasons(change: &media_mesh::DefinitionChange) -> Vec<&'static str> {
        change.reasons.iter().map(|reason| definition_reason_name(*reason)).collect()
    }

    fn object_reasons(change: &media_mesh::ObjectChange) -> Vec<&'static str> {
        change.reasons.iter().map(|reason| object_reason_name(*reason)).collect()
    }

    #[test]
    fn a_batch_edits_the_document_and_reports_what_it_created() {
        let empty = new_document().expect("new");
        let applied = run(
            &empty,
            &[
                ModelingCommand::AddBoxy { name: "crate".into(), size: [100.0, 100.0, 100.0] },
                ModelingCommand::Place { name: "crate-a".into(), definition: 0, transform: Trs::default() },
                ModelingCommand::Place {
                    name: "crate-b".into(),
                    definition: 0,
                    transform: Trs { translation: [300.0, 0.0, 0.0], ..Trs::default() },
                },
                ModelingCommand::ShowObject { object: 1, visible: false },
            ],
        );
        let ModelingResult::AddBoxy(boxy) = &applied.results[0]
        else {
            panic!("boxy result");
        };
        assert_eq!(boxy.preview.faces, 6);
        let ModelingResult::Place(first) = &applied.results[1]
        else {
            panic!("place result");
        };
        assert_eq!(first.object, 0);
        let ModelingResult::Place(second) = &applied.results[2]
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
        let failed = try_apply(
            &document,
            &[ModelingCommand::Extrude { definition: 0, point: [0.0, 500.0, 0.0], distance: 10.0, tolerance: None }],
            None,
        );
        assert!(failed.is_err(), "a point off the mesh is refused: {failed:?}");
        assert_eq!(document, before);
    }

    #[test]
    fn conflicting_arguments_are_refused_and_leave_the_document_untouched() {
        let document = boxed();
        let error = try_apply(
            &document,
            &[ModelingCommand::AssignMaterial {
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
        let applied = run(&document, &[ModelingCommand::AddMaterial { name: "brass".into(), color: "#cc9933".into() }]);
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
        let added = run(&document, &[ModelingCommand::AddMaterial { name: "brass".into(), color: "#cc9933".into() }]);
        let slot = match &added.results[0] {
            ModelingResult::AddMaterial(result) => result.slot,
            other => panic!("unexpected result {other:?}"),
        };
        let updated = run(&added.document, &[ModelingCommand::MaterialUpdate { slot, color: Some("#336699".into()), metallic_factor: None, roughness_factor: None, normal_scale: None }]);
        match &updated.results[0] {
            ModelingResult::MaterialUpdate(result) => {
                assert_eq!(result.slot, slot);
                assert_eq!(result.name, "brass");
                assert_eq!(result.color, "#336699");
            }
            other => panic!("unexpected result {other:?}"),
        }
        let summary = summary_typed(&updated.document).expect("summary");
        assert_eq!(summary.counts.materials, 2, "updating keeps the existing slot");
        assert!(summary.materials.iter().any(|material| material.name == "brass" && material.color == "#336699"));
        let refused = try_apply(&updated.document, &[ModelingCommand::MaterialUpdate { slot: 9, color: Some("#112233".into()), metallic_factor: None, roughness_factor: None, normal_scale: None }], None);
        assert!(refused.is_err(), "an unknown slot is refused");
    }

    #[test]
    fn an_edit_based_on_an_old_revision_is_refused() {
        let document = boxed();
        let revision = summary_typed(&document).expect("summary").revision;
        assert_eq!(revision, 1, "the box batch already moved the revision");
        let error = try_apply(
            &document,
            &[ModelingCommand::AddMaterial { name: "brass".into(), color: "#cc9933".into() }],
            Some(0),
        )
        .expect_err("an edit based on revision 0 is stale");
        assert_eq!(error.code(), "stale_revision");
        assert!(error.message.contains("revision 1"), "{}", error.message);
        let accepted = try_apply(
            &document,
            &[ModelingCommand::AddMaterial { name: "brass".into(), color: "#cc9933".into() }],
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
                ModelingCommand::Place { name: "crate-a".into(), definition: 0, transform: Trs::default() },
                ModelingCommand::Place {
                    name: "crate-b".into(),
                    definition: 0,
                    transform: Trs { translation: [300.0, 0.0, 0.0], ..Trs::default() },
                },
            ],
        );
        assert_eq!(placed.changes.affected, vec![0, 1]);
        assert_eq!(object_reasons(&placed.changes.objects[0]), vec!["added"]);
        let moved = try_apply(
            &placed.document,
            &[ModelingCommand::TransformObject {
                object: 0,
                transform: Trs { translation: [0.0, 0.0, 150.0], ..Trs::default() },
            }],
            Some(2),
        )
        .expect("move");
        assert!(moved.changes.definitions.is_empty());
        assert_eq!(object_reasons(&moved.changes.objects[0]), vec!["transform"]);
        assert_eq!(moved.changes.affected, vec![0]);
        let bevelled = try_apply(
            &moved.document,
            &[ModelingCommand::ModifierAdd {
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
    fn a_loft_arrives_closed_and_a_bridge_refuses_uneven_rings() {
        let empty = new_document().expect("new");
        let loft = ModelingCommand::Loft {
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
        let ModelingResult::Loft(result) = &applied.results[0]
        else {
            panic!("loft result");
        };
        assert_eq!(result.preview.faces, 10, "eight bands and two caps");
        let report = diagnose_typed(&applied.document, &DiagnoseOptions::default()).expect("diagnose");
        assert!(report.closed, "a capped loft is a closed body");
        let error =
            try_apply(&applied.document, &[ModelingCommand::Bridge { definition: 0, a: vec![0, 1, 2, 3], b: vec![4, 5, 6] }], None)
                .expect_err("uneven rings");
        assert!(error.message.contains("same length"), "{}", error.message);
        let sweep = ModelingCommand::Sweep {
            name: "horn".into(),
            path: vec![[0.0, 0.0, 0.0], [0.0, 40.0, 0.0], [0.0, 80.0, 0.0]],
            profile: vec![[-5.0, -5.0], [-5.0, 5.0], [5.0, 5.0], [5.0, -5.0]],
            up: [0.0, 0.0, 1.0],
            scales: vec![1.0, 0.5, 0.2],
            twist: Vec::new(),
            cap_ends: true,
        };
        let swept = run(&applied.document, &[sweep]);
        let ModelingResult::Sweep(result) = &swept.results[0]
        else {
            panic!("sweep result");
        };
        assert_eq!(result.preview.name, "horn");
        assert_eq!(result.preview.faces, 10, "two bands of four and two caps");
    }

    #[test]
    fn a_bad_uv_sample_leaves_the_definition_untouched() {
        let empty = new_document().expect("new");
        let applied = run(&empty, &[ModelingCommand::AddBoxy { name: "crate".into(), size: [10.0, 10.0, 10.0] }]);
        let error = try_apply(
            &applied.document,
            &[ModelingCommand::SetUvs {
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
    fn a_modifier_that_cannot_evaluate_is_refused_whole() {
        let empty = new_document().expect("new");
        let boxed = run(&empty, &[ModelingCommand::AddBoxy { name: "crate".into(), size: [10.0, 10.0, 10.0] }]).document;
        let error = try_apply(
            &boxed,
            &[ModelingCommand::ModifierAdd { definition: 0, modifier: media_mesh::Modifier::Subdivide { levels: 4 } }],
            None,
        )
        .expect_err("four levels is too many");
        assert!(error.message.contains("levels"), "{}", error.message);
        assert_eq!(summary_typed(&boxed).expect("summary").previews[0].modifiers, 0, "the refused layer was not kept");
    }
}
