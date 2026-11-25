//! Stop and resume a subscription, the same on every lane (operator rule 2026-11-25).
//!
//! A stopped subscription is not checked and nothing of it is downloaded until it is resumed. Its
//! queued work stays queued and waits; running work finishes; videos and records are kept. A
//! paused, archived or deleted subscription holds its queued work the same way. A download runs
//! anyway when another running subscription lists the same video.
//!
//! Waiting work is parked: its worker ticket leaves the dispatch queues and the job says why. The
//! claim parks what it must not start; stopping parks at once; resuming and the maintenance thread
//! release what may run again.

use serde::Serialize;
use serde_json::{json, Value};

use crate::surreal_desktop_jobs::exact_id_binding;
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::{now_ms, result_rows};

/// What a start of the application does to stopped subscriptions. Operator, 2026-11-25: "stopping a
/// subscription on any lane keeps the file and meta in db just doest update unless a restart
/// happens". Read as the restart of that subscription, so the application's own start leaves every
/// stopped subscription stopped. This is the only place that decides it.
const APPLICATION_START_RESTARTS_STOPPED_SUBSCRIPTIONS: bool = false;

pub(crate) const HELD_QUEUE: &str = "subscription_held";
const PAGE: usize = 200;

/// Parks one queued job. `$key`, `$state`, `$provider`, `$subscription` and `$now` are bound.
pub(crate) const PARK_FUNCTION: &str = r#"
DEFINE FUNCTION OVERWRITE fn::vv_park_job($key: any, $provider: string, $subscription: string, $state: string) {
    LET $ticket = type::record('trial_worker_ticket', $key);
    UPDATE $ticket SET held_dispatch_queue = dispatch_queue, dispatch_queue = 'subscription_held',
        held_provider = $provider, held_subscription = $subscription
        WHERE job_id != NONE AND dispatch_queue != 'subscription_held' RETURN NONE;
    UPDATE type::record('job', $key) SET wait_reason = string::concat('subscription_', $state)
        WHERE status = 'queued' RETURN NONE;
};
DEFINE FUNCTION OVERWRITE fn::vv_release_job($key: any) {
    UPDATE type::record('trial_worker_ticket', $key) SET dispatch_queue = held_dispatch_queue ?? 'standard',
        held_dispatch_queue = NONE, held_provider = NONE, held_subscription = NONE
        WHERE dispatch_queue = 'subscription_held' RETURN NONE;
    UPDATE type::record('job', $key) SET wait_reason = NONE WHERE wait_reason != NONE RETURN NONE;
};
"#;

/// The tracks whose queued jobs belong to subscriptions of a provider, and the parameter that
/// names the subscription.
fn scope(provider: &str) -> Result<(&'static str, &'static str, &'static str), String> {
    match provider {
        "youtube" => Ok(("youtube_subscription", "youtube_recurring", "subscription_id")),
        "instagram" => Ok(("instagram_subscription", "instagram_recurring", "subscription_id")),
        "tiktok" => Ok(("tiktok_subscription", "tiktok_recurring", "subscription_id")),
        "image" => Ok(("image_subscription", "image_archive", "source_subscription_id")),
        _ => Err("Choose youtube, instagram, tiktok or image".into()),
    }
}

#[derive(Debug, Serialize)]
pub struct SubscriptionStopReceipt {
    pub provider: String,
    pub id: String,
    pub stopped: bool,
    pub stopped_at_ms: Option<i64>,
    pub stopped_by: Option<String>,
    /// False when the subscription already was in that state.
    pub changed: bool,
    /// Queued jobs of the subscription that wait now.
    pub waiting_jobs: usize,
    /// Queued jobs that may run again.
    pub released_jobs: usize,
}

