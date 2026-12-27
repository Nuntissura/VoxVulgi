use super::surreal_trial::SurrealTrial;
use crate::jobs::SurrealInstalledSingleSettings;
use crate::library::MediaPathObservation;
use crate::paths::AppPaths;
use crate::surreal_copy_destination::copied_destination_binding;
use crate::library::{
    canonical_media_source, classify_direct_download_execution, CanonicalMediaSource,
};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::MutexGuard;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

const MAX_URLS: usize = 1_500;
const MAX_URL_BYTES: usize = 2_048;

const PREFLIGHT: &str = "
LET $target_keys = $targets.map(|$key| string::slice($key, 1));
LET $source_urls = $urls.map(|$url| string::slice($url, 1));
SELECT * FROM job WITH INDEX idx_vv_job_target WHERE target_key IN $target_keys;
SELECT * FROM $identity_ids.map(|$key| type::record('media_source_identity', string::slice($key, 1)));
SELECT service, media_id FROM playlist_exclusion WITH INDEX idx_vv_playlist_exclusion
    WHERE service IN $services AND media_id IN $media_ids.map(|$id| string::slice($id, 1))
    AND (restored_at_ms = NULL OR restored_at_ms = NONE);
SELECT vv_id, source_uri, file_status FROM library_item WITH INDEX idx_vv_library_uri WHERE source_uri IN $source_urls;
";

const SAVE_QUEUE: &str = "
BEGIN TRANSACTION;
IF $book_video != NULL {
    LET $actor_name = string::slice($book_video.actor, 1);
    IF $book_video.day_key != NULL {
        LET $day_row = type::record('sb_meta', $book_video.day_key);
        LET $queued = $day_row.videos_queued ?? 0;
        IF $queued >= $book_video.limit_count { THROW 'toolbox video budget exhausted'; };
        UPSERT $day_row SET kind='toolbox_day', actor=$actor_name, verified=$book_video.verified,
            day=$book_video.day, videos_queued=$queued + 1, rev=(rev ?? 0) + 1, updated_at_ms=$now RETURN NONE;
    };
    CREATE type::record('sb_meta', $book_video.record_key) SET kind='toolbox_video',
        actor=$actor_name, verified=$book_video.verified, subject_id=$book_video.subject_id,
        url=$book_video.url, job_id=$book_video.job_id, at_ms=$now RETURN NONE;
};
LET $guarded_claims = $claims.filter(|$claim| $claim.guard_retry = true);
LET $guarded_urls = $guarded_claims.map(|$claim| string::slice($claim.canonical_url, 1));
LET $guarded_services = array::distinct($guarded_claims.map(|$claim| $claim.service));
LET $guarded_media = $guarded_claims.map(|$claim| string::slice($claim.media_id, 1));
LET $saved_urls = SELECT VALUE source_uri FROM library_item WITH INDEX idx_vv_library_uri
    WHERE source_uri IN $guarded_urls;
LET $removed_media = SELECT VALUE [service, media_id] FROM playlist_exclusion WITH INDEX idx_vv_playlist_exclusion
    WHERE service IN $guarded_services AND media_id IN $guarded_media
        AND (restored_at_ms = NONE OR restored_at_ms = NULL);
IF array::len($new_jobs) > 0 {
    LET $jobs = $new_jobs.map(|$job| object::extend($job, { target_key: string::slice($job.target_key, 1) }));
    INSERT INTO job $jobs RETURN NONE;
};
FOR $ticket_id IN $tickets {
    CREATE type::record('trial_worker_ticket', $ticket_id)
        SET job_id=$ticket_id, attempt_no=1, enrolled_at_ms=$now RETURN NONE;
};
FOR $bound IN ($bound_tickets ?? []) {
    CREATE type::record('trial_worker_ticket', $bound.job_id)
        SET job_id=$bound.job_id, attempt_no=1, enrolled_at_ms=$now,
            copied_destination_sha256=$bound.digest, dispatch_queue='standard' RETURN NONE;
};
FOR $change IN $reopens {
    LET $history_id = type::record('job_attempt', $change.history_id);
    CREATE $history_id CONTENT $vv_strip($change.history, $vv_attempt_text) RETURN NONE;
    LET $changed = UPDATE type::record('job', $change.job_id) MERGE $change.patch
        WHERE status = $change.status AND attempt_no = $change.attempt_no
            AND params_json = $change.expected_params RETURN AFTER;
    IF array::len($changed) != 1 { THROW 'retry attempt changed before publication'; };
    IF $change.worker_retry = true {
        LET $ticket = type::record('trial_worker_ticket', $change.job_id);
        IF $change.enroll_worker = true AND $ticket.job_id = NONE {
            LET $ticket_recurring = $change.ticket_recurring ?? NULL;
            LET $ticket_destination = $change.ticket_destination ?? NULL;
            IF $ticket_recurring != NULL OR $ticket_destination != NULL {
                CREATE $ticket SET job_id = $change.job_id, attempt_no = $change.patch.attempt_no,
                    enrolled_at_ms = $now, copied_destination_sha256 = $ticket_destination,
                    copied_recurring = $ticket_recurring,
                    dispatch_queue = IF $ticket_recurring = NULL { 'standard' } ELSE { 'copied_recurring' }
                    RETURN NONE;
            } ELSE {
                CREATE $ticket SET job_id = $change.job_id, attempt_no = $change.patch.attempt_no,
                    enrolled_at_ms = $now RETURN NONE;
            };
        } ELSE {
            LET $tickets = UPDATE $ticket SET attempt_no=$change.patch.attempt_no,
                -- A job that waited for its subscription returns to its own queue.
                dispatch_queue = IF ($change.ticket_rebind ?? NULL) != NULL { 'copied_recurring' }
                    ELSE IF dispatch_queue = 'subscription_held' { held_dispatch_queue ?? 'standard' } ELSE { dispatch_queue },
                copied_recurring = IF ($change.ticket_rebind ?? NULL) != NULL { $change.ticket_rebind } ELSE { copied_recurring },
                copied_destination_sha256 = IF ($change.ticket_destination ?? NULL) != NULL {
                    $change.ticket_destination
                } ELSE IF $change.patch.params_json = $change.expected_params {
                    copied_destination_sha256
                } ELSE { NONE }
                WHERE job_id=$change.job_id AND attempt_no=$change.attempt_no RETURN AFTER;
            IF ($change.requires_worker_ticket = true OR $change.enroll_worker = true)
                AND array::len($tickets) != 1 {
                THROW 'worker ticket changed before retry publication';
            };
            -- An automatic retry goes behind the videos that are already queued.
            IF $change.behind_queued = true {
                UPDATE $ticket SET enrolled_at_ms = $now,
                    copied_recurring = IF (copied_recurring ?? NULL) = NULL { copied_recurring }
                        ELSE { object::extend(copied_recurring, { cohort_ms: $now, created_at_ms: $now }) }
                    WHERE job_id = $change.job_id AND attempt_no = $change.patch.attempt_no RETURN NONE;
            };
            -- Installed reopen under another track: the ticket joins the standard queue.
            IF $change.ticket_standard = true {
                UPDATE $ticket SET copied_recurring = NONE, dispatch_queue = 'standard'
                    WHERE job_id = $change.job_id AND attempt_no = $change.patch.attempt_no RETURN NONE;
            };
        };
    };
    IF $change.refresh_retry != NONE {
        LET $source = type::record($change.refresh_retry.source_table, $change.refresh_retry.source_id);
        IF $source.active NOT IN [true, 1] OR $source.use_browser_cookies IN [true, 1]
            OR 'deleted' IN [$source.lifecycle_status, $source.manual_status,
                $source.subscription_status, $source.source_status] {
            THROW 'retry requires an active isolated provider subscription';
        };
        LET $enrollments = UPDATE type::record('trial_provider_subscription', $change.refresh_retry.enrollment_id)
            SET due_at_ms=NULL WHERE job_id=$change.job_id RETURN AFTER;
        IF array::len($enrollments) != 1 {
            THROW 'refresh enrollment changed before retry publication';
        };
    };
};
LET $reopened_ids = $reopens.map(|$change| $change.job_id);
LET $attempts = SELECT id, job_id, attempt_no FROM job_attempt
    WHERE job_id IN $reopened_ids ORDER BY job_id, attempt_no DESC;
