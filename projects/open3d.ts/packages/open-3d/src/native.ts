/**
 * Native binding loader for `@wae/open-3d`.
 */
import { createRequire } from 'node:module';
import type { GpuRenderEvidence } from './document.js';

const require = createRequire(import.meta.url);

/** Build provenance of the addon that answered. */
export interface BuildInfo {
    version: string;
    sourceRev: string;
    dirty: boolean;
    /** Revision of the neutral geometry crate this binary compiled against. */
    geometryRev: string;
    profile: 'debug' | 'release';
    /** Whether the addon was compiled with the real hardware D3D12 channel. */
    gpuD3d12: boolean;
}

/** The frozen basis a host must agree with before sending authoring work. */
export interface ContractSurface {
    schema: string;
    units: { name: string; perMetre: number };
    up: [number, number, number];
    forward: [number, number, number];
    right: [number, number, number];
    handedness: 'right';
    space: { stored: 'local'; pivot: 'explicit'; worldDerived: true };
    identity: { objects: 'stable-id'; elements: 'stable-id'; reorderStable: true };
    formats: { export: string[]; planned: string[] };
}

/** The object `docApply` answers on both bindings. */
export interface ApplyEnvelope {
    /** Canonical JSON text of the document after the batch. */
    document: string;
    /** One answer per command, in command order. */
    results: Record<string, unknown>[];
    /** Revision the new document was saved at. */
    revision: number;
    /** The change set the batch produced. */
    changes: unknown;
}

/** One render answer as the native binding returns it: raw PNG bytes per pass. */
export interface NativeRenderAnswer {
    width: number;
    height: number;
    coveredPixels: number;
    revision: number;
    images: Record<string, Uint8Array>;
    /** Device evidence when the frame was drawn and read back on the GPU. */
    gpu?: GpuRenderEvidence;
    /** Unclipped little-endian binary16 RGBA, interleaved by pixel, for `linear-hdr`. */
    linearRgba16f?: Uint8Array;
}

/** The frontmost surface a typed pick answered, or null on an empty pixel. */
export interface NativePickHit {
    object: number;
    name: string;
    definition: number;
    viewDefinition?: number;
    visible: boolean;
    material: number;
    depthMm: number;
    normal: [number, number, number];
    uv: [number, number] | null;
}

/** One pick answer as the native binding returns it. */
export interface NativePickAnswer {
    x: number;
    y: number;
    width: number;
    height: number;
    hit: NativePickHit | null;
}

/** Counts and warnings of an imported asset as the native binding returns them. */
export interface NativeImportReport {
    definitions: number;
    objects: number;
    materials: number;
    vertices: number;
    faces: number;
    uvCorners: number;
    joints: number;
    textures: number;
    animations: number;
    warnings: string[];
}

/** One attributed PMX loss or unevaluated shortfall. */
export interface NativePmxLossEntry {
    code: string;
    message: string;
    segment: string | null;
    resourceUri: string | null;
    soft: boolean;
}

/** A section present in the PMX but not evaluated in this static stage. */
export interface NativePmxUnevaluated {
    name: string;
    declaredCount: number;
    reason: string;
}

/** Retained source values for one PMX material. */
export interface NativePmxMaterialSummary {
    sourceIndex: number;
    nameLocal: string;
    nameUniversal: string;
    diffuse: [number, number, number, number];
    specular: [number, number, number];
    specularPower: number;
    ambient: [number, number, number];
    flags: number;
    doubleSided: boolean;
    edgeColor: [number, number, number, number];
    edgeSize: number;
    mainTexture: number;
    sphereTexture: number;
    sphereMode: string;
    toonMode: string;
    toonTexture: number;
    sharedToon: number;
    comment: string;
    faceCount: number;
}

/** A referenced texture and its resolution status. */
export interface NativePmxTextureSummary {
    sourceIndex: number;
    storedPath: string;
    normalizedUri: string;
    format: string;
    resolved: boolean;
}

/** Stable source-index mapping carried through save/re-open. */
export interface NativePmxSourceMapping {
    vertices: number[];
    materials: number[];
    faces: number[];
    textures: number[];
}

/** Retained source facts for one PMX bone. */
export interface NativePmxBoneSummary {
    sourceIndex: number;
    nameLocal: string;
    nameUniversal: string;
    parent: number;
    layer: number;
    hasIk: boolean;
    hasInherit: boolean;
}

/** Retained source facts for one PMX morph entry list. */
export interface NativePmxMorphSummary {
    sourceIndex: number;
    nameLocal: string;
    kind: string;
    entryCount: number;
}

/** Retained source facts for one PMX rigid body. */
export interface NativePmxRigidSummary {
    sourceIndex: number;
    nameLocal: string;
    shape: string;
    mass: number;
    follow: string;
}

