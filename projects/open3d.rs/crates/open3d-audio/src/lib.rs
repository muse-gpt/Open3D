//! 时间轴音轨的作者操作、状态查询、混音与导出。
//!
//! 文档里的音轨记录只存数据与结构校验；取样、重采样、混音与 WAV 封装全部
//! 交给 Boost 的 `media.audio::timeline`。本模块把两者接起来，并负责命令行
//! 级别的完整校验（资产可解码、源区间落在资产内、切分点不产生空半段）。
//!
//! 命令结果里的 `start_sample` 按有理时间基的绝对端点舍入给出，宿主据此核对
//! 样本位置而不必在 TypeScript 再算一遍。

#![deny(missing_docs)]

pub mod command;

use media_audio::timeline::{
    AudioAsset as KernelAsset, AudioClip as KernelClip, AudioTimeline as KernelTimeline, AudioTrack as KernelTrack,
    AudioTrackKind as KernelKind, TimelineMixOptions, sample_at_frame, scale_samples,
};
use media_mesh::{
    AudioAssetRecord, AudioClipRecord, AudioTimeBaseRecord, AudioTimelineRecord, AudioTrackKind as DocKind,
    AudioTrackRecord, MeshDocument,
};
use media_types::{Error, TimeBase};

use crate::command::{
    AudioAssetAddResult, AudioAssetRemoveResult, AudioClipRemoveResult, AudioClipResult, AudioClipSplitResult,
    AudioConfigureResult, AudioInsertFramesResult, AudioTrackRemoveResult, AudioTrackResult,
};
use open3d_document::decode_document;

/// 音频资产的状态：源率、帧数与内容摘要，不含文件字节。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioAssetState {
    /// Stable asset id.
    pub id: String,
    /// Fixed revision.
    pub revision: u32,
    /// Media type stored in the document.
    pub media_type: String,
    /// Stored byte count.
    pub bytes: usize,
    /// FNV-1a digest of the stored bytes.
    pub digest: String,
    /// Sample rate declared by the WAV payload.
    pub sample_rate: u32,
    /// Source frames stored in the WAV payload.
    pub frames: usize,
}

/// 一条音轨及其片段的当前状态。
#[derive(Clone, Debug, PartialEq)]
pub struct AudioTrackState {
    /// Stable track id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Use label.
    pub track_kind: KernelKind,
    /// Track gain.
    pub gain: f32,
    /// Persistent mute.
    pub muted: bool,
    /// Clips on the track, in declaration order.
    pub clips: Vec<AudioClipResult>,
}

/// 整条音轨时间轴的状态。
#[derive(Clone, Debug, PartialEq)]
pub struct AudioState {
    /// Project frame-rate numerator.
    pub numerator: u32,
    /// Project frame-rate denominator.
    pub denominator: u32,
    /// Project sample rate.
    pub sample_rate: u32,
    /// Project length in frames.
    pub duration_frames: u32,
    /// Total project samples under the absolute endpoint rule.
    pub total_samples: usize,
    /// Embedded assets.
    pub assets: Vec<AudioAssetState>,
    /// Tracks in declaration order.
    pub tracks: Vec<AudioTrackState>,
}

/// One mix request: frame window and temporary monitoring state.
#[derive(Clone, Debug, Default)]
pub struct AudioMixRequest {
    /// First project frame; defaults to the timeline start.
    pub start_frame: Option<u32>,
    /// Frame after the last included frame; defaults to the timeline end.
    pub end_frame: Option<u32>,
    /// Temporary monitor gain, 0..=4; defaults to 1.
    pub monitor_gain: Option<f32>,
    /// Temporary solo track ids; empty listens to every unmuted track.
    pub solo_tracks: Vec<String>,
}

/// Interleaved stereo samples for one mixed window.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioMixResult {
    /// Project sample rate.
    pub sample_rate: u32,
    /// Absolute first sample of the window.
    pub start_sample: usize,
    /// Absolute sample after the window.
    pub end_sample: usize,
    /// Channel count, always two.
    pub channels: u16,
    /// Interleaved stereo samples.
    pub samples: Vec<f32>,
}

fn time_base(record: &AudioTimelineRecord) -> Result<TimeBase, Error> {
    TimeBase::rational(record.time_base.numerator, record.time_base.denominator)
        .ok_or_else(|| Error::invalid_input("audio timeline time base must be positive"))
}

fn doc_kind_to_kernel(kind: DocKind) -> KernelKind {
    match kind {
        DocKind::Dialogue => KernelKind::Dialogue,
        DocKind::Sfx => KernelKind::Sfx,
        DocKind::Ambience => KernelKind::Ambience,
        DocKind::Music => KernelKind::Music,
    }
}

fn doc_kind_from_kernel(kind: KernelKind) -> DocKind {
    match kind {
        KernelKind::Dialogue => DocKind::Dialogue,
        KernelKind::Sfx => DocKind::Sfx,
        KernelKind::Ambience => DocKind::Ambience,
        KernelKind::Music => DocKind::Music,
    }
}

