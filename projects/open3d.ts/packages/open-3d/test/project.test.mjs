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
    assert.deepEqual(first.changed.definitions, [0]);
    assert.deepEqual(first.changed.objects, []);
    const second = project.edit([{ kind: 'place', name: 'crate-a', definition: 0 }]);
    assert.equal(second.revision, 2);
    assert.deepEqual(second.changed.objects, [0], 'only the new placement is listed');
    assert.deepEqual(second.changed.definitions, [], 'an unchanged definition is not listed');
});

test('undo restores the previous body under a newer revision', () => {
    const project = placed();
    assert.equal(project.revision, 2);
    assert.equal(project.canUndo, true);
    const revision = project.undo();
    assert.equal(revision, 3, 'undo produces a new revision instead of reusing revision 1');
    assert.equal(project.revision, 3);
    assert.equal(project.current().summary().counts.objects, 0, 'the placement is gone');
    assert.equal(project.current().summary().counts.definitions, 1, 'the crate remains');
    assert.equal(project.canRedo, true);
    const redone = project.redo();
    assert.equal(redone, 4);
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
    project.undo(2);
    assert.equal(project.revision, 3);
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
