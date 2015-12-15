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
