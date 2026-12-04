//! WP-0359 gallery page and count on the pinned server (A22, A23, A24, A44).

mod store_harness;

use serde_json::{json, Value};
use store_harness::{call, insert, item, op, Rig};
use voxvulgi_sourcebook_host::Host;

const BASE: i64 = 1_700_000_000_000;

#[derive(Clone)]
struct Fixture {
    id: String,
    ms: i64,
    kind: &'static str,
    available: bool,
}

/// 30 pictures, 560 videos (450 of them at one millisecond, a tie group longer than a walk
/// chunk), 20 audio files, 10 subtitles, 5 deleted videos; lineage and identity for half.
fn fixture(rig: &Rig) -> Vec<Fixture> {
    let mut all = Vec::new();
    let mut push = |kind: &'static str, ms: i64, available: bool| {
        let id = format!("g-{:04}", all.len());
        all.push(Fixture { id, ms, kind, available });
    };
    for i in 0..30 { push("image", BASE + 10_000 + i * 37, true); }
    for i in 0..110 { push("video", BASE + 5_000 + i * 11, true); }
    for _ in 0..450 { push("video", BASE + 4_000, true); }
    for i in 0..20 { push("audio", BASE + 3_000 + i * 13, true); }
    for i in 0..10 { push("subtitle", BASE + 2_000 + i * 7, true); }
    for i in 0..5 { push("video", BASE + 9_000 + i, false); }
    let rows: Vec<Value> = all.iter().enumerate().map(|(i, f)| {
        let (path, video) = match f.kind {
            "image" => (format!("D_media/{}.{}", f.id, if i % 2 == 0 { "JPG" } else { "png" }), false),
            "video" => (format!("D_media/{}.mkv", f.id), true),
            "audio" => (format!("D_media/{}.mp3", f.id), false),
            _ => (format!("D_media/{}.srt", f.id), false),
        };
        let mut row = item(&f.id, f.ms, &path, video);
        if f.kind == "audio" { row["audio_codec"] = json!("mp3"); }
        if f.kind == "image" { row["width"] = json!(800); row["height"] = json!(600); }
        if !f.available { row["file_status"] = json!("operator_deleted"); }
        row
    }).collect();
    insert(rig, "library_item", &rows);
    let lineage: Vec<Value> = all.iter().step_by(2).map(|f| json!({
        "id": f.id, "item_id": f.id, "service": "youtube", "origin_kind": "single", "work_track": "video", "item_created_at_ms": f.ms,
    })).collect();
    insert(rig, "library_download_lineage", &lineage);
    let identity: Vec<Value> = all.iter().step_by(2).map(|f| json!({
        "id": format!("youtube__m{}", f.id), "library_item_id": f.id, "service": "youtube", "media_id": format!("m{}", f.id),
        "canonical_url": format!("https://example.invalid/{}", f.id),
    })).collect();
    insert(rig, "media_source_identity", &identity);
    all
}

fn expected(all: &[Fixture], kinds: &[&str], hidden: &[&str]) -> Vec<String> {
    let mut rows: Vec<&Fixture> = all.iter().filter(|f| f.available && kinds.contains(&f.kind) && !hidden.contains(&f.id.as_str())).collect();
    rows.sort_by(|a, b| (b.ms, &b.id).cmp(&(a.ms, &a.id)));
    rows.into_iter().map(|f| f.id.clone()).collect()
}

/// Every page of a view in order, checking each page's bounds.
fn walk(host: &Host, view: &str, extra: Value) -> (Vec<Value>, Vec<Value>) {
    let mut rows = Vec::new();
    let mut pages = Vec::new();
    let mut cursor = Value::Null;
    for _ in 0..100 {
        let mut input = json!({"view": view, "cursor": cursor, "limit": 200});
        for (k, v) in extra.as_object().unwrap() { input[k] = v.clone(); }
        let page = call(host, "sourcebook.gallery.page", input, None).unwrap();
        assert!(page.get("total").is_none(), "a page never carries a total");
        assert!(page["chunks"].as_u64().unwrap() <= 8);
        assert!(page["scanned"].as_u64().unwrap() <= 8 * 400 + 400);
        rows.extend(page["rows"].as_array().unwrap().iter().cloned());
        cursor = page["next_cursor"].clone();
        pages.push(page);
        if cursor.is_null() {
            return (rows, pages);
        }
    }
    panic!("the walk did not end");
}

