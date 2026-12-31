use std::sync::Arc;

use serde_json::{json, Value};
use tauri::Manager;
use voxvulgi_engine::{jobs, library, paths::AppPaths, subscriptions, surreal_trial::SurrealTrial};
use voxvulgi_engine::localization_offline_proof::OfflineLocalizationProofRequest;

use crate as desktop;
use crate::agent_bridge_guard as guard;
#[path = "surreal_desktop_bridge_manual.rs"]
mod manual;
use super::{library_ids, provider_uses_saved_session, queue_provider_subscription, queue_provider_subscriptions, DesktopQueue, MIGRATION, PROFILE_KIND};

const BRIDGE_READS: &[&str] = &[
    "jobs_list", "jobs_list_live", "jobs_detail", "jobs_overview", "jobs_groups_page",
    "jobs_legacy_queue_classification",
    "jobs_queue_control_get", "library_list", "library_get_many", "library_query",
    "library_collection_snapshot", "library_query_rows", "library_download_preflight",
    "localization_workspace_query", "item_outputs", "item_artifacts_list_v1", "item_qc_report_v1_load",
    "youtube_subscriptions_list", "youtube_subscription_overview", "instagram_subscriptions_list",
    "tiktok_subscriptions_list", "image_subscriptions_list",
    "youtube_subscriptions_find_known_source", "youtube_subscriptions_preview_output_dir",
    "youtube_subscriptions_archive_stats", "youtube_subscription_groups_list",
    "subscription_videos_page", "voice_templates_list", "voice_templates_get", "voice_cast_packs_list",
    "root_rebind_dry_run",
];
const BRIDGE_QUEUE_WRITES: &[&str] = &[
    "jobs_queue_control_set", "jobs_cancel", "jobs_retry", "jobs_enqueue_download_batch", "jobs_enqueue_instagram_batch",
    "jobs_enqueue_tiktok_batch", "jobs_enqueue_image_batch", "jobs_start_selected_downloads",
    "youtube_subscriptions_queue_one", "instagram_subscriptions_queue_one", "tiktok_subscriptions_queue_one",
    "youtube_subscriptions_subscribe", "youtube_subscriptions_upsert",
    "youtube_subscription_groups_upsert", "youtube_subscription_groups_set_for_subscription",
    "instagram_subscriptions_subscribe", "instagram_subscriptions_upsert",
    "tiktok_subscriptions_subscribe", "tiktok_subscriptions_upsert",
    "youtube_subscriptions_queue_all_active", "youtube_subscriptions_queue_group",
    "instagram_subscriptions_queue_all_active", "tiktok_subscriptions_queue_all_active",
    "instagram_subscriptions_delete", "tiktok_subscriptions_delete",
    "image_subscriptions_queue_one", "image_subscriptions_queue_due",
    "image_subscriptions_upsert", "image_subscriptions_archive",
    "youtube_subscriptions_stop", "youtube_subscriptions_resume",
    "instagram_subscriptions_stop", "instagram_subscriptions_resume",
    "tiktok_subscriptions_stop", "tiktok_subscriptions_resume",
    "image_subscriptions_stop", "image_subscriptions_resume",
    "subscription_videos_exclude", "subscription_videos_restore", "downloads_allow_again",
    "jobs_enqueue_import_local", "jobs_enqueue_asr_local", "jobs_enqueue_translate_local", "jobs_enqueue_diarize_local_v1",
    "jobs_enqueue_localization_run_v1", "jobs_enqueue_dub_voice_preserving_v1",
    "jobs_enqueue_mix_dub_preview_v1", "jobs_enqueue_mux_dub_preview_v1",
    "jobs_enqueue_separate_audio_spleeter", "jobs_enqueue_separate_audio_demucs_v1",
    "speakers_upsert",
];
const BRIDGE_EXPORTS: &[&str] = &[
    "subtitles_export_doc_srt", "subtitles_export_doc_vtt",
    "item_export_source_media", "item_export_mux_preview_mp4",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BridgeRoute {
    Health, State, Capabilities, Manual, JobsTracks, SubscriptionsActivity,
    ProviderVerifyStatus, ProviderVerifyStart, Navigate, Snapshot, Dump,
    UiAudit, UiAction, Command, SubscriptionStatus, FreezeEvent, FreezeDump,
    LocalizationProofStatus, LocalizationProofStart,
}

struct BridgeEndpoint {
    route: BridgeRoute,
    method: &'static str,
    path: &'static str,
    bridge_token: bool,
    description: &'static str,
}

const fn endpoint(
    route: BridgeRoute, method: &'static str, path: &'static str, bridge_token: bool, description: &'static str,
) -> BridgeEndpoint {
    BridgeEndpoint { route, method, path, bridge_token, description }
}

/// The one route table of the SurrealDB bridge: dispatch and `/agent/capabilities` both read it,
/// so a route cannot be served without being listed or listed without being served.
const BRIDGE_ENDPOINTS: &[BridgeEndpoint] = &[
    endpoint(BridgeRoute::Health, "GET", "/agent/health", false, "Liveness; use a timeout of at most 3 seconds."),
    endpoint(BridgeRoute::State, "GET", "/agent/state", false, "Current page, version, headless mode and UI action availability."),
    endpoint(BridgeRoute::Capabilities, "GET", "/agent/capabilities", false, "Routes and backend commands this SurrealDB build serves."),
    endpoint(BridgeRoute::Manual, "GET", "/agent/manual", false, "Built-in product manual, the same document as Options -> User manual."),
    endpoint(BridgeRoute::JobsTracks, "GET", "/agent/jobs_tracks", false, "Job track runtime state."),
    endpoint(BridgeRoute::SubscriptionsActivity, "GET", "/agent/subscriptions_activity", false, "YouTube subscription refresh activity."),
    endpoint(BridgeRoute::ProviderVerifyStatus, "GET", "/agent/provider_verify", false, "Headless without queue workers: provider verification progress."),
    endpoint(BridgeRoute::ProviderVerifyStart, "POST", "/agent/provider_verify", true, "Headless without queue workers: {bridge_token,actor_id,operation_id}; start provider verification."),
    endpoint(BridgeRoute::Navigate, "POST", "/agent/navigate", true, "{bridge_token,page,item_id?,section_id?}; no desktop focus."),
    endpoint(BridgeRoute::Snapshot, "POST", "/agent/snapshot", true, "{bridge_token,subfolder?,label?,scroll_top?,mode?}; saved PNG path, up to 30 seconds."),
    endpoint(BridgeRoute::Dump, "POST", "/agent/dump", true, "{bridge_token,subfolder?,label?}; state and console dump path."),
    endpoint(BridgeRoute::UiAudit, "POST", "/agent/ui_audit", true, "{bridge_token,limit?,include_offscreen?}; semantic UI inventory."),
    endpoint(BridgeRoute::UiAction, "POST", "/agent/ui_action", true, "{bridge_token,audit_id,action,actor_id,expected_product_action_id,...}; audited safe UI actions."),
    endpoint(BridgeRoute::Command, "POST", "/agent/command", true, "{bridge_token or seat_key,actor_id,operation_id,command,input}; only the commands listed by /agent/capabilities. Queue and export commands follow `actions_enabled`."),
    endpoint(BridgeRoute::SubscriptionStatus, "POST", "/agent/subscription_status", false, "Headless only: {id,status}; status deleted or normal, attributed to assistant; subscription, video, metadata and history records are kept; returns the updated row and the canceled refresh-job count."),
    endpoint(BridgeRoute::FreezeEvent, "POST", "/agent/freeze_event", false, "Worker telemetry ingress; event one of freeze_detected, freeze_recovered, worker_alive, heartbeat_source_acknowledged; worker_alive and heartbeat_source_acknowledged at most 2 a second, freeze_detected and freeze_recovered exempt, 20 a second overall."),
    endpoint(BridgeRoute::FreezeDump, "POST", "/agent/freeze_dump", false, "{limit?,note?}; at most once per 10 seconds; written even while the WebView is hung."),
    endpoint(BridgeRoute::LocalizationProofStatus, "GET", "/agent/localization_offline_proof", false, "Isolated headless profile only: offline localization proof state, run ID and summary."),
    endpoint(BridgeRoute::LocalizationProofStart, "POST", "/agent/localization_offline_proof", false, "Isolated headless profile with queue workers and a running queue: {media_path,asr_lang?,proof_run_id,proof_started_at_ms}; media inside the profile; runs the offline localization proof on the desktop job queue."),
];

/// SQLite-variant routes this build answers with 404, and why.
const BRIDGE_UNAVAILABLE_ENDPOINTS: &[(&str, &str, &str)] = &[];

fn resolve_endpoint(method: &str, path: &str) -> Option<&'static BridgeEndpoint> {
    BRIDGE_ENDPOINTS.iter().find(|endpoint| endpoint.method == method && endpoint.path == path)
}

#[cfg(test)]
fn resolve_route(method: &str, path: &str) -> Option<BridgeRoute> {
    resolve_endpoint(method, path).map(|endpoint| endpoint.route)
}

/// WP-0358 token gate: every route flagged `bridge_token` except `/agent/command`, whose
/// credentials (token or seat key) `bridge_command` checks. Never inside the handlers.
fn route_gate(endpoint: &BridgeEndpoint, body: &str) -> Result<(), guard::Refusal> {
    if endpoint.bridge_token && endpoint.route != BridgeRoute::Command {
        guard::token_gate(body, desktop::AGENT_UI_ACTION_TOKEN.get().map(String::as_str))?;
    }
    Ok(())
}

pub(crate) fn bridge_route(method: &str, path: &str, body: &str) -> (&'static str, String) {
    let Some(endpoint) = resolve_endpoint(method, path) else {
        return ("404 Not Found", json!({"error":"This route is not served by this build; GET /agent/capabilities lists the served routes"}).to_string());
    };
    if let Err(refusal) = route_gate(endpoint, body) {
        return guard::refuse(refusal, method, path);
    }
    match endpoint.route {
        BridgeRoute::Health => ("200 OK", json!({"status":"ok"}).to_string()),
        BridgeRoute::State => ("200 OK", desktop::agent_handle_state()),
        BridgeRoute::Capabilities => ("200 OK", bridge_capabilities().to_string()),
        BridgeRoute::Manual => ("200 OK", desktop::agent_control::catalog().to_string()),
        BridgeRoute::JobsTracks => bridge_jobs_tracks(),
        BridgeRoute::SubscriptionsActivity => bridge_subscriptions_activity(),
        BridgeRoute::ProviderVerifyStatus => super::provider_probe::status(),
        BridgeRoute::ProviderVerifyStart => super::provider_probe::start(body),
        BridgeRoute::Navigate => desktop::agent_handle_navigate(body),
        BridgeRoute::Snapshot => desktop::agent_handle_snapshot(body),
        BridgeRoute::Dump => desktop::agent_handle_dump(body),
        BridgeRoute::UiAudit => desktop::agent_handle_ui_request("audit", body),
        BridgeRoute::UiAction => desktop::agent_handle_ui_request("action", body),
        BridgeRoute::Command => bridge_command(body),
        BridgeRoute::SubscriptionStatus => bridge_subscription_status(body),
        // WP-0221: both write files under the effective trace folder and run on the bridge
        // thread, so the report is still produced while the WebView main thread is frozen.
        // WP-0358: freeze_event shape first, then its rate gate; freeze_dump under its slot. The
        // in-app "Capture freeze report now" calls the dump handler directly, unlimited.
        BridgeRoute::FreezeEvent => bridge_freeze_event(body),
        BridgeRoute::FreezeDump => guard::gated_freeze_dump(|| desktop::agent_handle_freeze_dump(body))
            .unwrap_or_else(|refusal| guard::refuse(refusal, method, path)),
        BridgeRoute::LocalizationProofStatus => bridge_localization_proof_status(),
        BridgeRoute::LocalizationProofStart => bridge_localization_proof_start(body),
    }
}

