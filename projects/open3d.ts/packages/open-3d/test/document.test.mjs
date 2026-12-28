/**
 * The modelling chain through the published package: create, place, edit the
 * shared definition, move one placement, measure, export and re-open.
 */
import assert from 'node:assert/strict';
import test from 'node:test';
import { deflateSync, inflateSync } from 'node:zlib';

import {
    AnimeFacePresetB,
    AnimeHairBob,
    AnimeHairLong,
    AnimeHairPresetBob,
    AnimeScenePresetStudio,
    AnimeScenePresetValley,
    AnimeSoftHead,
    ModelDocument,
    PRESET_SCHEMA,
    Project,
    applyPreset,
    capturePreset,
    composeQuaternions,
    createDocument,
    defineModel,
    param,
    parsePreset,
    quaternionFromAxisAngle,
    serializePreset,
} from '../dist/index.js';

test('hair cards use the local scalp definition and reject stale bindings atomically', () => {
    const project = Project.create();
    project.edit([{ kind: 'add-boxy', name: 'unrelated', size: [10, 20, 30] }]);
    const scalp = { kind: 'add-mesh', name: 'scalp', positions: [[0, 0, 0], [100, 0, 0], [0, 80, 0]], faces: [[0, 1, 2]] };
    const card = {
        kind: 'add-hair-card', name: 'fringe', definition: 0, face: 0, triangle: [0, 1, 2], barycentric: [0.2, 0.3, 0.5],
        guide: [[0, 12, 0], [0, 32, 0], [0, 60, 0]], widthAxis: [1, 0, 0], widths: [10, 2], twistDegrees: 0, steps: 8,
    };
    const patch = defineModel({
        key: 'test/rooted-fringe',
        build(m) {
            const { results } = m.edit([scalp, card, { kind: 'place', name: 'card', definition: 1 }]);
            assert.equal(results[1].kind, 'add-hair-card');
            assert.equal(results[1].preview.uvCorners, 48);
            assert.equal(results[1].definition, 1);
            return {};
        },
    });
    project.placeModel(patch, { key: 'sample' });
    const saved = project.save();
    const reopened = Project.open(Buffer.from(saved).toString('utf8'));
    const summary = reopened.current().summary();
    assert.equal(summary.objects[0].definition, 2);
    assert.equal(summary.previews[2].uvCorners, 48);
    assert.ok(Math.abs(summary.objects[0].worldBounds.min[0] - 25) < 1e-4);
    assert.ok(Math.abs(summary.objects[0].worldBounds.max[1] - 100) < 1e-4);
    assert.throws(() => reopened.edit([scalp, { ...card, name: 'bad', definition: 1, triangle: [2, 1, 0] }]), /scalp triangle/);
    assert.deepEqual(reopened.save(), saved);
});

/** A document with one 100 mm crate placed at the origin. */
function crate() {
    const document = createDocument();
    const { document: placed, results } = document.edit([
        { kind: 'add-boxy', name: 'crate', size: [100, 100, 100] },
        { kind: 'place', name: 'crate-a', definition: 0 },
    ]);
    assert.equal(results[0].definition, 0);
    assert.equal(results[1].object, 0);
    return placed;
}

test('a batch returns ids and millimetre bounds', () => {
    const document = createDocument();
    const { document: placed, results } = document.edit([
        { kind: 'add-boxy', name: 'crate', size: [100, 100, 100] },
        { kind: 'place', name: 'crate-a', definition: 0 },
        { kind: 'place', name: 'crate-b', definition: 0, transform: { translation: [300, 0, 0] } },
    ]);
    assert.deepEqual(results[0].preview.bounds, { min: [-50, -50, -50], max: [50, 50, 50] });
    assert.deepEqual(results[2].worldBounds, { min: [250, -50, -50], max: [350, 50, 50] });
    const summary = placed.summary();
    assert.equal(summary.schema, 'open-3d.doc/v0');
    assert.equal(summary.counts.definitions, 1, 'both placements draw one definition');
    assert.equal(summary.counts.objects, 2);
    assert.equal(summary.counts.vertices, 8, 'the eight vertices are authored once');
    assert.deepEqual(summary.worldBounds.min, [-50, -50, -50]);
    assert.deepEqual(summary.worldBounds.max, [350, 50, 50]);
});

test('editing the shared definition reaches every placement', () => {
    const document = crate().edit([{ kind: 'place', name: 'crate-b', definition: 0, transform: { translation: [300, 0, 0] } }]).document;
    const { document: raised } = document.edit([{ kind: 'extrude', definition: 0, point: [0, 50, 0], distance: 40 }]);
    for (const object of raised.summary().objects) {
        assert.equal(object.worldBounds.max[1], 90, `${object.name} follows the shared definition`);
    }
});

test('moving one placement leaves the other alone', () => {
    const document = crate().edit([{ kind: 'place', name: 'crate-b', definition: 0, transform: { translation: [300, 0, 0] } }]).document;
    const untouched = document.summary().objects[1].worldBounds;
    const { document: moved, results } = document.edit([{ kind: 'transform-object', object: 0, transform: { translation: [0, 0, 150] } }]);
    assert.equal(results[0].worldBounds.min[2], 100);
    assert.deepEqual(moved.summary().objects[1].worldBounds, untouched, 'the untouched placement is unchanged');
});

test('a hinged placement lands on hand-computed bounds', () => {
    const document = createDocument();
    const { results } = document.edit([
        { kind: 'add-boxy', name: 'lid', size: [100, 100, 100] },
        {
            kind: 'place',
            name: 'lid',
            definition: 0,
            transform: { rotation: [0.70710677, 0, 0, 0.70710677], pivot: [0, -50, 50] },
        },
    ]);
    const bounds = results[1].worldBounds;
    assert.ok(Math.abs(bounds.min[1] + 50) < 1e-3, JSON.stringify(bounds));
    assert.ok(Math.abs(bounds.max[1] - 50) < 1e-3, 'the lid stands upright');
    assert.ok(Math.abs(bounds.min[2] - 50) < 1e-3, 'it stops on the hinge plane');
    assert.ok(Math.abs(bounds.max[2] - 150) < 1e-3, 'it rises 100 mm');
});

test('a closed crate measures closed with its area and outward volume', () => {
    const report = crate().diagnose();
    assert.equal(report.closed, true);
    const mesh = report.meshes[0];
    assert.equal(mesh.boundaryEdges.length, 0);
    assert.ok(Math.abs(mesh.surfaceArea - 60_000) < 1e-3, 'six 100 mm faces');
    assert.ok(Math.abs(mesh.signedVolume - 1_000_000) < 1, 'positive winding is outward');
});

test('OBJ export writes millimetres and the same bytes twice', () => {
    const document = crate();
    const obj = document.exportObj({ definition: 0, name: 'crate' });
    assert.ok(obj.startsWith('o crate\n'), obj);
    assert.equal(obj.split('\n').filter((line) => line.startsWith('v ')).length, 8);
    assert.equal(obj.split('\n').filter((line) => line.startsWith('f ')).length, 6);
    assert.ok(obj.includes('v -50.000000'), obj);
    assert.equal(obj, document.exportObj({ definition: 0, name: 'crate' }));
});

test('the merged export bakes each placement into its own copy', () => {
    const document = crate().edit([{ kind: 'place', name: 'crate-b', definition: 0, transform: { translation: [300, 0, 0] } }]).document;
    const obj = document.exportObj();
    assert.equal(obj.split('\n').filter((line) => line.startsWith('v ')).length, 16);
    assert.ok(obj.includes('v 350.000000'), 'the far placement is baked in');
});

test('a material slot reaches the export as a usemtl group', () => {
    const { document, results } = crate().edit([{ kind: 'add-material', name: 'brass', color: '#cc9933' }]);
    assert.equal(results[0].slot, 1, 'the neutral slot keeps index zero');
    const { document: assigned } = document.edit([{ kind: 'assign-material', definition: 0, point: [0, 50, 0], slot: 1 }]);
    assert.ok(assigned.exportObj({ definition: 0 }).includes('usemtl brass'));
});

test('a rejected batch throws and the previous document still works', () => {
    const document = crate();
    assert.throws(
        () => document.edit([{ kind: 'extrude', definition: 0, point: [0, 900, 0], distance: 5 }]),
        /invalid_input/,
        'a point off the mesh is refused with the core error code',
    );
    assert.throws(() => document.edit([{ kind: 'add-boxy', name: 'x', size: [1, 1, 1], sizeUnit: 'metre' }]), /sizeUnit/);
    assert.equal(document.summary().counts.definitions, 1);
});

test('a batch carries a complete change set and changesSince agrees', () => {
    const before = crate().edit([{ kind: 'place', name: 'crate-b', definition: 0, transform: { translation: [300, 0, 0] } }]).document;
    const added = before.edit([{
        kind: 'modifier-add',
        definition: 0,
        modifier: { kind: 'bevel', edges: [[3, 7], [7, 6], [6, 2], [2, 3]], width: 5, segments: 1 },
    }]);
    assert.deepEqual(added.changed.definitions, [{ id: 0, kind: 'changed', reasons: ['modifiers'], name: 'crate' }]);
    assert.deepEqual(added.changed.objects, []);
    assert.deepEqual(added.changed.affected, [0, 1], 'both placements draw the bevelled definition');
    assert.deepEqual(added.document.changesSince(before), added.changed, 'the standalone diff is the same set');

    const moved = added.document.edit([{ kind: 'transform-object', object: 1, transform: { translation: [0, 200, 0] } }]);
    assert.deepEqual(moved.changed.definitions, []);
    assert.deepEqual(moved.changed.objects, [{ id: 1, kind: 'changed', reasons: ['transform'], name: 'crate-b' }]);
    assert.deepEqual(moved.changed.affected, [1]);
    assert.deepEqual(moved.document.changesSince(added.document), moved.changed);

    // Baking the bevel changes topology: the delta names added ids and kept corners.
    const baked = added.document.edit([{ kind: 'modifier-apply', definition: 0, index: 0 }]);
    const change = baked.changed.definitions[0];
    assert.deepEqual(change.reasons, ['geometry', 'topology', 'modifiers']);
    assert.deepEqual(change.topology.vertices, { before: 8, after: 12, kept: 8, added: [8, 9, 10, 11], removed: [] });
    assert.deepEqual(change.topology.faces, { before: 6, after: 10, kept: 6, added: [6, 7, 8, 9], removed: [] });
    assert.deepEqual(baked.changed.affected, [0, 1]);

    // An aborted signal stops the batch before any command runs.
    const controller = new AbortController();
    controller.abort();
    assert.throws(() => before.edit([{ kind: 'add-boxy', name: 'lid', size: [10, 10, 10] }], { signal: controller.signal }), /cancelled/);
    assert.equal(before.revision, 2, 'the cancelled batch leaves the revision where it was');
});

test('a saved document re-opens and keeps growing ids', () => {
    const document = crate();
    const reopened = ModelDocument.open(document.text);
    assert.equal(reopened.summary().counts.definitions, 1);
    const { document: grown, results } = reopened.edit([{ kind: 'add-boxy', name: 'lid', size: [100, 20, 100] }]);
    assert.equal(results[0].definition, 1, 'a re-opened document never reuses an id');
    assert.equal(grown.summary().counts.faces, 12);
});

test('a box offers its six sides and a named region round-trips', () => {
    const document = crate();
    const { document: selected, results } = document.edit([
        { kind: 'select-faces', definition: 0, by: { kind: 'group', name: '+y' } },
    ]);
    assert.deepEqual(results[0].faces, [4], '+y is the fifth face the box declares');
    assert.deepEqual(selected.summary().previews[0].groups.length, 6, 'all six sides are named');

    const { document: grouped, results: named } = selected.edit([
        { kind: 'group-faces', definition: 0, name: 'lid', by: { kind: 'ids', ids: [4] } },
    ]);
    assert.equal(named[0].name, 'lid');
    assert.ok(named[0].preview.groups.includes('lid'), 'the preview lists the new region');

    const { document: byBounds, results: picked } = grouped.edit([
        { kind: 'select-faces', definition: 0, by: { kind: 'bounds', min: [-60, 40, -60], max: [60, 60, 60] } },
    ]);
    assert.deepEqual(picked[0].faces, [4], 'a box around the top picks the top side');
    const { document: removed, results: gone } = byBounds.edit([
        { kind: 'ungroup-faces', definition: 0, name: 'lid' },
    ]);
    assert.equal(gone[0].removed, true);
    assert.throws(
        () => removed.edit([{ kind: 'select-faces', definition: 0, by: { kind: 'group', name: 'lid' } }]),
        /no face group/,
    );
});

test('a rim bevel chamfers the top four edges and stays inside the box', () => {
    const document = crate();
    const { document: beveled, results } = document.edit([
        { kind: 'bevel', definition: 0, width: 5, edgesOf: { kind: 'group', name: '+y' } },
    ]);
    assert.equal(results[0].edges, 4, 'the top rim has four edges');
    assert.equal(results[0].preview.faces, 10, 'six faces and four strips');
    assert.deepEqual(results[0].preview.bounds.max, [50, 50, 50], 'a chamfer never grows the box');
    assert.equal(beveled.diagnose({ definition: 0 }).closed, true, 'the chamfer stays a closed body');
    assert.ok(beveled.diagnose({ definition: 0 }).meshes[0].surfaceArea < 60_000, 'a chamfer removes area');
    assert.throws(
        () => beveled.edit([{ kind: 'bevel', definition: 0, width: 2, segments: 2, edgesOf: { kind: 'group', name: '+y' } }]),
        /rounded bevel/,
        'a multi-segment bevel is refused instead of pretending',
    );
});

test('a hinge swing maps a local point through the placement', () => {
    const document = crate();
    const quarter = -Math.PI / 4;
    const { document: placed, results } = document.edit([
        { kind: 'place', name: 'lid', definition: 0, transform: { rotation: [Math.sin(quarter), 0, 0, Math.cos(quarter)] } },
    ]);
    assert.equal(results[0].object, 1, 'the crate already owns object 0');
    const { results: swung } = placed.edit([{ kind: 'world-point', object: 1, point: [0, 0, 200] }]);
    const [x, y, z] = swung[0].point;
    assert.ok(Math.abs(x) < 1e-3, `the front edge stays on the axis: ${swung[0].point}`);
    assert.ok(Math.abs(y - 200) < 1e-3, `a -90 degree turn about +X lifts it: ${swung[0].point}`);
    assert.ok(Math.abs(z) < 1e-3, `it lands on the hinge plane: ${swung[0].point}`);
    const { results: still } = placed.edit([{ kind: 'world-point', object: 0, point: [0, 0, 200] }]);
    assert.ok(Math.abs(still[0].point[1]) < 1e-3, `the unrotated placement stays flat: ${still[0].point}`);
});

test('every accepted batch moves the revision once', () => {
    const empty = createDocument();
    assert.equal(empty.revision, 0, 'a fresh document has not been edited yet');
    const one = empty.edit([{ kind: 'add-boxy', name: 'crate', size: [10, 10, 10] }]);
    assert.equal(one.document.revision, 1);
    assert.equal(one.document.summary().revision, 1, 'the saved revision is the one the batch produced');
    const two = one.document.edit([{ kind: 'place', name: 'a', definition: 0 }]);
    assert.equal(two.document.revision, 2);
    assert.equal(ModelDocument.open(two.document.text).revision, 2, 're-opening keeps the revision');
});

test('an edit based on an old revision is refused as stale', () => {
    const document = crate();
    assert.equal(document.revision, 1);
    assert.throws(
        () => document.edit([{ kind: 'add-boxy', name: 'lid', size: [10, 10, 10] }], { base: 0 }),
        /stale_revision/,
        'a base the document has moved past is refused',
    );
    assert.equal(document.summary().counts.definitions, 1, 'the refused batch changed nothing');
    const { document: accepted } = document.edit([{ kind: 'add-boxy', name: 'lid', size: [10, 10, 10] }], { base: 1 });
    assert.equal(accepted.revision, 2);
    assert.equal(accepted.summary().counts.definitions, 2);
});

test('a lofted tube arrives closed and a bridge refuses uneven rings', () => {
    const empty = createDocument();
    const { document } = empty.edit([
        {
            kind: 'loft',
            name: 'trunk',
            sections: [
                [[-10, 0, -10], [-10, 0, 10], [10, 0, 10], [10, 0, -10]],
                [[-12, 50, -12], [-12, 50, 12], [12, 50, 12], [12, 50, -12]],
                [[-8, 100, -8], [-8, 100, 8], [8, 100, 8], [8, 100, -8]],
            ],
        },
    ]);
    assert.equal(document.summary().previews[0].faces, 10, 'eight bands and two caps');
    assert.equal(document.diagnose().closed, true, 'a capped loft is a closed body');
    assert.throws(
        () => document.edit([{ kind: 'bridge', definition: 0, a: [0, 1, 2, 3], b: [4, 5, 6] }]),
        /same length/,
        'rings of different lengths are refused',
    );
});

