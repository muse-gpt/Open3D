import assert from 'node:assert/strict';
import { mkdirSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import {
    build,
    deformSkin,
    poseSkeleton,
    Project,
    sampleClip,
    solveTwoBone,
    type Command,
    type JointDeclaration,
    type JointRotation,
    type RenderCamera,
    type RenderOptions,
    type RenderPass,
    type Vec3,
} from '@wae/open-3d';

const close = (actual: number, expected: number, message: string, tolerance = 1e-3) => {
    assert.ok(Math.abs(actual - expected) <= tolerance, `${message}: ${actual} vs ${expected}`);
};
const distance = (a: Vec3, b: Vec3) => Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]);
const clamp = (value: number, low: number, high: number) => Math.min(high, Math.max(low, value));

/** An eight-corner ring in the XZ plane, ordered like the loft winding. */
function ring(centre: Vec3, halfWidth: number, halfDepth: number): Vec3[] {
    const points: Vec3[] = [];
    for (let index = 0; index < 8; index += 1) {
        const angle = (Math.PI / 4) * index;
        points.push([centre[0] + Math.cos(angle) * halfWidth, centre[1], centre[2] - Math.sin(angle) * halfDepth]);
    }
    return points;
}

// Two stacked bones along +Y: upper 300 mm, lower 250 mm. Both rest bases are
// the identity, so a local offset along +X moves the joint world +X.
const joints: JointDeclaration[] = [
    { name: 'upper', head: [0, 0, 0], tail: [0, 300, 0], up: [0, 0, 1] },
    { name: 'lower', parent: 'upper', head: [0, 300, 0], tail: [0, 550, 0], up: [0, 0, 1], hinge: { axis: [0, 0, 1], low: -120, high: 10 } },
];

// --- D2 hand-computed gates ------------------------------------------------
// 1. Identity rest pose returns every sampled point unchanged.
const samples: Vec3[] = [[0, 150, 20], [0, 300, 0], [0, 425, -25]];
const influences = samples.map((point) => {
    const lower = clamp((point[1] - 260) / 80, 0, 1);
    const links: { joint: string; weight: number }[] = [];
    if (lower > 1e-6) links.push({ joint: 'lower', weight: lower });
    if (1 - lower > 1e-6) links.push({ joint: 'upper', weight: 1 - lower });
    return links;
});
const atRest = deformSkin({ joints, positions: samples, influences });
samples.forEach((point, index) => {
    close(distance(atRest.positions[index]!, point), 0, `rest skin returns point ${index}`, 1e-4);
});
// 2. The lower bone translates 40 mm along +X: a 25 % influence moves 10 mm.
const shifted = deformSkin({
    joints,
    translations: [{ joint: 'lower', offset: [40, 0, 0] }],
    positions: [[0, 300, 0]],
    influences: [[{ joint: 'upper', weight: 0.75 }, { joint: 'lower', weight: 0.25 }]],
});
close(shifted.positions[0]![0], 10, 'a quarter of a 40 mm translation is 10 mm', 1e-4);
close(shifted.positions[0]![1], 300, 'the translation keeps the height', 1e-4);
close(shifted.positions[0]![2], 0, 'the translation stays on X', 1e-4);
// 3. A non-identity mesh parent transform restores the original vertex.
const half = (15 * Math.PI) / 180;
const node = { translation: [300, -50, 20] as Vec3, rotation: [0, Math.sin(half), 0, Math.cos(half)] as const };
const movedParent = deformSkin({
    joints,
    node,
    positions: samples,
    influences: samples.map(() => [{ joint: 'upper', weight: 1 }]),
});
samples.forEach((point, index) => {
    close(distance(movedParent.positions[index]!, point), 0, `non-identity parent restores point ${index}`, 1e-4);
});

