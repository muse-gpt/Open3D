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

/** One first-batch calibrated control declaration. */
export interface FaceControlSpec {
    readonly id: string;
    readonly owner: FaceControlOwner;
    readonly min?: number;
    readonly max?: number;
    readonly unit?: string;
    /** Parts or state this control recomputes together. */
    readonly affects: readonly string[];
}

/** The first-batch calibrated face controls. */
export const ANIME_FACE_CONTROLS: readonly FaceControlSpec[] = Object.freeze([
    Object.freeze({ id: 'irisColor', owner: 'appearance', affects: ['material.iris'] }),
    Object.freeze({
        id: 'eyeSpacing',
        owner: 'calibration',
        min: 0.97,
        max: 1.05,
        affects: ['face.socket', 'eye', 'iris', 'pupil', 'eyelid', 'lash', 'gaze'],
    }),
    Object.freeze({
        id: 'mouthWidth',
        owner: 'neutral',
        min: 0.9,
        max: 1.1,
        affects: ['face.lips'],
    }),
    Object.freeze({
        id: 'mouthNeutralLift',
        owner: 'neutral',
        min: -1,
        max: 1,
        unit: 'mm',
        affects: ['face.lips'],
    }),
    Object.freeze({
        id: 'mouthCorner',
        owner: 'calibration',
        min: 0.9,
        max: 1.1,
        affects: ['morph.smile'],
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

/**
 * Validates first-batch calibrated controls, including the joint nasal-bridge
 * margin between eye enlargement and eye-spacing shrink.
 */
export function validateFaceControls(values: FaceControlValues): void {
    const spacing = values.eyeSpacing;
    const size = values.eyeSize;
    if (spacing !== undefined) checkNumber('eyeSpacing', spacing, 0.97, 1.05);
    if (size !== undefined && size < 0.75) throw new RangeError('face control `eyeSize` is outside its calibrated minimum');
    if (values.mouthWidth !== undefined) checkNumber('mouthWidth', values.mouthWidth, 0.9, 1.1);
    if (values.mouthNeutralLift !== undefined) checkNumber('mouthNeutralLift', values.mouthNeutralLift, -1, 1);
    if (values.mouthCorner !== undefined) checkNumber('mouthCorner', values.mouthCorner, 0.9, 1.1);
    if (values.eyeCornerTilt !== undefined) checkNumber('eyeCornerTilt', values.eyeCornerTilt, -12, 12);
    if (values.irisColor !== undefined && !/^#[0-9a-f]{6}([0-9a-f]{2})?$/i.test(values.irisColor)) {
        throw new RangeError('face control `irisColor` must be a #rrggbb colour');
    }
    if (spacing !== undefined && size !== undefined && spacing < 0.98 && size > 1.1) {
        throw new RangeError('face controls `eyeSize` and `eyeSpacing` enter the forbidden nasal-bridge zone');
    }
}

/** Applies calibrated face parameters to one placed head as one undoable rebuild. */
export function applyFaceParams(project: Project, path: string, values: FaceControlValues): ModelInstanceRef {
    validateFaceControls(values);
    const entries = Object.entries(values).filter((entry): entry is [string, number | string] => entry[1] !== undefined);
    const params = Object.fromEntries(entries);
    // Iris colour is an appearance control: update its material slot and stored
    // parameter without rebuilding any geometry or refitting attached pieces.
    if (entries.length === 1 && entries[0][0] === 'irisColor' && typeof entries[0][1] === 'string') {
        const materials = project.current().summary().materials;
        const slot = materials.findIndex(
            (entry) => entry.name === `${path}/iris-gray` || entry.name.endsWith('/iris-gray') || entry.name === 'iris-gray',
        );
        if (slot < 0) return project.model.reconfigure(path, { params, preserve: true });
        return project.transaction(() => {
            project.edit([{ kind: 'material-update', slot, color: entries[0][1] as string }]);
            return updateModelParams(project, path, { irisColor: entries[0][1] as string });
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
