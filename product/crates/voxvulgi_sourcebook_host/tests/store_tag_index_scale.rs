//! WP-0360 tag index scale proof (A10, A11; VV-0360-TD-014, TD-016, TD-017), ignored by default
//! and run by MT-05: 20,000 library items and 100,000 links over 500 tags (one tag 20,000 links,
//! one 1,000, one album of 1,000 members) on the pinned server; the index build in the schema
//! step (at most 2,000 ms), EXPLAIN of every tag_index and album_order statement (an index scan
//! honouring LIMIT), the 200-row tag page (median of 20 warm runs at most 150 ms for the 1,000-
//! and the 20,000-link tag) and the marks of a 200-row page (at most 20 ms).
//!   cargo test --offline -j 4 -p voxvulgi_sourcebook_host --test store_tag_index_scale -- --ignored --nocapture

mod store_harness;

use std::time::Instant;

use serde_json::{json, Value};
use store_harness::{call, insert, item, Rig};

const ITEMS: usize = 20_000;
const BASE: i64 = 1_700_000_000_000;

fn tag_row(i: usize, kind: &str) -> Value {
    let id = format!("{i:08x}-0000-4000-8000-{i:012x}");
    json!({"id": id, "vv_id": id, "name": format!("tag {i}"), "name_fold": format!("tag {i}"), "kind": kind, "sb_state": "active",
        "merged_into": null, "rev": 1, "field_save": {}, "actor": "operator", "created_at_ms": 1, "updated_at_ms": 1})
}

fn link(tag: &str, item: usize, pos: Option<String>) -> Value {
    let id = format!("s-{item:06}");
    json!({"id": format!("{tag}.{id}"), "item_id": id, "tag_id": tag, "sb_tag_id": tag, "linked": true, "pos": pos,
        "item_created_at_ms": BASE - item as i64 * 1_000, "actor": "operator", "at_ms": 1, "rev": 1, "field_save": {}, "created_at_ms": 1})
}

fn median(mut samples: Vec<u64>) -> u64 {
    samples.sort_unstable();
    samples[samples.len() / 2]
}

