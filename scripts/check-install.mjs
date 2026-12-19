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
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));
const sdk = join(root, 'projects/open3d.ts/packages/open-3d');
const platform = join(root, 'projects/open3d.ts/platforms/open-3d-win32-x64');

const PROBE = `
import assert from 'node:assert/strict';
import { existsSync } from 'node:fs';
import { join } from 'node:path';
import { Project, WorkbenchSession, isWorkbenchOpen, native, workbenchContentDir } from '@wae/open-3d';

const guiDir = workbenchContentDir();
assert.ok(existsSync(join(guiDir, 'index.html')), 'the installed package ships its staged editor UI');
const viewerDir = workbenchContentDir(undefined, 'viewer');
assert.ok(existsSync(join(viewerDir, 'index.html')), 'the installed package ships its staged viewer UI');
assert.notEqual(guiDir, viewerDir, 'the two desktop entries keep separate pages');
assert.throws(() => workbenchContentDir('Z:/missing-open3d-ui'), /gui_missing/, 'a missing UI directory is refused');

const build = native.build();
assert.equal(typeof build.sourceRev, 'string', 'the addon answers its source revision');
assert.equal(build.profile === 'release' || build.profile === 'debug', true, 'the addon names its profile');
for (const name of ['openWindow', 'pumpWindowEvents', 'postWindowMessage', 'postWindowBinary', 'closeWindow', 'isWindowOpen']) {
    assert.equal(typeof native[name], 'function', \`the single addon exports \${name}\`);
}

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

const reader = new WorkbenchSession(reopened, { sessionId: 'probe-viewer', mode: 'viewer' });
const opened = reader.handle({ type: 'session.open', id: 1 });
assert.equal(opened.ok, true, 'the viewer opens the same project');
assert.equal(opened.data.mode, 'viewer', 'the viewer reports its mode');
assert.equal(opened.data.capabilities.readOnly, true, 'the viewer is read-only');
assert.deepEqual(opened.data.capabilities.editing, [], 'the viewer advertises no editing command');
const refused = reader.handle({ type: 'edit.commit', id: 2, baseRevision: revision, commands: [] });
assert.equal(refused.ok, false, 'the viewer refuses a write');
assert.equal(refused.error.code, 'read_only', 'the refusal names the read-only boundary');
assert.equal(reopened.revision, revision, 'a refused viewer write leaves the revision alone');
reopened.close();
assert.equal(isWorkbenchOpen(), false, 'headless SDK use opens no workbench window');

// A rigged, keyed crate from the installed copy: skeleton, blended weights, a
// shape key and one clip with a turn, a translation and a morph weight.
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
assert.equal(evaluated.objects[0].vertices.length, 8, 'the deformed crate answers a world vertex per cage corner');
const clipCamera = { eye: [0, 0, 5000], target: [0, 0, 0], projection: { kind: 'orthographic', verticalSize: 400 } };
const clipImage = rigged.render({ camera: clipCamera, width: 64, height: 64, passes: ['clay'], clip: { name: 'mix', frame: 2 } });
assert.ok(clipImage.coveredPixels > 0, 'a stored clip reaches the installed renderer');
const animated = rigged.exportGlb({ generator: 'open-3d-install-rig', fps: 24, clips: ['mix'] });
const animatedJson = JSON.parse(animated.subarray(20, 20 + animated.readUInt32LE(12)).toString('utf8'));
assert.equal(animatedJson.animations.length, 1, 'the stored clip exports as one animation');
assert.deepEqual(
    animatedJson.animations[0].channels.map((channel) => channel.target.path),
    ['rotation', 'translation', 'weights'],
    'joint turn, joint translation and shape key travel as channels',
);
const inputIndex = animatedJson.animations[0].samplers[0].input;
const inputAccessor = animatedJson.accessors[inputIndex];
assert.equal(inputAccessor.min.length, 1, 'time bounds are single-component scalars');
assert.equal(animatedJson.bufferViews[inputAccessor.bufferView].target, undefined, 'animation input has no buffer target');
console.log(\`installed probe: revision \${revision}, \${image.coveredPixels} pixels, \${glb.length} glb bytes, rig clip ok\`);

// The workbench session protocol from the installed package: open, edit one
// batch, undo it, and never touch a window.
const wsProject = Project.create();
wsProject.edit([{ kind: 'add-boxy', name: 'crate', size: [10, 10, 10] }]);
const ws = new WorkbenchSession(wsProject, { sessionId: 'probe' });
const wsInfo = ws.handle({ id: 1, sessionId: 'probe', type: 'session.open' });
assert.equal(wsInfo.ok, true, 'session.open answers from the installed package');
assert.equal(wsInfo.data.capabilities.readOnly, false, 'the session advertises editing');
const wsEdit = ws.handle({
    id: 2,
    sessionId: 'probe',
    type: 'edit.commit',
    baseRevision: 1,
    commands: [{ kind: 'add-boxy', name: 'lid', size: [4, 4, 4] }],
});
assert.equal(wsEdit.ok, true, 'edit.commit applies through the installed package');
assert.equal(wsEdit.data.revision, 2);
assert.equal(wsEdit.data.summary.counts.definitions, 2);
const wsUndo = ws.handle({ id: 3, sessionId: 'probe', type: 'edit.undo', baseRevision: 2 });
assert.equal(wsUndo.ok, true);
assert.equal(wsUndo.data.revision, 3);
assert.equal(wsUndo.data.summary.counts.definitions, 1, 'undo restores one definition under a newer revision');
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
let movedWorkspace = null;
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
    if (!existsSync(join(workspace, 'node_modules/@wae/open-3d/dist/gui/index.html'))) {
        throw new Error('the installed @wae/open-3d package is missing dist/gui/index.html');
    }
    if (!existsSync(join(workspace, 'node_modules/@wae/open-3d/dist/gui-viewer/index.html'))) {
        throw new Error('the installed @wae/open-3d package is missing dist/gui-viewer/index.html');
    }
    if (!existsSync(join(workspace, 'node_modules/@wae/open-3d-win32-x64/open-3d.win32-x64.node'))) {
        throw new Error('the installed platform package is missing open-3d.win32-x64.node');
    }
    if (existsSync(join(workspace, 'node_modules/@wae/open-3d-win32-x64/open-3d-desktop.win32-x64.node'))) {
        throw new Error('the installed platform package still ships a second desktop addon');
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
    // Node 22+ can run the TypeScript example directly: rebuild the whole
    // character from the installed tarballs, then move the installation to a
    // new directory and reopen, evaluate, render and export it offline.
    if (Number(process.versions.node.split('.')[0]) >= 22) {
        const character = join(workspace, 'character');
        mkdirSync(character, { recursive: true });
        const example = join(root, 'projects/open3d.ts/examples/05-character');
        copyFileSync(join(example, 'regression.ts'), join(character, 'regression.ts'));
        copyFileSync(join(example, 'index.ts'), join(character, 'index.ts'));
        copyFileSync(join(example, 'moontide.model.ts'), join(character, 'moontide.model.ts'));
        const showcase = spawnSync(process.execPath, ['--experimental-strip-types', 'index.ts', join(workspace,'moontide')], {
            cwd: character, encoding: 'utf8', env: environment, shell: false,
        });
        if (showcase.status !== 0) throw new Error(showcase.stderr);
        const model = readFileSync(join(workspace, 'moontide', 'character-blockout.glb'));
        const scene = JSON.parse(model.subarray(20,20+model.readUInt32LE(12)).toString('utf8'));
        if (!(scene.skins.length > 100 && scene.animations.length === 2)) throw new Error('Missing Moontide rig or clips');
        copyFileSync(join(example, 'character-blockout.model.ts'), join(character, 'character-blockout.model.ts'));
        const outDir = join(workspace, 'character-out');
        const built = spawnSync(process.execPath, ['--experimental-strip-types', 'regression.ts', outDir], {
            cwd: character,
            encoding: 'utf8',
            env: environment,
            shell: false,
        });
        if (built.status !== 0) {
            throw new Error(`the installed character example failed\n${built.stdout}\n${built.stderr}`);
        }
        const glb = readFileSync(join(outDir, 'character-blockout.glb'));
        const header = JSON.parse(glb.subarray(20, 20 + glb.readUInt32LE(12)).toString('utf8'));
        if (header.nodes.length !== 84 || header.skins.length !== 53 || header.animations?.length !== 2) {
            throw new Error(`the installed character export changed shape: ${header.nodes.length} nodes, ${header.skins?.length} skins`);
        }
        movedWorkspace = `${workspace}-moved`;
        renameSync(workspace, movedWorkspace);
        writeFileSync(
            join(movedWorkspace, 'reopen.mjs'),
            `
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { Project } from '@wae/open-3d';

