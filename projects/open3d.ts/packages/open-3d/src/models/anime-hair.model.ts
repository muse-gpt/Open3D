import type { Command, ProfileRow, Vec3 as V3 } from '../document.js';
import { defineModel, param, type ModelContext, type ModelPort } from '../model.js';

interface StrandSpec {
    readonly p0: V3;
    readonly p1: V3;
    readonly p2: V3;
    readonly p3: V3;
    readonly steps: number;
    readonly width: number;
    readonly thickness: number;
    readonly taperStart?: number;
    readonly taperEnd?: number;
    readonly up?: V3;
}

interface ProfileGridSpec {
    readonly profile: readonly ProfileRow[];
    readonly rows?: number;
    readonly angles: readonly number[];
    readonly closedU?: boolean;
    readonly caps?: boolean;
    readonly capOffset?: number;
    readonly orient?: boolean;
}

type HairStyle = 'long' | 'bob';

/**
 * Shared hair builder for the anime head module. Both styles emit the same part
 * names and tessellation counts so a part swap can carry skin weights, face
 * materials, morph state and clips by name without rebuilding the body.
 */
function buildHair(m: ModelContext, hairLength: number, style: HairStyle): ModelPorts {
    const bob = style === 'bob';
    const capProfile: ProfileRow[] = [
        { y: 60, rx: 92, rz: 97, zc: -6 },
        { y: 82, rx: 88, rz: 92, zc: -6 },
        { y: 100, rx: 68, rz: 72, zc: -6 },
        { y: 114, rx: 38, rz: 40, zc: -6 },
        { y: 122, rx: 10, rz: 11, zc: -6 },
    ];
    const capGrid: ProfileGridSpec = {
        profile: capProfile,
        angles: Array.from({ length: 40 }, (_, index) => (Math.PI * 2 * index) / 40),
        closedU: true,
        caps: false,
        orient: false,
    };

    const curtainProfile: ProfileRow[] = bob
        ? [
            { y: -58, rx: 100, rz: 86, zc: -12 },
            { y: -40, rx: 106, rz: 94, zc: -11 },
            { y: -20, rx: 108, rz: 100, zc: -10 },
            { y: 2, rx: 108, rz: 104, zc: -10 },
            { y: 22, rx: 106, rz: 108, zc: -9 },
            { y: 42, rx: 103, rz: 106, zc: -8 },
            { y: 62, rx: 99, rz: 104, zc: -8 },
        ]
        : [
            { y: -168, rx: 96, rz: 80, zc: -16 },
            { y: -138, rx: 104, rz: 90, zc: -14 },
            { y: -100, rx: 108, rz: 98, zc: -12 },
            { y: -62, rx: 108, rz: 104, zc: -10 },
            { y: -20, rx: 105, rz: 110, zc: -9 },
            { y: 24, rx: 104, rz: 110, zc: -9 },
            { y: 62, rx: 99, rz: 104, zc: -8 },
        ];
    // Back curtain angles measured from -Z toward +X; adding pi shares the
    // front ellipse formula.
    const curtainAngles = Array.from({ length: 23 }, (_, index) => Math.PI + (-1.9 + (3.8 * index) / 22));
    const curtainGrid: ProfileGridSpec = {
        profile: curtainProfile,
        angles: curtainAngles,
        closedU: false,
        caps: false,
        orient: false,
    };

    const fringe: StrandSpec[] = [];
    const bangCount = 11;
    for (let index = 0; index < bangCount; index += 1) {
        const t = index / (bangCount - 1);
        const bias = t - 0.5;
        const xRoot = bias * 112;
        const sweep = bob ? 16 * (1 - Math.abs(bias) * 1.4) : 0;
        const xTip = bias * (bob ? 112 : 124) + sweep + (index % 2 === 0 ? -3 : 4);
        const drop = bob
            ? 32 + 6 * Math.pow(Math.abs(bias) * 2, 1.7) + (Math.abs(bias) < 0.12 ? 2 : 0)
            : 46 + 11 * Math.pow(Math.abs(bias) * 2, 1.7) + (Math.abs(bias) < 0.12 ? 2 : 0);
        fringe.push({
            p0: [xRoot * 0.9, 96, 62 + 16 * (1 - Math.abs(bias) * 2)],
            p1: [xRoot * 1.02 + (bob ? 4 : 0), 84, 89 + 6 * (1 - Math.abs(bias) * 2)],
            p2: [xTip * 0.99, 66, 99 + 2 * Math.cos(t * Math.PI)],
            p3: [xTip, drop, 102 + 2 * Math.sin(index * 1.7)],
            steps: 11,
            width: (bob ? 17.5 : 15.5) + 3.5 * (1 - Math.abs(bias) * 2),
            thickness: bob ? 9.5 : 8.5,
            taperStart: 0.94,
            taperEnd: 0.1,
            up: [0, 0, 1],
        });
    }
    const sideLocks: StrandSpec[] = [];
    for (const side of [1, -1] as const) {
        const longEnd = -172 * hairLength;
        sideLocks.push(
            bob
                ? {
                    p0: [side * 94, 68, 26],
                    p1: [side * 104, 30, 58],
                    p2: [side * 102, -10, 70],
                    p3: [side * 94, -78 * hairLength, 44],
                    steps: 15,
                    width: 29.0,
                    thickness: 18.0,
                    taperStart: 0.95,
                    taperEnd: 0.34,
                    up: [0, 0, 1],
                }
                : {
                    p0: [side * 94, 68, 26],
                    p1: [side * 104, 26, 56],
                    p2: [side * 101, -58, 64],
                    p3: [side * 88, longEnd, 34],
                    steps: 15,
                    width: 27.0,
                    thickness: 17.0,
                    taperStart: 0.95,
                    taperEnd: 0.3,
                    up: [0, 0, 1],
                },
            bob
                ? {
                    p0: [side * 88, 52, 6],
                    p1: [side * 109, 10, 20],
                    p2: [side * 114, -24, 22],
                    p3: [side * 102, -68 * hairLength, 8],
                    steps: 13,
                    width: 24.0,
                    thickness: 16.0,
                    taperStart: 0.92,
                    taperEnd: 0.3,
                    up: [0, 0, 1],
                }
                : {
                    p0: [side * 88, 52, 6],
                    p1: [side * 108, -6, 18],
                    p2: [side * 113, -82, 20],
                    p3: [side * 100, longEnd - 24 * hairLength, 8],
                    steps: 13,
                    width: 22.0,
                    thickness: 15.0,
                    taperStart: 0.92,
                    taperEnd: 0.26,
                    up: [0, 0, 1],
                },
        );
    }
    const backLocks: StrandSpec[] = [];
    const backLockCount = 6;
    for (let index = 0; index < backLockCount; index += 1) {
        const t = index / (backLockCount - 1);
        const bias = t - 0.5;
        const xRoot = bias * 108;
        const xWave = bias * (bob ? 128 : 150);
        const tipY = bob
            ? (-62 - 20 * Math.sin(t * Math.PI)) * hairLength
            : (-146 - 44 * Math.sin(t * Math.PI)) * hairLength;
        backLocks.push({
            p0: [xRoot, 68, -96 - 10 * Math.cos(t * Math.PI)],
            p1: [xWave * 1.02, bob ? 12 : -6, -112 - 8 * Math.sin(t * Math.PI)],
            p2: [xWave * 1.14, (bob ? -30 : -92) * hairLength, -106],
            p3: [xWave * 1.18, tipY, -94 - 8 * Math.cos(t * Math.PI)],
            steps: 13,
            width: 26 + 6 * Math.sin(t * Math.PI),
            thickness: 17,
            taperStart: 0.95,
            taperEnd: 0.16,
            up: [0, 0, 1],
        });
    }

    const commands: Command[] = [];
    let nextDefinition = 0;
    const addDefinition = (name: string, command: Command): number => {
        const id = nextDefinition++;
        commands.push(command);
        commands.push({ kind: 'place', name, definition: id });
        return id;
    };
    const addProfileGrid = (name: string, spec: ProfileGridSpec): number =>
        addDefinition(name, { kind: 'add-profile-grid', name, ...spec });
    const addStrand = (name: string, spec: StrandSpec): number => addDefinition(name, { kind: 'add-strand', name, ...spec });
    addProfileGrid('cap', capGrid);
    addProfileGrid('curtain', curtainGrid);
    fringe.forEach((spec, index) => addStrand(`bang.${index}`, spec));
    sideLocks.forEach((spec, index) => addStrand(`side.${index}`, spec));
    backLocks.forEach((spec, index) => addStrand(`back.${index}`, spec));
    m.edit(commands);
    return { top: { point: [0, 126, -6] } };
}

type ModelPorts = Readonly<Record<string, ModelPort>>;

/** Long layered hair matching the default anime head silhouette. */
export const AnimeHairLong = defineModel({
    key: 'hair/anime-long',
    slot: 'anime-hair',
    revision: '1',
    params: {
        hairLength: param.scalar({ default: 1, min: 0.45, max: 1.6 }),
    },
    build(m, values) {
        return { ports: buildHair(m, values.hairLength, 'long') };
    },
});

/** Short swept bob sharing the same part names and counts as the long style. */
export const AnimeHairBob = defineModel({
    key: 'hair/anime-bob',
    slot: 'anime-hair',
    revision: '1',
    params: {
        hairLength: param.scalar({ default: 0.7, min: 0.45, max: 1.6, note: 'bob length multiplier for the side and back locks' }),
    },
    build(m, values) {
        return { ports: buildHair(m, values.hairLength, 'bob') };
    },
});
