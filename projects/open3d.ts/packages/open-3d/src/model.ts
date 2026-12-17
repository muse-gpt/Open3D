import type { Command, Commit } from './document.js';
import type { Project } from './project.js';

/** A numeric parameter declaration for a reusable model module. */
export interface ModelParamSpec {
    readonly kind: 'length' | 'scalar' | 'count';
    readonly default: number;
    readonly min?: number;
    readonly max?: number;
    readonly unit?: string;
    readonly note?: string;
}

/** Builds the three numeric parameter kinds. */
export const param = {
    length(options: Omit<ModelParamSpec, 'kind'>): ModelParamSpec {
        return Object.freeze({ kind: 'length', ...options });
    },
    scalar(options: Omit<ModelParamSpec, 'kind'>): ModelParamSpec {
        return Object.freeze({ kind: 'scalar', ...options });
    },
    count(options: Omit<ModelParamSpec, 'kind'>): ModelParamSpec {
        return Object.freeze({ kind: 'count', ...options });
    },
} as const;

export type ModelParams = Readonly<Record<string, ModelParamSpec>>;
export type ParamValues<P extends ModelParams> = { readonly [K in keyof P]: number };

/** A named anchor in model space where another module can attach. */
export interface ModelPort {
    readonly point: readonly [number, number, number];
    readonly normal?: readonly [number, number, number];
    readonly up?: readonly [number, number, number];
    readonly rotation?: readonly [number, number, number, number];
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
}

export interface ModelPlaceOptions<P extends ModelParams> {
    /** Stable local instance key; defaults to the last segment of the model key. */
    readonly key?: string;
    readonly params?: Partial<ParamValues<P>>;
    /** Parent attachment port; its point is in the parent module's space. */
    readonly at?: ModelPort;
    /** Extra offset and turn relative to the attachment. */
    readonly local?: {
        readonly translation?: readonly [number, number, number];
        readonly rotation?: readonly [number, number, number, number];
    };
}

/** A placed module instance addressed by a stable key path. */
export interface ModelInstanceRef {
    readonly key: string;
    readonly path: string;
    readonly definitionKey: string;
    readonly params: Readonly<Record<string, number>>;
    readonly ports: Readonly<Record<string, ModelPort>>;
    readonly objects: readonly number[];
    readonly definitions: readonly number[];
}

/** Authoring specification of one reusable model module. */
export interface ModelSpecification<P extends ModelParams> {
    readonly key: string;
    readonly params?: P;
    readonly build: (m: ModelContext, values: ParamValues<P>) => void | ModelBuildOutput;
}

/** Immutable reusable model definition. */
export interface ModelDef<P extends ModelParams = ModelParams> {
    readonly kind: 'ModelDef';
    readonly key: string;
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
    return Object.freeze({
        kind: 'ModelDef' as const,
        key: specification.key,
        params: Object.freeze({ ...(specification.params ?? {}) }) as P,
        build: specification.build,
    });
}

type Rigid = { readonly translation: readonly [number, number, number]; readonly rotation: readonly [number, number, number, number] };
const IDENTITY_RIGID: Rigid = { translation: [0, 0, 0], rotation: [0, 0, 0, 1] };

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

function rotateVector(q: readonly number[], v: readonly number[]): [number, number, number] {
    const [qx, qy, qz, qw] = q;
    const [x, y, z] = v;
    const ix = qw! * x! + qy! * z! - qz! * y!;
    const iy = qw! * y! + qz! * x! - qx! * z!;
    const iz = qw! * z! + qx! * y! - qy! * x!;
    const iw = -qx! * x! - qy! * y! - qz! * z!;
    return [
        ix * qw! + iw * -qx! + iy * -qz! - iz * -qy!,
        iy * qw! + iw * -qy! + iz * -qx! - ix * -qz!,
        iz * qw! + iw * -qz! + ix * -qy! - iy * -qx!,
    ];
}

function rigidPoint(rigid: Rigid, point: readonly number[]): [number, number, number] {
    const turned = rotateVector(rigid.rotation, point);
    return [turned[0] + rigid.translation[0], turned[1] + rigid.translation[1], turned[2] + rigid.translation[2]];
}

function rigidVector(rigid: Rigid, vector: readonly number[]): [number, number, number] {
    return rotateVector(rigid.rotation, vector);
}

