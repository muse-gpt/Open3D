/**
 * Verifies that the built addon, the checkout and the locked geometry revision
 * describe the same build. Prints one machine-readable manifest line.
 *
 * Usage: node scripts/verify-build-identity.mjs [--release]
 */
import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));
const host = `${process.platform}-${process.arch}`;
const addon = join(root, 'projects/open3d.ts/platforms', `open-3d-${host}`, `open-3d.${host}.node`);
if (!existsSync(addon)) {
    console.error(`missing native addon ${addon}; run pnpm run build:napi first`);
    process.exit(1);
}

function git(args) {
    const answer = spawnSync('git', args, { cwd: root, encoding: 'utf8' });
    if (answer.status !== 0) return undefined;
    return answer.stdout.trim();
}

const head = git(['rev-parse', 'HEAD']);
const dirty = (git(['status', '--porcelain']) ?? '').length > 0;
const manifest = readFileSync(join(root, 'Cargo.toml'), 'utf8');
const geometry = manifest.match(/^geometry\s*=.*rev\s*=\s*"([^"]+)"/m)?.[1];
const moduleSha256 = createHash('sha256').update(readFileSync(addon)).digest('hex');

const sdk = await import(pathToFileURL(join(root, 'projects/open3d.ts/packages/open-3d/dist/index.js')).href);
const info = sdk.build();
const problems = [];
if (head && info.sourceRev !== head) {
    problems.push(`source revision ${info.sourceRev} does not match checkout ${head}; rebuild the native addon`);
}
if (geometry && info.geometryRev !== geometry) {
    problems.push(`geometry pin ${info.geometryRev} does not match workspace ${geometry}; rebuild the native addon`);
}
if (info.dirty !== dirty) {
    problems.push(`dirty flag ${info.dirty} does not match checkout ${dirty}; rebuild the native addon`);
}
if (process.argv.includes('--release')) {
    if (info.profile !== 'release') problems.push(`expected release profile, got ${info.profile}`);
    if (info.gpuD3d12 !== true) problems.push('expected the D3D12 GPU channel to be enabled');
}

console.log(JSON.stringify({
    version: info.version,
    sourceRev: info.sourceRev,
    dirty: info.dirty,
    geometryRev: info.geometryRev,
    profile: info.profile,
    gpuD3d12: info.gpuD3d12,
    moduleSha256,
}, null, 2));

if (problems.length > 0) {
    for (const problem of problems) console.error(`build identity: ${problem}`);
    process.exit(1);
}