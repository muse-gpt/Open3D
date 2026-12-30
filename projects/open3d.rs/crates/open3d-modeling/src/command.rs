//! Typed modelling commands: the mesh, material, texture and instance surface.
//!
//! Commands carry native Rust types and snake_case fields; JavaScript spellings
//! (`kind` tags, camelCase members, optional-field omission) belong to the WAE
//! objects at the export boundary. Each command answers with one typed
//! [`ModelingResult`] variant, so every export surface maps native values
//! instead of re-reading disguised JSON.

use geometry::Vec3;
use open3d_types::{Bounds, Trs};

use crate::deform_library::{DeformEvaluation, DeformLibrary, DeformSetting};
use open3d_document::hairstyle::{HairstyleAsset, ProjectHairstyle};
use crate::doc::MeshSummary;
pub use open3d_document::construction::{ConstructionDefinition, ConstructionOperation, ConstructionParameter, LinearExpression};
pub use crate::hair::HairCard;
pub use open3d_document::style::{
    CornerRef, FilterMode, MaterialStyle, MaterialStylePatch, OutlinePatch, OutlineStyle, OutlineSeams, ShadingClass, SurfaceRegion,
    SurfaceResponse, TextureBinding, TextureBindingPatch, TextureUsageStyle, WrapMode,
};
pub use media_mesh::{
    AutoWeightOptions, Axis, BoneSegment, FaceSelection, FieldBasis, FieldMask, FieldReport, GaussianField, Influence, Modifier, Morph,
    Symmetry, TextureUsage, VertexId, VertexOffset, WeightedVertex,
};
pub use media_mesh::{ModelInstanceRecord, ModelParamValue, ModelPortRecord};
pub use media_mesh::surface::{BezierSpan, EllipsoidShellOptions, ProfileGridOptions, ProfileRow, RuledPatchOptions};

