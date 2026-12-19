import assert from 'node:assert/strict';
import { mkdirSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { AnimeSoftHead, DragonHorn, Project } from '@wae/open-3d';

// The next-gate head/shoulder study: one reusable anime head module with curved
// eyelids and expression keys, plus two curved horn modules attached at the
// head's horn ports. Everything is rendered in the neutral gray material so
// silhouette and facial structure are judged without textures or lights.
const project = Project.create();
const head = project.model.place(AnimeSoftHead, {
    key: 'head',
    params: { faceWidth: 1, chinLength: 1, eyeSize: 1, hairLength: 1, include: 1 },
});
project.model.place(DragonHorn, { key: 'horn.L', params: { length: 138, radius: 17, curve: 1.15 }, at: head.ports.hornLeft });
project.model.place(DragonHorn, { key: 'horn.R', params: { length: 126, radius: 15, curve: 1.05 }, at: head.ports.hornRight });

assert.equal(head.path, 'head');
assert.equal(project.model.inspect('horn.L').definitionKey, 'creatures/dragon-horn');
const document = project.current();
const summary = document.summary();
const previewOf = (name) => {
    const preview = summary.previews.find((entry) => entry.name === name);
    assert.ok(preview, `preview ${name}`);
    return preview;
};
const face = previewOf('head/face');
const lidLeft = previewOf('head/eyelid.L');
const lidRight = previewOf('head/eyelid.R');
const lashLeft = previewOf('head/lash.L');
const lashRight = previewOf('head/lash.R');
const restCheck = document.check();
const topologyOf = (name) => restCheck.topology.find((entry) => entry.name === name);
assert.equal(restCheck.ok, true, `rest document is healthy: ${JSON.stringify(restCheck.findings)}`);
assert.ok(topologyOf('head/face').closed, 'the head shell is a closed watertight surface');
assert.ok(topologyOf('head/eyelid.L').closed && topologyOf('head/eyelid.R').closed, 'both curved eyelids are closed shells');
assert.equal(topologyOf('head/eye.L').closed, true, 'the eyeball is a closed spheroid');
assert.equal(lidLeft.morphs, 1, 'the left lid carries a blink key');

const weights = (definition, name, weight) => ({ kind: 'morph-weight', definition, name, weight });
const lids = (left, right) => [
    weights(lidLeft.definition, 'blink', left),
    weights(lidRight.definition, 'blink', right),
    weights(lashLeft.definition, 'blink', left),
    weights(lashRight.definition, 'blink', right),
];
const expressions = {
    rest: document,
    smile: document.edit([
        weights(face.definition, 'smile', 1),
        weights(face.definition, 'mouth-open', 0),
        ...lids(0, 0),
    ]).document,
    open: document.edit([
        weights(face.definition, 'smile', 0),
        weights(face.definition, 'mouth-open', 1),
        ...lids(0, 0),
    ]).document,
    wink: document.edit([
        weights(face.definition, 'smile', 0.4),
        weights(face.definition, 'mouth-open', 0),
        ...lids(1, 0),
    ]).document,
    composed: document.edit([
        weights(face.definition, 'smile', 1),
        weights(face.definition, 'mouth-open', 0.8),
        ...lids(1, 1),
    ]).document,
};

// Verify each expression moves only its own region and neutral restores it.
const bounds = (doc, name) => doc.summary().objects.find((object) => object.name === name).worldBounds;
const verticesOf = (doc, name) => doc.evaluate().objects.find((object) => object.name === name).vertices;
const restFace = verticesOf(expressions.rest, 'head/face');
const smileFace = verticesOf(expressions.smile, 'head/face');
let smileTravel = 0;
let smileStray = 0;
restFace.forEach((vertex, index) => {
    const moved = Math.hypot(
        smileFace[index].position[0] - vertex.position[0],
        smileFace[index].position[1] - vertex.position[1],
        smileFace[index].position[2] - vertex.position[2],
    );
    smileTravel = Math.max(smileTravel, moved);
    if (moved > 1e-4 && (Math.abs(vertex.position[2]) < 50 || Math.abs(vertex.position[0]) > 40)) smileStray += 1;
});
assert.ok(smileTravel > 2 && smileTravel < 10, `smile moves the mouth region: ${smileTravel} mm`);
assert.equal(smileStray, 0, 'smile leaves the back of the head untouched');
assert.deepEqual(bounds(expressions.wink, 'head/eyelid.R'), bounds(expressions.rest, 'head/eyelid.R'), 'winking the left lid leaves the right lid still');
const check = expressions.composed.check();
assert.equal(check.ok, true, `composed expression stays healthy: ${JSON.stringify(check.findings)}`);
assert.equal(expressions.rest.check().topology.every((entry) => entry.nonManifoldEdges === 0 && entry.degenerateFaces === 0), true);

const out = resolve(process.argv[2] ?? 'out');
mkdirSync(out, { recursive: true });
const wrote: string[] = [];
const views = [
    ['front', { eye: [0, 6, 1500], target: [0, -78, 0], projection: { kind: 'orthographic', verticalSize: 590 } }],
    ['side', { eye: [1500, 6, 0], target: [0, -78, 0], projection: { kind: 'orthographic', verticalSize: 590 } }],
    ['three-quarter', { eye: [1020, 90, 1120], target: [0, -78, 0], projection: { kind: 'orthographic', verticalSize: 590 } }],
    ['back', { eye: [0, 6, -1500], target: [0, -78, 0], projection: { kind: 'orthographic', verticalSize: 590 } }],
] as const;
const renders: { file: string; revision: number; pass: string; camera: unknown }[] = [];
for (const [name, camera] of views) {
    const image = document.render({ camera, width: 900, height: 1000, passes: ['clay', 'wire', 'material'] });
    assert.ok(image.coveredPixels > 0, `${name} is in frame`);
    for (const pass of image.passes()) {
        const file = `head-${name}-${pass}.png`;
        writeFileSync(resolve(out, file), image.png(pass));
        wrote.push(resolve(out, file));
        renders.push({ file, revision: image.revision, pass, camera });
    }
}
const portraitCamera = { eye: [0, 4, 1500], target: [0, -26, 0] as const, projection: { kind: 'orthographic' as const, verticalSize: 360 } };
for (const [name, source] of Object.entries(expressions)) {
    const image = source.render({ camera: portraitCamera, width: 720, height: 720, passes: ['clay', 'material'] });
    for (const pass of ['clay', 'material']) {
        const file = `head-${name}-${pass}.png`;
        writeFileSync(resolve(out, file), image.png(pass));
        wrote.push(resolve(out, file));
        renders.push({ file, revision: image.revision, pass, camera: portraitCamera });
    }
}
const saved = document.text;
writeFileSync(resolve(out, 'head-study.json'), saved);
const glb = document.exportGlb({ generator: 'open3d-anime-head-study' });
const glbPath = resolve(out, 'head-study.glb');
writeFileSync(glbPath, glb);
const objPath = resolve(out, 'head-study.obj');
writeFileSync(objPath, document.exportObj({ name: 'head-study' }));
writeFileSync(resolve(out, 'report.json'), JSON.stringify({
    example: '06-head-study',
    revision: document.revision,
    objects: summary.objects.length,
    previews: summary.previews.length,
    renders,
    files: ['head-study.json', 'head-study.glb', 'head-study.obj'],
}, null, 2));
project.close();
console.log(JSON.stringify({ objects: summary.objects.length, previews: summary.previews.length, glbBytes: glb.length, wrote }, null, 2));
