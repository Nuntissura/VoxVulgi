use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::job_target_migration::download_target_key;
use crate::jobs::{PlaylistRestoreReceipt, PlaylistRestoreResult, PlaylistRestoreSelection};
use crate::library::{canonical_media_source, source_membership_kind, CanonicalMediaSource, LibraryRemovalPage};
use crate::paths::AppPaths;
use crate::playlist_exclusions::{PlaylistExclusionPage, PlaylistExclusionReceipt};
use crate::surreal_copy_destination::copied_destination_binding;
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_jobs::reopen;
use crate::surreal_trial_providers::Provider;
use crate::surreal_trial_work_store::now_ms;

use super::decode_projection;

const PLAYLIST_SEARCH: &str = r#"
LET $needle = string::slice($literal_pattern, 1);
LET $matches = |$first, $second, $third| {
    RETURN string::matches($first ?? '', $needle) OR string::matches($second ?? '', $needle)
        OR string::matches($third ?? '', $needle);
};
"#;

const AVAILABLE: &str = r#"
LET $available = |$media_id, $provider_link| {
    LET $identity = type::record('media_source_identity', string::concat($service, '__', $media_id));
    LET $linked = $identity.library_item_id ?? $provider_link;
    IF $linked != NONE AND $linked != NULL { RETURN false; };
    LET $excluded = SELECT VALUE vv_id FROM playlist_exclusion WHERE service = $service
        AND media_id = $media_id AND (restored_at_ms = NONE OR restored_at_ms = NULL) LIMIT 1;
    RETURN array::len($excluded) = 0;
};
LET $matched = SELECT NULL AS event_id, media_id, source_url, title, NULL AS library_item_id,
    NULL AS removed_at_ms, NULL AS restored_at_ms, NULL AS removed_from_subscription_id,
    NULL AS removed_from_title, published_at_ms ?? discovered_at_ms AS sort_at
    FROM provider_subscription_item WHERE service = $service AND subscription_id = $subscription_id
        AND $available(media_id, library_item_id) AND $matches(title, source_url, media_id);
"#;

const EXCLUDED: &str = r#"
LET $media_ids = SELECT VALUE media_id FROM provider_subscription_item
    WHERE service = $service AND subscription_id = $subscription_id;
LET $matched = SELECT vv_id AS event_id, media_id, source_url, title,
    type::record('media_source_identity', string::concat(service, '__', media_id)).library_item_id AS library_item_id,
    removed_at_ms, restored_at_ms, removed_from_subscription_id, removed_from_title, removed_at_ms AS sort_at
    FROM playlist_exclusion WHERE service = $service
        AND (removed_from_subscription_id = $subscription_id OR media_id IN $media_ids)
        AND $matches(title, source_url, media_id);
"#;

const REMOVAL_HISTORY: &str = r#"
LET $ids = SELECT VALUE removal_id FROM library_removal_history_source WHERE subscription_id = $subscription_id;
LET $matched = SELECT vv_id AS id, item_id, title, removed_at_ms, delete_method, restored_at_ms
    FROM library_removal_history WHERE vv_id IN $ids AND $matches(title, media_path, <string> item_id);
LET $items = SELECT * FROM $matched ORDER BY id DESC LIMIT $limit START $offset;
RETURN { items: $items, total: array::len($matched) };
"#;

