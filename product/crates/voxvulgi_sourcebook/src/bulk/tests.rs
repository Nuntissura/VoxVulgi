use super::*;
use crate::test_support::{t, FakeHost, FakeStore};

fn library(store: &FakeStore, n: usize) -> Vec<String> {
    (0..n).map(|i| {
        let id = format!("i{i:05}");
        store.lib(&id, 1_000 + i as i64, &format!("m/{id}.jpg"));
        id
    }).collect()
}

fn bulk(action: Action, tag: &str, ids: &[String]) -> BulkInput {
    BulkInput { action, tag_id: tag.to_owned(), subject_id: None, target: BulkTarget::Items { item_ids: ids.to_vec() } }
}

fn quiet(_: Progress) {}

#[test]
fn wp0360_bulk_chunks_200_and_bytes() {
    let store = FakeStore::default();
    let ids = library(&store, 450);
    store.tag(&t(1), "tag", "red gown");
    store.link(&t(1), &ids[3], true, None, 1_003, 5);
    let host = FakeHost::new(&store);
    let started = std::time::Instant::now();
    let (report, changes) = run_bulk(&store, &host, &bulk(Action::Link, &t(1), &ids), &quiet, &CancelFlag::new()).unwrap();
    assert_eq!((report.items, report.changed, report.already, report.chunks, report.cancelled), (450, 449, 1, 3, false));
    assert_eq!(report.undo, "available");
    let saves = host.saves();
    assert_eq!(saves.len(), 3);
    assert!(saves.iter().all(|s| s.lines <= 200 && s.bytes <= 262_144 && s.command == BULK_COMMAND), "{saves:?}");
    assert!(saves.iter().flat_map(|s| &s.kinds).all(|k| *k == "tag.link"), "a tag has no positions");
    assert!(started.elapsed() >= CHUNK_PAUSE * 2, "50 ms between chunks");
    assert_eq!(changes.len(), 449);
    assert!(changes.iter().all(|c| c.field == "linked" && c.before == json!(false) && c.after == json!(true)));
    assert_eq!(store.linked(&t(1)).len(), 450);
    // Unlink detaches: the rows stay with linked false and tag_id null.
    let (report, _) = run_bulk(&store, &host, &bulk(Action::Unlink, &t(1), &ids[..10]), &quiet, &CancelFlag::new()).unwrap();
    assert_eq!(report.changed, 10);
    let tables = store.tables();
    let row = &tables.links[&format!("{}.{}", t(1), ids[0])];
    assert_eq!((row["linked"].clone(), row["tag_id"].clone()), (json!(false), Value::Null));
    assert_eq!(tables.links.len(), 450, "nothing deleted");
}

#[test]
fn wp0360_bulk_cancel_between_chunks() {
    let store = FakeStore::default();
    let ids = library(&store, 450);
    store.tag(&t(1), "tag", "stage");
    let host = FakeHost::new(&store);
    let cancel = CancelFlag::new();
    *host.cancel_after.lock().unwrap() = Some((1, cancel.clone()));
    let (report, changes) = run_bulk(&store, &host, &bulk(Action::Link, &t(1), &ids), &quiet, &cancel).unwrap();
    assert!(report.cancelled);
    assert_eq!((host.saves().len(), report.changed, changes.len()), (1, 200, 200), "the written chunk stays");
    assert_eq!(store.linked(&t(1)).len(), 200);
    // A rerun links the rest and counts the first chunk as already there.
    let (again, _) = run_bulk(&store, &host, &bulk(Action::Link, &t(1), &ids), &quiet, &CancelFlag::new()).unwrap();
    assert_eq!((again.changed, again.already), (250, 200));
}