/// 把文档音轨转换成中立混音时间轴。
pub(crate) fn kernel_timeline(record: &AudioTimelineRecord) -> Result<KernelTimeline, Error> {
    record.validate()?;
    Ok(KernelTimeline {
        time_base: time_base(record)?,
        sample_rate: record.sample_rate,
        duration_frames: record.duration_frames,
        assets: record
            .assets
            .iter()
            .map(|asset| KernelAsset { id: asset.id.clone(), revision: asset.revision, bytes: asset.bytes.clone() })
            .collect(),
        tracks: record
            .tracks
            .iter()
            .map(|track| KernelTrack {
                id: track.id.clone(),
                name: track.name.clone(),
                kind: doc_kind_to_kernel(track.kind),
                gain: track.gain,
                muted: track.muted,
                clips: track
                    .clips
                    .iter()
                    .map(|clip| KernelClip {
                        id: clip.id.clone(),
                        asset: clip.asset.clone(),
                        start_frame: clip.start_frame,
                        source_in: clip.source_in,
                        source_out: clip.source_out,
                        gain: clip.gain,
                        fade_in: clip.fade_in,
                        fade_out: clip.fade_out,
                        locked: clip.locked,
                    })
                    .collect(),
            })
            .collect(),
    })
}

fn require_audio(document: &MeshDocument) -> Result<AudioTimelineRecord, Error> {
    document
        .audio()
        .cloned()
        .ok_or_else(|| Error::invalid_input("the document has no audio timeline"))
}

fn find_track(record: &AudioTimelineRecord, track: &str) -> Result<usize, Error> {
    record
        .tracks
        .iter()
        .position(|entry| entry.id == track)
        .ok_or_else(|| Error::invalid_input(format!("audio track `{track}` does not exist")))
}

fn find_clip(record: &AudioTimelineRecord, track: &str, clip: &str) -> Result<(usize, usize), Error> {
    let track_index = find_track(record, track)?;
    let clip_index = record.tracks[track_index]
        .clips
        .iter()
        .position(|entry| entry.id == clip)
        .ok_or_else(|| Error::invalid_input(format!("audio track `{track}` clip `{clip}` does not exist")))?;
    Ok((track_index, clip_index))
}

fn decode_asset_record(asset: &AudioAssetRecord) -> Result<media_audio::DecodedAsset, Error> {
    KernelAsset { id: asset.id.clone(), revision: asset.revision, bytes: asset.bytes.clone() }.decode()
}

fn clip_result(record: &AudioTimelineRecord, track: &str, clip: &AudioClipRecord) -> Result<AudioClipResult, Error> {
    let base = time_base(record)?;
    Ok(AudioClipResult {
        track: track.to_owned(),
        id: clip.id.clone(),
        asset: clip.asset.clone(),
        start_frame: clip.start_frame,
        start_sample: sample_at_frame(base, record.sample_rate, clip.start_frame)?,
        source_in: clip.source_in,
        source_out: clip.source_out,
        gain: clip.gain,
        fade_in: clip.fade_in,
        fade_out: clip.fade_out,
        locked: clip.locked,
    })
}

fn track_result(track: &AudioTrackRecord) -> AudioTrackResult {
    AudioTrackResult {
        id: track.id.clone(),
        name: track.name.clone(),
        track_kind: doc_kind_to_kernel(track.kind),
        gain: track.gain,
        muted: track.muted,
        clips: track.clips.len(),
    }
}

pub(crate) fn configure_audio(
    document: &mut MeshDocument,
    numerator: u32,
    denominator: u32,
    sample_rate: u32,
    duration_frames: u32,
) -> Result<AudioConfigureResult, Error> {
    let mut record = match document.audio() {
        Some(existing) => existing.clone(),
        None => AudioTimelineRecord {
            time_base: AudioTimeBaseRecord { numerator, denominator },
            sample_rate,
            duration_frames,
            assets: Vec::new(),
            tracks: Vec::new(),
        },
    };
    record.time_base = AudioTimeBaseRecord { numerator, denominator };
    record.sample_rate = sample_rate;
    record.duration_frames = duration_frames;
    let base = time_base(&record)?;
    let total_samples = sample_at_frame(base, sample_rate, duration_frames)?;
    document.set_audio(Some(record))?;
    Ok(AudioConfigureResult { numerator, denominator, sample_rate, duration_frames, total_samples })
}

pub(crate) fn audio_asset_add(
    document: &mut MeshDocument,
    id: String,
    revision: Option<u32>,
    media_type: Option<String>,
    data: &str,
) -> Result<AudioAssetAddResult, Error> {
    let bytes = media_mesh::base64::decode(data)
        .map_err(|error| Error::invalid_input(format!("audio asset `{id}` bytes: {error}")))?;
    let revision = revision.unwrap_or(1);
    let media_type = media_type.unwrap_or_else(|| "audio/wav".to_owned());
    let decoded = KernelAsset { id: id.clone(), revision, bytes: bytes.clone() }.decode()?;
    let digest = media_types::digest(&bytes);
    let byte_count = bytes.len();
    let mut record = require_audio(document)?;
    record.assets.push(AudioAssetRecord { id: id.clone(), revision, media_type, bytes });
    let assets = record.assets.len();
    document.set_audio(Some(record))?;
    Ok(AudioAssetAddResult {
        id,
        revision,
        bytes: byte_count,
        sample_rate: decoded.sample_rate,
        frames: decoded.frames.len(),
        digest,
        assets,
    })
}

