/**
 * One editing session over a modelling document.
 *
 * The authoritative document, history, live transactions, credentials and
 * snapshots live in the resident Rust `ProjectSession` reached through N-API.
 * This class is the TypeScript author facade: it forwards edits and produces
 * read-only `ModelDocument` views from the session's canonical text, so a
 * closed session, a rolled-back candidate or a stale credential is refused by
 * the same owner that holds the document.
 */
import { ModelDocument, RenderImage } from './document.js';
import { readProjectDeform } from './deform_library.js';
import type { ProjectDeformState } from './deform_library.js';
import { evaluateHairstyleDocument, readProjectHairstyle } from './hairstyle.js';
import type { ProjectHairstyleState } from './hairstyle.js';
import type { HairEngineResult, HairScalpMesh } from './hair_engine.js';
import type { ChangeSet, CheckReport, CheckRequest, Command, CommandResults, EditOptions, EvaluateRequest, Evaluation, RenderOptions } from './document.js';
import { attachModel, detachModel, modelInspect, modelInstances, modelPlace, reconfigureModel, replaceModel, resetModelRegistry } from './model.js';
import type { ModelAttachOptions, ModelDef, ModelInstanceRef, ModelParams, ModelPlaceOptions, ModelReconfigureOptions, ModelReplaceOptions, ParamValues } from './model.js';
import { native } from './native.js';
import type { NativeSessionAnswer, NativeSessionCounters, NativeSessionCredential, NativeSessionSnapshot } from './native.js';

/** Nine actual work counters for the resident layered evaluation caches. */
export type SessionCounters = NativeSessionCounters;

/** Immutable observation ticket fixed to a session revision and channel set. */
export interface ProjectObservationTicket {
    readonly revision: number;
    readonly ticketRevision: number;
    readonly channels: readonly string[];
    readonly ticket: string;
}

/**
 * Identity of one project state.
 *
 * A plan, preview or draft remembers the credential it was made under. It
 * names the project instance, the session generation, the monotonic state
 * serial, the document revision and the live candidate (if any). The serial
 * only ever increases, so a revision number that reappears after a rollback
 * can never make an expired plan valid again.
 */
export interface ProjectCredential {
    /** Identity of the project instance that issued this credential. */
    readonly project: string;
    /** Session generation; closing the project moves it. */
    readonly generation: number;
    /** Monotonic state serial; never decreases and never repeats. */
    readonly serial: number;
    /** Document revision this state carries. */
    readonly revision: number;
    /** Live transaction candidate that produced the state, or null for a committed state. */
    readonly candidate: string | null;
}

/** Whether two credentials name exactly the same project state. */
export function sameCredential(left: ProjectCredential, right: ProjectCredential): boolean {
    return (
        left.project === right.project &&
        left.generation === right.generation &&
        left.serial === right.serial &&
        left.revision === right.revision &&
        left.candidate === right.candidate
    );
}

/** The outcome of one accepted batch, or of one undo or redo step. */
export interface ProjectCommit<C extends readonly Command[] = readonly Command[]> {
    readonly document: ModelDocument;
    /** One result per command of the batch; undo and redo carry none. */
    readonly results: CommandResults<C>;
    /** Revision the step produced. */
    readonly revision: number;
    /** The full invalidation set relative to the previous revision. */
    readonly changed: ChangeSet;
    /** Opaque identity of the state this step produced. */
    readonly credential: ProjectCredential;
}

/** One project state pinned at one revision. */
export interface Snapshot {
    readonly revision: number;
    /** Canonical document text at that revision. */
    readonly text: string;
    /** A document instance for this pinned state; refused after dispose, close or a rolled-back candidate. */
    read(): ModelDocument;
    /** Releases the snapshot; later reads are refused. */
    dispose(): void;
}

function viewCredential(credential: NativeSessionCredential): ProjectCredential {
    return Object.freeze({
        project: credential.project,
        generation: credential.generation,
        serial: credential.serial,
        revision: credential.revision,
        candidate: credential.candidate,
    });
}

function nativeCredential(credential: ProjectCredential): NativeSessionCredential {
    return {
        project: credential.project,
        generation: credential.generation,
        serial: credential.serial,
        revision: credential.revision,
        candidate: credential.candidate,
    };
}

