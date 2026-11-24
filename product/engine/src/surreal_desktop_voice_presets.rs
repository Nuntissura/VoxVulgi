use std::collections::HashMap;

use serde::Deserialize;
use serde_json::json;

use crate::paths::AppPaths;
use crate::speakers;
use crate::surreal_desktop_localization::identifier_binding;
use crate::surreal_trial::SurrealTrial;
use crate::voice_cast_packs::VoiceCastPack;
use crate::voice_plans::{self, ReusableVoicePlanDefault};
use crate::voice_templates::{VoiceTemplate, VoiceTemplateDetail, VoiceTemplateReference, VoiceTemplateSpeaker};

pub(crate) const PRESET_COLUMNS: &str = "vv_id AS id, name, goal, preferred_backend_id, fallback_backend_id, selected_variant_label, notes, created_at_ms, updated_at_ms";

#[derive(Deserialize)]
struct StoredVoicePlanParts {
    goal: Option<String>,
    preferred_backend_id: Option<String>,
    fallback_backend_id: Option<String>,
    selected_variant_label: Option<String>,
    notes: Option<String>,
}

impl StoredVoicePlanParts {
    fn into_default(self) -> Option<ReusableVoicePlanDefault> {
        voice_plans::reusable_voice_plan_default_from_parts(
            self.goal, self.preferred_backend_id, self.fallback_backend_id,
            self.selected_variant_label, self.notes,
        )
    }
}

#[derive(Deserialize)]
pub(crate) struct StoredVoicePreset {
    id: String,
    name: String,
    #[serde(flatten)]
    plan: StoredVoicePlanParts,
    created_at_ms: i64,
    updated_at_ms: i64,
    #[serde(default)]
    member_count: usize,
}

impl StoredVoicePreset {
    fn into_template(self, paths: &AppPaths) -> VoiceTemplate {
        VoiceTemplate {
            dir_path: paths.voice_template_dir(&self.id).to_string_lossy().into_owned(),
            id: self.id,
            name: self.name,
            speaker_count: self.member_count,
            voice_plan_default: self.plan.into_default(),
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
        }
    }

    pub(crate) fn into_cast_pack(self) -> VoiceCastPack {
        VoiceCastPack {
            id: self.id,
            name: self.name,
            role_count: self.member_count,
            voice_plan_default: self.plan.into_default(),
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
        }
    }
}

#[derive(Deserialize)]
struct StoredTemplateSpeaker {
    #[serde(flatten)]
    speaker: VoiceTemplateSpeaker,
    tts_voice_profile_paths_json: Option<String>,
}

#[derive(Deserialize)]
struct StoredTemplateDetail {
    template: Option<StoredVoicePreset>,
    speakers: Vec<StoredTemplateSpeaker>,
    references: Vec<VoiceTemplateReference>,
}

impl SurrealTrial {
    pub fn desktop_voice_templates_list(&self, paths: &AppPaths) -> Result<Vec<VoiceTemplate>, String> {
        Ok(self.desktop_voice_presets("voice_template", "voice_template_speaker", "template_id")?
            .into_iter().map(|preset| preset.into_template(paths)).collect())
    }

    pub fn desktop_voice_cast_packs_list(&self) -> Result<Vec<VoiceCastPack>, String> {
        Ok(self.desktop_voice_presets("voice_cast_pack", "voice_cast_pack_role", "pack_id")?
            .into_iter().map(StoredVoicePreset::into_cast_pack).collect())
    }

    fn desktop_voice_presets(
        &self, table: &str, member_table: &str, member_parent: &str,
    ) -> Result<Vec<StoredVoicePreset>, String> {
        let sql = format!(r#"
LET $presets = SELECT {PRESET_COLUMNS} FROM {table};
RETURN $presets.map(|$preset| {{
    LET $counts = SELECT VALUE count() FROM {member_table}
        WHERE {member_parent} = $preset.id GROUP ALL;
    RETURN object::extend($preset, {{ member_count: $counts[0] ?? 0 }});
}});
"#);
        let mut rows: Vec<StoredVoicePreset> = self.localization_query(&sql, json!({}))?;
        rows.sort_by(|left, right| {
            right.updated_at_ms.cmp(&left.updated_at_ms)
                .then_with(|| left.name.to_ascii_lowercase().cmp(&right.name.to_ascii_lowercase()))
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(rows)
    }

    pub fn desktop_voice_templates_get(
        &self, paths: &AppPaths, template_id: &str,
    ) -> Result<VoiceTemplateDetail, String> {
        let template_id = template_id.trim();
        if template_id.is_empty() {
            return Err("template_id is empty".into());
        }
        let sql = format!(r#"
LET $read_template = |$id| {{
    LET $templates = SELECT {PRESET_COLUMNS} FROM voice_template WHERE vv_id = $id LIMIT 1;
    LET $speakers = SELECT template_id, speaker_key, display_name, tts_voice_id,
        tts_voice_profile_path, tts_voice_profile_paths_json, style_preset, prosody_preset,
        pronunciation_overrides, render_mode, subtitle_prosody_mode, created_at_ms, updated_at_ms
        FROM voice_template_speaker WHERE template_id = $id ORDER BY speaker_key ASC;
    LET $references = SELECT template_id, speaker_key, reference_id, label, path,
        sort_order, created_at_ms, updated_at_ms FROM voice_template_reference
        WHERE template_id = $id ORDER BY speaker_key ASC, sort_order ASC, created_at_ms ASC;
    RETURN {{ template: $templates[0], speakers: $speakers, references: $references }};
}};
LET $id = IF $uuid_reference {{ $bound }} ELSE {{ string::slice($bound, 1) }};
RETURN $read_template($id);
"#);
        let detail: StoredTemplateDetail = self.localization_query(&sql, identifier_binding(template_id))?;
        let mut template = detail.template.ok_or("Query returned no rows")?.into_template(paths);
        let mut references_by_speaker: HashMap<String, Vec<String>> = HashMap::new();
        for reference in &detail.references {
            references_by_speaker.entry(reference.speaker_key.clone()).or_default().push(reference.path.clone());
        }
        let speakers: Vec<_> = detail.speakers.into_iter().map(|stored| {
            let mut speaker = stored.speaker;
            let primary = speaker.tts_voice_profile_path.take();
            speaker.tts_voice_profile_paths = references_by_speaker.remove(speaker.speaker_key.as_str())
                .unwrap_or_else(|| speakers::decode_profile_paths(stored.tts_voice_profile_paths_json, primary.clone()));
            speaker.tts_voice_profile_path = speaker.tts_voice_profile_paths.first().cloned().or(primary);
            speaker
        }).collect();
        template.speaker_count = speakers.len();
        Ok(VoiceTemplateDetail { template, speakers, references: detail.references })
    }
}
