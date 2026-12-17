//! Typed rigid-frame batch operations shared by every export.
//!
//! A model that assembles hundreds of joints crosses the binding once with the
//! whole batch as native arrays of points, directions and frames, never as
//! JSON text. Host spellings stay in the export projections.

use geometry::{Quat, Vec3};
use media_types::Error;

pub use crate::doc::RigidFrame;

/// One batch transform: a frame and the points and directions to move.
#[derive(Debug, Clone)]
pub struct TransformRequest {
    /// Rigid frame applied to every item.
    pub frame: RigidFrame,
    /// Points that receive rotation and translation, in millimetres.
    pub points: Vec<Vec3>,
    /// Directions that receive rotation only.
    pub vectors: Vec<Vec3>,
}

/// Transformed points and directions, in input order.
#[derive(Debug, Clone, PartialEq)]
pub struct TransformResult {
    /// Transformed points.
    pub points: Vec<Vec3>,
    /// Rotated directions.
    pub vectors: Vec<Vec3>,
}

/// One batch composition: an outer frame and the inner frames to compose.
#[derive(Debug, Clone)]
pub struct ComposeRequest {
    /// Frame applied last.
    pub outer: RigidFrame,
    /// Frames applied first, in input order.
    pub inners: Vec<RigidFrame>,
}

/// Composed inner frames in input order.
#[derive(Debug, Clone, PartialEq)]
pub struct ComposeResult {
    /// `outer · inner` for each inner frame.
    pub frames: Vec<RigidFrame>,
}

/// Builds a unit quaternion from an axis and a turn in degrees.
///
/// A zero-length axis has no rotation to express and is refused rather than
/// silently becoming the identity.
///
/// # Errors
/// The axis is zero or any input is not finite: `invalid_input`.
pub fn rotation_from_axis_angle(axis: Vec3, degrees: f32) -> Result<[f32; 4], Error> {
    if !axis.iter().all(|value| value.is_finite()) {
        return Err(Error::invalid_input("rotation: axis must be finite"));
    }
    if !degrees.is_finite() {
        return Err(Error::invalid_input("rotation: degrees must be finite"));
    }
    let quat = Quat::from_axis_angle(axis, degrees)
        .ok_or_else(|| Error::invalid_input("rotation: axis must be non-zero"))?;
    Ok([quat.x, quat.y, quat.z, quat.w])
}

/// Transforms a batch of points and directions by one rigid frame.
///
/// Directions ignore translation. An empty batch is valid and answers empty
/// lists without touching the frame validation.
pub fn transform(request: &TransformRequest) -> Result<TransformResult, Error> {
    let frame = request.frame.finite()?;
    let quat = frame.quat();
    let points = request
        .points
        .iter()
        .map(|point| {
            let turned = quat.rotate(*point);
            [turned[0] + frame.translation[0], turned[1] + frame.translation[1], turned[2] + frame.translation[2]]
        })
        .collect();
    let vectors = request.vectors.iter().map(|vector| quat.rotate(*vector)).collect();
    Ok(TransformResult { points, vectors })
}

/// Composes an outer rigid frame with a batch of inner frames.
///
/// The inner frame applies first: translation is
/// `outer.rotation * inner.translation + outer.translation` and rotation is
/// `outer.rotation * inner.rotation`.
pub fn compose(request: &ComposeRequest) -> Result<ComposeResult, Error> {
    let outer = request.outer.finite()?;
    let outer_quat = outer.quat();
    let mut frames = Vec::with_capacity(request.inners.len());
    for inner in &request.inners {
        let inner = inner.finite()?;
        let turned = outer_quat.rotate(inner.translation);
        let translation = [turned[0] + outer.translation[0], turned[1] + outer.translation[1], turned[2] + outer.translation[2]];
        let rotation = outer_quat.mul(&inner.quat()).normalize().unwrap_or(Quat::IDENTITY);
        frames.push(RigidFrame::from_quat(translation, rotation));
    }
    Ok(ComposeResult { frames })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(translation: Vec3, rotation: [f32; 4]) -> RigidFrame {
        RigidFrame { translation, rotation }
    }

    #[test]
    fn a_quarter_turn_rotates_points_and_directions_without_moving_directions() {
        let turn = frame([0.0, 0.0, 0.0], [0.0, 0.0, (0.5f32).sqrt(), (0.5f32).sqrt()]);
        let result = transform(&TransformRequest { frame: turn, points: vec![[1.0, 0.0, 0.0]], vectors: vec![[1.0, 0.0, 0.0]] }).unwrap();
        assert!((result.points[0][1] - 1.0).abs() < 1e-5, "{:?}", result.points);
        assert!(result.points[0][0].abs() < 1e-5, "{:?}", result.points);
        assert!((result.vectors[0][1] - 1.0).abs() < 1e-5, "{:?}", result.vectors);
    }

    #[test]
    fn composition_applies_the_inner_frame_first() {
        let outer = frame([10.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]);
        let inner = frame([1.0, 2.0, 3.0], [0.0, 0.0, 0.0, 1.0]);
        let result = compose(&ComposeRequest { outer, inners: vec![inner] }).unwrap();
        assert_eq!(result.frames[0].translation, [11.0, 2.0, 3.0]);
        assert_eq!(result.frames[0].rotation, [0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn a_non_finite_frame_is_refused() {
        let bad = frame([f32::NAN, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]);
        let error = transform(&TransformRequest { frame: bad, points: vec![], vectors: vec![] }).unwrap_err();
        assert!(error.message.contains("not a finite number"), "{error}");
    }

    #[test]
    fn an_axis_angle_turn_matches_an_explicit_quaternion() {
        let quat = rotation_from_axis_angle([0.0, 0.0, 1.0], 90.0).expect("a quarter turn");
        assert!((quat[0]).abs() < 1e-6 && (quat[1]).abs() < 1e-6, "{quat:?}");
        assert!((quat[2] - (0.5f32).sqrt()).abs() < 1e-5, "{quat:?}");
        assert!((quat[3] - (0.5f32).sqrt()).abs() < 1e-5, "{quat:?}");
        let error = rotation_from_axis_angle([0.0, 0.0, 0.0], 90.0).unwrap_err();
        assert!(error.message.contains("non-zero"), "{error}");
        let error = rotation_from_axis_angle([0.0, 0.0, 1.0], f32::NAN).unwrap_err();
        assert!(error.message.contains("degrees"), "{error}");
    }
}
