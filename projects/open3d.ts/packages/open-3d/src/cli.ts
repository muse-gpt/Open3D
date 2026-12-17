#!/usr/bin/env node
/**
 * Desktop launcher for the Open3D workbench.
 *
 * Only opens a window for a saved project document and pumps its message loop;
 * SDK imports, Project creation and the examples never call this entry.
 */
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { closeWorkbench, openWorkbench, pumpWorkbenchEvents } from './gui.js';

const args = process.argv.slice(2);
const command = args[0];
if (command !== 'gui') {
    console.error('usage: open-3d gui [project.json] [--content-dir dir] [--title text]');
    process.exit(2);
}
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
let opened;
try {
    const project = projectPath === undefined ? undefined : readFileSync(resolve(projectPath), 'utf8');
    opened = openWorkbench({ project, contentDir, title: title ?? (projectPath === undefined ? 'Open3D Workbench' : `Open3D — ${projectPath}`) });
}
catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exit(1);
}
if (!opened.opened) {
    console.error(`open-3d: workbench already open (${opened.reason ?? 'unknown'})`);
    process.exit(1);
}
console.log(`open-3d: workbench ${opened.title ?? ''} [${opened.sessionId ?? 'session'}]`);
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
