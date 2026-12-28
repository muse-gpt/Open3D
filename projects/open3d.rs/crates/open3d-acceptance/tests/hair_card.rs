//! Independent geometry and binding checks for static scalp-local hair cards.
use media_mesh::{FaceId, Mesh, VertexId};
use open3d::command::HairCard;

fn card() -> HairCard {
    HairCard {
        face: 0,
        triangle: [0, 1, 2],
        barycentric: [0.2, 0.3, 0.5],
        guide: [[0.0, 10.0, 0.0], [0.0, 20.0, 0.0], [0.0, 80.0, 0.0]],
        width_axis: [1.0, 0.0, 0.0],
        widths: [12.0, 2.0],
        twist_degrees: 90.0,
        steps: 8,
    }
}

fn scalp() -> Mesh {
    Mesh::from_indexed(
        &[[0.0; 3], [100.0, 0.0, 0.0], [0.0, 80.0, 0.0]],
        &[vec![0, 1, 2]],
    )
    .unwrap()
}

fn near(p: [f32; 3], q: [f32; 3]) {
    assert!(
        p.into_iter().zip(q).all(|(x, y)| (x - y).abs() < 0.0001),
        "{p:?} vs {q:?}"
    );
}

#[test]
fn root_twist_and_flow_survive_resampling_and_a_rotated_scalp() {
    // Rigid turn (x,y,z) -> (z,y,-x), then translation (5,7,11).
    let moved = Mesh::from_indexed(
        &[[5.0, 7.0, 11.0], [5.0, 7.0, -89.0], [5.0, 87.0, 11.0]],
        &[vec![0, 1, 2]],
    )
    .unwrap();
    for steps in [4, 16] {
        let guide = HairCard { steps, ..card() };
        let mesh = guide.evaluate(&scalp()).unwrap();
        let rotated = guide.evaluate(&moved).unwrap();
        near(mesh.position(VertexId(0)).unwrap(), [24.0, 40.0, 0.0]);
        near(mesh.position(VertexId(1)).unwrap(), [36.0, 40.0, 0.0]);
        near(
            mesh.position(VertexId(2 * steps)).unwrap(),
            [30.0, 120.0, 1.0],
        );
        near(
            mesh.position(VertexId(2 * steps + 1)).unwrap(),
            [30.0, 120.0, -1.0],
        );
        for vertex in mesh.vertices() {
            let [x, y, z] = vertex.position;
            near(
                rotated.position(vertex.id).unwrap(),
                [z + 5.0, y + 7.0, 11.0 - x],
            );
        }
        for face in mesh.faces() {
            for (i, id) in face.vertices.iter().enumerate() {
                let [u, v] = mesh.corner_uv(face.id, i).unwrap();
                assert_eq!(u, (id.0 % 2) as f32);
                // Non-uniform handles: curve parameter t would be wrong here.
                assert!((v - (mesh.position(*id).unwrap()[1] - 40.0) / 80.0).abs() < 1e-5);
            }
        }
        near(mesh.corner_normal(FaceId(0), 0).unwrap(), [0.0, 0.0, 1.0]);
        near(
            mesh.corner_normal(FaceId(2 * steps - 1), 1).unwrap(),
            [1.0, 0.0, 0.0],
        );
    }
}

#[test]
fn curved_guide_keeps_the_width_in_the_bend_plane_without_roll() {
    let bend = HairCard {
        guide: [[0.0, 32.0, 0.0], [32.0, 64.0, 0.0], [64.0, 64.0, 0.0]],
        twist_degrees: 0.0,
        ..card()
    };
    let mesh = bend.evaluate(&scalp()).unwrap();
    // A quarter turn from +Y to +X transports the initial width to -Y.
    near(mesh.position(VertexId(16)).unwrap(), [94.0, 105.0, 0.0]);
    near(mesh.position(VertexId(17)).unwrap(), [94.0, 103.0, 0.0]);
    near(mesh.corner_normal(FaceId(8), 0).unwrap(), [0.0, 0.0, 1.0]);
}

#[test]
fn stale_roots_and_ambiguous_guides_are_not_repaired_silently() {
    for invalid in [
        HairCard {
            triangle: [1, 2, 0],
            ..card()
        },
        HairCard {
            barycentric: [-0.1, 0.6, 0.5],
            ..card()
        },
        HairCard {
            barycentric: [0.3, 0.4, 0.5],
            ..card()
        },
        HairCard {
            guide: [[0.0; 3]; 3],
            ..card()
        },
        HairCard {
            width_axis: [0.0, 1.0, 0.0],
            ..card()
        },
        HairCard {
            width_axis: [1.0, 2.0, 3.0],
            guide: [[10.0, 20.0, 30.0], [20.0, 40.0, 60.0], [30.0, 60.0, 90.0]],
            ..card()
        },
        HairCard {
            widths: [8.0, 0.0],
            ..card()
        },
        HairCard {
            steps: 2,
            twist_degrees: 360.0,
            ..card()
        },
        HairCard { steps: 0, ..card() },
        HairCard {
            steps: 513,
            ..card()
        },
    ] {
        assert!(invalid.evaluate(&scalp()).is_err(), "{invalid:?}");
    }
    let flat = Mesh::from_indexed(
        &[[0.0; 3], [100.0, 0.0, 0.0], [80.0, 0.0, 0.0]],
        &[vec![0, 1, 2]],
    )
    .unwrap();
    assert!(card().evaluate(&flat).is_err());
}
