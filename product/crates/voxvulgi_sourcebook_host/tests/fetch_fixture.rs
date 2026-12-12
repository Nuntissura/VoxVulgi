//! WP-0367 MT-07 test support for the Sourcebook fetch store tests (store_fetch.rs, store_fetch_crash.rs,
//! store_fetch_operator_rows.rs): a loopback fixture host on 127.0.0.1:0 that logs every request, whole JPEG
//! pictures, the queue meta rows of a harness store, the host with installed fetch ports, and job waits.
//! Everything is written inside the harness profile; nothing is removed.
#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use voxvulgi_engine::paths::AppPaths;
use voxvulgi_engine::surreal_trial_workers::SurrealTrialWorkers;
use voxvulgi_kernel::EntryKind;
use voxvulgi_sourcebook_host::{CaptureStep, FetchSetup, Host, ProfileKind, SbError, SchemaReport, REPAIR_BUDGET};

#[path = "store_harness.rs"]
pub mod store_harness;

use store_harness::Rig;

/// One logged request: the path and the lowercase header names and values.
#[derive(Debug, Clone)]
pub struct Logged {
    pub path: String,
    pub headers: Vec<(String, String)>,
}

pub type Routes = Arc<Mutex<HashMap<String, (u16, String, Vec<u8>)>>>;

pub struct Fixture {
    pub port: u16,
    pub routes: Routes,
    pub log: Arc<Mutex<Vec<Logged>>>,
}

impl Fixture {
    /// A fixture host on a fresh loopback port; unknown paths answer 404.
    pub fn start() -> Fixture {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (routes, log): (Routes, Arc<Mutex<Vec<Logged>>>) = (Arc::default(), Arc::default());
        let (served, logged) = (Arc::clone(&routes), Arc::clone(&log));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).map_or(false, |n| n == 1) {
                    head.push(byte[0]);
                }
                let text = String::from_utf8_lossy(&head).into_owned();
                let mut lines = text.split("\r\n");
                let path = lines.next().unwrap_or_default().split(' ').nth(1).unwrap_or_default().to_owned();
                let headers = lines.filter_map(|l| l.split_once(':')).map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim().to_owned())).collect();
                logged.lock().unwrap().push(Logged { path: path.clone(), headers });
                let answer = served.lock().unwrap().get(&path).cloned().unwrap_or((404, "text/plain".into(), b"not here".to_vec()));
                let reply = format!("HTTP/1.1 {} X\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", answer.0, answer.1, answer.2.len());
                let _ = stream.write_all(reply.as_bytes()).and_then(|()| stream.write_all(&answer.2));
            }
        });
        Fixture { port, routes, log }
    }

    pub fn origin(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    pub fn addr(&self) -> std::net::SocketAddr {
        std::net::SocketAddr::from(([127, 0, 0, 1], self.port))
    }

    pub fn route(&self, path: &str, status: u16, content_type: &str, body: Vec<u8>) {
        self.routes.lock().unwrap().insert(path.to_owned(), (status, content_type.to_owned(), body));
    }

    /// A gallery page holding the given picture paths.
    pub fn page(&self, path: &str, pictures: &[&str]) {
        let imgs: String = pictures.iter().map(|p| format!("<img src=\"{p}\" alt=\"photo\">")).collect();
        self.route(path, 200, "text/html; charset=utf-8", format!("<html><head><title>Gallery</title></head><body>{imgs}</body></html>").into_bytes());
    }

    pub fn requests(&self, path: &str) -> usize {
        self.log.lock().unwrap().iter().filter(|l| l.path == path).count()
    }
}

/// A whole JPEG picture of `len` bytes (SOI, a unique body, EOI).
pub fn jpeg(seed: u8, len: usize) -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xE0];
    bytes.extend((0..len - 6).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed) & 0x7F));
    bytes.extend([0xFF, 0xD9]);
    bytes
}

/// The queue rows a fresh harness store lacks: desktop dispatch allowed, queue and recurring work not paused.
pub fn queue_open(rig: &Rig) {
    for (key, value) in [("surreal_desktop_dispatch_allowed", "1"), ("jobs_queue_paused", "0"), ("jobs_recurring_paused", "0"), ("surreal_desktop_queue_initialized", "1")] {
        rig.write("UPSERT type::record('meta', $key) SET key = $key, value = $value RETURN NONE;", json!({"key": key, "value": value}));
    }
}

pub type Observer = Option<Arc<dyn Fn(CaptureStep) + Send + Sync>>;

