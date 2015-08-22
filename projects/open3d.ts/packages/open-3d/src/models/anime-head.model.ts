import type { Command } from '../document.js';
import { defineModel, param, type ModelPort } from '../model.js';
import { ellipsoid, gridSurface, orientClosed, strand, tubeAlong, v3, type SurfaceMesh, type V3 } from './kit.js';

function gaussian(dx: number, dy: number, sx: number, sy: number): number {
    return Math.exp(-((dx / sx) ** 2) - (dy / sy) ** 2);
}

function axisAngle(axis: V3, degrees: number): readonly [number, number, number, number] {
    const [x, y, z] = v3.normalize(axis);
    const half = (degrees * Math.PI) / 360;
    const s = Math.sin(half);
    return [x * s, y * s, z * s, Math.cos(half)];
}

function quatMultiply(a: readonly number[], b: readonly number[]): readonly [number, number, number, number] {
    const [ax, ay, az, aw] = a;
    const [bx, by, bz, bw] = b;
    return [
        aw! * bx! + ax! * bw! + ay! * bz! - az! * by!,
        aw! * by! - ax! * bz! + ay! * bw! + az! * bx!,
        aw! * bz! + ax! * by! - ay! * bx! + az! * bw!,
        aw! * bw! - ax! * bx! - ay! * by! - az! * bz!,
    ];
}

function rotatePoint(point: V3, center: V3, rotation: readonly number[]): V3 {
    const local = v3.sub(point, center);
    const [qx, qy, qz, qw] = rotation;
    const ix = qw! * local[0] + qy! * local[2] - qz! * local[1];
    const iy = qw! * local[1] + qz! * local[0] - qx! * local[2];
    const iz = qw! * local[2] + qx! * local[1] - qy! * local[0];
    const iw = -qx! * local[0] - qy! * local[1] - qz! * local[2];
    const turned: V3 = [
        ix * qw! + iw! * -qx! + iy * -qz! - iz * -qy!,
        iy * qw! + iw! * -qy! + iz * -qx! - ix * -qz!,
        iz * qw! + iw! * -qz! + ix * -qy! - iy * -qx!,
    ];
    return v3.add(center, turned);
}

interface ProfileKey {
    readonly y: number;
    readonly rx: number;
    readonly rz: number;
    readonly zc: number;
}

/** Catmull-Rom resampling of the head profile for smooth rows. */
function sampleProfile(keys: readonly ProfileKey[], count: number): ProfileKey[] {
    const rows: ProfileKey[] = [];
    const channels: readonly (keyof ProfileKey)[] = ['y', 'rx', 'rz', 'zc'];
    for (let index = 0; index < count; index += 1) {
        const t = (index / (count - 1)) * (keys.length - 1);
        const segment = Math.min(keys.length - 2, Math.floor(t));
        const local = t - segment;
        const p0 = keys[Math.max(0, segment - 1)]!;
        const p1 = keys[segment]!;
        const p2 = keys[segment + 1]!;
        const p3 = keys[Math.min(keys.length - 1, segment + 2)]!;
        const row = {} as Record<keyof ProfileKey, number>;
        for (const channel of channels) {
            const a = p0[channel];
            const b = p1[channel];
            const c = p2[channel];
            const d = p3[channel];
            row[channel] = 0.5 * (2 * b + (-a + c) * local + (2 * a - 5 * b + 4 * c - d) * local * local + (-a + 3 * b - 3 * c + d) * local * local * local);
        }
        rows.push(row as unknown as ProfileKey);
    }
    return rows;
}

/**
 * A parametric anime-style head and head-shoulder base module.
 *
 * The face is a high-resolution closed analytic surface with sculpted eye
 * sockets, brow shelf, nose bridge and tip, cheeks, upper/lower lips, jawline
 * and chin. Large spheroids sit in the sockets, curved two-layer eyelids wrap
 * the eyeballs with a lash rim and rotate around the eye centre when blinking,
 * and eyebrows, pointed ears, horns, a top hair cap, layered fringe, side locks
 * and broad back hair give the silhouette.
 */
