use std::collections::{btree_map::Entry, BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::{
    jobs::{redact_auth_credential_locators, surreal_subscription_cookie, surreal_youtube_saved_auth, youtube_auth_material_key_from_cookie,
        SurrealYoutubeJobCookies, SurrealYoutubeSavedAuth},
    paths::AppPaths,
    provider_retry_rules::ProviderFailure,
    subscriptions::copied_youtube_refresh_url,
    surreal_copy_destination::copied_destination_binding,
    surreal_trial::SurrealTrial,
    surreal_trial_work_store::{bounded_reason, now_ms, result_rows, ProviderOutcome, TrialWork, COPIED_REFRESH_CANDIDATE},
    youtube_protection,
};

const REFRESH_PAGE: usize = 64;
/// Refreshes looked at for one whose browser can be used.
const BROWSER_CANDIDATES: usize = 16;

/// The SQLite runner's subscription-enumeration pacing (`recurring_dispatch_interval_secs`):
/// after a refresh is dispatched, the next one waits `antibot_recurring_min_interval_secs` plus a
/// random `0..=antibot_recurring_jitter_secs` (at least the recurring lane's start interval). The
/// claim records the last dispatched refresh, so the pause also holds across a restart. Every copied refresh claim is preceded by an offer from `copied_refresh_candidate`; an offered
/// job that has since started is the dispatch the pause is measured from.
struct RefreshPacing {
    since_ms: i64,
    offered: VecDeque<String>,
    last: Option<(String, i64, u64)>,
}

static REFRESH_PACING: Mutex<BTreeMap<PathBuf, RefreshPacing>> = Mutex::new(BTreeMap::new());
const REFRESH_PACING_OFFERS: usize = 16;

const OFFERED_REFRESH_STARTS: &str = r#"
SELECT <string> vv_id AS id, started_at_ms FROM $jobs.map(|$job| type::record('job',
        IF $job.uuid_reference { $job.bound } ELSE { string::slice($job.bound, 1) }))
    WHERE type = 'youtube_subscription_refresh_v1' AND started_at_ms != NONE AND started_at_ms != NULL
        AND started_at_ms >= $since;
"#;

#[derive(Deserialize)]
struct RefreshStart {
    id: String,
    started_at_ms: i64,
}

/// `0..=max` drawn from the dispatch itself (the SQLite `bounded_runtime_jitter`).
fn refresh_pacing_jitter(max_inclusive: u64, job_id: &str, started_at_ms: i64) -> u64 {
    if max_inclusive == 0 {
        return 0;
    }
    let digest = Sha256::new().chain_update(started_at_ms.to_le_bytes()).chain_update(job_id.as_bytes()).finalize();
    let mut bytes = [0_u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    u64::from_le_bytes(bytes) % max_inclusive.saturating_add(1)
}

const COPIED_REFRESH_POLICY_HOLDS: &str = r#"
SELECT VALUE auth_fingerprint FROM downloader_policy_state
WHERE provider='youtube' AND operation=$operation
    AND mode='cooldown' AND (
        (next_eligible_probe_at_ms ?? ((last_evidence_at_ms ?? entered_at_ms ?? 0) + 3600000)) > $now
        OR fn::vv_youtube_canary_active({
            trial_canary_job_id: trial_canary_job_id, trial_canary_attempt: trial_canary_attempt,
            trial_canary_nonce: trial_canary_nonce
        })
    );
"#;

const READ_PENDING: &str = r#"
SELECT vv_id, params_json, attempt_no, batch_id, created_at_ms,
    type::record('meta', string::concat('youtube_refresh_v1:intent:', <string>vv_id)).value AS intent,
    type::record('meta', string::concat('youtube_refresh_v1:secret:', <string>vv_id)).value AS secret
FROM job
WHERE vv_sqlite_rowid != NONE AND status = 'queued'
    AND track = 'youtube_recurring' AND type = 'youtube_subscription_refresh_v1'
ORDER BY created_at_ms, vv_id;
SELECT VALUE value FROM ONLY type::record('meta', 'youtube_refresh_v1:manual_queue:all');
"#;

const SOURCE_FUNCTIONS: &str = r#"
DEFINE FUNCTION OVERWRITE fn::vv_legacy_youtube_refresh_source($source: record) {
    RETURN {
        source_url: $source.source_url,
        title: $source.title,
        folder_map: $source.folder_map ?? NULL,
        library_id: $source.library_id ?? NULL,
        output_dir_override: $source.output_dir_override ?? NULL,
        preset_id: $source.preset_id ?? NULL,
        use_browser_cookies: $source.use_browser_cookies ?? 0,
        browser_cookie_source: $source.browser_cookie_source ?? NULL,
        refresh_interval_minutes: $source.refresh_interval_minutes ?? NULL
    };
};
DEFINE FUNCTION OVERWRITE fn::vv_legacy_youtube_refresh_matches($plan: object) {
    LET $source = type::record('youtube_subscription', $plan.source_id);
    LET $intent = type::record('meta', string::concat('youtube_refresh_v1:intent:', <string>$plan.job_id));
    LET $secret = type::record('meta', string::concat('youtube_refresh_v1:secret:', <string>$plan.job_id));
    LET $snapshot = object::extend($plan.source_snapshot, { title: <string>$plan.source_snapshot.title });
    RETURN <string>$source.vv_id = <string>$plan.source_id
        AND ($source.source_status ?? 'normal') != 'deleted'
        AND fn::vv_legacy_youtube_refresh_source($source) = $snapshot
        AND ($intent.value ?? NULL) = $plan.intent_json
        AND ($secret.value ?? NULL) = $plan.secret_marker_json;
};
DEFINE FUNCTION OVERWRITE fn::vv_legacy_youtube_refresh_ready($plan: object, $now: int, $has_session: bool) {
    LET $source = type::record('youtube_subscription', $plan.source_id);
    RETURN fn::vv_legacy_youtube_refresh_matches($plan)
        AND ($plan.manual_order != NULL OR $source.active IN [1, true])
        AND ($source.stopped_at_ms ?? NULL) = NULL
        -- The operator's own check goes ahead of this source's wait.
        AND ($plan.manual_order != NULL OR ($source.next_allowed_refresh_at_ms ?? 0) <= $now)
        AND (!$plan.requires_session OR $has_session);
};
"#;

const READ_SOURCES: &str = r#"
SELECT <string>vv_id AS source_id, active, source_status,
    fn::vv_legacy_youtube_refresh_source(id) AS snapshot
FROM $source_ids.map(|$id| type::record('youtube_subscription', $id))
WHERE vv_id != NONE;
"#;

const ADMIT: &str = r#"
BEGIN TRANSACTION;
LET $decisions = $entries.map(|$entry| {
    LET $job = type::record('job', $entry.id);
    LET $ticket = type::record('trial_worker_ticket', $entry.id);
    LET $plan = $entry.plan;
    IF $job.status != 'queued' OR $job.type != 'youtube_subscription_refresh_v1'
        OR $job.track != 'youtube_recurring' OR $job.attempt_no != $entry.attempt
        OR $job.created_at_ms != $plan.created_at_ms
        OR crypto::sha256($job.params_json) != $plan.params_sha256
        OR !fn::vv_legacy_youtube_refresh_matches($plan) {
        RETURN 'changed';
    };
    IF $ticket.id != NONE {
        RETURN IF $ticket.job_id = $entry.id AND $ticket.attempt_no = $entry.attempt
            AND $ticket.legacy_youtube_refresh = $plan { 'already_enrolled' } ELSE { 'ticket_conflict' };
    };
    RETURN 'enrolled';
});
FOR $index IN 0..array::len($entries) {
    IF $decisions[$index] = 'enrolled' {
        LET $entry = $entries[$index];
        CREATE type::record('trial_worker_ticket', $entry.id) SET job_id=$entry.id,
            attempt_no=$entry.attempt, enrolled_at_ms=$entry.plan.created_at_ms,
            dispatch_queue='copied_refresh', legacy_youtube_refresh=$entry.plan RETURN NONE;
    };
};
RETURN $decisions;
COMMIT TRANSACTION;
"#;

const FINISH_FAILURE: &str = r#"
BEGIN TRANSACTION;
LET $job = type::record('job', $plan.job_id);
LET $ticket = type::record('trial_worker_ticket', $plan.job_id);
LET $source = type::record('youtube_subscription', $plan.source_id);
LET $failures = ($source.consecutive_failures ?? 0) + 1;
LET $due = $now + $waits[math::min([$failures, array::len($waits)]) - 1];
IF $job.status='running' AND $job.attempt_no=$attempt AND $ticket.attempt_no=$attempt
    AND $job.trial_claim_nonce=$nonce AND $ticket.legacy_youtube_refresh=$plan {
    LET $matches = crypto::sha256($job.params_json)=$plan.params_sha256
        AND fn::vv_legacy_youtube_refresh_matches($plan);
    LET $policy_due = IF $matches AND $policy_outcome != NONE AND $policy_outcome != NULL {
        fn::vv_provider_policy_finish($policy_outcome,$plan.job_id,$attempt,$nonce,$now)
    } ELSE { NULL };
    LET $next = IF $refused { $policy_due ?? $due } ELSE { $due };
    UPDATE $job SET status='failed', finished_at_ms=$now, trial_claim_nonce=NULL,
        error=IF $matches { $error } ELSE { 'The copied YouTube refresh source or intent changed while running' },
        trial_failure_class=IF $matches { $class } ELSE { NONE },
        trial_wait_until_ms=IF $matches { $next } ELSE { NULL } RETURN NONE;
    IF $matches {
        UPDATE $source SET last_attempt_at_ms=$now, last_error_at_ms=$now,
            last_error=$error, last_error_message=$error, last_failure_class=$class,
            retry_kind=$kind, attention_reason=$attention, hold_reason=NULL,
            consecutive_failures=$failures,
            next_allowed_refresh_at_ms=$next, updated_at_ms=$now RETURN NONE;
        -- A confirmed HTTP 404 marks the source unavailable; a manual 'deleted' stays.
        IF $confirmed_404 {
            UPDATE $source SET source_status='unavailable', source_status_changed_at_ms=$now,
                source_status_change_source='refresh_404'
                WHERE (source_status ?? 'normal') != 'deleted' RETURN NONE;
        };
    };
};
COMMIT TRANSACTION;
"#;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct LegacyYoutubeRefresh {
    pub job_id: String,
    pub source_id: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_error: Option<LegacyYoutubeRefreshSourceError>,
    pub title: String,
    pub max_items: Option<usize>,
    pub output_dir: Option<String>,
    pub preset_id: Option<String>,
    pub source_snapshot: Value,
    pub params_sha256: String,
    pub requires_session: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub use_subscription_session: bool,
    pub manual_order: Option<usize>,
    pub intent_revision: u64,
    pub cohort_ms: i64,
    pub source_order: usize,
    pub created_at_ms: i64,
    pub intent_json: Option<String>,
    pub secret_marker_json: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LegacyYoutubeRefreshSourceError {
    InvalidUrl,
}

impl LegacyYoutubeRefreshSourceError {
    pub(crate) fn class(self) -> &'static str {
        match self {
            Self::InvalidUrl => "invalid_youtube_subscription_url",
        }
    }

    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::InvalidUrl => "The saved YouTube channel or playlist URL is invalid. Correct the subscription URL before refreshing again.",
        }
    }
}

