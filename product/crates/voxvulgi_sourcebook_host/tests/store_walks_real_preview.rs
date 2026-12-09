//! WP-0363 MT-04 read-only preview of the colours on a COPY of a profile's store (decision
//! real-data, P14). The ignored test reads four settings from the environment:
//!   VV_WP0363_COPY_DIR    the copy folder R (the copied store folder and the copied receipts under
//!                         R/derived/jobs); refused when it lies under %APPDATA%\com.voxvulgi.voxvulgi;
//!   VV_WP0363_STORE_SUBDIR the store folder's name inside R (default `surrealkv`);
//!   VV_WP0363_JOB_DIR     the old job's folder (only read: its two event lists);
//!   VV_WP0363_MATCH_WORDS words, separated by `|`, that a subscription's title or address must hold;
//!   VV_WP0363_REPORT      the report path (refused under the app data folder);
//!   VV_WP0363_LIVE_STORE_DIR (optional) the live store folder: the copy may not be it or lie in it,
//!                         and its metadata listing hash is recorded at the start and end (never opened).
//! The copy folder must lie under a `VoxVulgi_wp0363_work` folder (lead ruling).
//! It starts the pinned surreal.exe on R only, the way spike 8 opened its copy (loopback,
//! --unauthenticated, --deny-net, the default namespace and database), never launches the app, and
//! writes only under R and to the report path. Open decision 8 (accepted by the lead): the engine's
//! store client always sends a bearer token, which a server started only that way refuses (401), so
//! the test defines a disposable root user IN THE COPY with a random name and password held only in
//! memory, signs in, connects, and then overwrites the token in the copy's endpoint file. The non-ignored test builds a
//! fixture profile store, copies it and runs the same preview on that copy (the copy-opening check
//! and one run of the preview's code).

mod calendar_fixture;
mod walks_fixture;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use calendar_fixture::{settle, wait, win};
use serde_json::{json, Value};
use voxvulgi_engine::paths::AppPaths;
use voxvulgi_engine::surreal_trial::SurrealTrial;
use voxvulgi_sourcebook_host::{Host, ProfileKind, StorePort};
use walks_fixture::archiver_fixture::serial;
use walks_fixture::store_harness::{pinned_server, start_server, test_dir, Rig};
use walks_fixture::{fail, items, new_sub, publish, Receipt, Seed, Writer};

fn op() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn w(host: &Host, command: &str, input: Value) -> Value {
    win(host, command, input, Host::mutates(command).then(op).as_deref())
}

/// Refuses a path under the operator's app data folder (compared case-insensitively, canonical when it exists).
fn refuse_app_data(path: &Path, what: &str) {
    let app_data = std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("com.voxvulgi.voxvulgi"));
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf()).to_string_lossy().to_ascii_lowercase().replace("\\\\?\\", "");
    if let Some(app_data) = app_data {
        let (path, app_data) = (canon(path), canon(&app_data));
        assert!(!path.starts_with(&app_data), "{what} lies under the operator's app data folder; refused");
    }
}

/// The pinned server on the copy only: spike 8's arguments, a free loopback port; stopped on drop.
struct CopyServer {
    child: std::process::Child,
    port: u16,
}

impl Drop for CopyServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn http(port: u16, path: &str, token: Option<&str>, body: &str) -> (u16, Value) {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).expect("the copy server answers");
    stream.set_read_timeout(Some(Duration::from_secs(120))).unwrap();
    let mut head = format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nSurreal-NS: voxvulgi_trial\r\nSurreal-DB: copy\r\n", body.len());
    if let Some(token) = token {
        head.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).unwrap();
    stream.write_all(body.as_bytes()).unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).unwrap();
    let text = String::from_utf8_lossy(&response);
    let status: u16 = text.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let body = text.split_once("\r\n\r\n").map_or("", |(_, b)| b);
    let body = if text.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        let mut out = String::new();
        let mut rest = body;
        while let Some((size, tail)) = rest.split_once("\r\n") {
            let Ok(size) = usize::from_str_radix(size.trim(), 16) else { break };
            if size == 0 || tail.len() < size { break; }
            out.push_str(&tail[..size]);
            rest = tail[size..].trim_start_matches("\r\n");
        }
        out
    } else { body.to_owned() };
    (status, serde_json::from_str(&body).unwrap_or(Value::String(body)))
}