impl SurrealTrial {
    /// Applies `APPLICATION_START_RESTARTS_STOPPED_SUBSCRIPTIONS` once per start of the workers.
    pub(crate) fn stopped_subscriptions_at_application_start(&self) -> Result<(), String> {
        if !APPLICATION_START_RESTARTS_STOPPED_SUBSCRIPTIONS {
            return Ok(());
        }
        for provider in ["youtube", "instagram", "tiktok", "image"] {
            let (table, _, _) = scope(provider)?;
            let rows = self.query(&format!(
                "SELECT VALUE <string>vv_id FROM {table} WHERE (stopped_at_ms ?? NULL) != NULL;"), json!({}))?;
            for id in result_rows(&rows, 0)?.iter().filter_map(Value::as_str) {
                self.desktop_set_subscription_stopped(provider, id, false, "operator")?;
            }
        }
        Ok(())
    }

    /// Stops or resumes one subscription. `actor` is `operator` or `assistant`.
    pub fn desktop_set_subscription_stopped(
        &self, provider: &str, id: &str, stopped: bool, actor: &str,
    ) -> Result<SubscriptionStopReceipt, String> {
        let (table, _, _) = scope(provider)?;
        if !matches!(actor, "operator" | "assistant") {
            return Err("A subscription is stopped or resumed by the operator or the assistant".into());
        }
        let id = id.trim();
        if id.is_empty() {
            return Err("Provide an exact subscription ID".into());
        }
        let (bound, uuid) = exact_id_binding(id);
        let row = {
            let _guard = self.lock_trial_work()?;
            self.query(
                "BEGIN TRANSACTION;
                 LET $key = IF $uuid { $bound } ELSE { string::slice($bound, 1) };
                 LET $source = type::record($table, $key);
                 LET $was = ($source.stopped_at_ms ?? NULL) != NULL;
                 IF $source.vv_id != NONE AND $was != $stopped {
                    UPDATE $source SET stopped_at_ms = IF $stopped { $now } ELSE { NULL },
                        stopped_by = IF $stopped { $actor } ELSE { NULL },
                        resumed_at_ms = IF $stopped { resumed_at_ms } ELSE { $now },
                        resumed_by = IF $stopped { resumed_by } ELSE { $actor } RETURN NONE;
                 };
                 RETURN { stop_found: $source.vv_id != NONE, changed: $was != $stopped,
                    stopped_at_ms: $source.stopped_at_ms ?? NULL, stopped_by: $source.stopped_by ?? NULL };
                 COMMIT TRANSACTION;",
                json!({"table":table,"bound":bound,"uuid":uuid,"stopped":stopped,"actor":actor,"now":now_ms()}),
            )?.into_iter().find(|value| value.get("stop_found").is_some()).ok_or("Missing subscription stop receipt")?
        };
        if row["stop_found"] != true {
            return Err(format!("Subscription not found: {id}"));
        }
        let (waiting_jobs, released_jobs) = if stopped {
            (self.park_subscription_jobs(provider, id)?, 0)
        } else {
            let released = self.release_subscription_jobs(provider, id)?;
            (0, released)
        };
        Ok(SubscriptionStopReceipt {
            provider: provider.into(), id: id.into(), stopped,
            stopped_at_ms: row["stopped_at_ms"].as_i64(), stopped_by: row["stopped_by"].as_str().map(str::to_owned),
            changed: row["changed"] == true, waiting_jobs, released_jobs,
        })
    }

