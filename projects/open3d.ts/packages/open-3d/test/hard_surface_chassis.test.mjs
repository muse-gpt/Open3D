/**
 * 62-E hard-surface chassis acceptance fixture.
 *
 * A parametric sheet-metal chassis is authored with public model modules:
 * a body shell with 2 mm side plates, two mounting feet whose centres are
 * functions of width, a fixed-size decal attached to a side port, and a
 * hinged leaf with a real annular barrel hole. Measurements below are taken
 * from evaluated world-space mesh vertices, not from parameter values.
 */
import assert from 'node:assert/strict';
import test from 'node:test';

import { Project, defineModel, param, quaternionFromAxisAngle } from '../dist/index.js';

const H = 160;
const D = 200;
const PLATE = 2;
const FOOT_INSET = 20;

function rotateVector(q, [x, y, z]) {
    const [qx, qy, qz, qw] = q;
    const ix = qw * x + qy * z - qz * y;
    const iy = qw * y + qz * x - qx * z;
    const iz = qw * z + qx * y - qy * x;
    const iw = -qx * x - qy * y - qz * z;
    return [
        ix * qw + iw * -qx + iy * -qz - iz * -qy,
        iy * qw + iw * -qy + iz * -qx - ix * -qz,
        iz * qw + iw * -qz + ix * -qy - iy * -qx,
    ];
}

function ringMesh(segments, outerRadius, innerRadius, height) {
    const positions = [];
    for (let i = 0; i < segments; i += 1) {
        const angle = (i / segments) * Math.PI * 2;
        const c = Math.cos(angle);
        const s = Math.sin(angle);
        positions.push([outerRadius * c, -height / 2, outerRadius * s]);
        positions.push([outerRadius * c, height / 2, outerRadius * s]);
        positions.push([innerRadius * c, -height / 2, innerRadius * s]);
        positions.push([innerRadius * c, height / 2, innerRadius * s]);
    }
    const faces = [];
    const quad = (a, b, c, d) => {
        faces.push([a, b, c], [a, c, d]);
    };
    for (let i = 0; i < segments; i += 1) {
        const j = (i + 1) % segments;
        const ob = i * 4;
        const ot = ob + 1;
        const ib = ob + 2;
        const it = ob + 3;
        const ob2 = j * 4;
        const ot2 = ob2 + 1;
        const ib2 = ob2 + 2;
        const it2 = ob2 + 3;
        quad(ob, ot, ot2, ob2); // outer cylinder
        quad(ib, ib2, it2, it); // inner hole wall
        quad(ot, it, it2, ot2); // top annulus
        quad(ob, ob2, ib2, ib); // bottom annulus
    }
    return { positions, faces };
}

const HingeLeaf = defineModel({
    key: 'hard-surface/hinge-leaf',
    params: { angle: param.scalar({ default: 0, min: 0, max: 180 }) },
    build(m, p) {
        const q = quaternionFromAxisAngle([0, 1, 0], p.angle);
        const ring = ringMesh(24, 10, 5, 20);
        m.edit([
            { kind: 'add-mesh', name: 'barrel', positions: ring.positions, faces: ring.faces },
            { kind: 'place', name: 'barrel', definition: 0 },
            { kind: 'add-boxy', name: 'leaf', size: [80, 4, 24] },
            { kind: 'place', name: 'leaf', definition: 1, transform: { translation: rotateVector(q, [40, 0, 0]), rotation: q } },
        ]);
        return { ports: { pivot: { point: [0, 0, 0] }, tip: { point: rotateVector(q, [80, 0, 0]) } } };
    },
});

const Decal = defineModel({
    key: 'hard-surface/decal',
    build(m) {
        m.edit([
            { kind: 'add-boxy', name: 'label', size: [1, 30, 50] },
            { kind: 'place', name: 'label', definition: 0 },
        ]);
        return { ports: { center: { point: [0, 0, 0] } } };
    },
});

