//! Expression channel resolution: manual performance overrides automatic
//! drivers, emotion layers preserve, attenuate or block automatic sources, and
//! calibrated limits refuse impossible combinations instead of truncating them.

use std::collections::BTreeMap;

use media_types::Error;

/// One semantic expression channel addressed by stable name, not mesh key order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ExpressionChannel {
    /// Left eyebrow/eyelid closure in `0..=1`.
    BlinkLeft,
    /// Right eyelid closure in `0..=1`.
    BlinkRight,
    /// Horizontal gaze in `-1..=1`.
    GazeX,
    /// Vertical gaze in `-1..=1`.
    GazeY,
    /// Mouth opening in `0..=1`.
    MouthOpen,
    /// Mouth smile in `0..=1`.
    MouthSmile,
}

impl ExpressionChannel {
    /// Canonical channel name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::BlinkLeft => "blink.left",
            Self::BlinkRight => "blink.right",
            Self::GazeX => "gaze.x",
            Self::GazeY => "gaze.y",
            Self::MouthOpen => "mouth.open",
            Self::MouthSmile => "mouth.smile",
        }
    }

    /// Parses a canonical channel name.
    ///
    /// # Errors
    /// Unknown channel names are refused as `invalid_input`.
    pub fn named(name: &str) -> Result<Self, Error> {
        match name {
            "blink.left" => Ok(Self::BlinkLeft),
            "blink.right" => Ok(Self::BlinkRight),
            "gaze.x" => Ok(Self::GazeX),
            "gaze.y" => Ok(Self::GazeY),
            "mouth.open" => Ok(Self::MouthOpen),
            "mouth.smile" => Ok(Self::MouthSmile),
            other => Err(Error::invalid_input(format!("unknown expression channel `{other}`")).with_context("channel", other.to_owned())),
        }
    }

    fn default_range(self) -> (f32, f32) {
        match self {
            Self::GazeX | Self::GazeY => (-1.0, 1.0),
            _ => (0.0, 1.0),
        }
    }
}

/// How one emotion layer treats one automatic source.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AutoPolicy {
    /// Keep the automatic contribution unchanged.
    Preserve,
    /// Attenuate it by the given weight in `0..=1`.
    Attenuate(f32),
    /// Block the automatic contribution completely.
    Block,
}

/// One emotion layer over a set of channels.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EmotionLayer {
    /// Per-channel policy; absent channels are preserved.
    pub policies: BTreeMap<ExpressionChannel, AutoPolicy>,
    /// The emotion's own calibrated contribution per channel.
    pub contribution: BTreeMap<ExpressionChannel, f32>,
}

/// Calibration state of one channel on one face.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChannelCalibration {
    /// Value at rest.
    pub neutral: f32,
    /// Value at the calibrated closed/terminal endpoint.
    pub endpoint: f32,
    /// Lower admissible bound; defaults to the neutral/endpoint range.
    pub min: f32,
    /// Upper admissible bound.
    pub max: f32,
}

impl ChannelCalibration {
    /// A calibrated channel from neutral to endpoint.
    #[must_use]
    pub fn new(neutral: f32, endpoint: f32) -> Self {
        Self { neutral, endpoint, min: neutral.min(endpoint), max: neutral.max(endpoint) }
    }
}

/// Calibration of one face; a missing channel refuses performance that uses it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExpressionCalibration {
    /// Channel calibrations keyed by semantic channel.
    pub channels: BTreeMap<ExpressionChannel, ChannelCalibration>,
    /// Jointly forbidden combinations per channel pair.
    pub forbidden: Vec<ForbiddenCombination>,
}

/// One jointly forbidden calibrated combination.
#[derive(Debug, Clone, PartialEq)]
pub struct ForbiddenCombination {
    /// First channel.
    pub a: ExpressionChannel,
    /// First channel value interval.
    pub a_range: (f32, f32),
    /// Second channel.
    pub b: ExpressionChannel,
    /// Second channel value interval.
    pub b_range: (f32, f32),
    /// Why the combination is forbidden.
    pub reason: String,
}

/// Source that produced one solved channel value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelSource {
    /// Explicit manual track, including an explicit zero.
    Manual,
    /// Calibrated automatic source combined with emotion layers.
    Auto,
    /// Emotion contribution alone.
    Emotion,
}

/// One resolved channel.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedChannel {
    /// Effective value.
    pub value: f32,
    /// Winning source.
    pub source: ChannelSource,
}

/// Everything needed to resolve one frame.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PerformanceInput {
    /// Explicit manual tracks; `Some(0.0)` is a real override.
    pub manual: BTreeMap<ExpressionChannel, f32>,
    /// Automatic drivers such as procedural blinking, gaze targets and lipsync.
    pub auto: BTreeMap<ExpressionChannel, f32>,
    /// Active emotion layers in application order.
    pub emotions: Vec<EmotionLayer>,
}

/// Resolved channels for one instant.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedExpressions {
    /// Effective channel values and their sources.
    pub channels: BTreeMap<ExpressionChannel, ResolvedChannel>,
}

