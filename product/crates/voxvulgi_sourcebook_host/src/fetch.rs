//! Engine fetch and capture ports, explicit picture jobs and startup repair.

use std::{collections::HashMap, net::SocketAddr, path::{Path, PathBuf}};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use voxvulgi_adopt::{fetched, fetched_repair, AdoptHost};
use voxvulgi_engine::paths::free_space_available_bounded;
use voxvulgi_engine::sourcebook_fetch_port;
use voxvulgi_journal::{Journal, Line};
use voxvulgi_kernel::fetch::{CaptureInput, CapturePort, CaptureStep, Captured, FetchStop, StopReason};
use voxvulgi_kernel::{now_ms, CancelFlag, EntryKind, ErrorCode, SbError, StorePort};

use crate::{adopt::HostAdopt, CommandRequest, Host, ProfileKind};
pub use voxvulgi_gates::parse_fixture_origins;

/// What the shell hands `Host::install_fetch`: the app version, the fixture origins and the crash harness's observer.
pub struct FetchSetup { pub app_version: String, pub fixture_origins: Vec<SocketAddr>, pub observer: Option<Arc<dyn Fn(CaptureStep) + Send + Sync>> }

/// Jobs store [initial journal seq, pictures stored, second finds].
#[derive(Default)]
pub(crate) struct FetchState { pub(crate) fetcher: Mutex<Option<Arc<voxvulgi_gates::Fetcher>>>, unfinished: AtomicBool, pub(crate) jobs: Mutex<HashMap<String, [u64; 3]>>, pub(crate) paused: voxvulgi_toolbox::PauseSeen }

struct Capture(Arc<Host>, Option<Arc<dyn Fn(CaptureStep) + Send + Sync>>);

fn last_seq(host: &Host) -> u64 { host.journal().and_then(|j| j.last()).map_or(0, |a| a.seq) }
fn plain(out: Result<Captured, String>) -> Result<(), String> { match out? { Captured::Stopped(stop) => Err(stop.sentence), _ => Ok(()) } }
fn not_ready(sentence: impl Into<String>) -> SbError { SbError::new(ErrorCode::NotReady, sentence) }

