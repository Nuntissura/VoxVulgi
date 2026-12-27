//! WP-0366: agent seats. The seat list `<profile root>/config/agent_seats.json` (names, SHA-256 of
//! each key, enabled, made time), the seat files `<profile root>/agent_seats/<seat>.json` that hand
//! a key to `vv`, the shared registry state the bridge verifies against, and the four window
//! commands of Options > Diagnostics > Agent seats (VV-0366-TD-002 to TD-007). No key or hash ever
//! leaves this module in an answer, a row or an error; VoxVulgi never reads a seat file back.

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, RwLock, RwLockWriteGuard};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::State;
use voxvulgi_engine::paths::AppPaths;

use crate::agent_bridge_guard::{self as guard, SeatLimiter, SeatRecord, SeatRegistry, MAX_ENABLED_SEATS, MAX_SEATS};

const RECORD_SCHEMA: &str = "voxvulgi.agent_seats.v1";
const SEAT_FILE_SCHEMA: &str = "voxvulgi.agent_seat.v1";
const DEFAULT_NAMES: [&str; MAX_SEATS] = ["agent-1", "agent-2", "agent-3", "agent-4"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecordState { NotLoaded, Ok, Missing, Unreadable }

pub(crate) struct SeatState {
    pub(crate) registry: SeatRegistry,
    pub(crate) state: RecordState,
    pub(crate) limiter: Arc<SeatLimiter>,
    poison_reported: bool,
}

impl SeatState {
    pub(crate) fn new(limiter: Arc<SeatLimiter>) -> Self {
        Self { registry: SeatRegistry::empty(), state: RecordState::NotLoaded, limiter, poison_reported: false }
    }
}

/// The one live seat state of the process: loaded in publish before the bridge starts.
pub(crate) static SEATS: LazyLock<RwLock<SeatState>> =
    LazyLock::new(|| RwLock::new(SeatState::new(Arc::new(SeatLimiter::new()))));

type Writer = Box<dyn Fn(&Path, &str) -> std::io::Result<()> + Send + Sync>;
type Trace = Box<dyn Fn(&'static str, Value, &'static str) + Send + Sync>;

/// What a seat change needs from outside: the profile, the file writer, the trace sink and the
/// clock. Tests inject their own.
pub(crate) struct SeatEnv {
    paths: AppPaths,
    write: Writer,
    trace: Trace,
    now_ms: Box<dyn Fn() -> i64 + Send + Sync>,
    safe_mode: bool,
}

impl SeatEnv {
    fn production(paths: &AppPaths, safe_mode: bool) -> Self {
        let trace_paths = paths.clone();
        Self {
            paths: paths.clone(),
            write: Box::new(|path: &Path, text: &str| voxvulgi_engine::persistence::atomic_write_text(path, text)),
            trace: Box::new(move |event: &'static str, details: Value, level: &'static str| {
                let _ = crate::append_diagnostics_trace_row_best_effort(&trace_paths, event, details, level);
            }),
            now_ms: Box::new(crate::now_epoch_ms_i64),
            safe_mode,
        }
    }

    fn record_path(&self) -> PathBuf {
        self.paths.config_dir().join("agent_seats.json")
    }

    fn seat_file(&self, seat: &str) -> PathBuf {
        self.paths.base_dir.join("agent_seats").join(format!("{seat}.json"))
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct SeatError {
    code: &'static str,
    message: &'static str,
}

const fn seat_error(code: &'static str, message: &'static str) -> SeatError {
    SeatError { code, message }
}

const SAFE_MODE: SeatError = seat_error("safe_mode", "Seat changes need normal mode. Seats can still read Sourcebook in Safe Mode.");
const BAD_NAME: SeatError = seat_error("bad_name", "A seat name starts with a lowercase letter and has 2 to 31 lowercase letters, digits or hyphens.");
const NAME_TAKEN: SeatError = seat_error("name_taken", "A seat with this name exists.");
const TOO_MANY_SEATS: SeatError = seat_error("too_many_seats", "4 seats exist and VoxVulgi keeps at most 4. Seats are not deleted; disable one you no longer use.");
const TOO_MANY_ENABLED: SeatError = seat_error("too_many_enabled", "3 seats are enabled and at most 3 may be. Disable one first.");
const UNKNOWN_SEAT: SeatError = seat_error("unknown_seat", "This seat is not known; reload the list.");
const RECORD_UNREADABLE: SeatError = seat_error("record_unreadable", "VoxVulgi could not read its seat list, so every seat key is refused and seats cannot be changed. The list is config/agent_seats.json in VoxVulgi's data folder; move that file aside, then this section starts a new list (no restart needed).");
const WRITE_FAILED: SeatError = seat_error("write_failed", "VoxVulgi could not save this change; nothing changed.");
const SEAT_NOT_MADE: SeatError = seat_error("seat_not_made", "The seat list could not be saved, so the seat was not made; its unused seat file is left in place and is never accepted.");
const KEY_NOT_SAVED: SeatError = seat_error("key_not_saved", "The new key could not be saved, so this seat's key no longer works; press New key again.");

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct SeatRow {
    seat: String,
    enabled: bool,
    created_at_ms: i64,
    seat_file: String,
    last_call_at_ms: Option<i64>,
    calls_last_minute: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct SeatsStatus {
    record_state: &'static str,
    safe_mode: bool,
    max_seats: usize,
    max_enabled: usize,
    next_name: Option<String>,
    seats: Vec<SeatRow>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct SeatDone {
    action: &'static str,
    seat: String,
    enabled: bool,
    seat_file: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct SeatChange {
    status: SeatsStatus,
    done: SeatDone,
}

/// One seat as stored in the list: exactly the four fields of VV-0358-TD-012.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredSeat {
    seat: String,
    key_sha256: String,
    enabled: bool,
    created_at_ms: i64,
}

#[derive(Serialize)]
struct StoredList {
    schema: &'static str,
    seats: Vec<StoredSeat>,
}

#[derive(Serialize)]
struct SeatFile<'a> {
    schema: &'static str,
    seat: &'a str,
    seat_key: &'a str,
    created_at_ms: i64,
}

/// The name rule is the key parser's own: a name is good when its key would parse.
pub(super) fn name_ok(name: &str) -> bool {
    let probe = format!("{}.{name}.{}", guard::SEAT_KEY_PREFIX, "0".repeat(64));
    guard::parse_seat_key(&probe).is_some_and(|key| key.seat == name)
}

fn parse_list(text: &str) -> Result<Vec<SeatRecord>, &'static str> {
    let value: Value = serde_json::from_str(text).map_err(|_| "not_json")?;
    let object = value.as_object()
        .filter(|object| object.len() == 2 && object.get("schema") == Some(&json!(RECORD_SCHEMA)))
        .ok_or("bad_schema")?;
    let seats = object.get("seats").and_then(Value::as_array).ok_or("bad_schema")?;
    let mut records: Vec<SeatRecord> = Vec::new();
    for seat in seats {
        let stored: StoredSeat = serde_json::from_value(seat.clone()).map_err(|_| "bad_seat")?;
        let hash_ok = stored.key_sha256.len() == 64
            && stored.key_sha256.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
        if !name_ok(&stored.seat) || !hash_ok || records.iter().any(|record| record.seat == stored.seat) {
            return Err("bad_seat");
        }
        records.push(SeatRecord { seat: stored.seat, key_sha256: stored.key_sha256, enabled: stored.enabled, created_at_ms: stored.created_at_ms });
    }
    if records.len() > MAX_SEATS || records.iter().filter(|record| record.enabled).count() > MAX_ENABLED_SEATS {
        return Err("too_many");
    }
    Ok(records)
}

/// The list file: `Ok(None)` when there is none; read only, never written here.
fn read_list(env: &SeatEnv) -> Result<Option<Vec<SeatRecord>>, &'static str> {
    match std::fs::read_to_string(env.record_path()) {
        Ok(text) => parse_list(&text).map(Some),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("not_json"),
    }
}

fn apply_read(state: &mut SeatState, env: &SeatEnv, read: Result<Option<Vec<SeatRecord>>, &'static str>) {
    let was = state.state;
    (state.registry, state.state) = match read {
        Ok(Some(records)) => (SeatRegistry::from_records(records), RecordState::Ok),
        Ok(None) => (SeatRegistry::empty(), RecordState::Missing),
        Err(reason) => {
            if was != RecordState::Unreadable {
                (env.trace)("agent_seats_unreadable", json!({"reason": reason}), "warn");
            }
            (SeatRegistry::empty(), RecordState::Unreadable)
        }
    };
}

/// The write guard; a poisoned lock refuses every change and writes one `poisoned` row.
fn write_guard<'a>(lock: &'a RwLock<SeatState>, env: &SeatEnv) -> Result<RwLockWriteGuard<'a, SeatState>, SeatError> {
    match lock.write() {
        Ok(guard) => Ok(guard),
        Err(poisoned) => {
            let mut state = poisoned.into_inner();
            if !state.poison_reported {
                state.poison_reported = true;
                (env.trace)("agent_seats_unreadable", json!({"reason": "poisoned"}), "warn");
            }
            Err(WRITE_FAILED)
        }
    }
}

