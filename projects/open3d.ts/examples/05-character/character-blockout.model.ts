import { Project, type Command, type DocumentVertex, type JointDeclaration, type Quaternion, type Vec3, type VertexOffset } from '@wae/open-3d';

export interface BlockoutOptions {
    heightMm?: number;
    wingReach?: number;
    chestOffsetMm?: Vec3;
    pelvisOffsetMm?: Vec3;
    /** Widens or narrows the middle chest ring; nothing else may move. */
    chestSection?: number;
}

const add = (a: Vec3, b: Vec3): Vec3 => [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
const sub = (a: Vec3, b: Vec3): Vec3 => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
const mix = (a: Vec3, b: Vec3, t: number): Vec3 => [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t];

function alongY(a: Vec3, b: Vec3): { length: number; rotation: Quaternion } {
    const [dx, dy, dz] = sub(b, a);
    const length = Math.hypot(dx, dy, dz);
    const radial = Math.hypot(dx, dz);
    if (radial < 1e-8) return { length, rotation: dy < 0 ? [1, 0, 0, 0] : [0, 0, 0, 1] };
    const half = Math.atan2(radial, dy) / 2;
    const factor = Math.sin(half) / radial;
    return { length, rotation: [dz * factor, 0, -dx * factor, Math.cos(half)] };
}

/**
 * A closed eight-corner ring in the XZ plane.
 *
 * The corner order is the one a loft needs for its bands to face outwards: the
 * same order a box's top face uses, walked from -X towards -Z.
 */
function ring(centre: Vec3, halfWidth: number, halfDepth: number): Vec3[] {
    const points: Vec3[] = [];
    for (let index = 0; index < 8; index += 1) {
        const angle = (Math.PI / 4) * index;
        points.push([centre[0] + Math.cos(angle) * halfWidth, centre[1], centre[2] - Math.sin(angle) * halfDepth]);
    }
    return points;
}

/** The same corner order as a two-dimensional outline a sweep turns into rings. */
function outline(radius: number): [number, number][] {
    const points: [number, number][] = [];
    for (let index = 0; index < 8; index += 1) {
        const angle = (Math.PI / 4) * index;
        points.push([Math.cos(angle) * radius, -Math.sin(angle) * radius]);
    }
    return points;
}

interface Part {
    readonly name: string;
    readonly command: Command;
    readonly transform: { translation: Vec3; rotation?: Quaternion; pivot?: Vec3 };
}

/** The bones a side suffix applies to; the spine, neck, head and tail have none. */
const SIDED_BONES = new Set(['upper-arm', 'forearm', 'hand', 'thigh', 'shin', 'wing-upper', 'wing-fore', 'wing-hand']);

/** The parts one bone carries when a blockout is bound rigidly, one part per bone. */
const CARRIED_BY: Record<string, string> = {
    chest: 'spine',
    pelvis: 'root',
    waist: 'spine',
    neck: 'neck',
    cranium: 'head',
    jaw: 'head',
    horn: 'head',
    eye: 'head',
    eyelid: 'head',
    'upper-arm': 'upper-arm',
    forearm: 'forearm',
    hand: 'hand',
    thigh: 'thigh',
    shin: 'shin',
    foot: 'shin',
    'wing.upper': 'wing-upper',
    'wing.fore': 'wing-fore',
    'wing.membrane': 'wing-upper',
    'wing.ray1': 'wing-hand',
    'wing.ray2': 'wing-hand',
    'wing.ray3': 'wing-hand',
};

/**
 * Which bone carries a named part.
 *
 * A blockout binds one part to one bone with weight 1, so the mapping is the
 * authoring statement of which limb a part belongs to, not a guess from
 * geometry. Every name it answers must exist in `bones`.
 */
export function boneFor(part: string): string {
    const side = part.endsWith('.L') || part.endsWith('.R') ? part.slice(-2) : '';
    const stem = side ? part.slice(0, -2) : part;
    if (stem.startsWith('tail.link')) return 'tail-' + stem.slice('tail.link'.length);
    const bone = CARRIED_BY[stem];
    if (!bone) throw new RangeError(`no bone carries the part \`${part}\``);
    return SIDED_BONES.has(bone) ? bone + side : bone;
}

/** Default body height of the proportion study, in millimetres. */
export const DEFAULT_HEIGHT_MM = 1650;

/** How far the jaw turns about its hinge when the shape key is at weight one. */
export const JAW_OPEN_DEGREES = 14;

/**
 * The transverse hinge the lower jaw turns about.
 *
 * The point is in the jaw's own local space: level with its upper ring and level
 * with that ring's back edge, which is the seam the cranium hides. A real jaw
 * pivots just in front of the ears, so the chin swings on a long radius instead
 * of sliding straight down.
 */
export function jawHinge(options: BlockoutOptions = {}): Vec3 {
    const height = options.heightMm ?? DEFAULT_HEIGHT_MM;
    return [0, .031 * height, -.0425 * height];
}

/**
 * Shape-key offsets that open the mouth.
 *
 * The jaw is one closed tube bound to the head, so a shape key is all it takes:
 * every vertex turns about the same transverse hinge, which leaves the hinge
 * line itself where it is and carries the chin down and back. The offsets are
 * local millimetres, the space the cage lives in, so a weight of one means the
 * whole turn and a weight of nought means the untouched cage.
 */
export function openJaw(vertices: readonly DocumentVertex[], options: BlockoutOptions & { degrees?: number } = {}): VertexOffset[] {
    const degrees = options.degrees ?? JAW_OPEN_DEGREES;
    if (!Number.isFinite(degrees) || Math.abs(degrees) > 45) {
        throw new RangeError('the jaw turns by at most 45 degrees');
    }
    const hinge = jawHinge(options);
    const radians = (degrees * Math.PI) / 180;
    const cos = Math.cos(radians);
    const sin = Math.sin(radians);
    return vertices.map((vertex) => {
        const [x, y, z] = sub(vertex.position, hinge);
        // A positive turn about +X sends +Z down and +Y back, so the chin drops
        // while the hinge line holds its height.
        const turned: Vec3 = [x, y * cos - z * sin, y * sin + z * cos];
        return { vertex: vertex.id, offset: sub(add(turned, hinge), vertex.position) };
    });
}

/** C0/C1 study in mm: +Y up, +Z forward, +X character left. */
export function buildBlockout(options: BlockoutOptions = {}) {
    const height = options.heightMm ?? DEFAULT_HEIGHT_MM;
    const reach = options.wingReach ?? 1;
    const section = options.chestSection ?? 1;
    if (!Number.isFinite(height) || height <= 0 || !Number.isFinite(reach) || reach <= 0) {
        throw new RangeError('heightMm and wingReach must be positive and finite');
    }
    if (!Number.isFinite(section) || section <= 0) {
        throw new RangeError('chestSection must be positive and finite');
    }
    const mm = (v: Vec3): Vec3 => [v[0] * height, v[1] * height, v[2] * height];
    const chest = add(mm([0, .75, 0]), options.chestOffsetMm ?? [0, 0, 0]);
    const pelvis = add(mm([0, .545, 0]), options.pelvisOffsetMm ?? [0, 0, 0]);
    const joints: Record<string, Vec3> = { chest, pelvis };
    const parts: Part[] = [];
    const connections: { part: string; joint: string; local: Vec3 }[] = [];
    const joint = (name: string, point: Vec3) => { joints[name] = point; };
    /** A tube along a bone: two rings, the far one narrower by `taper`. */
    const segment = (name: string, from: string, to: string, width: number, depth = width, taper = 0.88) => {
        const base = joints[from]!;
        const { length, rotation } = alongY(base, joints[to]!);
        const pivot: Vec3 = [0, -length / 2, 0];
        const half = length / 2 + 1;
        const sections = [
            ring([0, -half, 0], width * height * 0.5, depth * height * 0.5),
            ring([0, half, 0], width * height * 0.5 * taper, depth * height * 0.5 * taper),
        ];
        parts.push({
            name,
            command: { kind: 'loft', name, sections, closedProfile: true, capEnds: true },
            transform: { translation: sub(base, pivot), rotation, pivot },
        });
        connections.push({ part: name, joint: from, local: pivot }, { part: name, joint: to, local: [0, length / 2, 0] });
    };
    /** A loft whose sections are given in world millimetres and placed at `at`. */
    const loft = (name: string, sections: readonly (readonly Vec3[])[], at: Vec3, open = false) => {
        parts.push({
            name,
            command: {
                kind: 'loft',
                name,
                sections: sections.map((section) => section.map((point) => sub(point, at))),
                closedProfile: !open,
                capEnds: !open,
            },
            transform: { translation: at },
        });
    };
    /** A swept outline; `path` is in world millimetres and placed at its first point. */
    const swept = (name: string, path: readonly Vec3[], radius: number, scales: readonly number[]) => {
        const origin = path[0]!;
        parts.push({
            name,
            command: {
                kind: 'sweep',
                name,
                path: path.map((point) => sub(point, origin)),
                profile: outline(radius),
                up: [0, 0, 1],
                scales,
            },
            transform: { translation: origin },
        });
    };
    /** A flat octagonal plate facing `normal`, centred at `centre`. */
    const plate = (name: string, centre: Vec3, radius: number, thickness: number, normal: Vec3) => {
        // Turn +Z onto the face normal, so a plate on a curved head hugs it
        // instead of floating beside the silhouette.
        const length = Math.hypot(normal[0], normal[1], normal[2]) || 1;
        const n: Vec3 = [normal[0] / length, normal[1] / length, normal[2] / length];
        const half = Math.acos(Math.max(-1, Math.min(1, n[2]))) / 2;
        const axis: Vec3 = [-n[1], n[0], 0];
        const axisLength = Math.hypot(axis[0], axis[1], axis[2]);
        const rotation: Quaternion = axisLength < 1e-8
            ? (n[2] >= 0 ? [0, 0, 0, 1] : [0, 1, 0, 0])
            : [axis[0] / axisLength * Math.sin(half), axis[1] / axisLength * Math.sin(half), 0, Math.cos(half)];
        parts.push({
            name,
            command: {
                kind: 'sweep',
                name,
                path: [[0, 0, -thickness], [0, 0, thickness]],
                profile: outline(radius),
                up: [0, 1, 0],
                scales: [1, 1],
            },
            transform: { translation: centre, rotation },
        });
    };
    const onChest = (v: Vec3) => add(chest, mm(v));
    const onPelvis = (v: Vec3) => add(pelvis, mm(v));
    const waistLow = onPelvis([0, .052, 0]);
    const waistHigh = onChest([0, -.063, 0]);
    joint('waist.low', waistLow);
    joint('waist.high', waistHigh);
    // The trunk is three rings rather than a box: the chest widens at the
    // shoulders and the pelvis narrows into the waist, so the silhouette of the
    // side view is a shape rather than two stacked cuboids.
    loft('chest', [
        ring(onChest([0, -.063, 0]), .070 * height, .048 * height),
        ring(onChest([0, .005, 0]), .101 * height * section, .061 * height * section),
        ring(onChest([0, .0775, 0]), .088 * height, .052 * height),
    ], chest);
    loft('pelvis', [
        ring(onPelvis([0, -.0675, 0]), .075 * height, .052 * height),
        ring(onPelvis([0, 0, 0]), .090 * height, .0615 * height),
        ring(onPelvis([0, .052, 0]), .072 * height, .048 * height),
    ], pelvis);
    loft('waist', [ring(waistLow, .066 * height, .046 * height), ring(waistHigh, .062 * height, .044 * height)], waistLow);
    const neckBase = onChest([0, .052, .011]);
    loft('neck', [ring(neckBase, .0305 * height, .0335 * height), ring(onChest([0, .128, .011]), .0265 * height, .0295 * height)], neckBase);
    loft('cranium', [
        ring(onChest([0, .118, .015]), .056 * height, .058 * height),
        ring(onChest([0, .184, .015]), .061 * height, .064 * height),
        ring(onChest([0, .250, .015]), .050 * height, .052 * height),
    ], onChest([0, .184, .015]));
    loft('jaw', [
        ring(onChest([0, .095, .039]), .040 * height, .0405 * height),
        ring(onChest([0, .157, .039]), .044 * height, .0425 * height),
    ], onChest([0, .126, .039]));
    for (const [side, sign] of [['L', 1], ['R', -1]] as const) {
        const c = (x: number, y: number, z: number) => onChest([sign * x, y, z]);
        const h = (x: number, y: number, z: number) => onPelvis([sign * x, y, z]);
        const j = (name: string, point: Vec3) => joint(name + '.' + side, point);
        // The eye is a small patch proud of the face and the lid is its own part
        // just above it, so a blink keys only the lid and leaves the eye still.
        const headCentre = c(0, .184, .015);
        const eye = c(.030, .184, .079);
        const outward = sub(eye, headCentre);
        plate('eye.' + side, eye, .013 * height, .002 * height, outward);
        const lid = add(add(eye, [0, .022 * height, 0]), [outward[0] * 0.05, outward[1] * 0.05, outward[2] * 0.05]);
        plate('eyelid.' + side, lid, .015 * height, .002 * height, outward);
        const s = (part: string, a: string, b: string, w: number, d?: number) => segment(part + '.' + side, a + '.' + side, b + '.' + side, w, d);
        j('shoulder', c(.093, .045, .004)); j('elbow', c(.154, -.103, -.008));
        j('wrist', c(.218, -.235, .018)); j('hand.tip', c(.245, -.284, .039));
        s('upper-arm', 'shoulder', 'elbow', .048); s('forearm', 'elbow', 'wrist', .036); s('hand', 'wrist', 'hand.tip', .033, .023);
        j('hip', h(.052, -.029, .004)); j('knee', h(.064, -.275, .032)); j('ankle', h(.078, -.495, -.001));
        s('thigh', 'hip', 'knee', .073, .08); s('shin', 'knee', 'ankle', .048, .055);
        const foot = h(.078, -.521, .035);
        loft('foot.' + side, [
            ring(add(foot, [0, -.024 * height, 0]), .0255 * height, .053 * height),
            ring(add(foot, [0, .024 * height, 0]), .0255 * height, .053 * height),
        ], foot);
        j('wing.root', c(.075, .032, -.055));
        j('wing.fold', c(.075 + .10 * reach, .013, -.119));
        j('wing.wrist', c(.075 + .132 * reach, .092, -.131));
        s('wing.upper', 'wing.root', 'wing.fold', .037); s('wing.fore', 'wing.fold', 'wing.wrist', .027);
        for (const [index, x, y, z] of [[1, .315, -.134, -.16], [2, .25, -.085, -.175], [3, .187, -.075, -.198]] as const) {
            const tip = 'wing.tip' + index;
            j(tip, c(.075 + x * reach, y, z)); s('wing.ray' + index, 'wing.wrist', tip, .014);
        }
        // The membrane is an open sheet: its leading edge follows the arm and its
        // trailing edge hangs behind the wing, so it keeps a real boundary and is
        // never capped into a tube.
        const root = joints['wing.root.' + side]!;
        const fold = joints['wing.fold.' + side]!;
        const wrist = joints['wing.wrist.' + side]!;
        const tip = joints['wing.tip1.' + side]!;
        const leading = [root, fold, wrist, tip];
        const trailing = [
            add(root, mm([0, -.10, -.06])),
            add(fold, mm([0, -.05, -.09])),
            add(wrist, mm([0, -.05, -.09])),
            add(tip, mm([0, -.06, -.09])),
        ];
        const sections = leading.map((point, index) => {
            const back = trailing[index]!;
            return [point, add(mix(point, back, 0.5), mm([0, -.01, -.015])), back];
        });
        loft('wing.membrane.' + side, sections, root, true);
        connections.push(
            { part: 'wing.membrane.' + side, joint: 'wing.root.' + side, local: [0, 0, 0] },
            { part: 'wing.membrane.' + side, joint: 'wing.fold.' + side, local: sub(fold, root) },
            { part: 'wing.membrane.' + side, joint: 'wing.wrist.' + side, local: sub(wrist, root) },
        );
        j('horn.root', c(.05, .203, .002)); j('horn.bend', c(.073, .254, -.009));
        j('horn.tip', c(.06, .297, -.02));
        // One swept horn tapering to a point replaces the two stacked boxes, so
        // the bend reads as a curve instead of a step.
        swept('horn.' + side, [joints['horn.root.' + side]!, joints['horn.bend.' + side]!, joints['horn.tip.' + side]!], .015 * height, [1, .62, .14]);
        connections.push(
            { part: 'horn.' + side, joint: 'horn.root.' + side, local: [0, 0, 0] },
            { part: 'horn.' + side, joint: 'horn.tip.' + side, local: sub(joints['horn.tip.' + side]!, joints['horn.root.' + side]!) },
        );
    }
    const tail: readonly Vec3[] = [
        [0, -.011, -.055], [.006, -.026, -.137], [.03, -.07, -.215], [.066, -.127, -.274],
        [.112, -.198, -.31], [.165, -.271, -.314], [.218, -.327, -.293], [.267, -.355, -.257],
        [.313, -.356, -.214], [.349, -.334, -.179], [.367, -.304, -.153], [.365, -.279, -.14],
    ];
    tail.forEach((point, i) => joint(i === 0 ? 'tail.root' : 'tail.' + i, onPelvis(point)));
    tail.slice(1).forEach((_, i) => {
        segment('tail.link' + (i + 1), i === 0 ? 'tail.root' : 'tail.' + i, 'tail.' + (i + 1), .115 - .010 * i);
    });

    // A rig over the same joints: one bone per declared link. A pose can then be
    // checked against the blockout it would deform without touching the mesh.
    //
    // The hips are their own bone so the legs and the tail hang off the pelvis
    // rather than the spine: turning the chest must not drag the tail root, and
    // raising an arm must not move a wing.
    const bones: JointDeclaration[] = [
        { name: 'root', head: pelvis, tail: waistLow, up: [0, 0, 1] },
        { name: 'spine', parent: 'root', head: waistLow, tail: chest, up: [0, 0, 1] },
        { name: 'neck', parent: 'spine', head: chest, tail: onChest([0, .118, .015]), up: [0, 0, 1] },
        { name: 'head', parent: 'neck', head: onChest([0, .118, .015]), tail: onChest([0, .250, .015]), up: [0, 0, 1] },
    ];
    const bone = (name: string, from: string, to: string, parent: string, up: Vec3 = [0, 0, 1]): JointDeclaration => ({
        name, parent, head: joints[from]!, tail: joints[to]!, up,
    });
    for (const side of ['L', 'R'] as const) {
        bones.push(
            bone('upper-arm.' + side, 'shoulder.' + side, 'elbow.' + side, 'spine'),
            bone('forearm.' + side, 'elbow.' + side, 'wrist.' + side, 'upper-arm.' + side),
            bone('hand.' + side, 'wrist.' + side, 'hand.tip.' + side, 'forearm.' + side),
            bone('thigh.' + side, 'hip.' + side, 'knee.' + side, 'root'),
            bone('shin.' + side, 'knee.' + side, 'ankle.' + side, 'thigh.' + side),
            bone('wing-upper.' + side, 'wing.root.' + side, 'wing.fold.' + side, 'spine'),
            bone('wing-fore.' + side, 'wing.fold.' + side, 'wing.wrist.' + side, 'wing-upper.' + side),
            bone('wing-hand.' + side, 'wing.wrist.' + side, 'wing.tip1.' + side, 'wing-fore.' + side),
        );
    }
    // The tail bones lie along -Z, so their up hint is +Y rather than +Z.
    for (let index = 1; index <= 11; index += 1) {
        bones.push(bone('tail-' + index, index === 1 ? 'tail.root' : 'tail.' + (index - 1), 'tail.' + index, index === 1 ? 'root' : 'tail-' + (index - 1), [0, 1, 0]));
    }

    const project = Project.create();
    const defs = project.edit(parts.map((part) => part.command));
    project.edit(parts.map((part, index): Command => ({
        kind: 'place', name: part.name, definition: defs.changed.definitions[index]!, transform: part.transform,
    })));
    return { project, joints, connections, bones };
}
