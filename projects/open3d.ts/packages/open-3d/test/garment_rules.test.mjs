import assert from 'node:assert/strict';
import test from 'node:test';

import { detectGarmentPenetration, evaluateGarmentRules, fitGarment, intersectGarmentSurfaces } from '../dist/index.js';

const axes = { axesX: [1, 0, 0], axesY: [0, 1, 0], axesZ: [0, 0, 1] };
const family = {
    id: 'rules/family',
    interfaceVersion: 1,
    regions: ['chest', 'axilla', 'neck', 'hip'],
    measurementBounds: [],
    forbiddenMeasurements: [],
};

function body(revision = 'r1', chestX = 0) {
    return {
        topology: 'rules/body',
        revision,
        vertexCount: 1,
        regions: [
            { name: 'chest', anchor: [chestX, 0, 0], ...axes, radiusMm: 100 },
            { name: 'axilla', anchor: [100, 100, 0], ...axes, radiusMm: 10 },
            { name: 'neck', anchor: [0, 200, 0], ...axes, radiusMm: 12 },
            { name: 'hip', anchor: [0, 50, 0], ...axes, radiusMm: 15 },
        ],
        measurements: [],
    };
}

function pattern(revision = 'p1', overrides = {}) {
    return {
        id: 'rules/coat',
        revision,
        interfaceVersion: 1,
        anchors: [
            { name: 'chestPoint', region: 'chest', offsetMm: overrides.chestPoint ?? [0, 0, 120] },
            { name: 'sleeve', region: 'chest', offsetMm: overrides.sleeve ?? [100, 30, 0] },
            { name: 'collar', region: 'neck', offsetMm: overrides.collar ?? [0, 30, 0] },
            { name: 'waist', region: 'hip', offsetMm: overrides.waist ?? [0, 50, 0] },
        ],
        fitRegions: overrides.fitRegions ?? [
            { region: 'chest', easeMm: 4, thicknessMm: 2, order: 0 },
            { region: 'chest', easeMm: 3, thicknessMm: 1.5, order: 1 },
        ],
        occupies: [],
    };
}

const rules = {
    fasteners: [{ name: 'buckle', anchor: 'chestPoint', localMm: [10, 0, 5] }],
    constraints: [
        { region: 'chest', order: 0, minThicknessMm: 1.5, maxThicknessMm: 2.5, minEaseMm: 3, maxEaseMm: 5 },
        { region: 'chest', order: 1, minThicknessMm: 1, maxThicknessMm: 2, minEaseMm: 2, maxEaseMm: 4 },
    ],
    projectionGuards: [
        { jointRegion: 'axilla', forbiddenAnchors: ['sleeve'], radiusMm: 15, reason: 'sleeve must not project into axilla' },
        { jointRegion: 'neck', forbiddenAnchors: ['collar'], radiusMm: 15, reason: 'collar must not project into neck' },
        { jointRegion: 'hip', forbiddenAnchors: ['waist'], radiusMm: 15, reason: 'waist must not project into hip' },
    ],
};

function request(bodyMap, garment, ruleSet = rules) {
    const fitted = fitGarment({ family, body: bodyMap, pattern: garment });
    return { family, body: bodyMap, pattern: garment, fitted, rules: ruleSet };
}

function close(actual, expected, label) {
    assert.ok(Math.abs(actual - expected) < 1e-4, `${label}: expected ${expected}, got ${actual}`);
}

test('rigid fastener follows the fitted anchor only and reads back region ease and thickness', () => {
    const result = evaluateGarmentRules(request(body(), pattern()));
    const buckle = result.fasteners.find((item) => item.name === 'buckle');
    assert.deepEqual(buckle.point, [10, 0, 125], 'anchor [0,0,120] plus local [10,0,5]');
    assert.deepEqual(buckle.axesX, [1, 0, 0]);
    const layer0 = result.readings.find((item) => item.order === 0);
    const layer1 = result.readings.find((item) => item.order === 1);
    close(layer0.easeMm, 4, 'layer 0 ease');
    close(layer0.thicknessMm, 2, 'layer 0 thickness');
    close(layer1.easeMm, 3, 'layer 1 ease over layer 0 outer');
    close(layer1.thicknessMm, 1.5, 'layer 1 thickness');

    const otherCut = pattern('p2', {
        fitRegions: [{ region: 'chest', easeMm: 25, thicknessMm: 8, order: 0 }],
    });
    const refitted = evaluateGarmentRules(
        request(body(), otherCut, { ...rules, constraints: [], projectionGuards: rules.projectionGuards }),
    );
    assert.deepEqual(refitted.fasteners[0].point, buckle.point, 'ease and thickness never move the rigid fastener');
});

