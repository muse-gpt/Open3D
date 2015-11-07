/**
 * Reusable model presets: named variants that store source definition keys,
 * revisions, parameters and placement overrides without copying any mesh.
 */
import type { Command } from './document.js';
import { lookupModelDefinition, modelInspect, modelInstances, resolveModelParams, type ModelInstanceRef } from './model.js';
import type { Project } from './project.js';

/** Namespace of the persisted preset document. */
export const PRESET_SCHEMA = 'open-3d.preset/v0' as const;

/** One model part inside a preset, addressed by its root instance path. */
export interface ModelPresetPart {
    readonly path: string;
    readonly definition: string;
    readonly definitionRevision: string;
    readonly params: Readonly<Record<string, number | string>>;
}

/** One placement material override stored with a preset. */
export interface ModelPresetOverride {
    readonly object: string;
    readonly slot: number;
    readonly material: number;
}

/** A named variant of model parts and placement overrides. */
export interface ModelPreset {
    readonly schema: typeof PRESET_SCHEMA;
    readonly name: string;
    readonly note?: string;
    readonly parts: readonly ModelPresetPart[];
    readonly overrides?: readonly ModelPresetOverride[];
}

/** Authoring input of one preset; parameters default to the definition defaults. */
export interface ModelPresetInput {
    readonly name: string;
    readonly note?: string;
    readonly parts: readonly {
        readonly path: string;
        readonly definition: string;
        readonly definitionRevision?: string;
        readonly params?: Readonly<Record<string, number | string>>;
    }[];
    readonly overrides?: readonly ModelPresetOverride[];
}

/** What applying one preset changed. */
export interface PresetApplyResult {
    readonly name: string;
    readonly revision: number;
    readonly parts: readonly ModelInstanceRef[];
}

const presets = new Map<string, ModelPreset>();

function freezePreset(preset: ModelPreset): ModelPreset {
    const parts = preset.parts.map((part) =>
        Object.freeze({
            path: part.path,
            definition: part.definition,
            definitionRevision: part.definitionRevision,
            params: Object.freeze({ ...part.params }),
        }),
    );
    const overrides = preset.overrides?.map((override) => Object.freeze({ ...override }));
    return Object.freeze({
        schema: PRESET_SCHEMA,
        name: preset.name,
        ...(preset.note === undefined ? {} : { note: preset.note }),
        parts: Object.freeze(parts),
        ...(overrides === undefined ? {} : { overrides: Object.freeze(overrides) }),
    });
}

function validatePartPath(path: string): void {
    if (!/^[a-z0-9][a-z0-9._-]*$/i.test(path)) {
        throw new RangeError(`preset part path \`${path}\` must be a root instance key`);
    }
}

function resolvePart(part: ModelPresetInput['parts'][number]): ModelPresetPart {
    validatePartPath(part.path);
    if (typeof part.definition !== 'string' || part.definition.length === 0) {
        throw new RangeError(`preset part \`${part.path}\` needs a definition key`);
    }
    const definition = lookupModelDefinition(part.definition);
    if (!definition) {
        throw new RangeError(`preset part \`${part.path}\` names an unloaded model definition \`${part.definition}\``);
    }
    return {
        path: part.path,
        definition: definition.key,
        definitionRevision: part.definitionRevision ?? definition.revision,
        params: resolveModelParams(definition, part.params),
    };
}

/** Declares and registers a named preset; duplicate names are refused. */
export function definePreset(input: ModelPresetInput): ModelPreset {
    const name = input.name.trim();
    if (name.length === 0) throw new RangeError('a preset needs a name');
    if (presets.has(name)) throw new RangeError(`preset \`${name}\` is already defined`);
    const preset = freezePreset({
        schema: PRESET_SCHEMA,
        name,
        ...(input.note === undefined ? {} : { note: input.note }),
        parts: input.parts.map(resolvePart),
        ...(input.overrides === undefined ? {} : { overrides: input.overrides }),
    });
    presets.set(preset.name, preset);
    return preset;
}

/** Lists every preset registered in this process, in declaration order. */
export function listPresets(): readonly ModelPreset[] {
    return [...presets.values()];
}

/** Looks up one registered preset by name. */
export function lookupPreset(name: string): ModelPreset | undefined {
    return presets.get(name);
}

/** Captures the current root model instances of a project as a reusable preset. */
export function capturePreset(
    project: Project,
    name: string,
    options: { readonly paths?: readonly string[]; readonly note?: string } = {},
): ModelPreset {
    const instances = modelInstances(project).filter(
        (entry) => !entry.path.includes('/') && (options.paths === undefined || options.paths.includes(entry.path)),
    );
    const summary = project.current().summary();
    const overrides: ModelPresetOverride[] = [];
    for (const instance of instances) {
        const ids = new Set(instance.objects);
        for (const object of summary.objects) {
            if (!ids.has(object.id)) continue;
            for (const override of object.materialOverrides) {
                overrides.push({ object: object.name, slot: override.slot, material: override.material });
            }
        }
    }
    return freezePreset({
        schema: PRESET_SCHEMA,
        name,
        ...(options.note === undefined ? {} : { note: options.note }),
        parts: instances.map((instance) => {
            const definition = lookupModelDefinition(instance.definitionKey);
            return {
                path: instance.path,
                definition: instance.definitionKey,
                definitionRevision: definition?.revision ?? '1',
                params: { ...instance.params },
            };
        }),
        ...(overrides.length === 0 ? {} : { overrides }),
    });
}

