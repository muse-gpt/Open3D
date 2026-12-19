//! Typed animation commands: the document skeleton and stored clips.
//!
//! The rig commands share the wire vocabulary of the neutral skeletal core;
//! hosts project these native values at their own boundary.

pub use media_skeletal_animation::{Hinge, JointRecord, JointRole};

use crate::clip::ClipDeclaration;

/// One animation command in native Rust types.
#[derive(Clone, Debug, PartialEq)]
pub enum AnimationCommand {
    /// Replaces the document skeleton.
    SkeletonSet {
        /// Joint records, parents by name, in numbering order.
        joints: Vec<JointRecord>,
    },
    /// Clears the document skeleton when nothing refers to it.
    SkeletonClear,
    /// Adds a clip to the document.
    ClipAdd {
        /// Clip declaration.
        clip: ClipDeclaration,
    },
    /// Removes a clip by name.
    ClipRemove {
        /// Clip name.
        name: String,
    },
}

/// The document skeleton was declared.
#[derive(Clone, Debug, PartialEq)]
pub struct SkeletonSetResult {
    /// Joints in the skeleton now.
    pub joints: usize,
    /// Author-facing records in numbered order.
    pub records: Vec<JointRecord>,
}

/// The document skeleton was cleared.
#[derive(Clone, Debug, PartialEq)]
pub struct SkeletonClearResult {
    /// Joints in the skeleton now, always zero.
    pub joints: usize,
}

/// One clip was stored.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipAddResult {
    /// Clip name.
    pub name: String,
    /// Clips in the document now.
    pub clips: usize,
}

/// One clip was removed.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipRemoveResult {
    /// Removed clip name.
    pub removed: String,
    /// Clips in the document now.
    pub clips: usize,
}

/// The typed answer of one animation command.
#[derive(Clone, Debug, PartialEq)]
pub enum AnimationResult {
    /// The skeleton was declared.
    SkeletonSet(SkeletonSetResult),
    /// The skeleton was cleared.
    SkeletonClear(SkeletonClearResult),
    /// A clip was stored.
    ClipAdd(ClipAddResult),
    /// A clip was removed.
    ClipRemove(ClipRemoveResult),
}

/// Canonical name of one joint role.
#[must_use]
pub fn joint_role_name(role: JointRole) -> &'static str {
    match role {
        JointRole::Deform => "deform",
        JointRole::Helper => "helper",
    }
}
