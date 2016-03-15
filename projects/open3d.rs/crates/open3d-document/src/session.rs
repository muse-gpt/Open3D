//! Resident document session: one live snapshot, atomic transactions, history
//! and handle invalidation on close.
//!
//! Unlike the stateless helpers beside it, a session keeps the decoded
//! document resident. Hosts read immutable snapshots from it, and the viewport
//! and evaluators consume those snapshots directly instead of decoding text
//! on every frame. Text encoding happens only on an explicit save, and decoding
//! only on open.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use media_mesh::{ChangeSet, DefinitionId, MeshDocument, ObjectId};
use media_types::Error;

use crate::doc::{decode_styled, encode_styled_full, StyledDocument};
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
        Ok(())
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
}

struct SessionState {
    current: Arc<StyledDocument>,
    history: Vec<Arc<StyledDocument>>,
    cursor: usize,
}

/// One resident editing session over a document.
pub struct DocumentSession {
    gate: Arc<AtomicBool>,
    state: Option<SessionState>,
    observation: ObservationSession,
    evolution: Evolution,
}

impl DocumentSession {
    /// A new session over an empty document at revision zero.
    #[must_use]
    pub fn new() -> Self {
        let current = Arc::new(StyledDocument {
            document: MeshDocument::new(),
            styling: Styling::default(),
            semantics: SceneSemantics::default(),
        });
        Self {
            gate: Arc::new(AtomicBool::new(false)),
            state: Some(SessionState { history: vec![Arc::clone(&current)], current, cursor: 0 }),
            observation: ObservationSession::new(0),
            evolution: Evolution::new(RunState::initial()),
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
            observation: ObservationSession::new(revision),
            evolution: Evolution::new(RunState::initial()),
        })
    }

    /// Closes the session: every later operation and every outstanding snapshot
    /// is refused as `closed`, and the undo history is dropped.
    pub fn close(&mut self) {
        self.gate.store(true, Ordering::Release);
        self.observation.close();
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

    /// Pins the current revision as an immutable snapshot.
    ///
    /// # Errors
    /// Refused as `closed` once the session is closed.
    pub fn snapshot(&self) -> Result<Snapshot, Error> {
        let state = self.state()?;
        Ok(Snapshot {
            document: Arc::clone(&state.current),
            session_closed: Arc::clone(&self.gate),
            disposed: Arc::new(AtomicBool::new(false)),
        })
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
    /// # Errors
    /// Same refusals as [`DocumentSession::transact`].
    pub fn transact_semantic<R>(
        &mut self,
        base: Option<u32>,
        run: impl FnOnce(&mut MeshDocument, &mut Styling, &mut SceneSemantics) -> Result<R, Error>,
    ) -> Result<SessionCommit<R>, Error> {
        let state = self.state()?;
        let mut working = (*state.current).clone();
        working.document.begin_edit(base)?;
        let result = run(&mut working.document, &mut working.styling, &mut working.semantics)?;
        working.document.validate()?;
        let changes = working.document.changes_since(&state.current.document);
        let revision = working.document.revision;
        let next = Arc::new(working);
        let state = self.state_mut()?;
        state.history.truncate(state.cursor + 1);
        state.history.push(Arc::clone(&next));
        state.cursor = state.history.len() - 1;
        state.current = next;
        self.observation.advance(revision).map_err(observation_error)?;
        Ok(SessionCommit { result, revision, changes })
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
        let changes = working.document.changes_since(&state.current.document);
        let next = Arc::new(working);
        let state = self.state_mut()?;
        state.cursor = cursor;
        state.current = next;
        self.observation.advance(revision).map_err(observation_error)?;
        Ok(SessionCommit { result: (), revision, changes })
    }

    /// Encodes the current document as canonical text for an explicit save.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the codec's error.
    pub fn save(&self) -> Result<String, Error> {
        let current = &self.state()?.current;
        encode_styled_full(&current.document, &current.styling, &current.semantics)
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
}
