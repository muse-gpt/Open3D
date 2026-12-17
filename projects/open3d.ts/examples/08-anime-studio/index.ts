import assert from 'node:assert/strict';
import { mkdirSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { AnimeHairBob, AnimeHairLong, AnimeScenePresetValley, AnimeSoftHead, AnimeStudioScene, AnimeValleyScene, applyPreset, build, Project, type RenderCamera, type RenderImage, type RenderOptions, type RenderPass, type Vec3 } from '@wae/open-3d';

/**
 * 08-anime-studio: one reusable anime character presented as a studio piece.
 *
 * The head module already carries the face, eyes, lashes, brows, ears, layered
 * hair, neck and shoulder bust. This example adds the lower dress, arms, shoes,
 * a small skeleton and two stored clips: an eight second breathing idle and a
 * separate blink so the two never share a phase. Two replaceable environments
 * (neutral studio and an original valley) are built as derived documents, so
 * the saved character asset never carries scene geometry.
 */

const ring = (y: number, rx: number, rz: number, zc = 0, count = 24): Vec3[] =>
    Array.from({ length: count }, (_, index) => {
        const angle = (Math.PI * 2 * index) / count;
        return [Math.sin(angle) * rx, y, Math.cos(angle) * rz + zc] as Vec3;
    });

const circle = (radius: number, count = 16): [number, number][] =>
    Array.from({ length: count }, (_, index) => {
        const angle = (Math.PI * 2 * index) / count;
        return [Math.sin(angle) * radius, Math.cos(angle) * radius];
    });

const distance = (a: Vec3, b: Vec3) => Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]);

function sample(options: {
    faceWidth?: number;
    chinLength?: number;
    eyeSize?: number;
    hairLength?: number;
    eyeSpacing?: number;
    eyeCornerTilt?: number;
    browHeight?: number;
    mouthCorner?: number;
    irisColor?: string;
    hairStyle?: 'long' | 'bob';
} = {}) {
    const project = Project.create();
    const head = project.model.place(AnimeSoftHead, {
        key: 'head',
        params: {
            faceWidth: options.faceWidth ?? 1,
            chinLength: options.chinLength ?? 1,
            eyeSize: options.eyeSize ?? 1,
            hairLength: options.hairLength ?? 1,
            eyeSpacing: options.eyeSpacing ?? 1,
            eyeCornerTilt: options.eyeCornerTilt ?? 0,
            browHeight: options.browHeight ?? 0,
            mouthCorner: options.mouthCorner ?? 1,
            irisColor: options.irisColor ?? '#666773',
            include: 1,
            withHair: 0,
        },
    });
    assert.equal(head.path, 'head');
    const hairDefinition = options.hairStyle === 'bob' ? AnimeHairBob : AnimeHairLong;
    project.model.place(hairDefinition, {
        key: 'hair',
        params: options.hairLength === undefined ? {} : { hairLength: options.hairLength },
    });
    return project;
}

const out = resolve(process.argv[2] ?? 'out');
mkdirSync(out, { recursive: true });

interface ArtifactRecord {
    readonly file: string;
    readonly kind: 'render' | 'export' | 'project';
    readonly branch: string;
    readonly revision?: number;
    readonly pass?: RenderPass;
    readonly width?: number;
    readonly height?: number;
    readonly coveredPixels?: number;
    readonly camera?: RenderCamera;
    readonly action?: string | null;
    readonly frame?: number | null;
    readonly options?: Readonly<Record<string, unknown>>;
}
const artifacts: ArtifactRecord[] = [];
function saveImage(file: string, image: RenderImage, pass: RenderPass, branch: string, options: RenderOptions, action: string | null = null, frame: number | null = null): void {
    writeFileSync(resolve(out, file), image.png(pass));
    artifacts.push({
        file,
        kind: 'render',
        branch,
        revision: image.revision,
        pass,
        width: image.width,
        height: image.height,
        coveredPixels: image.coveredPixels,
        camera: options.camera,
        action,
        frame,
        options: {
            passes: options.passes ?? ['clay'],
            ...(options.clip ? { clip: options.clip } : {}),
            ...(options.shade ? { shade: options.shade } : {}),
        },
    });
}

// --- character ------------------------------------------------------------
const project = sample();
let doc = project.current();
const summary = doc.summary();
assert.equal(doc.check().ok, true, 'the head module alone is healthy');
const previewOf = (name: string) => {
    const preview = summary.previews.find((entry) => entry.name === name);
    assert.ok(preview, `preview ${name}`);
    return preview;
};

const dressCommit = doc.edit([{
    kind: 'loft',
    name: 'dress',
    sections: [
        ring(-300, 132, 70, -8),
        ring(-420, 112, 64, -8),
        ring(-520, 94, 58, -6),
        ring(-700, 120, 74, -4),
        ring(-960, 152, 94, -2),
        ring(-1250, 182, 112, 0),
        ring(-1400, 204, 126, 0),
    ],
    closedProfile: true,
    capEnds: true,
}]);
const dressDefinition = (dressCommit.results[0] as { definition: number }).definition;
doc = dressCommit.document.edit([{ kind: 'place', name: 'dress', definition: dressDefinition }]).document;

const arm = (side: 'L' | 'R') => {
    const sign = side === 'L' ? 1 : -1;
    return {
        kind: 'sweep' as const,
        name: `arm.${side}`,
        path: [
            [sign * 128, -300, -8],
            [sign * 152, -520, -4],
            [sign * 164, -760, 2],
            [sign * 170, -1000, 8],
            [sign * 172, -1090, 12],
        ] as Vec3[],
        profile: circle(1),
        scales: [44, 38, 33, 28, 25],
        capEnds: true,
    };
};
const armCommit = doc.edit([arm('L'), arm('R')]);
const armDefinition = (side: 'L' | 'R') => (armCommit.results[side === 'L' ? 0 : 1] as { definition: number }).definition;
const arms = armCommit.document.edit([
    { kind: 'place', name: 'arm.L', definition: armDefinition('L') },
    { kind: 'place', name: 'arm.R', definition: armDefinition('R') },
]).document;

const sleeve = (side: 'L' | 'R') => {
    const sign = side === 'L' ? 1 : -1;
    return {
        kind: 'sweep' as const,
        name: `sleeve.${side}`,
        path: [
            [sign * 132, -296, -8],
            [sign * 158, -520, -4],
            [sign * 170, -760, 2],
            [sign * 176, -1000, 8],
            [sign * 178, -1070, 12],
        ] as Vec3[],
        profile: circle(1),
        scales: [54, 49, 45, 41, 37],
        capEnds: true,
    };
};
const sleeveCommit = arms.edit([sleeve('L'), sleeve('R')]);
const sleeveDefinition = (side: 'L' | 'R') => (sleeveCommit.results[side === 'L' ? 0 : 1] as { definition: number }).definition;
const sleeved = sleeveCommit.document.edit([
    { kind: 'place', name: 'sleeve.L', definition: sleeveDefinition('L') },
    { kind: 'place', name: 'sleeve.R', definition: sleeveDefinition('R') },
]).document;

