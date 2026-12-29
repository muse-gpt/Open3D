/**
 * The project transaction surface: one atomic batch per edit, undo and redo
 * that always move the revision forward, pinned snapshots and a closed state
 * that refuses every later call.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { Project } from '../dist/index.js';

/** A project with a 100 mm crate placed once. */
function placed() {
    const project = Project.create();
    project.edit([{ kind: 'add-boxy', name: 'crate', size: [100, 100, 100] }]);
    project.edit([{ kind: 'place', name: 'crate-a', definition: 0 }]);
    return project;
}

test('a project counts revisions and reports what each batch changed', () => {
    const project = Project.create();
    assert.equal(project.revision, 0);
    const first = project.edit([{ kind: 'add-boxy', name: 'crate', size: [100, 100, 100] }]);
    assert.equal(first.revision, 1);
    assert.deepEqual(first.changed.definitions, [{ id: 0, kind: 'added', reasons: ['added'], name: 'crate' }]);
    assert.deepEqual(first.changed.objects, []);
    assert.deepEqual(first.changed.affected, [], 'an unplaced definition appears nowhere yet');
    const second = project.edit([{ kind: 'place', name: 'crate-a', definition: 0 }]);
    assert.equal(second.revision, 2);
    assert.deepEqual(second.changed.objects, [{ id: 0, kind: 'added', reasons: ['added'], name: 'crate-a' }]);
    assert.deepEqual(second.changed.affected, [0]);
    assert.deepEqual(second.changed.definitions, [], 'an unchanged definition is not listed');
    assert.deepEqual(second.changed.materials, []);
    assert.deepEqual(second.changed.textures, []);
    assert.deepEqual(second.changed.clips, []);
    assert.equal(second.changed.skeleton, undefined);
});

test('undo restores the previous body under a newer revision', () => {
    const project = placed();
    assert.equal(project.revision, 2);
    assert.equal(project.canUndo, true);
    const undone = project.undo();
    assert.equal(undone.revision, 3, 'undo produces a new revision instead of reusing revision 1');
    assert.equal(project.revision, 3);
    assert.equal(project.current().summary().counts.objects, 0, 'the placement is gone');
    assert.equal(project.current().summary().counts.definitions, 1, 'the crate remains');
    assert.deepEqual(undone.changed.objects, [{ id: 0, kind: 'removed', reasons: ['removed'], name: 'crate-a' }]);
    assert.deepEqual(undone.changed.affected, [0], 'the dropped placement is listed so caches release it');
    assert.equal(project.canRedo, true);
    const redone = project.redo();
    assert.equal(redone.revision, 4);
    assert.deepEqual(redone.changed.objects, [{ id: 0, kind: 'added', reasons: ['added'], name: 'crate-a' }]);
    assert.deepEqual(redone.changed.affected, [0]);
    assert.equal(project.current().summary().counts.objects, 1);
    assert.equal(project.canRedo, false);
});

test('an edit after undo clears the redo branch', () => {
    const project = placed();
    project.undo();
    assert.equal(project.canRedo, true);
    project.edit([{ kind: 'add-boxy', name: 'lid', size: [100, 20, 100] }]);
    assert.equal(project.canRedo, false, 'the abandoned branch is dropped');
    assert.throws(() => project.redo(), /no undone batch/, 'the dropped branch cannot be replayed');
});

test('undo refuses a base the project has moved past', () => {
    const project = placed();
    assert.throws(() => project.undo(1), /stale_revision/, 'revision 1 is two batches behind');
    assert.equal(project.revision, 2, 'a refused undo changes nothing');
    assert.equal(project.undo(2).revision, 3);
});

test('an edit states its base and a stale one is refused whole', () => {
    const project = placed();
    assert.throws(
        () => project.edit([{ kind: 'add-boxy', name: 'lid', size: [10, 10, 10] }], { base: 0 }),
        /stale_revision/,
    );
    assert.equal(project.revision, 2, 'the refused batch never moved the revision');
    assert.equal(project.current().summary().counts.definitions, 1);
    project.edit([{ kind: 'add-boxy', name: 'lid', size: [10, 10, 10] }], { base: 2 });
    assert.equal(project.revision, 3);
});

