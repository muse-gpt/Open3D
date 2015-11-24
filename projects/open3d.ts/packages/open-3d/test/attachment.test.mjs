/**
 * P0 persistent rigid attachment: root frames, named ports, host rebuilds,
 * detach/reattach, cold reopen and relation diagnostics.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { Project, WorkbenchSession, attachModel, defineModel, detachModel, param } from '../dist/index.js';

const center = (project, name) => {
    const object = project.current().summary().objects.find((entry) => entry.name === name);
    assert.ok(object && object.worldBounds, `${name} is visible`);
    const { min, max } = object.worldBounds;
    return min.map((value, index) => (value + max[index]) / 2);
};
const close = (actual, expected, tolerance = 1e-3) => {
    assert.equal(actual.length, expected.length);
    for (let index = 0; index < actual.length; index += 1) {
        assert.ok(Math.abs(actual[index] - expected[index]) <= tolerance, `${JSON.stringify(actual)} vs ${JSON.stringify(expected)}`);
    }
};

const Plate = defineModel({
    key: 'fixture/plate',
    build(m) {
        m.edit([
            { kind: 'add-boxy', name: 'plate', size: [20, 10, 20] },
            { kind: 'place', name: 'plate', definition: 0 },
        ]);
        return { ports: { top: { point: [0, 10, 0] } } };
    },
});

const Host = defineModel({
    key: 'fixture/host',
    params: { length: param.length({ default: 200, min: 100, max: 400 }) },
    build(m, { length }) {
        m.edit([
            { kind: 'add-boxy', name: 'body', size: [60, 100, length] },
            { kind: 'place', name: 'body', definition: 0 },
        ]);
        const back = m.port([0, 100, length / 10]);
        m.place(Plate, { key: 'built-in', at: back });
        return { ports: { back } };
    },
});

test('host length change moves a nested part and an explicit attachment while a free part stays put', () => {
    const project = Project.create();
    const host = project.placeModel(Host, { key: 'host' });
    assert.ok(host.ports.back);
    close(host.ports.back.point, [0, 100, 20]);

    project.placeModel(Plate, { key: 'plate' });
    project.attachModel('plate', 'host', 'back');
    project.placeModel(Plate, { key: 'free', local: { translation: [0, 100, 20] } });
    close(center(project, 'plate/plate'), [0, 100, 20]);
    close(center(project, 'free/plate'), [0, 100, 20]);

    project.reconfigureModel('host', Host, { length: 300 });
    close(center(project, 'host/built-in/plate'), [0, 100, 30], 1e-2);
    close(center(project, 'plate/plate'), [0, 100, 30]);
    close(center(project, 'free/plate'), [0, 100, 20], 1e-2);

    // Detach hides the part while definitions remain; undo/redo are one step.
    detachModel(project, 'plate');
    const detached = project.current().summary().objects.find((entry) => entry.name === 'plate/plate');
    assert.equal(detached.visible, false);
    assert.ok(project.current().summary().previews.some((entry) => entry.name === 'plate/plate'));
    project.undo();
    close(center(project, 'plate/plate'), [0, 100, 30]);
    project.redo();
    assert.equal(project.current().summary().objects.find((entry) => entry.name === 'plate/plate').visible, false);
    attachModel(project, 'plate', 'host', 'back');

    // Save, reopen, change the host again.
    const reopened = Project.open(project.current().text);
    close(center(reopened, 'plate/plate'), [0, 100, 30]);
    reopened.reconfigureModel('host', Host, { length: 350 });
    close(center(reopened, 'plate/plate'), [0, 100, 35], 1e-2);
    close(center(reopened, 'free/plate'), [0, 100, 20], 1e-2);
});

const quartY = [0, Math.SQRT1_2, 0, Math.SQRT1_2];
const quartZ = [0, 0, Math.SQRT1_2, Math.SQRT1_2];

test('a rotated root keeps its frame across rebuilds and resolves literal and helper ports once', () => {
    const RotatedHost = defineModel({
        key: 'fixture/rotated-host',
        params: { length: param.length({ default: 200, min: 100, max: 400 }) },
        build(m, { length }) {
            m.edit([
                { kind: 'add-boxy', name: 'body', size: [60, 100, length] },
                { kind: 'place', name: 'body', definition: 0 },
            ]);
            const point = [0, 100, length / 10];
            return { ports: { literal: { point }, helper: m.port(point) } };
        },
    });
    const project = Project.create();
    const placed = project.placeModel(RotatedHost, { key: 'rotated', local: { translation: [100, 0, 0], rotation: quartY } });
    close(center(project, 'rotated/body'), [100, 0, 0]);
    close(placed.ports.literal.point, [120, 100, 0]);
    close(placed.ports.helper.point, [120, 100, 0]);

    const rebuilt = project.reconfigureModel('rotated', RotatedHost, { length: 300 });
    close(center(project, 'rotated/body'), [100, 0, 0]);
    close(rebuilt.ports.literal.point, [130, 100, 0]);
    close(rebuilt.ports.helper.point, [130, 100, 0]);
    const reopened = Project.open(project.current().text);
    project.reconfigureModel('rotated', RotatedHost, { length: 350 });
    close(project.inspectModel('rotated').ports.helper.point, [135, 100, 0]);
    assert.equal(reopened.current().summary().objects.length, 1);
});

test('nested and explicit attachments compose host root, port direction and offset once', () => {
    const Marker = defineModel({
        key: 'fixture/marker',
        build(m) {
            m.edit([
                { kind: 'add-boxy', name: 'marker', size: [2, 2, 2] },
                { kind: 'place', name: 'marker', definition: 0 },
            ]);
            return { ports: { tip: { point: [0, 0, 5] } } };
        },
    });
    const NestedHost = defineModel({
        key: 'fixture/nested-host',
        build(m) {
            const point = [0, 100, 20];
            const literal = m.place(Marker, { key: 'literal', at: { point } });
            const helper = m.place(Marker, { key: 'helper', at: m.port(point) });
            return { ports: { literal: m.forward(literal, 'tip'), helper: m.forward(helper, 'tip') } };
        },
    });
    const frame = { translation: [100, 0, 0], rotation: quartY };
    const project = Project.create();
    const host = project.placeModel(NestedHost, { key: 'nested', local: frame });
    close(center(project, 'nested/literal/marker'), [120, 100, 0]);
    close(center(project, 'nested/helper/marker'), [120, 100, 0]);
    close(host.ports.literal.point, [125, 100, 0]);
    close(host.ports.helper.point, [125, 100, 0]);

    const Arm = defineModel({
        key: 'fixture/arm',
        build(m) {
            m.edit([
                { kind: 'add-boxy', name: 'arm', size: [10, 10, 10] },
                { kind: 'place', name: 'arm', definition: 0 },
            ]);
            return { ports: { shoulder: m.port([0, 100, 20], { rotation: quartZ, capability: 'arm.sleeve', version: 2 }) } };
        },
    });
    const Sleeve = defineModel({
        key: 'fixture/sleeve',
        build(m) {
            m.edit([
                { kind: 'add-boxy', name: 'sleeve', size: [10, 10, 10] },
                { kind: 'place', name: 'sleeve', definition: 0 },
            ]);
        },
    });
    const Humanoid = defineModel({
        key: 'fixture/humanoid',
        build(m) {
            m.edit([
                { kind: 'add-boxy', name: 'torso', size: [60, 100, 30] },
                { kind: 'place', name: 'torso', definition: 0 },
            ]);
            return { ports: { shoulder: m.port([0, 100, 20], { rotation: quartZ, capability: 'arm.sleeve', version: 2 }) } };
        },
    });
    const body = Project.create();
    body.placeModel(Humanoid, { key: 'human', local: frame });
    body.placeModel(Sleeve, { key: 'sleeve' });
    const attached = attachModel(body, 'sleeve', 'human', 'shoulder', {
        offset: { translation: [10, 0, 0] },
        capability: 'arm.sleeve',
        version: 2,
    });
    assert.equal(attached.ports !== undefined, true);
    close(center(body, 'sleeve/sleeve'), [120, 110, 0]);
    assert.equal(body.current().models().find((entry) => entry.path === 'sleeve').host, 'human');
    assert.equal(body.current().models().find((entry) => entry.path === 'sleeve').port, 'shoulder');

    assert.throws(
        () => body.attachModel('sleeve', 'human', 'missing', { capability: 'arm.sleeve', version: 2 }),
        /missing|no port/,
    );
    assert.throws(
        () => body.attachModel('sleeve', 'human', 'shoulder', { capability: 'arm.sleeve', version: 1 }),
        /version/,
    );
    assert.throws(
        () => body.attachModel('sleeve', 'human', 'shoulder', { capability: 'leg.boot', version: 2 }),
        /capability|provides/,
    );
    // A capability mismatch names the capability, not a family label.
    const plain = Project.create();
    plain.placeModel(Host, { key: 'host' });
    plain.placeModel(Sleeve, { key: 'sleeve' });
    assert.throws(() => plain.attachModel('sleeve', 'host', 'back', { capability: 'arm.sleeve' }), /arm\.sleeve|capability/);

    // Deleting an attached host without detaching is refused whole.
    const revision = body.revision;
    assert.throws(() => body.edit([{ kind: 'forget-model', path: 'human' }]), /missing host|attached|host/);
    assert.equal(body.revision, revision);
    assert.equal(center(body, 'sleeve/sleeve')[1], 110);
});

test('the workbench protocol attaches and detaches through the same native transaction', () => {
    const project = Project.create();
    project.placeModel(Host, { key: 'host' });
    project.placeModel(Plate, { key: 'sleeve' });
    const session = new WorkbenchSession(project, { sessionId: 'wardrobe-session' });
    let id = 0;
    const ask = (request) => session.handle({ id: ++id, sessionId: 'wardrobe-session', ...request });
    const attached = ask({
        type: 'model.attach',
        baseRevision: project.revision,
        child: 'sleeve',
        host: 'host',
        port: 'back',
        capability: 'back',
        version: 1,
        offset: { translation: [10, 0, 0] },
    });
    assert.equal(attached.ok, true, attached.error?.message);
    assert.equal(attached.data.revision, project.revision);
    assert.equal(attached.data.results[0].kind, 'model-attach');
    assert.deepEqual(center(project, 'sleeve/plate'), [10, 100, 20]);
    assert.equal(attached.data.canUndo, true);

    const stale = ask({ type: 'model.detach', baseRevision: 0, path: 'sleeve' });
    assert.equal(stale.ok, false);
    assert.equal(stale.error.code, 'stale_revision');
    const detached = ask({ type: 'model.detach', baseRevision: project.revision, path: 'sleeve' });
    assert.equal(detached.ok, true, detached.error?.message);
    assert.equal(detached.data.results[0].kind, 'model-detach');
    assert.equal(project.current().summary().objects.find((entry) => entry.name === 'sleeve/plate').visible, false);

    const bad = ask({ type: 'model.attach', baseRevision: project.revision, child: 'sleeve', host: 'host', port: 'missing' });
    assert.equal(bad.ok, false);
    assert.match(bad.error.message, /missing|no port/);
});

test('attachment refusals keep revision, geometry and undo history intact', () => {
    const project = Project.create();
    project.placeModel(Host, { key: 'host' });
    project.placeModel(Plate, { key: 'a' });
    project.placeModel(Plate, { key: 'b' });
    const revision = project.revision;
    const text = project.current().text;

    assert.throws(
        () => project.attachModel('a', 'host', 'back', { offset: { translation: [1, 0, 0] }, version: 9 }),
        /version/,
    );
    assert.equal(project.revision, revision);
    assert.equal(project.current().text, text);

    project.attachModel('a', 'host', 'back');
    // Second child on the same port is refused whole.
    const occupied = project.revision;
    const occupiedText = project.current().text;
    assert.throws(() => project.attachModel('b', 'host', 'back'), /already holds|port/);
    assert.equal(project.revision, occupied);
    assert.equal(project.current().text, occupiedText);
    assert.equal(project.inspectModel('b').ports.top !== undefined, true);

    // Cycle: host cannot be attached under its own child.
    assert.throws(() => project.attachModel('host', 'a', 'top'), /cycle/);
    assert.equal(project.revision, occupied);
    assert.equal(project.current().text, occupiedText);

    project.undo();
    close(center(project, 'a/plate'), [0, 0, 0]);
    project.redo();
    close(center(project, 'a/plate'), [0, 100, 20]);
});
