/**
 * Exchange and shading regressions through the public SDK: authored GLB
 * normals, alpha modes, double-sided culling, cutoffs and linear blending.
 */
import assert from 'node:assert/strict';
import test from 'node:test';
import { deflateSync, inflateSync } from 'node:zlib';

import { Project, importAsset, importVrmaMotion } from '../dist/index.js';

function crc32(bytes) {
    let value = 0xffffffff;
    for (const byte of bytes) {
        value ^= byte;
        for (let bit = 0; bit < 8; bit += 1) value = (value >>> 1) ^ (0xedb88320 & -(value & 1));
    }
    return (value ^ 0xffffffff) >>> 0;
}

function chunk(type, data) {
    const head = Buffer.alloc(4);
    head.writeUInt32BE(data.length);
    const body = Buffer.concat([Buffer.from(type, 'latin1'), data]);
    const tail = Buffer.alloc(4);
    tail.writeUInt32BE(crc32(body));
    return Buffer.concat([head, body, tail]);
}

function onePixelPng(rgba) {
    return Buffer.concat([
        Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
        chunk('IHDR', Buffer.from([0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0])),
        chunk('IDAT', deflateSync(Buffer.from([0, ...rgba]))),
        chunk('IEND', Buffer.alloc(0)),
    ]);
}

function buildGlb(json, binary) {
    const jsonBytes = Buffer.from(JSON.stringify(json), 'utf8');
    const jsonChunk = Buffer.concat([jsonBytes, Buffer.alloc((4 - (jsonBytes.length % 4)) % 4, 0x20)]);
    const binaryChunk = Buffer.concat([binary, Buffer.alloc((4 - (binary.length % 4)) % 4, 0)]);
    const total = 12 + 8 + jsonChunk.length + (binaryChunk.length ? 8 + binaryChunk.length : 0);
    const file = Buffer.alloc(total);
    file.writeUInt32LE(0x46546c67, 0);
    file.writeUInt32LE(2, 4);
    file.writeUInt32LE(total, 8);
    file.writeUInt32LE(jsonChunk.length, 12);
    file.writeUInt32LE(0x4e4f534a, 16);
    jsonChunk.copy(file, 20);
    if (binaryChunk.length) {
        file.writeUInt32LE(binaryChunk.length, 20 + jsonChunk.length);
        file.writeUInt32LE(0x004e4942, 24 + jsonChunk.length);
        binaryChunk.copy(file, 28 + jsonChunk.length);
    }
    return file;
}

function parseGlb(bytes) {
    const buffer = Buffer.from(bytes);
    const jsonLength = buffer.readUInt32LE(12);
    const json = JSON.parse(buffer.subarray(20, 20 + jsonLength).toString('utf8'));
    const binaryStart = 20 + jsonLength;
    const binaryLength = binaryStart + 8 <= buffer.length ? buffer.readUInt32LE(binaryStart) : 0;
    const binary = binaryLength ? buffer.subarray(binaryStart + 8, binaryStart + 8 + binaryLength) : Buffer.alloc(0);
    return { buffer, json, binary };
}

function accessorFloats(glb, accessorIndex, components) {
    const { json, binary } = parseGlb(glb);
    const accessor = json.accessors[accessorIndex];
    const view = json.bufferViews[accessor.bufferView];
    const offset = (view.byteOffset ?? 0) + (accessor.byteOffset ?? 0);
    const stride = view.byteStride ?? components * 4;
    const values = [];
    for (let index = 0; index < accessor.count; index += 1) {
        for (let axis = 0; axis < components; axis += 1) {
            values.push(binary.readFloatLE(offset + index * stride + axis * 4));
        }
    }
    return values;
}

function mutateGlb(glb, mutate) {
    const { json, binary } = parseGlb(glb);
    mutate(json);
    return buildGlb(json, binary);
}