fn start_on_copy(copy: &Path, store_subdir: &str) -> CopyServer {
    use std::os::windows::process::CommandExt;
    std::fs::create_dir_all(copy.join("surreal_temporary")).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let child = std::process::Command::new(pinned_server())
        .args(["start", &format!("surrealkv:{store_subdir}"), &format!("--bind=127.0.0.1:{port}"), "--unauthenticated",
            "--default-namespace=voxvulgi_trial", "--default-database=copy", "--temporary-directory=surreal_temporary", "--deny-net", "--log=warn"])
        .current_dir(copy).creation_flags(0x0800_0000 | 0x0000_4000)
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .spawn().expect("the pinned surreal.exe starts on the copy");
    let server = CopyServer { child, port };
    let deadline = Instant::now() + Duration::from_secs(300);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() || http(port, "/rpc", None, &json!({"id": 1, "method": "query", "params": ["RETURN 1;", {}]}).to_string()).0 != 200 {
        assert!(Instant::now() < deadline, "the copy server did not answer");
        std::thread::sleep(Duration::from_millis(250));
    }
    server
}

/// Opens the copy with the engine's store client. Returns the check record (open decision 8).
fn open_copy(copy: &Path, store_subdir: &str) -> (CopyServer, Arc<SurrealTrial>, AppPaths, Value) {
    let server = start_on_copy(copy, store_subdir);
    let rpc = |token: Option<&str>, sql: &str| http(server.port, "/rpc", token, &json!({"id": 1, "method": "query", "params": [sql, {}]}).to_string());
    let nonce = rpc(None, "SELECT VALUE nonce FROM ONLY trial_profile:owner;").1["result"][0]["result"].as_str().expect("the copy's profile identity").to_owned();
    let (dummy_status, _) = rpc(Some("wp0363-copy"), "RETURN 1;");
    // The step that awaits the lead (open decision 8): a disposable root user in the copy only.
    let password = uuid::Uuid::new_v4().simple().to_string();
    // Lead ruling on open decision 8: the user name and password are random, live only in this
    // process's memory and are never written to a file, a log or the report.
    let user = format!("p{}", uuid::Uuid::new_v4().simple());
    let (define_status, _) = rpc(None, &format!("DEFINE USER IF NOT EXISTS {user} ON ROOT PASSWORD '{password}' ROLES OWNER DURATION FOR TOKEN 12h, FOR SESSION 12h;"));
    let (signin_status, signin) = http(server.port, "/signin", None, &json!({"user": user, "pass": password}).to_string());
    drop((user, password));
    let token = signin["token"].as_str().map(str::to_owned).unwrap_or_else(|| panic!("no token for the copy's own user (signin status {signin_status})"));
    // SurrealTrial::connect reads its endpoint file; the token is in it only until the connection is
    // made, then the file's token is overwritten (the connection keeps it in memory).
    std::fs::create_dir_all(copy.join("config")).unwrap();
    let endpoint = copy.join("surreal_trial_endpoint.json");
    std::fs::write(&endpoint, json!({"port": server.port, "token": token, "nonce": nonce}).to_string()).unwrap();
    let connected = SurrealTrial::connect(copy);
    std::fs::write(&endpoint, json!({"port": server.port, "token": "redacted", "nonce": nonce}).to_string()).unwrap();
    drop(token);
    let store = Arc::new(connected.unwrap_or_else(|e| panic!("the engine's store client did not connect to the copy: {e}")));
    let check = json!({"server_args": ["surrealkv", "--unauthenticated", "--deny-net", "loopback"], "non_jwt_bearer_status": dummy_status,
        "define_user_status": define_status, "signin_status": signin_status, "engine_client_connected": true});
    (server, store, AppPaths::new(copy.to_path_buf()), check)
}

fn is_word_match(entry: &Value, words: &[String]) -> bool {
    let texts: Vec<String> = [entry["label"].as_str(), entry["profile_link"].as_str()].into_iter().flatten().map(str::to_lowercase)
        .chain(entry["subscriptions"].as_array().into_iter().flatten().filter_map(|s| s["title"].as_str().map(str::to_lowercase))).collect();
    words.iter().any(|word| texts.iter().any(|t| t.contains(&word.to_lowercase())))
}

