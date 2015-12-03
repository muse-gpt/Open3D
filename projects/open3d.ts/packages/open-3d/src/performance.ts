/**
 * Current face performance: resolve calibrated semantic channels and apply
 * them to stable face-part morph names. Morph tracks survive a face rebuild by
 * name; a face lacking the requested capability refuses with the channel named.
 */
import { native } from './native.js';
import type { Project } from './project.js';
import type { ExpressionChannelName, ExpressionResolvedChannel, ExpressionResolveRequest } from './native.js';

interface FaceTarget {
    readonly channel: ExpressionChannelName;
    readonly part: string;
    readonly morph: string;
}

const FACE_TARGETS: readonly FaceTarget[] = Object.freeze([
    Object.freeze({ channel: 'blink.left', part: 'eyelid.L', morph: 'blink' }),
    Object.freeze({ channel: 'blink.right', part: 'eyelid.R', morph: 'blink' }),
    Object.freeze({ channel: 'gaze.x', part: 'iris.L', morph: 'gaze-x' }),
    Object.freeze({ channel: 'gaze.x', part: 'iris.R', morph: 'gaze-x' }),
    Object.freeze({ channel: 'gaze.x', part: 'pupil.L', morph: 'gaze-x' }),
    Object.freeze({ channel: 'gaze.x', part: 'pupil.R', morph: 'gaze-x' }),
    Object.freeze({ channel: 'gaze.y', part: 'iris.L', morph: 'gaze-y' }),
    Object.freeze({ channel: 'gaze.y', part: 'iris.R', morph: 'gaze-y' }),
    Object.freeze({ channel: 'gaze.y', part: 'pupil.L', morph: 'gaze-y' }),
    Object.freeze({ channel: 'gaze.y', part: 'pupil.R', morph: 'gaze-y' }),
    Object.freeze({ channel: 'mouth.open', part: 'face', morph: 'mouth-open' }),
    Object.freeze({ channel: 'mouth.smile', part: 'face', morph: 'smile' }),
]);

interface RawMorph {
    readonly name?: string;
    readonly weight?: number;
}
interface RawDefinition {
    readonly id: number;
    readonly name?: string;
    readonly morphs?: readonly RawMorph[];
}

/** Result of applying one performance instant to one placed head. */
export interface FacePerformanceResult {
    readonly channels: readonly ExpressionResolvedChannel[];
    readonly applied: readonly { channel: ExpressionChannelName; definition: number; part: string; morph: string; weight: number }[];
    readonly revision: number;
}

/**
 * Applies one resolved performance instant to the face parts under `path`.
 *
 * Morph tracks are addressed by stable part and morph names, never by
 * definition id or mesh key index. Zero values are written explicitly so an
 * earlier pose cannot leak through. Any missing face capability refuses the
 * whole update and names the missing channel.
 */
export function applyFacePerformance(project: Project, path: string, request: ExpressionResolveRequest): FacePerformanceResult {
    const channels = native.expressionResolve(request);
    const raw = JSON.parse(project.current().text) as { definitions?: readonly RawDefinition[] };
    const byName = new Map<string, RawDefinition>();
    for (const definition of raw.definitions ?? []) {
        if (typeof definition.name === 'string') byName.set(definition.name, definition);
    }
    const commands: { kind: 'morph-weight'; definition: number; name: string; weight: number }[] = [];
    const applied: { channel: ExpressionChannelName; definition: number; part: string; morph: string; weight: number }[] = [];
    const missing: string[] = [];
    for (const target of FACE_TARGETS) {
        const resolved = channels.find((entry) => entry.channel === target.channel);
        if (!resolved) continue;
        const partName = `${path}/${target.part}`;
        const part = byName.get(partName);
        if (!part) {
            if (resolved.value !== 0) missing.push(`${target.channel} needs part \`${target.part}\``);
            continue;
        }
        const hasMorph = (part.morphs ?? []).some((morph) => morph.name === target.morph);
        if (!hasMorph) {
            if (resolved.value !== 0) missing.push(`${target.channel} needs morph \`${target.part}.${target.morph}\``);
            continue;
        }
        commands.push({ kind: 'morph-weight', definition: part.id, name: target.morph, weight: resolved.value });
        applied.push({
            channel: target.channel,
            definition: part.id,
            part: target.part,
            morph: target.morph,
            weight: resolved.value,
        });
    }
    if (missing.length > 0) {
        throw new RangeError(`missing expression capability: ${missing.join('; ')}`);
    }
    const revision = project.transaction(() => {
        if (commands.length > 0) project.edit(commands);
        return project.revision;
    });
    return { channels, applied, revision };
}

/** Reads the effective morph weights of one placed head from the document. */
export function facePerformanceWeights(project: Project, path: string): Record<string, number> {
    const raw = JSON.parse(project.current().text) as { definitions?: readonly RawDefinition[] };
    const weights: Record<string, number> = {};
    for (const definition of raw.definitions ?? []) {
        if (typeof definition.name !== 'string' || !definition.name.startsWith(`${path}/`)) continue;
        const part = definition.name.slice(path.length + 1);
        for (const morph of definition.morphs ?? []) {
            if (typeof morph.name === 'string') weights[`${part}.${morph.name}`] = typeof morph.weight === 'number' ? morph.weight : 0;
        }
    }
    return weights;
}
