/**
 * Packs the published packages, installs them into an empty directory and runs
 * the modelling chain from the installed copy.
 *
 * A workspace build proves the source; this proves the tarballs. The two
 * packages are packed with pnpm, so `workspace:*` becomes a real version, then
 * npm installs them into a temporary project and a probe imports `Project`
 * from `node_modules` with no path override, renders one crate and writes a
 * GLB. Set `OPEN3D_CHECK_KEEP=1` to keep the temporary directory for triage.
 */
import { spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));
const sdk = join(root, 'projects/open3d.ts/packages/open-3d');
const platform = join(root, 'projects/open3d.ts/platforms/open-3d-win32-x64');

const PROBE = `
import assert from 'node:assert/strict';
import { Project, native } from '@wae/open-3d';

const build = native.build();
assert.equal(typeof build.sourceRev, 'string', 'the addon answers its source revision');
assert.equal(build.profile === 'release' || build.profile === 'debug', true, 'the addon names its profile');

const project = Project.create();
const { revision } = project.edit([
    { kind: 'add-boxy', name: 'crate', size: [100, 100, 100] },
    { kind: 'place', name: 'crate-a', definition: 0 },
]);
assert.ok(revision > 0, 'an accepted batch claims a revision');

const image = project.render({
    camera: { eye: [0, 0, 5000], target: [0, 0, 0], projection: { kind: 'orthographic', verticalSize: 2000 } },
    width: 64,
    height: 64,
    passes: ['clay'],
});
assert.ok(image.coveredPixels > 0, 'the crate reaches the picture');
assert.equal(image.png('clay').subarray(1, 4).toString('ascii'), 'PNG', 'a pass is a PNG');

const glb = project.current().exportGlb({ generator: 'open-3d-install-probe' });
assert.equal(glb.subarray(0, 4).toString('ascii'), 'glTF', 'the file is binary glTF');
assert.equal(glb.readUInt32LE(4), 2, 'the file speaks glTF two');
assert.equal(glb.readUInt32LE(8), glb.length, 'the header length matches the bytes');
const json = JSON.parse(glb.subarray(20, 20 + glb.readUInt32LE(12)).toString('utf8'));
assert.equal(json.meshes.length, 1, 'one crate is one mesh');
assert.equal(json.nodes.length, 1, 'one placement is one node');
assert.equal(json.asset.generator, 'open-3d-install-probe', 'the generator survives the call');

const reopened = Project.open(project.current().text);
assert.equal(reopened.revision, revision, 'a saved document reopens at its revision');
reopened.close();
console.log(\`installed probe: revision \${revision}, \${image.coveredPixels} pixels, \${glb.length} glb bytes\`);
`;

function run(command, args, cwd) {
    // A Windows package manager is a `.cmd` shim, so it needs the command
    // processor. Passing one joined line keeps the arguments a plain array.
    const line = [command, ...args.map((arg) => (arg.includes(' ') ? JSON.stringify(arg) : arg))].join(' ');
    const answer = process.platform === 'win32'
        ? spawnSync(process.env.ComSpec ?? 'cmd.exe', ['/d', '/s', '/c', line], { cwd, encoding: 'utf8' })
        : spawnSync(command, args, { cwd, encoding: 'utf8' });
    if (answer.error) throw answer.error;
    if (answer.status !== 0) {
        throw new Error(`${line} failed in ${cwd}\n${answer.stdout}\n${answer.stderr}`);
    }
    return answer.stdout;
}

function tarballs(directory) {
    return readdirSync(directory).filter((name) => name.endsWith('.tgz')).sort();
}

function pack(name, destination, before) {
    run('pnpm', ['--filter', name, 'pack', '--pack-destination', destination], root);
    const added = tarballs(destination).filter((file) => !before.includes(file));
    if (added.length !== 1) {
        throw new Error(`packing ${name} produced ${added.length} tarballs`);
    }
    return join(destination, added[0]);
}

if (!existsSync(join(sdk, 'dist/index.js'))) {
    console.error('missing projects/open3d.ts/packages/open-3d/dist, run `pnpm run build` first');
    process.exit(1);
}
if (!existsSync(join(platform, 'open-3d.win32-x64.node'))) {
    console.error('missing projects/open3d.ts/platforms/open-3d-win32-x64/open-3d.win32-x64.node, run `pnpm run build:napi` first');
    process.exit(1);
}

const workspace = mkdtempSync(join(tmpdir(), 'open-3d-install-'));
try {
    const sdkTarball = pack('@wae/open-3d', workspace, []);
    const platformTarball = pack('@wae/open-3d-win32-x64', workspace, tarballs(workspace));
    const file = (path) => 'file:' + path.replaceAll('\\', '/');

    writeFileSync(
        join(workspace, 'package.json'),
        JSON.stringify(
            {
                name: 'open-3d-install-probe',
                private: true,
                type: 'module',
                dependencies: {
                    '@wae/open-3d': file(sdkTarball),
                    '@wae/open-3d-win32-x64': file(platformTarball),
                },
            },
            null,
            4,
        ) + '\n',
    );
    writeFileSync(join(workspace, 'probe.mjs'), PROBE);

    run('npm', ['install', '--ignore-scripts', '--no-audit', '--no-fund', '--no-package-lock'], workspace);

    const installed = JSON.parse(readFileSync(join(workspace, 'node_modules/@wae/open-3d/package.json'), 'utf8'));
    if (installed.optionalDependencies?.['@wae/open-3d-win32-x64'] !== '0.0.1') {
        throw new Error(`the packed manifest still names \`${installed.optionalDependencies?.['@wae/open-3d-win32-x64']}\``);
    }

    // The probe imports the installed package, so a path override would hide a
    // packaging fault instead of reporting it.
    const environment = { ...process.env };
    delete environment.OPEN3D_NATIVE;
    const answer = spawnSync(process.execPath, ['probe.mjs'], {
        cwd: workspace,
        encoding: 'utf8',
        env: environment,
        shell: false,
    });
    if (answer.status !== 0) {
        throw new Error(`the installed probe failed\n${answer.stdout}\n${answer.stderr}`);
    }
    process.stdout.write(answer.stdout);
    console.log(`install acceptance passed in ${workspace}`);
}
finally {
    const insideTemp = workspace.startsWith(tmpdir()) && workspace.includes('open-3d-install-');
    if (process.env.OPEN3D_CHECK_KEEP || !insideTemp) {
        console.log(`kept ${workspace}`);
    }
    else {
        rmSync(workspace, { recursive: true, force: true });
    }
}
