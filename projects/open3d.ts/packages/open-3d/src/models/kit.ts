/**
 * Shared procedural surface kit for reusable character model modules.
 *
 * Every helper returns positions and face loops in the module's local space;
 * closed meshes are oriented outward by signed volume so imported modules keep
 * consistent winding without per-shape guesswork.
 */

export type V3 = readonly [number, number, number];
export interface SurfaceMesh {
    readonly positions: readonly V3[];
    readonly faces: readonly (readonly number[])[];
}

export const v3 = {
    add: (a: V3, b: V3): V3 => [a[0] + b[0], a[1] + b[1], a[2] + b[2]],
    sub: (a: V3, b: V3): V3 => [a[0] - b[0], a[1] - b[1], a[2] - b[2]],
    scale: (a: V3, k: number): V3 => [a[0] * k, a[1] * k, a[2] * k],
    mix: (a: V3, b: V3, t: number): V3 => [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t],
    dot: (a: V3, b: V3): number => a[0] * b[0] + a[1] * b[1] + a[2] * b[2],
    cross: (a: V3, b: V3): V3 => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]],
    length: (a: V3): number => Math.hypot(a[0], a[1], a[2]),
    normalize: (a: V3): V3 => {
        const length = Math.hypot(a[0], a[1], a[2]) || 1;
        return [a[0] / length, a[1] / length, a[2] / length];
    },
};

/** Cubic Bezier point. */
export function bezier(p0: V3, p1: V3, p2: V3, p3: V3, t: number): V3 {
    const u = 1 - t;
    return [
        u * u * u * p0[0] + 3 * u * u * t * p1[0] + 3 * u * t * t * p2[0] + t * t * t * p3[0],
        u * u * u * p0[1] + 3 * u * u * t * p1[1] + 3 * u * t * t * p2[1] + t * t * t * p3[1],
        u * u * u * p0[2] + 3 * u * u * t * p1[2] + 3 * u * t * t * p2[2] + t * t * t * p3[2],
    ];
}

export function bezierTangent(p0: V3, p1: V3, p2: V3, p3: V3, t: number): V3 {
    const u = 1 - t;
    return v3.normalize([
        3 * u * u * (p1[0] - p0[0]) + 6 * u * t * (p2[0] - p1[0]) + 3 * t * t * (p3[0] - p2[0]),
        3 * u * u * (p1[1] - p0[1]) + 6 * u * t * (p2[1] - p1[1]) + 3 * t * t * (p3[1] - p2[1]),
        3 * u * u * (p1[2] - p0[2]) + 6 * u * t * (p2[2] - p1[2]) + 3 * t * t * (p3[2] - p2[2]),
    ]);
}

function signedVolume(positions: readonly V3[], faces: readonly (readonly number[])[]): number {
    let volume = 0;
    for (const face of faces) {
        for (let index = 1; index + 1 < face.length; index += 1) {
            const a = positions[face[0]!]!;
            const b = positions[face[index]!]!;
            const c = positions[face[index + 1]!]!;
            volume += v3.dot(a, v3.cross(b, c)) / 6;
        }
    }
    return volume;
}

/** Reverses faces of a closed mesh whose signed volume came out inward. */
export function orientClosed(mesh: SurfaceMesh): SurfaceMesh {
    if (signedVolume(mesh.positions, mesh.faces) >= 0) return mesh;
    return { positions: mesh.positions, faces: mesh.faces.map((face) => [...face].reverse()) };
}

/** A quad strip grid; `closedU` wraps the last column back to the first. */
export function gridSurface(rows: readonly (readonly V3[])[], closedU = false): SurfaceMesh {
    const rowCount = rows.length;
    const columns = rows[0]!.length;
    const positions: V3[] = [];
    for (const row of rows) {
        if (row.length !== columns) throw new RangeError('grid rows must have the same column count');
        positions.push(...row);
    }
    const faces: number[][] = [];
    const across = closedU ? columns : columns - 1;
    for (let row = 0; row + 1 < rowCount; row += 1) {
        for (let column = 0; column < across; column += 1) {
            const next = (column + 1) % columns;
            faces.push([
                row * columns + column,
                row * columns + next,
                (row + 1) * columns + next,
                (row + 1) * columns + column,
            ]);
        }
    }
    return { positions, faces };
}

export interface TubeOptions {
    readonly sides?: number;
    readonly aspect?: number;
    /** Reference up vector; the width axis is perpendicular to it and the tangent. */
    readonly up?: V3;
    readonly capStart?: boolean;
    readonly capEnd?: boolean;
}

/**
 * A closed tube along an arbitrary centreline with per-sample half-width and
 * optional flatness (`aspect` scales the second cross-section axis).
 */
