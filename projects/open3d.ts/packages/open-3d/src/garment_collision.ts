import type { Vec3 } from './document.js';
import { native } from './native.js';

/** Triangle surface mesh used for garment/body and layer collision detection. */
export interface GarmentSurfaceMesh {
    readonly positions: readonly Vec3[];
    readonly triangles: readonly (readonly [number, number, number])[];
}

/** One pair of triangles whose surfaces genuinely intersect. */
export interface GarmentTriangleIntersection {
    readonly aTriangle: number;
    readonly bTriangle: number;
    /** Actual intersection line segment; absent for a coplanar overlap. */
    readonly segment?: readonly [Vec3, Vec3];
}

/** Combined point-containment and real surface-crossing penetration report. */
export interface GarmentPenetrationReport {
    readonly penetrated: boolean;
    readonly bodyVerticesInside: readonly number[];
    readonly surfaceIntersections: readonly GarmentTriangleIntersection[];
}

/** Finds all intersecting triangle pairs between two surfaces, including crossings with no vertex inside. */
export function intersectGarmentSurfaces(
    first: GarmentSurfaceMesh,
    second: GarmentSurfaceMesh,
): GarmentTriangleIntersection[] {
    return native.garmentSurfaceIntersections(
        { positions: first.positions, triangles: first.triangles },
        { positions: second.positions, triangles: second.triangles },
    );
}

/** Checks both vertex containment and real surface intersections for a garment over a body. */
export function detectGarmentPenetration(
    body: GarmentSurfaceMesh,
    garment: GarmentSurfaceMesh,
): GarmentPenetrationReport {
    return native.garmentPenetrationReport(
        { positions: body.positions, triangles: body.triangles },
        { positions: garment.positions, triangles: garment.triangles },
    );
}