const collarCommit = sleeved.edit([{
    kind: 'loft',
    name: 'collar',
    sections: [ring(-190, 50, 42, -6), ring(-222, 62, 50, -8), ring(-262, 82, 58, -10)],
    closedProfile: true,
    capEnds: true,
}]);
const collarDefinition = (collarCommit.results[0] as { definition: number }).definition;
doc = collarCommit.document.edit([{ kind: 'place', name: 'collar', definition: collarDefinition }]).document;

const handLoft = (side: 'L' | 'R') => {
    const sign = side === 'L' ? 1 : -1;
    return {
        kind: 'loft' as const,
        name: `hand.${side}`,
        sections: [
            ring(-1070, 26, 21, 12),
            ring(-1110, 34, 26, 14),
            ring(-1160, 33, 25, 15),
            ring(-1195, 20, 16, 16),
        ].map((section) => section.map((point) => [point[0] + sign * 176, point[1], point[2]] as Vec3)),
        closedProfile: true,
        capEnds: true,
    };
};
const handCommit = doc.edit([handLoft('L'), handLoft('R')]);
const handDefinition = (side: 'L' | 'R') => (handCommit.results[side === 'L' ? 0 : 1] as { definition: number }).definition;
const handed = handCommit.document.edit([
    { kind: 'place', name: 'hand.L', definition: handDefinition('L') },
    { kind: 'place', name: 'hand.R', definition: handDefinition('R') },
]).document;
const boxy = (source: typeof handed, name: string, size: Vec3, at: Vec3) => {
    const added = source.edit([{ kind: 'add-boxy', name, size }]);
    const definition = (added.results[0] as { definition: number }).definition;
    return { document: added.document.edit([{ kind: 'place', name, definition, transform: { translation: at } }]).document, definition };
};
const shoeL = boxy(handed, 'shoe.L', [96, 54, 170], [52, -1420, 26]);
const shoeR = boxy(shoeL.document, 'shoe.R', [96, 54, 170], [-52, -1420, 26]);
doc = shoeR.document;

// Two authored colors per region keep the material pass readable without maps.
const baseMaterials = doc.summary().materials.length;
const materialCommit = doc.edit([
    { kind: 'add-material', name: 'skin', color: '#f2d7c8' },
    { kind: 'add-material', name: 'hair', color: '#dfe7f4' },
    { kind: 'add-material', name: 'dress', color: '#24262e' },
    { kind: 'add-material', name: 'shoe', color: '#1a1b20' },
    { kind: 'add-material', name: 'iris', color: '#5b8fd8' },
    { kind: 'add-material', name: 'ink', color: '#20232b' },
]);
doc = materialCommit.document;
const slot = (index: number) => baseMaterials + index;
const fullBounds = { kind: 'bounds' as const, min: [-2000, -2000, -2000] as Vec3, max: [2000, 2000, 2000] as Vec3 };
const names = (pattern: (name: string) => boolean) => summary.previews.filter((preview) => pattern(preview.name));
const skinNames = ['head/face', 'head/ear.L', 'head/ear.R', 'head/neck', 'head/bust'];
const hairNames = names((name) => name.startsWith('hair/')).map((preview) => preview.name);
const inkNames = ['head/pupil.L', 'head/pupil.R', 'head/lash.L', 'head/lash.R', 'head/brow.L', 'head/brow.R'];
doc = doc.edit([
    ...skinNames.map((name) => ({ kind: 'assign-material' as const, definition: previewOf(name).definition, by: fullBounds, slot: slot(0) })),
    ...hairNames.map((name) => ({ kind: 'assign-material' as const, definition: previewOf(name).definition, by: fullBounds, slot: slot(1) })),
    { kind: 'assign-material', definition: dressDefinition, by: fullBounds, slot: slot(2) },
    { kind: 'assign-material', definition: sleeveDefinition('L'), by: fullBounds, slot: slot(2) },
    { kind: 'assign-material', definition: sleeveDefinition('R'), by: fullBounds, slot: slot(2) },
    { kind: 'assign-material', definition: collarDefinition, by: fullBounds, slot: slot(2) },
    { kind: 'assign-material', definition: armDefinition('L'), by: fullBounds, slot: slot(0) },
    { kind: 'assign-material', definition: armDefinition('R'), by: fullBounds, slot: slot(0) },
    { kind: 'assign-material', definition: shoeL.definition, by: fullBounds, slot: slot(3) },
    { kind: 'assign-material', definition: handDefinition('L'), by: fullBounds, slot: slot(0) },
    { kind: 'assign-material', definition: handDefinition('R'), by: fullBounds, slot: slot(0) },
    { kind: 'assign-material', definition: shoeR.definition, by: fullBounds, slot: slot(3) },
    { kind: 'assign-material', definition: previewOf('head/iris.L').definition, by: fullBounds, slot: slot(4) },
    { kind: 'assign-material', definition: previewOf('head/iris.R').definition, by: fullBounds, slot: slot(4) },
    ...inkNames.map((name) => ({ kind: 'assign-material' as const, definition: previewOf(name).definition, by: fullBounds, slot: slot(5) })),
]).document;

