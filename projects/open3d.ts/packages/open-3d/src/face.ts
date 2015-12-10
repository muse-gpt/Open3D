/**
 * Calibrated face authoring controls for the first batch: appearance colour,
 * neutral rest shape, two vetted local presets and one eye-spacing micro
 * adjustment. Controls outside the calibrated domain stay on the legacy model
 * parameters and are not advertised here.
 */
import { updateModelParams } from './model.js';
import type { ModelInstanceRef } from './model.js';
import type { Project } from './project.js';

/** Which authoring layer owns one control. */
export type FaceControlOwner = 'neutral' | 'calibration' | 'appearance';

/** Whether a calibrated control is open for first-batch authoring or still a candidate. */
export type FaceControlStatus = 'open' | 'candidate';

/** One first-batch calibrated control declaration. */
export interface FaceControlSpec {
    readonly id: string;
    readonly owner: FaceControlOwner;
    readonly status: FaceControlStatus;
    readonly baseline: number | string;
    readonly min?: number;
    readonly max?: number;
    readonly unit?: string;
    /** Parts or state this control recomputes together. */
    readonly affects: readonly string[];
    /** State this control must leave untouched when it runs. */
    readonly keeps: readonly string[];
    /** Invariants that follow the evaluated calibration. */
    readonly invariants: readonly string[];
    /** Actions whose evidence covers this control. */
    readonly actions: readonly string[];
}

/** One jointly forbidden combination of two calibrated controls. */
export interface FaceJointForbidden {
    readonly a: string;
    readonly aMin: number;
    readonly aMax: number;
    readonly b: string;
    readonly bMin: number;
    readonly bMax: number;
    readonly reason: string;
}

const FACE_ACTIONS = Object.freeze(['neutral', 'half-blink', 'full-blink', 'side-glance', 'smile-talk', 'single-eye-zero'] as const);
const MOUTH_ACTIONS = Object.freeze(['neutral', 'smile-talk', 'single-eye-zero'] as const);

/** The first-batch calibrated face controls. */
export const ANIME_FACE_CONTROLS: readonly FaceControlSpec[] = Object.freeze([
    Object.freeze({
        id: 'irisColor',
        owner: 'appearance',
        status: 'open',
        baseline: '#666773',
        unit: 'color',
        affects: ['material.iris'],
        keeps: ['geometry', 'expression-calibration', 'clothing-fit'],
        invariants: Object.freeze(['iris colour edits never rebuild geometry']),
        actions: FACE_ACTIONS,
    }),
    Object.freeze({
        id: 'eyeSpacing',
        owner: 'calibration',
        status: 'open',
        baseline: 1,
        min: 0.97,
        max: 1.05,
        unit: 'multiplier',
        affects: ['face.socket', 'eye', 'iris', 'pupil', 'eyelid', 'lash', 'gaze'],
        keeps: ['eyeball-radius', 'mouth', 'clothing-fit'],
        invariants: Object.freeze([
            'eye spacing shifts both sockets symmetrically',
            'eyeball radius stays constant',
            'left and right eyelids still close independently',
        ]),
        actions: FACE_ACTIONS,
    }),
    Object.freeze({
        id: 'mouthWidth',
        owner: 'neutral',
        status: 'candidate',
        baseline: 1,
        min: 0.9,
        max: 1.1,
        unit: 'multiplier',
        affects: ['face.lips'],
        keeps: ['morph.smile', 'audio', 'clothing-fit'],
        invariants: Object.freeze(['neutral mouth width leaves the smile amplitude alone']),
        actions: MOUTH_ACTIONS,
    }),
    Object.freeze({
        id: 'mouthNeutralLift',
        owner: 'neutral',
        status: 'candidate',
        baseline: 0,
        min: -1,
        max: 1,
        unit: 'mm',
        affects: ['face.lips'],
        keeps: ['morph.smile', 'audio', 'clothing-fit'],
        invariants: Object.freeze(['neutral mouth lift leaves the smile amplitude alone']),
        actions: MOUTH_ACTIONS,
    }),
    Object.freeze({
        id: 'mouthCorner',
        owner: 'calibration',
        status: 'candidate',
        baseline: 1,
        min: 0.9,
        max: 1.1,
        unit: 'multiplier',
        affects: ['morph.smile'],
        keeps: ['neutral-lips', 'audio', 'clothing-fit'],
        invariants: Object.freeze(['the smile calibration scales only the smile shape key']),
        actions: MOUTH_ACTIONS,
    }),
]);