test('a seam and an unwrap produce texture coordinates the export carries', () => {
    const empty = createDocument();
    const { document } = empty.edit([
        {
            kind: 'add-mesh',
            name: 'plane',
            positions: [[0, 0, 0], [10, 0, 0], [20, 0, 0], [20, 10, 0], [10, 10, 0], [0, 10, 0]],
            faces: [[0, 1, 4, 5], [1, 2, 3, 4]],
        },
    ]);
    const { document: cut, results: seam } = document.edit([{ kind: 'mark-seams', definition: 0, edges: [[1, 4]] }]);
    assert.equal(seam[0].seams, 1);
    assert.equal(seam[0].preview.seams, 1, 'the preview reports the seam');
    const { document: unwrapped, results: unwrap } = cut.edit([
        { kind: 'unwrap', definition: 0, padding: 2, resolution: 64 },
    ]);
    assert.equal(unwrap[0].islands, 2, 'the seam splits the plane');
    assert.deepEqual(unwrap[0].missing, []);
    assert.equal(unwrap[0].overlapCells, 0);
    assert.deepEqual(unwrap[0].flipped, []);
    assert.equal(unwrap[0].preview.uvCorners, 8, 'two quads with four corners each');
    const obj = unwrapped.exportObj({ definition: 0 });
    assert.equal(obj.split('\n').filter((line) => line.startsWith('vt ')).length, 8);
    assert.ok(
        obj.split('\n').filter((line) => line.startsWith('f ')).every((line) => line.split(' ').slice(1).every((token) => token.includes('/'))),
        'every face corner references a texture index',
    );
    assert.throws(
        () => unwrapped.edit([{ kind: 'set-uvs', definition: 0, samples: [{ face: 9, corner: 0, uv: [0, 0] }] }]),
        /no face/,
        'a sample on a missing face is refused',
    );
    const { results: cleared } = unwrapped.edit([{ kind: 'clear-uvs', definition: 0 }]);
    assert.equal(cleared[0].preview.uvCorners, 0);
});

test('a modifier stack stays beside the cage and the export follows it', () => {
    const { document } = crate().edit([{ kind: 'modifier-add', definition: 0, modifier: { kind: 'subdivide', levels: 1 } }]);
    const preview = document.summary().previews[0];
    assert.equal(preview.faces, 6, 'the cage keeps six faces');
    assert.equal(preview.evaluatedFaces, 24, 'the evaluated mesh has twenty-four');
    assert.equal(preview.modifiers, 1);
    assert.equal(preview.stackOk, true);
    const evaluated = document.exportObj({ definition: 0 });
    assert.equal(evaluated.split('\n').filter((line) => line.startsWith('f ')).length, 24);
    const control = document.exportObj({ definition: 0, stage: 'control' });
    assert.equal(control.split('\n').filter((line) => line.startsWith('f ')).length, 6);
    assert.equal(document.diagnose().meshes[0].stage, 'evaluated');
    assert.equal(document.diagnose({ stage: 'control' }).meshes[0].stage, 'control');
    const { document: baked, results } = document.edit([{ kind: 'modifier-apply', definition: 0, index: 0 }]);
    assert.equal(results[0].modifiers, 0);
    assert.equal(baked.summary().previews[0].faces, 24, 'the cage is now the evaluated mesh');
    const { results: removed } = document.edit([{ kind: 'modifier-remove', definition: 0, index: 0 }]);
    assert.equal(removed[0].removed, 'subdivide');
    assert.throws(
        () => document.edit([{ kind: 'modifier-add', definition: 0, modifier: { kind: 'subdivide', levels: 4 } }]),
        /levels/,
        'four levels is more than this build allows',
    );
    assert.equal(document.summary().previews[0].modifiers, 1, 'the refused layer was not kept');
});

test('a glb carries every placement and writes metre positions', () => {
    const { document } = crate().edit([
        { kind: 'place', name: 'crate-b', definition: 0, transform: { translation: [1000, 0, 0] } },
    ]);
    const glb = document.exportGlb({ generator: 'open3d-test' });
    assert.equal(glb.subarray(0, 4).toString('ascii'), 'glTF');
    assert.equal(glb.readUInt32LE(4), 2);
    assert.equal(glb.readUInt32LE(8), glb.length);
    const jsonLength = glb.readUInt32LE(12);
    const json = JSON.parse(glb.subarray(20, 20 + jsonLength).toString('utf8'));
    assert.equal(json.asset.version, '2.0');
    assert.equal(json.asset.generator, 'open3d-test');
    assert.equal(json.nodes.length, 2, 'one node per placement');
    assert.equal(json.nodes[1].translation[0], 1, 'the second placement is one metre away');
    assert.equal(json.nodes[0].translation[0], 0);
    assert.deepEqual(json.nodes[0].scale, [1, 1, 1], 'a placement is TRS so an animation can move it');
    assert.equal(json.nodes[0].matrix, undefined, 'a node never carries a matrix');
    assert.equal(json.meshes[0].primitives[0].mode, 4);
    assert.throws(() => createDocument().exportGlb(), /no visible placement/, 'an empty scene is refused');
});

test('a definition binds weights to every vertex by stable id', () => {
    const document = crate();
    const ids = document.vertices(0).map((vertex) => vertex.id);
    assert.equal(ids.length, 8, 'a crate has eight corners');
    const weights = ids.map((vertex, index) => ({ vertex, influences: [{ joint: index < 4 ? 0 : 1, weight: 1 }] }));
    const { document: bound, results } = document.edit([{ kind: 'set-weights', definition: 0, weights }]);
    assert.equal(results[0].weighted, 8);
    assert.equal(results[0].preview.skinned, true);
    assert.equal(results[0].preview.weightedVertices, 8);
    // A binding that misses a vertex is refused and the document keeps its state.
    assert.throws(
        () => bound.edit([{ kind: 'set-weights', definition: 0, weights: weights.slice(1) }]),
        /no weights/,
        'the binding has to cover every vertex',
    );
    const cleared = bound.edit([{ kind: 'clear-weights', definition: 0 }]).results[0];
    assert.equal(cleared.preview.skinned, false);
    assert.equal(cleared.preview.weightedVertices, 0);
});

test('a posed render deforms a bound crate for the picture alone', () => {
    const document = crate();
    const placed = document.edit([{ kind: 'place', name: 'crate', definition: 0 }]).document;
    const weights = placed
        .vertices(0)
        .map((vertex) => ({ vertex: vertex.id, influences: [{ joint: 0, weight: 1 }] }));
    const bound = placed.edit([{ kind: 'set-weights', definition: 0, weights }]).document;
    const camera = { eye: [0, 0, 5000], target: [0, 0, 0], projection: { kind: 'orthographic', verticalSize: 2000 } };
    const pose = {
        joints: [{ name: 'spine', head: [0, 0, 0], tail: [0, 100, 0], up: [0, 0, 1] }],
        rotations: [{ joint: 'spine', axis: [0, 0, 1], degrees: 30 }],
    };
    const rest = bound.render({ camera, width: 64, height: 64, passes: ['clay'] });
    const posed = bound.render({ camera, width: 64, height: 64, passes: ['clay'], pose });
    assert.notEqual(posed.png('clay').toString('hex'), rest.png('clay').toString('hex'), 'the pose reaches the pixels');
    assert.equal(posed.revision, rest.revision, 'a picture is never an edit');
    const again = bound.render({ camera, width: 64, height: 64, passes: ['clay'] });
    assert.equal(again.png('clay').toString('hex'), rest.png('clay').toString('hex'), 'an unposed picture is repeatable');
});

test('a weights pass reads the joint a host asks for', () => {
    const document = crate();
    const weights = document
        .vertices(0)
        .map((vertex) => ({ vertex: vertex.id, influences: [{ joint: 0, weight: 1 }] }));
    const bound = document.edit([{ kind: 'set-weights', definition: 0, weights }]).document;
    const camera = { eye: [0, 0, 5000], target: [0, 0, 0], projection: { kind: 'orthographic', verticalSize: 2000 } };
    const image = bound.render({ camera, width: 64, height: 64, passes: ['weights', 'clay'], weightJoint: 0 });
    assert.ok(image.passes().includes('weights'));
    assert.notEqual(image.png('weights').toString('hex'), image.png('clay').toString('hex'), 'a bound body lights the map');
    const unbound = document.render({ camera, width: 64, height: 64, passes: ['weights'] });
    assert.equal(unbound.png('weights').length > 0, true, 'an unskinned body still answers a picture');
});

test('a weight brush blends a second joint into a bound crate', () => {
    const document = crate();
    const corner = document.vertices(0)[0];
    const weights = document
        .vertices(0)
        .map((vertex) => ({ vertex: vertex.id, influences: [{ joint: 0, weight: 1 }] }));
    const bound = document.edit([{ kind: 'set-weights', definition: 0, weights }]).document;
    const camera = { eye: [0, 0, 5000], target: [0, 0, 0], projection: { kind: 'orthographic', verticalSize: 2000 } };
    const before = bound.render({ camera, width: 64, height: 64, passes: ['weights'], weightJoint: 1 });
    const { document: painted, results } = bound.edit([
        { kind: 'paint-weights', definition: 0, joint: 1, point: corner.position, radius: 120, weight: 1 },
    ]);
    assert.ok(results[0].painted > 0, 'the near corners take the second joint');
    const after = painted.render({ camera, width: 64, height: 64, passes: ['weights'], weightJoint: 1 });
    assert.notEqual(after.png('weights').toString('hex'), before.png('weights').toString('hex'), 'the stroke reaches the map');
    assert.throws(() => crate().edit([{ kind: 'paint-weights', definition: 0, joint: 1, point: [0, 0, 0], radius: 50, weight: 1 }]), /no weights/);
});

test('a shape key reshapes the evaluated mesh by its weight', () => {
    const document = crate();
    const top = document.vertices(0).filter((vertex) => vertex.position[1] > 0);
    assert.equal(top.length, 4, 'the crate has four top corners');
    const offsets = top.map((vertex) => ({ vertex: vertex.id, offset: [0, 40, 0] }));
    const boundsOf = (doc) => doc.diagnose({ definition: 0 }).meshes[0].bounds;
    const raised = document.edit([{ kind: 'morph-add', definition: 0, morph: { name: 'taller', weight: 1, offsets } }]).document;
    assert.equal(raised.summary().previews[0].morphs, 1);
    assert.equal(boundsOf(raised).max[1], 90, 'weight one lifts the top by 40 mm');
    const half = raised.edit([{ kind: 'morph-weight', definition: 0, name: 'taller', weight: 0.5 }]).document;
    assert.equal(boundsOf(half).max[1], 70, 'half the weight is half the lift');
    const removed = half.edit([{ kind: 'morph-remove', definition: 0, name: 'taller' }]).document;
    assert.equal(boundsOf(removed).max[1], 50, 'removing the key restores the cage');
    assert.throws(() => raised.edit([{ kind: 'morph-add', definition: 0, morph: { name: 'taller', offsets: [] } }]), /already has a morph/);
});

test('a shape key reaches the GLB as a morph target over a neutral base', () => {
    const document = crate();
    const placed = document.edit([{ kind: 'place', name: 'crate', definition: 0 }]).document;
    const top = placed.vertices(0).filter((vertex) => vertex.position[1] > 0);
    const offsets = top.map((vertex) => ({ vertex: vertex.id, offset: [0, 40, 0] }));
    const keyed = placed
        .edit([{ kind: 'morph-add', definition: 0, morph: { name: 'taller', weight: 1, offsets } }])
        .document;
    const glb = keyed.exportGlb({ generator: 'open3d-morph' });
    const json = JSON.parse(glb.subarray(20, 20 + glb.readUInt32LE(12)).toString('utf8'));
    const mesh = json.meshes[0];
    const primitive = mesh.primitives[0];
    assert.equal(mesh.weights.length, 1, 'the authored weight is written beside the targets');
    assert.equal(mesh.weights[0], 1);
    assert.equal(primitive.targets.length, 1, 'one key, one target');
    const target = primitive.targets[0];
    assert.ok(target.POSITION >= 0 && target.NORMAL >= 0, 'position and normal deltas are both written');
    // The base positions must be the neutral cage: the delta is what lifts a corner.
    const readFloats = (accessor) => {
        const entry = json.accessors[accessor];
        const view = json.bufferViews[entry.bufferView];
        const start = 20 + glb.readUInt32LE(12) + 8 + view.byteOffset;
        return Array.from({ length: entry.count * 3 }, (_, index) => glb.readFloatLE(start + index * 4));
    };
    const base = readFloats(primitive.attributes.POSITION);
    assert.ok(Math.abs(Math.max(...base.filter((_, index) => index % 3 === 1)) - 0.05) < 1e-6, 'the base stays at the cage height in metres');
    const deltas = readFloats(target.POSITION);
    const lifted = deltas.filter((_, index) => index % 3 === 1 && Math.abs(deltas[index] - 0.04) < 1e-6).length;
    assert.equal(lifted, 12, 'the top face and the top edges of the four sides lift: ' + lifted);
    // A definition whose stack changes topology exports without targets.
    const subdivided = keyed.edit([{ kind: 'modifier-add', definition: 0, modifier: { kind: 'subdivide', levels: 1 } }]).document;
    const plain = subdivided.exportGlb();
    const plainJson = JSON.parse(plain.subarray(20, 20 + plain.readUInt32LE(12)).toString('utf8'));
    assert.equal(plainJson.meshes[0].primitives[0].targets, undefined, 'no deltas over a subdivided cage');
});

test('a document skeleton bounds the weights and reaches the GLB as a skin', () => {
    const document = crate();
    const placed = document.edit([{ kind: 'place', name: 'crate', definition: 0 }]).document;
    const joints = [
        { name: 'root', head: [0, 0, 0], tail: [0, 50, 0], up: [0, 0, 1] },
        { name: 'top', parent: 'root', head: [0, 50, 0], tail: [0, 100, 0], up: [0, 0, 1] },
    ];
    const { document: rigged, results } = placed.edit([{ kind: 'skeleton-set', joints }]);
    assert.equal(results[0].joints, 2);
    assert.deepEqual(results[0].records.map((record) => record.name), ['root', 'top'], 'the records come back');
    assert.equal(rigged.summary().counts.joints, 2);
    // A binding that names a joint outside the skeleton is refused.
    const ids = rigged.vertices(0).map((vertex) => vertex.id);
    const outside = ids.map((vertex) => ({ vertex, influences: [{ joint: 7, weight: 1 }] }));
    assert.throws(() => rigged.edit([{ kind: 'set-weights', definition: 0, weights: outside }]), /joint 7 of 2/);
    const bound = rigged
        .edit([{ kind: 'set-weights', definition: 0, weights: ids.map((id) => ({ vertex: id, influences: [{ joint: 1, weight: 1 }] })) }]).document;
    // The skeleton cannot leave while the binding still names it.
    assert.throws(() => bound.edit([{ kind: 'skeleton-clear' }]), /still carries weights/);
    // In the file the same skeleton is a skin with inverse bind matrices.
    const glb = bound.exportGlb();
    const json = JSON.parse(glb.subarray(20, 20 + glb.readUInt32LE(12)).toString('utf8'));
    assert.equal(json.skins.length, 2, 'one skin per skinned placement');
    assert.deepEqual(json.skins[0].joints, [0, 1], 'one node per joint, in skeleton order');
    assert.equal(json.skins[0].skeleton, 0, 'the root joint is the skeleton root');
    const skinnedNodes = json.nodes.filter((candidate) => candidate.mesh !== undefined);
    assert.deepEqual(skinnedNodes.map((candidate) => candidate.skin), [0, 1], 'each placement names its own skin');
    assert.ok(skinnedNodes.every((candidate) => candidate.translation === undefined && candidate.rotation === undefined && candidate.scale === undefined), 'a skinned node keeps no local transform');
    const attributes = json.meshes[0].primitives[0].attributes;
    assert.ok(attributes.JOINTS_0 >= 0 && attributes.WEIGHTS_0 >= 0, 'the primitive carries the binding');
    const clear = bound.edit([{ kind: 'clear-weights', definition: 0 }, { kind: 'skeleton-clear' }]).document;
    assert.equal(clear.summary().counts.joints, 0);
});

test('a clip is baked into the GLB as an animation channel', () => {
    const document = crate();
    const placed = document.edit([{ kind: 'place', name: 'crate', definition: 0 }]).document;
    const joints = [{ name: 'root', head: [0, 0, 0], tail: [0, 50, 0], up: [0, 0, 1] }];
    const rigged = placed.edit([{ kind: 'skeleton-set', joints }]).document;
    const ids = rigged.vertices(0).map((vertex) => vertex.id);
    const bound = rigged
        .edit([{ kind: 'set-weights', definition: 0, weights: ids.map((vertex) => ({ vertex, influences: [{ joint: 0, weight: 1 }] })) }]).document;
    const clip = {
        name: 'wave',
        length: 12,
        tracks: [{ joint: 'root', keys: [{ at: 0, axis: [0, 0, 1], degrees: 0 }, { at: 6, axis: [0, 0, 1], degrees: 90 }, { at: 12, axis: [0, 0, 1], degrees: 90 }] }],
    };
    const glb = bound.exportGlb({ fps: 24, animations: [clip] });
    const json = JSON.parse(glb.subarray(20, 20 + glb.readUInt32LE(12)).toString('utf8'));
    assert.equal(json.animations.length, 1);
    assert.equal(json.animations[0].name, 'wave');
    assert.equal(json.animations[0].channels.length, 1);
    assert.equal(json.animations[0].channels[0].target.path, 'rotation');
    assert.equal(json.animations[0].channels[0].target.node, 0, 'the channel turns the joint node');
    const sampler = json.animations[0].samplers[0];
    assert.equal(sampler.interpolation, 'LINEAR', 'the easing is baked into the samples');
    const input = json.accessors[sampler.input];
    assert.equal(input.count, 13, 'one sample per whole frame plus the last one');
    assert.ok(Math.abs(input.max[0] - 0.5) < 1e-6, `the clip lasts half a second at 24 fps: ${input.max[0]}`);
    // The baked rotation at frame three is the 45 degree half turn, xyzw order.
    const view = json.bufferViews[json.accessors[sampler.output].bufferView];
    const start = 20 + glb.readUInt32LE(12) + 8 + view.byteOffset;
    assert.ok(Math.abs(glb.readFloatLE(start + (3 * 4 + 2) * 4) - 0.3826834) < 1e-4, 'sin(22.5) about z');
    assert.throws(() => bound.exportGlb({ animations: [{ ...clip, tracks: [{ joint: 'wing', keys: [] }] }] }), /unknown joint/);
});

