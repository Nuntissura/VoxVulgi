//! WP-0366: unit tests of `agent_seats.rs` (lead ruling: own file, own 700-line budget).

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

type Rows = Arc<Mutex<Vec<(String, Value)>>>;

/// One temporary profile with a counting writer (fails at write `fail_at`, 0 = never) and a
/// recording trace sink. Every test builds its own state; none touches the process state.
struct Kit {
    _dir: tempfile::TempDir,
    paths: AppPaths,
    rows: Rows,
    writes: Arc<AtomicUsize>,
    fail_at: Arc<AtomicUsize>,
}

fn kit() -> Kit {
    let dir = tempfile::tempdir().expect("tempdir");
    let paths = AppPaths::new(dir.path().to_path_buf());
    Kit { _dir: dir, paths, rows: Rows::default(), writes: Arc::default(), fail_at: Arc::default() }
}

impl Kit {
    fn env(&self, safe_mode: bool) -> SeatEnv {
        let (rows, writes, fail_at) = (Arc::clone(&self.rows), Arc::clone(&self.writes), Arc::clone(&self.fail_at));
        SeatEnv {
            paths: self.paths.clone(),
            write: Box::new(move |path: &Path, text: &str| {
                if writes.fetch_add(1, Ordering::SeqCst) + 1 == fail_at.load(Ordering::SeqCst) {
                    return Err(std::io::Error::other("injected write failure"));
                }
                voxvulgi_engine::persistence::atomic_write_text(path, text)
            }),
            trace: Box::new(move |event: &'static str, details: Value, _level: &'static str| rows.lock().unwrap().push((event.to_string(), details))),
            now_ms: Box::new(|| 1_765_000_000_000),
            safe_mode,
        }
    }

    fn fail_next(&self, step: usize) {
        self.writes.store(0, Ordering::SeqCst);
        self.fail_at.store(step, Ordering::SeqCst);
    }

    fn list(&self) -> Option<Vec<u8>> {
        std::fs::read(self.paths.config_dir().join("agent_seats.json")).ok()
    }

    fn seat_path(&self, seat: &str) -> PathBuf {
        self.paths.base_dir.join("agent_seats").join(format!("{seat}.json"))
    }

    /// The key as vv reads it from the seat file (kept in memory, never printed).
    fn key(&self, seat: &str) -> String {
        let file: Value = serde_json::from_str(&std::fs::read_to_string(self.seat_path(seat)).unwrap()).unwrap();
        file["seat_key"].as_str().unwrap().to_string()
    }

    fn rows(&self) -> Vec<(String, Value)> {
        self.rows.lock().unwrap().clone()
    }
}

fn fresh() -> RwLock<SeatState> {
    RwLock::new(SeatState::new(Arc::new(SeatLimiter::with_clocks(Box::new(|| 0), Box::new(|| 0)))))
}

fn verifies(lock: &RwLock<SeatState>, key: &str) -> bool {
    guard::verify_seat(&bridge_view_of(lock).0, key, None).is_ok()
}

fn code<T>(result: Result<T, SeatError>) -> &'static str {
    result.err().map_or("ok", |error| error.code)
}

fn keys(value: &Value) -> Vec<String> {
    let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    keys
}

#[test]
fn wp0373_public_job_keeps_keys_and_refuses_disabled_or_orphaned_seats() {
    let k = kit();
    let env = k.env(false);
    let lock = fresh();
    assert_eq!(code(provision_in(&lock, &k.env(true), "agent-1")), "safe_mode");
    assert_eq!(code(provision_in(&lock, &env, "../bad")), "bad_name");
    assert!(k.list().is_none());
    provision_in(&lock, &env, "agent-1").unwrap();
    let key = k.key("agent-1");
    let restarted = fresh();
    provision_in(&restarted, &env, "agent-1").unwrap();
    assert!(verifies(&restarted, &key));
    assert_eq!(k.writes.load(Ordering::SeqCst), 2);
    change_in(&restarted, &env, SeatOp::SetEnabled("agent-1", false)).unwrap();
    assert_eq!(code(provision_in(&fresh(), &env, "agent-1")), "disabled");
    k.fail_next(2);
    assert_eq!(code(provision_in(&restarted, &env, "agent-2")), "seat_not_made");
    assert_eq!(code(provision_in(&fresh(), &env, "agent-2")), "orphan");
    assert_eq!(k.writes.load(Ordering::SeqCst), 2);
}

