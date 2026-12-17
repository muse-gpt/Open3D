import assert from 'node:assert/strict';
import { mkdirSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { inflateSync } from 'node:zlib';
import {
    build,
    ModelDocument,
    Project,
    type Bounds,
    type Command,
    type RenderCamera,
    type RenderOptions,
    type RenderPass,
    type Vec3,
} from '@wae/open-3d';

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

/** Decoded pixels of one 8-bit PNG, enough to compare two renders independently. */
interface Pixels {
    width: number;
    height: number;
    channels: number;
    data: Buffer;
}

function decodePng(bytes: Uint8Array): Pixels {
    const buffer = Buffer.from(bytes);
    assert.equal(buffer.subarray(0, 8).toString('hex'), '89504e470d0a1a0a', 'png signature');
    let offset = 8;
    let width = 0;
    let height = 0;
    let colorType = 0;
    const chunks: Buffer[] = [];
    while (offset + 8 <= buffer.length) {
        const length = buffer.readUInt32BE(offset);
        const type = buffer.toString('ascii', offset + 4, offset + 8);
        const body = buffer.subarray(offset + 8, offset + 8 + length);
        if (type === 'IHDR') {
            width = body.readUInt32BE(0);
            height = body.readUInt32BE(4);
            assert.equal(body[8], 8, 'the renderer writes eight-bit samples');
            colorType = body[9] ?? 0;
        }
        else if (type === 'IDAT') {
            chunks.push(body);
        }
        else if (type === 'IEND') {
            break;
        }
        offset += 12 + length;
    }
    const channels = colorType === 0 ? 1 : colorType === 2 ? 3 : colorType === 4 ? 2 : colorType === 6 ? 4 : 0;
    assert.ok(channels > 0, `unexpected png colour type ${colorType}`);
    const raw = inflateSync(Buffer.concat(chunks));
    const stride = width * channels;
    const data = Buffer.alloc(stride * height);
    let previous = Buffer.alloc(stride);
    for (let y = 0; y < height; y += 1) {
        const start = y * (stride + 1);
        const filter = raw[start] ?? 0;
        const current = Buffer.alloc(stride);
        for (let x = 0; x < stride; x += 1) {
            const left = x >= channels ? (current[x - channels] ?? 0) : 0;
            const up = previous[x] ?? 0;
            const upLeft = x >= channels ? (previous[x - channels] ?? 0) : 0;
            let value = raw[start + 1 + x] ?? 0;
            if (filter === 1) value = (value + left) & 0xff;
            else if (filter === 2) value = (value + up) & 0xff;
            else if (filter === 3) value = (value + ((left + up) >> 1)) & 0xff;
            else if (filter === 4) {
                const p = left + up - upLeft;
                const pa = Math.abs(p - left);
                const pb = Math.abs(p - up);
                const pc = Math.abs(p - upLeft);
                value = (value + (pa <= pb && pa <= pc ? left : pb <= pc ? up : upLeft)) & 0xff;
            }
            current[x] = value;
        }
        current.copy(data, y * stride);
        previous = current;
    }
    return { width, height, channels, data };
}

/** Number of pixels whose colour differs between two same-sized images. */
function differingPixels(a: Pixels, b: Pixels): number {
    assert.equal(a.width, b.width, 'same width');
    assert.equal(a.height, b.height, 'same height');
    assert.equal(a.channels, b.channels, 'same channels');
    let count = 0;
    for (let offset = 0; offset < a.data.length; offset += a.channels) {
        for (let channel = 0; channel < a.channels; channel += 1) {
            if (a.data[offset + channel] !== b.data[offset + channel]) {
                count += 1;
                break;
            }
        }
    }
    return count;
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
    built.results.flatMap((result) => (result.kind === 'add-material' ? [result.slot] : [])),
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
const bevelled = document.edit([{
    kind: 'modifier-add',
    definition: 1,
    modifier: { kind: 'bevel', edges: [[4, 5], [5, 6], [6, 7], [7, 4]], width: 4, segments: 1 },
}]);
assert.deepEqual(bevelled.changed.definitions, [{ id: 1, kind: 'changed', reasons: ['modifiers'], name: 'lid' }]);
assert.deepEqual(bevelled.changed.affected, [1, 2], 'adding the shared bevel refreshes both lids');
document = bevelled.document;
const lidPreview = () => document.summary().previews.find((preview) => preview.name === 'lid')!;
assert.ok(lidPreview().modifiers === 1 && lidPreview().evaluatedFaces > 0, 'the lid carries one modifier layer');
const areaAt6 = document.diagnose({ definition: 1 }).meshes[0].surfaceArea;
const boundsAt6 = document.summary().objects.map((object) => object.worldBounds);

// Close, reopen, then branch from the same saved revision: one branch only
// widens the shared bevel (closed), the other also swings the main lid open.
const saved = document.text;
const savedRevision = document.revision;
writeFileSync(resolve(out, 'hinge.json'), saved);
project.close();
const reopened = Project.open(saved);
const baseSummary = reopened.current().summary();
assert.equal(baseSummary.revision, savedRevision);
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
assert.deepEqual(moved.changed.objects, [{ id: 1, kind: 'changed', reasons: ['transform'], name: 'lid' }]);
assert.deepEqual(moved.changed.affected, [1], 'only the swung lid refreshes');
const hingeSummary = moved.document.summary();
const spareBefore = boundsAt6[2];
assert.deepEqual(hingeSummary.objects[2].worldBounds, spareBefore, 'the spare lid keeps its exact bounds');
const opened = reopened.edit([{ kind: 'world-point', object: 1, point: [0, 0, 200] }]);
assert.equal(opened.results[0].kind, 'world-point');
close(opened.results[0].point, [0, 200, 0], 'the lid front edge swings to (0,200,0)', 1e-3);
const hingePivot = moved.document.edit([{ kind: 'world-point', object: 1, point: [0, 0, 0] }]);
close(hingePivot.results[0].point, [0, 0, 0], 'the hinge pivot never drifts');
const sparePoint = moved.document.edit([{ kind: 'world-point', object: 2, point: [0, 0, 200] }]);
close(sparePoint.results[0].point, [420, 0, 200], 'the spare lid front edge stays put');
// The open lid no longer overlaps the closed body footprint in y.
const openBounds = hingeSummary.objects[1].worldBounds;
assert.ok(openBounds.min[1] >= -1 && openBounds.max[1] >= 199, `the lid stands up: ${JSON.stringify(openBounds)}`);

// Change the shared bevel width on each branch: the closed branch never opened
// the lid, the open branch rotated it first, so the two pictures must differ.
const widerBevel: Command = {
    kind: 'modifier-update',
    definition: 1,
    index: 0,
    modifier: { kind: 'bevel', edges: [[4, 5], [5, 6], [6, 7], [7, 4]], width: 8, segments: 1 },
};
const closedBranch = Project.open(saved);
const closedUpdate = closedBranch.edit([widerBevel]);
assert.deepEqual(closedUpdate.changed.definitions, [{ id: 1, kind: 'changed', reasons: ['modifiers'], name: 'lid' }]);
assert.deepEqual(closedUpdate.changed.affected, [1, 2], 'widening the shared bevel refreshes both lids');
const updatedClosed = closedUpdate.document;
const openBranch = Project.open(saved);
const openTurn = openBranch.edit([negativeQuarter]);
assert.deepEqual(openTurn.changed.objects, [{ id: 1, kind: 'changed', reasons: ['transform'], name: 'lid' }]);
const openUpdate = openBranch.edit([widerBevel]);
assert.deepEqual(openUpdate.changed.affected, [1, 2]);
const updatedOpen = openUpdate.document;
const areaAt10 = updatedClosed.diagnose({ definition: 1 }).meshes[0].surfaceArea;
assert.notEqual(areaAt10, areaAt6, 'a wider shared chamfer reaches the evaluated lid');
const updatedSummary = updatedClosed.summary();
const openSummary = updatedOpen.summary();
assert.equal(updatedSummary.objects[1].definition, updatedSummary.objects[2].definition, 'both lids still reference one definition');
assert.ok(updatedSummary.previews.every((preview) => preview.stackOk), 'the updated stack still evaluates');
assert.ok(openSummary.previews.every((preview) => preview.stackOk), 'the open stack still evaluates');
assert.deepEqual(
    updatedSummary.previews.map((preview) => ({ name: preview.name, seams: preview.seams, uvCorners: preview.uvCorners, modifiers: preview.modifiers })),
    openSummary.previews.map((preview) => ({ name: preview.name, seams: preview.seams, uvCorners: preview.uvCorners, modifiers: preview.modifiers })),
    'both branches share one set of definitions, seams and modifiers',
);
const closedLidBounds = updatedSummary.objects[1].worldBounds;
const openLidBounds = openSummary.objects[1].worldBounds;
assert.ok(closedLidBounds.max[1] <= 21 && closedLidBounds.min[1] >= -1, `the closed lid lies on the body: ${JSON.stringify(closedLidBounds)}`);
assert.ok(openLidBounds.max[1] >= 199 && openLidBounds.min[1] >= -1, `the open lid stands up: ${JSON.stringify(openLidBounds)}`);
assert.ok(closedLidBounds.max[1] < openLidBounds.max[1] - 150, 'closed and open are different states, not one state named twice');
assert.deepEqual(updatedSummary.objects[2].worldBounds, openSummary.objects[2].worldBounds, 'the spare lid matches in both branches');
assert.deepEqual(updatedSummary.objects[2].worldBounds, spareBefore, 'widening the bevel keeps the spare placed');

// Export: OBJ of the merged scene plus one static orthographic pair of pictures.
const objClosed = updatedClosed.exportObj({});
const objOpen = updatedOpen.exportObj({});
for (const [label, obj] of [['closed', objClosed], ['open', objOpen]] as const) {
    assert.ok(obj.includes('usemtl lacquer') && obj.includes('usemtl brass'), `${label}: both materials reach the OBJ`);
}
assert.notEqual(objClosed, objOpen, 'the two branches bake different placement transforms');
const glbClosed = updatedClosed.exportGlb({ generator: 'open3d-hinge-prop' });
const glbOpen = updatedOpen.exportGlb({ generator: 'open3d-hinge-prop' });
for (const [label, glb] of [['closed', glbClosed], ['open', glbOpen]] as const) {
    assert.equal(Buffer.from(glb.subarray(0, 4)).toString('ascii'), 'glTF', `${label}: binary glTF magic`);
}
assert.notEqual(Buffer.compare(Buffer.from(glbClosed), Buffer.from(glbOpen)), 0, 'closed and open export different nodes');
writeFileSync(resolve(out, 'hinge.glb'), glbClosed);
writeFileSync(resolve(out, 'hinge-open.glb'), glbOpen);
writeFileSync(resolve(out, 'hinge.obj'), objClosed);

const camera: RenderCamera = { eye: [600, 300, 600], target: [60, 30, 60], projection: { kind: 'orthographic', verticalSize: 520 } };
const renderOptions = { camera, width: 800, height: 600, passes: ['clay', 'wire', 'material'] as const } satisfies RenderOptions;
interface RenderRecord {
    readonly file: string;
    readonly branch: 'closed' | 'open';
    readonly revision: number;
    readonly pass: RenderPass;
    readonly width: number;
    readonly height: number;
    readonly camera: RenderCamera;
    readonly clip: null;
    readonly frame: null;
    readonly options: { readonly passes: readonly RenderPass[] };
}
const renders: RenderRecord[] = [];
const decoded = new Map<string, Pixels>();
for (const [branch, source] of [['closed', updatedClosed], ['open', updatedOpen]] as const) {
    const image = source.render(renderOptions);
    assert.equal(image.revision, source.revision, `${branch}: the picture names the revision it drew`);
    assert.ok(image.coveredPixels > 0, `${branch}: the prop is in frame`);
    for (const pass of image.passes()) {
        const bytes = image.png(pass);
        const file = `hinge-${branch}-${pass}.png`;
        writeFileSync(resolve(out, file), bytes);
        decoded.set(`${branch}:${pass}`, decodePng(bytes));
        renders.push({
            file,
            branch,
            revision: source.revision,
            pass,
            width: renderOptions.width,
            height: renderOptions.height,
            camera,
            clip: null,
            frame: null,
            options: { passes: renderOptions.passes },
        });
    }
}
// Independent pixel evidence: the closed and open pictures must not collapse
// into the same image on any pass.
const pixelDiffs: Record<string, number> = {};
for (const pass of renderOptions.passes) {
    const changed = differingPixels(decoded.get(`closed:${pass}`)!, decoded.get(`open:${pass}`)!);
    pixelDiffs[pass] = changed;
    assert.ok(changed > 500, `${pass}: closed and open differ in at least 500 pixels, got ${changed}`);
}

const report = {
    example: '01-hinge',
    native: build(),
    revisions: { saved: savedRevision, closed: updatedClosed.revision, open: updatedOpen.revision },
    branches: {
        closed: { base: savedRevision, commands: ['modifier-update'], revision: updatedClosed.revision },
        open: { base: savedRevision, commands: ['transform-object', 'modifier-update'], revision: updatedOpen.revision },
    },
    measurements: {
        areaAt6,
        areaAt10,
        closedLidBounds,
        openLidBounds,
        spareBounds: updatedSummary.objects[2].worldBounds as Bounds,
    },
    renders,
    pixelDiffs,
    files: [
        { file: 'hinge.json', branch: 'saved', revision: savedRevision },
        { file: 'hinge.obj', branch: 'closed', revision: updatedClosed.revision },
        { file: 'hinge.glb', branch: 'closed', revision: updatedClosed.revision },
        { file: 'hinge-open.glb', branch: 'open', revision: updatedOpen.revision },
    ],
};
writeFileSync(resolve(out, 'report.json'), JSON.stringify(report, null, 2));
assert.equal(renders.length, 6, 'two branches times three passes');
assert.ok(renders.every((entry) => entry.revision > 0 && entry.camera.eye.length === 3));

// A final clean document opens the saved bytes again without the session
// history, and a stale base is refused whole.
const fresh = ModelDocument.open(saved);
assert.equal(fresh.revision, baseSummary.revision);
assert.deepEqual(fresh.summary().counts, baseSummary.counts);
const stale = Project.open(saved);
assert.throws(() => stale.edit([{ kind: 'modifier-update', definition: 1, index: 0, modifier: { kind: 'bevel', edges: [[4, 5]], width: 2 } }], { base: 0 }), /stale_revision/);
stale.close();
reopened.close();
closedBranch.close();
openBranch.close();

console.log(JSON.stringify({
    native: build(),
    objects: baseSummary.counts.objects,
    lidAreaThin: areaAt6,
    lidAreaWide: areaAt10,
    lidBounds: updatedSummary.objects.map((object) => ({ name: object.name, bounds: object.worldBounds as Bounds })),
    pixelDiffs,
    renders,
    report: 'report.json',
}, null, 2));
