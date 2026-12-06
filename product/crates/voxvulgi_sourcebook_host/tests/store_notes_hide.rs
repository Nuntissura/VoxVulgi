//! WP-0359 store tests on the pinned server: the schema step, the commit shape, notes and hide.

mod store_harness;

use serde_json::{json, Value};
use store_harness::{call, insert, item, op, Rig};
use voxvulgi_annotations::{ITEM_COMMIT_SQL, NOTE_COMMIT_SQL, READ_ITEMS_SQL, READ_NOTE_SQL, SCHEMA};
use voxvulgi_sourcebook_host::ErrorCode;

fn library(rig: &Rig, n: usize) -> Vec<String> {
    let ids: Vec<String> = (0..n).map(|i| format!("item-{i:04}")).collect();
    let rows: Vec<Value> = ids.iter().enumerate().map(|(i, id)| item(id, 1_700_000_000_000 + i as i64, &format!("m/{id}.mkv"), true)).collect();
    insert(rig, "library_item", &rows);
    ids
}

fn sb_rows(rig: &Rig) -> (Value, Value) {
    let rows = rig.sql("SELECT * FROM sb_item ORDER BY id; SELECT * FROM sb_note ORDER BY id;", json!({}));
    (rows[0].clone(), rows[1].clone())
}

#[test]
fn wp0359_schema_step_defines_and_is_idempotent() {
    let rig = Rig::memory("schema");
    let (host, report) = rig.host();
    assert_eq!(report.defined, ["sb_item", "idx_sb_item_hash", "idx_sb_item_hidden", "sb_note", "idx_sb_note_target", "sb_meta", "idx_sb_library_kind_ext"]);
    assert!(report.saves_enabled, "{:?}", report.reason);
    assert!(report.repair.finished);
    let info = rig.sql("INFO FOR DB;", json!({}));
    let tables = &info[0]["tables"];
    assert!(tables.get("sb_item").is_some() && tables.get("sb_note").is_some(), "{tables}");
    let indexes = rig.sql("INFO FOR TABLE sb_item; INFO FOR TABLE sb_note;", json!({}));
    assert!(indexes[0]["indexes"].get("idx_sb_item_hash").is_some() && indexes[0]["indexes"].get("idx_sb_item_hidden").is_some());
    assert!(indexes[1]["indexes"].get("idx_sb_note_target").is_some());
    let library_info = rig.sql("INFO FOR TABLE library_item;", json!({}));
    assert!(library_info[0]["indexes"].get("idx_sb_library_kind_ext").is_some(), "the Pictures index on library_item");
    let schema = rig.traced("sourcebook_schema");
    assert_eq!(schema.len(), 1);
    assert!(schema[0]["kind_index_ms"].as_u64().is_some());
    // A row, then a second start: nothing new defined, no row changed.
    let ids = library(&rig, 1);
    call(&host, "sourcebook.note.set", json!({"item_id": ids[0], "text": "kept", "expected_rev": 0}), Some(&op())).unwrap();
    let before = sb_rows(&rig);
    let info_before = rig.sql("INFO FOR DB;", json!({}));
    let (_again, second) = rig.host();
    assert!(second.saves_enabled && second.repair.finished && second.repair.voided == 0 && second.repair.repaired == 0);
    assert_eq!(sb_rows(&rig), before);
    assert_eq!(rig.sql("INFO FOR DB;", json!({})), info_before);
    assert_eq!(SCHEMA.len(), 6, "WP-0364 adds sb_meta");
}