/// Publish: reads the list once, before the bridge's listener starts (VV-0366-TD-005).
pub(super) fn load(paths: &AppPaths) {
    load_into(&SEATS, &SeatEnv::production(paths, false));
}

pub(crate) fn load_into(lock: &RwLock<SeatState>, env: &SeatEnv) {
    if let Ok(mut state) = write_guard(lock, env) {
        if state.state == RecordState::NotLoaded {
            apply_read(&mut state, env, read_list(env));
        }
    }
}

/// What the bridge verifies against: a copy of the registry (empty unless the list is `ok`) and
/// the shared limiter, taken under the read guard, which is dropped before the caller verifies.
pub(super) fn bridge_view() -> (SeatRegistry, Arc<SeatLimiter>) {
    bridge_view_of(&SEATS)
}

pub(crate) fn bridge_view_of(lock: &RwLock<SeatState>) -> (SeatRegistry, Arc<SeatLimiter>) {
    match lock.read() {
        Ok(state) if state.state == RecordState::Ok => (state.registry.clone(), Arc::clone(&state.limiter)),
        Ok(state) => (SeatRegistry::empty(), Arc::clone(&state.limiter)),
        Err(poisoned) => (SeatRegistry::empty(), Arc::clone(&poisoned.into_inner().limiter)),
    }
}

