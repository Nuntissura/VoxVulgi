//! WP-0353 command parity (runtime_settings): SurrealDB store operations for the desktop commands in
//! `product/desktop/src-tauri/src/surreal_desktop_commands_runtime_settings.rs`, and the queue
//! runtime behaviour behind the stored job settings:
//! - the daily terminal-job retention purge (SQLite `runner_loop`, WP-0320);
//! - per-track worker budgets, read live (SQLite reads them on every scheduler tick);
//! - the shared YouTube start gate (SQLite `YoutubeStartGate`);
//! - retry of a download whose library file is missing (SQLite `retry_job`, `allow_missing`);
//! - a YouTube download's own sign-in (SQLite `resolve_youtube_auth_cookie_for_job`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::jobs::{
    configured_job_track_limit, normalize_auth_cookie_inline, read_exact_saved_cookie_file,
    remove_job_cookie_secret, surreal_cookie_path_redirected, JobTrack, PurgeTerminalHistoryReceipt,
};
use crate::library::{canonical_media_source, MediaPathObservation};
use crate::paths::AppPaths;
use crate::surreal_desktop_jobs::exact_id_binding;
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_jobs::{reopen, DesktopRetry};
use crate::surreal_trial_work_store::now_ms;

/// SQLite `TERMINAL_HISTORY_RETENTION_INTERVAL_SECS`: at most one automatic purge per 24 hours.
pub const TERMINAL_HISTORY_RETENTION_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// SQLite `PRE_PURGE_BACKUP_RETENTION`: newest pre-purge backups kept after a purge.
const PRE_PURGE_EXPORT_RETENTION: usize = 3;

/// The automatic terminal-job retention purge, with the SQLite runner's timing: never at
/// startup, first run one full interval after the queue starts, then once per interval.
pub struct DesktopTerminalRetention {
    last_run: Instant,
}

impl DesktopTerminalRetention {
    pub fn starting_at(started: Instant) -> Self {
        Self { last_run: started }
    }

    pub fn due(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last_run) >= TERMINAL_HISTORY_RETENTION_INTERVAL
    }

    /// One scheduler tick. `None` when the purge is not due or retention is off (0 days).
    /// A due tick restarts the interval before it runs, as SQLite does, so a failed or
    /// interrupted run is retried one interval later. `stop` is checked between deletions.
    pub fn tick(
        &mut self,
        store: &SurrealTrial,
        paths: &AppPaths,
        now: Instant,
        stop: &dyn Fn() -> bool,
    ) -> Option<Result<PurgeTerminalHistoryReceipt, String>> {
        if !self.due(now) {
            return None;
        }
        self.last_run = now;
        // SQLite: `get_terminal_job_retention_days(&paths).unwrap_or(0)`.
        let retention_days = store.desktop_terminal_job_retention_days().unwrap_or(0);
        if retention_days == 0 {
            return None;
        }
        let result =
            store.desktop_purge_terminal_job_history_until(paths, retention_days, true, false, stop);
        match &result {
            Ok(receipt) => crate::diagnostics::emit_trace_event(
                paths,
                "terminal_history_retention_applied",
                "info",
                json!({"retention_days": retention_days, "receipt": receipt}),
            ),
            Err(error) => crate::diagnostics::emit_trace_event(
                paths,
                "terminal_history_retention_failed",
                "warn",
                json!({"retention_days": retention_days, "error": error}),
            ),
        }
        Some(result)
    }
}

fn is_pre_purge_export_filename(file_name: &str) -> bool {
    let Some(stamp) = file_name
        .strip_prefix("pre_purge_")
        .and_then(|rest| rest.strip_suffix(".jsonl"))
    else {
        return false;
    };
    let bytes = stamp.as_bytes();
    bytes.len() == 15
        && bytes[8] == b'_'
        && bytes[..8].iter().all(u8::is_ascii_digit)
        && bytes[9..].iter().all(u8::is_ascii_digit)
}