function decodePng(bytes) {
    const buffer = Buffer.from(bytes);
    let at = 8;
    let width = 0;
    let height = 0;
    const idat = [];
    while (at + 12 <= buffer.length) {
        const length = buffer.readUInt32BE(at);
        const type = buffer.subarray(at + 4, at + 8).toString('latin1');
        const data = buffer.subarray(at + 8, at + 8 + length);
        if (type === 'IHDR') {
            width = data.readUInt32BE(0);
            height = data.readUInt32BE(4);
        }
        else if (type === 'IDAT') {
            idat.push(data);
        }
        at += 12 + length;
    }
    const raw = inflateSync(Buffer.concat(idat));
    const stride = width * 4;
    const out = Buffer.alloc(height * stride);
    for (let y = 0; y < height; y += 1) {
        const filter = raw[y * (stride + 1)];
        const row = raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1));
        for (let x = 0; x < stride; x += 1) {
            const left = x >= 4 ? out[y * stride + x - 4] : 0;
            const up = y > 0 ? out[(y - 1) * stride + x] : 0;
            const upperLeft = x >= 4 && y > 0 ? out[(y - 1) * stride + x - 4] : 0;
            let value = row[x];
            if (filter === 1) value += left;
            else if (filter === 2) value += up;
            else if (filter === 3) value += Math.floor((left + up) / 2);
            else if (filter === 4) {
                const estimate = left + up - upperLeft;
                const pa = Math.abs(estimate - left);
                const pb = Math.abs(estimate - up);
                const pc = Math.abs(estimate - upperLeft);
                value += pa <= pb && pa <= pc ? left : pb <= pc ? up : upperLeft;
            }
            out[y * stride + x] = value & 0xff;
        }
    }
    return {
        width,
        height,
        pixel(x, y) {
            const index = (y * width + x) * 4;
            return [out[index], out[index + 1], out[index + 2], out[index + 3]];
        },
    };
}

function authoredNormalGlb(turned) {
    const positions = [
        [-0.8, -0.8, 0], [0.8, -0.8, 0], [0.8, 0.8, 0],
        [-0.8, -0.8, 0], [0.8, 0.8, 0], [-0.8, 0.8, 0],
    ];
    const normals = turned
        ? [[0, 0, 1], [0, 0, 1], [0, 0, 1], [0.6, 0, 0.8], [0.6, 0, 0.8], [0.6, 0, 0.8]]
        : Array.from({ length: 6 }, () => [0, 0, 1]);
    const indices = [0, 1, 2, 3, 4, 5];
    const positionBytes = Buffer.alloc(positions.length * 12);
    positions.flat().forEach((value, index) => positionBytes.writeFloatLE(value, index * 4));
    const normalBytes = Buffer.alloc(normals.length * 12);
    normals.flat().forEach((value, index) => normalBytes.writeFloatLE(value, index * 4));
    const indexBytes = Buffer.alloc(indices.length * 2);
    indices.forEach((value, index) => indexBytes.writeUInt16LE(value, index * 2));
    const binary = Buffer.concat([positionBytes, normalBytes, indexBytes]);
    return buildGlb(
        {
            asset: { version: '2.0' },
            scene: 0,
            scenes: [{ nodes: [0] }],
            nodes: [{ name: 'plane', mesh: 0 }],
            meshes: [{ name: 'plane', primitives: [{ attributes: { POSITION: 0, NORMAL: 1 }, indices: 2 }] }],
            buffers: [{ byteLength: binary.length }],
            bufferViews: [
                { buffer: 0, byteOffset: 0, byteLength: positionBytes.length, target: 34962 },
                { buffer: 0, byteOffset: positionBytes.length, byteLength: normalBytes.length, target: 34962 },
                { buffer: 0, byteOffset: positionBytes.length + normalBytes.length, byteLength: indexBytes.length, target: 34963 },
            ],
            accessors: [
                { bufferView: 0, componentType: 5126, count: 6, type: 'VEC3', min: [-0.8, -0.8, 0], max: [0.8, 0.8, 0] },
                { bufferView: 1, componentType: 5126, count: 6, type: 'VEC3' },
                { bufferView: 2, componentType: 5123, count: 6, type: 'SCALAR' },
            ],
        },
        binary,
    );
}

const orthoCamera = { eye: [0, 0, 5000], target: [0, 0, 0], projection: { kind: 'orthographic', verticalSize: 2700 } };
const shade = { ambient: 1, background: [3, 5, 7] };

function exportedNormals(document) {
    const glb = document.exportGlb();
    const { json } = parseGlb(glb);
    return { glb, json, normals: accessorFloats(glb, json.meshes[0].primitives[0].attributes.NORMAL, 3) };
}