#[test]
#[ignore]
fn wp0360_tag_index_scale_100000() {
    let rig = Rig::memory("tag_index_scale");
    let rows: Vec<Value> = (0..ITEMS).map(|i| item(&format!("s-{i:06}"), BASE - i as i64 * 1_000, &format!("D_media/s-{i:06}.jpg"), false)).collect();
    insert(&rig, "library_item", &rows);
    let tags: Vec<Value> = (0..500).map(|i| tag_row(i, if i == 2 { "album" } else { "tag" })).collect();
    let ids: Vec<String> = tags.iter().map(|t| t["vv_id"].as_str().unwrap().to_owned()).collect();
    for chunk in tags.chunks(4_000) {
        rig.sql("INSERT INTO tag $rows RETURN NONE;", json!({"rows": chunk}));
    }
    // tag 0: every item (20,000); tag 1: 1,000; album 2: 1,000 members with order keys; the other
    // 497 tags share 78,000 links (about 157 each).
    let mut links: Vec<Value> = (0..ITEMS).map(|i| link(&ids[0], i, None)).collect();
    links.extend((0..1_000).map(|i| link(&ids[1], i * 20, None)));
    links.extend((0..1_000).map(|i| link(&ids[2], i * 19 + 3, Some(format!("a{:05}", 1_000 - i)))));
    let mut n = 0usize;
    while links.len() < 100_000 {
        let tag = 3 + n % 497;
        let item = (n * 7_919 + tag * 13) % ITEMS;
        links.push(link(&ids[tag], item, None));
        n += 1;
    }
    let mut seen = std::collections::HashSet::new();
    links.retain(|l| seen.insert(l["id"].as_str().unwrap().to_owned()));
    for chunk in links.chunks(4_000) {
        rig.sql("INSERT INTO library_item_tag $rows RETURN NONE;", json!({"rows": chunk}));
    }
    // The schema step builds the indexes over the 100,000 links, timed.
    let (host, schema) = rig.host();
    println!("links {}, tag_index_ms {}", links.len(), schema.tag_index_ms);
    // EXPLAIN of every tag_index and album_order statement.
    let mut explains = Vec::new();
    for (plan, statement, params) in voxvulgi_sourcebook_host::plan_statements().into_iter().filter(|(p, _, _)| *p == "tag_index" || *p == "album_order") {
        let explain = rig.sql(&format!("{} EXPLAIN;", statement.trim_end_matches(';')), params);
        let text = explain[0].to_string();
        explains.push(json!({"plan": plan, "statement": statement, "explain": explain[0],
            "index_scan": text.contains("IndexScan"), "sort": text.contains("\"Sort\""),
            "index": text.contains("idx_sb_tag_item") || text.contains("idx_sb_tag_pos")}));
    }
    // The tag page: median of 20 warm runs for the 1,000-link and the 20,000-link tag.
    let timing = |filter: Value| -> (u64, u64, usize) {
        let mut request = json!({"view": "all", "limit": 200});
        request.as_object_mut().unwrap().extend(filter.as_object().unwrap().clone());
        let first = call(&host, "sourcebook.gallery.page", request.clone(), None).unwrap();
        let rows = first["rows"].as_array().unwrap().len();
        let mut samples = Vec::new();
        for _ in 0..20 {
            let started = Instant::now();
            call(&host, "sourcebook.gallery.page", request.clone(), None).unwrap();
            samples.push(started.elapsed().as_millis() as u64);
        }
        (first["elapsed_ms"].as_u64().unwrap(), median(samples), rows)
    };
    let (first_1k, median_1k, rows_1k) = timing(json!({"tag_ids": [ids[1]]}));
    let (first_20k, median_20k, rows_20k) = timing(json!({"tag_ids": [ids[0]]}));
    let (first_album, median_album, rows_album) = timing(json!({"album_id": ids[2]}));
    // The marks of a 200-row page.
    let page_ids: Vec<String> = (0..200).map(|i| format!("s-{:06}", i * 97)).collect();
    let mut marks = Vec::new();
    for _ in 0..21 {
        let started = Instant::now();
        voxvulgi_sourcebook::gallery_plans::tag_marks(rig.port(), &page_ids).unwrap();
        marks.push(started.elapsed().as_millis() as u64);
    }
    let marks_ms = median(marks[1..].to_vec());
    let result = json!({
        "wp": "WP-0360", "test": "wp0360_tag_index_scale_100000", "items": ITEMS, "links": links.len(), "tags": 500,
        "tag_index_ms": schema.tag_index_ms, "explain": explains,
        "tag_1000": {"first_ms": first_1k, "median_ms": median_1k, "rows": rows_1k},
        "tag_20000": {"first_ms": first_20k, "median_ms": median_20k, "rows": rows_20k},
        "album_1000": {"first_ms": first_album, "median_ms": median_album, "rows": rows_album},
        "marks_200_median_ms": marks_ms,
    });
    println!("WP0360 SCALE RESULT {}", serde_json::to_string_pretty(&result).unwrap());
    let out = std::env::var_os("WP0360_SCALE_OUT").map(std::path::PathBuf::from);
    if let Some(out) = out {
        std::fs::write(out, serde_json::to_vec_pretty(&result).unwrap()).unwrap();
    }
    assert!(schema.tag_index_ms <= 2_000, "index build {} ms", schema.tag_index_ms);
    for entry in &explains {
        assert_eq!(entry["index_scan"], true, "{entry}");
        assert_eq!(entry["sort"], false, "{entry}");
    }
    assert_eq!((rows_1k, rows_20k, rows_album), (200, 200, 200));
    assert!(median_1k <= 150 && median_20k <= 150, "tag page medians {median_1k} ms and {median_20k} ms");
    assert!(first_20k <= 150, "first page of the 20,000-link tag {first_20k} ms");
    assert!(marks_ms <= 20, "marks of a 200-row page {marks_ms} ms");
}
