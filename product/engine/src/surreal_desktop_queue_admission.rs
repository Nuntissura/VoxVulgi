use std::{collections::BTreeMap, fs, io::ErrorKind};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    job_target_migration::download_target_key,
    jobs::{surreal_installed_profile, surreal_youtube_saved_auth, surreal_youtube_saved_session,
        validate_surreal_desktop_youtube_params},
    library::{canonical_media_source, CanonicalMediaSource},
    paths::AppPaths,
    surreal_copy_destination::copied_destination_binding,
    surreal_parity_runtime_settings::{installed_job_cookie_file, JobCookieFile},
    surreal_trial::SurrealTrial,
    surreal_trial_providers::Provider,
    surreal_trial_work_store::result_rows,
};

use super::exact_id_binding;

const LIBRARY_LOOKUP_SIZE: usize = 32;
const PAGE_SIZE: usize = 4 * LIBRARY_LOOKUP_SIZE;
const YOUTUBE_PENDING: &str =
    "status = 'queued' AND track IN ['youtube_single', 'youtube_recurring'] AND type = 'download_direct_url'
        AND vv_sqlite_rowid != NONE";

const ENROLL: &str = r#"
BEGIN TRANSACTION;
LET $media_ids = $jobs.map(|$entry| string::slice($entry.media_id, 1));
LET $saved_0 = SELECT VALUE source_uri FROM library_item WITH INDEX idx_vv_library_uri WHERE source_uri IN $urls_0;
LET $saved_1 = SELECT VALUE source_uri FROM library_item WITH INDEX idx_vv_library_uri WHERE source_uri IN $urls_1;
LET $saved_2 = SELECT VALUE source_uri FROM library_item WITH INDEX idx_vv_library_uri WHERE source_uri IN $urls_2;
LET $saved_3 = SELECT VALUE source_uri FROM library_item WITH INDEX idx_vv_library_uri WHERE source_uri IN $urls_3;
LET $saved = array::flatten([$saved_0,$saved_1,$saved_2,$saved_3]);
LET $excluded = SELECT VALUE media_id FROM playlist_exclusion WITH INDEX idx_vv_playlist_exclusion WHERE service = 'youtube'
    AND media_id IN $media_ids AND (restored_at_ms = NONE OR restored_at_ms = NULL);
LET $ids = $jobs.map(|$entry| $entry.job_id);
LET $original_rows = SELECT <string>record::id(id) AS key,status,type,track,lane,attempt_no,params_json,target_key,created_at_ms,batch_id
    FROM $ids.map(|$id| type::record('job',$id));
LET $originals = object::from_entries($original_rows.map(|$row| [$row.key,$row]));
LET $ticket_rows = SELECT <string>record::id(id) AS key,id,job_id,attempt_no,copied_destination_sha256,copied_recurring
    FROM $ids.map(|$id| type::record('trial_worker_ticket',$id));
LET $tickets = object::from_entries($ticket_rows.map(|$row| [$row.key,$row]));
LET $unticketed = $jobs.filter(|$entry| {
    LET $id = <string>$entry.job_id;
    RETURN $tickets[$id].id = NONE;
});
LET $identity_ids = $unticketed.map(|$entry| string::slice($entry.media_id, 1));
LET $identity_rows = SELECT <string>record::id(id) AS key,active_job_id,service,media_id,canonical_url,library_item_id
    FROM $identity_ids.map(|$id| type::record('media_source_identity',string::concat('youtube__',$id)));
LET $identities = object::from_entries($identity_rows.map(|$row| [$row.key,$row]));
LET $refresh_ids = array::distinct($jobs.map(|$entry| $entry.copied_recurring.parent_id)
    .filter(|$value| $value != NONE AND $value != NULL));
LET $refresh_rows = SELECT <string>record::id(id) AS key,type,status
    FROM $refresh_ids.map(|$id| type::record('job',$id));
