use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::jobs::{
    authorize_desktop_download_retry, remove_job_cookie_secret, surreal_installed_profile, surreal_youtube_saved_auth,
    SurrealYoutubeJobCookies,
    youtube_selected_auth_fingerprint, JobQueueControlState, JobRow, SelectedDownloadStartReceipt,
};
use crate::paths::AppPaths;
use crate::surreal_copy_destination::CopiedDestination;
use crate::surreal_parity_runtime_settings::{installed_job_cookie_file, JobCookieFile};
use crate::surreal_desktop_migrated_retry::{image_source_id, is_migrated_download, migrated_download, refusal};
use crate::surreal_desktop_restore_retry::RestoreState;
use crate::surreal_trial_jobs::DesktopRetry;
use crate::{surreal_trial::SurrealTrial, youtube_protection};

use super::queue_admission::{installed_retry_ticket, legacy_youtube_source, CopiedRecurring};
use super::{decode_job, exact_id_binding, now_ms};

/// A subscription download that needs a sign-in which is not saved now.
pub(crate) const NEEDS_YOUTUBE_SIGN_IN: &str =
    "This download needs a YouTube sign-in. Connect YouTube in Options; then it is tried again.";

const SELECTED_DOWNLOADS: &str = r#"
BEGIN TRANSACTION;
FOR $grant IN $selected {
    LET $key = IF $grant.uuid_reference { $grant.bound } ELSE { string::slice($grant.bound, 1) };
    LET $job = type::record('job', $key);
    LET $ticket = type::record('trial_worker_ticket', $key);
    IF $job.status != 'queued' OR $job.type != 'download_direct_url'
        OR $job.track NOT IN ['youtube_single', 'other_video']
        OR $job.attempt_no != $grant.attempt_no OR $job.params_json != $grant.params_json {
        THROW 'Selected job attempt or context changed before admission';
    };
    IF $ticket.job_id != $key OR $ticket.attempt_no != $grant.attempt_no {
        THROW 'A selected attempt is held until its native worker settings can be resumed';
    };
};
DELETE job_selected_download RETURN NONE;
FOR $grant IN $selected {
    LET $key = IF $grant.uuid_reference { $grant.bound } ELSE { string::slice($grant.bound, 1) };
    CREATE type::record('job_selected_download', $key)
        SET job_id = $key, attempt_no = $grant.attempt_no, ordinal = $grant.ordinal RETURN NONE;
};
UPSERT meta:jobs_queue_paused SET key = 'jobs_queue_paused', value = $paused RETURN NONE;
UPSERT meta:surreal_desktop_dispatch_allowed
    SET key = 'surreal_desktop_dispatch_allowed', value = '1' RETURN NONE;
IF $paused = '0' {
    UPSERT meta:jobs_recurring_paused SET key = 'jobs_recurring_paused', value = '0' RETURN NONE;
};
LET $scope_fingerprint = string::slice($auth_bound, 1);
LET $epoch = string::slice($epoch_bound, 1);
-- A running cooldown belongs to the scope in every runtime epoch, as in `fn::vv_provider_policy`.
LET $rows = IF $youtube {
    SELECT id, mode, version ?? 1 AS version, entered_at_ms, last_evidence_at_ms, next_eligible_probe_at_ms,
            next_eligible_probe_at_ms ?? ((last_evidence_at_ms ?? entered_at_ms ?? 0) + 3600000) AS due
        FROM downloader_policy_state WHERE provider = 'youtube' AND operation = $operation
        AND auth_fingerprint = $scope_fingerprint
} ELSE { [] };
LET $policies = SELECT * FROM $rows WHERE mode = 'cooldown' ORDER BY due DESC LIMIT 1;
LET $policy = $policies[0];
LET $held = $policy.mode = 'cooldown';
LET $earliest = IF $held {
    math::max([$now, ($policy.last_evidence_at_ms ?? $policy.entered_at_ms ?? $now) + 300000])
} ELSE { NONE };
LET $reschedule = $held AND $policy.due > $earliest;
IF $reschedule {
    UPDATE $rows.filter(|$row| $row.mode = 'cooldown' AND $row.due > $earliest).map(|$row| $row.id)
        SET next_eligible_probe_at_ms = $earliest, version = math::max($rows.map(|$row| $row.version)) + 1 RETURN NONE;
    CREATE type::record('downloader_policy_transition', $transition)
        SET vv_id = $transition, provider = 'youtube', operation = $operation,
            auth_fingerprint = $scope_fingerprint, runtime_epoch = $epoch, before_mode = 'cooldown',
            after_mode = 'cooldown', reason = 'operator_controlled_probe', evidence_ids_json = '[]',
            occurred_at_ms = $now RETURN NONE;
};
RETURN { held: $held, next: IF $reschedule { $earliest } ELSE { $policy.due } };
COMMIT TRANSACTION;
"#;