const EXCLUDE_SELECTED: &str = r#"
BEGIN TRANSACTION;
LET $subscription = SELECT title FROM ONLY type::record(string::concat($service, '_subscription'), $subscription_id);
LET $results = $selections.map(|$selection| {
    LET $media_id = string::slice($selection.literal_media_id, 1);
    LET $candidates = SELECT source_url, title, library_item_id FROM provider_subscription_item
        WHERE service = $service AND subscription_id = $subscription_id AND media_id = $media_id LIMIT 1;
    LET $candidate = $candidates[0];
    IF $subscription = NONE OR $candidate = NONE {
        RETURN { media_id: $media_id, outcome: 'not_in_subscription', queued_jobs_canceled: 0 };
    };
    LET $identity_record = type::record('media_source_identity', string::concat($service, '__', $media_id));
    LET $identity = SELECT library_item_id, active_job_id FROM ONLY $identity_record;
    LET $linked = $identity.library_item_id ?? $candidate.library_item_id;
    IF $linked != NONE AND $linked != NULL {
        RETURN { media_id: $media_id, outcome: 'linked_library_item', queued_jobs_canceled: 0 };
    };
    IF $selection.target_key = NONE OR $selection.target_key = NULL
        OR $candidate.source_url != string::slice($selection.source_url, 1) {
        RETURN { media_id: $media_id, outcome: 'invalid_identity', queued_jobs_canceled: 0 };
    };
    LET $existing = SELECT VALUE vv_id FROM playlist_exclusion WHERE service = $service
        AND media_id = $media_id AND (restored_at_ms = NONE OR restored_at_ms = NULL) LIMIT 1;
    IF array::len($existing) > 0 {
        RETURN { media_id: $media_id, outcome: 'already_excluded', queued_jobs_canceled: 0 };
    };
    LET $target = string::slice($selection.target_key, 1);
    LET $target_jobs = SELECT VALUE vv_id FROM job WHERE type = 'download_direct_url' AND target_key = $target;
    LET $provider_jobs = SELECT VALUE job_id FROM provider_subscription_item WHERE service = $service AND media_id = $media_id;
    LET $jobs = array::distinct(array::flatten([$target_jobs, [$identity.active_job_id], $provider_jobs]))
        .filter(|$id| $id != NONE AND $id != NULL).map(|$id| type::record('job', $id));
    LET $running = SELECT VALUE vv_id FROM $jobs WHERE type = 'download_direct_url' AND status = 'running' LIMIT 1;
    IF array::len($running) > 0 {
        RETURN { media_id: $media_id, outcome: 'running', queued_jobs_canceled: 0 };
    };
    LET $canceled = UPDATE $jobs SET status = 'canceled', finished_at_ms = $now,
        error = '[playlist-exclusion] operator removed this video from downloads'
        WHERE type = 'download_direct_url' AND status = 'queued' RETURN AFTER;
    UPDATE $identity_record SET active_job_id = NULL, updated_at_ms = $now
        WHERE active_job_id != NONE AND active_job_id != NULL RETURN NONE;
    LET $previous = SELECT VALUE vv_id FROM playlist_exclusion ORDER BY vv_id DESC LIMIT 1;
    LET $event_id = ($previous[0] ?? 0) + 1;
    CREATE type::record('playlist_exclusion', <string> $event_id) SET vv_id = $event_id, service = $service,
        media_id = $media_id, source_url = string::slice($selection.canonical_url, 1), title = $candidate.title,
        removed_from_subscription_id = $subscription_id, removed_from_title = $subscription.title,
        removed_at_ms = $now RETURN NONE;
    RETURN { media_id: $media_id, outcome: 'removed', queued_jobs_canceled: array::len($canceled) };
});
RETURN { results: $results };
COMMIT;
"#;

const RESTORE_SCOPE: &str = r#"
LET $media_id = string::slice($literal_media_id, 1);
LET $subscription = SELECT title, source_url, use_browser_cookies, browser_cookie_source, preset_id FROM ONLY
    type::record(string::concat($service, '_subscription'), $subscription_id);
LET $membership = SELECT VALUE media_id FROM provider_subscription_item
    WHERE service = $service AND media_id = $media_id AND subscription_id = $subscription_id LIMIT 1;
LET $active_removals = SELECT vv_id, source_url, title, removed_from_subscription_id FROM playlist_exclusion
    WHERE service = $service AND media_id = $media_id AND (restored_at_ms = NONE OR restored_at_ms = NULL) LIMIT 2;
LET $removal = $active_removals[0];
LET $owns_removal = array::len($active_removals) = 1 AND $removal.vv_id = $event_id
    AND ($removal.removed_from_subscription_id = $subscription_id OR array::len($membership) > 0);
LET $target = string::slice($literal_target, 1);
LET $previous = SELECT * FROM job WHERE target_key = $target LIMIT 2;
"#;

