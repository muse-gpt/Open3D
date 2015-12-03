/**
 * Current face performance: semantic channels reach stable part morph names,
 * survive a face preset rebuild and report missing capabilities by channel.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import {
    AnimeEyePresetBright,
    AnimeSoftHead,
    Project,
    applyFaceLocalPreset,
    applyFacePerformance,
    defineModel,
    facePerformanceWeights,
    WorkbenchSession,
} from '../dist/index.js';

const calibration = {
    channels: [
        { channel: 'blink.left', neutral: 0, endpoint: 1, min: 0, max: 1 },
        { channel: 'blink.right', neutral: 0, endpoint: 1, min: 0, max: 1 },
        { channel: 'gaze.x', neutral: 0, endpoint: 1, min: -1, max: 1 },
        { channel: 'gaze.y', neutral: 0, endpoint: 1, min: -1, max: 1 },
        { channel: 'mouth.open', neutral: 0, endpoint: 1, min: 0, max: 1 },
        { channel: 'mouth.smile', neutral: 0, endpoint: 1, min: 0, max: 1 },
    ],
    forbidden: [],
};

test('performance applies resolved channels by part name and survives a face preset rebuild', () => {
    const project = Project.create();
    project.placeModel(AnimeSoftHead, { key: 'head', params: { withHair: 0 } });
    const result = applyFacePerformance(project, 'head', {
        manual: [
            { channel: 'blink.right', value: 0 },
            { channel: 'mouth.smile', value: 0.5 },
        ],
        auto: [
            { channel: 'blink.left', value: 0.8 },
            { channel: 'mouth.open', value: 0.6 },
        ],
        emotions: [
            {
                policies: [
                    { channel: 'blink.left', policy: 'attenuate', weight: 0.25 },
                    { channel: 'blink.right', policy: 'block' },
                ],
                contribution: [],
            },
        ],
        calibration,
    });
    const left = result.channels.find((entry) => entry.channel === 'blink.left');
    assert.ok(Math.abs(left.value - 0.6) < 1e-6);
    const weights = facePerformanceWeights(project, 'head');
    assert.ok(Math.abs(weights['eyelid.L.blink'] - 0.6) < 1e-5, JSON.stringify(weights));
    assert.equal(weights['eyelid.R.blink'] ?? 0, 0, 'explicit manual zero stays closed at zero');
    assert.ok(Math.abs(weights['face.smile'] - 0.5) < 1e-5);
    assert.ok(Math.abs(weights['face.mouth-open'] - 0.6) < 1e-5);

    applyFaceLocalPreset(project, 'head', AnimeEyePresetBright);
    const rebuilt = facePerformanceWeights(project, 'head');
    assert.ok(Math.abs(rebuilt['eyelid.L.blink'] - 0.6) < 1e-5, 'blink survives face rebuild by morph name');
    assert.equal(rebuilt['eyelid.R.blink'] ?? 0, 0);
    assert.ok(Math.abs(rebuilt['face.smile'] - 0.5) < 1e-5);
    assert.ok(Math.abs(rebuilt['face.mouth-open'] - 0.6) < 1e-5);
});

test('resolved blink, gaze, smile and open channels move their separate markers', () => {
    const project = Project.create();
    project.placeModel(AnimeSoftHead, { key: 'head', params: { withHair: 0 } });
    const evaluate = () => {
        const result = project.evaluate();
        const vertices = (name) => {
            const object = result.objects.find((entry) => entry.name === name);
            assert.ok(object?.vertices?.length, `${name} is evaluated`);
            return object.vertices;
        };
        const mean = (list, axis) => list.reduce((sum, vertex) => sum + vertex.position[axis], 0) / list.length;
        const moved = (before, after) => {
            const byId = new Map(before.map((vertex) => [vertex.id, vertex.position]));
            return Math.max(...after.map((vertex) => {
                const origin = byId.get(vertex.id);
                return Math.hypot(vertex.position[0] - origin[0], vertex.position[1] - origin[1], vertex.position[2] - origin[2]);
            }));
        };
        return {
            eyelidL: vertices('head/eyelid.L'),
            eyelidR: vertices('head/eyelid.R'),
            irisL: vertices('head/iris.L'),
            irisR: vertices('head/iris.R'),
            pupilL: vertices('head/pupil.L'),
            face: vertices('head/face'),
            mean,
            moved,
        };
    };
    const before = evaluate();
    applyFacePerformance(project, 'head', {
        manual: [
            { channel: 'blink.left', value: 0.5 },
            { channel: 'gaze.x', value: 0.6 },
            { channel: 'gaze.y', value: -0.4 },
            { channel: 'mouth.smile', value: 0.5 },
            { channel: 'mouth.open', value: 0.6 },
        ],
        auto: [],
        emotions: [],
        calibration,
    });
    const after = evaluate();
    assert.ok(after.moved(before.eyelidL, after.eyelidL) > 2, 'left eyelid closes partway');
    assert.ok(after.moved(before.eyelidR, after.eyelidR) < 1e-3, 'right eyelid stays open when only the left is keyed');
    const leftIrisMove = after.moved(before.irisL, after.irisL);
    const rightIrisMove = after.moved(before.irisR, after.irisR);
    assert.ok(leftIrisMove > 1 && Math.abs(leftIrisMove - rightIrisMove) < 0.05, `both irises glance together ${leftIrisMove} / ${rightIrisMove}`);
    assert.ok(after.moved(before.pupilL, after.pupilL) > 1, 'the pupil follows the iris');
    const verticalMove = Math.max(...after.irisL.map((vertex) => {
        const origin = before.irisL.find((entry) => entry.id === vertex.id).position;
        return Math.abs(vertex.position[1] - origin[1]);
    }));
    assert.ok(verticalMove > 0.5, `negative gaze.y turns the iris downward: ${verticalMove}`);
    assert.ok(after.moved(before.face, after.face) > 1, 'smile and mouth-open deform the face markers');
});

test('a face without the requested morph refuses the performance whole and names the channel', () => {
    const Plain = defineModel({
        key: 'fixtures/plain-head',
        build(m) {
            m.edit([
                { kind: 'add-boxy', name: 'head', size: [40, 40, 40] },
                { kind: 'place', name: 'head', definition: 0 },
            ]);
        },
    });
    const project = Project.create();
    project.placeModel(Plain, { key: 'plain' });
    const revision = project.revision;
    assert.throws(
        () =>
            applyFacePerformance(project, 'plain', {
                manual: [{ channel: 'blink.left', value: 0.5 }],
                auto: [],
                emotions: [],
                calibration,
            }),
        /missing expression capability.*blink\.left/,
    );
    assert.equal(project.revision, revision, 'a refused performance changes nothing');
});

test('face performance survives save and cold reopen with the same resolved readout', () => {
    const project = Project.create();
    project.placeModel(AnimeSoftHead, { key: 'head', params: { withHair: 0 } });
    const request = {
        manual: [{ channel: 'mouth.smile', value: 0.5 }],
        auto: [
            { channel: 'blink.left', value: 0.8 },
            { channel: 'mouth.open', value: 0.6 },
        ],
        emotions: [{ policies: [{ channel: 'blink.left', policy: 'attenuate', weight: 0.25 }], contribution: [] }],
        calibration,
    };
    applyFacePerformance(project, 'head', request);
    const reopened = Project.open(new TextDecoder().decode(project.save()));
    const weights = facePerformanceWeights(reopened, 'head');
    assert.ok(Math.abs(weights['eyelid.L.blink'] - 0.6) < 1e-5);
    assert.ok(Math.abs(weights['face.smile'] - 0.5) < 1e-5);
    assert.ok(Math.abs(weights['face.mouth-open'] - 0.6) < 1e-5);
    const cold = applyFacePerformance(reopened, 'head', request);
    assert.ok(Math.abs(cold.channels.find((entry) => entry.channel === 'blink.left').value - 0.6) < 1e-6);
});

test('the workbench protocol applies one resolved performance step', () => {
    const project = Project.create();
    project.placeModel(AnimeSoftHead, { key: 'head', params: { withHair: 0 } });
    const session = new WorkbenchSession(project, { sessionId: 'performance-session' });
    const answer = session.handle({
        id: 1,
        sessionId: 'performance-session',
        type: 'performance.apply',
        baseRevision: project.revision,
        path: 'head',
        performance: {
            manual: [{ channel: 'mouth.smile', value: 0.5 }],
            auto: [{ channel: 'blink.left', value: 0.8 }],
            emotions: [{ policies: [{ channel: 'blink.left', policy: 'attenuate', weight: 0.25 }], contribution: [] }],
            calibration,
        },
    });
    assert.equal(answer.ok, true, answer.error?.message);
    assert.equal(answer.data.results[0].kind, 'performance-apply');
    const weights = facePerformanceWeights(project, 'head');
    assert.ok(Math.abs(weights['eyelid.L.blink'] - 0.6) < 1e-5);
    assert.ok(Math.abs(weights['face.smile'] - 0.5) < 1e-5);
    assert.equal(answer.data.canUndo, true);
    project.undo();
    assert.ok(Math.abs((facePerformanceWeights(project, 'head')['face.smile'] ?? 0)) < 1e-5, 'one undo removes the performance step');
});