#[test]
fn wp0373_public_job_respects_enabled_limit_and_missing_files() {
    let k = kit();
    let env = k.env(false);
    let lock = fresh();
    for seat in ["agent-1", "agent-2", "agent-3"] {
        provision_in(&lock, &env, seat).unwrap();
    }
    assert_eq!(code(provision_in(&lock, &env, "agent-4")), "too_many_enabled");
    assert!(!k.seat_path("agent-4").exists());
    let other = kit();
    assert_eq!(code(provision_in(&lock, &other.env(false), "agent-1")), "missing");
    assert!(other.list().is_none());
}

#[test]
fn wp0366_seat_record_formats() {
    let k = kit();
    let env = k.env(false);
    let lock = fresh();
    assert_eq!(status_in(&lock, &env).record_state, "missing");
    change_in(&lock, &env, SeatOp::Make("agent-1")).unwrap();
    let key = k.key("agent-1");
    let text = String::from_utf8(k.list().unwrap()).unwrap();
    assert!(text.ends_with("}\n"));
    let list: Value = serde_json::from_str(&text).unwrap();
    assert_eq!((keys(&list), list["schema"].as_str()), (vec!["schema".to_string(), "seats".to_string()], Some(RECORD_SCHEMA)));
    assert_eq!(keys(&list["seats"][0]), ["created_at_ms", "enabled", "key_sha256", "seat"]);
    assert!(list["seats"][0]["key_sha256"] == guard::seat_key_sha256(&key), "the list holds the key's SHA-256");
    let file: Value = serde_json::from_str(&std::fs::read_to_string(k.seat_path("agent-1")).unwrap()).unwrap();
    assert_eq!(keys(&file), ["created_at_ms", "schema", "seat", "seat_key"]);
    assert_eq!((file["schema"].as_str(), file["seat"].as_str()), (Some(SEAT_FILE_SCHEMA), Some("agent-1")));
    let secret = key.strip_prefix("vvseat1.agent-1.").unwrap_or_default();
    assert!(secret.len() == 64 && secret.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)), "key shape");
    let loaded = fresh();
    load_into(&loaded, &env);
    let loaded_ok = loaded.read().unwrap().state == RecordState::Ok;
    assert!(loaded_ok && verifies(&loaded, &key));
    // Every malformed form: unreadable, one row, every key refused, every change refused, file untouched.
    let seat = |name: &str, enabled: bool| json!({"seat": name, "key_sha256": "a".repeat(64), "enabled": enabled, "created_at_ms": 1});
    let list_of = |seats: Vec<Value>| json!({"schema": RECORD_SCHEMA, "seats": seats}).to_string();
    let mut unknown = seat("agent-1", true);
    unknown["note"] = json!("x");
    let cases = [
        ("not json".to_string(), "not_json"),
        (json!({"schema": "voxvulgi.agent_seats.v2", "seats": []}).to_string(), "bad_schema"),
        (json!({"schema": RECORD_SCHEMA, "seats": [], "extra": 1}).to_string(), "bad_schema"),
        (json!({"schema": RECORD_SCHEMA, "seats": {}}).to_string(), "bad_schema"),
        (list_of(vec![seat("Agent-1", true)]), "bad_seat"),
        (list_of(vec![json!({"seat": "agent-1", "key_sha256": "A".repeat(64), "enabled": true, "created_at_ms": 1})]), "bad_seat"),
        (list_of(vec![json!({"seat": "agent-1", "key_sha256": "a".repeat(63), "enabled": true, "created_at_ms": 1})]), "bad_seat"),
        (list_of(vec![seat("agent-1", true), seat("agent-1", false)]), "bad_seat"),
        (list_of(vec![unknown]), "bad_seat"),
        (list_of((1..=5).map(|n| seat(&format!("agent-{n}"), false)).collect()), "too_many"),
        (list_of((1..=4).map(|n| seat(&format!("agent-{n}"), true)).collect()), "too_many"),
    ];
    for (text, reason) in cases {
        std::fs::write(k.paths.config_dir().join("agent_seats.json"), &text).unwrap();
        let rows = k.rows().len();
        let lock = fresh();
        load_into(&lock, &env);
        assert_eq!(lock.read().unwrap().state, RecordState::Unreadable, "{reason}");
        for _ in 0..2 {
            let status = status_in(&lock, &env);
            assert_eq!((status.record_state, status.next_name, status.seats.len()), ("unreadable", None, 0));
        }
        assert_eq!(k.rows()[rows..], [("agent_seats_unreadable".to_string(), json!({"reason": reason}))], "{reason}");
        assert!(!verifies(&lock, &key));
        assert_eq!(code(change_in(&lock, &env, SeatOp::Make("agent-2"))), "record_unreadable");
        assert_eq!(code(change_in(&lock, &env, SeatOp::SetEnabled("agent-1", false))), "record_unreadable");
        assert_eq!(code(change_in(&lock, &env, SeatOp::NewKey("agent-1"))), "record_unreadable");
        assert!(k.list().unwrap() == text.as_bytes(), "{reason}: the list is never written while unreadable");
    }
    // A poisoned lock: every key refused, every change write_failed, one row.
    std::fs::write(k.paths.config_dir().join("agent_seats.json"), &text).unwrap();
    let lock = fresh();
    load_into(&lock, &env);
    assert!(verifies(&lock, &key));
    std::thread::scope(|scope| {
        let _ = scope.spawn(|| { let _guard = lock.write().unwrap(); panic!("poison the seat lock"); }).join();
    });
    let rows = k.rows().len();
    for _ in 0..3 {
        assert_eq!(code(change_in(&lock, &env, SeatOp::Make("agent-2"))), "write_failed");
        assert_eq!(status_in(&lock, &env).record_state, "unreadable");
    }
    assert_eq!(k.rows()[rows..], [("agent_seats_unreadable".to_string(), json!({"reason": "poisoned"}))]);
    assert!(!verifies(&lock, &key));
    assert!(k.list().unwrap() == text.as_bytes());
}

