#!/usr/bin/env node
/**
 * Desktop launcher for the two Open3D entries.
 *
 * `open-3d viewer [file]` is the read-only viewer; `open-3d editor [project]`
 * is the full editor. Both only open a window for a saved project document and
 * pump its message loop; SDK imports, Project creation and the examples never
 * call this entry. The old `gui` command is gone on purpose: it exits with a
 * usage error before any project or window is touched.
 */
import { existsSync, readFileSync } from 'node:fs';
import { basename, resolve } from 'node:path';
import { closeWorkbench, openWorkbench, pumpWorkbenchEvents } from './gui.js';
import type { WorkbenchMode } from './gui.js';
import { importAsset } from './import.js';
import type { ImportFormat } from './import.js';
import type { Project } from './project.js';

const USAGE = `usage:
  open-3d viewer [project.json|asset.glb|asset.gltf|asset.obj|asset.stl|asset.mqo|asset.pmx|asset.pmd|asset.fbx] [--content-dir dir] [--title text]
  open-3d editor [project.json] [--content-dir dir] [--title text]`;

const args = process.argv.slice(2);
const command = args[0];
if (command === 'gui') {
    console.error('open-3d: `gui` was removed. Use `open-3d editor [project.json]` to edit or `open-3d viewer [project.json]` to look.');
    process.exit(2);
}
if (command !== 'viewer' && command !== 'editor') {
    console.error(USAGE);
    process.exit(2);
}
const mode: WorkbenchMode = command;
let projectPath: string | undefined;
let contentDir: string | undefined;
let title: string | undefined;
for (let index = 1; index < args.length; index += 1) {
    const argument = args[index]!;
    if (argument === '--content-dir') {
        contentDir = args[index + 1];
        index += 1;
    }
    else if (argument === '--title') {
        title = args[index + 1];
        index += 1;
    }
    else if (argument.startsWith('--')) {
        console.error(`open-3d: unknown option ${argument}`);
        process.exit(2);
    }
    else if (projectPath === undefined) {
        projectPath = argument;
    }
    else {
        console.error(`open-3d: unexpected argument ${argument}`);
        process.exit(2);
    }
}
let importedProject: Project | undefined;
if (projectPath !== undefined) {
    const resolved = resolve(projectPath);
    if (!existsSync(resolved)) {
        console.error(`open-3d: ${resolved} does not exist`);
        process.exit(1);
    }
    const lower = resolved.toLowerCase();
    if (lower.endsWith('.json')) {
        projectPath = resolved;
    }
    const assetFormats: Record<string, string> = {
        '.glb': 'glb',
        '.gltf': 'gltf',
        '.obj': 'obj',
        '.stl': 'stl',
        '.mqo': 'mqo',
        '.pmx': 'pmx',
        '.pmd': 'pmd',
        '.fbx': 'fbx',
        '.vrm': 'vrm',
        '.vmd': 'vmd',
        '.vpd': 'vpd',
    };
    const assetExtension = Object.keys(assetFormats).find((extension) => lower.endsWith(extension));
    if (assetExtension !== undefined) {
        if (mode !== 'viewer') {
            console.error(`open-3d: ${resolved} is a source asset, not an editable project. Import it through the SDK, or view it with \`open-3d viewer\`.`);
            process.exit(1);
        }
        const format = assetFormats[assetExtension]! as ImportFormat;
        try {
            const { project, report } = await importAsset({ format, source: new Uint8Array(readFileSync(resolved)), sourcePath: resolved });
            importedProject = project;
            title ??= `${basename(resolved)} — ${report.definitions} definition${report.definitions === 1 ? '' : 's'}, ${report.objects} placement${report.objects === 1 ? '' : 's'}`;
        }
        catch (error) {
            console.error(error instanceof Error ? error.message : String(error));
            process.exit(1);
        }
        projectPath = undefined;
    }
    else {
        console.error(`open-3d: ${resolved} is not a project or a supported asset (expected .json, .glb, .gltf, .obj, .stl, .mqo, .pmx, .pmd, .fbx, .vrm, .vmd or .vpd).`);
        process.exit(1);
    }
}
let opened;
try {
    opened = openWorkbench({
        mode,
        ...(importedProject === undefined ? {} : { project: importedProject }),
        ...(projectPath === undefined ? {} : { projectPath }),
        ...(contentDir === undefined ? {} : { contentDir }),
        ...(title === undefined ? {} : { title }),
    });
}
catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exit(1);
}
if (!opened.opened) {
    console.error(`open-3d: ${mode} already open (${opened.reason ?? 'unknown'})`);
    process.exit(1);
}
console.log(`open-3d: ${mode} ${opened.title ?? ''} [${opened.sessionId ?? 'session'}]`);
const timer = setInterval(() => {
    if (!pumpWorkbenchEvents()) {
        clearInterval(timer);
        process.exit(0);
    }
}, 16);
process.on('SIGINT', () => {
    closeWorkbench();
    process.exit(0);
});
