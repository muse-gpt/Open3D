//! Open3D base library.
//!
//! This crate owns the authoring protocol and all product logic: command
//! decoding, the neutral mesh domain calls, rig evaluation and the JSON answers
//! every export surface returns. It never links a JavaScript host, a window or a
//! file-system API, so the desktop addon and the browser module share exactly
//! one implementation.
//!
//! Wire rules: millimetres, Y up, right-handed, local space with an explicit
//! pivot, and stable ids for objects and mesh elements.

#![deny(missing_docs)]

pub mod audio;
pub mod change;
pub mod check;
pub mod clip;
pub mod command;
pub mod contract;
pub mod doc;
pub mod review;
pub mod rigid;
pub mod skeletal_animation;

pub use media_types::Error;
