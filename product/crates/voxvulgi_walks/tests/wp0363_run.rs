//! WP-0363 A10, A11, A17, A18 (run part), A19 and the reads and commands of interface.commands,
//! over a fake store and a fake host (decisions whose-sources, which-events, storage, colour-run,
//! pacing-and-saves). Tests that use the process-wide queue run one at a time (`serial`) and share
//! no subject id (each uses its own id space).

mod support;

use std::collections::BTreeSet;
use std::sync::atomic::Ordering;

use serde_json::{json, Value};
use support::*;
use voxvulgi_kernel::{CancelFlag, ErrorCode};
use voxvulgi_walks::*;

fn ids(values: &[String]) -> Vec<String> {
    values.to_vec()
}

/// request + wait; answers (run id, result).
fn run(host: &'static FakeHost, r: Request) -> (String, Result<Value, (voxvulgi_kernel::SbError, Value)>) {
    let id = request(host, r).expect("a colour run");
    let result = host.wait(&id);
    (id, result)
}

/// Works off whatever a test left in the process-wide queue.
fn drain(host: &'static FakeHost) {
    host.busy_left.store(0, Ordering::SeqCst);
    host.port.fail_after.store(u64::MAX, Ordering::SeqCst);
    host.cancel_at_engine_read.store(false, Ordering::SeqCst);
    host.step.store(1_000, Ordering::SeqCst);
    if let Some(id) = request(host, Request::default()) {
        let _ = host.wait(&id);
    }
    assert_eq!(pending_run(), None);
}

fn cell(host: &FakeHost, event: &str) -> Option<Value> {
    host.port.get("sb_cell", event)
}

fn colour(host: &FakeHost, event: &str) -> Option<String> {
    cell(host, event).and_then(|c| c["colour"].as_str().map(str::to_owned))
}

/// A host with a clock that ends every settle wait at once.
fn host() -> &'static FakeHost {
    let h = FakeHost::leaked();
    h.step.store(1_000, Ordering::SeqCst);
    h
}

#[test]
fn wp0363_whose_sources_and_which_events() {
    let _serial = serial();
    let h = host();
    let (p, g, g2, q) = (sid(1, 1), sid(1, 2), sid(1, 3), sid(1, 4));
    h.subject(&p, "person", "active");
    h.subject(&g, "group", "active");
    h.subject(&g2, "group", "deleted");
    h.subject(&q, "person", "deleted");
    let at = noon(day(-7));
    let a = full_source(h, &p, "own-a", at, noon(day(-600)), 3);
    let b = full_source(h, &g, "group-b", at, noon(day(-600)), 3);
    let c = full_source(h, &g2, "retired-group-c", at, noon(day(-600)), 3);
    let d = full_source(h, &p, "detached-d", at, noon(day(-600)), 3);
    h.link(&p, &d, false);
    let e = full_source(h, &q, "deleted-subject-e", at, noon(day(-600)), 3);
    let x = h.source("x", "https://x.com/xone", "out_of_reach");
    h.link(&p, &x, true);
    h.link(&g, &a, true);
    h.member(&g, &p, true);
    h.member(&g2, &p, true);
    let (any, known) = known_sources(&h.port, std::slice::from_ref(&p)).unwrap();
    let mut want = vec![(a.clone(), false, false), (b.clone(), false, true), (x.clone(), true, false)];
    want.sort();
    assert!(any);
    assert_eq!(known, want, "own, active groups' and out-of-reach sources once each; not the detached link, the retired group or the deleted subject");
    assert!(!known.iter().any(|(k, _, _)| [&c, &d, &e].contains(&k)));
    assert_eq!(known_sources(&h.port, std::slice::from_ref(&q)).unwrap(), (false, vec![]));
    let (_, both) = known_sources(&h.port, &[p.clone(), g.clone()]).unwrap();
    assert_eq!(both.iter().find(|(k, _, _)| *k == b).unwrap().2, false, "a source linked to an active subject of the event is not only through a group");
    // which events
    let ev = |n: &str| eid(&format!("which-{n}"));
    h.event(&ev("past"), day(-176), day(-176), &[&p]);
    h.event(&ev("nobody"), day(-176), day(-176), &[]);
    h.event(&ev("deleted-subject"), day(-176), day(-176), &[&q]);
    h.event(&ev("upcoming"), day(12), day(12), &[&p]);
    h.event_with(&ev("deleted"), day(-175), day(-175), &[&p], 1, "deleted", None);
    h.event(&ev("today"), day(0), day(0), &[&p]);
    h.event(&ev("unconfirmed"), day(-160), day(-160), &[&p]);
    let mut row = h.port.get("sb_event", &ev("unconfirmed")).unwrap();
    row["confirm_state"] = json!("unconfirmed");
    row["folded"] = json!(true);
    h.port.put("sb_event", &ev("unconfirmed"), row);
    let report = with_ctx("which", CancelFlag::new(), |ctx| {
        colour_pass(h, &Request { measure: ids(&[p.clone()]), events: vec![ev("nobody"), ev("deleted-subject"), ev("deleted")], ..Request::default() }, ctx)
    })
    .unwrap();
    assert_eq!(report.events, 4);
    assert_eq!(colour(h, &ev("past")).as_deref(), Some("green"));
    let past = cell(h, &ev("past")).unwrap();
    assert_eq!((past["n"].as_u64(), past["m"].as_u64(), past["oor"].as_u64(), past["reach"].as_u64()), (Some(2), Some(3), Some(1), Some(2)), "N covered, M all known");
    for e in ["nobody", "deleted-subject"] {
        let c = cell(h, &ev(e)).unwrap();
        assert_eq!((c["colour"].as_str(), c["reason"].as_str(), c["m"].as_u64()), (Some("grey"), Some("no_subject"), Some(0)), "{e}");
    }
    assert!(cell(h, &ev("unconfirmed")).is_some(), "unconfirmed and folded events are coloured");
    for e in ["upcoming", "deleted", "today"] {
        assert!(cell(h, &ev(e)).is_none(), "{e} gets no cell");
    }
    // reads: upcoming answers three nulls whatever is stored; a deleted event is in no read
    h.port.put("sb_cell", &ev("upcoming"), json!({"event_id": ev("upcoming"), "ev_rev": 1, "colour": "green", "label": "dug", "reason": "dug", "n": 1, "m": 1, "oor": 0, "cells_json": "[]", "rule": 1}));
    let up = event_depth(&h.port, &ev("upcoming"), 20261208).unwrap();
    assert_eq!((up["upcoming"].as_bool(), up["colour"].clone(), up["depth"].clone(), up["colour_reason"].clone()), (Some(true), Value::Null, Value::Null, Value::Null));
    assert_eq!(event_depth(&h.port, &ev("deleted"), 20261208).unwrap_err().code, ErrorCode::NotFound);
}