const RESTORE_ADMISSION: &str = r#"
IF $subscription = NONE OR !$owns_removal OR $removal.source_url != string::slice($literal_source_url, 1) {
    THROW 'The exact exclusion or its subscription changed';
};
IF $subscription.use_browser_cookies IN [true, 1] AND $installed_profile != true {
    THROW 'The copied subscription requires an isolated YouTube sign-in';
};
IF array::len($previous) > 1 { THROW 'More than one job owns the restore target'; };
LET $prior = $previous[0];
LET $identity = type::record('media_source_identity', string::concat($service, '__', $media_id));
LET $canonical_url = string::slice($literal_canonical_url, 1);
LET $saved = SELECT VALUE vv_id FROM library_item
    WHERE ($service = 'youtube' AND youtube_video_candidate = $media_id) OR source_uri = $canonical_url OR source_uri = $removal.source_url LIMIT 1;
IF ($identity.library_item_id != NONE AND $identity.library_item_id != NULL) OR array::len($saved) > 0 {
    THROW 'An existing library item owns the restore target';
};
IF $identity.active_job_id != NONE AND $identity.active_job_id != NULL AND $identity.active_job_id != $prior.vv_id {
    THROW 'Another job owns the restore target';
};
"#;

pub(super) const ADMIT_REPLACEMENT_JOB: &str = r#"
LET $job = type::record('job', $job_id);
IF $change = NULL {
    IF array::len($previous) != 0 { THROW 'A job already owns the restore target'; };
    CREATE $job CONTENT object::extend($vv_strip($new_job, $vv_job_text), { target_key: $target }) RETURN NONE;
} ELSE {
    IF array::len($previous) != 1 OR $prior.vv_id != $job_id OR $prior.type != 'download_direct_url'
        OR $prior.status NOT IN ['failed', 'canceled', 'succeeded'] OR $prior.status != $change.status
        OR $prior.attempt_no != $change.attempt_no OR $prior.params_json != $change.expected_params {
        THROW 'The previous restore attempt changed';
    };
    CREATE type::record('job_attempt', $change.history_id) CONTENT $vv_strip($change.history, $vv_attempt_text) RETURN NONE;
    UPDATE $job MERGE $change.patch RETURN NONE;
    LET $older = SELECT id, attempt_no FROM job_attempt WHERE job_id = $job_id
        ORDER BY attempt_no DESC START $history_limit;
    DELETE $older.id RETURN NONE;
};
UPSERT type::record('trial_worker_ticket', $job_id) SET job_id = $job_id,
    attempt_no = $attempt, enrolled_at_ms = $now RETURN NONE;
"#;

/// Installed profile only, directly after `ADMIT_REPLACEMENT_JOB`. A reopened job keeps the ticket
/// of its earlier attempt; a migrated ticket's subscription-refresh binding and destination digest
/// describe the previous parameters and would keep the new attempt from ever being claimed.
/// `$literal_destination_sha256` binds the ticket to the new parameters' saved folder, or is NULL.
pub(super) const INSTALLED_REPLACEMENT_TICKET: &str = r#"
UPDATE type::record('trial_worker_ticket', $job_id) SET
    copied_destination_sha256 = IF $literal_destination_sha256 = NULL { NONE }
        ELSE { string::slice($literal_destination_sha256, 1) },
    copied_recurring = NONE, dispatch_queue = 'standard' RETURN NONE;
"#;

const RESTORE_LINKAGE: &str = r#"
UPSERT $identity SET service = $service, media_id = $media_id, canonical_url = $canonical_url,
    repair_state = 'downloading', active_job_id = $job_id, created_at_ms = created_at_ms ?? $now,
    updated_at_ms = $now RETURN NONE;
LET $context = type::record('media_source_membership', string::concat($service, '__', $media_id, '__', $subscription_id));
IF $context.service = NONE {
    CREATE $context SET service = $service, media_id = $media_id, source_subscription_id = $subscription_id,
        source_kind = $source_kind, source_url_snapshot = $subscription.source_url, source_title_snapshot = $subscription.title,
        evidence_kind = 'execution_gate_wp0283', created_at_ms = $now, updated_at_ms = $now RETURN NONE;
};
LET $associations = SELECT VALUE vv_id FROM media_source_association WHERE service = $service
    AND media_id = $media_id AND origin_kind = 'subscription' AND source_subscription_id = $subscription_id LIMIT 1;
