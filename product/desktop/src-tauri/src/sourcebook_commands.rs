//! WP-0359: the desktop shell of the Sourcebook host (decision registry, VV-0359-TD): the schema
//! step call of the database-ready phase, the trace sink, the one window command
//! `sourcebook_invoke` (the registry on a blocking worker under an InvokeTimer), the safety-copy
//! folder commands, the `/agent/command` branch with its HTTP answers, the capability list and the
//! shutdown call of the Exit arm. Nothing here runs a Sourcebook command on the window thread.

use std::{
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use serde_json::{json, Value};
use tauri::{Manager, State};
use voxvulgi_engine::{paths::AppPaths, surreal_trial::SurrealTrial};
use voxvulgi_sourcebook_host::{
    CancelFlag, CommandRequest, DataDirStatus, ErrorCode, FetchSetup, Host, ProfileKind, SbError, Surface, TraceSink,
};

use super::{sourcebook_face_review as face_review, sourcebook_facial_inference as facial_inference, Startup};

static PROFILE: OnceLock<ProfileKind> = OnceLock::new();
static FETCH: OnceLock<Value> = OnceLock::new();

pub(super) fn profile_kind(startup: Startup) -> ProfileKind {
    match startup {
        Startup::Installed => ProfileKind::Installed,
        Startup::InstalledProof => ProfileKind::InstalledProof,
        Startup::NormalCopy => ProfileKind::Headless,
    }
}

pub(super) fn public_job_seat(args: &[String], startup: Startup) -> Result<Option<String>, String> {
    const FLAG: &str = "--sourcebook-public-job";
    if !args.iter().skip(1).any(|arg| arg.starts_with(FLAG)) { return Ok(None); }
    match args {
        [_, flag, seat] if flag == FLAG && startup == Startup::Installed && super::agent_seats::name_ok(seat) => Ok(Some(seat.clone())),
        _ => Err("Use --sourcebook-public-job <seat> alone on the installed desktop.".into()),
    }
}

/// A refused job should never prevent the operator opening the app to inspect it.
pub(super) fn prepare_public_job(host: &Host, paths: &AppPaths, seat: &str, workers: bool) {
    let result = if !workers || !crate::agent_live_actions_enabled() || !FETCH.get().is_some_and(|v| v.get("error").is_none()) {
        Err(SbError::new(ErrorCode::NotReady, "Public jobs require normal mode, live actions and a working fetch client."))
    } else {
        host.prepare_public_job(|| super::agent_seats::provision(paths, seat))
    };
    let (level, reason) = match &result {
        Ok(()) => ("info", None),
        Err(error) => ("warn", Some(error.message.as_str())),
    };
    let _ = crate::append_diagnostics_trace_row_best_effort(paths, "sourcebook_public_job",
        json!({"seat":seat, "prepared":result.is_ok(), "reason":reason}), level);
}

fn trace_sink(paths: &AppPaths) -> TraceSink {
    let paths = paths.clone();
    Arc::new(move |event: &str, details: Value, level: &str| {
        let _ = crate::append_diagnostics_trace_row_best_effort(&paths, event, details, level);
    })
}

/// The schema step of the database-ready phase (also in Safe Mode): DEFINEs, then the safety
/// copy's open and repair. A failing DEFINE fails the start through the `db_schema` error path.
pub(super) fn schema_step(store: &SurrealTrial, paths: &AppPaths, startup: Startup) -> Result<Arc<Host>, String> {
    let profile = profile_kind(startup);
    let _ = PROFILE.set(profile);
    Host::schema_step(Arc::new(store.clone()), paths, profile, trace_sink(paths))
}

/// WP-0367 (decision startup-order): installs the fetch ports, never failing the start; the answer feeds `/agent/capabilities`.
pub(super) fn install_fetch(host: &Arc<Host>, fixture_origins: Vec<std::net::SocketAddr>) -> Value {
    let setup = FetchSetup { app_version: env!("CARGO_PKG_VERSION").into(), fixture_origins, observer: None };
    let info = host.install_fetch(setup).unwrap_or_else(|error| json!({"live": false, "fixture_origins": [], "limits": null, "error": error}));
    let _ = FETCH.set(info.clone());
    info
}

/// `sourcebook_fetch` of `/agent/capabilities`: the Fetcher's info, whether this profile serves the start command, and
/// (WP-0373) whether the operator paused Sourcebook fetching (null: not known, the store is not ready or did not answer).
pub(super) fn fetch_capabilities() -> Value {
    let app = crate::AGENT_APP_HANDLE.get();
    let workers = app.is_some_and(|app| app.try_state::<super::DesktopQueue>().is_some());
    let host = app.and_then(|app| app.try_state::<Arc<Host>>());
    let paused = host.as_ref().and_then(|host| host.fetch_paused());
    let enabled = host.as_ref().and_then(|host| host.fetch_live_enabled());
    let ready = host.as_ref().is_some_and(|host| host.fetch_saves_ready());
    let mut info = fetch_capabilities_of(FETCH.get(), PROFILE.get().copied().unwrap_or(ProfileKind::Installed), workers, paused, enabled, ready);
    info["search_providers"] = json!(host.map(|h| h.search_providers()).unwrap_or_default());
    info
}

fn fetch_capabilities_of(info: Option<&Value>, profile: ProfileKind, workers: bool, paused: Option<bool>, enabled: Option<bool>, saves: bool) -> Value {
    let mut value = info.cloned().unwrap_or_else(|| json!({"live": false, "fixture_origins": [], "limits": null}));
    value["client_name"] = json!(format!("VoxVulgi/{} (personal archive)", env!("CARGO_PKG_VERSION")));
    let origins = value["fixture_origins"].as_array().is_some_and(|o| !o.is_empty());
    value["start_served"] = json!(profile == ProfileKind::Headless && origins && workers && value.get("error").is_none());
    value["paused"] = json!(paused);
    if profile == ProfileKind::Installed {
        value["live_enabled"] = json!(enabled);
    }
    value["live"] = json!(profile == ProfileKind::Installed && workers && saves && !origins && info.is_some()
        && value.get("error").is_none() && enabled == Some(true) && paused == Some(false));
    value
}

/// Refuses new Sourcebook commands, waits for in-flight saves, checkpoints the safety copy and
/// joins the mirror thread; called after the queue workers stop and before SurrealDB stops.
pub(super) fn shutdown(app: &tauri::AppHandle, wait: Duration) {
    if let Some(host) = app.try_state::<Arc<Host>>() {
        host.shutdown(wait);
    }
}

fn worker_gone(error: impl std::fmt::Display) -> SbError {
    SbError::new(ErrorCode::StoreUnavailable, format!("The Sourcebook worker stopped ({error}); try again."))
}

fn key_status(host: &Host) -> Value {
    let names = host.search_providers();
    json!({"naver": names.iter().any(|p| p == "naver"), "brave": names.iter().any(|p| p == "brave")})
}

#[tauri::command]
pub(super) fn sourcebook_search_keys_status(host: State<'_, Arc<Host>>) -> Value {
    key_status(&host)
}

#[tauri::command]
pub(super) async fn sourcebook_search_keys_set(
    host: State<'_, Arc<Host>>, provider: String, client_id: Option<String>, secret: Option<String>,
) -> Result<Value, String> {
    let host = Arc::clone(&host);
    tauri::async_runtime::spawn_blocking(move || {
        host.set_search_key(&provider, client_id.as_deref().unwrap_or_default(), secret.as_deref().unwrap_or_default())
            .map_err(|_| "Could not save search settings. Check the provider and credentials.".to_string())?;
        Ok(key_status(&host))
    }).await.map_err(|_| "Could not finish saving search settings.".to_string())?
}

/// The one window command: the registry on `spawn_blocking`, never on the window thread.
#[tauri::command]
pub(super) async fn sourcebook_invoke(
    host: State<'_, Arc<Host>>, paths: State<'_, AppPaths>, command: String, input: Value,
    operation_id: Option<String>, request_id: Option<String>, span_id: Option<String>,
) -> Result<Value, SbError> {
    let timer = crate::InvokeTimer::start_with_context(paths.inner().clone(), "sourcebook_invoke", request_id, span_id);
    let phase = if face_review::serves(&command) {
        "sourcebook.facial.review"
    } else {
        Host::descriptors().iter().find(|d| d.name == command).map_or("sourcebook.unknown", |d| d.name)
    };
    let recorder = timer.phase_recorder();
    let host = Arc::clone(&host);
    let queued = Instant::now();
    tauri::async_runtime::spawn_blocking(move || {
        recorder.phase("dispatch_queue_wait", queued.elapsed());
        let started = Instant::now();
        let request = CommandRequest {
            command, input, operation_id, actor: "operator".into(), actor_verified: true,
            surface: Surface::Window, cancel: CancelFlag::new(),
        };
        let result = if face_review::serves(&request.command) {
            face_review::dispatch(&host, &request)
        } else {
            host.dispatch(request)
        };
        recorder.phase(phase, started.elapsed());
        result
    }).await.map_err(worker_gone)?
}

async fn folder<T: Send + 'static>(
    paths: &AppPaths, name: &'static str, work: impl FnOnce() -> Result<T, SbError> + Send + 'static,
) -> Result<T, String> {
    let _timer = crate::InvokeTimer::start(paths.clone(), name);
    tauri::async_runtime::spawn_blocking(work).await.map_err(|error| error.to_string())?.map_err(|error| error.message)
}