#[test]
fn wp0363_storage_planners_and_second_pass() {
    let _serial = serial();
    let h = host();
    let p = sid(2, 1);
    h.subject(&p, "person", "active");
    let at = noon(day(-7));
    let k1 = full_source(h, &p, "store-one", at, noon(day(-600)), 4);
    let k2 = full_source(h, &p, "store-two", at, noon(day(-500)), 2);
    let events: Vec<String> = (0..3).map(|i| eid(&format!("store-{i}"))).collect();
    for (i, e) in events.iter().enumerate() {
        h.event(e, day(-100 - i as i32), day(-100 - i as i32), &[&p]);
    }
    let measure = || Request { measure: vec![p.clone()], ..Request::default() };
    let first = with_ctx("s1", CancelFlag::new(), |ctx| colour_pass(h, &measure(), ctx)).unwrap();
    let mut walk_keys = h.port.keys("sb_walk");
    walk_keys.sort();
    let mut want = vec![format!("{k1}.clean"), format!("{k1}.last"), format!("{k2}.clean"), format!("{k2}.last")];
    want.sort();
    assert_eq!(walk_keys, want, "at most two records per source");
    assert_eq!((first.walks_written, first.cells_written, first.green, first.receipts_read), (4, 3, 3, 2));
    assert_eq!(h.receipt_calls.load(Ordering::SeqCst), 2);
    for e in &events {
        let c = cell(h, e).unwrap();
        assert_eq!((c["event_id"].as_str(), c["ev_rev"].as_u64(), c["as_of_day"].as_u64(), c["rule"].as_u64()), (Some(e.as_str()), Some(1), Some(20261208), Some(1)));
        assert!(!h.port.keys("sb_cell").iter().any(|k| k != e && k.starts_with(e.as_str())));
    }
    let revs = |table: &str| -> Vec<(String, u64)> { h.port.keys(table).into_iter().map(|k| (k.clone(), h.port.get(table, &k).unwrap()["rev"].as_u64().unwrap())).collect() };
    let (walks_before, cells_before) = (revs("sb_walk"), revs("sb_cell"));
    // a second pass on the same Seoul day writes no cell and no clean record; only the last records
    let second = with_ctx("s2", CancelFlag::new(), |ctx| colour_pass(h, &measure(), ctx)).unwrap();
    assert_eq!((second.cells_written, second.cells_unchanged, second.walks_written, second.receipts_read), (0, 3, 2, 0));
    assert_eq!(h.receipt_calls.load(Ordering::SeqCst), 2, "the stored limit word is reused for the same success time");
    assert_eq!(revs("sb_cell"), cells_before);
    for ((key, before), (_, after)) in walks_before.iter().zip(revs("sb_walk")) {
        assert_eq!(after, if key.ends_with(".last") { before + 1 } else { *before }, "{key}");
    }
    // a run on a later day rewrites each cell once (as_of_day), then none
    h.now.fetch_add(DAY_MS, Ordering::SeqCst);
    let later = with_ctx("s3", CancelFlag::new(), |ctx| colour_pass(h, &measure(), ctx)).unwrap();
    assert_eq!(later.cells_written, 3);
    assert_eq!(cell(h, &events[0]).unwrap()["as_of_day"].as_u64(), Some(20261209));
    assert_eq!(with_ctx("s4", CancelFlag::new(), |ctx| colour_pass(h, &measure(), ctx)).unwrap().cells_written, 0);
    // a record of another rule version is computed again (also by the sweep)
    let mut old: CellRow = serde_json::from_value(cell(h, &events[1]).unwrap()).unwrap();
    old.rule = 0;
    old.hash = old.content_hash();
    h.port.put("sb_cell", &events[1], serde_json::to_value(&old).unwrap());
    let swept = with_ctx("s5", CancelFlag::new(), |ctx| colour_pass(h, &Request { sweep: true, ..Request::default() }, ctx)).unwrap();
    assert_eq!((swept.events, swept.cells_written), (1, 1));
    assert_eq!(cell(h, &events[1]).unwrap()["rule"].as_u64(), Some(1));
    // the planners: nothing to do when nothing differs
    let stored = walk_rows(&h.port, &[k1.clone()]).unwrap();
    let (last, clean) = stored[&k1].clone();
    assert!(matches!(plan_walks(&h.port, &[clean.clone().unwrap()], false).unwrap(), voxvulgi_annotations::PlanOutcome::NothingToDo(_)));
    assert!(matches!(plan_walks(&h.port, &[last.clone().unwrap()], false).unwrap(), voxvulgi_annotations::PlanOutcome::NothingToDo(_)));
    match plan_walks(&h.port, &[last.unwrap(), clean.unwrap()], true).unwrap() {
        voxvulgi_annotations::PlanOutcome::Planned(plan) => {
            assert_eq!(plan.expected.len(), 1, "only the last record is rewritten");
            assert!(plan.entries.is_empty());
            assert_eq!(plan.commit_sql, WALKS_COMMIT_SQL);
            assert_eq!(plan.params["rows"][0]["table"], "sb_walk");
        }
        _ => panic!("the last record is planned"),
    }
    let cells = cell_rows(&h.port, &events).unwrap();
    assert!(matches!(plan_cells(&h.port, &cells.into_values().collect::<Vec<_>>()).unwrap(), voxvulgi_annotations::PlanOutcome::NothingToDo(_)));
}

