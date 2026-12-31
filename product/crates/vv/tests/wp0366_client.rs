//! WP-0366 A18, A19, A21, A25, A30 (VV-0366-TD-018 to TD-020, interface.vv): `vv doctor` and
//! `vv sourcebook status|lookup` against an in-process fake bridge on 127.0.0.1:0 in a temporary
//! data folder with a fake port file and a seat file holding a fake key made here. Every run
//! checks that the fake key is in neither stdout nor stderr, and that a valid agent_bridge.json
//! planted in the data folder, naming the port of a second listener, drew no connection.
//! Folders are new under the cargo target folder (the 8.3 case: under the system temp folder) and
//! left in place (tests delete nothing). APPDATA always points into the test folder.

#[path = "../src/client.rs"]
#[allow(dead_code)]
mod client;

use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fs;
use std::hash::{BuildHasher, RandomState};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const NEXT: [(&str, &str); 8] = [
    ("BAD_INPUT", "Check the command against vv sourcebook lookup --help and send it again."),
    ("UNKNOWN_ID", "Look the key up with vv sourcebook lookup and use an id it returns."),
    ("NOT_PERMITTED", "Ask the operator to check this seat in Options > Diagnostics > Agent seats (enabled, or a new key); never open the seat file yourself."),
    ("TASK_EXPIRED", "Ask for the next task (packet 15)."),
    ("TOO_MANY", "Wait retry_after_ms milliseconds, then send the same command again."),
    ("STORE_BUSY", "Wait a few seconds, then send the same command again."),
    ("NO_TASKS", "Run vv sourcebook status --for operator (packet 15)."),
    ("APP_NOT_READY", "For a commissioned public job start desktop.exe --sourcebook-public-job agent-1 with the assigned seat. Otherwise ask the operator to open VoxVulgi."),
];

fn next(error: &str) -> &'static str {
    NEXT.iter().find(|(e, _)| *e == error).map(|(_, n)| *n).unwrap()
}

fn fresh(base: &Path, name: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = base.join(format!("wp0366_vv_{name}_{}_{nanos}_{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn hex64() -> String {
    (0..4u8).map(|i| format!("{:016x}", RandomState::new().hash_one((i, std::time::Instant::now())))).collect()
}

/// One request as the fake bridge saw it.
#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl Seen {
    fn header(&self, name: &str) -> Vec<&str> {
        self.headers.iter().filter(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str()).collect()
    }
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }
}

enum Reply {
    Http(u16, String),
    Raw(Vec<u8>),
    Silent,
}

type Responder = Arc<dyn Fn(&Seen) -> Reply + Send + Sync>;

fn http(status: u16, body: &Value) -> Reply {
    Reply::Http(status, body.to_string())
}

/// Reads one request (head, then Content-Length bytes).
fn read_request(stream: &mut TcpStream) -> Option<Seen> {
    let mut got = Vec::new();
    let mut chunk = [0u8; 4096];
    let end = loop {
        if let Some(end) = got.windows(4).position(|w| w == b"\r\n\r\n") {
            break end;
        }
        let n = stream.read(&mut chunk).ok().filter(|n| *n > 0)?;
        got.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&got[..end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, path) = (first.next()?.to_owned(), first.next()?.to_owned());
    let headers: Vec<(String, String)> = lines.filter_map(|l| l.split_once(':')).map(|(n, v)| (n.trim().to_owned(), v.trim().to_owned())).collect();
    let length = headers.iter().find(|(n, _)| n.eq_ignore_ascii_case("content-length")).and_then(|(_, v)| v.parse::<usize>().ok()).unwrap_or(0);
    let mut body = got[end + 4..].to_vec();
    while body.len() < length {
        let n = stream.read(&mut chunk).ok().filter(|n| *n > 0)?;
        body.extend_from_slice(&chunk[..n]);
    }
    Some(Seen { method, path, headers, body: String::from_utf8_lossy(&body).into_owned() })
}

/// A fake bridge: records every request, answers with `responder`.
fn fake_bridge(responder: Responder) -> (u16, Arc<Mutex<Vec<Seen>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let log = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (log, responder) = (Arc::clone(&log), Arc::clone(&responder));
            std::thread::spawn(move || {
                let mut stream = stream;
                let Some(request) = read_request(&mut stream) else { return };
                log.lock().unwrap().push(request.clone());
                match responder(&request) {
                    Reply::Http(status, body) => {
                        let text = format!("HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                        let _ = stream.write_all(text.as_bytes());
                    }
                    Reply::Raw(bytes) => {
                        let _ = stream.write_all(&bytes);
                    }
                    Reply::Silent => std::thread::sleep(Duration::from_secs(20)),
                }
            });
        }
    });
    (port, seen)
}

