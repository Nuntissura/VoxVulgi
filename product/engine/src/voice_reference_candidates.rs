use crate::ffmpeg;
use crate::paths::AppPaths;
use crate::subtitles::SubtitleSegment;
use crate::{jobs, EngineError, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(not(feature = "surreal_only"))]
#[path = "voice_reference_candidates_sqlite.rs"]
mod sqlite;
#[cfg(not(feature = "surreal_only"))]
pub use sqlite::*;

pub(crate) const CANDIDATE_SCHEMA_VERSION: u32 = 1;
const TARGET_DURATION_MS: i64 = 8_000;
const MIN_CLIP_DURATION_MS: i64 = 900;
const MAX_CLIP_DURATION_MS: i64 = 6_500;
const MIN_TOTAL_DURATION_MS: i64 = 2_500;
const MAX_CLIPS_PER_SPEAKER: usize = 4;
const SEGMENT_PAD_MS: i64 = 120;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VoiceReferenceCandidateClip {
    pub segment_index: u32,
    pub start_ms: i64,
    pub end_ms: i64,
    pub duration_ms: i64,
    pub text_preview: String,
    pub clip_path: String,
    pub clip_exists: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VoiceReferenceCandidateBundle {
    pub speaker_key: String,
    pub candidate_path: String,
    pub candidate_exists: bool,
    pub json_path: String,
    pub clip_count: usize,
    pub total_duration_ms: i64,
    pub warnings: Vec<String>,
    pub notes: Vec<String>,
    pub clips: Vec<VoiceReferenceCandidateClip>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VoiceReferenceCandidateReport {
    pub schema_version: u32,
    pub generated_at_ms: i64,
    pub item_id: String,
    pub track_id: String,
    pub source_media_path: String,
    pub bundles: Vec<VoiceReferenceCandidateBundle>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VoiceReferenceCandidateGenerationRequest {
    pub item_id: String,
    #[serde(default)]
    pub track_id: Option<String>,
    #[serde(default)]
    pub speaker_key: Option<String>,
    #[serde(default)]
    pub missing_only: bool,
}

pub fn load_reference_candidates(
    paths: &AppPaths,
    item_id: &str,
    speaker_key: Option<&str>,
) -> Result<Option<VoiceReferenceCandidateReport>> {
    let item_id = item_id.trim();
    if item_id.is_empty() {
        return Err(EngineError::InstallFailed("item_id is empty".to_string()));
    }
    let root = candidates_root(paths, item_id);
    if !root.exists() {
        return Ok(None);
    }

    let filter_speaker = speaker_key
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let mut bundles: Vec<VoiceReferenceCandidateBundle> = Vec::new();
    let mut generated_at_ms = 0_i64;
    let mut track_id = String::new();
    let mut source_media_path = String::new();
    for entry in std::fs::read_dir(&root)? {
        let entry = entry?;
        let json_path = entry.path().join("candidate_bundle_v1.json");
        if !json_path.exists() {
            continue;
        }
        let stored: StoredVoiceReferenceCandidateBundle =
            serde_json::from_slice(&std::fs::read(&json_path)?)?;
        if let Some(filter_speaker) = filter_speaker.as_deref() {
            if stored.speaker_key != filter_speaker {
                continue;
            }
        }
        generated_at_ms = generated_at_ms.max(stored.generated_at_ms);
        if track_id.is_empty() {
            track_id = stored.track_id.clone();
        }
        if source_media_path.is_empty() {
            source_media_path = stored.source_media_path.clone();
        }
        bundles.push(stored.bundle);
    }

    if bundles.is_empty() {
        return Ok(None);
    }
    bundles.sort_by(|a, b| a.speaker_key.cmp(&b.speaker_key));
    Ok(Some(VoiceReferenceCandidateReport {
        schema_version: CANDIDATE_SCHEMA_VERSION,
        generated_at_ms,
        item_id: item_id.to_string(),
        track_id,
        source_media_path,
        bundles,
    }))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredVoiceReferenceCandidateBundle {
    generated_at_ms: i64,
    item_id: String,
    track_id: String,
    speaker_key: String,
    source_media_path: String,
    bundle: VoiceReferenceCandidateBundle,
}

pub(crate) struct VoiceReferenceSource<'a> {
    pub item_id: &'a str,
    pub track_id: &'a str,
    pub media_path: &'a Path,
    pub segments: &'a [SubtitleSegment],
}

pub(crate) fn generate_isolated_reference_bundle(
    paths: &AppPaths,
    source: &VoiceReferenceSource<'_>,
    speaker_key: &str,
    attempt_dir: &Path,
    canceled: &dyn Fn() -> bool,
) -> Result<Option<VoiceReferenceCandidateBundle>> {
    let speaker_root = attempt_dir.join(candidate_speaker_directory_name(speaker_key));
    generate_bundle_for_speaker(paths, source, speaker_key, &speaker_root, Some(canceled))
}

fn generate_bundle_for_speaker(
    paths: &AppPaths,
    source: &VoiceReferenceSource<'_>,
    speaker_key: &str,
    speaker_root: &Path,
    canceled: Option<&dyn Fn() -> bool>,
) -> Result<Option<VoiceReferenceCandidateBundle>> {
    let selected_segments = choose_segments_for_speaker(source.segments, speaker_key);
    if selected_segments.is_empty() {
        return Ok(None);
    }

    let clips_dir = speaker_root.join("clips");
    std::fs::create_dir_all(&clips_dir)?;
    let temp_dir = speaker_root.join(format!("tmp_{}", now_ms()));

    let mut clips: Vec<VoiceReferenceCandidateClip> = Vec::new();
    let mut clip_paths: Vec<PathBuf> = Vec::new();
    for (position, segment) in selected_segments.iter().enumerate() {
        let clip_path = clips_dir.join(format!(
            "seg_{:02}_{:06}_{:06}.wav",
            position + 1,
            segment.start_ms.max(0),
            segment.end_ms.max(0)
        ));
        match canceled {
            Some(canceled) => ffmpeg::extract_isolated_audio_clip(
                paths, source.media_path, &clip_path, segment.start_ms, segment.end_ms, canceled,
            )?,
            None => ffmpeg::extract_audio_clip_wav_16k_mono(
                paths, source.media_path, &clip_path, segment.start_ms, segment.end_ms,
            )?,
        }
        clip_paths.push(clip_path.clone());
        clips.push(VoiceReferenceCandidateClip {
            segment_index: segment.index,
            start_ms: segment.start_ms,
            end_ms: segment.end_ms,
            duration_ms: (segment.end_ms - segment.start_ms).max(0),
            text_preview: trim_text_preview(&segment.text),
            clip_path: clip_path.to_string_lossy().to_string(),
            clip_exists: clip_path.exists(),
        });
    }

    let candidate_path = speaker_root.join("candidate_bundle_v1.wav");
    let candidate_stats = match canceled {
        Some(canceled) => {
            ffmpeg::concat_isolated_audio_clips(paths, &clip_paths, &candidate_path, canceled)?;
            jobs::analyze_wav_stats(&candidate_path)?
        }
        None => {
            ffmpeg::concat_wav_files_16k_mono(paths, &clip_paths, &candidate_path)?;
            let stats = jobs::analyze_audio_for_qc(paths, &candidate_path, &temp_dir, "candidate")?;
            let _ = std::fs::remove_dir_all(&temp_dir);
            stats
        }
    };
    let warnings = jobs::voice_qc_messages(&candidate_stats, true, None, Some(speaker_key))
        .into_iter()
        .map(|(_, _, message, _)| message)
        .collect::<Vec<_>>();

    let total_duration_ms = clips.iter().map(|clip| clip.duration_ms).sum::<i64>();
    let notes = vec![
        format!(
            "Built from {} subtitle-aligned source segment(s) for {}.",
            clips.len(),
            speaker_key
        ),
        format!(
            "Total bundled duration: {} ms. Target range is {}-{} ms.",
            total_duration_ms, MIN_TOTAL_DURATION_MS, TARGET_DURATION_MS
        ),
    ];

    let bundle = VoiceReferenceCandidateBundle {
        speaker_key: speaker_key.to_string(),
        candidate_path: candidate_path.to_string_lossy().to_string(),
        candidate_exists: candidate_path.exists(),
        json_path: speaker_root
            .join("candidate_bundle_v1.json")
            .to_string_lossy()
            .to_string(),
        clip_count: clips.len(),
        total_duration_ms,
        warnings,
        notes,
        clips,
    };
    let stored = StoredVoiceReferenceCandidateBundle {
        generated_at_ms: now_ms(),
        item_id: source.item_id.to_string(),
        track_id: source.track_id.to_string(),
        speaker_key: speaker_key.to_string(),
        source_media_path: source.media_path.to_string_lossy().to_string(),
        bundle: bundle.clone(),
    };
    std::fs::write(
        speaker_root.join("candidate_bundle_v1.json"),
        format!("{}\n", serde_json::to_string_pretty(&stored)?),
    )?;
    Ok(Some(bundle))
}

fn choose_segments_for_speaker<'a>(
    segments: &'a [SubtitleSegment],
    speaker_key: &str,
) -> Vec<SubtitleSegment> {
    let mut candidates = segments
        .iter()
        .filter(|segment| segment.speaker.as_deref().map(|value| value.trim()) == Some(speaker_key))
        .filter_map(|segment| prepare_candidate_segment(segment))
        .collect::<Vec<_>>();
    candidates.sort_by(|a, b| {
        let a_duration = a.end_ms - a.start_ms;
        let b_duration = b.end_ms - b.start_ms;
        b_duration
            .cmp(&a_duration)
            .then_with(|| a.index.cmp(&b.index))
    });

    let mut selected: Vec<SubtitleSegment> = Vec::new();
    let mut total_duration_ms = 0_i64;
    for segment in candidates {
        if selected.len() >= MAX_CLIPS_PER_SPEAKER {
            break;
        }
        total_duration_ms += (segment.end_ms - segment.start_ms).max(0);
        selected.push(segment);
        if total_duration_ms >= TARGET_DURATION_MS {
            break;
        }
    }
    selected.sort_by_key(|segment| segment.start_ms);
    selected
}

fn prepare_candidate_segment(segment: &SubtitleSegment) -> Option<SubtitleSegment> {
    let text = segment.text.trim();
    if text.is_empty() {
        return None;
    }
    let start_ms = (segment.start_ms - SEGMENT_PAD_MS).max(0);
    let end_ms = (segment.end_ms + SEGMENT_PAD_MS).max(start_ms + 1);
    let duration_ms = end_ms - start_ms;
    if duration_ms < MIN_CLIP_DURATION_MS {
        return None;
    }
    let capped_end_ms = if duration_ms > MAX_CLIP_DURATION_MS {
        start_ms + MAX_CLIP_DURATION_MS
    } else {
        end_ms
    };
    Some(SubtitleSegment {
        index: segment.index,
        start_ms,
        end_ms: capped_end_ms,
        text: text.to_string(),
        speaker: segment.speaker.clone(),
    })
}

fn candidates_root(paths: &AppPaths, item_id: &str) -> PathBuf {
    paths
        .derived_item_voice_dir(item_id)
        .join("reference_candidates")
}

fn candidate_speaker_root(paths: &AppPaths, item_id: &str, speaker_key: &str) -> PathBuf {
    candidates_root(paths, item_id).join(candidate_speaker_directory_name(speaker_key))
}

pub(crate) fn candidate_speaker_directory_name(speaker_key: &str) -> String {
    let slug = sanitize_segment(speaker_key);
    let hash = stable_key_hash(speaker_key);
    format!("{slug}__{hash}")
}

fn sanitize_segment(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_underscore = false;
    for ch in raw.trim().chars() {
        let mapped = if ch.is_ascii_alphanumeric() {
            ch.to_ascii_lowercase()
        } else {
            '_'
        };
        if mapped == '_' {
            if prev_underscore {
                continue;
            }
            prev_underscore = true;
        } else {
            prev_underscore = false;
        }
        out.push(mapped);
    }
    let out = out.trim_matches('_');
    if out.is_empty() {
        "speaker".to_string()
    } else {
        out.to_string()
    }
}

fn stable_key_hash(raw: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in raw.trim().as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

fn trim_text_preview(raw: &str) -> String {
    let text = raw.replace('\n', " ").replace('\r', " ").trim().to_string();
    if text.len() <= 90 {
        text
    } else {
        format!("{}...", &text[..87])
    }
}

pub(crate) fn unique_paths<I>(values: I) -> Vec<String>
where
    I: IntoIterator<Item = String>,
{
    let mut out = Vec::new();
    for value in values {
        let trimmed = value.trim();
        if trimmed.is_empty() || out.iter().any(|existing| existing == trimmed) {
            continue;
        }
        out.push(trimmed.to_string());
    }
    out
}

pub(crate) fn normalize_apply_mode(raw: &str) -> Result<&str> {
    let mode = raw.trim().to_ascii_lowercase();
    match mode.as_str() {
        "replace" => Ok("replace"),
        "" | "append" => Ok("append"),
        _ => Err(EngineError::InstallFailed(format!(
            "unsupported candidate apply mode: {raw}"
        ))),
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
