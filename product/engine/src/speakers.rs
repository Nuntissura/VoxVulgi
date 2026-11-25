use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(not(feature = "surreal_only"))]
#[path = "speakers_sqlite.rs"]
mod sqlite;
#[cfg(not(feature = "surreal_only"))]
pub use sqlite::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemSpeakerSetting {
    pub item_id: String,
    pub speaker_key: String,
    pub display_name: Option<String>,
    pub voice_profile_id: Option<String>,
    pub tts_voice_id: Option<String>,
    pub tts_voice_profile_path: Option<String>,
    #[serde(default)]
    pub tts_voice_profile_paths: Vec<String>,
    pub style_preset: Option<String>,
    pub prosody_preset: Option<String>,
    pub pronunciation_overrides: Option<String>,
    pub render_mode: Option<String>,
    pub subtitle_prosody_mode: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

pub(crate) fn normalize_optional_string(value: Option<String>) -> Option<String> {
    value.and_then(|v| {
        let t = v.trim().to_string();
        if t.is_empty() {
            None
        } else {
            Some(t)
        }
    })
}

pub(crate) fn normalize_profile_paths(
    single_profile_path: Option<String>,
    profile_paths: Option<Vec<String>>,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(profile_paths) = profile_paths {
        for value in profile_paths {
            let trimmed = value.trim();
            if trimmed.is_empty() || out.iter().any(|existing| existing == trimmed) {
                continue;
            }
            out.push(trimmed.to_string());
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

pub(crate) fn encode_profile_paths(profile_paths: &[String]) -> Option<String> {
    if profile_paths.is_empty() {
        None
    } else {
        Some(serde_json::to_string(profile_paths).unwrap_or_else(|_| "[]".to_string()))
    }
}

pub(crate) fn decode_profile_paths(
    profile_paths_json: Option<String>,
    single_profile_path: Option<String>,
) -> Vec<String> {
    if let Some(profile_paths_json) = profile_paths_json {
        if let Ok(Value::Array(values)) = serde_json::from_str::<Value>(&profile_paths_json) {
            let mut out: Vec<String> = Vec::new();
            for value in values {
                let Some(value) = value.as_str() else {
                    continue;
                };
                let trimmed = value.trim();
                if trimmed.is_empty() || out.iter().any(|existing| existing == trimmed) {
                    continue;
                }
                out.push(trimmed.to_string());
            }
            if !out.is_empty() {
                return out;
            }
        }
    }

    single_profile_path
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(|value| vec![value])
        .unwrap_or_default()
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
