use super::*;

#[path = "playlist_metadata.rs"]
mod metadata;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeldIndexItem {
    pub media_id: String,
    pub url: String,
    pub title: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscriptionIndexReceipt {
    pub job_id: String,
    pub subscription_id: String,
    pub source_title: Option<String>,
    pub attempt_no: i64,
    pub started_at_ms: Option<i64>,
    pub phase: String,
    pub source_complete: bool,
    pub ordering_complete: bool,
    pub partial_reason: Option<String>,
    pub requested_limit: Option<usize>,
    pub effective_limit: Option<usize>,
    pub canary_only: bool,
    pub followup_job_id: Option<String>,
    pub discovered: usize,
    pub eligible: usize,
    pub resolved_dates: usize,
    pub queued: usize,
    pub held: usize,
    pub held_items: Vec<HeldIndexItem>,
    pub last_error: Option<String>,
    pub updated_at_ms: i64,
}

pub fn latest_subscription_index_status(
    paths: &AppPaths,
    subscription_id: &str,
) -> Result<Option<SubscriptionIndexReceipt>> {
    let job_id = {
        let conn = db::open_readonly(paths)?;
        conn.query_row("SELECT id FROM job WHERE type IN ('youtube_subscription_refresh_v1','instagram_subscription_refresh_v1','tiktok_subscription_refresh_v1') AND CASE WHEN json_valid(params_json) THEN json_extract(params_json,'$.subscription_id') END=?1 ORDER BY created_at_ms DESC,id DESC LIMIT 1",[subscription_id],|row|row.get::<_,String>(0)).optional()?
    };
    job_id
        .map(|id| subscription_index_status(paths, &id))
        .transpose()
        .map(Option::flatten)
}

pub fn subscription_index_status(
    paths: &AppPaths,
    job_id: &str,
) -> Result<Option<SubscriptionIndexReceipt>> {
    if job_id.is_empty()
        || !job_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(EngineError::InstallFailed(
            "invalid subscription index job ID".into(),
        ));
    }
    let path = paths
        .job_artifacts_dir(job_id)
        .join("subscription_index.json");
    match std::fs::read(path) {
        Ok(bytes) => {
            let receipt: SubscriptionIndexReceipt = serde_json::from_slice(&bytes)?;
            let conn = db::open_readonly(paths)?;
            let actual: Option<(i64, Option<i64>)> = conn.query_row(
                "SELECT attempt_no,started_at_ms FROM job WHERE id=?1 AND type IN ('youtube_subscription_refresh_v1','instagram_subscription_refresh_v1','tiktok_subscription_refresh_v1')",
                [job_id], |row| Ok((row.get(0)?, row.get(1)?))).optional()?;
            Ok((actual == Some((receipt.attempt_no, receipt.started_at_ms))
                && receipt.job_id == job_id)
                .then_some(receipt))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

impl SubscriptionIndexReceipt {
    pub(super) fn begin(
        paths: &AppPaths,
        job_id: &str,
        subscription_id: &str,
        requested_limit: Option<usize>,
        canary_only: bool,
    ) -> Result<Self> {
        let (attempt_no, started_at_ms) =
            super::subscription_publication::begin_index(paths, job_id)?;
        let mut receipt = Self {
            job_id: job_id.into(),
            subscription_id: subscription_id.into(),
            source_title: None,
            attempt_no,
            started_at_ms,
            phase: "indexing".into(),
            source_complete: false,
            ordering_complete: false,
            partial_reason: if canary_only {
                Some(
                    "Safety probe only; full source indexing is still required before downloads"
                        .into(),
                )
            } else {
                requested_limit.map(|_| "Caller-limited index; full source indexing is still required before downloads".into())
            },
            requested_limit,
            effective_limit: effective_limit(requested_limit, canary_only),
            canary_only,
            followup_job_id: None,
            discovered: 0,
            eligible: 0,
            resolved_dates: 0,
            queued: 0,
            held: 0,
            held_items: Vec::new(),
            last_error: None,
            updated_at_ms: now_ms(),
        };
        let key = index_key(paths, job_id);
        let mut counters = INDEX_COUNTS
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if counters.len() >= 256 {
            counters.clear();
        }
        counters.insert(key, (0, Instant::now() - Duration::from_secs(1)));
        drop(counters);
        receipt.publish(
            paths,
            "indexing",
            if canary_only || requested_limit.is_some() {
                "Indexing a partial source sample; downloads require a full source index"
            } else {
                "Indexing the complete source before any downloads start"
            },
        )?;
        Ok(receipt)
    }

    pub(super) fn publish(&mut self, paths: &AppPaths, phase: &str, message: &str) -> Result<()> {
        self.phase = phase.to_string();
        self.held = self.held_items.len();
        self.updated_at_ms = now_ms();
        let folder = paths.job_artifacts_dir(&self.job_id);
        std::fs::create_dir_all(&folder)?;
        persistence::atomic_write_bytes(
            &folder.join("subscription_index.json"),
            &serde_json::to_vec(self)?,
        )?;
        crate::job_activity::observe(paths, &self.job_id, phase, message, None, None);
        Ok(())
    }

    pub(super) fn fail(&mut self, paths: &AppPaths, error: &EngineError) {
        self.last_error = Some(redact_auth_credential_locators(&error.to_string()));
        let phase = if matches!(error, EngineError::JobInterruptedByShutdown)
            || is_canceled(paths, &self.job_id).unwrap_or(false)
        {
            "canceled"
        } else {
            "failed"
        };
        let _ = self.publish(
            paths,
            phase,
            "Indexing did not finish; see the source error before retrying",
        );
    }
}

static INDEX_COUNTS: OnceLock<Mutex<HashMap<String, (usize, Instant)>>> = OnceLock::new();
fn index_key(paths: &AppPaths, id: &str) -> String {
    format!("{}:{id}", paths.job_logs_dir().display())
}

pub(super) fn observe_index_line(paths: &AppPaths, id: &str, line: &[u8]) {
    let Some(counters) = INDEX_COUNTS.get() else {
        return;
    };
    let Some(phase) = crate::job_activity::get(paths, id)
        .map(|row| row.phase)
        .filter(|phase| matches!(phase.as_str(), "indexing" | "resolving_dates"))
    else {
        return;
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(line) else {
        return;
    };
    if value
        .get("id")
        .and_then(serde_json::Value::as_str)
        .is_none()
    {
        return;
    }
    let mut counters = counters.lock().unwrap_or_else(|error| error.into_inner());
    let Some((count, last_update)) = counters.get_mut(&index_key(paths, id)) else {
        return;
    };
    *count += 1;
    if last_update.elapsed() >= Duration::from_millis(250) {
        crate::job_activity::observe(
            paths,
            id,
            &phase,
            &if phase == "indexing" {
                format!("Indexing: {count} videos found; still scanning the source")
            } else {
                format!("Metadata received for {count} videos; resolving publication dates")
            },
            None,
            value.get("title").and_then(serde_json::Value::as_str),
        );
        *last_update = Instant::now();
    }
}

pub(super) fn effective_limit(requested: Option<usize>, canary: bool) -> Option<usize> {
    if canary {
        Some(1)
    } else {
        requested.map(|limit| limit.max(1))
    }
}

pub(crate) fn flat_metadata_args(url: &str, limit: Option<usize>) -> Vec<String> {
    let mut args = [
        "--socket-timeout",
        "30",
        "--encoding",
        "utf-8",
        "--flat-playlist",
        "--no-lazy-playlist",
        "--skip-download",
        "--ignore-errors",
        "--no-warnings",
        "--print-json",
    ]
    .map(str::to_string)
    .to_vec();
    if let Some(limit) = limit {
        args.extend(["--playlist-end".into(), limit.max(1).to_string()]);
    }
    args.push(url.into());
    args
}

pub(super) fn observed_source_title(url: &str, stdout: &[u8]) -> Option<String> {
    let channel = is_youtube_flat_metadata_url(url)
        && !Url::parse(url).ok().is_some_and(|url| {
            url.path().contains("/playlist") || url.query_pairs().any(|(key, _)| key == "list")
        });
    stdout
        .split(|byte| *byte == b'\n')
        .filter_map(|line| serde_json::from_slice::<serde_json::Value>(line).ok())
        .find_map(|value| {
            json_raw_non_empty(&value, "playlist_title").or_else(|| {
                if channel {
                    json_raw_non_empty(&value, "channel")
                        .or_else(|| json_raw_non_empty(&value, "uploader"))
                } else {
                    None
                }
            })
        })
}

pub(super) fn unreadable_index_entries(stdout: &[u8]) -> usize {
    stdout
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.iter().all(u8::is_ascii_whitespace))
        .filter(
            |line| match serde_json::from_slice::<serde_json::Value>(line) {
                Ok(value) => {
                    json_non_empty(&value, "id").is_none()
                        || json_non_empty(&value, "webpage_url")
                            .or_else(|| json_non_empty(&value, "original_url"))
                            .or_else(|| {
                                json_non_empty(&value, "url").filter(|url| {
                                    url.starts_with("http://") || url.starts_with("https://")
                                })
                            })
                            .is_none()
                }
                Err(_) => true,
            },
        )
        .count()
}

pub(super) fn source_coverage_error(stderr: &[u8]) -> Result<Option<String>> {
    let stderr = String::from_utf8_lossy(stderr);
    let mut unavailable = Vec::new();
    for error in stderr
        .lines()
        .filter(|line| line.trim_start().starts_with("ERROR:"))
    {
        let id = error
            .split_once("[youtube] ")
            .and_then(|(_, tail)| tail.split_once(':'))
            .map(|(id, _)| id);
        let attributed = id.is_some_and(|id| {
            id.len() == 11
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        });
        if !attributed || !metadata_is_unavailable(error) {
            return Err(EngineError::InstallFailed(format!(
                "source indexing failed: {error}"
            )));
        }
        unavailable.push(redact_auth_credential_locators(error));
    }
    Ok((!unavailable.is_empty()).then(|| unavailable.join("\n")))
}

pub(super) fn check_source_index_output(stdout: &[u8], stderr: &[u8]) -> Result<Option<String>> {
    let coverage = source_coverage_error(stderr)?;
    let unreadable = unreadable_index_entries(stdout);
    if unreadable > 0 {
        return Err(EngineError::InstallFailed(format!("source indexing returned {unreadable} malformed structured metadata entries; full indexing is still required")));
    }
    Ok(coverage)
}

#[derive(Clone, Debug)]
struct IndexedVideo {
    source: library::CanonicalMediaSource,
    url: String,
    title: Option<String>,
    published_at_ms: Option<i64>,
}

#[derive(Clone, Debug)]
struct DatedVideo {
    video: IndexedVideo,
    published_at_ms: i64,
}

enum DateResolution {
    Known(i64),
    Held(String),
}

pub(super) struct IndexContext<'a> {
    pub paths: &'a AppPaths,
    pub job_id: &'a str,
    pub sub: &'a subscriptions::YoutubeSubscriptionRow,
    pub params: &'a YoutubeSubscriptionRefreshV1Params,
    pub auth_cookie: Option<&'a str>,
    pub auth_key: Option<&'a str>,
    pub use_browser_cookies: bool,
    pub browser_source: Option<&'a str>,
    pub output_dir: &'a Path,
    pub archived: &'a HashSet<String>,
    pub sleep_requests_secs: u32,
}

pub(super) struct IndexOutcome {
    pub upstream: i64,
    pub new_found: i64,
    pub queued: i64,
    pub complete: bool,
    pub canary_followup: bool,
}

/// What the SurrealDB refresh reports to its `subscription_index.json` receipt while it resolves
/// publication dates (the SQLite `resolving_dates` and `ready` receipt phases).
pub(crate) enum TrialIndexProgress {
    ResolvingDates { discovered: usize, source_title: Option<String>, eligible: usize },
    Ready { resolved_dates: usize, held_items: Vec<HeldIndexItem> },
}

pub(super) fn resolve_trial_youtube_dates(
    paths: &AppPaths,
    store: &crate::surreal_trial::SurrealTrial,
    entries: Vec<FlatPlaylistItem>,
    cookie_file: Option<&Path>,
    sleep_requests_secs: u32,
    canceled: &dyn Fn() -> bool,
    source_title: Option<String>,
    progress: &dyn Fn(TrialIndexProgress),
) -> Result<Vec<(String, Option<String>, Option<i64>)>> {
    let discovered = entries.len();
    let mut seen = HashSet::new();
    let mut videos = Vec::new();
    for item in entries {
        let source = library::canonical_media_source(&item.source_url)
            .filter(|source| source.service == "youtube" && item.media_id.as_deref() == Some(source.media_id.as_str()))
            .ok_or_else(|| EngineError::InstallFailed("YouTube source index returned an invalid video identity".into()))?;
        if seen.insert(source.media_id.clone()) {
            videos.push(IndexedVideo {
                url: source.canonical_url.clone(),
                title: item.title,
                source,
                published_at_ms: None,
            });
        }
    }
    progress(TrialIndexProgress::ResolvingDates { discovered, source_title, eligible: videos.len() });
    let dates = metadata::resolve_trial(paths, store, &videos, cookie_file, sleep_requests_secs, canceled)?;
    let mut resolved_dates = 0;
    let mut held_items = Vec::new();
    for video in &videos {
        let reason = match dates.get(&video.source.media_id) {
            Some(DateResolution::Known(date)) if *date > 0 => {
                resolved_dates += 1;
                continue;
            }
            Some(DateResolution::Held(reason)) => reason.clone(),
            Some(DateResolution::Known(_)) => "Publication timestamp is unavailable; held for a future metadata check".into(),
            None => "No exact metadata response was returned; held for a future metadata check".into(),
        };
        held_items.push(HeldIndexItem {
            media_id: video.source.media_id.clone(), url: video.url.clone(), title: video.title.clone(), reason,
        });
    }
    progress(TrialIndexProgress::Ready { resolved_dates, held_items });
    Ok(videos.into_iter().map(|video| {
        let date = match dates.get(&video.source.media_id) {
            Some(DateResolution::Known(date)) => Some(*date),
            _ => None,
        };
        (video.url, video.title, date)
    }).collect())
}

fn check_current(paths: &AppPaths, job_id: &str) -> Result<()> {
    if job_runner_shutdown_requested() {
        return Err(EngineError::JobInterruptedByShutdown);
    }
    if is_canceled(paths, job_id)? {
        return Err(yt_dlp_cancellation_error(false));
    }
    Ok(())
}

fn cached_publication_dates(
    paths: &AppPaths,
    videos: &[IndexedVideo],
) -> Result<HashMap<String, i64>> {
    let mut dates = HashMap::new();
    for chunk in videos.chunks(300) {
        let ids = chunk
            .iter()
            .map(|video| video.source.media_id.as_str())
            .collect::<Vec<_>>();
        let ids_json = serde_json::to_string(&ids)?;
        let conn = db::open_readonly(paths)?;
        let mut statement = conn.prepare("SELECT media_id,published_at_ms FROM media_provider_metadata \
            WHERE service='youtube' AND media_id IN (SELECT value FROM json_each(?1)) \
            AND source_operation IN ('single_download','subscription_date_resolution') AND published_at_ms>0")?;
        for row in statement.query_map([&ids_json], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })? {
            let (id, date) = row?;
            dates.insert(id, date);
        }
        drop(statement);
        // Flat enumeration can replace the current operation label while retaining a prior
        // exact timestamp. Recover its accepted typed observation instead of trusting an
        // approximate flat timestamp or forcing an unnecessary player request.
        let mut observations = conn.prepare(
            "SELECT media_id,json_extract(payload_json,'$.published_at_ms') \
            FROM media_provider_metadata_observation WHERE service='youtube' \
            AND media_id IN (SELECT value FROM json_each(?1)) AND accepted=1 \
            AND source_operation IN ('single_download','subscription_date_resolution') \
            AND json_valid(payload_json) AND json_extract(payload_json,'$.published_at_ms')>0 \
            ORDER BY media_id,observed_at_ms DESC,observation_id DESC",
        )?;
        for row in observations.query_map([&ids_json], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })? {
            let (id, date) = row?;
            dates.entry(id).or_insert(date);
        }
    }
    Ok(dates)
}

