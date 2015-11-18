import { definePreset } from '../preset.js';
import { AnimeHairBob, AnimeHairLong } from './anime-hair.model.js';
import AnimeSoftHead from './anime-head.model.js';
import { AnimeStudioScene, AnimeValleyScene } from './anime-scene.model.js';

const neutralHead = {
    faceWidth: 1,
    chinLength: 1,
    eyeSize: 1,
    hairLength: 1,
    eyeSpacing: 1,
    eyeCornerTilt: 0,
    browHeight: 0,
    mouthCorner: 1,
    mouthWidth: 1,
    mouthNeutralLift: 0,
    irisColor: '#666773',
    include: 1,
    withHair: 0,
};

/** Default neutral face preset for the anime head without built-in hair. */
export const AnimeFacePresetA = definePreset({
    name: 'anime-face-a',
    note: 'default neutral face',
    parts: [{ path: 'head', definition: AnimeSoftHead.key, params: neutralHead }],
});

/** Refined face preset matching the 08 variant. */
export const AnimeFacePresetB = definePreset({
    name: 'anime-face-b',
    note: 'refined face with wider eyes and lifted corners',
    parts: [
        {
            path: 'head',
            definition: AnimeSoftHead.key,
            params: {
                ...neutralHead,
                faceWidth: 0.94,
                chinLength: 0.92,
                eyeSize: 1.06,
                eyeSpacing: 1.03,
                eyeCornerTilt: 4,
                browHeight: 2,
                mouthCorner: 1.08,
                irisColor: '#5b8fd8',
            },
        },
    ],
});

/** Long layered hair preset. */
export const AnimeHairPresetLong = definePreset({
    name: 'anime-hair-long',
    note: 'long layered hair',
    parts: [{ path: 'hair', definition: AnimeHairLong.key, params: { hairLength: 1 } }],
});

/** Short swept bob preset. */
export const AnimeHairPresetBob = definePreset({
    name: 'anime-hair-bob',
    note: 'short swept bob',
    parts: [{ path: 'hair', definition: AnimeHairBob.key, params: { hairLength: 0.7 } }],
});

/** Neutral studio background preset, stored as a replaceable scene part. */
export const AnimeScenePresetStudio = definePreset({
    name: 'anime-scene-studio',
    note: 'neutral review studio background',
    parts: [{ path: 'env', definition: AnimeStudioScene.key }],
});

/** Grass and rock valley background preset. */
export const AnimeScenePresetValley = definePreset({
    name: 'anime-scene-valley',
    note: 'grass and rock valley background',
    parts: [{ path: 'env', definition: AnimeValleyScene.key }],
});
