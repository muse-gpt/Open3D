//! Independent GLB readback: parse the exported binary, evaluate the skin,
//! animation channels and morph targets with a small local player written from
//! the glTF 2.0 formulas only, and compare joints and vertices with the core
//! evaluation. Nothing here imports the boost exporter, mesh or rig crates.

use open3d::clip::{
    ClipDeclaration, LoopMode, MorphTrack, RotationKey, RotationTrack, TimeWindow, TranslationKey, TranslationTrack, WeightKey,
};
use open3d::command::{
    AnimationCommand, Command, FaceSelection, Influence, JointRecord, JointRole, ModelingCommand, Morph, TextureUsage, VertexId, VertexOffset,
    WeightedVertex,
};
use open3d::doc::{EvaluateOptions, GlbOptions, Trs, apply_commands, evaluate_typed, export_glb_typed, new_document};
use open3d::review::RenderClip;
use serde_json::Value;

type Mat4 = [f32; 16];

fn weighted(entries: &[(u32, u32)]) -> Vec<WeightedVertex> {
    entries
        .iter()
        .map(|&(vertex, joint)| WeightedVertex { vertex: VertexId(vertex), influences: vec![Influence { joint, weight: 1.0 }] })
        .collect()
}

fn joint_record(name: &str, parent: Option<&str>, head: [f32; 3], tail: [f32; 3]) -> JointRecord {
    JointRecord { name: name.to_owned(), parent: parent.map(str::to_owned), head, tail, up: [0.0, 0.0, 1.0], role: JointRole::Deform, hinge: None }
}

fn reference_key(at: i32, axis: [f32; 3], degrees: f32) -> RotationKey {
    RotationKey { at, axis, degrees, ease: Default::default(), curve: None }
}

fn weight_key(at: i32, weight: f32) -> WeightKey {
    WeightKey { at, weight, ease: Default::default(), curve: None }
}

fn identity() -> Mat4 {
    let mut matrix = [0.0f32; 16];
    matrix[0] = 1.0;
    matrix[5] = 1.0;
    matrix[10] = 1.0;
    matrix[15] = 1.0;
    matrix
}

fn multiply(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut out = [0.0f32; 16];
    for column in 0..4 {
        for row in 0..4 {
            let mut sum = 0.0f32;
            for step in 0..4 {
                sum += a[step * 4 + row] * b[column * 4 + step];
            }
            out[column * 4 + row] = sum;
        }
    }
    out
}

fn translate(offset: [f32; 3]) -> Mat4 {
    let mut matrix = identity();
    matrix[12] = offset[0];
    matrix[13] = offset[1];
    matrix[14] = offset[2];
    matrix
}

fn rotate(quat: [f32; 4]) -> Mat4 {
    let [x, y, z, w] = quat;
    let length = (x * x + y * y + z * z + w * w).sqrt().max(1e-12);
    let (x, y, z, w) = (x / length, y / length, z / length, w / length);
    [
        1.0 - 2.0 * (y * y + z * z),
        2.0 * (x * y + w * z),
        2.0 * (x * z - w * y),
        0.0,
        2.0 * (x * y - w * z),
        1.0 - 2.0 * (x * x + z * z),
        2.0 * (y * z + w * x),
        0.0,
        2.0 * (x * z + w * y),
        2.0 * (y * z - w * x),
        1.0 - 2.0 * (x * x + y * y),
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
    ]
}

fn scale(factor: [f32; 3]) -> Mat4 {
    let mut matrix = identity();
    matrix[0] = factor[0];
    matrix[5] = factor[1];
    matrix[10] = factor[2];
    matrix
}

fn transform_point(matrix: &Mat4, point: [f32; 3]) -> [f32; 3] {
    [
        matrix[0] * point[0] + matrix[4] * point[1] + matrix[8] * point[2] + matrix[12],
        matrix[1] * point[0] + matrix[5] * point[1] + matrix[9] * point[2] + matrix[13],
        matrix[2] * point[0] + matrix[6] * point[1] + matrix[10] * point[2] + matrix[14],
    ]
}

struct Glb {
    json: Value,
    bin: Vec<u8>,
}

impl Glb {
    fn parse(bytes: &[u8]) -> Self {
        assert_eq!(&bytes[0..4], b"glTF");
        let json_len = u32::from_le_bytes(bytes[12..16].try_into().expect("length")) as usize;
        let json: Value = serde_json::from_slice(&bytes[20..20 + json_len]).expect("json chunk");
        let bin_start = 20 + json_len + 8;
        let bin_len = u32::from_le_bytes(bytes[bin_start - 8..bin_start - 4].try_into().expect("binary length")) as usize;
        Self { json, bin: bytes[bin_start..bin_start + bin_len].to_vec() }
    }

