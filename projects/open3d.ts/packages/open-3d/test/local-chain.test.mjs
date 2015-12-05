/**
 * P3 attachment-local bone chains: namespaced joints, detach cleanup, sleeping
 * action tracks and version-scoped restore through the native binding.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { LocalChainSession, Project, WorkbenchSession, createLocalChainState, resolveLocalChains } from '../dist/index.js';

const mainJoints = [
    { name: 'root', head: [0, 0, 0], tail: [0, 100, 0], up: [0, 0, 1] },
    { name: 'spine', parent: 'root', head: [0, 100, 0], tail: [0, 200, 0], up: [0, 0, 1] },
    { name: 'head', parent: 'spine', head: [0, 200, 0], tail: [0, 260, 0], up: [0, 0, 1] },
];

const joint = (name, parent, x) => ({ name, ...(parent ? { parent } : {}), head: [x, 200, 0], tail: [x + 40, 210, 0], up: [0, 0, 1] });
const wing = (owner, version) => ({
    owner,
    capability: 'back.wing',
    version,
    parentJoint: 'spine',
    joints: [joint('upper', null, 0), joint('fore', 'upper', 40), joint('tip', 'fore', 80)],
});
const track = (owner, version) => ({
    owner,
    capability: 'back.wing',
    version,
    joint: 'fore',
    keys: [
        { frame: 0, degrees: 0 },
        { frame: 12, degrees: 24.5 },
    ],
});

test('local chains isolate left and right namespaces and keep main indices fixed', () => {
    const session = new LocalChainSession(mainJoints);
    const left = wing('wing.L', 1);
    left.joints[0] = { ...left.joints[0], head: [-20, 200, 0] };
    session.attach(left);
    session.attach(wing('wing.R', 1));
    session.upsertTrack(track('wing.L', 1));
    session.upsertTrack(track('wing.R', 1));

    const resolved = session.resolve();
    assert.equal(resolved.mainCount, 3);
    assert.deepEqual(resolved.joints.slice(0, 3).map((entry) => entry.name), ['root', 'spine', 'head']);
    assert.deepEqual(resolved.joints.slice(0, 3).map((entry) => entry.index), [0, 1, 2]);
    const upperLeft = resolved.joints.find((entry) => entry.name === 'wing.L/upper');
    const upperRight = resolved.joints.find((entry) => entry.name === 'wing.R/upper');
    assert.equal(upperLeft.parent, 'spine');
    assert.equal(upperRight.parent, 'spine');
    assert.notDeepEqual(upperLeft.head, upperRight.head, 'each instance keeps its own local coordinates');
    assert.deepEqual(resolved.activeTracks, ['wing.L/fore', 'wing.R/fore']);
});

test('detach cleans derived joints and reattach restores the stored action by version', () => {
    const session = new LocalChainSession(mainJoints);
    session.attach(wing('wing', 1));
    session.upsertTrack(track('wing', 1));
    assert.equal(session.resolve().joints.length, 6);

    const detached = session.detach('wing');
    assert.equal(detached.changed, true);
    assert.deepEqual(detached.removedJoints, ['wing/upper', 'wing/fore', 'wing/tip']);
    assert.deepEqual(detached.dormantTracks, ['wing/fore']);
    const cleaned = session.resolve();
    assert.deepEqual(cleaned.joints.map((entry) => entry.name), ['root', 'spine', 'head']);
    assert.equal(session.snapshot.tracks.length, 1, 'the authored action stays stored while sleeping');
    assert.equal(session.snapshot.tracks[0].keys[1].degrees, 24.5);

    const mismatched = session.attach(wing('wing', 2));
    assert.deepEqual(mismatched.activeTracks, []);
    assert.deepEqual(mismatched.dormantTracks, ['wing/fore'], 'a different version does not take over the same-named track');
    assert.equal(session.resolve().joints.length, 6);

    const restored = session.attach(wing('wing', 1));
    assert.deepEqual(restored.activeTracks, ['wing/fore']);
    assert.deepEqual(restored.dormantTracks, []);
    assert.equal(session.resolve().joints.find((entry) => entry.name === 'wing/fore').parent, 'wing/upper');
});

test('the workbench protocol resolves and applies local chain state without project edits', () => {
    const project = Project.create();
    const session = new WorkbenchSession(project, { sessionId: 'local-chain-wb' });
    let id = 0;
    const ask = (request) => session.handle({ id: ++id, sessionId: 'local-chain-wb', ...request });
    const initial = createLocalChainState(mainJoints);
    const resolved = ask({ type: 'localChain.resolve', state: initial });
    assert.equal(resolved.ok, true, resolved.error?.message);
    assert.equal(resolved.data.resolved.mainCount, 3);
    assert.equal(project.revision, 0);

    const attached = ask({ type: 'localChain.apply', baseRevision: project.revision, state: initial, operation: { kind: 'attach', chain: wing('wing', 1) } });
    assert.equal(attached.ok, true, attached.error?.message);
    assert.equal(attached.data.result.changed, true);
    assert.equal(attached.data.result.state.attached.length, 1);
    const withTrack = ask({
        type: 'localChain.apply',
        state: attached.data.result.state,
        operation: { kind: 'upsert-track', track: track('wing', 1) },
    });
    assert.deepEqual(withTrack.data.result.activeTracks, ['wing/fore']);
    const detached = ask({ type: 'localChain.apply', state: withTrack.data.result.state, operation: { kind: 'detach', owner: 'wing' } });
    assert.deepEqual(detached.data.result.removedJoints, ['wing/upper', 'wing/fore', 'wing/tip']);
    assert.deepEqual(detached.data.result.dormantTracks, ['wing/fore']);
    assert.equal(project.revision, 0, 'local chain rules never edit the project');

    project.edit([{ kind: 'add-material', name: 'chain-guard', color: '#ffffff' }]);
    const moved = ask({ type: 'localChain.apply', baseRevision: 0, state: initial, operation: { kind: 'detach', owner: 'wing' } });
    assert.equal(moved.ok, false);
    assert.equal(moved.error.code, 'stale_revision');
});

test('invalid chains and duplicate frames are refused without changing the state', () => {
    const state = createLocalChainState(mainJoints);
    assert.throws(
        () => resolveLocalChains({ ...state, attached: [{ ...wing('bad', 1), parentJoint: 'tail' }] }),
        /tail/,
    );
    assert.throws(
        () => resolveLocalChains({ ...state, mainJoints: [...mainJoints, { ...mainJoints[0] }] }),
        /twice/,
    );
    const session = new LocalChainSession(mainJoints);
    session.attach(wing('wing', 1));
    const before = session.snapshot;
    assert.throws(
        () =>
            session.upsertTrack({
                ...track('wing', 1),
                keys: [
                    { frame: 12, degrees: 0 },
                    { frame: 12, degrees: 10 },
                ],
            }),
        /ascend/,
    );
    assert.deepEqual(session.snapshot, before);
});
