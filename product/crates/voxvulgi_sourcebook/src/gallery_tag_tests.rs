//! WP-0360 tests of the tag and album plans, Find pages and the moved statements.

use super::*;
use crate::test_support::{t, FakeStore};

fn page_all(port: &FakeStore, view: View, filters: &Filters, favourites: &[String], limit: usize) -> (Vec<String>, usize) {
    let mut out = Vec::new();
    let mut cursor = None;
    let mut pages = 0;
    loop {
        // The cursor travels through JSON as the frontend passes it back.
        let cursor_json = cursor.as_ref().map(Cursor::json);
        let parsed = parse_cursor(&json!({"cursor": cursor_json})).unwrap();
        let picked = page_plan(port, view, filters, favourites, parsed, limit).unwrap();
        pages += 1;
        out.extend(picked.rows.iter().map(|r| r.id.clone()));
        match picked.next {
            Some(next) => cursor = Some(next),
            None => return (out, pages),
        }
    }
}

#[test]
fn wp0360_moved_plans_unchanged_statements() {
    let statements = plan_statements();
    let old: Vec<&(&str, String, Value)> = statements.iter().filter(|(plan, _, _)| matches!(*plan, "index_walk" | "kind_index" | "hidden_index")).collect();
    // WP-0359's plans: index_walk 1 + 2, kind_index 11 + 22, hidden_index 1 + 2 statements.
    assert_eq!(old.len(), 39);
    assert_eq!(old[0].1, "SELECT VALUE [vv_id, created_at_ms, media_path, width, height, video_codec, audio_codec, title, duration_ms, source_type, source_uri, container, thumbnail_path, file_status] FROM library_item WHERE file_status = 'available' ORDER BY created_at_ms DESC, id DESC LIMIT 400;");
    assert_eq!(old[36].1, "SELECT VALUE [item_id, item_created_at_ms] FROM sb_item WHERE hidden_everywhere = true ORDER BY item_created_at_ms DESC, id DESC LIMIT 400;");
    assert_eq!(old[3].1, "SELECT VALUE [vv_id, created_at_ms, media_path, width, height, video_codec, audio_codec, title, duration_ms, source_type, source_uri, container, thumbnail_path, file_status] FROM library_item WHERE file_status = 'available' AND media_path.?.lowercase().split('.').last() = 'jpg' ORDER BY created_at_ms DESC, id DESC LIMIT 201;");
    assert_eq!(KIND_INDEX, "DEFINE INDEX IF NOT EXISTS idx_sb_library_kind_ext ON TABLE library_item FIELDS file_status, media_path.?.lowercase().split('.').last(), created_at_ms;");
    assert_eq!((old[0].2["c"].clone(), old[0].2["id"].clone()), (json!(1_700_000_000_000_i64), json!("zzzzzzzz")));
}

#[test]
fn wp0360_tag_index_sql_shape() {
    let plans: Vec<(&str, String)> = plan_statements().into_iter().map(|(p, s, _)| (p, s)).collect();
    let of = |name: &str| plans.iter().filter(|(p, _)| *p == name).map(|(_, s)| s.clone()).collect::<Vec<_>>();
    assert_eq!(of("tag_index"), [
        "SELECT VALUE [item_id, item_created_at_ms] FROM library_item_tag WHERE tag_id = $t ORDER BY item_created_at_ms DESC, id DESC LIMIT 400;",
        "SELECT VALUE [item_id, item_created_at_ms] FROM library_item_tag WHERE tag_id = $t AND item_created_at_ms = $c AND item_id < $id ORDER BY id DESC LIMIT 400;",
        "SELECT VALUE [item_id, item_created_at_ms] FROM library_item_tag WHERE tag_id = $t AND item_created_at_ms < $c ORDER BY item_created_at_ms DESC, id DESC LIMIT 400;",
    ]);
    assert_eq!(of("album_order"), [
        "SELECT VALUE [item_id, pos] FROM library_item_tag WHERE tag_id = $t ORDER BY pos ASC, id ASC LIMIT 400;",
        "SELECT VALUE [item_id, pos] FROM library_item_tag WHERE tag_id = $t AND pos = $p AND item_id > $id ORDER BY id ASC LIMIT 400;",
        "SELECT VALUE [item_id, pos] FROM library_item_tag WHERE tag_id = $t AND pos > $p ORDER BY pos ASC, id ASC LIMIT 400;",
    ]);
    let params = &plan_statements()[0].2;
    assert!(crate::is_tag_id(params["t"].as_str().unwrap()) && voxvulgi_annotations::order_key::is_key(params["p"].as_str().unwrap()));
    // Tile marks: one request, IN lists of at most 32 ids through the item index, then the albums.
    assert_eq!(marks_sql(2), "SELECT VALUE [item_id, tag_id, at_ms] FROM library_item_tag WHERE item_id IN $b0 AND linked = true;\n\
        SELECT VALUE [item_id, tag_id, at_ms] FROM library_item_tag WHERE item_id IN $b1 AND linked = true;\n\
        SELECT VALUE vv_id FROM tag WHERE kind = 'album';");
    assert_eq!(MARKS_BATCH, 32, "4.0.1 plans at most 32 bound values as index lookups");
}

