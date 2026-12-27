//! WP-0359 host store tests: the pinned SurrealDB server, started by the test itself on
//! 127.0.0.1:0 with root credentials (in memory, or surrealkv in a folder the test names), the
//! engine's bootstrap tables and indexes defined from the engine's own source text, a profile
//! folder with `surreal_trial_endpoint.json` and `trial_profile:owner`, and `SurrealTrial::connect`
//! (the pattern of the engine's `surreal_retry_rules_store_tests.rs`). Folders are left in place
//! (standing rule: tests delete nothing); servers are stopped when the harness drops.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use voxvulgi_engine::paths::AppPaths;
use voxvulgi_engine::surreal_trial::SurrealTrial;
use voxvulgi_sourcebook_host::{CancelFlag, CommandRequest, Host, ProfileKind, SbError, SchemaReport, StorePort, Surface, TraceSink};

const BOOTSTRAP: &str = include_str!("../../../engine/src/surreal_desktop_bootstrap.rs");

pub fn pinned_server() -> PathBuf {
    std::env::var_os("VOXVULGI_SURREALDB_EXE").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../desktop/src-tauri/runtime/surrealdb/surreal.exe"),
        PathBuf::from,
    )
}

/// A fresh folder next to the test executable (inside the cargo target cache), left in place.
pub fn test_dir(name: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let exe = std::env::current_exe().unwrap();
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = exe.parent().unwrap().join("wp0359_host_store_dirs")
        .join(format!("{name}_{}_{nanos}_{}", std::process::id(), COUNTER.fetch_add(1, Ordering::SeqCst)));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub struct Server {
    child: std::process::Child,
    pub port: u16,
    pub token: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn http(port: u16, path: &str, token: Option<&str>, kind: &str, body: String, scoped: bool) -> Option<Value> {
    let agent: ureq_like::Agent = ureq_like::agent();
    agent.post(port, path, token, kind, body, scoped)
}

/// Minimal HTTP over std (the host crate has no HTTP client dependency).
mod ureq_like {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::time::Duration;

    pub struct Agent;

    pub fn agent() -> Agent {
        Agent
    }

    impl Agent {
        pub fn post(&self, port: u16, path: &str, token: Option<&str>, kind: &str, body: String, scoped: bool) -> Option<serde_json::Value> {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
            stream.set_read_timeout(Some(Duration::from_secs(600))).ok()?;
            let mut head = format!(
                "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n",
                body.len()
            );
            if let Some(token) = token {
                head.push_str(&format!("Authorization: Bearer {token}\r\n"));
            }
            if scoped {
                head.push_str("Surreal-NS: voxvulgi_trial\r\nSurreal-DB: copy\r\n");
            }
            head.push_str("\r\n");
            stream.write_all(head.as_bytes()).ok()?;
            stream.write_all(body.as_bytes()).ok()?;
            let mut response = Vec::new();
            stream.read_to_end(&mut response).ok()?;
            let text = String::from_utf8_lossy(&response);
            let (headers, body) = text.split_once("\r\n\r\n")?;
            let body = if headers.to_ascii_lowercase().contains("transfer-encoding: chunked") { dechunk(body) } else { body.to_owned() };
            serde_json::from_str(&body).ok()
        }
    }

    fn dechunk(mut text: &str) -> String {
        let mut out = String::new();
        while let Some((size, rest)) = text.split_once("\r\n") {
            let Ok(size) = usize::from_str_radix(size.trim(), 16) else { break };
            if size == 0 || rest.len() < size {
                break;
            }
            out.push_str(&rest[..size]);
            text = rest[size..].trim_start_matches("\r\n");
        }
        out
    }
}

/// Starts the pinned server on `engine` ("memory" or "surrealkv:<relative folder>") with `cwd`.
pub fn start_server(cwd: &Path, engine: &str) -> Server {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let child = std::process::Command::new(pinned_server())
        .args(["start", "--user", "root", "--pass", "root", "--bind", &format!("127.0.0.1:{port}"), engine])
        .current_dir(cwd).creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS)
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .spawn().expect("the pinned surreal.exe starts");
    let deadline = Instant::now() + Duration::from_secs(120);
    let token = loop {
        let answer = http(port, "/signin", None, "application/json", json!({"user": "root", "pass": "root"}).to_string(), false);
        if let Some(token) = answer.and_then(|a| a["token"].as_str().map(str::to_owned)) {
            break token;
        }
        assert!(Instant::now() < deadline, "the pinned server did not answer");
        std::thread::sleep(Duration::from_millis(100));
    };
    http(port, "/sql", Some(&token), "text/plain",
        "DEFINE NAMESPACE IF NOT EXISTS voxvulgi_trial; USE NS voxvulgi_trial; DEFINE DATABASE IF NOT EXISTS copy;".into(), false)
        .expect("namespace defined");
    Server { child, port, token }
}

/// The engine bootstrap's tables and indexes, read from its source.
pub fn bootstrap_definitions() -> Vec<String> {
    let text = BOOTSTRAP.replace("\r\n", "\n");
    let tables = &text[text.find("const TABLES: [&str; ").unwrap()..];
    let tables = &tables[tables.find("= [").unwrap() + 3..tables.find("];").unwrap()];
    let mut out: Vec<String> = ["vv_migration", "trial_profile"].iter().map(|t| t.to_string())
        .chain(tables.split(',').map(|t| t.trim().trim_matches('"').to_owned()).filter(|t| !t.is_empty()))
        .map(|table| format!("DEFINE TABLE IF NOT EXISTS {table} SCHEMALESS;")).collect();
    let indexes = &text[text.find("const INDEXES: [(&str, &str, &str); ").unwrap()..];
    let indexes = &indexes[indexes.find("= [").unwrap() + 3..indexes.find("\n];").unwrap()];
    for line in indexes.lines().map(str::trim).filter(|l| l.starts_with("(\"")) {
        let parts: Vec<&str> = line.trim_start_matches('(').trim_end_matches("),").split("\", \"").map(|p| p.trim_matches('"')).collect();
        out.push(format!("DEFINE INDEX IF NOT EXISTS {} ON {} FIELDS {};", parts[0], parts[1], parts[2]));
    }
    assert!(out.len() > 100, "bootstrap definitions parsed: {}", out.len());
    out
}

pub struct Rig {
    pub server: Server,
    pub root: PathBuf,
    pub paths: AppPaths,
    pub store: Arc<SurrealTrial>,
    pub traces: Arc<Mutex<Vec<(String, Value)>>>,
}

impl Rig {
    /// A new profile on a new in-memory server.
    pub fn memory(name: &str) -> Rig {
        let root = test_dir(name);
        let server = start_server(&root, "memory");
        Rig::connect(server, root)
    }

    /// A profile on an existing server (surrealkv fixtures).
    pub fn connect(server: Server, root: PathBuf) -> Rig {
        let profile = root.join("profile");
        std::fs::create_dir_all(profile.join("config")).unwrap();
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let defs = bootstrap_definitions().join("\n");
        http(server.port, "/sql", Some(&server.token), "text/plain", defs, true).expect("bootstrap definitions");
        http(server.port, "/sql", Some(&server.token), "text/plain",
            format!("UPSERT trial_profile:owner SET nonce = '{nonce}';"), true).expect("profile identity");
        std::fs::write(profile.join("surreal_trial_endpoint.json"),
            json!({"port": server.port, "token": server.token, "nonce": nonce}).to_string()).unwrap();
        let store = Arc::new(SurrealTrial::connect(&profile).expect("SurrealTrial::connect"));
        let paths = AppPaths::new(profile);
        Rig { server, root, paths, store, traces: Arc::default() }
    }

    pub fn trace_sink(&self) -> TraceSink {
        let traces = Arc::clone(&self.traces);
        Arc::new(move |event: &str, details: Value, _level: &str| traces.lock().unwrap().push((event.to_owned(), details)))
    }

    pub fn host(&self) -> (Arc<Host>, SchemaReport) {
        Host::schema_step_with_report(Arc::clone(&self.store), &self.paths, ProfileKind::Headless, self.trace_sink(),
            voxvulgi_sourcebook_host::REPAIR_BUDGET).expect("schema step")
    }

    pub fn port(&self) -> &dyn StorePort {
        self.store.as_ref()
    }

    pub fn sql(&self, sql: &str, params: Value) -> Vec<Value> {
        self.port().read(sql, params).unwrap_or_else(|e| panic!("{sql}: {e:?}"))
    }

    pub fn write(&self, sql: &str, params: Value) -> Vec<Value> {
        self.port().commit(sql, params).unwrap_or_else(|e| panic!("{sql}: {e:?}"))
    }

    pub fn traced(&self, event: &str) -> Vec<Value> {
        self.traces.lock().unwrap().iter().filter(|(e, _)| e == event).map(|(_, d)| d.clone()).collect()
    }
}

pub fn call(host: &Host, command: &str, input: Value, op: Option<&str>) -> Result<Value, SbError> {
    host.dispatch(CommandRequest {
        command: command.into(),
        input,
        operation_id: op.map(str::to_owned),
        actor: "operator".into(),
        actor_verified: true,
        surface: if matches!(command, "sourcebook.run.status" | "sourcebook.subject.define" | "sourcebook.calendar.event.define") { Surface::Window } else { Surface::Bridge },
        cancel: CancelFlag::new(),
    })
}

pub fn op() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// A library_item row the way the engine stores it (record key = vv_id).
pub fn item(id: &str, created_at_ms: i64, path: &str, video: bool) -> Value {
    let mut row = json!({
        "id": id, "vv_id": id, "created_at_ms": created_at_ms, "file_status": "available",
        "source_type": "local_file", "source_uri": format!("file:///{path}"), "title": format!("title {id}"),
        "media_path": path, "duration_ms": null, "width": null, "height": null, "container": null,
        "video_codec": null, "audio_codec": null, "thumbnail_path": null,
    });
    if video {
        row["width"] = json!(1920);
        row["height"] = json!(1080);
        row["video_codec"] = json!("h264");
        row["audio_codec"] = json!("aac");
        row["duration_ms"] = json!(60_000);
    }
    row
}

pub fn insert(rig: &Rig, table: &str, rows: &[Value]) {
    for chunk in rows.chunks(5_000) {
        rig.sql(&format!("INSERT INTO {table} $rows RETURN NONE;"), json!({"rows": chunk}));
    }
}

// ---- WP-0364 helpers ----

/// Starts a run command and waits for its end (at most 300 s); answers the run record.
pub fn run_to_end(host: &Host, command: &str, input: Value, op: Option<&str>) -> Value {
    let started = call(host, command, input, op).unwrap_or_else(|e| panic!("{command}: {e:?}"));
    let run_id = started["run_id"].as_str().expect("run_id").to_owned();
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        let status = call(host, "sourcebook.run.status", json!({"run_id": run_id}), None).unwrap();
        if status["state"] != "running" {
            return status;
        }
        assert!(Instant::now() < deadline, "run {run_id} did not end");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Copies every file of `from` into a new folder `to` (one level, as a safety copy folder is).
pub fn copy_folder(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }
}

/// `(name, SHA-256)` of every file of a folder, sorted.
pub fn folder_hashes(dir: &Path) -> Vec<(String, String)> {
    use sha2::{Digest, Sha256};
    let mut out: Vec<(String, String)> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap())
        .filter(|e| e.file_type().unwrap().is_file())
        .map(|e| (e.file_name().to_string_lossy().into_owned(), hex::encode(Sha256::digest(std::fs::read(e.path()).unwrap()))))
        .collect();
    out.sort();
    out
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(bytes))
}

