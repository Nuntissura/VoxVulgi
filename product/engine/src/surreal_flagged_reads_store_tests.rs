//! WP-0354 L8: the three reads flagged in the contract-test triage, measured on a store filled
//! to the size of the user's library (about 163,000 items), with their query plans.
//!
//! `cargo test --lib surreal_flagged_reads_store_tests -- --ignored --nocapture`
//!
//! `VOXVULGI_L8_SCALE` scales the row counts (default 1.0: 163,000 library items, 160,000 archive
//! members of 300 subscriptions, 250,000 jobs). The rows are synthetic and live in a temporary
//! profile; no user profile is read.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::library::LibraryQueryOptions;
use crate::surreal_lost_behaviour_store_tests::with_native_store;
use crate::surreal_trial::SurrealTrial;

const PAGE: usize = 2_000;

fn scaled(rows: usize) -> usize {
    let scale = std::env::var("VOXVULGI_L8_SCALE").ok().and_then(|raw| raw.parse::<f64>().ok()).unwrap_or(1.0);
    ((rows as f64 * scale) as usize).max(PAGE)
}

/// Inserts `total` rows in pages. Text that must stay text carries the transfer's `~` sentinel
/// and is unwrapped by the statement, as the migration does.
fn seed(store: &SurrealTrial, table: &str, total: usize, row: impl Fn(usize) -> Value) -> Duration {
    let started = Instant::now();
    let mut next = 0;
    while next < total {
        let page: Vec<Value> = (next..(next + PAGE).min(total)).map(&row).collect();
        next += page.len();
        store.query(&format!(
            "INSERT INTO {table} $rows.map(|$row| object::from_entries(object::entries($row).map(|$field| [
                $field[0],
                IF $field[0] != 'id' AND type::is_string($field[1]) AND string::starts_with($field[1], '~') {{
                    string::slice($field[1], 1)
                }} ELSE {{ $field[1] }}
            ]))) RETURN NONE;"
        ), json!({"rows": page})).unwrap();
    }
    started.elapsed()
}

/// Median and maximum of five timed runs, in milliseconds, and the last answer.
fn measure<T>(mut read: impl FnMut() -> T) -> (u128, u128, T) {
    let mut times = Vec::new();
    let mut last = None;
    for _ in 0..5 {
        let started = Instant::now();
        last = Some(read());
        times.push(started.elapsed().as_millis());
    }
    times.sort_unstable();
    (times[2], times[4], last.unwrap())
}

fn plan(store: &SurrealTrial, statement: &str) -> String {
    match store.query(&format!("{statement} EXPLAIN FULL;"), json!({})) {
        Ok(mut result) => serde_json::to_string(&result.remove(0)).unwrap(),
        Err(error) => format!("EXPLAIN refused: {error}"),
    }
}