#[tauri::command]
pub(super) async fn sourcebook_storage_usage(host: State<'_, Arc<Host>>, paths: State<'_, AppPaths>) -> Result<Value, String> {
    let host = Arc::clone(&host);
    folder(&paths, "sourcebook_storage_usage", move || host.storage_usage()).await
}

#[tauri::command]
pub(super) async fn sourcebook_data_dir_status(host: State<'_, Arc<Host>>, paths: State<'_, AppPaths>) -> Result<DataDirStatus, String> {
    let host = Arc::clone(&host);
    folder(&paths, "sourcebook_data_dir_status", move || Ok(host.data_dir_status())).await
}

#[tauri::command]
pub(super) async fn sourcebook_data_dir_set(
    host: State<'_, Arc<Host>>, paths: State<'_, AppPaths>, path: String, create_if_missing: bool,
) -> Result<DataDirStatus, String> {
    let host = Arc::clone(&host);
    folder(&paths, "sourcebook_data_dir_set", move || host.data_dir_set(&path, create_if_missing)).await
}

/// WP-0364 "Start new safety copy…": only while the safety copy belongs to another library or is
/// not available; the folder must be absent or empty; the old folder and mirror are left as they are.
#[tauri::command]
pub(super) async fn sourcebook_data_dir_start_new(
    host: State<'_, Arc<Host>>, paths: State<'_, AppPaths>, path: String, create_if_missing: bool,
) -> Result<DataDirStatus, String> {
    let host = Arc::clone(&host);
    folder(&paths, "sourcebook_data_dir_start_new", move || host.data_dir_start_new(&path, create_if_missing)).await
}

