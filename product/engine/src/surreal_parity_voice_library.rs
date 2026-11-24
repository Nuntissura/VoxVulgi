//! WP-0353 command parity (voice_library): SurrealDB store operations for the desktop commands in
//! `product/desktop/src-tauri/src/surreal_desktop_commands_voice_library.rs`.
//!
//! Voice library rows keep the migrated SQLite shape: `voice_library_profile` is keyed by the
//! profile id and `voice_library_reference` by `(profile_id, reference_id)`, both through the
//! migration's record-key hash. Reference audio stays on disk under
//! `voice_library/<profile_id>/references/` inside the profile.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::jobs::{self, dub_render, VoiceAudioStats};
use crate::paths::AppPaths;
use crate::speakers::ItemSpeakerSetting;
use crate::subtitle_tracks::{self, SubtitleTrackRow};
use crate::subtitles::SubtitleDocument;
use crate::surreal_desktop_localization::{
    bind_literal_text_fields, identifier_binding, localization_owned_directory, localization_profile_file,
    localization_record_key, ordinary_path, profile_root, reject_reparse, DesktopSpeakerUpdate,
};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::now_ms;
use crate::voice_backends::VoiceBackendRecommendation;
use crate::voice_benchmarks;
use crate::voice_library::{
    self, VoiceLibraryProfile, VoiceLibraryProfileDetail, VoiceLibraryProfileUpdate, VoiceLibraryReference,
    VoiceLibrarySuggestion,
};
use crate::voice_plans::{ItemVoicePlan, ItemVoicePlanUpsert};
use crate::voice_reference_candidates::{
    self, VoiceReferenceCandidateGenerationRequest, VoiceReferenceCandidateReport, VoiceReferenceSource,
};
use crate::voice_reference_curation::{
    self, AnalyzedReference, VoiceReferenceCurationEntry, VoiceReferenceCurationReport,
};

/// Serializes voice-library mutations (file copy plus store write) inside this process.
static VOICE_LIBRARY_MUTATION: Mutex<()> = Mutex::new(());

/// Strings travel with the `~` sentinel so SurrealDB keeps them as text; see `bind_literal_text_fields`.
const DECODE_ROW: &str = r#"
LET $decode = |$row| object::from_entries(object::entries($row).map(|$field| [
    $field[0], IF type::is_string($field[1]) {
        IF string::starts_with($field[1], '~') { string::slice($field[1], 1) } ELSE { $field[1] }
    } ELSE { $field[1] }
]));
"#;

// These two reads mirror `desktop_voice_library_list` / `desktop_voice_library_get`. They are kept
// here because the shared `VOICE_COLUMNS` list those readers select currently yields `+`-prefixed
// field names for three columns, so they cannot decode a stored profile.
const PROFILE_LIST: &str = r#"
LET $profiles = SELECT vv_id AS id, kind, name, description, display_name, tts_voice_id,
        tts_voice_profile_path, tts_voice_profile_paths_json, style_preset, prosody_preset,
        pronunciation_overrides, render_mode, subtitle_prosody_mode, created_at_ms, updated_at_ms,
        '' AS dir_path
    FROM voice_library_profile WHERE $kind = NULL OR $kind = NONE OR kind = $kind;
RETURN $profiles.map(|$profile| {
    LET $counts = SELECT VALUE count() FROM voice_library_reference
        WHERE profile_id = $profile.id GROUP ALL;
    RETURN object::extend($profile, { reference_count: $counts[0] ?? 0 });
});
"#;

const PROFILE_DETAIL: &str = r#"
LET $id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
LET $profiles = SELECT vv_id AS id, kind, name, description, display_name, tts_voice_id,
        tts_voice_profile_path, tts_voice_profile_paths_json, style_preset, prosody_preset,
        pronunciation_overrides, render_mode, subtitle_prosody_mode, created_at_ms, updated_at_ms,
        '' AS dir_path, 0 AS reference_count
    FROM voice_library_profile WHERE vv_id = $id LIMIT 1;
LET $references = SELECT profile_id, reference_id, label, path, sort_order, created_at_ms, updated_at_ms
    FROM voice_library_reference WHERE profile_id = $id ORDER BY sort_order ASC, created_at_ms ASC;
RETURN { profile: $profiles[0], references: $references };
"#;

const CREATE_PROFILE: &str = r#"
LET $new = $decode($profile);
LET $existing = SELECT VALUE id FROM voice_library_profile WHERE vv_id = $new.vv_id LIMIT 1;
IF array::len($existing) > 0 { THROW 'Voice library profile already exists'; };
CREATE type::record('voice_library_profile', $profile_key) CONTENT $new RETURN NONE;
FOR $reference IN $references {
    CREATE type::record('voice_library_reference', $reference.key) CONTENT $decode($reference.row) RETURN NONE;
};
"#;

const UPDATE_PROFILE: &str = r#"
LET $id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
LET $existing = SELECT VALUE id FROM voice_library_profile WHERE vv_id = $id LIMIT 1;
IF array::len($existing) = 0 { THROW 'Voice library profile not found'; };
UPDATE $existing[0] MERGE $decode($patch) RETURN NONE;
"#;

const ADD_REFERENCE: &str = r#"
LET $id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
LET $existing = SELECT VALUE id FROM voice_library_profile WHERE vv_id = $id LIMIT 1;
IF array::len($existing) = 0 { THROW 'Voice library profile not found'; };
LET $known = SELECT VALUE reference_id FROM voice_library_reference WHERE profile_id = $id;
IF array::len($known) != $expected_references { THROW 'Voice library references changed before the write'; };
CREATE type::record('voice_library_reference', $reference_key) CONTENT $decode($reference) RETURN NONE;
UPDATE $existing[0] MERGE $decode($patch) RETURN NONE;
"#;

const REMOVE_REFERENCE: &str = r#"
LET $id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
LET $reference_id = IF $reference_uuid { $reference_bound } ELSE { string::slice($reference_bound, 1) };
LET $existing = SELECT VALUE id FROM voice_library_profile WHERE vv_id = $id LIMIT 1;
IF array::len($existing) = 0 { THROW 'Voice library profile not found'; };
LET $known = SELECT VALUE reference_id FROM voice_library_reference WHERE profile_id = $id;
IF array::len($known) != $expected_references { THROW 'Voice library references changed before the write'; };
LET $removed = SELECT VALUE id FROM voice_library_reference
    WHERE profile_id = $id AND reference_id = $reference_id;
