/**
 * Shared garment fitting over semantic body regions and measurements.
 *
 * A fit is derived on the native side: the body map and garment pattern are
 * never rewritten, and two topologies mapped onto one family interface fit the
 * same garment source without per-character pattern copies.
 */
import { native } from './native.js';
import type {
    GarmentAnchor,
    GarmentBody,
    GarmentFamily,
    GarmentFitRegion,
    GarmentFitRequest,
    GarmentFitted,
    GarmentFittedMesh,
    GarmentMeshFitRequest,
    GarmentMeshSource,
    GarmentMeshVertex,
    GarmentPattern,
    GarmentRefitRequest,
    GarmentRegion,
    GarmentScale,
} from './native.js';

export type {
    GarmentAnchor,
    GarmentBody,
    GarmentFamily,
    GarmentFitRegion,
    GarmentFitRequest,
    GarmentFitted,
    GarmentFittedMesh,
    GarmentMeshFitRequest,
    GarmentMeshSource,
    GarmentMeshVertex,
    GarmentPattern,
    GarmentRefitRequest,
    GarmentRegion,
    GarmentScale,
};

/** Fits one shared garment pattern to one body through its family interface. */
export function fitGarment(request: GarmentFitRequest): GarmentFitted {
    return native.garmentFit(request);
}

/** Re-derives a previously fitted garment after its body measurements changed. */
export function refitGarment(request: GarmentRefitRequest): GarmentFitted {
    return native.garmentRefit(request);
}

/** Fits a shared garment mesh source and returns its derived world-space vertices. */
export function fitGarmentMesh(request: GarmentMeshFitRequest): GarmentFittedMesh {
    return native.garmentFitMesh(request);
}

/** One rigid fastener pinned to a fitted anchor. */
export interface GarmentFastener {
    readonly name: string;
    readonly anchor: string;
    readonly localMm: readonly [number, number, number];
}

/** One region thickness/ease constraint; omitted `order` covers every layer. */
export interface GarmentRegionConstraint {
    readonly region: string;
    readonly order?: number;
    readonly minThicknessMm?: number;
    readonly maxThicknessMm?: number;
    readonly minEaseMm?: number;
    readonly maxEaseMm?: number;
}

/** One forbidden joint projection guard. */
export interface GarmentProjectionGuard {
    readonly jointRegion: string;
    readonly forbiddenAnchors: readonly string[];
    readonly radiusMm: number;
    readonly reason: string;
}

/** Extra fitting rules evaluated over an existing fit. */
export interface GarmentRules {
    readonly fasteners: readonly GarmentFastener[];
    readonly constraints: readonly GarmentRegionConstraint[];
    readonly projectionGuards: readonly GarmentProjectionGuard[];
}

/** A garment rules evaluation request carrying the fit it validates. */
export interface GarmentRulesRequest {
    readonly family: GarmentFamily;
    readonly body: GarmentBody;
    readonly pattern: GarmentPattern;
    readonly fitted: GarmentFitted;
    readonly rules: GarmentRules;
}

/** One placed rigid fastener. */
export interface GarmentFastenerPlacement {
    readonly name: string;
    readonly anchor: string;
    readonly point: [number, number, number];
    readonly axesX: [number, number, number];
    readonly axesY: [number, number, number];
    readonly axesZ: [number, number, number];
}

/** Readback of one constrained region layer. */
export interface GarmentConstraintReading {
    readonly region: string;
    readonly order: number;
    readonly easeMm: number;
    readonly thicknessMm: number;
}

/** Result of evaluating garment rules. */
export interface GarmentRulesResult {
    readonly fasteners: readonly GarmentFastenerPlacement[];
    readonly readings: readonly GarmentConstraintReading[];
}

/** Evaluates rigid fasteners, region constraints and joint projection guards over a fit. */
export function evaluateGarmentRules(request: GarmentRulesRequest): GarmentRulesResult {
    return native.garmentEvaluateRules(request);
}
