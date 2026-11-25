//! Retries after a start (operator rule 2026-11-25): what a start does to the waits stored with
//! the subscriptions. Runs on the queue maintenance thread, so never in Safe Mode, and only
//! changes stored times. Requests still go out one at a time, through the schedulers' one
//! subscription per minute and the provider waits at the claim.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::paths::AppPaths;
use crate::provider_retry_rules::{kind_of_stored_class, spread_ms, RetryKind, MINUTE_MS};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_providers::Provider;
use crate::surreal_trial_work_store::{now_ms, result_rows, PROVIDER_GATE_OPERATION};

/// The hold the archive action writes; the archived subscription is inactive and stays so.
const ARCHIVED_HOLD: &str = "Archived by operator";
/// A retry after a start is due this long after it, plus up to the spread.
const START_DELAY_MS: i64 = 2 * MINUTE_MS;
const START_SPREAD_MS: i64 = 3 * MINUTE_MS;

const TABLES: [(&str, Option<Provider>); 4] = [
    ("youtube_subscription", Some(Provider::Youtube)),
    ("instagram_subscription", Some(Provider::Instagram)),
    ("tiktok_subscription", Some(Provider::Tiktok)),
    ("image_subscription", None),
];

const SET_NEXT_TRY: &str = r#"
BEGIN TRANSACTION;
FOR $change IN $changes {
    LET $id = IF $change.uuid { $change.bound } ELSE { string::slice($change.bound, 1) };
    LET $source = type::record($table, $id);
    UPDATE $source SET next_allowed_refresh_at_ms = $change.next,
        attention_reason = IF $change.release { attention_reason ?? hold_reason } ELSE { attention_reason },
        hold_reason = IF $change.release { NULL } ELSE { hold_reason }
        WHERE vv_id != NONE AND ($change.release = false OR (hold_reason ?? NULL) = string::slice($change.hold, 1))
        RETURN NONE;
};
COMMIT TRANSACTION;
"#;

fn row_kind(row: &Value) -> Option<RetryKind> {
    row["retry_kind"].as_str().and_then(RetryKind::parse)
        .or_else(|| row["last_failure_class"].as_str().map(kind_of_stored_class))
}

fn start_time(now: i64, id: &str) -> i64 {
    now.saturating_add(START_DELAY_MS).saturating_add(spread_ms(&format!("{now}:{id}"), START_SPREAD_MS))
}

impl SurrealTrial {
    /// Holds of earlier builds become a displayed reason with a next try, at most one per provider
    /// and minute. Nothing else of the subscription changes.
    pub(crate) fn release_refresh_holds(&self, now: i64) -> Result<usize, String> {
        let mut released = 0;
        for (table, _) in TABLES {
            let rows = self.query(&format!(
                "SELECT <string>vv_id AS id, hold_reason, last_failure_class, retry_kind, consecutive_failures,
                    last_queued_at_ms ?? 0 AS queued
                 FROM {table} WHERE (hold_reason ?? NULL) != NULL AND hold_reason != $archived
                 ORDER BY queued, id;"
            ), json!({"archived":ARCHIVED_HOLD}))?;
            let rows = result_rows(&rows, 0)?;
            let mut slot = now;
            let changes: Vec<Value> = rows.iter().filter_map(|row| {
                let (id, hold) = (row["id"].as_str()?, row["hold_reason"].as_str()?);
                let kind = row_kind(row).unwrap_or(RetryKind::Soon);
                let due = match kind {
                    RetryKind::Soon | RetryKind::Local => start_time(now, id),
                    _ => now.saturating_add(kind.refresh_wait_ms(row["consecutive_failures"].as_i64().unwrap_or(1))),
                };
                slot = due.max(slot.saturating_add(MINUTE_MS));
                Some(change(id, slot, Some(hold)))
            }).collect();
            released += changes.len();
            self.write_next_tries(table, changes)?;
        }
        let _guard = self.lock_trial_work()?;
        self.query(
            "UPDATE trial_provider_subscription SET attention_reason = attention_reason ?? hold_reason,
                hold_reason = NULL, due_at_ms = due_at_ms ?? $now
                WHERE (hold_reason ?? NULL) != NULL RETURN NONE;",
            json!({"now":now}),
        )?;
        Ok(released)
    }

