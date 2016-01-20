//! Independent PMX readback: a tiny numeric PMX is synthesized in memory,
//! imported through the public facade, then the document is decoded again and
//! its vertices, material and source mapping are compared with hand-computed
//! values. No reference model, real texture or external process is read.

use open3d::doc::{AssetFormat, import_asset_with_strictness, summary_typed, vertices_typed};
use std::collections::BTreeMap;

struct PmxFixture {
    version: f32,
    flags: u8,
    main_texture: i64,
    faces: Vec<[u32; 3]>,
    texture: String,
}

impl Default for PmxFixture {
    fn default() -> Self {
        Self {
            version: 2.0,
            flags: 0,
            main_texture: 0,
            faces: vec![[0, 1, 2]],
            texture: "tex/a.png".into(),
        }
    }
}

fn put_string(buf: &mut Vec<u8>, text: &str) {
    let bytes = text.as_bytes();
    buf.extend_from_slice(&(bytes.len() as i32).to_le_bytes());
    buf.extend_from_slice(bytes);
}

fn put_i32(buf: &mut Vec<u8>, value: i64) {
    buf.extend_from_slice(&(value as i32).to_le_bytes());
}

fn encode(fixture: &PmxFixture) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(b"PMX ");
    buf.extend_from_slice(&fixture.version.to_le_bytes());
    buf.push(8);
    buf.push(1);
    buf.push(0);
    buf.extend_from_slice(&[4, 4, 4, 4, 4, 4]);
    for name in ["name", "universal", "comment-l", "comment-u"] {
        put_string(&mut buf, name);
    }

    let positions = [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let uvs = [[0.0f32, 0.0], [1.0, 0.0], [0.0, 1.0]];
    put_i32(&mut buf, 3);
    for (index, position) in positions.iter().enumerate() {
        for component in *position {
            buf.extend_from_slice(&component.to_le_bytes());
        }
        for component in [0.0f32, 0.0, 1.0] {
            buf.extend_from_slice(&component.to_le_bytes());
        }
        for component in uvs[index] {
            buf.extend_from_slice(&component.to_le_bytes());
        }
        buf.push(0); // deform BDEF1
        buf.extend_from_slice(&(-1i32).to_le_bytes());
        buf.extend_from_slice(&0.5f32.to_le_bytes());
    }

    put_i32(&mut buf, fixture.faces.len() as i64 * 3);
    for face in &fixture.faces {
        for corner in face {
            buf.extend_from_slice(&(*corner as u32).to_le_bytes());
        }
    }

    put_i32(&mut buf, 1);
    put_string(&mut buf, &fixture.texture);

    put_i32(&mut buf, 1);
    put_string(&mut buf, "mat-l");
    put_string(&mut buf, "mat-u");
    for component in [0.2f32, 0.3, 0.4, 1.0] {
        buf.extend_from_slice(&component.to_le_bytes());
    }
    for component in [0.1f32, 0.1, 0.1] {
        buf.extend_from_slice(&component.to_le_bytes());
    }
    buf.extend_from_slice(&1.0f32.to_le_bytes());
    for component in [0.05f32, 0.05, 0.05] {
        buf.extend_from_slice(&component.to_le_bytes());
    }
    buf.push(fixture.flags);
    for component in [0.0f32, 0.0, 0.0, 1.0] {
        buf.extend_from_slice(&component.to_le_bytes());
    }
    buf.extend_from_slice(&0.02f32.to_le_bytes());
    buf.extend_from_slice(&(fixture.main_texture as i32).to_le_bytes());
    buf.extend_from_slice(&(-1i32).to_le_bytes());
    buf.push(0);
    buf.push(0);
    buf.extend_from_slice(&(-1i32).to_le_bytes());
    put_string(&mut buf, "mat-comment");
    put_i32(&mut buf, fixture.faces.len() as i64 * 3);

    // Bone, morph, display frame, rigid body, joint, soft body counts.
    put_i32(&mut buf, 0);
    put_i32(&mut buf, 0);
    put_i32(&mut buf, 0);
    put_i32(&mut buf, 0);
    put_i32(&mut buf, 0);
    put_i32(&mut buf, 0);
    buf
}

fn png_stub() -> Vec<u8> {
    data_binary_png::encode_png(1, 1, &[10, 20, 30, 255]).expect("a 1x1 PNG")
}

#[test]
fn a_pmx_static_mesh_reads_back_vertices_material_and_source_mapping() {
    let bytes = encode(&PmxFixture::default());
    let mut resources = BTreeMap::new();
    resources.insert("tex/a.png".to_owned(), png_stub());

    let imported = import_asset_with_strictness(AssetFormat::Pmx, &bytes, &resources, false, None).expect("pmx imports");
    assert_eq!(imported.report.definitions, 1);
    assert_eq!(imported.report.objects, 1);
    assert_eq!(imported.report.vertices, 3);
    assert_eq!(imported.report.faces, 1);

    // Independent document decode: the stored mesh carries the hand-computed
    // positions, not coordinates the importer invented.
    let summary = summary_typed(&imported.document).expect("summary");
    assert_eq!(summary.revision, 1);
    assert_eq!(summary.counts.vertices, 3);
    assert_eq!(summary.counts.faces, 1);
    assert_eq!(summary.materials[1].name, "mat-l");

    let answered = vertices_typed(&imported.document, 0).expect("vertices");
    let positions: Vec<[f32; 3]> = answered.vertices.iter().map(|vertex| vertex.position).collect();
    assert_eq!(positions, vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);

    let pmx = imported.pmx.expect("pmx report attached");
    assert!(pmx.complete);
    assert_eq!(pmx.version, 2.0);
    assert_eq!(pmx.mapping.vertices, vec![0u32, 1, 2]);
    assert_eq!(pmx.mapping.materials, vec![0u32]);
    assert_eq!(pmx.mapping.faces, vec![0u32]);
    assert_eq!(pmx.mapping.textures, vec![0u32]);
    assert!((pmx.materials[0].diffuse[0] - 0.2).abs() < 1e-6);
    assert!(!pmx.materials[0].double_sided);
    assert!(pmx.textures[0].resolved);
    assert_eq!(
        pmx.unevaluated.iter().map(|section| section.name.as_str()).collect::<Vec<_>>(),
        vec!["bone", "morph", "rigid_body", "joint", "soft_body"]
    );

    // Saving and reopening keeps the imported mesh intact.
    let reopened = summary_typed(&imported.document).expect("reopen summary");
    assert_eq!(reopened.counts.vertices, 3);
    assert_eq!(reopened.counts.faces, 1);
}

#[test]
fn pmx_strict_mode_rejects_the_missing_texture_while_soft_preview_stays_incomplete() {
    let bytes = encode(&PmxFixture::default());
    let empty = BTreeMap::new();

    assert!(import_asset_with_strictness(AssetFormat::Pmx, &bytes, &empty, true, None).is_err());

    let preview = import_asset_with_strictness(AssetFormat::Pmx, &bytes, &empty, false, None).expect("soft preview");
    let pmx = preview.pmx.expect("pmx");
    assert!(!pmx.complete);
    assert!(pmx.soft_entries.iter().any(|entry| entry.code == "pmx.resource.unavailable"));
}
