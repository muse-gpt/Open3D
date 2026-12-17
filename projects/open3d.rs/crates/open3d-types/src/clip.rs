//! Clip protocol vocabulary shared by every export.
//!
//! The core owns the native types; exports project host spellings such as
//! `loopMode`, `ease` names and cubic curve fields at their boundary.

use media_types::Error;

pub use media_mesh::{
    ClipRecord as ClipDeclaration, MorphTrack, ObjectKey, ObjectTrack, RotationKey, RotationTrack, TranslationKey, TranslationTrack, WeightKey,
};
pub use media_motion::TimeWindow;
pub use media_skeletal_animation::{Curve, Ease, LoopMode};

/// Canonical loop mode name used by hosts and the persisted protocol.
#[must_use]
pub fn loop_mode_name(mode: LoopMode) -> &'static str {
    match mode {
        LoopMode::Once => "once",
        LoopMode::Repeat => "repeat",
        LoopMode::PingPong => "ping-pong",
    }
}

/// Parses a loop mode name.
pub fn loop_mode_named(name: &str) -> Result<LoopMode, Error> {
    Ok(match name {
        "once" => LoopMode::Once,
        "repeat" => LoopMode::Repeat,
        "ping-pong" => LoopMode::PingPong,
        other => return Err(Error::invalid_input(format!("unknown loop mode `{other}`"))),
    })
}

/// Canonical ease name used by hosts and the persisted protocol.
#[must_use]
pub fn ease_name(ease: Ease) -> &'static str {
    match ease {
        Ease::Linear => "linear",
        Ease::InOutCubic => "in-out-cubic",
        Ease::OutCubic => "out-cubic",
        Ease::OutQuint => "out-quint",
        Ease::InOutSine => "in-out-sine",
        Ease::OutExpo => "out-expo",
        Ease::InExpo => "in-expo",
        Ease::InOutQuart => "in-out-quart",
        Ease::OutBack => "out-back",
    }
}

/// Parses an ease name.
pub fn ease_named(name: &str) -> Result<Ease, Error> {
    Ok(match name {
        "linear" => Ease::Linear,
        "in-out-cubic" => Ease::InOutCubic,
        "out-cubic" => Ease::OutCubic,
        "out-quint" => Ease::OutQuint,
        "in-out-sine" => Ease::InOutSine,
        "out-expo" => Ease::OutExpo,
        "in-expo" => Ease::InExpo,
        "in-out-quart" => Ease::InOutQuart,
        "out-back" => Ease::OutBack,
        other => return Err(Error::invalid_input(format!("unknown ease `{other}`"))),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_loop_mode_and_ease_round_trips() {
        for mode in [LoopMode::Once, LoopMode::Repeat, LoopMode::PingPong] {
            assert_eq!(loop_mode_named(loop_mode_name(mode)).unwrap(), mode);
        }
        for ease in [
            Ease::Linear,
            Ease::InOutCubic,
            Ease::OutCubic,
            Ease::OutQuint,
            Ease::InOutSine,
            Ease::OutExpo,
            Ease::InExpo,
            Ease::InOutQuart,
            Ease::OutBack,
        ] {
            assert_eq!(ease_named(ease_name(ease)).unwrap(), ease);
        }
    }

    #[test]
    fn unknown_names_are_refused() {
        assert!(loop_mode_named("bounce").unwrap_err().message.contains("unknown loop mode"));
        assert!(ease_named("spring").unwrap_err().message.contains("unknown ease"));
    }
}
