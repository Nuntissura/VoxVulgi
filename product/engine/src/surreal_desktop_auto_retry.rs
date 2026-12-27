//! Failed downloads try again (operator rule 2026-11-25).
//!
//! The worker stores the next try with a failed download. This scheduler, on the queue maintenance
//! thread, reopens due ones as the same job through the same checks as Jobs > Retry, after the
//! newer videos, at most one per provider and minute. It never reopens what the operator canceled,
//! removed, deleted or stopped, nor a video that has a library record.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::paths::AppPaths;
use crate::provider_retry_rules::{classify_failure, spread_ms, ProviderFailure, RetryKind, DAY_MS, HOUR_MS, MINUTE_MS};
use crate::surreal_desktop_restore_retry::RestoreState;
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_providers::{Provider, INSTAGRAM_DISCOVERY};
use crate::surreal_trial_work_store::{now_ms, result_rows, TrialWork};

/// Reopened downloads of one provider per day.
const DAILY_LIMIT: u64 = 200;
/// Of those that are gone or private, which rarely come back, this many per day beside the others.
const UNAVAILABLE_DAILY_LIMIT: u64 = 20;
/// What can work again goes first; what is gone or private comes last.
const KINDS: [RetryKind; 6] = [
    RetryKind::Local, RetryKind::Soon, RetryKind::SignIn, RetryKind::Challenge, RetryKind::Blocked, RetryKind::Unavailable,
];
/// Nothing is reopened while this many downloads of the provider can run.
const QUEUED_LIMIT: usize = 5;
/// Queued jobs looked at for that; more jobs than this that cannot run hold nothing back.
pub(crate) const QUEUED_SCAN: usize = 1_000;
/// Due jobs looked at in one pass, and how far a job that may not run now is put back.
const CANDIDATES: usize = 25;
const PUT_BACK_MS: i64 = HOUR_MS;
/// The failures of earlier builds enter over this time.
const BACKLOG_SPREAD_MS: i64 = 7 * DAY_MS;
const BACKLOG_PAGE: usize = 200;
const BACKLOG_STEP: Duration = Duration::from_secs(2);

/// The index of 9e3025b, which nothing reads any more, is removed; no row changes.
pub(crate) const INDEXES: &str = "
REMOVE INDEX IF EXISTS idx_vv_job_auto_retry ON job;
DEFINE INDEX IF NOT EXISTS idx_vv_job_auto_retry_kind ON job FIELDS auto_retry_provider, auto_retry_class, auto_retry_not_before_ms CONCURRENTLY;
DEFINE INDEX IF NOT EXISTS idx_vv_job_track_status ON job FIELDS track, status CONCURRENTLY;
";

const INDEX_NAMES: [&str; 2] = ["idx_vv_job_auto_retry_kind", "idx_vv_job_track_status"];

fn built_key(index: &str) -> String {
    format!("index_built_{index}")
}

pub(crate) const DUE: &str = "
SELECT <string>vv_id AS id, type, status, track, lane, params_json, attempt_no, auto_retry_class, auto_retry_count ?? 0 AS retries
FROM job WITH INDEX idx_vv_job_auto_retry_kind
WHERE auto_retry_provider = $provider AND auto_retry_class = $class AND auto_retry_not_before_ms > 0 AND auto_retry_not_before_ms <= $now
ORDER BY auto_retry_not_before_ms LIMIT $limit;
";

/// Queued or running jobs of a track that can run: with the ticket of their current attempt, and
/// not waiting for their subscription. A bounded read of a queue of any size.
pub(crate) const QUEUED: &str = "
SELECT VALUE attempt_no FROM (
    SELECT attempt_no, wait_reason, type::record('trial_worker_ticket', vv_id).* AS ticket
    FROM job WITH INDEX idx_vv_job_track_status WHERE track = $track AND status = $status LIMIT $scan
) WHERE ticket.attempt_no = attempt_no AND ticket.dispatch_queue != 'subscription_held' LIMIT $limit;
";

pub(crate) const LATER: &str = "
SELECT VALUE <string>vv_id FROM job WITH INDEX idx_vv_job_auto_retry_kind
WHERE auto_retry_provider = $provider AND auto_retry_class = $class AND auto_retry_not_before_ms > $after
ORDER BY auto_retry_not_before_ms LIMIT $limit;
";

const CAP: &str = "
UPDATE job WITH INDEX idx_vv_job_auto_retry_kind SET auto_retry_not_before_ms = $latest
WHERE auto_retry_provider = $provider AND auto_retry_class = $class AND auto_retry_not_before_ms > $latest RETURN NONE;
";