/// SQLite `prune_pre_purge_backups` for this build's pre-purge exports: after a verified new
/// export, keeps the newest three `pre_purge_<yyyymmdd_hhmmss>.jsonl` files in `backups_dir`.
/// Any other file (the SQLite build's `.sqlite` backups included) is left alone, and the file
/// just written is never a candidate. Best effort: a failure never fails the purge.
pub(crate) fn prune_pre_purge_exports(paths: &AppPaths, backups_dir: &Path, just_written: &Path) {
    let Ok(entries) = std::fs::read_dir(backups_dir) else { return };
    let mut candidates = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path == just_written || !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else { continue };
        if is_pre_purge_export_filename(file_name) {
            candidates.push((file_name.to_owned(), path));
        }
    }
    candidates.sort_by(|a, b| a.0.cmp(&b.0));
    let retained_slots = PRE_PURGE_EXPORT_RETENTION.saturating_sub(1);
    if candidates.len() <= retained_slots {
        return;
    }
    let prune_count = candidates.len() - retained_slots;
    let pruned: Vec<String> = candidates
        .into_iter()
        .take(prune_count)
        .filter(|(_, path)| std::fs::remove_file(path).is_ok())
        .map(|(file_name, _)| file_name)
        .collect();
    if !pruned.is_empty() {
        crate::diagnostics::emit_trace_event(
            paths,
            "pre_purge_backup_rotation_pruned",
            "info",
            json!({"retained": PRE_PURGE_EXPORT_RETENTION, "pruned_count": pruned.len(), "pruned_files": pruned}),
        );
    }
}

/// An installed profile's `secrets/jobs/<id>.cookie.txt` for one job, as the admission and
/// claim see it. `Unsafe` is a file they never read: outside a regular profile folder, linked,
/// oversized, or named by a job ID that is not a canonical UUID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JobCookieFile {
    Absent,
    Present,
    Unsafe,
}

fn canonical_job_uuid(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_ok_and(|uuid| uuid.to_string() == id)
}

/// `secrets/jobs` of this profile, resolved, with the rule of `SurrealYoutubeJobCookies::open`. The
/// SQLite build opens `secrets/jobs/<id>.cookie.txt` through the profile path as it is, so a
/// profile or `secrets` folder that is a junction or link works there; it works here too.
/// `secrets/jobs` must be a regular folder inside the resolved `secrets`, and the cookie file
/// itself a regular, unlinked file: the bounded reader checks the opened handle against this folder.
fn job_cookie_dir(paths: &AppPaths) -> Result<Option<PathBuf>, ()> {
    match std::fs::symlink_metadata(paths.job_secrets_dir()) {
        Ok(metadata) if metadata.is_dir() && !surreal_cookie_path_redirected(&metadata) => {
            let canonical = paths.job_secrets_dir().canonicalize().map_err(|_| ())?;
            let expected = paths.secrets_dir().canonicalize().map_err(|_| ())?.join("jobs");
            if canonical == expected { Ok(Some(canonical)) } else { Err(()) }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        _ => Err(()),
    }
}

fn regular_cookie_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| {
        metadata.is_file() && !surreal_cookie_path_redirected(&metadata) && metadata.len() <= 1024 * 1024
    })
}

pub(crate) fn installed_job_cookie_file(paths: &AppPaths, job_id: &str) -> JobCookieFile {
    if !canonical_job_uuid(job_id) {
        return match std::fs::symlink_metadata(paths.job_cookie_secret_path(job_id)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => JobCookieFile::Absent,
            _ => JobCookieFile::Unsafe,
        };
    }
    let dir = match job_cookie_dir(paths) {
        Ok(Some(dir)) => dir,
        Ok(None) => return JobCookieFile::Absent,
        Err(()) => return JobCookieFile::Unsafe,
    };
    let path = dir.join(format!("{job_id}.cookie.txt"));
    match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => JobCookieFile::Absent,
        Ok(_) if regular_cookie_file(&path) => JobCookieFile::Present,
        _ => JobCookieFile::Unsafe,
    }
}

