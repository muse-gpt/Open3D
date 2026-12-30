/**
 * Asset import: OBJ and GLB become fresh projects with a typed report, and
 * requests that cannot be honoured are refused before any native work starts.
 */
import assert from 'node:assert/strict';
import test from 'node:test';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { deflateSync, inflateSync } from 'node:zlib';

import { Project, importAsset, importBvhMotion, importMayaSourceMotion, importVmdMotion, importVpdPose } from '../dist/index.js';

test('Maya ASCII imports a placed mesh through the public API and survives reopening', async () => {
    const source = new TextEncoder().encode([
        '//Maya ASCII 2023 scene',
        'createNode transform -n "root";',
        'setAttr ".t" -type "double3" 1 2 3;',
        'createNode mesh -n "surface" -p "root";',
        'setAttr ".vt[0:2]" -type "float3" 0 0 0 1 0 0 0 1 0;',
        'setAttr ".ed[0:2]" 0 1 0 2 1 0 2 0 0;',
        'setAttr ".fc[0]" -type "polyFaces" f 3 0 -2 2;',
    ].join('\n'));
    const { project, report, scene } = await importAsset({ format: 'ma', source });
    assert.equal(scene.evaluable, true);
    assert.equal(scene.complete, false);
    assert.equal(scene.objects, 2);
    assert.equal(report.objects, 1);
    assert.equal(report.faces, 1);
    assert.deepEqual(Project.open(project.current().text).current().summary().worldBounds.min, [10, 20, 30]);
});

const obj = [
    'o lid',
    'v 0 0 0',
    'v 10 0 0',
    'v 10 10 0',
    'v 0 10 0',
    'vt 0 0',
    'vt 1 0',
    'vt 1 1',
    'vt 0 1',
    'usemtl brass',
    'f 1/1 2/2 3/3 4/4',
    '',
].join('\n');

test('importing an OBJ creates a placed definition with materials and UVs', async () => {
    const { project, report } = await importAsset({ format: 'obj', source: new TextEncoder().encode(obj) });
    assert.equal(project.revision, 1, 'an import starts a new project at revision one');
    assert.deepEqual(
        {
            definitions: report.definitions,
            objects: report.objects,
            materials: report.materials,
            vertices: report.vertices,
            faces: report.faces,
            uvCorners: report.uvCorners,
        },
        { definitions: 1, objects: 1, materials: 2, vertices: 4, faces: 1, uvCorners: 4 },
    );
    const summary = project.current().summary();
    assert.equal(summary.counts.definitions, 1);
    assert.equal(summary.counts.objects, 1);
    assert.ok(project.current().exportObj({ definition: 0 }).includes('usemtl brass'));
    // Saving and reopening keeps the imported project intact.
    const reopened = Project.open(project.current().text);
    assert.equal(reopened.current().summary().counts.vertices, 4);
});

test('importing a GLB exported from a project recovers placements in millimetres', async () => {
    const source = Project.create();
    source.edit([
        { kind: 'add-boxy', name: 'crate', size: [100, 100, 100] },
        { kind: 'place', name: 'crate', definition: 0, transform: { translation: [200, 0, 0] } },
    ]);
    const glb = source.current().exportGlb();
    const { project, report } = await importAsset({ format: 'glb', source: glb });
    assert.equal(project.revision, 1);
    assert.equal(report.definitions, 1);
    assert.equal(report.objects, 1);
    assert.equal(report.faces, 12, 'six quads arrive as twelve triangles');
    const bounds = project.current().summary().objects[0].worldBounds;
    assert.equal(bounds.min[0], 150, 'the 200 mm placement survives the round trip');
    assert.equal(bounds.max[0], 250);
    assert.ok(project.current().exportGlb().length > 100, 'the imported project exports again');
});

test('importing a GLB restores its skeleton, weights and clips', async () => {
    const source = Project.create();
    source.edit([
        { kind: 'add-mesh', name: 'blade', positions: [[0, 0, 0], [10, 0, 0], [0, 60, 0]], faces: [[0, 1, 2]] },
        {
            kind: 'skeleton-set',
            joints: [
                { name: 'root', head: [0, 0, 0], tail: [0, 60, 0], up: [0, 0, 1] },
                { name: 'arm', parent: 'root', head: [0, 60, 0], tail: [40, 60, 0], up: [0, 0, 1] },
            ],
        },
        {
            kind: 'set-weights',
            definition: 0,
            weights: [
                { vertex: 0, influences: [{ joint: 0, weight: 1 }] },
                { vertex: 1, influences: [{ joint: 0, weight: 1 }] },
                { vertex: 2, influences: [{ joint: 1, weight: 1 }] },
            ],
        },
        { kind: 'place', name: 'blade', definition: 0 },
    ]);
    const clip = {
        name: 'wave',
        length: 6,
        tracks: [{ joint: 'arm', keys: [{ at: 0, axis: [1, 0, 0], degrees: 0 }, { at: 6, axis: [1, 0, 0], degrees: 60 }] }],
        translations: [{ joint: 'root', keys: [{ at: 0, offset: [0, 0, 0] }, { at: 6, offset: [0, 15, 0] }] }],
    };
    const glb = source.current().exportGlb({ fps: 24, animations: [clip] });
    const { project, report } = await importAsset({ format: 'glb', source: glb });
    assert.equal(report.joints, 2, 'the skin becomes a document skeleton');
    assert.equal(report.animations, 1, 'the glTF animation becomes a stored clip');
    assert.deepEqual(report.warnings, []);
    const summary = project.current().summary();
    assert.equal(summary.counts.joints, 2);
    assert.deepEqual(summary.clips, ['wave']);
    const evaluated = project.current().evaluate({ clip: { name: 'wave', frame: 6 }, fps: 24 });
    assert.deepEqual(evaluated.joints.map((joint) => joint.name), ['root', 'arm'], 'joint names survive the round trip');
    assert.deepEqual(evaluated.joints[1].parent, 'root');
    assert.ok(Math.abs(evaluated.joints[1].rotation[0] - 0.5) < 1e-4, `arm turns sixty degrees about local X: ${evaluated.joints[1].rotation}`);
    assert.ok(Math.abs(evaluated.joints[1].rotation[3] - 0.8660254) < 1e-4);
    assert.ok(Math.abs(evaluated.joints[0].translation[1] - 15) < 1e-3, 'root lifts fifteen millimetres');
});

test('a GLB export lists baked modifiers, dropped shape keys and hidden placements', async () => {
    const source = Project.create();
    source.edit([
        { kind: 'add-boxy', name: 'crate', size: [100, 100, 100] },
        { kind: 'place', name: 'visible', definition: 0 },
        { kind: 'place', name: 'hidden', definition: 0, transform: { translation: [300, 0, 0] } },
        { kind: 'show-object', object: 1, visible: false },
        { kind: 'modifier-add', definition: 0, modifier: { kind: 'subdivide', levels: 1 } },
        {
            kind: 'morph-add',
            definition: 0,
            morph: { name: 'lift', weight: 0, offsets: [{ vertex: 0, offset: [0, 5, 0] }] },
        },
    ]);
    const report = source.current().exportGlbReport();
    assert.equal(report.glb.subarray(0, 4).toString('ascii'), 'glTF');
    assert.equal(report.bytes, report.glb.length);
    assert.ok(report.losses.some((entry) => entry.code === 'modifier-baked' && entry.disposition === 'baked' && entry.target === 'crate'));
    assert.ok(report.losses.some((entry) => entry.code === 'morph-targets-dropped' && entry.disposition === 'dropped'));
    assert.ok(report.losses.some((entry) => entry.code === 'hidden-object-omitted' && entry.target === 'hidden'));
    assert.deepEqual(Buffer.from(source.current().exportGlb()), Buffer.from(report.glb), 'exportGlb keeps returning the same bytes');

    const plain = Project.create();
    plain.edit([{ kind: 'add-boxy', name: 'plain', size: [10, 10, 10] }, { kind: 'place', name: 'plain', definition: 0 }]);
    assert.deepEqual(plain.current().exportGlbReport().losses, [], 'a plain scene reports no losses');
});

test('an external GLB image resolves by URI and a missing resource names its path', async () => {
    const png = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 5, 4, 3, 2]);
    const source = Project.create();
    source.edit([
        { kind: 'add-mesh', name: 'quad', positions: [[-10, -10, 0], [10, -10, 0], [10, 10, 0], [-10, 10, 0]], faces: [[0, 1, 2, 3]] },
        { kind: 'place', name: 'quad', definition: 0 },
        {
            kind: 'set-uvs',
            definition: 0,
            samples: [
                { face: 0, corner: 0, uv: [0, 0] },
                { face: 0, corner: 1, uv: [1, 0] },
                { face: 0, corner: 2, uv: [1, 1] },
                { face: 0, corner: 3, uv: [0, 1] },
            ],
        },
        { kind: 'texture-add', name: 'checker', data: png.toString('base64') },
        { kind: 'texture-assign', slot: 0, texture: 0 },
    ]);
    const embedded = Buffer.from(source.current().exportGlb());
    const jsonLength = embedded.readUInt32LE(12);
    const json = JSON.parse(embedded.subarray(20, 20 + jsonLength).toString('utf8'));
    const binaryStart = 20 + jsonLength;
    const binaryLength = embedded.readUInt32LE(binaryStart);
    const binary = embedded.subarray(binaryStart + 8, binaryStart + 8 + binaryLength);
    json.images = [{ uri: 'textures/checker.png', name: 'checker' }];
    const jsonBytes = Buffer.from(JSON.stringify(json), 'utf8');
    const jsonPad = (4 - (jsonBytes.length % 4)) % 4;
    const jsonChunk = Buffer.concat([jsonBytes, Buffer.alloc(jsonPad, 0x20)]);
    const binaryPad = (4 - (binary.length % 4)) % 4;
    const binaryChunk = Buffer.concat([binary, Buffer.alloc(binaryPad, 0)]);
    const total = 12 + 8 + jsonChunk.length + (binaryChunk.length ? 8 + binaryChunk.length : 0);
    const external = Buffer.alloc(total);
    external.writeUInt32LE(0x46546c67, 0);
    external.writeUInt32LE(2, 4);
    external.writeUInt32LE(total, 8);
    external.writeUInt32LE(jsonChunk.length, 12);
    external.writeUInt32LE(0x4e4f534a, 16);
    jsonChunk.copy(external, 20);
    if (binaryChunk.length) {
        external.writeUInt32LE(binaryChunk.length, 20 + jsonChunk.length);
        external.writeUInt32LE(0x004e4942, 24 + jsonChunk.length);
        binaryChunk.copy(external, 28 + jsonChunk.length);
    }

    await assert.rejects(
        () => importAsset({ format: 'glb', source: external }),
        /textures\/checker\.png/,
        'a missing external resource is refused with its exact URI',
    );
    const { project, report } = await importAsset({ format: 'glb', source: external, resources: { 'textures/checker.png': png } });
    assert.equal(report.textures, 1, 'the supplied external image becomes a document texture');
    assert.equal(project.current().summary().counts.textures, 1);
});

test('native PLY, 3DS and 3MF assets import through the public API', async () => {
    const ply = new TextEncoder().encode('ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n0 0 0\n2 0 0\n0 2 0\n3 0 1 2\n');
    const fromPly = await importAsset({ format: 'ply', source: ply });
    assert.equal(fromPly.report.vertices, 3);
    assert.equal(fromPly.report.faces, 1);

    const chunk = (id, data) => {
        const head = Buffer.alloc(6);
        head.writeUInt16LE(id, 0);
        head.writeUInt32LE(6 + data.length, 2);
        return Buffer.concat([head, data]);
    };
    const vertices = Buffer.alloc(2 + 9 * 4);
    vertices.writeUInt16LE(3, 0);
    [0, 0, 0, 2, 0, 0, 0, 2, 0].forEach((value, index) => vertices.writeFloatLE(value, 2 + index * 4));
    const faces = Buffer.alloc(2 + 8);
    faces.writeUInt16LE(1, 0);
    [0, 1, 2, 0].forEach((value, index) => faces.writeUInt16LE(value, 2 + index * 2));
    const mesh = chunk(0x4100, Buffer.concat([chunk(0x4110, vertices), chunk(0x4120, faces)]));
    const object = chunk(0x4000, Buffer.concat([Buffer.from('Tri\0', 'ascii'), mesh]));
    const root = chunk(0x4d4d, chunk(0x3d3d, object));
    const from3ds = await importAsset({ format: '3ds', source: root });
    assert.equal(from3ds.report.vertices, 3);
    assert.equal(from3ds.report.faces, 1);

    const threeMf = Buffer.from('UEsDBBQAAAAIALyTm11hocJ4nAAAAMoAAAATAAAAW0NvbnRlbnRfVHlwZXNdLnhtbC2OTQ6CMBCFr9J0a2hRExemwEK9gReYlAGJ7bRpB4K3t4jL95PvPdOt3okFU54CNfKoatm15vmJmEVJKDfyxRyvWmf7Qg9ZhYhUkiEkD1xkGnUE+4YR9amuL9oGYiSueGPI1txxgNmxeKzF3ld86NFJcdub21gjIUY3WeBS0Av1yufqj1Xn3gPNA1ie00RjVfQGOJQXUrdG/962X1BLAwQUAAAACAC8k5td/ELM9aMAAADxAAAACwAAAF9yZWxzLy5yZWxzZY9NCsIwEIWvEuYAmdSCC2najRu30gsMaZoGmx+SVPT2RkGwuBl4b+Z9j+mGh1vZXadsg5fQcAFD3131SqUaebExs3rhs4SllHhCzGrRjjIPUfu6mUNyVKpMBiOpGxmNByGOmH4ZsGeykZLRRQK2Z2wnFya98s8Edpkk1KwANj6j/qt1VqWQw1y4Cu6dJb/NpMqWrDe1uWlRNF8mYN/h7pn+BVBLAwQUAAAACAC8k5tdTsWjfAYBAADEAQAAEAAAADNELzNkbW9kZWwubW9kZWx1UEFugzAQvPOK1d6DgahSFRlyyweaPICYTXGF7cheEOnraxu1yaWX1a5nZnfG8riaCRbyQTvbYl1WCGSVG7T9bPFyPu3e8dgV0riBJpit5hYVWdaGmDxCVB+mPnHJ7i4f+cGGFkfm+0GIoEYyfSiNVt4Fd+NSOSP2g+ntfOsVzz7eEcp5Ek1Vv4mqwa4A6Sm42SsKcQDprl+kGPQQ/SHw404tZj8ItjdxOHuNnTQUxsQHGeOwTurc0QprizHXI9fvVMUr1PwPbarmCYm/3fkSex3DT+nUbwtLnXVLk+0u+6RPyic3hRLZrhRbuBRavKaW11lPQyc1k4GNs+VPmzasiDvSL3Q/UEsBAhQAFAAAAAgAvJObXWGhwnicAAAAygAAABMAAAAAAAAAAAAAAIABAAAAAFtDb250ZW50X1R5cGVzXS54bWxQSwECFAAUAAAACAC8k5td/ELM9aMAAADxAAAACwAAAAAAAAAAAAAAgAHNAAAAX3JlbHMvLnJlbHNQSwECFAAUAAAACAC8k5tdTsWjfAYBAADEAQAAEAAAAAAAAAAAAAAAgAGZAQAAM0QvM2Rtb2RlbC5tb2RlbFBLBQYAAAAAAwADALgAAADNAgAAAAA=', 'base64');
    const from3mf = await importAsset({ format: '3mf', source: new Uint8Array(threeMf) });
    assert.equal(from3mf.report.vertices, 3);
    assert.equal(from3mf.report.faces, 1);
});

