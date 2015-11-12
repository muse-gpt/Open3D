//! Small summary records shared by the modelling and animation domains.
//!
//! Bounds, material slots and live vertices cross the domain boundary: a
//! modelling preview and an animation evaluation name the same shapes, so the
//! leaf crate owns them once.

use geometry::Vec3;

/// An axis-aligned bounding box in millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    /// Minimum corner.
    pub min: Vec3,
    /// Maximum corner.
    pub max: Vec3,
}
/// One material slot's summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterialSummary {
    /// Slot name.
    pub name: String,
    /// Base colour string.
    pub color: String,
    /// Base colour texture index when assigned.
    pub texture: Option<u16>,
    /// Normal texture index when assigned.
    pub normal_texture: Option<u16>,
    /// Metallic-roughness texture index when assigned.
    pub metallic_roughness_texture: Option<u16>,
}
/// One live vertex: stable id and local position in millimetres.
#[derive(Debug, Clone, PartialEq)]
pub struct VertexRecord {
    /// Stable vertex id.
    pub id: u32,
    /// Local position in millimetres.
    pub position: Vec3,
}
