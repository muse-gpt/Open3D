import type { Command, Commit, ModelPortRecord, ModelRecord, Trs, VertexWeights } from './document.js';
import { native } from './native.js';
import type { FaceControlPatch } from './native.js';
import type { Project } from './project.js';

/** A numeric parameter declaration for a reusable model module. */
export interface NumericParamSpec {
    readonly kind: 'length' | 'scalar' | 'count';
    readonly default: number;
    readonly min?: number;
    readonly max?: number;
    readonly unit?: string;
    readonly note?: string;
}

/** A colour parameter declaration: `#rrggbb` or `#rrggbbaa`. */
export interface ColorParamSpec {
    readonly kind: 'color';
    readonly default: string;
    readonly note?: string;
}

/** One module parameter: numeric with optional bounds, or an sRGB colour. */
export type ModelParamSpec = NumericParamSpec | ColorParamSpec;

/** Builds the numeric and colour parameter kinds. */
export const param = {
    length(options: Omit<NumericParamSpec, 'kind'>): NumericParamSpec {
        return Object.freeze({ kind: 'length', ...options });
    },
    scalar(options: Omit<NumericParamSpec, 'kind'>): NumericParamSpec {
        return Object.freeze({ kind: 'scalar', ...options });
    },
    count(options: Omit<NumericParamSpec, 'kind'>): NumericParamSpec {
        return Object.freeze({ kind: 'count', ...options });
    },
    color(options: Omit<ColorParamSpec, 'kind'>): ColorParamSpec {
        return Object.freeze({ kind: 'color', ...options });
    },
} as const;

export type ModelParams = Readonly<Record<string, ModelParamSpec>>;
type ParamValueFor<S> = S extends { readonly kind: 'color' } ? string : number;
export type ParamValues<P extends ModelParams> = { readonly [K in keyof P]: ParamValueFor<P[K]> };

/** A named anchor in model space where another module can attach. */
export interface ModelPort {
    readonly point: readonly [number, number, number];
    readonly normal?: readonly [number, number, number];
    readonly up?: readonly [number, number, number];
    readonly rotation?: readonly [number, number, number, number];
    /** Capability this port provides; defaults to its declared name. */
    readonly capability?: string;
    /** Interface version of the capability; defaults to one. */
    readonly version?: number;
}

export interface ModelBuildOutput {
    readonly ports?: Readonly<Record<string, ModelPort>>;
}

/** Context handed to one model build; every edit lands in the host project. */
export interface ModelContext {
    /** Stable namespace and key path of this module instance. */
    readonly namespace: string;
    /** Runs authoring commands in model space; names are prefixed and coordinates placed. */
    edit(commands: readonly Command[]): Commit;
    /** A local attachment point, so a parent can pass it as `at` to `place`. */
    port(point: readonly [number, number, number], options?: Omit<ModelPort, 'point'>): ModelPort;
    /** Places a child module at a local port or offset; returns its host-space ports. */
    place<P extends ModelParams>(definition: ModelDef<P>, options?: ModelPlaceOptions<P>): ModelInstanceRef;
    /** Forwards a child port explicitly into the parent's public ports. */
    forward<P extends ModelParams>(instance: ModelInstanceRef, port: string): ModelPort;
}

export interface ModelPlaceOptions<P extends ModelParams> {
    /** Stable local instance key; defaults to the last segment of the model key. */
    readonly key?: string;
    readonly params?: Partial<ParamValues<P>>;
    /** Character authoring enforces calibrated controls; asset authoring is free but may lose calibration. */
    readonly mode?: ModelEditMode;
    /** Parent attachment port; its point is in the parent module's space. */
    readonly at?: ModelPort;
    /** Extra offset and turn relative to the attachment. */
    readonly local?: {
        readonly translation?: readonly [number, number, number];
        readonly rotation?: readonly [number, number, number, number];
    };
}

/** Whether an edit speaks as a calibrated character author or a free asset author. */
export type ModelEditMode = 'character' | 'asset';

/** Whether a placed character still satisfies the calibrated face domain. */
export type ModelCalibration = 'calibrated' | 'uncalibrated';

/** A placed module instance addressed by a stable key path. */
export interface ModelInstanceRef {
    readonly key: string;
    readonly path: string;
    readonly definitionKey: string;
    readonly params: Readonly<Record<string, number | string>>;
    readonly calibration: ModelCalibration;
    readonly ports: Readonly<Record<string, ModelPort>>;
    readonly objects: readonly number[];
    readonly definitions: readonly number[];
}

/** Authoring specification of one reusable model module. */
export interface ModelSpecification<P extends ModelParams> {
    readonly key: string;
    /** Optional part slot shared by swappable definitions, such as one hair family. */
    readonly slot?: string;
    /** Optional source revision of this asset, recorded in saved presets. */
    readonly revision?: string;
    readonly params?: P;
    readonly build: (m: ModelContext, values: ParamValues<P>) => void | ModelBuildOutput;
}

/** Immutable reusable model definition. */
export interface ModelDef<P extends ModelParams = ModelParams> {
    readonly kind: 'ModelDef';
    readonly key: string;
    readonly slot?: string;
    readonly revision: string;
    readonly params: P;
    readonly build: (m: ModelContext, values: ParamValues<P>) => void | ModelBuildOutput;
}

/**
 * Declares an immutable model module: a stable asset key, numeric parameters
 * and a synchronous builder that only uses the passed context.
 */
export function defineModel<P extends ModelParams>(specification: ModelSpecification<P>): ModelDef<P> {
    if (!/^[a-z0-9][a-z0-9/_-]*$/i.test(specification.key)) {
        throw new RangeError(`model key \`${specification.key}\` must be a stable slash path`);
    }
    const definition: ModelDef<P> = Object.freeze({
        kind: 'ModelDef' as const,
        key: specification.key,
        ...(specification.slot ? { slot: specification.slot } : {}),
        revision: specification.revision ?? '1',
        params: Object.freeze({ ...(specification.params ?? {}) }) as P,
        build: specification.build,
    });
    definedModels.set(specification.key, definition as unknown as ModelDef<ModelParams>);
    return definition;
}

/** Resolves one registered model definition by its asset key. */
export function lookupModelDefinition(key: string): ModelDef<ModelParams> | undefined {
    return definedModels.get(key);
}

/** Lists every model definition registered in this process, in declaration order. */
export function registeredModelDefinitions(): readonly ModelDef<ModelParams>[] {
    return [...definedModels.values()];
}

/** Resolves one parameter set over a definition's declared defaults. */
export function resolveModelParams(definition: ModelDef<ModelParams>, overrides?: Readonly<Record<string, number | string>>): Record<string, number | string> {
    return resolveParams(definition, overrides as Partial<ParamValues<ModelParams>> | undefined);
}

/** Parameter overrides accepted by the options-shaped reconfigure call. */
export interface ModelReconfigureOptions {
    readonly params?: Readonly<Record<string, number | string>>;
    /** Parameter names explicitly returned to their definition default or parent value. */
    readonly resetParams?: readonly string[];
    /**
     * Carry skin weights, clips, face materials and placement overrides from
     * the old parts to the rebuilt parts by name. Defaults to false, which
     * refuses the rebuild whenever a clip or placement still references them.
     */
    readonly preserve?: boolean;
    /** Defaults to `character`: calibrated controls are enforced before any rebuild. */
    readonly mode?: ModelEditMode;
}

/** Options for swapping one root model instance to another registered definition. */
export interface ModelReplaceOptions<P extends ModelParams = ModelParams> {
    readonly params?: Partial<ParamValues<P>>;
    /** See {@link ModelReconfigureOptions.preserve}. */
    readonly preserve?: boolean;
    /** Defaults to `character`: calibrated controls are enforced before any rebuild. */
    readonly mode?: ModelEditMode;
}

type Rigid = { readonly translation: readonly [number, number, number]; readonly rotation: readonly [number, number, number, number] };
const IDENTITY_RIGID: Rigid = { translation: [0, 0, 0], rotation: [0, 0, 0, 1] };
/** Commands that allocate a new definition and answer its local id. */
const DEFINITION_COMMAND_KINDS = new Set([
    'add-mesh',
    'add-boxy',
    'loft',
    'sweep',
    'add-tube',
    'add-profile-grid',
    'add-ruled-patch',
    'add-ellipsoid-patch',
    'add-ellipsoid-shell',
    'add-ellipsoid',
    'add-strand',
    'add-hair-card',
    'add-bezier-tube',
]);

