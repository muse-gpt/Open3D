/**
 * The workbench session protocol without a window: the main package owns the
 * only Project and history, answers JSON requests with revision checks, and
 * keeps save/export atomic so a refused request never dirties the project.
 */
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

import { AnimeHairBob, AnimeHairLong, AnimeSoftHead, Project, WorkbenchSession } from '../dist/index.js';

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
    assert.ok(rendered.data.frame.images.clay instanceof Uint8Array, 'render pixels stay raw bytes');
    assert.equal(Buffer.from(rendered.data.frame.images.clay).subarray(1, 4).toString('ascii'), 'PNG');

    const stale = ask(session, { type: 'view.render', baseRevision: 0, camera, width: 32, height: 32, passes: ['clay'] });
    assert.equal(stale.ok, false);
    assert.equal(stale.error.code, 'stale_revision');
    const wrongSession = session.handle({ id: 99, sessionId: 'other', type: 'session.open' });
    assert.equal(wrongSession.ok, false);
    assert.equal(wrongSession.error.code, 'stale_session');

    const picked = ask(session, { type: 'view.pick', viewId: 'main', requestId: 8, baseRevision: 1, camera, width: 320, height: 240, x: 160, y: 150 });
    assert.equal(picked.ok, true);
    assert.equal(picked.data.requestId, 8);
    assert.equal(picked.data.revision, 1);
    assert.ok(picked.data.hit, 'the selected pixel hits the hinge prop');
    const hit = picked.data.hit;
    assert.ok([0, 1, 2].includes(hit.object));
    assert.equal(hit.name, session.project.current().summary().objects.find((object) => object.id === hit.object).name);
    assert.ok(hit.depthMm > 0, 'the hit carries depth in millimetres');
    const empty = ask(session, { type: 'view.pick', baseRevision: 1, camera, width: 320, height: 240, x: 2, y: 2 });
    assert.equal(empty.ok, true);
    assert.equal(empty.data.hit, null, 'an empty corner pixel has no hit');
    const hidden = ask(session, { type: 'edit.commit', baseRevision: 1, commands: [{ kind: 'show-object', object: hit.object, visible: false }] });
    assert.equal(hidden.ok, true);
    const afterHide = ask(session, { type: 'view.pick', baseRevision: 2, camera, width: 320, height: 240, x: 160, y: 150 });
    assert.equal(afterHide.ok, true);
    assert.ok(!afterHide.data.hit || afterHide.data.hit.object !== hit.object, 'hiding the hit placement removes it from picking');
    const stalePick = ask(session, { type: 'view.pick', baseRevision: 1, camera, width: 32, height: 32, x: 1, y: 1 });
    assert.equal(stalePick.ok, false);
    assert.equal(stalePick.error.code, 'stale_revision');
    const outside = ask(session, { type: 'view.pick', baseRevision: 2, camera, width: 32, height: 32, x: 32, y: 0 });
    assert.equal(outside.ok, false);
    assert.equal(outside.error.code, 'invalid_input');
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

test('morph weights from the workbench inspector reach the details and the picture', () => {
    const project = Project.create();
    const offsets = Array.from({ length: 8 }, (_, vertex) => ({ vertex, offset: [0, 0, 18] }));
    project.edit([
        { kind: 'add-boxy', name: 'head', size: [60, 60, 60] },
        { kind: 'place', name: 'head', definition: 0 },
        { kind: 'morph-add', definition: 0, morph: { name: 'smile', weight: 0, offsets } },
    ]);
    const session = new WorkbenchSession(project, { sessionId: 'morph' });
    const info = ask(session, { type: 'session.open' });
    assert.deepEqual(info.data.details.definitions[0].morphs, [{ name: 'smile', weight: 0 }]);
    const camera = { eye: [200, 120, 420], target: [0, 0, 0], projection: { kind: 'orthographic', verticalSize: 200 } };
    const before = ask(session, { type: 'view.render', baseRevision: 1, camera, width: 160, height: 160, passes: ['clay'] });
    const changed = ask(session, {
        type: 'edit.commit',
        baseRevision: 1,
        commands: [{ kind: 'morph-weight', definition: 0, name: 'smile', weight: 1 }],
    });
    assert.equal(changed.ok, true);
    assert.deepEqual(changed.data.changed.definitions, [{ id: 0, kind: 'changed', reasons: ['morphs'], name: 'head' }]);
    assert.deepEqual(changed.data.details.definitions[0].morphs, [{ name: 'smile', weight: 1 }]);
    assert.equal(changed.data.dirty, true);
    const after = ask(session, { type: 'view.render', baseRevision: 2, camera, width: 160, height: 160, passes: ['clay'] });
    assert.notDeepEqual(
        Buffer.from(after.data.frame.images.clay),
        Buffer.from(before.data.frame.images.clay),
        'the morph weight reaches the rest picture',
    );
    const undone = ask(session, { type: 'edit.undo', baseRevision: 2 });
    assert.equal(undone.ok, true);
    assert.deepEqual(undone.data.details.definitions[0].morphs, [{ name: 'smile', weight: 0 }]);
});

