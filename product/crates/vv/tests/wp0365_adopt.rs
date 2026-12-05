//! WP-0365 (VV-0365-TD-031, A24): `vv verify`, `vv rebuild` and `vv show` cover `capture.def` and
//! `batch.def`: the facts file's batches and capture lines equal the folded after values; a copy
//! without them keeps the earlier shape. Folders are new under the cargo target folder and left.

use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use voxvulgi_journal::{check_source, Journal, JournalConfig};
use voxvulgi_kernel::{EntryDraft, EntryKind};

const STORE: &str = "5d6e7f80-91a2-4b3c-8d4e-5f60718293a4";
const B1: &str = "b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1";

fn fresh(name: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("wp0365_vv_{name}_{}_{nanos}_{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn scrape(i: u64) -> String {
    format!("{i:064x}")
}

fn capture_id(i: u64) -> String {
    format!("c{i:063x}")
}

fn draft(kind: EntryKind, key: Map<String, Value>, rev: u64, after: Value) -> EntryDraft {
    EntryDraft {
        kind, key, field: kind.field().unwrap().into(), rev, after,
        save_id: "6f1c1a52-8c33-4d47-9a2b-0c5e0e7d9f10".into(), op_id: Some("0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4".into()),
        actor: "operator".into(), actor_verified: true, at_ms: 1_796_000_000_000 + rev as i64,
    }
}

fn key(pairs: &[(&str, &str)]) -> Map<String, Value> {
    pairs.iter().map(|(k, v)| (k.to_string(), json!(v))).collect()
}

fn capture_after(i: u64) -> Value {
    json!({
        "lanes": if i == 2 { json!(["kept", "rejects"]) } else { json!(["kept"]) }, "lane": if i == 2 { "rejects" } else { "kept" }, "type": "jpg",
        "size": 1000 + i, "how": "link", "claims_json": format!("[{{\"ledger\":\"media_items\",\"line\":{i},\"source\":{{\"event_date\":\"2025-09-23\"}}}}]"),
        "claims_dropped": 0, "claim_day": 20_250_923, "claim_day_basis": "event_date", "listed": true, "ledger_hash_differs": false,
    })
}

fn batch_after(state: &str, runs: u64) -> Value {
    json!({
        "label": "task_test_0001", "format": "scrape job lists v1", "root_display": "Q:\\jobs\\task_test_0001", "store_root": "Q:\\sourcebook_data",
        "lists": {"media_items": {"sha256": scrape(9), "rows": 3}, "sub1080": null, "roster": {"sha256": scrape(8), "accounts": 1, "handles": [{"handle": "summer", "kind": "fansite"}]}},
        "state": state, "runs": runs, "started_at_ms": 5, "finished_at_ms": if state == "done" { json!(9) } else { Value::Null },
    })
}

/// A bring-in: the batch's start, three captures (one voided and written again), the item hashes
/// and a reject hidden, the batch's end.
fn adopt_source() -> PathBuf {
    let dir = fresh("adopt");
    let journal = Journal::open(JournalConfig::new(dir.join("safety_copy"), dir.join("mirror"))).unwrap();
    journal.set_store_id(STORE);
    journal.append(&[draft(EntryKind::BatchDef, key(&[("batch_id", B1)]), 1, batch_after("running", 1))]).unwrap();
    for i in 1..=3u64 {
        let item = format!("item{i:03}");
        let item_key = key(&[("item_id", &item), ("hash", &scrape(i))]);
        journal.append(&[draft(EntryKind::ItemHash, item_key, 1, json!(scrape(i)))]).unwrap();
        let seqs = journal.append(&[draft(EntryKind::CaptureDef, key(&[("capture_id", &capture_id(i)), ("batch_id", B1), ("scrape_id", &scrape(i))]), 1, capture_after(i))]).unwrap();
        if i == 3 {
            journal.append_void(&[seqs[0].seq], "operator", 1).unwrap();
            journal.append(&[draft(EntryKind::CaptureDef, key(&[("capture_id", &capture_id(i)), ("batch_id", B1), ("scrape_id", &scrape(i))]), 1, capture_after(i))]).unwrap();
        }
    }
    journal.append(&[draft(EntryKind::ItemHidden, key(&[("item_id", "item002"), ("hash", &scrape(2))]), 1, json!(true))]).unwrap();
    journal.append(&[draft(EntryKind::BatchDef, key(&[("batch_id", B1)]), 2, batch_after("done", 1))]).unwrap();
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

#[test]
fn wp0365_vv_rebuild_verify_show_cover_captures_and_batches() {
    let src = adopt_source();
    let out_dir = fresh("adopt_out");
    let out = vv(&["rebuild", s(&src), "--out", s(&out_dir)]);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(json_out(&out)["facts_per_kind"]["capture.def"], json!(3));
    let head = check_source(&src, u64::MAX).unwrap().head_sha;
    let text = fs::read_to_string(out_dir.join(format!("{head}.jsonl"))).unwrap();
    let lines: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    // the header's batches: the batch's last after value with its id
    let batches = lines[0]["batches"].as_array().unwrap();
    assert_eq!(batches.len(), 1);
    let mut want = batch_after("done", 1);
    want["batch_id"] = json!(B1);
    let mut got = batches[0].clone();
    assert!(got["seq"].as_u64().is_some() && got["at_ms"].as_i64().is_some());
    got.as_object_mut().unwrap().retain(|k, _| k != "seq" && k != "at_ms");
    assert_eq!(got, want, "rebuilt batch equals the journaled after value");
    // one capture line per capture after the item lines, sorted by capture id, equal to the after
    let captures: Vec<&Value> = lines.iter().filter(|l| l.get("capture").is_some()).collect();
    assert_eq!(captures.len(), 3);
    for (i, line) in (1..=3u64).zip(&captures) {
        let mut got = line["capture"].clone();
        got.as_object_mut().unwrap().retain(|k, _| k != "seq" && k != "at_ms");
        let mut want = capture_after(i);
        for (k, v) in [("capture_id", capture_id(i)), ("batch_id", B1.to_owned()), ("scrape_id", scrape(i))] {
            want[k] = json!(v);
        }
        assert_eq!(got, want, "capture {i}");
    }
    let first_capture = lines.iter().position(|l| l.get("capture").is_some()).unwrap();
    assert!(lines[1..first_capture].iter().all(|l| l.get("identity").is_some()), "items first, then captures");
    assert_eq!(lines[0]["items"], json!(3));
    for line in text.lines() {
        assert_eq!(serde_json::to_string(&serde_json::from_str::<Value>(line).unwrap()).unwrap(), line, "canonical lines");
    }
    // a second rebuild finds the same file
    assert_eq!(json_out(&vv(&["rebuild", s(&src), "--out", s(&out_dir)]))["result"], json!("already there"));
    // verify counts the lines and facts of both kinds
    let report = json_out(&vv(&["verify", s(&src)]));
    assert_eq!((report["lines_per_kind"]["capture.def"].clone(), report["lines_per_kind"]["batch.def"].clone()), (json!(4), json!(2)));
    assert_eq!((report["facts_per_kind"]["capture.def"].clone(), report["facts_per_kind"]["batch.def"].clone()), (json!(3), json!(1)));
    assert_eq!((report["captures"].clone(), report["batches"].clone(), report["unknown_kind_lines"].clone()), (json!(3), json!(1), json!(0)));
    // show by hash prints the picture's capture and its batch
    let shown = json_out(&vv(&["show", s(&src), "--hash", &scrape(2)]));
    assert_eq!(shown["items"][0]["identity"]["item_id"], json!("item002"));
    assert_eq!(shown["captures"][0]["capture"]["lane"], json!("rejects"));
    assert_eq!(shown["batches"][0]["batch_id"], json!(B1));
    assert!(json_out(&vv(&["show", s(&src), "--item-id", "item001"])).get("captures").is_none());
}

#[test]
fn wp0365_vv_copy_without_adopt_lines_keeps_its_shape() {
    let dir = fresh("plain");
    let journal = Journal::open(JournalConfig::new(dir.join("safety_copy"), dir.join("mirror"))).unwrap();
    journal.set_store_id(STORE);
    journal.append(&[draft(EntryKind::NoteText, key(&[("item_id", "item001"), ("hash", &scrape(1))]), 1, json!("note"))]).unwrap();
    let src = dir.join("safety_copy");
    let out_dir = fresh("plain_out");
    assert_eq!(vv(&["rebuild", s(&src), "--out", s(&out_dir)]).status.code(), Some(0));
    let text = fs::read_to_string(out_dir.join(format!("{}.jsonl", check_source(&src, u64::MAX).unwrap().head_sha))).unwrap();
    assert!(!text.contains("\"batches\"") && !text.contains("\"capture\""));
    assert_eq!(text.lines().count(), 2, "header and one item");
}
