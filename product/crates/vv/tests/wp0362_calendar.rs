//! WP-0362 (VV-0362-TD-039, A32): `vv verify`, `vv rebuild` and `vv show` cover the eight calendar
//! kinds: the facts file's events, imports and notes matches and its placement and attachment lines
//! equal the folded after values; an item seen only through a placement is not an item line; a copy
//! without calendar lines keeps its earlier shape. Folders are new under the cargo target folder.

use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use voxvulgi_journal::{check_source, Journal, JournalConfig};
use voxvulgi_kernel::{EntryDraft, EntryKind};

const STORE: &str = "5d6e7f80-91a2-4b3c-8d4e-5f60718293a4";
const E1: &str = "e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1";
const A1: &str = "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";
const I1: &str = "f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1";
const S1: &str = "7a4f2c1e-9b3d-4e5f-8a6b-0c1d2e3f4a5b";

fn fresh(name: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("wp0362_vv_{name}_{}_{nanos}_{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn draft(kind: EntryKind, key: Map<String, Value>, rev: u64, after: Value) -> EntryDraft {
    EntryDraft {
        kind, key, field: kind.field().unwrap().into(), rev, after,
        save_id: "6f1c1a52-8c33-4d47-9a2b-0c5e0e7d9f10".into(), op_id: Some("0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4".into()),
        actor: "operator".into(), actor_verified: true, at_ms: 1_796_000_000_000 + rev as i64,
    }
}

fn key(pairs: &[(&str, Value)]) -> Map<String, Value> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
}

fn def() -> Value {
    json!({"name": "MMA red carpet", "names": ["MMA"], "kind": "award_show", "when": {"start": {"value": "2025-11-30", "precision": "date", "timezone": null, "basis": null, "confidence": null}, "end": null},
        "where": {"venue": "KSPO Dome", "city": "Seoul"}, "zone": "Asia/Seoul", "subject_ids": [S1], "origin": "quick", "vault_status": null})
}

fn place_after(state: &str) -> Value {
    json!({"state": state, "how": "upload_date", "basis_day": 20_251_201, "sources": ["k1"], "batch_id": null, "named": true})
}

fn place_key(item: &str) -> Map<String, Value> {
    key(&[("item_id", json!(item)), ("media_path", json!(format!("D_media/{item}.mp4"))), ("service", Value::Null), ("media_id", Value::Null), ("hash", Value::Null), ("event_id", json!(E1))])
}

fn source() -> PathBuf {
    let dir = fresh("calendar");
    let journal = Journal::open(JournalConfig::new(dir.join("safety_copy"), dir.join("mirror"))).unwrap();
    journal.set_store_id(STORE);
    let event = key(&[("event_id", json!(E1))]);
    journal.append(&[
        draft(EntryKind::EventDef, event.clone(), 1, def()),
        draft(EntryKind::EventConfirm, event.clone(), 1, json!({"confirmed": true})),
        draft(EntryKind::EventState, event.clone(), 1, json!({"state": "active", "merged_into": null})),
    ]).unwrap();
    journal.append(&[draft(EntryKind::NoteText, key(&[("item_id", json!("item001")), ("media_path", Value::Null), ("service", Value::Null), ("media_id", Value::Null), ("hash", Value::Null)]), 1, json!("note"))]).unwrap();
    journal.append(&[draft(EntryKind::EventPlace, place_key("item001"), 1, place_after("by_date")), draft(EntryKind::EventPlace, place_key("item002"), 1, place_after("by_date"))]).unwrap();
    journal.append(&[draft(EntryKind::EventPlace, place_key("item001"), 2, place_after("confirmed"))]).unwrap();
    journal.append(&[draft(EntryKind::EventAttach, key(&[("attachment_id", json!(A1)), ("event_id", json!(E1))]), 1, json!({"kind": "link", "link": "https://x.example/a", "scrape_id": null, "type": null, "size": null, "state": "active"}))]).unwrap();
    journal.append(&[draft(EntryKind::CalendarImport, key(&[("import_id", json!(I1))]), 1, json!({"label": "task_x", "task_id": "task_x", "files": [], "subject_id": S1, "counts": {"events": 1}, "state": "active", "runs": 1, "started_at_ms": 5, "finished_at_ms": 6}))]).unwrap();
    journal.append(&[draft(EntryKind::VaultLink, key(&[("vault_id", json!("KTL-MBR-odd-youth-summer"))]), 1, json!({"subject_id": S1, "by": "operator"}))]).unwrap();
    dir.join("safety_copy")
}