// --- rig ------------------------------------------------------------------
const joints = [
    { name: 'root', head: [0, 0, 0] as Vec3, tail: [0, -60, 0] as Vec3, up: [0, 0, 1] as Vec3 },
    { name: 'spine', parent: 'root', head: [0, 0, 0] as Vec3, tail: [0, -300, 0] as Vec3, up: [0, 0, 1] as Vec3 },
    { name: 'chest', parent: 'spine', head: [0, -300, 0] as Vec3, tail: [0, -188, 0] as Vec3, up: [0, 0, 1] as Vec3 },
    { name: 'neck', parent: 'chest', head: [0, -188, 0] as Vec3, tail: [0, -92, 0] as Vec3, up: [0, 0, 1] as Vec3 },
    { name: 'head', parent: 'neck', head: [0, -92, 0] as Vec3, tail: [0, 60, 0] as Vec3, up: [0, 0, 1] as Vec3 },
    { name: 'shoulder.L', parent: 'chest', head: [0, -260, 0] as Vec3, tail: [128, -300, -8] as Vec3, up: [0, 0, 1] as Vec3 },
    { name: 'shoulder.R', parent: 'chest', head: [0, -260, 0] as Vec3, tail: [-128, -300, -8] as Vec3, up: [0, 0, 1] as Vec3 },
    { name: 'upper-arm.L', parent: 'shoulder.L', head: [128, -300, -8] as Vec3, tail: [172, -1090, 12] as Vec3, up: [0, 0, 1] as Vec3 },
    { name: 'upper-arm.R', parent: 'shoulder.R', head: [-128, -300, -8] as Vec3, tail: [-172, -1090, 12] as Vec3, up: [0, 0, 1] as Vec3 },
    { name: 'hand.L', parent: 'upper-arm.L', head: [172, -1090, 12] as Vec3, tail: [172, -1180, 16] as Vec3, up: [0, 0, 1] as Vec3 },
    { name: 'hand.R', parent: 'upper-arm.R', head: [-172, -1090, 12] as Vec3, tail: [-172, -1180, 16] as Vec3, up: [0, 0, 1] as Vec3 },
    { name: 'hair.tip.L', parent: 'head', head: [96, -30, 16] as Vec3, tail: [98, -160, 8] as Vec3, up: [0, 0, 1] as Vec3 },
    { name: 'hair.tip.R', parent: 'head', head: [-96, -30, 16] as Vec3, tail: [-98, -160, 8] as Vec3, up: [0, 0, 1] as Vec3 },
    { name: 'hair.tip.back', parent: 'head', head: [0, -30, -100] as Vec3, tail: [0, -160, -96] as Vec3, up: [0, 0, 1] as Vec3 },
    { name: 'cloth.waist', parent: 'spine', head: [0, -420, -4] as Vec3, tail: [0, -560, -4] as Vec3, up: [0, 0, 1] as Vec3 },
];
const jointIndex = new Map(joints.map((joint, index) => [joint.name, index]));
const at = (name: string) => {
    const index = jointIndex.get(name);
    assert.ok(index !== undefined, `joint ${name}`);
    return index;
};
const rigid = (definition: number, joint: string) => ({
    kind: 'set-weights' as const,
    definition,
    weights: doc.vertices(definition).map((vertex) => ({ vertex: vertex.id, influences: [{ joint: at(joint), weight: 1 }] })),
});
const blend = (definition: number, low: string, high: string, fromY: number, toY: number) => ({
    kind: 'set-weights' as const,
    definition,
    weights: doc.vertices(definition).map((vertex) => {
        const y = vertex.position[1];
        const t = Math.min(1, Math.max(0, (y - fromY) / (toY - fromY)));
        return {
            vertex: vertex.id,
            influences: [
                { joint: at(low), weight: 1 - t },
                { joint: at(high), weight: t },
            ].filter((entry) => entry.weight > 1e-5),
        };
    }),
});
const strandWeights = (definition: number, tipJoint: string) => {
    const vertices = doc.vertices(definition);
    const ys = vertices.map((vertex) => vertex.position[1]);
    const minY = Math.min(...ys);
    const maxY = Math.max(...ys);
    return {
        kind: 'set-weights' as const,
        definition,
        weights: vertices.map((vertex) => {
            const fraction = maxY - minY > 1e-4 ? (maxY - vertex.position[1]) / (maxY - minY) : 0;
            const t = Math.min(1, Math.max(0, (fraction - 0.35) / 0.55));
            return {
                vertex: vertex.id,
                influences: [
                    { joint: at('head'), weight: 1 - t },
                    { joint: at(tipJoint), weight: t },
                ].filter((entry) => entry.weight > 1e-5),
            };
        }),
    };
};
const dressWeights = () => ({
    kind: 'set-weights' as const,
    definition: dressDefinition,
    weights: doc.vertices(dressDefinition).map((vertex) => {
        const y = vertex.position[1];
        const chestT = Math.min(1, Math.max(0, (y + 520) / 180));
        const clothT = Math.min(1, Math.max(0, (y + 1150) / 280)) * Math.min(1, Math.max(0, (-380 - y) / 180)) * 0.35;
        const base = 1 - clothT;
        return {
            vertex: vertex.id,
            influences: [
                { joint: at('spine'), weight: base * (1 - chestT) },
                { joint: at('chest'), weight: base * chestT },
                { joint: at('cloth.waist'), weight: clothT },
            ].filter((entry) => entry.weight > 1e-5),
        };
    }),
});
doc = doc.edit([{ kind: 'skeleton-set', joints }]).document;
const headParts = names((name) => name.startsWith('head/') && !['head/neck', 'head/bust'].includes(name));
const hairParts = names((name) => name.startsWith('hair/'));
doc = doc.edit([
    ...headParts.map((preview) => rigid(preview.definition, 'head')),
    ...hairParts.map((preview) => {
        if (preview.name.includes('/side.')) {
            const left = /\/(side\.[01])$/.test(preview.name);
            return strandWeights(preview.definition, left ? 'hair.tip.L' : 'hair.tip.R');
        }
        if (preview.name.includes('/back.')) return strandWeights(preview.definition, 'hair.tip.back');
        return rigid(preview.definition, 'head');
    }),
    rigid(previewOf('head/neck').definition, 'neck'),
    rigid(previewOf('head/bust').definition, 'chest'),
    rigid(dressDefinition, 'spine'),
    rigid(sleeveDefinition('L'), 'upper-arm.L'),
    rigid(sleeveDefinition('R'), 'upper-arm.R'),
    rigid(collarDefinition, 'chest'),
    rigid(armDefinition('L'), 'upper-arm.L'),
    rigid(armDefinition('R'), 'upper-arm.R'),
    rigid(handDefinition('L'), 'hand.L'),
    rigid(handDefinition('R'), 'hand.R'),
    rigid(shoeL.definition, 'root'),
    rigid(shoeR.definition, 'root'),
]).document;
// The dress top follows the chest while the hem stays on the spine, so a
// breath moves the neckline a fraction of a millimetre and never lifts the hem.
doc = doc.edit([dressWeights()]).document;