test('a clip moves a joint and a shape key through the GLB', () => {
    const document = crate();
    const joints = [{ name: 'root', head: [0, -50, 0], tail: [0, 50, 0], up: [0, 0, 1] }];
    const rigged = document.edit([{ kind: 'skeleton-set', joints }]).document;
    const ids = rigged.vertices(0).map((vertex) => vertex.id);
    const shaped = rigged
        .edit([
            { kind: 'set-weights', definition: 0, weights: ids.map((vertex) => ({ vertex, influences: [{ joint: 0, weight: 1 }] })) },
            {
                kind: 'morph-add',
                definition: 0,
                morph: { name: 'puff', weight: 0.25, offsets: ids.slice(0, 2).map((vertex) => ({ vertex, offset: [0, 10, 0] })) },
            },
        ]).document;
    const clip = {
        name: 'nod',
        length: 4,
        tracks: [],
        translations: [{ joint: 'root', keys: [{ at: 0, offset: [0, 0, 0] }, { at: 4, offset: [0, 250, 0] }] }],
        morphs: [{ definition: 0, morph: 'puff', keys: [{ at: 0, weight: 0 }, { at: 4, weight: 1 }] }],
    };
    const glb = shaped.exportGlb({ fps: 24, animations: [clip] });
    const jsonLength = glb.readUInt32LE(12);
    const json = JSON.parse(glb.subarray(20, 20 + jsonLength).toString('utf8'));
    const paths = json.animations[0].channels.map((channel) => channel.target.path);
    assert.deepEqual(paths, ['translation', 'weights'], 'one channel per keyed property');
    assert.deepEqual(
        json.animations[0].channels.map((channel) => channel.target.node),
        [0, 1],
        'the joint node and the placement node',
    );
    const floats = (index, components) => {
        const sampler = json.animations[0].samplers[index];
        const accessor = json.accessors[sampler.output];
        const view = json.bufferViews[accessor.bufferView];
        const start = 20 + jsonLength + 8 + (view.byteOffset ?? 0);
        return Array.from({ length: accessor.count * components }, (_, offset) => glb.readFloatLE(start + offset * 4));
    };
    // The rest translation is half a decimetre below the origin; 250 mm lift.
    const translation = floats(0, 3);
    assert.equal(translation.length, 5 * 3);
    assert.ok(Math.abs(translation[1] + 0.05) < 1e-6, `frame zero keeps the rest translation: ${translation}`);
    assert.ok(Math.abs(translation[4 * 3 + 1] - 0.2) < 1e-6, `the last key lifts a quarter of a metre: ${translation}`);
    const weights = floats(1, 1);
    assert.equal(weights.length, 5, 'one weight per frame for the single target');
    assert.ok(Math.abs(weights[0]) < 1e-6 && Math.abs(weights[4] - 1) < 1e-6, `the key closes and opens: ${weights}`);
    // A typo is refused instead of becoming a channel that names nothing.
    assert.throws(() => shaped.exportGlb({ animations: [{ ...clip, morphs: [{ definition: 0, morph: 'shut', keys: [{ at: 0, weight: 0 }] }] }] }), /unknown morph/);
});

test('a clip stored in the document exports by name', () => {
    const document = crate();
    const joints = [{ name: 'root', head: [0, 0, 0], tail: [0, 50, 0], up: [0, 0, 1] }];
    const rigged = document.edit([{ kind: 'skeleton-set', joints }]).document;
    const ids = rigged.vertices(0).map((vertex) => vertex.id);
    const shaped = rigged
        .edit([
            { kind: 'set-weights', definition: 0, weights: ids.map((vertex) => ({ vertex, influences: [{ joint: 0, weight: 1 }] })) },
            { kind: 'morph-add', definition: 0, morph: { name: 'puff', weight: 0, offsets: [{ vertex: ids[0], offset: [0, 10, 0] }] } },
        ]).document;
    const clip = {
        name: 'nod',
        length: 4,
        loopMode: 'repeat',
        window: { start: 12, len: 4, loopMode: 'repeat' },
        tracks: [],
        translations: [{ joint: 'root', keys: [{ at: 0, offset: [0, 0, 0] }, { at: 4, offset: [0, 100, 0] }] }],
        morphs: [{ definition: 0, morph: 'puff', keys: [{ at: 0, weight: 0 }, { at: 4, weight: 1 }] }],
    };
    const { document: stored, results } = shaped.edit([{ kind: 'clip-add', clip }]);
    assert.equal(results[0].name, 'nod');
    assert.equal(results[0].clips, 1, 'the answer reports the count');
    assert.deepEqual(stored.summary().clips, ['nod'], 'the summary names the stored clip');
    assert.equal(stored.summary().counts.clips, 1);
    // The file names the stored clip instead of restating its keys.
    const glb = stored.exportGlb({ fps: 24, clips: ['nod'] });
    const json = JSON.parse(glb.subarray(20, 20 + glb.readUInt32LE(12)).toString('utf8'));
    assert.deepEqual(
        json.animations[0].channels.map((channel) => channel.target.path),
        ['translation', 'weights'],
        'a stored clip exports the same channels',
    );
    assert.throws(() => stored.exportGlb({ clips: ['swing'] }), /no clip `swing`/);
    assert.throws(() => stored.edit([{ kind: 'clip-add', clip }]), /declared twice/);
    const removed = stored.edit([{ kind: 'clip-remove', name: 'nod' }]).document;
    assert.deepEqual(removed.summary().clips, [], 'a clip can leave the document');
    assert.equal(removed.summary().counts.clips, 0);
});

test('a render samples a stored clip through its window', () => {
    const document = crate();
    const joints = [{ name: 'root', head: [0, 0, 0], tail: [0, 50, 0], up: [0, 0, 1] }];
    const rigged = document.edit([{ kind: 'skeleton-set', joints }]).document;
    const ids = rigged.vertices(0).map((vertex) => vertex.id);
    const bound = rigged
        .edit([{ kind: 'set-weights', definition: 0, weights: ids.map((vertex) => ({ vertex, influences: [{ joint: 0, weight: 1 }] })) }]).document;
    const clip = {
        name: 'wave',
        length: 4,
        loopMode: 'once',
        window: { start: 10, len: 4, loopMode: 'once' },
        tracks: [{ joint: 'root', keys: [{ at: 0, axis: [0, 0, 1], degrees: 0 }, { at: 4, axis: [0, 0, 1], degrees: 90 }] }],
    };
    const stored = bound.edit([{ kind: 'clip-add', clip }]).document;
    const camera = { eye: [0, 0, 500], target: [0, 0, 0], projection: { kind: 'orthographic', verticalSize: 200 } };
    // Project frame twelve is local frame two under the window, so the crate is
    // turned forty-five degrees; an explicit pose has to reach the same picture.
    const byClip = stored.render({ camera, width: 32, height: 32, passes: ['clay'], clip: { name: 'wave', frame: 12 } });
    const byPose = stored.render({
        camera,
        width: 32,
        height: 32,
        passes: ['clay'],
        pose: { joints, rotations: [{ joint: 'root', axis: [0, 0, 1], degrees: 45 }] },
    });
    assert.deepEqual(byClip.png('clay'), byPose.png('clay'), 'the clip and the pose reach the same picture');
    assert.throws(() => stored.render({ camera, width: 32, height: 32, clip: { name: 'wave', frame: 9 } }), /outside the window/);
    assert.throws(
        () => stored.render({ camera, width: 32, height: 32, clip: { name: 'wave', frame: 12 }, pose: { joints: [] } }),
        /not both/,
    );
    const hop = { name: 'hop', length: 4, tracks: [], objects: [{ object: 'crate-a', keys: [{ at: 0, offset: [0, 10, 0] }] }] };
    const withHop = stored.edit([{ kind: 'clip-add', clip: hop }]).document;
    const lifted = withHop.render({ camera, width: 32, height: 32, passes: ['clay'], clip: { name: 'hop', frame: 1 } });
    const stay = stored.render({ camera, width: 32, height: 32, passes: ['clay'] });
    assert.notDeepEqual(lifted.png('clay'), stay.png('clay'), 'a placement channel reaches the picture');
});

test('an embedded texture reaches the GLB as an image', () => {
    const document = crate();
    const placed = document.edit([
        { kind: 'place', name: 'crate', definition: 0 },
        { kind: 'unwrap', definition: 0, resolution: 64 },
    ]).document;
    const png = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3, 4]);
    const { document: textured, results } = placed.edit([{ kind: 'texture-add', name: 'checker', data: png.toString('base64') }]);
    assert.equal(results[0].texture, 0);
    assert.equal(results[0].bytes, png.length, 'the decoded length is reported');
    assert.equal(textured.summary().counts.textures, 1);
    assert.equal(textured.summary().materials[0].texture, undefined, 'a fresh slot has no map yet');
    const assigned = textured.edit([{ kind: 'texture-assign', slot: 0, texture: 0 }]).document;
    assert.equal(assigned.summary().materials[0].texture, 0);
    // A payload that is not base64 never becomes a texture.
    assert.throws(() => placed.edit([{ kind: 'texture-add', name: 'bad', data: 'not base64!' }]), /base64/);
    assert.throws(() => placed.edit([{ kind: 'texture-add', name: 'jpeg', mediaType: 'image/jpeg', data: png.toString('base64') }]), /image\/png/);
    // The bytes travel to the file unchanged and the material points at the map.
    const glb = assigned.exportGlb();
    const jsonLength = glb.readUInt32LE(12);
    const json = JSON.parse(glb.subarray(20, 20 + jsonLength).toString('utf8'));
    assert.equal(json.images.length, 1);
    assert.equal(json.images[0].mimeType, 'image/png');
    assert.equal(json.textures[0].source, 0);
    assert.equal(json.materials[0].pbrMetallicRoughness.baseColorTexture.index, 0);
    const view = json.bufferViews[json.images[0].bufferView];
    const start = 20 + jsonLength + 8 + view.byteOffset;
    assert.deepEqual([...glb.subarray(start, start + png.length)], [...png], 'the png travels byte for byte');
    const cleared = assigned.edit([{ kind: 'texture-assign', slot: 0, texture: null }]).document;
    assert.equal(cleared.summary().materials[0].texture, undefined, 'a slot can go back to its colour');
});

test('a material names a base, a normal and a metallic-roughness map', () => {
    const document = crate();
    const placed = document.edit([
        { kind: 'place', name: 'crate', definition: 0 },
        { kind: 'unwrap', definition: 0, resolution: 64 },
    ]).document;
    const png = (tag) => Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, tag]);
    const { document: textured } = placed.edit([
        { kind: 'texture-add', name: 'clay', data: png(1).toString('base64') },
        { kind: 'texture-add', name: 'grain', data: png(2).toString('base64') },
        { kind: 'texture-add', name: 'sheen', data: png(3).toString('base64') },
    ]);
    const { document: mapped, results } = textured.edit([
        { kind: 'texture-assign', slot: 0, texture: 0, usage: 'base' },
        { kind: 'texture-assign', slot: 0, texture: 1, usage: 'normal' },
        { kind: 'texture-assign', slot: 0, texture: 2, usage: 'metallic-roughness' },
    ]);
    assert.deepEqual(results.map((entry) => entry.usage), ['base', 'normal', 'metallic-roughness'], 'each answer names its map');
    const slot = mapped.summary().materials[0];
    assert.equal(slot.texture, 0);
    assert.equal(slot.normalTexture, 1);
    assert.equal(slot.metallicRoughnessTexture, 2);
    // glTF keeps the normal map at the material root and the other two under `pbrMetallicRoughness`.
    const glb = mapped.exportGlb();
    const json = JSON.parse(glb.subarray(20, 20 + glb.readUInt32LE(12)).toString('utf8'));
    assert.equal(json.images.length, 3, 'every embedded png is one image');
    assert.equal(json.materials[0].normalTexture.index, 1);
    assert.equal(json.materials[0].pbrMetallicRoughness.metallicRoughnessTexture.index, 2);
    assert.equal(json.materials[0].pbrMetallicRoughness.baseColorTexture.index, 0);
    // Clearing one map leaves the other two in place, and an omitted usage means base colour.
    const cleared = mapped.edit([{ kind: 'texture-assign', slot: 0, texture: null, usage: 'normal' }]).document;
    assert.equal(cleared.summary().materials[0].normalTexture, undefined);
    assert.equal(cleared.summary().materials[0].metallicRoughnessTexture, 2);
    assert.throws(() => mapped.edit([{ kind: 'texture-assign', slot: 0, texture: 7, usage: 'normal' }]), /texture 7 does not exist/);
});

test('a 2x2 Paeth PNG decodes to the same pixels as an independently encoded copy', () => {
    // Top row black/white, bottom row (1,1,1) and (145,145,145); the filtered
    // scanlines exercise the Paeth predictor's signed distance at the corner.
    const paeth = Buffer.from([
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 2, 8, 6, 0, 0, 0, 114, 182, 13,
        36, 0, 0, 0, 27, 73, 68, 65, 84, 120, 156, 99, 97, 96, 96, 248, 255, 255, 255, 127, 6, 22, 70, 70, 70, 134, 73, 147,
        38, 49, 0, 0, 55, 131, 5, 190, 111, 194, 47, 157, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ]);
    const crc = (bytes) => {
        let value = 0xffffffff;
        for (const byte of bytes) {
            value ^= byte;
            for (let bit = 0; bit < 8; bit += 1) value = (value >>> 1) ^ (0xedb88320 & -(value & 1));
        }
        return (value ^ 0xffffffff) >>> 0;
    };
    const chunk = (type, data) => {
        const head = Buffer.alloc(4);
        head.writeUInt32BE(data.length);
        const body = Buffer.concat([Buffer.from(type, 'latin1'), data]);
        const tail = Buffer.alloc(4);
        tail.writeUInt32BE(crc(body));
        return Buffer.concat([head, body, tail]);
    };
    const encode = (bottomRight) => Buffer.concat([
        Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
        chunk('IHDR', Buffer.from([0, 0, 0, 2, 0, 0, 0, 2, 8, 6, 0, 0, 0])),
        chunk('IDAT', deflateSync(Buffer.from([
            0, 0, 0, 0, 255, 255, 255, 255, 255,
            0, 1, 1, 1, 255, bottomRight, bottomRight, bottomRight, 255,
        ]))),
        chunk('IEND', Buffer.alloc(0)),
    ]);
    const independent = encode(145);
    const lower = encode(144);
    const empty = createDocument();
    const quad = empty.edit([
        {
            kind: 'add-mesh',
            name: 'quad',
            positions: [[-10, -10, 0], [10, -10, 0], [10, 10, 0], [-10, 10, 0]],
            faces: [[0, 1, 2, 3]],
        },
    ]).document.edit([{ kind: 'place', name: 'quad', definition: 0 }]).document.edit([
        {
            kind: 'set-uvs',
            definition: 0,
            samples: [
                { face: 0, corner: 0, uv: [0, 0] },
                { face: 0, corner: 1, uv: [1, 0] },
                { face: 0, corner: 2, uv: [1, 1] },
                { face: 0, corner: 3, uv: [0, 1] },
            ],
        },
    ]).document;
    const picture = (bytes) => Buffer.from(
        quad
            .edit([{ kind: 'texture-add', name: 'fixture', data: bytes.toString('base64') }]).document
            .edit([{ kind: 'texture-assign', slot: 0, texture: 0 }]).document
            .render({
                camera: { eye: [0, 0, 500], target: [0, 0, 0], projection: { kind: 'orthographic', verticalSize: 20 } },
                width: 64,
                height: 64,
                passes: ['material'],
            })
            .png('material'),
    );
    assert.deepEqual(picture(paeth), picture(independent), 'the filtered PNG paints the same pixels as the unfiltered copy');
    assert.notDeepEqual(picture(paeth), picture(lower), 'the 145 corner reaches the picture and differs from 144');
});

test('a checker pass follows the unwrapped atlas', () => {
    const empty = createDocument();
    const { document } = empty.edit([
        {
            kind: 'add-mesh',
            name: 'quad',
            positions: [[-10, -10, 0], [10, -10, 0], [10, 10, 0], [-10, 10, 0]],
            faces: [[0, 1, 2, 3]],
        },
    ]);
    const { document: placed } = document.edit([{ kind: 'place', name: 'quad', definition: 0 }]);
    const { document: mapped } = placed.edit([
        {
            kind: 'set-uvs',
            definition: 0,
            samples: [
                { face: 0, corner: 0, uv: [0, 0] },
                { face: 0, corner: 1, uv: [1, 0] },
                { face: 0, corner: 2, uv: [1, 1] },
                { face: 0, corner: 3, uv: [0, 1] },
            ],
        },
    ]);
    const camera = { eye: [0, 0, 500], target: [0, 0, 0], projection: { kind: 'orthographic', verticalSize: 20 } };
    const image = mapped.render({ camera, width: 80, height: 80, passes: ['checker', 'clay'] });
    assert.ok(image.passes().includes('checker'));
    assert.notEqual(
        image.png('checker').toString('hex'),
        image.png('clay').toString('hex'),
        'the atlas changes the picture',
    );
});

test('a material pass uses the slot colours', () => {
    const { document } = crate().edit([{ kind: 'add-material', name: 'brass', color: '#c04040' }]);
    const { document: assigned } = document.edit([{ kind: 'assign-material', definition: 0, point: [0, 0, 50], slot: 1 }]);
    const camera = { eye: [3000, 3000, 3000], target: [0, 0, 0], projection: { kind: 'orthographic', verticalSize: 300 } };
    const image = assigned.render({ camera, width: 96, height: 96, passes: ['material', 'clay'] });
    assert.ok(image.passes().includes('material'));
    assert.notEqual(
        image.png('material').toString('hex'),
        image.png('clay').toString('hex'),
        'a slot colour changes the picture',
    );
});