#[test]
fn wp0363_run_queue_joins_settles_and_puts_back() {
    let _serial = serial();
    let h = host();
    let subjects: Vec<String> = (1..=3).map(|n| sid(3, n)).collect();
    let mut events = Vec::new();
    for (i, s) in subjects.iter().enumerate() {
        h.subject(s, "person", "active");
        full_source(h, s, &format!("queue-{i}"), noon(day(-7)), noon(day(-600)), 2);
        let e = eid(&format!("queue-event-{i}"));
        h.event(&e, day(-100), day(-100), &[s]);
        events.push(e);
    }
    // several subjects in one run, none dropped
    let (_, result) = run(h, Request { measure: subjects.clone(), ..Request::default() });
    let report = result.unwrap();
    assert_eq!((report["passes"].as_u64(), report["subjects"].as_u64()), (Some(1), Some(3)));
    assert!(events.iter().all(|e| colour(h, e).as_deref() == Some("green")));
    // the settle wait (injected clock) batches ten requests, and a second request joins
    h.step.store(100, Ordering::SeqCst);
    let first = request(h, Request { compute: vec![subjects[0].clone()], ..Request::default() }).unwrap();
    for i in 0..9 {
        let joined = request(h, Request { compute: vec![subjects[i % 3].clone()], events: vec![events[i % 3].clone()], ..Request::default() }).unwrap();
        assert_eq!(joined, first, "joined the running colour run");
    }
    assert_eq!(pending_run().as_deref(), Some(first.as_str()));
    let report = h.wait(&first).unwrap();
    assert_eq!(report["passes"].as_u64(), Some(1), "ten requests, one pass");
    assert_eq!(pending_run(), None);
    // cancel during the settle wait: the queue keeps the request; the next run works it off
    h.step.store(0, Ordering::SeqCst);
    h.port.put("sb_cell", &events[1], json!({"event_id": events[1], "ev_rev": 0}));
    let waiting = request(h, Request { compute: vec![subjects[1].clone()], ..Request::default() }).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(250));
    h.cancels.lock().unwrap()[&waiting].cancel();
    let started = std::time::Instant::now();
    let (e, report) = h.wait(&waiting).unwrap_err();
    assert!(started.elapsed().as_millis() < 3_000, "cancel seen within 3 s");
    assert_eq!((e.code, report["cancelled"].as_bool(), report["put_back"].as_bool()), (ErrorCode::Cancelled, Some(true), Some(false)));
    assert_eq!(pending_run(), None);
    h.step.store(1_000, Ordering::SeqCst);
    let (_, result) = run(h, Request::default());
    assert_eq!(result.unwrap()["events"].as_u64(), Some(1), "the kept request was worked off");
    assert_eq!(cell(h, &events[1]).unwrap()["ev_rev"].as_u64(), Some(1));
    // cancel before an engine read: the pass puts its requests back
    h.cancel_at_engine_read.store(true, Ordering::SeqCst);
    let (_, result) = run(h, Request { measure: vec![subjects[2].clone()], ..Request::default() });
    let (e, report) = result.unwrap_err();
    assert_eq!((e.code, report["put_back"].as_bool(), report["cancelled"].as_bool()), (ErrorCode::Cancelled, Some(true), Some(true)));
    h.cancel_at_engine_read.store(false, Ordering::SeqCst);
    let evidence_before = h.evidence_calls.load(Ordering::SeqCst);
    let (_, result) = run(h, Request::default());
    assert_eq!(result.unwrap()["subjects"].as_u64(), Some(1), "the put-back subject is measured by the next run");
    assert_eq!(h.evidence_calls.load(Ordering::SeqCst), evidence_before + 1, "the four readers once per pass");
    // the app closes while the run is inside an engine read: nothing is written afterwards
    let (walks, cells) = (h.port.keys("sb_walk").len(), h.port.keys("sb_cell").len());
    let revs: Vec<Value> = h.port.rows("sb_walk");
    h.close_at_engine_read.store(true, Ordering::SeqCst);
    let (_, result) = run(h, Request { measure: vec![subjects[2].clone()], ..Request::default() });
    assert_eq!(result.unwrap_err().0.code, ErrorCode::JournalUnavailable);
    assert_eq!((h.port.keys("sb_walk").len(), h.port.keys("sb_cell").len(), h.port.rows("sb_walk")), (walks, cells, revs));
    h.close_at_engine_read.store(false, Ordering::SeqCst);
    h.saves_on.store(true, Ordering::SeqCst);
    run(h, Request::default()).1.unwrap();
    // a pass that fails (the store stops answering) puts its requests back
    h.port.fail_after.store(h.port.reads.load(Ordering::SeqCst) + 3, Ordering::SeqCst);
    let (_, result) = run(h, Request { measure: vec![subjects[0].clone()], events: vec![events[2].clone()], ..Request::default() });
    let (e, report) = result.unwrap_err();
    assert_eq!((e.code, report["put_back"].as_bool()), (ErrorCode::StoreUnavailable, Some(true)));
    h.port.fail_after.store(u64::MAX, Ordering::SeqCst);
    let (_, result) = run(h, Request::default());
    let report = result.unwrap();
    assert_eq!((report["subjects"].as_u64(), report["events"].as_u64()), (Some(1), Some(2)), "subject 0's event and the queued event of subject 2");
    drain(h);
}

