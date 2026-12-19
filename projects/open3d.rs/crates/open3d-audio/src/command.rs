//! Typed audio commands: the timeline clock, assets, tracks and clips.
//!
//! The command payloads stay native; the neutral `media-audio` kernel owns
//! sampling, mixing and the WAV container behind them.

pub use media_audio::AudioTrackKind;

/// One audio command in native Rust types.
#[derive(Clone, Debug, PartialEq)]
pub enum AudioCommand {
    /// Configures or updates the timeline audio clock and duration.
    ConfigureAudio {
        /// Frame-rate numerator.
        numerator: u32,
        /// Frame-rate denominator.
        denominator: u32,
        /// Project sample rate.
        sample_rate: u32,
        /// Project length in frames.
        duration_frames: u32,
    },
    /// Embeds a WAV asset in the timeline audio.
    AudioAssetAdd {
        /// Stable asset id.
        id: String,
        /// Fixed revision; defaults to 1.
        revision: Option<u32>,
        /// Media type; defaults to `audio/wav`.
        media_type: Option<String>,
        /// WAV file bytes as standard base64.
        data: String,
    },
    /// Removes an audio asset that no clip references.
    AudioAssetRemove {
        /// Asset id.
        id: String,
    },
    /// Adds an audio track.
    AudioTrackAdd {
        /// Stable track id.
        id: String,
        /// Display name.
        name: String,
        /// Use label: dialogue, sfx, ambience or music.
        kind: String,
        /// Track gain, 0..=4; defaults to 1.
        gain: Option<f32>,
        /// Persistent mute; defaults to false.
        muted: Option<bool>,
    },
    /// Updates a track's name, gain or persistent mute.
    AudioTrackUpdate {
        /// Track id.
        id: String,
        /// New display name.
        name: Option<String>,
        /// New gain, 0..=4.
        gain: Option<f32>,
        /// New persistent mute.
        muted: Option<bool>,
    },
    /// Removes an audio track together with its clips.
    AudioTrackRemove {
        /// Track id.
        id: String,
    },
    /// Adds a clip to an audio track.
    AudioClipAdd {
        /// Track id.
        track: String,
        /// Clip id, unique across the timeline.
        id: String,
        /// Referenced asset id.
        asset: String,
        /// Project start frame.
        start_frame: u32,
        /// First source sample included.
        source_in: usize,
        /// First source sample after the clip.
        source_out: usize,
        /// Clip gain, 0..=4; defaults to 1.
        gain: Option<f32>,
        /// Fade-in length in output samples; defaults to 0.
        fade_in: Option<u32>,
        /// Fade-out length in output samples; defaults to 0.
        fade_out: Option<u32>,
        /// Locked clips keep their project frame across pauses; defaults to false.
        locked: Option<bool>,
    },
    /// Updates a clip's gain, fades or lock.
    AudioClipUpdate {
        /// Track id.
        track: String,
        /// Clip id.
        clip: String,
        /// New gain, 0..=4.
        gain: Option<f32>,
        /// New fade-in length.
        fade_in: Option<u32>,
        /// New fade-out length.
        fade_out: Option<u32>,
        /// New lock state.
        locked: Option<bool>,
    },
    /// Moves an unlocked clip to another project frame.
    AudioClipMove {
        /// Track id.
        track: String,
        /// Clip id.
        clip: String,
        /// New project start frame.
        start_frame: u32,
    },
    /// Trims or moves a clip non-destructively; locked clips are refused.
    AudioClipTrim {
        /// Track id.
        track: String,
        /// Clip id.
        clip: String,
        /// Optional new project start frame.
        start_frame: Option<u32>,
        /// Optional new first source sample.
        source_in: Option<usize>,
        /// Optional new source end sample.
        source_out: Option<usize>,
    },
    /// Splits an unlocked clip into two halves at a project frame.
    AudioClipSplit {
        /// Track id.
        track: String,
        /// Clip id.
        clip: String,
        /// Project frame where the right half starts.
        at_frame: u32,
        /// Id for the new right-hand clip.
        new_clip: String,
    },
    /// Removes a clip from a track.
    AudioClipRemove {
        /// Track id.
        track: String,
        /// Clip id.
        clip: String,
    },
    /// Inserts a silent pause; unlocked clips at or after the frame move later.
    AudioInsertFrames {
        /// Frame before which the pause is inserted.
        at_frame: u32,
        /// Frame count of the pause.
        frames: u32,
    },
}

