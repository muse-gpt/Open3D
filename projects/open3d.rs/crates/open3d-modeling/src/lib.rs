//! Open3D modelling domain.
//!
//! Mesh, material, texture and instance authoring commands run against the
//! caller's document copy; summaries, diagnostics and the static OBJ export
//! read the same document. The crate never commits a transaction on its own.

#![deny(missing_docs)]

pub mod check;
pub mod command;
pub mod construction;
mod csg;
pub mod doc;
pub mod face_control;
pub mod garment;
pub mod garment_collision;
pub mod garment_geometry;
pub mod garment_rules;
pub mod garment_skin;
pub mod deform_library;
pub mod hair;
pub mod hair_engine;
pub mod local_chain;
pub mod model;
pub mod styling;
pub mod wardrobe;
