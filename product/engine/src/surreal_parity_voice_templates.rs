//! WP-0353 command parity (voice_templates): SurrealDB store operations for the desktop commands in
//! `product/desktop/src-tauri/src/surreal_desktop_commands_voice_templates.rs`.
//!
//! Rows written here follow the migrated layout that the readers in
//! `surreal_desktop_voice_presets.rs` expect: the record key is the hash of the SQLite primary
//! key (`localization_record_key`), text is stored as text, and an `*_id` field holding a
//! canonical UUID is stored as a UUID (`bind_literal_text_fields` + the `$decode` step below).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::jobs::{
    self, DiarizationSpeakerCountRequest, LocalizationBatchItemResult, LocalizationBatchQueueSummary,
    LocalizationBatchRequest, LocalizationRunRequest,
};
use crate::paths::AppPaths;
use crate::speakers::{self, ItemSpeakerSetting};
use crate::subtitle_tracks::SubtitleTrackRow;
use crate::surreal_desktop_localization::{
    bind_literal_text_fields, localization_owned_directory, localization_profile_file,
    localization_record_key, profile_root, reject_reparse, DesktopSpeakerUpdate,
};
use crate::surreal_desktop_voice_presets::{StoredVoicePreset, PRESET_COLUMNS};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::now_ms;
use crate::voice_cast_packs::{self, VoiceCastPackApplyMapping, VoiceCastPackDetail, VoiceCastPackRole};
use crate::voice_plans::{self, ItemVoicePlanUpsert, ReusableVoicePlanDefault};
use crate::voice_templates::{
    self, VoiceTemplateApplyMapping, VoiceTemplateDetail, VoiceTemplateReference, VoiceTemplateSpeakerUpdate,
};
use crate::{config, subtitles, EngineError};

/// Restores the text that `bind_literal_text_fields` shielded from the RPC's string coercion.
const DECODE: &str = r#"LET $decode = |$patch| object::from_entries(object::entries($patch).map(|$field| [
    $field[0], IF type::is_string($field[1]) {
        IF string::starts_with($field[1], '~') { string::slice($field[1], 1) } ELSE { $field[1] }
    } ELSE { $field[1] }
]));"#;

const CAST_PACK_ROLES: &str = r#"LET $p = $decode($bound);
LET $roles = SELECT pack_id, role_key, display_name, template_id, template_speaker_key, style_preset,
    prosody_preset, pronunciation_overrides, render_mode, subtitle_prosody_mode, sort_order,
    created_at_ms, updated_at_ms FROM voice_cast_pack_role WHERE pack_id = $p.pack_id
    ORDER BY sort_order ASC, role_key ASC;"#;

const TEMPLATE_EXISTS: &str = r#"LET $p = $decode($bound);
SELECT VALUE vv_id FROM voice_template WHERE vv_id = $p.template_id LIMIT 1;"#;

const TEMPLATE_SPEAKER_STATE: &str = r#"LET $p = $decode($bound);
LET $speakers = SELECT VALUE speaker_key FROM voice_template_speaker
    WHERE template_id = $p.template_id AND speaker_key = $p.speaker_key LIMIT 1;
LET $references = SELECT reference_id, path, sort_order, created_at_ms FROM voice_template_reference
    WHERE template_id = $p.template_id AND speaker_key = $p.speaker_key
    ORDER BY sort_order ASC, created_at_ms ASC;
RETURN { speaker_exists: array::len($speakers) > 0, references: $references };"#;

const CREATE_TEMPLATE: &str = r#"INSERT INTO voice_template $decode($template) RETURN NONE;
INSERT INTO voice_template_speaker $speakers.map(|$row| $decode($row)) RETURN NONE;
INSERT INTO voice_template_reference $references.map(|$row| $decode($row)) RETURN NONE;
RETURN true;"#;

const UPDATE_TEMPLATE_SPEAKER: &str = r#"LET $p = $decode($bound);
LET $updated = UPDATE voice_template_speaker SET display_name = $p.display_name,
    tts_voice_id = $p.tts_voice_id, style_preset = $p.style_preset, prosody_preset = $p.prosody_preset,
    pronunciation_overrides = $p.pronunciation_overrides, render_mode = $p.render_mode,
    subtitle_prosody_mode = $p.subtitle_prosody_mode, updated_at_ms = $now
    WHERE template_id = $p.template_id AND speaker_key = $p.speaker_key RETURN VALUE speaker_key;
IF array::len($updated) > 0 {
    UPDATE voice_template SET updated_at_ms = $now WHERE vv_id = $p.template_id RETURN NONE;
};
RETURN array::len($updated) > 0;"#;

const PUBLISH_TEMPLATE_REFERENCE: &str = r#"LET $p = $decode($bound);
LET $speakers = SELECT VALUE speaker_key FROM voice_template_speaker
    WHERE template_id = $p.template_id AND speaker_key = $p.speaker_key LIMIT 1;
IF array::len($speakers) > 0 {
    INSERT INTO voice_template_reference $decode($reference) RETURN NONE;
    UPDATE voice_template_speaker SET tts_voice_profile_path = $p.primary_path,
        tts_voice_profile_paths_json = $p.paths_json, updated_at_ms = $now
        WHERE template_id = $p.template_id AND speaker_key = $p.speaker_key RETURN NONE;
    UPDATE voice_template SET updated_at_ms = $now WHERE vv_id = $p.template_id RETURN NONE;
};
RETURN array::len($speakers) > 0;"#;

const WITHDRAW_TEMPLATE_REFERENCE: &str = r#"LET $p = $decode($bound);
LET $removed = DELETE voice_template_reference WHERE template_id = $p.template_id
    AND speaker_key = $p.speaker_key AND reference_id = $p.reference_id RETURN BEFORE;
IF array::len($removed) > 0 {
    UPDATE voice_template_speaker SET tts_voice_profile_path = $p.primary_path,
        tts_voice_profile_paths_json = $p.paths_json, updated_at_ms = $now
        WHERE template_id = $p.template_id AND speaker_key = $p.speaker_key RETURN NONE;
    UPDATE voice_template SET updated_at_ms = $now WHERE vv_id = $p.template_id RETURN NONE;
};
RETURN array::len($removed) > 0;"#;