export function tubeAlong(
    points: readonly V3[],
    halfWidths: readonly number[],
    options: TubeOptions = {},
): SurfaceMesh {
    const sides = options.sides ?? 8;
    const aspect = options.aspect ?? 1;
    const reference = options.up ?? [0, 0, 1];
    const count = points.length;
    if (count < 2 || halfWidths.length !== count) throw new RangeError('tube needs matching points and radii');
    const positions: V3[] = [];
    for (let index = 0; index < count; index += 1) {
        const previous = points[Math.max(0, index - 1)]!;
        const next = points[Math.min(count - 1, index + 1)]!;
        const tangent = v3.normalize(v3.sub(next, previous));
        let side = v3.cross(reference, tangent);
        if (v3.length(side) < 1e-5) side = [1, 0, 0];
        side = v3.normalize(side);
        const other = v3.normalize(v3.cross(tangent, side));
        const width = halfWidths[index]!;
        for (let around = 0; around < sides; around += 1) {
            const angle = (Math.PI * 2 * around) / sides;
            const offset = v3.add(
                v3.scale(side, Math.cos(angle) * width),
                v3.scale(other, Math.sin(angle) * width * aspect),
            );
            positions.push(v3.add(points[index]!, offset));
        }
    }
    const faces: number[][] = [];
    for (let index = 0; index + 1 < count; index += 1) {
        for (let around = 0; around < sides; around += 1) {
            const nextAround = (around + 1) % sides;
            faces.push([
                index * sides + around,
                index * sides + nextAround,
                (index + 1) * sides + nextAround,
                (index + 1) * sides + around,
            ]);
        }
    }
    if (options.capStart !== false) {
        const center = positions.length;
        positions.push(points[0]!);
        for (let around = 0; around < sides; around += 1) {
            faces.push([center, (around + 1) % sides, around]);
        }
    }
    if (options.capEnd !== false) {
        const center = positions.length;
        positions.push(points[count - 1]!);
        const base = (count - 1) * sides;
        for (let around = 0; around < sides; around += 1) {
            faces.push([center, base + around, base + ((around + 1) % sides)]);
        }
    }
    return orientClosed({ positions, faces });
}

/** A complete spheroid as a latitude/longitude quad grid with pole caps. */
export function ellipsoid(center: V3, rx: number, ry: number, rz: number, rows = 10, columns = 16): SurfaceMesh {
    const positions: V3[] = [];
    const ringRows: V3[][] = [];
    for (let row = 1; row < rows; row += 1) {
        const phi = (Math.PI * row) / rows;
        const y = Math.cos(phi);
        const radius = Math.sin(phi);
        const ring: V3[] = [];
        for (let column = 0; column < columns; column += 1) {
            const angle = (Math.PI * 2 * column) / columns;
            ring.push([center[0] + Math.sin(angle) * rx * radius, center[1] + y * ry, center[2] + Math.cos(angle) * rz * radius]);
        }
        ringRows.push(ring);
    }
    for (const ring of ringRows) positions.push(...ring);
    const top = positions.length;
    positions.push([center[0], center[1] + ry, center[2]]);
    const bottom = positions.length;
    positions.push([center[0], center[1] - ry, center[2]]);
    const faces: number[][] = [];
    for (let row = 0; row + 1 < ringRows.length; row += 1) {
        for (let column = 0; column < columns; column += 1) {
            const next = (column + 1) % columns;
            faces.push([
                row * columns + column,
                row * columns + next,
                (row + 1) * columns + next,
                (row + 1) * columns + column,
            ]);
        }
    }
    // Our latitude rows run top to bottom, so the first ring is the top pole circle.
    for (let column = 0; column < columns; column += 1) {
        const next = (column + 1) % columns;
        faces.push([top, column, next]);
        const base = (ringRows.length - 1) * columns;
        faces.push([bottom, base + next, base + column]);
    }
    return orientClosed({ positions, faces });
}

/**
 * A curved, tapered ribbon strand: useful for hair locks, lashes and cloth
 * strips. Cross-sections are flattened tubes along a cubic Bezier centreline.
 */
export function strand(
    p0: V3,
    p1: V3,
    p2: V3,
    p3: V3,
    resources: {
        readonly steps: number;
        readonly width: number;
        readonly thickness: number;
        readonly taperStart?: number;
        readonly taperEnd?: number;
        readonly up?: V3;
        readonly twist?: number;
    },
): SurfaceMesh {
    const points: V3[] = [];
    const radii: number[] = [];
    for (let step = 0; step <= resources.steps; step += 1) {
        const t = step / resources.steps;
        points.push(bezier(p0, p1, p2, p3, t));
        const start = resources.taperStart ?? 0.85;
        const end = resources.taperEnd ?? 0.04;
        const eased = t * t * (3 - 2 * t);
        radii.push(resources.width * (start + (end - start) * eased));
    }
    return tubeAlong(points, radii, { sides: 8, aspect: resources.thickness / resources.width, up: resources.up ?? [1, 0, 0] });
}

/** Rotates XY points around the Z axis and mirrors X for the right side. */
export function mirrorX(points: readonly V3[]): V3[] {
    return points.map(([x, y, z]) => [-x, y, z]);
}