/// The profile's primary safety copy folder (default data root).
pub fn primary_of(rig: &Rig) -> PathBuf {
    rig.paths.base_dir.join("sourcebook_data").join("safety_copy")
}

/// A picture file inside the profile and its library row (kind image, available).
pub fn picture(rig: &Rig, id: &str, created_at_ms: i64, bytes: &[u8]) -> (PathBuf, Value) {
    let dir = rig.paths.base_dir.join("media");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{id}.jpg"));
    std::fs::write(&path, bytes).unwrap();
    let row = item(id, created_at_ms, &path.to_string_lossy(), false);
    (path, row)
}

pub fn count(rig: &Rig, table: &str) -> u64 {
    rig.sql(&format!("SELECT count() FROM {table} GROUP ALL;"), json!({}))[0][0]["count"].as_u64().unwrap_or(0)
}

/// Row counts of every table of the database.
pub fn table_counts(rig: &Rig) -> std::collections::BTreeMap<String, u64> {
    let info = rig.sql("INFO FOR DB;", json!({}));
    info[0]["tables"].as_object().unwrap().keys().map(|t| (t.clone(), count(rig, t))).collect()
}

// ---- WP-0360 helpers ----

/// Makes (or finds) a tag or album; answers its id.
pub fn tag_define(host: &Host, kind: &str, name: &str) -> String {
    let answer = call(host, "sourcebook.tag.define", json!({"tag_id": null, "kind": kind, "name": name, "expected_rev": 0}), Some(&op()))
        .unwrap_or_else(|e| panic!("tag.define {name}: {e:?}"));
    answer["tag_id"].as_str().expect("tag_id").to_owned()
}

