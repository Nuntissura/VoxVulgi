//! WP-0362 (VV-0362-TD-022 to TD-026; A16, A17): the notes read through a recording door (decoys
//! never opened), the fold to the highest sequence, the five status words, a passed "confirmed"
//! plan never Happened, notes events unconfirmed, refresh only on change and writing nothing the
//! second time, matching and the operator's match, and the notes folder unchanged.

mod support;

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use support::{op, sid, temp_dir, write_lines, FakeHost, RecordingVaultFs};
use voxvulgi_calendar::reads::{calendar_page, PageRequest};
use voxvulgi_calendar::rows::SubjectNames;
use voxvulgi_calendar_io::vault::{match_member, read_vault, refresh_run, status_word, vault_allowed_open};
use voxvulgi_calendar::{CalendarHost, RunCtx};
use voxvulgi_calendar_io::dispatch;
use voxvulgi_kernel::{CancelFlag, EntryKind};
use voxvulgi_subjects::SubjectName;

const SUMMER_ID: &str = "KTL-MBR-odd-youth-summer";

fn entity(occ: &str, seq: i64, status_field: &str, status: &str, time_field: &str, start: Value, people: &[&str], location: Value) -> Value {
    json!({
        "occurrence_id": occ, "sequence": seq, status_field: status, "title": format!("Event {occ}"), time_field: {"start": start},
        "participants": people.iter().map(|p| json!({"member_id": p})).collect::<Vec<_>>(), "group_id": "KTL-GRP-odd-youth", "location": location,
    })
}

fn date(value: &str) -> Value {
    json!({"value": value, "precision": "date", "timezone": "Asia/Seoul", "basis": "official", "confidence": "high"})
}

fn place() -> Value {
    json!({"venue": "KSPO Dome", "city": "Seoul", "status": "confirmed"})
}

/// V1: nine entities over all eleven statuses, several sequences, a passed "confirmed" plan, minute
/// and date precision, a not-published record, a bad line, an oversize line, and decoys.
fn fixture() -> PathBuf {
    let root = temp_dir("notes");
    std::fs::write(root.join("timeline-maintenance.yaml"), "version: 1\ntimezone: Europe/Brussels\nevent_log: timeline-data/event-registry.jsonl\nplanned_log: timeline-data/planned-events.jsonl\nartifact_log: timeline-data/artifact-registry.jsonl\n").unwrap();
    let ev = |occ, seq, status, start: Value, people: &[&str], location: Value| entity(occ, seq, "occurrence_status", status, "temporal", start, people, location);
    let pl = |occ, seq, status, start: Value| entity(occ, seq, "transition", status, "schedule", start, &[SUMMER_ID], json!({"status": "confirmed", "venue": "Olympic Hall", "city": "Seoul"}));
    let mut events = vec![
        ev("KTL-OCC-1", 1, "announced", date("2025-11-30"), &[SUMMER_ID], place()),
        ev("KTL-OCC-1", 2, "occurred-verified", date("2025-11-30"), &[SUMMER_ID], place()),
        ev("KTL-OCC-5", 1, "cancelled", date("2025-10-01"), &[SUMMER_ID], place()),
        ev("KTL-OCC-6", 1, "unresolved", date("2025-09-01"), &[SUMMER_ID], json!({"status": "not-publicly-stated", "venue": "secret", "city": "x"})),
        ev("KTL-OCC-7", 1, "occurred-verified", json!({"value": "", "precision": "not-published"}), &[SUMMER_ID], place()),
        ev("KTL-OCC-8", 3, "corrected", date("2025-08-01"), &[SUMMER_ID], place()),
        ev("KTL-OCC-9", 1, "reinstated", date("2026-12-30"), &["KTL-MBR-odd-youth-maika"], place()),
    ];
    let mut text: String = events.drain(..).map(|e| format!("{e}\n")).collect();
    text.push_str("{not json\n");
    text.push_str(&format!("{{\"occurrence_id\": \"KTL-OCC-X\", \"title\": \"{}\"}}\n", "x".repeat(70_000)));
    std::fs::create_dir_all(root.join("timeline-data")).unwrap();
    std::fs::write(root.join("timeline-data").join("event-registry.jsonl"), text).unwrap();
    write_lines(&root.join("timeline-data").join("planned-events.jsonl"), &[
        pl("KTL-OCC-2", 1, "confirmed", json!({"value": "2026-08-08T18:00:00+09:00", "precision": "minute", "timezone": "Asia/Seoul"})),
        pl("KTL-OCC-2", 2, "occurred-awaiting-proof", json!({"value": "2026-08-08T18:00:00+09:00", "precision": "minute", "timezone": "Asia/Seoul"})),
        pl("KTL-OCC-3", 1, "confirmed", date("2025-06-01")),
        pl("KTL-OCC-4", 1, "postponed", date("2026-12-20")),
        pl("KTL-OCC-8", 1, "tentative", date("2025-08-01")),
        pl("KTL-OCC-10", 1, "changed", date("2026-12-24")),
        pl("KTL-OCC-11", 1, "announced", date("2026-12-26")),
    ]);
    // decoys never opened
    std::fs::write(root.join("timeline-data").join("artifact-registry.jsonl"), "{}\n").unwrap();
    std::fs::write(root.join("group-roster.yaml"), "x: 1\n").unwrap();
    std::fs::create_dir_all(root.join(".obsidian")).unwrap();
    std::fs::write(root.join(".obsidian").join("app.json"), "{}").unwrap();
    std::fs::create_dir_all(root.join("Odd Youth").join("SUMMER")).unwrap();
    std::fs::write(root.join("Odd Youth").join("SUMMER").join("Timeline.md"), "# Timeline").unwrap();
    root
}