test('identity change moves the fastener with the anchor; stale fits and bad constraints are refused', () => {
    const base = request(body(), pattern());
    const moved = evaluateGarmentRules(request(body('r2', 10), pattern()));
    assert.deepEqual(moved.fasteners[0].point, [20, 0, 125], 'chest anchor moved +10 in X');
    close(moved.readings.find((item) => item.order === 0).easeMm, 4, 'constraint reading unchanged after identity move');

    const staleBody = body('r2', 10);
    const staleFitted = fitGarment({ family, body: body(), pattern: pattern() });
    assert.throws(
        () => evaluateGarmentRules({ family, body: staleBody, pattern: pattern(), fitted: staleFitted, rules }),
        /stale/,
    );

    const tight = { ...rules, constraints: [{ region: 'chest', order: 0, minThicknessMm: 3 }] };
    assert.throws(() => evaluateGarmentRules({ ...base, rules: tight }), /thickness 2 mm is below minimum 3/);
});

test('sleeve, collar and waist projections into axilla, neck and hip are each refused', () => {
    const cases = [
        [{ sleeve: [100, 95, 0] }, /anchor `sleeve` projects into joint region `axilla`/],
        [{ collar: [0, 5, 0] }, /anchor `collar` projects into joint region `neck`/],
        [{ waist: [0, 5, 0] }, /anchor `waist` projects into joint region `hip`/],
    ];
    for (const [override, expected] of cases) {
        const bad = pattern('p-bad', override);
        assert.throws(() => evaluateGarmentRules(request(body(), bad)), expected);
    }
});
function boxMesh(lo = [0, 0, 0], hi = [10, 10, 10]) {
    const [x0, y0, z0] = lo;
    const [x1, y1, z1] = hi;
    const positions = [
        [x0, y0, z0], [x1, y0, z0], [x1, y1, z0], [x0, y1, z0],
        [x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1],
    ];
    const triangles = [
        [0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7],
        [0, 1, 5], [0, 5, 4], [1, 2, 6], [1, 6, 5],
        [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7],
    ];
    return { positions, triangles };
}

test('garment collision reports a real crossing segment while all garment vertices stay outside the body', () => {
    const body = boxMesh();
    const garment = { positions: [[-5, 5, 5], [15, 5, 5], [5, 5, 15]], triangles: [[0, 1, 2]] };
    const intersections = intersectGarmentSurfaces(body, garment);
    assert.ok(intersections.length > 0);
    for (const hit of intersections) {
        assert.equal(hit.aTriangle >= 0 && hit.aTriangle < body.triangles.length, true);
        assert.equal(hit.bTriangle, 0);
        assert.ok(hit.segment && hit.segment.length === 2);
        for (const point of hit.segment) {
            close(point[1], 5, 'intersection stays on crossing plane');
            assert.ok(point[0] >= -1e-4 && point[0] <= 10 + 1e-4);
            assert.ok(point[2] >= -1e-4 && point[2] <= 10 + 1e-4);
        }
    }
    const report = detectGarmentPenetration(body, garment);
    assert.equal(report.penetrated, true);
    assert.deepEqual(report.bodyVerticesInside, []);
    assert.ok(report.surfaceIntersections.length > 0);

    const outside = { positions: [[20, 20, 20], [24, 20, 20], [20, 24, 20]], triangles: [[0, 1, 2]] };
    const clear = detectGarmentPenetration(body, outside);
    assert.equal(clear.penetrated, false);
    assert.deepEqual(clear.bodyVerticesInside, []);
    assert.deepEqual(clear.surfaceIntersections, []);
});

test('garment collision detects vertices inside the body and coplanar overlap', () => {
    const body = boxMesh();
    const inside = { positions: [[5, 5, 5], [6, 5, 5], [5, 6, 5]], triangles: [[0, 1, 2]] };
    const report = detectGarmentPenetration(body, inside);
    assert.equal(report.penetrated, true);
    assert.ok(report.bodyVerticesInside.length > 0);
    const coplanar = { positions: [[2, 0, 2], [8, 0, 2], [5, 0, 8]], triangles: [[0, 1, 2]] };
    const planarHits = intersectGarmentSurfaces(body, coplanar);
    assert.ok(planarHits.length > 0);
    assert.equal(planarHits.every((hit) => hit.segment === undefined), true);
});