FOR $job_id IN $reopened_ids {
    LET $history = $attempts.filter(|$attempt| $attempt.job_id = $job_id);
    LET $old_ids = array::slice($history, $history_limit).map(|$attempt| $attempt.id);
    DELETE $old_ids RETURN NONE;
};
FOR $claim IN $claims {
    LET $media_id = string::slice($claim.media_id, 1);
    LET $url = string::slice($claim.canonical_url, 1);
    LET $identity = type::record('media_source_identity', string::concat($claim.service, '__', $media_id));
    IF $identity.active_job_id != NONE AND $identity.active_job_id != NULL
        AND $identity.active_job_id != $claim.job_id
        AND (type::record('job', $identity.active_job_id).status ?? '') IN ['queued', 'running'] {
        THROW 'another job owns the source identity';
    };
    LET $repair_id = $claim.repair_item_id ?? NULL;
    IF $claim.guard_retry = true {
        IF $repair_id != NULL {
            -- Installed missing-file repair: only the approved record the identity links to, at
            -- the path whose fresh probe found the file missing.
            LET $repair_item = type::record('library_item', $repair_id);
            IF $identity.library_item_id != $repair_id OR $repair_item.vv_id != $repair_id
                OR $repair_item.media_path != string::slice($claim.repair_media_path, 1)
                OR $repair_item.file_status IN ['operator_deleted', 'delete_pending'] {
                THROW 'canonical media state changed during the storage probe; retry the download request';
            };
        } ELSE {
            IF $identity.library_item_id != NONE AND $identity.library_item_id != NULL {
                THROW 'Existing, missing, or operator-deleted media requires explicit resolution before retry';
            };
            IF $url IN $saved_urls { THROW 'Known library media requires explicit resolution before retry'; };
        };
        IF [$claim.service, $media_id] IN $removed_media {
            THROW 'Playlist exclusion is active. Use Restore and redownload.';
        };
    };
    UPSERT $identity SET service = $claim.service, media_id = $media_id,
        canonical_url = $url, active_job_id = $claim.job_id,
        repair_state = IF $repair_id != NULL { 'redownloading' } ELSE { 'downloading' },
        created_at_ms = created_at_ms ?? $now,
        updated_at_ms = $now RETURN NONE;
};
COMMIT TRANSACTION;
";

const PRIORITY: &str = "
SELECT job_id, ordinal, attempt_no, target.track AS track, target.status AS status,
       target.attempt_no AS current_attempt, target.type AS job_type,
       target.media_retry_not_before_ms AS retry_at
FROM (
    SELECT job_id, ordinal, attempt_no, type::record('job', job_id).* AS target
    FROM job_selected_download
)
ORDER BY ordinal, job_id;
";

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(i64::MAX)
}

fn string_field<'a>(row: &'a Value, field: &str) -> Option<&'a str> {
    row.get(field).and_then(Value::as_str)
}

fn rows(result: &[Value], statement: usize) -> Result<&[Value], String> {
    result
        .get(statement)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or_else(|| format!("SurrealDB statement {} did not return rows", statement + 1))
}

fn keyed_rows<'a>(rows: &'a [Value], key: &str) -> HashMap<&'a str, &'a Value> {
    rows.iter()
        .filter_map(|row| Some((string_field(row, key)?, row)))
        .collect()
}

fn identity_id(source: &CanonicalMediaSource) -> String {
    format!("{}__{}", source.service, source.media_id)
}

fn valid_job_id(job_id: &str) -> bool {
    !job_id.is_empty()
        && job_id.len() <= 128
        && job_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
}

fn foreground_download(job: &Value) -> bool {
    job["type"] == "download_direct_url"
        && matches!(
            string_field(job, "track"),
            Some("youtube_single" | "other_video")
        )
        && string_field(job, "params_json")
            .and_then(|params| serde_json::from_str::<Value>(params).ok())
            .is_some_and(|params| params["subscription_id"].is_null())
}

/// A YouTube subscription download is retried like a foreground download only in an installed
/// profile (`allow_recurring`), matching the SQLite desktop; a copy keeps it out of retry.
fn recurring_youtube_retry(job: &Value, allow_recurring: bool) -> bool {
    allow_recurring && job["type"] == "download_direct_url"
        && string_field(job, "track") == Some("youtube_recurring")
}

#[cfg(test)]
mod retry_scope_tests {
    use super::*;

    #[test]
    fn recurring_youtube_downloads_are_retryable_only_when_installed() {
        let recurring = json!({
            "type": "download_direct_url", "track": "youtube_recurring",
            "params_json": json!({"subscription_id": "saved"}).to_string(),
        });
        assert!(!foreground_download(&recurring));
        assert!(recurring_youtube_retry(&recurring, true));
        assert!(!recurring_youtube_retry(&recurring, false));
        for (kind, track) in [
            ("youtube_subscription_refresh_v1", "youtube_recurring"),
            ("download_direct_url", "instagram_recurring"),
            ("download_image_batch", "image_archive"),
        ] {
            assert!(!recurring_youtube_retry(&json!({"type": kind, "track": track}), true));
        }
        let single = json!({
            "type": "download_direct_url", "track": "youtube_single", "params_json": "{}",
        });
        assert!(foreground_download(&single) && !recurring_youtube_retry(&single, true));
    }
}

fn display_job(row: &Value) -> Value {
    let mut job = row.clone();
    job["id"] = row["vv_id"].clone();
    job["job_type"] = row["type"].clone();
    job
}

fn claim(source: &CanonicalMediaSource, job_id: &str) -> Value {
    json!({
        "service": source.service, "media_id": format!("~{}", source.media_id),
        "canonical_url": format!("~{}", source.canonical_url), "job_id": job_id
    })
}

pub(crate) fn reopen(
    job: &Value,
    params: &str,
    batch: &Value,
    track: &str,
    now: i64,
) -> Result<Value, String> {
    let job_id = string_field(job, "vv_id").ok_or("Download has no stable job ID")?;
    let attempt_no = job["attempt_no"]
        .as_u64()
        .filter(|attempt| *attempt < u64::from(u32::MAX))
        .ok_or("Invalid download attempt number")?;
    let lane = if matches!(
        track,
        "youtube_recurring" | "instagram_recurring" | "tiktok_recurring"
    ) {
        "recurring"
    } else {
        "single"
    };
    Ok(json!({
        "job_id": job_id, "status": job["status"], "attempt_no": attempt_no,
        "expected_params": job["params_json"],
        "history_id": format!("{job_id}__{attempt_no}"),
        "history": {
            "job_id": job_id, "attempt_no": attempt_no, "legacy_job_id": null,
            "batch_id": job["batch_id"], "track": job["track"], "status": job["status"],
            // WP-0372: the earlier error is re-sent guarded; the statements strip it (`$vv_attempt_text`).
            "error": crate::surreal_store_text::guard_value(&job["error"]), "created_at_ms": job["created_at_ms"],
            "started_at_ms": job["started_at_ms"], "finished_at_ms": job["finished_at_ms"],
            "logs_path": job["logs_path"]
        },
        "patch": {
            "status": "queued", "progress": 0.0, "error": null, "started_at_ms": null,
            "finished_at_ms": null, "created_at_ms": now, "params_json": params, "batch_id": batch,
            "track": track, "lane": lane, "attempt_no": attempt_no+1,
            "media_retry_not_before_ms": null, "retry_of_job_id": null, "retry_replacement_job_id": null,
            "auto_retry_provider": null, "auto_retry_class": null, "auto_retry_not_before_ms": null,
            "auto_retry_count": null, "wait_reason": null
        }
    }))
}