const CANCEL_JOB: &str = r#"
BEGIN TRANSACTION;
LET $id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
LET $record = type::record('job', $id);
LET $updated = UPDATE $record SET status = 'canceled', finished_at_ms = $now, trial_claim_nonce = NULL
    WHERE status IN ['queued', 'running'] RETURN AFTER;
IF array::len($updated) = 1 {
    LET $job = $updated[0];
    DELETE type::record('job_selected_download', $id) RETURN NONE;
    IF $job.type = 'import_local' AND $job.batch_id != NONE AND $job.batch_id != NULL
        AND string::trim(<string>$job.batch_id) != '' {
        UPDATE job SET status = 'canceled', finished_at_ms = $now, trial_claim_nonce = NULL
            WHERE batch_id = $job.batch_id AND id != $record AND status IN ['queued', 'running'] RETURN NONE;
    };
    LET $children = IF $job.type IN ['youtube_subscription_refresh_v1', 'instagram_subscription_refresh_v1', 'tiktok_subscription_refresh_v1'] {
        UPDATE job SET status = 'canceled', finished_at_ms = $now, trial_claim_nonce = NULL,
            error = '[index-parent-stopped] Source indexing stopped before publication completed'
            WHERE batch_id = $id AND type = 'download_direct_url' AND status = 'queued' RETURN AFTER
    } ELSE { [] };
    LET $canceled_ids = array::concat([$id], $children.vv_id);
    UPDATE media_source_identity SET active_job_id = NULL,
        repair_state = IF library_item_id = NONE OR library_item_id = NULL { 'ready' } ELSE { 'source_failed' },
        updated_at_ms = $now WHERE active_job_id IN $canceled_ids RETURN NONE;
    UPDATE library_item SET file_redownload_authorized_job_id = NULL
        WHERE file_redownload_authorized_job_id IN $canceled_ids
            AND file_status IN ['operator_deleted', 'delete_pending'] RETURN NONE;
};
RETURN { canceled: array::len($updated) = 1, batch: $updated[0].batch_id ?? NONE };
COMMIT TRANSACTION;
"#;

#[derive(Deserialize)]
struct SelectionPolicyReceipt {
    held: bool,
    next: Option<i64>,
}

impl SurrealTrial {
    pub fn desktop_queue_control(&self) -> Result<JobQueueControlState, String> {
        let paused = self.desktop_pause_state("jobs_queue_paused")?;
        Ok(JobQueueControlState { paused })
    }

    pub fn desktop_recurring_paused(&self) -> Result<bool, String> {
        self.desktop_pause_state("jobs_recurring_paused")
    }

    fn desktop_pause_state(&self, key: &str) -> Result<bool, String> {
        let rows = self.query(
            "SELECT VALUE value FROM ONLY type::record('meta', $key);",
            json!({"key": key}),
        )?;
        let value = rows
            .first()
            .ok_or("SurrealDB did not return queue pause state")?;
        let paused = if value.is_null() {
            false
        } else {
            let value = value
                .as_str()
                .ok_or("Invalid stored queue pause state")?
                .trim();
            value == "1" || value.eq_ignore_ascii_case("true")
        };
        Ok(paused)
    }

    pub fn desktop_set_queue_paused(&self, paused: bool) -> Result<JobQueueControlState, String> {
        let _guard = self
            .writes
            .lock()
            .map_err(|_| "SurrealDB queue writer is unavailable")?;
        self.query(
            "BEGIN TRANSACTION; DELETE job_selected_download RETURN NONE;
             UPSERT meta:jobs_queue_paused SET key = 'jobs_queue_paused', value = $value RETURN NONE;
             UPSERT meta:surreal_desktop_dispatch_allowed
                SET key = 'surreal_desktop_dispatch_allowed', value = $allowed RETURN NONE;
             COMMIT TRANSACTION;",
            json!({
                "value": if paused { "1" } else { "0" },
                "allowed": if paused { "0" } else { "1" }
            }),
        )?;
        Ok(JobQueueControlState { paused })
    }