fn record_discoveries(context: &IndexContext<'_>, videos: &[IndexedVideo]) -> Result<()> {
    for chunk in videos.chunks(16) {
        check_current(context.paths, context.job_id)?;
        let mut conn = db::write_context(context.paths)?;
        let tx = conn.transaction()?;
        for video in chunk {
            library::record_provider_subscription_discovery_conn(
                &tx,
                &video.source,
                &video.url,
                &context.sub.id,
                &context.sub.source_url,
                &context.sub.title,
                video.title.as_deref(),
                video.published_at_ms,
            )?;
        }
        tx.commit()?;
    }
    Ok(())
}

fn resolve_dates(
    videos: Vec<IndexedVideo>,
    mut resolve: impl FnMut(&IndexedVideo) -> Result<DateResolution>,
    mut progress: impl FnMut(usize, &[HeldIndexItem]) -> Result<()>,
) -> Result<(Vec<DatedVideo>, Vec<HeldIndexItem>)> {
    let mut dated = Vec::new();
    let mut held = Vec::new();
    for video in videos {
        match video
            .published_at_ms
            .map(DateResolution::Known)
            .map(Ok)
            .unwrap_or_else(|| resolve(&video))?
        {
            DateResolution::Known(date) => dated.push(DatedVideo {
                video,
                published_at_ms: date,
            }),
            DateResolution::Held(reason) => held.push(HeldIndexItem {
                media_id: video.source.media_id,
                url: video.url,
                title: video.title,
                reason,
            }),
        }
        progress(dated.len(), &held)?;
    }
    dated.sort_by(|left, right| {
        right
            .published_at_ms
            .cmp(&left.published_at_ms)
            .then_with(|| left.video.source.media_id.cmp(&right.video.source.media_id))
    });
    Ok((dated, held))
}