struct Input {
    url: String,
    source: CanonicalMediaSource,
    target: String,
    track: String,
}

impl Input {
    fn parse(url: &str) -> Option<Self> {
        let url = url.trim();
        if url.len() > MAX_URL_BYTES {
            return None;
        }
        let classification = classify_direct_download_execution(url, None)?;
        if classification.service == "youtube" && classification.origin_kind != "single" {
            return None;
        }
        let source = canonical_media_source(url)?;
        if classification.service == "youtube" && source.service != "youtube" {
            return None;
        }
        let target = crate::job_target_migration::download_target_key(url, None)?;
        Some(Self {
            url: url.to_owned(),
            source,
            target,
            track: classification.work_track,
        })
    }

    fn params(&self, auth_required: bool) -> String {
        let provider = match self.source.service.as_str() {
            "youtube" => "youtube_yt_dlp_v1",
            "instagram" => "instagram_instaloader",
            "tiktok" => "tiktok_yt_dlp_v1",
            _ => "direct_http_v1",
        };
        json!({
            "url": if provider == "direct_http_v1" { &self.url } else { &self.source.canonical_url },
            "canonical_source_url": self.source.canonical_url,
            "provider": provider,
            "auth_required": auth_required
        }).to_string()
    }

    fn new_job(&self, id: &str, batch_id: &str, params: &str, now: i64) -> Value {
        json!({
            "id": id, "vv_id": id, "item_id": null, "batch_id": batch_id,
            "type": "download_direct_url", "status": "queued", "progress": 0.0,
            "error": null, "params_json": params, "created_at_ms": now, "started_at_ms": null,
            "finished_at_ms": null, "logs_path": format!("logs/jobs/{id}.jsonl"), "target_title": null,
            "retry_of_job_id": null, "retry_replacement_job_id": null, "lane": "single",
            "track": self.track, "target_key": format!("~{}", self.target), "attempt_no": 1,
            "app_busy_attempts": 0, "media_retry_count": 0, "media_retry_not_before_ms": null
        })
    }
}

/// Installed profiles only: the parameters of one new or reopened Video Archiver download, and
/// the worker-ticket digest that binds its saved folder to `attempt`. A YouTube video gets the
/// SQLite job parameters; another link keeps the copy parameters and refuses settings its worker
/// cannot honour.
fn installed_download(
    settings: &SurrealInstalledSingleSettings,
    input: &Input,
    job_id: &str,
    attempt: u64,
) -> Result<(String, Option<String>), String> {
    if input.source.service != "youtube" {
        return match settings.youtube_only_setting() {
            Some(refusal) => Err(refusal.into()),
            None => Ok((input.params(false), None)),
        };
    }
    let params = settings
        .youtube_params(&input.source.canonical_url, job_id)
        .map_err(|error| error.to_string())?;
    if settings.output_dir().is_none() {
        return Ok((params, None));
    }
    let attempt = u32::try_from(attempt).map_err(|_| "Invalid download attempt number")?;
    let digest = copied_destination_binding(&params, attempt)
        .ok()
        .flatten()
        .ok_or("Choose a full folder path below a drive or network share for saved downloads")?;
    Ok((params, Some(digest)))
}

/// Installed profiles only: library records approved for missing-file repair in one request,
/// with the media path each fresh probe read and what it observed.
#[derive(Default)]
pub(crate) struct ApprovedRepairs {
    observed: HashMap<String, (String, MediaPathObservation)>,
}

enum Repair {
    NotApproved,
    Present,
    Queue { item_id: String, media_path: String },
}

/// Whether a terminal earlier job for the same video keeps this request from reopening it.
/// SQLite (`reopen_terminal_download_conn`) reopens any terminal download row in place under the
/// new track and lane; an installed profile does the same. A copy keeps a row on another track.
fn existing_job_blocks_reopen(job: &Value, input: &Input, desktop: bool, installed: bool) -> bool {
    !desktop || (job["track"] != input.track && !(installed && job["type"] == "download_direct_url"))
}

/// The probe half of the SQLite execution-boundary probe (`library::observe_media_path_fresh`):
/// the active root alias is resolved first, a failed resolution counts as unreachable, and the
/// bounded read-only probe decides present, missing, slow or unreachable. Production callers use
/// `SurrealTrial::observe_media_path_fresh`, which also stores the result.
#[cfg(test)]
pub(crate) fn fresh_media_observation(paths: &AppPaths, media_path: &str) -> MediaPathObservation {
    crate::surreal_media_observation::probe_stored_media_path(paths, media_path).observation
}

/// SQLite `claim_download_source_with_evidence` for a saved record: only an approved record
/// whose file the probe found missing is downloaded again; a present file is left alone and
/// unreachable or slow storage refuses the request. Records this build cannot relink exactly
/// (another service, or matched by URL without a linked source identity) refuse it too.
fn repair_decision(
    repairs: &ApprovedRepairs,
    input: &Input,
    item: &Value,
    linked: bool,
) -> Result<Repair, String> {
    let approved = string_field(item, "vv_id").and_then(|id| Some((id, repairs.observed.get(id)?)));
    let Some((item_id, (media_path, observation))) = approved else {
        return Ok(Repair::NotApproved);
    };
    if input.source.service != "youtube" {
        return Err("Missing-file repair is available only for YouTube videos in this build. The missing videos were not queued.".into());
    }
    if !linked {
        return Err("Missing-file repair needs the library record linked to the video's source identity; \
            this record is matched only by its URL. The missing videos were not queued.".into());
    }
    if string_field(item, "media_path") != Some(media_path.as_str()) {
        return Err("canonical media state changed during the storage probe; retry the download request".into());
    }
    match observation {
        MediaPathObservation::Missing => Ok(Repair::Queue { item_id: item_id.to_owned(), media_path: media_path.clone() }),
        MediaPathObservation::Present => Ok(Repair::Present),
        MediaPathObservation::Unreachable => Err(format!("storage is unreachable while checking canonical media: {media_path}")),
        MediaPathObservation::Slow => Err(format!("storage probe was too slow while checking canonical media: {media_path}")),
    }
}

#[cfg(test)]
mod installed_download_tests {
    use super::*;
    use crate::paths::AppPaths;
    use crate::surreal_copy_destination::CopiedDestination;
    use std::path::Path;

    fn installed_paths(root: &Path) -> AppPaths {
        AppPaths::managed_for_test(
            root.join("profile"), root.join("runtime").join("generations").join("test-runtime"),
        )
    }

    fn params(raw: &str) -> Value {
        serde_json::from_str(raw).unwrap()
    }

    #[test]
    fn installed_youtube_single_carries_sqlite_settings_and_binds_its_folder() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let paths = installed_paths(&root);
        let mut presets = crate::config::load_download_presets_config(&paths).unwrap();
        let mut archive = presets.presets[0].clone();
        archive.id = "archive".into();
        archive.title = "Archive".into();
        archive.yt_dlp_retries = 9;
        archive.yt_dlp_throttled_rate = Some("50K".into());
        presets.presets.push(archive);
        crate::config::save_download_presets_config(&paths, &presets).unwrap();
        let folder = root.join("saved_archive").to_string_lossy().into_owned();
        let settings = SurrealInstalledSingleSettings::resolve(
            &paths, Some(format!("  {folder} ")), Some("archive".into()),
        ).unwrap();
        let input = Input::parse("https://www.youtube.com/watch?v=abc123DEF45").unwrap();
        let id = Uuid::new_v4().to_string();