IF array::len($associations) = 0 {
    CREATE type::record('media_source_association', $association_id) SET vv_id = $association_id,
        service = $service, media_id = $media_id, origin_kind = 'subscription',
        source_subscription_id = $subscription_id, source_job_id = $job_id, created_at_ms = $now RETURN NONE;
};
UPDATE provider_subscription_item SET job_id = $job_id, state = 'queued', queued_at_ms = $now, updated_at_ms = $now
    WHERE service = $service AND media_id = $media_id AND subscription_id = $subscription_id RETURN NONE;
LET $authorized = UPDATE playlist_exclusion SET restore_job_id = $job_id, restore_attempt_no = $attempt
    WHERE vv_id = $event_id AND service = $service AND media_id = $media_id
        AND (restored_at_ms = NONE OR restored_at_ms = NULL) RETURN AFTER;
IF array::len($authorized) != 1 { THROW 'The exact exclusion changed before authorization'; };
RETURN { queued: true };
"#;

fn ascii_folded_substring(query: &str) -> String {
    let mut pattern = String::from("~");
    for ch in query.trim().to_lowercase().chars() {
        if ch.is_ascii_lowercase() {
            pattern.push('[');
            pattern.push(ch);
            pattern.push(ch.to_ascii_uppercase());
            pattern.push(']');
        } else {
            pattern.push_str(&regex::escape(&ch.to_string()));
        }
    }
    pattern
}

fn read_params(service: &str, subscription_id: &str, query: &str, offset: u32, limit: u32) -> Value {
    json!({
        "service": service, "subscription_id": subscription_id, "literal_pattern": ascii_folded_substring(query),
        "limit": limit.clamp(1, 500), "offset": offset,
    })
}

#[derive(Deserialize)]
struct RestoreContext {
    owns_removal: bool,
    subscription: Option<RestoreSubscription>,
    removal: Option<RestoreEvent>,
    previous: Vec<Value>,
}

#[derive(Deserialize)]
struct RestoreSubscription {
    source_url: String,
    #[serde(default)]
    use_browser_cookies: Value,
    #[serde(default)]
    browser_cookie_source: Option<String>,
    #[serde(default)]
    preset_id: Option<String>,
}

#[derive(Deserialize)]
struct RestoreEvent {
    source_url: String,
    title: Option<String>,
}

pub(super) fn replacement_job(
    previous: &[Value], params: &str, batch: &str, track: &str, title: Option<&str>,
    item_id: Option<&str>, now: i64,
) -> Result<(String, u64, Value, Value), String> {
    if previous.len() > 1 {
        return Err("More than one job owns this replacement target.".into());
    }
    if let Some(previous) = previous.first() {
        if !matches!(previous["status"].as_str(), Some("failed" | "canceled" | "succeeded")) {
            return Err("A replacement download is already queued or running.".into());
        }
        let mut change = reopen(previous, params, &json!(batch), track, now)?;
        change["patch"]["media_retry_count"] = json!(0);
        if let Some(item_id) = item_id { change["patch"]["item_id"] = json!(item_id); }
        let job_id = change["job_id"].as_str().ok_or("Missing replacement job ID")?.to_string();
        let attempt = change["patch"]["attempt_no"].as_u64().ok_or("Missing replacement attempt")?;
        return Ok((job_id, attempt, Value::Null, change));
    }
    let job_id = Uuid::new_v4().to_string();
    let lane = if track.ends_with("_recurring") { "recurring" } else { "single" };
    let job = json!({
        "vv_id": job_id, "item_id": item_id, "batch_id": batch, "type": "download_direct_url",
        "status": "queued", "progress": 0.0, "params_json": params, "created_at_ms": now,
        // WP-0372: guarded; ADMIT_REPLACEMENT_JOB strips it (`$vv_job_text`).
        "logs_path": format!("logs/jobs/{job_id}.jsonl"), "target_title": title.map(crate::surreal_store_text::guard),
        "lane": lane, "track": track, "attempt_no": 1, "app_busy_attempts": 0, "media_retry_count": 0,
    });
    Ok((job_id, 1, job, Value::Null))
}