/// The trace-clear guard of `lib.rs` `diagnostics_trace_clear`: never clear a folder that holds the
/// seat list or the seat files, or is the seat-file folder itself.
pub(crate) fn holds_seat_files(dir: &Path) -> bool {
    dir.join("agent_seats.json").exists()
        || dir.join("agent_seats").exists()
        || dir.file_name().is_some_and(|name| name.eq_ignore_ascii_case("agent_seats"))
}

fn record_label(state: RecordState) -> &'static str {
    match state {
        RecordState::Ok => "ok",
        RecordState::Missing | RecordState::NotLoaded => "missing",
        RecordState::Unreadable => "unreadable",
    }
}

fn build_status(state: &SeatState, env: &SeatEnv) -> SeatsStatus {
    let records = state.registry.records();
    let unreadable = state.state == RecordState::Unreadable;
    let next_name = (!unreadable && records.len() < MAX_SEATS)
        .then(|| DEFAULT_NAMES.iter().find(|name| records.iter().all(|record| record.seat != **name)))
        .flatten()
        .map(|name| name.to_string());
    SeatsStatus {
        record_state: record_label(state.state),
        safe_mode: env.safe_mode,
        max_seats: MAX_SEATS,
        max_enabled: MAX_ENABLED_SEATS,
        next_name,
        seats: records.iter().map(|record| SeatRow {
            seat: record.seat.clone(),
            enabled: record.enabled,
            created_at_ms: record.created_at_ms,
            seat_file: super::sourcebook_tiles::display(&env.seat_file(&record.seat)),
            last_call_at_ms: state.limiter.last_call_wall_ms(&record.seat),
            calls_last_minute: state.limiter.calls_last_minute(&record.seat),
        }).collect(),
    }
}

fn unreadable_status(env: &SeatEnv) -> SeatsStatus {
    SeatsStatus {
        record_state: "unreadable", safe_mode: env.safe_mode, max_seats: MAX_SEATS, max_enabled: MAX_ENABLED_SEATS,
        next_name: None, seats: Vec::new(),
    }
}

