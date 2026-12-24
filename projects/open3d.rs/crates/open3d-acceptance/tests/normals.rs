//! 46-R2 normal-priority acceptance.
//!
//! Contract (task book §46-R2): local corner override → local vertex override →
//! imported raw corner normal → geometric fallback; the neutral frame and the
//! styled frame live in the same space. Changing a corner normal only changes
//! the shading/normal domain, never geometry or object id; reverting to the
//! authored value restores the same picture.
//!
//! Synthetic quads only; no reference model or GLB.

use std::collections::BTreeMap;

use geometry::Affine3;
use media_mesh::{FaceId, Mesh, MeshDocument};
use media_viewport::{Camera, Pass, ReviewOptions, Shade};
use open3d::command::MaterialStylePatch;
use open3d::document::style::{DefinitionNormals, Styling};
use open3d::review::{PickRequest, PickResult, RenderRequest, RenderResult, pick_styled, render_styled};

const WIDTH: u32 = 40;
const HEIGHT: u32 = 40;
const CENTER_X: u32 = 20;
const CENTER_Y: u32 = 20;

const PLUS_X: [f32; 3] = [1.0, 0.0, 0.0];
const PLUS_Y: [f32; 3] = [0.0, 1.0, 0.0];
const PLUS_Z: [f32; 3] = [0.0, 0.0, 1.0];