IF array::len($removed) != 1 { THROW 'Voice library reference not found'; };
DELETE $removed[0] RETURN NONE;
UPDATE $existing[0] MERGE $decode($patch) RETURN NONE;
"#;

const DELETE_PROFILE: &str = r#"
LET $id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
DELETE voice_library_reference WHERE profile_id = $id RETURN NONE;
DELETE voice_library_profile WHERE vv_id = $id RETURN NONE;
"#;

#[derive(Deserialize)]
struct StoredProfile {
    #[serde(flatten)]
    profile: VoiceLibraryProfile,
    tts_voice_profile_paths_json: Option<String>,
}

impl StoredProfile {
    fn into_profile(self, paths: &AppPaths) -> VoiceLibraryProfile {
        let mut profile = self.profile;
        profile.dir_path = paths.voice_library_profile_dir(&profile.id).to_string_lossy().into_owned();
        profile.tts_voice_profile_paths = voice_library::decode_profile_paths(
            self.tts_voice_profile_paths_json, profile.tts_voice_profile_path.clone(),
        );
        profile
    }
}

#[derive(Deserialize)]
struct StoredProfileState {
    profile: Option<StoredProfile>,
    references: Vec<VoiceLibraryReference>,
}

impl StoredProfileState {
    fn exists(&self) -> bool {
        self.profile.is_some()
    }
}

/// Voice settings a new profile inherits from an item speaker or from the profile it forks.
#[derive(Default)]
struct ProfileVoice {
    display_name: Option<String>,
    tts_voice_id: Option<String>,
    tts_voice_profile_path: Option<String>,
    tts_voice_profile_paths: Vec<String>,
    style_preset: Option<String>,
    prosody_preset: Option<String>,
    pronunciation_overrides: Option<String>,
    render_mode: Option<String>,
    subtitle_prosody_mode: Option<String>,
}

impl SurrealTrial {
    pub fn desktop_voice_library_suggest_for_item(
        &self, paths: &AppPaths, item_id: &str, kind: Option<&str>,
    ) -> Result<Vec<VoiceLibrarySuggestion>, String> {
        let item_id = item_id.trim();
        if item_id.is_empty() {
            return Err("item_id is empty".into());
        }
        let speakers = self.desktop_localization_speakers(item_id)?;
        let profiles = self.voice_library_profiles(paths, kind)?;
        let mut out: Vec<VoiceLibrarySuggestion> = Vec::new();
        for speaker in speakers {
            let current_display_name = voice_library::normalize_non_empty(speaker.display_name.clone());
            let normalized_name = voice_library::normalize_token(current_display_name.as_deref().unwrap_or(""));
            let normalized_key = voice_library::normalize_token(&speaker.speaker_key);
            for profile in &profiles {
                let (score, reason) = if speaker.voice_profile_id.as_deref() == Some(profile.id.as_str()) {
                    (130_i64, "profile already applied")
                } else {
                    let profile_display = voice_library::normalize_token(profile.display_name.as_deref().unwrap_or(""));
                    let profile_name = voice_library::normalize_token(&profile.name);
                    if !normalized_name.is_empty()
                        && (!profile_display.is_empty() && normalized_name == profile_display
                            || normalized_name == profile_name)
                    {
                        (110, "exact display-name match")
                    } else if !normalized_key.is_empty()
                        && (normalized_key == profile_name || normalized_key == profile_display)
                    {
                        (95, "exact speaker-key match")
                    } else if !normalized_name.is_empty()
                        && ((!profile_display.is_empty() && profile_display.contains(&normalized_name))
                            || profile_name.contains(&normalized_name))
                    {
                        (70, "partial display-name match")
                    } else {
                        continue;
                    }
                };
                out.push(VoiceLibrarySuggestion {
                    item_speaker_key: speaker.speaker_key.clone(),
                    current_display_name: current_display_name.clone(),
                    profile_id: profile.id.clone(),
                    profile_kind: profile.kind.clone(),
                    profile_name: profile.name.clone(),
                    profile_display_name: profile.display_name.clone(),
                    score,
                    match_reason: reason.to_string(),
                });
            }
        }
        out.sort_by(|a, b| {
            a.item_speaker_key.cmp(&b.item_speaker_key)
                .then_with(|| b.score.cmp(&a.score))
                .then_with(|| a.profile_name.cmp(&b.profile_name))
        });
        let mut counts: HashMap<String, usize> = HashMap::new();
        out.retain(|suggestion| {
            let count = counts.entry(suggestion.item_speaker_key.clone()).or_insert(0);
            *count += 1;
            *count <= 3
        });
        Ok(out)
    }

    pub fn desktop_voice_library_create(
        &self, paths: &AppPaths, kind: &str, name: &str, description: Option<String>,
    ) -> Result<VoiceLibraryProfileDetail, String> {
        let kind = voice_library::normalize_profile_kind(kind).map_err(|error| error.to_string())?;
        let name = voice_library::normalize_non_empty(Some(name.to_string())).ok_or("profile name is empty")?;
        let _mutation = lock_voice_library()?;
        let profile_id = Uuid::new_v4().to_string();
        new_profile_references_directory(paths, &profile_id)?;
        self.publish_new_voice_profile(
            paths, &profile_id, &kind, &name, voice_library::normalize_non_empty(description),
            ProfileVoice::default(), &[],
        )
    }

