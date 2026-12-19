import { composeQuaternions, quaternionFromAxisAngle } from '../document.js';
import type { Command, GaussianField, ProfileRow, ShapeFieldMask, Trs, Vec3 as V3 } from '../document.js';
import { defineModel, param, type ModelPort } from '../model.js';

/** Local depth used for the surface fields and a wide z sigma so the face reads as 2D falloff. */
const FACE_Z = 60;
const FACE_DEPTH_SIGMA = 250;
const FRONT_FACE: ShapeFieldMask = { kind: 'bounds', min: [-1000, -1000, 26] };

/** One Gaussian field in local head space; sigma is always a standard deviation in millimetres. */
function faceField(
    center: V3,
    sigma: V3,
    displacement: V3,
    options: Partial<Pick<GaussianField, 'mask' | 'threshold' | 'symmetry' | 'basis'>> = {},
): GaussianField {
    return { center, sigma, displacement, ...options };
}

interface TubeSpec {
    readonly points: readonly V3[];
    readonly radii: readonly number[];
    readonly sides?: number;
    readonly aspect?: number;
    readonly up?: V3;
}

interface StrandSpec {
    readonly p0: V3;
    readonly p1: V3;
    readonly p2: V3;
    readonly p3: V3;
    readonly steps: number;
    readonly width: number;
    readonly thickness: number;
    readonly taperStart?: number;
    readonly taperEnd?: number;
    readonly up?: V3;
}