// --- Two-bone IK: reach, beyond reach, pole and FK matching ----------------
const head: Vec3 = [0, 0, 0];
const elbow: Vec3 = [0, 300, 0];
const end: Vec3 = [0, 550, 0];
const far = solveTwoBone({ head, joint: elbow, end, target: [0, 650, 0], pole: [60, 0, 0] });
assert.equal(far.reached, false, '650 mm is beyond the 550 mm reach');
close(far.residual, 100, '300 + 250 leaves a 100 mm residual without stretching');
close(distance(head, far.elbow), 300, 'the upper bone keeps its 300 mm length');
close(distance(far.elbow, far.effector), 250, 'the lower bone keeps its 250 mm length');
const reachable = solveTwoBone({ head, joint: elbow, end, target: [0, 480, 30], pole: [60, 0, 0] });
assert.equal(reachable.reached, true, 'a 481 mm target is inside reach');
close(reachable.residual, 0, 'a reachable target has no residual');
close(distance(reachable.effector, [0, 480, 30]), 0, 'the effector lands on the target', 1e-2);
close(distance(head, reachable.elbow), 300, 'the solved upper bone keeps its length');
close(distance(reachable.elbow, reachable.effector), 250, 'the solved lower bone keeps its length');
const mirrored = solveTwoBone({ head, joint: elbow, end, target: [0, 480, 30], pole: [-60, 0, 0] });
assert.ok(reachable.elbow[0] * mirrored.elbow[0] < 0, 'the pole chooses the bend side');
// FK then IK: pose the chain and ask the solver to hit the posed effector.
const fkRotations: JointRotation[] = [
    { joint: 'upper', axis: [0, 0, 1], degrees: 55 },
    { joint: 'lower', axis: [0, 0, 1], degrees: -40 },
];
const fk = poseSkeleton({ joints, rotations: fkRotations });
const effector = fk.joints.find((joint) => joint.name === 'lower')!.tail;
const matched = solveTwoBone({ head, joint: elbow, end, target: effector, pole: [30, 60, 0] });
assert.equal(matched.reached, true, `the FK effector is reachable: ${distance(head, effector)} mm`);
close(distance(matched.effector, effector), 0, 'IK matches the FK effector', 1e-2);
// Hinge limit: a 30 degree turn is clamped to the 10 degree high bound.
const limited = poseSkeleton({ joints, rotations: [{ joint: 'lower', axis: [0, 0, 1], degrees: 30 }] });
assert.deepEqual(limited.clamped, ['lower'], 'the elbow hinge reports the limited joint');
const inside = poseSkeleton({ joints, rotations: [{ joint: 'lower', axis: [0, 0, 1], degrees: -35 }] });
assert.deepEqual(inside.clamped, [], 'a turn inside the hinge range is untouched');

// --- The document: a two-segment mesh with blended weights -----------------
const project = Project.create();
const built = project.edit([
    {
        kind: 'loft',
        name: 'upper-arm',
        sections: [ring([0, 0, 0], 45, 40), ring([0, 150, 0], 48, 43), ring([0, 300, 0], 39, 35)],
        closedProfile: true,
        capEnds: true,
    },
    {
        kind: 'loft',
        name: 'forearm',
        sections: [ring([0, 300, 0], 39, 35), ring([0, 425, 0], 35, 31), ring([0, 550, 0], 28, 25)],
        closedProfile: true,
        capEnds: true,
    },
    { kind: 'place', name: 'upper-arm', definition: 0 },
    { kind: 'place', name: 'forearm', definition: 1 },
    { kind: 'add-material', name: 'brass', color: '#cc9933' },
    { kind: 'skeleton-set', joints: joints.map(({ name, parent, head: h, tail, up, hinge }) => ({ name, parent, head: h, tail, up, hinge })) },
] satisfies Command[]);
let document = built.document;
// Weights derive from height: the elbow ring at y = 300 is half upper and half
// lower on both definitions, so the bend stays continuous across the seam.
const boneIndex = new Map(joints.map((joint, index) => [joint.name, index]));
let elbowBlended = 0;
for (const definition of [0, 1]) {
    const weights = document.vertices(definition).map((vertex) => {
        const lower = clamp((vertex.position[1] - 260) / 80, 0, 1);
        const links: { joint: number; weight: number }[] = [];
        if (lower > 1e-6) links.push({ joint: boneIndex.get('lower')!, weight: lower });
        if (1 - lower > 1e-6) links.push({ joint: boneIndex.get('upper')!, weight: 1 - lower });
        close(links.reduce((sum, link) => sum + link.weight, 0), 1, 'weights sum to one', 1e-5);
        if (links.length === 2) elbowBlended += 1;
        return { vertex: vertex.id, influences: links };
    });
    document = document.edit([{ kind: 'set-weights', definition, weights }]).document;
}
assert.ok(elbowBlended >= 16, `the elbow ring blends two bones: ${elbowBlended} vertices`);
document = document.edit([
    { kind: 'assign-material', definition: 0, by: { kind: 'bounds', min: [-60, -1, -60], max: [60, 301, 60] }, slot: 1 },
    { kind: 'assign-material', definition: 1, by: { kind: 'bounds', min: [-60, 299, -60], max: [60, 551, 60] }, slot: 1 },
]).document;

