use super::*;
use crate::jobs;
use crate::subtitle_tracks;

pub fn generate_voice_benchmark_report(
    paths: &AppPaths,
    item_id: &str,
    track_id: &str,
    goal: Option<&str>,
) -> Result<VoiceBenchmarkReport> {
    let track = subtitle_tracks::get_track(paths, track_id)?;
    if track.item_id != item_id {
        return Err(crate::EngineError::InstallFailed(format!(
            "voice benchmark item_id mismatch: params.item_id={item_id} track.item_id={}",
            track.item_id
        )));
    }
    let doc = subtitle_tracks::load_document(paths, track_id)?;
    let goal = normalize_goal(goal);
    let mut candidates = build_candidate_reports(
        paths,
        item_id,
        &paths.derived_item_dir(item_id),
        &doc,
        track_id,
    )?;
    rank_candidates(&mut candidates, &goal);

    let (json_path, markdown_path) = benchmark_report_paths(paths, item_id, track_id, &goal);
    if let Some(parent) = json_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let report = VoiceBenchmarkReport {
        schema_version: 1,
        generated_at_ms: now_ms(),
        item_id: item_id.to_string(),
        track_id: track_id.to_string(),
        goal,
        recommended_candidate_id: candidates.first().map(|value| value.candidate_id.clone()),
        candidate_count: candidates.len(),
        summary: build_report_summary(&candidates),
        json_path: json_path.to_string_lossy().to_string(),
        markdown_path: markdown_path.to_string_lossy().to_string(),
        candidates,
    };
    let json = serde_json::to_string_pretty(&report)?;
    let markdown = render_markdown(&report);
    std::fs::write(&json_path, format!("{json}\n"))?;
    std::fs::write(&markdown_path, &markdown)?;
    archive_benchmark_snapshot(paths, &report, &json, &markdown)?;
    Ok(report)
}

fn build_candidate_reports(
    paths: &AppPaths,
    item_id: &str,
    item_dir: &Path,
    doc: &SubtitleDocument,
    track_id: &str,
) -> Result<Vec<VoiceBenchmarkCandidate>> {
    let specs = discover_manifest_candidates(paths, item_id, item_dir, track_id)?;
    if specs.is_empty() {
        return Err(crate::EngineError::InstallFailed(
            "no voice benchmark candidates found; render at least one TTS or voice-preserving output first"
                .to_string(),
        ));
    }

    let benchmark_dir = item_dir.join("voice_benchmark");
    let temp_root = benchmark_dir.join(format!("tmp_{}", now_ms()));
    std::fs::create_dir_all(&temp_root)?;

    let mut out = Vec::new();
    for spec in specs {
        let candidate_dir = temp_root.join(sanitize_benchmark_path_component(&spec.candidate_id));
        std::fs::create_dir_all(&candidate_dir)?;
        let (voice_report, voice_issues) =
            jobs::collect_voice_qc(paths, item_id, &spec.segments, &candidate_dir)?;
        out.push(summarize_candidate(doc, spec, voice_report, voice_issues));
    }

    let _ = std::fs::remove_dir_all(&temp_root);
    Ok(out)
}

fn discover_manifest_candidates(
    paths: &AppPaths,
    item_id: &str,
    item_dir: &Path,
    track_id: &str,
) -> Result<Vec<ManifestCandidateSpec>> {
    let tts_root = item_dir.join("tts_preview");
    let mut out = Vec::new();
    if !tts_root.exists() {
        return Ok(out);
    }

    for entry in std::fs::read_dir(&tts_root)?.flatten() {
        let backend_dir = entry.path();
        if !backend_dir.is_dir() {
            continue;
        }
        let Some(backend_name) = backend_dir.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        if let Some(spec) =
            load_manifest_candidate(paths, item_id, item_dir, track_id, backend_name, None)?
        {
            out.push(spec);
        }
        let variants_dir = backend_dir.join("variants");
        if !variants_dir.exists() {
            continue;
        }
        let Ok(variant_entries) = std::fs::read_dir(&variants_dir) else {
            continue;
        };
        for variant_entry in variant_entries.flatten() {
            let variant_path = variant_entry.path();
            if !variant_path.is_dir() {
                continue;
            }
            let Some(label) = variant_path.file_name().and_then(|value| value.to_str()) else {
                continue;
            };
            if let Some(spec) = load_manifest_candidate(
                paths,
                item_id,
                item_dir,
                track_id,
                backend_name,
                Some(label),
            )? {
                out.push(spec);
            }
        }
    }

    out.sort_by(|a, b| a.display_name.cmp(&b.display_name));
    Ok(out)
}

