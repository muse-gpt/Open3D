import assert from 'node:assert/strict';
import test from 'node:test';

import { deformSkin, poseSkeleton, sampleClip, solveTwoBone } from '../dist/index.js';

const lid = { name: 'lid', head: [0, 0, 0], tail: [0, 0, 200], up: [0, 1, 0] };

test('a hinge swings the tail up and leaves the rest pose alone', () => {
    const rest = poseSkeleton({ joints: [lid] });
    assert.deepEqual(rest.joints[0].tail.map((value) => Math.round(value)), [0, 0, 200]);
    assert.equal(rest.joints[0].length, 200);
    const swung = poseSkeleton({ joints: [lid], rotations: [{ joint: 'lid', axis: [1, 0, 0], degrees: 90 }] });
    const tail = swung.joints[0].tail;
    assert.ok(Math.abs(tail[1] - 200) < 1e-3, `the tail swings up: ${tail}`);
    assert.ok(Math.abs(tail[2]) < 1e-3, `the tail leaves the axis plane: ${tail}`);
    assert.deepEqual(swung.joints[0].head, [0, 0, 0], 'a pose never moves the head');
});

test('an unreachable two-bone target reports the shortfall', () => {
    const solution = solveTwoBone({ head: [0, 0, 0], joint: [300, 0, 0], end: [300, 250, 0], target: [650, 0, 0], pole: [0, 60, 0] });
    assert.equal(solution.reached, false);
    assert.ok(Math.abs(solution.residual - 100) < 1e-3, `300 + 250 cannot reach 650: ${solution.residual}`);
    assert.ok(Math.abs(solution.effector[0] - 550) < 1e-3, `the effector stops at the reach: ${solution.effector}`);
});

test('a posed child carries its vertices and a bad weight sum is refused', () => {
    const skeleton = {
        joints: [
            { name: 'root', head: [0, 0, 0], tail: [0, 40, 0], up: [0, 0, 1] },
            { name: 'child', parent: 'root', head: [0, 40, 0], tail: [0, 140, 0], up: [0, 0, 1] },
        ],
        rotations: [{ joint: 'root', axis: [0, 0, 1], degrees: 90 }],
    };
    const deformed = deformSkin({
        ...skeleton,
        positions: [[0, 120, 0]],
        influences: [[{ joint: 'child', weight: 1 }]],
    });
    assert.ok(Math.abs(deformed.positions[0][0] + 120) < 1e-2, `the child follows its parent: ${deformed.positions[0]}`);
    assert.ok(Math.abs(deformed.positions[0][1]) < 1e-2, `${deformed.positions[0]}`);
    assert.throws(
        () => deformSkin({ ...skeleton, positions: [[0, 120, 0]], influences: [[{ joint: 'child', weight: 0.5 }]] }),
        /sum to/,
        'half a vertex is not a deformation',
    );
});

test('a hinge limit clamps the pose and reports the joint it limited', () => {
    const joint = { name: 'lid', head: [0, 0, 0], tail: [0, 0, 200], up: [0, 1, 0], hinge: { axis: [1, 0, 0], low: -30, high: 30 } };
    const rotations = [{ joint: 'lid', axis: [1, 0, 0], degrees: 90 }];
    const limited = poseSkeleton({ joints: [joint], rotations });
    assert.deepEqual(limited.clamped, ['lid'], 'the hinge limited the lid');
    assert.ok(Math.abs(limited.joints[0].tail[1] - 100) < 1e-2, `thirty degrees up: ${limited.joints[0].tail}`);
    const raw = poseSkeleton({ joints: [joint], rotations }, { clamp: false });
    assert.deepEqual(raw.clamped, [], 'switching the clamp off reports no limit');
    assert.ok(Math.abs(raw.joints[0].tail[1] - 200) < 1e-2, `the raw turn stands: ${raw.joints[0].tail}`);
});

test('a rotation of an unknown joint is refused instead of ignored', () => {
    assert.throws(
        () => poseSkeleton({ joints: [lid], rotations: [{ joint: 'wing', axis: [1, 0, 0], degrees: 10 }] }),
        /unknown joint/,
    );
});

const wave = {
    name: 'wave',
    length: 12,
    tracks: [{ joint: 'lid', keys: [{ at: 0, axis: [1, 0, 0], degrees: 0 }, { at: 6, axis: [1, 0, 0], degrees: 90 }] }],
};

test('a clip samples the turn between its keys and hands it back as a pose', () => {
    const half = sampleClip({ joints: [lid], clip: wave, frame: 3 });
    assert.equal(half.frame, 3);
    assert.equal(half.length, 12);
    assert.equal(half.rotations.length, 1, 'only the keyed joint turns');
    assert.equal(half.rotations[0].joint, 'lid');
    assert.ok(Math.abs(half.rotations[0].degrees - 45) < 1e-3, `half the span is half the angle: ${half.rotations[0].degrees}`);
    // The answer is the same shape a pose takes, so it goes straight back in.
    const posed = poseSkeleton({ joints: [lid], rotations: half.rotations });
    assert.ok(Math.abs(posed.joints[0].tail[1] - 141.42) < 1e-2, `forty-five degrees lifts the tail: ${posed.joints[0].tail}`);
    assert.deepEqual(poseSkeleton({ joints: [lid], rotations: sampleClip({ joints: [lid], clip: wave, frame: 0 }).rotations }).joints[0].tail.map(Math.round), [0, 0, 200],
        'the first key is the rest pose');
});