#[test]
fn wp0360_album_order_by_pos_then_item() {
    let store = FakeStore::default();
    let album = t(2);
    store.tag(&album, "album", "best");
    // Keys with ties: equal keys sort by item id.
    for (id, pos) in [("e", "a3"), ("b", "a1"), ("d", "a1"), ("a", "a5"), ("c", "a1"), ("f", "a0V")] {
        store.lib(id, 10, &format!("m/{id}.jpg"));
        store.link(&album, id, true, Some(pos), 10, 1);
    }
    store.lib("x", 10, "m/x.jpg");
    store.link(&album, "x", false, None, 10, 1);
    let filters = Filters { tag_ids: vec![], album_id: Some(album.clone()), ..Filters::default() };
    for limit in [1, 2, 4, 200] {
        let (ids, _) = page_all(&store, View::All, &filters, &[], limit);
        assert_eq!(ids, ["f", "b", "c", "d", "e", "a"], "limit {limit}");
    }
    // An album page's cursor carries the last member's key.
    let first = album_order(&store, View::All, &filters, &[], None, 2).unwrap();
    assert_eq!(first.next.as_ref().and_then(|c| c.pos.clone()), Some("a1".to_owned()));
    assert_eq!(first.plan, "album_order");
    // A cursor without pos is refused for an album.
    assert!(album_order(&store, View::All, &filters, &[], Some(Cursor::new(1, "b")), 2).is_err());
}

#[test]
fn wp0360_filters_all_tags_must_match() {
    let store = FakeStore::default();
    let (red, stage, album) = (t(1), t(2), t(3));
    store.tag(&red, "tag", "red");
    store.tag(&stage, "tag", "stage");
    store.tag(&album, "album", "trip");
    for (id, created, path) in [("p1", 5, "a.jpg"), ("p2", 4, "b.png"), ("v1", 3, "c.mkv"), ("p3", 2, "d.jpg"), ("p4", 1, "e.jpg")] {
        store.lib(id, created, path);
    }
    for (id, created) in [("p1", 5), ("p2", 4), ("v1", 3), ("p3", 2), ("p4", 1)] {
        store.link(&red, id, true, None, created, 1);
    }
    for id in ["p1", "v1", "p3"] {
        store.link(&stage, id, true, None, 0, 1);
    }
    store.link(&album, "p3", true, Some("a0"), 2, 1);
    store.link(&album, "p1", true, Some("a1"), 5, 1);
    store.hide("p3");
    store.status("p4", "missing");
    let one = Filters { tag_ids: vec![red.clone()], album_id: None, ..Filters::default() };
    let two = Filters { tag_ids: vec![red.clone(), stage.clone()], album_id: None, ..Filters::default() };
    assert_eq!(page_all(&store, View::All, &one, &[], 200).0, ["p1", "p2", "v1"], "hidden and unavailable items left out");
    assert_eq!(page_all(&store, View::All, &two, &[], 200).0, ["p1", "v1"], "every tag must match");
    assert_eq!(page_all(&store, View::Pictures, &two, &[], 200).0, ["p1"]);
    assert_eq!(page_all(&store, View::Videos, &one, &[], 200).0, ["v1"]);
    assert_eq!(page_all(&store, View::Hidden, &two, &[], 200).0, ["p3"], "Hidden shows only hidden items");
    assert_eq!(page_all(&store, View::Favourites, &one, &["p2".into(), "v1".into()], 200).0, ["p2", "v1"]);
    let with_album = Filters { tag_ids: vec![stage.clone()], album_id: Some(album.clone()), ..Filters::default() };
    assert_eq!(page_all(&store, View::Hidden, &with_album, &[], 200).0, ["p3"]);
    assert_eq!(page_all(&store, View::All, &with_album, &[], 200).0, ["p1"]);
    assert_eq!(filter_ids(&store, &two, &["p1".into(), "p2".into(), "v1".into()]).unwrap(), ["p1".to_owned(), "v1".to_owned()].into_iter().collect());
    // Tile marks: tags of kind tag only, newest link first.
    store.link(&red, "p1", true, None, 5, 9);
    let marks = tag_marks(&store, &["p1".into(), "p2".into(), "p4".into(), "none".into()]).unwrap();
    assert_eq!(marks["p1"], (vec![red.clone(), stage.clone()], 0), "the album is not a tile tag");
    assert_eq!(marks["p2"], (vec![red.clone()], 0));
    assert_eq!(marks["none"], (vec![], 0), "every asked id has an entry");
    // More than 32 ids: several IN lists in one request (the fake checks each list's size).
    let many: Vec<String> = (0..70).map(|i| format!("n{i}")).chain(["p1".to_owned()]).collect();
    let marks = tag_marks(&store, &many).unwrap();
    assert_eq!((marks.len(), marks["p1"].0.clone()), (71, vec![red.clone(), stage.clone()]));
    // At most 8 ids, newest link first, the rest counted; an album link is no tile tag.
    for n in 0..10u32 {
        store.tag(&t(50 + n), "tag", &format!("extra {n}"));
        store.link(&t(50 + n), "p2", true, None, 4, 100 + n as i64);
    }
    store.tag(&t(99), "album", "newest album");
    store.link(&t(99), "p2", true, Some("a0"), 4, 500);
    let marks = tag_marks(&store, &["p2".into()]).unwrap();
    assert_eq!(marks["p2"].0, (0..8u32).rev().map(|n| t(52 + n)).collect::<Vec<_>>());
    assert_eq!(marks["p2"].1, 3);
    // Request parsing.
    assert_eq!(Filters::parse(&json!({})).unwrap(), Filters::default());
    assert_eq!(Filters::parse(&json!({"tag_ids": [red, red], "album_id": null})).unwrap().tag_ids.len(), 1);
    assert!(Filters::parse(&json!({"tag_ids": [t(1), t(2), t(3), t(4), t(5)]})).is_err());
    assert!(Filters::parse(&json!({"tag_ids": ["not a tag"]})).is_err());
    assert!(Filters::parse(&json!({"album_id": 7})).is_err());
}

