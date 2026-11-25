use serde_json::{json, Value};
use std::{path::Path, sync::OnceLock};
use tauri::{Emitter, Manager};
use voxvulgi_engine::surreal_trial::SurrealTrial;
use voxvulgi_engine::surreal_trial_workers::SurrealTrialWorkers;

static TRIAL: OnceLock<SurrealTrial> = OnceLock::new();
#[cfg(not(feature = "surreal_desktop_build"))]
static WORKERS: OnceLock<SurrealTrialWorkers> = OnceLock::new();

pub(super) fn active() -> bool {
    TRIAL.get().is_some()
}

#[cfg(not(feature = "surreal_desktop_build"))]
pub(super) fn catalog() -> Value {
    json!({
        "profile": "surrealdb_trial",
        "profile_root": super::AGENT_BRIDGE_FILES_DIR.get(),
        "commands": ["queue.enqueue", "queue.priority", "queue.prioritize", "job.inspect",
                     "job.retry", "job.claim_trial", "playlists.list", "playlists.items", "view.select",
                     "workers.status", "workers.enqueue_video", "workers.enqueue_images", "workers.pause", "workers.cancel",
                     "workers.enqueue_provider", "workers.refresh_provider"],
        "queue_mode": "held",
        "provider_auth_option": {
            "input": "auth_required",
            "providers": ["instagram", "tiktok"],
            "instagram_session": "secrets/subscriptions/instagram/_global.cookie.txt",
            "tiktok_session": "secrets/tiktok_trial.cookies.txt"
        },
        "download_workers": WORKERS.get().is_some()
    })
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn id(input: &Value) -> Result<&str, String> {
    input["id"].as_str().filter(|id| !id.is_empty() && id.len() <= 128)
        .ok_or_else(|| "Provide an exact record ID".into())
}

#[cfg(not(feature = "surreal_desktop_build"))]
fn execute(command: &str, input: Value) -> Result<Value, String> {
    let store = TRIAL.get().ok_or("Trial is still starting")?;
    match command {
        "view.select" => {
            let page = input["page"].as_str().filter(|page| matches!(*page, "singles" | "playlists" | "jobs" | "workers"))
                .ok_or("Unknown trial view")?;
            let app = super::AGENT_APP_HANDLE.get().ok_or("Trial window is unavailable")?;
            app.emit("surreal-trial-view", page).map_err(|_| "Could not select trial view")?;
            Ok(json!({"page":page}))
        }
        "workers.status" => {
            let mut result = if WORKERS.get().is_some() {
                store.trial_worker_jobs()?
            } else {
                json!({"jobs":[],"paused":true})
            };
            result["enabled"] = json!(WORKERS.get().is_some());
            result["provider_enabled"] = json!(WORKERS.get().is_some_and(SurrealTrialWorkers::providers_enabled));
            result["fixture_enabled"] = json!(WORKERS.get().is_some_and(SurrealTrialWorkers::fixtures_enabled));
            Ok(result)
        }
        "workers.enqueue_video" | "workers.enqueue_images" => {
            let workers = WORKERS.get().ok_or("The trial download workers are disabled")?;
            let urls = serde_json::from_value(input["urls"].clone()).map_err(|_| "Provide a list of URLs")?;
            if command == "workers.enqueue_video" {
                workers.enqueue_video(urls)
            } else {
                workers.enqueue_images(urls)
            }
        }
        "workers.pause" => {
            let workers = WORKERS.get().ok_or("The trial download workers are disabled")?;
            let paused = input["paused"].as_bool().ok_or("Supply the intended pause state")?;
            workers.set_paused(paused)?;
            Ok(json!({"paused":paused}))
        }
        "workers.enqueue_provider" | "workers.refresh_provider" => {
            let workers = WORKERS.get().ok_or("The trial download workers are disabled")?;
            let provider = input["provider"].as_str().ok_or("Provide a provider name")?;
            let url = input["url"].as_str().ok_or("Provide an exact provider URL")?;
            let auth_required = match input.get("auth_required") {
                Some(value) => value.as_bool().ok_or("Provide a boolean sign-in requirement")?,
                None => false,
            };
            if command == "workers.refresh_provider" {
                workers.enroll_provider_refresh(provider, url, auth_required)
            } else {
                workers.enqueue_provider(provider, url, auth_required)
            }
        }
        "workers.cancel" => {
            WORKERS.get().ok_or("The trial download workers are disabled")?;
            Ok(json!({"canceled":store.cancel_trial_work(id(&input)?)?}))
        }
        "queue.enqueue" => {
            let urls: Vec<String> = serde_json::from_value(input["urls"].clone())
                .map_err(|_| "Provide a list of URLs")?;
            if urls.len() > 500 || urls.iter().any(|url| url.len() > 2048) {
                return Err("Supply at most 500 URLs of at most 2048 bytes each".into());
            }
            store.enqueue_urls(urls)
        }
        "queue.priority" => store.priority(),
        "queue.prioritize" => {
            let ids: Vec<String> = serde_json::from_value(input["ids"].clone())
                .map_err(|_| "Provide exact job IDs")?;
            store.set_priority(ids)
        }
        "job.inspect" => store.inspect_job(id(&input)?),
        "job.retry" => store.retry(id(&input)?),
        "job.claim_trial" => store.claim_for_trial(id(&input)?),
        "playlists.list" => store.playlists(),
        "playlists.items" => store.playlist_items(id(&input)?,
            input["limit"].as_u64().unwrap_or(50).min(100) as usize,
            input["offset"].as_u64().unwrap_or(0).min(1_000_000) as usize),
        _ => Err("Unsupported SurrealDB trial command".into()),
    }
}

#[cfg(not(feature = "surreal_desktop_build"))]
#[tauri::command]
async fn surreal_trial_command(command: String, input: Value) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || execute(&command, input))
        .await.map_err(|_| "Trial command worker stopped".to_string())?
}

