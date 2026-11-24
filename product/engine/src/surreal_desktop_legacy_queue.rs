use std::{
    collections::{BTreeMap, HashMap},
    path::{Component, Path},
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{paths::AppPaths, surreal_trial::SurrealTrial};

const SNAPSHOT: &str = r#"
BEGIN READ ONLY;
LET $pending = SELECT type AS kind, track, status, attempt_no,
    IF track IN ['youtube_single','youtube_recurring'] { params_json } ELSE { NONE } AS params_json,
    IF track IN ['youtube_single','other_video'] { type::record('job_selected_download', vv_id).attempt_no }
        ELSE { NONE } AS selected_attempt,
    IF track = 'youtube_recurring' AND type = 'download_direct_url' AND batch_id != NONE AND batch_id != NULL
        { type::record('job', batch_id).type } ELSE { NONE } AS parent_kind,
    IF track = 'youtube_recurring' AND type = 'download_direct_url' AND batch_id != NONE AND batch_id != NULL
        { type::record('job', batch_id).status } ELSE { NONE } AS parent_status,
    IF type = 'youtube_subscription_refresh_v1'
        { type::record('meta', string::concat('youtube_refresh_v1:intent:', <string> vv_id)).value }
        ELSE { NONE } AS refresh_intent,
    IF type = 'youtube_subscription_refresh_v1'
        { type::record('meta', string::concat('youtube_refresh_v1:secret:', <string> vv_id)).id != NONE }
        ELSE { false } AS refresh_secret
FROM job WHERE status IN ['queued','running'] AND vv_sqlite_rowid != NONE;
LET $sources = SELECT <string> vv_id AS source_id, source_url, source_status, active, use_browser_cookies
FROM youtube_subscription;
RETURN { pending: $pending, sources: $sources };
COMMIT;
"#;

#[derive(Default, Serialize)]
pub struct DesktopLegacyQueueClassification {
    pub scanned: usize,
    pub groups: Vec<LegacyQueueGroup>,
}

#[derive(Default, Serialize)]
pub struct LegacyQueueGroup {
    pub track: String,
    pub job_type: String,
    pub queued: usize,
    pub imported_running: usize,
    pub selected_attempts: usize,
    pub stale_selected_grants: usize,
    pub invalid_parameters: usize,
    pub destinations: LegacyDestinations,
    pub requested_browser_session: usize,
    pub recurring_downloads: LegacyRecurringDownloads,
    pub refreshes: LegacyRefreshes,
}

#[derive(Default, Serialize)]
pub struct LegacyDestinations {
    pub default_directory: usize,
    pub host_relative: usize,
    pub worker_media_absolute: usize,
    pub external_absolute: usize,
    pub invalid_path: usize,
    pub same_attempt_receipt: usize,
    pub other_attempt_receipt: usize,
    pub invalid_receipt: usize,
    pub fallback_receipt: usize,
}

#[derive(Default, Serialize)]
pub struct LegacyRecurringDownloads {
    pub explicit_cohort_order: usize,
    pub partial_cohort_order: usize,
    pub default_cohort_order: usize,
    pub succeeded_refresh_parent: usize,
    pub unfinished_refresh_parent: usize,
    pub no_refresh_parent: usize,
}

#[derive(Default, Serialize)]
pub struct LegacyRefreshes {
    pub exact_active_source: usize,
    pub missing_or_inactive_source: usize,
    pub changed_source_url: usize,
    pub playlists: usize,
    pub other_sources: usize,
    pub subscription_browser_session: usize,
    pub manual: usize,
    pub background: usize,
    pub invalid_intent: usize,
    pub has_job_secret_marker: usize,
}

#[derive(Deserialize)]
struct QueueSnapshot {
    pending: Vec<Pending>,
    sources: Vec<RefreshSource>,
}

#[derive(Deserialize)]
struct Pending {
    track: String,
    kind: String,
    status: String,
    attempt_no: u64,
    selected_attempt: Option<u64>,
    params_json: Option<String>,
    parent_kind: Option<String>,
    parent_status: Option<String>,
    refresh_intent: Option<String>,
    refresh_secret: bool,
}

#[derive(Deserialize)]
struct RefreshSource {
    source_id: String,
    source_url: String,
    source_status: Option<String>,
    active: Value,
    use_browser_cookies: Value,
}

#[derive(Deserialize)]
struct DestinationReceipt {
    requested_dir: String,
    actual_dir: String,
    host_downloads: bool,
    fallback_reason: Option<String>,
    attempt_no: u64,
}

impl SurrealTrial {
    pub fn desktop_classify_legacy_queue(
        &self,
        paths: &AppPaths,
    ) -> Result<DesktopLegacyQueueClassification, String> {
        let mut rows = self.query_with_response_limit(SNAPSHOT, json!({}), 128 * 1024 * 1024)?;
        let raw = rows.iter_mut().find(|row| row.get("pending").is_some())
            .ok_or("Missing copied queue classification snapshot")?.take();
        let snapshot = serde_json::from_value(raw).map_err(|_| "Invalid copied queue classification snapshot")?;
        classify(snapshot, &paths.base_dir.join("worker_media"))
    }
}

fn classify(snapshot: QueueSnapshot, worker_media: &Path) -> Result<DesktopLegacyQueueClassification, String> {
    let sources: HashMap<_, _> = snapshot.sources.into_iter().map(|source| (source.source_id.clone(), source)).collect();
    let scanned = snapshot.pending.len();
    let mut groups: BTreeMap<_, LegacyQueueGroup> = BTreeMap::new();
    for job in snapshot.pending {
        let group = groups.entry((job.track.clone(), job.kind.clone())).or_insert_with(|| LegacyQueueGroup {
            track: job.track.clone(), job_type: job.kind.clone(), ..Default::default()
        });
        match job.status.as_str() {
            "queued" => group.queued += 1,
            "running" => group.imported_running += 1,
            _ => return Err("Unexpected status in the copied pending queue".into()),
        }
        if let Some(selected) = job.selected_attempt {
            if selected == job.attempt_no { group.selected_attempts += 1; }
            else { group.stale_selected_grants += 1; }
        }
        if !matches!(job.track.as_str(), "youtube_single" | "youtube_recurring") {
            continue;
        }
        let Some(params) = job.params_json.as_deref().and_then(|raw| serde_json::from_str::<Value>(raw).ok())
            .filter(Value::is_object)
        else {
            group.invalid_parameters += 1;
            continue;
        };
        classify_destination(&mut group.destinations, &params, job.attempt_no, worker_media);
        if enabled(&params["use_browser_cookies"]) || nonempty(&params["browser_cookie_source"]) {
            group.requested_browser_session += 1;
        }
        if job.track == "youtube_recurring" && job.kind == "download_direct_url" {
            let recurring = &mut group.recurring_downloads;
            match (params["subscription_batch_created_at_ms"].as_i64(), params["subscription_order"].as_u64()) {
                (Some(_), Some(_)) => recurring.explicit_cohort_order += 1,
                (None, None) if params["subscription_batch_created_at_ms"].is_null() && params["subscription_order"].is_null() => {
                    recurring.default_cohort_order += 1;
                }
                _ => recurring.partial_cohort_order += 1,
            }
            match (job.parent_kind.as_deref(), job.parent_status.as_deref()) {
                (Some("youtube_subscription_refresh_v1"), Some("succeeded")) => recurring.succeeded_refresh_parent += 1,
                (Some("youtube_subscription_refresh_v1"), _) => recurring.unfinished_refresh_parent += 1,
                _ => recurring.no_refresh_parent += 1,
            }
        }
        if job.kind == "youtube_subscription_refresh_v1" {
            classify_refresh(&mut group.refreshes, &job, &params, &sources);
        }
    }
    Ok(DesktopLegacyQueueClassification { scanned, groups: groups.into_values().collect() })
}

fn enabled(value: &Value) -> bool {
    value == true || value.as_i64() == Some(1)
}

fn nonempty(value: &Value) -> bool {
    value.as_str().is_some_and(|value| !value.trim().is_empty())
}

fn classify_destination(report: &mut LegacyDestinations, params: &Value, attempt: u64, worker_media: &Path) {
    let output = &params["output_dir"];
    let subdir = &params["output_subdir"];
    if output.is_null() {
        match subdir.as_str().map(str::trim) {
            None if !subdir.is_null() => report.invalid_path += 1,
            None | Some("") => report.default_directory += 1,
            Some(relative) if !relative.contains('\0')
                && Path::new(relative).components().all(|part| matches!(part, Component::Normal(_))) => {
                report.host_relative += 1;
            }
            Some(_) => report.invalid_path += 1,
        }
    } else if let Some(output) = output.as_str().map(str::trim).filter(|output| !output.is_empty() && !output.contains('\0')) {
        let path = Path::new(output);
        if path.components().any(|part| matches!(part, Component::ParentDir)) {
            report.invalid_path += 1;
        } else if path.is_absolute() {
            if under_worker_media(path, worker_media) { report.worker_media_absolute += 1; }
            else { report.external_absolute += 1; }
        } else if path.has_root() || path.components().any(|part| matches!(part, Component::Prefix(_))) {
            report.invalid_path += 1;
        } else {
            report.host_relative += 1;
        }
    } else {
        report.invalid_path += 1;
    }
    if !params["destination_resolution"].is_null() {
        match serde_json::from_value::<DestinationReceipt>(params["destination_resolution"].clone()) {
            Ok(receipt) if !receipt.requested_dir.trim().is_empty() && !receipt.actual_dir.trim().is_empty() => {
                if receipt.attempt_no == attempt { report.same_attempt_receipt += 1; }
                else { report.other_attempt_receipt += 1; }
                if receipt.host_downloads && receipt.fallback_reason.is_some() { report.fallback_receipt += 1; }
            }
            _ => report.invalid_receipt += 1,
        }
    }
}

fn under_worker_media(path: &Path, worker_media: &Path) -> bool {
    #[cfg(windows)]
    {
        fn normalize(path: &Path) -> String {
            let text = path.to_string_lossy();
            text.strip_prefix(r"\\?\").unwrap_or(&text).to_ascii_lowercase()
        }
        Path::new(&normalize(path)).starts_with(Path::new(&normalize(worker_media)))
    }
    #[cfg(not(windows))]
    path.starts_with(worker_media)
}

fn classify_refresh(
    report: &mut LegacyRefreshes,
    job: &Pending,
    params: &Value,
    sources: &HashMap<String, RefreshSource>,
) {
    if let Some(source) = params["subscription_id"].as_str().and_then(|id| sources.get(id))
        .filter(|source| enabled(&source.active) && source.source_status.as_deref() != Some("deleted"))
    {
        if params["source_page_url"].as_str() == Some(source.source_url.as_str()) {
            report.exact_active_source += 1;
        } else {
            report.changed_source_url += 1;
        }
        let url = source.source_url.to_ascii_lowercase();
        if url.contains("/playlist") || url.contains("list=") { report.playlists += 1; }
        else { report.other_sources += 1; }
        if enabled(&source.use_browser_cookies) { report.subscription_browser_session += 1; }
    } else {
        report.missing_or_inactive_source += 1;
    }
    match job.refresh_intent.as_deref().map(serde_json::from_str::<Value>).transpose() {
        Ok(Some(intent)) if intent["manual"] == true => report.manual += 1,
        Ok(Some(intent)) if intent["manual"] == false => report.background += 1,
        Ok(None) => report.background += 1,
        _ => report.invalid_intent += 1,
    }
    if job.refresh_secret { report.has_job_secret_marker += 1; }
}
