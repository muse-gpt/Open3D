import assert from 'node:assert/strict';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { build, Project, type DocumentSummary, type Vec3 } from '@wae/open-3d';
import { buildBlockout, type BlockoutOptions } from './character-blockout.model.ts';

function sample(options: BlockoutOptions = {}) {
    const { project, joints } = buildBlockout(options);
    const summary = project.current().summary();
    const bytes = project.save();
    project.close();
    return { summary, joints, bytes };
}

function bounds(summary: DocumentSummary, name: string) {
    const part = summary.objects.find((object) => object.name === name);
    assert.ok(part, name);
    return part.worldBounds;
}

const base = sample();
assert.equal(base.summary.counts.visibleObjects, 43);
const out = resolve(process.argv[2] ?? 'out');
mkdirSync(out, { recursive: true });
const path = resolve(out, 'character-blockout.json');
writeFileSync(path, base.bytes);
const reopened = Project.open(readFileSync(path, 'utf8'));
assert.deepEqual(reopened.current().summary(), base.summary);
reopened.close();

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

// Review pictures: one revision, one orthographic scale, the same ground plane.
// The first batch is a proportion study, so the clay pass is the deliverable and
// the wire pass is the evidence behind it.
const project = Project.open(readFileSync(path, 'utf8'));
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
project.close();

console.log(JSON.stringify({ path, native: build(), objects: base.summary.counts.visibleObjects,
    revision: base.summary.revision, worldBoundsMm: base.summary.worldBounds,
    wingSpanMm: [span(base.summary), span(wide.summary)], roundTrip: true, renders: wrote }, null, 2));