    pub fn desktop_voice_library_create_from_item_speaker(
        &self, paths: &AppPaths, item_id: &str, speaker_key: &str, kind: &str, name: &str,
        description: Option<String>,
    ) -> Result<VoiceLibraryProfileDetail, String> {
        let item_id = item_id.trim();
        let speaker_key = speaker_key.trim();
        if item_id.is_empty() || speaker_key.is_empty() {
            return Err("item_id or speaker_key is empty".into());
        }
        let kind = voice_library::normalize_profile_kind(kind).map_err(|error| error.to_string())?;
        let name = voice_library::normalize_non_empty(Some(name.to_string())).ok_or("profile name is empty")?;
        let speaker = self.desktop_localization_speakers(item_id)?.into_iter()
            .find(|setting| setting.speaker_key == speaker_key)
            .ok_or_else(|| format!("speaker not found for item: {item_id}/{speaker_key}"))?;

        let _mutation = lock_voice_library()?;
        let profile_id = Uuid::new_v4().to_string();
        let refs_dir = new_profile_references_directory(paths, &profile_id)?;
        let references = match voice_library::copy_profile_references(&refs_dir, &speaker.tts_voice_profile_paths, None) {
            Ok(references) => references,
            Err(error) => {
                discard_new_profile_directory(paths, &profile_id);
                return Err(error.to_string());
            }
        };
        let voice = ProfileVoice {
            display_name: speaker.display_name,
            tts_voice_id: speaker.tts_voice_id,
            tts_voice_profile_path: speaker.tts_voice_profile_path,
            tts_voice_profile_paths: speaker.tts_voice_profile_paths,
            style_preset: speaker.style_preset,
            prosody_preset: speaker.prosody_preset,
            pronunciation_overrides: speaker.pronunciation_overrides,
            render_mode: speaker.render_mode,
            subtitle_prosody_mode: speaker.subtitle_prosody_mode,
        };
        self.publish_new_voice_profile(
            paths, &profile_id, &kind, &name, voice_library::normalize_non_empty(description), voice, &references,
        )
    }

    pub fn desktop_voice_library_fork(
        &self, paths: &AppPaths, profile_id: &str, name: &str,
    ) -> Result<VoiceLibraryProfileDetail, String> {
        let _mutation = lock_voice_library()?;
        let detail = self.voice_library_detail(paths, profile_id)?;
        let fork_name = voice_library::normalize_non_empty(Some(name.to_string()))
            .ok_or("forked profile name is empty")?;
        let fork_id = Uuid::new_v4().to_string();
        let refs_dir = new_profile_references_directory(paths, &fork_id)?;
        let sources: Vec<String> = detail.references.iter().map(|reference| reference.path.clone()).collect();
        let references = match voice_library::copy_profile_references(&refs_dir, &sources, None) {
            Ok(references) => references,
            Err(error) => {
                discard_new_profile_directory(paths, &fork_id);
                return Err(error.to_string());
            }
        };
        let source = detail.profile;
        let voice = ProfileVoice {
            display_name: source.display_name,
            tts_voice_id: source.tts_voice_id,
            tts_voice_profile_path: source.tts_voice_profile_path,
            tts_voice_profile_paths: source.tts_voice_profile_paths,
            style_preset: source.style_preset,
            prosody_preset: source.prosody_preset,
            pronunciation_overrides: source.pronunciation_overrides,
            render_mode: source.render_mode,
            subtitle_prosody_mode: source.subtitle_prosody_mode,
        };
        self.publish_new_voice_profile(
            paths, &fork_id, &source.kind, &fork_name, source.description, voice, &references,
        )
    }

    pub fn desktop_voice_library_update(
        &self, paths: &AppPaths, profile_id: &str, update: VoiceLibraryProfileUpdate,
    ) -> Result<VoiceLibraryProfileDetail, String> {
        let profile_id = profile_id.trim();
        if profile_id.is_empty() {
            return Err("profile_id is empty".into());
        }
        let normalize = voice_library::normalize_non_empty;
        let mut patch = json!({
            "description": normalize(update.description),
            "display_name": normalize(update.display_name),
            "tts_voice_id": normalize(update.tts_voice_id),
            "style_preset": normalize(update.style_preset),
            "prosody_preset": normalize(update.prosody_preset),
            "pronunciation_overrides": normalize(update.pronunciation_overrides),
            "render_mode": normalize(update.render_mode),
            "subtitle_prosody_mode": normalize(update.subtitle_prosody_mode),
            "updated_at_ms": now_ms(),
        });
        if let Some(name) = normalize(update.name) {
            patch["name"] = json!(name);
        }
        bind_literal_text_fields(&mut patch)?;
        let _mutation = lock_voice_library()?;
        if !self.voice_library_state(profile_id)?.exists() {
            return Err(format!("voice library profile not found: {profile_id}"));
        }
        let mut vars = identifier_binding(profile_id);
        vars["patch"] = patch;
        self.voice_library_write(UPDATE_PROFILE, vars)?;
        self.voice_library_detail(paths, profile_id)
    }

    pub fn desktop_voice_library_add_reference(
        &self, paths: &AppPaths, profile_id: &str, source_path: &str, label: Option<String>,
    ) -> Result<VoiceLibraryProfileDetail, String> {
        let profile_id = profile_id.trim();
        let source_path = source_path.trim();
        if profile_id.is_empty() || source_path.is_empty() {
            return Err("profile_id or source_path is empty".into());
        }
        let directory_name = profile_directory_name(profile_id)?;
        let _mutation = lock_voice_library()?;
        let state = self.voice_library_state(profile_id)?;
        if !state.exists() {
            return Err(format!("voice library profile not found: {profile_id}"));
        }
        let refs_dir = owned_references_directory(paths, directory_name)?;
        let before = directory_file_names(&refs_dir)?;
        let copied = voice_library::copy_profile_references(
            &refs_dir, &[source_path.to_string()], voice_library::normalize_non_empty(label),
        );
        let mut reference = match copied {
            Ok(copied) => copied.into_iter().next().ok_or("reference copy failed")?,
            Err(error) => {
                // A failed copy can leave a partial file under a name only the copy helper knows.
                if let Ok(after) = directory_file_names(&refs_dir) {
                    for name in after.iter().filter(|name| !before.contains(*name)) {
                        let _ = fs::remove_file(refs_dir.join(name));
                    }
                }
                return Err(error.to_string());
            }
        };
        reference.profile_id = profile_id.to_string();

        let mut ordered = state.references;
        ordered.push(reference.clone());
        ordered.sort_by_key(|entry| (entry.sort_order, entry.created_at_ms));
        let mut vars = identifier_binding(profile_id);
        vars["expected_references"] = json!(ordered.len() - 1);
        vars["reference_key"] = json!(localization_record_key(&[profile_id, &reference.reference_id])?);
        vars["reference"] = reference_row(profile_id, &reference)?;
        vars["patch"] = reference_cache_patch(&ordered)?;
        let written = self.voice_library_write(ADD_REFERENCE, vars);
        let recorded = self.voice_library_state(profile_id).map(|state| {
            state.references.iter().any(|entry| entry.reference_id == reference.reference_id)
        });
        match recorded {
            Ok(true) => self.voice_library_detail(paths, profile_id),
            Ok(false) => {
                let _ = fs::remove_file(&reference.path);
                Err(written.err().unwrap_or_else(|| "Voice library reference could not be read back".into()))
            }
            Err(_) => Err("Voice library reference could not be independently reconciled".into()),
        }
    }

