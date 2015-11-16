//! Open3D animation domain.
//!
//! Skeletons, clips and the one frame evaluation every other surface reads:
//! the viewport draws the state this crate solves, and the exchange bakes the
//! same clips into a GLB. Nothing here links a window or a rasteriser.

#![deny(missing_docs)]

pub mod clip;
pub mod command;
pub mod doc;
pub mod expression;
pub mod skeletal;

pub use doc::{RenderClip, RenderPose};