test('save writes the document only and re-opens with an empty history', () => {
    const project = placed();
    const bytes = project.save();
    assert.ok(bytes instanceof Uint8Array && bytes.length > 0);
    const reopened = Project.open(new TextDecoder().decode(bytes));
    assert.equal(reopened.revision, 2, 'the saved revision survives the round trip');
    assert.equal(reopened.canUndo, false, 'history is session state, not project data');
    assert.equal(reopened.current().summary().counts.objects, 1);
});

test('a snapshot pins one revision and refuses reads after dispose', () => {
    const project = placed();
    const snapshot = project.snapshot();
    assert.equal(snapshot.revision, 2);
    project.edit([{ kind: 'add-boxy', name: 'lid', size: [10, 10, 10] }]);
    assert.equal(project.revision, 3);
    assert.equal(snapshot.read().summary().counts.definitions, 1, 'the snapshot keeps its own revision');
    assert.equal(snapshot.read().revision, 2);
    snapshot.dispose();
    assert.throws(() => snapshot.read(), /closed/);
});

test('a closed project refuses every later call', () => {
    const project = placed();
    project.close();
    assert.throws(() => project.revision, /closed/);
    assert.throws(() => project.edit([{ kind: 'add-boxy', name: 'x', size: [1, 1, 1] }]), /closed/);
    assert.throws(() => project.undo(), /closed/);
    assert.throws(() => project.snapshot(), /closed/);
    assert.throws(() => project.save(), /closed/);
    project.close();
});

/** The D1 hinge prop: a body plus two placements of one 300 x 20 x 200 lid. */
function hingeProject() {
    const project = Project.create();
    const built = project.edit([
        { kind: 'add-boxy', name: 'body', size: [300, 120, 200] },
        { kind: 'place', name: 'body', definition: 0, transform: { translation: [0, -60, 100] } },
        { kind: 'add-boxy', name: 'lid', size: [300, 20, 200] },
        { kind: 'place', name: 'lid', definition: 1 },
        { kind: 'place', name: 'lid-spare', definition: 1, transform: { translation: [420, 0, 0] } },
    ]);
    assert.deepEqual(built.changed.definitions.map((change) => change.id), [0, 1]);
    assert.deepEqual(built.changed.affected, [0, 1, 2]);
    return project;
}

const BEVEL_4 = { kind: 'bevel', edges: [[3, 7], [7, 6], [6, 2], [2, 3]], width: 4, segments: 1 };

test('a shared definition edit invalidates every placement without listing object writes', () => {
    const project = hingeProject();
    const added = project.edit([{ kind: 'modifier-add', definition: 1, modifier: BEVEL_4 }]);
    assert.deepEqual(added.changed.definitions, [{ id: 1, kind: 'changed', reasons: ['modifiers'], name: 'lid' }]);
    assert.deepEqual(added.changed.objects, [], 'no placement was written directly');
    assert.deepEqual(added.changed.affected, [1, 2], 'both lids share the definition and both refresh');

    const wider = project.edit([{
        kind: 'modifier-update',
        definition: 1,
        index: 0,
        modifier: { ...BEVEL_4, width: 8 },
    }]);
    assert.deepEqual(wider.changed.definitions, [{ id: 1, kind: 'changed', reasons: ['modifiers'], name: 'lid' }]);
    assert.deepEqual(wider.changed.objects, []);
    assert.deepEqual(wider.changed.affected, [1, 2]);
    const area = wider.document.diagnose({ definition: 1 }).meshes[0].surfaceArea;
    assert.ok(area < 172_000, `the chamfer trims the lid surface: ${area}`);
});