const swayTrack = (joint: string, axis: Vec3, peak: number, delay: number) => ({
    joint,
    keys: [
        { at: 0, axis, degrees: 0 },
        { at: 36 + delay, axis, degrees: peak, ease: 'in-out-sine' as const },
        { at: 96 + delay, axis, degrees: 0, ease: 'in-out-sine' as const },
        { at: 132 + delay, axis, degrees: peak, ease: 'in-out-sine' as const },
        { at: 192, axis, degrees: 0 },
    ],
});
const idle = {
    name: 'idle',
    length: 192,
    loopMode: 'repeat' as const,
    tracks: [
        { joint: 'chest', keys: [
            { at: 0, axis: [1, 0, 0] as Vec3, degrees: 0 },
            { at: 36, axis: [1, 0, 0] as Vec3, degrees: 1.2, ease: 'in-out-sine' as const },
            { at: 96, axis: [1, 0, 0] as Vec3, degrees: 0, ease: 'in-out-sine' as const },
            { at: 132, axis: [1, 0, 0] as Vec3, degrees: 1.2, ease: 'in-out-sine' as const },
            { at: 192, axis: [1, 0, 0] as Vec3, degrees: 0 },
        ] },
        { joint: 'neck', keys: [
            { at: 0, axis: [1, 0, 0] as Vec3, degrees: 0 },
            { at: 36, axis: [1, 0, 0] as Vec3, degrees: -0.8 },
            { at: 96, axis: [1, 0, 0] as Vec3, degrees: 0 },
            { at: 132, axis: [1, 0, 0] as Vec3, degrees: -0.8 },
            { at: 192, axis: [1, 0, 0] as Vec3, degrees: 0 },
        ] },
        { joint: 'head', keys: [
            { at: 0, axis: [1, 0, 0] as Vec3, degrees: 0 },
            { at: 36, axis: [1, 0, 0] as Vec3, degrees: -0.4 },
            { at: 96, axis: [1, 0, 0] as Vec3, degrees: 0 },
            { at: 132, axis: [1, 0, 0] as Vec3, degrees: -0.4 },
            { at: 192, axis: [1, 0, 0] as Vec3, degrees: 0 },
        ] },
        { joint: 'shoulder.L', keys: [
            { at: 0, axis: [0, 0, 1] as Vec3, degrees: 0 },
            { at: 36, axis: [0, 0, 1] as Vec3, degrees: 0.5 },
            { at: 96, axis: [0, 0, 1] as Vec3, degrees: 0 },
            { at: 132, axis: [0, 0, 1] as Vec3, degrees: 0.5 },
            { at: 192, axis: [0, 0, 1] as Vec3, degrees: 0 },
        ] },
        { joint: 'shoulder.R', keys: [
            { at: 0, axis: [0, 0, 1] as Vec3, degrees: 0 },
            { at: 36, axis: [0, 0, 1] as Vec3, degrees: -0.5 },
            { at: 96, axis: [0, 0, 1] as Vec3, degrees: 0 },
            { at: 132, axis: [0, 0, 1] as Vec3, degrees: -0.5 },
            { at: 192, axis: [0, 0, 1] as Vec3, degrees: 0 },
        ] },
        swayTrack('hair.tip.L', [1, 0, 0] as Vec3, 1.6, 6),
        swayTrack('hair.tip.R', [1, 0, 0] as Vec3, 1.6, 6),
        swayTrack('hair.tip.back', [1, 0, 0] as Vec3, 1.2, 6),
        swayTrack('cloth.waist', [0, 1, 0] as Vec3, 1.0, 8),
    ],
    translations: [{ joint: 'chest', keys: [
        { at: 0, offset: [0, 0, 0] as Vec3 },
        { at: 36, offset: [0, 0.9, 0] as Vec3 },
        { at: 96, offset: [0, 0, 0] as Vec3 },
        { at: 132, offset: [0, 0.9, 0] as Vec3 },
        { at: 192, offset: [0, 0, 0] as Vec3 },
    ] }],
};
const blinkKeys = [
    { at: 0, weight: 0 },
    { at: 40, weight: 0 },
    { at: 43, weight: 1 },
    { at: 46, weight: 1 },
    { at: 49, weight: 0 },
    { at: 96, weight: 0 },
    { at: 140, weight: 0 },
    { at: 143, weight: 1 },
    { at: 146, weight: 1 },
    { at: 149, weight: 0 },
    { at: 192, weight: 0 },
];
const blink = {
    name: 'blink',
    length: 192,
    loopMode: 'repeat' as const,
    tracks: [],
    morphs: ['head/eyelid.L', 'head/eyelid.R', 'head/lash.L', 'head/lash.R'].map((name) => ({
        definition: previewOf(name).definition,
        morph: 'blink',
        keys: blinkKeys,
    })),
};
doc = doc.edit([{ kind: 'clip-add', clip: idle }, { kind: 'clip-add', clip: blink }]).document;
assert.equal(doc.summary().counts.clips, 2, 'the document stores the idle and the blink');
assert.equal(doc.check().ok, true, 'the rigged character is healthy');

// --- character renders ----------------------------------------------------
const characterViews = [
    ['front', [0, -640, 2100]],
    ['side', [2100, -640, 0]],
    ['back', [0, -640, -2100]],
    ['three-quarter', [1450, -520, 1550]],
] as const;
const viewCamera = (name: string, eye: Vec3): RenderCamera => ({
    eye,
    target: [0, -640, 0],
    projection: { kind: 'orthographic', verticalSize: name === 'three-quarter' ? 1760 : 1820 },
});
for (const [name, eye] of characterViews) {
    const camera = viewCamera(name, eye);
    const options: RenderOptions = { camera, width: 900, height: 1100, passes: ['clay', 'wire', 'material', 'toon'], shade: { background: [242, 242, 244] } };
    const image = doc.render(options);
    assert.ok(image.coveredPixels > 0, `${name} is in frame`);
    for (const pass of image.passes()) saveImage(`character-${name}-${pass}.png`, image, pass, 'character', options);
}
const portrait: RenderCamera = { eye: [0, -10, 1200], target: [0, -10, 0], projection: { kind: 'orthographic', verticalSize: 380 } };
const portraitOptions: RenderOptions = { camera: portrait, width: 720, height: 720, passes: ['clay', 'material', 'toon'], shade: { background: [242, 242, 244] } };
for (const pass of ['clay', 'material', 'toon'] as const) {
    saveImage(`face-rest-${pass}.png`, doc.render(portraitOptions), pass, 'face-rest', portraitOptions);
}
// A blink is a morph weight here, not a pose: the same eyelid keys the clip
// schedules are applied directly so the still proves the shape itself.
const lids = ['head/eyelid.L', 'head/eyelid.R', 'head/lash.L', 'head/lash.R'].map((name) => previewOf(name).definition);
const blinked = doc.edit(lids.map((definition) => ({ kind: 'morph-weight' as const, definition, name: 'blink', weight: 1 }))).document;
assert.ok(blinked.check().ok, 'the blinked revision is healthy');
for (const pass of ['clay', 'material', 'toon'] as const) {
    saveImage(`face-blink-${pass}.png`, blinked.render(portraitOptions), pass, 'face-blink', portraitOptions);
}
const smiled = doc
    .edit([
        { kind: 'morph-weight', definition: previewOf('head/face').definition, name: 'smile', weight: 0.8 },
        ...lids.map((definition) => ({ kind: 'morph-weight' as const, definition, name: 'blink', weight: 0 })),
    ]).document;