    /// Sources whose last failure is one of `kinds` are due two to five minutes after the start
    /// instead of at their stored time. An earlier stored time stays.
    pub(crate) fn retry_soon_after_start(&self, now: i64, kinds: &[RetryKind]) -> Result<usize, String> {
        let mut moved = 0;
        for (table, _) in TABLES {
            let rows = self.query(&format!(
                "SELECT <string>vv_id AS id, last_failure_class, retry_kind, next_allowed_refresh_at_ms AS next
                 FROM {table} WHERE (consecutive_failures ?? 0) > 0 AND (next_allowed_refresh_at_ms ?? 0) > $now;"
            ), json!({"now":now}))?;
            let changes: Vec<Value> = result_rows(&rows, 0)?.iter().filter_map(|row| {
                let id = row["id"].as_str()?;
                // An image source stores its kind only when its check failed as a whole.
                if table == "image_subscription" && row["retry_kind"].is_null() { return None; }
                let due = start_time(now, id);
                (row_kind(row).is_some_and(|kind| kinds.contains(&kind)) && row["next"].as_i64().is_some_and(|next| next > due))
                    .then(|| change(id, due, None))
            }).collect();
            moved += changes.len();
            self.write_next_tries(table, changes)?;
        }
        Ok(moved)
    }

    /// A stored wait beyond the longest of its kind came from a wrong clock.
    pub(crate) fn cap_stored_waits(&self, now: i64) -> Result<(), String> {
        let settings: crate::youtube_protection::YoutubeCooldownSettings = self
            .query("SELECT VALUE value FROM ONLY meta:youtube_cooldown_v1;", json!({}))?.first().and_then(Value::as_str)
            .and_then(|value| serde_json::from_str(value).ok()).unwrap_or_default();
        let youtube = settings.normalized().max_wait_ms();
        let longest = |kind: RetryKind| kind.wait_bounds_ms().1.max(if kind == RetryKind::Blocked { youtube } else { 0 });
        let limits: Vec<Value> = RetryKind::ALL.into_iter().map(|kind| json!({"kind":kind.name(),"latest":now.saturating_add(longest(kind))})).collect();
        let _guard = self.lock_trial_work()?;
        for (table, _) in TABLES {
            for limit in &limits {
                self.query(&format!(
                    "UPDATE {table} SET next_allowed_refresh_at_ms = $latest
                        WHERE (consecutive_failures ?? 0) > 0 AND retry_kind = $kind AND next_allowed_refresh_at_ms > $latest RETURN NONE;"
                ), limit.clone())?;
            }
        }
        let providers: Vec<Value> = Provider::ALL.into_iter().flat_map(|provider| RetryKind::ALL.map(|kind| json!({
            "provider":provider.name(),"reason":kind.name(),
            "latest":now.saturating_add(if provider == Provider::Youtube { youtube } else { kind.wait_bounds_ms().1 }),
        }))).collect();
        for limit in providers {
            self.query(
                "UPDATE downloader_policy_state SET next_eligible_probe_at_ms = $latest
                    WHERE mode = 'cooldown' AND provider = $provider AND (reason_class = $reason OR $provider = 'youtube')
                        AND next_eligible_probe_at_ms > $latest RETURN NONE;", limit)?;
        }
        Ok(())
    }

    /// A changed sign-in makes what waited for a sign-in or a security check due: the provider
    /// wait ends for one canary, and the sources follow one per minute.
    pub(crate) fn notice_changed_credentials(&self, paths: &AppPaths, now: i64) -> Result<Vec<Provider>, String> {
        let mut changed = Vec::new();
        for provider in Provider::ALL {
            let digest = self.credential_digest(paths, provider)?;
            let key = format!("provider_credential_seen_{}", provider.name());
            let seen = self.query("SELECT VALUE value FROM ONLY type::record('meta', $key);", json!({"key":key}))?;
            if seen.first().and_then(Value::as_str) == Some(digest.as_str()) {
                continue;
            }
            if seen.first().is_some_and(Value::is_string) {
                self.retry_after_credential_change(provider, now)?;
                changed.push(provider);
            }
            let _guard = self.lock_trial_work()?;
            self.query("UPSERT type::record('meta', $key) SET key=$key, value=$value RETURN NONE;",
                json!({"key":key,"value":digest}))?;
        }
        Ok(changed)
    }

    fn retry_after_credential_change(&self, provider: Provider, now: i64) -> Result<(), String> {
        let table = provider.table();
        let rows = self.query(&format!(
            "SELECT <string>vv_id AS id, last_failure_class, retry_kind FROM {table}
             WHERE (consecutive_failures ?? 0) > 0 AND (next_allowed_refresh_at_ms ?? 0) > $now ORDER BY id;"
        ), json!({"now":now}))?;
        let changes: Vec<Value> = result_rows(&rows, 0)?.iter()
            .filter(|row| matches!(row_kind(row), Some(RetryKind::SignIn | RetryKind::Challenge)))
            .filter_map(|row| row["id"].as_str())
            .enumerate()
            .map(|(order, id)| change(id, now.saturating_add((order as i64).saturating_mul(MINUTE_MS)), None))
            .collect();
        self.write_next_tries(table, changes)?;
        if provider != Provider::Youtube {
            // The wait of a YouTube credential belongs to that credential and stays with it.
            let _guard = self.lock_trial_work()?;
            self.query(
                "UPDATE downloader_policy_state SET next_eligible_probe_at_ms = $now
                    WHERE provider = $provider AND operation = $operation AND mode = 'cooldown'
                        AND reason_class IN ['sign_in', 'challenge']
                        AND (next_eligible_probe_at_ms ?? 0) > $now RETURN NONE;",
                json!({"now":now,"provider":provider.name(),"operation":PROVIDER_GATE_OPERATION}),
            )?;
        }
        Ok(())
    }

    /// Identifies the saved sign-in of a provider: the account in Options, the subscription
    /// sessions and the browsers the subscriptions name. Only a digest is kept.
    fn credential_digest(&self, paths: &AppPaths, provider: Provider) -> Result<String, String> {
        let mut digest = Sha256::new();
        match provider {
            Provider::Youtube => {
                let revision = crate::config::youtube_auth_revision(paths).map_err(|error| error.to_string())?;
                digest.update(revision.credential_generation.to_le_bytes());
                digest.update(revision.credential_fingerprint.as_bytes());
            }
            Provider::Instagram => {
                digest.update(std::fs::read(paths.instagram_global_auth_cookie_secret_path()).unwrap_or_default());
                digest.update(crate::jobs::resolve_global_instagram_browser_source(paths).unwrap_or_default().as_bytes());
            }
            Provider::Tiktok => {}
        }
        let mut sessions: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        let folder = paths.base_dir.join("secrets").join("subscriptions").join(provider.name());
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_file()) {
                sessions.insert(entry.file_name().to_string_lossy().into_owned(), std::fs::read(entry.path()).unwrap_or_default());
            }
        }
        for (name, content) in sessions {
            digest.update(name.as_bytes());
            digest.update(Sha256::digest(content));
        }
        let browsers = self.query(&format!(
            "SELECT <string>vv_id AS id, use_browser_cookies ?? 0 AS browser, browser_cookie_source ?? '' AS source
             FROM {} WHERE use_browser_cookies IN [1, true] ORDER BY id;", provider.table()
        ), json!({}))?;
        digest.update(serde_json::to_vec(&browsers).unwrap_or_default());
        Ok(hex::encode(digest.finalize()))
    }

    fn write_next_tries(&self, table: &str, changes: Vec<Value>) -> Result<(), String> {
        for page in changes.chunks(64) {
            let _guard = self.lock_trial_work()?;
            self.query(SET_NEXT_TRY, json!({"table":table,"changes":page}))?;
        }
        Ok(())
    }
}