/// One corner UV sample in a `set-uvs` command.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UvSample {
    /// Face the corner belongs to.
    pub face: u32,
    /// Corner index inside the face loop, from zero.
    pub corner: u32,
    /// Atlas coordinates in `0..=1`.
    pub uv: [f32; 2],
}
/// One explicit vertex move in a `move-vertices` command.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VertexMove {
    /// Live vertex id.
    pub vertex: u32,
    /// Delta in local millimetres.
    pub delta: Vec3,
}
/// One modelling command in native Rust types.
#[derive(Clone, Debug, PartialEq)]
pub enum ModelingCommand {
    /// Adds a rectangular box definition.
    AddBoxy {
        /// Definition name.
        name: String,
        /// Full extent on each axis, in millimetres.
        size: Vec3,
    },
    /// Adds a definition from indexed positions and face loops.
    AddMesh {
        /// Definition name.
        name: String,
        /// Local positions in millimetres.
        positions: Vec<Vec3>,
        /// Face loops as indexes into `positions`.
        faces: Vec<Vec<u32>>,
    },
    /// Adds a lofted definition from ordered section rings.
    Loft {
        /// Definition name.
        name: String,
        /// Ordered rings with equal corner counts and winding.
        sections: Vec<Vec<Vec3>>,
        /// A closed profile becomes a tube; an open one stays a sheet.
        closed_profile: bool,
        /// Caps both ends of a closed profile.
        cap_ends: bool,
    },
    /// Adds a swept definition along a path.
    Sweep {
        /// Definition name.
        name: String,
        /// Path the profile travels along, in millimetres.
        path: Vec<Vec3>,
        /// Closed outline in profile space: x across, y up.
        profile: Vec<[f32; 2]>,
        /// Roll reference vector.
        up: Vec3,
        /// One scale per path point; empty means all one.
        scales: Vec<f32>,
        /// One twist per path point in degrees; empty means all zero.
        twist: Vec<f32>,
        /// Caps both ends of the swept tube.
        cap_ends: bool,
    },
    /// Adds a tube along a path with per-point half widths.
    AddTube {
        /// Definition name.
        name: String,
        /// Path points in local millimetres.
        points: Vec<Vec3>,
        /// Half width at each path point, in millimetres.
        radii: Vec<f32>,
        /// Section sides; defaults to eight.
        sides: Option<u32>,
        /// Second-axis ratio; defaults to one.
        aspect: Option<f32>,
        /// Roll reference; defaults to +Z.
        up: Option<Vec3>,
        /// Cap the start; defaults to true.
        cap_start: Option<bool>,
        /// Cap the end; defaults to true.
        cap_end: Option<bool>,
    },
    /// Adds an elliptical profile grid sampled from profile keys and column angles.
    AddProfileGrid {
        /// Definition name.
        name: String,
        /// Profile keys ordered by increasing height.
        profile: Vec<ProfileRow>,
        /// Sampled row count; zero uses the keys themselves.
        rows: Option<u32>,
        /// Column angles in radians, measured from +Z toward +X.
        angles: Vec<f32>,
        /// Wrap the last column back to the first; defaults to true.
        closed_u: Option<bool>,
        /// Cap both ends with pole centres; defaults to false.
        caps: Option<bool>,
        /// Pole offset along Y in millimetres; defaults to zero.
        cap_offset: Option<f32>,
        /// Orient closed surfaces outward by signed volume; defaults to false.
        orient: Option<bool>,
    },
    /// Adds a latitude/longitude ellipsoid.
    AddEllipsoid {
        /// Definition name.
        name: String,
        /// Centre in local millimetres.
        center: Vec3,
        /// Half extents along X, Y and Z, in millimetres.
        radii: Vec3,
        /// Latitude rings; defaults to ten.
        rows: Option<u32>,
        /// Longitude segments; defaults to sixteen.
        columns: Option<u32>,
    },
    /// Bakes one rooted hair card in the scalp definition's local space.
    AddHairCard {
        /// New card definition name.
        name: String,
        /// Scalp control cage definition, not an object placement.
        definition: u32,
        /// Root, shape and sampling in the triangle frame.
        card: HairCard,
    },
    /// Adds a tapered strand along a cubic Bezier centreline.
    AddStrand {
        /// Definition name.
        name: String,
        /// Start control point.
        p0: Vec3,
        /// First handle.
        p1: Vec3,
        /// Second handle.
        p2: Vec3,
        /// End control point.
        p3: Vec3,
        /// Centreline samples minus one.
        steps: u32,
        /// Half width at the start, in millimetres.
        width: f32,
        /// Cross-section thickness, in millimetres.
        thickness: f32,
        /// Start taper factor; defaults to 0.85.
        taper_start: Option<f32>,
        /// End taper factor; defaults to 0.04.
        taper_end: Option<f32>,
        /// Roll reference; defaults to +X.
        up: Option<Vec3>,
    },
    /// Adds a tube sampled along a cubic Bezier centreline with explicit radii.
    AddBezierTube {
        /// Definition name.
        name: String,
        /// Start control point.
        p0: Vec3,
        /// First handle.
        p1: Vec3,
        /// Second handle.
        p2: Vec3,
        /// End control point.
        p3: Vec3,
        /// Centreline samples minus one.
        steps: u32,
        /// Half width at each sample, in millimetres.
        radii: Vec<f32>,
        /// Section sides; defaults to eight.
        sides: Option<u32>,
        /// Second-axis ratio; defaults to one.
        aspect: Option<f32>,
        /// Roll reference; defaults to +Z.
        up: Option<Vec3>,
        /// Cap the start; defaults to true.
        cap_start: Option<bool>,
        /// Cap the end; defaults to true.
        cap_end: Option<bool>,
    },
    /// Adds an open sheet spanning two weighted cubic Bezier chains.
    AddRuledPatch {
        /// Definition name.
        name: String,
        /// Leading boundary chain.
        leading: Vec<BezierSpan>,
        /// Trailing boundary chain.
        trailing: Vec<BezierSpan>,
        /// Samples along the chains, at least two.
        rows: u32,
        /// Samples across the chord, at least two.
        columns: u32,
        /// Middle displacement vector; defaults to zero.
        billow: Option<Vec3>,
        /// Span ramp that pins the billow at both ends; defaults to one.
        ramp: Option<f32>,
        /// Reverses face winding; defaults to false.
        flip: Option<bool>,
    },
    /// Adds an open ellipsoid cap around `+Z`.
    AddEllipsoidPatch {
        /// Definition name.
        name: String,
        /// Cap centre in millimetres.
        center: Vec3,
        /// Radii along X, Y and Z.
        radii: Vec3,
        /// Polar cone angle in radians.
        cone_angle: f32,
        /// Rings between the pole and rim.
        rings: u32,
        /// Segments around the cap.
        segments: u32,
    },
    /// Adds a closed ellipsoid shell patch between two angular edges.
    AddEllipsoidShell {
        /// Definition name.
        name: String,
        /// Shell centre in millimetres.
        center: Vec3,
        /// Outer radii along X, Y and Z.
        outer: Vec3,
        /// Inner radii along X, Y and Z.
        inner: Vec3,
        /// Start azimuth in radians.
        theta_min: f32,
        /// End azimuth in radians.
        theta_max: f32,
        /// Columns across the azimuth range.
        columns: u32,
        /// Rows from the curving edge to the top elevation.
        rows: u32,
        /// Edge elevation at the centre azimuth in radians.
        edge_height: f32,
        /// How much the edge drops toward the azimuth ends.
        edge_slope: f32,
        /// Falloff exponent of the edge opening.
        edge_power: f32,
        /// Top elevation in radians.
        top_elevation: f32,
    },
    /// Bridges two ordered vertex rings.
    Bridge {
        /// Target definition.
        definition: u32,
        /// First ordered ring by vertex id.
        a: Vec<u32>,
        /// Second ordered ring by vertex id.
        b: Vec<u32>,
    },
    /// Marks edges as UV seams.
    MarkSeams {
        /// Target definition.
        definition: u32,
        /// Explicit endpoint pairs.
        edges: Option<Vec<[u32; 2]>>,
        /// Boundary edges of a face region.
        edges_of: Option<FaceSelection>,
    },
    /// Computes a UV atlas.
    Unwrap {
        /// Target definition.
        definition: u32,
        /// Atlas padding in pixels at `resolution`.
        padding: Option<f32>,
        /// Resolution the padding and overlap check are measured at.
        resolution: Option<u32>,
    },
    /// Writes explicit corner UVs.
    SetUvs {
        /// Target definition.
        definition: u32,
        /// Corner samples to write.
        samples: Vec<UvSample>,
    },
    /// Clears all corner UVs.
    ClearUvs {
        /// Target definition.
        definition: u32,
    },
    /// Replaces a definition's skin binding.
    SetWeights {
        /// Target definition.
        definition: u32,
        /// One record per live vertex.
        weights: Vec<WeightedVertex>,
    },
    /// Clears a definition's skin binding.
    ClearWeights {
        /// Target definition.
        definition: u32,
    },
    /// Paints one weight brush stroke.
    PaintWeights {
        /// Target definition.
        definition: u32,
        /// Joint whose weight the stroke writes.
        joint: u32,
        /// Brush centre in local millimetres.
        point: Vec3,
        /// Reach of the stroke in millimetres.
        radius: f32,
        /// Target weight at the centre in `0..=1`.
        weight: f32,
    },
    /// Appends a shape key.
    MorphAdd {
        /// Target definition.
        definition: u32,
        /// Shape key to append.
        morph: Morph,
    },
    /// Sets a shape key's weight.
    MorphWeight {
        /// Target definition.
        definition: u32,
        /// Shape key name.
        name: String,
        /// New weight.
        weight: f32,
    },
    /// Removes a shape key.
    MorphRemove {
        /// Target definition.
        definition: u32,
        /// Shape key name.
        name: String,
    },
    /// Appends a modifier layer.
    ModifierAdd {
        /// Target definition.
        definition: u32,
        /// Layer to append.
        modifier: Modifier,
    },
    /// Removes a modifier layer.
    ModifierRemove {
        /// Target definition.
        definition: u32,
        /// Layer index.
        index: usize,
    },
    /// Replaces a modifier layer in place.
    ModifierUpdate {
        /// Target definition.
        definition: u32,
        /// Layer index.
        index: usize,
        /// Replacement layer.
        modifier: Modifier,
    },
    /// Moves a modifier layer in the stack.
    ModifierReorder {
        /// Target definition.
        definition: u32,
        /// Source index.
        from: usize,
        /// Destination index.
        to: usize,
    },
    /// Bakes a modifier layer into the control cage.
    ModifierApply {
        /// Target definition.
        definition: u32,
        /// Layer index.
        index: usize,
    },
    /// Places a definition as a new object.
    Place {
        /// Placement name.
        name: String,
        /// Source definition.
        definition: u32,
        /// Local transform.
        transform: Trs,
    },
    /// Replaces a placement's local transform.
    TransformObject {
        /// Placement id.
        object: u32,
        /// New local transform.
        transform: Trs,
    },
    /// Shows or hides a placement.
    ShowObject {
        /// Placement id.
        object: u32,
        /// Whether the placement is visible.
        visible: bool,
    },
    /// Extrudes the face containing a point.
    Extrude {
        /// Target definition.
        definition: u32,
        /// Point inside the face, in local millimetres.
        point: Vec3,
        /// Extrusion distance in millimetres.
        distance: f32,
        /// Face lookup tolerance in millimetres.
        tolerance: Option<f32>,
    },
    /// Insets the face containing a point.
    Inset {
        /// Target definition.
        definition: u32,
        /// Point inside the face, in local millimetres.
        point: Vec3,
        /// Inset amount in millimetres.
        amount: f32,
        /// Face lookup tolerance in millimetres.
        tolerance: Option<f32>,
    },
    /// Mirrors a definition across an axis.
    Mirror {
        /// Target definition.
        definition: u32,
        /// Mirror axis.
        axis: Axis,
        /// Weld tolerance in millimetres.
        tolerance: Option<f32>,
    },
    /// Welds near-coincident vertices.
    Weld {
        /// Target definition.
        definition: u32,
        /// Weld tolerance in millimetres.
        tolerance: f32,
    },
    /// Adds a material slot.
    AddMaterial {
        /// Slot name.
        name: String,
        /// Base colour string.
        color: String,
    },
    /// Updates one existing material slot's base colour and PBR scalar factors.
    MaterialUpdate {
        /// Slot index.
        slot: u16,
        /// New base colour string; `None` keeps the current colour.
        color: Option<String>,
        /// Scalar metallic factor in `[0, 1]`; `None` keeps the current factor.
        metallic_factor: Option<f32>,
        /// Scalar roughness factor in `[0, 1]`; `None` keeps the current factor.
        roughness_factor: Option<f32>,
        /// Tangent-space normal map XY strength; `None` keeps the current strength.
        normal_scale: Option<f32>,
    },
    /// Embeds a texture.
    TextureAdd {
        /// Texture name.
        name: String,
        /// Media type; only `image/png` is accepted.
        media_type: Option<String>,
        /// File bytes as standard base64.
        data: String,
    },
    /// Assigns a texture slot to a material map.
    TextureAssign {
        /// Material slot.
        slot: u16,
        /// Texture index, or `None` to clear.
        texture: Option<u16>,
        /// Which map to fill.
        usage: TextureUsage,
    },
    /// Records or replaces one placed model instance's metadata.
    RecordModel {
        /// Persisted instance record.
        record: ModelInstanceRecord,
    },
    /// Removes one model instance record by path.
    ForgetModel {
        /// Instance path.
        path: String,
    },
    /// Removes one placement; placements driven by a clip are refused.
    RemoveObject {
        /// Placement id.
        object: u32,
    },
    /// Removes one definition; used or animated definitions are refused.
    RemoveDefinition {
        /// Definition id.
        definition: u32,
    },
    /// Assigns one or more faces to a material slot.
    AssignMaterial {
        /// Target definition.
        definition: u32,
        /// Point inside the face to assign.
        point: Option<Vec3>,
        /// Face selection instead of a point.
        by: Option<FaceSelection>,
        /// Material slot.
        slot: u16,
        /// Face lookup tolerance in millimetres.
        tolerance: Option<f32>,
    },
    /// Sets or clears a placement's material override.
    OverrideMaterial {
        /// Placement id.
        object: u32,
        /// Source material slot.
        slot: u16,
        /// Replacement slot, or `None` to clear.
        material: Option<u16>,
    },
    /// Queries the faces a selection names.
    SelectFaces {
        /// Target definition.
        definition: u32,
        /// Face selection.
        by: FaceSelection,
    },
    /// Stores a face region under a name.
    GroupFaces {
        /// Target definition.
        definition: u32,
        /// Group name.
        name: String,
        /// Region to store.
        by: FaceSelection,
    },
    /// Removes a named face group.
    UngroupFaces {
        /// Target definition.
        definition: u32,
        /// Group name.
        name: String,
    },
    /// Bevels one or more edges.
    Bevel {
        /// Target definition.
        definition: u32,
        /// Bevel width in millimetres.
        width: f32,
        /// Segment count; this build accepts one.
        segments: u32,
        /// Explicit endpoint pairs, in author order.
        edges: Option<Vec<[u32; 2]>>,
        /// Boundary edges of a face region.
        edges_of: Option<FaceSelection>,
    },
    /// Converts a local point of a placement into world space.
    WorldPoint {
        /// Placement id.
        object: u32,
        /// Point in local millimetres.
        point: Vec3,
    },
    /// Moves a batch of vertices.
    MoveVertices {
        /// Target definition.
        definition: u32,
        /// Live vertex ids moving by `delta`.
        vertices: Vec<u32>,
        /// Shared delta in local millimetres.
        delta: Option<Vec3>,
        /// Per-vertex deltas.
        moves: Option<Vec<VertexMove>>,
    },
    /// Laplacian smooths selected vertices.
    SmoothVertices {
        /// Target definition.
        definition: u32,
        /// Live vertex ids to smooth.
        vertices: Vec<u32>,
        /// Iteration count, defaulting to one.
        iterations: Option<u32>,
        /// Blend strength in `0..=1`, defaulting to 0.5.
        strength: Option<f32>,
    },
    /// Deletes vertices together with the faces using them.
    DeleteVertices {
        /// Target definition.
        definition: u32,
        /// Live vertex ids to remove.
        vertices: Vec<u32>,
    },
    /// Applies an ordered stack of Gaussian shape fields to a definition.
    SculptField {
        /// Target definition.
        definition: u32,
        /// Fields applied in order.
        fields: Vec<GaussianField>,
    },
    /// Bakes an ordered stack of Gaussian shape fields into a new shape key.
    MorphFieldAdd {
        /// Target definition.
        definition: u32,
        /// Shape key name.
        name: String,
        /// Initial weight; defaults to zero.
        weight: Option<f32>,
        /// Fields whose accumulated displacement becomes the shape key.
        fields: Vec<GaussianField>,
    },
    /// Binds automatic inverse-distance skin weights to a definition.
    AutoWeights {
        /// Target definition.
        definition: u32,
        /// Bone segments grouped by joint index; several segments may share a joint.
        segments: Vec<BoneSegment>,
        /// Distance bias in millimetres; must be greater than zero.
        bias: f32,
        /// Inverse-distance power; must be greater than zero.
        power: f32,
        /// Maximum influences per vertex; defaults to four.
        max_influences: Option<u32>,
        /// Normalized weight threshold; defaults to zero.
        threshold: Option<f32>,
        /// Maximum bone-segment distance in millimetres; farther joints are skipped.
        max_distance: Option<f32>,
        /// Live vertex ids whose existing weights are kept untouched.
        locked: Option<Vec<u32>>,
    },
    /// Bakes one rigid turn about a pivot into a new shape key.
    MorphRotateAdd {
        /// Target definition.
        definition: u32,
        /// Shape key name.
        name: String,
        /// Pivot in local millimetres.
        pivot: Vec3,
        /// Turn axis in local space; must be non-zero.
        axis: Vec3,
        /// Turn angle in degrees, right-handed about the axis.
        degrees: f32,
        /// Initial weight; defaults to zero.
        weight: Option<f32>,
        /// Vertices the turn moves; absent moves all live vertices.
        mask: Option<FieldMask>,
    },
    /// Attaches one model instance to a named host port with a rigid offset.
    AttachModel {
        /// Attached child instance path.
        child: String,
        /// Host instance path.
        host: String,
        /// Host port name.
        port: String,
        /// Required capability; defaults to the port's declared capability.
        capability: Option<String>,
        /// Required interface version; defaults to the port's declared version.
        version: Option<u32>,
        /// Rigid offset relative to the port.
        offset: Trs,
    },
    /// Detaches one model instance while keeping its definitions.
    DetachModel {
        /// Attached child instance path.
        path: String,
    },
    /// Replaces one model instance's root placement.
    SetModelRoot {
        /// Model instance path.
        path: String,
        /// New root transform relative to world space.
        transform: Trs,
    },
    /// Declares one port's capability and interface version.
    SetModelPort {
        /// Model instance path.
        path: String,
        /// Port name.
        port: String,
        /// Capability the port provides.
        capability: String,
        /// Interface version of the capability.
        version: u32,
    },
    /// Creates a persisted parametric construction and evaluates it into a definition.
    ConstructionDefine {
        /// Definition name.
        name: String,
        /// Named dimensions with inclusive ranges.
        parameters: Vec<ConstructionParameter>,
        /// Ordered author operations.
        operations: Vec<ConstructionOperation>,
        /// Optional local origin expressions.
        local_origin: Option<[LinearExpression; 3]>,
        /// Optional named operation-index sets.
        selection_sets: Option<std::collections::BTreeMap<String, Vec<u32>>>,
    },
    /// Changes one construction parameter and re-evaluates its definition.
    ConstructionSetParameter {
        /// Definition id carrying the construction.
        definition: u32,
        /// Parameter name.
        name: String,
        /// New value inside the declared range.
        value: f32,
    },
    /// Replaces the named selection sets without changing evaluated geometry.
    ConstructionSetSelectionSets {
        /// Definition id carrying the construction.
        definition: u32,
        /// Complete replacement map of named selection sets.
        selection_sets: std::collections::BTreeMap<String, Vec<u32>>,
    },
    /// Removes one authored operation and re-evaluates the construction.
    ConstructionRemoveOperation {
        /// Definition id carrying the construction.
        definition: u32,
        /// Operation index to remove.
        index: u32,
    },
    /// Replaces one authored operation in place and re-evaluates the construction.
    ConstructionReplaceOperation {
        /// Definition id carrying the construction.
        definition: u32,
        /// Operation index to replace.
        index: u32,
        /// Replacement operation.
        operation: ConstructionOperation,
    },
    /// Drops the construction source while keeping the last evaluated mesh static.
    ConstructionRemove {
        /// Definition id whose construction source is removed.
        definition: u32,
    },
    /// Saves or replaces the project's deformation library and resets readings.
    DeformDefine {
        /// Complete deformation asset library.
        library: DeformLibrary,
    },
    /// Changes one saved project deformation reading after validating limits.
    DeformSetValue {
        /// Parameter name.
        parameter: String,
        /// New reading inside the declared range.
        value: f32,
    },
    /// Clears all saved deformation readings back to zero.
    DeformReset,
    /// Saves one independent hairstyle asset document; an existing asset is refused.
    HairstyleDefine {
        /// Complete hairstyle asset document.
        asset: HairstyleAsset,
    },
    /// Replaces the existing hairstyle asset while preserving its mounted state.
    HairstyleReplace {
        /// Complete replacement hairstyle asset document.
        asset: HairstyleAsset,
    },
    /// Mounts the saved hairstyle asset so it contributes strands.
    HairstyleMount,
    /// Unmounts the hairstyle while keeping its saved asset document.
    HairstyleUnmount,
    /// Applies a partial cel-shading style to a material slot.
    SetMaterialStyle {
        /// Material slot index.
        slot: u16,
        /// Partial parameters merged over the current style.
        patch: MaterialStylePatch,
    },
    /// Declares one mask-selected region on the shared surface of a definition.
    DefineSurfaceRegion {
        /// Definition whose shared surface carries the region.
        definition: u32,
        /// Region name, unique inside that surface.
        key: String,
        /// Material slot whose texture table supplies the mask.
        slot: u16,
        /// Canonical usage whose mask selects the region.
        mask_usage: TextureUsageStyle,
        /// Mask channel that gates the region: `r`, `g`, `b` or `a`.
        channel: char,
    },
    /// Writes a local response patch onto one named surface region.
    SetSurfacePatch {
        /// Caller-chosen patch identity that `RemoveSurfacePatch` clears.
        id: String,
        /// Object the host was looking at when it authored the patch.
        object: u32,
        /// Definition the region belongs to.
        definition: u32,
        /// Region the patch writes onto.
        region: String,
        /// Local response replacements merged into the region.
        patch: SurfaceResponse,
    },
    /// Clears the response one surface patch authored, keeping its region bound.
    RemoveSurfacePatch {
        /// Patch identity previously passed to `SetSurfacePatch`.
        id: String,
    },
    /// Applies a partial style override to one object's material slot.
    SetObjectMaterialStyle {
        /// Object id the override belongs to.
        object: u32,
        /// Material slot index.
        slot: u16,
        /// Partial parameters merged over the slot/source override.
        patch: MaterialStylePatch,
    },
    /// Removes one object's material override so the object inherits its slot again.
    ClearObjectMaterialStyle {
        /// Object id whose override is removed.
        object: u32,
        /// Material slot index.
        slot: u16,
    },
    /// Assigns or clears a styling texture binding and its sampler settings.
    SetTextureBinding {
        /// Material slot index.
        slot: u16,
        /// Which map the binding fills.
        usage: TextureUsageStyle,
        /// Texture index, or `None` to clear the binding.
        texture: Option<u16>,
        /// Sampler fields to apply.
        patch: TextureBindingPatch,
    },
    /// Applies a partial update to the global outline settings.
    SetOutline {
        /// Partial outline update.
        patch: OutlinePatch,
    },
    /// Sets or clears one material slot's outline override.
    SetMaterialOutline {
        /// Material slot index.
        slot: u16,
        /// Partial override, or `None` to clear it.
        patch: Option<OutlinePatch>,
    },
    /// Sets or clears one named face group's outline override.
    SetGroupOutline {
        /// Definition the group belongs to.
        definition: u32,
        /// Existing face group name.
        group: String,
        /// Partial override, or `None` to clear it.
        patch: Option<OutlinePatch>,
    },
    /// Writes absolute custom normals on face corners.
    SetCornerNormals {
        /// Target definition.
        definition: u32,
        /// Corner normals to store.
        normals: Vec<CornerNormalSample>,
    },
    /// Writes absolute custom normals on vertices.
    SetVertexNormals {
        /// Target definition.
        definition: u32,
        /// Vertex normals to store.
        normals: Vec<VertexNormalSample>,
    },
    /// Adds a local delta to selected corner normals and normalises them.
    OffsetNormals {
        /// Target definition.
        definition: u32,
        /// Corners to adjust.
        corners: Vec<CornerRef>,
        /// Offset added before normalisation.
        delta: Vec3,
    },
    /// Relaxes selected corner normals towards their shared-vertex neighbours.
    RelaxNormals {
        /// Target definition.
        definition: u32,
        /// Corners to relax; absent relaxes every corner.
        corners: Option<Vec<CornerRef>>,
        /// Smoothing iterations; defaults to one.
        iterations: Option<u32>,
        /// Blend towards the neighbour average; defaults to 0.5.
        strength: Option<f32>,
    },
    /// Clears all custom normals of one definition.
    ClearNormals {
        /// Target definition.
        definition: u32,
    },
    /// Validates custom normals and reports alignment with the geometry.
    ValidateNormals {
        /// Optional definition filter; absent checks every definition.
        definition: Option<u32>,
    },
}

