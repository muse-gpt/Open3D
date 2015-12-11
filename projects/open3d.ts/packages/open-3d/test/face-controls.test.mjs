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
    defineModel,
    faceControlSpec,
    validateFaceControls,
    WorkbenchSession,
} from '../dist/index.js';

function displayedIrisColor(project, path) {
    const raw = JSON.parse(project.current().text);
    const definition = raw.definitions.find((entry) => entry.name === `${path}/iris.L`);
    assert.ok(definition, `${path}/iris.L exists`);
    const slots = new Set((definition.mesh.faces ?? []).map((face) => face.material));
    assert.equal(slots.size, 1, `${path}/iris.L uses one material slot`);
    return raw.materials[[...slots][0]].color.toLowerCase();
}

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

    // The 0.98 boundary is stored as f32; fresh and reopened reads share the same rule.
    const boundary = Project.create();
    boundary.placeModel(AnimeSoftHead, { key: 'head', params: { withHair: 0, eyeSpacing: 0.98 } });
    for (const target of [boundary, Project.open(boundary.current().text)]) {
        const revision = target.revision;
        assert.throws(() => applyFaceParams(target, 'head', { eyeSize: 1.2 }), /nasal-bridge/);
        assert.equal(target.revision, revision, 'the closed f32 boundary rejects without touching the project');
    }
    const upper = Project.create();
    upper.placeModel(AnimeSoftHead, { key: 'head', params: { withHair: 0, eyeSize: 1.3 } });
    for (const target of [upper, Project.open(upper.current().text)]) {
        const revision = target.revision;
        assert.throws(() => applyFaceParams(target, 'head', { eyeSpacing: 0.97 }), /nasal-bridge/);
        assert.equal(target.revision, revision);
    }
});

