/* tslint:disable */
/* eslint-disable */

export function build(): any;

export function composeRigid(__wae_arg0: any): any;

export function contractSurface(): any;

export function docApply(__wae_arg0: any, __wae_arg1: any, __wae_arg2: any): any;

export function docCheck(__wae_arg0: any, __wae_arg1: any): any;

export function docDiagnose(__wae_arg0: any, __wae_arg1: any): any;

export function docDiff(__wae_arg0: any, __wae_arg1: any): any;

export function docEvaluate(__wae_arg0: any, __wae_arg1: any): any;

export function docExportGlb(__wae_arg0: any, __wae_arg1: any): any;

export function docExportObj(__wae_arg0: any, __wae_arg1: any): any;

export function docNew(): any;

export function docPick(__wae_arg0: any, __wae_arg1: any): any;

export function docRender(__wae_arg0: any, __wae_arg1: any): any;

export function docStamp(__wae_arg0: any, __wae_arg1: any): any;

export function docSummary(__wae_arg0: any): any;

export function docVertices(__wae_arg0: any, __wae_arg1: any): any;

export function rotationFromAxisAngle(__wae_arg0: any, __wae_arg1: any): any;

export function skeletalAnimationDeform(__wae_arg0: any): any;

export function skeletalAnimationInverseKinematics(__wae_arg0: any): any;

export function skeletalAnimationPose(__wae_arg0: any): any;

export function skeletalAnimationSample(__wae_arg0: any): any;

export function transformRigid(__wae_arg0: any): any;

export function version(): any;

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
    readonly build: () => [number, number, number];
    readonly composeRigid: (a: any) => [number, number, number];
    readonly contractSurface: () => [number, number, number];
    readonly docApply: (a: any, b: any, c: any) => [number, number, number];
    readonly docCheck: (a: any, b: any) => [number, number, number];
    readonly docDiagnose: (a: any, b: any) => [number, number, number];
    readonly docDiff: (a: any, b: any) => [number, number, number];
    readonly docEvaluate: (a: any, b: any) => [number, number, number];
    readonly docExportGlb: (a: any, b: any) => [number, number, number];
    readonly docExportObj: (a: any, b: any) => [number, number, number];
    readonly docNew: () => [number, number, number];
    readonly docPick: (a: any, b: any) => [number, number, number];
    readonly docRender: (a: any, b: any) => [number, number, number];
    readonly docStamp: (a: any, b: any) => [number, number, number];
    readonly docSummary: (a: any) => [number, number, number];
    readonly docVertices: (a: any, b: any) => [number, number, number];
    readonly rotationFromAxisAngle: (a: any, b: any) => [number, number, number];
    readonly skeletalAnimationDeform: (a: any) => [number, number, number];
    readonly skeletalAnimationInverseKinematics: (a: any) => [number, number, number];
    readonly skeletalAnimationPose: (a: any) => [number, number, number];
    readonly skeletalAnimationSample: (a: any) => [number, number, number];
    readonly transformRigid: (a: any) => [number, number, number];
    readonly version: () => [number, number, number];
    readonly __wbindgen_malloc: (a: number, b: number) => number;
    readonly __wbindgen_realloc: (a: number, b: number, c: number, d: number) => number;
    readonly __wbindgen_free: (a: number, b: number, c: number) => void;
    readonly __wbindgen_exn_store: (a: number) => void;
    readonly __externref_table_alloc: () => number;
    readonly __wbindgen_externrefs: WebAssembly.Table;
    readonly __externref_table_dealloc: (a: number) => void;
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
