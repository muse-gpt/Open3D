/**
 * Packs the published packages, installs them into an empty directory and runs
 * the modelling and rigging chain from the installed copy.
 *
 * Set `OPEN3D_CHECK_KEEP=1` to keep the temporary directory for triage.
 */
import { spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdtempSync, readFileSync, readdirSync, renameSync, rmSync, unlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));
const sdk = join(root, 'projects/open3d.ts/packages/open-3d');
const hostPlatform = `${process.platform}-${process.arch}`;
const platformName = `@wae/open-3d-${hostPlatform}`;
const platform = join(root, 'projects/open3d.ts/platforms', `open-3d-${hostPlatform}`);

const PROBE = `
import assert from 'node:assert/strict';
import { writeFileSync } from 'node:fs';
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

const reopened = Project.open(project.current().text);
assert.equal(reopened.revision, revision, 'a saved document reopens at its revision');
reopened.close();

const rigProject = Project.create();
const base = rigProject.edit([
    { kind: 'add-boxy', name: 'arm', size: [100, 100, 100] },
    { kind: 'place', name: 'arm', definition: 0 },
    {
        kind: 'skeleton-set',
        joints: [
            { name: 'root', head: [0, 0, 0], tail: [0, 50, 0], up: [0, 0, 1] },
            { name: 'tip', parent: 'root', head: [0, 50, 0], tail: [0, 100, 0], up: [0, 0, 1] },
        ],
    },
]).document;
const ids = base.vertices(0).map((vertex) => vertex.id);
const rigged = base.edit([
    {
        kind: 'set-weights',
        definition: 0,
        weights: ids.map((vertex) => ({
            vertex,
            influences: [{ joint: 0, weight: 0.75 }, { joint: 1, weight: 0.25 }],
        })),
    },
    {
        kind: 'morph-add',
        definition: 0,
        morph: { name: 'puff', weight: 0, offsets: ids.slice(0, 2).map((vertex) => ({ vertex, offset: [0, 10, 0] })) },
    },
    {
        kind: 'clip-add',
        clip: {
            name: 'mix',
            length: 4,
            loopMode: 'once',
            tracks: [{ joint: 'root', keys: [{ at: 0, axis: [0, 0, 1], degrees: 0 }, { at: 4, axis: [0, 0, 1], degrees: 90 }] }],
            translations: [{ joint: 'root', keys: [{ at: 0, offset: [0, 0, 0] }, { at: 4, offset: [0, 0, 40] }] }],
            morphs: [{ definition: 0, morph: 'puff', keys: [{ at: 0, weight: 0 }, { at: 4, weight: 1 }] }],
        },
    },
]).document;
const evaluated = rigged.evaluate({ clip: { name: 'mix', frame: 2 }, fps: 24 });
assert.equal(evaluated.joints.length, 2, 'the evaluation answers every joint');
assert.ok(Math.abs(evaluated.morphs[0].weight - 0.5) < 1e-4, 'the clip drives the shape key');
assert.ok(Math.abs(evaluated.joints[0].translation[2] - 20) < 1e-3, 'the clip lifts the root 20 mm at frame two');
const animated = rigged.exportGlb({ generator: 'open-3d-install-rig', fps: 24, clips: ['mix'] });
const animatedJson = JSON.parse(animated.subarray(20, 20 + animated.readUInt32LE(12)).toString('utf8'));
assert.equal(animatedJson.animations.length, 1, 'the stored clip exports as one animation');
assert.deepEqual(
    animatedJson.animations[0].channels.map((channel) => channel.target.path),
    ['rotation', 'translation', 'weights'],
    'joint turn, joint translation and shape key travel as channels',
);
writeFileSync('saved-project.json', rigged.text, 'utf8');
console.log('installed probe: crate render, rig clip and GLB export ok');
`;

const REOPEN = `
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { Project } from '@wae/open-3d';

const project = Project.open(readFileSync('saved-project.json', 'utf8'));
const document = project.current();
const evaluated = document.evaluate({ clip: { name: 'mix', frame: 2 }, fps: 24 });
assert.equal(evaluated.joints.length, 2);
assert.ok(Math.abs(evaluated.joints[0].translation[2] - 20) < 1e-3);
const glb = document.exportGlb({ clips: ['mix'], fps: 24 });
assert.equal(glb.subarray(0, 4).toString('ascii'), 'glTF');
project.close();
console.log('moved install: saved project reopened and exported');
`;