for (const pass of ['clay', 'material', 'toon'] as const) {
    saveImage(`face-smile-${pass}.png`, smiled.render(portraitOptions), pass, 'face-smile', portraitOptions);
}
// The blink still must change pixels without moving the face bounds.
assert.notDeepEqual(
    Buffer.from(blinked.render(portraitOptions).png('clay')),
    Buffer.from(doc.render(portraitOptions).png('clay')),
    'closing the lids changes the portrait',
);

// The idle is sampled from the stored clip, the same path the viewport and the
// export use. Frame zero and the loop boundary agree; the hem and shoes stay put.
const breathingFrames = [0, 36, 96, 132, 192];
const breathingCamera: RenderCamera = { eye: [0, -640, 2100], target: [0, -640, 0], projection: { kind: 'orthographic', verticalSize: 1820 } };
const breathingOptions: RenderOptions = { camera: breathingCamera, width: 720, height: 900, passes: ['clay'], shade: { background: [242, 242, 244] } };
for (const frame of breathingFrames) {
    const options: RenderOptions = { ...breathingOptions, clip: { name: 'idle', frame } };
    saveImage(`breathe-${String(frame).padStart(3, '0')}-clay.png`, doc.render(options), 'clay', 'idle', options, 'idle', frame);
}
const evaluatedRest = doc.evaluate({ clip: { name: 'idle', frame: 0 } });
const evaluatedPeak = doc.evaluate({ clip: { name: 'idle', frame: 36 } });
const evaluatedLoop = doc.evaluate({ clip: { name: 'idle', frame: 192 } });
const objectVertices = (evaluation: typeof evaluatedRest, name: string) => {
    const object = evaluation.objects.find((entry) => entry.name === name);
    assert.ok(object?.vertices, `${name} has evaluated vertices`);
    return object.vertices;
};
let headTravel = 0;
const restHead = objectVertices(evaluatedRest, 'head/face');
const peakHead = objectVertices(evaluatedPeak, 'head/face');
restHead.forEach((vertex, index) => {
    headTravel = Math.max(headTravel, distance(vertex.position, peakHead[index]!.position));
});
assert.ok(headTravel > 0.1 && headTravel < 4, `the breath moves the head a little: ${headTravel} mm`);
for (const name of ['shoe.L', 'shoe.R']) {
    const atRest = objectVertices(evaluatedRest, name);
    const atPeak = objectVertices(evaluatedPeak, name);
    atRest.forEach((vertex, index) => {
        assert.ok(distance(vertex.position, atPeak[index]!.position) < 1e-4, `${name} stays still at the frame edge`);
    });
}
const dressAtRest = objectVertices(evaluatedRest, 'dress');
const dressAtPeak = objectVertices(evaluatedPeak, 'dress');
dressAtRest.forEach((vertex, index) => {
    if (vertex.position[1] > -1300) return;
    assert.ok(distance(vertex.position, dressAtPeak[index]!.position) < 1e-4, 'the dress hem stays on the floor while the chest breathes');
});
const loopHead = objectVertices(evaluatedLoop, 'head/face');
restHead.forEach((vertex, index) => {
    assert.ok(distance(vertex.position, loopHead[index]!.position) < 1e-4, 'the loop ends on the rest pose');
});
const evaluatedDelayed = doc.evaluate({ clip: { name: 'idle', frame: 42 } });
const hairPeak = objectVertices(evaluatedPeak, 'hair/back.0');
const hairDelayed = objectVertices(evaluatedDelayed, 'hair/back.0');
let hairLag = 0;
hairPeak.forEach((vertex, index) => {
    hairLag = Math.max(hairLag, distance(vertex.position, hairDelayed[index]!.position));
});
assert.ok(hairLag > 0.05, `hair tips lag behind the breath: ${hairLag} mm`);
const dressPeak = objectVertices(evaluatedPeak, 'dress');
const dressDelayed = objectVertices(evaluatedDelayed, 'dress');
let clothLag = 0;
dressPeak.forEach((vertex, index) => {
    clothLag = Math.max(clothLag, distance(vertex.position, dressDelayed[index]!.position));
});
assert.ok(clothLag > 0.02, `the dress waist lags behind the breath: ${clothLag} mm`);
// Face parameters: the second preset is a different character, not a copy.
const variant = sample({
    faceWidth: 0.94,
    chinLength: 0.92,
    eyeSize: 1.06,
    hairLength: 0.8,
    eyeSpacing: 1.03,
    eyeCornerTilt: 4,
    browHeight: 2,
    mouthCorner: 1.08,
    irisColor: '#5b8fd8',
});
const variantDoc = variant.current();
const variantCamera: RenderCamera = { eye: [1450, -420, 1550], target: [0, -640, 0], projection: { kind: 'orthographic', verticalSize: 1760 } };
const variantOptions: RenderOptions = { camera: variantCamera, width: 720, height: 900, passes: ['clay', 'material', 'toon'], shade: { background: [242, 242, 244] } };
for (const pass of ['clay', 'material', 'toon'] as const) {
    saveImage(`preset-b-${pass}.png`, variantDoc.render(variantOptions), pass, 'preset-b', variantOptions);
}
const widthOf = (source: typeof doc) => {
    const face = source.summary().objects.find((object) => object.name === 'head/face');
    assert.ok(face);
    return face.worldBounds.max[0] - face.worldBounds.min[0];
};
assert.ok(Math.abs(widthOf(doc) - widthOf(variantDoc)) > 1, 'the face width parameter changes the head');
variant.close();

// --- replaceable environments ---------------------------------------------
function environment(name: 'studio' | 'valley', sourceText = doc.text) {
    const copy = Project.open(sourceText);
    const definition = name === 'studio' ? AnimeStudioScene : AnimeValleyScene;
    if (copy.inspectModel('env')) copy.model.replace('env', definition, { preserve: true });
    else copy.model.place(definition, { key: 'env' });
    return { project: copy, document: copy.current() };
}
const sceneViews = [
    ['front', [0, -620, 2600]],
    ['three-quarter', [1900, -520, 1900]],
] as const;
for (const sceneName of ['studio', 'valley'] as const) {
    const scene = environment(sceneName);
    const background: [number, number, number] = sceneName === 'studio' ? [210, 212, 216] : [190, 215, 235];
    for (const [view, eye] of sceneViews) {
        const camera: RenderCamera = { eye, target: [0, -640, 0], projection: { kind: 'orthographic', verticalSize: 1900 } };
        const options: RenderOptions = { camera, width: 1280, height: 720, passes: ['material', 'toon'], shade: { background } };
        const image = scene.document.render(options);
        assert.ok(image.coveredPixels > 0, `${sceneName} ${view} is in frame`);
        for (const pass of ['material', 'toon'] as const) {
            saveImage(`scene-${sceneName}-${view}-${pass}.png`, image, pass, `scene-${sceneName}`, options);
        }
    }
    // The environment is replaced, not the character: the same head bounds hold.
    const sceneFace = scene.document.summary().objects.find((object) => object.name === 'head/face')?.worldBounds;
    const baseFace = doc.summary().objects.find((object) => object.name === 'head/face')?.worldBounds;
    assert.deepEqual(sceneFace, baseFace, `${sceneName} leaves the character where it was`);
    scene.project.close();
}