fn bridge_freeze_event(body: &str) -> (&'static str, String) {
    let event = match desktop::agent_parse_freeze_event(body) {
        Ok(event) => event,
        Err(desktop::AgentFreezeEventRejection::InvalidJson) => {
            return ("400 Bad Request", r#"{"error":"invalid json"}"#.to_string());
        }
        Err(desktop::AgentFreezeEventRejection::UnknownEvent) => {
            return guard::refuse(guard::Refusal::unknown_event(), "POST", "/agent/freeze_event");
        }
    };
    if let Err(refusal) = guard::admit_freeze_event(&event.event) {
        return guard::refuse(refusal, "POST", "/agent/freeze_event");
    }
    desktop::agent_write_freeze_event(event)
}

fn bridge_capabilities() -> Value {
    let app = desktop::AGENT_APP_HANDLE.get();
    let workers_enabled = app.is_some_and(|app| app.try_state::<DesktopQueue>().is_some());
    let queue_paused = if workers_enabled {
        app.and_then(|app| app.try_state::<Arc<SurrealTrial>>())
            .and_then(|store| store.desktop_queue_control().ok()).map(|state| state.paused)
    } else { Some(true) };
    let headless = bridge_headless();
    // Same conditions `provider_probe` enforces: headless, and no queue workers.
    let provider_verify = headless && !workers_enabled;
    let actions_enabled = live_actions_enabled(headless, desktop::agent_live_actions_enabled());
    let endpoints: Vec<Value> = BRIDGE_ENDPOINTS.iter()
        .filter(|endpoint| match endpoint.route {
            BridgeRoute::ProviderVerifyStatus | BridgeRoute::ProviderVerifyStart => provider_verify,
            BridgeRoute::SubscriptionStatus | BridgeRoute::LocalizationProofStatus => headless,
            BridgeRoute::LocalizationProofStart => headless && workers_enabled,
            _ => true,
        })
        .map(|endpoint| json!({
            "method": endpoint.method, "path": endpoint.path,
            "bridge_token": endpoint.bridge_token,
            "seat_key": endpoint.route == BridgeRoute::Command,
            "description": endpoint.description,
        }))
        .collect();
    let unavailable: Vec<Value> = BRIDGE_UNAVAILABLE_ENDPOINTS.iter()
        .map(|(method, path, reason)| json!({"method": method, "path": path, "reason": reason}))
        .collect();
    json!({
        "profile": PROFILE_KIND.get(),
        "profile_root": desktop::AGENT_BRIDGE_FILES_DIR.get(),
        "runtime": app.and_then(|app| app.try_state::<AppPaths>()).map(|paths| paths.runtime_provenance()),
        "migration": MIGRATION.get(), "queue_paused": queue_paused,
        "app_version": env!("CARGO_PKG_VERSION"),
        "agent_headless": headless,
        // One gate for both live UI actions and backend mutations, as in the SQLite catalog.
        "actions_enabled": actions_enabled,
        "actions_disabled_reason": if actions_enabled { Value::Null } else {
            json!("VOXVULGI_AGENT_LIVE_ACTIONS explicitly disables live mutations (/agent/ui_action and the queue and export commands of /agent/command); inspection remains available")
        },
        "endpoints": endpoints,
        "unavailable_endpoints": unavailable,
        "bridge_limits": guard::bridge_limits(),
        "seat_commands": guard::SEAT_ALLOWED_COMMANDS,
        "commands": BRIDGE_READS, "queue_commands": if workers_enabled { BRIDGE_QUEUE_WRITES } else { &[] },
        "export_commands": BRIDGE_EXPORTS,
        "command_request": {
            "path": "/agent/command",
            "fields": ["bridge_token", "actor_id", "operation_id", "command", "input"],
            "operation_id": "unique UUID",
            "max_body_bytes": 128 * 1024,
        },
        "manual": "/agent/manual",
        // R6: the manual's dotted commands. Reads are always served; mutations follow
        // `actions_enabled`, and those that queue or reopen work also need the queue workers.
        "manual_commands": manual::MANUAL_READS,
        "manual_mutation_commands": manual::MANUAL_WRITES,
        "manual_commands_not_served": manual::MANUAL_NOT_SERVED.iter()
            .map(|(name, reason)| json!({"name": name, "reason": reason})).collect::<Vec<_>>(),
        "manual_command_catalog_supported": true,
        // WP-0359: the Sourcebook registry; writes listed only while actions are enabled, the
        // proof command only on the isolated --agent-headless profile.
        "sourcebook_commands": super::sourcebook_commands::capabilities(actions_enabled),
        "sourcebook_fetch": super::sourcebook_commands::fetch_capabilities(),
        "manual_note": "The manual is the shared product document. Its dotted commands listed in `manual_commands` and `manual_mutation_commands` are served by POST /agent/command with their fields inside `input` or at the top level; those in `manual_commands_not_served` and any endpoint absent from `endpoints` are not served by this build.",
        "provider_verify": provider_verify.then_some("/agent/provider_verify"),
        "coverage": "partial_native_desktop",
    })
}

fn bridge_store() -> Result<(&'static tauri::AppHandle, Arc<SurrealTrial>, AppPaths), (&'static str, String)> {
    let app = desktop::AGENT_APP_HANDLE.get()
        .ok_or_else(|| ("503 Service Unavailable", json!({"error":"app handle unavailable"}).to_string()))?;
    let unavailable = || ("503 Service Unavailable", json!({"error":"app state unavailable"}).to_string());
    let store = app.try_state::<Arc<SurrealTrial>>().ok_or_else(unavailable)?;
    let paths = app.try_state::<AppPaths>().ok_or_else(unavailable)?;
    Ok((app, Arc::clone(&store), paths.inner().clone()))
}

fn bridge_json<T: serde::Serialize>(value: &T) -> (&'static str, String) {
    match serde_json::to_string(value) {
        Ok(body) => ("200 OK", body),
        Err(error) => ("500 Internal Server Error", json!({"error": format!("serialize: {error}")}).to_string()),
    }
}

/// Same producer as the `jobs_track_runtime_get` command.
fn bridge_jobs_tracks() -> (&'static str, String) {
    let (app, store, paths) = match bridge_store() {
        Ok(target) => target,
        Err(response) => return response,
    };
    let (providers, direct_video) = app.try_state::<DesktopQueue>().map_or((false, false), |queue| {
        (queue.workers.providers_enabled(), queue.workers.direct_video_enabled())
    });
    match store.desktop_jobs_track_runtime(&paths, providers, direct_video) {
        Ok(snapshot) => bridge_json(&snapshot),
        Err(error) => ("503 Service Unavailable", json!({"error": error}).to_string()),
    }
}

/// Same producer as the `youtube_subscriptions_activity` command.
fn bridge_subscriptions_activity() -> (&'static str, String) {
    let (_, store, _) = match bridge_store() {
        Ok(target) => target,
        Err(response) => return response,
    };
    match store.desktop_youtube_subscriptions_activity() {
        Ok(rows) => bridge_json(&rows),
        Err(error) => ("500 Internal Server Error", json!({"error": error}).to_string()),
    }
}

fn bridge_headless() -> bool {
    desktop::agent_bridge_state().lock().unwrap_or_else(std::sync::PoisonError::into_inner).agent_headless
}

/// The SQLite `agent_control::handle` decision: isolated headless sessions always act; a visible
/// session acts unless `VOXVULGI_AGENT_LIVE_ACTIONS` explicitly disables live actions.
fn live_actions_enabled(headless: bool, live_actions_env_enabled: bool) -> bool {
    headless || live_actions_env_enabled
}

fn bridge_command_mutates(command: &str) -> bool {
    BRIDGE_QUEUE_WRITES.contains(&command) || BRIDGE_EXPORTS.contains(&command) || manual::mutates(command)
        || super::sourcebook_commands::mutates(command)
}

/// Reads always pass; queue writes and exports get the SQLite refusal when live actions are off.
fn command_mutation_gate(command: &str, actions_enabled: bool) -> Result<(), (&'static str, String)> {
    if bridge_command_mutates(command) && !actions_enabled {
        return Err(("403 Forbidden",
            json!({"error":"live actions explicitly disabled; inspection remains available"}).to_string()));
    }
    Ok(())
}

/// WP-0282 port of the SQLite `agent_handle_subscription_status`: same headless gate, limits,
/// statuses and receipt, on the store function behind `youtube_subscriptions_set_manual_status`,
/// attributed to the assistant.
fn bridge_subscription_status(body: &str) -> (&'static str, String) {
    if !bridge_headless() {
        return ("403 Forbidden", r#"{"error":"subscription status changes require --agent-headless"}"#.to_string());
    }
    if body.len() > 16 * 1024 {
        return ("413 Payload Too Large", r#"{"error":"request exceeds 16 KiB"}"#.to_string());
    }
    let parsed = match serde_json::from_str::<Value>(body) {
        Ok(value) if value.is_object() => value,
        _ => return ("400 Bad Request", r#"{"error":"invalid json"}"#.to_string()),
    };
    fn text<'a>(value: &'a Value, field: &str) -> &'a str {
        value.get(field).and_then(Value::as_str).map(str::trim).unwrap_or_default()
    }
    let (id, status) = (text(&parsed, "id"), text(&parsed, "status"));
    if id.is_empty() || status.is_empty() {
        return ("400 Bad Request", r#"{"error":"id and status are required"}"#.to_string());
    }
    let (_, store, paths) = match bridge_store() {
        Ok(target) => target,
        Err(response) => return response,
    };
    let actor = subscriptions::YOUTUBE_SUBSCRIPTION_STATUS_ACTOR_ASSISTANT;
    match store.desktop_set_youtube_subscription_status(&paths, id, status, actor) {
        Ok(receipt) => {
            desktop::append_diagnostics_trace_row_best_effort(
                &paths,
                "subscription_manual_status_changed",
                json!({
                    "actor": actor,
                    "subscription_id": receipt.subscription.id,
                    "source_status": receipt.subscription.source_status,
                    "canceled_refresh_jobs": receipt.canceled_refresh_jobs,
                }),
                "info",
            );
            bridge_json(&receipt)
        }
        Err(error) => ("400 Bad Request", json!({"error": error}).to_string()),
    }
}

/// The SQLite `agent_headless_isolated_app_paths` gate. This build runs on the canonical
/// profile path, so the configured root also matches when both resolve to the same folder.
fn localization_proof_paths() -> Result<AppPaths, (&'static str, String)> {
    let paths = desktop::agent_headless_app_paths()?;
    let variable = desktop::AGENT_HEADLESS_BASE_DIR_ENV;
    let configured = std::env::var_os(variable).ok_or_else(|| ("409 Conflict", json!({
        "error": format!("{variable} is required for installed-app localization proof; refusing the operator profile")
    }).to_string()))?;
    let configured = std::path::PathBuf::from(configured);
    let same_root = AppPaths::normalize_base_dir(&configured) == AppPaths::normalize_base_dir(&paths.base_dir)
        || std::fs::canonicalize(&configured).ok()
            .zip(std::fs::canonicalize(&paths.base_dir).ok())
            .is_some_and(|(configured, active)| configured == active);
    if !configured.is_absolute() || !same_root {
        return Err(("409 Conflict", json!({
            "error": format!("{variable} does not match the active isolated app-data root")
        }).to_string()));
    }
    Ok(paths)
}

/// Port of the SQLite `agent_handle_localization_offline_proof_status`, on the same status record.
fn bridge_localization_proof_status() -> (&'static str, String) {
    if let Err(response) = localization_proof_paths() {
        return response;
    }
    let status = desktop::agent_localization_offline_proof_status()
        .lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    match serde_json::to_string(&status) {
        Ok(body) => ("200 OK", body),
        Err(error) => ("500 Internal Server Error", json!({"error": error.to_string()}).to_string()),
    }
}

/// Port of the SQLite `agent_handle_localization_offline_proof_start`: same gate, request,
/// receipts and status record. The proof's jobs run on this desktop's queue workers, so it also
/// needs them running and able to claim work.
fn bridge_localization_proof_start(body: &str) -> (&'static str, String) {
    let paths = match localization_proof_paths() {
        Ok(paths) => paths,
        Err(response) => return response,
    };
    let request = match serde_json::from_str::<OfflineLocalizationProofRequest>(body) {
        Ok(request) => request,
        Err(error) => return ("400 Bad Request",
            json!({"error": format!("invalid proof request: {error}")}).to_string()),
    };
    let media_path = match std::fs::canonicalize(request.media_path.trim()) {
        Ok(path) if path.is_file() => path,
        Ok(path) => return ("400 Bad Request",
            json!({"error": format!("media_path is not a local file: {}", path.display())}).to_string()),
        Err(error) => return ("400 Bad Request",
            json!({"error": format!("media_path cannot be opened: {error}")}).to_string()),
    };
    let (app, store, _) = match bridge_store() {
        Ok(target) => target,
        Err(response) => return response,
    };
    if app.try_state::<DesktopQueue>().is_none() {
        return ("409 Conflict", json!({
            "error": "The offline localization proof runs on the desktop job queue; this session was started without queue workers"
        }).to_string());
    }
    match store.desktop_offline_localization_proof_hold() {
        Ok(None) => {}
        Ok(Some(reason)) => return ("409 Conflict", json!({"error": reason}).to_string()),
        Err(error) => return ("503 Service Unavailable", json!({"error": error}).to_string()),
    }

    let run_id = format!("{}-{}", std::process::id(), desktop::now_epoch_ms_i64());
    {
        let mut status = desktop::agent_localization_offline_proof_status()
            .lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if status.state == "running" {
            return ("409 Conflict", json!({
                "error": "an installed-app localization proof is already running",
                "run_id": status.run_id,
            }).to_string());
        }
        *status = desktop::AgentLocalizationOfflineProofStatus {
            state: "running".to_string(),
            run_id: Some(run_id.clone()),
            started_at_ms: Some(desktop::now_epoch_ms_i64()),
            finished_at_ms: None,
            media_path: Some(media_path.to_string_lossy().to_string()),
            error: None,
            summary: None,
        };
    }

    let mut owned_request = request;
    owned_request.media_path = media_path.to_string_lossy().to_string();
    let worker_run_id = run_id.clone();
    let spawned = std::thread::Builder::new()
        .name("voxvulgi-agent-localization-offline-proof".to_string())
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let wake = || {
                    if let Some(queue) = app.try_state::<DesktopQueue>() {
                        queue.workers.wake();
                    }
                };
                store.desktop_run_offline_localization_proof(&paths, owned_request, None, &wake)
            }));
            let mut status = desktop::agent_localization_offline_proof_status()
                .lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            status.finished_at_ms = Some(desktop::now_epoch_ms_i64());
            match result {
                Ok(Ok(summary)) => {
                    status.state = "succeeded".to_string();
                    status.summary = Some(summary);
                    status.error = None;
                }
                Ok(Err(error)) => {
                    status.state = "failed".to_string();
                    status.error = Some(error.to_string());
                }
                Err(_) => {
                    status.state = "failed".to_string();
                    status.error = Some("localization proof worker panicked".to_string());
                }
            }
        });
    match spawned {
        Ok(_) => ("202 Accepted", json!({
            "state": "running",
            "run_id": run_id,
            "status_path": "/agent/localization_offline_proof",
        }).to_string()),
        Err(error) => {
            let mut status = desktop::agent_localization_offline_proof_status()
                .lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if status.run_id.as_deref() == Some(worker_run_id.as_str()) {
                status.state = "failed".to_string();
                status.finished_at_ms = Some(desktop::now_epoch_ms_i64());
                status.error = Some(format!("proof worker failed to start: {error}"));
            }
            ("500 Internal Server Error", json!({"error": error.to_string(), "run_id": run_id}).to_string())
        }
    }
}

