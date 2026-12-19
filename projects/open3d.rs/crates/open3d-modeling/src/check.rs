//! Deformation and topology health report types shared by every export.
//!
//! The report names what was measured (topology, weights, morphs, rest
//! restoration, hinge limits, strain, anchors and findings). Hosts project the
//! field spelling at their own boundary.

pub use media_mesh::{
    AnchorCheck, AnchorSpec, CheckReport, Finding, LimitCheck, MorphCheck, RestCheck, StrainCheck, TopologyCheck, WeightsCheck,
};
