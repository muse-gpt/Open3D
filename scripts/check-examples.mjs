/**
 * Strict-typechecks the examples and runs every one of them end to end.
 *
 * Running under Node's type stripping proves execution only; this gate also
 * runs the TypeScript compiler in strict mode against the built package
 * declarations, then checks each output directory: a report manifest exists,
 * every recorded render is a non-empty PNG with a revision and camera, the
 * pixel-difference evidence is positive where reported, the saved project
 * reopens at the recorded revision and no example is skipped.
 *
 * Set `OPEN3D_EXAMPLES_KEEP=1` to keep the output tree for triage.
 */
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));
const examplesRoot = join(root, 'projects/open3d.ts/examples');
const sdk = join(root, 'projects/open3d.ts/packages/open-3d');

const REGRESSION = [
    { directory: '01-hinge', name: '01-hinge', saved: 'hinge.json', objects: 3 },
    { directory: '02-elbow', name: '02-elbow', saved: 'elbow.json', objects: 2 },
    { directory: '03-expression', name: '03-expression', saved: 'expression.json', objects: 6 },
    { directory: '04-wing-tail', name: '04-wing-tail', saved: 'wing-tail.json', objects: 17 },
    { directory: '05-character', name: '05-character', saved: 'character-blockout.json', objects: 53 },
    { directory: '08-anime-studio', name: '08-anime-studio', saved: 'anime-studio.json', objects: 50 },
];

const EXAMPLES = [
    { directory: '01-hinge', name: '01-hinge', saved: 'hinge.json' },
    { directory: '02-elbow', name: '02-elbow', saved: 'elbow.json' },
    { directory: '03-expression', name: '03-expression', saved: 'expression.json' },
    { directory: '04-wing-tail', name: '04-wing-tail', saved: 'wing-tail.json' },
    { directory: '05-character', name: '05-character', saved: 'character-blockout.json' },
    { directory: '06-head-study', name: '06-head-study', saved: 'head-study.json' },
    { directory: '07-wing-study', name: '07-wing-study', saved: 'wing-study.json' },
    { directory: '08-anime-studio', name: '08-anime-studio', saved: 'anime-studio.json' },
];

function run(command, args, cwd) {
    const line = [command, ...args.map((argument) => (argument.includes(' ') ? JSON.stringify(argument) : argument))].join(' ');
    // Node lives under a path with spaces; only package-manager shims need cmd.
    const shim = process.platform === 'win32' && /^(pnpm|npm)$/.test(command);
    const answer = shim
        ? spawnSync(process.env.ComSpec ?? 'cmd.exe', ['/d', '/s', '/c', line], { cwd, encoding: 'utf8' })
        : spawnSync(command, args, { cwd, encoding: 'utf8' });
    if (answer.error) throw answer.error;
    if (answer.status !== 0) {
        throw new Error(`${line} failed in ${cwd}\n${answer.stdout}\n${answer.stderr}`);
    }
    return answer.stdout;
}

/** One strict compiler pass over all entries against the built package. */
function typecheck() {
    const tsc = join(sdk, 'node_modules/typescript/bin/tsc');
    const types = join(sdk, 'node_modules/@types');
    const entries = [...EXAMPLES.map(e=>join(examplesRoot,e.directory,'index.ts')), ...REGRESSION.map(e=>join(examplesRoot,e.directory,'regression.ts'))];
    if (!existsSync(join(sdk, 'dist/index.d.ts'))) {
        throw new Error('missing dist/index.d.ts, run `pnpm run build` first');
    }
    // A single pass with `--strict` and no skips of the examples themselves:
    // `skipLibCheck` only silences third-party declarations, never the entry files.
    run(process.execPath, [
        tsc,
        '--noEmit',
        '--strict',
        '--allowImportingTsExtensions',
        '--skipLibCheck',
        '--module', 'NodeNext',
        '--moduleResolution', 'NodeNext',
        '--target', 'ES2022',
        '--typeRoots', types,
        ...entries,
    ], root);
}