        let (raw, digest) = installed_download(&settings, &input, &id, 1).unwrap();
        let job = params(&raw);
        assert_eq!(job["url"], "https://www.youtube.com/watch?v=abc123DEF45");
        assert_eq!(job["canonical_source_url"], job["url"]);
        assert_eq!(job["provider"], "youtube_yt_dlp_v1");
        assert_eq!(job["output_dir"], folder.as_str());
        assert!(job["output_subdir"].is_null() && job["subscription_id"].is_null());
        assert!(job.get("auth_cookie").is_none());
        assert_eq!((&job["use_browser_cookies"], &job["browser_cookie_source"]), (&json!(false), &json!(null)));
        assert_eq!(job["preset_id"], "archive");
        assert_eq!((&job["yt_dlp_retries"], &job["yt_dlp_throttled_rate"]), (&json!(9), &json!("50K")));
        // Pacing comes from the YouTube single transfer policy, as in the SQLite job.
        let policy = crate::config::load_provider_transfer_settings(&paths).unwrap().youtube_single;
        assert_eq!(job["yt_dlp_concurrent_fragments"], policy.concurrent_fragments);
        assert_eq!(job["yt_dlp_sleep_interval"], policy.sleep_interval_secs);

        // The ticket digest is the one the worker claim binds, and only it admits the folder.
        let digest = digest.unwrap();
        assert_eq!(Some(digest.clone()), copied_destination_binding(&raw, 1).unwrap());
        assert!(CopiedDestination::bind(&id, 1, &raw, &digest).is_ok());
        assert!(crate::jobs::validate_surreal_desktop_youtube_params(&raw, &id, true).is_ok());
        assert!(crate::jobs::validate_surreal_desktop_youtube_params(&raw, &id, false).is_err());
        // A reopened job binds the attempt it is published at.
        let (reopened, digest) = installed_download(&settings, &input, &id, 3).unwrap();
        assert_eq!(digest, copied_destination_binding(&reopened, 3).unwrap());
    }

    #[test]
    fn installed_defaults_match_sqlite_and_other_links_keep_copy_parameters() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let paths = installed_paths(&root);
        let settings = SurrealInstalledSingleSettings::resolve(&paths, Some("  ".into()), None).unwrap();
        let youtube = Input::parse("https://youtu.be/abc123DEF45").unwrap();
        let (raw, digest) = installed_download(&settings, &youtube, "job-1", 1).unwrap();
        let job = params(&raw);
        assert!(digest.is_none() && job["output_dir"].is_null());
        assert_eq!((&job["preset_id"], &job["use_browser_cookies"]), (&json!("default"), &json!(false)));
        assert!(job["browser_cookie_source"].is_null());

        let direct = Input::parse("https://media.example/clip.mp4").unwrap();
        assert_eq!(direct.track, "other_video");
        assert_eq!(installed_download(&settings, &direct, "job-2", 1).unwrap(), (direct.params(false), None));
    }

    #[test]
    fn installed_settings_other_links_cannot_honour_are_refused() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let paths = installed_paths(&root);
        let mut presets = crate::config::load_download_presets_config(&paths).unwrap();
        let mut archive = presets.presets[0].clone();
        archive.id = "archive".into();
        presets.presets.push(archive);
        crate::config::save_download_presets_config(&paths, &presets).unwrap();
        let direct = Input::parse("https://media.example/clip.mp4").unwrap();
        let folder = root.join("saved_archive").to_string_lossy().into_owned();
        for (settings, expected) in [
            (SurrealInstalledSingleSettings::resolve(&paths, Some(folder), None), "folder"),
            (SurrealInstalledSingleSettings::resolve(&paths, None, Some("archive".into())), "presets"),
        ] {
            let error = installed_download(&settings.unwrap(), &direct, "job-3", 1).unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
    }

    const ITEM: &str = "00000000-0000-4000-8000-0000000000aa";
    const PATH: &str = "library/missing.mkv";

    fn repairs(observation: MediaPathObservation) -> ApprovedRepairs {
        let mut repairs = ApprovedRepairs::default();
        repairs.observed.insert(ITEM.into(), (PATH.into(), observation));
        repairs
    }

    fn saved(item: &str, path: &str) -> Value {
        json!({"vv_id": item, "media_path": path, "file_status": "available"})
    }

    #[test]
    fn approved_missing_record_is_queued_only_as_sqlite_would() {
        let youtube = Input::parse("https://www.youtube.com/watch?v=abc123DEF45").unwrap();
        let decide = |repairs: &ApprovedRepairs, item: &Value, linked: bool| repair_decision(repairs, &youtube, item, linked);
        let missing = repairs(MediaPathObservation::Missing);
        assert!(matches!(
            decide(&missing, &saved(ITEM, PATH), true),
            Ok(Repair::Queue { ref item_id, ref media_path }) if item_id == ITEM && media_path == PATH
        ));
        // Present files are left alone; storage that cannot be observed refuses the request.
        assert!(matches!(decide(&repairs(MediaPathObservation::Present), &saved(ITEM, PATH), true), Ok(Repair::Present)));
        let unreachable = decide(&repairs(MediaPathObservation::Unreachable), &saved(ITEM, PATH), true).err().unwrap();
        assert_eq!(unreachable, format!("storage is unreachable while checking canonical media: {PATH}"));
        let slow = decide(&repairs(MediaPathObservation::Slow), &saved(ITEM, PATH), true).err().unwrap();
        assert_eq!(slow, format!("storage probe was too slow while checking canonical media: {PATH}"));

        // A record that was not approved keeps the existing skip.
        let other = "00000000-0000-4000-8000-0000000000bb";
        assert!(matches!(decide(&missing, &saved(other, PATH), true), Ok(Repair::NotApproved)));
        assert!(matches!(decide(&ApprovedRepairs::default(), &saved(ITEM, PATH), true), Ok(Repair::NotApproved)));
        // Records this build cannot relink exactly refuse: matched by URL only, moved since the
        // probe, or not a YouTube video.
        assert!(decide(&missing, &saved(ITEM, PATH), false).is_err());
        assert!(decide(&missing, &saved(ITEM, "library/moved.mkv"), true).is_err());
        let direct = Input::parse("https://media.example/clip.mp4").unwrap();
        assert!(repair_decision(&missing, &direct, &saved(ITEM, PATH), true).is_err());
    }

    #[test]
    fn installed_reopens_a_terminal_row_from_another_track_like_sqlite() {
        let single = Input::parse("https://www.youtube.com/watch?v=abc123DEF45").unwrap();
        let recurring = json!({"type": "download_direct_url", "track": "youtube_recurring", "status": "failed"});
        let same = json!({"type": "download_direct_url", "track": "youtube_single", "status": "failed"});
        // A copy keeps the earlier row on another track as it was; the installed profile reopens it.
        assert!(existing_job_blocks_reopen(&recurring, &single, true, false));
        assert!(!existing_job_blocks_reopen(&recurring, &single, true, true));
        // Same-track rows reopen in both; non-desktop admission and other job kinds are unchanged.
        assert!(!existing_job_blocks_reopen(&same, &single, true, false));
        assert!(!existing_job_blocks_reopen(&same, &single, true, true));
        assert!(existing_job_blocks_reopen(&same, &single, false, false));
        let refresh = json!({"type": "youtube_subscription_refresh_v1", "track": "youtube_recurring"});
        assert!(existing_job_blocks_reopen(&refresh, &single, true, true));
    }

    #[test]
    fn fresh_probe_tells_a_missing_file_from_a_present_one() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let paths = installed_paths(&root);
        let present = root.join("present.mkv");
        std::fs::write(&present, b"video").unwrap();
        assert_eq!(fresh_media_observation(&paths, &present.to_string_lossy()), MediaPathObservation::Present);
        let missing = root.join("missing.mkv");
        assert_eq!(fresh_media_observation(&paths, &missing.to_string_lossy()), MediaPathObservation::Missing);
    }

    #[test]
    fn installed_relative_folders_resolve_below_host_downloads_like_sqlite() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let paths = installed_paths(&root);
        let settings = SurrealInstalledSingleSettings::resolve(&paths, Some("archive_sub".into()), None).unwrap();
        let expected = paths.host_download_dir().join("archive_sub").to_string_lossy().into_owned();
        assert_eq!(settings.output_dir(), Some(expected.as_str()));
        assert!(SurrealInstalledSingleSettings::resolve(&paths, Some("../outside".into()), None).is_err());
    }
}

