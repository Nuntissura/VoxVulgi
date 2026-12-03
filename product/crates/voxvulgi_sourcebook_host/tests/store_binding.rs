//! WP-0364 store binding and "Start new safety copy…" on the pinned server (A07, A08).

mod store_harness;

use std::time::Duration;

use serde_json::{json, Map, Value};
use store_harness::{call, copy_folder, folder_hashes, insert, item, op, primary_of, Rig};
use voxvulgi_journal::{Journal, JournalConfig};
use voxvulgi_kernel::{EntryDraft, EntryKind};
use voxvulgi_sourcebook_host::ErrorCode;

fn last_checkpoint_store_id(journal: &Journal) -> Option<String> {
    journal.lines_after(0, u64::MAX).unwrap().into_iter().rev().find(|l| l.kind == EntryKind::Checkpoint)
        .and_then(|l| l.after.get("store_id").and_then(Value::as_str).map(str::to_owned))
}

fn status(host: &voxvulgi_sourcebook_host::Host) -> Value {
    call(host, "sourcebook.journal.status", json!({}), None).unwrap()
}

#[test]
fn wp0364_store_binding_states() {
    // A fresh profile binds; sb_meta:store is made once; checkpoints carry the store id.
    let rig = Rig::memory("bind_fresh");
    let (host, _) = rig.host();
    let first = status(&host);
    assert_eq!(first["binding"], "bound", "{first}");
    let store_id = first["store_id"].as_str().unwrap().to_owned();
    assert_eq!(last_checkpoint_store_id(&host.journal().unwrap()).as_deref(), Some(store_id.as_str()));
    assert!(first["upkeep"].get("pictures_total").is_some() && first["primary_dir"].is_string() && first["saves_enabled"] == true);
    insert(&rig, "library_item", &[item("m-1", 1, "D_media/m-1.mkv", true)]);
    call(&host, "sourcebook.note.set", json!({"item_id": "m-1", "text": "one", "expected_rev": 0}), Some(&op())).unwrap();
    host.shutdown(Duration::from_secs(2));
    let (again, report) = rig.host();
    assert!(report.saves_enabled, "{report:?}");
    assert_eq!((status(&again)["binding"].clone(), status(&again)["store_id"].clone()), (json!("bound"), json!(store_id)));
    assert_eq!(rig.sql("SELECT count() FROM sb_meta GROUP ALL;", json!({}))[0][0]["count"], 1, "one sb_meta:store");
    assert!(rig.traced("sourcebook_binding").iter().all(|t| t["binding"] == "bound"));

    // A WP-0359 copy (no store id) opened by a store with Sourcebook rows is adopted.
    let rig = Rig::memory("bind_adopt");
    let primary = primary_of(&rig);
    {
        let journal = Journal::open(JournalConfig::new(primary.clone(), rig.paths.base_dir.join("sourcebook").join("safety_copy_mirror"))).unwrap();
        let mut key = Map::new();
        key.insert("item_id".into(), json!("n-1"));
        journal.append(&[EntryDraft {
            kind: EntryKind::NoteText, key, field: "text".into(), rev: 1, after: json!("old"),
            save_id: "0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4".into(), op_id: None, actor: "operator".into(), actor_verified: true, at_ms: 1,
        }]).unwrap();
        assert_eq!(journal.bound_store_id(), None);
    }
    rig.write("UPSERT sb_note:`item.n-1` MERGE {target_kind: 'item', target_id: 'n-1', text: 'old', rev: 1, field_save: {text: '0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4'}} RETURN NONE;", json!({}));
    let (host, report) = rig.host();
    assert!(report.saves_enabled, "{report:?}");
    assert_eq!(status(&host)["binding"], "adopted");
    let journal = host.journal().unwrap();
    assert_eq!(journal.last().unwrap().seq, journal.last_checkpoint_seq(), "a checkpoint was appended at once");
    assert_eq!(last_checkpoint_store_id(&journal), status(&host)["store_id"].as_str().map(str::to_owned));
    assert_eq!(rig.traced("sourcebook_binding")[0]["adopted"], true);
}