/// Names, sizes and last-write times of every file under `dir` (last access excluded: Windows
/// updates it on reads).
fn listing(dir: &Path) -> Vec<(String, u64, std::time::SystemTime)> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let meta = entry.metadata().unwrap();
        if meta.is_dir() {
            out.extend(listing(&entry.path()));
        } else {
            out.push((entry.path().display().to_string(), meta.len(), meta.modified().unwrap()));
        }
    }
    out.sort();
    out
}

fn subjects() -> Vec<SubjectNames> {
    let s = |id: String, names: &[&str]| SubjectNames { subject_id: id, name: names[0].into(), names: names.iter().map(|n| SubjectName { name: n.to_string(), fold: voxvulgi_annotations::fold_tag_name(n), r#match: true }).collect() };
    vec![s(sid(1), &["Summer", "써머"]), s(sid(2), &["Odd Youth"]), s(sid(3), &["Kanie"]), s(sid(4), &["Kanie"])]
}

#[test]
fn wp0362_status_words_and_matching() {
    for (status, word) in [
        ("announced", "Coming up"), ("tentative", "Coming up"), ("confirmed", "Coming up"), ("reinstated", "Coming up"), ("changed", "Moved"), ("postponed", "Moved"),
        ("cancelled", "Cancelled"), ("occurred-awaiting-proof", "Happened"), ("occurred-verified", "Happened"), ("corrected", "Happened"), ("unresolved", "Unclear"), ("other", "Unclear"),
    ] {
        assert_eq!(status_word(status), word, "{status}");
    }
    let subjects = subjects();
    assert_eq!(match_member(SUMMER_ID, &subjects), Some(sid(1)));
    assert_eq!(match_member("KTL-GRP-odd-youth", &subjects), Some(sid(2)));
    assert_eq!(match_member("KTL-MBR-odd-youth-maika", &subjects), None);
    assert_eq!(match_member("KTL-MBR-odd-youth-kanie", &subjects), None, "two subjects share the name");
    assert_eq!(match_member("summer", &subjects), None);
    let root = Path::new("C:/notes");
    for (rel, ok) in [("timeline-maintenance.yaml", true), ("timeline-data/event-registry.jsonl", true), ("x/Timeline.md", false), (".obsidian/app.jsonl", false), ("group-roster.yaml", false), ("../x.jsonl", false)] {
        assert_eq!(vault_allowed_open(root, &root.join(rel)), ok, "{rel}");
    }
}

#[test]
fn wp0362_notes_read_refresh_and_match() {
    let root = fixture();
    let before = listing(&root);
    let fs = RecordingVaultFs::new();
    let read = read_vault(&fs, &root).unwrap();
    let opened: Vec<String> = fs.opened.lock().unwrap().iter().map(|p| p.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/")).collect();
    assert_eq!(opened, ["timeline-maintenance.yaml", "timeline-data/planned-events.jsonl", "timeline-data/event-registry.jsonl"]);
    assert_eq!((read.events, read.planned, read.not_dated), (6, 5, 1));
    assert_eq!((read.event_log.lines, read.event_log.unreadable, read.planned_log.lines), (9, 2, 7));
    let occ = |id: &str| read.entities.iter().find(|e| e.occurrence_id == id).unwrap();
    assert_eq!((occ("KTL-OCC-1").status.as_str(), occ("KTL-OCC-1").sequence), ("occurred-verified", 2));
    assert_eq!((occ("KTL-OCC-8").status.as_str(), occ("KTL-OCC-8").log), ("corrected", "event"), "the event log's state wins");
    assert_eq!(occ("KTL-OCC-2").status, "occurred-awaiting-proof");
    assert_eq!(occ("KTL-OCC-6").venue, None, "a location not publicly stated is not used");
    // through the host: the setting, a refresh, a second refresh, Show all
    let host = FakeHost::new();
    host.subject(&sid(1), "person", &["Summer"]);
    host.subject(&sid(2), "group", &["Odd Youth"]);
    let status = dispatch(&host, "sourcebook.calendar.notes.set", &json!({"folder": root.to_string_lossy()}), Some(&op(1)), &CancelFlag::new()).unwrap();
    assert_eq!(status["state"], "ok");
    let progress = |_: &voxvulgi_calendar::Progress| {};
    let ctx = RunCtx { run_id: op(2), cancel: CancelFlag::new(), progress: &progress };
    let report = refresh_run(&host, &fs, &ctx, &CancelFlag::new()).unwrap();
    assert_eq!(report["written"]["events"], 10, "every dated occurrence");
    let events = host.port.rows("sb_event");
    assert_eq!(events.len(), 10);
    assert!(events.iter().all(|e| e["confirm_state"] == "unconfirmed" && e["origin"] == "vault" && e["label_basis"] == "vault"));
    let one = events.iter().find(|e| e["name"] == "Event KTL-OCC-1").unwrap();
    let subjects: Vec<String> = serde_json::from_str(one["subjects_json"].as_str().unwrap()).unwrap();
    assert_eq!(subjects, [sid(1), sid(2)], "the member and the group matched");
    let timed = events.iter().find(|e| e["name"] == "Event KTL-OCC-2").unwrap();
    assert_eq!((timed["precision"].as_str(), timed["offset_min"].as_i64(), timed["earliest_day"].as_u64()), (Some("minute"), Some(540), Some(20260808)));
    assert_eq!(report["unmatched"][0]["vault_id"], "KTL-MBR-odd-youth-maika");
    assert_eq!(host.lines_of(EntryKind::VaultLink).len(), 2, "automatic matches kept");
    let lines = host.lines().len();
    let again = refresh_run(&host, &fs, &ctx, &CancelFlag::new()).unwrap();
    assert_eq!(again["written"]["events"], 0);
    assert_eq!(host.lines().len(), lines, "a second refresh writes no line");
    assert_eq!(dispatch(&host, "sourcebook.calendar.notes.refresh", &json!({}), Some(&op(3)), &CancelFlag::new()).unwrap()["unchanged"], json!(true), "unchanged logs: no run");
    let page = calendar_page(&host.port, &PageRequest { subject_id: None, show_all: true, today: 20261205, cursor: None, around_day: None, limit: None }).unwrap();
    let row = |name: &str| page["rows"].as_array().unwrap().iter().find(|r| r["name"] == name).unwrap().clone();
    assert_eq!((row("Event KTL-OCC-3")["status_word"].as_str(), row("Event KTL-OCC-3")["passed_unproven"].as_bool()), (Some("Coming up"), Some(true)));
    assert_eq!(row("Event KTL-OCC-1")["status_word"], "Happened");
    assert_eq!(row("Event KTL-OCC-4")["status_word"], "Moved");
    assert_eq!(row("Event KTL-OCC-6")["status_word"], "Unclear");
    // the operator's match updates the event's subjects; a vanished record keeps its row
    let matched = dispatch(&host, "sourcebook.calendar.notes.match", &json!({"vault_id": "KTL-MBR-odd-youth-maika", "subject_id": sid(1)}), Some(&op(4)), &CancelFlag::new()).unwrap();
    assert_eq!((matched["changed"].as_bool(), matched["events_updated"].as_u64()), (Some(true), Some(1)));
    let nine = host.port.rows("sb_event").into_iter().find(|e| e["name"] == "Event KTL-OCC-9").unwrap();
    assert!(nine["subjects_json"].as_str().unwrap().contains(&sid(1)));
    // vault events refuse field edits
    let edit = dispatch(&host, "sourcebook.calendar.event.define", &json!({"event_id": nine["event_id"], "name": "renamed", "other_names": [], "kind": "other",
        "when": {"start": {"value": "2026-12-30", "precision": "date"}, "end": null}, "zone": null, "venue": null, "city": null, "subject_ids": []}), Some(&op(5)), &CancelFlag::new()).unwrap_err();
    assert_eq!(edit.message, "From your notes: edit it in your notes.");
    assert_eq!(listing(&root), before, "the notes folder is unchanged");
    let all_opened = fs.opened.lock().unwrap().clone();
    assert!(all_opened.iter().all(|p| vault_allowed_open(&root, p) && !p.to_string_lossy().contains("Timeline.md") && !p.to_string_lossy().contains(".obsidian")));
}

#[test]
fn wp0362_notes_folder_refusals() {
    let host = FakeHost::new();
    let set = |folder: Value| dispatch(&host, "sourcebook.calendar.notes.set", &json!({"folder": folder}), Some(&op(1)), &CancelFlag::new());
    assert!(set(json!("relative/notes")).unwrap_err().message.contains("whole folder path"));
    assert!(set(json!(temp_dir("no_yaml").to_string_lossy())).unwrap_err().message.contains("no timeline-maintenance.yaml"));
    assert!(set(json!(host.app_data().to_string_lossy())).is_err());
    assert!(set(json!("C:\\")).is_err());
    assert!(set(json!("\\\\server\\share\\notes")).unwrap_err().message.contains("network"));
    assert_eq!(set(Value::Null).unwrap()["state"], "not_set");
    // Safe Mode still sets the folder; other calendar writes are refused
    host.set_gate(|g| g.safe_mode = true);
    assert_eq!(set(Value::Null).unwrap()["state"], "not_set");
    assert_eq!(dispatch(&host, "sourcebook.calendar.notes.refresh", &json!({}), Some(&op(2)), &CancelFlag::new()).unwrap_err().message, "Calendar changes need normal mode.");
}
