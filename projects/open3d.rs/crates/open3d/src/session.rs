//! Resident project session: one live document with atomic transactions,
//! undo/redo history, pinned snapshots and close invalidation.
//!
//! The session decodes document text only on [`Project::open`] and encodes it
//! only on [`Project::save`]. Edits, reads, renders, picks, evaluations and
//! checks all consume the resident document or an immutable snapshot, so no
//! frame path parses project JSON.

use media_mesh::ChangeSet;
use media_types::Error;
use open3d_document::{DocumentSession, Snapshot};

use crate::batch::{Command, CommandResult};
use crate::doc::{
    CheckOptions, DiagnoseOptions, DiagnoseResult, DocumentSummaryResult, EvaluateOptions, EvaluationResult, ExportObjRequest, GlbExport,
    GlbOptions, VerticesResult,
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

/// One live editing session over one project document.
pub struct Project {
    session: DocumentSession,
}

impl Project {
    /// Creates a new project: one neutral material, no geometry, empty history.
    #[must_use]
    pub fn new() -> Self {
        Self { session: DocumentSession::new() }
    }

    /// Opens saved document text; explicit file input decodes here once.
    ///
    /// # Errors
    /// Malformed or unknown documents are refused by the codec.
    pub fn open(text: &str) -> Result<Self, Error> {
        Ok(Self { session: DocumentSession::open(text)? })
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
        Ok(SessionApplyResult { results: commit.result, revision: commit.revision, changes: commit.changes })
    }

    /// Steps back one accepted batch and claims a newer revision.
    ///
    /// # Errors
    /// `closed` after close, `stale_revision` for a stale base, or
    /// `invalid_input` when there is no batch to undo.
    pub fn undo(&mut self, base: Option<u32>) -> Result<SessionStep, Error> {
        let commit = self.session.undo(base)?;
        Ok(SessionStep { revision: commit.revision, changes: commit.changes })
    }

    /// Steps forward one undone batch and claims a newer revision.
    ///
    /// # Errors
    /// `closed` after close, `stale_revision` for a stale base, or
    /// `invalid_input` when there is no undone batch.
    pub fn redo(&mut self, base: Option<u32>) -> Result<SessionStep, Error> {
        let commit = self.session.redo(base)?;
        Ok(SessionStep { revision: commit.revision, changes: commit.changes })
    }

    /// Renders the resident revision through one camera without decoding text.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the renderer's diagnostic.
    pub fn render(&self, request: &RenderRequest) -> Result<RenderResult, Error> {
        let snapshot = self.session.snapshot()?;
        let (document, styling) = snapshot.read_styled()?;
        open3d_viewport::render_styled(document, styling, request)
    }

    /// Picks the frontmost surface at one pixel of the resident revision.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the picker's diagnostic.
    pub fn pick(&self, request: &PickRequest) -> Result<PickResult, Error> {
        let snapshot = self.session.snapshot()?;
        let (document, styling) = snapshot.read_styled()?;
        open3d_viewport::pick_styled(document, styling, request)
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
        open3d_exchange::export_glb_document(snapshot.read()?, options)
    }

    /// Canonical text for an explicit save; history is never saved.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the codec's error.
    pub fn save(&self) -> Result<String, Error> {
        self.session.save()
    }

    /// Refuses every later call and invalidates outstanding snapshots.
    pub fn close(&mut self) {
        self.session.close();
    }
}

impl Default for Project {
    fn default() -> Self {
        Self::new()
    }
}
