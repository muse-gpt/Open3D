/**
 * Native expression resolution over manual, automatic, emotion and calibration.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { resolveExpressions } from '../dist/index.js';

const calibration = {
    channels: [
        { channel: 'blink.left', neutral: 0, endpoint: 1, min: 0, max: 1 },
        { channel: 'blink.right', neutral: 0, endpoint: 1, min: 0, max: 1 },
        { channel: 'gaze.x', neutral: 0, endpoint: 1, min: -1, max: 1 },
        { channel: 'gaze.y', neutral: 0, endpoint: 1, min: -1, max: 1 },
        { channel: 'mouth.open', neutral: 0, endpoint: 1, min: 0, max: 1 },
        { channel: 'mouth.smile', neutral: 0, endpoint: 1, min: 0, max: 1 },
    ],
    forbidden: [],
};

test('an emotion attenuates automatic blink to 0.6 and preserves lip sync', () => {
    const resolved = resolveExpressions({
        manual: [],
        auto: [
            { channel: 'blink.left', value: 0.8 },
            { channel: 'mouth.open', value: 0.5 },
        ],
        emotions: [
            {
                policies: [
                    { channel: 'blink.left', policy: 'attenuate', weight: 0.25 },
                    { channel: 'mouth.open', policy: 'preserve' },
                ],
                contribution: [],
            },
        ],
        calibration,
    });
    const byChannel = new Map(resolved.map((entry) => [entry.channel, entry]));
    assert.ok(Math.abs(byChannel.get('blink.left').value - 0.6) < 1e-6);
    assert.equal(byChannel.get('blink.left').source, 'auto');
    assert.ok(Math.abs(byChannel.get('mouth.open').value - 0.5) < 1e-6);
});

test('manual zero overrides one eye and missing calibration or forbidden zones are refused', () => {
    const resolved = resolveExpressions({
        manual: [{ channel: 'blink.left', value: 0 }],
        auto: [{ channel: 'blink.right', value: 0.9 }],
        emotions: [{ policies: [{ channel: 'blink.right', policy: 'block' }], contribution: [] }],
        calibration,
    });
    const byChannel = new Map(resolved.map((entry) => [entry.channel, entry]));
    assert.equal(byChannel.get('blink.left').value, 0);
    assert.equal(byChannel.get('blink.left').source, 'manual');
    assert.equal(byChannel.get('blink.right').value, 0);
    assert.equal(byChannel.get('blink.right').source, 'auto');

    assert.throws(
        () =>
            resolveExpressions({
                manual: [{ channel: 'mouth.smile', value: 0.5 }],
                auto: [],
                emotions: [],
                calibration: { channels: calibration.channels.filter((entry) => entry.channel !== 'mouth.smile'), forbidden: [] },
            }),
        /mouth\.smile/,
    );
    assert.throws(
        () =>
            resolveExpressions({
                manual: [
                    { channel: 'blink.left', value: 0.9 },
                    { channel: 'blink.right', value: 0.9 },
                ],
                auto: [],
                emotions: [],
                calibration: {
                    channels: calibration.channels,
                    forbidden: [{ a: 'blink.left', aMin: 0.8, aMax: 1, b: 'blink.right', bMin: 0.8, bMax: 1, reason: 'joint limit' }],
                },
            }),
        /forbidden calibrated combination/,
    );
});
