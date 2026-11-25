use crate::{EngineError, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

#[cfg(not(feature = "surreal_only"))]
#[path = "voice_library_sqlite.rs"]
mod sqlite;
#[cfg(not(feature = "surreal_only"))]
pub use sqlite::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceLibraryProfile {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub description: Option<String>,
    pub display_name: Option<String>,
    pub tts_voice_id: Option<String>,
    pub tts_voice_profile_path: Option<String>,
    #[serde(default)]
    pub tts_voice_profile_paths: Vec<String>,
    pub style_preset: Option<String>,
    pub prosody_preset: Option<String>,
    pub pronunciation_overrides: Option<String>,
    pub render_mode: Option<String>,
    pub subtitle_prosody_mode: Option<String>,
    pub dir_path: String,
    pub reference_count: usize,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceLibraryReference {
    pub profile_id: String,
    pub reference_id: String,
    pub label: Option<String>,
    pub path: String,
    pub sort_order: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceLibraryProfileDetail {
    pub profile: VoiceLibraryProfile,
    pub references: Vec<VoiceLibraryReference>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceLibraryProfileUpdate {
    pub name: Option<String>,
    pub description: Option<String>,
    pub display_name: Option<String>,
    pub tts_voice_id: Option<String>,
    pub style_preset: Option<String>,
    pub prosody_preset: Option<String>,
    pub pronunciation_overrides: Option<String>,
    pub render_mode: Option<String>,
    pub subtitle_prosody_mode: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceLibrarySuggestion {
    pub item_speaker_key: String,
    pub current_display_name: Option<String>,
    pub profile_id: String,
    pub profile_kind: String,
    pub profile_name: String,
    pub profile_display_name: Option<String>,
    pub score: i64,
    pub match_reason: String,
}

pub(crate) fn copy_profile_references(
    refs_dir: &Path,
    source_paths: &[String],
    override_label: Option<String>,
) -> Result<Vec<VoiceLibraryReference>> {
    let mut out: Vec<VoiceLibraryReference> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for (index, source_path) in source_paths.iter().enumerate() {
        let source_path = source_path.trim();
        if source_path.is_empty() || !seen.insert(source_path.to_string()) {
            continue;
        }
        let src = Path::new(source_path);
        if !src.is_file() {
            continue;
        }
        let reference_id = Uuid::new_v4().to_string();
        let ext = src
            .extension()
            .and_then(|value| value.to_str())
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
            .unwrap_or("wav");
        let dst = refs_dir.join(format!("{reference_id}.{ext}"));
        std::fs::copy(src, &dst)?;
        let now = now_ms();
        out.push(VoiceLibraryReference {
            profile_id: String::new(),
            reference_id,
            label: override_label.clone().or_else(|| {
                src.file_stem()
                    .and_then(|value| value.to_str())
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
            }),
            path: dst.to_string_lossy().to_string(),
            sort_order: index as i64,
            created_at_ms: now,
            updated_at_ms: now,
        });
    }
    Ok(out)
}

pub(crate) fn normalize_profile_kind(value: &str) -> Result<String> {
    let normalized = value.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "memory" => Ok("memory".to_string()),
        "character" => Ok("character".to_string()),
        _ => Err(EngineError::InstallFailed(format!(
            "unsupported voice profile kind: {value}"
        ))),
    }
}

pub(crate) fn normalize_profile_kind_opt(value: Option<&str>) -> Result<Option<String>> {
    match value {
        Some(value) => Ok(Some(normalize_profile_kind(value)?)),
        None => Ok(None),
    }
}

pub(crate) fn normalize_non_empty(value: Option<String>) -> Option<String> {
    value.and_then(|value| {
        let trimmed = value.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    })
}

pub(crate) fn normalize_token(value: &str) -> String {
    let mut out = String::new();
    for ch in value.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        }
    }
    out
}

pub(crate) fn encode_profile_paths(profile_paths: &[String]) -> Option<String> {
    if profile_paths.is_empty() {
        None
    } else {
        serde_json::to_string(profile_paths).ok()
    }
}

pub(crate) fn decode_profile_paths(
    profile_paths_json: Option<String>,
    single_profile_path: Option<String>,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(profile_paths_json) = profile_paths_json {
        if let Ok(parsed) = serde_json::from_str::<Vec<Value>>(&profile_paths_json) {
            for value in parsed {
                let Some(path) = value.as_str() else {
                    continue;
                };
                let trimmed = path.trim();
                if trimmed.is_empty() || out.iter().any(|existing| existing == trimmed) {
                    continue;
                }
                out.push(trimmed.to_string());
            }
        }
    }
    if out.is_empty() {
        if let Some(single_profile_path) = single_profile_path {
            let trimmed = single_profile_path.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
        }
    }
    out
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
