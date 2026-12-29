import assert from 'node:assert/strict';
import test from 'node:test';

import { skinGarmentMesh } from '../dist/index.js';

const identity = [
    [1, 0, 0],
    [0, 1, 0],
    [0, 0, 1],
];
// +90 degrees about +Z: x maps to +y, y maps to -x.
const rotateZ90 = [
    [0, -1, 0],
    [1, 0, 0],
    [0, 0, 1],
];

const fitted = {
    pattern: 'coat',
    patternRevision: 'r1',
    topology: 'synthetic',
    bodyRevision: 'b1',
    vertices: [
        [150, 0, 0],
        [100, 10, 0],
        [100, 20, 0],
    ],
    triangles: [[0, 1, 2]],
};

const bones = [
    { name: 'upper', bindOrigin: [0, 0, 0], bindAxes: identity, poseOrigin: [0, 0, 0], poseAxes: identity },
    { name: 'lower', bindOrigin: [100, 0, 0], bindAxes: identity, poseOrigin: [100, 0, 0], poseAxes: rotateZ90 },
];

function close(actual, expected, label) {
    assert.ok(Math.abs(actual - expected) < 1e-3, `${label}: expected ${expected}, got ${actual}`);
}

test('garment reaches an independent blend the body skin weights would not produce', () => {
    const skinned = skinGarmentMesh(fitted, {
        bones,
        weights: [
            [
                { bone: 'upper', weight: 0.4 },
                { bone: 'lower', weight: 0.6 },
            ],
            [{ bone: 'lower', weight: 1 }],
            [{ bone: 'lower', weight: 1 }],
        ],
    });
    // Upper keeps [150,0,0]; lower rotates [50,0,0] to [100,50,0]; 40/60 blend gives [120,30,0].
    close(skinned.vertices[0][0], 120, 'blend x');
    close(skinned.vertices[0][1], 30, 'blend y');
    close(skinned.vertices[0][2], 0, 'blend z');
    // Pure lower weight on [100,10,0] rotates the local offset [0,10,0] to [-10,0,0].
    close(skinned.vertices[1][0], 90, 'lower-only x');
    close(skinned.vertices[1][1], 0, 'lower-only y');
    close(skinned.vertices[2][0], 80, 'second lower-only x');
    close(skinned.vertices[2][1], 0, 'second lower-only y');
    assert.deepEqual(skinned.weightSums, [1, 1, 1]);
    assert.equal(skinned.pattern, 'coat');
    assert.equal(skinned.patternRevision, 'r1');
    assert.equal(skinned.bodyRevision, 'b1');
});

test('invalid garment weights and bone frames are refused', () => {
    assert.throws(
        () => skinGarmentMesh(fitted, { bones, weights: [[{ bone: 'lower', weight: 0.5 }], [{ bone: 'lower', weight: 1 }], [{ bone: 'lower', weight: 1 }]] }),
        /weights must sum to one/,
    );
    assert.throws(
        () => skinGarmentMesh(fitted, { bones, weights: [[{ bone: 'ghost', weight: 1 }], [{ bone: 'lower', weight: 1 }], [{ bone: 'lower', weight: 1 }]] }),
        /missing bone/,
    );
    assert.throws(
        () => skinGarmentMesh(fitted, { bones, weights: [[{ bone: 'lower', weight: 1 }]] }),
        /weight lists/,
    );
    const skew = [{ ...bones[0], poseAxes: [[1, 0, 0], [0, 2, 0], [0, 0, 1]] }, bones[1]];
    assert.throws(
        () => skinGarmentMesh(fitted, { bones: skew, weights: [[{ bone: 'lower', weight: 1 }], [{ bone: 'lower', weight: 1 }], [{ bone: 'lower', weight: 1 }]] }),
        /not orthonormal/,
    );
    const leftHanded = [{ ...bones[0], bindAxes: [[1, 0, 0], [0, -1, 0], [0, 0, 1]] }, bones[1]];
    assert.throws(
        () => skinGarmentMesh(fitted, { bones: leftHanded, weights: [[{ bone: 'lower', weight: 1 }], [{ bone: 'lower', weight: 1 }], [{ bone: 'lower', weight: 1 }]] }),
        /right-handed/,
    );
    assert.throws(
        () =>
            skinGarmentMesh(fitted, {
                bones,
                weights: [
                    [
                        { bone: 'lower', weight: 0.5 },
                        { bone: 'lower', weight: 0.5 },
                    ],
                    [{ bone: 'lower', weight: 1 }],
                    [{ bone: 'lower', weight: 1 }],
                ],
            }),
        /more than once/,
    );
});