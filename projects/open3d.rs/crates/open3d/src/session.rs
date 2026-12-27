//! Resident project session: one live document with atomic transactions,
//! undo/redo history, pinned snapshots and close invalidation.
//!
//! The session decodes document text only on [`Project::open`] and encodes it
//! only on [`Project::save`]. Edits, reads, renders, picks, evaluations and
//! checks all consume the resident document or an immutable snapshot, so no
//! frame path parses project JSON.

use std::cell::Cell;

use media_mesh::ChangeSet;
use media_types::Error;
use open3d_document::{DocumentSession, Snapshot};
use open3d_viewport::{Camera, RenderClip, RenderPose, ReviewOptions, StyledEvaluation, TextureUsage};

use crate::batch::{Command, CommandResult};
use crate::doc::{
    CheckOptions, DiagnoseOptions, DiagnoseResult, DocumentSummaryResult, EvaluateOptions, EvaluationResult, ExportObjRequest, GlbExport,
    GlbOptions, StaticExport, StaticExportFormat, VerticesResult,
};
use crate::review::{PickRequest, PickResult, RenderRequest, RenderResult};

/// Outcome of one accepted session batch, without re-encoding the document.
#[derive(Debug, Clone)]
pub struct SessionApplyResult {
    /// One typed answer per command, in command order.
    pub results: Vec<CommandResult>,
    /// Revision the batch produced.
    pub revision: u32,
    /// Full invalidation set relative to the previous revision.
    pub changes: ChangeSet,
}

/// Outcome of one undo or redo step.
#[derive(Debug, Clone)]
pub struct SessionStep {
    /// Revision the step produced.
    pub revision: u32,
    /// Full invalidation set relative to the previous revision.
    pub changes: ChangeSet,
}


/// Session identity and revision summary fixed by an observation ticket.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectObservation {
    /// 会话当前修订。
    pub revision: u32,
    /// 票据固定的修订。
    pub ticket_revision: u32,
    /// 已通过校验的票据。
    pub ticket: crate::doc::ObservationTicket,
}

/// Identity of the geometry/pose/clip part of one evaluated frame.
///
/// The resident evaluator output that does not depend on the key light: the
/// Boost visibility frame (depth, object id, material, normal, uv, tangent,
/// coverage) plus the baked subject. The light direction, ambient, background
/// and requested pass set are shade options and are deliberately **not** part
/// of this key, so a hot relight reuses the retained frame instead of running
/// the visibility evaluator again. Any edit, undo, redo, pose or topology change
/// moves the revision and misses the key.

#[derive(Debug, Clone, PartialEq)]
struct GeometryKey {
    revision: u32,
    camera: Camera,
    width: u32,
    height: u32,
    pose: Option<RenderPose>,
    clip: Option<RenderClip>,
}

struct CachedFrame {
    geom: GeometryKey,
    evaluation: StyledEvaluation,
}

/// One live editing session over one project document.
pub struct Project {
    session: DocumentSession,
    /// Last evaluated frame, retained so repeated identical hot picks and
    /// relights skip the visibility evaluator a second time.
    cache: std::cell::RefCell<Option<CachedFrame>>,
    /// Number of Boost visibility evaluations actually run; test-only evidence
    /// that a repeated hot pick / relight does not re-evaluate.
    evaluations: Cell<u32>,
}

impl Project {
    /// Creates a new project: one neutral material, no geometry, empty history.
    #[must_use]
    pub fn new() -> Self {
        Self { session: DocumentSession::new(), cache: std::cell::RefCell::new(None), evaluations: Cell::new(0) }
    }

    /// Opens saved document text; explicit file input decodes here once.
    ///
    /// # Errors
    /// Malformed or unknown documents are refused by the codec.
    pub fn open(text: &str) -> Result<Self, Error> {
        Ok(Self { session: DocumentSession::open(text)?, cache: std::cell::RefCell::new(None), evaluations: Cell::new(0) })
    }

