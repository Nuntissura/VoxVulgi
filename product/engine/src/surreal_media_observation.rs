//! Stored media availability observations on the SurrealDB store (WP-0354 R2).
//!
//! The SQLite library stored the result of every fresh storage probe (present, missing, slow,
//! unreachable, with its observation time and its next refresh time) through
//! `commit_media_path_observation_if_current`. This is that write on SurrealDB, with the same
//! triggers: the download preflight, the execution-boundary probes of the job queue (repair
//! gate, missing-file repair approval, queue reconcile, manual redownload) and the library file
//! delete. A library list or query never probes storage; it reads what these triggers stored.
//!
//! A row is keyed like every migrated observation: the SHA-256 of the JSON `[["str", path]]`.
//! The stored path is the library row's own text; it is never rewritten.
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::library::{
    cache_media_path_observation, emit_media_path_probe_completed, media_path_observation_generation,
    media_path_observation_refresh_after_ms, media_path_observation_state, media_path_probe_details,
    MediaPathObservation,
};
use crate::paths::AppPaths;
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::now_ms;

/// One transaction for all entries. A new path gets its keyed row. An existing row is replaced
/// only when it was not invalidated at or after the probe started and holds no observation newer
/// than the probe's start, which is the SQLite upsert's `WHERE`. A concurrent writer of the same
/// row makes the second commit fail with a retryable conflict (SurrealDB snapshot isolation);
/// the caller drops that result, as the SQLite commit dropped a refused write.
const COMMIT_OBSERVATIONS: &str = r#"
BEGIN TRANSACTION;
FOR $entry IN $entries {
    LET $key = type::record('media_availability_observation', $entry.key);
    IF $key.path = NONE {
        CREATE $key SET path = string::slice($entry.path, 1), state = $entry.state,
            observed_at_ms = $entry.observed_at_ms, source = $entry.source,
            duration_ms = $entry.duration_ms, next_refresh_at_ms = $entry.next_refresh_at_ms,
            invalidated_at_ms = NULL RETURN NONE;
    } ELSE IF ($key.invalidated_at_ms = NONE OR $key.invalidated_at_ms = NULL
            OR $key.invalidated_at_ms < $entry.started_at_ms)
        AND $key.observed_at_ms <= $entry.started_at_ms {
        UPDATE $key SET state = $entry.state, observed_at_ms = $entry.observed_at_ms,
            source = $entry.source, duration_ms = $entry.duration_ms,
            next_refresh_at_ms = $entry.next_refresh_at_ms, invalidated_at_ms = NULL RETURN NONE;
    };
};
RETURN { committed: (SELECT VALUE [path, state, observed_at_ms, source]
    FROM $entries.map(|$entry| type::record('media_availability_observation', $entry.key))
    WHERE path != NONE) };
COMMIT;
"#;

/// The record key of a path's observation: SHA-256 of the JSON `[["str", path]]`.
pub(crate) fn media_observation_key(path: &str) -> String {
    hex::encode(Sha256::digest(serde_json::to_vec(&[["str", path]]).unwrap_or_default()))
}

/// What a probe must remember from before it touched storage, so a result that an invalidation
/// overtook is not stored.
#[derive(Clone, Copy)]
pub(crate) struct MediaProbeStart {
    generation: u64,
    started_at_ms: i64,
    started: Instant,
}

impl MediaProbeStart {
    pub(crate) fn begin(path: &str) -> Self {
        Self { generation: media_path_observation_generation(path), started_at_ms: now_ms(), started: Instant::now() }
    }

    /// A probe that started `ms` earlier than it did, for the stale-commit tests.
    #[cfg(test)]
    pub(crate) fn backdated(mut self, ms: i64) -> Self {
        self.started_at_ms -= ms;
        self
    }
}

impl ObservedMediaPath {
    /// A probe of `path`'s resolved location that the caller ran itself after `start`.
    pub(crate) fn finish(path: &str, observation: MediaPathObservation, start: MediaProbeStart) -> Self {
        Self { path: path.to_owned(), observation, source: "fresh_probe", start, duration: start.started.elapsed() }
    }
}

pub(crate) struct ObservedMediaPath {
    /// The library row's stored path, never the alias-resolved location.
    pub(crate) path: String,
    pub(crate) observation: MediaPathObservation,
    pub(crate) source: &'static str,
    pub(crate) start: MediaProbeStart,
    pub(crate) duration: Duration,
}

/// Resolves the active root alias for the probe only and runs the bounded read-only probe.
/// A failed alias resolution counts as unreachable, as in the SQLite fresh probe.
pub(crate) fn probe_stored_media_path(paths: &AppPaths, path: &str) -> ObservedMediaPath {
    let start = MediaProbeStart::begin(path);
    let (observation, source) = match crate::root_rebind::resolve_active_alias_path(paths, Path::new(path), false) {
        Ok(candidate) => {
            // The alias target must answer only when the path went through it; a read that fell
            // back to the stored path (its target is absent or does not answer) is judged by the
            // stored path's own root, as the SQLite read was.
            let through_alias = candidate.as_path() != Path::new(path);
            let alias_root = crate::root_rebind::active_alias_target(paths, path).filter(|_| through_alias);
            (crate::media_probe::probe_media_path_under(candidate, alias_root), "fresh_probe")
        }
        Err(_) => (MediaPathObservation::Unreachable, "root_alias_resolution_failed"),
    };
    ObservedMediaPath { path: path.to_owned(), observation, source, start, duration: start.started.elapsed() }
}

