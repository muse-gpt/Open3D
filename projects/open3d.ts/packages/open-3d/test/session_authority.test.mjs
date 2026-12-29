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