LET $refreshes = object::from_entries($refresh_rows.map(|$row| [$row.key,$row]));
LET $results = $jobs.map(|$entry| {
    LET $id = <string>$entry.job_id;
    LET $job = $originals[$id];
    LET $ticket = $tickets[$id];
    LET $media_id = string::slice($entry.media_id, 1);
    LET $url = string::slice($entry.url, 1);
    LET $target = string::slice($entry.target_key, 1);
    LET $identity_id = string::concat('youtube__',$media_id);
    LET $source = $identities[$identity_id];
    IF $job.status != 'queued' OR $job.type != 'download_direct_url'
        OR $job.track != $entry.track OR $job.lane != $entry.lane
        OR $job.attempt_no != $entry.attempt OR $job.params_json != $entry.params_json
        OR $job.target_key != $target OR $job.created_at_ms != $entry.created_at_ms {
        RETURN {outcome:'attempt_changed'};
    };
    LET $held = IF $entry.copied_recurring != NULL {
        LET $refresh_id = <string>$entry.copied_recurring.parent_id;
        LET $refresh_job = $refreshes[$refresh_id];
        -- An installed profile runs migrated downloads whatever became of the refresh that
        -- queued them, like the SQLite queue. A copy keeps the parent conditions.
        LET $parent_gate = ($installed ?? false) = false;
        IF $job.batch_id != $entry.copied_recurring.parent_id
            OR ($parent_gate AND $refresh_job.type != 'youtube_subscription_refresh_v1') {
            'refresh_parent_invalid'
        } ELSE IF $parent_gate AND $refresh_job.status != 'succeeded' { 'refresh_parent_not_succeeded' }
        ELSE IF $entry.copied_recurring.requires_session AND ($entry.has_session ?? $has_session) = false {
            'isolated_youtube_session_required'
        }
        ELSE { NULL }
    } ELSE { NULL };
    IF $held = 'refresh_parent_invalid' { RETURN {outcome:$held}; };
    IF $ticket.id != NONE {
        RETURN IF $ticket.job_id = $entry.job_id AND $ticket.attempt_no = $entry.attempt
            AND ($ticket.copied_destination_sha256 ?? NULL) = $entry.copied_destination_sha256
            AND ($ticket.copied_recurring ?? NULL) = $entry.copied_recurring {
            {outcome:'already_enrolled', deferred:$held}
        } ELSE { {outcome:'ticket_conflict'} };
    };
    IF $source.active_job_id != $entry.job_id OR $source.service != 'youtube'
        OR $source.media_id != $media_id OR $source.canonical_url != $url {
        RETURN {outcome:'missing_exact_identity'};
    };
    IF ($source.library_item_id ?? '') != '' OR $url IN $saved { RETURN {outcome:'known_library_media'}; };
    IF $media_id IN $excluded { RETURN {outcome:'playlist_excluded'}; };
    RETURN {outcome:'enrolled', deferred:$held};
});
FOR $index IN 0..array::len($jobs) {
    IF $results[$index].outcome = 'enrolled' {
        LET $entry = $jobs[$index];
        CREATE type::record('trial_worker_ticket', $entry.job_id)
            SET job_id = $entry.job_id, attempt_no = $entry.attempt,
                enrolled_at_ms = $entry.created_at_ms,
                copied_destination_sha256 = $entry.copied_destination_sha256,
                copied_recurring = $entry.copied_recurring,
                dispatch_queue = IF $entry.copied_recurring = NULL { 'standard' } ELSE { 'copied_recurring' }
            RETURN NONE;
        UPDATE type::record('job', $entry.job_id) SET wait_reason = NONE
            WHERE string::starts_with(wait_reason ?? '', 'migrated_') RETURN NONE;
    };
};
RETURN $results;
COMMIT TRANSACTION;
"#;