test('a normal map and a metallic-roughness map reach the material pass', () => {
    const camera = { eye: [3000, 3000, 3000], target: [0, 0, 0], projection: { kind: 'orthographic', verticalSize: 300 } };
    // The crate needs an atlas before a map can be sampled, and the pass needs a
    // valid PNG: the untextured material pass is one.
    const unwrapped = crate().edit([{ kind: 'unwrap', definition: 0, resolution: 64 }]).document;
    const plain = unwrapped.render({ camera, width: 64, height: 64, passes: ['material'] }).png('material');
    const data = Buffer.from(plain).toString('base64');
    const mapped = ['normal', 'metallic-roughness'].map((usage) =>
        unwrapped
            .edit([{ kind: 'texture-add', name: usage, data }]).document
            .edit([{ kind: 'texture-assign', slot: 0, texture: 0, usage }]).document,
    );
    for (const [index, usage] of ['normal', 'metallic-roughness'].entries()) {
        const picture = mapped[index].render({ camera, width: 64, height: 64, passes: ['material'] }).png('material');
        assert.notDeepEqual(Buffer.from(picture), Buffer.from(plain), `${usage} changes the shading`);
        const slot = mapped[index].summary().materials[0];
        assert.equal(usage === 'normal' ? slot.normalTexture : slot.metallicRoughnessTexture, 0, `${usage} is named by the slot`);
    }
});

test('material-update patches PBR factors atomically and validates ranges', () => {
    const base = crate();
    const doc = base.edit([{ kind: 'add-material', name: 'metal', color: '#808080' }]).document;
    const original = JSON.parse(doc.text).materials[1];
    assert.equal(original.metallicFactor, undefined);

    const patched = doc.edit([{ kind: 'material-update', slot: 1, metallicFactor: 0.7, roughnessFactor: 0.25, normalScale: 0.5 }]);
    const after = JSON.parse(patched.document.text).materials[1];
    assert.ok(Math.abs(after.metallicFactor - 0.7) < 1e-6);
    assert.ok(Math.abs(after.roughnessFactor - 0.25) < 1e-6);
    assert.ok(Math.abs(after.normalScale - 0.5) < 1e-6);
    assert.equal(after.color, '#808080', 'PBR-only update keeps the slot colour');
    assert.equal(patched.results[0].color, '#808080');
    assert.equal(patched.document.revision, doc.revision + 1, 'PBR-only batch advances revision');

    const partial = patched.document.edit([{ kind: 'material-update', slot: 1, roughnessFactor: 0.6 }]);
    const afterPartial = JSON.parse(partial.document.text).materials[1];
    assert.ok(Math.abs(afterPartial.metallicFactor - 0.7) < 1e-6, 'omitted metallicFactor keeps previous value');
    assert.ok(Math.abs(afterPartial.roughnessFactor - 0.6) < 1e-6);
    assert.ok(Math.abs(afterPartial.normalScale - 0.5) < 1e-6);

    assert.throws(() => partial.document.edit([{ kind: 'material-update', slot: 1, color: '#ff0000', metallicFactor: 2 }]), /metallic|invalid/i);
    const still = JSON.parse(partial.document.text).materials[1];
    assert.equal(still.color, '#808080', 'failed colour+PBR batch leaves colour untouched');
    assert.ok(Math.abs(still.roughnessFactor - 0.6) < 1e-6);
});

test('a bones pass draws a declared bone through the body', () => {
    const document = crate();
    const camera = { eye: [0, 0, 5000], target: [0, 0, 0], projection: { kind: 'orthographic', verticalSize: 2000 } };
    const image = document.render({
        camera,
        width: 64,
        height: 64,
        passes: ['bones', 'clay'],
        bones: [{ head: [-200, 0, 0], tail: [200, 0, 0] }],
    });
    assert.ok(image.passes().includes('bones'));
    assert.notEqual(image.png('bones').toString('hex'), image.png('clay').toString('hex'), 'the bone reaches the picture');
    const empty = document.render({ camera, width: 64, height: 64, passes: ['bones', 'clay'] });
    assert.equal(
        empty.png('bones').toString('hex'),
        empty.png('clay').toString('hex'),
        'no declared bones means the clay picture',
    );
});

test('a render answers one png per requested pass at the frame size', () => {
    const document = crate();
    const image = document.render({
        camera: { eye: [0, 0, 5000], target: [0, 0, 0], projection: { kind: 'orthographic', verticalSize: 2000 } },
        width: 32,
        height: 48,
        passes: ['clay', 'wire', 'depth'],
    });
    assert.equal(image.width, 32);
    assert.equal(image.height, 48);
    assert.equal(image.revision, 1, 'the picture states the revision it drew');
    assert.ok(image.coveredPixels > 0, 'the crate is in frame');
    assert.deepEqual(image.passes().sort(), ['clay', 'depth', 'wire']);
    const png = image.png('clay');
    assert.equal(png.subarray(0, 8).toString('hex'), '89504e470d0a1a0a', 'the bytes are a PNG');
    assert.equal(png.readUInt32BE(16), 32, 'IHDR width');
    assert.equal(png.readUInt32BE(20), 48, 'IHDR height');
    assert.throws(() => image.png('normals'), /no normals pass/, 'an unrequested pass has no bytes');
    // An independent decoder must agree that every scanline is a filter byte and
    // four bytes per pixel, so the picture is a real deflate stream and not a
    // stored block that happens to start with a PNG signature.
    let at = 8;
    let payload;
    while (at + 12 <= png.length) {
        const length = png.readUInt32BE(at);
        if (png.subarray(at + 4, at + 8).toString('latin1') === 'IDAT') {
            payload = png.subarray(at + 8, at + 8 + length);
            break;
        }
        at += 12 + length;
    }
    assert.ok(payload, 'the file has an IDAT chunk');
    assert.equal(inflateSync(payload).length, 48 * (1 + 32 * 4), 'node inflates the same scanlines');
});

test('a hidden placement leaves the frame empty', () => {
    const document = crate();
    const hidden = document.edit([{ kind: 'show-object', object: 0, visible: false }]).document;
    const image = hidden.render({
        camera: { eye: [0, 0, 5000], target: [0, 0, 0], projection: { kind: 'perspective', verticalFovDegrees: 40 } },
        width: 24,
        height: 24,
        passes: ['clay'],
    });
    assert.equal(image.coveredPixels, 0);
});

/** Decodes the RGBA8 PNGs the viewport writes back into a pixel reader. */
function decodePng(bytes) {
    let at = 8;
    let width = 0;
    let height = 0;
    const idat = [];
    while (at + 12 <= bytes.length) {
        const length = bytes.readUInt32BE(at);
        const type = bytes.subarray(at + 4, at + 8).toString('latin1');
        const data = bytes.subarray(at + 8, at + 8 + length);
        if (type === 'IHDR') {
            width = data.readUInt32BE(0);
            height = data.readUInt32BE(4);
        }
        else if (type === 'IDAT') {
            idat.push(data);
        }
        at += 12 + length;
    }
    const raw = inflateSync(Buffer.concat(idat));
    const stride = width * 4;
    const out = Buffer.alloc(height * stride);
    for (let y = 0; y < height; y += 1) {
        const filter = raw[y * (stride + 1)];
        const row = raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1));
        for (let x = 0; x < stride; x += 1) {
            const left = x >= 4 ? out[y * stride + x - 4] : 0;
            const up = y > 0 ? out[(y - 1) * stride + x] : 0;
            const upperLeft = x >= 4 && y > 0 ? out[(y - 1) * stride + x - 4] : 0;
            let value = row[x];
            if (filter === 1) value += left;
            else if (filter === 2) value += up;
            else if (filter === 3) value += Math.floor((left + up) / 2);
            else if (filter === 4) {
                const p = left + up - upperLeft;
                const pa = Math.abs(p - left);
                const pb = Math.abs(p - up);
                const pc = Math.abs(p - upperLeft);
                value += pa <= pb && pa <= pc ? left : pb <= pc ? up : upperLeft;
            }
            out[y * stride + x] = value & 0xff;
        }
    }
    return {
        width,
        height,
        pixel(x, y) {
            const index = (y * width + x) * 4;
            return [out[index], out[index + 1], out[index + 2], out[index + 3]];
        },
    };
}

/** The viewport's stable object-id colour for one object. */
function objectIdColor(id) {
    let hash = Math.imul(id, 2654435761) >>> 0;
    hash = (hash ^ (hash >>> 13)) >>> 0;
    hash = Math.imul(hash, 0x5bd1e995) >>> 0;
    hash = (hash ^ (hash >>> 15)) >>> 0;
    return [(hash & 0xff) | 0x40, ((hash >>> 8) & 0xff) | 0x40, ((hash >>> 16) & 0xff) | 0x40];
}

/** A 100 mm crate bound to one joint with a shape key, plus a 20 mm prop. */
function stagedDocument() {
    const document = createDocument();
    const { document: built } = document.edit([
        { kind: 'add-boxy', name: 'part', size: [100, 100, 100] },
        { kind: 'add-boxy', name: 'prop', size: [20, 20, 20] },
        { kind: 'place', name: 'part', definition: 0 },
        { kind: 'place', name: 'prop', definition: 1, transform: { translation: [300, 0, 0] } },
    ]);
    const joints = [{ name: 'root', head: [0, 0, 0], tail: [0, 100, 0], up: [0, 0, 1] }];
    const vertices = built.vertices(0);
    const top = vertices.find((vertex) => vertex.position[1] > 0);
    assert.ok(top, 'the crate has a top corner');
    const { document: rigged } = built.edit([
        { kind: 'skeleton-set', joints },
        { kind: 'set-weights', definition: 0, weights: vertices.map((entry) => ({ vertex: entry.id, influences: [{ joint: 0, weight: 1 }] })) },
        {
            kind: 'morph-add',
            definition: 0,
            morph: {
                name: 'lift',
                weight: 0,
                offsets: vertices.filter((vertex) => vertex.position[1] > 0).map((vertex) => ({ vertex: vertex.id, offset: [0, 10, 0] })),
            },
        },
    ]);
    return { document: rigged, joints, topId: top.id };
}

test('a stored clip evaluates rotation, translation, morph and placement on one clock', () => {
    const { document, joints, topId } = stagedDocument();
    const clip = {
        name: 'mix',
        length: 8,
        loopMode: 'once',
        window: { start: 10, len: 8, loopMode: 'once' },
        tracks: [{ joint: 'root', keys: [{ at: 0, axis: [0, 0, 1], degrees: 0 }, { at: 8, axis: [0, 0, 1], degrees: 90 }] }],
        translations: [{ joint: 'root', keys: [{ at: 0, offset: [0, 0, 0] }, { at: 8, offset: [0, 0, 80] }] }],
        objects: [{ object: 'prop', keys: [{ at: 0, offset: [0, 0, 0] }, { at: 8, offset: [20, 0, 0] }] }],
        morphs: [{ definition: 0, morph: 'lift', keys: [{ at: 0, weight: 0 }, { at: 8, weight: 1 }] }],
    };
    const { document: withClip, results } = document.edit([{ kind: 'clip-add', clip }]);
    assert.equal(results[0].clips, 1);
    // Project frame 14 is local frame 4 under the window: every channel halfway.
    const evaluated = withClip.evaluate({ clip: { name: 'mix', frame: 14 }, fps: 24 });
    assert.equal(evaluated.revision, withClip.revision);
    assert.equal(evaluated.frame, 14);
    assert.equal(evaluated.fps, 24);
    assert.ok(Math.abs(evaluated.timeSeconds - 14 / 24) < 1e-6);
    assert.equal(evaluated.joints.length, 1);
    const joint = evaluated.joints[0];
    assert.equal(joint.name, 'root');
    assert.ok(Math.abs(joint.rotation[2] - Math.sin(Math.PI / 8)) < 1e-5, `45 degrees: ${joint.rotation}`);
    assert.ok(Math.abs(joint.rotation[3] - Math.cos(Math.PI / 8)) < 1e-5);
    assert.deepEqual(joint.translation, [0, 0, 40]);
    assert.ok(Math.abs(joint.head[2] - 40) < 1e-4 && Math.abs(joint.tail[1] - 100 * Math.cos(Math.PI / 4)) < 1e-3, `${joint.head} -> ${joint.tail}`);
    assert.equal(evaluated.morphs.length, 1);
    assert.equal(evaluated.morphs[0].morph, 'lift');
    assert.ok(Math.abs(evaluated.morphs[0].weight - 0.5) < 1e-5);
    const part = evaluated.objects.find((object) => object.name === 'part');
    const prop = evaluated.objects.find((object) => object.name === 'prop');
    assert.equal(part.id, 0);
    assert.equal(prop.id, 1);
    assert.equal(prop.sourceDefinition, 1);
    assert.deepEqual(prop.offset, [10, 0, 0]);
    assert.ok(Math.abs(prop.transform[12] - 310) < 1e-4, `placement transform carries the offset: ${prop.transform}`);
    // The crate's first corner is local (-50,-50,-50); the root turns it 45°
    // about +Z and lifts it 40 mm, and the shape key leaves that corner alone.
    const corner = part.vertices.find((vertex) => vertex.id === 0);
    const cos = Math.cos(Math.PI / 4);
    const sin = Math.sin(Math.PI / 4);
    assert.ok(Math.abs(corner.position[0] - (-50 * cos + 50 * sin)) < 1e-3, `${corner.position}`);
    assert.ok(Math.abs(corner.position[1] - (-50 * sin - 50 * cos)) < 1e-3, `${corner.position}`);
    assert.ok(Math.abs(corner.position[2] + 10) < 1e-3, `${corner.position}`);
    // A top corner carries half of the 10 mm key before the same skin.
    const top = part.vertices.find((vertex) => vertex.id === topId);
    const local = [50, 55, -50];
    assert.ok(Math.abs(top.position[0] - (local[0] * cos - local[1] * sin)) < 1e-3, `${top.position}`);
    assert.ok(Math.abs(top.position[1] - (local[0] * sin + local[1] * cos)) < 1e-3, `${top.position}`);
    // The picture follows: a clip frame differs from the rest picture.
    const camera = { eye: [0, 0, 5000], target: [0, 0, 0], projection: { kind: 'orthographic', verticalSize: 1000 } };
    const rest = withClip.render({ camera, width: 48, height: 48, passes: ['clay'] });
    const framed = withClip.render({ camera, width: 48, height: 48, passes: ['clay'], clip: { name: 'mix', frame: 14 } });
    assert.notDeepEqual(framed.png('clay'), rest.png('clay'), 'every channel reaches the picture');
    // Errors name what is wrong instead of clamping.
    assert.throws(() => withClip.evaluate({ clip: { name: 'mix', frame: 9 } }), /outside the window/);
    assert.throws(() => withClip.evaluate({ clip: { name: 'nope', frame: 14 } }), /no clip/);
    assert.throws(() => withClip.evaluate({ clip: { name: 'mix', frame: 14 }, pose: { joints } }), /not both/);
    assert.deepEqual(withClip.summary().clips, ['mix']);
    // The rest state answers every joint at rest and no morph override.
    const still = withClip.evaluate({ fps: 12 });
    assert.equal(still.frame, null);
    assert.equal(still.timeSeconds, null);
    assert.equal(still.joints.length, 1);
    assert.deepEqual(still.joints[0].translation, [0, 0, 0]);
    assert.ok(Math.abs(still.morphs[0].weight) < 1e-6);
    // A repeating channel returns to its first key at the seam: both keys sit
    // inside the clip so the last half eases back to the first key.
    const loopClip = {
        name: 'loop',
        length: 8,
        loopMode: 'repeat',
        translations: [{ joint: 'root', keys: [{ at: 0, offset: [0, 0, 0] }, { at: 4, offset: [0, 0, 80] }] }],
        morphs: [{ definition: 0, morph: 'lift', keys: [{ at: 0, weight: 0 }, { at: 4, weight: 1 }] }],
    };
    const repeated = document.edit([{ kind: 'clip-add', clip: loopClip }]).document;
    const seam = repeated.evaluate({ clip: { name: 'loop', frame: 8 } });
    assert.deepEqual(seam.joints[0].translation, [0, 0, 0]);
    assert.ok(Math.abs(seam.morphs[0].weight) < 1e-6);
    const back = repeated.evaluate({ clip: { name: 'loop', frame: 6 } });
    assert.ok(Math.abs(back.joints[0].translation[2] - 40) < 1e-3, `${back.joints[0].translation}`);
    assert.ok(Math.abs(back.morphs[0].weight - 0.5) < 1e-3);
});

test('posed material and object-id passes keep the original slot and object', () => {
    const document = crate();
    const materialAdded = document.edit([{ kind: 'add-material', name: 'ember', color: '#ff0000' }]).document;
    const assigned = materialAdded.edit([{ kind: 'assign-material', definition: 0, point: [0, 0, 50], slot: 1 }]).document;
    const clip = {
        name: 'slide',
        length: 4,
        tracks: [],
        objects: [{ object: 'crate-a', keys: [{ at: 0, offset: [100, 0, 0] }, { at: 4, offset: [100, 0, 0] }] }],
    };
    const posed = assigned.edit([{ kind: 'clip-add', clip }]).document;
    const camera = { eye: [0, 0, 5000], target: [0, 0, 0], projection: { kind: 'orthographic', verticalSize: 200 } };
    const rest = assigned.render({ camera, width: 128, height: 64, passes: ['material', 'objectId'] });
    const moved = posed.render({ camera, width: 128, height: 64, passes: ['material', 'objectId'], clip: { name: 'slide', frame: 2 } });
    // The 200 mm vertical size over 64 px is 3.125 mm per pixel. At rest the
    // crate's front face sits on the frame centre (64, 32); the clip moves it
    // 100 mm = 32 px right, so the old centre is background and (96, 32) is red.
    const restMaterial = decodePng(rest.png('material'));
    const movedMaterial = decodePng(moved.png('material'));
    const restCentre = restMaterial.pixel(64, 32);
    const movedCentre = movedMaterial.pixel(64, 32);
    const movedFace = movedMaterial.pixel(96, 32);
    assert.ok(restCentre[0] > restCentre[1] + 40 && restCentre[0] > restCentre[2] + 40, `rest centre is the red slot: ${restCentre}`);
    assert.ok(movedFace[0] > movedFace[1] + 40 && movedFace[0] > movedFace[2] + 40, `moved face keeps its slot colour: ${movedFace}`);
    assert.ok(!(movedCentre[0] > movedCentre[1] + 40), `the old centre is background: ${movedCentre}`);
    const restIds = decodePng(rest.png('objectId'));
    const movedIds = decodePng(moved.png('objectId'));
    const expected = objectIdColor(0);
    assert.deepEqual(restIds.pixel(64, 32).slice(0, 3), expected, 'rest pick names object 0');
    assert.deepEqual(movedIds.pixel(96, 32).slice(0, 3), expected, 'posed pick still names object 0');
    assert.notDeepEqual(movedIds.pixel(64, 32).slice(0, 3), expected, 'the old centre is empty after the move');
});

