use std::{
    sync::{Arc, Mutex, MutexGuard, OnceLock},
    thread::{self, JoinHandle},
};

use serde_json::{json, Value};
use tauri::Manager;
use voxvulgi_engine::{paths::AppPaths, surreal_trial::SurrealTrial, tools};

use crate as desktop;

type Reply = (&'static str, String);

#[derive(Default)]
struct VerificationFlight {
    id: u64,
    request_count: u64,
    closing: bool,
    worker: Option<JoinHandle<Result<(), String>>>,
    result: Option<Result<(), String>>,
}

fn flight() -> MutexGuard<'static, VerificationFlight> {
    static FLIGHT: OnceLock<Mutex<VerificationFlight>> = OnceLock::new();
    FLIGHT
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn join(worker: JoinHandle<Result<(), String>>) -> Result<(), String> {
    worker.join().unwrap_or_else(|_| Err("Copied provider verification worker panicked".into()))
}

impl VerificationFlight {
    fn collect_finished(&mut self) {
        if self.worker.as_ref().is_some_and(JoinHandle::is_finished) {
            if let Some(worker) = self.worker.take() {
                self.result = Some(join(worker));
            }
        }
    }

    fn status(&self) -> Value {
        json!({
            "flight_id": self.id,
            "worker_active": self.worker.is_some(),
            "request_count": self.request_count,
        })
    }
}

fn reply(status: &'static str, body: Value) -> Reply {
    (status, body.to_string())
}

fn target() -> Result<(Arc<SurrealTrial>, AppPaths), Reply> {
    if !desktop::agent_bridge_state().lock().unwrap_or_else(std::sync::PoisonError::into_inner).agent_headless {
        return Err(reply("403 Forbidden", json!({"error":"Provider verification is headless-only"})));
    }
    let app = desktop::AGENT_APP_HANDLE.get().ok_or_else(||
        reply("503 Service Unavailable", json!({"error":"VoxVulgi is still starting"})))?;
    if app.try_state::<super::DesktopQueue>().is_some() {
        return Err(reply("409 Conflict", json!({"error":"Provider verification needs a headless launch without queue workers (Safe Mode)"})));
    }
    let store = app.try_state::<Arc<SurrealTrial>>().ok_or_else(||
        reply("503 Service Unavailable", json!({"error":"Copied store unavailable"})))?;
    let paths = app.try_state::<AppPaths>().ok_or_else(||
        reply("503 Service Unavailable", json!({"error":"Copied profile unavailable"})))?;
    Ok((store.inner().clone(), paths.inner().clone()))
}

pub(super) fn start(body: &str) -> Reply {
    let Ok(request) = serde_json::from_str::<Value>(body) else {
        return reply("400 Bad Request", json!({"error":"Invalid verification request"}));
    };
    let token = request["bridge_token"].as_str();
    if token.is_none() || token != desktop::AGENT_UI_ACTION_TOKEN.get().map(String::as_str) {
        return reply("403 Forbidden", json!({"error":"Invalid bridge token"}));
    }
    if !request["operation_id"].as_str().is_some_and(|value| uuid::Uuid::parse_str(value).is_ok())
        || request["actor_id"].as_str().is_none_or(|actor| actor.is_empty() || actor.len() > 80)
    {
        return reply("400 Bad Request", json!({"error":"Provide an actor ID and unique operation UUID"}));
    }
    let (store, paths) = match target() {
        Ok(target) => target,
        Err(response) => return response,
    };
    let mut flight = flight();
    if flight.closing {
        return reply("409 Conflict", json!({"error":"VoxVulgi is closing"}));
    }
    flight.collect_finished();
    flight.request_count = flight.request_count.saturating_add(1);
    let status = if flight.worker.is_some() {
        "joined_flight"
    } else {
        let worker = thread::Builder::new().name("voxvulgi-copied-provider-verify".into())
            .spawn(move || tools::probe_trial_youtube_po_provider(&paths, &store).map_err(|error| error.to_string()));
        let worker = match worker {
            Ok(worker) => worker,
            Err(error) => return reply("500 Internal Server Error", json!({"error":error.to_string()})),
        };
        flight.id = flight.id.saturating_add(1);
        flight.result = None;
        flight.worker = Some(worker);
        "verification_requested"
    };
    let mut response = flight.status();
    response["status"] = json!(status);
    reply("202 Accepted", response)
}

pub(super) fn status() -> Reply {
    let (_, paths) = match target() {
        Ok(target) => target,
        Err(response) => return response,
    };
    let mut flight = flight();
    flight.collect_finished();
    let progress = tools::youtube_po_provider_verification_progress(&paths).map(|progress| json!({
        "phase":progress.phase,
        "state":progress.state,
        "files_completed":progress.files_completed,
        "bytes_completed":progress.bytes_completed,
    }));
    reply("200 OK", json!({
        "progress":progress,
        "status":flight.result.as_ref().map(|result| json!({
            "ready":result.is_ok(),
            "error":result.as_ref().err(),
        })),
        "bridge_flight":flight.status(),
    }))
}

pub(super) fn shutdown() {
    let worker = {
        let mut flight = flight();
        flight.closing = true;
        flight.worker.take()
    };
    if let Some(worker) = worker {
        let _ = join(worker);
    }
}
