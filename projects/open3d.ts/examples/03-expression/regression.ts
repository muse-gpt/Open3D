import assert from 'node:assert/strict';
import { mkdirSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { build, Project, type Bounds, type Command, type DocumentSummary, type RenderCamera, type RenderOptions, type RenderPass, type Vec3 } from '@wae/open-3d';

const close = (actual: number, expected: number, message: string, tolerance = 1e-3) => {
    assert.ok(Math.abs(actual - expected) <= tolerance, `${message}: ${actual} vs ${expected}`);
};
const boundsOf = (summary: DocumentSummary, name: string): Bounds => {
    const object = summary.objects.find((entry) => entry.name === name);
    assert.ok(object, name);
    return object.worldBounds;
};
const distance = (a: Vec3, b: Vec3) => Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]);

/** Eight-corner ring in the XZ plane, winding outward with the loft helper. */
function ring(centre: Vec3, halfWidth: number, halfDepth: number): Vec3[] {
    const points: Vec3[] = [];
    for (let index = 0; index < 8; index += 1) {
        const angle = (Math.PI / 4) * index;
        points.push([centre[0] + Math.cos(angle) * halfWidth, centre[1], centre[2] - Math.sin(angle) * halfDepth]);
    }
    return points;
}

/** A small spheroid with its local +Y turned onto +Z. */
function orb(name: string, centre: Vec3, radius: number): Command {
    const s = Math.SQRT1_2;
    return {
        kind: 'loft',
        name,
        sections: [
            ring([0, -radius * 0.72, 0], radius * 0.69, radius * 0.69),
            ring([0, 0, 0], radius, radius),
            ring([0, radius * 0.72, 0], radius * 0.69, radius * 0.69),
        ],
        closedProfile: true,
        capEnds: true,
    };
}

// A neutral head ellipsoid, two eyeballs, two independent lids and a mouth slab.
const project = Project.create();
const built = project.edit([
    {
        kind: 'loft',
        name: 'face',
        sections: [
            ring([0, -90, 0], 55, 55),
            ring([0, -30, 0], 85, 80),
            ring([0, 40, 0], 88, 85),
            ring([0, 95, 0], 55, 58),
        ],
        closedProfile: true,
        capEnds: true,
    },
    { kind: 'place', name: 'face', definition: 0 },
    orb('eye.L', [34, 15, 74], 12),
    { kind: 'place', name: 'eye.L', definition: 1, transform: { translation: [34, 15, 74], rotation: [Math.SQRT1_2, 0, 0, Math.SQRT1_2] } },
    orb('eye.R', [-34, 15, 74], 12),
    { kind: 'place', name: 'eye.R', definition: 2, transform: { translation: [-34, 15, 74], rotation: [Math.SQRT1_2, 0, 0, Math.SQRT1_2] } },
    { kind: 'add-boxy', name: 'eyelid.L', size: [34, 34, 12] },
    { kind: 'place', name: 'eyelid.L', definition: 3, transform: { translation: [34, 44, 82] } },
    { kind: 'add-boxy', name: 'eyelid.R', size: [34, 34, 12] },
    { kind: 'place', name: 'eyelid.R', definition: 4, transform: { translation: [-34, 44, 82] } },
    { kind: 'add-boxy', name: 'mouth', size: [90, 24, 22] },
    { kind: 'place', name: 'mouth', definition: 5, transform: { translation: [0, -58, 76] } },
] satisfies Command[]);
let document = built.document;
const created = built.changed.definitions.map((change) => change.id);
assert.deepEqual(created, [0, 1, 2, 3, 4, 5], 'one definition per part in declaration order');
const face = created[0]!;
const eyelidDefinitions = { L: created[3]!, R: created[4]! };
const mouthDef = created[5]!;
assert.equal(document.summary().counts.visibleObjects, 6);

// Pick semantic vertices by measured position, never by a guessed list index.
const faceVertices = document.vertices(face);
const nose = faceVertices.reduce((best, vertex) => (vertex.position[2] > best.position[2] ? vertex : best));
const cheeks = faceVertices.filter((vertex) => vertex.id !== nose.id && vertex.position[2] > 60 && Math.abs(vertex.position[1] - 40) < 20);
const leftCheek = cheeks.find((vertex) => vertex.position[0] < -40);
const rightCheek = cheeks.find((vertex) => vertex.position[0] > 40);
assert.ok(leftCheek && rightCheek, `two cheek landmarks sit around the nose: ${cheeks.length}`);
const restFace = document.evaluate().objects.find((object) => object.name === 'face')!.vertices!;