impl SurrealTrial {
    /// The SQLite `library::observe_media_path_fresh`: an execution-boundary probe that never
    /// reads the 30 s cache, resolves the active alias for the probe only, and stores its result.
    pub(crate) fn observe_media_path_fresh(&self, paths: &AppPaths, path: &str) -> MediaPathObservation {
        let generation = media_path_observation_generation(path);
        crate::diagnostics::emit_trace_event(
            paths, "media_path_probe_started", "info",
            media_path_probe_details(None, generation, "nas_bounded_worker_pool", None, None),
        );
        let observed = probe_stored_media_path(paths, path);
        let (observation, duration) = (observed.observation, observed.duration);
        let source = if observed.source == "fresh_probe" { "nas_bounded_worker_pool" } else { observed.source };
        self.commit_media_observations(&[observed]);
        emit_media_path_probe_completed(paths, None, generation, observation, source, duration);
        observation
    }

    /// Stores probe results that no invalidation overtook and returns how many were stored.
    /// Best effort like the SQLite commit: a refused or failed write leaves the earlier row, and
    /// the caller still acts on the probe result it holds.
    pub(crate) fn commit_media_observations(&self, observed: &[ObservedMediaPath]) -> usize {
        let observed_at_ms = now_ms();
        let current: Vec<&ObservedMediaPath> = observed.iter()
            .filter(|entry| !entry.path.is_empty()
                && media_path_observation_generation(&entry.path) == entry.start.generation)
            .collect();
        if current.is_empty() { return 0; }
        let entries: Vec<Value> = current.iter().map(|entry| json!({
            "key": media_observation_key(&entry.path),
            "path": format!("~{}", entry.path),
            "state": media_path_observation_state(entry.observation),
            "observed_at_ms": observed_at_ms,
            "source": entry.source,
            "duration_ms": entry.duration.as_millis() as i64,
            "next_refresh_at_ms": observed_at_ms + media_path_observation_refresh_after_ms(entry.observation),
            "started_at_ms": entry.start.started_at_ms,
        })).collect();
        let Ok(result) = self.query(COMMIT_OBSERVATIONS, json!({"entries": entries})) else { return 0 };
        let Some(rows) = result.iter().find_map(|value| value.get("committed")).and_then(Value::as_array) else {
            return 0;
        };
        let mut committed = 0;
        for entry in current {
            let state = media_path_observation_state(entry.observation);
            let stored = rows.iter().any(|row| row[0].as_str() == Some(entry.path.as_str())
                && row[1].as_str() == Some(state) && row[2].as_i64() == Some(observed_at_ms)
                && row[3].as_str() == Some(entry.source));
            if stored && media_path_observation_generation(&entry.path) == entry.start.generation {
                cache_media_path_observation(&entry.path, entry.observation);
                committed += 1;
            }
        }
        committed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0354_observation_key_is_the_sha256_of_the_typed_json_path_key() {
        // The migration and every keyed writer hash the JSON [["str", path]] (no spaces).
        let path = r"\\MIR\video\Channel\clip.mp4";
        let json = format!("[[\"str\",{}]]", serde_json::to_string(path).unwrap());
        assert_eq!(media_observation_key(path), hex::encode(Sha256::digest(json.as_bytes())));
        assert_ne!(media_observation_key(path), media_observation_key(&path.to_lowercase()), "the path is not normalised");
    }

    #[test]
    fn wp0354_refresh_intervals_are_the_sqlite_ones() {
        use MediaPathObservation::*;
        assert_eq!([Present, Missing, Unreachable, Slow].map(media_path_observation_refresh_after_ms),
            [3_600_000, 120_000, 30_000, 15_000]);
        assert_eq!([Present, Missing, Unreachable, Slow].map(media_path_observation_state),
            ["present", "missing", "unreachable", "slow"]);
    }

    #[test]
    fn wp0354_the_commit_guard_is_the_sqlite_upsert_guard() {
        for needle in [
            "$key.invalidated_at_ms < $entry.started_at_ms",
            "$key.observed_at_ms <= $entry.started_at_ms",
            "invalidated_at_ms = NULL RETURN NONE",
            "type::record('media_availability_observation', $entry.key)",
        ] {
            assert!(COMMIT_OBSERVATIONS.contains(needle), "{needle}");
        }
        assert!(!COMMIT_OBSERVATIONS.contains("FROM media_availability_observation"), "no table scan on a commit");
    }
}
