/**
 * Native wardrobe rules: three-state compatibility, variants, locks and rollback.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { Project, WorkbenchSession, applyOutfit, evaluateOutfit } from '../dist/index.js';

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
    const project = Project.create();
    const session = new WorkbenchSession(project, { sessionId: 'outfit-preview' });
    let id = 0;
    const ask = (request) => session.handle({ id: ++id, sessionId: 'outfit-preview', ...request });
    const openBack = {
        current: outfit(['coat.sealed', 'wing']),
        catalog,
        change: emptyChange({ variants: [{ name: 'coat.sealed', value: 'coat.open-back' }] }),
    };

    const preview = ask({ type: 'wardrobe.preview', baseRevision: project.revision, wardrobe: openBack });
    assert.equal(preview.ok, true, preview.error?.message);
    assert.equal(preview.data.preview.accepted, true);
    assert.equal(preview.data.preview.status, 'verified');
    assert.deepEqual(preview.data.preview.changes.variants, [{ name: 'coat.sealed', value: 'coat.open-back' }]);
    assert.deepEqual(preview.data.preview.regions, ['torso.upper']);
    assert.ok(preview.data.preview.token);
    assert.equal(project.revision, 0, 'a preview publishes nothing');

    // Confirming consumes the preview exactly once.
    const confirmed = ask({ type: 'wardrobe.confirm', token: preview.data.preview.token });
    assert.equal(confirmed.ok, true, confirmed.error?.message);
    assert.equal(confirmed.data.commit.accepted, true);
    assert.equal(confirmed.data.commit.outfit.variants[0].value, 'coat.open-back');
    assert.equal(confirmed.data.changes.variants[0].name, 'coat.sealed');
    const repeated = ask({ type: 'wardrobe.confirm', token: preview.data.preview.token });
    assert.equal(repeated.ok, false);
    assert.equal(repeated.error.code, 'stale_preview');

    // Cancel keeps the original outfit and lets a fresh preview repeat the same change.
    const first = ask({ type: 'wardrobe.preview', wardrobe: openBack });
    const cancelled = ask({ type: 'wardrobe.cancel', token: first.data.preview.token });
    assert.equal(cancelled.ok, true, cancelled.error?.message);
    assert.equal(cancelled.data.cancelled.variants[0].value, 'coat.open-back');
    const late = ask({ type: 'wardrobe.confirm', token: first.data.preview.token });
    assert.equal(late.ok, false);
    assert.equal(late.error.code, 'stale_preview');
    const retried = ask({ type: 'wardrobe.preview', wardrobe: openBack });
    assert.ok(retried.data.preview.token !== first.data.preview.token, 'each preview has its own identity');
    assert.equal(ask({ type: 'wardrobe.confirm', token: retried.data.preview.token }).ok, true);

    // A project edit between preview and confirm refuses the stale preview whole.
    const stale = ask({ type: 'wardrobe.preview', wardrobe: openBack });
    project.edit([{ kind: 'add-material', name: 'preview-guard', color: '#ffffff' }]);
    const moved = project.revision;
    const refused = ask({ type: 'wardrobe.confirm', token: stale.data.preview.token });
    assert.equal(refused.ok, false);
    assert.equal(refused.error.code, 'stale_preview');
    assert.equal(project.revision, moved, 'a stale preview never auto-commits another selection');
    const oldBase = ask({ type: 'wardrobe.apply', baseRevision: 0, wardrobe: openBack });
    assert.equal(oldBase.ok, false);
    assert.equal(oldBase.error.code, 'stale_revision');
});