// --- P0c playable flow: preset face, hair swap, valley, undo, reopen ------
const p0c = Project.open(doc.text);
const p0cOptions: RenderOptions = {
    camera: breathingCamera,
    width: 720,
    height: 900,
    passes: ['clay', 'material', 'toon'],
    shade: { background: [242, 242, 244] },
    clip: { name: 'idle', frame: 36 },
};
const p0cFace = p0c.model.reconfigure('head', {
    params: {
        faceWidth: 0.94,
        chinLength: 0.92,
        eyeSize: 1.06,
        hairLength: 1,
        eyeSpacing: 1.03,
        eyeCornerTilt: 4,
        browHeight: 2,
        mouthCorner: 1.08,
        irisColor: '#5b8fd8',
        include: 1,
        withHair: 0,
    },
    preserve: true,
});
assert.equal(p0cFace.path, 'head');
assert.ok(p0c.current().check().ok, 'the face preset keeps the rig healthy');
const faceOptions: RenderOptions = { ...p0cOptions, passes: ['material', 'toon'] };
const faceRender = p0c.current().render(faceOptions);
for (const pass of ['material', 'toon'] as const) saveImage(`p0c-face-${pass}.png`, faceRender, pass, 'p0c-face', faceOptions);
const bob = p0c.replaceModel('hair', AnimeHairBob, { preserve: true });
assert.equal(bob.path, 'hair');
assert.equal(bob.definitionKey, 'hair/anime-bob');
const bobRender = p0c.current().render(faceOptions);
assert.notDeepEqual(Buffer.from(bobRender.png('material')), Buffer.from(faceRender.png('material')), 'the bob changes the silhouette');
for (const pass of ['material', 'toon'] as const) saveImage(`p0c-hair-bob-${pass}.png`, bobRender, pass, 'p0c-hair', faceOptions);
const blinkAfterSwap = p0c.evaluate({ clip: { name: 'blink', frame: 43 } });
assert.ok(
    blinkAfterSwap.morphs.some((morph) => morph.morph === 'blink' && morph.weight > 0.99),
    'face and hair edits keep the blink clip working',
);
const valleyBob = environment('valley', p0c.current().text);
const p0cSceneCamera: RenderCamera = { eye: [1900, -520, 1900], target: [0, -640, 0], projection: { kind: 'orthographic', verticalSize: 1900 } };
const p0cSceneOptions: RenderOptions = { camera: p0cSceneCamera, width: 1280, height: 720, passes: ['material', 'toon'], shade: { background: [190, 215, 235] } };
const valleyBobRender = valleyBob.document.render(p0cSceneOptions);
for (const pass of ['material', 'toon'] as const) saveImage(`p0c-valley-bob-${pass}.png`, valleyBobRender, pass, 'p0c-valley', p0cSceneOptions);
valleyBob.project.close();
p0c.undo();
const undoneHair = p0c.inspectModel('hair');
assert.ok(undoneHair, 'the hair instance survives undo');
assert.equal(undoneHair.definitionKey, 'hair/anime-long', 'one undo restores the previous hair definition');
const undoneShot = p0c.current().render(faceOptions);
assert.deepEqual(Buffer.from(undoneShot.png('material')), Buffer.from(faceRender.png('material')), 'undoing the hair swap keeps the face preset');
const p0cText = p0c.current().text;
writeFileSync(resolve(out, 'anime-studio-p0c.json'), p0cText);
const p0cReopened = Project.open(p0cText);
const reopenedHead = p0cReopened.inspectModel('head');
assert.ok(reopenedHead, 'the reopened project keeps the head model record');
assert.ok(Math.abs(Number(reopenedHead.params.faceWidth) - 0.94) < 1e-4, 'reopen keeps the face preset parameters');
const reopenedP0cImage = p0cReopened.current().render(faceOptions);
assert.deepEqual(Buffer.from(reopenedP0cImage.png('material')), Buffer.from(undoneShot.png('material')), 'the reopened project renders the same idle frame');
artifacts.push({ file: 'anime-studio-p0c.json', kind: 'project', branch: 'p0c', revision: p0cReopened.revision });
p0cReopened.close();
p0c.close();

