/**
 * Headless G2 check: drive the workbench session protocol through the same
 * hinge edits as a direct Project and compare every observable — placements,
 * bounds, change sets, rendered pixels, saves, undo/redo and exports.
 */
import assert from 'node:assert/strict';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL, fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));
const { Project, WorkbenchSession } = await import(pathToFileURL(join(root, 'projects/open3d.ts/packages/open-3d/dist/index.js')).href);

const lid = {
    positions: [
        [-150, 0, 0], [150, 0, 0], [150, 20, 0], [-150, 20, 0],
        [-150, 0, 200], [150, 0, 200], [150, 20, 200], [-150, 20, 200],
    ],
    faces: [[4, 5, 6, 7], [0, 3, 2, 1], [0, 1, 5, 4], [3, 7, 6, 2], [0, 4, 7, 3], [1, 2, 6, 5]],
};
const commands = [
    { kind: 'add-boxy', name: 'body', size: [300, 120, 200] },
    { kind: 'place', name: 'body', definition: 0, transform: { translation: [0, -60, 100] } },
    { kind: 'add-mesh', name: 'lid', ...lid },
    { kind: 'place', name: 'lid', definition: 1 },
    { kind: 'place', name: 'lid-spare', definition: 1, transform: { translation: [420, 0, 0] } },
    { kind: 'add-material', name: 'lacquer', color: '#7c5a3c' },
    { kind: 'add-material', name: 'brass', color: '#cc9933' },
    { kind: 'extrude', definition: 0, point: [0, 60, 0], distance: -40 },
    { kind: 'assign-material', definition: 0, by: { kind: 'bounds', min: [-160, -61, -101], max: [160, 61, 101] }, slot: 1 },
    { kind: 'assign-material', definition: 1, by: { kind: 'bounds', min: [-160, -1, -1], max: [160, 21, 201] }, slot: 2 },
    { kind: 'modifier-add', definition: 1, modifier: { kind: 'bevel', edges: [[4, 5], [5, 6], [6, 7], [7, 4]], width: 4, segments: 1 } },
];

const camera = { eye: [600, 300, 600], target: [60, 30, 60], projection: { kind: 'orthographic', verticalSize: 520 } };
const renderOptions = (passes) => ({ camera, width: 360, height: 270, passes });
const passesOf = (document, passes) => Object.fromEntries(
    passes.map((pass) => [pass, Buffer.from(document.render(renderOptions([pass])).png(pass))]),
);
function assertSamePixels(label, sessionDocument, directDocument, passes) {
    const viaSession = passesOf(sessionDocument, passes);
    const viaSdk = passesOf(directDocument, passes);
    for (const pass of passes) {
        assert.ok(viaSession[pass].equals(viaSdk[pass]), `${label}: ${pass} pixels match the SDK`);
    }
}