function rigidCompose(outer: Rigid, inner: Rigid): Rigid {
    return {
        translation: rigidPoint(outer, inner.translation),
        rotation: quatMultiply(outer.rotation, inner.rotation),
    };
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

function transformVec3(rigid: Rigid, value: readonly number[]): readonly number[] {
    return rigidVector(rigid, value);
}

function transformPoint(rigid: Rigid, value: readonly number[]): readonly number[] {
    return rigidPoint(rigid, value);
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
    const placed = rigidPoint(rigid, shifted);
    return {
        ...source,
        translation: placed,
        rotation: quatMultiply(rigid.rotation, rotation),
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
    if (typeof source.name === 'string') next.name = prefix(namespace, source.name);
    remapLocalReferences(next, definitions, objects);
    switch (kind) {
        case 'add-mesh': {
            next.positions = (source.positions as readonly (readonly number[])[]).map((point) => transformPoint(rigid, point));
            break;
        }
        case 'loft': {
            next.sections = (source.sections as readonly (readonly (readonly number[])[])[]).map((section) =>
                section.map((point) => transformPoint(rigid, point)),
            );
            break;
        }
        case 'sweep': {
            next.path = (source.path as readonly (readonly number[])[]).map((point) => transformPoint(rigid, point));
            if (source.up) next.up = transformVec3(rigid, source.up as readonly number[]);
            break;
        }
        case 'place': {
            next.transform = composePlaceTrs(rigid, source.transform as Record<string, unknown> | undefined);
            break;
        }
        case 'transform-object': {
            next.transform = composePlaceTrs(rigid, source.transform as Record<string, unknown> | undefined);
            break;
        }
        case 'skeleton-set': {
            next.joints = (source.joints as readonly Record<string, unknown>[]).map((joint) => ({
                ...joint,
                name: prefix(namespace, joint.name),
                parent: typeof joint.parent === 'string' ? prefix(namespace, joint.parent) : joint.parent,
                head: transformPoint(rigid, joint.head as readonly number[]),
                tail: transformPoint(rigid, joint.tail as readonly number[]),
                up: transformVec3(rigid, joint.up as readonly number[]),
            }));
            break;
        }
        case 'morph-add': {
            const morph = { ...(source.morph as Record<string, unknown>) };
            morph.offsets = (morph.offsets as readonly Record<string, unknown>[]).map((entry) => ({
                ...entry,
                offset: transformVec3(rigid, entry.offset as readonly number[]),
            }));
            next.morph = morph;
            break;
        }
        case 'extrude': {
            next.point = transformPoint(rigid, source.point as readonly number[]);
            break;
        }
        case 'move-vertices': {
            if (Array.isArray(source.delta)) next.delta = transformVec3(rigid, source.delta as readonly number[]);
            if (Array.isArray(source.moves)) {
                next.moves = (source.moves as readonly Record<string, unknown>[]).map((entry) => ({
                    ...entry,
                    delta: transformVec3(rigid, entry.delta as readonly number[]),
                }));
            }
            break;
        }
        case 'assign-material': {
            if (Array.isArray(source.point)) next.point = transformPoint(rigid, source.point as readonly number[]);
            if (source.by && (source.by as Record<string, unknown>).kind === 'bounds') {
                const bounds = source.by as Record<string, unknown>;
                const min = bounds.min as readonly number[];
                const max = bounds.max as readonly number[];
                const corners: [number, number, number][] = [];
                for (const x of [min[0]!, max[0]!]) {
                    for (const y of [min[1]!, max[1]!]) {
                        for (const z of [min[2]!, max[2]!]) corners.push(rigidPoint(rigid, [x, y, z]));
                    }
                }
                next.by = {
                    kind: 'bounds',
                    min: [0, 1, 2].map((axis) => Math.min(...corners.map((corner) => corner[axis]!))),
                    max: [0, 1, 2].map((axis) => Math.max(...corners.map((corner) => corner[axis]!))),
                };
            }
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
                rewritten.objects = (clip.objects as readonly Record<string, unknown>[]).map((track) => ({
                    ...track,
                    object: prefix(namespace, track.object),
                    keys: (track.keys as readonly Record<string, unknown>[]).map((key) => ({
                        ...key,
                        offset: transformVec3(rigid, key.offset as readonly number[]),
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
            break;
    }
    return next as unknown as Command;
}

function resolveParams<P extends ModelParams>(definition: ModelDef<P>, overrides: Partial<ParamValues<P>> | undefined): Record<string, number> {
    const values: Record<string, number> = {};
    for (const [name, spec] of Object.entries(definition.params)) {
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

const registry = new WeakMap<Project, Map<string, ModelInstanceRef>>();

function registryOf(project: Project): Map<string, ModelInstanceRef> {
    let map = registry.get(project);
    if (!map) {
        map = new Map();
        registry.set(project, map);
    }
    return map;
}

interface RunResult {
    readonly ports: Readonly<Record<string, ModelPort>>;
    readonly objects: readonly number[];
    readonly definitions: readonly number[];
}

function runModel<P extends ModelParams>(
    project: Project,
    definition: ModelDef<P>,
    overrides: Partial<ParamValues<P>> | undefined,
    namespace: string,
    rigid: Rigid,
): RunResult {
    const values = resolveParams(definition, overrides);
    const valuesFrozen = Object.freeze({ ...values });
    // Own ids are zero-based inside a module; the tables map them to host ids.
    const definitions: number[] = [];
    const objects: number[] = [];
    const outputObjects: number[] = [];
    const outputDefinitions: number[] = [];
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
                const mapped = rewrite(command, namespace, rigid, definitionsInBatch, objectsInBatch);
                if (['add-mesh', 'add-boxy', 'loft', 'sweep'].includes(kind)) definitionsInBatch.push(nextDefinition++);
                if (kind === 'place') objectsInBatch.push(nextObject++);
                return mapped;
            });
            const commit = project.edit(rewritten);
            const results = commit.results.map((rawResult, index) => {
                const result = { ...(rawResult as unknown as Record<string, unknown>) };
                const kind = (commands[index] as unknown as Record<string, unknown>).kind as string;
                if (['add-mesh', 'add-boxy', 'loft', 'sweep'].includes(kind) && typeof result.definition === 'number') {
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
                return result as unknown as (typeof commit.results)[number];
            });
            definitions.length = 0;
            definitions.push(...definitionsInBatch);
            objects.length = 0;
            objects.push(...objectsInBatch);
            // Outputs track only ids created by this context (and nested ones
            // come from place), in host space.
            for (const host of definitionsInBatch) if (!outputDefinitions.includes(host)) outputDefinitions.push(host);
            for (const host of objectsInBatch) if (!outputObjects.includes(host)) outputObjects.push(host);
            return { document: commit.document, results };
        },
        port(point, options = {}) {
            return {
                point: rigidPoint(rigid, point),
                ...(options.normal ? { normal: rigidVector(rigid, options.normal) } : {}),
                ...(options.up ? { up: rigidVector(rigid, options.up) } : {}),
                ...(options.rotation ? { rotation: quatMultiply(rigid.rotation, options.rotation) } : {}),
            };
        },
        place(child, options = {}) {
            const reference = placeWithin(project, child, options, namespace, rigid);
            outputObjects.push(...reference.objects);
            outputDefinitions.push(...reference.definitions);
            return reference;
        },
    };
    const produced = definition.build(context, valuesFrozen as ParamValues<P>) ?? {};
    const ports: Record<string, ModelPort> = {};
    for (const [name, port] of Object.entries(produced.ports ?? {})) {
        ports[name] = {
            point: rigidPoint(rigid, port.point),
            ...(port.normal ? { normal: rigidVector(rigid, port.normal) } : {}),
            ...(port.up ? { up: rigidVector(rigid, port.up) } : {}),
            ...(port.rotation ? { rotation: quatMultiply(rigid.rotation, port.rotation) } : {}),
        };
    }
    return { ports, objects: outputObjects, definitions: outputDefinitions };
}

function placeWithin<P extends ModelParams>(
    project: Project,
    definition: ModelDef<P>,
    options: ModelPlaceOptions<P>,
    parentNamespace: string,
    parentRigid: Rigid,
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
    const localRigid = asRigid({ at: options.at, local: options.local });
    const rigid = rigidCompose(parentRigid, localRigid);
    const result = runModel(project, definition, options.params, path, rigid);
    const reference: ModelInstanceRef = {
        key,
        path,
        definitionKey: definition.key,
        params: Object.freeze(resolveParams(definition, options.params)),
        ports: Object.freeze(result.ports),
        objects: Object.freeze(result.objects),
        definitions: Object.freeze(result.definitions),
    };
    registryOf(project).set(path, reference);
    return reference;
}

/** Places a reusable model module into a project at the current revision. */
export function modelPlace<P extends ModelParams>(project: Project, definition: ModelDef<P>, options: ModelPlaceOptions<P> = {}): ModelInstanceRef {
    return placeWithin(project, definition, options, '', IDENTITY_RIGID);
}

/** Looks up a placed module instance by its stable key path. */
export function modelInspect(project: Project, path: string): ModelInstanceRef | undefined {
    return registryOf(project).get(path);
}

/** Lists every module instance placed in this project, in placement order. */
export function modelInstances(project: Project): readonly ModelInstanceRef[] {
    return [...registryOf(project).values()];
}
