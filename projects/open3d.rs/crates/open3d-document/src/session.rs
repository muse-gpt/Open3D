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

use media_mesh::{ChangeSet, MeshDocument};
use media_types::Error;

use crate::doc::decode_document;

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
    document: Arc<MeshDocument>,
    session_closed: Arc<AtomicBool>,
    disposed: Arc<AtomicBool>,
}

impl Snapshot {
    /// Revision this snapshot pinned.
    #[must_use]
    pub fn revision(&self) -> u32 {
        self.document.revision
    }

    /// Reads the pinned document.
    ///
    /// # Errors
    /// Returns `closed` after [`Snapshot::dispose`] or once the owning session
    /// has been closed.
    pub fn read(&self) -> Result<&MeshDocument, Error> {
        if self.disposed.load(Ordering::Acquire) {
            return Err(closed("the snapshot was disposed"));
        }
        if self.session_closed.load(Ordering::Acquire) {
            return Err(closed("the session was closed"));
        }
        Ok(&self.document)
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
    current: Arc<MeshDocument>,
    history: Vec<Arc<MeshDocument>>,
    cursor: usize,
}

/// One resident editing session over a document.
pub struct DocumentSession {
    gate: Arc<AtomicBool>,
    state: Option<SessionState>,
}

impl DocumentSession {
    /// A new session over an empty document at revision zero.
    #[must_use]
    pub fn new() -> Self {
        let current = Arc::new(MeshDocument::new());
        Self {
            gate: Arc::new(AtomicBool::new(false)),
            state: Some(SessionState { history: vec![Arc::clone(&current)], current, cursor: 0 }),
        }
    }

    /// Opens saved document text; the undo branch starts empty.
    ///
    /// # Errors
    /// A malformed or unknown document is refused with the codec's error.
    pub fn open(text: &str) -> Result<Self, Error> {
        let current = Arc::new(decode_document(text)?);
        Ok(Self {
            gate: Arc::new(AtomicBool::new(false)),
            state: Some(SessionState { history: vec![Arc::clone(&current)], current, cursor: 0 }),
        })
    }

    /// Closes the session: every later operation and every outstanding snapshot
    /// is refused as `closed`, and the undo history is dropped.
    pub fn close(&mut self) {
        self.gate.store(true, Ordering::Release);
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
        Ok(self.state()?.current.revision)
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
    /// otherwise the whole transaction is refused as `stale_revision`.
    ///
    /// # Errors
    /// `closed` after close, `stale_revision` for a stale base, or whatever the
    /// closure or final validation reports.
    pub fn transact<R>(
        &mut self,
        base: Option<u32>,
        run: impl FnOnce(&mut MeshDocument) -> Result<R, Error>,
    ) -> Result<SessionCommit<R>, Error> {
        let state = self.state()?;
        let mut working = (*state.current).clone();
        working.begin_edit(base)?;
        let result = run(&mut working)?;
        working.validate()?;
        let changes = working.changes_since(&state.current);
        let revision = working.revision;
        let next = Arc::new(working);
        let state = self.state_mut()?;
        state.history.truncate(state.cursor + 1);
        state.history.push(Arc::clone(&next));
        state.cursor = state.history.len() - 1;
        state.current = next;
        Ok(SessionCommit { result, revision, changes })
    }

    /// Steps back one accepted transaction and claims a newer revision.
    ///
    /// # Errors
    /// `closed` after close, `stale_revision` for a stale base or when there is
    /// nothing to undo.
    pub fn undo(&mut self, base: Option<u32>) -> Result<SessionCommit<()>, Error> {
        let state = self.state()?;
        if let Some(base) = base
            && base != state.current.revision
        {
            return Err(Error::stale(format!(
                "the session is at revision {}, the call was based on {base}",
                state.current.revision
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
            && base != state.current.revision
        {
            return Err(Error::stale(format!(
                "the session is at revision {}, the call was based on {base}",
                state.current.revision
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
        let revision = state.current.revision + 1;
        working.stamp(revision)?;
        let changes = working.changes_since(&state.current);
        let next = Arc::new(working);
        let state = self.state_mut()?;
        state.cursor = cursor;
        state.current = next;
        Ok(SessionCommit { result: (), revision, changes })
    }

    /// Encodes the current document as canonical text for an explicit save.
    ///
    /// # Errors
    /// Refused as `closed` after close, or the codec's error.
    pub fn save(&self) -> Result<String, Error> {
        self.state()?.current.to_json()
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
}