#[test]
fn wp0363_run_busy_throttle_refusals_and_chunks() {
    let _serial = serial();
    let h = host();
    let p = sid(4, 1);
    h.subject(&p, "person", "active");
    full_source(h, &p, "busy", noon(day(-7)), noon(day(-600)), 2);
    let events: Vec<String> = (0..120).map(|i| eid(&format!("busy-{i}"))).collect();
    for (i, e) in events.iter().enumerate() {
        h.event(e, day(-20 - i as i32), day(-20 - i as i32), &[&p]);
    }
    // a save that answers BUSY three times and then succeeds
    h.busy_left.store(3, Ordering::SeqCst);
    let (_, result) = run(h, Request { measure: vec![p.clone()], ..Request::default() });
    let report = result.unwrap();
    assert_eq!((report["busy_waits"].as_u64(), report["cells_written"].as_u64()), (Some(3), Some(120)));
    // chunk sizes: walks first (one save), then cells 50 and sized from the hold toward 150 ms
    let sizes = h.save_sizes.lock().unwrap().clone();
    assert_eq!(sizes, vec![2, 50, 70], "hold 3 ms: the next chunk is the largest the rest allows");
    for e in &events {
        h.port.put("sb_cell", e, json!({"event_id": e, "ev_rev": 0}));
    }
    h.save_sizes.lock().unwrap().clear();
    h.hold_ms.store(300, Ordering::SeqCst);
    let (_, result) = run(h, Request { compute: vec![p.clone()], ..Request::default() });
    assert_eq!(result.unwrap()["max_hold_ms"].as_u64(), Some(300));
    assert_eq!(h.save_sizes.lock().unwrap().clone(), vec![50, 25, 12, 10, 10, 10, 3], "a slow hold shrinks the chunks, never under 10");
    h.hold_ms.store(3, Ordering::SeqCst);
    // twenty-one BUSY answers end the pass in that error; its requests go back
    for e in &events[..5] {
        h.port.put("sb_cell", e, json!({"event_id": e, "ev_rev": 0}));
    }
    h.busy_left.store(1_000, Ordering::SeqCst);
    h.busy_answers.store(0, Ordering::SeqCst);
    let (_, result) = run(h, Request { compute: vec![p.clone()], ..Request::default() });
    let (e, report) = result.unwrap_err();
    assert_eq!((e.code, h.busy_answers.load(Ordering::SeqCst), report["put_back"].as_bool()), (ErrorCode::Busy, 21, Some(true)));
    assert_eq!(h.traces_of("chunk").last().unwrap()["busy_waits"].as_u64(), Some(20), "the refused chunk's busy waits are in the trace");
    assert!(events[..5].iter().all(|e| cell(h, e).unwrap()["ev_rev"].as_u64() == Some(0)), "no cell of another rev was written");
    h.busy_left.store(0, Ordering::SeqCst);
    let (_, result) = run(h, Request::default());
    assert_eq!(result.unwrap()["cells_written"].as_u64(), Some(5));
    // the throttle: at most once in 10 minutes per key, in memory
    let key = Some(format!("throttle-{p}"));
    let throttled = || Request { compute: vec![p.clone()], throttle: key.clone(), ..Request::default() };
    let first = request(h, throttled()).unwrap();
    h.wait(&first).unwrap();
    assert_eq!(request(h, throttled()), None, "throttled");
    h.now.fetch_add(OPEN_COLOURS_EVERY_MS, Ordering::SeqCst);
    let again = request(h, throttled()).unwrap();
    h.wait(&again).unwrap();
    // no run in Safe Mode, while saves are off, or when the run table refuses (the queue keeps it)
    h.safe_mode.store(true, Ordering::SeqCst);
    assert_eq!(request(h, Request { compute: vec![p.clone()], ..Request::default() }), None);
    h.safe_mode.store(false, Ordering::SeqCst);
    h.saves_on.store(false, Ordering::SeqCst);
    assert_eq!(request(h, Request { compute: vec![p.clone()], ..Request::default() }), None);
    h.saves_on.store(true, Ordering::SeqCst);
    h.refuse_runs.store(true, Ordering::SeqCst);
    assert_eq!(request(h, Request { compute: vec![p.clone()], ..Request::default() }), None);
    assert_eq!(pending_run(), None);
    h.refuse_runs.store(false, Ordering::SeqCst);
    // trace rows hold counts and times only
    for row in h.traces.lock().unwrap().iter() {
        for (field, value) in row.as_object().unwrap() {
            assert!(value.is_number() || value.is_boolean() || field == "run_id" || field == "phase", "{field}: {value}");
        }
    }
    assert!(!h.traces_of("start").is_empty() && !h.traces_of("end").is_empty() && !h.traces_of("pass").is_empty() && !h.traces_of("chunk").is_empty());
    drain(h);
}