test('authored GLB normals round-trip through save reopen export and drive shading', async () => {
    const turned = await importAsset({ format: 'glb', source: authoredNormalGlb(true) });
    const plain = await importAsset({ format: 'glb', source: authoredNormalGlb(false) });
    assert.equal(turned.project.current().summary().counts.vertices, 4, 'shared positions merge while corner normals stay per corner');
    const first = exportedNormals(turned.project.current());
    for (const [index, expected] of [[0, [0, 0, 1]], [1, [0, 0, 1]], [2, [0, 0, 1]], [3, [0.6, 0, 0.8]], [4, [0.6, 0, 0.8]], [5, [0.6, 0, 0.8]]]) {
        for (let axis = 0; axis < 3; axis += 1) {
            assert.ok(Math.abs(first.normals[index * 3 + axis] - expected[axis]) < 1e-6, `corner ${index} normal ${first.normals.slice(index * 3, index * 3 + 3)}`);
        }
    }
    const reopened = Project.open(turned.project.current().text);
    const second = exportedNormals(reopened.current());
    assert.deepEqual(second.normals, first.normals, 'save and cold reopen keep authored normals');

    const options = { camera: orthoCamera, width: 64, height: 64, passes: ['normals', 'clay'] };
    const plainImage = plain.project.current().render(options);
    const turnedImage = turned.project.current().render(options);
    assert.equal(plainImage.coveredPixels, turnedImage.coveredPixels, 'authored normals never change coverage');
    const plainNormals = decodePng(plainImage.png('normals'));
    const turnedNormals = decodePng(turnedImage.png('normals'));
    assert.deepEqual(plainNormals.pixel(48, 48), turnedNormals.pixel(48, 48), 'the unmodified triangle keeps its normal');
    assert.notDeepEqual(plainNormals.pixel(16, 16), turnedNormals.pixel(16, 16), 'the authored triangle changes its normal pixel');
    assert.ok(turnedNormals.pixel(16, 16)[0] > plainNormals.pixel(16, 16)[0] + 50, 'the authored +X normal turns toward +X');
    const plainClay = decodePng(plainImage.png('clay'));
    const turnedClay = decodePng(turnedImage.png('clay'));
    assert.deepEqual(plainClay.pixel(48, 48), turnedClay.pixel(48, 48), 'unmodified shading stays identical');
    assert.notDeepEqual(plainClay.pixel(16, 16), turnedClay.pixel(16, 16), 'authored normals drive clay shading');
});

function templateQuad({ texture = null, reversed = false } = {}) {
    const project = Project.create();
    const faces = reversed ? [[0, 2, 1]] : [[0, 1, 2]];
    const positions = [[-10, -10, 0], [10, -10, 0], [0, 10, 0]];
    const commands = [
        { kind: 'add-mesh', name: 'plane', positions, faces },
        { kind: 'place', name: 'plane', definition: 0 },
    ];
    if (texture) {
        commands.push(
            { kind: 'set-uvs', definition: 0, samples: [{ face: 0, corner: 0, uv: [0, 0] }, { face: 0, corner: 1, uv: [1, 0] }, { face: 0, corner: 2, uv: [0.5, 1] }] },
            { kind: 'texture-add', name: 'map', data: texture.toString('base64') },
            { kind: 'texture-assign', slot: 0, texture: 0 },
        );
    }
    project.edit(commands);
    return project;
}

async function importMutated(project, mutate) {
    const glb = Buffer.from(project.current().exportGlb());
    const mutated = mutateGlb(glb, mutate);
    return importAsset({ format: 'glb', source: mutated });
}

function renderMaterial(document, size = 32, verticalSize = 40) {
    const image = document.render({
        camera: { eye: [0, 0, 5000], target: [0, 0, 0], projection: { kind: 'orthographic', verticalSize } },
        width: size,
        height: size,
        passes: ['material'],
        shade,
    });
    return decodePng(image.png('material'));
}