/// Whether a download may be tried again by itself. Also the claim's question for queued work.
pub(crate) const SUBSCRIPTION_FUNCTIONS: &str = r#"
DEFINE FUNCTION OVERWRITE fn::vv_subscription_state($table: string, $id: any) {
    IF $id = NONE OR $id = NULL { RETURN 'unknown'; };
    LET $direct = type::record($table, $id);
    -- A migrated row stores the ID as text; the subscription may be keyed by the UUID itself.
    LET $source = IF $direct.vv_id = NONE AND type::is_string($id) AND string::is_uuid($id) {
        type::record($table, <uuid>$id)
    } ELSE { $direct };
    IF $source.vv_id = NONE { RETURN 'unknown'; };
    IF ($source.stopped_at_ms ?? NULL) != NULL { RETURN 'stopped'; };
    IF 'deleted' IN [$source.lifecycle_status, $source.manual_status, $source.subscription_status, $source.source_status] {
        RETURN 'deleted';
    };
    IF $source.active IN [0, false] { RETURN 'paused'; };
    RETURN 'runs';
};
-- NONE when a download of this subscription may run, else why it waits. Another running
-- subscription that lists the same video keeps it running.
DEFINE FUNCTION OVERWRITE fn::vv_download_waits($provider: string, $id: any, $media_id: string) {
    LET $table = string::concat($provider, '_subscription');
    LET $state = fn::vv_subscription_state($table, $id);
    IF $state IN ['runs', 'unknown'] { RETURN NONE; };
    LET $others = SELECT VALUE source_subscription_id FROM media_source_membership WITH INDEX idx_vv_search_membership_media
        WHERE media_id = $media_id AND service = $provider;
    IF $others.any(|$other| fn::vv_subscription_state($table, $other) = 'runs') { RETURN NONE; };
    RETURN $state;
};
"#;

/// Why a failed download is not tried again, or not now: the stop of its subscription.
const BLOCKED: &str = r#"
LET $media_id = string::slice($media, 1);
LET $identity = type::record('media_source_identity', string::concat($service, '__', $media_id));
LET $canonical = string::slice($url, 1);
LET $excluded = SELECT VALUE vv_id FROM playlist_exclusion WITH INDEX idx_vv_playlist_exclusion
    WHERE service = $service AND media_id = $media_id AND (restored_at_ms = NONE OR restored_at_ms = NULL) LIMIT 1;
LET $saved = SELECT VALUE vv_id FROM library_item WITH INDEX idx_vv_library_uri WHERE source_uri = $canonical LIMIT 1;
RETURN IF array::len($excluded) > 0 { 'removed' }
    ELSE IF ($identity.library_item_id ?? '') != '' OR array::len($saved) > 0 { 'library_record' }
    ELSE IF $subscription != NULL { fn::vv_download_waits($service, $subscription, $media_id) }
    ELSE { NONE };
"#;

/// The providers a retry is counted and paced by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RetryProvider {
    Site(Provider),
    Direct,
    Images,
}

impl RetryProvider {
    pub(crate) const ALL: [Self; 5] = [
        Self::Site(Provider::Youtube), Self::Site(Provider::Instagram), Self::Site(Provider::Tiktok),
        Self::Direct, Self::Images,
    ];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Site(provider) => provider.name(),
            Self::Direct => "direct",
            Self::Images => "images",
        }
    }

    fn site(self) -> Option<Provider> {
        match self {
            Self::Site(provider) => Some(provider),
            _ => None,
        }
    }

    fn tracks(self) -> Vec<String> {
        match self {
            Self::Site(provider) => vec![format!("{}_single", provider.name()), format!("{}_recurring", provider.name())],
            Self::Direct => vec!["other_video".into()],
            Self::Images => vec!["image_archive".into()],
        }
    }

    /// The provider of a download; `None` for work that has its own schedule or is no download.
    pub(crate) fn of(kind: &str, track: &str, lane: &str) -> Option<Self> {
        match kind {
            // The track of an Instagram download stored by an older SQLite application.
            "download_direct_url" if track == "instagram" => Some(Self::Site(Provider::Instagram)),
            "download_direct_url" | INSTAGRAM_DISCOVERY => Self::ALL.into_iter()
                .find(|provider| *provider != Self::Images && provider.tracks().iter().any(|known| known == track)),
            "download_image_batch" if lane != "recurring" => Some(Self::Images),
            _ => None,
        }
    }
}