/// Resolves one performance instant through calibrated channels.
///
/// Rules: explicit manual tracks win per channel (including explicit zero);
/// otherwise automatic sources are attenuated by the sum of active weights or
/// zeroed by any block; emotion additions join the calibrated result, and the
/// final value must fall inside every calibrated bound and joint allowed zone.
///
/// # Errors
/// Missing calibration, out-of-range manual or automatic input, or a forbidden
/// joint combination returns `invalid_input` with the channel/source context.
pub fn resolve_expressions(input: &PerformanceInput, calibration: &ExpressionCalibration) -> Result<ResolvedExpressions, Error> {
    let all_channels = [
        ExpressionChannel::BlinkLeft,
        ExpressionChannel::BlinkRight,
        ExpressionChannel::GazeX,
        ExpressionChannel::GazeY,
        ExpressionChannel::MouthOpen,
        ExpressionChannel::MouthSmile,
    ];
    let mut channels = BTreeMap::new();
    for channel in all_channels {
        let manual = input.manual.get(&channel).copied();
        let auto = input.auto.get(&channel).copied();
        let layer_contribution: f32 = input
            .emotions
            .iter()
            .filter(|_layer| input.manual.get(&channel).is_none())
            .map(|layer| layer.contribution.get(&channel).copied().unwrap_or(0.0))
            .sum();
        let uses_channel = manual.is_some() || auto.is_some() || layer_contribution != 0.0;
        let Some(cal) = calibration.channels.get(&channel) else {
            if uses_channel {
                return Err(Error::invalid_input(format!("channel `{}` has no calibration on this face", channel.name()))
                    .with_context("channel", channel.name()));
            }
            continue;
        };
        let (value, source) = if let Some(manual_value) = manual {
            validate_input(channel, "manual", manual_value)?;
            (manual_value, ChannelSource::Manual)
        }
        else {
            let mut auto_value = 0.0;
            if let Some(auto_value_raw) = auto {
                validate_input(channel, "auto", auto_value_raw)?;
                let block = input
                    .emotions
                    .iter()
                    .filter_map(|layer| layer.policies.get(&channel))
                    .any(|policy| matches!(policy, AutoPolicy::Block));
                if block {
                    auto_value = 0.0;
                }
                else {
                    let attenuation: f32 = input
                        .emotions
                        .iter()
                        .filter_map(|layer| match layer.policies.get(&channel) {
                            Some(AutoPolicy::Attenuate(weight)) => Some(*weight),
                            _ => None,
                        })
                        .sum();
                    auto_value = auto_value_raw * (1.0 - attenuation).max(0.0);
                }
            }
            let combined = auto_value + layer_contribution;
            let source = if auto.is_some() { ChannelSource::Auto } else { ChannelSource::Emotion };
            (combined, source)
        };
        if value < cal.min || value > cal.max {
            return Err(Error::invalid_input(format!(
                "channel `{}` resolved to {value}, outside its calibrated range [{}, {}] (source {})",
                channel.name(),
                cal.min,
                cal.max,
                match source {
                    ChannelSource::Manual => "manual",
                    ChannelSource::Auto => "auto",
                    ChannelSource::Emotion => "emotion",
                }
            ))
            .with_context("channel", channel.name())
            .with_context("source", source_name(source)));
        }
        channels.insert(channel, ResolvedChannel { value, source });
    }
    for forbidden in &calibration.forbidden {
        let a = channels.get(&forbidden.a).map(|entry| entry.value);
        let b = channels.get(&forbidden.b).map(|entry| entry.value);
        if let (Some(a), Some(b)) = (a, b)
            && a >= forbidden.a_range.0
            && a <= forbidden.a_range.1
            && b >= forbidden.b_range.0
            && b <= forbidden.b_range.1
        {
            return Err(Error::invalid_input(format!(
                "channels `{}` and `{}` enter a forbidden calibrated combination: {}",
                forbidden.a.name(),
                forbidden.b.name(),
                forbidden.reason
            ))
            .with_context("channel", forbidden.a.name())
            .with_context("other_channel", forbidden.b.name()));
        }
    }
    Ok(ResolvedExpressions { channels })
}

fn source_name(source: ChannelSource) -> &'static str {
    match source {
        ChannelSource::Manual => "manual",
        ChannelSource::Auto => "auto",
        ChannelSource::Emotion => "emotion",
    }
}

fn validate_input(channel: ExpressionChannel, source: &'static str, value: f32) -> Result<(), Error> {
    let (min, max) = channel.default_range();
    if !value.is_finite() || value < min || value > max {
        return Err(Error::invalid_input(format!(
            "channel `{}` {source} value {value} is outside [{min}, {max}]",
            channel.name()
        ))
        .with_context("channel", channel.name())
        .with_context("source", source));
    }
    Ok(())
}

/// The three separate layers of one author identity.
#[derive(Debug, Clone, PartialEq)]
pub struct FaceLayers {
    /// Neutral likeness parameters; outfit edits never touch this.
    pub neutral: BTreeMap<String, f32>,
    /// Expression calibration of the current face.
    pub calibration: ExpressionCalibration,
    /// Current performance channels; re-evaluated on identity edits.
    pub performance: PerformanceInput,
}

/// One calibrated local face preset.
#[derive(Debug, Clone, PartialEq)]
pub struct FacePreset {
    /// Preset id.
    pub id: String,
    /// Channels this preset owns; switching it resets only these.
    pub owns: Vec<ExpressionChannel>,
    /// Calibration replacement for the owned channels.
    pub calibration: BTreeMap<ExpressionChannel, ChannelCalibration>,
}

/// Applies one local preset to a face identity while keeping performance tracks.
///
/// Channels a new preset owns are reset; channels outside the preset stay
/// untouched. Current performance is re-evaluated under the new calibration.
///
/// # Errors
/// The preset must only declare channels already calibrated on the face.
pub fn apply_face_preset(face: &mut FaceLayers, preset: &FacePreset) -> Result<ResolvedExpressions, Error> {
    for channel in &preset.owns {
        if !face.calibration.channels.contains_key(channel) {
            return Err(Error::invalid_input(format!(
                "preset `{}` owns uncalibrated channel `{}`",
                preset.id,
                channel.name()
            ))
            .with_context("channel", channel.name()));
        }
    }
    for (channel, calibration) in &preset.calibration {
        face.calibration.channels.insert(*channel, *calibration);
    }
    resolve_expressions(&face.performance, &face.calibration)
}
