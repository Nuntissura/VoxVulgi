//! WP-0360 startup repair for the tag kinds on the pinned server (A16, VV-0360-TD-012; the
//! WP-0364 D1 lesson): a restart after tagging, untagging, album moves, a rename, a merge and a
//! delete voids 0 lines and Check now stays equal; a tag.link line without its commit is voided;
//! a link row gone with its library item (the archive admin) keeps its lines.

mod store_harness;

use serde_json::{json, Map, Value};
use store_harness::{call, op, primary_of, run_to_end, seed_items, tag_define, tags_set, Rig};
use voxvulgi_journal::{Journal, JournalConfig};
use voxvulgi_kernel::{EntryDraft, EntryKind};

fn link_draft(item: &str, tag: &str, rev: u64, linked: bool, save: &str) -> EntryDraft {
    let mut key = Map::new();
    for (k, v) in [("item_id", json!(item)), ("media_path", Value::Null), ("service", Value::Null), ("media_id", Value::Null),
        ("hash", Value::Null), ("tag_id", json!(tag)), ("tag_kind", json!("tag"))] {
        key.insert(k.into(), v);
    }
    EntryDraft {
        kind: EntryKind::TagLink, key, field: "linked".into(), rev, after: json!(linked), save_id: save.into(),
        op_id: None, actor: "operator".into(), actor_verified: true, at_ms: 1_764_000_000_000,
    }
}

fn member_rev(host: &voxvulgi_sourcebook_host::Host, album: &str, item: &str) -> u64 {
    let got = call(host, "sourcebook.item.get", json!({"item_id": item}), None).unwrap();
    got["links"].as_array().unwrap().iter().find(|l| l["tag_id"] == album).unwrap()["rev"].as_u64().unwrap()
}

#[test]
fn wp0360_repair_after_restart_tags() {
    let rig = Rig::memory("repair_tags");
    let (host, _) = rig.host();
    let ids = seed_items(&rig, "k", 30, true);
    // Two tags on one item, untagging, album adds and moves, a rename, a merge and a delete.
    let red = tag_define(&host, "tag", "red");
    let blue = tag_define(&host, "tag", "blue");
    let gone = tag_define(&host, "tag", "gone");
    let album = tag_define(&host, "album", "trip");
    tags_set(&host, &red, &ids[..10], true);
    tags_set(&host, &blue, &ids[..10], true);
    tags_set(&host, &red, &ids[..3], false);
    tags_set(&host, &gone, &ids[20..25], true);
    tags_set(&host, &album, &ids[10..20], true);
    for (item, to) in [(&ids[15], json!("start")), (&ids[10], json!("end")), (&ids[12], json!({"after": ids[18]})), (&ids[19], json!({"before": ids[11]}))] {
        let rev = member_rev(&host, &album, item);
        call(&host, "sourcebook.tag.move", json!({"tag_id": album, "item_id": item, "to": to, "expected_rev": rev}), Some(&op())).unwrap();
    }
    // The moves read the album's neighbours on the server: the order is the one asked for.
    let order: Vec<String> = [15, 19, 11, 13, 14, 16, 17, 18, 12, 10].iter().map(|i| ids[*i].clone()).collect();
    assert_eq!(store_harness::walk_pages(&host, json!({"view": "all", "album_id": album}), 4), order);
    call(&host, "sourcebook.tag.define", json!({"tag_id": blue, "name": "navy", "expected_rev": 1}), Some(&op())).unwrap();
    assert_eq!(run_to_end(&host, "sourcebook.tag.retire", json!({"tag_id": blue, "into_tag_id": red}), Some(&op()))["state"], "done");
    assert_eq!(run_to_end(&host, "sourcebook.tag.retire", json!({"tag_id": gone, "into_tag_id": null}), Some(&op()))["state"], "done");
    let before = call(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(before["equal"], true, "{before}");
    drop(host);
    // Restart: every journaled field is read back, nothing is voided.
    let (host, report) = rig.host();
    assert!(report.repair.finished, "{report:?}");
    assert_eq!((report.repair.voided, report.repair.repaired), (0, 0), "{report:?}");
    let after = call(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(after["equal"], true, "{after}");
    assert_eq!(after["folded_fields"], before["folded_fields"]);
    drop(host);
    // A crash: a tag.link line appended without its commit is voided at the next start; the
    // committed links of an item the archive admin deleted (item and link rows) keep their lines.
    rig.write("DELETE type::record('library_item', $id); DELETE library_item_tag WHERE item_id = $id;", json!({"id": ids[5]}));
    {
        let journal = Journal::open(JournalConfig::new(primary_of(&rig), rig.paths.base_dir.join("sourcebook").join("safety_copy_mirror"))).unwrap();
        journal.append(&[link_draft(&ids[28], &red, 0, true, "0000000a-0000-4000-8000-000000000000")]).unwrap();
    }
    let (host, report) = rig.host();
    assert_eq!(report.repair.voided, 1, "only the uncommitted line: {report:?}");
    assert_eq!(report.repair.repaired, 0, "{report:?}");
    let (_again, report) = rig.host();
    assert_eq!((report.repair.voided, report.repair.repaired), (0, 0));
    drop(host);
}