#[test]
fn wp0366_seat_load_rules() {
    let k = kit();
    let env = k.env(false);
    // not_loaded: the bridge refuses every key, whatever the registry holds.
    let made = fresh();
    for name in ["agent-1", "agent-2", "agent-3"] {
        change_in(&made, &env, SeatOp::Make(name)).unwrap();
    }
    let keys: Vec<String> = ["agent-1", "agent-2", "agent-3"].iter().map(|name| k.key(name)).collect();
    let not_loaded = fresh();
    not_loaded.write().unwrap().registry = made.read().unwrap().registry.clone();
    assert!(keys.iter().all(|key| !verifies(&not_loaded, key)));
    // A make before the bridge load reads the list first and keeps the three seats.
    let change = change_in(&not_loaded, &env, SeatOp::Make("agent-4")).unwrap();
    assert_eq!((change.done.action, change.done.enabled), ("made", false), "3 enabled: made disabled");
    assert_eq!(change.status.seats.iter().map(|row| row.seat.as_str()).collect::<Vec<_>>(), ["agent-1", "agent-2", "agent-3", "agent-4"]);
    assert!(keys.iter().all(|key| verifies(&not_loaded, key)));
    assert_eq!(code(change_in(&not_loaded, &env, SeatOp::Make("agent-5"))), "too_many_seats");
    // A damaged list moved aside: the next status answers missing and a make succeeds.
    let list = k.paths.config_dir().join("agent_seats.json");
    std::fs::write(&list, "{").unwrap();
    let lock = fresh();
    load_into(&lock, &env);
    assert_eq!(code(change_in(&lock, &env, SeatOp::Make("agent-1"))), "record_unreadable");
    std::fs::rename(&list, k.paths.config_dir().join("agent_seats.json.aside")).unwrap();
    assert_eq!(lock.read().unwrap().state, RecordState::Unreadable, "only status reads it again");
    assert_eq!(status_in(&lock, &env).record_state, "missing");
    assert_eq!(code(change_in(&lock, &env, SeatOp::Make("agent-1"))), "ok");
    assert_eq!(status_in(&lock, &env).record_state, "ok");
    assert!(verifies(&lock, &k.key("agent-1")) && !keys.iter().any(|key| verifies(&lock, key)));
}

