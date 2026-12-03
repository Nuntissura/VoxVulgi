//! WP-0359 startup repair on the pinned server: each crash state, the 2 s budget, and an
//! unavailable data root that never fails the start.

mod store_harness;

use std::time::Duration;

use serde_json::{json, Map, Value};
use store_harness::{call, op, Rig};
use voxvulgi_journal::{Journal, JournalConfig};
use voxvulgi_kernel::{EntryDraft, EntryKind};
use voxvulgi_sourcebook_host::{ErrorCode, Host, ProfileKind};

fn note_draft(item: &str, rev: u64, text: &str, save: &str) -> EntryDraft {
    let mut key = Map::new();
    for (k, v) in [("item_id", json!(item)), ("media_path", Value::Null), ("service", Value::Null), ("media_id", Value::Null), ("hash", Value::Null)] {
        key.insert(k.into(), v);
    }
    EntryDraft {
        kind: EntryKind::NoteText, key, field: "text".into(), rev, after: json!(text), save_id: save.into(),
        op_id: None, actor: "operator".into(), actor_verified: true, at_ms: 1_764_000_000_000,
    }
}

fn save_id(n: u8) -> String {
    format!("{n:08x}-0000-4000-8000-000000000000")
}

/// Writes a note row as a committed save would.
fn note_row(rig: &Rig, item: &str, text: &str, rev: u64, save: &str) {
    rig.write("UPSERT type::record('sb_note', $key) MERGE $fields RETURN NONE;", json!({
        "key": format!("item.{item}"),
        "fields": {"target_kind": "item", "target_id": item, "text": text, "rev": rev, "field_save": {"text": save}, "updated_at_ms": 1},
    }));
}

