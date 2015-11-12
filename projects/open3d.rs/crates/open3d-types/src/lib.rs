//! Open3D base types.
//!
//! The leaf crate of the product tree: the frozen authoring contract, the
//! rigid-frame batch vocabulary and the small summary records that modelling
//! and animation both name. It links no product sibling, no heavy media crate,
//! no JSON and no host, so every other crate may depend on it.

#![deny(missing_docs)]

pub mod contract;
pub mod rigid;
pub mod summary;

pub use media_types::Error;

pub use contract::{ContractFormats, ContractIdentity, ContractSpace, ContractSurface, ContractUnits, contract_surface, failure};
pub use rigid::{ComposeRequest, ComposeResult, TransformRequest, TransformResult, RigidFrame, Trs, rotation_from_axis_angle, transform, compose};
pub use summary::{Bounds, MaterialSummary, VertexRecord};