#[derive(Default, Serialize)]
pub struct DesktopLegacyYoutubeRefreshAdmission {
    pub scanned: usize,
    pub enrolled: usize,
    pub already_enrolled: usize,
    pub requires_session: usize,
    pub invalid_source_urls: usize,
    pub held_by_reason: BTreeMap<String, usize>,
}

#[derive(Deserialize)]
struct SavedRefreshParams {
    subscription_id: String,
    source_display_name: Option<String>,
    source_page_url: Option<String>,
    max_items: Option<usize>,
    output_dir: Option<String>,
    preset_id: Option<String>,
}

#[derive(Default, Deserialize)]
struct SavedIntent {
    revision: u64,
    manual: bool,
}

impl LegacyYoutubeRefresh {
    /// Installed profiles only: the browser whose session this refresh reads without a cookie.
    pub(crate) fn browser(&self, auth: &SurrealYoutubeSavedAuth) -> Option<String> {
        let flag = &self.source_snapshot["use_browser_cookies"];
        let requested = flag.as_bool() == Some(true) || flag.as_i64().is_some_and(|value| value != 0);
        auth.browser_for(requested, self.source_snapshot["browser_cookie_source"].as_str()).ok().flatten()
    }
}

impl SurrealTrial {
    pub(crate) fn prepare_legacy_youtube_refresh_functions(&self) -> Result<(), String> {
        self.query(SOURCE_FUNCTIONS, json!({})).map(|_| ())
    }