#[tauri::command]
pub(super) async fn sourcebook_data_dir_use_default(
    host: State<'_, Arc<Host>>, paths: State<'_, AppPaths>, create_if_missing: bool,
) -> Result<DataDirStatus, String> {
    let host = Arc::clone(&host);
    folder(&paths, "sourcebook_data_dir_use_default", move || host.data_dir_use_default(create_if_missing)).await
}

// ---- /agent/command ----

pub(super) fn serves(command: &str) -> bool {
    if command == facial_inference::COMMAND {
        return facial_inference::enabled(PROFILE.get().copied().unwrap_or(ProfileKind::Installed));
    }
    face_review::serves(command) || matches!(command, "sourcebook.task.list" | "sourcebook.task.save" | "sourcebook.job.resume" | "sourcebook.job.amend" | "sourcebook.job.file" | "sourcebook.frames.list" | "sourcebook.frames.evidence.list" | "sourcebook.frames.extract" | "sourcebook.frames.evidence.save" | "sourcebook.buckets.list" | "sourcebook.buckets.edit") || Host::serves(command)
}

/// Registry write and proof commands follow `actions_enabled` (command_mutation_gate).
pub(super) fn mutates(command: &str) -> bool {
    face_review::mutates(command) || matches!(command, "sourcebook.task.save" | "sourcebook.job.amend" | "sourcebook.job.file" | "sourcebook.frames.extract" | "sourcebook.frames.evidence.save" | "sourcebook.buckets.edit") || Host::mutates(command)
}