test('moving one lid reports only that placement and leaves the spare alone', () => {
    const project = hingeProject();
    const before = project.current().summary();
    assert.equal(before.objects[1].worldBounds.max[1], 10, 'the lid lies flat');
    const moved = project.edit([{
        kind: 'transform-object',
        object: 1,
        transform: { rotation: [-Math.SQRT1_2, 0, 0, Math.SQRT1_2] },
    }]);
    assert.deepEqual(moved.changed.definitions, [], 'the shared definition is untouched');
    assert.deepEqual(moved.changed.objects, [{ id: 1, kind: 'changed', reasons: ['transform'], name: 'lid' }]);
    assert.deepEqual(moved.changed.affected, [1], 'only the moved lid refreshes');
    const after = moved.document.summary();
    assert.ok(after.objects[1].worldBounds.max[1] > 90, `the lid now stands up: ${JSON.stringify(after.objects[1].worldBounds)}`);
    assert.deepEqual(after.objects[2].worldBounds, before.objects[2].worldBounds, 'the spare lid keeps its exact bounds');
});

test('hiding a placement reports visibility on that placement alone', () => {
    const project = hingeProject();
    assert.equal(project.current().summary().counts.visibleObjects, 3);
    const hidden = project.edit([{ kind: 'show-object', object: 2, visible: false }]);
    assert.deepEqual(hidden.changed.definitions, []);
    assert.deepEqual(hidden.changed.objects, [{ id: 2, kind: 'changed', reasons: ['visibility'], name: 'lid-spare' }]);
    assert.deepEqual(hidden.changed.affected, [2]);
    assert.equal(hidden.document.summary().counts.visibleObjects, 2);
});

test('materials and overrides describe their own scope', () => {
    const project = hingeProject();
    const material = project.edit([
        { kind: 'add-material', name: 'brass', color: '#cc9933' },
        { kind: 'override-material', object: 1, slot: 0, material: 1 },
    ]);
    assert.deepEqual(material.changed.materials, [{ slot: 1, name: 'brass', change: 'added' }]);
    assert.deepEqual(material.changed.objects, [{ id: 1, kind: 'changed', reasons: ['material-override'], name: 'lid' }]);
    assert.deepEqual(material.changed.affected, [1], 'only the overridden lid paints the new slot');

    // Repainting one face of the shared body definition reaches only the
    // placement that draws it.
    const painted = project.edit([{ kind: 'assign-material', definition: 0, by: { kind: 'ids', ids: [0] }, slot: 1 }]);
    assert.deepEqual(painted.changed.definitions, [{ id: 0, kind: 'changed', reasons: ['face-material'], name: 'body' }]);
    assert.deepEqual(painted.changed.objects, []);
    assert.deepEqual(painted.changed.affected, [0], 'only the body placement draws the repainted definition');
});

test('a cancelled or refused edit changes nothing and keeps history intact', () => {
    const project = hingeProject();
    const before = project.current().text;
    const revision = project.revision;
    const controller = new AbortController();
    controller.abort();
    assert.throws(
        () => project.edit([{ kind: 'add-material', name: 'brass', color: '#cc9933' }], { signal: controller.signal }),
        /cancelled/,
    );
    assert.equal(project.revision, revision, 'a cancelled edit does not move the revision');
    assert.equal(project.current().text, before, 'a cancelled edit leaves the body untouched');

    assert.throws(
        () => project.edit([{ kind: 'extrude', definition: 1, point: [0, 900, 0], distance: 5 }]),
        /invalid_input/,
    );
    assert.equal(project.revision, revision, 'a refused edit does not move the revision');
    assert.deepEqual(project.undo().changed.objects.length > 0, true, 'history still reaches the previous batch');
    assert.equal(project.revision, revision + 1);
});

