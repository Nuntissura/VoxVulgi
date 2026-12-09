//! WP-0363 MT-03 (decision reads-and-budgets; interface.calendar; A15, A16, A19): the calendar
//! relays stored colour cells through its two rider statements without a new store request (a
//! small page stays 6 requests, the strip 1, at most 2 reads in flight); rows, the strip and
//! event.get answer colour, colour_reason and depth from a cell computed for the event's rev only;
//! saves that wrote events or subject links tell the host once, and the sync command asks for a
//! measure of its subject.

mod support;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{json, Value};
use support::{define, op, seoul_ms, sid, FakeHost};
use voxvulgi_annotations::{ItemIdentity, PlanOutcome};
use voxvulgi_calendar::reads::{calendar_page, strip, PageRequest, StripRequest};
use voxvulgi_calendar::{CalendarHost, Gate, RunCtx, RunWork, SaveResult};
use voxvulgi_calendar_io::dispatch;
use voxvulgi_kernel::{CancelFlag, SbError, StorePort};

const TODAY: u32 = 20251210;

/// A subject Summer with a book of items uploaded around 30 Nov 2025.
fn book_host(n: u32) -> (FakeHost, String) {
    let host = FakeHost::new();
    let summer = sid(n);
    host.subject(&summer, "person", &["Summer"]);
    for (i, day) in [20251130u32, 20251201, 20251202, 20251203].iter().enumerate() {
        let id = format!("00000000-0000-4000-8000-0000000000{i:02}");
        host.item(&id, &format!("D_media/{id}.mp4"), &format!("MMA red carpet summer {i}"), seoul_ms(*day, 12, 0), None);
        host.book(&summer, &id, &["k1", "k2"][..(1 + i % 2)], Some(seoul_ms(*day, 12, 0)), seoul_ms(20251210, 0, 0));
    }
    (host, summer)
}

/// A stored colour cell of `event` computed for `ev_rev`.
fn cell(host: &FakeHost, event: &str, ev_rev: u64, colour: &str, label: &str, reason: &str, oor: u64) {
    host.port.put("sb_cell", event, json!({
        "event_id": event, "ev_rev": ev_rev, "colour": colour, "label": label, "reason": reason, "n": 1, "m": 2 + oor, "oor": oor, "reach": 2, "since_day": null,
        "a": 1, "b": null, "as_of_day": 20251209, "cells_json": "[]", "measured_at_ms": 1, "rule": 1, "hash": "c".repeat(64), "rev": 1,
    }));
}

fn event_rev(host: &FakeHost, event: &str) -> u64 {
    host.port.get("sb_event", event).unwrap()["rev"].as_u64().unwrap()
}

fn id_of(answer: Value) -> String {
    answer["event_id"].as_str().unwrap().to_owned()
}

/// The three colour fields of an answer.
fn colour_of(row: &Value) -> (Value, Value, Value) {
    (row["colour"].clone(), row["colour_reason"].clone(), row["depth"].clone())
}

fn nulls() -> (Value, Value, Value) {
    (Value::Null, Value::Null, Value::Null)
}

#[test]
fn wp0363_page_and_strip_keep_their_requests_with_cells() {
    let (host, summer) = book_host(21);
    let mma = id_of(define(&host, 501, "MMA red carpet", "2025-11-30", &[&summer]));
    let airport = id_of(define(&host, 502, "Airport", "2025-12-05", &[&summer]));
    cell(&host, &mma, event_rev(&host, &mma), "amber", "partly", "never_checked", 1);
    cell(&host, &airport, event_rev(&host, &airport), "grey", "not_started", "never_checked", 0);
    for subject in [Some(summer.clone()), None] {
        let req = PageRequest { subject_id: subject.clone(), show_all: false, today: TODAY, cursor: None, around_day: None, limit: None };
        let before = host.port.requests();
        let page = calendar_page(&host.port, &req).unwrap();
        assert_eq!(host.port.requests() - before, 6, "{subject:?}");
        assert_eq!((page["rows"][0]["event_id"].as_str(), page["rows"][0]["colour"].as_str()), (Some(mma.as_str()), Some("amber")));
        let before = host.port.requests();
        let months = strip(&host.port, &StripRequest { subject_id: subject.clone(), show_all: true, today: TODAY }).unwrap()["years"][0]["months"].clone();
        assert_eq!(host.port.requests() - before, 1, "{subject:?}");
        assert_eq!((months[10]["colour"].as_str(), months[10]["out_of_reach"].as_bool(), months[11]["colour"].as_str()), (Some("amber"), Some(true), Some("grey")));
    }
    // the rider statements read by record key, inside the existing requests
    let statements = host.port.statements.lock().unwrap().clone();
    assert!(statements.iter().any(|s| s.ends_with(voxvulgi_calendar::reads::CELL_SQL) && s.contains("FROM $ids.map(|$k| type::record('sb_event', $k))")));
    assert!(statements.iter().any(|s| s.starts_with("LET $ids = ") && s.ends_with(voxvulgi_calendar::reads::CELL_VIEW_SQL)));
    assert!(statements.iter().all(|s| !s.starts_with(voxvulgi_calendar::reads::CELL_SQL) && !s.starts_with(voxvulgi_calendar::reads::CELL_VIEW_SQL)), "no request of its own");
}