/** Retained source facts for one PMX joint. */
export interface NativePmxJointSummary {
    sourceIndex: number;
    nameLocal: string;
    rigidA: number;
    rigidB: number;
    jointType: string;
}

/** Retained source facts for one PMX display frame. */
export interface NativePmxFrameSummary {
    sourceIndex: number;
    nameLocal: string;
    entryCount: number;
}

/** Structured PMX import report attached to a PMX import. */
export interface NativePmxImportReport {
    complete: boolean;
    version: number;
    versionPartial: boolean;
    softEntries: NativePmxLossEntry[];
    fatalEntries: NativePmxLossEntry[];
    unevaluated: NativePmxUnevaluated[];
    undecodableFormats: string[];
    materials: NativePmxMaterialSummary[];
    textures: NativePmxTextureSummary[];
    bones: NativePmxBoneSummary[];
    morphs: NativePmxMorphSummary[];
    rigidBodies: NativePmxRigidSummary[];
    joints: NativePmxJointSummary[];
    displayFrames: NativePmxFrameSummary[];
    softBodyCount: number;
    softBodyState: string;
    mapping: NativePmxSourceMapping;
}

/** One companion binding conflict projected to the host. */
export interface NativeCompanionConflict {
    code: string;
    role: string;
    sourceName: string;
    targetName: string | null;
    message: string;
}

/** Matched source/target pairs and conflicts for one role. */
export interface NativeCompanionBindingSummary {
    matchedSources: number[];
    matchedTargets: number[];
    conflicts: NativeCompanionConflict[];
}

/** Structured VMD/VPD companion report projected to the host. */
export interface NativeCompanionReport {
    kind: string;
    complete: boolean;
    boneRecords: number;
    expressionRecords: number;
    cameraRecords: number;
    duplicates: string[];
    losses: NativePmxLossEntry[];
    framesPerSecond: number;
    bones: NativeCompanionBindingSummary;
    morphs: NativeCompanionBindingSummary;
}

/** Per-mesh first-person flag carried on the VRM first-person block. */
export interface NativeFirstPersonMeshFlag {
    mesh: number;
    flag: string;
}

/** First-person settings retained from a legacy VRM block. */
export interface NativeFirstPersonReport {
    bone: number | null;
    offset: [number, number, number] | null;
    meshFlags: NativeFirstPersonMeshFlag[];
}

/** One retained MToon material hint. */
export interface NativeMtoonReport {
    material: number;
    shadeTexture: number | null;
    outlineMode: string | null;
    outlineWidth: number | null;
    outlineColor: [number, number, number, number] | null;
    rimColor: [number, number, number, number] | null;
    rimLightingMix: number | null;
    emissiveColor: [number, number, number] | null;
}

/** Structured VRM sidecar report attached to a VRM import. */
export interface NativeVrmReport {
    schema: string;
    name: string | null;
    authors: string[];
    humanoidBones: number;
    expressions: number;
    hasLookAt: boolean;
    springBoneGroups: number;
    colliders: number;
    hasFirstPerson: boolean;
    firstPerson: NativeFirstPersonReport | null;
    mtoonMaterials: number;
    mtoon: NativeMtoonReport[];
    unknownExtensions: string[];
    losses: string[];
}

/** Structured third-party scene container report attached to a scene import. */
export interface NativeSceneReport {
    format: string;
    complete: boolean;
    evaluable: boolean;
    note: string;
    objects: number;
    meshes: number;
    materials: number;
    textures: number;
    vertices: number;
    faces: number;
    losses: NativePmxLossEntry[];
}

/** Answer of one asset import: document, counts and the optional PMX/VRM/scene report. */
export interface NativeImportAssetAnswer {
    document: string;
    report: NativeImportReport;
    pmx: NativePmxImportReport | null;
    companion: NativeCompanionReport | null;
    vrm: NativeVrmReport | null;
    scene: NativeSceneReport | null;
}

/** One audio clip on a timeline track as the native binding returns it. */
export interface NativeAudioClip {
    track: string;
    id: string;
    asset: string;
    startFrame: number;
    startSample: number;
    sourceIn: number;
    sourceOut: number;
    gain: number;
    fadeIn: number;
    fadeOut: number;
    locked: boolean;
}

/** One embedded audio asset and its measured shape. */
export interface NativeAudioAssetState {
    id: string;
    revision: number;
    mediaType: string;
    bytes: number;
    digest: string;
    sampleRate: number;
    frames: number;
}

/** One timeline track with its clips. */
export interface NativeAudioTrackState {
    id: string;
    name: string;
    trackKind: string;
    gain: number;
    muted: boolean;
    clips: NativeAudioClip[];
}