/// SQLite refused this delete through the cast-pack role foreign key; the guard keeps that rule.
const DELETE_TEMPLATE: &str = r#"LET $p = $decode($bound);
LET $roles = SELECT VALUE role_key FROM voice_cast_pack_role WHERE template_id = $p.template_id LIMIT 1;
IF array::len($roles) = 0 {
    DELETE voice_template_reference WHERE template_id = $p.template_id RETURN NONE;
    DELETE voice_template_speaker WHERE template_id = $p.template_id RETURN NONE;
    DELETE voice_template WHERE vv_id = $p.template_id RETURN NONE;
};
RETURN array::len($roles) = 0;"#;

/// SQLite refused a role whose template speaker was gone through a foreign key; `$missing` keeps that rule.
const CREATE_CAST_PACK: &str = r#"LET $p = $decode($bound);
LET $speakers = SELECT VALUE speaker_key FROM voice_template_speaker WHERE template_id = $p.template_id;
LET $rows = $roles.map(|$row| $decode($row));
LET $missing = $rows.filter(|$row| $row.template_speaker_key NOTINSIDE $speakers);
IF array::len($missing) = 0 {
    INSERT INTO voice_cast_pack $decode($pack) RETURN NONE;
    INSERT INTO voice_cast_pack_role $rows RETURN NONE;
};
RETURN array::len($missing) = 0;"#;

const RENAME_CAST_PACK: &str = r#"LET $p = $decode($bound);
UPDATE voice_cast_pack SET name = $p.name, updated_at_ms = $now WHERE vv_id = $p.pack_id RETURN VALUE vv_id;"#;

const DELETE_CAST_PACK: &str = r#"LET $p = $decode($bound);
DELETE voice_cast_pack_role WHERE pack_id = $p.pack_id RETURN NONE;
DELETE voice_cast_pack WHERE vv_id = $p.pack_id RETURN NONE;
RETURN true;"#;

/// `{table}` is `voice_template` or `voice_cast_pack`; both carry the same reusable-plan columns.
const SET_PRESET_DEFAULT: &str = r#"LET $p = $decode($bound);
UPDATE {table} SET goal = $p.goal, preferred_backend_id = $p.preferred_backend_id,
    fallback_backend_id = $p.fallback_backend_id, selected_variant_label = $p.selected_variant_label,
    notes = $p.notes, updated_at_ms = $now WHERE vv_id = $p.preset_id RETURN VALUE vv_id;"#;

#[derive(Deserialize)]
struct StoredSpeakerReference {
    reference_id: String,
    path: String,
    sort_order: i64,
}

#[derive(Deserialize)]
struct StoredSpeakerState {
    speaker_exists: bool,
    references: Vec<StoredSpeakerReference>,
}

impl StoredSpeakerState {
    fn next_sort_order(&self) -> i64 {
        self.references.iter().map(|reference| reference.sort_order).max().map_or(0, |last| last + 1)
    }
}

fn decoded(body: &str) -> String {
    format!("{DECODE}\n{body}")
}

fn transaction(body: &str) -> String {
    format!("BEGIN TRANSACTION;\n{DECODE}\n{body}\nCOMMIT TRANSACTION;\n")
}

fn bound(mut fields: Value) -> Result<Value, String> {
    bind_literal_text_fields(&mut fields)?;
    Ok(fields)
}

fn english_translation(track: &SubtitleTrackRow) -> bool {
    track.kind == "translated" && jobs::normalize_lang_tag(Some(&track.lang)).as_deref() == Some("eng")
}

/// A template ID may name a profile folder only when it is one plain path component.
fn plain_path_component(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

/// Creates or re-verifies `voice_templates/<id>/profiles` inside the profile. The returned
/// directory uses the configured profile spelling, which is how reference paths are stored.
fn template_profiles_directory(paths: &AppPaths, template_id: &str) -> Result<PathBuf, String> {
    if !plain_path_component(template_id) {
        return Err("Invalid voice template ID for profile storage".into());
    }
    localization_owned_directory(paths, &["voice_templates", template_id, "profiles"])?;
    Ok(paths.voice_template_profiles_dir(template_id))
}

/// The template's own folder, only while it is an ordinary directory directly under the
/// profile's `voice_templates` folder.
fn owned_template_directory(paths: &AppPaths, template_id: &str) -> Result<Option<PathBuf>, String> {
    if !plain_path_component(template_id) {
        return Ok(None);
    }
    let mut directory = profile_root(paths)?;
    for part in ["voice_templates", template_id] {
        directory.push(part);
        match std::fs::symlink_metadata(&directory) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
            Ok(_) => {}
        }
        if !reject_reparse(&directory)?.is_dir() {
            return Err("Voice template storage path is not a directory".into());
        }
    }
    Ok(Some(directory))
}

/// Removes a reference clip only when it is a file directly inside this template's `profiles` folder.
fn remove_owned_reference_file(paths: &AppPaths, template_id: &str, reference_path: &str) {
    let Ok(Some(directory)) = owned_template_directory(paths, template_id) else { return };
    let Ok(file) = localization_profile_file(paths, reference_path) else { return };
    if file.parent() == Some(directory.join("profiles").as_path()) {
        let _ = std::fs::remove_file(file);
    }
}

fn reference_row(template_id: &str, reference: &VoiceTemplateReference) -> Result<Value, String> {
    bound(json!({
        "id": localization_record_key(&[template_id, &reference.speaker_key, &reference.reference_id])?,
        "template_id": template_id, "speaker_key": reference.speaker_key,
        "reference_id": reference.reference_id, "label": reference.label, "path": reference.path,
        "sort_order": reference.sort_order, "created_at_ms": reference.created_at_ms,
        "updated_at_ms": reference.updated_at_ms,
    }))
}

fn reusable_default_fields(preset: &mut Value, default: Option<&ReusableVoicePlanDefault>) {
    preset["goal"] = json!(default.map(|value| &value.goal));
    preset["preferred_backend_id"] = json!(default.and_then(|value| value.preferred_backend_id.as_ref()));
    preset["fallback_backend_id"] = json!(default.and_then(|value| value.fallback_backend_id.as_ref()));
    preset["selected_variant_label"] = json!(default.and_then(|value| value.selected_variant_label.as_ref()));
    preset["notes"] = json!(default.and_then(|value| value.notes.as_ref()));
}

