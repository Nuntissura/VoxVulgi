//! WP-0362 MT-04 host store test helpers: commands through the registry with a chosen surface, run
//! waits, answer-field checks, a test saver that runs `voxvulgi_calendar`'s planners through the
//! product's save sequence (`voxvulgi_sourcebook::save::run_save` with the process-wide save gate, the
//! host's store and journal), event and row builders, the risky text shapes of decision
//! typed-strings, and the E1 (old job event lists) and V1 (notes folder) fixtures in job 0007's and
//! the timeline skill's field shapes (refinement topic current-state). Everything is built under the
//! test's own folder and left in place (standing rule).
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use voxvulgi_annotations::{PlanOutcome, SaveContext};
use voxvulgi_calendar::plans::empty_event;
use voxvulgi_calendar::rows::{event_id_of, list_json};
use voxvulgi_calendar::EventRow;
use voxvulgi_kernel::{CancelFlag, SaveGate, SbError, StorePort};
use voxvulgi_sourcebook::save::{run_save, OnStale, SaveEnv, SaveJournal, SaveResult, SavesState};
use voxvulgi_sourcebook_host::{CommandRequest, ErrorCode, Host, Surface};

pub const UUID: &str = "11111111-1111-4111-8111-111111111111";

/// A command through the registry from `surface`; BUSY is asked again after its retry time.
pub fn cal(host: &Host, command: &str, input: Value, op: Option<&str>, surface: Surface) -> Result<Value, SbError> {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let answer = host.dispatch(CommandRequest {
            command: command.into(), input: input.clone(), operation_id: op.map(str::to_owned), actor: "operator".into(),
            actor_verified: true, surface, cancel: CancelFlag::new(),
        });
        match answer {
            Err(error) if error.code == ErrorCode::Busy && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(error.retry_after_ms.unwrap_or(250).max(50)));
            }
            other => return other,
        }
    }
}

/// A window command (`Surface::Window`), unwrapped.
pub fn win(host: &Host, command: &str, input: Value, op: Option<&str>) -> Value {
    cal(host, command, input, op, Surface::Window).unwrap_or_else(|e| panic!("{command}: {e:?}"))
}

/// A write from the window with a fresh operation id, unwrapped.
pub fn write(host: &Host, command: &str, input: Value) -> Value {
    win(host, command, input, Some(&new_op()))
}