/// One absolute corner normal in a style write.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CornerNormalSample {
    /// Face id.
    pub face: u32,
    /// Corner index inside the face loop.
    pub corner: u32,
    /// Desired normal direction; normalised before storing.
    pub normal: [f32; 3],
}

/// One absolute vertex normal in a style write.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VertexNormalSample {
    /// Live vertex id.
    pub vertex: u32,
    /// Desired normal direction; normalised before storing.
    pub normal: [f32; 3],
}

/// A model instance was attached to a host port.
#[derive(Clone, Debug, PartialEq)]
pub struct AttachModelResult {
    /// Attached child path.
    pub child: String,
    /// Host instance path.
    pub host: String,
    /// Host port name.
    pub port: String,
    /// Capability the relation was bound to.
    pub capability: String,
    /// Interface version the relation was bound to.
    pub version: u32,
}

/// A model instance was detached from its host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetachModelResult {
    /// Detached instance path.
    pub path: String,
    /// Whether the instance had an attachment to remove.
    pub detached: bool,
}

/// A model instance root placement or port contract was updated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelPathResult {
    /// Model instance path.
    pub path: String,
}

/// One definition was created or edited; carries its preview.
#[derive(Clone, Debug, PartialEq)]
pub struct DefinitionResult {
    /// Definition id.
    pub definition: u32,
    /// Counts and bounds after the edit.
    pub preview: MeshSummary,
}