    pub fn desktop_voice_library_remove_reference(
        &self, paths: &AppPaths, profile_id: &str, reference_id: &str,
    ) -> Result<VoiceLibraryProfileDetail, String> {
        let profile_id = profile_id.trim();
        let reference_id = reference_id.trim();
        if profile_id.is_empty() || reference_id.is_empty() {
            return Err("profile_id or reference_id is empty".into());
        }
        let _mutation = lock_voice_library()?;
        let state = self.voice_library_state(profile_id)?;
        if !state.exists() {
            return Err(format!("voice library profile not found: {profile_id}"));
        }
        let removed = state.references.iter().find(|entry| entry.reference_id == reference_id).cloned()
            .ok_or_else(|| format!("voice library reference not found: {profile_id}/{reference_id}"))?;
        let remaining: Vec<VoiceLibraryReference> = state.references.iter()
            .filter(|entry| entry.reference_id != reference_id).cloned().collect();
        let reference_binding = identifier_binding(reference_id);
        let mut vars = identifier_binding(profile_id);
        vars["reference_bound"] = reference_binding["bound"].clone();
        vars["reference_uuid"] = reference_binding["uuid_reference"].clone();
        vars["expected_references"] = json!(state.references.len());
        vars["patch"] = reference_cache_patch(&remaining)?;
        let written = self.voice_library_write(REMOVE_REFERENCE, vars);
        let still_recorded = self.voice_library_state(profile_id)
            .map_err(|_| "Voice library reference removal could not be independently reconciled")?
            .references.iter().any(|entry| entry.reference_id == reference_id);
        if still_recorded {
            return Err(written.err().unwrap_or_else(|| "Voice library reference could not be removed".into()));
        }
        // Only a file inside this profile's own reference folder is removed from disk.
        if let Ok(directory_name) = profile_directory_name(profile_id) {
            if let Some(file) = profile_owned_reference_file(paths, directory_name, &removed.path) {
                let _ = fs::remove_file(file);
            }
        }
        self.voice_library_detail(paths, profile_id)
    }