    pub fn desktop_set_recurring_paused(&self, paused: bool) -> Result<bool, String> {
        let _guard = self
            .writes
            .lock()
            .map_err(|_| "SurrealDB queue writer is unavailable")?;
        self.query(
            "UPSERT meta:jobs_recurring_paused SET key = 'jobs_recurring_paused', value = $value RETURN NONE;",
            json!({"value": if paused { "1" } else { "0" }}),
        )?;
        Ok(paused)
    }

    pub fn desktop_jobs_progress_many(&self, ids: &[String]) -> Result<Vec<JobRow>, String> {
        let ids = ids
            .iter()
            .map(|id| id.trim())
            .filter(|id| !id.is_empty())
            .take(500)
            .collect::<HashSet<_>>();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut jobs = self.desktop_jobs_by_exact_ids(ids.into_iter())?;
        jobs.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(jobs)
    }

    pub fn desktop_start_selected_downloads(
        &self,
        paths: &AppPaths,
        ids: &[String],
        mode: &str,
    ) -> Result<SelectedDownloadStartReceipt, String> {
        if !matches!(mode, "only" | "continue_all") || ids.is_empty() || ids.len() > 1500 {
            return Err("select 1-1500 jobs and mode only or continue_all".into());
        }
        let mut seen = HashSet::new();
        if ids
            .iter()
            .any(|id| id.trim().is_empty() || !seen.insert(id))
        {
            return Err("selection contains blank or duplicate IDs".into());
        }
        let jobs = self
            .desktop_jobs_by_exact_ids(ids.iter().map(String::as_str))?
            .into_iter()
            .map(|job| (job.id.clone(), job))
            .collect::<HashMap<_, _>>();
        let mut selected = Vec::with_capacity(ids.len());
        let mut auth_fingerprint = None;
        for (ordinal, id) in ids.iter().enumerate() {
            let job = jobs
                .get(id)
                .filter(|job| is_queued_foreground(job))
                .ok_or_else(|| format!("selected job is not queued: {id}"))?;
            if let Some(fingerprint) =
                youtube_selected_auth_fingerprint(paths, id, &job.params_json)
                    .map_err(|error| error.to_string())?
            {
                if auth_fingerprint
                    .as_ref()
                    .is_some_and(|existing| existing != &fingerprint)
                {
                    return Err(
                        "selected jobs require one shared YouTube authentication context".into(),
                    );
                }
                auth_fingerprint = Some(fingerprint);
            }
            let (bound, uuid_reference) = exact_id_binding(id);
            selected.push(json!({"bound": bound, "uuid_reference": uuid_reference,
                "attempt_no": job.attempt_no, "ordinal": ordinal, "params_json": job.params_json}));
        }
        let paused = mode == "only";
        let epoch = auth_fingerprint
            .as_ref()
            .map(|_| youtube_protection::runtime_epoch_for_paths(paths))
            .unwrap_or_default();
        let youtube = auth_fingerprint.is_some();
        let _guard = self
            .writes
            .lock()
            .map_err(|_| "SurrealDB queue writer is unavailable")?;
        let result = self.query(SELECTED_DOWNLOADS, json!({
            "selected": selected, "paused": if paused { "1" } else { "0" }, "youtube": youtube,
            "auth_bound": format!("~{}", auth_fingerprint.unwrap_or_default()), "epoch_bound": format!("~{epoch}"),
            "operation": youtube_protection::POLICY_STATE_OPERATION,
            "transition": Uuid::new_v4().to_string(), "now": now_ms()
        }))?;
        let receipt = result
            .into_iter()
            .find(|value| value.get("held").is_some())
            .ok_or("SurrealDB did not return selected download policy state")?;
        let receipt: SelectionPolicyReceipt = serde_json::from_value(receipt)
            .map_err(|error| format!("Invalid selected download policy state: {error}"))?;
        Ok(SelectedDownloadStartReceipt {
            mode: mode.into(),
            job_ids: ids.to_vec(),
            paused,
            rest_paused: paused,
            held: receipt.held,
            hold_reason: receipt.held.then(|| "adaptive_youtube_cooldown".into()),
            next_eligible_at_ms: receipt.next,
        })
    }

