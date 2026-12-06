//! WP-0362 MT-04 scale store tests on the pinned server (A11, A12, A33; decisions schema,
//! pacing-and-saves): every page, strip and filter statement of `voxvulgi_calendar::reads` is an index
//! scan without Sort (EXPLAIN on 4.0.1); 1,000 events on one day page each once by the keyset cursor; at
//! 456 events and 6,000 placements a 50-row page answers within 150 ms and the strip within 200 ms
//! (medians); an E5-shaped import (456 registry rows split 182/184/90 and 43 index rows), the bulk
//! confirm of the 182 and a one-click place of a 2,000-item group keep at most 12 store requests per
//! imported event and 3 per placement (a counting proxy in front of the server, as WP-0365's) and every
//! save holds the gate under 250 ms (the `sourcebook_save` trace rows). Results go to
//! `WP0362_SCALE_OUT` when set (wp_runs/WP-0362/mt04/). Folders are left in place (standing rule).

mod archiver_fixture;
mod calendar_fixture;
mod store_harness;

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use archiver_fixture::{serial, subject};
use calendar_fixture::*;
use serde_json::{json, Value};
use store_harness::{start_server, test_dir, Rig};
use voxvulgi_annotations::ItemIdentity;
use voxvulgi_calendar::plans::{new_placement, plan_event_define, plan_placements, PlacementWant};
use voxvulgi_engine::paths::AppPaths;
use voxvulgi_engine::surreal_trial::SurrealTrial;
use voxvulgi_sourcebook_host::Host;

const TODAY: u32 = 20_261_205;

/// A TCP proxy in front of the pinned server that counts `/rpc` requests (WP-0365's counting port).
fn counting_proxy(target: u16, count: Arc<AtomicU64>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for client in listener.incoming().flatten() {
            let count = Arc::clone(&count);
            std::thread::spawn(move || {
                let Ok(server) = TcpStream::connect(("127.0.0.1", target)) else { return };
                let (mut back_from, mut back_to) = (server.try_clone().unwrap(), client.try_clone().unwrap());
                let back = std::thread::spawn(move || {
                    let _ = std::io::copy(&mut back_from, &mut back_to);
                    let _ = back_to.shutdown(Shutdown::Write);
                });
                let (mut client, mut server) = (client, server);
                let (needle, mut carry, mut buf) = (b"POST /rpc ", Vec::new(), vec![0u8; 65_536]);
                loop {
                    let n = match client.read(&mut buf) { Ok(0) | Err(_) => break, Ok(n) => n };
                    carry.extend_from_slice(&buf[..n]);
                    count.fetch_add(carry.windows(needle.len()).filter(|w| w == needle).count() as u64, Ordering::SeqCst);
                    carry = carry[carry.len().saturating_sub(needle.len() - 1)..].to_vec();
                    if server.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
                let _ = server.shutdown(Shutdown::Write);
                let _ = back.join();
            });
        }
    });
    port
}

/// A rig whose store reaches the server only through the counting proxy, and the direct store with
/// its own profile folder (the budgets are timed without the proxy, as WP-0365's were).
fn counted_rig(name: &str) -> (Rig, Arc<AtomicU64>, Arc<SurrealTrial>, AppPaths) {
    let root = test_dir(name);
    let Rig { server, root, paths, store: direct, .. } = Rig::connect(start_server(&root, "memory"), root);
    let endpoint: Value = serde_json::from_slice(&std::fs::read(paths.base_dir.join("surreal_trial_endpoint.json")).unwrap()).unwrap();
    let count = Arc::new(AtomicU64::new(0));
    let proxied = counting_proxy(server.port, Arc::clone(&count));
    let profile = root.join("counted_profile");
    std::fs::create_dir_all(profile.join("config")).unwrap();
    std::fs::write(profile.join("surreal_trial_endpoint.json"), json!({"port": proxied, "token": endpoint["token"], "nonce": endpoint["nonce"]}).to_string()).unwrap();
    let store = Arc::new(SurrealTrial::connect(&profile).expect("SurrealTrial::connect through the proxy"));
    (Rig { server, root, paths: AppPaths::new(profile), store, traces: Arc::default() }, count, direct, paths)
}

