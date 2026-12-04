//! WP-0360 bulk runs, Undo and retire on the pinned server (A13, A14, A15): a view walked
//! server-side to its end (refused above 20,000 before any write), a selection, chunks of 200 with
//! the save gate held under 250 ms, cancel, BUSY, album order, Undo that keeps later edits, delete
//! and merge with Undo, and Undo after a restart.

mod store_harness;

use std::collections::HashSet;

use serde_json::{json, Value};
use store_harness::{album_keys, call, count, crowded_below, insert, op, run_to_end, seed_items, tag_define, tags_set, walk_pages, Rig};
use voxvulgi_sourcebook_host::ErrorCode;

fn linked(rig: &Rig, tag: &str) -> HashSet<String> {
    let rows = rig.sql("SELECT VALUE item_id FROM library_item_tag WHERE tag_id = $t AND linked = true;", json!({"t": tag}));
    rows[0].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_owned()).collect()
}

fn bulk(host: &voxvulgi_sourcebook_host::Host, action: &str, tag: &str, target: Value) -> Value {
    run_to_end(host, "sourcebook.bulk.apply", json!({"action": action, "tag_id": tag, "target": target}), Some(&op()))
}

#[test]
fn wp0360_bulk_view_and_selection() {
    let rig = Rig::memory("bulk_view");
    let (host, _) = rig.host();
    let pictures = seed_items(&rig, "b", 1_050, true);
    let videos = seed_items(&rig, "w", 30, false);
    call(&host, "sourcebook.item.hidden.set", json!({"item_ids": [pictures[9]], "hidden": true}), Some(&op())).unwrap();
    let tag = tag_define(&host, "tag", "everything");
    // The Pictures view, walked server-side to its end (not one page), in chunks of 200.
    let done = bulk(&host, "link", &tag, json!({"view": {"view": "pictures"}}));
    assert_eq!(done["state"], "done", "{done}");
    let report = &done["report"];
    assert_eq!((report["items"].as_u64(), report["changed"].as_u64(), report["chunks"].as_u64()), (Some(1_049), Some(1_049), Some(6)), "{report}");
    assert_eq!(done["undo"], "available");
    let expected: HashSet<String> = pictures.iter().filter(|id| **id != pictures[9]).cloned().collect();
    assert_eq!(linked(&rig, &tag), expected);
    assert!(rig.traced("sourcebook_save").iter().filter(|t| t["command"].as_str().is_some_and(|c| c.contains("bulk") || c.contains("tags")))
        .all(|t| t["hold_ms"].as_u64().unwrap() < 250), "every chunk holds the gate under 250 ms");
    assert!(rig.traced("sourcebook_bulk").iter().any(|t| t["items"] == 1_049 && t.get("chunks").is_some()));
    // D4: the bulk row carries the real longest hold of the run's chunk saves.
    let longest = rig.traced("sourcebook_save").iter().filter_map(|t| t["hold_ms"].as_u64()).max().unwrap();
    assert!(rig.traced("sourcebook_bulk").iter().all(|t| t["max_hold_ms"].as_u64().is_some_and(|ms| ms <= longest)), "{:?}", rig.traced("sourcebook_bulk"));
    // A rerun changes nothing and counts already.
    let again = bulk(&host, "link", &tag, json!({"view": {"view": "pictures"}}));
    assert_eq!((again["report"]["changed"].as_u64(), again["report"]["already"].as_u64()), (Some(0), Some(1_049)));
    // A selection into an album keeps the target order (the order the ids were picked).
    let album = tag_define(&host, "album", "story");
    let picked: Vec<String> = videos.iter().rev().chain(pictures[100..110].iter()).cloned().collect();
    let done = bulk(&host, "link", &album, json!({"item_ids": picked}));
    assert_eq!(done["report"]["changed"], 40);
    assert_eq!(walk_pages(&host, json!({"view": "all", "album_id": album}), 7), picked);
    // A second exclusive run while one runs answers BUSY with the running run's id.
    let first = op();
    call(&host, "sourcebook.bulk.apply", json!({"action": "unlink", "tag_id": tag, "target": {"view": {"view": "all"}}}), Some(&first)).unwrap();
    let busy = call(&host, "sourcebook.bulk.apply", json!({"action": "link", "tag_id": album, "target": {"item_ids": [pictures[0]]}}), Some(&op())).unwrap_err();
    assert_eq!(busy.code, ErrorCode::Busy);
    assert!(busy.message.contains(&first), "{}", busy.message);
    // Cancel after the first written chunk ends the run within 1,000 ms after its current chunk;
    // written chunks stay.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while linked(&rig, &tag).len() == 1_049 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let asked = std::time::Instant::now();
    call(&host, "sourcebook.run.cancel", json!({"run_id": first}), None).unwrap();
    let cancelled = run_to_end(&host, "sourcebook.run.status", json!({"run_id": first}), None);
    assert!(asked.elapsed() < std::time::Duration::from_millis(1_500), "{:?}", asked.elapsed());
    assert_eq!(cancelled["state"], "cancelled", "{cancelled}");
    let left = linked(&rig, &tag).len();
    assert!(left > 0 && left < 1_049, "written chunks stay unlinked, the rest stays linked ({left} still linked)");
    let verify = call(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "{verify}");
}

