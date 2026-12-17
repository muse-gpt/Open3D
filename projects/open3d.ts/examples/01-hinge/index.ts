import assert from 'node:assert/strict';
import { mkdirSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { build, ModelDocument, Project, type Bounds, type Command, type MaterialResult, type Vec3 } from '@wae/open-3d';

const distance = (a: Vec3, b: Vec3) => Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]);
const close = (actual: Vec3, expected: Vec3, message: string, tolerance = 1e-3) => {
    assert.ok(distance(actual, expected) <= tolerance, `${message}: ${actual.join(',')} vs ${expected.join(',')}`);
};

/** The lid mesh in its own space: hinge at the origin, front edge at z = 200. */
function lidMesh(): { positions: Vec3[]; faces: number[][] } {
    const positions: Vec3[] = [
        [-150, 0, 0], [150, 0, 0], [150, 20, 0], [-150, 20, 0],
        [-150, 0, 200], [150, 0, 200], [150, 20, 200], [-150, 20, 200],
    ];
    const faces = [
        [4, 5, 6, 7], // front +Z
        [0, 3, 2, 1], // back -Z
        [0, 1, 5, 4], // bottom -Y
        [3, 7, 6, 2], // top +Y
        [0, 4, 7, 3], // left -X
        [1, 2, 6, 5], // right +X
    ];
    return { positions, faces };
}

const out = resolve(process.argv[2] ?? 'out');
mkdirSync(out, { recursive: true });

const lid = lidMesh();
const project = Project.create();
const built = project.edit([
    // The body hangs below the hinge line: top face at y = 0, the hinge along z = 0.
    { kind: 'add-boxy', name: 'body', size: [300, 120, 200] },
    { kind: 'place', name: 'body', definition: 0, transform: { translation: [0, -60, 100] } },
    { kind: 'add-mesh', name: 'lid', positions: lid.positions, faces: lid.faces },
    { kind: 'place', name: 'lid', definition: 1 },
    // A second instance of the same lid definition, parked beside the box.
    { kind: 'place', name: 'lid-spare', definition: 1, transform: { translation: [420, 0, 0] } },
    { kind: 'add-material', name: 'lacquer', color: '#7c5a3c' },
    { kind: 'add-material', name: 'brass', color: '#cc9933' },
] satisfies Command[]);
assert.deepEqual(
    built.results.filter((result, index) => index >= 5).map((result) => (result as MaterialResult).slot),
    [1, 2],
    'two material slots are added beside the neutral default',
);
let document = built.document;
assert.deepEqual(
    document.summary().objects.map((object) => [object.id, object.name, object.definition]),
    [[0, 'body', 0], [1, 'lid', 1], [2, 'lid-spare', 1]],
    'two placements share the lid definition',
);

// Carve the inner cavity by pushing the top face 40 mm into the box, then make
// the lid a chamfered shared definition: both instances follow every update.
const carved = document.edit([{ kind: 'extrude', definition: 0, point: [0, 60, 0], distance: -40 }]);
document = carved.document;
const bodyBox = document.diagnose({ definition: 0 }).meshes[0].bounds;
assert.equal(bodyBox.min[1], -60, 'the cavity stays inside the body height');
assert.equal(bodyBox.max[1], 60);
assert.equal(bodyBox.max[2], 100);
const bodyPreview = document.summary().previews.find((preview) => preview.name === 'body');
assert.ok(bodyPreview && bodyPreview.faces === 10, `the pocket adds four walls around the original top face: ${bodyPreview?.faces}`);

// Two materials on the two definitions, addressed by face selections.
const painted = document.edit([
    { kind: 'assign-material', definition: 0, by: { kind: 'bounds', min: [-160, -61, -101], max: [160, 61, 101] }, slot: 1 },
    { kind: 'assign-material', definition: 1, by: { kind: 'bounds', min: [-160, -1, -1], max: [160, 21, 201] }, slot: 2 },
]);
document = painted.document;
assert.equal(painted.results[0].faces?.length, 10, 'every body face takes the lacquer slot');
assert.equal(painted.results[1].faces?.length, 6, 'every lid face takes the brass slot');

// UV seams on both definitions: cut every edge, unwrap and keep the seams.
for (const definition of [0, 1]) {
    const mark: Command = definition === 0
        ? { kind: 'mark-seams', definition, edgesOf: { kind: 'group', name: '+y' } }
        : { kind: 'mark-seams', definition, edges: [[4, 5], [5, 6], [6, 7], [7, 4]] };
    document = document.edit([mark]).document;
    document = document.edit([{ kind: 'unwrap', definition, resolution: 128 }]).document;
}
const beforeSeams = document.summary().previews.map((preview) => ({ name: preview.name, seams: preview.seams, uvCorners: preview.uvCorners }));
assert.ok(beforeSeams.every((entry) => entry.seams > 0 && entry.uvCorners > 0), `both definitions carry seams and uvs: ${JSON.stringify(beforeSeams)}`);

// Shared bevel modifier: one layer on the lid definition and both placements update.
document = document.edit([{
    kind: 'modifier-add',
    definition: 1,
    modifier: { kind: 'bevel', edges: [[4, 5], [5, 6], [6, 7], [7, 4]], width: 4, segments: 1 },
}]).document;
const lidPreview = () => document.summary().previews.find((preview) => preview.name === 'lid')!;
assert.ok(lidPreview().modifiers === 1 && lidPreview().evaluatedFaces > 0, 'the lid carries one modifier layer');
const areaAt6 = document.diagnose({ definition: 1 }).meshes[0].surfaceArea;
const boundsAt6 = document.summary().objects.map((object) => object.worldBounds);

