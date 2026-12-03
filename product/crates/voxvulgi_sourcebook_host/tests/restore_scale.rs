//! WP-0364 restore scale (A30, #[ignore]; MT-04 runs it): 10,000 library items and 20,000 facts
//! restore within 120 s on the pinned server, every chunk holding the save gate under 250 ms.

mod store_harness;

use std::time::Instant;

use serde_json::{json, Map, Value};
use store_harness::{insert, item, op, run_to_end, Rig};
use voxvulgi_journal::{Journal, JournalConfig};
use voxvulgi_kernel::{EntryDraft, EntryKind};

#[test]
#[ignore = "scale test; run by MT-04 with --ignored"]
fn wp0364_restore_scale_10000() {
    let rig = Rig::memory("restore_scale");
    let (host, _) = rig.host();
    let ids: Vec<String> = (0..10_000).map(|i| format!("s-{i:05}")).collect();
    let rows: Vec<Value> = ids.iter().enumerate().map(|(i, id)| item(id, i as i64, &format!("D_media/{id}.mkv"), true)).collect();
    insert(&rig, "library_item", &rows);
    // The source: a safety copy of another profile with a note and a hide per item.
    let source = rig.paths.base_dir.join("scale_source");
    let journal = Journal::open(JournalConfig::new(source.clone(), rig.paths.base_dir.join("scale_source_mirror"))).unwrap();
    let draft = |kind: EntryKind, id: &str, after: Value| {
        let mut key = Map::new();
        for (k, v) in [("item_id", json!(id)), ("media_path", json!(format!("D_media/{id}.mkv"))), ("service", Value::Null), ("media_id", Value::Null), ("hash", Value::Null)] {
            key.insert(k.into(), v);
        }
        EntryDraft { kind, key, field: kind.field().unwrap().into(), rev: 1, after, save_id: op(), op_id: Some(op()), actor: "operator".into(), actor_verified: true, at_ms: 1 }
    };
    for chunk in ids.chunks(100) {
        let drafts: Vec<EntryDraft> = chunk.iter().flat_map(|id| [draft(EntryKind::NoteText, id, json!(format!("note {id}"))), draft(EntryKind::ItemHidden, id, json!(true))]).collect();
        journal.append(&drafts).unwrap();
    }
    drop(journal);
    let started = Instant::now();
    let run = run_to_end(&host, "sourcebook.restore.run", json!({"source_dir": source}), Some(&op()));
    let elapsed = started.elapsed();
    assert_eq!(run["state"], "done", "{run}");
    assert_eq!(run["report"]["per_kind"]["note.text"]["restored"], 10_000);
    assert_eq!(run["report"]["per_kind"]["item.hidden_everywhere"]["restored"], 10_000);
    assert!(elapsed.as_secs() < 120, "restore took {elapsed:?}");
    let holds: Vec<u64> = rig.traced("sourcebook_save").iter().map(|t| t["hold_ms"].as_u64().unwrap()).collect();
    let max_hold = holds.iter().max().copied().unwrap_or(0);
    println!("wp0364_restore_scale_10000: elapsed_ms={} chunks={} max_hold_ms={}", elapsed.as_millis(), holds.len(), max_hold);
    assert!(max_hold < 250, "a chunk held the gate {max_hold} ms");
}