/** Transforms one batch of points and directions in the native geometry crate. */
function transformBatch(
    rigid: Rigid,
    points: readonly (readonly number[])[],
    vectors: readonly (readonly number[])[],
): { points: [number, number, number][]; vectors: [number, number, number][] } {
    if (points.length === 0 && vectors.length === 0) return { points: [], vectors: [] };
    return native.transformRigid({ frame: rigid, points, vectors });
}

/** Composes one outer rigid frame with a batch of inner frames, natively. */
function composeBatch(outer: Rigid, inners: readonly Rigid[]): Rigid[] {
    if (inners.length === 0) return [];
    return native.composeRigid({ outer, inners }).frames;
}

function rigidPoint(rigid: Rigid, point: readonly number[]): [number, number, number] {
    return transformBatch(rigid, [point], []).points[0]!;
}

function rigidVector(rigid: Rigid, vector: readonly number[]): [number, number, number] {
    return transformBatch(rigid, [], [vector]).vectors[0]!;
}

function rigidCompose(outer: Rigid, inner: Rigid): Rigid {
    return composeBatch(outer, [inner])[0]!;
}

function asRigid(options: {
    readonly at?: ModelPort;
    readonly local?: ModelPlaceOptions<ModelParams>['local'];
}): Rigid {
    let rigid: Rigid = IDENTITY_RIGID;
    if (options.at) {
        const rotation = options.at.rotation ?? [0, 0, 0, 1];
        rigid = { translation: options.at.point, rotation };
    }
    if (options.local) {
        const translation = options.local.translation ?? [0, 0, 0];
        const rotation = options.local.rotation ?? [0, 0, 0, 1];
        const localRigid: Rigid = { translation, rotation };
        rigid = rigidCompose(rigid, localRigid);
    }
    return rigid;
}

function prefix(namespace: string, name: unknown): string | undefined {
    return typeof name === 'string' ? `${namespace}/${name}` : undefined;
}

function composePlaceTrs(rigid: Rigid, trs: Record<string, unknown> | undefined): Record<string, unknown> {
    const source = trs ?? {};
    const translation = (source.translation as readonly number[] | undefined) ?? [0, 0, 0];
    const rotation = (source.rotation as readonly number[] | undefined) ?? [0, 0, 0, 1];
    const pivot = (source.pivot as readonly number[] | undefined) ?? [0, 0, 0];
    const shifted: [number, number, number] = [
        translation[0]! + pivot[0]!,
        translation[1]! + pivot[1]!,
        translation[2]! + pivot[2]!,
    ];
    const [placed] = composeBatch(rigid, [{ translation: shifted, rotation: rotation as Rigid['rotation'] }]);
    return {
        ...source,
        translation: placed!.translation,
        rotation: placed!.rotation,
        pivot,
    };
}

function mapLocalId(value: unknown, table: readonly number[]): unknown {
    if (typeof value !== 'number' || !Number.isInteger(value) || value < 0 || value >= table.length) return value;
    return table[value]!;
}

/** Local model-space ids become host ids when a command leaves the module. */
function remapLocalReferences(next: Record<string, unknown>, definitions: readonly number[], objects: readonly number[]): void {
    if ('definition' in next) next.definition = mapLocalId(next.definition, definitions);
    if ('object' in next) next.object = mapLocalId(next.object, objects);
    if (next.kind === 'clip-add') {
        const clip = next.clip as Record<string, unknown>;
        if (Array.isArray(clip.morphs)) {
            clip.morphs = (clip.morphs as readonly Record<string, unknown>[]).map((track) => ({
                ...track,
                definition: mapLocalId(track.definition, definitions),
            }));
        }
    }
}

/** Rewrites one model-space command into host space with a namespace prefix. */
function rewrite(command: Command, namespace: string, rigid: Rigid, definitions: readonly number[], objects: readonly number[]): Command {
    const source = command as unknown as Record<string, unknown>;
    const kind = source.kind as string;
    const next: Record<string, unknown> = { ...source };
    // Morph names live inside one definition, so they stay unprefixed; only
    // definitions, placements, materials and joints carry the module namespace.
    if (typeof source.name === 'string' && kind !== 'morph-field-add' && kind !== 'morph-rotate-add') {
        next.name = prefix(namespace, source.name);
    }
    remapLocalReferences(next, definitions, objects);
    switch (kind) {
        case 'place': {
            next.transform = composePlaceTrs(rigid, source.transform as Record<string, unknown> | undefined);
            break;
        }
        case 'transform-object': {
            next.transform = composePlaceTrs(rigid, source.transform as Record<string, unknown> | undefined);
            break;
        }
        case 'skeleton-set': {
            const joints = (source.joints as readonly Record<string, unknown>[]).map((joint) => ({
                ...joint,
                name: prefix(namespace, joint.name),
                parent: typeof joint.parent === 'string' ? prefix(namespace, joint.parent) : joint.parent,
            }) as Record<string, unknown>);
            const points: (readonly number[])[] = [];
            const vectors: (readonly number[])[] = [];
            for (const joint of joints) {
                points.push(joint.head as readonly number[], joint.tail as readonly number[]);
                vectors.push(joint.up as readonly number[]);
            }
            const transformed = transformBatch(rigid, points, vectors);
            next.joints = joints.map((joint, index) => ({
                ...joint,
                head: transformed.points[index * 2],
                tail: transformed.points[index * 2 + 1],
                up: transformed.vectors[index],
            }));
            break;
        }
        case 'clip-add': {
            const clip = source.clip as Record<string, unknown>;
            const rewritten: Record<string, unknown> = { ...clip };
            if (Array.isArray(clip.tracks)) {
                rewritten.tracks = (clip.tracks as readonly Record<string, unknown>[]).map((track) => ({
                    ...track,
                    joint: prefix(namespace, track.joint),
                }));
            }
            if (Array.isArray(clip.translations)) {
                rewritten.translations = (clip.translations as readonly Record<string, unknown>[]).map((track) => ({
                    ...track,
                    joint: prefix(namespace, track.joint),
                }));
            }
            if (Array.isArray(clip.objects)) {
                const tracks = clip.objects as readonly Record<string, unknown>[];
                const keys = tracks.flatMap((track) => track.keys as readonly Record<string, unknown>[]);
                const offsets = transformBatch(rigid, [], keys.map((key) => key.offset as readonly number[])).vectors;
                let cursor = 0;
                rewritten.objects = tracks.map((track) => ({
                    ...track,
                    object: prefix(namespace, track.object),
                    keys: (track.keys as readonly Record<string, unknown>[]).map((key) => ({
                        ...key,
                        offset: offsets[cursor++],
                    })),
                }));
            }
            if (Array.isArray(clip.morphs)) {
                rewritten.morphs = (clip.morphs as readonly Record<string, unknown>[]).map((track) => ({
                    ...track,
                    definition: mapLocalId(track.definition, definitions),
                }));
            }
            next.clip = rewritten;
            break;
        }
        default:
            // Geometry, morphs and vertex tools author in definition-local
            // space; the placement transform composed above carries them into
            // the host once, so their coordinates are left untouched.
            break;
    }
    return next as unknown as Command;
}

function resolveParams<P extends ModelParams>(
    definition: ModelDef<P>,
    overrides: Partial<ParamValues<P>> | undefined,
): Record<string, number | string> {
    const values: Record<string, number | string> = {};
    for (const [name, spec] of Object.entries(definition.params)) {
        if (spec.kind === 'color') {
            const supplied = (overrides as Record<string, string | undefined> | undefined)?.[name];
            const value = supplied ?? spec.default;
            if (typeof value !== 'string' || !/^#[0-9a-f]{6}([0-9a-f]{2})?$/i.test(value)) {
                throw new RangeError(`model \`${definition.key}\`: parameter \`${name}\` must be a #rrggbb colour`);
            }
            values[name] = value;
            continue;
        }
        const supplied = (overrides as Record<string, number | undefined> | undefined)?.[name];
        const value = supplied ?? spec.default;
        if (!Number.isFinite(value)) {
            throw new RangeError(`model \`${definition.key}\`: parameter \`${name}\` is not a finite number`);
        }
        if (spec.kind === 'count' && !Number.isInteger(value)) {
            throw new RangeError(`model \`${definition.key}\`: parameter \`${name}\` must be an integer`);
        }
        if (spec.min !== undefined && value < spec.min) {
            throw new RangeError(`model \`${definition.key}\`: parameter \`${name}\` ${value} is below ${spec.min}`);
        }
        if (spec.max !== undefined && value > spec.max) {
            throw new RangeError(`model \`${definition.key}\`: parameter \`${name}\` ${value} is above ${spec.max}`);
        }
        values[name] = value;
    }
    for (const name of Object.keys(overrides ?? {})) {
        if (!(name in definition.params)) throw new RangeError(`model \`${definition.key}\`: unknown parameter \`${name}\``);
    }
    return values;
}