const directory = mkdtempSync(join(tmpdir(), 'open3d-workbench-g2-'));
let serial = 0;
try {
    const baseProject = Project.create();
    baseProject.edit(commands);
    const baseText = baseProject.current().text;
    const projectPath = join(directory, 'hinge.json');
    writeFileSync(projectPath, baseText);

    const direct = Project.open(readFileSync(projectPath, 'utf8'));
    const session = new WorkbenchSession(Project.open(readFileSync(projectPath, 'utf8')), { sessionId: 'g2', projectPath });
    const send = (type, extra = {}) => {
        serial += 1;
        const reply = session.handle({
            id: serial,
            sessionId: 'g2',
            type,
            baseRevision: session.revision,
            ...extra,
        });
        assert.equal(reply.ok, true, `${type} succeeded: ${JSON.stringify(reply.error)}`);
        return reply.data;
    };
    const compareState = (label) => {
        assert.deepEqual(session.project.current().summary(), direct.current().summary(), `${label}: summaries agree`);
        assert.equal(session.revision, direct.revision, `${label}: revisions agree`);
    };

    const opened = send('session.open');
    assert.equal(opened.projectPath, projectPath);
    assert.equal(opened.summary.counts.objects, 3);
    assert.equal(opened.details.definitions.find((entry) => entry.id === 1).modifiers[0].width, 4, 'the bevel layer is visible to the inspector');
    compareState('open');
    assertSamePixels('open', session.project.current(), direct.current(), ['clay', 'wire', 'material']);

    // 1. Rotate the main lid -90 degrees about X.
    const rotation = [-Math.SQRT1_2, 0, 0, Math.SQRT1_2];
    const moved = send('edit.commit', { commands: [{ kind: 'transform-object', object: 1, transform: { rotation } }] });
    direct.edit([{ kind: 'transform-object', object: 1, transform: { rotation } }]);
    assert.deepEqual(moved.changed.objects, [{ id: 1, kind: 'changed', reasons: ['transform'], name: 'lid' }]);
    assert.deepEqual(moved.changed.affected, [1]);
    assert.ok(moved.summary.objects[1].worldBounds.max[1] > 190 - 1e-3, 'the lid stands up');
    compareState('rotate lid');
    assertSamePixels('rotate lid', session.project.current(), direct.current(), ['clay', 'wire']);
    const staleFrame = session.handle({
        id: ++serial,
        sessionId: 'g2',
        type: 'view.render',
        baseRevision: 1,
        camera,
        width: 64,
        height: 64,
        passes: ['clay'],
    });
    assert.equal(staleFrame.ok, false);
    assert.equal(staleFrame.error.code, 'stale_revision', 'an old frame cannot be rendered against a newer revision');

    // 2. Widen the shared bevel from 4 to 8 mm using the layer the session exposes.
    const detail = send('scene.list').details.definitions.find((entry) => entry.id === 1);
    const bevel = detail.modifiers[0];
    const wider = send('edit.commit', {
        commands: [{ kind: 'modifier-update', definition: 1, index: 0, modifier: { ...bevel, width: 8 } }],
    });
    direct.edit([{ kind: 'modifier-update', definition: 1, index: 0, modifier: { ...bevel, width: 8 } }]);
    assert.deepEqual(wider.changed.definitions, [{ id: 1, kind: 'changed', reasons: ['modifiers'], name: 'lid' }]);
    assert.deepEqual(wider.changed.objects, [], 'a shared modifier edit writes no placement');
    assert.deepEqual(wider.changed.affected, [1, 2], 'both lids refresh');
    compareState('widen bevel');
    assertSamePixels('widen bevel', session.project.current(), direct.current(), ['clay', 'wire', 'material']);
    assert.ok(direct.current().diagnose({ definition: 1 }).meshes[0].surfaceArea < 144_000, 'the wider chamfer trims the lid');

    // 3. Override the spare lid's material only.
    const recoloured = send('edit.commit', {
        commands: [
            { kind: 'add-material', name: 'copper', color: '#b87333' },
            { kind: 'override-material', object: 2, slot: 0, material: 3 },
        ],
    });
    direct.edit([
        { kind: 'add-material', name: 'copper', color: '#b87333' },
        { kind: 'override-material', object: 2, slot: 0, material: 3 },
    ]);
    assert.deepEqual(recoloured.changed.materials, [{ slot: 3, name: 'copper', change: 'added' }]);
    assert.deepEqual(recoloured.changed.objects, [{ id: 2, kind: 'changed', reasons: ['material-override'], name: 'lid-spare' }]);
    assert.deepEqual(recoloured.changed.affected, [2], 'the material override touches only the spare lid');
    compareState('override material');
    assertSamePixels('override material', session.project.current(), direct.current(), ['material', 'clay']);

    // 4. Hide the spare lid.
    const hidden = send('edit.commit', { commands: [{ kind: 'show-object', object: 2, visible: false }] });
    direct.edit([{ kind: 'show-object', object: 2, visible: false }]);
    assert.deepEqual(hidden.changed.objects, [{ id: 2, kind: 'changed', reasons: ['visibility'], name: 'lid-spare' }]);
    assert.equal(hidden.summary.counts.visibleObjects, 2);
    compareState('hide spare');
    assertSamePixels('hide spare', session.project.current(), direct.current(), ['clay']);

    // 5. Undo and redo step by step and stay identical to the SDK.
    const undone = send('edit.undo');
    direct.undo();
    assert.ok(undone.changed.objects.some((change) => change.id === 2), 'undo names the unhidden placement');
    compareState('undo hide');
    assertSamePixels('undo hide', session.project.current(), direct.current(), ['clay']);
    send('edit.undo');
    direct.undo();
    compareState('undo override');
    const redone = send('edit.redo');
    direct.redo();
    assert.equal(redone.dirty, true);
    compareState('redo override');
    assertSamePixels('redo override', session.project.current(), direct.current(), ['material']);

    // 6. A refused edit keeps revision, text and dirty state.
    const beforeRefusal = session.project.current().text;
    const refused = session.handle({
        id: ++serial,
        sessionId: 'g2',
        type: 'edit.commit',
        baseRevision: session.revision,
        commands: [{ kind: 'move-vertices', definition: 1, moves: [] }],
    });
    assert.equal(refused.ok, false);
    assert.equal(refused.error.code, 'invalid_input');
    assert.equal(session.project.current().text, beforeRefusal);
    assert.equal(session.revision, direct.revision);

    // 7. Save, reopen, and export through the session.
    const saved = send('project.save');
    assert.equal(saved.saved, true);
    assert.equal(saved.dirty, false);
    assert.equal(saved.path, projectPath);
    assert.equal(readFileSync(projectPath, 'utf8'), direct.current().text, 'saved bytes equal the SDK document');
    const reopened = Project.open(readFileSync(projectPath, 'utf8'));
    assert.deepEqual(reopened.current().summary(), direct.current().summary(), 'the saved file reopens to the same scene');
    assertSamePixels('reopen', reopened.current(), direct.current(), ['clay', 'wire', 'material']);

    const glb = send('export.start', { format: 'glb', options: { generator: 'open3d-workbench-g2' } });
    assert.equal(glb.path, join(directory, 'hinge.glb'));
    assert.equal(glb.bytes, readFileSync(glb.path).length);
    assert.ok(Buffer.from(readFileSync(glb.path)).equals(Buffer.from(direct.current().exportGlb({ generator: 'open3d-workbench-g2' }))), 'GLB bytes equal the direct export');
    const obj = send('export.start', { format: 'obj' });
    assert.equal(obj.path, join(directory, 'hinge.obj'));
    assert.equal(readFileSync(obj.path, 'utf8'), direct.current().exportObj({}), 'OBJ text equals the direct export');

    // 8. An external disk change is refused instead of overwritten.
    writeFileSync(projectPath, readFileSync(projectPath, 'utf8').replace(/"revision":\d+/, '"revision":999'));
    send('edit.commit', { commands: [{ kind: 'show-object', object: 2, visible: true }] });
    const conflict = session.handle({ id: ++serial, sessionId: 'g2', type: 'project.save', baseRevision: session.revision });
    assert.equal(conflict.ok, false);
    assert.equal(conflict.error.code, 'disk_changed');
    assert.equal(JSON.parse(readFileSync(projectPath, 'utf8')).revision, 999, 'the external file is untouched');
    assert.equal(existsSync(projectPath), true);

    console.log(JSON.stringify({
        ok: true,
        revision: session.revision,
        rendersCompared: 15,
        files: { glb: glb.path, obj: obj.path },
    }, null, 2));
}
finally {
    rmSync(directory, { recursive: true, force: true });
}
