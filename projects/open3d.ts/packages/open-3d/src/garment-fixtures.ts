/**
 * Engineering fixtures for shared clothing: one humanoid family interface,
 * two different body topologies mapped onto it, and one frozen coat pattern.
 * Production bodies and garments keep their own assets.
 */
import type { GarmentBody, GarmentFamily, GarmentMeshSource, GarmentPattern } from './garment.js';

const identity = {
    axesX: [1, 0, 0] as [number, number, number],
    axesY: [0, 1, 0] as [number, number, number],
    axesZ: [0, 0, 1] as [number, number, number],
};

/** Humanoid family interface shared by every synthetic body. */
export const SYNTHETIC_HUMANOID_FAMILY: GarmentFamily = Object.freeze({
    id: 'fixtures/humanoid-family',
    interfaceVersion: 1,
    regions: ['collar', 'shoulder.L', 'shoulder.R', 'cuff.L', 'chest'],
    measurementBounds: [
        { name: 'shoulderWidth', min: 240, max: 400 },
        { name: 'chestWidth', min: 150, max: 260 },
    ],
    forbiddenMeasurements: [
        {
            a: 'shoulderWidth',
            aMin: 360,
            aMax: 400,
            b: 'chestWidth',
            bMin: 150,
            bMax: 190,
            reason: 'wide shoulders with a narrow chest exceed the armhole range',
        },
    ],
});

/** One short coat source shared by every body of the synthetic family. */
export const SYNTHETIC_SHORT_COAT_PATTERN: GarmentPattern = Object.freeze({
    id: 'fixtures/short-coat',
    revision: '1',
    interfaceVersion: 1,
    anchors: [
        { name: 'collar', region: 'collar', offsetMm: [0, 0, 2] as [number, number, number] },
        {
            name: 'strap.L',
            region: 'collar',
            offsetMm: [50, 0, 4] as [number, number, number],
            scaleBy: { measurement: 'shoulderWidth', baseline: 300, axis: 0 },
        },
        { name: 'shoulder.L', region: 'shoulder.L', offsetMm: [0, 0, 0] as [number, number, number] },
        { name: 'cuff.L', region: 'cuff.L', offsetMm: [0, 0, 0] as [number, number, number] },
    ],
    fitRegions: [{ region: 'chest', easeMm: 4, thicknessMm: 2, order: 1 }],
    occupies: ['torso.outer'],
});

/** One layered pattern: inner shirt order 1 then outer coat order 2 on the same chest. */
export const SYNTHETIC_LAYERED_COAT_PATTERN: GarmentPattern = Object.freeze({
    id: 'fixtures/layered-coat',
    revision: '1',
    interfaceVersion: 1,
    anchors: SYNTHETIC_SHORT_COAT_PATTERN.anchors,
    fitRegions: [
        { region: 'chest', easeMm: 2, thicknessMm: 1, order: 1 },
        { region: 'chest', easeMm: 4, thicknessMm: 2, order: 2 },
    ],
    occupies: ['torso.outer'],
});

/** One shared coat mesh source with inner and outer chest rings plus anchor vertices. */
export const SYNTHETIC_SHORT_COAT_MESH: GarmentMeshSource = Object.freeze({
    id: 'fixtures/short-coat',
    revision: '1',
    interfaceVersion: 1,
    vertices: [
        { region: 'chest', local: [1, 0, 0] as [number, number, number], inner: false },
        { region: 'chest', local: [0, 0, 1] as [number, number, number], inner: false },
        { region: 'chest', local: [-1, 0, 0] as [number, number, number], inner: false },
        { region: 'chest', local: [0, 0, -1] as [number, number, number], inner: false },
        { region: 'chest', local: [1, 0, 0] as [number, number, number], inner: true },
        { region: 'chest', local: [0, 0, 1] as [number, number, number], inner: true },
        { region: 'chest', local: [-1, 0, 0] as [number, number, number], inner: true },
        { region: 'chest', local: [0, 0, -1] as [number, number, number], inner: true },
        { anchor: 'collar', local: [0, 0, 0] as [number, number, number], inner: false },
        { anchor: 'strap.L', local: [0, 0, 0] as [number, number, number], inner: false },
        { anchor: 'shoulder.L', local: [0, 0, 0] as [number, number, number], inner: false },
        { anchor: 'cuff.L', local: [0, 0, 0] as [number, number, number], inner: false },
    ],
    triangles: [
        [0, 1, 2],
        [0, 2, 3],
        [4, 6, 5],
        [4, 7, 6],
        [8, 9, 10],
        [9, 10, 11],
    ] as Array<[number, number, number]>,
});

