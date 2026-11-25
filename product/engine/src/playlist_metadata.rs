use super::*;

pub(super) const METADATA_BATCH_SIZE: usize = 256;
const METADATA_TEMPLATE: &str = "%(.{id,title,timestamp,release_timestamp,webpage_url,original_url,channel,channel_id,uploader,uploader_id,upload_date,availability,thumbnail})j";

const TRIAL_CACHED_DATES: &str = r#"
SELECT media_id, published_at_ms FROM media_provider_metadata
    WITH INDEX idx_vv_provider_metadata_source
    WHERE service='youtube' AND media_id IN $ids AND published_at_ms>0
        AND source_operation IN ['single_download','subscription_date_resolution'];
"#;

const TRIAL_CACHED_DATE_OBSERVATIONS: &str = r#"
SELECT media_id, payload_json, observed_at_ms, observation_id FROM media_provider_metadata_observation
    WITH INDEX idx_vv_provider_metadata_observation_source
    WHERE service='youtube' AND media_id IN $ids AND accepted IN [1,true]
        AND source_operation IN ['single_download','subscription_date_resolution']
    ORDER BY observed_at_ms DESC, observation_id DESC;
"#;

fn decode_batch(
    videos: &[IndexedVideo],
    output: &std::process::Output,
) -> Result<HashMap<String, DateResolution>> {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let errors = stderr
        .lines()
        .filter(|line| line.trim_start().starts_with("ERROR:"))
        .collect::<Vec<_>>();
    if errors.iter().any(|line| !metadata_is_unavailable(line))
        || (!output.status.success() && errors.is_empty())
    {
        return Err(EngineError::InstallFailed(format!(
            "publication-date metadata failed (code={:?}): {}",
            output.status.code(),
            stderr.trim()
        )));
    }
    let expected = videos
        .iter()
        .map(|video| (video.source.media_id.as_str(), video))
        .collect::<HashMap<_, _>>();
    let mut failed_ids = HashSet::new();
    for error in &errors {
        let Some(id) = expected
            .keys()
            .find(|id| error.contains(&format!("] {id}:")))
        else {
            return Err(EngineError::InstallFailed(
                "metadata error could not be attributed to an exact requested video".into(),
            ));
        };
        failed_ids.insert((*id).to_string());
    }
    let mut results = HashMap::new();
    let mut observations = Vec::new();
    // The refresh the calling worker thread executes.
    let sink = crate::surreal_provider_metadata::metadata_sink_for_current_thread();
    for line in output
        .stdout
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.iter().all(u8::is_ascii_whitespace))
    {
        let mut value: serde_json::Value = serde_json::from_slice(line)?;
        let id = json_non_empty(&value, "id").ok_or_else(|| {
            EngineError::InstallFailed("publication-date metadata has no identity".into())
        })?;
        let video = expected.get(id.as_str()).ok_or_else(|| {
            EngineError::InstallFailed(
                "publication-date metadata returned an unexpected identity".into(),
            )
        })?;
        if results.contains_key(&id) {
            return Err(EngineError::InstallFailed(
                "publication-date metadata repeated an identity".into(),
            ));
        }
        let timestamp = ["timestamp", "release_timestamp"].iter().find_map(|field| {
            value
                .get(*field)
                .and_then(serde_json::Value::as_f64)
                .filter(|value| {
                    value.is_finite() && *value > 0.0 && *value < (i64::MAX as f64) / 1000.0
                })
        });
        if let Some(timestamp) = timestamp {
            value["timestamp"] = serde_json::json!(timestamp);
        }
        if let Some(sink) = sink.as_deref() {
            if let Some(observation) = ytdlp_provider_metadata_observation(
                &value,
                &video.url,
                Some(sink.job_id()),
                sink.subscription_id(),
                "subscription_date_resolution",
            ) {
                observations.push(observation);
            }
        }
        let resolution = timestamp
            .map(|seconds| DateResolution::Known((seconds * 1000.0).round() as i64))
            .unwrap_or_else(|| {
                DateResolution::Held(
                    "Publication timestamp is unavailable; held for a future metadata check".into(),
                )
            });
        results.insert(id, resolution);
    }
    // Stored before the dates are used, so the next refresh reads them from the store
    // (`cached_trial_publication_dates`) instead of asking the provider again. A failed write
    // fails the refresh, as in the SQLite index.
    if let Some(sink) = sink.as_deref() {
        sink.upsert_enumeration(observations)?;
    }
    for video in videos {
        if failed_ids.contains(&video.source.media_id) {
            results.insert(
                video.source.media_id.clone(),
                DateResolution::Held(
                    "Provider reports this video is unavailable to the current session".into(),
                ),
            );
        }
        results
            .entry(video.source.media_id.clone())
            .or_insert_with(|| {
                let exact = format!("] {}:", video.source.media_id);
                let unavailable = errors.iter().any(|line| line.contains(&exact));
                DateResolution::Held(
                    if unavailable {
                        "Provider reports this video is unavailable to the current session"
                    } else {
                        "No exact metadata response was returned; held for a future metadata check"
                    }
                    .into(),
                )
            });
    }
    Ok(results)
}

