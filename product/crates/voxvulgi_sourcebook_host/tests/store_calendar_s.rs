//! WP-0362 remediation (decision mt06-defects: D11, D12, D15) on a store shaped like the proof's
//! profile S, on disk (surrealkv) as the app keeps it: 8,003 library pictures, 7,276 `sb_item` rows,
//! 2,598 book items of Summer (1,082 with an upload day), 5,303 brought-in captures, 466 confirmed
//! events and, after the placement sync and a one-click place of 2,000 pictures, about 3,082
//! placements. Checked: every calendar save holds the save gate under 250 ms (D11, the
//! `sourcebook_save` trace rows); the Brought in shelf leaves out pictures placed on an event (D15);
//! a 50-row page of Summer with Show all answers within 150 ms (D12, median of 11) with the time of
//! each store request of one page. Results go to `WP0362_S_OUT` when set
//! (wp_runs/WP-0362/rem_mt06/mt02/). Folders are left in place (standing rule).

mod archiver_fixture;
mod calendar_fixture;
mod store_harness;

use std::sync::Mutex;
use std::time::Instant;

use archiver_fixture::{serial, subject};
use calendar_fixture::*;
use serde_json::{json, Value};
use store_harness::{insert, start_server, test_dir, Rig};
use voxvulgi_calendar::plans::plan_event_define;
use voxvulgi_kernel::when::{add_days, epoch_ms_of};
use voxvulgi_kernel::{StoreError, StorePort};

const TODAY: u32 = 20_261_205;

/// A store port that times each request (the first 70 characters of its statement).
struct Timed<'a>(&'a dyn StorePort, Mutex<Vec<(String, u64)>>);

impl StorePort for Timed<'_> {
    fn read(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        let started = Instant::now();
        let out = self.0.read(sql, params);
        self.1.lock().unwrap().push((sql.chars().take(70).collect(), started.elapsed().as_micros() as u64));
        out
    }
    fn commit(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        self.0.commit(sql, params)
    }
    fn define(&self, statements: &[&str]) -> Result<(), StoreError> {
        self.0.define(statements)
    }
    fn with_engine_write_lock(&self, work: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError> {
        self.0.with_engine_write_lock(work)
    }
}

fn median(mut v: Vec<u64>) -> u64 {
    v.sort_unstable();
    v[v.len() / 2]
}

fn calendar_holds(rig: &Rig, command: &str) -> Vec<u64> {
    rig.traced("sourcebook_save").iter().filter(|r| r["command"].as_str() == Some(command)).map(|r| r["hold_ms"].as_u64().unwrap_or(0)).collect()
}

