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
import type { ChangeSet, CheckReport, CheckRequest, Command, CommandResults, EditOptions, EvaluateRequest, Evaluation, RenderImage, RenderOptions } from './document.js';
import { attachModel, detachModel, modelInspect, modelInstances, modelPlace, reconfigureModel, replaceModel, resetModelRegistry } from './model.js';
import type { ModelAttachOptions, ModelDef, ModelInstanceRef, ModelParams, ModelPlaceOptions, ModelReconfigureOptions, ModelReplaceOptions, ParamValues } from './model.js';
import { native } from './native.js';

/** The outcome of one accepted batch, or of one undo or redo step. */
export interface ProjectCommit<C extends readonly Command[] = readonly Command[]> {
    readonly document: ModelDocument;
    /** One result per command of the batch; undo and redo carry none. */
    readonly results: CommandResults<C>;
    /** Revision the step produced. */
    readonly revision: number;
    /** The full invalidation set relative to the previous revision. */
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
    private liveTransaction: { cursor: number; document: ModelDocument; history: ModelDocument[] } | null = null;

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

    /** Rebuilds a root model instance with new parameter values. */
    reconfigureModel<P extends ModelParams>(
        instance: ModelInstanceRef | string,
        definition: ModelDef<P>,
        params?: Partial<ParamValues<P>>,
    ): ModelInstanceRef;
    reconfigureModel(instance: ModelInstanceRef | string, options: ModelReconfigureOptions): ModelInstanceRef;
    reconfigureModel(
        instance: ModelInstanceRef | string,
        definitionOrOptions: ModelDef<ModelParams> | ModelReconfigureOptions,
        params?: Partial<ParamValues<ModelParams>>,
    ): ModelInstanceRef {
        return reconfigureModel(this, instance, definitionOrOptions as ModelDef<ModelParams>, params);
    }

    /** Attaches one placed instance to a named host port in one undoable step. */
    attachModel(instance: ModelInstanceRef | string, host: ModelInstanceRef | string, port: string, options: ModelAttachOptions = {}): ModelInstanceRef {
        return attachModel(this, instance, host, port, options);
    }

    /** Detaches an attached instance, hiding its part while keeping definitions. */
    detachModel(instance: ModelInstanceRef | string): ModelInstanceRef {
        return detachModel(this, instance);
    }

    /** Swaps a root model instance to another registered definition in one undoable step. */
    replaceModel<P extends ModelParams>(
        instance: ModelInstanceRef | string,
        definition: ModelDef<P> | string,
        options?: ModelReplaceOptions<P>,
    ): ModelInstanceRef {
        return replaceModel(this, instance, definition, options);
    }

    /** Namespace-shaped view of the module authoring actions. */
    get model(): {
        place<P extends ModelParams>(definition: ModelDef<P>, options?: ModelPlaceOptions<P>): ModelInstanceRef;
        reconfigure<P extends ModelParams>(
            instance: ModelInstanceRef | string,
            definition: ModelDef<P>,
            params?: Partial<ParamValues<P>>,
        ): ModelInstanceRef;
        reconfigure(instance: ModelInstanceRef | string, options: ModelReconfigureOptions): ModelInstanceRef;
        replace<P extends ModelParams>(
            instance: ModelInstanceRef | string,
            definition: ModelDef<P> | string,
            options?: ModelReplaceOptions<P>,
        ): ModelInstanceRef;
        inspect(path: string): ModelInstanceRef | undefined;
        list(): readonly ModelInstanceRef[];
    } {
        const actions = {
            place: <P extends ModelParams>(definition: ModelDef<P>, options: ModelPlaceOptions<P> = {}) => modelPlace(this, definition, options),
            reconfigure: (instance: ModelInstanceRef | string, definitionOrOptions: ModelDef<ModelParams> | ModelReconfigureOptions, params?: Partial<ParamValues<ModelParams>>) =>
                reconfigureModel(this, instance, definitionOrOptions as ModelDef<ModelParams>, params),
            replace: <P extends ModelParams>(instance: ModelInstanceRef | string, definition: ModelDef<P> | string, options?: ModelReplaceOptions<P>) =>
                replaceModel(this, instance, definition, options),
            inspect: (path: string) => modelInspect(this, path),
            list: () => modelInstances(this),
        };
        return actions as unknown as {
            place<P extends ModelParams>(definition: ModelDef<P>, options?: ModelPlaceOptions<P>): ModelInstanceRef;
            reconfigure<P extends ModelParams>(
                instance: ModelInstanceRef | string,
                definition: ModelDef<P>,
                params?: Partial<ParamValues<P>>,
            ): ModelInstanceRef;
            reconfigure(instance: ModelInstanceRef | string, options: ModelReconfigureOptions): ModelInstanceRef;
            replace<P extends ModelParams>(
                instance: ModelInstanceRef | string,
                definition: ModelDef<P> | string,
                options?: ModelReplaceOptions<P>,
            ): ModelInstanceRef;
            inspect(path: string): ModelInstanceRef | undefined;
            list(): readonly ModelInstanceRef[];
        };
    }

