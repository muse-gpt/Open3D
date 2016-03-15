/**
 * Runs the document contract suite against a debug build of the native addon.
 * The PNG Paeth regression only aborts in debug builds, so CI loads
 * `target/debug/open3d_napi.dll` as a `.node` module and records which file
 * and geometry revision actually answered.
 */
import { spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));
const targetDir = process.env.CARGO_TARGET_DIR ? resolve(process.env.CARGO_TARGET_DIR) : join(root, 'target');
const source = join(targetDir, 'debug/open3d_napi.dll');
if (!existsSync(source)) {
    console.error('missing target/debug/open3d_napi.dll, run `cargo build --locked -p open3d-napi` first');
    process.exit(1);
}

const directory = mkdtempSync(join(tmpdir(), 'open3d-debug-native-'));
const addon = join(directory, 'open3d-debug.node');
try {
    copyFileSync(source, addon);
    const environment = { ...process.env, OPEN3D_NATIVE: addon };
    const sdk = pathToFileURL(join(root, 'projects/open3d.ts/packages/open-3d/dist/index.js')).href;
    const probe = spawnSync(
        process.execPath,
        ['--input-type=module', '-e', `import(${JSON.stringify(sdk)}).then(({ build }) => console.log(JSON.stringify(build())));`],
        { encoding: 'utf8', env: environment, shell: false },
    );
    if (probe.error) throw probe.error;
    if (probe.status !== 0) {
        process.stdout.write(probe.stdout ?? '');
        process.stderr.write(probe.stderr ?? '');
        process.exit(probe.status ?? 1);
    }
    const info = JSON.parse(probe.stdout.trim().split('\n').at(-1));
    console.log(`debug native module ${addon} profile=${info.profile} source=${info.sourceRev} geometry=${info.geometryRev}`);
    if (info.profile !== 'debug') {
        console.error(`expected a debug addon at ${source}, got profile ${info.profile}`);
        process.exit(1);
    }
    const answer = spawnSync(process.execPath, ['--test', 'test/document.test.mjs'], {
        cwd: join(root, 'projects/open3d.ts/packages/open-3d'),
        encoding: 'utf8',
        env: environment,
        shell: false,
    });
    process.stdout.write(answer.stdout ?? '');
    process.stderr.write(answer.stderr ?? '');
    if (answer.error) throw answer.error;
    if (answer.status !== 0) process.exit(answer.status ?? 1);
    console.log(`debug native smoke passed with ${addon}`);
}
finally {
    if (!process.env.OPEN3D_DEBUG_KEEP) {
        try {
            rmSync(directory, { recursive: true, force: true });
        }
        catch {
            console.warn(`could not remove ${directory}`);
        }
    }
}