/** One shared layered mesh source selecting order 1 shirt and order 2 coat shells. */
export const SYNTHETIC_LAYERED_COAT_MESH: GarmentMeshSource = Object.freeze({
    ...SYNTHETIC_SHORT_COAT_MESH,
    id: 'fixtures/layered-coat',
    vertices: [
        { region: 'chest', local: [1, 0, 0] as [number, number, number], order: 1, inner: false },
        { region: 'chest', local: [0, 0, 1] as [number, number, number], order: 1, inner: false },
        { region: 'chest', local: [-1, 0, 0] as [number, number, number], order: 2, inner: true },
        { region: 'chest', local: [0, 0, 1] as [number, number, number], order: 2, inner: true },
        { region: 'chest', local: [1, 0, 0] as [number, number, number], order: 2, inner: false },
        { region: 'chest', local: [0, 0, 1] as [number, number, number], order: 2, inner: false },
    ],
    triangles: [
        [0, 1, 2],
        [1, 3, 2],
        [2, 3, 4],
        [3, 5, 4],
    ] as Array<[number, number, number]>,
});

export interface SyntheticBodyMesh {
    readonly topology: string;
    readonly revision: string;
    readonly positions: Array<[number, number, number]>;
    readonly triangles: Array<[number, number, number]>;
    /** Base iris colour of this identity; fitting never reads it. */
    readonly eyeColor: string;
}

/**
 * Actual body meshes for the synthetic topologies: A uses a boxy 6-face body,
 * B uses a profile-grid torso with a different vertex count and connectivity;
 * a third identity changes only head vertices, leaving shared garment regions.
 */
export function syntheticBodyMesh(
    options: SyntheticBodyOptions & { readonly faceIdentity?: string; readonly eyeColor?: string } = {},
): SyntheticBodyMesh {
    const topology = options.topology ?? 'a';
    const shoulderWidth = options.shoulderWidth ?? 300;
    const chestWidth = options.chestWidth ?? 200;
    const half = shoulderWidth / 2;
    const chest = chestWidth / 2;
    const face = options.faceIdentity === 'third' ? 1 : 0;
    const eyeColor = options.eyeColor ?? (face === 1 ? '#2288cc' : '#666773');
    if (topology === 'a') {
        const positions: Array<[number, number, number]> = [
            [0, 190 + face * 6, 0],
            [20 + face * 4, 210 + face * 4, 10],
            [chest, 150, 0],
            [-chest, 150, 0],
            [chest, 60, 0],
            [-chest, 60, 0],
            [half, 170, 0],
            [-half, 170, 0],
        ];
        return {
            topology: 'fixtures/body-a',
            revision: '1',
            positions,
            triangles: [
                [0, 1, 2],
                [1, 0, 3],
                [2, 3, 4],
                [3, 5, 4],
                [2, 4, 6],
                [3, 7, 5],
            ],
            eyeColor,
        };
    }
    const positions: Array<[number, number, number]> = [
        [0, 190 + face * 7, 0],
        [24 + face * 5, 214 + face * 3, 12],
        [16, 215, -10],
        [chest, 160, 12],
        [chest, 150, 0],
        [-chest, 150, 0],
        [chest, 110, 12],
        [chest, 60, 0],
        [-chest, 60, 0],
        [half, 165, -2],
        [-half, 165, -2],
    ];
    return {
        topology: 'fixtures/body-b',
        revision: '2',
        positions,
        triangles: [
            [0, 1, 2],
            [1, 0, 2],
            [0, 2, 3],
            [3, 2, 4],
            [4, 5, 6],
            [5, 8, 6],
            [6, 7, 8],
            [3, 4, 9],
            [5, 10, 8],
        ],
        eyeColor,
    };
}

export interface SyntheticBodyOptions {
    readonly topology?: 'a' | 'b';
    readonly shoulderWidth?: number;
    readonly chestWidth?: number;
}

/**
 * Builds one body map onto the shared humanoid interface. Topology B uses a
 * different vertex count and slightly different cuff placement, so the same
 * garment source has to derive its own fit for each topology.
 */
export function syntheticBodyMap(options: SyntheticBodyOptions = {}): GarmentBody {
    const topology = options.topology ?? 'a';
    const shoulderWidth = options.shoulderWidth ?? 300;
    const chestWidth = options.chestWidth ?? 200;
    const cuff: [number, number, number] = topology === 'b' ? [165, 62, -2] : [170, 60, 0];
    return {
        topology: topology === 'b' ? 'fixtures/body-b' : 'fixtures/body-a',
        revision: topology === 'b' ? '2' : '1',
        vertexCount: topology === 'b' ? 2400 : 1200,
        regions: [
            { name: 'collar', anchor: [0, 160, 5], radiusMm: 45, ...identity },
            { name: 'shoulder.L', anchor: [shoulderWidth / 2, 150, 0], radiusMm: 35, ...identity },
            { name: 'shoulder.R', anchor: [-shoulderWidth / 2, 150, 0], radiusMm: 35, ...identity },
            { name: 'cuff.L', anchor: cuff, radiusMm: 30, ...identity },
            { name: 'chest', anchor: [0, 125, 12], radiusMm: chestWidth / 2, ...identity },
        ],
        measurements: [
            { name: 'shoulderWidth', value: shoulderWidth },
            { name: 'chestWidth', value: chestWidth },
        ],
    };
}