fn metadata_is_unavailable(error: &str) -> bool {
    match youtube_protection::classify_youtube_outcome(Some(error)) {
        youtube_protection::DownloaderOutcomeClass::ContentUnavailableOrPrivate => return true,
        youtube_protection::DownloaderOutcomeClass::Unknown => {}
        _ => return false,
    }
    let error = error.to_lowercase();
    [
        "video has been removed",
        "this video is not available",
        "not available in your country",
        "join this channel",
    ]
    .iter()
    .any(|needle| error.contains(needle))
}

fn record_lookup_failure(context: &IndexContext<'_>, url: &str, error: &EngineError) {
    if matches!(error, EngineError::JobInterruptedByShutdown) {
        return;
    }
    let policy = youtube_launch_policy_contexts()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(context.job_id)
        .cloned();
    if let Some(policy) = policy {
        let incident = job_incident_id(context.job_id);
        let text = error.to_string();
        let observation = youtube_protection::RecordDownloaderOutcome {
            provider: youtube_protection::PROVIDER_YOUTUBE,
            operation: youtube_protection::POLICY_STATE_OPERATION,
            canonical_target: url,
            auth_fingerprint: &policy.auth_fingerprint,
            runtime_epoch: &policy.runtime_epoch,
            baseline: &policy.baseline,
            effective: &policy.effective,
            outcome: youtube_protection::classify_youtube_outcome(Some(&text)),
            error_text: Some(&text),
            incident_id: incident.as_deref(),
            lease_owner_job_id: Some(context.job_id),
            duration_ms: None,
            occurred_at_ms: now_ms(),
        };
        let _ = youtube_protection::record_outcome(context.paths, observation);
    }
    if let Some(auth_key) = context.auth_key {
        if is_youtube_saved_cookie_rejection(url, &error.to_string())
            && register_youtube_auth_suspicion(context.paths, auth_key, &context.sub.id)
        {
            let _ = record_youtube_auth_block(
                context.paths,
                auth_key.to_string(),
                "saved YouTube cookies were rejected during publication-date resolution".into(),
                Some(url.into()),
                Some(context.job_id.into()),
            );
        }
    }
}