#[derive(Default, Serialize)]
pub struct DesktopLegacyQueueAdmission {
    pub scanned: usize,
    pub enrolled: usize,
    pub already_enrolled: usize,
    pub held_by_reason: BTreeMap<String, usize>,
    pub deferred_by_reason: BTreeMap<String, usize>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(crate) struct CopiedRecurring {
    pub cohort_ms: i64,
    pub ordinal: u64,
    pub created_at_ms: i64,
    pub parent_id: String,
    pub requires_session: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inherited_refresh_credential: Option<crate::jobs::CopiedRefreshCredential>,
}

impl DesktopLegacyQueueAdmission {
    fn held(&mut self, reason: &str, count: usize) {
        if count > 0 {
            *self.held_by_reason.entry(reason.into()).or_default() += count;
        }
    }
}

impl SurrealTrial {
    pub fn desktop_prepare_legacy_queue_admission(
        &self,
        paths: &AppPaths,
    ) -> Result<DesktopLegacyQueueAdmission, String> {
        self.prepare_trial_worker_queue()
            .map_err(|error| format!("Preparing copied worker tickets: {error}"))?;
        // A job index that an earlier run left unfinished refuses every write to the jobs.
        self.prepare_auto_retry().map_err(|error| format!("Preparing the job indexes: {error}"))?;
        let mut receipt = DesktopLegacyQueueAdmission::default();
        let installed = surreal_installed_profile(paths);
        if installed {
            let (enrolled, held) = self.admit_migrated_downloads(paths)
                .map_err(|error| format!("Admitting migrated downloads: {error}"))?;
            receipt.scanned += enrolled;
            receipt.enrolled += enrolled;
            receipt.held("migrated_download", held);
        }
        let unsupported = self.query(
            &format!(
                "SELECT type, track, count() AS total FROM job
                 WHERE status IN ['queued', 'running'] AND vv_sqlite_rowid != NONE
                    AND NOT ({YOUTUBE_PENDING}) AND type::record('trial_worker_ticket', vv_id).job_id = NONE
                    AND !string::starts_with(wait_reason ?? '', 'migrated_') GROUP BY type, track;"
            ),
            json!({}),
        ).map_err(|error| format!("Counting other copied jobs: {error}"))?;
        for group in result_rows(&unsupported, 0)? {
            let count = group["total"].as_u64().ok_or("Missing legacy job count")? as usize;
            receipt.scanned += count;
            let reason = match (group["type"].as_str(), group["track"].as_str()) {
                (
                    Some("download_direct_url"),
                    Some("youtube_recurring" | "instagram_recurring" | "tiktok_recurring"),
                ) => "recurring_download",
                (
                    Some(
                        "youtube_subscription_refresh_v1"
                        | "instagram_subscription_refresh_v1"
                        | "tiktok_subscription_refresh_v1",
                    ),
                    _,
                ) => "subscription_refresh",
                _ => "unsupported_job",
            };
            receipt.held(reason, count);
        }
        // A migrated Instagram or TikTok refresh has no worker of its own: it is canceled with the
        // reason, and the schedule checks its subscription.
        {
            let _guard = self.lock_trial_work()?;
            for provider in [Provider::Instagram, Provider::Tiktok] {
                self.query(
                    "UPDATE job SET status='canceled', finished_at_ms=$now,
                        error='[refresh-replaced] This check was queued before the database change. The next check is scheduled automatically.'
                     WHERE type=$kind AND status='queued' AND vv_sqlite_rowid != NONE
                        AND type::record('trial_worker_ticket', vv_id).job_id = NONE RETURN NONE;",
                    json!({"kind":provider.refresh_kind(),"now":crate::surreal_trial_work_store::now_ms()}),
                ).map_err(|error| format!("Replacing migrated refreshes: {error}"))?;
            }
        }
        let ids = self.query(
            &format!("SELECT VALUE vv_id FROM job WHERE {YOUTUBE_PENDING} ORDER BY target_key, vv_id;"),
            json!({}),
        ).map_err(|error| format!("Reading queued copied YouTube job IDs: {error}"))?;
        let has_session = surreal_youtube_saved_session(paths).ok().flatten().is_some();
        // Installed profiles only: without an imported cookie a download reads browser cookies,
        // so it has a session whenever a browser is saved in Options or named by the job.
        let saved_auth = surreal_youtube_saved_auth(paths).ok();
        // It also has one when the job brings its own sign-in (its cookie file or a cookie in its
        // parameters), which an installed profile uses when nothing is saved in Options.
        let job_has_session = |job: &Value| has_session || {
            let params = job["params_json"].as_str()
                .and_then(|raw| serde_json::from_str::<Value>(raw).ok()).unwrap_or(Value::Null);
            saved_auth.as_ref().is_some_and(|auth| {
                auth.browser_for(params["use_browser_cookies"] == true, params["browser_cookie_source"].as_str())
                    .is_ok_and(|browser| browser.is_some())
            }) || installed && (params["auth_cookie"].as_str().is_some_and(|cookie| !cookie.trim().is_empty())
                || job["vv_id"].as_str().is_some_and(|id| installed_job_cookie_file(paths, id) == JobCookieFile::Present))
        };
        // Only one indexed queue scan. The parameter and transaction reads below use exact record IDs.
        let ids = result_rows(&ids, 0)?;
        for (page_index, id_page) in ids.chunks(PAGE_SIZE).enumerate() {
            let result = self.query(
                "SELECT vv_id, type, track, lane, params_json, attempt_no, created_at_ms, target_key, batch_id
                 FROM $ids.map(|$id| type::record('job', $id));",
                json!({"ids":id_page}),
            ).map_err(|error| format!("Reading copied YouTube job page {}: {error}", page_index + 1))?;
            let page = result_rows(&result, 0)?;
            receipt.scanned += id_page.len();
            receipt.held("attempt_changed", id_page.len().saturating_sub(page.len()));
            let mut eligible = Vec::with_capacity(page.len());
            let mut holds: Vec<(String, &'static str)> = Vec::new();
            let mut library_urls = Vec::with_capacity(page.len());
            for job in page {
                match legacy_youtube_source_with_destination(paths, job, true) {
                    Ok((source, destination, recurring)) => {
                        eligible.push(json!({
                            "job_id":job["vv_id"],"attempt":job["attempt_no"],"params_json":job["params_json"],
                            "track":job["track"],"lane":job["lane"],"created_at_ms":job["created_at_ms"],
                            "target_key":format!("~{}",job["target_key"].as_str().unwrap_or_default()),
                            "media_id":format!("~{}",source.media_id),"url":format!("~{}",source.canonical_url),
                            "copied_destination_sha256":destination,"copied_recurring":recurring,
                            "has_session":job_has_session(job),
                        }));
                        library_urls.push(source.canonical_url);
                    }
                    Err(reason) => {
                        receipt.held(reason, 1);
                        holds.extend(job["vv_id"].as_str().map(|id| (id.to_owned(), reason)));
                    }
                }
            }
            if !eligible.is_empty() {
                // SurrealDB 4.0.1 plans up to 32 bound URI values as index lookups.
                // Larger or closure-derived sets can turn the library guard into a full scan.
                let mut urls = library_urls.chunks(LIBRARY_LOOKUP_SIZE);
                let args = json!({
                    "jobs":eligible,"has_session":has_session,"installed":installed,
                    "urls_0":urls.next().unwrap_or_default(),"urls_1":urls.next().unwrap_or_default(),
                    "urls_2":urls.next().unwrap_or_default(),"urls_3":urls.next().unwrap_or_default(),
                });
                let _guard = self.lock_trial_work()?;
                let enrolled = self.query(ENROLL, args)
                    .map_err(|error| format!("Writing copied YouTube ticket page {}: {error}", page_index + 1))?;
                let decisions = enrolled
                    .iter()
                    .find_map(Value::as_array)
                    .filter(|rows| rows.len() == eligible.len())
                    .ok_or("Legacy job admission did not return every decision")?;
                for (job, decision) in eligible.iter().zip(decisions) {
                    let hold = match decision["outcome"].as_str() {
                        Some("known_library_media") => Some("library_record"),
                        Some("playlist_excluded") => Some("removed"),
                        Some("missing_exact_identity") => Some("missing_exact_identity"),
                        Some("refresh_parent_invalid") => Some("refresh_parent_invalid"),
                        _ => None,
                    };
                    holds.extend(hold.zip(job["job_id"].as_str()).map(|(code, id)| (id.to_owned(), code)));
                    match decision["outcome"]
                        .as_str()
                        .ok_or("Invalid legacy job admission decision")?
                    {
                        "enrolled" => receipt.enrolled += 1,
                        "already_enrolled" => receipt.already_enrolled += 1,
                        reason => receipt.held(reason, 1),
                    }
                    if let Some(reason) = decision["deferred"].as_str() {
                        *receipt.deferred_by_reason.entry(reason.to_owned()).or_default() += 1;
                    }
                }
            }
            self.state_migrated_holds(&holds)?;
        }
        if installed {
            self.state_other_migrated_holds()?;
        }
        Ok(receipt)
    }

    pub(super) fn desktop_worker_ticket(
        &self, id: &str,
    ) -> Result<Option<(u64, Option<String>)>, String> {
        let (bound, uuid_reference) = exact_id_binding(id);
        let rows = self.query(
            "LET $key = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
             SELECT job_id, attempt_no, copied_destination_sha256 FROM ONLY type::record('trial_worker_ticket', $key);",
            json!({"bound":bound,"uuid_reference":uuid_reference}),
        )?;
        match rows.get(1) {
            Some(Value::Null) => Ok(None),
            Some(row) if row["job_id"] == id => {
                let attempt = row["attempt_no"].as_u64().ok_or("Native worker ticket has an invalid attempt")?;
                let digest: Option<String> = serde_json::from_value(row["copied_destination_sha256"].clone())
                    .map_err(|_| "Native worker ticket has an invalid destination binding")?;
                Ok(Some((attempt, digest)))
            }
            _ => Err("Native worker ticket does not match the job".into()),
        }
    }
}

pub(super) fn legacy_youtube_source(
    paths: &AppPaths,
    job: &Value,
) -> Result<CanonicalMediaSource, &'static str> {
    legacy_youtube_source_with_destination(paths, job, false).map(|(source, _, _)| source)
}

fn legacy_youtube_source_with_destination(
    paths: &AppPaths,
    job: &Value,
    copy_destinations: bool,
) -> Result<(CanonicalMediaSource, Option<String>, Option<CopiedRecurring>), &'static str> {
    let recurring = job["track"] == "youtube_recurring" && job["lane"] == "recurring";
    let single = job["track"] == "youtube_single" && job["lane"] == "single";
    if job["type"] != "download_direct_url" || !(single || recurring && copy_destinations) {
        return Err("unsupported_job");
    }
    let id = job["vv_id"].as_str().ok_or("invalid_attempt")?;
    let created = job["created_at_ms"].as_i64().ok_or("invalid_attempt")?;
    let attempt = job["attempt_no"].as_u64().and_then(|attempt| u32::try_from(attempt).ok())
        .filter(|attempt| *attempt != 0).ok_or("invalid_attempt")?;
    if !canonical_uuid(id) {
        return Err("invalid_attempt");
    }
    let params_json = job["params_json"].as_str().ok_or("invalid_parameters")?;
    let params = serde_json::from_str::<Value>(params_json).map_err(|_| "invalid_parameters")?;
    if !params.is_object() || params["provider"] != "youtube_yt_dlp_v1" {
        return Err("invalid_parameters");
    }
    let destination = if ["output_dir", "output_subdir", "destination_resolution"]
        .iter()
        .any(|key| is_configured(&params[*key]))
    {
        if !copy_destinations { return Err("explicit_output"); }
        Some(copied_destination_binding(params_json, attempt)?.ok_or("explicit_output")?)
    } else { None };
    if !recurring && [
        "subscription_id",
        "subscription_order",
        "subscription_batch_created_at_ms",
    ]
    .iter()
    .any(|key| is_configured(&params[*key]))
    {
        return Err("recurring_download");
    }
    let browser = params["use_browser_cookies"].as_bool() == Some(true);
    let auth_required = params["auth_required"].as_bool() == Some(true);
    // A copy holds every job that asks for a browser session it cannot provide. An installed
    // profile runs it like the SQLite desktop: on the imported cookie, else on browser cookies.
    let installed = surreal_installed_profile(paths);
    // A job's own sign-in (its cookie file or a cookie in its parameters): an installed profile
    // runs it like the SQLite desktop, after a sign-in saved in Options; a copy holds the job.
    // A cookie file the bounded reader would refuse holds it in both.
    let own_sign_in_held = if installed {
        !matches!(params["auth_cookie"], Value::Null | Value::String(_))
            || installed_job_cookie_file(paths, id) == JobCookieFile::Unsafe
    } else {
        is_configured(&params["auth_cookie"]) || !secret_is_absent(paths, id)
    };
    if own_sign_in_held
        || !matches!(params["use_browser_cookies"], Value::Null | Value::Bool(_))
        || !matches!(params["auth_required"], Value::Null | Value::Bool(_))
        || (!installed && !recurring && (browser || auth_required || is_configured(&params["browser_cookie_source"])))
        || (!installed && !browser && is_configured(&params["browser_cookie_source"])) {
        return Err("job_authentication");
    }
    let recurring = if recurring {
        let parent_id = job["batch_id"].as_str().filter(|id| canonical_uuid(id)).ok_or("refresh_parent_invalid")?;
        let _subscription_id = params["subscription_id"].as_str().filter(|id| canonical_uuid(id)).ok_or("invalid_parameters")?;
        if destination.is_none() { return Err("explicit_output"); }
        let cohort_ms = match &params["subscription_batch_created_at_ms"] {
            Value::Null => created,
            value => value.as_i64().ok_or("invalid_parameters")?,
        };
        let ordinal = match &params["subscription_order"] {
            Value::Null => 0,
            value => value.as_u64().filter(|value| *value <= i64::MAX as u64).ok_or("invalid_parameters")?,
        };
        Some(CopiedRecurring {
            cohort_ms, ordinal, created_at_ms: created, parent_id: parent_id.to_owned(),
            requires_session: browser || auth_required, inherited_refresh_credential: None,
        })
    } else { None };
    let raw = params["url"].as_str().ok_or("unsupported_url")?;
    let url = Provider::Youtube
        .single_url(raw)
        .map_err(|_| "unsupported_url")?;
    if is_configured(&params["canonical_source_url"])
        && params["canonical_source_url"]
            .as_str()
            .and_then(|value| Provider::Youtube.single_url(value).ok())
            .as_deref()
            != Some(url.as_str())
    {
        return Err("unsupported_url");
    }
    let source = canonical_media_source(&url).ok_or("unsupported_url")?;
    if source.media_id.len() != 11
        || !source
            .media_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
    {
        return Err("unsupported_url");
    }
    if download_target_key(&url, None).as_deref() != job["target_key"].as_str() {
        return Err("missing_exact_identity");
    }
    // The worker hands an installed job's own cookie over as its session, not in its parameters.
    let checked = match params.as_object() {
        Some(object) if installed && object.contains_key("auth_cookie") => {
            let mut object = object.clone();
            object.remove("auth_cookie");
            Value::Object(object).to_string()
        }
        _ => params_json.to_owned(),
    };
    validate_surreal_desktop_youtube_params(&checked, id, destination.is_some(), recurring.is_some(), installed)
        .map_err(|_| "invalid_parameters")?;
    Ok((source, destination, recurring))
}

