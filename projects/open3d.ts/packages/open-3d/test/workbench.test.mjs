/**
 * The workbench session protocol without a window: the main package owns the
 * only Project and history, answers JSON requests with revision checks, and
 * keeps save/export atomic so a refused request never dirties the project.
 */
import assert from 'node:assert/strict';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

import { Project, WorkbenchSession } from '../dist/index.js';

function hingeProject() {
    const project = Project.create();
    project.edit([
        { kind: 'add-boxy', name: 'body', size: [300, 120, 200] },
        { kind: 'place', name: 'body', definition: 0, transform: { translation: [0, -60, 100] } },
        { kind: 'add-boxy', name: 'lid', size: [300, 20, 200] },
        { kind: 'place', name: 'lid', definition: 1 },
        { kind: 'place', name: 'lid-spare', definition: 1, transform: { translation: [420, 0, 0] } },
        { kind: 'add-material', name: 'lacquer', color: '#7c5a3c' },
        { kind: 'add-material', name: 'brass', color: '#cc9933' },
    ]);
    return project;
}

let serial = 0;
function ask(session, request) {
    serial += 1;
    return session.handle({ id: serial, sessionId: session.sessionId, ...request });
}

test('a workbench session answers its project info and renders the current revision', () => {
    const session = new WorkbenchSession(hingeProject(), { sessionId: 's1' });
    const info = ask(session, { type: 'session.open' });
    assert.equal(info.ok, true);
    assert.equal(info.data.sessionId, 's1');
    assert.equal(info.data.revision, 1);
    assert.equal(info.data.dirty, false);
    assert.equal(info.data.capabilities.readOnly, false);
    assert.equal(info.data.summary.counts.objects, 3);
    assert.equal(info.data.summary.counts.materials, 3);

    const camera = { eye: [600, 300, 600], target: [60, 30, 60], projection: { kind: 'orthographic', verticalSize: 520 } };
    const rendered = ask(session, {
        type: 'view.render',
        viewId: 'main',
        requestId: 7,
        baseRevision: 1,
        camera,
        width: 320,
        height: 240,
        passes: ['clay'],
    });
    assert.equal(rendered.ok, true);
    assert.equal(rendered.data.requestId, 7);
    assert.equal(rendered.data.frame.revision, 1);
    assert.equal(rendered.data.frame.width, 320);
    assert.ok(rendered.data.frame.coveredPixels > 0);
    assert.equal(Buffer.from(rendered.data.frame.images.clay, 'base64').subarray(1, 4).toString('ascii'), 'PNG');

    const stale = ask(session, { type: 'view.render', baseRevision: 0, camera, width: 32, height: 32, passes: ['clay'] });
    assert.equal(stale.ok, false);
    assert.equal(stale.error.code, 'stale_revision');
    const wrongSession = session.handle({ id: 99, sessionId: 'other', type: 'session.open' });
    assert.equal(wrongSession.ok, false);
    assert.equal(wrongSession.error.code, 'stale_session');
});

test('commit, undo and redo report invalidation and stay on one project', () => {
    const session = new WorkbenchSession(hingeProject(), { sessionId: 's1' });
    const quarter = -Math.SQRT1_2;
    const moved = ask(session, {
        type: 'edit.commit',
        baseRevision: 1,
        commands: [{ kind: 'transform-object', object: 1, transform: { rotation: [quarter, 0, 0, Math.SQRT1_2] } }],
    });
    assert.equal(moved.ok, true);
    assert.equal(moved.data.revision, 2);
    assert.equal(moved.data.canUndo, true);
    assert.deepEqual(moved.data.changed.objects, [{ id: 1, kind: 'changed', reasons: ['transform'], name: 'lid' }]);
    assert.deepEqual(moved.data.changed.affected, [1]);
    assert.equal(moved.data.dirty, true);
    assert.ok(moved.data.summary.objects[1].worldBounds.max[1] > 90, 'the lid stands up');

    const wider = ask(session, {
        type: 'edit.commit',
        baseRevision: 2,
        commands: [{ kind: 'modifier-update', definition: 1, index: 0, modifier: { kind: 'bevel', edges: [[3, 7], [7, 6], [6, 2], [2, 3]], width: 8, segments: 1 } }],
    });
    assert.equal(wider.ok, false, 'updating a missing modifier layer is refused');
    const added = ask(session, {
        type: 'edit.commit',
        baseRevision: 2,
        commands: [
            { kind: 'modifier-add', definition: 1, modifier: { kind: 'bevel', edges: [[3, 7], [7, 6], [6, 2], [2, 3]], width: 4, segments: 1 } },
            { kind: 'override-material', object: 2, slot: 0, material: 2 },
            { kind: 'show-object', object: 2, visible: false },
        ],
    });
    assert.equal(added.ok, true);
    assert.equal(added.data.revision, 3);
    assert.deepEqual(added.data.changed.definitions, [{ id: 1, kind: 'changed', reasons: ['modifiers'], name: 'lid' }]);
    assert.deepEqual(added.data.changed.affected, [1, 2]);
    assert.equal(added.data.summary.counts.visibleObjects, 2, 'the spare lid is hidden');

    const undone = ask(session, { type: 'edit.undo', baseRevision: 3 });
    assert.equal(undone.ok, true);
    assert.equal(undone.data.revision, 4);
    assert.equal(undone.data.summary.counts.visibleObjects, 3);
    assert.ok(undone.data.changed.objects.some((change) => change.id === 2), 'the undo names the spare lid');
    const redone = ask(session, { type: 'edit.redo', baseRevision: 4 });
    assert.equal(redone.ok, true);
    assert.equal(redone.data.revision, 5);
    assert.equal(redone.data.summary.counts.visibleObjects, 2);
    assert.equal(session.project.revision, 5);
    const staleUndo = ask(session, { type: 'edit.undo', baseRevision: 4 });
    assert.equal(staleUndo.ok, false);
    assert.equal(staleUndo.error.code, 'stale_revision');
    assert.equal(session.project.revision, 5, 'a stale undo changes nothing');
});

