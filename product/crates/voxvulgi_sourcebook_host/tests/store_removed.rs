//! WP-0364 removal check on the pinned in-memory server (A17): operator_deleted and a gone
//! library row are removed, missing and delete_pending are not, available again is not removed.
//! The row-gone case deletes a row on this test's own in-memory server (open decision 6).

mod store_harness;

use std::time::Duration;

use serde_json::{json, Value};
use store_harness::{call, insert, item, op, run_to_end, Rig};
use voxvulgi_kernel::EntryKind;

/// The save gate is process-wide (`SaveGate::global`): a save by the other test's host would make
/// the shutdown window's zero-wait probe skip it (`gate_busy`), so the tests here run one at a time.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn removed(rig: &Rig) -> Vec<Value> {
    rig.sql("SELECT VALUE item_id FROM sb_item WHERE removed = true ORDER BY item_id;", json!({}))[0].as_array().unwrap().clone()
}

#[test]
fn wp0364_removed_check_states_and_budget() {
    let _serial = serial();
    let rig = Rig::memory("removed");
    let (host, _) = rig.host();
    let ids = ["r-avail", "r-deleted", "r-gone", "r-missing", "r-pending", "r-note-only"];
    insert(&rig, "library_item", &ids.iter().enumerate().map(|(i, id)| item(id, i as i64, &format!("D_media/{id}.mkv"), true)).collect::<Vec<_>>());
    rig.sql("INSERT INTO media_source_identity $rows RETURN NONE;", json!({"rows": [{"id": "youtube__g1", "service": "youtube", "media_id": "g1", "library_item_id": "r-gone"}]}));
    call(&host, "sourcebook.item.hidden.set", json!({"item_ids": &ids[..5], "hidden": true}), Some(&op())).unwrap();
    call(&host, "sourcebook.note.set", json!({"item_id": "r-note-only", "text": "a note", "expected_rev": 0}), Some(&op())).unwrap();
    for (id, status) in [("r-deleted", "operator_deleted"), ("r-missing", "missing"), ("r-pending", "delete_pending"), ("r-note-only", "operator_deleted")] {
        rig.write("UPDATE type::record('library_item', $id) SET file_status = $status RETURN NONE;", json!({"id": id, "status": status}));
    }
    rig.write("DELETE library_item:`r-gone` RETURN NONE;", json!({}));
    let run = run_to_end(&host, "sourcebook.removed.check", json!({}), Some(&op()));
    assert_eq!(run["state"], "done", "{run}");
    assert_eq!((run["report"]["checked"].clone(), run["report"]["marked_removed"].clone(), run["report"]["cursor_done"].clone()), (json!(6), json!(3), json!(true)), "{run}");
    assert_eq!(removed(&rig), [json!("r-deleted"), json!("r-gone"), json!("r-note-only")]);
    // item.removed lines through the save sequence; the gone item's key from its source identity.
    let journal = host.journal().unwrap();
    let lines: Vec<_> = journal.lines_after(0, u64::MAX).unwrap().into_iter().filter(|l| l.kind == EntryKind::ItemRemoved).collect();
    assert_eq!(lines.len(), 3);
    let gone = lines.iter().find(|l| l.key["item_id"] == "r-gone").unwrap();
    assert_eq!((gone.key["service"].clone(), gone.key["media_id"].clone(), gone.key["media_path"].clone()), (json!("youtube"), json!("g1"), Value::Null));
    assert!(lines.iter().all(|l| l.actor == "voxvulgi"));
    // A re-download makes it available again: not removed any more; a rerun marks nothing else.
    rig.write("UPDATE library_item:`r-deleted` SET file_status = 'available' RETURN NONE;", json!({}));
    let run = run_to_end(&host, "sourcebook.removed.check", json!({}), Some(&op()));
    assert_eq!((run["report"]["marked_removed"].clone(), run["report"]["marked_present"].clone()), (json!(0), json!(1)));
    assert_eq!(removed(&rig), [json!("r-gone"), json!("r-note-only")]);
    let verify = call(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "{verify}");
    let traces = rig.traced("sourcebook_removed_check");
    assert_eq!(traces.len(), 2);
    assert!(traces.iter().all(|t| t["mode"] == "daily" && t.get("elapsed_ms").is_some()));
    let upkeep = call(&host, "sourcebook.journal.status", json!({}), None).unwrap()["upkeep"].clone();
    assert!(upkeep["removed_last_run_ms"].as_i64().is_some(), "{upkeep}");
    // The shutdown window marks items set to operator_deleted since this start, before the checkpoint.
    rig.write("UPDATE library_item:`r-avail` SET file_status = 'operator_deleted', file_status_changed_at_ms = $now RETURN NONE;", json!({"now": voxvulgi_kernel::now_ms()}));
    host.shutdown(Duration::from_secs(2));
    assert!(removed(&rig).contains(&json!("r-avail")), "marked by the shutdown window: shutdown {:?}, checks {:?}",
        rig.traced("sourcebook_shutdown"), rig.traced("sourcebook_removed_check"));
    let journal = host.journal().unwrap();
    assert_eq!(journal.last_checkpoint_seq(), journal.last().unwrap().seq, "the checkpoint comes after the window");
    let window = rig.traced("sourcebook_removed_check");
    assert_eq!(window.last().unwrap()["mode"], "shutdown");
}

/// Remediation D1: the startup repair reads `removed`, so a committed item.removed line is not
/// voided at the next start and verify stays equal.
#[test]
fn wp0364_removed_lines_survive_restart_repair() {
    let _serial = serial();
    let rig = Rig::memory("removed_restart");
    let (host, _) = rig.host();
    insert(&rig, "library_item", &[item("d-1", 1, "D_media/d-1.mkv", true), item("d-2", 2, "D_media/d-2.mkv", true)]);
    call(&host, "sourcebook.item.hidden.set", json!({"item_ids": ["d-1", "d-2"], "hidden": true}), Some(&op())).unwrap();
    rig.write("UPDATE library_item:`d-1` SET file_status = 'operator_deleted' RETURN NONE;", json!({}));
    let run = run_to_end(&host, "sourcebook.removed.check", json!({}), Some(&op()));
    assert_eq!(run["report"]["marked_removed"], 1, "{run}");
    let removed_seqs: Vec<u64> = host.journal().unwrap().lines_after(0, u64::MAX).unwrap().into_iter()
        .filter(|l| l.kind == EntryKind::ItemRemoved).map(|l| l.seq).collect();
    assert_eq!(removed_seqs.len(), 1);
    // Close without the clean-shutdown checkpoint path mattering: a restart runs the repair.
    drop(host);
    let (again, report) = rig.host();
    assert!(report.repair.finished && report.saves_enabled, "{report:?}");
    assert_eq!((report.repair.voided, report.repair.repaired), (0, 0), "{report:?}");
    let lines = again.journal().unwrap().lines_after(0, u64::MAX).unwrap();
    let voided: Vec<u64> = lines.iter().filter(|l| l.kind == EntryKind::Void).filter_map(|l| l.key["of_seq"].as_u64()).collect();
    assert!(!voided.contains(&removed_seqs[0]), "the item.removed line is not voided: {voided:?}");
    let verify = call(&again, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "{verify}");
    assert_eq!(removed(&rig), [json!("d-1")]);
    // A clean close and a third start find nothing to repair either.
    again.shutdown(Duration::from_secs(2));
    let (third, report) = rig.host();
    assert_eq!((report.repair.voided, report.repair.repaired), (0, 0));
    assert_eq!(call(&third, "sourcebook.journal.verify", json!({}), None).unwrap()["equal"], true);
}