    pub fn desktop_voice_library_delete(&self, paths: &AppPaths, profile_id: &str) -> Result<(), String> {
        let profile_id = profile_id.trim();
        if profile_id.is_empty() {
            return Err("profile_id is empty".into());
        }
        let directory_name = profile_directory_name(profile_id)?;
        let _mutation = lock_voice_library()?;
        let written = self.voice_library_write(DELETE_PROFILE, identifier_binding(profile_id));
        let state = self.voice_library_state(profile_id)
            .map_err(|_| "Voice library profile deletion could not be independently reconciled")?;
        if state.exists() || !state.references.is_empty() {
            return Err(written.err().unwrap_or_else(|| "Voice library profile could not be deleted".into()));
        }
        let profile_dir = profile_root(paths)?.join("voice_library").join(directory_name);
        match fs::symlink_metadata(&profile_dir) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.to_string()),
            Ok(_) => {}
        }
        // Remove only `voice_library/<profile_id>` itself, reached without any link or junction.
        let owned = dub_render::owned_directory(paths, &profile_dir).map_err(|error| error.to_string())?;
        fs::remove_dir_all(owned).map_err(|error| error.to_string())
    }

    pub fn desktop_voice_library_apply_to_item(
        &self, paths: &AppPaths, item_id: &str, speaker_key: &str, profile_id: &str,
    ) -> Result<ItemSpeakerSetting, String> {
        let item_id = item_id.trim();
        let speaker_key = speaker_key.trim();
        let profile_id = profile_id.trim();
        if item_id.is_empty() || speaker_key.is_empty() || profile_id.is_empty() {
            return Err("item_id, speaker_key, or profile_id is empty".into());
        }
        let profile = self.voice_library_detail(paths, profile_id)?.profile;
        let existing = self.desktop_localization_speakers(item_id)?.into_iter()
            .find(|setting| setting.speaker_key == speaker_key);
        let kept = |pick: fn(&ItemSpeakerSetting) -> &Option<String>| {
            existing.as_ref().and_then(|setting| pick(setting).clone())
        };
        let update = DesktopSpeakerUpdate {
            display_name: profile.display_name.or_else(|| kept(|setting| &setting.display_name)),
            voice_profile_id: Some(profile.id),
            tts_voice_id: profile.tts_voice_id.or_else(|| kept(|setting| &setting.tts_voice_id)),
            tts_voice_profile_path: profile.tts_voice_profile_path
                .or_else(|| kept(|setting| &setting.tts_voice_profile_path)),
            tts_voice_profile_paths: Some(if profile.tts_voice_profile_paths.is_empty() {
                existing.as_ref().map(|setting| setting.tts_voice_profile_paths.clone()).unwrap_or_default()
            } else {
                profile.tts_voice_profile_paths
            }),
            style_preset: profile.style_preset.or_else(|| kept(|setting| &setting.style_preset)),
            prosody_preset: profile.prosody_preset.or_else(|| kept(|setting| &setting.prosody_preset)),
            pronunciation_overrides: profile.pronunciation_overrides
                .or_else(|| kept(|setting| &setting.pronunciation_overrides)),
            render_mode: profile.render_mode.or_else(|| kept(|setting| &setting.render_mode)),
            subtitle_prosody_mode: profile.subtitle_prosody_mode
                .or_else(|| kept(|setting| &setting.subtitle_prosody_mode)),
        };
        self.desktop_localization_speaker_upsert(item_id, speaker_key, update)
    }

    /// Builds source-based reference candidates in the same place and shape as the SQLite command,
    /// from profile-owned media with the isolated FFmpeg input options the worker uses.
    pub fn desktop_voice_reference_candidates_generate(
        &self, paths: &AppPaths, request: VoiceReferenceCandidateGenerationRequest,
    ) -> Result<VoiceReferenceCandidateReport, String> {
        let item_id = request.item_id.trim();
        if item_id.is_empty() {
            return Err("item_id is empty".into());
        }
        let item_directory = item_directory_name(item_id)?;
        let media_path = self.desktop_localization_media_path(item_id)?;
        let media = crate::surreal_desktop_localization::localization_media_input(paths, &media_path)?;
        let media = ordinary_path(&media);
        crate::surreal_desktop_localization::localization_runtime_file(paths, &paths.ffmpeg_bin_path().to_string_lossy())
            .map_err(|error| format!("Bundled FFmpeg is unavailable: {error}"))?;
        let (track, document) = self.voice_reference_track_with_speakers(paths, item_id, request.track_id.as_deref())?;
        let speaker_settings = self.desktop_localization_speakers(item_id)?;

        let mut target_speakers: Vec<String> = document.segments.iter()
            .filter_map(|segment| segment.speaker.as_deref())
            .map(|speaker| speaker.trim().to_string())
            .filter(|speaker| !speaker.is_empty())
            .collect();
        target_speakers.sort();
        target_speakers.dedup();
        if let Some(speaker_key) = request.speaker_key.as_deref().map(str::trim).filter(|value| !value.is_empty()) {
            target_speakers.retain(|speaker| speaker == speaker_key);
        }
        if request.missing_only {
            target_speakers.retain(|speaker| {
                speaker_settings.iter().find(|setting| setting.speaker_key == *speaker)
                    .is_none_or(|setting| setting.tts_voice_profile_paths.is_empty())
            });
        }

        let source = VoiceReferenceSource {
            item_id, track_id: &track.id, media_path: media, segments: &document.segments,
        };
        let mut bundles = Vec::new();
        for speaker_key in target_speakers {
            // The folder the SQLite command writes and `voice_reference_candidates_load` reads.
            let root = localization_owned_directory(paths, &[
                "derived", "items", item_directory, "voice", "reference_candidates",
            ])?;
            let speaker_directory = voice_reference_candidates::candidate_speaker_directory_name(&speaker_key);
            localization_owned_directory(paths, &[
                "derived", "items", item_directory, "voice", "reference_candidates", &speaker_directory, "clips",
            ])?;
            let bundle = voice_reference_candidates::generate_isolated_reference_bundle(
                paths, &source, &speaker_key, ordinary_path(&root), &|| false,
            ).map_err(|error| error.to_string())?
                .ok_or_else(|| format!("no usable subtitle segments found for speaker {speaker_key}"))?;
            bundles.push(bundle);
        }
        bundles.sort_by(|a, b| a.speaker_key.cmp(&b.speaker_key));
        Ok(VoiceReferenceCandidateReport {
            schema_version: voice_reference_candidates::CANDIDATE_SCHEMA_VERSION,
            generated_at_ms: now_ms(),
            item_id: item_id.to_string(),
            track_id: track.id,
            source_media_path: media.to_string_lossy().into_owned(),
            bundles,
        })
    }

    fn voice_reference_track_with_speakers(
        &self, paths: &AppPaths, item_id: &str, requested_track_id: Option<&str>,
    ) -> Result<(SubtitleTrackRow, SubtitleDocument), String> {
        let load = |track: &SubtitleTrackRow| -> Result<SubtitleDocument, String> {
            let path = owned_file(paths, &track.path)?;
            subtitle_tracks::load_document_from_path(&path).map_err(|error| error.to_string())
        };
        let has_speakers = |document: &SubtitleDocument| {
            document.segments.iter().any(|segment| {
                segment.speaker.as_deref().is_some_and(|value| !value.trim().is_empty())
            })
        };
        let tracks = self.desktop_localization_tracks(item_id)?;
        if let Some(track_id) = requested_track_id.map(str::trim).filter(|value| !value.is_empty()) {
            if let Some(track) = tracks.iter().find(|track| track.id == track_id) {
                let document = load(track)?;
                if has_speakers(&document) {
                    return Ok((track.clone(), document));
                }
            }
        }
        tracks.into_iter()
            .filter(|track| track.kind == "translated" && track.lang == "en")
            .filter_map(|track| {
                let document = load(&track).ok().filter(|document| has_speakers(document))?;
                Some((track, document))
            })
            .max_by_key(|(track, _)| track.version)
            .ok_or_else(|| "no translated English track with speaker labels is available".into())
    }

    pub fn desktop_voice_reference_candidates_apply(
        &self, paths: &AppPaths, item_id: &str, speaker_key: &str, mode: &str,
    ) -> Result<ItemSpeakerSetting, String> {
        let item_id = item_id.trim();
        let speaker_key = speaker_key.trim();
        if item_id.is_empty() || speaker_key.is_empty() {
            return Err("item_id or speaker_key is empty".into());
        }
        item_directory_name(item_id)?;
        let mode = voice_reference_candidates::normalize_apply_mode(mode).map_err(|error| error.to_string())?;
        let bundle = voice_reference_candidates::load_reference_candidates(paths, item_id, Some(speaker_key))
            .map_err(|error| error.to_string())?
            .and_then(|report| report.bundles.into_iter().find(|bundle| bundle.speaker_key == speaker_key))
            .ok_or_else(|| format!("no generated reference candidate found for speaker {speaker_key}"))?;
        if !bundle.candidate_exists {
            return Err(format!("generated reference candidate is missing for speaker {speaker_key}"));
        }
        owned_file(paths, &bundle.candidate_path)
            .map_err(|error| format!("generated reference candidate is unavailable for speaker {speaker_key}: {error}"))?;
        let current = self.desktop_localization_speakers(item_id)?.into_iter()
            .find(|setting| setting.speaker_key == speaker_key);
        let next_paths = match mode {
            "replace" => vec![bundle.candidate_path.clone()],
            _ => voice_reference_candidates::unique_paths(
                std::iter::once(bundle.candidate_path.clone())
                    .chain(current.iter().flat_map(|setting| setting.tts_voice_profile_paths.clone())),
            ),
        };
        let current = current.as_ref();
        let update = DesktopSpeakerUpdate {
            display_name: current.and_then(|setting| setting.display_name.clone()),
            voice_profile_id: None,
            tts_voice_id: current.and_then(|setting| setting.tts_voice_id.clone()),
            tts_voice_profile_path: next_paths.first().cloned(),
            tts_voice_profile_paths: Some(next_paths),
            style_preset: current.and_then(|setting| setting.style_preset.clone()),
            prosody_preset: current.and_then(|setting| setting.prosody_preset.clone()),
            pronunciation_overrides: current.and_then(|setting| setting.pronunciation_overrides.clone()),
            render_mode: current.and_then(|setting| setting.render_mode.clone()).or_else(|| Some("clone".into())),
            subtitle_prosody_mode: current.and_then(|setting| setting.subtitle_prosody_mode.clone()),
        };
        self.desktop_localization_speaker_upsert(item_id, speaker_key, update)
    }

    pub fn desktop_voice_reference_curation_generate(
        &self, paths: &AppPaths, item_id: &str, speaker_key: &str,
    ) -> Result<VoiceReferenceCurationReport, String> {
        let setting = self.voice_reference_curation_speaker(item_id, speaker_key)?;
        let reference_paths = setting.tts_voice_profile_paths;
        if reference_paths.is_empty() {
            return Err(format!("speaker {speaker_key} has no reference clips"));
        }
        let item_directory = item_directory_name(item_id)?;
        // The folder and file names `voice_reference_curation_load` reads.
        let owned = localization_owned_directory(paths, &["derived", "items", item_directory, "voice_reference_curation"])?;
        let curation_dir = ordinary_path(&owned);
        let (json_path, markdown_path) = voice_reference_curation::report_paths(paths, item_id, speaker_key);
        let in_curation_dir = |path: PathBuf| path.file_name().map(|name| curation_dir.join(name))
            .ok_or("Invalid voice reference curation report name");
        let (json_path, markdown_path) = (in_curation_dir(json_path)?, in_curation_dir(markdown_path)?);
        for output in [&json_path, &markdown_path] {
            match fs::symlink_metadata(output) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.to_string()),
                Ok(_) if reject_reparse(output)?.is_file() => {}
                Ok(_) => return Err("Voice reference curation report path is not a file".into()),
            }
        }
        let temp_dir = curation_dir.join(format!(
            "tmp_{}_{}", voice_reference_curation::sanitize_key(speaker_key), now_ms(),
        ));
        fs::create_dir(&temp_dir).map_err(|error| error.to_string())?;
        let analyzed = analyze_references(paths, &reference_paths, speaker_key, &temp_dir);
        let _ = fs::remove_dir_all(&temp_dir);
        let analyzed = analyzed?;

        let pitches: Vec<f32> = analyzed.iter().filter_map(|entry| entry.stats.pitch_hz).collect();
        let median_pitch = voice_reference_curation::median_pitch(&pitches);
        let mut ranked: Vec<VoiceReferenceCurationEntry> = analyzed.into_iter()
            .map(|entry| voice_reference_curation::score_reference(entry, median_pitch))
            .collect();
        ranked.sort_by(|a, b| {
            b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.label.cmp(&b.label))
        });
        let recommended_ranked_paths: Vec<String> = ranked.iter().map(|entry| entry.path.clone()).collect();
        let recommended_compact_paths = voice_reference_curation::recommended_compact_paths(&ranked);
        let recommended_primary_path = ranked.first().map(|entry| entry.path.clone());
        for (index, entry) in ranked.iter_mut().enumerate() {
            entry.rank = index + 1;
            entry.recommended_primary = index == 0;
            entry.recommended_compact = recommended_compact_paths.iter().any(|path| path == &entry.path);
        }
        let report = VoiceReferenceCurationReport {
            schema_version: 1,
            generated_at_ms: now_ms(),
            item_id: item_id.to_string(),
            speaker_key: speaker_key.to_string(),
            reference_count: ranked.len(),
            recommended_primary_path,
            recommended_ranked_paths,
            recommended_compact_paths,
            summary: voice_reference_curation::build_summary(&ranked),
            json_path: json_path.to_string_lossy().into_owned(),
            markdown_path: markdown_path.to_string_lossy().into_owned(),
            references: ranked,
        };
        let json = serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?;
        fs::write(&json_path, format!("{json}\n")).map_err(|error| error.to_string())?;
        fs::write(&markdown_path, voice_reference_curation::render_markdown(&report))
            .map_err(|error| error.to_string())?;
        Ok(report)
    }

    pub fn desktop_voice_reference_curation_apply(
        &self, paths: &AppPaths, item_id: &str, speaker_key: &str, mode: &str,
    ) -> Result<ItemSpeakerSetting, String> {
        let mode = voice_reference_curation::normalize_mode(mode).map_err(|error| error.to_string())?;
        item_directory_name(item_id)?;
        let stored = voice_reference_curation::load_reference_curation_report(paths, item_id, speaker_key)
            .map_err(|error| error.to_string())?;
        let report = match stored {
            Some(report) => report,
            None => self.desktop_voice_reference_curation_generate(paths, item_id, speaker_key)?,
        };
        let next_paths = match mode {
            "compact" => report.recommended_compact_paths,
            _ => report.recommended_ranked_paths,
        };
        if next_paths.is_empty() {
            return Err(format!("reference curation produced no paths for speaker {speaker_key}"));
        }
        let current = self.voice_reference_curation_speaker(item_id, speaker_key)?;
        let update = DesktopSpeakerUpdate {
            display_name: current.display_name,
            voice_profile_id: current.voice_profile_id,
            tts_voice_id: current.tts_voice_id,
            tts_voice_profile_path: next_paths.first().cloned(),
            tts_voice_profile_paths: Some(next_paths),
            style_preset: current.style_preset,
            prosody_preset: current.prosody_preset,
            pronunciation_overrides: current.pronunciation_overrides,
            render_mode: current.render_mode,
            subtitle_prosody_mode: current.subtitle_prosody_mode,
        };
        self.desktop_localization_speaker_upsert(item_id, speaker_key, update)
    }

    fn voice_reference_curation_speaker(&self, item_id: &str, speaker_key: &str) -> Result<ItemSpeakerSetting, String> {
        self.desktop_localization_speakers(item_id)?.into_iter()
            .find(|setting| setting.speaker_key == speaker_key)
            .ok_or_else(|| format!("speaker setting not found for item={item_id} speaker={speaker_key}"))
    }

    pub fn desktop_voice_plan_promote_recommendation(
        &self, item_id: &str, recommendation: VoiceBackendRecommendation,
    ) -> Result<ItemVoicePlan, String> {
        self.desktop_localization_voice_plan_upsert(item_id, ItemVoicePlanUpsert {
            goal: Some(recommendation.goal),
            preferred_backend_id: Some(recommendation.preferred_backend_id),
            fallback_backend_id: recommendation.fallback_backend_id,
            selected_candidate_id: None,
            selected_variant_label: None,
            notes: Some(format!("Promoted from recommendation: {}", recommendation.rationale.join(" "))),
        })
    }

    pub fn desktop_voice_plan_promote_benchmark_candidate(
        &self, paths: &AppPaths, item_id: &str, track_id: &str, goal: Option<&str>, candidate_id: &str,
    ) -> Result<ItemVoicePlan, String> {
        let item_id = item_id.trim();
        let track_id = track_id.trim();
        item_directory_name(item_id)?;
        if !is_plain_path_component(track_id) {
            return Err("Invalid subtitle track ID for the voice benchmark report".into());
        }
        let report = voice_benchmarks::load_voice_benchmark_report(paths, item_id, track_id, goal)
            .map_err(|error| error.to_string())?
            .ok_or("voice benchmark report not found; generate the report first")?;
        let candidate_id = candidate_id.trim();
        if candidate_id.is_empty() {
            return Err("candidate_id is empty".into());
        }
        let candidate = report.candidates.into_iter().find(|value| value.candidate_id == candidate_id)
            .ok_or_else(|| format!("voice benchmark candidate not found: {candidate_id}"))?;
        self.desktop_localization_voice_plan_upsert(item_id, ItemVoicePlanUpsert {
            goal: Some(report.goal),
            preferred_backend_id: Some(candidate.backend_id),
            fallback_backend_id: None,
            selected_candidate_id: Some(candidate.candidate_id),
            selected_variant_label: candidate.variant_label,
            notes: Some(format!(
                "Promoted from benchmark candidate {} ({:.1}).", candidate.display_name, candidate.score,
            )),
        })
    }

    fn voice_library_profiles(&self, paths: &AppPaths, kind: Option<&str>) -> Result<Vec<VoiceLibraryProfile>, String> {
        let kind = voice_library::normalize_profile_kind_opt(kind).map_err(|error| error.to_string())?;
        let rows: Vec<StoredProfile> = self.localization_query(PROFILE_LIST, json!({"kind": kind}))?;
        let mut profiles: Vec<_> = rows.into_iter().map(|row| row.into_profile(paths)).collect();
        profiles.sort_by(|left, right| {
            right.updated_at_ms.cmp(&left.updated_at_ms)
                .then_with(|| left.name.to_ascii_lowercase().cmp(&right.name.to_ascii_lowercase()))
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(profiles)
    }

    fn voice_library_detail(&self, paths: &AppPaths, profile_id: &str) -> Result<VoiceLibraryProfileDetail, String> {
        let profile_id = profile_id.trim();
        if profile_id.is_empty() {
            return Err("profile_id is empty".into());
        }
        let state = self.voice_library_state(profile_id)?;
        let mut profile = state.profile.ok_or("Query returned no rows")?.into_profile(paths);
        if !state.references.is_empty() {
            profile.tts_voice_profile_paths = state.references.iter().map(|reference| reference.path.clone()).collect();
        }
        profile.tts_voice_profile_path = profile.tts_voice_profile_paths.first().cloned()
            .or(profile.tts_voice_profile_path);
        profile.reference_count = state.references.len();
        Ok(VoiceLibraryProfileDetail { profile, references: state.references })
    }

    fn voice_library_state(&self, profile_id: &str) -> Result<StoredProfileState, String> {
        self.localization_query(PROFILE_DETAIL, identifier_binding(profile_id))
    }

    fn voice_library_write(&self, statements: &str, vars: Value) -> Result<(), String> {
        let sql = format!("BEGIN TRANSACTION;{DECODE_ROW}{statements}COMMIT TRANSACTION;");
        let _writer = self.lock_trial_work()?;
        self.query(&sql, vars).map(|_| ())
    }

    /// Writes a new profile with its already copied references. The caller created the profile's
    /// folder; it is removed again when the store did not record the profile.
    #[allow(clippy::too_many_arguments)]
    fn publish_new_voice_profile(
        &self, paths: &AppPaths, profile_id: &str, kind: &str, name: &str, description: Option<String>,
        voice: ProfileVoice, references: &[VoiceLibraryReference],
    ) -> Result<VoiceLibraryProfileDetail, String> {
        let prepared = (|| {
            let now = now_ms();
            let reference_paths: Vec<String> = references.iter().map(|reference| reference.path.clone()).collect();
            let primary = reference_paths.first().cloned().or(voice.tts_voice_profile_path);
            let stored_paths = if reference_paths.is_empty() { voice.tts_voice_profile_paths } else { reference_paths };
            let mut profile = json!({
                "vv_id": profile_id,
                "kind": kind,
                "name": name,
                "description": description,
                "display_name": voice.display_name,
                "tts_voice_id": voice.tts_voice_id,
                "tts_voice_profile_path": primary,
                "tts_voice_profile_paths_json": voice_library::encode_profile_paths(&stored_paths),
                "style_preset": voice.style_preset,
                "prosody_preset": voice.prosody_preset,
                "pronunciation_overrides": voice.pronunciation_overrides,
                "render_mode": voice.render_mode,
                "subtitle_prosody_mode": voice.subtitle_prosody_mode,
                "created_at_ms": now,
                "updated_at_ms": now,
            });
            bind_literal_text_fields(&mut profile)?;
            let rows = references.iter().map(|reference| Ok(json!({
                "key": localization_record_key(&[profile_id, &reference.reference_id])?,
                "row": reference_row(profile_id, reference)?,
            }))).collect::<Result<Vec<Value>, String>>()?;
            Ok::<_, String>(json!({
                "profile_key": localization_record_key(&[profile_id])?,
                "profile": profile,
                "references": rows,
            }))
        })();
        let written = prepared.and_then(|vars| self.voice_library_write(CREATE_PROFILE, vars));
        match self.voice_library_state(profile_id) {
            Ok(state) if state.exists() => self.voice_library_detail(paths, profile_id),
            Ok(_) => {
                discard_new_profile_directory(paths, profile_id);
                Err(written.err().unwrap_or_else(|| "Voice library profile could not be read back".into()))
            }
            Err(_) => Err("Voice library profile could not be independently reconciled".into()),
        }
    }
}

fn lock_voice_library() -> Result<MutexGuard<'static, ()>, String> {
    VOICE_LIBRARY_MUTATION.lock().map_err(|_| "Voice library writer lock poisoned".into())
}