/// Installed profiles only: the sign-in SQLite `resolve_youtube_auth_cookie_for_job` gives a
/// YouTube download once neither a global cookie nor a browser is saved in Options: the job's
/// own cookie file, then the cookie in its parameters. The file is read through the bounded,
/// link-refusing reader and used as SQLite uses it (trimmed), so its cooldown scope matches the
/// SQLite one. A cookie given as a file path is never resolved. Nothing here logs the value.
pub(crate) fn installed_job_sign_in(paths: &AppPaths, job_id: &str, params: &Value) -> Option<String> {
    if canonical_job_uuid(job_id) {
        if let Ok(Some(dir)) = job_cookie_dir(paths) {
            if let Ok(Some(raw)) = read_exact_saved_cookie_file(&dir.join(format!("{job_id}.cookie.txt"))) {
                let cookie = raw.trim();
                if !cookie.is_empty() {
                    return Some(cookie.to_owned());
                }
            }
        }
    }
    params["auth_cookie"].as_str().and_then(|cookie| normalize_auth_cookie_inline(Some(cookie.to_owned())).ok().flatten())
}

const YOUTUBE_REFRESH_KIND: &str = "youtube_subscription_refresh_v1";

fn terminal_status(status: Option<&str>) -> bool {
    matches!(status, Some("succeeded" | "failed" | "canceled"))
}

/// A YouTube refresh's shared sign-in copy, `<parent>.<attempt>.<digest>.refresh-cookie.txt`
/// (`SurrealYoutubeJobCookies::retain_refresh`), parsed from its file name.
fn refresh_cookie_name(name: &str) -> Option<(String, i64, String)> {
    let stem = name.strip_suffix(".refresh-cookie.txt")?;
    let mut parts = stem.split('.');
    let (Some(parent), Some(attempt), Some(digest), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return None;
    };
    let attempt = attempt.parse::<i64>().ok().filter(|attempt| *attempt > 0)?;
    (canonical_job_uuid(parent) && digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && name == format!("{parent}.{attempt}.{digest}.refresh-cookie.txt"))
        .then(|| (parent.to_owned(), attempt, digest.to_owned()))
}