/** Full timeline audio state. */
export interface NativeAudioState {
    numerator: number;
    denominator: number;
    sampleRate: number;
    durationFrames: number;
    totalSamples: number;
    assets: NativeAudioAssetState[];
    tracks: NativeAudioTrackState[];
}

/** Mix window and temporary monitoring overrides. */
export interface NativeAudioMixRequest {
    startFrame?: number;
    endFrame?: number;
    monitorGain?: number;
    soloTracks?: readonly string[];
}

/** One mixed window of interleaved stereo samples. */
export interface NativeAudioMixAnswer {
    sampleRate: number;
    startSample: number;
    endSample: number;
    channels: number;
    samples: number[];
}

/** Peak bins of one embedded audio asset. */
export interface NativeAudioWaveform {
    sampleRate: number;
    frames: number;
    peaks: number[];
}

/** Frame window and monitoring overrides for native device playback. */
export interface NativePlaybackRequest {
    startFrame?: number;
    endFrame?: number;
    loopEnabled?: boolean;
    monitorGain?: number;
    soloTracks?: readonly string[];
}

/** Native device playback snapshot with the presented project-frame position. */
export interface NativePlaybackStatus {
    state: string;
    positionFrame: number;
    bufferedFrames: number;
    totalFrames: number;
    windowStartFrame: number;
    windowEndFrame: number;
    loopEnabled: boolean;
    finished: boolean;
    error?: string | null;
}

export interface GarmentRegion {
    name: string;
    anchor: [number, number, number];
    axesX: [number, number, number];
    axesY: [number, number, number];
    axesZ: [number, number, number];
    radiusMm: number;
}

export interface GarmentBody {
    topology: string;
    revision: string;
    vertexCount: number;
    regions: GarmentRegion[];
    measurements: Array<{ name: string; value: number }>;
}

export interface GarmentFamily {
    id: string;
    interfaceVersion: number;
    regions: string[];
    measurementBounds: Array<{ name: string; min: number; max: number }>;
    forbiddenMeasurements: Array<{
        a: string;
        aMin: number;
        aMax: number;
        b: string;
        bMin: number;
        bMax: number;
        reason: string;
    }>;
}

export interface GarmentScale {
    measurement: string;
    baseline: number;
    axis: number;
}

export interface GarmentAnchor {
    name: string;
    region: string;
    offsetMm: [number, number, number];
    scaleBy?: GarmentScale | null;
}

export interface GarmentFitRegion {
    region: string;
    easeMm: number;
    thicknessMm: number;
    innerMinMm?: number | null;
    innerMaxMm?: number | null;
    order: number;
}

export interface GarmentPattern {
    id: string;
    revision: string;
    interfaceVersion: number;
    anchors: GarmentAnchor[];
    fitRegions: GarmentFitRegion[];
    occupies: string[];
}

export interface GarmentFitRequest {
    family: GarmentFamily;
    body: GarmentBody;
    pattern: GarmentPattern;
}

export interface GarmentFitted {
    pattern: string;
    patternRevision: string;
    topology: string;
    bodyRevision: string;
    anchors: Array<{
        name: string;
        point: [number, number, number];
        axesX: [number, number, number];
        axesY: [number, number, number];
        axesZ: [number, number, number];
        region: string;
    }>;
    regions: Array<{ region: string; order: number; innerMm: number; outerMm: number }>;
}

export interface GarmentRefitRequest extends GarmentFitRequest {
    previous: GarmentFitted;
}

export interface GarmentMeshVertex {
    anchor?: string | null;
    region?: string | null;
    local: [number, number, number];
    order?: number | null;
    inner: boolean;
}

export interface GarmentMeshSource {
    id: string;
    revision: string;
    interfaceVersion: number;
    vertices: GarmentMeshVertex[];
    triangles: Array<[number, number, number]>;
}

export interface GarmentMeshFitRequest extends GarmentFitRequest {
    source: GarmentMeshSource;
}

export interface GarmentFittedMesh {
    pattern: string;
    patternRevision: string;
    topology: string;
    bodyRevision: string;
    vertices: Array<[number, number, number]>;
    triangles: Array<[number, number, number]>;
}

export interface GarmentSkinBone {
    name: string;
    bindOrigin: [number, number, number];
    bindAxes: [[number, number, number], [number, number, number], [number, number, number]];
    poseOrigin: [number, number, number];
    poseAxes: [[number, number, number], [number, number, number], [number, number, number]];
}

export interface GarmentSkinWeight {
    bone: string;
    weight: number;
}

export interface GarmentSkin {
    bones: GarmentSkinBone[];
    weights: GarmentSkinWeight[][];
}

export interface SkinnedGarmentMesh {
    pattern: string;
    patternRevision: string;
    topology: string;
    bodyRevision: string;
    vertices: Array<[number, number, number]>;
    triangles: Array<[number, number, number]>;
    weightSums: number[];
}

