/**
 * 62-C authority and persistent contribution acceptance.
 *
 * One command stream must produce the same canonical document, answers,
 * revision and change set whether it goes through Project or the bare
 * resident ProjectSession. A non-character 2x2 wall/plaque matrix then
 * proves that per-object and shared material contributions survive edits and
 * save/reopen while geometry, rig and skin evaluations stay at zero.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { Project, native } from '../dist/index.js';

const camera = { eye: [0, 10, 520], target: [0, 10, 0], projection: { kind: 'orthographic', verticalSize: 160 } };
const renderOptions = { camera, width: 96, height: 64, passes: ['material'] };

function normalized(value) {
    return JSON.parse(JSON.stringify(value ?? null));
}

function answerCore(answer) {
    return normalized({ results: answer.results, revision: answer.revision, changed: answer.changed });
}

function delta(before, after) {
    return Object.fromEntries(Object.keys(after).map((key) => [key, after[key] - before[key]]));
}

test('Project and bare resident ProjectSession agree on one command stream', () => {
    const viaProject = Project.create();
    const bare = new native.ProjectSession();
    const commands = [
        [{ kind: 'add-boxy', name: 'crate', size: [100, 100, 100] }],
        [{ kind: 'place', name: 'crate-a', definition: 0 }],
        [{ kind: 'add-material', name: 'paint', color: '#cc8844' }],
        [{ kind: 'material-update', slot: 1, color: '#4488cc' }],
        [{ kind: 'override-material', object: 0, slot: 0, material: 1 }],
        [{ kind: 'set-object-material-style', object: 0, slot: 0, style: { specularStrength: 0.8, rimStrength: 0.2 } }],
        [{ kind: 'clear-object-material-style', object: 0, slot: 0 }],
        [{ kind: 'transform-object', object: 0, transform: { translation: [10, 0, 0] } }],
        [{ kind: 'show-object', object: 0, visible: false }],
        [{ kind: 'show-object', object: 0, visible: true }],
        [{ kind: 'set-material-style', slot: 1, style: { specularStrength: 0.5 } }],
    ];
    let undoStep = 0;
    for (const batch of commands) {
        const projectAnswer = viaProject.edit(batch);
        const bareAnswer = bare.apply(batch);
        assert.deepEqual(
            { text: viaProject.current().text, answer: answerCore(projectAnswer) },
            { text: bare.currentText(), answer: answerCore(bareAnswer) },
            `command stream diverged at ${JSON.stringify(batch)}`,
        );
        undoStep += 1;
    }
    for (const step of [0, 1]) {
        const projectUndo = viaProject.undo();
        const bareUndo = bare.undo();
        assert.deepEqual(
            { text: viaProject.current().text, answer: answerCore(projectUndo) },
            { text: bare.currentText(), answer: answerCore(bareUndo) },
            `undo step ${step} diverged`,
        );
    }
    const projectRedo = viaProject.redo();
    const bareRedo = bare.redo();
    assert.deepEqual(
        { text: viaProject.current().text, answer: answerCore(projectRedo) },
        { text: bare.currentText(), answer: answerCore(bareRedo) },
        'redo diverged',
    );
    assert.equal(viaProject.revision, bare.revision());
    assert.equal(viaProject.current().text, bare.currentText());
    bare.close();
});

test('2x2 wall and plaque keep shared and independent material contributions across save and reopen', () => {
    const project = Project.create();
    project.edit([
        { kind: 'add-boxy', name: 'wall', size: [200, 10, 150] },
        { kind: 'place', name: 'wall-a', definition: 0 },
        { kind: 'place', name: 'wall-b', definition: 0, transform: { translation: [300, 0, 0] } },
        { kind: 'add-boxy', name: 'plaque', size: [30, 4, 30] },
        { kind: 'place', name: 'marker', definition: 1, transform: { translation: [0, 20, 0] } },
    ]);
    const wallVertices = project.current().vertices(0);
    assert.equal(project.current().summary().counts.objects, 3);

    // A's base colour override, an independent marker style, and a live render.
    const material = project.edit([{ kind: 'add-material', name: 'overlay', color: '#aa3333' }]);
    assert.equal(material.results[0].kind, 'add-material');
    const override = project.edit([{ kind: 'override-material', object: 0, slot: 0, material: 1 }]);
    assert.equal(override.results[0].kind, 'override-material');
    const styled = project.edit([
        { kind: 'set-object-material-style', object: 2, slot: 0, style: { specularStrength: 0.95, rimStrength: 0.3 } },
    ]);
    assert.equal(styled.results[0].kind, 'set-material-style');

    project.render(renderOptions);
    const beforeColor = { ...project.counters };

    // Shared wall base colour changes; geometry and skin stay untouched.
    project.edit([{ kind: 'material-update', slot: 0, color: '#3366cc' }]);
    project.render(renderOptions);
    const afterColor = delta(beforeColor, project.counters);
    assert.equal(afterColor.geometryBuilds, 0, 'shared base colour keeps geometry built');
    assert.equal(afterColor.assemblyEvaluations, 0, 'shared base colour keeps assembly evaluated');
    assert.equal(afterColor.rigEvaluations, 0, 'shared base colour keeps rig evaluated');
    assert.equal(afterColor.skinEvaluations, 0, 'shared base colour keeps skin evaluated');
    assert.ok(afterColor.materialResolves > 0, 'shared base colour still resolves materials');

    // Remove A's override; marker styling survives and B keeps inheriting slot 0.
    const beforeRemove = { ...project.counters };
    const removed = project.edit([{ kind: 'override-material', object: 0, slot: 0, material: null }]);
    assert.equal(removed.results[0].kind, 'override-material');
    assert.equal(removed.results[0].material, null);
    project.render(renderOptions);
    const afterRemove = delta(beforeRemove, project.counters);
    assert.equal(afterRemove.geometryBuilds, 0, 'override removal keeps geometry built');
    assert.equal(afterRemove.assemblyEvaluations, 0, 'override removal keeps assembly evaluated');
    assert.equal(afterRemove.rigEvaluations, 0, 'override removal keeps rig evaluated');
    assert.equal(afterRemove.skinEvaluations, 0, 'override removal keeps skin evaluated');

    const doc = project.current();
    const raw = JSON.parse(doc.text);
    assert.deepEqual(raw.objects.find((object) => object.id === 0).material_overrides ?? {}, {});
    assert.deepEqual(raw.objects.find((object) => object.id === 1).material_overrides ?? {}, {}, 'B still inherits the shared slot');
    const markerObject = raw.objects.find((object) => object.id === 2);
    assert.deepEqual(markerObject.transform.t, [0, 20, 0]);
    assert.deepEqual(doc.vertices(0), wallVertices, 'wall vertices are untouched');

    // Save/reopen preserves the independent marker override and object data.
    const saved = project.save();
    const reopened = Project.open(Buffer.from(saved).toString('utf8'));
    const reopenedRaw = JSON.parse(reopened.current().text);
    assert.deepEqual(reopenedRaw.objects.find((object) => object.id === 2).transform.t, [0, 20, 0]);
    assert.deepEqual(reopenedRaw.objects.find((object) => object.id === 0).material_overrides ?? {}, {});
    assert.deepEqual(reopened.current().vertices(0), wallVertices, 'reopened wall vertices match');
    const beforeClearImage = reopened.render(renderOptions).png('material').toString('hex');

    // Clearing the marker style is a styling-only edit; geometry stays cached
    // and the marker highlight actually disappears from the reopened render.
    const beforeClear = { ...reopened.counters };
    reopened.edit([{ kind: 'clear-object-material-style', object: 2, slot: 0 }]);
    const afterClearImage = reopened.render(renderOptions).png('material').toString('hex');
    assert.notEqual(afterClearImage, beforeClearImage, 'reopened marker style reached the pixels and its removal changes them');
    const afterClear = delta(beforeClear, reopened.counters);
    assert.equal(afterClear.geometryBuilds, 0);
    assert.equal(afterClear.skinEvaluations, 0);
    assert.equal(reopened.current().summary().counts.objects, 3);
});

test('one wall surface keeps material and style contributions independent through non-last removal and reopen', () => {
    const project = Project.create();
    project.edit([
        { kind: 'add-boxy', name: 'wall', size: [200, 10, 150] },
        { kind: 'place', name: 'wall-a', definition: 0 },
        { kind: 'place', name: 'wall-b', definition: 0, transform: { translation: [300, 0, 0] } },
    ]);

    // Both contributions target wall-a slot 0: a material override and an
    // object style. Neither is a separate marker object.
    const overlay = project.edit([{ kind: 'add-material', name: 'overlay', color: '#aa3333' }]);
    const overlaySlot = overlay.results[0].slot;
    project.edit([
        { kind: 'override-material', object: 0, slot: 0, material: overlaySlot },
        { kind: 'set-object-material-style', object: 0, slot: 0, style: { specularStrength: 0.95, rimStrength: 0.3 } },
    ]);
    const both = project.render(renderOptions).png('material').toString('hex');
    let raw = JSON.parse(project.current().text);
    assert.equal(raw.objects.find((object) => object.id === 0).material_overrides['0'], overlaySlot);
    assert.ok(raw.styling.objectMaterials['0']['0'], 'the style contribution is stored on the same object and slot');
    assert.deepEqual(raw.objects.find((object) => object.id === 1).material_overrides ?? {}, {}, 'wall-b has no independent contribution');

    // Removing the material override is a non-last removal: the object style
    // on the same surface must remain and keep changing the picture.
    project.edit([{ kind: 'override-material', object: 0, slot: 0, material: null }]);
    const withoutMaterial = project.render(renderOptions).png('material').toString('hex');
    assert.notEqual(withoutMaterial, both, 'removing the material override changes wall-a');
    raw = JSON.parse(project.current().text);
    assert.deepEqual(raw.objects.find((object) => object.id === 0).material_overrides ?? {}, {});
    assert.ok(raw.styling.objectMaterials['0']['0'], 'the later style contribution survives the earlier removal');

    const reopened = Project.open(project.current().text);
    assert.ok(JSON.parse(reopened.current().text).styling.objectMaterials['0']['0'], 'style contribution survives save and reopen');
    assert.equal(reopened.render(renderOptions).png('material').toString('hex'), withoutMaterial);
    const beforeClear = { ...reopened.counters };
    reopened.edit([{ kind: 'clear-object-material-style', object: 0, slot: 0 }]);
    const plain = reopened.render(renderOptions).png('material').toString('hex');
    assert.notEqual(plain, withoutMaterial, 'clearing the remaining style contribution changes the picture');
    const afterClear = delta(beforeClear, reopened.counters);
    assert.equal(afterClear.geometryBuilds, 0, 'contribution removal does not rebuild geometry');
    assert.equal(afterClear.skinEvaluations, 0, 'contribution removal does not evaluate skin');
});

test('GPU observation through Project renders on the resident session and advances real work counters', () => {
    const project = Project.create();
    project.edit([
        { kind: 'add-boxy', name: 'crate', size: [100, 100, 100] },
        { kind: 'place', name: 'crate-a', definition: 0 },
    ]);
    const request = {
        camera,
        width: 96,
        height: 64,
        passes: ['toon'],
        observation: { backend: 'gpu', samples: 1 },
    };
    const first = project.render(request);
    assert.ok(first.gpu, 'the frame carries hardware evidence');
    const initial = project.counters;
    assert.ok(initial.gpuUploads >= 1, 'the first GPU frame uploads the prepared geometry');
    assert.ok(initial.gpuReadbacks >= 1, 'the first GPU frame reads pixels back');
    assert.ok(initial.geometryBuilds >= 1, 'the resident GPU observation prepares geometry');
    assert.ok(initial.visibilityEvaluations >= 1, 'the resident GPU observation draws a frame');

    const repeat = project.render(request);
    assert.ok(repeat.gpu, 'the repeated frame still uses the GPU');
    const repeated = delta(initial, project.counters);
    assert.equal(repeated.gpuUploads, 0, 'an unchanged resident frame reuses uploaded geometry');
    assert.equal(repeated.geometryBuilds, 0, 'an unchanged resident frame keeps its prepared geometry');
    assert.ok(repeated.visibilityEvaluations >= 1, 'the repeated draw is counted');
    assert.ok(repeated.gpuReadbacks >= 1, 'the repeated readback is counted');

    // CPU and GPU observations interleave on the same resident revision without
    // invalidating each other's prepared geometry or forcing a re-upload.
    const cpuFrame = project.render({ ...request, observation: undefined, passes: ['material'] });
    assert.notEqual(cpuFrame.gpu, true, 'the interleaved frame is the layered CPU path');
    const afterCpu = project.counters;
    const interleaved = project.render(request);
    assert.ok(interleaved.gpu, 'GPU resumes on the same session');
    const resumed = delta(afterCpu, project.counters);
    assert.equal(resumed.gpuUploads, 0, 'interleaved CPU read does not evict resident GPU geometry');
    assert.ok(resumed.visibilityEvaluations >= 1, 'resumed GPU draw is counted');

    project.edit([{ kind: 'material-update', slot: 0, color: '#3366cc' }]);
    project.render(request);
    const edited = delta(initial, project.counters);
    assert.ok(edited.gpuUploads >= 1, 'an edited resident revision uploads new prepared geometry');
});

test('observation tickets are public, shared by CPU and GPU readers, and expire on edit', () => {
    const project = Project.create();
    project.edit([
        { kind: 'add-boxy', name: 'crate', size: [100, 100, 100] },
        { kind: 'place', name: 'crate-a', definition: 0 },
    ]);
    const request = { camera, width: 96, height: 64, passes: ['toon'] };
    const beforeTicket = project.counters;
    const cpu = project.issueObservation({ channels: ['color', 'depth'], backend: 'cpu' });
    const gpu = project.issueObservation({ channels: ['color', 'pick'], backend: 'gpu' });
    assert.equal(cpu.revision, project.revision);
    assert.equal(gpu.revision, project.revision);
    assert.deepEqual(project.counters, beforeTicket, 'issuing tickets performs no render/evaluation work');
    assert.throws(() => project.issueObservation({ channels: ['color'], backend: 'metal' }), /unsupported observation backend/i);
    assert.deepEqual(project.counters, beforeTicket, 'rejected ticket request performs no work');
    assert.deepEqual([...cpu.channels].sort(), ['color', 'depth']);
    assert.deepEqual([...gpu.channels].sort(), ['color', 'pick']);
    assert.doesNotThrow(() => project.checkObservation(cpu));
    assert.doesNotThrow(() => project.checkObservation(gpu));
    project.render({ ...request, passes: ['material', 'depth'], observation: undefined });
    project.render({ ...request, passes: ['toon'], observation: { backend: 'gpu', samples: 1 } });
    assert.doesNotThrow(() => project.checkObservation(cpu), 'CPU read keeps the shared ticket valid');
    assert.doesNotThrow(() => project.checkObservation(gpu), 'GPU read keeps the shared ticket valid');
    project.edit([{ kind: 'material-update', slot: 0, color: '#224466' }]);
    assert.throws(() => project.checkObservation(cpu), /stale|revision|ticket/i);
    assert.throws(() => project.checkObservation(gpu), /stale|revision|ticket/i);
    assert.throws(() => project.checkObservation({ ...cpu, ticket: '{bad json' }), /invalid observation ticket/i);
    const fresh = project.issueObservation({ channels: ['color'], backend: 'gpu' });
    project.close();
    assert.throws(() => project.checkObservation(fresh), /closed|ticket|observation/i, 'closing the session invalidates live tickets');
});

test('empty scene GPU observation returns the background and no pick hit without fake upload counts', () => {
    const project = Project.create();
    const request = {
        camera,
        width: 32,
        height: 32,
        passes: ['toon'],
        observation: { backend: 'gpu', samples: 1 },
    };
    const image = project.render(request);
    assert.ok(image.gpu, 'empty GPU observation still reports evidence');
    assert.equal(image.coveredPixels, 0, 'empty GPU frame covers no geometry');
    assert.equal(image.gpu.draws, 0, 'empty GPU frame submits no draws');
    const pick = project.pick({ camera, width: 32, height: 32, x: 16, y: 16 });
    assert.equal(pick.hit, null, 'empty scene pick returns no hit');
    assert.equal(project.counters.gpuUploads, 0, 'empty frame does not count an upload');
    assert.equal(project.counters.gpuReadbacks, 0, 'empty frame does not count a readback');
});