/// A tube sampled from a cubic Bezier centreline.
#[derive(Clone, Debug, PartialEq)]
pub struct BezierTubeResult {
    /// Definition id.
    pub definition: u32,
    /// Counts and bounds after the edit.
    pub preview: MeshSummary,
    /// Centreline samples from `t = 0` to `1`, in local millimetres.
    pub samples: Vec<Vec3>,
}

/// Seams were marked on a definition.
#[derive(Clone, Debug, PartialEq)]
pub struct SeamResult {
    /// Definition id.
    pub definition: u32,
    /// Number of seam edges after the edit.
    pub seams: usize,
    /// Counts and bounds after the edit.
    pub preview: MeshSummary,
}

/// One UV unwrap report.
#[derive(Clone, Debug, PartialEq)]
pub struct UnwrapResult {
    /// Definition id.
    pub definition: u32,
    /// Connected UV islands.
    pub islands: usize,
    /// Faces measured.
    pub faces: usize,
    /// Faces left without a complete set of coordinates.
    pub missing: Vec<u32>,
    /// Corners outside the unit square.
    pub outside: usize,
    /// Faces whose normal opposes the island's dominant direction.
    pub flipped: Vec<u32>,
    /// Atlas cells claimed by more than one face at `resolution`.
    pub overlap_cells: usize,
    /// Resolution the padding and overlap check used.
    pub resolution: u32,
    /// Counts and bounds after the edit.
    pub preview: MeshSummary,
}

