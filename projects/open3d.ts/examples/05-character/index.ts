import assert from 'node:assert/strict';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { build, Project, type DocumentSummary } from '@wae/open-3d';
import { buildBlockout, type BlockoutOptions } from './character-blockout.model.ts';

function sample(options: BlockoutOptions = {}) {
    const { project, joints } = buildBlockout(options);
    const summary = project.current().summary();
    const bytes = project.save();
    project.close();
    return { summary, joints, bytes };
}

function bounds(summary: DocumentSummary, name: string) {
    const part = summary.objects.find((object) => object.name === name);
    assert.ok(part, name);
    return part.worldBounds;
}

const base = sample();
assert.equal(base.summary.counts.visibleObjects, 43);
const out = resolve(process.argv[2] ?? 'out');
mkdirSync(out, { recursive: true });
const path = resolve(out, 'character-blockout.json');
writeFileSync(path, base.bytes);
const reopened = Project.open(readFileSync(path, 'utf8'));
assert.deepEqual(reopened.current().summary(), base.summary);
reopened.close();

const wide = sample({ wingReach: 1.25 });
const chest = sample({ chestOffsetMm: [0, 20, 0] });
const pelvis = sample({ pelvisOffsetMm: [0, 0, 30] });
const near = (actual: number, expected: number) => assert.ok(Math.abs(actual - expected) < 1e-5);
for (const side of ['L', 'R']) {
    const root = 'wing.root.' + side;
    const upper = 'wing.upper.' + side;
    near(bounds(base.summary, 'foot.' + side).min[1], 0);
    assert.deepEqual(wide.joints[root], base.joints[root]);
    assert.deepEqual(bounds(pelvis.summary, upper), bounds(base.summary, upper));
    near(bounds(chest.summary, upper).min[1] - bounds(base.summary, upper).min[1], 20);
}
assert.deepEqual(bounds(chest.summary, 'tail.link1'), bounds(base.summary, 'tail.link1'));
near(bounds(pelvis.summary, 'tail.link1').min[2] - bounds(base.summary, 'tail.link1').min[2], 30);
const span = (s: DocumentSummary) => bounds(s, 'wing.ray1.L').max[0] - bounds(s, 'wing.ray1.R').min[0];
assert.ok(span(wide.summary) > span(base.summary));
console.log(JSON.stringify({ path, native: build(), objects: base.summary.counts.visibleObjects,
    revision: base.summary.revision, worldBoundsMm: base.summary.worldBounds,
    wingSpanMm: [span(base.summary), span(wide.summary)], roundTrip: true }, null, 2));