function lastSegment(key: string): string {
    const parts = key.split('/');
    return parts[parts.length - 1]!;
}

/** Internal persistent placement and port metadata kept beside the public record. */
interface InstanceMeta {
    root?: Trs;
    attachment?: { host: string; port: string; capability?: string; version?: number; offset: Trs };
    /** Local-space ports kept for persistence, including hidden attachment anchors. */
    localPorts: Record<string, ModelPortRecord>;
    calibration?: ModelCalibration;
    /** Reserved domain parameters such as the character wardrobe state. */
    reservedParams?: Record<string, number | string>;
    /** Parameters explicitly authored on this instance; the rest inherit defaults. */
    explicitParams?: Set<string>;
}

const CALIBRATION_PARAM = '$o3d/calibration';
const EXPLICIT_PARAM_PREFIX = '$o3d/explicit.';
const FACE_CONTROL_KEYS = ['eyeSpacing', 'eyeSize', 'eyeCornerTilt', 'mouthWidth', 'mouthNeutralLift', 'mouthCorner', 'irisColor'] as const;

interface ParamDeclaringDefinition {
    readonly params: Readonly<Record<string, ModelParamSpec>>;
}

function facePatchFor(definition: ParamDeclaringDefinition, params: Readonly<Record<string, number | string>>): FaceControlPatch | null {
    const keys = FACE_CONTROL_KEYS.filter((key) => key in definition.params && params[key] !== undefined);
    if (keys.length === 0) return null;
    const patch: Record<string, number | string> = {};
    for (const key of keys) {
        const value = params[key];
        if (key === 'irisColor') {
            if (typeof value === 'string') patch[key] = value;
        }
        else if (typeof value === 'number') patch[key] = value;
    }
    return patch as FaceControlPatch;
}

function faceCalibrationFor(definition: ParamDeclaringDefinition, params: Readonly<Record<string, number | string>>): ModelCalibration {
    const patch = facePatchFor(definition, params);
    if (!patch) return 'calibrated';
    try {
        native.faceValidateControls({ patch });
        return 'calibrated';
    }
    catch {
        return 'uncalibrated';
    }
}

function assertFaceCalibration(definition: ParamDeclaringDefinition, params: Readonly<Record<string, number | string>>, label: string): void {
    const patch = facePatchFor(definition, params);
    if (!patch) return;
    try {
        native.faceValidateControls({ patch });
    }
    catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        throw new RangeError(`${label}: ${message}`);
    }
}

const registry = new WeakMap<Project, Map<string, ModelInstanceRef>>();
const metaByRef = new WeakMap<ModelInstanceRef, InstanceMeta>();
const definedModels = new Map<string, ModelDef<ModelParams>>();
let placementDepth = 0;

function localPortRecord(name: string, port: ModelPort): ModelPortRecord {
    return {
        name,
        point: port.point,
        ...(port.normal ? { normal: port.normal } : {}),
        ...(port.up ? { up: port.up } : {}),
        ...(port.rotation ? { rotation: port.rotation } : {}),
        ...(port.capability ? { capability: port.capability } : {}),
        ...(port.version !== undefined ? { version: port.version } : {}),
    };
}

function portFromRecord(port: ModelPortRecord): ModelPort {
    return {
        point: port.point,
        ...(port.normal ? { normal: port.normal } : {}),
        ...(port.up ? { up: port.up } : {}),
        ...(port.rotation ? { rotation: port.rotation } : {}),
        ...(port.capability ? { capability: port.capability } : {}),
        ...(port.version !== undefined ? { version: port.version } : {}),
    };
}

function recordOf(reference: ModelInstanceRef): ModelRecord {
    const meta = metaByRef.get(reference);
    const localPorts = meta?.localPorts ?? {};
    const params: ModelRecord['params'][number][] = Object.entries(reference.params).map(([name, value]) =>
        typeof value === 'number' ? { name, number: value } : { name, color: value },
    );
    if (reference.calibration === 'uncalibrated') params.push({ name: CALIBRATION_PARAM, number: 0 });
    for (const name of [...(meta?.explicitParams ?? [])].sort()) {
        params.push({ name: `${EXPLICIT_PARAM_PREFIX}${name}`, number: 1 });
    }
    for (const [name, value] of Object.entries(meta?.reservedParams ?? {})) {
        params.push(typeof value === 'number' ? { name, number: value } : { name, color: value });
    }
    return {
        key: reference.key,
        path: reference.path,
        definitionKey: reference.definitionKey,
        params,
        ports: Object.values(localPorts),
        objects: [...reference.objects],
        definitions: [...reference.definitions],
        ...(meta?.root ? { root: meta.root } : {}),
        ...(meta?.attachment
            ? {
                  host: meta.attachment.host,
                  port: meta.attachment.port,
                  ...(meta.attachment.capability ? { portCapability: meta.attachment.capability } : {}),
                  ...(meta.attachment.version !== undefined ? { portVersion: meta.attachment.version } : {}),
                  offset: meta.attachment.offset,
              }
            : {}),
    };
}

function referenceFrom(record: ModelRecord, worldPorts?: Readonly<Record<string, ModelPort>>): ModelInstanceRef {
    const params: Record<string, number | string> = {};
    let calibration: ModelCalibration = 'calibrated';
    const reservedParams: Record<string, number | string> = {};
    const explicitParams = new Set<string>();
    for (const entry of record.params) {
        if (entry.name === CALIBRATION_PARAM) {
            if (entry.number === 0) calibration = 'uncalibrated';
            continue;
        }
        if (entry.name.startsWith(EXPLICIT_PARAM_PREFIX)) {
            explicitParams.add(entry.name.slice(EXPLICIT_PARAM_PREFIX.length));
            continue;
        }
        if (entry.name.startsWith('$o3d/')) {
            if (entry.name.startsWith('$o3d/outfit.')) {
                if (entry.number !== undefined) reservedParams[entry.name] = entry.number;
                else if (entry.color !== undefined) reservedParams[entry.name] = entry.color;
            }
            continue;
        }
        if (entry.number !== undefined) params[entry.name] = entry.number;
        else if (entry.color !== undefined) params[entry.name] = entry.color;
    }
    const localPorts: Record<string, ModelPortRecord> = {};
    for (const port of record.ports) localPorts[port.name] = { ...port };
    const ports: Record<string, ModelPort> = {};
    if (worldPorts) {
        for (const [name, port] of Object.entries(worldPorts)) {
            if (!name.startsWith('$o3d/')) ports[name] = port;
        }
    }
    else {
        for (const [name, port] of Object.entries(localPorts)) {
            if (!name.startsWith('$o3d/')) ports[name] = portFromRecord(port);
        }
    }
    const reference: ModelInstanceRef = Object.freeze({
        key: record.key,
        path: record.path,
        definitionKey: record.definitionKey,
        params: Object.freeze(params),
        calibration,
        ports: Object.freeze(ports),
        objects: Object.freeze([...record.objects]),
        definitions: Object.freeze([...record.definitions]),
    });
    metaByRef.set(reference, {
        localPorts,
        calibration,
        ...(Object.keys(reservedParams).length > 0 ? { reservedParams } : {}),
        ...(explicitParams.size > 0 ? { explicitParams } : {}),
        ...(record.root ? { root: record.root } : {}),
        ...(record.host && record.port
            ? {
                  attachment: {
                      host: record.host,
                      port: record.port,
                      ...(record.portCapability ? { capability: record.portCapability } : {}),
                      ...(record.portVersion !== undefined ? { version: record.portVersion } : {}),
                      offset: record.offset ?? { translation: [0, 0, 0], rotation: [0, 0, 0, 1] },
                  },
              }
            : {}),
    });
    return reference;
}