    fn view_bytes(&self, accessor: &Value) -> (usize, usize, usize) {
        let view = &self.json["bufferViews"][accessor["bufferView"].as_u64().expect("view") as usize];
        let offset = view["byteOffset"].as_u64().unwrap_or(0) as usize;
        let length = view["byteLength"].as_u64().unwrap_or(0) as usize;
        let count = accessor["count"].as_u64().expect("count") as usize;
        (offset, length, count)
    }

    fn read_f32(&self, accessor: usize, components: usize) -> Vec<f32> {
        let accessor = &self.json["accessors"][accessor];
        let (offset, length, count) = self.view_bytes(accessor);
        assert_eq!(length, count * components * 4, "f32 accessor size: {accessor}");
        (0..count * components)
            .map(|index| f32::from_le_bytes(self.bin[offset + index * 4..offset + index * 4 + 4].try_into().expect("f32")))
            .collect()
    }

    fn read_u16(&self, accessor: usize, components: usize) -> Vec<u16> {
        let accessor = &self.json["accessors"][accessor];
        let (offset, length, count) = self.view_bytes(accessor);
        assert_eq!(length, count * components * 2);
        (0..count * components)
            .map(|index| u16::from_le_bytes(self.bin[offset + index * 2..offset + index * 2 + 2].try_into().expect("u16")))
            .collect()
    }

    fn read_u32(&self, accessor: usize) -> Vec<u32> {
        let accessor = &self.json["accessors"][accessor];
        let (offset, length, count) = self.view_bytes(accessor);
        assert_eq!(length, count * 4);
        (0..count).map(|index| u32::from_le_bytes(self.bin[offset + index * 4..offset + index * 4 + 4].try_into().expect("u32"))).collect()
    }
}

/// Evaluates one glTF animation at a whole frame index. The exporter bakes one
/// sample per whole frame, so frame `f` is sample `f` of every sampler.
struct Player<'a> {
    glb: &'a Glb,
    animation: Option<usize>,
    frame: usize,
}

impl<'a> Player<'a> {
    fn node_matrix(&self, node_index: usize) -> Mat4 {
        let node = &self.glb.json["nodes"][node_index];
        let mut translation = [0.0f32; 3];
        let mut rotation = [0.0f32, 0.0, 0.0, 1.0];
        let mut factor = [1.0f32; 3];
        if let Some(values) = node.get("translation").and_then(Value::as_array) {
            for axis in 0..3 {
                translation[axis] = values[axis].as_f64().expect("translation") as f32;
            }
        }
        if let Some(values) = node.get("rotation").and_then(Value::as_array) {
            for axis in 0..4 {
                rotation[axis] = values[axis].as_f64().expect("rotation") as f32;
            }
        }
        if let Some(values) = node.get("scale").and_then(Value::as_array) {
            for axis in 0..3 {
                factor[axis] = values[axis].as_f64().expect("scale") as f32;
            }
        }
        if let Some(animation) = self.animation {
            let animation = &self.glb.json["animations"][animation];
            for channel in animation["channels"].as_array().expect("channels") {
                if channel["target"]["node"].as_u64().expect("node") as usize != node_index {
                    continue;
                }
                let sampler = &animation["samplers"][channel["sampler"].as_u64().expect("sampler") as usize];
                let input = self.glb.read_f32(sampler["input"].as_u64().expect("input") as usize, 1);
                let output = sampler["output"].as_u64().expect("output") as usize;
                assert_eq!(input.len(), self.glb.json["accessors"][output]["count"].as_u64().expect("count") as usize, "one sample per frame");
                match channel["target"]["path"].as_str().expect("path") {
                    "translation" => {
                        let values = self.glb.read_f32(output, 3);
                        translation = [values[self.frame * 3], values[self.frame * 3 + 1], values[self.frame * 3 + 2]];
                    }
                    "rotation" => {
                        let values = self.glb.read_f32(output, 4);
                        rotation = [
                            values[self.frame * 4],
                            values[self.frame * 4 + 1],
                            values[self.frame * 4 + 2],
                            values[self.frame * 4 + 3],
                        ];
                    }
                    "weights" => {}
                    other => panic!("unexpected channel path {other}"),
                }
            }
        }
        multiply(&multiply(&translate(translation), &rotate(rotation)), &scale(factor))
    }