#[test]
fn wp0360_bulk_view_over_20000_refused_before_write() {
    let rig = Rig::memory("bulk_over");
    let (host, _) = rig.host();
    let ids = seed_items(&rig, "o", 20_001, true);
    let tag = tag_define(&host, "tag", "too many");
    let lines = host.journal().unwrap().last().unwrap().seq;
    let refused = bulk(&host, "link", &tag, json!({"view": {"view": "pictures"}}));
    assert_ne!(refused["state"], "done", "{refused}");
    assert!(refused.to_string().contains("more than 20,000"), "{refused}");
    assert_eq!(count(&rig, "library_item_tag"), 0, "nothing written");
    assert_eq!(host.journal().unwrap().last().unwrap().seq, lines, "no journal line");
    // A selection over 2,000 ids is refused too.
    let error = call(&host, "sourcebook.bulk.apply", json!({"action": "link", "tag_id": tag, "target": {"item_ids": ids[..2_001]}}), Some(&op()));
    let refused_selection = match error {
        Err(error) => error.code == ErrorCode::TooLarge || error.code == ErrorCode::InvalidInput,
        Ok(started) => run_to_end(&host, "sourcebook.run.status", json!({"run_id": started["run_id"]}), None)["state"] != "done",
    };
    assert!(refused_selection);
    // A tag with more than 20,000 links is refused by retire (links written as Sourcebook rows).
    let rows: Vec<Value> = ids.iter().map(|id| json!({
        "id": format!("{tag}.{id}"), "item_id": id, "tag_id": tag, "sb_tag_id": tag, "linked": true, "pos": null,
        "item_created_at_ms": 1, "actor": "operator", "at_ms": 1, "rev": 1, "field_save": {}, "created_at_ms": 1,
    })).collect();
    insert(&rig, "library_item_tag", &rows);
    let retire = run_to_end(&host, "sourcebook.tag.retire", json!({"tag_id": tag, "into_tag_id": null}), Some(&op()));
    assert_ne!(retire["state"], "done", "{retire}");
    assert_eq!(linked(&rig, &tag).len(), 20_001, "nothing detached");
}