const Chassis = defineModel({
    key: 'hard-surface/chassis',
    params: {
        width: param.length({ default: 300, min: 200, max: 600 }),
        hingeAngle: param.scalar({ default: 0, min: 0, max: 180 }),
    },
    build(m, p) {
        const half = p.width / 2;
        const footX = half - FOOT_INSET;
        m.edit([
            { kind: 'add-boxy', name: 'bottom', size: [p.width, PLATE, D] },
            { kind: 'place', name: 'bottom', definition: 0, transform: { translation: [0, PLATE / 2, 0] } },
            { kind: 'add-boxy', name: 'top', size: [p.width - 2 * PLATE, PLATE, D] },
            { kind: 'place', name: 'top', definition: 1, transform: { translation: [0, H - PLATE / 2, 0] } },
            { kind: 'add-boxy', name: 'back', size: [p.width - 2 * PLATE, H - 2 * PLATE, PLATE] },
            { kind: 'place', name: 'back', definition: 2, transform: { translation: [0, H / 2, -D / 2 + PLATE / 2] } },
            { kind: 'add-boxy', name: 'side.L', size: [PLATE, H - 2 * PLATE, D] },
            { kind: 'place', name: 'side.L', definition: 3, transform: { translation: [-(half - PLATE / 2), H / 2, 0] } },
            { kind: 'add-boxy', name: 'side.R', size: [PLATE, H - 2 * PLATE, D] },
            { kind: 'place', name: 'side.R', definition: 4, transform: { translation: [half - PLATE / 2, H / 2, 0] } },
            { kind: 'add-boxy', name: 'foot.L', size: [20, 10, 20] },
            { kind: 'place', name: 'foot.L', definition: 5, transform: { translation: [-footX, -5, 0] } },
            { kind: 'add-boxy', name: 'foot.R', size: [20, 10, 20] },
            { kind: 'place', name: 'foot.R', definition: 6, transform: { translation: [footX, -5, 0] } },
        ]);
        // Real bevel modifier on the top panel: evaluated topology must gain vertices.
        m.edit([{ kind: 'modifier-add', definition: 1, modifier: { kind: 'bevel', edges: [[3, 7], [7, 6], [6, 2], [2, 3]], width: 0.8, segments: 1 } }]);
        const side = m.port([half, H / 2, 0]);
        const hingePort = m.port([half + 12, H / 2, D / 2]);
        const decal = m.place(Decal, { key: 'decal', at: side, local: { translation: [0.5, 0, 20] } });
        const hinge = m.place(HingeLeaf, { key: 'hinge', params: { angle: p.hingeAngle }, at: hingePort });
        return {
            ports: {
                sideRight: side,
                hinge: hinge.ports.pivot,
                hingeTip: hinge.ports.tip,
                decalCenter: decal.ports.center,
                footLeft: m.port([-footX, -5, 0]),
                footRight: m.port([footX, -5, 0]),
            },
        };
    },
});

function instanceSnapshot(project, prefix) {
    const raw = JSON.parse(project.current().text);
    const objects = raw.objects.filter((entry) => entry.name.startsWith(`${prefix}/`));
    const ids = new Set(objects.map((entry) => entry.definition));
    const definitions = raw.definitions.filter((entry) => ids.has(entry.id));
    const summary = project.current().summary().objects.filter((entry) => entry.name.startsWith(`${prefix}/`));
    return { objects, definitions, summary };
}

function bounds(points) {
    const min = [Infinity, Infinity, Infinity];
    const max = [-Infinity, -Infinity, -Infinity];
    for (const point of points) {
        for (let axis = 0; axis < 3; axis += 1) {
            min[axis] = Math.min(min[axis], point[axis]);
            max[axis] = Math.max(max[axis], point[axis]);
        }
    }
    return { min, max, center: min.map((value, axis) => (value + max[axis]) / 2), size: min.map((value, axis) => max[axis] - value) };
}