#[test]
fn wp0363_counting_port_bounds() {
    let _serial = serial();
    let h = host();
    let p = sid(5, 1);
    h.subject(&p, "person", "active");
    let members = [150usize, 420];
    for (i, n) in members.iter().enumerate() {
        full_source(h, &p, &format!("count-{i}"), noon(day(-7)), noon(day(-900)), *n);
    }
    let events: Vec<String> = (0..300).map(|i| eid(&format!("count-{i}"))).collect();
    for (i, e) in events.iter().enumerate() {
        h.event(e, day(-10 - i as i32), day(-10 - i as i32), &[&p]);
    }
    let measured = with_ctx("count-1", CancelFlag::new(), |ctx| colour_pass(h, &Request { measure: vec![p.clone()], ..Request::default() }, ctx)).unwrap();
    let per_subscription: u64 = members.iter().map(|n| 4 + (*n as u64).div_ceil(200)).sum();
    let bound = per_subscription as f64 + 0.2 * events.len() as f64;
    assert!((measured.store_requests as f64) <= bound, "{} requests for a bound of {bound}", measured.store_requests);
    assert_eq!(measured.store_requests, h.port.requests() - 0, "the counting port counts every request of the pass");
    // computing only: at most 0.2 requests an event on average
    for e in &events {
        h.port.put("sb_cell", e, json!({"event_id": e, "ev_rev": 0}));
    }
    let before = h.port.requests();
    let computed = with_ctx("count-2", CancelFlag::new(), |ctx| colour_pass(h, &Request { compute: vec![p.clone()], ..Request::default() }, ctx)).unwrap();
    assert_eq!(computed.cells_written, 300);
    assert!(((h.port.requests() - before) as f64) <= 0.2 * events.len() as f64, "{} requests for 300 events", h.port.requests() - before);
}

#[test]
fn wp0363_stale_cells_sweep_and_other_subjects() {
    let _serial = serial();
    let h = host();
    let (p, q) = (sid(6, 1), sid(6, 2));
    h.subject(&p, "person", "active");
    h.subject(&q, "person", "active");
    let shared = full_source(h, &p, "shared", noon(day(-7)), noon(day(-600)), 2);
    h.link(&q, &shared, true);
    let (ep, eq, none) = (eid("stale-p"), eid("stale-q"), eid("stale-none"));
    h.event(&ep, day(-176), day(-176), &[&p]);
    h.event(&eq, day(-176), day(-176), &[&q]);
    // (d) a source linked to two subjects and measured for one computes the other's events too
    let (_, result) = run(h, Request { measure: vec![p.clone()], ..Request::default() });
    result.unwrap();
    assert_eq!((colour(h, &ep).as_deref(), colour(h, &eq).as_deref()), (Some("green"), Some("green")));
    // (a) an event changed while its request is lost reads as not measured, not its old colour
    let mut row = h.port.get("sb_event", &ep).unwrap();
    row["rev"] = json!(2);
    h.port.put("sb_event", &ep, row);
    let stale = event_depth(&h.port, &ep, 20261208).unwrap();
    assert_eq!((stale["colour"].clone(), stale["colour_reason"].clone(), stale["depth"].clone(), stale["sources"].clone()), (Value::Null, Value::Null, Value::Null, json!([])));
    // (e) an event without a cell (made before this build) gets one by the sweep, with the stale one
    h.event(&none, day(-30), day(-30), &[]);
    let (_, result) = run(h, Request { sweep: true, ..Request::default() });
    assert_eq!(result.unwrap()["events"].as_u64(), Some(2));
    assert_eq!(cell(h, &ep).unwrap()["ev_rev"].as_u64(), Some(2));
    assert_eq!((colour(h, &none).as_deref(), cell(h, &none).unwrap()["reason"].as_str()), (Some("grey"), Some("no_subject")));
    assert_eq!(event_depth(&h.port, &ep, 20261208).unwrap()["colour"], "green");
    // a source whose subscription is gone: open for both subjects' events
    h.evidence.lock().unwrap().clear();
    let (_, result) = run(h, Request { measure: vec![q.clone()], ..Request::default() });
    result.unwrap();
    assert_eq!((colour(h, &ep).as_deref(), cell(h, &eq).unwrap()["reason"].as_str()), (Some("grey"), Some("subscription_gone")));
    drain(h);
}

#[test]
fn wp0363_all_events_bound_and_cursor() {
    let _serial = serial();
    let h = host();
    let total = ALL_EVENTS_MAX + 3;
    for i in 0..total {
        h.event(&eid(&format!("all-{i}")), day(-30), day(-30), &[]);
    }
    h.event(&eid("all-upcoming"), day(5), day(5), &[]);
    let (first, result) = run(h, Request { all_events: true, ..Request::default() });
    assert_eq!(result.unwrap()["events"].as_u64(), Some(ALL_EVENTS_MAX as u64), "the pass stops at the bound");
    assert_eq!(h.port.keys("sb_cell").len(), ALL_EVENTS_MAX);
    assert_eq!(pending_run(), None, "the running run does not take the flag again");
    let mut sorted: Vec<String> = (0..total).map(|i| eid(&format!("all-{i}"))).collect();
    sorted.sort();
    assert!(sorted[..ALL_EVENTS_MAX].iter().all(|e| cell(h, e).is_some()), "in event-id order");
    let (second, result) = run(h, Request::default());
    assert_ne!(first, second);
    assert_eq!(result.unwrap()["events"].as_u64(), Some(3), "the next run continues after the cursor");
    assert_eq!(h.port.keys("sb_cell").len(), total);
    assert!(cell(h, &eid("all-upcoming")).is_none());
    // a new all-events request starts at the beginning again (every event again; nothing differs)
    let (_, result) = run(h, Request { all_events: true, ..Request::default() });
    let report = result.unwrap();
    assert_eq!((report["events"].as_u64(), report["cells_written"].as_u64()), (Some(ALL_EVENTS_MAX as u64), Some(0)));
    drain(h);
}

