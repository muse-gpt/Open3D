import assert from 'node:assert/strict';
import test from 'node:test';

import { deformSkin, deformSkinWithCorrectives } from '../dist/index.js';

const joints = [{ name: 'forearm', head: [0, 0, 0], tail: [0, 300, 0], up: [0, 0, 1] }];
const influences = [[{ joint: 'forearm', weight: 1 }]];
const foldCurve = [
    { degrees: 0, weight: 0 },
    { degrees: 75, weight: 1 },
    { degrees: 180, weight: 1 },
];
const bulgeCurve = [
    { degrees: 0, weight: 0 },
    { degrees: 75, weight: 0 },
    { degrees: 105, weight: 0.5625 },
    { degrees: 135, weight: 1 },
];

function turn(degrees) {
    return [{ joint: 'forearm', axis: [0, 0, 1], degrees }];
}

function close(actual, expected, label) {
    assert.ok(Math.abs(actual - expected) < 1e-3, `${label}: expected ${expected}, got ${actual}`);
}

test('forearm corrective curves reproduce 0/75/105/135 degrees and two weights', () => {
    const expected = [
        [0, [0, 0]],
        [75, [1, 0]],
        [105, [1, 0.5625]],
        [135, [1, 1]],
    ];
    for (const [degrees, weights] of expected) {
        const result = deformSkinWithCorrectives({
            joints,
            rotations: turn(degrees),
            positions: [[0, 200, 0]],
            influences,
            correctives: [
                { name: 'fold', joint: 'forearm', axis: [0, 0, 1], space: 'bind', curve: foldCurve, deltas: [[0, 0, 0]] },
                { name: 'bulge', joint: 'forearm', axis: [0, 0, 1], space: 'bind', curve: bulgeCurve, deltas: [[0, 0, 0]] },
            ],
        });
        assert.deepEqual(result.correctives.map((item) => item.name), ['fold', 'bulge']);
        close(result.correctives[0].weight, weights[0], `fold at ${degrees}`);
        close(result.correctives[1].weight, weights[1], `bulge at ${degrees}`);
    }
});

test('bind-space corrective is skinned once and pose-space corrective is added after skinning', () => {
    const delta = [10, 0, 0];
    const baseInput = {
        joints,
        rotations: turn(90),
        positions: [[0, 100, 0]],
        influences,
    };
    const base = deformSkin(baseInput).positions[0];
    close(base[0], -100, 'base x');
    close(base[1], 0, 'base y');

    const bind = deformSkinWithCorrectives({
        ...baseInput,
        correctives: [{ name: 'fold', joint: 'forearm', axis: [0, 0, 1], space: 'bind', curve: foldCurve, deltas: [delta] }],
    });
    close(bind.correctives[0].weight, 1, 'bind weight');
    close(bind.positions[0][0], -100, 'bind x keeps the skinned base');
    close(bind.positions[0][1], 10, 'bind delta rotates with the forearm once');
    const manual = deformSkin({ ...baseInput, positions: [[10, 100, 0]] }).positions[0];
    close(bind.positions[0][0], manual[0], 'bind equals one manual pre-skin pass x');
    close(bind.positions[0][1], manual[1], 'bind equals one manual pre-skin pass y');

    const pose = deformSkinWithCorrectives({
        ...baseInput,
        correctives: [{ name: 'fold', joint: 'forearm', axis: [0, 0, 1], space: 'pose', curve: foldCurve, deltas: [delta] }],
    });
    close(pose.correctives[0].weight, 1, 'pose weight');
    close(pose.positions[0][0], -90, 'pose delta stays in skeleton space');
    close(pose.positions[0][1], 0, 'pose delta is not skinned');

    assert.notEqual(Number(bind.positions[0][0].toFixed(2)), Number(pose.positions[0][0].toFixed(2)));
    close(Math.hypot(bind.positions[0][0] - base[0], bind.positions[0][1] - base[1]), 10, 'bind applied once');
    close(Math.hypot(pose.positions[0][0] - base[0], pose.positions[0][1] - base[1]), 10, 'pose applied once');
});

test('a corrective declared twice or in an unknown space is refused', () => {
    const request = {
        joints,
        rotations: turn(105),
        positions: [[0, 100, 0]],
        influences,
    };
    const corrective = {
        name: 'fold',
        joint: 'forearm',
        axis: [0, 0, 1],
        space: 'bind',
        curve: foldCurve,
        deltas: [[0, 0, 0]],
    };
    assert.throws(
        () => deformSkinWithCorrectives({ ...request, correctives: [corrective, { ...corrective, space: 'pose' }] }),
        /declared more than once/,
    );
    assert.throws(
        () => deformSkinWithCorrectives({ ...request, correctives: [{ ...corrective, space: 'both' }] }),
        /unknown space/,
    );
});