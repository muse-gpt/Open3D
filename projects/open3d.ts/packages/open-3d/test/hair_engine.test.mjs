import assert from 'node:assert/strict';
import test from 'node:test';

import {
    Project,
    defineProjectHairstyle,
    evaluateHairEngine,
    mountProjectHairstyle,
    parseHairstyleAsset,
    replaceProjectHairstyle,
    serializeHairstyleAsset,
    unmountProjectHairstyle,
} from '../dist/index.js';

const scalp = {
    positions: [
        [0, 0, 0],
        [100, 0, 0],
        [100, 100, 0],
        [0, 100, 0],
    ],
    triangles: [
        [0, 1, 2],
        [0, 2, 3],
    ],
};

const guide = [
    [0, 0, 100],
    [0, 0, 180],
    [0, 0, 260],
];

function root(overrides = {}) {
    return {
        name: 'top',
        face: 0,
        triangle: [0, 1, 2],
        barycentric: [0.2, 0.3, 0.5],
        guide,
        steps: 8,
        region: 'top',
        ...overrides,
    };
}

function close(actual, expected, label) {
    assert.ok(Math.abs(actual - expected) < 1e-2, `${label}: expected ${expected}, got ${actual}`);
}

test('a locked strand is resampled at the same arc length regardless of step count', () => {
    const coarse = evaluateHairEngine({ scalp, roots: [root({ steps: 4, lockLengthMm: 130 })] }).strands[0];
    const fine = evaluateHairEngine({ scalp, roots: [root({ steps: 32, lockLengthMm: 130 })] }).strands[0];
    assert.equal(coarse.points.length, 5);
    assert.equal(fine.points.length, 33);
    close(coarse.arcLengthMm, 130, 'coarse arc length');
    close(fine.arcLengthMm, 130, 'fine arc length');
    assert.deepEqual(coarse.proxy.root, [80, 50, 0]);
    for (let axis = 0; axis < 3; axis += 1) {
        close(coarse.proxy.mid[axis], [80, 50, 65][axis], `mid axis ${axis}`);
        close(coarse.proxy.tip[axis], [80, 50, 130][axis], `tip axis ${axis}`);
        close(coarse.proxy.tip[axis], fine.proxy.tip[axis], `tip matches fine axis ${axis}`);
    }
});

test('persistent roots rebind by triangle corner ids when faces are reordered', () => {
    const translated = {
        positions: scalp.positions.map(([x, y, z]) => [x + 10, y, z]),
        triangles: [
            [1, 2, 0],
            [2, 3, 0],
        ],
    };
    const strand = evaluateHairEngine({
        scalp: translated,
        roots: [root({ steps: 4, lockLengthMm: 130 })],
    }).strands[0];
    assert.equal(strand.face, 0);
    assert.deepEqual(strand.triangle, [1, 2, 0], 'the rebound face corner order is reported');
    assert.deepEqual(strand.barycentric.map((value) => Number(value.toFixed(6))), [0.3, 0.5, 0.2]);
    assert.deepEqual(strand.proxy.root, [90, 50, 0], 'shifted scalp carries the same root');
    close(strand.proxy.tip[2], 130, 'locked tip still measured along the rebound normal');
});

test('ribbon meshes read back root and tip widths, boundary edges and split child spacing', () => {
    const strand = evaluateHairEngine({
        scalp,
        roots: [root({ steps: 4, lockLengthMm: 130, widths: [4, 2], splits: 3, splitSpreadMm: 5 })],
    }).strands[0];
    assert.equal(strand.children.length, 3);
    const middle = strand.children[1];
    assert.equal(middle.childIndex, 1);
    assert.equal(middle.vertices.length, 10, 'two edges per centerline point');
    assert.equal(middle.faces.length, 8, 'two triangles per segment');
    const rootPair = [strand.children[0].vertices[0], strand.children[0].vertices[1]];
    const rootCentre = rootPair[0].map((value, axis) => (value + rootPair[1][axis]) / 2);
    assert.deepEqual(rootCentre, [80, 50, 0], 'all split children share the root');
    const tipCentres = strand.children.map((child) => {
        const left = child.vertices[child.vertices.length - 2];
        const right = child.vertices[child.vertices.length - 1];
        return left.map((value, axis) => (value + right[axis]) / 2);
    });
    tipCentres.forEach((centre, index) => {
        close(centre[0], 75 + index * 5, `split ${index} tip x`);
        close(centre[1], 50, `split ${index} tip y`);
        close(centre[2], 130, `split ${index} tip z`);
    });
    const widths = [0, middle.vertices.length - 2].map((sample) => {
        const left = middle.vertices[sample];
        const right = middle.vertices[sample + 1];
        return Math.hypot(right[0] - left[0], right[1] - left[1], right[2] - left[2]);
    });
    close(widths[0], 4, 'root full width');
    close(widths[1], 2, 'tip full width');
    const edges = new Map();
    for (const [a, b, c] of middle.faces) {
        for (const [first, second] of [[a, b], [b, c], [c, a]]) {
            const key = first < second ? `${first}-${second}` : `${second}-${first}`;
            edges.set(key, (edges.get(key) ?? 0) + 1);
        }
    }
    const boundary = [...edges.values()].filter((count) => count === 1).length;
    assert.equal(boundary, 10, 'two side rails plus two end caps form the ribbon boundary');
    assert.equal(middle.normals.length, 10);
    for (const normal of middle.normals) {
        close(normal[0], 0, 'normal x');
        close(normal[1], -1, 'normal y');
        close(normal[2], 0, 'normal z');
    }
    assert.deepEqual(middle.uvs[0], [0, 0]);
    assert.deepEqual(middle.uvs[1], [1, 0]);
    close(middle.uvs[8][1], 1, 'tip v');
    assert.deepEqual(middle.uvs[8], [0, 1]);
    assert.deepEqual(middle.uvs[9], [1, 1]);
    assert.equal(middle.flow.length, 5);
    for (const tangent of middle.flow) {
        close(tangent[0], 0, 'flow x');
        close(tangent[1], 0, 'flow y');
        close(tangent[2], 1, 'flow z');
    }
    const q0 = middle.vertices[middle.faces[0][0]];
    const q1 = middle.vertices[middle.faces[0][1]];
    const q2 = middle.vertices[middle.faces[0][2]];
    const e1 = q1.map((value, axis) => value - q0[axis]);
    const e2 = q2.map((value, axis) => value - q0[axis]);
    const faceNormal = [
        e1[1] * e2[2] - e1[2] * e2[1],
        e1[2] * e2[0] - e1[0] * e2[2],
        e1[0] * e2[1] - e1[1] * e2[0],
    ];
    assert.ok(faceNormal[1] < 0, 'triangle winding matches outward normal');
});