pub(crate) fn audio_asset_remove(document: &mut MeshDocument, id: String) -> Result<AudioAssetRemoveResult, Error> {
    let mut record = require_audio(document)?;
    let index = record
        .assets
        .iter()
        .position(|asset| asset.id == id)
        .ok_or_else(|| Error::invalid_input(format!("audio asset `{id}` does not exist")))?;
    for track in &record.tracks {
        for clip in &track.clips {
            if clip.asset == id {
                return Err(Error::invalid_input(format!(
                    "audio asset `{id}` is still used by track `{}` clip `{}`",
                    track.id, clip.id
                )));
            }
        }
    }
    record.assets.remove(index);
    let assets = record.assets.len();
    document.set_audio(Some(record))?;
    Ok(AudioAssetRemoveResult { removed: id, assets })
}

pub(crate) fn audio_track_add(
    document: &mut MeshDocument,
    id: String,
    name: String,
    kind: String,
    gain: Option<f32>,
    muted: Option<bool>,
) -> Result<AudioTrackResult, Error> {
    let kind = KernelKind::parse(&kind)?;
    let mut record = require_audio(document)?;
    let track = AudioTrackRecord {
        id,
        name,
        kind: doc_kind_from_kernel(kind),
        gain: gain.unwrap_or(1.0),
        muted: muted.unwrap_or(false),
        clips: Vec::new(),
    };
    let result = track_result(&track);
    record.tracks.push(track);
    document.set_audio(Some(record))?;
    Ok(result)
}

pub(crate) fn audio_track_update(
    document: &mut MeshDocument,
    id: String,
    name: Option<String>,
    gain: Option<f32>,
    muted: Option<bool>,
) -> Result<AudioTrackResult, Error> {
    let mut record = require_audio(document)?;
    let index = find_track(&record, &id)?;
    let track = &mut record.tracks[index];
    if let Some(name) = name {
        track.name = name;
    }
    if let Some(gain) = gain {
        track.gain = gain;
    }
    if let Some(muted) = muted {
        track.muted = muted;
    }
    let result = track_result(track);
    document.set_audio(Some(record))?;
    Ok(result)
}

