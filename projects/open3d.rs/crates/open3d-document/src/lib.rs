//! Open3D document ownership.
//!
//! The document is canonical JSON text owned by the host; this crate decodes
//! it, opens and stamps revisions, and reports what changed. It never runs a
//! domain command and never holds a window or a session.

#![deny(missing_docs)]

pub mod change;
pub mod doc;
pub mod session;

pub use doc::{decode_document, diff_typed, new_document, stamp_typed};
pub use session::{DocumentSession, SessionCommit, Snapshot};