fn owned_file(paths: &AppPaths, path: &str) -> Result<PathBuf, String> {
    localization_profile_file(paths, path)
}

fn is_plain_path_component(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn profile_directory_name(profile_id: &str) -> Result<&str, String> {
    if is_plain_path_component(profile_id) { Ok(profile_id) } else { Err("Invalid voice library profile ID".into()) }
}

fn item_directory_name(item_id: &str) -> Result<&str, String> {
    if is_plain_path_component(item_id) { Ok(item_id) } else { Err("Invalid localization item ID".into()) }
}

/// Creates (or reuses) `voice_library/<profile_id>/references` without following links.
fn owned_references_directory(paths: &AppPaths, directory_name: &str) -> Result<PathBuf, String> {
    let owned = localization_owned_directory(paths, &["voice_library", directory_name, "references"])?;
    Ok(ordinary_path(&owned).to_path_buf())
}

fn new_profile_references_directory(paths: &AppPaths, profile_id: &str) -> Result<PathBuf, String> {
    if fs::symlink_metadata(paths.voice_library_profile_dir(profile_id)).is_ok() {
        return Err("Voice library profile folder already exists".into());
    }
    owned_references_directory(paths, profile_id).inspect_err(|_| discard_new_profile_directory(paths, profile_id))
}

/// Removes the folder of a profile this call created and the store never recorded: the copied
/// reference files, then the two (now empty) directories. Nothing is removed recursively.
fn discard_new_profile_directory(paths: &AppPaths, profile_id: &str) {
    let refs_dir = paths.voice_library_profile_refs_dir(profile_id);
    if let Ok(names) = directory_file_names(&refs_dir) {
        for name in names {
            let _ = fs::remove_file(refs_dir.join(name));
        }
    }
    let _ = fs::remove_dir(&refs_dir);
    let _ = fs::remove_dir(paths.voice_library_profile_dir(profile_id));
}

fn directory_file_names(directory: &Path) -> Result<Vec<std::ffi::OsString>, String> {
    let mut names = Vec::new();
    for entry in fs::read_dir(directory).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry.file_type().map_err(|error| error.to_string())?.is_file() {
            names.push(entry.file_name());
        }
    }
    Ok(names)
}

