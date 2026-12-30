import assert from 'node:assert/strict';
import test from 'node:test';

import { Project, defineProjectDeform, evaluateDeformLibrary, resetProjectDeform, setProjectDeformValue } from '../dist/index.js';

const library = {
    name: 'synthetic-face',
    renderVertexCount: 4,
    lockedVertices: [2],
    jointLimits: [{ a: 'height', b: 'waist', minSum: -1, maxSum: 1.5 }],
    parameters: [
        {
            name: 'height',
            unit: 'mm',
            scope: 'body-proportion',
            range: [-2, 2],
            default: 0,
            sourceToRender: [2, 0],
            positive: [[0, 10, 0], [0, 20, 0]],
            negative: [[0, -8, 0], [0, -16, 0]],
        },
        {
            name: 'waist',
            unit: 'mm',
            scope: 'identity',
            range: [-1, 1],
            default: 0,
            sourceToRender: [1],
            positive: [[10, 0, 0]],
            negative: [[-6, 0, 0]],
        },
        {
            name: 'smile',
            unit: 'ratio',
            scope: 'expression-calibration',
            range: [0, 1],
            default: 0,
            sourceToRender: [3],
            positive: [[0, 0, 5]],
            negative: [[0, 0, 0]],
        },
        {
            name: 'wave',
            unit: 'ratio',
            scope: 'performance',
            range: [0, 1],
            default: 0,
            sourceToRender: [3],
            positive: [[0, 0, 2]],
            negative: [[0, 0, 0]],
        },
    ],
};

function close(actual, expected, label) {
    assert.ok(Math.abs(actual - expected) < 1e-4, `${label}: expected ${expected}, got ${actual}`);
}

test('positive and negative ends, zero return, mapping and locked region are measured from output offsets', () => {
    const defaults = evaluateDeformLibrary(library);
    for (const delta of defaults.deltas) {
        assert.deepEqual(delta, [0, 0, 0]);
    }
    assert.ok(defaults.parameters.every((item) => !item.active));

    const positive = evaluateDeformLibrary(library, [{ name: 'height', value: 1 }]);
    assert.deepEqual(positive.deltas[0], [0, 20, 0], 'source 1 maps to render 0 with the positive endpoint');
    assert.deepEqual(positive.deltas[2], [0, 0, 0], 'render vertex 2 is locked');
    assert.deepEqual(positive.lockedVertices, [2]);
    const body = positive.byScope.find((item) => item.scope === 'body-proportion');
    assert.deepEqual(body.deltas[0], [0, 20, 0]);
    assert.ok(positive.byScope.filter((item) => item.scope !== 'body-proportion').every((item) => item.deltas.every((delta) => delta.every((value) => value === 0))));

    const negative = evaluateDeformLibrary(library, [{ name: 'height', value: -1 }]);
    assert.deepEqual(negative.deltas[0], [0, -16, 0], 'the negative endpoint is stored separately');
    assert.deepEqual(negative.deltas[2], [0, 0, 0]);

    const zero = evaluateDeformLibrary(library, [{ name: 'height', value: 0 }]);
    assert.ok(zero.deltas.every((delta) => delta.every((value) => value === 0)), 'returning to zero clears every offset');
});

test('combined endpoints keep four scopes separate and sum into total render offsets', () => {
    const result = evaluateDeformLibrary(library, [
        { name: 'height', value: 0.5 },
        { name: 'waist', value: 0.4 },
        { name: 'smile', value: 0.4 },
        { name: 'wave', value: 0.3 },
    ]);
    close(result.deltas[0][1], 10, 'height half');
    close(result.deltas[1][0], 4, 'waist half');
    close(result.deltas[3][2], 2.6, 'smile 2.0 plus wave 0.6');
    assert.deepEqual(result.deltas[2], [0, 0, 0], 'locked region stays zero');
    const scopes = Object.fromEntries(result.byScope.map((item) => [item.scope, item.deltas]));
    close(scopes['body-proportion'][0][1], 10, 'body scope');
    close(scopes['identity'][1][0], 4, 'identity scope');
    close(scopes['expression-calibration'][3][2], 2, 'calibration scope stays out of performance');
    close(scopes['performance'][3][2], 0.6, 'performance scope stays out of calibration');
    assert.equal(scopes['expression-calibration'][1][0], 0, 'identity does not leak into calibration');
    assert.equal(scopes['performance'][0][1], 0, 'body does not leak into performance');
});

