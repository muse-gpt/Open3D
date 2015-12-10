//! 面容控件校准域：在 Rust 领域层统一输入精度（f32）、闭区间与联合禁区。
//!
//! 新输入、已保存参数和重开读回都按同一 f32 规范求值，避免调用方在 JS 侧
//! 用 epsilon 猜测边界；任何单字段越界或联合禁区命中都整笔拒绝。

use media_types::Error;

/// 一次面容控件补丁；未出现的字段不参与单字段越界校验，但会与当前状态合并后参与联合禁区校验。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FaceControlPatch {
    /// 眼距乘数。
    pub eye_spacing: Option<f64>,
    /// 眼型大小乘数。
    pub eye_size: Option<f64>,
    /// 眼尾角度，单位度。
    pub eye_corner_tilt: Option<f64>,
    /// 中性唇宽乘数。
    pub mouth_width: Option<f64>,
    /// 中性嘴角抬升，单位毫米。
    pub mouth_neutral_lift: Option<f64>,
    /// 微笑校准乘数。
    pub mouth_corner: Option<f64>,
    /// 虹膜 sRGB 颜色。
    pub iris_color: Option<String>,
}

const EYE_SPACING_MIN: f32 = 0.97;
const EYE_SPACING_MAX: f32 = 1.05;
const EYE_SIZE_MIN: f32 = 0.75;
const EYE_SIZE_MAX: f32 = 1.30;
const EYE_CORNER_TILT_MIN: f32 = -12.0;
const EYE_CORNER_TILT_MAX: f32 = 12.0;
const MOUTH_WIDTH_MIN: f32 = 0.90;
const MOUTH_WIDTH_MAX: f32 = 1.10;
const MOUTH_NEUTRAL_LIFT_MIN: f32 = -1.0;
const MOUTH_NEUTRAL_LIFT_MAX: f32 = 1.0;
const MOUTH_CORNER_MIN: f32 = 0.90;
const MOUTH_CORNER_MAX: f32 = 1.10;

/// 联合禁区端点也使用 f32，与存进模型记录的参数值处于同一数值网格。
const FORBIDDEN_A_MIN: f32 = 1.10;
const FORBIDDEN_A_MAX: f32 = 1.30;
const FORBIDDEN_B_MIN: f32 = 0.97;
const FORBIDDEN_B_MAX: f32 = 0.98;

/// 校验一个补丁字段，返回按 f32 规范化的闭区间内值。
fn checked(name: &str, value: f64, min: f32, max: f32) -> Result<f32, Error> {
    if !value.is_finite() {
        return Err(Error::invalid_input(format!("face control `{name}` must be a finite number")));
    }
    let canonical = value as f32;
    if !canonical.is_finite() {
        return Err(Error::invalid_input(format!("face control `{name}` must be a finite number")));
    }
    if canonical < min || canonical > max {
        return Err(Error::invalid_input(format!(
            "face control `{name}` value {canonical} is outside [{min}, {max}]"
        )));
    }
    Ok(canonical)
}

/// 把已保存值规范化到 f32，用于与补丁合并后检查联合禁区。
fn canonical_existing(value: Option<f64>) -> Option<f32> {
    value.map(|value| value as f32).filter(|value| value.is_finite())
}

/// 校验 sRGB 颜色文本是否为 `#rrggbb` 或 `#rrggbbaa`。
fn validate_color(color: &str) -> Result<(), Error> {
    let digits = color.strip_prefix('#').unwrap_or("");
    let valid_length = digits.len() == 6 || digits.len() == 8;
    if !valid_length || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Error::invalid_input("face control `irisColor` must be a #rrggbb colour"));
    }
    Ok(())
}