/// What the worker stores with a failed download; `None` for work that is not tried again here.
pub(crate) fn stored_retry(work: &TrialWork, failure: &ProviderFailure, lane: &str) -> Option<Value> {
    if work.params["sb_owner"].is_string() { return None; } // WP-0367 decision no-retry: no automatic retry of a Sourcebook job
    let provider = RetryProvider::of(&work.kind, &work.track, lane)?;
    Some(json!({
        "provider": provider.name(), "kind": failure.kind.name(), "waits": failure.kind.download_waits_ms(),
        "counted": counted(failure.kind), "spread": spread_ms(&format!("{}:{}", work.id, work.attempt), 10 * MINUTE_MS),
    }))
}

/// A refusal waits for the provider and is not counted as a try.
fn counted(kind: RetryKind) -> bool {
    !matches!(kind, RetryKind::Blocked | RetryKind::Challenge)
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct AutoRetryPass {
    pub reopened: Vec<String>,
}

impl SurrealTrial {
    /// Defines the indexes the retries read. A build that the end of an earlier run cut off never
    /// ends by itself: SurrealDB 4.0.1 goes on reporting it as `indexing` and refuses every write to
    /// the jobs ("currently building"). An index without the mark of a whole build, or that is not
    /// ready at a start, is built again, once per connection. An index this connection defined is
    /// being built by it already: a rebuild during that first build is refused ("currently building").
    /// Runs before anything writes a job.
    pub fn prepare_auto_retry(&self) -> Result<(), String> {
        let _phase = self.startup_phase("job index preparation");
        let before = self.query("INFO FOR TABLE job;", json!({}))?;
        let known: Vec<&str> = INDEX_NAMES.into_iter()
            .filter(|index| before.first().is_some_and(|table| table["indexes"][*index].is_string())).collect();
        self.query(INDEXES, json!({}))?;
        {
            let mut building = self.auto_retry_rebuilt.lock().map_err(|_| "Index preparation lock poisoned")?;
            for index in INDEX_NAMES.into_iter().filter(|index| !known.contains(index)) {
                if !building.contains(&index) { building.push(index); }
            }
        }
        for (index, state) in self.auto_retry_index_states()? {
            let rebuilt = self.auto_retry_rebuilt.lock().map_err(|_| "Index preparation lock poisoned")?.contains(&index);
            if !rebuilt && known.contains(&index) && (state != "ready" || !self.auto_retry_index_built(index)?) {
                self.auto_retry_rebuilt.lock().map_err(|_| "Index preparation lock poisoned")?.push(index);
                let _guard = self.lock_trial_work()?;
                self.query("DELETE type::record('meta', $key) RETURN NONE;", json!({"key":built_key(index)}))?;
                self.query(&format!("REBUILD INDEX IF EXISTS {index} ON job CONCURRENTLY;"), json!({}))?;
            }
        }
        Ok(())
    }

    fn auto_retry_index_states(&self) -> Result<Vec<(&'static str, String)>, String> {
        INDEX_NAMES.into_iter().map(|index| {
            let rows = self.query(&format!("INFO FOR INDEX {index} ON job;"), json!({}))?;
            Ok((index, rows.first().and_then(|row| row["building"]["status"].as_str()).unwrap_or_default().to_owned()))
        }).collect()
    }

    fn auto_retry_index_built(&self, index: &str) -> Result<bool, String> {
        let mark = self.query("SELECT VALUE value FROM ONLY type::record('meta', $key);", json!({"key":built_key(index)}))?;
        Ok(mark.first().and_then(Value::as_str) == Some("1"))
    }

    /// How a read of jobs by track and status may go: through its index once that was built whole,
    /// before then past it. A build that an earlier run cut off holds only part of the jobs, and the
    /// planner would read it by itself.
    pub(crate) fn job_track_status_read(&self) -> &'static str {
        if self.auto_retry_indexes_ready().unwrap_or(false) { "WITH INDEX idx_vv_job_track_status" } else { "WITH NOINDEX" }
    }

    /// Writes the mark of a whole build once both indexes are seen ready, with or without queue
    /// workers, so the next start builds nothing again. Whether that happened within `deadline`.
    pub fn mark_auto_retry_indexes_when_built(&self, deadline: Duration) -> Result<bool, String> {
        let until = std::time::Instant::now() + deadline;
        loop {
            if self.auto_retry_indexes_ready()? { return Ok(true); }
            if std::time::Instant::now() >= until { return Ok(false); }
            std::thread::sleep(Duration::from_secs(5).min(deadline));
        }
    }

    /// Whether both indexes were built whole. The mark is written once a build that this run of the
    /// server started, or a whole one before it, was seen to be ready.
    pub(crate) fn auto_retry_indexes_ready(&self) -> Result<bool, String> {
        let states = self.auto_retry_index_states()?;
        if states.iter().any(|(_, state)| state != "ready") { return Ok(false); }
        for (index, _) in states {
            if !self.auto_retry_index_built(index)? {
                let _guard = self.lock_trial_work()?;
                self.query("UPSERT type::record('meta', $key) SET key=$key, value='1' RETURN NONE;", json!({"key":built_key(index)}))?;
            }
        }
        Ok(true)
    }

    /// One pass: at most one reopened download per provider.
    pub(crate) fn auto_retry_pass(&self, paths: &AppPaths, now: i64) -> Result<AutoRetryPass, String> {
        let mut pass = AutoRetryPass::default();
        let state = self.query(
            "RETURN {
                runs: meta:surreal_desktop_dispatch_allowed.value = '1'
                    AND string::lowercase(string::trim(meta:jobs_queue_paused.value ?? '0')) NOT IN ['1', 'true']
                    AND string::lowercase(string::trim(meta:trial_worker_paused.value ?? '0')) NOT IN ['1', 'true'],
                recurring: string::lowercase(string::trim(meta:jobs_recurring_paused.value ?? '0')) NOT IN ['1', 'true']
            };", json!({}))?;
        if state.first().is_none_or(|state| state["runs"] != true) || !self.auto_retry_indexes_ready()? {
            return Ok(pass);
        }
        let recurring = state[0]["recurring"] == true;
        for provider in RetryProvider::ALL {
            if let Some(id) = self.auto_retry_provider(paths, provider, recurring, now)? {
                pass.reopened.push(id);
            }
        }
        Ok(pass)
    }

    fn auto_retry_provider(
        &self, paths: &AppPaths, provider: RetryProvider, recurring: bool, now: i64,
    ) -> Result<Option<String>, String> {
        let last_key = format!("auto_retry_last_{}", provider.name());
        let day_keys = [format!("auto_retry_day_{}", provider.name()), format!("auto_retry_day_unavailable_{}", provider.name())];
        let saved = self.query(
            "RETURN [type::record('meta', $last).value, type::record('meta', $day).value, type::record('meta', $unavailable).value];",
            json!({"last":last_key,"day":day_keys[0],"unavailable":day_keys[1]}),
        )?;
        let last = saved.first().and_then(|row| row[0].as_str()).and_then(|value| value.parse::<i64>().ok()).unwrap_or(0);
        if last <= now && now.saturating_sub(last) < MINUTE_MS {
            return Ok(None);
        }
        let today = now.div_euclid(DAY_MS);
        let done = [1, 2].map(|index| saved.first().and_then(|row| row[index].as_str()).and_then(|value| value.split_once(':'))
            .filter(|(day, _)| day.parse::<i64>() == Ok(today))
            .and_then(|(_, count)| count.parse::<u64>().ok()).unwrap_or(0));
        let left = |kind: RetryKind| if kind == RetryKind::Unavailable { done[1] < UNAVAILABLE_DAILY_LIMIT } else { done[0] < DAILY_LIMIT };
        if !KINDS.into_iter().any(left) || !self.auto_retry_provider_open(paths, provider, now)? {
            return Ok(None);
        }
        let mut due = Vec::new();
        for kind in KINDS.into_iter().filter(|kind| left(*kind)) {
            let rows = self.query(DUE, json!({"provider":provider.name(),"class":kind.name(),"now":now,"limit":CANDIDATES - due.len()}))?;
            due.extend(result_rows(&rows, 0)?.iter().cloned());
            if due.len() >= CANDIDATES { break; }
        }
        for job in &due {
            let id = job["id"].as_str().ok_or("Retry candidate has no job ID")?;
            if job["status"] != "failed" {
                self.set_auto_retry(id, None, None)?;
                continue;
            }
            if !recurring && job["lane"] == "recurring" {
                continue;
            }
            match self.auto_retry_block(provider, job)?.as_deref() {
                None => {}
                Some(reason @ ("removed" | "library_record" | "missing_url")) => {
                    self.end_auto_retry(id, reason)?;
                    continue;
                }
                // The subscription is stopped, paused or deleted: looked at again later.
                Some(_) => {
                    self.set_auto_retry(id, Some(now.saturating_add(PUT_BACK_MS)), None)?;
                    continue;
                }
            }
            let kind = job["auto_retry_class"].as_str().and_then(RetryKind::parse).unwrap_or(RetryKind::Soon);
            let budget = usize::from(kind == RetryKind::Unavailable);
            let retries = job["retries"].as_i64().unwrap_or(0).saturating_add(i64::from(counted(kind)));
            match self.desktop_auto_retry_job(paths, id, retries) {
                Ok(()) => {
                    let _guard = self.lock_trial_work()?;
                    self.query(
                        "UPSERT type::record('meta', $last) SET key=$last, value=$now RETURN NONE;
                         UPSERT type::record('meta', $day) SET key=$day, value=$count RETURN NONE;",
                        json!({"last":last_key,"day":day_keys[budget],"now":now.to_string(),
                            "count":format!("{today}:{}", done[budget] + 1)}),
                    )?;
                    return Ok(Some(id.to_owned()));
                }
                Err(error) if error == crate::surreal_desktop_jobs::NEEDS_YOUTUBE_SIGN_IN => {
                    self.set_auto_retry(id, Some(now.saturating_add(RetryKind::SignIn.refresh_wait_ms(1))), None)?;
                    self.state_wait(id, "sign_in_needed")?;
                }
                Err(error) => {
                    let stored = self.inspect_job(id).and_then(|inspected| self.migrated_refusal(paths, &inspected["job"]))?;
                    if let Some(reason) = stored {
                        self.end_auto_retry(id, reason)?;
                        continue;
                    }
                    // The checks of Jobs > Retry refused it: the next look is a day away.
                    eprintln!("Automatic retry of {id} was refused: {error}");
                    self.set_auto_retry(id, Some(now.saturating_add(DAY_MS)), None)?;
                }
            }
        }
        Ok(None)
    }

    /// Fewer than five downloads wait, and the provider is not waiting. After a wait, with nothing
    /// queued or running, one download may become the canary.
    fn auto_retry_provider_open(&self, paths: &AppPaths, provider: RetryProvider, now: i64) -> Result<bool, String> {
        let mut queued = 0;
        let mut running = 0;
        for track in provider.tracks() {
            for (status, count) in [("queued", &mut queued), ("running", &mut running)] {
                let rows = self.query(QUEUED, json!({"track":track,"status":status,"limit":QUEUED_LIMIT,"scan":QUEUED_SCAN}))?;
                *count += result_rows(&rows, 0)?.len();
            }
        }
        if queued >= QUEUED_LIMIT {
            return Ok(false);
        }
        let due = match provider {
            RetryProvider::Site(Provider::Youtube) => {
                if crate::provider_start_gate::provider_startup_pending(paths, Provider::Youtube) { return Ok(false); }
                let Ok(fingerprint) = crate::jobs::surreal_youtube_auth_fingerprint(paths) else { return Ok(false) };
                self.provider_wait_end(
                    Provider::Youtube, crate::youtube_protection::POLICY_STATE_OPERATION, &fingerprint)?
            }
            RetryProvider::Site(provider) => {
                if crate::provider_start_gate::provider_startup_pending(paths, provider) { return Ok(false); }
                use crate::surreal_trial_work_store::{PROVIDER_GATE_OPERATION, PROVIDER_GATE_SCOPE};
                self.provider_wait_end(provider, PROVIDER_GATE_OPERATION, PROVIDER_GATE_SCOPE)?
            }
            _ => None,
        };
        Ok(match due {
            None => true,
            Some(due) => due <= now && queued == 0 && running == 0,
        })
    }

    /// The end of the running wait of a scope, also when it has passed and its canary has not run.
    fn provider_wait_end(&self, provider: Provider, operation: &str, fingerprint: &str) -> Result<Option<i64>, String> {
        let rows = self.query(
            "RETURN fn::vv_provider_policy($provider, $operation, string::slice($scope, 1), '');",
            json!({"provider":provider.name(),"operation":operation,"scope":format!("~{fingerprint}")}),
        )?;
        let policy = rows.first().ok_or("Missing provider wait state")?;
        Ok((policy["mode"] == "cooldown").then(|| policy["due"].as_i64().unwrap_or(i64::MAX)))
    }

    fn auto_retry_block(&self, provider: RetryProvider, job: &Value) -> Result<Option<String>, String> {
        let params: Value = job["params_json"].as_str().and_then(|raw| serde_json::from_str(raw).ok()).unwrap_or(Value::Null);
        if job["type"] != "download_direct_url" {
            return Ok(None);
        }
        match self.restore_state(job["id"].as_str().unwrap_or_default(), &params)? {
            Some(RestoreState::Ended(reason)) => return Ok(Some(reason.into())),
            // A restore undoes the removal or deletion; only its subscription can hold it.
            Some(RestoreState::Pending) => {
                let (Some(site), Some(id)) = (provider.site(), params["subscription_id"].as_str()) else { return Ok(None) };
                let (bound, uuid) = crate::surreal_desktop_jobs::exact_id_binding(id);
                let state = self.query(
                    "RETURN fn::vv_subscription_state($table, IF $uuid { $bound } ELSE { string::slice($bound, 1) });",
                    json!({"table":site.table(),"bound":bound,"uuid":uuid}),
                )?;
                return Ok(state.first().and_then(Value::as_str).filter(|state| !matches!(*state, "runs" | "unknown")).map(str::to_owned));
            }
            Some(RestoreState::Lifted) | None => {}
        }
        let Some(source) = params["canonical_source_url"].as_str().or_else(|| params["url"].as_str())
            .and_then(crate::library::canonical_media_source) else { return Ok(None) };
        let subscription = provider.site().and(params["subscription_id"].as_str());
        let result = self.query(BLOCKED, json!({
            "service":source.service,"media":format!("~{}", source.media_id),"url":format!("~{}", source.canonical_url),
            "subscription":subscription,
        }))?;
        Ok(result.last().and_then(Value::as_str).map(str::to_owned))
    }

    /// Sets the next look at a failed job, or ends its automatic retries with the reason.
    fn set_auto_retry(&self, id: &str, not_before: Option<i64>, ended: Option<&str>) -> Result<(), String> {
        let (bound, uuid) = crate::surreal_desktop_jobs::exact_id_binding(id);
        let _guard = self.lock_trial_work()?;
        self.query(
            "LET $key = IF $uuid { $bound } ELSE { string::slice($bound, 1) };
             UPDATE type::record('job', $key) SET auto_retry_not_before_ms = $not_before,
                auto_retry_provider = IF $not_before = NULL { NULL } ELSE { auto_retry_provider },
                auto_retry_class = IF $ended = NULL { auto_retry_class } ELSE { string::concat('ended:', $ended) }
                WHERE vv_id != NONE RETURN NONE;",
            json!({"bound":bound,"uuid":uuid,"not_before":not_before,"ended":ended}),
        ).map(|_| ())
    }

    /// Ends the automatic retries of a failed job with the reason the window shows.
    pub(crate) fn end_auto_retry(&self, id: &str, reason: &str) -> Result<(), String> {
        self.set_auto_retry(id, None, Some(reason))
    }

    /// What a start of the application may have mended is due again, one per minute and provider,
    /// at most a day's worth; what waits for a provider or is gone keeps its time.
    pub(crate) fn auto_retry_after_start(&self, now: i64, kind: RetryKind) -> Result<usize, String> {
        let mut moved = 0;
        for provider in RetryProvider::ALL {
            let first = now.saturating_add(2 * MINUTE_MS);
            let rows = self.query(LATER, json!({"provider":provider.name(),"class":kind.name(),"limit":DAILY_LIMIT,
                "after":first.saturating_add(3 * MINUTE_MS)}))?;
            let ids: Vec<&str> = result_rows(&rows, 0)?.iter().filter_map(Value::as_str).collect();
            for (order, id) in ids.iter().enumerate() {
                let due = first.saturating_add((order as i64).saturating_mul(MINUTE_MS)).saturating_add(spread_ms(id, MINUTE_MS));
                self.set_auto_retry_before(id, due)?;
            }
            moved += ids.len();
        }
        Ok(moved)
    }

    /// Moves a next look forward, never back.
    fn set_auto_retry_before(&self, id: &str, due: i64) -> Result<(), String> {
        let (bound, uuid) = crate::surreal_desktop_jobs::exact_id_binding(id);
        let _guard = self.lock_trial_work()?;
        self.query(
            "LET $key = IF $uuid { $bound } ELSE { string::slice($bound, 1) };
             UPDATE type::record('job', $key) SET auto_retry_not_before_ms = $due
                WHERE status = 'failed' AND auto_retry_not_before_ms > $due RETURN NONE;",
            json!({"bound":bound,"uuid":uuid,"due":due}),
        ).map(|_| ())
    }

    /// Why a failed job is not reopened now, beside its next look.
    fn state_wait(&self, id: &str, reason: &str) -> Result<(), String> {
        let (bound, uuid) = crate::surreal_desktop_jobs::exact_id_binding(id);
        let _guard = self.lock_trial_work()?;
        self.query(
            "LET $key = IF $uuid { $bound } ELSE { string::slice($bound, 1) };
             UPDATE type::record('job', $key) SET wait_reason = $reason WHERE status = 'failed' RETURN NONE;",
            json!({"bound":bound,"uuid":uuid,"reason":reason}),
        ).map(|_| ())
    }

    /// A stored time beyond the longest wait of its kind came from a wrong clock.
    pub(crate) fn cap_auto_retries(&self, now: i64) -> Result<(), String> {
        if !self.auto_retry_indexes_ready()? { return Ok(()); }
        for provider in RetryProvider::ALL {
            for kind in KINDS {
                let latest = now.saturating_add(kind.longest_download_wait_ms());
                let rows = self.query(LATER, json!({"provider":provider.name(),"class":kind.name(),"after":latest,"limit":1}))?;
                if !result_rows(&rows, 0)?.is_empty() {
                    let _guard = self.lock_trial_work()?;
                    self.query(CAP, json!({"provider":provider.name(),"class":kind.name(),"latest":latest}))?;
                }
            }
        }
        Ok(())
    }

    /// The failed downloads of earlier builds that have no next try yet.
    pub(crate) fn auto_retry_backlog(&self) -> Result<Vec<String>, String> {
        let mut ids = Vec::new();
        for kind in ["download_direct_url", INSTAGRAM_DISCOVERY, "download_image_batch"] {
            let rows = self.query(
                "SELECT VALUE <string>vv_id FROM job WITH INDEX idx_vv_job_type_status_created
                    WHERE type = $kind AND status = 'failed' AND auto_retry_class = NONE;",
                json!({"kind":kind}),
            )?;
            ids.extend(result_rows(&rows, 0)?.iter().filter_map(Value::as_str).map(str::to_owned));
        }
        Ok(ids)
    }

    pub(crate) fn auto_retry_admit_backlog(&self, paths: &AppPaths, ids: &[String], now: i64) -> Result<(), String> {
        let bound = |id: &str| {
            let (bound, uuid) = crate::surreal_desktop_jobs::exact_id_binding(id);
            json!({"bound":bound,"uuid":uuid})
        };
        let rows = self.query(
            "SELECT <string>vv_id AS id, vv_id, vv_sqlite_rowid, type, track, lane, error, status, attempt_no, created_at_ms,
                batch_id, target_key, params_json FROM $ids.map(|$id| type::record('job',
                IF $id.uuid { $id.bound } ELSE { string::slice($id.bound, 1) })) WHERE status = 'failed';",
            json!({"ids":ids.iter().map(|id| bound(id)).collect::<Vec<_>>()}),
        )?;
        let mut entries = Vec::new();
        for row in result_rows(&rows, 0)? {
            let (Some(id), Some(kind), Some(track)) = (row["id"].as_str(), row["type"].as_str(), row["track"].as_str()) else { continue };
            let mut entry = bound(id);
            if let Some(reason) = self.migrated_refusal(paths, row)? {
                entry["kind"] = json!(format!("~ended:{reason}"));
                entry["provider"] = Value::Null;
                entry["next"] = Value::Null;
                entries.push(entry);
                continue;
            }
            let Some(provider) = RetryProvider::of(kind, track, row["lane"].as_str().unwrap_or("single")) else { continue };
            let failure = classify_failure(provider.site(), row["error"].as_str().unwrap_or_default());
            entry["provider"] = json!(provider.name());
            entry["kind"] = json!(format!("~{}", failure.kind.name()));
            entry["next"] = json!(now.saturating_add(HOUR_MS).saturating_add(spread_ms(id, BACKLOG_SPREAD_MS - HOUR_MS)));
            entries.push(entry);
        }
        let _guard = self.lock_trial_work()?;
        self.query(
            "BEGIN TRANSACTION;
             FOR $entry IN $entries {
                LET $key = IF $entry.uuid { $entry.bound } ELSE { string::slice($entry.bound, 1) };
                -- WP-0372 (VV-0372-TD-012): the class arrives guarded (`ended:<reason>` is record-shaped).
                UPDATE type::record('job', $key) SET auto_retry_provider = $entry.provider,
                    auto_retry_class = string::slice($entry.kind, 1),
                    auto_retry_not_before_ms = $entry.next, auto_retry_count = 0
                    WHERE status = 'failed' AND auto_retry_class = NONE RETURN NONE;
             };
             COMMIT TRANSACTION;",
            json!({"entries":entries}),
        ).map(|_| ())
    }
}