    /// Drops the retained evaluated frame after any mutation, so a later render
    /// or pick cannot read a frame evaluated against an older revision.
    fn invalidate_cache(&mut self) {
        *self.cache.borrow_mut() = None;
    }

    /// Number of visibility evaluations run through this session; test-only.
    #[must_use]
    pub fn evaluation_count(&self) -> u32 {
        self.evaluations.get()
    }

    /// Resident texture usage of the retained frame: decode / upload / readback
    /// counts and decoded RGBA payload bytes. Empty while no frame is retained.
    #[must_use]
    pub fn texture_usage(&self) -> TextureUsage {
        self.cache
            .borrow()
            .as_ref()
            .map(|entry| entry.evaluation.texture_usage())
            .unwrap_or_default()
    }

    /// Current revision.
    ///
    /// # Errors
    /// Refused as `closed` after [`Project::close`].
    pub fn revision(&self) -> Result<u32, Error> {
        self.session.revision()
    }

    /// Whether an undo step is available.
    ///
    /// # Errors
    /// Refused as `closed` after close.
    pub fn can_undo(&self) -> Result<bool, Error> {
        self.session.can_undo()
    }

    /// Whether a redo step is available.
    ///
    /// # Errors
    /// Refused as `closed` after close.
    pub fn can_redo(&self) -> Result<bool, Error> {
        self.session.can_redo()
    }

    /// Pins the current revision; the project may keep editing afterwards.
    ///
    /// # Errors
    /// Refused as `closed` after close.
    pub fn snapshot(&self) -> Result<Snapshot, Error> {
        self.session.snapshot()
    }

    /// Applies one typed batch atomically as a single history step.
    ///
    /// A stale base, a refused command or a failed final validation leaves the
    /// revision, resident document, snapshots and history untouched.
    ///
    /// # Errors
    /// `closed` after close, `stale_revision` for a stale base, or the failed
    /// command's own diagnostic with its command index.
    pub fn apply(&mut self, commands: &[Command], base: Option<u32>) -> Result<SessionApplyResult, Error> {
        let commit = self.session.transact_styled(base, |document, styling| {
            let mut results = Vec::with_capacity(commands.len());
            for (index, command) in commands.iter().enumerate() {
                let result = crate::batch::execute(document, styling, command)
                    .map_err(|error| error.with_context("command", index.to_string()))?;
                results.push(result);
            }
            open3d_modeling::model::validate_models(document)?;
            Ok(results)
        })?;
        self.invalidate_cache();
        Ok(SessionApplyResult { results: commit.result, revision: commit.revision, changes: commit.changes })
    }

    /// Steps back one accepted batch and claims a newer revision.
    ///
    /// # Errors
    /// `closed` after close, `stale_revision` for a stale base, or
    /// `invalid_input` when there is no batch to undo.
    pub fn undo(&mut self, base: Option<u32>) -> Result<SessionStep, Error> {
        let commit = self.session.undo(base)?;
        self.invalidate_cache();
        Ok(SessionStep { revision: commit.revision, changes: commit.changes })
    }

    /// Steps forward one undone batch and claims a newer revision.
    ///
    /// # Errors
    /// `closed` after close, `stale_revision` for a stale base, or
    /// `invalid_input` when there is no undone batch.
    pub fn redo(&mut self, base: Option<u32>) -> Result<SessionStep, Error> {
        let commit = self.session.redo(base)?;
        self.invalidate_cache();
        Ok(SessionStep { revision: commit.revision, changes: commit.changes })
    }

