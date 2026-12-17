import assert from 'node:assert/strict';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { build, deformSkin, poseSkeleton, Project, sampleClip, solveTwoBone, type DocumentSummary, type UnwrapResult, type Vec3 } from '@wae/open-3d';
import { boneFor, buildBlockout, jawHinge, openJaw, type BlockoutOptions } from './character-blockout.model.ts';

const distance = (a: Vec3, b: Vec3) => Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]);
const close = (actual: number, expected: number, message: string, tolerance = 0.02) => {
    assert.ok(Math.abs(actual - expected) <= tolerance, `${message}: ${actual} vs ${expected}`);
};

function sample(options: BlockoutOptions = {}) {
    const { project, joints, bones } = buildBlockout(options);
    const summary = project.current().summary();
    const bytes = project.save();
    project.close();
    return { summary, joints, bones, bytes };
}

function bounds(summary: DocumentSummary, name: string) {
    const part = summary.objects.find((object) => object.name === name);
    assert.ok(part, name);
    return part.worldBounds;
}

const base = sample();
assert.equal(base.summary.counts.visibleObjects, 47);
const out = resolve(process.argv[2] ?? 'out');
mkdirSync(out, { recursive: true });
const path = resolve(out, 'character-blockout.json');

const wide = sample({ wingReach: 1.25 });
const chest = sample({ chestOffsetMm: [0, 20, 0] });
const pelvis = sample({ pelvisOffsetMm: [0, 0, 30] });
const near = (actual: number, expected: number) => assert.ok(Math.abs(actual - expected) < 1e-5);
for (const side of ['L', 'R']) {
    const root = 'wing.root.' + side;
    const upper = 'wing.upper.' + side;
    near(bounds(base.summary, 'foot.' + side).min[1], 0);
    assert.deepEqual(wide.joints[root], base.joints[root]);
    assert.deepEqual(bounds(pelvis.summary, upper), bounds(base.summary, upper));
    near(bounds(chest.summary, upper).min[1] - bounds(base.summary, upper).min[1], 20);
}
assert.deepEqual(bounds(chest.summary, 'tail.link1'), bounds(base.summary, 'tail.link1'));
near(bounds(pelvis.summary, 'tail.link1').min[2] - bounds(base.summary, 'tail.link1').min[2], 30);
const span = (s: DocumentSummary) => bounds(s, 'wing.ray1.L').max[0] - bounds(s, 'wing.ray1.R').min[0];
assert.ok(span(wide.summary) > span(base.summary));

// One section moves and only one part may notice: the middle chest ring widens,
// every id stays the same and every other part keeps its exact world bounds.
const bulge = sample({ chestSection: 1.2 });
assert.deepEqual(bulge.joints, base.joints, 'a wider chest ring moves no joint');
const signature = (s: DocumentSummary) => s.objects.map((object) => `${object.name}:${object.id}:${object.definition}`).join('|');
assert.equal(signature(bulge.summary), signature(base.summary), 'the document keeps every part in place');
for (const object of bulge.summary.objects) {
    if (object.name === 'chest') continue;
    const before = base.summary.objects.find((other) => other.name === object.name);
    assert.deepEqual(object.worldBounds, before?.worldBounds, `${object.name} ignores the chest ring`);
}
const width = (s: DocumentSummary) => bounds(s, 'chest').max[0] - bounds(s, 'chest').min[0];
assert.ok(width(bulge.summary) > width(base.summary), 'the chest ring widens the chest');