/// `agent_seats_status`: loads a list not read yet, and reads an unreadable one again (read only),
/// so a damaged list moved aside gives `missing` on the next poll without a restart.
pub(crate) fn status_in(lock: &RwLock<SeatState>, env: &SeatEnv) -> SeatsStatus {
    if let Ok(state) = lock.read() {
        if matches!(state.state, RecordState::Ok | RecordState::Missing) {
            return build_status(&state, env);
        }
    }
    let Ok(mut state) = write_guard(lock, env) else { return unreadable_status(env) };
    if matches!(state.state, RecordState::NotLoaded | RecordState::Unreadable) {
        apply_read(&mut state, env, read_list(env));
    }
    build_status(&state, env)
}

pub(crate) enum SeatOp<'a> {
    Make(&'a str),
    SetEnabled(&'a str, bool),
    NewKey(&'a str),
}

fn new_key(seat: &str) -> String {
    format!("{}.{seat}.{}{}", guard::SEAT_KEY_PREFIX, uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple())
}

fn write_seat_file(env: &SeatEnv, seat: &str, key: &str, now: i64) -> std::io::Result<()> {
    let file = SeatFile { schema: SEAT_FILE_SCHEMA, seat, seat_key: key, created_at_ms: now };
    let text = serde_json::to_string_pretty(&file).map_err(std::io::Error::other)? + "\n";
    (env.write)(&env.seat_file(seat), &text)
}

fn write_list(env: &SeatEnv, records: &[SeatRecord]) -> std::io::Result<()> {
    let list = StoredList {
        schema: RECORD_SCHEMA,
        seats: records.iter().map(|record| StoredSeat {
            seat: record.seat.clone(), key_sha256: record.key_sha256.clone(),
            enabled: record.enabled, created_at_ms: record.created_at_ms,
        }).collect(),
    };
    let text = serde_json::to_string_pretty(&list).map_err(std::io::Error::other)? + "\n";
    (env.write)(&env.record_path(), &text)
}

/// A seat change under the write guard. Checks in the contract's order, then the write order:
/// make and New key write the seat file, then the list, then the registry; Enable and Disable
/// write the list, then the registry. The registry never changes before the list is saved.
pub(crate) fn change_in(lock: &RwLock<SeatState>, env: &SeatEnv, op: SeatOp<'_>) -> Result<SeatChange, SeatError> {
    if env.safe_mode {
        return Err(SAFE_MODE);
    }
    let mut state = write_guard(lock, env)?;
    if state.state == RecordState::NotLoaded {
        apply_read(&mut state, env, read_list(env));
    }
    if state.state == RecordState::Unreadable {
        return Err(RECORD_UNREADABLE);
    }
    let mut records = state.registry.records().to_vec();
    let enabled_now = records.iter().filter(|record| record.enabled).count();
    let seat = match op { SeatOp::Make(seat) | SeatOp::SetEnabled(seat, _) | SeatOp::NewKey(seat) => seat };
    let index = records.iter().position(|record| record.seat == seat);
    let action = match op {
        SeatOp::Make(_) => {
            if !name_ok(seat) {
                return Err(BAD_NAME);
            }
            if index.is_some() {
                return Err(NAME_TAKEN);
            }
            if records.len() >= MAX_SEATS {
                return Err(TOO_MANY_SEATS);
            }
            let (now, key) = ((env.now_ms)(), new_key(seat));
            write_seat_file(env, seat, &key, now).map_err(|_| WRITE_FAILED)?;
            records.push(SeatRecord {
                seat: seat.to_string(), key_sha256: guard::seat_key_sha256(&key),
                enabled: enabled_now < MAX_ENABLED_SEATS, created_at_ms: now,
            });
            write_list(env, &records).map_err(|_| SEAT_NOT_MADE)?;
            "made"
        }
        SeatOp::SetEnabled(_, enabled) => {
            let index = index.ok_or(UNKNOWN_SEAT)?;
            let action = if enabled { "enabled" } else { "disabled" };
            if records[index].enabled == enabled {
                return Ok(SeatChange { status: build_status(&state, env), done: done(env, action, &records[index]) });
            }
            if enabled && enabled_now >= MAX_ENABLED_SEATS {
                return Err(TOO_MANY_ENABLED);
            }
            records[index].enabled = enabled;
            write_list(env, &records).map_err(|_| WRITE_FAILED)?;
            action
        }
        SeatOp::NewKey(_) => {
            let index = index.ok_or(UNKNOWN_SEAT)?;
            let key = new_key(seat);
            write_seat_file(env, seat, &key, (env.now_ms)()).map_err(|_| WRITE_FAILED)?;
            records[index].key_sha256 = guard::seat_key_sha256(&key);
            write_list(env, &records).map_err(|_| KEY_NOT_SAVED)?;
            "new_key"
        }
    };
    let record = records.iter().find(|record| record.seat == seat).cloned().ok_or(WRITE_FAILED)?;
    state.registry = SeatRegistry::from_records(records);
    state.state = RecordState::Ok;
    (env.trace)("agent_seat_changed", json!({"seat": seat, "action": action}), "info");
    Ok(SeatChange { status: build_status(&state, env), done: done(env, action, &record) })
}

fn done(env: &SeatEnv, action: &'static str, record: &SeatRecord) -> SeatDone {
    SeatDone {
        action, seat: record.seat.clone(), enabled: record.enabled,
        seat_file: super::sourcebook_tiles::display(&env.seat_file(&record.seat)),
    }
}

/// The explicit public-job launch runs before publication. No key is read, replaced or enabled here.
fn provision_in(lock: &RwLock<SeatState>, env: &SeatEnv, seat: &str) -> Result<(), SeatError> {
    if env.safe_mode { return Err(SAFE_MODE); }
    if !name_ok(seat) { return Err(BAD_NAME); }
    let status = status_in(lock, env);
    if status.record_state == "unreadable" { return Err(RECORD_UNREADABLE); }
    let file = match std::fs::symlink_metadata(env.seat_file(seat)) {
        Ok(meta) if meta.is_file() => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        _ => return Err(WRITE_FAILED),
    };
    if let Some(row) = status.seats.iter().find(|row| row.seat == seat) {
        if !row.enabled { return Err(seat_error("disabled", "This seat is disabled.")); }
        return if file { Ok(()) } else { Err(seat_error("missing", "The seat file is missing.")) };
    }
    if file { return Err(seat_error("orphan", "A seat file already exists outside the seat list.")); }
    if status.seats.iter().filter(|row| row.enabled).count() >= MAX_ENABLED_SEATS { return Err(TOO_MANY_ENABLED); }
    change_in(lock, env, SeatOp::Make(seat)).map(|_| ())
}

pub(super) fn provision(paths: &AppPaths, seat: &str) -> Result<(), voxvulgi_sourcebook_host::SbError> {
    use voxvulgi_sourcebook_host::{ErrorCode, SbError};
    provision_in(&SEATS, &SeatEnv::production(paths, false), seat)
        .map_err(|error| SbError::new(ErrorCode::NotPermitted, error.message))
}

fn window_env(state: &crate::AppState) -> SeatEnv {
    SeatEnv::production(&state.paths, state.safe_mode_enabled.load(std::sync::atomic::Ordering::SeqCst))
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, SeatError> + Send + 'static) -> Result<T, SeatError> {
    tauri::async_runtime::spawn_blocking(work).await.map_err(|_| WRITE_FAILED)?
}

#[tauri::command]
pub(super) async fn agent_seats_status(state: State<'_, crate::AppState>) -> Result<SeatsStatus, SeatError> {
    let env = window_env(&state);
    blocking(move || Ok(status_in(&SEATS, &env))).await
}

#[tauri::command]
pub(super) async fn agent_seat_make(state: State<'_, crate::AppState>, seat: String) -> Result<SeatChange, SeatError> {
    let env = window_env(&state);
    blocking(move || change_in(&SEATS, &env, SeatOp::Make(&seat))).await
}

#[tauri::command]
pub(super) async fn agent_seat_set_enabled(state: State<'_, crate::AppState>, seat: String, enabled: bool) -> Result<SeatChange, SeatError> {
    let env = window_env(&state);
    blocking(move || change_in(&SEATS, &env, SeatOp::SetEnabled(&seat, enabled))).await
}

#[tauri::command]
pub(super) async fn agent_seat_new_key(state: State<'_, crate::AppState>, seat: String) -> Result<SeatChange, SeatError> {
    let env = window_env(&state);
    blocking(move || change_in(&SEATS, &env, SeatOp::NewKey(&seat))).await
}

#[cfg(test)]
#[path = "agent_seats_tests.rs"]
mod tests;
