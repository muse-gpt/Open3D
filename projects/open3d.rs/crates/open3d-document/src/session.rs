//! Resident document session: one live snapshot, atomic transactions, history
//! and handle invalidation on close.
//!
//! Unlike the stateless helpers beside it, a session keeps the decoded
//! document resident. Hosts read immutable snapshots from it, and the viewport
//! and evaluators consume those snapshots directly instead of decoding text
//! on every frame. Text encoding happens only on an explicit save, and decoding
//! only on open.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use media_mesh::{ChangeSet, DefinitionId, MeshDocument, ObjectId};
use media_types::Error;

use crate::change::{ChangeReport, StylingChange};
use crate::construction::Construction;
use crate::doc::{decode_styled, encode_styled_full_with, StyledDocument};
use crate::semantics::SceneSemantics;
use media_semantics::{
    DefinitionRef, Evolution, EvolutionStep, ObservationRequest, ObservationSession,
    ObservationTicket, Observed, RunState, UseId,
};
use std::collections::BTreeMap;

fn observation_error(error: media_semantics::SemanticsError) -> Error {
    Error::invalid_input(format!("observation {:?}: {}", error.code(), error.message()))
}
use crate::style::Styling;

fn closed(message: &str) -> Error {
    Error { code: "closed", message: message.to_owned(), context: Vec::new() }
}

static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_CANDIDATE_ID: AtomicU64 = AtomicU64::new(1);

/// Opaque identity of one session state.
///
/// Every plan, preview or draft remembers the credential it was made under.
/// A credential names the project session, its generation, the monotonic
/// commit serial and the document revision. Commit serials only ever increase
/// (including undo and redo), so a numeric revision that reappears never makes
/// an expired plan valid again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionCredential {
    /// Identity of the owning session; a new open or a new session differs.
    pub session: u64,
    /// Session generation; a close/restart moves it.
    pub generation: u32,
    /// Monotonic commit serial; never decreases and never repeats per session.
    pub serial: u64,
    /// Document revision at that commit.
    pub revision: u32,
    /// Live transaction candidate that produced the state, or `None` for committed state.
    pub candidate: Option<u64>,
}

/// An immutable pinned revision read from a live session.
///
/// The snapshot keeps its own document alive after the session moves on. A
/// disposed snapshot, or one whose session was closed, refuses every later read
/// as `closed`.
#[derive(Clone)]
pub struct Snapshot {
    document: Arc<StyledDocument>,
    session_closed: Arc<AtomicBool>,
    disposed: Arc<AtomicBool>,
    candidate_alive: Option<Arc<AtomicBool>>,
}

impl Snapshot {
    /// Revision this snapshot pinned.
    #[must_use]
    pub fn revision(&self) -> u32 {
        self.document.document.revision
    }

    /// Reads the pinned document.
    ///
    /// # Errors
    /// Returns `closed` after [`Snapshot::dispose`] or once the owning session
    /// has been closed.
    pub fn read(&self) -> Result<&MeshDocument, Error> {
        self.check_open()?;
        Ok(&self.document.document)
    }

    /// Reads the pinned document together with its styling extension.
    ///
    /// # Errors
    /// Returns `closed` after [`Snapshot::dispose`] or once the owning session
    /// has been closed.
    pub fn read_styled(&self) -> Result<(&MeshDocument, &Styling), Error> {
        self.check_open()?;
        Ok((&self.document.document, &self.document.styling))
    }

    /// Reads the pinned document with styling and neutral identities.
    ///
    /// # Errors
    /// Returns `closed` after [`Snapshot::dispose`] or once the owning session
    /// has been closed.
    pub fn read_semantic(&self) -> Result<(&MeshDocument, &Styling, &SceneSemantics), Error> {
        self.check_open()?;
        Ok((&self.document.document, &self.document.styling, &self.document.semantics))
    }

    fn check_open(&self) -> Result<(), Error> {
        if self.disposed.load(Ordering::Acquire) {
            return Err(closed("the snapshot was disposed"));
        }
        if self.session_closed.load(Ordering::Acquire) {
            return Err(closed("the session was closed"));
        }
        if self.candidate_alive.as_ref().is_some_and(|alive| !alive.load(Ordering::Acquire)) {
            return Err(closed("the snapshot belongs to a live candidate that was rolled back"));
        }
        Ok(())
    }

