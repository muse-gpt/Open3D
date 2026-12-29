/**
 * Native wardrobe rules: three-state compatibility, variants, locks and rollback.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { Project, WorkbenchSession, applyOutfit, defineModel, evaluateOutfit, planProjectOutfit } from '../dist/index.js';

const WardrobePart = defineModel({
    key: 'fixtures/wardrobe-part',
    build(m) {
        m.edit([
            { kind: 'add-boxy', name: 'part', size: [20, 20, 20] },
            { kind: 'place', name: 'part', definition: 0 },
        ]);
    },
});

const WardrobeCharacter = defineModel({
    key: 'fixtures/wardrobe-character',
    build(m) {
        m.edit([
            { kind: 'add-boxy', name: 'body', size: [40, 100, 20] },
            { kind: 'place', name: 'body', definition: 0 },
        ]);
        for (const key of ['coat.sealed', 'coat.open-back', 'wing', 'shirt', 'shirt.thick', 'strap']) {
            m.place(WardrobePart, { key });
        }
    },
});

function setPartVisible(project, path, visible) {
    const record = project.current().models().find((entry) => entry.path === path);
    assert.ok(record, `${path} record exists`);
    const commands = record.objects.map((object) => ({ kind: 'show-object', object, visible }));
    if (commands.length > 0) project.edit(commands);
}

function partVisible(project, path) {
    const record = project.current().models().find((entry) => entry.path === path);
    assert.ok(record, `${path} record exists`);
    return record.objects.every((id) => project.current().summary().objects.find((entry) => entry.id === id)?.visible === true);
}

function outfitParams(project, path) {
    const record = project.current().models().find((entry) => entry.path === path);
    return Object.fromEntries(record.params.filter((entry) => entry.name.startsWith('$o3d/outfit.')).map((entry) => [entry.name, entry.number ?? entry.color]));
}

function characterProject() {
    const project = Project.create();
    project.placeModel(WardrobeCharacter, { key: 'left' });
    project.placeModel(WardrobeCharacter, { key: 'right' });
    for (const side of ['left', 'right']) {
        setPartVisible(project, `${side}/coat.sealed`, true);
        for (const hidden of ['coat.open-back', 'wing', 'shirt', 'shirt.thick', 'strap']) {
            setPartVisible(project, `${side}/${hidden}`, false);
        }
    }
    return project;
}

const garment = (id, extra = {}) => ({
    id,
    revision: '1',
    requires: [],
    provides: [],
    occupies: [],
    blocks: [],
    needsFree: [],
    covers: [],
    variantRequires: [],
    alternatives: [],
    ...extra,
});

const catalog = {
    bodyCapabilities: [
        { id: 'shoulder', version: 1 },
        { id: 'hip', version: 1 },
    ],
    bodyRadiusMm: [{ name: 'torso', value: 100 }],
    garments: [
        garment('hair.long', { covers: ['head'] }),
        garment('collar.high', { requires: [{ id: 'shoulder', version: 1 }], covers: ['neck'] }),
        garment('hair.fluffy', { alternatives: ['hair.fluffy.tucked'] }),
        garment('hair.fluffy.tucked', { variantOf: 'hair.fluffy', variantRequires: ['hat'], provides: [{ id: 'head.under-hat', version: 1 }] }),
        garment('hat', { requires: [{ id: 'head.under-hat', version: 1 }] }),
        garment('coat.sealed', {
            requires: [{ id: 'shoulder', version: 1 }],
            occupies: ['torso.upper'],
            blocks: ['back.wing-root'],
            alternatives: ['coat.open-back'],
            fit: { region: 'torso', order: 2, innerGapMm: 4, thicknessMm: 2 },
        }),
        garment('coat.open-back', { variantOf: 'coat.sealed', occupies: ['torso.upper'], covers: ['torso.upper'] }),
        garment('wing', { needsFree: ['back.wing-root'] }),
        garment('dress', { occupies: ['torso.upper', 'torso.lower'] }),
        garment('top', { occupies: ['torso.upper'] }),
        garment('shirt', { fit: { region: 'torso', order: 1, innerGapMm: 2, thicknessMm: 1 }, covers: ['torso.inner'] }),
        garment('shirt.thick', { variantOf: 'shirt', fit: { region: 'torso', order: 1, innerGapMm: 2, thicknessMm: 3 } }),
        garment('strap', { fit: { region: 'torso', order: 3, innerGapMm: 0, thicknessMm: 2, innerMinMm: 100, innerMaxMm: 110 } }),
    ],
    evidence: [],
    interactions: [{ a: 'hair.long', b: 'collar.high', regions: ['nape'], actions: ['turn-head'] }],
};

const outfit = (worn, extra = {}) => ({ worn, variants: [], locked: [], ...extra });
const emptyChange = (extra = {}) => ({ wear: [], unwear: [], variants: [], clearVariants: [], lock: [], unlock: [], ...extra });

test('pending combinations, variants and blocked regions are classified natively', () => {
    const pending = evaluateOutfit({ outfit: outfit(['hair.long', 'collar.high']), catalog });
    assert.equal(pending.status, 'pending');
    assert.ok(pending.diagnostics.some((entry) => entry.code === 'missing-combination-evidence' && entry.actions.includes('turn-head')));
    assert.equal(evaluateOutfit({ outfit: outfit([]), catalog }).status, 'verified');

    const blocked = evaluateOutfit({ outfit: outfit(['coat.sealed', 'wing']), catalog });
    assert.equal(blocked.status, 'incompatible');
    const diagnostic = blocked.diagnostics.find((entry) => entry.code === 'blocked-region');
    assert.equal(diagnostic.region, 'back.wing-root');
    assert.deepEqual(diagnostic.alternatives, ['coat.open-back']);

    const hat = evaluateOutfit({ outfit: outfit(['hair.fluffy', 'hat']), catalog });
    assert.equal(hat.status, 'incompatible');
    assert.ok(hat.diagnostics[0].alternatives.includes('hair.fluffy.tucked'));
});

test('atomic outfit changes publish once, refuse locked replacements and roll back fit ranges', () => {
    const sealed = applyOutfit({
        current: outfit(['coat.sealed', 'wing']),
        catalog,
        change: emptyChange({ wear: ['hat'] }),
    });
    assert.equal(sealed.accepted, false);
    assert.equal(sealed.undoSteps, 0);
    assert.deepEqual(sealed.outfit.worn, ['coat.sealed', 'wing']);

    const openBack = applyOutfit({
        current: outfit(['coat.sealed', 'wing']),
        catalog,
        change: emptyChange({ variants: [{ name: 'coat.sealed', value: 'coat.open-back' }] }),
    });
    assert.equal(openBack.accepted, true);
    assert.equal(openBack.undoSteps, 1);
    assert.equal(openBack.status, 'verified');
    assert.ok(openBack.report.active.includes('coat.open-back'));

    const locked = applyOutfit({
        current: outfit(['top'], { locked: ['top'] }),
        catalog,
        change: emptyChange({ wear: ['dress'] }),
    });
    assert.equal(locked.accepted, false);
    assert.ok(locked.diagnostics.some((entry) => entry.code === 'locked-occupancy' && entry.lockedBy.includes('top')));

    const base = evaluateOutfit({ outfit: outfit(['shirt', 'coat.sealed', 'strap']), catalog });
    assert.equal(base.status, 'verified');
    assert.ok(Math.abs(base.envelopesMm.find((entry) => entry.name === 'torso').value - 111) < 1e-4);
    const rollback = applyOutfit({
        current: outfit(['shirt', 'coat.sealed', 'strap']),
        catalog,
        change: emptyChange({ variants: [{ name: 'shirt', value: 'shirt.thick' }] }),
    });
    assert.equal(rollback.accepted, false);
    assert.equal(rollback.undoSteps, 0);
    const range = rollback.diagnostics.find((entry) => entry.code === 'fit-range');
    assert.equal(range.rangeMin, 100);
    assert.equal(range.rangeMax, 110);
    assert.ok(range.actualMm > 110);

    assert.throws(
        () => evaluateOutfit({ outfit: outfit(['shirt'], { variants: [{ name: 'shirt', value: 'ghost.variant' }] }), catalog }),
        /ghost\.variant/,
    );
    assert.throws(
        () => evaluateOutfit({ outfit: outfit(['shirt'], { variants: [{ name: 'shirt', value: 'coat.open-back' }] }), catalog }),
        /does not belong/,
    );
});

test('the workbench protocol evaluates and applies wardrobe rules without project edits', () => {
    const project = Project.create();
    const session = new WorkbenchSession(project, { sessionId: 'wardrobe-wb' });
    const evaluated = session.handle({
        id: 1,
        sessionId: 'wardrobe-wb',
        type: 'wardrobe.evaluate',
        wardrobe: { outfit: outfit(['hair.long', 'collar.high']), catalog },
    });
    assert.equal(evaluated.ok, true, evaluated.error?.message);
    assert.equal(evaluated.data.report.status, 'pending');

    const applied = session.handle({
        id: 2,
        sessionId: 'wardrobe-wb',
        type: 'wardrobe.apply',
        wardrobe: {
            current: outfit(['coat.sealed', 'wing']),
            catalog,
            change: emptyChange({ variants: [{ name: 'coat.sealed', value: 'coat.open-back' }] }),
        },
    });
    assert.equal(applied.ok, true, applied.error?.message);
    assert.equal(applied.data.commit.accepted, true);
    assert.equal(applied.data.commit.status, 'verified');
    assert.equal(project.revision, 0, 'wardrobe rules do not mutate the project itself');
});

test('outfit previews confirm, cancel, repeat and reject a stale project revision', () => {
    const project = characterProject();
    const session = new WorkbenchSession(project, { sessionId: 'outfit-preview' });
    let id = 0;
    const ask = (request) => session.handle({ id: ++id, sessionId: 'outfit-preview', ...request });
    const openBack = {
        target: 'left',
        catalog,
        change: emptyChange({ variants: [{ name: 'coat.sealed', value: 'coat.open-back' }] }),
    };
    const revision = project.revision;

    const preview = ask({ type: 'wardrobe.preview', baseRevision: revision, wardrobe: openBack });
    assert.equal(preview.ok, true, preview.error?.message);
    assert.equal(preview.data.preview.accepted, true);
    assert.equal(preview.data.preview.status, 'verified');
    assert.equal(preview.data.preview.changed, true);
    assert.deepEqual(preview.data.preview.changes.variants, [{ name: 'coat.sealed', value: 'coat.open-back' }]);
    assert.deepEqual(preview.data.preview.regions, ['torso.upper']);
    assert.ok(preview.data.preview.token);
    assert.equal(project.revision, revision, 'a preview publishes nothing');
    assert.equal(partVisible(project, 'left/coat.sealed'), true);
    assert.equal(partVisible(project, 'left/coat.open-back'), false);

    // Confirming writes the outfit into the project exactly once.
    const confirmed = ask({ type: 'wardrobe.confirm', token: preview.data.preview.token });
    assert.equal(confirmed.ok, true, confirmed.error?.message);
    assert.equal(confirmed.data.commit.accepted, true);
    assert.equal(confirmed.data.commit.undoSteps, 1);
    assert.equal(confirmed.data.commit.outfit.variants[0].value, 'coat.open-back');
    assert.equal(confirmed.data.changes.variants[0].name, 'coat.sealed');
    assert.equal(project.revision, revision + 1, 'confirmation advances the project revision once');
    assert.equal(partVisible(project, 'left/coat.sealed'), false);
    assert.equal(partVisible(project, 'left/coat.open-back'), true);
    assert.equal(outfitParams(project, 'left')['$o3d/outfit.variant.coat.sealed'], 'coat.open-back');
    assert.equal(partVisible(project, 'right/coat.sealed'), true);
    assert.equal(partVisible(project, 'right/coat.open-back'), false);
    const repeated = ask({ type: 'wardrobe.confirm', token: preview.data.preview.token });
    assert.equal(repeated.ok, false);
    assert.equal(repeated.error.code, 'stale_preview');

    // Cancel keeps the original outfit and lets a fresh preview repeat the same change.
    const revert = { target: 'left', catalog, change: emptyChange({ clearVariants: ['coat.sealed'] }) };
    const first = ask({ type: 'wardrobe.preview', wardrobe: revert });
    const cancelled = ask({ type: 'wardrobe.cancel', token: first.data.preview.token });
    assert.equal(cancelled.ok, true, cancelled.error?.message);
    assert.deepEqual(cancelled.data.cancelled.clearVariants, ['coat.sealed']);
    assert.equal(cancelled.data.commit, null);
    assert.equal(partVisible(project, 'left/coat.open-back'), true, 'cancel keeps the original outfit');
    const late = ask({ type: 'wardrobe.confirm', token: first.data.preview.token });
    assert.equal(late.ok, false);
    assert.equal(late.error.code, 'stale_preview');
    const retried = ask({ type: 'wardrobe.preview', wardrobe: revert });
    assert.ok(retried.data.preview.token !== first.data.preview.token, 'each preview has its own identity');
    const reverted = ask({ type: 'wardrobe.confirm', token: retried.data.preview.token });
    assert.equal(reverted.ok, true, reverted.error?.message);
    assert.equal(reverted.data.commit.undoSteps, 1);
    assert.equal(partVisible(project, 'left/coat.sealed'), true);
    assert.equal(partVisible(project, 'left/coat.open-back'), false);
    assert.equal(project.revision, revision + 2);
    const unchangedPreview = ask({ type: 'wardrobe.preview', wardrobe: revert });
    assert.equal(unchangedPreview.data.preview.changed, false);
    const unchanged = ask({ type: 'wardrobe.confirm', token: unchangedPreview.data.preview.token });
    assert.equal(unchanged.ok, true, unchanged.error?.message);
    assert.equal(unchanged.data.commit.undoSteps, 0, 'an already selected outfit does not create history');
    assert.equal(project.revision, revision + 2, 'an unchanged confirmation keeps the revision');
    assert.ok(unchanged.data.summary && unchanged.data.details, 'an unchanged confirmation still answers the current scene');

    // A project edit between preview and confirm refuses the stale preview whole.
    const stale = ask({ type: 'wardrobe.preview', wardrobe: { target: 'left', catalog, change: emptyChange({ clearVariants: ['coat.sealed'] }) } });
    project.edit([{ kind: 'add-material', name: 'preview-guard', color: '#ffffff' }]);
    const moved = project.revision;
    const refused = ask({ type: 'wardrobe.confirm', token: stale.data.preview.token });
    assert.equal(refused.ok, false);
    assert.equal(refused.error.code, 'stale_preview');
    assert.equal(project.revision, moved, 'a stale preview never auto-commits another selection');
    const oldBase = ask({ type: 'wardrobe.apply', baseRevision: 0, wardrobe: { current: outfit(['coat.sealed']), catalog, change: emptyChange() } });
    assert.equal(oldBase.ok, false);
    assert.equal(oldBase.error.code, 'stale_revision');
});

test('a confirmed outfit commit changes one character, survives undo and cold reopen, and rolls back failures whole', () => {
    const project = characterProject();
    const session = new WorkbenchSession(project, { sessionId: 'wardrobe-commit' });
    let id = 0;
    const ask = (request) => session.handle({ id: ++id, sessionId: 'wardrobe-commit', ...request });
    const rightBefore = {
        coatSealed: partVisible(project, 'right/coat.sealed'),
        coatOpen: partVisible(project, 'right/coat.open-back'),
        wing: partVisible(project, 'right/wing'),
        params: outfitParams(project, 'right'),
    };
    const revision = project.revision;
    const change = emptyChange({
        wear: ['wing'],
        variants: [{ name: 'coat.sealed', value: 'coat.open-back' }],
    });
    const preview = ask({ type: 'wardrobe.preview', baseRevision: revision, wardrobe: { target: 'left', catalog, change } });
    assert.equal(preview.ok, true, preview.error?.message);
    assert.equal(preview.data.preview.accepted, true);
    assert.equal(preview.data.preview.changed, true);
    assert.deepEqual(preview.data.preview.changes.wear, ['wing']);
    assert.ok(preview.data.preview.visibility.some((entry) => entry.object > 0 && entry.visible === true));
    const previewBytes = Buffer.from(project.save());

    const confirmed = ask({ type: 'wardrobe.confirm', token: preview.data.preview.token });
    assert.equal(confirmed.ok, true, confirmed.error?.message);
    assert.equal(confirmed.data.commit.accepted, true);
    assert.equal(confirmed.data.commit.status, 'verified');
    assert.equal(confirmed.data.commit.undoSteps, 1);
    assert.equal(project.revision, revision + 1);
    assert.equal(previewBytes.equals(Buffer.from(project.save())), false, 'saved bytes changed after confirmation');
    assert.equal(partVisible(project, 'left/coat.sealed'), false);
    assert.equal(partVisible(project, 'left/coat.open-back'), true);
    assert.equal(partVisible(project, 'left/wing'), true);
    assert.deepEqual(
        {
            coatSealed: partVisible(project, 'right/coat.sealed'),
            coatOpen: partVisible(project, 'right/coat.open-back'),
            wing: partVisible(project, 'right/wing'),
            params: outfitParams(project, 'right'),
        },
        rightBefore,
        'the other character is untouched',
    );
    const stored = outfitParams(project, 'left');
    assert.equal(stored['$o3d/outfit.worn.coat.sealed'], 1);
    assert.equal(stored['$o3d/outfit.worn.wing'], 1);
    assert.equal(stored['$o3d/outfit.variant.coat.sealed'], 'coat.open-back');
    assert.equal(stored['$o3d/outfit.status'], 'verified');
    assert.equal(stored['$o3d/outfit.revision.wing'], '1');
    const leftDetails = confirmed.data.details.models.find((entry) => entry.path === 'left');
    assert.deepEqual(leftDetails.outfit, {
        worn: ['coat.sealed', 'wing'],
        variants: { 'coat.sealed': 'coat.open-back' },
        locked: [],
        status: 'verified',
    }, 'the workbench reads the stored outfit back for the editor');

    project.undo();
    assert.equal(project.revision, revision + 2);
    assert.equal(partVisible(project, 'left/coat.sealed'), true);
    assert.equal(partVisible(project, 'left/coat.open-back'), false);
    assert.equal(partVisible(project, 'left/wing'), false);
    assert.deepEqual(outfitParams(project, 'left'), {}, 'one undo removes the outfit state');
    project.redo();
    assert.equal(partVisible(project, 'left/coat.open-back'), true);
    assert.equal(partVisible(project, 'left/wing'), true);
    assert.equal(outfitParams(project, 'left')['$o3d/outfit.variant.coat.sealed'], 'coat.open-back');

    const reopened = Project.open(new TextDecoder().decode(project.save()));
    assert.equal(partVisible(reopened, 'left/coat.open-back'), true);
    assert.equal(partVisible(reopened, 'left/wing'), true);
    assert.equal(partVisible(reopened, 'right/coat.sealed'), true);
    const reopenedSession = new WorkbenchSession(reopened, { sessionId: 'wardrobe-reopen' });
    let reopenId = 0;
    const askReopen = (request) => reopenedSession.handle({ id: ++reopenId, sessionId: 'wardrobe-reopen', ...request });
    const reopenedInfo = askReopen({ type: 'session.open' });
    assert.equal(reopenedInfo.ok, true, reopenedInfo.error?.message);
    assert.deepEqual(reopenedInfo.data.details.models.find((entry) => entry.path === 'left').outfit, {
        worn: ['coat.sealed', 'wing'],
        variants: { 'coat.sealed': 'coat.open-back' },
        locked: [],
        status: 'verified',
    }, 'a cold reopen exposes the saved outfit to the editor');
    const back = askReopen({
        type: 'wardrobe.preview',
        baseRevision: reopened.revision,
        wardrobe: { target: 'left', catalog, change: emptyChange({ unwear: ['wing'], clearVariants: ['coat.sealed'] }) },
    });
    assert.equal(back.ok, true, back.error?.message);
    assert.equal(back.data.preview.accepted, true);
    assert.equal(back.data.preview.outfit.worn.includes('wing'), false);
    const backCommit = askReopen({ type: 'wardrobe.confirm', token: back.data.preview.token });
    assert.equal(backCommit.ok, true, backCommit.error?.message);
    assert.equal(partVisible(reopened, 'left/coat.sealed'), true);
    assert.equal(partVisible(reopened, 'left/coat.open-back'), false);
    assert.equal(partVisible(reopened, 'left/wing'), false);

    // A catalog change after preview invalidates the earlier preview token.
    const first = ask({
        type: 'wardrobe.preview',
        wardrobe: { target: 'left', catalog, change: emptyChange({ wear: ['wing'] }) },
    });
    const changedCatalog = {
        ...catalog,
        garments: catalog.garments.map((entry) => (entry.id === 'wing' ? { ...entry, revision: '2' } : entry)),
    };
    const second = ask({
        type: 'wardrobe.preview',
        wardrobe: { target: 'left', catalog: changedCatalog, change: emptyChange({ wear: ['wing'] }) },
    });
    assert.equal(second.ok, true, second.error?.message);
    const staleCatalog = ask({ type: 'wardrobe.confirm', token: first.data.preview.token });
    assert.equal(staleCatalog.ok, false);
    assert.equal(staleCatalog.error.code, 'stale_preview');

    // A last-item fit failure rolls the whole target set back with zero writes.
    const beforeFailure = reopened.revision;
    const beforeBytes = Buffer.from(reopened.save());
    const failed = askReopen({
        type: 'wardrobe.preview',
        baseRevision: reopened.revision,
        wardrobe: {
            target: 'left',
            catalog,
            change: emptyChange({ wear: ['shirt', 'coat.sealed', 'strap'], variants: [{ name: 'shirt', value: 'shirt.thick' }] }),
        },
    });
    assert.equal(failed.ok, true, failed.error?.message);
    assert.equal(failed.data.preview.accepted, false);
    assert.equal(failed.data.preview.status, 'incompatible');
    assert.ok(failed.data.preview.diagnostics.some((entry) => entry.code === 'fit-range'));
    const failedConfirm = askReopen({ type: 'wardrobe.confirm', token: failed.data.preview.token });
    assert.equal(failedConfirm.ok, true, failedConfirm.error?.message);
    assert.equal(failedConfirm.data.commit.accepted, false);
    assert.equal(failedConfirm.data.commit.undoSteps, 0);
    assert.equal(reopened.revision, beforeFailure, 'a failed wardrobe commit writes nothing');
    assert.ok(beforeBytes.equals(Buffer.from(reopened.save())), 'failed confirmation keeps saved bytes identical');
});

const openBackChange = () => emptyChange({ variants: [{ name: 'coat.sealed', value: 'coat.open-back' }] });

function singleRootProject() {
    const project = Project.create();
    project.placeModel(WardrobeCharacter, { key: 'left' });
    setPartVisible(project, 'left/coat.sealed', true);
    for (const hidden of ['coat.open-back', 'wing', 'shirt', 'shirt.thick', 'strap']) {
        setPartVisible(project, `left/${hidden}`, false);
    }
    return project;
}

function rejectsCode(error, code) {
    assert.equal(error.code, code, `${error.code} !== ${code}: ${error.message}`);
}

test('an omitted target is ambiguous when two qualified roots exist', () => {
    const project = characterProject();
    assert.throws(
        () => planProjectOutfit(project.current().text, { target: '', catalog, change: openBackChange() }),
        (error) => { rejectsCode(error, 'wardrobe_target_ambiguous'); return true; },
    );
});

test('a garment part path is rejected as a non-root target', () => {
    const project = characterProject();
    assert.throws(
        () => planProjectOutfit(project.current().text, { target: 'left/coat.sealed', catalog, change: openBackChange() }),
        (error) => { rejectsCode(error, 'wardrobe_target_is_part'); return true; },
    );
});

test('an explicit qualified root plans its own parts and lists both candidates', () => {
    const project = characterProject();
    const plan = planProjectOutfit(project.current().text, { target: 'left', catalog, change: openBackChange() });
    assert.equal(plan.accepted, true);
    assert.equal(plan.target, 'left');
    assert.equal(plan.outcome, 'visibility_change');
    assert.deepEqual(plan.candidates, ['left', 'right']);
    assert.ok(plan.visibility.some((entry) => entry.object === 1 && entry.visible === false));
    assert.ok(plan.visibility.some((entry) => entry.object === 2 && entry.visible === true));
    assert.ok(!plan.visibility.some((entry) => entry.object >= 7), 'no right-instance object is touched');
});

test('implicit target refuses ambiguity with zero writes; a part target refuses; explicit left commits once and one undo restores', () => {
    const project = characterProject();
    const session = new WorkbenchSession(project, { sessionId: 'wardrobe-c0' });
    let id = 0;
    const ask = (request) => session.handle({ id: ++id, sessionId: 'wardrobe-c0', ...request });
    const revision = project.revision;

    const implicit = ask({ type: 'wardrobe.preview', wardrobe: { catalog, change: openBackChange() } });
    assert.equal(implicit.ok, false);
    rejectsCode(implicit.error, 'wardrobe_target_ambiguous');
    assert.equal(project.revision, revision, 'an ambiguous preview publishes nothing');
    assert.equal(partVisible(project, 'left/coat.sealed'), true);
    assert.equal(partVisible(project, 'right/coat.sealed'), true);

    const part = ask({ type: 'wardrobe.preview', wardrobe: { target: 'left/coat.sealed', catalog, change: openBackChange() } });
    assert.equal(part.ok, false);
    rejectsCode(part.error, 'wardrobe_target_is_part');
    assert.equal(project.revision, revision, 'a part-target preview publishes nothing');
    assert.deepEqual(outfitParams(project, 'left/coat.sealed'), {}, 'no outfit parameter is written onto a part');

    const preview = ask({ type: 'wardrobe.preview', baseRevision: revision, wardrobe: { target: 'left', catalog, change: openBackChange() } });
    assert.equal(preview.ok, true, preview.error?.message);
    assert.equal(preview.data.preview.target, 'left');
    assert.deepEqual(preview.data.preview.candidates, ['left', 'right']);
    const confirmed = ask({ type: 'wardrobe.confirm', token: preview.data.preview.token });
    assert.equal(confirmed.ok, true, confirmed.error?.message);
    assert.equal(project.revision, revision + 1);
    assert.equal(partVisible(project, 'left/coat.sealed'), false);
    assert.equal(partVisible(project, 'left/coat.open-back'), true);
    assert.equal(partVisible(project, 'right/coat.sealed'), true);
    assert.equal(partVisible(project, 'right/coat.open-back'), false);

    project.undo();
    assert.equal(project.revision, revision + 2);
    assert.equal(partVisible(project, 'left/coat.sealed'), true);
    assert.equal(partVisible(project, 'left/coat.open-back'), false);
    assert.deepEqual(outfitParams(project, 'left'), {}, 'one undo restores the left instance');
});

test('a single root resolves an implicit target; an explicit right root touches only the right instance', () => {
    const single = singleRootProject();
    const singlePlan = planProjectOutfit(single.current().text, { target: '', catalog, change: openBackChange() });
    assert.equal(singlePlan.accepted, true);
    assert.equal(singlePlan.target, 'left');
    assert.deepEqual(singlePlan.candidates, ['left']);

    const both = characterProject();
    const rightPlan = planProjectOutfit(both.current().text, { target: 'right', catalog, change: openBackChange() });
    assert.equal(rightPlan.accepted, true);
    assert.equal(rightPlan.target, 'right');
    assert.ok(rightPlan.visibility.some((entry) => entry.object === 8 && entry.visible === false));
    assert.ok(rightPlan.visibility.some((entry) => entry.object === 9 && entry.visible === true));
    assert.ok(!rightPlan.visibility.some((entry) => entry.object < 7), 'no left-instance object is touched');
});

test('conflicting explicit wardrobe targets are refused as one error with zero writes', () => {
    const project = characterProject();
    const session = new WorkbenchSession(project, { sessionId: 'wardrobe-target-conflict' });
    let id = 0;
    const ask = (request) => session.handle({ id: ++id, sessionId: 'wardrobe-target-conflict', ...request });
    const revision = project.revision;
    const before = project.current().text;
    const change = emptyChange({ variants: [{ name: 'coat.sealed', value: 'coat.open-back' }] });
    const cases = [
        { request: { target: 'left', path: 'right' }, sources: ['request.target', 'request.path'] },
        { request: { target: 'left', wardrobe: { target: 'right' } }, sources: ['request.target', 'wardrobe.target'] },
        { request: { path: 'left', wardrobe: { target: 'right' } }, sources: ['request.path', 'wardrobe.target'] },
    ];
    for (const { request, sources } of cases) {
        const answer = ask({
            type: 'wardrobe.preview',
            ...request,
            wardrobe: { catalog, change, ...(request.wardrobe ?? {}) },
        });
        assert.equal(answer.ok, false, `${sources.join(' vs ')} must be refused`);
        assert.equal(answer.error.code, 'target_conflict');
        for (const source of sources) assert.ok(answer.error.message.includes(source), `error names ${source}: ${answer.error.message}`);
        assert.ok(answer.error.message.includes('left') && answer.error.message.includes('right'), 'error carries both conflicting values');
        assert.equal(project.revision, revision, 'a refused preview publishes nothing');
        assert.equal(project.current().text, before, 'a refused preview leaves the document untouched');
        assert.equal(partVisible(project, 'left/coat.sealed'), true);
        assert.equal(partVisible(project, 'left/coat.open-back'), false);
    }
    const agreed = ask({
        type: 'wardrobe.preview',
        target: 'left',
        path: 'left',
        wardrobe: { target: 'left', catalog, change },
    });
    assert.equal(agreed.ok, true, agreed.error?.message);
    assert.equal(agreed.data.preview.target, 'left');
    assert.equal(agreed.data.preview.accepted, true);
});

test('a cancelled preview cannot be resurrected after a later confirm, undo and rollback', () => {
    const project = characterProject();
    const session = new WorkbenchSession(project, { sessionId: 'wardrobe-resurrection' });
    let id = 0;
    const ask = (request) => session.handle({ id: ++id, sessionId: 'wardrobe-resurrection', ...request });
    const baseRevision = project.revision;
    const cancelChange = emptyChange({ clearVariants: ['coat.sealed'] });
    const previewX = ask({ type: 'wardrobe.preview', wardrobe: { target: 'left', catalog, change: cancelChange } });
    assert.equal(previewX.ok, true, previewX.error?.message);
    const cancelled = ask({ type: 'wardrobe.cancel', token: previewX.data.preview.token });
    assert.equal(cancelled.ok, true, cancelled.error?.message);

    const confirmChange = emptyChange({ variants: [{ name: 'coat.sealed', value: 'coat.open-back' }] });
    const previewY = ask({ type: 'wardrobe.preview', wardrobe: { target: 'left', catalog, change: confirmChange } });
    assert.equal(previewY.ok, true, previewY.error?.message);
    const confirmed = ask({ type: 'wardrobe.confirm', token: previewY.data.preview.token });
    assert.equal(confirmed.ok, true, confirmed.error?.message);
    assert.equal(project.revision, baseRevision + 1);
    const undone = project.undo();
    assert.equal(undone.revision, baseRevision + 2, 'undo claims a newer revision and serial');
    const changedBefore = project.current().text;
    const resurrected = ask({ type: 'wardrobe.confirm', token: previewX.data.preview.token });
    assert.equal(resurrected.ok, false);
    assert.equal(resurrected.error.code, 'stale_preview');
    assert.equal(project.revision, undone.revision, 'the dead preview writes nothing');
    assert.equal(project.current().text, changedBefore);
    const replay = ask({ type: 'wardrobe.confirm', token: previewY.data.preview.token });
    assert.equal(replay.ok, false, 'a confirmed preview cannot be confirmed twice after undo');
    assert.equal(project.current().text, changedBefore);
});