fn metadata_args(sleep_requests_secs: u32) -> Vec<String> {
    let mut args = [
        "--socket-timeout", "30", "--encoding", "utf-8", "--skip-download",
        "--no-playlist", "--no-warnings", "--ignore-errors", "--print", METADATA_TEMPLATE,
    ].map(str::to_string).to_vec();
    args.extend(["--sleep-requests".into(), sleep_requests_secs.to_string()]);
    args
}

pub(super) fn resolve_trial(
    paths: &AppPaths,
    store: &crate::surreal_trial::SurrealTrial,
    videos: &[IndexedVideo],
    cookie_file: Option<&Path>,
    sleep_requests_secs: u32,
    canceled: &dyn Fn() -> bool,
) -> Result<HashMap<String, DateResolution>> {
    if canceled() {
        return Err(yt_dlp_cancellation_error(job_runner_shutdown_requested()));
    }
    let mut results = cached_trial_publication_dates(store, videos, canceled)?;
    let missing: Vec<_> = videos.iter()
        .filter(|video| !results.contains_key(&video.source.media_id))
        .cloned()
        .collect();
    let Some(first) = missing.first() else { return Ok(results); };
    let mut args = metadata_args(sleep_requests_secs);
    if let Some(path) = cookie_file {
        args.extend(["--cookies".into(), path.to_string_lossy().into_owned()]);
    }
    let js_runtime_available = append_yt_dlp_runtime_args_with(
        paths, &mut args, &first.url, cookie_file.is_some(), Some(store),
    )?;
    let mut next_request = Instant::now();
    for batch in missing.chunks(METADATA_BATCH_SIZE) {
        while Instant::now() < next_request {
            if canceled() {
                return Err(yt_dlp_cancellation_error(job_runner_shutdown_requested()));
            }
            thread::sleep(Duration::from_millis(100));
        }
        let mut batch_args = args.clone();
        // At most 256 fixed-length canonical YouTube URLs fit within the Windows argv limit.
        batch_args.extend(batch.iter().map(|video| video.url.clone()));
        let output = run_yt_dlp_metadata_batch_with(
            paths, &batch_args, None, YT_DLP_EXPAND_TIMEOUT_SECS, Some(canceled), Some(store),
        );
        next_request = Instant::now() + Duration::from_secs(sleep_requests_secs.into());
        let decoded = output.and_then(|output| decode_batch(batch, &output))
            .map_err(|error| augment_yt_dlp_error(&batch[0].url, error, false, cookie_file.is_some(), js_runtime_available))?;
        results.extend(decoded);
    }
    Ok(results)
}

