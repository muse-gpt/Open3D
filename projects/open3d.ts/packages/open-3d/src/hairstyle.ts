import type { HairEngineResult, HairScalpMesh, HairStrandRoot } from './hair_engine.js';
import type { Project, ProjectCommit } from './project.js';
import type { ProjectHairstyleCommandResult } from './document.js';
import { native } from './native.js';

/** Independent saveable hairstyle asset document. */
export interface HairstyleAsset {
    readonly name: string;
    readonly schemaVersion?: number;
    readonly guideCurves: readonly HairStrandRoot[];
}

/** Saved project hairstyle asset and whether it currently contributes strands. */
export interface ProjectHairstyleState {
    readonly asset: HairstyleAsset;
    readonly mounted: boolean;
}

function normalizeRoot(root: HairStrandRoot): HairStrandRoot {
    return {
        ...root,
        layerOffsetMm: root.layerOffsetMm ?? 0,
        widthAxis: root.widthAxis ?? [1, 0, 0],
        widths: root.widths ?? [4, 1],
        twistDegrees: root.twistDegrees ?? 0,
        splits: root.splits ?? 1,
        splitSpreadMm: root.splitSpreadMm ?? 0,
        overlapOrder: root.overlapOrder ?? 0,
    };
}

function normalizeAsset(asset: HairstyleAsset): HairstyleAsset {
    return {
        name: asset.name,
        schemaVersion: asset.schemaVersion ?? 1,
        guideCurves: asset.guideCurves.map(normalizeRoot),
    };
}

/** Validates, normalizes and serializes one independent hairstyle asset document. */
export function serializeHairstyleAsset(asset: HairstyleAsset): string {
    return native.hairstyleParse(JSON.stringify(normalizeAsset(asset)));
}

/** Parses and validates one standalone hairstyle asset document JSON text. */
export function parseHairstyleAsset(text: string): HairstyleAsset {
    return JSON.parse(native.hairstyleParse(text)) as HairstyleAsset;
}

/** Parses the JSON payload returned by project hairstyle commands and reads. */
export function parseProjectHairstyleState(json: string): ProjectHairstyleState {
    return JSON.parse(json) as ProjectHairstyleState;
}

/** Reads the saved project hairstyle asset and mount state from canonical text. */
export function readProjectHairstyle(documentText: string): ProjectHairstyleState | undefined {
    const raw = native.hairstyleRead(documentText);
    return raw == null ? undefined : parseProjectHairstyleState(raw);
}

/** Evaluates the mounted hairstyle against a current scalp; unmounted projects return undefined. */
export function evaluateHairstyleDocument(
    documentText: string,
    scalp: HairScalpMesh,
): HairEngineResult | undefined {
    const raw = native.hairstyleEvaluate(documentText, {
        positions: scalp.positions,
        triangles: scalp.triangles,
    });
    return raw == null ? undefined : raw as HairEngineResult;
}

/** Saves a new independent hairstyle asset into the project in one undoable step. */
export function defineProjectHairstyle(project: Project, asset: HairstyleAsset): ProjectCommit {
    return project.edit([{ kind: 'hairstyle-define', assetJson: serializeHairstyleAsset(asset) }]);
}

/** Replaces the saved hairstyle asset while preserving its mounted state. */
export function replaceProjectHairstyle(project: Project, asset: HairstyleAsset): ProjectCommit {
    return project.edit([{ kind: 'hairstyle-replace', assetJson: serializeHairstyleAsset(asset) }]);
}

/** Mounts the saved hairstyle asset in one undoable step. */
export function mountProjectHairstyle(project: Project): ProjectCommit {
    return project.edit([{ kind: 'hairstyle-mount' }]);
}

/** Unmounts the hairstyle while retaining its saved asset document. */
export function unmountProjectHairstyle(project: Project): ProjectCommit {
    return project.edit([{ kind: 'hairstyle-unmount' }]);
}

/** Reads the state from one accepted project hairstyle command result. */
export function projectHairstyleResultState(result: ProjectHairstyleCommandResult): ProjectHairstyleState {
    return parseProjectHairstyleState(result.hairstyleJson);
}