/// The stored reference path, when it is a plain file directly inside this profile's own
/// `references` folder; anything else is left on disk.
fn profile_owned_reference_file(paths: &AppPaths, directory_name: &str, stored_path: &str) -> Option<PathBuf> {
    let file = localization_profile_file(paths, stored_path).ok()?;
    let refs_dir = profile_root(paths).ok()?.join("voice_library").join(directory_name).join("references");
    (file.parent() == Some(refs_dir.as_path())).then_some(file)
}

fn reference_row(profile_id: &str, reference: &VoiceLibraryReference) -> Result<Value, String> {
    let mut row = json!({
        "profile_id": profile_id,
        "reference_id": reference.reference_id,
        "label": reference.label,
        "path": reference.path,
        "sort_order": reference.sort_order,
        "created_at_ms": reference.created_at_ms,
        "updated_at_ms": reference.updated_at_ms,
    });
    bind_literal_text_fields(&mut row)?;
    Ok(row)
}

/// The profile's cached reference paths (first path plus the JSON list) for `ordered` references.
fn reference_cache_patch(ordered: &[VoiceLibraryReference]) -> Result<Value, String> {
    let profile_paths: Vec<String> = ordered.iter().map(|reference| reference.path.clone()).collect();
    let mut patch = json!({
        "tts_voice_profile_path": profile_paths.first(),
        "tts_voice_profile_paths_json": voice_library::encode_profile_paths(&profile_paths),
        "updated_at_ms": now_ms(),
    });
    bind_literal_text_fields(&mut patch)?;
    Ok(patch)
}

