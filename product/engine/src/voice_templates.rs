use crate::{speakers, voice_plans, EngineError, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

#[cfg(not(feature = "surreal_only"))]
#[path = "voice_templates_sqlite.rs"]
mod sqlite;
#[cfg(not(feature = "surreal_only"))]
pub use sqlite::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceTemplate {
    pub id: String,
    pub name: String,
    pub speaker_count: usize,
    pub dir_path: String,
    pub voice_plan_default: Option<voice_plans::ReusableVoicePlanDefault>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceTemplateReference {
    pub template_id: String,
    pub speaker_key: String,
    pub reference_id: String,
    pub label: Option<String>,
    pub path: String,
    pub sort_order: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceTemplateSpeaker {
    pub template_id: String,
    pub speaker_key: String,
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
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceTemplateDetail {
    pub template: VoiceTemplate,
    pub speakers: Vec<VoiceTemplateSpeaker>,
    pub references: Vec<VoiceTemplateReference>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceTemplateApplyMapping {
    pub item_speaker_key: String,
    pub template_speaker_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceTemplateSpeakerUpdate {
    pub display_name: Option<String>,
    pub tts_voice_id: Option<String>,
    pub style_preset: Option<String>,
    pub prosody_preset: Option<String>,
    pub pronunciation_overrides: Option<String>,
    pub render_mode: Option<String>,
    pub subtitle_prosody_mode: Option<String>,
}

fn map_reusable_voice_plan_default(
    goal: Option<String>,
    preferred_backend_id: Option<String>,
    fallback_backend_id: Option<String>,
    selected_variant_label: Option<String>,
    notes: Option<String>,
) -> Option<voice_plans::ReusableVoicePlanDefault> {
    voice_plans::reusable_voice_plan_default_from_parts(
        goal,
        preferred_backend_id,
        fallback_backend_id,
        selected_variant_label,
        notes,
    )
}

pub(crate) fn copy_template_references(
    profiles_dir: &Path,
    speaker_key: &str,
    profile_paths: &[String],
) -> Result<Vec<VoiceTemplateReference>> {
    let mut references: Vec<VoiceTemplateReference> = Vec::new();
    for (index, profile_path) in profile_paths.iter().enumerate() {
        references.push(copy_single_template_reference(
            profiles_dir,
            speaker_key,
            profile_path,
            Some(file_name_from_path(profile_path)),
            index as i64,
        )?);
    }
    Ok(references)
}

pub(crate) fn copy_single_template_reference(
    profiles_dir: &Path,
    speaker_key: &str,
    source_path: &str,
    label: Option<String>,
    sort_order: i64,
) -> Result<VoiceTemplateReference> {
    let source_path = normalize_non_empty(source_path).ok_or_else(|| {
        EngineError::InstallFailed("voice profile source path is empty".to_string())
    })?;
    let source = Path::new(&source_path);
    if !source.exists() {
        return Err(EngineError::InstallFailed(format!(
            "voice profile file does not exist for speaker {speaker_key}: {source_path}"
        )));
    }
    let extension = source
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.trim())
        .filter(|value| !value.is_empty());
    let reference_id = Uuid::new_v4().to_string();
    let file_name = if let Some(extension) = extension {
        format!(
            "{}_{:02}_{}.{}",
            sanitize_file_component(speaker_key),
            sort_order.max(0),
            &reference_id[..8],
            sanitize_file_component(extension)
        )
    } else {
        format!(
            "{}_{:02}_{}",
            sanitize_file_component(speaker_key),
            sort_order.max(0),
            &reference_id[..8]
        )
    };
    let destination = profiles_dir.join(file_name);
    std::fs::copy(source, &destination)?;
    let now = now_ms();
    Ok(VoiceTemplateReference {
        template_id: String::new(),
        speaker_key: speaker_key.to_string(),
        reference_id,
        label: normalize_optional_string(label),
        path: destination.to_string_lossy().to_string(),
        sort_order,
        created_at_ms: now,
        updated_at_ms: now,
    })
}

fn file_name_from_path(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|value| value.to_str())
        .map(|value| value.to_string())
        .unwrap_or_else(|| path.to_string())
}

fn sanitize_file_component(value: &str) -> String {
    let mut out = String::new();
    let mut prev_underscore = false;
    for ch in value.chars() {
        let keep = ch.is_ascii_alphanumeric() || ch == '-' || ch == '_';
        let mapped = if keep { ch } else { '_' };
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
    let trimmed = out.trim_matches('_').trim();
    if trimmed.is_empty() {
        "speaker".to_string()
    } else {
        trimmed.to_string()
    }
}

fn normalize_non_empty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn normalize_optional_string(value: Option<String>) -> Option<String> {
    value.and_then(|value| normalize_non_empty(&value))
}

fn encode_profile_paths(profile_paths: &[String]) -> Option<String> {
    if profile_paths.is_empty() {
        None
    } else {
        Some(serde_json::to_string(profile_paths).unwrap_or_else(|_| "[]".to_string()))
    }
}

fn decode_profile_paths(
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
                let Some(value) = normalize_non_empty(value) else {
                    continue;
                };
                if out.iter().any(|existing| existing == &value) {
                    continue;
                }
                out.push(value);
            }
            if !out.is_empty() {
                return out;
            }
        }
    }

    single_profile_path
        .and_then(|value| normalize_non_empty(&value))
        .map(|value| vec![value])
        .unwrap_or_default()
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
