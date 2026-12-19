/**
 * Engineering character fixtures: two topologies share one capability
 * interface, a non-human body keeps its own capability, and one part source
 * attaches to both families through the same native command.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import {
    Project,
    SyntheticBackArmor,
    SyntheticBodyA,
    SyntheticBodyB,
    SyntheticFourLeg,
    SyntheticSleeve,
    attachModel,
} from '../dist/index.js';

const center = (project, name) => {
    const object = project.current().summary().objects.find((entry) => entry.name === name);
    assert.ok(object?.worldBounds, `${name} is visible`);
    const { min, max } = object.worldBounds;
    return min.map((value, index) => (value + max[index]) / 2);
};
const close = (actual, expected, tolerance = 1e-2) => {
    for (let index = 0; index < expected.length; index += 1) {
        assert.ok(Math.abs(actual[index] - expected[index]) <= tolerance, `${JSON.stringify(actual)} vs ${JSON.stringify(expected)}`);
    }
};

test('two humanoid topologies and a non-human body share one capability attach command', () => {
    const project = Project.create();
    project.placeModel(SyntheticBodyA, { key: 'bodyA' });
    project.placeModel(SyntheticBodyB, { key: 'bodyB' });
    project.placeModel(SyntheticFourLeg, { key: 'horse' });
    project.placeModel(SyntheticSleeve, { key: 'sleeveA' });
    project.placeModel(SyntheticSleeve, { key: 'sleeveB' });
    project.placeModel(SyntheticBackArmor, { key: 'armor' });

    assert.equal(project.current().summary().counts.vertices > 0, true);
    const bodyAVertexCount = project.current().summary().previews.find((entry) => entry.name === 'bodyA/torso').vertices;
    const bodyBVertexCount = project.current().summary().previews.find((entry) => entry.name === 'bodyB/torso').vertices;
    assert.notEqual(bodyAVertexCount, bodyBVertexCount, 'the two humanoids keep different mesh topologies');

    attachModel(project, 'sleeveA', 'bodyA', 'shoulder.L', { capability: 'arm.sleeve', version: 1 });
    attachModel(project, 'sleeveB', 'bodyB', 'shoulder.L', { capability: 'arm.sleeve', version: 1 });
    attachModel(project, 'armor', 'horse', 'back', { capability: 'back.armor', version: 1 });
    close(center(project, 'sleeveA/sleeve'), [150, 120, 0]);
    close(center(project, 'sleeveB/sleeve'), [150, 120, 0]);
    close(center(project, 'armor/armor'), [0, 40, 0]);

    // The non-human body lacks the sleeve capability; the diagnostic names it.
    project.placeModel(SyntheticSleeve, { key: 'wrongSleeve' });
    assert.throws(() => project.attachModel('wrongSleeve', 'horse', 'back', { capability: 'arm.sleeve' }), /arm\.sleeve|capability/);
    assert.equal(project.inspectModel('wrongSleeve').objects.length, 1, 'a refused attach leaves the part untouched');

    // Shoulder width refit on A moves its shoulder port and attached sleeve only.
    project.reconfigureModel('bodyA', SyntheticBodyA, { shoulderWidth: 360 });
    close(center(project, 'sleeveA/sleeve'), [180, 120, 0]);
    close(center(project, 'sleeveB/sleeve'), [150, 120, 0]);

    // The four-leg torso length moves its back port and attached armor, then
    // detaching hides the armor without losing the stored part.
    project.reconfigureModel('horse', SyntheticFourLeg, { torsoLength: 260 });
    close(center(project, 'armor/armor'), [20, 40, 0]);
    close(center(project, 'sleeveA/sleeve'), [180, 120, 0], 1e-2);
    project.detachModel('armor');
    assert.equal(project.current().summary().objects.find((entry) => entry.name === 'armor/armor').visible, false);
    project.undo();
    close(center(project, 'armor/armor'), [20, 40, 0]);
    project.redo();
    project.attachModel('armor', 'horse', 'back', { capability: 'back.armor', version: 1 });
    close(center(project, 'armor/armor'), [20, 40, 0]);

    const reopened = Project.open(project.current().text);
    assert.equal(reopened.current().models().find((entry) => entry.path === 'sleeveA').host, 'bodyA');
    close(center(reopened, 'sleeveA/sleeve'), [180, 120, 0]);
    close(center(reopened, 'armor/armor'), [20, 40, 0]);
});