function measureChassis(project, prefix) {
    const raw = JSON.parse(project.current().text);
    const summary = project.current().summary();
    const summaryObject = (name) => {
        const found = summary.objects.find((entry) => entry.name === `${prefix}/${name}`);
        assert.ok(found, `${prefix}/${name} exists`);
        // The world bounds are computed from evaluated vertices, including
        // modifier stacks and model attachment transforms.
        const min = found.worldBounds.min;
        const max = found.worldBounds.max;
        return {
            center: min.map((value, axis) => (value + max[axis]) / 2),
            size: min.map((value, axis) => max[axis] - value),
            min,
            max,
        };
    };
    const sideL = summaryObject('side.L');
    const sideR = summaryObject('side.R');
    const footL = summaryObject('foot.L');
    const footR = summaryObject('foot.R');
    const top = summaryObject('top');
    const barrel = summaryObject('hinge/barrel');
    const leaf = summaryObject('hinge/leaf');
    const decal = summaryObject('decal/label');
    const pivot = barrel.center;
    const leafVector = [leaf.center[0] - pivot[0], leaf.center[2] - pivot[2]];
    const angleDegrees = (Math.atan2(-leafVector[1], leafVector[0]) * 180) / Math.PI;
    const barrelObject = raw.objects.find((entry) => entry.name === `${prefix}/hinge/barrel`);
    const localBarrel = project.current().vertices(barrelObject.definition).map((vertex) => vertex.position);
    const localCenter = bounds(localBarrel).center;
    const radii = localBarrel.map(([x, , z]) => Math.hypot(x - localCenter[0], z - localCenter[2]));
    const topObject = raw.objects.find((entry) => entry.name === `${prefix}/top`);
    const topPreview = summary.previews.find((preview) => preview.definition === topObject.definition);
    return {
        width: sideR.max[0] - sideL.min[0],
        sideThickness: [sideL.size[0], sideR.size[0]],
        sideHeight: sideR.size[1],
        sideDepth: sideR.size[2],
        topBounds: top,
        footCenters: [footL.center[0], footR.center[0]],
        footSize: footL.size,
        holeCenter: pivot,
        holeRadiusMin: Math.min(...radii),
        holeRadiusMax: Math.max(...radii),
        leafCenter: leaf.center,
        leafAngleDegrees: angleDegrees,
        decalSize: decal.size,
        decalCenter: decal.center,
        topVertexCount: topPreview?.evaluatedVertices ?? 0,
        topFaceCount: topPreview?.evaluatedFaces ?? 0,
        ports: project.inspectModel(prefix).ports,
    };
}

function near(actual, expected, tolerance, label) {
    assert.ok(Math.abs(actual - expected) <= tolerance, `${label}: ${actual} vs ${expected} (tol ${tolerance})`);
}

