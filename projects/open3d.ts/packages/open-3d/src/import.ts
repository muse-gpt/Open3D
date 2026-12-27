/**
 * Asset import: OBJ text, a binary GLB or a PMX static mesh becomes a new project.
 *
 * The result is a fresh project at revision one. Authoring history, modifiers,
 * hidden controllers and sculpting strokes are never invented; source features
 * the importer cannot represent are reported in `warnings` and the structured
 * PMX report instead of being dropped silently.
 */
import { Project } from './project.js';
import type { Clip } from './rig.js';
import {
    native,
    type NativeImportAssetAnswer,
    type NativePmxImportReport,
    type NativeCompanionReport,
    type NativeCompanionBindingSummary,
    type NativeSceneReport,
    type NativeVrmReport,
} from './native.js';

/** Exchange formats accepted by {@link importAsset}. */
export type ImportFormat =
    | 'obj' | 'glb' | 'pmx' | 'gltf' | 'stl' | 'mqo' | 'pmd' | 'fbx' | 'vrm' | 'vmd' | 'vpd'
    | 'blend' | 'ma' | 'mb' | 'unitypackage' | 'max' | 'c4d' | 'dae' | 'ply' | '3ds' | '3mf'
    | 'x3d' | 'wrl' | 'vrml' | 'off' | 'ac' | 'ac3d' | 'amf' | 'ms3d' | 'usda' | 'dxf' | 'vox'
    | 'x' | 'lwo' | 'md2' | 'ase' | 'smd' | 'ogre' | 'irrmesh' | 'md3' | 'md5mesh' | 'b3d' | 'mdl'
    | 'ogex' | 'iv' | 'inventor' | 'pov' | 'nff' | 'xgl' | 'q3bsp' | 'q3' | 'bsp'
    | 'vtk' | 'medit' | 'mesh' | 'q2bsp' | 'q2' | 'dff' | 'mdc' | 'usdz';

/** One import request. */
export interface ImportAssetRequest {
    /** File format; `obj`/`gltf`/`mqo` read UTF-8 text, `glb`/`stl`/`pmd`/`fbx` read bytes and `pmx` reads a static mesh container. */
    readonly format: ImportFormat;
    /** File bytes. An `ArrayBuffer` is read without copying. */
    readonly source: ArrayBuffer | Uint8Array;
    /** External companion files keyed by the exact glTF `uri` or normalized PMX URI they satisfy. */
    readonly resources?: Record<string, Uint8Array>;
    /** PMX only: absolute asset path; sibling files beside it resolve through the filesystem resolver. */
    readonly sourcePath?: string;
    /** For FBX, its path within an in-memory resource package. For Unity packages, the exact prefab path whose renderer materials should be applied. */
    readonly assetEntry?: string;
    /** PMX only: reject any missing or unsupported piece instead of producing a soft preview. */
    readonly strict?: boolean;
    /** Aborts before the work starts; an already-aborted signal is refused as `cancelled`. */
    readonly signal?: AbortSignal;
}

/** What one import created and what it had to leave behind. */
export interface ImportReport {
    readonly definitions: number;
    readonly objects: number;
    readonly materials: number;
    readonly vertices: number;
    readonly faces: number;
    readonly uvCorners: number;
    readonly joints: number;
    readonly textures: number;
    readonly animations: number;
    readonly warnings: readonly string[];
}

/** One attributed PMX loss or unevaluated shortfall. */
export interface PmxLossEntry {
    readonly code: string;
    readonly message: string;
    readonly segment: string | null;
    readonly resourceUri: string | null;
    readonly soft: boolean;
}

/** A section present in the PMX but not evaluated in this static stage. */
export interface PmxUnevaluated {
    readonly name: string;
    readonly declaredCount: number;
    readonly reason: string;
}

/** Retained source values for one PMX material. */
export interface PmxMaterialSummary {
    readonly sourceIndex: number;
    readonly nameLocal: string;
    readonly nameUniversal: string;
    readonly diffuse: readonly [number, number, number, number];
    readonly specular: readonly [number, number, number];
    readonly specularPower: number;
    readonly ambient: readonly [number, number, number];
    readonly flags: number;
    readonly doubleSided: boolean;
    readonly edgeColor: readonly [number, number, number, number];
    readonly edgeSize: number;
    readonly mainTexture: number;
    readonly sphereTexture: number;
    readonly sphereMode: string;
    readonly toonMode: string;
    readonly toonTexture: number;
    readonly sharedToon: number;
    readonly comment: string;
    readonly faceCount: number;
}

