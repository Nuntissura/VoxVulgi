use super::*;

#[path = "playlist_metadata.rs"]
mod metadata;
#[cfg(not(feature = "surreal_only"))]
#[path = "playlist_index_sqlite.rs"]
mod sqlite;
#[cfg(not(feature = "surreal_only"))]
pub use sqlite::*;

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

impl SubscriptionIndexReceipt {
    #[cfg(not(feature = "surreal_only"))]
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

    #[cfg(not(feature = "surreal_only"))]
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

#[cfg(all(test, not(feature = "surreal_only")))]
#[path = "playlist_index_tests.rs"]
mod tests;