/// Installed profiles only: the worker ticket fields for retrying a migrated download that has
/// no ticket yet. `job` carries the attempt number and parameters the retry will publish, so the
/// destination digest binds the retried attempt and the saved folder is kept.
pub(super) fn installed_retry_ticket(
    paths: &AppPaths,
    job: &Value,
) -> Result<(Option<String>, Option<CopiedRecurring>), &'static str> {
    if !surreal_installed_profile(paths) {
        return Err("unsupported_job");
    }
    legacy_youtube_source_with_destination(paths, job, true)
        .map(|(_, destination, recurring)| (destination, recurring))
}

/// Why a migrated YouTube download without a ticket cannot be retried as it is stored.
pub(crate) fn migrated_youtube_refusal(paths: &AppPaths, job: &Value) -> Option<&'static str> {
    let Some(attempt) = job["attempt_no"].as_u64().and_then(|attempt| attempt.checked_add(1)) else {
        return Some("invalid_attempt");
    };
    let mut next = job.clone();
    next["attempt_no"] = json!(attempt);
    installed_retry_ticket(paths, &next).err()
}

fn canonical_uuid(id: &str) -> bool {
    Uuid::parse_str(id).is_ok_and(|value| value.to_string() == id)
}

fn is_configured(value: &Value) -> bool {
    !value.is_null() && !value.as_str().is_some_and(|value| value.trim().is_empty())
}