/// Corner UVs were written to a definition.
#[derive(Clone, Debug, PartialEq)]
pub struct UvWriteResult {
    /// Definition id.
    pub definition: u32,
    /// Corners written.
    pub corners: usize,
    /// Counts and bounds after the edit.
    pub preview: MeshSummary,
}

/// A binding now covers `weighted` vertices.
#[derive(Clone, Debug, PartialEq)]
pub struct WeightedResult {
    /// Definition id.
    pub definition: u32,
    /// Vertices carrying weights.
    pub weighted: usize,
    /// Counts and bounds after the edit.
    pub preview: MeshSummary,
}

/// A weight brush stroke touched `painted` vertices.
#[derive(Clone, Debug, PartialEq)]
pub struct PaintedWeightsResult {
    /// Definition id.
    pub definition: u32,
    /// Vertices touched by the stroke.
    pub painted: usize,
    /// Counts and bounds after the edit.
    pub preview: MeshSummary,
}

/// A shape key was added by name.
#[derive(Clone, Debug, PartialEq)]
pub struct MorphAddResult {
    /// Definition id.
    pub definition: u32,
    /// Shape-key index.
    pub index: usize,
    /// Counts and bounds after the edit.
    pub preview: MeshSummary,
}

/// A shape key's weight changed.
#[derive(Clone, Debug, PartialEq)]
pub struct MorphWeightResult {
    /// Definition id.
    pub definition: u32,
    /// Effective weight after the edit.
    pub weight: f32,
    /// Counts and bounds after the edit.
    pub preview: MeshSummary,
}

/// A shape key was removed.
#[derive(Clone, Debug, PartialEq)]
pub struct MorphRemoveResult {
    /// Definition id.
    pub definition: u32,
    /// Name of the removed shape key.
    pub name: String,
    /// Counts and bounds after the edit.
    pub preview: MeshSummary,
}

/// A shape key was baked from fields or a rigid turn.
#[derive(Clone, Debug, PartialEq)]
pub struct MorphBakeResult {
    /// Definition id.
    pub definition: u32,
    /// Shape-key index.
    pub index: usize,
    /// Non-zero offsets stored in the key.
    pub offsets: usize,
    /// Counts and bounds after the edit.
    pub preview: MeshSummary,
}

/// A modifier layer was added.
#[derive(Clone, Debug, PartialEq)]
pub struct ModifierAddResult {
    /// Definition id.
    pub definition: u32,
    /// Where the layer sits.
    pub index: usize,
    /// Layers in the stack now.
    pub modifiers: usize,
    /// Counts and bounds after the edit.
    pub preview: MeshSummary,
}

