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
    context: &IndexContext<'_>,
    videos: &[IndexedVideo],
    output: &std::process::Output,
) -> Result<HashMap<String, DateResolution>> {
    decode_batch_with(Some(context), videos, output)
}

fn decode_batch_with(
    context: Option<&IndexContext<'_>>,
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
        if let Some(context) = context {
            if let Some(observation) = ytdlp_provider_metadata_observation(
                &value,
                &video.url,
                Some(context.job_id),
                Some(&context.sub.id),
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
    // WP-0354 MT-04: only the SQLite subscription index passes a context; SurrealDB resolves dates
    // through `resolve_trial`, which passes none and stores observations in its own store.
    #[cfg(not(feature = "surreal_only"))]
    if let Some(context) = context {
        provider_metadata::upsert_provider_metadata_enumeration(context.paths, observations)?;
    }
    #[cfg(feature = "surreal_only")]
    let _ = observations;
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

#[cfg(all(test, not(feature = "surreal_only")))]
mod tests {
    use super::super::tests::{context, fixture, video};
    use super::*;

    fn output(code: u32, stdout: &str, stderr: &str) -> std::process::Output {
        #[cfg(windows)]
        let status = {
            use std::os::windows::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(code)
        };
        #[cfg(not(windows))]
        let status = {
            use std::os::unix::process::ExitStatusExt;
            std::process::ExitStatus::from_raw((code as i32) << 8)
        };
        std::process::Output {
            status,
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.as_bytes().to_vec(),
        }
    }

    #[test]
    fn wp0341_metadata_batch_reconciles_unordered_exact_ids_and_holds_unavailable() {
        let (dir, paths, sub, params) = fixture(0);
        let archived = HashSet::new();
        let destination = dir.path().join("downloads");
        let context = context(&paths, &sub, &params, &destination, &archived);
        let videos = vec![
            video(1, None),
            video(2, None),
            video(3, None),
            video(4, None),
        ];
        let output=output(1,"{\"id\":\"idx00000003\",\"title\":\"Newest\",\"release_timestamp\":300}\n{\"id\":\"idx00000001\",\"title\":\"Old\",\"timestamp\":100}\n{\"id\":\"idx00000004\",\"title\":\"Unknown\"}\n","ERROR: [youtube] idx00000002: Private video");
        let results = decode_batch(&context, &videos, &output).unwrap();
        assert_eq!(results.len(), 4);
        assert!(matches!(
            results.get("idx00000003"),
            Some(DateResolution::Known(300000))
        ));
        assert!(matches!(
            results.get("idx00000001"),
            Some(DateResolution::Known(100000))
        ));
        assert!(matches!(
            results.get("idx00000002"),
            Some(DateResolution::Held(_))
        ));
        assert!(matches!(
            results.get("idx00000004"),
            Some(DateResolution::Held(_))
        ));
        let dates = cached_publication_dates(&paths, &videos).unwrap();
        assert_eq!(dates.get("idx00000003"), Some(&300000));
        assert_eq!(dates.get("idx00000001"), Some(&100000));
    }

    #[test]
    fn wp0341_metadata_batch_auth_rate_network_and_unattributed_errors_block_publication() {
        let (dir, paths, sub, params) = fixture(0);
        let archived = HashSet::new();
        let destination = dir.path().join("downloads");
        let context = context(&paths, &sub, &params, &destination, &archived);
        let videos = vec![video(1, None), video(2, None)];
        for error in [
            "ERROR: [youtube] idx00000002: Private video: sign in to confirm your account",
            "ERROR: [youtube] idx00000002: HTTP Error429: Too Many Requests",
            "ERROR: [youtube] idx00000002: connection reset",
            "ERROR: [youtube] idx00000009: Private video",
        ] {
            assert!(
                decode_batch(
                    &context,
                    &videos,
                    &output(1, "{\"id\":\"idx00000001\",\"timestamp\":100}\n", error)
                )
                .is_err(),
                "{error}"
            );
        }
        assert!(decode_batch(&context, &videos, &output(1, "", "")).is_err());
        assert!(decode_batch(
            &context,
            &videos,
            &output(0, "{\"id\":\"idx00000009\",\"timestamp\":100}\n", "")
        )
        .is_err());
        assert!(decode_batch(
            &context,
            &videos,
            &output(
                0,
                "{\"id\":\"idx00000001\"}\n{\"id\":\"idx00000001\"}\n",
                ""
            )
        )
        .is_err());
        assert_eq!(
            db::open_readonly(&paths)
                .unwrap()
                .query_row("SELECT COUNT(*) FROM media_provider_metadata", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap(),
            0
        );
    }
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
        let decoded = output.and_then(|output| decode_batch_with(None, batch, &output))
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

pub(super) struct DateLookup {
    args: Vec<String>,
    cookie_file: Option<PathBuf>,
    using_browser_cookies: bool,
    auth_cookie_present: bool,
    js_runtime_available: bool,
    next_request: Instant,
}

impl DateLookup {
    #[cfg(not(feature = "surreal_only"))]
    pub(super) fn new(context: &IndexContext<'_>, video_url: &str) -> Result<Self> {
        let mut args = metadata_args(context.sleep_requests_secs);
        let cookie_file = context
            .auth_cookie
            .map(|cookie| {
                write_auth_cookie_as_netscape_temp_file(
                    context.paths,
                    &context.sub.source_url,
                    cookie,
                )
            })
            .transpose()?;
        let auth_cookie_present = cookie_file.is_some();
        if let Some(path) = cookie_file.as_ref() {
            args.extend(["--cookies".into(), path.to_string_lossy().into_owned()]);
        }
        let using_browser_cookies = context.use_browser_cookies && !auth_cookie_present;
        if using_browser_cookies {
            args.extend([
                "--cookies-from-browser".into(),
                browser_cookie_source_for_request(true, context.browser_source)?.ok_or_else(
                    || {
                        EngineError::InstallFailed(
                            "subscription browser source is unavailable".into(),
                        )
                    },
                )?,
            ]);
        }
        let runtime =
            append_yt_dlp_runtime_args(context.paths, &mut args, video_url, auth_cookie_present);
        match runtime {
            Ok(js_runtime_available) => Ok(Self {
                args,
                cookie_file,
                using_browser_cookies,
                auth_cookie_present,
                js_runtime_available,
                next_request: Instant::now(),
            }),
            Err(error) => {
                if let Some(path) = cookie_file {
                    let _ = std::fs::remove_file(path);
                }
                Err(error)
            }
        }
    }

    #[cfg(not(feature = "surreal_only"))]
    pub(super) fn resolve_batch(
        &mut self,
        context: &IndexContext<'_>,
        videos: &[IndexedVideo],
    ) -> Result<HashMap<String, DateResolution>> {
        if videos.len() > METADATA_BATCH_SIZE {
            return Err(EngineError::InstallFailed(
                "publication-date metadata batch exceeds its bounded request limit".into(),
            ));
        }
        let Some(first) = videos.first() else {
            return Ok(HashMap::new());
        };
        while Instant::now() < self.next_request {
            check_current(context.paths, context.job_id)?;
            thread::sleep(Duration::from_millis(100));
        }
        check_current(context.paths, context.job_id)?;
        let mut args = self.args.clone();
        // Keep one actual URL in argv so the existing protected-runtime gate remains mandatory.
        args.push(first.url.clone());
        let batch_file = if videos.len() > 1 {
            let folder = context.paths.job_artifacts_dir(context.job_id);
            std::fs::create_dir_all(&folder)?;
            let path = folder.join(format!("subscription_dates_{}.urls", Uuid::new_v4()));
            let urls = videos[1..]
                .iter()
                .map(|video| video.url.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            std::fs::write(&path, urls)?;
            args.extend(["--batch-file".into(), path.to_string_lossy().into_owned()]);
            Some(path)
        } else {
            None
        };
        let output = run_yt_dlp_metadata_batch(
            context.paths,
            &args,
            Some(context.job_id),
            YT_DLP_EXPAND_TIMEOUT_SECS,
        );
        self.next_request =
            Instant::now() + Duration::from_secs(context.sleep_requests_secs as u64);
        if let Some(path) = batch_file {
            let _ = std::fs::remove_file(path);
        }
        let result = output.and_then(|output| decode_batch(context, videos, &output));
        result.map_err(|error| {
            record_lookup_failure(context, &first.url, &error);
            augment_yt_dlp_error(
                &first.url,
                error,
                self.using_browser_cookies,
                self.auth_cookie_present,
                self.js_runtime_available,
            )
        })
    }
}

impl Drop for DateLookup {
    fn drop(&mut self) {
        if let Some(path) = self.cookie_file.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}