// Sculpt one side of the face: only the left cheek moves; the right cheek and
// the nose keep their exact coordinates.
const sculpted = document.edit([{ kind: 'move-vertices', definition: face, vertices: [leftCheek.id], delta: [-6, 0, 2] }]).document;
const sculptedFace = sculpted.evaluate().objects.find((object) => object.name === 'face')!.vertices!;
const at = (vertices: readonly { id: number; position: Vec3 }[], id: number) => vertices.find((vertex) => vertex.id === id)!.position;
close(distance(at(sculptedFace, leftCheek.id), at(restFace, leftCheek.id)), Math.hypot(6, 2), 'the left cheek moves by the sculpt delta', 1e-4);
assert.deepEqual(at(sculptedFace, rightCheek.id), at(restFace, rightCheek.id), 'the right cheek ignores the left sculpt');
assert.deepEqual(at(sculptedFace, nose.id), at(restFace, nose.id), 'the nose ignores the cheek sculpt');
assert.deepEqual(boundsOf(sculpted.summary(), 'eye.R'), boundsOf(document.summary(), 'eye.R'), 'the right eye ignores the sculpt');
assert.deepEqual(boundsOf(sculpted.summary(), 'eye.L'), boundsOf(document.summary(), 'eye.L'), 'the left eye ignores the sculpt');

// Shape keys: independent left/right blinks, jaw open and a smile on the mouth.
const blinkOffsets = (definition: number) =>
    document.vertices(definition).map((vertex) => ({ vertex: vertex.id, offset: [0, -26, 0] as Vec3 }));
const closedLeft = document
    .edit([
        { kind: 'morph-add', definition: eyelidDefinitions.L, morph: { name: 'blink', weight: 0, offsets: blinkOffsets(eyelidDefinitions.L) } },
        { kind: 'morph-add', definition: eyelidDefinitions.R, morph: { name: 'blink', weight: 0, offsets: blinkOffsets(eyelidDefinitions.R) } },
    ])
    .document;
const leftOnly = closedLeft.edit([{ kind: 'morph-weight', definition: eyelidDefinitions.L, name: 'blink', weight: 1 }]).document;
const lidRestL = boundsOf(document.summary(), 'eyelid.L');
close(lidRestL.min[1] - boundsOf(leftOnly.summary(), 'eyelid.L').min[1], 26, 'the left lid drops by 26 mm', 1e-4);
assert.deepEqual(boundsOf(leftOnly.summary(), 'eyelid.R'), boundsOf(document.summary(), 'eyelid.R'), 'the right lid stays open');
assert.deepEqual(boundsOf(leftOnly.summary(), 'eye.R'), boundsOf(document.summary(), 'eye.R'), 'the right eyeball stays still');
const rightOnly = closedLeft.edit([{ kind: 'morph-weight', definition: eyelidDefinitions.R, name: 'blink', weight: 1 }]).document;
close(lidRestL.min[1] - boundsOf(rightOnly.summary(), 'eyelid.L').min[1], 0, 'the left lid stays open when only the right blinks', 1e-6);
close(boundsOf(document.summary(), 'eyelid.R').min[1] - boundsOf(rightOnly.summary(), 'eyelid.R').min[1], 26, 'the right lid drops', 1e-4);

const mouthVertices = document.vertices(mouthDef);
const mouthOffsets = mouthVertices
    .filter((vertex) => vertex.position[1] < 0)
    .map((vertex) => ({ vertex: vertex.id, offset: [0, -14, 0] as Vec3 }));