test('a modifier layer is replaced in place and a merged OBJ keeps its material groups', () => {
    const placed = crate().edit([{ kind: 'place', name: 'crate-b', definition: 0, transform: { translation: [300, 0, 0] } }]).document;
    const { document: withSlot } = placed.edit([{ kind: 'add-material', name: 'brass', color: '#cc9933' }]);
    const { document: painted } = withSlot.edit([
        { kind: 'assign-material', definition: 0, by: { kind: 'bounds', min: [-1e6, -1e6, -1e6], max: [1e6, 1e6, 1e6] }, slot: 1 },
    ]);
    const { document: stacked } = painted.edit([{ kind: 'modifier-add', definition: 0, modifier: { kind: 'subdivide', levels: 1 } }]);
    assert.equal(stacked.summary().previews[0].evaluatedFaces, 24);
    const { document: updated, results } = stacked.edit([
        { kind: 'modifier-update', definition: 0, index: 0, modifier: { kind: 'subdivide', levels: 2 } },
    ]);
    assert.equal(results[0].modifiers, 1, 'the stack keeps its length');
    assert.equal(updated.summary().previews[0].evaluatedFaces, 96, 'the replacement drives evaluation');
    assert.throws(
        () => stacked.edit([{ kind: 'modifier-update', definition: 0, index: 0, modifier: { kind: 'bevel', edges: [[999, 998]], width: 1 } }]),
        /bevel names edge|missing/,
    );
    assert.equal(stacked.summary().previews[0].evaluatedFaces, 24, 'a refused replacement changes nothing');
    assert.throws(() => stacked.edit([{ kind: 'modifier-update', definition: 0, index: 4, modifier: { kind: 'subdivide', levels: 1 } }]), /modifier 4/);
    // A merged OBJ bakes both placements and still names the assigned material.
    const merged = updated.exportObj();
    assert.ok(merged.includes('usemtl brass'), 'the merged export keeps the material group');
    assert.ok(!merged.includes('usemtl default'), 'no face falls back to the default slot');
    assert.equal(merged.split('\n').filter((line) => line.startsWith('f ')).length, 2 * 96, 'two placements of the updated stack');
});

test('vertices move by a shared delta and dropping referenced vertices is refused whole', () => {
    const document = crate();
    const vertices = document.vertices(0);
    const top = vertices.filter((vertex) => vertex.position[1] > 0).map((vertex) => vertex.id);
    const { document: raised, results } = document.edit([{ kind: 'move-vertices', definition: 0, vertices: top, delta: [0, 10, 0] }]);
    assert.equal(results[0].moved, 4, 'four top corners move');
    assert.equal(raised.diagnose().meshes[0].bounds.max[1], 60, 'the top face rises by ten millimetres');
    assert.equal(raised.vertices(0).find((vertex) => vertex.id === top[0]).position[1], 60);
    assert.throws(() => document.edit([{ kind: 'move-vertices', definition: 0, vertices: [99], delta: [0, 1, 0] }]), /does not exist/);
    assert.throws(() => document.edit([{ kind: 'move-vertices', definition: 0, vertices: [top[0]], delta: [NaN, 0, 0] }]), /finite|null/);
    // A shape key names stable vertex ids, so the base shape can change under it.
    const keyed = document
        .edit([{ kind: 'morph-add', definition: 0, morph: { name: 'lift', weight: 1, offsets: top.map((vertex) => ({ vertex, offset: [0, 20, 0] })) } }])
        .document;
    const reshaped = keyed
        .edit([{ kind: 'move-vertices', definition: 0, vertices: top, delta: [0, 5, 0] }])
        .document;
    assert.equal(reshaped.diagnose().meshes[0].bounds.max[1], 75, 'the key rides the moved base vertex');
    // Deleting a vertex a shape key still names is refused whole.
    assert.throws(() => keyed.edit([{ kind: 'delete-vertices', definition: 0, vertices: [top[0]] }]), /not alive/, 'the key blocks the delete');
    assert.equal(keyed.summary().previews[0].faces, 6, 'the refused delete keeps every face');
    // An unreferenced vertex can be removed with the faces around it.
    const trimmed = document.edit([{ kind: 'delete-vertices', definition: 0, vertices: [top[0]] }]);
    assert.equal(trimmed.results[0].deleted, 1);
    assert.equal(trimmed.document.summary().previews[0].faces, 3, 'the three faces around the corner go with it');
    assert.throws(() => trimmed.document.edit([{ kind: 'move-vertices', definition: 0, vertices: [top[0]], delta: [0, 1, 0] }]), /does not exist/);
});

test('a windowed clip with a single-lid blink is stable across seek order, seams, save and pose entry', () => {
    const empty = createDocument();
    const base = empty.edit([
        { kind: 'add-boxy', name: 'body', size: [100, 100, 100] },
        { kind: 'place', name: 'body', definition: 0, transform: { translation: [200, 0, 0], rotation: [Math.sin(Math.PI / 12), 0, 0, Math.cos(Math.PI / 12)] } },
        { kind: 'add-boxy', name: 'lid.L', size: [20, 8, 4] },
        { kind: 'place', name: 'lid.L', definition: 1, transform: { translation: [220, 24, 52] } },
        { kind: 'add-boxy', name: 'lid.R', size: [20, 8, 4] },
        { kind: 'place', name: 'lid.R', definition: 2, transform: { translation: [180, 24, 52] } },
        {
            kind: 'skeleton-set',
            joints: [{ name: 'root', head: [0, 0, 0], tail: [0, 100, 0], up: [0, 0, 1] }],
        },
    ]).document;
    const verticesOf = (definition) => base.vertices(definition).map((vertex) => ({ vertex: vertex.id, influences: [{ joint: 0, weight: 1 }] }));
    const lidL = base.vertices(1);
    const rigged = base.edit([
        { kind: 'set-weights', definition: 0, weights: verticesOf(0) },
        { kind: 'set-weights', definition: 1, weights: verticesOf(1) },
        { kind: 'set-weights', definition: 2, weights: verticesOf(2) },
        { kind: 'morph-add', definition: 1, morph: { name: 'blink', weight: 0, offsets: lidL.map((vertex) => ({ vertex: vertex.id, offset: [0, -10, 0] })) } },
        { kind: 'morph-add', definition: 2, morph: { name: 'blink', weight: 0, offsets: base.vertices(2).map((vertex) => ({ vertex: vertex.id, offset: [0, -10, 0] })) } },
        {
            kind: 'clip-add',
            clip: {
                name: 'wink', length: 8, loopMode: 'once', window: { start: 12, len: 8, loopMode: 'once' },
                tracks: [{ joint: 'root', keys: [{ at: 0, axis: [0, 0, 1], degrees: 0 }, { at: 8, axis: [0, 0, 1], degrees: 40 }] }],
                translations: [{ joint: 'root', keys: [{ at: 0, offset: [0, 0, 0] }, { at: 8, offset: [0, 0, 30] }] }],
                morphs: [{ definition: 1, morph: 'blink', keys: [{ at: 0, weight: 0 }, { at: 8, weight: 1 }] }],
            },
        },
    ]).document;
    // Sequential playback over the window and a scrambled seek order agree bit for bit.
    const sequential = new Map();
    for (let frame = 12; frame < 20; frame += 1) sequential.set(frame, JSON.stringify(rigged.evaluate({ clip: { name: 'wink', frame }, fps: 24 })));
    for (const frame of [17, 12, 19, 15, 13, 18, 14, 16]) {
        assert.equal(JSON.stringify(rigged.evaluate({ clip: { name: 'wink', frame }, fps: 24 })), sequential.get(frame), `seek ${frame} matches sequential playback`);
    }
    // Only the left lid's key runs; the right lid's weight stays zero all the way.
    for (const frame of [12, 16, 19]) {
        const evaluation = JSON.parse(sequential.get(frame));
        const weights = new Map(evaluation.morphs.map((entry) => [entry.definition, entry.weight]));
        assert.equal(weights.get(2), 0, `the right lid stays open at ${frame}`);
        assert.ok(Math.abs(weights.get(1) - (frame - 12) / 8) < 1e-4, `the left lid follows the key at ${frame}`);
        assert.equal(evaluation.frame, frame);
        assert.ok(Math.abs(evaluation.timeSeconds - frame / 24) < 1e-6, `time ${frame}/24`);
    }
    assert.equal(rigged.revision, base.revision + 1, 'sampling never edits the document');
    // Loop seams: repeat returns to the first key, ping-pong retraces.
    const seamClip = (name, loopMode) => ({
        name, length: 8, loopMode,
        tracks: [{ joint: 'root', keys: [{ at: 0, axis: [0, 0, 1], degrees: 0 }, { at: 8, axis: [0, 0, 1], degrees: 90 }] }],
        morphs: [{ definition: 1, morph: 'blink', keys: [{ at: 0, weight: 0 }, { at: 8, weight: 1 }] }],
    });
    const looped = rigged.edit([
        { kind: 'clip-add', clip: seamClip('loop', 'repeat') },
        { kind: 'clip-add', clip: seamClip('ping', 'ping-pong') },
    ]).document;
    const substance = (evaluation) => ({ joints: evaluation.joints, morphs: evaluation.morphs, objects: evaluation.objects });
    assert.deepEqual(substance(looped.evaluate({ clip: { name: 'loop', frame: 8 } })), substance(looped.evaluate({ clip: { name: 'loop', frame: 0 } })), 'the repeat seam equals the first key');
    assert.deepEqual(substance(looped.evaluate({ clip: { name: 'loop', frame: 12 } })), substance(looped.evaluate({ clip: { name: 'loop', frame: 4 } })), 'a repeat wraps by the clip length');
    assert.deepEqual(substance(looped.evaluate({ clip: { name: 'ping', frame: 16 } })), substance(looped.evaluate({ clip: { name: 'ping', frame: 0 } })), 'a full ping-pong cycle returns to rest');
    assert.deepEqual(substance(looped.evaluate({ clip: { name: 'ping', frame: 12 } })), substance(looped.evaluate({ clip: { name: 'ping', frame: 4 } })), 'ping-pong retraces the forward frame');
    assert.notDeepEqual(looped.evaluate({ clip: { name: 'ping', frame: 8 } }).joints, looped.evaluate({ clip: { name: 'ping', frame: 0 } }).joints, 'the ping-pong end is the far key');
    // Save and reopen produce the same evaluation and the same pixels.
    const saved = looped.text;
    const reopened = ModelDocument.open(saved);
    const camera = { eye: [200, 60, 600], target: [200, 10, 0], projection: { kind: 'orthographic', verticalSize: 200 } };
    const byClip = looped.render({ camera, width: 64, height: 64, passes: ['clay'], clip: { name: 'wink', frame: 15 } });
    const replay = reopened.render({ camera, width: 64, height: 64, passes: ['clay'], clip: { name: 'wink', frame: 15 } });
    const reopenedEvaluation = reopened.evaluate({ clip: { name: 'wink', frame: 15 } });
    const savedEvaluation = JSON.parse(sequential.get(15));
    assert.deepEqual(
        substance(reopenedEvaluation),
        { joints: savedEvaluation.joints, morphs: savedEvaluation.morphs, objects: savedEvaluation.objects },
        'reopen evaluation is identical',
    );
    assert.deepEqual(replay.png('clay'), byClip.png('clay'), 'reopen render is byte-identical');
    // The explicit pose entry (turn + translation) reaches the same picture as a
    // rotation and translation clip without a morph channel.
    const turnClip = {
        name: 'turn', length: 4, loopMode: 'once',
        tracks: [{ joint: 'root', keys: [{ at: 0, axis: [0, 0, 1], degrees: 0 }, { at: 4, axis: [0, 0, 1], degrees: 30 }] }],
        translations: [{ joint: 'root', keys: [{ at: 0, offset: [0, 0, 0] }, { at: 4, offset: [0, 0, 20] }] }],
    };
    const turned = reopened.edit([{ kind: 'clip-add', clip: turnClip }]).document;
    const turnedPng = turned.render({ camera, width: 64, height: 64, passes: ['clay'], clip: { name: 'turn', frame: 2 } });
    const posePng = turned.render({
        camera, width: 64, height: 64, passes: ['clay'],
        pose: {
            joints: [{ name: 'root', head: [0, 0, 0], tail: [0, 100, 0], up: [0, 0, 1] }],
            rotations: [{ joint: 'root', axis: [0, 0, 1], degrees: 15 }],
            translations: [{ joint: 'root', offset: [0, 0, 10] }],
        },
    });
    assert.deepEqual(posedBytes(turnedPng), posedBytes(posePng), 'clip and pose entries share one evaluation');
    // Refusals leave the document and the successful outputs untouched.
    const before = turned.text;
    assert.throws(() => turned.evaluate({ clip: { name: 'wink', frame: 11 } }), /outside the window/);
    assert.throws(() => turned.edit([{ kind: 'delete-vertices', definition: 1, vertices: [0] }]), /not alive|moves vertex/);
    assert.throws(() => turned.edit([{ kind: 'add-material', name: 'x', color: '#000' }], { base: reopened.revision - 1 }), /stale_revision/);
    assert.equal(turned.text, before, 'a refused call never rewrites the document');
    const intact = turned.evaluate({ clip: { name: 'wink', frame: 15 } });
    assert.deepEqual(
        substance(intact),
        { joints: savedEvaluation.joints, morphs: savedEvaluation.morphs, objects: savedEvaluation.objects },
        'the last good evaluation is intact',
    );
    assert.deepEqual(posedBytes(turned.render({ camera, width: 64, height: 64, passes: ['clay'], clip: { name: 'turn', frame: 2 } })), posedBytes(turnedPng), 'the last good picture is intact');
    function posedBytes(image) {
        return Buffer.from(image.png('clay'));
    }
});

test('a check reports rest reconstruction, strain, hinge limits and anchor slide', () => {
    const empty = createDocument();
    const base = empty.edit([
        { kind: 'add-boxy', name: 'crate', size: [100, 100, 100] },
        { kind: 'place', name: 'crate', definition: 0, transform: { translation: [300, 0, 0], rotation: [0, 0, Math.sin(Math.PI / 12), Math.cos(Math.PI / 12)] } },
        {
            kind: 'skeleton-set',
            joints: [
                { name: 'root', head: [0, 0, 0], tail: [0, 100, 0], up: [0, 0, 1], hinge: { axis: [0, 0, 1], low: -10, high: 10 } },
                { name: 'child', parent: 'root', head: [0, 100, 0], tail: [0, 200, 0], up: [0, 0, 1] },
            ],
        },
    ]).document;
    const corner = base.vertices(0)[0].id;
    const rigged = base.edit([
        { kind: 'set-weights', definition: 0, weights: base.vertices(0).map((vertex) => ({ vertex: vertex.id, influences: [{ joint: 0, weight: 0.5 }, { joint: 1, weight: 0.5 }] })) },
        { kind: 'morph-add', definition: 0, morph: { name: 'lift', weight: 0, offsets: [{ vertex: base.vertices(0).find((vertex) => vertex.position[1] > 0).id, offset: [0, 10, 0] }] } },
        {
            kind: 'clip-add',
            clip: {
                name: 'wave', length: 4, loopMode: 'once', window: { start: 10, len: 4, loopMode: 'once' },
                tracks: [{ joint: 'root', keys: [{ at: 0, axis: [0, 0, 1], degrees: 0 }, { at: 4, axis: [0, 0, 1], degrees: 30 }] }],
                translations: [{ joint: 'root', keys: [{ at: 0, offset: [0, 0, 0] }, { at: 4, offset: [0, 0, 20] }] }],
                morphs: [{ definition: 0, morph: 'lift', keys: [{ at: 0, weight: 0 }, { at: 4, weight: 1 }] }],
            },
        },
    ]).document;
    const anchors = [{ name: 'corner', object: 'crate', vertex: corner }];
    const rest = rigged.check({ anchors });
    assert.equal(rest.ok, true, `rest findings: ${JSON.stringify(rest.findings)}`);
    assert.ok(rest.rest.maxErrorMm < 1e-3, `non-identity placement restores: ${rest.rest.maxErrorMm}`);
    assert.equal(rest.rest.objects, 1);
    assert.equal(rest.topology.length, 1);
    assert.equal(rest.topology[0].closed, true);
    assert.equal(rest.weights.valid, true);
    assert.equal(rest.weights.boundVertices, 8);
    assert.equal(rest.weights.maxInfluences, 2);
    assert.ok(rest.weights.maxSumError < 1e-6);
    assert.equal(rest.morphs.length, 1);
    assert.ok(Math.abs(rest.strain.maxStretch - 1) < 1e-5, `rest has no strain: ${rest.strain.maxStretch}`);
    assert.equal(rest.strain.flippedFaces, 0);
    assert.ok(rest.anchors[0].displacementMm < 1e-4);
    // Project frame 12 is local frame 2: 15 degrees breaks the ±10 degree hinge,
    // lifts the root 10 mm and half-opens the shape key.
    const posed = rigged.check({ clip: { name: 'wave', frame: 12 }, anchors });
    assert.equal(posed.ok, false);
    assert.deepEqual(posed.limits.map((entry) => entry.joint), ['root']);
    assert.ok(posed.findings.some((finding) => finding.code === 'joint_limit'));
    assert.ok(posed.anchors[0].displacementMm > 10, `anchor slide: ${posed.anchors[0].displacementMm}`);
    assert.ok(posed.strain.maxStretch > 1.001, `the half key strains edges: ${posed.strain.maxStretch}`);
    assert.equal(posed.strain.flippedFaces, 0);
    assert.equal(posed.strain.degenerateFaces, 0);
    // A turn inside the hinge range passes and reports the same anchor identity.
    const inside = rigged.check({
        pose: {
            joints: [
                { name: 'root', head: [0, 0, 0], tail: [0, 100, 0], up: [0, 0, 1], hinge: { axis: [0, 0, 1], low: -10, high: 10 } },
                { name: 'child', parent: 'root', head: [0, 100, 0], tail: [0, 200, 0], up: [0, 0, 1] },
            ],
            rotations: [{ joint: 'root', axis: [0, 0, 1], degrees: 5 }],
        },
        anchors,
    });
    assert.equal(inside.ok, true);
    assert.deepEqual(inside.limits, []);
    assert.ok(inside.anchors[0].displacementMm > 0.1);
    assert.throws(() => rigged.check({ clip: { name: 'wave', frame: 12 }, pose: { joints: [] } }), /not both/);
    assert.throws(() => rigged.check({ anchors: [{ name: 'x', object: 'ghost', vertex: 0 }] }), /missing placement/);
});