test('a loop mode decides what happens after one pass', () => {
    const repeating = sampleClip({ joints: [lid], clip: { ...wave, loopMode: 'repeat' }, frame: 9 });
    assert.equal(repeating.loopMode, 'repeat');
    assert.ok(Math.abs(repeating.rotations[0].degrees - 45) < 1e-3, `the last key walks back to the first: ${repeating.rotations[0].degrees}`);
    const seam = sampleClip({ joints: [lid], clip: { ...wave, loopMode: 'repeat' }, frame: 12 });
    assert.deepEqual(seam.rotations, [], 'the last frame is the first pose again');
    const beyond = sampleClip({ joints: [lid], clip: wave, frame: 40 });
    assert.equal(beyond.loopMode, 'once');
    assert.ok(Math.abs(beyond.rotations[0].degrees - 90) < 1e-3, `a single pass holds its last key: ${beyond.rotations[0].degrees}`);
    // Ping-pong folds frame fifteen onto nine, so the arm is still up instead of
    // snapping back to the first pose.
    const mirrored = sampleClip({ joints: [lid], clip: { ...wave, loopMode: 'ping-pong' }, frame: 15 });
    assert.equal(mirrored.loopMode, 'ping-pong');
    assert.ok(Math.abs(mirrored.rotations[0].degrees - 90) < 1e-3, `a retrace keeps the last key: ${mirrored.rotations[0].degrees}`);
    const retraced = sampleClip({ joints: [lid], clip: { ...wave, loopMode: 'ping-pong' }, frame: 21 });
    assert.ok(Math.abs(retraced.rotations[0].degrees - 45) < 1e-3, `frame twenty-one retraces frame three: ${retraced.rotations[0].degrees}`);
});

test('a key carries its own ease and a bad curve is refused', () => {
    // The same span, timed twice: out-cubic is nearly there by half a frame.
    const eased = { ...wave, tracks: [{ joint: 'lid', keys: [{ at: 0, axis: [1, 0, 0], degrees: 0 }, { at: 6, axis: [1, 0, 0], degrees: 90, ease: 'out-cubic' }] }] };
    const fast = sampleClip({ joints: [lid], clip: eased, frame: 3 });
    assert.ok(Math.abs(fast.rotations[0].degrees - 78.75) < 1e-2, `out-cubic covers 87.5 percent by half a frame: ${fast.rotations[0].degrees}`);
    const linear = sampleClip({ joints: [lid], clip: wave, frame: 3 });
    assert.ok(Math.abs(linear.rotations[0].degrees - 45) < 1e-3, 'the linear key keeps half the angle');
    const curved = { ...wave, tracks: [{ joint: 'lid', keys: [{ at: 0, axis: [1, 0, 0], degrees: 0 }, { at: 6, axis: [1, 0, 0], degrees: 90, curve: { x1: 0.6, y1: 0.05, x2: 0.9, y2: 0.4 } }] }] };
    const slow = sampleClip({ joints: [lid], clip: curved, frame: 3 });
    assert.ok(slow.rotations[0].degrees < 40, `a slow-then-fast curve lands behind: ${slow.rotations[0].degrees}`);
    const broken = { ...wave, tracks: [{ joint: 'lid', keys: [{ at: 0, axis: [1, 0, 0], degrees: 0 }, { at: 6, axis: [1, 0, 0], degrees: 90, curve: { x1: 1.2, y1: 0, x2: 0.5, y2: 1 } }] }] };
    assert.throws(() => sampleClip({ joints: [lid], clip: broken, frame: 3 }), /curve/, 'a curve outside 0..=1 is refused');
});

test('a clip is refused when it cannot be evaluated', () => {
    assert.throws(
        () => sampleClip({ joints: [lid], clip: wave, frame: 3, rotations: [] }),
        /unknown field/,
        'a static rotation is refused instead of quietly ignored',
    );
    assert.throws(() => sampleClip({ joints: [lid], clip: { ...wave, tracks: [{ joint: 'wing', keys: [] }] }, frame: 0 }), /unknown joint/);
    // A frame that is not a number never reaches the core: JSON has no NaN and
    // the wire refuses the null it becomes instead of sampling frame zero.
    assert.throws(() => sampleClip({ joints: [lid], clip: wave, frame: Number.NaN }), /request: invalid type/);
    assert.throws(
        () => sampleClip({ joints: [lid], clip: { ...wave, tracks: [{ joint: 'lid', keys: [{ at: 13, axis: [1, 0, 0], degrees: 10 }] }] }, frame: 0 }),
        /outside/,
        'a key past the clip is refused',
    );
});