const mouthTop = mouthVertices.find((vertex) => vertex.position[1] > 0)!;
const mouthCorners = mouthVertices.filter((vertex) => vertex.position[1] > 0 && Math.abs(vertex.position[0]) > 30);
assert.equal(mouthCorners.length, 4, 'the four upper mouth corners carry the smile');
const smileOffsets = mouthCorners.map((vertex) => ({
    vertex: vertex.id,
    offset: [Math.sign(vertex.position[0]) * 5, 4, 1] as Vec3,
}));
const mouthKeyed = closedLeft
    .edit([
        { kind: 'morph-add', definition: mouthDef, morph: { name: 'open', weight: 0, offsets: mouthOffsets } },
        { kind: 'morph-add', definition: mouthDef, morph: { name: 'smile', weight: 0, offsets: smileOffsets } },
    ])
    .document;
const mouthRest = boundsOf(mouthKeyed.summary(), 'mouth');
const opened = mouthKeyed.edit([{ kind: 'morph-weight', definition: mouthDef, name: 'open', weight: 1 }]).document;
close(mouthRest.min[1] - boundsOf(opened.summary(), 'mouth').min[1], 14, 'the jaw drops 14 mm', 1e-4);
close(boundsOf(opened.summary(), 'mouth').max[1], mouthRest.max[1], 'the upper lip keeps its height', 1e-4);
const halfOpen = mouthKeyed.edit([{ kind: 'morph-weight', definition: mouthDef, name: 'open', weight: 0.5 }]).document;
close(mouthRest.min[1] - boundsOf(halfOpen.summary(), 'mouth').min[1], 7, 'half weight is half the drop', 1e-4);
const smiled = mouthKeyed.edit([{ kind: 'morph-weight', definition: mouthDef, name: 'smile', weight: 1 }]).document;
const mouthSmiled = boundsOf(smiled.summary(), 'mouth');
close(mouthSmiled.max[0] - mouthRest.max[0], 5, 'the smile widens the mouth', 1e-3);
close(mouthSmiled.max[1] - mouthRest.max[1], 4, 'the smile lifts the corners', 1e-3);
const composed = opened.edit([{ kind: 'morph-weight', definition: mouthDef, name: 'smile', weight: 1 }]).document;
const mouthComposed = boundsOf(composed.summary(), 'mouth');
close(mouthRest.min[1] - mouthComposed.min[1], 14, 'open and smile compose the lower lip drop', 1e-4);
close(mouthComposed.max[1] - mouthRest.max[1], 4, 'open and smile compose the corner lift', 1e-3);
const neutral = composed
    .edit([
        { kind: 'morph-weight', definition: mouthDef, name: 'open', weight: 0 },
        { kind: 'morph-weight', definition: mouthDef, name: 'smile', weight: 0 },
    ])
    .document;
assert.deepEqual(boundsOf(neutral.summary(), 'mouth'), mouthRest, 'neutral weights restore the mouth exactly');
assert.deepEqual(at(neutral.evaluate().objects.find((object) => object.name === 'mouth')!.vertices!, mouthTop.id), at(
    mouthKeyed.evaluate().objects.find((object) => object.name === 'mouth')!.vertices!,
    mouthTop.id,
), 'the upper lip vertex is bit-identical at neutral');

// Stable ids survive topology growth: extruding a face keeps old ids, so the
// keys keep pointing at the same corners and the new vertices stay unkeyed.
const grown = mouthKeyed.edit([{ kind: 'extrude', definition: mouthDef, point: [0, 12, 0], distance: 4 }]).document;
assert.ok(grown.summary().previews.find((preview) => preview.definition === mouthDef)!.vertices! > mouthVertices.length, 'the cage grew');
const grownSmiled = grown.edit([{ kind: 'morph-weight', definition: mouthDef, name: 'smile', weight: 1 }]).document;
close(boundsOf(grownSmiled.summary(), 'mouth').max[0] - boundsOf(grown.summary(), 'mouth').max[0], 5, 'the smile still reaches the original corners', 1e-3);
// Dropping a vertex a key still names is refused whole with a pointed error.
assert.throws(
    () => mouthKeyed.edit([{ kind: 'delete-vertices', definition: mouthDef, vertices: [mouthCorners[0]!.id] }]),
    /not alive|moves vertex/,
);
const afterRefused = mouthKeyed.summary();
assert.equal(afterRefused.previews.find((preview) => preview.definition === mouthDef)!.morphs, 2, 'both keys survive the refused delete');
// An unreferenced vertex of a plain patch can be deleted with its faces.
const patchDoc = document
    .edit([{ kind: 'add-boxy', name: 'patch', size: [10, 10, 10] }, { kind: 'place', name: 'patch', definition: 6 }])
    .document;