// Rig: the bones are declared over the same joints, so a pose keeps every bone
// length, a wrist turn leaves its own head alone, and a vertex weighted to the
// hand must land exactly where a rotation about that bone puts it.
const rest = poseSkeleton({ joints: base.bones });
for (const bone of base.bones) {
    const posed = rest.joints.find((joint) => joint.name === bone.name);
    assert.ok(posed, bone.name);
    close(posed.length, distance(bone.head, bone.tail), `${bone.name} keeps its declared length`);
}
const turn = 40;
const rotations = [{ joint: 'hand.R', axis: [0, 0, 1] as Vec3, degrees: turn }];
const posed = poseSkeleton({ joints: base.bones, rotations });
const wrist = base.joints['wrist.R']!;
const hand = posed.joints.find((joint) => joint.name === 'hand.R');
assert.ok(hand, 'the posed hand answers');
close(distance(hand.head, wrist), 0, 'a wrist turn keeps its own head');
const elbowTurn = poseSkeleton({ joints: base.bones, rotations: [{ joint: 'forearm.R', axis: [0, 0, 1], degrees: 25 }] });
const carried = elbowTurn.joints.find((joint) => joint.name === 'hand.R');
assert.ok(carried && distance(carried.head, wrist) > 10, 'a forearm turn carries the hand with it');
// D4 at the rig: an arm is a sibling of the wings, and the tail hangs off the
// hips, so raising an arm leaves every wing and tail bone where it was and a
// chest turn leaves the tail root alone.
const restByName = new Map(rest.joints.map((joint) => [joint.name, joint]));
const raisedArm = new Map(poseSkeleton({ joints: base.bones, rotations: [{ joint: 'upper-arm.R', axis: [0, 0, 1], degrees: -35 }] }).joints.map((joint) => [joint.name, joint]));
for (const name of ['wing-hand.L', 'wing-hand.R', 'tail-11', 'shin.L']) {
    assert.deepEqual(raisedArm.get(name), restByName.get(name), `raising the arm leaves ${name} alone`);
}
assert.notDeepEqual(raisedArm.get('hand.R'), restByName.get('hand.R'), 'the raised hand moves');
const chestTurn = new Map(poseSkeleton({ joints: base.bones, rotations: [{ joint: 'spine', axis: [0, 1, 0], degrees: 20 }] }).joints.map((joint) => [joint.name, joint]));
assert.deepEqual(chestTurn.get('tail-1'), restByName.get('tail-1'), 'a chest turn does not drag the tail root');
assert.deepEqual(chestTurn.get('thigh.L'), restByName.get('thigh.L'), 'a chest turn does not move a leg');
assert.notDeepEqual(chestTurn.get('head'), restByName.get('head'), 'the head follows the chest');
const bone = base.bones.find((candidate) => candidate.name === 'hand.R')!;
const up = bone.up;
const dot = (a: Vec3, b: Vec3) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
const unit = (v: Vec3): Vec3 => {
    const length = Math.hypot(v[0], v[1], v[2]);
    return [v[0] / length, v[1] / length, v[2] / length];
};
const y = unit([bone.tail[0] - bone.head[0], bone.tail[1] - bone.head[1], bone.tail[2] - bone.head[2]]);
const z = unit([up[0] - y[0] * dot(up, y), up[1] - y[1] * dot(up, y), up[2] - y[2] * dot(up, y)]);
const angle = (turn * Math.PI) / 180;
const turnAbout = (v: Vec3): Vec3 => {
    const cos = Math.cos(angle);
    const sin = Math.sin(angle);
    const cross = [z[1] * v[2] - z[2] * v[1], z[2] * v[0] - z[0] * v[2], z[0] * v[1] - z[1] * v[0]];
    const alongAxis = dot(z, v) * (1 - cos);
    return [v[0] * cos + cross[0] * sin + z[0] * alongAxis, v[1] * cos + cross[1] * sin + z[1] * alongAxis, v[2] * cos + cross[2] * sin + z[2] * alongAxis];
};
const samples: Vec3[] = [
    [wrist[0], wrist[1], wrist[2]],
    [wrist[0] + 20, wrist[1] - 30, wrist[2] + 10],
    [wrist[0] - 15, wrist[1] - 60, wrist[2] - 25],
    [bone.tail[0], bone.tail[1], bone.tail[2]],
];
const skinned = deformSkin({ joints: base.bones, rotations, positions: samples, influences: samples.map(() => [{ joint: 'hand.R', weight: 1 }]) });
samples.forEach((point, index) => {
    const expected = turnAbout([point[0] - wrist[0], point[1] - wrist[1], point[2] - wrist[2]]);
    close(distance(skinned.positions[index]!, [wrist[0] + expected[0], wrist[1] + expected[1], wrist[2] + expected[2]]), 0, `vertex ${index} turns about the wrist`);
});
// A two-bone solve on the same arm reaches a target inside its span and keeps
// both bone lengths.
const shoulder = base.joints['shoulder.R']!;
const elbow = base.joints['elbow.R']!;
const target: Vec3 = [wrist[0], wrist[1] + 200, wrist[2]];
const solution = solveTwoBone({ head: shoulder, joint: elbow, end: wrist, target, pole: [0, 0, 1] });
assert.equal(solution.reached, true);
close(solution.residual, 0, 'the arm reaches the target');
close(distance(shoulder, solution.elbow), distance(shoulder, elbow), 'the upper arm keeps its length');
close(distance(solution.elbow, solution.effector), distance(elbow, wrist), 'the forearm keeps its length');
close(distance(solution.effector, target), 0, 'the effector lands on the target');

