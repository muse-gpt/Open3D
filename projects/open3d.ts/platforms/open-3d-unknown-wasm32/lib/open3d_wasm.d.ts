/* tslint:disable */
/* eslint-disable */

/**
 * Build provenance of this WebAssembly module.
 */
export function build(): any;

/**
 * Composes an outer rigid frame with a batch of inner frames.
 */
export function composeRigid(request: string): any;

/**
 * The frozen basis a host must agree with before sending authoring work.
 */
export function contractSurface(): any;

/**
 * Applies a batch of modelling commands atomically.
 */
export function docApply(document: string, commands: string, request?: string | null): any;

/**
 * Checks the document at rest and at one instant.
 */
export function docCheck(document: string, request?: string | null): any;

/**
 * Measured topology and deformation health of a document.
 */
export function docDiagnose(document: string, request?: string | null): any;

/**
 * Reports what changed between two document revisions.
 */
export function docDiff(before: string, after: string): any;

/**
 * Evaluates joints, morphs and deformed vertices at one instant.
 */
export function docEvaluate(document: string, request?: string | null): any;

/**
 * Writes the visible scene as one binary glTF.
 */
export function docExportGlb(document: string, request?: string | null): string;

/**
 * OBJ text of one definition or of the merged visible placements.
 */
export function docExportObj(document: string, request?: string | null): string;

/**
 * Canonical JSON text of a new, empty modelling document.
 */
export function docNew(): string;

/**
 * Picks the frontmost surface at one pixel.
 */
export function docPick(document: string, request: string): any;

/**
 * Renders the document into the requested PNG passes.
 */
export function docRender(document: string, request: string): any;

/**
 * Stamps restored content with a newer revision.
 */
export function docStamp(document: string, request?: string | null): any;

/**
 * Ids, names, counts, previews and world bounds of a document.
 */
export function docSummary(document: string): any;

/**
 * Live vertices of one definition.
 */
export function docVertices(document: string, request: string): any;

/**
 * Deforms local positions under a declared pose.
 */
export function skeletalAnimationDeform(request: string): any;

/**
 * Solves a two-bone chain.
 */
export function skeletalAnimationInverseKinematics(request: string): any;

/**
 * Poses a declared skeleton.
 */
export function skeletalAnimationPose(request: string): any;

/**
 * Samples a keyed clip.
 */
export function skeletalAnimationSample(request: string): any;

/**
 * Transforms a batch of points and directions by one rigid frame.
 */
export function transformRigid(request: string): any;

/**
 * Library version shared with the desktop addon.
 */
export function version(): string;

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
    readonly build: () => [number, number, number];
    readonly composeRigid: (a: number, b: number) => [number, number, number];
    readonly contractSurface: () => [number, number, number];
    readonly docApply: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number, number];
    readonly docCheck: (a: number, b: number, c: number, d: number) => [number, number, number];
    readonly docDiagnose: (a: number, b: number, c: number, d: number) => [number, number, number];
    readonly docDiff: (a: number, b: number, c: number, d: number) => [number, number, number];
    readonly docEvaluate: (a: number, b: number, c: number, d: number) => [number, number, number];
    readonly docExportGlb: (a: number, b: number, c: number, d: number) => [number, number, number, number];
    readonly docExportObj: (a: number, b: number, c: number, d: number) => [number, number, number, number];
    readonly docNew: () => [number, number, number, number];
    readonly docPick: (a: number, b: number, c: number, d: number) => [number, number, number];
    readonly docRender: (a: number, b: number, c: number, d: number) => [number, number, number];
    readonly docStamp: (a: number, b: number, c: number, d: number) => [number, number, number];
    readonly docSummary: (a: number, b: number) => [number, number, number];
    readonly docVertices: (a: number, b: number, c: number, d: number) => [number, number, number];
    readonly skeletalAnimationDeform: (a: number, b: number) => [number, number, number];
    readonly skeletalAnimationInverseKinematics: (a: number, b: number) => [number, number, number];
    readonly skeletalAnimationPose: (a: number, b: number) => [number, number, number];
    readonly skeletalAnimationSample: (a: number, b: number) => [number, number, number];
    readonly transformRigid: (a: number, b: number) => [number, number, number];
    readonly version: () => [number, number];
    readonly __wbindgen_exn_store: (a: number) => void;
    readonly __externref_table_alloc: () => number;
    readonly __wbindgen_externrefs: WebAssembly.Table;
    readonly __externref_table_dealloc: (a: number) => void;
    readonly __wbindgen_malloc: (a: number, b: number) => number;
    readonly __wbindgen_realloc: (a: number, b: number, c: number, d: number) => number;
    readonly __wbindgen_free: (a: number, b: number, c: number) => void;
    readonly __wbindgen_start: () => void;
}

export type SyncInitInput = BufferSource | WebAssembly.Module;

/**
 * Instantiates the given `module`, which can either be bytes or
 * a precompiled `WebAssembly.Module`.
 *
 * @param {{ module: SyncInitInput }} module - Passing `SyncInitInput` directly is deprecated.
 *
 * @returns {InitOutput}
 */
export function initSync(module: { module: SyncInitInput } | SyncInitInput): InitOutput;

/**
 * If `module_or_path` is {RequestInfo} or {URL}, makes a request and
 * for everything else, calls `WebAssembly.instantiate` directly.
 *
 * @param {{ module_or_path: InitInput | Promise<InitInput> }} module_or_path - Passing `InitInput` directly is deprecated.
 *
 * @returns {Promise<InitOutput>}
 */
export default function __wbg_init (module_or_path?: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>): Promise<InitOutput>;
