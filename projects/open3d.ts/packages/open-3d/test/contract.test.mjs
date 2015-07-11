/**
 * The frozen authoring contract is the first thing this product ships: a host
 * refuses an asset it would misread instead of guessing the basis.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { build, contract, version } from '../dist/index.js';

test('the reported basis is millimetres, Y up, right-handed, local with pivots', () => {
    const surface = contract();
    assert.equal(surface.schema, 'open-3d.contract/v0');
    assert.deepEqual(surface.units, { name: 'millimetre', perMetre: 1000 });
    assert.deepEqual(surface.up, [0, 1, 0]);
    assert.deepEqual(surface.forward, [0, 0, 1]);
    assert.deepEqual(surface.right, [1, 0, 0]);
    assert.equal(surface.handedness, 'right');
    assert.deepEqual(surface.space, { stored: 'local', pivot: 'explicit', worldDerived: true });
    assert.deepEqual(surface.identity, { objects: 'stable-id', elements: 'stable-id', reorderStable: true });
    assert.deepEqual(surface.formats.export, ['obj', 'glb'], 'both shipped encoders are named, and only those');
});

test('the addon names the version, the source revision and the geometry pin', () => {
    assert.match(version(), /^\d+\.\d+\.\d+$/);
    const info = build();
    assert.equal(info.version, version());
    assert.equal(typeof info.sourceRev, 'string');
    assert.ok(['debug', 'release'].includes(info.profile));
    assert.ok(info.geometryRev.length > 0, 'the geometry dependency is never unnamed');
});