fn benchmark_candidate_default(
    paths: &AppPaths, item_id: &str, track_id: &str, goal: Option<&str>, candidate_id: &str,
) -> Result<ReusableVoicePlanDefault, String> {
    // The report path is built from both IDs, so only plain IDs can own a report in the profile.
    if !plain_path_component(item_id) || !plain_path_component(track_id) {
        return Err(EngineError::InstallFailed(
            "voice benchmark report not found; generate the report first".into(),
        ).to_string());
    }
    voice_plans::promote_benchmark_candidate_to_reusable_voice_plan_default(
        paths, item_id, track_id, goal, candidate_id,
    ).map_err(|error| error.to_string())
}

/// The value a template speaker or pack role sets, else what the item speaker already had.
fn layered(
    preset: &Option<String>, existing: Option<&ItemSpeakerSetting>,
    current: fn(&ItemSpeakerSetting) -> &Option<String>,
) -> Option<String> {
    preset.clone().or_else(|| existing.and_then(|setting| current(setting).clone()))
}

/// Pairs each current item speaker with a template speaker or pack role: same key first, then
/// same display name, then the only member when the item also has a single speaker.
fn auto_match_speakers(
    members: &[(&str, Option<&str>)], existing: &HashMap<String, ItemSpeakerSetting>,
    current_speakers: &HashSet<String>,
) -> Vec<(String, String)> {
    let mut by_name: HashMap<String, &str> = HashMap::new();
    for &(key, display_name) in members {
        let token = display_name.map(jobs::normalize_match_token).unwrap_or_default();
        if !token.is_empty() {
            by_name.entry(token).or_insert(key);
        }
    }
    let only_member = if members.len() == 1 { Some(members[0].0) } else { None };
    let mut current: Vec<&String> = current_speakers.iter().collect();
    current.sort();
    let mut used = HashSet::new();
    let mut mappings = Vec::new();
    for item_speaker_key in current {
        let label = existing.get(item_speaker_key).and_then(|setting| setting.display_name.as_deref())
            .unwrap_or(item_speaker_key);
        let mapped = members.iter().map(|(key, _)| *key).find(|key| *key == item_speaker_key.as_str())
            .or_else(|| by_name.get(&jobs::normalize_match_token(label)).copied())
            .or_else(|| if current_speakers.len() == 1 { only_member } else { None });
        let Some(member_key) = mapped else { continue };
        if used.insert(member_key) {
            mappings.push((item_speaker_key.clone(), member_key.to_owned()));
        }
    }
    mappings
}

impl SurrealTrial {
    /// Runs one atomic write and returns the value of its closing `RETURN`.
    fn voice_preset_transaction(&self, body: &str, params: Value) -> Result<bool, String> {
        let mut results = self.query(&transaction(body), params)?;
        results.pop();
        Ok(results.pop().ok_or("Missing voice preset write result")? == Value::Bool(true))
    }

    fn voice_template_speaker_state(
        &self, template_id: &str, speaker_key: &str,
    ) -> Result<StoredSpeakerState, String> {
        let fields = bound(json!({"template_id": template_id, "speaker_key": speaker_key}))?;
        self.localization_query(&decoded(TEMPLATE_SPEAKER_STATE), json!({"bound": fields}))
    }

    fn voice_preset_item_speakers(&self, item_id: &str) -> Result<HashMap<String, ItemSpeakerSetting>, String> {
        Ok(self.desktop_localization_speakers(item_id)?.into_iter()
            .map(|setting| (setting.speaker_key.clone(), setting)).collect())
    }

    fn voice_preset_seed_item_plan(
        &self, item_id: &str, default: &ReusableVoicePlanDefault, source_note: &str,
    ) -> Result<(), String> {
        self.desktop_localization_voice_plan_upsert(item_id, ItemVoicePlanUpsert {
            goal: Some(default.goal.clone()),
            preferred_backend_id: default.preferred_backend_id.clone(),
            fallback_backend_id: default.fallback_backend_id.clone(),
            selected_candidate_id: None,
            selected_variant_label: default.selected_variant_label.clone(),
            notes: voice_plans::combine_note_parts(Some(source_note), default.notes.as_deref()),
        })?;
        Ok(())
    }

    fn set_voice_preset_default(
        &self, table: &str, preset_id: &str, default: Option<&ReusableVoicePlanDefault>,
    ) -> Result<bool, String> {
        let mut fields = json!({"preset_id": preset_id});
        reusable_default_fields(&mut fields, default);
        let sql = decoded(&SET_PRESET_DEFAULT.replace("{table}", table));
        let _guard = self.lock_trial_work()?;
        let updated: Vec<Value> = self.localization_query(&sql, json!({"bound": bound(fields)?, "now": now_ms()}))?;
        Ok(!updated.is_empty())
    }

    pub fn desktop_voice_cast_packs_get(&self, pack_id: &str) -> Result<VoiceCastPackDetail, String> {
        let pack_id = pack_id.trim();
        if pack_id.is_empty() {
            return Err("pack_id is empty".into());
        }
        let sql = decoded(&format!(
            "{CAST_PACK_ROLES}\nLET $packs = SELECT {PRESET_COLUMNS} FROM voice_cast_pack \
             WHERE vv_id = $p.pack_id LIMIT 1;\nRETURN {{ pack: $packs[0], roles: $roles }};"
        ));
        #[derive(Deserialize)]
        struct Stored {
            pack: Option<StoredVoicePreset>,
            roles: Vec<VoiceCastPackRole>,
        }
        let stored: Stored = self.localization_query(&sql, json!({"bound": bound(json!({"pack_id": pack_id}))?}))?;
        let mut pack = stored.pack.ok_or("Query returned no rows")?.into_cast_pack();
        pack.role_count = stored.roles.len();
        Ok(VoiceCastPackDetail { pack, roles: stored.roles })
    }

