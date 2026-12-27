use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::json;

use crate::library::{
    canonical_media_source, media_path_observations,
    DownloadPreflightRow, MediaPathObservation, MEDIA_PATH_OBSERVATION_TTL,
};
use crate::paths::AppPaths;
use crate::surreal_media_observation::{probe_stored_media_path, ObservedMediaPath};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::now_ms;
use crate::video_libraries::VideoLibraryRow;

const DOWNLOAD_PREFLIGHT: &str = r#"
BEGIN READ ONLY;
LET $keys = $sources.map(|$source| type::record('media_source_identity',
    string::slice($source.identity, 1)));
LET $identities = SELECT service, media_id, library_item_id, active_job_id, failed_url, last_error
    FROM $keys WHERE service != NONE;
LET $linked = array::distinct($identities.map(|$row| $row.library_item_id)
    .filter(|$id| $id != NULL AND $id != NONE))
    .map(|$id| type::record('library_item', $id));
LET $by_id = SELECT vv_id, title, media_path, file_status, source_uri
    FROM $linked WHERE vv_id != NONE;
-- WP-0372 (VV-0372-TD-005): the addresses arrive guarded and raw, so a row stored typed before
-- the guard is still found.
LET $uri_keys = array::concat($urls.map(|$url| string::slice($url, 1)), $urls_raw);
LET $by_uri = SELECT vv_id, title, media_path, file_status, source_uri
    FROM library_item WITH INDEX idx_vv_library_uri
    WHERE source_uri IN $uri_keys ORDER BY created_at_ms DESC, vv_id;
LET $media_services = array::distinct($sources.map(|$source| $source.service));
LET $media_ids = $sources.map(|$source| string::slice($source.literal_media_id, 1));
LET $excluded = SELECT VALUE string::concat(service, '__', media_id) FROM playlist_exclusion
    WHERE service IN $media_services AND media_id IN $media_ids AND (restored_at_ms = NULL OR restored_at_ms = NONE);
LET $target_keys = $targets.map(|$target| string::slice($target, 1));
LET $jobs = SELECT vv_id, target_key, status, error FROM job WITH INDEX idx_vv_job_target
    WHERE target_key IN $target_keys;
LET $paths = array::distinct(array::concat(
    $by_id.map(|$row| $row.media_path), $by_uri.map(|$row| $row.media_path)));
-- An observation is keyed by the SHA-256 of its path's typed key, as the transfer and every
-- keyed writer store it; a path without a keyed row may still have a row found by path (no
-- index, so that scan runs only for such paths). The keyed row wins, as in library hydration.
LET $keyed = SELECT path, state, observed_at_ms, source, duration_ms, next_refresh_at_ms, invalidated_at_ms
    FROM $paths.map(|$path| type::record('media_availability_observation',
        crypto::sha256(encoding::json::encode([['str', $path]])))) WHERE path != NONE;
LET $other_paths = array::complement($paths, $keyed.map(|$row| $row.path));
LET $others = IF array::len($other_paths) != 0 {
    SELECT path, state, observed_at_ms, source, duration_ms, next_refresh_at_ms, invalidated_at_ms
        FROM media_availability_observation WHERE path IN $other_paths
} ELSE { [] };
LET $observations = array::concat($keyed, $others)
    .filter(|$row| $row.invalidated_at_ms = NONE OR $row.invalidated_at_ms = NULL);
RETURN {identities:$identities, by_id:$by_id, by_uri:$by_uri,
    excluded:$excluded, jobs:$jobs, observations:$observations};
COMMIT;
"#;

#[derive(Deserialize)]
struct Identity {
    service: String,
    media_id: String,
    library_item_id: Option<String>,
    active_job_id: Option<String>,
    failed_url: Option<String>,
    last_error: Option<String>,
}

#[derive(Deserialize)]
struct ExistingItem {
    vv_id: String,
    title: String,
    media_path: String,
    file_status: Option<String>,
    source_uri: Option<String>,
}

#[derive(Deserialize)]
struct ExistingJob {
    vv_id: String,
    target_key: String,
    status: String,
    error: Option<String>,
}

#[derive(Deserialize)]
struct Observation {
    path: String,
    state: String,
    observed_at_ms: i64,
    source: String,
    duration_ms: i64,
    next_refresh_at_ms: i64,
}