/// SQLite gives every download of a YouTube refresh its own copy of the refresh's sign-in and
/// deletes each copy when that download ends, is canceled or is deleted, and deletes the
/// refresh's own cookie file when the refresh ends. This build keeps one shared copy per refresh
/// attempt, so a copy is deleted once its refresh is no longer queued or running and no queued
/// or running download of it still inherits that copy. `parents` are refresh job IDs.
pub(crate) fn clear_unused_refresh_cookies<'a>(
    store: &SurrealTrial, paths: &AppPaths, parents: impl IntoIterator<Item = &'a str>,
) {
    let wanted: std::collections::HashSet<&str> = parents.into_iter().filter(|id| canonical_job_uuid(id)).collect();
    if wanted.is_empty() {
        return;
    }
    let Ok(Some(dir)) = job_cookie_dir(paths) else { return };
    let Ok(entries) = std::fs::read_dir(&dir) else { return };
    let mut copies: HashMap<String, Vec<(i64, String, PathBuf)>> = HashMap::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some((parent, attempt, digest)) = name.to_str().and_then(refresh_cookie_name) else { continue };
        if wanted.contains(parent.as_str()) {
            copies.entry(parent).or_default().push((attempt, digest, entry.path()));
        }
    }
    for (parent, files) in copies {
        let (bound, uuid_reference) = exact_id_binding(&parent);
        let Ok(rows) = store.query(
            "LET $parent = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
             SELECT VALUE status FROM ONLY type::record('job', $parent);
             SELECT VALUE type::record('trial_worker_ticket', vv_id).copied_recurring.inherited_refresh_credential
                 FROM job WITH INDEX idx_vv_job_batch_created
                 WHERE batch_id = $parent AND status IN ['queued', 'running'];",
            json!({"bound": bound, "uuid_reference": uuid_reference}),
        ) else { continue };
        // An active refresh may be saving a new copy before its downloads are published.
        let parent_status = rows.get(1).and_then(Value::as_str);
        if matches!(parent_status, Some("queued" | "running")) {
            continue;
        }
        let Some(in_use) = rows.get(2).and_then(Value::as_array) else { continue };
        for (attempt, digest, path) in files {
            let used = in_use.iter().any(|credential| {
                credential["parent_attempt"].as_i64() == Some(attempt) && credential["digest"].as_str() == Some(digest.as_str())
            });
            if !used && regular_cookie_file(&path) {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

/// When a worker ends: SQLite `clear_terminal_download_cookie` removes a terminal download's (or
/// image batch's) own cookie file, and a YouTube refresh removes its own cookie file when it
/// ends. A finished YouTube refresh, or a finished download that inherited a refresh's shared
/// sign-in, also releases that refresh's unused shared copies.
pub(crate) fn clear_terminal_job_cookie(store: &SurrealTrial, paths: &AppPaths, job_id: &str, kind: &str, track: &str) {
    let own_file = matches!(kind, "download_direct_url" | "download_image_batch" | YOUTUBE_REFRESH_KIND)
        && installed_job_cookie_file(paths, job_id) == JobCookieFile::Present;
    let refresh = kind == YOUTUBE_REFRESH_KIND;
    let inherits = kind == "download_direct_url" && track == "youtube_recurring";
    if !own_file && !refresh && !inherits {
        return;
    }
    let (bound, uuid_reference) = exact_id_binding(job_id);
    let Ok(rows) = store.query(
        "LET $key = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
         SELECT status, type::record('trial_worker_ticket', $key).copied_recurring.parent_id AS parent
             FROM ONLY type::record('job', $key);",
        json!({"bound": bound, "uuid_reference": uuid_reference}),
    ) else { return };
    let row = rows.get(1).cloned().unwrap_or(Value::Null);
    if !terminal_status(row["status"].as_str()) {
        return;
    }
    if own_file {
        remove_job_cookie_secret(paths, job_id);
    }
    if refresh {
        clear_unused_refresh_cookies(store, paths, [job_id]);
    } else if let Some(parent) = row["parent"].as_str() {
        clear_unused_refresh_cookies(store, paths, [parent]);
    }
}

/// SQLite `YoutubeStartGate` with its waiter counts: every YouTube download start is separated
/// by the interval the previous start drew from its track's transfer policy; when both tracks
/// wait at one gate opening the preferred track starts first, then the tracks alternate.
#[derive(Debug, Default)]
pub(crate) struct DesktopYoutubeStartGate {
    last_start: Option<Instant>,
    next_after: Duration,
    prefer_recurring: bool,
    pending: [usize; 2],
}

impl DesktopYoutubeStartGate {
    /// The pause still running from the last start of an earlier run of the application.
    pub(crate) fn resume(&mut self, remaining: Duration, now: Instant) {
        if !remaining.is_zero() {
            self.last_start = Some(now);
            self.next_after = remaining;
        }
    }

    /// Whether another kind of YouTube request may start now: never within `gap` of a download start.
    pub(crate) fn other_request_ready(&self, gap: Duration, now: Instant) -> bool {
        self.last_start.is_none_or(|last| now.saturating_duration_since(last) >= gap)
    }

    /// Another kind of YouTube request started; a download start keeps `gap` from it.
    pub(crate) fn note_other_request(&mut self, gap: Duration, now: Instant) {
        let running = self.last_start.map_or(Duration::ZERO, |last| {
            self.next_after.saturating_sub(now.saturating_duration_since(last))
        });
        self.last_start = Some(now);
        self.next_after = running.max(gap);
    }

    pub(crate) fn enter(&mut self, recurring: bool) {
        self.pending[usize::from(recurring)] += 1;
    }

    pub(crate) fn leave(&mut self, recurring: bool) {
        let pending = &mut self.pending[usize::from(recurring)];
        *pending = pending.saturating_sub(1);
    }

    pub(crate) fn try_start(&mut self, recurring: bool, interval_secs: u64, now: Instant) -> bool {
        let ready = self.next_after.is_zero()
            || self.last_start.is_none_or(|last| now.saturating_duration_since(last) >= self.next_after);
        let preferred_waiting = recurring != self.prefer_recurring
            && self.pending[usize::from(self.prefer_recurring)] > 0;
        if !ready || preferred_waiting {
            return false;
        }
        self.last_start = Some(now);
        self.next_after = Duration::from_secs(interval_secs);
        self.prefer_recurring = !recurring;
        true
    }
}

impl SurrealTrial {
    /// The stored per-track worker budgets, as the SQLite scheduler reads them on every tick.
    pub(crate) fn desktop_worker_track_budgets(&self) -> Result<HashMap<JobTrack, usize>, String> {
        let keys = JobTrack::ALL.map(JobTrack::meta_key);
        let rows = self.query(
            "SELECT VALUE [key, value] FROM $keys.map(|$key| type::record('meta', $key));",
            json!({"keys": keys}),
        )?;
        let stored: Vec<(String, Value)> = rows
            .into_iter()
            .next()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| "Invalid stored job track budgets")?
            .unwrap_or_default();
        let stored: HashMap<String, String> = stored
            .into_iter()
            .filter_map(|(key, value)| match value {
                Value::String(text) => Some((key, text)),
                Value::Number(number) => Some((key, number.to_string())),
                _ => None,
            })
            .collect();
        Ok(JobTrack::ALL
            .into_iter()
            .map(|track| {
                (track, configured_job_track_limit(track, stored.get(track.meta_key()).map(String::as_str)))
            })
            .collect())
    }

    /// Installed profiles only: SQLite `retry_job` claims a download's source with
    /// `allow_missing`, so a failed or canceled download (any service) whose library record's
    /// file is missing is downloaded again for that record. Returns the record and the path the fresh probe found
    /// missing; `None` when the source has no library record (the ordinary retry applies) or
    /// another job owns it. A present file, an operator deletion and storage that cannot be read
    /// refuse with the SQLite messages.
    pub(crate) fn desktop_retry_repair_target(
        &self,
        paths: &AppPaths,
        job: &Value,
    ) -> Result<Option<(String, String)>, String> {
        let Some(params) = job["params_json"]
            .as_str()
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        else {
            return Ok(None);
        };
        let Some(source) = params["canonical_source_url"]
            .as_str()
            .or_else(|| params["url"].as_str())
            .and_then(canonical_media_source)
        else {
            return Ok(None);
        };
        let rows = self.query(
            "SELECT library_item_id, active_job_id FROM ONLY type::record('media_source_identity', string::slice($identity, 1));",
            json!({"identity": format!("~{}__{}", source.service, source.media_id)}),
        )?;
        let identity = rows.into_iter().next().unwrap_or(Value::Null);
        let Some(item_id) = identity["library_item_id"].as_str().filter(|id| !id.is_empty()) else {
            return Ok(None);
        };
        if identity["active_job_id"].as_str().is_some_and(|owner| !owner.is_empty() && job["vv_id"] != owner) {
            return Ok(None);
        }
        let rows = self.query(
            "SELECT vv_id, media_path, file_status FROM ONLY type::record('library_item', $item);",
            json!({"item": item_id}),
        )?;
        let item = rows.into_iter().next().unwrap_or(Value::Null);
        if item["vv_id"].as_str() != Some(item_id) {
            return Ok(None);
        }
        if matches!(item["file_status"].as_str(), Some("operator_deleted" | "delete_pending")) {
            return Err("operator-deleted media requires an explicit selected-item redownload".into());
        }
        let media_path = item["media_path"].as_str().unwrap_or_default().to_owned();
        match self.observe_media_path_fresh(paths, &media_path) {
            MediaPathObservation::Missing => Ok(Some((item_id.to_owned(), media_path))),
            MediaPathObservation::Present => Err(format!(
                "duplicate prevented: canonical media is already present in library item {item_id}"
            )),
            MediaPathObservation::Unreachable => Err(format!(
                "storage is unreachable while checking canonical media: {media_path}"
            )),
            MediaPathObservation::Slow => Err(format!(
                "storage probe was too slow while checking canonical media: {media_path}"
            )),
        }
    }

    /// The desktop download retry (`retry_checked`) for a missing-file repair: the same checks
    /// and reopen, with the attempt approved for `item_id` at `media_path`. The queue save then
    /// re-checks the record under the writer lock and the worker probes the file again at claim.
    pub(crate) fn desktop_retry_missing_file_repair(
        &self,
        job_id: &str,
        desktop: DesktopRetry<'_>,
        item_id: &str,
        media_path: &str,
    ) -> Result<Value, String> {
        let _writer = self.writes.lock().map_err(|_| "SurrealDB queue writer lock poisoned")?;
        let inspected = self.inspect_job(job_id)?;
        let job = &inspected["job"];
        if ["attempt_no", "status", "params_json", "type", "track", "lane", "target_key"]
            .iter()
            .any(|field| job[*field] != desktop.expected[*field])
        {
            return Err("Retry attempt or context changed before admission".into());
        }
        let track = job["track"].as_str().ok_or("Download track is absent")?;
        let params = job["params_json"].as_str().ok_or("Download job parameters are absent")?;
        let decoded = serde_json::from_str::<Value>(params).map_err(|_| "Invalid download job parameters")?;
        // The downloads `retry_checked` retries: foreground videos, installed YouTube subscription
        // downloads and enrolled Instagram/TikTok downloads.
        let download = job["type"] == "download_direct_url";
        let foreground = download && matches!(track, "youtube_single" | "other_video") && decoded["subscription_id"].is_null();
        let recurring_youtube = download && desktop.allow_recurring && track == "youtube_recurring";
        let provider_download = download
            && matches!(track, "instagram_single" | "instagram_recurring" | "tiktok_single" | "tiktok_recurring");
        if !foreground && !recurring_youtube && !provider_download {
            return Err("Retry supports foreground downloads and enrolled provider jobs".into());
        }
        let requires_worker_ticket = provider_download || !desktop.enroll_worker;
        if requires_worker_ticket {
            let tickets = self.query(
                "SELECT job_id, attempt_no FROM type::record('trial_worker_ticket', $id);",
                json!({"id": job_id}),
            )?;
            let current = tickets.first().and_then(Value::as_array).is_some_and(|rows| {
                rows.iter().any(|ticket| ticket["job_id"] == job_id && ticket["attempt_no"] == job["attempt_no"])
            });
            if !current {
                return Err("Retry requires the current enrolled provider attempt".into());
            }
        }
        if matches!(job["status"].as_str(), Some("queued" | "running")) {
            return Ok(inspected);
        }
        if !matches!(job["status"].as_str(), Some("failed" | "canceled")) {
            return Err("Trial retry requires a failed or canceled download".into());
        }
        let source = decoded["canonical_source_url"]
            .as_str()
            .or_else(|| decoded["url"].as_str())
            .and_then(canonical_media_source)
            .ok_or("Download source has no canonical identity")?;
        let now = now_ms();
        let updated = desktop.updated_params.unwrap_or(params);
        let mut patch = reopen(job, updated, &job["batch_id"], track, now)?;
        patch["worker_retry"] = json!(true);
        patch["enroll_worker"] = json!(desktop.enroll_worker);
        patch["requires_worker_ticket"] = json!(requires_worker_ticket);
        if desktop.enroll_worker {
            patch["ticket_destination"] = json!(desktop.ticket_destination);
            patch["ticket_recurring"] = json!(desktop.ticket_recurring);
        }
        patch["patch"]["media_retry_count"] = json!(0);
        // The approval binds this attempt only, as for an approved missing-file download.
        patch["patch"]["missing_repair_item_id"] = json!(item_id);
        patch["patch"]["trial_wait_until_ms"] = Value::Null;
        let result = self.query(
            "SELECT media_id FROM playlist_exclusion WHERE service='youtube' AND media_id=string::slice($media_id, 1)
                AND (restored_at_ms=NULL OR restored_at_ms=NONE) LIMIT 1;
             SELECT active_job_id, library_item_id FROM ONLY type::record('media_source_identity', string::slice($identity, 1));",
            json!({"media_id": format!("~{}", source.media_id),
                "identity": format!("~{}__{}", source.service, source.media_id)}),
        )?;
        if source.service == "youtube" && result.first().and_then(Value::as_array).is_some_and(|rows| !rows.is_empty()) {
            return Err("Playlist exclusion is active. Use Restore and redownload.".into());
        }
        let identity = result.get(1).cloned().unwrap_or(Value::Null);
        if identity["active_job_id"].as_str().is_some_and(|owner| !owner.is_empty() && owner != job_id) {
            return Err("Download source already has a library record or another active owner".into());
        }
        if identity["library_item_id"].as_str() != Some(item_id) {
            return Err("canonical media state changed during the storage probe; retry the download request".into());
        }
        let claim = json!({
            "service": source.service, "media_id": format!("~{}", source.media_id),
            "canonical_url": format!("~{}", source.canonical_url), "job_id": job_id,
            "guard_retry": true, "repair_item_id": item_id, "repair_media_path": format!("~{media_path}"),
        });
        self.save_queue(Vec::new(), vec![patch], vec![claim], Vec::new(), now)?;
        self.inspect_job(job_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn k1_the_start_pause_survives_a_restart_and_keeps_requests_apart() {
        let start = Instant::now();
        let gap = Duration::from_secs(5);
        let mut gate = DesktopYoutubeStartGate::default();
        gate.resume(Duration::from_secs(40), start);
        assert!(!gate.try_start(false, 7, start + Duration::from_secs(39)));
        assert!(gate.try_start(false, 7, start + Duration::from_secs(40)));
        let started = start + Duration::from_secs(40);
        assert!(!gate.other_request_ready(gap, started + Duration::from_secs(4)));
        assert!(gate.other_request_ready(gap, started + gap));
        // A refresh start never shortens the running pause and keeps the next download 5 s away.
        gate.note_other_request(gap, started + gap);
        assert!(!gate.try_start(true, 7, started + Duration::from_secs(9)));
        assert!(gate.try_start(true, 7, started + Duration::from_secs(10)));
        let mut idle = DesktopYoutubeStartGate::default();
        idle.resume(Duration::ZERO, start);
        assert!(idle.try_start(false, 7, start));
    }

    #[test]
    fn youtube_start_gate_paces_and_alternates_like_sqlite() {
        let start = Instant::now();
        let mut gate = DesktopYoutubeStartGate::default();
        gate.enter(false);
        gate.enter(true);
        // Both tracks wait at the first opening: foreground starts first.
        assert!(!gate.try_start(true, 7, start));
        assert!(gate.try_start(false, 7, start));
        gate.leave(false);
        // The next start waits for the drawn interval, then goes to the recurring track.
        assert!(!gate.try_start(true, 5, start + Duration::from_secs(6)));
        assert!(gate.try_start(true, 5, start + Duration::from_secs(7)));
    }

    #[test]
    fn retention_never_runs_before_one_full_interval() {
        let start = Instant::now();
        let schedule = DesktopTerminalRetention::starting_at(start);
        assert!(!schedule.due(start));
        assert!(!schedule.due(start + TERMINAL_HISTORY_RETENTION_INTERVAL - Duration::from_secs(1)));
        assert!(schedule.due(start + TERMINAL_HISTORY_RETENTION_INTERVAL));
    }

    #[test]
    fn export_prune_matches_only_this_builds_export_names() {
        assert!(is_pre_purge_export_filename("pre_purge_20261121_101500.jsonl"));
        for name in ["pre_purge_20261121_101500.sqlite", "pre_purge_2026112_101500.jsonl", "notes.jsonl"] {
            assert!(!is_pre_purge_export_filename(name));
        }
    }
}