#[test]
fn wp0360_bulk_view_over_cap_refused_before_write() {
    let store = FakeStore::default();
    library(&store, 3);
    store.tag(&t(1), "tag", "stage");
    let host = FakeHost::new(&store);
    *host.view.lock().unwrap() = Some(ViewIds { ids: (0..MAX_VIEW_ITEMS + 1).map(|i| format!("v{i}")).collect(), over_cap: true });
    let input = BulkInput { action: Action::Link, tag_id: t(1), subject_id: None, target: BulkTarget::View { view: json!({"view": "all"}) } };
    let error = run_bulk(&store, &host, &input, &quiet, &CancelFlag::new()).unwrap_err();
    assert_eq!(error.code, ErrorCode::TooLarge);
    assert!(error.message.contains("more than 20,000 items"), "{}", error.message);
    assert!(host.saves().is_empty() && store.tables().links.is_empty());
    // A view within the cap is linked through the host's walk.
    *host.view.lock().unwrap() = Some(ViewIds { ids: vec!["i00000".into(), "i00002".into()], over_cap: false });
    let (report, _) = run_bulk(&store, &host, &input, &quiet, &CancelFlag::new()).unwrap();
    assert_eq!((report.items, report.changed), (2, 2));
    // A selection is 1 to 2,000 ids.
    let many: Vec<String> = (0..MAX_SELECTION + 1).map(|i| format!("x{i}")).collect();
    assert_eq!(run_bulk(&store, &host, &bulk(Action::Link, &t(1), &many), &quiet, &CancelFlag::new()).unwrap_err().code, ErrorCode::InvalidInput);
}

#[test]
fn wp0360_bulk_album_keeps_target_order() {
    let store = FakeStore::default();
    let ids = library(&store, 5);
    store.tag(&t(2), "album", "best");
    store.link(&t(2), &ids[4], true, Some("a0"), 1_004, 1);
    let host = FakeHost::new(&store);
    let picked = vec![ids[2].clone(), ids[0].clone(), ids[3].clone()];
    let (report, changes) = run_bulk(&store, &host, &bulk(Action::Link, &t(2), &picked), &quiet, &CancelFlag::new()).unwrap();
    assert_eq!(report.changed, 3);
    assert_eq!(store.album(&t(2)), [ids[4].clone(), ids[2].clone(), ids[0].clone(), ids[3].clone()], "appended in the given order");
    assert_eq!(changes.iter().filter(|c| c.field == "tag_pos").count(), 3);
    assert!(host.saves()[0].kinds.contains(&"tag.pos"));
    // A tag of kind tag: the 65th tag of an item is left out and counted.
    for n in 0..64 {
        store.tag(&t(100 + n), "tag", &format!("tag {n}"));
        store.link(&t(100 + n), &ids[1], true, None, 1_001, n as i64);
    }
    store.tag(&t(3), "tag", "one more");
    let (report, _) = run_bulk(&store, &host, &bulk(Action::Link, &t(3), &[ids[1].clone(), ids[0].clone()]), &quiet, &CancelFlag::new()).unwrap();
    assert_eq!((report.changed, report.refused_over_limit), (1, 1));
}

#[test]
fn wp0360_undo_only_where_still_after() {
    let store = FakeStore::default();
    let ids = library(&store, 6);
    store.tag(&t(1), "tag", "stage");
    store.tag(&t(2), "album", "trip");
    store.link(&t(2), &ids[5], true, Some("a0"), 1_005, 1);
    let host = FakeHost::new(&store);
    let (_, tag_changes) = run_bulk(&store, &host, &bulk(Action::Link, &t(1), &ids[..4]), &quiet, &CancelFlag::new()).unwrap();
    let (_, album_changes) = run_bulk(&store, &host, &bulk(Action::Link, &t(2), &ids[..2]), &quiet, &CancelFlag::new()).unwrap();
    // A later edit: item 0 untagged by hand after the run.
    run_bulk(&store, &host, &bulk(Action::Unlink, &t(1), &ids[..1]), &quiet, &CancelFlag::new()).unwrap();
    let report = run_undo(&store, &host, &tag_changes, &quiet, &CancelFlag::new()).unwrap();
    assert_eq!((report.changed, report.changed_since), (3, 1));
    assert!(store.linked(&t(1)).is_empty());
    // Album undo removes the two members and leaves the earlier one.
    let report = run_undo(&store, &host, &album_changes, &quiet, &CancelFlag::new()).unwrap();
    assert_eq!(report.changed, 2);
    assert_eq!(store.album(&t(2)), [ids[5].clone()]);
    // Undo of an unlink brings back the exact key.
    let (_, unlink) = run_bulk(&store, &host, &bulk(Action::Unlink, &t(2), &ids[5..6]), &quiet, &CancelFlag::new()).unwrap();
    run_undo(&store, &host, &unlink, &quiet, &CancelFlag::new()).unwrap();
    assert_eq!(store.tables().links[&format!("{}.{}", t(2), ids[5])]["pos"], json!("a0"));
}