/// The timeline audio clock was configured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioConfigureResult {
    /// Frame-rate numerator.
    pub numerator: u32,
    /// Frame-rate denominator.
    pub denominator: u32,
    /// Project sample rate.
    pub sample_rate: u32,
    /// Project length in frames.
    pub duration_frames: u32,
    /// Total project samples under the absolute endpoint rule.
    pub total_samples: usize,
}

/// One audio asset was embedded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioAssetAddResult {
    /// Stable asset id.
    pub id: String,
    /// Fixed revision.
    pub revision: u32,
    /// Stored byte count.
    pub bytes: usize,
    /// Source sample rate declared by the WAV.
    pub sample_rate: u32,
    /// Source frames stored in the WAV.
    pub frames: usize,
    /// Content digest of the stored bytes.
    pub digest: String,
    /// Assets on the timeline now.
    pub assets: usize,
}

/// One audio asset was removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioAssetRemoveResult {
    /// Removed asset id.
    pub removed: String,
    /// Assets on the timeline now.
    pub assets: usize,
}

/// One audio track after an edit.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioTrackResult {
    /// Stable track id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Use label.
    pub track_kind: AudioTrackKind,
    /// Track gain.
    pub gain: f32,
    /// Persistent mute.
    pub muted: bool,
    /// Clips on the track now.
    pub clips: usize,
}

/// One audio track was removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioTrackRemoveResult {
    /// Removed track id.
    pub removed: String,
    /// Tracks on the timeline now.
    pub tracks: usize,
}

/// One audio clip after an edit.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioClipResult {
    /// Track the clip belongs to.
    pub track: String,
    /// Stable clip id.
    pub id: String,
    /// Referenced asset id.
    pub asset: String,
    /// Project start frame.
    pub start_frame: u32,
    /// Absolute project sample where the clip starts.
    pub start_sample: usize,
    /// First source sample included.
    pub source_in: usize,
    /// First source sample after the clip.
    pub source_out: usize,
    /// Clip gain.
    pub gain: f32,
    /// Fade-in length in output samples.
    pub fade_in: u32,
    /// Fade-out length in output samples.
    pub fade_out: u32,
    /// Whether the clip position is locked across pauses.
    pub locked: bool,
}

/// One audio clip was split into two halves.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioClipSplitResult {
    /// Track the halves belong to.
    pub track: String,
    /// Left half, keeping the original id and fade-in.
    pub left: AudioClipResult,
    /// Right half, keeping the original fade-out.
    pub right: AudioClipResult,
}

/// One audio clip was removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioClipRemoveResult {
    /// Track the clip belonged to.
    pub track: String,
    /// Removed clip id.
    pub removed: String,
    /// Clips left on the track.
    pub clips: usize,
}

/// A silent pause was inserted into the project frames.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioInsertFramesResult {
    /// Project length after the pause.
    pub duration_frames: u32,
    /// Total project samples after the pause.
    pub total_samples: usize,
    /// Unlocked clips moved later by the pause.
    pub moved: usize,
    /// Locked `track/clip` ids at or after the pause point whose frames stayed put.
    pub locked_clips: Vec<String>,
}

/// The typed answer of one audio command.
#[derive(Clone, Debug, PartialEq)]
pub enum AudioResult {
    /// The audio timeline clock was configured.
    ConfigureAudio(AudioConfigureResult),
    /// An audio asset was embedded.
    AudioAssetAdd(AudioAssetAddResult),
    /// An audio asset was removed.
    AudioAssetRemove(AudioAssetRemoveResult),
    /// An audio track was added.
    AudioTrackAdd(AudioTrackResult),
    /// An audio track was updated.
    AudioTrackUpdate(AudioTrackResult),
    /// An audio track was removed.
    AudioTrackRemove(AudioTrackRemoveResult),
    /// An audio clip was added.
    AudioClipAdd(AudioClipResult),
    /// An audio clip was updated.
    AudioClipUpdate(AudioClipResult),
    /// An audio clip was moved.
    AudioClipMove(AudioClipResult),
    /// An audio clip was trimmed.
    AudioClipTrim(AudioClipResult),
    /// An audio clip was split.
    AudioClipSplit(AudioClipSplitResult),
    /// An audio clip was removed.
    AudioClipRemove(AudioClipRemoveResult),
    /// A silent pause was inserted into the timeline frames.
    AudioInsertFrames(AudioInsertFramesResult),
}