/// A modifier layer was removed.
#[derive(Clone, Debug, PartialEq)]
pub struct ModifierRemoveResult {
    /// Definition id.
    pub definition: u32,
    /// Kind name of the removed layer.
    pub removed: String,
    /// Layers in the stack now.
    pub modifiers: usize,
    /// Counts and bounds after the edit.
    pub preview: MeshSummary,
}

/// A modifier layer was replaced.
#[derive(Clone, Debug, PartialEq)]
pub struct ModifierUpdateResult {
    /// Definition id.
    pub definition: u32,
    /// Layer index replaced.
    pub index: usize,
    /// Layers in the stack now.
    pub modifiers: usize,
    /// Counts and bounds after the edit.
    pub preview: MeshSummary,
}

/// A modifier layer moved in the stack.
#[derive(Clone, Debug, PartialEq)]
pub struct ModifierReorderResult {
    /// Definition id.
    pub definition: u32,
    /// Source index.
    pub from: usize,
    /// Destination index.
    pub to: usize,
    /// Counts and bounds after the edit.
    pub preview: MeshSummary,
}

/// A modifier layer was baked into the control cage.
#[derive(Clone, Debug, PartialEq)]
pub struct ModifierApplyResult {
    /// Definition id.
    pub definition: u32,
    /// Layers left after the bake.
    pub modifiers: usize,
    /// Counts and bounds after the edit.
    pub preview: MeshSummary,
}

/// A placement was created or transformed.
#[derive(Clone, Debug, PartialEq)]
pub struct PlacementResult {
    /// Placement id.
    pub object: u32,
    /// World bounds, or `None` when nothing visible was drawn.
    pub world_bounds: Option<Bounds>,
}

/// A placement's visibility changed.
#[derive(Clone, Debug, PartialEq)]
pub struct ShowObjectResult {
    /// Placement id.
    pub object: u32,
    /// Visibility after the edit.
    pub visible: bool,
}

/// A face-addressed verb edited a definition.
#[derive(Clone, Debug, PartialEq)]
pub struct FaceEditResult {
    /// Definition id.
    pub definition: u32,
    /// Face the point addressed.
    pub face: u32,
    /// Counts and bounds after the edit.
    pub preview: MeshSummary,
}

/// A material slot was created.
#[derive(Clone, Debug, PartialEq)]
pub struct MaterialResult {
    /// Slot index.
    pub slot: u16,
    /// Slot name.
    pub name: String,
    /// Base colour string.
    pub color: String,
}

/// One or more faces were assigned to a material slot.
#[derive(Clone, Debug, PartialEq)]
pub struct AssignMaterialResult {
    /// Definition id.
    pub definition: u32,
    /// First assigned face when the verb reached at least one.
    pub face: Option<u32>,
    /// Every face the assignment reached, ascending.
    pub faces: Vec<u32>,
    /// Material slot assigned.
    pub slot: u16,
}

/// One embedded texture was stored.
#[derive(Clone, Debug, PartialEq)]
pub struct TextureAddResult {
    /// Texture index.
    pub texture: u16,
    /// Texture name.
    pub name: String,
    /// Decoded byte count.
    pub bytes: usize,
}

/// One material map was pointed at a texture or cleared.
#[derive(Clone, Debug, PartialEq)]
pub struct TextureAssignResult {
    /// Material slot.
    pub slot: u16,
    /// Texture index, or `None` when the map was cleared.
    pub texture: Option<u16>,
    /// Which map changed.
    pub usage: TextureUsage,
}

/// A model instance record was written or replaced.
#[derive(Clone, Debug, PartialEq)]
pub struct RecordModelResult {
    /// Instance path.
    pub path: String,
    /// Records in the document now.
    pub models: usize,
}

/// A model instance record removal was answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgetModelResult {
    /// Instance path named by the command.
    pub path: String,
    /// Whether a record existed and was removed.
    pub removed: bool,
    /// Records in the document now.
    pub models: usize,
}

/// A placement was removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoveObjectResult {
    /// Removed placement id.
    pub object: u32,
    /// Removed placement name.
    pub name: String,
}

/// A definition was removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoveDefinitionResult {
    /// Removed definition id.
    pub definition: u32,
    /// Removed definition name.
    pub name: String,
}

/// A placement material override was set or cleared.
#[derive(Clone, Debug, PartialEq)]
pub struct OverrideMaterialResult {
    /// Placement id.
    pub object: u32,
    /// Source slot the override applies to.
    pub slot: u16,
    /// Replacement slot, or `None` when the override was cleared.
    pub material: Option<u16>,
}

/// A face selection was answered.
#[derive(Clone, Debug, PartialEq)]
pub struct SelectionResult {
    /// Definition id.
    pub definition: u32,
    /// Faces named by the selection, ascending.
    pub faces: Vec<u32>,
}

/// A named face region was stored.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupFacesResult {
    /// Definition id.
    pub definition: u32,
    /// Group name.
    pub name: String,
    /// Faces the region names, ascending.
    pub faces: Vec<u32>,
    /// Counts and bounds after the edit.
    pub preview: MeshSummary,
}

/// A named face region was removed.
#[derive(Clone, Debug, PartialEq)]
pub struct UngroupFacesResult {
    /// Definition id.
    pub definition: u32,
    /// Group name.
    pub name: String,
    /// Whether the group existed.
    pub removed: bool,
}

/// A local point mapped into world space.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldPointResult {
    /// Placement id.
    pub object: u32,
    /// World point in millimetres.
    pub point: Vec3,
}

/// Vertices moved by a batch.
#[derive(Clone, Debug, PartialEq)]
pub struct MovedVerticesResult {
    /// Definition id.
    pub definition: u32,
    /// Vertices moved.
    pub moved: usize,
    /// Counts and bounds after the edit.
    pub preview: MeshSummary,
}

/// Vertices were smoothed.
#[derive(Clone, Debug, PartialEq)]
pub struct SmoothedVerticesResult {
    /// Definition id.
    pub definition: u32,
    /// Distinct vertices smoothed.
    pub smoothed: usize,
    /// Iterations applied.
    pub iterations: u32,
    /// Counts and bounds after the edit.
    pub preview: MeshSummary,
}

/// Vertices were deleted.
#[derive(Clone, Debug, PartialEq)]
pub struct DeletedVerticesResult {
    /// Definition id.
    pub definition: u32,
    /// Vertices removed.
    pub deleted: usize,
    /// Counts and bounds after the edit.
    pub preview: MeshSummary,
}

/// A definition was chamfered.
#[derive(Clone, Debug, PartialEq)]
pub struct BevelResult {
    /// Definition id.
    pub definition: u32,
    /// How many edges the chamfer consumed.
    pub edges: usize,
    /// Counts and bounds after the edit.
    pub preview: MeshSummary,
}