pub(crate) fn audio_track_remove(document: &mut MeshDocument, id: String) -> Result<AudioTrackRemoveResult, Error> {
    let mut record = require_audio(document)?;
    let index = find_track(&record, &id)?;
    record.tracks.remove(index);
    let tracks = record.tracks.len();
    document.set_audio(Some(record))?;
    Ok(AudioTrackRemoveResult { removed: id, tracks })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn audio_clip_add(
    document: &mut MeshDocument,
    track: String,
    id: String,
    asset: String,
    start_frame: u32,
    source_in: usize,
    source_out: usize,
    gain: Option<f32>,
    fade_in: Option<u32>,
    fade_out: Option<u32>,
    locked: Option<bool>,
) -> Result<AudioClipResult, Error> {
    let mut record = require_audio(document)?;
    let track_index = find_track(&record, &track)?;
    if source_in >= source_out {
        return Err(Error::invalid_input(format!(
            "audio track `{track}` clip `{id}` source range {source_in}..{source_out} must be non-empty and increasing"
        )));
    }
    let frames = record
        .assets
        .iter()
        .find(|entry| entry.id == asset)
        .ok_or_else(|| Error::invalid_input(format!("audio track `{track}` clip `{id}` references missing asset `{asset}`")))
        .and_then(|entry| decode_asset_record(entry))
        .map(|decoded| decoded.frames.len())
        .map_err(|error| Error::invalid_input(format!("audio track `{track}` clip `{id}` cannot use asset `{asset}`: {}", error.message)))?;
    if source_out > frames {
        return Err(Error::invalid_input(format!(
            "audio track `{track}` clip `{id}` source range {source_in}..{source_out} exceeds asset `{asset}` with {frames} frames"
        )));
    }
    let clip = AudioClipRecord {
        id,
        asset,
        start_frame,
        source_in,
        source_out,
        gain: gain.unwrap_or(1.0),
        fade_in: fade_in.unwrap_or(0),
        fade_out: fade_out.unwrap_or(0),
        locked: locked.unwrap_or(false),
    };
    let result = clip_result(&record, &track, &clip)?;
    record.tracks[track_index].clips.push(clip);
    document.set_audio(Some(record))?;
    Ok(result)
}

pub(crate) fn audio_clip_update(
    document: &mut MeshDocument,
    track: String,
    clip: String,
    gain: Option<f32>,
    fade_in: Option<u32>,
    fade_out: Option<u32>,
    locked: Option<bool>,
) -> Result<AudioClipResult, Error> {
    let mut record = require_audio(document)?;
    let (track_index, clip_index) = find_clip(&record, &track, &clip)?;
    {
        let entry = &mut record.tracks[track_index].clips[clip_index];
        if let Some(gain) = gain {
            entry.gain = gain;
        }
        if let Some(fade_in) = fade_in {
            entry.fade_in = fade_in;
        }
        if let Some(fade_out) = fade_out {
            entry.fade_out = fade_out;
        }
        if let Some(locked) = locked {
            entry.locked = locked;
        }
    }
    let result = clip_result(&record, &track, &record.tracks[track_index].clips[clip_index])?;
    document.set_audio(Some(record))?;
    Ok(result)
}

pub(crate) fn audio_clip_move(
    document: &mut MeshDocument,
    track: String,
    clip: String,
    start_frame: u32,
) -> Result<AudioClipResult, Error> {
    let mut record = require_audio(document)?;
    let (track_index, clip_index) = find_clip(&record, &track, &clip)?;
    if record.tracks[track_index].clips[clip_index].locked {
        return Err(Error::invalid_input(format!("audio track `{track}` clip `{clip}` is locked")));
    }
    record.tracks[track_index].clips[clip_index].start_frame = start_frame;
    let entry = &record.tracks[track_index].clips[clip_index];
    let result = clip_result(&record, &track, entry)?;
    document.set_audio(Some(record))?;
    Ok(result)
}

pub(crate) fn audio_clip_trim(
    document: &mut MeshDocument,
    track: String,
    clip: String,
    start_frame: Option<u32>,
    source_in: Option<usize>,
    source_out: Option<usize>,
) -> Result<AudioClipResult, Error> {
    let mut record = require_audio(document)?;
    let (track_index, clip_index) = find_clip(&record, &track, &clip)?;
    if record.tracks[track_index].clips[clip_index].locked {
        return Err(Error::invalid_input(format!("audio track `{track}` clip `{clip}` is locked")));
    }
    let new_in = source_in.unwrap_or(record.tracks[track_index].clips[clip_index].source_in);
    let new_out = source_out.unwrap_or(record.tracks[track_index].clips[clip_index].source_out);
    if new_in >= new_out {
        return Err(Error::invalid_input(format!(
            "audio track `{track}` clip `{clip}` source range {new_in}..{new_out} must be non-empty and increasing"
        )));
    }
    let asset_id = record.tracks[track_index].clips[clip_index].asset.clone();
    let asset = record
        .assets
        .iter()
        .find(|entry| entry.id == asset_id)
        .ok_or_else(|| Error::invalid_input(format!("audio track `{track}` clip `{clip}` references missing asset `{asset_id}`")))?;
    let frames = decode_asset_record(asset)
        .map(|decoded| decoded.frames.len())
        .map_err(|error| Error::invalid_input(format!("audio track `{track}` clip `{clip}` cannot use asset `{asset_id}`: {}", error.message)))?;
    if new_out > frames {
        return Err(Error::invalid_input(format!(
            "audio track `{track}` clip `{clip}` source range {new_in}..{new_out} exceeds asset `{asset_id}` with {frames} frames"
        )));
    }
    {
        let entry = &mut record.tracks[track_index].clips[clip_index];
        entry.source_in = new_in;
        entry.source_out = new_out;
        if let Some(start_frame) = start_frame {
            entry.start_frame = start_frame;
        }
    }
    let result = clip_result(&record, &track, &record.tracks[track_index].clips[clip_index])?;
    document.set_audio(Some(record))?;
    Ok(result)
}

pub(crate) fn audio_clip_split(
    document: &mut MeshDocument,
    track: String,
    clip: String,
    at_frame: u32,
    new_clip: String,
) -> Result<AudioClipSplitResult, Error> {
    let mut record = require_audio(document)?;
    let (track_index, clip_index) = find_clip(&record, &track, &clip)?;
    let original = record.tracks[track_index].clips[clip_index].clone();
    if original.locked {
        return Err(Error::invalid_input(format!("audio track `{track}` clip `{clip}` is locked")));
    }
    if new_clip.trim().is_empty() {
        return Err(Error::invalid_input("a split clip needs a new clip id"));
    }
    if record.tracks.iter().flat_map(|entry| entry.clips.iter()).any(|entry| entry.id == new_clip) {
        return Err(Error::invalid_input(format!("audio clip id `{new_clip}` already exists")));
    }
    if at_frame <= original.start_frame {
        return Err(Error::invalid_input(format!(
            "audio track `{track}` clip `{clip}` cannot split at frame {at_frame} at or before its start frame {}",
            original.start_frame
        )));
    }
    let base = time_base(&record)?;
    let asset = record
        .assets
        .iter()
        .find(|entry| entry.id == original.asset)
        .ok_or_else(|| Error::invalid_input(format!("audio track `{track}` clip `{clip}` references missing asset `{}`", original.asset)))?;
    let decoded = decode_asset_record(asset)
        .map_err(|error| Error::invalid_input(format!("audio track `{track}` clip `{clip}` cannot use asset `{}`: {}", original.asset, error.message)))?;
    let clip_start = sample_at_frame(base, record.sample_rate, original.start_frame)?;
    let split_sample = sample_at_frame(base, record.sample_rate, at_frame)?;
    let out_in = scale_samples(original.source_in, decoded.sample_rate, record.sample_rate)?;
    let out_out = scale_samples(original.source_out, decoded.sample_rate, record.sample_rate)?.min(decoded.frames.len());
    let clip_len = out_out.saturating_sub(out_in);
    if split_sample <= clip_start || split_sample >= clip_start.saturating_add(clip_len) {
        return Err(Error::invalid_input(format!(
            "audio track `{track}` clip `{clip}` cannot split at frame {at_frame}: place it strictly inside the clip"
        )));
    }
    let delta_source = scale_samples(split_sample - clip_start, record.sample_rate, decoded.sample_rate)?;
    let split_source = original.source_in.saturating_add(delta_source);
    if split_source <= original.source_in || split_source >= original.source_out {
        return Err(Error::invalid_input(format!(
            "audio track `{track}` clip `{clip}` split at frame {at_frame} leaves an empty half"
        )));
    }
    let left_record = AudioClipRecord { source_out: split_source, fade_out: 0, ..original.clone() };
    let right_record = AudioClipRecord {
        id: new_clip,
        start_frame: at_frame,
        source_in: split_source,
        fade_in: 0,
        ..original.clone()
    };
    let left = clip_result(&record, &track, &left_record)?;
    let right = clip_result(&record, &track, &right_record)?;
    record.tracks[track_index].clips[clip_index] = left_record;
    record.tracks[track_index].clips.insert(clip_index + 1, right_record);
    document.set_audio(Some(record))?;
    Ok(AudioClipSplitResult { track, left, right })
}

pub(crate) fn audio_clip_remove(document: &mut MeshDocument, track: String, clip: String) -> Result<AudioClipRemoveResult, Error> {
    let mut record = require_audio(document)?;
    let (track_index, clip_index) = find_clip(&record, &track, &clip)?;
    record.tracks[track_index].clips.remove(clip_index);
    let clips = record.tracks[track_index].clips.len();
    document.set_audio(Some(record))?;
    Ok(AudioClipRemoveResult { track, removed: clip, clips })
}

pub(crate) fn audio_insert_frames(
    document: &mut MeshDocument,
    at_frame: u32,
    frames: u32,
) -> Result<AudioInsertFramesResult, Error> {
    let mut record = require_audio(document)?;
    let moved = record
        .tracks
        .iter()
        .flat_map(|track| track.clips.iter())
        .filter(|clip| !clip.locked && clip.start_frame >= at_frame)
        .count();
    let locked_clips: Vec<String> = record
        .tracks
        .iter()
        .flat_map(|track| track.clips.iter().map(move |clip| (track.id.as_str(), clip)))
        .filter(|(_, clip)| clip.locked && clip.start_frame >= at_frame)
        .map(|(track, clip)| format!("{track}/{}", clip.id))
        .collect();
    record.insert_frames(at_frame, frames)?;
    let duration_frames = record.duration_frames;
    let base = time_base(&record)?;
    let total_samples = sample_at_frame(base, record.sample_rate, duration_frames)?;
    document.set_audio(Some(record))?;
    Ok(AudioInsertFramesResult { duration_frames, total_samples, moved, locked_clips })
}

/// 读取文档的音轨状态；没有配置音轨时返回 `None`。
///
/// # Errors
/// 文档非法、资产无法解码或时间基损坏时返回 `invalid_input`。
pub fn audio_state_typed(document: &str) -> Result<Option<AudioState>, Error> {
    let document = decode_document(document)?;
    let Some(record) = document.audio() else {
        return Ok(None);
    };
    record.validate()?;
    let base = time_base(record)?;
    let total_samples = sample_at_frame(base, record.sample_rate, record.duration_frames)?;
    let mut assets = Vec::with_capacity(record.assets.len());
    for asset in &record.assets {
        let decoded = decode_asset_record(asset)
            .map_err(|error| Error::invalid_input(format!("audio asset `{}`: {}", asset.id, error.message)))?;
        assets.push(AudioAssetState {
            id: asset.id.clone(),
            revision: asset.revision,
            media_type: asset.media_type.clone(),
            bytes: asset.bytes.len(),
            digest: media_types::digest(&asset.bytes),
            sample_rate: decoded.sample_rate,
            frames: decoded.frames.len(),
        });
    }
    let mut tracks = Vec::with_capacity(record.tracks.len());
    for track in &record.tracks {
        let mut clips = Vec::with_capacity(track.clips.len());
        for clip in &track.clips {
            clips.push(clip_result(record, &track.id, clip)?);
        }
        tracks.push(AudioTrackState {
            id: track.id.clone(),
            name: track.name.clone(),
            track_kind: doc_kind_to_kernel(track.kind),
            gain: track.gain,
            muted: track.muted,
            clips,
        });
    }
    Ok(Some(AudioState {
        numerator: record.time_base.numerator,
        denominator: record.time_base.denominator,
        sample_rate: record.sample_rate,
        duration_frames: record.duration_frames,
        total_samples,
        assets,
        tracks,
    }))
}

/// 混出一段工程的立体声样本；缺省混完整条时间轴。
///
/// # Errors
/// 文档没有配置音轨、帧区间越界、资产缺失或无法解码，或监听参数越界时返回
/// `invalid_input`。
pub fn mix_audio_typed(document: &str, request: &AudioMixRequest) -> Result<AudioMixResult, Error> {
    let document = decode_document(document)?;
    let record = document.audio().ok_or_else(|| Error::invalid_input("the document has no audio timeline"))?;
    let timeline = kernel_timeline(record)?;
    let options = TimelineMixOptions {
        monitor_gain: request.monitor_gain.unwrap_or(1.0),
        solo_tracks: request.solo_tracks.clone(),
    };
    let start_frame = request.start_frame.unwrap_or(0);
    let end_frame = request.end_frame.unwrap_or(record.duration_frames);
    let samples = timeline.render_frames(start_frame, end_frame, &options)?;
    Ok(AudioMixResult {
        sample_rate: timeline.sample_rate,
        start_sample: timeline.sample_at_frame(start_frame)?,
        end_sample: timeline.sample_at_frame(end_frame)?,
        channels: 2,
        samples,
    })
}

/// 以持久静音、增益与淡变导出交织立体声 PCM16 WAV 字节。
///
/// # Errors
/// 文档没有配置音轨、资产缺失或无法解码时返回 `invalid_input`。
pub fn export_audio_wav_typed(document: &str) -> Result<Vec<u8>, Error> {
    let document = decode_document(document)?;
    let record = document.audio().ok_or_else(|| Error::invalid_input("the document has no audio timeline"))?;
    kernel_timeline(record)?.export_wav()
}

/// 计算一个嵌入资产的波形峰值摘要。
///
/// # Errors
/// 文档没有配置音轨、资产不存在、资产无法解码或分箱数为 0 时返回
/// `invalid_input`。
pub fn audio_waveform_typed(document: &str, asset: &str, bins: usize) -> Result<media_audio::AudioWaveform, Error> {
    let document = decode_document(document)?;
    let record = document.audio().ok_or_else(|| Error::invalid_input("the document has no audio timeline"))?;
    let entry = record
        .assets
        .iter()
        .find(|entry| entry.id == asset)
        .ok_or_else(|| Error::invalid_input(format!("audio asset `{asset}` does not exist")))?;
    KernelAsset { id: entry.id.clone(), revision: entry.revision, bytes: entry.bytes.clone() }.waveform(bins)
}
use crate::command::{AudioCommand, AudioResult};

/// One typed audio command of a batch, executed against a private document copy.
///
/// # Errors
/// Domain refusals pass through with the command's own code and context.
pub fn run_audio(document: &mut MeshDocument, command: &AudioCommand) -> Result<AudioResult, Error> {
    match command {
        AudioCommand::ConfigureAudio { numerator, denominator, sample_rate, duration_frames } => {
            let result =
                configure_audio(document, *numerator, *denominator, *sample_rate, *duration_frames)?;
            Ok(AudioResult::ConfigureAudio(result))
        }
        AudioCommand::AudioAssetAdd { id, revision, media_type, data } => {
            let result = audio_asset_add(document, id.clone(), *revision, media_type.clone(), data)?;
            Ok(AudioResult::AudioAssetAdd(result))
        }
        AudioCommand::AudioAssetRemove { id } => {
            Ok(AudioResult::AudioAssetRemove(audio_asset_remove(document, id.clone())?))
        }
        AudioCommand::AudioTrackAdd { id, name, kind, gain, muted } => {
            let result = audio_track_add(document, id.clone(), name.clone(), kind.clone(), *gain, *muted)?;
            Ok(AudioResult::AudioTrackAdd(result))
        }
        AudioCommand::AudioTrackUpdate { id, name, gain, muted } => {
            let result = audio_track_update(document, id.clone(), name.clone(), *gain, *muted)?;
            Ok(AudioResult::AudioTrackUpdate(result))
        }
        AudioCommand::AudioTrackRemove { id } => {
            Ok(AudioResult::AudioTrackRemove(audio_track_remove(document, id.clone())?))
        }
        AudioCommand::AudioClipAdd {
            track,
            id,
            asset,
            start_frame,
            source_in,
            source_out,
            gain,
            fade_in,
            fade_out,
            locked,
        } => {
            let result = audio_clip_add(
                document,
                track.clone(),
                id.clone(),
                asset.clone(),
                *start_frame,
                *source_in,
                *source_out,
                *gain,
                *fade_in,
                *fade_out,
                *locked,
            )?;
            Ok(AudioResult::AudioClipAdd(result))
        }
        AudioCommand::AudioClipUpdate { track, clip, gain, fade_in, fade_out, locked } => {
            let result =
                audio_clip_update(document, track.clone(), clip.clone(), *gain, *fade_in, *fade_out, *locked)?;
            Ok(AudioResult::AudioClipUpdate(result))
        }
        AudioCommand::AudioClipMove { track, clip, start_frame } => {
            let result = audio_clip_move(document, track.clone(), clip.clone(), *start_frame)?;
            Ok(AudioResult::AudioClipMove(result))
        }
        AudioCommand::AudioClipTrim { track, clip, start_frame, source_in, source_out } => {
            let result =
                audio_clip_trim(document, track.clone(), clip.clone(), *start_frame, *source_in, *source_out)?;
            Ok(AudioResult::AudioClipTrim(result))
        }
        AudioCommand::AudioClipSplit { track, clip, at_frame, new_clip } => {
            let result = audio_clip_split(document, track.clone(), clip.clone(), *at_frame, new_clip.clone())?;
            Ok(AudioResult::AudioClipSplit(result))
        }
        AudioCommand::AudioClipRemove { track, clip } => {
            let result = audio_clip_remove(document, track.clone(), clip.clone())?;
            Ok(AudioResult::AudioClipRemove(result))
        }
        AudioCommand::AudioInsertFrames { at_frame, frames } => {
            let result = audio_insert_frames(document, *at_frame, *frames)?;
            Ok(AudioResult::AudioInsertFrames(result))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{AudioCommand, AudioResult};
    use open3d_document::{decode_document, new_document};

    #[derive(Debug)]
    struct Applied {
        document: String,
        results: Vec<AudioResult>,
        revision: u32,
    }

    fn try_run(document: &str, commands: &[AudioCommand]) -> Result<Applied, Error> {
        let mut document = decode_document(document)?;
        document.begin_edit(None)?;
        let mut results = Vec::with_capacity(commands.len());
        for (index, command) in commands.iter().enumerate() {
            let result = run_audio(&mut document, command).map_err(|error| error.with_context("command", index.to_string()))?;
            results.push(result);
        }
        document.validate()?;
        let revision = document.revision;
        let text = document.to_json()?;
        Ok(Applied { document: text, results, revision })
    }

    fn run(document: &str, commands: &[AudioCommand]) -> Applied {
        try_run(document, commands).expect("the batch applies")
    }

    fn wav_pcm16(rate: u32, frames: usize, value: i16) -> Vec<u8> {
        let samples: Vec<i16> = (0..frames).flat_map(|_| [value, value]).collect();
        data_binary_wav_for_tests(&samples, rate)
    }

    fn data_binary_wav_for_tests(samples: &[i16], rate: u32) -> Vec<u8> {
        // 用中立时间轴的编码入口不需要额外依赖：这里手写最小 44 字节头。
        let data_bytes = samples.len() * 2;
        let mut out = Vec::with_capacity(44 + data_bytes);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&((36 + data_bytes) as u32).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * 4).to_le_bytes());
        out.extend_from_slice(&4u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data_bytes as u32).to_le_bytes());
        for sample in samples {
            out.extend_from_slice(&sample.to_le_bytes());
        }
        out
    }

    fn setup(document: &str) -> String {
        run(document, &[AudioCommand::ConfigureAudio { numerator: 24, denominator: 1, sample_rate: 48_000, duration_frames: 192 }]).document
    }

    fn add_tone(document: &str, id: &str, frames: usize, value: i16) -> String {
        let data = media_mesh::base64::encode(&wav_pcm16(48_000, frames, value));
        run(document, &[AudioCommand::AudioAssetAdd { id: id.to_owned(), revision: None, media_type: None, data }]).document
    }

    #[test]
    fn audio_commands_edit_tracks_clips_and_split_at_absolute_samples() {
        let document = setup(&new_document().expect("new"));
        let document = add_tone(&document, "voice", 48_000, 16_384);
        let applied = run(
            &document,
            &[
                AudioCommand::AudioTrackAdd {
                    id: "dialogue".to_owned(),
                    name: "Dialogue".to_owned(),
                    kind: "dialogue".to_owned(),
                    gain: Some(0.5),
                    muted: None,
                },
                AudioCommand::AudioClipAdd {
                    track: "dialogue".to_owned(),
                    id: "line".to_owned(),
                    asset: "voice".to_owned(),
                    start_frame: 48,
                    source_in: 0,
                    source_out: 48_000,
                    gain: None,
                    fade_in: None,
                    fade_out: Some(200),
                    locked: None,
                },
            ],
        );
        assert_eq!(applied.revision, 3);
        let AudioResult::AudioClipAdd(clip) = &applied.results[1] else {
            panic!("expected clip add result");
        };
        assert_eq!(clip.start_sample, 96_000);

        let split = run(
            &applied.document,
            &[AudioCommand::AudioClipSplit {
                track: "dialogue".to_owned(),
                clip: "line".to_owned(),
                at_frame: 60,
                new_clip: "line-b".to_owned(),
            }],
        );
        let AudioResult::AudioClipSplit(split_result) = &split.results[0] else {
            panic!("expected split result");
        };
        assert_eq!(split_result.left.id, "line");
        assert_eq!(split_result.left.start_sample, 96_000);
        assert_eq!(split_result.left.source_out, 24_000);
        assert_eq!(split_result.left.fade_out, 0);
        assert_eq!(split_result.right.id, "line-b");
        assert_eq!(split_result.right.start_frame, 60);
        assert_eq!(split_result.right.start_sample, 120_000);
        assert_eq!(split_result.right.source_in, 24_000);
        assert_eq!(split_result.right.fade_in, 0);
        assert_eq!(split_result.right.fade_out, 200);

        let state = audio_state_typed(&split.document).expect("state").expect("audio state");
        assert_eq!(state.total_samples, 384_000);
        assert_eq!(state.tracks[0].clips.len(), 2);
        assert_eq!(state.assets[0].frames, 48_000);
    }

    #[test]
    fn audio_locks_blocks_move_and_trim_and_insert_moves_only_unlocked_clips() {
        let document = setup(&new_document().expect("new"));
        let document = add_tone(&document, "voice", 48_000, 16_384);
        let applied = run(
            &document,
            &[
                AudioCommand::AudioTrackAdd {
                    id: "sfx".to_owned(),
                    name: "SFX".to_owned(),
                    kind: "sfx".to_owned(),
                    gain: None,
                    muted: None,
                },
                AudioCommand::AudioClipAdd {
                    track: "sfx".to_owned(),
                    id: "locked".to_owned(),
                    asset: "voice".to_owned(),
                    start_frame: 48,
                    source_in: 0,
                    source_out: 48_000,
                    gain: None,
                    fade_in: None,
                    fade_out: None,
                    locked: Some(true),
                },
                AudioCommand::AudioClipAdd {
                    track: "sfx".to_owned(),
                    id: "free".to_owned(),
                    asset: "voice".to_owned(),
                    start_frame: 48,
                    source_in: 0,
                    source_out: 48_000,
                    gain: None,
                    fade_in: None,
                    fade_out: None,
                    locked: None,
                },
            ],
        );
        let moved_error = try_run(
            &applied.document,
            &[AudioCommand::AudioClipMove { track: "sfx".to_owned(), clip: "locked".to_owned(), start_frame: 60 }],
        )
        .expect_err("locked clip refuses move");
        assert!(moved_error.message.contains("is locked"), "{}", moved_error.message);
        let trim_error = try_run(
            &applied.document,
            &[AudioCommand::AudioClipTrim {
                track: "sfx".to_owned(),
                clip: "locked".to_owned(),
                start_frame: None,
                source_in: Some(100),
                source_out: None,
            }],
        )
        .expect_err("locked clip refuses trim");
        assert!(trim_error.message.contains("is locked"), "{}", trim_error.message);

        let inserted = run(
            &applied.document,
            &[AudioCommand::AudioInsertFrames { at_frame: 48, frames: 6 }],
        );
        let AudioResult::AudioInsertFrames(result) = &inserted.results[0] else {
            panic!("expected insert result");
        };
        assert_eq!(result.duration_frames, 198);
        assert_eq!(result.total_samples, 396_000);
        assert_eq!(result.moved, 1);
        assert_eq!(result.locked_clips, vec!["sfx/locked".to_owned()]);
        let state = audio_state_typed(&inserted.document).expect("state").expect("audio state");
        let clips = &state.tracks[0].clips;
        assert_eq!(clips[0].start_frame, 48);
        assert_eq!(clips[0].start_sample, 96_000);
        assert_eq!(clips[1].start_frame, 54);
        assert_eq!(clips[1].start_sample, 108_000);
    }

    #[test]
    fn audio_mix_export_and_waveform_follow_persistent_state() {
        let document = setup(&new_document().expect("new"));
        let document = add_tone(&document, "voice", 48_000, 16_384);
        let applied = run(
            &document,
            &[
                AudioCommand::AudioTrackAdd {
                    id: "dialogue".to_owned(),
                    name: "Dialogue".to_owned(),
                    kind: "dialogue".to_owned(),
                    gain: Some(0.5),
                    muted: None,
                },
                AudioCommand::AudioClipAdd {
                    track: "dialogue".to_owned(),
                    id: "line".to_owned(),
                    asset: "voice".to_owned(),
                    start_frame: 0,
                    source_in: 0,
                    source_out: 48_000,
                    gain: None,
                    fade_in: None,
                    fade_out: None,
                    locked: None,
                },
            ],
        );
        let mix = mix_audio_typed(&applied.document, &AudioMixRequest::default()).expect("mix");
        assert_eq!(mix.sample_rate, 48_000);
        assert_eq!((mix.start_sample, mix.end_sample), (0, 384_000));
        assert_eq!(mix.samples.len(), 384_000 * 2);
        let active = mix.samples[0];
        assert!((active - 0.25).abs() < 1e-3, "clip gain 0.5 over a 0.5 tone gives 0.25: {active}");
        assert!(mix.samples[47_999 * 2].abs() > 0.2, "the clip still sounds at its last sample");
        assert_eq!(mix.samples[48_000 * 2], 0.0, "the 48000 sample source ends at sample 48000");

        let wav = export_audio_wav_typed(&applied.document).expect("export");
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        let waveform = audio_waveform_typed(&applied.document, "voice", 4).expect("waveform");
        assert_eq!(waveform.frames, 48_000);
        assert!(waveform.peaks.iter().all(|peak| (*peak - 0.5).abs() < 1e-3));

        let muted = run(
            &applied.document,
            &[AudioCommand::AudioTrackUpdate {
                id: "dialogue".to_owned(),
                name: None,
                gain: None,
                muted: Some(true),
            }],
        );
        assert!(mix_audio_typed(&muted.document, &AudioMixRequest::default()).unwrap().samples.iter().all(|s| *s == 0.0));

        let removed_error = try_run(
            &applied.document,
            &[AudioCommand::AudioAssetRemove { id: "voice".to_owned() }],
        )
        .expect_err("a referenced asset stays");
        assert!(removed_error.message.contains("still used"), "{}", removed_error.message);
    }

    #[test]
    fn audio_state_is_none_before_configuration() {
        let empty = new_document().expect("new");
        assert!(audio_state_typed(&empty).expect("state").is_none());
        assert!(mix_audio_typed(&empty, &AudioMixRequest::default()).is_err());
        assert!(export_audio_wav_typed(&empty).is_err());
    }
}
