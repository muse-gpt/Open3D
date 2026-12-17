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
