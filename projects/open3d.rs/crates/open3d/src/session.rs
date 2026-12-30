//! Resident project session: one live document with atomic transactions,
//! undo/redo history, pinned snapshots and close invalidation.
//!
//! The session decodes document text only on [`Project::open`] and encodes it
//! only on [`Project::save`]. Edits, reads, renders, picks, evaluations and
//! checks all consume the resident document or an immutable snapshot, so no
//! frame path parses project JSON.

use std::collections::BTreeMap;

use media_mesh::ChangeSet;
use media_types::Error;
use open3d_document::change::StylingChange;
use open3d_document::{DocumentSession, SessionCredential, Snapshot};
use open3d_viewport::{
    Camera, GpuRender, PreparedSubject, RenderClip, RenderLook, RenderPose, ReviewOptions, StyledEvaluation, TextureUsage,
};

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
    /// Styling scope of the same batch.
    pub styling: StylingChange,
    /// Whether neutral definition/use identities changed.
    pub semantics: bool,
}

/// Outcome of one undo or redo step.
#[derive(Debug, Clone)]
pub struct SessionStep {
    /// Revision the step produced.
    pub revision: u32,
    /// Full invalidation set relative to the previous revision.
    pub changes: ChangeSet,
    /// Styling scope of the same step.
    pub styling: StylingChange,
    /// Whether neutral definition/use identities changed.
    pub semantics: bool,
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

/// Actual work counters for the layered session caches.
///
/// They are read back as evidence for incremental evaluation: a styling-only
/// edit advances `material_resolves` only, a camera move advances
/// `visibility_evaluations` only, and repeated picks reuse the retained frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EvaluationCounters {
    /// Modeling-stage/identity builds (`prepare_styled`).
    pub geometry_builds: u64,
    /// Instance/model assembly resolutions on a new subject.
    pub assembly_evaluations: u64,
    /// Rig evaluations on a new subject.
    pub rig_evaluations: u64,
    /// Skin evaluations on a new subject.
    pub skin_evaluations: u64,
    /// Boost visibility frames actually evaluated.
    pub visibility_evaluations: u64,
    /// Shading/material resolution passes actually run.
    pub material_resolves: u64,
    /// Embedded texture streams decoded by the resident registry.
    pub texture_decodes: u64,
    /// Resident texture uploads (GPU device uploads when the GPU path is used).
    pub gpu_uploads: u64,
    /// Readbacks handed back by the resident texture registry / GPU path.
    pub gpu_readbacks: u64,
}

/// Key of the prepared subject: document geometry stage, authored-normal
/// stage, styled/neutral feed choice, pose and clip. It deliberately omits
/// camera, view size and shading-only appearance values.
#[derive(Debug, Clone, PartialEq)]
struct SubjectKey {
    geometry_generation: u64,
    normal_generation: u64,
    styled: bool,
    pose: Option<RenderPose>,
    clip: Option<RenderClip>,
}

struct PreparedEntry {
    key: SubjectKey,
    prepared: PreparedSubject,
    epoch: u64,
}

/// Key of the retained visibility frame: one prepared subject generation and
/// the camera/frame size that rasterisation depends on.
#[derive(Debug, Clone, PartialEq)]
struct VisibilityKey {
    subject_epoch: u64,
    camera: Camera,
    width: u32,
    height: u32,
}

struct CachedFrame {
    key: VisibilityKey,
    evaluation: StyledEvaluation,
    accounted: TextureUsage,
}

/// The eight cache classes live as generations plus retained entries:
/// modeling/identity (`geometry_generation`), assembly/rig/skin (inside
/// `PreparedEntry`), visibility (`CachedFrame` keyed by subject epoch and
/// camera), appearance (`appearance_generation`), and device/GPU resources
/// (`gpu_generation`).
struct SessionCache {
    geometry_generation: u64,
    normal_generation: u64,
    appearance_generation: u64,
    gpu_generation: u64,
    subject_epoch: u64,
    subject: Option<PreparedEntry>,
    frame: Option<CachedFrame>,
    counters: EvaluationCounters,
    /// Material/override changes dirty the prepared feed's appearance only.
    appearance_dirty: bool,
    /// Per-object material override changes also move material ids used by picks.
    visibility_dirty: bool,
    /// Key of the last hardware observation actually prepared by the GPU path.
    gpu_key: Option<String>,
}