export interface FaceControlPatch {
    eyeSpacing?: number;
    eyeSize?: number;
    eyeCornerTilt?: number;
    mouthWidth?: number;
    mouthNeutralLift?: number;
    mouthCorner?: number;
    irisColor?: string;
}

export interface FaceControlValidateRequest {
    patch: FaceControlPatch;
    current?: FaceControlPatch;
}

export type ExpressionChannelName = 'blink.left' | 'blink.right' | 'gaze.x' | 'gaze.y' | 'mouth.open' | 'mouth.smile';

export interface ExpressionValue {
    channel: ExpressionChannelName;
    value: number;
}

export interface ExpressionPolicy {
    channel: ExpressionChannelName;
    policy: 'preserve' | 'attenuate' | 'block';
    weight?: number;
}

export interface ExpressionEmotion {
    policies: ExpressionPolicy[];
    contribution: ExpressionValue[];
}

export interface ExpressionCalibrationChannel {
    channel: ExpressionChannelName;
    neutral: number;
    endpoint: number;
    min: number;
    max: number;
}

export interface ExpressionForbidden {
    a: ExpressionChannelName;
    aMin: number;
    aMax: number;
    b: ExpressionChannelName;
    bMin: number;
    bMax: number;
    reason: string;
}

export interface ExpressionCalibration {
    channels: ExpressionCalibrationChannel[];
    forbidden: ExpressionForbidden[];
}

export interface ExpressionResolveRequest {
    manual: ExpressionValue[];
    auto: ExpressionValue[];
    emotions: ExpressionEmotion[];
    calibration: ExpressionCalibration;
}

export interface ExpressionResolvedChannel {
    channel: ExpressionChannelName;
    value: number;
    source: 'manual' | 'auto' | 'emotion';
}

export type WardrobeStatus = 'verified' | 'pending' | 'incompatible';

export interface WardrobeCapability {
    id: string;
    version: number;
}

export interface WardrobeFit {
    region: string;
    order: number;
    innerGapMm: number;
    thicknessMm: number;
    innerMinMm?: number | null;
    innerMaxMm?: number | null;
}

export interface WardrobeEntry {
    name: string;
    value: string;
}

export interface WardrobeNumberEntry {
    name: string;
    value: number;
}

export interface WardrobeEvidence {
    items: string[];
    revisions: WardrobeEntry[];
    actions: string[];
    regions: string[];
}

export interface WardrobeInteraction {
    a: string;
    b: string;
    regions: string[];
    actions: string[];
}

export interface WardrobeGarment {
    id: string;
    revision: string;
    requires: WardrobeCapability[];
    provides: WardrobeCapability[];
    occupies: string[];
    blocks: string[];
    needsFree: string[];
    covers: string[];
    part?: string | null;
    variantOf?: string | null;
    variantRequires: string[];
    alternatives: string[];
    fit?: WardrobeFit | null;
}

export interface WardrobeCatalog {
    bodyCapabilities: WardrobeCapability[];
    bodyRadiusMm: WardrobeNumberEntry[];
    garments: WardrobeGarment[];
    evidence: WardrobeEvidence[];
    interactions: WardrobeInteraction[];
}

export interface WardrobeOutfit {
    worn: string[];
    variants: WardrobeEntry[];
    locked: string[];
}

export interface WardrobeDiagnostic {
    status: WardrobeStatus;
    code: string;
    items: string[];
    region?: string | null;
    capability?: string | null;
    version?: number | null;
    actions: string[];
    rangeMin?: number | null;
    rangeMax?: number | null;
    actualMm?: number | null;
    alternatives: string[];
    lockedBy: string[];
    message: string;
}

export interface WardrobeReport {
    status: WardrobeStatus;
    active: string[];
    diagnostics: WardrobeDiagnostic[];
    envelopesMm: WardrobeNumberEntry[];
    hiddenRegions: string[];
    coveredRegions: string[];
}

export interface WardrobeEvaluateRequest {
    outfit: WardrobeOutfit;
    catalog: WardrobeCatalog;
}

export interface WardrobeChange {
    wear: string[];
    unwear: string[];
    variants: WardrobeEntry[];
    clearVariants: string[];
    lock: string[];
    unlock: string[];
}

export interface WardrobeApplyRequest {
    current: WardrobeOutfit;
    catalog: WardrobeCatalog;
    change: WardrobeChange;
}

export interface WardrobeCommit {
    accepted: boolean;
    status: WardrobeStatus;
    undoSteps: number;
    diagnostics: WardrobeDiagnostic[];
    outfit: WardrobeOutfit;
    report: WardrobeReport;
}