test('per-vertex strokes and smoothing sculpt a mesh while keeping vertex ids', () => {
    const document = crate();
    const vertices = document.vertices(0);
    const top = vertices.filter((vertex) => vertex.position[1] > 0);
    const stroked = document.edit([{
        kind: 'move-vertices',
        definition: 0,
        moves: top.map((vertex, index) => ({ vertex: vertex.id, delta: [index * 2, 5, 0] })),
    }]);
    assert.equal(stroked.results[0].moved, 4);
    const moved = stroked.document.vertices(0);
    top.forEach((vertex, index) => {
        const after = moved.find((entry) => entry.id === vertex.id).position;
        assert.equal(after[0], vertex.position[0] + index * 2);
        assert.equal(after[1], vertex.position[1] + 5);
    });
    assert.deepEqual(moved.map((vertex) => vertex.id), vertices.map((vertex) => vertex.id), 'ids never renumber');
    assert.throws(() => document.edit([{ kind: 'move-vertices', definition: 0, delta: [0, 1, 0] }]), /no vertices to move/);
    assert.throws(() => document.edit([{ kind: 'move-vertices', definition: 0, vertices: [0], delta: [0, 1, 0], moves: [{ vertex: 0, delta: [0, 1, 0] }] }]), /either `delta` or `moves`/);
    // Smoothing only moves the selected vertex toward its ring average.
    const smoothed = document.edit([{ kind: 'smooth-vertices', definition: 0, vertices: [0], iterations: 1, strength: 1 }]);
    const smoothedCorner = smoothed.document.vertices(0).find((vertex) => vertex.id === 0).position;
    const original = vertices.find((vertex) => vertex.id === 0).position;
    assert.ok(smoothedCorner[0] > original[0] && smoothedCorner[1] > original[1] && smoothedCorner[2] > original[2], `corner relaxes inward: ${original} -> ${smoothedCorner}`);
    const untouched = smoothed.document.vertices(0).filter((vertex) => vertex.id !== 0);
    for (const vertex of untouched) {
        assert.deepEqual(vertex.position, vertices.find((entry) => entry.id === vertex.id).position, 'only the selected vertex moves');
    }
    assert.throws(() => document.edit([{ kind: 'smooth-vertices', definition: 0, vertices: [0], strength: 2 }]), /outside \[0, 1\]/);
    assert.throws(() => document.edit([{ kind: 'smooth-vertices', definition: 0, vertices: [99] }]), /does not exist/);
});

test('an instance material override repaints only that placement in views and GLB', () => {
    const placed = crate().edit([
        { kind: 'place', name: 'crate-b', definition: 0, transform: { translation: [300, 0, 0] } },
        { kind: 'add-material', name: 'ember', color: '#ff0000' },
    ]).document;
    const { document: overridden, results } = placed.edit([{ kind: 'override-material', object: 1, slot: 0, material: 1 }]);
    assert.deepEqual(results[0], { kind: 'override-material', object: 1, slot: 0, material: 1 });
    assert.deepEqual(overridden.summary().objects[0].materialOverrides, []);
    assert.deepEqual(overridden.summary().objects[1].materialOverrides, [{ slot: 0, material: 1 }]);
    const camera = { eye: [150, 0, 5000], target: [150, 0, 0], projection: { kind: 'orthographic', verticalSize: 200 } };
    const rendered = overridden.render({ camera, width: 128, height: 64, passes: ['material', 'objectId'] });
    const png = decodePng(rendered.png('material'));
    const left = png.pixel(16, 32);
    const right = png.pixel(112, 32);
    assert.ok(Math.abs(left[0] - left[1]) < 20 && Math.abs(left[1] - left[2]) < 20, `the first crate stays neutral grey: ${left}`);
    assert.ok(right[0] > right[1] + 40 && right[0] > right[2] + 40, `the second crate takes the ember override: ${right}`);
    // Picking still names the original placement ids.
    const ids = decodePng(rendered.png('objectId'));
    assert.deepEqual(ids.pixel(16, 32).slice(0, 3), objectIdColor(0));
    assert.deepEqual(ids.pixel(112, 32).slice(0, 3), objectIdColor(1));
    // Clearing the override restores the shared grey material.
    const cleared = overridden.edit([{ kind: 'override-material', object: 1, slot: 0 }]);
    assert.deepEqual(cleared.results[0], { kind: 'override-material', object: 1, slot: 0, material: null });
    const grey = decodePng(cleared.document.render({ camera, width: 128, height: 64, passes: ['material'] }).png('material'));
    const restored = grey.pixel(112, 32);
    assert.ok(Math.abs(restored[0] - restored[1]) < 20 && Math.abs(restored[1] - restored[2]) < 20, `the override is cleared: ${restored}`);
    assert.throws(() => placed.edit([{ kind: 'override-material', object: 1, slot: 0, material: 9 }]), /material slot 9 does not exist/);
    assert.throws(() => placed.edit([{ kind: 'override-material', object: 7, slot: 0, material: 1 }]), /object 7 does not exist/);
    // Save and reload keep the per-placement override.
    const reopened = ModelDocument.open(overridden.text);
    assert.deepEqual(reopened.summary().objects[1].materialOverrides, [{ slot: 0, material: 1 }]);
    const reloaded = decodePng(reopened.render({ camera, width: 128, height: 64, passes: ['material'] }).png('material')).pixel(112, 32);
    assert.ok(reloaded[0] > reloaded[1] + 40, 'the reopened render keeps the override');
    // The GLB writes a material variant mesh for the overridden placement.
    const glb = overridden.exportGlb();
    const json = JSON.parse(glb.subarray(20, 20 + glb.readUInt32LE(12)).toString('utf8'));
    assert.equal(json.meshes.length, 2, 'one mesh variant per distinct material set');
    const nodes = json.nodes.filter((node) => node.mesh !== undefined);
    assert.notEqual(nodes[0].mesh, nodes[1].mesh);
    assert.equal(json.meshes[nodes[0].mesh].primitives[0].material, 0);
    assert.equal(json.meshes[nodes[1].mesh].primitives[0].material, 1);
    // A pose render keeps the override through the evaluated view.
    const posed = overridden.render({
        camera, width: 128, height: 64, passes: ['material', 'objectId'],
        pose: {
            joints: [{ name: 'root', head: [0, 0, 0], tail: [0, 100, 0], up: [0, 0, 1] }],
            rotations: [{ joint: 'root', axis: [0, 0, 1], degrees: 20 }],
        },
    });
    const posedPng = decodePng(posed.png('material'));
    const colored = [];
    for (let y = 0; y < posedPng.height; y += 1) {
        for (let x = 0; x < posedPng.width; x += 1) {
            const pixel = posedPng.pixel(x, y);
            if (pixel[0] > pixel[1] + 40) colored.push(pixel);
        }
    }
    assert.ok(colored.length > 20, 'the rotated ember crate is painted in the pose render');
});

test('a model module places namespaced geometry and nested modules at ports', () => {
    const Horn = defineModel({
        key: 'creatures/horn',
        params: { length: param.length({ default: 60, min: 10, max: 200 }) },
        build(m, p) {
            m.edit([
                { kind: 'add-boxy', name: 'horn', size: [10, p.length, 10] },
                { kind: 'place', name: 'horn', definition: 0, transform: { translation: [0, p.length / 2, 0] } },
            ]);
            return { ports: { tip: { point: [0, p.length, 0] } } };
        },
    });
    const Character = defineModel({
        key: 'characters/demo',
        params: { scale: param.scalar({ default: 1, min: 0.1, max: 10 }) },
        build(m, p) {
            m.edit([
                { kind: 'add-boxy', name: 'body', size: [100, 200, 100] },
                { kind: 'place', name: 'body', definition: 0, transform: { translation: [0, 100 * p.scale, 0] } },
            ]);
            const base = m.port([0, 200 * p.scale, 0], { rotation: [0, 0, Math.sin(Math.PI / 4), Math.cos(Math.PI / 4)] });
            const left = m.place(Horn, { key: 'horn.L', params: { length: 80 }, at: base, local: { translation: [40, 0, 0] } });
            m.place(Horn, { key: 'horn.R', params: { length: 60 }, at: base, local: { translation: [-40, 0, 0] } });
            return { ports: { leftTip: left.ports.tip } };
        },
    });
    const project = Project.create();
    const hero = project.model.place(Character, { key: 'hero', params: { scale: 2 } });
    assert.equal(hero.path, 'hero');
    assert.equal(hero.definitionKey, 'characters/demo');
    assert.deepEqual(hero.params, { scale: 2 });
    assert.equal(hero.objects.length, 3, 'one body and two horn placements');
    assert.equal(project.models().length, 3, 'the registry tracks the root and both nested modules');
    assert.equal(project.model.inspect('hero/horn.L').definitionKey, 'creatures/horn');
    assert.deepEqual(project.inspectModel('hero/horn.R').params, { length: 60 });
    const summary = project.current().summary();
    assert.deepEqual(summary.objects.map((object) => object.name), ['hero/body', 'hero/horn.L/horn', 'hero/horn.R/horn']);
    const bounds = (name) => summary.objects.find((object) => object.name === name).worldBounds;
    const body = bounds('hero/body');
    assert.deepEqual(body, { min: [-50, 100, -50], max: [50, 300, 50] }, 'scale two places the body at y = 200');
    const left = bounds('hero/horn.L/horn');
    const right = bounds('hero/horn.R/horn');
    assert.ok(left.max[0] - left.min[0] > right.max[0] - right.min[0] + 10, 'the longer horn is longer along the port-turned axis');
    assert.ok(left.max[1] > 350 && right.max[1] > 350, `horns attach above the body: ${left.max} ${right.max}`);
    assert.ok(hero.ports.leftTip.point[1] > 400, `returned ports live in host space: ${hero.ports.leftTip.point}`);
    // Validation and duplicate paths refuse without moving the project revision.
    const revision = project.revision;
    assert.throws(() => project.model.place(Character, { key: 'hero' }), /already exists/);
    assert.throws(() => project.placeModel(Horn, { params: { length: 999 } }), /above 200/);
    assert.throws(() => project.placeModel(Horn, { params: { bogus: 1 } }), /unknown parameter/);
    assert.equal(project.revision, revision, 'a refused placement leaves the revision alone');
    assert.equal(project.edit([{ kind: 'add-material', name: 'x', color: '#fff' }]).document.revision, revision + 1, 'the project keeps editing after refusals');
});

test('placed model records persist through save and reopen', () => {
    const Horn = defineModel({
        key: 'creatures/horn',
        params: { length: param.length({ default: 60, min: 10, max: 200 }) },
        build(m, p) {
            m.edit([
                { kind: 'add-boxy', name: 'horn', size: [10, p.length, 10] },
                { kind: 'place', name: 'horn', definition: 0, transform: { translation: [0, p.length / 2, 0] } },
            ]);
            return { ports: { tip: { point: [0, p.length, 0] } } };
        },
    });
    const Character = defineModel({
        key: 'characters/demo',
        params: { scale: param.scalar({ default: 1, min: 0.1, max: 10 }) },
        build(m, p) {
            m.edit([
                { kind: 'add-boxy', name: 'body', size: [100, 200, 100] },
                { kind: 'place', name: 'body', definition: 0, transform: { translation: [0, 100 * p.scale, 0] } },
            ]);
            const base = m.port([0, 200 * p.scale, 0]);
            const left = m.place(Horn, { key: 'horn.L', params: { length: 80 }, at: base, local: { translation: [40, 0, 0] } });
            m.place(Horn, { key: 'horn.R', params: { length: 60 }, at: base, local: { translation: [-40, 0, 0] } });
            return { ports: { leftTip: left.ports.tip } };
        },
    });
    const project = Project.create();
    const hero = project.placeModel(Character, { key: 'hero', params: { scale: 2 } });
    assert.equal(project.current().summary().models.length, 3, 'one record per placed instance');
    const record = project.current().models().find((entry) => entry.path === 'hero/horn.R');
    assert.deepEqual(record.params, [{ name: 'length', number: 60 }]);
    assert.deepEqual(record.definitions, [project.current().models().find((entry) => entry.path === 'hero/horn.R').definitions[0]]);
    const reopened = Project.open(project.current().text);
    assert.equal(reopened.models().length, 3, 'reopen restores the model registry');
    assert.equal(reopened.inspectModel('hero').definitionKey, 'characters/demo');
    assert.deepEqual(reopened.inspectModel('hero').params, { scale: 2 });
    assert.deepEqual(reopened.inspectModel('hero/horn.R').params, { length: 60 });
    assert.deepEqual(reopened.inspectModel('hero').objects, [...hero.objects]);
    assert.deepEqual(reopened.inspectModel('hero').ports.leftTip.point, hero.ports.leftTip.point);
    assert.throws(() => reopened.placeModel(Character, { key: 'hero' }), /already exists/, 'duplicate paths are refused after reopen');
    const forgotten = reopened.edit([{ kind: 'forget-model', path: 'hero/horn.R' }]);
    assert.equal(forgotten.results[0].removed, true);
    assert.equal(forgotten.results[0].models, 2);
    assert.equal(forgotten.changed.models, 'changed');
    assert.equal(reopened.current().models().length, 2);
});

test('a root model instance rebuilds with new parameters while keeping its path', () => {
    const Box = defineModel({
        key: 'test/box',
        params: { width: param.length({ default: 10, min: 1, max: 100 }) },
        build(m, p) {
            m.edit([
                { kind: 'add-boxy', name: 'body', size: [p.width, 10, 10] },
                { kind: 'place', name: 'body', definition: 0 },
            ]);
            return { ports: { tip: { point: [p.width / 2, 0, 0] } } };
        },
    });
    const project = Project.create();
    const placed = project.placeModel(Box, { key: 'crate', params: { width: 20 } });
    const first = project.reconfigureModel(placed, Box, { width: 40 });
    assert.equal(first.path, 'crate');
    assert.equal(first.key, 'crate');
    assert.deepEqual(first.params, { width: 40 });
    assert.deepEqual(first.ports.tip.point, [20, 0, 0]);
    assert.notDeepEqual(first.objects, placed.objects, 'new placements replace the old ones');
    const summary = project.current().summary();
    assert.equal(summary.counts.objects, 1);
    assert.equal(summary.counts.definitions, 1);
    assert.equal(summary.previews[0].bounds.max[0], 20);
    assert.equal(project.models().length, 1);
    assert.deepEqual(project.current().models()[0].params, [{ name: 'width', number: 40 }]);
    // Invalid parameters fail before touching the document or the registry.
    const revision = project.revision;
    assert.throws(() => project.model.reconfigure('crate', Box, { width: 999 }), /above 100/);
    assert.equal(project.revision, revision);
    assert.deepEqual(project.inspectModel('crate').params, { width: 40 });
    // A clip driving the old placement refuses the rebuild and changes nothing.
    project.edit([{ kind: 'clip-add', clip: { name: 'slide', length: 6, objects: [{ object: 'crate/body', keys: [{ at: 0, offset: [0, 0, 0] }] }] } }]);
    const drivenRevision = project.revision;
    assert.throws(() => project.reconfigureModel('crate', Box, { width: 30 }), /driven by clip `slide`/);
    assert.equal(project.revision, drivenRevision);
    assert.equal(project.inspectModel('crate').params.width, 40);
    project.edit([{ kind: 'clip-remove', name: 'slide' }]);
    const rebuilt = project.reconfigureModel('crate', Box, { width: 30 });
    assert.equal(rebuilt.objects.length, 1);
    assert.equal(project.current().summary().previews[0].bounds.max[0], 15);
    // The options-shaped call resolves the registered definition by asset key.
    const refined = project.model.reconfigure('crate', { params: { width: 25 } });
    assert.deepEqual(refined.params, { width: 25 });
    assert.deepEqual(refined.ports.tip.point, [12.5, 0, 0]);
    // Reopening keeps the latest parameters.
    const reopened = Project.open(project.current().text);
    assert.deepEqual(reopened.inspectModel('crate').params, { width: 25 });
    // Nested instances rebuild their root with the child override applied.
    const Character = defineModel({
        key: 'test/character',
        build(m) {
            m.edit([
                { kind: 'add-boxy', name: 'body', size: [10, 10, 10] },
                { kind: 'place', name: 'body', definition: 0 },
            ]);
            const arm = m.place(Box, { key: 'arm', params: { width: 20 }, local: { translation: [10, 0, 0] } });
            return { ports: { armTip: arm.ports.tip } };
        },
    });
    const nested = Project.create();
    nested.placeModel(Character, { key: 'hero' });
    assert.deepEqual(nested.inspectModel('hero').ports.armTip.point, [20, 0, 0]);
    const armRebuilt = nested.model.reconfigure('hero/arm', { params: { width: 30 } });
    assert.equal(armRebuilt.path, 'hero/arm');
    assert.equal(armRebuilt.params.width, 30);
    assert.deepEqual(nested.inspectModel('hero').ports.armTip.point, [25, 0, 0], 'the parent port follows the nested rebuild');
    assert.equal(nested.current().summary().objects.find((object) => object.name === 'hero/arm/body').worldBounds.max[0], 25, 'the nested geometry keeps its parent placement');
    nested.undo();
    assert.equal(nested.inspectModel('hero/arm').params.width, 20, 'one undo restores the nested parameters');
    assert.deepEqual(nested.inspectModel('hero').ports.armTip.point, [20, 0, 0]);
    const Arm2 = defineModel({
        key: 'test/arm2',
        params: { width: param.length({ default: 10, min: 1, max: 100 }) },
        build(m, p) {
            m.edit([
                { kind: 'add-boxy', name: 'body', size: [p.width, 8, 8] },
                { kind: 'place', name: 'body', definition: 0 },
            ]);
            return { ports: { tip: { point: [p.width / 2, 0, 0] } } };
        },
    });
    const swappedNested = nested.replaceModel('hero/arm', Arm2, { params: { width: 14 } });
    assert.equal(swappedNested.definitionKey, 'test/arm2');
    assert.equal(nested.inspectModel('hero').definitionKey, 'test/character', 'the root keeps its definition');
    assert.equal(nested.inspectModel('hero/arm').params.width, 14);
    nested.undo();
    assert.equal(nested.inspectModel('hero/arm').definitionKey, 'test/box');
    const nestedRevision = nested.revision;
    assert.throws(() => nested.replaceModel('hero/ghost', Arm2), /does not exist/);
    assert.equal(nested.revision, nestedRevision);
});