#[test]
fn wp0364_foreign_skips_repair_and_append() {
    // Profile A writes a bound safety copy.
    let a = Rig::memory("foreign_a");
    let (host_a, _) = a.host();
    insert(&a, "library_item", &[item("m-1", 1, "D_media/m-1.mkv", true)]);
    for (rev, text) in ["one", "two"].iter().enumerate() {
        call(&host_a, "sourcebook.note.set", json!({"item_id": "m-1", "text": text, "expected_rev": rev}), Some(&op())).unwrap();
    }
    // A line without its commit: a bound start would void it; a foreign start must not.
    host_a.shutdown(Duration::from_secs(2));
    // Profile F's data-root setting points to a copy of A's data root; F's store is new.
    let f = Rig::memory("foreign_f");
    let copy_root = f.paths.base_dir.join("a_copy");
    copy_folder(&primary_of(&a), &copy_root.join("safety_copy"));
    std::fs::write(f.paths.config_dir().join("sourcebook_data_dir.txt"), format!("{}\n", copy_root.display())).unwrap();
    // F's mirror holds another chain (A's), so a new safety copy must use another mirror.
    let old_mirror = f.paths.base_dir.join("sourcebook").join("safety_copy_mirror");
    copy_folder(&primary_of(&a), &old_mirror);
    let before = folder_hashes(&copy_root.join("safety_copy"));
    let mirror_before = folder_hashes(&old_mirror);
    let (host, report) = f.host();
    assert!(!report.saves_enabled);
    assert_eq!(report.reason.as_deref(), Some("This safety copy belongs to another library. Start a new safety copy; then you can restore from the old folder."));
    assert!(!report.repair.finished && report.repair.lines_read == 0, "no repair: {report:?}");
    let s = status(&host);
    assert_eq!((s["binding"].clone(), s["saves_enabled"].clone()), (json!("foreign"), json!(false)));
    insert(&f, "library_item", &[item("m-1", 1, "D_media/m-1.mkv", true)]);
    let error = call(&host, "sourcebook.note.set", json!({"item_id": "m-1", "text": "x", "expected_rev": 0}), Some(&op())).unwrap_err();
    assert_eq!(error.code, ErrorCode::JournalUnavailable);
    assert!(error.message.starts_with("This safety copy belongs to another library."));
    // The foreign copy is still this profile's open copy: it is restored only after a new one starts.
    let own = call(&host, "sourcebook.restore.preview", json!({"source_dir": copy_root.join("safety_copy")}), None).unwrap_err();
    assert!(own.message.contains("own safety copy"), "{}", own.message);
    assert_eq!(call(&host, "sourcebook.restore.run", json!({"source_dir": copy_root.join("safety_copy")}), Some(&op())).unwrap_err().code, ErrorCode::InvalidInput);
    // Upkeep is refused while saves are off.
    assert_eq!(call(&host, "sourcebook.removed.check", json!({}), Some(&op())).unwrap_err().code, ErrorCode::JournalUnavailable);
    host.shutdown(Duration::from_secs(2));
    assert_eq!(folder_hashes(&copy_root.join("safety_copy")), before, "no repair, void, append or checkpoint in a foreign copy");

    // Start new safety copy: refused for a folder with any entry; an empty folder starts bound.
    let (host, _) = f.host();
    let full = f.paths.base_dir.join("not_empty");
    std::fs::create_dir_all(&full).unwrap();
    std::fs::write(full.join("x.txt"), b"x").unwrap();
    let refused = host.data_dir_start_new(&full.to_string_lossy(), false).unwrap_err();
    assert!(refused.message.contains("empty folder"), "{}", refused.message);
    let fresh = f.paths.base_dir.join("new_root");
    let started = host.data_dir_start_new(&fresh.to_string_lossy(), true).unwrap();
    assert_eq!((started.binding.as_str(), started.saves_enabled), ("bound", true));
    assert!(started.mirror_dir.ends_with("safety_copy_mirror_2"), "{}", started.mirror_dir);
    let journal = host.journal().unwrap();
    assert_eq!(journal.last().unwrap().seq, 1, "the new copy starts with its binding checkpoint");
    assert!(last_checkpoint_store_id(&journal).is_some());
    call(&host, "sourcebook.note.set", json!({"item_id": "m-1", "text": "new", "expected_rev": 0}), Some(&op())).unwrap();
    assert_eq!(folder_hashes(&copy_root.join("safety_copy")), before, "the old folder is left as it is");
    assert_eq!(folder_hashes(&old_mirror), mirror_before, "the old mirror is left as it is");
    // Now the old folder is a restore source: the note typed here is kept, never overwritten.
    let run = store_harness::run_to_end(&host, "sourcebook.restore.run", json!({"source_dir": copy_root.join("safety_copy")}), Some(&op()));
    assert_eq!(run["state"], "done", "{run}");
    assert_eq!((run["report"]["per_kind"]["note.text"]["kept"].clone(), run["report"]["mapped_by"]["item_id"].clone()), (json!(1), json!(1)), "{run}");
    // Once bound, start new is refused.
    assert!(host.data_dir_start_new(&f.paths.base_dir.join("third").to_string_lossy(), true).is_err());
    host.shutdown(Duration::from_secs(2));
    // The next start binds to the new copy and keeps its mirror.
    let (again, report) = f.host();
    assert!(report.saves_enabled, "{report:?}");
    assert_eq!(status(&again)["binding"], "bound");
    assert!(status(&again)["mirror_dir"].as_str().unwrap().ends_with("safety_copy_mirror_2"));
}