// Review pictures: one revision, one orthographic scale, the same ground plane.
// The first batch is a proportion study, so the clay pass is the deliverable and
// the wire pass is the evidence behind it.
const baseText = new TextDecoder().decode(base.bytes);
const project = Project.open(baseText);
const shape = project.current();
const previews = new Map(shape.summary().previews.map((preview) => [preview.name, preview]));
const previewOf = (name: string) => {
    const preview = previews.get(name);
    assert.ok(preview, name);
    return preview;
};
const measured = new Map(shape.diagnose().meshes.map((mesh) => [mesh.definition, mesh]));
const meshOf = (name: string) => {
    const mesh = measured.get(previewOf(name).definition);
    assert.ok(mesh, name);
    return mesh;
};
// The trunk, the shelf and the horn are closed bodies that face outwards, so a
// later export cannot inherit an inside-out normals bug.
for (const name of ['chest', 'pelvis', 'waist', 'horn.L', 'horn.R']) {
    const mesh = meshOf(name);
    assert.equal(mesh.closed, true, `${name} closes`);
    assert.ok(mesh.signedVolume > 0, `${name} faces outwards: ${mesh.signedVolume}`);
    assert.deepEqual(mesh.degenerateFaces, [], `${name} has no collapsed face`);
}
assert.equal(previewOf('chest').faces, 18, 'two bands of eight quads and two caps');
assert.equal(previewOf('pelvis').faces, 18);
assert.equal(previewOf('waist').faces, 10, 'one band of eight quads and two caps');
assert.equal(previewOf('horn.L').faces, 18, 'two bands of eight quads and two caps');
// The membrane is a sheet: its boundary is the leading and trailing edge, and a
// cap would have sealed the wing into a tube.
for (const name of ['wing.membrane.L', 'wing.membrane.R']) {
    const mesh = meshOf(name);
    assert.equal(mesh.closed, false, `${name} keeps its boundary`);
    assert.ok(mesh.boundaryEdges.length > 0, `${name} has an open edge`);
    assert.equal(previewOf(name).faces, 6, 'three sections of two quads');
}
const centre = base.summary.worldBounds;
const middle: Vec3 = [(centre.min[0] + centre.max[0]) / 2, (centre.min[1] + centre.max[1]) / 2, (centre.min[2] + centre.max[2]) / 2];
const eyeHeight = middle[1];
const mix = (a: Vec3, b: Vec3, t: number): Vec3 => [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t];
const roots = mix(base.joints['wing.root.L']!, base.joints['tail.root']!, 0.5);
// Second batch: the same four views plus the right three-quarter, a low angle
// and a close-up of the wing and tail roots that the back view cannot resolve.
const views: readonly (readonly [string, Vec3, Vec3, number])[] = [
    ['front', [0, eyeHeight, 5000], middle, 2000],
    ['side', [5000, eyeHeight, 0], middle, 2000],
    ['back', [0, eyeHeight, -5000], middle, 2000],
    ['three-quarter', [3200, eyeHeight + 260, 3800], middle, 2000],
    ['three-quarter-right', [-3200, eyeHeight + 260, 3800], middle, 2000],
    ['low', [0, eyeHeight - 1100, 4800], middle, 2000],
    ['wing-root', [roots[0] + 1500, roots[1] + 620, roots[2] - 1700], roots, 900],
];
const wrote: string[] = [];
for (const [name, eye, target, verticalSize] of views) {
    const image = project.render({
        camera: { eye, target, projection: { kind: 'orthographic', verticalSize } },
        width: 1000,
        height: 1000,
        passes: ['clay', 'wire'],
    });
    assert.ok(image.coveredPixels > 0, `${name}: the blockout is in frame`);
    for (const pass of image.passes()) {
        const file = resolve(out, `${name}-${pass}.png`);
        writeFileSync(file, image.png(pass));
        wrote.push(file);
    }
}
// The rig over the same revision: the four orthogonal views with every declared
// bone drawn through the body, so a bone that leaves its part reads immediately.
const declared = base.bones.map((bone) => ({ head: bone.head, tail: bone.tail }));
for (const [name, eye, target, verticalSize] of views.slice(0, 4)) {
    const image = project.render({
        camera: { eye, target, projection: { kind: 'orthographic', verticalSize } },
        width: 1000,
        height: 1000,
        passes: ['bones'],
        bones: declared,
    });
    const file = resolve(out, `${name}-bones.png`);
    writeFileSync(file, image.png('bones'));
    wrote.push(file);
}
// The rig on the same revision: every part bound rigidly to its bone, then the
// right arm raised for one posed figure. Weights live in the document and the
// pose lives in the render call, so the rest pose is always one call away.
const boneIndex = new Map(base.bones.map((bone, index) => [bone.name, index]));
let rigged = shape;
for (const preview of previews.values()) {
    const bone = boneIndex.get(boneFor(preview.name));
    assert.ok(bone !== undefined, `a bone carries ${preview.name}`);
    const weights = rigged.vertices(preview.definition).map((vertex) => ({ vertex: vertex.id, influences: [{ joint: bone, weight: 1 }] }));
    rigged = rigged.edit([{ kind: 'set-weights', definition: preview.definition, weights }]).document;
}
// The same joints become the document's skeleton, so every weight names a bone
// instead of a bare index and the export can carry a skin.
rigged = rigged.edit([{ kind: 'skeleton-set', joints: base.bones }]).document;
assert.equal(rigged.summary().counts.joints, base.bones.length, 'the document holds the whole rig');
const raise = [{ joint: 'upper-arm.R', axis: [0, 0, 1] as Vec3, degrees: -35 }];
const posedBones = poseSkeleton({ joints: base.bones, rotations: raise }).joints.map((joint) => ({ head: joint.head, tail: joint.tail }));
const frontCamera = { eye: [0, eyeHeight, 5000] as Vec3, target: middle, projection: { kind: 'orthographic' as const, verticalSize: 2000 } };
const raised = rigged.render({ camera: frontCamera, width: 1000, height: 1000, passes: ['clay', 'bones'], bones: posedBones, pose: { joints: base.bones, rotations: raise } });
const restFront = rigged.render({ camera: frontCamera, width: 1000, height: 1000, passes: ['clay'] });
assert.notDeepEqual(raised.png('clay'), restFront.png('clay'), 'the raised arm reaches the picture');
for (const pass of raised.passes()) {
    const file = resolve(out, `front-posed-${pass}.png`);
    writeFileSync(file, raised.png(pass));
    wrote.push(file);
}
// The binding as a picture: the spine is joint zero, so every part it carries
// reads white, every part another bone carries reads black, and a part that was
// never bound would read neutral grey.
const spine = boneIndex.get('spine');
assert.ok(spine !== undefined, 'the spine is joint zero');
const weights = rigged.render({ camera: frontCamera, width: 1000, height: 1000, passes: ['weights'], weightJoint: spine });
const weightsFile = resolve(out, 'front-weights.png');
writeFileSync(weightsFile, weights.png('weights'));
wrote.push(weightsFile);
// D3: the mouth. The jaw is a closed tube bound to the head, so one shape key is
// enough. Every jaw vertex turns about a transverse hinge in front of the ear
// line, which drops the chin while the hinge line itself keeps its height, and a
// weight of nought is the cage again. Each step is measured on world bounds, so a
// mouth that opened by sliding the whole jaw down would fail here.
const jaw = previewOf('jaw');
const offsets = openJaw(rigged.vertices(jaw.definition));
const hinge = jawHinge();
const hingeVertex = rigged.vertices(jaw.definition).reduce((best, vertex) => (distance(vertex.position, hinge) < distance(best.position, hinge) ? vertex : best));
const atHinge = offsets.find((entry) => entry.vertex === hingeVertex.id);
assert.ok(atHinge, 'the jaw has a vertex on the hinge');
close(Math.hypot(atHinge.offset[0], atHinge.offset[1], atHinge.offset[2]), 0, 'the hinge line itself holds still', 1e-4);
assert.equal(offsets.length, 16, 'a shape key that covers the jaw moves every vertex it has');
const opened = rigged.edit([{ kind: 'morph-add', definition: jaw.definition, morph: { name: 'jaw-open', weight: 1, offsets } }]).document;
const halfOpen = opened.edit([{ kind: 'morph-weight', definition: jaw.definition, name: 'jaw-open', weight: 0.4 }]).document;
const closedAgain = halfOpen.edit([{ kind: 'morph-weight', definition: jaw.definition, name: 'jaw-open', weight: 0 }]).document;
const restSummary = rigged.summary();
assert.equal(opened.summary().previews.find((preview) => preview.definition === jaw.definition)?.morphs, 1, 'the preview reports the key');
const jawRest = bounds(restSummary, 'jaw');
const jawOpen = bounds(opened.summary(), 'jaw');
const jawHalf = bounds(halfOpen.summary(), 'jaw');
const jawClosed = bounds(closedAgain.summary(), 'jaw');
const drop = (box: { readonly min: Vec3 }) => jawRest.min[1] - box.min[1];
close(jawOpen.max[1], jawRest.max[1], 'the hinge end of the jaw keeps its height', 1e-3);
close(drop(jawOpen), 30, 'the chin drops thirty millimetres', 0.5);
close(drop(jawHalf), drop(jawOpen) * 0.4, 'forty percent of the weight is forty percent of the drop', 0.01);
close(drop(jawClosed), 0, 'a closed mouth is the cage', 1e-6);
assert.deepEqual(jawClosed, jawRest, 'weight zero restores the jaw exactly');
for (const object of opened.summary().objects) {
    if (object.name === 'jaw') continue;
    const before = restSummary.objects.find((other) => other.name === object.name);
    assert.deepEqual(object.worldBounds, before?.worldBounds, `${object.name} ignores the jaw key`);
}
// A head close-up at the same revision and camera: rest, forty percent and the
// whole turn, so the weight sweep the bounds measure can be looked at.
const cranium = bounds(restSummary, 'cranium');
const chin = bounds(opened.summary(), 'jaw');
const headLow = Math.min(cranium.min[1], chin.min[1]);
const headTarget: Vec3 = [
    (cranium.min[0] + cranium.max[0]) / 2,
    (headLow + cranium.max[1]) / 2,
    (cranium.min[2] + cranium.max[2]) / 2,
];
const headCamera = {
    eye: [headTarget[0] + 1100, headTarget[1] + 120, headTarget[2] + 1100] as Vec3,
    target: headTarget,
    projection: { kind: 'orthographic' as const, verticalSize: (cranium.max[1] - headLow) * 1.65 },
};
const mouths: readonly (readonly [string, typeof opened])[] = [
    ['head-rest', rigged],
    ['head-jaw-half', halfOpen],
    ['head-jaw-open', opened],
];
for (const [name, document] of mouths) {
    const image = document.render({ camera: headCamera, width: 1000, height: 1000, passes: ['clay', 'wire'] });
    assert.ok(image.coveredPixels > 0, `${name}: the head is in frame`);
    for (const pass of image.passes()) {
        const file = resolve(out, `${name}-${pass}.png`);
        writeFileSync(file, image.png(pass));
        wrote.push(file);
    }
}
// D3 again, now the eyelid: each lid is its own part on the head bone, so a
// blink keys only that lid and the eye below it must not move. The key is a
// straight drop, which is what a blockout needs to state "closed" as data.
const blinkDropMm = 36;
const withBlink = (base: typeof opened, weight: number) => {
    let out = base;
    for (const name of ['eyelid.L', 'eyelid.R']) {
        const definition = previewOf(name).definition;
        const offsets = rigged.vertices(definition).map((vertex) => ({ vertex: vertex.id, offset: [0, -blinkDropMm, 0] as Vec3 }));
        assert.ok(offsets.length > 0, `${name} has vertices to move`);
        out = out.edit([{ kind: 'morph-add', definition, morph: { name: 'blink', weight, offsets } }]).document;
    }
    return out;
};
const blinking = withBlink(opened, 1);
// The exported asset keeps the blink as a key at weight nought, so the head is
// open in the file and a player can close it without a second definition.
const sleeping = withBlink(opened, 0);
const eyelidRest = bounds(base.summary, 'eyelid.L');
const eyelidShut = bounds(blinking.summary(), 'eyelid.L');
close(eyelidRest.min[1] - eyelidShut.min[1], blinkDropMm, 'the lid drops by the keyed distance', 1e-4);
const eyeRest = bounds(base.summary, 'eye.L');
assert.deepEqual(bounds(blinking.summary(), 'eye.L'), eyeRest, 'the eye stays still under a closed lid');
assert.deepEqual(bounds(blinking.summary(), 'cranium'), bounds(opened.summary(), 'cranium'), 'a blink does not dent the head');
for (const name of ['head-blink-rest', 'head-blink-shut'] as const) {
    const document = name === 'head-blink-rest' ? rigged : blinking;
    const image = document.render({ camera: headCamera, width: 1000, height: 1000, passes: ['clay', 'wire'] });
    assert.ok(image.coveredPixels > 0, `${name}: the head is in frame`);
    for (const pass of image.passes()) {
        const file = resolve(out, `${name}-${pass}.png`);
        writeFileSync(file, image.png(pass));
        wrote.push(file);
    }
}
// D4 on the clock: a twenty-four frame wave, keyed once and sampled per frame.
// The clip is data, so a strip of poses costs one sample each and no second
// evaluation path; the document keeps its revision and the pose stays a render
// argument.
const wave = {
    name: 'wave',
    length: 24,
    loopMode: 'repeat' as const,
    tracks: [
        { joint: 'upper-arm.R', keys: [
            { at: 0, axis: [0, 0, 1] as Vec3, degrees: 0 },
            // The raise is timed, not just placed: out-cubic reaches seven eighths
            // of the turn by the halfway frame.
            { at: 6, axis: [0, 0, 1] as Vec3, degrees: -60, ease: 'out-cubic' as const },
            { at: 12, axis: [0, 0, 1] as Vec3, degrees: -60 },
            { at: 18, axis: [0, 0, 1] as Vec3, degrees: 0 },
        ] },
        { joint: 'forearm.R', keys: [
            { at: 0, axis: [0, 0, 1] as Vec3, degrees: 0 },
            { at: 6, axis: [0, 0, 1] as Vec3, degrees: -25 },
            { at: 12, axis: [0, 0, 1] as Vec3, degrees: 25 },
            { at: 18, axis: [0, 0, 1] as Vec3, degrees: 0 },
        ] },
        { joint: 'spine', keys: [
            { at: 0, axis: [0, 1, 0] as Vec3, degrees: 0 },
            { at: 6, axis: [0, 1, 0] as Vec3, degrees: 6 },
            { at: 12, axis: [0, 1, 0] as Vec3, degrees: -6 },
            { at: 18, axis: [0, 1, 0] as Vec3, degrees: 0 },
        ] },
    ],
};
// A second clip lifts the spine instead of turning a joint: the waist and the
// upper body rise twenty millimetres at the top of the wave. It is keyed as a
// joint translation, which both the viewport and glTF carriers can move.
const hop = {
    name: 'hop',
    length: 24,
    loopMode: 'repeat' as const,
    tracks: [],
    translations: [{ joint: 'spine', keys: [
        { at: 0, offset: [0, 0, 0] as Vec3 },
        { at: 12, offset: [0, 0, 20] as Vec3 },
        { at: 24, offset: [0, 0, 0] as Vec3 },
    ] }],
};
const turnsAt = (frame: number) => sampleClip({ joints: base.bones, clip: wave, frame });const sampled = new Map([0, 6, 12, 18, 24].map((frame) => [frame, turnsAt(frame)]));
assert.deepEqual(sampled.get(0)?.rotations, [], 'frame zero is the rest pose, so only keyed joints are reported');
assert.deepEqual(sampled.get(24)?.rotations, [], 'a loop ends where it began');
const handTip = (rotations: readonly { joint: string; axis: Vec3; degrees: number }[]) => {
    const posed = poseSkeleton({ joints: base.bones, rotations });
    const hand = posed.joints.find((joint) => joint.name === 'hand.R');
    assert.ok(hand, 'the posed hand answers');
    return hand.tail;
};
const restTip = handTip([]);
const raisedTip = handTip(sampled.get(6)!.rotations);
const swungTip = handTip(sampled.get(12)!.rotations);
const shutTip = handTip(sampled.get(18)!.rotations);
const halfTip = handTip(turnsAt(3).rotations);
assert.ok(raisedTip[1] > restTip[1] + 100, `the raised hand is well above the rest hand: ${raisedTip[1]} vs ${restTip[1]}`);
assert.ok(restTip[1] < halfTip[1] && halfTip[1] < raisedTip[1], `frame three sits between rest and raised: ${restTip[1]} < ${halfTip[1]} < ${raisedTip[1]}`);
// The ease is data: out-cubic on the frame-six key means frame three already
// covers seven eighths of the turn, so the sampled angle is 52.5 degrees and not
// the 30 a linear key would give.
const quarter = turnsAt(3).rotations.find((rotation) => rotation.joint === 'upper-arm.R');
assert.ok(quarter, 'the upper arm answers at frame three');
close(Math.abs(quarter.degrees), 52.5, 'an eased key covers seven eighths by half a frame', 0.01);
assert.ok(distance(raisedTip, swungTip) > 100, `the forearm swings the hand across: ${distance(raisedTip, swungTip)} mm`);
assert.deepEqual(shutTip, restTip, 'frame eighteen returns the hand to where it started');
// The picture follows the sample: four frames of the wave, and the raised frame
// once more in wire.
const waveFigures: readonly number[] = [0, 6, 12, 18];
for (const frame of waveFigures) {
    const image = rigged.render({
        camera: frontCamera,
        width: 1000,
        height: 1000,
        passes: frame === 6 ? ['clay', 'wire'] : ['clay'],
        pose: { joints: base.bones, rotations: sampled.get(frame)!.rotations },
    });
    assert.ok(image.coveredPixels > 0, `wave frame ${frame}: the figure is in frame`);
    for (const pass of image.passes()) {
        const file = resolve(out, `wave-${String(frame).padStart(2, '0')}-${pass}.png`);
        writeFileSync(file, image.png(pass));
        wrote.push(file);
    }
}
assert.equal(rigged.summary().revision, restSummary.revision, 'a sampled frame never edits the document');
// The whole asset leaves the document: every visible placement as a node, the rig
// as one skin with inverse bind matrices, the jaw as a morph target over a neutral
// cage, the wave as a baked animation channel per keyed joint, and a baked clay
// shot as the base-colour map that travels inside the file.
const bake = rigged.render({ camera: headCamera, width: 64, height: 64, passes: ['clay'] }).png('clay');
// A map only reaches a picture where the definition carries an atlas, so the
// head is unwrapped first. Every head part is a closed tube, and without authored
// seams each one projects as a single island, so the report counts the overlap
// instead of hiding it: a review is where that is allowed, a production asset
// would cut seams first.
const headParts = ['cranium', 'jaw', 'horn.L', 'horn.R'];
const atlas = sleeping.edit(headParts.map((name) => ({ kind: 'unwrap' as const, definition: previewOf(name).definition, resolution: 256 })));
for (const [index, result] of atlas.results.entries()) {
    const report = result as UnwrapResult;
    assert.equal(report.missing.length, 0, `${headParts[index]} unwraps every face`);
    assert.ok(report.islands > 0 && report.faces > 0, `${headParts[index]} lands in the atlas`);
}
const headSlot = 1;
const full = { kind: 'bounds' as const, min: [-1e6, -1e6, -1e6] as Vec3, max: [1e6, 1e6, 1e6] as Vec3 };
const mapped = atlas.document
    .edit([{ kind: 'add-material', name: 'clay-head', color: '#b8b8bd' }]).document
    .edit(headParts.map((name) => ({ kind: 'assign-material' as const, definition: previewOf(name).definition, by: full, slot: headSlot }))).document
    .edit([{ kind: 'texture-add', name: 'clay-bake', data: Buffer.from(bake).toString('base64') }]).document
    .edit([{ kind: 'texture-assign', slot: headSlot, texture: 0 }]).document;