    pub fn desktop_cancel_job(&self, paths: &AppPaths, id: &str) -> Result<(), String> {
        let id = id.trim();
        if id.is_empty() {
            return Err("missing required key jobId".into());
        }
        let (bound, uuid_reference) = exact_id_binding(id);
        let result = {
            let _guard = self
                .writes
                .lock()
                .map_err(|_| "SurrealDB queue writer is unavailable")?;
            self.query(
                CANCEL_JOB,
                json!({"bound": bound, "uuid_reference": uuid_reference, "now": now_ms()}),
            )?
        };
        // SQLite `cancel_job`: once the job is canceled, its own cookie file is removed. Only a
        // regular file in this profile's job-secret folder is ever a candidate.
        let receipt = result.iter().find(|value| value.get("canceled").is_some()).cloned().unwrap_or(Value::Null);
        if receipt["canceled"] == true {
            if installed_job_cookie_file(paths, id) == JobCookieFile::Present {
                remove_job_cookie_secret(paths, id);
            }
            // A canceled refresh, or a canceled download of one, may leave its shared sign-in unused.
            let batch = receipt["batch"].as_str();
            crate::surreal_parity_runtime_settings::clear_unused_refresh_cookies(
                self, paths, std::iter::once(id).chain(batch),
            );
        }
        Ok(())
    }

    /// A download that can never be reopened as it is stored says why: in the answer, and on the job.
    pub fn desktop_retry_job(&self, paths: &AppPaths, id: &str) -> Result<JobRow, String> {
        self.retry_job(paths, id, None, false).inspect_err(|_| {
            let stored = self.inspect_job(id.trim()).and_then(|inspected| self.migrated_refusal(paths, &inspected["job"]));
            if let Ok(Some(code)) = stored {
                if let Err(error) = self.end_auto_retry(id.trim(), code) {
                    eprintln!("The reason of {id} could not be stored: {error}");
                }
            }
        })
    }

    /// The same reopen without the operator: never a missing-file repair, and behind the videos
    /// that are already queued. Only a job that still failed is reopened.
    pub(crate) fn desktop_auto_retry_job(&self, paths: &AppPaths, id: &str, retries: i64) -> Result<(), String> {
        let job = self.retry_job(paths, id, Some(retries), false)?;
        if job.status != crate::jobs::JobStatus::Queued {
            return Err("The job was not queued by the automatic retry".into());
        }
        Ok(())
    }

    /// The ended job of media the operator allowed again: reopened like a retry, also one that
    /// succeeded before its record was removed.
    pub(crate) fn desktop_reopen_allowed_again(&self, paths: &AppPaths, id: &str) -> Result<JobRow, String> {
        self.retry_job(paths, id, None, true)
    }