impl SessionCache {
    fn new() -> Self {
        Self {
            geometry_generation: 0,
            normal_generation: 0,
            appearance_generation: 0,
            gpu_generation: 0,
            subject_epoch: 0,
            subject: None,
            frame: None,
            counters: EvaluationCounters::default(),
            appearance_dirty: false,
            visibility_dirty: false,
            gpu_key: None,
        }
    }

    fn advance(&mut self, changes: &ChangeSet, styling: &StylingChange) {
        let styling_slots: std::collections::BTreeSet<u32> = styling.material_slots.iter().map(|&slot| u32::from(slot)).collect();
        let mut object_geometry = false;
        let mut object_override = false;
        for change in &changes.objects {
            let only_override = change.reasons.iter().all(|reason| matches!(reason, media_mesh::ObjectReason::MaterialOverride));
            if only_override {
                // Material overrides move material ids used by visibility/picks.
                // Even when the same batch also changes object style, the
                // override still invalidates the retained visibility frame.
                object_override = true;
            } else {
                object_geometry = true;
            }
        }
        let mut material_geometry = false;
        let mut material_appearance = false;
        for change in &changes.materials {
            if change.change == media_mesh::PresenceChange::Changed && styling_slots.contains(&change.slot) {
                continue;
            }
            if change.change == media_mesh::PresenceChange::Changed {
                material_appearance = true;
            } else {
                material_geometry = true;
            }
        }
        let document_changed = !changes.definitions.is_empty()
            || object_geometry
            || material_geometry
            || !changes.textures.is_empty()
            || changes.skeleton.is_some()
            || !changes.clips.is_empty()
            || changes.audio.is_some()
            || changes.models.is_some();
        if document_changed {
            self.geometry_generation = self.geometry_generation.wrapping_add(1);
            self.appearance_generation = self.appearance_generation.wrapping_add(1);
            self.appearance_dirty = false;
            self.visibility_dirty = false;
        } else if material_appearance || object_override {
            self.appearance_generation = self.appearance_generation.wrapping_add(1);
            self.appearance_dirty = true;
            self.visibility_dirty |= object_override;
        }
        if styling.normals {
            self.normal_generation = self.normal_generation.wrapping_add(1);
        }
        if !styling.is_empty() {
            self.appearance_generation = self.appearance_generation.wrapping_add(1);
        }
    }

    fn account_texture_usage(&mut self, usage: TextureUsage) {
        if let Some(frame) = self.frame.as_mut() {
            self.counters.texture_decodes += u64::from(usage.decoded.saturating_sub(frame.accounted.decoded));
            self.counters.gpu_uploads += u64::from(usage.uploaded.saturating_sub(frame.accounted.uploaded));
            self.counters.gpu_readbacks += u64::from(usage.readbacks.saturating_sub(frame.accounted.readbacks));
            frame.accounted = usage;
        }
    }
}

/// One live editing session over one project document.
pub struct Project {
    session: DocumentSession,
    cache: std::cell::RefCell<SessionCache>,
}

impl Project {
    /// Creates a new project: one neutral material, no geometry, empty history.
    #[must_use]
    pub fn new() -> Self {
        Self { session: DocumentSession::new(), cache: std::cell::RefCell::new(SessionCache::new()) }
    }

    /// Opens saved document text; explicit file input decodes here once.
    ///
    /// # Errors
    /// Malformed or unknown documents are refused by the codec.
    pub fn open(text: &str) -> Result<Self, Error> {
        Ok(Self { session: DocumentSession::open(text)?, cache: std::cell::RefCell::new(SessionCache::new()) })
    }