export default defineModel({
    key: 'heads/anime-soft',
    params: {
        faceWidth: param.scalar({ default: 1, min: 0.72, max: 1.35 }),
        chinLength: param.scalar({ default: 1, min: 0.7, max: 1.5 }),
        eyeSize: param.scalar({ default: 1, min: 0.75, max: 1.3 }),
        hairLength: param.scalar({ default: 1, min: 0.45, max: 1.6 }),
        include: param.scalar({ default: 1, min: 0, max: 1, note: '1 keeps neck and shoulders, 0 builds the head alone' }),
    },
    build(m, values) {
        const fw = values.faceWidth;
        const chin = values.chinLength;
        const eyeScale = values.eyeSize;
        const hairLength = values.hairLength;
        const withBust = values.include >= 0.5;

        // --- face surface ---------------------------------------------------
        const profileKeys: readonly ProfileKey[] = [
            { y: -112, rx: 8, rz: 11, zc: 11 },
            { y: -100, rx: 26, rz: 27, zc: 8 },
            { y: -84, rx: 48, rz: 47, zc: 4 },
            { y: -60, rx: 65, rz: 62, zc: 1 },
            { y: -35, rx: 78, rz: 74, zc: -1 },
            { y: -10, rx: 85, rz: 82, zc: -2 },
            { y: 14, rx: 89, rz: 86, zc: -3 },
            { y: 40, rx: 87, rz: 85, zc: -3 },
            { y: 68, rx: 81, rz: 79, zc: -4 },
            { y: 94, rx: 62, rz: 61, zc: -4 },
            { y: 114, rx: 22, rz: 22, zc: -4 },
        ];
        const sampled = sampleProfile(profileKeys, 49).map((row) => ({
            y: row.y < 0 ? row.y * chin : row.y,
            rx: row.rx * fw,
            rz: row.rz,
            zc: row.zc,
        }));
        const positiveAngles = Array.from({ length: 49 }, (_, index) => Math.PI * Math.pow(index / 48, 1.22));
        const angles = [...positiveAngles, ...positiveAngles.slice(1, -1).reverse().map((angle) => -angle)];
        const columns = angles.length;

        const headPositions: V3[] = [];
        for (const row of sampled) {
            for (const angle of angles) {
                headPositions.push([Math.sin(angle) * row.rx, row.y, Math.cos(angle) * row.rz + row.zc]);
            }
        }
        const bottomCentre = headPositions.length;
        headPositions.push([0, sampled[0]!.y - 4, sampled[0]!.zc]);
        const topCentre = headPositions.length;
        headPositions.push([0, sampled[sampled.length - 1]!.y + 4, sampled[sampled.length - 1]!.zc]);

        const eyeX = 34.5 * fw;
        const eyeY = 6;
        for (let index = 0; index < sampled.length * columns; index += 1) {
            let [x, y, z] = headPositions[index]!;
            if (z <= 26) continue;
            const ax = Math.abs(x);
            // Eye sockets and brow shelf.
            z -= 11.5 * gaussian(ax - eyeX, y - eyeY, 26, 19);
            z += 3.6 * gaussian(ax - eyeX * 0.92, y - 41, 36, 11);
            // Cheek fullness and malar width.
            z += 5.2 * gaussian(ax - 46 * fw, y + 16, 22, 24);
            x += Math.sign(x) * 2.4 * gaussian(ax - 52 * fw, y + 6, 22, 26);
            // Nose: gentle bridge widening into a small upturned tip.
            if (y < 34 && y > -38) {
                const t = (34 - y) / 68;
                const rise = Math.min(1, t / 0.78);
                const fall = t > 0.86 ? Math.max(0, 1 - (t - 0.86) / 0.14) : 1;
                const amp = (1.8 + 11.4 * Math.pow(rise, 1.5)) * fall;
                z += amp * Math.exp(-((x / (6.5 + 2.2 * t)) ** 2));
                z += 1.8 * gaussian(ax - 8, y + 27, 4.2, 6.5);
            }
            // Lips: soft upper and lower volumes with a crease.
            z += 5.4 * gaussian(x, y + 48, 23, 7.5);
            z += 5.8 * gaussian(x, y + 65, 21, 8.5);
            z -= 2.6 * gaussian(x, y + 56.5, 25, 2.6);
            // Chin.
            z += 3.4 * gaussian(x, y + 96, 16, 13);
            headPositions[index] = [x, y, z];
        }
        const headFaces: number[][] = [];
        for (let row = 0; row + 1 < sampled.length; row += 1) {
            for (let column = 0; column < columns; column += 1) {
                const next = (column + 1) % columns;
                headFaces.push([
                    row * columns + column,
                    row * columns + next,
                    (row + 1) * columns + next,
                    (row + 1) * columns + column,
                ]);
            }
        }
        for (let column = 0; column < columns; column += 1) {
            const next = (column + 1) % columns;
            headFaces.push([bottomCentre, next, column]);
            const topBase = (sampled.length - 1) * columns;
            headFaces.push([topCentre, topBase + column, topBase + next]);
        }
        const headMesh = orientClosed({ positions: headPositions, faces: headFaces });

        // Shape keys on the face: smile lifts mouth corners; open drops the
        // lower lip and chin front.
        const smileOffsets: { vertex: number; offset: V3 }[] = [];
        const openOffsets: { vertex: number; offset: V3 }[] = [];
        for (let index = 0; index < sampled.length * columns; index += 1) {
            const [x, y, z] = headMesh.positions[index]!;
            if (z < 50) continue;
            const ax = Math.abs(x);
            const corner = gaussian(ax - 22 * fw, y + 55, 12, 11);
            if (corner > 0.07) {
                smileOffsets.push({ vertex: index, offset: [Math.sign(x) * 4.4 * corner, 4.8 * corner, -0.8 * corner] });
            }
            if (ax < 30 * fw && y < -48 && y > -102) {
                const drop = (1 - ax / (30 * fw)) * gaussian(0, y + 65, 1, 22) + 0.5 * gaussian(0, y + 90, 1, 14) * (1 - ax / (24 * fw));
                if (drop > 0.07) openOffsets.push({ vertex: index, offset: [0, -9 * drop, -0.4 * drop] });
            }
        }

        // --- eyeballs and eyelids -------------------------------------------
        // Eyes sit shallow in the sockets: the eyeball is a flattened dome so
        // the face reads as a stylised anime face instead of goggle spheres.
        const eyeCentre = (side: number): V3 => [side * eyeX, eyeY, 63];
        const eyeRadius = 21.5 * eyeScale;
        const eyeDepth = 0.42;
        const eyeL = ellipsoid(eyeCentre(1), eyeRadius, eyeRadius * 0.94, eyeRadius * eyeDepth, 14, 26);
        const eyeR = ellipsoid(eyeCentre(-1), eyeRadius, eyeRadius * 0.94, eyeRadius * eyeDepth, 14, 26);
        /** A clean raised cap on the flattened eyeball: iris or pupil disc. */
        const sphericalCap = (centre: V3, radius: number, coneAngle: number, rings = 3, segments = 26): SurfaceMesh => {
            const positions: V3[] = [[centre[0], centre[1], centre[2] + radius * eyeDepth]];
            for (let ring = 1; ring <= rings; ring += 1) {
                const phi = (coneAngle * ring) / rings;
                for (let segment = 0; segment < segments; segment += 1) {
                    const theta = (Math.PI * 2 * segment) / segments;
                    positions.push([
                        centre[0] + radius * Math.sin(phi) * Math.cos(theta),
                        centre[1] + radius * Math.sin(phi) * Math.sin(theta),
                        centre[2] + radius * eyeDepth * Math.cos(phi),
                    ]);
                }
            }
            const faces: number[][] = [];
            for (let segment = 0; segment < segments; segment += 1) {
                const next = (segment + 1) % segments;
                faces.push([0, 1 + segment, 1 + next]);
                for (let ring = 1; ring < rings; ring += 1) {
                    const inner = 1 + (ring - 1) * segments;
                    const outer = 1 + ring * segments;
                    faces.push([inner + segment, outer + segment, outer + next, inner + next]);
                }
            }
            return { positions, faces };
        };
        const irisL = sphericalCap(eyeCentre(1), eyeRadius * 1.045, 0.52, 3, 24);
        const irisR = sphericalCap(eyeCentre(-1), eyeRadius * 1.045, 0.52, 3, 24);
        const pupilL = sphericalCap(eyeCentre(1), eyeRadius * 1.08, 0.22, 2, 18);
        const pupilR = sphericalCap(eyeCentre(-1), eyeRadius * 1.08, 0.22, 2, 18);

        const lidShell = (side: number): {
            mesh: SurfaceMesh;
            blink: { vertex: number; offset: V3 }[];
            lashMesh: SurfaceMesh;
            lashBlink: { vertex: number; offset: V3 }[];
        } => {
            const centre = eyeCentre(side);
            const radiusOuter = eyeRadius + 2.4;
            const radiusInner = eyeRadius + 0.3;
            const lidDepth = eyeDepth + 0.025;
            const thetaMax = 1.0;
            const columns = 15;
            const upperRowCount = 4;
            const openness = (theta: number) => Math.pow(Math.abs(theta) / thetaMax, 1.55);
            const upperEdge = (theta: number) => 0.5 * (1 - 0.92 * openness(theta));
            const lowerEdge = (theta: number) => -0.56 * (1 - 0.95 * openness(theta));
            void lowerEdge;
            const buildLayer = (radius: number, upper: boolean): V3[] => {
                const points: V3[] = [];
                const rowCount = upper ? upperRowCount : 1;
                for (let row = 0; row < rowCount; row += 1) {
                    const rowT = row / Math.max(1, rowCount - 1);
                    for (let column = 0; column < columns; column += 1) {
                        const theta = -thetaMax + (2 * thetaMax * column) / (columns - 1);
                        const edge = upperEdge(theta);
                        const elevation = upper ? edge + (1.52 - edge) * rowT : edge;
                        points.push([
                            centre[0] + radius * Math.sin(theta) * Math.cos(elevation),
                            centre[1] + radius * Math.sin(elevation),
                            centre[2] + radius * Math.cos(theta) * Math.cos(elevation) * lidDepth,
                        ]);
                    }
                }
                return points;
            };
            const solidPatch = (outer: V3[], inner: V3[], rowCount: number): { positions: V3[]; faces: number[][] } => {
                const positions = [...outer, ...inner];
                const faces: number[][] = [];
                const at = (layer: number, row: number, column: number) => layer * rowCount * columns + row * columns + column;
                for (let row = 0; row + 1 < rowCount; row += 1) {
                    for (let column = 0; column + 1 < columns; column += 1) {
                        faces.push([at(0, row, column), at(0, row, column + 1), at(0, row + 1, column + 1), at(0, row + 1, column)]);
                        faces.push([at(1, row, column), at(1, row + 1, column), at(1, row + 1, column + 1), at(1, row, column + 1)]);
                    }
                }
                for (let column = 0; column + 1 < columns; column += 1) {
                    faces.push([at(0, 0, column), at(1, 0, column), at(1, 0, column + 1), at(0, 0, column + 1)]);
                    faces.push([at(0, rowCount - 1, column), at(0, rowCount - 1, column + 1), at(1, rowCount - 1, column + 1), at(1, rowCount - 1, column)]);
                }
                for (let row = 0; row + 1 < rowCount; row += 1) {
                    faces.push([at(0, row, 0), at(0, row + 1, 0), at(1, row + 1, 0), at(1, row, 0)]);
                    faces.push([at(0, row, columns - 1), at(1, row, columns - 1), at(1, row + 1, columns - 1), at(0, row + 1, columns - 1)]);
                }
                return { positions, faces };
            };
            const upper = solidPatch(buildLayer(radiusOuter, true), buildLayer(radiusInner, true), upperRowCount);
            // A lash line follows the upper lid's lower edge just outside the shell.
            const lashPoints: V3[] = [];
            for (let column = 0; column < columns; column += 1) {
                const theta = -thetaMax + (2 * thetaMax * column) / (columns - 1);
                const elevation = upperEdge(theta) + 0.02;
                const radius = radiusOuter + 0.9;
                lashPoints.push([
                    centre[0] + radius * Math.sin(theta) * Math.cos(elevation),
                    centre[1] + radius * Math.sin(elevation),
                    centre[2] + radius * Math.cos(theta) * Math.cos(elevation) * (lidDepth + 0.02),
                ]);
            }
            const lashRadii = lashPoints.map((_, column) => {
                const t = column / (columns - 1);
                return 0.7 + 2.1 * Math.sin(Math.PI * t);
            });
            const lash = tubeAlong(lashPoints, lashRadii, { sides: 6, aspect: 0.5, up: [0, 0, 1] });
            const mesh = orientClosed({ positions: upper.positions, faces: upper.faces });
            const upperRotation = axisAngle([1, 0, 0], 68);
            const blink: { vertex: number; offset: V3 }[] = [];
            for (let index = 0; index < mesh.positions.length; index += 1) {
                const moved = rotatePoint(mesh.positions[index]!, centre, upperRotation);
                blink.push({ vertex: index, offset: v3.sub(moved, mesh.positions[index]!) });
            }
            // The lash is its own part so it can take the darker eye material,
            // and it shares the same blink turn around the eye centre.
            const lashMesh = orientClosed(lash);
            const lashBlink: { vertex: number; offset: V3 }[] = [];
            for (let index = 0; index < lashMesh.positions.length; index += 1) {
                const moved = rotatePoint(lashMesh.positions[index]!, centre, upperRotation);
                lashBlink.push({ vertex: index, offset: v3.sub(moved, lashMesh.positions[index]!) });
            }
            return { mesh, blink, lashMesh, lashBlink };
        };
        const lidL = lidShell(1);
        const lidR = lidShell(-1);

        // --- eyebrows and pointed ears --------------------------------------
        const brow = (side: number): SurfaceMesh =>
            strand(
                [side * 14 * fw, 42, 86],
                [side * 26 * fw, 49, 89],
                [side * 44 * fw, 48, 81],
                [side * 56 * fw, 40, 72],
                { steps: 8, width: 3.4, thickness: 2.0, taperStart: 0.7, taperEnd: 0.2, up: [0, 0, 1] },
            );
        const browL = brow(1);
        const browR = brow(-1);
        const ear = (side: number): SurfaceMesh =>
            tubeAlong(
                [
                    [side * 88 * fw, -18, -4],
                    [side * 99 * fw, -4, -13],
                    [side * 109 * fw, 12, -24],
                    [side * 118 * fw, 32, -34],
                ],
                [15, 19, 12, 1.8],
                { sides: 8, aspect: 0.32, up: [1, 0, 0] },
            );
        const earL = ear(1);
        const earR = ear(-1);

        // --- hair: top cap, back curtain, layered fringe, locks --------------
        const capRows: V3[][] = [];
        const capSpecs = [
            { y: 60, rx: 92 * fw, rz: 97, zc: -6 },
            { y: 82, rx: 88 * fw, rz: 92, zc: -6 },
            { y: 100, rx: 68 * fw, rz: 72, zc: -6 },
            { y: 114, rx: 38 * fw, rz: 40, zc: -6 },
            { y: 122, rx: 10 * fw, rz: 11, zc: -6 },
        ];
        for (const spec of capSpecs) {
            const ring: V3[] = [];
            for (let index = 0; index < 40; index += 1) {
                const angle = (Math.PI * 2 * index) / 40;
                ring.push([Math.sin(angle) * spec.rx, spec.y, Math.cos(angle) * spec.rz + spec.zc]);
            }
            capRows.push(ring);
        }
        const capMesh = gridSurface(capRows, true);

        const curtainAngles: number[] = [];
        for (let index = 0; index < 23; index += 1) curtainAngles.push(-1.9 + (3.8 * index) / 22);
        const curtainSpecs = [
            { y: -168, rx: 96 * fw, rz: 80, zc: -16 },
            { y: -138, rx: 104 * fw, rz: 90, zc: -14 },
            { y: -100, rx: 108 * fw, rz: 98, zc: -12 },
            { y: -62, rx: 108 * fw, rz: 104, zc: -10 },
            { y: -20, rx: 105 * fw, rz: 110, zc: -9 },
            { y: 24, rx: 104 * fw, rz: 110, zc: -9 },
            { y: 62, rx: 99 * fw, rz: 104, zc: -8 },
        ];
        const curtainGrid: V3[][] = curtainSpecs.map((row) =>
            curtainAngles.map((angle) => [Math.sin(angle) * row.rx, row.y, -Math.cos(angle) * row.rz + row.zc] as V3),
        );
        const curtainRaw = gridSurface(curtainGrid, false);
        // Back arc at the back has columns +X and rows up: flip to face out.
        const curtainMesh = { positions: curtainRaw.positions, faces: curtainRaw.faces.map((face) => [...face].reverse()) };

        const fringe: SurfaceMesh[] = [];
        const bangCount = 11;
        for (let index = 0; index < bangCount; index += 1) {
            const t = index / (bangCount - 1);
            const bias = t - 0.5;
            const xRoot = bias * 112 * fw;
            const xTip = bias * 124 * fw + (index % 2 === 0 ? -3 : 4);
            const drop = 46 + 11 * Math.pow(Math.abs(bias) * 2, 1.7) + (Math.abs(bias) < 0.12 ? 2 : 0);
            fringe.push(
                strand(
                    [xRoot * 0.9, 96, 62 + 16 * (1 - Math.abs(bias) * 2)],
                    [xRoot * 1.02, 84, 89 + 6 * (1 - Math.abs(bias) * 2)],
                    [xTip * 0.99, 66, 99 + 2 * Math.cos(t * Math.PI)],
                    [xTip, drop, 102 + 2 * Math.sin(index * 1.7)],
                    { steps: 11, width: 15.5 + 3.5 * (1 - Math.abs(bias) * 2), thickness: 8.5, taperStart: 0.94, taperEnd: 0.10, up: [0, 0, 1] },
                ),
            );
        }
        const sideLocks: SurfaceMesh[] = [];
        for (const side of [1, -1] as const) {
            const longEnd = -172 * hairLength;
            sideLocks.push(
                strand(
                    [side * 94 * fw, 68, 26],
                    [side * 104 * fw, 26, 56],
                    [side * 101 * fw, -58, 64],
                    [side * 88 * fw, longEnd, 34],
                    { steps: 15, width: 27.0, thickness: 17.0, taperStart: 0.95, taperEnd: 0.30, up: [0, 0, 1] },
                ),
                strand(
                    [side * 88 * fw, 52, 6],
                    [side * 108 * fw, -6, 18],
                    [side * 113 * fw, -82, 20],
                    [side * 100 * fw, longEnd - 24 * hairLength, 8],
                    { steps: 13, width: 22.0, thickness: 15.0, taperStart: 0.92, taperEnd: 0.26, up: [0, 0, 1] },
                ),
            );
        }
        const backLocks: SurfaceMesh[] = [];
        const backLockCount = 6;
        for (let index = 0; index < backLockCount; index += 1) {
            const t = index / (backLockCount - 1);
            const bias = t - 0.5;
            const xRoot = bias * 108 * fw;
            const xWave = bias * 150 * fw;
            const tipY = (-146 - 44 * Math.sin(t * Math.PI)) * hairLength;
            backLocks.push(
                strand(
                    [xRoot, 68, -96 - 10 * Math.cos(t * Math.PI)],
                    [xWave * 1.02, -6, -112 - 8 * Math.sin(t * Math.PI)],
                    [xWave * 1.14, -92 * hairLength, -106],
                    [xWave * 1.18, tipY, -94 - 8 * Math.cos(t * Math.PI)],
                    { steps: 13, width: 26 + 6 * Math.sin(t * Math.PI), thickness: 17, taperStart: 0.95, taperEnd: 0.16, up: [0, 0, 1] },
                ),
            );
        }

        // --- neck and bust ---------------------------------------------------
        let neck: SurfaceMesh | null = null;
        let bust: SurfaceMesh | null = null;
        if (withBust) {
            neck = tubeAlong(
                [
                    [0, -92 * chin, -8],
                    [0, -140, -10],
                    [0, -188, -14],
                ],
                [32, 29, 37],
                { sides: 16, aspect: 0.86, up: [0, 0, 1] },
            );
            const bustRows: V3[][] = [];
            const bustSpecs = [
                { y: -188, rx: 42, rz: 40, zc: -14 },
                { y: -202, rx: 78, rz: 48, zc: -13 },
                { y: -226, rx: 120, rz: 58, zc: -12 },
                { y: -260, rx: 134, rz: 66, zc: -11 },
                { y: -300, rx: 126, rz: 64, zc: -11 },
                { y: -330, rx: 92, rz: 56, zc: -12 },
            ];
            for (const spec of bustSpecs) {
                const ring: V3[] = [];
                for (let index = 0; index < 24; index += 1) {
                    const angle = (Math.PI * 2 * index) / 24;
                    const x = Math.sin(angle) * spec.rx * fw;
                    const front = Math.cos(angle);
                    const z = front * spec.rz + spec.zc;
                    ring.push([x, spec.y, z]);
                }
                bustRows.push(ring);
            }
            const raw = gridSurface(bustRows, true);
            const positions = [...raw.positions];
            const bottom = positions.length;
            positions.push([0, -330, -12]);
            const top = positions.length;
            positions.push([0, -188, -14]);
            const faces: number[][] = raw.faces.map((face) => [...face]);
            for (let column = 0; column < 24; column += 1) {
                const next = (column + 1) % 24;
                faces.push([bottom, next, column]);
                const base = (bustRows.length - 1) * 24;
                faces.push([top, base + column, base + next]);
            }
            bust = orientClosed({ positions, faces });
        }

        // --- assemble --------------------------------------------------------
        const commands: Command[] = [];
        const push = (name: string, mesh: SurfaceMesh): number => {
            const id = commands.filter((command) => command.kind === 'add-mesh').length;
            commands.push({ kind: 'add-mesh', name, positions: mesh.positions, faces: mesh.faces });
            commands.push({ kind: 'place', name, definition: id });
            return id;
        };
        push('face', headMesh);
        push('eye.L', eyeL);
        push('eye.R', eyeR);
        const irisLId = push('iris.L', irisL);
        const irisRId = push('iris.R', irisR);
        const pupilLId = push('pupil.L', pupilL);
        const pupilRId = push('pupil.R', pupilR);
        const lidLId = push('eyelid.L', lidL.mesh);
        const lidRId = push('eyelid.R', lidR.mesh);
        const lashLId = push('lash.L', lidL.lashMesh);
        const lashRId = push('lash.R', lidR.lashMesh);
        const browLId = push('brow.L', browL);
        const browRId = push('brow.R', browR);
        push('ear.L', earL);
        push('ear.R', earR);
        push('hair.cap', capMesh);
        push('hair.curtain', curtainMesh);
        fringe.forEach((mesh, index) => push(`hair.bang.${index}`, mesh));
        sideLocks.forEach((mesh, index) => push(`hair.side.${index}`, mesh));
        backLocks.forEach((mesh, index) => push(`hair.back.${index}`, mesh));
        if (neck && bust) {
            push('neck', neck);
            push('bust', bust);
        }
        if (smileOffsets.length > 0) commands.push({ kind: 'morph-add', definition: 0, morph: { name: 'smile', weight: 0, offsets: smileOffsets } });
        if (openOffsets.length > 0) commands.push({ kind: 'morph-add', definition: 0, morph: { name: 'mouth-open', weight: 0, offsets: openOffsets } });
        commands.push({ kind: 'morph-add', definition: lidLId, morph: { name: 'blink', weight: 0, offsets: lidL.blink } });
        commands.push({ kind: 'morph-add', definition: lidRId, morph: { name: 'blink', weight: 0, offsets: lidR.blink } });
        commands.push({ kind: 'morph-add', definition: lashLId, morph: { name: 'blink', weight: 0, offsets: lidL.lashBlink } });
        commands.push({ kind: 'morph-add', definition: lashRId, morph: { name: 'blink', weight: 0, offsets: lidR.lashBlink } });
        m.edit(commands);
        // Monochrome clay passes keep readable eye structure through two darker
        // gray slots: iris and ink for pupils, lashes and brows.
        const materialSlots = m.edit([
            { kind: 'add-material', name: 'iris-gray', color: '#666773' },
            { kind: 'add-material', name: 'ink-gray', color: '#2e2f36' },
        ]).results;
        const irisSlot = (materialSlots[0] as { slot: number }).slot;
        const inkSlot = (materialSlots[1] as { slot: number }).slot;
        const fullBounds = { kind: 'bounds' as const, min: [-500, -500, -500] as [number, number, number], max: [500, 500, 500] as [number, number, number] };
        const assignments: Command[] = [];
        for (const definition of [irisLId, irisRId]) assignments.push({ kind: 'assign-material', definition, by: fullBounds, slot: irisSlot });
        for (const definition of [pupilLId, pupilRId, lashLId, lashRId, browLId, browRId]) assignments.push({ kind: 'assign-material', definition, by: fullBounds, slot: inkSlot });
        m.edit(assignments);

        const hornLeftRotation = quatMultiply(axisAngle([0, 0, 1], -26), axisAngle([1, 0, 0], -18));
        const hornRightRotation = quatMultiply(axisAngle([0, 0, 1], 26), axisAngle([1, 0, 0], -18));
        const ports: Record<string, ModelPort> = {
            headCentre: { point: [0, 6, 0] },
            neck: { point: [0, -92 * chin, -8] },
            hairTop: { point: [0, 126, -6] },
            horn: { point: [52 * fw, 86, -6], rotation: hornLeftRotation },
            hornLeft: { point: [52 * fw, 86, -6], rotation: hornLeftRotation },
            hornRight: { point: [-52 * fw, 86, -8], rotation: hornRightRotation },
            earLeft: { point: [86 * fw, -8, -8] },
            earRight: { point: [-86 * fw, -8, -8] },
        };
        return { ports };
    },
});
