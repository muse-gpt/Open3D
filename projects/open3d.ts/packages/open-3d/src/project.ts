/**
 * One editing session over a modelling document.
 *
 * A project owns the revision counter. Every accepted batch and every undo or
 * redo produces a new revision, and a caller that hands back a base the project
 * has moved past is refused as `stale_revision`. Undo swaps the body back but
 * claims a newer revision, so an old base stays refused instead of silently
 * matching restored content.
 *
 * History is session state and is never saved: `save()` writes the document
 * only, so a re-opened project starts with an empty undo branch.
 */
import { ModelDocument } from './document.js';
import type { CheckReport, CheckRequest, Command, CommandResult, EditOptions, EvaluateRequest, Evaluation, RenderImage, RenderOptions } from './document.js';
import { modelInspect, modelInstances, modelPlace } from './model.js';
import type { ModelDef, ModelInstanceRef, ModelParams, ModelPlaceOptions } from './model.js';
import { native } from './native.js';

/** What one accepted batch changed, by stable id. */
export interface ChangeSet {
    /** Definitions that appeared, or whose preview moved. */
    readonly definitions: readonly number[];
    /** Placements that appeared. */
    readonly objects: readonly number[];
}

/** The outcome of one accepted batch. */
export interface ProjectCommit {
    readonly document: ModelDocument;
    readonly results: readonly CommandResult[];
    /** Revision the batch produced. */
    readonly revision: number;
    readonly changed: ChangeSet;
}

/** One project state pinned at one revision. */
export interface Snapshot {
    readonly revision: number;
    /** Canonical document text at that revision. */
    readonly text: string;
    /** A document instance for this pinned state. */
    read(): ModelDocument;
    /** Releases the snapshot; later reads are refused. */
    dispose(): void;
}

export class Project {
    private readonly history: ModelDocument[];
    private cursor: number;
    private document: ModelDocument;
    private closed = false;

    private constructor(document: ModelDocument) {
        this.document = document;
        this.history = [document];
        this.cursor = 0;
    }

    /** A new project: one neutral material, no geometry, no history. */
    static create(): Project {
        return new Project(ModelDocument.create());
    }

    /** Re-opens a saved document; the undo branch starts empty. */
    static open(text: string): Project {
        return new Project(ModelDocument.open(text));
    }

    /** Current revision, which every call may name as its base. */
    get revision(): number {
        this.ensureOpen();
        return this.document.revision;
    }

    get canUndo(): boolean {
        this.ensureOpen();
        return this.cursor > 0;
    }

    get canRedo(): boolean {
        this.ensureOpen();
        return this.cursor + 1 < this.history.length;
    }

    /** The document at the current revision. */
    current(): ModelDocument {
        this.ensureOpen();
        return this.document;
    }

    /** Renders the current revision; the project stays editable afterwards. */
    render(options: RenderOptions): RenderImage {
        return this.current().render(options);
    }

    /** Evaluates the current revision at one instant; the project stays editable. */
    evaluate(options: EvaluateRequest = {}): Evaluation {
        return this.current().evaluate(options);
    }

    /** Runs the health check on the current revision; the project stays editable. */
    check(options: CheckRequest = {}): CheckReport {
        return this.current().check(options);
    }

    /** Places a reusable model module into the current revision. */
    placeModel<P extends ModelParams>(definition: ModelDef<P>, options: ModelPlaceOptions<P> = {}): ModelInstanceRef {
        return modelPlace(this, definition, options);
    }

    /** Looks up a placed module instance by its stable key path. */
    inspectModel(path: string): ModelInstanceRef | undefined {
        return modelInspect(this, path);
    }

    /** Lists every module instance placed in this project, in placement order. */
    models(): readonly ModelInstanceRef[] {
        return modelInstances(this);
    }