test('overlap order returns a deterministic draw sequence independent of declaration order', () => {
    const result = evaluateHairEngine({
        scalp,
        roots: [
            root({ name: 'back', overlapOrder: 5 }),
            root({ name: 'front', overlapOrder: 1 }),
            root({ name: 'middle-a', overlapOrder: 3 }),
            root({ name: 'middle-b', overlapOrder: 3 }),
        ],
    });
    assert.deepEqual(result.strands.map((strand) => strand.name), ['back', 'front', 'middle-a', 'middle-b']);
    assert.deepEqual(result.renderOrder, [1, 2, 3, 0], 'ties keep input order and smaller orders draw first');
});

test('layer offsets separate strands along the scalp normal and bad roots are refused', () => {
    const layers = evaluateHairEngine({
        scalp,
        roots: [
            root({ name: 'inner', steps: 4, layerOffsetMm: 0 }),
            root({ name: 'outer', steps: 4, layerOffsetMm: 20 }),
        ],
    }).strands;
    close(layers[0].proxy.tip[2], 260, 'inner full tip');
    close(layers[1].proxy.tip[2], 280, 'outer full tip');
    assert.equal(layers[0].proxy.tip[0], layers[1].proxy.tip[0]);
    assert.equal(layers[0].proxy.tip[1], layers[1].proxy.tip[1]);

    assert.throws(
        () => evaluateHairEngine({ scalp, roots: [root({ triangle: [0, 1, 3] })] }),
        /no longer exists/,
    );
    assert.throws(
        () => evaluateHairEngine({ scalp, roots: [root({ lockLengthMm: 400 })] }),
        /exceeds guide length/,
    );
});

test('hairstyle asset saves and reopens independently from the project', () => {
    const asset = { name: 'fringe-set', guideCurves: [root({ name: 'fringe', steps: 4, lockLengthMm: 130, splits: 2, splitSpreadMm: 3 })] };
    const text = serializeHairstyleAsset(asset);
    assert.ok(text.includes('"guideCurves"'));
    assert.ok(text.includes('"schemaVersion":1'));
    const parsed = parseHairstyleAsset(text);
    assert.equal(parsed.name, 'fringe-set');
    assert.equal(parsed.guideCurves[0].name, 'fringe');
    assert.equal(parsed.guideCurves[0].splits, 2);
    assert.deepEqual(parsed.guideCurves[0].widths, [4, 1]);
    assert.equal(parseHairstyleAsset(serializeHairstyleAsset(parsed)).name, 'fringe-set');

    assert.throws(() => serializeHairstyleAsset({ name: ' ', guideCurves: [root()] }), /asset name is empty/);
    assert.throws(() => serializeHairstyleAsset({ name: 'dupe', guideCurves: [root(), root()] }), /declared more than once/);
    assert.throws(() => parseHairstyleAsset('{"name":"bad","guideCurves":[{"name":"x"}]}'), /invalid|missing/);
});