#[test]
fn wp0363_reads_answer_every_field() {
    let _serial = serial();
    let h = host();
    let (p, g) = (sid(7, 1), sid(7, 2));
    h.subject(&p, "person", "active");
    h.subject(&g, "group", "active");
    h.member(&g, &p, true);
    let own = full_source(h, &p, "read-own", noon(day(-7)), noon(day(-600)), 3);
    let group = full_source(h, &g, "read-group", noon(day(-7)), noon(day(-600)), 1);
    let x1 = h.source("x", "https://x.com/readone", "out_of_reach");
    let x2 = h.source("x", "https://x.com/readtwo", "out_of_reach");
    h.link(&p, &x1, true);
    let e = eid("read-event");
    h.event(&e, day(-176), day(-176), &[&p]);
    with_ctx("reads", CancelFlag::new(), |ctx| colour_pass(h, &Request { measure: vec![p.clone()], ..Request::default() }, ctx)).unwrap();
    let keys = |v: &Value| -> BTreeSet<String> { v.as_object().unwrap().keys().cloned().collect() };
    let set = |list: &[&str]| -> BTreeSet<String> { list.iter().map(|s| s.to_string()).collect() };
    let before = h.port.reads.load(Ordering::SeqCst);
    let depth = dispatch(h, "sourcebook.depth.event", &json!({"event_id": e, "today": 20261208}), None, &CancelFlag::new()).unwrap();
    assert!(h.port.reads.load(Ordering::SeqCst) - before <= 4);
    assert_eq!(keys(&depth), set(&["event_id", "upcoming", "colour", "colour_reason", "depth", "as_of_ms", "sources", "more_sources", "run_id"]));
    assert_eq!(keys(&depth["depth"]), set(&["label", "n", "m", "out_of_reach", "since_day", "a", "b", "as_of_day", "action", "waiting"]));
    assert_eq!((depth["colour"].as_str(), depth["depth"]["n"].as_u64(), depth["depth"]["m"].as_u64(), depth["depth"]["action"].clone()), (Some("green"), Some(2), Some(3), Value::Null));
    let sources = depth["sources"].as_array().unwrap();
    assert_eq!(keys(&sources[0]), set(&["source_key", "service", "label", "profile_link", "group", "state", "reason", "a", "b", "via_group"]));
    let order: Vec<(&str, bool)> = sources.iter().map(|s| (s["group"].as_str().unwrap(), s["via_group"].as_bool().unwrap())).collect();
    assert_eq!(order.last().unwrap().0, "out_of_reach");
    assert!(sources.iter().any(|s| s["source_key"] == group.as_str() && s["via_group"] == true));
    assert!(depth["as_of_ms"].as_i64().is_some() && depth["more_sources"] == 0);
    let before = h.port.reads.load(Ordering::SeqCst);
    let mine = dispatch(h, "sourcebook.depth.sources", &json!({"subject_id": p}), None, &CancelFlag::new()).unwrap();
    assert!(h.port.reads.load(Ordering::SeqCst) - before <= 4);
    assert_eq!(keys(&mine), set(&["subject_id", "sources", "counts", "run_id", "elapsed_ms"]));
    assert_eq!(mine["counts"], json!({"reachable": 2, "out_of_reach": 1, "read_to_end": 2}));
    let entry = mine["sources"].as_array().unwrap().iter().find(|s| s["source_key"] == own.as_str()).unwrap();
    assert_eq!(keys(entry), set(&["source_key", "service", "label", "profile_link", "group", "via", "group_subject_id", "found", "walk"]));
    assert_eq!(keys(&entry["walk"]), set(&[
        "end", "qualifies", "reason", "a", "b", "read_day", "start_day", "start_proven", "later_reason", "later_a", "listed", "downloaded", "missing_dated",
        "missing_undated", "missing_unseen", "undated", "vanished", "operator_deleted", "stories", "subscriptions", "measured_at_ms",
    ]));
    assert_eq!((entry["walk"]["read_day"].as_u64(), entry["walk"]["a"].as_u64(), entry["found"].as_bool(), entry["via"].as_str()), (Some(day(-7) as u64), Some(day(-7) as u64), Some(true), Some("own")));
    let via_group = mine["sources"].as_array().unwrap().iter().find(|s| s["source_key"] == group.as_str()).unwrap();
    assert_eq!((via_group["via"].as_str(), via_group["group_subject_id"].as_str()), (Some("group"), Some(g.as_str())));
    let out = mine["sources"].as_array().unwrap().iter().find(|s| s["source_key"] == x1.as_str()).unwrap();
    assert_eq!((out["group"].as_str(), out["walk"].clone(), out["found"].as_bool()), (Some("out_of_reach"), Value::Null, Some(false)));
    let before = h.port.reads.load(Ordering::SeqCst);
    let list = dispatch(h, "sourcebook.depth.out_of_reach", &json!({"subject_id": p, "query": null}), None, &CancelFlag::new()).unwrap();
    assert!(h.port.reads.load(Ordering::SeqCst) - before <= 4);
    assert_eq!(keys(&list), set(&["sources", "total", "linked_total", "elapsed_ms"]));
    assert_eq!((list["total"].as_u64(), list["linked_total"].as_u64()), (Some(2), Some(1)));
    let one = list["sources"].as_array().unwrap().iter().find(|s| s["source_key"] == x1.as_str()).unwrap();
    assert_eq!(keys(one), set(&["source_key", "service", "profile_link", "label", "linked", "linked_to"]));
    assert_eq!((one["linked"].as_bool(), one["linked_to"].as_u64()), (Some(true), Some(1)));
    let two = list["sources"].as_array().unwrap().iter().find(|s| s["source_key"] == x2.as_str()).unwrap();
    assert_eq!((two["linked"].as_bool(), two["linked_to"].as_u64()), (Some(false), Some(0)));
    let filtered = dispatch(h, "sourcebook.depth.out_of_reach", &json!({"query": "READTWO"}), None, &CancelFlag::new()).unwrap();
    assert_eq!((filtered["total"].as_u64(), filtered["sources"][0]["source_key"].as_str(), filtered["sources"][0]["linked"].as_bool()), (Some(1), Some(x2.as_str()), Some(false)));
}