/// A temporary data folder at <appdata>/com.voxvulgi.voxvulgi with a port file, the seat file of
/// agent-1 and a planted agent_bridge.json naming a trap listener.
struct Fixture {
    appdata: PathBuf,
    root: PathBuf,
    key: String,
    port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
    trap: TcpListener,
}

fn seat_file(seat: &str, key: &str) -> String {
    json!({"schema": "voxvulgi.agent_seat.v1", "seat": seat, "seat_key": key, "created_at_ms": 1_765_000_000_000i64}).to_string()
}

impl Fixture {
    /// `answer` answers /agent/command; health and capabilities answer as VoxVulgi with this folder.
    fn new(name: &str, answer: impl Fn(&Value) -> Reply + Send + Sync + 'static) -> Fixture {
        Self::with(name, |profile_root| {
            Arc::new(move |seen: &Seen| match seen.path.as_str() {
                "/agent/health" => Reply::Http(200, r#"{"status":"ok"}"#.into()),
                "/agent/capabilities" => http(200, &capabilities(&profile_root)),
                _ => answer(&seen.json()),
            })
        })
    }

    fn with(name: &str, responder: impl FnOnce(String) -> Responder) -> Fixture {
        let appdata = fresh(Path::new(env!("CARGO_TARGET_TMPDIR")), name).join("appdata");
        let root = appdata.join("com.voxvulgi.voxvulgi");
        fs::create_dir_all(root.join("agent_seats")).unwrap();
        let profile_root = fs::canonicalize(&root).unwrap().to_string_lossy().into_owned();
        let (port, seen) = fake_bridge(responder(profile_root));
        let key = format!("vvseat1.agent-1.{}", hex64());
        fs::write(root.join("agent_bridge_port.txt"), format!("{port}\n")).unwrap();
        fs::write(root.join("agent_seats").join("agent-1.json"), seat_file("agent-1", &key)).unwrap();
        let trap = TcpListener::bind("127.0.0.1:0").unwrap();
        trap.set_nonblocking(true).unwrap();
        let planted = json!({"port": trap.local_addr().unwrap().port(), "pid": std::process::id(), "started_at_ms": 1_765_000_000_000i64, "bridge_token": hex64()});
        fs::write(root.join("agent_bridge.json"), planted.to_string()).unwrap();
        Fixture { appdata, root, key, port, seen, trap }
    }

    fn root(&self) -> &str {
        self.root.to_str().unwrap()
    }

    fn posts(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().iter().filter(|s| s.path == "/agent/command").cloned().collect()
    }

    /// Runs vv with APPDATA in the test folder and no VV_SEAT or VOXVULGI_AGENT_HEADLESS_BASE_DIR
    /// unless `env` sets them. Checks the key and the trap on every run.
    fn vv(&self, args: &[&str], env: &[(&str, &str)]) -> (i32, String, Duration) {
        let mut command = Command::new(env!("CARGO_BIN_EXE_vv"));
        command.args(args).env("APPDATA", &self.appdata).env_remove("VV_SEAT").env_remove("VOXVULGI_AGENT_HEADLESS_BASE_DIR");
        for (name, value) in env {
            command.env(name, value);
        }
        let started = Instant::now();
        let out = command.output().unwrap();
        let took = started.elapsed();
        let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned());
        assert!(!stdout.contains(&self.key) && !stderr.contains(&self.key), "the seat key was printed for {args:?}");
        let secret = &self.key["vvseat1.agent-1.".len()..];
        assert!(!stdout.contains(secret) && !stderr.contains(secret), "part of the seat key was printed for {args:?}");
        match self.trap.accept() {
            Err(e) if e.kind() == ErrorKind::WouldBlock => {}
            other => panic!("the agent_bridge.json port was contacted for {args:?}: {other:?}"),
        }
        (out.status.code().unwrap(), stdout, took)
    }

    fn status(&self) -> (i32, String, Duration) {
        self.vv(&["sourcebook", "status", "--root", self.root(), "--seat", "agent-1"], &[])
    }
}

fn capabilities(profile_root: &str) -> Value {
    json!({"profile": "headless", "profile_root": profile_root, "app_version": "0.2.1", "seat_commands": ["sourcebook.status", "sourcebook.lookup"], "bridge_limits": {}})
}

fn status_result(over_limit: bool) -> Value {
    json!({
        "v": 1, "app_version": "0.2.1", "seat": "agent-1", "today": "2026-12-09", "subjects_active": 12,
        "events": {"past": 40, "upcoming": 3, "unconfirmed": 5},
        "colours": {"dug": 20, "partly": 6, "not_started": 4, "before_start": 2, "no_source": 1, "not_measured": 7},
        "items_in_books": if over_limit { Value::Null } else { json!(900) }, "items_no_event_yet": if over_limit { Value::Null } else { json!(77) },
        "sources_out_of_reach": 2, "tasks": null, "waiting_for_operator": null, "handed_in": null,
        "calls_left": {"this_second": 1, "this_minute": 58}, "over_limit": over_limit, "elapsed_ms": 31, "as_of_ms": 1_765_000_000_000i64,
    })
}

