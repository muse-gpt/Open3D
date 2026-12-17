#!/usr/bin/env node
/**
 * Stages the viewer build into `@wae/open-3d/dist/gui-viewer`.
 *
 * The native host maps one directory to `https://app.local/`; the viewer keeps
 * its own directory so the editor page is never loaded for a read-only window.
 */
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const source = path.resolve(here, '..', 'dist', 'static');
const dest = path.resolve(here, '..', '..', 'open-3d', 'dist', 'gui-viewer');

const index = path.join(source, 'index.html');
if (!fs.existsSync(index)) {
    console.error(`open-3d-viewer-ui: ${index} is missing. Run \`vmz build . --profile static\` first.`);
    process.exit(1);
}

fs.rmSync(dest, { recursive: true, force: true });
fs.cpSync(source, dest, { recursive: true });
if (!fs.existsSync(path.join(dest, 'index.html'))) {
    console.error(`open-3d-viewer-ui: staging did not produce ${path.join(dest, 'index.html')}`);
    process.exit(1);
}
console.log(`open-3d-viewer-ui: staged ${source} -> ${dest}`);