export class Project {
    /** Identity of this project instance; reopening a saved project yields a new identity. */
    readonly identity: string;
    private readonly handle: InstanceType<typeof native.ProjectSession>;

    private constructor(documentText: string | null) {
        this.handle = new native.ProjectSession(documentText ?? undefined);
        this.identity = this.handle.credential().project;
    }

    /** A new project: one neutral material, no geometry, no history. */
    static create(): Project {
        return new Project(null);
    }

    /** Re-opens a saved document; the undo branch starts empty. */
    static open(text: string): Project {
        return new Project(text);
    }

    /** Current revision of the state the author sees; a bare base may name it unless a rollback made it ambiguous. */
    get revision(): number {
        return this.handle.revision();
    }

    /** Opaque identity of the state the author sees (the live candidate while one is open). */
    get credential(): ProjectCredential {
        return viewCredential(this.handle.credential());
    }

    get canUndo(): boolean {
        return this.handle.canUndo();
    }

    get canRedo(): boolean {
        return this.handle.canRedo();
    }

    /** Fixes the current revision and channel set into an immutable observation ticket. */
    issueObservation(options?: { channels?: string[]; backend?: 'cpu' | 'gpu' }): ProjectObservationTicket {
        const ticket = this.handle.issueObservation(options);
        return { revision: ticket.revision, ticketRevision: ticket.ticketRevision, channels: ticket.channels, ticket: ticket.ticket };
    }

    /** Refuses a stale, closed or malformed observation ticket. */
    checkObservation(ticket: ProjectObservationTicket): void {
        this.handle.checkObservation(ticket.ticket);
    }

    /** The committed document: formal saves, exports and observations read this, never a draft. */
    committed(): ModelDocument {
        return ModelDocument.open(this.handle.committedText());
    }

    /** The document at the current view (the live candidate while a transaction is open). */
    current(): ModelDocument {
        return ModelDocument.open(this.handle.currentText());
    }

    /** Actual work counters of the resident layered caches. */
    get counters(): SessionCounters {
        return this.handle.counters();
    }

    /**
     * Renders the current revision; CPU observations use the resident layered
     * cache (prepared subject + visibility frame) and GPU observations stay on
     * the hardware batch entry point. The project stays editable afterwards.
     */
    render(options: RenderOptions): RenderImage {
        return RenderImage.from(this.handle.render(options) as Parameters<typeof RenderImage.from>[0]);
    }

    /** Picks one pixel from the resident visibility frame. */
    pick(request: unknown): unknown {
        return this.handle.pick(request);
    }

    /** Evaluates the current revision at one instant; the project stays editable. */
    evaluate(options: EvaluateRequest = {}): Evaluation {
        return this.current().evaluate(options);
    }

    /** Reads the saved deformation library, identity readings and current evaluation. */
    deform(): ProjectDeformState | undefined {
        return readProjectDeform(this.handle.currentText());
    }

    /** Reads the saved hairstyle asset document and its mounted flag. */
    hairstyle(): ProjectHairstyleState | undefined {
        return readProjectHairstyle(this.handle.currentText());
    }