const deleted = patchDoc.edit([{ kind: 'delete-vertices', definition: 6, vertices: [0] }]).document;
assert.equal(deleted.summary().previews.find((preview) => preview.name === 'patch')!.faces, 3, 'deleting a corner removes its three faces');

// Save the document, reopen it, then change only the base nose vertex: the
// keys still act on the same ids and only the nose vertex moves.
const out = resolve(process.argv[2] ?? 'out');
mkdirSync(out, { recursive: true });
const reopened = Project.open(mouthKeyed.text);
const base = reopened.current();
assert.deepEqual(base.summary(), mouthKeyed.summary(), 'the saved document reopens identically');
assert.equal(base.summary().previews.find((preview) => preview.definition === mouthDef)!.morphs, 2);
const beforeNose = base.evaluate();
const changed = base.edit([{ kind: 'move-vertices', definition: face, vertices: [nose.id], delta: [0, 0, 9] }]).document;
const afterNose = changed.evaluate();
const beforeFace = beforeNose.objects.find((object) => object.name === 'face')!.vertices!;
const afterFace = afterNose.objects.find((object) => object.name === 'face')!.vertices!;
let changedVertices = 0;
for (const vertex of beforeFace) {
    const moved = afterFace.find((entry) => entry.id === vertex.id)!.position;
    if (distance(moved, vertex.position) > 1e-6) {
        changedVertices += 1;
        assert.equal(vertex.id, nose.id, 'only the nose vertex changes');
        close(moved[2] - vertex.position[2], 9, 'the nose grows nine millimetres', 1e-4);
    }
}
assert.equal(changedVertices, 1, 'editing the nose moves one base vertex');
const stillKeys = changed.edit([{ kind: 'morph-weight', definition: mouthDef, name: 'open', weight: 0.6 }]).document;
close(mouthRest.min[1] - boundsOf(stillKeys.summary(), 'mouth').min[1], 8.4, 'the key still drives the moved base cage', 1e-3);

// Lip line: the top of the mouth is the upper lip. Opening the jaw never moves
// it, smiling lifts its corners, and the keys still drive the moved base cage.
const mouthLine = (source: typeof mouthKeyed) => source.evaluate().objects.find((object) => object.name === 'mouth')!.vertices!;
const baseMouth = mouthLine(mouthKeyed);
assert.deepEqual(at(mouthLine(opened), mouthTop.id), at(baseMouth, mouthTop.id), 'the upper lip line holds under the open jaw');
for (const corner of mouthCorners) {
    const rest = at(baseMouth, corner.id);
    const lifted = at(mouthLine(smiled), corner.id);
    close(lifted[1] - rest[1], 4, `the smile lifts lip line corner ${corner.id}`, 1e-4);
    assert.deepEqual(at(mouthLine(composed), corner.id), lifted, 'opening the jaw leaves the lifted upper lip corner alone');
}

// Every picture and the OBJ below come from one saved revision: save the
// nose-edited document, reopen it, and derive the wink and composed shots from
// that reopened base.
const finalText = changed.text;
const savedPath = resolve(out, 'expression.json');
writeFileSync(savedPath, finalText);
const finalProject = Project.open(finalText);
const finalDoc = finalProject.current();
assert.deepEqual(finalDoc.summary(), changed.summary(), 'the exported revision reopens identically');
const finalWink = finalDoc.edit([{ kind: 'morph-weight', definition: eyelidDefinitions.L, name: 'blink', weight: 1 }]).document;
const finalComposed = finalDoc
    .edit([
        { kind: 'morph-weight', definition: mouthDef, name: 'open', weight: 1 },
        { kind: 'morph-weight', definition: mouthDef, name: 'smile', weight: 1 },
    ])
    .document;