#[test]
fn wp0360_retire_delete_and_merge_changes() {
    let store = FakeStore::default();
    let ids = library(&store, 5);
    store.tag(&t(1), "tag", "stage");
    store.tag(&t(2), "tag", "on stage");
    store.tag(&t(3), "album", "best");
    for id in &ids[..3] {
        store.link(&t(1), id, true, None, 1, 1);
    }
    store.link(&t(2), &ids[0], true, None, 1, 1);
    let host = FakeHost::new(&store);
    // Merge across kinds is refused.
    assert_eq!(run_retire(&store, &host, &t(1), Some(&t(3)), &quiet, &CancelFlag::new()).unwrap_err().code, ErrorCode::InvalidInput);
    let (report, changes) = run_retire(&store, &host, &t(1), Some(&t(2)), &quiet, &CancelFlag::new()).unwrap();
    assert_eq!((report.action.as_str(), report.items, report.cancelled), ("merge", 3, false));
    let mut merged = store.linked(&t(2));
    merged.sort();
    assert_eq!(merged, ids[..3].to_vec(), "no duplicate where the item already had the target");
    assert!(store.linked(&t(1)).is_empty());
    let tag = store.tables().tag[&t(1)].clone();
    assert_eq!((tag["sb_state"].clone(), tag["merged_into"].clone()), (json!("merged"), json!(t(2))));
    assert_eq!(changes.last().unwrap().field, "tag_state");
    // Undo brings it all back.
    run_undo(&store, &host, &changes, &quiet, &CancelFlag::new()).unwrap();
    assert_eq!(store.tables().tag[&t(1)]["sb_state"], json!("active"));
    assert_eq!(store.linked(&t(1)).len(), 3);
    assert_eq!(store.linked(&t(2)), [ids[0].clone()]);
    // Delete detaches every link, then marks the tag deleted.
    let (report, _) = run_retire(&store, &host, &t(2), None, &quiet, &CancelFlag::new()).unwrap();
    assert_eq!((report.action.as_str(), report.changed), ("delete", 1));
    assert!(store.linked(&t(2)).is_empty());
    assert_eq!(store.tables().tag[&t(2)]["sb_state"], json!("deleted"));
    assert_eq!(run_retire(&store, &host, &t(2), None, &quiet, &CancelFlag::new()).unwrap_err().code, ErrorCode::InvalidInput, "already retired");
}

#[test]
fn wp0360_respace_keeps_order() {
    let store = FakeStore::default();
    let ids = library(&store, 450);
    store.tag(&t(2), "album", "long");
    // Long keys in a shuffled insertion order; the album order is by key.
    for (n, id) in ids.iter().enumerate() {
        store.link(&t(2), id, true, Some(&format!("a0{}{:04}1", "V".repeat(40), 449 - n)), 1, 1);
    }
    let before = store.album(&t(2));
    let host = FakeHost::new(&store);
    let cancel = CancelFlag::new();
    *host.cancel_after.lock().unwrap() = Some((1, cancel.clone()));
    let (report, _) = run_respace(&store, &host, &t(2), &quiet, &cancel).unwrap();
    assert!(report.cancelled);
    assert_eq!(store.album(&t(2)), before, "a cancelled respace keeps the order");
    let (report, changes) = run_respace(&store, &host, &t(2), &quiet, &CancelFlag::new()).unwrap();
    assert_eq!(store.album(&t(2)), before);
    assert!(report.changed > 0 && changes.iter().all(|c| c.field == "tag_pos"));
    let tables = store.tables();
    assert!(tables.links.values().all(|r| r["pos"].as_str().unwrap().len() <= 8), "short keys again");
}