    pub(crate) fn desktop_scheduled_youtube_plan(
        &self, paths: &AppPaths, job: &Value, source: &Value, manual: bool,
    ) -> Result<LegacyYoutubeRefresh, String> {
        let request = job["params_json"].as_str().and_then(|raw| serde_json::from_str(raw).ok())
            .ok_or("Invalid scheduled YouTube refresh parameters")?;
        let snapshot = self.query(
            "RETURN fn::vv_legacy_youtube_refresh_source(type::record('youtube_subscription',$id));",
            json!({"id":source["vv_id"]}),
        )?;
        let source = json!({"snapshot":snapshot.first(),"source_status":source["source_status"]});
        let mut plan = make_plan(job, request, &source, &HashMap::new(), &HashMap::new())
            .map_err(|reason| format!("Could not preserve scheduled YouTube refresh settings: {reason}"))?;
        if manual {
            plan.manual_order = Some(usize::try_from(plan.created_at_ms).unwrap_or_default());
        }
        plan.use_subscription_session = surreal_subscription_cookie(paths, "youtube", &plan.source_id)
            .map_err(|_| "Could not read the isolated YouTube subscription session")?.is_some();
        plan.requires_session |= plan.use_subscription_session;
        Ok(plan)
    }

    pub fn desktop_legacy_refresh_candidate_available(&self, paths: &AppPaths) -> Result<bool, String> {
        if !self.trial_youtube_publication_cache_ready().unwrap_or(false) {
            return Ok(false);
        }
        let auth = surreal_youtube_saved_auth(paths)
            .map_err(|error| redact_auth_credential_locators(&error.to_string()))?;
        Ok(self.copied_refresh_candidate(paths, now_ms(), &auth, true)?.is_some())
    }