#[test]
fn wp0359_commit_shape_applies_whole_chunk_or_nothing() {
    let rig = Rig::memory("commit_shape");
    let (_host, _) = rig.host();
    let row = |key: &str, expected: u64, fields: Value| json!({"key": key, "expected_rev": expected, "fields": fields});
    // The exact commit text of voxvulgi_annotations runs on 4.0.1; BEGIN and COMMIT each answer a
    // result around the three statements (the port strips them).
    let first = json!({"rows": [
        row("a", 0, json!({"item_id": "a", "rev": 1, "hidden_everywhere": true, "field_save": {"hidden_everywhere": "s1"}})),
        row("b", 0, json!({"item_id": "b", "rev": 1, "hidden_everywhere": true, "field_save": {"hidden_everywhere": "s1"}})),
    ]});
    let results = rig.write(ITEM_COMMIT_SQL, first);
    assert_eq!(results.len(), 3, "LET, IF, RETURN: {results:?}");
    assert_eq!(results[2], json!([0, 0]));
    // One stale rev in the chunk: nothing at all is applied, the current revs come back.
    let stale = json!({"rows": [
        row("a", 1, json!({"rev": 2, "hash": "h", "field_save": {"hash": "s2"}})),
        row("b", 0, json!({"rev": 9})),
    ]});
    assert_eq!(rig.write(ITEM_COMMIT_SQL, stale)[2], json!([1, 1]));
    let rows = rig.sql("SELECT VALUE rev FROM sb_item ORDER BY id;", json!({}));
    assert_eq!(rows[0], json!([1, 1]), "all or nothing");
    // MERGE merges field_save deeply: the other keys stay.
    let merge = json!({"rows": [row("a", 1, json!({"rev": 2, "hash": "h", "field_save": {"hash": "s2"}}))]});
    assert_eq!(rig.write(ITEM_COMMIT_SQL, merge)[2], json!([1]));
    let fs = rig.sql("SELECT VALUE field_save FROM ONLY sb_item:a;", json!({}));
    assert_eq!(fs[0], json!({"hash": "s2", "hidden_everywhere": "s1"}), "deep merge");
    // READ_ITEMS_SQL leaves missing rows out.
    let read = rig.sql(READ_ITEMS_SQL, json!({"item_ids": ["a", "missing", "b"]}));
    let got: Vec<&str> = read.last().unwrap().as_array().unwrap().iter().map(|r| r["item_id"].as_str().unwrap()).collect();
    assert_eq!(got, ["a", "b"]);
    // FROM ONLY answers NONE for a missing note.
    assert_eq!(rig.sql(READ_NOTE_SQL, json!({"key": "item.zz"}))[0], Value::Null);
    let note = json!({"rows": [row("item.x", 0, json!({"target_kind": "item", "target_id": "x", "text": "t", "rev": 1}))]});
    assert_eq!(rig.write(NOTE_COMMIT_SQL, note)[2], json!([0]));
    assert_eq!(rig.sql(READ_NOTE_SQL, json!({"key": "item.x"}))[0]["text"], "t");
}