function run(command, args, cwd) {
    const answer = spawnSync(command, args, { cwd, encoding: 'utf8', shell: true });
    if (answer.error) throw answer.error;
    if (answer.status !== 0) {
        throw new Error(`${command} ${args.join(' ')} failed in ${cwd}\n${answer.stdout}\n${answer.stderr}`);
    }
    return answer.stdout;
}

function tarballs(directory) {
    return readdirSync(directory).filter((name) => name.endsWith('.tgz')).sort();
}

function moveFile(from, to) {
    try {
        renameSync(from, to);
    } catch (error) {
        if (error?.code !== 'EXDEV') throw error;
        copyFileSync(from, to);
        unlinkSync(from);
    }
}

function pack(name, pkgDir, destination) {
    const before = tarballs(pkgDir);
    run('pnpm', ['--filter', name, 'pack'], pkgDir);
    const added = tarballs(pkgDir).filter((file) => !before.includes(file));
    if (added.length !== 1) throw new Error(`packing ${name} produced ${added.length} tarballs`);
    const target = join(destination, added[0]);
    moveFile(join(pkgDir, added[0]), target);
    return target;
}

if (!existsSync(join(sdk, 'dist/index.js'))) {
    console.error('missing projects/open3d.ts/packages/open-3d/dist, run `pnpm run build:ts` first');
    process.exit(1);
}
if (!existsSync(join(platform, `open-3d.${hostPlatform}.node`))) {
    console.error('missing platform native addon, run `pnpm run build:napi` first');
    process.exit(1);
}

const workspace = mkdtempSync(join(tmpdir(), 'open-3d-install-'));
let movedWorkspace = null;
try {
    const sdkTarball = pack('@wae/open-3d', sdk, workspace);
    const platformTarball = pack(platformName, platform, workspace);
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
                    [platformName]: file(platformTarball),
                },
            },
            null,
            4,
        ) + '\n',
        'utf8',
    );
    writeFileSync(join(workspace, 'probe.mjs'), PROBE, 'utf8');

    run('npm', ['install', '--ignore-scripts', '--no-audit', '--no-fund', '--no-package-lock', '--omit=optional'], workspace);

    const installed = JSON.parse(readFileSync(join(workspace, 'node_modules/@wae/open-3d/package.json'), 'utf8'));
    const platformTargets = ['darwin-arm64', 'darwin-x64', 'linux-arm64', 'linux-x64', 'win32-x64'];
    for (const target of platformTargets) {
        if (installed.optionalDependencies?.[`@wae/open-3d-${target}`] !== installed.version) {
            throw new Error(`unexpected packed manifest dependencies: ${JSON.stringify(installed.optionalDependencies)}`);
        }
    }
    if (installed.bin) throw new Error('the published library package still declares a CLI bin');
    const installedBinary = join(workspace, 'node_modules', platformName, `open-3d.${hostPlatform}.node`);
    if (!existsSync(installedBinary)) {
        throw new Error(`the installed platform package is missing open-3d.${hostPlatform}.node`);
    }

    const environment = { ...process.env };
    delete environment.OPEN3D_NATIVE;
    const answer = spawnSync(process.execPath, ['probe.mjs'], { cwd: workspace, encoding: 'utf8', env: environment, shell: false });
    if (answer.status !== 0) throw new Error(`the installed probe failed\n${answer.stdout}\n${answer.stderr}`);
    process.stdout.write(answer.stdout);

    movedWorkspace = `${workspace}-moved`;
    renameSync(workspace, movedWorkspace);
    writeFileSync(join(movedWorkspace, 'reopen.mjs'), REOPEN, 'utf8');
    const reopened = spawnSync(process.execPath, ['reopen.mjs'], { cwd: movedWorkspace, encoding: 'utf8', env: environment, shell: false });
    if (reopened.status !== 0) throw new Error(`the moved install failed to reopen\n${reopened.stdout}\n${reopened.stderr}`);
    process.stdout.write(reopened.stdout);
    console.log('install check passed');
}
finally {
    for (const directory of [workspace, movedWorkspace]) {
        if (!directory || !existsSync(directory)) continue;
        const insideTemp = directory.startsWith(tmpdir()) && directory.includes('open-3d-install-');
        if (process.env.OPEN3D_CHECK_KEEP || !insideTemp) {
            console.log(`kept ${directory}`);
        } else {
            rmSync(directory, { recursive: true, force: true });
        }
    }
}