/** Checks one output tree against its report manifest. */
function verify(example, directory) {
    const reportPath = join(directory, 'report.json');
    assert.ok(existsSync(reportPath), `${example.name}: missing report.json`);
    const report = JSON.parse(readFileSync(reportPath, 'utf8'));
    assert.equal(report.example, example.name, `${example.name}: report names itself`);
    assert.ok(report.native && report.native.sourceRev, `${example.name}: report records the native build`);
    const artifacts = Array.isArray(report.artifacts) ? report.artifacts.filter((artifact) => artifact.kind === 'render') : null;
    const renders = Array.isArray(report.renders) ? report.renders : artifacts;
    assert.ok(Array.isArray(renders) && renders.length > 0, `${example.name}: report lists its renders`);
    if (typeof report.renders === 'number') {
        assert.equal(report.renders, renders.length, `${example.name}: the render count matches the manifest`);
    }
    for (const render of renders) {
        const file = join(directory, render.file);
        assert.ok(existsSync(file), `${example.name}: ${render.file} exists`);
        const bytes = readFileSync(file);
        assert.ok(bytes.length > 100, `${example.name}: ${render.file} is non-empty`);
        assert.equal(bytes.subarray(0, 4).toString('hex'), '89504e47', `${example.name}: ${render.file} is a PNG`);
        assert.ok(render.revision > 0, `${example.name}: ${render.file} records its revision`);
        assert.ok(render.camera && render.camera.eye.length === 3 && render.camera.target.length === 3, `${example.name}: ${render.file} records its camera`);
        assert.ok(render.width > 0 && render.height > 0, `${example.name}: ${render.file} records its size`);
        assert.ok(render.options && typeof render.options === 'object', `${example.name}: ${render.file} records its options`);
    }
    const pngFiles = readdirSync(directory).filter((name) => name.endsWith('.png')).sort();
    const recorded = renders.map((render) => render.file).sort();
    assert.deepEqual(pngFiles, recorded, `${example.name}: every PNG on disk is recorded in the report`);
    for (const [pass, changed] of Object.entries(report.pixelDiffs ?? {})) {
        assert.ok(changed > 0, `${example.name}: pixel difference for ${pass} is positive`);
    }
    const exports = report.files ?? [];
    for (const file of exports) {
        const name = typeof file === 'string' ? file : file.file;
        const target = join(directory, name);
        assert.ok(existsSync(target), `${example.name}: listed file ${name} exists`);
        assert.ok(statSync(target).size > 0, `${example.name}: listed file ${name} is non-empty`);
    }
    const saved = join(directory, example.saved);
    assert.ok(existsSync(saved), `${example.name}: saved project ${example.saved} exists`);
    return { report, saved, renders: renders.length };
}

if (!existsSync(join(sdk, 'dist/index.js'))) {
    console.error('missing projects/open3d.ts/packages/open-3d/dist, run `pnpm run build` first');
    process.exit(1);
}
typecheck();
console.log(`strict typecheck passed for ${EXAMPLES.length} examples`);

const { Project } = await import(pathToFileURL(join(sdk, 'dist/index.js')).href);
const outputs = process.env.OPEN3D_SHOWCASE || mkdtempSync(join(tmpdir(), 'open3d-examples-'));
let passed = 0;
try {
    for (const example of [...EXAMPLES, ...REGRESSION]) {
        const regression = REGRESSION.includes(example);
        if (regression && process.env.OPEN3D_SHOWCASE) continue;
        const directory = join(examplesRoot, example.directory);
        const outDir = join(outputs, regression ? 'regressions' : 'gallery', example.name);
        run(process.execPath, ['--experimental-strip-types', regression ? 'regression.ts' : 'index.ts', outDir], directory);
        const { report, saved, renders } = verify(example, outDir);
        // The saved project must reopen in a separate Project and agree with the
        // recorded revision and object count.
        const project = Project.open(readFileSync(saved, 'utf8'));
        const expectedRevision = report.revisions?.saved ?? report.revision;
        assert.equal(project.revision, expectedRevision, `${example.name}: saved project reopens at the recorded revision`);
        const summary = project.current().summary();
        const reopenedRevision = project.revision;
        if (!regression) {
            assert.equal(summary.counts.objects, report.objects);
            assert.ok(summary.counts.joints >= 2 && summary.counts.clips >= 1);
            const glb = readFileSync(join(outDir,example.saved.replace('.json','.glb')));
            const parsed = JSON.parse(glb.subarray(20,20+glb.readUInt32LE(12)).toString('utf8'));
            assert.equal(parsed.animations.length, summary.counts.clips);
            assert.equal(parsed.skins.length, report.objects);
            const [rest,pose] = ['front-material.png','action-material.png'].map(file=>report.renders.find(r=>r.file===file));
            assert.deepEqual(rest.camera,pose.camera);
            assert.ok(!readFileSync(join(outDir,rest.file)).equals(readFileSync(join(outDir,pose.file))), example.name+' must visibly change pose');
        }
        else assert.equal(summary.counts.objects, example.objects, `${example.name}: saved project keeps its ${example.objects} placements`);
        assert.ok(summary.counts.visibleObjects > 0, `${example.name}: saved project has visible placements`);
        project.close();
        if (!regression) passed += 1;
        console.log(`example ${example.name}: ${renders} renders, revision ${reopenedRevision}, ${summary.counts.objects} placements`);
    }
    assert.equal(passed, EXAMPLES.length, 'every example ran, none skipped');
    console.log(`examples gate passed: ${passed}/${EXAMPLES.length}`);
}
finally {
    if (process.env.OPEN3D_SHOWCASE || process.env.OPEN3D_EXAMPLES_KEEP || !outputs.startsWith(tmpdir()) || !outputs.includes('open3d-examples-')) {
        console.log(`kept ${outputs}`);
    }
    else {
        rmSync(outputs, { recursive: true, force: true });
    }
}