#[test]
fn wp0362_s_shaped_holds_shelf_and_page() {
    let _serial = serial();
    let root = test_dir("wp0362_s_shaped");
    let rig = Rig::connect(start_server(&root, "surrealkv:store"), root);
    let (host, _) = rig.host();
    host.start_upkeep();
    let started = Instant::now();
    let summer = subject(&host, "person", &[("Summer", true)]);
    // UUID item ids, as the engine keys library items (each read then tries both key forms).
    let items: Vec<String> = (0..8_003).map(|i| format!("5e5e0000-0000-4000-8000-{i:012x}")).collect();
    let library: Vec<Value> = items.iter().enumerate().map(|(i, id)| store_harness::item(id, 1_700_000_000_000 - i as i64 * 1_000, &format!("D_media/{id}.jpg"), false)).collect();
    insert(&rig, "library_item", &library);
    let flags: Vec<Value> = items.iter().take(7_276).enumerate()
        .map(|(i, id)| json!({"id": id, "item_id": id, "hash": format!("{i:064x}"), "hidden_everywhere": false, "removed": false, "rev": 1})).collect();
    insert(&rig, "sb_item", &flags);
    // Events every third day from 2022-01-01 (465, the last 2025-10-26) and one on 2025-12-01; all
    // confirmed and past, so the first page holds dec1 and its 2,000 pictures, as on profile S.
    let day = |i: usize| add_days(20_220_101, 3 * i as i32);
    let mut rows: Vec<_> = (0..465).map(|i| event(&format!("Summer event {i:03}"), day(i), std::slice::from_ref(&summer))).collect();
    rows.push(event("Summer dec1", 20_251_201, std::slice::from_ref(&summer)));
    let dec1 = rows[465].event_id.clone();
    for chunk in rows.chunks(voxvulgi_calendar::CHUNK_EVENTS) {
        save_plan(&host, rig.port(), "wp0362.s.events", || plan_event_define(rig.port(), chunk, &ctx()));
    }
    // 2,598 book items of Summer from item 3,000 on: 1,082 uploaded at noon Seoul on an event's day.
    let book: Vec<Value> = items[3_000..5_598].iter().enumerate().map(|(i, id)| {
        let upload = (i < 1_082).then(|| epoch_ms_of(day(i % 465), 12 * 60, 540));
        json!({"id": format!("{summer}.{id}"), "subject_id": summer, "item_id": id, "basis": {"sources": ["s1"], "group_sources": [], "added": false}, "in_book": true,
            "hidden_in_book": false, "book_when_ms": upload.unwrap_or(1_700_000_000_000), "when_basis": if upload.is_some() { "upload" } else { "download" },
            "upload_at_ms": upload, "item_created_at_ms": 1_700_000_000_000_i64, "rev": 1, "field_save": {}})
    }).collect();
    insert(&rig, "sb_book_item", &book);
    // 5,303 captures of one brought-in batch: items 0 .. 5,303 on 30 claimed days.
    let batch = "b".repeat(64);
    let captures: Vec<Value> = items[..5_303].iter().enumerate().map(|(i, id)| {
        let capture = format!("{i:064x}");
        json!({"id": capture, "capture_id": capture, "batch_id": batch, "scrape_id": format!("{i:064x}"), "item_id": id, "lanes": ["kept"], "lane": "kept",
            "type": "jpg", "size": 10, "how": "link", "claims_json": "[]", "claims_dropped": 0, "claim_day": 20_250_101 + (i % 30) as u32,
            "claim_day_basis": "event_date", "listed": true, "ledger_hash_differs": false, "rev": 1})
    }).collect();
    insert(&rig, "sb_capture", &captures);
    let seed_ms = started.elapsed().as_millis() as u64;
    let shelf_before = cmd_days(&host, &batch);
    // D11: the placement sync of Summer's book, then a one-click place of 2,000 pictures on dec1.
    let sync = win(&host, "sourcebook.calendar.sync", json!({"subject_id": summer}), Some(&new_op()));
    let synced = wait(&host, &sync["run_id"]);
    settle(&host);
    let placed = write(&host, "sourcebook.calendar.placement.set", json!({"event_id": dec1, "action": "place", "item_ids": items[..2_000].to_vec()}));
    assert_eq!(placed["changed"], 2_000, "{placed}");
    settle(&host);
    let placements = store_harness::count(&rig, "sb_placement");
    let (sync_holds, place_holds) = (calendar_holds(&rig, "sourcebook.calendar.sync"), calendar_holds(&rig, "sourcebook.calendar.placement.set"));
    // D15: the shelf leaves out the 2,000 placed pictures (all of them captures of the batch).
    let shelf_after = cmd_days(&host, &batch);
    let page = win(&host, "sourcebook.adopt.page", json!({"batch_id": batch, "lane": "kept", "day": null, "cursor": null, "limit": 400}), None);
    let placed_ids: std::collections::BTreeSet<&str> = items[..2_000].iter().map(String::as_str).collect();
    assert!(page["rows"].as_array().unwrap().iter().all(|r| !placed_ids.contains(r["item_id"].as_str().unwrap())), "a placed picture on the shelf");
    // D12: the 50-row page of Summer with Show all (host and direct, medians of 11).
    let mut pages = Vec::new();
    for _ in 0..11 {
        let t = Instant::now();
        let answer = win(&host, "sourcebook.calendar.page", json!({"subject_id": summer, "show_all": true, "today": TODAY, "limit": 50}), None);
        pages.push(t.elapsed().as_millis() as u64);
        assert_eq!(answer["rows"].as_array().unwrap().len(), 50);
        let first = &answer["rows"][0];
        assert_eq!((first["event_id"].as_str(), first["pictures"].as_u64(), first["hidden"].as_u64(), first["tiles"].as_array().map(Vec::len)), (Some(dec1.as_str()), Some(2_000), Some(0), Some(4)), "dec1 first, its counts read once per item");
    }
    let req: voxvulgi_calendar::reads::PageRequest = serde_json::from_value(json!({"subject_id": summer, "show_all": true, "today": TODAY, "limit": 50})).unwrap();
    let mut direct = Vec::new();
    let mut requests = Vec::new();
    for _ in 0..11 {
        let timed = Timed(rig.port(), Mutex::new(Vec::new()));
        let t = Instant::now();
        let answer = voxvulgi_calendar::reads::calendar_page(&timed, &req).unwrap();
        direct.push(t.elapsed().as_millis() as u64);
        assert_eq!(answer["rows"].as_array().unwrap().len(), 50);
        requests = timed.1.into_inner().unwrap();
    }
    let (page_ms, direct_ms) = (median(pages), median(direct));
    let result = json!({"wp": "WP-0362", "test": "wp0362_s_shaped_holds_shelf_and_page", "engine": "surrealkv", "seed_ms": seed_ms,
        "library_items": 8_003, "sb_item": 7_276, "book_items": 2_598, "captures": 5_303, "events": 466, "placements": placements,
        "sync": synced["report"], "sync_holds_ms": sync_holds, "place_holds_ms": place_holds,
        "shelf_total_before": shelf_before, "shelf_total_after": shelf_after,
        "page_50_median_ms": page_ms, "page_direct_median_ms": direct_ms,
        "page_requests_us": requests.iter().map(|(s, us)| json!({"sql": s, "us": us})).collect::<Vec<_>>()});
    println!("WP0362 S RESULT {}", serde_json::to_string_pretty(&result).unwrap());
    if let Some(out) = std::env::var_os("WP0362_S_OUT") {
        std::fs::write(out, serde_json::to_string_pretty(&result).unwrap()).unwrap();
    }
    assert!(sync_holds.len() >= 2 && place_holds.len() >= 2, "sync {sync_holds:?}, place {place_holds:?}");
    assert!(sync_holds.iter().chain(&place_holds).all(|h| *h < 250), "holds: sync {sync_holds:?}, place {place_holds:?}");
    // Every placed picture (the 2,000 and the synced book items 3,000 to 4,081) is a capture.
    assert_eq!(shelf_before - shelf_after, placements, "the placed pictures leave the shelf");
    // The 150 ms budget is the release app's (A11 on profile S); a debug test build decodes several
    // times slower, so it is checked at 300 there (run with --release for the budget itself).
    let budget = if cfg!(debug_assertions) { 300 } else { 150 };
    assert!(page_ms <= budget, "page {page_ms} ms (direct {direct_ms} ms), budget {budget} ms");
}

/// The shelf's picture count of the kept lane.
fn cmd_days(host: &voxvulgi_sourcebook_host::Host, batch: &str) -> u64 {
    win(host, "sourcebook.adopt.days", json!({"batch_id": batch, "lane": "kept"}), None)["total"].as_u64().unwrap()
}
