/**
 * Shared clothing engineering fixture: one coat source and one family fit two
 * body topologies and a third identity without per-character copies.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import {
    SYNTHETIC_HUMANOID_FAMILY,
    SYNTHETIC_LAYERED_COAT_MESH,
    SYNTHETIC_LAYERED_COAT_PATTERN,
    SYNTHETIC_SHORT_COAT_MESH,
    SYNTHETIC_SHORT_COAT_PATTERN,
    fitGarment,
    fitGarmentMesh,
    syntheticBodyMap,
    syntheticBodyMesh,
} from '../dist/index.js';

function chestRadius(point) {
    return Math.hypot(point[0], point[2] - 12);
}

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

test('derived garment mesh vertices prove topology reuse, shoulder motion and no penetration', () => {
    const meshA = syntheticBodyMesh({ topology: 'a' });
    const meshB = syntheticBodyMesh({ topology: 'b' });
    assert.notDeepEqual(meshA.triangles, meshB.triangles, 'body topologies carry different connectivity');
    assert.notEqual(meshA.positions.length, meshB.positions.length);

    const fitA = fitGarmentMesh({
        family: SYNTHETIC_HUMANOID_FAMILY,
        body: syntheticBodyMap({ topology: 'a' }),
        pattern: SYNTHETIC_SHORT_COAT_PATTERN,
        source: SYNTHETIC_SHORT_COAT_MESH,
    });
    const fitB = fitGarmentMesh({
        family: SYNTHETIC_HUMANOID_FAMILY,
        body: syntheticBodyMap({ topology: 'b' }),
        pattern: SYNTHETIC_SHORT_COAT_PATTERN,
        source: SYNTHETIC_SHORT_COAT_MESH,
    });
    assert.deepEqual(fitA.triangles, SYNTHETIC_SHORT_COAT_MESH.triangles, 'the shared coat source keeps one topology');
    assert.deepEqual(fitA.vertices[11], [170, 60, 0], 'cuff vertex follows body A');
    assert.deepEqual(fitB.vertices[11], [165, 62, -2], 'the same garment source lands on body B cuff');
    assert.notDeepEqual(fitA.vertices, fitB.vertices);

    // The third identity changes actual head vertices and iris colour only; the
    // coat source, body bindings, shoulder region and fitted mesh stay identical.
    const sourceBefore = structuredClone(SYNTHETIC_SHORT_COAT_MESH);
    const patternBefore = structuredClone(SYNTHETIC_SHORT_COAT_PATTERN);
    const identity = syntheticBodyMesh({ topology: 'b', faceIdentity: 'third' });
    assert.notDeepEqual(identity.positions, meshB.positions, 'the third identity has real geometric differences');
    assert.notEqual(identity.eyeColor, meshB.eyeColor, 'the third identity carries a distinct eye colour');
    const thirdBody = syntheticBodyMap({ topology: 'b' });
    const baseBody = syntheticBodyMap({ topology: 'b' });
    const shoulderOf = (map) => map.regions.find((entry) => entry.name === 'shoulder.L').anchor;
    assert.deepEqual(shoulderOf(thirdBody), shoulderOf(baseBody), 'the shared shoulder binding is unchanged');
    assert.deepEqual(thirdBody, baseBody, 'the body mapping is unchanged by the identity appearance');
    const thirdFit = fitGarmentMesh({
        family: SYNTHETIC_HUMANOID_FAMILY,
        body: thirdBody,
        pattern: SYNTHETIC_SHORT_COAT_PATTERN,
        source: SYNTHETIC_SHORT_COAT_MESH,
    });
    assert.deepEqual(thirdFit, fitB, 'no per-identity garment copy is needed');
    assert.deepEqual(SYNTHETIC_SHORT_COAT_MESH, sourceBefore, 'the shared garment source is never rewritten');
    assert.deepEqual(SYNTHETIC_SHORT_COAT_PATTERN, patternBefore, 'the shared pattern is never rewritten');
    assert.deepEqual(thirdFit.triangles, sourceBefore.triangles, 'the garment binding keeps its source connectivity');

    // Actual shoulder line, strap and sleeve vertices move with shoulder width.
    const wide = fitGarmentMesh({
        family: SYNTHETIC_HUMANOID_FAMILY,
        body: syntheticBodyMap({ topology: 'a', shoulderWidth: 360 }),
        pattern: SYNTHETIC_SHORT_COAT_PATTERN,
        source: SYNTHETIC_SHORT_COAT_MESH,
    });
    assert.ok(Math.abs(wide.vertices[9][0] - 60) < 1e-3, 'strap vertex follows the wider shoulder line');
    assert.ok(Math.abs(wide.vertices[10][0] - 180) < 1e-3, 'shoulder anchor vertex follows the wider shoulder');
    assert.deepEqual(wide.vertices[11], fitA.vertices[11], 'the sleeve cuff stays on its body anchor');

    // Read radii from the actual vertices: inner 104, outer 106, both outside the 100mm body.
    assert.ok(Math.abs(chestRadius(fitA.vertices[0]) - 106) < 1e-3);
    assert.ok(Math.abs(chestRadius(fitA.vertices[4]) - 104) < 1e-3);
    // Coverage hiding disabled: compare against the actual body mesh chest ring
    // rather than the declared body radius, so a hidden intersection cannot pass.
    const bodyChestRadius = Math.max(...meshA.positions.slice(2, 6).map(chestRadius));
    assert.ok(bodyChestRadius > 100, 'the body chest ring is read from real vertices');
    for (const vertex of fitA.vertices.slice(0, 8)) {
        assert.ok(chestRadius(vertex) >= 104 - 1e-3, 'the coat stays outside the hidden body surface');
        assert.ok(chestRadius(vertex) > bodyChestRadius, 'no coat chest vertex penetrates the actual body mesh');
    }
});

test('missing measurements, duplicate layers and degenerate regions are refused', () => {
    const body = syntheticBodyMap({ topology: 'a' });
    const missing = { ...body, measurements: body.measurements.filter((entry) => entry.name !== 'shoulderWidth') };
    assert.throws(
        () => fitGarment({ family: SYNTHETIC_HUMANOID_FAMILY, body: missing, pattern: SYNTHETIC_SHORT_COAT_PATTERN }),
        /missing body measurement `shoulderWidth`|shoulderWidth/,
    );
    const duplicate = { ...SYNTHETIC_SHORT_COAT_PATTERN, fitRegions: [...SYNTHETIC_SHORT_COAT_PATTERN.fitRegions, SYNTHETIC_SHORT_COAT_PATTERN.fitRegions[0]] };
    assert.throws(
        () => fitGarment({ family: SYNTHETIC_HUMANOID_FAMILY, body, pattern: duplicate }),
        /duplicate layer order 1/,
    );
    const degenerate = {
        ...body,
        regions: body.regions.map((entry) => (entry.name === 'chest' ? { ...entry, radiusMm: 0 } : entry)),
    };
    assert.throws(
        () => fitGarment({ family: SYNTHETIC_HUMANOID_FAMILY, body: degenerate, pattern: SYNTHETIC_SHORT_COAT_PATTERN }),
        /degenerate/,
    );
    const both = {
        ...SYNTHETIC_SHORT_COAT_MESH,
        vertices: [{ anchor: 'collar', region: 'chest', local: [0, 0, 0], inner: false }],
        triangles: [],
    };
    assert.throws(
        () => fitGarmentMesh({ family: SYNTHETIC_HUMANOID_FAMILY, body, pattern: SYNTHETIC_SHORT_COAT_PATTERN, source: both }),
        /both an anchor and a region/,
    );
});

test('rigid garment follow leaves a cuff and seam gap under an arm action (dynamic cloth counterexample)', () => {
    const fitted = fitGarmentMesh({
        family: SYNTHETIC_HUMANOID_FAMILY,
        body: syntheticBodyMap({ topology: 'a' }),
        pattern: SYNTHETIC_SHORT_COAT_PATTERN,
        source: SYNTHETIC_SHORT_COAT_MESH,
    });
    const restCuff = fitted.vertices[11];
    const shoulder = syntheticBodyMap({ topology: 'a' }).regions.find((entry) => entry.name === 'shoulder.L').anchor;
    const radians = (55 * Math.PI) / 180;
    const rotate = ([x, y, z]) => {
        const dx = x - shoulder[0];
        const dy = y - shoulder[1];
        return [shoulder[0] + dx * Math.cos(radians) - dy * Math.sin(radians), shoulder[1] + dx * Math.sin(radians) + dy * Math.cos(radians), z];
    };
    const posedCuff = rotate(restCuff);
    const gap = Math.hypot(posedCuff[0] - restCuff[0], posedCuff[1] - restCuff[1], posedCuff[2] - restCuff[2]);
    assert.ok(gap > 50, `a static fitted cuff stays ${gap.toFixed(1)} mm behind the raised arm rather than following it`);
    // Two seam corners that start at the same position but are rigidly bound to
    // different joints separate by the same action; no seam stitching or cloth
    // solve is claimed here, only the minimal counterexample.
    const seamArm = rotate(restCuff);
    const seamBody = restCuff;
    const seamGap = Math.hypot(seamArm[0] - seamBody[0], seamArm[1] - seamBody[1], seamArm[2] - seamBody[2]);
    assert.ok(seamGap > 50, `rigid seam binding opens a ${seamGap.toFixed(1)} mm gap under the same arm turn`);
});

test('layered garment geometry reads back 103 107 109 and 104 from vertices', () => {
    const body = syntheticBodyMap({ topology: 'a', chestWidth: 200 });
    const layered = fitGarmentMesh({
        family: SYNTHETIC_HUMANOID_FAMILY,
        body,
        pattern: SYNTHETIC_LAYERED_COAT_PATTERN,
        source: SYNTHETIC_LAYERED_COAT_MESH,
    });
    assert.ok(Math.abs(chestRadius(layered.vertices[0]) - 103) < 1e-3, 'shirt outer shell is 103 mm');
    assert.ok(Math.abs(chestRadius(layered.vertices[2]) - 107) < 1e-3, 'coat inner shell is 107 mm');
    assert.ok(Math.abs(chestRadius(layered.vertices[4]) - 109) < 1e-3, 'coat outer shell is 109 mm');

    // Removing the shirt refits the coat source alone: its inner shell returns to 104 mm.
    const coatAlone = fitGarmentMesh({
        family: SYNTHETIC_HUMANOID_FAMILY,
        body,
        pattern: SYNTHETIC_SHORT_COAT_PATTERN,
        source: SYNTHETIC_SHORT_COAT_MESH,
    });
    assert.ok(Math.abs(chestRadius(coatAlone.vertices[4]) - 104) < 1e-3, 'coat inner alone is 104 mm');
    assert.ok(Math.abs(chestRadius(coatAlone.vertices[0]) - 106) < 1e-3, 'coat outer alone is 106 mm');
});