test('a transaction groups several edits into one undo step and rolls back on failure', () => {
    const project = Project.create();
    project.transaction(() => {
        project.edit([{ kind: 'add-boxy', name: 'a', size: [10, 10, 10] }]);
        project.edit([{ kind: 'add-boxy', name: 'b', size: [10, 10, 10] }]);
    });
    assert.equal(project.current().summary().counts.definitions, 2);
    assert.equal(project.canUndo, true);
    project.undo();
    assert.equal(project.current().summary().counts.definitions, 0);
    assert.equal(project.canUndo, false);
    const revision = project.revision;
    assert.throws(
        () =>
            project.transaction(() => {
                project.edit([{ kind: 'add-boxy', name: 'c', size: [10, 10, 10] }]);
                throw new Error('boom');
            }),
        /boom/,
    );
    assert.equal(project.revision, revision);
    assert.equal(project.current().summary().counts.definitions, 0);
    assert.equal(project.canUndo, false);
});

test('a preserved rebuild carries weights, clips, face materials and overrides by part name', () => {
    const project = Project.create();
    project.model.place(AnimeSoftHead, { key: 'head', params: { faceWidth: 1 } });
    const original = project.current().summary();
    const defId = (name) => {
        const preview = original.previews.find((entry) => entry.name === name);
        assert.ok(preview, `definition ${name}`);
        return preview.definition;
    };
    const objectId = (name) => {
        const object = original.objects.find((entry) => entry.name === name);
        assert.ok(object, `object ${name}`);
        return object.id;
    };
    const faceDefinition = defId('head/face');
    const lidDefinition = defId('head/eyelid.L');
    const faceVertices = project.current().vertices(faceDefinition);
    const lidVertices = project.current().vertices(lidDefinition);
    const skeleton = [{ name: 'root', head: [0, 0, 0], tail: [0, -10, 0], up: [0, 0, 1] }];
    const material = project.edit([{ kind: 'add-material', name: 'skin', color: '#f2d7c8' }]).results[0].slot;
    const fullBounds = { kind: 'bounds', min: [-500, -500, -500], max: [500, 500, 500] };
    project.edit([
        { kind: 'skeleton-set', joints: skeleton },
        {
            kind: 'set-weights',
            definition: faceDefinition,
            weights: faceVertices.map((vertex) => ({ vertex: vertex.id, influences: [{ joint: 0, weight: 1 }] })),
        },
        {
            kind: 'set-weights',
            definition: lidDefinition,
            weights: lidVertices.map((vertex) => ({ vertex: vertex.id, influences: [{ joint: 0, weight: 1 }] })),
        },
        { kind: 'assign-material', definition: faceDefinition, by: fullBounds, slot: material },
        { kind: 'override-material', object: objectId('head/face'), slot: 0, material },
        { kind: 'show-object', object: objectId('head/ear.L'), visible: false },
        { kind: 'morph-weight', definition: lidDefinition, name: 'blink', weight: 0.25 },
        {
            kind: 'clip-add',
            clip: {
                name: 'blink',
                length: 10,
                morphs: [{ definition: lidDefinition, morph: 'blink', keys: [{ at: 0, weight: 0 }, { at: 5, weight: 1 }, { at: 10, weight: 0 }] }],
            },
        },
        {
            kind: 'clip-add',
            clip: { name: 'bob', length: 10, objects: [{ object: 'head/face', keys: [{ at: 0, offset: [0, 0, 0] }, { at: 5, offset: [0, 0, 4] }] }] },
        },
    ]);
    const widthBefore = project.current().summary().previews.find((entry) => entry.name === 'head/face').bounds.max[0];
    const rebuilt = project.model.reconfigure('head', { params: { faceWidth: 1.12, eyeCornerTilt: 6 }, preserve: true });
    assert.equal(rebuilt.definitionKey, 'heads/anime-soft');
    assert.equal(rebuilt.params.faceWidth, 1.12);
    const state = JSON.parse(project.current().text);
    const freshName = (id) => state.definitions.find((entry) => entry.id === id)?.name;
    const faceAfter = state.definitions.find((entry) => freshName(entry.id) === 'head/face');
    const lidAfter = state.definitions.find((entry) => freshName(entry.id) === 'head/eyelid.L');
    assert.ok(rebuilt.definitions.includes(faceAfter.id) && rebuilt.definitions.includes(lidAfter.id), 'the new definitions belong to the instance');
    assert.notEqual(faceAfter.id, faceDefinition, 'geometry definitions were rebuilt');
    assert.equal(faceAfter.weights.length, faceVertices.length, 'skin weights follow the rebuilt part');
    assert.ok(faceAfter.mesh.faces.every((face) => face.material === material), 'face materials follow the part');
    assert.equal(lidAfter.morphs.find((morph) => morph.name === 'blink').weight, 0.25, 'morph weights follow the part');
    const faceObject = state.objects.find((entry) => entry.name === 'head/face');
    assert.equal(faceObject.material_overrides['0'], material, 'placement material overrides follow');
    assert.equal(state.objects.find((entry) => entry.name === 'head/ear.L').visible, false, 'hidden placements stay hidden');
    const blink = state.clips.find((entry) => entry.name === 'blink');
    assert.equal(blink.morphs[0].definition, lidAfter.id, 'clip morph tracks point at the rebuilt definition');
    assert.ok(state.clips.some((entry) => entry.name === 'bob'), 'clip placement tracks survive');
    const evaluated = project.current().evaluate({ clip: { name: 'blink', frame: 5 } });
    assert.ok(evaluated.morphs.some((entry) => entry.morph === 'blink' && entry.weight > 0.99), 'the remapped clip still drives the blink');
    assert.ok(project.current().check().ok, 'the preserved character stays healthy');
    const widthAfter = project.current().summary().previews.find((entry) => entry.name === 'head/face').bounds.max[0];
    assert.ok(widthAfter > widthBefore + 2, 'the new face width reached the rebuilt geometry');
    project.undo();
    const restored = project.current().summary();
    assert.equal(restored.previews.find((entry) => entry.name === 'head/face').definition, faceDefinition, 'one undo restores the old definition ids');
    assert.ok(restored.clips.includes('blink') && restored.clips.includes('bob'));
    assert.equal(restored.objects.find((entry) => entry.name === 'head/ear.L').visible, false);
    project.redo();
    assert.ok(Math.abs(project.inspectModel('head').params.faceWidth - 1.12) < 1e-4, 'redo brings the rebuilt head back');
    project.model.reconfigure('head', { params: { irisColor: '#d04040' }, preserve: true });
    const recolored = JSON.parse(project.current().text);
    assert.equal(recolored.materials.filter((entry) => entry.name === 'head/iris-gray').length, 1, 'rebuilding reuses model materials');
    assert.ok(recolored.materials.some((entry) => entry.name === 'head/iris-gray' && entry.color === '#d04040'), 'a colour parameter updates the reused slot');
    project.undo();
    assert.equal(project.inspectModel('head').params.irisColor, '#666773', 'undo restores the previous material parameter');
    const strictRevision = project.revision;
    assert.throws(() => project.model.reconfigure('head', { params: { faceWidth: 1.05 } }), /driven by clip/);
    assert.equal(project.revision, strictRevision);
});

test('a part instance swaps definitions while carrying bindings and stays one undo step', () => {
    const Part = (key, build) =>
        defineModel({
            key,
            params: { length: param.length({ default: 20, min: 1, max: 100 }) },
            build(m, p) {
                build(m, p);
                m.edit([{ kind: 'place', name: 'shell', definition: 0 }]);
            },
        });
    const Long = Part('test/part-long', (m) => m.edit([{ kind: 'add-boxy', name: 'shell', size: [20, 10, 10] }]));
    const Short = Part('test/part-short', (m, p) => m.edit([{ kind: 'add-boxy', name: 'shell', size: [p.length, 10, 10] }]));
    const Other = defineModel({
        key: 'test/part-other',
        build(m) {
            m.edit([
                { kind: 'add-boxy', name: 'block', size: [8, 8, 8] },
                { kind: 'place', name: 'block', definition: 0 },
            ]);
        },
    });
    const project = Project.create();
    project.placeModel(Long, { key: 'part' });
    const siblingCommit = project.edit([{ kind: 'add-boxy', name: 'sibling', size: [30, 30, 30] }]);
    const siblingDefinition = siblingCommit.results[0].definition;
    project.edit([{ kind: 'place', name: 'sibling', definition: siblingDefinition, transform: { translation: [100, 0, 0] } }]);
    const siblingObject = project.current().summary().objects.find((entry) => entry.name === 'sibling').id;
    const summary = project.current().summary();
    const shellDefinition = summary.previews.find((entry) => entry.name === 'part/shell').definition;
    const material = project.edit([{ kind: 'add-material', name: 'red', color: '#cc3333' }]).results[0].slot;
    project.edit([
        { kind: 'skeleton-set', joints: [{ name: 'root', head: [0, 0, 0], tail: [0, -10, 0], up: [0, 0, 1] }] },
        {
            kind: 'set-weights',
            definition: shellDefinition,
            weights: project.current().vertices(shellDefinition).map((vertex) => ({ vertex: vertex.id, influences: [{ joint: 0, weight: 1 }] })),
        },
        { kind: 'assign-material', definition: shellDefinition, by: { kind: 'bounds', min: [-50, -50, -50], max: [50, 50, 50] }, slot: material },
        { kind: 'override-material', object: summary.objects.find((entry) => entry.name === 'part/shell').id, slot: 0, material },
        { kind: 'clip-add', clip: { name: 'slide', length: 8, objects: [{ object: 'part/shell', keys: [{ at: 0, offset: [0, 0, 0] }, { at: 4, offset: [0, 6, 0] }] }] } },
    ]);
    const beforeRevision = project.revision;
    const swapped = project.replaceModel('part', Short, { params: { length: 40 }, preserve: true });
    assert.equal(swapped.path, 'part');
    assert.equal(swapped.key, 'part');
    assert.equal(swapped.definitionKey, 'test/part-short');
    assert.equal(swapped.params.length, 40);
    const after = JSON.parse(project.current().text);
    const shell = after.definitions.find((entry) => entry.name === 'part/shell');
    assert.ok(swapped.definitions.includes(shell.id));
    assert.equal(shell.weights.length, 8, 'weights carry to the swapped definition');
    assert.ok(shell.mesh.faces.every((face) => face.material === material), 'face material follows the swap');
    const shellObject = after.objects.find((entry) => entry.name === 'part/shell');
    assert.equal(shellObject.material_overrides['0'], material);
    assert.ok(after.clips.some((entry) => entry.name === 'slide'), 'the clip survives the part swap');
    assert.equal(project.current().summary().objects.find((entry) => entry.name === 'sibling').id, siblingObject, 'siblings keep their ids and transform');
    assert.ok(project.current().summary().objects.find((entry) => entry.name === 'part/shell').worldBounds.max[0] === 20, 'the swapped part uses its own width');
    assert.equal(project.inspectModel('part').definitionKey, 'test/part-short');
    assert.equal(after.models.find((entry) => entry.path === 'part').definitionKey, 'test/part-short');
    project.undo();
    assert.equal(project.inspectModel('part').definitionKey, 'test/part-long');
    assert.equal(project.current().summary().objects.find((entry) => entry.name === 'part/shell').worldBounds.max[0], 10, 'one undo restores the long part');
    project.redo();
    assert.equal(project.current().summary().objects.find((entry) => entry.name === 'part/shell').worldBounds.max[0], 20);
    // A rebuilt part without matching names fails before leaving partial damage.
    const revision = project.revision;
    const text = project.current().text;
    assert.throws(() => project.replaceModel('part', Other, { preserve: true }), /no part with that name/);
    assert.equal(project.revision, revision);
    assert.equal(project.current().text, text);
    // Strict mode still refuses while a clip drives the old placement.
    assert.throws(() => project.replaceModel('part', Long, { params: { length: 24 } }), /driven by clip `slide`/);
    assert.equal(project.revision, revision);
    assert.ok(project.revision > beforeRevision);
});

test('placements and definitions can be removed once nothing references them', () => {
    const document = crate().edit([{ kind: 'clip-add', clip: { name: 'hop', length: 6, objects: [{ object: 'crate-a', keys: [{ at: 0, offset: [0, 10, 0] }] }] } }]).document;
    assert.throws(() => document.edit([{ kind: 'remove-object', object: 0 }]), /driven by clip `hop`/);
    assert.throws(() => document.edit([{ kind: 'remove-definition', definition: 0 }]), /still used by object `crate-a`/);
    const cleared = document.edit([{ kind: 'clip-remove', name: 'hop' }]).document;
    const withoutObject = cleared.edit([{ kind: 'remove-object', object: 0 }]);
    assert.deepEqual(withoutObject.results[0], { kind: 'remove-object', object: 0, name: 'crate-a' });
    assert.equal(withoutObject.document.summary().counts.objects, 0);
    assert.throws(() => withoutObject.document.edit([{ kind: 'remove-object', object: 0 }]), /does not exist/);
    const withoutDefinition = withoutObject.document.edit([{ kind: 'remove-definition', definition: 0 }]);
    assert.deepEqual(withoutDefinition.results[0], { kind: 'remove-definition', definition: 0, name: 'crate' });
    assert.equal(withoutDefinition.document.summary().counts.definitions, 0);
    assert.equal(withoutDefinition.changed.definitions[0].kind, 'removed');
    assert.throws(() => withoutDefinition.document.edit([{ kind: 'remove-definition', definition: 0 }]), /does not exist/);
});

