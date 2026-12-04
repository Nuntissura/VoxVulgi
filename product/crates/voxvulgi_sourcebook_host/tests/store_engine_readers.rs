//! WP-0360 engine readers (A08, VV-0360-TD-033): the engine's selection snapshot (Sourcebook's
//! Find) and its hydration find items by an active tag's and an album's name with match reason
//! "tag", never through a detached link nor a deleted or merged tag; hydration of an item with a
//! detached link succeeds. No engine file changes; the rows are the ones Sourcebook writes.

mod store_harness;

use serde_json::{json, Value};
use store_harness::{call, op, run_to_end, seed_items, tag_define, tags_set, Rig};
use voxvulgi_engine::library::LibraryQueryOptions;

fn snapshot(rig: &Rig, query: &str) -> Vec<String> {
    let options = LibraryQueryOptions { query: Some(query.to_owned()), media_type: Some("all".into()), ..LibraryQueryOptions::default() };
    rig.store.desktop_library_selection_snapshot(&options).unwrap().item_ids
}

fn reason(rig: &Rig, id: &str, query: &str) -> Value {
    let rows = rig.store.desktop_library_query_rows(&[id.to_owned()], Some(query)).unwrap();
    serde_json::to_value(&rows[0]).unwrap()["search_match_reason"].clone()
}

#[test]
fn wp0360_engine_snapshot_finds_active_tag_names_only() {
    let rig = Rig::memory("engine_readers");
    let (host, _) = rig.host();
    let ids = seed_items(&rig, "e", 8, true);
    let gown = tag_define(&host, "tag", "Zebragown");
    let album = tag_define(&host, "album", "Quokkabest");
    let gone = tag_define(&host, "tag", "Wombatgone");
    let merged = tag_define(&host, "tag", "Okapimerged");
    let target = tag_define(&host, "tag", "Okapitarget");
    tags_set(&host, &gown, &ids[..3], true);
    tags_set(&host, &album, &ids[2..4], true);
    tags_set(&host, &gown, &ids[..1], false);
    tags_set(&host, &gone, &ids[4..5], true);
    tags_set(&host, &merged, &ids[5..6], true);
    assert_eq!(run_to_end(&host, "sourcebook.tag.retire", json!({"tag_id": gone, "into_tag_id": null}), Some(&op()))["state"], "done");
    assert_eq!(run_to_end(&host, "sourcebook.tag.retire", json!({"tag_id": merged, "into_tag_id": target}), Some(&op()))["state"], "done");
    // Active tag and album names find their linked items; the detached link does not.
    let mut found = snapshot(&rig, "zebragown");
    found.sort();
    assert_eq!(found, ids[1..3].to_vec());
    let mut found = snapshot(&rig, "quokka");
    found.sort();
    assert_eq!(found, ids[2..4].to_vec());
    assert_eq!(reason(&rig, &ids[1], "zebragown"), json!("tag"));
    assert_eq!(reason(&rig, &ids[3], "quokka"), json!("tag"));
    // A deleted tag's name and a merged tag's old name find nothing; the target finds the item.
    assert!(snapshot(&rig, "wombatgone").is_empty());
    assert!(snapshot(&rig, "okapimerged").is_empty());
    assert_eq!(snapshot(&rig, "okapitarget"), vec![ids[5].clone()]);
    // Sourcebook's Find is the same snapshot.
    let page = call(&host, "sourcebook.gallery.page", json!({"view": "all", "query": "zebragown"}), None).unwrap();
    let mut rows: Vec<&str> = page["rows"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
    rows.sort_unstable();
    assert_eq!(rows, [ids[1].as_str(), ids[2].as_str()]);
}

#[test]
fn wp0360_hydration_with_detached_link() {
    let rig = Rig::memory("engine_hydration");
    let (host, _) = rig.host();
    let ids = seed_items(&rig, "h", 2, true);
    let tag = tag_define(&host, "tag", "detached");
    tags_set(&host, &tag, &ids, true);
    tags_set(&host, &tag, &ids[..1], false);
    // Hydration with and without a query reads the detached row and still answers.
    for query in [None, Some("detached"), Some("title")] {
        let rows = rig.store.desktop_library_query_rows(&ids, query).unwrap();
        assert_eq!(rows.len(), 2, "{query:?}");
    }
    assert_eq!(reason(&rig, &ids[1], "detached"), json!("tag"));
    assert_ne!(reason(&rig, &ids[0], "detached"), json!("tag"));
    let full = call(&host, "sourcebook.gallery.rows", json!({"item_ids": ids, "query": "detached"}), None).unwrap();
    assert_eq!(full["rows"].as_array().unwrap().len(), 2);
    assert_eq!(full["rows"][1]["sb_tag_ids"], json!([tag]));
    assert_eq!(full["rows"][0]["sb_tag_ids"], json!([]));
}