    /// Drops all CPU-side retained stages after a change that cannot be mapped
    /// to finer dependencies (rollback, restore or semantic rebind).
    fn invalidate_cache(&mut self) {
        let mut cache = self.cache.borrow_mut();
        cache.geometry_generation = cache.geometry_generation.wrapping_add(1);
        cache.normal_generation = cache.normal_generation.wrapping_add(1);
        cache.appearance_generation = cache.appearance_generation.wrapping_add(1);
        cache.appearance_dirty = false;
        cache.visibility_dirty = false;
    }

    /// Advances only the cache classes whose inputs the change set touched.
    fn advance_cache(&self, changes: &ChangeSet, styling: &StylingChange) {
        self.cache.borrow_mut().advance(changes, styling);
    }

    fn ensure_subject(
        cache: &mut SessionCache,
        document: &media_mesh::MeshDocument,
        styling: &open3d_document::style::Styling,
        pose: Option<&RenderPose>,
        clip: Option<&RenderClip>,
    ) -> Result<(), Error> {
        let key = SubjectKey {
            geometry_generation: cache.geometry_generation,
            normal_generation: cache.normal_generation,
            styled: !styling.is_empty(),
            pose: pose.cloned(),
            clip: clip.cloned(),
        };
        if cache.subject.as_ref().is_some_and(|entry| {
            entry.key.geometry_generation == key.geometry_generation
                && entry.key.pose == key.pose
                && entry.key.clip == key.clip
        }) {
            let entry = cache.subject.as_mut().expect("checked subject");
            if entry.key.normal_generation != key.normal_generation || entry.key.styled != key.styled {
                entry.prepared.refresh_styling(document, styling)?;
            }
            entry.key = key;
            if cache.appearance_dirty {
                cache.subject.as_mut().expect("checked subject").prepared.refresh_appearance(document)?;
                cache.appearance_dirty = false;
                if cache.visibility_dirty {
                    cache.visibility_dirty = false;
                    cache.subject_epoch = cache.subject_epoch.wrapping_add(1);
                    if let Some(entry) = cache.subject.as_mut() {
                        entry.epoch = cache.subject_epoch;
                    }
                }
            }
            return Ok(());
        }
        let mut prepared = if pose.is_some() || clip.is_some() {
        // Pose/clip evaluation owns its material performance overrides; keep
        // the prepared subject exactly as the animation evaluator built it.
        open3d_viewport::prepare_styled(document, styling, pose, clip)?
    } else {
        let mut neutral = document.clone();
        for object in document.objects() {
            for &slot in object.material_overrides.keys() {
                neutral.set_material_override(object.id, slot, None)?;
            }
        }
        let mut prepared = open3d_viewport::prepare_styled(&neutral, styling, pose, clip)?;
        prepared.refresh_appearance(document)?;
        prepared
    };
    cache.subject_epoch = cache.subject_epoch.wrapping_add(1);
        cache.appearance_dirty = false;
        cache.visibility_dirty = false;
        cache.counters.geometry_builds += 1;
        cache.counters.assembly_evaluations += 1;
        if pose.is_some() || clip.is_some() || document.skeleton().is_some() {
            cache.counters.rig_evaluations += 1;
        }
        if document.skeleton().is_some() || document.definitions().iter().any(|definition| !document.weights(definition.id).is_empty()) {
            cache.counters.skin_evaluations += 1;
        }
        cache.subject = Some(PreparedEntry { key, prepared, epoch: cache.subject_epoch });
        Ok(())
    }

    fn ensure_frame(
        cache: &mut SessionCache,
        camera: &Camera,
        width: u32,
        height: u32,
        options: &ReviewOptions,
    ) -> Result<(), Error> {
        let epoch = cache.subject.as_ref().expect("subject prepared before frame").epoch;
        let key = VisibilityKey { subject_epoch: epoch, camera: *camera, width, height };
        if cache.frame.as_ref().is_some_and(|entry| entry.key == key) {
            return Ok(());
        }
        let evaluation = cache.subject.as_ref().expect("subject prepared before frame").prepared.evaluate(camera, width, height, options)?;
        cache.counters.visibility_evaluations += 1;
        cache.frame = Some(CachedFrame { key, evaluation, accounted: TextureUsage::default() });
        Ok(())
    }

