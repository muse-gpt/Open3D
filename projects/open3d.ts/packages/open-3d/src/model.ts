import type { Command, Commit } from './document.js';
import { native } from './native.js';
import type { ModelRecord } from './document.js';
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
    readonly params: Readonly<Record<string, number | string>>;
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
    const definition: ModelDef<P> = Object.freeze({
        kind: 'ModelDef' as const,
        key: specification.key,
        params: Object.freeze({ ...(specification.params ?? {}) }) as P,
        build: specification.build,
    });
    definedModels.set(specification.key, definition as unknown as ModelDef<ModelParams>);
    return definition;
}

/** Parameter overrides accepted by the options-shaped reconfigure call. */
export interface ModelReconfigureOptions {
    readonly params?: Readonly<Record<string, number | string>>;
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

const registry = new WeakMap<Project, Map<string, ModelInstanceRef>>();
const definedModels = new Map<string, ModelDef<ModelParams>>();
let placementDepth = 0;
let editCounter = 0;

function recordOf(reference: ModelInstanceRef): ModelRecord {
    return {
        key: reference.key,
        path: reference.path,
        definitionKey: reference.definitionKey,
        params: Object.entries(reference.params).map(([name, value]) =>
            typeof value === 'number' ? { name, number: value } : { name, color: value },
        ),
        ports: Object.entries(reference.ports).map(([name, port]) => ({
            name,
            point: port.point,
            ...(port.normal ? { normal: port.normal } : {}),
            ...(port.up ? { up: port.up } : {}),
            ...(port.rotation ? { rotation: port.rotation } : {}),
        })),
        objects: [...reference.objects],
        definitions: [...reference.definitions],
    };
}

function referenceOf(record: ModelRecord): ModelInstanceRef {
    const params: Record<string, number | string> = {};
    for (const entry of record.params) {
        if (entry.number !== undefined) params[entry.name] = entry.number;
        else if (entry.color !== undefined) params[entry.name] = entry.color;
    }
    const ports: Record<string, ModelPort> = {};
    for (const port of record.ports) {
        ports[port.name] = {
            point: port.point,
            ...(port.normal ? { normal: port.normal } : {}),
            ...(port.up ? { up: port.up } : {}),
            ...(port.rotation ? { rotation: port.rotation } : {}),
        };
    }
    return Object.freeze({
        key: record.key,
        path: record.path,
        definitionKey: record.definitionKey,
        params: Object.freeze(params),
        ports: Object.freeze(ports),
        objects: Object.freeze([...record.objects]),
        definitions: Object.freeze([...record.definitions]),
    });
}

function registryOf(project: Project): Map<string, ModelInstanceRef> {
    let map = registry.get(project);
    if (!map) {
        map = new Map();
        for (const record of project.current().models()) {
            map.set(record.path, referenceOf(record));
        }
        registry.set(project, map);
    }
    return map;
}

function persistModels(project: Project): void {
    const entries = [...registryOf(project).values()];
    if (entries.length === 0) return;
    project.edit(entries.map((entry) => ({ kind: 'record-model' as const, record: recordOf(entry) })));
    editCounter += 1;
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
                if (DEFINITION_COMMAND_KINDS.has(kind)) definitionsInBatch.push(nextDefinition++);
                if (kind === 'place') objectsInBatch.push(nextObject++);
                return mapped;
            });
            const commit = project.edit(rewritten);
            editCounter += 1;
            const results = commit.results.map((rawResult, index) => {
                const result = { ...(rawResult as unknown as Record<string, unknown>) };
                const kind = (commands[index] as unknown as Record<string, unknown>).kind as string;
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
            return { document: commit.document, results, changed: commit.changed };
        },
        port(point, options = {}) {
            return {
                point: rigidPoint(rigid, point),
                ...(options.normal ? { normal: rigidVector(rigid, options.normal) } : {}),
                ...(options.up ? { up: rigidVector(rigid, options.up) } : {}),
                ...(options.rotation ? { rotation: composeBatch(rigid, [{ translation: [0, 0, 0], rotation: options.rotation as Rigid['rotation'] }])[0]!.rotation } : {}),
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
            ...(port.rotation ? { rotation: composeBatch(rigid, [{ translation: [0, 0, 0], rotation: port.rotation as Rigid['rotation'] }])[0]!.rotation } : {}),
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
    placementDepth += 1;
    let reference: ModelInstanceRef;
    try {
        const result = runModel(project, definition, options.params, path, rigid);
        reference = {
            key,
            path,
            definitionKey: definition.key,
            params: Object.freeze(resolveParams(definition, options.params)),
            ports: Object.freeze(result.ports),
            objects: Object.freeze(result.objects),
            definitions: Object.freeze(result.definitions),
        };
        registryOf(project).set(path, reference);
    }
    finally {
        placementDepth -= 1;
    }
    if (placementDepth === 0) {
        persistModels(project);
    }
    return reference;
}

/** Places a reusable model module into a project at the current revision. */
export function modelPlace<P extends ModelParams>(project: Project, definition: ModelDef<P>, options: ModelPlaceOptions<P> = {}): ModelInstanceRef {
    return placeWithin(project, definition, options, '', IDENTITY_RIGID);
}

/**
 * Rebuilds a root model instance with new parameter values, keeping its path,
 * key and definition identity while replacing its placements and definitions.
 *
 * Parameters are merged over the instance's current values and validated before
 * anything is touched. A failed rebuild restores the previous document body and
 * registry entries; clips that still drive the old placements or definitions
 * refuse the change before removal starts.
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
    if (path.includes('/')) {
        throw new RangeError(`model instance \`${path}\` is nested; reconfigure its root instance instead`);
    }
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
    const merged = {
        ...(previous.params as Record<string, number | string>),
        ...((overrides ?? {}) as Record<string, number | string>),
    };
    const resolved = resolveParams(definition, merged as Partial<ParamValues<any>>);
    const backup = new Map(map);
    const subtree = [...map.keys()].filter((entry) => entry === path || entry.startsWith(`${path}/`));
    const objects = new Set<number>();
    const definitions = new Set<number>();
    for (const entry of subtree) {
        const reference = map.get(entry);
        if (!reference) continue;
        for (const id of reference.objects) objects.add(id);
        for (const id of reference.definitions) definitions.add(id);
    }
    const startEdits = editCounter;
    try {
        for (const entry of subtree) map.delete(entry);
        project.edit([
            ...subtree.map((entry) => ({ kind: 'forget-model' as const, path: entry })),
            ...[...objects].map((object) => ({ kind: 'remove-object' as const, object })),
            ...[...definitions].map((definitionId) => ({ kind: 'remove-definition' as const, definition: definitionId })),
        ]);
        editCounter += 1;
        placementDepth += 1;
        try {
            const result = runModel(project, definition, resolved as Partial<ParamValues<any>>, path, IDENTITY_RIGID);
            const reference: ModelInstanceRef = {
                key: previous.key,
                path,
                definitionKey: definition.key,
                params: Object.freeze(resolved as Record<string, number | string>),
                ports: Object.freeze(result.ports),
                objects: Object.freeze(result.objects),
                definitions: Object.freeze(result.definitions),
            };
            map.set(path, reference);
        }
        finally {
            placementDepth -= 1;
        }
        if (placementDepth === 0) persistModels(project);
        return map.get(path)!;
    }
    catch (error) {
        const applied = editCounter - startEdits;
        for (let step = 0; step < applied; step += 1) {
            try {
                project.undo();
            }
            catch {
                break;
            }
        }
        map.clear();
        for (const [entry, reference] of backup) map.set(entry, reference);
        throw error;
    }
}

/** Looks up a placed module instance by its stable key path. */
export function modelInspect(project: Project, path: string): ModelInstanceRef | undefined {
    return registryOf(project).get(path);
}

/** Lists every module instance placed in this project, in placement order. */
export function modelInstances(project: Project): readonly ModelInstanceRef[] {
    return [...registryOf(project).values()];
}