#[test]
fn wp0360_bulk_undo_still_after() {
    let rig = Rig::memory("bulk_undo");
    let (host, _) = rig.host();
    let ids = seed_items(&rig, "u", 300, true);
    let tag = tag_define(&host, "tag", "undo me");
    let run = op();
    let done = run_to_end(&host, "sourcebook.bulk.apply", json!({"action": "link", "tag_id": tag, "target": {"item_ids": ids}}), Some(&run));
    assert_eq!(done["report"]["changed"], 300);
    // A later edit: 5 items untagged by hand; Undo leaves them (changed since) and undoes the rest.
    tags_set(&host, &tag, &ids[..5], false);
    let undone = run_to_end(&host, "sourcebook.bulk.undo", json!({"run_id": run}), Some(&op()));
    assert_eq!(undone["state"], "done", "{undone}");
    assert_eq!(undone["report"]["changed"], 295, "{undone}");
    assert_eq!((undone["report"]["changed_since"].as_u64(), undone["report"]["already"].as_u64()), (Some(5), Some(5)), "changed since counted: {undone}");
    assert!(linked(&rig, &tag).is_empty());
    let verify = call(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "{verify}");
    // D6: a run that wrote nothing (every item already had the tag) has nothing to undo.
    tags_set(&host, &tag, &ids[..10], true);
    let none = op();
    let done = run_to_end(&host, "sourcebook.bulk.apply", json!({"action": "link", "tag_id": tag, "target": {"item_ids": ids[..10]}}), Some(&none));
    assert_eq!(done["report"]["changed"], 0, "{done}");
    let error = call(&host, "sourcebook.bulk.undo", json!({"run_id": none}), Some(&op())).unwrap_err();
    assert_eq!((error.code, error.message.as_str()), (ErrorCode::NotFound, "Nothing to undo: that run changed nothing."));
    // A run cancelled at once: either nothing was written (nothing to undo) or its chunks undo.
    let cancelled = op();
    call(&host, "sourcebook.bulk.apply", json!({"action": "link", "tag_id": tag, "target": {"item_ids": ids}}), Some(&cancelled)).unwrap();
    call(&host, "sourcebook.run.cancel", json!({"run_id": cancelled}), None).unwrap();
    let ended = run_to_end(&host, "sourcebook.run.status", json!({"run_id": cancelled}), None);
    match call(&host, "sourcebook.bulk.undo", json!({"run_id": cancelled}), Some(&op())) {
        Err(error) => assert_eq!(error.message, "Nothing to undo: that run changed nothing.", "{ended}"),
        Ok(started) => assert_eq!(run_to_end(&host, "sourcebook.run.status", json!({"run_id": started["run_id"]}), None)["state"], "done"),
    }
    // Undo lives in this session: after a restart the run is unknown.
    drop(host);
    let (host, _) = rig.host();
    let error = call(&host, "sourcebook.bulk.undo", json!({"run_id": run}), Some(&op())).unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    assert_eq!(error.message, "Undo is not available after a restart");
    assert_eq!(call(&host, "sourcebook.bulk.undo", json!({"run_id": none}), Some(&op())).unwrap_err().message, "Undo is not available after a restart");
}