/** A referenced texture and its resolution status. */
export interface PmxTextureSummary {
    readonly sourceIndex: number;
    readonly storedPath: string;
    readonly normalizedUri: string;
    readonly format: string;
    readonly resolved: boolean;
}

/** Stable source-index mapping carried through save/re-open. */
export interface PmxSourceMapping {
    readonly vertices: readonly number[];
    readonly materials: readonly number[];
    readonly faces: readonly number[];
    readonly textures: readonly number[];
}

/** Retained source facts for one PMX bone. */
export interface PmxBoneSummary {
    readonly sourceIndex: number;
    readonly nameLocal: string;
    readonly nameUniversal: string;
    readonly parent: number;
    readonly layer: number;
    readonly hasIk: boolean;
    readonly hasInherit: boolean;
}

/** Retained source facts for one PMX morph entry list. */
export interface PmxMorphSummary {
    readonly sourceIndex: number;
    readonly nameLocal: string;
    readonly kind: string;
    readonly entryCount: number;
}

/** Retained source facts for one PMX rigid body. */
export interface PmxRigidSummary {
    readonly sourceIndex: number;
    readonly nameLocal: string;
    readonly shape: string;
    readonly mass: number;
    readonly follow: string;
}

/** Retained source facts for one PMX joint. */
export interface PmxJointSummary {
    readonly sourceIndex: number;
    readonly nameLocal: string;
    readonly rigidA: number;
    readonly rigidB: number;
    readonly jointType: string;
}

/** Retained source facts for one PMX display frame. */
export interface PmxFrameSummary {
    readonly sourceIndex: number;
    readonly nameLocal: string;
    readonly entryCount: number;
}

/** Structured PMX import report, attached only to PMX imports. */
export interface PmxImportReport {
    readonly complete: boolean;
    readonly version: number;
    readonly versionPartial: boolean;
    readonly softEntries: readonly PmxLossEntry[];
    readonly fatalEntries: readonly PmxLossEntry[];
    readonly unevaluated: readonly PmxUnevaluated[];
    readonly undecodableFormats: readonly string[];
    readonly materials: readonly PmxMaterialSummary[];
    readonly textures: readonly PmxTextureSummary[];
    readonly bones: readonly PmxBoneSummary[];
    readonly morphs: readonly PmxMorphSummary[];
    readonly rigidBodies: readonly PmxRigidSummary[];
    readonly joints: readonly PmxJointSummary[];
    readonly displayFrames: readonly PmxFrameSummary[];
    readonly softBodyCount: number;
    readonly softBodyState: string;
    readonly mapping: PmxSourceMapping;
}

/** One companion binding conflict projected to the host. */
export interface CompanionConflict {
    readonly code: string;
    readonly role: string;
    readonly sourceName: string;
    readonly targetName: string | null;
    readonly message: string;
}

/** Matched source/target pairs and conflicts for one role. */
export interface CompanionBindingSummary {
    readonly matchedSources: readonly number[];
    readonly matchedTargets: readonly number[];
    readonly conflicts: readonly CompanionConflict[];
}

/** Structured VMD/VPD companion report attached to a companion import. */
export interface CompanionReport {
    readonly kind: 'Vmd' | 'Vpd';
    readonly complete: boolean;
    readonly boneRecords: number;
    readonly expressionRecords: number;
    readonly cameraRecords: number;
    readonly duplicates: readonly string[];
    readonly losses: readonly PmxLossEntry[];
    readonly framesPerSecond: number;
    readonly bones: CompanionBindingSummary;
    readonly morphs: CompanionBindingSummary;
}

function toPublicPmx(report: NativePmxImportReport): PmxImportReport {
    return {
        complete: report.complete,
        version: report.version,
        versionPartial: report.versionPartial,
        softEntries: report.softEntries.map((entry) => ({ ...entry })),
        fatalEntries: report.fatalEntries.map((entry) => ({ ...entry })),
        unevaluated: report.unevaluated.map((entry) => ({ ...entry })),
        undecodableFormats: [...report.undecodableFormats],
        materials: report.materials.map((material) => ({ ...material })),
        textures: report.textures.map((texture) => ({ ...texture })),
        bones: report.bones.map((bone) => ({ ...bone })),
        morphs: report.morphs.map((morph) => ({ ...morph })),
        rigidBodies: report.rigidBodies.map((rigid) => ({ ...rigid })),
        joints: report.joints.map((joint) => ({ ...joint })),
        displayFrames: report.displayFrames.map((frame) => ({ ...frame })),
        softBodyCount: report.softBodyCount,
        softBodyState: report.softBodyState,
        mapping: { ...report.mapping },
    };
}

