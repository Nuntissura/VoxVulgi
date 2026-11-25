use crate::voice_plans;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(not(feature = "surreal_only"))]
#[path = "voice_cast_packs_sqlite.rs"]
mod sqlite;
#[cfg(not(feature = "surreal_only"))]
pub use sqlite::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceCastPack {
    pub id: String,
    pub name: String,
    pub role_count: usize,
    pub voice_plan_default: Option<voice_plans::ReusableVoicePlanDefault>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceCastPackRole {
    pub pack_id: String,
    pub role_key: String,
    pub display_name: Option<String>,
    pub template_id: String,
    pub template_speaker_key: String,
    pub style_preset: Option<String>,
    pub prosody_preset: Option<String>,
    pub pronunciation_overrides: Option<String>,
    pub render_mode: Option<String>,
    pub subtitle_prosody_mode: Option<String>,
    pub sort_order: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceCastPackDetail {
    pub pack: VoiceCastPack,
    pub roles: Vec<VoiceCastPackRole>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceCastPackApplyMapping {
    pub item_speaker_key: String,
    pub pack_role_key: String,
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

pub(crate) fn unique_role_key(used: &mut HashSet<String>, raw: &str) -> String {
    let base = sanitize_role_key(raw);
    if used.insert(base.clone()) {
        return base;
    }
    let mut suffix = 2_u32;
    loop {
        let candidate = format!("{base}_{suffix}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
    }
}

fn sanitize_role_key(raw: &str) -> String {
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
        "role".to_string()
    } else {
        out.to_string()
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

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