#[test]
fn wp0359_repair_crash_states_make_verify_equal() {
    let rig = Rig::memory("repair_states");
    // The tables exist (first start), then the app "crashes" with these journal tails.
    let (first, _) = rig.host();
    drop(first);
    let primary = rig.paths.base_dir.join("sourcebook_data").join("safety_copy");
    let mirror = rig.paths.base_dir.join("sourcebook").join("safety_copy_mirror");
    {
        let journal = Journal::open(JournalConfig::new(primary.clone(), mirror.clone())).unwrap();
        // 1. A line without its commit (crash between append and commit).
        journal.append(&[note_draft("a", 1, "never committed", &save_id(1))]).unwrap();
        // 2. A commit, then a retry's line whose void was never written.
        journal.append(&[note_draft("b", 1, "committed", &save_id(2))]).unwrap();
        note_row(&rig, "b", "committed", 1, &save_id(2));
        journal.append(&[note_draft("b", 2, "stale retry", &save_id(3))]).unwrap();
        // 3. An unknown commit outcome: voided, but the commit applied after all.
        let applied = journal.append(&[note_draft("c", 1, "applied late", &save_id(4))]).unwrap();
        journal.append_void(&[applied[0].seq], "operator", 1).unwrap();
        note_row(&rig, "c", "applied late", 1, &save_id(4));
    }
    let (host, report) = rig.host();
    assert!(report.repair.finished && report.saves_enabled, "{report:?}");
    assert_eq!((report.repair.voided, report.repair.repaired), (2, 1), "{report:?}");
    assert_eq!(rig.traced("sourcebook_repair").len(), 2);
    let verify = call(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!((verify["chain_ok"].clone(), verify["equal"].clone()), (json!(true), json!(true)), "{verify}");
    // A third start finds nothing to repair.
    let (_again, report) = rig.host();
    assert_eq!((report.repair.voided, report.repair.repaired), (0, 0));
}

#[test]
fn wp0359_repair_budget_two_seconds() {
    assert_eq!(voxvulgi_sourcebook_host::REPAIR_BUDGET, Duration::from_millis(2_000));
    let rig = Rig::memory("repair_budget");
    let (host, report) = Host::schema_step_with_report(rig.store.clone(), &rig.paths, ProfileKind::Headless, rig.trace_sink(), Duration::ZERO).unwrap();
    assert!(!report.repair.finished);
    assert!(!report.saves_enabled);
    assert!(report.reason.as_deref().unwrap().contains("did not finish within 2 seconds"), "{:?}", report.reason);
    let error = call(&host, "sourcebook.note.set", json!({"item_id": "x", "text": "t", "expected_rev": 0}), Some(&op())).unwrap_err();
    assert_eq!(error.code, ErrorCode::JournalUnavailable);
    assert!(error.message.contains("did not finish"));
    let repair = rig.traced("sourcebook_repair");
    assert_eq!(repair[0]["finished"], false);
}

#[test]
fn wp0359_unavailable_data_root_keeps_start() {
    let rig = Rig::memory("data_root_missing");
    // The configured data root sits under a file, so no folder can be made there.
    let blocker = rig.paths.base_dir.join("not_a_folder.txt");
    std::fs::write(&blocker, b"x").unwrap();
    std::fs::write(rig.paths.config_dir().join("sourcebook_data_dir.txt"), format!("{}\n", blocker.join("data").display())).unwrap();
    let (host, report) = rig.host();
    assert!(!report.saves_enabled);
    let reason = report.reason.clone().unwrap();
    assert!(reason.contains("not available") && reason.ends_with("check the folder in Options."), "{reason}");
    assert_eq!(report.defined.len(), 7, "the schema is still defined");
    let error = call(&host, "sourcebook.note.set", json!({"item_id": "x", "text": "t", "expected_rev": 0}), Some(&op())).unwrap_err();
    assert_eq!(error.code, ErrorCode::JournalUnavailable);
    let status = call(&host, "sourcebook.journal.status", json!({}), None).unwrap();
    assert_eq!((status["saves_enabled"].clone(), status["data_dir"]["saves_enabled"].clone()), (json!(false), json!(false)));
    // Reads still work.
    assert!(call(&host, "sourcebook.gallery.page", json!({"view": "all"}), None).is_ok());
    let schema = rig.traced("sourcebook_schema");
    assert_eq!(schema[0]["saves_enabled"], false);
}

#[test]
fn wp0359_shutdown_checkpoint_then_mirror_equals_primary() {
    let rig = Rig::memory("shutdown_mirror");
    let (host, _) = rig.host();
    rig.sql("INSERT INTO library_item $rows RETURN NONE;", json!({"rows": [store_harness::item("m-1", 1, "D_media/m-1.mkv", true)]}));
    host.start_background();
    for text in ["one", "two", "three"] {
        let rev = call(&host, "sourcebook.item.get", json!({"item_id": "m-1"}), None).unwrap()["note"]["rev"].as_u64().unwrap_or(0);
        call(&host, "sourcebook.note.set", json!({"item_id": "m-1", "text": text, "expected_rev": rev}), Some(&op())).unwrap();
    }
    host.shutdown(Duration::from_secs(2));
    let journal = host.journal().unwrap();
    let status = journal.status();
    let last = journal.last().unwrap();
    assert_eq!(journal.last_checkpoint_seq(), last.seq, "the shutdown checkpoint is the last line");
    assert_eq!(status.mirror_last_seq, last.seq, "the final catch-up ran after the checkpoint");
    let primary = rig.paths.base_dir.join("sourcebook_data").join("safety_copy");
    let mirror = rig.paths.base_dir.join("sourcebook").join("safety_copy_mirror");
    let segments: Vec<String> = std::fs::read_dir(&primary).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("sbj_") && n.ends_with(".jsonl")).collect();
    assert!(!segments.is_empty());
    for name in segments {
        assert_eq!(std::fs::read(primary.join(&name)).unwrap(), std::fs::read(mirror.join(&name)).unwrap(), "{name}: mirror equals primary");
    }
    // After shutdown new commands are refused.
    assert_eq!(call(&host, "sourcebook.journal.status", json!({}), None).unwrap_err().code, ErrorCode::NotReady);
}