    /// Parks the queued jobs of a subscription that may not run; how many wait.
    fn park_subscription_jobs(&self, provider: &str, id: &str) -> Result<usize, String> {
        let (table, track, parameter) = scope(provider)?;
        let (bound, uuid) = exact_id_binding(id);
        let rows = self.query(
            "SELECT <string>vv_id AS id, type, params_json FROM job WITH INDEX idx_vv_job_track_status
                WHERE track = $track AND status = 'queued' AND string::contains(params_json ?? '', string::slice($needle, 1));",
            json!({"track":track,"needle":format!("~{id}")}),
        )?;
        let mut entries = Vec::new();
        for row in result_rows(&rows, 0)? {
            let Some(params) = row["params_json"].as_str().and_then(|raw| serde_json::from_str::<Value>(raw).ok()) else { continue };
            if params[parameter].as_str() != Some(id) { continue; }
            let Some(job) = row["id"].as_str() else { continue };
            let (bound, uuid) = exact_id_binding(job);
            let media = (row["type"] == "download_direct_url").then(|| params["canonical_source_url"].as_str()
                .or_else(|| params["url"].as_str()).and_then(crate::library::canonical_media_source)
                .map(|source| format!("~{}", source.media_id))).flatten();
            entries.push(json!({"bound":bound,"uuid":uuid,"media":media}));
        }
        let mut waiting = 0;
        for page in entries.chunks(PAGE) {
            let _guard = self.lock_trial_work()?;
            let result = self.query(
                "BEGIN TRANSACTION;
                 LET $source_id = IF $uuid { $bound } ELSE { string::slice($bound, 1) };
                 LET $name = <string>$source_id;
                 LET $state = fn::vv_subscription_state($table, $source_id);
                 LET $parked = $entries.map(|$entry| {
                    LET $key = IF $entry.uuid { $entry.bound } ELSE { string::slice($entry.bound, 1) };
                    LET $waits = IF $entry.media = NULL { IF $state IN ['runs', 'unknown'] { NONE } ELSE { $state } }
                        ELSE { fn::vv_download_waits($provider, $source_id, string::slice($entry.media, 1)) };
                    IF $waits = NONE OR type::record('job', $key).status != 'queued' { RETURN false; };
                    fn::vv_park_job($key, $provider, $name, $waits);
                    RETURN true;
                 });
                 RETURN { parked: array::len($parked.filter(|$done| $done)) };
                 COMMIT TRANSACTION;",
                json!({"table":table,"bound":bound,"uuid":uuid,"provider":provider,"entries":page}),
            )?;
            waiting += result.iter().find_map(|value| value.get("parked")).and_then(Value::as_u64).unwrap_or(0) as usize;
        }
        Ok(waiting)
    }

    /// Releases what waited for this subscription. The claim holds again what still may not run.
    fn release_subscription_jobs(&self, provider: &str, id: &str) -> Result<usize, String> {
        let mut released = 0;
        loop {
            let _guard = self.lock_trial_work()?;
            let result = self.query(
                "BEGIN TRANSACTION;
                 LET $name = string::slice($subscription, 1);
                 LET $keys = SELECT VALUE job_id FROM trial_worker_ticket WITH INDEX idx_vv_worker_ticket_dispatch_queue
                    WHERE dispatch_queue = 'subscription_held' AND held_provider = $provider AND held_subscription = $name LIMIT $page;
                 FOR $key IN $keys { fn::vv_release_job($key); };
                 RETURN { released: array::len($keys) };
                 COMMIT TRANSACTION;",
                json!({"provider":provider,"subscription":format!("~{id}"),"page":PAGE}),
            )?;
            let page = result.iter().find_map(|value| value.get("released")).and_then(Value::as_u64).unwrap_or(0) as usize;
            released += page;
            if page < PAGE { return Ok(released); }
        }
    }