#[test]
fn wp0363_commands_and_check() {
    let _serial = serial();
    let h = host();
    assert_eq!(DESCRIPTORS.iter().map(|d| d.name).collect::<Vec<_>>(), vec!["sourcebook.depth.event", "sourcebook.depth.sources", "sourcebook.depth.out_of_reach", "sourcebook.depth.check"]);
    for d in DESCRIPTORS {
        assert_eq!(d.max_input_bytes, 4_096);
        assert!(d.summary.ends_with('.'), "{}", d.name);
        assert_eq!(d.effect.mutates(), d.name == COMMAND);
    }
    let (p, g, m) = (sid(8, 1), sid(8, 2), sid(8, 3));
    h.subject(&p, "person", "active");
    h.subject(&g, "group", "active");
    h.subject(&m, "person", "active");
    h.member(&g, &m, true);
    full_source(h, &p, "check-p", noon(day(-7)), noon(day(-600)), 2);
    full_source(h, &g, "check-g", noon(day(-7)), noon(day(-600)), 2);
    let (ep, em) = (eid("check-p"), eid("check-m"));
    h.event(&ep, day(-50), day(-50), &[&p]);
    h.event(&em, day(-50), day(-50), &[&m]);
    let op = "0b7c9d2e-1f3a-4c5b-8d6e-000000000001";
    let check = |input: Value, op: Option<&str>| dispatch(h, COMMAND, &input, op, &CancelFlag::new());
    assert_eq!(check(json!({}), None).unwrap_err().code, ErrorCode::InvalidInput, "an operation id is needed");
    assert_eq!(check(json!({"subject_id": p, "event_id": ep}), Some(op)).unwrap_err().code, ErrorCode::InvalidInput);
    h.safe_mode.store(true, Ordering::SeqCst);
    assert_eq!(check(json!({}), Some(op)).unwrap_err().message, "Calendar changes need normal mode.");
    let reads = dispatch(h, "sourcebook.depth.event", &json!({"event_id": ep}), None, &CancelFlag::new()).unwrap();
    assert_eq!(reads["colour"], Value::Null, "reads work in Safe Mode");
    h.safe_mode.store(false, Ordering::SeqCst);
    h.saves_on.store(false, Ordering::SeqCst);
    assert_eq!(check(json!({}), Some(op)).unwrap_err().message, "Sourcebook saves are off; check the safety copy in Options.");
    h.saves_on.store(true, Ordering::SeqCst);
    // a group: its members' events are computed too
    let answer = check(json!({"subject_id": g}), Some(op)).unwrap();
    assert_eq!(answer["joined"], false);
    h.wait(answer["run_id"].as_str().unwrap()).unwrap();
    assert_eq!(colour(h, &em).as_deref(), Some("green"));
    // an event: its active subjects are measured
    let answer = check(json!({"event_id": ep}), Some(op)).unwrap();
    let report = h.wait(answer["run_id"].as_str().unwrap()).unwrap();
    assert_eq!((report["subjects"].as_u64(), colour(h, &ep).as_deref()), (Some(1), Some("green")));
    assert_eq!(check(json!({"event_id": eid("check-missing")}), Some(op)).unwrap_err().code, ErrorCode::NotFound);
    // neither: every active subject and every active event
    let answer = check(json!({}), Some(op)).unwrap();
    let report = h.wait(answer["run_id"].as_str().unwrap()).unwrap();
    assert_eq!(report["subjects"].as_u64(), Some(3));
    assert_eq!(dispatch(h, "sourcebook.depth.nothing", &json!({}), None, &CancelFlag::new()).unwrap_err().code, ErrorCode::InvalidInput);
    assert_eq!(dispatch(h, "sourcebook.depth.event", &json!({"event_id": "nope"}), None, &CancelFlag::new()).unwrap_err().code, ErrorCode::InvalidInput);
    assert_eq!(dispatch(h, "sourcebook.depth.sources", &json!({"subject_id": "nope"}), None, &CancelFlag::new()).unwrap_err().code, ErrorCode::InvalidInput);
    drain(h);
}

/// The per-subject reads of the code before D-A17 (one subject at a time), kept as the reference.
fn per_subject_known(port: &dyn voxvulgi_kernel::StorePort, subject: &str) -> (bool, Vec<(String, bool, bool)>) {
    use voxvulgi_subjects::reads::{groups_of, links_of, sources, subject_rows};
    let mut any = false;
    let mut via: std::collections::BTreeMap<String, bool> = std::collections::BTreeMap::new();
    for row in subject_rows(port, &[subject.to_owned()]).unwrap().into_iter().filter(|s| s.is_active()) {
        any = true;
        for l in links_of(port, &row.subject_id).unwrap().into_iter().filter(|l| l.linked) {
            via.insert(l.source_key, false);
        }
        if row.kind != voxvulgi_subjects::SubjectKind::Person {
            continue;
        }
        let groups: Vec<String> = groups_of(port, &row.subject_id).unwrap().into_iter().map(|m| m.group_id).collect();
        if groups.is_empty() {
            continue;
        }
        for g in subject_rows(port, &groups).unwrap().into_iter().filter(|g| g.is_active()) {
            for l in links_of(port, &g.subject_id).unwrap().into_iter().filter(|l| l.linked) {
                via.entry(l.source_key).or_insert(true);
            }
        }
    }
    let keys: Vec<String> = via.keys().cloned().collect();
    let states: std::collections::BTreeMap<String, String> = if keys.is_empty() { Default::default() } else { sources(port, &keys).unwrap().into_iter().map(|s| (s.source_key, s.state)).collect() };
    (any, via.into_iter().map(|(k, v)| (k.clone(), states.get(&k).is_some_and(|s| s == "out_of_reach"), v)).collect())
}