fn vv(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_vv")).args(args).output().unwrap()
}

fn json_out(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stdout)))
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn strip(mut v: Value) -> Value {
    v.as_object_mut().unwrap().retain(|k, _| k != "seq" && k != "at_ms");
    v
}

#[test]
fn wp0362_vv_rebuild_verify_show_cover_the_calendar() {
    let src = source();
    let out_dir = fresh("calendar_out");
    let out = vv(&["rebuild", s(&src), "--out", s(&out_dir)]);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let facts = json_out(&out)["facts_per_kind"].clone();
    for (kind, n) in [("event.def", 1), ("event.confirm", 1), ("event.state", 1), ("event.place", 2), ("event.attach", 1), ("calendar.import", 1), ("vault.link", 1)] {
        assert_eq!(facts[kind], json!(n), "{kind}");
    }
    let head = check_source(&src, u64::MAX).unwrap().head_sha;
    let text = fs::read_to_string(out_dir.join(format!("{head}.jsonl"))).unwrap();
    let lines: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let header = &lines[0];
    assert_eq!(header["items"], json!(1), "item002 is seen only through a placement: no item line");
    assert_eq!(strip(header["events"][0]["def"].clone()), def());
    assert_eq!(header["events"][0]["event_id"], E1);
    assert_eq!(strip(header["imports"][0].clone())["task_id"], "task_x");
    assert_eq!(strip(header["vault_links"][0].clone()), json!({"vault_id": "KTL-MBR-odd-youth-summer", "subject_id": S1, "by": "operator"}));
    assert!(lines[1].get("identity").is_some() && lines[1]["facts"].get("event.place").is_none(), "the item line leaves placements out");
    let placements: Vec<Value> = lines.iter().filter_map(|l| l.get("placement").cloned()).collect();
    assert_eq!(placements.len(), 2);
    let mut want = place_after("confirmed");
    for (k, v) in [("event_id", json!(E1)), ("item_id", json!("item001"))] {
        want[k] = v;
    }
    let mut got = strip(placements[0].clone());
    assert_eq!(got["identity"]["media_path"], "D_media/item001.mp4");
    got.as_object_mut().unwrap().remove("identity");
    assert_eq!(got, want, "the rebuilt placement equals the journaled after value");
    let attachment = lines.iter().find_map(|l| l.get("attachment").cloned()).unwrap();
    assert_eq!(strip(attachment)["link"], "https://x.example/a");
    for line in text.lines() {
        assert_eq!(serde_json::to_string(&serde_json::from_str::<Value>(line).unwrap()).unwrap(), line, "canonical lines");
    }
    assert_eq!(json_out(&vv(&["rebuild", s(&src), "--out", s(&out_dir)]))["result"], json!("already there"));
    let report = json_out(&vv(&["verify", s(&src)]));
    assert_eq!((report["events"].clone(), report["placements"].clone(), report["attachments"].clone(), report["unknown_kind_lines"].clone()), (json!(1), json!(2), json!(1), json!(0)));
    assert_eq!(report["lines_per_kind"]["event.place"], json!(3));
    let shown = json_out(&vv(&["show", s(&src), "--item-id", "item002"]));
    assert_eq!((shown["placements"].as_array().unwrap().len(), shown["events"][0]["event_id"].as_str()), (1, Some(E1)));
}

#[test]
fn wp0362_vv_copy_without_calendar_lines_keeps_its_shape() {
    let dir = fresh("plain");
    let journal = Journal::open(JournalConfig::new(dir.join("safety_copy"), dir.join("mirror"))).unwrap();
    journal.set_store_id(STORE);
    journal.append(&[draft(EntryKind::NoteText, key(&[("item_id", json!("item001")), ("hash", Value::Null)]), 1, json!("note"))]).unwrap();
    let src = dir.join("safety_copy");
    let out_dir = fresh("plain_out");
    assert_eq!(vv(&["rebuild", s(&src), "--out", s(&out_dir)]).status.code(), Some(0));
    let text = fs::read_to_string(out_dir.join(format!("{}.jsonl", check_source(&src, u64::MAX).unwrap().head_sha))).unwrap();
    for word in ["\"events\"", "\"imports\"", "\"vault_links\"", "\"placement\"", "\"attachment\""] {
        assert!(!text.contains(word), "{word}");
    }
    assert_eq!(text.lines().count(), 2);
}