    pub fn desktop_voice_templates_create_from_item(
        &self, paths: &AppPaths, item_id: &str, name: &str,
    ) -> Result<VoiceTemplateDetail, String> {
        let item_id = item_id.trim();
        if item_id.is_empty() {
            return Err("item_id is empty".into());
        }
        let name = name.trim();
        if name.is_empty() {
            return Err("template name is empty".into());
        }
        let item_speakers = self.desktop_localization_speakers(item_id)?;
        if item_speakers.is_empty() {
            return Err("no speaker settings found for item".into());
        }

        let template_id = Uuid::new_v4().to_string();
        let discard_folder = || {
            if let Ok(Some(directory)) = owned_template_directory(paths, &template_id) {
                let _ = std::fs::remove_dir_all(directory);
            }
        };
        let profiles_dir = template_profiles_directory(paths, &template_id)?;
        let copied: Result<Vec<Vec<VoiceTemplateReference>>, String> = item_speakers.iter().map(|speaker| {
            let references = voice_templates::copy_template_references(
                &profiles_dir, &speaker.speaker_key, &speaker.tts_voice_profile_paths,
            ).map_err(|error| error.to_string())?;
            for reference in &references {
                localization_profile_file(paths, &reference.path)?;
            }
            Ok(references)
        }).collect();
        let rows = copied.and_then(|copied| {
            let now = now_ms();
            let template = bound(json!({
                "id": localization_record_key(&[&template_id])?, "vv_id": template_id, "name": name,
                "goal": null, "preferred_backend_id": null, "fallback_backend_id": null,
                "selected_variant_label": null, "notes": null, "created_at_ms": now, "updated_at_ms": now,
            }))?;
            let mut speaker_rows = Vec::with_capacity(item_speakers.len());
            let mut reference_rows = Vec::new();
            for (speaker, references) in item_speakers.iter().zip(&copied) {
                let reference_paths: Vec<String> = references.iter().map(|reference| reference.path.clone()).collect();
                speaker_rows.push(bound(json!({
                    "id": localization_record_key(&[&template_id, &speaker.speaker_key])?,
                    "template_id": template_id, "speaker_key": speaker.speaker_key,
                    "display_name": speaker.display_name, "tts_voice_id": speaker.tts_voice_id,
                    "tts_voice_profile_path": reference_paths.first(),
                    "tts_voice_profile_paths_json": speakers::encode_profile_paths(&reference_paths),
                    "style_preset": speaker.style_preset, "prosody_preset": speaker.prosody_preset,
                    "pronunciation_overrides": speaker.pronunciation_overrides,
                    "render_mode": speaker.render_mode, "subtitle_prosody_mode": speaker.subtitle_prosody_mode,
                    "created_at_ms": now, "updated_at_ms": now,
                }))?);
                for reference in references {
                    reference_rows.push(reference_row(&template_id, reference)?);
                }
            }
            Ok(json!({"template": template, "speakers": speaker_rows, "references": reference_rows}))
        });
        let rows = match rows {
            Ok(rows) => rows,
            Err(error) => {
                discard_folder();
                return Err(error);
            }
        };

        let published = self.lock_trial_work()
            .and_then(|_guard| self.voice_preset_transaction(CREATE_TEMPLATE, rows));
        if let Err(error) = published {
            // The copied clips go only when the store confirms that no template row was written.
            let fields = bound(json!({"template_id": template_id}))?;
            let stored: Result<Vec<Value>, String> =
                self.localization_query(&decoded(TEMPLATE_EXISTS), json!({"bound": fields}));
            match stored {
                Ok(rows) if rows.is_empty() => {
                    discard_folder();
                    return Err(error);
                }
                Ok(_) => {}
                Err(_) => return Err(error),
            }
        }
        self.desktop_voice_templates_get(paths, &template_id)
    }

    pub fn desktop_voice_templates_update_speaker(
        &self, paths: &AppPaths, template_id: &str, speaker_key: &str, update: VoiceTemplateSpeakerUpdate,
    ) -> Result<VoiceTemplateDetail, String> {
        let template_id = template_id.trim();
        let speaker_key = speaker_key.trim();
        if template_id.is_empty() || speaker_key.is_empty() {
            return Err("template_id or speaker_key is empty".into());
        }
        let normalize = speakers::normalize_optional_string;
        let fields = bound(json!({
            "template_id": template_id, "speaker_key": speaker_key,
            "display_name": normalize(update.display_name), "tts_voice_id": normalize(update.tts_voice_id),
            "style_preset": normalize(update.style_preset), "prosody_preset": normalize(update.prosody_preset),
            "pronunciation_overrides": normalize(update.pronunciation_overrides),
            "render_mode": normalize(update.render_mode),
            "subtitle_prosody_mode": normalize(update.subtitle_prosody_mode),
        }))?;
        let updated = self.lock_trial_work().and_then(|_guard| {
            self.voice_preset_transaction(UPDATE_TEMPLATE_SPEAKER, json!({"bound": fields, "now": now_ms()}))
        })?;
        if !updated {
            return Err(format!("template speaker not found: {template_id}/{speaker_key}"));
        }
        self.desktop_voice_templates_get(paths, template_id)
    }

