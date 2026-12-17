/**
 * Workbench host adapter: starts the optional desktop window through the
 * native binding and pumps its message loop.
 *
 * Importing this module never opens a window; only an explicit call to
 * {@link openWorkbench} does, so SDK users and the examples stay headless.
 */
import { existsSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { ModelDocument } from './document.js';
import { native } from './native.js';
import type { Project } from './project.js';

/** What the workbench opens on: a project, document or saved text. */
export interface WorkbenchOpenOptions {
    readonly project?: Project | ModelDocument | string;
    readonly title?: string;
    /** Explicit staged static UI directory; defaults to env then `dist/gui`. */
    readonly contentDir?: string;
}

/** The native host's answer to one open request. */
export interface WorkbenchOpenResult {
    readonly opened: boolean;
    readonly reason?: string;
    readonly title?: string;
    readonly sessionId?: string;
}

/**
 * Locates the staged VMZ workbench build.
 *
 * Explicit argument wins over `OPEN3D_GUI`, then the `dist/gui` shipped next to
 * this module. A missing build is reported with the paths tried, never replaced
 * by a development server or an empty page.
 */
export function workbenchContentDir(explicit?: string): string {
    const require = (directory: string, source: string): string => {
        const resolved = resolve(directory);
        if (!existsSync(join(resolved, 'index.html'))) {
            throw new Error(`gui_missing: ${source} points at ${resolved}, which has no index.html. Build the UI with \`pnpm run build:ui\` or pass a valid \`contentDir\`.`);
        }
        return resolved;
    };
    if (explicit !== undefined) return require(explicit, 'the explicit contentDir');
    const configured = process.env.OPEN3D_GUI;
    if (configured) return require(configured, 'OPEN3D_GUI');
    const here = dirname(fileURLToPath(import.meta.url));
    return require(resolve(here, 'gui'), 'the shipped workbench UI');
}

let sessionSerial = 0;

/**
 * Opens the desktop workbench window for a project.
 *
 * The project text is copied into the session at open time; the returned
 * session id lets later requests be rejected once a newer session replaces it.
 * A second open while a window is alive answers `{ opened: false }` and leaves
 * the current window untouched.
 */
export function openWorkbench(options: WorkbenchOpenOptions = {}): WorkbenchOpenResult {
    const contentDir = workbenchContentDir(options.contentDir);
    let project: string;
    if (options.project === undefined) {
        project = ModelDocument.create().text;
    }
    else if (typeof options.project === 'string') {
        project = ModelDocument.open(options.project).text;
    }
    else if (options.project instanceof ModelDocument) {
        project = options.project.text;
    }
    else {
        project = options.project.current().text;
    }
    sessionSerial += 1;
    const sessionId = `workbench-${process.pid}-${sessionSerial}`;
    const title = options.title ?? 'Open3D Workbench';
    const raw = native.openGui(JSON.stringify({ contentDir, title, project, sessionId }));
    return JSON.parse(raw) as WorkbenchOpenResult;
}

/** Pumps one batch of window messages; `false` once the window has closed. */
export function pumpWorkbenchEvents(): boolean {
    return native.pumpEvents();
}

/** Closes the workbench window and releases its session. */
export function closeWorkbench(): void {
    native.closeGui();
}

/** Whether a workbench window is currently alive in this process. */
export function isWorkbenchOpen(): boolean {
    return native.isGuiOpen();
}
