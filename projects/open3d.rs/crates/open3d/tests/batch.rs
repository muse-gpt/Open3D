//! Cross-domain batch regressions over the facade command surface.

use open3d::clip::{ClipDeclaration, LoopMode, MorphTrack, ObjectKey, ObjectTrack, TimeWindow, TranslationKey, TranslationTrack, WeightKey};
use open3d::command::{
    AnimationCommand, AnimationResult, Command, CommandResult, Influence, JointRecord, JointRole, ModelingCommand, ModelingResult,
    TextureUsage, VertexId, WeightedVertex,
};
use open3d::doc::{apply_commands, export_glb_typed, new_document, summary_typed, vertices_typed, ApplyResult, GlbOptions, Trs};
use serde_json::{json, Value};

fn run(document: &str, commands: &[Command]) -> ApplyResult {
    apply_commands(document, commands, None).expect("the batch applies")
}

fn boxed() -> String {
    let empty = new_document().expect("new");
    run(&empty, &[Command::Modeling(ModelingCommand::AddBoxy { name: "crate".into(), size: [100.0, 100.0, 100.0] })]).document
}

fn joint_record(name: &str, parent: Option<&str>, head: [f32; 3], tail: [f32; 3]) -> JointRecord {
    JointRecord { name: name.into(), parent: parent.map(str::to_owned), head, tail, up: [0.0, 0.0, 1.0], role: JointRole::Deform, hinge: None }
}

fn uniform_weights(document: &str, definition: u32, joint: u32) -> Vec<WeightedVertex> {
    vertices_typed(document, definition)
        .expect("vertices")
        .vertices
        .into_iter()
        .map(|vertex| WeightedVertex {
            vertex: VertexId(vertex.id),
            influences: vec![Influence { joint, weight: 1.0 }],
        })
        .collect()
}

fn glb_header(glb: &[u8]) -> Value {
    assert_eq!(&glb[0..4], b"glTF");
    let json_len = u32::from_le_bytes(glb[12..16].try_into().expect("length")) as usize;
    serde_json::from_slice(&glb[20..20 + json_len]).expect("json chunk")
}

#[test]
fn a_skeleton_arrives_through_the_protocol_and_bounds_the_weights() {
    let document = boxed();
    let placed = run(
        &document,
        &[Command::Modeling(ModelingCommand::Place { name: "crate".into(), definition: 0, transform: Trs::default() })],
    )
    .document;
    let bound = run(
        &placed,
        &[Command::Animation(AnimationCommand::SkeletonSet { joints: vec![joint_record("root", None, [0.0, 0.0, 0.0], [0.0, 50.0, 0.0])] })],
    );
    let CommandResult::Animation(AnimationResult::SkeletonSet(result)) = &bound.results[0]
    else {
        panic!("skeleton-set result");
    };
    assert_eq!(result.joints, 1);
    assert_eq!(result.records[0].name, "root", "the records come back");
    assert_eq!(summary_typed(&bound.document).expect("summary").counts.joints, 1);
    // A binding that names a joint outside the skeleton is refused.
    let vertices = vertices_typed(&bound.document, 0).expect("vertices");
    let bad: Vec<WeightedVertex> = vertices
        .vertices
        .iter()
        .map(|vertex| WeightedVertex { vertex: VertexId(vertex.id), influences: vec![Influence { joint: 3, weight: 1.0 }] })
        .collect();
    let error = apply_commands(
        &bound.document,
        &[Command::Modeling(ModelingCommand::SetWeights { definition: 0, weights: bad })],
        None,
    )
    .expect_err("joint three does not exist");
    assert!(error.message.contains("joint 3 of 1"), "{}", error.message);
    // The skeleton cannot be dropped while a binding still names it.
    let weights = uniform_weights(&bound.document, 0, 0);
    let rigged = run(&bound.document, &[Command::Modeling(ModelingCommand::SetWeights { definition: 0, weights })]).document;
    let error = apply_commands(&rigged, &[Command::Animation(AnimationCommand::SkeletonClear)], None).expect_err("the weights still need names");
    assert!(error.message.contains("still carries weights"), "{}", error.message);
    let cleared = run(
        &rigged,
        &[
            Command::Modeling(ModelingCommand::ClearWeights { definition: 0 }),
            Command::Animation(AnimationCommand::SkeletonClear),
        ],
    )
    .document;
    assert_eq!(summary_typed(&cleared).expect("summary").counts.joints, 0);
}

