/**
 * P1a face layers: neutral likeness stays separate from expression calibration
 * and current performance; eye spacing moves eye parts together without
 * changing eyeball size; material-only edits do not reshape the head.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { AnimeSoftHead, Project } from '../dist/index.js';

function head(params = {}) {
    const project = Project.create();
    project.placeModel(AnimeSoftHead, { key: 'head', params });
    return project;
}

function center(bounds) {
    return bounds.min.map((value, index) => (value + bounds.max[index]) / 2);
}

function faceMorphs(project) {
    const raw = JSON.parse(project.current().text);
    const face = raw.definitions.find((definition) => definition.name === 'head/face');
    assert.ok(face, 'the head face definition exists');
    return face.morphs ?? [];
}

function smileAmplitude(project) {
    const smile = faceMorphs(project).find((morph) => morph.name === 'smile');
    assert.ok(smile, 'the face carries a smile shape key');
    return Math.max(...smile.offsets.map((entry) => Math.hypot(...entry.offset)));
}

test('neutral mouth shape edits do not change the smile amplitude', () => {
    const base = head();
    const widerMouth = head({ mouthWidth: 1.15 });
    const liftedMouth = head({ mouthNeutralLift: 1.2 });
    assert.notEqual(widerMouth.current().text, base.current().text, 'neutral mouth width reshapes the resting face');
    assert.notEqual(liftedMouth.current().text, base.current().text, 'neutral mouth lift reshapes the resting face');
    const baseAmp = smileAmplitude(base);
    assert.ok(Math.abs(smileAmplitude(widerMouth) - baseAmp) / baseAmp < 0.025, 'neutral mouth width leaves the smile amplitude alone');
    assert.ok(Math.abs(smileAmplitude(liftedMouth) - baseAmp) / baseAmp < 0.025, 'neutral mouth lift leaves the smile amplitude alone');
    assert.deepEqual(faceMorphs(widerMouth).map((morph) => morph.name), faceMorphs(base).map((morph) => morph.name));

    // The calibrated smile control still owns the smile amplitude.
    const smile = head({ mouthCorner: 1.25 });
    const smileAmp = smileAmplitude(smile);
    assert.ok(Math.abs(smileAmp / baseAmp - 1.25) < 0.03, `smile calibration scales the amplitude: ${smileAmp / baseAmp}`);
});

test('eye spacing moves eyelids lashes irises and eyeballs together without resizing the eyeball', () => {
    const base = head();
    const spaced = head({ eyeSpacing: 1.15 });
    const baseSummary = base.current().summary();
    const spacedSummary = spaced.current().summary();
    const boundsOf = (summary, name) => summary.objects.find((entry) => entry.name === name).worldBounds;
    const eyeNames = ['head/eye.L', 'head/iris.L', 'head/pupil.L', 'head/eyelid.L', 'head/lash.L'];
    const baseDelta = center(boundsOf(baseSummary, eyeNames[0]))[0];
    const spacedDelta = center(boundsOf(spacedSummary, eyeNames[0]))[0] - baseDelta;
    assert.ok(Math.abs(spacedDelta - 34.5 * 0.15) < 1e-3, `eye spacing delta ${spacedDelta}`);
    for (const name of eyeNames) {
        const before = center(boundsOf(baseSummary, name));
        const after = center(boundsOf(spacedSummary, name));
        assert.ok(Math.abs(after[0] - before[0] - spacedDelta) < 1e-3, `${name} follows the eye spacing shift`);
        assert.ok(Math.abs(after[1] - before[1]) < 1e-4, `${name} keeps its height`);
    }
    const baseEye = boundsOf(baseSummary, 'head/eye.L');
    const spacedEye = boundsOf(spacedSummary, 'head/eye.L');
    assert.ok(Math.abs((spacedEye.max[0] - spacedEye.min[0]) - (baseEye.max[0] - baseEye.min[0])) < 1e-3, 'the eyeball radius does not scale with spacing');
    // The right eye moves symmetrically.
    const rightShift = center(boundsOf(spacedSummary, 'head/eyelid.R'))[0] - center(boundsOf(baseSummary, 'head/eyelid.R'))[0];
    assert.ok(Math.abs(rightShift + spacedDelta) < 1e-3, 'the right eye moves opposite the left');
});

test('an iris material edit changes only material state and keeps geometry and morphs', () => {
    const base = head();
    const recolored = head({ irisColor: '#d04040' });
    const baseSummary = base.current().summary();
    const recoloredSummary = recolored.current().summary();
    assert.deepEqual(recoloredSummary.objects, baseSummary.objects, 'no placement changes');
    assert.deepEqual(recoloredSummary.previews, baseSummary.previews, 'no mesh changes');
    assert.notDeepEqual(recoloredSummary.materials, baseSummary.materials, 'only the material slot colour changes');
    assert.equal(JSON.stringify(faceMorphs(recolored)), JSON.stringify(faceMorphs(base)), 'no expression key is rebuilt');
});