function toPublicCompanion(report: NativeCompanionReport): CompanionReport {
    const projectBinding = (binding: NativeCompanionBindingSummary): CompanionBindingSummary => ({
        matchedSources: [...binding.matchedSources],
        matchedTargets: [...binding.matchedTargets],
        conflicts: binding.conflicts.map((conflict) => ({ ...conflict })),
    });
    return {
        kind: report.kind === 'Vpd' ? 'Vpd' : 'Vmd',
        complete: report.complete,
        boneRecords: report.boneRecords,
        expressionRecords: report.expressionRecords,
        cameraRecords: report.cameraRecords,
        duplicates: [...report.duplicates],
        losses: report.losses.map((loss) => ({ ...loss })),
        framesPerSecond: report.framesPerSecond,
        bones: projectBinding(report.bones),
        morphs: projectBinding(report.morphs),
    };
}

/** Per-mesh first-person flag carried on the VRM first-person block. */
export interface FirstPersonMeshFlag {
    readonly mesh: number;
    readonly flag: string;
}

/** First-person settings retained from a legacy VRM block. */
export interface FirstPersonReport {
    readonly bone: number | null;
    readonly offset: readonly [number, number, number] | null;
    readonly meshFlags: readonly FirstPersonMeshFlag[];
}

/** One retained MToon material hint. */
export interface MtoonReport {
    readonly material: number;
    readonly shadeTexture: number | null;
    readonly outlineMode: string | null;
    readonly outlineWidth: number | null;
    readonly outlineColor: readonly [number, number, number, number] | null;
    readonly rimColor: readonly [number, number, number, number] | null;
    readonly rimLightingMix: number | null;
    readonly emissiveColor: readonly [number, number, number] | null;
}

/** Structured VRM sidecar report attached to a VRM import. */
export interface VrmImportReport {
    readonly schema: string;
    readonly name: string | null;
    readonly authors: readonly string[];
    readonly humanoidBones: number;
    readonly expressions: number;
    readonly hasLookAt: boolean;
    readonly springBoneGroups: number;
    readonly colliders: number;
    readonly hasFirstPerson: boolean;
    readonly firstPerson: FirstPersonReport | null;
    readonly mtoonMaterials: number;
    readonly mtoon: readonly MtoonReport[];
    readonly unknownExtensions: readonly string[];
    readonly losses: readonly string[];
}

/** Source scene records and losses. Use ImportedAsset.report for the actual editable result. */
export interface SceneImportReport {
    readonly format: string;
    readonly complete: boolean;
    readonly evaluable: boolean;
    readonly note: string;
    readonly objects: number;
    readonly meshes: number;
    readonly materials: number;
    readonly textures: number;
    readonly vertices: number;
    readonly faces: number;
    readonly losses: readonly PmxLossEntry[];
}

function toPublicVrm(report: NativeVrmReport): VrmImportReport {
    return {
        schema: report.schema,
        name: report.name,
        authors: [...report.authors],
        humanoidBones: report.humanoidBones,
        expressions: report.expressions,
        hasLookAt: report.hasLookAt,
        springBoneGroups: report.springBoneGroups,
        colliders: report.colliders,
        hasFirstPerson: report.hasFirstPerson,
        firstPerson: report.firstPerson
            ? {
                bone: report.firstPerson.bone,
                offset: report.firstPerson.offset ? [...report.firstPerson.offset] : null,
                meshFlags: report.firstPerson.meshFlags.map((flag) => ({ ...flag })),
            }
            : null,
        mtoonMaterials: report.mtoonMaterials,
        mtoon: report.mtoon.map((material) => ({ ...material })),
        unknownExtensions: [...report.unknownExtensions],
        losses: [...report.losses],
    };
}

function toPublicScene(report: NativeSceneReport): SceneImportReport {
    return {
        format: report.format,
        complete: report.complete,
        evaluable: report.evaluable,
        note: report.note,
        objects: report.objects,
        meshes: report.meshes,
        materials: report.materials,
        textures: report.textures,
        vertices: report.vertices,
        faces: report.faces,
        losses: report.losses.map((entry) => ({ ...entry })),
    };
}

