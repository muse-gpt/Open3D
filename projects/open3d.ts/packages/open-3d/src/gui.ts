/**
 * Workbench host adapter: owns the single active Project session behind the
 * optional desktop window and answers its JSON IPC requests.
 *
 * Importing this module never opens a window; only an explicit call to
 * {@link openWorkbench} does, so SDK users and the examples stay headless.
 * The native layer only moves messages; project state, undo history, save and
 * export all run through the public `Project` and `ModelDocument` APIs here.
 */
import { existsSync, readFileSync, readdirSync, renameSync, unlinkSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { ModelDocument } from './document.js';
import { AnimeEyePresetBright, AnimeEyePresetCalm, applyFaceLocalPreset, applyFaceParams } from './face.js';
import type { FaceControlValues, FaceLocalPreset } from './face.js';
import { applyFacePerformance } from './performance.js';
import type { ExpressionResolveRequest } from './native.js';
import { fitGarment, refitGarment } from './garment.js';
import type { GarmentFitRequest, GarmentRefitRequest } from './garment.js';
import { applyOutfit, evaluateOutfit, planProjectOutfit } from './wardrobe.js';
import type {
    WardrobeApplyRequest,
    WardrobeEvaluateRequest,
    WardrobeOutfit,
    WardrobeProjectPlan,
    WardrobeProjectRequest,
} from './wardrobe.js';
import { applyLocalChain, resolveLocalChains } from './local_chain.js';
import type { LocalChainOperation, LocalChainState } from './local_chain.js';
import type { CheckRequest, Command, EvaluateRequest, ModelRecord, RenderImage, RenderOptions, RenderPass, Trs as ModelPortOffset } from './document.js';
import { lookupModelDefinition, registeredModelDefinitions } from './model.js';
import type { ModelInstanceRef, ModelParamSpec } from './model.js';
import { native } from './native.js';
import { applyPreset, capturePreset, listPresets, lookupPreset, parsePreset, serializePreset } from './preset.js';
import type { ModelPreset } from './preset.js';
import { Project } from './project.js';

/**
 * The desktop host binding: window slot, static content, message queue and
 * event pump owned by WAE. It is a separate addon from the headless SDK export
 * and is loaded only when a workbench actually opens.
 */
interface DesktopBinding {
    openWindow(request: Record<string, unknown>): WorkbenchOpenResult;
    pumpWindowEvents(): string[];
    postWindowMessage(message: string): void;
    postWindowBinary(metadata: string, bytes: Uint8Array): void;
    closeWindow(): void;
    isWindowOpen(): boolean;
}

const desktopRequire = createRequire(import.meta.url);
const DESKTOP_FILE = 'open-3d-desktop.win32-x64.node';
let desktopBinding: DesktopBinding | null = null;

/** Loads the desktop host on demand; a headless SDK never reaches this path. */
function desktop(): DesktopBinding {
    if (desktopBinding !== null) return desktopBinding;
    const errors: string[] = [];
    const candidates: string[] = [];
    if (process.env.OPEN3D_DESKTOP) candidates.push(process.env.OPEN3D_DESKTOP);
    const mainCandidates = [process.env.OPEN3D_NATIVE, '@wae/open-3d-win32-x64'].filter((value): value is string => typeof value === 'string' && value !== '');
    for (const main of mainCandidates) {
        try {
            const sibling = join(dirname(desktopRequire.resolve(main)), DESKTOP_FILE);
            if (existsSync(sibling) && !candidates.includes(sibling)) candidates.push(sibling);
        }
        catch (error) {
            errors.push(`${main}: ${error instanceof Error ? error.message : String(error)}`);
        }
    }
    for (const candidate of candidates) {
        try {
            desktopBinding = desktopRequire(candidate) as DesktopBinding;
            return desktopBinding;
        }
        catch (error) {
            errors.push(`${candidate}: ${error instanceof Error ? error.message : String(error)}`);
        }
    }
    throw new Error(
        'Open3D desktop host is not available. Set OPEN3D_DESKTOP to the desktop addon, or install the platform package that ships it.\n' +
            `Tried:\n${errors.map((line) => `  - ${line}`).join('\n')}`,
    );
}

/** Which desktop entry the host starts: the read-only viewer or the editor. */
export type WorkbenchMode = 'editor' | 'viewer';

/** Camera and clip carried from the viewer when it hands a file to the editor. */
export interface WorkbenchInitialView {
    readonly camera?: unknown;
    readonly clip?: unknown;
    readonly frame?: number;
}

/** What the workbench opens on: a project, document, saved text or file path. */
export interface WorkbenchOpenOptions {
    readonly project?: Project | ModelDocument | string;
    /** File the session was opened from; `project.save` writes back here. */
    readonly projectPath?: string;
    readonly title?: string;
    /** Explicit staged static UI directory; defaults to env then the shipped mode directory. */
    readonly contentDir?: string;
    /** `viewer` refuses every write; defaults to `editor`. */
    readonly mode?: WorkbenchMode;
    /** A view carried over from the viewer, reported once in `session.open`. */
    readonly initial?: WorkbenchInitialView;
}

/** The native host's answer to one open request. */
export interface WorkbenchOpenResult {
    readonly opened: boolean;
    readonly reason?: string;
    readonly title?: string;
    readonly sessionId?: string;
}

export interface WorkbenchSessionOptions {
    readonly sessionId?: string;
    readonly projectPath?: string;
    /** `viewer` refuses every write; defaults to `editor`. */
    readonly mode?: WorkbenchMode;
    readonly initial?: WorkbenchInitialView;
}

const RENDER_KEYS = [
    'camera',
    'width',
    'height',
    'passes',
    'shade',
    'line',
    'lineWidth',
    'bones',
    'bone',
    'boneWidth',
    'weightJoint',
    'depthRange',
    'pose',
    'clip',
] as const;

/**
 * Locates the staged VMZ build for one desktop entry.
 *
 * Explicit argument wins over `OPEN3D_GUI` / `OPEN3D_VIEWER_GUI`, then the
 * `dist/gui` (editor) or `dist/gui-viewer` (viewer) shipped next to this module.
 * A missing build is reported with the path tried, never replaced by a
 * development server or an empty page.
 */
export function workbenchContentDir(explicit?: string, mode: WorkbenchMode = 'editor'): string {
    const require = (directory: string, source: string): string => {
        const resolved = resolve(directory);
        if (!existsSync(join(resolved, 'index.html'))) {
            throw new Error(`gui_missing: ${source} points at ${resolved}, which has no index.html. Build the UI with \`pnpm run build:ui\` or pass a valid \`contentDir\`.`);
        }
        return resolved;
    };
    if (explicit !== undefined) return require(explicit, 'the explicit contentDir');
    const configured = mode === 'viewer' ? process.env.OPEN3D_VIEWER_GUI : process.env.OPEN3D_GUI;
    if (configured) return require(configured, mode === 'viewer' ? 'OPEN3D_VIEWER_GUI' : 'OPEN3D_GUI');
    const here = dirname(fileURLToPath(import.meta.url));
    return require(resolve(here, mode === 'viewer' ? 'gui-viewer' : 'gui'), `the shipped ${mode} UI`);
}

/** Read-only request kinds that never close an open live edit. */
const LIVE_PASSTHROUGH = new Set([
    'view.render',
    'view.pick',
    'scene.list',
    'scene.check',
    'preset.thumbnail',
    'session.open',
    'session.info',
    'audio.state',
    'audio.mix',
    'audio.waveform',
    'clip.sample',
    'audio.playback.start',
    'audio.playback.control',
]);

/** Identity of an outfit preview and the exact change it would publish. */
interface OutfitChangeSummary {
    readonly wear: string[];
    readonly unwear: string[];
    readonly variants: { name: string; value: string }[];
    readonly clearVariants: string[];
    readonly lock: string[];
    readonly unlock: string[];
}

/** Compares the before and target outfit so the author sees the whole pending change. */
function summarizeOutfitChange(before: WardrobeOutfit, after: WardrobeOutfit): OutfitChangeSummary {
    const valueOf = (entries: readonly { name: string; value: string }[], name: string): string | undefined =>
        entries.find((entry) => entry.name === name)?.value;
    const variants: { name: string; value: string }[] = [];
    for (const entry of after.variants) {
        if (valueOf(before.variants, entry.name) !== entry.value) variants.push({ name: entry.name, value: entry.value });
    }
    const clearVariants = before.variants
        .filter((entry) => valueOf(after.variants, entry.name) === undefined)
        .map((entry) => entry.name);
    return {
        wear: after.worn.filter((id) => !before.worn.includes(id)),
        unwear: before.worn.filter((id) => !after.worn.includes(id)),
        variants,
        clearVariants,
        lock: after.locked.filter((id) => !before.locked.includes(id)),
        unlock: before.locked.filter((id) => !after.locked.includes(id)),
    };
}

/** Stored outfit state of one character, read back from its model record. */
interface ProjectOutfitState {
    readonly worn: string[];
    readonly variants: Record<string, string>;
    readonly locked: string[];
    readonly status: string | null;
}

/** Reads the reserved `$o3d/outfit.*` parameters, or null when none were written yet. */
function readProjectOutfit(record: ModelRecord | undefined): ProjectOutfitState | null {
    if (!record) return null;
    const prefix = '$o3d/outfit.';
    if (!record.params.some((entry) => entry.name.startsWith(prefix))) return null;
    const worn: string[] = [];
    const variants: Record<string, string> = {};
    const locked: string[] = [];
    let status: string | null = null;
    for (const entry of record.params) {
        if (!entry.name.startsWith(prefix)) continue;
        const tail = entry.name.slice(prefix.length);
        if (tail.startsWith('worn.') && typeof entry.number === 'number' && entry.number !== 0) worn.push(tail.slice(5));
        else if (tail.startsWith('locked.') && typeof entry.number === 'number' && entry.number !== 0) locked.push(tail.slice(7));
        else if (tail.startsWith('variant.') && typeof entry.color === 'string') variants[tail.slice(8)] = entry.color;
        else if (tail === 'status' && typeof entry.color === 'string') status = entry.color;
    }
    return { worn: worn.sort(), variants, locked: locked.sort(), status };
}

/** Splits an SDK error message like `invalid_input: ...` into code and text. */
function failure(error: unknown): { code: string; message: string } {
    const message = error instanceof Error ? error.message : String(error);
    const match = /^([a-z0-9_]+):\s*(.*)$/s.exec(message);
    return match ? { code: match[1]!, message: match[2] ?? message } : { code: 'error', message };
}

/** Turns model or preset validation errors into an `invalid_input` reply. */
function inputError(error: unknown): Error {
    const message = error instanceof Error ? error.message : String(error);
    return /^[a-z0-9_]+:\s/.test(message) ? (error instanceof Error ? error : new Error(message)) : new Error(`invalid_input: ${message}`);
}

/** Reads a JSON parameter record of finite numbers and strings. */
function readParams(value: unknown, optional: boolean): Record<string, number | string> | undefined {
    if (value === undefined || value === null) return optional ? undefined : {};
    if (typeof value !== 'object' || Array.isArray(value)) throw new Error('invalid_input: `params` must be an object');
    const params: Record<string, number | string> = {};
    for (const [key, item] of Object.entries(value as Record<string, unknown>)) {
        if (typeof item === 'number') {
            if (!Number.isFinite(item)) throw new Error(`invalid_input: parameter \`${key}\` must be finite`);
            params[key] = item;
        }
        else if (typeof item === 'string') params[key] = item;
        else throw new Error(`invalid_input: parameter \`${key}\` must be a number or string`);
    }
    return params;
}

function plainSpecs(params: Readonly<Record<string, ModelParamSpec>>): Record<string, Record<string, unknown>> {
    const specs: Record<string, Record<string, unknown>> = {};
    for (const [key, spec] of Object.entries(params)) specs[key] = { ...spec };
    return specs;
}

/** Writes one file through a sibling temporary file, then swaps it in. */
function writeAtomic(target: string, data: string | Uint8Array): void {
    const temporary = `${target}.tmp-${process.pid}-${Date.now()}`;
    try {
        writeFileSync(temporary, data);
        renameSync(temporary, target);
    }
    catch (error) {
        try {
            if (existsSync(temporary)) unlinkSync(temporary);
        }
        catch {
            // A leftover temporary file never hides the original write failure.
        }
        throw error;
    }
}

function renderAnswer(image: RenderImage): { width: number; height: number; coveredPixels: number; revision: number; images: Record<string, Uint8Array> } {
    const images: Record<string, Uint8Array> = {};
    for (const pass of image.passes()) {
        images[pass] = Uint8Array.from(image.png(pass));
    }
    return { width: image.width, height: image.height, coveredPixels: image.coveredPixels, revision: image.revision, images };
}

/** A render reply carrying raw PNG bytes rather than base64 strings. */
function binaryReply(reply: Record<string, unknown>): { frame: Record<string, unknown>; passes: [string, Uint8Array][] } | null {
    if (reply.ok !== true) return null;
    const data = reply.data;
    if (typeof data !== 'object' || data === null) return null;
    const frame = (data as { frame?: unknown }).frame;
    if (typeof frame !== 'object' || frame === null) return null;
    const images = (frame as { images?: unknown }).images;
    if (typeof images !== 'object' || images === null) return null;
    const entries = Object.entries(images);
    if (entries.length === 0) return null;
    const passes: [string, Uint8Array][] = [];
    for (const [pass, value] of entries) {
        if (!(value instanceof Uint8Array)) return null;
        passes.push([pass, value]);
    }
    return { frame: frame as Record<string, unknown>, passes };
}

/**
 * Sends one reply to the page: binary frames travel through the desktop host's
 * metadata-tagged binary channel, everything else stays a plain JSON message.
 */
function postReply(host: DesktopBinding, reply: Record<string, unknown>): void {
    const rendered = binaryReply(reply);
    if (rendered === null) {
        host.postWindowMessage(JSON.stringify(reply));
        return;
    }
    const markers: Record<string, { byteLength: number }> = {};
    for (const [pass, bytes] of rendered.passes) {
        markers[pass] = { byteLength: bytes.byteLength };
    }
    const metadata = {
        ...reply,
        data: { ...(reply.data as Record<string, unknown>), frame: { ...rendered.frame, images: markers } },
    };
    rendered.passes.forEach(([pass], index) => {
        host.postWindowBinary(JSON.stringify({ ...metadata, binary: { pass, index, count: rendered.passes.length } }), rendered.passes[index]![1]);
    });
}

/**
 * One live editing session behind the workbench window.
 *
 * It owns the only `Project` and its undo history. Every request carries the
 * session id and base revision it was written against; a stale session or
 * revision is refused without touching the project. Requests are plain JSON
 * objects so the same handler serves the WebView page and tests.
 */
export class WorkbenchSession {
    private currentProject: Project;
    readonly sessionId: string;
    readonly mode: WorkbenchMode;
    private readonly initial: WorkbenchInitialView | undefined;
    private projectPath: string | undefined;
    private savedText: string;
    private diskText: string | null;
    private savedPresets: ModelPreset[] = [];
    private presetThumbnails = new Map<string, ReturnType<typeof renderAnswer>>();
    private liveModel: { path: string; before: ModelDocument } | null = null;
    private outfitPreview: {
        token: string;
        baseRevision: number;
        plan: WardrobeProjectPlan;
        request: WardrobeProjectRequest;
        changes: OutfitChangeSummary;
    } | null = null;
    private outfitPreviewCount = 0;

    constructor(project: Project, options: WorkbenchSessionOptions = {}) {
        this.currentProject = project;
        this.sessionId = options.sessionId ?? `workbench-${process.pid}-${Date.now()}`;
        this.mode = options.mode ?? 'editor';
        this.initial = options.initial;
        this.projectPath = options.projectPath === undefined ? undefined : resolve(options.projectPath);
        this.savedText = project.current().text;
        this.diskText = null;
        if (this.projectPath !== undefined && existsSync(this.projectPath)) {
            this.diskText = readFileSync(this.projectPath, 'utf8');
        }
        this.loadAdjacentPresets();
    }

    /** Reloads `<project>.<name>.preset.json` files saved beside the project. */
    private loadAdjacentPresets(): void {
        if (this.projectPath === undefined) return;
        const directory = dirname(this.projectPath);
        const base = basename(this.projectPath.replace(/\.[^.\\/]+$/, ''));
        const prefix = `${base}.`;
        let entries: string[];
        try {
            entries = readdirSync(directory);
        }
        catch {
            return;
        }
        for (const entry of entries) {
            if (!entry.startsWith(prefix) || !entry.endsWith('.preset.json')) continue;
            try {
                const preset = parsePreset(readFileSync(join(directory, entry), 'utf8'));
                this.savedPresets = this.savedPresets.filter((item) => item.name !== preset.name);
                this.savedPresets.push(preset);
            }
            catch {
                // A malformed or foreign preset file never blocks opening the project.
            }
        }
    }

    /** The single live Project behind the window; opening another file replaces it. */
    get project(): Project {
        return this.currentProject;
    }

    /** The file the live project came from, if it has one. */
    get openedPath(): string | undefined {
        return this.projectPath;
    }

    get revision(): number {
        return this.project.revision;
    }

    get dirty(): boolean {
        return this.project.current().text !== this.savedText;
    }

    get canUndo(): boolean {
        return this.project.canUndo;
    }

    get canRedo(): boolean {
        return this.project.canRedo;
    }

    /** Answers one request as a `{ type: 'reply', id, ok, ... }` object. */
    handle(request: Record<string, unknown>): Record<string, unknown> {
        const id = request.id ?? null;
        const kind = typeof request.type === 'string' ? request.type : '';
        try {
            if (this.liveModel && !(kind === 'model.reconfigure' && request.live === true) && kind !== 'model.liveEnd' && !LIVE_PASSTHROUGH.has(kind)) {
                this.endLiveModel();
            }
            const data = this.dispatch(kind, request);
            return { type: 'reply', id, ok: true, data };
        }
        catch (error) {
            const { code, message } = failure(error);
            return { type: 'reply', id, ok: false, error: { code, message } };
        }
    }

    /** Closes an open live edit as one undo step and reports the aggregate change. */
    private endLiveModel(): Record<string, unknown> | null {
        const live = this.liveModel;
        if (!live) return null;
        this.liveModel = null;
        this.project.commitTransaction();
        const after = this.project.current();
        const instance = this.project.model.inspect(live.path);
        return {
            sessionId: this.sessionId,
            revision: this.project.revision,
            path: live.path,
            changed: after.changesSince(live.before),
            results: [],
            summary: after.summary(),
            details: this.details(),
            dirty: this.dirty,
            canUndo: this.canUndo,
            canRedo: this.canRedo,
            ...(instance === undefined
                ? {}
                : { model: { path: instance.path, key: instance.key, definitionKey: instance.definitionKey, params: instance.params, calibration: instance.calibration } }),
        };
    }

    private checkSession(request: Record<string, unknown>): void {
        const named = request.sessionId;
        if (typeof named === 'string' && named !== this.sessionId) {
            throw new Error(`stale_session: request names session \`${named}\`, the live session is \`${this.sessionId}\``);
        }
    }

    private checkRevision(request: Record<string, unknown>): void {
        const declared = request.baseRevision ?? request.revision;
        if (typeof declared === 'number' && declared !== this.project.revision) {
            throw new Error(`stale_revision: the project is at revision ${this.project.revision}, the request was for ${declared}`);
        }
    }

    private mutationAnswer(commit: { document: ModelDocument; results: readonly unknown[]; revision: number; changed: unknown }): Record<string, unknown> {
        return {
            sessionId: this.sessionId,
            revision: this.project.revision,
            changed: commit.changed,
            results: commit.results,
            summary: this.project.current().summary(),
            details: this.details(),
            dirty: this.dirty,
            canUndo: this.canUndo,
            canRedo: this.canRedo,
        };
    }

    /** Root model instances with parameter specs and same-slot swap alternatives. */
    private modelDetails(): {
        path: string;
        key: string;
        definitionKey: string;
        definitionRevision: string;
        slot: string | null;
        params: Record<string, number | string>;
        specs: Record<string, Record<string, unknown>>;
        alternatives: { key: string; revision: string; params: Record<string, Record<string, unknown>> }[];
        host: string | null;
        port: string | null;
        ports: string[];
        visible: boolean;
        outfit: ProjectOutfitState | null;
    }[] {
        const records = new Map(this.project.current().models().map((record) => [record.path, record]));
        const visibleById = new Map(this.project.current().summary().objects.map((object) => [object.id, object.visible]));
        return this.project
            .model.list()
            .map((entry) => {
                const definition = lookupModelDefinition(entry.definitionKey);
                const slot = definition?.slot ?? null;
                const record = records.get(entry.path);
                const alternatives =
                    slot === null
                        ? []
                        : registeredModelDefinitions()
                              .filter((candidate) => candidate.slot === slot)
                              .map((candidate) => ({
                                  key: candidate.key,
                                  revision: candidate.revision,
                                  params: plainSpecs(candidate.params),
                              }));
                return {
                    path: entry.path,
                    key: entry.key,
                    definitionKey: entry.definitionKey,
                    definitionRevision: definition?.revision ?? '1',
                    slot,
                    params: { ...entry.params },
                    specs: definition ? plainSpecs(definition.params) : {},
                    alternatives,
                    host: record?.host ?? null,
                    port: record?.port ?? null,
                    ports: Object.keys(entry.ports),
                    visible: record ? record.objects.every((id) => visibleById.get(id) === true) : false,
                    outfit: readProjectOutfit(record),
                };
            });
    }

    /** Built-in presets plus presets saved in this session. */
    private presets(): readonly ModelPreset[] {
        const seen = new Set<string>();
        const combined: ModelPreset[] = [];
        for (const preset of [...this.savedPresets, ...listPresets()]) {
            if (seen.has(preset.name)) continue;
            seen.add(preset.name);
            combined.push(preset);
        }
        return combined;
    }

    /** Answer shared by model reconfigure, part swap and preset apply. */
    private modelAnswer(instance: ModelInstanceRef, before: ModelDocument, kind: string): Record<string, unknown> {
        const after = this.project.current();
        return {
            sessionId: this.sessionId,
            revision: this.project.revision,
            changed: after.changesSince(before),
            results: [
                {
                    kind,
                    path: instance.path,
                    key: instance.key,
                    definitionKey: instance.definitionKey,
                    params: instance.params,
                    calibration: instance.calibration,
                    ports: instance.ports,
                    objects: instance.objects,
                    definitions: instance.definitions,
                },
            ],
            summary: after.summary(),
            details: this.details(),
            dirty: this.dirty,
            canUndo: this.canUndo,
            canRedo: this.canRedo,
        };
    }

    /** Definition-level authoring data the summary omits, such as modifier layers and clip lengths. */
    private details(): {
        definitions: { id: number; modifiers: unknown[]; morphs: { name: string; weight: number }[] }[];
        clips: { name: string; length: number }[];
        models: ReturnType<WorkbenchSession['modelDetails']>;
        presets: readonly ModelPreset[];
    } {
        try {
            const document = JSON.parse(this.project.current().text) as {
                definitions?: { id: number; modifiers?: unknown[]; morphs?: { name?: unknown; weight?: unknown }[] }[];
                clips?: { name?: unknown; length?: unknown }[];
            };
            return {
                definitions: (document.definitions ?? []).map((definition) => ({
                    id: definition.id,
                    modifiers: Array.isArray(definition.modifiers) ? definition.modifiers : [],
                    morphs: (definition.morphs ?? [])
                        .filter((morph) => typeof morph.name === 'string')
                        .map((morph) => ({
                            name: morph.name as string,
                            weight: typeof morph.weight === 'number' ? morph.weight : 0,
                        })),
                })),
                clips: (document.clips ?? [])
                    .filter((clip) => typeof clip.name === 'string')
                    .map((clip) => ({ name: clip.name as string, length: typeof clip.length === 'number' && clip.length > 0 ? clip.length : 1 })),
                models: this.modelDetails(),
                presets: this.presets(),
            };
        }
        catch {
            return { definitions: [], clips: [], models: [], presets: this.presets() };
        }
    }

    /** Rest-pose joints in skeleton/world space so the viewport can draw bones. */
    private joints(): { index: number; name: string; head: unknown; tail: unknown }[] {
        return this.project.current().evaluate().joints.map((joint, index) => ({
            index,
            name: joint.name,
            head: joint.head,
            tail: joint.tail,
        }));
    }

    private sessionInfo(): Record<string, unknown> {
        const readOnly = this.mode === 'viewer';
        return {
            protocol: 'open-3d.gui/v0',
            sessionId: this.sessionId,
            mode: this.mode,
            revision: this.project.revision,
            dirty: this.dirty,
            canUndo: this.canUndo,
            canRedo: this.canRedo,
            projectPath: this.projectPath ?? null,
            build: native.build(),
            capabilities: {
                readOnly,
                passes: ['clay', 'wire', 'normals', 'depth', 'objectId', 'material', 'toon', 'bones', 'weights'],
                formats: readOnly ? [] : ['obj', 'glb', 'wav'],
                editing: readOnly
                    ? []
                    : ['transform', 'modifiers', 'materials', 'visibility', 'audio', 'models', 'presets', 'undo-redo', 'save', 'export', 'open', 'reload'],
            },
            ...(this.initial === undefined ? {} : { initial: this.initial }),
            summary: this.project.current().summary(),
            details: this.details(),
            joints: this.joints(),
        };
    }

    /** Swaps the live project after opening or reloading a file; history resets. */
    private replaceProject(project: Project, projectPath: string, diskText: string): void {
        this.currentProject = project;
        this.projectPath = resolve(projectPath);
        this.savedText = project.current().text;
        this.diskText = diskText;
        this.presetThumbnails.clear();
        this.savedPresets = [];
        this.outfitPreview = null;
        this.loadAdjacentPresets();
    }

    private dispatch(kind: string, request: Record<string, unknown>): unknown {
        const writes = [
            'edit.commit',
            'edit.undo',
            'edit.redo',
            'project.save',
            'export.start',
            'model.reconfigure',
            'model.replace',
            'model.attach',
            'model.detach',
            'face.apply',
            'face.preset',
            'performance.apply',
            'wardrobe.confirm',
            'preset.apply',
            'preset.save',
            'model.liveEnd',
        ];
        if (this.mode === 'viewer' && writes.includes(kind)) {
            throw new Error(`read_only: the viewer refuses \`${kind}\`; open the file in \`open-3d editor\` to change it`);
        }
        if (kind === 'shell.openEditor') {
            if (this.mode !== 'viewer') throw new Error('invalid_input: only the viewer hands a file to the editor');
            const initial: WorkbenchInitialView = {};
            if (request.camera !== undefined) (initial as { camera?: unknown }).camera = request.camera;
            if (request.clip !== undefined) (initial as { clip?: unknown }).clip = request.clip;
            if (typeof request.frame === 'number') (initial as { frame?: number }).frame = request.frame;
            return { sessionId: this.sessionId, toEditor: true, initial };
        }
        switch (kind) {
            case 'session.open':
            case 'session.info':
                this.checkSession(request);
                return this.sessionInfo();
            case 'project.open': {
                this.checkSession(request);
                if (typeof request.path !== 'string' || request.path.trim() === '') {
                    throw new Error('invalid_input: project.open needs a `path`');
                }
                const target = resolve(request.path);
                if (!existsSync(target)) throw new Error(`missing_file: ${target} does not exist`);
                const text = readFileSync(target, 'utf8');
                let opened: Project;
                try {
                    opened = Project.open(text);
                }
                catch (error) {
                    throw new Error(`invalid_project: ${failure(error).message}`);
                }
                this.replaceProject(opened, target, text);
                return this.sessionInfo();
            }
            case 'project.reload': {
                this.checkSession(request);
                if (this.projectPath === undefined) throw new Error('invalid_input: the session has no project file to reload');
                const text = readFileSync(this.projectPath, 'utf8');
                this.replaceProject(Project.open(text), this.projectPath, text);
                return this.sessionInfo();
            }
            case 'garment.fit': {
                this.checkSession(request);
                const payload = request.garment;
                if (!payload || typeof payload !== 'object' || Array.isArray(payload)) {
                    throw new Error('invalid_input: garment.fit needs a `garment` request object');
                }
                let fitted;
                try {
                    fitted = fitGarment(payload as GarmentFitRequest);
                }
                catch (error) {
                    throw inputError(error);
                }
                return { sessionId: this.sessionId, revision: this.project.revision, fitted };
            }
            case 'garment.refit': {
                this.checkSession(request);
                this.checkRevision(request);
                const payload = request.garment;
                if (!payload || typeof payload !== 'object' || Array.isArray(payload)) {
                    throw new Error('invalid_input: garment.refit needs a `garment` request object');
                }
                let fitted;
                try {
                    fitted = refitGarment(payload as GarmentRefitRequest);
                }
                catch (error) {
                    throw inputError(error);
                }
                return { sessionId: this.sessionId, revision: this.project.revision, fitted };
            }
            case 'wardrobe.evaluate': {
                this.checkSession(request);
                const payload = request.wardrobe;
                if (!payload || typeof payload !== 'object' || Array.isArray(payload)) {
                    throw new Error('invalid_input: wardrobe.evaluate needs a `wardrobe` request object');
                }
                let report;
                try {
                    report = evaluateOutfit(payload as WardrobeEvaluateRequest);
                }
                catch (error) {
                    throw inputError(error);
                }
                return { sessionId: this.sessionId, revision: this.project.revision, report };
            }
            case 'wardrobe.apply': {
                this.checkSession(request);
                this.checkRevision(request);
                const payload = request.wardrobe;
                if (!payload || typeof payload !== 'object' || Array.isArray(payload)) {
                    throw new Error('invalid_input: wardrobe.apply needs a `wardrobe` request object');
                }
                let commit;
                try {
                    commit = applyOutfit(payload as WardrobeApplyRequest);
                }
                catch (error) {
                    throw inputError(error);
                }
                return { sessionId: this.sessionId, revision: this.project.revision, commit };
            }
            case 'wardrobe.preview': {
                this.checkSession(request);
                this.checkRevision(request);
                const payload = request.wardrobe;
                if (!payload || typeof payload !== 'object' || Array.isArray(payload)) {
                    throw new Error('invalid_input: wardrobe.preview needs a `wardrobe` request object');
                }
                const record = payload as Record<string, unknown>;
                const explicitTarget =
                    typeof request.target === 'string'
                        ? request.target
                        : typeof request.path === 'string'
                          ? request.path
                          : typeof record.target === 'string'
                            ? record.target
                            : undefined;
                const target = explicitTarget && explicitTarget.trim() !== '' ? explicitTarget : this.project.current().models()[0]?.path;
                if (!target) throw new Error('invalid_input: wardrobe.preview needs a `target` model instance');
                if (!record.catalog || typeof record.catalog !== 'object' || Array.isArray(record.catalog)) {
                    throw new Error('invalid_input: wardrobe.preview needs a `catalog` object');
                }
                if (!record.change || typeof record.change !== 'object' || Array.isArray(record.change)) {
                    throw new Error('invalid_input: wardrobe.preview needs a `change` object');
                }
                const projectRequest = JSON.parse(JSON.stringify({ target, catalog: record.catalog, change: record.change })) as WardrobeProjectRequest;
                let plan;
                try {
                    plan = planProjectOutfit(this.project.current().text, projectRequest);
                }
                catch (error) {
                    throw inputError(error);
                }
                this.outfitPreviewCount += 1;
                const token = `${this.sessionId}-outfit-${this.outfitPreviewCount}`;
                const changes = summarizeOutfitChange(plan.previous, plan.outfit);
                const regions = [
                    ...new Set([
                        ...plan.diagnostics.map((entry) => entry.region).filter((region): region is string => typeof region === 'string'),
                        ...plan.report.coveredRegions,
                        ...plan.report.hiddenRegions,
                    ]),
                ].sort();
                this.outfitPreview = { token, baseRevision: this.project.revision, plan, request: projectRequest, changes };
                return {
                    sessionId: this.sessionId,
                    revision: this.project.revision,
                    preview: {
                        token,
                        baseRevision: this.project.revision,
                        target,
                        accepted: plan.accepted,
                        status: plan.status,
                        changed: plan.changed,
                        undoSteps: plan.changed ? 1 : 0,
                        diagnostics: plan.diagnostics,
                        previous: plan.previous,
                        outfit: plan.outfit,
                        report: plan.report,
                        changes,
                        regions,
                        visibility: plan.visibility,
                    },
                };
            }
            case 'wardrobe.confirm': {
                this.checkSession(request);
                const token = request.token;
                if (typeof token !== 'string' || token.trim() === '') throw new Error('invalid_input: wardrobe.confirm needs a preview `token`');
                if (!this.outfitPreview || this.outfitPreview.token !== token) {
                    throw new Error('stale_preview: the outfit preview is no longer active');
                }
                if (this.outfitPreview.baseRevision !== this.project.revision) {
                    throw new Error(
                        `stale_preview: the project moved from revision ${this.outfitPreview.baseRevision} to ${this.project.revision}`,
                    );
                }
                const { baseRevision, request: projectRequest, changes } = this.outfitPreview;
                let plan;
                try {
                    plan = planProjectOutfit(this.project.current().text, projectRequest);
                }
                catch (error) {
                    throw inputError(error);
                }
                const commit = {
                    accepted: plan.accepted,
                    status: plan.status,
                    undoSteps: plan.accepted && plan.changed ? 1 : 0,
                    diagnostics: plan.diagnostics,
                    outfit: plan.outfit,
                    report: plan.report,
                };
                if (!plan.accepted || !plan.changed) {
                    this.outfitPreview = null;
                    return {
                        sessionId: this.sessionId,
                        revision: this.project.revision,
                        target: plan.target,
                        commit,
                        changes,
                        visibility: [],
                        summary: this.project.current().summary(),
                        details: this.details(),
                        dirty: this.dirty,
                        canUndo: this.canUndo,
                        canRedo: this.canRedo,
                    };
                }
                const record = this.project.current().models().find((entry) => entry.path === plan.target);
                if (!record) {
                    throw new Error(`invalid_input: wardrobe target \`${plan.target}\` is not a model instance`);
                }
                const params = [
                    ...record.params.filter((entry) => !entry.name.startsWith('$o3d/outfit.')),
                    ...plan.params.map((entry) =>
                        typeof entry.number === 'number'
                            ? { name: entry.name, number: entry.number }
                            : { name: entry.name, color: entry.color ?? '' },
                    ),
                ];
                const commands: Command[] = [
                    ...plan.visibility.map((entry) => ({ kind: 'show-object' as const, object: entry.object, visible: entry.visible })),
                    { kind: 'record-model', record: { ...record, params } },
                ];
                try {
                    this.project.edit(commands, { base: baseRevision });
                }
                catch (error) {
                    throw inputError(error);
                }
                this.outfitPreview = null;
                return {
                    sessionId: this.sessionId,
                    revision: this.project.revision,
                    target: plan.target,
                    commit,
                    changes,
                    visibility: plan.visibility,
                    summary: this.project.current().summary(),
                    details: this.details(),
                    dirty: this.dirty,
                    canUndo: this.canUndo,
                    canRedo: this.canRedo,
                };
            }
            case 'wardrobe.cancel': {
                this.checkSession(request);
                const token = request.token;
                if (typeof token !== 'string' || token.trim() === '') throw new Error('invalid_input: wardrobe.cancel needs a preview `token`');
                if (!this.outfitPreview || this.outfitPreview.token !== token) {
                    throw new Error('stale_preview: the outfit preview is no longer active');
                }
                const cancelled = this.outfitPreview.changes;
                this.outfitPreview = null;
                return { sessionId: this.sessionId, revision: this.project.revision, cancelled, commit: null };
            }
            case 'localChain.resolve': {
                this.checkSession(request);
                const state = request.state;
                if (!state || typeof state !== 'object' || Array.isArray(state)) {
                    throw new Error('invalid_input: localChain.resolve needs a `state` object');
                }
                let resolved;
                try {
                    resolved = resolveLocalChains(state as LocalChainState);
                }
                catch (error) {
                    throw inputError(error);
                }
                return { sessionId: this.sessionId, revision: this.project.revision, resolved };
            }
            case 'localChain.apply': {
                this.checkSession(request);
                this.checkRevision(request);
                const state = request.state;
                const operation = request.operation;
                if (!state || typeof state !== 'object' || Array.isArray(state)) {
                    throw new Error('invalid_input: localChain.apply needs a `state` object');
                }
                if (!operation || typeof operation !== 'object' || Array.isArray(operation)) {
                    throw new Error('invalid_input: localChain.apply needs an `operation` object');
                }
                let result;
                try {
                    result = applyLocalChain(state as LocalChainState, operation as LocalChainOperation);
                }
                catch (error) {
                    throw inputError(error);
                }
                return { sessionId: this.sessionId, revision: this.project.revision, result };
            }
            case 'scene.list':
                this.checkSession(request);
                this.checkRevision(request);
                return { sessionId: this.sessionId, revision: this.project.revision, summary: this.project.current().summary(), details: this.details(), joints: this.joints() };
            case 'scene.check': {
                this.checkSession(request);
                this.checkRevision(request);
                const checkRequest: CheckRequest = {};
                if (request.pose !== undefined && request.pose !== null) (checkRequest as { pose?: unknown }).pose = request.pose;
                if (request.clip !== undefined && request.clip !== null) (checkRequest as { clip?: unknown }).clip = request.clip;
                if (request.anchors !== undefined) (checkRequest as { anchors?: unknown }).anchors = request.anchors;
                if (typeof request.restToleranceMm === 'number') (checkRequest as { restToleranceMm?: number }).restToleranceMm = request.restToleranceMm;
                return { sessionId: this.sessionId, revision: this.project.revision, report: this.project.current().check(checkRequest) };
            }
            case 'view.render': {
                this.checkSession(request);
                this.checkRevision(request);
                const options: Record<string, unknown> = {};
                for (const key of RENDER_KEYS) {
                    if (request[key] !== undefined && request[key] !== null) options[key] = request[key];
                }
                // The bones pass needs the evaluated joint segments; the page sends
                // only a channel name, so the session supplies them from the same
                // evaluation path the pose uses.
                const passes = Array.isArray(options.passes) ? options.passes as RenderPass[] : [];
                if (passes.includes('bones') && !Array.isArray(options.bones)) {
                    const evaluationRequest: { clip?: unknown; pose?: unknown; fps?: number } = {};
                    if (request.clip !== undefined && request.clip !== null) evaluationRequest.clip = request.clip;
                    if (request.pose !== undefined && request.pose !== null) evaluationRequest.pose = request.pose;
                    if (typeof request.fps === 'number') evaluationRequest.fps = request.fps;
                    const evaluation = this.project.current().evaluate(evaluationRequest as EvaluateRequest);
                    options.bones = evaluation.joints.map((joint) => ({ head: joint.head, tail: joint.tail }));
                }
                const image = this.project.current().render(options as unknown as RenderOptions);
                return {
                    sessionId: this.sessionId,
                    revision: this.project.revision,
                    viewId: request.viewId ?? null,
                    requestId: request.requestId ?? null,
                    frame: renderAnswer(image),
                };
            }
            case 'edit.commit': {
                this.checkSession(request);
                this.checkRevision(request);
                const commands = request.commands;
                if (!Array.isArray(commands)) throw new Error('invalid_input: edit.commit needs a `commands` array');
                const commit = this.project.edit(commands as Command[], { base: this.project.revision });
                return this.mutationAnswer(commit);
            }
            case 'edit.undo': {
                this.checkSession(request);
                this.checkRevision(request);
                const commit = this.project.undo(this.project.revision);
                return this.mutationAnswer(commit);
            }
            case 'edit.redo': {
                this.checkSession(request);
                this.checkRevision(request);
                const commit = this.project.redo(this.project.revision);
                return this.mutationAnswer(commit);
            }
            case 'project.save': {
                this.checkSession(request);
                const revision = this.project.revision;
                const text = this.project.current().text;
                const requested = typeof request.path === 'string' && request.path.length > 0 ? resolve(request.path) : this.projectPath;
                if (requested === undefined) {
                    return { sessionId: this.sessionId, revision, saved: false, dirty: this.dirty, text };
                }
                if (existsSync(requested)) {
                    const onDisk = readFileSync(requested, 'utf8');
                    if (this.diskText !== null && onDisk !== this.diskText && requested === this.projectPath) {
                        throw new Error(`disk_changed: ${requested} was modified outside the workbench since it was opened or saved`);
                    }
                }
                try {
                    writeAtomic(requested, text);
                }
                catch (error) {
                    throw new Error(`save_failed: ${error instanceof Error ? error.message : String(error)}`);
                }
                this.projectPath = requested;
                this.savedText = text;
                this.diskText = text;
                return {
                    sessionId: this.sessionId,
                    revision,
                    saved: true,
                    path: requested,
                    bytes: Buffer.byteLength(text, 'utf8'),
                    dirty: this.dirty,
                    canUndo: this.canUndo,
                    canRedo: this.canRedo,
                };
            }
            case 'export.start': {
                this.checkSession(request);
                const revision = this.project.revision;
                const format = request.format === 'obj' ? 'obj' : request.format === 'glb' ? 'glb' : request.format === 'wav' ? 'wav' : '';
                if (format === '') throw new Error('invalid_input: export.start takes format `glb`, `obj` or `wav`');
                const base = this.projectPath === undefined ? undefined : this.projectPath.replace(/\.[^.\\/]+$/, '');
                const target = typeof request.path === 'string' && request.path.length > 0
                    ? resolve(request.path)
                    : base === undefined
                        ? undefined
                        : `${base}.${format}`;
                if (target === undefined) throw new Error('invalid_input: export.start needs a `path` when the session has no project file');
                const options = (request.options ?? {}) as { generator?: string; fps?: number; clips?: readonly string[]; name?: string };
                const document = this.project.current();
                if (format === 'wav' && document.audioState() === null) {
                    throw new Error('invalid_input: the project has no audio timeline to export');
                }
                const glbReport = format === 'glb'
                    ? document.exportGlbReport({ ...(options.generator ? { generator: options.generator } : {}), ...(options.fps ? { fps: options.fps } : {}), ...(options.clips ? { clips: options.clips } : {}) })
                    : null;
                const bytes = glbReport !== null
                    ? glbReport.glb
                    : format === 'wav'
                        ? document.exportAudioWav()
                        : new TextEncoder().encode(document.exportObj({ ...(options.name ? { name: options.name } : {}) }));
                try {
                    writeAtomic(target, bytes);
                }
                catch (error) {
                    throw new Error(`export_failed: ${error instanceof Error ? error.message : String(error)}`);
                }
                return {
                    sessionId: this.sessionId,
                    revision,
                    format,
                    path: target,
                    bytes: bytes.length,
                    ...(glbReport === null ? {} : { losses: glbReport.losses }),
                };
            }
            case 'clip.sample': {
                this.checkSession(request);
                this.checkRevision(request);
                const evaluate: {
                    pose?: unknown;
                    clip?: unknown;
                    fps?: number;
                } = {};
                if (request.pose !== undefined && request.pose !== null) evaluate.pose = request.pose;
                if (request.clip !== undefined && request.clip !== null) evaluate.clip = request.clip;
                if (typeof request.fps === 'number') evaluate.fps = request.fps;
                return { sessionId: this.sessionId, revision: this.project.revision, evaluation: this.project.current().evaluate(evaluate as EvaluateRequest) };
            }
            case 'view.pick': {
                this.checkSession(request);
                this.checkRevision(request);
                const payload: Record<string, unknown> = {};
                for (const key of ['camera', 'width', 'height', 'x', 'y', 'pose', 'clip']) {
                    if (request[key] !== undefined && request[key] !== null) payload[key] = request[key];
                }
                const answer = native.docPick(this.project.current().text, payload);
                return {
                    sessionId: this.sessionId,
                    revision: this.project.revision,
                    viewId: request.viewId ?? null,
                    requestId: request.requestId ?? null,
                    ...answer,
                };
            }
            case 'audio.state': {
                this.checkSession(request);
                return { sessionId: this.sessionId, revision: this.project.revision, audio: this.project.current().audioState() };
            }
            case 'audio.mix': {
                this.checkSession(request);
                this.checkRevision(request);
                const mixRequest: { startFrame?: number; endFrame?: number; monitorGain?: number; soloTracks?: readonly string[] } = {};
                if (typeof request.startFrame === 'number') mixRequest.startFrame = request.startFrame;
                if (typeof request.endFrame === 'number') mixRequest.endFrame = request.endFrame;
                if (typeof request.monitorGain === 'number') mixRequest.monitorGain = request.monitorGain;
                if (Array.isArray(request.soloTracks) && request.soloTracks.every((entry) => typeof entry === 'string')) {
                    mixRequest.soloTracks = request.soloTracks as readonly string[];
                }
                const mixed = this.project.current().mixAudio(mixRequest);
                return {
                    sessionId: this.sessionId,
                    revision: this.project.revision,
                    sampleRate: mixed.sampleRate,
                    startSample: mixed.startSample,
                    endSample: mixed.endSample,
                    channels: mixed.channels,
                    samples: Array.from(mixed.samples),
                };
            }
            case 'audio.waveform': {
                this.checkSession(request);
                this.checkRevision(request);
                if (typeof request.asset !== 'string') throw new Error('invalid_input: audio.waveform needs an `asset` id');
                const bins = typeof request.bins === 'number' && Number.isInteger(request.bins) && request.bins > 0 ? request.bins : 64;
                return {
                    sessionId: this.sessionId,
                    revision: this.project.revision,
                    asset: request.asset,
                    waveform: this.project.current().audioWaveform(request.asset, bins),
                };
            }
            case 'audio.playback.start': {
                this.checkSession(request);
                const payload: {
                    startFrame?: number;
                    endFrame?: number;
                    loopEnabled?: boolean;
                    monitorGain?: number;
                    soloTracks?: readonly string[];
                } = {};
                if (typeof request.startFrame === 'number') payload.startFrame = request.startFrame;
                if (typeof request.endFrame === 'number') payload.endFrame = request.endFrame;
                if (typeof request.loopEnabled === 'boolean') payload.loopEnabled = request.loopEnabled;
                if (typeof request.monitorGain === 'number') payload.monitorGain = request.monitorGain;
                if (Array.isArray(request.soloTracks) && request.soloTracks.every((entry) => typeof entry === 'string')) {
                    payload.soloTracks = request.soloTracks as readonly string[];
                }
                const playback = native.audioPlaybackStart(this.project.current().text, payload);
                return { sessionId: this.sessionId, revision: this.project.revision, playback };
            }
            case 'audio.playback.control': {
                this.checkSession(request);
                const action = typeof request.action === 'string' ? request.action : '';
                if (action === '') throw new Error('invalid_input: audio.playback.control needs an `action`');
                const frame = typeof request.frame === 'number' ? request.frame : undefined;
                const playback = native.audioPlaybackControl(action, frame);
                return { sessionId: this.sessionId, revision: this.project.revision, playback };
            }
            case 'model.reconfigure': {
                this.checkSession(request);
                if (request.live !== true) this.checkRevision(request);
                const path = request.path;
                if (typeof path !== 'string' || path.trim() === '') throw new Error('invalid_input: model.reconfigure needs a `path`');
                const params = readParams(request.params, false) ?? {};
                const preserve = request.preserve === undefined ? true : Boolean(request.preserve);
                const mode = request.mode === 'asset' ? 'asset' : 'character';
                if (request.live === true) {
                    if (!this.liveModel || this.liveModel.path !== path) {
                        if (this.liveModel) this.endLiveModel();
                        this.project.beginTransaction();
                        this.liveModel = { path, before: this.project.current() };
                    }
                }
                const before = this.project.current();
                let instance: ModelInstanceRef;
                try {
                    instance = this.project.model.reconfigure(path, { params, preserve, mode });
                }
                catch (error) {
                    throw inputError(error);
                }
                return this.modelAnswer(instance, before, 'model-reconfigure');
            }
            case 'model.liveEnd': {
                this.checkSession(request);
                const answer = this.endLiveModel();
                if (answer) return answer;
                const after = this.project.current();
                return {
                    sessionId: this.sessionId,
                    revision: this.project.revision,
                    path: null,
                    changed: after.changesSince(after),
                    results: [],
                    summary: after.summary(),
                    details: this.details(),
                    dirty: this.dirty,
                    canUndo: this.canUndo,
                    canRedo: this.canRedo,
                };
            }
            case 'model.replace': {
                this.checkSession(request);
                this.checkRevision(request);
                const path = request.path;
                if (typeof path !== 'string' || path.trim() === '') throw new Error('invalid_input: model.replace needs a `path`');
                const definition = request.definition;
                if (typeof definition !== 'string' || definition.trim() === '') {
                    throw new Error('invalid_input: model.replace needs a `definition` key');
                }
                const params = readParams(request.params, true);
                const preserve = request.preserve === undefined ? true : Boolean(request.preserve);
                const mode = request.mode === 'asset' ? 'asset' : 'character';
                const before = this.project.current();
                let instance: ModelInstanceRef;
                try {
                    instance = this.project.model.replace(path, definition, { ...(params === undefined ? {} : { params }), preserve, mode });
                }
                catch (error) {
                    throw inputError(error);
                }
                return this.modelAnswer(instance, before, 'model-replace');
            }
            case 'model.attach': {
                this.checkSession(request);
                this.checkRevision(request);
                const child = request.child;
                const host = request.host;
                const port = request.port;
                if (typeof child !== 'string' || child.trim() === '') throw new Error('invalid_input: model.attach needs a `child` path');
                if (typeof host !== 'string' || host.trim() === '') throw new Error('invalid_input: model.attach needs a `host` path');
                if (typeof port !== 'string' || port.trim() === '') throw new Error('invalid_input: model.attach needs a `port` name');
                const before = this.project.current();
                let instance: ModelInstanceRef;
                try {
                    instance = this.project.attachModel(child, host, port, {
                        ...(typeof request.capability === 'string' ? { capability: request.capability } : {}),
                        ...(typeof request.version === 'number' ? { version: request.version } : {}),
                        ...(request.offset && typeof request.offset === 'object' ? { offset: request.offset as ModelPortOffset } : {}),
                    });
                }
                catch (error) {
                    throw inputError(error);
                }
                return this.modelAnswer(instance, before, 'model-attach');
            }
            case 'model.detach': {
                this.checkSession(request);
                this.checkRevision(request);
                const path = request.path;
                if (typeof path !== 'string' || path.trim() === '') throw new Error('invalid_input: model.detach needs a `path`');
                const before = this.project.current();
                let instance: ModelInstanceRef;
                try {
                    instance = this.project.detachModel(path);
                }
                catch (error) {
                    throw inputError(error);
                }
                return this.modelAnswer(instance, before, 'model-detach');
            }
            case 'face.apply': {
                this.checkSession(request);
                this.checkRevision(request);
                const path = request.path;
                if (typeof path !== 'string' || path.trim() === '') throw new Error('invalid_input: face.apply needs a `path`');
                const params = request.params;
                if (params === undefined || params === null || typeof params !== 'object' || Array.isArray(params)) {
                    throw new Error('invalid_input: face.apply needs a `params` object');
                }
                const before = this.project.current();
                let instance: ModelInstanceRef;
                try {
                    instance = applyFaceParams(this.project, path, params as FaceControlValues);
                }
                catch (error) {
                    throw inputError(error);
                }
                return this.modelAnswer(instance, before, 'face-apply');
            }
            case 'face.preset': {
                this.checkSession(request);
                this.checkRevision(request);
                const path = request.path;
                if (typeof path !== 'string' || path.trim() === '') throw new Error('invalid_input: face.preset needs a `path`');
                const presetId = request.preset;
                const preset = presetId === 'bright' ? AnimeEyePresetBright : presetId === 'calm' ? AnimeEyePresetCalm : presetId;
                if (!preset || typeof preset !== 'object' || Array.isArray(preset)) {
                    throw new Error('invalid_input: face.preset needs `calm`, `bright` or a preset object');
                }
                const before = this.project.current();
                let instance: ModelInstanceRef;
                try {
                    instance = applyFaceLocalPreset(this.project, path, preset as FaceLocalPreset);
                }
                catch (error) {
                    throw inputError(error);
                }
                return this.modelAnswer(instance, before, 'face-preset');
            }
            case 'performance.apply': {
                this.checkSession(request);
                this.checkRevision(request);
                const path = request.path;
                if (typeof path !== 'string' || path.trim() === '') throw new Error('invalid_input: performance.apply needs a `path`');
                const performance = request.performance;
                if (!performance || typeof performance !== 'object' || Array.isArray(performance)) {
                    throw new Error('invalid_input: performance.apply needs a `performance` object');
                }
                const before = this.project.current();
                let result;
                try {
                    result = applyFacePerformance(this.project, path, performance as ExpressionResolveRequest);
                }
                catch (error) {
                    throw inputError(error);
                }
                const after = this.project.current();
                return {
                    sessionId: this.sessionId,
                    revision: this.project.revision,
                    changed: after.changesSince(before),
                    results: [
                        {
                            kind: 'performance-apply',
                            path,
                            channels: result.channels,
                            applied: result.applied,
                        },
                    ],
                    summary: after.summary(),
                    details: this.details(),
                    dirty: this.dirty,
                    canUndo: this.canUndo,
                    canRedo: this.canRedo,
                };
            }
            case 'preset.apply': {
                this.checkSession(request);
                this.checkRevision(request);
                let preset: ModelPreset;
                if (typeof request.name === 'string' && request.name.trim() !== '') {
                    const found = this.savedPresets.find((entry) => entry.name === request.name) ?? lookupPreset(request.name);
                    if (!found) throw new Error(`invalid_input: preset \`${request.name}\` is not registered`);
                    preset = found;
                }
                else if (request.preset !== undefined && request.preset !== null && typeof request.preset === 'object') {
                    try {
                        preset = parsePreset(JSON.stringify(request.preset));
                    }
                    catch (error) {
                        throw inputError(error);
                    }
                }
                else {
                    throw new Error('invalid_input: preset.apply needs a preset `name` or object');
                }
                const before = this.project.current();
                let applied;
                try {
                    applied = applyPreset(this.project, preset);
                }
                catch (error) {
                    throw inputError(error);
                }
                const after = this.project.current();
                return {
                    sessionId: this.sessionId,
                    revision: this.project.revision,
                    preset: applied.name,
                    changed: after.changesSince(before),
                    results: [
                        {
                            kind: 'preset-apply',
                            name: applied.name,
                            parts: applied.parts.map((part) => ({
                                path: part.path,
                                key: part.key,
                                definitionKey: part.definitionKey,
                                params: part.params,
                            })),
                        },
                    ],
                    summary: after.summary(),
                    details: this.details(),
                    dirty: this.dirty,
                    canUndo: this.canUndo,
                    canRedo: this.canRedo,
                };
            }
            case 'preset.save': {
                this.checkSession(request);
                this.checkRevision(request);
                const name = typeof request.name === 'string' ? request.name.trim() : '';
                if (!/^[a-z0-9][a-z0-9._-]*$/i.test(name)) {
                    throw new Error('invalid_input: preset.save needs a simple `name` such as `my-face`');
                }
                const paths =
                    Array.isArray(request.paths) && request.paths.every((entry) => typeof entry === 'string')
                        ? (request.paths as string[])
                        : undefined;
                const note = typeof request.note === 'string' && request.note.length > 0 ? request.note : undefined;
                const preset = capturePreset(this.project, name, {
                    ...(paths === undefined ? {} : { paths }),
                    ...(note === undefined ? {} : { note }),
                });
                let target: string | undefined;
                if (typeof request.path === 'string' && request.path.length > 0) target = resolve(request.path);
                else if (this.projectPath !== undefined) target = `${this.projectPath.replace(/\.[^.\\/]+$/, '')}.${name}.preset.json`;
                let saved = false;
                if (target !== undefined) {
                    try {
                        writeAtomic(target, serializePreset(preset));
                        saved = true;
                    }
                    catch (error) {
                        throw new Error(`save_failed: ${error instanceof Error ? error.message : String(error)}`);
                    }
                }
                this.savedPresets = this.savedPresets.filter((entry) => entry.name !== name);
                this.savedPresets.push(preset);
                return {
                    sessionId: this.sessionId,
                    revision: this.project.revision,
                    name,
                    saved,
                    ...(target === undefined ? {} : { path: target }),
                    preset,
                    details: this.details(),
                };
            }
            case 'preset.thumbnail': {
                this.checkSession(request);
                const name = typeof request.name === 'string' ? request.name.trim() : '';
                if (name === '') throw new Error('invalid_input: preset.thumbnail needs a preset `name`');
                const preset = this.savedPresets.find((entry) => entry.name === name) ?? lookupPreset(name);
                if (!preset) throw new Error(`invalid_input: preset \`${name}\` is not registered`);
                let frame = this.presetThumbnails.get(name);
                if (!frame) {
                    const clone = Project.open(this.project.current().text);
                    try {
                        try {
                            applyPreset(clone, preset);
                        }
                        catch {
                            // A preset that cannot apply in this scene still shows the current project.
                        }
                        const bounds = clone.current().summary().worldBounds;
                        const spans = [0, 1, 2].map((axis) => bounds.max[axis]! - bounds.min[axis]!);
                        const extent = Math.max(...spans);
                        const hasExtent = extent > 1e-4;
                        const center: [number, number, number] = hasExtent
                            ? [
                                  (bounds.min[0]! + bounds.max[0]!) / 2,
                                  (bounds.min[1]! + bounds.max[1]!) / 2,
                                  (bounds.min[2]! + bounds.max[2]!) / 2,
                              ]
                            : [0, 0, 0];
                        const size = hasExtent ? extent : 400;
                        const eye: [number, number, number] = [center[0] + size * 0.65, center[1] + size * 0.3, center[2] + size * 1.1];
                        const camera = {
                            eye,
                            target: center,
                            projection: { kind: 'orthographic' as const, verticalSize: size * 1.25 },
                        };
                        const image = clone.current().render({
                            camera,
                            width: 96,
                            height: 80,
                            passes: ['material'],
                            shade: { background: [236, 237, 241] },
                        });
                        frame = renderAnswer(image);
                        this.presetThumbnails.set(name, frame);
                    }
                    finally {
                        clone.close();
                    }
                }
                return { sessionId: this.sessionId, revision: this.project.revision, preset: name, frame };
            }
            case 'task.cancel':
                return { cancelled: false };
            default:
                throw new Error(`unknown_type: unknown message type \`${kind}\``);
        }
    }
}

let active: { session: WorkbenchSession; canvas: { width: number; height: number } } | null = null;

/**
 * Opens the desktop workbench window for a project.
 *
 * The main package keeps the only `Project` and its undo history in a
 * {@link WorkbenchSession}; the window only exchanges JSON requests. A second
 * open while a window is alive answers `{ opened: false }` and leaves the
 * current window and session untouched.
 */
export function openWorkbench(options: WorkbenchOpenOptions = {}): WorkbenchOpenResult {
    const mode = options.mode ?? 'editor';
    const contentDir = workbenchContentDir(options.contentDir, mode);
    let project: Project;
    let projectPath = options.projectPath;
    if (options.project instanceof Project) {
        project = options.project;
    }
    else if (typeof options.project === 'string') {
        project = Project.open(options.project);
    }
    else if (options.project instanceof ModelDocument) {
        project = Project.open(options.project.text);
    }
    else if (projectPath !== undefined) {
        const text = readFileSync(resolve(projectPath), 'utf8');
        projectPath = resolve(projectPath);
        project = Project.open(text);
    }
    else {
        project = Project.create();
    }
    const serial = ((globalThis as { __open3dWorkbenchSerial?: number }).__open3dWorkbenchSerial ?? 0) + 1;
    (globalThis as { __open3dWorkbenchSerial?: number }).__open3dWorkbenchSerial = serial;
    const sessionId = `workbench-${process.pid}-${serial}`;
    const projectSession = new WorkbenchSession(project, {
        sessionId,
        mode,
        ...(projectPath !== undefined ? { projectPath } : {}),
        ...(options.initial !== undefined ? { initial: options.initial } : {}),
    });
    const title = options.title ?? (mode === 'viewer' ? 'Open3D Viewer' : 'Open3D Editor');
    const result = desktop().openWindow({ contentDir, title, sessionId, revision: project.revision });
    if (result.opened) {
        active = { session: projectSession, canvas: { width: mode === 'viewer' ? 1280 : 1080, height: 760 } };
    }
    return result;
}

/**
 * Pumps one batch of window messages and answers every page request in order.
 *
 * Returns `false` once the window is gone. Requests are handled synchronously
 * by the active `WorkbenchSession`, so an old frame cannot overwrite a newer
 * revision: the page tags each render with its base revision and the session
 * refuses a revision it has moved past.
 */
export function pumpWorkbenchEvents(): boolean {
    const host = desktop();
    const requests = host.pumpWindowEvents();
    if (requests.length === 0 && !host.isWindowOpen()) {
        active = null;
        return false;
    }
    if (active === null) {
        for (const text of requests) {
            const request = parseRequest(text);
            host.postWindowMessage(JSON.stringify({ type: 'reply', id: request?.id ?? null, ok: false, error: { code: 'gui_not_ready', message: 'no workbench session is active' } }));
        }
        return host.isWindowOpen();
    }
    const session = active.session;
    let handoff: { project: Project; projectPath?: string; initial?: WorkbenchInitialView } | null = null;
    for (const text of requests) {
        const request = parseRequest(text);
        if (request === null) {
            host.postWindowMessage(JSON.stringify({ type: 'reply', id: null, ok: false, error: { code: 'invalid_json', message: 'the page message is not a JSON object' } }));
            continue;
        }
        const reply = session.handle(request);
        postReply(host, reply);
        const answer = reply as { ok?: unknown; data?: { toEditor?: unknown; initial?: WorkbenchInitialView } };
        if (answer.ok === true && answer.data?.toEditor === true) {
            handoff = {
                project: session.project,
                ...(session.openedPath === undefined ? {} : { projectPath: session.openedPath }),
                ...(answer.data.initial === undefined ? {} : { initial: answer.data.initial }),
            };
        }
    }
    if (handoff !== null) {
        closeWorkbench();
        try {
            openWorkbench({ ...handoff, mode: 'editor' });
        }
        catch (error) {
            console.error(`open-3d: could not open the editor (${error instanceof Error ? error.message : String(error)})`);
        }
    }
    return host.isWindowOpen();
}

/** Parses one page message; anything that is not a JSON object reads as null. */
function parseRequest(text: string): Record<string, unknown> | null {
    try {
        const value: unknown = JSON.parse(text);
        return value !== null && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : null;
    }
    catch {
        return null;
    }
}

/** The live session behind the window, or `undefined` when none is open. */
export function activeWorkbenchSession(): WorkbenchSession | undefined {
    return active?.session;
}

/** Closes the workbench window and releases its session. */
export function closeWorkbench(): void {
    active = null;
    if (desktopBinding !== null) desktopBinding.closeWindow();
}

/** Whether a workbench window is currently alive in this process. */
export function isWorkbenchOpen(): boolean {
    return desktopBinding !== null && desktopBinding.isWindowOpen();
}