pub fn new_op() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Waits for a run to end (at most 600 s); `Null` passes through, and so does an id the run table
/// does not know within 10 s (an Undo handle of a one-save change, not a run).
pub fn wait(host: &Host, run_id: &Value) -> Value {
    let Some(run_id) = run_id.as_str() else { return Value::Null };
    let (started, deadline) = (Instant::now(), Instant::now() + Duration::from_secs(600));
    loop {
        let status = match cal(host, "sourcebook.run.status", json!({"run_id": run_id}), None, Surface::Window) {
            Err(error) if error.code == ErrorCode::NotFound && started.elapsed() < Duration::from_secs(10) => Value::Null,
            Err(error) if error.code == ErrorCode::NotFound => return Value::Null,
            other => other.unwrap(),
        };
        if !status.is_null() && status["state"] != "running" {
            return status;
        }
        assert!(Instant::now() < deadline, "run {run_id} did not end");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Starts a run command from the window and waits for it to end as `done`; answers its record.
pub fn run_done(host: &Host, command: &str, input: Value, op: Option<&str>) -> Value {
    let started = win(host, command, input, op);
    let run = wait(host, &started["run_id"]);
    assert_eq!(run["state"], "done", "{command}: {run}");
    run
}

/// Waits until no placement sync is running (lead decision mt03-points item 6: proofs wait for it).
pub fn settle(host: &Host) {
    let deadline = Instant::now() + Duration::from_secs(600);
    loop {
        let runs = cal(host, "sourcebook.run.status", json!({}), None, Surface::Window).unwrap();
        if !runs["runs"].as_array().unwrap().iter().any(|r| r["state"] == "running") {
            return;
        }
        assert!(Instant::now() < deadline, "runs did not settle: {runs}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Every dotted path exists in `value` (an array step checks its first element; an empty array or a
/// null at an array step passes, the shape being unknown there).
pub fn assert_fields(what: &str, value: &Value, paths: &[&str]) {
    for path in paths {
        let mut at = value;
        for part in path.split('.') {
            if let Some(array) = at.as_array() {
                match array.first() {
                    Some(first) => at = first,
                    None => break,
                }
            }
            if at.is_null() && part != path.split('.').next().unwrap() {
                break;
            }
            at = at.get(part).unwrap_or_else(|| panic!("{what}: {path} missing in {value}"));
        }
    }
}

/// The product's save sequence for a calendar plan, outside a command (A09, A28): the process-wide
/// save gate, the host's store and safety copy, saves on. Answers the journal seqs written.
pub fn save_plan(host: &Host, store: &dyn StorePort, command: &str, plan: impl FnMut() -> Result<PlanOutcome, SbError>) -> Vec<u64> {
    let saves = SavesState::new(true, None);
    let journal = host.journal().expect("the safety copy is open");
    let trace = |_: &str, _: Value, _: &str| {};
    let on_state = |_: &'static str| {};
    let env = SaveEnv {
        gate: SaveGate::global(), port: store, journal: Some(journal.as_ref() as &dyn SaveJournal), saves: &saves, trace: &trace,
        on_state: &on_state, actor: "operator",
    };
    match run_save(&env, command, &new_op(), 1, &CancelFlag::new(), plan, OnStale::Retry).unwrap_or_else(|e| panic!("{command}: {e:?}")) {
        SaveResult::Applied { seqs, .. } => seqs,
        SaveResult::Stored(_) => Vec::new(),
    }
}

pub fn ctx() -> SaveContext {
    SaveContext { save_id: new_op(), op_id: new_op(), op_hash: "c".repeat(64), actor: "operator".into(), actor_verified: true, at_ms: voxvulgi_kernel::now_ms() }
}

/// A typed-in event (origin quick, confirmed) on day `yyyymmdd` with every field set.
pub fn event(name: &str, yyyymmdd: u32, subjects: &[String]) -> EventRow {
    let day = format!("{}-{:02}-{:02}", yyyymmdd / 10_000, yyyymmdd / 100 % 100, yyyymmdd % 100);
    EventRow {
        event_id: event_id_of(&format!("quick\n{}", new_op())), origin: "quick".into(), name: name.into(), names_json: list_json(&[format!("{name} (other)")]),
        kind: "fansign".into(), when_json: json!({"start": {"value": day, "precision": "date", "timezone": null, "basis": null, "confidence": null}, "end": null}).to_string(),
        precision: "date".into(), earliest_day: yyyymmdd, latest_day: yyyymmdd, sort_day: yyyymmdd, zone: Some("Asia/Seoul".into()),
        venue: Some("KSPO Dome".into()), city: Some("Seoul".into()), confirm_state: "confirmed".into(), label_basis: Some("operator".into()),
        subjects_json: list_json(subjects), ..empty_event()
    }
}

/// The risky text shapes of decision typed-strings (A09): each must read back equal and as a string.
pub fn shapes() -> Vec<String> {
    vec![
        "2004-02-29".into(), "2026-08-15T08:46:44Z".into(), "a:b".into(), "mailto:x".into(), "tel:123".into(), "x:@summer".into(), UUID.into(),
        r"D:\x".into(), r"D:\\x".into(), "250426".into(), "섬머 \u{1100}\u{1161}\u{11A8} 팬사인회 #ODDYOUTH".into(), "e\u{301}vent".into(), "x".repeat(2_048),
    ]
}

// ---- E1: an old job's event lists in job 0007's field shape ----

pub const E1_TASK: &str = "task_wp0362_hostjob_e1";

pub struct EventJob {
    pub task_dir: PathBuf,
    /// Registry rows by label source: authority, caption, unlabelled.
    pub authority: usize,
    pub caption: usize,
    pub unlabelled: usize,
    /// Old event ids of the registry rows, in file order.
    pub old_ids: Vec<String>,
    /// The registry day of the 5 index rows on one day, and the index rows that are no events.
    pub folded_day: String,
    pub not_events: usize,
}

fn registry_row(i: usize, day: &str, source: &str) -> Value {
    let (title_en, title_kr, status, kind) = match source {
        "authority" => (format!("Fansign {i}"), format!("팬사인회 {i}"), "labelled", "fansign"),
        "caption" => (String::new(), format!("#섬머 캡션 {i} https://t.co/x{i}"), "labelled", "sns_or_event_from_caption"),
        _ => (String::new(), String::new(), "needs_label", "unlabeled_photo_cluster"),
    };
    json!({
        "event_id": format!("evt_{}_{:04}", day.replace('-', ""), i), "date_start": day, "date_end": day, "era": "odd_youth", "event_type": kind,
        "title_kr": title_kr, "title_en": title_en, "venue": if i % 7 == 0 { "KSPO Dome (likely)" } else { "" }, "city": if i % 7 == 0 { "Seoul" } else { "" },
        "have_photos": true, "photo_count": i * 3, "n_fansites": 2, "fansites": ["fansite_a", "fansite_b"], "caption_sample": format!("caption {i}"),
        "label_status": status, "label_source": if source == "unlabelled" { "none" } else { source },
        "source_evidence": [{"kind": "fixture", "line": i}], "coverage_status": "partial",
    })
}

/// Builds E1 under `root`: 60 registry rows (20 authority incl. 2 month rows and one 2007 row, 25
/// caption incl. one that is only a URL and another group's airport day, 15 unlabelled), 8 index rows
/// (5 on one registry day, 1 dated only by a label token, 2 not events) and decoys never to be opened.
pub fn build_e1(root: &Path) -> EventJob {
    let task_dir = root.join(E1_TASK);
    let notes = task_dir.join("assistant_workspace").join("notes");
    let logs = task_dir.join("logs");
    std::fs::create_dir_all(&notes).unwrap();
    std::fs::create_dir_all(&logs).unwrap();
    let mut rows = Vec::new();
    for i in 0..60 {
        let source = if i < 20 { "authority" } else if i < 45 { "caption" } else { "unlabelled" };
        let day = match i {
            0 => "2007-09-23".to_owned(),
            1 => "2024-12".to_owned(),
            2 => "2026-05".to_owned(),
            _ => { let d = 20_250_101 + (i as u32 / 28) * 100 + (i as u32 % 28); format!("{}-{:02}-{:02}", d / 10_000, d / 100 % 100, d % 100) }
        };
        let mut row = registry_row(i, &day, source);
        if i == 21 { row["title_kr"] = json!("https://t.co/onlyaurl"); }
        if i == 44 { row["title_kr"] = json!("CUTIESTREET 공항 출국"); row["event_type"] = json!("airport"); }
        rows.push(row);
    }
    let lines: String = rows.iter().map(|r| format!("{r}\n")).collect();
    std::fs::write(notes.join("event_registry.jsonl"), lines).unwrap();
    let folded_day = rows[10]["date_start"].as_str().unwrap().to_owned();
    let token_day = rows[11]["date_start"].as_str().unwrap().replace('-', "");
    let mut index = Vec::new();
    for i in 0..5 {
        index.push(json!({"event_id": format!("idx_{i}"), "event_date": folded_day, "event_label": format!("Index label {i}"), "event_type": "fansign",
            "created_at": "2026-08-15T08:46:44Z", "updated_at": "2026-08-15T08:46:44Z", "task_id": E1_TASK}));
    }
    index.push(json!({"event_id": "idx_token", "event_date": null, "event_label": format!("{} fan meeting", &token_day[2..]), "event_type": "fan_meeting", "task_id": E1_TASK}));
    index.push(json!({"event_id": "idx_inventory", "event_date": null, "event_label": "fansite account inventory", "event_type": "inventory", "task_id": E1_TASK}));
    index.push(json!({"event_id": "idx_lane", "event_date": null, "event_label": "fan archive lane", "event_type": "lane", "task_id": E1_TASK}));
    let lines: String = index.iter().map(|r| format!("{r}\n")).collect();
    std::fs::write(logs.join(format!("{E1_TASK}.public_event_index.jsonl")), lines).unwrap();
    for (dir, name) in [(&task_dir, "cookie.json"), (&task_dir, "x_cookies.txt"), (&notes, "media_events.jsonl"), (&notes, "other_notes.jsonl")] {
        std::fs::write(dir.join(name), "decoy, never opened\n").unwrap();
    }
    std::fs::create_dir_all(notes.join("deeper")).unwrap();
    std::fs::write(notes.join("deeper").join("event_registry.jsonl"), "decoy\n").unwrap();
    let old_ids = rows.iter().map(|r| r["event_id"].as_str().unwrap().to_owned()).collect();
    EventJob { task_dir, authority: 20, caption: 25, unlabelled: 15, old_ids, folded_day, not_events: 2 }
}

/// `(relative name, size, last write, creation, read-only)` of every file and folder under `dir`
/// (last access excluded: system-managed last-access updates are on, as WP-0365 found). Each entry is
/// read through its own path, not the parent's directory index, which NTFS updates lazily for folders.
pub fn listing(dir: &Path) -> Vec<(String, u64, Option<std::time::SystemTime>, Option<std::time::SystemTime>, bool)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(at) = stack.pop() {
        for entry in std::fs::read_dir(&at).unwrap().flatten() {
            let meta = std::fs::metadata(entry.path()).unwrap();
            let name = entry.path().strip_prefix(dir).unwrap().to_string_lossy().into_owned();
            if meta.is_dir() {
                stack.push(entry.path());
            }
            out.push((name, meta.len(), meta.modified().ok(), meta.created().ok(), meta.permissions().readonly()));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

// ---- V1: a notes folder in the timeline skill's shape ----

pub struct Vault {
    pub folder: PathBuf,
    /// occurrence id -> expected status word.
    pub words: BTreeMap<String, &'static str>,
}

fn occurrence(n: usize) -> String {
    format!("KTL-OCC-{:020x}", n)
}

/// Builds V1 under `root`: timeline-maintenance.yaml, the two logs with 9 entities covering the eleven
/// statuses (several sequences, a passed 'confirmed' plan, minute and date precision with offsets, a
/// not-published record, a bad line and an oversize line) and decoys never to be opened.
pub fn build_v1(root: &Path) -> Vault {
    let folder = root.join("Characters");
    let data = folder.join("timeline-data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(folder.join(".obsidian")).unwrap();
    std::fs::create_dir_all(folder.join("Odd Youth").join("SUMMER")).unwrap();
    std::fs::write(folder.join("timeline-maintenance.yaml"),
        "version: 1\ntimezone: Europe/Brussels\nevent_log: timeline-data/event-registry.jsonl\nplanned_log: timeline-data/planned-events.jsonl\n").unwrap();
    let participants = json!([{"member_id": "KTL-MBR-odd-youth-summer"}, {"member_id": "KTL-MBR-odd-youth-maika"}]);
    let location = json!({"status": "stated", "venue": "KBS Hall", "city": "Seoul", "basis": "x", "confidence": "high"});
    let when = |value: &str, precision: &str| json!({"value": value, "precision": precision, "timezone": "Asia/Seoul", "basis": "x", "confidence": "high"});
    let mut events = Vec::new();
    let mut words = BTreeMap::new();
    for (n, status, word) in [(1, "occurred-verified", "Happened"), (2, "occurred-awaiting-proof", "Happened"), (3, "corrected", "Happened"), (4, "unresolved", "Unclear"), (5, "cancelled", "Cancelled")] {
        events.push(json!({"occurrence_id": occurrence(n), "sequence": 1, "occurrence_status": "announced", "title": format!("Music Bank {n}"),
            "temporal": {"start": when("2024-11-08", "date")}, "location": location, "participants": participants, "group_id": "KTL-GRP-odd-youth"}));
        events.push(json!({"occurrence_id": occurrence(n), "sequence": 2, "occurrence_status": status, "title": format!("Music Bank {n}"),
            "temporal": {"start": when("2024-11-08", "date")}, "location": location, "participants": participants, "group_id": "KTL-GRP-odd-youth"}));
        words.insert(occurrence(n), word);
    }
    events.push(json!({"occurrence_id": occurrence(6), "sequence": 1, "occurrence_status": "occurred-verified", "title": "Not published",
        "temporal": {"start": when("", "not-published")}, "location": {"status": "not-publicly-stated"}, "participants": participants}));
    let mut planned = Vec::new();
    for (n, statuses, start) in [(7, ["announced", "postponed"], "2026-08-08T18:00:00+09:00"), (8, ["tentative", "reinstated"], "2026-08-09T17:00:00+09:00"), (9, ["confirmed", "confirmed"], "2025-01-05T17:00:00+09:00")] {
        for (seq, status) in statuses.iter().enumerate() {
            planned.push(json!({"occurrence_id": occurrence(n), "sequence": seq + 1, "transition": status, "title": format!("Fan meeting {n}"),
                "schedule": {"start": when(start, "minute")}, "location": {"status": "stated", "venue": "Olympic Hall", "city": "Seoul"}, "participants": participants}));
        }
        words.insert(occurrence(n), if n == 7 { "Moved" } else { "Coming up" });
    }
    let mut text: String = events.iter().map(|r| format!("{r}\n")).collect();
    text.push_str("{not json\n");
    text.push_str(&format!("{{\"occurrence_id\": \"x\", \"pad\": \"{}\"}}\n", "y".repeat(70_000)));
    std::fs::write(data.join("event-registry.jsonl"), text).unwrap();
    std::fs::write(data.join("planned-events.jsonl"), planned.iter().map(|r| format!("{r}\n")).collect::<String>()).unwrap();
    for (dir, name) in [(&data, "artifact-registry.jsonl"), (&folder, "group-roster.yaml")] {
        std::fs::write(dir.join(name), "decoy, never opened\n").unwrap();
    }
    std::fs::write(folder.join("Odd Youth").join("SUMMER").join("Timeline.md"), "---\nfile_kind: decoy\n---\n").unwrap();
    std::fs::write(folder.join(".obsidian").join("app.json"), "{}").unwrap();
    Vault { folder, words }
}

/// A PNG of `size` bytes (a valid signature, then filler); distinct per `seed`.
pub fn png(size: usize, seed: u8) -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
    bytes.resize(size, seed);
    bytes
}