/// 校验一次面容控件补丁，并把补丁与当前已保存值合并后检查联合禁区。
///
/// # Errors
/// 单字段越界、非有限数、颜色格式错误或合并后命中联合禁区时返回 `invalid_input`。
pub fn validate_face_controls(patch: &FaceControlPatch, current: &FaceControlPatch) -> Result<(), Error> {
    let mut eye_spacing = None;
    let mut eye_size = None;
    if let Some(value) = patch.eye_spacing {
        eye_spacing = Some(checked("eyeSpacing", value, EYE_SPACING_MIN, EYE_SPACING_MAX)?);
    }
    if let Some(value) = patch.eye_size {
        eye_size = Some(checked("eyeSize", value, EYE_SIZE_MIN, EYE_SIZE_MAX)?);
    }
    if let Some(value) = patch.eye_corner_tilt {
        checked("eyeCornerTilt", value, EYE_CORNER_TILT_MIN, EYE_CORNER_TILT_MAX)?;
    }
    if let Some(value) = patch.mouth_width {
        checked("mouthWidth", value, MOUTH_WIDTH_MIN, MOUTH_WIDTH_MAX)?;
    }
    if let Some(value) = patch.mouth_neutral_lift {
        checked(
            "mouthNeutralLift",
            value,
            MOUTH_NEUTRAL_LIFT_MIN,
            MOUTH_NEUTRAL_LIFT_MAX,
        )?;
    }
    if let Some(value) = patch.mouth_corner {
        checked("mouthCorner", value, MOUTH_CORNER_MIN, MOUTH_CORNER_MAX)?;
    }
    if let Some(color) = &patch.iris_color {
        validate_color(color)?;
    }

    let observed_size = eye_size.or_else(|| canonical_existing(current.eye_size));
    let observed_spacing = eye_spacing.or_else(|| canonical_existing(current.eye_spacing));
    if let (Some(size), Some(spacing)) = (observed_size, observed_spacing)
        && size >= FORBIDDEN_A_MIN
        && size <= FORBIDDEN_A_MAX
        && spacing >= FORBIDDEN_B_MIN
        && spacing <= FORBIDDEN_B_MAX
    {
        return Err(Error::invalid_input(format!(
            "face controls `eyeSize` and `eyeSpacing` enter the forbidden nasal-bridge zone: \
             eyeSize {size} in [{FORBIDDEN_A_MIN}, {FORBIDDEN_A_MAX}] and eyeSpacing {spacing} in [{FORBIDDEN_B_MIN}, {FORBIDDEN_B_MAX}]"
        ))
        .with_context("field", "eyeSize")
        .with_context("field", "eyeSpacing"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_bounds_and_f32_rounding_are_shared() {
        assert!(validate_face_controls(&FaceControlPatch { eye_size: Some(0.75), ..Default::default() }, &Default::default()).is_ok());
        assert!(validate_face_controls(&FaceControlPatch { eye_size: Some(1.3), ..Default::default() }, &Default::default()).is_ok());
        assert!(validate_face_controls(&FaceControlPatch { eye_size: Some(0.74), ..Default::default() }, &Default::default()).is_err());
        assert!(validate_face_controls(&FaceControlPatch { eye_size: Some(1.31), ..Default::default() }, &Default::default()).is_err());
        assert!(
            validate_face_controls(&FaceControlPatch { eye_spacing: Some(0.97), ..Default::default() }, &Default::default()).is_ok()
        );
        assert!(
            validate_face_controls(&FaceControlPatch { eye_spacing: Some(1.05), ..Default::default() }, &Default::default()).is_ok()
        );
        assert!(
            validate_face_controls(&FaceControlPatch { eye_spacing: Some(0.969), ..Default::default() }, &Default::default()).is_err()
        );
    }

    #[test]
    fn forbidden_zone_sees_saved_f32_boundary_after_reopen() {
        let saved = FaceControlPatch {
            eye_spacing: Some(0.98f32 as f64),
            ..Default::default()
        };
        let patch = FaceControlPatch { eye_size: Some(1.2), ..Default::default() };
        let error = validate_face_controls(&patch, &saved).expect_err("0.98 boundary stays inside the zone");
        assert!(error.message.contains("nasal-bridge"), "{}", error.message);
        let legal = FaceControlPatch { eye_spacing: Some(0.96), ..Default::default() };
        assert!(validate_face_controls(&patch, &legal).is_ok());
        let too_wide = FaceControlPatch { eye_size: Some(1.0), ..Default::default() };
        assert!(validate_face_controls(&too_wide, &saved).is_ok());
    }

    #[test]
    fn non_finite_values_and_colours_are_rejected() {
        assert!(validate_face_controls(&FaceControlPatch { eye_size: Some(f64::NAN), ..Default::default() }, &Default::default()).is_err());
        assert!(
            validate_face_controls(&FaceControlPatch { eye_corner_tilt: Some(f64::INFINITY), ..Default::default() }, &Default::default())
                .is_err()
        );
        assert!(
            validate_face_controls(
                &FaceControlPatch { iris_color: Some("#AABBCC".into()), ..Default::default() },
                &Default::default()
            )
            .is_ok()
        );
        assert!(
            validate_face_controls(
                &FaceControlPatch { iris_color: Some("#aabbccdd".into()), ..Default::default() },
                &Default::default()
            )
            .is_ok()
        );
        assert!(
            validate_face_controls(
                &FaceControlPatch { iris_color: Some("#xyz".into()), ..Default::default() },
                &Default::default()
            )
            .is_err()
        );
    }
}