/// The preview itself (decision real-data): a subject on the copy, the matching subscriptions
/// linked, the job's events brought in, the colour run, and the report.
fn preview(copy: &Path, store_subdir: &str, job: &Path, words: &[String], report_path: &Path) -> Value {
    refuse_app_data(copy, "the copy folder");
    refuse_app_data(report_path, "the report path");
    let started = Instant::now();
    let (_server, store, paths, open_check) = open_copy(copy, store_subdir);
    let traces: Arc<std::sync::Mutex<Vec<(String, Value)>>> = Arc::default();
    let sink = { let traces = Arc::clone(&traces); Arc::new(move |e: &str, d: Value, _: &str| traces.lock().unwrap().push((e.to_owned(), d))) };
    let (host, _) = Host::schema_step_with_report(Arc::clone(&store), &paths, ProfileKind::Headless, sink, voxvulgi_sourcebook_host::REPAIR_BUDGET).expect("schema step on the copy");
    host.start_upkeep();
    let port: &dyn StorePort = store.as_ref();
    let read = |sql: &str| port.read(sql, json!({})).unwrap_or_else(|e| panic!("{sql}: {e:?}"));
    // Conservative-rule counts on the copy's own rows (before anything runs).
    let counts = read("
        SELECT count() FROM media_source_membership WHERE created_at_ms = NONE OR created_at_ms = NULL OR created_at_ms <= 0 GROUP ALL;
        SELECT count() FROM media_source_membership WHERE updated_at_ms = NONE OR updated_at_ms = NULL OR updated_at_ms <= 0 GROUP ALL;
        SELECT count() FROM provider_subscription_item WHERE published_at_ms != NONE AND published_at_ms != NULL AND published_at_ms <= 0 GROUP ALL;
        SELECT count() FROM media_provider_metadata WHERE published_at_ms != NONE AND published_at_ms != NULL AND published_at_ms <= 0 GROUP ALL;
        SELECT count() FROM provider_subscription_item WHERE state = 'removed' GROUP ALL;
        SELECT count() FROM library_item WHERE file_status = 'delete_pending' GROUP ALL;");
    let n = |i: usize| counts[i][0]["count"].as_u64().unwrap_or(0);
    let subject_id = w(&host, "sourcebook.subject.define", json!({"subject_id": null, "kind": "person", "names": [{"name": "Preview subject", "match": true}],
        "begin_date": null, "expected_rev": 0, "confirm_duplicate": true}))["subject_id"].as_str().unwrap().to_owned();
    let list = w(&host, "sourcebook.subscriptions.list", json!({"service": null, "query": null, "subject_id": null}));
    let matched: Vec<Value> = list["sources"].as_array().unwrap().iter().filter(|e| is_word_match(e, words)).cloned().collect();
    let links: Vec<Value> = matched.iter().take(64).map(|e| json!({"service": e["service"], "profile_link": e["profile_link"]})).collect();
    if !links.is_empty() {
        let linked = w(&host, "sourcebook.source.link", json!({"subject_id": subject_id, "profile_links": links, "linked": true}));
        wait(&host, &linked["sync_run_id"]);
    }
    // The job's events (its two list files only).
    let import = w(&host, "sourcebook.calendar.import.preview", json!({"job_root": job.to_string_lossy(), "subject_id": subject_id}));
    let checked = wait(&host, &import["run_id"]);
    let imported = if checked["state"] == "done" {
        let start = w(&host, "sourcebook.calendar.import.start", json!({"preview_run_id": checked["run_id"], "report_hash": checked["report"]["report"]["report_hash"], "subject_id": subject_id}));
        wait(&host, &start["run_id"])
    } else { checked.clone() };
    settle(&host);
    let run = w(&host, "sourcebook.depth.check", json!({}));
    let run = wait(&host, &run["run_id"]);
    settle(&host);
    // Per subscription: the evidence as the engine's readers answer it, with the receipt read's time.
    let mut subscriptions = Vec::new();
    let subs = |entry: &Value| entry["subscriptions"].as_array().cloned().unwrap_or_default();
    for entry in &matched {
        for sub in subs(entry) {
            let id = sub["subscription_id"].as_str().unwrap_or_default().to_owned();
            let at = Instant::now();
            let receipt = store.desktop_latest_subscription_index_status(&paths, &id);
            let receipt_ms = at.elapsed().as_millis() as u64;
            let instagram = if entry["service"] == "instagram" { store.desktop_instagram_subscription(&paths, &id).ok().flatten() } else { None };
            subscriptions.push(json!({
                "service": entry["service"], "source_key": entry["source_key"], "last_checked_at_ms": sub["last_checked_at_ms"], "active": sub["active"],
                "instagram_kinds": instagram.as_ref().map(|r| json!({"posts": r.include_posts, "reels": r.include_reels, "row_updated_ms": r.updated_at_ms,
                    "success_ms": r.last_success_at_ms, "error_ms": r.last_error_at_ms})),
                "receipt_found": receipt.as_ref().is_ok_and(|r| r.is_some()), "receipt_error": receipt.as_ref().err(), "receipt_ms": receipt_ms,
                "receipt": receipt.ok().flatten().map(|r| json!({"phase": r.phase, "source_complete": r.source_complete, "started_at_ms": r.started_at_ms,
                    "updated_at_ms": r.updated_at_ms, "requested_limit": r.requested_limit, "effective_limit": r.effective_limit, "canary_only": r.canary_only,
                    "discovered": r.discovered, "held": r.held})),
            }));
        }
    }
    let walks = read("SELECT * OMIT id FROM sb_walk ORDER BY walk_key;");
    let by_label = read("SELECT label, reason, count() AS events FROM sb_cell GROUP BY label, reason;");
    let receipts: Vec<&Value> = subscriptions.iter().filter_map(|s| s.get("receipt").filter(|r| !r.is_null())).collect();
    let report = json!({
        "wp": "WP-0363", "step": "P14 preview (MT-04 code)", "copy": copy, "job": job, "words": words.len(), "open_check": open_check,
        "subjects_linked": links.len(), "subscriptions": subscriptions, "walks": walks[0], "cells_by_label_and_reason": by_label[0],
        "import": {"state": imported["state"], "written": imported["report"]["written"]}, "colour_run": {"state": run["state"], "report": run["report"]},
        "conservative_rules": {
            "receipts_with_requested_limit": receipts.iter().filter(|r| !r["requested_limit"].is_null()).count(),
            "receipts_with_effective_limit": receipts.iter().filter(|r| !r["effective_limit"].is_null()).count(),
            "receipts_canary_only": receipts.iter().filter(|r| r["canary_only"] == true).count(),
            "receipts_without_start": receipts.iter().filter(|r| r["started_at_ms"].as_i64().is_none_or(|t| t <= 0)).count(),
            "memberships_without_created": n(0), "memberships_without_updated": n(1), "provider_items_upload_0_or_less": n(2),
            "metadata_upload_0_or_less": n(3), "provider_items_removed": n(4), "library_delete_pending": n(5),
        },
        "elapsed_ms": started.elapsed().as_millis() as u64,
    });
    std::fs::write(report_path, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    host.shutdown(Duration::from_secs(5));
    report
}

#[test]
#[ignore = "P14: reads a copy of the operator's store named by the environment; run only by the lead's proof step"]
fn wp0363_real_data_preview() {
    let env = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("set {name}"));
    let copy = PathBuf::from(env("VV_WP0363_COPY_DIR"));
    // Lead ruling: the copy lives under D:\VoxVulgi_wp0363_work\<UTC stamp>\, never in the live folder.
    let lower = copy.to_string_lossy().to_ascii_lowercase().replace('/', "\\");
    assert!(lower.contains("\\voxvulgi_wp0363_work\\"), "the copy folder must lie under a VoxVulgi_wp0363_work folder");
    let live = std::env::var_os("VV_WP0363_LIVE_STORE_DIR").map(PathBuf::from);
    if let Some(live) = &live {
        let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        assert!(!canon(&copy).starts_with(canon(live)) && canon(&copy) != canon(live), "the copy folder is the live store; refused");
    }
    let before = live.as_deref().map(listing_hash);
    let store_subdir = std::env::var("VV_WP0363_STORE_SUBDIR").unwrap_or_else(|_| "surrealkv".into());
    let words: Vec<String> = env("VV_WP0363_MATCH_WORDS").split('|').map(str::trim).filter(|w| !w.is_empty()).map(str::to_owned).collect();
    assert!(!words.is_empty(), "give at least one match word");
    let report_path = PathBuf::from(env("VV_WP0363_REPORT"));
    let mut report = preview(&copy, &store_subdir, Path::new(&env("VV_WP0363_JOB_DIR")), &words, &report_path);
    // The live store's metadata listing hash at the test's start and end (the proof step also takes
    // its own before the copy and after the run); the live folder is listed, never opened or written.
    let after = live.as_deref().map(listing_hash);
    report["live_listing"] = json!({"before": before, "after": after, "equal": before == after});
    std::fs::write(&report_path, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    assert_eq!(before, after, "the live store's listing changed during the preview");
    println!("WP0363 PREVIEW {}", report["colour_run"]);
}

/// The copy-opening check and one run of the preview on a FIXTURE copy: a surrealkv store made here
/// (archiver rows published by the engine's own statement text, receipts in derived/jobs), its
/// server stopped, the folder copied, the preview run on the copy with an E1-shaped job.
#[test]
fn wp0363_preview_on_a_fixture_copy() {
    let _serial = serial();
    let root = test_dir("wp0363_preview_fixture");
    let seed = Seed::now();
    let source = root.join("source");
    std::fs::create_dir_all(&source).unwrap();
    {
        let rig = Rig::connect(start_server(&source, "surrealkv:store"), source.clone());
        let good = new_sub(&rig, "youtube", "https://www.youtube.com/@wp0363previewsummer/videos", "Preview Summer channel", seed.at(-900, 0));
        publish(&rig, &good, seed.at(-7, 0), &items("youtube", "preview-good", 5, |i| Some(seed.at(-600 + i as i32 * 100, 0)), &[]), Receipt::Complete);
        let failed = new_sub(&rig, "tiktok", "https://www.tiktok.com/@wp0363previewsummer", "Preview Summer tiktok", seed.at(-900, 0));
        fail(&rig, &failed, seed.at(-6, 0), Writer::Provider);
        let other = new_sub(&rig, "youtube", "https://www.youtube.com/@wp0363notmatched/videos", "Someone else", seed.at(-900, 0));
        publish(&rig, &other, seed.at(-7, 0), &items("youtube", "preview-other", 2, |_| None, &[]), Receipt::Complete);
        // The receipts, copied as the proof step copies them (one file per job folder).
        let jobs = rig.paths.base_dir.join("derived").join("jobs");
        for entry in std::fs::read_dir(&jobs).unwrap().flatten() {
            walks_fixture::store_harness::copy_folder(&entry.path(), &root.join("copy").join("derived").join("jobs").join(entry.file_name()));
        }
    }
    // The server of `source` has stopped (the harness's drop); copy the store folder.
    let copy = root.join("copy");
    copy_tree(&source.join("store"), &copy.join("store"));
    let job = calendar_fixture::build_e1(&root.join("job")).task_dir;
    let report_path = root.join("preview_report.json");
    let report = preview(&copy, "store", &job, &["summer".to_owned()], &report_path);
    assert_eq!(report["open_check"]["non_jwt_bearer_status"], 401, "{report}");
    assert_eq!(report["open_check"]["engine_client_connected"], true);
    assert_eq!(report["subjects_linked"], 2, "the two Summer sources: {report}");
    assert_eq!(report["colour_run"]["state"], "done", "{report}");
    assert!(report["subscriptions"].as_array().unwrap().iter().any(|s| s["receipt_found"] == true), "{report}");
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../desktop/build_target/tool_artifacts/wp_runs/WP-0363/mt04");
    if out.is_dir() {
        std::fs::write(out.join("p14_fixture_copy_preview_report.json"), serde_json::to_string_pretty(&report).unwrap()).unwrap();
    }
    // The source store was not touched by the preview (only its copy was opened).
    assert!(source.join("store").is_dir());
}

/// SHA-256 of the sorted listing (relative name, size, last write) of every file under `dir`;
/// metadata only, no file is opened.
fn listing_hash(dir: &Path) -> (u64, String) {
    use sha2::{Digest, Sha256};
    let mut rows = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(at) = stack.pop() {
        for entry in std::fs::read_dir(&at).unwrap_or_else(|e| panic!("list {}: {e}", at.display())).flatten() {
            let meta = std::fs::metadata(entry.path()).unwrap();
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                let modified = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
                rows.push(format!("{}\t{}\t{modified}", entry.path().strip_prefix(dir).unwrap().display(), meta.len()));
            }
        }
    }
    rows.sort();
    (rows.len() as u64, hex::encode(Sha256::digest(rows.join("\n").as_bytes())))
}

/// Copies a folder tree (files and subfolders).
fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}