#[test]
fn wp0366_seat_make_enable_new_key() {
    let k = kit();
    let env = k.env(false);
    let lock = fresh();
    assert_eq!(status_in(&lock, &env).next_name.as_deref(), Some("agent-1"));
    let made = change_in(&lock, &env, SeatOp::Make("agent-1")).unwrap();
    let seat_file = super::super::sourcebook_tiles::display(&k.seat_path("agent-1"));
    assert_eq!(made.done, SeatDone { action: "made", seat: "agent-1".into(), enabled: true, seat_file: seat_file.clone() });
    assert!(!seat_file.starts_with(r"\\?\") && made.status.seats[0].seat_file == seat_file);
    assert_eq!(made.status.next_name.as_deref(), Some("agent-2"));
    assert_eq!(k.rows().last().unwrap(), &("agent_seat_changed".to_string(), json!({"seat": "agent-1", "action": "made"})));
    assert!(verifies(&lock, &k.key("agent-1")), "a change is seen by the very next bridge request");
    change_in(&lock, &env, SeatOp::Make("agent-2")).unwrap();
    change_in(&lock, &env, SeatOp::Make("agent-3")).unwrap();
    let fourth = change_in(&lock, &env, SeatOp::Make("worker-x")).unwrap();
    assert!(!fourth.done.enabled && fourth.status.next_name.is_none());
    assert_eq!(code(change_in(&lock, &env, SeatOp::Make("agent-4"))), "too_many_seats");
    assert_eq!(code(change_in(&lock, &env, SeatOp::SetEnabled("worker-x", true))), "too_many_enabled");
    assert_eq!(code(change_in(&lock, &env, SeatOp::Make("agent-1"))), "name_taken");
    assert_eq!(code(change_in(&lock, &env, SeatOp::SetEnabled("nobody", true))), "unknown_seat");
    assert_eq!(code(change_in(&lock, &env, SeatOp::NewKey("nobody"))), "unknown_seat");
    let (too_long, longest) = (format!("a{}", "b".repeat(31)), format!("a{}", "b".repeat(30)));
    for bad in ["a", "Agent", "1agent", "-agent", "agent_1", "agent.1", "agent 1", "", "ägent", too_long.as_str()] {
        assert_eq!(code(change_in(&fresh(), &k.env(false), SeatOp::Make(bad))), "bad_name", "{bad}");
    }
    for good in ["ab", "a-", "agent-1", longest.as_str()] {
        let probe = format!("vvseat1.{good}.{}", "0".repeat(64));
        assert!(name_ok(good) && guard::parse_seat_key(&probe).is_some(), "{good}");
    }
    // Disable: the key is refused, the file stays; a repeated Disable is a no-op without a row.
    let rows = k.rows().len();
    assert_eq!(change_in(&lock, &env, SeatOp::SetEnabled("agent-1", false)).unwrap().done.action, "disabled");
    assert!(!verifies(&lock, &k.key("agent-1")) && k.seat_path("agent-1").exists());
    assert_eq!(change_in(&lock, &env, SeatOp::SetEnabled("agent-1", false)).unwrap().done.action, "disabled");
    assert_eq!(k.rows().len(), rows + 1);
    assert_eq!(change_in(&lock, &env, SeatOp::SetEnabled("worker-x", true)).unwrap().done.enabled, true);
    // Safe Mode refuses every change in order before anything else; reads still verify.
    let safe = k.env(true);
    for op in [SeatOp::Make("Bad Name"), SeatOp::SetEnabled("agent-2", false), SeatOp::NewKey("agent-2")] {
        assert_eq!(change_in(&lock, &safe, op), Err(SAFE_MODE));
    }
    assert!(status_in(&lock, &safe).safe_mode && verifies(&lock, &k.key("agent-2")));
    // New key: the old key refused, the new one accepted, the made time kept, the log kept.
    let limiter = Arc::clone(&lock.read().unwrap().limiter);
    limiter.admit("agent-2").unwrap();
    limiter.admit("agent-2").unwrap();
    let old = k.key("agent-2");
    let created = lock.read().unwrap().registry.find("agent-2").unwrap().created_at_ms;
    assert_eq!(change_in(&lock, &env, SeatOp::NewKey("agent-2")).unwrap().done.action, "new_key");
    let new = k.key("agent-2");
    assert!(old != new && verifies(&lock, &new) && !verifies(&lock, &old));
    assert_eq!(lock.read().unwrap().registry.find("agent-2").unwrap().created_at_ms, created);
    change_in(&lock, &env, SeatOp::SetEnabled("agent-2", false)).unwrap();
    change_in(&lock, &env, SeatOp::SetEnabled("agent-2", true)).unwrap();
    assert_eq!(limiter.admit("agent-2").unwrap_err().code, "too_many", "New key, Disable and Enable keep the log");
    let row = status_in(&lock, &env).seats.into_iter().find(|row| row.seat == "agent-2").unwrap();
    assert_eq!((row.calls_last_minute, row.last_call_at_ms), (2, Some(0)));
    assert!(k.rows().iter().filter(|(event, _)| event == "agent_seat_changed").all(|(_, details)| keys(details) == ["action", "seat"]));
}

#[test]
fn wp0366_seat_write_faults() {
    let k = kit();
    let env = k.env(false);
    let lock = fresh();
    let changed = || k.rows().iter().filter(|(event, _)| event == "agent_seat_changed").count();
    k.fail_next(1);
    assert_eq!(code(change_in(&lock, &env, SeatOp::Make("agent-1"))), "write_failed");
    assert!(!k.seat_path("agent-1").exists() && k.list().is_none() && status_in(&lock, &env).seats.is_empty());
    k.fail_next(2);
    assert_eq!(code(change_in(&lock, &env, SeatOp::Make("agent-1"))), "seat_not_made");
    let orphan = k.key("agent-1");
    assert!(k.list().is_none() && status_in(&lock, &env).record_state == "missing" && !verifies(&lock, &orphan));
    k.fail_next(0);
    change_in(&lock, &env, SeatOp::Make("agent-1")).unwrap();
    let old = k.key("agent-1");
    assert!(verifies(&lock, &old) && !verifies(&lock, &orphan), "a later make replaces the orphan");
    assert_eq!(changed(), 1);
    let list = k.list().unwrap();
    k.fail_next(1);
    assert_eq!(code(change_in(&lock, &env, SeatOp::NewKey("agent-1"))), "write_failed");
    assert!(k.key("agent-1") == old && verifies(&lock, &old) && k.list().unwrap() == list);
    k.fail_next(2);
    assert_eq!(code(change_in(&lock, &env, SeatOp::NewKey("agent-1"))), "key_not_saved");
    let unsaved = k.key("agent-1");
    assert!(unsaved != old && !verifies(&lock, &unsaved) && verifies(&lock, &old) && k.list().unwrap() == list,
        "the registry keeps the old hash; the file holds a key the list does not know");
    k.fail_next(1);
    assert_eq!(code(change_in(&lock, &env, SeatOp::SetEnabled("agent-1", false))), "write_failed");
    assert!(lock.read().unwrap().registry.find("agent-1").unwrap().enabled && k.list().unwrap() == list);
    assert_eq!(changed(), 1, "no row for a change that was not saved");
}

#[test]
fn wp0366_new_key_refuses_old_key_at_once() {
    let k = kit();
    let env = k.env(false);
    let lock = fresh();
    change_in(&lock, &env, SeatOp::Make("agent-1")).unwrap();
    let old = k.key("agent-1");
    let rotated = std::sync::atomic::AtomicBool::new(false);
    let after = std::thread::scope(|scope| {
        let verifier = scope.spawn(|| {
            let mut after = 0;
            while after < 200 {
                let seen_rotated = rotated.load(Ordering::SeqCst);
                let accepted = verifies(&lock, &old);
                if seen_rotated {
                    assert!(!accepted, "the old key was accepted after New key returned");
                    after += 1;
                }
            }
            after
        });
        change_in(&lock, &env, SeatOp::NewKey("agent-1")).unwrap();
        rotated.store(true, Ordering::SeqCst);
        verifier.join().unwrap()
    });
    assert_eq!(after, 200);
    assert!(verifies(&lock, &k.key("agent-1")));
}

#[test]
fn wp0366_no_key_in_status_types() {
    let k = kit();
    let env = k.env(false);
    let lock = fresh();
    let change = change_in(&lock, &env, SeatOp::Make("agent-1")).unwrap();
    let key = k.key("agent-1");
    let value = serde_json::to_value(&change).unwrap();
    assert_eq!(keys(&value), ["done", "status"]);
    assert_eq!(keys(&value["done"]), ["action", "enabled", "seat", "seat_file"]);
    assert_eq!(keys(&value["status"]), ["max_enabled", "max_seats", "next_name", "record_state", "safe_mode", "seats"]);
    assert_eq!(keys(&value["status"]["seats"][0]), ["calls_last_minute", "created_at_ms", "enabled", "last_call_at_ms", "seat", "seat_file"]);
    assert_eq!(keys(&serde_json::to_value(WRITE_FAILED).unwrap()), ["code", "message"]);
    let text = value.to_string();
    assert!(!text.contains(&key) && !text.contains(&guard::seat_key_sha256(&key)) && !text.contains("vvseat1"));
    assert!(!text.contains("key_sha256") && !text.contains("seat_key"));
    assert!(!format!("{:?}", k.rows()).contains(&key[16..]));
}

#[test]
fn wp0366_trace_clear_guard() {
    let root = tempfile::tempdir().expect("tempdir");
    let list = root.path().join("with_list");
    std::fs::create_dir_all(&list).unwrap();
    std::fs::write(list.join("agent_seats.json"), "{}").unwrap();
    let seats = root.path().join("agent_seats");
    std::fs::create_dir_all(&seats).unwrap();
    std::fs::write(seats.join("agent-1.json"), "{}").unwrap();
    let plain = root.path().join("traces");
    std::fs::create_dir_all(&plain).unwrap();
    assert!(holds_seat_files(&list) && holds_seat_files(&seats) && holds_seat_files(root.path()));
    assert!(!holds_seat_files(&plain));
    assert!(list.join("agent_seats.json").exists() && seats.join("agent-1.json").exists(), "nothing removed");
    let lib = include_str!("lib.rs");
    let clear = &lib[lib.find("async fn diagnostics_trace_clear(").unwrap()..lib.find("async fn diagnostics_trace_write_event(").unwrap()];
    let guard_line = clear.find("|| surreal_desktop_mode::agent_seats::holds_seat_files(&dir) {").unwrap();
    let sentence = clear.find("\"The diagnostics trace folder contains app data; choose a dedicated folder before clearing\"").unwrap();
    assert!(guard_line < sentence && sentence < clear.find("clear_dir_entries_with_bytes(&dir)").unwrap());
}

#[test]
fn wp0366_seat_load_in_publish() {
    let source = include_str!("surreal_desktop_mode.rs").replace("\r\n", "\n");
    let publish = &source[source.find("\n    fn publish(").unwrap()..source.find("\npub(super) fn run(").unwrap()];
    assert!(publish.contains(concat!(
        "        bootstrap.mark_ready();\n",
        "        if let Some(paths) = app.try_state::<AppPaths>() { agent_seats::load(&paths); }\n",
        "        super::spawn_agent_bridge(&profile);\n",
    )), "the seat list is read directly before the bridge starts");
    assert_eq!(source.matches("agent_seats::load(").count(), 1, "publish is the only caller");
    assert!(source.contains("#[path = \"agent_seats.rs\"] pub(super) mod agent_seats;"));
    assert!(!include_str!("surreal_desktop_bridge.rs").contains(concat!("agent_seats::", "load")), "the bridge never loads");
}

#[test]
fn wp0366_no_delete_in_seat_code() {
    let seats = include_str!("agent_seats.rs");
    for needle in [concat!("remove", "_file"), concat!("remove", "_dir"), concat!("DEL", "ETE"), concat!("REM", "OVE")] {
        assert!(!seats.contains(needle), "{needle}");
    }
    // The only file read is the seat list; a seat file is never opened for reading.
    assert_eq!(seats.matches("read_to_string(").count(), 1);
    assert!(seats.contains("std::fs::read_to_string(env.record_path())"));
    for needle in ["File::open", "fs::read(", "OpenOptions", "read_dir", "BufReader"] {
        assert!(!seats.contains(needle), "{needle}");
    }
}

#[test]
fn wp0366_seats_not_in_safety_copy() {
    fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                out.push(path);
            }
        }
    }
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("crates");
    for name in ["voxvulgi_journal", "voxvulgi_restore", "voxvulgi_sourcebook_host", "vv"] {
        let src = crates.join(name).join("src");
        let mut files = Vec::new();
        sources(&src, &mut files);
        assert!(!files.is_empty(), "{name}");
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            let relative = file.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
            // vv's read client finds a seat file by its folder; no vv source names the seat list.
            let read_client = name == "vv" && (relative == "client.rs" || relative == "agent.rs");
            assert!(read_client || !text.contains("agent_seats"), "{name}/src/{relative}");
            assert!(name != "vv" || !text.contains("agent_seats.json"), "{name}/src/{relative}");
        }
    }
}

