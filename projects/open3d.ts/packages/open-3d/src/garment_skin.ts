import { native } from './native.js';
import type { GarmentFittedMesh, GarmentSkin, SkinnedGarmentMesh } from './native.js';

export type { GarmentSkin, GarmentSkinBone, GarmentSkinWeight, SkinnedGarmentMesh } from './native.js';

/** Skins a fitted garment with its own weights, independent of body skin weights. */
export function skinGarmentMesh(fitted: GarmentFittedMesh, skin: GarmentSkin): SkinnedGarmentMesh {
    return native.garmentSkinMesh({ fitted, skin });
}