fn localization_preview_ready_for_benchmark(
    paths: &AppPaths,
    item_id: &str,
    variant_label: Option<&str>,
    dub_dir: &Path,
) -> Result<bool> {
    match jobs::localization_preview_consumer_outcome(paths, item_id, variant_label) {
        jobs::LocalizationPreviewConsumerOutcome::Active(path) => Ok(path.is_file()),
        jobs::LocalizationPreviewConsumerOutcome::CanonicalAbsence => Ok(
            dub_dir.join("mux_dub_preview_v1.mkv").is_file()
                || dub_dir.join("mux_dub_preview_v1.mp4").is_file(),
        ),
        jobs::LocalizationPreviewConsumerOutcome::LineageFailure(error) => Err(
            EngineError::InstallFailed(format!(
                "voice benchmark readiness refused localization preview with invalid immutable lineage: {error}"
            )),
        ),
    }
}

fn load_manifest_candidate(
    paths: &AppPaths,
    item_id: &str,
    item_dir: &Path,
    track_id: &str,
    backend_dir: &str,
    variant_label: Option<&str>,
) -> Result<Option<ManifestCandidateSpec>> {
    let manifest_path = manifest_path(item_dir, backend_dir, variant_label);
    if !manifest_path.exists() {
        return Ok(None);
    }
    let bytes = match std::fs::read(&manifest_path) {
        Ok(value) => value,
        Err(_) => return Ok(None),
    };
    let meta = match serde_json::from_slice::<TtsManifestMeta>(&bytes) {
        Ok(value) => value,
        Err(_) => return Ok(None),
    };
    let Some(meta_track_id) = meta
        .track_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    if meta_track_id != track_id {
        return Ok(None);
    }

    let backend_id = meta
        .backend
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(backend_dir)
        .to_string();
    let normalized_variant = normalize_variant_label(variant_label);
    let mut durations_by_index = HashMap::new();
    for segment in &meta.segments {
        if !segment.audio_exists {
            continue;
        }
        let Some(audio_path) = segment
            .audio_path
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
        else {
            continue;
        };
        if !audio_path.exists() {
            continue;
        }
        if let Some(ms) = wav_duration_ms_best_effort(&audio_path) {
            durations_by_index.insert(segment.index, ms);
        } else if let Ok(probe) = crate::ffmpeg::probe(paths, &audio_path) {
            if let Some(ms) = probe.duration_ms {
                durations_by_index.insert(segment.index, ms);
            }
        }
    }

    let display_name = match normalized_variant.as_deref() {
        Some(label) => format!("{} ({label})", backend_display_name(&backend_id)),
        None => backend_display_name(&backend_id).to_string(),
    };
    let variant_dir = tts_variant_dir(item_dir, backend_dir, normalized_variant.as_deref());
    let dub_dir = dub_variant_dir(item_dir, normalized_variant.as_deref());
    let mux_ready = localization_preview_ready_for_benchmark(
        paths,
        item_id,
        normalized_variant.as_deref(),
        &dub_dir,
    )?;
    let final_mix_ready = dub_dir.join("mix_dub_preview_v1.wav").exists() || mux_ready;
    let export_pack_ready = match normalized_variant.as_deref() {
        Some(label) => item_dir
            .join("exports")
            .join(format!("export_pack_v1_{label}.zip"))
            .exists(),
        None => item_dir.join("exports").join("export_pack_v1.zip").exists(),
    };

    Ok(Some(ManifestCandidateSpec {
        candidate_id: candidate_id(&backend_id, normalized_variant.as_deref()),
        display_name,
        backend_id: backend_id.clone(),
        variant_label: normalized_variant.clone(),
        manifest_path,
        segments: meta.segments,
        durations_by_index,
        converted_ratio: load_voice_preserving_ratio(&variant_dir, normalized_variant.as_deref()),
        voice_clone_outcome: meta.voice_clone_outcome,
        voice_clone_requested_segments: meta.voice_clone_requested_segments,
        voice_clone_converted_segments: meta.voice_clone_converted_segments,
        voice_clone_fallback_segments: meta.voice_clone_fallback_segments,
        voice_clone_standard_tts_segments: meta.voice_clone_standard_tts_segments,
        final_mix_ready,
        export_pack_ready,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use crate::subtitles::{SubtitleDocument, SubtitleSegment, SUBTITLE_JSON_SCHEMA_VERSION};
    use rusqlite::params;
    use sha2::{Digest, Sha256};
    use std::time::Duration;

    fn seed_active_preview_lineage(
        paths: &AppPaths,
        item_id: &str,
        hash_source: &[u8],
        artifact_bytes: Option<&[u8]>,
        phase: &str,
    ) -> (PathBuf, PathBuf) {
        db::ensure_schema(paths).expect("schema");
        let generation_id = format!("localization-preview-{}", "b".repeat(64));
        let dub_dir = paths.derived_item_dir(item_id).join("dub_preview");
        std::fs::create_dir_all(&dub_dir).expect("dub dir");
        let fixed = dub_dir.join("mux_dub_preview_v1.mkv");
        std::fs::write(&fixed, b"fixed-fallback-must-not-mask-lineage-failure")
            .expect("fixed fallback");
        let artifact = dub_dir.join(format!("mux_dub_preview_v1.gen-{}.mkv", "b".repeat(64)));
        if let Some(bytes) = artifact_bytes {
            std::fs::write(&artifact, bytes).expect("immutable artifact fixture");
        }
        let expected_sha = format!("{:x}", Sha256::digest(hash_source));
        let conn = db::open(paths).expect("db");
        conn.execute(
            "INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path) VALUES(?1,1,'local_file','file://source','Source','source.mp4')",
            [item_id],
        )
        .expect("item");
        let job_id = format!("mux-{item_id}");
        conn.execute(
            "INSERT INTO job(id,item_id,type,status,progress,params_json,created_at_ms,logs_path) VALUES(?1,?2,'mux_dub_preview_v1','succeeded',1,'{}',1,'mux.log')",
            params![job_id, item_id],
        )
        .expect("job");
        conn.execute(
            "INSERT INTO localization_preview_publication(generation_id,item_id,variant_key,input_fingerprint_sha256,input_fingerprint_json,artifact_path,artifact_bytes,artifact_sha256,staging_path,source_job_id,phase,created_at_ms,updated_at_ms) VALUES(?1,?2,'','fingerprint','{}',?3,?4,?5,?6,?7,?8,1,1)",
            params![
                generation_id,
                item_id,
                artifact.to_string_lossy(),
                hash_source.len() as i64,
                expected_sha,
                dub_dir.join("missing-staging.mkv").to_string_lossy(),
                job_id,
                phase,
            ],
        )
        .expect("publication");
        if phase != "committed" {
            conn.execute_batch(
                "DROP TRIGGER trg_localization_preview_active_committed_insert;
                 DROP TRIGGER trg_localization_preview_active_committed_update;",
            )
            .expect("simulate upgraded pre-v44 active pointer");
        }
        conn.execute(
            "INSERT INTO localization_preview_active(item_id,variant_key,generation_id,source_job_created_at_ms,source_job_id,updated_at_ms) VALUES(?1,'',?2,1,?3,1)",
            params![item_id, generation_id, job_id],
        )
        .expect("active");
        (dub_dir, fixed)
    }

    #[test]
    fn benchmark_readiness_falls_back_only_for_canonical_absence() {
        let absent_dir = tempfile::tempdir().expect("absent tempdir");
        let absent_paths = AppPaths::new(absent_dir.path().join("app"));
        absent_paths.ensure_dirs().expect("absent dirs");
        db::ensure_schema(&absent_paths).expect("absent schema");
        let absent_dub = absent_paths
            .derived_item_dir("absent-item")
            .join("dub_preview");
        std::fs::create_dir_all(&absent_dub).expect("absent dub dir");
        std::fs::write(absent_dub.join("mux_dub_preview_v1.mp4"), b"historical-mp4")
            .expect("historical fallback");
        assert!(localization_preview_ready_for_benchmark(
            &absent_paths,
            "absent-item",
            None,
            &absent_dub,
        )
        .expect("canonical absence permits historical compatibility"));

        let missing_dir = tempfile::tempdir().expect("missing tempdir");
        let missing_paths = AppPaths::new(missing_dir.path().join("app"));
        missing_paths.ensure_dirs().expect("missing dirs");
        let (missing_dub, _) = seed_active_preview_lineage(
            &missing_paths,
            "missing-item",
            b"trusted-bytes",
            None,
            "committed",
        );
        assert!(localization_preview_ready_for_benchmark(
            &missing_paths,
            "missing-item",
            None,
            &missing_dub,
        )
        .is_err());

        let tamper_dir = tempfile::tempdir().expect("tamper tempdir");
        let tamper_paths = AppPaths::new(tamper_dir.path().join("app"));
        tamper_paths.ensure_dirs().expect("tamper dirs");
        let (tamper_dub, _) = seed_active_preview_lineage(
            &tamper_paths,
            "tamper-item",
            b"trusted-bytes",
            Some(b"tampered-byte"),
            "committed",
        );
        assert_eq!(b"trusted-bytes".len(), b"tampered-byte".len());
        assert!(localization_preview_ready_for_benchmark(
            &tamper_paths,
            "tamper-item",
            None,
            &tamper_dub,
        )
        .is_err());

        let published_dir = tempfile::tempdir().expect("published tempdir");
        let published_paths = AppPaths::new(published_dir.path().join("app"));
        published_paths.ensure_dirs().expect("published dirs");
        let (published_dub, _) = seed_active_preview_lineage(
            &published_paths,
            "published-item",
            b"trusted-bytes",
            Some(b"trusted-bytes"),
            "published",
        );
        assert!(
            localization_preview_ready_for_benchmark(
                &published_paths,
                "published-item",
                None,
                &published_dub,
            )
            .is_err(),
            "benchmark must not use fixed legacy bytes while active lineage is published"
        );
    }

    #[test]
    fn discover_manifest_candidates_reads_base_and_variant_manifests() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        db::ensure_schema(&paths).expect("canonical absence fixture schema");
        let item_dir = paths.derived_item_dir("item-1");
        let base_dir = item_dir.join("tts_preview").join("dub_voice_preserving_v1");
        let variant_dir = base_dir.join("variants").join("alt_a");
        std::fs::create_dir_all(&variant_dir).expect("variant dir");

        let audio_path = base_dir.join("seg_0001.wav");
        write_sine_wav(&audio_path, 16_000, 700);
        let manifest = serde_json::json!({
            "backend": "dub_voice_preserving_v1",
            "track_id": "track-1",
            "segments": [{
                "index": 1,
                "start_ms": 0,
                "end_ms": 1000,
                "speaker": "S1",
                "audio_path": audio_path.to_string_lossy().to_string(),
                "audio_exists": true
            }]
        });
        std::fs::write(
            base_dir.join("manifest.json"),
            format!(
                "{}\n",
                serde_json::to_string_pretty(&manifest).expect("manifest")
            ),
        )
        .expect("write manifest");
        std::fs::write(
            variant_dir.join("manifest.json"),
            format!(
                "{}\n",
                serde_json::to_string_pretty(&manifest).expect("variant")
            ),
        )
        .expect("write variant manifest");

        let candidates =
            discover_manifest_candidates(&paths, "item-1", &item_dir, "track-1").expect("discover");
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].backend_id, "dub_voice_preserving_v1");
        assert_eq!(candidates[1].variant_label.as_deref(), Some("alt_a"));
    }

    #[test]
    fn generate_voice_benchmark_report_writes_json_and_markdown() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        if crate::cmd::command(paths.ffmpeg_cmd())
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
        db::ensure_schema(&paths).expect("schema");
        seed_item_and_track(&paths);

        let item_dir = paths.derived_item_dir("item-1");
        let base_dir = item_dir.join("tts_preview").join("dub_voice_preserving_v1");
        std::fs::create_dir_all(&base_dir).expect("base dir");
        let audio_path = base_dir.join("seg_0001.wav");
        write_sine_wav(&audio_path, 16_000, 900);
        let manifest = serde_json::json!({
            "backend": "dub_voice_preserving_v1",
            "track_id": "track-1",
            "segments": [{
                "index": 1,
                "start_ms": 0,
                "end_ms": 1200,
                "speaker": "S1",
                "audio_path": audio_path.to_string_lossy().to_string(),
                "audio_exists": true
            }]
        });
        std::fs::write(
            base_dir.join("manifest.json"),
            format!(
                "{}\n",
                serde_json::to_string_pretty(&manifest).expect("manifest")
            ),
        )
        .expect("write manifest");
        std::fs::write(
            base_dir.join("tts_voice_preserving_report.json"),
            "{\n  \"segments_total\": 1,\n  \"segments_base_ok\": 1,\n  \"segments_converted_ok\": 1\n}\n",
        )
        .expect("write report");

        let reference_path = paths.base_dir.join("refs").join("speaker.wav");
        if let Some(parent) = reference_path.parent() {
            std::fs::create_dir_all(parent).expect("refs dir");
        }
        write_sine_wav(&reference_path, 16_000, 1300);
        crate::speakers::upsert_item_speaker_setting(
            &paths,
            "item-1",
            "S1",
            Some("Speaker 1".to_string()),
            None,
            None,
            Some(reference_path.to_string_lossy().to_string()),
            Some(vec![reference_path.to_string_lossy().to_string()]),
            None,
            None,
            None,
            None,
            None,
        )
        .expect("speaker");

        let report = generate_voice_benchmark_report(&paths, "item-1", "track-1", Some("balanced"))
            .expect("report");
        assert_eq!(report.candidate_count, 1);
        assert!(Path::new(&report.json_path).exists());
        assert!(Path::new(&report.markdown_path).exists());
        let history = list_voice_benchmark_history(&paths, "item-1", "track-1", Some("balanced"))
            .expect("history");
        assert_eq!(history.len(), 1);
        assert!(Path::new(&history[0].json_path).exists());
        assert!(Path::new(&history[0].markdown_path).exists());
    }

    #[test]
    fn export_voice_benchmark_leaderboard_writes_json_markdown_and_csv() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        if crate::cmd::command(paths.ffmpeg_cmd())
            .arg("-version")
            .output()
            .is_err()
        {
            return;
        }
        db::ensure_schema(&paths).expect("schema");
        seed_item_and_track(&paths);

        let item_dir = paths.derived_item_dir("item-1");
        let base_dir = item_dir.join("tts_preview").join("dub_voice_preserving_v1");
        let variant_dir = base_dir.join("variants").join("alt_a");
        std::fs::create_dir_all(&variant_dir).expect("variant dir");
        let base_audio = base_dir.join("seg_0001.wav");
        let variant_audio = variant_dir.join("seg_0001.wav");
        write_sine_wav(&base_audio, 16_000, 900);
        write_sine_wav(&variant_audio, 16_000, 1100);
        let base_manifest = serde_json::json!({
            "backend": "dub_voice_preserving_v1",
            "track_id": "track-1",
            "segments": [{
                "index": 1,
                "start_ms": 0,
                "end_ms": 1200,
                "speaker": "S1",
                "audio_path": base_audio.to_string_lossy().to_string(),
                "audio_exists": true
            }]
        });
        let variant_manifest = serde_json::json!({
            "backend": "dub_voice_preserving_v1",
            "track_id": "track-1",
            "segments": [{
                "index": 1,
                "start_ms": 0,
                "end_ms": 1200,
                "speaker": "S1",
                "audio_path": variant_audio.to_string_lossy().to_string(),
                "audio_exists": true
            }]
        });
        std::fs::write(
            base_dir.join("manifest.json"),
            format!(
                "{}\n",
                serde_json::to_string_pretty(&base_manifest).expect("base manifest")
            ),
        )
        .expect("write base manifest");
        std::fs::write(
            variant_dir.join("manifest.json"),
            format!(
                "{}\n",
                serde_json::to_string_pretty(&variant_manifest).expect("variant manifest")
            ),
        )
        .expect("write variant manifest");
        std::fs::write(
            base_dir.join("tts_voice_preserving_report.json"),
            "{\n  \"segments_total\": 1,\n  \"segments_base_ok\": 1,\n  \"segments_converted_ok\": 1\n}\n",
        )
        .expect("write base report");
        std::fs::write(
            variant_dir.join("tts_voice_preserving_report_alt_a.json"),
            "{\n  \"segments_total\": 1,\n  \"segments_base_ok\": 1,\n  \"segments_converted_ok\": 1\n}\n",
        )
        .expect("write variant report");

        let reference_path = paths.base_dir.join("refs").join("speaker.wav");
        if let Some(parent) = reference_path.parent() {
            std::fs::create_dir_all(parent).expect("refs dir");
        }
        write_sine_wav(&reference_path, 16_000, 1300);
        crate::speakers::upsert_item_speaker_setting(
            &paths,
            "item-1",
            "S1",
            Some("Speaker 1".to_string()),
            None,
            None,
            Some(reference_path.to_string_lossy().to_string()),
            Some(vec![reference_path.to_string_lossy().to_string()]),
            None,
            None,
            None,
            None,
            None,
        )
        .expect("speaker");

        let first = generate_voice_benchmark_report(&paths, "item-1", "track-1", Some("balanced"))
            .expect("first report");
        std::thread::sleep(Duration::from_millis(2));
        let second = generate_voice_benchmark_report(&paths, "item-1", "track-1", Some("balanced"))
            .expect("second report");

        let export =
            export_voice_benchmark_leaderboard(&paths, "item-1", "track-1", Some("balanced"))
                .expect("export");
        assert!(Path::new(&export.json_path).exists());
        assert!(Path::new(&export.markdown_path).exists());
        assert!(Path::new(&export.csv_path).exists());
        assert!(export.source_report_count >= 2);
        assert!(export.rows.len() >= 2);
        assert_eq!(
            export.latest_report_json_path.as_deref(),
            Some(second.json_path.as_str())
        );
        assert!(export
            .history
            .iter()
            .any(|entry| entry.generated_at_ms == first.generated_at_ms));
    }

    fn seed_item_and_track(paths: &AppPaths) {
        let conn = db::open(paths).expect("open db");
        db::migrate(&conn).expect("migrate");
        conn.execute(
            "INSERT INTO library_item (id, created_at_ms, source_type, source_uri, title, media_path) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params!["item-1", 1_i64, "file", "file://item-1", "Item 1", "D:/media/item1.mp4"],
        )
        .expect("insert item");

        let doc = SubtitleDocument {
            schema_version: SUBTITLE_JSON_SCHEMA_VERSION,
            kind: "translated".to_string(),
            lang: "eng".to_string(),
            segments: vec![SubtitleSegment {
                index: 1,
                start_ms: 0,
                end_ms: 1200,
                text: "Hello world".to_string(),
                speaker: Some("S1".to_string()),
            }],
        };
        let track_path = paths
            .derived_item_dir("item-1")
            .join("translate")
            .join("track.json");
        if let Some(parent) = track_path.parent() {
            std::fs::create_dir_all(parent).expect("track dir");
        }
        std::fs::write(
            &track_path,
            format!(
                "{}\n",
                serde_json::to_string_pretty(&doc).expect("doc json")
            ),
        )
        .expect("write track");
        conn.execute(
            "INSERT INTO subtitle_track (id, item_id, kind, lang, format, path, created_by, version) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                "track-1",
                "item-1",
                "translated",
                "eng",
                "ytfetch_subtitle_json_v1",
                track_path.to_string_lossy().to_string(),
                "test",
                1_i64
            ],
        )
        .expect("insert track");
    }

    fn write_sine_wav(path: &Path, sample_rate: u32, duration_ms: u32) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("wav dir");
        }
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(path, spec).expect("wav create");
        let total_samples = ((sample_rate as u64) * (duration_ms as u64) / 1000) as usize;
        for index in 0..total_samples {
            let t = index as f32 / sample_rate as f32;
            let sample =
                (0.25 * (2.0 * std::f32::consts::PI * 220.0 * t).sin() * i16::MAX as f32) as i16;
            writer.write_sample(sample).expect("sample");
        }
        writer.finalize().expect("finalize");
    }
}
