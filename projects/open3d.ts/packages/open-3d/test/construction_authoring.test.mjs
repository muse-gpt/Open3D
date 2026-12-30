/**
 * 62-E public TS authoring path for persistent constructions.
 *
 * Uses the staged native module: define a parametric panel with a through-slot,
 * change its named width through save/reopen, reject an out-of-range edit with
 * zero writes, then remove the authoring source while keeping the mesh.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { Project, constructionParameters, defineConstruction, replaceConstructionOperation, setConstructionSelectionSets } from '../dist/index.js';

const constant = (value) => ({ constant: value });
const parameter = (name) => ({ terms: { [name]: 1 } });

function definePanel(width) {
    return defineConstruction({
        name: 'vent-panel',
        parameters: [{ name: 'width', value: width, min: 50, max: 200, unit: 'mm' }],
        operations: [
            {
                kind: 'box',
                size: [parameter('width'), constant(80), constant(2)],
                center: [constant(0), constant(0), constant(0)],
            },
            {
                kind: 'cutBoxThrough',
                axis: 'z',
                min: [constant(-10), constant(-5)],
                max: [constant(10), constant(5)],
            },
        ],
    });
}

test('persistent construction survives save/reopen and edits through the native command', () => {
    const project = Project.create();
    const built = project.edit([
        definePanel(100),
        { kind: 'place', name: 'vent-panel', definition: 0 },
    ]);
    const first = built.results[0];
    assert.equal(first.kind, 'construction-define');
    assert.equal(first.preview.bounds.min[0], -50);
    assert.equal(first.preview.bounds.max[0], 50);
    assert.equal(constructionParameters(first)[0].value, 100);

    const saved = Buffer.from(project.save()).toString('utf8');
    assert.ok(saved.includes('"construction"'));
    assert.ok(saved.includes('"width"'));

    const reopened = Project.open(saved);
    const edited = reopened.edit([
        { kind: 'construction-set-parameter', definition: first.definition, name: 'width', value: 120 },
    ]);
    const changed = edited.results[0];
    assert.equal(changed.kind, 'construction-set-parameter');
    assert.equal(constructionParameters(changed)[0].value, 120);
    assert.equal(changed.preview.bounds.min[0], -60);
    assert.equal(changed.preview.bounds.max[0], 60);
    const afterEdit = Buffer.from(reopened.save()).toString('utf8');
    assert.ok(afterEdit.includes('120'));

    assert.throws(
        () => reopened.edit([
            { kind: 'construction-set-parameter', definition: first.definition, name: 'width', value: 20 },
        ]),
        /range|width|must/i,
    );
    assert.equal(Buffer.from(reopened.save()).toString('utf8'), afterEdit, 'refused edit writes nothing');

    const dropped = reopened.edit([{ kind: 'construction-remove', definition: first.definition }]);
    const removed = dropped.results[0];
    assert.equal(removed.kind, 'construction-remove');
    assert.equal(removed.removed, true);
    assert.equal(removed.preview.bounds.max[0], 60);
    assert.ok(!Buffer.from(reopened.save()).toString('utf8').includes('"construction"'));
});

test('construction localOrigin shifts evaluated geometry and invalid selection sets are refused', () => {
    const project = Project.create();
    const built = project.edit([
        {
            ...defineConstruction({
                name: 'shifted-panel',
                parameters: [{ name: 'width', value: 100, min: 50, max: 200, unit: 'mm' }],
                operations: [
                    {
                        kind: 'box',
                        size: [parameter('width'), constant(80), constant(2)],
                    },
                ],
                localOrigin: [constant(200), constant(-10), constant(3)],
                selectionSets: { body: [0] },
            }),
        },
        { kind: 'place', name: 'shifted-panel', definition: 0 },
    ]);
    const result = built.results[0];
    assert.equal(result.kind, 'construction-define');
    assert.equal(result.preview.bounds.min[0], 150);
    assert.equal(result.preview.bounds.max[0], 250);
    assert.equal(result.preview.bounds.min[1], -50);
    assert.equal(result.preview.bounds.max[2], 4);

    const saved = Buffer.from(project.save()).toString('utf8');
    assert.throws(
        () => project.edit([
            defineConstruction({
                name: 'bad-selection',
                parameters: [{ name: 'width', value: 100, min: 50, max: 200, unit: 'mm' }],
                operations: [
                    {
                        kind: 'box',
                        size: [parameter('width'), constant(80), constant(2)],
                    },
                ],
                selectionSets: { ghost: [3] },
            }),
        ]),
        /selection set `ghost`/,
    );
    assert.equal(Buffer.from(project.save()).toString('utf8'), saved, 'refused definition writes nothing');
});

test('construction operations can be replaced and removed atomically through the public command', () => {
    const project = Project.create();
    const built = project.edit([
        definePanel(100),
        { kind: 'place', name: 'vent-panel', definition: 0 },
    ]);
    const definition = built.results[0].definition;

    const replaced = project.edit([
        replaceConstructionOperation({
            definition,
            index: 1,
            operation: {
                kind: 'cutBoxThrough',
                axis: 'z',
                min: [constant(-5), constant(-5)],
                max: [constant(5), constant(5)],
            },
        }),
    ]);
    assert.equal(replaced.results[0].kind, 'construction-replace-operation');
    assert.equal(replaced.results[0].operations, 2);
    const afterReplace = Buffer.from(project.save()).toString('utf8');
    assert.ok(afterReplace.includes('-5'));

    const removed = project.edit([{ kind: 'construction-remove-operation', definition, index: 1 }]);
    assert.equal(removed.results[0].kind, 'construction-remove-operation');
    assert.equal(removed.results[0].operations, 1);
    assert.equal(removed.results[0].preview.bounds.max[0], 50);
    const afterRemove = Buffer.from(project.save()).toString('utf8');
    assert.ok(!afterRemove.includes('cutBoxThrough'));

    assert.throws(
        () => project.edit([{ kind: 'construction-remove-operation', definition, index: 0 }]),
        /operations are empty/,
    );
    assert.equal(Buffer.from(project.save()).toString('utf8'), afterRemove, 'failed removal writes nothing');
    assert.throws(
        () => project.edit([
            replaceConstructionOperation({ definition, index: 4, operation: { kind: 'box', size: [constant(10), constant(10), constant(10)] } }),
        ]),
        /operation 4 does not exist/,
    );
    assert.equal(Buffer.from(project.save()).toString('utf8'), afterRemove);
});

test('a chamfer operation persists and can follow a through-cut', () => {
    const project = Project.create();
    project.edit([
        defineConstruction({
            name: 'beveled-block',
            parameters: [],
            operations: [
                { kind: 'box', size: [constant(100), constant(80), constant(20)] },
                { kind: 'chamfer', width: constant(0.25), segments: 1 },
            ],
        }),
    ]);
    const saved = Buffer.from(project.save()).toString('utf8');
    assert.ok(saved.includes('"chamfer"'));

    const combined = project.edit([
        defineConstruction({
            name: 'chamfered-vent-panel',
            parameters: [],
            operations: [
                { kind: 'box', size: [constant(100), constant(80), constant(2)], center: [constant(0), constant(0), constant(0)] },
                { kind: 'cutBoxThrough', axis: 'z', min: [constant(-10), constant(-5)], max: [constant(10), constant(5)] },
                { kind: 'chamfer', width: constant(0.25), segments: 1 },
            ],
        }),
        { kind: 'place', name: 'chamfered-vent-panel', definition: 0 },
    ]);
    assert.equal(combined.results[0].kind, 'construction-define');
    assert.equal(combined.results[0].preview.bounds.min[0], -50);
    assert.equal(combined.results[0].preview.bounds.max[0], 50);
    const withCutAndChamfer = Buffer.from(project.save()).toString('utf8');
    assert.ok(withCutAndChamfer.includes('"cutBoxThrough"'));
    assert.ok(withCutAndChamfer.includes('"chamfer"'));
    assert.doesNotThrow(() => Project.open(withCutAndChamfer));
});

test('stacked rectangular cuts and pockets survive save and reopen', () => {
    const project = Project.create();
    const built = project.edit([
        defineConstruction({
            name: 'multi-cut-mounting-plate',
            parameters: [],
            operations: [
                { kind: 'box', size: [constant(100), constant(80), constant(10)], center: [constant(0), constant(0), constant(0)] },
                { kind: 'cutBoxThrough', axis: 'z', min: [constant(-20), constant(-10)], max: [constant(-5), constant(10)] },
                { kind: 'cutBoxThrough', axis: 'z', min: [constant(5), constant(-10)], max: [constant(20), constant(10)] },
                { kind: 'cutBoxBlind', axis: 'z', side: 'max', min: [constant(-25), constant(-5)], max: [constant(-10), constant(5)], depth: constant(2) },
            ],
        }),
    ]);
    assert.equal(built.results[0].kind, 'construction-define');
    const saved = Buffer.from(project.save()).toString('utf8');
    assert.equal((saved.match(/"cutBoxThrough"/g) || []).length, 2);
    assert.ok(saved.includes('"cutBoxBlind"'));
    assert.doesNotThrow(() => Project.open(saved));
});

test('local chamfer can name a closed edge loop and keep it across reopen', () => {
    const project = Project.create();
    const built = project.edit([
        defineConstruction({
            name: 'top-rim-chamfer',
            parameters: [],
            operations: [
                { kind: 'box', size: [constant(100), constant(80), constant(10)], center: [constant(0), constant(0), constant(0)] },
                { kind: 'chamfer', width: constant(0.5), segments: 1, edges: [[4, 5], [5, 7], [7, 6], [6, 4]] },
            ],
        }),
    ]);
    assert.equal(built.results[0].kind, 'construction-define');
    const saved = Buffer.from(project.save()).toString('utf8');
    assert.ok(saved.includes('"edges"'));
    assert.doesNotThrow(() => Project.open(saved));
});

test('circular and rectangular cuts stack on one box and survive reopen', () => {
    const project = Project.create();
    const built = project.edit([
        defineConstruction({
            name: 'mixed-cut-plate',
            parameters: [],
            operations: [
                { kind: 'box', size: [constant(100), constant(80), constant(10)], center: [constant(0), constant(0), constant(0)] },
                { kind: 'cutCylinderThrough', axis: 'z', center: [constant(-20), constant(0)], radius: constant(10), segments: 48 },
                { kind: 'cutBoxThrough', axis: 'z', min: [constant(-5), constant(-25)], max: [constant(5), constant(-15)] },
            ],
        }),
    ]);
    assert.equal(built.results[0].kind, 'construction-define');
    const saved = Buffer.from(project.save()).toString('utf8');
    assert.ok(saved.includes('"cutCylinderThrough"'));
    assert.ok(saved.includes('"cutBoxThrough"'));
    assert.doesNotThrow(() => Project.open(saved));
});

test('selection-set conflict is resolved explicitly before deleting a referenced operation', () => {
    const project = Project.create();
    const built = project.edit([
        defineConstruction({
            name: 'slotted-panel',
            parameters: [{ name: 'width', value: 100, min: 50, max: 200, unit: 'mm' }],
            operations: [
                { kind: 'box', size: [parameter('width'), constant(80), constant(2)] },
                { kind: 'cutBoxThrough', axis: 'z', min: [constant(-10), constant(-5)], max: [constant(10), constant(5)] },
            ],
            selectionSets: { slot: [1] },
        }),
    ]);
    const definition = built.results[0].definition;
    assert.throws(
        () => project.edit([{ kind: 'construction-remove-operation', definition, index: 1 }]),
        /selection set `slot` still references it/,
    );

    const repinned = project.edit([
        setConstructionSelectionSets({ definition, selectionSets: { body: [0] } }),
    ]);
    assert.equal(repinned.results[0].kind, 'construction-set-selection-sets');
    assert.ok(Buffer.from(project.save()).toString('utf8').includes('"body"'));

    assert.throws(
        () => project.edit([
            setConstructionSelectionSets({ definition, selectionSets: { slot: [1, 0], out: [9] } }),
        ]),
        /strictly increasing/,
    );
    const afterRepin = Buffer.from(project.save()).toString('utf8');
    const removed = project.edit([{ kind: 'construction-remove-operation', definition, index: 1 }]);
    assert.equal(removed.results[0].kind, 'construction-remove-operation');
    assert.notEqual(Buffer.from(project.save()).toString('utf8'), afterRepin);
});

test('construction edits participate in project undo and redo', () => {
    const project = Project.create();
    const built = project.edit([
        definePanel(100),
        { kind: 'place', name: 'vent-panel', definition: 0 },
    ]);
    const definition = built.results[0].definition;
    project.edit([{ kind: 'construction-set-parameter', definition, name: 'width', value: 120 }]);
    assert.ok(Buffer.from(project.save()).toString('utf8').includes('"value":120.0'));

    project.undo();
    assert.ok(Buffer.from(project.save()).toString('utf8').includes('"value":100.0'));
    project.redo();
    assert.ok(Buffer.from(project.save()).toString('utf8').includes('"value":120.0'));

    const reopened = Project.open(Buffer.from(project.save()).toString('utf8'));
    const changed = reopened.edit([{ kind: 'construction-set-parameter', definition, name: 'width', value: 100 }]);
    assert.equal(changed.results[0].preview.bounds.max[0], 50);
});

test('a circular through-cut persists through the public command and rejects an outside hole', () => {
    const project = Project.create();
    const built = project.edit([
        defineConstruction({
            name: 'round-port-panel',
            parameters: [],
            operations: [
                { kind: 'box', size: [constant(100), constant(80), constant(2)] },
                { kind: 'cutCylinderThrough', axis: 'z', center: [constant(5), constant(-5)], radius: constant(10), segments: 64 },
            ],
        }),
    ]);
    assert.equal(built.results[0].kind, 'construction-define');
    assert.equal(built.results[0].preview.bounds.max[0], 50);
    const saved = Buffer.from(project.save()).toString('utf8');
    assert.ok(saved.includes('"cutCylinderThrough"'));
    assert.ok(saved.includes('"radius"'));

    assert.throws(
        () => project.edit([
            defineConstruction({
                name: 'bad-round-panel',
                parameters: [],
                operations: [
                    { kind: 'box', size: [constant(100), constant(80), constant(2)] },
                    { kind: 'cutCylinderThrough', axis: 'z', center: [constant(45), constant(0)], radius: constant(10) },
                ],
            }),
        ]),
        /must lie strictly inside/,
    );
});

test('disjoint additive bodies evaluate together and overlapping boxes union', () => {
    const project = Project.create();
    const boxes = (secondX) => [
        { kind: 'box', size: [constant(10), constant(10), constant(10)], center: [constant(-15), constant(0), constant(0)] },
        { kind: 'box', size: [constant(10), constant(10), constant(10)], center: [constant(secondX), constant(0), constant(0)] },
    ];
    const built = project.edit([defineConstruction({ name: 'two-brackets', parameters: [], operations: boxes(15) })]);
    assert.equal(built.results[0].kind, 'construction-define');
    assert.equal(built.results[0].preview.bounds.min[0], -20);
    assert.equal(built.results[0].preview.bounds.max[0], 20);
    const overlapping = project.edit([defineConstruction({ name: 'overlap-brackets', parameters: [], operations: boxes(-9) })]);
    assert.equal(overlapping.results[0].kind, 'construction-define');
    assert.equal(overlapping.results[0].preview.bounds.min[0], -20);
    assert.equal(overlapping.results[0].preview.bounds.max[0], -4);
    assert.ok(Buffer.from(project.save()).toString('utf8').includes('overlap-brackets'));
});

test('replacing a referenced operation kind reports a conflict until the selection set is updated', () => {
    const project = Project.create();
    const initial = project.edit([
        defineConstruction({
            name: 'slotted-with-selection',
            parameters: [],
            operations: [
                { kind: 'box', size: [constant(100), constant(80), constant(2)] },
                { kind: 'cutBoxThrough', axis: 'z', min: [constant(-10), constant(-5)], max: [constant(10), constant(5)] },
            ],
            selectionSets: { cut: [1] },
        }),
    ]);
    const definition = initial.results[0].definition;
    const revision = project.revision;
    assert.throws(
        () => project.edit([
            replaceConstructionOperation({
                definition,
                index: 1,
                operation: { kind: 'cutCylinderThrough', axis: 'z', center: [constant(0), constant(0)], radius: constant(5), segments: 32 },
            }),
        ]),
        /selection set `cut` still references it/,
    );
    assert.equal(project.revision, revision);
    const resolved = project.edit([
        setConstructionSelectionSets({ definition, selectionSets: { body: [0] } }),
        replaceConstructionOperation({
            definition,
            index: 1,
            operation: { kind: 'cutCylinderThrough', axis: 'z', center: [constant(0), constant(0)], radius: constant(5), segments: 32 },
        }),
    ]);
    assert.equal(resolved.results[1].kind, 'construction-replace-operation');
    assert.ok(Buffer.from(project.save()).toString('utf8').includes('cutCylinderThrough'));
});

test('a blind rectangular pocket persists per face and refuses a through-depth cut atomically', () => {
    const project = Project.create();
    const definition = (side, depth) => defineConstruction({
        name: 'pocketed-plate',
        parameters: [],
        operations: [
            { kind: 'box', size: [constant(100), constant(80), constant(10)] },
            {
                kind: 'cutBoxBlind', axis: 'z', side,
                min: [constant(-10), constant(-5)], max: [constant(10), constant(5)], depth: constant(depth),
            },
        ],
    });
    const built = project.edit([definition('max', 4)]);
    assert.equal(built.results[0].kind, 'construction-define');
    assert.equal(built.results[0].preview.bounds.max[2], 5);
    const saved = Buffer.from(project.save()).toString('utf8');
    assert.ok(saved.includes('"cutBoxBlind"'));
    assert.ok(saved.includes('"side":"max"'));
    const revision = project.revision;
    assert.throws(() => project.edit([definition('min', 10)]), /less than box thickness/);
    assert.equal(project.revision, revision);
    assert.ok(!Buffer.from(project.save()).toString('utf8').includes('"depth":10'));
});

test('a circular blind pocket persists through the public command and refuses a through depth', () => {
    const project = Project.create();
    const definition = (depth) => defineConstruction({
        name: 'round-pocket-plate',
        parameters: [],
        operations: [
            { kind: 'box', size: [constant(100), constant(80), constant(10)] },
            {
                kind: 'cutCylinderBlind', axis: 'z', side: 'max',
                center: [constant(5), constant(-5)], radius: constant(10), depth: constant(depth), segments: 64,
            },
        ],
    });
    const built = project.edit([definition(4)]);
    assert.equal(built.results[0].kind, 'construction-define');
    assert.equal(built.results[0].preview.bounds.max[2], 5);
    const saved = Buffer.from(project.save()).toString('utf8');
    assert.ok(saved.includes('"cutCylinderBlind"'));
    assert.ok(saved.includes('"side":"max"'));
    const revision = project.revision;
    assert.throws(() => project.edit([definition(10)]), /less than box thickness/);
    assert.equal(project.revision, revision);
});

test('sweep and loft operations persist as closed construction bodies', () => {
    const project = Project.create();
    const point = (x, y, z) => [constant(x), constant(y), constant(z)];
    const swept = project.edit([
        defineConstruction({
            name: 'swept-bar',
            parameters: [],
            operations: [{
                kind: 'sweep',
                path: [point(0, 0, 0), point(0, 60, 0)],
                profile: [[-10, 10], [10, 10], [10, -10], [-10, -10]],
            }],
        }),
    ]);
    assert.equal(swept.results[0].kind, 'construction-define');
    assert.equal(swept.results[0].preview.bounds.min[1], 0);
    assert.equal(swept.results[0].preview.bounds.max[1], 60);

    const ring = (y, half) => [point(-half, y, half), point(half, y, half), point(half, y, -half), point(-half, y, -half)];
    const lofted = project.edit([
        defineConstruction({
            name: 'lofted-frustum',
            parameters: [],
            operations: [{ kind: 'loft', sections: [ring(0, 10), ring(40, 20)] }],
        }),
    ]);
    assert.equal(lofted.results[0].kind, 'construction-define');
    assert.equal(lofted.results[0].preview.bounds.max[0], 20);
    assert.equal(lofted.results[0].preview.bounds.max[1], 40);
    const saved = Buffer.from(project.save()).toString('utf8');
    assert.ok(saved.includes('"sweep"'));
    assert.ok(saved.includes('"loft"'));
    assert.doesNotThrow(() => Project.open(saved));
});

test('intersectBox trims the preceding body and persists through save/reopen', () => {
    const project = Project.create();
    const definition = (width) => defineConstruction({
        name: 'trimmed-bar',
        parameters: [{ name: 'width', value: width, min: 10, max: 100, unit: 'mm' }],
        operations: [
            { kind: 'box', size: [parameter('width'), constant(80), constant(2)] },
            { kind: 'intersectBox', size: [constant(40), constant(40), constant(100)], center: [constant(5), constant(0), constant(0)] },
        ],
    });
    const built = project.edit([definition(100)]);
    const result = built.results[0];
    assert.equal(result.kind, 'construction-define');
    assert.deepEqual(result.preview.bounds.min, [-15, -20, -1]);
    assert.deepEqual(result.preview.bounds.max, [25, 20, 1]);
    const saved = Buffer.from(project.save()).toString('utf8');
    assert.ok(saved.includes('"intersectBox"'));
    const reopened = Project.open(saved);
    const trimmed = reopened.edit([
        { kind: 'construction-set-parameter', definition: result.definition, name: 'width', value: 40 },
    ]);
    assert.equal(trimmed.results[0].preview.bounds.min[0], -15);
    assert.equal(trimmed.results[0].preview.bounds.max[0], 20);
    assert.throws(
        () => reopened.edit([
            defineConstruction({
                name: 'bad-trim',
                parameters: [],
                operations: [
                    { kind: 'box', size: [constant(10), constant(10), constant(10)] },
                    { kind: 'intersectBox', size: [constant(0), constant(10), constant(10)] },
                ],
            }),
        ]),
        /must be positive/,
    );
});

test('chamfer persists after stacked rectangular and circular cuts', () => {
    const project = Project.create();
    const built = project.edit([
        defineConstruction({
            name: 'stacked-chamfer',
            parameters: [],
            operations: [
                { kind: 'box', size: [constant(100), constant(80), constant(10)] },
                { kind: 'cutBoxThrough', axis: 'z', min: [constant(-20), constant(-10)], max: [constant(-5), constant(10)] },
                { kind: 'cutCylinderThrough', axis: 'z', center: [constant(15), constant(0)], radius: constant(5), segments: 32 },
                { kind: 'chamfer', width: constant(0.4), segments: 1 },
            ],
        }),
    ]);
    const result = built.results[0];
    assert.equal(result.kind, 'construction-define');
    assert.deepEqual(result.preview.bounds.max, [50, 40, 5]);
    const saved = Buffer.from(project.save()).toString('utf8');
    assert.ok(saved.includes('"chamfer"'));
    assert.match(saved, /"width":\{"constant":0\.4/);
    assert.doesNotThrow(() => Project.open(saved));
});

test('general boolean subtract persists a nested cylinder construction', () => {
    const project = Project.create();
    const definition = (operation) => defineConstruction({
        name: 'boolean-drilled-plate',
        parameters: [],
        operations: [
            { kind: 'box', size: [constant(100), constant(80), constant(10)] },
            {
                kind: 'boolean',
                operation,
                operations: [{
                    kind: 'cylinder', radius: constant(10), height: constant(100), center: [constant(0), constant(0), constant(0)],
                    axis: 'z', segments: 64,
                }],
            },
        ],
    });
    const built = project.edit([definition('subtract')]);
    const result = built.results[0];
    assert.equal(result.kind, 'construction-define');
    assert.deepEqual(result.preview.bounds.min, [-50, -40, -5]);
    assert.deepEqual(result.preview.bounds.max, [50, 40, 5]);
    const saved = Buffer.from(project.save()).toString('utf8');
    assert.ok(saved.includes('"boolean"'));
    assert.ok(saved.includes('"operation":"subtract"'));
    assert.ok(saved.includes('"operations"'));
    assert.doesNotThrow(() => Project.open(saved));
    const revision = project.revision;
    assert.throws(() => project.edit([definition('xor')]), /must be union, subtract or intersect/);
    assert.equal(project.revision, revision);
});