    /// Canonical text of the pinned revision.
    ///
    /// # Errors
    /// Refused as `closed` after dispose, close or candidate rollback.
    pub fn text(&self) -> Result<String, Error> {
        self.check_open()?;
        encode_styled_full_with(&self.document.document, &self.document.styling, &self.document.semantics, &self.document.construction)
    }

    /// Releases the snapshot; later reads are refused.
    pub fn dispose(&self) {
        self.disposed.store(true, Ordering::Release);
    }
}

/// One accepted transaction's outcome without re-encoding the document.
#[derive(Debug, Clone)]
pub struct SessionCommit<R> {
    /// What the closure answered.
    pub result: R,
    /// Revision the session reached.
    pub revision: u32,
    /// Full invalidation set relative to the previous revision.
    pub changes: ChangeSet,
    /// Styling scope of the same edit.
    pub styling: StylingChange,
    /// Whether neutral definition/use identities changed.
    pub semantics: bool,
    /// Credential of the committed state this transaction produced.
    pub credential: SessionCredential,
}

struct SessionState {
    current: Arc<StyledDocument>,
    history: Vec<Arc<StyledDocument>>,
    cursor: usize,
}

struct CandidateState {
    id: u64,
    current: Arc<StyledDocument>,
    serial: u64,
    alive: Arc<AtomicBool>,
}

/// One resident editing session over a document.
pub struct DocumentSession {
    gate: Arc<AtomicBool>,
    state: Option<SessionState>,
    candidate: Option<CandidateState>,
    observation: ObservationSession,
    evolution: Evolution,
    session_id: u64,
    generation: u32,
    serial: u64,
}