    /// Evaluates and renders the resident revision through one camera.
    ///
    /// A repeated request whose revision, camera, size, pose and clip match the
    /// retained frame reuses that frame and does not run the visibility
    /// evaluator again; only the shade options (light, ambient, pass set) are
    /// re-applied. Any edit, undo, redo, pose or topology change moves the
    /// revision and misses the retained frame.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the renderer's diagnostic.
    pub fn render(&self, request: &RenderRequest) -> Result<RenderResult, Error> {
        let snapshot = self.session.snapshot()?;
        let (document, styling) = snapshot.read_styled()?;
        let geom = GeometryKey {
            revision: snapshot.revision(),
            camera: request.camera,
            width: request.width,
            height: request.height,
            pose: request.pose.clone(),
            clip: request.clip.clone(),
        };
        let mut cache = self.cache.borrow_mut();
        if cache.as_ref().is_none_or(|entry| entry.geom != geom) {
            let evaluation = open3d_viewport::evaluate_styled(
                document,
                styling,
                &request.camera,
                request.width,
                request.height,
                request.pose.as_ref(),
                request.clip.as_ref(),
                &request.options,
            )?;
            self.evaluations.set(self.evaluations.get() + 1);
            *cache = Some(CachedFrame { geom, evaluation });
        }
        let entry = cache.as_ref().expect("the cache holds the evaluation");
        open3d_viewport::render_evaluation(&entry.evaluation, styling, request)
    }

    /// Picks the frontmost surface at one pixel of the resident revision.
    ///
    /// A repeated identical pick reuses the retained frame and does not run the
    /// visibility evaluator again.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the picker's diagnostic.
    pub fn pick(&self, request: &PickRequest) -> Result<PickResult, Error> {
        let snapshot = self.session.snapshot()?;
        let (document, styling) = snapshot.read_styled()?;
        let geom = GeometryKey {
            revision: snapshot.revision(),
            camera: request.camera,
            width: request.width,
            height: request.height,
            pose: request.pose.clone(),
            clip: request.clip.clone(),
        };
        let mut cache = self.cache.borrow_mut();
        if cache.as_ref().is_none_or(|entry| entry.geom != geom) {
            let evaluation = open3d_viewport::evaluate_styled(
                document,
                styling,
                &request.camera,
                request.width,
                request.height,
                request.pose.as_ref(),
                request.clip.as_ref(),
                &ReviewOptions::default(),
            )?;
            self.evaluations.set(self.evaluations.get() + 1);
            *cache = Some(CachedFrame { geom, evaluation });
        }
        let entry = cache.as_ref().expect("the cache holds the evaluation");
        open3d_viewport::pick_evaluation(&entry.evaluation, request)
    }

    /// Evaluates the resident revision at one instant.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the evaluator's diagnostic.
    pub fn evaluate(&self, options: &EvaluateOptions) -> Result<EvaluationResult, Error> {
        let snapshot = self.session.snapshot()?;
        open3d_animation::doc::evaluate_document(snapshot.read()?, options)
    }

    /// Runs the health check on the resident revision.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the checker's diagnostic.
    pub fn check(&self, options: &CheckOptions) -> Result<media_mesh::CheckReport, Error> {
        let snapshot = self.session.snapshot()?;
        open3d_animation::doc::check_document(snapshot.read()?, options)
    }

    /// Ids, names, counts and world bounds of the resident revision.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the summary diagnostic.
    pub fn summary(&self) -> Result<DocumentSummaryResult, Error> {
        let snapshot = self.session.snapshot()?;
        open3d_modeling::doc::summary_document(snapshot.read()?)
    }

    /// Measures topology of one or every definition in the resident revision.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the diagnosis diagnostic.
    pub fn diagnose(&self, options: &DiagnoseOptions) -> Result<DiagnoseResult, Error> {
        let snapshot = self.session.snapshot()?;
        open3d_modeling::doc::diagnose_document(snapshot.read()?, options)
    }

    /// Live vertices of one definition in the resident revision.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the vertex diagnostic.
    pub fn vertices(&self, definition: u32) -> Result<VerticesResult, Error> {
        let snapshot = self.session.snapshot()?;
        open3d_modeling::doc::vertices_document(snapshot.read()?, definition)
    }