    /// Removes the template's rows and its own profile folder. A template that a cast pack
    /// still uses is refused, as the SQLite foreign key did.
    pub fn desktop_voice_templates_delete(&self, paths: &AppPaths, template_id: &str) -> Result<(), String> {
        let template_id = template_id.trim();
        if template_id.is_empty() {
            return Err("template_id is empty".into());
        }
        let fields = bound(json!({"template_id": template_id}))?;
        let deleted = self.lock_trial_work()
            .and_then(|_guard| self.voice_preset_transaction(DELETE_TEMPLATE, json!({"bound": fields})))?;
        if !deleted {
            return Err("voice template is still used by a cast pack; delete that cast pack first".into());
        }
        if let Some(directory) = owned_template_directory(paths, template_id)? {
            std::fs::remove_dir_all(directory).map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    pub fn desktop_voice_templates_add_reference(
        &self, paths: &AppPaths, template_id: &str, speaker_key: &str, source_path: &str, label: Option<String>,
    ) -> Result<VoiceTemplateDetail, String> {
        let template_id = template_id.trim();
        let speaker_key = speaker_key.trim();
        let source_path = source_path.trim();
        if template_id.is_empty() || speaker_key.is_empty() || source_path.is_empty() {
            return Err("template_id, speaker_key, or source_path is empty".into());
        }
        let state = self.voice_template_speaker_state(template_id, speaker_key)?;
        if !state.speaker_exists {
            return Err(format!("template speaker not found: {template_id}/{speaker_key}"));
        }

        // The clip is copied before the writer lock is taken; the lock then re-reads the speaker.
        let profiles_dir = template_profiles_directory(paths, template_id)?;
        let mut copied = voice_templates::copy_single_template_reference(
            &profiles_dir, speaker_key, source_path, label, state.next_sort_order(),
        ).map_err(|error| error.to_string())?;
        if let Err(error) = localization_profile_file(paths, &copied.path) {
            let _ = std::fs::remove_file(&copied.path);
            return Err(error);
        }

        let published = self.lock_trial_work().and_then(|_guard| {
            let state = self.voice_template_speaker_state(template_id, speaker_key)?;
            copied.sort_order = state.next_sort_order();
            let mut reference_paths: Vec<String> = state.references.into_iter().map(|reference| reference.path).collect();
            reference_paths.push(copied.path.clone());
            let fields = bound(json!({
                "template_id": template_id, "speaker_key": speaker_key,
                "primary_path": reference_paths.first(),
                "paths_json": speakers::encode_profile_paths(&reference_paths),
            }))?;
            self.voice_preset_transaction(PUBLISH_TEMPLATE_REFERENCE, json!({
                "bound": fields, "reference": reference_row(template_id, &copied)?, "now": now_ms(),
            }))
        });
        match published {
            Ok(true) => {}
            Ok(false) => {
                remove_owned_reference_file(paths, template_id, &copied.path);
                return Err(format!(
                    "template speaker disappeared before reference commit: {template_id}/{speaker_key}"
                ));
            }
            Err(error) => {
                // The copied clip goes only when the store confirms that its row was not written.
                let Ok(state) = self.voice_template_speaker_state(template_id, speaker_key) else {
                    return Err(error);
                };
                if !state.references.iter().any(|reference| reference.reference_id == copied.reference_id) {
                    remove_owned_reference_file(paths, template_id, &copied.path);
                    return Err(error);
                }
            }
        }
        self.desktop_voice_templates_get(paths, template_id)
    }

    pub fn desktop_voice_templates_remove_reference(
        &self, paths: &AppPaths, template_id: &str, speaker_key: &str, reference_id: &str,
    ) -> Result<VoiceTemplateDetail, String> {
        let template_id = template_id.trim();
        let speaker_key = speaker_key.trim();
        let reference_id = reference_id.trim();
        if template_id.is_empty() || speaker_key.is_empty() || reference_id.is_empty() {
            return Err("template_id, speaker_key, or reference_id is empty".into());
        }
        let removed_path = self.lock_trial_work().and_then(|_guard| {
            let mut references = self.voice_template_speaker_state(template_id, speaker_key)?.references;
            let position = references.iter().position(|reference| reference.reference_id == reference_id)
                .ok_or("Query returned no rows")?;
            let removed = references.remove(position);
            let remaining: Vec<String> = references.into_iter().map(|reference| reference.path).collect();
            let fields = bound(json!({
                "template_id": template_id, "speaker_key": speaker_key, "reference_id": reference_id,
                "primary_path": remaining.first(), "paths_json": speakers::encode_profile_paths(&remaining),
            }))?;
            if !self.voice_preset_transaction(WITHDRAW_TEMPLATE_REFERENCE, json!({"bound": fields, "now": now_ms()}))? {
                return Err("Query returned no rows".into());
            }
            Ok(removed.path)
        })?;
        remove_owned_reference_file(paths, template_id, &removed_path);
        self.desktop_voice_templates_get(paths, template_id)
    }

    pub fn desktop_voice_templates_apply_to_item(
        &self, paths: &AppPaths, item_id: &str, template_id: &str,
        mappings: &[VoiceTemplateApplyMapping], seed_voice_plan: bool,
    ) -> Result<Vec<ItemSpeakerSetting>, String> {
        let item_id = item_id.trim();
        if item_id.is_empty() {
            return Err("item_id is empty".into());
        }
        let template_id = template_id.trim();
        if template_id.is_empty() {
            return Err("template_id is empty".into());
        }
        if mappings.is_empty() {
            return Err("no speaker mappings were provided".into());
        }

        let detail = self.desktop_voice_templates_get(paths, template_id)?;
        let existing_by_key = self.voice_preset_item_speakers(item_id)?;
        let mut seen_item_keys = HashSet::new();
        let mut resolved = Vec::with_capacity(mappings.len());
        for mapping in mappings {
            let item_speaker_key = mapping.item_speaker_key.trim();
            let template_speaker_key = mapping.template_speaker_key.trim();
            if item_speaker_key.is_empty() || template_speaker_key.is_empty() {
                return Err("speaker mapping contains an empty key".into());
            }
            if !seen_item_keys.insert(item_speaker_key) {
                return Err(format!("duplicate mapping for item speaker {item_speaker_key}"));
            }
            let template_speaker = detail.speakers.iter()
                .find(|speaker| speaker.speaker_key == template_speaker_key)
                .ok_or_else(|| format!("template speaker not found: {template_speaker_key}"))?;
            resolved.push((item_speaker_key, template_speaker));
        }
        for (item_speaker_key, speaker) in resolved {
            let existing = existing_by_key.get(item_speaker_key);
            self.desktop_localization_speaker_upsert(item_id, item_speaker_key, DesktopSpeakerUpdate {
                display_name: layered(&speaker.display_name, existing, |value| &value.display_name),
                voice_profile_id: existing.and_then(|value| value.voice_profile_id.clone()),
                tts_voice_id: layered(&speaker.tts_voice_id, existing, |value| &value.tts_voice_id),
                tts_voice_profile_path: layered(
                    &speaker.tts_voice_profile_path, existing, |value| &value.tts_voice_profile_path,
                ),
                tts_voice_profile_paths: Some(if speaker.tts_voice_profile_paths.is_empty() {
                    existing.map(|value| value.tts_voice_profile_paths.clone()).unwrap_or_default()
                } else {
                    speaker.tts_voice_profile_paths.clone()
                }),
                style_preset: layered(&speaker.style_preset, existing, |value| &value.style_preset),
                prosody_preset: layered(&speaker.prosody_preset, existing, |value| &value.prosody_preset),
                pronunciation_overrides: layered(
                    &speaker.pronunciation_overrides, existing, |value| &value.pronunciation_overrides,
                ),
                render_mode: layered(&speaker.render_mode, existing, |value| &value.render_mode),
                subtitle_prosody_mode: layered(
                    &speaker.subtitle_prosody_mode, existing, |value| &value.subtitle_prosody_mode,
                ),
            })?;
        }

        if seed_voice_plan {
            if let Some(default) = detail.template.voice_plan_default.as_ref() {
                let source_note = format!("Seeded from voice template \"{}\".", detail.template.name);
                self.voice_preset_seed_item_plan(item_id, default, &source_note)?;
            }
        }
        self.desktop_localization_speakers(item_id)
    }

    pub fn desktop_voice_templates_set_voice_plan_default(
        &self, paths: &AppPaths, template_id: &str, default: Option<&ReusableVoicePlanDefault>,
    ) -> Result<VoiceTemplateDetail, String> {
        let template_id = template_id.trim();
        if template_id.is_empty() {
            return Err("template_id is empty".into());
        }
        if !self.set_voice_preset_default("voice_template", template_id, default)? {
            return Err(format!("voice template not found: {template_id}"));
        }
        self.desktop_voice_templates_get(paths, template_id)
    }

    pub fn desktop_voice_templates_promote_benchmark_candidate_default(
        &self, paths: &AppPaths, template_id: &str, item_id: &str, track_id: &str,
        goal: Option<&str>, candidate_id: &str,
    ) -> Result<VoiceTemplateDetail, String> {
        let default = benchmark_candidate_default(paths, item_id, track_id, goal, candidate_id)?;
        self.desktop_voice_templates_set_voice_plan_default(paths, template_id, Some(&default))
    }

    pub fn desktop_voice_cast_packs_create_from_template(
        &self, paths: &AppPaths, template_id: &str, name: &str,
    ) -> Result<VoiceCastPackDetail, String> {
        let template_id = template_id.trim();
        let name = name.trim();
        if name.is_empty() {
            return Err("cast pack name is empty".into());
        }
        if template_id.is_empty() {
            return Err("template_id is empty".into());
        }
        let template = self.desktop_voice_templates_get(paths, template_id)?;
        if template.speakers.is_empty() {
            return Err("template has no speakers".into());
        }

        let pack_id = Uuid::new_v4().to_string();
        let now = now_ms();
        let mut pack = json!({
            "id": localization_record_key(&[&pack_id])?, "vv_id": pack_id, "name": name,
            "created_at_ms": now, "updated_at_ms": now,
        });
        reusable_default_fields(&mut pack, template.template.voice_plan_default.as_ref());
        let mut used_role_keys = HashSet::new();
        let mut roles = Vec::with_capacity(template.speakers.len());
        for (index, speaker) in template.speakers.iter().enumerate() {
            let role_key = voice_cast_packs::unique_role_key(
                &mut used_role_keys, speaker.display_name.as_deref().unwrap_or(&speaker.speaker_key),
            );
            roles.push(bound(json!({
                "id": localization_record_key(&[&pack_id, &role_key])?, "pack_id": pack_id,
                "role_key": role_key, "display_name": speaker.display_name, "template_id": template_id,
                "template_speaker_key": speaker.speaker_key, "style_preset": speaker.style_preset,
                "prosody_preset": speaker.prosody_preset,
                "pronunciation_overrides": speaker.pronunciation_overrides,
                "render_mode": speaker.render_mode, "subtitle_prosody_mode": speaker.subtitle_prosody_mode,
                "sort_order": index, "created_at_ms": now, "updated_at_ms": now,
            }))?);
        }
        let params = json!({
            "pack": bound(pack)?, "roles": roles, "bound": bound(json!({"template_id": template_id}))?,
        });
        let created = self.lock_trial_work()
            .and_then(|_guard| self.voice_preset_transaction(CREATE_CAST_PACK, params))?;
        if !created {
            return Err("voice template changed while the cast pack was being created; try again".into());
        }
        self.desktop_voice_cast_packs_get(&pack_id)
    }

    pub fn desktop_voice_cast_packs_update(&self, pack_id: &str, name: &str) -> Result<VoiceCastPackDetail, String> {
        let pack_id = pack_id.trim();
        let name = name.trim();
        if name.is_empty() {
            return Err("cast pack name is empty".into());
        }
        if pack_id.is_empty() {
            return Err("pack_id is empty".into());
        }
        let fields = bound(json!({"pack_id": pack_id, "name": name}))?;
        let updated: Vec<Value> = self.lock_trial_work().and_then(|_guard| {
            self.localization_query(&decoded(RENAME_CAST_PACK), json!({"bound": fields, "now": now_ms()}))
        })?;
        if updated.is_empty() {
            return Err(format!("cast pack not found: {pack_id}"));
        }
        self.desktop_voice_cast_packs_get(pack_id)
    }

    /// Removes the pack row and its role rows only; templates and their clips are untouched.
    pub fn desktop_voice_cast_packs_delete(&self, pack_id: &str) -> Result<(), String> {
        let pack_id = pack_id.trim();
        if pack_id.is_empty() {
            return Err("pack_id is empty".into());
        }
        let fields = bound(json!({"pack_id": pack_id}))?;
        self.lock_trial_work()
            .and_then(|_guard| self.voice_preset_transaction(DELETE_CAST_PACK, json!({"bound": fields})))?;
        Ok(())
    }

    pub fn desktop_voice_cast_packs_apply_to_item(
        &self, paths: &AppPaths, item_id: &str, pack_id: &str,
        mappings: &[VoiceCastPackApplyMapping], seed_voice_plan: bool,
    ) -> Result<Vec<ItemSpeakerSetting>, String> {
        let item_id = item_id.trim();
        let pack_id = pack_id.trim();
        if item_id.is_empty() || pack_id.is_empty() {
            return Err("item_id or pack_id is empty".into());
        }
        if mappings.is_empty() {
            return Err("no pack mappings were provided".into());
        }

        let detail = self.desktop_voice_cast_packs_get(pack_id)?;
        let mut seen_item_keys = HashSet::new();
        let mut resolved = Vec::with_capacity(mappings.len());
        let mut template_mappings = Vec::with_capacity(mappings.len());
        for mapping in mappings {
            let item_speaker_key = mapping.item_speaker_key.trim();
            let pack_role_key = mapping.pack_role_key.trim();
            if item_speaker_key.is_empty() || pack_role_key.is_empty() {
                return Err("pack mapping contains an empty key".into());
            }
            if !seen_item_keys.insert(item_speaker_key) {
                return Err(format!("duplicate mapping for item speaker {item_speaker_key}"));
            }
            let role = detail.roles.iter().find(|role| role.role_key == pack_role_key)
                .ok_or_else(|| format!("pack role not found: {pack_role_key}"))?;
            template_mappings.push(VoiceTemplateApplyMapping {
                item_speaker_key: item_speaker_key.to_owned(),
                template_speaker_key: role.template_speaker_key.clone(),
            });
            resolved.push((item_speaker_key, role));
        }
        let template_id = &detail.roles.first().ok_or("cast pack has no roles")?.template_id;
        self.desktop_voice_templates_apply_to_item(paths, item_id, template_id, &template_mappings, false)?;

        let existing_by_key = self.voice_preset_item_speakers(item_id)?;
        for (item_speaker_key, role) in resolved {
            let existing = existing_by_key.get(item_speaker_key);
            self.desktop_localization_speaker_upsert(item_id, item_speaker_key, DesktopSpeakerUpdate {
                display_name: layered(&role.display_name, existing, |value| &value.display_name),
                voice_profile_id: existing.and_then(|value| value.voice_profile_id.clone()),
                tts_voice_id: existing.and_then(|value| value.tts_voice_id.clone()),
                tts_voice_profile_path: existing.and_then(|value| value.tts_voice_profile_path.clone()),
                tts_voice_profile_paths: Some(
                    existing.map(|value| value.tts_voice_profile_paths.clone()).unwrap_or_default(),
                ),
                style_preset: layered(&role.style_preset, existing, |value| &value.style_preset),
                prosody_preset: layered(&role.prosody_preset, existing, |value| &value.prosody_preset),
                pronunciation_overrides: layered(
                    &role.pronunciation_overrides, existing, |value| &value.pronunciation_overrides,
                ),
                render_mode: layered(&role.render_mode, existing, |value| &value.render_mode),
                subtitle_prosody_mode: layered(
                    &role.subtitle_prosody_mode, existing, |value| &value.subtitle_prosody_mode,
                ),
            })?;
        }

        if seed_voice_plan {
            if let Some(default) = detail.pack.voice_plan_default.as_ref() {
                let source_note = format!("Seeded from cast pack \"{}\".", detail.pack.name);
                self.voice_preset_seed_item_plan(item_id, default, &source_note)?;
            }
        }
        self.desktop_localization_speakers(item_id)
    }

    pub fn desktop_voice_cast_packs_set_voice_plan_default(
        &self, pack_id: &str, default: Option<&ReusableVoicePlanDefault>,
    ) -> Result<VoiceCastPackDetail, String> {
        let pack_id = pack_id.trim();
        if pack_id.is_empty() {
            return Err("pack_id is empty".into());
        }
        if !self.set_voice_preset_default("voice_cast_pack", pack_id, default)? {
            return Err(format!("cast pack not found: {pack_id}"));
        }
        self.desktop_voice_cast_packs_get(pack_id)
    }

    pub fn desktop_voice_cast_packs_promote_benchmark_candidate_default(
        &self, paths: &AppPaths, pack_id: &str, item_id: &str, track_id: &str,
        goal: Option<&str>, candidate_id: &str,
    ) -> Result<VoiceCastPackDetail, String> {
        let default = benchmark_candidate_default(paths, item_id, track_id, goal, candidate_id)?;
        self.desktop_voice_cast_packs_set_voice_plan_default(pack_id, Some(&default))
    }

    /// Applies a template to the item speakers it auto-matches; returns how many it matched.
    fn auto_apply_voice_template(
        &self, paths: &AppPaths, item_id: &str, template_id: &str,
        current_speakers: &HashSet<String>, seed_voice_plan: bool,
    ) -> Result<usize, String> {
        let detail = self.desktop_voice_templates_get(paths, template_id)?;
        let members: Vec<_> = detail.speakers.iter()
            .map(|speaker| (speaker.speaker_key.as_str(), speaker.display_name.as_deref())).collect();
        let mappings: Vec<_> = auto_match_speakers(&members, &self.voice_preset_item_speakers(item_id)?, current_speakers)
            .into_iter().map(|(item_speaker_key, template_speaker_key)| {
                VoiceTemplateApplyMapping { item_speaker_key, template_speaker_key }
            }).collect();
        if !mappings.is_empty() {
            self.desktop_voice_templates_apply_to_item(paths, item_id, template_id, &mappings, seed_voice_plan)?;
        }
        Ok(mappings.len())
    }

    /// Applies a cast pack to the item speakers it auto-matches; returns how many it matched.
    fn auto_apply_voice_cast_pack(
        &self, paths: &AppPaths, item_id: &str, pack_id: &str, current_speakers: &HashSet<String>,
    ) -> Result<usize, String> {
        let detail = self.desktop_voice_cast_packs_get(pack_id)?;
        let members: Vec<_> = detail.roles.iter()
            .map(|role| (role.role_key.as_str(), role.display_name.as_deref())).collect();
        let mappings: Vec<_> = auto_match_speakers(&members, &self.voice_preset_item_speakers(item_id)?, current_speakers)
            .into_iter().map(|(item_speaker_key, pack_role_key)| {
                VoiceCastPackApplyMapping { item_speaker_key, pack_role_key }
            }).collect();
        if !mappings.is_empty() {
            self.desktop_voice_cast_packs_apply_to_item(paths, item_id, pack_id, &mappings, true)?;
        }
        Ok(mappings.len())
    }

    /// Applies the voice defaults of the item's pipeline preset once, as the SQLite pipeline did
    /// when it continued from an English translation.
    fn voice_preset_apply_pipeline_defaults(
        &self, paths: &AppPaths, item_id: &str, current_speakers: &HashSet<String>,
    ) -> Result<Vec<String>, String> {
        let Some(applied) = config::load_item_localization_pipeline_preset(paths, item_id)
            .map_err(|error| error.to_string())? else { return Ok(Vec::new()) };
        let preset = applied.preset;
        let template_id = preset.default_voice_template_id.as_deref();
        let pack_id = preset.default_voice_cast_pack_id.as_deref();
        if applied.voice_defaults_applied || (template_id.is_none() && pack_id.is_none())
            || current_speakers.is_empty() {
            return Ok(Vec::new());
        }
        let name = &preset.name;
        let mut notes = Vec::new();
        if let Some(template_id) = template_id {
            notes.push(match self.auto_apply_voice_template(
                paths, item_id, template_id, current_speakers, pack_id.is_none(),
            )? {
                0 => format!("Pipeline preset '{name}' selected voice template {template_id}, but no speakers auto-matched."),
                count => format!("Pipeline preset '{name}' applied voice template {template_id} to {count} speaker(s)."),
            });
        }
        if let Some(pack_id) = pack_id {
            notes.push(match self.auto_apply_voice_cast_pack(paths, item_id, pack_id, current_speakers)? {
                0 => format!("Pipeline preset '{name}' selected voice cast pack {pack_id}, but no roles auto-matched."),
                count => format!("Pipeline preset '{name}' applied voice cast pack {pack_id} to {count} speaker(s)."),
            });
        }
        config::mark_item_localization_pipeline_voice_defaults_applied(paths, item_id)
            .map_err(|error| error.to_string())?;
        Ok(notes)
    }

    /// Batch dubbing: applies the chosen template and cast pack to each item, then starts that
    /// item's Localization run in dub mode. Every item gets its own run, so its jobs carry that
    /// run's ID as `batch_id`; the summary `batch_id` only names this submission.
    pub fn desktop_enqueue_localization_batch(
        &self, paths: &AppPaths, request: LocalizationBatchRequest,
    ) -> Result<LocalizationBatchQueueSummary, String> {
        let item_ids = jobs::normalize_localization_batch_item_ids(request.item_ids)
            .map_err(|error| error.to_string())?;
        if item_ids.is_empty() {
            return Err("choose at least one item for batch dubbing".into());
        }
        let separation_backend = jobs::normalize_separation_backend(request.separation_backend.as_deref());
        let mut items = Vec::with_capacity(item_ids.len());
        for item_id in item_ids {
            let item = self.desktop_get_library_items(std::slice::from_ref(&item_id))?.pop()
                .ok_or("Localization item not found")?;
            let tracks = self.desktop_localization_tracks(&item.id)?;
            let track = tracks.iter().filter(|track| english_translation(track)).max_by_key(|track| track.version)
                .or_else(|| tracks.iter().filter(|track| track.kind == "source").max_by_key(|track| track.version));
            let mut result = LocalizationBatchItemResult {
                item_id: item.id.clone(), title: item.title, track_id: track.map(|track| track.id.clone()),
                applied_mapping_count: 0, warnings: Vec::new(), queued_jobs: Vec::new(),
            };
            let Some(track) = track else {
                result.warnings.push("No subtitle track found for this item.".into());
                items.push(result);
                continue;
            };

            let document = self.desktop_localization_load_track(paths, &track.id)?;
            let current_speakers: HashSet<String> = document.segments.iter()
                .filter_map(|segment| segment.speaker.as_deref()).map(str::trim)
                .filter(|speaker| !speaker.is_empty()).map(str::to_owned).collect();
            if let Some(template_id) = request.template_id.as_deref() {
                match self.auto_apply_voice_template(
                    paths, &item.id, template_id, &current_speakers, request.cast_pack_id.is_none(),
                )? {
                    0 => result.warnings.push("Template selected, but no speakers auto-matched on this item.".into()),
                    count => result.applied_mapping_count += count,
                }
            }
            if let Some(pack_id) = request.cast_pack_id.as_deref() {
                match self.auto_apply_voice_cast_pack(paths, &item.id, pack_id, &current_speakers)? {
                    0 => result.warnings.push("Cast pack selected, but no roles auto-matched on this item.".into()),
                    count => result.applied_mapping_count += count,
                }
            }

            let raw_segments = document.segments.len();
            let usable_segments = subtitles::usable_segment_count(&document);
            if usable_segments == 0 {
                result.warnings.push(format!(
                    "The {} track contains no usable subtitle segments ({}; raw segments: {raw_segments}; usable segments: {usable_segments}). Re-run the failed prerequisite stage before continuing localization.",
                    track.kind, jobs::empty_transcript_reason(raw_segments, usable_segments),
                ));
                items.push(result);
                continue;
            }
            let mut notes = if english_translation(track) {
                self.voice_preset_apply_pipeline_defaults(paths, &item.id, &current_speakers)?
            } else {
                Vec::new()
            };
            let run = self.desktop_start_localization_run(paths, LocalizationRunRequest {
                item_id: item.id, asr_lang: None, separation_backend: separation_backend.clone(),
                output_mode: Some("dub".into()), queue_export_pack: request.queue_export_pack,
                queue_qc: request.queue_qc, speaker_count: DiarizationSpeakerCountRequest::default(),
            })?;
            // A start that returns both a job and a note found the item's run already active:
            // nothing new was queued for it.
            if run.notes.is_empty() {
                result.queued_jobs = run.queued_jobs;
            }
            notes.extend(run.notes);
            if result.queued_jobs.is_empty() {
                result.warnings.extend(notes);
            }
            items.push(result);
        }

        Ok(LocalizationBatchQueueSummary {
            batch_id: Uuid::new_v4().to_string(),
            queued_jobs_total: items.iter().map(|item| item.queued_jobs.len()).sum(),
            items,
        })
    }
}