/** The new project and the report of the import that produced it. */
export interface ImportedAsset {
    readonly project: Project;
    readonly report: ImportReport;
    /** Structured PMX loss, material and texture report; absent for other imports. */
    readonly pmx: PmxImportReport | null;
    /** Structured VMD/VPD companion report; absent for mesh imports. */
    readonly companion: CompanionReport | null;
    /** Structured VRM sidecar report; absent for non-VRM imports. */
    readonly vrm: VrmImportReport | null;
    /** Structured third-party scene container report; absent for non-scene imports. */
    readonly scene: SceneImportReport | null;
}

/** Imports an OBJ, GLB or PMX asset as a fresh project. */
export async function importAsset(request: ImportAssetRequest): Promise<ImportedAsset> {
    if (request.signal?.aborted) {
        throw new Error('cancelled: the import was aborted before it started');
    }
    const format = request.format.toLowerCase();
    const allowed: readonly ImportFormat[] = ['obj', 'glb', 'pmx', 'gltf', 'stl', 'mqo', 'pmd', 'fbx', 'vrm', 'vmd', 'vpd', 'blend', 'ma', 'mb', 'unitypackage', 'max', 'c4d', 'dae', 'ply', '3ds', '3mf', 'x3d', 'wrl', 'vrml', 'off', 'ac', 'ac3d', 'amf', 'ms3d', 'usda', 'dxf', 'vox', 'x', 'lwo', 'md2', 'ase', 'smd', 'ogre', 'irrmesh', 'md3', 'md5mesh', 'b3d', 'mdl', 'ogex', 'iv', 'inventor', 'pov', 'nff', 'xgl', 'q3bsp', 'q3', 'bsp', 'vtk', 'medit', 'mesh', 'q2bsp', 'q2', 'dff', 'mdc', 'usdz'];
    if (!(allowed as readonly string[]).includes(format)) {
        throw new Error(`invalid_input: import format \`${request.format}\` is not \`obj\`, \`glb\`, \`pmx\`, \`gltf\`, \`stl\`, \`mqo\`, \`pmd\`, \`fbx\`, \`vrm\`, \`vmd\`, \`vpd\`, \`blend\`, \`ma\`, \`mb\`, \`unitypackage\`, \`max\`, \`c4d\`, \`dae\`, \`ply\`, \`3ds\`, \`3mf\`, \`x3d\`, \`wrl\`, \`off\`, \`ac\`, \`amf\`, \`ms3d\`, \`usda\`, \`dxf\`, \`vox\`, \`x\`, \`lwo\`, \`md2\`, \`ase\`, \`smd\`, \`ogre\`, \`irrmesh\`, \`md3\`, \`md5mesh\`, \`b3d\`, \`mdl\`, \`ogex\`, \`iv\`, \`pov\`, \`nff\`, \`xgl\`, \`q3bsp\`, \`vtk\`, \`medit\`, \`q2bsp\`, \`dff\`, \`mdc\` or \`usdz\``);
    }
    const bytes = request.source instanceof Uint8Array ? request.source : new Uint8Array(request.source);
    const resources = Object.entries(request.resources ?? {}).map(([path, data]) => ({
        path,
        bytes: data instanceof Uint8Array ? data : new Uint8Array(data as ArrayBuffer),
    }));
    const answer: NativeImportAssetAnswer = native.docImportAsset(format, bytes, resources, request.strict, request.sourcePath, request.assetEntry);
    return {
        project: Project.open(answer.document),
        report: {
            definitions: answer.report.definitions,
            objects: answer.report.objects,
            materials: answer.report.materials,
            vertices: answer.report.vertices,
            faces: answer.report.faces,
            uvCorners: answer.report.uvCorners,
            joints: answer.report.joints,
            textures: answer.report.textures,
            animations: answer.report.animations,
            warnings: answer.report.warnings,
        },
        pmx: answer.pmx ? toPublicPmx(answer.pmx) : null,
        companion: answer.companion ? toPublicCompanion(answer.companion) : null,
        vrm: answer.vrm ? toPublicVrm(answer.vrm) : null,
        scene: answer.scene ? toPublicScene(answer.scene) : null,
    };
}

/** Prepares and adds an editable VPD pose clip to an imported PMX project. */
export function importVpdPose(project: Project, source: ArrayBuffer | Uint8Array, name: string): Clip {
    const base = project.revision;
    const bytes = source instanceof Uint8Array ? source : new Uint8Array(source);
    const snapshot = Buffer.from(project.save()).toString('utf8');
    const clip: Clip = JSON.parse(native.docPrepareVpdClip(snapshot, bytes, name));
    project.edit([{ kind: 'clip-add', clip }], { base });
    return clip;
}