const saved = readFileSync('character-out/character-blockout.json', 'utf8');
assert.ok(!saved.includes(${JSON.stringify(movedWorkspace)}), 'the saved document names no install path');
const project = Project.open(saved);
const document = project.current();
assert.equal(document.summary().counts.visibleObjects, 53, 'the moved install reopens the whole character');
assert.equal(document.summary().counts.joints, 31, 'the moved install keeps the rig');
const evaluated = document.evaluate({ clip: { name: 'hop', frame: 12 }, fps: 24 });
assert.equal(evaluated.joints.length, 31);
assert.equal(evaluated.objects.filter((object) => object.vertices !== undefined).length, 53);
const image = document.render({
    camera: { eye: [0, 980, 5000], target: [0, 980, 0], projection: { kind: 'orthographic', verticalSize: 2000 } },
    width: 128,
    height: 128,
    passes: ['clay'],
    clip: { name: 'wave', frame: 6 },
});
assert.ok(image.coveredPixels > 0, 'the moved install still renders a stored clip');
const glb = document.exportGlb({ clips: ['wave', 'hop'], fps: 24 });
assert.equal(glb.subarray(0, 4).toString('ascii'), 'glTF');
project.close();
console.log('moved install: ' + evaluated.objects.length + ' objects, ' + image.coveredPixels + ' pixels, ' + glb.length + ' glb bytes');
`,
        );
        const reopened = spawnSync(process.execPath, ['reopen.mjs'], {
            cwd: movedWorkspace,
            encoding: 'utf8',
            env: environment,
            shell: false,
        });
        if (reopened.status !== 0) {
            throw new Error(`the moved install failed to reopen\n${reopened.stdout}\n${reopened.stderr}`);
        }
        process.stdout.write(reopened.stdout);
        console.log(`installed character rebuilt and moved to ${movedWorkspace}`);
    }
    console.log(`install acceptance passed in ${movedWorkspace ?? workspace}`);
}
finally {
    for (const directory of [workspace, movedWorkspace]) {
        if (!directory || !existsSync(directory)) continue;
        const insideTemp = directory.startsWith(tmpdir()) && directory.includes('open-3d-install-');
        if (process.env.OPEN3D_CHECK_KEEP || !insideTemp) {
            console.log(`kept ${directory}`);
        }
        else {
            rmSync(directory, { recursive: true, force: true });
        }
    }
}