test('a workbench session exposes joints and clips so poses can be checked and drawn', () => {
    const project = Project.create();
    project.edit([
        { kind: 'add-boxy', name: 'arm', size: [40, 200, 40] },
        { kind: 'place', name: 'arm', definition: 0 },
        {
            kind: 'skeleton-set',
            joints: [
                { name: 'root', head: [0, 0, 0], tail: [0, 100, 0], up: [0, 0, 1] },
                { name: 'elbow', parent: 'root', head: [0, 100, 0], tail: [0, 200, 0], up: [0, 0, 1], hinge: { axis: [0, 0, 1], low: -10, high: 10 } },
            ],
        },
    ]);
    const ids = project.current().vertices(0).map((vertex) => vertex.id);
    project.edit([{
        kind: 'set-weights',
        definition: 0,
        weights: ids.map((vertex) => ({ vertex, influences: [{ joint: 1, weight: 1 }] })),
    }]);
    const session = new WorkbenchSession(project, { sessionId: 'g3' });
    const added = ask(session, {
        type: 'edit.commit',
        baseRevision: 2,
        commands: [{
            kind: 'clip-add',
            clip: {
                name: 'bend',
                length: 4,
                loopMode: 'once',
                tracks: [{ joint: 'elbow', keys: [{ at: 0, axis: [0, 0, 1], degrees: 0 }, { at: 4, axis: [0, 0, 1], degrees: 30 }] }],
            },
        }],
    });
    assert.equal(added.ok, true);
    const info = ask(session, { type: 'session.open' });
    assert.equal(info.data.joints.length, 2);
    assert.equal(info.data.joints[1].name, 'elbow');
    assert.deepEqual(info.data.details.clips, [{ name: 'bend', length: 4 }]);
    const restCheck = ask(session, { type: 'scene.check', baseRevision: session.revision });
    assert.equal(restCheck.ok, true);
    assert.equal(restCheck.data.report.ok, true);
    const broken = ask(session, { type: 'scene.check', baseRevision: session.revision, clip: { name: 'bend', frame: 4 } });
    assert.equal(broken.ok, true);
    assert.equal(broken.data.report.ok, false, 'a 30 degree hinge violation is reported as a failed check');
    const limited = broken.data.report.findings.find((finding) => finding.code === 'joint_limit');
    assert.ok(limited);
    assert.equal(limited.joint, 'elbow', 'the finding names the joint so the workbench can locate it');
    const camera = { eye: [500, 100, 600], target: [0, 100, 0], projection: { kind: 'orthographic', verticalSize: 400 } };
    const bones = ask(session, {
        type: 'view.render',
        baseRevision: session.revision,
        camera,
        width: 160,
        height: 120,
        passes: ['bones'],
        clip: { name: 'bend', frame: 4 },
    });
    assert.equal(bones.ok, true);
    assert.ok(Buffer.from(bones.data.frame.images.bones).length > 100, 'the bones pass draws the evaluated skeleton');
    const stale = session.handle({ id: ++serial, sessionId: 'g3', type: 'view.render', baseRevision: 2, camera, width: 32, height: 32, passes: ['bones'] });
    assert.equal(stale.ok, false);
    assert.equal(stale.error.code, 'stale_revision');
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

test('opening another file and reloading replace the live project and reset history', () => {
    const directory = mkdtempSync(join(tmpdir(), 'open3d-workbench-files-'));
    try {
        const pathA = join(directory, 'a.json');
        const pathB = join(directory, 'b.json');
        writeFileSync(pathA, hingeProject().current().text);
        const b = Project.create();
        b.edit([{ kind: 'add-boxy', name: 'cube', size: [10, 10, 10] }, { kind: 'place', name: 'cube', definition: 0 }]);
        writeFileSync(pathB, b.current().text);
        const session = new WorkbenchSession(Project.open(readFileSync(pathA, 'utf8')), { sessionId: 'files', projectPath: pathA });
        assert.equal(ask(session, { type: 'edit.commit', baseRevision: 1, commands: [{ kind: 'show-object', object: 2, visible: false }] }).ok, true);
        assert.equal(session.dirty, true);

        const opened = ask(session, { type: 'project.open', path: pathB });
        assert.equal(opened.ok, true);
        assert.equal(opened.data.summary.counts.objects, 1);
        assert.equal(opened.data.summary.counts.definitions, 1);
        assert.equal(opened.data.canUndo, false, 'a newly opened file starts with empty history');
        assert.equal(opened.data.dirty, false);
        assert.equal(opened.data.projectPath, pathB);
        assert.equal(session.revision, 1);

        const missing = ask(session, { type: 'project.open', path: join(directory, 'missing.json') });
        assert.equal(missing.ok, false);
        assert.equal(missing.error.code, 'missing_file');
        assert.equal(session.revision, 1, 'a refused open leaves the live project alone');
        const invalidPath = join(directory, 'broken.json');
        writeFileSync(invalidPath, '{"schema":"not-a-document"}');
        const invalid = ask(session, { type: 'project.open', path: invalidPath });
        assert.equal(invalid.ok, false);
        assert.equal(invalid.error.code, 'invalid_project');
        assert.equal(session.project.current().summary().counts.objects, 1);

        const asPath = join(directory, 'b-saved-as.json');
        const savedAs = ask(session, { type: 'project.save', baseRevision: 1, path: asPath });
        assert.equal(savedAs.ok, true);
        assert.equal(savedAs.data.path, asPath);
        assert.equal(JSON.parse(readFileSync(asPath, 'utf8')).revision, 1);
        assert.equal(ask(session, { type: 'project.save', baseRevision: 1 }).data.path, asPath, 'later saves default to the new path');

        writeFileSync(asPath, readFileSync(asPath, 'utf8').replaceAll('"cube"', '"cube-edited"'));
        const reloaded = ask(session, { type: 'project.reload' });
        assert.equal(reloaded.ok, true);
        assert.equal(reloaded.data.projectPath, asPath);
        assert.deepEqual(reloaded.data.summary.objects.map((object) => object.name), ['cube-edited']);
        assert.equal(session.project.current().summary().objects[0].name, 'cube-edited');
    }
    finally {
        rmSync(directory, { recursive: true, force: true });
    }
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

        // A failed write reports save_failed, keeps the project live and dirty,
        // and a retry to the last good path still succeeds.
        assert.equal(ask(session, { type: 'edit.commit', baseRevision: 3, commands: [{ kind: 'show-object', object: 2, visible: false }] }).ok, true);
        const previousFile = readFileSync(freshPath, 'utf8');
        const failedSave = ask(session, { type: 'project.save', baseRevision: 4, path: join(directory, 'missing-folder', 'never.json') });
        assert.equal(failedSave.ok, false);
        assert.equal(failedSave.error.code, 'save_failed');
        assert.equal(session.revision, 4, 'the project stays live after a failed write');
        assert.equal(session.dirty, true, 'a failed write keeps the unsaved state');
        assert.equal(readFileSync(freshPath, 'utf8'), previousFile, 'the last good file is untouched');
        const retried = ask(session, { type: 'project.save', baseRevision: 4 });
        assert.equal(retried.ok, true, 'retrying the save to the last good path succeeds');
        assert.equal(retried.data.path, freshPath);
        assert.equal(retried.data.dirty, false);

        const glbPath = join(directory, 'hinge-out.glb');
        const glb = ask(session, { type: 'export.start', format: 'glb', path: glbPath, options: { generator: 'open3d-workbench-test' } });
        assert.equal(glb.ok, true);
        assert.equal(glb.data.format, 'glb');
        assert.ok(glb.data.bytes > 1000);
        assert.ok(Array.isArray(glb.data.losses), 'a GLB export carries its explicit loss table');
        assert.ok(glb.data.losses.some((entry) => entry.code === 'hidden-object-omitted'), 'hidden placements are listed');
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

test('the workbench answers audio state, mix, waveform and WAV export', async () => {
    const dir = mkdtempSync(join(tmpdir(), 'open3d-audio-session-'));
    try {
        const sampleRate = 48_000;
        const frames = 48_000;
        const samples = new Int16Array(frames * 2);
        samples.fill(16_384);
        const asset = Buffer.alloc(44 + samples.length * 2);
        asset.write('RIFF', 0);
        asset.writeUInt32LE(36 + samples.length * 2, 4);
        asset.write('WAVE', 8);
        asset.write('fmt ', 12);
        asset.writeUInt32LE(16, 16);
        asset.writeUInt16LE(1, 20);
        asset.writeUInt16LE(2, 22);
        asset.writeUInt32LE(sampleRate, 24);
        asset.writeUInt32LE(sampleRate * 4, 28);
        asset.writeUInt16LE(4, 32);
        asset.writeUInt16LE(16, 34);
        asset.write('data', 36);
        asset.writeUInt32LE(samples.length * 2, 40);
        Buffer.from(samples.buffer).copy(asset, 44);

        const project = hingeProject();
        project.edit([
            { kind: 'configure-audio', numerator: 24, denominator: 1, sampleRate, durationFrames: 24 },
            { kind: 'audio-asset-add', id: 'voice', data: asset.toString('base64') },
            { kind: 'audio-track-add', id: 'dialogue', name: 'Dialogue', trackKind: 'dialogue', gain: 0.5 },
            { kind: 'audio-clip-add', track: 'dialogue', id: 'line', asset: 'voice', startFrame: 0, sourceIn: 0, sourceOut: frames },
        ]);
        const session = new WorkbenchSession(project, { sessionId: 'audio', projectPath: join(dir, 'audio.json') });
        const state = ask(session, { type: 'audio.state', baseRevision: session.revision });
        assert.equal(state.ok, true);
        assert.equal(state.data.audio.durationFrames, 24);
        assert.equal(state.data.audio.tracks[0].clips[0].id, 'line');

        const mixed = ask(session, { type: 'audio.mix', baseRevision: session.revision, startFrame: 0, endFrame: 12 });
        assert.equal(mixed.ok, true);
        assert.equal(mixed.data.channels, 2);
        assert.equal(mixed.data.samples.length, 24_000 * 2, 'half a second of stereo samples');
        assert.ok(Math.abs(mixed.data.samples[0] - 0.25) < 1e-3);
        const stale = ask(session, { type: 'audio.mix', baseRevision: 0 });
        assert.equal(stale.ok, false);
        assert.equal(stale.error.code, 'stale_revision');

        const waveform = ask(session, { type: 'audio.waveform', baseRevision: session.revision, asset: 'voice', bins: 8 });
        assert.equal(waveform.ok, true);
        assert.equal(waveform.data.asset, 'voice');
        assert.equal(waveform.data.waveform.peaks.length, 8);
        assert.ok(waveform.data.waveform.peaks.every((peak) => Math.abs(peak - 0.5) < 1e-3));

        const exported = ask(session, { type: 'export.start', format: 'wav' });
        assert.equal(exported.ok, true);
        assert.equal(exported.data.format, 'wav');
        assert.ok(exported.data.path.endsWith('audio.wav'));
        const wav = readFileSync(exported.data.path);
        assert.equal(wav.subarray(0, 4).toString('ascii'), 'RIFF');
        assert.equal(exported.data.bytes, 44 + frames * 4);
        const silent = new WorkbenchSession(hingeProject(), { sessionId: 'silent', projectPath: join(dir, 'silent.json') });
        const refused = ask(silent, { type: 'export.start', format: 'wav' });
        assert.equal(refused.ok, false);
        assert.equal(refused.error.code, 'invalid_input');

        const viewerAudio = new WorkbenchSession(Project.open(project.current().text), { sessionId: 'viewer-audio', mode: 'viewer' });
        const viewerState = ask(viewerAudio, { type: 'audio.state', baseRevision: viewerAudio.revision });
        assert.equal(viewerState.ok, true, JSON.stringify(viewerState));
        assert.equal(viewerState.data.audio.durationFrames, 24, 'the read-only viewer reads the saved timeline');
        const viewerIdle = ask(viewerAudio, { type: 'audio.playback.control', action: 'status' });
        assert.equal(viewerIdle.ok, true);
        assert.equal(viewerIdle.data.playback.state, 'stopped', 'the viewer may control read-only playback');
        const started = ask(session, { type: 'audio.playback.start', startFrame: 0, endFrame: 12, loopEnabled: false });
        if (!started.ok && started.error.code === 'media') return;
        assert.equal(started.ok, true, JSON.stringify(started));
        assert.equal(started.data.playback.state, 'playing');
        assert.equal(started.data.playback.windowEndFrame, 12);
        const waitFor = async (predicate, timeout = 1500) => {
            const deadline = Date.now() + timeout;
            let status = ask(session, { type: 'audio.playback.control', action: 'status' }).data.playback;
            while (Date.now() < deadline && !predicate(status)) {
                await new Promise((resolve) => setTimeout(resolve, 15));
                status = ask(session, { type: 'audio.playback.control', action: 'status' }).data.playback;
            }
            return status;
        };
        const moving = await waitFor((status) => status.positionFrame >= 2);
        assert.ok(moving.positionFrame >= 2, `device presents frames: ${JSON.stringify(moving)}`);
        const pausedReply = ask(session, { type: 'audio.playback.control', action: 'pause' });
        assert.equal(pausedReply.ok, true);
        const paused = await waitFor((status) => status.state === 'paused');
        assert.equal(paused.state, 'paused');
        const held = paused.positionFrame;
        await new Promise((resolve) => setTimeout(resolve, 80));
        const later = ask(session, { type: 'audio.playback.control', action: 'status' }).data.playback;
        assert.ok(later.positionFrame <= held + 2, `pause holds the presented frame: ${held} -> ${later.positionFrame}`);
        const outOfWindow = ask(session, { type: 'audio.playback.control', action: 'seek', frame: 12 });
        assert.equal(outOfWindow.ok, false, 'seek stays inside the playback window');
        assert.equal(outOfWindow.error.code, 'invalid_input');
        assert.equal(ask(session, { type: 'audio.playback.control', action: 'seek', frame: 6 }).ok, true);
        const sought = await waitFor((status) => status.positionFrame >= 6);
        assert.ok(sought.positionFrame >= 6, `seek moves the presented frame: ${JSON.stringify(sought)}`);
        const looping = ask(session, { type: 'audio.playback.control', action: 'loop-on' });
        assert.equal(looping.ok, true);
        assert.equal(looping.data.playback.loopEnabled, true);
        const stopped = ask(session, { type: 'audio.playback.control', action: 'stop' });
        assert.equal(stopped.ok, true);
        assert.equal(stopped.data.playback.state, 'stopped');
        const idle = ask(session, { type: 'audio.playback.control', action: 'status' });
        assert.equal(idle.ok, true);
        assert.equal(idle.data.playback.state, 'stopped');
    }
    finally {
        rmSync(dir, { recursive: true, force: true });
    }
});

test('the viewer session refuses writes and hands its view to the editor', () => {
    const project = hingeProject();
    const session = new WorkbenchSession(project, { sessionId: 'viewer-1', mode: 'viewer' });
    const info = ask(session, { type: 'session.open' });
    assert.equal(info.ok, true);
    assert.equal(info.data.mode, 'viewer');
    assert.equal(info.data.capabilities.readOnly, true);
    assert.deepEqual(info.data.capabilities.editing, []);
    assert.deepEqual(info.data.capabilities.formats, []);

    const revision = project.revision;
    for (const type of ['edit.commit', 'edit.undo', 'edit.redo', 'project.save', 'export.start', 'model.reconfigure', 'model.replace', 'preset.apply', 'preset.save']) {
        const refused = ask(session, { type, baseRevision: revision, commands: [] });
        assert.equal(refused.ok, false, type + ' is refused in the viewer');
        assert.equal(refused.error.code, 'read_only');
    }
    assert.equal(project.revision, revision, 'refused writes leave the revision alone');

    const camera = { eye: [600, 300, 600], target: [60, 30, 60], projection: { kind: 'orthographic', verticalSize: 520 } };
    const rendered = ask(session, { type: 'view.render', baseRevision: revision, camera, width: 96, height: 96, passes: ['clay'] });
    assert.equal(rendered.ok, true, 'the viewer still renders');
    assert.ok(rendered.data.frame.coveredPixels > 0);

    const picked = ask(session, { type: 'view.pick', baseRevision: revision, camera, width: 96, height: 96, x: 48, y: 48 });
    assert.equal(picked.ok, true, 'the viewer still picks');

    const handoff = ask(session, { type: 'shell.openEditor', camera, clip: { name: 'wave', frame: 6 }, frame: 6 });
    assert.equal(handoff.ok, true);
    assert.equal(handoff.data.toEditor, true);
    assert.deepEqual(handoff.data.initial.camera, camera);
    assert.deepEqual(handoff.data.initial.clip, { name: 'wave', frame: 6 });
    assert.equal(handoff.data.initial.frame, 6);
});

test('the workbench reconfigures parts, swaps hair and applies presets as single undo steps', () => {
    const dir = mkdtempSync(join(tmpdir(), 'open3d-model-session-'));
    try {
        const project = Project.create();
        project.model.place(AnimeSoftHead, { key: 'head', params: { faceWidth: 1, withHair: 0 } });
        project.model.place(AnimeHairLong, { key: 'hair' });
        const session = new WorkbenchSession(project, { sessionId: 'models', projectPath: join(dir, 'char.json') });
        const info = ask(session, { type: 'session.open' });
        assert.equal(info.ok, true);
        const models = info.data.details.models;
        assert.equal(models.length, 2);
        const head = models.find((entry) => entry.path === 'head');
        const hair = models.find((entry) => entry.path === 'hair');
        assert.ok(head.specs.faceWidth && head.specs.faceWidth.kind === 'scalar');
        assert.equal(hair.slot, 'anime-hair');
        assert.deepEqual(hair.alternatives.map((entry) => entry.key).sort(), ['hair/anime-bob', 'hair/anime-long']);
        assert.ok(info.data.details.presets.some((entry) => entry.name === 'anime-face-b'));
        const stale = ask(session, { type: 'model.reconfigure', baseRevision: 0, path: 'head', params: { faceWidth: 1.1 } });
        assert.equal(stale.ok, false);
        assert.equal(stale.error.code, 'stale_revision');
        const face = ask(session, { type: 'model.reconfigure', baseRevision: info.data.revision, path: 'head', params: { faceWidth: 1.1 } });
        assert.equal(face.ok, true, JSON.stringify(face));
        assert.equal(face.data.results[0].kind, 'model-reconfigure');
        assert.equal(face.data.details.models.find((entry) => entry.path === 'head').params.faceWidth, 1.1);
        const swapped = ask(session, { type: 'model.replace', baseRevision: face.data.revision, path: 'hair', definition: 'hair/anime-bob' });
        assert.equal(swapped.ok, true, JSON.stringify(swapped));
        assert.equal(swapped.data.results[0].definitionKey, 'hair/anime-bob');
        const applied = ask(session, { type: 'preset.apply', baseRevision: swapped.data.revision, name: 'anime-face-a' });
        assert.equal(applied.ok, true, JSON.stringify(applied));
        assert.equal(applied.data.details.models.find((entry) => entry.path === 'head').params.faceWidth, 1);
        assert.equal(applied.data.details.models.find((entry) => entry.path === 'hair').definitionKey, 'hair/anime-bob', 'a face preset leaves the hair swap in place');
        const undone = ask(session, { type: 'edit.undo', baseRevision: applied.data.revision });
        assert.equal(undone.ok, true, JSON.stringify(undone));
        assert.ok(
            Math.abs(undone.data.details.models.find((entry) => entry.path === 'head').params.faceWidth - 1.1) < 1e-4,
            'one undo restores the preset edit',
        );
        const saved = ask(session, { type: 'preset.save', baseRevision: undone.data.revision, name: 'custom-face', paths: ['head', 'hair'] });
        assert.equal(saved.ok, true, JSON.stringify(saved));
        assert.equal(saved.data.saved, true);
        assert.ok(existsSync(saved.data.path), 'the preset file is written');
        const stored = JSON.parse(readFileSync(saved.data.path, 'utf8'));
        assert.equal(stored.schema, 'open-3d.preset/v0');
        assert.deepEqual(stored.parts.map((part) => part.path), ['head', 'hair']);
        assert.ok(saved.data.details.presets.some((entry) => entry.name === 'custom-face'));
        const reopenedSession = new WorkbenchSession(Project.open(project.current().text), { sessionId: 'models-reopened', projectPath: join(dir, 'char.json') });
        const reopenedInfo = ask(reopenedSession, { type: 'session.open' });
        assert.equal(reopenedInfo.ok, true);
        assert.ok(reopenedInfo.data.details.presets.some((entry) => entry.name === 'custom-face'), 'saved presets reload beside the project');
        const appliedSaved = ask(session, { type: 'preset.apply', baseRevision: saved.data.revision, name: 'custom-face' });
        assert.equal(appliedSaved.ok, true, JSON.stringify(appliedSaved));
        const invalid = ask(session, { type: 'model.replace', baseRevision: appliedSaved.data.revision, path: 'hair', definition: 'missing/hair' });
        assert.equal(invalid.ok, false);
        assert.equal(invalid.error.code, 'invalid_input');
        const thumb = ask(session, { type: 'preset.thumbnail', name: 'anime-hair-bob' });
        assert.equal(thumb.ok, true, JSON.stringify(thumb));
        assert.equal(thumb.data.preset, 'anime-hair-bob');
        const thumbBytes = thumb.data.frame.images.material;
        assert.ok(thumbBytes instanceof Uint8Array, 'the thumbnail is raw PNG bytes');
        assert.equal(Buffer.from(thumbBytes).subarray(1, 4).toString('ascii'), 'PNG');
        const missingThumb = ask(session, { type: 'preset.thumbnail', name: 'missing-preset' });
        assert.equal(missingThumb.ok, false);
        assert.equal(missingThumb.error.code, 'invalid_input');
        const liveStart = ask(session, { type: 'model.reconfigure', baseRevision: appliedSaved.data.revision, path: 'head', params: { eyeSize: 1.02 }, preserve: true, live: true });
        assert.equal(liveStart.ok, true, JSON.stringify(liveStart));
        const liveNext = ask(session, { type: 'model.reconfigure', path: 'head', params: { eyeSize: 1.08 }, preserve: true, live: true });
        assert.equal(liveNext.ok, true, JSON.stringify(liveNext));
        const liveEnded = ask(session, { type: 'model.liveEnd' });
        assert.equal(liveEnded.ok, true, JSON.stringify(liveEnded));
        assert.ok(Math.abs(liveEnded.data.details.models.find((entry) => entry.path === 'head').params.eyeSize - 1.08) < 1e-4);
        const liveUndo = ask(session, { type: 'edit.undo', baseRevision: liveEnded.data.revision });
        assert.equal(liveUndo.ok, true, JSON.stringify(liveUndo));
        assert.ok(
            Math.abs(liveUndo.data.details.models.find((entry) => entry.path === 'head').params.eyeSize - 1) < 1e-4,
            'one undo restores the pre-drag eye size',
        );
    }
    finally {
        rmSync(dir, { recursive: true, force: true });
    }
});

test('the removed gui command exits before opening a window', () => {
    const cli = fileURLToPath(new URL('../dist/cli.js', import.meta.url));
    const answer = spawnSync(process.execPath, [cli, 'gui'], { encoding: 'utf8' });
    assert.equal(answer.status, 2);
    assert.match(answer.stderr, /gui.*removed/);
    assert.equal(answer.stdout, '');
    const usage = spawnSync(process.execPath, [cli], { encoding: 'utf8' });
    assert.equal(usage.status, 2);
    assert.match(usage.stderr, /open-3d viewer/);
    assert.match(usage.stderr, /open-3d editor/);
});