/// `sourcebook_commands` of `/agent/capabilities`: proof commands only on `--agent-headless`;
/// write and proof commands only while `actions_enabled`. No token, path or note text.
pub(super) fn capabilities(actions_enabled: bool) -> Value {
    let profile = PROFILE.get().copied().unwrap_or(ProfileKind::Installed);
    capabilities_for(profile, actions_enabled)
}

fn capabilities_for(profile: ProfileKind, actions_enabled: bool) -> Value {
    let mut list: Vec<Value> = Host::descriptors_for(profile, actions_enabled).into_iter()
        .map(|d| json!({"name": d.name, "effect": d.effect, "summary": d.summary})).collect();
    if facial_inference::enabled(profile) {
        list.push(json!({"name": facial_inference::COMMAND, "effect": "read", "summary": "Analyze a registered original in the opted-in Facial proof profile."}));
    }
    list.extend(face_review::descriptors(actions_enabled));
    list.push(json!({"name":"sourcebook.frames.evidence.list","effect":"read","summary":"Read local video leads and timeline links."}));
    if actions_enabled { list.push(json!({"name":"sourcebook.frames.evidence.save","effect":"write","summary":"Record dated or unresolved local footage evidence without changing the video."})); }
    list.push(json!({"name":"sourcebook.frames.list","effect":"read","summary":"Find local library videos."}));
    if actions_enabled { list.push(json!({"name":"sourcebook.frames.extract","effect":"write","summary":"Sample stills by library ID and time offset."})); }
    list.push(json!({"name":"sourcebook.buckets.list","effect":"read","summary":"List owned images, revisions and buckets."}));
    if actions_enabled { list.push(json!({"name":"sourcebook.buckets.edit","effect":"write","summary":"Edit Gallery buckets and file Sourcebook downloads."})); }
    list.push(json!({"name":"sourcebook.job.resume","effect":"read","summary":"Read subject requirements and bucket credits."}));
    list.push(json!({"name":"sourcebook.task.list","effect":"read","summary":"List named tasks and the current brief revision for one subject."}));
    if actions_enabled {
        list.push(json!({"name":"sourcebook.task.save","effect":"write","summary":"Start or resume a named task, edit instructions and goals, rename or adopt a brief. Use vv sourcebook start --person NAME [--group GROUP] for public research."}));
        list.push(json!({"name":"sourcebook.job.amend","effect":"write","summary":"Add a versioned target and bucket."}));
        list.push(json!({"name":"sourcebook.job.file","effect":"write","summary":"File a new accepted original against a target."}));
    }
    Value::Array(list)
}