/** Jointly forbidden calibrated control zones; each pair is refused before any edit. */
export const FACE_JOINT_FORBIDDEN_ZONES: readonly FaceJointForbidden[] = Object.freeze([
    Object.freeze({
        a: 'eyeSize',
        aMin: 1.1,
        aMax: 1.3,
        b: 'eyeSpacing',
        bMin: 0.97,
        bMax: 0.98,
        reason: 'enlarged eyes with a shrunken eye gap enter the forbidden nasal-bridge zone',
    }),
]);

/** Values accepted by {@link applyFaceParams} for calibrated controls. */
export interface FaceControlValues {
    readonly irisColor?: string;
    readonly eyeSpacing?: number;
    readonly mouthWidth?: number;
    readonly mouthNeutralLift?: number;
    readonly mouthCorner?: number;
    readonly eyeSize?: number;
    readonly eyeCornerTilt?: number;
}

/** One vetted local face preset scoped to this identity only. */
export interface FaceLocalPreset {
    readonly id: string;
    readonly note: string;
    readonly params: FaceControlValues;
}

/** Vetted calm eye preset. */
export const AnimeEyePresetCalm: FaceLocalPreset = Object.freeze({
    id: 'anime-eyes-calm',
    note: 'round neutral eyes with level corners',
    params: Object.freeze({ eyeSpacing: 1, eyeSize: 1, eyeCornerTilt: 0 }),
});

/** Vetted bright eye preset. */
export const AnimeEyePresetBright: FaceLocalPreset = Object.freeze({
    id: 'anime-eyes-bright',
    note: 'slightly wider eyes with lifted outer corners',
    params: Object.freeze({ eyeSpacing: 1.03, eyeSize: 1.06, eyeCornerTilt: 4 }),
});

const CALIBRATED = new Map(ANIME_FACE_CONTROLS.map((control) => [control.id, control]));

function checkNumber(id: string, value: number, min: number, max: number): void {
    if (!Number.isFinite(value)) throw new RangeError(`face control \`${id}\` must be a finite number`);
    if (value < min || value > max) throw new RangeError(`face control \`${id}\` value ${value} is outside [${min}, ${max}]`);
}

function checkForbiddenZones(observed: Readonly<Record<string, number | string | undefined>>, only?: ReadonlySet<string>): void {
    for (const zone of FACE_JOINT_FORBIDDEN_ZONES) {
        if (only !== undefined && !only.has(zone.a) && !only.has(zone.b)) continue;
        const a = observed[zone.a];
        const b = observed[zone.b];
        if (
            typeof a === 'number'
            && typeof b === 'number'
            && a >= zone.aMin
            && a <= zone.aMax
            && b >= zone.bMin
            && b <= zone.bMax
        ) {
            throw new RangeError(`face controls \`${zone.a}\` and \`${zone.b}\` enter the forbidden nasal-bridge zone: ${zone.reason}`);
        }
    }
}

/**
 * Validates first-batch calibrated controls, including the joint nasal-bridge
 * margin between eye enlargement and eye-spacing shrink.
 */
export function validateFaceControls(values: FaceControlValues): void {
    const spacing = values.eyeSpacing;
    const size = values.eyeSize;
    if (spacing !== undefined) checkNumber('eyeSpacing', spacing, 0.97, 1.05);
    if (size !== undefined) checkNumber('eyeSize', size, 0.75, 1.3);
    if (values.mouthWidth !== undefined) checkNumber('mouthWidth', values.mouthWidth, 0.9, 1.1);
    if (values.mouthNeutralLift !== undefined) checkNumber('mouthNeutralLift', values.mouthNeutralLift, -1, 1);
    if (values.mouthCorner !== undefined) checkNumber('mouthCorner', values.mouthCorner, 0.9, 1.1);
    if (values.eyeCornerTilt !== undefined) checkNumber('eyeCornerTilt', values.eyeCornerTilt, -12, 12);
    if (values.irisColor !== undefined && !/^#[0-9a-f]{6}([0-9a-f]{2})?$/i.test(values.irisColor)) {
        throw new RangeError('face control `irisColor` must be a #rrggbb colour');
    }
    checkForbiddenZones({ eyeSize: values.eyeSize, eyeSpacing: values.eyeSpacing });
}

interface RawFaceRecord {
    readonly id: number;
    readonly material?: number;
}

interface RawDefinitionRecord {
    readonly id: number;
    readonly name?: string;
    readonly mesh?: { readonly faces?: readonly RawFaceRecord[] };
}

