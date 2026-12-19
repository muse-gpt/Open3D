/**
 * Asset import: OBJ and GLB become fresh projects with a typed report, and
 * requests that cannot be honoured are refused before any native work starts.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { Project, importAsset } from '../dist/index.js';

const obj = [
    'o lid',
    'v 0 0 0',
    'v 10 0 0',
    'v 10 10 0',
    'v 0 10 0',
    'vt 0 0',
    'vt 1 0',
    'vt 1 1',
    'vt 0 1',
    'usemtl brass',
    'f 1/1 2/2 3/3 4/4',
    '',
].join('\n');

test('importing an OBJ creates a placed definition with materials and UVs', async () => {
    const { project, report } = await importAsset({ format: 'obj', source: new TextEncoder().encode(obj) });
    assert.equal(project.revision, 1, 'an import starts a new project at revision one');
    assert.deepEqual(
        {
            definitions: report.definitions,
            objects: report.objects,
            materials: report.materials,
            vertices: report.vertices,
            faces: report.faces,
            uvCorners: report.uvCorners,
        },
        { definitions: 1, objects: 1, materials: 2, vertices: 4, faces: 1, uvCorners: 4 },
    );
    const summary = project.current().summary();
    assert.equal(summary.counts.definitions, 1);
    assert.equal(summary.counts.objects, 1);
    assert.ok(project.current().exportObj({ definition: 0 }).includes('usemtl brass'));
    // Saving and reopening keeps the imported project intact.
    const reopened = Project.open(project.current().text);
    assert.equal(reopened.current().summary().counts.vertices, 4);
});

test('importing a GLB exported from a project recovers placements in millimetres', async () => {
    const source = Project.create();
    source.edit([
        { kind: 'add-boxy', name: 'crate', size: [100, 100, 100] },
        { kind: 'place', name: 'crate', definition: 0, transform: { translation: [200, 0, 0] } },
    ]);
    const glb = source.current().exportGlb();
    const { project, report } = await importAsset({ format: 'glb', source: glb });
    assert.equal(project.revision, 1);
    assert.equal(report.definitions, 1);
    assert.equal(report.objects, 1);
    assert.equal(report.faces, 12, 'six quads arrive as twelve triangles');
    const bounds = project.current().summary().objects[0].worldBounds;
    assert.equal(bounds.min[0], 150, 'the 200 mm placement survives the round trip');
    assert.equal(bounds.max[0], 250);
    assert.ok(project.current().exportGlb().length > 100, 'the imported project exports again');
});

test('importing a GLB restores its skeleton, weights and clips', async () => {
    const source = Project.create();
    source.edit([
        { kind: 'add-mesh', name: 'blade', positions: [[0, 0, 0], [10, 0, 0], [0, 60, 0]], faces: [[0, 1, 2]] },
        {
            kind: 'skeleton-set',
            joints: [
                { name: 'root', head: [0, 0, 0], tail: [0, 60, 0], up: [0, 0, 1] },
                { name: 'arm', parent: 'root', head: [0, 60, 0], tail: [40, 60, 0], up: [0, 0, 1] },
            ],
        },
        {
            kind: 'set-weights',
            definition: 0,
            weights: [
                { vertex: 0, influences: [{ joint: 0, weight: 1 }] },
                { vertex: 1, influences: [{ joint: 0, weight: 1 }] },
                { vertex: 2, influences: [{ joint: 1, weight: 1 }] },
            ],
        },
        { kind: 'place', name: 'blade', definition: 0 },
    ]);
    const clip = {
        name: 'wave',
        length: 6,
        tracks: [{ joint: 'arm', keys: [{ at: 0, axis: [1, 0, 0], degrees: 0 }, { at: 6, axis: [1, 0, 0], degrees: 60 }] }],
        translations: [{ joint: 'root', keys: [{ at: 0, offset: [0, 0, 0] }, { at: 6, offset: [0, 15, 0] }] }],
    };
    const glb = source.current().exportGlb({ fps: 24, animations: [clip] });
    const { project, report } = await importAsset({ format: 'glb', source: glb });
    assert.equal(report.joints, 2, 'the skin becomes a document skeleton');
    assert.equal(report.animations, 1, 'the glTF animation becomes a stored clip');
    assert.deepEqual(report.warnings, []);
    const summary = project.current().summary();
    assert.equal(summary.counts.joints, 2);
    assert.deepEqual(summary.clips, ['wave']);
    const evaluated = project.current().evaluate({ clip: { name: 'wave', frame: 6 }, fps: 24 });
    assert.deepEqual(evaluated.joints.map((joint) => joint.name), ['root', 'arm'], 'joint names survive the round trip');
    assert.deepEqual(evaluated.joints[1].parent, 'root');
    assert.ok(Math.abs(evaluated.joints[1].rotation[0] - 0.5) < 1e-4, `arm turns sixty degrees about local X: ${evaluated.joints[1].rotation}`);
    assert.ok(Math.abs(evaluated.joints[1].rotation[3] - 0.8660254) < 1e-4);
    assert.ok(Math.abs(evaluated.joints[0].translation[1] - 15) < 1e-3, 'root lifts fifteen millimetres');
});

test('a GLB export lists baked modifiers, dropped shape keys and hidden placements', async () => {
    const source = Project.create();
    source.edit([
        { kind: 'add-boxy', name: 'crate', size: [100, 100, 100] },
        { kind: 'place', name: 'visible', definition: 0 },
        { kind: 'place', name: 'hidden', definition: 0, transform: { translation: [300, 0, 0] } },
        { kind: 'show-object', object: 1, visible: false },
        { kind: 'modifier-add', definition: 0, modifier: { kind: 'subdivide', levels: 1 } },
        {
            kind: 'morph-add',
            definition: 0,
            morph: { name: 'lift', weight: 0, offsets: [{ vertex: 0, offset: [0, 5, 0] }] },
        },
    ]);
    const report = source.current().exportGlbReport();
    assert.equal(report.glb.subarray(0, 4).toString('ascii'), 'glTF');
    assert.equal(report.bytes, report.glb.length);
    assert.ok(report.losses.some((entry) => entry.code === 'modifier-baked' && entry.disposition === 'baked' && entry.target === 'crate'));
    assert.ok(report.losses.some((entry) => entry.code === 'morph-targets-dropped' && entry.disposition === 'dropped'));
    assert.ok(report.losses.some((entry) => entry.code === 'hidden-object-omitted' && entry.target === 'hidden'));
    assert.deepEqual(Buffer.from(source.current().exportGlb()), Buffer.from(report.glb), 'exportGlb keeps returning the same bytes');

    const plain = Project.create();
    plain.edit([{ kind: 'add-boxy', name: 'plain', size: [10, 10, 10] }, { kind: 'place', name: 'plain', definition: 0 }]);
    assert.deepEqual(plain.current().exportGlbReport().losses, [], 'a plain scene reports no losses');
});

test('an unsupported import request is refused with a stable code', async () => {
    await assert.rejects(() => importAsset({ format: 'dae', source: new Uint8Array() }), /invalid_input/);
    await assert.rejects(
        () => importAsset({ format: 'obj', source: new TextEncoder().encode(obj), resources: { 'lid.mtl': new Uint8Array([1]) } }),
        /resources/,
    );
    const controller = new AbortController();
    controller.abort();
    await assert.rejects(() => importAsset({ format: 'obj', source: new TextEncoder().encode(obj), signal: controller.signal }), /cancelled/);
});