#[test]
fn wp0363_a17_many_small_subjects_request_budget() {
    let _serial = serial();
    let h = host();
    let s = |n: u32| sid(9, n);
    let mut members_of_sub: Vec<usize> = Vec::new();
    let mut add = |subject: &str, name: String, n: usize| {
        members_of_sub.push(n);
        full_source(h, subject, &name, noon(day(-7)), noon(day(-700)), n)
    };
    for n in 1..=36 {
        h.subject(&s(n), "person", "active");
    }
    h.subject(&s(37), "group", "active");
    h.subject(&s(38), "group", "deleted");
    h.subject(&s(39), "person", "deleted");
    h.subject(&s(40), "person", "active");
    let mut keys = Vec::new();
    for n in 1..=39 {
        keys.push(add(&s(n), format!("a17-{n}-a"), 2 + (n as usize % 5)));
        if n % 3 == 0 {
            add(&s(n), format!("a17-{n}-b"), 3);
        }
    }
    h.link(&s(2), &keys[0], true);
    h.link(&s(8), &keys[7], false);
    let x = h.source("x", "https://x.com/a17", "out_of_reach");
    h.link(&s(40), &x, true);
    for p in 1..=5 {
        h.member(&s(37), &s(p), true);
    }
    h.member(&s(37), &s(6), false);
    h.member(&s(38), &s(7), true);
    let mut events = Vec::new();
    for n in 1..=40 {
        for k in 0..2 {
            let e = eid(&format!("a17-{n}-{k}"));
            h.event(&e, day(-30 - 40 * k - n as i32), day(-30 - 40 * k - n as i32), &[&s(n)]);
            events.push(e);
        }
    }
    let shared = eid("a17-shared");
    h.event(&shared, day(-200), day(-200), &[&s(1), &s(37)]);
    let retired = eid("a17-retired-group");
    h.event(&retired, day(-201), day(-201), &[&s(7), &s(38)]);
    let all: Vec<String> = (1..=40).map(s).collect();
    // the batched graph answers what the per-subject reads answer, subject by subject
    let batched = known_sources_many(&h.port, &all).unwrap();
    let before = h.port.requests();
    for subject in &all {
        assert_eq!(batched[subject], per_subject_known(&h.port, subject), "{subject}");
    }
    let per_subject_known_requests = h.port.requests() - before;
    let before = h.port.requests();
    for subject in &all {
        voxvulgi_calendar::rows::events_of_subject(&h.port, subject).unwrap();
    }
    let per_subject_event_requests = h.port.requests() - before;
    // one pass measuring all forty subjects
    let start = h.port.requests();
    let report = with_ctx("a17", CancelFlag::new(), |ctx| colour_pass(h, &Request { measure: all.clone(), ..Request::default() }, ctx)).unwrap();
    assert_eq!(report.store_requests, h.port.requests() - start);
    const FIXED: f64 = 12.0;
    let per_subscription: u64 = report.subscriptions * 4 + members_of_sub.iter().map(|m| (*m as u64).div_ceil(200)).max().unwrap_or(1) * report.subscriptions;
    let bound = per_subscription as f64 + 0.2 * report.events as f64 + FIXED;
    eprintln!(
        "A17 many small subjects: subjects {}, subscriptions {}, events {}, store requests {} (bound {bound}); the per-subject reads alone cost {} (sources) + {} (events) requests",
        report.subjects, report.subscriptions, report.events, report.store_requests, per_subject_known_requests, per_subject_event_requests
    );
    assert_eq!(report.subjects, 38);
    assert!((report.store_requests as f64) <= bound, "{} requests for a bound of {bound}", report.store_requests);
    // the cells equal the per-subject path's cells
    let mut want_events: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for subject in &all {
        for e in voxvulgi_calendar::rows::events_of_subject(&h.port, subject).unwrap() {
            if e.earliest_day < 20261208 {
                want_events.insert(e.event_id);
            }
        }
    }
    let written: std::collections::BTreeSet<String> = h.port.keys("sb_cell").into_iter().collect();
    assert_eq!(written, want_events, "the same events");
    assert_eq!(report.events as usize, want_events.len());
    for e in &want_events {
        let row: voxvulgi_calendar::EventRow = serde_json::from_value(h.port.get("sb_event", e).unwrap()).unwrap();
        let mut any = false;
        let mut union: std::collections::BTreeMap<String, (bool, bool)> = std::collections::BTreeMap::new();
        for subject in row.subject_ids() {
            let (active, list) = per_subject_known(&h.port, &subject);
            any |= active;
            for (k, oor, via) in list {
                union.entry(k).or_insert((oor, via)).1 &= via;
            }
        }
        let walks = walk_rows(&h.port, &union.keys().cloned().collect::<Vec<_>>()).unwrap();
        let sources: Vec<KnownSource> = union
            .iter()
            .map(|(k, (oor, via))| {
                let (last, clean) = if *oor { (None, None) } else { walks.get(k).cloned().unwrap_or_default() };
                KnownSource { source_key: k.clone(), out_of_reach: *oor, via_group: *via, last, clean: clean.filter(|c| c.qualifies) }
            })
            .collect();
        let want = event_cell(&window_of(&row, 540).unwrap(), any, &sources, 0);
        let got: CellRow = serde_json::from_value(h.port.get("sb_cell", e).unwrap()).unwrap();
        assert_eq!(got.hash, want.hash, "{e}");
    }
    assert_eq!(cell(h, &shared).unwrap()["colour"], "green");
    let r = cell(h, &retired).unwrap();
    assert_eq!((r["m"].as_u64(), r["colour"].as_str()), (Some(1), Some("green")), "the deleted group's source does not count");
}
