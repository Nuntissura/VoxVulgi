//! WP-0359 MT-02 S3: the gallery page plan proof on a 163,108-row synthetic store (surrealkv on
//! the pinned server) before the query is wired: EXPLAIN of every statement each plan sends, and
//! the first page of All, Pictures and Videos timed on a server started fresh for the run, then
//! warm (budget: 1,000 ms per view; rows-first, the full rows of the tiles in view timed apart),
//! and the build time of idx_sb_library_kind_ext on the 163,108 rows (decision d1: under 5 s).
//!
//! Ignored by default; run explicitly with the work folder set (no drive letter in this source):
//!   VOXVULGI_WP0359_WORK_DIR=<folder> cargo test -p voxvulgi_sourcebook_host --test gallery_fixture -- --ignored --nocapture
//! The store is built once under `<work>/s3_fixture` (marker `built.json`) and left in place.

mod store_harness;

use std::path::PathBuf;
use std::time::Instant;

use serde_json::{json, Value};
use store_harness::{call, insert, start_server, Rig};

const ROWS: usize = 163_108;
const VIDEOS: usize = 162_896;
const SIX_YEARS_MS: i64 = 6 * 365 * 86_400_000;
const BASE: i64 = 1_600_000_000_000;
const BUDGET_MS: u64 = 1_000;

fn work_dir() -> PathBuf {
    let dir = std::env::var_os("VOXVULGI_WP0359_WORK_DIR").expect("set VOXVULGI_WP0359_WORK_DIR to the proof work folder");
    let dir = PathBuf::from(dir);
    assert!(dir.is_absolute(), "VOXVULGI_WP0359_WORK_DIR must be absolute");
    dir
}

/// A small deterministic generator (no extra dependency).
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }
    fn uuid(&mut self) -> String {
        let a = self.next() << 31 ^ self.next();
        let b = self.next() << 31 ^ self.next();
        let hex = format!("{:016x}{:016x}", a, b);
        format!("{}-{}-4{}-a{}-{}", &hex[0..8], &hex[8..12], &hex[13..16], &hex[17..20], &hex[20..32])
    }
}

/// Rows oldest first: index 0 is the one picture (worst case for a newest-first walk); then
/// videos; the last 211 are audio or other files; 1 % are not available.
fn build(rig: &Rig) -> Value {
    let mut rng = Lcg(0x5359_0359);
    let started = Instant::now();
    let mut rows = Vec::with_capacity(ROWS);
    let mut lineage = Vec::new();
    let mut identity = Vec::new();
    let mut counts = json!({"image": 0, "video": 0, "audio": 0, "other": 0, "unavailable": 0});
    for i in 0..ROWS {
        let id = rng.uuid();
        let ms = BASE + (i as i64 * SIX_YEARS_MS) / ROWS as i64;
        let (path, kind) = if i == 0 {
            (format!("D_media/pictures/{id}.jpg"), "image")
        } else if i <= VIDEOS {
            (format!("D_media/videos/{id}.{}", if i % 2 == 0 { "mkv" } else { "mp4" }), "video")
        } else if i % 2 == 0 {
            (format!("D_media/audio/{id}.mp3"), "audio")
        } else {
            (format!("D_media/other/{id}.srt"), "other")
        };
        let mut row = store_harness::item(&id, ms, &path, kind == "video");
        if kind == "audio" { row["audio_codec"] = json!("mp3"); }
        if kind == "image" { row["width"] = json!(4000); row["height"] = json!(3000); }
        let available = i == 0 || rng.next() % 100 != 0;
        if !available {
            row["file_status"] = json!("operator_deleted");
            counts["unavailable"] = json!(counts["unavailable"].as_u64().unwrap() + 1);
        } else {
            counts[kind] = json!(counts[kind].as_u64().unwrap() + 1);
        }
        if i % 2 == 1 {
            lineage.push(json!({"id": id, "item_id": id, "service": "youtube", "origin_kind": "single", "work_track": "video", "item_created_at_ms": ms}));
            identity.push(json!({"id": format!("youtube__m{i}"), "library_item_id": id, "service": "youtube", "media_id": format!("m{i}"),
                "canonical_url": format!("https://example.invalid/watch?v=m{i}")}));
        }
        rows.push(row);
    }
    insert(rig, "library_item", &rows);
    insert(rig, "library_download_lineage", &lineage);
    insert(rig, "media_source_identity", &identity);
    json!({"rows": ROWS, "lineage_rows": lineage.len(), "identity_rows": identity.len(), "available_by_kind": counts,
        "build_ms": started.elapsed().as_millis() as u64})
}

fn page_timing(host: &voxvulgi_sourcebook_host::Host, view: &str) -> Value {
    let started = Instant::now();
    let page = call(host, "sourcebook.gallery.page", json!({"view": view, "cursor": null, "limit": 200}), None).unwrap();
    let wall = started.elapsed().as_millis() as u64;
    json!({"view": view, "plan": page["plan"], "rows": page["rows"].as_array().unwrap().len(), "chunks": page["chunks"],
        "scanned": page["scanned"], "elapsed_ms": page["elapsed_ms"], "wall_ms": wall, "next_cursor": !page["next_cursor"].is_null()})
}