fn analyze_references(
    paths: &AppPaths, reference_paths: &[String], speaker_key: &str, temp_dir: &Path,
) -> Result<Vec<AnalyzedReference>, String> {
    let mut analyzed = Vec::new();
    for (index, raw_path) in reference_paths.iter().enumerate() {
        let path = PathBuf::from(raw_path);
        if !path.exists() {
            analyzed.push(AnalyzedReference {
                path: raw_path.clone(),
                label: voice_reference_curation::file_label(&path),
                stats: VoiceAudioStats::default(),
                warnings: vec![format!("Reference clip is missing: {}", path.to_string_lossy())],
                warn_count: 0,
                fail_count: 1,
            });
            continue;
        }
        let stats = voice_reference_curation::analyze_reference_audio(paths, &path, temp_dir, &format!("ref_{index:02}"))
            .map_err(|error| error.to_string())?;
        let warnings = jobs::voice_qc_messages(&stats, true, None, Some(speaker_key));
        let warn_count = warnings.iter().filter(|(_, severity, _, _)| severity == "warn").count();
        let fail_count = warnings.iter().filter(|(_, severity, _, _)| severity == "fail").count();
        analyzed.push(AnalyzedReference {
            path: path.to_string_lossy().into_owned(),
            label: voice_reference_curation::file_label(&path),
            stats,
            warnings: warnings.into_iter().map(|(_, _, message, _)| message).collect(),
            warn_count,
            fail_count,
        });
    }
    Ok(analyzed)
}