    /// Number of visibility evaluations run through this session; test-only.
    #[must_use]
    pub fn evaluation_count(&self) -> u32 {
        u32::try_from(self.cache.borrow().counters.visibility_evaluations).unwrap_or(u32::MAX)
    }

    /// Snapshot of all nine evaluation counters.
    #[must_use]
    pub fn counters(&self) -> EvaluationCounters {
        self.cache.borrow().counters
    }

    /// Monotonic generation of device-owned GPU resources. A device loss
    /// advances it without touching CPU subjects, visibility frames or textures.
    #[must_use]
    pub fn device_generation(&self) -> u64 {
        self.cache.borrow().gpu_generation
    }

    /// Reports device loss: only device-owned GPU resources are released.
    pub fn device_lost(&mut self) {
        open3d_viewport::invalidate_gpu_device();
        let mut cache = self.cache.borrow_mut();
        cache.gpu_generation = cache.gpu_generation.wrapping_add(1);
    }

    /// Resident texture usage of the retained frame: decode / upload / readback
    /// counts and decoded RGBA payload bytes. Empty while no frame is retained.
    #[must_use]
    pub fn texture_usage(&self) -> TextureUsage {
        self.cache
            .borrow()
            .frame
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

    /// Revision of the author-visible state (the live candidate while open).
    ///
    /// # Errors
    /// Refused as `closed` after close.
    pub fn view_revision(&self) -> Result<u32, Error> {
        self.session.view_revision()
    }

    /// Credential of the author-visible state.
    ///
    /// # Errors
    /// Refused as `closed` after close.
    pub fn credential(&self) -> Result<SessionCredential, Error> {
        self.session.view_credential()
    }

    /// Checks that a credential still names the author-visible state.
    ///
    /// # Errors
    /// `closed`, `stale_session` or `stale_revision`.
    pub fn check_credential(&self, expected: &SessionCredential) -> Result<(), Error> {
        self.session.check_credential(expected)
    }

    /// Whether a live transaction candidate is open.
    pub fn has_candidate(&self) -> bool {
        self.session.has_candidate()
    }

    /// Opens an isolated candidate over committed state.
    ///
    /// # Errors
    /// `closed` or `invalid_input` when a candidate is already open.
    pub fn begin_transaction(&mut self) -> Result<SessionCredential, Error> {
        self.session.begin_candidate()
    }

    /// Publishes the live candidate as exactly one undo step.
    ///
    /// # Errors
    /// `closed` or `invalid_input` when no candidate is open.
    pub fn commit_transaction(&mut self) -> Result<(), Error> {
        self.session.commit_candidate()?;
        // The author-visible state does not change at commit: candidate edits
        // already advanced the relevant generations.
        Ok(())
    }

    /// Discards the live candidate and invalidates snapshots bound to it.
    ///
    /// # Errors
    /// `closed` after close.
    pub fn rollback_transaction(&mut self) -> Result<(), Error> {
        self.session.rollback_candidate()?;
        self.invalidate_cache();
        Ok(())
    }

    /// Restores the live candidate to one of its snapshots.
    ///
    /// # Errors
    /// `closed` or `invalid_input`.
    pub fn restore_candidate(&mut self, snapshot: &Snapshot) -> Result<SessionCredential, Error> {
        let credential = self.session.restore_candidate(snapshot)?;
        self.invalidate_cache();
        Ok(credential)
    }

    /// Pins the live candidate revision.
    ///
    /// # Errors
    /// `closed` or `invalid_input` without a live candidate.
    pub fn snapshot_candidate(&self) -> Result<Snapshot, Error> {
        self.session.snapshot_candidate()
    }

    /// Canonical text of the author-visible state.
    ///
    /// # Errors
    /// `closed` after close, or the codec's error.
    pub fn view_save(&self) -> Result<String, Error> {
        self.session.view_save()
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
        let commit = self.session.transact_construction(base, |document, styling, _, construction| {
            let mut results = Vec::with_capacity(commands.len());
            for (index, command) in commands.iter().enumerate() {
                let result = crate::batch::execute(document, styling, construction, command)
                    .map_err(|error| error.with_context("command", index.to_string()))?;
                results.push(result);
            }
            open3d_modeling::model::validate_models(document)?;
            Ok(results)
        })?;
        self.advance_cache(&commit.changes, &commit.styling);
        Ok(SessionApplyResult { results: commit.result, revision: commit.revision, changes: commit.changes, styling: commit.styling, semantics: commit.semantics })
    }

    /// Steps back one accepted batch and claims a newer revision.
    ///
    /// # Errors
    /// `closed` after close, `stale_revision` for a stale base, or
    /// `invalid_input` when there is no batch to undo.
    pub fn undo(&mut self, base: Option<u32>) -> Result<SessionStep, Error> {
        let commit = self.session.undo(base)?;
        self.advance_cache(&commit.changes, &commit.styling);
        Ok(SessionStep { revision: commit.revision, changes: commit.changes, styling: commit.styling, semantics: commit.semantics })
    }

    /// Steps forward one undone batch and claims a newer revision.
    ///
    /// # Errors
    /// `closed` after close, `stale_revision` for a stale base, or
    /// `invalid_input` when there is no undone batch.
    pub fn redo(&mut self, base: Option<u32>) -> Result<SessionStep, Error> {
        let commit = self.session.redo(base)?;
        self.advance_cache(&commit.changes, &commit.styling);
        Ok(SessionStep { revision: commit.revision, changes: commit.changes, styling: commit.styling, semantics: commit.semantics })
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
        let snapshot = self.session.view_snapshot()?;
        let (document, styling) = snapshot.read_styled()?;
        let mut cache = self.cache.borrow_mut();
        Self::ensure_subject(&mut cache, &document, &styling, request.pose.as_ref(), request.clip.as_ref())?;
        Self::ensure_frame(&mut cache, &request.camera, request.width, request.height, &request.options)?;
        cache.counters.material_resolves += 1;
        let (result, usage) = {
            let entry = cache.frame.as_ref().expect("the cache holds the evaluation");
            let result = open3d_viewport::render_evaluation(&entry.evaluation, &styling, request)?;
            let usage = entry.evaluation.texture_usage();
            (result, usage)
        };
        cache.account_texture_usage(usage);
        Ok(result)
    }

    /// Renders the resident revision through the hardware GPU observation path.
    ///
    /// Geometry/assembly/upload counters advance only when the actual GPU
    /// prepared frame changes; every submitted frame counts its raster and
    /// readback work. The document is read from the resident session, never
    /// from a fresh caller-supplied text.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the hardware renderer's diagnostic.
    pub fn render_gpu(&self, request: &RenderRequest, samples: u32, look: RenderLook) -> Result<GpuRender, Error> {
        let revision = self.session.revision()?;
        let text = self.session.view_save()?;
        let (needs_rig, needs_skin) = {
            let snapshot = self.session.view_snapshot()?;
            let (document, _) = snapshot.read_styled()?;
            (
                request.pose.is_some() || request.clip.is_some() || document.skeleton().is_some(),
                document.skeleton().is_some() || document.definitions().iter().any(|definition| !document.weights(definition.id).is_empty()),
            )
        };
        let rendered = open3d_viewport::render_gpu(&text, request, samples, look)?;
        let key = format!(
            "{revision}|{:?}|{}x{}|{:?}|{:?}|{:?}|{samples}",
            request.camera, request.width, request.height, request.pose, request.clip, look
        );
        let mut cache = self.cache.borrow_mut();
        if cache.gpu_key.as_deref() != Some(key.as_str()) {
            cache.gpu_key = Some(key);
            if rendered.evidence.draws > 0 {
                cache.counters.geometry_builds += 1;
                cache.counters.assembly_evaluations += 1;
                if needs_rig {
                    cache.counters.rig_evaluations += 1;
                }
                if needs_skin {
                    cache.counters.skin_evaluations += 1;
                }
                cache.counters.gpu_uploads += 1;
            }
        }
        if rendered.evidence.draws > 0 {
            cache.counters.material_resolves += 1;
            cache.counters.visibility_evaluations += 1;
        }
        if rendered.evidence.readback_bytes > 0 {
            cache.counters.gpu_readbacks += 1;
        }
        Ok(rendered)
    }

    /// Picks the frontmost surface at one pixel of the resident revision.
    ///
    /// A repeated identical pick reuses the retained frame and does not run the
    /// visibility evaluator again.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the picker's diagnostic.
    pub fn pick(&self, request: &PickRequest) -> Result<PickResult, Error> {
        let snapshot = self.session.view_snapshot()?;
        let (document, styling) = snapshot.read_styled()?;
        let mut cache = self.cache.borrow_mut();
        Self::ensure_subject(&mut cache, &document, &styling, request.pose.as_ref(), request.clip.as_ref())?;
        Self::ensure_frame(&mut cache, &request.camera, request.width, request.height, &ReviewOptions::default())?;
        let entry = cache.frame.as_ref().expect("the cache holds the evaluation");
        open3d_viewport::pick_evaluation(&entry.evaluation, request)
    }

    /// Evaluates the resident revision at one instant.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the evaluator's diagnostic.
    pub fn evaluate(&self, options: &EvaluateOptions) -> Result<EvaluationResult, Error> {
        let snapshot = self.session.view_snapshot()?;
        open3d_animation::doc::evaluate_document(snapshot.read()?, options)
    }

    /// Runs the health check on the resident revision.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the checker's diagnostic.
    pub fn check(&self, options: &CheckOptions) -> Result<media_mesh::CheckReport, Error> {
        let snapshot = self.session.view_snapshot()?;
        open3d_animation::doc::check_document(snapshot.read()?, options)
    }

    /// Ids, names, counts and world bounds of the resident revision.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the summary diagnostic.
    pub fn summary(&self) -> Result<DocumentSummaryResult, Error> {
        let snapshot = self.session.view_snapshot()?;
        open3d_modeling::doc::summary_document(snapshot.read()?)
    }

    /// Measures topology of one or every definition in the resident revision.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the diagnosis diagnostic.
    pub fn diagnose(&self, options: &DiagnoseOptions) -> Result<DiagnoseResult, Error> {
        let snapshot = self.session.view_snapshot()?;
        open3d_modeling::doc::diagnose_document(snapshot.read()?, options)
    }

    /// Live vertices of one definition in the resident revision.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the vertex diagnostic.
    pub fn vertices(&self, definition: u32) -> Result<VerticesResult, Error> {
        let snapshot = self.session.view_snapshot()?;
        open3d_modeling::doc::vertices_document(snapshot.read()?, definition)
    }

    /// Static OBJ text from the resident revision.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the export diagnostic.
    pub fn export_obj(&self, request: &ExportObjRequest) -> Result<String, Error> {
        let snapshot = self.session.view_snapshot()?;
        open3d_modeling::doc::export_obj_document(snapshot.read()?, request)
    }

    /// Binary glTF export from the resident revision.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the export diagnostic.
    pub fn export_glb(&self, options: &GlbOptions) -> Result<GlbExport, Error> {
        let snapshot = self.session.view_snapshot()?;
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
        let snapshot = self.session.view_snapshot()?;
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

    /// Validates one observation ticket against the live session revision and closure.
    ///
    /// # Errors
    /// `closed` after close or `invalid_input` with the stale/closed diagnostic.
    pub fn check_observation(&self, observation: &ProjectObservation) -> Result<(), Error> {
        let outputs: BTreeMap<String, ()> = observation.ticket.channels.iter().map(|channel| (channel.clone(), ())).collect();
        self.session.bind_observation(observation.ticket.clone(), outputs).map(|_| ())
    }

    /// Binds per-channel outputs to an observation ticket; missing, extra,
    /// stale or closed tickets fail explicitly.
    ///
    /// # Errors
    /// `closed` after close or `invalid_input` with the channel/ticket diagnostic.
    pub fn bind_observation<T>(&self, observation: &ProjectObservation, outputs: BTreeMap<String, T>) -> Result<crate::doc::Observed<T>, Error> {
        self.session.bind_observation(observation.ticket.clone(), outputs)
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

