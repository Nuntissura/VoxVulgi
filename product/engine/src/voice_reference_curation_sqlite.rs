use super::*;
use crate::speakers;

pub fn generate_reference_curation_report(
    paths: &AppPaths,
    item_id: &str,
    speaker_key: &str,
) -> Result<VoiceReferenceCurationReport> {
    let setting = get_item_speaker_setting(paths, item_id, speaker_key)?;
    let reference_paths = setting.tts_voice_profile_paths.clone();
    if reference_paths.is_empty() {
        return Err(EngineError::InstallFailed(format!(
            "speaker {speaker_key} has no reference clips"
        )));
    }

    let curation_dir = report_dir(paths, item_id);
    std::fs::create_dir_all(&curation_dir)?;
    let temp_dir = curation_dir.join(format!("tmp_{}_{}", sanitize_key(speaker_key), now_ms()));
    std::fs::create_dir_all(&temp_dir)?;

    let mut analyzed: Vec<AnalyzedReference> = Vec::new();
    for (index, raw_path) in reference_paths.iter().enumerate() {
        let path = PathBuf::from(raw_path);
        if !path.exists() {
            analyzed.push(AnalyzedReference {
                path: raw_path.clone(),
                label: file_label(&path),
                stats: VoiceAudioStats::default(),
                warnings: vec![format!(
                    "Reference clip is missing: {}",
                    path.to_string_lossy()
                )],
                warn_count: 0,
                fail_count: 1,
            });
            continue;
        }
        let stats = analyze_reference_audio(paths, &path, &temp_dir, &format!("ref_{index:02}"))?;
        let warnings = jobs::voice_qc_messages(&stats, true, None, Some(speaker_key));
        let warn_count = warnings
            .iter()
            .filter(|(_, severity, _, _)| severity == "warn")
            .count();
        let fail_count = warnings
            .iter()
            .filter(|(_, severity, _, _)| severity == "fail")
            .count();
        analyzed.push(AnalyzedReference {
            path: path.to_string_lossy().to_string(),
            label: file_label(&path),
            stats,
            warnings: warnings
                .into_iter()
                .map(|(_, _, message, _)| message)
                .collect(),
            warn_count,
            fail_count,
        });
    }

    let median_pitch = median_pitch(
        &analyzed
            .iter()
            .filter_map(|entry| entry.stats.pitch_hz)
            .collect::<Vec<_>>(),
    );

    let mut ranked: Vec<VoiceReferenceCurationEntry> = analyzed
        .into_iter()
        .map(|entry| score_reference(entry, median_pitch))
        .collect();
    ranked.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.label.cmp(&b.label))
    });

    let recommended_ranked_paths = ranked
        .iter()
        .map(|entry| entry.path.clone())
        .collect::<Vec<_>>();
    let recommended_compact_paths = recommended_compact_paths(&ranked);
    let recommended_primary_path = ranked.first().map(|entry| entry.path.clone());
    for (index, entry) in ranked.iter_mut().enumerate() {
        entry.rank = index + 1;
        entry.recommended_primary = index == 0;
        entry.recommended_compact = recommended_compact_paths
            .iter()
            .any(|path| path == &entry.path);
    }

    let (json_path, markdown_path) = report_paths(paths, item_id, speaker_key);
    let report = VoiceReferenceCurationReport {
        schema_version: 1,
        generated_at_ms: now_ms(),
        item_id: item_id.to_string(),
        speaker_key: speaker_key.to_string(),
        reference_count: ranked.len(),
        recommended_primary_path,
        recommended_ranked_paths,
        recommended_compact_paths,
        summary: build_summary(&ranked),
        json_path: json_path.to_string_lossy().to_string(),
        markdown_path: markdown_path.to_string_lossy().to_string(),
        references: ranked,
    };
    std::fs::write(
        &json_path,
        format!("{}\n", serde_json::to_string_pretty(&report)?),
    )?;
    std::fs::write(&markdown_path, render_markdown(&report))?;
    let _ = std::fs::remove_dir_all(&temp_dir);
    Ok(report)
}

pub fn apply_reference_curation(
    paths: &AppPaths,
    item_id: &str,
    speaker_key: &str,
    mode: &str,
) -> Result<speakers::ItemSpeakerSetting> {
    let normalized_mode = normalize_mode(mode)?;
    let report = match load_reference_curation_report(paths, item_id, speaker_key)? {
        Some(value) => value,
        None => generate_reference_curation_report(paths, item_id, speaker_key)?,
    };
    let next_paths = match normalized_mode {
        "compact" => report.recommended_compact_paths.clone(),
        _ => report.recommended_ranked_paths.clone(),
    };
    if next_paths.is_empty() {
        return Err(EngineError::InstallFailed(format!(
            "reference curation produced no paths for speaker {speaker_key}"
        )));
    }

    let current = get_item_speaker_setting(paths, item_id, speaker_key)?;
    speakers::upsert_item_speaker_setting(
        paths,
        item_id,
        speaker_key,
        current.display_name.clone(),
        current.voice_profile_id.clone(),
        current.tts_voice_id.clone(),
        next_paths.first().cloned(),
        Some(next_paths),
        current.style_preset.clone(),
        current.prosody_preset.clone(),
        current.pronunciation_overrides.clone(),
        current.render_mode.clone(),
        current.subtitle_prosody_mode.clone(),
    )
}