/// Removals exist for every lane with subscriptions of videos or posts.
fn exclusion_service(service: &str) -> Result<&'static str, String> {
    Ok(Provider::parse(service)?.name())
}

const LIFT_EXCLUSION: &str = r#"
BEGIN TRANSACTION;
LET $lifted = UPDATE playlist_exclusion SET restored_at_ms = $now, restored_by = 'operator'
    WHERE service = $service AND media_id = string::slice($media, 1)
        AND (restored_at_ms = NONE OR restored_at_ms = NULL) RETURN AFTER;
UPDATE provider_subscription_item SET state = 'discovered', updated_at_ms = $now
    WHERE service = $service AND media_id = string::slice($media, 1) AND state IN ['excluded', 'removed'] RETURN NONE;
RETURN { lifted: array::len($lifted) };
COMMIT;
"#;

/// The ended job of a video a running subscription lists, when the library has no record of it.
const LISTED_ENDED_JOB: &str = r#"
LET $media_id = string::slice($media, 1);
LET $lists = SELECT VALUE source_subscription_id FROM media_source_membership WITH INDEX idx_vv_search_membership_media
    WHERE media_id = $media_id AND service = $service;
LET $runs = $lists.any(|$id| fn::vv_subscription_state(string::concat($service, '_subscription'), $id) = 'runs');
LET $identity = type::record('media_source_identity', string::concat($service, '__', $media_id));
LET $jobs = SELECT <string>vv_id AS id, status, created_at_ms FROM job WITH INDEX idx_vv_job_target
    WHERE target_key = string::slice($target, 1) ORDER BY created_at_ms DESC LIMIT 1;
RETURN { job: IF $runs AND ($identity.library_item_id ?? '') = '' AND $jobs[0].status IN ['failed', 'canceled', 'succeeded'] {
    $jobs[0].id
} ELSE { NULL } };
"#;

impl SurrealTrial {
    /// Undoes the removal of one video, post or image by its address: it may be downloaded again,
    /// and a running subscription that lists it downloads it. Returns whether a removal was lifted.
    pub fn desktop_allow_downloads_again(&self, paths: &crate::paths::AppPaths, url: &str) -> Result<bool, String> {
        let source = canonical_media_source(url.trim()).ok_or("Provide the exact video, post or image address")?;
        let result: Value = {
            let _writer = self.lock_trial_work()?;
            decode_projection(self.query(LIFT_EXCLUSION, json!({
                "service": source.service, "media": format!("~{}", source.media_id), "now": now_ms(),
            }))?, "lifted")?
        };
        let lifted = result["lifted"].as_u64().unwrap_or(0) > 0;
        if lifted && Provider::parse(&source.service).is_ok() {
            self.readmit_listed_download(paths, &source)?;
        }
        Ok(lifted)
    }

    /// A refresh never queues a video that already has a job, so the ended job of a video that a
    /// running subscription lists is reopened. Without one the next refresh queues it.
    fn readmit_listed_download(&self, paths: &crate::paths::AppPaths, source: &CanonicalMediaSource) -> Result<(), String> {
        let Some(target) = download_target_key(&source.canonical_url, None) else { return Ok(()) };
        let rows = self.query(LISTED_ENDED_JOB, json!({
            "service": source.service, "media": format!("~{}", source.media_id), "target": format!("~{target}"),
        }))?;
        let Some(id) = rows.last().and_then(|row| row["job"].as_str()) else { return Ok(()) };
        if let Err(error) = self.desktop_reopen_allowed_again(paths, id) {
            // It cannot be queued now: it is tried like every failed download.
            eprintln!("Download {id} was allowed again but could not be queued: {error}");
            self.query(
                "UPDATE type::record('job', IF $uuid { $bound } ELSE { string::slice($bound, 1) }) SET
                    auto_retry_provider = $service, auto_retry_class = 'soon', auto_retry_not_before_ms = $now, auto_retry_count = 0
                    WHERE status = 'failed' RETURN NONE;",
                { let (bound, uuid) = crate::surreal_desktop_jobs::exact_id_binding(id);
                  json!({"bound":bound,"uuid":uuid,"service":source.service,"now":now_ms()}) },
            )?;
        }
        Ok(())
    }

