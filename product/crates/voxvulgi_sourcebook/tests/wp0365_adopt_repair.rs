//! WP-0365 (VV-0365-TD-028, A20, A21; the WP-0364 D1 lesson): the startup repair and Check now
//! reach `capture.def` and `batch.def` through the (kinds, reader) table `verify::READERS`, on the
//! pinned SurrealDB 4.0.1 server: rows saved by the real planners read back every journaled field
//! exactly as the lines carry it (free text without its `~` guard, the risky typed shapes inside
//! the claims text), lines of saves that never committed are voided, Check now is equal and a
//! planted difference in a capture row is reported with its kind and subject. The run table's
//! exclusive kinds include the two bring-in runs.

mod support;

use std::collections::BTreeMap;

use serde_json::{json, Value};
use support::{id, Store};
use voxvulgi_adopt::rows::{batch_id_of, capture_id, BatchRow, CaptureRow};
use voxvulgi_adopt::{plan_batch, plan_captures, ADOPT_SCHEMA};
use voxvulgi_annotations::{commit_outcome, CommitOutcome, PlanOutcome, SaveContext};
use voxvulgi_journal::Line;
use voxvulgi_kernel::{EntryDraft, EntryKind, ErrorCode, StorePort};
use voxvulgi_sourcebook::repair::{field_key, plan_repair, read_rows, FieldKey};
use voxvulgi_sourcebook::runs::{RunTable, EXCLUSIVE};
use voxvulgi_sourcebook::verify::{covers, row_values, READERS};

fn ctx(n: u32) -> SaveContext {
    SaveContext { save_id: id(3_000 + n), op_id: id(4_000 + n), op_hash: format!("{n:064x}"), actor: "voxvulgi".into(), actor_verified: true, at_ms: 1_764_000_000_000 }
}

fn line(seq: u64, e: EntryDraft) -> Line {
    Line { v: 1, seq, prev: "0".repeat(64), at_ms: e.at_ms, save_id: e.save_id, op_id: e.op_id, actor: e.actor, actor_verified: e.actor_verified,
        kind: e.kind, key: e.key, field: e.field, rev: e.rev, after: e.after }
}

/// Appends a plan's lines and, unless `crash`, commits it (as the save sequence: lines first).
fn save(store: &Store, outcome: PlanOutcome, lines: &mut Vec<Line>, crash: bool) -> Vec<u64> {
    let PlanOutcome::Planned(plan) = outcome else { panic!("nothing planned") };
    let seqs: Vec<u64> = plan.entries.iter().enumerate().map(|(i, _)| lines.len() as u64 + 1 + i as u64).collect();
    lines.extend(plan.entries.iter().cloned().zip(&seqs).map(|(e, seq)| line(*seq, e)));
    if !crash {
        let results = store.commit(plan.commit_sql, plan.params.clone()).unwrap();
        assert_eq!(commit_outcome(&plan, &results).unwrap(), CommitOutcome::Applied);
    }
    seqs
}

fn store() -> Store {
    let store = Store::start();
    store.define(ADOPT_SCHEMA).unwrap();
    store
}

/// The batch of a J1-shaped job with free text in risky shapes (VV-0365-TD-019).
fn batch(state: &str, runs: u64) -> BatchRow {
    BatchRow {
        batch_id: batch_id_of("task_cwb_isrc_0007_01K9Z8Y7X6W5V4T3S2R1Q0P9N8"), label: "2026-08-15T08:46:44Z".into(), format: "scrape job lists v1".into(),
        root_display: "D:\\x".into(), store_root: "a:b".into(),
        lists: json!({"media_items": {"sha256": "ab".repeat(32), "rows": 42}, "sub1080": null, "roster": {"sha256": "cd".repeat(32), "accounts": 3, "handles": [{"handle": "summer", "kind": "fansite"}]}}),
        state: state.into(), runs, started_at_ms: 1_764_000_000_000, finished_at_ms: (state == "done").then_some(1_764_000_100_000), planned: 3, failed: 0,
        rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None, book_subject_id: None,
    }
}