    pub(crate) fn copied_refresh_candidate(
        &self, paths: &AppPaths, now: i64, auth: &SurrealYoutubeSavedAuth, allow_ambient_guest: bool,
    ) -> Result<Option<(Value, Option<String>)>, String> {
        if self.copied_refresh_paced(paths, now)? {
            return Ok(None);
        }
        let candidate = self.copied_refresh_candidate_unpaced(paths, now, auth, allow_ambient_guest)?;
        if let Some(job_id) = candidate.as_ref().and_then(|(row, _)| row["job_id"].as_str()) {
            let mut pacing = REFRESH_PACING.lock().map_err(|_| "The refresh pacing lock is poisoned")?;
            if let Some(pacing) = pacing.get_mut(&paths.base_dir) {
                if !pacing.offered.iter().any(|offered| offered == job_id) {
                    if pacing.offered.len() == REFRESH_PACING_OFFERS {
                        pacing.offered.pop_front();
                    }
                    pacing.offered.push_back(job_id.to_owned());
                }
            }
        }
        Ok(candidate)
    }

    /// The pause after one dispatched refresh, drawn from that dispatch.
    fn refresh_pacing_gap(&self, paths: &AppPaths, job_id: &str, started_at_ms: i64) -> u64 {
        let settings = self.desktop_antibot_pacing().unwrap_or(crate::jobs::AntiBotPacingSettings {
            recurring_min_interval_secs: crate::jobs::DEFAULT_RECURRING_MIN_INTERVAL_SECS,
            recurring_jitter_secs: crate::jobs::DEFAULT_RECURRING_JITTER_SECS,
            update_all_batch_size: crate::jobs::DEFAULT_UPDATE_ALL_BATCH,
        });
        let lane = crate::surreal_parity_protection::protection_baseline(paths, "youtube_recurring", &settings)
            .map_or(0, |baseline| u64::from(baseline.sleep_interval_secs));
        settings.recurring_min_interval_secs
            .saturating_add(refresh_pacing_jitter(settings.recurring_jitter_secs, job_id, started_at_ms))
            .max(lane)
    }

    #[cfg(test)]
    pub(crate) fn forget_refresh_pacing_for_restart_test(paths: &AppPaths) {
        REFRESH_PACING.lock().unwrap().remove(&paths.base_dir);
    }

    /// The refresh dispatched last, in this run or an earlier one, with its pause.
    fn saved_refresh_start(&self, paths: &AppPaths, now: i64) -> Result<Option<(String, i64, u64)>, String> {
        let saved = self.query("SELECT VALUE value FROM ONLY meta:youtube_last_refresh_start;", json!({}))?;
        Ok(saved.first().and_then(Value::as_str).and_then(|value| value.split_once(':'))
            .and_then(|(started, id)| Some((id.to_owned(), started.parse::<i64>().ok()?)))
            .filter(|(_, started)| *started <= now)
            .map(|(id, started)| {
                let gap = self.refresh_pacing_gap(paths, &id, started);
                (id, started, gap)
            }))
    }

