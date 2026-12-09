//! The manual's dotted backend commands on the SurrealDB bridge (WP-0354 R6).
//!
//! The SQLite desktop served these through `agent_control::handle` (5a1d555). The same names,
//! input limits, confirmations and receipts are served here on the SurrealDB store functions
//! that the window's own commands call. Gates are the bridge's: the per-process bridge token,
//! an actor ID and a unique operation UUID on every request, the live-action switch for every
//! mutation, and queue workers for anything that queues or reopens work. Every mutation writes
//! its receipt under `diagnostics/agent_operations` before and after it runs; `operation.get`
//! reads it back, a repeated operation ID with the same input returns the stored receipt, and
//! one with different input is refused.
//!
//! Fields are read from `input` (the bridge's request shape) or from the top level (the SQLite
//! dispatcher's shape).
use sha2::{Digest, Sha256};

use super::*;

pub(super) const MANUAL_READS: &[&str] = &[
    "jobs.list", "jobs.inspect", "jobs.overview", "jobs.logs", "jobs.activity", "jobs.search",
    "downloads.presets", "downloads.batch_members", "library.query", "library.selection",
    "subscriptions.images.list", "subscriptions.index", "subscriptions.inspect",
    "tools.youtube_provider_status", "tools.voice_runtime_paths", "operation.get",
];
pub(super) const MANUAL_WRITES: &[&str] = &[
    "queue.pause", "queue.resume", "jobs.retry", "jobs.cancel", "jobs.purge_terminal_history",
    "downloads.pacing", "downloads.enqueue", "downloads.start_selected", "media.import_local",
];
/// Writes that queue or reopen work: they need the queue workers, which Safe Mode does not start.
const QUEUE_BOUND: &[&str] = &[
    "queue.resume", "jobs.retry", "jobs.cancel", "downloads.enqueue", "downloads.start_selected", "media.import_local",
];
/// Manual commands of the SQLite dispatcher this build does not serve, and why.
pub(super) const MANUAL_NOT_SERVED: &[(&str, &str)] = &[
    ("youtube.auth.status", "the session status reader was part of the removed session-import module"),
    ("youtube.auth.import_session", "sign-in happens only in the sign-in window in Options; session import was removed"),
    ("tools.chrome_connector_export", "the Chrome connector was removed; sign-in happens only in the sign-in window in Options"),
    ("library.relocate", "no SurrealDB store function relocates one item by hash-confirmed path yet"),
    ("tools.phase2_transfer_delay.arm", "the transfer-delay proof hook has no SurrealDB owner"),
    ("tools.phase2_transfer_delay.status", "the transfer-delay proof hook has no SurrealDB owner"),
    ("tools.recover_interrupted_phase2_proof", "the Phase 2 installer proof owner was removed with the SQLite runner"),
    ("tools.phase2_transfer_status", "the Phase 2 installer proof owner was removed with the SQLite runner"),
    ("tools.install_pack", "pack installs are started from Diagnostics; the private installer proof owner was removed"),
    ("tools.install_phase2", "pack installs are started from Diagnostics; the private installer proof owner was removed"),
    ("tools.voice_readiness", "the bounded readiness probe was not ported"),
    ("ui.viewport.inspect", "the viewport controller module was removed"),
    ("ui.viewport.set", "the viewport controller module was removed"),
    ("downloads.restart_current", "no SurrealDB store function restarts a download in place; use jobs.retry"),
    ("subscriptions.failed_downloads", "no SurrealDB store function lists failed subscription downloads by time range"),
    ("youtube.controlled_probe", "the controlled probe request has no SurrealDB store function"),
    ("youtube.return_to_baseline", "served only as the window command; not ported to the bridge"),
    ("localization.inspect", "use item_outputs, item_artifacts_list_v1 and localization_workspace_query"),
    ("localization.run", "use jobs_enqueue_localization_run_v1"),
    ("localization.references.generate", "voice reference generation is not served by the bridge"),
    ("localization.references.apply", "voice reference application is not served by the bridge"),
];

pub(super) fn serves(command: &str) -> bool {
    MANUAL_READS.contains(&command) || MANUAL_WRITES.contains(&command)
}