function graphPortsByPath(project: Project): Map<string, Record<string, ModelPort>> {
    const result = new Map<string, Record<string, ModelPort>>();
    for (const entry of native.docModelGraph(project.current().text)) {
        const ports: Record<string, ModelPort> = {};
        for (const port of entry.ports) {
            ports[port.name] = {
                point: port.point,
                ...(port.normal ? { normal: port.normal } : {}),
                ...(port.up ? { up: port.up } : {}),
                ...(port.rotation ? { rotation: port.rotation } : {}),
                capability: port.capability,
                version: port.version,
            };
        }
        result.set(entry.path, ports);
    }
    return result;
}

function rebuildRegistry(project: Project): Map<string, ModelInstanceRef> {
    const worldPorts = graphPortsByPath(project);
    const map = new Map<string, ModelInstanceRef>();
    for (const record of project.current().models()) {
        map.set(record.path, referenceFrom(record, worldPorts.get(record.path) ?? {}));
    }
    registry.set(project, map);
    return map;
}

function registryOf(project: Project): Map<string, ModelInstanceRef> {
    let map = registry.get(project);
    if (!map) map = rebuildRegistry(project);
    return map;
}

function persistModels(project: Project, before: Command[] = [], after: Command[] = []): void {
    const entries = [...registryOf(project).values()];
    const commands: Command[] = [
        ...before,
        ...entries.map((entry) => ({ kind: 'record-model' as const, record: recordOf(entry) })),
        ...after,
    ];
    if (commands.length > 0) project.edit(commands);
    rebuildRegistry(project);
}

interface RunResult {
    readonly ports: Readonly<Record<string, ModelPort>>;
    readonly anchors: Readonly<Record<string, ModelPort>>;
    readonly objects: readonly number[];
    readonly definitions: readonly number[];
}

function transformPort(rigid: Rigid, port: ModelPort): ModelPort {
    return {
        point: rigidPoint(rigid, port.point),
        ...(port.normal ? { normal: rigidVector(rigid, port.normal) } : {}),
        ...(port.up ? { up: rigidVector(rigid, port.up) } : {}),
        ...(port.rotation
            ? {
                  rotation: composeBatch(rigid, [{ translation: [0, 0, 0], rotation: port.rotation as Rigid['rotation'] }])[0]!.rotation,
              }
            : {}),
        ...(port.capability ? { capability: port.capability } : {}),
        ...(port.version !== undefined ? { version: port.version } : {}),
    };
}

/** One nested instance override applied while rebuilding a root instance. */
interface NestedRebuildOverride {
    readonly definition?: ModelDef<any>;
    readonly params?: Readonly<Record<string, number | string>>;
    /** Names authored on the nested instance itself; omitted names keep inheriting. */
    readonly explicit?: ReadonlySet<string>;
}

/** Overrides addressed by full instance path plus the paths actually visited. */
interface NestedRebuildState {
    readonly overrides: ReadonlyMap<string, NestedRebuildOverride>;
    readonly applied: Set<string>;
    /** Nested paths explicitly returned to inheritance by this rebuild. */
    readonly skip?: ReadonlySet<string>;
    /** Nested paths this rebuild must still place. */
    readonly required?: ReadonlySet<string>;
}

function explicitSetOf(reference: ModelInstanceRef, meta: InstanceMeta | undefined): Set<string> {
    if (meta?.explicitParams) return new Set(meta.explicitParams);
    // Legacy records carry resolved values only; freeze them as authored so
    // reopening an old project never silently changes its geometry.
    return new Set(Object.keys(reference.params));
}

function pickParams(source: Readonly<Record<string, number | string>>, names: ReadonlySet<string>): Record<string, number | string> {
    const picked: Record<string, number | string> = {};
    for (const name of names) {
        const value = source[name];
        if (value !== undefined) picked[name] = value;
    }
    return picked;
}

function runModel<P extends ModelParams>(
    project: Project,
    definition: ModelDef<P>,
    overrides: Partial<ParamValues<P>> | undefined,
    namespace: string,
    nested?: NestedRebuildState,
): RunResult {
    const values = resolveParams(definition, overrides);
    const valuesFrozen = Object.freeze({ ...values });
    // Own ids are zero-based inside a module; the tables map them to host ids.
    const definitions: number[] = [];
    const objects: number[] = [];
    const outputObjects: number[] = [];
    const outputDefinitions: number[] = [];
    const anchors: Record<string, ModelPort> = {};
    const context: ModelContext = {
        namespace,
        edit(commands: readonly Command[]): Commit {
            // Predict the host ids this batch will allocate, in command order,
            // so a placement can name a definition created earlier in the same
            // batch by its zero-based local id.
            const snapshot = JSON.parse(project.current().text) as { next_definition?: number; next_object?: number };
            const definitionsInBatch = [...definitions];
            const objectsInBatch = [...objects];
            let nextDefinition = snapshot.next_definition ?? 0;
            let nextObject = snapshot.next_object ?? 0;
            const rewritten = commands.map((command) => {
                const kind = (command as unknown as Record<string, unknown>).kind as string;
                const mapped = rewrite(command, namespace, IDENTITY_RIGID, definitionsInBatch, objectsInBatch);
                if (DEFINITION_COMMAND_KINDS.has(kind)) definitionsInBatch.push(nextDefinition++);
                if (kind === 'place') objectsInBatch.push(nextObject++);
                return mapped;
            });
            // Rebuilding the same namespace reuses an existing material slot by
            // its prefixed name instead of declaring a duplicate; a changed
            // colour updates that slot in place so faces keep pointing at it.
            const existingMaterials = new Map<string, { slot: number; color: string }>();
            project.current().summary().materials.forEach((material, index) => {
                existingMaterials.set(material.name, { slot: index, color: material.color });
            });
            const executable: Command[] = [];
            const updates: Command[] = [];
            const scheduled: ({ result: Record<string, unknown> } | { executableIndex: number })[] = [];
            for (const mapped of rewritten) {
                const record = mapped as unknown as Record<string, unknown>;
                if (record.kind === 'add-material' && typeof record.name === 'string' && typeof record.color === 'string') {
                    const existing = existingMaterials.get(record.name);
                    if (existing) {
                        if (existing.color.toLowerCase() !== record.color.toLowerCase()) {
                            updates.push({ kind: 'material-update', slot: existing.slot, color: record.color });
                        }
                        existingMaterials.set(record.name, { slot: existing.slot, color: record.color });
                        scheduled.push({ result: { kind: 'add-material', slot: existing.slot, name: record.name, color: record.color } });
                        continue;
                    }
                }
                scheduled.push({ executableIndex: executable.length });
                executable.push(mapped);
            }
            const batch: Command[] = [...executable, ...updates];
            const commit = batch.length > 0 ? project.edit(batch) : null;
            const results = commands.map((command, index) => {
                const entry = scheduled[index]!;
                const result = 'result' in entry
                    ? entry.result
                    : { ...((commit?.results[entry.executableIndex] ?? {}) as Record<string, unknown>) };
                const kind = (command as unknown as Record<string, unknown>).kind as string;
                if (DEFINITION_COMMAND_KINDS.has(kind) && typeof result.definition === 'number') {
                    const host = result.definition as number;
                    const local = definitionsInBatch.indexOf(host);
                    result.definition = local >= 0 ? local : host;
                }
                if (kind === 'place' && typeof result.object === 'number') {
                    const host = result.object as number;
                    const local = objectsInBatch.indexOf(host);
                    result.object = local >= 0 ? local : host;
                }
                if (result.preview && typeof (result.preview as Record<string, unknown>).definition === 'number') {
                    const host = (result.preview as Record<string, unknown>).definition as number;
                    const local = definitionsInBatch.indexOf(host);
                    if (local >= 0) (result.preview as Record<string, unknown>).definition = local;
                }
                return result as unknown as Commit['results'][number];
            });
            definitions.length = 0;
            definitions.push(...definitionsInBatch);
            objects.length = 0;
            objects.push(...objectsInBatch);
            // Outputs track only ids created by this context (and nested ones
            // come from place), in host space.
            for (const host of definitionsInBatch) if (!outputDefinitions.includes(host)) outputDefinitions.push(host);
            for (const host of objectsInBatch) if (!outputObjects.includes(host)) outputObjects.push(host);
            return {
                document: commit?.document ?? project.current(),
                results: results as unknown as Commit['results'],
                changed: (commit?.changed ?? {}) as Commit['changed'],
            };
        },
        port(point, options = {}) {
            return {
                point: [...point],
                ...(options.normal ? { normal: [...options.normal] } : {}),
                ...(options.up ? { up: [...options.up] } : {}),
                ...(options.rotation ? { rotation: [...options.rotation] } : {}),
                ...(options.capability ? { capability: options.capability } : {}),
                ...(options.version !== undefined ? { version: options.version } : {}),
            };
        },
        place(child, options = {}) {
            const reference = placeWithin(project, child, options, namespace, nested, anchors);
            outputObjects.push(...reference.objects);
            outputDefinitions.push(...reference.definitions);
            return reference;
        },
        forward(instance, port) {
            const forwarded = instance.ports[port];
            if (!forwarded) throw new RangeError(`model instance \`${instance.path}\` has no port \`${port}\``);
            return forwarded;
        },
    };
    const produced = definition.build(context, valuesFrozen as ParamValues<P>) ?? {};
    const ports: Record<string, ModelPort> = {};
    for (const [name, port] of Object.entries(produced.ports ?? {})) {
        ports[name] = {
            point: [...port.point],
            ...(port.normal ? { normal: [...port.normal] } : {}),
            ...(port.up ? { up: [...port.up] } : {}),
            ...(port.rotation ? { rotation: [...port.rotation] } : {}),
            ...(port.capability ? { capability: port.capability } : {}),
            ...(port.version !== undefined ? { version: port.version } : {}),
        };
    }
    return { ports, anchors, objects: outputObjects, definitions: outputDefinitions };
}

