import { native } from './native.js';

type Vec3 = [number, number, number];

/** Scalp control mesh for persistent hair-root rebinding. */
export interface HairScalpMesh {
    readonly positions: readonly Vec3[];
    readonly triangles: readonly [number, number, number][];
}

/** One persistent hair root and cubic guide. */
export interface HairStrandRoot {
    readonly name: string;
    readonly face: number;
    readonly triangle: readonly [number, number, number];
    readonly barycentric: Vec3;
    readonly guide: readonly [Vec3, Vec3, Vec3];
    readonly steps: number;
    readonly lockLengthMm?: number;
    readonly layerOffsetMm?: number;
    /** Width direction in the scalp frame; defaults to the scalp AB axis. */
    readonly widthAxis?: Vec3;
    /** Full widths at root and tip in millimetres; defaults to 4 and 1. */
    readonly widths?: readonly [number, number];
    readonly twistDegrees?: number;
    /** Number of split children, 1..=8; defaults to 1. */
    readonly splits?: number;
    /** Lateral spacing between adjacent split children at the tip, in millimetres. */
    readonly splitSpreadMm?: number;
    readonly region: string;
    /** Overlap draw order; lower values draw first, ties keep input order. */
    readonly overlapOrder?: number;
}

/** Two-bone motion proxy derived from a resampled strand. */
export interface HairMotionProxy {
    readonly root: Vec3;
    readonly mid: Vec3;
    readonly tip: Vec3;
}

/** One split child's real ribbon mesh and centerline. */
export interface HairRibbonMesh {
    readonly childIndex: number;
    readonly points: readonly Vec3[];
    /** Two vertices per centerline point (left and right edge). */
    readonly vertices: readonly Vec3[];
    /** Two triangles per longitudinal segment, wound so the front face matches `normals`. */
    readonly faces: readonly [number, number, number][];
    /** One outward unit normal per vertex. */
    readonly normals: readonly Vec3[];
    /** One UV per vertex: U across the ribbon (left 0, right 1), V along arc length (root 0, tip 1). */
    readonly uvs: readonly [number, number][];
    /** Unit flow tangent at each centerline point. */
    readonly flow: readonly Vec3[];
    readonly arcLengthMm: number;
    readonly proxy: HairMotionProxy;
}

/** One evaluated strand with rebound root, centerline, proxy and ribbon children. */
export interface HairStrandSample {
    readonly name: string;
    readonly region: string;
    readonly face: number;
    readonly triangle: [number, number, number];
    readonly barycentric: Vec3;
    readonly points: readonly Vec3[];
    readonly arcLengthMm: number;
    readonly proxy: HairMotionProxy;
    readonly children: readonly HairRibbonMesh[];
}

/** Hair engine evaluation request. */
export interface HairEngineRequest {
    readonly scalp: HairScalpMesh;
    readonly roots: readonly HairStrandRoot[];
}

/** Hair engine evaluation result. */
export interface HairEngineResult {
    readonly strands: readonly HairStrandSample[];
    /** Strand indices sorted by overlapOrder ascending, ties in input order. */
    readonly renderOrder: readonly number[];
}

/** Evaluates persistent roots, arc-length resampling, locked lengths and motion proxies. */
export function evaluateHairEngine(request: HairEngineRequest): HairEngineResult {
    return native.hairEngineEvaluate({
        scalp: request.scalp,
        roots: request.roots.map((root) => ({
            ...root,
            layerOffsetMm: root.layerOffsetMm ?? 0,
            widthAxis: root.widthAxis ?? [1, 0, 0],
            widths: root.widths ?? [4, 1],
            twistDegrees: root.twistDegrees ?? 0,
            splits: root.splits ?? 1,
            splitSpreadMm: root.splitSpreadMm ?? 0,
            overlapOrder: root.overlapOrder ?? 0,
        })),
    });
}