/// The automatic retries of one run of the queue workers.
pub(crate) struct AutoRetry {
    backlog: Option<Vec<String>>,
    backlog_done: bool,
    soon_done: bool,
    local_done: bool,
    next_step: Instant,
    next_pass: Instant,
}

impl AutoRetry {
    pub(crate) fn starting_at(now: Instant) -> Self {
        Self { backlog: None, backlog_done: false, soon_done: false, local_done: false, next_step: now, next_pass: now }
    }

    /// How long the maintenance thread may sleep while the backlog is still entering.
    pub(crate) fn wait(&self, now: Instant) -> Option<Duration> {
        (!self.backlog_done && self.local_done).then(|| self.next_step.saturating_duration_since(now))
    }

    pub(crate) fn tick(&mut self, store: &SurrealTrial, paths: &AppPaths, now: Instant) -> Result<(), String> {
        // The backlog enters after the failures of this start were made due, so its own keep their
        // place in the week.
        if !self.backlog_done && self.local_done && now >= self.next_step {
            self.next_step = now + BACKLOG_STEP;
            if let Err(error) = self.backlog_step(store, paths) {
                self.next_step = now + Duration::from_secs(60);
                return Err(error);
            }
        }
        if now < self.next_pass {
            return Ok(());
        }
        self.next_pass = now + Duration::from_secs(60);
        if !self.soon_done && !crate::provider_start_gate::tool_check_pending(paths) && store.auto_retry_indexes_ready()? {
            store.auto_retry_after_start(now_ms(), RetryKind::Soon)?;
            self.soon_done = true;
        }
        if self.soon_done && !self.local_done && !crate::provider_start_gate::startup_checks_pending(paths) {
            store.auto_retry_after_start(now_ms(), RetryKind::Local)?;
            self.local_done = true;
        }
        store.cap_auto_retries(now_ms())?;
        store.auto_retry_pass(paths, now_ms()).map(|_| ())
    }