/** Serializes one preset as pretty JSON text. */
export function serializePreset(preset: ModelPreset): string {
    return `${JSON.stringify(preset, null, 2)}\n`;
}

/** Parses and validates one stored preset document. */
export function parsePreset(text: string): ModelPreset {
    let raw: unknown;
    try {
        raw = JSON.parse(text);
    }
    catch (error) {
        throw new RangeError(`preset text is not JSON: ${error instanceof Error ? error.message : String(error)}`);
    }
    const record = raw as Record<string, unknown>;
    if (!record || typeof record !== 'object' || Array.isArray(record)) throw new RangeError('a preset must be a JSON object');
    if (record.schema !== PRESET_SCHEMA) throw new RangeError(`preset schema must be \`${PRESET_SCHEMA}\``);
    if (typeof record.name !== 'string' || record.name.trim().length === 0) throw new RangeError('a preset needs a name');
    if (!Array.isArray(record.parts)) throw new RangeError('a preset needs a `parts` array');
    const parts: ModelPresetPart[] = record.parts.map((entry, index) => {
        const part = entry as Record<string, unknown>;
        if (!part || typeof part !== 'object' || Array.isArray(part)) throw new RangeError(`preset part ${index} must be an object`);
        if (typeof part.path !== 'string') throw new RangeError(`preset part ${index} needs a \`path\``);
        validatePartPath(part.path);
        if (typeof part.definition !== 'string' || part.definition.length === 0) {
            throw new RangeError(`preset part ${index} needs a \`definition\``);
        }
        if (typeof part.definitionRevision !== 'string' || part.definitionRevision.length === 0) {
            throw new RangeError(`preset part ${index} needs a \`definitionRevision\``);
        }
        if (!part.params || typeof part.params !== 'object' || Array.isArray(part.params)) {
            throw new RangeError(`preset part ${index} needs a \`params\` object`);
        }
        const params: Record<string, number | string> = {};
        for (const [key, value] of Object.entries(part.params as Record<string, unknown>)) {
            if (typeof value === 'number') {
                if (!Number.isFinite(value)) throw new RangeError(`preset part \`${part.path}\` parameter \`${key}\` is not finite`);
                params[key] = value;
            }
            else if (typeof value === 'string') {
                params[key] = value;
            }
            else {
                throw new RangeError(`preset part \`${part.path}\` parameter \`${key}\` must be a number or string`);
            }
        }
        return { path: part.path, definition: part.definition, definitionRevision: part.definitionRevision, params };
    });
    const overrides = record.overrides === undefined ? undefined : (record.overrides as unknown[]).map((entry, index) => {
        const override = entry as Record<string, unknown>;
        if (!override || typeof override !== 'object' || typeof override.object !== 'string') {
            throw new RangeError(`preset override ${index} needs an \`object\` name`);
        }
        if (!Number.isInteger(override.slot) || (override.slot as number) < 0) throw new RangeError(`preset override ${index} needs an integer slot`);
        if (!Number.isInteger(override.material) || (override.material as number) < 0) throw new RangeError(`preset override ${index} needs an integer material`);
        return { object: override.object, slot: override.slot as number, material: override.material as number };
    });
    return freezePreset({
        schema: PRESET_SCHEMA,
        name: record.name,
        ...(typeof record.note === 'string' ? { note: record.note } : {}),
        parts,
        ...(overrides === undefined ? {} : { overrides }),
    });
}

/**
 * Applies one preset as a single undoable transaction: each root part is
 * placed, reconfigured or swapped with bindings preserved, then placement
 * material overrides are written by object name.
 */
export function applyPreset(project: Project, preset: ModelPreset): PresetApplyResult {
    if (preset.schema !== PRESET_SCHEMA) throw new RangeError(`preset schema must be \`${PRESET_SCHEMA}\``);
    return project.transaction(() => {
        const parts: ModelInstanceRef[] = [];
        for (const part of preset.parts) {
            const definition = lookupModelDefinition(part.definition);
            if (!definition) {
                throw new RangeError(`preset \`${preset.name}\`: model definition \`${part.definition}\` is not loaded`);
            }
            const resolved = resolveModelParams(definition, part.params);
            const existing = modelInspect(project, part.path);
            if (!existing) {
                parts.push(project.model.place(definition, { key: part.path, params: resolved }));
            }
            else if (existing.definitionKey === definition.key) {
                parts.push(project.model.reconfigure(part.path, { params: resolved, preserve: true }));
            }
            else {
                parts.push(project.model.replace(part.path, definition, { params: resolved, preserve: true }));
            }
        }
        if (preset.overrides && preset.overrides.length > 0) {
            const objects = new Map(project.current().summary().objects.map((object) => [object.name, object.id]));
            const commands: Command[] = preset.overrides.map((override) => {
                const object = objects.get(override.object);
                if (object === undefined) {
                    throw new RangeError(`preset \`${preset.name}\`: placement \`${override.object}\` does not exist`);
                }
                return { kind: 'override-material', object, slot: override.slot, material: override.material };
            });
            project.edit(commands);
        }
        return { name: preset.name, revision: project.revision, parts };
    });
}