// --- voiced demo variant: separate audio tracks and locked timing --------
assert.equal(doc.audioState(), null, 'the original idle document stays silent');
const wavBase64 = (buffer: Buffer) => buffer.toString('base64');
function fixtureWav(sampleRate: number, frameCount: number, sampleAt: (frame: number) => number): Buffer {
    const data = Buffer.alloc(44 + frameCount * 4);
    data.write('RIFF', 0);
    data.writeUInt32LE(36 + frameCount * 4, 4);
    data.write('WAVE', 8);
    data.write('fmt ', 12);
    data.writeUInt32LE(16, 16);
    data.writeUInt16LE(1, 20);
    data.writeUInt16LE(2, 22);
    data.writeUInt32LE(sampleRate, 24);
    data.writeUInt32LE(sampleRate * 4, 28);
    data.writeUInt16LE(4, 32);
    data.writeUInt16LE(16, 34);
    data.write('data', 36);
    data.writeUInt32LE(frameCount * 4, 40);
    for (let frame = 0; frame < frameCount; frame += 1) {
        const clamped = Math.max(-1, Math.min(1, sampleAt(frame)));
        const encoded = Math.round(clamped * 32767);
        data.writeInt16LE(encoded, 44 + frame * 4);
        data.writeInt16LE(encoded, 44 + frame * 4 + 2);
    }
    return data;
}
const wavRate = 48_000;
const wavFrames = wavRate * 8;
const ambienceWav = fixtureWav(wavRate, wavFrames, (frame) => Math.sin((Math.PI * 2 * 110 * frame) / wavRate) * 0.08);
const clothWav = fixtureWav(wavRate, 24_000, (frame) => (frame < 5760 ? Math.cos((Math.PI * 2 * 880 * frame) / wavRate) * 0.4 : 0));
const breathWav = fixtureWav(wavRate, 48_000, (frame) => {
    const envelope = Math.sin(Math.PI * (frame / 48_000));
    return envelope * Math.sin((Math.PI * 2 * 220 * frame) / wavRate) * 0.15;
});
const turnClip = (anchor: number) => ({
    name: 'turn',
    length: 192,
    loopMode: 'repeat' as const,
    tracks: [
        {
            joint: 'chest',
            keys: [
                { at: 0, axis: [0, 1, 0] as Vec3, degrees: 0 },
                { at: anchor - 4, axis: [0, 1, 0] as Vec3, degrees: 0 },
                { at: anchor, axis: [0, 1, 0] as Vec3, degrees: 0 },
                { at: anchor + 12, axis: [0, 1, 0] as Vec3, degrees: 12, ease: 'in-out-sine' as const },
                { at: anchor + 24, axis: [0, 1, 0] as Vec3, degrees: 0, ease: 'in-out-sine' as const },
                { at: 192, axis: [0, 1, 0] as Vec3, degrees: 0 },
            ],
        },
        {
            joint: 'head',
            keys: [
                { at: 0, axis: [0, 1, 0] as Vec3, degrees: 0 },
                { at: anchor - 4, axis: [0, 1, 0] as Vec3, degrees: 0 },
                { at: anchor, axis: [0, 1, 0] as Vec3, degrees: 0 },
                { at: anchor + 12, axis: [0, 1, 0] as Vec3, degrees: 6, ease: 'in-out-sine' as const },
                { at: anchor + 24, axis: [0, 1, 0] as Vec3, degrees: 0, ease: 'in-out-sine' as const },
                { at: 192, axis: [0, 1, 0] as Vec3, degrees: 0 },
            ],
        },
    ],
});
const voiced = Project.open(doc.text);
voiced.edit([
    { kind: 'configure-audio', numerator: 24, denominator: 1, sampleRate: wavRate, durationFrames: 192 },
    { kind: 'audio-asset-add', id: 'ambience', data: wavBase64(ambienceWav) },
    { kind: 'audio-asset-add', id: 'cloth', data: wavBase64(clothWav) },
    { kind: 'audio-asset-add', id: 'breath', data: wavBase64(breathWav) },
    { kind: 'audio-track-add', id: 'ambience', name: '环境底声', trackKind: 'ambience', gain: 0.35 },
    { kind: 'audio-clip-add', track: 'ambience', id: 'bed', asset: 'ambience', startFrame: 0, sourceIn: 0, sourceOut: wavFrames, locked: true },
    { kind: 'audio-track-add', id: 'sfx', name: '衣料拟音', trackKind: 'sfx', gain: 0.6 },
    { kind: 'audio-clip-add', track: 'sfx', id: 'cloth-turn', asset: 'cloth', startFrame: 48, sourceIn: 0, sourceOut: 24_000, fadeIn: 240 },
    { kind: 'audio-track-add', id: 'breath', name: '呼吸声', trackKind: 'sfx', gain: 0.4 },
    { kind: 'audio-clip-add', track: 'breath', id: 'inhale-a', asset: 'breath', startFrame: 30, sourceIn: 0, sourceOut: 48_000 },
    { kind: 'audio-clip-add', track: 'breath', id: 'inhale-b', asset: 'breath', startFrame: 126, sourceIn: 0, sourceOut: 48_000, locked: true },
    { kind: 'clip-add', clip: turnClip(48) },
]);
let voicedDoc = voiced.current();
const voicedState = voicedDoc.audioState();
assert.ok(voicedState, 'the voiced variant carries a timeline');
assert.equal(voicedState.durationFrames, 192);
assert.equal(voicedState.totalSamples, 384_000, '24 fps and 48 kHz give eight seconds of samples');
assert.equal(voicedState.tracks.length, 3);
const voicedClip = (state: NonNullable<typeof voicedState>, trackId: string, clipId: string) => {
    const clip = state.tracks.find((track) => track.id === trackId)?.clips.find((entry) => entry.id === clipId);
    assert.ok(clip, `clip ${trackId}/${clipId}`);
    return clip;
};
assert.equal(voicedClip(voicedState, 'sfx', 'cloth-turn').startFrame, 48, 'the cloth sound starts on the turn anchor');
assert.equal(voicedClip(voicedState, 'ambience', 'bed').startFrame, 0);
// Muting the breath track leaves the turn action untouched.
const turnRest = voicedDoc.evaluate({ clip: { name: 'turn', frame: 0 } });
const turnPeak = voicedDoc.evaluate({ clip: { name: 'turn', frame: 60 } });
let turnTravel = 0;
const restTurnHead = turnRest.objects.find((entry) => entry.name === 'head/face')?.vertices ?? [];
const peakTurnHead = turnPeak.objects.find((entry) => entry.name === 'head/face')?.vertices ?? [];
assert.ok(restTurnHead.length > 0 && restTurnHead.length === peakTurnHead.length, 'the turn clip evaluates the head');
restTurnHead.forEach((vertex, index) => {
    const other = peakTurnHead[index]!;
    turnTravel = Math.max(turnTravel, Math.hypot(vertex.position[0] - other.position[0], vertex.position[1] - other.position[1], vertex.position[2] - other.position[2]));
});
assert.ok(turnTravel > 0.5, `the turn action rotates the head at its anchor: ${turnTravel} mm`);
const mutedVoice = voiced.edit([{ kind: 'audio-track-update', id: 'breath', muted: true }]);
const mutedState = mutedVoice.document.audioState();
assert.ok(mutedState, 'the muted revision keeps its audio timeline');
assert.equal(mutedState.tracks.find((track) => track.id === 'breath')?.muted, true);
const turnAfterMute = mutedVoice.document.evaluate({ clip: { name: 'turn', frame: 60 } });
const mutedHead = turnAfterMute.objects.find((entry) => entry.name === 'head/face')?.vertices ?? [];
assert.deepEqual(
    turnAfterMute.objects.find((entry) => entry.name === 'head/face')?.vertices,
    turnPeak.objects.find((entry) => entry.name === 'head/face')?.vertices,
    'muting a track never changes the action',
);
assert.equal(mutedHead.length, restTurnHead.length);
voiced.edit([{ kind: 'audio-track-update', id: 'breath', muted: false }]);
voicedDoc = voiced.current();
// Switching the scene part leaves the audio timeline and all sounds intact.
const audioBeforeScene = JSON.stringify(voicedDoc.audioState());
applyPreset(voiced, AnimeScenePresetValley);
voicedDoc = voiced.current();
assert.equal(JSON.stringify(voicedDoc.audioState()), audioBeforeScene, 'switching the scene keeps every track and clip');
const envAfterScene = voiced.inspectModel('env');
assert.ok(envAfterScene, 'the scene preset places the env part');
assert.equal(envAfterScene.definitionKey, 'scene/anime-valley');
const voicedPeak = (startFrame: number, endFrame: number) => {
    const mixed = voicedDoc.mixAudio({ startFrame, endFrame });
    let peak = 0;
    for (const value of mixed.samples) peak = Math.max(peak, Math.abs(value));
    return peak;
};
const beforeClothPeak = voicedPeak(40, 41);
const atClothPeak = voicedPeak(48, 49);
assert.ok(atClothPeak > beforeClothPeak * 1.5, `the cloth onset is audible on the turn anchor: ${beforeClothPeak} -> ${atClothPeak}`);
const voicedOptions: RenderOptions = {
    camera: p0cSceneCamera,
    width: 1280,
    height: 720,
    passes: ['material', 'toon'],
    shade: { background: [190, 215, 235] },
    clip: { name: 'idle', frame: 36 },
};
const voicedImage = voicedDoc.render(voicedOptions);
for (const pass of ['material', 'toon'] as const) saveImage(`voiced-valley-${pass}.png`, voicedImage, pass, 'voiced', voicedOptions);
const voicedWav = Buffer.from(voicedDoc.exportAudioWav());
assert.equal(voicedWav.length, 44 + 384_000 * 4, 'the exported WAV carries eight seconds of stereo PCM16');
const wavSample = (sample: number, channel = 0) => voicedWav.readInt16LE(44 + sample * 4 + channel * 2);
const wavPeak = (start: number, count: number) => {
    let peak = 0;
    for (let sample = start; sample < start + count; sample += 1) peak = Math.max(peak, Math.abs(wavSample(sample)));
    return peak;
};
const onsetPeak = wavPeak(96_000, 600);
assert.ok(onsetPeak > 5000, `the cloth onset lands on sample 96000: ${onsetPeak}`);
assert.ok(wavPeak(192_000, 600) > 50, 'the ambience bed continues across the midpoint');
// Inserting six frames at frame 48 moves the unlocked cloth clip to 54
// (108000 samples) while locked clips stay put and are reported.
const shifted = Project.open(voicedDoc.text);
const inserted = shifted.edit([{ kind: 'audio-insert-frames', atFrame: 48, frames: 6 }]);
const insertResult = inserted.results[0];
if (insertResult.kind !== 'audio-insert-frames') throw new Error('expected audio-insert-frames result');
assert.equal(insertResult.durationFrames, 198);
assert.equal(insertResult.totalSamples, 396_000);
assert.deepEqual(insertResult.lockedClips, ['breath/inhale-b']);
assert.equal(insertResult.moved, 1);
const shiftedState = inserted.document.audioState();
assert.ok(shiftedState);
assert.equal(voicedClip(shiftedState, 'sfx', 'cloth-turn').startFrame, 54);
assert.equal(voicedClip(shiftedState, 'ambience', 'bed').startFrame, 0);
assert.equal(voicedClip(shiftedState, 'breath', 'inhale-b').startFrame, 126);
const sampleAt = (frame: number) => Math.round((frame / 24) * 48_000);
assert.equal(sampleAt(48), 96_000);
assert.equal(sampleAt(54), 108_000);
assert.equal(sampleAt(66), 132_000);
// Retiming both the sound placement and the action anchor keeps them aligned.
const retimed = Project.open(voicedDoc.text);
retimed.edit([{ kind: 'audio-clip-move', track: 'sfx', clip: 'cloth-turn', startFrame: 54 }]);
retimed.edit([{ kind: 'clip-remove', name: 'turn' }, { kind: 'clip-add', clip: turnClip(54) }]);
const retimedState = retimed.current().audioState();
assert.ok(retimedState);
assert.equal(voicedClip(retimedState, 'sfx', 'cloth-turn').startFrame, 54);
const retimedPeak = retimed.current().evaluate({ clip: { name: 'turn', frame: 66 } });
assert.ok(retimedPeak.objects.some((entry) => entry.name === 'head/face'), 'the retimed turn clip still evaluates');
retimed.close();
shifted.close();
writeFileSync(resolve(out, 'anime-studio-voiced.json'), voicedDoc.text);
writeFileSync(resolve(out, 'anime-studio-voiced.wav'), voicedWav);
artifacts.push({ file: 'anime-studio-voiced.json', kind: 'project', branch: 'voiced', revision: voiced.revision });
artifacts.push({ file: 'anime-studio-voiced.wav', kind: 'export', branch: 'voiced', revision: voiced.revision, options: { format: 'wav', sampleRate: wavRate, frames: 192 } });
voiced.close();