test('GLB material factors, MASK cutoffs, double-sided culling and BLEND layers render natively', async () => {
    // Base texture times a half linear factor; then a flat half red factor.
    const textured = templateQuad({ texture: onePixelPng([0, 255, 0, 255]) });
    const mapped = await importMutated(textured, (json) => {
        json.materials[0].pbrMetallicRoughness.baseColorFactor = [0, 0.5, 0, 1];
    });
    assert.deepEqual(renderMaterial(mapped.project.current()).pixel(16, 16), [0, 188, 0, 255], 'texture green times half factor is 188');
    const flat = templateQuad();
    const tinted = await importMutated(flat, (json) => {
        json.materials[0].pbrMetallicRoughness.baseColorFactor = [0.5, 0, 0, 1];
    });
    assert.deepEqual(renderMaterial(tinted.project.current()).pixel(16, 16), [188, 0, 0, 255], 'untextured half red factor is 188');

    // A reversed triangle is culled unless the GLB material is double sided.
    const reversed = templateQuad({ reversed: true });
    const culled = await importMutated(reversed, (json) => {
        json.materials[0].pbrMetallicRoughness.baseColorFactor = [1, 0, 0, 1];
    });
    assert.deepEqual(renderMaterial(culled.project.current()).pixel(16, 16), [3, 5, 7, 255], 'single-sided back face shows background');
    const doubled = await importMutated(reversed, (json) => {
        json.materials[0].pbrMetallicRoughness.baseColorFactor = [1, 0, 0, 1];
        json.materials[0].doubleSided = true;
    });
    assert.deepEqual(renderMaterial(doubled.project.current()).pixel(16, 16), [255, 0, 0, 255], 'double-sided back face shows red');

    // Two planes at different depths exercise MASK and BLEND with two materials.
    const layers = Project.create();
    layers.edit([
        { kind: 'add-mesh', name: 'quad', positions: [[-10, -10, 0], [10, -10, 0], [10, 10, 0], [-10, 10, 0]], faces: [[0, 1, 2, 3]] },
        { kind: 'place', name: 'near', definition: 0, transform: { translation: [0, 0, 100] } },
        { kind: 'place', name: 'far', definition: 0, transform: { translation: [0, 0, 0] } },
        { kind: 'add-material', name: 'near-red', color: '#ff0000' },
        { kind: 'add-material', name: 'far-blue', color: '#0000ff' },
        { kind: 'override-material', object: 0, slot: 0, material: 1 },
        { kind: 'override-material', object: 1, slot: 0, material: 2 },
    ]);
    const base = Buffer.from(layers.current().exportGlb());
    const mask = (cutoff) =>
        importMutated({ current: () => ({ exportGlb: () => base }) }, (json) => {
            const near = json.materials.find((material) => material.name === 'near-red');
            const far = json.materials.find((material) => material.name === 'far-blue');
            near.alphaMode = 'MASK';
            near.alphaCutoff = cutoff;
            near.pbrMetallicRoughness.baseColorFactor = [1, 0, 0, 0.25];
            far.pbrMetallicRoughness.baseColorFactor = [0, 0, 1, 1];
        });
    assert.deepEqual(renderMaterial((await mask(0.5)).project.current()).pixel(16, 16), [0, 0, 255, 255], 'masked near plane is discarded before depth');
    assert.deepEqual(renderMaterial((await mask(0.2)).project.current()).pixel(16, 16), [255, 0, 0, 255], 'a higher cutoff keeps the near plane');
    const blend = await importMutated({ current: () => ({ exportGlb: () => base }) }, (json) => {
        const near = json.materials.find((material) => material.name === 'near-red');
        const far = json.materials.find((material) => material.name === 'far-blue');
        near.alphaMode = 'BLEND';
        near.pbrMetallicRoughness.baseColorFactor = [1, 0, 0, 0.5];
        far.pbrMetallicRoughness.baseColorFactor = [0, 0, 1, 1];
    });
    assert.deepEqual(renderMaterial(blend.project.current()).pixel(16, 16), [188, 0, 188, 255], 'half red blends over blue in linear space');
});


function vrmMaterialPlane() {
    const plane = templateQuad();
    return mutateGlb(Buffer.from(plane.current().exportGlb()), (json) => {
        const material = json.meshes[0].primitives[0].material;
        json.materials[material].alphaMode = 'MASK';
        json.materials[material].pbrMetallicRoughness.baseColorFactor = [1, 0, 0, 1];
        const pose = color => ({ materialColorBinds: [{ material, type: 'color', targetValue: color }] });
        json.extensions = { VRMC_vrm: { specVersion: '1.0', expressions: { preset: {
            happy: pose([0, 1, 0, 1]), blink: pose([1, 0, 0, 0]),
        } } } };
    });
}

test('a VRM material-only pose changes colour and pick coverage after reopening', async () => {
    const imported = await importAsset({ format: 'vrm', source: vrmMaterialPlane() });
    assert.equal(imported.report.animations, 2);
    const project = Project.open(Buffer.from(imported.project.save()).toString("utf8"));
    const document = project.current();
    const camera = { eye: [0, 0, 5000], target: [0, 0, 0], projection: { kind: 'orthographic', verticalSize: 40 } };
    const bounds = { camera, width: 32, height: 32 };
    const render = clip => decodePng(document.render({ ...bounds, clip, passes: ['material'], shade }).png('material')).pixel(16, 16);
    const pick = clip => document.pick({ ...bounds, clip, x: 16, y: 16 }).hit;
    const happy = { name: 'VRM:happy', frame: 0 }, blink = { name: 'VRM:blink', frame: 0 };
    assert.deepEqual(render(undefined), [255, 0, 0, 255]);
    assert.deepEqual(render(happy), [0, 255, 0, 255]);
    assert.deepEqual(render(blink), [3, 5, 7, 255]);
    assert.ok(pick(undefined));
    assert.equal(pick(happy).object, pick(undefined).object);
    assert.equal(pick(happy).material, pick(undefined).material);
    assert.equal(pick(blink), null);
    assert.deepEqual(render(undefined), [255, 0, 0, 255]);
});