#[cfg(not(feature = "surreal_desktop_build"))]
pub(super) fn handle_command(body: &str) -> (&'static str, String) {
    let request: Value = match serde_json::from_str(body) {
        Ok(value) => value,
        Err(_) => return ("400 Bad Request", json!({"error":"Invalid request"}).to_string()),
    };
    let token = request["bridge_token"].as_str();
    if token.is_none() || token != super::AGENT_UI_ACTION_TOKEN.get().map(String::as_str) {
        return ("403 Forbidden", json!({"error":"Invalid bridge token"}).to_string());
    }
    let command = request["command"].as_str().unwrap_or_default();
    let actor = request["actor_id"].as_str().unwrap_or_default();
    let operation = request["operation_id"].as_str().unwrap_or_default();
    if actor.is_empty() || actor.len() > 80 || uuid::Uuid::parse_str(operation).is_err() {
        return ("400 Bad Request", json!({"error":"Provide an actor ID and a unique operation UUID"}).to_string());
    }
    match execute(command, request["input"].clone()) {
        Ok(result) => ("200 OK", json!({"status":"completed","operation_id":operation,"result":result}).to_string()),
        Err(error) => ("422 Unprocessable Entity", json!({"status":"failed","error":error}).to_string()),
    }
}

pub(super) fn overlaps(a: &Path, b: &Path) -> bool {
    let a = a.to_string_lossy().to_lowercase();
    let b = b.to_string_lossy().to_lowercase();
    a == b || a.strip_prefix(&b).is_some_and(|s| s.starts_with(std::path::MAIN_SEPARATOR))
        || b.strip_prefix(&a).is_some_and(|s| s.starts_with(std::path::MAIN_SEPARATOR))
}

#[cfg(not(feature = "surreal_desktop_build"))]
pub(super) fn run(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    if !args.iter().any(|arg| arg == "--agent-headless") {
        return Err("SurrealDB trial requires --agent-headless and an isolated profile".into());
    }
    let worker_origin = args.iter().any(|arg| arg == "--surreal-trial-workers")
        .then(|| std::env::var("VOXVULGI_TRIAL_MEDIA_ORIGIN")
            .map_err(|_| "Download workers require an owned local fixture origin"))
        .transpose()?;
    let providers = args.iter().any(|arg| arg == "--surreal-trial-providers");
    let mut context = tauri::generate_context!();
    let mut window = context.config().app.windows.first().ok_or("Missing main window")?.clone();
    window.url = tauri::WebviewUrl::App("surreal_trial.html".into());
    window.title = "VoxVulgi".into();
    window.create = true;
    context.config_mut().app.windows.clear();
    tauri::Builder::default()
        .setup(move |app| {
            let default = app.path().app_data_dir()?;
            let profile = super::resolve_agent_headless_base_dir(default.clone(), true)?.canonicalize()?;
            for protected in [default, app.path().app_local_data_dir()?] {
                let protected = protected.canonicalize().unwrap_or(protected);
                if overlaps(&profile, &protected) {
                    return Err("SurrealDB trial profile overlaps application data".into());
                }
            }
            let webview = profile.join("webview");
            std::fs::create_dir_all(&webview)?;
            let webview = webview.canonicalize()?;
            if !webview.starts_with(&profile) {
                return Err("Trial WebView must stay inside the trial profile".into());
            }
            if let Some(configured) = std::env::var_os("WEBVIEW2_USER_DATA_FOLDER") {
                if Path::new(&configured).canonicalize()? != webview {
                    return Err("Trial WebView override must match the isolated profile".into());
                }
            }
            let store = SurrealTrial::connect(&profile)?;
            store.recover()?;
            TRIAL.set(store).map_err(|_| "Trial already started")?;
            let _ = super::AGENT_APP_HANDLE.set(app.handle().clone());
            let window = tauri::WebviewWindowBuilder::from_config(app, &window)?
                .data_directory(webview)
                .build()?;
            super::hide_agent_headless_window(&window)?;
            {
                let mut state = super::agent_bridge_state().lock().unwrap();
                state.agent_headless = true;
                state.current_page = "surreal_trial".into();
            }
            if worker_origin.is_some() || providers {
                let store = TRIAL.get().ok_or("Trial is still starting")?;
                WORKERS.set(SurrealTrialWorkers::start(store, &profile, worker_origin.as_deref(), providers)?)
                    .map_err(|_| "Trial workers already started")?;
            }
            super::spawn_agent_bridge(&profile);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![surreal_trial_command])
        .build(context)?
        .run(|_, event| {
            if matches!(event, tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit) {
                if let Some(workers) = WORKERS.get() {
                    workers.stop();
                }
            }
        });
    Ok(())
}