impl DocumentSession {
    /// A new session over an empty document at revision zero.
    #[must_use]
    pub fn new() -> Self {
        let current = Arc::new(StyledDocument {
            document: MeshDocument::new(),
            styling: Styling::default(),
            semantics: SceneSemantics::default(),
            construction: Construction::default(),
        });
        Self {
            gate: Arc::new(AtomicBool::new(false)),
            state: Some(SessionState { history: vec![Arc::clone(&current)], current, cursor: 0 }),
            candidate: None,
            observation: ObservationSession::new(0),
            evolution: Evolution::new(RunState::initial()),
            session_id: NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed),
            generation: 0,
            serial: 0,
        }
    }

    /// Opens saved document text; the undo branch starts empty.
    ///
    /// # Errors
    /// A malformed or unknown document is refused with the codec's error.
    pub fn open(text: &str) -> Result<Self, Error> {
        let current = Arc::new(decode_styled(text)?);
        let revision = current.document.revision;
        Ok(Self {
            gate: Arc::new(AtomicBool::new(false)),
            state: Some(SessionState { history: vec![Arc::clone(&current)], current, cursor: 0 }),
            candidate: None,
            observation: ObservationSession::new(revision),
            evolution: Evolution::new(RunState::initial()),
            session_id: NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed),
            generation: 0,
            serial: 0,
        })
    }

    /// Credential of the current committed state.
    ///
    /// # Errors
    /// Refused as `closed` once the session is closed.
    pub fn credential(&self) -> Result<SessionCredential, Error> {
        let state = self.state()?;
        Ok(SessionCredential {
            session: self.session_id,
            generation: self.generation,
            serial: self.serial,
            revision: state.current.document.revision,
            candidate: None,
        })
    }

    /// Credential of the state the author currently sees (the live candidate
    /// while one is open, otherwise the committed state).
    ///
    /// # Errors
    /// Refused as `closed` once the session is closed.
    pub fn view_credential(&self) -> Result<SessionCredential, Error> {
        let state = self.state()?;
        if let Some(candidate) = &self.candidate {
            return Ok(SessionCredential {
                session: self.session_id,
                generation: self.generation,
                serial: candidate.serial,
                revision: candidate.current.document.revision,
                candidate: Some(candidate.id),
            });
        }
        Ok(SessionCredential {
            session: self.session_id,
            generation: self.generation,
            serial: self.serial,
            revision: state.current.document.revision,
            candidate: None,
        })
    }

    /// Checks that a plan, preview or draft still names this exact session state.
    ///
    /// # Errors
    /// `stale_session` when the credential belongs to another session,
    /// `stale_revision` when generation, commit serial, revision or candidate moved.
    pub fn check_credential(&self, expected: &SessionCredential) -> Result<(), Error> {
        let current = self.view_credential()?;
        if expected.session != current.session {
            return Err(Error {
                code: "stale_session",
                message: format!("the credential names session {}, the live session is {}", expected.session, current.session),
                context: vec![
                    ("expected_session", expected.session.to_string()),
                    ("actual_session", current.session.to_string()),
                ],
            });
        }
        if expected.generation != current.generation
            || expected.serial != current.serial
            || expected.revision != current.revision
            || expected.candidate != current.candidate
        {
            return Err(Error {
                code: "stale_revision",
                message: format!(
                    "the credential names generation {} serial {} revision {} candidate {:?}, the session is at generation {} serial {} revision {} candidate {:?}",
                    expected.generation,
                    expected.serial,
                    expected.revision,
                    expected.candidate,
                    current.generation,
                    current.serial,
                    current.revision,
                    current.candidate
                ),
                context: vec![
                    ("expected_generation", expected.generation.to_string()),
                    ("expected_serial", expected.serial.to_string()),
                    ("expected_revision", expected.revision.to_string()),
                    ("expected_candidate", expected.candidate.map_or_else(|| "none".to_owned(), |id| id.to_string())),
                    ("actual_generation", current.generation.to_string()),
                    ("actual_serial", current.serial.to_string()),
                    ("actual_revision", current.revision.to_string()),
                    ("actual_candidate", current.candidate.map_or_else(|| "none".to_owned(), |id| id.to_string())),
                ],
            });
        }
        Ok(())
    }

    /// Whether a live transaction candidate is open.
    #[must_use]
    pub fn has_candidate(&self) -> bool {
        self.candidate.is_some() && self.is_open()
    }

    /// Opens an isolated live candidate over the committed state.
    ///
    /// # Errors
    /// Refused as `closed` after close or `invalid_input` when a candidate is already open.
    pub fn begin_candidate(&mut self) -> Result<SessionCredential, Error> {
        let state = self.state()?;
        if self.candidate.is_some() {
            return Err(Error::invalid_input("a live transaction is already open"));
        }
        let id = NEXT_CANDIDATE_ID.fetch_add(1, Ordering::Relaxed);
        self.candidate = Some(CandidateState {
            id,
            current: Arc::clone(&state.current),
            serial: self.serial,
            alive: Arc::new(AtomicBool::new(true)),
        });
        self.view_credential()
    }

    /// Publishes the live candidate as exactly one committed undo step.
    ///
    /// # Errors
    /// Refused as `closed` after close or `invalid_input` when no candidate is open.
    pub fn commit_candidate(&mut self) -> Result<SessionCommit<()>, Error> {
        self.state()?;
        let Some(candidate) = self.candidate.take() else {
            return Err(Error::invalid_input("there is no open live transaction"));
        };
        let state = self.state()?;
        if Arc::ptr_eq(&candidate.current, &state.current) {
            let credential = self.credential()?;
            return Ok(SessionCommit {
                result: (),
                revision: state.current.document.revision,
                changes: ChangeSet::default(),
                styling: StylingChange::default(),
                semantics: false,
                credential,
            });
        }
        let report = ChangeReport::between(
            &state.current.document,
            &state.current.styling,
            &state.current.semantics,
            &candidate.current.document,
            &candidate.current.styling,
            &candidate.current.semantics,
        );
        let revision = candidate.current.document.revision;
        let next = candidate.current;
        self.serial = self.serial.max(candidate.serial).wrapping_add(1);
        let state = self.state_mut()?;
        state.history.truncate(state.cursor + 1);
        state.history.push(Arc::clone(&next));
        state.cursor = state.history.len() - 1;
        state.current = next;
        self.observation.advance(revision).map_err(observation_error)?;
        let credential = self.credential()?;
        Ok(SessionCommit { result: (), revision, changes: report.changes, styling: report.styling, semantics: report.semantics, credential })
    }

    /// Discards the live candidate and invalidates snapshots bound to it.
    ///
    /// # Errors
    /// Refused as `closed` after close.
    pub fn rollback_candidate(&mut self) -> Result<(), Error> {
        self.state()?;
        if let Some(candidate) = self.candidate.take() {
            candidate.alive.store(false, Ordering::Release);
            self.serial = self.serial.max(candidate.serial).wrapping_add(1);
        }
        Ok(())
    }

    /// Restores the live candidate to a snapshot it pinned before a grouped step.
    ///
    /// # Errors
    /// Refused as `closed` after close, `invalid_input` without a live candidate
    /// or when the snapshot is no longer readable.
    pub fn restore_candidate(&mut self, snapshot: &Snapshot) -> Result<SessionCredential, Error> {
        snapshot.check_open()?;
        let Some(candidate) = self.candidate.as_mut() else {
            return Err(Error::invalid_input("there is no open live transaction"));
        };
        candidate.current = Arc::clone(&snapshot.document);
        candidate.serial = candidate.serial.wrapping_add(1);
        self.view_credential()
    }

    /// Closes the session: every later operation and every outstanding snapshot
    /// is refused as `closed`, and the undo history is dropped.
    pub fn close(&mut self) {
        self.gate.store(true, Ordering::Release);
        self.observation.close();
        self.generation = self.generation.wrapping_add(1);
        self.serial = self.serial.wrapping_add(1);
        if let Some(candidate) = self.candidate.take() {
            candidate.alive.store(false, Ordering::Release);
        }
        self.state = None;
    }

    /// Whether the session still accepts work.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.state.is_some() && !self.gate.load(Ordering::Acquire)
    }

    fn state(&self) -> Result<&SessionState, Error> {
        if !self.is_open() {
            return Err(closed("the session was closed"));
        }
        self.state.as_ref().ok_or_else(|| closed("the session was closed"))
    }

    fn state_mut(&mut self) -> Result<&mut SessionState, Error> {
        if !self.is_open() {
            return Err(closed("the session was closed"));
        }
        self.state.as_mut().ok_or_else(|| closed("the session was closed"))
    }

    /// Current revision.
    ///
    /// # Errors
    /// Refused as `closed` once the session is closed.
    pub fn revision(&self) -> Result<u32, Error> {
        Ok(self.state()?.current.document.revision)
    }

    /// Revision of the state the author currently sees (candidate while open).
    ///
    /// # Errors
    /// Refused as `closed` once the session is closed.
    pub fn view_revision(&self) -> Result<u32, Error> {
        let state = self.state()?;
        Ok(self.candidate.as_ref().map_or(state.current.document.revision, |candidate| candidate.current.document.revision))
    }

    /// Pins the current committed revision as an immutable snapshot.
    ///
    /// # Errors
    /// Refused as `closed` once the session is closed.
    pub fn snapshot(&self) -> Result<Snapshot, Error> {
        let state = self.state()?;
        Ok(Snapshot {
            document: Arc::clone(&state.current),
            session_closed: Arc::clone(&self.gate),
            disposed: Arc::new(AtomicBool::new(false)),
            candidate_alive: None,
        })
    }

    /// Pins the live candidate revision; rolling it back refuses later reads.
    ///
    /// # Errors
    /// Refused as `closed` after close or `invalid_input` without a live candidate.
    pub fn snapshot_candidate(&self) -> Result<Snapshot, Error> {
        self.state()?;
        let Some(candidate) = &self.candidate else {
            return Err(Error::invalid_input("there is no live transaction candidate to pin"));
        };
        Ok(Snapshot {
            document: Arc::clone(&candidate.current),
            session_closed: Arc::clone(&self.gate),
            disposed: Arc::new(AtomicBool::new(false)),
            candidate_alive: Some(Arc::clone(&candidate.alive)),
        })
    }

    /// Snapshot of the current view (candidate while open, otherwise committed).
    ///
    /// # Errors
    /// Refused as `closed` once the session is closed.
    pub fn view_snapshot(&self) -> Result<Snapshot, Error> {
        self.state()?;
        if self.candidate.is_some() {
            self.snapshot_candidate()
        } else {
            self.snapshot()
        }
    }

    /// Whether an undo step is available.
    ///
    /// # Errors
    /// Refused as `closed` once the session is closed.
    pub fn can_undo(&self) -> Result<bool, Error> {
        Ok(self.state()?.cursor > 0)
    }

    /// Whether a redo step is available.
    ///
    /// # Errors
    /// Refused as `closed` once the session is closed.
    pub fn can_redo(&self) -> Result<bool, Error> {
        let state = self.state()?;
        Ok(state.cursor + 1 < state.history.len())
    }

    /// Runs one atomic transaction against a private copy of the document.
    ///
    /// The closure executes on a working copy; only a successful closure plus
    /// final validation publishes a new revision, history entry and snapshot.
    /// Any failure leaves the revision, current snapshot, history and redo
    /// branch untouched. `base` must equal the current revision when declared,
    /// otherwise the whole transaction is refused as `stale_revision`. Styling
    /// is carried through unchanged; use [`DocumentSession::transact_styled`]
    /// when the closure edits it.
    ///
    /// # Errors
    /// `closed` after close, `stale_revision` for a stale base, or whatever the
    /// closure or final validation reports.
    pub fn transact<R>(
        &mut self,
        base: Option<u32>,
        run: impl FnOnce(&mut MeshDocument) -> Result<R, Error>,
    ) -> Result<SessionCommit<R>, Error> {
        self.transact_styled(base, |document, _| run(document))
    }

    /// Runs one atomic transaction that may edit the document and its styling.
    ///
    /// # Errors
    /// Same refusals as [`DocumentSession::transact`].
    pub fn transact_styled<R>(
        &mut self,
        base: Option<u32>,
        run: impl FnOnce(&mut MeshDocument, &mut Styling) -> Result<R, Error>,
    ) -> Result<SessionCommit<R>, Error> {
        self.transact_semantic(base, |document, styling, _| run(document, styling))
    }

    /// Runs one atomic transaction that may edit the document, styling and
    /// neutral definition/use identities together.
    ///
    /// While a live candidate is open the transaction edits only that candidate
    /// and never changes committed state, history or serials.
    ///
    /// # Errors
    /// Same refusals as [`DocumentSession::transact`].
    pub fn transact_semantic<R>(
        &mut self,
        base: Option<u32>,
        run: impl FnOnce(&mut MeshDocument, &mut Styling, &mut SceneSemantics) -> Result<R, Error>,
    ) -> Result<SessionCommit<R>, Error> {
        self.transact_extended(base, |document, styling, semantics, _| run(document, styling, semantics))
    }

    /// Runs one atomic transaction that may also edit persistent construction
    /// records and their evaluated definition meshes.
    ///
    /// # Errors
    /// Same refusals as [`DocumentSession::transact`].
    pub fn transact_construction<R>(
        &mut self,
        base: Option<u32>,
        run: impl FnOnce(&mut MeshDocument, &mut Styling, &mut SceneSemantics, &mut Construction) -> Result<R, Error>,
    ) -> Result<SessionCommit<R>, Error> {
        self.transact_extended(base, run)
    }

    fn transact_extended<R>(
        &mut self,
        base: Option<u32>,
        run: impl FnOnce(&mut MeshDocument, &mut Styling, &mut SceneSemantics, &mut Construction) -> Result<R, Error>,
    ) -> Result<SessionCommit<R>, Error> {
        if self.candidate.is_some() {
            let (result, revision, changes, styling, semantics) = {
                let candidate = self.candidate.as_mut().expect("checked candidate");
                let mut working = (*candidate.current).clone();
                working.document.begin_edit(base)?;
                let result = run(&mut working.document, &mut working.styling, &mut working.semantics, &mut working.construction)?;
                working.document.validate()?;
                let report = ChangeReport::between(
                    &candidate.current.document,
                    &candidate.current.styling,
                    &candidate.current.semantics,
                    &working.document,
                    &working.styling,
                    &working.semantics,
                );
                let revision = working.document.revision;
                candidate.current = Arc::new(working);
                candidate.serial = candidate.serial.wrapping_add(1);
                (result, revision, report.changes, report.styling, report.semantics)
            };
            let credential = self.view_credential()?;
            return Ok(SessionCommit { result, revision, changes, styling, semantics, credential });
        }
        let state = self.state()?;
        let mut working = (*state.current).clone();
        working.document.begin_edit(base)?;
        let result = run(&mut working.document, &mut working.styling, &mut working.semantics, &mut working.construction)?;
        working.document.validate()?;
        let report = ChangeReport::between(
            &state.current.document,
            &state.current.styling,
            &state.current.semantics,
            &working.document,
            &working.styling,
            &working.semantics,
        );
        let revision = working.document.revision;
        let next = Arc::new(working);
        let state = self.state_mut()?;
        state.history.truncate(state.cursor + 1);
        state.history.push(Arc::clone(&next));
        state.cursor = state.history.len() - 1;
        state.current = next;
        self.observation.advance(revision).map_err(observation_error)?;
        self.serial = self.serial.wrapping_add(1);
        let credential = self.view_credential()?;
        Ok(SessionCommit { result, revision, changes: report.changes, styling: report.styling, semantics: report.semantics, credential })
    }

    /// Runs one atomic transaction that must name the exact session state it was planned against.
    ///
    /// Unlike a bare numeric revision, generation and commit serial are checked too,
    /// so a plan made before an undo or rollback can never become valid again when
    /// the revision number reappears.
    ///
    /// # Errors
    /// `closed` after close, `stale_session` / `stale_revision` for a moved state,
    /// or whatever the closure or final validation reports.
    pub fn transact_with_credential<R>(
        &mut self,
        expected: &SessionCredential,
        run: impl FnOnce(&mut MeshDocument, &mut Styling, &mut SceneSemantics) -> Result<R, Error>,
    ) -> Result<SessionCommit<R>, Error> {
        self.check_credential(expected)?;
        self.transact_semantic(None, run)
    }

    /// Issues an observation ticket for the current session state, fixing only the observation inputs,
    /// 不修改文档、历史或修订。
    ///
    /// # Errors
    /// 会话关闭或请求非法时返回 `invalid_input`。
    pub fn issue_ticket(&self, request: &ObservationRequest) -> Result<ObservationTicket, Error> {
        self.state()?;
        self.observation.issue(request).map_err(observation_error)
    }

    /// 把输出通道绑定到票据；票据过期或通道不一致时显式失败。
    ///
    /// # Errors
    /// 会话关闭、票据过期或通道不匹配时返回 `invalid_input`。
    pub fn bind_observation<T>(
        &self,
        ticket: ObservationTicket,
        outputs: BTreeMap<String, T>,
    ) -> Result<Observed<T>, Error> {
        self.state()?;
        self.observation.bind(ticket, outputs).map_err(observation_error)
    }

    /// Advances the run state explicitly without changing the document revision.
    ///
    /// # Errors
    /// 会话关闭或步骤非法时返回 `invalid_input`。
    pub fn advance_evolution(&mut self, step: EvolutionStep) -> Result<&RunState, Error> {
        self.state()?;
        self.evolution.advance(step).map_err(|error| Error::invalid_input(format!("evolution {:?}: {}", error.code(), error.message())))
    }

    /// Undoes one run-state step.
    ///
    /// # Errors
    /// 会话关闭时返回 `closed`。
    pub fn undo_evolution(&mut self) -> Result<bool, Error> {
        self.state()?;
        Ok(self.evolution.undo())
    }

    /// Redoes one run-state step.
    ///
    /// # Errors
    /// 会话关闭时返回 `closed`。
    pub fn redo_evolution(&mut self) -> Result<bool, Error> {
        self.state()?;
        Ok(self.evolution.redo())
    }

    /// 当前运行状态；纯读，不推进演化。
    ///
    /// # Errors
    /// 会话关闭时返回 `closed`。
    pub fn run_state(&self) -> Result<&RunState, Error> {
        self.state()?;
        Ok(self.evolution.observe())
    }

    /// 对象当前经使用表与定义修订目录解析出的文档定义。
    ///
    /// # Errors
    /// 会话关闭或对象未绑定使用身份时返回 `invalid_input`。
    pub fn effective_definition(&self, object: ObjectId) -> Result<DefinitionId, Error> {
        self.state()?.current.semantics.effective_definition(object)
    }

    /// 只重绑该对象的语义定义引用，不改其它共享同一旧修订的对象。
    ///
    /// # Errors
    /// 会话关闭、对象未绑定、目标定义不存在或重绑失败时拒绝。
    pub fn rebind_object(&mut self, base: Option<u32>, object: ObjectId, target: DefinitionId) -> Result<DefinitionRef, Error> {
        let commit = self.transact_semantic(base, |document, _styling, semantics| semantics.rebind_object(document, object, target))?;
        Ok(commit.result)
    }

    /// 当前对象解析结果：(对象, 使用身份, 实际定义)。
    ///
    /// # Errors
    /// 会话关闭或使用表指向缺失条目时返回 `invalid_input`。
    pub fn resolved_objects(&self) -> Result<Vec<(ObjectId, UseId, DefinitionId)>, Error> {
        let state = self.state()?;
        let mut resolved = Vec::new();
        for object in state.current.document.objects() {
            if let Some(use_id) = state.current.semantics.object_use(object.id) {
                resolved.push((object.id, use_id, state.current.semantics.effective_definition(object.id)?));
            }
        }
        Ok(resolved)
    }

    /// Steps back one accepted transaction and claims a newer revision.
    ///
    /// # Errors
    /// `closed` after close, `stale_revision` for a stale base or when there is
    /// nothing to undo.
    pub fn undo(&mut self, base: Option<u32>) -> Result<SessionCommit<()>, Error> {
        if self.candidate.is_some() {
            return Err(Error::invalid_input("`undo` is unavailable inside a live transaction; commit or roll back the candidate first"));
        }
        let state = self.state()?;
        if let Some(base) = base
            && base != state.current.document.revision
        {
            return Err(Error::stale(format!(
                "the session is at revision {}, the call was based on {base}",
                state.current.document.revision
            )));
        }
        if state.cursor == 0 {
            return Err(Error::invalid_input("there is no batch to undo"));
        }
        self.restore(state.cursor - 1)
    }

    /// Steps forward one undone transaction and claims a newer revision.
    ///
    /// # Errors
    /// `closed` after close, `stale_revision` for a stale base, or
    /// `invalid_input` when there is nothing to redo.
    pub fn redo(&mut self, base: Option<u32>) -> Result<SessionCommit<()>, Error> {
        if self.candidate.is_some() {
            return Err(Error::invalid_input("`redo` is unavailable inside a live transaction; commit or roll back the candidate first"));
        }
        let state = self.state()?;
        if let Some(base) = base
            && base != state.current.document.revision
        {
            return Err(Error::stale(format!(
                "the session is at revision {}, the call was based on {base}",
                state.current.document.revision
            )));
        }
        if state.cursor + 1 >= state.history.len() {
            return Err(Error::invalid_input("there is no undone batch to redo"));
        }
        self.restore(state.cursor + 1)
    }

    fn restore(&mut self, cursor: usize) -> Result<SessionCommit<()>, Error> {
        let state = self.state()?;
        let target = Arc::clone(&state.history[cursor]);
        let mut working = (*target).clone();
        let revision = state.current.document.revision + 1;
        working.document.stamp(revision)?;
        let report = ChangeReport::between(
            &state.current.document,
            &state.current.styling,
            &state.current.semantics,
            &working.document,
            &working.styling,
            &working.semantics,
        );
        let next = Arc::new(working);
        let state = self.state_mut()?;
        state.cursor = cursor;
        state.current = next;
        self.observation.advance(revision).map_err(observation_error)?;
        self.serial = self.serial.wrapping_add(1);
        let credential = self.credential()?;
        Ok(SessionCommit { result: (), revision, changes: report.changes, styling: report.styling, semantics: report.semantics, credential })
    }

    /// Encodes the current document as canonical text for an explicit save.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the codec's error.
    pub fn save(&self) -> Result<String, Error> {
        let current = &self.state()?.current;
        encode_styled_full_with(&current.document, &current.styling, &current.semantics, &current.construction)
    }

    /// Encodes the state the author currently sees for preview or snapshot text.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the codec's error.
    pub fn view_save(&self) -> Result<String, Error> {
        self.state()?;
        if let Some(candidate) = &self.candidate {
            return encode_styled_full_with(
                &candidate.current.document,
                &candidate.current.styling,
                &candidate.current.semantics,
                &candidate.current.construction,
            );
        }
        self.save()
    }
}