/// One layer of a shape field stack.
#[derive(Clone, Debug, PartialEq)]
pub struct ShapeFieldLayer {
    /// Vertices moved by this layer.
    pub affected: usize,
    /// Largest displacement magnitude in millimetres.
    pub max_displacement: f32,
}

/// A shape field stack ran against a definition.
#[derive(Clone, Debug, PartialEq)]
pub struct SculptFieldResult {
    /// Definition id.
    pub definition: u32,
    /// Vertices moved across all layers.
    pub affected: usize,
    /// Per-layer outcome, in execution order.
    pub layers: Vec<ShapeFieldLayer>,
    /// Counts and bounds after the edit.
    pub preview: MeshSummary,
}

/// Automatic skin weights were bound to a definition.
#[derive(Clone, Debug, PartialEq)]
pub struct AutoWeightsResult {
    /// Definition id.
    pub definition: u32,
    /// Vertices carrying weights afterwards.
    pub bound: usize,
    /// Vertices left unbound, ascending.
    pub unbound: Vec<u32>,
    /// Locked vertices that kept their existing weights.
    pub locked: usize,
    /// Influences removed by the threshold before normalization.
    pub trimmed: usize,
    /// Counts and bounds after the edit.
    pub preview: MeshSummary,
}

/// A material slot's style after a style write.
#[derive(Clone, Debug, PartialEq)]
pub struct MaterialStyleResult {
    /// Material slot index.
    pub slot: u16,
    /// Effective style after the write.
    pub style: MaterialStyle,
}

/// A texture binding after an assignment or clear.
#[derive(Clone, Debug, PartialEq)]
pub struct TextureBindingResult {
    /// Material slot index.
    pub slot: u16,
    /// Usage that changed.
    pub usage: TextureUsageStyle,
    /// Stored binding, or `None` when the binding was cleared.
    pub binding: Option<TextureBinding>,
}

/// Global outline settings after an update.
#[derive(Clone, Debug, PartialEq)]
pub struct OutlineStyleResult {
    /// Effective global outline.
    pub style: OutlineStyle,
}

/// A surface region after a declaration.
#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceRegionResult {
    /// Definition whose shared surface carries the region.
    pub definition: u32,
    /// Shared surface the region was written onto.
    pub surface: String,
    /// Region name inside that surface.
    pub region: String,
    /// Effective region after the write.
    pub declared: SurfaceRegion,
}

/// A surface patch after a write.
#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceResponseResult {
    /// Caller-chosen patch identity.
    pub id: String,
    /// Shared surface the patched region lives on.
    pub surface: String,
    /// Region the patch wrote onto.
    pub region: String,
    /// Effective region after the patch.
    pub patched: SurfaceRegion,
}

/// The answer of clearing one surface patch.
#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceResponseRemovedResult {
    /// Patch identity that was cleared.
    pub id: String,
    /// Whether any region carried that patch.
    pub removed: bool,
}

/// One material slot's unresolved outline override state.
#[derive(Clone, Debug, PartialEq)]
pub struct MaterialOutlineResult {
    /// Material slot index.
    pub slot: u16,
    /// Resolved outline when an override is stored, `None` when cleared.
    pub style: Option<OutlineStyle>,
}

/// One face group's unresolved outline override state.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupOutlineResult {
    /// Definition id.
    pub definition: u32,
    /// Face group name.
    pub group: String,
    /// Resolved outline when an override is stored, `None` when cleared.
    pub style: Option<OutlineStyle>,
}

/// How many custom normals a write left or touched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NormalsWriteResult {
    /// Definition id.
    pub definition: u32,
    /// Corners touched or stored by this command.
    pub corners: usize,
    /// Vertices touched or stored by this command.
    pub vertices: usize,
}

/// Validation summary of one or every definition's custom normals.
#[derive(Clone, Debug, PartialEq)]
pub struct NormalsReport {
    /// Definition filter, or `None` when every definition was checked.
    pub definition: Option<u32>,
    /// Stored corner normals checked.
    pub corners: usize,
    /// Stored vertex normals checked.
    pub vertices: usize,
    /// Normals pointing against their geometric face normal.
    pub flipped: usize,
    /// Normals that are non-finite, degenerate or not unit length.
    pub invalid: usize,
    /// Entries naming a missing face, corner or vertex.
    pub unreferenced: usize,
    /// Mean dot product between custom and geometric normals.
    pub mean_alignment: f32,
}

/// Result of creating or re-evaluating a persisted construction.
#[derive(Clone, Debug, PartialEq)]
pub struct ConstructionResult {
    /// Definition id the construction evaluates into.
    pub definition: u32,
    /// Display name.
    pub name: String,
    /// Current parameters.
    pub parameters: Vec<ConstructionParameter>,
    /// Operation count.
    pub operations: usize,
    /// Evaluated mesh summary.
    pub preview: MeshSummary,
}

/// Result of removing a construction source.
#[derive(Clone, Debug, PartialEq)]
pub struct ConstructionRemovedResult {
    /// Definition id whose source was removed.
    pub definition: u32,
    /// Whether a source record existed.
    pub removed: bool,
    /// Mesh summary that stays in the document.
    pub preview: MeshSummary,
}

/// Result of saving or evaluating the project deformation library.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectDeformResult {
    /// Saved library name.
    pub library: String,
    /// Sparse non-default readings currently stored.
    pub settings: Vec<DeformSetting>,
    /// Full evaluated offsets and per-scope summaries.
    pub evaluation: DeformEvaluation,
}

/// Result of saving, replacing, mounting or unmounting the project hairstyle.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectHairstyleResult {
    /// Saved asset document and mount state.
    pub hairstyle: ProjectHairstyle,
}