fn completed(request: &Value, result: Value) -> Reply {
    http(200, &json!({"status": "completed", "operation_id": request["operation_id"], "result": result}))
}

/// The command reply of the fixture: status and lookup answers that echo their input.
fn reads(request: &Value) -> Reply {
    match request["command"].as_str() {
        Some("sourcebook.status") => completed(request, status_result(false)),
        _ => completed(request, json!({"kind": request["input"]["kind"], "rows": [{"key": "k1", "known": false}], "next_cursor": null, "elapsed_ms": 4})),
    }
}

fn is_uuid_v4(id: &str) -> bool {
    let b = id.as_bytes();
    id.len() == 36
        && [8, 13, 18, 23].iter().all(|i| b[*i] == b'-')
        && id.chars().enumerate().all(|(i, c)| [8, 13, 18, 23].contains(&i) || c.is_ascii_digit() || ('a'..='f').contains(&c))
        && b[14] == b'4'
        && b"89ab".contains(&b[19])
}

fn error_json(error: &str, msg: &str, retry: Option<u64>) -> Value {
    let mut expected = json!({"error": error, "msg": msg, "next": next(error)});
    if let Some(wait) = retry {
        expected["retry_after_ms"] = json!(wait);
    }
    expected
}

fn parsed(stdout: &str) -> Value {
    serde_json::from_str(stdout.trim()).unwrap_or_else(|e| panic!("{e}: {stdout}"))
}

#[test]
fn wp0366_discovery_order_takes_the_environment_as_a_parameter() {
    let all = |name: &str| match name {
        "VOXVULGI_AGENT_HEADLESS_BASE_DIR" => Some("H:/headless".to_owned()),
        "APPDATA" => Some("A:/appdata".to_owned()),
        "VV_SEAT" => Some("agent-2".to_owned()),
        _ => None,
    };
    let appdata_only = |name: &str| (name == "APPDATA").then(|| "A:/appdata".to_owned());
    let empty_headless = |name: &str| match name {
        "VOXVULGI_AGENT_HEADLESS_BASE_DIR" => Some(" ".to_owned()),
        "APPDATA" => Some("A:/appdata".to_owned()),
        _ => None,
    };
    let nothing = |_: &str| None;
    assert_eq!(client::find_root(Some("R:/root"), &all), Some((PathBuf::from("R:/root"), "--root")));
    assert_eq!(client::find_root(None, &all), Some((PathBuf::from("H:/headless"), "VOXVULGI_AGENT_HEADLESS_BASE_DIR")));
    assert_eq!(client::find_root(None, &appdata_only), Some((Path::new("A:/appdata").join("com.voxvulgi.voxvulgi"), "APPDATA")));
    assert_eq!(client::find_root(None, &empty_headless), Some((Path::new("A:/appdata").join("com.voxvulgi.voxvulgi"), "APPDATA")));
    assert_eq!(client::find_root(Some(""), &appdata_only).map(|r| r.1), Some("APPDATA"));
    assert_eq!(client::find_root(None, &nothing), None);
    assert_eq!(client::find_seat(Some("agent-3"), &all).as_deref(), Some("agent-3"));
    assert_eq!(client::find_seat(None, &all).as_deref(), Some("agent-2"));
    assert_eq!(client::find_seat(None, &nothing), None);
    // the key comes from the seat file only: a seat name that is no name finds no file
    let dir = fresh(Path::new(env!("CARGO_TARGET_TMPDIR")), "seatnames");
    fs::create_dir_all(dir.join("agent_seats")).unwrap();
    fs::write(dir.join("agent_seats").join("agent-1.json"), seat_file("agent-1", "vvseat1.agent-1.x")).unwrap();
    assert_eq!(client::read_key(&dir, "agent-1").as_deref(), Ok("vvseat1.agent-1.x"));
    for bad in ["../agent-1", "Agent-1", "a", "agent_1", "agent-1.json"] {
        assert_eq!(client::read_key(&dir, bad), Err(client::Fault::SeatFile), "{bad}");
    }
}