impl Default for DocumentSession {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_transaction_publishes_atomically_and_keeps_history() {
        let mut session = DocumentSession::new();
        assert_eq!(session.revision().unwrap(), 0);
        let pinned = session.snapshot().unwrap();
        let first = session.transact(Some(0), |_| Ok(7)).expect("a clean transaction");
        assert_eq!(first.result, 7);
        assert_eq!(session.revision().unwrap(), 1);
        assert_eq!(pinned.revision(), 0, "the earlier snapshot keeps its revision");
        let undo = session.undo(Some(1)).expect("undo");
        assert_eq!(undo.revision, 2, "undo claims a new revision");
        assert_eq!(session.can_redo().unwrap(), true);
        let redo = session.redo(Some(2)).expect("redo");
        assert_eq!(redo.revision, 3);
        session.close();
        assert!(pinned.read().is_err(), "closing invalidates outstanding snapshots");
        assert!(session.revision().is_err());
    }

    #[test]
    fn styling_survives_transactions_save_undo_and_redo() {
        let mut session = DocumentSession::new();
        let patch = crate::style::MaterialStylePatch { class: Some(crate::style::ShadingClass::Metal), ..Default::default() };
        session
            .transact_styled(Some(0), |_, styling| styling.apply_material_style(0, &patch).map(|_| ()))
            .expect("style transaction");
        let saved = session.save().expect("save");
        assert!(saved.contains("\"styling\""), "styling is written beside the neutral fields");
        let reopened = DocumentSession::open(&saved).expect("reopen");
        let snapshot = reopened.snapshot().expect("snapshot");
        let (_, styling) = snapshot.read_styled().expect("read");
        assert_eq!(styling.style_for(0).class, crate::style::ShadingClass::Metal);
        session.undo(Some(1)).expect("undo");
        assert_eq!(session.save().expect("save").contains("\"styling\""), false, "undo restores the unstyled state");
        session.redo(Some(2)).expect("redo");
        assert!(session.save().expect("save").contains("\"styling\""), "redo restores styling");
    }