test('project hairstyle mounts, rebinds after scalp edits, replaces, unmounts and reopens', () => {
    const project = Project.create();
    assert.equal(project.hairstyle(), undefined);
    assert.equal(project.evaluateHairstyle(scalp), undefined);
    const versionOne = { name: 'hair-v1', guideCurves: [root({ steps: 4, lockLengthMm: 130 })] };
    const defined = defineProjectHairstyle(project, versionOne);
    assert.equal(defined.results[0].kind, 'hairstyle-define');
    assert.equal(project.hairstyle().mounted, false);
    assert.equal(project.evaluateHairstyle(scalp), undefined, 'unmounted asset contributes no strands');

    const defineRevision = project.revision;
    assert.throws(() => defineProjectHairstyle(project, versionOne), /already carries a hairstyle/);
    assert.equal(project.revision, defineRevision, 'second define writes nothing');
    assert.throws(
        () => defineProjectHairstyle(project, { name: 'broken', guideCurves: [root({ steps: 1 })] }),
        /2..=512 steps/,
    );
    assert.equal(project.revision, defineRevision, 'invalid define writes nothing');

    const mounted = mountProjectHairstyle(project);
    assert.equal(mounted.results[0].kind, 'hairstyle-mount');
    assert.equal(project.hairstyle().mounted, true);
    const first = project.evaluateHairstyle(scalp);
    assert.equal(first.strands.length, 1);
    assert.deepEqual(first.renderOrder, [0]);
    assert.deepEqual(first.strands[0].proxy.root, [80, 50, 0]);
    close(first.strands[0].proxy.tip[2], 130, 'mounted locked tip');

    const shifted = {
        positions: scalp.positions.map(([x, y, z]) => [x, y + 12, z]),
        triangles: [[1, 2, 0], [2, 3, 0]],
    };
    const rebound = project.evaluateHairstyle(shifted);
    assert.equal(rebound.strands[0].face, 0);
    assert.deepEqual(rebound.strands[0].triangle, [1, 2, 0]);
    assert.deepEqual(rebound.strands[0].proxy.root, [80, 62, 0], 'mounted roots follow the changed scalp');

    const stale = { positions: scalp.positions, triangles: [[0, 1, 3], [1, 2, 3]] };
    assert.throws(() => project.evaluateHairstyle(stale), /no longer exists/);
    const overLocked = Project.create();
    defineProjectHairstyle(overLocked, { name: 'over-locked', guideCurves: [root({ lockLengthMm: 400 })] });
    mountProjectHairstyle(overLocked);
    assert.throws(() => overLocked.evaluateHairstyle(scalp), /exceeds guide length/, 'evaluation refuses an impossible locked length');

    const saved = Buffer.from(project.save()).toString('utf8');
    assert.ok(saved.includes('"hairstyle"'));
    assert.ok(saved.includes('hair-v1'));
    const reopened = Project.open(saved);
    assert.equal(reopened.hairstyle().mounted, true);
    close(reopened.evaluateHairstyle(shifted).strands[0].proxy.tip[2], 130, 'reopened mounted hair');

    const versionTwo = { name: 'hair-v2', guideCurves: [root({ name: 'fringe', steps: 6, lockLengthMm: 170, splits: 3, splitSpreadMm: 4 })] };
    const replaced = replaceProjectHairstyle(reopened, versionTwo);
    assert.equal(replaced.results[0].kind, 'hairstyle-replace');
    assert.equal(reopened.hairstyle().asset.name, 'hair-v2');
    assert.equal(reopened.hairstyle().mounted, true, 'replacement keeps the mount');
    const second = reopened.evaluateHairstyle(shifted);
    assert.equal(second.strands[0].children.length, 3);
    close(second.strands[0].arcLengthMm, 170, 'replaced guide length');

    const replaceRevision = reopened.revision;
    assert.throws(
        () => replaceProjectHairstyle(reopened, { name: 'bad-replace', guideCurves: [root({ barycentric: [0.5, 0.5, 0.5] })] }),
        /barycentric must sum to one/,
    );
    assert.equal(reopened.revision, replaceRevision, 'invalid replacement leaves old asset');
    assert.equal(reopened.hairstyle().asset.name, 'hair-v2');

    const unmounted = unmountProjectHairstyle(reopened);
    assert.equal(unmounted.results[0].kind, 'hairstyle-unmount');
    assert.equal(reopened.hairstyle().mounted, false);
    assert.equal(reopened.hairstyle().asset.name, 'hair-v2', 'unmount keeps the saved asset');
    assert.equal(reopened.evaluateHairstyle(shifted), undefined);
    const unmountedReopen = Project.open(Buffer.from(reopened.save()).toString('utf8'));
    assert.equal(unmountedReopen.hairstyle().mounted, false);
    assert.equal(unmountedReopen.evaluateHairstyle(shifted), undefined);
    reopened.undo();
    assert.equal(reopened.hairstyle().mounted, true, 'undo restores mount state');
    assert.equal(reopened.evaluateHairstyle(shifted).strands[0].children.length, 3);
    reopened.undo();
    assert.equal(reopened.hairstyle().asset.name, 'hair-v1', 'second undo restores the replaced asset');
    assert.equal(reopened.hairstyle().mounted, true);
    reopened.redo();
    assert.equal(reopened.hairstyle().asset.name, 'hair-v2');
});