    fn retry_job(&self, paths: &AppPaths, id: &str, automatic: Option<i64>, allowed_again: bool) -> Result<JobRow, String> {
        let id = id.trim();
        let inspected = self.inspect_job(id)?;
        let expected = &inspected["job"];
        let terminal_download = expected["type"] == "download_direct_url"
            && (matches!(expected["status"].as_str(), Some("failed" | "canceled"))
                || allowed_again && expected["status"] == "succeeded");
        if automatic.is_some() && expected["status"] != "failed" {
            return Err("Only a failed download is tried again automatically".into());
        }
        if matches!(expected["status"].as_str(), Some("failed" | "canceled")) && expected["type"] == "download_image_batch"
            && image_source_id(expected).is_some()
        {
            return Err("This check is not repeated by itself: what it did not save is tried again with the next check of its source.".into());
        }
        // A failed restore is asked for again, and is an ordinary download once the operator has
        // allowed the video again.
        let mut lifted = None;
        if terminal_download {
            if let Some(job) = self.retry_restore(paths, expected, automatic)? {
                return Ok(job);
            }
            let saved: Value = expected["params_json"].as_str().and_then(|raw| serde_json::from_str(raw).ok()).unwrap_or(Value::Null);
            if self.restore_state(id, &saved)? == Some(RestoreState::Lifted) {
                let mut saved = saved;
                saved.as_object_mut().map(|saved| saved.remove("playlist_restore_event_id"));
                lifted = Some(saved.to_string());
            }
        }
        let migrated_images = expected["type"] == "download_image_batch" && !expected["vv_sqlite_rowid"].is_null()
            && matches!(expected["status"].as_str(), Some("failed" | "canceled"));
        // Installed profiles only: as SQLite `retry_job` claims the source with `allow_missing`,
        // a download whose library file is missing is retried as a repair of that record. The
        // file is probed here, before any queue lock.
        let repair = if terminal_download && automatic.is_none() && surreal_installed_profile(paths) {
            self.desktop_retry_repair_target(paths, expected)?
        } else {
            None
        };
        let mut preserve_copied_destination = false;
        // Installed profiles only: the retried parameters and the ticket that binds them.
        let mut installed_retry: Option<(String, Option<String>, Option<Value>)> = None;
        let mut migrated_track = None;
        let ticket_rebind = if terminal_download { self.recurring_rebind(paths, expected)? } else { None };
        let enroll_worker = if terminal_download || migrated_images {
            match self.desktop_worker_ticket(id)? {
                Some((attempt, digest)) if expected["attempt_no"] == attempt => {
                    if let Some(digest) = digest {
                        let params = expected["params_json"].as_str().ok_or("Download job parameters are absent")?;
                        let attempt = i64::try_from(attempt).map_err(|_| "Invalid copied download attempt")?;
                        CopiedDestination::bind(id, attempt, params, &digest)?;
                        preserve_copied_destination = true;
                    }
                    false
                }
                Some(_) => return Err(
                    "Retry is held because its native worker ticket belongs to a different attempt"
                        .into(),
                ),
                None => {
                    if expected["vv_sqlite_rowid"].is_null() {
                        return Err(
                            "Retry is held because this job has no native worker ticket".into()
                        );
                    }
                    if surreal_installed_profile(paths) && is_migrated_download(expected) {
                        let download = migrated_download(paths, expected).map_err(refusal)?;
                        installed_retry = Some((self.migrated_download_params(paths, &download)?, None, None));
                        migrated_track = Some(download.track);
                    } else if surreal_installed_profile(paths) {
                        // Same rule as the SQLite desktop: a failed or canceled download is
                        // reopened with its saved folder and sign-in settings, single or
                        // recurring. The ticket binds the attempt and parameters being published.
                        let params = lifted.as_deref().or(expected["params_json"].as_str()).ok_or("Download job parameters are absent")?;
                        let updated = authorize_desktop_download_retry(paths, params)
                            .map_err(|error| error.to_string())?;
                        let attempt = expected["attempt_no"].as_u64().and_then(|attempt| attempt.checked_add(1))
                            .ok_or("Invalid download attempt number")?;
                        let mut next = expected.clone();
                        next["attempt_no"] = json!(attempt);
                        next["params_json"] = json!(updated);
                        let (destination, recurring) = installed_retry_ticket(paths, &next).map_err(|reason| match reason {
                            "explicit_output" => "Retry is held because the saved output location is not an absolute folder",
                            "job_authentication" => "Retry is held because this job's own saved cookie cannot be read safely",
                            "missing_exact_identity" => "Retry is held because the job does not match its canonical media identity",
                            "unsupported_url" => "Retry is held because the saved URL is unsupported by the native worker",
                            "refresh_parent_invalid" => "Retry is held because this subscription download has no source refresh",
                            _ => "Retry is held because the saved job settings are unsupported by the native worker",
                        })?;
                        let recurring = recurring.map(serde_json::to_value).transpose()
                            .map_err(|_| "Invalid recurring download ticket")?;
                        installed_retry = Some((updated, destination, recurring));
                    } else {
                        legacy_youtube_source(paths, expected).map_err(|reason| match reason {
                            "explicit_output" => "Retry is held because this job has a saved output location",
                            "job_authentication" => "Retry is held because this job has saved browser or per-job authentication",
                            "missing_exact_identity" => "Retry is held because the job does not match its canonical media identity",
                            "unsupported_url" => "Retry is held because the saved URL is unsupported by the native worker",
                            _ => "Retry is held because the saved job settings are unsupported by the native worker",
                        })?;
                    }
                    true
                }
            }
        } else {
            false
        };
        let (ticket_destination, ticket_recurring) = match &installed_retry {
            Some((_, destination, recurring)) => (destination.clone(), recurring.clone()),
            None => (None, None),
        };
        let params = if let Some((updated, _, _)) = installed_retry {
            Some(updated)
        } else if terminal_download {
            let params = lifted.as_deref().or(expected["params_json"].as_str())
                .ok_or("Download job parameters are absent")?;
            let updated = authorize_desktop_download_retry(paths, params)
                .map_err(|error| error.to_string())?;
            Some(if preserve_copied_destination { params.to_owned() } else { updated })
        } else {
            None
        };
        let retry = DesktopRetry {
            expected,
            updated_params: params.as_deref(),
            enroll_worker,
            allow_recurring: surreal_installed_profile(paths),
            ticket_destination,
            ticket_recurring,
            automatic,
            track: migrated_track.as_deref(),
            ticket_rebind,
            allowed_again,
        };
        let mut updated = match &repair {
            Some((item_id, media_path)) => self.desktop_retry_missing_file_repair(id, retry, item_id, media_path)?,
            None => self.retry_checked(id, Some(retry))?,
        };
        let mut job = decode_job(updated["job"].take())?;
        self.desktop_hydrate_job_titles(std::slice::from_mut(&mut job))?;
        Ok(job)
    }