#[test]
fn a_texture_arrives_through_the_protocol_and_reaches_the_glb() {
    let document = boxed();
    let placed = run(
        &document,
        &[
            Command::Modeling(ModelingCommand::Place { name: "crate".into(), definition: 0, transform: Trs::default() }),
            Command::Modeling(ModelingCommand::Unwrap { definition: 0, padding: None, resolution: Some(64) }),
        ],
    )
    .document;
    let png = media_mesh::base64::encode(&[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', 5, 6]);
    let textured = run(
        &placed,
        &[Command::Modeling(ModelingCommand::TextureAdd { name: "checker".into(), media_type: None, data: png })],
    );
    let CommandResult::Modeling(ModelingResult::TextureAdd(result)) = &textured.results[0]
    else {
        panic!("texture-add result");
    };
    assert_eq!(result.texture, 0);
    assert_eq!(result.bytes, 10, "the decoded length is reported");
    let assigned = run(
        &textured.document,
        &[Command::Modeling(ModelingCommand::TextureAssign { slot: 0, texture: Some(0), usage: TextureUsage::Base })],
    )
    .document;
    assert_eq!(summary_typed(&assigned).expect("summary").counts.textures, 1);
    // A payload that is not base64 is refused before it can become a texture.
    let error = apply_commands(
        &placed,
        &[Command::Modeling(ModelingCommand::TextureAdd { name: "bad".into(), media_type: None, data: "not base64!".into() })],
        None,
    )
    .expect_err("not base64");
    assert!(error.message.contains("base64"), "{}", error.message);
    // The bytes reach the file as one glTF image.
    let exported = export_glb_typed(&assigned, &GlbOptions::default()).expect("a glb");
    let header = glb_header(&exported.glb);
    assert_eq!(header["images"].as_array().map(Vec::len), Some(1));
    assert_eq!(header["images"][0]["mimeType"], "image/png");
    assert_eq!(header["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["index"], json!(0));
}

#[test]
fn a_map_is_assigned_by_usage_and_written_where_gltf_keeps_it() {
    let document = boxed();
    let placed = run(
        &document,
        &[
            Command::Modeling(ModelingCommand::Place { name: "crate".into(), definition: 0, transform: Trs::default() }),
            Command::Modeling(ModelingCommand::Unwrap { definition: 0, padding: None, resolution: Some(64) }),
        ],
    )
    .document;
    let png = |tag: u8| media_mesh::base64::encode(&[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', tag]);
    let textured = run(
        &placed,
        &[
            Command::Modeling(ModelingCommand::TextureAdd { name: "clay".into(), media_type: None, data: png(1) }),
            Command::Modeling(ModelingCommand::TextureAdd { name: "grain".into(), media_type: None, data: png(2) }),
        ],
    )
    .document;
    let mapped = run(
        &textured,
        &[
            Command::Modeling(ModelingCommand::TextureAssign { slot: 0, texture: Some(0), usage: TextureUsage::Base }),
            Command::Modeling(ModelingCommand::TextureAssign { slot: 0, texture: Some(1), usage: TextureUsage::Normal }),
        ],
    );
    let CommandResult::Modeling(ModelingResult::TextureAssign(first)) = &mapped.results[0]
    else {
        panic!("texture-assign result");
    };
    assert_eq!(first.usage, TextureUsage::Base, "an omitted usage means base colour");
    let CommandResult::Modeling(ModelingResult::TextureAssign(second)) = &mapped.results[1]
    else {
        panic!("texture-assign result");
    };
    assert_eq!(second.usage, TextureUsage::Normal);
    let summary = summary_typed(&mapped.document).expect("summary");
    assert_eq!(summary.materials[0].texture, Some(0));
    assert_eq!(summary.materials[0].normal_texture, Some(1));
    // The normal map goes to the material root, the base map stays in `pbrMetallicRoughness`.
    let exported = export_glb_typed(&mapped.document, &GlbOptions::default()).expect("a glb");
    let header = glb_header(&exported.glb);
    assert_eq!(header["materials"][0]["normalTexture"]["index"], json!(1));
    assert_eq!(header["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["index"], json!(0));
    let error = apply_commands(
        &mapped.document,
        &[Command::Modeling(ModelingCommand::TextureAssign { slot: 0, texture: Some(9), usage: TextureUsage::MetallicRoughness })],
        None,
    )
    .expect_err("no such texture");
    assert!(error.message.contains("texture 9 does not exist"), "{}", error.message);
}

#[test]
fn a_clip_moves_a_joint_and_a_shape_key_through_the_export() {
    let document = boxed();
    let placed = run(
        &document,
        &[Command::Modeling(ModelingCommand::Place { name: "crate".into(), definition: 0, transform: Trs::default() })],
    )
    .document;
    let weights = uniform_weights(&placed, 0, 0);
    let shaped = run(
        &placed,
        &[
            Command::Animation(AnimationCommand::SkeletonSet { joints: vec![joint_record("root", None, [0.0, -50.0, 0.0], [0.0, 50.0, 0.0])] }),
            Command::Modeling(ModelingCommand::SetWeights { definition: 0, weights }),
            Command::Modeling(ModelingCommand::MorphAdd {
                definition: 0,
                morph: media_mesh::Morph {
                    normal_offsets: Vec::new(),
                    name: "puff".into(),
                    weight: 0.25,
                    offsets: vec![
                        media_mesh::VertexOffset { vertex: VertexId(0), offset: [0.0, 100.0, 0.0] },
                        media_mesh::VertexOffset { vertex: VertexId(1), offset: [0.0, 100.0, 0.0] },
                    ],
                },
            }),
        ],
    )
    .document;
    let clip = ClipDeclaration {
        fbx_motion: None,
        vmd_motion: None,
        timed_motion: None,
        binary_expression: false,
        expression_overrides: None,
        material_poses: Vec::new(),
        name: "nod".into(),
        length: 4,
        loop_mode: LoopMode::Once,
        window: None,
        tracks: Vec::new(),
        translations: vec![TranslationTrack {
            joint: "root".into(),
            keys: vec![
                TranslationKey { at: 0, offset: [0.0, 0.0, 0.0], ease: Default::default(), curve: None },
                TranslationKey { at: 4, offset: [0.0, 250.0, 0.0], ease: Default::default(), curve: None },
            ],
        }],
        objects: Vec::new(),
        morphs: vec![MorphTrack {
            definition: 0,
            morph: "puff".into(),
            keys: vec![
                WeightKey { at: 0, weight: 0.0, ease: Default::default(), curve: None },
                WeightKey { at: 4, weight: 1.0, ease: Default::default(), curve: None },
            ],
        }],
    };
    let options = GlbOptions { generator: None, fps: 24.0, animations: vec![clip.clone()], clips: Vec::new() };
    let exported = export_glb_typed(&shaped, &options).expect("a glb");
    let bytes = exported.glb;
    let header = glb_header(&bytes);
    let animation = &header["animations"][0];
    let paths: Vec<&str> = animation["channels"]
        .as_array()
        .expect("channels")
        .iter()
        .map(|channel| channel["target"]["path"].as_str().expect("a path"))
        .collect();
    assert_eq!(paths, vec!["translation", "weights"], "one channel per keyed property");
    // Read the sampler outputs straight out of the binary chunk.
    let json_len = u32::from_le_bytes(bytes[12..16].try_into().expect("length")) as usize;
    let bin_start = 20 + json_len + 8;
    let floats = |sampler: &Value, components: usize| -> Vec<f32> {
        let accessor = &header["accessors"][sampler["output"].as_u64().expect("an output") as usize];
        let view = &header["bufferViews"][accessor["bufferView"].as_u64().expect("a view") as usize];
        let start = bin_start + view["byteOffset"].as_u64().expect("an offset") as usize;
        let count = accessor["count"].as_u64().expect("a count") as usize;
        (0..count * components)
            .map(|index| f32::from_le_bytes(bytes[start + index * 4..start + index * 4 + 4].try_into().expect("four bytes")))
            .collect()
    };
    let translation = floats(&animation["samplers"][0], 3);
    let rest = -0.05f32;
    assert!((translation[1] - rest).abs() < 1e-6, "frame zero keeps the rest translation: {translation:?}");
    assert!((translation[2 * 3 + 1] - (rest + 0.125)).abs() < 1e-6, "half the lift at frame two: {translation:?}");
    assert!((translation[4 * 3 + 1] - (rest + 0.25)).abs() < 1e-6, "250 mm up is a quarter of a metre: {translation:?}");
    let weights = floats(&animation["samplers"][1], 1);
    assert!((weights[0]).abs() < 1e-6 && (weights[4] - 1.0).abs() < 1e-6, "the key closes and opens: {weights:?}");
    // A typo is refused rather than written as a channel that names nothing.
    let mut typo = clip;
    typo.morphs[0].morph = "shut".into();
    let error = export_glb_typed(&shaped, &GlbOptions { animations: vec![typo], ..GlbOptions::default() })
        .expect_err("no such morph");
    assert!(error.message.contains("unknown morph"), "{}", error.message);
}

#[test]
fn a_clip_is_stored_in_the_document_and_exported_by_name() {
    let document = boxed();
    let placed = run(
        &document,
        &[Command::Modeling(ModelingCommand::Place { name: "crate".into(), definition: 0, transform: Trs::default() })],
    )
    .document;
    let weights = uniform_weights(&placed, 0, 0);
    let clip = ClipDeclaration {
        fbx_motion: None,
        vmd_motion: None,
        timed_motion: None,
        binary_expression: false,
        expression_overrides: None,
        material_poses: Vec::new(),
        name: "nod".into(),
        length: 4,
        loop_mode: LoopMode::Once,
        window: Some(TimeWindow::once(12, 4)),
        tracks: Vec::new(),
        translations: vec![TranslationTrack {
            joint: "root".into(),
            keys: vec![
                TranslationKey { at: 0, offset: [0.0, 0.0, 0.0], ease: Default::default(), curve: None },
                TranslationKey { at: 4, offset: [0.0, 100.0, 0.0], ease: Default::default(), curve: None },
            ],
        }],
        objects: vec![ObjectTrack {
            object: "prop".into(),
            keys: vec![
                ObjectKey { at: 0, offset: [0.0, 0.0, 0.0], ease: Default::default(), curve: None },
                ObjectKey { at: 4, offset: [0.0, 25.0, 0.0], ease: Default::default(), curve: None },
            ],
        }],
        morphs: vec![MorphTrack {
            definition: 0,
            morph: "puff".into(),
            keys: vec![
                WeightKey { at: 0, weight: 0.0, ease: Default::default(), curve: None },
                WeightKey { at: 4, weight: 1.0, ease: Default::default(), curve: None },
            ],
        }],
    };
    let stored = run(
        &placed,
        &[
            Command::Animation(AnimationCommand::SkeletonSet { joints: vec![joint_record("root", None, [0.0, 0.0, 0.0], [0.0, 50.0, 0.0])] }),
            Command::Modeling(ModelingCommand::SetWeights { definition: 0, weights }),
            Command::Modeling(ModelingCommand::MorphAdd {
                definition: 0,
                morph: media_mesh::Morph {
                    normal_offsets: Vec::new(),
                    name: "puff".into(),
                    weight: 0.0,
                    offsets: vec![media_mesh::VertexOffset { vertex: VertexId(0), offset: [0.0, 10.0, 0.0] }],
                },
            }),
            Command::Modeling(ModelingCommand::AddBoxy { name: "prop".into(), size: [20.0, 20.0, 20.0] }),
            Command::Modeling(ModelingCommand::Place {
                name: "prop".into(),
                definition: 1,
                transform: Trs { translation: [300.0, 0.0, 0.0], ..Trs::default() },
            }),
            Command::Animation(AnimationCommand::ClipAdd { clip: clip.clone() }),
        ],
    );
    let CommandResult::Animation(AnimationResult::ClipAdd(added)) = &stored.results[5]
    else {
        panic!("clip-add result");
    };
    assert_eq!(added.name, "nod");
    assert_eq!(added.clips, 1);
    let summary = summary_typed(&stored.document).expect("summary");
    assert_eq!(summary.counts.clips, 1);
    assert_eq!(summary.clips, vec!["nod"], "the summary names the clips");
    // The file can name the stored clip instead of restating its keys.
    let exported = export_glb_typed(&stored.document, &GlbOptions { clips: vec!["nod".into()], ..GlbOptions::default() }).expect("a glb");
    let header = glb_header(&exported.glb);
    let paths: Vec<&str> = header["animations"][0]["channels"]
        .as_array()
        .expect("channels")
        .iter()
        .map(|channel| channel["target"]["path"].as_str().expect("a path"))
        .collect();
    assert_eq!(paths, vec!["translation", "translation", "weights"], "a stored clip exports every channel");
    // An unknown name and a duplicate clip are refused, and removal clears it.
    let error = export_glb_typed(&stored.document, &GlbOptions { clips: vec!["swing".into()], ..GlbOptions::default() })
        .expect_err("no such clip");
    assert!(error.message.contains("no clip `swing`"), "{}", error.message);
    let error = apply_commands(&stored.document, &[Command::Animation(AnimationCommand::ClipAdd { clip: clip.clone() })], None)
        .expect_err("the clip name is taken");
    assert!(error.message.contains("declared twice"), "{}", error.message);
    let removed = run(&stored.document, &[Command::Animation(AnimationCommand::ClipRemove { name: "nod".into() })]).document;
    let summary = summary_typed(&removed).expect("summary");
    assert_eq!(summary.counts.clips, 0);
    assert!(summary.clips.is_empty());
}