test('native X3D, VRML97 and OFF assets import through the public API', async () => {
    const png = new Uint8Array(Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAFgwJ/lYQ3WQAAAABJRU5ErkJggg==', 'base64'));
    const x3d = new TextEncoder().encode([
        '<?xml version="1.0" encoding="UTF-8"?>',
        '<X3D version="3.3"><Scene>',
        '<Transform DEF="Moved" translation="0.1 0 0">',
        '<Shape DEF="Cube"><Appearance><Material DEF="Red" diffuseColor="1 0.1 0.1"/></Appearance><Box size="0.2 0.2 0.2"/></Shape>',
        '<Shape><Appearance><Material USE="Red"/><ImageTexture url="tex.png"/></Appearance>',
        '<IndexedFaceSet coordIndex="0 1 2 3 -1">',
        '<Coordinate point="-0.1 -0.1 0 0.1 -0.1 0 0.1 0.1 0 -0.1 0.1 0"/>',
        '<TextureCoordinate point="0 0 1 0 1 1 0 1"/>',
        '<Normal vector="0 0 1 0 0 1 0 0 1 0 0 1"/>',
        '</IndexedFaceSet></Shape></Transform>',
        '<Shape USE="Cube"/>',
        '</Scene></X3D>',
    ].join('\n'));
    const fromX3d = await importAsset({ format: 'x3d', source: x3d, resources: { 'tex.png': png } });
    assert.equal(fromX3d.report.objects, 3);
    assert.equal(fromX3d.report.faces, 26);
    assert.equal(fromX3d.report.materials, 3);
    assert.equal(fromX3d.report.uvCorners, 78);

    const wrl = new TextEncoder().encode([
        '#VRML V2.0 utf8',
        'DEF RedMat Material { diffuseColor 1 0.1 0.1 }',
        'DEF TX ImageTexture { url "tex.png" }',
        'DEF QuadGeo IndexedFaceSet {',
        ' coord Coordinate { point [ -0.1 -0.1 0, 0.1 -0.1 0, 0.1 0.1 0, -0.1 0.1 0 ] }',
        ' coordIndex [ 0 1 2 3 -1 ]',
        ' texCoord TextureCoordinate { point [ 0 0, 1 0, 1 1, 0 1 ] }',
        '}',
        'Shape { appearance Appearance { material USE RedMat texture USE TX } geometry USE QuadGeo }',
        'Transform { translation 0.2 0 0 children [ Shape { appearance Appearance { material Material { diffuseColor 0 1 0 } } geometry Box { size 0.1 0.1 0.1 } } ] }',
    ].join('\n'));
    const fromWrl = await importAsset({ format: 'wrl', source: wrl, resources: { 'tex.png': png } });
    assert.equal(fromWrl.report.objects, 2);
    assert.equal(fromWrl.report.faces, 14);
    assert.equal(fromWrl.report.textures, 1);

    const off = new TextEncoder().encode('COFF\n4 2 0\n0 0 0 1 0 0 1\n1 0 0 1 0 0 1\n1 1 0 1 0 0 1\n0 1 0 1 0 0 1\n3 0 1 2 0 1 0 0.25\n3 0 2 3 0 1 0 0.25\n');
    const fromOff = await importAsset({ format: 'off', source: off });
    assert.equal(fromOff.report.vertices, 4);
    assert.equal(fromOff.report.faces, 2);
    assert.equal(fromOff.report.materials, 3);
});

function storedZip(name, payload) {
    const table = new Uint32Array(256);
    for (let index = 0; index < 256; index += 1) {
        let value = index;
        for (let bit = 0; bit < 8; bit += 1) value = value & 1 ? 0xedb88320 ^ (value >>> 1) : value >>> 1;
        table[index] = value >>> 0;
    }
    let crc = 0xffffffff;
    for (const byte of payload) crc = table[(crc ^ byte) & 0xff] ^ (crc >>> 8);
    crc = (crc ^ 0xffffffff) >>> 0;
    const filename = Buffer.from(name, 'utf8');
    const data = Buffer.from(payload);
    const local = Buffer.alloc(30 + filename.length);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4);
    local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(data.length, 18);
    local.writeUInt32LE(data.length, 22);
    local.writeUInt16LE(filename.length, 26);
    filename.copy(local, 30);
    const central = Buffer.alloc(46 + filename.length);
    central.writeUInt32LE(0x02014b50, 0);
    central.writeUInt16LE(20, 4);
    central.writeUInt16LE(20, 6);
    central.writeUInt32LE(crc, 16);
    central.writeUInt32LE(data.length, 20);
    central.writeUInt32LE(data.length, 24);
    central.writeUInt16LE(filename.length, 28);
    central.writeUInt32LE(0, 42);
    filename.copy(central, 46);
    const end = Buffer.alloc(22);
    end.writeUInt32LE(0x06054b50, 0);
    end.writeUInt16LE(1, 8);
    end.writeUInt16LE(1, 10);
    end.writeUInt32LE(central.length, 12);
    end.writeUInt32LE(local.length + data.length, 16);
    return Buffer.concat([local, data, central, end]);
}