#[test]
#[ignore]
fn wp0359_s3_gallery_plan_proof() {
    let run = work_dir().join("s3_fixture");
    std::fs::create_dir_all(&run).unwrap();
    let marker = run.join("built.json");
    let built: Value = if marker.is_file() {
        serde_json::from_slice(&std::fs::read(&marker).unwrap()).unwrap()
    } else {
        let rig = Rig::connect(start_server(&run, "surrealkv:fixture_store"), run.clone());
        let built = build(&rig);
        // No schema step here: the first start below builds idx_sb_library_kind_ext, timed.
        std::fs::write(&marker, serde_json::to_vec_pretty(&built).unwrap()).unwrap();
        built
    };
    println!("fixture: {built}");
    // A server started fresh for the run on the built store.
    let started = Instant::now();
    let rig = Rig::connect(start_server(&run, "surrealkv:fixture_store"), run.clone());
    let server_ready_ms = started.elapsed().as_millis() as u64;
    let (host, schema) = rig.host();
    let mut explains = Vec::new();
    for (plan, statement, params) in voxvulgi_sourcebook_host::plan_statements() {
        let explain = rig.sql(&format!("{} EXPLAIN;", statement.trim_end_matches(';')), params);
        let text = explain[0].to_string();
        explains.push(json!({"plan": plan, "statement": statement, "explain": explain[0],
            "index_scan": text.contains("IndexScan"), "sort": text.contains("\"Sort\""),
            "kind_index": text.contains("idx_sb_library_kind_ext")}));
    }
    let fresh: Vec<Value> = ["all", "pictures", "videos"].iter().map(|view| page_timing(&host, view)).collect();
    let warm: Vec<Value> = (0..3).flat_map(|_| ["all", "pictures", "videos"].iter().map(|view| page_timing(&host, view)).collect::<Vec<_>>()).collect();
    // Full rows for the tiles in view (24) and for the viewer (1): sourcebook.gallery.rows.
    let all_page = call(&host, "sourcebook.gallery.page", json!({"view": "all", "limit": 48}), None).unwrap();
    let view_ids: Vec<Value> = all_page["rows"].as_array().unwrap().iter().take(24).map(|r| r["id"].clone()).collect();
    let full_rows: Vec<Value> = [24usize, 1, 24].iter().map(|n| {
        let ids: Vec<Value> = view_ids.iter().take(*n).cloned().collect();
        let started = Instant::now();
        let rows = call(&host, "sourcebook.gallery.rows", json!({"item_ids": ids}), None).unwrap();
        json!({"ids": n, "elapsed_ms": rows["elapsed_ms"], "wall_ms": started.elapsed().as_millis() as u64, "returned": rows["rows"].as_array().unwrap().len()})
    }).collect();
    let small_first_page = json!({"limit": 48, "elapsed_ms": all_page["elapsed_ms"], "scanned": all_page["scanned"]});
    let counts: Vec<Value> = ["all", "pictures", "videos"].iter().map(|view| {
        // The first call may answer `exact: false` while the census walks; ask again until exact.
        let started = Instant::now();
        let mut calls = Vec::new();
        loop {
            let count = call(&host, "sourcebook.gallery.count", json!({"view": view}), None).unwrap();
            let exact = count["exact"] == true;
            calls.push(count);
            if exact || calls.len() >= 30 { break; }
        }
        let last = calls.last().unwrap().clone();
        json!({"view": view, "count": last, "calls": calls, "wall_ms": started.elapsed().as_millis() as u64})
    }).collect();
    let max_fresh = fresh.iter().map(|t| t["elapsed_ms"].as_u64().unwrap()).max().unwrap();
    let max_warm = warm.iter().map(|t| t["elapsed_ms"].as_u64().unwrap()).max().unwrap();
    let result = json!({
        "wp": "WP-0359", "step": "MT-02 S3", "fixture": built, "server_ready_ms": server_ready_ms,
        "schema_elapsed_ms": schema.elapsed_ms, "kind_index_ms": schema.kind_index_ms, "defined": schema.defined,
        "full_rows": full_rows, "small_first_page": small_first_page, "explain": explains, "first_page_fresh": fresh, "first_page_warm": warm,
        "counts": counts, "budget_ms": BUDGET_MS, "max_fresh_ms": max_fresh, "max_warm_ms": max_warm,
        "pass": max_fresh <= BUDGET_MS && max_warm <= BUDGET_MS,
    });
    std::fs::write(run.join("s3_result.json"), serde_json::to_vec_pretty(&result).unwrap()).unwrap();
    println!("S3 RESULT {}", serde_json::to_string_pretty(&result).unwrap());
    for entry in &explains {
        assert_eq!(entry["index_scan"], true, "{entry}");
        assert_eq!(entry["sort"], false, "{entry}");
    }
    assert!(max_fresh <= BUDGET_MS && max_warm <= BUDGET_MS, "first page over budget: fresh {max_fresh} ms, warm {max_warm} ms");
    assert!(schema.kind_index_ms < 5_000, "idx_sb_library_kind_ext built in {} ms", schema.kind_index_ms);
    let all = &counts[0]["count"]["total"];
    let sum = counts[1]["count"]["total"].as_u64().unwrap() + counts[2]["count"]["total"].as_u64().unwrap();
    assert_eq!(all.as_u64(), Some(sum), "All = Pictures + Videos");
}