function cubicSmileAction() {
    // Zero endpoints and opposing tangents give w(t) = 4t(1-t). Linear
    // fallback would leave the surface unchanged at every sample.
    const binary = Buffer.alloc(80);
    [0, 1, ...[0, 0, 4, -4, 0, 0].flatMap(x => [x, 0, 0])].forEach((x, i) => binary.writeFloatLE(x, 4 * i));
    return buildGlb({
        asset: { version: '2.0' }, nodes: [{}], scenes: [{ nodes: [0] }], scene: 0,
        extensionsUsed: ['VRMC_vrm_animation'],
        extensions: { VRMC_vrm_animation: { specVersion: '1.0', expressions: { preset: { happy: { node: 0 } } } } },
        buffers: [{ byteLength: binary.length }],
        bufferViews: [{ buffer: 0, byteLength: 8 }, { buffer: 0, byteOffset: 8, byteLength: 72 }],
        accessors: [
            { bufferView: 0, componentType: 5126, count: 2, type: 'SCALAR', min: [0], max: [1] },
            { bufferView: 1, componentType: 5126, count: 6, type: 'VEC3' },
        ],
        animations: [{ samplers: [{ input: 0, output: 1, interpolation: 'CUBICSPLINE' }],
            channels: [{ sampler: 0, target: { node: 0, path: 'translation' } }] }],
    }, binary);
}

test('a native VRMA action preserves cubic seconds and one undoable material performance', async () => {
    const action = cubicSmileAction();
    const { project } = await importAsset({ format: 'vrm', source: vrmMaterialPlane() });
    const name = 'timed smile';
    const revision = project.revision;
    assert.throws(() => importVrmaMotion(project, action, { name, take: 1 }), /no take/);
    assert.equal(project.revision, revision);
    const result = importVrmaMotion(project, action, { name, strict: true });
    assert.equal(result.clip.length, 30);
    assert.deepEqual(result.warnings, []);
    assert.equal(project.revision, revision + 1);
    project.undo();
    assert.throws(() => project.evaluate({ clip: { name, frame: 0 } }), /no clip/);
    project.redo();

    const reopened = Project.open(Buffer.from(project.save()).toString('utf8'));
    const camera = { eye: [0, 0, 5000], target: [0, 0, 0], projection: { kind: 'orthographic', verticalSize: 40 } };
    function pixel(frame, fps) {
        const image = reopened.render({ camera, width: 32, height: 32, passes: ['material'], shade, clip: { name, frame, fps } });
        return decodePng(image.png('material')).pixel(16, 16);
    }
    assert.deepEqual(pixel(0, 24), [255, 0, 0, 255]);
    assert.deepEqual(pixel(6, 24), [137, 225, 0, 255]); // sRGB readback of linear [0.25, 0.75, 0]
    assert.deepEqual(pixel(7.5, 30), pixel(6, 24));
    assert.deepEqual(pixel(12, 24), [0, 255, 0, 255]);
    assert.deepEqual(pixel(24, 24), [255, 0, 0, 255]);
});

test('MToon rim and MatCap colors follow a VRMA action without changing coverage', async () => {
    const plane = templateQuad({ texture: onePixelPng([255, 255, 255, 0]) });
    const glb = Buffer.from(plane.current().exportGlb());
    const carrier = (matcap = true) => mutateGlb(glb, json => {
        const material = json.meshes[0].primitives[0].material;
        const record = json.materials[material];
        const matcapTexture = record.pbrMetallicRoughness.baseColorTexture;
        delete record.pbrMetallicRoughness.baseColorTexture;
        record.pbrMetallicRoughness.baseColorFactor = [0, 0, 0, 1];
        record.alphaMode = 'MASK';
        record.extensions = { VRMC_materials_mtoon: { specVersion: '1.0', matcapFactor: [0, 0, 0],
            parametricRimFresnelPowerFactor: 1, parametricRimLiftFactor: 0.5,
            ...(matcap ? { matcapTexture } : {}),
        } };
        json.extensions = { VRMC_vrm: { specVersion: '1.0', expressions: { preset: { happy: {
            materialColorBinds: [{ material, type: 'rimColor', targetValue: [1, 0, 0, 0] },
                { material, type: 'matcapColor', targetValue: [0, 1, 0, 0] }],
        } } } } };
    });
    await assert.rejects(importAsset({ format: 'vrm', source: carrier(false), strict: true }), /matcapColor/);
    const preview = await importAsset({ format: 'vrm', source: carrier(false), strict: false });
    assert.equal(preview.report.animations, 0, 'no partial preset when one channel cannot bind');
    assert.ok(preview.vrm.losses.some(loss => loss.includes('matcapColor')));

    const { project } = await importAsset({ format: 'vrm', source: carrier(), strict: true });
    const { clip } = importVrmaMotion(project, cubicSmileAction(), { name: 'pulse', strict: true });
    const doc = Project.open(Buffer.from(project.save()).toString('utf8')).current();
    const camera = { eye: [0, 0, 5000], target: [0, 0, 0], projection: { kind: 'orthographic', verticalSize: 40 } };
    const opts = { camera, width: 33, height: 33 };
    const render = clip => doc.render({ ...opts, shade, clip, passes: ['toon', 'objectId'] });
    const center = image => decodePng(image.png('toon')).pixel(16, 16);
    const rest = render(undefined);
    const posed = render({ name: 'VRM:happy', frame: 0 });
    const sampled = render({ name: clip.name, frame: 6, fps: 24 });
    // Facing normal: the red rim multiplier is 0.5, and the white MatCap samples one.
    assert.deepEqual(center(rest), [0, 0, 0, 255]);
    assert.deepEqual(center(posed), [188, 255, 0, 255]);
    assert.deepEqual(center(sampled), [165, 225, 0, 255]); // linear [0.375, 0.75, 0]
    assert.deepEqual(center(render({ name: clip.name, frame: 7.5, fps: 30 })), center(sampled));
    assert.deepEqual(center(render({ name: clip.name, frame: 24, fps: 24 })), center(rest));
    assert.deepEqual(center(render(undefined)), center(rest));
    assert.deepEqual(posed.png('objectId'), rest.png('objectId'));
    assert.deepEqual(sampled.png('objectId'), rest.png('objectId'));
    const hit = clip => doc.pick({ ...opts, x: 16, y: 16, clip }).hit;
    assert.ok(hit(undefined));
    assert.deepEqual(hit({ name: clip.name, frame: 6, fps: 24 }), hit(undefined));
});