test('parametric chassis width, feet, side plates, decal, hinges and rollback are measured from evaluated meshes', () => {
    const project = Project.create();
    const first = project.placeModel(Chassis, { key: 'chassis.A', params: { width: 300, hingeAngle: 0 } });
    const second = project.placeModel(Chassis, { key: 'chassis.B', params: { width: 300, hingeAngle: 0 } });
    assert.equal(first.path, 'chassis.A');
    assert.equal(second.path, 'chassis.B');
    const secondBefore = instanceSnapshot(project, 'chassis.B');
    const before = measureChassis(project, 'chassis.A');
    near(before.width, 300, 0.1, 'initial width');
    assert.deepEqual(before.sideThickness.map((value) => Math.round(value * 1000) / 1000), [2, 2], 'side plates are 2 mm');
    near(before.sideHeight, H - 4, 0.1, 'side plate height');
    near(before.sideDepth, D, 0.1, 'side plate depth');
    assert.ok(before.topVertexCount > 8, 'the evaluated bevel modifier adds real geometry vertices');
    near(before.footCenters[0], -130, 0.1, 'left foot centre X');
    near(before.footCenters[1], 130, 0.1, 'right foot centre X');
    near(before.holeRadiusMin, 5, 0.01, 'hinge hole inner radius');
    near(before.holeRadiusMax, 10, 0.01, 'hinge barrel outer radius');
    near(before.leafAngleDegrees, 0, 0.1, 'hinge angle at 0 degrees');
    near(before.decalSize[0], 1, 0.001, 'decal thickness');
    near(before.decalSize[1], 30, 0.001, 'decal height');
    near(before.decalSize[2], 50, 0.001, 'decal width');

    // Width 300 → 360: only A changes; B is byte-for-byte identical.
    project.reconfigureModel('chassis.A', Chassis, { width: 360, hingeAngle: 0 });
    const wider = measureChassis(project, 'chassis.A');
    near(wider.width, 360, 0.1, 'widened shell width');
    assert.ok(wider.topVertexCount > 8, 'the bevel remains evaluated after width rebuild');
    assert.deepEqual(wider.sideThickness.map((value) => Math.round(value * 1000) / 1000), [2, 2], 'side plate thickness holds at 360');
    near(wider.footCenters[0], -160, 0.1, 'left foot centre X at 360');
    near(wider.footCenters[1], 160, 0.1, 'right foot centre X at 360');
    near(wider.holeCenter[0], 192, 0.1, 'hinge hole centre tracks widened side');
    near(wider.decalCenter[0], 180.5, 0.1, 'decal stays attached to the outer side face');
    near(wider.decalSize[0], 1, 0.001, 'decal thickness does not stretch');
    near(wider.decalSize[1], 30, 0.001, 'decal height does not stretch');
    near(wider.decalSize[2], 50, 0.001, 'decal width does not stretch');
    assert.deepEqual(wider.ports.decalCenter.point, [180.5, 80, 20], 'decal port follows the side port');
    assert.deepEqual(instanceSnapshot(project, 'chassis.B'), secondBefore, 'second instance keeps its geometry unchanged');

    // Hinge 0 → 45 → 100 by rebuilding only the nested hinge module.
    for (const angle of [45, 100]) {
        project.model.reconfigure('chassis.A/hinge', { params: { angle } });
        const measured = measureChassis(project, 'chassis.A');
        near(measured.leafAngleDegrees, angle, 0.1, `hinge leaf angle at ${angle}`);
        near(measured.holeCenter[0], wider.holeCenter[0], 0.01, 'hinge barrel hole stays at pivot');
        near(measured.holeCenter[2], wider.holeCenter[2], 0.01, 'hinge barrel hole Z stays at pivot');
        near(measured.leafCenter[0] - measured.holeCenter[0], 40 * Math.cos((angle * Math.PI) / 180), 0.1, 'leaf centre follows rotation X');
        near(measured.leafCenter[2] - measured.holeCenter[2], -40 * Math.sin((angle * Math.PI) / 180), 0.1, 'leaf centre follows rotation Z');
        const tip = project.inspectModel('chassis.A').ports.hingeTip.point;
        near(tip[0], measured.holeCenter[0] + 80 * Math.cos((angle * Math.PI) / 180), 0.1, 'forwarded hinge tip X');
        near(tip[2], measured.holeCenter[2] - 80 * Math.sin((angle * Math.PI) / 180), 0.1, 'forwarded hinge tip Z');
        assert.deepEqual(instanceSnapshot(project, 'chassis.B'), secondBefore, 'second instance hinge remains unchanged');
    }

    // Invalid width is refused without revision, parameters or geometry changes.
    const revision = project.revision;
    const priorText = project.current().text;
    assert.throws(() => project.reconfigureModel('chassis.A', Chassis, { width: 999, hingeAngle: 0 }), /above 600/);
    assert.equal(project.revision, revision, 'invalid dimensions roll back the batch');
    assert.equal(project.current().text, priorText, 'invalid dimensions leave canonical document untouched');
    assert.equal(project.inspectModel('chassis.A').params.width, 360);
    assert.equal(project.inspectModel('chassis.A/hinge').params.angle, 100);

    // Reopen and continue with a third width without touching instance B.
    const reopened = Project.open(project.current().text);
    assert.equal(reopened.inspectModel('chassis.A').params.width, 360);
    assert.equal(reopened.inspectModel('chassis.A/hinge').params.angle, 100);
    reopened.reconfigureModel('chassis.A', Chassis, { width: 400, hingeAngle: 0 });
    const third = measureChassis(reopened, 'chassis.A');
    near(third.width, 400, 0.1, 'third width after reopen');
    assert.deepEqual(third.sideThickness.map((value) => Math.round(value * 1000) / 1000), [2, 2], 'side plate thickness holds after reopen');
    near(third.footCenters[0], -180, 0.1, 'left foot centre X at 400');
    near(third.footCenters[1], 180, 0.1, 'right foot centre X at 400');
    near(third.leafAngleDegrees, 100, 0.1, 'root parameter rebuild keeps the authored nested hinge angle');
    near(third.decalSize[1], 30, 0.001, 'decal height holds after reopen rebuild');
    assert.deepEqual(instanceSnapshot(reopened, 'chassis.B'), secondBefore, 'second instance survives reopen unchanged');
    reopened.undo();
    assert.equal(reopened.inspectModel('chassis.A').params.width, 360, 'one undo restores the pre-reopen width');
    near(measureChassis(reopened, 'chassis.A').width, 360, 0.1, 'undo restores evaluated width');
});