test('undo and redo report the same invalidation set as forward edits', () => {
    const project = hingeProject();
    project.edit([{ kind: 'modifier-add', definition: 1, modifier: BEVEL_4 }]);
    project.edit([{
        kind: 'transform-object',
        object: 1,
        transform: { rotation: [-Math.SQRT1_2, 0, 0, Math.SQRT1_2] },
    }]);
    const undoneMove = project.undo();
    assert.deepEqual(undoneMove.changed.objects, [{ id: 1, kind: 'changed', reasons: ['transform'], name: 'lid' }]);
    assert.deepEqual(undoneMove.changed.affected, [1]);
    assert.equal(undoneMove.changed.definitions.length, 0);
    const redoneMove = project.redo();
    assert.deepEqual(redoneMove.changed.objects, [{ id: 1, kind: 'changed', reasons: ['transform'], name: 'lid' }]);
    assert.deepEqual(redoneMove.changed.affected, [1]);

    // Step back over the move and then over the shared bevel: the bevel undo
    // names both lids again.
    project.undo();
    const undoneBevel = project.undo();
    assert.deepEqual(undoneBevel.changed.definitions, [{ id: 1, kind: 'changed', reasons: ['modifiers'], name: 'lid' }]);
    assert.deepEqual(undoneBevel.changed.objects, []);
    assert.deepEqual(undoneBevel.changed.affected, [1, 2]);
});

test('project credentials bind identity, generation, serial and candidate across rollback and undo', () => {
    const project = placed();
    const first = project.credential;
    const accepted = project.edit([{ kind: 'add-material', name: 'brass', color: '#cc9933' }], { base: first });
    assert.equal(accepted.revision, 3);
    assert.notEqual(accepted.credential.serial, first.serial, 'a commit consumes a new serial');
    assert.throws(() => project.edit([{ kind: 'add-material', name: 'late', color: '#ffffff' }], { base: first }), /stale_revision/);

    const other = placed();
    assert.throws(
        () => other.edit([{ kind: 'add-material', name: 'foreign', color: '#ffffff' }], { base: project.credential }),
        /stale_session/,
        'a credential from another project never names this state',
    );
    const before = Buffer.from(other.save());
    assert.throws(
        () => other.undo(project.credential),
        /stale_session/,
        'undo refuses a foreign credential',
    );
    assert.ok(before.equals(Buffer.from(other.save())), 'a refused foreign call writes nothing');

    const undoBase = project.credential;
    const undone = project.undo(undoBase);
    assert.equal(undone.revision, 4);
    assert.equal(project.credential.serial > undoBase.serial, true, 'undo advances the serial and never rewinds it');
    assert.throws(() => project.redo(undoBase), /stale_revision/, 'the pre-undo credential cannot drive redo');
});

test('a live candidate never leaks into committed saves, snapshots or exports and dies on rollback', () => {
    const project = placed();
    const savedBefore = Buffer.from(project.save());
    const committedText = project.committed().text;
    const formalSnapshot = project.snapshot();
    project.beginTransaction();
    project.edit([{ kind: 'add-material', name: 'draft-only', color: '#123456' }]);
    assert.ok(project.current().text.includes('draft-only'), 'the live view shows the draft candidate');
    assert.equal(project.committed().text, committedText, 'the committed document ignores the draft');
    assert.ok(savedBefore.equals(Buffer.from(project.save())), 'save writes only committed state');
    assert.equal(formalSnapshot.text, committedText, 'a formal snapshot pins committed state');
    const exported = project.committed().exportGlb({ generator: 'draft-isolation' });
    assert.equal(exported.subarray(0, 4).toString('ascii'), 'glTF');
    const candidateShift = project.snapshotCandidate();
    assert.ok(candidateShift.text.includes('draft-only'));
    assert.equal(candidateShift.read().text, candidateShift.text);
    assert.throws(() => project.undo(), /live transaction/, 'undo is refused while a candidate is live');
    project.rollbackTransaction();
    assert.throws(() => candidateShift.read(), /closed/, 'a rolled-back candidate snapshot cannot be read');
    assert.throws(() => project.snapshotCandidate(), /no live transaction/);
    assert.ok(savedBefore.equals(Buffer.from(project.save())), 'rollback leaves committed bytes untouched');
    assert.ok(!project.current().text.includes('draft-only'));

    // The rollback publishes no history; committing a candidate adds exactly one undo step.
    project.beginTransaction();
    project.edit([{ kind: 'add-material', name: 'kept', color: '#abcdef' }]);
    project.commitTransaction();
    assert.ok(project.save().length > 0);
    assert.ok(new TextDecoder().decode(project.save()).includes('kept'));
    assert.equal(project.revision, 3, 'the candidate kept its one revision');
    const back = project.undo();
    assert.equal(back.revision, 4);
    assert.ok(!project.current().text.includes('kept'), 'one undo removes the whole committed candidate');
});