fn scenario(store: &SurrealTrial) {
    let (items, members, jobs) = (scaled(163_000), scaled(160_000), scaled(250_000));
    let subscriptions = 300;
    let seeded_items = seed(store, "library_item", items, |index| json!({
        "id": format!("l8item{index:07}"), "vv_id": format!("l8item{index:07}"), "created_at_ms": 1_700_000_000_000_i64 + index as i64,
        "source_type": "url_direct", "source_uri": format!("https://www.youtube.com/watch?v=l8v{index:08}"),
        "title": format!("Library title number {index}"), "media_path": format!("//nas/video/Channel {}/clip {index}.mkv", index % 300),
        "duration_ms": 600_000, "width": 1920, "height": 1080, "container": "mkv", "video_codec": "h264",
        "audio_codec": "aac", "thumbnail_path": null, "file_status": "available", "library_id": "default",
    }));
    let seeded_members = seed(store, "youtube_subscription_archive_member", members, |index| {
        let subscription = format!("l8sub{:03}", index % subscriptions);
        json!({
            "id": format!("{subscription}__l8v{index:08}"), "subscription_id": subscription,
            "video_id": format!("l8v{index:08}"), "discovered_at_ms": 1_700_000_000_000_i64 + index as i64,
        })
    });
    let seeded_jobs = seed(store, "job", jobs, |index| {
        let id = format!("00000000-0000-4000-9000-{index:012}");
        let status = match index % 1000 { 0 => "queued", 1 => "running", 2..=40 => "failed", 41..=45 => "canceled", _ => "succeeded" };
        // A migrated succeeded download: it has its SQLite row number and its library item.
        json!({
            "id": id, "vv_id": id, "vv_sqlite_rowid": index as i64 + 1, "type": "download_direct_url", "status": status,
            "track": "youtube_recurring", "lane": "recurring", "progress": 1.0, "attempt_no": 1,
            "created_at_ms": 1_700_000_000_000_i64 + index as i64,
            "item_id": (status == "succeeded" && index < items).then(|| format!("l8item{index:07}")),
            "params_json": format!("~{{\"url\":\"https://www.youtube.com/watch?v=l8v{index:08}\"}}"),
            "logs_path": "logs/jobs/seeded.jsonl",
        })
    });
    eprintln!("seeded {items} library items in {seeded_items:?}, {members} archive members in {seeded_members:?}, {jobs} jobs in {seeded_jobs:?}");

    // 1. YouTube archive counts, read with the subscription list every 5 s.
    let (median, max, stats) = measure(|| store.desktop_youtube_archive_stats().unwrap());
    assert_eq!(stats.values().sum::<usize>(), members);
    eprintln!("archive stats: {} subscriptions, median {median} ms, max {max} ms", stats.len());
    eprintln!("  plan: {}", plan(store,
        "SELECT subscription_id, count() AS video_count FROM youtube_subscription_archive_member GROUP BY subscription_id"));

    // 2. Jobs overview, read by the Jobs page on every poll.
    let (median, max, overview) = measure(|| store.desktop_jobs_overview(None, None).unwrap());
    let overview = serde_json::to_value(&overview).unwrap();
    eprintln!("jobs overview: median {median} ms, max {max} ms, counts {}, {} preview rows",
        overview["counts"], overview["jobs"].as_array().map_or(0, Vec::len));
    eprintln!("  plan (totals): {}", plan(store, "SELECT status, count() AS total FROM job GROUP BY status"));
    eprintln!("  plan (queued preview): {}", plan(store,
        "SELECT vv_id FROM job WHERE status = 'queued' ORDER BY created_at_ms DESC, id DESC LIMIT 200"));

    // 3. The Media Library query: the whole matching set is evaluated to count it.
    let options = LibraryQueryOptions::default();
    let (median, max, page) = measure(|| store.desktop_query_library_items(50, 0, &options).unwrap());
    assert_eq!(page.filtered_total, items);
    eprintln!("library query, no filter: {} matched, {} hydrated, median {median} ms, max {max} ms", page.filtered_total, page.items.len());
    let search = LibraryQueryOptions { query: Some("number 4242".into()), ..Default::default() };
    let (median, max, page) = measure(|| store.desktop_query_library_items(50, 0, &search).unwrap());
    eprintln!("library query, title search: {} matched, median {median} ms, max {max} ms", page.filtered_total);
    let (median, max, snapshot) = measure(|| store.desktop_library_collection_snapshot(&options, true).unwrap());
    eprintln!("library collection snapshot with grouping: {} ids, median {median} ms, max {max} ms", snapshot.item_ids.len());
    eprintln!("  plan (pull): {}", plan(store, "SELECT VALUE [vv_id, created_at_ms, title] FROM library_item"));

    // 4. The lineage backfill step the maintenance thread now runs (L2), on migrated jobs.
    //    First with nothing recovered yet: each step reads and records at most 200 jobs.
    let mut steps = Vec::new();
    for _ in 0..3 {
        let started = Instant::now();
        let state = store.desktop_backfill_download_lineage_batch(200).unwrap();
        steps.push((started.elapsed().as_millis(), state.cursor_job_rowid, state.remaining_candidates));
    }
    eprintln!("lineage backfill, counted steps of the command (ms, cursor, remaining): {steps:?}");
    let mut steps = Vec::new();
    for _ in 0..3 {
        let started = Instant::now();
        let step = store.desktop_backfill_download_lineage_step(200, false).unwrap();
        steps.push((started.elapsed().as_millis(), step.cursor_job_rowid, step.candidate_count, step.state.is_some()));
    }
    eprintln!("lineage backfill, steps of the maintenance thread (ms, cursor, jobs read, counted): {steps:?}");
    // Then as on a profile whose SQLite desktop had finished it: the stored cursor is the last job.
    store.query(
        "UPSERT meta:library_download_lineage_backfill_v1_last_job_rowid
            SET key = 'library_download_lineage_backfill_v1_last_job_rowid', value = <string> $cursor RETURN NONE;",
        json!({"cursor": jobs}),
    ).unwrap();
    let (median, max, state) = measure(|| store.desktop_backfill_download_lineage_batch(200).unwrap());
    assert!(state.complete && state.remaining_candidates == 0, "{state:?}");
    eprintln!("lineage backfill, finished profile: one step reports complete, median {median} ms, max {max} ms");
    let (median, max, page) = measure(|| store.desktop_youtube_single_history(50, 0, None, None).unwrap());
    eprintln!("single-video history page (reads the same backfill state): {} rows, median {median} ms, max {max} ms",
        page.items.len());
    eprintln!("  plan (backfill candidates): {}", plan(store,
        "SELECT vv_id FROM job WHERE type = 'download_direct_url' AND status = 'succeeded' AND vv_sqlite_rowid > 0          AND item_id != NONE AND item_id != NULL ORDER BY vv_sqlite_rowid ASC LIMIT 200"));
}

#[test]
#[ignore = "starts the pinned SurrealDB server and seeds several hundred thousand rows"]
fn wp0354_l8_flagged_reads_at_library_scale() {
    with_native_store(|store, _, _| scenario(store));
}
