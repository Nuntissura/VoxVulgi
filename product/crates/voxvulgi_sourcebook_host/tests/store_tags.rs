//! WP-0360 tags and albums on the pinned server: define (race, rename, fold), links and detach,
//! filters and paging over 1,050 tagged rows, item.get links, Check now with tags (A06, A07, A11,
//! A17, A21).

mod store_harness;

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::{json, Value};
use store_harness::{call, none_or_null, op, seed_items, tag_define, tags_set, walk_pages, Rig};
use voxvulgi_sourcebook_host::ErrorCode;

/// The save gate is process-wide: the race test fills its wait list on purpose, so the tests of
/// this file run one at a time.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|p| p.into_inner())
}

#[test]
fn wp0360_tag_define_race_one_tag() {
    let _serial = serial();
    let rig = Rig::memory("tag_race");
    let (host, _) = rig.host();
    let schema = rig.traced("sourcebook_schema");
    assert_eq!(schema[0]["tag_defined"], json!(["idx_sb_tag_name", "idx_sb_tag_item", "idx_sb_tag_pos"]));
    assert!(schema[0]["tag_index_ms"].is_u64());
    let indexes = rig.sql("INFO FOR TABLE library_item_tag;", json!({}))[0]["indexes"].clone();
    assert!(indexes.get("idx_sb_tag_item").is_some() && indexes.get("idx_sb_tag_pos").is_some(), "{indexes}");
    // Eight simultaneous creates of one name (any case, extra white space) make one tag. The save
    // gate lets 4 wait and answers BUSY beyond; a client retries a BUSY save.
    let names = ["Stage", "stage", "STAGE", "stage ", " Stage", "Stage", "stAge", "stage"];
    let answers: Vec<Value> = std::thread::scope(|scope| {
        let handles: Vec<_> = names.iter().map(|name| {
            let host = Arc::clone(&host);
            scope.spawn(move || loop {
                match call(&host, "sourcebook.tag.define", json!({"tag_id": null, "kind": "tag", "name": name, "expected_rev": 0}), Some(&op())) {
                    Err(error) if error.code == ErrorCode::Busy => std::thread::sleep(std::time::Duration::from_millis(250)),
                    other => break other.unwrap(),
                }
            })
        }).collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let ids: HashSet<&str> = answers.iter().map(|a| a["tag_id"].as_str().unwrap()).collect();
    assert_eq!(ids.len(), 1, "{answers:?}");
    assert_eq!(answers.iter().filter(|a| a["created"] == true).count(), 1, "{answers:?}");
    let tags = call(&host, "sourcebook.tags.list", json!({"kind": "tag"}), None).unwrap();
    assert_eq!(tags["tags"].as_array().unwrap().len(), 1);
    // Composed and decomposed é give one tag; a tag and an album may share a name.
    let composed = tag_define(&host, "tag", "caf\u{e9}");
    assert_eq!(tag_define(&host, "tag", "cafe\u{301}"), composed);
    let album = tag_define(&host, "album", "Stage");
    assert!(!ids.contains(album.as_str()));
    // Rename to a held fold is refused with the sentence; a stale rev is REV_CONFLICT.
    let stage = ids.into_iter().next().unwrap().to_owned();
    let error = call(&host, "sourcebook.tag.define", json!({"tag_id": composed, "name": "STAGE", "expected_rev": 1}), Some(&op())).unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidInput);
    assert!(error.message.contains("merge into it instead"), "{}", error.message);
    let renamed = call(&host, "sourcebook.tag.define", json!({"tag_id": stage, "name": "Stage left", "expected_rev": 1}), Some(&op())).unwrap();
    assert_eq!((renamed["name"].as_str(), renamed["rev"].as_u64(), renamed["created"].as_bool()), (Some("Stage left"), Some(2), Some(false)));
    let stale = call(&host, "sourcebook.tag.define", json!({"tag_id": stage, "name": "Stage right", "expected_rev": 1}), Some(&op())).unwrap_err();
    assert_eq!(stale.code, ErrorCode::RevConflict);
    // Names are refused plainly; journal lines tag.name and tag.state were written.
    for bad in ["", "   ", &"x".repeat(65), "a\u{7}b", "a\u{2028}b", "a\u{fffd}"] {
        assert!(call(&host, "sourcebook.tag.define", json!({"tag_id": null, "kind": "tag", "name": bad, "expected_rev": 0}), Some(&op())).is_err(), "{bad:?}");
    }
    let lines = host.journal().unwrap().lines_after(0, u64::MAX).unwrap();
    let kinds: Vec<&str> = lines.iter().map(|l| l.kind.as_str()).collect();
    assert!(kinds.contains(&"tag.name") && kinds.contains(&"tag.state"), "{kinds:?}");
    let verify = call(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "{verify}");
}

#[test]
fn wp0360_links_detach_keeps_row() {
    let _serial = serial();
    let rig = Rig::memory("tag_links");
    let (host, _) = rig.host();
    let ids = seed_items(&rig, "l", 210, true);
    let tag = tag_define(&host, "tag", "red gown");
    // 200 items in one save; the 201st chunk is refused by size.
    let first = call(&host, "sourcebook.tags.set", json!({"tag_id": tag, "item_ids": ids[..200], "linked": true}), Some(&op())).unwrap();
    assert_eq!(first["changed"].as_array().unwrap().len(), 200);
    assert_eq!(call(&host, "sourcebook.tags.set", json!({"tag_id": tag, "item_ids": ids, "linked": true}), Some(&op())).unwrap_err().code, ErrorCode::TooLarge);
    // The link record has exactly the decided fields.
    let row = &rig.sql("SELECT * FROM type::record('library_item_tag', $k);", json!({"k": format!("{tag}.{}", ids[0])}))[0][0];
    // (pos is NONE or NULL on a tag link, so it may be absent from the record.)
    let fields: HashSet<&str> = row.as_object().unwrap().keys().map(String::as_str).filter(|k| *k != "id" && *k != "pos").collect();
    let expected: HashSet<&str> = HashSet::from(["item_id", "tag_id", "sb_tag_id", "linked", "item_created_at_ms", "actor", "at_ms",
        "rev", "field_save", "last_op_id", "last_op_hash", "created_at_ms"]);
    assert_eq!(fields, expected, "{row}");
    assert!(none_or_null(&row["pos"]));
    assert_eq!((row["tag_id"].as_str(), row["linked"].as_bool()), (Some(tag.as_str()), Some(true)));
    // Untag detaches: the row stays with tag_id NONE or NULL and linked false; a replay saves nothing.
    let operation = op();
    let input = json!({"tag_id": tag, "item_ids": [ids[0]], "linked": false});
    call(&host, "sourcebook.tags.set", input.clone(), Some(&operation)).unwrap();
    let lines_before = host.journal().unwrap().last().unwrap().seq;
    call(&host, "sourcebook.tags.set", input, Some(&operation)).unwrap();
    assert_eq!(host.journal().unwrap().last().unwrap().seq, lines_before, "a replay writes no line");
    let row = &rig.sql("SELECT * FROM type::record('library_item_tag', $k);", json!({"k": format!("{tag}.{}", ids[0])}))[0][0];
    assert!(none_or_null(&row["tag_id"]) && row["linked"] == false && none_or_null(&row["pos"]), "{row}");
    assert_eq!(row["sb_tag_id"], tag.as_str());
    assert_eq!(store_harness::count(&rig, "library_item_tag"), 200, "nothing was deleted");
    // item.get lists linked tags only.
    let got = call(&host, "sourcebook.item.get", json!({"item_id": ids[1]}), None).unwrap();
    assert_eq!(got["links"], json!([{"tag_id": tag, "kind": "tag", "pos": null, "rev": 1}]));
    assert_eq!(call(&host, "sourcebook.item.get", json!({"item_id": ids[0]}), None).unwrap()["links"], json!([]));
    // The 65th tag on one item is refused.
    for i in 0..63 {
        let t = tag_define(&host, "tag", &format!("t{i}"));
        tags_set(&host, &t, &ids[1..2], true);
    }
    let t65 = tag_define(&host, "tag", "one too many");
    let error = call(&host, "sourcebook.tags.set", json!({"tag_id": t65, "item_ids": [ids[1]], "linked": true}), Some(&op())).unwrap_err();
    assert_eq!(error.code, ErrorCode::TooLarge, "{error:?}");
    let verify = call(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "{verify}");
}

#[test]
fn wp0360_filters_page_1050_rows() {
    let _serial = serial();
    let rig = Rig::memory("tag_filters");
    let (host, _) = rig.host();
    let pictures = seed_items(&rig, "p", 1_100, true);
    let videos = seed_items(&rig, "v", 60, false);
    let a = tag_define(&host, "tag", "a");
    let b = tag_define(&host, "tag", "b");
    let album = tag_define(&host, "album", "best");
    let tagged: Vec<String> = pictures[..1_000].iter().chain(&videos[..50]).cloned().collect();
    tags_set(&host, &a, &tagged, true);
    tags_set(&host, &b, &pictures[..300], true);
    call(&host, "sourcebook.item.hidden.set", json!({"item_ids": [pictures[7]], "hidden": true}), Some(&op())).unwrap();
    // Album: members in the order given (reversed here), appended at the end.
    let members: Vec<String> = pictures[..120].iter().rev().cloned().collect();
    tags_set(&host, &album, &members, true);
    // Tag view over 1,050 tagged rows (one hidden), page size 48: no gaps, no repeats.
    let all_a = walk_pages(&host, json!({"view": "all", "tag_ids": [a]}), 48);
    assert_eq!(all_a.len(), 1_049);
    assert_eq!(all_a.iter().collect::<HashSet<_>>().len(), 1_049);
    let expected: Vec<String> = tagged.iter().filter(|id| **id != pictures[7]).cloned().collect();
    assert_eq!(all_a.iter().collect::<HashSet<_>>(), expected.iter().collect::<HashSet<_>>());
    // Kind, two tags (all must match), Favourites, Hidden and the album compose.
    assert_eq!(walk_pages(&host, json!({"view": "pictures", "tag_ids": [a]}), 48).len(), 999);
    assert_eq!(walk_pages(&host, json!({"view": "videos", "tag_ids": [a]}), 48).len(), 50);
    assert_eq!(walk_pages(&host, json!({"view": "all", "tag_ids": [a, b]}), 48).len(), 299);
    let favourites: Vec<&String> = pictures[290..310].iter().collect();
    assert_eq!(walk_pages(&host, json!({"view": "favourites", "favourite_ids": favourites, "tag_ids": [b]}), 48).len(), 10);
    assert_eq!(walk_pages(&host, json!({"view": "hidden", "tag_ids": [a]}), 48), vec![pictures[7].clone()]);
    let in_album = walk_pages(&host, json!({"view": "all", "album_id": album}), 48);
    let expected_album: Vec<String> = members.iter().filter(|id| **id != pictures[7]).cloned().collect();
    assert_eq!(in_album, expected_album, "album order is the order the members were added");
    // tags.list counts linked available items (the hidden one too: it is available).
    let listed = call(&host, "sourcebook.tags.list", json!({"kind": null}), None).unwrap();
    let count = |id: &str| listed["tags"].as_array().unwrap().iter().find(|t| t["tag_id"] == id).unwrap()["count"].as_u64();
    assert_eq!((count(&a), count(&b), count(&album)), (Some(1_050), Some(300), Some(120)), "{listed}");
    // Count: exact for these sizes; tiles carry the tag marks.
    let counted = call(&host, "sourcebook.gallery.count", json!({"view": "all", "tag_ids": [a]}), None).unwrap();
    assert_eq!((counted["total"].as_u64(), counted["exact"].as_bool()), (Some(1_049), Some(true)));
    let page = call(&host, "sourcebook.gallery.page", json!({"view": "all", "tag_ids": [a, b], "limit": 5}), None).unwrap();
    let row = &page["rows"][0];
    assert_eq!(row["sb_tag_more"], 0);
    assert_eq!(row["sb_tag_ids"].as_array().unwrap().iter().filter_map(Value::as_str).collect::<HashSet<_>>(), HashSet::from([a.as_str(), b.as_str()]));
    assert!(rig.traced("sourcebook_gallery_page").iter().any(|t| t["filter"] == json!({"tags": 2, "album": false})));
    // An unknown or retired filter id shows nothing; more than 4 tags are refused.
    assert!(walk_pages(&host, json!({"view": "all", "tag_ids": [op()]}), 48).is_empty());
    let five: Vec<String> = (0..5).map(|_| op()).collect();
    assert_eq!(call(&host, "sourcebook.gallery.page", json!({"tag_ids": five}), None).unwrap_err().code, ErrorCode::InvalidInput);
    // An item that is no longer available leaves the tag's count (VV-0360-TD-037).
    rig.write("UPDATE type::record('library_item', $id) SET file_status = 'operator_deleted';", json!({"id": pictures[0]}));
    let listed = call(&host, "sourcebook.tags.list", json!({"kind": "tag"}), None).unwrap();
    let a_count = listed["tags"].as_array().unwrap().iter().find(|t| t["tag_id"] == a.as_str()).unwrap()["count"].as_u64();
    assert_eq!(a_count, Some(1_049));
}

#[test]
fn wp0360_verify_equal_with_tags() {
    let _serial = serial();
    let rig = Rig::memory("tag_verify");
    let (host, _) = rig.host();
    let ids = seed_items(&rig, "q", 40, true);
    let tag = tag_define(&host, "tag", "verify me");
    let album = tag_define(&host, "album", "ordered");
    tags_set(&host, &tag, &ids[..20], true);
    tags_set(&host, &tag, &ids[..5], false);
    tags_set(&host, &album, &ids[..10], true);
    let member = call(&host, "sourcebook.item.get", json!({"item_id": ids[3]}), None).unwrap();
    let rev = member["links"].as_array().unwrap().iter().find(|l| l["tag_id"] == album.as_str()).unwrap()["rev"].as_u64().unwrap();
    call(&host, "sourcebook.tag.move", json!({"tag_id": album, "item_id": ids[3], "to": "start", "expected_rev": rev}), Some(&op())).unwrap();
    let verify = call(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "{verify}");
    // Planted differences in a tag name, a link and a position are reported with kind and subject.
    rig.write("UPDATE type::record('tag', $t) SET name = 'planted';", json!({"t": tag}));
    rig.write("UPDATE type::record('library_item_tag', $k) SET linked = false;", json!({"k": format!("{tag}.{}", ids[10])}));
    rig.write("UPDATE type::record('library_item_tag', $k) SET pos = 'zz';", json!({"k": format!("{album}.{}", ids[4])}));
    let verify = call(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], false);
    let found: HashSet<(String, String)> = verify["mismatches"].as_array().unwrap().iter()
        .map(|m| (m["kind"].as_str().unwrap().to_owned(), m["subject"].as_str().unwrap().to_owned())).collect();
    for expected in [("tag.name", tag.clone()), ("tag.link", format!("{tag}.{}", ids[10])), ("tag.pos", format!("{album}.{}", ids[4]))] {
        assert!(found.contains(&(expected.0.to_owned(), expected.1.clone())), "{expected:?} in {found:?}");
    }
}