fn cached_trial_publication_dates(
    store: &crate::surreal_trial::SurrealTrial,
    videos: &[IndexedVideo],
    canceled: &dyn Fn() -> bool,
) -> Result<HashMap<String, DateResolution>> {
    use crate::surreal_trial_work_store::result_rows;

    let mut dates = HashMap::new();
    for page in videos.chunks(METADATA_BATCH_SIZE) {
        if canceled() {
            return Err(yt_dlp_cancellation_error(job_runner_shutdown_requested()));
        }
        let ids: Vec<_> = page.iter().map(|video| video.source.media_id.as_str()).collect();
        let cached = store.query(TRIAL_CACHED_DATES, serde_json::json!({"ids":ids}))
            .map_err(EngineError::InstallFailed)?;
        for row in result_rows(&cached, 0).map_err(EngineError::InstallFailed)? {
            if let (Some(id), Some(date)) = (row["media_id"].as_str(), row["published_at_ms"].as_i64()) {
                dates.insert(id.to_owned(), DateResolution::Known(date));
            }
        }
        let missing: Vec<_> = ids.into_iter().filter(|id| !dates.contains_key(*id)).collect();
        if missing.is_empty() {
            continue;
        }
        let observations = store.query(TRIAL_CACHED_DATE_OBSERVATIONS, serde_json::json!({"ids":missing}))
            .map_err(EngineError::InstallFailed)?;
        for row in result_rows(&observations, 0).map_err(EngineError::InstallFailed)? {
            let Some(id) = row["media_id"].as_str() else { continue; };
            let date = row["payload_json"].as_str()
                .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
                .and_then(|payload| payload["published_at_ms"].as_i64());
            if let Some(date) = date.filter(|value| *value > 0) {
                dates.entry(id.to_owned()).or_insert(DateResolution::Known(date));
            }
        }
    }
    Ok(dates)
}

/// WP-0354 L1 store test, run for a refresh the calling thread registered: one metadata answer
/// is decoded and stored, and the next date lookup for the same videos is answered by the store.
#[cfg(test)]
pub(crate) fn date_resolution_store_scenario(store: &crate::surreal_trial::SurrealTrial) {
    let video = |id: &str| {
        let url = format!("https://www.youtube.com/watch?v={id}");
        IndexedVideo { source: library::canonical_media_source(&url).unwrap(), url, title: None, published_at_ms: None }
    };
    let videos = [video("AAAAAAAAAA1"), video("AAAAAAAAAA2"), video("AAAAAAAAAA3")];
    let known = |dates: &HashMap<String, DateResolution>, id: &str| match dates.get(id) {
        Some(DateResolution::Known(date)) => Some(*date),
        _ => None,
    };
    assert!(cached_trial_publication_dates(store, &videos, &|| false).unwrap().is_empty(), "nothing is stored yet");
    let stdout = [
        serde_json::json!({"id": "AAAAAAAAAA1", "title": "Dated", "timestamp": 1_700_000_000,
            "webpage_url": "https://www.youtube.com/watch?v=AAAAAAAAAA1", "channel": "Channel", "channel_id": "UC1"}),
        serde_json::json!({"id": "AAAAAAAAAA2", "title": "No date yet"}),
    ].map(|line| format!("{line}\n")).concat();
    let output = std::process::Output {
        status: std::process::ExitStatus::default(),
        stdout: stdout.into_bytes(),
        stderr: b"ERROR: [youtube] AAAAAAAAAA3: Private video\n".to_vec(),
    };
    let resolved = decode_batch(&videos, &output).unwrap();
    assert_eq!(known(&resolved, "AAAAAAAAAA1"), Some(1_700_000_000_000));
    assert!(matches!(resolved.get("AAAAAAAAAA2"), Some(DateResolution::Held(_))));
    assert!(matches!(resolved.get("AAAAAAAAAA3"), Some(DateResolution::Held(_))));
    let cached = cached_trial_publication_dates(store, &videos, &|| false).unwrap();
    assert_eq!(known(&cached, "AAAAAAAAAA1"), Some(1_700_000_000_000), "the stored date answers the next refresh");
    assert_eq!(cached.len(), 1, "a video without a date is asked again");
}