    /// True while the pause after the last dispatched refresh is still running.
    pub(crate) fn copied_refresh_paced(&self, paths: &AppPaths, now: i64) -> Result<bool, String> {
        let mut guard = REFRESH_PACING.lock().map_err(|_| "The refresh pacing lock is poisoned")?;
        let pacing = match guard.entry(paths.base_dir.clone()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(RefreshPacing {
                since_ms: now, offered: VecDeque::new(), last: self.saved_refresh_start(paths, now)?,
            }),
        };
        if !pacing.offered.is_empty() {
            let jobs: Vec<Value> = pacing.offered.iter().map(|id| {
                let (bound, uuid_reference) = crate::surreal_desktop_jobs::exact_id_binding(id);
                json!({"bound": bound, "uuid_reference": uuid_reference})
            }).collect();
            let rows = self.query(OFFERED_REFRESH_STARTS, json!({"jobs": jobs, "since": pacing.since_ms}))?;
            let starts: Vec<RefreshStart> = serde_json::from_value(rows.into_iter().next().unwrap_or(Value::Null))
                .map_err(|_| "Invalid refresh dispatch times")?;
            pacing.offered.retain(|id| !starts.iter().any(|start| &start.id == id));
            if let Some(newest) = starts.into_iter().max_by_key(|start| start.started_at_ms) {
                if pacing.last.as_ref().is_none_or(|(_, started, _)| newest.started_at_ms > *started) {
                    let gap = self.refresh_pacing_gap(paths, &newest.id, newest.started_at_ms);
                    pacing.last = Some((newest.id, newest.started_at_ms, gap));
                }
            }
        }
        Ok(pacing.last.as_ref().is_some_and(|(_, started, gap)| {
            now < started.saturating_add(i64::try_from(gap.saturating_mul(1000)).unwrap_or(i64::MAX))
        }))
    }