function placeWithin<P extends ModelParams>(
    project: Project,
    definition: ModelDef<P>,
    options: ModelPlaceOptions<P>,
    parentNamespace: string,
    nested?: NestedRebuildState,
    anchors?: Record<string, ModelPort>,
): ModelInstanceRef {
    const key = options.key ?? lastSegment(definition.key);
    if (!/^[a-z0-9][a-z0-9._-]*$/i.test(key)) {
        throw new RangeError(`model instance key \`${key}\` must be a simple name`);
    }
    const path = parentNamespace ? `${parentNamespace}/${key}` : key;
    const existing = registryOf(project).get(path);
    if (existing) {
        throw new RangeError(`model instance path \`${path}\` already exists`);
    }
    const override = nested?.overrides.get(path);
    if (override && nested) nested.applied.add(path);
    const effectiveDefinition = (override?.definition as ModelDef<P> | undefined) ?? definition;
    const effectiveParams = (override?.params ?? options.params) as Partial<ParamValues<P>> | undefined;
    const atRigid: Rigid = options.at
        ? { translation: options.at.point, rotation: (options.at.rotation ?? [0, 0, 0, 1]) as Rigid['rotation'] }
        : IDENTITY_RIGID;
    const offsetRigid: Rigid = asRigid({ local: options.local });
    const placementRigid = rigidCompose(atRigid, offsetRigid);
    placementDepth += 1;
    let reference: ModelInstanceRef;
    try {
        const result = runModel(project, effectiveDefinition, effectiveParams, path, nested);
        const forwardedPorts: Record<string, ModelPort> = {};
        for (const [name, port] of Object.entries(result.ports)) {
            forwardedPorts[name] = parentNamespace ? transformPort(placementRigid, port) : { ...port };
        }
        let attachment: InstanceMeta['attachment'];
        let root: Trs | undefined;
        if (parentNamespace) {
            const anchorName = `$o3d/anchor.${key}`;
            const anchor: ModelPort = options.at
                ? {
                      point: [...options.at.point],
                      ...(options.at.normal ? { normal: [...options.at.normal] } : {}),
                      ...(options.at.up ? { up: [...options.at.up] } : {}),
                      ...(options.at.rotation ? { rotation: [...options.at.rotation] } : {}),
                      ...(options.at.capability ? { capability: options.at.capability } : {}),
                      ...(options.at.version !== undefined ? { version: options.at.version } : {}),
                  }
                : { point: [0, 0, 0] };
            if (anchors) anchors[anchorName] = anchor;
            attachment = {
                host: parentNamespace,
                port: anchorName,
                ...(options.at?.capability ? { capability: options.at.capability } : {}),
                ...(options.at?.version !== undefined ? { version: options.at.version } : {}),
                offset: { translation: offsetRigid.translation, rotation: offsetRigid.rotation },
            };
        }
        else {
            root = { translation: placementRigid.translation, rotation: placementRigid.rotation };
        }
        const resolvedParams = resolveParams(effectiveDefinition, effectiveParams);
        if (!override && options.mode === 'character') {
            assertFaceCalibration(effectiveDefinition, resolvedParams, `model instance \`${path}\``);
        }
        const calibration = faceCalibrationFor(effectiveDefinition, resolvedParams);
        reference = Object.freeze({
            key,
            path,
            definitionKey: effectiveDefinition.key,
            params: Object.freeze(resolvedParams),
            calibration,
            ports: Object.freeze(forwardedPorts),
            objects: Object.freeze(result.objects),
            definitions: Object.freeze(result.definitions),
        });
        const localPorts: Record<string, ModelPortRecord> = {};
        for (const [name, port] of Object.entries(result.ports)) localPorts[name] = localPortRecord(name, port);
        for (const [name, port] of Object.entries(result.anchors)) localPorts[name] = localPortRecord(name, port);
        const explicitParams = new Set(
            override?.explicit ?? Object.keys((options.params ?? {}) as Record<string, number | string>),
        );
        for (const name of explicitParams) if (effectiveParams?.[name] === undefined) explicitParams.delete(name);
        metaByRef.set(reference, {
            localPorts,
            calibration,
            ...(explicitParams.size > 0 ? { explicitParams } : {}),
            ...(root ? { root } : {}),
            ...(attachment ? { attachment } : {}),
        });
        registryOf(project).set(path, reference);
    }
    finally {
        placementDepth -= 1;
    }
    if (placementDepth === 0) {
        persistModels(project);
        return registryOf(project).get(path) ?? reference;
    }
    return reference;
}

/** Places a reusable model module into a project at the current revision. */
export function modelPlace<P extends ModelParams>(project: Project, definition: ModelDef<P>, options: ModelPlaceOptions<P> = {}): ModelInstanceRef {
    return placeWithin(project, definition, options, '', undefined, undefined);
}

/** Updates one model instance's stored parameters without rebuilding its geometry. */
export function updateModelParams(
    project: Project,
    instance: ModelInstanceRef | string,
    params: Readonly<Record<string, number | string>>,
    calibration?: ModelCalibration,
): ModelInstanceRef {
    const path = typeof instance === 'string' ? instance : instance.path;
    const current = registryOf(project).get(path);
    if (!current) throw new RangeError(`model instance \`${path}\` does not exist`);
    const meta = metaByRef.get(current);
    if (!meta) throw new RangeError(`model instance \`${path}\` has no persisted metadata`);
    const nextCalibration = calibration ?? current.calibration;
    const next: ModelInstanceRef = Object.freeze({
        ...current,
        params: Object.freeze({ ...(current.params as Record<string, number | string>), ...params }),
        calibration: nextCalibration,
    });
    metaByRef.set(next, {
        ...meta,
        calibration: nextCalibration,
        explicitParams: new Set([...(meta.explicitParams ?? []), ...Object.keys(params)]),
    });
    registryOf(project).set(path, next);
    project.edit([{ kind: 'record-model', record: recordOf(next) }]);
    rebuildRegistry(project);
    const refreshed = registryOf(project).get(path);
    if (!refreshed) throw new RangeError(`model instance \`${path}\` does not exist after updating its parameters`);
    const exact: ModelInstanceRef = Object.freeze({
        ...refreshed,
        params: Object.freeze({ ...(refreshed.params as Record<string, number | string>), ...params }),
        calibration: nextCalibration,
    });
    const refreshedMeta = metaByRef.get(refreshed);
    if (refreshedMeta) metaByRef.set(exact, { ...refreshedMeta, calibration: nextCalibration });
    registryOf(project).set(path, exact);
    return exact;
}

/** Options for attaching one placed model instance to a host port. */
export interface ModelAttachOptions {
    /** Rigid offset relative to the port. */
    readonly offset?: Trs;
    /** Capability required from the host port; defaults to the port contract. */
    readonly capability?: string;
    /** Interface version required from the host port. */
    readonly version?: number;
}