interface ProfileGridSpec {
    readonly profile: readonly ProfileRow[];
    readonly rows?: number;
    readonly angles: readonly number[];
    readonly closedU?: boolean;
    readonly caps?: boolean;
    readonly capOffset?: number;
    readonly orient?: boolean;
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
        eyeSpacing: param.scalar({ default: 1, min: 0.85, max: 1.2, note: 'multiplier on eye distance from the midline' }),
        eyeCornerTilt: param.scalar({ default: 0, min: -12, max: 12, unit: 'deg', note: 'positive lifts the outer eye corners' }),
        browHeight: param.scalar({ default: 0, min: -8, max: 8, unit: 'mm' }),
        mouthCorner: param.scalar({ default: 1, min: 0.65, max: 1.35, note: 'multiplier on the smile corner lift' }),
        mouthWidth: param.scalar({ default: 1, min: 0.8, max: 1.2, note: 'neutral resting mouth width, independent of the smile shape key' }),
        mouthNeutralLift: param.scalar({ default: 0, min: -1.5, max: 1.5, unit: 'mm', note: 'neutral resting mouth corner lift, independent of the smile shape key' }),
        irisColor: param.color({ default: '#666773' }),
        include: param.scalar({ default: 1, min: 0, max: 1, note: '1 keeps neck and shoulders, 0 builds the head alone' }),
        withHair: param.scalar({ default: 1, min: 0, max: 1, note: '1 keeps the built-in hair parts, 0 leaves hair to a separate hair module' }),
    },
    build(m, values) {
        const fw = values.faceWidth;
        const chin = values.chinLength;
        const eyeScale = values.eyeSize;
        const hairLength = values.hairLength;
        const eyeSpacing = values.eyeSpacing;
        const eyeCornerTilt = values.eyeCornerTilt;
        const browHeight = values.browHeight;
        const mouthCorner = values.mouthCorner;
        const mouthWidth = values.mouthWidth;
        const mouthNeutralLift = values.mouthNeutralLift;
        const irisColor = values.irisColor;
        const withBust = values.include >= 0.5;
        const withHair = values.withHair >= 0.5;

        // --- face surface ---------------------------------------------------
        const headProfile: ProfileRow[] = [
            { y: -112 * chin, rx: 8 * fw, rz: 11, zc: 11 },
            { y: -100 * chin, rx: 26 * fw, rz: 27, zc: 8 },
            { y: -84 * chin, rx: 48 * fw, rz: 47, zc: 4 },
            { y: -60 * chin, rx: 65 * fw, rz: 62, zc: 1 },
            { y: -35 * chin, rx: 78 * fw, rz: 74, zc: -1 },
            { y: -10 * chin, rx: 85 * fw, rz: 82, zc: -2 },
            { y: 14, rx: 89 * fw, rz: 86, zc: -3 },
            { y: 40, rx: 87 * fw, rz: 85, zc: -3 },
            { y: 68, rx: 81 * fw, rz: 79, zc: -4 },
            { y: 94, rx: 62 * fw, rz: 61, zc: -4 },
            { y: 114, rx: 22 * fw, rz: 22, zc: -4 },
        ];
        const positiveAngles = Array.from({ length: 49 }, (_, index) => Math.PI * Math.pow(index / 48, 1.22));
        const headAngles = [...positiveAngles, ...positiveAngles.slice(1, -1).reverse().map((angle) => -angle)];
        const headGrid: ProfileGridSpec = {
            profile: headProfile,
            rows: 49,
            angles: headAngles,
            closedU: true,
            caps: true,
            capOffset: 4,
            orient: true,
        };

        const eyeX = 34.5 * fw * eyeSpacing;
        const eyeY = 6;
        const faceFields: GaussianField[] = [
            // Eye sockets and brow shelf.
            faceField([eyeX, eyeY, FACE_Z], [26, 19, FACE_DEPTH_SIGMA], [0, 0, -11.5], { mask: FRONT_FACE, symmetry: 'mirror-x' }),
            faceField([eyeX * 0.92, 41 + browHeight, FACE_Z], [36, 11, FACE_DEPTH_SIGMA], [0, 0, 3.6], { mask: FRONT_FACE, symmetry: 'mirror-x' }),
            // Cheek fullness and malar width.
            faceField([46 * fw, -16, FACE_Z], [22, 24, FACE_DEPTH_SIGMA], [0, 0, 5.2], { mask: FRONT_FACE, symmetry: 'mirror-x' }),
            faceField([52 * fw, -6, FACE_Z], [22, 26, FACE_DEPTH_SIGMA], [2.4, 0, 0], { mask: FRONT_FACE, symmetry: 'mirror-x' }),
            // Nose bridge, tip and alae.
            faceField([0, 8, FACE_Z], [7, 22, FACE_DEPTH_SIGMA], [0, 0, 6.0], { mask: FRONT_FACE }),
            faceField([0, -21, FACE_Z], [10, 11, FACE_DEPTH_SIGMA], [0, 0, 11.4], { mask: FRONT_FACE }),
            faceField([8, -27, FACE_Z], [4.2, 6.5, FACE_DEPTH_SIGMA], [0, 0, 1.8], { mask: FRONT_FACE, symmetry: 'mirror-x' }),
            // Lips: soft upper and lower volumes with a crease. Neutral rest
            // width and corner lift live here, separate from the smile shape key.
            faceField([0, -48, FACE_Z], [23, 7.5, FACE_DEPTH_SIGMA], [0, 0, 5.4], { mask: FRONT_FACE }),
            faceField([0, -65, FACE_Z], [21, 8.5, FACE_DEPTH_SIGMA], [0, 0, 5.8], { mask: FRONT_FACE }),
            faceField([0, -56.5, FACE_Z], [25, 2.6, FACE_DEPTH_SIGMA], [0, 0, -2.6], { mask: FRONT_FACE }),
            faceField(
                [22 * fw * mouthWidth, -55, FACE_Z],
                [10, 8, FACE_DEPTH_SIGMA],
                [(mouthWidth - 1) * 8, mouthNeutralLift * 1.2, 0],
                { mask: FRONT_FACE, symmetry: 'mirror-x' },
            ),
            // Chin.
            faceField([0, -96, FACE_Z], [16, 13, FACE_DEPTH_SIGMA], [0, 0, 3.4], { mask: FRONT_FACE }),
        ];
        // Shape keys on the face: smile lifts mouth corners; open drops the
        // lower lip and chin front. Both are declared as standard Gaussian
        // layers and baked by the native core, with their own weight threshold.
        const smileFields: GaussianField[] = [
            faceField([22 * fw * mouthCorner, -55, FACE_Z], [12, 11, FACE_DEPTH_SIGMA], [4.4 * mouthCorner, 4.8 * mouthCorner, -0.8], {
                mask: { kind: 'bounds', min: [-1000, -1000, 50] },
                threshold: 0.07,
                symmetry: 'mirror-x',
            }),
        ];
        const openFields: GaussianField[] = [
            faceField([0, -65, FACE_Z], [16, 22, FACE_DEPTH_SIGMA], [0, -9, -0.4], {
                mask: { kind: 'bounds', min: [-30 * fw, -102, 26], max: [30 * fw, -48, 1000] },
                threshold: 0.07,
            }),
            faceField([0, -90, FACE_Z], [12, 14, FACE_DEPTH_SIGMA], [0, -4.5, -0.2], {
                mask: { kind: 'bounds', min: [-24 * fw, -102, 26], max: [24 * fw, -48, 1000] },
                threshold: 0.07,
            }),
        ];

        // --- eyeballs and eyelids -------------------------------------------
        // Eyes sit shallow in the sockets: the eyeball is a flattened dome so
        // the face reads as a stylised anime face instead of goggle spheres.
        const eyeCentre = (side: number): V3 => [side * eyeX, eyeY, 63];
        const eyeRadius = 21.5 * eyeScale;
        const eyeDepth = 0.42;
        const lidDepth = eyeDepth + 0.025;
        // A lash line follows the upper lid's lower edge just outside the shell.
        const lidLash = (side: number): TubeSpec => {
            const centre = eyeCentre(side);
            const radiusOuter = eyeRadius + 2.4;
            const thetaMax = 1.0;
            const columns = 15;
            const upperEdge = (theta: number) => 0.5 * (1 - 0.92 * Math.pow(Math.abs(theta) / thetaMax, 1.55));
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
            // The lash is its own part so it can take the darker eye material,
            // and it shares the same native blink turn around the eye centre.
            return { points: lashPoints, radii: lashRadii, sides: 6, aspect: 0.5, up: [0, 0, 1] };
        };
        const lashL = lidLash(1);
        const lashR = lidLash(-1);
        const lidShellCommand = (side: number): Command => {
            const radiusOuter = eyeRadius + 2.4;
            const radiusInner = eyeRadius + 0.3;
            return {
                kind: 'add-ellipsoid-shell',
                name: side > 0 ? 'eyelid.L' : 'eyelid.R',
                center: eyeCentre(side),
                outer: [radiusOuter, radiusOuter, radiusOuter * lidDepth],
                inner: [radiusInner, radiusInner, radiusInner * lidDepth],
                thetaMin: -1.0,
                thetaMax: 1.0,
                columns: 15,
                rows: 4,
                edgeHeight: 0.5,
                edgeSlope: 0.92,
                edgePower: 1.55,
                topElevation: 1.52,
            };
        };

        // --- eyebrows and pointed ears --------------------------------------
        const browSpec = (side: number): StrandSpec => ({
            p0: [side * 14 * fw, 42 + browHeight, 86],
            p1: [side * 26 * fw, 49 + browHeight, 89],
            p2: [side * 44 * fw, 48 + browHeight, 81],
            p3: [side * 56 * fw, 40 + browHeight, 72],
            steps: 8,
            width: 3.4,
            thickness: 2.0,
            taperStart: 0.7,
            taperEnd: 0.2,
            up: [0, 0, 1],
        });
        const browL = browSpec(1);
        const browR = browSpec(-1);
        const earSpec = (side: number): TubeSpec => ({
            points: [
                [side * 88 * fw, -18, -4],
                [side * 99 * fw, -4, -13],
                [side * 109 * fw, 12, -24],
                [side * 118 * fw, 32, -34],
            ],
            radii: [15, 19, 12, 1.8],
            sides: 8,
            aspect: 0.32,
            up: [1, 0, 0],
        });
        const earL = earSpec(1);
        const earR = earSpec(-1);

        // --- hair: top cap, back curtain, layered fringe, locks --------------
        const capProfile: ProfileRow[] = [
            { y: 60, rx: 92 * fw, rz: 97, zc: -6 },
            { y: 82, rx: 88 * fw, rz: 92, zc: -6 },
            { y: 100, rx: 68 * fw, rz: 72, zc: -6 },
            { y: 114, rx: 38 * fw, rz: 40, zc: -6 },
            { y: 122, rx: 10 * fw, rz: 11, zc: -6 },
        ];
        const capGrid: ProfileGridSpec = {
            profile: capProfile,
            angles: Array.from({ length: 40 }, (_, index) => (Math.PI * 2 * index) / 40),
            closedU: true,
            caps: false,
            orient: false,
        };

        const curtainProfile: ProfileRow[] = [
            { y: -168, rx: 96 * fw, rz: 80, zc: -16 },
            { y: -138, rx: 104 * fw, rz: 90, zc: -14 },
            { y: -100, rx: 108 * fw, rz: 98, zc: -12 },
            { y: -62, rx: 108 * fw, rz: 104, zc: -10 },
            { y: -20, rx: 105 * fw, rz: 110, zc: -9 },
            { y: 24, rx: 104 * fw, rz: 110, zc: -9 },
            { y: 62, rx: 99 * fw, rz: 104, zc: -8 },
        ];
        // 背面幕布用从 −Z 朝 +X 量的角度；加 π 后与前面的椭圆截面公式共用。
        const curtainAngles = Array.from({ length: 23 }, (_, index) => Math.PI + (-1.9 + (3.8 * index) / 22));
        const curtainGrid: ProfileGridSpec = {
            profile: curtainProfile,
            angles: curtainAngles,
            closedU: false,
            caps: false,
            orient: false,
        };

        const fringe: StrandSpec[] = [];
        const bangCount = 11;
        for (let index = 0; index < bangCount; index += 1) {
            const t = index / (bangCount - 1);
            const bias = t - 0.5;
            const xRoot = bias * 112 * fw;
            const xTip = bias * 124 * fw + (index % 2 === 0 ? -3 : 4);
            const drop = 46 + 11 * Math.pow(Math.abs(bias) * 2, 1.7) + (Math.abs(bias) < 0.12 ? 2 : 0);
            fringe.push({
                p0: [xRoot * 0.9, 96, 62 + 16 * (1 - Math.abs(bias) * 2)],
                p1: [xRoot * 1.02, 84, 89 + 6 * (1 - Math.abs(bias) * 2)],
                p2: [xTip * 0.99, 66, 99 + 2 * Math.cos(t * Math.PI)],
                p3: [xTip, drop, 102 + 2 * Math.sin(index * 1.7)],
                steps: 11,
                width: 15.5 + 3.5 * (1 - Math.abs(bias) * 2),
                thickness: 8.5,
                taperStart: 0.94,
                taperEnd: 0.1,
                up: [0, 0, 1],
            });
        }
        const sideLocks: StrandSpec[] = [];
        for (const side of [1, -1] as const) {
            const longEnd = -172 * hairLength;
            sideLocks.push(
                {
                    p0: [side * 94 * fw, 68, 26],
                    p1: [side * 104 * fw, 26, 56],
                    p2: [side * 101 * fw, -58, 64],
                    p3: [side * 88 * fw, longEnd, 34],
                    steps: 15,
                    width: 27.0,
                    thickness: 17.0,
                    taperStart: 0.95,
                    taperEnd: 0.3,
                    up: [0, 0, 1],
                },
                {
                    p0: [side * 88 * fw, 52, 6],
                    p1: [side * 108 * fw, -6, 18],
                    p2: [side * 113 * fw, -82, 20],
                    p3: [side * 100 * fw, longEnd - 24 * hairLength, 8],
                    steps: 13,
                    width: 22.0,
                    thickness: 15.0,
                    taperStart: 0.92,
                    taperEnd: 0.26,
                    up: [0, 0, 1],
                },
            );
        }
        const backLocks: StrandSpec[] = [];
        const backLockCount = 6;
        for (let index = 0; index < backLockCount; index += 1) {
            const t = index / (backLockCount - 1);
            const bias = t - 0.5;
            const xRoot = bias * 108 * fw;
            const xWave = bias * 150 * fw;
            const tipY = (-146 - 44 * Math.sin(t * Math.PI)) * hairLength;
            backLocks.push({
                p0: [xRoot, 68, -96 - 10 * Math.cos(t * Math.PI)],
                p1: [xWave * 1.02, -6, -112 - 8 * Math.sin(t * Math.PI)],
                p2: [xWave * 1.14, -92 * hairLength, -106],
                p3: [xWave * 1.18, tipY, -94 - 8 * Math.cos(t * Math.PI)],
                steps: 13,
                width: 26 + 6 * Math.sin(t * Math.PI),
                thickness: 17,
                taperStart: 0.95,
                taperEnd: 0.16,
                up: [0, 0, 1],
            });
        }

        // --- neck and bust ---------------------------------------------------
        let neckSpec: TubeSpec | null = null;
        let bustGrid: ProfileGridSpec | null = null;
        if (withBust) {
            neckSpec = {
                points: [
                    [0, -92 * chin, -8],
                    [0, -140, -10],
                    [0, -188, -14],
                ],
                radii: [32, 29, 37],
                sides: 16,
                aspect: 0.86,
                up: [0, 0, 1],
            };
            bustGrid = {
                profile: [
                    { y: -330, rx: 92 * fw, rz: 56, zc: -12 },
                    { y: -300, rx: 126 * fw, rz: 64, zc: -11 },
                    { y: -260, rx: 134 * fw, rz: 66, zc: -11 },
                    { y: -226, rx: 120 * fw, rz: 58, zc: -12 },
                    { y: -202, rx: 78 * fw, rz: 48, zc: -13 },
                    { y: -188, rx: 42 * fw, rz: 40, zc: -14 },
                ],
                angles: Array.from({ length: 24 }, (_, index) => (Math.PI * 2 * index) / 24),
                closedU: true,
                caps: true,
                capOffset: 0,
                orient: true,
            };
        }

        // --- assemble --------------------------------------------------------
        const commands: Command[] = [];
        let nextDefinition = 0;
        const addDefinition = (name: string, command: Command, transform?: Trs): number => {
            const id = nextDefinition++;
            commands.push(command);
            commands.push(transform === undefined ? { kind: 'place', name, definition: id } : { kind: 'place', name, definition: id, transform });
            return id;
        };
        const addProfileGrid = (name: string, spec: ProfileGridSpec): number =>
            addDefinition(name, { kind: 'add-profile-grid', name, ...spec });
        const addEllipsoid = (name: string, center: V3, radii: V3, rows: number, columns: number): number =>
            addDefinition(name, { kind: 'add-ellipsoid', name, center, radii, rows, columns });
        const ellipsoidPatch = (name: string, side: number, radius: number, coneAngle: number, rings: number, segments: number): number =>
            addDefinition(name, {
                kind: 'add-ellipsoid-patch',
                name,
                center: eyeCentre(side),
                radii: [radius, radius, radius * eyeDepth],
                coneAngle,
                rings,
                segments,
            });
        const addTube = (name: string, spec: TubeSpec): number => addDefinition(name, { kind: 'add-tube', name, ...spec });
        const addStrand = (name: string, spec: StrandSpec): number => addDefinition(name, { kind: 'add-strand', name, ...spec });
        const faceId = addProfileGrid('face', headGrid);
        commands.push({ kind: 'sculpt-field', definition: faceId, fields: faceFields });
        addEllipsoid('eye.L', eyeCentre(1), [eyeRadius, eyeRadius * 0.94, eyeRadius * eyeDepth], 14, 26);
        addEllipsoid('eye.R', eyeCentre(-1), [eyeRadius, eyeRadius * 0.94, eyeRadius * eyeDepth], 14, 26);
        const irisLId = ellipsoidPatch('iris.L', 1, eyeRadius * 1.045, 0.52, 3, 24);
        const irisRId = ellipsoidPatch('iris.R', -1, eyeRadius * 1.045, 0.52, 3, 24);
        const pupilLId = ellipsoidPatch('pupil.L', 1, eyeRadius * 1.08, 0.22, 2, 18);
        const pupilRId = ellipsoidPatch('pupil.R', -1, eyeRadius * 1.08, 0.22, 2, 18);
        const lidTransform = (side: number): Trs | undefined =>
            eyeCornerTilt === 0
                ? undefined
                : { rotation: quaternionFromAxisAngle([0, 0, 1], eyeCornerTilt * side), pivot: eyeCentre(side) };
        const lidLId = addDefinition('eyelid.L', lidShellCommand(1), lidTransform(1));
        const lidRId = addDefinition('eyelid.R', lidShellCommand(-1), lidTransform(-1));
        const lashLId = addDefinition('lash.L', { kind: 'add-tube', name: 'lash.L', ...lashL }, lidTransform(1));
        const lashRId = addDefinition('lash.R', { kind: 'add-tube', name: 'lash.R', ...lashR }, lidTransform(-1));
        const browLId = addStrand('brow.L', browL);
        const browRId = addStrand('brow.R', browR);
        addTube('ear.L', earL);
        addTube('ear.R', earR);
        if (withHair) {
            addProfileGrid('hair.cap', capGrid);
            addProfileGrid('hair.curtain', curtainGrid);
            fringe.forEach((spec, index) => addStrand(`hair.bang.${index}`, spec));
            sideLocks.forEach((spec, index) => addStrand(`hair.side.${index}`, spec));
            backLocks.forEach((spec, index) => addStrand(`hair.back.${index}`, spec));
        }
        if (neckSpec && bustGrid) {
            addTube('neck', neckSpec);
            addProfileGrid('bust', bustGrid);
        }
        commands.push({ kind: 'morph-field-add', definition: faceId, name: 'smile', fields: smileFields });
        commands.push({ kind: 'morph-field-add', definition: faceId, name: 'mouth-open', fields: openFields });
        commands.push({
            kind: 'morph-rotate-add',
            definition: lidLId,
            name: 'blink',
            pivot: eyeCentre(1),
            axis: [1, 0, 0],
            degrees: 68,
        });
        commands.push({
            kind: 'morph-rotate-add',
            definition: lidRId,
            name: 'blink',
            pivot: eyeCentre(-1),
            axis: [1, 0, 0],
            degrees: 68,
        });
        commands.push({
            kind: 'morph-rotate-add',
            definition: lashLId,
            name: 'blink',
            pivot: eyeCentre(1),
            axis: [1, 0, 0],
            degrees: 68,
        });
        commands.push({
            kind: 'morph-rotate-add',
            definition: lashRId,
            name: 'blink',
            pivot: eyeCentre(-1),
            axis: [1, 0, 0],
            degrees: 68,
        });
        // Gaze morphs turn the coloured iris and pupil patches around each eye
        // centre; signed weights drive both directions from one stable name.
        for (const [definition, side] of [
            [irisLId, 1],
            [irisRId, -1],
            [pupilLId, 1],
            [pupilRId, -1],
        ] as const) {
            commands.push({
                kind: 'morph-rotate-add',
                definition,
                name: 'gaze-x',
                pivot: eyeCentre(side),
                axis: [0, 1, 0],
                degrees: 22,
            });
            commands.push({
                kind: 'morph-rotate-add',
                definition,
                name: 'gaze-y',
                pivot: eyeCentre(side),
                axis: [-1, 0, 0],
                degrees: 18,
            });
        }
        m.edit(commands);
        // Monochrome clay passes keep readable eye structure through two darker
        // gray slots: iris and ink for pupils, lashes and brows.
        const materialSlots = m.edit([
            { kind: 'add-material', name: 'iris-gray', color: irisColor },
            { kind: 'add-material', name: 'ink-gray', color: '#2e2f36' },
        ]).results;
        const irisSlot = (materialSlots[0] as { slot: number }).slot;
        const inkSlot = (materialSlots[1] as { slot: number }).slot;
        const fullBounds = { kind: 'bounds' as const, min: [-500, -500, -500] as [number, number, number], max: [500, 500, 500] as [number, number, number] };
        const assignments: Command[] = [];
        for (const definition of [irisLId, irisRId]) assignments.push({ kind: 'assign-material', definition, by: fullBounds, slot: irisSlot });
        for (const definition of [pupilLId, pupilRId, lashLId, lashRId, browLId, browRId]) assignments.push({ kind: 'assign-material', definition, by: fullBounds, slot: inkSlot });
        m.edit(assignments);

        const hornLeftRotation = composeQuaternions(
            quaternionFromAxisAngle([0, 0, 1], -26),
            quaternionFromAxisAngle([1, 0, 0], -18),
        );
        const hornRightRotation = composeQuaternions(
            quaternionFromAxisAngle([0, 0, 1], 26),
            quaternionFromAxisAngle([1, 0, 0], -18),
        );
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