    /// Installed profiles: what a reopened subscription download of this build runs on when the
    /// check that queued it, or the sign-in copy it took from it, is gone: its own session needs.
    /// `None` when its ticket can stay as it is.
    fn recurring_rebind(&self, paths: &AppPaths, job: &Value) -> Result<Option<Value>, String> {
        if !surreal_installed_profile(paths) { return Ok(None); }
        let id = job["vv_id"].as_str().ok_or("Download has no stable job ID")?;
        let (bound, uuid_reference) = exact_id_binding(id);
        let rows = self.query(
            "LET $key = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
             LET $recurring = type::record('trial_worker_ticket', $key).copied_recurring ?? NULL;
             LET $parent = IF $recurring = NULL { NONE } ELSE { type::record('job', $recurring.parent_id) };
             RETURN { recurring: $recurring, parent_status: $parent.status ?? NULL, parent_attempt: $parent.attempt_no ?? NULL };",
            json!({"bound":bound,"uuid_reference":uuid_reference}),
        )?;
        let ticket = rows.last().ok_or("Missing recurring download ticket")?;
        if !ticket["recurring"].is_object() { return Ok(None); }
        let mut recurring: CopiedRecurring = serde_json::from_value(ticket["recurring"].clone())
            .map_err(|_| "Invalid copied recurring download ticket")?;
        let auth = surreal_youtube_saved_auth(paths).map_err(|error| crate::jobs::redact_auth_credential_locators(&error.to_string()))?;
        let params: Value = job["params_json"].as_str().and_then(|raw| serde_json::from_str(raw).ok()).unwrap_or(Value::Null);
        let mut rebound = false;
        if let Some(credential) = &recurring.inherited_refresh_credential {
            let copy = SurrealYoutubeJobCookies::open(paths).ok().flatten()
                .and_then(|copies| copies.read_refresh(&recurring.parent_id, credential).ok().flatten());
            if ticket["parent_status"] == "succeeded" && ticket["parent_attempt"].as_i64() == Some(credential.parent_attempt)
                && (copy.is_some() || auth.cookie.is_some())
            {
                return Ok(None);
            }
            recurring.inherited_refresh_credential = None;
            rebound = true;
        }
        if recurring.requires_session {
            let session = auth.cookie.is_some() && !auth.browser_required
                || auth.browser_for(params["use_browser_cookies"] == true, params["browser_cookie_source"].as_str()).is_ok_and(|browser| browser.is_some())
                || crate::surreal_parity_runtime_settings::installed_job_sign_in(paths, id, &params).is_some();
            if !session { return Err(NEEDS_YOUTUBE_SIGN_IN.into()); }
        }
        Ok(rebound.then(|| json!(recurring)))
    }

    pub(crate) fn desktop_jobs_by_exact_ids<'a>(
        &self,
        ids: impl Iterator<Item = &'a str>,
    ) -> Result<Vec<JobRow>, String> {
        let ids = ids.collect::<Vec<_>>();
        let bound_ids = ids
            .iter()
            .map(|id| {
                let (bound, uuid_reference) = exact_id_binding(id);
                json!({"bound": bound, "uuid_reference": uuid_reference})
            })
            .collect::<Vec<_>>();
        let jobs = self.desktop_job_rows(
            "FROM $ids.map(|$row| type::record('job', IF $row.uuid_reference { $row.bound }
                ELSE { string::slice($row.bound, 1) }));",
            json!({"ids": bound_ids}),
        )?;
        let mut jobs = jobs
            .into_iter()
            .map(|job| (job.id.clone(), job))
            .collect::<HashMap<_, _>>();
        Ok(ids.into_iter().filter_map(|id| jobs.remove(id)).collect())
    }
}

fn is_queued_foreground(job: &JobRow) -> bool {
    job.status == crate::jobs::JobStatus::Queued
        && job.job_type == "download_direct_url"
        && matches!(job.track.as_str(), "youtube_single" | "other_video")
        && serde_json::from_str::<Value>(&job.params_json)
            .is_ok_and(|params| params["subscription_id"].is_null())
}
