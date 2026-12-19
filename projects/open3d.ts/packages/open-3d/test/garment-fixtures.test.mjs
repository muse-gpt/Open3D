/**
 * Shared clothing engineering fixture: one coat source and one family fit two
 * body topologies and a third identity without per-character copies.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import {
    SYNTHETIC_HUMANOID_FAMILY,
    SYNTHETIC_SHORT_COAT_PATTERN,
    fitGarment,
    syntheticBodyMap,
} from '../dist/index.js';

test('one frozen coat pattern fits both synthetic topologies and a third identity', () => {
    const bodyA = syntheticBodyMap({ topology: 'a' });
    const bodyB = syntheticBodyMap({ topology: 'b' });
    assert.notEqual(bodyA.vertexCount, bodyB.vertexCount, 'the two topologies stay distinct');
    assert.notEqual(bodyA.regions.find((entry) => entry.name === 'cuff.L').anchor.join(','), bodyB.regions.find((entry) => entry.name === 'cuff.L').anchor.join(','));

    const fitA = fitGarment({ family: SYNTHETIC_HUMANOID_FAMILY, body: bodyA, pattern: SYNTHETIC_SHORT_COAT_PATTERN });
    const fitB = fitGarment({ family: SYNTHETIC_HUMANOID_FAMILY, body: bodyB, pattern: SYNTHETIC_SHORT_COAT_PATTERN });
    assert.equal(fitA.pattern, SYNTHETIC_SHORT_COAT_PATTERN.id);
    assert.equal(fitB.pattern, SYNTHETIC_SHORT_COAT_PATTERN.id);
    assert.equal(fitA.topology, 'fixtures/body-a');
    assert.equal(fitB.topology, 'fixtures/body-b');
    assert.deepEqual(fitA.anchors.find((entry) => entry.name === 'cuff.L').point, [170, 60, 0]);
    assert.deepEqual(fitB.anchors.find((entry) => entry.name === 'cuff.L').point, [165, 62, -2]);

    // A third identity reusing topology B derives the same result from the same source.
    const third = fitGarment({ family: SYNTHETIC_HUMANOID_FAMILY, body: syntheticBodyMap({ topology: 'b' }), pattern: SYNTHETIC_SHORT_COAT_PATTERN });
    assert.deepEqual(third, fitB);
    assert.equal(Object.isFrozen(SYNTHETIC_SHORT_COAT_PATTERN), true, 'the shared garment source stays immutable');
    assert.throws(() => {
        SYNTHETIC_SHORT_COAT_PATTERN.revision = '2';
    }, TypeError);

    // Shoulder width edits on body A refit only body A, with the same formula in both orders.
    const wider = fitGarment({ family: SYNTHETIC_HUMANOID_FAMILY, body: syntheticBodyMap({ topology: 'a', shoulderWidth: 360 }), pattern: SYNTHETIC_SHORT_COAT_PATTERN });
    assert.ok(Math.abs(wider.anchors.find((entry) => entry.name === 'strap.L').point[0] - 60) < 1e-3);
    assert.throws(
        () => fitGarment({ family: SYNTHETIC_HUMANOID_FAMILY, body: syntheticBodyMap({ topology: 'a', shoulderWidth: 380, chestWidth: 170 }), pattern: SYNTHETIC_SHORT_COAT_PATTERN }),
        /forbidden|shoulderWidth/,
    );
});
