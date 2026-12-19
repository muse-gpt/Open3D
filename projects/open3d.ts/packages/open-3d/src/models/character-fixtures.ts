/**
 * Engineering fixtures for the character system: two humanoid topologies that
 * share the same semantic capability interface, a non-human body that declares
 * only its own capability, and reusable parts attached through that interface.
 * They are deliberately simple shapes; production art stays in its own assets.
 */
import { defineModel, param, type ModelPort } from '../model.js';

function shoulderPorts(shoulderWidth: number): Record<string, ModelPort> {
    return {
        'shoulder.L': { point: [shoulderWidth / 2, 120, 0], capability: 'arm.sleeve', version: 1 },
        'shoulder.R': { point: [-shoulderWidth / 2, 120, 0], capability: 'arm.sleeve', version: 1 },
        back: { point: [0, 100, -24], capability: 'back.mount', version: 1 },
    };
}

/** Humanoid topology A: box torso and head. */
export const SyntheticBodyA = defineModel({
    key: 'fixtures/humanoid-a',
    params: {
        shoulderWidth: param.length({ default: 300, min: 240, max: 400 }),
        chestWidth: param.length({ default: 200, min: 150, max: 260 }),
    },
    build(m, values) {
        m.edit([
            { kind: 'add-boxy', name: 'torso', size: [values.chestWidth, 160, 60] },
            { kind: 'place', name: 'torso', definition: 0, transform: { translation: [0, 80, 0] } },
            { kind: 'add-boxy', name: 'head', size: [60, 60, 60] },
            { kind: 'place', name: 'head', definition: 1, transform: { translation: [0, 190, 0] } },
        ]);
        return { ports: shoulderPorts(values.shoulderWidth) };
    },
});

/** Humanoid topology B: profile-grid torso and ellipsoid head, same interface. */
export const SyntheticBodyB = defineModel({
    key: 'fixtures/humanoid-b',
    params: {
        shoulderWidth: param.length({ default: 300, min: 240, max: 400 }),
        chestWidth: param.length({ default: 200, min: 150, max: 260 }),
    },
    build(m, values) {
        const rx = values.chestWidth / 2;
        m.edit([
            {
                kind: 'add-profile-grid',
                name: 'torso',
                profile: [
                    { y: -80, rx: rx * 0.85, rz: 28, zc: 0 },
                    { y: 0, rx: rx, rz: 34, zc: 0 },
                    { y: 80, rx: rx * 0.92, rz: 30, zc: 0 },
                ],
                rows: 9,
                angles: Array.from({ length: 16 }, (_, index) => (Math.PI * 2 * index) / 16),
                closedU: true,
                caps: true,
                orient: true,
            },
            { kind: 'place', name: 'torso', definition: 0 },
            { kind: 'add-ellipsoid', name: 'head', center: [0, 190, 0], radii: [32, 32, 32], rows: 10, columns: 16 },
            { kind: 'place', name: 'head', definition: 1 },
        ]);
        return { ports: shoulderPorts(values.shoulderWidth) };
    },
});

/** Non-human four-legged fixture declaring only a back armor capability. */
export const SyntheticFourLeg = defineModel({
    key: 'fixtures/four-leg',
    params: { torsoLength: param.length({ default: 220, min: 160, max: 320 }) },
    build(m, values) {
        m.edit([
            { kind: 'add-boxy', name: 'body', size: [values.torsoLength, 80, 120] },
            { kind: 'place', name: 'body', definition: 0 },
            { kind: 'add-boxy', name: 'leg.front.L', size: [30, 80, 30] },
            { kind: 'place', name: 'leg.front.L', definition: 1, transform: { translation: [80, -80, 40] } },
            { kind: 'add-boxy', name: 'leg.front.R', size: [30, 80, 30] },
            { kind: 'place', name: 'leg.front.R', definition: 1, transform: { translation: [80, -80, -40] } },
            { kind: 'add-boxy', name: 'leg.back.L', size: [30, 80, 30] },
            { kind: 'place', name: 'leg.back.L', definition: 1, transform: { translation: [-80, -80, 40] } },
            { kind: 'add-boxy', name: 'leg.back.R', size: [30, 80, 30] },
            { kind: 'place', name: 'leg.back.R', definition: 1, transform: { translation: [-80, -80, -40] } },
        ]);
        return { ports: { back: { point: [values.torsoLength / 2 - 110, 40, 0], capability: 'back.armor', version: 1 } } };
    },
});

/** Reusable sleeve part with a rigid local geometry. */
export const SyntheticSleeve = defineModel({
    key: 'fixtures/sleeve',
    params: { length: param.length({ default: 80, min: 40, max: 160 }) },
    build(m, values) {
        m.edit([
            { kind: 'add-boxy', name: 'sleeve', size: [50, values.length, 50] },
            { kind: 'place', name: 'sleeve', definition: 0 },
        ]);
    },
});

/** Reusable back armor part for the non-human capability. */
export const SyntheticBackArmor = defineModel({
    key: 'fixtures/back-armor',
    build(m) {
        m.edit([
            { kind: 'add-boxy', name: 'armor', size: [120, 30, 80] },
            { kind: 'place', name: 'armor', definition: 0 },
        ]);
    },
});