/// Links or unlinks items (chunks of 200) through `sourcebook.tags.set`.
pub fn tags_set(host: &Host, tag_id: &str, ids: &[String], linked: bool) {
    for chunk in ids.chunks(200) {
        call(host, "sourcebook.tags.set", json!({"tag_id": tag_id, "item_ids": chunk, "linked": linked}), Some(&op()))
            .unwrap_or_else(|e| panic!("tags.set: {e:?}"));
    }
}

/// Every id of a gallery request, paged to its end with `limit` (cursor passed back unread).
pub fn walk_pages(host: &Host, mut request: Value, limit: u64) -> Vec<String> {
    let mut ids = Vec::new();
    request["limit"] = json!(limit);
    loop {
        let page = call(host, "sourcebook.gallery.page", request.clone(), None).unwrap_or_else(|e| panic!("page: {e:?}"));
        ids.extend(page["rows"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().to_owned()));
        if page["next_cursor"].is_null() {
            return ids;
        }
        request["cursor"] = page["next_cursor"].clone();
    }
}

/// `n` library items (pictures when `pictures`, else videos) with ids `<prefix>-<i>`, newest first
/// by index, inserted on the server.
pub fn seed_items(rig: &Rig, prefix: &str, n: usize, pictures: bool) -> Vec<String> {
    let ids: Vec<String> = (0..n).map(|i| format!("{prefix}-{i:06}")).collect();
    let rows: Vec<Value> = ids.iter().enumerate().map(|(i, id)| {
        let path = if pictures { format!("D_media/{id}.jpg") } else { format!("D_media/{id}.mkv") };
        item(id, 1_700_000_000_000 - i as i64 * 1_000, &path, !pictures)
    }).collect();
    insert(rig, "library_item", &rows);
    ids
}

/// A detached field of a link or tag row: NONE (absent) or NULL (D-2026-12-04-wp0360-mt01-gaps).
pub fn none_or_null(value: &Value) -> bool {
    value.is_null()
}

/// D10: an album key `lo` (at most 48 bytes) so close below `hi` that no key fits between them
/// within 48 bytes (key_between answers TOO_LARGE): a fresh key there needs a respace.
pub fn crowded_below(hi: &str) -> String {
    use voxvulgi_annotations::order_key::key_between;
    let mut lo = "a0".to_owned();
    loop {
        match key_between(Some(&lo), Some(hi)) {
            Ok(next) => lo = next,
            Err(error) => {
                assert_eq!(error.code, voxvulgi_sourcebook_host::ErrorCode::TooLarge, "{error:?}");
                return lo;
            }
        }
    }
}

/// Members of an album as `(key, item)`, sorted by key.
pub fn album_keys(rig: &Rig, album: &str) -> Vec<(String, String)> {
    let rows = rig.sql("SELECT VALUE [pos, item_id] FROM library_item_tag WHERE tag_id = $t AND linked = true;", json!({"t": album}));
    let mut keys: Vec<(String, String)> = serde_json::from_value(rows[0].clone()).unwrap();
    keys.sort();
    keys
}