    /** Evaluates the mounted hairstyle against the current scalp; unmounted projects return undefined. */
    evaluateHairstyle(scalp: HairScalpMesh): HairEngineResult | undefined {
        return evaluateHairstyleDocument(this.handle.currentText(), scalp);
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
     * Applies a batch as one transaction owned by the resident Rust session.
     *
     * The base defaults to the current revision, so an edit always states what
     * it was written against. A refused batch leaves the project, its revision
     * and its history untouched, and an accepted batch clears the redo branch.
     */
    edit<const C extends readonly Command[]>(commands: C, options: EditOptions = {}): ProjectCommit<C> {
        if (options.signal?.aborted) {
            throw new Error('cancelled: the edit was aborted before it started');
        }
        let answer: NativeSessionAnswer;
        if (options.base === undefined) {
            answer = this.handle.apply(commands);
        } else if (typeof options.base === 'number') {
            answer = this.handle.apply(commands, options.base);
        } else if (options.base !== null && typeof options.base === 'object') {
            answer = this.handle.applyCredential(commands, nativeCredential(options.base));
        } else {
            throw new Error('invalid_input: `base` must be a revision number or a project credential');
        }
        return this.commitFrom<C>(answer);
    }

    /**
     * Runs a group of edits as one undoable step.
     *
     * Every accepted batch inside the callback collapses into a single history
     * entry at the final document, so one undo restores the state before the
     * group. A throw rolls the candidate back and advances the serial so a base
     * or preview from the discarded attempt stays refused.
     */
    transaction<T>(run: () => T): T {
        if (this.handle.hasCandidate()) {
            const checkpoint = this.handle.snapshotCandidate();
            try {
                return run();
            } catch (error) {
                this.handle.restoreCandidate(checkpoint.id);
                resetModelRegistry(this);
                throw error;
            } finally {
                this.handle.disposeSnapshot(checkpoint.id);
            }
        }
        this.handle.beginTransaction();
        try {
            const result = run();
            this.handle.commitTransaction();
            return result;
        } catch (error) {
            this.handle.rollbackTransaction();
            resetModelRegistry(this);
            throw error;
        }
    }

    /**
     * Opens an isolated candidate that stays across several calls.
     *
     * Committed state, save bytes, snapshots and formal exports never see the
     * draft: only {@link current} and {@link revision} view it, and
     * {@link commitTransaction} publishes it as one undo step. Rolling back
     * discards the candidate and invalidates every handle bound to it.
     */
    beginTransaction(): void {
        this.handle.beginTransaction();
    }

    /** Publishes the live candidate as one undo step; committed state never changed before this. */
    commitTransaction(): void {
        this.handle.commitTransaction();
    }

    /** Discards the live candidate; committed state was never touched and the candidate handles die. */
    rollbackTransaction(): void {
        this.handle.rollbackTransaction();
        resetModelRegistry(this);
    }

    /**
     * Steps back one accepted batch and claims a newer revision.
     *
     * The answer carries the change set between the state being left and the
     * restored one, computed the same way as a forward edit, so a host can
     * refresh only what the undo moved.
     */
    undo(base?: number | ProjectCredential): ProjectCommit {
        const answer = base === undefined
            ? this.handle.undo()
            : typeof base === 'number'
                ? this.handle.undo(base)
                : base !== null && typeof base === 'object'
                    ? this.handle.undoCredential(nativeCredential(base))
                    : (() => { throw new Error('invalid_input: `base` must be a revision number or a project credential'); })();
        resetModelRegistry(this);
        return this.commitFrom(answer);
    }

    /** Steps forward one undone batch and claims a newer revision. */
    redo(base?: number | ProjectCredential): ProjectCommit {
        const answer = base === undefined
            ? this.handle.redo()
            : typeof base === 'number'
                ? this.handle.redo(base)
                : base !== null && typeof base === 'object'
                    ? this.handle.redoCredential(nativeCredential(base))
                    : (() => { throw new Error('invalid_input: `base` must be a revision number or a project credential'); })();
        resetModelRegistry(this);
        return this.commitFrom(answer);
    }

    /**
     * Pins the committed revision.
     *
     * The snapshot belongs to the resident session: closing the project refuses
     * later reads, and a live transaction never leaks its draft into it.
     */
    snapshot(): Snapshot {
        return this.pin(this.handle.snapshot());
    }

    /** Pins the open live transaction candidate; rolling it back refuses later reads. */
    snapshotCandidate(): Snapshot {
        return this.pin(this.handle.snapshotCandidate());
    }

    /** UTF-8 bytes of the committed document; history and live drafts are never saved. */
    save(): Uint8Array {
        return new TextEncoder().encode(this.handle.save());
    }

    /** Refuses every later call; undo history, live candidates and outstanding reads are dropped. */
    close(): void {
        this.handle.close();
    }

    private commitFrom<C extends readonly Command[] = readonly Command[]>(answer: NativeSessionAnswer): ProjectCommit<C> {
        return {
            document: ModelDocument.open(answer.document),
            results: answer.results as unknown as CommandResults<C>,
            revision: answer.revision,
            changed: answer.changed as ChangeSet,
            credential: viewCredential(answer.credential),
        };
    }

    private pin(dto: NativeSessionSnapshot): Snapshot {
        let disposed = false;
        return {
            revision: dto.revision,
            text: dto.text,
            read: () => {
                if (disposed) throw new Error('closed: the snapshot was disposed');
                return ModelDocument.open(this.handle.snapshotText(dto.id));
            },
            dispose: () => {
                if (disposed) return;
                disposed = true;
                this.handle.disposeSnapshot(dto.id);
            },
        };
    }
}