pub(super) fn mutates(command: &str) -> bool {
    MANUAL_WRITES.contains(&command)
}

fn field<'a>(request: &'a Value, key: &str) -> &'a Value {
    match &request["input"][key] {
        Value::Null => &request[key],
        value => value,
    }
}

fn token(value: &str) -> bool {
    !value.is_empty() && value.len() <= 80 && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}

fn job_ids(request: &Value) -> Result<Vec<String>, String> {
    let values = field(request, "job_ids").as_array().ok_or("job_ids array is required")?;
    if values.is_empty() || values.len() > 25 { return Err("select 1-25 exact job IDs".into()); }
    let mut result = Vec::new();
    for value in values {
        let id = value.as_str().ok_or("job IDs must be strings")?;
        if !token(id) || result.iter().any(|v| v == id) { return Err("invalid or duplicate job ID".into()); }
        result.push(id.to_string());
    }
    result.sort();
    Ok(result)
}

fn confirm(request: &Value, command: &str, ids: &[String]) -> Result<(), String> {
    let expected = format!("{}:{}", command.to_ascii_uppercase(), ids.join(","));
    if field(request, "confirmation").as_str() != Some(&expected) {
        return Err(format!("exact confirmation required: {expected}"));
    }
    Ok(())
}

fn bounded(request: &Value, key: &str, default: usize, maximum: usize) -> Result<usize, String> {
    match field(request, key) {
        Value::Null => Ok(default),
        value => value.as_u64().and_then(|value| usize::try_from(value).ok())
            .filter(|value| *value <= maximum && (key != "limit" || *value > 0))
            .ok_or_else(|| format!("{key} is outside its documented bounds")),
    }
}