/** Attaches one placed model instance to a named host port as one undoable step. */
export function attachModel(
    project: Project,
    instance: ModelInstanceRef | string,
    host: ModelInstanceRef | string,
    port: string,
    options: ModelAttachOptions = {},
): ModelInstanceRef {
    const childPath = typeof instance === 'string' ? instance : instance.path;
    const hostPath = typeof host === 'string' ? host : host.path;
    project.edit([
        {
            kind: 'attach-model',
            child: childPath,
            host: hostPath,
            port,
            ...(options.capability ? { capability: options.capability } : {}),
            ...(options.version !== undefined ? { version: options.version } : {}),
            ...(options.offset ? { offset: options.offset } : {}),
        },
    ]);
    rebuildRegistry(project);
    const attached = registryOf(project).get(childPath);
    if (!attached) throw new RangeError(`model instance \`${childPath}\` does not exist`);
    return attached;
}

/** Detaches one attached model instance, hiding its part while keeping definitions. */
export function detachModel(project: Project, instance: ModelInstanceRef | string): ModelInstanceRef {
    const path = typeof instance === 'string' ? instance : instance.path;
    project.edit([{ kind: 'detach-model', path }]);
    rebuildRegistry(project);
    const detached = registryOf(project).get(path);
    if (!detached) throw new RangeError(`model instance \`${path}\` does not exist`);
    return detached;
}

/** Raw persisted document views needed to carry references across a rebuild. */
interface RawVertex {
    readonly id: number;
    readonly alive?: boolean;
}
interface RawFace {
    readonly id: number;
    readonly material?: number;
}
interface RawMorph {
    readonly name?: string;
    readonly weight?: number;
}
interface RawDefinition {
    readonly id: number;
    readonly name?: string;
    readonly mesh?: { readonly vertices?: readonly RawVertex[]; readonly faces?: readonly RawFace[] };
    readonly weights?: readonly VertexWeights[];
    readonly morphs?: readonly RawMorph[];
}
interface RawObject {
    readonly id: number;
    readonly name?: string;
    readonly visible?: boolean;
    readonly material_overrides?: Readonly<Record<string, number>>;
}
interface RawClip {
    readonly name: string;
    readonly tracks?: readonly unknown[];
    readonly morphs?: readonly { definition: number; morph: string; keys: readonly unknown[] }[];
    readonly objects?: readonly { object: string; keys: readonly unknown[] }[];
    readonly [key: string]: unknown;
}
interface RawDocument {
    readonly definitions?: readonly RawDefinition[];
    readonly objects?: readonly RawObject[];
    readonly clips?: readonly RawClip[];
}

/**
 * Builds the commands that carry weights, clips, face materials, morph state
 * and placement overrides from the old parts to the rebuilt parts by name.
 */
function preservationCommands(
    before: RawDocument,
    oldObjects: ReadonlySet<number>,
    oldDefinitions: ReadonlySet<number>,
    after: RawDocument,
    freshObjects: readonly number[],
    freshDefinitions: readonly number[],
    affectedClips: readonly RawClip[],
    label: string,
): Command[] {
    const oldDefs = (before.definitions ?? []).filter((entry) => oldDefinitions.has(entry.id));
    const oldObjs = (before.objects ?? []).filter((entry) => oldObjects.has(entry.id));
    const freshObjectIds = new Set(freshObjects);
    const freshDefinitionIds = new Set(freshDefinitions);
    const newDefs = (after.definitions ?? []).filter((entry) => freshDefinitionIds.has(entry.id));
    const newObjs = (after.objects ?? []).filter((entry) => freshObjectIds.has(entry.id));
    const newDefByName = new Map<string, RawDefinition>();
    for (const entry of newDefs) if (typeof entry.name === 'string') newDefByName.set(entry.name, entry);
    const newObjByName = new Map<string, RawObject>();
    for (const entry of newObjs) if (typeof entry.name === 'string') newObjByName.set(entry.name, entry);
    const oldObjNames = new Set<string>();
    for (const entry of oldObjs) if (typeof entry.name === 'string') oldObjNames.add(entry.name);

    const commands: Command[] = [];
    for (const oldDef of oldDefs) {
        const name = oldDef.name ?? '';
        const replacement = newDefByName.get(name);
        const oldWeights = oldDef.weights ?? [];
        const oldFaces = oldDef.mesh?.faces ?? [];
        const oldMaterials = oldFaces.map((face) => face.material ?? 0);
        const uniqueMaterials = [...new Set(oldMaterials)];
        if (!replacement) {
            if (oldWeights.length > 0) {
                throw new RangeError(`${label}: part \`${name}\` carried skin weights, but the rebuilt instance has no part with that name`);
            }
            // A swapped model builds its own face materials under new part
            // names, so old per-face slots need no transfer.
            continue;
        }
        if (oldWeights.length > 0) {
            const oldAlive = (oldDef.mesh?.vertices ?? []).filter((vertex) => vertex.alive !== false).length;
            const newAlive = (replacement.mesh?.vertices ?? []).filter((vertex) => vertex.alive !== false).length;
            if (oldAlive !== newAlive) {
                throw new RangeError(`${label}: part \`${name}\` changed from ${oldAlive} to ${newAlive} vertices, so its skin weights cannot be carried`);
            }
            commands.push({
                kind: 'set-weights',
                definition: replacement.id,
                weights: oldWeights.map((weighted) => ({
                    vertex: weighted.vertex,
                    influences: weighted.influences.map((influence) => ({ joint: influence.joint, weight: influence.weight })),
                })),
            });
        }
        const newFaces = replacement.mesh?.faces ?? [];
        if (oldFaces.length > 0) {
            if (newFaces.length === oldFaces.length) {
                for (const material of uniqueMaterials) {
                    const ids = newFaces.filter((_, index) => oldMaterials[index] === material).map((face) => face.id);
                    const differs = newFaces.some((face, index) => oldMaterials[index] === material && (face.material ?? 0) !== material);
                    if (differs && ids.length > 0) {
                        commands.push({ kind: 'assign-material', definition: replacement.id, by: { kind: 'ids', ids }, slot: material });
                    }
                }
            }
            else if (uniqueMaterials.length === 1) {
                const material = uniqueMaterials[0]!;
                const differs = newFaces.some((face) => (face.material ?? 0) !== material);
                if (differs && newFaces.length > 0) {
                    commands.push({
                        kind: 'assign-material',
                        definition: replacement.id,
                        by: { kind: 'ids', ids: newFaces.map((face) => face.id) },
                        slot: material,
                    });
                }
            }
            else if (uniqueMaterials.some((material) => material !== 0)) {
                throw new RangeError(`${label}: part \`${name}\` changed face count, so its face materials cannot be carried`);
            }
        }
        const newMorphs = new Map<string, number>();
        for (const morph of replacement.morphs ?? []) {
            if (typeof morph.name === 'string') newMorphs.set(morph.name, typeof morph.weight === 'number' ? morph.weight : 0);
        }
        for (const morph of oldDef.morphs ?? []) {
            if (typeof morph.name !== 'string' || typeof morph.weight !== 'number') continue;
            const current = newMorphs.get(morph.name);
            if (current === undefined) continue;
            if (Math.abs(current - morph.weight) > 1e-6) {
                commands.push({ kind: 'morph-weight', definition: replacement.id, name: morph.name, weight: morph.weight });
            }
        }
    }
    for (const oldObj of oldObjs) {
        const name = oldObj.name ?? '';
        const replacement = newObjByName.get(name);
        const overrides = Object.entries(oldObj.material_overrides ?? {});
        if (!replacement) {
            if (oldObj.visible === false || overrides.length > 0) {
                throw new RangeError(`${label}: placement \`${name}\` carried visibility or material overrides, but the rebuilt instance has no part with that name`);
            }
            continue;
        }
        if (oldObj.visible === false && replacement.visible !== false) {
            commands.push({ kind: 'show-object', object: replacement.id, visible: false });
        }
        for (const [slot, material] of overrides) {
            commands.push({ kind: 'override-material', object: replacement.id, slot: Number(slot), material });
        }
    }
    for (const clip of affectedClips) {
        const morphs = (clip.morphs ?? []).map((track) => {
            const oldDef = oldDefs.find((entry) => entry.id === track.definition);
            if (!oldDef) return { ...track };
            const replacement = newDefByName.get(oldDef.name ?? '');
            if (!replacement) {
                throw new RangeError(`${label}: clip \`${clip.name}\` drives shape key \`${track.morph}\` of \`${oldDef.name}\`, which the rebuilt instance no longer has`);
            }
            return { ...track, definition: replacement.id };
        });
        const objects = (clip.objects ?? []).map((track) => {
            if (!oldObjNames.has(track.object)) return { ...track };
            if (!newObjByName.has(track.object)) {
                throw new RangeError(`${label}: clip \`${clip.name}\` drives placement \`${track.object}\`, which the rebuilt instance no longer has`);
            }
            return { ...track };
        });
        const rebuilt: Record<string, unknown> = {
            ...clip,
            tracks: clip.tracks ?? [],
        };
        if (clip.morphs !== undefined) rebuilt.morphs = morphs;
        if (clip.objects !== undefined) rebuilt.objects = objects;
        commands.push({ kind: 'clip-add', clip: rebuilt as unknown as Extract<Command, { kind: 'clip-add' }>['clip'] });
    }
    return commands;
}

