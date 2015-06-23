/**
 * The modelling document authoring surface.
 *
 * A document is immutable here: `edit` returns a new one together with one
 * result per command, so a host never holds a half-applied model. Lengths are
 * millimetres, rotations are `[x, y, z, w]` unit quaternions, scale must be
 * positive, and a local transform composes as
 * `translation · pivot · rotation · scale · -pivot`.
 */
import { native } from './native.js';

/** A three-component vector; millimetres wherever it names a position. */
export type Vec3 = readonly [number, number, number];

/** A unit quaternion in `xyzw` order. */
export type Quaternion = readonly [number, number, number, number];

/** A local transform; every member defaults to its identity value. */
export interface Trs {
    readonly translation?: Vec3;
    readonly rotation?: Quaternion;
    readonly scale?: Vec3;
    readonly pivot?: Vec3;
}

/** An axis-aligned box in the coordinate space it was asked in. */
export interface Bounds {
    readonly min: Vec3;
    readonly max: Vec3;
}

/** Counts and bounds of one definition, without pixels. */
export interface MeshPreview {
    readonly definition: number;
    readonly name: string;
    readonly vertices: number;
    readonly faces: number;
    readonly bounds: Bounds;
}

/** One command of a batch. Anything else is refused by the core. */
export type Command =
    | { readonly kind: 'add-boxy'; readonly name: string; readonly size: Vec3 }
    | { readonly kind: 'place'; readonly name: string; readonly definition: number; readonly transform?: Trs }
    | { readonly kind: 'transform-object'; readonly object: number; readonly transform: Trs }
    | { readonly kind: 'show-object'; readonly object: number; readonly visible: boolean }
    | { readonly kind: 'extrude'; readonly definition: number; readonly point: Vec3; readonly distance: number; readonly tolerance?: number }
    | { readonly kind: 'inset'; readonly definition: number; readonly point: Vec3; readonly amount: number; readonly tolerance?: number }
    | { readonly kind: 'mirror'; readonly definition: number; readonly axis: 'x' | 'y' | 'z'; readonly tolerance?: number }
    | { readonly kind: 'weld'; readonly definition: number; readonly tolerance: number }
    | { readonly kind: 'add-material'; readonly name: string; readonly color: string }
    | {
          readonly kind: 'assign-material';
          readonly definition: number;
          readonly point: Vec3;
          readonly slot: number;
          readonly tolerance?: number;
      };

/** A definition was created or edited. */
export interface DefinitionResult {
    readonly definition: number;
    readonly preview: MeshPreview;
    /** The face a point-addressed verb acted on, when there was one. */
    readonly face?: number;
}

/** A placement was created, moved or hidden. */
export interface ObjectResult {
    readonly object: number;
    readonly worldBounds?: Bounds;
    readonly visible?: boolean;
}

/** A material slot was created or assigned to a face. */
export interface MaterialResult {
    readonly slot: number;
    readonly name: string;
    readonly color: string;
    readonly definition?: number;
    readonly face?: number;
}

export type CommandResult = DefinitionResult | ObjectResult | MaterialResult;

export interface DocumentCounts {
    readonly definitions: number;
    readonly objects: number;
    readonly visibleObjects: number;
    readonly vertices: number;
    readonly faces: number;
    readonly materials: number;
}

export interface DocumentObjectSummary {
    readonly id: number;
    readonly name: string;
    readonly definition: number;
    readonly visible: boolean;
    readonly worldBounds: Bounds;
}

export interface DocumentSummary {
    readonly schema: string;
    readonly counts: DocumentCounts;
    readonly previews: readonly MeshPreview[];
    readonly materials: readonly { readonly name: string; readonly color: string }[];
    readonly objects: readonly DocumentObjectSummary[];
    readonly worldBounds: Bounds;
}

export interface DiagnoseRequest {
    /** Restrict the measurement to one definition. */
    readonly definition?: number;
    /** Distance below which two vertices count as the same point, in millimetres. */
    readonly tolerance?: number;
}

export interface MeshDiagnosis {
    readonly definition: number;
    readonly name: string;
    readonly closed: boolean;
    readonly boundaryEdges: readonly { readonly a: number; readonly b: number }[];
    readonly nonManifoldEdges: readonly { readonly a: number; readonly b: number }[];
    readonly degenerateFaces: readonly number[];
    readonly duplicateVertices: readonly (readonly number[])[];
    readonly danglingFaces: readonly number[];
    readonly surfaceArea: number;
    readonly signedVolume: number;
    readonly bounds: Bounds;
}

export interface DiagnoseReport {
    readonly tolerance: number;
    readonly closed: boolean;
    readonly meshes: readonly MeshDiagnosis[];
}

export interface ExportRequest {
    /** Export this definition in local space; omit to merge every visible placement. */
    readonly definition?: number;
    /** Optional `o` name line. */
    readonly name?: string;
    /** Coordinate digits; six keeps a millimetre mesh exact enough to re-read. */
    readonly precision?: number;
}

/** The outcome of one atomic batch. */
export interface Commit {
    readonly document: ModelDocument;
    readonly results: readonly CommandResult[];
}

/**
 * One modelling document: shared definitions, placements and material slots.
 *
 * The class holds the canonical JSON text only, so two instances are equal
 * exactly when their models are, and a caller can save the text anywhere.
 */
export class ModelDocument {
    /** Canonical JSON text of the document. */
    readonly text: string;

    private constructor(text: string) {
        this.text = text;
    }

    /** A fresh document: one neutral material, no geometry. */
    static create(): ModelDocument {
        return new ModelDocument(native.docNew());
    }

    /** Opens document text and refuses anything this build cannot read. */
    static open(text: string): ModelDocument {
        native.docSummary(text);
        return new ModelDocument(text);
    }

    /**
     * Applies a batch atomically.
     *
     * A failing command throws and leaves this document untouched, so a host
     * can keep the previous revision. Ids of anything created are in the
     * results, in command order.
     */
    edit(commands: readonly Command[]): Commit {
        const envelope = JSON.parse(native.docApply(this.text, JSON.stringify(commands))) as {
            document: unknown;
            results: CommandResult[];
        };
        return { document: new ModelDocument(JSON.stringify(envelope.document)), results: envelope.results };
    }

    /** Ids, names, counts, previews and world bounds. */
    summary(): DocumentSummary {
        return JSON.parse(native.docSummary(this.text)) as DocumentSummary;
    }

    /** Measures the topology of one definition or of all of them. */
    diagnose(request: DiagnoseRequest = {}): DiagnoseReport {
        return JSON.parse(native.docDiagnose(this.text, JSON.stringify(request))) as DiagnoseReport;
    }

    /** Static OBJ text of one definition, or of every visible placement merged. */
    exportObj(request: ExportRequest = {}): string {
        return native.docExportObj(this.text, JSON.stringify(request));
    }
}

/** A fresh document; the same value as {@link ModelDocument.create}. */
export function createDocument(): ModelDocument {
    return ModelDocument.create();
}