/// Preflight status and observation state of one probe result.
fn preflight_outcome(observation: MediaPathObservation) -> (&'static str, &'static str) {
    match observation {
        MediaPathObservation::Present => ("present", "present"),
        MediaPathObservation::Missing => ("missing", "missing"),
        MediaPathObservation::Slow => ("storage_slow", "slow"),
        MediaPathObservation::Unreachable => ("storage_unreachable", "unreachable"),
    }
}

/// A probe result of this path no older than `MEDIA_PATH_OBSERVATION_TTL`, as the preflight of
/// the SQLite desktop reused it, so repeated preflights of one list do not probe the NAS again.
/// Deletes, relocations and restores drop the entry (`invalidate_media_path_observation_memory`).
fn recent_preflight_observation(path: &str) -> Option<MediaPathObservation> {
    let cache = media_path_observations().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    cache.get(path).filter(|(observed_at, _)| observed_at.elapsed() <= MEDIA_PATH_OBSERVATION_TTL)
        .map(|(_, observation)| *observation)
}

#[derive(Deserialize)]
struct PreflightSnapshot {
    identities: Vec<Identity>,
    by_id: Vec<ExistingItem>,
    by_uri: Vec<ExistingItem>,
    excluded: HashSet<String>,
    jobs: Vec<ExistingJob>,
    observations: Vec<Observation>,
}