/** Rebuilds one root instance in place inside a single undoable transaction. */
function rebuildRootModel(
    project: Project,
    path: string,
    previous: ModelInstanceRef,
    definition: ModelDef<any>,
    supplied: Readonly<Record<string, number | string>> | undefined,
    mergePrevious: boolean,
    preserve: boolean,
    label: string,
    nested?: NestedRebuildState,
    mode: ModelEditMode = 'character',
    rootExplicit?: ReadonlySet<string>,
): ModelInstanceRef {
    const map = registryOf(project);
    const merged = mergePrevious
        ? { ...pickParams(previous.params as Record<string, number | string>, rootExplicit ?? new Set(Object.keys(previous.params))), ...(supplied ?? {}) }
        : { ...(supplied ?? {}) };
    const resolved = resolveParams(definition, merged as Partial<ParamValues<any>>);
    if (mode === 'character') assertFaceCalibration(definition, resolved, label);
    const calibration = faceCalibrationFor(definition, resolved);
    const backup = new Map(map);
    const previousMeta = metaByRef.get(previous);
    const subtree = [...map.keys()].filter((entry) => entry === path || entry.startsWith(`${path}/`));
    const oldObjects = new Set<number>();
    const oldDefinitions = new Set<number>();
    for (const entry of subtree) {
        const reference = map.get(entry);
        if (!reference) continue;
        for (const id of reference.objects) oldObjects.add(id);
        for (const id of reference.definitions) oldDefinitions.add(id);
    }
    // Every surviving nested instance keeps the parameters it authored itself;
    // only names it never authored keep inheriting from the rebuilt parent.
    const carried = new Map<string, NestedRebuildOverride>(nested?.overrides ?? []);
    for (const [entry, reference] of map) {
        if (entry === path || !entry.startsWith(`${path}/`)) continue;
        if (carried.has(entry) || nested?.skip?.has(entry)) continue;
        const names = explicitSetOf(reference, metaByRef.get(reference));
        if (names.size === 0) continue;
        carried.set(entry, {
            params: pickParams(reference.params as Record<string, number | string>, names),
            explicit: names,
        });
    }
    const effectiveNested: NestedRebuildState | undefined =
        nested || carried.size > 0
            ? {
                  overrides: carried,
                  applied: nested?.applied ?? new Set<string>(),
                  ...(nested?.skip ? { skip: nested.skip } : {}),
                  ...(nested?.required ? { required: nested.required } : {}),
              }
            : undefined;
    const explicitForRoot = new Set(rootExplicit ?? Object.keys(previous.params));
    return project.transaction(() => {
        try {
            let before: RawDocument | undefined;
            let affectedClips: RawClip[] = [];
            if (preserve) {
                before = JSON.parse(project.current().text) as RawDocument;
                const oldObjNames = new Set<string>();
                for (const entry of before.objects ?? []) {
                    if (oldObjects.has(entry.id) && typeof entry.name === 'string') oldObjNames.add(entry.name);
                }
                affectedClips = (before.clips ?? [])
                    .filter(
                        (clip) =>
                            (clip.morphs ?? []).some((track) => oldDefinitions.has(track.definition)) ||
                            (clip.objects ?? []).some((track) => oldObjNames.has(track.object)),
                    )
                    .map((clip) => JSON.parse(JSON.stringify(clip)) as RawClip);
                if (affectedClips.length > 0) {
                    project.edit(affectedClips.map((clip) => ({ kind: 'clip-remove' as const, name: clip.name })));
                }
            }
            // The old records and placements stay in the document until the
            // final batch replaces them, so an accepted intermediate state is
            // never observed by attachments or other hosts.
            for (const entry of subtree) map.delete(entry);
            placementDepth += 1;
            let result: RunResult;
            try {
                result = runModel(project, definition, resolved as Partial<ParamValues<any>>, path, effectiveNested);
                if (effectiveNested) {
                    for (const target of effectiveNested.overrides.keys()) {
                        if (!effectiveNested.applied.has(target) && !map.has(target)) {
                            throw new RangeError(`${label}: nested instance \`${target}\` is not placed by the rebuilt root`);
                        }
                    }
                    for (const target of effectiveNested.required ?? []) {
                        if (!map.has(target)) {
                            throw new RangeError(`${label}: nested instance \`${target}\` is not placed by the rebuilt root`);
                        }
                    }
                }
                const reference: ModelInstanceRef = {
                    key: previous.key,
                    path,
                    definitionKey: definition.key,
                    params: Object.freeze(resolved as Record<string, number | string>),
                    calibration,
                    ports: Object.freeze(result.ports),
                    objects: Object.freeze(result.objects),
                    definitions: Object.freeze(result.definitions),
                };
                const localPorts: Record<string, ModelPortRecord> = {};
                for (const [name, port] of Object.entries(result.ports)) localPorts[name] = localPortRecord(name, port);
                for (const [name, port] of Object.entries(result.anchors)) localPorts[name] = localPortRecord(name, port);
                metaByRef.set(reference, {
                    localPorts,
                    calibration,
                    ...(explicitForRoot.size > 0 ? { explicitParams: explicitForRoot } : {}),
                    ...(previousMeta?.reservedParams ? { reservedParams: { ...previousMeta.reservedParams } } : {}),
                    ...(previousMeta?.root ? { root: previousMeta.root } : {}),
                });
                map.set(path, reference);
            }
            finally {
                placementDepth -= 1;
            }
            let transfer: Command[] = [];
            if (preserve && before) {
                const after = JSON.parse(project.current().text) as RawDocument;
                transfer = preservationCommands(before, oldObjects, oldDefinitions, after, result.objects, result.definitions, affectedClips, label);
            }
            if (placementDepth === 0) {
                const removedPaths = subtree.filter((entry) => !map.has(entry));
                const cleanup: Command[] = [
                    ...removedPaths.map((entry) => ({ kind: 'forget-model' as const, path: entry })),
                    ...[...oldObjects].map((object) => ({ kind: 'remove-object' as const, object })),
                    ...[...oldDefinitions].map((definitionId) => ({ kind: 'remove-definition' as const, definition: definitionId })),
                ];
                persistModels(project, cleanup, transfer);
            }
            else if (transfer.length > 0) {
                project.edit(transfer);
            }
            const refreshed = registryOf(project).get(path)!;
            const meta = metaByRef.get(refreshed);
            const exact = Object.freeze({
                ...refreshed,
                params: Object.freeze({ ...(resolved as Record<string, number | string>) }),
            }) as ModelInstanceRef;
            if (meta) metaByRef.set(exact, meta);
            registryOf(project).set(path, exact);
            return exact;
        }
        catch (error) {
            map.clear();
            for (const [entry, reference] of backup) map.set(entry, reference);
            throw error;
        }
    });
}

/**
 * Rebuilds a root model instance with new parameter values, keeping its path,
 * key and definition identity while replacing its placements and definitions.
 *
 * Parameters are merged over the instance's current values and validated before
 * anything is touched. A failed rebuild restores the previous document body and
 * registry entries; clips that still drive the old placements or definitions
 * refuse the change before removal starts unless `preserve` carries them over
 * by part name.
 */