/// WP-0366: verifies against `agent_seats::SEATS`, copied under its read guard, which is dropped
/// before verification and dispatch; an empty registry unless the seat list was read and valid.
fn bridge_command(body: &str) -> (&'static str, String) {
    let (seats, limiter) = super::agent_seats::bridge_view();
    bridge_command_with(body, &seats, &limiter)
}

/// The bridge's answer to `sourcebook.status`: the app version for every caller and, for a seat,
/// its name and calls left counted at admission; every other answer passes through unchanged.
fn fill_status(answer: (&'static str, String), admitted: Option<&guard::Admitted>) -> (&'static str, String) {
    let Ok(mut body) = serde_json::from_str::<Value>(&answer.1) else { return answer };
    if answer.0 != "200 OK" || !body["result"].is_object() {
        return answer;
    }
    body["result"]["app_version"] = json!(env!("CARGO_PKG_VERSION"));
    if let Some(admitted) = admitted {
        body["result"]["seat"] = json!(admitted.seat);
        body["result"]["calls_left"] = json!({"this_second": admitted.this_second, "this_minute": admitted.this_minute});
    }
    (answer.0, body.to_string())
}

/// WP-0358: the full token (constant time; `actor_id` self-declared, unverified) or a seat key
/// (the actor is the seat name, verified; `SEAT_ALLOWED_COMMANDS`); both present is 400.
fn bridge_command_with(body: &str, seats: &guard::SeatRegistry, limiter: &guard::SeatLimiter) -> (&'static str, String) {
    let mut request = serde_json::from_str::<Value>(body).unwrap_or(Value::Null);
    let mut admitted = None;
    let actor_verified = match guard::command_credentials(
        &mut request, desktop::AGENT_UI_ACTION_TOKEN.get().map(String::as_str), seats, limiter,
        guard::SEAT_ALLOWED_COMMANDS, &mut admitted,
    ) {
        Ok(actor_verified) => actor_verified,
        Err(refusal) => return guard::refuse(refusal, "POST", "/agent/command"),
    };
    let request = request;
    let operation = request["operation_id"].as_str().unwrap_or_default();
    if uuid::Uuid::parse_str(operation).is_err()
        || request["actor_id"].as_str().is_none_or(|actor| actor.is_empty() || actor.len() > 80)
    {
        return ("400 Bad Request", json!({"error":"Provide an actor ID and unique operation UUID"}).to_string());
    }
    let actions_enabled = live_actions_enabled(bridge_headless(), desktop::agent_live_actions_enabled());
    if let Err(refusal) = command_mutation_gate(request["command"].as_str().unwrap_or_default(), actions_enabled) {
        return refusal;
    }
    if manual::serves(request["command"].as_str().unwrap_or_default()) {
        return manual::handle(&request, actor_verified);
    }
    if request["command"] == "sourcebook.status" {
        return fill_status(super::sourcebook_commands::bridge_dispatch(&request, actor_verified), admitted.as_ref());
    }
    if super::sourcebook_commands::serves(request["command"].as_str().unwrap_or_default()) {
        return super::sourcebook_commands::bridge_dispatch(&request, actor_verified);
    }
    let result = (|| -> Result<Value, String> {
        let app = desktop::AGENT_APP_HANDLE.get().ok_or("VoxVulgi is still starting")?;
        let store = app.try_state::<Arc<SurrealTrial>>().ok_or("VoxVulgi is still starting")?;
        let paths = app.try_state::<AppPaths>().ok_or("VoxVulgi is still starting")?;
        let input = &request["input"];
        let output = match request["command"].as_str() {
            Some("jobs_list") => serde_json::to_value(store.desktop_list_jobs(
                input["limit"].as_u64().unwrap_or(50).min(500) as usize,
                input["offset"].as_u64().unwrap_or(0).min(1_000_000) as usize,
            )?),
            Some("jobs_list_live") => serde_json::to_value(store.desktop_list_jobs_live(2_000, 2_000, 1_000)?),
            Some("jobs_detail") => serde_json::to_value(store.desktop_job_detail(
                input["job_id"].as_str().ok_or("Provide an exact job ID")?,
            )?),
            Some("jobs_overview") => serde_json::to_value(store.desktop_jobs_overview(
                input["view"].as_str(), input["track"].as_str(),
            )?),
            Some("jobs_groups_page") => serde_json::to_value(store.desktop_jobs_groups_page(
                input["query"].as_str().unwrap_or(""),
                input["limit"].as_u64().unwrap_or(50).min(500) as usize,
                input["offset"].as_u64().unwrap_or(0).min(1_000_000) as usize,
                input["track"].as_str(), input["subscription_id"].as_str(), input["status"].as_str(),
                input["extra_filter"].as_str(),
            )?),
            Some("jobs_legacy_queue_classification") => {
                static CLASSIFICATION: std::sync::Mutex<()> = std::sync::Mutex::new(());
                let _read = CLASSIFICATION.try_lock().map_err(|_| "A copied queue classification is already running")?;
                serde_json::to_value(store.desktop_classify_legacy_queue(&paths)?)
            }
            // Read-only: counts what a root rebind from `from_root` would touch. It writes no
            // receipt, no backup and no alias; prepare, apply and rollback stay window commands.
            Some("root_rebind_dry_run") => serde_json::to_value(store.desktop_root_rebind_dry_run(
                &paths, input["from_root"].as_str().map(str::trim).filter(|root| !root.is_empty())
                    .ok_or("Provide the exact current root folder as from_root")?,
            ).map_err(|error| error.to_string())?),
            Some("jobs_queue_control_get") => serde_json::to_value(
                if app.try_state::<DesktopQueue>().is_some() { store.desktop_queue_control()? }
                else { jobs::JobQueueControlState { paused: true } }
            ),
            Some("item_outputs") => {
                let id = input["item_id"].as_str().ok_or("Provide an exact library item ID")?;
                let output = super::copied_localization_outputs(&store, &paths, &[id.to_owned()])?
                    .pop().ok_or("Missing Localization Studio output status")?;
                serde_json::to_value(output)
            }
            Some("item_artifacts_list_v1") => {
                let id = input["item_id"].as_str().ok_or("Provide an exact library item ID")?;
                serde_json::to_value(super::copied_dub_artifacts(&store, &paths, id)?)
            }
            Some("item_qc_report_v1_load") => {
                let id = input["item_id"].as_str().ok_or("Provide an exact library item ID")?;
                let track = input["track_id"].as_str().ok_or("Provide an exact subtitle track ID")?;
                serde_json::to_value(super::copied_qc_report(
                    &store, &paths, id, track, input["variant_label"].as_str(),
                )?)
            }
            Some("library_list") => serde_json::to_value(store.desktop_list_library_items(
                input["limit"].as_u64().unwrap_or(50).min(500) as usize,
                input["offset"].as_u64().unwrap_or(0).min(1_000_000) as usize,
                input["file_status"].as_str(),
            )?),
            Some("library_get_many") => {
                let ids: Vec<String> = serde_json::from_value(input["item_ids"].clone())
                    .map_err(|_| "Provide exact library item IDs")?;
                serde_json::to_value(store.desktop_get_library_items(&library_ids(ids))?)
            }
            Some("library_query") => {
                let options = library::LibraryQueryOptions {
                    file_status: input["file_status"].as_str().map(str::to_owned),
                    query: input["query"].as_str().map(str::to_owned),
                    media_type: input["media_type"].as_str().map(str::to_owned),
                    source: input["source"].as_str().map(str::to_owned),
                    single_video_only: input["single_video_only"].as_bool().unwrap_or(false),
                    loose_videos_only: input["loose_videos_only"].as_bool().unwrap_or(false),
                    sort_by: input["sort_by"].as_str().map(str::to_owned),
                    direction: input["direction"].as_str().map(str::to_owned),
                    favorite_item_ids: input["favorite_item_ids"].as_array().map(|ids| {
                        ids.iter().filter_map(|id| id.as_str().map(str::to_owned)).collect()
                    }),
                    source_subscription_id: input["source_subscription_id"].as_str().map(str::to_owned),
                    ..Default::default()
                };
                serde_json::to_value(store.desktop_query_library_items_with_paths(
                    input["limit"].as_u64().unwrap_or(50).min(500) as usize,
                    input["offset"].as_u64().unwrap_or(0).min(1_000_000) as usize,
                    &options, Some(&paths),
                )?)
            }
            Some("library_collection_snapshot") => {
                let options = serde_json::from_value(input["options"].clone())
                    .map_err(|_| "Provide valid library query options")?;
                serde_json::to_value(store.desktop_library_collection_snapshot_with_paths(
                    &options, input["include_grouping"].as_bool().unwrap_or(false), Some(&paths),
                )?)
            }
            Some("library_query_rows") => serde_json::to_value(store.desktop_library_query_rows(
                &bridge_strings(input, "item_ids")?, input["search_query"].as_str(),
            )?),
            Some("library_download_preflight") => serde_json::to_value(store.desktop_download_preflight(
                &paths, &bridge_strings(input, "urls")?,
            )?),
            Some("localization_workspace_query") => serde_json::to_value(store.desktop_localization_workspace(
                input["offset"].as_u64().unwrap_or(0).min(1_000_000) as usize,
                input["limit"].as_u64().unwrap_or(50).min(500) as usize,
            )?),
            Some("subscription_videos_page") => serde_json::to_value(store.desktop_playlist_exclusion_page(
                input["service"].as_str().ok_or("Provide youtube, instagram or tiktok")?,
                input["subscription_id"].as_str().ok_or("Provide exact subscription ID")?,
                input["query"].as_str().unwrap_or_default(), input["excluded"] == true,
                u32::try_from(input["offset"].as_u64().unwrap_or(0)).unwrap_or(u32::MAX),
                u32::try_from(input["limit"].as_u64().unwrap_or(100)).unwrap_or(500),
            )?),
            Some("voice_templates_list") => serde_json::to_value(store.desktop_voice_templates_list(&paths)?),
            Some("voice_templates_get") => serde_json::to_value(store.desktop_voice_templates_get(
                &paths, input["template_id"].as_str().ok_or("Provide an exact voice template ID")?,
            )?),
            Some("voice_cast_packs_list") => serde_json::to_value(store.desktop_voice_cast_packs_list()?),
            Some("youtube_subscriptions_list") => serde_json::to_value(store.desktop_youtube_subscriptions(&paths)?),
            Some("youtube_subscription_overview") => serde_json::to_value(
                store.desktop_youtube_subscription_overview(input["include_library"].as_bool().unwrap_or(false))?
            ),
            Some("youtube_subscriptions_find_known_source") => serde_json::to_value(store.desktop_find_known_youtube_subscription(
                &paths, input["source_url"].as_str().ok_or("Provide a subscription URL")?,
            )?),
            Some("youtube_subscriptions_preview_output_dir") => serde_json::to_value(
                store.desktop_preview_youtube_subscription_output(&paths, serde_json::from_value(input["request"].clone())
                    .map_err(|_| "Provide a valid YouTube subscription output request")?)?,
            ),
            Some("youtube_subscriptions_archive_stats") => serde_json::to_value(store.desktop_youtube_archive_stats()?),
            Some("youtube_subscription_groups_list") => serde_json::to_value(store.desktop_youtube_subscription_groups()?),
            Some("instagram_subscriptions_list") => serde_json::to_value(store.desktop_instagram_subscriptions(&paths)?),
            Some("tiktok_subscriptions_list") => serde_json::to_value(store.desktop_tiktok_subscriptions()?),
            Some("image_subscriptions_list") => serde_json::to_value(store.desktop_image_subscriptions()?),
            Some("subtitles_export_doc_srt" | "subtitles_export_doc_vtt") => {
                use voxvulgi_engine::surreal_desktop_export::{export_subtitle_document, SubtitleExportFormat};
                let document = serde_json::from_value(input["doc"].clone())
                    .map_err(|_| "Provide a valid subtitle document")?;
                let out_path = input["out_path"].as_str().ok_or("Provide an isolated export path")?;
                let format = if request["command"] == "subtitles_export_doc_srt" {
                    SubtitleExportFormat::Srt
                } else {
                    SubtitleExportFormat::Vtt
                };
                export_subtitle_document(&paths, &document, out_path, format)?;
                serde_json::to_value(())
            }
            Some("item_export_source_media" | "item_export_mux_preview_mp4") => {
                let item_id = input["item_id"].as_str().ok_or("Provide an exact item ID")?;
                let out_path = input["out_path"].as_str().ok_or("Provide an isolated export path")?;
                let file_bytes = if request["command"] == "item_export_source_media" {
                    store.desktop_export_source_mkv(&paths, item_id.trim(), out_path)?
                } else {
                    store.desktop_export_preview_mkv(&paths, item_id.trim(), out_path)?
                };
                serde_json::to_value(desktop::ExportedFile { out_path: out_path.trim().to_owned(), file_bytes })
            }
            Some(command) if BRIDGE_QUEUE_WRITES.contains(&command) => {
                let queue = app.try_state::<DesktopQueue>().ok_or("Queue workers are disabled in safe mode")?;
                return bridge_queue_command(&store, &paths, &queue, command, input);
            }
            _ => return Err("Unsupported command; GET /agent/capabilities lists the served commands".into()),
        };
        output.map_err(|error| error.to_string())
    })();
    match result {
        Ok(result) => ("200 OK", json!({"status":"completed","operation_id":operation,"result":result}).to_string()),
        Err(error) => ("422 Unprocessable Entity", json!({"status":"failed","error":error}).to_string()),
    }
}

/// The job's current attempt in a job detail projection. A retried download keeps its ID, so the
/// detail lists the earlier attempts under the same ID; the current one is flagged, and the
/// highest attempt number decides when no flag is set.
pub(super) fn current_attempt_job(detail: &Value, id: &str) -> Option<Value> {
    detail["attempts"].as_array().into_iter().flatten()
        .filter(|attempt| attempt["job"]["id"] == id)
        .max_by_key(|attempt| (attempt["is_current_attempt"] == true, attempt["job"]["attempt_no"].as_u64().unwrap_or(0)))
        .map(|attempt| attempt["job"].clone())
}

fn bridge_strings(input: &Value, field: &str) -> Result<Vec<String>, String> {
    serde_json::from_value(input[field].clone()).map_err(|_| format!("Provide a list for {field}"))
}

fn bridge_queue_command(
    store: &SurrealTrial, paths: &AppPaths, queue: &DesktopQueue, command: &str, input: &Value,
) -> Result<Value, String> {
    let result = match command {
        "jobs_queue_control_set" => serde_json::to_value(store.desktop_set_queue_paused(
            input["paused"].as_bool().ok_or("Provide queue pause state")?,
        )?),
        // The installed desktop gives agent-queued downloads the same SQLite-shaped parameters
        // (default preset, video library root) as an Archiver request without saved options.
        "jobs_enqueue_download_batch" if queue.workers.saves_destinations() => serde_json::to_value(
            queue.workers.enqueue_installed_video_batch(
                paths, bridge_strings(input, "urls")?,
                super::installed_download_request(None, None, None, None),
            )?,
        ),
        "jobs_enqueue_download_batch" => serde_json::to_value(
            queue.workers.enqueue_desktop_video_batch(bridge_strings(input, "urls")?)?,
        ),
        "jobs_enqueue_import_local" => serde_json::to_value(store.desktop_import_local_file(
            paths, input["path"].as_str().ok_or("Provide a copied media file path")?,
            input["add_to_localization_workspace"].as_bool().unwrap_or(false),
            input["apply_batch_on_import"].as_bool().unwrap_or(true),
        )?),
        "jobs_enqueue_asr_local" => serde_json::to_value(store.desktop_enqueue_asr(
            paths, input["item_id"].as_str().ok_or("Provide an exact item ID")?.to_owned(),
            input["lang"].as_str().map(str::to_owned),
        )?),
        "jobs_enqueue_translate_local" => serde_json::to_value(store.desktop_enqueue_translation(
            paths, input["item_id"].as_str().ok_or("Provide an exact item ID")?.to_owned(),
            input["source_track_id"].as_str().ok_or("Provide an exact source subtitle ID")?.to_owned(),
        )?),
        "jobs_enqueue_diarize_local_v1" => serde_json::to_value(store.desktop_enqueue_diarization(
            paths, input["item_id"].as_str().ok_or("Provide an exact item ID")?.to_owned(),
            input["source_track_id"].as_str().ok_or("Provide an exact source subtitle ID")?.to_owned(),
            input["backend"].as_str().map(str::to_owned),
            serde_json::from_value(input["speaker_count"].clone())
                .map_err(|_| "Provide a valid speaker count")?,
        )?),
        "jobs_enqueue_localization_run_v1" => serde_json::to_value(store.desktop_start_localization_run(
            paths, serde_json::from_value(input["request"].clone()).map_err(|_| "Provide a valid Localization request")?,
        )?),
        "jobs_enqueue_dub_voice_preserving_v1" => serde_json::to_value(store.desktop_enqueue_dub_standalone(
            paths, input["item_id"].as_str().ok_or("Provide an exact item ID")?.to_owned(),
            input["source_track_id"].as_str().ok_or("Provide an exact source subtitle ID")?.to_owned(),
        )?),
        "jobs_enqueue_mix_dub_preview_v1" => serde_json::to_value(store.desktop_enqueue_mix_standalone(
            paths, input["item_id"].as_str().ok_or("Provide an exact item ID")?.to_owned(),
            serde_json::from_value(input.clone()).map_err(|_| "Provide valid audio mix options")?,
        )?),
        "jobs_enqueue_mux_dub_preview_v1" => serde_json::to_value(store.desktop_enqueue_mux_standalone(
            paths, input["item_id"].as_str().ok_or("Provide an exact item ID")?.to_owned(),
            serde_json::from_value(input.clone()).map_err(|_| "Provide valid preview options")?,
        )?),
        "speakers_upsert" => serde_json::to_value(store.desktop_localization_speaker_upsert(
            input["item_id"].as_str().ok_or("Provide an exact item ID")?,
            input["speaker_key"].as_str().ok_or("Provide an exact speaker key")?,
            serde_json::from_value(input.clone()).map_err(|_| "Provide valid speaker settings")?,
        )?),
        "jobs_enqueue_separate_audio_spleeter" | "jobs_enqueue_separate_audio_demucs_v1" => serde_json::to_value(
            store.desktop_enqueue_separation_standalone(paths,
                input["item_id"].as_str().ok_or("Provide an exact item ID")?.to_owned(),
                if command == "jobs_enqueue_separate_audio_spleeter" { "spleeter" } else { "demucs" },
            )?,
        ),
        "jobs_enqueue_instagram_batch" | "jobs_enqueue_tiktok_batch" => {
            let service = if command == "jobs_enqueue_instagram_batch" { "instagram" } else { "tiktok" };
            let auth = provider_uses_saved_session(store, paths, service)?;
            serde_json::to_value(queue.workers.enqueue_desktop_provider_batch(service, bridge_strings(input, "urls")?, auth)?)
        }
        "jobs_enqueue_image_batch" => {
            let receipt = queue.workers.enqueue_images(bridge_strings(input, "urls")?)?;
            serde_json::to_value(queue.workers.desktop_job(receipt["id"].as_str().ok_or("Missing image job ID")?)?)
        }
        // The installed profile also checks subscriptions with a saved destination; a copy refuses them.
        "image_subscriptions_queue_one" => serde_json::to_value(queue.workers.enqueue_installed_image_subscription(
            store, input["id"].as_str().ok_or("Provide exact subscription ID")?,
        )?),
        "image_subscriptions_queue_due" => serde_json::to_value(queue.workers.enqueue_due_installed_image_subscriptions(store)?),
        "image_subscriptions_upsert" => {
            let request = serde_json::from_value(input["subscription"].clone())
                .map_err(|_| "Provide valid image subscription settings")?;
            serde_json::to_value(store.desktop_upsert_image_subscription(request)?)
        }
        "image_subscriptions_archive" => serde_json::to_value(
            store.desktop_archive_image_subscription(input["id"].as_str().ok_or("Provide exact subscription ID")?)?,
        ),
        "instagram_subscriptions_delete" => serde_json::to_value(
            store.desktop_archive_instagram_subscription(input["id"].as_str().ok_or("Provide exact subscription ID")?)?,
        ),
        "tiktok_subscriptions_delete" => serde_json::to_value(
            store.desktop_archive_tiktok_subscription(input["id"].as_str().ok_or("Provide exact subscription ID")?)?,
        ),
        // The same store decision as the window's Retry button (`jobs_retry` Tauri command): an
        // eligible terminal download reopens the same job at its next attempt; a queued or
        // running job returns its current row. The receipt reads the canonical job back.
        "jobs_retry" => {
            let id = input["job_id"].as_str().map(str::trim).filter(|id| !id.is_empty())
                .ok_or("Provide an exact job ID")?;
            let before = serde_json::to_value(store.desktop_job_detail(id)?).map_err(|error| error.to_string())?;
            let before = current_attempt_job(&before, id).ok_or_else(|| format!("job not found: {id}"))?;
            let row = serde_json::to_value(store.desktop_retry_job(paths, id)?).map_err(|error| error.to_string())?;
            Ok(json!({
                "job_id": id, "status_before": before["status"], "attempt_before": before["attempt_no"],
                "retried_job_id": row["id"], "status": row["status"], "attempt_no": row["attempt_no"],
                "reopened": row["id"] == id,
            }))
        }
        // The same store decision as the window's Cancel button (`jobs_cancel` Tauri command):
        // a queued or running job becomes canceled, its worker stops its child processes, and
        // records and media stay. The receipt reads the canonical job back.
        "jobs_cancel" => {
            let id = input["job_id"].as_str().map(str::trim).filter(|id| !id.is_empty())
                .ok_or("Provide an exact job ID")?;
            let status = |store: &SurrealTrial| -> Result<Value, String> {
                let detail = serde_json::to_value(store.desktop_job_detail(id)?).map_err(|error| error.to_string())?;
                current_attempt_job(&detail, id).map(|job| job["status"].clone())
                    .ok_or_else(|| format!("job not found: {id}"))
            };
            let before = status(store)?;
            store.desktop_cancel_job(paths, id)?;
            let after = status(store)?;
            serde_json::to_value(json!({
                "job_id": id, "status_before": before, "status": after,
                "canceled": matches!(before.as_str(), Some("queued" | "running")) && after == "canceled",
            }))
        }
        "jobs_start_selected_downloads" => serde_json::to_value(store.desktop_start_selected_downloads(
            paths, &bridge_strings(input, "job_ids")?, input["mode"].as_str().ok_or("Provide selection mode")?,
        )?),
        "youtube_subscriptions_queue_one" | "instagram_subscriptions_queue_one" | "tiktok_subscriptions_queue_one" => {
            let service = command.split('_').next().ok_or("Missing subscription service")?;
            serde_json::to_value(queue_provider_subscription(
                store, paths, service, input["id"].as_str().ok_or("Provide exact subscription ID")?,
            )?)
        }
        // Removing videos from downloads and undoing it, on every lane with subscriptions.
        "subscription_videos_exclude" => serde_json::to_value(store.desktop_playlist_exclude_selected(
            input["service"].as_str().ok_or("Provide youtube, instagram or tiktok")?,
            input["subscription_id"].as_str().ok_or("Provide exact subscription ID")?,
            &bridge_strings(input, "media_ids")?,
        )?),
        "subscription_videos_restore" => serde_json::to_value(store.desktop_playlist_restore_selected_in(
            paths, input["service"].as_str().ok_or("Provide youtube, instagram or tiktok")?,
            input["subscription_id"].as_str().ok_or("Provide exact subscription ID")?,
            serde_json::from_value(input["selections"].clone())
                .map_err(|_| "Provide the selections as media_id and event_id")?,
        )?),
        "downloads_allow_again" => serde_json::to_value(json!({
            "lifted": store.desktop_allow_downloads_again(paths, input["url"].as_str().ok_or("Provide the exact address")?)?,
        })),
        // The same action as Stop / Resume in the window; the receipt says how many queued jobs
        // wait or continue.
        "youtube_subscriptions_stop" | "youtube_subscriptions_resume" | "instagram_subscriptions_stop"
        | "instagram_subscriptions_resume" | "tiktok_subscriptions_stop" | "tiktok_subscriptions_resume"
        | "image_subscriptions_stop" | "image_subscriptions_resume" => {
            let provider = command.split('_').next().ok_or("Missing subscription service")?;
            serde_json::to_value(store.desktop_set_subscription_stopped(
                provider, input["id"].as_str().ok_or("Provide exact subscription ID")?,
                command.ends_with("_stop"), "assistant",
            )?)
        }
        "youtube_subscriptions_subscribe" | "youtube_subscriptions_upsert" => {
            let subscribe = command.ends_with("_subscribe");
            let receipt = store.desktop_save_youtube_subscription(paths, bridge_subscription(input)?, subscribe)?;
            if subscribe { serde_json::to_value(receipt) } else { serde_json::to_value(receipt.subscription) }
        }
        "instagram_subscriptions_subscribe" | "instagram_subscriptions_upsert" => serde_json::to_value(
            store.desktop_save_instagram_subscription(paths, bridge_subscription(input)?, command.ends_with("_subscribe"))?,
        ),
        "tiktok_subscriptions_subscribe" | "tiktok_subscriptions_upsert" => serde_json::to_value(
            store.desktop_save_tiktok_subscription(bridge_subscription(input)?, command.ends_with("_subscribe"))?,
        ),
        "youtube_subscription_groups_upsert" => serde_json::to_value(store.desktop_save_youtube_group(
            serde_json::from_value(input["group"].clone()).map_err(|_| "Provide a valid subscription group")?,
        )?),
        "youtube_subscription_groups_set_for_subscription" => serde_json::to_value(
            store.desktop_set_youtube_groups_for_subscription(
                paths, input["subscription_id"].as_str().ok_or("Provide exact subscription ID")?,
                bridge_strings(input, "group_ids")?,
            )?,
        ),
        "youtube_subscriptions_queue_all_active" | "youtube_subscriptions_queue_group"
        | "instagram_subscriptions_queue_all_active" | "tiktok_subscriptions_queue_all_active" => {
            let service = command.split('_').next().ok_or("Missing subscription service")?;
            let group = if command.ends_with("_queue_group") {
                Some(input["group_id"].as_str().ok_or("Provide exact subscription group ID")?)
            } else { None };
            let jobs = queue_provider_subscriptions(store, paths, service, false, group)?;
            if command == "youtube_subscriptions_queue_all_active" { serde_json::to_value(()) }
            else { serde_json::to_value(jobs) }
        }
        _ => return Err("Unsupported queue command; GET /agent/capabilities lists the served commands".into()),
    };
    queue.workers.wake();
    result.map_err(|error| error.to_string())
}

fn bridge_subscription<T: serde::de::DeserializeOwned>(input: &Value) -> Result<T, String> {
    let subscription = &input["subscription"];
    if !subscription["auth_session_input"].is_null() || subscription["clear_auth_session"] == true {
        return Err("A subscription cannot have its own sign-in. Sign in from Options instead.".into());
    }
    serde_json::from_value(subscription.clone()).map_err(|_| "Provide valid subscription settings".into())
}

#[cfg(test)]
mod surreal_desktop_bridge_tests {
    use super::*;

    const OPERATION: &str = "6f1c1d0e-5a57-4d0b-9a61-0d3d4c1b2a90";

    fn bridge_token() -> &'static str {
        let _ = desktop::AGENT_UI_ACTION_TOKEN.set("surreal-bridge-test-token".into());
        desktop::AGENT_UI_ACTION_TOKEN.get().expect("bridge token")
    }

    #[test]
    fn route_table_matches_method_and_path_exactly() {
        for (method, path, route) in [
            ("GET", "/agent/health", BridgeRoute::Health),
            ("GET", "/agent/state", BridgeRoute::State),
            ("GET", "/agent/capabilities", BridgeRoute::Capabilities),
            ("GET", "/agent/manual", BridgeRoute::Manual),
            ("GET", "/agent/jobs_tracks", BridgeRoute::JobsTracks),
            ("GET", "/agent/subscriptions_activity", BridgeRoute::SubscriptionsActivity),
            ("GET", "/agent/provider_verify", BridgeRoute::ProviderVerifyStatus),
            ("POST", "/agent/provider_verify", BridgeRoute::ProviderVerifyStart),
            ("POST", "/agent/navigate", BridgeRoute::Navigate),
            ("POST", "/agent/snapshot", BridgeRoute::Snapshot),
            ("POST", "/agent/dump", BridgeRoute::Dump),
            ("POST", "/agent/ui_audit", BridgeRoute::UiAudit),
            ("POST", "/agent/ui_action", BridgeRoute::UiAction),
            ("POST", "/agent/command", BridgeRoute::Command),
            ("POST", "/agent/subscription_status", BridgeRoute::SubscriptionStatus),
            ("POST", "/agent/freeze_event", BridgeRoute::FreezeEvent),
            ("POST", "/agent/freeze_dump", BridgeRoute::FreezeDump),
            ("GET", "/agent/localization_offline_proof", BridgeRoute::LocalizationProofStatus),
            ("POST", "/agent/localization_offline_proof", BridgeRoute::LocalizationProofStart),
        ] {
            assert_eq!(resolve_route(method, path), Some(route), "{method} {path}");
        }
        assert_eq!(BRIDGE_ENDPOINTS.len(), 19, "a served route is missing from the expectations above");
        for (index, endpoint) in BRIDGE_ENDPOINTS.iter().enumerate() {
            assert!(
                BRIDGE_ENDPOINTS[..index].iter().all(|earlier| {
                    (earlier.method, earlier.path) != (endpoint.method, endpoint.path) && earlier.route != endpoint.route
                }),
                "duplicate route {} {}", endpoint.method, endpoint.path,
            );
        }
        for (method, path) in [
            ("POST", "/agent/health"), ("POST", "/agent/manual"), ("POST", "/agent/capabilities"),
            ("GET", "/agent/freeze_dump"), ("GET", "/agent/freeze_event"), ("GET", "/agent/command"),
            ("POST", "/agent/jobs_tracks"), ("POST", "/agent/subscriptions_activity"),
            ("GET", "/agent/ui_audit"), ("GET", "/agent/ui_action"),
            ("POST", "/agent/freeze_dump/"), ("POST", "/agent/freeze_dump?limit=1"), ("POST", "/agent"),
        ] {
            assert_eq!(resolve_route(method, path), None, "{method} {path}");
            assert_eq!(bridge_route(method, path, "{}").0, "404 Not Found", "{method} {path}");
        }
    }

    #[test]
    fn routes_without_a_surrealdb_backing_stay_unserved_and_unadvertised() {
        let capabilities = bridge_capabilities();
        let advertised = capabilities["endpoints"].as_array().unwrap();
        for (methods, path, reason) in BRIDGE_UNAVAILABLE_ENDPOINTS {
            assert!(!reason.is_empty());
            for method in ["GET", "POST"] {
                assert_eq!(resolve_route(method, path), None, "{method} {path}");
                assert_eq!(bridge_route(method, path, "{}").0, "404 Not Found", "{method} {path}");
            }
            assert!(advertised.iter().all(|endpoint| endpoint["path"] != *path), "{path}");
            assert!(capabilities["unavailable_endpoints"].as_array().unwrap().iter()
                .any(|endpoint| endpoint["path"] == *path && endpoint["method"] == *methods));
        }
    }

    #[test]
    fn capabilities_list_only_served_routes_and_never_the_token() {
        let token = bridge_token();
        let capabilities = bridge_capabilities();
        let advertised = capabilities["endpoints"].as_array().unwrap();
        for endpoint in advertised {
            let (method, path) = (endpoint["method"].as_str().unwrap(), endpoint["path"].as_str().unwrap());
            assert!(resolve_route(method, path).is_some(), "{method} {path}");
        }
        // No application is running in a unit test: not headless, so provider verification
        // (headless-only) must not be advertised, and every other served route must be.
        assert!(capabilities["provider_verify"].is_null());
        assert!(advertised.iter().all(|endpoint| endpoint["path"] != "/agent/provider_verify"));
        // Also headless-only.
        assert!(advertised.iter().all(|endpoint| endpoint["path"] != "/agent/subscription_status"));
        assert!(advertised.iter().all(|endpoint| endpoint["path"] != "/agent/localization_offline_proof"));
        assert_eq!(advertised.len(), BRIDGE_ENDPOINTS.len() - 5);
        assert_eq!(capabilities["unavailable_endpoints"], json!([]));
        assert_eq!(capabilities["actions_enabled"],
            live_actions_enabled(false, desktop::agent_live_actions_enabled()));
        assert!(capabilities.get("ui_actions_enabled").is_none());
        assert_eq!(capabilities["queue_commands"], json!([]), "queue writes need running workers");
        assert_eq!(capabilities["commands"].as_array().unwrap().len(), BRIDGE_READS.len());
        assert_eq!(capabilities["manual_command_catalog_supported"], true);
        assert_eq!(capabilities["manual_commands"].as_array().unwrap().len(), manual::MANUAL_READS.len());
        assert!(capabilities["manual_mutation_commands"].as_array().unwrap().contains(&json!("jobs.retry")));
        assert!(BRIDGE_READS.contains(&"root_rebind_dry_run") && !bridge_command_mutates("root_rebind_dry_run"));
        assert!(BRIDGE_QUEUE_WRITES.contains(&"jobs_retry") && bridge_command_mutates("jobs.retry"));
        // A retried download keeps its ID: receipts must read its current attempt, not the first.
        let detail = json!({"attempts": [
            {"is_current_attempt": false, "job": {"id": "j", "status": "canceled", "attempt_no": 1}},
            {"is_current_attempt": true, "job": {"id": "j", "status": "running", "attempt_no": 2}},
            {"is_current_attempt": false, "job": {"id": "other", "status": "failed", "attempt_no": 9}},
        ]});
        assert_eq!(current_attempt_job(&detail, "j").unwrap()["status"], "running");
        assert_eq!(current_attempt_job(&detail, "missing"), None);
        for route in ["/agent/ui_audit", "/agent/ui_action", "/agent/command", "/agent/navigate", "/agent/snapshot", "/agent/dump"] {
            assert!(advertised.iter().any(|endpoint| endpoint["path"] == route && endpoint["bridge_token"] == true));
        }
        for body in [capabilities.to_string(), bridge_route("GET", "/agent/capabilities", "").1,
            bridge_route("GET", "/agent/manual", "").1, bridge_route("GET", "/agent/state", "").1] {
            assert!(!body.contains(token));
        }
    }

    #[test]
    fn manual_is_the_shared_product_manual() {
        let (status, body) = bridge_route("GET", "/agent/manual", "");
        assert_eq!(status, "200 OK");
        let manual: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(manual, desktop::agent_control::catalog());
        assert!(manual["topics"].as_array().is_some_and(|topics| !topics.is_empty()));
        let (status, capabilities) = bridge_route("GET", "/agent/capabilities", "");
        assert_eq!(status, "200 OK");
        assert_ne!(capabilities, body);
    }

    #[test]
    fn token_routes_refuse_a_missing_or_wrong_token() {
        let token = bridge_token();
        for path in ["/agent/navigate", "/agent/snapshot", "/agent/dump"] {
            for body in [json!({}), json!({"bridge_token": "wrong"}), json!({"bridge_token": format!("{token}x")})] {
                let (status, response) = bridge_route("POST", path, &body.to_string());
                assert_eq!(status, "403 Forbidden", "{path} {body}");
                assert!(!response.contains(token));
            }
        }
        for path in ["/agent/ui_audit", "/agent/ui_action"] {
            for body in [json!({}), json!({"bridge_token": "wrong"}), json!({"bridge_token": format!("{token}x")})] {
                let (status, response) = bridge_route("POST", path, &body.to_string());
                assert_eq!(status, "403 Forbidden", "{path} {body}");
                assert!(!response.contains(token));
            }
            // The right token passes the check; without a running application the request then
            // stops at the missing app handle.
            let (status, response) = bridge_route("POST", path, &json!({"bridge_token": token}).to_string());
            assert_eq!(status, "503 Service Unavailable", "{path}");
            assert!(!response.contains(token));
        }
        let command = |token: Option<&str>| {
            let mut body = json!({"actor_id": "test.agent", "operation_id": OPERATION, "command": "jobs_list", "input": {}});
            if let Some(token) = token { body["bridge_token"] = json!(token); }
            bridge_route("POST", "/agent/command", &body.to_string())
        };
        assert_eq!(command(None).0, "403 Forbidden");
        assert_eq!(command(Some("wrong")).0, "403 Forbidden");
        let (status, response) = command(Some(token));
        assert_eq!(status, "422 Unprocessable Entity");
        assert!(!response.contains(token));
        let (status, _) = bridge_route("POST", "/agent/provider_verify", &json!({
            "actor_id": "test.agent", "operation_id": OPERATION,
        }).to_string());
        assert_eq!(status, "403 Forbidden");
    }

    #[test]
    fn freeze_and_read_routes_reach_their_handlers_without_a_token() {
        assert_eq!(bridge_route("POST", "/agent/freeze_event", "not json"),
            ("400 Bad Request", r#"{"error":"invalid json"}"#.to_string()));
        let (status, body) = bridge_route("POST", "/agent/freeze_event", r#"{"event":"panel_switch"}"#);
        assert_eq!((status, serde_json::from_str::<Value>(&body).unwrap()),
            ("400 Bad Request", json!({"error":"unsupported freeze/heartbeat event","code":"unknown_event"})));
        // Accepted events and the dump need the running application state.
        for (path, body) in [
            ("/agent/freeze_event", r#"{"event":"freeze_detected","details":{"ping_id":1}}"#),
            ("/agent/freeze_dump", r#"{"limit":10,"note":"unit"}"#),
            ("/agent/freeze_dump", ""),
        ] {
            assert_eq!(bridge_route("POST", path, body).0, "503 Service Unavailable", "{path}");
        }
        for path in ["/agent/jobs_tracks", "/agent/subscriptions_activity"] {
            assert_eq!(bridge_route("GET", path, ""),
                ("503 Service Unavailable", r#"{"error":"app handle unavailable"}"#.to_string()));
        }
    }

    #[test]
    fn command_mutations_follow_the_live_action_gate_and_reads_never_do() {
        // Same truth table as the SQLite `agent_control::handle` gate.
        assert!(live_actions_enabled(true, false), "isolated headless sessions are unaffected");
        assert!(live_actions_enabled(true, true));
        assert!(live_actions_enabled(false, true));
        assert!(!live_actions_enabled(false, false));
        let refusal = ("403 Forbidden",
            r#"{"error":"live actions explicitly disabled; inspection remains available"}"#.to_string());
        assert!(BRIDGE_QUEUE_WRITES.contains(&"jobs_cancel"), "job cancel must stay agent-operable (WP-0354)");
        for command in BRIDGE_QUEUE_WRITES.iter().chain(BRIDGE_EXPORTS) {
            assert!(bridge_command_mutates(command), "{command}");
            assert_eq!(command_mutation_gate(command, false), Err(refusal.clone()), "{command}");
            assert_eq!(command_mutation_gate(command, true), Ok(()), "{command}");
        }
        for command in BRIDGE_READS.iter().copied().chain(["", "unknown_command"]) {
            assert!(!bridge_command_mutates(command), "{command}");
            assert_eq!(command_mutation_gate(command, false), Ok(()), "{command}");
        }
    }

    #[test]
    fn subscription_status_is_headless_only() {
        // A unit test runs as a visible (non-headless) session: refused before anything is read.
        for body in [r#"{"id":"sub","status":"deleted"}"#, r#"{"id":"sub","status":"normal"}"#, "not json", ""] {
            assert_eq!(bridge_route("POST", "/agent/subscription_status", body),
                ("403 Forbidden", r#"{"error":"subscription status changes require --agent-headless"}"#.to_string()));
        }
        assert_eq!(bridge_route("GET", "/agent/subscription_status", "").0, "404 Not Found");
    }

    #[test]
    fn localization_proof_is_headless_only() {
        // Same refusal as the SQLite route outside an isolated headless session, before the
        // request is parsed or a proof is recorded.
        let refusal = ("403 Forbidden", r#"{"error":"provider verification bridge is headless-only"}"#.to_string());
        assert_eq!(bridge_route("GET", "/agent/localization_offline_proof", ""), refusal);
        for body in ["", "not json", r#"{"media_path":"missing.mkv","proof_run_id":"x","proof_started_at_ms":1}"#] {
            assert_eq!(bridge_route("POST", "/agent/localization_offline_proof", body), refusal);
        }
        let status = desktop::agent_localization_offline_proof_status()
            .lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        assert_eq!(status.state, "idle");
        assert!(status.run_id.is_none());
    }

    fn parsed(response: &(&'static str, String)) -> Value {
        serde_json::from_str(&response.1).unwrap()
    }

    #[test]
    fn wp0358_navigate_snapshot_dump_need_the_token() {
        let token = bridge_token();
        for path in ["/agent/navigate", "/agent/snapshot", "/agent/dump"] {
            for body in [json!({"page": "jobs"}), json!({"bridge_token": "", "page": "jobs"}),
                json!({"bridge_token": "wrong", "page": "jobs"}), json!({"bridge_token": format!("{token}x"), "page": "jobs"}),
                json!({"seat_key": format!("vvseat1.agent-1.{}", "a".repeat(64)), "page": "jobs"})] {
                let response = bridge_route("POST", path, &body.to_string());
                assert_eq!((response.0, parsed(&response)["code"].as_str()), ("403 Forbidden", Some("token_required")), "{path} {body}");
                assert!(!response.1.contains(token));
            }
            for body in ["", "not json", "[]", "\"jobs\""] {
                let response = bridge_route("POST", path, body);
                assert_eq!((response.0, parsed(&response)["code"].as_str()), ("400 Bad Request", Some("bad_request")), "{path} {body}");
            }
            // With the token the gate passes (checked on the gate so snapshot and dump do not wait).
            let endpoint = resolve_endpoint("POST", path).unwrap();
            assert!(endpoint.bridge_token);
            assert_eq!(route_gate(endpoint, &json!({"bridge_token": token}).to_string()), Ok(()));
        }
        // Navigate with the token answers exactly as before.
        let response = bridge_route("POST", "/agent/navigate", &json!({"bridge_token": token, "page": "sourcebook"}).to_string());
        assert_eq!(response.0, "200 OK");
        assert_eq!(parsed(&response), json!({"navigated": "sourcebook", "item_id": null, "section_id": null}));
        assert!(!response.1.contains(token));
        // Snapshot with the token reaches its handler (its own quick 400 for an unsupported mode).
        let response = bridge_route("POST", "/agent/snapshot", &json!({"bridge_token": token, "mode": "other"}).to_string());
        assert_eq!(response, ("400 Bad Request", json!({"error":"Unsupported snapshot mode or viewport scroll argument"}).to_string()));
        // ui_audit, ui_action and provider_verify POST refuse with the same code.
        for path in ["/agent/ui_audit", "/agent/ui_action", "/agent/provider_verify"] {
            let response = bridge_route("POST", path, &json!({"bridge_token": "wrong"}).to_string());
            assert_eq!((response.0, parsed(&response)["code"].as_str()), ("403 Forbidden", Some("token_required")), "{path}");
        }
    }

    #[test]
    fn wp0358_command_credentials() {
        let token = bridge_token();
        let seat_key = format!("vvseat1.agent-1.{}", "a".repeat(64));
        let request = |extra: Value| {
            let mut body = json!({"actor_id": "test.agent", "operation_id": OPERATION, "command": "jobs_list", "input": {}});
            for (key, value) in extra.as_object().unwrap() { body[key] = value.clone(); }
            bridge_route("POST", "/agent/command", &body.to_string())
        };
        let both = request(json!({"bridge_token": token, "seat_key": seat_key}));
        assert_eq!((both.0, parsed(&both)["code"].as_str()), ("400 Bad Request", Some("bad_request")));
        for key in [json!(seat_key), json!("vvseat1.bad"), json!("")] {
            let response = request(json!({"seat_key": key}));
            assert_eq!((response.0, parsed(&response)["code"].as_str()), ("403 Forbidden", Some("seat_refused")), "{key}");
            assert!(!response.1.contains(&seat_key));
        }
        for extra in [json!({}), json!({"bridge_token": ""}), json!({"bridge_token": "wrong"}), json!({"bridge_token": format!("{token}x")})] {
            let response = request(extra.clone());
            assert_eq!((response.0, parsed(&response)["code"].as_str()), ("403 Forbidden", Some("token_required")), "{extra}");
        }
        let response = bridge_route("POST", "/agent/command", "not json");
        assert_eq!((response.0, parsed(&response)["code"].as_str()), ("400 Bad Request", Some("bad_request")));
        // The full token still reaches the command (no running app in a unit test).
        assert_eq!(request(json!({"bridge_token": token})).0, "422 Unprocessable Entity");
        // An injected one-seat registry: the empty allow-list refuses every command.
        let registry = guard::SeatRegistry::with_seats(vec![guard::SeatRecord {
            seat: "agent-1".into(), key_sha256: guard::seat_key_sha256(&seat_key), enabled: true, created_at_ms: 0,
        }]);
        let body = json!({"seat_key": seat_key, "operation_id": OPERATION, "command": "jobs_list", "input": {}}).to_string();
        let response = bridge_command_with(&body, &registry, &guard::SeatLimiter::new());
        assert_eq!((response.0, parsed(&response)["code"].as_str()), ("403 Forbidden", Some("not_permitted")));
        let body = json!({"seat_key": seat_key, "actor_id": "agent-2", "operation_id": OPERATION, "command": "jobs_list"}).to_string();
        assert_eq!(parsed(&bridge_command_with(&body, &registry, &guard::SeatLimiter::new()))["code"], "actor_mismatch");
        // Source check: the plain compare is gone and the command route uses the constant-time path.
        let source = include_str!("surreal_desktop_bridge.rs");
        let command = &source[source.find("fn bridge_command_with").unwrap()..source.find("/// The job's current attempt").unwrap()];
        assert!(!command.contains(concat!("token ", "!=")), "plain token compare");
        assert!(command.contains("guard::command_credentials("));
        let guard_source = include_str!("agent_bridge_guard.rs");
        assert!(guard_source.contains("crate::constant_time_token_eq(expected.as_bytes(), supplied.as_bytes())"));
    }

    #[test]
    fn wp0358_capabilities_additions() {
        let capabilities = bridge_capabilities();
        let advertised = capabilities["endpoints"].as_array().unwrap();
        for endpoint in advertised {
            assert_eq!(endpoint["seat_key"], endpoint["path"] == "/agent/command", "{endpoint}");
        }
        let description = |path: &str| advertised.iter().find(|endpoint| endpoint["path"] == path).unwrap()["description"].clone();
        assert_eq!(description("/agent/navigate"), "{bridge_token,page,item_id?,section_id?}; no desktop focus.");
        assert_eq!(description("/agent/snapshot"), "{bridge_token,subfolder?,label?,scroll_top?,mode?}; saved PNG path, up to 30 seconds.");
        assert_eq!(description("/agent/dump"), "{bridge_token,subfolder?,label?}; state and console dump path.");
        assert!(description("/agent/command").as_str().unwrap().contains("or seat_key"));
        assert_eq!(description("/agent/freeze_event"), "Worker telemetry ingress; event one of freeze_detected, freeze_recovered, worker_alive, heartbeat_source_acknowledged; worker_alive and heartbeat_source_acknowledged at most 2 a second, freeze_detected and freeze_recovered exempt, 20 a second overall.");
        assert_eq!(description("/agent/freeze_dump"), "{limit?,note?}; at most once per 10 seconds; written even while the WebView is hung.");
        assert_eq!(capabilities["seat_commands"], json!(["sourcebook.status", "sourcebook.lookup", "sourcebook.sources.list", "sourcebook.sites.list", "sourcebook.source.add", "sourcebook.page.read", "sourcebook.site.pace", "sourcebook.pictures.get", "sourcebook.pictures.review", "sourcebook.run.status", "sourcebook.dig.open", "sourcebook.dig.report", "sourcebook.branch.save", "sourcebook.branch.close", "sourcebook.subject.define", "sourcebook.member.set", "sourcebook.calendar.event.define", "sourcebook.search.pictures", "sourcebook.search.videos", "sourcebook.video.queue", "sourcebook.calendar.resolve", "sourcebook.site.finding", "sourcebook.frames.list", "sourcebook.frames.evidence.list", "sourcebook.frames.extract", "sourcebook.frames.evidence.save", "sourcebook.task.next", "sourcebook.task.answer", "sourcebook.job.amend", "sourcebook.job.resume", "sourcebook.job.file", "sourcebook.task.list", "sourcebook.task.save"]));
        assert_eq!(capabilities["bridge_limits"], json!({
            "max_connections": 16, "max_body_bytes": 16384, "command_max_body_bytes": 131072,
            "max_header_bytes": 16384, "max_header_lines": 100, "request_deadline_ms": 10000,
            "freeze_dump_min_interval_ms": 10000, "freeze_event_max_per_second": 2,
            "freeze_event_rate_limited_names": ["worker_alive", "heartbeat_source_acknowledged"],
            "freeze_event_exempt_names": ["freeze_detected", "freeze_recovered"],
            "freeze_event_overall_max_per_second": 20,
            "freeze_event_names": ["freeze_detected", "freeze_recovered", "worker_alive", "heartbeat_source_acknowledged"],
            "refusal_rows_per_code_and_path_per_second": 1, "refusal_rows_per_second_total": 10,
            "allowed_origins": guard::allowed_origins(),
            "seat_calls_per_second": 2, "seat_calls_per_minute": 60, "max_seats": 4, "max_enabled_seats": 3,
            "seat_lookup_max_rows": 100,
        }));
        // The guard's served-path list (trace rows) is exactly this route table's paths.
        let mut table: Vec<&str> = BRIDGE_ENDPOINTS.iter().map(|endpoint| endpoint.path).collect();
        table.sort_unstable();
        table.dedup();
        let mut guarded = guard::BRIDGE_PATHS.to_vec();
        guarded.sort_unstable();
        assert_eq!(table, guarded);
        for endpoint in BRIDGE_ENDPOINTS {
            assert_eq!(guard::body_cap(endpoint.path), if endpoint.route == BridgeRoute::Command { 131_072 } else { 16_384 });
        }
    }

    #[test]
    fn wp0358_headless_proof_routes_keep_rules() {
        // Tokenless calls reach their handlers' own answers, never a token refusal (F13); the
        // offline installer's localization proof call shape included.
        let installer = r#"{"media_path":"D:\\missing\\proof.mkv","asr_lang":"ko","proof_run_id":"r","proof_started_at_ms":1}"#;
        for (method, path, body) in [
            ("POST", "/agent/localization_offline_proof", installer),
            ("GET", "/agent/localization_offline_proof", ""),
            ("POST", "/agent/subscription_status", r#"{"id":"unknown","status":"deleted"}"#),
        ] {
            let endpoint = resolve_endpoint(method, path).unwrap();
            assert!(!endpoint.bridge_token, "{method} {path}");
            assert_eq!(route_gate(endpoint, body), Ok(()));
            let response = bridge_route(method, path, body);
            assert_eq!(response.0, "403 Forbidden", "{method} {path}");
            assert!(parsed(&response).get("code").is_none(), "{method} {path}: {}", response.1);
        }
        // Token-free reads and freeze routes stay token-free.
        for (method, path) in [("GET", "/agent/health"), ("GET", "/agent/state"), ("GET", "/agent/capabilities"),
            ("GET", "/agent/manual"), ("GET", "/agent/jobs_tracks"), ("GET", "/agent/subscriptions_activity"),
            ("GET", "/agent/provider_verify"), ("POST", "/agent/freeze_event"), ("POST", "/agent/freeze_dump")] {
            assert!(!resolve_endpoint(method, path).unwrap().bridge_token, "{method} {path}");
        }
        assert_eq!(bridge_route("GET", "/agent/health", ""), ("200 OK", json!({"status":"ok"}).to_string()));
    }

    #[test]
    fn wp0358_freeze_event_shape_then_rate() {
        // Shape errors are answered before the rate gate and never consume it.
        for _ in 0..5 {
            assert_eq!(bridge_route("POST", "/agent/freeze_event", "not json"),
                ("400 Bad Request", r#"{"error":"invalid json"}"#.to_string()));
            for body in [r#"{"details":{}}"#, r#"{"event":"panel_switch"}"#, r#"{"event":""}"#, r#"{"event":7}"#] {
                let response = bridge_route("POST", "/agent/freeze_event", body);
                assert_eq!((response.0, parsed(&response)["code"].as_str()), ("400 Bad Request", Some("unknown_event")), "{body}");
                assert_eq!(parsed(&response)["error"], "unsupported freeze/heartbeat event");
            }
        }
        // At most two heartbeat events in a sliding second: the next is 429 rate_limited.
        let mut limited = None;
        for _ in 0..3 {
            let response = bridge_route("POST", "/agent/freeze_event", r#"{"event":"heartbeat_source_acknowledged","details":{}}"#);
            if response.0 != "503 Service Unavailable" {
                limited = Some(response);
                break;
            }
        }
        let limited = limited.expect("a third heartbeat event within a second is refused");
        let body = parsed(&limited);
        assert_eq!((limited.0, body["code"].as_str()), ("429 Too Many Requests", Some("rate_limited")));
        assert!(body["retry_after_ms"].as_u64().is_some_and(|ms| (1..=1_000).contains(&ms)));
        // Freeze evidence is exempt from that window (it reaches the handler, 503 without an app).
        assert_eq!(bridge_route("POST", "/agent/freeze_event", r#"{"event":"freeze_detected"}"#).0, "503 Service Unavailable");
    }

    #[test]
    fn wp0358_token_never_in_responses_or_events() {
        // navigate, snapshot and dump forward only named fields to the WebView.
        let lib = include_str!("lib.rs");
        for name in ["fn agent_handle_navigate", "fn agent_handle_dump", "fn emit_agent_snapshot_request"] {
            let start = lib.find(name).unwrap();
            let block = &lib[start..start + lib[start..].find("\n}\n").unwrap()];
            assert!(!block.contains("bridge_token"), "{name}");
            let mut rest = block;
            let mut emits = 0;
            while let Some(at) = rest.find(".emit(") {
                let call = &rest[at..at + rest[at..].find(");").unwrap()];
                assert!(!call.contains("parsed") && !call.contains("body"), "{name} forwards the request: {call}");
                emits += 1;
                rest = &rest[at + 6..];
            }
            assert!(emits > 0, "{name}");
        }
        let snapshot = &lib[lib.find("fn agent_handle_snapshot").unwrap()..];
        let snapshot = &snapshot[..snapshot.find("\n}\n").unwrap()];
        assert!(!snapshot.contains(".emit(") && snapshot.contains("emit_agent_snapshot_request(&subfolder, &label, scroll_top)"));
    }

    #[test]
    fn wp0359_bridge_dispatch_after_manual_branch() {
        let source = include_str!("surreal_desktop_bridge.rs").replace("
", "
");
        let command = &source[source.find("fn bridge_command_with").unwrap()..source.find("/// The job's current attempt").unwrap()];
        // The pinned shape of tests/agentManual.test.ts stays: the gate, then the manual branch.
        let gate = command.find("command_mutation_gate(request[\"command\"].as_str().unwrap_or_default(), actions_enabled)").unwrap();
        let manual = command.find("if manual::serves(").unwrap();
        let sourcebook = command.find("if super::sourcebook_commands::serves(").unwrap();
        let matched = command.find("let output = match request[\"command\"].as_str() {").unwrap();
        assert!(gate < manual && manual < sourcebook && sourcebook < matched);
        assert!(command.contains("return super::sourcebook_commands::bridge_dispatch(&request, actor_verified);"));
        // A Sourcebook command reaches the registry (no running app: NOT_READY 503 with its code).
        let token = bridge_token();
        let body = json!({"bridge_token": token, "actor_id": "test.agent", "operation_id": OPERATION,
            "command": "sourcebook.journal.status", "input": {}}).to_string();
        let response = bridge_route("POST", "/agent/command", &body);
        assert_eq!(response.0, "503 Service Unavailable");
        assert_eq!(parsed(&response)["code"], "NOT_READY");
        assert!(!response.1.contains(token));
        // The seat allow-list holds exactly the two Sourcebook reads (WP-0366) and the toolbox commands (WP-0373).
        assert_eq!(guard::SEAT_ALLOWED_COMMANDS, ["sourcebook.status", "sourcebook.lookup", "sourcebook.sources.list", "sourcebook.sites.list", "sourcebook.source.add", "sourcebook.page.read", "sourcebook.site.pace", "sourcebook.pictures.get", "sourcebook.pictures.review", "sourcebook.run.status", "sourcebook.dig.open", "sourcebook.dig.report", "sourcebook.branch.save", "sourcebook.branch.close", "sourcebook.subject.define", "sourcebook.member.set", "sourcebook.calendar.event.define", "sourcebook.search.pictures", "sourcebook.search.videos", "sourcebook.video.queue", "sourcebook.calendar.resolve", "sourcebook.site.finding", "sourcebook.frames.list", "sourcebook.frames.evidence.list", "sourcebook.frames.extract", "sourcebook.frames.evidence.save", "sourcebook.task.next", "sourcebook.task.answer", "sourcebook.job.amend", "sourcebook.job.resume", "sourcebook.job.file", "sourcebook.task.list", "sourcebook.task.save"]);
    }

    #[test]
    fn wp0359_writes_follow_actions_enabled() {
        let refusal = ("403 Forbidden",
            r#"{"error":"live actions explicitly disabled; inspection remains available"}"#.to_string());
        // WP-0373: a seat's write passes the same gate after its credentials (source.add follows actions_enabled).
        // MT-03: a page read sends a request, so it is a write; the operator's pause is one too.
        for command in ["sourcebook.note.set", "sourcebook.item.hidden.set", "sourcebook.proof.hold_lock", "sourcebook.source.add", "sourcebook.page.read", "sourcebook.site.pace", "sourcebook.pictures.get", "sourcebook.branch.save", "sourcebook.branch.close", "sourcebook.subject.define", "sourcebook.member.set", "sourcebook.calendar.event.define", "sourcebook.search.pictures", "sourcebook.search.videos", "sourcebook.video.queue", "sourcebook.site.finding", "sourcebook.frames.extract", "sourcebook.frames.evidence.save", "sourcebook.task.next", "sourcebook.task.answer", "sourcebook.job.amend", "sourcebook.job.file", "sourcebook.task.save", "sourcebook.fetch.pause", "sourcebook.fetch.live"] {
            assert!(bridge_command_mutates(command), "{command}");
            assert_eq!(command_mutation_gate(command, false), Err(refusal.clone()), "{command}");
            assert_eq!(command_mutation_gate(command, true), Ok(()), "{command}");
        }
        for command in ["sourcebook.gallery.page", "sourcebook.gallery.count", "sourcebook.item.get",
            "sourcebook.operation.cancel", "sourcebook.journal.status", "sourcebook.journal.verify", "sourcebook.sources.list", "sourcebook.sites.list", "sourcebook.frames.list", "sourcebook.job.resume", "sourcebook.task.list", "sourcebook.fetch.state"] {
            assert!(!bridge_command_mutates(command), "{command}");
            assert_eq!(command_mutation_gate(command, false), Ok(()), "{command}");
        }
        // Capabilities list the registry: no proof command outside --agent-headless (a unit test
        // is no headless profile), each entry {name, effect, summary}.
        let capabilities = bridge_capabilities();
        let listed = capabilities["sourcebook_commands"].as_array().unwrap();
        assert!(listed.iter().all(|entry| entry["name"] != "sourcebook.proof.hold_lock"));
        assert!(listed.iter().any(|entry| entry["name"] == "sourcebook.gallery.page" && entry["effect"] == "read"));
        let writes = listed.iter().filter(|entry| entry["effect"] == "write").count();
        assert_eq!(writes, if capabilities["actions_enabled"] == true { 55 } else { 0 });
        assert!(listed.iter().any(|entry| entry["name"] == "sourcebook.task.list" && entry["effect"] == "read"));
        assert_eq!(listed.iter().any(|entry| entry["name"] == "sourcebook.task.save" && entry["effect"] == "write"), capabilities["actions_enabled"] == true);
        // MT-03: the read of the fetch switch's state is listed for the full key and is no seat command.
        assert!(listed.iter().any(|entry| entry["name"] == "sourcebook.fetch.state" && entry["effect"] == "read"));
        assert!(!guard::SEAT_ALLOWED_COMMANDS.contains(&"sourcebook.fetch.state"));
        assert!(!listed.iter().any(|entry| matches!(entry["name"].as_str(), Some("sourcebook.fetch.live" | "sourcebook.seat_day.reject"))));
    }

    #[test]
    fn wp0366_status_fill() {
        let crate_answer = json!({"status": "completed", "operation_id": OPERATION, "result": {
            "v": 1, "app_version": null, "seat": null, "calls_left": null, "subjects_active": 3}}).to_string();
        let admitted = guard::Admitted { seat: "agent-2".into(), this_second: 1, this_minute: 57 };
        let seat = parsed(&fill_status(("200 OK", crate_answer.clone()), Some(&admitted)));
        assert_eq!(seat["result"]["app_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(seat["result"]["seat"], "agent-2");
        assert_eq!(seat["result"]["calls_left"], json!({"this_second": 1, "this_minute": 57}));
        assert_eq!((seat["result"]["subjects_active"].as_u64(), seat["operation_id"].as_str()), (Some(3), Some(OPERATION)));
        let token = parsed(&fill_status(("200 OK", crate_answer), None));
        assert_eq!(token["result"]["app_version"], env!("CARGO_PKG_VERSION"));
        assert!(token["result"]["seat"].is_null() && token["result"]["calls_left"].is_null());
        // Any other answer passes through unchanged.
        for other in [("503 Service Unavailable", r#"{"status":"failed","error":"x","code":"NOT_READY"}"#.to_string()),
            ("429 Too Many Requests", r#"{"status":"failed","error":"x","code":"BUSY","retry_after_ms":500}"#.to_string()),
            ("200 OK", "not json".to_string())] {
            assert_eq!(fill_status(other.clone(), Some(&admitted)), other);
        }
        // Without a running app the status branch answers NOT_READY, for the token as for a seat.
        let body = json!({"bridge_token": bridge_token(), "actor_id": "test.agent", "operation_id": OPERATION,
            "command": "sourcebook.status", "input": {}}).to_string();
        assert_eq!(parsed(&bridge_route("POST", "/agent/command", &body))["code"], "NOT_READY");
        // The pinned texts stay, and the status branch sits between the manual and Sourcebook branches.
        let source = include_str!("surreal_desktop_bridge.rs");
        let command = &source[source.find("fn bridge_command_with").unwrap()..source.find("/// The job's current attempt").unwrap()];
        let manual = command.find("if manual::serves(").unwrap();
        let status = command.find("if request[\"command\"] == \"sourcebook.status\" {").unwrap();
        let sourcebook = command.find("if super::sourcebook_commands::serves(").unwrap();
        let matched = command.find("let output = match request[\"command\"].as_str() {").unwrap();
        assert!(manual < status && status < sourcebook && sourcebook < matched);
        assert!(command.contains("return fill_status(super::sourcebook_commands::bridge_dispatch(&request, actor_verified), admitted.as_ref());"));
        assert!(command.contains("return super::sourcebook_commands::bridge_dispatch(&request, actor_verified);"));
        assert!(command.contains("guard::command_credentials("));
        let gate = command.find("return refusal;\n    }\n    if manual::serves(").unwrap();
        assert!(gate < manual);
        // bridge_command copies the seat state and drops its guard before verifying.
        let entry = &source[source.find("fn bridge_command(body: &str)").unwrap()..source.find("fn fill_status(").unwrap()];
        assert!(entry.contains("let (seats, limiter) = super::agent_seats::bridge_view();"));
        assert!(entry.contains("bridge_command_with(body, &seats, &limiter)"));
        assert!(!source.contains(concat!("PRODUCTION", "_SEATS")));
    }
}