#[test]
fn wp0363_page_keeps_at_most_two_reads_in_flight_with_cells() {
    let host = FakeHost::new();
    let summer = sid(22);
    host.subject(&summer, "person", &["Summer"]);
    let event = id_of(define(&host, 701, "Fan meeting", "2025-11-30", &[&summer]));
    cell(&host, &event, event_rev(&host, &event), "green", "dug", "dug", 0);
    for i in 0..1_100 {
        let id = format!("00000000-0000-4000-9000-{i:012}");
        host.item(&id, &format!("D_media/{id}.jpg"), "picture", seoul_ms(20251130, 12, 0), None);
        host.port.put("sb_placement", &format!("{event}.{id}"), json!({"event_id": event, "item_id": id, "state": "confirmed", "how": "operator", "named": false, "rev": 1}));
    }
    host.port.read_pause_ms.store(5, std::sync::atomic::Ordering::SeqCst);
    for subject in [Some(summer.clone()), None] {
        host.port.peak_in_flight.store(0, std::sync::atomic::Ordering::SeqCst);
        let req = PageRequest { subject_id: subject.clone(), show_all: true, today: TODAY, cursor: None, around_day: None, limit: Some(50) };
        let page = calendar_page(&host.port, &req).unwrap();
        assert_eq!((page["rows"][0]["pictures"].as_u64(), page["rows"][0]["colour"].as_str()), (Some(1_100), Some("green")), "{subject:?}");
        assert_eq!(host.port.peak_in_flight.load(std::sync::atomic::Ordering::SeqCst), 2, "{subject:?}");
    }
}

#[test]
fn wp0363_rows_strip_and_event_get_answer_fresh_cells_only() {
    let (host, summer) = book_host(23);
    let mma = id_of(define(&host, 601, "MMA red carpet", "2025-11-30", &[&summer]));
    let airport = id_of(define(&host, 602, "Airport", "2025-12-05", &[&summer]));
    let showcase = id_of(define(&host, 603, "Showcase", "2025-12-08", &[&summer]));
    let concert = id_of(define(&host, 604, "Concert", "2025-12-20", &[&summer]));
    let september = id_of(define(&host, 605, "Fansign", "2025-09-10", &[&summer]));
    let october = [id_of(define(&host, 606, "Music show", "2025-10-03", &[&summer])), id_of(define(&host, 607, "Festival", "2025-10-04", &[&summer]))];
    cell(&host, &mma, event_rev(&host, &mma), "amber", "partly", "never_checked", 1);
    // Airport's cell was computed for an older rev of the event: stale
    cell(&host, &airport, event_rev(&host, &airport), "green", "dug", "dug", 3);
    let mut row = host.port.get("sb_event", &airport).unwrap();
    row["rev"] = json!(event_rev(&host, &airport) + 1);
    host.port.put("sb_event", &airport, row);
    cell(&host, &concert, event_rev(&host, &concert), "green", "dug", "dug", 2);
    cell(&host, &september, event_rev(&host, &september), "green", "dug", "dug", 0);
    cell(&host, &october[0], event_rev(&host, &october[0]), "green", "dug", "dug", 0);
    cell(&host, &october[1], event_rev(&host, &october[1]), "grey", "no_source", "no_source", 0);
    let page = calendar_page(&host.port, &PageRequest { subject_id: Some(summer.clone()), show_all: true, today: TODAY, cursor: None, around_day: None, limit: None }).unwrap();
    let rows: HashMap<String, Value> = page["rows"].as_array().unwrap().iter().map(|r| (r["event_id"].as_str().unwrap().to_owned(), r.clone())).collect();
    assert_eq!(rows.len(), 7);
    let depth = json!({"label": "partly", "n": 1, "m": 3, "out_of_reach": 1, "since_day": null, "a": 1, "b": null, "as_of_day": 20251209, "action": null, "waiting": null});
    assert_eq!(colour_of(&rows[&mma]), (json!("amber"), json!("never_checked"), depth.clone()));
    for (event, why) in [(&airport, "stale cell"), (&showcase, "no cell"), (&concert, "upcoming")] {
        assert_eq!(colour_of(&rows[event]), nulls(), "{why}");
    }
    for row in rows.values() {
        let keys: Vec<&String> = row.as_object().unwrap().keys().filter(|k| k.starts_with("colour")).collect();
        assert_eq!(keys, ["colour", "colour_reason"]);
    }
    // strip months: the roll-up of fresh past cells; no colour where none counts
    let years = strip(&host.port, &StripRequest { subject_id: Some(summer.clone()), show_all: true, today: TODAY }).unwrap()["years"].clone();
    let month = |m: usize| (years[0]["months"][m - 1]["colour"].clone(), years[0]["months"][m - 1]["out_of_reach"].clone());
    assert_eq!(years[0]["year"], 2025);
    assert_eq!([month(9), month(10), month(11), month(12), month(8)], [
        (json!("green"), json!(false)), (json!("amber"), json!(false)), (json!("amber"), json!(true)), (Value::Null, json!(false)), (Value::Null, json!(false)),
    ]);
    assert_eq!(years[0]["months"][11]["events"], 3, "December's events are shown, only not coloured");
    // event.get answers the same fields
    let get = |event: &str| dispatch(&host, "sourcebook.calendar.event.get", &json!({"event_id": event, "today": TODAY}), None, &CancelFlag::new()).unwrap();
    assert_eq!(colour_of(&get(&mma)), (json!("amber"), json!("never_checked"), depth));
    for event in [&airport, &showcase, &concert] {
        assert_eq!(colour_of(&get(event)), nulls());
    }
}

