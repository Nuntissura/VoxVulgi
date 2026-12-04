//! WP-0361 gallery filters on the pinned server (A16, A26): the Subject filter pages 1,050 book rows
//! with equal book dates without gaps or repeats and composes with the kind buttons, a tag filter
//! and Hidden; "Everything from this source" equals the source's downloaded member items; the count
//! is exact; tiles carry sb_who; Facial with a Subject or source filter holds exactly the view's
//! pictures.

mod archiver_fixture;
mod store_harness;

use std::collections::BTreeSet;

use archiver_fixture::*;
use serde_json::json;
use store_harness::{tag_define, tags_set, walk_pages, Rig};

#[test]
fn wp0361_subject_filter_paging_1050() {
    let _serial = serial();
    let rig = Rig::memory("book_paging");
    let (host, _) = rig.host();
    // 1,050 undated members downloaded at the same instant: every book row has the same
    // book_when_ms, so only the item id orders them (the WP-0360 D9 lesson).
    let list = member_list("bp", 1_050, |i| format!("clip {i}"), |_| None, &[]);
    let ids = downloaded(&list);
    let same: Vec<serde_json::Value> = ids.iter().map(|id| json!({"id": id})).collect();
    library(rig.port(), &ids, T0);
    rig.write("FOR $r IN $rows { UPDATE type::record('library_item', $r.id) SET created_at_ms = $t RETURN NONE; };", json!({"rows": same, "t": T0}));
    let channel = Sub::new("youtube", "https://www.youtube.com/@paging_channel/videos", "Paging channel");
    subscription(rig.port(), &channel);
    members(rig.port(), &channel, &list);
    let person = subject(&host, "person", &[("Pager", true)]);
    let (service, profile) = source_of(&host, &channel.id);
    link(&host, &person, &[(&service, &profile)], true);
    let rows = book_rows(rig.port(), &person);
    assert_eq!(rows.len(), 1_050);
    assert!(rows.iter().all(|r| r["book_when_ms"] == T0), "equal book dates");
    // Pages of 48 cover every item once.
    let walked = walk_pages(&host, json!({"view": "all", "subject_id": person}), 48);
    assert_eq!(walked.len(), 1_050);
    assert_eq!(walked.iter().collect::<BTreeSet<_>>().len(), 1_050, "no repeats");
    assert_eq!(walked.iter().cloned().collect::<BTreeSet<_>>(), ids.iter().cloned().collect::<BTreeSet<_>>(), "no gaps");
    let count = cmd(&host, "sourcebook.gallery.count", json!({"view": "all", "subject_id": person}), None).unwrap();
    assert_eq!((count["total"].clone(), count["exact"].clone()), (json!(1_050), json!(true)), "{count}");
    // Composition: Videos holds none (pictures only); a tag filter narrows to its items.
    assert!(walk_pages(&host, json!({"view": "videos", "subject_id": person}), 48).is_empty());
    let tag = tag_define(&host, "tag", "stage");
    tags_set(&host, &tag, &ids[100..130], true);
    let tagged = walk_pages(&host, json!({"view": "pictures", "subject_id": person, "tag_ids": [tag]}), 48);
    assert_eq!(tagged.into_iter().collect::<BTreeSet<_>>(), ids[100..130].iter().cloned().collect::<BTreeSet<_>>());
    // Everything from this source: the source's downloaded members, under the view's filters.
    let key = source(&host, &profile)["source_key"].as_str().unwrap().to_owned();
    let from_source = walk_pages(&host, json!({"view": "all", "source_key": key}), 200);
    assert_eq!(from_source.into_iter().collect::<BTreeSet<_>>(), ids.iter().cloned().collect::<BTreeSet<_>>());
    // Tiles carry who is in them.
    let page = cmd(&host, "sourcebook.gallery.page", json!({"view": "all", "limit": 5}), None).unwrap();
    assert!(page["rows"].as_array().unwrap().iter().all(|r| r["sb_who"] == json!([person]) && r["sb_who_more"] == 0), "{page}");
    // Facial with a Subject filter and with a source filter: exactly the view's pictures.
    for filter in [json!({"view": "all", "subject_id": person, "tag_ids": [tag]}), json!({"view": "pictures", "source_key": key, "tag_ids": [tag]})] {
        let preview = cmd(&host, "sourcebook.facial.preview", filter.clone(), None).unwrap();
        assert_eq!(preview["pictures"], 30, "{filter}: {preview}");
    }
    assert!(cmd(&host, "sourcebook.facial.preview", json!({"view": "hidden", "subject_id": person}), None).is_err());
    // A malformed filter is refused.
    assert!(cmd(&host, "sourcebook.gallery.page", json!({"view": "all", "subject_id": "not-a-subject"}), None).is_err());
    assert!(cmd(&host, "sourcebook.gallery.page", json!({"view": "all", "source_key": "XYZ"}), None).is_err());
}
