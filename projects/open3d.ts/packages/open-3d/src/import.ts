/**
 * Asset import: OBJ text or a binary GLB becomes a new project.
 *
 * The result is a fresh project at revision one. Authoring history, modifiers,
 * hidden controllers and sculpting strokes are never invented; source features
 * the importer cannot represent are reported in `warnings` instead of being
 * dropped silently.
 */
import { Project } from './project.js';
import { native } from './native.js';

/** Exchange formats accepted by {@link importAsset}. */
export type ImportFormat = 'obj' | 'glb';

/** One import request. */
export interface ImportAssetRequest {
    /** File format; `obj` reads UTF-8 text and `glb` reads a binary container. */
    readonly format: ImportFormat;
    /** File bytes. An `ArrayBuffer` is read without copying. */
    readonly source: ArrayBuffer | Uint8Array;
    /** External companion files keyed by the exact glTF `uri` they satisfy. */
    readonly resources?: Record<string, Uint8Array>;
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

/** The new project and the report of the import that produced it. */
export interface ImportedAsset {
    readonly project: Project;
    readonly report: ImportReport;
}

/** Imports an OBJ or GLB asset as a fresh project. */
export async function importAsset(request: ImportAssetRequest): Promise<ImportedAsset> {
    if (request.signal?.aborted) {
        throw new Error('cancelled: the import was aborted before it started');
    }
    const format = request.format.toLowerCase();
    if (format !== 'obj' && format !== 'glb') {
        throw new Error(`invalid_input: import format \`${request.format}\` is not \`obj\` or \`glb\``);
    }
    const bytes = request.source instanceof Uint8Array ? request.source : new Uint8Array(request.source);
    const resources = Object.entries(request.resources ?? {}).map(([path, data]) => ({
        path,
        bytes: data instanceof Uint8Array ? data : new Uint8Array(data as ArrayBuffer),
    }));
    const answer = native.docImportAsset(format, bytes, resources);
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
    };
}