/// HTTP status and body of a registry answer: 200 completed; BUSY and TOO_MANY (WP-0373) 429 with retry_after_ms (the
/// bridge adds Retry-After); NOT_PERMITTED 403; NOT_READY 503; any other error 422.
pub(super) fn answer(result: Result<Value, SbError>, operation: &str) -> (&'static str, String) {
    match result {
        Ok(result) => ("200 OK", json!({"status": "completed", "operation_id": operation, "result": result}).to_string()),
        Err(error) => {
            let status = match error.code {
                ErrorCode::Busy | ErrorCode::TooMany => "429 Too Many Requests",
                ErrorCode::NotPermitted => "403 Forbidden",
                ErrorCode::NotReady => "503 Service Unavailable",
                _ => "422 Unprocessable Entity",
            };
            let mut body = json!({"status": "failed", "error": error.message, "code": error.code});
            if let Some(ms) = error.retry_after_ms {
                body["retry_after_ms"] = json!(ms);
            }
            (status, body.to_string())
        }
    }
}

/// Runs on the bridge connection thread (never the window thread).
pub(super) fn bridge_dispatch(request: &Value, actor_verified: bool) -> (&'static str, String) {
    let operation = request["operation_id"].as_str().unwrap_or_default().to_owned();
    let host = crate::AGENT_APP_HANDLE.get().and_then(|app| app.try_state::<Arc<Host>>().map(|h| Arc::clone(&h)));
    let Some(host) = host else {
        return answer(Err(SbError::new(ErrorCode::NotReady, "VoxVulgi is still starting; try again in a moment.")), &operation);
    };
    if request["command"].as_str() == Some(facial_inference::COMMAND) {
        return answer(facial_inference::run(&host, &request["input"], actor_verified), &operation);
    }
    if matches!(request["command"].as_str(), Some("sourcebook.task.list" | "sourcebook.task.save" | "sourcebook.job.resume" | "sourcebook.job.amend" | "sourcebook.job.file")) {
        return answer(super::sourcebook_jobs::dispatch(&host, request, actor_verified), &operation);
    }
    if matches!(request["command"].as_str(), Some("sourcebook.frames.list" | "sourcebook.frames.evidence.list" | "sourcebook.frames.extract" | "sourcebook.frames.evidence.save")) {
        return answer(super::sourcebook_frames::dispatch(&host, request, actor_verified), &operation);
    }
    if let Some(name @ ("sourcebook.buckets.list" | "sourcebook.buckets.edit")) = request["command"].as_str() {
        let mut input = request["input"].clone();
        if name == "sourcebook.buckets.list" { input = json!({"action":"list"}); }
        if actor_verified || !input.is_object() || uuid::Uuid::parse_str(&operation).is_err() {
            return answer(Err(SbError::new(ErrorCode::NotPermitted, "Use a full bridge key and an operation UUID.")), &operation);
        }
        input["operation_id"] = json!(operation);
        return answer(super::sourcebook_buckets::run(&host, &input, request["actor_id"].as_str().unwrap_or("agent"), None)
            .map_err(SbError::invalid_input), &operation);
    }
    let command = CommandRequest {
        command: request["command"].as_str().unwrap_or_default().to_owned(),
        input: request["input"].clone(),
        operation_id: Some(operation.clone()),
        actor: request["actor_id"].as_str().unwrap_or("agent").to_owned(),
        actor_verified,
        surface: Surface::Bridge,
        cancel: CancelFlag::new(),
    };
    let result = if face_review::serves(&command.command) {
        face_review::dispatch(&host, &command)
    } else {
        host.dispatch(command)
    };
    answer(result, &operation)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn production_source(text: &str) -> &str {
        &text[..text.find("#[cfg(test)]\nmod tests").or_else(|| text.find("#[cfg(test)]\r\nmod tests")).unwrap_or(text.len())]
    }

    #[test]
    fn wp0359_sourcebook_invoke_uses_spawn_blocking() {
        let source = include_str!("sourcebook_commands.rs").replace("\r\n", "\n");
        let source = production_source(&source);
        let invoke = &source[source.find("pub(super) async fn sourcebook_invoke(").unwrap()..source.find("async fn folder<").unwrap()];
        let spawn = invoke.find("tauri::async_runtime::spawn_blocking(move || {").expect("spawn_blocking");
        let dispatch = invoke.find("host.dispatch(").expect("dispatch");
        assert!(spawn < dispatch, "the registry runs inside spawn_blocking");
        assert!(invoke.contains("crate::InvokeTimer::start_with_context(paths.inner().clone(), \"sourcebook_invoke\", request_id, span_id)"));
        assert!(invoke.contains("recorder.phase(phase, started.elapsed())"), "a phase row names the command");
        // Only two callers of the registry: the blocking worker above and the bridge thread.
        assert_eq!(source.matches(".dispatch(").count(), 2);
        let bridge = &source[source.find("pub(super) fn bridge_dispatch(").unwrap()..];
        assert!(bridge.contains("host.dispatch("));
        for other in [include_str!("surreal_desktop_mode.rs"), include_str!("lib.rs"), include_str!("surreal_desktop_bridge.rs")] {
            assert!(!other.contains("Host::dispatch") && !other.contains("host.dispatch("), "no other caller of Host::dispatch");
        }
        // The folder commands also run on blocking workers.
        let folder = &source[source.find("async fn folder<").unwrap()..];
        assert!(folder.contains("tauri::async_runtime::spawn_blocking(work)"));
    }

    #[test]
    fn wp0359_bridge_answers_codes_and_statuses() {
        let op = "6f1c1d0e-5a57-4d0b-9a61-0d3d4c1b2a90";
        let ok = answer(Ok(json!({"rev": 1})), op);
        assert_eq!(ok.0, "200 OK");
        assert_eq!(serde_json::from_str::<Value>(&ok.1).unwrap(), json!({"status": "completed", "operation_id": op, "result": {"rev": 1}}));
        let busy = answer(Err(SbError::new(ErrorCode::Busy, "Saving other changes.").with_retry_after(250)), op);
        assert_eq!(busy.0, "429 Too Many Requests");
        let body: Value = serde_json::from_str(&busy.1).unwrap();
        assert_eq!((body["code"].as_str(), body["retry_after_ms"].as_u64(), body["status"].as_str()), (Some("BUSY"), Some(250), Some("failed")));
        assert_eq!(crate::agent_bridge_guard::retry_after_seconds(busy.0, &busy.1), Some(1), "the bridge sends Retry-After");
        for (code, status) in [
            (ErrorCode::NotPermitted, "403 Forbidden"), (ErrorCode::NotReady, "503 Service Unavailable"), (ErrorCode::TooMany, "429 Too Many Requests"),
            (ErrorCode::RevConflict, "422 Unprocessable Entity"), (ErrorCode::InvalidInput, "422 Unprocessable Entity"),
            (ErrorCode::JournalFailed, "422 Unprocessable Entity"), (ErrorCode::StoreSlow, "422 Unprocessable Entity"),
        ] {
            let (got, body) = answer(Err(SbError::new(code, "Plain sentence.")), op);
            assert_eq!(got, status, "{code:?}");
            let body: Value = serde_json::from_str(&body).unwrap();
            assert_eq!((body["code"].as_str(), body["error"].as_str()), (Some(code.as_str()), Some("Plain sentence.")));
        }
        // No running app in a unit test: NOT_READY, 503.
        let request = json!({"command": "sourcebook.journal.status", "operation_id": op, "actor_id": "test.agent", "input": {}});
        assert_eq!(bridge_dispatch(&request, false).0, "503 Service Unavailable");
    }

    #[test]
    fn wp0373_only_an_explicit_installed_launch_provisions_a_job() {
        let args = ["desktop.exe".to_owned(), "--sourcebook-public-job".to_owned(), "agent-1".to_owned()];
        assert_eq!(public_job_seat(&args, Startup::Installed).unwrap().as_deref(), Some("agent-1"));
        assert_eq!(public_job_seat(&args[..1], Startup::Installed).unwrap(), None);
        assert!(public_job_seat(&args[..2], Startup::Installed).is_err());
        for hidden in [Startup::NormalCopy, Startup::InstalledProof] {
            assert!(public_job_seat(&args, hidden).is_err());
        }
        let mut bad = args.to_vec();
        bad.push("--safe-mode".into());
        assert!(public_job_seat(&bad, Startup::Installed).is_err());
        bad.pop();
        bad[2] = "../admin".into();
        assert!(public_job_seat(&bad, Startup::Installed).is_err());
    }

    #[test]
    fn wp0359_capabilities_list_sourcebook_commands_by_profile() {
        let names = |value: Value| value.as_array().unwrap().iter().map(|d| d["name"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        for profile in [ProfileKind::Installed, ProfileKind::InstalledProof] {
            let listed = names(capabilities_for(profile, true));
            assert!(!listed.contains(&"sourcebook.proof.hold_lock".to_owned()), "{profile:?}");
            assert!(listed.contains(&"sourcebook.note.set".to_owned()));
        }
        assert!(names(capabilities_for(ProfileKind::Headless, true)).contains(&"sourcebook.proof.hold_lock".to_owned()));
        let reads = capabilities_for(ProfileKind::Headless, false);
        assert!(reads.as_array().unwrap().iter().all(|d| d["effect"] == "read"));
        assert!(names(reads).contains(&"sourcebook.gallery.page".to_owned()));
        let listed = capabilities_for(ProfileKind::Headless, true);
        for entry in listed.as_array().unwrap() {
            assert_eq!(entry.as_object().unwrap().len(), 3, "{entry}");
        }
        assert_eq!(profile_kind(Startup::NormalCopy), ProfileKind::Headless);
        assert_eq!(profile_kind(Startup::InstalledProof), ProfileKind::InstalledProof);
        assert_eq!(profile_kind(Startup::Installed), ProfileKind::Installed);
        assert!(serves("sourcebook.gallery.page") && !mutates("sourcebook.gallery.page"));
        assert!(mutates("sourcebook.note.set") && mutates("sourcebook.item.hidden.set") && mutates("sourcebook.proof.hold_lock"));
        assert!(!serves("jobs_list"));
    }

    #[test]
    fn wp0364_start_upkeep_only_with_queue() {
        let source = include_str!("surreal_desktop_mode.rs").replace("\r\n", "\n");
        let publish = &source[source.find("
    fn publish(").unwrap()..source.find("
pub(super) fn run(").unwrap()];
        let safe_mode = publish.find("let safe_mode = self.queue.is_none();").expect("safe_mode");
        let upkeep = publish.find("if !safe_mode { self.sourcebook.start_upkeep(); }").expect("upkeep only where the queue runs");
        let background = publish.find("self.sourcebook.start_background();").unwrap();
        assert!(safe_mode < background && background < upkeep);
        assert_eq!(source.matches("start_upkeep()").count(), 1, "the only caller");
    }

    #[test]
    fn wp0364_start_new_window_command_registered() {
        let source = include_str!("surreal_desktop_mode.rs").replace("\r\n", "\n");
        let handler = &source[source.find(".invoke_handler(main_window_commands(tauri::generate_handler![").unwrap()..];
        let handler = &handler[..handler.find("]))").unwrap()];
        for command in ["sourcebook_commands::sourcebook_data_dir_start_new", "sourcebook_commands::sourcebook_data_dir_set",
            "sourcebook_commands::sourcebook_data_dir_use_default", "sourcebook_commands::sourcebook_data_dir_status"] {
            assert!(handler.contains(command), "{command}");
        }
        let own = include_str!("sourcebook_commands.rs").replace("\r\n", "\n");
        let own = production_source(&own);
        let start_new = &own[own.find("pub(super) async fn sourcebook_data_dir_start_new(").unwrap()..];
        assert!(start_new[..start_new.find("
}
").unwrap()].contains("folder(&paths, \"sourcebook_data_dir_start_new\""), "runs on a blocking worker");
        // The registry's new commands are listed by capabilities; writes only with actions enabled.
        let names = |value: Value| value.as_array().unwrap().iter().map(|d| d["name"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        let all = names(capabilities_for(ProfileKind::Installed, true));
        for name in ["sourcebook.restore.preview", "sourcebook.restore.run", "sourcebook.facial.preview", "sourcebook.facial.make",
            "sourcebook.removed.check", "sourcebook.pictures.hash", "sourcebook.run.status", "sourcebook.run.cancel"] {
            assert!(all.contains(&name.to_owned()), "{name}");
        }
        let reads = names(capabilities_for(ProfileKind::Installed, false));
        assert!(reads.contains(&"sourcebook.restore.preview".to_owned()) && !reads.contains(&"sourcebook.restore.run".to_owned()));
        assert!(mutates("sourcebook.facial.make") && !mutates("sourcebook.run.cancel"));
    }

    #[test]
    fn wp0367_capabilities_sourcebook_fetch() {
        let info = json!({"live": false, "client_name": "VoxVulgi/0.2.1 (personal archive)", "fixture_origins": ["http://127.0.0.1:5000/"], "limits": {"redirect_hops": 5}});
        let served = fetch_capabilities_of(Some(&info), ProfileKind::Headless, true, Some(false), None, true);
        assert_eq!((&served["fixture_origins"], &served["start_served"], &served["limits"], &served["paused"]), (&json!(["http://127.0.0.1:5000/"]), &json!(true), &info["limits"], &json!(false)));
        for (profile, workers) in [(ProfileKind::Installed, true), (ProfileKind::InstalledProof, true), (ProfileKind::Headless, false)] {
            assert_eq!(fetch_capabilities_of(Some(&info), profile, workers, Some(false), None, true)["start_served"], false, "{profile:?}");
        }
        let none = fetch_capabilities_of(None, ProfileKind::Headless, true, None, None, false);
        assert_eq!((&none["live"], &none["start_served"], &none["client_name"], &none["paused"]), (&json!(false), &json!(false), &json!("VoxVulgi/0.2.1 (personal archive)"), &Value::Null));
        // WP-0373: the operator's pause shows beside the fetch info; live stays false
        let paused = fetch_capabilities_of(Some(&info), ProfileKind::Headless, true, Some(true), None, true);
        assert_eq!((&paused["paused"], &paused["live"], &paused["start_served"]), (&json!(true), &json!(false), &json!(true)));
        assert!(include_str!("surreal_desktop_bridge.rs").contains("\"sourcebook_fetch\": super::sourcebook_commands::fetch_capabilities(),"));
    }

    #[test]
    fn wp0373_live_capability_uses_current_permission_and_pause() {
        for profile in [ProfileKind::Installed, ProfileKind::InstalledProof, ProfileKind::Headless] {
            for enabled in [None, Some(false), Some(true)] {
                for paused in [None, Some(false), Some(true)] {
                    let stale = json!({"live": enabled != Some(true), "fixture_origins": []});
                    let answer = fetch_capabilities_of(Some(&stale), profile, true, paused, enabled, true);
                    assert_eq!(answer["live"], profile == ProfileKind::Installed && enabled == Some(true) && paused == Some(false));
                    assert_eq!(answer["start_served"], false);
                    assert_eq!(fetch_capabilities_of(Some(&stale), profile, false, paused, enabled, true)["live"], false);
                    assert_eq!(fetch_capabilities_of(Some(&stale), profile, true, paused, enabled, false)["live"], false);
                }
            }
        }
    }
}
