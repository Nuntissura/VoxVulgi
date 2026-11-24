use super::*;
use crate::{library, speakers, subtitle_tracks};
#[cfg(test)]
use crate::db;
#[cfg(test)]
use rusqlite::params;

pub fn generate_reference_candidates(
    paths: &AppPaths,
    request: VoiceReferenceCandidateGenerationRequest,
) -> Result<VoiceReferenceCandidateReport> {
    let item_id = request.item_id.trim();
    if item_id.is_empty() {
        return Err(EngineError::InstallFailed("item_id is empty".to_string()));
    }
    let item = library::get_item_by_id(paths, item_id)?;
    let media_path = library::resolve_media_path(paths, item.media_path.trim())?;
    if !media_path.exists() {
        return Err(EngineError::InstallFailed(format!(
            "source media path does not exist: {}",
            media_path.to_string_lossy()
        )));
    }

    let track = select_track_with_speakers(paths, item_id, request.track_id.as_deref())?;
    let doc = subtitle_tracks::load_document(paths, &track.id)?;
    let speaker_settings = speakers::list_item_speaker_settings(paths, item_id)?;

    let mut target_speakers = doc
        .segments
        .iter()
        .filter_map(|segment| segment.speaker.as_deref())
        .map(|speaker| speaker.trim().to_string())
        .filter(|speaker| !speaker.is_empty())
        .collect::<Vec<_>>();
    target_speakers.sort();
    target_speakers.dedup();

    if let Some(speaker_key) = request
        .speaker_key
        .as_ref()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    {
        target_speakers.retain(|speaker| speaker == &speaker_key);
    }

    if request.missing_only {
        target_speakers.retain(|speaker| {
            speaker_settings
                .iter()
                .find(|setting| setting.speaker_key == *speaker)
                .map(|setting| setting.tts_voice_profile_paths.is_empty())
                .unwrap_or(true)
        });
    }

    let source = VoiceReferenceSource { item_id, track_id: &track.id, media_path: &media_path, segments: &doc.segments };
    let mut bundles = Vec::new();
    for speaker_key in target_speakers {
        let speaker_root = candidate_speaker_root(paths, item_id, &speaker_key);
        let bundle = generate_bundle_for_speaker(paths, &source, &speaker_key, &speaker_root, None)?
            .ok_or_else(|| EngineError::InstallFailed(format!(
                "no usable subtitle segments found for speaker {speaker_key}"
            )))?;
        bundles.push(bundle);
    }
    bundles.sort_by(|a, b| a.speaker_key.cmp(&b.speaker_key));

    Ok(VoiceReferenceCandidateReport {
        schema_version: CANDIDATE_SCHEMA_VERSION,
        generated_at_ms: now_ms(),
        item_id: item_id.to_string(),
        track_id: track.id,
        source_media_path: media_path.to_string_lossy().to_string(),
        bundles,
    })
}

pub fn apply_reference_candidate(
    paths: &AppPaths,
    item_id: &str,
    speaker_key: &str,
    mode: &str,
) -> Result<speakers::ItemSpeakerSetting> {
    let item_id = item_id.trim();
    let speaker_key = speaker_key.trim();
    if item_id.is_empty() || speaker_key.is_empty() {
        return Err(EngineError::InstallFailed(
            "item_id or speaker_key is empty".to_string(),
        ));
    }
    let mode = normalize_apply_mode(mode)?;
    let report = load_reference_candidates(paths, item_id, Some(speaker_key))?
        .and_then(|value| {
            value
                .bundles
                .into_iter()
                .find(|bundle| bundle.speaker_key == speaker_key)
        })
        .ok_or_else(|| {
            EngineError::InstallFailed(format!(
                "no generated reference candidate found for speaker {speaker_key}"
            ))
        })?;
    if !report.candidate_exists {
        return Err(EngineError::InstallFailed(format!(
            "generated reference candidate is missing for speaker {speaker_key}"
        )));
    }
    let current = speakers::list_item_speaker_settings(paths, item_id)?
        .into_iter()
        .find(|setting| setting.speaker_key == speaker_key);
    let next_paths = match mode {
        "replace" => vec![report.candidate_path.clone()],
        _ => unique_paths(
            std::iter::once(report.candidate_path.clone()).chain(
                current
                    .iter()
                    .flat_map(|setting| setting.tts_voice_profile_paths.clone()),
            ),
        ),
    };
    speakers::upsert_item_speaker_setting(
        paths,
        item_id,
        speaker_key,
        current
            .as_ref()
            .and_then(|setting| setting.display_name.clone()),
        None,
        current
            .as_ref()
            .and_then(|setting| setting.tts_voice_id.clone()),
        next_paths.first().cloned(),
        Some(next_paths),
        current
            .as_ref()
            .and_then(|setting| setting.style_preset.clone()),
        current
            .as_ref()
            .and_then(|setting| setting.prosody_preset.clone()),
        current
            .as_ref()
            .and_then(|setting| setting.pronunciation_overrides.clone()),
        current
            .as_ref()
            .and_then(|setting| setting.render_mode.clone())
            .or_else(|| Some("clone".to_string())),
        current
            .as_ref()
            .and_then(|setting| setting.subtitle_prosody_mode.clone()),
    )
}

