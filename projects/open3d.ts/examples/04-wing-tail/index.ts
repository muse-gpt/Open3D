import assert from 'node:assert/strict';
import { mkdirSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import {
    build,
    poseSkeleton,
    Project,
    type Command,
    type DocumentSummary,
    type JointDeclaration,
    type Quaternion,
    type RenderCamera,
    type RenderPass,
    type Vec3,
} from '@wae/open-3d';

type Trs = { readonly translation: Vec3; readonly rotation?: Quaternion; readonly pivot?: Vec3 };
type Part = { readonly name: string; readonly transform: Trs; readonly command: Command; readonly definition: number };

const add = (a: Vec3, b: Vec3): Vec3 => [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
const sub = (a: Vec3, b: Vec3): Vec3 => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
const mix = (a: Vec3, b: Vec3, t: number): Vec3 => [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t];
const dot = (a: Vec3, b: Vec3): number => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
const length = (a: Vec3): number => Math.hypot(a[0], a[1], a[2]);
const distance = (a: Vec3, b: Vec3) => length(sub(a, b));

function rotateByQuat(v: Vec3, q: Quaternion): Vec3 {
    const [x, y, z, w] = q;
    const len = Math.hypot(x, y, z, w) || 1;
    const [qx, qy, qz, qw] = [x / len, y / len, z / len, w / len];
    const cross = (a: Vec3, b: Vec3): Vec3 => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    const qv: Vec3 = [qx, qy, qz];
    const t = cross(qv, v).map((value) => value * 2) as unknown as Vec3;
    const c = cross(qv, t);
    return [v[0] + qw * t[0] + c[0], v[1] + qw * t[1] + c[1], v[2] + qw * t[2] + c[2]];
}
/** Turns local +Y onto `b - a`. */
function alongY(a: Vec3, b: Vec3): { length: number; rotation: Quaternion } {
    const [dx, dy, dz] = sub(b, a);
    const span = Math.hypot(dx, dy, dz);
    const radial = Math.hypot(dx, dz);
    if (radial < 1e-8) return { length: span, rotation: dy < 0 ? [1, 0, 0, 0] : [0, 0, 0, 1] };
    const half = Math.atan2(radial, dy) / 2;
    const factor = Math.sin(half) / radial;
    return { length: span, rotation: [dz * factor, 0, -dx * factor, Math.cos(half)] };
}
function toWorld(transform: Trs, local: Vec3): Vec3 {
    const pivot = transform.pivot ?? [0, 0, 0];
    const turned = rotateByQuat(sub(local, pivot), transform.rotation ?? [0, 0, 0, 1]);
    return add(add(turned, pivot), transform.translation);
}
function ring(centre: Vec3, halfWidth: number, halfDepth: number): Vec3[] {
    const points: Vec3[] = [];
    for (let index = 0; index < 8; index += 1) {
        const angle = (Math.PI / 4) * index;
        points.push([centre[0] + Math.cos(angle) * halfWidth, centre[1], centre[2] - Math.sin(angle) * halfDepth]);
    }
    return points;
}

// --- Model: back, two wings with membranes and fingers, an eight-link tail ---
const rootHead: Vec3 = [0, 0, 0];
const rootTail: Vec3 = [0, 100, 0];
const spineTail: Vec3 = [0, 200, 0];
const wing = (side: 1 | -1) => {
    const root: Vec3 = [side * 50, 160, -15];
    const fold: Vec3 = [side * 150, 135, -55];
    const wrist: Vec3 = [side * 235, 155, -95];
    const tip: Vec3 = [side * 330, 175, -140];
    return { root, fold, wrist, tip };
};
const wings = { L: wing(1), R: wing(-1) } as const;
const tailPoints: Vec3[] = [[0, 20, -15]];
for (let index = 1; index <= 8; index += 1) {
    const t = index / 8;
    tailPoints.push([Math.sin((t * Math.PI * 0.6)) * 30, 20 - t * 20, -15 - t * 260]);
}

const parts: Part[] = [];
let nextDefinition = 0;
const push = (name: string, command: Command, transform: Trs = { translation: [0, 0, 0] }) => {
    parts.push({ name, command, transform, definition: nextDefinition });
    nextDefinition += 1;
};
const tube = (name: string, from: Vec3, to: Vec3, radius: number) => {
    const { length: span, rotation } = alongY(from, to);
    push(name, {
        kind: 'loft',
        name,
        sections: [
            ring([0, 0, 0], radius, radius * 0.86),
            ring([0, span / 2, 0], radius * 1.05, radius * 0.9),
            ring([0, span, 0], radius * 0.72, radius * 0.62),
        ],
        closedProfile: true,
        capEnds: true,
    }, { translation: from, rotation });
};

push('back', {
    kind: 'loft',
    name: 'back',
    sections: [ring([0, 0, 0], 34, 24), ring([0, 100, 0], 44, 28), ring([0, 200, 0], 38, 24)],
    closedProfile: true,
    capEnds: true,
});
for (const side of ['L', 'R'] as const) {
    const chain = wings[side];
    tube(`wing.upper.${side}`, chain.root, chain.fold, 15);
    tube(`wing.fore.${side}`, chain.fold, chain.wrist, 11);
    tube(`wing.ray.${side}`, chain.wrist, chain.tip, 6);
    const backs = [
        add(chain.root, [0, -55, -45]),
        add(chain.fold, [0, -65, -60]),
        add(chain.wrist, [0, -50, -55]),
        add(chain.tip, [0, -38, -45]),
    ];
    const sections = [chain.root, chain.fold, chain.wrist, chain.tip].map((lead, row) => {
        const back = backs[row]!;
        return [lead, add(mix(lead, back, 0.5), [0, -12, 0]), back];
    });
    push(`wing.membrane.${side}`, { kind: 'loft', name: `wing.membrane.${side}`, sections, closedProfile: false, capEnds: false });
}
for (let index = 1; index <= 8; index += 1) {
    tube(`tail.link${index}`, tailPoints[index - 1]!, tailPoints[index]!, 16 - index);
}

// --- Skeleton: root, spine, three wing bones per side and eight tail bones --
const joints: JointDeclaration[] = [
    { name: 'root', head: rootHead, tail: rootTail, up: [0, 0, 1] },
    { name: 'spine', parent: 'root', head: rootTail, tail: spineTail, up: [0, 0, 1] },
];
for (const side of ['L', 'R'] as const) {
    const chain = wings[side];
    joints.push(
        { name: `wing-upper.${side}`, parent: 'spine', head: chain.root, tail: chain.fold, up: [0, 0, 1] },
        { name: `wing-fore.${side}`, parent: `wing-upper.${side}`, head: chain.fold, tail: chain.wrist, up: [0, 0, 1] },
        { name: `wing-hand.${side}`, parent: `wing-fore.${side}`, head: chain.wrist, tail: chain.tip, up: [0, 0, 1] },
    );
}
for (let index = 1; index <= 8; index += 1) {
    joints.push({
        name: `tail-${index}`,
        parent: index === 1 ? 'root' : `tail-${index - 1}`,
        head: tailPoints[index - 1]!,
        tail: tailPoints[index]!,
        up: [0, 1, 0],
    });
}
const boneIndex = new Map(joints.map((joint, index) => [joint.name, index]));

// --- Weights: hat weights along each chain, rigid spine for the back? blend two torso bones ---
type Chain = { bones: string[]; points: Vec3[] };
const chains = new Map<string, Chain>();
const torso: Chain = { bones: ['root', 'spine'], points: [rootHead, rootTail, spineTail] };
chains.set('back', torso);
for (const side of ['L', 'R'] as const) {
    const chain = wings[side];
    const wingChain: Chain = {
        bones: [`wing-upper.${side}`, `wing-fore.${side}`, `wing-hand.${side}`],
        points: [chain.root, chain.fold, chain.wrist, chain.tip],
    };
    for (const part of ['wing.upper', 'wing.fore', 'wing.ray', 'wing.membrane']) chains.set(`${part}.${side}`, wingChain);
}
const tailChain: Chain = { bones: ['root', ...[1, 2, 3, 4, 5, 6, 7, 8].map((index) => `tail-${index}`)], points: [rootHead, ...tailPoints] };
for (let index = 1; index <= 8; index += 1) chains.set(`tail.link${index}`, tailChain);
const projectOnChain = (point: Vec3, points: readonly Vec3[]): number => {
    let best = { gap: Number.POSITIVE_INFINITY, s: 0 };
    for (let index = 0; index + 1 < points.length; index += 1) {
        const from = points[index]!;
        const span = sub(points[index + 1]!, from);
        const spanSq = dot(span, span);
        const u = spanSq <= 1e-12 ? 0 : Math.min(1, Math.max(0, dot(sub(point, from), span) / spanSq));
        const gap = distance(point, add(from, [span[0] * u, span[1] * u, span[2] * u]));
        if (gap < best.gap) best = { gap, s: index + u };
    }
    return best.s;
};
const chainWeights = (s: number, bones: readonly string[]): { bone: string; weight: number }[] => {
    const count = bones.length;
    if (s <= 0.5) return [{ bone: bones[0]!, weight: 1 }];
    if (s >= count - 0.5) return [{ bone: bones[count - 1]!, weight: 1 }];
    const lower = Math.floor(s - 0.5);
    const fraction = s - 0.5 - lower;
    const raw = [{ bone: bones[lower]!, weight: 1 - fraction }];
    if (fraction > 1e-6) raw.push({ bone: bones[lower + 1]!, weight: fraction });
    return raw.filter((entry) => entry.weight > 1e-5);
};

const project = Project.create();
const created = project.edit(parts.map((part) => part.command));
const definitionIds = created.changed.definitions.map((change) => change.id);
let document = created.document;
document = document.edit(parts.map((part, index): Command => ({
    kind: 'place', name: part.name, definition: definitionIds[index]!, transform: part.transform,
}))).document;
document = document.edit([
    { kind: 'add-material', name: 'membrane', color: '#b79ad6' },
    { kind: 'add-material', name: 'scale', color: '#6f8f7a' },
    { kind: 'skeleton-set', joints },
]).document;
// Apply materials by definition bounds: membranes and wings one slot, the tail another.
const materialCommands: Command[] = [];
for (const part of parts) {
    const definition = definitionIds[part.definition]!;
    const slot = part.name.startsWith('tail.') ? 2 : part.name.startsWith('wing.') ? 1 : 0;
    if (slot !== 0) {
        materialCommands.push({ kind: 'assign-material', definition, by: { kind: 'bounds', min: [-500, -500, -500], max: [500, 500, 500] }, slot });
    }
}
document = document.edit(materialCommands).document;
let multiBone = 0;
for (const part of parts) {
    const definition = definitionIds[part.definition]!;
    const chain = chains.get(part.name)!;
    const weights = document.vertices(definition).map((vertex) => {
        const s = projectOnChain(toWorld(part.transform, vertex.position), chain.points);
        const raw = chainWeights(s, chain.bones);
        const influences = raw.map((entry) => ({ joint: boneIndex.get(entry.bone)!, weight: entry.weight }));
        assert.ok(influences.every((entry) => entry.joint !== undefined), `${part.name} names declared bones`);
        assert.ok(Math.abs(influences.reduce((sum, entry) => sum + entry.weight, 0) - 1) < 1e-5, `${part.name} sums to one`);
        if (influences.length >= 2) multiBone += 1;
        return { vertex: vertex.id, influences };
    });
    document = document.edit([{ kind: 'set-weights', definition, weights }]).document;
}
assert.ok(multiBone > 40, `wings, membranes, torso and tail blend across joints: ${multiBone}`);

// --- Poses: spread, folded wing, asymmetric wing and reverse tail swing ---
const rotations = {
    foldLeft: [
        { joint: 'wing-fore.L', axis: [0, 1, 0] as Vec3, degrees: -45 },
        { joint: 'wing-hand.L', axis: [0, 1, 0] as Vec3, degrees: -30 },
    ],
    asymmetric: [{ joint: 'wing-upper.R', axis: [0, 0, 1] as Vec3, degrees: 25 }],
    tailSwing: Array.from({ length: 8 }, (_, index) => ({ joint: `tail-${index + 1}`, axis: [0, 0, 1] as Vec3, degrees: index % 2 === 0 ? 14 : -18 })),
    tailReverse: Array.from({ length: 8 }, (_, index) => ({ joint: `tail-${index + 1}`, axis: [0, 0, 1] as Vec3, degrees: index % 2 === 0 ? -14 : 18 })),
    chestTurn: [{ joint: 'spine', axis: [0, 1, 0] as Vec3, degrees: 20 }],
};
const rest = document.evaluate();
const objectOf = (evaluation: typeof rest, name: string) => evaluation.objects.find((object) => object.name === name)!;
const unchanged = (evaluation: typeof rest, names: readonly string[], message: string) => {
    for (const name of names) {
        assert.deepEqual(objectOf(evaluation, name).vertices, objectOf(rest, name).vertices, `${message}: ${name}`);
    }
};
const moved = (evaluation: typeof rest, name: string): number => {
    const before = objectOf(rest, name).vertices!;
    const after = objectOf(evaluation, name).vertices!;
    return Math.max(...before.map((vertex, index) => distance(vertex.position, after[index]!.position)));
};

const folded = document.evaluate({ pose: { joints, rotations: rotations.foldLeft } });
unchanged(folded, ['back', 'wing.upper.R', 'wing.membrane.R', 'tail.link1', 'tail.link8'], 'folding the left wing leaves the rest alone');
assert.ok(moved(folded, 'wing.membrane.L') > 20, `the left membrane folds: ${moved(folded, 'wing.membrane.L')}`);
const asymmetric = document.evaluate({ pose: { joints, rotations: rotations.asymmetric } });
unchanged(asymmetric, ['wing.membrane.L', 'wing.upper.L', 'back', 'tail.link1'], 'moving the right wing leaves the left alone');
assert.ok(moved(asymmetric, 'wing.membrane.R') > 20, 'the right membrane moves');
const swung = document.evaluate({ pose: { joints, rotations: rotations.tailSwing } });
unchanged(swung, ['back', 'wing.membrane.L', 'wing.membrane.R'], 'swinging the tail leaves the wings and back alone');
const reverse = document.evaluate({ pose: { joints, rotations: rotations.tailReverse } });
const tailTip = (evaluation: typeof rest) => objectOf(evaluation, 'tail.link8').vertices!.reduce((best, vertex) => (vertex.position[2] < best.position[2] ? vertex : best));
const restTip = tailTip(rest).position;
const swungTip = tailTip(swung).position;
const reverseTip = tailTip(reverse).position;
const swingX = swungTip[0] - restTip[0];
const reverseX = reverseTip[0] - restTip[0];
assert.ok(Math.abs(swingX) > 3 && Math.abs(reverseX) > 3, `both tail swings move the tip: ${swingX} vs ${reverseX}`);
assert.ok(distance(swungTip, reverseTip) > 2, `the reverse swing bends to a different place: ${distance(swungTip, reverseTip)} mm`);
assert.ok(distance(swungTip, restTip) > 5, 'the tail tip travels');
// Fixed pelvis, turned chest: the tail root vertices stay bit-identical; the
// upper back follows the spine.
const turned = document.evaluate({ pose: { joints, rotations: rotations.chestTurn } });
const tailRootStill = (evaluation: typeof rest) => objectOf(evaluation, 'tail.link1').vertices!.filter((vertex) => (vertex.position[2] ?? 0) > -60);
assert.deepEqual(tailRootStill(turned), tailRootStill(rest), 'a chest turn leaves the tail root untouched');
assert.ok(moved(turned, 'back') > 5, 'the back follows the chest turn');
// Pose endpoints agree with the solver: wing root stays where the rest put it.
const posedEnds = poseSkeleton({ joints, rotations: rotations.foldLeft });
const rootEnd = posedEnds.joints.find((joint) => joint.name === 'wing-fore.L')!;
closeEnd(rootEnd.head, wings.L.fold, 'the folded wing keeps its fold pivot');
function closeEnd(actual: Vec3, expected: Vec3, message: string) {
    assert.ok(distance(actual, expected) < 1e-3, `${message}: ${actual.join(',')} vs ${expected.join(',')}`);
}

// --- A 12-frame clip drives wing fold, asymmetric lift and tail sway together ---
const flutter = {
    name: 'flutter',
    length: 12,
    loopMode: 'once' as const,
    tracks: [
        { joint: 'wing-fore.L', keys: [{ at: 0, axis: [0, 1, 0] as Vec3, degrees: 0 }, { at: 12, axis: [0, 1, 0] as Vec3, degrees: -45 }] },
        { joint: 'wing-hand.L', keys: [{ at: 0, axis: [0, 1, 0] as Vec3, degrees: 0 }, { at: 12, axis: [0, 1, 0] as Vec3, degrees: -30 }] },
        { joint: 'wing-upper.R', keys: [{ at: 0, axis: [0, 0, 1] as Vec3, degrees: 0 }, { at: 12, axis: [0, 0, 1] as Vec3, degrees: 25 }] },
        ...Array.from({ length: 8 }, (_, index) => ({
            joint: `tail-${index + 1}`,
            keys: [
                { at: 0, axis: [0, 0, 1] as Vec3, degrees: 0 },
                { at: 6, axis: [0, 0, 1] as Vec3, degrees: index % 2 === 0 ? 14 : -18 },
                { at: 12, axis: [0, 0, 1] as Vec3, degrees: 0 },
            ],
        })),
    ],
};
document = document.edit([{ kind: 'clip-add', clip: flutter }]).document;

// Add-mesh coordinates exposed through the loft rings: membrane grid corners
// are section-major (row * 3 + column). Each row has 3 corners; the quad faces
// are the two bands between adjacent rows. Track every edge and corner area.
const membraneGrids = new Map<string, { rows: number; cols: number }>();
for (const side of ['L', 'R'] as const) membraneGrids.set(`wing.membrane.${side}`, { rows: 4, cols: 3 });
const faceNormals = (vertices: readonly { id: number; position: Vec3 }[], row: number, col: number): { normal: Vec3; area: number } => {
    const lookup = new Map(vertices.map((vertex) => [vertex.id, vertex.position]));
    const a = lookup.get(row * 3 + col)!;
    const b = lookup.get(row * 3 + col + 1)!;
    const c = lookup.get((row + 1) * 3 + col + 1)!;
    const d = lookup.get((row + 1) * 3 + col)!;
    const cross = (u: Vec3, v: Vec3): Vec3 => [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    const n = cross(sub(b, a), sub(c, a));
    const n2 = cross(sub(c, a), sub(d, a));
    const area = (length(n) + length(n2)) * 0.5;
    const normal: Vec3 = length(add(n, n2)) > 1e-9 ? [n[0] + n2[0], n[1] + n2[1], n[2] + n2[2]] : n;
    return { normal, area };
};
const frameReport = (frame: number) => {
    const evaluation = frame === 0 ? rest : document.evaluate({ clip: { name: 'flutter', frame }, fps: 24 });
    const report = { frame, maxStretch: 1, minArea: Number.POSITIVE_INFINITY, flips: 0, worstPart: '' };
    for (const [name] of membraneGrids) {
        const baseVertices = objectOf(rest, name).vertices!;
        const posedVertices = objectOf(evaluation, name).vertices!;
        const baseAt = new Map(baseVertices.map((vertex) => [vertex.id, vertex.position]));
        const posedAt = new Map(posedVertices.map((vertex) => [vertex.id, vertex.position]));
        for (let row = 0; row < 4; row += 1) {
            for (let col = 0; col < 3; col += 1) {
                for (const [dr, dc] of [[0, 1], [1, 0]] as const) {
                    const nextRow = row + dr;
                    const nextCol = col + dc;
                    if (nextRow >= 4 || nextCol >= 3) continue;
                    const aId = row * 3 + col;
                    const bId = nextRow * 3 + nextCol;
                    const baseLength = distance(baseAt.get(aId)!, baseAt.get(bId)!);
                    const posedLength = distance(posedAt.get(aId)!, posedAt.get(bId)!);
                    const stretch = posedLength / Math.max(baseLength, 1e-6);
                    if (stretch > report.maxStretch) {
                        report.maxStretch = stretch;
                        report.worstPart = `${name}:${aId}-${bId}`;
                    }
                }
            }
        }
        for (let row = 0; row < 3; row += 1) {
            for (let col = 0; col < 2; col += 1) {
                const before = faceNormals(baseVertices, row, col);
                const after = faceNormals(posedVertices, row, col);
                report.minArea = Math.min(report.minArea, after.area);
                if (dot(before.normal, after.normal) < 0) report.flips += 1;
            }
        }
    }
    return report;
};
// Health-check every frame through the SDK: real face/edge connectivity, a
// co-moving bone reference per triangle and signed areas, so a large rigid turn
// is not mistaken for a flip.
const checks = Array.from({ length: 13 }, (_, frame) => {
    const report = document.check({ clip: { name: 'flutter', frame } });
    return {
        frame,
        ok: report.ok,
        maxStretch: report.strain.maxStretch,
        minStretch: report.strain.minStretch,
        maxStretchObject: report.strain.maxStretchObject,
        minAreaMm2: report.strain.minAreaMm2,
        flippedFaces: report.strain.flippedFaces,
        degenerateFaces: report.strain.degenerateFaces,
        findings: report.findings.map((finding) => finding.code),
    };
});
assert.ok(checks.every((entry) => entry.ok), `every sampled frame passes the health check: ${JSON.stringify(checks.filter((entry) => !entry.ok))}`);
assert.ok(checks.every((entry) => entry.flippedFaces === 0), 'no face flips during the flutter');
assert.ok(checks.every((entry) => entry.degenerateFaces === 0), 'no face collapses to zero area');
assert.ok(checks.some((entry) => entry.maxStretch > 1.05), 'the flutter strains the membrane measurably');
assert.ok(checks.every((entry) => entry.maxStretch < 2.5), 'the flutter never stretches the surface past its budget');
const worst = checks.reduce((best, entry) => (entry.maxStretch > best.maxStretch ? entry : best));
const strain = Array.from({ length: 13 }, (_, frame) => frameReport(frame));
assert.ok(strain.every((entry) => entry.flips === 0), 'the authored membrane grid agrees: no triangle reverses');

// Save, reopen, render three frames and export the asset from the reopened copy.
const out = resolve(process.argv[2] ?? 'out');
mkdirSync(out, { recursive: true });
writeFileSync(resolve(out, 'wing-tail.json'), document.text);
project.close();
const reopened = Project.open(document.text);
const view = reopened.current();
assert.deepEqual(view.summary(), document.summary(), 'the saved rig reopens identically');
const camera: RenderCamera = { eye: [260, 380, 700], target: [0, 120, -90], projection: { kind: 'orthographic', verticalSize: 620 } };
interface RenderRecord {
    readonly file: string;
    readonly revision: number;
    readonly pass: RenderPass;
    readonly width: number;
    readonly height: number;
    readonly camera: RenderCamera;
    readonly action: string;
    readonly frame: number;
    readonly options: { readonly passes: readonly RenderPass[]; readonly clip: { readonly name: string; readonly frame: number } };
}
const renders: RenderRecord[] = [];
for (const frame of [0, 6, 12]) {
    const passes = ['clay', 'wire'] as const;
    const options = { camera, width: 800, height: 640, passes, clip: { name: 'flutter', frame } };
    const image = view.render(options);
    assert.equal(image.revision, view.revision);
    assert.ok(image.coveredPixels > 0, `frame ${frame} is in frame`);
    for (const pass of image.passes()) {
        const file = `flutter-${String(frame).padStart(2, '0')}-${pass}.png`;
        writeFileSync(resolve(out, file), image.png(pass));
        renders.push({ file, revision: image.revision, pass, width: image.width, height: image.height, camera, action: 'flutter', frame, options: { passes, clip: options.clip } });
    }
}
const reportPath = resolve(out, 'wing-tail-strain.json');
writeFileSync(reportPath, JSON.stringify({ clip: 'flutter', fps: 24, revision: view.revision, frames: strain, checks, worst }, null, 2));
const glbPath = resolve(out, 'wing-tail.glb');
writeFileSync(glbPath, view.exportGlb({ generator: 'open3d-wing-tail', clips: ['flutter'] }));
const objPath = resolve(out, 'wing-tail.obj');
writeFileSync(objPath, view.exportObj({ name: 'wing-tail' }));
const report = {
    example: '04-wing-tail',
    native: build(),
    revisions: { saved: document.revision, reopened: view.revision },
    measurements: { multiBone, worst, checks },
    renders,
    files: ['wing-tail.json', 'wing-tail-strain.json', 'wing-tail.glb', 'wing-tail.obj'],
};
writeFileSync(resolve(out, 'report.json'), JSON.stringify(report, null, 2));
assert.equal(renders.length, 6, 'three frames times two passes');
reopened.close();
console.log(JSON.stringify({ native: build(), multiBone, worst, renders: renders.map((entry) => entry.file).concat(['wing-tail.glb', 'wing-tail.obj', 'wing-tail-strain.json', 'report.json']) }, null, 2));
