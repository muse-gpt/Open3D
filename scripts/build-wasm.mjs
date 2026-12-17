#!/usr/bin/env node
/**
 * Builds the browser WebAssembly module and stages it twice:
 *
 * - `platforms/open-3d-unknown-wasm32/lib` ships with the npm package;
 * - `sites/homepage/public/wasm` is what the VMZ homepage fetches.
 *
 * The crate is a pure export over `open3d`; no window, file-system or Node-API
 * code participates in this build.
 */
import { execSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, rmSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const crate = join(root, 'projects/open3d.rs/exports/open3d-wasm');
const artifacts = ['open3d_wasm.js', 'open3d_wasm_bg.wasm', 'open3d_wasm.d.ts', 'open3d_wasm_bg.wasm.d.ts'];
const targets = [
    join(root, 'projects/open3d.ts/platforms/open-3d-unknown-wasm32/lib'),
    join(root, 'projects/open3d.ts/sites/homepage/public/wasm'),
];

rmSync(join(crate, 'pkg-web'), { recursive: true, force: true });
execSync('wasm-pack build --mode no-install --target web --release --out-dir pkg-web --out-name open3d_wasm', {
    cwd: crate,
    stdio: 'inherit',
    shell: true,
});

for (const name of artifacts) {
    const source = join(crate, 'pkg-web', name);
    if (!existsSync(source)) throw new Error(`wasm-pack did not produce ${source}`);
}

for (const target of targets) {
    rmSync(target, { recursive: true, force: true });
    mkdirSync(target, { recursive: true });
    for (const name of artifacts) {
        copyFileSync(join(crate, 'pkg-web', name), join(target, name));
    }
    console.log(`open3d-wasm: staged ${target}`);
}