fn ids(rows: &[Value]) -> Vec<String> {
    rows.iter().map(|r| r["id"].as_str().unwrap().to_owned()).collect()
}

#[test]
fn wp0359_gallery_page_rows_equal_library_query_rows() {
    let rig = Rig::memory("gallery_rows");
    let (host, _) = rig.host();
    let all = fixture(&rig);
    let first = call(&host, "sourcebook.gallery.page", json!({"view": "all", "cursor": null}), None).unwrap();
    assert_eq!(first["plan"], "index_walk");
    let page_rows = first["rows"].as_array().unwrap();
    assert_eq!(page_rows.len(), 200);
    // Rows-first: each page row carries the library fields a tile renders, equal to the engine's
    // row, plus kind and the marks; the full row comes from sourcebook.gallery.rows.
    let page_ids = ids(page_rows);
    let engine = rig.store.desktop_library_query_rows(&page_ids, None).unwrap();
    for (row, engine_row) in page_rows.iter().zip(&engine) {
        let engine_row = serde_json::to_value(engine_row).unwrap();
        for field in ["id", "created_at_ms", "media_path", "width", "height", "video_codec", "audio_codec", "title",
            "duration_ms", "source_type", "source_uri", "container", "thumbnail_path", "file_status"] {
            assert_eq!(row[field], engine_row[field], "{field}");
        }
        assert!(row["kind"] == "image" || row["kind"] == "video");
        assert_eq!((row["sb_hidden"].clone(), row["sb_has_note"].clone(), row["sb_full"].clone()), (json!(false), json!(false), json!(false)));
    }
    // Full rows for tiles in view: every field equals library_query_rows' row, plus the marks.
    let view_ids: Vec<String> = page_ids.iter().take(24).cloned().collect();
    let full = call(&host, "sourcebook.gallery.rows", json!({"item_ids": view_ids}), None).unwrap();
    assert_eq!(full["missing"], json!([]));
    let full_rows = full["rows"].as_array().unwrap();
    assert_eq!(full_rows.len(), 24);
    for (row, engine_row) in full_rows.iter().zip(&engine) {
        let mut row = row.clone();
        let map = row.as_object_mut().unwrap();
        assert_eq!(map.remove("sb_hidden"), Some(json!(false)));
        assert_eq!(map.remove("sb_has_note"), Some(json!(false)));
        assert_eq!(map.remove("sb_full"), Some(json!(true)));
        assert_eq!((map.remove("sb_tag_ids"), map.remove("sb_tag_more")), (Some(json!([])), Some(json!(0))));
        assert_eq!((map.remove("sb_who"), map.remove("sb_who_more")), (Some(json!([])), Some(json!(0))));
        assert_eq!(row, serde_json::to_value(engine_row).unwrap());
    }
    let some = call(&host, "sourcebook.gallery.rows", json!({"item_ids": ["g-0001", "missing-id"]}), None).unwrap();
    assert_eq!((some["rows"].as_array().unwrap().len(), some["missing"].clone()), (1, json!(["missing-id"])));
    let too_many: Vec<String> = (0..51).map(|i| format!("g-{i:04}")).collect();
    assert_eq!(call(&host, "sourcebook.gallery.rows", json!({"item_ids": too_many}), None).unwrap_err().code, voxvulgi_sourcebook_host::ErrorCode::TooLarge);
    assert_eq!(call(&host, "sourcebook.gallery.rows", json!({"item_ids": []}), None).unwrap_err().code, voxvulgi_sourcebook_host::ErrorCode::InvalidInput);
    // All is pictures and videos only, newest first, every row once, across the tie group.
    let (rows, pages) = walk(&host, "all", json!({}));
    assert_eq!(ids(&rows), expected(&all, &["image", "video"], &[]));
    assert!(pages.len() >= 3);
    let (rows, _) = walk(&host, "videos", json!({}));
    assert_eq!(ids(&rows), expected(&all, &["video"], &[]));
    let (rows, pages) = walk(&host, "pictures", json!({}));
    assert_eq!(ids(&rows), expected(&all, &["image"], &[]));
    assert_eq!(pages[0]["plan"], "kind_index");
    // A small first page reads a small chunk.
    let small = call(&host, "sourcebook.gallery.page", json!({"view": "all", "limit": 24}), None).unwrap();
    assert_eq!((small["rows"].as_array().unwrap().len(), small["scanned"].as_u64()), (24, Some(44)));
    // A44: no audio, subtitle or other file in All; All's count is Pictures plus Videos.
    let count = |view: &str| call(&host, "sourcebook.gallery.count", json!({"view": view}), None).unwrap();
    let (a, p, v) = (count("all"), count("pictures"), count("videos"));
    assert!(a["exact"].as_bool().unwrap() && p["exact"].as_bool().unwrap() && v["exact"].as_bool().unwrap());
    assert_eq!(p["total"], 30);
    assert_eq!(v["total"], 560);
    assert_eq!(a["total"].as_u64(), Some(p["total"].as_u64().unwrap() + v["total"].as_u64().unwrap()));
    let traced = rig.traced("sourcebook_gallery_page");
    assert!(traced.iter().all(|t| ["view", "plan", "chunks", "scanned", "returned", "hydrate_ms", "total_ms"].iter().all(|f| t.get(*f).is_some())));
}