fn saved_status(item: &Value) -> &'static str {
    match string_field(item, "file_status") {
        Some("operator_deleted" | "delete_pending") => "operator_deleted",
        Some("missing") => "missing",
        _ => "saved_record",
    }
}

enum WorkerAdmission<'a> {
    Unenrolled,
    Direct,
    Provider(&'a str),
    DesktopVideo,
}

pub(crate) struct DesktopRetry<'a> {
    pub(crate) expected: &'a Value,
    pub(crate) updated_params: Option<&'a str>,
    pub(crate) enroll_worker: bool,
    /// Installed profiles only: a failed or canceled YouTube subscription download may be
    /// reopened, as the SQLite desktop allows. Copies keep retry to foreground downloads.
    pub(crate) allow_recurring: bool,
    /// Installed profiles only: destination digest for a newly created worker ticket, bound to
    /// the retried attempt and `updated_params`, so the saved folder is kept.
    pub(crate) ticket_destination: Option<String>,
    /// Installed profiles only: recurring-queue projection for a newly created worker ticket.
    pub(crate) ticket_recurring: Option<Value>,
    /// An automatic retry: the number of automatic retries including this one.
    pub(crate) automatic: Option<i64>,
    /// The track a migrated download runs on in this build, when its ticket is created.
    pub(crate) track: Option<&'a str>,
    /// The recurring projection of an existing ticket whose check or sign-in copy is gone.
    pub(crate) ticket_rebind: Option<Value>,
    /// The operator allowed the media again: its ended job is reopened, also one that succeeded.
    pub(crate) allowed_again: bool,
}

impl WorkerAdmission<'_> {
    fn allows(&self, input: &Input) -> bool {
        match self {
            Self::Unenrolled => true,
            Self::Direct => input.track == "other_video",
            Self::Provider(service) => {
                input.source.service == *service && input.track == format!("{service}_single")
            }
            Self::DesktopVideo => matches!(input.track.as_str(), "youtube_single" | "other_video"),
        }
    }
}

