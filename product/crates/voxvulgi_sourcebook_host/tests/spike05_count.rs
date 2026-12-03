//! WP-0359 spike 5 (count, A34): on a synthetic store of 3,000,000 library_item-shaped rows with
//! the engine's library indexes (surrealkv on the pinned server), the count used by
//! `sourcebook.gallery.count` for All, timed on a server started fresh for the run (median of 5,
//! warm). Pass value: under 500 ms; otherwise the count answers `exact: false` with the rows seen
//! so far and the gallery shows "<n>+ items" (plan fallback "no gallery totals"). This test
//! records; MT-04 owns the timing evidence and the decision.
//!
//! Ignored by default; run explicitly (no drive letter in this source):
//!   VOXVULGI_WP0359_WORK_DIR=<folder> cargo test -p voxvulgi_sourcebook_host --test spike05_count -- --ignored --nocapture
//! VOXVULGI_WP0359_SPIKE05_ROWS overrides the row count (a smoke run of the harness). The store is
//! built once under `<work>/spike05_<rows>` (marker `built.json`) and left in place.

mod store_harness;

use std::path::PathBuf;
use std::time::Instant;

use serde_json::{json, Value};
use store_harness::{call, insert, start_server, Rig};

const PASS_MS: u64 = 500;
const BASE: i64 = 1_500_000_000_000;

fn work_dir() -> PathBuf {
    let dir = PathBuf::from(std::env::var_os("VOXVULGI_WP0359_WORK_DIR").expect("set VOXVULGI_WP0359_WORK_DIR to the proof work folder"));
    assert!(dir.is_absolute(), "VOXVULGI_WP0359_WORK_DIR must be absolute");
    dir
}

fn median(mut values: Vec<u64>) -> u64 {
    values.sort_unstable();
    values[values.len() / 2]
}

#[test]
#[ignore]
fn wp0359_spike05_count_at_scale() {
    let rows: usize = std::env::var("VOXVULGI_WP0359_SPIKE05_ROWS").ok().and_then(|v| v.parse().ok()).unwrap_or(3_000_000);
    let run = work_dir().join(format!("spike05_{rows}"));
    std::fs::create_dir_all(&run).unwrap();
    let marker = run.join("built.json");
    if !marker.is_file() {
        let rig = Rig::connect(start_server(&run, "surrealkv:spike05_store"), run.clone());
        let started = Instant::now();
        let span = 10 * 365 * 86_400_000_i64;
        let mut batch = Vec::with_capacity(5_000);
        for i in 0..rows {
            let id = format!("s5-{i:09}");
            let ms = BASE + (i as i64 * span) / rows as i64;
            let path = if i % 50 == 0 { format!("D_media/p/{id}.jpg") } else { format!("D_media/v/{id}.mkv") };
            let mut row = store_harness::item(&id, ms, &path, i % 50 != 0);
            if i % 100 == 7 { row["file_status"] = json!("operator_deleted"); }
            batch.push(row);
            if batch.len() == 5_000 {
                insert(&rig, "library_item", &batch);
                batch.clear();
            }
        }
        insert(&rig, "library_item", &batch);
        let (_host, _) = rig.host();
        std::fs::write(&marker, serde_json::to_vec_pretty(&json!({"rows": rows, "build_ms": started.elapsed().as_millis() as u64})).unwrap()).unwrap();
    }
    let rig = Rig::connect(start_server(&run, "surrealkv:spike05_store"), run.clone());
    let (host, _) = rig.host();
    let mut raw = Vec::new();
    let mut raw_total = 0;
    for _ in 0..6 {
        let started = Instant::now();
        let answer = rig.sql("SELECT count() FROM library_item WHERE file_status = 'available' GROUP ALL;", json!({}));
        raw.push(started.elapsed().as_millis() as u64);
        raw_total = answer[0][0]["count"].as_u64().unwrap_or(0);
    }
    let raw_warm = raw[1..].to_vec();
    let explain = rig.sql("SELECT count() FROM library_item WHERE file_status = 'available' GROUP ALL EXPLAIN;", json!({}));
    let mut gallery = Vec::new();
    for _ in 0..5 {
        let started = Instant::now();
        let count = call(&host, "sourcebook.gallery.count", json!({"view": "all"}), None).unwrap();
        gallery.push(json!({"wall_ms": started.elapsed().as_millis() as u64, "answer": count}));
    }
    let gallery_ms: Vec<u64> = gallery.iter().map(|g| g["wall_ms"].as_u64().unwrap()).collect();
    let result: Value = json!({
        "wp": "WP-0359", "spike": 5, "part": "count", "rows": rows, "available": raw_total,
        "index_count_ms_fresh_first": raw[0], "index_count_ms_warm": raw_warm, "index_count_median_ms": median(raw_warm.clone()),
        "index_count_explain": explain[0],
        "gallery_count_all": gallery, "gallery_count_all_median_ms": median(gallery_ms.clone()),
        "pass_ms": PASS_MS,
        "index_count_pass": median(raw_warm) < PASS_MS,
        "gallery_count_pass": median(gallery_ms) < PASS_MS,
    });
    std::fs::write(run.join("spike05_count_result.json"), serde_json::to_vec_pretty(&result).unwrap()).unwrap();
    println!("SPIKE5 COUNT {}", serde_json::to_string_pretty(&result).unwrap());
}