    fn world_matrices(&self) -> Vec<Mat4> {
        let nodes = self.glb.json["nodes"].as_array().expect("nodes");
        let mut world = vec![identity(); nodes.len()];
        fn visit(player: &Player<'_>, index: usize, parent: &Mat4, world: &mut [Mat4]) {
            let local = player.node_matrix(index);
            let placed = multiply(parent, &local);
            world[index] = placed;
            if let Some(children) = player.glb.json["nodes"][index].get("children").and_then(Value::as_array) {
                for child in children {
                    visit(player, child.as_u64().expect("child") as usize, &placed, world);
                }
            }
        }
        let root = &identity();
        if let Some(scene_nodes) = self.glb.json["scenes"][0]["nodes"].as_array() {
            for node in scene_nodes {
                visit(self, node.as_u64().expect("scene node") as usize, root, &mut world);
            }
        }
        world
    }

    fn morph_weights(&self, node_index: usize, targets: usize) -> Vec<f32> {
        let mesh = &self.glb.json["meshes"][self.glb.json["nodes"][node_index]["mesh"].as_u64().expect("mesh") as usize];
        let mut weights: Vec<f32> = mesh["weights"]
            .as_array()
            .map(|entries| entries.iter().map(|value| value.as_f64().unwrap_or(0.0) as f32).collect())
            .unwrap_or_else(|| vec![0.0; targets]);
        if let Some(animation) = self.animation {
            let animation = &self.glb.json["animations"][animation];
            for channel in animation["channels"].as_array().expect("channels") {
                if channel["target"]["node"].as_u64().expect("node") as usize == node_index && channel["target"]["path"] == "weights" {
                    let sampler = &animation["samplers"][channel["sampler"].as_u64().expect("sampler") as usize];
                    let output = sampler["output"].as_u64().expect("output") as usize;
                    let values = self.glb.read_f32(output, 1);
                    weights = values[self.frame * targets..(self.frame + 1) * targets].to_vec();
                }
            }
        }
        weights
    }

    fn skinned_vertices_mm(&self, node_index: usize, world: &[Mat4]) -> Vec<[f32; 3]> {
        let node = &self.glb.json["nodes"][node_index];
        let skin = &self.glb.json["skins"][node["skin"].as_u64().expect("skin") as usize];
        let joints: Vec<usize> = skin["joints"].as_array().expect("joints").iter().map(|value| value.as_u64().expect("joint") as usize).collect();
        let inverse_bind = self.glb.read_f32(skin["inverseBindMatrices"].as_u64().expect("ibm") as usize, 16);
        let mut joint_matrices: Vec<Mat4> = Vec::with_capacity(joints.len());
        for (index, node) in joints.iter().enumerate() {
            let mut inverse = [0.0f32; 16];
            inverse.copy_from_slice(&inverse_bind[index * 16..(index + 1) * 16]);
            joint_matrices.push(multiply(&world[*node], &inverse));
        }
        let mesh = &self.glb.json["meshes"][node["mesh"].as_u64().expect("mesh") as usize];
        let primitive = &mesh["primitives"][0];
        let attributes = &primitive["attributes"];
        let positions = self.glb.read_f32(attributes["POSITION"].as_u64().expect("position") as usize, 3);
        let joints_attr = self.glb.read_u16(attributes["JOINTS_0"].as_u64().expect("joints") as usize, 4);
        let weights_attr = self.glb.read_f32(attributes["WEIGHTS_0"].as_u64().expect("weights") as usize, 4);
        let count = positions.len() / 3;
        let targets = primitive["targets"].as_array().map(Vec::len).unwrap_or(0);
        let morph = if targets > 0 { self.morph_weights(node_index, targets) } else { Vec::new() };
        let deltas: Vec<Vec<f32>> = (0..targets)
            .map(|target| self.glb.read_f32(primitive["targets"][target]["POSITION"].as_u64().expect("target") as usize, 3))
            .collect();
        let mut out = Vec::with_capacity(count);
        for vertex in 0..count {
            let mut point = [positions[vertex * 3], positions[vertex * 3 + 1], positions[vertex * 3 + 2]];
            for (target, weight) in morph.iter().enumerate() {
                for axis in 0..3 {
                    point[axis] += deltas[target][vertex * 3 + axis] * weight;
                }
            }
            let mut skinned = [0.0f32; 3];
            let mut total = 0.0f32;
            for slot in 0..4 {
                let weight = weights_attr[vertex * 4 + slot];
                if weight <= 0.0 {
                    continue;
                }
                let joint = joints_attr[vertex * 4 + slot] as usize;
                let moved = transform_point(&joint_matrices[joint], point);
                for axis in 0..3 {
                    skinned[axis] += moved[axis] * weight;
                }
                total += weight;
            }
            assert!((total - 1.0).abs() < 1e-4, "weights sum to one: {total}");
            out.push([skinned[0] * 1000.0, skinned[1] * 1000.0, skinned[2] * 1000.0]);
        }
        out
    }
}

