import { Project, type Command, type Quaternion, type Vec3 } from '@wae/open-3d';

export interface BlockoutOptions {
    heightMm?: number;
    wingReach?: number;
    chestOffsetMm?: Vec3;
    pelvisOffsetMm?: Vec3;
}

const add = (a: Vec3, b: Vec3): Vec3 => [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
const sub = (a: Vec3, b: Vec3): Vec3 => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];

function alongY(a: Vec3, b: Vec3): { length: number; rotation: Quaternion } {
    const [dx, dy, dz] = sub(b, a);
    const length = Math.hypot(dx, dy, dz);
    const radial = Math.hypot(dx, dz);
    if (radial < 1e-8) return { length, rotation: dy < 0 ? [1, 0, 0, 0] : [0, 0, 0, 1] };
    const half = Math.atan2(radial, dy) / 2;
    const factor = Math.sin(half) / radial;
    return { length, rotation: [dz * factor, 0, -dx * factor, Math.cos(half)] };
}

/** C0/C1 study in mm: +Y up, +Z forward, +X character left. */
export function buildBlockout(options: BlockoutOptions = {}) {
    const height = options.heightMm ?? 1650;
    const reach = options.wingReach ?? 1;
    if (!Number.isFinite(height) || height <= 0 || !Number.isFinite(reach) || reach <= 0) {
        throw new RangeError('heightMm and wingReach must be positive and finite');
    }
    const mm = (v: Vec3): Vec3 => [v[0] * height, v[1] * height, v[2] * height];
    const chest = add(mm([0, .75, 0]), options.chestOffsetMm ?? [0, 0, 0]);
    const pelvis = add(mm([0, .545, 0]), options.pelvisOffsetMm ?? [0, 0, 0]);
    const joints: Record<string, Vec3> = { chest, pelvis };
    const boxes = new Map<string, { size: Vec3; translation: Vec3; rotation?: Quaternion; pivot?: Vec3 }>();
    const connections: { part: string; joint: string; local: Vec3 }[] = [];
    const joint = (name: string, point: Vec3) => { joints[name] = point; };
    const box = (name: string, center: Vec3, size: Vec3) => boxes.set(name, { size: mm(size), translation: center });
    const segment = (name: string, from: string, to: string, width: number, depth = width) => {
        const base = joints[from]!;
        const { length, rotation } = alongY(base, joints[to]!);
        const pivot: Vec3 = [0, -length / 2, 0];
        boxes.set(name, { size: [width * height, length + 2, depth * height], translation: sub(base, pivot), rotation, pivot });
        connections.push({ part: name, joint: from, local: pivot }, { part: name, joint: to, local: [0, length / 2, 0] });
    };
    const onChest = (v: Vec3) => add(chest, mm(v));
    const onPelvis = (v: Vec3) => add(pelvis, mm(v));
    box('chest', chest, [.202, .155, .122]);
    box('pelvis', pelvis, [.18, .135, .123]);
    joint('waist.low', onPelvis([0, .052, 0]));
    joint('waist.high', onChest([0, -.063, 0]));
    segment('waist', 'waist.low', 'waist.high', .13, .091);
    box('neck', onChest([0, .09, .011]), [.057, .076, .063]);
    box('cranium', onChest([0, .184, .015]), [.122, .132, .128]);
    box('jaw', onChest([0, .126, .039]), [.088, .062, .085]);
    for (const [side, sign] of [['L', 1], ['R', -1]] as const) {
        const c = (x: number, y: number, z: number) => onChest([sign * x, y, z]);
        const h = (x: number, y: number, z: number) => onPelvis([sign * x, y, z]);
        const j = (name: string, point: Vec3) => joint(name + '.' + side, point);
        const s = (part: string, a: string, b: string, w: number, d?: number) => segment(part + '.' + side, a + '.' + side, b + '.' + side, w, d);
        j('shoulder', c(.093, .045, .004)); j('elbow', c(.154, -.103, -.008));
        j('wrist', c(.218, -.235, .018)); j('hand.tip', c(.245, -.284, .039));
        s('upper-arm', 'shoulder', 'elbow', .048); s('forearm', 'elbow', 'wrist', .036); s('hand', 'wrist', 'hand.tip', .033, .023);
        j('hip', h(.052, -.029, .004)); j('knee', h(.064, -.275, .032)); j('ankle', h(.078, -.495, -.001));
        s('thigh', 'hip', 'knee', .073, .08); s('shin', 'knee', 'ankle', .048, .055);
        box('foot.' + side, h(.078, -.521, .035), [.051, .048, .106]);
        j('wing.root', c(.075, .032, -.055));
        j('wing.fold', c(.075 + .10 * reach, .013, -.119));
        j('wing.wrist', c(.075 + .132 * reach, .092, -.131));
        s('wing.upper', 'wing.root', 'wing.fold', .037); s('wing.fore', 'wing.fold', 'wing.wrist', .027);
        for (const [index, x, y, z] of [[1, .315, -.134, -.16], [2, .25, -.085, -.175], [3, .187, -.075, -.198]] as const) {
            const tip = 'wing.tip' + index;
            j(tip, c(.075 + x * reach, y, z)); s('wing.ray' + index, 'wing.wrist', tip, .014);
        }
        j('horn.root', c(.05, .203, .002)); j('horn.bend', c(.073, .254, -.009));
        j('horn.tip', c(.06, .297, -.02));
        s('horn.base', 'horn.root', 'horn.bend', .033); s('horn.point', 'horn.bend', 'horn.tip', .017);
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

    const project = Project.create();
    const parts = [...boxes];
    const defs = project.edit(parts.map(([name, { size }]): Command => ({ kind: 'add-boxy', name, size })));
    project.edit(parts.map(([name, { translation, rotation, pivot }], i): Command => ({
        kind: 'place', name, definition: defs.changed.definitions[i]!, transform: { translation, rotation, pivot },
    })));
    return { project, joints, connections };
}
