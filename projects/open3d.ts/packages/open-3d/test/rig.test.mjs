import assert from 'node:assert/strict';
import test from 'node:test';

import { deformSkin, poseSkeleton, solveTwoBone } from '../dist/index.js';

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