test('a VRMA action blends two VRM expressions on a shared material after reopening', async () => {
    const target = mutateGlb(vrmMaterialPlane(), json => {
        const { happy, blink } = json.extensions.VRMC_vrm.expressions.preset;
        happy.overrideBlink = 'blend';
        blink.materialColorBinds[0].targetValue = [0, 0, 1, 1];
    });
    const action = mutateGlb(cubicSmileAction(), json => {
        json.nodes.push({});
        json.scenes[0].nodes.push(1);
        json.extensions.VRMC_vrm_animation.expressions.preset.blink = { node: 1 };
        json.animations[0].channels.push({ sampler: 0, target: { node: 1, path: 'translation' } });
    });
    const { project } = await importAsset({ format: 'vrm', source: target, strict: true });
    const { clip } = importVrmaMotion(project, action, { name: 'smile and blink', strict: true });
    const doc = Project.open(Buffer.from(project.save()).toString('utf8')).current();
    const camera = { eye: [0, 0, 5000], target: [0, 0, 0], projection: { kind: 'orthographic', verticalSize: 40 } };
    const render = frame => doc.render({ camera, width: 33, height: 33, shade, passes: ['material', 'objectId'],
        clip: { name: clip.name, frame, fps: 24 } });
    const rest = render(0), mixed = render(6), peak = render(12);
    const pixel = image => decodePng(image.png('material')).pixel(16, 16);
    assert.deepEqual(pixel(rest), [255, 0, 0, 255]);
    // At t=.25, happy=.75 and blink=.75*(1-.75)=.1875. The shared
    // material is [1-.75-.1875,.75,.1875] in linear RGB.
    assert.deepEqual(pixel(mixed), [71, 225, 120, 255]);
    assert.deepEqual(pixel(peak), [0, 255, 0, 255]);
    assert.deepEqual(mixed.png('objectId'), rest.png('objectId'));
});