/// The typed answer of one modelling command, mirroring the command directory.
#[derive(Clone, Debug, PartialEq)]
pub enum ModelingResult {
    /// A box definition was added.
    AddBoxy(DefinitionResult),
    /// An indexed mesh definition was added.
    AddMesh(DefinitionResult),
    /// A lofted definition was added.
    Loft(DefinitionResult),
    /// A swept definition was added.
    Sweep(DefinitionResult),
    /// A tube definition was added.
    AddTube(DefinitionResult),
    /// A profile-grid definition was added.
    AddProfileGrid(DefinitionResult),
    /// An ellipsoid definition was added.
    AddEllipsoid(DefinitionResult),
    /// A strand definition was added.
    AddStrand(DefinitionResult),
    /// A rooted hair card was baked into a new definition.
    AddHairCard(DefinitionResult),
    /// A Bezier tube definition was added.
    AddBezierTube(BezierTubeResult),
    /// A ruled billow patch definition was added.
    AddRuledPatch(DefinitionResult),
    /// An ellipsoid cap definition was added.
    AddEllipsoidPatch(DefinitionResult),
    /// A closed ellipsoid shell definition was added.
    AddEllipsoidShell(DefinitionResult),
    /// Two vertex rings were bridged.
    Bridge(DefinitionResult),
    /// Seam edges were marked.
    MarkSeams(SeamResult),
    /// A definition was unwrapped.
    Unwrap(UnwrapResult),
    /// Corner UVs were written.
    SetUvs(UvWriteResult),
    /// Corner UVs were cleared.
    ClearUvs(DefinitionResult),
    /// Skin weights were written.
    SetWeights(WeightedResult),
    /// Skin weights were cleared.
    ClearWeights(WeightedResult),
    /// Weights were painted around a point.
    PaintWeights(PaintedWeightsResult),
    /// A shape key was added.
    MorphAdd(MorphAddResult),
    /// A shape key's weight changed.
    MorphWeight(MorphWeightResult),
    /// A shape key was removed.
    MorphRemove(MorphRemoveResult),
    /// A modifier layer was added.
    ModifierAdd(ModifierAddResult),
    /// A modifier layer was removed.
    ModifierRemove(ModifierRemoveResult),
    /// A modifier layer was updated.
    ModifierUpdate(ModifierUpdateResult),
    /// A modifier layer moved in the stack.
    ModifierReorder(ModifierReorderResult),
    /// A modifier layer was baked.
    ModifierApply(ModifierApplyResult),
    /// A placement was created.
    Place(PlacementResult),
    /// A placement transform changed.
    TransformObject(PlacementResult),
    /// A placement's visibility changed.
    ShowObject(ShowObjectResult),
    /// A face was extruded.
    Extrude(FaceEditResult),
    /// A face was inset.
    Inset(FaceEditResult),
    /// A definition was mirrored.
    Mirror(DefinitionResult),
    /// A definition was welded.
    Weld(DefinitionResult),
    /// A material slot was added.
    AddMaterial(MaterialResult),
    /// A material slot's colour was updated.
    MaterialUpdate(MaterialResult),
    /// A texture was embedded.
    TextureAdd(TextureAddResult),
    /// A material map was assigned or cleared.
    TextureAssign(TextureAssignResult),
    /// A model instance record was written.
    RecordModel(RecordModelResult),
    /// A model instance record was removed.
    ForgetModel(ForgetModelResult),
    /// A placement was removed.
    RemoveObject(RemoveObjectResult),
    /// A definition was removed.
    RemoveDefinition(RemoveDefinitionResult),
    /// Faces were assigned to a material slot.
    AssignMaterial(AssignMaterialResult),
    /// A placement material override changed.
    OverrideMaterial(OverrideMaterialResult),
    /// A face selection was answered.
    SelectFaces(SelectionResult),
    /// A named face region was stored.
    GroupFaces(GroupFacesResult),
    /// A named face region was removed.
    UngroupFaces(UngroupFacesResult),
    /// Edges were chamfered.
    Bevel(BevelResult),
    /// A local point was mapped to world space.
    WorldPoint(WorldPointResult),
    /// Vertices moved.
    MoveVertices(MovedVerticesResult),
    /// Vertices were smoothed.
    SmoothVertices(SmoothedVerticesResult),
    /// Vertices were deleted.
    DeleteVertices(DeletedVerticesResult),
    /// Shape fields were applied.
    SculptField(SculptFieldResult),
    /// A shape key was baked from fields.
    MorphFieldAdd(MorphBakeResult),
    /// A shape key was baked from a rigid turn.
    MorphRotateAdd(MorphBakeResult),
    /// Automatic skin weights were bound.
    AutoWeights(AutoWeightsResult),
    /// A model instance was attached to a host port.
    AttachModel(AttachModelResult),
    /// A model instance was detached from its host.
    DetachModel(DetachModelResult),
    /// A model instance root placement was replaced.
    SetModelRoot(ModelPathResult),
    /// A model instance port capability was declared.
    SetModelPort(ModelPathResult),
    /// A persisted construction was created.
    ConstructionDefine(ConstructionResult),
    /// A construction parameter changed and its definition was re-evaluated.
    ConstructionSetParameter(ConstructionResult),
    /// Named selection sets changed without touching geometry.
    ConstructionSetSelectionSets(ConstructionResult),

    /// A construction operation was removed and its definition was re-evaluated.
    ConstructionRemoveOperation(ConstructionResult),
    /// A construction operation was replaced and its definition was re-evaluated.
    ConstructionReplaceOperation(ConstructionResult),
    /// A construction source was removed, keeping the evaluated mesh static.
    ConstructionRemove(ConstructionRemovedResult),
    /// A project deformation library was saved and reset.
    DeformDefine(ProjectDeformResult),
    /// One project deformation reading changed.
    DeformSetValue(ProjectDeformResult),
    /// Project deformation readings were reset to zero.
    DeformReset(ProjectDeformResult),
    /// A hairstyle asset document was saved.
    HairstyleDefine(ProjectHairstyleResult),
    /// The mounted hairstyle asset document was replaced.
    HairstyleReplace(ProjectHairstyleResult),
    /// The hairstyle asset was mounted.
    HairstyleMount(ProjectHairstyleResult),
    /// The hairstyle asset was unmounted.
    HairstyleUnmount(ProjectHairstyleResult),
    /// A material slot's shading style changed.
    SetMaterialStyle(MaterialStyleResult),
    /// A styling texture binding changed.
    SetTextureBinding(TextureBindingResult),
    /// The global outline changed.
    SetOutline(OutlineStyleResult),
    /// A material outline override changed.
    SetMaterialOutline(MaterialOutlineResult),
    /// A face group outline override changed.
    SetGroupOutline(GroupOutlineResult),
    /// A named surface region was declared on a definition's shared surface.
    DefineSurfaceRegion(SurfaceRegionResult),
    /// A surface patch wrote local response values onto a region.
    SetSurfacePatch(SurfaceResponseResult),
    /// A surface patch was cleared.
    RemoveSurfacePatch(SurfaceResponseRemovedResult),
    /// Corner normals were written.
    SetCornerNormals(NormalsWriteResult),
    /// Vertex normals were written.
    SetVertexNormals(NormalsWriteResult),
    /// Corner normals were offset locally.
    OffsetNormals(NormalsWriteResult),
    /// Corner normals were relaxed.
    RelaxNormals(NormalsWriteResult),
    /// Custom normals of one definition were cleared.
    ClearNormals(NormalsWriteResult),
    /// Custom normals were validated.
    ValidateNormals(NormalsReport),
}

/// Canonical name of one texture map usage.
#[must_use]
pub fn texture_usage_name(usage: TextureUsage) -> &'static str {
    match usage {
        TextureUsage::Base => "base",
        TextureUsage::Normal => "normal",
        TextureUsage::MetallicRoughness => "metallic-roughness",
    }
}