#[test]
fn wp0360_cursor_pos_and_find_pos() {
    let parsed = parse_cursor(&json!({"cursor": {"created_at_ms": 5, "item_id": "ab", "pos": "a1", "find_pos": 7}})).unwrap().unwrap();
    assert_eq!((parsed.pos.as_deref(), parsed.find_pos), (Some("a1"), Some(7)));
    assert_eq!(parse_cursor(&json!({"cursor": parsed.json()})).unwrap().unwrap(), parsed);
    assert_eq!(Cursor::new(5, "ab").json(), json!({"created_at_ms": 5, "item_id": "ab"}), "the WP-0359 cursor shape is unchanged");
    assert!(parse_cursor(&json!({"cursor": {"created_at_ms": 5, "item_id": "ab", "pos": "not a key!"}})).is_err());
    assert!(parse_cursor(&json!({"cursor": {"created_at_ms": 5, "item_id": "ab", "find_pos": -1}})).is_err());
    // 1,050 tagged rows (one hidden), page size 48: no gap, no repeat, more than one page walked.
    let store = FakeStore::default();
    let tag = t(1);
    store.tag(&tag, "tag", "many");
    let mut want = Vec::new();
    for i in 0..1_050 {
        let id = format!("i{i:05}");
        let created = 1_000 + (i / 3) as i64; // ties of three per time
        store.lib(&id, created, &format!("m/{id}.jpg"));
        store.link(&tag, &id, true, None, created, 1);
        if i != 500 {
            want.push((created, id.clone()));
        }
    }
    store.hide("i00500");
    want.sort_by(|a, b| b.cmp(a));
    let want: Vec<String> = want.into_iter().map(|(_, id)| id).collect();
    let filters = Filters { tag_ids: vec![tag.clone()], album_id: None, ..Filters::default() };
    let (ids, pages) = page_all(&store, View::All, &filters, &[], 48);
    assert_eq!(ids, want);
    assert!(pages >= 22);
    let walked = walk_pages(20_000, &|| false, &mut |c| page_plan(&store, View::All, &filters, &[], c, 200)).unwrap();
    assert_eq!((walked.rows.len(), walked.over_cap, walked.stopped), (1_049, false, false), "a walk is not bounded by one page");
    let capped = walk_pages(1_000, &|| false, &mut |c| page_plan(&store, View::All, &filters, &[], c, 200)).unwrap();
    assert_eq!((capped.rows.len(), capped.over_cap), (1_001, true));
    // Find pages carry find_pos and keep the list's order.
    let list: Vec<String> = ["i00010", "i00500", "zz-gone", "i00003", "i00700"].iter().map(|s| s.to_string()).collect();
    let first = find_page(&store, View::All, &filters, &[], &list, None, 2).unwrap();
    assert_eq!(first.rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["i00010", "i00003"]);
    let next = first.next.unwrap();
    assert_eq!(next.find_pos, Some(4));
    let rest = find_page(&store, View::All, &filters, &[], &list, Some(next), 2).unwrap();
    assert_eq!(rest.rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["i00700"]);
    assert!(rest.next.is_none());
}