// A bend clip: the stored clip, the pose entry and the explicit rotation list
// all reach the same pose and picture.
const bendClip = {
    name: 'bend',
    length: 12,
    loopMode: 'once' as const,
    tracks: [
        { joint: 'upper', keys: [{ at: 0, axis: [0, 0, 1] as Vec3, degrees: 0 }, { at: 12, axis: [0, 0, 1] as Vec3, degrees: 55 }] },
        { joint: 'lower', keys: [{ at: 0, axis: [0, 0, 1] as Vec3, degrees: 0 }, { at: 12, axis: [0, 0, 1] as Vec3, degrees: -40 }] },
    ],
};
document = document.edit([{ kind: 'clip-add', clip: bendClip }]).document;
const saved = document.text;
const out = resolve(process.argv[2] ?? 'out');
mkdirSync(out, { recursive: true });
writeFileSync(resolve(out, 'elbow.json'), saved);
project.close();
const reopened = Project.open(saved);
const view = reopened.current();
assert.equal(view.summary().counts.joints, 2, 'the reopened document holds both joints');
assert.equal(view.summary().counts.clips, 1, 'the reopened document holds the bend clip');

const rotationsAt6 = sampleClip({ joints, clip: bendClip, frame: 6 }).rotations;
const evaluation = view.evaluate({ clip: { name: 'bend', frame: 6 }, fps: 24 });
assert.equal(evaluation.joints.length, 2);
const posedByClip = view.evaluate({ pose: { joints, rotations: rotationsAt6 } });
for (let index = 0; index < evaluation.joints.length; index += 1) {
    for (let axis = 0; axis < 3; axis += 1) {
        close(evaluation.joints[index]!.tail[axis], posedByClip.joints[index]!.tail[axis], `joint ${index} tail axis ${axis} agrees`, 1e-4);
    }
}
const forearmClip = evaluation.objects.find((object) => object.name === 'forearm')!;
const forearmPose = posedByClip.objects.find((object) => object.name === 'forearm')!;
for (let index = 0; index < forearmClip.vertices!.length; index += 1) {
    for (let axis = 0; axis < 3; axis += 1) {
        close(forearmClip.vertices![index]!.position[axis], forearmPose.vertices![index]!.position[axis], 'sampled vertices agree', 1e-4);
    }
}
// The elbow ring shares both bones before and after the bend.
const upperRest = view.evaluate().objects.find((object) => object.name === 'upper-arm')!.vertices!;
const upperBent = evaluation.objects.find((object) => object.name === 'upper-arm')!.vertices!;
const elbowRing = upperRest.filter((vertex) => Math.abs(vertex.position[1] - 300) < 1e-3);
assert.equal(elbowRing.length, 8, 'the elbow ring has eight corners');
for (const vertex of elbowRing) {
    const moved = upperBent.find((entry) => entry.id === vertex.id)!.position;
    assert.ok(distance(moved, vertex.position) > 1, `the elbow ring follows the bend: ${vertex.id}`);
    assert.ok(distance(moved, vertex.position) < 400, `the elbow ring stays near the joint: ${vertex.id}`);
}
// Seam continuity: the upper arm ends with a ring at y = 300 and the forearm
// starts with the same ring. Pair every upper elbow-ring corner with its nearest
// forearm rest corner, then measure how far the pair separates under the bend.
const forearmRest = view.evaluate().objects.find((object) => object.name === 'forearm')!.vertices!;
const forearmBent = evaluation.objects.find((object) => object.name === 'forearm')!.vertices!;
const pairToForearm = elbowRing.map((vertex) => {
    let best = forearmRest[0]!;
    for (const candidate of forearmRest) {
        if (distance(vertex.position, candidate.position) < distance(vertex.position, best.position)) best = candidate;
    }
    return { upper: vertex.id, forearm: best.id, restGap: distance(vertex.position, best.position) };
});
const seamGapRest = Math.max(...pairToForearm.map((pair) => pair.restGap));
assert.ok(seamGapRest < 1e-3, `the two rings start on the same seam: ${seamGapRest}`);
const seamGapBent = Math.max(...pairToForearm.map((pair) => {
    const upper = upperBent.find((entry) => entry.id === pair.upper)!.position;
    const lower = forearmBent.find((entry) => entry.id === pair.forearm)!.position;
    return distance(upper, lower);
}));
assert.ok(seamGapBent < 5, `the seam stays closed through the bend: ${seamGapBent} mm`);
// Girth: edge lengths of the elbow ring before and after the bend show whether
// the joint collapses or balloons instead of keeping its volume.
const ringLengths = (vertices: readonly { id: number; position: Vec3 }[]) => {
    const ordered = elbowRing.map((vertex) => vertices.find((entry) => entry.id === vertex.id)!.position);
    return ordered.map((point, index) => distance(point, ordered[(index + 1) % ordered.length]!));
};
const restGirth = ringLengths(upperRest);
const bentGirth = ringLengths(upperBent);
const girthRatios = restGirth.map((length, index) => bentGirth[index]! / length);
const girthMin = Math.min(...girthRatios);
const girthMax = Math.max(...girthRatios);
assert.ok(girthMin > 0.75 && girthMax < 1.35, `the elbow ring keeps its girth: ${girthMin}..${girthMax}`);