test('native AC3D, AMF and MS3D assets import through the public API', async () => {
    const png = new Uint8Array(Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAFgwJ/lYQ3WQAAAABJRU5ErkJggg==', 'base64'));
    const ac3d = new TextEncoder().encode([
        'AC3D 2.0',
        'MATERIAL "RedPaint" rgb 1 0.1 0.1 amb 0.2 0.2 0.2 emis 0 0 0 spec 0.5 0.5 0.5 shi 64 trans 0',
        'OBJECT world', 'name "Root"', 'kids 1',
        'OBJECT poly', 'name "Panel"', 'texture "tex.png"', 'texrep 1 1', 'texoff 0 0',
        'numvert 3', '0 0 0', '1 0 0', '0 1 0',
        'numsurf 1', 'SURF 0x10', 'mat 0', 'refs 3', '0 0 0', '1 1 0', '2 0 1', 'kids 0',
    ].join('\n'));
    const fromAc = await importAsset({ format: 'ac', source: ac3d, resources: { 'tex.png': png } });
    assert.equal(fromAc.report.objects, 1);
    assert.equal(fromAc.report.faces, 1);
    assert.equal(fromAc.report.uvCorners, 3);
    assert.equal(fromAc.report.textures, 1);
    await assert.rejects(() => importAsset({ format: 'ac', source: ac3d, strict: true }), /tex\.png/);

    const amfText = [
        '<?xml version="1.0" encoding="utf-8"?>',
        '<amf unit="millimeter" version="1.1">',
        '<material id="1"><metadata type="name">Green</metadata><color><r>0</r><g>1</g><b>0</b></color></material>',
        '<object id="1"><metadata type="name">Quad</metadata><mesh><vertices>',
        '<vertex><coordinates><x>0</x><y>0</y><z>0</z></coordinates></vertex>',
        '<vertex><coordinates><x>10</x><y>0</y><z>0</z></coordinates></vertex>',
        '<vertex><coordinates><x>10</x><y>10</y><z>0</z></coordinates></vertex>',
        '<vertex><coordinates><x>0</x><y>10</y><z>0</z></coordinates></vertex>',
        '</vertices><volume materialid="1">',
        '<triangle><v1>0</v1><v2>1</v2><v3>2</v3></triangle>',
        '<triangle><v1>0</v1><v2>2</v2><v3>3</v3></triangle>',
        '</volume></mesh></object>',
        '<constellation id="10"><instance objectid="1" delta="20 0 0"/></constellation>',
        '</amf>',
    ].join('\n');
    const fromAmf = await importAsset({ format: 'amf', source: new TextEncoder().encode(amfText) });
    assert.equal(fromAmf.report.objects, 1);
    assert.equal(fromAmf.report.faces, 2);
    assert.equal(fromAmf.report.materials, 2);
    const zipped = storedZip('scene.amf', new TextEncoder().encode(amfText));
    const fromZipAmf = await importAsset({ format: 'amf', source: new Uint8Array(zipped) });
    assert.equal(fromZipAmf.report.faces, 2);

    const fixed = (text, length) => { const slot = Buffer.alloc(length); slot.write(text, 0, 'ascii'); return slot; };
    const f32 = (value) => { const slot = Buffer.alloc(4); slot.writeFloatLE(value); return slot; };
    const u16 = (value) => { const slot = Buffer.alloc(2); slot.writeUInt16LE(value); return slot; };
    const verts = [[0, 0, 0], [10, 0, 0], [0, 10, 0]].map((position) => Buffer.concat([
        Buffer.from([0]), ...position.map(f32), Buffer.from([0xff, 0]),
    ]));
    const tri = Buffer.concat([
        u16(0), ...[0, 1, 2].map(u16), ...[0, 0, 1, 0, 0, 1, 0, 0, 1].map(f32),
        ...[0, 1, 0].map(f32), ...[0, 0, 1].map(f32), Buffer.from([1, 0]),
    ]);
    const material = Buffer.concat([
        fixed('Painted', 32), ...[0.2, 0.2, 0.2, 1].map(f32), ...[0.8, 0.2, 0.1, 1].map(f32),
        ...[0.5, 0.5, 0.5, 1].map(f32), ...[0, 0, 0, 1].map(f32), f32(64), f32(0), Buffer.from([0]),
        fixed('tex.png', 128), Buffer.alloc(128),
    ]);
    const ms3d = Buffer.concat([
        Buffer.from('MS3D000000', 'ascii'), Buffer.from(new Int32Array([4]).buffer),
        u16(3), ...verts,
        u16(1), tri,
        u16(1), Buffer.from([0]), fixed('Panel', 32), u16(1), u16(0), Buffer.from([0]),
        u16(1), material,
    ]);
    const fromMs3d = await importAsset({ format: 'ms3d', source: new Uint8Array(ms3d), resources: { 'tex.png': png } });
    assert.equal(fromMs3d.report.objects, 1);
    assert.equal(fromMs3d.report.vertices, 3);
    assert.equal(fromMs3d.report.faces, 1);
    assert.equal(fromMs3d.report.uvCorners, 3);
    assert.equal(fromMs3d.report.textures, 1);
    assert.ok(fromMs3d.report.warnings.some((warning) => warning.includes('tex.png')) === false);
    await assert.rejects(() => importAsset({ format: 'ms3d', source: new Uint8Array(ms3d), strict: true }), /tex\.png/);
});

test('native USDA, DXF and VOX assets import through the public API', async () => {
    const png = new Uint8Array(Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAFgwJ/lYQ3WQAAAABJRU5ErkJggg==', 'base64'));
    const usda = new TextEncoder().encode([
        '#usda 1.0',
        '(',
        '    metersPerUnit = 0.001',
        '    upAxis = "Z"',
        ')',
        'def Xform "World" (',
        '    xformOpOrder = ["xformOp:translate"]',
        ')',
        '{',
        '    double3 xformOp:translate = (10, 20, 30)',
        '    def Mesh "Tri" (',
        '        prepend apiSchemas = ["MaterialBindingAPI"]',
        '    )',
        '    {',
        '        int[] faceVertexCounts = [3]',
        '        int[] faceVertexIndices = [0, 1, 2]',
        '        point3f[] points = [(0, 0, 0), (20, 0, 0), (0, 0, 30)]',
        '        normal3f[] normals = [(0, -1, 0), (0, -1, 0), (0, -1, 0)]',
        '        texCoord2f[] primvars:st = [(0, 0), (1, 0), (0, 1)]',
        '        rel material:binding = </World/Paint>',
        '    }',
        '    def Material "Paint" {',
        '        token outputs:surface.connect = </World/Paint/Surface.outputs:surface>',
        '        def Shader "Surface" {',
        '            uniform token info:id = "UsdPreviewSurface"',
        '            color3f inputs:diffuseColor = (0.2, 0.4, 0.6)',
        '            float inputs:roughness = 0.25',
        '            float inputs:opacity = 0.5',
        '            asset inputs:file = @tex.png@',
        '        }',
        '    }',
        '}',
    ].join('\n'));
    const fromUsda = await importAsset({ format: 'usda', source: usda, resources: { 'tex.png': png } });
    assert.equal(fromUsda.report.definitions, 1);
    assert.equal(fromUsda.report.objects, 1);
    assert.equal(fromUsda.report.vertices, 3);
    assert.equal(fromUsda.report.faces, 1);
    assert.equal(fromUsda.report.materials, 2);
    assert.equal(fromUsda.report.textures, 1);
    assert.equal(fromUsda.report.uvCorners, 3);
    assert.deepEqual(fromUsda.report.warnings, []);
    const usdaBounds = Project.open(fromUsda.project.current().text).current().summary().worldBounds;
    [10, 30, -20].forEach((value, index) => assert.ok(Math.abs(usdaBounds.min[index] - value) < 1e-3, `usda min ${index}: ${usdaBounds.min}`));
    [30, 60, -20].forEach((value, index) => assert.ok(Math.abs(usdaBounds.max[index] - value) < 1e-3, `usda max ${index}: ${usdaBounds.max}`));
    await assert.rejects(() => importAsset({ format: 'usda', source: usda, strict: true }), /tex\.png/);
    await assert.rejects(() => importAsset({ format: 'usda', source: new TextEncoder().encode('PXR-USDC\u0000binary') }), /USDC|binary/i);

    const dxfPairs = (pairs) => pairs.map(([code, value]) => `${code}\n${value}`).join('\n');
    const dxf = new TextEncoder().encode(dxfPairs([
        [0, 'SECTION'], [2, 'HEADER'], [9, '$INSUNITS'], [70, 4], [0, 'ENDSEC'],
        [0, 'SECTION'], [2, 'TABLES'], [0, 'TABLE'], [2, 'LAYER'],
        [0, 'LAYER'], [2, 'RedLayer'], [62, 1],
        [0, 'LAYER'], [2, 'GreenLayer'], [62, 3],
        [0, 'ENDTAB'], [0, 'ENDSEC'],
        [0, 'SECTION'], [2, 'ENTITIES'],
        [0, '3DFACE'], [8, 'RedLayer'],
        [10, 0], [20, 0], [30, 0], [11, 20], [21, 0], [31, 0],
        [12, 20], [22, 0], [32, 20], [13, 0], [23, 0], [33, 20],
        [0, '3DFACE'], [8, 'RedLayer'], [62, 256], [420, 0x2f6fd6],
        [10, 0], [20, 0], [30, 40], [11, 10], [21, 0], [31, 40], [12, 0], [22, 0], [32, 50],
        [0, 'POLYLINE'], [8, 'GreenLayer'], [66, 1], [70, 64],
        [0, 'VERTEX'], [8, 'GreenLayer'], [10, 0], [20, 0], [30, 0], [70, 64],
        [0, 'VERTEX'], [8, 'GreenLayer'], [10, 10], [20, 0], [30, 0], [70, 64],
        [0, 'VERTEX'], [8, 'GreenLayer'], [10, 0], [20, 10], [30, 0], [70, 64],
        [0, 'VERTEX'], [8, 'GreenLayer'], [10, 0], [20, 0], [30, 0], [70, 128], [71, 1], [72, 2], [73, -3],
        [0, 'SEQEND'],
        [0, 'ENDSEC'], [0, 'EOF'],
    ]));
    const fromDxf = await importAsset({ format: 'dxf', source: dxf });
    assert.equal(fromDxf.report.definitions, 2);
    assert.equal(fromDxf.report.objects, 2);
    assert.equal(fromDxf.report.vertices, 10);
    assert.equal(fromDxf.report.faces, 4);
    assert.equal(fromDxf.report.materials, 4);
    assert.equal(fromDxf.report.uvCorners, 0);
    assert.equal(fromDxf.report.textures, 0);
    assert.deepEqual(fromDxf.report.warnings, []);
    assert.equal(Project.open(fromDxf.project.current().text).current().summary().counts.faces, 4);
    await assert.rejects(() => importAsset({ format: 'dxf', source: new TextEncoder().encode('AutoCAD Binary DXF\r\n\u001a\u0000') }), /binary/i);

    const voxChunk = (id, data, children = Buffer.alloc(0)) => {
        const head = Buffer.alloc(12);
        head.write(id, 0, 'ascii');
        head.writeInt32LE(data.length, 4);
        head.writeInt32LE(children.length, 8);
        return Buffer.concat([head, data, children]);
    };
    const voxFile = (options = {}) => {
        const size = Buffer.alloc(12);
        size.writeUInt32LE(2, 0); size.writeUInt32LE(2, 4); size.writeUInt32LE(2, 8);
        const voxels = Buffer.from([2, 0, 0, 0, 0, 0, 0, 1, 1, 0, 0, 1]);
        const palette = Buffer.alloc(1024);
        palette[0] = 255; palette[1] = 0; palette[2] = 0; palette[3] = 255;
        const children = [voxChunk('SIZE', size), voxChunk(options.noPalette ? 'JUNK' : 'RGBA', palette), voxChunk('XYZI', voxels)];
        if (options.scene) children.push(voxChunk('nTRN', Buffer.alloc(4)));
        const main = voxChunk('MAIN', Buffer.alloc(0), Buffer.concat(children));
        const header = Buffer.alloc(8);
        header.write('VOX ', 0, 'ascii');
        header.writeInt32LE(150, 4);
        return Buffer.concat([header, main]);
    };
    const fromVox = await importAsset({ format: 'vox', source: new Uint8Array(voxFile()) });
    assert.equal(fromVox.report.definitions, 1);
    assert.equal(fromVox.report.objects, 1);
    assert.equal(fromVox.report.vertices, 40);
    assert.equal(fromVox.report.faces, 20);
    assert.equal(fromVox.report.materials, 2);
    assert.equal(fromVox.report.textures, 0);
    assert.deepEqual(fromVox.report.warnings, []);
    assert.deepEqual(Project.open(fromVox.project.current().text).current().summary().worldBounds, { min: [0, 0, -1], max: [2, 1, 0] });
    await assert.rejects(() => importAsset({ format: 'vox', source: new Uint8Array(voxFile({ noPalette: true })) }), /palette|RGBA/i);
});

test('native DirectX, LWO2 and MD2 assets import through the public API', async () => {
    const png = new Uint8Array(Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAFgwJ/lYQ3WQAAAABJRU5ErkJggg==', 'base64'));

    const xText = [
        'xof 0302txt 0064',
        'Header { 1; 0; 1; }',
        'Frame QuadPlace {',
        ' FrameTransformMatrix { 1,0,0,0, 0,1,0,0, 0,0,1,0, 10,20,30,1;; }',
        ' Mesh Quad {',
        '  4;',
        '  -1;-1;0;, 1;-1;0;, 1;1;0;, -1;1;0;,',
        '  1;',
        '  4; 0,1,2,3;,',
        '  MeshMaterialList { 1; 1; 0;',
        '   Material Paint { 0.8;0.2;0.1;1;; 10;; 0;0;0;; 0;0;0;; TextureFilename { "tex.png"; } }',
        '  }',
        '  MeshTextureCoords { 4; 0;1;, 1;1;, 1;0;, 0;0;, }',
        ' }',
        '}',
    ].join('\n');
    const xSource = new TextEncoder().encode(xText);
    const fromX = await importAsset({ format: 'x', source: xSource, resources: { 'tex.png': png } });
    assert.equal(fromX.report.definitions, 1);
    assert.equal(fromX.report.objects, 1);
    assert.equal(fromX.report.vertices, 4);
    assert.equal(fromX.report.faces, 2);
    assert.equal(fromX.report.materials, 2);
    assert.equal(fromX.report.textures, 1);
    assert.equal(fromX.report.uvCorners, 6);
    assert.deepEqual(fromX.report.warnings, []);
    const xBounds = Project.open(fromX.project.current().text).current().summary().worldBounds;
    [9, 19, -30].forEach((value, index) => assert.ok(Math.abs(xBounds.min[index] - value) < 1e-3, `x min ${index}: ${xBounds.min}`));
    [11, 21, -30].forEach((value, index) => assert.ok(Math.abs(xBounds.max[index] - value) < 1e-3, `x max ${index}: ${xBounds.max}`));
    await assert.rejects(() => importAsset({ format: 'x', source: xSource, strict: true }), /tex\.png/);
    await assert.rejects(() => importAsset({ format: 'x', source: new TextEncoder().encode('xof 0302bin 0064') }), /binary/i);

    const lwoS0 = (text) => {
        const raw = Buffer.concat([Buffer.from(text, 'utf8'), Buffer.from([0])]);
        return raw.length % 2 === 1 ? Buffer.concat([raw, Buffer.from([0])]) : raw;
    };
    const lwoSub = (tag, body) => {
        const head = Buffer.alloc(6); head.write(tag, 0, 'ascii'); head.writeUInt16BE(body.length, 4);
        return Buffer.concat([head, body, body.length % 2 === 1 ? Buffer.from([0]) : Buffer.alloc(0)]);
    };
    const lwoChunk = (tag, body) => {
        const head = Buffer.alloc(8); head.write(tag, 0, 'ascii'); head.writeUInt32BE(body.length, 4);
        return Buffer.concat([head, body, body.length % 2 === 1 ? Buffer.from([0]) : Buffer.alloc(0)]);
    };
    const lwoF = (values) => { const b = Buffer.alloc(values.length * 4); values.forEach((v, i) => b.writeFloatBE(v, i * 4)); return b; };
    const lwoPoints = Buffer.concat([[-10, 0, 0], [10, 0, 0], [10, 20, 0], [-10, 20, 0]].map(lwoF));
    const lwoLayer = lwoChunk('LAYR', Buffer.concat([Buffer.alloc(16), lwoS0('Quad')]));
    const lwoPols = lwoChunk('POLS', Buffer.concat([Buffer.from('FACE', 'ascii'), Buffer.from([0, 4, 0, 0, 0, 1, 0, 2, 0, 3])]));
    const lwoPtag = lwoChunk('PTAG', Buffer.concat([Buffer.from('SURF', 'ascii'), Buffer.from([0, 0, 0, 0])]));
    const lwoUvs = [0, 0, 1, 0, 1, 1, 0, 1];
    const lwoVmapBody = [Buffer.from('TXUV', 'ascii'), Buffer.from([0, 2]), lwoS0('UVMap')];
    for (let vi = 0; vi < 4; vi += 1) {
        const entry = Buffer.alloc(10);
        entry.writeUInt16BE(vi, 0);
        entry.writeFloatBE(lwoUvs[vi * 2], 2);
        entry.writeFloatBE(lwoUvs[vi * 2 + 1], 6);
        lwoVmapBody.push(entry);
    }
    const lwoVmap = lwoChunk('VMAP', Buffer.concat(lwoVmapBody));
    const lwoClip = lwoChunk('CLIP', Buffer.concat([
        Buffer.from([0, 0, 0, 1]), lwoSub('STIL', lwoS0('tex.png')),
    ]));
    const lwoTmap = lwoSub('TMAP', lwoSub('CNTR', Buffer.concat([lwoF([0, 0, 0]), Buffer.from([0, 0])])));
    const lwoBlok = lwoSub('BLOK', Buffer.concat([
        lwoSub('IMAP', Buffer.concat([lwoS0('\x80'), lwoSub('CHAN', Buffer.from('COLR', 'ascii')), lwoSub('ENAB', Buffer.from([0, 1]))])),
        lwoTmap,
        lwoSub('IMAG', Buffer.from([0, 1])),
        lwoSub('VMAP', lwoS0('UVMap')),
    ]));
    const lwoSurf = lwoChunk('SURF', Buffer.concat([
        lwoS0('Paint'), lwoS0(''), lwoSub('COLR', Buffer.concat([lwoF([0.8, 0.2, 0.1]), Buffer.from([0, 0])])),
        lwoSub('DIFF', Buffer.concat([lwoF([1]), Buffer.from([0, 0])])),
        lwoBlok,
    ]));
    const lwoBody = Buffer.concat([Buffer.from('LWO2', 'ascii'),
        lwoChunk('TAGS', lwoS0('Paint')), lwoClip, lwoLayer,
        lwoChunk('PNTS', lwoPoints), lwoPols, lwoPtag, lwoVmap, lwoSurf]);
    const lwoHead = Buffer.alloc(8); lwoHead.write('FORM', 0, 'ascii'); lwoHead.writeUInt32BE(lwoBody.length, 4);
    const lwoSource = new Uint8Array(Buffer.concat([lwoHead, lwoBody]));
    const fromLwo = await importAsset({ format: 'lwo', source: lwoSource, resources: { 'tex.png': png } });
    assert.equal(fromLwo.report.definitions, 1);
    assert.equal(fromLwo.report.objects, 1);
    assert.equal(fromLwo.report.vertices, 4);
    assert.equal(fromLwo.report.faces, 2);
    assert.equal(fromLwo.report.materials, 2);
    assert.equal(fromLwo.report.textures, 1);
    assert.equal(fromLwo.report.uvCorners, 6);
    assert.deepEqual(fromLwo.report.warnings, []);
    const lwoBounds = Project.open(fromLwo.project.current().text).current().summary().worldBounds;
    assert.deepEqual(lwoBounds.min.map((value) => Math.round(value)), [-10, 0, 0]);
    assert.deepEqual(lwoBounds.max.map((value) => Math.round(value)), [10, 20, 0]);
    await assert.rejects(() => importAsset({ format: 'lwo', source: lwoSource, strict: true }), /tex\.png/);
    await assert.rejects(() => importAsset({ format: 'lwo', source: new TextEncoder().encode('FORM\u0000\u0000\u0000\u0004LWOB') }), /LWOB|LWO2/);

    const md2Header = Buffer.alloc(68);
    md2Header.write('IDP2', 0, 'ascii');
    const md2i = (offset, value) => md2Header.writeInt32LE(value, offset);
    md2i(4, 8); md2i(8, 16); md2i(12, 16); md2i(16, 52); md2i(20, 1); md2i(24, 3); md2i(28, 3);
    md2i(32, 1); md2i(36, 0); md2i(40, 1); md2i(44, 68); md2i(48, 132); md2i(52, 144); md2i(56, 156); md2i(60, 0); md2i(64, 208);
    const md2Skin = Buffer.alloc(64); md2Skin.write('tex.png', 0, 'ascii');
    const md2St = Buffer.alloc(12);
    [[0, 0], [16, 0], [0, 16]].forEach(([s, t], i) => { md2St.writeUInt16LE(s, i * 4); md2St.writeUInt16LE(t, i * 4 + 2); });
    const md2Tri = Buffer.alloc(12);
    [0, 2, 1].forEach((v, i) => md2Tri.writeUInt16LE(v, i * 2));
    [0, 1, 2].forEach((s, i) => md2Tri.writeUInt16LE(s, 6 + i * 2));
    const md2Frame = Buffer.alloc(52);
    [1, 1, 1].forEach((v, i) => md2Frame.writeFloatLE(v, i * 4));
    [0, 0, 0].forEach((v, i) => md2Frame.writeFloatLE(v, 12 + i * 4));
    md2Frame.write('frame0', 24, 'ascii');
    [0, 0, 0, 0, 10, 0, 0, 0, 0, 0, 10, 0].forEach((v, i) => { md2Frame[40 + i] = v; });
    const md2Source = new Uint8Array(Buffer.concat([md2Header, md2Skin, md2St, md2Tri, md2Frame]));
    const fromMd2 = await importAsset({ format: 'md2', source: md2Source, resources: { 'tex.png': png } });
    assert.equal(fromMd2.report.definitions, 1);
    assert.equal(fromMd2.report.objects, 1);
    assert.equal(fromMd2.report.vertices, 3);
    assert.equal(fromMd2.report.faces, 1);
    assert.equal(fromMd2.report.materials, 2);
    assert.equal(fromMd2.report.textures, 1);
    assert.equal(fromMd2.report.uvCorners, 3);
    assert.deepEqual(fromMd2.report.warnings, []);
    const md2Bounds = Project.open(fromMd2.project.current().text).current().summary().worldBounds;
    assert.deepEqual(md2Bounds.min.map((value) => Math.round(value)), [0, 0, 0]);
    assert.deepEqual(md2Bounds.max.map((value) => Math.round(value)), [10, 10, 0]);
    await assert.rejects(() => importAsset({ format: 'md2', source: md2Source, strict: true }), /tex\.png/);
    await assert.rejects(() => importAsset({ format: 'md2', source: new Uint8Array(Buffer.from('IDP3', 'ascii')) }), /IDP2|68-byte header/);
});

test('native ASE, SMD, Ogre, Irrlicht and MD3 assets import through the public API', async () => {
    const png = new Uint8Array(Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAFgwJ/lYQ3WQAAAABJRU5ErkJggg==', 'base64'));
    const encoder = new TextEncoder();

    const ase = [
        '*3DSMAX_ASCIIEXPORT 200',
        '*MATERIAL_LIST {',
        ' *MATERIAL_COUNT 1',
        ' *MATERIAL 0 {',
        '  *MATERIAL_NAME "Paint"',
        '  *MATERIAL_DIFFUSE 0.8 0.2 0.1',
        '  *MAP_DIFFUSE {',
        '   *BITMAP "tex.png"',
        '  }',
        ' }',
        '}',
        '*GEOMOBJECT {',
        ' *NODE_NAME "Tri"',
        ' *NODE_TM {',
        '  *TM_ROW0 1 0 0',
        '  *TM_ROW1 0 1 0',
        '  *TM_ROW2 0 0 1',
        '  *TM_ROW3 0 0 0',
        ' }',
        ' *MESH {',
        '  *MESH_NUMVERTEX 3',
        '  *MESH_NUMFACES 1',
        '  *MESH_VERTEX 0 0 0 0',
        '  *MESH_VERTEX 1 10 0 0',
        '  *MESH_VERTEX 2 0 0 10',
        '  *MESH_FACE 0: A: 0 B: 1 C: 2 *MESH_MTLID 0',
        '  *MESH_NUMTVERTEX 3',
        '  *MESH_TVERT 0 0 0 0',
        '  *MESH_TVERT 1 1 0 0',
        '  *MESH_TVERT 2 0 1 0',
        '  *MESH_NUMTVFACES 1',
        '  *MESH_TVFACE 0: 0 1 2',
        ' }',
        '}',
    ].join('\n');
    const aseSource = encoder.encode(ase);
    const fromAse = await importAsset({ format: 'ase', source: aseSource, resources: { 'tex.png': png } });
    assert.equal(fromAse.report.definitions, 1);
    assert.equal(fromAse.report.objects, 1);
    assert.equal(fromAse.report.vertices, 3);
    assert.equal(fromAse.report.faces, 1);
    assert.equal(fromAse.report.materials, 2);
    assert.equal(fromAse.report.textures, 1);
    assert.equal(fromAse.report.uvCorners, 3);
    assert.deepEqual(fromAse.report.warnings, []);
    const aseBounds = Project.open(fromAse.project.current().text).current().summary().worldBounds;
    assert.deepEqual(aseBounds.min.map((value) => Math.round(value)), [0, 0, 0]);
    assert.deepEqual(aseBounds.max.map((value) => Math.round(value)), [10, 10, 0]);
    await assert.rejects(() => importAsset({ format: 'ase', source: aseSource, strict: true }), /tex\.png/);

    const smd = [
        'version 1',
        'nodes',
        '0 "root" -1',
        'end',
        'triangles',
        'tex.png',
        '0 0 0 0 0 -1 0 0 1',
        '0 0 0 10 0 -1 0 0 0',
        '0 10 0 0 0 -1 0 1 1',
        'end',
    ].join('\n');
    const smdSource = encoder.encode(smd);
    const fromSmd = await importAsset({ format: 'smd', source: smdSource, resources: { 'tex.png': png } });
    assert.equal(fromSmd.report.definitions, 1);
    assert.equal(fromSmd.report.objects, 1);
    assert.equal(fromSmd.report.vertices, 3);
    assert.equal(fromSmd.report.faces, 1);
    assert.equal(fromSmd.report.materials, 2);
    assert.equal(fromSmd.report.textures, 1);
    assert.equal(fromSmd.report.uvCorners, 3);
    assert.deepEqual(fromSmd.report.warnings, []);
    const smdBounds = Project.open(fromSmd.project.current().text).current().summary().worldBounds;
    assert.deepEqual(smdBounds.min.map((value) => Math.round(value)), [0, 0, 0]);
    assert.deepEqual(smdBounds.max.map((value) => Math.round(value)), [10, 10, 0]);
    await assert.rejects(() => importAsset({ format: 'smd', source: smdSource, strict: true }), /tex\.png/);

    const ogre = [
        '<mesh>',
        ' <submeshes>',
        '  <submesh material="Paint" usesharedvertices="false" operationtype="triangle_list">',
        '   <geometry vertexcount="3">',
        '    <vertexbuffer>',
        '     <vertex><position x="0" y="0" z="0"/><texcoord u="0" v="1"/></vertex>',
        '     <vertex><position x="10" y="0" z="0"/><texcoord u="1" v="1"/></vertex>',
        '     <vertex><position x="0" y="10" z="0"/><texcoord u="0" v="0"/></vertex>',
        '    </vertexbuffer>',
        '   </geometry>',
        '   <faces count="1"><face v1="0" v2="1" v3="2"/></faces>',
        '  </submesh>',
        ' </submeshes>',
        ' <materials>',
        '  <material name="Paint"><colour_diffuse value="0.8 0.2 0.1 1.0"/><texture filename="tex.png"/></material>',
        ' </materials>',
        '</mesh>',
    ].join('\n');
    const ogreSource = encoder.encode(ogre);
    const fromOgre = await importAsset({ format: 'ogre', source: ogreSource, resources: { 'tex.png': png } });
    assert.equal(fromOgre.report.definitions, 1);
    assert.equal(fromOgre.report.objects, 1);
    assert.equal(fromOgre.report.vertices, 3);
    assert.equal(fromOgre.report.faces, 1);
    assert.equal(fromOgre.report.materials, 2);
    assert.equal(fromOgre.report.textures, 1);
    assert.equal(fromOgre.report.uvCorners, 3);
    assert.deepEqual(fromOgre.report.warnings, []);
    const ogreBounds = Project.open(fromOgre.project.current().text).current().summary().worldBounds;
    assert.deepEqual(ogreBounds.min.map((value) => Math.round(value)), [0, 0, 0]);
    assert.deepEqual(ogreBounds.max.map((value) => Math.round(value)), [10, 10, 0]);
    await assert.rejects(() => importAsset({ format: 'ogre', source: ogreSource, strict: true }), /tex\.png/);

    const irr = [
        '<mesh>',
        ' <buffers>',
        '  <buffer>',
        '   <vertices>',
        '    <vertex position="0 0 0" tcoords="0 1"/>',
        '    <vertex position="10 0 0" tcoords="1 1"/>',
        '    <vertex position="0 10 0" tcoords="0 0"/>',
        '   </vertices>',
        '   <indices><index>0</index><index>1</index><index>2</index></indices>',
        '  </buffer>',
        ' </buffers>',
        ' <materials>',
        '  <material name="Paint"><diffuse value="0.8 0.2 0.1 1.0"/><texture filename="tex.png"/></material>',
        ' </materials>',
        '</mesh>',
    ].join('\n');
    const irrSource = encoder.encode(irr);
    const fromIrr = await importAsset({ format: 'irrmesh', source: irrSource, resources: { 'tex.png': png } });
    assert.equal(fromIrr.report.definitions, 1);
    assert.equal(fromIrr.report.objects, 1);
    assert.equal(fromIrr.report.vertices, 3);
    assert.equal(fromIrr.report.faces, 1);
    assert.equal(fromIrr.report.materials, 2);
    assert.equal(fromIrr.report.textures, 1);
    assert.equal(fromIrr.report.uvCorners, 3);
    assert.deepEqual(fromIrr.report.warnings, []);
    const irrBounds = Project.open(fromIrr.project.current().text).current().summary().worldBounds;
    assert.deepEqual(irrBounds.min.map((value) => Math.round(value)), [0, 0, 0]);
    assert.deepEqual(irrBounds.max.map((value) => Math.round(value)), [10, 10, 0]);
    await assert.rejects(() => importAsset({ format: 'irrmesh', source: irrSource, strict: true }), /tex\.png/);

    const md3Surface = Buffer.alloc(236);
    md3Surface.write('IDP3', 0, 'ascii');
    md3Surface.write('Tri', 4, 'ascii');
    md3Surface.writeInt32LE(1, 72);
    md3Surface.writeInt32LE(1, 76);
    md3Surface.writeInt32LE(3, 80);
    md3Surface.writeInt32LE(1, 84);
    md3Surface.writeInt32LE(108, 88);
    md3Surface.writeInt32LE(120, 92);
    md3Surface.writeInt32LE(188, 96);
    md3Surface.writeInt32LE(212, 100);
    md3Surface.writeInt32LE(236, 104);
    [0, 2, 1].forEach((value, i) => md3Surface.writeInt32LE(value, 108 + i * 4));
    md3Surface.write('tex', 120, 'ascii');
    [[0, 1], [1, 1], [0, 0]].forEach(([s, t], i) => {
        md3Surface.writeFloatLE(s, 188 + i * 8);
        md3Surface.writeFloatLE(t, 192 + i * 8);
    });
    [[0, 0, 0], [640, 0, 0], [0, 0, 640]].forEach((xyz, i) => {
        xyz.forEach((value, axis) => md3Surface.writeInt16LE(value, 212 + i * 8 + axis * 2));
    });
    const md3Header = Buffer.alloc(108);
    md3Header.write('IDP3', 0, 'ascii');
    md3Header.writeInt32LE(15, 4);
    md3Header.write('Tri', 8, 'ascii');
    md3Header.writeInt32LE(1, 76);
    md3Header.writeInt32LE(1, 84);
    md3Header.writeInt32LE(108, 92);
    md3Header.writeInt32LE(164, 100);
    md3Header.writeInt32LE(400, 104);
    const md3Source = new Uint8Array(Buffer.concat([md3Header, Buffer.alloc(56), md3Surface]));
    const fromMd3 = await importAsset({ format: 'md3', source: md3Source, resources: { 'tex.png': png } });
    assert.equal(fromMd3.report.definitions, 1);
    assert.equal(fromMd3.report.objects, 1);
    assert.equal(fromMd3.report.vertices, 3);
    assert.equal(fromMd3.report.faces, 1);
    assert.equal(fromMd3.report.materials, 2);
    assert.equal(fromMd3.report.textures, 1);
    assert.equal(fromMd3.report.uvCorners, 3);
    assert.deepEqual(fromMd3.report.warnings, []);
    const md3Bounds = Project.open(fromMd3.project.current().text).current().summary().worldBounds;
    assert.deepEqual(md3Bounds.min.map((value) => Math.round(value)), [0, 0, 0]);
    assert.deepEqual(md3Bounds.max.map((value) => Math.round(value)), [10, 10, 0]);
    await assert.rejects(() => importAsset({ format: 'md3', source: md3Source, strict: true }), /tex/);
    await assert.rejects(() => importAsset({ format: 'md3', source: new Uint8Array(Buffer.from('IDP3', 'ascii')) }), /108|header/i);
});

test('MD5 mesh imports bind pose weights through the public API', async () => {
    const png = new Uint8Array(Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAFgwJ/lYQ3WQAAAABJRU5ErkJggg==', 'base64'));
    const source = new TextEncoder().encode([
        'MD5Version 10', 'commandline ""', 'numJoints 2', 'numMeshes 1',
        'joints {', ' "root" -1 ( 0 0 0 ) ( 0 0 0 )', ' "shift" 0 ( 0 10 0 ) ( 0 0 0 )', '}',
        'mesh {', ' shader "tex"', ' numverts 4',
        ' vert 0 ( 0 1 ) 0 1', ' vert 1 ( 1 1 ) 1 1', ' vert 2 ( 1 0 ) 2 1', ' vert 3 ( 0 0 ) 3 1',
        ' numtris 2', ' tri 0 0 1 2', ' tri 1 0 2 3', ' numweights 4',
        ' weight 0 1 1.0 ( 0 -10 0 )', ' weight 1 1 1.0 ( 10 -10 0 )',
        ' weight 2 1 1.0 ( 10 0 0 )', ' weight 3 1 1.0 ( 0 0 0 )', '}',
    ].join('\n'));
    const imported = await importAsset({ format: 'md5mesh', source, resources: { 'tex.png': png } });
    assert.equal(imported.report.definitions, 1);
    assert.equal(imported.report.objects, 1);
    assert.equal(imported.report.vertices, 4);
    assert.equal(imported.report.faces, 2);
    assert.equal(imported.report.materials, 2);
    assert.equal(imported.report.textures, 1);
    assert.equal(imported.report.uvCorners, 6);
    assert.equal(imported.report.joints, 2);
    assert.deepEqual(imported.report.warnings, []);
    const bounds = Project.open(imported.project.current().text).current().summary().worldBounds;
    assert.deepEqual(bounds.min.map((value) => Math.round(value)), [0, 0, -10]);
    assert.deepEqual(bounds.max.map((value) => Math.round(value)), [10, 0, 0]);
    await assert.rejects(() => importAsset({ format: 'md5mesh', source, strict: true }), /tex/);
    await assert.rejects(() => importAsset({ format: 'md5mesh', source: new TextEncoder().encode('MD5Version 9') }), /MD5Version|version/i);
});

test('Blitz3D B3D imports node hierarchy and brush materials', async () => {
    const png = new Uint8Array(Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAFgwJ/lYQ3WQAAAABJRU5ErkJggg==', 'base64'));
    const chunk = (tag, payload) => {
        const head = Buffer.alloc(8);
        head.write(tag, 0, 'ascii');
        head.writeUInt32LE(payload.length, 4);
        return Buffer.concat([head, payload]);
    };
    const cstr = (text) => Buffer.concat([Buffer.from(text, 'ascii'), Buffer.from([0])]);
    const texs = Buffer.concat([cstr('tex.png'), Buffer.alloc(8), Buffer.alloc(20)]);
    const brusParts = [];
    const brushCount = Buffer.alloc(4); brushCount.writeInt32LE(1, 0); brusParts.push(brushCount, cstr('Paint'));
    const brushTail = Buffer.alloc(32);
    [0.8, 0.2, 0.1, 1, 0.25].forEach((value, i) => brushTail.writeFloatLE(value, i * 4));
    [1, 0, 0].forEach((value, i) => brushTail.writeInt32LE(value, 20 + i * 4));
    brusParts.push(brushTail);
    const brus = Buffer.concat(brusParts);
    const vrts = Buffer.alloc(12 + 3 * 32);
    [1, 1, 2].forEach((value, i) => vrts.writeInt32LE(value, i * 4));
    [[10, 0, 0, 0, 0, -1, 0, 1], [0, 0, 0, 0, 0, -1, 1, 1], [10, 10, 0, 0, 0, -1, 0, 0]].forEach((values, vi) => {
        values.forEach((value, i) => vrts.writeFloatLE(value, 12 + vi * 32 + i * 4));
    });
    const tris = Buffer.alloc(16);
    [0, 0, 1, 2].forEach((value, i) => tris.writeInt32LE(value, i * 4));
    const mesh = chunk('MESH', Buffer.concat([Buffer.from([0, 0, 0, 0]), chunk('VRTS', vrts), chunk('TRIS', tris)]));
    const nodeHead = Buffer.alloc(4 + 10 * 4);
    cstr('Tri').copy(nodeHead, 0);
    [0, 0, 0, 1, 1, 1, 1, 0, 0, 0].forEach((value, i) => nodeHead.writeFloatLE(value, 4 + i * 4));
    const node = chunk('NODE', Buffer.concat([nodeHead, mesh]));
    const version = Buffer.alloc(4); version.writeInt32LE(1, 0);
    const source = new Uint8Array(chunk('BB3D', Buffer.concat([version, chunk('TEXS', texs), chunk('BRUS', brus), node])));
    const imported = await importAsset({ format: 'b3d', source, resources: { 'tex.png': png } });
    assert.equal(imported.report.definitions, 1);
    assert.equal(imported.report.objects, 1);
    assert.equal(imported.report.vertices, 3);
    assert.equal(imported.report.faces, 1);
    assert.equal(imported.report.materials, 2);
    assert.equal(imported.report.textures, 1);
    assert.equal(imported.report.uvCorners, 3);
    assert.deepEqual(imported.report.warnings, []);
    const bounds = Project.open(imported.project.current().text).current().summary().worldBounds;
    assert.deepEqual(bounds.min.map((value) => Math.round(value)), [0, 0, 0]);
    assert.deepEqual(bounds.max.map((value) => Math.round(value)), [10, 10, 0]);
    await assert.rejects(() => importAsset({ format: 'b3d', source, strict: true }), /tex/);
    await assert.rejects(() => importAsset({ format: 'b3d', source: new Uint8Array(Buffer.from('<mesh>', 'ascii')) }), /BB3D/);
});

test('Quake MDL imports palette-decoded skin and first frame', async () => {
    const header = Buffer.alloc(84);
    header.write('IDPO', 0, 'ascii');
    header.writeInt32LE(6, 4);
    [1, 1, 1, 0, 0, 0].forEach((value, i) => header.writeFloatLE(value, 8 + i * 4));
    [10, 0, 0, 0].forEach((value, i) => header.writeFloatLE(value, 32 + i * 4));
    [1, 1, 1, 3, 1, 1, 0, 0].forEach((value, i) => header.writeInt32LE(value, 48 + i * 4));
    header.writeFloatLE(0, 80);
    const skin = Buffer.from([0, 0, 0, 0, 1]);
    const stverts = Buffer.alloc(3 * 12);
    const triangles = Buffer.alloc(16);
    [1, 0, 2, 1].forEach((value, i) => triangles.writeInt32LE(value, i * 4));
    const frame = Buffer.concat([Buffer.alloc(4 + 8 + 16), Buffer.from([0, 0, 0, 0, 10, 0, 0, 0, 0, 10, 0, 0])]);
    const source = new Uint8Array(Buffer.concat([header, skin, stverts, triangles, frame]));
    const palette = new Uint8Array(768);
    palette[3] = 255;
    const imported = await importAsset({ format: 'mdl', source, resources: { 'palette.lmp': palette } });
    assert.equal(imported.report.definitions, 1);
    assert.equal(imported.report.objects, 1);
    assert.equal(imported.report.vertices, 3);
    assert.equal(imported.report.faces, 1);
    assert.equal(imported.report.materials, 2);
    assert.equal(imported.report.textures, 1);
    assert.equal(imported.report.uvCorners, 3);
    assert.deepEqual(imported.report.warnings, []);
    const bounds = Project.open(imported.project.current().text).current().summary().worldBounds;
    assert.deepEqual(bounds.min.map((value) => Math.round(value)), [0, 0, -10]);
    assert.deepEqual(bounds.max.map((value) => Math.round(value)), [10, 0, 0]);
    await assert.rejects(() => importAsset({ format: 'mdl', source, strict: true }), /palette/i);
    await assert.rejects(() => importAsset({ format: 'mdl', source: new Uint8Array(Buffer.from('IDST', 'ascii')) }), /IDST|IDPO/i);
});

test('OpenGEX imports metric units transforms materials and UVs', async () => {
    const png = new Uint8Array(Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAFgwJ/lYQ3WQAAAABJRU5ErkJggg==', 'base64'));
    const source = new TextEncoder().encode([
        'Metric (key = "distance") { float { 0.001 } }',
        'Metric (key = "up") { string { "y" } }',
        'Material $mat {',
        '  Name { string { "Paint" } }',
        '  Color (attrib = "diffuse") { float[3] { {1, 0, 0} } }',
        '  Texture (attrib = "diffuse") { string { "tex.png" } }',
        '}',
        'GeometryObject $geo {',
        '  Name { string { "Tri" } }',
        '  Mesh (primitive = "triangles") {',
        '    VertexArray (attrib = "position") { float[3] { {0, 0, 0}, {10, 0, 0}, {0, 10, 0} } }',
        '    VertexArray (attrib = "texcoord") { float[2] { {0, 0}, {1, 0}, {0, 1} } }',
        '    IndexArray { uint32[3] { {0, 1, 2} } }',
        '  }',
        '}',
        'GeometryNode $node {',
        '  Name { string { "Tri" } }',
        '  ObjectRef { ref { $geo } }',
        '  MaterialRef { ref { $mat } }',
        '  Transform { float[12] { {1, 0, 0}, {0, 1, 0}, {0, 0, 1}, {5, 0, 0} } }',
        '}',
    ].join('\n'));
    const imported = await importAsset({ format: 'ogex', source, resources: { 'tex.png': png } });
    assert.equal(imported.report.definitions, 1);
    assert.equal(imported.report.objects, 1);
    assert.equal(imported.report.vertices, 3);
    assert.equal(imported.report.faces, 1);
    assert.equal(imported.report.materials, 2);
    assert.equal(imported.report.textures, 1);
    assert.equal(imported.report.uvCorners, 3);
    assert.deepEqual(imported.report.warnings, []);
    const bounds = Project.open(imported.project.current().text).current().summary().worldBounds;
    assert.deepEqual(bounds.min.map((value) => Math.round(value)), [5, 0, 0]);
    assert.deepEqual(bounds.max.map((value) => Math.round(value)), [15, 10, 0]);
    await assert.rejects(() => importAsset({ format: 'ogex', source, strict: true }), /tex/);
    await assert.rejects(() => importAsset({ format: 'ogex', source: new TextEncoder().encode('GeometryObject $broken { }') }), /Mesh|ogex/i);
});

test('Open Inventor ASCII imports scene graph transforms materials and UVs', async () => {
    const png = new Uint8Array(Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAFgwJ/lYQ3WQAAAABJRU5ErkJggg==', 'base64'));
    const source = new TextEncoder().encode([
        '#Inventor V2.1 ascii',
        'Separator "Tri" {',
        '  Transform { translation 5 0 0 }',
        '  Material { diffuseColor 1 0 0 shininess 0.2 }',
        '  Texture2 { filename "tex.png" }',
        '  Coordinate3 { point [ 0 0 0, 10 0 0, 0 10 0 ] }',
        '  TextureCoordinate2 { point [ 0 0, 1 0, 0 1 ] }',
        '  IndexedFaceSet { coordIndex [ 0, 1, 2, -1 ] textureCoordIndex [ 0, 1, 2, -1 ] }',
        '}',
    ].join('\n'));
    const imported = await importAsset({ format: 'iv', source, resources: { 'tex.png': png } });
    assert.equal(imported.report.definitions, 1);
    assert.equal(imported.report.objects, 1);
    assert.equal(imported.report.vertices, 3);
    assert.equal(imported.report.faces, 1);
    assert.equal(imported.report.materials, 2);
    assert.equal(imported.report.textures, 1);
    assert.equal(imported.report.uvCorners, 3);
    assert.deepEqual(imported.report.warnings, []);
    const bounds = Project.open(imported.project.current().text).current().summary().worldBounds;
    assert.deepEqual(bounds.min.map((value) => Math.round(value)), [5, 0, 0]);
    assert.deepEqual(bounds.max.map((value) => Math.round(value)), [15, 10, 0]);
    await assert.rejects(() => importAsset({ format: 'inventor', source, strict: true }), /tex/);
    await assert.rejects(() => importAsset({ format: 'iv', source: new TextEncoder().encode('#Inventor V2.1 binary\n') }), /ASCII/i);
    await assert.rejects(() => importAsset({ format: 'iv', source: new TextEncoder().encode('not inventor') }), /Inventor/i);
});

test('POV-Ray mesh2 imports texture lists and modifiers through the public API', async () => {
    const png = new Uint8Array(Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAFgwJ/lYQ3WQAAAABJRU5ErkJggg==', 'base64'));
    const source = new TextEncoder().encode([
        'mesh2 {',
        '  vertex_vectors { 3, <0, 0, 0>, <10, 0, 0>, <0, 10, 0> }',
        '  uv_vectors { 3, <0, 0>, <1, 0>, <0, 1> }',
        '  texture_list { 1, texture { pigment { rgb <1, 0, 0> image_map { png "tex.png" } } finish { phong 0.2 } } }',
        '  face_indices { 1, <0, 1, 2>, 0 }',
        '}',
        'translate <5, 0, 0>',
    ].join('\n'));
    const imported = await importAsset({ format: 'pov', source, resources: { 'tex.png': png } });
    assert.equal(imported.report.definitions, 1);
    assert.equal(imported.report.objects, 1);
    assert.equal(imported.report.vertices, 3);
    assert.equal(imported.report.faces, 1);
    assert.equal(imported.report.materials, 2);
    assert.equal(imported.report.textures, 1);
    assert.equal(imported.report.uvCorners, 3);
    assert.deepEqual(imported.report.warnings, []);
    const bounds = Project.open(imported.project.current().text).current().summary().worldBounds;
    assert.deepEqual(bounds.min.map((value) => Math.round(value)), [5, 0, 0]);
    assert.deepEqual(bounds.max.map((value) => Math.round(value)), [15, 10, 0]);
    await assert.rejects(() => importAsset({ format: 'pov', source, strict: true }), /tex/);
    await assert.rejects(() => importAsset({ format: 'pov', source: new TextEncoder().encode('sphere { <0,0,0>, 1 }') }), /mesh2/i);
});

test('Neutral File Format imports surface polygons and indexed blocks through the public API', async () => {
    const source = new TextEncoder().encode([
        '# NFF fixture',
        'f 1 0 0 0.8 0.2 16 0 1',
        'p 3 0 0 0 10 0 0 0 10 0',
    ].join('\n'));
    const imported = await importAsset({ format: 'nff', source, strict: true });
    assert.equal(imported.report.definitions, 1);
    assert.equal(imported.report.objects, 1);
    assert.equal(imported.report.vertices, 3);
    assert.equal(imported.report.faces, 1);
    assert.equal(imported.report.materials, 2);
    assert.equal(imported.report.textures, 0);
    assert.equal(imported.report.uvCorners, 0);
    assert.deepEqual(imported.report.warnings, []);
    const bounds = Project.open(imported.project.current().text).current().summary().worldBounds;
    assert.deepEqual(bounds.min.map((value) => Math.round(value)), [0, 0, 0]);
    assert.deepEqual(bounds.max.map((value) => Math.round(value)), [10, 10, 0]);
    await assert.rejects(() => importAsset({ format: 'nff', source: new TextEncoder().encode('f 1 0 0 0.8 0.2 16 0 1\np 2 0 0 0 1 0 0') }), /polygon|three/i);

    const block = new TextEncoder().encode([
        'f 0 1 0 0.8 0 10 0 1',
        'vertices 3',
        '0 0 0',
        '4 0 0',
        '0 4 0',
        'triangle 0 1 2',
    ].join('\n'));
    const fromBlock = await importAsset({ format: 'nff', source: block, strict: true });
    assert.equal(fromBlock.report.faces, 1);
    assert.equal(fromBlock.report.vertices, 3);
    const blockBounds = Project.open(fromBlock.project.current().text).current().summary().worldBounds;
    assert.deepEqual(blockBounds.max.map((value) => Math.round(value)), [4, 4, 0]);
});

test('XGL imports XML objects and inline textures through the public API', async () => {
    const source = new TextEncoder().encode([
        '<?xml version="1.0"?>',
        '<WORLD>',
        '  <BACKGROUND><BACKCOLOR>1,1,1</BACKCOLOR></BACKGROUND>',
        '  <LIGHTING><AMBIENT>0,0,0</AMBIENT></LIGHTING>',
        '  <OBJECT>',
        '    <NAME>Tri</NAME>',
        '    <TRANSFORM><FORWARD>0,0,1</FORWARD><UP>0,1,0</UP><POSITION>5,0,0</POSITION><SCALE>1</SCALE></TRANSFORM>',
        '    <MESH>',
        '      <MAT ID="0"><AMB>0,0,0</AMB><DIFF>1,0,0</DIFF><SHINE>64</SHINE><ALPHA>1</ALPHA></MAT>',
        '      <TEXTURE ID="0"><TEXTURERGB WIDTH="1" HEIGHT="1">FF0000</TEXTURERGB></TEXTURE>',
        '      <P ID="0">0,0,0</P><P ID="1">10,0,0</P><P ID="2">0,10,0</P>',
        '      <TC ID="0">0,1</TC><TC ID="1">1,1</TC><TC ID="2">0,0</TC>',
        '      <F>',
        '        <MATREF>0</MATREF><TEXTUREREF>0</TEXTUREREF>',
        '        <FV1><PREF>0</PREF><TCREF>0</TCREF></FV1>',
        '        <FV2><PREF>1</PREF><TCREF>1</TCREF></FV2>',
        '        <FV3><PREF>2</PREF><TCREF>2</TCREF></FV3>',
        '      </F>',
        '    </MESH>',
        '  </OBJECT>',
        '</WORLD>',
    ].join('\n'));
    const imported = await importAsset({ format: 'xgl', source, strict: true });
    assert.equal(imported.report.definitions, 1);
    assert.equal(imported.report.objects, 1);
    assert.equal(imported.report.vertices, 3);
    assert.equal(imported.report.faces, 1);
    assert.equal(imported.report.materials, 2);
    assert.equal(imported.report.textures, 1);
    assert.equal(imported.report.uvCorners, 3);
    assert.deepEqual(imported.report.warnings, []);
    const bounds = Project.open(imported.project.current().text).current().summary().worldBounds;
    assert.deepEqual(bounds.min.map((value) => Math.round(value)), [5, 0, 0]);
    assert.deepEqual(bounds.max.map((value) => Math.round(value)), [15, 10, 0]);
    await assert.rejects(() => importAsset({ format: 'xgl', source: new TextEncoder().encode('<WORLD/>') }), /mesh|face/i);
    await assert.rejects(() => importAsset({ format: 'xgl', source: new TextEncoder().encode('not xml') }), /XML/i);
});

test('Quake III BSP v46 imports IBSP mesh faces and swaps Z-up axes through the public API', async () => {
    const png = new Uint8Array(Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAFgwJ/lYQ3WQAAAABJRU5ErkJggg==', 'base64'));
    const texture = Buffer.alloc(72);
    texture.write('textures/tex', 0, 'ascii');
    const vertexes = Buffer.alloc(3 * 44);
    [[[0, 0, 0], [0, 1]], [[10, 0, 0], [1, 1]], [[0, 0, 10], [0, 0]]].forEach(([position, uv], i) => {
        position.forEach((value, axis) => vertexes.writeFloatLE(value, i * 44 + axis * 4));
        uv.forEach((value, axis) => vertexes.writeFloatLE(value, i * 44 + 12 + axis * 4));
        [0, 0, 1].forEach((value, axis) => vertexes.writeFloatLE(value, i * 44 + 28 + axis * 4));
        vertexes.set([255, 255, 255, 255], i * 44 + 40);
    });
    const meshverts = Buffer.alloc(12);
    [0, 1, 2].forEach((value, i) => meshverts.writeInt32LE(value, i * 4));
    const face = Buffer.alloc(104);
    [0, -1, 3, 0, 3, 0, 3, 0].forEach((value, i) => face.writeInt32LE(value, i * 4));
    const header = Buffer.alloc(144);
    header.write('IBSP', 0, 'ascii');
    header.writeInt32LE(46, 4);
    const lumps = [[1, texture, 144], [10, vertexes, 216], [11, meshverts, 348], [13, face, 360]];
    for (const [index, bytes, offset] of lumps) {
        header.writeInt32LE(offset, 8 + index * 8);
        header.writeInt32LE(bytes.length, 12 + index * 8);
    }
    const source = new Uint8Array(Buffer.concat([header, texture, vertexes, meshverts, face]));
    const imported = await importAsset({ format: 'q3bsp', source, resources: { 'tex.png': png }, strict: true });
    assert.equal(imported.report.definitions, 1);
    assert.equal(imported.report.objects, 1);
    assert.equal(imported.report.vertices, 3);
    assert.equal(imported.report.faces, 1);
    assert.equal(imported.report.materials, 2);
    assert.equal(imported.report.textures, 1);
    assert.equal(imported.report.uvCorners, 3);
    assert.deepEqual(imported.report.warnings, []);
    const bounds = Project.open(imported.project.current().text).current().summary().worldBounds;
    assert.deepEqual(bounds.min.map((value) => Math.round(value)), [0, 0, 0]);
    assert.deepEqual(bounds.max.map((value) => Math.round(value)), [10, 10, 0]);
    await assert.rejects(() => importAsset({ format: 'q3bsp', source, strict: true }), /tex/);
    await assert.rejects(() => importAsset({ format: 'q3bsp', source: new Uint8Array(Buffer.from('NOTQ', 'ascii')) }), /IBSP/i);
    const wrongVersion = Buffer.from(source);
    wrongVersion.writeInt32LE(47, 4);
    await assert.rejects(() => importAsset({ format: 'q3bsp', source: new Uint8Array(wrongVersion) }), /version/i);
});

test('VTK legacy PolyData imports colored polygons through the public API', async () => {
    const source = new TextEncoder().encode([
        '# vtk DataFile Version 3.0',
        'vtk fixture',
        'ASCII',
        'DATASET POLYDATA',
        'POINTS 4 float',
        '0 0 0 10 0 0 10 10 0 0 10 0',
        'POLYGONS 1 5',
        '4 0 1 2 3',
        'CELL_DATA 1',
        'COLOR_SCALARS colors 3',
        '1 0 0',
        '',
    ].join('\n'));
    const imported = await importAsset({ format: 'vtk', source, strict: true });
    assert.equal(imported.report.definitions, 1);
    assert.equal(imported.report.objects, 1);
    assert.equal(imported.report.vertices, 4);
    assert.equal(imported.report.faces, 2);
    assert.equal(imported.report.materials, 2);
    assert.equal(imported.report.textures, 0);
    assert.equal(imported.report.uvCorners, 0);
    assert.deepEqual(imported.report.warnings, []);
    const bounds = Project.open(imported.project.current().text).current().summary().worldBounds;
    assert.deepEqual(bounds.min.map((value) => Math.round(value)), [0, 0, 0]);
    assert.deepEqual(bounds.max.map((value) => Math.round(value)), [10, 10, 0]);
    await assert.rejects(
        () => importAsset({ format: 'vtk', source: new TextEncoder().encode('# vtk DataFile Version 3.0\nt\nBINARY\nDATASET POLYDATA\n') }),
        /binary/i,
    );
});

test('Medit mesh imports vertices and triangular cells through the public API', async () => {
    const source = new TextEncoder().encode([
        'MeshVersionFormatted 1',
        '# medit fixture',
        'Dimension 3',
        'Vertices 4',
        '0 0 0 1',
        '10 0 0 1',
        '10 10 0 1',
        '0 10 0 1',
        'Triangles 2',
        '1 2 3 1',
        '1 3 4 1',
        'End',
        '',
    ].join('\n'));
    const imported = await importAsset({ format: 'medit', source, strict: true });
    assert.equal(imported.report.definitions, 1);
    assert.equal(imported.report.objects, 1);
    assert.equal(imported.report.vertices, 4);
    assert.equal(imported.report.faces, 2);
    assert.equal(imported.report.materials, 1);
    assert.deepEqual(imported.report.warnings, []);
    const bounds = Project.open(imported.project.current().text).current().summary().worldBounds;
    assert.deepEqual(bounds.min.map((value) => Math.round(value)), [0, 0, 0]);
    assert.deepEqual(bounds.max.map((value) => Math.round(value)), [10, 10, 0]);
    await assert.rejects(() => importAsset({ format: 'medit', source: new TextEncoder().encode('0 0 0 0') }), /MeshVersionFormatted/i);
});

test('Quake II BSP v38 imports IBSP faces and swaps Z-up axes through the public API', async () => {
    const png = new Uint8Array(Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAFgwJ/lYQ3WQAAAABJRU5ErkJggg==', 'base64'));
    const vertexes = Buffer.alloc(3 * 12);
    [[0, 0, 0], [10, 0, 0], [0, 0, 10]].forEach((position, i) => {
        position.forEach((value, axis) => vertexes.writeFloatLE(value, i * 12 + axis * 4));
    });
    const texinfo = Buffer.alloc(76);
    texinfo.writeFloatLE(0.5, 12);
    texinfo.writeFloatLE(0.5, 28);
    texinfo.write('textures/tex', 40, 'ascii');
    const face = Buffer.alloc(20);
    face.writeUInt32LE(0, 4);
    face.writeUInt16LE(3, 8);
    face.writeUInt16LE(0, 10);
    const edges = Buffer.alloc(12);
    [[0, 1], [1, 2], [2, 0]].forEach(([a, b], i) => {
        edges.writeUInt16LE(a, i * 4);
        edges.writeUInt16LE(b, i * 4 + 2);
    });
    const surfedges = Buffer.alloc(12);
    [0, 1, 2].forEach((value, i) => surfedges.writeInt32LE(value, i * 4));
    const header = Buffer.alloc(160);
    header.write('IBSP', 0, 'ascii');
    header.writeInt32LE(38, 4);
    const body = Buffer.concat([vertexes, texinfo, face, edges, surfedges]);
    const lumps = [[2, 0, vertexes.length], [5, 36, texinfo.length], [6, 112, face.length], [11, 132, edges.length], [12, 144, surfedges.length]];
    for (const [index, offset, length] of lumps) {
        header.writeInt32LE(160 + offset, 8 + index * 8);
        header.writeInt32LE(length, 12 + index * 8);
    }
    const source = new Uint8Array(Buffer.concat([header, body]));
    const imported = await importAsset({ format: 'q2bsp', source, resources: { 'tex.png': png }, strict: true });
    assert.equal(imported.report.definitions, 1);
    assert.equal(imported.report.objects, 1);
    assert.equal(imported.report.vertices, 3);
    assert.equal(imported.report.faces, 1);
    assert.equal(imported.report.materials, 2);
    assert.equal(imported.report.textures, 1);
    assert.equal(imported.report.uvCorners, 3);
    assert.deepEqual(imported.report.warnings, []);
    const bounds = Project.open(imported.project.current().text).current().summary().worldBounds;
    assert.deepEqual(bounds.min.map((value) => Math.round(value)), [0, 0, 0]);
    assert.deepEqual(bounds.max.map((value) => Math.round(value)), [10, 10, 0]);
    await assert.rejects(() => importAsset({ format: 'q2bsp', source, strict: true }), /tex/);
    await assert.rejects(() => importAsset({ format: 'q2bsp', source: new Uint8Array(Buffer.from('NOTQ', 'ascii')) }), /IBSP/i);
    const wrongVersion = Buffer.from(source);
    wrongVersion.writeInt32LE(46, 4);
    await assert.rejects(() => importAsset({ format: 'q2bsp', source: new Uint8Array(wrongVersion) }), /version/i);
});

test('RenderWare DFF imports atomic geometry and frame names through the public API', async () => {
    const rwVersion = 0x1803ffff;
    const chunk = (id, version, payload) => {
        const header = Buffer.alloc(12);
        header.writeUInt32LE(id >>> 0, 0);
        header.writeUInt32LE(payload.length, 4);
        header.writeUInt32LE(version >>> 0, 8);
        return Buffer.concat([header, payload]);
    };
    const geomStruct = Buffer.alloc(24 + 8 + 24 + 8 + 36);
    geomStruct.writeUInt16LE(0, 0);
    geomStruct.writeUInt8(0, 2);
    geomStruct.writeUInt8(0, 3);
    geomStruct.writeUInt32LE(1, 4);
    geomStruct.writeUInt32LE(3, 8);
    geomStruct.writeUInt32LE(1, 12);
    [1, 0, 0, 2].forEach((value, i) => geomStruct.writeUInt16LE(value, 16 + i * 2));
    [0, 0, 0, 10].forEach((value, i) => geomStruct.writeFloatLE(value, 24 + i * 4));
    geomStruct.writeUInt32LE(1, 40);
    geomStruct.writeUInt32LE(0, 44);
    [[0, 0, 0], [10, 0, 0], [0, 10, 0]].forEach((point, i) => point.forEach((value, axis) => geomStruct.writeFloatLE(value, 48 + i * 12 + axis * 4)));
    const materialStruct = Buffer.alloc(8 + 4 + 4 + 4 + 12);
    materialStruct.writeUInt32LE(0, 0);
    Buffer.from([255, 0, 0, 255]).copy(materialStruct, 4);
    materialStruct.writeUInt32LE(0, 8);
    materialStruct.writeUInt32LE(0, 12);
    [1, 0, 1].forEach((value, i) => materialStruct.writeFloatLE(value, 16 + i * 4));
    const material = chunk(0x0007, rwVersion, chunk(0x0001, rwVersion, materialStruct));
    const matListStruct = Buffer.alloc(8);
    matListStruct.writeUInt32LE(1, 0);
    matListStruct.writeInt32LE(-1, 4);
    const matList = Buffer.concat([chunk(0x0001, rwVersion, matListStruct), material]);
    const geometry = chunk(0x000f, rwVersion, Buffer.concat([chunk(0x0001, rwVersion, geomStruct), chunk(0x0008, rwVersion, matList)]));
    const geomListStruct = Buffer.alloc(4);
    geomListStruct.writeUInt32LE(1, 0);
    const geomList = chunk(0x001a, rwVersion, Buffer.concat([chunk(0x0001, rwVersion, geomListStruct), geometry]));
    const frameStruct = Buffer.alloc(4 + 48 + 4 + 4);
    frameStruct.writeUInt32LE(1, 0);
    [1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0].forEach((value, i) => frameStruct.writeFloatLE(value, 4 + i * 4));
    frameStruct.writeInt32LE(-1, 52);
    const frameList = chunk(0x000e, rwVersion, chunk(0x0001, rwVersion, frameStruct));
    const atomicStruct = Buffer.alloc(16);
    const atomic = chunk(0x0014, rwVersion, chunk(0x0001, rwVersion, atomicStruct));
    const clumpStruct = Buffer.alloc(4);
    clumpStruct.writeUInt32LE(1, 0);
    const source = new Uint8Array(chunk(0x0010, rwVersion, Buffer.concat([chunk(0x0001, rwVersion, clumpStruct), frameList, geomList, atomic])));
    const imported = await importAsset({ format: 'dff', source, strict: true });
    assert.equal(imported.report.definitions, 1);
    assert.equal(imported.report.objects, 1);
    assert.equal(imported.report.vertices, 3);
    assert.equal(imported.report.faces, 1);
    assert.equal(imported.report.materials, 2);
    assert.equal(imported.report.textures, 0);
    assert.deepEqual(imported.report.warnings, []);
    const bounds = Project.open(imported.project.current().text).current().summary().worldBounds;
    assert.deepEqual(bounds.min.map((value) => Math.round(value)), [0, 0, 0]);
    assert.deepEqual(bounds.max.map((value) => Math.round(value)), [10, 10, 0]);
    await assert.rejects(() => importAsset({ format: 'dff', source: new Uint8Array(Buffer.from('NOTD', 'ascii')) }), /chunk|clump/i);
});

test('RTCW MDC imports the first frame through the public API', async () => {
    const surface = Buffer.alloc(124);
    surface.writeUInt32LE(7, 0);
    surface.write('tri', 4, 'ascii');
    surface.writeUInt32LE(1, 72);
    surface.writeUInt32LE(1, 76);
    surface.writeUInt32LE(1, 80);
    surface.writeUInt32LE(3, 84);
    surface.writeUInt32LE(1, 88);
    const body = Buffer.alloc(12 + 68 + 24 + 24 + 12 + 2 + 2);
    let cursor = 0;
    const ofsTriangles = 124 + cursor;
    [0, 2, 1].forEach((value) => { body.writeUInt32LE(value, cursor); cursor += 4; });
    const ofsShaders = 124 + cursor;
    cursor += 68;
    const ofsTexCoords = 124 + cursor;
    [[0, 0], [1, 0], [0, 1]].forEach((uv) => uv.forEach((value) => { body.writeFloatLE(value, cursor); cursor += 4; }));
    const ofsBase = 124 + cursor;
    [[0, 0, 0], [640, 0, 0], [0, -640, 0]].forEach((point) => {
        point.forEach((value) => { body.writeInt16LE(value, cursor); cursor += 2; });
        body.writeUInt16LE(0, cursor); cursor += 2;
    });
    const ofsComp = 124 + cursor;
    for (let i = 0; i < 3; i += 1) { Buffer.from([127, 127, 127, 0]).copy(body, cursor); cursor += 4; }
    const ofsFrameBase = 124 + cursor;
    body.writeUInt16LE(0, cursor); cursor += 2;
    const ofsFrameComp = 124 + cursor;
    body.writeUInt16LE(0, cursor); cursor += 2;
    const ofsEnd = 124 + body.length;
    [[92, ofsTriangles], [96, ofsShaders], [100, ofsTexCoords], [104, ofsBase], [108, ofsComp], [112, ofsFrameBase], [116, ofsFrameComp], [120, ofsEnd]].forEach(([offset, value]) => surface.writeUInt32LE(value, offset));
    const header = Buffer.alloc(108);
    header.write('IDPC', 0, 'ascii');
    header.writeUInt32LE(2, 4);
    header.write('tri', 8, 'ascii');
    header.writeUInt32LE(1, 76);
    header.writeUInt32LE(1, 84);
    header.writeUInt32LE(108, 92);
    header.writeUInt32LE(164, 104);
    const frameInfo = Buffer.alloc(56);
    frameInfo.writeFloatLE(100, 36);
    const source = new Uint8Array(Buffer.concat([header, frameInfo, surface, body]));
    const imported = await importAsset({ format: 'mdc', source, strict: true });
    assert.equal(imported.report.definitions, 1);
    assert.equal(imported.report.objects, 1);
    assert.equal(imported.report.vertices, 3);
    assert.equal(imported.report.faces, 1);
    assert.equal(imported.report.materials, 2);
    assert.equal(imported.report.textures, 0);
    assert.equal(imported.report.uvCorners, 3);
    assert.deepEqual(imported.report.warnings, []);
    const bounds = Project.open(imported.project.current().text).current().summary().worldBounds;
    assert.deepEqual(bounds.min.map((value) => Math.round(value)), [0, 0, 0]);
    assert.deepEqual(bounds.max.map((value) => Math.round(value)), [10, 0, 10]);
    const badMagic = Buffer.alloc(108);
    badMagic.write('NOTM', 0, 'ascii');
    await assert.rejects(() => importAsset({ format: 'mdc', source: new Uint8Array(badMagic) }), /IDPC/i);
    const wrongVersion = Buffer.from(source);
    wrongVersion.writeUInt32LE(3, 4);
    await assert.rejects(() => importAsset({ format: 'mdc', source: new Uint8Array(wrongVersion) }), /version/i);
});

test('USDZ imports a zip-wrapped USDA layer and texture member through the public API', async () => {
    const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAFgwJ/lYQ3WQAAAABJRU5ErkJggg==', 'base64');
    const crcTable = Array.from({ length: 256 }, (_, index) => {
        let value = index;
        for (let bit = 0; bit < 8; bit += 1) value = value & 1 ? (value >>> 1) ^ 0xedb88320 : value >>> 1;
        return value >>> 0;
    });
    const crc32 = (bytes) => {
        let crc = 0xffffffff;
        for (const byte of bytes) crc = crcTable[(crc ^ byte) & 0xff] ^ (crc >>> 8);
        return (crc ^ 0xffffffff) >>> 0;
    };
    const zipStore = (entries) => {
        const locals = [];
        const central = [];
        let offset = 0;
        for (const [name, data] of entries) {
            const nameBytes = Buffer.from(name, 'utf8');
            const crc = crc32(data);
            const local = Buffer.alloc(30 + nameBytes.length);
            local.writeUInt32LE(0x04034b50, 0);
            local.writeUInt16LE(20, 4);
            local.writeUInt32LE(crc, 14);
            local.writeUInt32LE(data.length, 18);
            local.writeUInt32LE(data.length, 22);
            local.writeUInt16LE(nameBytes.length, 26);
            nameBytes.copy(local, 30);
            locals.push(local, data);
            const entry = Buffer.alloc(46 + nameBytes.length);
            entry.writeUInt32LE(0x02014b50, 0);
            entry.writeUInt16LE(20, 4);
            entry.writeUInt16LE(20, 6);
            entry.writeUInt32LE(crc, 16);
            entry.writeUInt32LE(data.length, 20);
            entry.writeUInt32LE(data.length, 24);
            entry.writeUInt16LE(nameBytes.length, 28);
            entry.writeUInt32LE(offset, 42);
            nameBytes.copy(entry, 46);
            central.push(entry);
            offset += local.length + data.length;
        }
        const localPart = Buffer.concat(locals);
        const centralPart = Buffer.concat(central);
        const end = Buffer.alloc(22);
        end.writeUInt32LE(0x06054b50, 0);
        end.writeUInt16LE(entries.length, 8);
        end.writeUInt16LE(entries.length, 10);
        end.writeUInt32LE(centralPart.length, 12);
        end.writeUInt32LE(localPart.length, 16);
        return Buffer.concat([localPart, centralPart, end]);
    };
    const layer = `#usda 1.0
(
    defaultPrim = "World"
    metersPerUnit = 0.001
    upAxis = "Y"
)

def Xform "World"
{
    def Mesh "Tri"
    {
        int[] faceVertexCounts = [3]
        int[] faceVertexIndices = [0, 1, 2]
        point3f[] points = [(0, 0, 0), (10, 0, 0), (0, 10, 0)]
        texCoord2f[] primvars:st = [(0, 0), (1, 0), (0, 1)] (
            interpolation = "faceVarying"
        )
        rel material:binding = </World/Looks/PanelMat>
    }

    def Scope "Looks"
    {
        def Material "PanelMat"
        {
            token outputs:surface.connect = </World/Looks/PanelMat/PreviewSurface.outputs:surface>
            def Shader "PreviewSurface"
            {
                uniform token info:id = "UsdPreviewSurface"
                color3f inputs:diffuseColor = (1, 1, 1)
                asset inputs:file = @texts/tex.png@ (
                    colorSpace = "sRGB"
                )
                float inputs:roughness = 0.5
            }
        }
    }
}
`;
    const source = new Uint8Array(zipStore([['model.usda', Buffer.from(layer, 'utf8')], ['texts/tex.png', png]]));
    const imported = await importAsset({ format: 'usdz', source, strict: true });
    assert.equal(imported.report.definitions, 1);
    assert.equal(imported.report.objects, 1);
    assert.equal(imported.report.vertices, 3);
    assert.equal(imported.report.faces, 1);
    assert.equal(imported.report.materials, 2);
    assert.equal(imported.report.textures, 1);
    assert.equal(imported.report.uvCorners, 3);
    assert.deepEqual(imported.report.warnings, []);
    const bounds = Project.open(imported.project.current().text).current().summary().worldBounds;
    assert.deepEqual(bounds.min.map((value) => Math.round(value)), [0, 0, 0]);
    assert.deepEqual(bounds.max.map((value) => Math.round(value)), [10, 10, 0]);
    await assert.rejects(() => importAsset({ format: 'usdz', source: new Uint8Array(Buffer.from('NOTZ', 'ascii')) }), /zip/i);
    const binaryLayer = new Uint8Array(zipStore([['model.usdc', Buffer.from('PXR-USDC', 'ascii')]]));
    await assert.rejects(() => importAsset({ format: 'usdz', source: binaryLayer }), /usdc/i);
});

test('an unsupported import request is refused with a stable code', async () => {
    await assert.rejects(() => importAsset({ format: 'usd', source: new Uint8Array() }), /invalid_input/);
    const controller = new AbortController();
    controller.abort();
    await assert.rejects(() => importAsset({ format: 'obj', source: new TextEncoder().encode(obj), signal: controller.signal }), /cancelled/);
});

test('COLLADA .dae imports Z_UP geometry in millimetres through the public API', async () => {
    const dae = [
        '<?xml version="1.0" encoding="utf-8"?>',
        '<COLLADA xmlns="http://www.collada.org/2005/11/COLLADASchema" version="1.4.1">',
        '<asset><unit meter="0.01"/><up_axis>Z_UP</up_axis></asset>',
        '<library_geometries><geometry id="tri" name="tri"><mesh>',
        '<source id="pos"><float_array id="pos-arr" count="9">0 0 0 100 0 0 0 100 0</float_array>',
        '<technique_common><accessor source="#pos-arr" count="3" stride="3"><param name="X" type="float"/><param name="Y" type="float"/><param name="Z" type="float"/></accessor></technique_common></source>',
        '<vertices id="verts"><input semantic="POSITION" source="#pos"/></vertices>',
        '<triangles count="1"><input semantic="VERTEX" source="#verts" offset="0"/><p>0 1 2</p></triangles>',
        '</mesh></geometry></library_geometries>',
        '<library_visual_scenes><visual_scene id="scene"><node id="n" name="n"><instance_geometry url="#tri"/></node></visual_scene></library_visual_scenes>',
        '<scene><instance_visual_scene url="#scene"/></scene>',
        '</COLLADA>',
    ].join('');
    for (const format of ['dae']) {
        const { report } = await importAsset({ format, source: new TextEncoder().encode(dae) });
        assert.equal(report.definitions, 1);
        assert.equal(report.objects, 1);
        assert.equal(report.faces, 1);
        assert.equal(report.vertices, 3);
    }
});

// ---------- PMX fixture writer (tiny numeric bytes, no reference asset) ----------

function encodePmx({ texture = 'tex/a.png', flags = 0, mainTexture = 0, faces = [[0, 1, 2]], rigged = false } = {}) {
    const parts = [];
    const u8 = (value) => parts.push(Buffer.from([value]));
    const i32 = (value) => { const slot = Buffer.alloc(4); slot.writeInt32LE(value); parts.push(slot); };
    const u32 = (value) => { const slot = Buffer.alloc(4); slot.writeUInt32LE(value); parts.push(slot); };
    const f32 = (value) => { const slot = Buffer.alloc(4); slot.writeFloatLE(value); parts.push(slot); };
    const str = (text) => { const bytes = Buffer.from(text, 'utf8'); const length = Buffer.alloc(4); length.writeInt32LE(bytes.length); parts.push(length, bytes); };

    parts.push(Buffer.from('PMX ', 'ascii'));
    f32(2.0);
    u8(8); // PMX globals length
    u8(1); // UTF-8
    u8(0); // additional UV channels
    [4, 4, 4, 4, 4, 4].forEach(u8);
    ['name', 'universal', 'comment-l', 'comment-u'].forEach(str);

    i32(3);
    const positions = [[0, 0, 0], [1, 0, 0], [0, 1, 0]];
    const uvs = [[0, 0], [1, 0], [0, 1]];
    positions.forEach((position, index) => {
        position.forEach(f32);
        [0, 0, 1].forEach(f32);
        uvs[index].forEach(f32);
        u8(0); // deform BDEF1
        i32(rigged ? 0 : -1); // bone index
        f32(0.5); // edge weight
    });

    i32(faces.length * 3);
    faces.forEach((face) => face.forEach(u32));

    i32(1);
    str(texture);

    i32(1);
    str('mat-l');
    str('mat-u');
    [0.2, 0.3, 0.4, 1.0].forEach(f32);
    [0.1, 0.1, 0.1].forEach(f32);
    f32(1.0); // specular power
    [0.05, 0.05, 0.05].forEach(f32);
    u8(flags);
    [0, 0, 0, 1].forEach(f32);
    f32(0.02); // edge size
    i32(mainTexture);
    i32(-1); // sphere texture
    u8(0); // sphere mode none
    u8(0); // independent toon
    i32(-1); // toon texture
    str('mat-comment');
    i32(faces.length * 3);

    i32(rigged ? 1 : 0); // bones
    if (rigged) {
        str('center'); str('center'); [0, 0, 0].forEach(f32); i32(-1); i32(0);
        u8(0); u8(0); [0, 1, 0].forEach(f32);
    }
    i32(0); // morphs
    i32(0); // display frames
    i32(0); // rigid bodies
    i32(0); // joints
    return Buffer.concat(parts);
}

test('VPD applies to the same PMX project and persists as one undoable clip', async () => {
    const { project, report } = await importAsset({
        format: 'pmx', source: encodePmx({ rigged: true }), resources: { 'tex/a.png': checkerPng() },
    });
    assert.equal(report.joints, 1);
    const source = Buffer.from('Vocaloid Pose Data file\n\nmesh.pmx;\n1;\nBone0{center\n1,0,0;\n0,0,0,1;\n}\n');
    const before = project.revision;
    importVpdPose(project, source, 'Pose');
    assert.equal(project.revision, before + 1);
    const reopened = Project.open(Buffer.from(project.save()).toString('utf8'));
    const state = reopened.evaluate({ clip: { name: 'Pose', frame: 0 } });
    assert.deepEqual(state.objects[0].vertices[0].position, [1, 0, 0]);
    assert.throws(() => importVpdPose(project, source, 'Pose'), /already exists/);
    assert.equal(project.revision, before + 1);
    project.undo();
    assert.deepEqual(project.current().summary().clips, []);
});

test('VMD publishes one undoable motion and samples fractional source frames after reopening', async () => {
    const { project } = await importAsset({
        format: 'pmx', source: encodePmx({ rigged: true }), resources: { 'tex/a.png': checkerPng() },
    });
    const header = Buffer.alloc(54);
    header.write('Vocaloid Motion Data 0002', 0);
    header.writeInt32LE(2, 50);
    const bone = (frame, end) => {
        const key = Buffer.alloc(111);
        key.write('center', 0);
        key.writeInt32LE(frame, 15);
        for (const offset of [19, 23, 27]) key.writeFloatLE(end, offset);
        key.writeFloatLE(1, 43);
        key.set([42, 42, 42, 42, 0, 42, 127, 42, 85, 85, 85, 85, 0, 85, 127, 85], 47);
        return key;
    };
    const vmd = Buffer.concat([header, bone(30, 8), bone(0, 0), Buffer.alloc(8)]);
    const revision = project.revision;
    const clip = importVmdMotion(project, vmd, 'Motion');
    assert.equal(clip.length, 30);
    assert.equal(project.revision, revision + 1);
    assert.throws(() => importVmdMotion(project, vmd, 'Motion'), /already exists/);
    assert.equal(project.revision, revision + 1);
    const reopened = Project.open(Buffer.from(project.save()).toString('utf8'));
    const at = (frame, fps) => reopened.evaluate({ clip: { name: clip.name, frame, fps } });
    const state = at(15.625);
    assert.equal(state.fps, 30);
    const t = 15.625 / 30;
    const expected = [8 * t ** 3, 8 * t, -8 * (1 - (1 - t) ** 3)];
    for (const [i, coordinate] of state.objects[0].vertices[0].position.entries()) {
        assert.ok(Math.abs(coordinate - expected[i]) < 0.02);
    }
    assert.deepEqual(at(12.5, 24).objects, state.objects);
    project.undo();
    assert.deepEqual(project.current().summary().clips, []);
});

const sampleBvh = () => Buffer.from([
    'HIERARCHY',
    'ROOT center',
    '{',
    '    OFFSET 0 0 0',
    '    CHANNELS 6 Xposition Yposition Zposition Yrotation Xrotation Zrotation',
    '    JOINT extra',
    '    {',
    '        OFFSET 10 0 0',
    '        CHANNELS 3 Xrotation Yrotation Zrotation',
    '        End Site',
    '        {',
    '            OFFSET 5 0 0',
    '        }',
    '    }',
    '}',
    'MOTION',
    'Frames: 3',
    'Frame Time: 0.25',
    '0 100 0 0 0 0   0 0 0',
    '4 110 0 0 90 0   0 0 90',
    '0 120 -6 0 0 180   0 0 0',
    '',
].join('\n'));

test('BVH motion imports through the public API with scaled root offsets and survives reopening', async () => {
    const { project } = await importAsset({
        format: 'pmx', source: encodePmx({ rigged: true }), resources: { 'tex/a.png': checkerPng() },
    });
    const before = project.revision;
    const result = importBvhMotion(project, sampleBvh(), { name: 'BvhWalk', positionScale: 2 });
    assert.equal(project.revision, before + 1);
    assert.equal(result.frameCount, 3);
    assert.ok(Math.abs(result.sourceFps - 4) < 1e-5);
    assert.deepEqual(result.unboundJoints, ['extra']);
    assert.ok(result.warnings.length >= 1);
    assert.equal(result.clip.length, Math.ceil((3 * 0.25) * 30));

    assert.throws(() => importBvhMotion(project, sampleBvh(), { name: 'BvhWalk' }), /already exists/);
    assert.equal(project.revision, before + 1);

    const reopened = Project.open(Buffer.from(project.save()).toString('utf8'));
    const at = (frame) => reopened.evaluate({ clip: { name: 'BvhWalk', frame, fps: result.sourceFps } });
    const h0 = at(0).joints.find((j) => j.name === 'center').head;
    const h1 = at(1).joints.find((j) => j.name === 'center').head;
    const delta = h1.map((v, i) => v - h0[i]);
    assert.ok(Math.hypot(...delta.map((v, i) => v - [8, 20, 0][i])) < 0.05, `root delta ${delta}`);

    project.undo();
    assert.equal(project.current().summary().clips.length, 0);
    project.redo();
    assert.equal(project.current().summary().clips.length, 1);
    const afterRedo = Project.open(Buffer.from(project.save()).toString('utf8')).evaluate({ clip: { name: 'BvhWalk', frame: 1, fps: result.sourceFps } });
    const redoHead = afterRedo.joints.find((j) => j.name === 'center').head;
    assert.ok(Math.hypot(...redoHead.map((v, i) => v - h1[i])) < 1e-4);
});

test('BVH motion rejects bad maps, scales and strict warnings without touching the project', async () => {
    const { project } = await importAsset({
        format: 'pmx', source: encodePmx({ rigged: true }), resources: { 'tex/a.png': checkerPng() },
    });
    const revision = project.revision;
    for (const positionScale of [0, -1, Number.NaN, Number.POSITIVE_INFINITY, 1e6]) {
        assert.throws(() => importBvhMotion(project, sampleBvh(), { name: 'Bad', positionScale }), /positionScale/);
    }
    assert.throws(() => importBvhMotion(project, sampleBvh(), { name: 'Bad', jointMap: {} }), /jointMap is empty/);
    assert.throws(() => importBvhMotion(project, sampleBvh(), { name: 'Bad', jointMap: { missing: 'center' } }), /unknown BVH joint/);
    assert.throws(() => importBvhMotion(project, sampleBvh(), { name: 'Bad', jointMap: { center: 'missingBone' } }), /unknown target joint/);
    assert.throws(
        () => importBvhMotion(project, sampleBvh(), { name: 'Bad', jointMap: { center: 'center', extra: 'center' } }),
        /more than one BVH joint/,
    );
    assert.throws(() => importBvhMotion(project, sampleBvh(), { name: 'Bad', strict: true }), /unbound/);
    assert.throws(() => importBvhMotion(project, sampleBvh(), { name: 'Bad', jointMap: { center: 'center' }, strict: true }), /unbound/);
    assert.throws(() => importBvhMotion(project, Buffer.from('not bvh'), { name: 'Bad' }), /BVH|invalid/i);
    assert.equal(project.revision, revision);
    assert.deepEqual(project.current().summary().clips, []);

    const mapped = importBvhMotion(project, sampleBvh(), { name: 'MappedOnly', jointMap: { center: 'center' } });
    assert.equal(mapped.unboundJoints.length, 1);
    assert.equal(project.current().summary().clips.length, 1);
});

function crc32(bytes) {
    let value = 0xffffffff;
    for (const byte of bytes) {
        value ^= byte;
        for (let bit = 0; bit < 8; bit += 1) value = (value >>> 1) ^ (0xedb88320 & -(value & 1));
    }
    return (value ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
    const head = Buffer.alloc(4);
    head.writeUInt32BE(data.length);
    const body = Buffer.concat([Buffer.from(type, 'latin1'), data]);
    const tail = Buffer.alloc(4);
    tail.writeUInt32BE(crc32(body));
    return Buffer.concat([head, body, tail]);
}

// 2×2 checker: red/green on the top row, blue/white on the bottom row.
function checkerPng() {
    const rows = [
        [[255, 0, 0, 255], [0, 255, 0, 255]],
        [[0, 0, 255, 255], [255, 255, 255, 255]],
    ];
    const raw = [];
    for (const row of rows) {
        raw.push(0);
        for (const pixel of row) raw.push(...pixel);
    }
    const ihdr = Buffer.alloc(13);
    ihdr.writeUInt32BE(2, 0);
    ihdr.writeUInt32BE(2, 4);
    ihdr[8] = 8;
    ihdr[9] = 6;
    return Buffer.concat([
        Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
        pngChunk('IHDR', ihdr),
        pngChunk('IDAT', deflateSync(Buffer.from(raw))),
        pngChunk('IEND', Buffer.alloc(0)),
    ]);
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

function readPngFromGlb(glb) {
    const buffer = Buffer.from(glb);
    const jsonLength = buffer.readUInt32LE(12);
    const json = JSON.parse(buffer.subarray(20, 20 + jsonLength).toString('utf8'));
    const binaryStart = 20 + jsonLength + 8;
    const binaryLength = buffer.readUInt32LE(20 + jsonLength);
    const bin = buffer.subarray(binaryStart, binaryStart + binaryLength);
    const image = json.images[0];
    const view = json.bufferViews[image.bufferView];
    const offset = view.byteOffset ?? 0;
    return decodePng(bin.subarray(offset, offset + view.byteLength));
}

test('importing a PMX through a dependency table keeps the mesh, material and 2×2 texture', async () => {
    const bytes = encodePmx();
    const png = checkerPng();
    const { project, report, pmx } = await importAsset({ format: 'pmx', source: bytes, resources: { 'tex/a.png': png } });

    assert.equal(project.revision, 1);
    assert.deepEqual(
        { definitions: report.definitions, objects: report.objects, vertices: report.vertices, faces: report.faces, uvCorners: report.uvCorners },
        { definitions: 1, objects: 1, vertices: 3, faces: 1, uvCorners: 3 },
    );

    assert.ok(pmx, 'the PMX report stays attached');
    assert.ok(pmx.complete);
    assert.equal(pmx.version, 2.0);
    assert.equal(pmx.versionPartial, false);
    assert.deepEqual(pmx.mapping.vertices, [0, 1, 2]);
    assert.deepEqual(pmx.mapping.materials, [0]);
    assert.deepEqual(pmx.mapping.faces, [0]);
    assert.deepEqual(pmx.mapping.textures, [0]);
    assert.ok(Math.abs(pmx.materials[0].diffuse[0] - 0.2) < 1e-6);
    assert.equal(pmx.materials[0].doubleSided, false);
    assert.equal(pmx.materials[0].mainTexture, 0);
    assert.equal(pmx.materials[0].faceCount, 3); // surface indices
    assert.equal(pmx.textures[0].resolved, true);
    assert.equal(pmx.textures[0].storedPath, 'tex/a.png');
    assert.deepEqual(pmx.unevaluated.map((section) => section.name), ['bone', 'morph', 'rigid_body', 'joint', 'soft_body']);

    // The checkerboard survives the document; read it back through a GLB round trip.
    const decoded = readPngFromGlb(project.current().exportGlb());
    assert.deepEqual(decoded.pixel(0, 0), [255, 0, 0, 255]);
    assert.deepEqual(decoded.pixel(1, 0), [0, 255, 0, 255]);
    assert.deepEqual(decoded.pixel(0, 1), [0, 0, 255, 255]);
    assert.deepEqual(decoded.pixel(1, 1), [255, 255, 255, 255]);

    const reopened = Project.open(project.current().text);
    assert.equal(reopened.current().summary().counts.vertices, 3);
    assert.equal(reopened.current().summary().counts.faces, 1);
});

test('importing a PMX resolves sibling files from the asset directory', async () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'open3d-pmx-'));
    try {
        const bytes = encodePmx();
        fs.writeFileSync(path.join(root, 'model.pmx'), bytes);
        fs.mkdirSync(path.join(root, 'tex'));
        fs.writeFileSync(path.join(root, 'tex', 'a.png'), checkerPng());

        const { project, pmx } = await importAsset({ format: 'pmx', source: bytes, sourcePath: path.join(root, 'model.pmx') });
        assert.equal(pmx.textures[0].resolved, true, 'the sibling texture resolves through the asset directory');
        const decoded = readPngFromGlb(project.current().exportGlb());
        assert.deepEqual(decoded.pixel(1, 1), [255, 255, 255, 255]);
    }
    finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test('PMX strict mode rejects the missing texture while the soft preview stays incomplete', async () => {
    const bytes = encodePmx();
    await assert.rejects(() => importAsset({ format: 'pmx', source: bytes, strict: true }), /invalid_input/);

    const preview = await importAsset({ format: 'pmx', source: bytes });
    assert.ok(preview.pmx);
    assert.equal(preview.pmx.complete, false);
    assert.ok(preview.pmx.softEntries.some((entry) => entry.code === 'pmx.resource.unavailable'));
});

test('PMX rejects foreign magic and truncated input', async () => {
    const bytes = encodePmx();
    await assert.rejects(() => importAsset({ format: 'pmx', source: Buffer.from('NOTPMX bytes', 'ascii') }), /invalid_input/);
    await assert.rejects(() => importAsset({ format: 'pmx', source: bytes.subarray(0, 4) }), /invalid_input/);
    await assert.rejects(() => importAsset({ format: 'pmx', source: bytes.subarray(0, Math.floor(bytes.length / 2)) }), /invalid_input/);
});

const skinnedMayaMotionSource = new TextEncoder().encode([
    "//Maya ASCII 2023 scene",
    "currentUnit -l centimeter -a degree -t film;",
    "createNode joint -n \"ja\";",
    "setAttr \".t\" -type \"double3\" 0 10 0;",
    "setAttr \".bps\" -type \"matrix\" 1 0 0 0 0 1 0 0 0 0 1 0 0 10 0 1;",
    "createNode joint -n \"jb\" -p \"ja\";",
    "setAttr \".t\" -type \"double3\" 0 10 0;",
    "setAttr \".bps\" -type \"matrix\" 1 0 0 0 0 1 0 0 0 0 1 0 0 20 0 1;",
    "createNode transform -n \"t1\";",
    "createNode mesh -n \"cage1\" -p \"t1\";",
    "setAttr \".io\" yes;",
    "setAttr \".vt[0:2]\" -type \"float3\" 0 0 0 1 0 0 0 1 0;",
    "setAttr \".ed[0:2]\" 0 1 0 2 1 0 2 0 0;",
    "setAttr \".fc[0]\" -type \"polyFaces\" f 3 0 -2 2;",
    "createNode skinCluster -n \"skinA\";",
    "setAttr \".skm\" -1;",
    "setAttr \".gm\" -type \"matrix\" 1 0 0 0 0 1 0 0 0 0 1 0 0 0 0 1;",
    "setAttr \".pm[0]\" -type \"matrix\" 1 0 0 0 0 1 0 0 0 0 1 0 0 -10 0 1;",
    "setAttr \".pm[1]\" -type \"matrix\" 1 0 0 0 0 1 0 0 0 0 1 0 0 -20 0 1;",
    "setAttr \".wl[0:2].w\" 1 0 1 2 0 0.5 1 0.5 1 1 1;",
    "createNode mesh -n \"drawn1\" -p \"t1\";",
    "connectAttr \"cage1.o\" \"skinA.ip[0].ig\";",
    "connectAttr \"skinA.og[0]\" \"drawn1.i\";",
    "connectAttr \"ja.wm\" \"skinA.ma[0]\";",
    "connectAttr \"jb.wm\" \"skinA.ma[1]\";",
    "createNode animCurveTA -n \"jaRz\";",
    "setAttr \".tan\" 2;",
    "setAttr -s 3 \".ktv\" 0 0 10 90 20 0;",
    "connectAttr \"jaRz.o\" \"ja.rz\";",
    "createNode animCurveTA -n \"jbRx\";",
    "setAttr \".tan\" 2;",
    "setAttr -s 2 \".ktv\" 0 0 20 -60;",
    "connectAttr \"jbRx.o\" \"jb.rx\";",
    "createNode animCurveTL -n \"jaTy\";",
    "setAttr \".tan\" 2;",
    "setAttr -s 3 \".ktv\" 0 0 10 10 20 0;",
    "connectAttr \"jaTy.o\" \"ja.ty\";",
    "createNode animCurveTL -n \"jbTx\";",
    "setAttr \".tan\" 2;",
    "setAttr -s 3 \".ktv\" 0 0 10 10 20 0;",
    "connectAttr \"jbTx.o\" \"jb.tx\";",
].join('\n'));

test('Maya source motion binds animCurve channels through the public API and survives reopen', async () => {
    const { project } = await importAsset({ format: 'ma', source: skinnedMayaMotionSource });
    const rev0 = project.revision;
    assert.throws(() => importMayaSourceMotion(project, skinnedMayaMotionSource, { name: 'BadStep', step: 0 }), /step/);
    assert.throws(() => importMayaSourceMotion(project, skinnedMayaMotionSource, { name: 'StrictPartial', jointMap: { ja: 'ja' }, strict: true }), /unbound/);
    assert.throws(() => importMayaSourceMotion(project, skinnedMayaMotionSource, { name: 'BadTarget', jointMap: { ja: 'ghost' } }), /unknown target joint/);
    assert.equal(project.revision, rev0);

    const prepared = importMayaSourceMotion(project, skinnedMayaMotionSource, { name: 'SourceMotion' });
    assert.equal(prepared.frameCount, 21);
    assert.equal(prepared.sourceFps, 24);
    assert.deepEqual([...prepared.unboundJoints], []);
    assert.deepEqual([...prepared.cycles], []);
    assert.deepEqual([...prepared.unsupported], []);
    assert.throws(() => importMayaSourceMotion(project, skinnedMayaMotionSource, { name: 'SourceMotion' }), /already exists/);

    const partial = importMayaSourceMotion(project, skinnedMayaMotionSource, { name: 'Partial', jointMap: { ja: 'ja' } });
    assert.deepEqual([...partial.unboundJoints], ['jb']);
    assert.equal(partial.translationTracks, 1);
    const partialTm = JSON.parse(partial.clip.timedMotionJson);
    assert.ok(partialTm.rotations.ja);
    assert.ok(!partialTm.rotations.jb);
    assert.ok(partialTm.translations.ja);
    assert.equal(partialTm.translations.jb, undefined);

    const tm = JSON.parse(prepared.clip.timedMotionJson);
    assert.equal(prepared.translationTracks, 2);
    assert.deepEqual(Object.keys(tm.translations).sort(), ['ja', 'jb']);
    assert.equal(tm.translations.ja.times.length, 21);
    assert.equal(tm.translations.ja.values.length, 21);
    assert.ok(tm.translations.ja.values.flat().every(Number.isFinite));
    // Curves replace attribute values, so frame 0 sits 100 mm below the bind rest head.
    assert.ok(Math.hypot(tm.translations.ja.values[0][0], tm.translations.ja.values[0][1] + 100, tm.translations.ja.values[0][2]) < 1e-3);
    // `jb.tx` is measured in `jb`'s local rest frame, rotated 90 degrees by `ja` at frame 10.
    assert.ok(Math.hypot(tm.translations.jb.values[10][0] - 100, tm.translations.jb.values[10][1], tm.translations.jb.values[10][2]) < 1e-3);
    assert.ok(tm.rotations.ja);
    assert.ok(tm.rotations.jb);

    const rest = project.evaluate();
    const posed = project.evaluate({ clip: { name: 'SourceMotion', frame: 10, fps: 24 } });
    assert.ok(posed.objects[0].vertices.some((v, i) => Math.hypot(...v.position.map((x, k) => x - rest.objects[0].vertices[i].position[k])) > 0.1));

    const reopened = Project.open(project.current().text);
    assert.deepEqual(reopened.evaluate({ clip: { name: 'SourceMotion', frame: 10, fps: 24 } }).objects, posed.objects);
    project.undo();
    project.undo();
    assert.throws(() => project.evaluate({ clip: { name: 'SourceMotion', frame: 1, fps: 24 } }));
    project.redo();
    project.redo();
    assert.deepEqual(project.evaluate({ clip: { name: 'SourceMotion', frame: 10, fps: 24 } }).objects, posed.objects);
});

test('static exports roundtrip through public import and report losses', async () => {
    const source = Project.create();
    source.edit([
        { kind: 'add-boxy', name: 'crate', size: [20, 20, 20] },
        { kind: 'place', name: 'crate-a', definition: 0, transform: { translation: [80, 35, 0] } },
    ]);
    const current = source.current();
    const expectedBounds = { min: [70, 25, -10], max: [90, 45, 10] };

    const stl = current.exportStaticReport('stl');
    assert.equal(stl.format, 'stl');
    assert.equal(stl.bytes, stl.data.length);
    assert.ok(stl.losses.some((loss) => loss.code === 'materials-omitted'));
    const fromStl = await importAsset({ format: 'stl', source: stl.data });
    assert.deepEqual(Project.open(fromStl.project.current().text).current().summary().worldBounds, expectedBounds);
    assert.equal(fromStl.report.faces, 12);

    const ply = current.exportStaticReport('ply');
    assert.equal(ply.data.subarray(0, 4).toString('ascii'), 'ply\n');
    const fromPly = await importAsset({ format: 'ply', source: ply.data });
    assert.deepEqual(Project.open(fromPly.project.current().text).current().summary().worldBounds, expectedBounds);

    const off = current.exportStaticReport('off');
    assert.equal(off.data.subarray(0, 5).toString('ascii'), 'COFF\n');
    const fromOff = await importAsset({ format: 'off', source: off.data });
    assert.deepEqual(Project.open(fromOff.project.current().text).current().summary().worldBounds, expectedBounds);

    const textured = Project.create();
    textured.edit([
        { kind: 'add-mesh', name: 'panel', positions: [[0, 0, 0], [20, 0, 0], [20, 20, 0], [0, 20, 0]], faces: [[0, 1, 2, 3]] },
        { kind: 'place', name: 'panel-a', definition: 0, transform: { translation: [30, 10, 5] } },
        {
            kind: 'set-uvs',
            definition: 0,
            samples: [
                { face: 0, corner: 0, uv: [0, 0] },
                { face: 0, corner: 1, uv: [1, 0] },
                { face: 0, corner: 2, uv: [1, 1] },
                { face: 0, corner: 3, uv: [0, 1] },
            ],
        },
        { kind: 'texture-add', name: 'panel_tex', data: checkerPng().toString('base64') },
        { kind: 'texture-assign', slot: 0, texture: 0 },
    ]);
    const obj = textured.current().exportStaticReport('obj');
    assert.ok(Buffer.from(obj.data).toString('utf8').startsWith('# Open3D native OBJ export\nmtllib scene.mtl\n'));
    assert.ok(Object.keys(obj.resources).includes('scene.mtl'), 'OBJ returns an MTL sidecar');
    assert.ok(Buffer.from(obj.resources['scene.mtl']).toString('utf8').includes('map_Kd textures/'));
    const fromObj = await importAsset({ format: 'obj', source: obj.data, resources: obj.resources, strict: true });
    assert.equal(fromObj.report.textures, 1);
    assert.equal(fromObj.report.uvCorners, 4);
    assert.equal(fromObj.report.faces, 1);
    assert.deepEqual(Project.open(fromObj.project.current().text).current().summary().worldBounds, {
        min: [30, 10, 5], max: [50, 30, 5],
    });

    const dae = textured.current().exportStaticReport('dae');
    const daeText = Buffer.from(dae.data).toString('utf8');
    assert.ok(daeText.startsWith('<?xml version="1.0" encoding="utf-8"?>'));
    assert.ok(daeText.includes('<polylist material="sym_0" count="1">'));
    assert.ok(Object.keys(dae.resources).some((path) => path.endsWith('.png')), 'COLLADA returns sidecar textures');
    const fromDae = await importAsset({ format: 'dae', source: dae.data, resources: dae.resources, strict: true });
    assert.equal(fromDae.report.textures, 1);
    assert.equal(fromDae.report.uvCorners, 6);
    assert.equal(fromDae.report.faces, 2);
    assert.deepEqual(Project.open(fromDae.project.current().text).current().summary().worldBounds, {
        min: [30, 10, 5], max: [50, 30, 5],
    });

    const gltf = textured.current().exportStaticReport('gltf');
    const gltfJson = JSON.parse(Buffer.from(gltf.data).toString('utf8'));
    assert.equal(gltfJson.asset.version, '2.0');
    assert.equal(gltfJson.buffers[0].uri, 'scene.bin');
    assert.ok(gltfJson.buffers[0].byteLength > 0);
    assert.ok(Object.keys(gltf.resources).includes('scene.bin'), 'glTF returns an external buffer');
    assert.ok(Object.keys(gltf.resources).some((path) => path.endsWith('.png')), 'glTF returns sidecar textures');
    const fromGltf = await importAsset({ format: 'gltf', source: gltf.data, resources: gltf.resources, strict: true });
    assert.equal(fromGltf.report.textures, 1);
    assert.equal(fromGltf.report.uvCorners, 6);
    assert.equal(fromGltf.report.faces, 2);
    assert.deepEqual(Project.open(fromGltf.project.current().text).current().summary().worldBounds, {
        min: [30, 10, 5], max: [50, 30, 5],
    });

    const threemf = textured.current().exportStaticReport('3mf');
    assert.equal(threemf.format, '3mf');
    assert.equal(Buffer.from(threemf.data).toString('hex').slice(0, 8), '504b0304');
    assert.deepEqual(Object.keys(threemf.resources), [], '3MF embeds textures in its package');
    const fromThreeMf = await importAsset({ format: '3mf', source: threemf.data, strict: true });
    assert.equal(fromThreeMf.report.textures, 1);
    assert.equal(fromThreeMf.report.uvCorners, 6);
    assert.equal(fromThreeMf.report.faces, 2);
    assert.equal(fromThreeMf.report.warnings.length, 0);
    assert.deepEqual(Project.open(fromThreeMf.project.current().text).current().summary().worldBounds, {
        min: [30, 10, 5], max: [50, 30, 5],
    });

    const x3d = textured.current().exportStaticReport('x3d');
    assert.equal(x3d.format, 'x3d');
    const x3dText = Buffer.from(x3d.data).toString('utf8');
    assert.ok(x3dText.startsWith('<?xml version="1.0" encoding="UTF-8"?>'));
    assert.ok(x3dText.includes('<IndexedFaceSet '));
    assert.ok(Object.keys(x3d.resources).some((path) => path.startsWith('textures/') && path.endsWith('.png')), 'X3D returns sidecar textures');
    const fromX3d = await importAsset({ format: 'x3d', source: x3d.data, resources: x3d.resources, strict: true });
    assert.equal(fromX3d.report.textures, 1);
    assert.equal(fromX3d.report.uvCorners, 6);
    assert.equal(fromX3d.report.faces, 2);
    assert.equal(fromX3d.report.warnings.length, 0);
    assert.deepEqual(Project.open(fromX3d.project.current().text).current().summary().worldBounds, {
        min: [30, 10, 5], max: [50, 30, 5],
    });

    const usda = textured.current().exportStaticReport('usda');
    assert.ok(Buffer.from(usda.data).toString('utf8').startsWith('#usda 1.0'));
    assert.ok(Object.keys(usda.resources).some((path) => path.endsWith('.png')), 'USDA returns sidecar textures');
    const fromUsda = await importAsset({ format: 'usda', source: usda.data, resources: usda.resources });
    assert.equal(fromUsda.report.textures, 1);
    assert.equal(fromUsda.report.uvCorners, 6);
    assert.deepEqual(Project.open(fromUsda.project.current().text).current().summary().worldBounds, {
        min: [30, 10, 5], max: [50, 30, 5],
    });

    const usdz = textured.current().exportStatic('usdz');
    assert.equal(Buffer.from(usdz.subarray(0, 4)).toString('hex'), '504b0304');
    const fromUsdz = await importAsset({ format: 'usdz', source: usdz, strict: true });
    assert.equal(fromUsdz.report.textures, 1);
    assert.equal(fromUsdz.report.faces, 2);
    assert.deepEqual(Project.open(fromUsdz.project.current().text).current().summary().worldBounds, {
        min: [30, 10, 5], max: [50, 30, 5],
    });

    assert.throws(() => current.exportStatic('fbx'), /invalid_input/);
});

test('USDA sub-layer order, cycles and relative resources compose deterministically', async () => {
    const layer = (subLayers, x) => [
        '#usda 1.0',
        '(',
        '    metersPerUnit = 0.001',
        '    upAxis = "Y"',
        subLayers.length > 0 ? `    subLayers = [${subLayers.map((uri) => `@${uri}@`).join(', ')}]` : '',
        ')',
        ...(x === null ? [] : [
            'def Mesh "Thing" {',
            '    int[] faceVertexCounts = [3]',
            '    int[] faceVertexIndices = [0, 1, 2]',
            `    point3f[] points = [(0, 0, 0), (${x}, 0, 0), (0, 10, 0)]`,
            '}',
        ]),
    ].filter(Boolean).join('\n');
    const encode = (text) => new TextEncoder().encode(text);
    const maxX = async (resources) => {
        const { project } = await importAsset({ format: 'usda', source: resources.main, resources: Object.fromEntries(Object.entries(resources).filter(([key]) => key !== 'main').map(([key, text]) => [key, encode(text)])) });
        return Project.open(project.current().text).current().summary().worldBounds.max[0];
    };

    const strong = layer([], 30);
    const weak = layer([], 70);
    assert.equal(await maxX({ main: encode(layer(['strong.usda', 'weak.usda'], null)), 'strong.usda': strong, 'weak.usda': weak }), 30, 'first sub-layer is stronger');
    assert.equal(await maxX({ main: encode(layer(['weak.usda', 'strong.usda'], null)), 'strong.usda': strong, 'weak.usda': weak }), 70, 'swapping sub-layers swaps strength');
    assert.equal(await maxX({ main: encode(layer(['strong.usda'], 110)), 'strong.usda': strong }), 110, 'root layer overrides a sub-layer');

    await assert.rejects(
        () => importAsset({
            format: 'usda',
            source: encode(layer(['a.usda'], null)),
            resources: { 'a.usda': encode(layer(['b.usda'], null)), 'b.usda': encode(layer(['a.usda'], 40)) },
            strict: true,
        }),
        /cyclic subLayer/,
    );

    const shared = await maxX({
        main: encode(layer(['a.usda', 'b.usda'], null)),
        'a.usda': layer(['shared.usda'], null),
        'b.usda': layer(['shared.usda'], null),
        'shared.usda': layer([], 40),
    });
    assert.equal(shared, 40, 'a shared dependency composes once without a false cycle');

    const relative = await maxX({
        main: encode(layer(['parts/body.usda'], null)),
        'parts/body.usda': layer(['material.usda'], null),
        'parts/material.usda': layer([], 20),
        'material.usda': layer([], 70),
    });
    assert.equal(relative, 20, 'a relative sub-layer resolves beside its declaring layer, not by basename');
});

test('GLB keeps morph target names, initial weights and direct morph editing', async () => {
    const names = ['BC_ID_cranium_width_pos', 'BC_ID_jaw_width_pos'];
    const build = (targetNames) => {
        const positions = new Float32Array([0, 0, 0, 0.01, 0, 0, 0, 0.01, 0]);
        const deltaA = new Float32Array([0, 0, 0, 0, 0.002, 0, 0, 0, 0]);
        const deltaB = new Float32Array([0, 0, 0, 0, 0, 0, 0, 0, 0.003]);
        const indices = new Uint16Array([0, 1, 2]);
        const chunks = [];
        let offset = 0;
        const push = (typed) => {
            const bytes = Buffer.from(typed.buffer, typed.byteOffset, typed.byteLength);
            const padded = Buffer.alloc((bytes.length + 3) & ~3);
            bytes.copy(padded);
            chunks.push({ offset, length: bytes.length, padded });
            offset += padded.length;
            return chunks.at(-1);
        };
        const p = push(positions);
        const a = push(deltaA);
        const b = push(deltaB);
        const i = push(indices);
        const binary = Buffer.concat(chunks.map((chunk) => chunk.padded));
        const json = {
            asset: { version: '2.0' },
            scene: 0,
            scenes: [{ nodes: [0] }],
            nodes: [{ mesh: 0 }],
            meshes: [{
                name: 'face',
                weights: [0.25, 0.5],
                extras: { targetNames },
                primitives: [{ attributes: { POSITION: 0 }, indices: 1, targets: [{ POSITION: 2 }, { POSITION: 3 }] }],
            }],
            accessors: [
                { bufferView: 0, componentType: 5126, count: 3, type: 'VEC3', min: [0, 0, 0], max: [0.01, 0.01, 0] },
                { bufferView: 3, componentType: 5123, count: 3, type: 'SCALAR' },
                { bufferView: 1, componentType: 5126, count: 3, type: 'VEC3' },
                { bufferView: 2, componentType: 5126, count: 3, type: 'VEC3' },
            ],
            bufferViews: [p, a, b, i].map((view) => ({ buffer: 0, byteOffset: view.offset, byteLength: view.length })),
            buffers: [{ byteLength: binary.length }],
        };
        const jsonBytes = Buffer.from(JSON.stringify(json));
        const jsonPadded = Buffer.alloc((jsonBytes.length + 3) & ~3, 0x20);
        jsonBytes.copy(jsonPadded);
        const header = Buffer.alloc(12);
        header.write('glTF', 0, 'ascii');
        header.writeUInt32LE(2, 4);
        header.writeUInt32LE(12 + 8 + jsonPadded.length + 8 + binary.length, 8);
        const jsonHeader = Buffer.alloc(8);
        jsonHeader.writeUInt32LE(jsonPadded.length, 0);
        jsonHeader.writeUInt32LE(0x4e4f534a, 4);
        const binHeader = Buffer.alloc(8);
        binHeader.writeUInt32LE(binary.length, 0);
        binHeader.writeUInt32LE(0x004e4942, 4);
        return new Uint8Array(Buffer.concat([header, jsonHeader, jsonPadded, binHeader, binary]));
    };

    const first = await importAsset({ format: 'glb', source: build(names) });
    const raw = JSON.parse(first.project.current().text);
    assert.deepEqual(raw.definitions[0].morphs.map((morph) => morph.name), names, 'extras.targetNames survives import');
    assert.deepEqual(raw.definitions[0].morphs.map((morph) => morph.weight), [0.25, 0.5], 'mesh morph weights survive import');

    const shaped = Project.open(first.project.current().text);
    const before = shaped.current().diagnose({ definition: 0 }).meshes[0].bounds.max[2];
    shaped.edit([{ kind: 'morph-weight', definition: 0, name: names[1], weight: 1 }]);
    const after = shaped.current().diagnose({ definition: 0 }).meshes[0].bounds.max[2];
    assert.notEqual(after, before, 'a named target drives geometry without an animation clip');
    assert.ok(Math.abs(before - 1.5) < 1e-5, 'the imported initial weight scales the target delta');
    assert.ok(Math.abs(after - 3) < 1e-4, 'the second named target moves its authored vertices at full weight');
    assert.equal(raw.definitions[0].morphs.find((morph) => morph.name === names[1]).weight, 0.5);

    const reordered = await importAsset({ format: 'glb', source: build([...names].reverse()) });
    const reorderedRaw = JSON.parse(reordered.project.current().text);
    assert.deepEqual(reorderedRaw.definitions[0].morphs.map((morph) => morph.name), [...names].reverse(), 'renaming target order moves the name with its slot');
});