impl SurrealTrial {
    fn lock_queue_writer(&self) -> Result<MutexGuard<'_, ()>, String> {
        self.writes
            .lock()
            .map_err(|_| "SurrealDB queue writer lock poisoned".into())
    }

    pub fn enqueue_urls(&self, urls: Vec<String>) -> Result<Value, String> {
        self.enqueue_urls_with_workers(urls, WorkerAdmission::Unenrolled, false, false)
    }

    pub(crate) fn enqueue_worker_urls(&self, urls: Vec<String>) -> Result<Value, String> {
        self.enqueue_urls_with_workers(urls, WorkerAdmission::Direct, false, false)
    }

    pub(crate) fn enqueue_provider_urls(
        &self,
        urls: Vec<String>,
        service: &str,
        auth_required: bool,
    ) -> Result<Value, String> {
        self.enqueue_urls_with_workers(
            urls,
            WorkerAdmission::Provider(service),
            auth_required,
            false,
        )
    }

    pub(crate) fn enqueue_desktop_video_urls(&self, urls: Vec<String>) -> Result<Value, String> {
        self.enqueue_urls_with_workers(urls, WorkerAdmission::DesktopVideo, false, true)
    }

    /// Installed profiles only: Video Archiver downloads carrying the folder, preset and browser
    /// settings of the same SQLite request. A saved folder is bound to each worker ticket.
    pub(crate) fn enqueue_installed_video_urls(
        &self,
        urls: Vec<String>,
        settings: &SurrealInstalledSingleSettings,
        repairs: &ApprovedRepairs,
    ) -> Result<Value, String> {
        self.enqueue_urls_with_settings(
            urls, WorkerAdmission::DesktopVideo, false, true, Some((settings, repairs)), None,
        )
    }

    /// Installed profiles only: the library records the operator approved for missing-file
    /// repair, each with a fresh bounded probe of its media path. Runs before the queue lock, as
    /// the SQLite claim probes outside its writer transaction.
    pub(crate) fn installed_repair_observations(
        &self,
        paths: &AppPaths,
        approved_item_ids: &[String],
    ) -> Result<ApprovedRepairs, String> {
        let mut ids: Vec<&str> = approved_item_ids.iter().map(|id| id.trim()).filter(|id| !id.is_empty()).collect();
        ids.sort_unstable();
        ids.dedup();
        if ids.len() > MAX_URLS {
            return Err(format!("Approve at most {MAX_URLS} missing videos at once"));
        }
        let mut repairs = ApprovedRepairs::default();
        if ids.is_empty() {
            return Ok(repairs);
        }
        let result = self.query(
            "SELECT vv_id, media_path, file_status FROM $ids.map(|$id| type::record('library_item', $id))
                WHERE vv_id != NONE;",
            json!({"ids":ids}),
        )?;
        for row in rows(&result, 0)? {
            let (Some(id), Some(path)) = (string_field(row, "vv_id"), string_field(row, "media_path")) else {
                continue;
            };
            // An operator-deleted record is never a missing-file repair, as in SQLite.
            if matches!(string_field(row, "file_status"), Some("operator_deleted" | "delete_pending")) {
                continue;
            }
            repairs.observed.insert(id.to_owned(), (path.to_owned(), self.observe_media_path_fresh(paths, path)));
        }
        Ok(repairs)
    }

    pub(crate) fn enqueue_desktop_provider_urls(
        &self,
        urls: Vec<String>,
        service: &str,
        auth_required: bool,
    ) -> Result<Value, String> {
        self.enqueue_urls_with_workers(
            urls,
            WorkerAdmission::Provider(service),
            auth_required,
            true,
        )
    }

    fn enqueue_urls_with_workers(
        &self,
        urls: Vec<String>,
        admission: WorkerAdmission<'_>,
        auth_required: bool,
        desktop: bool,
    ) -> Result<Value, String> {
        self.enqueue_urls_with_settings(urls, admission, auth_required, desktop, None, None)
    }

    pub(crate) fn enqueue_book_video(
        &self, installed: Option<(&SurrealInstalledSingleSettings, &ApprovedRepairs)>,
        video: &crate::sourcebook_videos::VideoRequest,
    ) -> Result<Value, String> {
        self.enqueue_urls_with_settings(vec![video.url.clone()], WorkerAdmission::DesktopVideo,
            false, true, installed, Some(video))
    }

    fn enqueue_urls_with_settings(
        &self,
        urls: Vec<String>,
        admission: WorkerAdmission<'_>,
        auth_required: bool,
        desktop: bool,
        installed: Option<(&SurrealInstalledSingleSettings, &ApprovedRepairs)>,
        book_video: Option<&crate::sourcebook_videos::VideoRequest>,
    ) -> Result<Value, String> {
        if urls.is_empty() || urls.len() > MAX_URLS {
            return Err(format!("Provide 1-{MAX_URLS} URLs"));
        }
        let _writer = self.lock_queue_writer()?;
        let enroll_worker = !matches!(admission, WorkerAdmission::Unenrolled);
        let inputs: Vec<_> = urls.iter().map(|url| Input::parse(url)).collect();
        let valid: Vec<_> = inputs.iter().flatten().collect();
        let lookup = self.query(PREFLIGHT, json!({
            "targets": valid.iter().map(|input| format!("~{}", input.target)).collect::<Vec<_>>(),
            "identity_ids": valid.iter().map(|input| format!("~{}", identity_id(&input.source))).collect::<Vec<_>>(),
            "services": valid.iter().map(|input| input.source.service.as_str()).collect::<HashSet<_>>(),
            "media_ids": valid.iter().map(|input| format!("~{}", input.source.media_id)).collect::<Vec<_>>(),
            "urls": valid.iter().flat_map(|input| [&input.source.canonical_url, &input.url])
                .map(|url| format!("~{url}")).collect::<Vec<_>>()
        }))?;
        let jobs = keyed_rows(rows(&lookup, 2)?, "target_key");
        let identity_rows = rows(&lookup, 3)?;
        let identities: HashMap<_, _> = identity_rows
            .iter()
            .filter_map(|row| {
                Some((
                    format!(
                        "{}__{}",
                        string_field(row, "service")?,
                        string_field(row, "media_id")?
                    ),
                    row,
                ))
            })
            .collect();
        let excluded: HashSet<(&str, &str)> = rows(&lookup, 4)?.iter()
            .filter_map(|row| Some((string_field(row, "service")?, string_field(row, "media_id")?))).collect();
        let legacy_by_uri = keyed_rows(rows(&lookup, 5)?, "source_uri");
        let library_ids: Vec<_> = identity_rows
            .iter()
            .filter_map(|row| string_field(row, "library_item_id"))
            .collect();
        let item_rows = self.query(
            "SELECT vv_id, file_status, media_path FROM $ids.map(|$id| type::record('library_item', $id));",
            json!({"ids":library_ids}),
        )?;
        let items = keyed_rows(rows(&item_rows, 0)?, "vv_id");
        let mut seen = HashSet::new();
        let mut results = Vec::with_capacity(urls.len());
        let mut new_jobs = Vec::new();
        let mut reopens = Vec::new();
        let mut claims = Vec::new();
        let mut published_ids = Vec::new();
        // Installed profiles only: new jobs whose ticket binds a saved folder.
        let mut bound_tickets = Vec::new();
        let batch_id = Uuid::new_v4().to_string();
        let now = now_ms();

        for (input_index, input) in inputs.iter().enumerate() {
            let report = |status: &str, job_id: Option<&str>| json!({"input_index":input_index, "url":urls[input_index], "status":status, "job_id":job_id});
            let Some(input) = input else {
                results.push(report("invalid", None));
                continue;
            };
            if !admission.allows(input) {
                results.push(report("wrong_provider", None));
                continue;
            }
            if !seen.insert(&input.target) {
                results.push(report("duplicate_input", None));
                continue;
            }
            if excluded.contains(&(input.source.service.as_str(), input.source.media_id.as_str())) {
                results.push(report("playlist_excluded", None));
                continue;
            }
            let identity = identities.get(&identity_id(&input.source)).copied();
            let linked = identity
                .and_then(|row| string_field(row, "library_item_id"))
                .and_then(|id| items.get(id))
                .copied();
            let legacy = legacy_by_uri
                .get(input.source.canonical_url.as_str())
                .or_else(|| legacy_by_uri.get(input.url.as_str()))
                .copied();
            let saved = linked.or(legacy);
            if saved.is_some_and(|item| saved_status(item) == "operator_deleted") {
                results.push(report("operator_deleted", None));
                continue;
            }
            let previous = jobs.get(input.target.as_str()).copied();
            let active_job_id = previous
                .filter(|job| matches!(string_field(job, "status"), Some("queued" | "running")))
                .and_then(|job| string_field(job, "vv_id"));
            if let Some(job_id) = active_job_id {
                results.push(report("active", Some(job_id)));
                continue;
            }
            if let Some(job_id) = identity.and_then(|row| string_field(row, "active_job_id")) {
                if !previous.is_some_and(|job| job["vv_id"] == job_id) {
                    results.push(report("active", Some(job_id)));
                    continue;
                }
            }
            // Installed profiles only: an approved record whose file the probe found missing is
            // downloaded again and relinked, as SQLite does; any other saved record is skipped.
            let mut repair = None;
            if let Some(item) = saved {
                let decision = installed
                    .map(|(_, repairs)| repair_decision(repairs, input, item, linked.is_some()))
                    .transpose()?;
                match decision {
                    Some(Repair::Queue { item_id, media_path }) => repair = Some((item_id, media_path)),
                    Some(Repair::Present) => {
                        results.push(report("present", None));
                        continue;
                    }
                    Some(Repair::NotApproved) | None => {
                        results.push(report(saved_status(item), None));
                        continue;
                    }
                }
            }
            if enroll_worker {
                if let Some(job) = previous.filter(|job| existing_job_blocks_reopen(job, input, desktop, installed.is_some())) {
                    results.push(report("existing_job", string_field(job, "vv_id")));
                    continue;
                }
            }
            let new_id = previous.is_none().then(|| Uuid::new_v4().to_string());
            let (params, destination) = match installed {
                None => (input.params(auth_required), None),
                Some((settings, _)) => {
                    let (id, attempt) = match (previous, new_id.as_deref()) {
                        (Some(job), _) => (
                            string_field(job, "vv_id").ok_or("Download has no stable job ID")?,
                            job["attempt_no"].as_u64().and_then(|attempt| attempt.checked_add(1))
                                .ok_or("Invalid download attempt number")?,
                        ),
                        (None, id) => (id.ok_or("New download has no job ID")?, 1),
                    };
                    installed_download(settings, input, id, attempt)?
                }
            };
            let (job_id, disposition) = if let Some(job) = previous {
                if !matches!(
                    string_field(job, "status"),
                    Some("succeeded" | "failed" | "canceled")
                ) {
                    return Err("Copied download target has an unrecognized job state".into());
                }
                let mut change = reopen(job, &params, &json!(&batch_id), &input.track, now)?;
                if desktop {
                    change["worker_retry"] = json!(true);
                    change["enroll_worker"] = json!(true);
                    change["patch"]["media_retry_count"] = json!(0);
                }
                if let Some(digest) = &destination {
                    change["ticket_destination"] = json!(digest);
                }
                if installed.is_some() {
                    // The approval binds this attempt only; a later attempt without one is not a repair.
                    change["patch"]["missing_repair_item_id"] = json!(repair.as_ref().map(|(id, _)| id));
                    change["patch"]["trial_wait_until_ms"] = Value::Null;
                    if job["track"] != input.track {
                        // SQLite reopens the row under the new track; its worker ticket leaves the
                        // recurring dispatch queue with it.
                        change["ticket_standard"] = json!(true);
                    }
                }
                let id = change["job_id"]
                    .as_str()
                    .ok_or("Reopen is missing its job ID")?
                    .to_owned();
                reopens.push(change);
                (id, "reopened")
            } else {
                let id = new_id.ok_or("New download has no job ID")?;
                let mut job = input.new_job(&id, &batch_id, &params, now);
                if let Some((item_id, _)) = &repair {
                    job["missing_repair_item_id"] = json!(item_id);
                }
                new_jobs.push(job);
                if let Some(digest) = destination {
                    bound_tickets.push(json!({"job_id": id, "digest": digest}));
                }
                (id, "queued")
            };
            let mut claim = claim(&input.source, &job_id);
            claim["guard_retry"] = json!(desktop);
            if let Some((item_id, media_path)) = &repair {
                claim["repair_item_id"] = json!(item_id);
                claim["repair_media_path"] = json!(format!("~{media_path}"));
            }
            claims.push(claim);
            results.push(report(disposition, Some(&job_id)));
            published_ids.push(job_id);
        }
        let tickets = if enroll_worker {
            let bound: HashSet<_> = bound_tickets.iter().filter_map(|ticket| string_field(ticket, "job_id")).collect();
            new_jobs
                .iter()
                .filter_map(|job| string_field(job, "vv_id"))
                .filter(|id| !bound.contains(id))
                .map(str::to_owned)
                .collect()
        } else {
            Vec::new()
        };
        let attribution = book_video.zip(published_ids.first()).map(|(video, id)| video.attribution(id));
        self.save_queue_with_destinations(new_jobs, reopens, claims, tickets, bound_tickets, now, attribution)?;
        let jobs = self.jobs_by_ids(&published_ids)?;
        if jobs.len() != published_ids.len() {
            return Err("SurrealDB batch readback count does not match committed job IDs".into());
        }
        Ok(
            json!({"batch_id":batch_id, "requested":urls.len(), "queued":jobs.len(), "results":results, "jobs":jobs}),
        )
    }

    pub(crate) fn save_queue(
        &self,
        new_jobs: Vec<Value>,
        reopens: Vec<Value>,
        claims: Vec<Value>,
        tickets: Vec<String>,
        now: i64,
    ) -> Result<(), String> {
        self.save_queue_with_destinations(new_jobs, reopens, claims, tickets, Vec::new(), now, None)
    }

    /// `bound_tickets` (`{job_id, digest}`) are new installed-profile jobs whose ticket binds the
    /// saved folder in their parameters; every other new job gets a plain ticket from `tickets`.
    fn save_queue_with_destinations(
        &self,
        new_jobs: Vec<Value>,
        reopens: Vec<Value>,
        claims: Vec<Value>,
        tickets: Vec<String>,
        bound_tickets: Vec<Value>,
        now: i64,
        book_video: Option<Value>,
    ) -> Result<(), String> {
        if new_jobs.is_empty() && reopens.is_empty() && claims.is_empty() {
            return Ok(());
        }
        self.query(
            &crate::surreal_store_text::with_text(SAVE_QUEUE),
            json!({
                "new_jobs":new_jobs, "reopens":reopens, "claims":claims, "tickets":tickets,
                "bound_tickets":bound_tickets, "now":now, "book_video":book_video,
                "history_limit":crate::jobs::JOB_ATTEMPT_HISTORY_LIMIT
            }),
        )?;
        Ok(())
    }

    fn jobs_by_ids(&self, ids: &[String]) -> Result<Vec<Value>, String> {
        let result = self.query(
            "SELECT * FROM $ids.map(|$id| type::record('job',$id));",
            json!({"ids":ids}),
        )?;
        let jobs = keyed_rows(rows(&result, 0)?, "vv_id");
        Ok(ids
            .iter()
            .filter_map(|id| jobs.get(id.as_str()).map(|row| display_job(row)))
            .collect())
    }

    pub fn list_jobs(&self, limit: usize, offset: usize) -> Result<Value, String> {
        let result = self.query(
            "SELECT * FROM job ORDER BY created_at_ms DESC,vv_id DESC LIMIT $limit START $offset;",
            json!({"limit":limit.clamp(1, 200), "offset":offset.min(1_000_000)}),
        )?;
        Ok(Value::Array(
            rows(&result, 0)?.iter().map(display_job).collect(),
        ))
    }

    pub fn inspect_job(&self, job_id: &str) -> Result<Value, String> {
        if !valid_job_id(job_id) {
            return Err("Invalid job ID".into());
        }
        let result = self.query(
            "
            SELECT * FROM type::record('job',$id);
            SELECT * FROM job_attempt WHERE job_id=$id ORDER BY attempt_no DESC;
            SELECT job_id,attempt_no,ordinal FROM type::record('job_selected_download',$id);
        ",
            json!({"id":job_id}),
        )?;
        let job = rows(&result, 0)?.first().ok_or("Job not found")?;
        Ok(
            json!({"job":display_job(job), "attempts":rows(&result, 1)?, "priority":rows(&result, 2)?.first()}),
        )
    }

    pub fn priority(&self) -> Result<Value, String> {
        let result = self.query(PRIORITY, json!({}))?;
        let grants = rows(&result, 0)?;
        let now = now_ms();
        let eligible: Vec<_> = grants
            .iter()
            .filter(|row| {
                row["attempt_no"] == row["current_attempt"]
                    && row["status"] == "queued"
                    && row["job_type"] == "download_direct_url"
                    && matches!(
                        string_field(row, "track"),
                        Some("youtube_single" | "other_video")
                    )
                    && row["retry_at"]
                        .as_i64()
                        .is_none_or(|retry_at| retry_at <= now)
            })
            .collect();
        Ok(json!({"grants":grants, "eligible":eligible}))
    }

    pub fn set_priority(&self, ids: Vec<String>) -> Result<Value, String> {
        let _writer = self.lock_queue_writer()?;
        if ids.is_empty()
            || ids.len() > MAX_URLS
            || ids.iter().any(|id| !valid_job_id(id))
            || ids.iter().collect::<HashSet<_>>().len() != ids.len()
        {
            return Err("Provide distinct valid job IDs for a non-empty selection".into());
        }
        let jobs = self.jobs_by_ids(&ids)?;
        if jobs.len() != ids.len()
            || jobs
                .iter()
                .any(|job| !foreground_download(job) || job["status"] != "queued")
        {
            return Err("Priority selection requires exact queued foreground downloads".into());
        }
        let grants: Vec<_> = jobs.iter().enumerate().map(|(ordinal, job)| {
            json!({"id":job["vv_id"],"job_id":job["vv_id"],"attempt_no":job["attempt_no"],"ordinal":ordinal})
        }).collect();
        self.query(
            "
            BEGIN TRANSACTION;
            FOR $grant IN $grants {
                LET $current = type::record('job',$grant.job_id);
                IF $current.status != 'queued' OR $current.attempt_no != $grant.attempt_no {
                    THROW 'priority attempt changed before publication';
                };
            };
            DELETE job_selected_download RETURN NONE;
            INSERT INTO job_selected_download $grants RETURN NONE;
            UPSERT meta:jobs_queue_paused SET key='jobs_queue_paused',value='1' RETURN NONE;
            COMMIT TRANSACTION;
        ",
            json!({"grants":grants}),
        )?;
        self.priority()
    }

    pub fn retry(&self, job_id: &str) -> Result<Value, String> {
        self.retry_checked(job_id, None)
    }

    pub(crate) fn retry_checked(
        &self,
        job_id: &str,
        desktop: Option<DesktopRetry<'_>>,
    ) -> Result<Value, String> {
        let _writer = self.lock_queue_writer()?;
        let inspected = self.inspect_job(job_id)?;
        let job = &inspected["job"];
        if let Some(ref desktop) = desktop {
            if [
                "attempt_no",
                "status",
                "params_json",
                "type",
                "track",
                "lane",
                "target_key",
            ]
            .iter()
            .any(|field| job[*field] != desktop.expected[*field])
            {
                return Err("Retry attempt or context changed before admission".into());
            }
        }
        let track = desktop.as_ref().and_then(|desktop| desktop.track)
            .or(string_field(job, "track")).ok_or("Download track is absent")?;
        let discovery = job["type"] == crate::surreal_trial_providers::INSTAGRAM_DISCOVERY
            && track == "instagram_single";
        // A single Image Archiver request has no media identity of its own, like a discovery.
        let single_images = job["type"] == "download_image_batch" && track == "image_archive"
            && string_field(job, "lane") != Some("recurring")
            && crate::surreal_desktop_migrated_retry::image_source_id(job).is_none();
        let provider_download = job["type"] == "download_direct_url"
            && matches!(
                track,
                "instagram_single" | "instagram_recurring" | "tiktok_single" | "tiktok_recurring"
            );
        use crate::surreal_trial_providers::Provider;
        let refresh = [Provider::Instagram, Provider::Tiktok]
            .into_iter()
            .find(|provider| {
                job["type"] == provider.refresh_kind()
                    && track == format!("{}_recurring", provider.name())
            });
        let native_enrollment = desktop
            .as_ref()
            .is_some_and(|desktop| desktop.enroll_worker);
        let automatic = desktop.as_ref().and_then(|desktop| desktop.automatic);
        let requires_worker_ticket = refresh.is_some()
            || !native_enrollment && (discovery || single_images || provider_download || desktop.is_some());
        let recurring_youtube_download = desktop.as_ref()
            .is_some_and(|desktop| recurring_youtube_retry(job, desktop.allow_recurring));
        if !discovery && !single_images && !provider_download && refresh.is_none() && !foreground_download(job)
            && !recurring_youtube_download
        {
            return Err("Retry supports foreground downloads and enrolled provider jobs".into());
        }
        if requires_worker_ticket {
            let tickets = self.query(
                "SELECT job_id, attempt_no FROM type::record('trial_worker_ticket',$id);",
                json!({"id":job_id}),
            )?;
            if !rows(&tickets, 0)?.iter().any(|ticket| {
                ticket["job_id"] == job_id && ticket["attempt_no"] == job["attempt_no"]
            }) {
                return Err("Retry requires the current enrolled provider attempt".into());
            }
        }
        if matches!(string_field(job, "status"), Some("queued" | "running")) {
            return Ok(inspected);
        }
        let allowed_again = desktop.as_ref().is_some_and(|desktop| desktop.allowed_again);
        if !matches!(string_field(job, "status"), Some("failed" | "canceled"))
            && !(allowed_again && string_field(job, "status") == Some("succeeded"))
        {
            return Err("Trial retry requires a failed or canceled download".into());
        }
        let params =
            string_field(job, "params_json").ok_or("Download job parameters are absent")?;
        let decoded =
            serde_json::from_str::<Value>(params).map_err(|_| "Invalid download job parameters")?;
        let now = now_ms();
        let (ticket_destination, ticket_recurring) = desktop.as_ref().map_or((None, None), |desktop| {
            (desktop.ticket_destination.clone(), desktop.ticket_recurring.clone())
        });
        let ticket_rebind = desktop.as_ref().and_then(|desktop| desktop.ticket_rebind.clone());
        let updated = desktop
            .and_then(|desktop| desktop.updated_params)
            .unwrap_or(params);
        let mut patch = reopen(job, updated, &job["batch_id"], track, now)?;
        patch["worker_retry"] = json!(true);
        patch["enroll_worker"] = json!(native_enrollment);
        patch["requires_worker_ticket"] = json!(requires_worker_ticket);
        patch["ticket_rebind"] = json!(ticket_rebind);
        if native_enrollment {
            patch["ticket_destination"] = json!(ticket_destination);
            patch["ticket_recurring"] = json!(ticket_recurring);
        }
        patch["patch"]["media_retry_count"] = json!(0);
        if let Some(retries) = automatic {
            patch["patch"]["auto_retry_count"] = json!(retries);
            patch["behind_queued"] = json!(true);
        }
        if let Some(provider) = refresh {
            let source_id = string_field(&decoded, "subscription_id")
                .ok_or("Refresh has no subscription ID")?;
            patch["patch"]["trial_wait_until_ms"] = Value::Null;
            patch["patch"]["trial_failure_class"] = Value::Null;
            patch["refresh_retry"] = json!({
                "source_table": provider.table(),
                "source_id": source_id,
                "enrollment_id": format!("{}__{source_id}", provider.name())
            });
        }
        if discovery || single_images || refresh.is_some() {
            self.save_queue(Vec::new(), vec![patch], Vec::new(), Vec::new(), now)?;
            return self.inspect_job(job_id);
        }
        let source = string_field(&decoded, "canonical_source_url")
            .or_else(|| string_field(&decoded, "url"))
            .and_then(canonical_media_source)
            .ok_or("Download source has no canonical identity")?;
        let result = self.query(
            "
            SELECT media_id FROM playlist_exclusion WHERE service=$service AND media_id=string::slice($media_id, 1)
                AND (restored_at_ms=NULL OR restored_at_ms=NONE) LIMIT 1;
            SELECT * FROM type::record('media_source_identity',string::slice($id, 1));
        ",
            json!({"service":source.service,"media_id":format!("~{}", source.media_id),"id":format!("~{}", identity_id(&source))}),
        )?;
        if !rows(&result, 0)?.is_empty() {
            return Err("Playlist exclusion is active. Use Restore and redownload.".into());
        }
        if let Some(identity) = rows(&result, 1)?.first() {
            let owner = string_field(identity, "active_job_id").filter(|owner| *owner != job_id);
            if string_field(identity, "library_item_id").is_some() || self.job_is_active(owner)? {
                return Err(
                    "Download source already has a library record or another active owner".into(),
                );
            }
        }
        let mut claim = claim(&source, job_id);
        claim["guard_retry"] = json!(true);
        self.save_queue(Vec::new(), vec![patch], vec![claim], Vec::new(), now)?;
        self.inspect_job(job_id)
    }

    /// Whether a job that is recorded as the owner of a source still waits or runs. A job that
    /// ended without releasing it owns nothing.
    fn job_is_active(&self, id: Option<&str>) -> Result<bool, String> {
        let Some(id) = id else { return Ok(false) };
        let (bound, uuid) = crate::surreal_desktop_jobs::exact_id_binding(id);
        let rows = self.query(
            "LET $key = IF $uuid { $bound } ELSE { string::slice($bound, 1) };
             RETURN (type::record('job', $key).status ?? '') IN ['queued', 'running'];",
            json!({"bound":bound,"uuid":uuid}),
        )?;
        Ok(rows.last() == Some(&Value::Bool(true)))
    }

    pub fn claim_for_trial(&self, job_id: &str) -> Result<Value, String> {
        let _writer = self.lock_queue_writer()?;
        let inspected = self.inspect_job(job_id)?;
        let job = &inspected["job"];
        if !foreground_download(job) || job["status"] != "queued" {
            return Err("Trial claim requires a queued foreground download".into());
        }
        let result = self.query("
            UPDATE type::record('job',$id) SET status='running',started_at_ms=$now,finished_at_ms=NULL
                WHERE status='queued' AND attempt_no=$attempt_no
                    AND (media_retry_not_before_ms=NULL OR media_retry_not_before_ms=NONE OR media_retry_not_before_ms <= $now)
                RETURN AFTER;
        ", json!({"id":job_id,"attempt_no":job["attempt_no"],"now":now_ms()}))?;
        if rows(&result, 0)?.len() != 1 {
            return Err("Trial claim could not reserve the exact current attempt".into());
        }
        self.inspect_job(job_id)
    }

    pub fn recover(&self) -> Result<Value, String> {
        let _writer = self.lock_queue_writer()?;
        let result = self.query("
            BEGIN TRANSACTION;
            UPDATE job SET status='failed',started_at_ms=NULL,finished_at_ms=$now,
                error='interrupted by app shutdown'
                WHERE status='running' AND (track='localization' OR type IN [
                    'asr_local','translate_local','diarize_local_v1','dub_voice_preserving_v1',
                    'experimental_voice_backend_render_v1','tts_preview_pyttsx3_v1','tts_neural_local_v1',
                    'mix_dub_preview_v1','mux_dub_preview_v1','separate_audio_spleeter','separate_audio_demucs_v1',
                    'clean_vocals_v1','qc_report_v1','export_pack_v1','install_phase2_packs_v1'
                ]) RETURN AFTER;
            UPDATE job SET status='queued',started_at_ms=NULL,finished_at_ms=NULL,
                error=IF string::starts_with(error ?? '', '[media-retry:') { error } ELSE { NULL }
                WHERE status='running' RETURN AFTER;
            COMMIT TRANSACTION;
        ", json!({"now":now_ms()}))?;
        Ok(json!({"failed":rows(&result, 1)?.len(),"requeued":rows(&result, 2)?.len()}))
    }
}