/// The fake host with `depth_changed` recorded; runs run inline with this host.
struct Recording {
    inner: FakeHost,
    calls: Mutex<Vec<(Vec<String>, Vec<String>, bool)>>,
}

impl CalendarHost for Recording {
    fn port(&self) -> &dyn StorePort {
        self.inner.port()
    }
    fn save(&self, command: &str, op: &str, items: usize, cancel: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SaveResult, SbError> {
        self.inner.save(command, op, items, cancel, plan)
    }
    fn trace(&self, row: Value) {
        self.inner.trace(row)
    }
    fn data_root(&self) -> PathBuf {
        self.inner.data_root()
    }
    fn app_data(&self) -> PathBuf {
        self.inner.app_data()
    }
    fn new_ids(&self, n: usize) -> Vec<String> {
        self.inner.new_ids(n)
    }
    fn identities(&self, ids: &[String]) -> Result<Vec<ItemIdentity>, SbError> {
        self.inner.identities(ids)
    }
    fn titles(&self, ids: &[String]) -> Result<HashMap<String, Vec<String>>, SbError> {
        self.inner.titles(ids)
    }
    fn start_run(&self, _kind: &'static str, run_id: String, _input_hash: String, work: RunWork) -> Result<Value, SbError> {
        let progress = |_: &voxvulgi_calendar::Progress| {};
        let ctx = RunCtx { run_id: run_id.clone(), cancel: CancelFlag::new(), progress: &progress };
        let result = work(self, &ctx).map(|(report, _)| report).map_err(|(e, _)| e);
        self.inner.runs.lock().unwrap().insert(run_id.clone(), result);
        Ok(json!({"run_id": run_id}))
    }
    fn gate(&self) -> Gate {
        self.inner.gate()
    }
    fn depth_changed(&self, subjects: &[String], events: &[String], measure: bool) {
        self.calls.lock().unwrap().push((subjects.to_vec(), events.to_vec(), measure));
    }
}

#[test]
fn wp0363_saves_tell_depth_changed() {
    let (inner, summer) = book_host(24);
    let host = Recording { inner, calls: Mutex::new(Vec::new()) };
    let calls = || std::mem::take(&mut *host.calls.lock().unwrap());
    let write = |command: &str, input: Value, n: u32| dispatch(&host, &format!("sourcebook.calendar.{command}"), &input, Some(&op(n)), &CancelFlag::new()).unwrap();
    let define = |n: u32, name: &str, day: &str, subjects: &[&str]| write("event.define", json!({
        "event_id": null, "name": name, "other_names": [], "kind": "fansign", "when": {"start": {"value": day, "precision": "date"}, "end": null},
        "zone": "Asia/Seoul", "venue": null, "city": "Seoul", "subject_ids": subjects,
    }), n);
    // a new event with its subject link: the event once; its placement sync's saves tell nothing
    let answer = define(801, "MMA red carpet", "2025-11-30", &[&summer]);
    let event = id_of(answer.clone());
    assert_eq!(answer["sync_run_ids"].as_array().unwrap().len(), 1);
    assert!(host.inner.port.rows("sb_placement").len() >= 3, "the sync placed by date");
    assert_eq!(calls(), [(Vec::new(), vec![event.clone()], false)]);
    // a save of placements only tells nothing
    let item = "00000000-0000-4000-8000-000000000003";
    write("placement.set", json!({"event_id": event, "action": "place", "item_ids": [item]}), 802);
    assert!(calls().is_empty());
    // an edit that links a second subject: the event once
    let other = sid(25);
    host.inner.subject(&other, "group", &["ODD YOUTH"]);
    write("event.define", json!({
        "event_id": event, "name": "MMA red carpet", "other_names": [], "kind": "fansign", "when": {"start": {"value": "2025-11-30", "precision": "date"}, "end": null},
        "zone": "Asia/Seoul", "venue": null, "city": "Seoul", "subject_ids": [summer, other], "expected_rev": event_rev(&host.inner, &event),
    }), 803);
    assert_eq!(calls(), [(Vec::new(), vec![event.clone()], false)]);
    // the sync command asks for a measure of its subject
    write("sync", json!({"subject_id": summer}), 804);
    assert_eq!(calls(), [(vec![summer.clone()], Vec::new(), true)]);
}