test('VRM 0.x drives its mesh instances and reports an incomplete legacy expression atomically', async () => {
    const plane = Buffer.from(templateQuad().current().exportGlb());
    // Share the source mesh between two placements. The legacy binding targets the mesh,
    // so both placements must move. Bind strength is a percentage, not a fraction.
    const { json, binary: bin } = parseGlb(plane);
    const meshNode = json.nodes.findIndex(n => n.mesh !== undefined);
    json.nodes.push({ mesh: json.nodes[meshNode].mesh, name: 'second instance', translation: [0.05, 0, 0] });
    json.scenes[json.scene ?? 0].nodes.push(json.nodes.length - 1);
    const primitive = json.meshes[json.nodes[meshNode].mesh].primitives[0];
    const count = json.accessors[primitive.attributes.POSITION].count;
    const delta = Buffer.alloc(count * 12);
    for (let i = 0; i < count; i++) delta.writeFloatLE(0.01, i * 12 + 4);
    json.bufferViews.push({ buffer: 0, byteOffset: bin.length, byteLength: delta.length });
    json.accessors.push({ bufferView: json.bufferViews.length - 1, componentType: 5126, count, type: 'VEC3', min: [0, 0.01, 0], max: [0, 0.01, 0] });
    primitive.targets = [{ POSITION: json.accessors.length - 1 }];
    json.buffers[0].byteLength = bin.length + delta.length;
    const pose = { name: 'Blink', presetName: 'blink', binds: [{ mesh: json.nodes[meshNode].mesh, index: 0, weight: 35 }] };
    json.extensions = { VRM: { specVersion: '0.0', blendShapeMaster: { blendShapeGroups: [pose] } } };
    const bytes = () => buildGlb(json, Buffer.concat([bin, delta]));
    const project = (await importAsset({ format: 'vrm', source: bytes(), strict: true })).project;
    const doc = Project.open(Buffer.from(project.save()).toString('utf8'));
    const rest = doc.evaluate(), state = doc.evaluate({ clip: { name: 'VRM:Blink', frame: 0 } });
    assert.equal(rest.objects.length, 2);
    for (let i = 0; i < 2; i++) {
        const shift = state.objects[i].vertices[0].position[1] - rest.objects[i].vertices[0].position[1];
        assert.ok(Math.abs(shift - 3.5) < 0.001);
    }
    pose.materialValues = [{ materialName: 'a material', propertyName: '_Color', targetValue: [0, 1, 0, 1] }];
    const missing = /legacy material "a material" does not exist/;
    await assert.rejects(importAsset({ format: 'vrm', source: bytes(), strict: true }), missing);
    const preview = await importAsset({ format: 'vrm', source: bytes(), strict: false });
    assert.equal(preview.report.animations, 0);
    assert.match(preview.vrm.losses.join('\n'), missing);

    json.materials[primitive.material ??= 0].name = 'a material';
    json.extensions.VRM.materialProperties = json.materials.map(material => ({ name: material.name, shader: 'VRM/MToon' }));
    const combined = await importAsset({ format: 'vrm', source: bytes(), strict: true });
    const saved = Buffer.from(combined.project.save()).toString('utf8');
    const stored = JSON.parse(saved).clips.find(clip => clip.name === 'VRM:Blink');
    assert.deepEqual(stored.materialPoses[0].baseColor, [0, 1, 0, 1]);
    assert.deepEqual(Project.open(saved).evaluate({ clip: { name: 'VRM:Blink', frame: 0 } }).objects, state.objects);
});

const materialPngHex = (document) => {
    const image = document.render({
        camera: { eye: [0, 0, 5000], target: [0, 0, 0], projection: { kind: 'orthographic', verticalSize: 40 } },
        width: 32,
        height: 32,
        passes: ['material'],
        shade,
    });
    return Buffer.from(image.png('material')).toString('hex');
};

test('GLB scalar metallic and roughness factors reach the slot, shading and exported glTF', async () => {
    const baseColor = [0.6, 0.4, 0.3, 1];
    const noFactors = await importMutated(templateQuad(), (json) => {
        json.materials[0].pbrMetallicRoughness.baseColorFactor = baseColor;
        delete json.materials[0].pbrMetallicRoughness.metallicFactor;
        delete json.materials[0].pbrMetallicRoughness.roughnessFactor;
    });
    const noFactorsDoc = noFactors.project.current();
    assert.equal(JSON.parse(noFactorsDoc.text).materials.at(-1).metallicFactor, undefined);
    const unitFactorsMapped = await importMutated(templateQuad({ texture: onePixelPng([255, 128, 128, 255]) }), (json) => {
        json.materials[0].pbrMetallicRoughness = {
            baseColorFactor: baseColor,
            metallicRoughnessTexture: { index: 0 },
        };
        json.materials[0].normalTexture = { index: 0, scale: 1 };
    });
    const unitFactorsBoth = await importMutated(templateQuad({ texture: onePixelPng([255, 128, 128, 255]) }), (json) => {
        json.materials[0].pbrMetallicRoughness = {
            baseColorFactor: baseColor,
            metallicRoughnessTexture: { index: 0 },
            metallicFactor: 1,
            roughnessFactor: 1,
        };
        json.materials[0].normalTexture = { index: 0, scale: 1 };
    });
    assert.equal(
        materialPngHex(unitFactorsBoth.project.current()),
        materialPngHex(unitFactorsMapped.project.current()),
        'factors of 1.0 multiply texture G/B and normal scale unchanged',
    );
    const shinyMetal = await importMutated(templateQuad(), (json) => {
        json.materials[0].pbrMetallicRoughness.baseColorFactor = baseColor;
        json.materials[0].pbrMetallicRoughness.metallicFactor = 0.8;
        json.materials[0].pbrMetallicRoughness.roughnessFactor = 0.15;
    });
    const doc = shinyMetal.project.current();
    const slot = JSON.parse(doc.text).materials.at(-1);
    assert.ok(Math.abs(slot.metallicFactor - 0.8) < 1e-6, `metallicFactor stored (${slot.metallicFactor})`);
    assert.ok(Math.abs(slot.roughnessFactor - 0.15) < 1e-6, `roughnessFactor stored (${slot.roughnessFactor})`);
    assert.notEqual(materialPngHex(doc), materialPngHex(noFactorsDoc), 'scalar metallic darkens diffuse and adds highlight without an MR texture');

    const exported = parseGlb(doc.exportGlb()).json;
    const exportedMat = exported.materials.find((m) => m.pbrMetallicRoughness && Math.abs(m.pbrMetallicRoughness.metallicFactor - 0.8) < 1e-6);
    assert.ok(exportedMat, 'GLB export preserves metallicFactor instead of forcing 0');
    assert.ok(Math.abs(exportedMat.pbrMetallicRoughness.roughnessFactor - 0.15) < 1e-6, 'GLB export preserves roughnessFactor instead of forcing 0.9');
    const reimported = await importAsset({ format: 'glb', source: doc.exportGlb() });
    const reimportedMats = JSON.parse(reimported.project.current().text).materials;
    assert.ok(reimportedMats.some((m) => Math.abs((m.metallicFactor ?? -1) - 0.8) < 1e-6));
});