/** Adds a 30 fps VMD model action to an explicitly chosen PMX project. */
export function importVmdMotion(project: Project, source: ArrayBuffer | Uint8Array, name: string): Clip {
    const base = project.revision;
    const bytes = source instanceof Uint8Array ? source : new Uint8Array(source);
    const snapshot = Buffer.from(project.save()).toString('utf8');
    const { vmdMotion, ...record } = JSON.parse(native.docPrepareVmdClip(snapshot, bytes, name));
    const clip: Clip = { ...record, tracks: record.tracks ?? [], vmdMotionJson: JSON.stringify(vmdMotion) };
    project.edit([{ kind: 'clip-add', clip }], { base });
    return clip;
}

/** A committed take and any source channels that were not evaluated. */
export interface VrmaMotionResult {
    readonly clip: Clip;
    readonly warnings: readonly string[];
}

/** Adds an independent VRM Animation 1.0 action to an imported VRM 1.0 project. */
export function importVrmaMotion(
    project: Project,
    source: Uint8Array | ArrayBuffer,
    options: { readonly name: string; readonly take?: number; readonly strict?: boolean },
): VrmaMotionResult {
    const take = options.take ?? 0;
    if (!Number.isInteger(take) || take < 0 || take > 0xffff_ffff) {
        throw new Error('invalid_input: VRMA take must be a nonnegative 32-bit integer');
    }
    const base = project.revision;
    const bytes = source instanceof Uint8Array ? source : new Uint8Array(source);
    const snapshot = Buffer.from(project.save()).toString('utf8');
    const result = JSON.parse(native.docPrepareVrmaClip(snapshot, bytes, options.name, take, options.strict ?? false));
    const { timedMotion, ...record } = result.clip;
    const clip: Clip = { ...record, tracks: [], timedMotionJson: JSON.stringify(timedMotion) };
    project.edit([{ kind: 'clip-add', clip }], { base });
    return { clip, warnings: result.warnings };
}

/** BVH action retargeted onto an existing project's skeleton. */
export interface BvhMotionResult {
    readonly clip: Clip;
    readonly warnings: readonly string[];
    readonly unboundJoints: readonly string[];
    readonly frameCount: number;
    readonly sourceFps: number;
}

/**
 * Binds a BVH action onto an existing project skeleton in Rust.
 *
 * Rotation channels compose in their exact `CHANNELS` order into BVH world
 * rotations and apply as world-space deltas over each mapped target joint's
 * rest world orientation. Omit `jointMap` to match joint names exactly, or pass
 * a non-empty `{ bvhJoint: targetJoint }` map for cross-naming binding (e.g. Daz
 * `hip`/`lThigh` onto FBX `Hips`/`LeftUpperLeg`). Only the root's position
 * channels are retargeted, offset from source frame 0 and scaled by
 * `positionScale` (auto-estimated from root rest height when omitted). Non-strict
 * mode records unbound joints and skipped non-root positions in `warnings` and
 * `unboundJoints`; `strict` rejects them.
 */
export function importBvhMotion(
    project: Project,
    source: Uint8Array | ArrayBuffer,
    options: { readonly name: string; readonly jointMap?: Readonly<Record<string, string>>; readonly positionScale?: number; readonly strict?: boolean },
): BvhMotionResult {
    if (options.positionScale !== undefined && (!Number.isFinite(options.positionScale) || options.positionScale <= 0)) {
        throw new Error('invalid_input: BVH positionScale must be a finite positive number');
    }
    const base = project.revision;
    const bytes = source instanceof Uint8Array ? source : new Uint8Array(source);
    const jointMapJson = options.jointMap === undefined ? undefined : JSON.stringify(options.jointMap);
    const snapshot = Buffer.from(project.save()).toString('utf8');
    const result = JSON.parse(native.docPrepareBvhClip(snapshot, bytes, options.name, jointMapJson, options.positionScale, options.strict ?? false));
    const { timedMotion, ...record } = result.clip;
    const clip: Clip = { ...record, tracks: [], timedMotionJson: JSON.stringify(timedMotion) };
    project.edit([{ kind: 'clip-add', clip }], { base });
    return {
        clip,
        warnings: result.warnings,
        unboundJoints: result.unboundJoints,
        frameCount: result.frameCount,
        sourceFps: result.sourceFps,
    };
}

