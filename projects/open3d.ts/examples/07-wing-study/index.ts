import assert from 'node:assert/strict';
import { mkdirSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { DragonWing, Project } from '@wae/open-3d';

// The next-gate wing study: one reusable dragon wing module with a curved arm,
// three finger bones, a scalloped membrane sheet blending the five bones by
// inverse distance and a flare pose clip. The pictures compare the spread wing
// with the folded wing in the neutral gray material.
const project = Project.create();
const wing = project.model.place(DragonWing, {
    key: 'wing.L',
    params: { span: 460, chord: 150, side: 1 },
});
assert.equal(project.model.inspect('wing.L').definitionKey, 'creatures/dragon-wing');
const pose = { joints: project.current().summary() };
void pose;
const document = project.current();
const summary = document.summary();
assert.equal(summary.counts.joints, 5, 'one wing carries five bones');
const preview = (name) => {
    const found = summary.previews.find((entry) => entry.name === `wing.L/${name}`);
    assert.ok(found, `preview ${name}`);
    return found;
};
const membrane = preview('wing-membrane');
assert.equal(membrane.skinned, true, 'the membrane carries weights');
assert.equal(membrane.weightedVertices, membrane.vertices, 'every membrane vertex is bound');
const restCheck = document.check();
assert.equal(restCheck.ok, true, `rest wing is healthy: ${JSON.stringify(restCheck.findings)}`);
assert.equal(restCheck.weights.valid, true);
assert.ok(restCheck.weights.maxInfluences >= 2 && restCheck.weights.maxInfluences <= 4, 'the membrane blends at most four bones');
const membraneTopology = restCheck.topology.find((entry) => entry.name === 'wing.L/wing-membrane');
assert.ok(membraneTopology.boundaryEdges > 0 && membraneTopology.nonManifoldEdges === 0, 'the membrane is an open two-manifold sheet');

// A 12-frame fold: the arm folds at the elbow/wrist and the fingers curl
// together; the membrane blends every bone without tearing or flipping.
const fold = {
    name: 'fold',
    length: 12,
    loopMode: 'once' as const,
    tracks: [
        { joint: 'wing.L/wing-fore', keys: [{ at: 0, axis: [1, 0, 0] as [number, number, number], degrees: 0 }, { at: 12, axis: [1, 0, 0] as [number, number, number], degrees: 48 }] },
        { joint: 'wing.L/wing-hand', keys: [{ at: 0, axis: [0, 1, 0] as [number, number, number], degrees: 0 }, { at: 12, axis: [0, 1, 0] as [number, number, number], degrees: -30 }] },
        { joint: 'wing.L/wing-finger2', keys: [{ at: 0, axis: [0, 1, 0] as [number, number, number], degrees: 0 }, { at: 12, axis: [0, 1, 0] as [number, number, number], degrees: -38 }] },
        { joint: 'wing.L/wing-finger3', keys: [{ at: 0, axis: [0, 1, 0] as [number, number, number], degrees: 0 }, { at: 12, axis: [0, 1, 0] as [number, number, number], degrees: -46 }] },
    ],
};
const posed = document.edit([{ kind: 'clip-add', clip: fold }]).document;

const restEvaluation = posed.evaluate();
const foldedEvaluation = posed.evaluate({ clip: { name: 'fold', frame: 12 } });
const objectOf = (evaluation, name) => evaluation.objects.find((object) => object.name === name);
const travel = (name) => {
    const before = objectOf(restEvaluation, name).vertices;
    const after = objectOf(foldedEvaluation, name).vertices;
    return Math.max(
        ...before.map((vertex, index) =>
            Math.hypot(after[index].position[0] - vertex.position[0], after[index].position[1] - vertex.position[1], after[index].position[2] - vertex.position[2]),
        ),
    );
};
assert.ok(travel('wing.L/wing-membrane') > 20, `folding bends the membrane: ${travel('wing.L/wing-membrane')} mm`);
assert.ok(travel('wing.L/wing-finger3') > 30, 'the third finger curls');
// The root anchor does not drift while the elbow folds.
const rootVertex = objectOf(restEvaluation, 'wing.L/wing-membrane').vertices[0];
const rootAfter = objectOf(foldedEvaluation, 'wing.L/wing-membrane').vertices[0];
assert.ok(
    Math.hypot(rootAfter.position[0] - rootVertex.position[0], rootAfter.position[1] - rootVertex.position[1], rootAfter.position[2] - rootVertex.position[2]) < 1e-3,
    'the membrane root vertex stays fixed while folding',
);
const health = posed.check({
    clip: { name: 'fold', frame: 12 },
    anchors: [{ name: 'root', object: 'wing.L/wing-membrane', vertex: rootVertex.id }],
    restToleranceMm: 0.01,
});
assert.equal(health.ok, true, `the folded wing stays healthy: ${JSON.stringify(health.findings)}`);
assert.equal(health.strain.flippedFaces, 0, 'no membrane face flips during the fold');
assert.equal(health.strain.degenerateFaces, 0, 'no membrane face collapses');
assert.ok(health.strain.maxStretch > 1.005 && health.strain.maxStretch < 1.8, `fold strain stays bounded: ${health.strain.maxStretch}`);
assert.ok(health.anchors[0].displacementMm < 1e-3, `root anchor drift: ${health.anchors[0].displacementMm}`);

const out = resolve(process.argv[2] ?? 'out');
mkdirSync(out, { recursive: true });
const wrote: string[] = [];
const camera = { eye: [120, 260, 760], target: [230, 6, -120] as readonly [number, number, number], projection: { kind: 'orthographic' as const, verticalSize: 560 } };
for (const frame of [0, 6, 12]) {
    const image = posed.render({ camera, width: 900, height: 760, passes: ['clay', 'wire', 'material'], clip: { name: 'fold', frame } });
    assert.ok(image.coveredPixels > 0, `frame ${frame} is in frame`);
    for (const pass of image.passes()) {
        const file = resolve(out, `wing-${String(frame).padStart(2, '0')}-${pass}.png`);
        writeFileSync(file, image.png(pass));
        wrote.push(file);
    }
}
const reportPath = resolve(out, 'wing-strain.json');
writeFileSync(reportPath, JSON.stringify({ clip: 'fold', fps: 24, frame: 12, strain: health.strain, anchors: health.anchors }, null, 2));
wrote.push(reportPath);
const glbPath = resolve(out, 'wing-study.glb');
writeFileSync(glbPath, posed.exportGlb({ generator: 'open3d-dragon-wing-study', clips: ['fold'], fps: 24 }));
const glbBytes = posed.exportGlb({ generator: 'open3d-dragon-wing-study', clips: ['fold'], fps: 24 });
const objPath = resolve(out, 'wing-study.obj');
writeFileSync(objPath, posed.exportObj({ name: 'wing-study' }));
project.close();
console.log(JSON.stringify({ objects: summary.objects.length, membraneVertices: membrane.vertices, glbBytes: glbBytes.length, healthStrain: health.strain, wrote }, null, 2));
