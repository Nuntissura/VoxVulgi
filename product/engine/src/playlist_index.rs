use super::*;

#[path = "playlist_metadata.rs"]
mod metadata;
#[cfg(test)]
pub(crate) use metadata::date_resolution_store_scenario;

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

// WP-0354: the parts of the three non-SQLite index tests (playlist_index_tests.rs, deleted with
// the SQLite index) that cover code which still exists.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0341_subscription_flat_index_is_unlimited_without_a_limit_and_bounded_with_one() {
        let full = flat_metadata_args("https://www.youtube.com/playlist?list=fixture", None);
        assert!(!full.iter().any(|arg| arg == "--playlist-end"));
        assert!(full.iter().any(|arg| arg == "--skip-download"));
        assert!(full.iter().any(|arg| arg == "--no-lazy-playlist"));
        let partial = flat_metadata_args("https://www.youtube.com/playlist?list=fixture", Some(1800));
        let end = partial.iter().position(|arg| arg == "--playlist-end").expect("explicit limit");
        assert_eq!(partial[end + 1], "1800");
    }

    #[test]
    fn wp0341_metadata_unavailable_is_exact_and_never_a_sign_in_or_rate_limit() {
        assert!(!metadata_is_unavailable("sign in to confirm you're not a bot"));
        assert!(!metadata_is_unavailable("HTTP Error429: Too Many Requests"));
        assert!(metadata_is_unavailable("Private video"));
        assert!(!metadata_is_unavailable("Private video: sign in to confirm your account"));
    }

    #[test]
    fn wp0341_source_title_and_metadata_coverage_come_from_structured_provider_values() {
        let stdout=b"{\"id\":\"idx00000001\",\"url\":\"https://youtu.be/idx00000001\",\"playlist_title\":\"Actual playlist\",\"title\":\"Video title\"}\n";
        assert_eq!(
            observed_source_title("https://www.youtube.com/playlist?list=fixture", stdout).as_deref(),
            Some("Actual playlist")
        );
        assert_eq!(unreadable_index_entries(stdout), 0);
        assert_eq!(unreadable_index_entries(b"not-json\n"), 1);
        assert_eq!(unreadable_index_entries(b"{\"id\":\"missing-url\"}\n"), 1);
    }

    #[test]
    fn wp0341_source_index_errors_retain_classification_and_only_exact_unavailable_can_be_partial() {
        assert!(check_source_index_output(b"malformed-json", b"")
            .unwrap_err()
            .to_string()
            .contains("malformed structured metadata"));
        assert!(source_coverage_error(b"WARNING: ordinary warning")
            .unwrap()
            .is_none());
        let unavailable = source_coverage_error(b"ERROR: [youtube] idx00000001: Private video")
            .unwrap()
            .unwrap();
        assert!(unavailable.contains("idx00000001: Private video"));
        for error in [
            "ERROR: [youtube] idx00000001: Private video: sign in to confirm your account",
            "ERROR: [youtube] idx00000001: HTTP Error 429: Too Many Requests",
            "ERROR: [youtube] idx00000001: connection reset",
            "ERROR: malformed extractor response",
            "ERROR: [youtube] unknown: Private video",
        ] {
            let result = source_coverage_error(error.as_bytes())
                .unwrap_err()
                .to_string();
            assert!(result.contains(error), "{result}");
        }
    }
}