test('a refused edit keeps revision, text and dirty state intact', () => {
    const session = new WorkbenchSession(hingeProject(), { sessionId: 's1' });
    const before = session.project.current().text;
    const refused = ask(session, {
        type: 'edit.commit',
        baseRevision: 1,
        commands: [{ kind: 'extrude', definition: 1, point: [0, 900, 0], distance: 5 }],
    });
    assert.equal(refused.ok, false);
    assert.equal(refused.error.code, 'invalid_input');
    assert.equal(session.project.revision, 1);
    assert.equal(session.project.current().text, before);
    assert.equal(session.dirty, false);
    const stale = ask(session, { type: 'edit.commit', baseRevision: 0, commands: [{ kind: 'show-object', object: 0, visible: false }] });
    assert.equal(stale.error.code, 'stale_revision');
    assert.equal(session.project.current().text, before);
});

test('save writes atomically, detects external disk changes and exports derived files', () => {
    const directory = mkdtempSync(join(tmpdir(), 'open3d-workbench-'));
    try {
        const projectPath = join(directory, 'hinge.json');
        const project = hingeProject();
        writeFileSync(projectPath, project.current().text);
        const session = new WorkbenchSession(project, { sessionId: 's1', projectPath });
        assert.equal(session.dirty, false);
        assert.equal(ask(session, { type: 'edit.commit', baseRevision: 1, commands: [{ kind: 'show-object', object: 2, visible: false }] }).ok, true);
        assert.equal(session.dirty, true);

        const saved = ask(session, { type: 'project.save', baseRevision: 2 });
        assert.equal(saved.ok, true);
        assert.equal(saved.data.saved, true);
        assert.equal(saved.data.path, projectPath);
        assert.equal(saved.data.dirty, false);
        assert.equal(saved.data.revision, 2);
        assert.equal(JSON.parse(readFileSync(projectPath, 'utf8')).revision, 2);
        assert.equal(existsSync(`${projectPath}.tmp-${process.pid}`), false);

        // An external edit on disk is refused instead of overwritten.
        writeFileSync(projectPath, readFileSync(projectPath, 'utf8').replace('"revision":2', '"revision":99'));
        assert.equal(ask(session, { type: 'edit.commit', baseRevision: 2, commands: [{ kind: 'show-object', object: 2, visible: true }] }).ok, true);
        const conflict = ask(session, { type: 'project.save', baseRevision: 3 });
        assert.equal(conflict.ok, false);
        assert.equal(conflict.error.code, 'disk_changed');
        assert.equal(session.revision, 3, 'the project stays live after a refused save');
        assert.equal(session.dirty, true, 'a failed save keeps the unsaved state');
        assert.equal(JSON.parse(readFileSync(projectPath, 'utf8')).revision, 99, 'the disk file is untouched');

        // Saving to a fresh path after the conflict succeeds and becomes the new home.
        const freshPath = join(directory, 'hinge-saved.json');
        const savedAgain = ask(session, { type: 'project.save', baseRevision: 3, path: freshPath });
        assert.equal(savedAgain.ok, true);
        assert.equal(savedAgain.data.path, freshPath);
        assert.equal(savedAgain.data.dirty, false);
        assert.equal(JSON.parse(readFileSync(freshPath, 'utf8')).revision, 3);

        const glbPath = join(directory, 'hinge-out.glb');
        const glb = ask(session, { type: 'export.start', format: 'glb', path: glbPath, options: { generator: 'open3d-workbench-test' } });
        assert.equal(glb.ok, true);
        assert.equal(glb.data.format, 'glb');
        assert.ok(glb.data.bytes > 1000);
        assert.equal(readFileSync(glbPath).subarray(0, 4).toString('ascii'), 'glTF');
        const obj = ask(session, { type: 'export.start', format: 'obj' });
        assert.equal(obj.ok, true);
        assert.equal(obj.data.path, join(directory, 'hinge-saved.obj'));
        assert.ok(readFileSync(obj.data.path, 'utf8').includes('f '), 'the OBJ carries faces');
        const badExport = ask(session, { type: 'export.start', format: 'stl', path: glbPath });
        assert.equal(badExport.ok, false);
        assert.equal(badExport.error.code, 'invalid_input');
    }
    finally {
        rmSync(directory, { recursive: true, force: true });
    }
});
