import assert from 'node:assert/strict';
import { mkdirSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { AnimeHairBob, AnimeHairLong, AnimeSoftHead, build, Project, type RenderCamera, type RenderImage, type RenderOptions, type RenderPass, type Vec3 } from '@wae/open-3d';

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
doc = doc.edit([{ kind: 'skeleton-set', joints }]).document;
const headParts = names((name) => name.startsWith('head/') && !['head/neck', 'head/bust'].includes(name));
const hairParts = names((name) => name.startsWith('hair/'));
doc = doc.edit([
    ...headParts.map((preview) => rigid(preview.definition, 'head')),
    ...hairParts.map((preview) => rigid(preview.definition, 'head')),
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
doc = doc.edit([blend(dressDefinition, 'spine', 'chest', -520, -340)]).document;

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
    let scene = copy.current();
    const add = (box: string, size: Vec3, atPoint: Vec3, color: string) => {
        const added = scene.edit([{ kind: 'add-boxy', name: box, size }]);
        const definition = (added.results[0] as { definition: number }).definition;
        const placed = added.document.edit([{ kind: 'place', name: box, definition, transform: { translation: atPoint } }]).document;
        const base = placed.summary().materials.length;
        const withMaterial = placed.edit([{ kind: 'add-material', name: `${box}-color`, color }]).document;
        scene = withMaterial.edit([{ kind: 'assign-material', definition, by: fullBounds, slot: base }]).document;
    };
    if (name === 'studio') {
        add('studio.floor', [4200, 40, 4200], [0, -1440, 0], '#a6a9b0');
        add('studio.backdrop', [4200, 2200, 30], [0, -300, -1500], '#c9ccd2');
    }
    else {
        add('valley.ground', [4200, 40, 4200], [0, -1440, 0], '#4a6b3d');
        add('valley.sky', [4200, 2200, 30], [0, -300, -1700], '#b9d6ef');
        add('valley.waterfall', [220, 1500, 24], [260, -720, -1500], '#9fc7e8');
        add('valley.rock.a', [420, 320, 360], [-780, -1280, -260], '#6b6f63');
        add('valley.rock.b', [560, 220, 300], [820, -1340, -420], '#73776b');
        add('valley.rock.c', [260, 140, 240], [-420, -1380, 460], '#62665a');
        add('valley.bush.a', [220, 160, 180], [520, -1370, 320], '#5d8a4a');
        add('valley.bush.b', [180, 130, 150], [-620, -1390, 220], '#527d41');
    }
    return { project: copy, document: scene };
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
    files: ['anime-studio.json', 'anime-studio.glb', 'anime-studio.obj', 'anime-studio-p0c.json'],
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
