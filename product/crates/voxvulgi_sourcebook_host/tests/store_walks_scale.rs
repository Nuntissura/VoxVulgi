//! WP-0363 MT-04 scale store test on the pinned server (set S of decision fixtures; ignored: MT-06
//! runs it in release): 13 subscriptions with 5,164 membership rows published by the engine's own
//! statement text, 21 out-of-reach accounts linked, 456 events and 6,000 placements. Measured: the
//! colour run's save holds (each under 250 ms, A17), its store requests against 4 + ceil(members /
//! 200) per measured subscription and 0.2 per computed event (A17), the run's time (A30), and the
//! page and strip medians of 20 runs with a cell on every past event, once idle and once while a
//! colour run works in the background (A15: 150 and 200 ms in release, 300 and 400 ms in debug).
//! Results go to `WP0363_SCALE_OUT` when set. Folders are left in place.

mod adopt_fixture;
mod calendar_fixture;
mod walks_fixture;

use std::time::{Duration, Instant};

use calendar_fixture::{ctx, event, save_plan, settle, wait, win};
use serde_json::{json, Value};
use voxvulgi_annotations::ItemIdentity;
use voxvulgi_calendar::plans::{new_placement, plan_event_define, plan_placements, PlacementWant};
use voxvulgi_sourcebook_host::{Host, Surface};
use walks_fixture::archiver_fixture::{link, serial, source_of, subject};
use walks_fixture::store_harness::{seed_items, Rig};
use walks_fixture::{items, new_sub, publish, Receipt, Seed};

fn op() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn w(host: &Host, command: &str, input: Value) -> Value {
    win(host, command, input, Host::mutates(command).then(op).as_deref())
}

fn median(mut v: Vec<u64>) -> u64 {
    v.sort_unstable();
    v[v.len() / 2]
}