fn camera() -> Camera {
    Camera::orthographic([0.0, 0.0, 500.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 20.0).expect("a camera")
}

/// One XY quad; `imported` writes the mesh's authored corner normal on every corner.
fn quad_document(imported: Option<[f32; 3]>) -> MeshDocument {
    let mut doc = MeshDocument::new();
    let slot = doc.add_material("white", "#ffffff").expect("slot");
    let mut mesh = Mesh::default();
    let bl = mesh.add_vertex([-10.0, -10.0, 0.0]);
    let br = mesh.add_vertex([10.0, -10.0, 0.0]);
    let tr = mesh.add_vertex([10.0, 10.0, 0.0]);
    let tl = mesh.add_vertex([-10.0, 10.0, 0.0]);
    let face = mesh.add_face(&[bl, br, tr, tl]).expect("a quad");
    mesh.set_material(face, slot).expect("face material");
    if let Some(normal) = imported {
        for corner in 0..4 {
            mesh.set_corner_normal(FaceId(0), corner, normal).expect("imported corner normal");
        }
    }
    let definition = doc.add_definition("quad", mesh).expect("definition");
    doc.add_object("quad", definition, Affine3::IDENTITY).expect("object");
    doc
}

fn styling(corner: Option<[f32; 3]>, vertex: Option<[f32; 3]>) -> Styling {
    let mut normals = DefinitionNormals::default();
    if let Some(normal) = corner {
        for corner in 0..4 {
            normals.corners.insert((0, corner), normal);
        }
    }
    if let Some(normal) = vertex {
        for vertex in 0..4 {
            normals.vertices.insert(vertex, normal);
        }
    }
    Styling { normals: BTreeMap::from([(0, normals)]), ..Styling::default() }
}

fn request() -> RenderRequest {
    RenderRequest {
        camera: camera(),
        width: WIDTH,
        height: HEIGHT,
        pose: None,
        clip: None,
        options: ReviewOptions {
            passes: vec![Pass::Normals],
            shade: Shade { background: [10, 20, 30], light: [0.0, 0.0, 1.0], ambient: 1.0, ..Shade::default() },
            ..ReviewOptions::default()
        },
    }
}

fn render(doc: &MeshDocument, style: &Styling) -> RenderResult {
    render_styled(doc, style, &request()).expect("a render")
}

fn pick(doc: &MeshDocument, style: &Styling) -> PickResult {
    pick_styled(
        doc,
        style,
        &PickRequest { camera: camera(), width: WIDTH, height: HEIGHT, x: CENTER_X, y: CENTER_Y, pose: None, clip: None },
    )
    .expect("a pick")
}

/// Index of the dominant normal axis: 0 = +X, 1 = +Y, 2 = +Z.
fn dominant_axis(normal: [f32; 3]) -> usize {
    normal
        .iter()
        .position(|value| value.abs() > 0.5)
        .expect("the normal has one dominant axis")
}

#[test]
fn imported_corner_normal_reaches_the_neutral_frame_without_styling() {
    let doc = quad_document(Some(PLUS_X));
    let hit = pick(&doc, &Styling::default()).hit.expect("a hit");
    assert_eq!(dominant_axis(hit.normal), 0, "imported +X reaches the neutral pick: {:?}", hit.normal);
}

#[test]
fn styling_corner_beats_vertex_beats_imported_corner_normal() {
    // Corner override wins over the vertex override and the imported normal.
    let corner_doc = quad_document(Some(PLUS_X));
    let corner_style = styling(Some(PLUS_Z), Some(PLUS_Y));
    let corner_hit = pick(&corner_doc, &corner_style).hit.expect("a hit");
    assert_eq!(dominant_axis(corner_hit.normal), 2, "styling corner +Z wins: {:?}", corner_hit.normal);

    // Vertex override wins over the imported normal when no corner override exists.
    let vertex_doc = quad_document(Some(PLUS_X));
    let vertex_style = styling(None, Some(PLUS_Y));
    let vertex_hit = pick(&vertex_doc, &vertex_style).hit.expect("a hit");
    assert_eq!(dominant_axis(vertex_hit.normal), 1, "styling vertex +Y beats imported +X: {:?}", vertex_hit.normal);

    // Imported corner normal beats the geometric fallback when no styling exists.
    let imported_doc = quad_document(Some(PLUS_X));
    let imported_hit = pick(&imported_doc, &Styling::default()).hit.expect("a hit");
    assert_eq!(dominant_axis(imported_hit.normal), 0, "imported +X beats geometric fallback: {:?}", imported_hit.normal);
}

#[test]
fn styled_path_reads_the_imported_corner_normal_before_the_geometric_fallback() {
    // A non-empty styling that carries no normal entries still has to consult the
    // mesh's authored corner normal before falling back to the geometric smooth.
    let doc = quad_document(Some(PLUS_X));
    let mut partial = Styling::default();
    partial.apply_material_style(0, &MaterialStylePatch::default()).expect("material style");
    let hit = pick(&doc, &partial).hit.expect("a hit");
    assert_eq!(dominant_axis(hit.normal), 0, "styled path reads imported +X before geometric fallback: {:?}", hit.normal);
}

#[test]
fn changing_the_corner_normal_keeps_object_material_and_depth() {
    let first = quad_document(Some(PLUS_Z));
    let second = quad_document(Some(PLUS_X));
    let first_hit = pick(&first, &Styling::default()).hit.expect("first hit");
    let second_hit = pick(&second, &Styling::default()).hit.expect("second hit");

    assert_eq!(first_hit.object, second_hit.object, "the placement id does not change");
    assert_eq!(first_hit.material, second_hit.material, "the material slot does not change");
    assert!((first_hit.depth_mm - second_hit.depth_mm).abs() < 1e-3, "the depth does not change");
    assert_ne!(dominant_axis(first_hit.normal), dominant_axis(second_hit.normal), "only the normal domain changes");
}

#[test]
fn reverting_the_corner_normal_restores_the_same_picture() {
    let initial = quad_document(Some(PLUS_X));
    let initial_png = render(&initial, &Styling::default()).passes[0].png.clone();

    let overridden = quad_document(Some(PLUS_X));
    let override_style = styling(Some(PLUS_Z), None);
    let overridden_png = render(&overridden, &override_style).passes[0].png.clone();
    assert_ne!(initial_png, overridden_png, "the override changes the normal picture");

    let restored = quad_document(Some(PLUS_X));
    let restored_png = render(&restored, &Styling::default()).passes[0].png.clone();
    assert_eq!(initial_png, restored_png, "reverting to the authored normal restores the bytes");
}
