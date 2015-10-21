//! Open3D facade.
//!
//! Export surfaces and consumers depend on this crate, never on the base
//! library directly. Each module is a pure re-export, so the public paths stay
//! stable when the implementation moves inside `open3d-types`.

#![deny(missing_docs)]

pub use open3d_types as types;

/// Domain failure type shared by every core operation.
pub use open3d_types::Error;

pub mod audio {
    //! Timeline audio tracks, assets, mixing, export and waveforms.
    pub use open3d_types::audio::*;
}

pub mod change {
    //! Document change set types and canonical reason names.
    pub use open3d_types::change::*;
}

pub mod check {
    //! Health check report types and anchors.
    pub use open3d_types::check::*;
}

pub mod clip {
    //! Clip declarations and the shared loop and ease vocabulary.
    pub use open3d_types::clip::*;
}

pub mod command {
    //! Typed authoring commands and their helper records.
    pub use open3d_types::command::*;
}

pub mod contract {
    //! Frozen authoring contract and the one host-readable failure spelling.
    pub use open3d_types::contract::*;
}

pub mod doc {
    //! Document authoring: batches, revisions, summaries, exports and picks.
    pub use open3d_types::doc::*;
}

pub mod review {
    //! Typed render and pick interface with raw pass bytes.
    pub use open3d_types::review::*;
}

pub mod rigid {
    //! Typed rigid-frame batch transforms and compositions.
    pub use open3d_types::rigid::*;
}

pub mod skeletal_animation {
    //! Skeletons, skinning, inverse kinematics and clip sampling.
    pub use open3d_types::skeletal_animation::*;
}