export interface WardrobeProjectParam {
    name: string;
    number?: number | null;
    color?: string | null;
}

export interface WardrobeProjectVisibility {
    object: number;
    visible: boolean;
}

export interface WardrobeMigration {
    record: string;
    params: string[];
}

export interface WardrobeProjectPlan {
    target: string;
    accepted: boolean;
    status: WardrobeStatus;
    changed: boolean;
    outcome: 'rejected' | 'unchanged' | 'params_only' | 'visibility_change';
    candidates: string[];
    diagnostics: WardrobeDiagnostic[];
    previous: WardrobeOutfit;
    outfit: WardrobeOutfit;
    report: WardrobeReport;
    params: WardrobeProjectParam[];
    visibility: WardrobeProjectVisibility[];
    migrations: WardrobeMigration[];
}

/** One explicit target declaration carried by a wardrobe planning request. */
export interface WardrobeTargetDeclaration {
    source: string;
    value: string;
}

export interface WardrobeProjectRequest {
    target: string;
    /** Further explicit target declarations; every non-blank declaration must agree. */
    path?: string;
    declarations?: WardrobeTargetDeclaration[];
    catalog: WardrobeCatalog;
    change: WardrobeChange;
}

export interface LocalChainMainJoint {
    name: string;
    parent?: string | null;
    head: [number, number, number];
    tail: [number, number, number];
    up: [number, number, number];
}

export interface LocalChainJoint {
    name: string;
    parent?: string | null;
    head: [number, number, number];
    tail: [number, number, number];
    up: [number, number, number];
}

export interface LocalChain {
    owner: string;
    capability: string;
    version: number;
    parentJoint: string;
    joints: LocalChainJoint[];
}

export interface LocalChainKey {
    frame: number;
    degrees: number;
}

export interface LocalChainTrack {
    owner: string;
    capability: string;
    version: number;
    joint: string;
    keys: LocalChainKey[];
}

export interface LocalChainState {
    mainJoints: LocalChainMainJoint[];
    attached: LocalChain[];
    tracks: LocalChainTrack[];
}

export type LocalChainOperation =
    | { kind: 'attach'; chain: LocalChain }
    | { kind: 'detach'; owner: string }
    | { kind: 'upsert-track'; track: LocalChainTrack };

export interface LocalChainApplyRequest {
    state: LocalChainState;
    operation: LocalChainOperation;
}

export interface LocalChainApplyResult {
    state: LocalChainState;
    changed: boolean;
    removedJoints: string[];
    activeTracks: string[];
    dormantTracks: string[];
}

export interface LocalChainResolvedJoint {
    index: number;
    name: string;
    localName: string;
    owner?: string | null;
    parent?: string | null;
    head: [number, number, number];
    tail: [number, number, number];
    up: [number, number, number];
}

export interface LocalChainResolved {
    mainCount: number;
    joints: LocalChainResolvedJoint[];
    activeTracks: string[];
    dormantTracks: string[];
}

/** Opaque credential of one resident Rust project session state. */
export interface NativeSessionCredential {
    project: string;
    generation: number;
    serial: number;
    revision: number;
    candidate: string | null;
}

/** One accepted batch or undo/redo step answered by a resident project session. */
export interface NativeSessionAnswer {
    document: string;
    results: Record<string, unknown>[];
    revision: number;
    changed: unknown;
    credential: NativeSessionCredential;
}

/** Pinned snapshot handle answered by a resident project session. */
export interface NativeSessionSnapshot {
    id: number;
    revision: number;
    text: string;
}

/** Resident Rust project session: authoritative document, history, candidates and snapshots. */
export interface NativeProjectSession {
    credential(): NativeSessionCredential;
    revision(): number;
    canUndo(): boolean;
    canRedo(): boolean;
    issueObservation(request?: { channels?: string[]; backend?: 'cpu' | 'gpu' }): { revision: number; ticketRevision: number; channels: string[]; ticket: string };
    checkObservation(ticket: string): void;
    hasCandidate(): boolean;
    currentText(): string;
    committedText(): string;
    apply(commands: readonly unknown[], base?: number): NativeSessionAnswer;
    applyCredential(commands: readonly unknown[], base: NativeSessionCredential): NativeSessionAnswer;
    preview(commands: readonly unknown[], base?: number): ApplyEnvelope;
    confirm(commands: readonly unknown[], credential: NativeSessionCredential): NativeSessionAnswer;
    undo(base?: number): NativeSessionAnswer;
    undoCredential(base: NativeSessionCredential): NativeSessionAnswer;
    redo(base?: number): NativeSessionAnswer;
    redoCredential(base: NativeSessionCredential): NativeSessionAnswer;
    beginTransaction(): NativeSessionCredential;
    commitTransaction(): NativeSessionCredential;
    rollbackTransaction(): NativeSessionCredential;
    snapshot(): NativeSessionSnapshot;
    snapshotCandidate(): NativeSessionSnapshot;
    snapshotText(id: number): string;
    disposeSnapshot(id: number): void;
    restoreCandidate(snapshotId: number): NativeSessionCredential;
    save(): string;
    change(before: string, after: string): unknown;
    counters(): NativeSessionCounters;
    render(request: unknown): unknown;
    pick(request: unknown): unknown;
    close(): void;
}