fn get_item_speaker_setting(
    paths: &AppPaths,
    item_id: &str,
    speaker_key: &str,
) -> Result<speakers::ItemSpeakerSetting> {
    speakers::list_item_speaker_settings(paths, item_id)?
        .into_iter()
        .find(|setting| setting.speaker_key == speaker_key)
        .ok_or_else(|| {
            EngineError::InstallFailed(format!(
                "speaker setting not found for item={item_id} speaker={speaker_key}"
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use crate::speakers;
    use rusqlite::params;
    use tempfile::tempdir;

    #[test]
    fn generate_reference_curation_report_ranks_clean_reference_first() {
        let dir = tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        seed_item(&paths, "item-1");
        let good = dir.path().join("good.wav");
        let weak = dir.path().join("weak.wav");
        write_sine_wav(&good, 16_000, 7_000, 0.14);
        write_sine_wav(&weak, 16_000, 1_000, 0.01);

        speakers::upsert_item_speaker_setting(
            &paths,
            "item-1",
            "spk-1",
            Some("Speaker".to_string()),
            None,
            None,
            Some(good.to_string_lossy().to_string()),
            Some(vec![
                good.to_string_lossy().to_string(),
                weak.to_string_lossy().to_string(),
            ]),
            None,
            None,
            None,
            None,
            None,
        )
        .expect("upsert");

        let report = generate_reference_curation_report(&paths, "item-1", "spk-1").expect("report");
        assert_eq!(report.references.len(), 2);
        assert_eq!(
            report.references[0].path,
            good.to_string_lossy().to_string()
        );
        assert_eq!(
            report.recommended_primary_path.as_deref(),
            Some(good.to_string_lossy().as_ref())
        );
        assert!(report
            .recommended_compact_paths
            .contains(&good.to_string_lossy().to_string()));
    }

    #[test]
    fn apply_reference_curation_reorders_speaker_paths() {
        let dir = tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        seed_item(&paths, "item-1");
        let first = dir.path().join("first.wav");
        let second = dir.path().join("second.wav");
        write_sine_wav(&first, 16_000, 900, 0.01);
        write_sine_wav(&second, 16_000, 6_000, 0.12);

        speakers::upsert_item_speaker_setting(
            &paths,
            "item-1",
            "spk-1",
            None,
            Some("profile-1".to_string()),
            None,
            Some(first.to_string_lossy().to_string()),
            Some(vec![
                first.to_string_lossy().to_string(),
                second.to_string_lossy().to_string(),
            ]),
            Some("neutral".to_string()),
            None,
            None,
            None,
            None,
        )
        .expect("upsert");

        let updated =
            apply_reference_curation(&paths, "item-1", "spk-1", "ranked").expect("apply ranked");
        assert_eq!(
            updated.tts_voice_profile_paths[0],
            second.to_string_lossy().to_string()
        );
        assert_eq!(updated.voice_profile_id.as_deref(), Some("profile-1"));
        assert_eq!(updated.style_preset.as_deref(), Some("neutral"));
    }

    fn write_sine_wav(path: &Path, sample_rate: u32, duration_ms: i64, amplitude: f32) {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(path, spec).expect("create wav");
        let total_samples = ((sample_rate as f64) * (duration_ms as f64) / 1000.0).round() as usize;
        for index in 0..total_samples {
            let t = index as f32 / sample_rate as f32;
            let value = (t * 2.0 * std::f32::consts::PI * 220.0).sin() * amplitude;
            let sample = (value * i16::MAX as f32) as i16;
            writer.write_sample(sample).expect("sample");
        }
        writer.finalize().expect("finalize");
    }

    fn seed_item(paths: &AppPaths, item_id: &str) {
        let conn = db::open(paths).expect("db open");
        db::migrate(&conn).expect("migrate");
        conn.execute(
            "INSERT INTO library_item (
                id, created_at_ms, source_type, source_uri, title, media_path
            ) VALUES (?1, 0, 'local', ?2, ?3, ?4)",
            params![
                item_id,
                format!("file:///{item_id}"),
                item_id,
                format!("{item_id}.mp4")
            ],
        )
        .expect("seed item");
    }
}