    #[test]
    fn credentials_bind_session_generation_serial_and_revision() {
        let mut session = DocumentSession::new();
        let start = session.credential().expect("open session credential");
        let first = session.transact_with_credential(&start, |_, _, _| Ok(())).expect("first commit");
        let c1 = first.credential;
        assert_eq!(c1.session, start.session, "the same session keeps its identity");
        assert_eq!(c1.serial, 1, "a commit advances the monotonic serial");
        assert_eq!(c1.revision, 1);

        // The credential that was consumed can never be replayed.
        let replay = session.transact_with_credential(&start, |_, _, _| Ok(())).expect_err("consumed credential");
        assert_eq!(replay.code(), "stale_revision");
        assert_eq!(session.revision().expect("still open"), 1, "a refused replay changes nothing");

        // A credential from another session is refused as such.
        let mut other = DocumentSession::new();
        let foreign = other.transact_with_credential(&c1, |_, _, _| Ok(())).expect_err("foreign credential");
        assert_eq!(foreign.code(), "stale_session");

        // Undo restores earlier content but claims a newer serial and revision.
        let undone = session.undo(Some(c1.revision)).expect("undo");
        assert!(undone.credential.serial > c1.serial, "undo only moves the serial forward");
        assert!(undone.credential.revision > c1.revision, "undo claims a fresh revision");
        let stale = session.transact_with_credential(&c1, |_, _, _| Ok(())).expect_err("stale plan after undo");
        assert_eq!(stale.code(), "stale_revision");

        // Closing invalidates outstanding credentials.
        let last = session.credential().expect("credential before close");
        session.close();
        assert_eq!(session.check_credential(&last).expect_err("closed").code(), "closed");
    }