fn secret_is_absent(paths: &AppPaths, id: &str) -> bool {
    for dir in [
        &paths.base_dir,
        &paths.secrets_dir(),
        &paths.job_secrets_dir(),
    ] {
        match fs::symlink_metadata(dir) {
            Ok(metadata) if metadata.is_dir() && !is_redirected(&metadata) => (),
            Err(error) if error.kind() == ErrorKind::NotFound => return true,
            _ => return false,
        }
    }
    matches!(fs::symlink_metadata(paths.job_cookie_secret_path(id)), Err(error) if error.kind() == ErrorKind::NotFound)
}

fn is_redirected(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "00000000-0000-4000-8000-000000000001";

    fn legacy_job(overrides: Value) -> Value {
        let mut params = json!({
            "url": "https://www.youtube.com/watch?v=abc123DEF45&list=PLexample",
            "provider": "youtube_yt_dlp_v1",
            "preset_id": "default",
            "filename_template": "{title}_{id}",
            "output_path_template": "{channel}",
            "format_preference": "bv*+ba/b",
            "quality_preference": "best",
            "subtitle_mode": "auto",
            "yt_dlp_retries": 3
        });
        params
            .as_object_mut()
            .unwrap()
            .extend(overrides.as_object().unwrap().clone());
        json!({
            "vv_id": ID, "type": "download_direct_url", "track": "youtube_single",
            "lane": "single", "attempt_no": 4, "created_at_ms": 100, "params_json": params.to_string(),
            "target_key": "download_direct_url:youtube:abc123DEF45"
        })
    }

    #[test]
    fn exact_legacy_youtube_single_retains_supported_settings() {
        let profile = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(profile.path().to_owned());
        let job = legacy_job(json!({}));
        let source = legacy_youtube_source(&paths, &job).unwrap();
        assert_eq!(
            source.canonical_url,
            "https://www.youtube.com/watch?v=abc123DEF45"
        );
    }

    #[test]
    fn legacy_queue_holds_explicit_paths_credentials_and_unmatched_targets() {
        let profile = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(profile.path().to_owned());
        for (params, reason) in [
            (json!({"output_dir": "copied_archive"}), "explicit_output"),
            (json!({"use_browser_cookies": true}), "job_authentication"),
            (json!({"subscription_id": "legacy"}), "recurring_download"),
            (
                json!({"filename_template": "../escaped"}),
                "invalid_parameters",
            ),
            (
                json!({"canonical_source_url": "https://youtu.be/dif456GHI78"}),
                "unsupported_url",
            ),
        ] {
            assert_eq!(
                legacy_youtube_source(&paths, &legacy_job(params)).unwrap_err(),
                reason
            );
        }
        let mut job = legacy_job(json!({}));
        job["target_key"] = json!("download_direct_url:youtube:dif456GHI78");
        assert_eq!(
            legacy_youtube_source(&paths, &job).unwrap_err(),
            "missing_exact_identity"
        );
        fs::create_dir_all(paths.job_secrets_dir()).unwrap();
        fs::write(paths.job_cookie_secret_path(ID), b"").unwrap();
        assert_eq!(
            legacy_youtube_source(&paths, &legacy_job(json!({}))).unwrap_err(),
            "job_authentication"
        );
    }

    const PARENT: &str = "00000000-0000-4000-8000-000000000002";
    const SUBSCRIPTION: &str = "00000000-0000-4000-8000-000000000003";

    fn recurring_job(overrides: Value) -> Value {
        let mut job = legacy_job(overrides);
        job["track"] = json!("youtube_recurring");
        job["lane"] = json!("recurring");
        job["batch_id"] = json!(PARENT);
        job
    }

    #[test]
    fn installed_profile_admits_browser_cookie_jobs_with_saved_folders() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let installed = AppPaths::managed_for_test(
            root.join("profile"), root.join("runtime").join("generations").join("test-runtime"),
        );
        let copy = AppPaths::new(root.join("copy"));
        let folder = root.join("saved_archive").to_string_lossy().into_owned();
        let browser = json!({"use_browser_cookies": true, "browser_cookie_source": "firefox"});

        // Single download that asks for browser cookies: held on a copy, admitted when installed.
        let single = legacy_job(browser.clone());
        assert_eq!(legacy_youtube_source(&copy, &single).unwrap_err(), "job_authentication");
        let (_, destination, recurring) = legacy_youtube_source_with_destination(&installed, &single, true).unwrap();
        assert!(destination.is_none() && recurring.is_none());

        // The same job with a saved folder keeps it through the ticket digest.
        let mut settings = browser.clone();
        settings["output_dir"] = json!(folder);
        let single = legacy_job(settings.clone());
        let (_, destination, _) = legacy_youtube_source_with_destination(&installed, &single, true).unwrap();
        assert!(destination.is_some());
        assert_eq!(
            legacy_youtube_source_with_destination(&copy, &single, true).unwrap_err(),
            "job_authentication"
        );

        // Recurring download: admitted in both, and marked as needing a session.
        settings["subscription_id"] = json!(SUBSCRIPTION);
        let recurring = recurring_job(settings.clone());
        for paths in [&installed, &copy] {
            let (_, destination, projection) = legacy_youtube_source_with_destination(paths, &recurring, true).unwrap();
            let projection = projection.unwrap();
            assert!(destination.is_some() && projection.requires_session);
            assert_eq!(projection.parent_id, PARENT);
        }

        // Unchanged when installed: an unsupported browser.
        let unknown = legacy_job(json!({"use_browser_cookies": true, "browser_cookie_source": "netscape"}));
        assert_eq!(
            legacy_youtube_source_with_destination(&installed, &unknown, true).unwrap_err(),
            "invalid_parameters"
        );
        // A job's own sign-in runs when installed, as in SQLite; a copy holds it.
        let inline = legacy_job(json!({"auth_cookie": "SID=synthetic"}));
        assert!(legacy_youtube_source_with_destination(&installed, &inline, true).is_ok());
        assert_eq!(
            legacy_youtube_source_with_destination(&copy, &inline, true).unwrap_err(),
            "job_authentication"
        );
        fs::create_dir_all(installed.job_secrets_dir()).unwrap();
        fs::write(installed.job_cookie_secret_path(ID), b"").unwrap();
        assert!(legacy_youtube_source_with_destination(&installed, &recurring, true).is_ok());
    }

    #[test]
    fn retry_ticket_binds_saved_folder_and_recurring_queue_only_when_installed() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let installed = AppPaths::managed_for_test(
            root.join("profile"), root.join("runtime").join("generations").join("test-runtime"),
        );
        let copy = AppPaths::new(root.join("copy"));
        let folder = root.join("saved_archive").to_string_lossy().into_owned();
        let recurring = recurring_job(json!({
            "use_browser_cookies": true, "browser_cookie_source": "firefox",
            "output_dir": folder, "subscription_id": SUBSCRIPTION, "subscription_order": 7,
        }));

        // A copy keeps both refusals of the retry path.
        assert_eq!(installed_retry_ticket(&copy, &recurring).unwrap_err(), "unsupported_job");
        assert_eq!(legacy_youtube_source(&copy, &recurring).unwrap_err(), "unsupported_job");
        let single = legacy_job(json!({"output_dir": folder}));
        assert_eq!(legacy_youtube_source(&copy, &single).unwrap_err(), "explicit_output");

        let (destination, projection) = installed_retry_ticket(&installed, &recurring).unwrap();
        let params = recurring["params_json"].as_str().unwrap();
        assert_eq!(destination, copied_destination_binding(params, 4).unwrap());
        let projection = projection.unwrap();
        assert_eq!((projection.ordinal, projection.parent_id.as_str()), (7, PARENT));
        let (destination, projection) = installed_retry_ticket(&installed, &single).unwrap();
        assert!(destination.is_some() && projection.is_none());

        // A recurring download without a saved folder or a refresh parent stays held.
        let no_folder = recurring_job(json!({"subscription_id": SUBSCRIPTION}));
        assert_eq!(installed_retry_ticket(&installed, &no_folder).unwrap_err(), "explicit_output");
        let mut orphan = recurring.clone();
        orphan["batch_id"] = Value::Null;
        assert_eq!(installed_retry_ticket(&installed, &orphan).unwrap_err(), "refresh_parent_invalid");
    }
}
