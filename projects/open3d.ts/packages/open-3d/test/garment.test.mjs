/**
 * Native garment fitting over shared body regions and measurements.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { Project, WorkbenchSession, fitGarment, refitGarment } from '../dist/index.js';

const IDENTITY = {
    axesX: [1, 0, 0],
    axesY: [0, 1, 0],
    axesZ: [0, 0, 1],
};

const region = (name, anchor, radiusMm, frame = IDENTITY) => ({ name, anchor, radiusMm, ...frame });

function body(topology, vertexCount, shoulderWidth, chestWidth) {
    return {
        topology,
        revision: '1',
        vertexCount,
        regions: [
            region('collar', [0, 160, 5], 45),
            region('shoulder.L', [shoulderWidth / 2, 150, 0], 35),
            region('shoulder.R', [-shoulderWidth / 2, 150, 0], 35),
            region('cuff.L', [170, 60, 0], 30),
            region('chest', [0, 125, 12], chestWidth / 2),
        ],
        measurements: [
            { name: 'shoulderWidth', value: shoulderWidth },
            { name: 'chestWidth', value: chestWidth },
        ],
    };
}

const family = {
    id: 'humanoid.v1',
    interfaceVersion: 1,
    regions: ['collar', 'shoulder.L', 'shoulder.R', 'cuff.L', 'chest'],
    measurementBounds: [
        { name: 'shoulderWidth', min: 240, max: 400 },
        { name: 'chestWidth', min: 150, max: 260 },
    ],
    forbiddenMeasurements: [
        { a: 'shoulderWidth', aMin: 360, aMax: 400, b: 'chestWidth', bMin: 150, bMax: 190, reason: 'armhole range exceeded' },
    ],
};

const pattern = {
    id: 'garments/short-coat',
    revision: '3',
    interfaceVersion: 1,
    anchors: [
        { name: 'collar', region: 'collar', offsetMm: [0, 0, 2] },
        { name: 'strap.L', region: 'collar', offsetMm: [50, 0, 4], scaleBy: { measurement: 'shoulderWidth', baseline: 300, axis: 0 } },
        { name: 'cuff.L', region: 'cuff.L', offsetMm: [0, 0, 0] },
    ],
    fitRegions: [{ region: 'chest', easeMm: 4, thicknessMm: 2, order: 1 }],
    occupies: ['torso.outer'],
};

test('one garment pattern fits two topologies and derives anchors and envelopes natively', () => {
    const a = fitGarment({ family, body: body('topology-a', 1200, 300, 200), pattern });
    const b = fitGarment({ family, body: body('topology-b', 2400, 300, 200), pattern });
    assert.equal(a.pattern, pattern.id);
    assert.equal(a.topology, 'topology-a');
    assert.equal(b.topology, 'topology-b');
    assert.deepEqual(a.anchors.find((entry) => entry.name === 'strap.L').point, [50, 160, 9]);
    assert.deepEqual(a.anchors.find((entry) => entry.name === 'cuff.L').point, [170, 60, 0]);
    assert.equal(a.regions[0].innerMm, 104);
    assert.equal(a.regions[0].outerMm, 106);
});

test('shoulder measurements refit anchors and joint forbidden zones report the measurement', () => {
    const wider = fitGarment({ family, body: body('topology-a', 1200, 360, 200), pattern });
    assert.ok(Math.abs(wider.anchors.find((entry) => entry.name === 'strap.L').point[0] - 60) < 1e-3);
    assert.throws(
        () => fitGarment({ family, body: body('topology-a', 1200, 380, 170), pattern }),
        /jointly forbidden zone|shoulderWidth/,
    );
    assert.throws(
        () => fitGarment({ family, body: body('topology-a', 1200, 420, 200), pattern }),
        /shoulderWidth/,
    );
});

test('wearing then editing and editing then wearing converge on the same derived fit', () => {
    const before = body('topology-a', 1200, 300, 200);
    const after = body('topology-a', 1200, 360, 200);
    const wornThenEdited = fitGarment({ family, body: before, pattern });
    const refitted = refitGarment({ family, body: after, pattern, previous: wornThenEdited });
    const editedThenWorn = fitGarment({ family, body: after, pattern });
    assert.deepEqual(refitted, editedThenWorn, 'both operation orders reach one derived fit');
    assert.ok(Math.abs(refitted.anchors.find((entry) => entry.name === 'strap.L').point[0] - 60) < 1e-3);
    assert.equal(refitted.regions[0].innerMm, 104);
    assert.equal(refitted.regions[0].outerMm, 106);
    assert.throws(
        () => refitGarment({ family, body: after, pattern: { ...pattern, revision: '4' }, previous: wornThenEdited }),
        /revision/,
    );
});

test('the workbench protocol answers garment fit and refit without changing the project', () => {
    const project = Project.create();
    const session = new WorkbenchSession(project, { sessionId: 'garment-session' });
    const reply = session.handle({
        id: 1,
        sessionId: 'garment-session',
        type: 'garment.fit',
        garment: { family, body: body('topology-a', 1200, 300, 200), pattern },
    });
    assert.equal(reply.ok, true, reply.error?.message);
    assert.equal(reply.data.fitted.pattern, pattern.id);
    assert.equal(reply.data.fitted.regions[0].innerMm, 104);
    assert.equal(project.revision, 0, 'a pure fit never edits the project');

    const refit = session.handle({
        id: 2,
        sessionId: 'garment-session',
        type: 'garment.refit',
        baseRevision: project.revision,
        garment: { family, body: body('topology-a', 1200, 360, 200), pattern, previous: reply.data.fitted },
    });
    assert.equal(refit.ok, true, refit.error?.message);
    assert.ok(Math.abs(refit.data.fitted.anchors.find((entry) => entry.name === 'strap.L').point[0] - 60) < 1e-3);
    assert.equal(project.revision, 0, 'a pure refit never edits the project');
    const stale = session.handle({
        id: 3,
        sessionId: 'garment-session',
        type: 'garment.refit',
        baseRevision: project.revision + 1,
        garment: { family, body: body('topology-a', 1200, 360, 200), pattern, previous: reply.data.fitted },
    });
    assert.equal(stale.ok, false);
    assert.equal(stale.error.code, 'stale_revision');
});
