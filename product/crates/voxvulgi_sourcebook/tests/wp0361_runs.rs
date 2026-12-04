//! WP-0361 (VV-0361-TD-015, TD-026): book_sync and subject_retire are exclusive run kinds, and a
//! subject_retire run keeps its change list for Undo in this session.

use serde_json::json;
use voxvulgi_kernel::{CancelFlag, ErrorCode};
use voxvulgi_sourcebook::bulk::Change;
use voxvulgi_sourcebook::runs::{Finished, RunCtx, RunTable, EXCLUSIVE, UNDOABLE};

#[test]
fn wp0361_runs_exclusive_book_sync() {
    assert!(EXCLUSIVE.contains(&"book_sync") && EXCLUSIVE.contains(&"subject_retire"));
    assert!(UNDOABLE.contains(&"subject_retire") && !UNDOABLE.contains(&"book_sync"), "a sync is not undone; its book follows the sources");
    let table = RunTable::default();
    assert!(table.admit("s1", "book_sync", "h").unwrap().is_some());
    for kind in ["book_sync", "subject_retire", "bulk", "bulk_undo", "tag_retire", "restore", "facial"] {
        let error = table.admit("x", kind, "h").unwrap_err();
        assert_eq!(error.code, ErrorCode::Busy, "{kind}");
        assert!(error.message.contains("s1"), "BUSY names the running run");
    }
    assert!(table.admit("u1", "removed_check", "h").unwrap().is_some(), "upkeep waits only for a restore");
    table.finish("s1", Ok(Finished { report: json!({"changed": 3}), counts: json!({}) }));
    assert!(table.changes("s1").is_none(), "a sync keeps no change list");
    assert!(table.status(Some("s1")).unwrap().get("undo").is_none());
    // A merge keeps its changes; Undo is offered once it ends.
    assert!(table.admit("m1", "subject_retire", "h").unwrap().is_some());
    let change = Change { tag_id: "a".into(), item_id: String::new(), field: "subject_state".into(), before: json!("active"), after: json!("merged:b") };
    RunCtx { run_id: "m1".into(), cancel: CancelFlag::new(), table: &table }.keep_changes(vec![change.clone()]);
    assert_eq!(table.status(Some("m1")).unwrap()["undo"], "not_available", "no Undo while it runs");
    table.finish("m1", Ok(Finished { report: json!({"changed": 1}), counts: json!({}) }));
    assert_eq!(table.changes("m1"), Some(vec![change]));
    assert_eq!(table.status(Some("m1")).unwrap()["undo"], "available");
}
