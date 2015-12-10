/**
 * First-batch calibrated face controls: bounded inputs, joint forbidden zone,
 * vetted local presets and one-step undo on one placed head.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import {
    ANIME_FACE_CONTROLS,
    AnimeEyePresetBright,
    AnimeSoftHead,
    FACE_JOINT_FORBIDDEN_ZONES,
    Project,
    applyFaceLocalPreset,
    applyFaceParams,
    faceControlSpec,
    validateFaceControls,
    WorkbenchSession,
} from '../dist/index.js';

function headProject() {
    const project = Project.create();
    project.placeModel(AnimeSoftHead, { key: 'head', params: { withHair: 0 } });
    return project;
}

test('first-batch controls declare ownership and refuse the nasal-bridge joint zone', () => {
    assert.equal(ANIME_FACE_CONTROLS.length, 5);
    assert.equal(faceControlSpec('irisColor').owner, 'appearance');
    assert.equal(faceControlSpec('irisColor').status, 'open');
    assert.deepEqual(faceControlSpec('eyeSpacing').affects.includes('gaze'), true);
    assert.equal(faceControlSpec('eyeSpacing').status, 'open');
    assert.equal(faceControlSpec('mouthWidth').owner, 'neutral');
    assert.equal(faceControlSpec('mouthWidth').status, 'candidate');
    for (const control of ANIME_FACE_CONTROLS) {
        assert.ok(control.baseline !== undefined, `${control.id} declares a baseline`);
        assert.ok(control.unit, `${control.id} declares a unit`);
        assert.ok(control.invariants.length > 0, `${control.id} declares invariants`);
        assert.ok(control.keeps.length > 0, `${control.id} declares what stays untouched`);
        assert.ok(control.actions.length > 0, `${control.id} lists covering actions`);
    }
    assert.equal(Object.isFrozen(FACE_JOINT_FORBIDDEN_ZONES), true);
    assert.ok(FACE_JOINT_FORBIDDEN_ZONES.some((zone) => zone.a === 'eyeSize' && zone.b === 'eyeSpacing'));
    assert.throws(() => validateFaceControls({ eyeSpacing: 0.9 }), /eyeSpacing/);
    assert.throws(() => validateFaceControls({ eyeSize: Number.NaN }), /eyeSize/);
    assert.throws(() => validateFaceControls({ eyeSize: 1.4 }), /eyeSize/);
    assert.throws(() => validateFaceControls({ eyeSize: 1.2, eyeSpacing: 0.97 }), /nasal-bridge/);
    assert.doesNotThrow(() => validateFaceControls({ eyeSize: 1.06, eyeSpacing: 1.03 }));
    assert.doesNotThrow(() => validateFaceControls(AnimeEyePresetBright.params));
});

test('a local preset rebuilds one head in one undo step and material edits keep geometry', () => {
    const project = headProject();
    const before = project.current().summary();
    const rebuilt = applyFaceLocalPreset(project, 'head', AnimeEyePresetBright);
    assert.equal(rebuilt.params.eyeSpacing, 1.03);
    assert.equal(rebuilt.params.eyeSize, 1.06);
    assert.equal(rebuilt.params.eyeCornerTilt, 4);
    const revision = project.revision;
    project.undo();
    assert.deepEqual(project.current().summary().objects, before.objects, 'one undo restores the earlier head');
    assert.equal(project.revision, revision + 1);

    const baseObjects = project.current().summary().objects;
    const basePreviews = project.current().summary().previews;
    applyFaceParams(project, 'head', { irisColor: '#d04040' });
    const recolored = project.current().summary();
    assert.deepEqual(recolored.objects, baseObjects, 'colour only changes material state');
    assert.deepEqual(recolored.previews, basePreviews, 'no geometry rebuild for iris colour');
    assert.ok(recolored.materials.some((slot) => slot.color.toLowerCase() === '#d04040'));

    const badRevision = project.revision;
    assert.throws(() => applyFaceParams(project, 'head', { eyeSpacing: 0.9 }), /eyeSpacing/);
    assert.equal(project.revision, badRevision, 'refused controls never touch the project');

    // A partial edit is checked against the parameters already on the head.
    const enlarged = Project.create();
    enlarged.placeModel(AnimeSoftHead, { key: 'head', params: { withHair: 0, eyeSize: 1.2 } });
    const enlargedRevision = enlarged.revision;
    assert.throws(() => applyFaceParams(enlarged, 'head', { eyeSpacing: 0.97 }), /nasal-bridge/);
    assert.equal(enlarged.revision, enlargedRevision, 'the forbidden joint edit changes nothing');
    const narrowed = Project.create();
    narrowed.placeModel(AnimeSoftHead, { key: 'head', params: { withHair: 0, eyeSpacing: 0.97 } });
    const narrowedRevision = narrowed.revision;
    assert.throws(() => applyFaceParams(narrowed, 'head', { eyeSize: 1.2 }), /nasal-bridge/);
    assert.equal(narrowed.revision, narrowedRevision);
    // Unrelated controls still work on those heads.
    assert.doesNotThrow(() => applyFaceParams(enlarged, 'head', { mouthWidth: 1.05 }));
});

test('a local eye preset only resets its owned eye channels', () => {
    const project = Project.create();
    project.placeModel(AnimeSoftHead, {
        key: 'head',
        params: {
            withHair: 0,
            faceWidth: 1.1,
            mouthWidth: 1.12,
            mouthNeutralLift: 0.4,
            mouthCorner: 1.08,
            irisColor: '#d04040',
            eyeSpacing: 1.05,
            eyeSize: 1.2,
            eyeCornerTilt: -6,
        },
    });
    const rebuilt = applyFaceLocalPreset(project, 'head', AnimeEyePresetBright);
    assert.equal(rebuilt.params.eyeSpacing, 1.03);
    assert.equal(rebuilt.params.eyeSize, 1.06);
    assert.equal(rebuilt.params.eyeCornerTilt, 4);
    const close = (actual, expected, label) => {
        assert.ok(Math.abs(actual - expected) < 1e-5, `${label}: ${actual} vs ${expected}`);
    };
    assert.equal(rebuilt.params.withHair, 0, 'the hair-swap choice stays');
    close(rebuilt.params.faceWidth, 1.1, 'a non-eye face proportion stays');
    close(rebuilt.params.mouthWidth, 1.12, 'the neutral mouth width stays');
    close(rebuilt.params.mouthNeutralLift, 0.4, 'the neutral mouth lift stays');
    close(rebuilt.params.mouthCorner, 1.08, 'the smile calibration stays');
    assert.equal(rebuilt.params.irisColor.toLowerCase(), '#d04040', 'the iris colour stays');
});

test('the workbench protocol applies calibrated face controls and presets', () => {
    const project = headProject();
    const session = new WorkbenchSession(project, { sessionId: 'face-session' });
    let id = 0;
    const ask = (request) => session.handle({ id: ++id, sessionId: 'face-session', ...request });

    const preset = ask({ type: 'face.preset', baseRevision: project.revision, path: 'head', preset: 'bright' });
    assert.equal(preset.ok, true, preset.error?.message);
    assert.equal(preset.data.results[0].kind, 'face-preset');
    assert.equal(preset.data.results[0].params.eyeSize, 1.06);

    const colour = ask({ type: 'face.apply', baseRevision: project.revision, path: 'head', params: { irisColor: '#d04040' } });
    assert.equal(colour.ok, true, colour.error?.message);
    assert.equal(colour.data.results[0].kind, 'face-apply');
    assert.ok(project.current().summary().materials.some((slot) => slot.color.toLowerCase() === '#d04040'));

    const revision = project.revision;
    const refused = ask({ type: 'face.apply', baseRevision: revision, path: 'head', params: { eyeSpacing: 0.9 } });
    assert.equal(refused.ok, false);
    assert.equal(project.revision, revision, 'a refused calibrated control leaves the project untouched');
});