// --- save and reopen -------------------------------------------------------
const finalText = doc.text;
const savedPath = resolve(out, 'anime-studio.json');
writeFileSync(savedPath, finalText);
const reopened = Project.open(finalText);
assert.equal(reopened.current().summary().counts.clips, 2, 'the reopened revision keeps both clips');
assert.equal(reopened.current().summary().counts.joints, joints.length, 'the reopened revision keeps the skeleton');
const reopenedImage = reopened.current().render({ ...breathingOptions, clip: { name: 'idle', frame: 36 } });
const originalImage = doc.render({ ...breathingOptions, clip: { name: 'idle', frame: 36 } });
assert.deepEqual(Buffer.from(reopenedImage.png('clay')), Buffer.from(originalImage.png('clay')), 'the reopened project renders the same breath');
const glb = reopened.current().exportGlb({ generator: 'open3d-anime-studio', fps: 24, clips: ['idle', 'blink'] });
const glbPath = resolve(out, 'anime-studio.glb');
writeFileSync(glbPath, glb);
assert.equal(Buffer.from(glb.subarray(0, 4)).toString('ascii'), 'glTF', 'the character exports as binary glTF');
const objPath = resolve(out, 'anime-studio.obj');
writeFileSync(objPath, reopened.current().exportObj({ name: 'anime-studio' }));
artifacts.push({ file: 'anime-studio.json', kind: 'project', branch: 'saved', revision: reopened.revision });
artifacts.push({ file: 'anime-studio.glb', kind: 'export', branch: 'saved', revision: reopened.revision, options: { generator: 'open3d-anime-studio', fps: 24, clips: ['idle', 'blink'] } });
artifacts.push({ file: 'anime-studio.obj', kind: 'export', branch: 'saved', revision: reopened.revision });
const renderCount = artifacts.filter((artifact) => artifact.kind === 'render').length;
writeFileSync(resolve(out, 'report.json'), JSON.stringify({
    example: '08-anime-studio',
    revision: reopened.revision,
    native: build(),
    objects: reopened.current().summary().counts.objects,
    renders: renderCount,
    artifacts,
    files: ['anime-studio.json', 'anime-studio.glb', 'anime-studio.obj', 'anime-studio-p0c.json', 'anime-studio-voiced.json', 'anime-studio-voiced.wav'],
}, null, 2));
console.log(JSON.stringify({
    objects: reopened.current().summary().counts.objects,
    joints: joints.length,
    clips: ['idle', 'blink'],
    glbBytes: glb.length,
    renders: renderCount,
    out,
}, null, 2));
reopened.close();
project.close();