    pub fn desktop_playlist_exclusion_page(
        &self, service: &str, subscription_id: &str, query: &str, excluded: bool, offset: u32, limit: u32,
    ) -> Result<PlaylistExclusionPage, String> {
        let rows = if excluded { EXCLUDED } else { AVAILABLE };
        let sql = format!(r#"
            BEGIN READ ONLY;
            {PLAYLIST_SEARCH}
            {rows}
            LET $items = SELECT * FROM $matched ORDER BY sort_at DESC, event_id DESC, media_id ASC LIMIT $limit START $offset;
            RETURN {{ items: $items, total: array::len($matched) }};
            COMMIT;
        "#);
        decode_projection(self.query(&sql, read_params(exclusion_service(service)?, subscription_id, query, offset, limit))?, "items")
    }

    pub fn desktop_playlist_exclusion_matching_ids(&self, service: &str, subscription_id: &str, query: &str) -> Result<Vec<String>, String> {
        let sql = format!(r#"
            BEGIN READ ONLY;
            {PLAYLIST_SEARCH}
            {AVAILABLE}
            RETURN {{ ids: array::sort(array::distinct($matched.map(|$item| $item.media_id))) }};
            COMMIT;
        "#);
        #[derive(serde::Deserialize)]
        struct MatchingIds { ids: Vec<String> }
        let result: MatchingIds = decode_projection(self.query(&sql, read_params(exclusion_service(service)?, subscription_id, query, 0, 1))?, "ids")?;
        Ok(result.ids)
    }

    pub fn desktop_library_removal_history(
        &self, subscription_id: &str, query: &str, offset: u32, limit: u32,
    ) -> Result<LibraryRemovalPage, String> {
        let sql = format!("BEGIN READ ONLY;\n{PLAYLIST_SEARCH}\n{REMOVAL_HISTORY}\nCOMMIT;");
        decode_projection(self.query(&sql, read_params("youtube", subscription_id, query, offset, limit))?, "items")
    }

    pub fn desktop_playlist_exclude_selected(
        &self, service: &str, subscription_id: &str, media_ids: &[String],
    ) -> Result<PlaylistExclusionReceipt, String> {
        let service = exclusion_service(service)?;
        if media_ids.is_empty() || media_ids.len() > 500 {
            return Err("select between 1 and 500 playlist videos per request".into());
        }
        #[derive(Deserialize)]
        struct Candidate { media_id: String, source_url: String }
        let candidates: Vec<Candidate> = super::decode_first(self.query(
            "SELECT media_id, source_url FROM provider_subscription_item WHERE service = $service \
             AND subscription_id = $subscription_id AND media_id IN $literal_media_ids.map(|$id| string::slice($id, 1));",
            json!({"service": service, "subscription_id": subscription_id,
                "literal_media_ids": media_ids.iter().map(|id| format!("~{id}")).collect::<Vec<_>>()}),
        )?)?;
        let candidates: HashMap<_, _> = candidates.into_iter().map(|row| (row.media_id, row.source_url)).collect();
        let mut seen = HashSet::new();
        let selections: Vec<_> = media_ids.iter().filter(|id| seen.insert(id.as_str())).map(|id| {
            let expected = candidates.get(id);
            let canonical = expected.and_then(|url| canonical_media_source(url))
                .filter(|source| source.service == service && source.media_id == *id);
            let target_key = canonical.as_ref().and_then(|source| download_target_key(&source.canonical_url, None));
            json!({
                "literal_media_id": format!("~{id}"), "source_url": expected.map(|url| format!("~{url}")),
                "canonical_url": canonical.map(|source| format!("~{}", source.canonical_url)),
                "target_key": target_key.map(|key| format!("~{key}")),
            })
        }).collect();
        let _writer = self.lock_trial_work()?;
        decode_projection(self.query(EXCLUDE_SELECTED, json!({
            "service": service, "subscription_id": subscription_id, "selections": selections, "now": now_ms(),
        }))?, "results")
    }

    /// Copy rules: a browser-cookie subscription is refused. Callers that know the profile use
    /// `desktop_playlist_restore_selected_in`.
    pub fn desktop_playlist_restore_selected(
        &self, service: &str, subscription_id: &str, selections: Vec<PlaylistRestoreSelection>,
    ) -> Result<PlaylistRestoreReceipt, String> {
        self.playlist_restore_selected(None, service, subscription_id, selections, false)
    }

    /// The installed profile restores a browser-cookie subscription's video like the SQLite
    /// desktop does; every copy, rehearsal and installed-profile proof keeps the refusal.
    pub fn desktop_playlist_restore_selected_in(
        &self, paths: &AppPaths, service: &str, subscription_id: &str, selections: Vec<PlaylistRestoreSelection>,
    ) -> Result<PlaylistRestoreReceipt, String> {
        let installed = !crate::surreal_desktop_localization::self_contained_profile(paths);
        self.playlist_restore_selected(Some(paths), service, subscription_id, selections, installed)
    }

    fn playlist_restore_selected(
        &self, paths: Option<&AppPaths>, service: &str, subscription_id: &str, selections: Vec<PlaylistRestoreSelection>, installed: bool,
    ) -> Result<PlaylistRestoreReceipt, String> {
        let service = exclusion_service(service)?;
        if selections.is_empty() || selections.len() > 500 {
            return Err("Select between 1 and 500 exclusions to restore.".into());
        }
        let subscription: Option<String> = super::decode_first(self.query(
            "SELECT VALUE vv_id FROM ONLY type::record(string::concat($service, '_subscription'), $subscription_id);",
            json!({"service": service, "subscription_id": subscription_id}),
        )?)?;
        if subscription.is_none() {
            return Err("Subscription no longer exists.".into());
        }
        let batch = Uuid::new_v4().to_string();
        let results = selections.into_iter().map(|selection| {
            let result = self.enqueue_playlist_restore_in(paths, service, subscription_id, &batch, &selection, installed);
            let (outcome, message) = match result {
                Ok(()) => ("queued", "Replacement queued. Exclusion remains until import succeeds.".into()),
                Err(error) => ("failed", error),
            };
            PlaylistRestoreResult { media_id: selection.media_id, outcome, message }
        }).collect();
        Ok(PlaylistRestoreReceipt { results })
    }

    /// The download target of the removed media, from the address the removal recorded.
    fn restore_target(&self, service: &str, selection: &PlaylistRestoreSelection) -> Result<String, String> {
        let rows = self.query(
            "SELECT VALUE source_url FROM playlist_exclusion WHERE vv_id = $event AND service = $service LIMIT 1;",
            json!({"event": selection.event_id, "service": service}),
        )?;
        rows.first().and_then(|rows| rows[0].as_str()).and_then(canonical_media_source)
            .and_then(|source| download_target_key(&source.canonical_url, None))
            .ok_or_else(|| "The removed video no longer has a valid canonical source.".into())
    }

    /// `paths` given (installed profile): a YouTube restore saves into the subscription's own
    /// folder, as the SQLite restore did (`youtube_subscription_output_dir`).
    pub(crate) fn enqueue_playlist_restore_in(
        &self, paths: Option<&AppPaths>, service: &str, subscription_id: &str, batch: &str,
        selection: &PlaylistRestoreSelection, installed: bool,
    ) -> Result<(), String> {
        // Read before the writer lock: the folder of the subscription.
        let saved_folder = match paths.filter(|_| installed && service == "youtube") {
            Some(paths) => Some(self.desktop_youtube_subscription_output(paths, subscription_id)?),
            None => None,
        };
        let _writer = self.lock_trial_work()?;
        let restore_target = self.restore_target(service, &selection)?;
        let selection_params = json!({
            "service": service, "literal_target": format!("~{restore_target}"),
            "subscription_id": subscription_id, "literal_media_id": format!("~{}", selection.media_id), "event_id": selection.event_id,
        });
        let lookup = format!(r#"
            BEGIN READ ONLY;
            {RESTORE_SCOPE}
            RETURN {{ owns_removal: $owns_removal, subscription: $subscription, removal: $removal, previous: $previous }};
            COMMIT;
        "#);
        let context: RestoreContext = decode_projection(self.query(&lookup, selection_params.clone())?, "owns_removal")?;
        let subscription = context.subscription.ok_or("Subscription no longer exists.")?;
        let browser_cookies = subscription.use_browser_cookies == true || subscription.use_browser_cookies == 1;
        if !installed && browser_cookies {
            return Err("The copied subscription requires an isolated YouTube sign-in before restore.".into());
        }
        let event = context.removal.filter(|_| context.owns_removal)
            .ok_or("Selected video has no active removal record for this subscription.")?;
        let source = canonical_media_source(&event.source_url)
            .filter(|source| source.service == service && source.media_id == selection.media_id)
            .ok_or("The removed video no longer has a valid canonical source.")?;
        let mut params = json!({
            "url": source.canonical_url, "canonical_source_url": source.canonical_url,
            "subscription_id": subscription_id, "provider": Provider::parse(service)?.adapter(),
            "playlist_restore_event_id": selection.event_id, "title": event.title,
        });
        if installed && browser_cookies {
            // As the SQLite restore: the job names the subscription's browser; the worker still
            // prefers the imported cookie, then the browser saved in Options.
            params["use_browser_cookies"] = json!(true);
            params["browser_cookie_source"] = json!(subscription.browser_cookie_source);
        }
        if service != "youtube" {
            params["auth_required"] = json!(browser_cookies);
        }
        if let Some(preset) = subscription.preset_id.as_deref().filter(|preset| !preset.trim().is_empty()) {
            params["preset_id"] = json!(preset);
        }
        if let Some(folder) = &saved_folder {
            params["output_dir"] = json!(folder);
        }
        let params = params.to_string();
        let now = now_ms();
        // The installed worker writes into a saved folder only for a destination-bound ticket.
        let track = format!("{service}_recurring");
        let (job_id, attempt, new_job, change) = replacement_job(
            &context.previous, &params, batch, &track, event.title.as_deref(), None, now,
        )?;
        let destination = match &saved_folder {
            Some(_) => Some(format!("~{}", u32::try_from(attempt).ok()
                .and_then(|attempt| copied_destination_binding(&params, attempt).ok().flatten())
                .ok_or("The subscription's folder is not a usable saved destination.")?)),
            None => None,
        };
        let mut mutation = selection_params;
        mutation.as_object_mut().ok_or("Invalid restore inputs")?.extend(json!({
            "now": now, "job_id": job_id, "attempt": attempt, "new_job": new_job, "change": change,
            "literal_source_url": format!("~{}", event.source_url),
            "literal_canonical_url": format!("~{}", source.canonical_url),
            "source_kind": source_membership_kind(&subscription.source_url, &source),
            "association_id": Uuid::new_v4().to_string(),
            "history_limit": crate::jobs::JOB_ATTEMPT_HISTORY_LIMIT,
            "installed_profile": installed, "literal_destination_sha256": destination,
        }).as_object().ok_or("Invalid restore mutation")?.clone());
        let ticket = if installed { INSTALLED_REPLACEMENT_TICKET } else { "" };
        let sql = crate::surreal_store_text::with_text(&format!("BEGIN TRANSACTION;\n{RESTORE_SCOPE}\n{RESTORE_ADMISSION}\n{ADMIT_REPLACEMENT_JOB}\n{ticket}\n{RESTORE_LINKAGE}\nCOMMIT;"));
        let result: Value = decode_projection(self.query(&sql, mutation)?, "queued")?;
        if result["queued"] != true {
            return Err("No replacement was queued. The exclusion remains active.".into());
        }
        Ok(())
    }
}