/// One capture per lane; claims hold the risky typed shapes, the item ids are uuid-shaped.
fn captures(batch: &BatchRow) -> Vec<CaptureRow> {
    let claims = r#"[{"accepted_at":"2026-08-15T08:46:44Z","ledger":"sub1080","line":7,"source":{"event_date":"2004-02-29","event_date_token":"250426","source_account":"x:@summer","target_subject":""}}]"#;
    [("kept", 20260404, Some("seed"), 0), ("rejects", 0, None, 0), ("small", 20250426, Some("event_date_token"), 2)].iter().enumerate().map(|(i, (lane, day, basis, dropped))| {
        let scrape = format!("{:064x}", 0xa11ce + i);
        CaptureRow {
            capture_id: capture_id(&batch.batch_id, &scrape), batch_id: batch.batch_id.clone(), scrape_id: scrape, item_id: id(700 + i as u32),
            lanes: vec![(*lane).to_owned()], lane: (*lane).to_owned(), file_type: "jpg".into(), size: 1_000 + i as u64, how: "link".into(),
            claims_json: claims.into(), claims_dropped: *dropped, claim_day: *day, claim_day_basis: basis.map(str::to_owned), listed: true,
            ledger_hash_differs: i == 1, rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None,
        }
    }).collect()
}

/// The batch started, its captures, the batch done: every line of the two kinds.
fn fixture(store: &Store) -> (Vec<Line>, BatchRow, Vec<CaptureRow>) {
    let mut lines = Vec::new();
    let running = batch("running", 1);
    save(store, plan_batch(store, &running, &ctx(1)).unwrap(), &mut lines, false);
    let rows = captures(&running);
    save(store, plan_captures(store, &running, &rows, &ctx(2)).unwrap(), &mut lines, false);
    let done = batch("done", 1);
    save(store, plan_batch(store, &done, &ctx(3)).unwrap(), &mut lines, false);
    (lines, done, rows)
}

fn latest(lines: &[Line]) -> BTreeMap<FieldKey, Value> {
    lines.iter().filter_map(|l| field_key(l).map(|k| (k, l.after.clone()))).collect()
}

#[test]
fn wp0365_readers_table_owns_the_adopt_kinds() {
    let owner = |kind: EntryKind, subject: &str| READERS.iter().position(|(owns, _)| owns(kind, subject));
    assert_eq!(owner(EntryKind::CaptureDef, "c"), Some(1));
    assert_eq!(owner(EntryKind::BatchDef, "b"), Some(1));
    for kind in EntryKind::SUBJECT_KINDS {
        assert_eq!(owner(kind, "s"), Some(0), "{kind:?}");
    }
    assert_eq!(owner(EntryKind::NoteText, "subject:s"), Some(0));
    assert_eq!(owner(EntryKind::NoteText, "i1"), None, "item notes stay with the host's reads");
    for kind in [EntryKind::ItemHidden, EntryKind::ItemHash, EntryKind::ItemRemoved, EntryKind::TagName, EntryKind::TagLink] {
        assert_eq!(owner(kind, "x"), None, "{kind:?}");
    }
    assert!(covers(&(EntryKind::CaptureDef, "c".into(), "capture".into())) && covers(&(EntryKind::BatchDef, "b".into(), "batch_def".into())));
}