    /// One bounded step of the maintenance thread: parked work that may run again is released, and
    /// migrated refreshes of subscriptions that may not run are parked. Returns the next cursor.
    pub(crate) fn reconcile_held_jobs(&self, cursor: &str) -> Result<String, String> {
        let held = self.query(
            "SELECT <string>job_id AS id, held_provider AS provider, held_subscription AS subscription
                FROM trial_worker_ticket WITH INDEX idx_vv_worker_ticket_dispatch_queue
                WHERE dispatch_queue = 'subscription_held' AND <string>job_id > string::slice($cursor, 1)
                ORDER BY id LIMIT $page;",
            json!({"cursor":format!("~{cursor}"),"page":PAGE}),
        )?;
        let held = result_rows(&held, 0)?;
        let next = if held.len() < PAGE { String::new() } else {
            held.last().and_then(|row| row["id"].as_str()).unwrap_or_default().to_owned()
        };
        let mut entries = Vec::new();
        for row in held {
            let (Some(id), Some(provider), Some(subscription)) =
                (row["id"].as_str(), row["provider"].as_str(), row["subscription"].as_str()) else { continue };
            let Ok((table, _, _)) = scope(provider) else { continue };
            let (bound, uuid) = exact_id_binding(id);
            let (source, source_uuid) = exact_id_binding(subscription);
            entries.push(json!({"bound":bound,"uuid":uuid,"table":table,"provider":provider,"source":source,"source_uuid":source_uuid}));
        }
        if !entries.is_empty() {
            let jobs = self.query(
                "SELECT <string>vv_id AS id, type, params_json FROM $ids.map(|$id| type::record('job',
                    IF $id.uuid { $id.bound } ELSE { string::slice($id.bound, 1) }));",
                json!({"ids":entries}),
            )?;
            let media: std::collections::HashMap<&str, String> = result_rows(&jobs, 0)?.iter().filter_map(|row| {
                let params: Value = serde_json::from_str(row["params_json"].as_str()?).ok()?;
                let source = (row["type"] == "download_direct_url").then(|| params["canonical_source_url"].as_str()
                    .or_else(|| params["url"].as_str()).and_then(crate::library::canonical_media_source)).flatten()?;
                Some((row["id"].as_str()?, format!("~{}", source.media_id)))
            }).collect();
            for (entry, row) in entries.iter_mut().zip(held) {
                entry["media"] = json!(row["id"].as_str().and_then(|id| media.get(id)));
            }
            let _guard = self.lock_trial_work()?;
            self.query(
                "BEGIN TRANSACTION;
                 FOR $entry IN $entries {
                    LET $key = IF $entry.uuid { $entry.bound } ELSE { string::slice($entry.bound, 1) };
                    LET $source_id = IF $entry.source_uuid { $entry.source } ELSE { string::slice($entry.source, 1) };
                    LET $state = fn::vv_subscription_state($entry.table, $source_id);
                    LET $waits = IF $entry.media = NULL { IF $state IN ['runs', 'unknown'] { NONE } ELSE { $state } }
                        ELSE { fn::vv_download_waits($entry.provider, $source_id, string::slice($entry.media, 1)) };
                    IF $waits = NONE OR type::record('job', $key).status != 'queued' { fn::vv_release_job($key); }
                    ELSE {
                        UPDATE type::record('job', $key) SET wait_reason = string::concat('subscription_', $waits)
                            WHERE wait_reason != string::concat('subscription_', $waits) RETURN NONE;
                    };
                 };
                 COMMIT TRANSACTION;",
                json!({"entries":entries}),
            )?;
        }
        // A migrated or scheduled YouTube refresh is never offered while its subscription may not
        // run, so no claim parks it.
        let _guard = self.lock_trial_work()?;
        self.query(
            "BEGIN TRANSACTION;
             LET $rows = SELECT job_id, legacy_youtube_refresh.source_id AS source_id, legacy_youtube_refresh.manual_order AS manual
                FROM trial_worker_ticket WITH INDEX idx_vv_worker_ticket_dispatch_queue WHERE dispatch_queue = 'copied_refresh'
                    AND type::record('job', job_id).status = 'queued';
             FOR $row IN $rows {
                LET $state = fn::vv_subscription_state('youtube_subscription', $row.source_id);
                IF $state IN ['stopped', 'deleted'] OR ($state = 'paused' AND ($row.manual = NULL OR $row.manual = NONE)) {
                    fn::vv_park_job($row.job_id, 'youtube', <string>$row.source_id, $state);
                };
             };
             COMMIT TRANSACTION;",
            json!({}),
        )?;
        Ok(next)
    }
}
