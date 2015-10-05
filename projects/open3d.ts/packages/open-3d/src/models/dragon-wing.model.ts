import type { Command } from '../document.js';
import { defineModel, param, type ModelPort } from '../model.js';
import { bezier, gridSurface, v3, type V3 } from './kit.js';

interface Weights {
    readonly vertex: number;
    readonly influences: readonly { readonly joint: number; readonly weight: number }[];
}

function segmentDistance(point: V3, a: V3, b: V3): number {
    const span = v3.sub(b, a);
    const lengthSq = v3.dot(span, span);
    const t = lengthSq <= 1e-9 ? 0 : Math.min(1, Math.max(0, v3.dot(v3.sub(point, a), span) / lengthSq));
    return v3.length(v3.sub(point, v3.add(a, v3.scale(span, t))));
}

/**
 * One bat-style wing module: arm bones from the root to the wrist, three
 * fingers fanning out from the wrist and a membrane sheet spanning leading and
 * scalloped trailing edges. The membrane blends the five bones by inverse
 * distance so folding the fingers bends the whole sheet instead of cracking.
 */
export default defineModel({
    key: 'creatures/dragon-wing',
    params: {
        span: param.length({ default: 420, min: 180, max: 900, unit: 'mm' }),
        chord: param.length({ default: 140, min: 60, max: 320, unit: 'mm' }),
        side: param.scalar({ default: 1, min: -1, max: 1, note: '1 is the character left, -1 mirrors across X' }),
    },
    build(m, values) {
        const span = values.span;
        const chord = values.chord;
        const side = values.side < 0 ? -1 : 1;
        const point = (x: number, y: number, z: number): V3 => [side * x, y, z];

        const root = point(0, 0, 0);
        const elbow = point(span * 0.30, span * 0.035, -span * 0.10);
        const wrist = point(span * 0.55, span * 0.12, -span * 0.22);
        const tip1 = point(span * 0.98, span * 0.09, -span * 0.28);
        const tip2 = point(span * 0.90, -span * 0.02, -span * 0.28 - chord * 0.72);
        const tip3 = point(span * 0.76, -span * 0.07, -span * 0.28 - chord * 1.32);

        const joints = [
            { name: 'wing-upper', head: root, tail: elbow, up: [0, 0, 1] as V3 },
            { name: 'wing-fore', parent: 'wing-upper', head: elbow, tail: wrist, up: [0, 0, 1] as V3 },
            { name: 'wing-hand', parent: 'wing-fore', head: wrist, tail: tip1, up: [0, 0, 1] as V3 },
            { name: 'wing-finger2', parent: 'wing-hand', head: wrist, tail: tip2, up: [0, 0, 1] as V3 },
            { name: 'wing-finger3', parent: 'wing-hand', head: wrist, tail: tip3, up: [0, 0, 1] as V3 },
        ];

        // Leading edge: root -> elbow -> wrist -> finger1 tip.
        const leading = (t: number): V3 => {
            if (t <= 0.42) return bezier(root, v3.mix(root, elbow, 0.35), v3.mix(elbow, wrist, 0.25), elbow, t / 0.42);
            if (t <= 0.76) {
                return bezier(elbow, v3.mix(elbow, wrist, 0.3), v3.mix(elbow, wrist, 0.75), wrist, (t - 0.42) / 0.34);
            }
            return bezier(wrist, v3.mix(wrist, tip1, 0.35), v3.mix(wrist, tip1, 0.72), tip1, (t - 0.76) / 0.24);
        };
        // Trailing edge: root -> flank -> finger3 tip -> scalloped arc -> finger2 tip -> scalloped arc -> finger1 tip.
        const flank = point(span * 0.03, -chord * 0.52, -chord * 0.42);
        const underarm = point(span * 0.20, -chord * 0.82, -span * 0.06 - chord * 0.58);
        const trailing = (t: number): V3 => {
            if (t <= 0.34) return bezier(root, v3.mix(root, flank, 0.4), v3.mix(flank, underarm, 0.5), underarm, t / 0.34);
            if (t <= 0.58) return bezier(underarm, v3.mix(underarm, tip3, 0.45), v3.mix(underarm, tip3, 0.78), tip3, (t - 0.34) / 0.24);
            if (t <= 0.82) {
                // Concave scallop from finger3 tip to finger2 tip, pulled toward the wrist.
                const a = v3.mix(tip3, tip2, 0.5);
                const control = v3.mix(a, wrist, 0.22);
                return bezier(tip3, v3.mix(tip3, control, 0.6), v3.mix(control, tip2, 0.4), tip2, (t - 0.58) / 0.24);
            }
            const a = v3.mix(tip2, tip1, 0.5);
            const control = v3.mix(a, wrist, 0.22);
            return bezier(tip2, v3.mix(tip2, control, 0.6), v3.mix(control, tip1, 0.4), tip1, (t - 0.82) / 0.18);
        };

        const spanRows = 20;
        const chordColumns = 6;
        const membraneRows: V3[][] = [];
        for (let row = 0; row <= spanRows; row += 1) {
            const v = row / spanRows;
            const lead = leading(v);
            const trail = trailing(v);
            const rowPoints: V3[] = [];
            for (let column = 0; column < chordColumns; column += 1) {
                const u = column / (chordColumns - 1);
                const straight = v3.mix(lead, trail, u);
                // Gentle billow toward the back/down between the leading and
                // trailing edges, pinned on both boundaries.
                const billow = Math.sin(Math.PI * u) * Math.sin(Math.PI * Math.min(1, v * 1.15));
                rowPoints.push([straight[0], straight[1] - chord * 0.10 * billow, straight[2] - chord * 0.08 * billow]);
            }
            membraneRows.push(rowPoints);
        }
        const rawMembrane = gridSurface(membraneRows, false);
        const membrane = side < 0
            ? { positions: rawMembrane.positions, faces: rawMembrane.faces.map((face) => [...face].reverse()) }
            : rawMembrane;

        const segmentBones: readonly [V3, V3][] = [
            [root, elbow],
            [elbow, wrist],
            [wrist, tip1],
            [wrist, tip2],
            [wrist, tip3],
        ];
        const membraneWeights: Weights[] = membrane.positions.map((position, vertex) => {
            let raw = segmentBones.map(([a, b]) => 1 / Math.pow(segmentDistance(position, a, b) + span * 0.012, 2.2));
            const order = raw.map((weight, index) => ({ weight, index })).sort((a, b) => b.weight - a.weight);
            for (const drop of order.slice(3)) raw[drop.index] = 0;
            const total = raw.reduce((sum, weight) => sum + weight, 0) || 1;
            raw = raw.map((weight) => weight / total);
            const influences = raw
                .map((weight, joint) => ({ joint, weight }))
                .filter((entry) => entry.weight > 0.015);
            const influenceTotal = influences.reduce((sum, entry) => sum + entry.weight, 0) || 1;
            return { vertex, influences: influences.map((entry) => ({ joint: entry.joint, weight: entry.weight / influenceTotal })) };
        });

        const armTube = (
            name: string,
            points: readonly V3[],
            startRadius: number,
            endRadius: number,
            steps: number,
        ): { readonly command: Command; readonly vertices: number } => {
            const centres: V3[] = [];
            const radii: number[] = [];
            for (let step = 0; step <= steps; step += 1) {
                const t = step / steps;
                const segment = Math.min(points.length - 2, Math.floor(t * (points.length - 1)));
                const localT = t * (points.length - 1) - segment;
                centres.push(v3.mix(points[segment]!, points[segment + 1]!, localT));
                radii.push(startRadius + (endRadius - startRadius) * Math.pow(t, 0.85));
            }
            return { command: { kind: 'add-tube', name, points: centres, radii, sides: 8 }, vertices: (steps + 1) * 8 + 2 };
        };
        const upper = armTube('wing-upper', [root, elbow], 10, 7.5, 6);
        const fore = armTube('wing-fore', [elbow, wrist], 7.5, 5.5, 6);
        const hand = armTube('wing-hand', [wrist, tip1], 5.2, 1.2, 7);
        const finger2 = armTube('wing-finger2', [wrist, tip2], 4.4, 1.1, 7);
        const finger3 = armTube('wing-finger3', [wrist, tip3], 4.4, 1.1, 7);
        const clawPoints: readonly V3[] = [
            v3.add(wrist, [0, 2, 4]),
            v3.add(wrist, [side * span * 0.035, span * 0.035, 0]),
            v3.add(wrist, [side * span * 0.04, span * 0.085, -span * 0.02]),
        ];
        const clawVertices = clawPoints.length * 8 + 2;

        const rigid = (count: number, joint: number): Weights[] =>
            Array.from({ length: count }, (_, vertex) => ({ vertex, influences: [{ joint, weight: 1 }] }));

        const commands: Command[] = [
            upper.command,
            fore.command,
            hand.command,
            finger2.command,
            finger3.command,
            { kind: 'add-tube', name: 'wing-claw', points: clawPoints, radii: [4.5, 3.2, 0.8], sides: 8 },
            { kind: 'add-mesh', name: 'wing-membrane', positions: membrane.positions, faces: membrane.faces },
        ];
        const definitionOf = (index: number) => index;
        commands.push(
            { kind: 'place', name: 'wing-upper', definition: definitionOf(0) },
            { kind: 'place', name: 'wing-fore', definition: definitionOf(1) },
            { kind: 'place', name: 'wing-hand', definition: definitionOf(2) },
            { kind: 'place', name: 'wing-finger2', definition: definitionOf(3) },
            { kind: 'place', name: 'wing-finger3', definition: definitionOf(4) },
            { kind: 'place', name: 'wing-claw', definition: definitionOf(5) },
            { kind: 'place', name: 'wing-membrane', definition: definitionOf(6) },
            { kind: 'skeleton-set', joints: joints.map((joint) => ({ ...joint, head: joint.head, tail: joint.tail, up: joint.up })) },
        );
        commands.push(
            { kind: 'set-weights', definition: definitionOf(0), weights: rigid(upper.vertices, 0) },
            { kind: 'set-weights', definition: definitionOf(1), weights: rigid(fore.vertices, 1) },
            { kind: 'set-weights', definition: definitionOf(2), weights: rigid(hand.vertices, 2) },
            { kind: 'set-weights', definition: definitionOf(3), weights: rigid(finger2.vertices, 3) },
            { kind: 'set-weights', definition: definitionOf(4), weights: rigid(finger3.vertices, 4) },
            { kind: 'set-weights', definition: definitionOf(5), weights: rigid(clawVertices, 2) },
            { kind: 'set-weights', definition: definitionOf(6), weights: membraneWeights },
        );
        m.edit(commands);

        const ports: Record<string, ModelPort> = {
            root: { point: root, normal: [side, 0, 0], up: [0, 1, 0] },
            wrist: { point: wrist },
            tip1: { point: tip1 },
            tip2: { point: tip2 },
            tip3: { point: tip3 },
        };
        return { ports };
    },
});