test('closing a project invalidates snapshots and stale credentials, and a reopen is a new session', () => {
    const project = placed();
    const pinned = project.snapshot();
    const credential = project.credential;
    const text = project.committed().text;
    project.close();
    assert.throws(() => pinned.read(), /closed/, 'closing the project refuses later snapshot reads');
    const reopened = Project.open(text);
    assert.notEqual(reopened.identity, project.identity);
    assert.throws(
        () => reopened.edit([{ kind: 'add-material', name: 'x', color: '#ffffff' }], { base: credential }),
        /stale_session/,
        'a credential from the closed session never revives in the reopened one',
    );
    assert.equal(reopened.revision, 2);
});

test('a failed last command rolls the batch back whole with zero writes and ambiguous revisions', () => {
    const project = hingeProject();
    const before = project.current().text;
    const revision = project.revision;
    const credential = project.credential;
    assert.throws(
        () => project.edit([
            { kind: 'add-material', name: 'never-kept', color: '#eeeeee' },
            { kind: 'extrude', definition: 1, point: [0, 900, 0], distance: 5 },
        ]),
        /invalid_input/,
    );
    assert.equal(project.revision, revision, 'the failed batch publishes nothing');
    assert.equal(project.current().text, before, 'the earlier command of the batch is rolled back');
    assert.equal(project.credential.serial, credential.serial, 'a refused batch changes no project state');
    const after = project.edit([{ kind: 'add-material', name: 'after', color: '#ffffff' }], { base: credential });
    assert.equal(after.revision, revision + 1, 'the unchanged credential still names the state after a refused batch');
});

test('object material overrides report styling, clear back to inheritance and survive undo', () => {
    const project = placed();
    const styled = project.edit([
        { kind: 'set-object-material-style', object: 0, slot: 0, style: { class: 'metal', rimStrength: 0.9 } },
    ]);
    assert.equal(styled.changed.styling?.objectStyles.length, 1, 'a styling-only edit still reports its change');
    assert.deepEqual(styled.changed.styling?.objectStyles[0], { object: 0, slot: 0 });
    assert.ok(styled.changed.objects.some((entry) => entry.id === 0 && entry.reasons.includes('material-override')));
    const stored = JSON.parse(project.current().text).styling;
    assert.deepEqual(Object.keys(stored.objectMaterials['0']['0']).sort(), ['class', 'rimStrength'], 'the override is stored sparsely, not as a frozen full style');
    assert.equal(stored.objectMaterials['0']['0'].class, 'metal');
    assert.ok(Math.abs(stored.objectMaterials['0']['0'].rimStrength - 0.9) < 1e-6);
    const cleared = project.edit([{ kind: 'clear-object-material-style', object: 0, slot: 0 }]);
    assert.equal(cleared.changed.styling?.objectStyles.length, 1, 'clearing an override is a styling change');
    assert.equal(JSON.parse(project.current().text).styling, undefined, 'an empty styling extension is omitted');
    const undone = project.undo();
    assert.equal(undone.changed.styling?.objectStyles.length, 1);
    const restored = JSON.parse(project.current().text).styling.objectMaterials;
    assert.deepEqual(Object.keys(restored['0']['0']).sort(), ['class', 'rimStrength']);
    assert.equal(restored['0']['0'].class, 'metal');
    assert.ok(Math.abs(restored['0']['0'].rimStrength - 0.9) < 1e-6);
});