test('a local eye preset only resets its owned eye channels', () => {
    const project = Project.create();
    project.placeModel(AnimeSoftHead, {
        key: 'head',
        params: {
            withHair: 0,
            faceWidth: 1.1,
            mouthWidth: 1.08,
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
    close(rebuilt.params.mouthWidth, 1.08, 'the neutral mouth width stays');
    close(rebuilt.params.mouthNeutralLift, 0.4, 'the neutral mouth lift stays');
    close(rebuilt.params.mouthCorner, 1.08, 'the smile calibration stays');
    assert.equal(rebuilt.params.irisColor.toLowerCase(), '#d04040', 'the iris colour stays');
});

test('iris colour edits only touch the targeted instance across order, nesting, undo and reopen', () => {
    const project = Project.create();
    project.placeModel(AnimeSoftHead, { key: 'first', params: { withHair: 0, irisColor: '#335577' } });
    project.placeModel(AnimeSoftHead, { key: 'second', params: { withHair: 0, irisColor: '#117755' } });
    const before = project.current().summary();
    applyFaceParams(project, 'second', { irisColor: '#ee2266' });
    assert.equal(displayedIrisColor(project, 'first'), '#335577', 'the first character keeps its iris material');
    assert.equal(displayedIrisColor(project, 'second'), '#ee2266', 'the second character receives its iris material');
    assert.equal(project.inspectModel('first').params.irisColor, '#335577');
    assert.equal(project.inspectModel('second').params.irisColor, '#ee2266');
    const after = project.current().summary();
    assert.deepEqual(after.objects, before.objects, 'no geometry placement changes');
    assert.deepEqual(after.previews, before.previews, 'no definition rebuild changes');
    project.undo();
    assert.equal(displayedIrisColor(project, 'second'), '#117755', 'one undo restores the previous iris colour');
    assert.equal(project.inspectModel('second').params.irisColor, '#117755');
    project.redo();
    assert.equal(displayedIrisColor(project, 'second'), '#ee2266', 'redo restores the edited iris colour');
    assert.equal(project.inspectModel('second').params.irisColor, '#ee2266');
    const reopened = Project.open(new TextDecoder().decode(project.save()));
    assert.equal(displayedIrisColor(reopened, 'first'), '#335577');
    assert.equal(displayedIrisColor(reopened, 'second'), '#ee2266');
    applyFaceParams(reopened, 'second', { irisColor: '#22aa44' });
    assert.equal(displayedIrisColor(reopened, 'first'), '#335577');
    assert.equal(displayedIrisColor(reopened, 'second'), '#22aa44');

    // Reverse creation order and equal starting colours stay isolated too.
    const reversed = Project.create();
    reversed.placeModel(AnimeSoftHead, { key: 'second', params: { withHair: 0, irisColor: '#445566' } });
    reversed.placeModel(AnimeSoftHead, { key: 'first', params: { withHair: 0, irisColor: '#445566' } });
    applyFaceParams(reversed, 'first', { irisColor: '#cc2299' });
    assert.equal(displayedIrisColor(reversed, 'first'), '#cc2299');
    assert.equal(displayedIrisColor(reversed, 'second'), '#445566');

    // A nested instance resolves its own material binding without touching a sibling head.
    const Parent = defineModel({
        key: 'fixtures/face-parent',
        build(m) {
            m.place(AnimeSoftHead, { key: 'head', params: { withHair: 0, irisColor: '#112233' } });
        },
    });
    const nested = Project.create();
    nested.placeModel(Parent, { key: 'parent' });
    nested.placeModel(AnimeSoftHead, { key: 'solo', params: { withHair: 0, irisColor: '#778899' } });
    applyFaceParams(nested, 'parent/head', { irisColor: '#ff8800' });
    assert.equal(displayedIrisColor(nested, 'parent/head'), '#ff8800');
    assert.equal(displayedIrisColor(nested, 'solo'), '#778899', 'the sibling standalone head stays untouched');
    assert.throws(() => applyFaceParams(Project.create(), 'missing', { irisColor: '#ffffff' }), /does not exist/);
});

test('character and asset edit modes share calibration rules across public entries', () => {
    const project = Project.create();
    project.placeModel(AnimeSoftHead, { key: 'head', params: { withHair: 0, eyeSize: 1.2 } });
    assert.equal(project.inspectModel('head').calibration, 'calibrated');
    const revision = project.revision;
    assert.throws(
        () => project.reconfigureModel('head', { params: { eyeSpacing: 0.97 }, preserve: true }),
        /nasal-bridge|eyeSpacing/,
    );
    assert.equal(project.revision, revision, 'the refused generic entry changes nothing');
    assert.equal(project.inspectModel('head').params.eyeSpacing, 1);

    // Asset authoring stays free, but leaving the calibrated domain loses qualification.
    const asset = project.reconfigureModel('head', { params: { eyeSpacing: 0.97 }, preserve: true, mode: 'asset' });
    assert.ok(Math.abs(asset.params.eyeSpacing - 0.97) < 1e-5);
    assert.equal(asset.calibration, 'uncalibrated');
    const reopened = Project.open(new TextDecoder().decode(project.save()));
    assert.equal(reopened.inspectModel('head').calibration, 'uncalibrated');
    assert.throws(
        () => applyFaceParams(reopened, 'head', { mouthWidth: 1.02 }),
        /nasal-bridge|eyeSpacing/,
        'a character edit cannot silently keep an invalid asset state',
    );
    const restored = applyFaceParams(reopened, 'head', { eyeSize: 1.05, eyeSpacing: 1 });
    assert.equal(restored.calibration, 'calibrated');
    assert.equal(Project.open(new TextDecoder().decode(reopened.save())).inspectModel('head').calibration, 'calibrated');

    // The workbench entry follows the same character/asset split.
    const workbench = new WorkbenchSession(project, { sessionId: 'face-modes' });
    let id = 0;
    const ask = (request) => workbench.handle({ id: ++id, sessionId: 'face-modes', ...request });
    const before = project.revision;
    const refused = ask({
        type: 'model.reconfigure',
        baseRevision: project.revision,
        path: 'head',
        params: { eyeSize: 1.3 },
        preserve: true,
    });
    assert.equal(refused.ok, false);
    assert.equal(project.revision, before);
    const assetMode = ask({
        type: 'model.reconfigure',
        baseRevision: project.revision,
        path: 'head',
        params: { eyeSpacing: 0.97 },
        preserve: true,
        mode: 'asset',
    });
    assert.equal(assetMode.ok, true, assetMode.error?.message);
    assert.equal(assetMode.data.results[0].calibration, 'uncalibrated');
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