fn change(id: &str, next: i64, hold: Option<&str>) -> Value {
    let (bound, uuid) = crate::surreal_desktop_jobs::exact_id_binding(id);
    json!({"bound":bound,"uuid":uuid,"next":next,"release":hold.is_some(),"hold":format!("~{}", hold.unwrap_or_default())})
}

/// The start of one run of the queue workers.
pub(crate) struct StartRetries {
    holds_released: bool,
    soon_done: bool,
    local_done: bool,
}

impl StartRetries {
    pub(crate) fn new() -> Self {
        Self { holds_released: false, soon_done: false, local_done: false }
    }

    /// One maintenance pass; each step runs once per start and is tried again while it fails.
    pub(crate) fn tick(&mut self, store: &SurrealTrial, paths: &AppPaths) -> Result<(), String> {
        let now = now_ms();
        if !self.holds_released {
            store.release_refresh_holds(now)?;
            self.holds_released = true;
        }
        if !self.soon_done && !crate::provider_start_gate::tool_check_pending(paths) {
            store.retry_soon_after_start(now, &[RetryKind::Soon])?;
            self.soon_done = true;
        }
        if !self.local_done && !crate::provider_start_gate::startup_checks_pending(paths) {
            store.retry_soon_after_start(now, &[RetryKind::Local])?;
            self.local_done = true;
        }
        store.cap_stored_waits(now)?;
        store.notice_changed_credentials(paths, now).map(|_| ())
    }
}