impl SurrealTrial {
    /// A library file without a current stored observation is probed once, bounded, through the
    /// active root alias, and the result is stored (SQLite `observe_media_path_for_preflight`).
    pub fn desktop_download_preflight(&self, paths: &AppPaths, urls: &[String]) -> Result<Vec<DownloadPreflightRow>, String> {
        if urls.len() > 1_500 {
            return Err("Provide at most 1500 video URLs".into());
        }
        let sources: Vec<_> = urls.iter().map(|url| canonical_media_source(url)).collect();
        let targets: Vec<_> = urls.iter()
            .map(|url| crate::job_target_migration::download_target_key(url, None)).collect();
        let bindings: Vec<_> = sources.iter().flatten().map(|source| json!({
            "service":source.service,"literal_media_id":format!("~{}", source.media_id),
            "identity":format!("~{}__{}", source.service, source.media_id)
        })).collect();
        let lookups: HashSet<_> = sources.iter().flatten().map(|source| source.canonical_url.as_str())
            .chain(urls.iter().map(String::as_str)).collect();
        let (guarded, raw) = crate::surreal_store_text::guarded_and_raw(lookups.iter().copied());
        let query = self.query(DOWNLOAD_PREFLIGHT, json!({
            "sources":bindings, "urls":guarded, "urls_raw":raw, "targets":targets.iter().flatten()
                .map(|key| format!("~{key}")).collect::<Vec<_>>()
        }))?;
        let snapshot: PreflightSnapshot = serde_json::from_value(query.into_iter()
            .find(|value| value.get("identities").is_some()).ok_or("Missing download preflight snapshot")?)
            .map_err(|error| format!("Invalid download preflight snapshot: {error}"))?;
        let identity: HashMap<_, _> = snapshot.identities.iter()
            .map(|item| ((item.service.as_str(), item.media_id.as_str()), item)).collect();
        let by_id: HashMap<_, _> = snapshot.by_id.iter().map(|item| (item.vv_id.as_str(), item)).collect();
        let by_uri: HashMap<_, _> = snapshot.by_uri.iter().rev()
            .filter_map(|item| Some((item.source_uri.as_deref()?, item))).collect();
        let jobs: HashMap<_, _> = snapshot.jobs.iter().map(|job| (job.target_key.as_str(), job)).collect();
        let observations: HashMap<_, _> = snapshot.observations.iter()
            .map(|entry| (entry.path.as_str(), entry)).collect();
        let mut seen = HashSet::new();
        let mut pending_probes = HashMap::<&str, Vec<usize>>::new();
        let now = now_ms();
        let mut rows = Vec::with_capacity(urls.len());
        for (input_index, (url, source)) in urls.iter().zip(&sources).enumerate() {
            let mut row = DownloadPreflightRow {
                input_index, url: url.clone(), status: "invalid".into(),
                service: None, media_id: None, library_item_id: None, library_title: None,
                media_path: None, active_job_id: None, failed_url: None, last_error: None,
                observation_state: None, observation_observed_at_ms: None, observation_source: None,
                observation_duration_ms: None, observation_age_ms: None, observation_refresh_in_ms: None,
            };
            if let Some(source) = source {
                row.service = Some(source.service.clone());
                row.media_id = Some(source.media_id.clone());
                let key = (source.service.as_str(), source.media_id.as_str());
                if seen.insert(key) {
                    let identity = identity.get(&key).copied();
                    let job = targets[input_index].as_deref().and_then(|key| jobs.get(key)).copied();
                    let linked = identity.and_then(|entry| entry.library_item_id.as_deref())
                        .and_then(|id| by_id.get(id)).copied();
                    let item = linked
                        .or_else(|| by_uri.get(source.canonical_url.as_str()).copied())
                        .or_else(|| by_uri.get(url.as_str()).copied());
                    row.active_job_id = identity.and_then(|entry| entry.active_job_id.clone())
                        .or_else(|| job.filter(|entry| matches!(entry.status.as_str(), "queued" | "running"))
                            .map(|entry| entry.vv_id.clone()));
                    row.failed_url = identity.and_then(|entry| entry.failed_url.clone());
                    row.last_error = identity.and_then(|entry| entry.last_error.clone())
                        .or_else(|| job.and_then(|entry| entry.error.clone()));
                    if let Some(item) = item {
                        row.library_item_id = Some(item.vv_id.clone());
                        row.library_title = Some(item.title.clone());
                        row.media_path = Some(item.media_path.clone());
                    }
                    row.status = if snapshot.excluded.contains(&format!("{}__{}", source.service, source.media_id)) {
                        "playlist_excluded"
                    } else if item.and_then(|item| item.file_status.as_deref())
                        .is_some_and(|status| matches!(status, "operator_deleted" | "delete_pending")) {
                        "operator_deleted"
                    } else if row.active_job_id.is_some() {
                        "active"
                    } else if let Some(item) = item {
                        if let Some(observation) = observations.get(item.media_path.as_str()) {
                            row.observation_state = Some(observation.state.clone());
                            row.observation_source = Some(observation.source.clone());
                            row.observation_observed_at_ms = Some(observation.observed_at_ms);
                            row.observation_duration_ms = Some(observation.duration_ms);
                            row.observation_age_ms = Some(now.saturating_sub(observation.observed_at_ms));
                            row.observation_refresh_in_ms = Some(observation.next_refresh_at_ms.saturating_sub(now).max(0));
                        }
                        match observations.get(item.media_path.as_str()).filter(|value| value.next_refresh_at_ms > now) {
                            Some(observation) => match observation.state.as_str() {
                                "present" => "present",
                                "missing" => "missing",
                                "slow" => "storage_slow",
                                _ => "storage_unreachable",
                            },
                            None if Path::new(&item.media_path).is_absolute() => {
                                row.observation_source = Some("bounded_preflight".into());
                                match recent_preflight_observation(&item.media_path) {
                                    Some(recent) => {
                                        let (status, state) = preflight_outcome(recent);
                                        row.observation_state = Some(state.into());
                                        status
                                    }
                                    None => {
                                        pending_probes.entry(&item.media_path).or_default().push(input_index);
                                        row.observation_state = Some("not_checked".into());
                                        "storage_slow"
                                    }
                                }
                            }
                            None => "storage_unreachable",
                        }
                    } else {
                        "ready"
                    }.into();
                } else {
                    row.status = "duplicate_input".into();
                }
            }
            rows.push(row);
        }
        let observed = complete_copy_path_probes(paths, &mut rows, pending_probes);
        self.commit_media_observations(&observed);
        Ok(rows)
    }

