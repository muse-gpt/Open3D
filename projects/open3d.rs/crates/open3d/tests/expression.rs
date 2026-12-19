//! P1a expression resolution: neutral face, calibration and current performance.

use std::collections::BTreeMap;

use open3d::expression::{
    apply_face_preset, resolve_expressions, AutoPolicy, ChannelCalibration, ChannelSource, EmotionLayer, ExpressionCalibration,
    ExpressionChannel, FaceLayers, FacePreset, ForbiddenCombination, PerformanceInput,
};

fn calibrated_face() -> ExpressionCalibration {
    let mut calibration = ExpressionCalibration::default();
    for channel in [
        ExpressionChannel::BlinkLeft,
        ExpressionChannel::BlinkRight,
        ExpressionChannel::MouthOpen,
        ExpressionChannel::MouthSmile,
    ] {
        calibration.channels.insert(channel, ChannelCalibration::new(0.0, 1.0));
    }
    calibration.channels.insert(ExpressionChannel::GazeX, ChannelCalibration { neutral: 0.0, endpoint: 1.0, min: -1.0, max: 1.0 });
    calibration.channels.insert(ExpressionChannel::GazeY, ChannelCalibration { neutral: 0.0, endpoint: 1.0, min: -1.0, max: 1.0 });
    calibration
}

#[test]
fn an_emotion_attenuates_auto_blink_and_keeps_lip_sync_separate() {
    let calibration = calibrated_face();
    let input = PerformanceInput {
        manual: BTreeMap::new(),
        auto: BTreeMap::from([(ExpressionChannel::BlinkLeft, 0.8), (ExpressionChannel::MouthOpen, 0.5)]),
        emotions: vec![EmotionLayer {
            policies: BTreeMap::from([
                (ExpressionChannel::BlinkLeft, AutoPolicy::Attenuate(0.25)),
                (ExpressionChannel::MouthOpen, AutoPolicy::Preserve),
            ]),
            contribution: BTreeMap::new(),
        }],
    };
    let resolved = resolve_expressions(&input, &calibration).expect("resolved");
    let blink = &resolved.channels[&ExpressionChannel::BlinkLeft];
    assert!((blink.value - 0.6).abs() < 1e-6, "{blink:?}");
    assert_eq!(blink.source, ChannelSource::Auto);
    assert!((resolved.channels[&ExpressionChannel::MouthOpen].value - 0.5).abs() < 1e-6);
}

#[test]
fn a_manual_zero_overrides_one_eye_and_block_zeroes_automatic_drive() {
    let calibration = calibrated_face();
    let input = PerformanceInput {
        manual: BTreeMap::from([(ExpressionChannel::BlinkLeft, 0.0)]),
        auto: BTreeMap::from([(ExpressionChannel::BlinkLeft, 0.9), (ExpressionChannel::BlinkRight, 0.9)]),
        emotions: vec![EmotionLayer {
            policies: BTreeMap::from([(ExpressionChannel::BlinkRight, AutoPolicy::Block)]),
            contribution: BTreeMap::new(),
        }],
    };
    let resolved = resolve_expressions(&input, &calibration).expect("resolved");
    assert_eq!(resolved.channels[&ExpressionChannel::BlinkLeft].value, 0.0);
    assert_eq!(resolved.channels[&ExpressionChannel::BlinkLeft].source, ChannelSource::Manual);
    assert_eq!(resolved.channels[&ExpressionChannel::BlinkRight].value, 0.0);
    assert_eq!(resolved.channels[&ExpressionChannel::BlinkRight].source, ChannelSource::Auto);
}