export function reconfigureModel<P extends ModelParams>(
    project: Project,
    instance: ModelInstanceRef | string,
    definition: ModelDef<P>,
    params?: Partial<ParamValues<P>>,
): ModelInstanceRef;
export function reconfigureModel(
    project: Project,
    instance: ModelInstanceRef | string,
    options: ModelReconfigureOptions,
): ModelInstanceRef;
export function reconfigureModel(
    project: Project,
    instance: ModelInstanceRef | string,
    definitionOrOptions?: ModelDef<any> | ModelReconfigureOptions,
    maybeParams?: Partial<ParamValues<any>>,
): ModelInstanceRef {
    const path = typeof instance === 'string' ? instance : instance.path;
    const map = registryOf(project);
    const previous = map.get(path);
    if (!previous) {
        throw new RangeError(`model instance path \`${path}\` does not exist`);
    }
    const explicit = (value: unknown): value is ModelDef<any> =>
        typeof value === 'object' && value !== null && (value as { kind?: unknown }).kind === 'ModelDef';
    const definition = explicit(definitionOrOptions) ? definitionOrOptions : definedModels.get(previous.definitionKey);
    if (!definition) {
        throw new RangeError(
            `model definition \`${previous.definitionKey}\` is not loaded; define it before reconfiguring \`${path}\``,
        );
    }
    if (previous.definitionKey !== definition.key) {
        throw new RangeError(`model instance \`${path}\` was built by \`${previous.definitionKey}\`, not \`${definition.key}\``);
    }
    const overrides = explicit(definitionOrOptions)
        ? maybeParams
        : definitionOrOptions && typeof definitionOrOptions === 'object'
          ? (definitionOrOptions as ModelReconfigureOptions).params
          : undefined;
    const preserve =
        !explicit(definitionOrOptions) &&
        definitionOrOptions !== undefined &&
        typeof definitionOrOptions === 'object' &&
        Boolean((definitionOrOptions as ModelReconfigureOptions).preserve);
    const mode: ModelEditMode =
        !explicit(definitionOrOptions) && definitionOrOptions !== undefined && typeof definitionOrOptions === 'object'
            ? ((definitionOrOptions as ModelReconfigureOptions).mode ?? 'character')
            : 'character';
    const resetParams = new Set<string>(
        !explicit(definitionOrOptions) &&
        definitionOrOptions !== undefined &&
        typeof definitionOrOptions === 'object' &&
        Array.isArray((definitionOrOptions as ModelReconfigureOptions).resetParams)
            ? ((definitionOrOptions as ModelReconfigureOptions).resetParams ?? [])
            : [],
    );
    const segments = path.split('/');
    if (segments.length === 1) {
        const previouslyExplicit = explicitSetOf(previous, metaByRef.get(previous));
        const nextExplicit = new Set(previouslyExplicit);
        for (const name of Object.keys((overrides ?? {}) as Record<string, number | string>)) nextExplicit.add(name);
        for (const name of resetParams) nextExplicit.delete(name);
        const supplied: Record<string, number | string> = {};
        const incoming = (overrides ?? {}) as Record<string, number | string>;
        for (const name of nextExplicit) {
            if (incoming[name] !== undefined) supplied[name] = incoming[name]!;
        }
        return rebuildRootModel(
            project,
            path,
            previous,
            definition,
            supplied,
            true,
            preserve,
            `model instance \`${path}\``,
            undefined,
            mode,
            nextExplicit,
        );
    }
    const rootPath = segments[0]!;
    const rootPrevious = map.get(rootPath);
    if (!rootPrevious) throw new RangeError(`root model instance \`${rootPath}\` does not exist for \`${path}\``);
    const rootDefinition = definedModels.get(rootPrevious.definitionKey);
    if (!rootDefinition) {
        throw new RangeError(
            `model definition \`${rootPrevious.definitionKey}\` is not loaded; define it before reconfiguring \`${path}\``,
        );
    }
    const previouslyExplicit = explicitSetOf(previous, metaByRef.get(previous));
    const targetExplicit = new Set(previouslyExplicit);
    for (const name of Object.keys((overrides ?? {}) as Record<string, number | string>)) targetExplicit.add(name);
    for (const name of resetParams) targetExplicit.delete(name);
    const targetParams = pickParams(previous.params as Record<string, number | string>, targetExplicit);
    const incomingTarget = (overrides ?? {}) as Record<string, number | string>;
    for (const name of targetExplicit) {
        if (incomingTarget[name] !== undefined) targetParams[name] = incomingTarget[name]!;
    }
    const resolvedTarget = resolveParams(definition, targetParams as Partial<ParamValues<any>>);
    if (mode === 'character') assertFaceCalibration(definition, resolvedTarget, `model instance \`${path}\``);
    const nested: NestedRebuildState = {
        overrides: new Map(
            targetExplicit.size > 0
                ? [[path, { params: targetParams, explicit: targetExplicit }] as const]
                : [],
        ),
        applied: new Set(),
        skip: new Set(targetExplicit.size > 0 ? [] : [path]),
        required: new Set([path]),
    };
    rebuildRootModel(
        project,
        rootPath,
        rootPrevious,
        rootDefinition,
        undefined,
        true,
        preserve,
        `model instance \`${path}\``,
        nested,
        mode,
    );
    const rebuilt = registryOf(project).get(path);
    if (!rebuilt) throw new RangeError(`model instance \`${path}\` is not placed by the rebuilt root`);
    return rebuilt;
}

/**
 * Swaps a root or nested model instance to another registered definition while
 * keeping its path and key so parts can change without touching the rest of the
 * scene. Nested swaps rebuild the root with the nested definition overridden.
 */
export function replaceModel<P extends ModelParams>(
    project: Project,
    instance: ModelInstanceRef | string,
    definition: ModelDef<P> | string,
    options: ModelReplaceOptions<P> = {},
): ModelInstanceRef {
    const path = typeof instance === 'string' ? instance : instance.path;
    const map = registryOf(project);
    const previous = map.get(path);
    if (!previous) {
        throw new RangeError(`model instance path \`${path}\` does not exist`);
    }
    const resolved = typeof definition === 'string' ? definedModels.get(definition) : definition;
    if (!resolved) {
        throw new RangeError(`model definition \`${String(definition)}\` is not loaded; define it before replacing \`${path}\``);
    }
    const mode = options.mode ?? 'character';
    const segments = path.split('/');
    if (segments.length === 1) {
        return rebuildRootModel(
            project,
            path,
            previous,
            resolved,
            options.params as Readonly<Record<string, number | string>> | undefined,
            previous.definitionKey === resolved.key,
            Boolean(options.preserve),
            `model instance \`${path}\``,
            undefined,
            mode,
        );
    }
    const rootPath = segments[0]!;
    const rootPrevious = map.get(rootPath);
    if (!rootPrevious) throw new RangeError(`root model instance \`${rootPath}\` does not exist for \`${path}\``);
    const rootDefinition = definedModels.get(rootPrevious.definitionKey);
    if (!rootDefinition) {
        throw new RangeError(
            `model definition \`${rootPrevious.definitionKey}\` is not loaded; define it before replacing \`${path}\``,
        );
    }
    const mergedTarget =
        previous.definitionKey === resolved.key
            ? { ...(previous.params as Record<string, number | string>), ...((options.params ?? {}) as Record<string, number | string>) }
            : { ...((options.params ?? {}) as Record<string, number | string>) };
    const resolvedTarget = resolveParams(resolved, mergedTarget as Partial<ParamValues<any>>);
    if (mode === 'character') assertFaceCalibration(resolved, resolvedTarget, `model instance \`${path}\``);
    const replaceExplicit = new Set<string>(
        previous.definitionKey === resolved.key ? explicitSetOf(previous, metaByRef.get(previous)) : [],
    );
    for (const name of Object.keys((options.params ?? {}) as Record<string, number | string>)) replaceExplicit.add(name);
    const nested: NestedRebuildState = {
        overrides: new Map([[
            path,
            {
                definition: resolved as ModelDef<any>,
                params: resolvedTarget as Record<string, number | string>,
                explicit: replaceExplicit,
            },
        ]]),
        applied: new Set(),
    };
    rebuildRootModel(
        project,
        rootPath,
        rootPrevious,
        rootDefinition,
        undefined,
        true,
        Boolean(options.preserve),
        `model instance \`${path}\``,
        nested,
        mode,
    );
    const rebuilt = registryOf(project).get(path);
    if (!rebuilt) throw new RangeError(`model instance \`${path}\` is not placed by the rebuilt root`);
    return rebuilt;
}

/** Drops cached instance lookups so records are re-read after undo or redo. */
export function resetModelRegistry(project: Project): void {
    registry.delete(project);
}

/** Looks up a placed module instance by its stable key path. */
export function modelInspect(project: Project, path: string): ModelInstanceRef | undefined {
    return registryOf(project).get(path);
}

/** Lists every module instance placed in this project, in placement order. */
export function modelInstances(project: Project): readonly ModelInstanceRef[] {
    return [...registryOf(project).values()];
}