#[test]
fn wp0366_profile_root_check_normalises_both_sides() {
    // the string rule: \\?\UNC\ is \\, \\?\ goes, trailing separators go, letter case on Windows
    assert_eq!(client::normalise(r"\\?\UNC\server\share"), client::normalise(r"\\server\share"));
    assert_eq!(client::normalise(r"\\?\UNC\server\share\"), client::normalise(r"\\server\share"));
    assert_eq!(client::normalise(r"\\?\D:\Data\Root\"), client::normalise(r"D:\Data\Root"));
    assert_ne!(client::normalise(r"\\server\share"), client::normalise(r"\\server\other"));
    if cfg!(windows) {
        assert_eq!(client::normalise(r"\\?\UNC\SERVER\Share"), client::normalise(r"\\server\share"));
    }
    // the folder rule: the root is canonicalised first
    let dir = fresh(Path::new(env!("CARGO_TARGET_TMPDIR")), "sameroot");
    let canonical = fs::canonicalize(&dir).unwrap().to_string_lossy().into_owned();
    let plain = canonical.strip_prefix(r"\\?\").unwrap_or(&canonical).to_owned();
    let text = dir.to_str().unwrap().to_owned();
    for given in [text.clone(), format!("{text}\\"), text.replace('\\', "/"), text.to_uppercase(), text.to_lowercase()] {
        assert!(client::same_root(Path::new(&given), &canonical), "{given} against {canonical}");
        assert!(client::same_root(Path::new(&given), &format!("{plain}\\")), "{given} against {plain}");
    }
    let other = fresh(Path::new(env!("CARGO_TARGET_TMPDIR")), "otherroot");
    assert!(!client::same_root(&other, &canonical));
    assert!(!client::same_root(&dir.join("missing"), &canonical));
    // through the 8.3 short name (asked of cmd; a process in this test file only)
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let long = fresh(&std::env::temp_dir(), "short_name_check");
        let long_text = fs::canonicalize(&long).unwrap().to_string_lossy().into_owned();
        let out = Command::new("cmd").raw_arg(format!("/C for %I in (\"{}\") do @echo %~sI", long.display())).output().unwrap();
        let short = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let last = |p: &str| p.rsplit('\\').next().unwrap_or_default().to_owned();
        if short.is_empty() || last(&short) == last(&long_text) || !Path::new(&short).is_dir() {
            let reason = format!("SKIP 8.3: the volume of {} gave no short name ({short:?}); 8.3 names are off there", long.display());
            fs::write(long.join("wp0366_8dot3_skip.txt"), &reason).unwrap();
            eprintln!("{reason}");
        } else {
            assert!(client::same_root(Path::new(&short), &long_text), "{short} against {long_text}");
            fs::write(long.join("wp0366_8dot3_checked.txt"), format!("{short} = {long_text}")).unwrap();
        }
    }
}

#[test]
fn wp0366_doctor_status_and_lookup_print_their_fields() {
    let f = Fixture::new("reads", reads);
    let root = f.root().to_owned();
    // doctor: health, capabilities, one sourcebook.status as the seat
    let (code, out, _) = f.vv(&["doctor", "--root", &root, "--seat", "agent-1"], &[]);
    assert_eq!(code, 0, "{out}");
    let doctor = parsed(&out);
    assert_eq!(doctor, json!({"ok": true, "app": "0.2.1", "seat": "agent-1", "root_from": "--root", "seat_commands": ["sourcebook.status", "sourcebook.lookup"], "calls_left": {"this_second": 1, "this_minute": 58}}));
    let paths: Vec<String> = f.seen.lock().unwrap().iter().map(|s| format!("{} {}", s.method, s.path)).collect();
    assert_eq!(paths, ["GET /agent/health", "GET /agent/capabilities", "POST /agent/command"]);
    // the data folder from the environment, the seat from VV_SEAT
    let (_, out, _) = f.vv(&["doctor"], &[("VOXVULGI_AGENT_HEADLESS_BASE_DIR", &root), ("VV_SEAT", "agent-1")]);
    assert_eq!(parsed(&out)["root_from"], json!("VOXVULGI_AGENT_HEADLESS_BASE_DIR"));
    let (_, out, _) = f.vv(&["doctor", "--seat", "agent-1"], &[]);
    assert_eq!(parsed(&out)["root_from"], json!("APPDATA"));
    let (_, out, _) = f.vv(&["doctor", "--root", &root, "--seat", "agent-1"], &[("VOXVULGI_AGENT_HEADLESS_BASE_DIR", "Z:/nowhere")]);
    assert_eq!(parsed(&out)["root_from"], json!("--root"));
    // status: the command's result object, or the operator lines word for word
    let (code, out, _) = f.status();
    assert_eq!((code, parsed(&out)), (0, status_result(false)));
    let (code, out, _) = f.vv(&["sourcebook", "status", "--for", "operator", "--root", &root, "--seat", "agent-1"], &[]);
    assert_eq!(code, 0);
    assert_eq!(
        out.replace("\r\n", "\n"),
        "VoxVulgi 0.2.1, seat agent-1, today 2026-12-09.\n\
         12 subjects; 40 past and 3 upcoming events, 5 unconfirmed.\n\
         Past events: 20 dug, 6 partly, 4 not started, 2 before the archives start, 1 with no readable source, 7 not measured yet.\n\
         900 items in books, 77 of them under No event yet.\n\
         2 sources out of reach.\n\
         This seat may make 1 more calls this second and 58 more this minute.\n"
    );
    let over = Fixture::new("overlimit", |request: &Value| completed(request, status_result(true)));
    let (_, out, _) = over.vv(&["sourcebook", "status", "--for", "operator", "--root", over.root(), "--seat", "agent-1"], &[]);
    assert_eq!(out.replace("\r\n", "\n").lines().nth(3), Some("Too many items to count."));
    // lookup: the keys in order, --service/--url as one {service, url} key; the range flags
    let (code, out, _) = f.vv(&["sourcebook", "lookup", "source", "youtube:@one", "0123456789abcdef0123456789abcdef", "--service", "instagram", "--url", "https://www.instagram.com/two/", "--root", &root, "--seat", "agent-1"], &[]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(parsed(&out), json!({"kind": "source", "rows": [{"key": "k1", "known": false}], "next_cursor": null, "elapsed_ms": 4}));
    let (code, _, _) = f.vv(&["sourcebook", "lookup", "event", "--subject", "s1", "--from", "2026-01-01", "--to", "2026-12-31", "--limit", "20", "--cursor", "c1.ab", "--root", &root, "--seat", "agent-1"], &[]);
    assert_eq!(code, 0);
    let posts = f.posts();
    let inputs: Vec<Value> = posts.iter().map(|p| p.json()["input"].clone()).collect();
    assert_eq!(inputs[inputs.len() - 2], json!({"kind": "source", "keys": ["youtube:@one", "0123456789abcdef0123456789abcdef", {"service": "instagram", "url": "https://www.instagram.com/two/"}]}));
    assert_eq!(inputs[inputs.len() - 1], json!({"kind": "event", "subject_id": "s1", "from_day": "2026-01-01", "to_day": "2026-12-31", "limit": 20, "cursor": "c1.ab"}));
    // every POST: Host 127.0.0.1:<port>, no Origin, exactly {seat_key, operation_id, command, input}
    let mut ids = BTreeSet::new();
    for post in &posts {
        assert_eq!(post.header("host"), [format!("127.0.0.1:{}", f.port)]);
        assert!(post.header("origin").is_empty());
        assert_eq!(post.header("content-type"), ["application/json"]);
        assert_eq!(post.header("connection"), ["close"]);
        assert_eq!(post.header("content-length"), [post.body.len().to_string()]);
        let body = post.json();
        let fields: BTreeSet<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(fields, BTreeSet::from(["seat_key", "operation_id", "command", "input"]));
        assert_eq!(body["seat_key"], json!(f.key));
        let id = body["operation_id"].as_str().unwrap();
        assert!(is_uuid_v4(id), "{id}");
        assert!(ids.insert(id.to_owned()), "operation ids are fresh");
        assert!(["sourcebook.status", "sourcebook.lookup"].contains(&body["command"].as_str().unwrap()));
    }
    assert_eq!(posts.len(), 8);
    for get in f.seen.lock().unwrap().iter().filter(|s| s.method == "GET") {
        assert_eq!(get.header("host"), [format!("127.0.0.1:{}", f.port)]);
        assert!(get.header("origin").is_empty() && get.body.is_empty());
    }
    // help
    let (code, out, _) = f.vv(&["sourcebook", "lookup", "--help"], &[]);
    assert_eq!(code, 0);
    assert!(out.contains("vv sourcebook lookup <source|subject|event|picture> <key>..."));
}

#[test]
fn wp0366_every_answer_row_maps_to_one_of_eight() {
    let row: Arc<Mutex<(u16, String)>> = Arc::new(Mutex::new((200, String::new())));
    let current = Arc::clone(&row);
    let f = Fixture::new("errors", move |_: &Value| {
        let (status, body) = current.lock().unwrap().clone();
        Reply::Http(status, body)
    });
    let bridge = |status: u16, code: &str| (status, json!({"error": format!("Bridge sentence for {code}."), "code": code}), format!("Bridge sentence for {code}."));
    let registry = |status: u16, code: &str| (status, json!({"status": "failed", "operation_id": "x", "error": format!("Registry sentence for {code}."), "code": code}), format!("Registry sentence for {code}."));
    let mut rows: Vec<((u16, Value, String), &str, Option<u64>)> = vec![
        (bridge(400, "bad_request"), "BAD_INPUT", None),
        (bridge(413, "body_too_large"), "BAD_INPUT", None),
        (bridge(431, "headers_too_large"), "BAD_INPUT", None),
        (bridge(411, "length_required"), "BAD_INPUT", None),
        ((400, json!({"error": "The operation id is not a UUID."}), "The operation id is not a UUID.".into()), "BAD_INPUT", None),
        (registry(422, "INVALID_INPUT"), "BAD_INPUT", None),
        (registry(413, "TOO_LARGE"), "BAD_INPUT", None),
        (registry(422, "OPERATION_REUSED"), "BAD_INPUT", None),
        (registry(404, "NOT_FOUND"), "UNKNOWN_ID", None),
        (bridge(403, "seat_refused"), "NOT_PERMITTED", None),
        (bridge(403, "not_permitted"), "NOT_PERMITTED", None),
        (bridge(403, "actor_mismatch"), "NOT_PERMITTED", None),
        (bridge(403, "token_required"), "NOT_PERMITTED", None),
        (bridge(403, "origin_refused"), "NOT_PERMITTED", None),
        (bridge(400, "host_refused"), "NOT_PERMITTED", None),
        (bridge(421, "host_refused"), "NOT_PERMITTED", None),
        (registry(403, "NOT_PERMITTED"), "NOT_PERMITTED", None),
        ((429, json!({"error": "This seat may make 2 calls a second.", "code": "too_many", "limit": "2_per_second", "retry_after_ms": 750, "reset_at_ms": 1}), "This seat may make 2 calls a second.".into()), "TOO_MANY", Some(750)),
        ((429, json!({"status": "failed", "error": "Two agent reads are running; try again in a moment.", "code": "BUSY", "retry_after_ms": 500}), "Two agent reads are running; try again in a moment.".into()), "STORE_BUSY", Some(500)),
        (bridge(429, "rate_limited"), "STORE_BUSY", None),
        (bridge(503, "too_many_connections"), "STORE_BUSY", None),
        (bridge(408, "request_timeout"), "STORE_BUSY", None),
        ((500, json!({"error": "Internal."}), "Internal.".into()), "STORE_BUSY", None),
        ((502, json!(null), "VoxVulgi answered HTTP 502.".into()), "STORE_BUSY", None),
        (registry(503, "NOT_READY"), "APP_NOT_READY", None),
        ((404, json!({"error": "No such route."}), "No such route.".into()), "APP_NOT_READY", None),
        ((200, json!({"status": "completed", "operation_id": "x"}), "VoxVulgi answered without a result.".into()), "APP_NOT_READY", None),
    ];
    for code in ["STORE_SLOW", "STORE_CONFLICT", "STORE_REFUSED", "STORE_UNAVAILABLE", "JOURNAL_UNAVAILABLE", "JOURNAL_FAILED", "REV_CONFLICT", "CANCELLED"] {
        rows.push((registry(422, code), "STORE_BUSY", None));
    }
    for ((status, body, msg), error, retry) in rows {
        *row.lock().unwrap() = (status, if body.is_null() { "upstream".into() } else { body.to_string() });
        let (code, out, _) = f.status();
        assert_eq!(code, 3, "{status} {body}");
        assert_eq!(parsed(&out), error_json(error, &msg, retry), "{status} {body}");
    }
    // vv's own BAD_INPUT: unknown subcommand, flag or key form; nothing is sent
    let before = f.seen.lock().unwrap().len();
    let root = f.root().to_owned();
    for args in [
        vec!["sourcebook", "nope"],
        vec!["sourcebook"],
        vec!["doctor", "extra", "--root", &root, "--seat", "agent-1"],
        vec!["sourcebook", "status", "--bogus", "x", "--root", &root, "--seat", "agent-1"],
        vec!["sourcebook", "status", "--for", "agent", "--root", &root, "--seat", "agent-1"],
        vec!["sourcebook", "status", "--root", &root, "--root", &root, "--seat", "agent-1"],
        vec!["sourcebook", "status", "--root"],
        vec!["sourcebook", "lookup", "planet", "x", "--root", &root, "--seat", "agent-1"],
        vec!["sourcebook", "lookup", "--root", &root, "--seat", "agent-1"],
        vec!["sourcebook", "lookup", "event", "--limit", "many", "--root", &root, "--seat", "agent-1"],
        vec!["sourcebook", "lookup", "source", "--service", "youtube", "--root", &root, "--seat", "agent-1"],
        vec!["doctor", "--for", "operator", "--root", &root, "--seat", "agent-1"],
    ] {
        let (code, out, _) = f.vv(&args, &[]);
        assert_eq!(code, 3, "{args:?}");
        let answer = parsed(&out);
        assert_eq!((answer["error"].as_str(), answer["next"].as_str()), (Some("BAD_INPUT"), Some(next("BAD_INPUT"))), "{args:?}");
        assert_eq!(answer.as_object().unwrap().len(), 3);
    }
    assert_eq!(f.seen.lock().unwrap().len(), before, "a usage error sends nothing");
    // the safety-copy commands keep their exit code 1 for usage errors
    assert_eq!(f.vv(&["verify"], &[]).0, 1);
}

#[test]
fn wp0366_seat_problems_are_not_permitted_and_send_nothing() {
    let f = Fixture::new("seats", reads);
    let root = f.root().to_owned();
    fs::write(f.root.join("agent_seats").join("agent-3.json"), seat_file("agent-1", &f.key)).unwrap();
    fs::write(f.root.join("agent_seats").join("agent-4.json"), json!({"schema": "voxvulgi.agent_seats.v1", "seat": "agent-4", "seat_key": f.key}).to_string()).unwrap();
    fs::write(f.root.join("agent_seats").join("agent-5.json"), "not json").unwrap();
    let cases: [(Vec<&str>, &str); 5] = [
        (vec!["sourcebook", "status", "--root", &root], "No seat named; give --seat <name> or set VV_SEAT."),
        (vec!["sourcebook", "status", "--root", &root, "--seat", "agent-2"], "The seat file of this seat is missing or is not a seat file."),
        (vec!["sourcebook", "status", "--root", &root, "--seat", "agent-3"], "The seat file of this seat is missing or is not a seat file."),
        (vec!["doctor", "--root", &root, "--seat", "agent-4"], "The seat file of this seat is missing or is not a seat file."),
        (vec!["doctor", "--root", &root, "--seat", "agent-5"], "The seat file of this seat is missing or is not a seat file."),
    ];
    for (args, msg) in cases {
        let (code, out, _) = f.vv(&args, &[]);
        assert_eq!((code, parsed(&out)), (3, error_json("NOT_PERMITTED", msg, None)), "{args:?}");
    }
    assert!(f.seen.lock().unwrap().is_empty(), "no request without a seat key");
    let (code, _, _) = f.vv(&["sourcebook", "status", "--root", &root], &[("VV_SEAT", "agent-1")]);
    assert_eq!(code, 0);
}

#[test]
fn wp0366_app_not_ready_within_4_s_and_no_key_sent() {
    let not_ready = |f: &Fixture, msg: &str| {
        let (code, out, took) = f.status();
        assert_eq!((code, parsed(&out)), (3, error_json("APP_NOT_READY", msg, None)));
        assert!(took < Duration::from_secs(4), "{msg}: {took:?}");
        assert!(f.posts().is_empty(), "{msg}: the key was sent");
    };
    // no port file
    let f = Fixture::new("noport", reads);
    let port_file = f.root.join("agent_bridge_port.txt");
    fs::write(&port_file, "").unwrap();
    not_ready(&f, &format!("No port number in {}; VoxVulgi is not open on this data folder.", port_file.display()));
    let g = Fixture::new("noportfile", reads);
    let (code, out, _) = g.vv(&["sourcebook", "status", "--root", g.root.join("missing").to_str().unwrap(), "--seat", "agent-1"], &[]);
    assert_eq!((code, parsed(&out)["error"].clone()), (3, json!("APP_NOT_READY")));
    // a closed port
    let closed = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let f = Fixture::new("closed", reads);
    fs::write(f.root.join("agent_bridge_port.txt"), closed.to_string()).unwrap();
    not_ready(&f, &format!("Nothing answers on port {closed}."));
    // a silent server, a health body other than {"status":"ok"}, a health 503
    let silent = Fixture::with("silent", |_| Arc::new(|_: &Seen| Reply::Silent));
    not_ready(&silent, &format!("Port {} did not answer /agent/health and /agent/capabilities within 3 s.", silent.port));
    for body in [r#"{"status": "ok"}"#, r#"{"status":"OK"}"#, r#"{"status":"ok","app":"x"}"#] {
        let other = Fixture::with("healthbody", move |_| Arc::new(move |_: &Seen| Reply::Http(200, body.into())));
        not_ready(&other, &format!("The program on port {} did not answer as VoxVulgi.", other.port));
    }
    let down = Fixture::with("health503", |_| Arc::new(|_: &Seen| Reply::Http(503, r#"{"status":"ok"}"#.into())));
    not_ready(&down, &format!("Port {} did not answer /agent/health and /agent/capabilities within 3 s.", down.port));
    // capabilities naming another folder: no POST
    let elsewhere = fresh(Path::new(env!("CARGO_TARGET_TMPDIR")), "elsewhere");
    let elsewhere = fs::canonicalize(elsewhere).unwrap().to_string_lossy().into_owned();
    let foreign = Fixture::with("otherprofile", move |_| {
        Arc::new(move |seen: &Seen| match seen.path.as_str() {
            "/agent/health" => Reply::Http(200, r#"{"status":"ok"}"#.into()),
            "/agent/capabilities" => http(200, &capabilities(&elsewhere)),
            _ => http(200, &json!({"status": "completed", "result": {}})),
        })
    });
    not_ready(&foreign, &format!("The VoxVulgi on port {} uses another data folder.", foreign.port));
    // answers cut short: no status line, no Content-Length, a body shorter than Content-Length
    let cut = "The answer was cut short or had no status line or Content-Length.";
    for raw in [
        b"garbage\r\n\r\n{}".to_vec(),
        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"status\":\"completed\",\"result\":{}}".to_vec(),
        b"HTTP/1.1 200 OK\r\nContent-Length: 400\r\n\r\n{\"status\":\"completed\"".to_vec(),
        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}".to_vec(),
        Vec::new(),
    ] {
        let f = Fixture::new("cut", move |_: &Value| Reply::Raw(raw.clone()));
        let (code, out, took) = f.status();
        assert_eq!((code, parsed(&out)), (3, error_json("APP_NOT_READY", cut, None)));
        assert!(took < Duration::from_secs(4));
    }
    // a capabilities answer cut short is APP_NOT_READY before any POST
    let f = Fixture::with("capscut", |_| {
        Arc::new(|seen: &Seen| match seen.path.as_str() {
            "/agent/health" => Reply::Http(200, r#"{"status":"ok"}"#.into()),
            _ => Reply::Raw(b"HTTP/1.1 200 OK\r\n\r\n".to_vec()),
        })
    });
    not_ready(&f, cut);
}

#[test]
fn wp0366_no_complete_command_answer_in_10_s_is_store_busy() {
    let f = Fixture::new("late", |_: &Value| Reply::Silent);
    let (code, out, took) = f.status();
    assert_eq!((code, parsed(&out)), (3, error_json("STORE_BUSY", "No complete answer within 10 s.", None)));
    assert!(took >= Duration::from_secs(9) && took < Duration::from_secs(14), "{took:?}");
    assert_eq!(f.posts().len(), 1, "vv does not retry by itself");
}

/// Field names a source reads with `x["name"]` or `.get("name")`.
fn read_fields(text: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for opener in ["[\"", ".get(\""] {
        for (at, _) in text.match_indices(opener) {
            let rest = &text[at + opener.len()..];
            let name = &rest[..rest.find('"').unwrap()];
            let close = &rest[name.len() + 1..];
            // flags such as `flags.get("--seat")` are command-line words, not answer fields
            // `x["name"] = …` writes vv's own output; it is not a field read from an answer
            if (close.starts_with(']') || close.starts_with(')')) && !close.starts_with("] = ") && !name.starts_with("--") {
                names.insert(name.to_owned());
            }
        }
    }
    names
}

#[test]
fn wp0366_vv_reads_only_the_contract_fields() {
    // A30: every field vv reads is in interface.vv.fields_read or the output of interface.commands
    let fields_read = ["schema", "seat", "seat_key", "profile_root", "app_version", "seat_commands", "status", "operation_id", "result", "error", "code", "retry_after_ms"];
    let status_output = [
        "v", "app_version", "seat", "today", "subjects_active", "events", "past", "upcoming", "unconfirmed", "colours", "dug", "partly", "not_started", "before_start", "no_source",
        "not_measured", "items_in_books", "items_no_event_yet", "sources_out_of_reach", "tasks", "waiting_for_operator", "handed_in", "calls_left", "this_second", "this_minute",
        "over_limit", "elapsed_ms", "as_of_ms",
    ];
    let allowed: BTreeSet<&str> = fields_read.into_iter().chain(status_output).collect();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut all = BTreeSet::new();
    for file in ["client.rs", "agent.rs"] {
        let text = fs::read_to_string(src.join(file)).unwrap();
        let fields = read_fields(&text);
        for field in &fields {
            assert!(allowed.contains(field.as_str()), "{file} reads {field}, which the contract does not list");
        }
        all.extend(fields);
        // decision standing-rule: no delete in the client; decision read-client: no bridge file
        for needle in ["remove_file", "remove_dir", "agent_bridge.json", "bridge_token", "config"] {
            assert!(!text.contains(needle), "{file} names {needle}");
        }
    }
    for needed in ["seat_key", "profile_root", "result", "code", "retry_after_ms", "calls_left", "seat_commands"] {
        assert!(all.contains(needed), "the scan finds {needed}");
    }
    // main.rs routes the two read commands before its own parser
    let main = fs::read_to_string(src.join("main.rs")).unwrap().replace("\r\n", "\n");
    let route = main.find("Some(\"doctor\" | \"sourcebook\")").expect("routing line");
    assert!(route < main.find("let args = match parse(raw)").unwrap());
}