#[test]
fn wp0366_window_commands_main_only() {
    use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, INVOKE_KEY};
    let names = ["agent_seats_status", "agent_seat_make", "agent_seat_set_enabled", "agent_seat_new_key"];
    let source = include_str!("surreal_desktop_mode.rs");
    let handler = &source[source.find(".invoke_handler(main_window_commands(tauri::generate_handler![").unwrap()..];
    let handler = &handler[..handler.find("]))").unwrap()];
    for name in names {
        let path = format!("agent_seats::{name},");
        assert!(handler.contains(&path) && source.matches(&path).count() == 1, "{name}");
        assert!(!include_str!("lib.rs").contains(name), "{name}");
    }
    // The WP-0355 gate: another window is refused before the command runs.
    let app = mock_builder()
        .invoke_handler(super::super::main_window_commands(tauri::generate_handler![
            super::agent_seats_status, super::agent_seat_make, super::agent_seat_set_enabled, super::agent_seat_new_key,
        ]))
        .build(mock_context(noop_assets())).unwrap();
    let window = tauri::WebviewWindowBuilder::new(&app, "sign-in-youtube", Default::default()).build().unwrap();
    for name in names {
        let answer = get_ipc_response(&window, tauri::webview::InvokeRequest {
            cmd: name.into(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: "https://www.youtube.com/".parse().unwrap(),
            body: tauri::ipc::InvokeBody::default(),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.to_string(),
        });
        assert_eq!(answer.unwrap_err(), json!("This window cannot use VoxVulgi commands"), "{name}");
    }
}

#[test]
fn wp0366_tests_never_touch_global_seats() {
    let word = concat!("SE", "ATS");
    let test_part = |text: &'static str, marker: &str| &text[text.find(marker).unwrap()..];
    for (file, text) in [
        ("agent_seats_tests.rs", include_str!("agent_seats_tests.rs")),
        ("agent_bridge_guard.rs", test_part(include_str!("agent_bridge_guard.rs"), "#[cfg(test)]\nmod tests")),
        ("surreal_desktop_bridge.rs", test_part(include_str!("surreal_desktop_bridge.rs"), "#[cfg(test)]\nmod surreal_desktop_bridge_tests")),
    ] {
        let word_char = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        let named = text.match_indices(word).filter(|(at, _)| {
            !word_char(text[..*at].chars().next_back()) && !word_char(text[at + word.len()..].chars().next())
        }).count();
        assert_eq!(named, 0, "{file}: a test names the process seat state");
    }
    assert!(include_str!("agent_seats.rs").contains("#[path = \"agent_seats_tests.rs\"]\nmod tests;"));
}