#[test]
fn wp0359_gallery_hidden_and_favourites_and_search() {
    let rig = Rig::memory("gallery_views");
    let (host, _) = rig.host();
    let all = fixture(&rig);
    let hidden = ["g-0003", "g-0200", "g-0035"];
    call(&host, "sourcebook.item.hidden.set", json!({"item_ids": hidden, "hidden": true}), Some(&op())).unwrap();
    for view in ["all", "videos", "pictures"] {
        let (rows, _) = walk(&host, view, json!({}));
        assert!(ids(&rows).iter().all(|id| !hidden.contains(&id.as_str())), "{view}");
    }
    let (rows, _) = walk(&host, "all", json!({}));
    assert_eq!(ids(&rows), expected(&all, &["image", "video"], &hidden));
    let (rows, pages) = walk(&host, "hidden", json!({}));
    assert_eq!(pages[0]["plan"], "hidden_index");
    let mut want: Vec<&Fixture> = all.iter().filter(|f| hidden.contains(&f.id.as_str())).collect();
    want.sort_by(|a, b| (b.ms, &b.id).cmp(&(a.ms, &a.id)));
    assert_eq!(ids(&rows), want.iter().map(|f| f.id.clone()).collect::<Vec<_>>());
    assert!(rows.iter().all(|r| r["sb_hidden"] == true));
    // Counts follow hiding; the hidden view counts hidden items.
    let count = |view: &str, extra: Value| {
        let mut input = json!({"view": view});
        for (k, v) in extra.as_object().unwrap() { input[k] = v.clone(); }
        call(&host, "sourcebook.gallery.count", input, None).unwrap()["total"].as_u64().unwrap()
    };
    assert_eq!(count("hidden", json!({})), 3);
    assert_eq!(count("all", json!({})), count("pictures", json!({})) + count("videos", json!({})));
    // A note mark; an emptied note has none.
    call(&host, "sourcebook.note.set", json!({"item_id": "g-0001", "text": "a note", "expected_rev": 0}), Some(&op())).unwrap();
    call(&host, "sourcebook.note.set", json!({"item_id": "g-0002", "text": "x", "expected_rev": 0}), Some(&op())).unwrap();
    call(&host, "sourcebook.note.set", json!({"item_id": "g-0002", "text": "", "expected_rev": 1}), Some(&op())).unwrap();
    let pictures = call(&host, "sourcebook.gallery.page", json!({"view": "pictures"}), None).unwrap();
    let mark = |id: &str| pictures["rows"].as_array().unwrap().iter().find(|r| r["id"] == id).unwrap()["sb_has_note"].clone();
    assert_eq!((mark("g-0001"), mark("g-0002"), mark("g-0004")), (json!(true), json!(false), json!(false)));
    // Favourites: by record id, hidden and deleted left out, newest first, paged by cursor.
    let favourites = ["g-0001", "g-0003", "g-0100", "g-0400", "g-0620", "missing", "g-0001"];
    let (rows, pages) = walk(&host, "favourites", json!({"favourite_ids": favourites}));
    assert_eq!(pages[0]["plan"], "by_ids");
    let mut want: Vec<&Fixture> = all.iter().filter(|f| ["g-0001", "g-0100", "g-0400"].contains(&f.id.as_str())).collect();
    want.sort_by(|a, b| (b.ms, &b.id).cmp(&(a.ms, &a.id)));
    assert_eq!(ids(&rows), want.iter().map(|f| f.id.clone()).collect::<Vec<_>>());
    assert_eq!(count("favourites", json!({"favourite_ids": favourites})), 3);
    let limited = call(&host, "sourcebook.gallery.page", json!({"view": "favourites", "favourite_ids": favourites, "limit": 2}), None).unwrap();
    assert_eq!(limited["rows"].as_array().unwrap().len(), 2);
    assert!(!limited["next_cursor"].is_null());
    // Find: the engine's selection snapshot, hidden dropped, kinds of the view kept.
    let (rows, pages) = walk(&host, "all", json!({"query": "title g-000"}));
    assert_eq!(pages[0]["plan"], "search");
    let found = ids(&rows);
    assert!(found.contains(&"g-0001".to_owned()) && !found.contains(&"g-0003".to_owned()), "{found:?}");
    assert!(found.iter().all(|id| id.starts_with("g-000")));
    let first_ids: Vec<String> = found.iter().take(50).cloned().collect();
    let full = call(&host, "sourcebook.gallery.rows", json!({"item_ids": first_ids, "query": "title g-000"}), None).unwrap();
    assert!(full["rows"].as_array().unwrap().iter().all(|r| r["search_match_reason"] == "title"), "the search reason comes with the full row");
    assert_eq!(count("all", json!({"query": "title g-000"})), found.len() as u64);
    // Input checks.
    for bad in [json!({"view": "music"}), json!({"view": "all", "limit": 0}), json!({"view": "all", "limit": 201}),
        json!({"view": "all", "cursor": {"created_at_ms": 1}}), json!({"view": "all", "cursor": {"created_at_ms": 1, "item_id": "a b"}})] {
        assert_eq!(call(&host, "sourcebook.gallery.page", bad.clone(), None).unwrap_err().code, voxvulgi_sourcebook_host::ErrorCode::InvalidInput, "{bad}");
    }
}

