//! Open3D facade.
//!
//! Export surfaces and consumers depend on this crate, never on the domain
//! crates directly. Each module is a pure re-export over the six domain
//! crates, so the public paths stay stable while the implementation moves.

#![deny(missing_docs)]

pub mod batch;
pub mod session;

pub use session::{EvaluationCounters, Project, SessionApplyResult, SessionStep};

pub mod audio {
    //! Timeline audio tracks, assets, mixing, export and waveforms.
    pub use open3d_audio::*;
}

pub mod change {
    //! Document change set types and canonical reason names.
    pub use open3d_document::change::*;
}

pub mod check {
    //! Health check report types and anchors.
    pub use open3d_modeling::check::*;
}

pub mod clip {
    //! Clip declarations and the shared loop and ease vocabulary.
    pub use open3d_animation::clip::*;
}

pub mod command {
    //! Typed authoring commands and their helper records.
    pub use crate::batch::{Command, CommandResult};
    pub use open3d_animation::command::*;
    pub use open3d_audio::command::*;
    pub use open3d_modeling::command::*;
}

pub mod contract {
    //! Frozen authoring contract and the one host-readable failure spelling.
    pub use open3d_types::contract::*;
}

pub mod doc {
    //! Document authoring: batches, revisions, summaries, exports and evaluations.
    pub use crate::batch::{apply_commands, ApplyResult};
    pub use open3d_animation::doc::{
        check_document, check_typed, evaluate_document, evaluate_typed, CheckOptions, EvaluatedJoint, EvaluatedMorph, EvaluatedObject,
        EvaluationResult, EvaluateOptions, RenderClip, RenderPose,
    };
    pub use open3d_document::doc::{diff_report, diff_typed, new_document, stamp_typed};
    pub use open3d_document::{DocumentSession, SessionCredential, Snapshot};
    pub use media_semantics::{
        DefinitionRef, EvolutionStep, ObservationRequest, ObservationTicket, Observed, RunState, BackendSpec,
    };
    pub use open3d_exchange::{
        import_asset, import_asset_with_entry, import_asset_with_resources, import_asset_with_strictness, AssetFormat, export_glb_document,
export_glb_typed, export_static_document, export_static_typed, GlbExport, GlbLoss, GlbLossDisposition, GlbOptions, ImportedAsset,
        StaticExport, StaticExportFormat, StaticExportLoss, PmxBoneSummary,
        PmxFrameSummary, PmxImportReport, PmxJointSummary, PmxLossEntry, PmxMaterialSummary, PmxMorphSummary,
        PmxRigidSummary, PmxSourceMapping, PmxTextureSummary, PmxUnevaluated, styling_export_losses,
        CompanionReport, CompanionKind, CompanionBindingSummary, BindingSummary, BindingConflictSummary,
        FirstPersonReport, MtoonReport, SceneReport, VrmReport, import_vmd_bound, import_vpd_bound,
    };
    pub use open3d_modeling::doc::{
        diagnose_document, diagnose_typed, export_obj_document, export_obj_typed, summary_document, summary_typed, vertices_document,
        vertices_typed, DiagnosedEdge, DiagnoseOptions, DiagnoseResult, DocumentCounts, DocumentSummaryResult, ExportObjRequest,
        MeshDiagnosis, MeshSummary, MaterialOverrideSummary, ObjectSummary, VerticesResult,
    };
    pub use open3d_types::{Bounds, MaterialSummary, RigidFrame, Trs, VertexRecord};
}

pub mod review {
    //! Typed render and pick interface with raw pass bytes.
    pub use open3d_viewport::*;
}

pub mod expression {
    //! Expression channel resolution over neutral identity, calibration and performance.
    pub use open3d_animation::expression::*;
}

pub mod face_control {
    //! Calibrated face control bounds, precision and joint forbidden zones.
    pub use open3d_modeling::face_control::*;
}

pub mod garment {
    //! Shared garment fitting over semantic body regions and measurements.
    pub use open3d_modeling::garment::*;
}

pub mod garment_collision {
    //! Real triangle-surface garment/body and layer collision detection.
    pub use open3d_modeling::garment_collision::*;
}
pub mod garment_geometry {
    //! Derived garment mesh vertices read back from the fitted envelopes.
    pub use open3d_modeling::garment_geometry::*;
}
pub mod garment_rules {
    //! Rigid fasteners, region thickness/ease constraints and joint projection guards.
    pub use open3d_modeling::garment_rules::*;
}
pub mod garment_skin {
    //! Independent garment skin weights and skeletal deformation.
    pub use open3d_modeling::garment_skin::*;
}

pub mod hair_engine {
    //! Persistent hair roots, arc-length resampling, locked lengths and motion proxies.
    pub use open3d_modeling::hair_engine::*;
}
pub mod hairstyle {
    //! Persistent hairstyle asset documents and project mount state.
    pub use open3d_document::hairstyle::*;
}
pub mod deform_library {
    //! Shape deformation asset library with signed ends, scope separation, limits and locked regions.
    pub use open3d_modeling::deform_library::*;
}

pub mod wardrobe {
    //! Wardrobe capability rules, layered envelopes and atomic outfit changes.
    pub use open3d_modeling::wardrobe::*;
}

pub mod local_chain {
    //! Local attachment bone chains, namespaced joints and sleeping action tracks.
    pub use open3d_modeling::local_chain::*;
}

pub mod rigid {
    //! Typed rigid-frame batch transforms and compositions.
    pub use open3d_types::rigid::*;
}

pub mod skeletal_animation {
    //! Skeletons, skinning, inverse kinematics and clip sampling.
    pub use open3d_animation::skeletal::*;
}

pub use open3d_animation as animation;
pub use open3d_document as document;
pub use open3d_exchange as exchange;
pub use open3d_modeling as modeling;
pub use open3d_types as types;
pub use open3d_viewport as viewport;

/// Domain failure type shared by every core operation.
pub use open3d_types::Error;