    pub fn desktop_video_libraries(&self) -> Result<Vec<VideoLibraryRow>, String> {
        let values = self.query(r#"
            SELECT vv_id AS id, name, root_path, (active = 1 OR active = true) AS active,
                (<string>vv_id = meta:active_video_library_id.value) AS selected, kind,
                false AS exists, created_at_ms, updated_at_ms
            FROM video_library ORDER BY active DESC, updated_at_ms DESC, name;
        "#, json!({}))?;
        let mut rows: Vec<VideoLibraryRow> = serde_json::from_value(
            values.into_iter().next().ok_or("Missing video libraries")?,
        ).map_err(|error| format!("Invalid native video library: {error}"))?;
        for row in &mut rows {
            row.exists = crate::paths::path_is_dir_bounded(Path::new(&row.root_path), Duration::from_millis(700));
        }
        Ok(rows)
    }
}

/// Probes each pending stored path once (active alias resolved for the probe only) on at most
/// four callers of the bounded pool for at most three seconds, fills the rows, and returns what
/// was observed for the store. A path not reached in time keeps `storage_slow` / `not_checked`.
fn complete_copy_path_probes(
    paths: &AppPaths, rows: &mut [DownloadPreflightRow], pending: HashMap<&str, Vec<usize>>,
) -> Vec<ObservedMediaPath> {
    let mut pending: Vec<_> = pending.into_iter().collect();
    pending.sort_unstable_by_key(|(_, indexes)| indexes[0]);
    let deadline = Instant::now() + Duration::from_secs(3);
    let next = AtomicUsize::new(0);
    let results = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..pending.len().min(4)).map(|_| scope.spawn(|| {
            let mut results = Vec::new();
            while Instant::now() < deadline {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some((path, _)) = pending.get(index) else { break };
                results.push((index, probe_stored_media_path(paths, path)));
            }
            results
        })).collect();
        workers.into_iter().filter_map(|worker| worker.join().ok()).flatten().collect::<Vec<_>>()
    });
    for (index, observed) in &results {
        let (status, state) = preflight_outcome(observed.observation);
        crate::library::cache_media_path_observation(pending[*index].0, observed.observation);
        for &row in &pending[*index].1 {
            rows[row].status = status.into();
            rows[row].observation_state = Some(state.into());
        }
    }
    results.into_iter().map(|(_, observed)| observed).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::invalidate_media_path_observation_memory;

    #[test]
    fn wp0354_preflight_probe_result_is_reused_for_thirty_seconds_and_dropped_on_invalidation() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("clip.mp4");
        std::fs::write(&file, b"media").unwrap();
        let path = file.to_string_lossy().into_owned();
        let paths = AppPaths::new(temp.path().join("profile"));
        assert_eq!(MEDIA_PATH_OBSERVATION_TTL, Duration::from_secs(30));
        assert_eq!(recent_preflight_observation(&path), None);

        let row = || DownloadPreflightRow {
            input_index: 0, url: "https://example.test/clip".into(), status: "storage_slow".into(),
            service: None, media_id: None, library_item_id: None, library_title: None,
            media_path: Some(path.clone()), active_job_id: None, failed_url: None, last_error: None,
            observation_state: Some("not_checked".into()), observation_observed_at_ms: None,
            observation_source: Some("bounded_preflight".into()), observation_duration_ms: None,
            observation_age_ms: None, observation_refresh_in_ms: None,
        };
        let mut rows = vec![row()];
        complete_copy_path_probes(&paths, &mut rows, HashMap::from([(path.as_str(), vec![0])]));
        assert_eq!((rows[0].status.as_str(), rows[0].observation_state.as_deref()), ("present", Some("present")));

        // The file goes away; within the window the earlier result is reused without a probe.
        std::fs::remove_file(&file).unwrap();
        assert_eq!(recent_preflight_observation(&path), Some(MediaPathObservation::Present));
        assert_eq!(preflight_outcome(MediaPathObservation::Present), ("present", "present"));

        // A delete, relocation or restore of the path drops it, so the next preflight probes again.
        invalidate_media_path_observation_memory(&path);
        assert_eq!(recent_preflight_observation(&path), None);
        let mut rows = vec![row()];
        complete_copy_path_probes(&paths, &mut rows, HashMap::from([(path.as_str(), vec![0])]));
        assert_eq!((rows[0].status.as_str(), rows[0].observation_state.as_deref()), ("missing", Some("missing")));
    }

    #[test]
    fn wp0354_preflight_reads_observations_by_the_hashed_path_key() {
        // The key every keyed writer and the transfer use: sha256 of the JSON [["str", path]].
        assert!(DOWNLOAD_PREFLIGHT.contains(
            "type::record('media_availability_observation',
        crypto::sha256(encoding::json::encode([['str', $path]])))"
        ) || DOWNLOAD_PREFLIGHT.contains(
            "type::record('media_availability_observation',
        crypto::sha256(encoding::json::encode([['str', $path]])))"
        ));
        assert!(!DOWNLOAD_PREFLIGHT.contains("type::record('media_availability_observation', $path)"));
    }
}