/// The schema step on the harness store and the fetch ports installed with `origins`; `queue` marks the queue
/// running (Host::start_upkeep, as publication does where the queue runs).
pub fn fetch_host(rig: &Rig, profile: ProfileKind, origins: Vec<std::net::SocketAddr>, observer: Observer, queue: bool) -> (Arc<Host>, Value, SchemaReport) {
    let (host, report) = Host::schema_step_with_report(Arc::clone(&rig.store), &rig.paths, profile, rig.trace_sink(), REPAIR_BUDGET).expect("schema step");
    let info = host.install_fetch(FetchSetup { app_version: "0.2.1".into(), fixture_origins: origins, observer }).expect("install_fetch");
    if queue {
        host.start_upkeep();
    }
    (host, info, report)
}

pub fn start(host: &Host, url: &str, max_pages: u64) -> Result<Value, SbError> {
    store_harness::call(host, "sourcebook.fetch.start", json!({"source_url": url, "max_pages": max_pages}), Some(&store_harness::op()))
}

/// Points the profile's download folder inside the profile and proves it before any installed-path worker
/// starts (lead ruling R10, finding 3): nothing may be written under the operator's Downloads folder.
pub fn downloads_inside_profile(rig: &Rig) {
    let inside = rig.paths.base_dir.join("installed_downloads");
    std::fs::create_dir_all(&inside).unwrap();
    rig.paths.set_download_dir_override(&inside).unwrap();
    let effective = rig.paths.effective_download_dir().unwrap();
    assert!(effective.starts_with(&rig.paths.base_dir), "the installed-path download folder {} is outside the harness profile", effective.display());
}

/// Runs the queued job on the isolated path (SurrealTrialWorkers::start with the fixture origin) or on the
/// installed path (start_desktop(.., true), after downloads_inside_profile) and waits for its end.
pub fn run_job(rig: &Rig, fixture: &Fixture, job_id: &str, installed: bool) -> Value {
    let workers = if installed {
        assert!(rig.paths.effective_download_dir().unwrap().starts_with(&rig.paths.base_dir), "downloads_inside_profile first");
        // The workers check their folders against the canonical profile, as the desktop start resolves it.
        SurrealTrialWorkers::start_desktop(&rig.store, &AppPaths::new(rig.paths.base_dir.canonicalize().unwrap()), None, None, true)
    } else {
        SurrealTrialWorkers::start(&rig.store, &rig.paths.base_dir.canonicalize().unwrap(), Some(&fixture.origin()), false)
    }.expect("workers start");
    let job = wait_job(rig, job_id);
    workers.stop();
    job
}

/// The trace rows of `event` for one job.
pub fn job_rows(rig: &Rig, event: &str, job_id: &str) -> Vec<Value> {
    rig.traced(event).into_iter().filter(|r| r["job_id"] == job_id).collect()
}

/// Every Sourcebook fetch and repair trace row as text (the trace rule: hosts and counts only).
pub fn fetch_trace_text(rig: &Rig) -> String {
    rig.traces.lock().unwrap().iter().filter(|(e, _)| e.starts_with("sourcebook_fetch") || e == "sourcebook_repair").map(|(e, d)| format!("{e} {d}\n")).collect()
}

/// The journal's lines (kind, seq) from the start.
pub fn journal_kinds(host: &Host) -> Vec<(EntryKind, u64)> {
    host.journal().unwrap().lines_after(0, u64::MAX).unwrap().into_iter().map(|l| (l.kind, l.seq)).collect()
}

/// The `cap-*.part` names in the data root's staging folder.
pub fn parts(rig: &Rig) -> Vec<String> {
    std::fs::read_dir(data_root(rig).join(".staging")).map(|d| d.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("cap-")).collect()).unwrap_or_default()
}

/// The store file of a scrape id.
pub fn store_file(rig: &Rig, scrape_id: &str, file_type: &str) -> std::path::PathBuf {
    data_root(rig).join(&scrape_id[..3]).join(format!("{scrape_id}.{file_type}"))
}

pub fn row(rig: &Rig, table: &str, id: &str) -> Value {
    rig.sql("SELECT * FROM type::record($table, $id) WHERE id != NONE;", json!({"table": table, "id": id}))[0][0].clone()
}

/// Waits (at most 120 s) until the job is no longer queued or running.
pub fn wait_job(rig: &Rig, job_id: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let job = row(rig, "job", job_id);
        if !matches!(job["status"].as_str(), Some("queued" | "running")) {
            return job;
        }
        assert!(Instant::now() < deadline, "job {job_id} did not end: {job}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

pub fn fetched_rows(rig: &Rig) -> Vec<Value> {
    rig.sql("SELECT * FROM sb_fetched ORDER BY created_at_ms, fetch_id;", json!({}))[0].as_array().cloned().unwrap_or_default()
}

/// The data root (the Sourcebook store) of the harness profile.
pub fn data_root(rig: &Rig) -> std::path::PathBuf {
    rig.paths.base_dir.join("sourcebook_data")
}

pub fn sha(bytes: &[u8]) -> String {
    store_harness::sha256_hex(bytes)
}