test('out-of-range, unknown and jointly limited readings are refused', () => {
    assert.throws(() => evaluateDeformLibrary(library, [{ name: 'waist', value: 1.2 }]), /outside range/);
    assert.throws(() => evaluateDeformLibrary(library, [{ name: 'ghost', value: 0.2 }]), /unknown parameter/);
    assert.throws(
        () => evaluateDeformLibrary(library, [
            { name: 'height', value: 1 },
            { name: 'waist', value: 0.8 },
        ]),
        /joint limit/,
    );
    const allowed = evaluateDeformLibrary(library, [
        { name: 'height', value: 1 },
        { name: 'waist', value: 0.4 },
    ]);
    close(allowed.deltas[0][1], 20, 'height at its endpoint');
    close(allowed.deltas[1][0], 4, 'waist inside the joint limit');
});

test('project deformation library persists, drives identity values, undoes and reopens', () => {
    const project = Project.create();
    assert.equal(project.deform(), undefined);
    const defined = defineProjectDeform(project, library);
    assert.equal(defined.results[0].kind, 'deform-define');
    const initial = project.deform();
    assert.equal(initial.library.name, 'synthetic-face');
    assert.deepEqual(initial.settings, []);
    assert.ok(initial.evaluation.deltas.every((delta) => delta.every((value) => value === 0)));

    const height = setProjectDeformValue(project, 'height', 1);
    assert.equal(height.results[0].kind, 'deform-set-value');
    assert.deepEqual(project.deform().evaluation.deltas[0], [0, 20, 0]);
    assert.deepEqual(project.deform().evaluation.deltas[2], [0, 0, 0]);

    setProjectDeformValue(project, 'waist', 0.5);
    const both = project.deform();
    close(both.evaluation.deltas[0][1], 20, 'saved height');
    close(both.evaluation.deltas[1][0], 5, 'saved waist');
    assert.deepEqual(both.settings, [
        { name: 'height', value: 1 },
        { name: 'waist', value: 0.5 },
    ]);

    const revision = project.revision;
    assert.throws(() => setProjectDeformValue(project, 'waist', 0.8), /joint limit/);
    assert.equal(project.revision, revision, 'refused joint edit writes nothing');
    assert.throws(() => setProjectDeformValue(project, 'missing', 1), /unknown parameter/);
    assert.equal(project.revision, revision, 'refused unknown parameter writes nothing');

    project.undo();
    assert.deepEqual(project.deform().settings, [{ name: 'height', value: 1 }]);
    assert.ok(Math.abs(project.deform().evaluation.deltas[1][0]) < 1e-4);
    project.redo();
    assert.equal(project.deform().settings.length, 2);

    const saved = Buffer.from(project.save()).toString('utf8');
    assert.ok(saved.includes('"deform"'));
    assert.ok(saved.includes('synthetic-face'));
    const reopened = Project.open(saved);
    const restored = reopened.deform();
    assert.equal(restored.library.name, 'synthetic-face');
    close(restored.evaluation.deltas[1][0], 5, 'reopened waist');

    resetProjectDeform(reopened);
    assert.deepEqual(reopened.deform().settings, []);
    assert.ok(reopened.deform().evaluation.deltas.every((delta) => delta.every((value) => value === 0)));
    const afterReset = Project.open(Buffer.from(reopened.save()).toString('utf8'));
    assert.deepEqual(afterReset.deform().settings, []);
    assert.equal(afterReset.deform().library.renderVertexCount, 4);

    reopened.undo();
    assert.equal(reopened.deform().settings.length, 2, 'undo restores saved readings');
});