/// `n` events through the planners in saves of 50 (the import's chunk), on `day_of(i)`.
fn seed_events(host: &Host, rig: &Rig, n: usize, subjects: &[String], day_of: impl Fn(usize) -> u32) -> Vec<String> {
    let rows: Vec<_> = (0..n).map(|i| event(&format!("Event {i:05}"), day_of(i), subjects)).collect();
    for chunk in rows.chunks(voxvulgi_calendar::CHUNK_EVENTS) {
        save_plan(host, rig.port(), "wp0362.scale.events", || plan_event_define(rig.port(), chunk, &ctx()));
    }
    rows.into_iter().map(|r| r.event_id).collect()
}

fn median(mut v: Vec<u64>) -> u64 {
    v.sort_unstable();
    v[v.len() / 2]
}

#[test]
fn wp0362_index_scans_and_one_day_paging() {
    let _serial = serial();
    let rig = Rig::memory("wp0362_one_day");
    let (host, _) = rig.host();
    let summer = "22222222-2222-4222-8222-222222222222".to_owned();
    let ids = seed_events(&host, &rig, 1_000, &[summer.clone()], |_| 20_260_404);
    // EXPLAIN on the pinned server (A11): index scans without Sort.
    let mut explains = Vec::new();
    for (name, statement, params) in voxvulgi_calendar::reads::plan_statements() {
        let explain = rig.sql(&format!("{} EXPLAIN;", statement.trim_end_matches(';')), params);
        let text = explain[0].to_string();
        explains.push(json!({"plan": name, "explain": explain[0]}));
        assert!(text.contains("Index"), "{name}: {text}");
        assert!(!text.contains("\"Sort\"") && !text.contains("TableScan") && !text.contains("Iterate Table"), "{name}: {text}");
    }
    // Keyset paging over 1,000 events of one day: each once (A11), with and without a subject.
    for subject in [None, Some(summer.as_str())] {
        let mut walked = Vec::new();
        let mut cursor = Value::Null;
        loop {
            let page = win(&host, "sourcebook.calendar.page", json!({"subject_id": subject, "show_all": true, "today": TODAY, "cursor": cursor, "limit": 100}), None);
            walked.extend(page["rows"].as_array().unwrap().iter().map(|r| r["event_id"].as_str().unwrap().to_owned()));
            if page["next"].is_null() {
                break;
            }
            cursor = page["next"].clone();
        }
        let unique: BTreeSet<&String> = walked.iter().collect();
        assert_eq!((walked.len(), unique.len()), (1_000, 1_000), "{subject:?}");
        assert_eq!(unique, ids.iter().collect(), "{subject:?}");
    }
    if let Some(out) = std::env::var_os("WP0362_EXPLAIN_OUT") {
        std::fs::write(out, serde_json::to_string_pretty(&json!({"explain": explains})).unwrap()).unwrap();
    }
}

/// An E5-shaped event registry and index (456 rows split 182/184/90 on distinct days, 43 index rows:
/// 39 on registry days, 2 dated by a label token, 2 not events) under `root`.
fn build_e5(root: &std::path::Path) -> std::path::PathBuf {
    let task = root.join("task_wp0362_hostjob_e5");
    let (notes, logs) = (task.join("assistant_workspace").join("notes"), task.join("logs"));
    std::fs::create_dir_all(&notes).unwrap();
    std::fs::create_dir_all(&logs).unwrap();
    let day = |i: usize| { let d = voxvulgi_kernel::when::add_days(20_240_101, i as i32); format!("{}-{:02}-{:02}", d / 10_000, d / 100 % 100, d % 100) };
    let mut text = String::new();
    for i in 0..456 {
        let (source, status, kind, en) = if i < 182 { ("authority", "labelled", "fansign", format!("Fansign {i}")) }
            else if i < 366 { ("caption", "labelled", "public_sns", String::new()) } else { ("none", "needs_label", "unlabeled_photo_cluster", String::new()) };
        text.push_str(&format!("{}\n", json!({"event_id": format!("evt_{i:05}"), "date_start": day(i), "date_end": day(i), "era": "e5", "event_type": kind,
            "title_kr": if source == "caption" { format!("캡션 {i}") } else { String::new() }, "title_en": en, "venue": "", "city": "", "have_photos": true,
            "photo_count": 3, "n_fansites": 1, "fansites": ["f"], "caption_sample": "c", "label_status": status, "label_source": source,
            "source_evidence": [], "coverage_status": "partial"})));
    }
    std::fs::write(notes.join("event_registry.jsonl"), text).unwrap();
    let mut index = String::new();
    for i in 0..43 {
        let row = match i {
            0..=38 => json!({"event_id": format!("idx_{i}"), "event_date": day(i * 3), "event_label": format!("label {i}"), "event_type": "fansign"}),
            39 | 40 => json!({"event_id": format!("idx_{i}"), "event_date": null, "event_label": format!("{} fan meeting", &day(i * 5).replace('-', "")[2..]), "event_type": "fan_meeting"}),
            _ => json!({"event_id": format!("idx_{i}"), "event_date": null, "event_label": format!("not an event {i}"), "event_type": "inventory"}),
        };
        index.push_str(&format!("{row}\n"));
    }
    std::fs::write(logs.join("task_wp0362_hostjob_e5.public_event_index.jsonl"), index).unwrap();
    task
}