    /** Namespace-shaped view of the module authoring actions. */
    get model(): {
        place<P extends ModelParams>(definition: ModelDef<P>, options?: ModelPlaceOptions<P>): ModelInstanceRef;
        inspect(path: string): ModelInstanceRef | undefined;
        list(): readonly ModelInstanceRef[];
    } {
        return {
            place: <P extends ModelParams>(definition: ModelDef<P>, options: ModelPlaceOptions<P> = {}) => modelPlace(this, definition, options),
            inspect: (path: string) => modelInspect(this, path),
            list: () => modelInstances(this),
        };
    }

    /**
     * Applies a batch as one transaction.
     *
     * The base defaults to the current revision, so an edit always states what
     * it was written against. A refused batch leaves the project, its revision
     * and its history untouched, and an accepted batch clears the redo branch.
     */
    edit(commands: readonly Command[], options: EditOptions = {}): ProjectCommit {
        this.ensureOpen();
        const base = options.base ?? this.document.revision;
        this.ensureBase(base);
        const before = this.document.summary();
        const { document, results } = this.document.edit(commands, { base });
        this.document = document;
        this.history.length = this.cursor + 1;
        this.history.push(document);
        this.cursor = this.history.length - 1;
        return { document, results, revision: document.revision, changed: diff(before, document.summary()) };
    }

    /** Steps back one accepted batch and claims a newer revision. */
    undo(base?: number): number {
        this.ensureOpen();
        this.ensureBase(base);
        if (this.cursor === 0) {
            throw new Error('invalid_input: there is no batch to undo');
        }
        this.cursor -= 1;
        this.restore(this.cursor);
        return this.document.revision;
    }

    /** Steps forward one undone batch and claims a newer revision. */
    redo(base?: number): number {
        this.ensureOpen();
        this.ensureBase(base);
        if (this.cursor + 1 >= this.history.length) {
            throw new Error('invalid_input: there is no undone batch to redo');
        }
        this.cursor += 1;
        this.restore(this.cursor);
        return this.document.revision;
    }

    /** Pins the current revision; the project may keep editing afterwards. */
    snapshot(): Snapshot {
        this.ensureOpen();
        const text = this.document.text;
        const revision = this.document.revision;
        let disposed = false;
        return {
            revision,
            text,
            read: () => {
                if (disposed) {
                    throw new Error('closed: the snapshot was disposed');
                }
                return ModelDocument.open(text);
            },
            dispose: () => {
                disposed = true;
            },
        };
    }

    /** UTF-8 bytes of the document at the current revision; history is not saved. */
    save(): Uint8Array {
        this.ensureOpen();
        return new TextEncoder().encode(this.document.text);
    }

    /** Refuses every later call; undo history is dropped. */
    close(): void {
        this.closed = true;
        this.history.length = 0;
    }

    private restore(index: number): void {
        const target = this.history[index];
        const revision = this.document.revision + 1;
        const text = native.docStamp(target.text, JSON.stringify({ revision }));
        this.document = ModelDocument.open(text);
    }

    private ensureBase(base: number | undefined): void {
        if (base !== undefined && base !== this.document.revision) {
            throw new Error(`stale_revision: the project is at revision ${this.document.revision}, the call was based on ${base}`);
        }
    }

    private ensureOpen(): void {
        if (this.closed) {
            throw new Error('closed: the project was closed');
        }
    }
}

/** What one batch changed, read from the two summaries. */
function diff(before: ReturnType<ModelDocument['summary']>, after: ReturnType<ModelDocument['summary']>): ChangeSet {
    const previews = new Map(before.previews.map((preview) => [preview.definition, JSON.stringify(preview)]));
    const definitions = after.previews
        .filter((preview) => previews.get(preview.definition) !== JSON.stringify(preview))
        .map((preview) => preview.definition);
    const objects = new Set(before.objects.map((object) => object.id));
    return { definitions, objects: after.objects.filter((object) => !objects.has(object.id)).map((object) => object.id) };
}
