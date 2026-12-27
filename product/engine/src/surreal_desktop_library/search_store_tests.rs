//! WP-0372-MT-03 A07 (VV-0372-TD-010): library search with rows stored typed before the guard,
//! on the pinned SurrealDB 4.0.1. Server-backed and `#[ignore]`d:
//!
//! `cargo test --lib wp0372 -- --ignored --nocapture`

use std::time::Instant;

use serde_json::{json, Value};

use super::{literal_search, DISPLAY_TITLE, FAST_SEARCH_HITS, FIELD_MATCHERS, SEARCH_HITS};
use crate::library::LibraryQueryOptions;
use crate::surreal_retry_rules_store_tests::with_store;
use crate::surreal_trial::SurrealTrial;

const ROWS: usize = 20_000;

fn statement(hits: &str) -> String {
    format!("BEGIN READ ONLY;\n{}{}{DISPLAY_TITLE}{FIELD_MATCHERS}{hits}RETURN $search_hits;\nCOMMIT;",
        super::super::RESOLVE_IDENTITY, super::super::RESOLVE_CONTEXT)
}

fn hits(store: &SurrealTrial, hits_sql: &str, needle: &str) -> Result<Vec<String>, String> {
    let mut result = store.query(&statement(hits_sql), json!({
        "literal_search": literal_search(Some(needle)),
        "search_pattern": super::literal_pattern(needle),
    }))?;
    let found = result.iter_mut().rev().find(|value| value.is_array()).cloned().unwrap_or(Value::Null);
    let mut ids: Vec<String> = found.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
    ids.sort();
    Ok(ids)
}

/// Median of five runs, in milliseconds.
fn median(mut run: impl FnMut()) -> u128 {
    let mut times: Vec<u128> = (0..5).map(|_| { let started = Instant::now(); run(); started.elapsed().as_millis() }).collect();
    times.sort_unstable();
    times[2]
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0372_library_search_finds_typed_rows_and_keeps_the_fast_path() {
    with_store(|store, _, _| {
        // Timing first, on string rows only, so the cast-free statement of HEAD can still run.
        let mut next = 0;
        while next < ROWS {
            let page: Vec<Value> = (next..(next + 2_000).min(ROWS)).map(|number| json!({
                "id": format!("n{number}"), "vv_id": format!("n{number}"), "title": format!("number {number}"), "source_type": "url_direct",
                "media_path": format!("D:\\media\\{number}.mkv"), "source_uri": format!("https://example.org/{number}"),
                "video_codec": "h264", "audio_codec": "aac", "file_status": "available", "created_at_ms": number,
            })).collect();
            next += page.len();
            store.query("INSERT INTO library_item $rows RETURN NONE;", json!({"rows": page})).unwrap();
        }
        let fast = LibraryQueryOptions { query: Some("number 4242".into()), ..Default::default() };
        let fast_ms = median(|| { store.desktop_query_library_items(50, 0, &fast).unwrap(); });
        let fast_hits = store.desktop_query_library_items(50, 0, &fast).unwrap().filtered_total;
        let before_cast = SEARCH_HITS.replace("<string>(", "(");
        let slow_ms = median(|| { hits(store, SEARCH_HITS, "number 4242").unwrap(); });
        let slow_head_ms = median(|| { hits(store, &before_cast, "number 4242").unwrap(); });
        let fast_sql_ms = median(|| { hits(store, FAST_SEARCH_HITS, "number 4242").unwrap(); });
        eprintln!("A07 timing on {ROWS} library rows: fast path (desktop_query_library_items) median {fast_ms} ms, \
            fast statement median {fast_sql_ms} ms ({fast_hits} hits); slow path with <string> casts median {slow_ms} ms, \
            HEAD slow path without casts median {slow_head_ms} ms");
        assert_eq!(fast_hits, 1);
        assert_eq!(hits(store, SEARCH_HITS, "number 4242").unwrap(), hits(store, &before_cast, "number 4242").unwrap(),
            "the casts change nothing for text rows");

        // Rows written before WP-0372 with typed titles, and a typed tag name.
        store.query(
            "CREATE library_item:t_text SET vv_id='t_text', title='summer a:b clip', file_status='available', created_at_ms=1, source_type='url_direct', source_uri='https://example.org/t', media_path='D:/t.mkv';
             CREATE library_item:t_record SET vv_id='t_record', title=$record, file_status='available', created_at_ms=1, source_type='url_direct', source_uri='https://example.org/t', media_path='D:/t.mkv';
             CREATE library_item:t_date SET vv_id='t_date', title=$date, file_status='available', created_at_ms=1, source_type='url_direct', source_uri='https://example.org/t', media_path='D:/t.mkv';
             CREATE library_item:t_uuid SET vv_id='t_uuid', title=$uuid, file_status='available', created_at_ms=1, source_type='url_direct', source_uri='https://example.org/t', media_path='D:/t.mkv';
             CREATE library_item:t_null SET vv_id='t_null', title=NULL, file_status='available', created_at_ms=1, source_type='url_direct', source_uri='https://example.org/t', media_path='D:/t.mkv';
             CREATE library_item:t_tagged SET vv_id='t_tagged', title='plain', file_status='available', created_at_ms=1, source_type='url_direct', source_uri='https://example.org/t', media_path='D:/t.mkv';
             CREATE tag:typed SET vv_id='typed', name=$record;
             CREATE library_item_tag:link SET item_id='t_tagged', tag_id='typed';",
            json!({"record":"a:b","date":"2004-02-29","uuid":"0f8fad5b-d9cb-469f-a165-70867728950e"})).unwrap();
        let types = store.query("SELECT VALUE type::of(title) FROM [library_item:t_record, library_item:t_date, library_item:t_uuid];",
            json!({})).unwrap().pop().unwrap();
        assert_eq!(types, json!(["record", "datetime", "uuid"]), "the fixture holds typed values");

        // HEAD's slow path refuses the whole statement on such a row.
        let refused = hits(store, &before_cast, "a:b");
        eprintln!("HEAD slow path with typed rows: {refused:?}");
        assert!(refused.is_err(), "string::lowercase of a record refuses the statement");
        // The slow path finds them by their rendered text.
        assert_eq!(hits(store, SEARCH_HITS, "a:b").unwrap(), ["t_record", "t_tagged", "t_text"]);
        assert_eq!(hits(store, SEARCH_HITS, "2004-02-29").unwrap(), ["t_date"]);
        assert_eq!(hits(store, SEARCH_HITS, "0f8fad5b").unwrap(), ["t_uuid"]);
        // The regex fast path is unchanged: it refuses nothing and finds the text rows only.
        assert_eq!(hits(store, FAST_SEARCH_HITS, "a:b").unwrap(), ["t_text"]);
        let page = store.desktop_query_library_items(50, 0, &LibraryQueryOptions { query: Some("a:b".into()), ..Default::default() }).unwrap();
        assert_eq!(page.filtered_total, 1);
        // A needle the regex cannot express takes the slow path through the public read.
        let page = store.desktop_query_library_items(50, 0, &LibraryQueryOptions { query: Some("σ".into()), ..Default::default() }).unwrap();
        assert_eq!(page.filtered_total, 0);
    });
}