#[test]
fn wp0360_retire_delete_merge_undo() {
    let rig = Rig::memory("retire");
    let (host, _) = rig.host();
    let ids = seed_items(&rig, "r", 140, true);
    let a = tag_define(&host, "tag", "alpha");
    let b = tag_define(&host, "tag", "beta");
    tags_set(&host, &a, &ids[..100], true);
    tags_set(&host, &b, &ids[90..120], true);
    // Merge alpha into beta: no duplicate where an item had both; alpha leaves every list.
    let merge = op();
    let done = run_to_end(&host, "sourcebook.tag.retire", json!({"tag_id": a, "into_tag_id": b}), Some(&merge));
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(linked(&rig, &b).len(), 120);
    assert!(linked(&rig, &a).is_empty());
    let state = &rig.sql("SELECT VALUE sb_state FROM type::record('tag', $t);", json!({"t": a}))[0][0];
    assert_eq!(state, "merged", "{state}");
    let listed = call(&host, "sourcebook.tags.list", json!({"kind": "tag"}), None).unwrap();
    assert!(listed["tags"].as_array().unwrap().iter().all(|t| t["tag_id"] != a.as_str()));
    assert!(walk_pages(&host, json!({"view": "all", "tag_ids": [a]}), 48).is_empty());
    // Undo brings alpha back with its links and beta back to its own.
    let undone = run_to_end(&host, "sourcebook.bulk.undo", json!({"run_id": merge}), Some(&op()));
    assert_eq!(undone["state"], "done", "{undone}");
    assert_eq!(linked(&rig, &a).len(), 100);
    assert_eq!(linked(&rig, &b).len(), 30);
    assert_eq!(rig.sql("SELECT VALUE sb_state FROM type::record('tag', $t);", json!({"t": a}))[0][0], "active");
    // Delete beta: every link detached, then deleted; Undo brings it back.
    let delete = op();
    assert_eq!(run_to_end(&host, "sourcebook.tag.retire", json!({"tag_id": b, "into_tag_id": null}), Some(&delete))["state"], "done");
    assert!(linked(&rig, &b).is_empty());
    assert_eq!(rig.sql("SELECT VALUE sb_state FROM type::record('tag', $t);", json!({"t": b}))[0][0], "deleted");
    assert_eq!(count(&rig, "library_item_tag"), 220, "rows stay (100 alpha, 30 beta, 90 made by the merge)");
    run_to_end(&host, "sourcebook.bulk.undo", json!({"run_id": delete}), Some(&op()));
    assert_eq!(linked(&rig, &b).len(), 30);
    // Albums merge appended after the target's members in the source's order; across kinds refused.
    let one = tag_define(&host, "album", "one");
    let two = tag_define(&host, "album", "two");
    tags_set(&host, &one, &ids[120..125], true);
    tags_set(&host, &two, &ids[130..133], true);
    assert_eq!(run_to_end(&host, "sourcebook.tag.retire", json!({"tag_id": one, "into_tag_id": two}), Some(&op()))["state"], "done");
    let order = walk_pages(&host, json!({"view": "all", "album_id": two}), 48);
    let expected: Vec<String> = ids[130..133].iter().chain(&ids[120..125]).cloned().collect();
    assert_eq!(order, expected);
    let across = call(&host, "sourcebook.tag.retire", json!({"tag_id": a, "into_tag_id": two}), Some(&op())).unwrap_err();
    assert_eq!(across.code, ErrorCode::InvalidInput);
    let verify = call(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "{verify}");
}

/// D10 (D-2026-12-04-wp0360-d10-respace-place): a bulk undo writes an album position back onto a
/// key another member took meanwhile, and the fresh key would pass 48 bytes: the undo run
/// respaces the album inline and places the member before that member's new key, so the source
/// members come back in their order.
#[test]
fn wp0360_d10_bulk_undo_with_respace_restores_order() {
    let rig = Rig::memory("d10_bulk_undo");
    let (host, _) = rig.host();
    let ids = seed_items(&rig, "d", 5, true);
    let album = tag_define(&host, "album", "crowded");
    let (p, x, e, q) = (&ids[0], &ids[1], &ids[2], &ids[3]);
    let set = |item: &String, key: &str| call(&host, "sourcebook.tags.set", json!({"tag_id": album, "item_ids": [item], "linked": true, "place": {"pos": key}}), Some(&op())).unwrap();
    let lo = crowded_below("a1");
    set(p, &lo);
    set(x, "a1");
    set(e, "a2");
    let source = walk_pages(&host, json!({"view": "all", "album_id": album}), 10);
    assert_eq!(source, [p.clone(), x.clone(), e.clone()]);
    // A bulk run takes X out of the album; Q then takes X's key a1.
    let run = op();
    let done = run_to_end(&host, "sourcebook.bulk.apply", json!({"action": "unlink", "tag_id": album, "target": {"item_ids": [x]}}), Some(&run));
    assert_eq!(done["report"]["changed"], 1, "{done}");
    set(q, "a1");
    // Undo the bulk run: X's a1 is Q's and nothing fits between P and Q within 48 bytes.
    let undone = run_to_end(&host, "sourcebook.bulk.undo", json!({"run_id": run}), Some(&op()));
    assert_eq!(undone["state"], "done", "{undone}");
    let order = walk_pages(&host, json!({"view": "all", "album_id": album}), 10);
    assert_eq!(order, [p.clone(), x.clone(), q.clone(), e.clone()], "the source members in their order, X before Q");
    let keys = album_keys(&rig, &album);
    assert_eq!(keys.iter().map(|(k, _)| k).collect::<std::collections::HashSet<_>>().len(), keys.len(), "{keys:?}");
    assert!(keys.iter().all(|(k, _)| *k != lo), "the undo run respaced the album: {keys:?}");
    let verify = call(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "{verify}");
}