    fn backlog_step(&mut self, store: &SurrealTrial, paths: &AppPaths) -> Result<(), String> {
        if self.backlog.is_none() {
            let done = store.query("SELECT VALUE value FROM ONLY meta:auto_retry_backlog;", json!({}))?;
            if done.first().and_then(Value::as_str) == Some("1") {
                self.backlog_done = true;
                return Ok(());
            }
            if !store.auto_retry_indexes_ready()? {
                return Ok(());
            }
            self.backlog = Some(store.auto_retry_backlog()?);
        }
        let backlog = self.backlog.as_mut().ok_or("Missing retry backlog")?;
        let page = backlog.split_off(backlog.len().saturating_sub(BACKLOG_PAGE));
        if page.is_empty() {
            let _guard = store.lock_trial_work()?;
            store.query("UPSERT meta:auto_retry_backlog SET key='auto_retry_backlog', value='1' RETURN NONE;", json!({}))?;
            self.backlog_done = true;
        } else if let Err(error) = store.auto_retry_admit_backlog(paths, &page, now_ms()) {
            backlog.extend(page);
            return Err(error);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn k4_only_downloads_have_automatic_retries() {
        let of = |kind, track, lane| RetryProvider::of(kind, track, lane).map(RetryProvider::name);
        assert_eq!(of("download_direct_url", "youtube_single", "single"), Some("youtube"));
        assert_eq!(of("download_direct_url", "youtube_recurring", "recurring"), Some("youtube"));
        assert_eq!(of("download_direct_url", "instagram_recurring", "recurring"), Some("instagram"));
        assert_eq!(of("instagram_single_discovery_v1", "instagram_single", "single"), Some("instagram"));
        assert_eq!(of("download_direct_url", "instagram", "single"), Some("instagram"), "an older migrated row");
        assert_eq!(of("download_direct_url", "tiktok_single", "single"), Some("tiktok"));
        assert_eq!(of("download_direct_url", "other_video", "single"), Some("direct"));
        assert_eq!(of("download_image_batch", "image_archive", "single"), Some("images"));
        assert_eq!(of("download_image_batch", "image_archive", "recurring"), None, "image subscriptions have a schedule");
        assert_eq!(of("youtube_subscription_refresh_v1", "youtube_recurring", "recurring"), None);
        assert_eq!(of("asr_local", "localization", "single"), None);
        assert!(!counted(RetryKind::Blocked) && !counted(RetryKind::Challenge) && counted(RetryKind::Soon));
    }
}