#[test]
fn wp0365_repair_reads_back_every_adopt_field() {
    let store = store();
    let (mut lines, _, rows) = fixture(&store);
    let kinds: Vec<&str> = lines.iter().map(|l| l.kind.as_str()).collect();
    assert_eq!(kinds, ["batch.def", "capture.def", "capture.def", "capture.def", "batch.def"]);
    let (read, gone) = read_rows(&store, &lines).unwrap();
    let plan = plan_repair(&lines, &read, &gone);
    assert!(plan.voids.is_empty() && plan.repairs.is_empty(), "every field reads back equal: {:?} {:?}", plan.voids, plan.repairs);
    for (key, after) in latest(&lines) {
        assert_eq!(read.get(&key).map(|r| &r.value), Some(&after), "{key:?}");
    }
    let batch_key = latest(&lines).into_keys().find(|k| k.0 == EntryKind::BatchDef).unwrap();
    assert_eq!(read[&batch_key].value["label"], "2026-08-15T08:46:44Z", "free text reads back without its guard and untyped");
    assert_eq!((read[&batch_key].value["root_display"].as_str(), read[&batch_key].value["store_root"].as_str()), (Some("D:\\x"), Some("a:b")));
    // A restart after a crash between append and commit: exactly those lines are voided.
    let mut changed = rows.clone();
    changed[0].claim_day = 20260405;
    changed[0].rev = 1;
    let running = batch("running", 2);
    let mut crashed = save(&store, plan_captures(&store, &running, &changed, &ctx(4)).unwrap(), &mut lines, true);
    crashed.extend(save(&store, plan_batch(&store, &running, &ctx(5)).unwrap(), &mut lines, true));
    let mut unknown = lines[0].clone();
    unknown.seq = lines.len() as u64 + 1;
    unknown.kind = EntryKind::from_wire("future.kind");
    lines.push(unknown);
    let (read, gone) = read_rows(&store, &lines).unwrap();
    let plan = plan_repair(&lines, &read, &gone);
    assert_eq!(plan.voids, crashed);
    assert!(plan.repairs.is_empty());
    assert_eq!(plan.unknown_kind_lines, 1);
}

#[test]
fn wp0365_check_now_covers_adopt_kinds() {
    let store = store();
    let (lines, _, rows) = fixture(&store);
    let folded = latest(&lines);
    let keys: Vec<FieldKey> = folded.keys().cloned().collect();
    assert_eq!(keys.len(), 4, "three captures and one batch");
    assert!(keys.iter().all(covers), "Check now covers both kinds");
    assert_eq!(row_values(&store, &keys).unwrap(), folded, "Check now is equal");
    // A planted difference in one capture row is reported with its kind and subject.
    store.sql("UPDATE type::record('sb_capture', $k) SET claim_day = 20990101 RETURN NONE;", json!({"k": rows[2].capture_id}));
    let now = row_values(&store, &keys).unwrap();
    let differ: Vec<(&str, String)> = keys.iter().filter(|k| now.get(*k) != folded.get(*k)).map(|k| (k.0.as_str(), k.1.clone())).collect();
    assert_eq!(differ, [("capture.def", rows[2].capture_id.clone())]);
}

#[test]
fn wp0365_runs_bring_in_kinds_are_exclusive() {
    assert!(EXCLUSIVE.contains(&"adopt_preview") && EXCLUSIVE.contains(&"adopt"));
    assert_eq!((voxvulgi_adopt::RUN_PREVIEW, voxvulgi_adopt::RUN_ADOPT), ("adopt_preview", "adopt"), "the host admits these exact kinds");
    let table = RunTable::default();
    assert!(table.admit("a1", "adopt", "h").unwrap().is_some());
    for kind in ["adopt_preview", "adopt", "restore", "restore_preview", "facial", "bulk", "book_sync"] {
        let error = table.admit("x", kind, "h").unwrap_err();
        assert_eq!(error.code, ErrorCode::Busy, "{kind}");
        assert!(error.message.contains("a1"), "BUSY names the running run");
    }
    assert!(table.admit("u1", "removed_check", "h").unwrap().is_some(), "upkeep waits only for a restore");
    table.finish("a1", Ok(voxvulgi_sourcebook::runs::Finished { report: json!({}), counts: json!({}) }));
    assert!(table.admit("p1", "adopt_preview", "h").unwrap().is_some());
    assert_eq!(table.admit("r1", "restore", "h").unwrap_err().code, ErrorCode::Busy);
}
