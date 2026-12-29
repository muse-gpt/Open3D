import type { Vec3 } from './document.js';
import { native } from './native.js';

/** Semantic channel a deformation parameter belongs to. */
export type DeformScope = 'body-proportion' | 'identity' | 'expression-calibration' | 'performance';

/** One signed-end deformation parameter; positive and negative offsets stay separate. */
export interface DeformParameter {
    readonly name: string;
    readonly unit: string;
    readonly scope: DeformScope;
    readonly range: readonly [number, number];
    readonly default: number;
    readonly positive: readonly Vec3[];
    readonly negative: readonly Vec3[];
    /** Source vertex index to render vertex index. */
    readonly sourceToRender: readonly number[];
}

/** Joint sum limit on two parameter readings. */
export interface DeformJointLimit {
    readonly a: string;
    readonly b: string;
    readonly minSum: number;
    readonly maxSum: number;
}

/** A reusable deformation asset library evaluated into render-vertex offsets. */
export interface DeformLibrary {
    readonly name: string;
    readonly renderVertexCount: number;
    readonly parameters: readonly DeformParameter[];
    readonly jointLimits?: readonly DeformJointLimit[];
    /** Render vertices that never receive any parameter offset. */
    readonly lockedVertices?: readonly number[];
}

/** One parameter reading supplied to evaluation. */
export interface DeformSetting {
    readonly name: string;
    readonly value: number;
}

/** Render-vertex offsets produced by one scope. */
export interface DeformScopeDeltas {
    readonly scope: DeformScope;
    readonly deltas: readonly Vec3[];
}

/** One evaluated parameter summary. */
export interface EvaluatedDeformParameter {
    readonly name: string;
    readonly scope: DeformScope;
    readonly value: number;
    readonly active: boolean;
}

/** Offsets and summaries from one library evaluation. */
export interface DeformEvaluation {
    readonly deltas: readonly Vec3[];
    readonly byScope: readonly DeformScopeDeltas[];
    readonly parameters: readonly EvaluatedDeformParameter[];
    readonly lockedVertices: readonly number[];
}

/** Evaluates a deformation library with signed ends, scope separation, limits and locked regions. */
export function evaluateDeformLibrary(
    library: DeformLibrary,
    settings: readonly DeformSetting[] = [],
): DeformEvaluation {
    return native.deformLibraryEvaluate(library, settings);
}