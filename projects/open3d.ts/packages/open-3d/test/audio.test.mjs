/**
 * Timeline audio tracks: clip edits follow the absolute sample rule, pauses
 * move only unlocked clips, and mix, waveform and WAV export share one state.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { ModelDocument, createDocument } from '../dist/index.js';

function wavPcm16(sampleRate, frames, value) {
    const samples = new Int16Array(frames * 2);
    samples.fill(value);
    const bytes = Buffer.alloc(44 + samples.length * 2);
    bytes.write('RIFF', 0);
    bytes.writeUInt32LE(36 + samples.length * 2, 4);
    bytes.write('WAVE', 8);
    bytes.write('fmt ', 12);
    bytes.writeUInt32LE(16, 16);
    bytes.writeUInt16LE(1, 20);
    bytes.writeUInt16LE(2, 22);
    bytes.writeUInt32LE(sampleRate, 24);
    bytes.writeUInt32LE(sampleRate * 4, 28);
    bytes.writeUInt16LE(4, 32);
    bytes.writeUInt16LE(16, 34);
    bytes.write('data', 36);
    bytes.writeUInt32LE(samples.length * 2, 40);
    Buffer.from(samples.buffer).copy(bytes, 44);
    return bytes;
}

function audioBase() {
    const asset = wavPcm16(48_000, 48_000, 16_384);
    const doc = createDocument().edit([
        { kind: 'configure-audio', numerator: 24, denominator: 1, sampleRate: 48_000, durationFrames: 192 },
        { kind: 'audio-asset-add', id: 'voice', data: asset.toString('base64') },
        {
            kind: 'audio-track-add',
            id: 'dialogue',
            name: 'Dialogue',
            trackKind: 'dialogue',
            gain: 0.5,
        },
        {
            kind: 'audio-clip-add',
            track: 'dialogue',
            id: 'line',
            asset: 'voice',
            startFrame: 48,
            sourceIn: 0,
            sourceOut: 48_000,
            fadeOut: 200,
        },
    ]);
    return { doc: doc.document, results: doc.results, bytes: asset };
}

test('audio state starts empty and commands report absolute samples', () => {
    assert.equal(createDocument().audioState(), null);

    const { doc, results, bytes } = audioBase();
    assert.equal(results[0].totalSamples, 384_000);
    assert.deepEqual(
        { sampleRate: results[1].sampleRate, frames: results[1].frames, bytes: results[1].bytes, digest: results[1].digest.length },
        { sampleRate: 48_000, frames: 48_000, bytes: bytes.length, digest: 16 },
    );
    assert.equal(results[3].startFrame, 48);
    assert.equal(results[3].startSample, 96_000);
    assert.equal(results[3].fadeOut, 200);

    const state = doc.audioState();
    assert.equal(state.totalSamples, 384_000);
    assert.equal(state.assets[0].id, 'voice');
    assert.equal(state.tracks[0].trackKind, 'dialogue');
    assert.equal(state.tracks[0].clips[0].startSample, 96_000);

    const split = doc.edit([{ kind: 'audio-clip-split', track: 'dialogue', clip: 'line', atFrame: 60, newClip: 'line-b' }]);
    assert.equal(split.results[0].left.sourceOut, 24_000);
    assert.equal(split.results[0].left.fadeOut, 0);
    assert.equal(split.results[0].right.startFrame, 60);
    assert.equal(split.results[0].right.startSample, 120_000);
    assert.equal(split.results[0].right.sourceIn, 24_000);
    assert.equal(split.results[0].right.fadeOut, 200);

    const reopened = ModelDocument.open(split.document.text);
    assert.deepEqual(reopened.audioState(), split.document.audioState());
    assert.deepEqual(Buffer.from(reopened.exportAudioWav()), Buffer.from(split.document.exportAudioWav()));
});

test('an inserted pause moves unlocked clips and keeps locked clips', () => {
    const asset = wavPcm16(48_000, 48_000, 8_192);
    const doc = createDocument().edit([
        { kind: 'configure-audio', numerator: 24, denominator: 1, sampleRate: 48_000, durationFrames: 192 },
        { kind: 'audio-asset-add', id: 'voice', data: asset.toString('base64') },
        { kind: 'audio-track-add', id: 'sfx', name: 'SFX', trackKind: 'sfx' },
        {
            kind: 'audio-clip-add',
            track: 'sfx',
            id: 'locked',
            asset: 'voice',
            startFrame: 48,
            sourceIn: 0,
            sourceOut: 48_000,
            locked: true,
        },
        {
            kind: 'audio-clip-add',
            track: 'sfx',
            id: 'free',
            asset: 'voice',
            startFrame: 48,
            sourceIn: 0,
            sourceOut: 48_000,
        },
    ]);
    assert.throws(
        () => doc.document.edit([{ kind: 'audio-clip-move', track: 'sfx', clip: 'locked', startFrame: 60 }]),
        /locked/,
    );

    const inserted = doc.document.edit([{ kind: 'audio-insert-frames', atFrame: 48, frames: 6 }]);
    assert.deepEqual(
        {
            durationFrames: inserted.results[0].durationFrames,
            totalSamples: inserted.results[0].totalSamples,
            moved: inserted.results[0].moved,
            lockedClips: inserted.results[0].lockedClips,
        },
        { durationFrames: 198, totalSamples: 396_000, moved: 1, lockedClips: ['sfx/locked'] },
    );
    const clips = inserted.document.audioState().tracks[0].clips;
    assert.deepEqual([clips[0].startFrame, clips[0].startSample], [48, 96_000]);
    assert.deepEqual([clips[1].startFrame, clips[1].startSample], [54, 108_000]);
});

test('mix, waveform and WAV export follow persistent gain and mute', () => {
    const { doc } = audioBase();
    const mixed = doc.mixAudio({ startFrame: 48, endFrame: 60 });
    assert.equal(mixed.sampleRate, 48_000);
    assert.equal(mixed.startSample, 96_000);
    assert.equal(mixed.endSample, 120_000);
    assert.equal(mixed.channels, 2);
    assert.equal(mixed.samples.length, 48_000, 'half a second of stereo samples over 12 frames');
    assert.ok(Math.abs(mixed.samples[0] - 0.25) < 1e-3, `track 0.5 over a 0.5 tone gives 0.25: ${mixed.samples[0]}`);

    const waveform = doc.audioWaveform('voice', 8);
    assert.equal(waveform.frames, 48_000);
    assert.ok(waveform.peaks.every((peak) => Math.abs(peak - 0.5) < 1e-3));

    const wav = doc.exportAudioWav();
    assert.equal(String.fromCharCode(...wav.subarray(0, 4)), 'RIFF');
    assert.equal(String.fromCharCode(...wav.subarray(8, 12)), 'WAVE');
    assert.equal(wav.length, 44 + 384_000 * 4, 'eight seconds of stereo PCM16 plus one header');

    const muted = doc.edit([{ kind: 'audio-track-update', id: 'dialogue', muted: true }]);
    const silent = muted.document.mixAudio({ startFrame: 48, endFrame: 60 });
    assert.ok(silent.samples.every((sample) => sample === 0));
    const soloMuted = muted.document.mixAudio({ startFrame: 48, endFrame: 60, soloTracks: ['dialogue'] });
    assert.ok(soloMuted.samples.every((sample) => sample === 0), 'persistent mute still wins over solo');
    const unmuted = muted.document.edit([{ kind: 'audio-track-update', id: 'dialogue', muted: false }]);
    const solo = unmuted.document.mixAudio({ startFrame: 48, endFrame: 60, soloTracks: ['dialogue'], monitorGain: 0.5 });
    assert.ok(Math.abs(solo.samples[0] - 0.125) < 1e-3, `monitor gain scales the solo mix: ${solo.samples[0]}`);

    assert.throws(
        () => doc.edit([{ kind: 'audio-asset-remove', id: 'voice' }]),
        /still used/,
    );
    assert.throws(
        () => doc.edit([{ kind: 'audio-track-add', id: 'x', name: 'X', trackKind: 'foley' }]),
        /invalid_input/,
    );
});
