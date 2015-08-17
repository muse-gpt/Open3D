import { defineModel, param, type ModelPort } from '../model.js';
import { bezier, tubeAlong, v3, type V3 } from './kit.js';

/**
 * A curved, ridged dragon horn module. The base sits at the local origin and
 * the tip curves back toward -Z; the caller attaches it at a head port and
 * turns it outward.
 */
export default defineModel({
    key: 'creatures/dragon-horn',
    params: {
        length: param.length({ default: 120, min: 20, max: 320, unit: 'mm' }),
        radius: param.length({ default: 16, min: 4, max: 45, unit: 'mm' }),
        curve: param.scalar({ default: 1, min: 0, max: 2.5 }),
    },
    build(m, values) {
        const length = values.length;
        const radius = values.radius;
        const curve = values.curve;
        const p0: V3 = [0, 0, 0];
        const p1: V3 = [0, length * 0.32, -length * 0.02 * curve];
        const p2: V3 = [0, length * 0.68, -length * 0.14 * curve];
        const p3: V3 = [0, length, -length * 0.34 * curve];
        const steps = 18;
        const points: V3[] = [];
        const radii: number[] = [];
        for (let step = 0; step <= steps; step += 1) {
            const t = step / steps;
            points.push(bezier(p0, p1, p2, p3, t));
            const taper = Math.pow(1 - t, 0.82);
            const ridge = 1 + 0.055 * Math.sin(t * Math.PI * 2 * 7) * (1 - t * 0.4);
            radii.push(Math.max(0.7, radius * taper * ridge));
        }
        const mesh = tubeAlong(points, radii, { sides: 10, capStart: true, capEnd: true });
        m.edit([
            { kind: 'add-mesh', name: 'horn', positions: mesh.positions, faces: mesh.faces },
            { kind: 'place', name: 'horn', definition: 0 },
        ]);
        const ports: Record<string, ModelPort> = {
            base: { point: p0, rotation: [0, 0, 0, 1] },
            mid: { point: bezier(p0, p1, p2, p3, 0.5) },
            tip: { point: p3 },
        };
        void v3;
        return { ports };
    },
});