fn json<T: serde::Serialize>(value: T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

/// The SQLite dispatcher's job projection: no raw parameters, redacted error and source URL.
fn safe_job(job: &Value) -> Value {
    let params: Value = job["params_json"].as_str()
        .and_then(|text| serde_json::from_str(text).ok()).unwrap_or(Value::Null);
    let redact = |value: &Value| if value.is_null() { Value::Null } else { desktop::redact_diagnostics_value(value.clone()) };
    json!({
        "id": job["id"], "type": job["job_type"], "status": job["status"], "progress": job["progress"],
        "title": job["target_title"], "track": job["track"], "batch_id": job["batch_id"],
        "item_id": job["item_id"], "attempt_no": job["attempt_no"], "error": redact(&job["error"]),
        "source_url": redact(&params["url"]), "created_at_ms": job["created_at_ms"],
        "started_at_ms": job["started_at_ms"], "finished_at_ms": job["finished_at_ms"],
        "retry_of_job_id": job["retry_of_job_id"], "replacement_job_id": job["retry_replacement_job_id"],
        "request_sleep_secs": params["yt_dlp_sleep_requests"], "download_sleep_secs": params["yt_dlp_sleep_interval"],
        "preset_id": params["preset_id"],
    })
}

/// The canonical job and its recorded attempts, read through the job detail projection.
fn job_with_attempts(store: &SurrealTrial, id: &str) -> Result<(Value, Vec<Value>), String> {
    let detail = json(store.desktop_job_detail(id).map_err(|_| format!("job not found: {id}"))?)?;
    let attempts: Vec<Value> = detail["attempts"].as_array().cloned().unwrap_or_default();
    let job = current_attempt_job(&detail, id).ok_or_else(|| format!("job not found: {id}"))?;
    Ok((job, attempts))
}

fn voice_runtime_paths(paths: &AppPaths) -> Result<Value, String> {
    use voxvulgi_engine::tools;
    let main = tools::python_venv_python_path(paths).map_err(|e| e.to_string())?;
    let cosy = tools::cosyvoice_venv_python_path(paths).map_err(|e| e.to_string())?;
    Ok(json!({"configuration_only":true,"readiness":"not asserted","executed_interpreters":"not asserted",
        "user_data_root":paths.base_dir,"runtime_root":paths.runtime_root(),"generation_root":paths.runtime_generation_root(),
        "main_interpreter":main,"cosy_interpreter":cosy,"python_models_dir":paths.python_models_dir(),
        "openvoice_models_dir":paths.python_models_dir().join("openvoice_v2"),
        "kokoro_warmup_probe":paths.python_models_dir().join("kokoro").join(".warmup_ok"),
        "huggingface_cache_dir":paths.huggingface_cache_dir(),"kokoro_cache_repo":paths.huggingface_cache_dir().join("hub").join("models--hexgrad--Kokoro-82M"),
        "cosy_backend_dir":paths.cosyvoice_backend_dir(),"cosy_model_dir":paths.cosyvoice_model_parent_dir().join("CosyVoice2-0.5B")}))
}

fn read(store: &SurrealTrial, paths: &AppPaths, command: &str, request: &Value) -> Result<Value, String> {
    use voxvulgi_engine::{config, tools};
    match command {
        "jobs.list" => {
            let limit = field(request, "limit").as_u64().unwrap_or(50).clamp(1, 200) as usize;
            let offset = field(request, "offset").as_u64().unwrap_or(0).min(1_000_000) as usize;
            let rows = json(store.desktop_list_jobs(limit, offset)?)?;
            let jobs: Vec<Value> = rows.as_array().into_iter().flatten().map(safe_job).collect();
            Ok(json!({"jobs":jobs,"limit":limit,"offset":offset,"scope":"paged_canonical_job_store","next_offset":offset+limit}))
        }
        "jobs.inspect" => {
            let jobs = job_ids(request)?.iter().map(|id| {
                let (job, attempts) = job_with_attempts(store, id)?;
                let mut value = safe_job(&job);
                value["attempts"] = attempts.iter().take(5).map(|attempt| safe_job(&attempt["job"])).collect();
                Ok(value)
            }).collect::<Result<Vec<_>, String>>()?;
            Ok(json!({"jobs":jobs,"scope":"exact_canonical_ids"}))
        }
        "jobs.logs" => {
            use std::io::{Read, Seek, SeekFrom};
            let selected = job_ids(request)?;
            if selected.len() != 1 { return Err("jobs.logs requires exactly one job ID".into()); }
            let (job, _) = job_with_attempts(store, &selected[0])?;
            // Only this job's own file in the job log folder is ever opened.
            let log = paths.job_logs_dir().join(format!("{}.jsonl", selected[0]));
            let mut file = std::fs::File::open(&log).map_err(|error| format!("job log is not available: {error}"))?;
            let len = file.metadata().map_err(|e| e.to_string())?.len();
            let start = len.saturating_sub(65536);
            file.seek(SeekFrom::Start(start)).map_err(|e| e.to_string())?;
            let mut bytes = Vec::new();
            file.take(65536).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
            let text = String::from_utf8_lossy(&bytes);
            let lines: Vec<Value> = text.lines().skip(usize::from(start > 0)).map(|line| {
                desktop::redact_diagnostics_value(serde_json::from_str::<Value>(line).unwrap_or_else(|_| json!(line)))
            }).collect();
            Ok(json!({"job_id":job["id"],"tail":lines,"truncated":start>0,"max_bytes":65536}))
        }
        "jobs.overview" => {
            let mut value = json(store.desktop_jobs_overview(field(request, "view").as_str(), field(request, "track").as_str())?)?;
            if let Some(rows) = value["jobs"].as_array() {
                value["jobs"] = rows.iter().map(safe_job).collect();
            }
            value["scope"] = json!("canonical_counts_with_bounded_previews");
            Ok(value)
        }
        "jobs.activity" => {
            let mut page = store.desktop_operator_activity_page(
                paths, field(request, "source").as_str().unwrap_or("all"), field(request, "view").as_str().unwrap_or("now"),
                field(request, "offset").as_u64().unwrap_or(0) as usize,
                field(request, "limit").as_u64().unwrap_or(20).clamp(1, 50) as usize,
            )?;
            if let Some(rows) = page["jobs"].as_array_mut() {
                for row in rows {
                    if let Some(job) = row["job"].as_object_mut() { job.remove("params_json"); }
                    *row = desktop::redact_diagnostics_value(row.clone());
                }
            }
            Ok(page)
        }
        "jobs.search" => {
            let query = match field(request, "query") { Value::Null => "", value => value.as_str().ok_or("query must be text")? };
            let page = json(store.desktop_jobs_search_page(
                query, bounded(request, "limit", 200, 500)?, bounded(request, "offset", 0, usize::MAX)?,
                field(request, "track").as_str(), field(request, "subscription_id").as_str(), field(request, "status").as_str(),
                None, None,
            )?)?;
            let jobs: Vec<Value> = page["jobs"].as_array().into_iter().flatten().map(safe_job).collect();
            Ok(json!({"jobs":jobs,"filtered_total":page["filtered_total"],"limit":page["limit"],"offset":page["offset"]}))
        }
        "downloads.presets" => json(config::load_download_presets_config(paths).map_err(|e| e.to_string())?),
        "downloads.batch_members" => {
            let batch = field(request, "batch_id").as_str().filter(|s| token(s)).ok_or("valid batch_id required")?;
            Ok(json!({"batch_id":batch,"job_ids":store.desktop_queued_download_batch_ids(batch)?,"scope":"whole_canonical_queued_foreground_batch"}))
        }
        "library.query" | "library.selection" => {
            let options: library::LibraryQueryOptions = serde_json::from_value(
                match field(request, "options") { Value::Null => json!({}), value => value.clone() },
            ).map_err(|error| format!("invalid canonical library predicates: {error}"))?;
            if command == "library.selection" {
                json(store.desktop_library_selection_snapshot(&options)?)
            } else {
                json(store.desktop_query_library_items(
                    bounded(request, "limit", 200, 1000)?, bounded(request, "offset", 0, usize::MAX)?, &options,
                )?)
            }
        }
        "subscriptions.images.list" => json(store.desktop_image_subscriptions()?),
        "subscriptions.index" => json(store.desktop_subscription_index_status(
            paths, field(request, "job_id").as_str().ok_or("job_id is required")?,
        )?),
        "subscriptions.inspect" => {
            let id = field(request, "subscription_id").as_str().filter(|id| !id.trim().is_empty() && id.len() <= 256)
                .ok_or("subscription_id requires an exact nonempty ID of at most 256 bytes")?;
            let limit = match field(request, "limit") {
                Value::Null => 500,
                value => value.as_u64().filter(|limit| (1..=500).contains(limit))
                    .ok_or("limit must be an integer from 1 through 500")? as usize,
            };
            json(store.desktop_youtube_subscription_videos(id, limit)?)
        }
        "tools.youtube_provider_status" => Ok(json!({
            "install": tools::youtube_po_provider_install_status(paths),
            "runtime": tools::youtube_po_provider_runtime_status(paths),
            "verification": tools::youtube_po_provider_verification_progress(paths),
            "scope": "same_process_passive_status_no_install_start_or_full_tree_verification",
        })),
        "tools.voice_runtime_paths" => voice_runtime_paths(paths),
        _ => Err("unsupported command; read /agent/capabilities and /agent/manual".into()),
    }
}

fn write(
    app: &tauri::AppHandle, store: &SurrealTrial, paths: &AppPaths, command: &str, request: &Value,
) -> Result<Value, String> {
    use voxvulgi_engine::config;
    let queue = app.try_state::<DesktopQueue>();
    if QUEUE_BOUND.contains(&command) && queue.is_none() {
        return Err("Queue workers are disabled in safe mode".into());
    }
    let wake = || if let Some(queue) = queue.as_ref() { queue.workers.wake() };
    match command {
        "queue.pause" | "queue.resume" => {
            let control = store.desktop_set_queue_paused(command == "queue.pause")?;
            wake();
            Ok(if command == "queue.pause" {
                json!({"queue":control,"safe_mode":queue.is_none(),"completion":"new dispatch paused; selected permissions revoked; inspect canonical running jobs"})
            } else {
                json!({"queue":control,"completion":"resumed; inspect canonical jobs and output quality receipts"})
            })
        }
        "jobs.retry" | "jobs.cancel" => {
            let selected = job_ids(request)?;
            if command == "jobs.cancel" { confirm(request, command, &selected)?; }
            // Validate the whole selection before changing any row.
            for id in &selected { job_with_attempts(store, id)?; }
            let results: Vec<Value> = selected.iter().map(|id| {
                let outcome = if command == "jobs.retry" {
                    store.desktop_retry_job(paths, id).and_then(json).map(|row| json!({
                        "original_job_id": id, "ok": true,
                        "job": {"id": row["id"], "attempt_no": row["attempt_no"], "status": row["status"]},
                        "reopened": row["id"] == id.as_str(),
                    }))
                } else {
                    store.desktop_cancel_job(paths, id).and_then(|_| job_with_attempts(store, id))
                        .map(|(job, _)| json!({"original_job_id": id, "ok": true, "job": safe_job(&job)}))
                };
                outcome.unwrap_or_else(|error| json!({
                    "original_job_id": id, "ok": false, "error": error,
                    "recovery": "inspect job attempts with jobs.inspect before repeating",
                }))
            }).collect();
            wake();
            Ok(json!({"all_succeeded":results.iter().all(|r| r["ok"] == true),"results":results,"completion":"operation result; verify replacement progress separately"}))
        }
        "jobs.purge_terminal_history" => {
            let older_than_days = field(request, "older_than_days").as_u64().filter(|v| *v <= 3650).ok_or("older_than_days must be 0-3650")? as u32;
            let include_succeeded = field(request, "include_succeeded").as_bool().ok_or("include_succeeded must be a boolean")?;
            let dry_run = field(request, "dry_run").as_bool().ok_or("dry_run must be a boolean")?;
            if !dry_run {
                let expected = format!("JOBS.PURGE_TERMINAL_HISTORY:{older_than_days}:{include_succeeded}");
                if field(request, "confirmation").as_str() != Some(expected.as_str()) {
                    return Err(format!("exact confirmation required: {expected}"));
                }
            }
            json(store.desktop_purge_terminal_job_history(paths, older_than_days, include_succeeded, dry_run)?)
        }
        "downloads.pacing" => {
            let expected = field(request, "preset_id").as_str().ok_or("preset_id is required")?;
            let sleep = field(request, "request_sleep_secs").as_u64().filter(|v| *v <= 600).ok_or("request_sleep_secs must be 0-600")?;
            let download = field(request, "download_sleep_secs").as_u64().filter(|v| *v <= 3600).ok_or("download_sleep_secs must be 0-3600")?;
            let saved = config::update_download_presets_config(paths, |mut current| {
                if current.default_preset_id.as_deref() != Some(expected) {
                    return Err(voxvulgi_engine::EngineError::InstallFailed("default preset changed; reload".into()));
                }
                let preset = current.presets.iter_mut().find(|p| p.id == expected)
                    .ok_or_else(|| voxvulgi_engine::EngineError::InstallFailed("preset missing".into()))?;
                preset.yt_dlp_sleep_requests = sleep as u32;
                preset.yt_dlp_sleep_interval = download as u32;
                Ok(current)
            }).map_err(|e| e.to_string())?;
            Ok(json!({"saved":saved,"running_attempts_changed":false,"applies_to":"new submissions, retries and queued jobs at execution"}))
        }
        "downloads.enqueue" => {
            let urls = field(request, "urls").as_array().ok_or("urls is required")?;
            if urls.is_empty() || urls.len() > 25 { return Err("provide 1-25 URLs".into()); }
            let urls = urls.iter().map(|v| v.as_str().filter(|s| s.len() <= 2048).map(str::to_string).ok_or("invalid URL".to_string()))
                .collect::<Result<Vec<_>, _>>()?;
            if !field(request, "mode").is_null() {
                return Err("a selected start is a separate step in this build: enqueue first, then downloads.start_selected".into());
            }
            let queue = queue.as_ref().ok_or("Queue workers are disabled in safe mode")?;
            let rows = if queue.workers.saves_destinations() {
                json(queue.workers.enqueue_installed_video_batch(paths, urls, super::super::installed_download_request(
                    None, field(request, "output_dir").as_str().map(str::to_string),
                    field(request, "preset_id").as_str().map(str::to_string), None,
                ))?)?
            } else {
                if !field(request, "output_dir").is_null() || !field(request, "preset_id").is_null() {
                    return Err("an isolated profile downloads into its own worker folder; output_dir and preset_id are not accepted".into());
                }
                json(queue.workers.enqueue_desktop_video_batch(urls)?)?
            };
            queue.workers.wake();
            let jobs: Vec<Value> = rows.as_array().into_iter().flatten().map(safe_job).collect();
            Ok(json!({"jobs":jobs,"completion":"queued_only; inspect canonical jobs for progress"}))
        }
        "downloads.start_selected" => {
            let values = field(request, "job_ids").as_array().filter(|v| !v.is_empty() && v.len() <= 1500).ok_or("select 1-1500 exact job IDs")?;
            let selected = values.iter().map(|v| v.as_str().filter(|s| token(s)).map(str::to_string).ok_or("invalid job ID"))
                .collect::<Result<Vec<_>, _>>()?;
            let mode = field(request, "mode").as_str().filter(|m| matches!(*m, "only" | "continue_all")).ok_or("mode must be only or continue_all")?;
            let result = json(store.desktop_start_selected_downloads(paths, &selected, mode)?)?;
            wake();
            Ok(result)
        }
        "media.import_local" => {
            let path = field(request, "media_path").as_str().ok_or("media_path required")?;
            let row = json(store.desktop_import_local_file(paths, path, true, false)?)?;
            wake();
            Ok(json!({"admission":{"job":safe_job(&row)},"completion":"queued canonical work; inspect jobs; global pause is preserved"}))
        }
        _ => Err("unsupported command; read /agent/capabilities and /agent/manual".into()),
    }
}

fn receipt_path(paths: &AppPaths, actor: &str, operation: &str) -> std::path::PathBuf {
    let key = format!("{:x}", Sha256::digest(format!("{actor}\0{operation}").as_bytes()));
    paths.base_dir.join("diagnostics").join("agent_operations").join(format!("{key}.json"))
}

fn read_receipt(path: &std::path::Path) -> Option<Value> {
    std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok())
}