interface IrisBinding {
    readonly slot: number;
    readonly shared: boolean;
    readonly definitions: readonly { readonly id: number; readonly faceIds: readonly number[] }[];
}

/** Resolves the iris material slot from definitions owned by one model instance. */
function resolveIrisBinding(project: Project, path: string): IrisBinding {
    const record = project.current().models().find((entry) => entry.path === path);
    if (!record) throw new RangeError(`model instance \`${path}\` does not exist`);
    const owned = new Set(record.definitions);
    const raw = JSON.parse(project.current().text) as { definitions?: readonly RawDefinitionRecord[] };
    const definitions = (raw.definitions ?? []).filter((definition) => typeof definition.name === 'string');
    const irisNames = new Set([`${path}/iris.L`, `${path}/iris.R`]);
    const ownedIris = definitions.filter((definition) => owned.has(definition.id) && irisNames.has(definition.name as string));
    if (ownedIris.length !== irisNames.size) {
        throw new RangeError(`model instance \`${path}\` lacks its owned iris definitions`);
    }
    const slots = new Set<number>();
    const bindings = ownedIris.map((definition) => {
        const faces = definition.mesh?.faces ?? [];
        const faceIds: number[] = [];
        for (const face of faces) {
            if (typeof face.material === 'number') slots.add(face.material);
            if (typeof face.id === 'number') faceIds.push(face.id);
        }
        if (faceIds.length === 0) throw new RangeError(`model instance \`${path}\` has an empty iris definition ${definition.id}`);
        return { id: definition.id, faceIds };
    });
    if (slots.size !== 1) {
        throw new RangeError(`model instance \`${path}\` has an ambiguous or missing iris material binding`);
    }
    const slot = [...slots][0]!;
    const irisIds = new Set(ownedIris.map((definition) => definition.id));
    const shared = definitions.some(
        (definition) =>
            !irisIds.has(definition.id)
            && (definition.mesh?.faces ?? []).some((face) => face.material === slot),
    );
    return { slot, shared, definitions: bindings };
}

/** Allocates one isolated material slot for a target instance and rebinds its iris faces. */
function isolateIrisSlot(project: Project, path: string, binding: IrisBinding, color: string): number {
    const existing = new Set(project.current().summary().materials.map((entry) => entry.name));
    let name = `${path}/iris-isolated`;
    let suffix = 1;
    while (existing.has(name)) {
        name = `${path}/iris-isolated.${suffix}`;
        suffix += 1;
    }
    const created = project.edit([{ kind: 'add-material', name, color }]);
    const slot = (created.results[0] as { slot: number }).slot;
    for (const definition of binding.definitions) {
        project.edit([{ kind: 'assign-material', definition: definition.id, by: { kind: 'ids', ids: [...definition.faceIds] }, slot }]);
    }
    return slot;
}

/** Applies calibrated face parameters to one placed head as one undoable rebuild. */
export function applyFaceParams(project: Project, path: string, values: FaceControlValues): ModelInstanceRef {
    validateFaceControls(values);
    const entries = Object.entries(values).filter((entry): entry is [string, number | string] => entry[1] !== undefined);
    const params = Object.fromEntries(entries);
    // A partial edit must still respect joint zones against the parameters the
    // placed head already carries, for example enlarged eyes plus a new gap.
    const current = project.inspectModel(path)?.params ?? {};
    const observed: Record<string, number | string | undefined> = { ...current };
    for (const [key, value] of entries) observed[key] = value;
    checkForbiddenZones(observed, new Set(entries.map((entry) => entry[0])));
    // Iris colour is an appearance control: update its material slot and stored
    // parameter without rebuilding any geometry or refitting attached pieces.
    if (entries.length === 1 && entries[0][0] === 'irisColor' && typeof entries[0][1] === 'string') {
        const color = entries[0][1];
        const binding = resolveIrisBinding(project, path);
        return project.transaction(() => {
            if (binding.shared) {
                isolateIrisSlot(project, path, binding, color);
            }
            else {
                project.edit([{ kind: 'material-update', slot: binding.slot, color }]);
            }
            return updateModelParams(project, path, { irisColor: color });
        });
    }
    return project.model.reconfigure(path, { params, preserve: true });
}

/** Applies one vetted local preset to one placed head without changing other identities. */
export function applyFaceLocalPreset(project: Project, path: string, preset: FaceLocalPreset): ModelInstanceRef {
    return applyFaceParams(project, path, preset.params);
}

/** Reports the first-batch declarations covering one parameter id. */
export function faceControlSpec(id: string): FaceControlSpec | undefined {
    return CALIBRATED.get(id);
}
