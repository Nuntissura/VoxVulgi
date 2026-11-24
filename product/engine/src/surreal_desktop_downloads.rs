use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::json;

use crate::library::{
    canonical_media_source, probe_media_path_read_only, DownloadPreflightRow, MediaPathObservation,
};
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
LET $by_uri = SELECT vv_id, title, media_path, file_status, source_uri
    FROM library_item WITH INDEX idx_vv_library_uri
    WHERE source_uri IN $urls ORDER BY created_at_ms DESC, vv_id;
LET $youtube_ids = $sources.filter(|$source| $source.service = 'youtube').map(|$source| $source.media_id);
LET $excluded = SELECT VALUE media_id FROM playlist_exclusion WHERE service='youtube'
    AND media_id IN $youtube_ids AND (restored_at_ms = NULL OR restored_at_ms = NONE);
LET $target_keys = $targets.map(|$target| string::slice($target, 1));
LET $jobs = SELECT vv_id, target_key, status, error FROM job WITH INDEX idx_vv_job_target
    WHERE target_key IN $target_keys;
LET $paths = array::distinct(array::concat(
    $by_id.map(|$row| $row.media_path), $by_uri.map(|$row| $row.media_path)));
LET $observation_records = $paths.map(|$path| type::record('media_availability_observation', $path));
LET $observations = SELECT path, state, observed_at_ms, source, duration_ms, next_refresh_at_ms
    FROM $observation_records WHERE path != NONE
        AND (invalidated_at_ms = NONE OR invalidated_at_ms = NULL);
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
    pub fn desktop_download_preflight(&self, urls: &[String]) -> Result<Vec<DownloadPreflightRow>, String> {
        if urls.len() > 1_500 {
            return Err("Provide at most 1500 video URLs".into());
        }
        let sources: Vec<_> = urls.iter().map(|url| canonical_media_source(url)).collect();
        let targets: Vec<_> = urls.iter()
            .map(|url| crate::job_target_migration::download_target_key(url, None)).collect();
        let bindings: Vec<_> = sources.iter().flatten().map(|source| json!({
            "service":source.service,"media_id":source.media_id,
            "identity":format!("~{}__{}", source.service, source.media_id)
        })).collect();
        let lookups: HashSet<_> = sources.iter().flatten().map(|source| source.canonical_url.as_str())
            .chain(urls.iter().map(String::as_str)).collect();
        let query = self.query(DOWNLOAD_PREFLIGHT, json!({
            "sources":bindings, "urls":lookups, "targets":targets.iter().flatten()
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
                    row.status = if source.service == "youtube" && snapshot.excluded.contains(&source.media_id) {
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
                                pending_probes.entry(&item.media_path).or_default().push(input_index);
                                row.observation_state = Some("not_checked".into());
                                row.observation_source = Some("bounded_preflight".into());
                                "storage_slow"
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
        complete_copy_path_probes(&mut rows, pending_probes);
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

fn complete_copy_path_probes(rows: &mut [DownloadPreflightRow], pending: HashMap<&str, Vec<usize>>) {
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
                results.push((index, probe_media_path_read_only(PathBuf::from(path))));
            }
            results
        })).collect();
        workers.into_iter().filter_map(|worker| worker.join().ok()).flatten().collect::<Vec<_>>()
    });
    for (index, result) in results {
        let (status, state) = match result {
            MediaPathObservation::Present => ("present", "present"),
            MediaPathObservation::Missing => ("missing", "missing"),
            MediaPathObservation::Slow => ("storage_slow", "slow"),
            MediaPathObservation::Unreachable => ("storage_unreachable", "unreachable"),
        };
        for &row in &pending[index].1 {
            rows[row].status = status.into();
            rows[row].observation_state = Some(state.into());
        }
    }
}