fn write_receipt(path: &std::path::Path, receipt: &Value) -> Result<(), String> {
    let parent = path.parent().ok_or("operation receipt has no folder")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, receipt.to_string()).map_err(|e| e.to_string())?;
    std::fs::rename(&temporary, path).map_err(|e| e.to_string())
}

/// The request as it is hashed and never stored: without the bridge token or a seat key (WP-0358).
fn request_hash(request: &Value) -> String {
    let mut hashed = request.clone();
    if let Some(object) = hashed.as_object_mut() { object.remove("bridge_token"); object.remove("seat_key"); }
    format!("{:x}", Sha256::digest(hashed.to_string().as_bytes()))
}

/// A mutation receipt before execution. `actor_verified` (WP-0358, additive): true when the actor
/// is a verified seat name, false when `actor_id` was self-declared with the full token.
fn new_receipt(operation: &str, actor: &str, command: &str, hash: &str, actor_verified: bool) -> Value {
    json!({
        "operation_id": operation, "actor_id": actor, "actor_verified": actor_verified, "command": command,
        "request_hash": hash, "status": "running", "process_id": std::process::id(),
        "started_at_ms": desktop::now_epoch_ms_i64(),
        "poll": "POST /agent/command with command=operation.get and same actor_id/operation_id",
    })
}