// Close, reopen, then move only one lid about the hinge.
const saved = document.text;
writeFileSync(resolve(out, 'hinge.json'), saved);
project.close();
const reopened = Project.open(saved);
const baseSummary = reopened.current().summary();
assert.deepEqual(baseSummary.objects.map((object) => object.name), ['body', 'lid', 'lid-spare']);
assert.equal(baseSummary.counts.materials, 3, 'the two added slots survive the round trip');
assert.deepEqual(
    baseSummary.previews.map((preview) => ({ name: preview.name, seams: preview.seams, uvCorners: preview.uvCorners })),
    beforeSeams,
    'seams and uvs survive the round trip',
);

// Hinge check: pivot stays at the origin; local front edge (0,0,200) turns -90
// degrees about +X to (0,200,0), and the spare lid does not move.
const negativeQuarter: Command = { kind: 'transform-object', object: 1, transform: { rotation: [-Math.SQRT1_2, 0, 0, Math.SQRT1_2] } };
const moved = reopened.edit([negativeQuarter]);
const hingeSummary = moved.document.summary();
const spareBefore = boundsAt6[2];
assert.deepEqual(hingeSummary.objects[2].worldBounds, spareBefore, 'the spare lid keeps its exact bounds');
const opened = reopened.edit([{ kind: 'world-point', object: 1, point: [0, 0, 200] }]);
close(opened.results[0].point, [0, 200, 0], 'the lid front edge swings to (0,200,0)', 1e-3);
const hingePivot = moved.document.edit([{ kind: 'world-point', object: 1, point: [0, 0, 0] }]);
close(hingePivot.results[0].point, [0, 0, 0], 'the hinge pivot never drifts');
const sparePoint = moved.document.edit([{ kind: 'world-point', object: 2, point: [0, 0, 200] }]);
close(sparePoint.results[0].point, [420, 0, 200], 'the spare lid front edge stays put');
// The open lid no longer overlaps the closed body footprint in y.
const openBounds = hingeSummary.objects[1].worldBounds;
assert.ok(openBounds.min[1] >= -1 && openBounds.max[1] >= 199, `the lid stands up: ${JSON.stringify(openBounds)}`);

// Change the shared bevel width on the reopened project: both placements point
// at the same definition, and the evaluated surface changes once for both.
const widerBevel: Command = {
    kind: 'modifier-update',
    definition: 1,
    index: 0,
    modifier: { kind: 'bevel', edges: [[4, 5], [5, 6], [6, 7], [7, 4]], width: 8, segments: 1 },
};
const updatedClosed = reopened.edit([widerBevel]).document;
const updatedOpen = moved.document.edit([widerBevel]).document;
const areaAt10 = updatedClosed.diagnose({ definition: 1 }).meshes[0].surfaceArea;
assert.notEqual(areaAt10, areaAt6, 'a wider shared chamfer reaches the evaluated lid');
const updatedSummary = updatedClosed.summary();
assert.equal(updatedSummary.objects[1].definition, updatedSummary.objects[2].definition, 'both lids still reference one definition');
assert.ok(updatedSummary.previews.every((preview) => preview.stackOk), 'the updated stack still evaluates');

// Export: OBJ of the merged scene plus one static orthographic pair of pictures.
const obj = updatedClosed.exportObj({});
assert.ok(obj.includes('usemtl lacquer') && obj.includes('usemtl brass'), 'both materials reach the OBJ');
const glb = updatedClosed.exportGlb({ generator: 'open3d-hinge-prop' });
writeFileSync(resolve(out, 'hinge.glb'), glb);
assert.equal(glb.subarray(0, 4).toString('ascii'), 'glTF');

const camera = { eye: [600, 300, 600], target: [60, 30, 60] as Vec3, projection: { kind: 'orthographic' as const, verticalSize: 520 } };
const views: [string, ModelDocument][] = [['closed', updatedClosed], ['open', updatedOpen]];
const wrote: string[] = [];
for (const [name, source] of views) {
    const image = source.render({
        camera,
        width: 800,
        height: 600,
        passes: ['clay', 'wire', 'material'],
    });
    assert.ok(image.coveredPixels > 0, `${name}: the prop is in frame`);
    for (const pass of image.passes()) {
        const file = resolve(out, `hinge-${name}-${pass}.png`);
        writeFileSync(file, image.png(pass));
        wrote.push(file);
    }
}
const objPath = resolve(out, 'hinge.obj');
writeFileSync(objPath, obj);
wrote.push(objPath);

// A final clean document opens the saved bytes again without the session
// history, and a stale base is refused whole.
const fresh = ModelDocument.open(saved);
assert.equal(fresh.revision, baseSummary.revision);
assert.deepEqual(fresh.summary().counts, baseSummary.counts);
const stale = Project.open(saved);
assert.throws(() => stale.edit([{ kind: 'modifier-update', definition: 1, index: 0, modifier: { kind: 'bevel', edges: [[4, 5]], width: 2 } }], { base: 0 }), /stale_revision/);
stale.close();
reopened.close();

console.log(JSON.stringify({
    native: build(),
    objects: baseSummary.counts.objects,
    lidAreaThin: areaAt6,
    lidAreaWide: areaAt10,
    lidBounds: updatedSummary.objects.map((object) => ({ name: object.name, bounds: object.worldBounds as Bounds })),
    renders: wrote,
}, null, 2));