pub(super) fn prepare_and_enqueue(
    context: IndexContext<'_>,
    expansion: FlatPlaylistExpansion,
    receipt: &mut SubscriptionIndexReceipt,
) -> Result<IndexOutcome> {
    check_current(context.paths, context.job_id)?;
    receipt.discovered = expansion.entries.len();
    receipt.source_title = expansion.source_title;
    receipt.source_complete = expansion.source_complete;
    let coverage_error = expansion.coverage_error;
    if let Some(error) = coverage_error.as_ref() {
        receipt.partial_reason = Some(format!("Source index is incomplete: {error}"));
    }
    if !receipt.source_complete && receipt.partial_reason.is_none() {
        receipt.partial_reason=Some(format!("Source enumeration was incomplete ({} unreadable entries); full indexing is required before downloads", expansion.unreadable_entries));
    }
    let mut seen = HashSet::new();
    let mut videos = expansion
        .entries
        .into_iter()
        .filter_map(|(url, title)| {
            let source = library::canonical_media_source(&url)?;
            (source.service == "youtube" && seen.insert(source.media_id.clone())).then_some(
                IndexedVideo {
                    source,
                    url,
                    title,
                    published_at_ms: None,
                },
            )
        })
        .collect::<Vec<_>>();
    let dates = cached_publication_dates(context.paths, &videos)?;
    for video in &mut videos {
        video.published_at_ms = dates.get(&video.source.media_id).copied();
    }
    record_discoveries(&context, &videos)?;
    if !receipt.source_complete {
        receipt.publish(
            context.paths,
            "complete",
            "Partial index saved; no downloads started. A full source index is still required",
        )?;
        return Ok(IndexOutcome {
            upstream: receipt.discovered as i64,
            new_found: 0,
            queued: 0,
            complete: false,
            canary_followup: receipt.canary_only
                && receipt.requested_limit.is_none()
                && coverage_error.is_none(),
        });
    }
    let mut eligible = Vec::new();
    let mut present = HashSet::new();
    for chunk in videos.chunks(1500) {
        check_current(context.paths, context.job_id)?;
        let urls = chunk
            .iter()
            .map(|video| video.url.clone())
            .collect::<Vec<_>>();
        let rows = library::preflight_download_urls_cancellable(
            context.paths,
            &urls,
            None,
            job_runner_shutdown_requested,
        )?;
        for (video, row) in chunk.iter().zip(rows) {
            match row.status.as_str() {
                "present" => {
                    if !context.archived.contains(&video.source.media_id) {
                        present.insert(video.source.media_id.clone());
                    }
                }
                "ready" | "missing" => eligible.push(video.clone()),
                "storage_unreachable" | "storage_slow" => receipt.held_items.push(HeldIndexItem {
                    media_id: video.source.media_id.clone(),
                    url: video.url.clone(),
                    title: video.title.clone(),
                    reason:
                        "Existing media storage cannot be verified; no duplicate transfer started"
                            .into(),
                }),
                _ => {}
            }
        }
    }
    if !present.is_empty() {
        subscriptions::merge_youtube_archive_members(context.paths, &context.sub.id, &present)?;
    }
    receipt.eligible = eligible.len();
    receipt.resolved_dates = eligible
        .iter()
        .filter(|video| video.published_at_ms.is_some())
        .count();
    receipt.publish(
        context.paths,
        "resolving_dates",
        &format!(
            "Resolving publication dates for {} new videos before downloads start",
            receipt.eligible
        ),
    )?;
    let initial_held = receipt.held_items.clone();
    let unknown = eligible
        .iter()
        .filter(|video| video.published_at_ms.is_none())
        .cloned()
        .collect::<Vec<_>>();
    let mut resolutions = HashMap::new();
    if let Some(first) = unknown.first() {
        let mut lookup = metadata::DateLookup::new(&context, &first.url)?;
        if let Some(counters) = INDEX_COUNTS.get() {
            counters
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(
                    index_key(context.paths, context.job_id),
                    (0, Instant::now() - Duration::from_secs(1)),
                );
        }
        for chunk in unknown.chunks(metadata::METADATA_BATCH_SIZE) {
            let batch = lookup.resolve_batch(&context, chunk)?;
            receipt.resolved_dates += batch
                .values()
                .filter(|value| matches!(value, DateResolution::Known(_)))
                .count();
            for video in chunk {
                if let Some(DateResolution::Held(reason)) = batch.get(&video.source.media_id) {
                    receipt.held_items.push(HeldIndexItem {
                        media_id: video.source.media_id.clone(),
                        url: video.url.clone(),
                        title: video.title.clone(),
                        reason: reason.clone(),
                    });
                }
            }
            resolutions.extend(batch);
            receipt.publish(
                context.paths,
                "resolving_dates",
                &format!(
                    "Publication dates: {}/{} known; {} held",
                    receipt.resolved_dates,
                    receipt.eligible,
                    receipt.held_items.len()
                ),
            )?;
        }
    }
    let (dated, date_held) = resolve_dates(
        eligible,
        |video| {
            check_current(context.paths, context.job_id)?;
            resolutions.remove(&video.source.media_id).ok_or_else(|| {
                EngineError::InstallFailed(
                    "publication-date batch omitted an expected identity".into(),
                )
            })
        },
        |resolved, held| {
            receipt.resolved_dates = resolved;
            let processed = resolved + held.len();
            if processed % 16 != 0 && processed != receipt.eligible {
                return Ok(());
            }
            receipt.held_items = initial_held
                .iter()
                .cloned()
                .chain(held.iter().cloned())
                .collect();
            receipt.publish(
                context.paths,
                "resolving_dates",
                &format!(
                    "Publication dates: {resolved}/{} known; {} held",
                    receipt.eligible,
                    receipt.held_items.len()
                ),
            )
        },
    )?;
    receipt.held_items = initial_held.into_iter().chain(date_held).collect();
    receipt.ordering_complete = receipt.held_items.is_empty();
    if !receipt.ordering_complete {
        receipt.partial_reason = Some(format!(
            "{} videos remain held for metadata or storage verification",
            receipt.held_items.len()
        ));
    }
    for chunk in dated.chunks(16) {
        let mut conn = db::write_context(context.paths)?;
        let tx = conn.transaction()?;
        for dated in chunk {
            tx.execute("UPDATE provider_subscription_item SET published_at_ms=?1,updated_at_ms=?2 WHERE service='youtube' AND subscription_id=?3 AND media_id=?4",
            params![dated.published_at_ms,now_ms(),context.sub.id,dated.video.source.media_id])?;
        }
        tx.commit()?;
    }
    for chunk in receipt.held_items.chunks(16) {
        let mut conn = db::write_context(context.paths)?;
        let tx = conn.transaction()?;
        for held in chunk {
            tx.execute("UPDATE provider_subscription_item SET state=CASE WHEN state IN ('queued','materialized') THEN state ELSE 'held' END,updated_at_ms=?1 WHERE service='youtube' AND subscription_id=?2 AND media_id=?3",
            params![now_ms(),context.sub.id,held.media_id])?;
        }
        tx.commit()?;
    }
    receipt.publish(
        context.paths,
        "ready",
        &format!(
            "Source indexed; {} videos ordered newest first; {} held",
            dated.len(),
            receipt.held_items.len()
        ),
    )?;
    let batch_created_at_ms = now_ms();
    for (chunk_index, chunk) in dated.chunks(MAX_DOWNLOAD_BATCH_URLS).enumerate() {
        check_current(context.paths, context.job_id)?;
        let urls = chunk
            .iter()
            .map(|dated| dated.video.url.clone())
            .collect::<Vec<_>>();
        let titles = chunk
            .iter()
            .filter_map(|dated| {
                dated
                    .video
                    .title
                    .as_ref()
                    .map(|title| (dated.video.url.clone(), title.clone()))
            })
            .collect::<HashMap<_, _>>();
        let queued = enqueue_download_direct_url_batch_ordered_with_subscription(
            context.paths,
            urls,
            Some(DOWNLOAD_PROVIDER_YOUTUBE_YT_DLP.into()),
            context.auth_cookie.map(str::to_string),
            Some(context.output_dir.to_string_lossy().into_owned()),
            Some(context.use_browser_cookies),
            context.browser_source.map(str::to_string),
            context
                .params
                .preset_id
                .clone()
                .or_else(|| context.sub.preset_id.clone()),
            Some(context.job_id.into()),
            Some(context.sub.id.clone()),
            Vec::new(),
            Vec::new(),
            Some(SubscriptionOrder {
                first_ordinal: (chunk_index * MAX_DOWNLOAD_BATCH_URLS + 1) as u64,
                batch_created_at_ms,
            }),
        )?;
        stamp_job_target_titles_by_url(context.paths, &queued, &titles);
        for jobs in queued.chunks(16) {
            let mut conn = db::write_context(context.paths)?;
            let tx = conn.transaction()?;
            for job in jobs {
                let params: DownloadDirectUrlParams = serde_json::from_str(&job.params_json)?;
                if let Some(source) = library::canonical_media_source(&params.url) {
                    tx.execute("UPDATE provider_subscription_item SET state='queued',job_id=?1,queued_at_ms=?2,updated_at_ms=?2 WHERE service='youtube' AND subscription_id=?3 AND media_id=?4 AND state<>'materialized'",params![job.id,now_ms(),context.sub.id,source.media_id])?;
                }
            }
            tx.commit()?;
        }
        receipt.queued += queued.len();
        receipt.publish(
            context.paths,
            "queueing",
            &format!(
                "Queued {} newest-first downloads; publication waits for indexing to finish",
                receipt.queued
            ),
        )?;
    }
    receipt.publish(
        context.paths,
        "complete",
        &format!(
            "Queued {} downloads; {} held. Source coverage: {}",
            receipt.queued,
            receipt.held_items.len(),
            if receipt.source_complete {
                "complete"
            } else {
                "partial"
            }
        ),
    )?;
    Ok(IndexOutcome {
        upstream: receipt.discovered as i64,
        new_found: receipt.eligible as i64,
        queued: receipt.queued as i64,
        complete: receipt.source_complete && receipt.ordering_complete,
        canary_followup: false,
    })
}

#[cfg(test)]
#[path = "playlist_index_tests.rs"]
mod tests;