/// Called by `bridge_command` after the credentials, actor, operation UUID and live-action gates.
pub(super) fn handle(request: &Value, actor_verified: bool) -> (&'static str, String) {
    let command = request["command"].as_str().unwrap_or_default();
    let actor = request["actor_id"].as_str().unwrap_or_default();
    let operation = request["operation_id"].as_str().unwrap_or_default();
    if !token(actor) {
        return ("400 Bad Request", json!({"error":"actor_id is required (1-80 letters, digits, dot, colon, dash, underscore)"}).to_string());
    }
    let (app, store, paths) = match bridge_store() {
        Ok(target) => target,
        Err(_) => return ("503 Service Unavailable", json!({"error":"VoxVulgi is still starting"}).to_string()),
    };
    if command == "operation.get" {
        return match read_receipt(&receipt_path(&paths, actor, operation)) {
            Some(receipt) => ("200 OK", receipt.to_string()),
            None => ("404 Not Found", json!({"error":"operation not found"}).to_string()),
        };
    }
    if !mutates(command) {
        return match read(&store, &paths, command, request) {
            Ok(value) => ("200 OK", json!({"ok":true,"command":command,"result":value}).to_string()),
            Err(error) => ("400 Bad Request", json!({"ok":false,"error":error}).to_string()),
        };
    }
    let path = receipt_path(&paths, actor, operation);
    let hash = request_hash(request);
    if let Some(prior) = read_receipt(&path) {
        if prior["request_hash"] != hash.as_str() {
            return ("409 Conflict", json!({"error":"operation_id already used for different input"}).to_string());
        }
        return ("200 OK", prior.to_string());
    }
    let mut receipt = new_receipt(operation, actor, command, &hash, actor_verified);
    if let Err(error) = write_receipt(&path, &receipt) {
        return ("500 Internal Server Error", json!({"error":format!("cannot persist operation before execution: {error}")}).to_string());
    }
    let outcome = write(app, &store, &paths, command, request);
    receipt["finished_at_ms"] = json!(desktop::now_epoch_ms_i64());
    let status = match outcome {
        Ok(result) => {
            receipt["status"] = json!("completed");
            receipt["result"] = result;
            "200 OK"
        }
        Err(error) => {
            receipt["status"] = json!("failed");
            receipt["error"] = json!(error);
            "422 Unprocessable Entity"
        }
    };
    if let Err(error) = write_receipt(&path, &receipt) {
        receipt["receipt_persisted"] = json!(false);
        receipt["receipt_error"] = json!(error);
    }
    (status, receipt.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0354_manual_dotted_commands_are_listed_gated_and_never_both_served_and_refused() {
        let manual = desktop::agent_control::catalog();
        let names: Vec<&str> = manual["commands"].as_array().unwrap().iter().filter_map(|c| c["name"].as_str()).collect();
        for command in MANUAL_READS.iter().chain(MANUAL_WRITES) {
            assert!(names.contains(command), "{command} must be described in the manual");
            assert!(!MANUAL_NOT_SERVED.iter().any(|(name, _)| name == command), "{command}");
        }
        // Every dotted manual command is either served or listed with its reason.
        for name in names.iter().filter(|name| name.contains('.')) {
            assert!(serves(name) || MANUAL_NOT_SERVED.iter().any(|(missing, _)| missing == name), "{name}");
        }
        for command in QUEUE_BOUND {
            assert!(serves(command), "{command}");
        }
        assert!(mutates("jobs.retry") && mutates("queue.pause") && !mutates("jobs.list") && !mutates("operation.get"));
    }

    #[test]
    fn wp0354_manual_inputs_keep_the_sqlite_limits_and_confirmations() {
        let ids = |list: Value| job_ids(&json!({"input": {"job_ids": list}}));
        assert_eq!(ids(json!(["b", "a"])).unwrap(), ["a", "b"]);
        assert!(ids(json!([])).is_err() && ids(json!(["a", "a"])).is_err() && ids(json!(["has space"])).is_err());
        assert!(ids(Value::Array((0..26).map(|n| json!(format!("job-{n}"))).collect())).is_err());
        // The SQLite dispatcher's top-level shape is accepted too.
        assert_eq!(job_ids(&json!({"job_ids": ["x"]})).unwrap(), ["x"]);
        let selected = vec!["a".to_string(), "b".to_string()];
        assert!(confirm(&json!({"confirmation": "JOBS.CANCEL:a,b"}), "jobs.cancel", &selected).is_ok());
        assert!(confirm(&json!({"confirmation": "JOBS.CANCEL:a"}), "jobs.cancel", &selected).unwrap_err().contains("JOBS.CANCEL:a,b"));
        assert_eq!(bounded(&json!({}), "limit", 200, 500).unwrap(), 200);
        assert!(bounded(&json!({"limit": 0}), "limit", 200, 500).is_err() && bounded(&json!({"limit": 501}), "limit", 200, 500).is_err());
    }

    #[test]
    fn wp0354_operation_receipts_are_keyed_by_actor_and_operation_and_never_hold_the_token() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("app"));
        let path = receipt_path(&paths, "agent.one", "6f1c1d0e-5a57-4d0b-9a61-0d3d4c1b2a90");
        assert!(path.starts_with(paths.base_dir.join("diagnostics").join("agent_operations")));
        assert_ne!(path, receipt_path(&paths, "agent.two", "6f1c1d0e-5a57-4d0b-9a61-0d3d4c1b2a90"));
        assert_eq!(read_receipt(&path), None);
        let with_token = json!({"bridge_token": "secret-one", "command": "queue.pause", "actor_id": "agent.one"});
        let other_token = json!({"bridge_token": "secret-two", "command": "queue.pause", "actor_id": "agent.one"});
        assert_eq!(request_hash(&with_token), request_hash(&other_token), "the token is not part of the operation identity");
        assert_ne!(request_hash(&with_token), request_hash(&json!({"command": "queue.resume", "actor_id": "agent.one"})));
        write_receipt(&path, &json!({"status": "completed", "request_hash": request_hash(&with_token)})).unwrap();
        let stored = std::fs::read_to_string(&path).unwrap();
        assert!(!stored.contains("secret-one"));
        assert_eq!(read_receipt(&path).unwrap()["status"], "completed");
        let job = safe_job(&json!({"id": "j", "job_type": "download_direct_url", "status": "failed",
            "params_json": "{\"url\":\"https://example.test/v\",\"preset_id\":\"p\"}", "error": "boom"}));
        assert_eq!((job["id"].as_str(), job["preset_id"].as_str()), (Some("j"), Some("p")));
        assert!(job.get("params_json").is_none(), "raw parameters never leave the bridge");
    }

    #[test]
    fn wp0358_receipt_records_actor_verified() {
        let token = new_receipt("op", "someone", "queue.pause", "hash", false);
        assert_eq!((token["actor_id"].as_str(), token["actor_verified"].as_bool()), (Some("someone"), Some(false)));
        let seat = new_receipt("op", "agent-1", "queue.pause", "hash", true);
        assert_eq!((seat["actor_id"].as_str(), seat["actor_verified"].as_bool()), (Some("agent-1"), Some(true)));
        assert_eq!((seat["status"].as_str(), seat["request_hash"].as_str()), (Some("running"), Some("hash")));
        // A seat request acts as the seat name: the credentials step writes it into actor_id.
        let key = format!("vvseat1.agent-1.{}", "a".repeat(64));
        let registry = crate::agent_bridge_guard::SeatRegistry::with_seats(vec![crate::agent_bridge_guard::SeatRecord {
            seat: "agent-1".into(), key_sha256: crate::agent_bridge_guard::seat_key_sha256(&key), enabled: true, created_at_ms: 0,
        }]);
        let mut request = json!({"seat_key": key, "command": "queue.pause"});
        assert_eq!(crate::agent_bridge_guard::command_credentials(&mut request, None, &registry, &crate::agent_bridge_guard::SeatLimiter::new(), &["queue.pause"], &mut None), Ok(true));
        let receipt = new_receipt("op", request["actor_id"].as_str().unwrap(), "queue.pause", &request_hash(&request), true);
        assert_eq!((receipt["actor_id"].as_str(), receipt["actor_verified"].as_bool()), (Some("agent-1"), Some(true)));
        assert!(!receipt.to_string().contains(&key));
    }

    #[test]
    fn wp0358_request_hash_strips_seat_key() {
        let base = json!({"command": "queue.pause", "actor_id": "agent-1", "operation_id": "op"});
        let mut with_seat = base.clone();
        with_seat["seat_key"] = json!(format!("vvseat1.agent-1.{}", "b".repeat(64)));
        let mut other_seat = base.clone();
        other_seat["seat_key"] = json!(format!("vvseat1.agent-1.{}", "c".repeat(64)));
        let mut with_token = base.clone();
        with_token["bridge_token"] = json!("secret");
        assert_eq!(request_hash(&with_seat), request_hash(&base));
        assert_eq!(request_hash(&other_seat), request_hash(&base));
        assert_eq!(request_hash(&with_token), request_hash(&base), "an operation retried across the upgrade keeps its hash");
        assert_ne!(request_hash(&base), request_hash(&json!({"command": "queue.resume", "actor_id": "agent-1", "operation_id": "op"})));
    }
}