test('colour parameters and face parameters reshape the head module', () => {
    const Tint = defineModel({
        key: 'test/tint',
        params: { paint: param.color({ default: '#112233' }) },
        build(m, p) {
            m.edit([{ kind: 'add-boxy', name: `box-${p.paint}`, size: [10, 10, 10] }]);
        },
    });
    const tinted = Project.create().placeModel(Tint, { params: { paint: '#aabbcc' } });
    assert.equal(tinted.params.paint, '#aabbcc');
    assert.throws(() => Project.create().placeModel(Tint, { params: { paint: 'red' } }), /#rrggbb/);

    const head = (params = {}) => {
        const project = Project.create();
        project.model.place(AnimeSoftHead, { key: 'head', params });
        return project.current();
    };
    const base = head();
    const basePreview = (name) => base.summary().previews.find((preview) => preview.name === name);
    const baseObject = (name) => base.summary().objects.find((object) => object.name === name);
    const spaced = head({ eyeSpacing: 1.15 });
    const wideIris = spaced.summary().previews.find((preview) => preview.name === 'head/iris.L');
    assert.ok(wideIris.bounds.min[0] > basePreview('head/iris.L').bounds.min[0] + 3, 'eye spacing moves the iris outward');
    const tilted = head({ eyeCornerTilt: 8 });
    assert.notDeepEqual(
        tilted.summary().objects.find((object) => object.name === 'head/eyelid.L').worldBounds,
        baseObject('head/eyelid.L').worldBounds,
        'the corner tilt turns the lid around the eye centre',
    );
    const browed = head({ browHeight: 4 });
    assert.ok(
        browed.summary().previews.find((preview) => preview.name === 'head/brow.L').bounds.max[1] > basePreview('head/brow.L').bounds.max[1] + 3,
        'brow height lifts the brow strand',
    );
    assert.notEqual(head({ mouthCorner: 1.25 }).text, base.text, 'mouth corner reshapes the smile shape key');
    const red = head({ irisColor: '#d04040' });
    assert.ok(red.summary().materials.some((slot) => slot.color.toLowerCase() === '#d04040'), 'iris colour reaches the material slot');
    assert.notEqual(red.text, base.text);
});

test('assign-material fills a face selection and reports the faces', () => {
    const document = crate();
    const { document: withSlot } = document.edit([{ kind: 'add-material', name: 'brass', color: '#cc9933' }]);
    const byBounds = withSlot.edit([
        { kind: 'assign-material', definition: 0, by: { kind: 'bounds', min: [-1e6, -1e6, -1e6], max: [1e6, 1e6, 1e6] }, slot: 1 },
    ]);
    assert.deepEqual(byBounds.results[0].faces, [0, 1, 2, 3, 4, 5], 'every face takes the slot');
    const obj = byBounds.document.exportObj({ definition: 0 });
    assert.ok(obj.includes('usemtl brass'), 'all six faces name brass');
    assert.ok(!obj.includes('usemtl default'), 'no face keeps the default slot');
    assert.equal(obj.split('\n').filter((line) => line.startsWith('f ')).length, 6, 'all six faces survive');
    const single = withSlot.edit([{ kind: 'assign-material', definition: 0, point: [0, 0, 50], slot: 1 }]);
    assert.deepEqual(single.results[0].faces, [single.results[0].face], 'one face when addressed by point');
    assert.throws(
        () => withSlot.edit([{ kind: 'assign-material', definition: 0, point: [0, 0, 50], by: { kind: 'ids', ids: [0] }, slot: 1 }]),
        /either `point` or `by`/,
    );
});

test('sculpt-field applies the standard Gaussian kernel with masks, thresholds and morph bakes', () => {
    const base = createDocument();
    const added = base.edit([
        {
            kind: 'add-mesh',
            name: 'sample',
            positions: [[0, 0, 0], [10, 0, 0], [0, 10, 0], [100, 0, 0]],
            faces: [[0, 1, 2]],
        },
    ]);
    const field = { center: [0, 0, 0], sigma: [10, 10, 10], displacement: [0, 0, 10], threshold: 0.01 };
    const { document: sculpted, results } = added.document.edit([{ kind: 'sculpt-field', definition: 0, fields: [field] }]);
    assert.equal(results[0].kind, 'sculpt-field');
    assert.equal(results[0].affected, 3, 'the far vertex sits below the threshold');
    assert.equal(results[0].layers.length, 1);
    assert.ok(Math.abs(results[0].layers[0].maxDisplacement - 10) < 1e-4);
    const vertices = sculpted.vertices(0);
    assert.ok(Math.abs(vertices[0].position[2] - 10) < 1e-4, 'the centre peak is one');
    const half = 10 * Math.exp(-0.5);
    assert.ok(Math.abs(vertices[1].position[2] - half) < 1e-4, `one sigma gives exp(-1/2): ${vertices[1].position}`);
    assert.ok(Math.abs(vertices[2].position[2] - half) < 1e-4, 'the second axis uses the same kernel');
    assert.equal(vertices[3].position[2], 0, 'the threshold keeps the far vertex still');

    const masked = sculpted.edit([
        {
            kind: 'sculpt-field',
            definition: 0,
            fields: [{ ...field, displacement: [0, 4, 0], mask: { kind: 'bounds', min: [5, -1, -1] } }],
        },
    ]);
    assert.equal(masked.results[0].affected, 1, 'only the vertex inside the bounds moves');
    assert.ok(masked.document.vertices(0)[1].position[1] > 0);
    assert.ok(Math.abs(masked.document.vertices(0)[0].position[1]) < 1e-6, 'the masked vertex stays put');

    const baked = sculpted.edit([{ kind: 'morph-field-add', definition: 0, name: 'lift', fields: [field] }]);
    assert.equal(baked.results[0].kind, 'morph-field-add');
    assert.equal(baked.results[0].index, 0);
    assert.equal(baked.results[0].offsets, 3, 'only moved vertices enter the key');
    assert.equal(baked.results[0].preview.morphs, 1);

    const symmetric = base.edit([
        {
            kind: 'add-mesh',
            name: 'pair',
            positions: [[10, 0, 0], [-10, 0, 0], [0, 10, 0], [0, 0, 10], [0, 0, -10]],
            faces: [[0, 1, 2], [0, 2, 3], [0, 3, 4], [0, 4, 2]],
        },
    ]);
    const mirrored = symmetric.document.edit([
        {
            kind: 'sculpt-field',
            definition: 0,
            fields: [{ center: [10, 0, 0], sigma: [10, 10, 10], displacement: [0, 0, 5], symmetry: 'mirror-x' }],
        },
    ]);
    const pair = mirrored.document.vertices(0);
    assert.ok(pair[0].position[2] > 5, 'the declared side moves');
    assert.ok(Math.abs(pair[0].position[2] - pair[1].position[2]) < 1e-5, 'the mirrored side answers the same z');

    assert.throws(
        () => added.document.edit([{ kind: 'sculpt-field', definition: 0, fields: [{ ...field, sigma: [0, 10, 10] }] }]),
        /sigma\.x/,
    );
    assert.throws(
        () => added.document.edit([{ kind: 'sculpt-field', definition: 0, fields: [{ ...field, sigma: [10, -1, 10] }] }]),
        /sigma\.y/,
    );
    assert.throws(
        () => added.document.edit([{ kind: 'sculpt-field', definition: 0, fields: [{ ...field, width: 10 }] }]),
        /unknown field/,
    );
    assert.throws(
        () => added.document.edit([{ kind: 'sculpt-field', definition: 0, fields: [{ ...field, basis: 'world' }] }]),
        /unknown field basis/,
    );
    assert.throws(
        () => added.document.edit([{ kind: 'sculpt-field', definition: 0, fields: [{ ...field, symmetry: 'mirror-y' }] }]),
        /unknown symmetry/,
    );
});

test('rotation morphs and axis-angle quaternions run natively', () => {
    const base = createDocument();
    const added = base.edit([
        { kind: 'add-mesh', name: 'lid', positions: [[10, 0, 0], [0, 0, 0], [0, 10, 0]], faces: [[0, 1, 2]] },
    ]);
    const turned = added.document.edit([
        { kind: 'morph-rotate-add', definition: 0, name: 'blink', pivot: [0, 0, 0], axis: [0, 0, 1], degrees: 90 },
    ]);
    assert.equal(turned.results[0].kind, 'morph-rotate-add');
    assert.equal(turned.results[0].offsets, 2, 'the pivot vertex does not move');
    assert.equal(turned.results[0].preview.morphs, 1);
    assert.throws(
        () => added.document.edit([
            { kind: 'morph-rotate-add', definition: 0, name: 'bad', pivot: [0, 0, 0], axis: [0, 0, 0], degrees: 90 },
        ]),
        /non-zero/,
    );
    const quarter = quaternionFromAxisAngle([0, 0, 1], 90);
    assert.ok(
        Math.abs(quarter[2] - Math.SQRT1_2) < 1e-5 && Math.abs(quarter[3] - Math.SQRT1_2) < 1e-5,
        `xyzw quarter turn: ${quarter}`,
    );
    const horn = composeQuaternions(quaternionFromAxisAngle([0, 0, 1], -26), quaternionFromAxisAngle([1, 0, 0], -18));
    assert.ok(Math.abs(Math.hypot(...horn) - 1) < 1e-5, `composition stays unit length: ${horn}`);
    assert.throws(() => quaternionFromAxisAngle([0, 0, 0], 90), /non-zero/);
});

test('procedural commands generate tubes, strands, ellipsoids and bezier tubes', () => {
    const base = createDocument();
    const { results } = base.edit([
        { kind: 'add-tube', name: 'horn', points: [[0, 0, 0], [0, 20, 0]], radii: [2, 1] },
        { kind: 'add-ellipsoid', name: 'eye', center: [0, 0, 0], radii: [4, 5, 6] },
        { kind: 'add-strand', name: 'lock', p0: [0, 0, 0], p1: [0, 10, 0], p2: [10, 10, 0], p3: [10, 0, 0], steps: 6, width: 2, thickness: 1 },
        { kind: 'add-bezier-tube', name: 'horn2', p0: [0, 0, 0], p1: [0, 5, 0], p2: [5, 5, 0], p3: [5, 0, 0], steps: 4, radii: [1, 1, 1, 1, 1] },
    ]);
    assert.equal(results[0].kind, 'add-tube');
    assert.equal(results[0].preview.vertices, 18, 'two octagon rings and two cap centres');
    assert.equal(results[1].preview.vertices, 146, 'nine latitude rings of sixteen and two poles');
    assert.equal(results[2].preview.vertices, 58);
    assert.equal(results[2].preview.faces, 64, 'six bands of eight and two caps');
    assert.equal(results[3].kind, 'add-bezier-tube');
    assert.equal(results[3].samples.length, 5);
    assert.ok(Math.abs(results[3].samples[2][0] - 2.5) < 1e-4 && Math.abs(results[3].samples[2][1] - 3.75) < 1e-4, `midpoint: ${results[3].samples[2]}`);
    assert.throws(() => base.edit([{ kind: 'add-ellipsoid', name: 'bad', center: [0, 0, 0], radii: [1, 0, 1] }]), /radii/);
    assert.throws(() => base.edit([{ kind: 'add-tube', name: 'bad', points: [[0, 0, 0], [0, 10, 0]], radii: [1] }]), /half widths/);
    assert.throws(
        () => base.edit([
            { kind: 'add-strand', name: 'bad', p0: [0, 0, 0], p1: [0, 1, 0], p2: [1, 1, 0], p3: [1, 0, 0], steps: 0, width: 1, thickness: 1 },
        ]),
        /steps/,
    );
});

test('auto-weights binds a mesh by inverse distance with diagnostics', () => {
    const base = createDocument();
    const prepared = base.edit([
        { kind: 'add-boxy', name: 'blob', size: [100, 100, 100] },
        {
            kind: 'skeleton-set',
            joints: [
                { name: 'root', head: [0, 0, 0], tail: [0, 10, 0], up: [0, 0, 1] },
                { name: 'tip', parent: 'root', head: [0, 10, 0], tail: [0, 20, 0], up: [0, 0, 1] },
            ],
        },
    ]);
    const bound = prepared.document.edit([
        {
            kind: 'auto-weights',
            definition: 0,
            segments: [
                { joint: 0, head: [-120, 0, 0], tail: [-80, 0, 0] },
                { joint: 1, head: [80, 0, 0], tail: [120, 0, 0] },
            ],
            bias: 5,
            power: 2,
            maxInfluences: 1,
        },
    ]);
    assert.equal(bound.results[0].kind, 'auto-weights');
    assert.equal(bound.results[0].bound, 8);
    assert.deepEqual(bound.results[0].unbound, []);
    assert.equal(bound.results[0].locked, 0);
    assert.equal(bound.results[0].preview.skinned, true);
    assert.equal(bound.results[0].preview.weightedVertices, 8);
    assert.throws(
        () => prepared.document.edit([
            { kind: 'auto-weights', definition: 0, segments: [{ joint: 0, head: [-120, 0, 0], tail: [-80, 0, 0] }], bias: 5, power: 2, maxDistance: 1 },
        ]),
        /unbound/,
    );
    assert.throws(
        () => prepared.document.edit([
            { kind: 'auto-weights', definition: 0, segments: [{ joint: 9, head: [0, 0, 0], tail: [0, 10, 0] }], bias: 5, power: 2 },
        ]),
        /joint 9/,
    );
});

test('a profile grid command samples keys and caps ends', () => {
    const base = createDocument();
    const angles = Array.from({ length: 8 }, (_, index) => (Math.PI * 2 * index) / 8);
    const profile = [
        { y: -50, rx: 10, rz: 12, zc: 0 },
        { y: 0, rx: 20, rz: 22, zc: -1 },
        { y: 50, rx: 8, rz: 9, zc: -2 },
    ];
    const made = base.edit([
        { kind: 'add-profile-grid', name: 'shell', profile, rows: 5, angles, closedU: true, caps: true, capOffset: 4, orient: true },
    ]);
    assert.equal(made.results[0].kind, 'add-profile-grid');
    assert.equal(made.results[0].preview.vertices, 5 * 8 + 2);
    assert.equal(made.results[0].preview.faces, 4 * 8 + 2 * 8);
    assert.throws(
        () => base.edit([{ kind: 'add-profile-grid', name: 'bad', profile, angles, closedU: false, caps: true }]),
        /closed/,
    );
});

test('patch commands build ruled sheets, ellipsoid caps and closed shells', () => {
    const base = createDocument();
    const leading = [{ points: [[0, 0, 0], [0, 0, 0], [20, 0, 0], [20, 0, 0]], weight: 1 }];
    const trailing = [{ points: [[0, 10, 0], [0, 10, 0], [20, 10, 0], [20, 10, 0]], weight: 1 }];
    const made = base.edit([
        { kind: 'add-ruled-patch', name: 'membrane', leading, trailing, rows: 5, columns: 5, billow: [0, 0, -8], ramp: 1 },
        {
            kind: 'add-ellipsoid-patch',
            name: 'iris',
            center: [0, 0, 63],
            radii: [20, 20, 8],
            coneAngle: 0.52,
            rings: 3,
            segments: 24,
        },
        {
            kind: 'add-ellipsoid-shell',
            name: 'lid',
            center: [0, 0, 63],
            outer: [24, 24, 10],
            inner: [22, 22, 9],
            thetaMin: -1,
            thetaMax: 1,
            columns: 15,
            rows: 4,
            edgeHeight: 0.5,
            edgeSlope: 0.92,
            edgePower: 1.55,
            topElevation: 1.52,
        },
    ]);
    assert.equal(made.results[0].kind, 'add-ruled-patch');
    assert.equal(made.results[0].preview.vertices, 25);
    assert.equal(made.results[0].preview.faces, 16);
    assert.ok(made.results[0].preview.bounds.min[2] < -7, 'the middle billows away from the chord');
    assert.equal(made.results[1].preview.vertices, 1 + 3 * 24);
    assert.equal(made.results[1].preview.faces, 3 * 24);
    assert.equal(made.results[2].preview.vertices, 2 * 4 * 15);
    assert.equal(made.results[2].preview.faces, 2 * 3 * 14 + 2 * 14 + 2 * 3);
    const report = made.document.diagnose({ definition: 2 });
    assert.equal(report.closed, true, 'the shell is a closed outward body');
});

test('presets store parts, params and overrides without copying meshes', () => {
    const project = Project.create();
    project.model.place(AnimeSoftHead, { key: 'head', params: { faceWidth: 1, withHair: 0 } });
    project.model.place(AnimeHairLong, { key: 'hair' });
    const material = project.edit([{ kind: 'add-material', name: 'hair-blue', color: '#7fa8ff' }]).results[0].slot;
    const hairCapId = project.current().summary().objects.find((object) => object.name === 'hair/cap').id;
    project.edit([{ kind: 'override-material', object: hairCapId, slot: 0, material }]);
    applyPreset(project, AnimeFacePresetB);
    assert.ok(Math.abs(project.inspectModel('head').params.faceWidth - 0.94) < 1e-4, 'the face preset changes the head');
    assert.equal(project.inspectModel('hair').definitionKey, 'hair/anime-long', 'the face preset leaves the hair part alone');
    project.undo();
    assert.equal(project.inspectModel('head').params.faceWidth, 1, 'one undo restores the previous face');
    applyPreset(project, AnimeHairPresetBob);
    assert.equal(project.inspectModel('hair').definitionKey, 'hair/anime-bob', 'the hair preset swaps the part definition');
    const swapped = project.current().summary();
    const newHairCap = swapped.objects.find((object) => object.name === 'hair/cap');
    assert.ok(newHairCap.materialOverrides.some((entry) => entry.slot === 0 && entry.material === material), 'placement overrides survive the part swap');
    project.undo();
    assert.equal(project.inspectModel('hair').definitionKey, 'hair/anime-long');
    const captured = capturePreset(project, 'custom-1', { paths: ['head', 'hair'], note: 'custom' });
    assert.equal(captured.schema, PRESET_SCHEMA);
    assert.equal(captured.parts.length, 2);
    assert.ok(captured.overrides.some((override) => override.object === 'hair/cap' && override.material === material));
    assert.ok(!JSON.stringify(captured).includes('"vertices"'), 'presets store no mesh data');
    const parsed = parsePreset(serializePreset(captured));
    assert.equal(parsed.name, 'custom-1');
    assert.deepEqual(parsed.parts.map((part) => part.definition), ['heads/anime-soft', 'hair/anime-long']);
    applyPreset(project, AnimeFacePresetB);
    applyPreset(project, parsed);
    assert.equal(project.inspectModel('head').params.faceWidth, 1, 'applying the saved preset restores its face parameters');
    applyPreset(project, AnimeScenePresetValley);
    assert.equal(project.inspectModel('env').definitionKey, 'scene/anime-valley', 'a scene preset places the background part');
    assert.equal(project.inspectModel('head').definitionKey, 'heads/anime-soft', 'the background preset leaves the character alone');
    assert.ok(project.current().summary().objects.some((object) => object.name === 'env/ground'));
    applyPreset(project, AnimeScenePresetStudio);
    assert.equal(project.inspectModel('env').definitionKey, 'scene/anime-studio', 'a scene swap replaces the background part');
    assert.equal(project.inspectModel('hair').definitionKey, 'hair/anime-long');
    assert.throws(() => parsePreset('{"schema":"open-3d.preset/v9"}'), /schema/);
    const revision = project.revision;
    assert.throws(() => applyPreset(project, { ...parsed, parts: [{ ...parsed.parts[0], definition: 'missing/model' }] }), /not loaded/);
    assert.equal(project.revision, revision, 'a refused preset leaves the project unchanged');
    const bob = defineModel({
        key: 'test/preset-part',
        slot: 'anime-hair',
        params: { size: param.length({ default: 10, min: 1, max: 40 }) },
        build(m, p) {
            m.edit([{ kind: 'add-boxy', name: 'cap', size: [p.size, 10, 10] }]);
        },
    });
    assert.equal(bob.slot, 'anime-hair');
    assert.equal(bob.revision, '1');
});