#[test]
fn wp0362_scale_requests_holds_and_budgets() {
    let _serial = serial();
    let (rig, requests, direct, direct_paths) = counted_rig("wp0362_scale");
    let (host, _) = rig.host();
    host.start_upkeep();
    let summer = subject(&host, "person", &[("Summer", true)]);
    let job = build_e5(&rig.root.join("jobs"));
    let preview = run_done(&host, "sourcebook.calendar.import.preview", json!({"job_root": job.to_string_lossy(), "subject_id": summer}), None);
    // Import of 456 events plus 43 index rows: at most 12 store requests per imported event (A33).
    let before = requests.load(Ordering::SeqCst);
    let started = Instant::now();
    let run = win(&host, "sourcebook.calendar.import.start", json!({"preview_run_id": preview["run_id"], "report_hash": preview["report"]["report"]["report_hash"],
        "subject_id": summer}), Some(&new_op()));
    let done = wait(&host, &run["run_id"]);
    let (import_requests, import_ms) = (requests.load(Ordering::SeqCst) - before, started.elapsed().as_millis() as u64);
    assert_eq!(done["report"]["written"]["events"], 456, "{done}");
    assert!(import_requests <= 12 * 456, "{import_requests} store requests for 456 events");
    // Bulk confirm of the 182.
    let started = Instant::now();
    let bulk = write(&host, "sourcebook.calendar.event.confirm", json!({"import_id": run["import_id"], "label_basis": "authority", "confirmed": true}));
    wait(&host, &bulk["run_id"]);
    let confirm_ms = started.elapsed().as_millis() as u64;
    settle(&host);
    // One-click place of a 2,000-item group on a confirmed event: at most 3 requests per placement.
    let event: String = serde_json::from_value(rig.sql("SELECT VALUE event_id FROM sb_event WHERE confirm_state = 'confirmed' LIMIT 1;", json!({}))[0][0].clone()).unwrap();
    let items = store_harness::seed_items(&rig, "wp0362-place", 2_000, true);
    let before = requests.load(Ordering::SeqCst);
    let started = Instant::now();
    let placed = write(&host, "sourcebook.calendar.placement.set", json!({"event_id": event, "action": "place", "item_ids": items}));
    if !placed["run_id"].is_null() {
        wait(&host, &placed["run_id"]);
    }
    let (place_requests, place_ms) = (requests.load(Ordering::SeqCst) - before, started.elapsed().as_millis() as u64);
    assert_eq!(store_harness::count(&rig, "sb_placement"), 2_000);
    assert!(place_requests <= 3 * 2_000, "{place_requests} store requests for 2,000 placements");
    // Every save of the calendar held the gate under 250 ms (A33).
    let holds: Vec<u64> = rig.traced("sourcebook_save").iter().filter(|r| r["command"].as_str().is_some_and(|c| c.starts_with("sourcebook.calendar")))
        .map(|r| r["hold_ms"].as_u64().unwrap_or(0)).collect();
    assert!(!holds.is_empty() && holds.iter().all(|h| *h < 250), "save holds {holds:?}");
    // 6,000 placements (4,000 more through the planners), then the page and strip budgets (A11, A12).
    let more = store_harness::seed_items(&rig, "wp0362-more", 4_000, true);
    let events: Vec<String> = serde_json::from_value(rig.sql("SELECT VALUE event_id FROM sb_event WHERE confirm_state = 'confirmed';", json!({}))[0].clone()).unwrap();
    let wants: Vec<PlacementWant> = more.iter().enumerate().map(|(i, item)| PlacementWant {
        row: new_placement(&events[i % events.len()], item, "confirmed", "operator", 20_250_101),
        identity: ItemIdentity { item_id: item.clone(), media_path: Some(format!("D_media/{item}.jpg")), service: None, media_id: None, hash: None, created_at_ms: 1 },
    }).collect();
    for chunk in wants.chunks(voxvulgi_calendar::CHUNK_ROWS) {
        save_plan(&host, rig.port(), "wp0362.scale.placements", || plan_placements(rig.port(), chunk, &ctx()));
    }
    assert_eq!(store_harness::count(&rig, "sb_placement"), 6_000);
    // Budgets through a host on the direct connection (same store, no proxy in between).
    settle(&host);
    let port: Arc<SurrealTrial> = Arc::clone(&direct);
    let (host, _) = Host::schema_step_with_report(direct, &direct_paths, voxvulgi_sourcebook_host::ProfileKind::Headless, rig.trace_sink(),
        voxvulgi_sourcebook_host::REPAIR_BUDGET).unwrap();
    let (mut pages, mut strips) = (Vec::new(), Vec::new());
    for _ in 0..11 {
        let started = Instant::now();
        let page = win(&host, "sourcebook.calendar.page", json!({"subject_id": summer, "show_all": true, "today": TODAY, "limit": 50}), None);
        pages.push(started.elapsed().as_millis() as u64);
        assert_eq!(page["rows"].as_array().unwrap().len(), 50);
        let started = Instant::now();
        let strip = win(&host, "sourcebook.calendar.strip", json!({"subject_id": summer, "show_all": true, "today": TODAY}), None);
        strips.push(started.elapsed().as_millis() as u64);
        assert!(strip["years"].as_array().unwrap().len() <= 30);
        assert!(strip["years"].to_string().contains("\"colour\":null"), "colour null everywhere: {strip}");
    }
    let (page_ms, strip_ms) = (median(pages), median(strips));
    // The same reads called directly on the store (no registry, host or dispatch): the host's share.
    let page_req: voxvulgi_calendar::reads::PageRequest = serde_json::from_value(json!({"subject_id": summer, "show_all": true, "today": TODAY, "limit": 50})).unwrap();
    let strip_req: voxvulgi_calendar::reads::StripRequest = serde_json::from_value(json!({"subject_id": summer, "show_all": true, "today": TODAY})).unwrap();
    let (mut direct_pages, mut direct_strips) = (Vec::new(), Vec::new());
    for _ in 0..11 {
        let started = Instant::now();
        voxvulgi_calendar::reads::calendar_page(port.as_ref(), &page_req).unwrap();
        direct_pages.push(started.elapsed().as_millis() as u64);
        let started = Instant::now();
        voxvulgi_calendar::reads::strip(port.as_ref(), &strip_req).unwrap();
        direct_strips.push(started.elapsed().as_millis() as u64);
    }
    let (direct_page_ms, direct_strip_ms) = (median(direct_pages), median(direct_strips));
    let result = json!({"wp": "WP-0362", "test": "wp0362_scale_requests_holds_and_budgets", "events": 456, "placements": 6_000,
        "import_requests": import_requests, "import_ms": import_ms, "requests_per_event": import_requests as f64 / 456.0, "confirm_182_ms": confirm_ms,
        "place_requests": place_requests, "place_ms": place_ms, "requests_per_placement": place_requests as f64 / 2_000.0,
        "max_hold_ms": holds.iter().max(), "page_50_median_ms": page_ms, "strip_median_ms": strip_ms,
        "reads_calendar_page_direct_median_ms": direct_page_ms, "reads_strip_direct_median_ms": direct_strip_ms});
    println!("WP0362 SCALE RESULT {}", serde_json::to_string_pretty(&result).unwrap());
    if let Some(out) = std::env::var_os("WP0362_SCALE_OUT") {
        std::fs::write(out, serde_json::to_string_pretty(&result).unwrap()).unwrap();
    }
    assert!(page_ms <= 150 && strip_ms <= 200, "page {page_ms} ms, strip {strip_ms} ms");
}