/** Options for binding a Maya source scene's evaluated motion graph onto an existing project skeleton. */
export interface MayaSourceMotionOptions {
    readonly name: string;
    readonly jointMap?: Readonly<Record<string, string>>;
    readonly startFrame?: number;
    readonly endFrame?: number;
    readonly step?: number;
    readonly strict?: boolean;
}

/** Maya source-scene motion bound as a `TimedMotion` clip, plus evaluation diagnostics. */
export interface MayaSourceMotionResult {
    readonly clip: Clip;
    readonly warnings: readonly string[];
    readonly unboundJoints: readonly string[];
    readonly frameCount: number;
    readonly sourceFps: number;
    readonly startFrame: number;
    readonly endFrame: number;
    readonly cycles: readonly string[];
    readonly unsupported: readonly string[];
    readonly translationTracks: number;
}

/**
 * Binds source Maya `.ma` `animCurve` channels, constraints and NURBS point
 * queries onto an existing project skeleton in Rust.
 *
 * Curves and the dependency graph are evaluated natively per frame; source world
 * rotations are converted into local pose rotations on the target skeleton and
 * stored in `TimedMotion.rotations`. Source world positions are converted into
 * translation offsets on `TimedMotion.translations` (root offsets in skeleton
 * space, child offsets in the parent's rest local frame), so root travel, pelvis
 * bob and stretch are driven alongside rotation. Bound joints whose offset stays
 * within one micron across the clip do not get a translation track, and
 * `translationTracks` reports how many tracks were written. Omit `jointMap` to
 * match source node names to target joint names exactly, or pass a
 * `{ mayaNode: targetJoint }` map. `strict` rejects unbound joints, dependency
 * cycles and unsupported evaluations; non-strict mode reports them in
 * `warnings`, `unboundJoints`, `cycles` and `unsupported`.
 */
export function importMayaSourceMotion(
    project: Project,
    source: Uint8Array | ArrayBuffer,
    options: MayaSourceMotionOptions,
): MayaSourceMotionResult {
    for (const key of ['startFrame', 'endFrame', 'step'] as const) {
        const value = options[key];
        if (value !== undefined && !Number.isFinite(value)) {
            throw new Error(`invalid_input: Maya source motion ${key} must be finite`);
        }
    }
    if (options.step !== undefined && options.step <= 0) {
        throw new Error('invalid_input: Maya source motion step must be positive');
    }
    const base = project.revision;
    const bytes = source instanceof Uint8Array ? source : new Uint8Array(source);
    const optionsJson: Record<string, unknown> = {};
    if (options.jointMap !== undefined) optionsJson.jointMap = options.jointMap;
    if (options.startFrame !== undefined) optionsJson.startFrame = options.startFrame;
    if (options.endFrame !== undefined) optionsJson.endFrame = options.endFrame;
    if (options.step !== undefined) optionsJson.step = options.step;
    optionsJson.strict = options.strict ?? false;
    const snapshot = Buffer.from(project.save()).toString('utf8');
    const result = JSON.parse(native.docPrepareMayaSourceClip(snapshot, bytes, options.name, JSON.stringify(optionsJson)));
    const { timedMotion, ...record } = result.clip;
    const clip: Clip = { ...record, tracks: [], timedMotionJson: JSON.stringify(timedMotion) };
    project.edit([{ kind: 'clip-add', clip }], { base });
    return {
        clip,
        warnings: result.warnings,
        unboundJoints: result.unboundJoints,
        frameCount: result.frameCount,
        sourceFps: result.sourceFps,
        startFrame: result.startFrame,
        endFrame: result.endFrame,
        cycles: result.cycles,
        unsupported: result.unsupported,
        translationTracks: result.translationTracks,
    };
}

/** Binds an original FBX action to the rig imported from its model FBX. */
export function importFbxMotion(
    project: Project,
    options: { readonly model: Uint8Array; readonly action: Uint8Array; readonly name: string; readonly stack?: string },
): Clip {
    const base = project.revision;
    const snapshot = Buffer.from(project.save()).toString('utf8');
    const { fbxMotion, ...record } = JSON.parse(native.docPrepareFbxClip(snapshot, options.model, options.action, options.name, options.stack));
    const clip: Clip = { ...record, tracks: [], fbxMotionJson: JSON.stringify(fbxMotion) };
    project.edit([{ kind: 'clip-add', clip }], { base });
    return clip;
}