impl CapturePort for Capture {
    fn measure_picture(&self, item: &mut Value, bytes: &[u8]) { voxvulgi_pictures::review::measure(item, bytes); }
    fn picture_budget(&self, run: &Value) -> Result<(), String> { voxvulgi_pictures::budget(self.0.port(), run).map_err(|e| e.message) }
    fn picture_sent(&self, run: &Value) -> Result<(), String> { voxvulgi_pictures::charge(self.0.port(), run).map_err(|e| e.message) }
    fn picture_update(&self, run: &Value, items: &mut Value, index: usize) -> Result<(), String> {
        let sync = crate::subjects::HostSync(&self.0, run["actor"].as_str().unwrap_or_default(), run["verified"] == true, Default::default());
        voxvulgi_pictures::record(self.0.port(), &sync, run, items, index).map_err(|e| e.message)
    }
    fn ready(&self) -> Result<(), FetchStop> { fetched::ready(&HostAdopt(&self.0, "voxvulgi".into())) }
    fn app_data(&self) -> PathBuf { self.0.paths.base_dir.clone() }
    fn store_root(&self) -> PathBuf { let root = crate::journal_service::data_root(&self.0.paths); std::fs::canonicalize(&root).unwrap_or(root) }
    fn place(&self, input: &CaptureInput<'_>) -> Result<Captured, String> {
        let _flight = self.0.enter_command().map_err(|e| e.message)?;
        self.0.fetch.jobs.lock().unwrap_or_else(|p| p.into_inner()).entry(input.job_id.to_owned()).or_insert([last_seq(&self.0), 0, 0]);
        let out = fetched::place(&HostAdopt(&self.0, "voxvulgi".into()), input, &|step| self.observe(step));
        let at = match &out { Ok(Captured::Placed { .. }) => 1, Ok(Captured::SecondFind { .. }) => 2, _ => return out };
        self.0.fetch.jobs.lock().unwrap_or_else(|p| p.into_inner()).get_mut(input.job_id).map(|c| c[at] += 1);
        out
    }
    fn settle(&self, input: &CaptureInput<'_>, save_id: &str, item_id: &str) -> Result<(), String> { plain(fetched::settle(&HostAdopt(&self.0, "voxvulgi".into()), input, save_id, item_id, &|step| self.observe(step))) }
    fn refused(&self, input: &CaptureInput<'_>, save_id: &str, reason: &str) -> Result<(), String> { plain(fetched::refused(&HostAdopt(&self.0, "voxvulgi".into()), input, save_id, reason, reason == "removed by the operator")) }
    fn observe(&self, step: CaptureStep) { if let Some(observer) = &self.1 { observer(step) } }
    /// One checkpoint when a line was appended since the job's first capture (decision checkpoint).
    fn job_end(&self, job_id: &str) -> Result<(), String> {
        let first = self.0.fetch.jobs.lock().unwrap_or_else(|p| p.into_inner()).get(job_id).map(|c| c[0]);
        if first.is_some_and(|first| last_seq(&self.0) > first) { HostAdopt(&self.0, "voxvulgi".into()).checkpoint().map_err(|e| e.message) } else { Ok(()) }
    }
}

/// `Host::install_fetch`: builds the Fetcher and the adapter, installs both into the engine, writes `sourcebook_fetch_installed`.
pub(crate) fn install(host: &Arc<Host>, setup: FetchSetup) -> Result<Value, String> {
    let paths = host.paths.clone();
    let free_bytes = Arc::new(move |path: &Path| {
        let root = if path == paths.base_dir { path.to_owned() } else { crate::journal_service::data_root(&paths) };
        free_space_available_bounded(&[root], Duration::from_secs(3)).pop().flatten()
    });
    let (origins, client_name) = (setup.fixture_origins.len(), voxvulgi_gates::client_name(&setup.app_version));
    let config = voxvulgi_gates::FetchConfig { app_version: setup.app_version, fixture_origins: setup.fixture_origins, data_root: crate::journal_service::data_root(&host.paths), db_root: host.paths.base_dir.clone(), free_bytes };
    let me = Arc::downgrade(host);
    let trace = Arc::new(move |event: &str, mut row: Value| {
        let Some(host) = me.upgrade() else { return };
        if event == "sourcebook_fetch_job" {
            let counts = host.fetch.jobs.lock().unwrap_or_else(|p| p.into_inner()).remove(row["job_id"].as_str().unwrap_or_default()).unwrap_or_default();
            (row["pictures_stored"], row["second_finds"]) = (json!(counts[1]), json!(counts[2]));
        }
        host.emit(event, row, if event == "sourcebook_fetch_stop" { "warn" } else { "info" });
    });
    let build = if host.profile == ProfileKind::Installed { voxvulgi_gates::Fetcher::new_live } else { voxvulgi_gates::Fetcher::new };
    let built = build(config, Arc::clone(&host.store) as Arc<dyn StorePort + Send + Sync>, trace).map(Arc::new);
    host.emit("sourcebook_fetch_installed", json!({"live": built.is_ok() && host.fetch_live_enabled() == Some(true) && host.fetch_paused() == Some(false), "client_name": client_name, "fixture_origins": origins, "error": built.as_ref().err()}), if built.is_ok() { "info" } else { "warn" });
    let fetcher = built?;
    *host.fetch.fetcher.lock().unwrap_or_else(|p| p.into_inner()) = Some(Arc::clone(&fetcher));
    sourcebook_fetch_port::install(sourcebook_fetch_port::SourcebookPorts { fetch: fetcher.clone(), capture: Arc::new(Capture(Arc::clone(host), setup.observer)) });
    Ok(fetcher.info())
}

/// Saves on, the safety copy bound or adopted, the last start's capture check finished (HostAdopt::capture_ready).
pub(crate) fn capture_ready(host: &Host) -> Result<(), SbError> {
    crate::restore_host::saves_on(host)?;
    if !matches!(crate::binding::binding(host).state, "bound" | "adopted") { return Err(not_ready("Sourcebook saves need this library's own safety copy; check the safety copy in Options.")); }
    if host.fetch.unfinished.load(Ordering::SeqCst) { return Err(not_ready("The capture check of the last start did not finish; restart VoxVulgi to finish it.")); }
    Ok(())
}

pub(crate) fn read_ready(host: &Host) -> Result<(), SbError> { if !host.queue_runs.load(Ordering::SeqCst) { return Err(not_ready("Sourcebook page reads need the job queue; start VoxVulgi without Safe Mode.")); } crate::restore_host::saves_on(host).map_err(|e| not_ready(e.message)) }
pub(crate) fn toolbox(host: &Host, sync: &dyn voxvulgi_subjects::SyncHost, name: &str, input: &Value, window: bool, cancel: &CancelFlag) -> Result<Value, SbError> {
    let fetcher = host.fetch.fetcher.lock().unwrap_or_else(|p| p.into_inner()).clone(); // the lock is released before the command runs
    let mut answer = voxvulgi_toolbox::dispatch(host.port(), sync, name, input, window, cancel, &voxvulgi_toolbox::Tools { fetch: fetcher.as_deref().map(|f| f as &dyn voxvulgi_kernel::fetch::FetchPort), extract: voxvulgi_engine::image_batch::page_pictures, trace: &|event, row| host.emit(event, row, if event == "sourcebook_page_record_lost" { "warn" } else { "info" }), ready: &|| read_ready(host), paused: Some(&host.fetch.paused) })?;
    if name == voxvulgi_toolbox::FETCH_STATE && host.profile == ProfileKind::Installed {
        answer["live_supported"] = json!(true);
        answer["live_enabled"] = json!(voxvulgi_kernel::fetch::live_enabled(host.port())?);
        answer["live_ready"] = json!(fetcher.is_some() && read_ready(host).is_ok());
    }
    Ok(answer)
}

pub(crate) fn pictures(host: &Host, request: &CommandRequest, input: &Value, actor: &str, window: bool) -> Result<Value, SbError> {
    let fetcher = host.fetch.fetcher.lock().unwrap_or_else(|p| p.into_inner()).clone().ok_or_else(|| not_ready("Sourcebook fetching is unavailable."))?;
    read_ready(host)?;
    fetched::ready(&HostAdopt(host, "voxvulgi".into())).map_err(|s| not_ready(s.sentence))?;
    let sync = crate::subjects::HostSync(host, actor, request.actor_verified, Default::default());
    voxvulgi_pictures::start(host.port(), &sync, input, window, &request.operation_id.as_deref().unwrap_or_default().trim().to_ascii_lowercase(),
        |url| fetcher.check_start(url).map(|_| ()), |run| host.store.sourcebook_pictures_start(run))
}

/// `sourcebook.fetch.start`: the refusals of decision trigger in order (the disk stop before the enqueue, which commits), then the job.
pub(crate) fn start(host: &Host, _request: &CommandRequest, input: &Value) -> Result<Value, SbError> {
    if host.profile != ProfileKind::Headless { return Err(SbError::new(ErrorCode::NotPermitted, "This version starts Sourcebook fetch jobs only on an isolated test profile with fixture hosts.")); }
    let url = input["source_url"].as_str().ok_or_else(|| SbError::invalid_input("Send source_url, the http or https link of the source."))?;
    let max_pages = if input["max_pages"].is_null() { Some(20) } else { input["max_pages"].as_u64().filter(|n| (1..=200).contains(n)) };
    let max_pages = max_pages.ok_or_else(|| SbError::invalid_input("max_pages must be a whole number from 1 to 200."))? as usize;
    let fetcher = host.fetch.fetcher.lock().unwrap_or_else(|p| p.into_inner()).clone().ok_or_else(|| not_ready("Sourcebook fetching was not installed at this start; check Diagnostics (sourcebook_fetch_installed)."))?;
    let checked = match fetcher.check_start(url) { Err(error) if error.code != ErrorCode::Busy => return Err(error), other => other };
    if !host.queue_runs.load(Ordering::SeqCst) { return Err(not_ready("Sourcebook fetches need the job queue; start VoxVulgi without Safe Mode.")); }
    let ready = fetched::ready(&HostAdopt(host, "voxvulgi".into()));
    if let Some(stop) = ready.as_ref().err().filter(|s| s.reason == StopReason::NotSaved) { return Err(not_ready(stop.sentence.clone())); }
    let checked = checked?;
    ready.map_err(|stop| not_ready(stop.sentence))?;
    let mut answer = host.store.sourcebook_fetch_start(&checked.url, &checked.host_key, max_pages).map_err(|e| match e.as_str() {
        "A Sourcebook fetch of this source is already queued or running." => SbError::new(ErrorCode::Busy, e).with_retry_after(5_000),
        "Sourcebook may own at most 500 image sources." => SbError::new(ErrorCode::NotPermitted, e),
        _ => SbError::new(ErrorCode::StoreRefused, format!("Sourcebook could not queue the fetch ({e}).")),
    })?;
    (answer["host"], answer["client_name"]) = (json!(checked.host_key), json!(voxvulgi_kernel::fetch::FetchPort::client_name(fetcher.as_ref())));
    Ok(answer)
}

/// The capture repair inside run_repair after plan_repair (decision repair-rule): the tail's fetch lines, its voids under the
/// save gate; any error leaves the report unfinished, which refuses only Sourcebook fetching (saves stay on).
pub(crate) fn repair(host: &Host, journal: &Journal, lines: &[Line], deadline: Instant) -> fetched_repair::FetchRepairReport {
    let fetch_lines: Vec<fetched::FetchLine> = lines.iter().filter(|l| EntryKind::FETCH_KINDS.contains(&l.kind))
        .map(|l| fetched::FetchLine { seq: l.seq, kind: l.kind, key: l.key.clone(), after: l.after.clone(), save_id: l.save_id.clone() }).collect();
    let ran = fetched_repair::run(&HostAdopt(host, "voxvulgi".into()), &fetch_lines, deadline).and_then(|(report, voids)| {
        let wait = deadline.saturating_duration_since(Instant::now()).max(Duration::from_millis(500));
        let _guard = (!voids.is_empty()).then(|| host.gate.enter(&CancelFlag::new(), wait)).transpose().map_err(|e| e.message)?;
        journal.append_void(&voids, "voxvulgi", now_ms()).map(|_| report).map_err(|e| e.to_string())
    });
    let report = ran.unwrap_or_else(|error| { host.emit("sourcebook_repair", json!({"fetch_error": error}), "warn"); fetched_repair::FetchRepairReport::default() });
    host.fetch.unfinished.store(!report.finished, Ordering::SeqCst);
    report
}