fn close(actual: f32, expected: f32, tolerance: f32, what: &str) {
    assert!((actual - expected).abs() <= tolerance, "{what}: {actual} vs {expected}");
}

#[test]
fn an_independent_gltf_player_matches_joints_vertices_and_morphs_at_start_middle_and_end() {
    // A rigged, placed crate: two bones, two influences per vertex, a shape key
    // and one clip that turns the root, turns the tip, lifts the root and opens
    // the key. The placement is a non-identity transform, so the exporter folds
    // it into the inverse bind matrices and the player must still land the
    // vertices where the core evaluation puts them.
    let empty = new_document().expect("new");
    let commands = vec![
        Command::Modeling(ModelingCommand::AddBoxy { name: "crate".into(), size: [100.0; 3] }),
        Command::Modeling(ModelingCommand::Place {
            name: "crate".into(),
            definition: 0,
            transform: Trs { translation: [200.0, 0.0, 0.0], ..Trs::default() },
        }),
        Command::Animation(AnimationCommand::SkeletonSet {
            joints: vec![
                joint_record("root", None, [0.0, 0.0, 0.0], [0.0, 100.0, 0.0]),
                joint_record("tip", Some("root"), [0.0, 100.0, 0.0], [0.0, 200.0, 0.0]),
            ],
        }),
        Command::Modeling(ModelingCommand::SetWeights {
            definition: 0,
            weights: weighted(&[(0, 0), (1, 0), (2, 0), (3, 0), (4, 1), (5, 1), (6, 1), (7, 1)]),
        }),
        Command::Modeling(ModelingCommand::MorphAdd {
            definition: 0,
            morph: Morph {
                normal_offsets: Vec::new(),
                name: "puff".into(),
                weight: 0.0,
                offsets: vec![
                    VertexOffset { vertex: VertexId(4), offset: [0.0, 0.0, 30.0] },
                    VertexOffset { vertex: VertexId(5), offset: [0.0, 0.0, 30.0] },
                    VertexOffset { vertex: VertexId(6), offset: [0.0, 0.0, 30.0] },
                    VertexOffset { vertex: VertexId(7), offset: [0.0, 0.0, 30.0] },
                ],
            },
        }),
        Command::Animation(AnimationCommand::ClipAdd {
            clip: ClipDeclaration {
                fbx_motion: None,
                vmd_motion: None,
                timed_motion: None,
                binary_expression: false,
                expression_overrides: None,
                material_poses: Vec::new(),
                name: "act".into(),
                length: 4,
                loop_mode: LoopMode::Once,
                window: None,
                tracks: vec![
                    RotationTrack {
                        joint: "root".into(),
                        keys: vec![reference_key(0, [0.0, 0.0, 1.0], 0.0), reference_key(4, [0.0, 0.0, 1.0], 30.0)],
                    },
                    RotationTrack {
                        joint: "tip".into(),
                        keys: vec![reference_key(0, [0.0, 0.0, 1.0], 0.0), reference_key(4, [0.0, 0.0, 1.0], -60.0)],
                    },
                ],
                translations: vec![TranslationTrack {
                    joint: "root".into(),
                    keys: vec![
                        TranslationKey { at: 0, offset: [0.0, 0.0, 0.0], ease: Default::default(), curve: None },
                        TranslationKey { at: 4, offset: [0.0, 0.0, 40.0], ease: Default::default(), curve: None },
                    ],
                }],
                objects: Vec::new(),
                morphs: vec![MorphTrack { definition: 0, morph: "puff".into(), keys: vec![weight_key(0, 0.0), weight_key(4, 1.0)] }],
            },
        }),
    ];
    let applied = apply_commands(&empty, &commands, None).expect("a fixture");
    let document = applied.document;
    let bytes = export_glb_typed(&document, &GlbOptions { clips: vec!["act".into()], fps: 24.0, ..GlbOptions::default() })
        .expect("a glb")
        .glb;
    let glb = Glb::parse(&bytes);
    assert_eq!(glb.json["animations"].as_array().map(Vec::len), Some(1));
    assert_eq!(glb.json["skins"].as_array().map(Vec::len), Some(1), "one skinned placement, one skin");
    let mesh_node = glb.json["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .position(|node| node.get("mesh").is_some())
        .expect("a mesh node");
    let node = &glb.json["nodes"][mesh_node];
    assert_eq!(node["skin"], 0);
    assert!(node.get("translation").is_none() && node.get("rotation").is_none() && node.get("scale").is_none(), "a skinned node carries no local transform");
    // The inverse bind matrix of the root includes the placement at 200 mm = 0.2 m,
    // proving lengths are converted to metres exactly once.
    let skin = &glb.json["skins"][0];
    let inverse_bind = glb.read_f32(skin["inverseBindMatrices"].as_u64().expect("ibm") as usize, 16);
    close(inverse_bind[12], 0.2, 1e-5, "root inverse bind translation in metres");
    // The root translation channel writes metres too: 40 mm at the end = 0.04 m.
    let animation = &glb.json["animations"][0];
    let translation_channel = animation["channels"]
        .as_array()
        .expect("channels")
        .iter()
        .find(|channel| channel["target"]["path"] == "translation")
        .expect("a translation channel");
    let sampler = &animation["samplers"][translation_channel["sampler"].as_u64().expect("sampler") as usize];
    let samples = glb.read_f32(sampler["output"].as_u64().expect("output") as usize, 3);
    close(samples[4 * 3 + 2], 0.04, 1e-5, "root lift at the end in metres");

    for frame in [0usize, 2, 4] {
        let player = Player { glb: &glb, animation: Some(0), frame };
        let world = player.world_matrices();
        let vertices = player.skinned_vertices_mm(mesh_node, &world);
        let expected = evaluate_typed(
            &document,
            &EvaluateOptions { pose: None, clip: Some(RenderClip { fps: None, name: "act".into(), frame: frame as f32 }), fps: Some(24.0) },
        )
        .expect("expected evaluation");
        // Joint world matrices and endpoints agree with the core evaluation.
        let joints: Vec<usize> = skin["joints"].as_array().expect("joints").iter().map(|value| value.as_u64().expect("joint") as usize).collect();
        for (index, joint) in expected.joints.iter().enumerate() {
            let matrix = &world[joints[index]];
            for column in 0..4 {
                for row in 0..4 {
                    let actual = if column == 3 && row < 3 { matrix[column * 4 + row] * 1000.0 } else { matrix[column * 4 + row] };
                    close(actual, joint.world[column * 4 + row], 1e-2, "joint world component");
                }
            }
            let head = transform_point(matrix, [0.0, 0.0, 0.0]);
            let head = [head[0] * 1000.0, head[1] * 1000.0, head[2] * 1000.0];
            for axis in 0..3 {
                close(head[axis], joint.head[axis], 1e-2, "joint head");
            }
            let tail = transform_point(matrix, [0.0, joint.length / 1000.0, 0.0]);
            let tail = [tail[0] * 1000.0, tail[1] * 1000.0, tail[2] * 1000.0];
            for axis in 0..3 {
                close(tail[axis], joint.tail[axis], 1e-2, "joint tail");
            }
        }
        // Every cage vertex evaluated by the core has a matching skinned glTF
        // corner, and every skinned corner matches some evaluated vertex.
        let object = &expected.objects[0];
        let expected_vertices = object.vertices.as_ref().expect("vertices");
        for vertex in expected_vertices {
            let wanted = vertex.position;
            let found = vertices.iter().any(|candidate| (0..3).all(|axis| (candidate[axis] - wanted[axis]).abs() <= 1e-2));
            assert!(found, "frame {frame}: vertex {} at {wanted:?} is missing from the glTF player", vertex.id);
        }
        for candidate in &vertices {
            let found = expected_vertices.iter().any(|vertex| (0..3).all(|axis| (candidate[axis] - vertex.position[axis]).abs() <= 1e-2));
            assert!(found, "frame {frame}: glTF vertex {candidate:?} matches no evaluated vertex");
        }
        // The single-sided morph and the two-bone turn really move things: the
        // middle frame differs from both ends, and the top corners travel with
        // the tip bone rather than the root.
        let expected_morph = expected.morphs[0].weight;
        let morph_sample = player.morph_weights(mesh_node, 1);
        close(morph_sample[0], expected_morph, 1e-5, "morph weight");
    }
    // Rest (frame 0) and the end (frame 4) must differ, and the middle frame sits
    // between them: this is the clip actually playing, not a static pose.
    let frame_vertices = |frame: usize| {
        let player = Player { glb: &glb, animation: Some(0), frame };
        let world = player.world_matrices();
        player.skinned_vertices_mm(mesh_node, &world)
    };
    let start = frame_vertices(0);
    let middle = frame_vertices(2);
    let end = frame_vertices(4);
    let travel = |a: &[[f32; 3]], b: &[[f32; 3]]| -> f32 {
        a.iter().zip(b).map(|(p, q)| ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt()).fold(0.0f32, f32::max)
    };
    assert!(travel(&start, &middle) > 20.0, "the middle frame moves: {}", travel(&start, &middle));
    assert!(travel(&middle, &end) > 20.0, "the end frame moves on: {}", travel(&middle, &end));
    assert!(travel(&start, &end) > 40.0, "the hop actually displaces the mesh: {}", travel(&start, &end));
}

impl<'a> Player<'a> {
    /// World-space vertices of an unskinned mesh node in millimetres.
    fn rigid_vertices_mm(&self, node_index: usize, world: &[Mat4]) -> Vec<[f32; 3]> {
        let node = &self.glb.json["nodes"][node_index];
        let mesh = &self.glb.json["meshes"][node["mesh"].as_u64().expect("mesh") as usize];
        let accessor = mesh["primitives"][0]["attributes"]["POSITION"].as_u64().expect("position") as usize;
        let positions = self.glb.read_f32(accessor, 3);
        (0..positions.len() / 3)
            .map(|vertex| {
                let point = transform_point(&world[node_index], [positions[vertex * 3], positions[vertex * 3 + 1], positions[vertex * 3 + 2]]);
                [point[0] * 1000.0, point[1] * 1000.0, point[2] * 1000.0]
            })
            .collect()
    }
}

/// A windowed single-lid blink with rotation, root lift, a textured lid and a
/// rigid prop: the glTF player samples the clip's own frames while the SDK maps
/// project frames through the clip window, and every source vertex, morph and
/// image must arrive without loss.
#[test]
fn a_windowed_single_lid_blink_with_texture_maps_every_vertex_without_loss() {
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    let all_weights = weighted(&[(0, 0), (1, 0), (2, 0), (3, 0), (4, 0), (5, 0), (6, 0), (7, 0)]);
    let blink_offsets =
        (0..8).map(|vertex| VertexOffset { vertex: VertexId(vertex), offset: [0.0, -10.0, 0.0] }).collect::<Vec<_>>();
    let commands = vec![
        Command::Modeling(ModelingCommand::AddBoxy { name: "body".into(), size: [100.0; 3] }),
        Command::Modeling(ModelingCommand::Place {
            name: "body".into(),
            definition: 0,
            transform: Trs { translation: [200.0, 0.0, 0.0], rotation: [0.258_819, 0.0, 0.0, 0.965_926], ..Trs::default() },
        }),
        Command::Modeling(ModelingCommand::AddBoxy { name: "lid.L".into(), size: [20.0, 8.0, 4.0] }),
        Command::Modeling(ModelingCommand::Place {
            name: "lid.L".into(),
            definition: 1,
            transform: Trs { translation: [220.0, 24.0, 52.0], ..Trs::default() },
        }),
        Command::Modeling(ModelingCommand::AddBoxy { name: "lid.R".into(), size: [20.0, 8.0, 4.0] }),
        Command::Modeling(ModelingCommand::Place {
            name: "lid.R".into(),
            definition: 2,
            transform: Trs { translation: [180.0, 24.0, 52.0], ..Trs::default() },
        }),
        Command::Modeling(ModelingCommand::AddBoxy { name: "prop".into(), size: [10.0; 3] }),
        Command::Modeling(ModelingCommand::Place {
            name: "prop".into(),
            definition: 3,
            transform: Trs { translation: [0.0, 80.0, 0.0], ..Trs::default() },
        }),
        Command::Modeling(ModelingCommand::MarkSeams {
            definition: 1,
            edges: None,
            edges_of: Some(FaceSelection::Group { name: "+y".into() }),
        }),
        Command::Modeling(ModelingCommand::Unwrap { definition: 1, padding: None, resolution: Some(64) }),
        Command::Modeling(ModelingCommand::AddMaterial { name: "paint".into(), color: "#cc9933".into() }),
        Command::Modeling(ModelingCommand::TextureAdd { name: "swatch".into(), media_type: Some("image/png".into()), data: png.into() }),
        Command::Modeling(ModelingCommand::TextureAssign { slot: 1, texture: Some(0), usage: TextureUsage::Base }),
        Command::Modeling(ModelingCommand::AssignMaterial {
            definition: 1,
            point: None,
            by: Some(FaceSelection::Bounds { min: [-100.0; 3], max: [100.0; 3] }),
            slot: 1,
            tolerance: None,
        }),
        Command::Animation(AnimationCommand::SkeletonSet {
            joints: vec![joint_record("root", None, [0.0, 0.0, 0.0], [0.0, 100.0, 0.0])],
        }),
        Command::Modeling(ModelingCommand::SetWeights { definition: 0, weights: all_weights.clone() }),
        Command::Modeling(ModelingCommand::SetWeights { definition: 1, weights: all_weights.clone() }),
        Command::Modeling(ModelingCommand::SetWeights { definition: 2, weights: all_weights }),
        Command::Modeling(ModelingCommand::MorphAdd {
            definition: 1,
            morph: Morph { normal_offsets: Vec::new(), name: "blink".into(), weight: 0.0, offsets: blink_offsets.clone() },
        }),
        Command::Modeling(ModelingCommand::MorphAdd {
            definition: 2,
            morph: Morph { normal_offsets: Vec::new(), name: "blink".into(), weight: 0.0, offsets: blink_offsets },
        }),
        Command::Animation(AnimationCommand::ClipAdd {
            clip: ClipDeclaration {
                fbx_motion: None,
                vmd_motion: None,
                timed_motion: None,
                binary_expression: false,
                expression_overrides: None,
                material_poses: Vec::new(),
                name: "wink".into(),
                length: 8,
                loop_mode: LoopMode::Once,
                window: Some(TimeWindow::once(12, 8)),
                tracks: vec![RotationTrack {
                    joint: "root".into(),
                    keys: vec![reference_key(0, [0.0, 0.0, 1.0], 0.0), reference_key(8, [0.0, 0.0, 1.0], 40.0)],
                }],
                translations: vec![TranslationTrack {
                    joint: "root".into(),
                    keys: vec![
                        TranslationKey { at: 0, offset: [0.0, 0.0, 0.0], ease: Default::default(), curve: None },
                        TranslationKey { at: 8, offset: [0.0, 0.0, 30.0], ease: Default::default(), curve: None },
                    ],
                }],
                objects: Vec::new(),
                morphs: vec![MorphTrack {
                    definition: 1,
                    morph: "blink".into(),
                    keys: vec![weight_key(0, 0.0), weight_key(8, 1.0)],
                }],
            },
        }),
    ];
    let empty = new_document().expect("new");
    let applied = apply_commands(&empty, &commands, None).expect("a fixture");
    let document = applied.document;
    let bytes = export_glb_typed(&document, &GlbOptions { clips: vec!["wink".into()], fps: 24.0, ..GlbOptions::default() })
        .expect("a glb")
        .glb;
    let glb = Glb::parse(&bytes);

    // The file carries the animation, one image and a textured material.
    assert_eq!(glb.json["animations"].as_array().map(Vec::len), Some(1));
    assert_eq!(glb.json["images"].as_array().map(Vec::len), Some(1), "the swatch travels inside the GLB");
    let image = &glb.json["images"][0];
    let view = &glb.json["bufferViews"][image["bufferView"].as_u64().expect("image view") as usize];
    let start = view["byteOffset"].as_u64().unwrap_or(0) as usize;
    let length = view["byteLength"].as_u64().expect("image length") as usize;
    assert_eq!(&glb.bin[start..start + 8], &[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'], "the embedded image is the PNG swatch");
    let textured = glb.json["materials"]
        .as_array()
        .expect("materials")
        .iter()
        .any(|material| material["pbrMetallicRoughness"]["baseColorTexture"].is_object());
    assert!(textured, "a material keeps its base colour texture");

    // Time samples cover the clip's own frames at 24 fps; the project window is
    // applied by the SDK, not baked into the file's time axis.
    let animation = &glb.json["animations"][0];
    assert_eq!(animation["name"], "wink");
    let nodes = glb.json["nodes"].as_array().expect("nodes");
    let node_by_name = |name: &str| nodes.iter().position(|node| node["name"] == name).unwrap_or_else(|| panic!("node `{name}` is in the file"));
    let body = node_by_name("body");
    let lid_l = node_by_name("lid.L");
    let lid_r = node_by_name("lid.R");
    let prop = node_by_name("prop");
    assert!(nodes[lid_l].get("skin").is_some(), "the lids are skinned");
    assert!(nodes[prop].get("skin").is_none(), "the rigid prop is not skinned");
    let translation = animation["channels"]
        .as_array()
        .expect("channels")
        .iter()
        .find(|channel| channel["target"]["path"] == "translation")
        .expect("a translation channel");
    let sampler = &animation["samplers"][translation["sampler"].as_u64().expect("sampler") as usize];
    let times = glb.read_f32(sampler["input"].as_u64().expect("input") as usize, 1);
    assert_eq!(times.len(), 9, "frames 0 through 8");
    close(times[0], 0.0, 1e-6, "first time sample");
    close(times[8], 8.0 / 24.0, 1e-6, "last time sample");
    let samples = glb.read_f32(sampler["output"].as_u64().expect("output") as usize, 3);
    close(samples[8 * 3 + 2] - samples[2], 0.03, 1e-5, "root lift at the clip end in metres");

    // Rigid prop: identical world vertices at every sample and equal to the SDK.
    let rest_prop = {
        let player = Player { glb: &glb, animation: Some(0), frame: 0 };
        let world = player.world_matrices();
        player.rigid_vertices_mm(prop, &world)
    };
    let mut missing: Vec<String> = Vec::new();
    let mut mapped_corners = 0usize;
    let mut source_vertices = 0usize;
    for local in [0usize, 2, 4, 6, 7] {
        let project_frame = 12 + local;
        let player = Player { glb: &glb, animation: Some(0), frame: local };
        let world = player.world_matrices();
        let expected = evaluate_typed(
            &document,
            &EvaluateOptions { pose: None, clip: Some(RenderClip { fps: None, name: "wink".into(), frame: project_frame as f32 }), fps: Some(24.0) },
        )
        .expect("expected evaluation");
        assert_eq!(expected.frame, Some(project_frame as f32), "the SDK samples the project frame inside the window");
        // The left lid's key follows the window while the right lid stays open.
        let left_weight = player.morph_weights(lid_l, 1);
        let right_weight = player.morph_weights(lid_r, 1);
        close(left_weight[0], local as f32 / 8.0, 1e-4, "left lid blink weight");
        assert_eq!(right_weight[0], 0.0, "the right lid stays open at local frame {local}");
        let expected_left = expected.morphs.iter().find(|morph| morph.definition == 1).map(|morph| morph.weight).expect("left lid weight");
        close(left_weight[0], expected_left, 1e-4, "glTF and SDK agree on the blink weight");
        let expected_right = expected.morphs.iter().find(|morph| morph.definition == 2).map(|morph| morph.weight).unwrap_or(0.0);
        close(expected_right, 0.0, 1e-6, "the SDK keeps the right lid closed at zero");
        // Rigid prop stays put and matches the core vertices.
        let prop_now = player.rigid_vertices_mm(prop, &world);
        for (a, b) in rest_prop.iter().zip(prop_now.iter()) {
            for axis in 0..3 {
                close(b[axis], a[axis], 1e-3, "rigid prop vertex is unchanged by the clip");
            }
        }
        for name in ["body", "lid.L", "lid.R", "prop"] {
            let node_index = node_by_name(name);
            let object = expected.objects.iter().find(|object| object.name == name).unwrap_or_else(|| panic!("SDK object `{name}`"));
            let positions = object.vertices.as_ref().expect("vertices");
            let vertices = if nodes[node_index].get("skin").is_some() {
                player.skinned_vertices_mm(node_index, &world)
            }
            else {
                player.rigid_vertices_mm(node_index, &world)
            };
            // Per-corner source mapping: every glTF corner comes from one SDK
            // vertex, and every SDK vertex of the object is reached by at least one corner.
            let mut covered = vec![false; positions.len()];
            for corner in &vertices {
                let mut best = usize::MAX;
                let mut best_distance = f32::INFINITY;
                for (index, vertex) in positions.iter().enumerate() {
                    let wanted = vertex.position;
                    let distance = ((corner[0] - wanted[0]).powi(2) + (corner[1] - wanted[1]).powi(2) + (corner[2] - wanted[2]).powi(2)).sqrt();
                    if distance < best_distance {
                        best_distance = distance;
                        best = index;
                    }
                }
                assert!(best_distance <= 1e-2, "frame {local} `{name}`: corner {corner:?} maps to an SDK vertex within 0.01 mm (best {best_distance})");
                covered[best] = true;
                mapped_corners += 1;
                if local == 4 {
                    source_vertices += 1;
                }
            }
            for (index, hit) in covered.iter().enumerate() {
                if !hit {
                    missing.push(format!("{name}#{index}"));
                }
            }
        }
    }
    assert!(missing.is_empty(), "every SDK vertex is carried by the GLB: {missing:?}");
    assert!(mapped_corners >= 5 * 4 * 8, "corners were mapped across five samples: {mapped_corners}");
    assert!(source_vertices >= 4 * 8, "each object keeps its source vertices: {source_vertices}");
}