#[test]
fn missing_calibration_and_forbidden_joint_combinations_are_refused_by_channel() {
    let mut calibration = calibrated_face();
    calibration.channels.remove(&ExpressionChannel::MouthSmile);
    let input = PerformanceInput {
        manual: BTreeMap::from([(ExpressionChannel::MouthSmile, 0.5)]),
        ..PerformanceInput::default()
    };
    let error = resolve_expressions(&input, &calibration).expect_err("missing calibration");
    assert!(error.message.contains("mouth.smile"), "{}", error.message);
    assert!(error.context().iter().any(|(key, value)| *key == "channel" && value == "mouth.smile"));

    let mut calibration = calibrated_face();
    calibration.forbidden.push(ForbiddenCombination {
        a: ExpressionChannel::BlinkLeft,
        a_range: (0.8, 1.0),
        b: ExpressionChannel::BlinkRight,
        b_range: (0.8, 1.0),
        reason: "both eyelids closed over the bridge are unvalidated".into(),
    });
    let both_closed = PerformanceInput {
        manual: BTreeMap::from([(ExpressionChannel::BlinkLeft, 0.9), (ExpressionChannel::BlinkRight, 0.9)]),
        ..PerformanceInput::default()
    };
    let error = resolve_expressions(&both_closed, &calibration).expect_err("forbidden joint");
    assert!(error.message.contains("forbidden calibrated combination"), "{}", error.message);

    // Half-closed, side gaze, smile-with-speech and single-eye manual zero remain representable.
    for (manual, auto) in [
        (BTreeMap::from([(ExpressionChannel::BlinkLeft, 0.5)]), BTreeMap::new()),
        (
            BTreeMap::new(),
            BTreeMap::from([(ExpressionChannel::GazeX, 0.7), (ExpressionChannel::GazeY, -0.2)]),
        ),
        (
            BTreeMap::from([(ExpressionChannel::MouthSmile, 0.5)]),
            BTreeMap::from([(ExpressionChannel::MouthOpen, 0.6)]),
        ),
        (
            BTreeMap::from([(ExpressionChannel::BlinkLeft, 0.0)]),
            BTreeMap::from([(ExpressionChannel::BlinkRight, 0.6), (ExpressionChannel::BlinkLeft, 0.8)]),
        ),
    ] {
        let input = PerformanceInput { manual, auto, emotions: Vec::new() };
        resolve_expressions(&input, &calibration).expect("representable calibrated case");
    }
}

#[test]
fn a_local_preset_resets_only_its_owned_channels_and_reevaluates_performance() {
    let mut face = FaceLayers {
        neutral: BTreeMap::from([("eyeSpacing".into(), 1.0), ("eyeColor".into(), 0.0)]),
        calibration: calibrated_face(),
        performance: PerformanceInput {
            manual: BTreeMap::from([(ExpressionChannel::BlinkLeft, 0.4)]),
            auto: BTreeMap::from([(ExpressionChannel::MouthOpen, 0.5)]),
            emotions: Vec::new(),
        },
    };
    let before = resolve_expressions(&face.performance, &face.calibration).expect("baseline");
    let preset = FacePreset {
        id: "eyes.calm".into(),
        owns: vec![ExpressionChannel::BlinkLeft],
        calibration: BTreeMap::from([(ExpressionChannel::BlinkLeft, ChannelCalibration::new(0.0, 0.9))]),
    };
    let after = apply_face_preset(&mut face, &preset).expect("applied");
    assert_eq!(after.channels[&ExpressionChannel::BlinkLeft].value, before.channels[&ExpressionChannel::BlinkLeft].value);
    assert_eq!(face.calibration.channels[&ExpressionChannel::BlinkRight], ChannelCalibration::new(0.0, 1.0));
    assert_eq!(after.channels[&ExpressionChannel::MouthOpen].value, 0.5, "performance tracks survive");

    // A preset owning an uncalibrated channel is refused.
    let invalid = FacePreset {
        id: "bad".into(),
        owns: vec![ExpressionChannel::MouthSmile],
        calibration: BTreeMap::from([(ExpressionChannel::MouthSmile, ChannelCalibration::new(0.0, 1.0))]),
    };
    let mut broken = face.clone();
    broken.calibration.channels.remove(&ExpressionChannel::MouthSmile);
    assert!(apply_face_preset(&mut broken, &invalid).is_err());
}