fn quiet(host: &Host) {
    loop {
        settle(host);
        if voxvulgi_walks::pending_run().is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// 21 out-of-reach accounts: a J1 job whose roster names 21 accounts, brought in through the product.
fn accounts(rig: &Rig, host: &Host) -> Vec<String> {
    let job = adopt_fixture::build(&rig.root.join("jobs"), 0);
    let roster: Vec<Value> = (0..21).map(|i| json!({"handle": format!("scale_account_{i:02}"), "uid": format!("{}", 5000 + i), "type": "fansite"})).collect();
    std::fs::write(job.task_dir.join("assistant_workspace").join("notes").join("x_fansite_registry.json"), json!({"accounts": roster}).to_string()).unwrap();
    let started = calendar_fixture::cal(host, "sourcebook.adopt.preview", json!({"job_root": job.task_dir.to_string_lossy()}), None, Surface::Window).unwrap();
    let preview = wait(host, &started["run_id"]);
    let start = json!({"preview_run_id": preview["run_id"], "report_hash": preview["report"]["report_hash"], "copy_allowed": false, "include_unlisted": false, "book_subject_id": null});
    let run = calendar_fixture::cal(host, "sourcebook.adopt.start", start, Some(&op()), Surface::Window).unwrap();
    assert_eq!(wait(host, &run["run_id"])["state"], "done");
    serde_json::from_value(rig.sql("SELECT VALUE profile_link FROM sb_source WHERE state = 'out_of_reach';", json!({}))[0].clone()).unwrap()
}

#[test]
#[ignore = "set S (decision fixtures): MT-06 runs it in release"]
fn wp0363_scale_set_s() {
    let _serial = serial();
    let rig = Rig::memory("wp0363_scale");
    let (host, _) = rig.host();
    host.start_upkeep();
    let seed = Seed::now();
    // 13 subscriptions, 5,164 membership rows (the spike-8 mirror's size), every 50th item missing.
    let sizes: Vec<usize> = (0..13).map(|i| 5_164 / 13 + usize::from(i < 5_164 % 13)).collect();
    assert_eq!(sizes.iter().sum::<usize>(), 5_164);
    let mut subs = Vec::new();
    for (i, n) in sizes.iter().enumerate() {
        let sub = new_sub(&rig, "youtube", &format!("https://www.youtube.com/@wp0363scale{i:02}/videos"), &format!("scale {i}"), seed.at(-900, 0));
        let list = items("youtube", &format!("scale{i}"), *n, |j| Some(seed.at(-800 + (j % 790) as i32, 0)), &(0..*n).filter(|j| j % 50 == 7).collect::<Vec<_>>());
        publish(&rig, &sub, seed.at(-7, 0), &list, Receipt::Complete);
        subs.push(sub);
    }
    let x = accounts(&rig, &host);
    assert_eq!(x.len(), 21);
    let summer = subject(&host, "person", &[("Scale Summer", true)]);
    let pairs: Vec<(String, String)> = subs.iter().map(|s| source_of(&host, &s.id)).collect();
    let mut all: Vec<(&str, &str)> = pairs.iter().map(|(s, l)| (s.as_str(), l.as_str())).collect();
    all.extend(x.iter().map(|l| ("x", l.as_str())));
    link(&host, &summer, &all, true);
    quiet(&host);
    // 456 events (E5's count) on distinct past days, and 6,000 placements through the planners.
    let rows: Vec<_> = (0..456).map(|i| event(&format!("Scale {i:03}"), seed.day(-10 - i as i32 * 2), &[summer.clone()])).collect();
    for chunk in rows.chunks(voxvulgi_calendar::CHUNK_EVENTS) {
        save_plan(&host, rig.port(), "wp0363.scale.events", || plan_event_define(rig.port(), chunk, &ctx()));
    }
    let pictures = seed_items(&rig, "wp0363-scale", 6_000, true);
    let wants: Vec<PlacementWant> = pictures.iter().enumerate().map(|(i, item)| PlacementWant {
        row: new_placement(&rows[i % rows.len()].event_id, item, "confirmed", "operator", rows[i % rows.len()].earliest_day),
        identity: ItemIdentity { item_id: item.clone(), media_path: Some(format!("D_media/{item}.jpg")), service: None, media_id: None, hash: None, created_at_ms: 1 },
    }).collect();
    for chunk in wants.chunks(voxvulgi_calendar::CHUNK_ROWS) {
        save_plan(&host, rig.port(), "wp0363.scale.placements", || plan_placements(rig.port(), chunk, &ctx()));
    }
    quiet(&host);
    // The colour run of everything (the walks are measured again: their last records).
    let saves_before = rig.traced("sourcebook_save").len();
    let started = Instant::now();
    let check = w(&host, "sourcebook.depth.check", json!({}));
    let run = wait(&host, &check["run_id"]);
    let run_ms = started.elapsed().as_millis() as u64;
    quiet(&host);
    assert_eq!(run["state"], "done", "{run}");
    let report = &run["report"];
    // Only the colour run saves after the quiet point above.
    let holds: Vec<u64> = rig.traced("sourcebook_save")[saves_before..].iter().map(|r| r["hold_ms"].as_u64().unwrap_or(0)).collect();
    let cells = walks_fixture::store_harness::count(&rig, "sb_cell");
    let bound: f64 = sizes.iter().map(|n| 4.0 + (*n as f64 / 200.0).ceil()).sum::<f64>() + 0.2 * cells as f64;
    let requests = report["store_requests"].as_u64().unwrap_or(u64::MAX);
    // Page and strip medians of 20 runs with cells: idle, then while a colour run works.
    let measure = |host: &Host| {
        let (mut pages, mut strips) = (Vec::new(), Vec::new());
        for _ in 0..20 {
            let at = Instant::now();
            let page = w(host, "sourcebook.calendar.page", json!({"subject_id": summer, "show_all": true, "today": seed.today, "limit": 50}));
            pages.push(at.elapsed().as_millis() as u64);
            assert!(page["rows"].is_array());
            let at = Instant::now();
            w(host, "sourcebook.calendar.strip", json!({"subject_id": summer, "show_all": true, "today": seed.today}));
            strips.push(at.elapsed().as_millis() as u64);
        }
        (median(pages), median(strips))
    };
    let (page_idle, strip_idle) = measure(&host);
    let background = w(&host, "sourcebook.depth.check", json!({}));
    let (page_busy, strip_busy) = measure(&host);
    wait(&host, &background["run_id"]);
    quiet(&host);
    let (page_budget, strip_budget) = if cfg!(debug_assertions) { (300, 400) } else { (150, 200) };
    let result = json!({"wp": "WP-0363", "test": "wp0363_scale_set_s", "debug": cfg!(debug_assertions), "subscriptions": 13, "membership_rows": 5_164,
        "out_of_reach": 21, "events": 456, "placements": 6_000, "cells": cells, "run_ms": run_ms, "report": report, "save_holds_max_ms": holds.iter().max(),
        "saves": holds.len(), "store_requests": requests, "store_request_bound": bound, "page_median_idle_ms": page_idle, "strip_median_idle_ms": strip_idle,
        "page_median_busy_ms": page_busy, "strip_median_busy_ms": strip_busy, "budgets_ms": [page_budget, strip_budget]});
    println!("WP0363 SCALE RESULT {}", serde_json::to_string_pretty(&result).unwrap());
    if let Some(out) = std::env::var_os("WP0363_SCALE_OUT") {
        std::fs::write(out, serde_json::to_string_pretty(&result).unwrap()).unwrap();
    }
    assert!(holds.iter().all(|h| *h < 250), "save holds {holds:?}");
    assert!(report["max_hold_ms"].as_u64().unwrap_or(0) < 250, "{report}");
    assert!((requests as f64) <= bound, "{requests} store requests, bound {bound}");
    assert!(page_idle <= page_budget && strip_idle <= strip_budget && page_busy <= page_budget && strip_busy <= strip_budget, "{result}");
}