fn select_track_with_speakers(
    paths: &AppPaths,
    item_id: &str,
    requested_track_id: Option<&str>,
) -> Result<subtitle_tracks::SubtitleTrackRow> {
    let tracks = subtitle_tracks::list_tracks(paths, item_id)?;
    if let Some(track_id) = requested_track_id
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
    {
        if let Some(track) = tracks.iter().find(|track| track.id == track_id) {
            let doc = subtitle_tracks::load_document(paths, &track.id)?;
            if doc.segments.iter().any(|segment| {
                segment
                    .speaker
                    .as_deref()
                    .map(|value| !value.trim().is_empty())
                    .unwrap_or(false)
            }) {
                return Ok(track.clone());
            }
        }
    }
    tracks
        .into_iter()
        .filter(|track| track.kind == "translated" && track.lang == "en")
        .filter_map(|track| {
            subtitle_tracks::load_document(paths, &track.id)
                .ok()
                .filter(|doc| {
                    doc.segments.iter().any(|segment| {
                        segment
                            .speaker
                            .as_deref()
                            .map(|value| !value.trim().is_empty())
                            .unwrap_or(false)
                    })
                })
                .map(|_| track)
        })
        .max_by_key(|track| track.version)
        .ok_or_else(|| {
            EngineError::InstallFailed(
                "no translated English track with speaker labels is available".to_string(),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::AppPaths;
    use crate::subtitles::{SubtitleDocument, SubtitleSegment, SUBTITLE_JSON_SCHEMA_VERSION};
    use hound::{SampleFormat, WavSpec, WavWriter};
    use std::f32::consts::PI;

    fn seed_item(paths: &AppPaths, item_id: &str, media_path: &Path) {
        let conn = db::write_context(paths).expect("open db");
        db::migrate(&conn).expect("migrate");
        conn.execute(
            "INSERT INTO library_item (id, created_at_ms, source_type, source_uri, title, media_path) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                item_id,
                1_i64,
                "file",
                format!("file://{item_id}"),
                "Item 1",
                media_path.to_string_lossy().to_string()
            ],
        )
        .expect("insert item");
    }

    fn seed_track(paths: &AppPaths, item_id: &str, track_id: &str) {
        let doc = SubtitleDocument {
            schema_version: SUBTITLE_JSON_SCHEMA_VERSION,
            kind: "translated".to_string(),
            lang: "en".to_string(),
            segments: vec![
                SubtitleSegment {
                    index: 1,
                    start_ms: 0,
                    end_ms: 2200,
                    text: "First speaker sentence".to_string(),
                    speaker: Some("S1".to_string()),
                },
                SubtitleSegment {
                    index: 2,
                    start_ms: 2400,
                    end_ms: 4300,
                    text: "Second speaker sentence".to_string(),
                    speaker: Some("S2".to_string()),
                },
                SubtitleSegment {
                    index: 3,
                    start_ms: 4500,
                    end_ms: 6700,
                    text: "First speaker follow up".to_string(),
                    speaker: Some("S1".to_string()),
                },
            ],
        };
        let track_path = paths
            .derived_item_dir(item_id)
            .join("translated")
            .join(format!("{track_id}.json"));
        std::fs::create_dir_all(track_path.parent().expect("track dir")).expect("track dir");
        std::fs::write(
            &track_path,
            format!(
                "{}\n",
                serde_json::to_string_pretty(&doc).expect("doc json")
            ),
        )
        .expect("write track");
        let conn = db::write_context(paths).expect("open db");
        db::migrate(&conn).expect("migrate");
        conn.execute(
            "INSERT INTO subtitle_track (id, item_id, kind, lang, format, path, created_by, version) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                track_id,
                item_id,
                "translated",
                "en",
                "ytfetch_subtitle_json_v1",
                track_path.to_string_lossy().to_string(),
                "test",
                1_i64
            ],
        )
        .expect("insert track");
    }

    fn write_test_wav(path: &Path, duration_ms: u32) {
        std::fs::create_dir_all(path.parent().expect("wav dir")).expect("wav dir");
        let spec = WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let mut writer = WavWriter::create(path, spec).expect("wav create");
        let total_samples = ((spec.sample_rate as u64) * (duration_ms as u64) / 1000) as usize;
        for index in 0..total_samples {
            let t = index as f32 / spec.sample_rate as f32;
            let sample = (0.20 * (2.0 * PI * 220.0 * t).sin() * i16::MAX as f32) as i16;
            writer.write_sample(sample).expect("sample");
        }
        writer.finalize().expect("finalize");
    }

    fn ffmpeg_available() -> bool {
        crate::cmd::command("ffmpeg")
            .arg("-version")
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false)
    }

    #[test]
    fn generate_reference_candidates_creates_bundle_files() {
        if !ffmpeg_available() {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        let media_path = dir.path().join("media").join("source.wav");
        write_test_wav(&media_path, 8_000);
        seed_item(&paths, "item-1", &media_path);
        seed_track(&paths, "item-1", "track-en");

        let report = generate_reference_candidates(
            &paths,
            VoiceReferenceCandidateGenerationRequest {
                item_id: "item-1".to_string(),
                track_id: Some("track-en".to_string()),
                speaker_key: None,
                missing_only: false,
            },
        )
        .expect("generate");

        assert_eq!(report.bundles.len(), 2);
        assert!(report.bundles.iter().all(|bundle| bundle.candidate_exists));
        assert!(report
            .bundles
            .iter()
            .all(|bundle| PathBuf::from(&bundle.candidate_path).exists()));
    }

    #[test]
    fn apply_reference_candidate_append_keeps_existing_paths() {
        if !ffmpeg_available() {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        let media_path = dir.path().join("media").join("source.wav");
        let existing_ref = dir.path().join("refs").join("manual.wav");
        write_test_wav(&media_path, 8_000);
        write_test_wav(&existing_ref, 3_000);
        seed_item(&paths, "item-1", &media_path);
        seed_track(&paths, "item-1", "track-en");
        speakers::upsert_item_speaker_setting(
            &paths,
            "item-1",
            "S1",
            None,
            None,
            None,
            Some(existing_ref.to_string_lossy().to_string()),
            Some(vec![existing_ref.to_string_lossy().to_string()]),
            None,
            None,
            None,
            Some("clone".to_string()),
            None,
        )
        .expect("speaker");
        let _ = generate_reference_candidates(
            &paths,
            VoiceReferenceCandidateGenerationRequest {
                item_id: "item-1".to_string(),
                track_id: Some("track-en".to_string()),
                speaker_key: Some("S1".to_string()),
                missing_only: false,
            },
        )
        .expect("generate");

        let updated = apply_reference_candidate(&paths, "item-1", "S1", "append").expect("apply");
        assert!(updated.tts_voice_profile_paths.len() >= 2);
        assert_eq!(
            updated.tts_voice_profile_paths[1],
            existing_ref.to_string_lossy().to_string()
        );
        assert!(PathBuf::from(&updated.tts_voice_profile_paths[0]).exists());
        assert_eq!(updated.voice_profile_id, None);
    }
}
