/**
 * Engineering fixtures for shared clothing: one humanoid family interface,
 * two different body topologies mapped onto it, and one frozen coat pattern.
 * Production bodies and garments keep their own assets.
 */
import type { GarmentBody, GarmentFamily, GarmentPattern } from './garment.js';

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
        { name: 'cuff.L', region: 'cuff.L', offsetMm: [0, 0, 0] as [number, number, number] },
    ],
    fitRegions: [{ region: 'chest', easeMm: 4, thicknessMm: 2, order: 1 }],
    occupies: ['torso.outer'],
});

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