#[test]
fn wp0359_note_set_get_conflict_and_operation_replay() {
    let rig = Rig::memory("notes");
    let (host, _) = rig.host();
    let ids = library(&rig, 2);
    let id = &ids[0];
    assert_eq!(call(&host, "sourcebook.item.get", json!({"item_id": id}), None).unwrap(),
        json!({"item_id": id, "note": null, "hidden_everywhere": false, "item_rev": 0, "links": [], "books": [], "sources": [], "brought_in": [], "events": []}));
    assert_eq!(call(&host, "sourcebook.item.get", json!({"item_id": "nope"}), None).unwrap_err().code, ErrorCode::NotFound);
    assert_eq!(call(&host, "sourcebook.note.set", json!({"item_id": "nope", "text": "x", "expected_rev": 0}), Some(&op())).unwrap_err().code, ErrorCode::NotFound);
    assert_eq!(call(&host, "sourcebook.note.set", json!({"item_id": id, "text": "x", "expected_rev": 0}), None).unwrap_err().code, ErrorCode::InvalidInput);

    let first = op();
    let saved = call(&host, "sourcebook.note.set", json!({"item_id": id, "text": "one\r\ntwo", "expected_rev": 0}), Some(&first)).unwrap();
    assert_eq!(saved["rev"], 1);
    assert!(saved["journal_seq"].as_u64().is_some());
    let got = call(&host, "sourcebook.item.get", json!({"item_id": id}), None).unwrap();
    assert_eq!(got["note"]["text"], "one\ntwo");
    assert_eq!(got["note"]["rev"], 1);
    let lines_before = call(&host, "sourcebook.journal.status", json!({}), None).unwrap()["last_seq"].as_u64().unwrap();
    // The same operation again: the stored outcome, no new line.
    let replay = call(&host, "sourcebook.note.set", json!({"item_id": id, "text": "one\r\ntwo", "expected_rev": 0}), Some(&first)).unwrap();
    assert_eq!(replay["rev"], 1);
    assert_eq!(replay["journal_seq"], Value::Null);
    assert_eq!(call(&host, "sourcebook.journal.status", json!({}), None).unwrap()["last_seq"].as_u64().unwrap(), lines_before);
    // The same operation id with another input.
    let reused = call(&host, "sourcebook.note.set", json!({"item_id": id, "text": "other", "expected_rev": 1}), Some(&first)).unwrap_err();
    assert_eq!(reused.code, ErrorCode::OperationReused);
    // A stale expected_rev.
    let stale = call(&host, "sourcebook.note.set", json!({"item_id": id, "text": "late", "expected_rev": 0}), Some(&op())).unwrap_err();
    assert_eq!(stale.code, ErrorCode::RevConflict);
    assert!(stale.message.contains("current rev 1"), "{}", stale.message);
    // Clearing keeps the row with "" ; too large and NUL are refused.
    let cleared = call(&host, "sourcebook.note.set", json!({"item_id": id, "text": "", "expected_rev": 1}), Some(&op())).unwrap();
    assert_eq!(cleared["rev"], 2);
    assert_eq!(call(&host, "sourcebook.item.get", json!({"item_id": id}), None).unwrap()["note"]["text"], "");
    assert_eq!(call(&host, "sourcebook.note.set", json!({"item_id": id, "text": "x".repeat(20_001), "expected_rev": 2}), Some(&op())).unwrap_err().code, ErrorCode::TooLarge);
    assert_eq!(call(&host, "sourcebook.note.set", json!({"item_id": id, "text": "a\u{0}b", "expected_rev": 2}), Some(&op())).unwrap_err().code, ErrorCode::InvalidInput);
    // The row carries the save bookkeeping; the trace never carries the note text.
    let row = rig.sql("SELECT * FROM ONLY type::record('sb_note', $k);", json!({"k": format!("item.{id}")}))[0].clone();
    assert_eq!((row["target_kind"].as_str(), row["target_id"].as_str(), row["rev"].as_u64()), (Some("item"), Some(id.as_str()), Some(2)));
    assert!(row["field_save"]["text"].as_str().is_some() && row["last_op_hash"].as_str().unwrap().len() == 64);
    let saves = rig.traced("sourcebook_save");
    assert!(saves.len() >= 4);
    assert!(!format!("{saves:?}").contains("one\\ntwo"));
    let verify = call(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!((verify["chain_ok"].as_bool(), verify["equal"].as_bool()), (Some(true), Some(true)), "{verify}");
}

#[test]
fn wp0359_hide_200_and_unhide() {
    let rig = Rig::memory("hide");
    let (host, _) = rig.host();
    let ids = library(&rig, 201);
    let chunk: Vec<&String> = ids.iter().take(200).collect();
    assert_eq!(call(&host, "sourcebook.item.hidden.set", json!({"item_ids": ids, "hidden": true}), Some(&op())).unwrap_err().code, ErrorCode::TooLarge);
    assert_eq!(call(&host, "sourcebook.item.hidden.set", json!({"item_ids": [], "hidden": true}), Some(&op())).unwrap_err().code, ErrorCode::InvalidInput);
    let hidden = call(&host, "sourcebook.item.hidden.set", json!({"item_ids": chunk, "hidden": true}), Some(&op())).unwrap();
    assert_eq!(hidden["changed"].as_array().unwrap().len(), 200);
    assert_eq!(hidden["unchanged"], json!([]));
    let seqs = hidden["journal_seqs"].as_array().unwrap();
    assert_eq!(seqs[1].as_u64().unwrap() - seqs[0].as_u64().unwrap(), 199, "one line per changed item");
    let row = rig.sql("SELECT * FROM ONLY sb_item:`item-0003`;", json!({}))[0].clone();
    assert_eq!((row["hidden_everywhere"].as_bool(), row["rev"].as_u64(), row["item_created_at_ms"].as_i64()), (Some(true), Some(1), Some(1_700_000_000_003)));
    assert_eq!(row["removed"], false);
    // Already hidden items are unchanged and get no line.
    let again = call(&host, "sourcebook.item.hidden.set", json!({"item_ids": [ids[0], ids[200]], "hidden": true}), Some(&op())).unwrap();
    assert_eq!((again["changed"].clone(), again["unchanged"].clone()), (json!([ids[200]]), json!([ids[0]])));
    // Unhide is the same command with hidden false; rev + 1.
    let shown = call(&host, "sourcebook.item.hidden.set", json!({"item_ids": [ids[3]], "hidden": false}), Some(&op())).unwrap();
    assert_eq!(shown["changed"], json!([ids[3]]));
    let row = rig.sql("SELECT * FROM ONLY sb_item:`item-0003`;", json!({}))[0].clone();
    assert_eq!((row["hidden_everywhere"].as_bool(), row["rev"].as_u64()), (Some(false), Some(2)));
    assert_eq!(call(&host, "sourcebook.item.get", json!({"item_id": ids[3]}), None).unwrap()["item_rev"], 2);
    let verify = call(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "{verify}");
    assert_eq!(verify["rows_checked"], 201);
    // The 200-item chunk with one stale rev (nothing applied, lines voided, retry succeeds) is
    // src/store_tests.rs wp0359_hide_chunk_stale_rev_voids_and_retries (it needs the crate's save
    // sequence to plan one stale rev deterministically).
}