assert.equal(mapped.summary().counts.textures, 1, 'the document holds the baked map');
assert.equal(mapped.summary().materials[0]?.texture, undefined, 'the body material stays plain');
assert.equal(mapped.summary().materials[headSlot]?.texture, 0, 'only unwrapped head faces carry the map');
// The wave and the hop are stored in the document instead of being passed
// beside it, so the export names the clips and the saved asset remembers how to
// move.
const scheduled = mapped
    .edit([
        { kind: 'clip-add', clip: wave },
        { kind: 'clip-add', clip: hop },
    ]).document;
assert.equal(scheduled.summary().counts.clips, 2, 'the document holds both clips');
assert.deepEqual(scheduled.summary().clips, ['wave', 'hop']);
// The final revision is what is saved; every picture and export below is taken
// from the reopened document rather than from the in-memory drafts.
writeFileSync(path, scheduled.text);
const saved = JSON.parse(readFileSync(path, 'utf8')) as { skeleton?: unknown; clips?: unknown[]; textures?: unknown[] };
assert.ok(saved.skeleton, 'the saved revision carries the skeleton');
assert.equal(saved.clips?.length, 2, 'the saved revision carries both clips');
assert.equal(saved.textures?.length, 1, 'the saved revision carries the baked map');
const reopened = Project.open(readFileSync(path, 'utf8'));
const finalDoc = reopened.current();
assert.deepEqual(finalDoc.summary(), scheduled.summary(), 'the saved revision reopens to the same document');
assert.equal(finalDoc.summary().counts.joints, base.bones.length, 'the reopened document holds the rig');
// A stored clip is also a picture source: frame six through the clip must reach
// the same pixels the explicit pose reaches on the same reopened revision, so
// the export and the viewport share one evaluation path.
const fromClip = finalDoc.render({ camera: frontCamera, width: 1000, height: 1000, passes: ['clay'], clip: { name: 'wave', frame: 6 } });
const fromPose = finalDoc.render({
    camera: frontCamera,
    width: 1000,
    height: 1000,
    passes: ['clay'],
    pose: { joints: base.bones, rotations: sampled.get(6)!.rotations },
});
assert.deepEqual(Buffer.from(fromClip.png('clay')), Buffer.from(fromPose.png('clay')), 'the stored clip reproduces the sampled pose');
const clipFigure = resolve(out, 'wave-06-from-clip.png');
writeFileSync(clipFigure, fromClip.png('clay'));
wrote.push(clipFigure);
// The complete state of the reopened revision: one entry per joint with its
// world transform, and deformed world vertices for every visible placement.
const evaluated = finalDoc.evaluate({ clip: { name: 'hop', frame: 12 }, fps: 24 });
assert.equal(evaluated.joints.length, base.bones.length, 'the evaluation answers every joint');
assert.equal(evaluated.objects.filter((object) => object.vertices !== undefined).length, 47, 'every visible placement has world vertices');
assert.equal(evaluated.objects.find((object) => object.name === 'waist')?.offset?.[2], 0, 'a joint translation leaves the placement offset at zero');
assert.equal(evaluated.morphs.length, 3, 'every shape key reports its effective weight');
assert.equal(evaluated.revision, finalDoc.revision);
// The four review views again, this time from the reopened final revision.
for (const [name, eye, target, verticalSize] of views) {
    const image = finalDoc.render({
        camera: { eye, target, projection: { kind: 'orthographic', verticalSize } },
        width: 1000,
        height: 1000,
        passes: ['clay', 'wire'],
    });
    assert.ok(image.coveredPixels > 0, `${name}: the reopened revision is in frame`);
    for (const pass of image.passes()) {
        const file = resolve(out, `saved-${name}-${pass}.png`);
        writeFileSync(file, image.png(pass));
        wrote.push(file);
    }
}
const glb = finalDoc.exportGlb({ generator: 'open3d-character-blockout', fps: 24, clips: ['wave', 'hop'] });
const glbPath = resolve(out, 'character-blockout.glb');
writeFileSync(glbPath, glb);
assert.equal(String.fromCharCode(...glb.subarray(0, 4)), 'glTF', 'the export is a binary glTF');
const glbView = new DataView(glb.buffer, glb.byteOffset, glb.byteLength);
const glbHeader = JSON.parse(new TextDecoder().decode(glb.subarray(20, 20 + glbView.getUint32(12, true)))) as {
    nodes: { skin?: number; translation?: number[]; rotation?: number[]; scale?: number[] }[];
    meshes: { weights?: number[]; primitives: { targets?: unknown[] }[] }[];
    skins?: { joints: number[] }[];
    images?: { mimeType: string }[];
    materials: { pbrMetallicRoughness: { baseColorTexture?: { index: number } } }[];
    animations?: { name: string; channels: { target: { path: string; node: number } }[]; samplers: { input: number; interpolation: string }[] }[];
};
assert.equal(glbHeader.nodes.length, 47 + base.bones.length, 'one node per bone and per visible placement');
const keyedMeshes = glbHeader.meshes.filter((mesh) => mesh.primitives.some((primitive) => primitive.targets));
assert.equal(keyedMeshes.length, 3, 'the jaw and both lids carry a key');
assert.deepEqual(keyedMeshes.map((mesh) => mesh.weights), [[1], [0], [0]], 'each key is written at the weight the document holds');
const skinnedNodes = glbHeader.nodes.filter((node) => node.skin !== undefined);
assert.equal(skinnedNodes.length, 47, 'every placement is drawn through a skin');
assert.equal(glbHeader.skins?.length, 47, 'each skinned placement carries its own inverse bind set');
assert.ok(glbHeader.skins?.every((skin) => skin.joints.length === base.bones.length), 'one joint node per bone');
assert.ok(
    skinnedNodes.every((node) => node.translation === undefined && node.rotation === undefined && node.scale === undefined),
    'a skinned node keeps no local transform',
);
const baked = glbHeader.animations?.[0];
assert.ok(baked, 'the wave is in the file');
assert.equal(baked.channels.length, 3, 'one channel per keyed joint');
assert.ok(baked.channels.every((channel) => channel.target.path === 'rotation'), 'a joint channel turns a node');
assert.ok(baked.samplers.every((sampler) => sampler.interpolation === 'LINEAR'), 'the easing is baked into samples');
const hopped = glbHeader.animations?.[1];
assert.ok(hopped, 'the hop is in the file');
assert.equal(hopped.name, 'hop');
assert.deepEqual(hopped.channels.map((channel) => channel.target.path), ['translation'], 'a joint translation channel lifts the spine');
assert.equal(hopped.channels[0]?.target.node, 1, 'the channel targets the spine joint node');
assert.equal(glbHeader.images?.length, 1, 'the baked map is embedded once');
assert.equal(glbHeader.images?.[0].mimeType, 'image/png', 'and it is a PNG');
assert.equal(glbHeader.materials[0]?.pbrMetallicRoughness.baseColorTexture, undefined, 'the plain body material carries no map');
assert.equal(glbHeader.materials[headSlot]?.pbrMetallicRoughness.baseColorTexture?.index, 0, 'the head slot points at the baked map');
// The map is drawn, not just carried: the material pass samples the baked PNG
// at each pixel's atlas uv, so the same revision paints two different pictures
// before and after the assignment.
const plainMap = finalDoc.edit([{ kind: 'texture-assign', slot: headSlot, texture: null }]).document
    .render({ camera: headCamera, width: 640, height: 640, passes: ['material'] });
const texturedMap = finalDoc.render({ camera: headCamera, width: 640, height: 640, passes: ['material'] });
assert.ok(texturedMap.coveredPixels > 0, 'the head is in frame for the material pass');
assert.notDeepEqual(plainMap.png('material'), texturedMap.png('material'), 'the base-colour map reaches the picture');
for (const [name, image] of [['head-material-colour', plainMap], ['head-material-textured', texturedMap]] as const) {
    const file = resolve(out, `${name}.png`);
    writeFileSync(file, image.png('material'));
    wrote.push(file);
}
wrote.push(glbPath);
reopened.close();
project.close();

console.log(JSON.stringify({ path, native: build(), objects: base.summary.counts.visibleObjects,
    revision: finalDoc.revision, worldBoundsMm: base.summary.worldBounds,
    wingSpanMm: [span(base.summary), span(wide.summary)], roundTrip: true, glb: glbPath, glbBytes: glb.length, renders: wrote }, null, 2));