    /// Static OBJ text from the resident revision.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the export diagnostic.
    pub fn export_obj(&self, request: &ExportObjRequest) -> Result<String, Error> {
        let snapshot = self.session.snapshot()?;
        open3d_modeling::doc::export_obj_document(snapshot.read()?, request)
    }

    /// Binary glTF export from the resident revision.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the export diagnostic.
    pub fn export_glb(&self, options: &GlbOptions) -> Result<GlbExport, Error> {
        let snapshot = self.session.snapshot()?;
        let (document, styling) = snapshot.read_styled()?;
        let mut export = open3d_exchange::export_glb_document(document, options)?;
        export.losses.extend(open3d_exchange::styling_export_losses(styling));
        Ok(export)
    }

    /// Static exchange export from the resident revision.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the export diagnostic.
    pub fn export_static(&self, format: StaticExportFormat) -> Result<StaticExport, Error> {
        let snapshot = self.session.snapshot()?;
        open3d_exchange::export_static_document(snapshot.read()?, format)
    }

    /// Canonical text for an explicit save; history is never saved.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the codec's error.
    pub fn save(&self) -> Result<String, Error> {
        self.session.save()
    }

    /// Issues an observation ticket and checks it matches the current revision.
    ///
    /// # Errors
    /// 会话关闭或请求非法时返回错误。
    pub fn issue_observation(&self, request: &crate::doc::ObservationRequest) -> Result<ProjectObservation, Error> {
        let revision = self.session.revision()?;
        let ticket = self.session.issue_ticket(request)?;
        Ok(ProjectObservation { revision, ticket_revision: ticket.revision, ticket })
    }

    /// Advances run state without modifying the document revision or render cache key.
    ///
    /// # Errors
    /// 会话关闭或步骤非法时返回错误。
    pub fn advance_evolution(&mut self, step: crate::doc::EvolutionStep) -> Result<crate::doc::RunState, Error> {
        self.session.advance_evolution(step).cloned()
    }

    /// 撤销一步运行状态推进。
    ///
    /// # Errors
    /// 会话关闭时返回 `closed`。
    pub fn undo_evolution(&mut self) -> Result<bool, Error> {
        self.session.undo_evolution()
    }

    /// 重做一步运行状态推进。
    ///
    /// # Errors
    /// 会话关闭时返回 `closed`。
    pub fn redo_evolution(&mut self) -> Result<bool, Error> {
        self.session.redo_evolution()
    }

    /// 当前运行状态；纯读，不推进。
    ///
    /// # Errors
    /// 会话关闭时返回 `closed`。
    pub fn run_state(&self) -> Result<crate::doc::RunState, Error> {
        self.session.run_state().cloned()
    }

    /// 经使用表与定义修订目录解析对象的实际定义。
    ///
    /// # Errors
    /// 会话关闭或对象未绑定使用身份时返回错误。
    pub fn effective_definition(&self, object: u32) -> Result<u32, Error> {
        self.session.effective_definition(media_mesh::ObjectId(object)).map(|id| id.0)
    }

    /// Rebinds only the semantic definition reference of this object.
    ///
    /// # Errors
    /// 会话关闭、对象未绑定或目标定义不存在时返回错误。
    pub fn rebind_object(&mut self, base: Option<u32>, object: u32, target: u32) -> Result<crate::doc::DefinitionRef, Error> {
        let reference = self.session.rebind_object(base, media_mesh::ObjectId(object), media_mesh::DefinitionId(target))?;
        self.invalidate_cache();
        Ok(reference)
    }

    /// Refuses every later call and invalidates outstanding snapshots and the
    /// retained evaluated frame.
    pub fn close(&mut self) {
        self.session.close();
        self.invalidate_cache();
    }
}

impl Default for Project {
    fn default() -> Self {
        Self::new()
    }
}