// Pictures and exports from the reopened revision.
const camera: RenderCamera = { eye: [700, 300, 900], target: [0, 280, 0], projection: { kind: 'orthographic', verticalSize: 760 } };
interface RenderRecord {
    readonly file: string;
    readonly branch: 'rest' | 'bent';
    readonly revision: number;
    readonly pass: RenderPass;
    readonly width: number;
    readonly height: number;
    readonly camera: RenderCamera;
    readonly action: string | null;
    readonly frame: number | null;
    readonly options: { readonly passes: readonly RenderPass[]; readonly clip?: { readonly name: string; readonly frame: number } };
}
const renderLog: RenderRecord[] = [];
const shot = (name: string, branch: 'rest' | 'bent', options: RenderOptions): Uint8Array => {
    const image = view.render(options);
    const pass = options.passes?.[0] ?? 'clay';
    const bytes = image.png(pass);
    writeFileSync(resolve(out, `${name}.png`), bytes);
    renderLog.push({
        file: `${name}.png`,
        branch,
        revision: image.revision,
        pass,
        width: image.width,
        height: image.height,
        camera: options.camera,
        action: options.clip?.name ?? null,
        frame: options.clip?.frame ?? null,
        options: { passes: options.passes ?? ['clay'], ...(options.clip ? { clip: options.clip } : {}) },
    });
    return bytes;
};
const restOptions: RenderOptions = { camera, width: 640, height: 640, passes: ['clay'] };
const bentClayOptions: RenderOptions = { camera, width: 640, height: 640, passes: ['clay'], clip: { name: 'bend', frame: 12 } };
const bentWireOptions: RenderOptions = { camera, width: 640, height: 640, passes: ['wire'], clip: { name: 'bend', frame: 12 } };
const restMaterialOptions: RenderOptions = { camera, width: 640, height: 640, passes: ['material'] };
const images: Record<string, Uint8Array> = {
    'elbow-rest-clay': shot('elbow-rest-clay', 'rest', restOptions),
    'elbow-bent-clay': shot('elbow-bent-clay', 'bent', bentClayOptions),
    'elbow-bent-wire': shot('elbow-bent-wire', 'bent', bentWireOptions),
    'elbow-rest-material': shot('elbow-rest-material', 'rest', restMaterialOptions),
};
assert.notDeepEqual(images['elbow-bent-clay'], images['elbow-rest-clay'], 'the bend reaches the picture');
const glb = view.exportGlb({ generator: 'open3d-elbow', clips: ['bend'] });
writeFileSync(resolve(out, 'elbow.glb'), glb);
writeFileSync(resolve(out, 'elbow.obj'), view.exportObj({ name: 'elbow' }));
const report = {
    example: '02-elbow',
    native: build(),
    revisions: { saved: document.revision, reopened: view.revision },
    measurements: {
        residual: far.residual,
        difference: shifted.positions[0],
        elbowRing: elbowRing.length,
        elbowBlended,
        seamGapRest,
        seamGapBent,
        girthMin,
        girthMax,
        fkIkResidual: distance(matched.effector, effector),
    },
    renders: renderLog,
    files: ['elbow.json', 'elbow.glb', 'elbow.obj'],
};
writeFileSync(resolve(out, 'report.json'), JSON.stringify(report, null, 2));
assert.equal(renderLog.length, 4, 'four pictures are recorded with their revision and camera');
reopened.close();
console.log(
    JSON.stringify(
        {
            native: build(),
            residual: far.residual,
            difference: shifted.positions[0],
            elbowRing: elbowRing.length,
            seamGapBent,
            girth: [girthMin, girthMax],
            glbBytes: glb.length,
            report: 'report.json',
            outputs: Object.keys(images).concat(['elbow.glb', 'elbow.obj', 'elbow.json']),
        },
        null,
        2,
    ),
);