/** Actual work counters of the resident session's layered caches. */
export interface NativeSessionCounters {
    geometryBuilds: number;
    assemblyEvaluations: number;
    rigEvaluations: number;
    skinEvaluations: number;
    visibilityEvaluations: number;
    materialResolves: number;
    textureDecodes: number;
    gpuUploads: number;
    gpuReadbacks: number;
}

export interface NativeBinding {
    version(): string;
    build(): BuildInfo;
    contractSurface(): ContractSurface;
    /** Resident project session constructor; omitted text creates an empty session. */
    ProjectSession: new (text?: string) => NativeProjectSession;
    /** Canonical JSON text of a fresh document. */
    docNew(): string;
    /** Applies a batch; answers `{ document, results, revision, changes }` as an object. */
    docApply(document: string, commands: readonly unknown[], request?: { base?: number }): ApplyEnvelope;
    /** Reports what changed between two document revisions as JSON text. */
    docDiff(before: string, after: string): unknown;
    /** Gives restored content a newer revision; the request is `{ revision }`. */
    docStamp(document: string, request?: { revision: number }): string;
    /** Counts, ids, previews and bounds as a typed object. */
    docSummary(document: string): unknown;
    /** Fits one shared garment pattern to one body through a family interface. */
    garmentFit(request: GarmentFitRequest): GarmentFitted;
    /** Re-derives a previously fitted garment after its body measurements changed. */
    garmentRefit(request: GarmentRefitRequest): GarmentFitted;
    /** Fits a shared garment mesh source and returns its derived world-space vertices. */
    garmentFitMesh(request: GarmentMeshFitRequest): GarmentFittedMesh;
    /** Skins a fitted garment mesh with its own bone weights and world frames. */
    garmentSkinMesh(request: { fitted: GarmentFittedMesh; skin: GarmentSkin }): SkinnedGarmentMesh;
    /** Evaluates rigid fasteners, region constraints and joint projection guards over a fit. */
    garmentEvaluateRules(request: unknown): {
        fasteners: Array<{
            name: string;
            anchor: string;
            point: [number, number, number];
            axesX: [number, number, number];
            axesY: [number, number, number];
            axesZ: [number, number, number];
        }>;
        readings: Array<{ region: string; order: number; easeMm: number; thicknessMm: number }>;
    };
    /** Finds every real triangle-surface intersection between two garment or body meshes. */
    garmentSurfaceIntersections(
        first: { positions: readonly (readonly number[])[]; triangles: readonly (readonly number[])[] },
        second: { positions: readonly (readonly number[])[]; triangles: readonly (readonly number[])[] },
    ): Array<{
        aTriangle: number;
        bTriangle: number;
        segment?: [[number, number, number], [number, number, number]];
    }>;
    /** Checks garment vertex containment and real body/garment surface intersections together. */
    garmentPenetrationReport(
        body: { positions: readonly (readonly number[])[]; triangles: readonly (readonly number[])[] },
        garment: { positions: readonly (readonly number[])[]; triangles: readonly (readonly number[])[] },
    ): {
        penetrated: boolean;
        bodyVerticesInside: number[];
        surfaceIntersections: Array<{
            aTriangle: number;
            bTriangle: number;
            segment?: [[number, number, number], [number, number, number]];
        }>;
    };
    /** Evaluates persistent hair roots, resampling, locked lengths and motion proxies. */
    hairEngineEvaluate(request: unknown): {
        strands: Array<{
            name: string;
            region: string;
            face: number;
            triangle: [number, number, number];
            barycentric: [number, number, number];
            points: Array<[number, number, number]>;
            arcLengthMm: number;
            proxy: {
                root: [number, number, number];
                mid: [number, number, number];
                tip: [number, number, number];
            };
            children: Array<{
                childIndex: number;
                points: Array<[number, number, number]>;
                vertices: Array<[number, number, number]>;
                faces: Array<[number, number, number]>;
                normals: Array<[number, number, number]>;
                uvs: Array<[number, number]>;
                flow: Array<[number, number, number]>;
                arcLengthMm: number;
                proxy: {
                    root: [number, number, number];
                    mid: [number, number, number];
                    tip: [number, number, number];
                };
            }>;
        }>;
        renderOrder: number[];
    };
    /** Parses and validates one standalone hairstyle asset document JSON text. */
    hairstyleParse(text: string): string;
    /** Reads the saved project hairstyle asset and mount state from canonical text. */
    hairstyleRead(document: string): string | null | undefined;
    /** Evaluates the mounted project hairstyle against a current scalp mesh. */
    hairstyleEvaluate(document: string, scalp: { positions: readonly (readonly number[])[]; triangles: readonly (readonly number[])[] }): unknown;
    /** Validates calibrated face controls with native f32 precision and joint zones. */
    faceValidateControls(request: FaceControlValidateRequest): boolean;
    /** Resolves expression channels through manual, automatic, emotion and calibration rules. */
    expressionResolve(request: ExpressionResolveRequest): ExpressionResolvedChannel[];
    /** Evaluates one outfit over a capability catalog. */
    wardrobeEvaluate(request: WardrobeEvaluateRequest): WardrobeReport;
    /** Applies one outfit change atomically and reports whether it was published. */
    wardrobeApply(request: WardrobeApplyRequest): WardrobeCommit;
    /** Plans a project-bound wardrobe change from the target character record and visible parts. */
    wardrobeProjectPlan(document: string, request: WardrobeProjectRequest): WardrobeProjectPlan;
    /** Resolves main and attachment local bone chains with active and sleeping tracks. */
    localChainResolve(state: LocalChainState): LocalChainResolved;
    /** Applies one local chain attach, detach or track write and answers the next state. */
    localChainApply(request: LocalChainApplyRequest): LocalChainApplyResult;
    /** Resolved model instances with derived world roots, attachments and ports. */
    docModelGraph(document: string): Array<{
        key: string;
        path: string;
        definitionKey: string;
        translation: [number, number, number];
        rotation: [number, number, number, number];
        host?: string | null;
        port?: string | null;
        portCapability?: string | null;
        portVersion?: number | null;
        ports: Array<{
            name: string;
            point: [number, number, number];
            normal?: [number, number, number] | null;
            up?: [number, number, number] | null;
            rotation?: [number, number, number, number] | null;
            capability: string;
            version: number;
        }>;
    }>;
    /** Measured topology; the request defaults to every definition at the evaluated stage. */
    docDiagnose(document: string, request?: unknown): unknown;
    /** Live vertices of one definition. */
    docVertices(document: string, request: { definition: number }): {
        definition: number;
        vertices: Array<{ id: number; position: [number, number, number] }>;
    };
    /** OBJ text of one definition or of the merged visible placements. */
    docExportObj(document: string, request?: { definition?: number; name?: string; precision?: number; stage?: 'control' | 'evaluated' }): string;
    /** Renders the document; answers typed size and raw PNG bytes per pass. */
    docRender(document: string, request: unknown): NativeRenderAnswer;
    /** Evaluates the document at one instant; answers joints, morphs and deformed vertices. */
    docEvaluate(document: string, request?: unknown): unknown;
    /** Checks the document at rest and at one instant; answers the typed health report. */
    docCheck(document: string, request?: unknown): unknown;
    /** Writes the visible scene as one binary glTF; answers the byte length, raw bytes and explicit losses. */
    docExportGlb(document: string, request?: unknown): {
        bytes: number;
        glb: Uint8Array;
        losses: Array<{ code: string; disposition: string; target: string; detail: string }>;
    };
    /** Writes the visible scene as one static exchange format with resources and losses. */
    docExportStatic(document: string, format: 'stl' | 'ply' | 'off' | 'obj' | 'dae' | 'gltf' | '3mf' | 'x3d' | 'usda' | 'usdz'): {
        format: string;
        bytes: number;
        data: Uint8Array;
        resources: Array<{ path: string; data: Uint8Array }>;
        losses: Array<{ code: string; target: string; detail: string }>;
    };
    /** Picks the frontmost surface at one pixel; answers typed x, y, size and hit. */
    docPick(document: string, request: unknown): NativePickAnswer;
    /** Poses a declared skeleton; answers typed posed joints and clamped names. */
    skeletalAnimationPose(request: unknown): {
        joints: Array<{ name: string; head: [number, number, number]; tail: [number, number, number]; length: number }>;
        clamped: string[];
    };
    /** Deforms local positions under a declared pose; answers typed positions. */
    skeletalAnimationDeform(request: unknown): { positions: Array<[number, number, number]> };
    skeletalAnimationDeformWithCorrectives(request: unknown): {
        positions: Array<[number, number, number]>;
        correctives: Array<{ name: string; weight: number }>;
    };
    deformLibraryEvaluate(
        library: unknown,
        settings: readonly unknown[],
    ): {
        deltas: Array<[number, number, number]>;
        byScope: Array<{
            scope: 'body-proportion' | 'identity' | 'expression-calibration' | 'performance';
            deltas: Array<[number, number, number]>;
        }>;
        parameters: Array<{ name: string; scope: 'body-proportion' | 'identity' | 'expression-calibration' | 'performance'; value: number; active: boolean }>;
        lockedVertices: number[];
    };
    /** Reads the saved project deformation library, readings and evaluation from document text. */
    deformLibraryRead(document: string): string | null | undefined;
    /** Solves a two-bone chain; answers typed elbow, effector, reached and residual. */
    skeletalAnimationInverseKinematics(request: unknown): {
        elbow: [number, number, number];
        effector: [number, number, number];
        reached: boolean;
        residual: number;
    };
    /** Samples a keyed clip; answers typed rotations, clamped names, frame, length and loop mode. */
    skeletalAnimationSample(request: unknown): {
        rotations: Array<{ joint: string; axis: [number, number, number]; degrees: number }>;
        clamped: string[];
        frame: number;
        length: number;
        loopMode: 'once' | 'repeat' | 'ping-pong';
    };
    /** Transforms a batch of points and directions by one rigid frame. */
    transformRigid(request: unknown): { points: [number, number, number][]; vectors: [number, number, number][] };
    /** Composes an outer rigid frame with a batch of inner frames. */
    composeRigid(request: unknown): {
        frames: Array<{ translation: [number, number, number]; rotation: [number, number, number, number] }>;
    };
    /** Builds a unit quaternion from an axis and a turn in degrees. */
    rotationFromAxisAngle(axis: readonly [number, number, number], degrees: number): [number, number, number, number];
    /** Imports an OBJ/GLB/PMX/glTF/STL/MQO/PMD/FBX asset as a fresh document plus its report, resolving optional external resources by URI. `strict` rejects PMX/PMD/FBX shortfalls; `sourcePath` resolves sibling files on disk. */
    docPrepareVpdClip(document: string, bytes: Uint8Array, name: string): string;
    docPrepareVrmaClip(document: string, bytes: Uint8Array, name: string, take: number, strict: boolean): string;
    docPrepareBvhClip(document: string, bytes: Uint8Array, name: string, jointMap?: string, positionScale?: number, strict?: boolean): string;
    docPrepareMayaSourceClip(document: string, bytes: Uint8Array, name: string, optionsJson?: string): string;
    docPrepareVmdClip(document: string, bytes: Uint8Array, name: string): string;
    docPrepareFbxClip(document: string, model: Uint8Array, action: Uint8Array, name: string, stack?: string): string;
    docImportAsset(
        format: string,
        bytes: Uint8Array,
        resources?: ReadonlyArray<{ readonly path: string; readonly bytes: Uint8Array }>,
        strict?: boolean,
        sourcePath?: string,
        assetEntry?: string,
    ): NativeImportAssetAnswer;
    /** Reads the timeline audio state; `state` is null before any timeline exists. */
    audioState(document: string): { state: NativeAudioState | null };
    /** Mixes a project frame window into interleaved stereo samples. */
    audioMix(document: string, request?: NativeAudioMixRequest): NativeAudioMixAnswer;
    /** Exports the timeline audio as PCM16 WAV bytes. */
    audioExportWav(document: string): { bytes: number; wav: Uint8Array };
    /** Summarizes one embedded asset's waveform into fixed peak bins. */
    audioWaveform(document: string, asset: string, bins: number): NativeAudioWaveform;
    /** Starts native device playback over a project frame window. */
    audioPlaybackStart(document: string, request?: NativePlaybackRequest): NativePlaybackStatus;
    /** Reads or drives the active native device playback. */
    audioPlaybackControl(action: string, frame?: number): NativePlaybackStatus;
}

const PLATFORM_PACKAGE = `@wae/open-3d-${process.platform}-${process.arch}`;

/** Specifiers to try: optional env override, then the platform package. */
export function nativeCandidates(): string[] {
    const override = process.env.OPEN3D_NATIVE;
    const packages = [PLATFORM_PACKAGE];
    return override ? [override, ...packages] : packages;
}

function load(): NativeBinding {
    const errors: string[] = [];
    for (const candidate of nativeCandidates()) {
        try {
            return require(candidate) as NativeBinding;
        }
        catch (error) {
            errors.push(`${candidate}: ${error instanceof Error ? error.message : String(error)}`);
        }
    }
    throw new Error(
        `Open3D native binding is not available for ${process.platform}-${process.arch}.\n` +
            `Set OPEN3D_NATIVE to a built .node file, or install ${PLATFORM_PACKAGE}.\n` +
            `Tried:\n${errors.map((line) => `  - ${line}`).join('\n')}`,
    );
}

export const native = load();