    #[test]
    fn candidate_edits_stay_isolated_and_commit_as_one_undo_step() {
        let mut session = DocumentSession::new();
        session.transact(None, |document| { document.add_material("a", "#111111")?; Ok(()) }).expect("first commit");
        let committed = session.save().expect("save");
        assert!(committed.contains("\"a\""));
        let base = session.credential().expect("base credential");
        session.begin_candidate().expect("begin candidate");
        session.transact(None, |document| { document.add_material("b", "#222222")?; Ok(()) }).expect("candidate edit");
        assert_eq!(session.save().expect("save"), committed, "candidate must not leak into committed save");
        assert!(session.view_save().expect("view save").contains("\"b\""));
        let pinned = session.snapshot_candidate().expect("candidate snapshot");
        let committed_candidate = session.commit_candidate().expect("commit candidate");
        assert!(committed_candidate.revision > base.revision);
        assert!(session.save().expect("save").contains("\"b\""));
        assert!(pinned.text().is_ok(), "committed candidate snapshot remains readable");
        let undone = session.undo(None).expect("undo candidate commit");
        assert!(undone.revision > committed_candidate.revision);
        let restored = session.save().expect("save");
        assert!(!restored.contains("\"b\""), "one undo removes the whole candidate");
        assert!(restored.contains("\"a\""), "the committed state before the candidate survives");
    }
}
