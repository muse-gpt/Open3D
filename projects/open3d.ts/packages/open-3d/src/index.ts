/**
 * `@wae/open-3d` — modelling and rigging authoring surface.
 *
 * The neutral mesh domain, the three-dimensional math and the export encoders
 * live in `boost.rs`; this module types the contract and forwards. Before any
 * modelling verb is used, {@link contract} reports the basis a host must agree
 * with: millimetres, Y up, +Z toward the viewer, right-handed, every object
 * stored in local space with an explicit pivot, and stable ids that survive
 * reordering.
 *
 * Modelling starts at {@link ModelDocument}: a shared definition plus
 * placements, edited in atomic batches and exported as OBJ.
 */
import { native } from './native.js';

export type { ApplyEnvelope, BuildInfo, ContractSurface } from './native.js';
export { native } from './native.js';
export type {
    AnchorCheck,
    AnchorSpec,
    AudioAssetAddResult,
    AudioAssetRemoveResult,
    AudioAssetState,
    AudioClipRemoveResult,
    AudioClipResult,
    AudioClipSplitResult,
    AudioClipState,
    AudioConfigureResult,
    AudioInsertFramesResult,
    AudioMixRequest,
    AudioMixResult,
    AudioState,
    AudioTrackKind,
    AudioTrackRemoveResult,
    AudioTrackResult,
    AudioTrackState,
    AudioWaveform,
    AutoWeightsResult,
    BezierSpan,
    BezierTubeResult,
    BevelResult,
    BoneSegment,
    Bounds,
    ChangeSet,
    ObjectStyleChange,
    StylingChange,
    CheckFinding,
    CheckReport,
    CheckRequest,
    ClipChange,
    ClipRemoveResult,
    ClipResult,
    Command,
    CommandResult,
    CommandResultMap,
    CommandResultOf,
    CommandResults,
    Commit,
    ConstructionOperation,
    ConstructionParameter,
    ConstructionRemovedResult,
    ConstructionResult,
    ProjectDeformCommandResult,
    ProjectHairstyleCommandResult,
    LinearExpression,
    DefinitionChange,
    DefinitionChangeReason,
    DefinitionResult,
    DiagnoseReport,
    DiagnoseRequest,
    DocumentCounts,
    DocumentObjectSummary,
    DocumentSummary,
    DocumentVertex,
    EditOptions,
    EvaluateRequest,
    EvaluatedJoint,
    EvaluatedMorph,
    EvaluatedObject,
    Evaluation,
    ExportRequest,
    FaceSelection,
    ForgetModelResult,
    GaussianField,
    GlbExportResult,
    GlbLoss,
    GlbLossDisposition,
    GlbOptions,
    StaticExportFormat,
    StaticExportLoss,
    StaticExportResult,
    IdDelta,
    LimitCheck,
    MaterialChange,
    MaterialOverrideResult,
    MaterialResult,
    MeshDiagnosis,
    MeshPreview,
    Modifier,
    ModifierResult,
    ModelParamRecord,
    ModelPortRecord,
    ModelRecord,
    Morph,
    MorphCheck,
    MorphFieldResult,
    MorphRotateResult,
    ObjectChange,
    ObjectChangeReason,
    ObjectResult,
    PickHit,
    PickRequest,
    PickResult,
    PresenceChange,
    ProfileRow,
    RestCheck,
    StrainCheck,
    TextureChange,
    TopologyCheck,
    TopologyDelta,
    WeightsCheck,
    Projection,
    Quaternion,
    RecordModelResult,
    RemoveDefinitionResult,
    RemoveObjectResult,
    RenderCamera,
    RenderOptions,
    RenderPass,
    RenderShade,
    SeamResult,
    SelectionResult,
    ShapeFieldBasis,
    ShapeFieldLayer,
    ShapeFieldMask,
    ShapeFieldResult,
    ShapeSymmetry,
    SkeletonResult,
    TextureAssignResult,
    TextureResult,
    Trs,
    UnwrapResult,
    UvSample,
    UvWriteResult,
    Vec3,
    VertexOffset,
    WorldPointResult,
} from './document.js';
export { ModelDocument, RenderImage, composeQuaternions, constructionParameters, createDocument, defineConstruction, quaternionFromAxisAngle, replaceConstructionOperation, setConstructionSelectionSets } from './document.js';
export type { ProjectCommit, ProjectCredential, Snapshot } from './project.js';
export { Project, sameCredential } from './project.js';
export type {
    ImportAssetRequest,
    ImportFormat,
    ImportReport,
    ImportedAsset,
    PmxImportReport,
    PmxLossEntry,
    PmxMaterialSummary,
    PmxSourceMapping,
    PmxTextureSummary,
    PmxUnevaluated,
    PmxBoneSummary,
    PmxMorphSummary,
    PmxRigidSummary,
    PmxJointSummary,
    PmxFrameSummary,
    CompanionReport,
    CompanionBindingSummary,
    CompanionConflict,
} from './import.js';
export { importAsset, importFbxMotion, importVmdMotion, importVpdPose, importVrmaMotion, importBvhMotion, importMayaSourceMotion } from './import.js';
export type { VrmaMotionResult, BvhMotionResult, MayaSourceMotionOptions, MayaSourceMotionResult } from './import.js';
export type {
    Clip,
    ClipCurve,
    ClipEase,
    ClipKey,
    ClipLoopMode,
    ClipSampleOptions,
    ClipSampleResult,
    ClipWindow,
    DeformOptions,
    DeformResult,
    InverseKinematicsOptions,
    InverseKinematicsSolution,
    Influence,
    JointDeclaration,
    JointRotation,
    JointTrack,
    JointTranslation,
    MorphTrack,
    ObjectKey,
    ObjectTrack,
    PoseOptions,
    PoseResult,
    PosedJoint,
    SkeletonDeclaration,
    TranslationKey,
    TranslationTrack,
    WeightKey,
} from './rig.js';
export {
    evaluateDeformLibrary,
    defineProjectDeform,
    parseProjectDeformState,
    projectDeformResultState,
    readProjectDeform,
    resetProjectDeform,
    setProjectDeformValue,
} from './deform_library.js';
export type {
    DeformEvaluation,
    DeformJointLimit,
    DeformLibrary,
    DeformParameter,
    DeformScope,
    DeformScopeDeltas,
    DeformSetting,
    EvaluatedDeformParameter,
    ProjectDeformState,
} from './deform_library.js';
export { deformSkin, deformSkinWithCorrectives, poseSkeleton, sampleClip, solveTwoBone } from './rig.js';
export type {
    CorrectedDeformOptions,
    CorrectedDeformResult,
    PoseCorrective,
    PoseCorrectiveKey,
    PoseCorrectiveSpace,
    PoseCorrectiveWeight,
} from './rig.js';
export type {
    ModelAttachOptions,
    ModelBuildOutput,
    ModelCalibration,
    ModelContext,
    ModelDef,
    ModelEditMode,
    ModelInstanceRef,
    ColorParamSpec,
    ModelParamSpec,
    NumericParamSpec,
    ModelParams,
    ModelPlaceOptions,
    ModelPort,
    ModelReplaceOptions,
    ModelReconfigureOptions,
    ModelSpecification,
    ParamValues,
} from './model.js';
export { attachModel, defineModel, detachModel, modelInspect, modelInstances, modelPlace, param, reconfigureModel, replaceModel } from './model.js';
export type { GarmentAnchor, GarmentBody, GarmentFamily, GarmentFitRegion, GarmentFitRequest, GarmentFitted, GarmentFittedMesh, GarmentMeshFitRequest, GarmentMeshSource, GarmentMeshVertex, GarmentPattern, GarmentRefitRequest, GarmentRegion, GarmentScale } from './garment.js';
export { evaluateHairEngine } from './hair_engine.js';
export type {
    HairEngineRequest,
    HairEngineResult,
    HairMotionProxy,
    HairRibbonMesh,
    HairScalpMesh,
    HairStrandRoot,
    HairStrandSample,
} from './hair_engine.js';
export {
    defineProjectHairstyle,
    evaluateHairstyleDocument,
    mountProjectHairstyle,
    parseHairstyleAsset,
    parseProjectHairstyleState,
    projectHairstyleResultState,
    readProjectHairstyle,
    replaceProjectHairstyle,
    serializeHairstyleAsset,
    unmountProjectHairstyle,
} from './hairstyle.js';
export type { HairstyleAsset, ProjectHairstyleState } from './hairstyle.js';
export { evaluateGarmentRules, fitGarment, fitGarmentMesh, refitGarment } from './garment.js';
export type {
    GarmentConstraintReading,
    GarmentFastener,
    GarmentFastenerPlacement,
    GarmentProjectionGuard,
    GarmentRegionConstraint,
    GarmentRules,
    GarmentRulesRequest,
    GarmentRulesResult,
} from './garment.js';
export { skinGarmentMesh } from './garment_skin.js';
export type { GarmentSkin, GarmentSkinBone, GarmentSkinWeight, SkinnedGarmentMesh } from './garment_skin.js';
export { detectGarmentPenetration, intersectGarmentSurfaces } from './garment_collision.js';
export type { GarmentPenetrationReport, GarmentSurfaceMesh, GarmentTriangleIntersection } from './garment_collision.js';
export type { SyntheticBodyMesh, SyntheticBodyOptions } from './garment-fixtures.js';
export {
    SYNTHETIC_HUMANOID_FAMILY,
    SYNTHETIC_LAYERED_COAT_MESH,
    SYNTHETIC_LAYERED_COAT_PATTERN,
    SYNTHETIC_SHORT_COAT_MESH,
    SYNTHETIC_SHORT_COAT_PATTERN,
    syntheticBodyMap,
    syntheticBodyMesh,
} from './garment-fixtures.js';
export type { ExpressionCalibration, ExpressionCalibrationChannel, ExpressionChannelName, ExpressionEmotion, ExpressionForbidden, ExpressionPolicy, ExpressionResolveRequest, ExpressionResolvedChannel, ExpressionValue } from './expression.js';
export { resolveExpressions } from './expression.js';
export type { WardrobeApplyRequest, WardrobeCapability, WardrobeCatalog, WardrobeChange, WardrobeCommit, WardrobeDiagnostic, WardrobeEntry, WardrobeEvaluateRequest, WardrobeEvidence, WardrobeFit, WardrobeGarment, WardrobeInteraction, WardrobeMigration, WardrobeNumberEntry, WardrobeOutfit, WardrobeProjectParam, WardrobeProjectPlan, WardrobeProjectRequest, WardrobeProjectVisibility, WardrobeReport, WardrobeStatus, WardrobeTargetDeclaration } from './wardrobe.js';
export { applyOutfit, evaluateOutfit, planProjectOutfit } from './wardrobe.js';
export type { LocalChain, LocalChainApplyResult, LocalChainJoint, LocalChainKey, LocalChainMainJoint, LocalChainOperation, LocalChainResolved, LocalChainResolvedJoint, LocalChainState, LocalChainTrack } from './local_chain.js';
export { LocalChainSession, applyLocalChain, createLocalChainState, resolveLocalChains } from './local_chain.js';
export type { FaceControlOwner, FaceControlSpec, FaceControlStatus, FaceControlValues, FaceJointForbidden, FaceLocalPreset } from './face.js';
export type { FaceControlPatch, FaceControlValidateRequest } from './native.js';
export { ANIME_FACE_CONTROLS, AnimeEyePresetBright, AnimeEyePresetCalm, FACE_JOINT_FORBIDDEN_ZONES, applyFaceLocalPreset, applyFaceParams, faceControlSpec, validateFaceControlEdit, validateFaceControls } from './face.js';
export type { FacePerformanceResult } from './performance.js';
export { applyFacePerformance, facePerformanceWeights } from './performance.js';
export { AnimeFacePresetA, AnimeFacePresetB, AnimeHairBob, AnimeHairLong, AnimeHairPresetBob, AnimeHairPresetLong, AnimeScenePresetStudio, AnimeScenePresetValley, AnimeSoftHead, AnimeStudioScene, AnimeValleyScene, DragonHorn, DragonWing, SyntheticBackArmor, SyntheticBodyA, SyntheticBodyB, SyntheticFourLeg, SyntheticSleeve } from './models/index.js';
export type { ModelPreset, ModelPresetInput, ModelPresetOverride, ModelPresetPart, PresetApplyResult } from './preset.js';
export type { WorkbenchInitialView, WorkbenchMode, WorkbenchSessionOptions } from './session_protocol.js';
export { WorkbenchSession } from './session_protocol.js';
export { PRESET_SCHEMA, applyPreset, capturePreset, definePreset, listPresets, lookupPreset, parsePreset, serializePreset } from './preset.js';

/** Version of the addon that answered, for host compatibility gates. */
export function version(): string {
    return native.version();
}

/** Build provenance: crate version, source revision and the geometry pin. */
export function build() {
    return native.build();
}

/**
 * The frozen authoring contract: units, axes, local space and identity.
 *
 * A host that cannot honour this basis is expected to refuse an asset instead
 * of reinterpreting it.
 */
export function contract() {
    return native.contractSurface();
}