assert.equal(finalDoc.revision, changed.revision);
assert.ok(finalWink.revision > finalDoc.revision && finalComposed.revision > finalDoc.revision);
// Eye closure: with the left lid shut, the lid covers the eyeball in x, y and z
// while the eyeball itself stays exactly where it was.
const closedLid = boundsOf(finalWink.summary(), 'eyelid.L');
const coveredEye = boundsOf(finalWink.summary(), 'eye.L');
assert.deepEqual(coveredEye, boundsOf(finalDoc.summary(), 'eye.L'), 'the eyeball stays still while the lid closes');
assert.ok(closedLid.min[1] <= coveredEye.min[1] + 1e-3 && closedLid.max[1] >= coveredEye.max[1] - 1e-3, `the shut lid spans the eye vertically: ${JSON.stringify(closedLid)} vs ${JSON.stringify(coveredEye)}`);
assert.ok(closedLid.min[0] <= coveredEye.min[0] + 1e-3 && closedLid.max[0] >= coveredEye.max[0] - 1e-3, 'the shut lid spans the eye horizontally');
assert.ok(closedLid.max[2] > coveredEye.max[2], `the shut lid sits in front of the eyeball: ${closedLid.max[2]} vs ${coveredEye.max[2]}`);
assert.deepEqual(boundsOf(finalWink.summary(), 'eyelid.R'), boundsOf(finalDoc.summary(), 'eyelid.R'), 'the right lid stays open');

// Head pictures at the same camera: rest, one eye closed, and jaw open + smile.
const camera: RenderCamera = { eye: [420, 70, 900], target: [0, 0, 0], projection: { kind: 'orthographic', verticalSize: 260 } };
interface RenderRecord {
    readonly file: string;
    readonly branch: string;
    readonly revision: number;
    readonly pass: RenderPass;
    readonly width: number;
    readonly height: number;
    readonly camera: RenderCamera;
    readonly action: string | null;
    readonly frame: number | null;
    readonly options: { readonly passes: readonly RenderPass[] };
}
const renders: RenderRecord[] = [];
const renderShots = (prefix: string, branch: string, source: typeof mouthKeyed, passes: readonly RenderPass[]) => {
    const options = { camera, width: 800, height: 800, passes } satisfies RenderOptions;
    const image = source.render(options);
    assert.equal(image.revision, source.revision, `${prefix}: the picture names its revision`);
    assert.ok(image.coveredPixels > 0, `${prefix} is in frame`);
    for (const pass of image.passes()) {
        const file = `${prefix}-${pass}.png`;
        writeFileSync(resolve(out, file), image.png(pass));
        renders.push({ file, branch, revision: source.revision, pass, width: image.width, height: image.height, camera, action: null, frame: null, options: { passes } });
    }
    return image;
};
renderShots('head-rest', 'final-rest', finalDoc, ['clay', 'wire']);
renderShots('head-wink', 'final-wink', finalWink, ['clay', 'wire']);
renderShots('head-composed', 'final-composed', finalComposed, ['clay', 'wire']);
renderShots('head-before-nose', 'before-nose', base, ['clay']);
const beforeAfterNose = renderShots('head-after-nose', 'after-nose', finalDoc, ['clay']);
const beforeNoseImage = base.render({ camera, width: 800, height: 800, passes: ['clay'] });
assert.notDeepEqual(beforeNoseImage.png('clay'), beforeAfterNose.png('clay'), 'the nose edit reaches the picture');
const objPath = resolve(out, 'expression.obj');
writeFileSync(objPath, finalDoc.exportObj({ name: 'expression' }));
const report = {
    example: '03-expression',
    native: build(),
    revisions: { saved: finalDoc.revision, wink: finalWink.revision, composed: finalComposed.revision, beforeNose: base.revision },
    measurements: {
        mouthCorners: mouthCorners.length,
        changedVertices,
        lidDropMm: lidRestL.min[1] - closedLid.min[1],
        eyeBounds: coveredEye,
        closedLidBounds: closedLid,
        lipLineTop: at(baseMouth, mouthTop.id),
    },
    renders,
    files: ['expression.json', 'expression.obj'],
};
writeFileSync(resolve(out, 'report.json'), JSON.stringify(report, null, 2));
assert.equal(renders.length, 8, 'rest, wink, composed, before and after nose');
reopened.close();
project.close();
finalProject.close();
console.log(JSON.stringify({ native: build(), mouthCorners: mouthCorners.length, changedVertices, revision: finalDoc.revision, renders: renders.map((entry) => entry.file), report: 'report.json' }, null, 2));