test('GLB metallicRoughnessTexture multiplies scalar factors and normalTexture.scale scales perturbation', async () => {
    // MR texel: roughness G=0.5, metallic B=0.5. Effective metallic is texel.b * metallicFactor.
    const mrFull = await importMutated(templateQuad({ texture: onePixelPng([255, 128, 128, 255]) }), (json) => {
        json.materials[0].pbrMetallicRoughness = {
            baseColorFactor: [0.5, 0.5, 0.5, 1],
            metallicRoughnessTexture: { index: 0 },
            metallicFactor: 1,
            roughnessFactor: 1,
        };
        json.materials[0].normalTexture = { index: 0, scale: 0 };
    });
    const mrZeroMetal = await importMutated(templateQuad({ texture: onePixelPng([255, 128, 128, 255]) }), (json) => {
        json.materials[0].pbrMetallicRoughness = {
            baseColorFactor: [0.5, 0.5, 0.5, 1],
            metallicRoughnessTexture: { index: 0 },
            metallicFactor: 0,
            roughnessFactor: 1,
        };
        json.materials[0].normalTexture = { index: 0, scale: 0 };
    });
    assert.notEqual(
        materialPngHex(mrFull.project.current()),
        materialPngHex(mrZeroMetal.project.current()),
        'MR map B channel is multiplied by metallicFactor (0 kills specular metallic response, 1 keeps half)',
    );

    const normalPng = onePixelPng([250, 128, 200, 255]);
    const plain = await importMutated(templateQuad({ texture: normalPng }), (json) => {
        delete json.materials[0].pbrMetallicRoughness.baseColorTexture;
        json.materials[0].pbrMetallicRoughness.metallicFactor = 0.6;
        json.materials[0].pbrMetallicRoughness.roughnessFactor = 0.35;
    });
    const scaleZero = await importMutated(templateQuad({ texture: normalPng }), (json) => {
        delete json.materials[0].pbrMetallicRoughness.baseColorTexture;
        json.materials[0].pbrMetallicRoughness.metallicFactor = 0.6;
        json.materials[0].pbrMetallicRoughness.roughnessFactor = 0.35;
        json.materials[0].normalTexture = { index: 0, scale: 0 };
    });
    const scaleFull = await importMutated(templateQuad({ texture: normalPng }), (json) => {
        delete json.materials[0].pbrMetallicRoughness.baseColorTexture;
        json.materials[0].pbrMetallicRoughness.metallicFactor = 0.6;
        json.materials[0].pbrMetallicRoughness.roughnessFactor = 0.35;
        json.materials[0].normalTexture = { index: 0, scale: 1 };
    });
    const normalShadePngHex = (document) => {
        const image = document.render({
            camera: { eye: [0, 0, 5000], target: [0, 0, 0], projection: { kind: 'orthographic', verticalSize: 40 } },
            width: 32,
            height: 32,
            passes: ['material'],
            shade: { ambient: 0.35, light: [0.75, 0.05, 0.66], background: [3, 5, 7] },
        });
        return Buffer.from(image.png('material')).toString('hex');
    };
    assert.equal(normalShadePngHex(scaleZero.project.current()), normalShadePngHex(plain.project.current()), 'normalTexture.scale=0 produces an unperturbed normal');
    assert.notEqual(normalShadePngHex(scaleFull.project.current()), normalShadePngHex(scaleZero.project.current()), 'normalTexture.scale=1 perturbs the normal');
    const exportedNormal = parseGlb(scaleZero.project.current().exportGlb()).json;
    assert.equal(exportedNormal.materials[0].normalTexture.scale, 0, 'GLB export preserves normalTexture.scale=0');
});