    /**
     * Applies a batch as one transaction.
     *
     * The base defaults to the current revision, so an edit always states what
     * it was written against. A refused batch leaves the project, its revision
     * and its history untouched, and an accepted batch clears the redo branch.
     */
    edit<const C extends readonly Command[]>(commands: C, options: EditOptions = {}): ProjectCommit<C> {
        this.ensureOpen();
        if (options.signal?.aborted) {
            throw new Error('cancelled: the edit was aborted before it started');
        }
        const base = options.base ?? this.document.revision;
        this.ensureBase(base);
        const commit = this.document.edit(commands, { base });
        this.document = commit.document;
        this.history.length = this.cursor + 1;
        this.history.push(commit.document);
        this.cursor = this.history.length - 1;
        return { document: commit.document, results: commit.results, revision: commit.document.revision, changed: commit.changed };
    }

    /**
     * Runs a group of edits as one undoable step.
     *
     * Every accepted batch inside the callback collapses into a single history
     * entry at the final document, so one undo restores the state before the
     * group. A throw restores the document, revision and history untouched.
     */
    transaction<T>(run: () => T): T {
        this.ensureOpen();
        const startCursor = this.cursor;
        const startDocument = this.document;
        const startHistory = [...this.history];
        try {
            const result = run();
            if (this.document === startDocument) return result;
            const finalDocument = this.document;
            this.history.length = startCursor + 1;
            this.history.push(finalDocument);
            this.cursor = this.history.length - 1;
            return result;
        }
        catch (error) {
            this.history.length = 0;
            this.history.push(...startHistory);
            this.cursor = startCursor;
            this.document = startDocument;
            resetModelRegistry(this);
            throw error;
        }
    }

    /**
     * Opens a live transaction that stays across several calls and collapses
     * into one undo entry when {@link commitTransaction} runs.
     */
    beginTransaction(): void {
        this.ensureOpen();
        if (this.liveTransaction) throw new Error('invalid_input: a live transaction is already open');
        this.liveTransaction = { cursor: this.cursor, document: this.document, history: [...this.history] };
    }

    /** Collapses every edit since {@link beginTransaction} into one undo step. */
    commitTransaction(): void {
        this.ensureOpen();
        const start = this.liveTransaction;
        if (!start) throw new Error('invalid_input: there is no open live transaction');
        this.liveTransaction = null;
        if (this.document === start.document) return;
        const finalDocument = this.document;
        this.history.length = start.cursor + 1;
        this.history.push(finalDocument);
        this.cursor = this.history.length - 1;
    }

    /** Restores the state before {@link beginTransaction} and drops its edits. */
    rollbackTransaction(): void {
        this.ensureOpen();
        const start = this.liveTransaction;
        if (!start) return;
        this.liveTransaction = null;
        this.history.length = 0;
        this.history.push(...start.history);
        this.cursor = start.cursor;
        this.document = start.document;
        resetModelRegistry(this);
    }

    /**
     * Steps back one accepted batch and claims a newer revision.
     *
     * The answer carries the change set between the state being left and the
     * restored one, computed the same way as a forward edit, so a host can
     * refresh only what the undo moved.
     */
    undo(base?: number): ProjectCommit {
        this.ensureOpen();
        this.ensureBase(base);
        if (this.cursor === 0) {
            throw new Error('invalid_input: there is no batch to undo');
        }
        this.cursor -= 1;
        return this.restore(this.cursor);
    }

    /** Steps forward one undone batch and claims a newer revision. */
    redo(base?: number): ProjectCommit {
        this.ensureOpen();
        this.ensureBase(base);
        if (this.cursor + 1 >= this.history.length) {
            throw new Error('invalid_input: there is no undone batch to redo');
        }
        this.cursor += 1;
        return this.restore(this.cursor);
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
        this.liveTransaction = null;
        this.history.length = 0;
    }

    private restore(index: number): ProjectCommit {
        const target = this.history[index];
        const revision = this.document.revision + 1;
        const text = native.docStamp(target.text, { revision });
        const previous = this.document;
        const restored = ModelDocument.open(text);
        this.document = restored;
        resetModelRegistry(this);
        return { document: restored, results: [], revision: restored.revision, changed: restored.changesSince(previous) };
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
