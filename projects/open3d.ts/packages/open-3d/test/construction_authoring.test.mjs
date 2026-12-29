/**
 * 62-E public TS authoring path for persistent constructions.
 *
 * Uses the staged native module: define a parametric panel with a through-slot,
 * change its named width through save/reopen, reject an out-of-range edit with
 * zero writes, then remove the authoring source while keeping the mesh.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { Project, constructionParameters, defineConstruction } from '../dist/index.js';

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