    fn copied_refresh_candidate_unpaced(
        &self, paths: &AppPaths, now: i64, auth: &SurrealYoutubeSavedAuth, allow_ambient_guest: bool,
    ) -> Result<Option<(Value, Option<String>)>, String> {
        let has_session = auth.cookie.is_some();
        let directory = if has_session { None } else { SurrealYoutubeJobCookies::open(paths).ok().flatten() };
        let sidecar_jobs = directory.as_ref().and_then(|directory| directory.job_ids().ok()).unwrap_or_default();
        let subscription_scopes = self.query(
            "SELECT legacy_youtube_refresh.source_id AS source_id FROM trial_worker_ticket
             WITH INDEX idx_vv_refresh_session_scope WHERE dispatch_queue='copied_refresh'
             AND legacy_youtube_refresh.use_subscription_session=true
             AND type::record('job',job_id).status='queued';", json!({}))?;
        let subscription_scopes = result_rows(&subscription_scopes, 0)?;
        // Without a saved cookie an installed profile refreshes on browser cookies.
        let browser_fallback = auth.browser_fallback && crate::jobs::surreal_installed_profile(paths);
        let held_scopes = if sidecar_jobs.is_empty() && subscription_scopes.is_empty() && !has_session && !browser_fallback {
            HashSet::new()
        } else {
            self.copied_youtube_policy_holds(now)?
        };
        let global_eligible = auth.cookie.as_ref()
            .is_some_and(|cookie| !held_scopes.contains(&youtube_auth_material_key_from_cookie(cookie)));
        let browser_held = |browser: &str| held_scopes.contains(&format!("browser:{browser}"));
        let global_browser = browser_fallback && auth.browser_source.as_deref().is_some_and(|browser| !browser_held(browser));
        let mut subscription_cookies = HashMap::new();
        for row in subscription_scopes {
            let Some(id) = row["source_id"].as_str() else { continue; };
            if !subscription_cookies.contains_key(id) {
                if let Some(cookie) = surreal_subscription_cookie(paths, "youtube", id).ok().flatten() {
                    if !held_scopes.contains(&youtube_auth_material_key_from_cookie(&cookie)) {
                        subscription_cookies.insert(id.to_owned(), cookie);
                    }
                }
            }
        }
        let rows = self.query(COPIED_REFRESH_CANDIDATE, json!({
            "now":now,"has_session":global_eligible || browser_fallback,"sidecar_jobs":sidecar_jobs,
            "subscription_sessions":subscription_cookies.keys().map(|id| format!("~{id}")).collect::<Vec<_>>(),
            "allow_guest":global_eligible || global_browser || !has_session && !auth.browser_required
                && allow_ambient_guest && !held_scopes.contains(youtube_protection::ANONYMOUS_AUTH_FINGERPRINT),
            "candidate_limit":sidecar_jobs.len().saturating_add(subscription_cookies.len())
                .saturating_add(if browser_fallback { BROWSER_CANDIDATES } else { 1 }),
        }))?;
        for row in result_rows(&rows, 1)? {
            let plan = &row["legacy_youtube_refresh"];
            if plan["use_subscription_session"] == true {
                if let Some(cookie) = plan["source_id"].as_str().and_then(|id| subscription_cookies.get(id)) {
                    return Ok(Some((row.clone(), Some(cookie.clone()))));
                }
                continue;
            }
            if global_eligible || row["legacy_youtube_refresh"]["requires_session"] == false {
                return Ok(Some((row.clone(), None)));
            }
            if browser_fallback {
                let browser = serde_json::from_value::<LegacyYoutubeRefresh>(plan.clone()).ok()
                    .and_then(|plan| plan.browser(auth));
                if browser.is_some_and(|browser| !browser_held(&browser)) {
                    return Ok(Some((row.clone(), None)));
                }
            }
            let id = row["job_id"].as_str().ok_or("Copied YouTube refresh has no job ID")?;
            if let Some(cookie) = directory.as_ref().and_then(|directory| directory.read(id).ok().flatten()) {
                if !held_scopes.contains(&youtube_auth_material_key_from_cookie(&cookie)) {
                    return Ok(Some((row.clone(), Some(cookie))));
                }
            }
        }
        Ok(None)
    }

    pub(crate) fn copied_youtube_policy_holds(&self, now: i64) -> Result<HashSet<String>, String> {
        let policies = self.query(COPIED_REFRESH_POLICY_HOLDS, json!({
            "operation":youtube_protection::POLICY_STATE_OPERATION,"now":now,
        }))?;
        Ok(result_rows(&policies, 0)?.iter().filter_map(Value::as_str).map(str::to_owned).collect())
    }

    pub fn desktop_prepare_legacy_youtube_refreshes(
        &self,
    ) -> Result<DesktopLegacyYoutubeRefreshAdmission, String> {
        self.prepare_legacy_youtube_refresh_functions()?;
        let pending = self.query(READ_PENDING, json!({}))?;
        let rows = result_rows(&pending, 0)?;
        let manual_ids: Vec<String> = pending.get(1).and_then(Value::as_str)
            .map(serde_json::from_str).transpose()
            .map_err(|_| "Copied YouTube manual refresh order is invalid")?.unwrap_or_default();
        let manual_orders: HashMap<_, _> = manual_ids.iter().enumerate()
            .map(|(order, id)| (id.as_str(), order)).collect();
        let requests: Vec<_> = rows.iter().map(|row| {
            row["params_json"].as_str().and_then(|raw| serde_json::from_str::<SavedRefreshParams>(raw).ok())
        }).collect();
        let source_ids: Vec<_> = requests.iter().flatten().map(|request| request.subscription_id.as_str())
            .collect::<std::collections::BTreeSet<_>>().into_iter().collect();
        let snapshots = self.query(READ_SOURCES, json!({"source_ids":source_ids}))?;
        let sources: HashMap<_, _> = result_rows(&snapshots, 0)?.iter()
            .filter_map(|source| Some((source["source_id"].as_str()?, source))).collect();
        let mut cohorts = HashMap::new();
        for row in rows {
            if let (Some(batch), Some(created)) = (row["batch_id"].as_str(), row["created_at_ms"].as_i64()) {
                cohorts.entry(batch).and_modify(|current: &mut i64| *current = (*current).min(created))
                    .or_insert(created);
            }
        }
        let mut receipt = DesktopLegacyYoutubeRefreshAdmission { scanned: rows.len(), ..Default::default() };
        let mut entries = Vec::with_capacity(rows.len());
        let mut refused: Vec<(Value, &'static str)> = Vec::new();
        for (row, request) in rows.iter().zip(requests) {
            let plan = request.ok_or("invalid_parameters").and_then(|request| {
                let source = sources.get(request.subscription_id.as_str()).ok_or("missing_source")?;
                make_plan(row, request, source, &manual_orders, &cohorts)
            });
            match plan {
                Ok(plan) => {
                    receipt.requires_session += usize::from(plan.requires_session);
                    receipt.invalid_source_urls += usize::from(plan.source_error.is_some());
                    entries.push(json!({"id":row["vv_id"],"attempt":row["attempt_no"],"plan":plan}));
                }
                Err(reason) => {
                    refused.push((row["vv_id"].clone(), reason));
                    *receipt.held_by_reason.entry(reason.into()).or_default() += 1;
                }
            }
        }
        self.cancel_unusable_refreshes(&refused)?;
        for page in entries.chunks(REFRESH_PAGE) {
            let _guard = self.lock_trial_work()?;
            let results = self.query(ADMIT, json!({"entries":page}))?;
            let decisions = results.iter().filter_map(Value::as_array).find(|items| items.len() == page.len())
                .ok_or("Copied YouTube refresh admission did not return one outcome per request")?;
            for decision in decisions {
                match decision.as_str().ok_or("Invalid copied YouTube refresh admission outcome")? {
                    "enrolled" => receipt.enrolled += 1,
                    "already_enrolled" => receipt.already_enrolled += 1,
                    reason => *receipt.held_by_reason.entry(reason.into()).or_default() += 1,
                }
            }
        }
        Ok(receipt)
    }

    /// A migrated refresh that cannot run any more would wait for ever and keep its subscription
    /// from being checked: it is canceled with the reason, and the schedule checks the subscription.
    fn cancel_unusable_refreshes(&self, refused: &[(Value, &'static str)]) -> Result<(), String> {
        for page in refused.chunks(REFRESH_PAGE) {
            let entries: Vec<Value> = page.iter().map(|(id, reason)| json!({"id":id,"reason":match *reason {
                "source_changed" => "The subscription was changed after this check was queued.",
                "missing_source" => "The subscription of this check no longer exists.",
                "invalid_intent" | "invalid_session_marker" => "The saved request of this check cannot be used.",
                _ => "The saved settings of this check cannot be used.",
            }})).collect();
            let _guard = self.lock_trial_work()?;
            self.query(
                "FOR $entry IN $entries {
                    UPDATE type::record('job', $entry.id) SET status='canceled', finished_at_ms=$now,
                        error=string::concat('[refresh-replaced] ', $entry.reason, ' The next check is scheduled automatically.')
                        WHERE status='queued' RETURN NONE;
                 };",
                json!({"entries":entries,"now":now_ms()}),
            )?;
        }
        Ok(())
    }

    /// Checks whose subscription was edited after they were queued carry the old settings and are
    /// never offered. Each is replaced by a check with the current settings.
    pub(crate) fn requeue_changed_refreshes(&self, paths: &AppPaths) -> Result<usize, String> {
        let rows = self.query(
            "SELECT <string>job_id AS id, legacy_youtube_refresh.source_id AS source,
                legacy_youtube_refresh.manual_order ?? NULL AS manual
             FROM trial_worker_ticket WITH INDEX idx_vv_worker_ticket_dispatch_queue
             WHERE dispatch_queue='copied_refresh' AND type::record('job',job_id).status='queued'
                AND !fn::vv_legacy_youtube_refresh_matches(legacy_youtube_refresh) LIMIT 20;",
            json!({}),
        )?;
        let mut replaced = 0;
        for row in result_rows(&rows, 0)? {
            let (Some(id), Some(source)) = (row["id"].as_str(), row["source"].as_str()) else { continue };
            let (bound, uuid) = crate::surreal_desktop_jobs::exact_id_binding(id);
            {
                let _guard = self.lock_trial_work()?;
                self.query(
                    "LET $key = IF $uuid { $bound } ELSE { string::slice($bound, 1) };
                     UPDATE type::record('job', $key) SET status='canceled', finished_at_ms=$now,
                        error='[refresh-replaced] The subscription was changed after this check was queued. A check with the current settings replaces it.'
                        WHERE status='queued' RETURN NONE;",
                    json!({"bound":bound,"uuid":uuid,"now":now_ms()}),
                )?;
            }
            match self.requeue_youtube_refresh(paths, source, row["manual"].is_number()) {
                Ok(()) => replaced += 1,
                Err(error) => eprintln!("The check of subscription {source} was not queued again: {error}"),
            }
        }
        Ok(replaced)
    }

    pub(crate) fn finish_legacy_youtube_refresh_failure(
        &self,
        work: &TrialWork,
        error: &str,
        failure: &ProviderFailure,
    ) -> Result<(), String> {
        let plan = work.legacy_youtube_refresh.as_ref().ok_or("Copied refresh has no source snapshot")?;
        let policy_outcome = self.provider_policy_outcome(work, ProviderOutcome::of(failure))?;
        // One wait per consecutive failure; the stored count picks it.
        let waits = failure.kind.refresh_waits_ms();
        let now = now_ms();
        let _guard = self.lock_trial_work()?;
        self.query(FINISH_FAILURE, json!({
            "plan":plan,"attempt":work.attempt,"nonce":work.claim_nonce,"now":now,
            "error":bounded_reason(error),"class":failure.class,"kind":failure.kind.name(),
            "attention":failure.attention,"refused":failure.refused,"waits":waits,"policy_outcome":policy_outcome,
            "confirmed_404":crate::subscriptions::is_confirmed_http_404_refresh_error(Some(error)),
        })).map(|_| ())
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn make_plan(
    row: &Value,
    request: SavedRefreshParams,
    source: &Value,
    manual_orders: &HashMap<&str, usize>,
    cohorts: &HashMap<&str, i64>,
) -> Result<LegacyYoutubeRefresh, &'static str> {
    let id = row["vv_id"].as_str().ok_or("invalid_job")?;
    let created_at_ms = row["created_at_ms"].as_i64().ok_or("invalid_job")?;
    let snapshot = source["snapshot"].as_object().ok_or("missing_source")?;
    let source_url = snapshot.get("source_url").and_then(Value::as_str).ok_or("missing_source")?;
    if source["source_status"] == "deleted" || request.source_page_url.as_deref() != Some(source_url) {
        return Err("source_changed");
    }
    let (url, source_error) = match copied_youtube_refresh_url(source_url) {
        Some(url) => (url, None),
        None => (source_url.to_owned(), Some(LegacyYoutubeRefreshSourceError::InvalidUrl)),
    };
    let intent_json = row["intent"].as_str().map(str::to_owned);
    let intent: SavedIntent = intent_json.as_deref().map(serde_json::from_str)
        .transpose().map_err(|_| "invalid_intent")?.unwrap_or_default();
    let manual_order = manual_orders.get(id).copied();
    if intent.manual != manual_order.is_some() {
        return Err("invalid_intent");
    }
    let secret_marker_json = row["secret"].as_str().map(str::to_owned);
    let secret = secret_marker_json.as_deref().map(serde_json::from_str::<bool>)
        .transpose().map_err(|_| "invalid_session_marker")?.unwrap_or(false);
    let browser = snapshot.get("use_browser_cookies")
        .is_some_and(|flag| flag.as_bool() == Some(true) || flag.as_i64().is_some_and(|value| value != 0));
    let source_order = usize::from(url::Url::parse(&url).is_ok_and(|url| url.path() == "/playlist"));
    let raw = row["params_json"].as_str().ok_or("invalid_parameters")?;
    let attempt = row["attempt_no"].as_u64().and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value > 0).ok_or("invalid_job")?;
    copied_destination_binding(raw, attempt)?;
    Ok(LegacyYoutubeRefresh {
        job_id: id.into(),
        source_id: request.subscription_id,
        url,
        source_error,
        title: request.source_display_name.or_else(|| snapshot.get("title").and_then(Value::as_str)
            .map(str::to_owned)).ok_or("missing_source")?,
        max_items: request.max_items.map(|limit| limit.max(1)),
        output_dir: request.output_dir,
        preset_id: request.preset_id.or_else(|| snapshot.get("preset_id").and_then(Value::as_str).map(str::to_owned)),
        source_snapshot: source["snapshot"].clone(),
        params_sha256: hex::encode(Sha256::digest(raw.as_bytes())),
        requires_session: browser || secret,
        use_subscription_session: false,
        manual_order,
        intent_revision: intent.revision,
        cohort_ms: row["batch_id"].as_str().and_then(|batch| cohorts.get(batch).copied()).unwrap_or(created_at_ms),
        source_order,
        created_at_ms,
        intent_json,
        secret_marker_json,
    })
}
