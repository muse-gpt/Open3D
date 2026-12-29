//! Open3D document ownership.
//!
//! The document is canonical JSON text owned by the host; this crate decodes
//! it, opens and stamps revisions, and reports what changed. It never runs a
//! domain command and never holds a window or a session.

#![deny(missing_docs)]

pub mod change;
pub mod contribution;
pub mod doc;
pub mod semantics;
pub mod session;
pub mod style;

pub use contribution::{AppearanceContribution, SceneContributions};
pub use doc::{
    decode_document, decode_styled, diff_report, diff_typed, encode_styled, encode_styled_full, new_document, stamp_typed,
    StyledDocument,
};
pub use semantics::{Open3dPart, SceneSemantics};
pub use session::{DocumentSession, SessionCommit, SessionCredential, Snapshot};
