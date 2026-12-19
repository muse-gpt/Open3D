//! Typed rigid-frame batch operations shared by every export.
//!
//! A model that assembles hundreds of joints crosses the binding once with the
//! whole batch as native arrays of points, directions and frames, never as
//! JSON text. Host spellings stay in the export projections.

use geometry::{Affine3, Mat3, Quat, Vec3};
use media_types::Error;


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

/// A rigid frame: millimetres and an `[x, y, z, w]` unit quaternion.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RigidFrame {
    /// Translation in millimetres.
    pub translation: Vec3,
    /// Rotation as an `[x, y, z, w]` quaternion.
    pub rotation: [f32; 4],
}

impl RigidFrame {
    pub(crate) fn quat(self) -> Quat {
        Quat { w: self.rotation[3], x: self.rotation[0], y: self.rotation[1], z: self.rotation[2] }
    }

    pub(crate) fn from_quat(translation: Vec3, quat: Quat) -> Self {
        Self { translation, rotation: [quat.x, quat.y, quat.z, quat.w] }
    }

    pub(crate) fn finite(self) -> Result<Self, Error> {
        if self.translation.iter().all(|value| value.is_finite()) && self.rotation.iter().all(|value| value.is_finite()) {
            Ok(self)
        }
        else {
            Err(Error::invalid_input("a rigid frame member is not a finite number"))
        }
    }
}

/// A local transform: translation, pivot, rotation and scale.
///
/// The pivot form is the one the authoring contract states:
/// `T(translation) · T(pivot) · R · S · T(−pivot)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trs {
    /// Translation in millimetres.
    pub translation: Vec3,
    /// Rotation as an `[x, y, z, w]` quaternion.
    pub rotation: [f32; 4],
    /// Positive scale on each axis.
    pub scale: Vec3,
    /// Pivot in millimetres.
    pub pivot: Vec3,
}

impl Default for Trs {
    fn default() -> Self {
        Self { translation: [0.0; 3], rotation: [0.0, 0.0, 0.0, 1.0], scale: [1.0; 3], pivot: [0.0; 3] }
    }
}

impl Trs {
    /// The transform as a column-major affine matrix, refusing non-finite or
    /// non-positive members: `T(translation) · T(pivot) · R · S · T(−pivot)`.
    pub fn affine(&self) -> Result<Affine3, Error> {
        let finite = self.translation.iter().all(|value| value.is_finite())
            && self.rotation.iter().all(|value| value.is_finite())
            && self.scale.iter().all(|value| value.is_finite())
            && self.pivot.iter().all(|value| value.is_finite());
        if !finite {
            return Err(Error::invalid_input("a transform member is not a finite number"));
        }
        if self.scale.iter().any(|value| *value <= 1e-6) {
            return Err(Error::invalid_input("scale must be positive on every axis, mirroring is not a transform"));
        }
        let [x, y, z, w] = self.rotation;
        let length = (x * x + y * y + z * z + w * w).sqrt();
        if !(length > 1e-6) {
            return Err(Error::invalid_input("rotation quaternion is zero"));
        }
        let rotation = Quat { w: w / length, x: x / length, y: y / length, z: z / length };
        let scale = Mat3 {
            x: [self.scale[0], 0.0, 0.0],
            y: [0.0, self.scale[1], 0.0],
            z: [0.0, 0.0, self.scale[2]],
        };
        let inner = Affine3 { m: rotation.to_mat3().then(&scale), t: [0.0; 3] };
        let pivoted = Affine3::around_pivot(self.pivot, &inner);
        Ok(Affine3::translate(self.translation).then(&pivoted))
    }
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

    #[test]
    fn a_transform_reads_as_translation_pivot_rotation_scale() {
        // Turn 90 degrees about +X around the pivot, then move 10 mm up.
        let trs = Trs {
            translation: [0.0, 10.0, 0.0],
            rotation: [0.707_106_77, 0.0, 0.0, 0.707_106_77],
            scale: [1.0, 1.0, 1.0],
            pivot: [0.0, 0.0, 50.0],
        };
        let world = trs.affine().expect("affine").apply_point([0.0, 0.0, 0.0]);
        // The pivot keeps (0, 0, 50) still, so the origin, 50 mm below it on -Z,
        // swings to 50 mm above it on +Y, and the translation adds another 10.
        assert!((world[1] - 60.0).abs() < 1e-3, "{world:?}");
        assert!((world[2] - 50.0).abs() < 1e-3, "{world:?}");
    }

    #[test]
    fn a_mirroring_scale_is_refused_rather_than_flipping_winding() {
        let trs = Trs { scale: [-1.0, 1.0, 1.0], ..Trs::default() };
        let error = trs.affine().expect_err("negative scale");
        assert!(error.message.contains("mirroring"), "{}", error.message);
    }

    #[test]
    fn a_rigid_batch_rotates_points_and_only_turns_directions() {
        let frame = RigidFrame {
            translation: [10.0, 20.0, 30.0],
            rotation: [0.0, 0.0, std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2],
        };
        let answer = transform(&TransformRequest {
            frame,
            points: vec![[1.0, 0.0, 0.0]],
            vectors: vec![[1.0, 0.0, 0.0]],
        })
        .expect("a batch");
        let point = answer.points[0];
        assert!((point[0] - 10.0).abs() < 1e-4, "{point:?}");
        assert!((point[1] - 21.0).abs() < 1e-4, "{point:?}");
        assert!((point[2] - 30.0).abs() < 1e-4, "{point:?}");
        let vector = answer.vectors[0];
        assert!(vector[0].abs() < 1e-4, "a direction ignores translation");
        assert!((vector[1] - 1.0).abs() < 1e-4);
        let zero = transform(&TransformRequest {
            frame: RigidFrame { translation: [0.0; 3], rotation: [0.0; 4] },
            points: vec![[0.0; 3]],
            vectors: Vec::new(),
        });
        assert!(zero.is_ok(), "a zero quaternion normalises away instead of failing");
    }

    #[test]
    fn composing_a_batch_applies_the_outer_frame_last() {
        let outer = RigidFrame {
            translation: [100.0, 0.0, 0.0],
            rotation: [0.0, 0.0, std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2],
        };
        let inner = RigidFrame { translation: [10.0, 0.0, 0.0], rotation: [0.0, 0.0, 0.0, 1.0] };
        let answer = compose(&ComposeRequest { outer, inners: vec![inner] }).expect("composed");
        let frame = answer.frames[0];
        assert!((frame.translation[0] - 100.0).abs() < 1e-4, "{:?}", frame.translation);
        assert!((frame.translation[1] - 10.0).abs() < 1e-4, "{:?}", frame.translation);
        assert!(
            (frame.rotation[3] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-4,
            "the outer turn survives: {:?}",
            frame.rotation
        );
    }
}