#[test]
fn wp0359_gallery_plans_are_bounded() {
    let rig = Rig::memory("gallery_bounded");
    let (host, _) = rig.host();
    // 4,000 audio files newest, one video oldest: All reads at most 8 chunks of 400 per call and
    // hands back a cursor; the next calls reach the video.
    let mut rows: Vec<Value> = (0..4_000).map(|i| {
        let mut row = item(&format!("a-{i:05}"), BASE + 10_000 + i, &format!("D_media/a-{i:05}.mp3"), false);
        row["audio_codec"] = json!("mp3");
        row
    }).collect();
    rows.push(item("v-old", BASE, "D_media/v-old.mkv", true));
    insert(&rig, "library_item", &rows);
    let first = call(&host, "sourcebook.gallery.page", json!({"view": "all"}), None).unwrap();
    assert_eq!(first["rows"], json!([]));
    // A page of 200 walks chunks of 308 (limit and a half plus 8, at most 400).
    assert_eq!((first["chunks"].as_u64(), first["scanned"].as_u64()), (Some(8), Some(8 * 308)));
    assert!(!first["next_cursor"].is_null());
    let second = call(&host, "sourcebook.gallery.page", json!({"view": "all", "cursor": first["next_cursor"]}), None).unwrap();
    assert_eq!(ids(second["rows"].as_array().unwrap()), ["v-old"]);
    assert!(second["next_cursor"].is_null());
    assert!(second["chunks"].as_u64().unwrap() <= 8);
    // Each statement of each plan is index-backed: EXPLAIN on the pinned server names an index
    // scan; the ordered walks need no Sort (the index gives the order).
    for (plan, statement, params) in voxvulgi_sourcebook_host::plan_statements() {
        let explain = rig.sql(&format!("{} EXPLAIN;", statement.trim_end_matches(';')), params);
        let text = explain[0].to_string();
        assert!(text.contains("IndexScan"), "{plan}: {statement}\n{text}");
        assert!(!text.contains("\"Sort\""), "{plan} sorts: {statement}\n{text}");
        if plan == "kind_index" {
            assert!(text.contains("idx_sb_library_kind_ext"), "{statement}\n{text}");
        }
    }
}