test('root width rebuild keeps explicitly authored nested hinge parameters across save and undo', () => {
    const project = new Project();
    project.placeModel(Chassis, { key: 'chassis.A', params: { width: 300, hingeAngle: 0 } });
    project.model.reconfigure('chassis.A/hinge', { params: { angle: 100 } });
    near(measureChassis(project, 'chassis.A').leafAngleDegrees, 100, 0.1, 'nested hinge starts at 100');
    project.reconfigureModel('chassis.A', Chassis, { width: 360 });
    let measured = measureChassis(project, 'chassis.A');
    near(measured.width, 360, 0.1, 'width-only rebuild changes width');
    near(measured.leafAngleDegrees, 100, 0.1, 'width-only rebuild keeps nested hinge at 100');
    const reopened = Project.open(project.current().text);
    reopened.reconfigureModel('chassis.A', Chassis, { width: 400 });
    measured = measureChassis(reopened, 'chassis.A');
    near(measured.width, 400, 0.1, 'reopened width rebuild changes width');
    near(measured.leafAngleDegrees, 100, 0.1, 'reopened width rebuild keeps nested hinge at 100');
    reopened.model.reconfigure('chassis.A/hinge', { resetParams: ['angle'] });
    near(measureChassis(reopened, 'chassis.A').leafAngleDegrees, 0, 0.1, 'explicit reset returns nested hinge to inherited parent angle');
    reopened.undo();
    near(measureChassis(reopened, 'chassis.A').leafAngleDegrees, 100, 0.1, 'undo restores authored nested angle');
});

test('missing nested targets reject before writing any revision or history', () => {
    const project = new Project();
    project.placeModel(Chassis, { key: 'chassis.A', params: { width: 300, hingeAngle: 0 } });
    const revision = project.revision;
    const text = project.current().text;
    const canUndo = project.canUndo;
    const canRedo = project.canRedo;
    assert.throws(() => project.model.reconfigure('chassis.A/missing-hinge', { params: { angle: 45 } }), /missing-hinge/);
    assert.equal(project.revision, revision, 'rejected nested target consumes no revision');
    assert.equal(project.current().text, text, 'rejected nested target leaves the document byte-identical');
    assert.equal(project.canUndo, canUndo, 'rejected nested target leaves the undo stack unchanged');
    assert.equal(project.canRedo, canRedo, 'rejected nested target leaves the redo stack unchanged');
});