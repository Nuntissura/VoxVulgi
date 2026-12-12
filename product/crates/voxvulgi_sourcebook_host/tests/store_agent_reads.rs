//! WP-0366 MT-02 host store tests on the pinned server (in memory, started by the harness; the
//! serial lock; own subject ids): the real multi-statement requests of `sourcebook.status` and
//! `sourcebook.lookup` answer the expected values (A11 to A15), the range's `LET` subquery with
//! `LIMIT $n START $o` pages in day order, the registry lists both reads on every profile, dispatch
//! of both names leaves `sb_walk` and `sb_cell` unchanged and never reaches the colour check, and
//! status gives `over_limit` with 20,001 distinct book items and with 40,001 rows while 20,000 ids
//! are bound once in one request (review-2 n2). Ignored: `agent_reads_budget_s` (release, A43) and
//! `agent_status_real_copy` (decision real-data, A38; run by MT-05). Folders are left in place.

mod archiver_fixture;
mod store_harness;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use archiver_fixture::serial;
use serde_json::{json, Value};
use store_harness::{call, pinned_server, Rig};
use voxvulgi_sourcebook_host::{Effect, Host, ProfileKind, StoreError, StorePort};
use voxvulgi_walks::agent::{self, StatusCache};

/// Today's Seoul day of the host clock: the day the registry's agent reads use (walks agent.rs
/// serve), so the direct status calls and the routed lookups agree on every run date.
fn today() -> u32 {
    voxvulgi_kernel::when::day_of(voxvulgi_kernel::now_ms(), voxvulgi_walks::default_offset())
}
const NOW_MS: i64 = 1_796_785_200_000;

fn sid(tag: usize, n: usize) -> String {
    format!("{tag:08x}-0366-4000-8000-{n:012x}")
}
fn iid(tag: usize, n: usize) -> String {
    format!("{tag:08x}-1366-4000-8000-{n:012x}")
}
fn eid(tag: usize, n: usize) -> String {
    format!("{:032x}{:032x}", 0xE366_0000usize + tag, n)
}
fn hash(tag: usize, n: usize) -> String {
    format!("{:032x}{:032x}", 0xA366_0000usize + tag, n)
}
fn link_of(tag: usize, n: usize) -> String {
    format!("youtube:@wp0366t{tag}c{n}")
}
fn key_of(tag: usize, n: usize) -> String {
    voxvulgi_subjects::source_key(&link_of(tag, n))
}

/// Writes rows `(table, record key, fields)` the way the product's commits write them.
fn put(rig: &Rig, rows: &[(&str, String, Value)]) {
    for chunk in rows.chunks(2_000) {
        let rows: Vec<Value> = chunk.iter().map(|(t, k, c)| json!({"table": t, "key": k, "fields": c})).collect();
        rig.write("FOR $r IN $rows { UPSERT type::record($r.table, $r.key) MERGE $r.fields RETURN NONE; };", json!({ "rows": rows }));
    }
}

fn subject(tag: usize, n: usize, names: &[&str], state: &str) -> (&'static str, String, Value) {
    let names: Vec<Value> = names.iter().map(|t| json!({"name": t, "fold": voxvulgi_annotations::fold_tag_name(t), "match": true})).collect();
    ("sb_subject", sid(tag, n), json!({"subject_id": sid(tag, n), "kind": "person", "names": names, "name": names[0]["name"], "name_fold": names[0]["fold"], "sb_state": state, "merged_into": null, "rev": 1}))
}
fn source(tag: usize, n: usize, state: &str) -> (&'static str, String, Value) {
    ("sb_source", key_of(tag, n), json!({"source_key": key_of(tag, n), "service": "youtube", "profile_link": link_of(tag, n), "profile_id": null, "label": format!("Channel {n}"), "via": "subscription", "state": state, "rev": 1}))
}
fn link(tag: usize, subject: usize, source: usize, linked: bool) -> (&'static str, String, Value) {
    ("sb_source_link", format!("{}.{}", sid(tag, subject), key_of(tag, source)), json!({"subject_id": sid(tag, subject), "source_key": key_of(tag, source), "linked": linked, "rev": 1}))
}
fn walk(tag: usize, source: usize, slot: &str, qualifies: bool, reason: &str, success: i64) -> (&'static str, String, Value) {
    let key = format!("{}.{slot}", key_of(tag, source));
    ("sb_walk", key.clone(), json!({"walk_key": key, "slot": slot, "qualifies": qualifies, "reason": reason, "success_ms": success, "measured_at_ms": 5, "rev": 1}))
}
fn event(tag: usize, n: usize, day: u32, confirmed: bool, state: &str, subjects: &[String], rev: u64) -> (&'static str, String, Value) {
    ("sb_event", eid(tag, n), json!({
        "event_id": eid(tag, n), "name": format!("Event {n}"), "kind": "concert", "precision": "date", "earliest_day": day, "latest_day": day, "sort_day": day,
        "confirm_state": if confirmed { "confirmed" } else { "unconfirmed" }, "state": state, "subjects_json": serde_json::to_string(subjects).unwrap(), "rev": rev,
        "when_json": "{}", "names_json": "[]", "origin": "quick", "created_at_ms": 1, "updated_at_ms": 1,
    }))
}
fn evsub(tag: usize, event: usize, subject: &str, day: u32) -> (&'static str, String, Value) {
    ("sb_event_subject", format!("{}.{subject}", eid(tag, event)), json!({"event_id": eid(tag, event), "subject_id": subject, "linked": true, "state": "active", "sort_day": day, "rev": 1}))
}
fn cell(tag: usize, event: usize, ev_rev: u64, label: &str, colour: &str) -> (&'static str, String, Value) {
    ("sb_cell", eid(tag, event), json!({"event_id": eid(tag, event), "ev_rev": ev_rev, "label": label, "colour": colour, "reason": label, "n": 1, "m": 2, "rev": 1}))
}
fn book(tag: usize, subject: &str, item: usize, in_book: bool, hidden: bool) -> (&'static str, String, Value) {
    ("sb_book_item", format!("{subject}.{}", iid(tag, item)), json!({"subject_id": subject, "item_id": iid(tag, item), "in_book": in_book, "hidden_in_book": hidden, "rev": 1}))
}
fn item(tag: usize, n: usize, hidden: bool, removed: bool) -> (&'static str, String, Value) {
    ("sb_item", iid(tag, n), json!({"item_id": iid(tag, n), "hash": hash(tag, n), "hidden_everywhere": hidden, "removed": removed, "rev": 1}))
}
fn placement(tag: usize, event: usize, item: usize, state: &str) -> (&'static str, String, Value) {
    ("sb_placement", format!("{}.{}", eid(tag, event), iid(tag, item)), json!({"event_id": eid(tag, event), "item_id": iid(tag, item), "state": state, "rev": 1}))
}

fn rows_of(answer: &Value) -> Vec<Value> {
    answer["rows"].as_array().cloned().unwrap_or_default()
}

/// Every row of sb_walk and sb_cell (with their record ids).
fn walk_and_cell_rows(rig: &Rig) -> Vec<Value> {
    rig.sql("SELECT * FROM sb_walk;\nSELECT * FROM sb_cell;", json!({}))
}

#[test]
fn wp0366_agent_reads_on_the_pinned_server() {
    let _serial = serial();
    let today = today();
    let rig = Rig::memory("wp0366_agent_reads");
    let (host, _) = rig.host();
    const T: usize = 1;
    let s = |n| sid(T, n);
    let mut rows = vec![
        subject(T, 1, &["Summer", "Haneul"], "active"), subject(T, 2, &["Winter"], "active"), subject(T, 3, &["Summer"], "active"),
        subject(T, 4, &["Café Girls"], "active"), subject(T, 5, &["Gone"], "deleted"), subject(T, 9, &["Range"], "active"),
        source(T, 1, ""), source(T, 2, "out_of_reach"), source(T, 3, ""),
        link(T, 1, 1, true), link(T, 2, 1, false), link(T, 5, 1, true), link(T, 1, 3, true),
        walk(T, 1, "clean", true, "dug", 111), walk(T, 1, "last", true, "dug", 111), walk(T, 3, "last", false, "failed", 222),
    ];
    let labels = [("dug", "green"), ("partly", "amber"), ("not_started", "grey"), ("before_start", "grey"), ("no_source", "grey")];
    for i in 0..7 {
        let day = 20_261_101 + i as u32;
        rows.push(event(T, i + 1, day, i != 0, "active", &[s(1), s(5)], 3));
        rows.push(evsub(T, i + 1, &s(1), day));
        if let Some((label, colour)) = labels.get(i) {
            rows.push(cell(T, i + 1, 3, label, colour));
        }
    }
    rows.push(cell(T, 6, 2, "dug", "green"));
    for (i, day) in [today, voxvulgi_kernel::when::add_days(today, 15), voxvulgi_kernel::when::add_days(today, 23)].into_iter().enumerate() {
        rows.push(event(T, 10 + i, day, i != 1, "active", &[s(1)], 1));
        rows.push(evsub(T, 10 + i, &s(1), day));
        rows.push(cell(T, 10 + i, 1, "dug", "green"));
    }
    rows.push(event(T, 20, 20_261_001, true, "deleted", &[s(1)], 1));
    // 120 events of subject 9, one a day, for the range pages.
    for n in 0..120 {
        let day = voxvulgi_kernel::when::add_days(20_250_101, n as i32);
        rows.push(event(T, 1_000 + n, day, true, "active", &[s(9)], 1));
        rows.push(evsub(T, 1_000 + n, &s(9), day));
    }
    for n in 1..=10 {
        rows.push(item(T, n, n == 2, n == 3));
        rows.push(book(T, &s(1), n, true, false));
    }
    rows.extend([book(T, &s(2), 1, true, true), book(T, &s(4), 1, true, false), book(T, &s(5), 1, true, false), book(T, &s(2), 11, false, false)]);
    rows.extend([placement(T, 1, 4, "confirmed"), placement(T, 2, 5, "by_date"), placement(T, 20, 6, "confirmed"), placement(T, 3, 7, "rejected"),
        placement(T, 1, 1, "confirmed"), placement(T, 20, 1, "confirmed")]);
    put(&rig, &rows);
    let before = walk_and_cell_rows(&rig);

    // Status: the real three requests (subject 9 is the sixth active subject here).
    let a = agent::status(rig.port(), today, NOW_MS, &StatusCache::new()).unwrap();
    assert_eq!(a["subjects_active"], 5);
    assert_eq!(a["sources_out_of_reach"], 1);
    assert_eq!(a["events"], json!({"past": 127, "upcoming": 3, "unconfirmed": 2}));
    assert_eq!(a["colours"], json!({"dug": 1, "partly": 1, "not_started": 1, "before_start": 1, "no_source": 1, "not_measured": 122}));
    assert_eq!((a["items_in_books"].clone(), a["items_no_event_yet"].clone(), a["over_limit"].clone()), (json!(10), json!(4), json!(false)));
    // Through the registry (the process cache; app_version, seat and calls_left are the bridge's).
    let b = call(&host, "sourcebook.status", json!({}), None).unwrap();
    assert_eq!(b["v"], 1);
    assert!(b["app_version"].is_null() && b["seat"].is_null() && b["calls_left"].is_null());

    // Sources.
    let keys = json!([key_of(T, 1), link_of(T, 3), key_of(T, 2), "youtube:@wp0366nobody"]);
    let src = rows_of(&call(&host, "sourcebook.lookup", json!({"kind": "source", "keys": keys}), None).unwrap());
    assert_eq!(src[0]["subjects"], json!([{"subject_id": s(1), "name": "Summer"}]));
    assert_eq!(src[0]["read"], json!({"state": "read_to_end", "reason": null, "as_of_ms": 111}));
    assert_eq!(src[1]["read"], json!({"state": "not_read_to_end", "reason": "failed", "as_of_ms": 222}));
    assert_eq!((src[2]["state"].clone(), src[2]["read"]["state"].clone()), (json!("out_of_reach"), json!("out_of_reach")));
    assert_eq!(src[3]["known"], false);

    // Subjects.
    let subjects = rows_of(&call(&host, "sourcebook.lookup", json!({"kind": "subject", "keys": [s(2), "SUMMER", "haneul", "café girls", s(5), "a:b"]}), None).unwrap());
    let got: Vec<(Value, Value, Value)> = subjects.iter().map(|r| (r["subject_id"].clone(), r["active"].clone(), r["sources_linked"].clone())).collect();
    assert_eq!(got, [
        (json!(s(2)), json!(true), json!(0)), (json!(s(1)), json!(true), json!(2)), (json!(s(3)), json!(true), json!(0)), (json!(s(1)), json!(true), json!(2)),
        (json!(s(4)), json!(true), json!(0)), (json!(s(5)), json!(false), json!(0)), (Value::Null, Value::Null, Value::Null),
    ]);

    // Events by key: fresh, stale, none, upcoming, retired.
    let ev = rows_of(&call(&host, "sourcebook.lookup", json!({"kind": "event", "keys": [eid(T, 1), eid(T, 6), eid(T, 7), eid(T, 10), eid(T, 20)]}), None).unwrap());
    assert_eq!((ev[0]["colour"].clone(), ev[0]["label"].clone(), ev[0]["subjects"].clone()), (json!("green"), json!("dug"), json!([{"subject_id": s(1), "name": "Summer"}])));
    assert!(ev[1]["colour"].is_null() && ev[2]["colour"].is_null() && ev[3]["colour"].is_null() && ev[3]["upcoming"] == true);
    assert_eq!(ev[4], json!({"key": eid(T, 20), "known": false}));

    // The range: LET with LIMIT $n START $o, three pages of 50 in day order.
    let mut input = json!({"kind": "event", "subject_id": s(9), "limit": 50});
    let (mut ids, mut pages) = (Vec::new(), 0);
    loop {
        let page = call(&host, "sourcebook.lookup", input.clone(), None).unwrap();
        ids.extend(rows_of(&page).iter().map(|r| r["event_id"].as_str().unwrap().to_owned()));
        pages += 1;
        match page["next_cursor"].as_str() {
            Some(c) => input["cursor"] = json!(c),
            None => break,
        }
    }
    assert_eq!((pages, ids), (3, (0..120).map(|n| eid(T, 1_000 + n)).collect::<Vec<_>>()));
    let window = rows_of(&call(&host, "sourcebook.lookup", json!({"kind": "event", "subject_id": s(9), "from_day": "2025-01-03", "to_day": "2025-01-04"}), None).unwrap());
    assert_eq!(window.iter().map(|r| r["event_id"].clone()).collect::<Vec<_>>(), [json!(eid(T, 1_002)), json!(eid(T, 1_003))]);

    // Pictures.
    let pic = rows_of(&call(&host, "sourcebook.lookup", json!({"kind": "picture", "keys": [hash(T, 1), hash(T, 2), hash(T, 3), hash(T, 7), hash(T, 99)]}), None).unwrap());
    assert_eq!(pic[0]["item_id"], iid(T, 1));
    assert_eq!(pic[0]["subjects"], json!([{"subject_id": s(4), "name": "Café Girls"}, {"subject_id": s(1), "name": "Summer"}]));
    assert_eq!(pic[0]["events"].as_array().unwrap().iter().map(|e| e["event_id"].clone()).collect::<Vec<_>>(), [json!(eid(T, 1))]);
    assert_eq!(pic[1], json!({"key": hash(T, 2), "known": true, "withheld": true}));
    assert_eq!(pic[2], json!({"key": hash(T, 3), "known": true, "withheld": true}));
    assert_eq!(pic[3]["events"], json!([]));
    assert_eq!(pic[4], json!({"key": hash(T, 99), "known": false}));

    // Both reads are listed on every profile, also without actions; nothing was written.
    for profile in [ProfileKind::Installed, ProfileKind::InstalledProof, ProfileKind::Headless] {
        let off = Host::descriptors_for(profile, false);
        for name in ["sourcebook.status", "sourcebook.lookup"] {
            assert!(off.iter().any(|d| d.name == name && d.effect == Effect::Read), "{profile:?} {name}");
        }
    }
    assert_eq!(walk_and_cell_rows(&rig), before, "sb_walk and sb_cell unchanged: dispatch never reached the colour check");
    assert_eq!(voxvulgi_walks::pending_run(), None, "no colour run was asked for");
}

#[test]
fn wp0366_status_over_limit_and_20000_ids_on_the_pinned_server() {
    let _serial = serial();
    let today = today();
    let rig = Rig::memory("wp0366_over_limit");
    let _schema = rig.host();
    const T: usize = 2;
    // 20,000 distinct items in two books, every tenth placed, every hundredth hidden everywhere.
    let mut rows = Vec::new();
    for n in 0..20_000 {
        rows.push(book(T, &sid(T, n % 2), n, true, false));
        rows.push(item(T, n, n % 100 == 1, false));
        if n % 10 == 0 {
            rows.push(placement(T, 1, n, "confirmed"));
        }
    }
    put(&rig, &rows);
    let started = Instant::now();
    let a = agent::status(rig.port(), today, NOW_MS, &StatusCache::new()).unwrap();
    println!("wp0366 status with 20,000 ids bound once: {} ms", started.elapsed().as_millis());
    assert_eq!((a["over_limit"].clone(), a["items_in_books"].clone(), a["items_no_event_yet"].clone()), (json!(false), json!(20_000), json!(17_800)));
    // One more distinct item: 20,001.
    put(&rig, &[book(T, &sid(T, 0), 20_000, true, false)]);
    let b = agent::status(rig.port(), today, NOW_MS, &StatusCache::new()).unwrap();
    assert_eq!((b["over_limit"].clone(), b["items_in_books"].clone(), b["items_no_event_yet"].clone()), (json!(true), Value::Null, Value::Null));
    // 40,001 rows over few items in a fresh store.
    let rig = Rig::memory("wp0366_over_rows");
    let _schema = rig.host();
    let rows: Vec<_> = (0..40_001).map(|n| book(T, &sid(T, n), n % 3, true, false)).collect();
    put(&rig, &rows);
    let c = agent::status(rig.port(), today, NOW_MS, &StatusCache::new()).unwrap();
    assert_eq!((c["over_limit"].clone(), c["items_in_books"].clone()), (json!(true), Value::Null));
}

// ---- ignored: the S budgets (A43) and the real copy (A38) ----

fn p95(mut v: Vec<u128>) -> u128 {
    v.sort_unstable();
    v[(v.len() * 95).div_ceil(100) - 1]
}

/// Profile S's shape (decision fixtures): 20,000 book items over 50 subjects, 2,000 active events
/// (a cell on every past one), 200 sources, 2,000 placements. Release only.
#[test]
#[ignore]
fn agent_reads_budget_s() {
    let _serial = serial();
    let today = today();
    let rig = Rig::memory("wp0366_budget_s");
    let _schema = rig.host();
    const T: usize = 3;
    let mut rows = Vec::new();
    for s in 0..50 {
        rows.push(subject(T, s, &[&format!("S subject {s}")], "active"));
    }
    for n in 0..200 {
        rows.push(source(T, n, if n % 20 == 0 { "out_of_reach" } else { "" }));
        rows.push(link(T, n % 50, n, true));
        rows.push(walk(T, n, "last", n % 3 == 0, "dug", 1));
    }
    for n in 0..2_000 {
        let day = voxvulgi_kernel::when::add_days(20_200_101, (n * 2) as i32);
        rows.push(event(T, n, day, n % 7 != 0, "active", &[sid(T, n % 50)], 1));
        rows.push(evsub(T, n, &sid(T, n % 50), day));
        if day < today {
            rows.push(cell(T, n, 1, "dug", "green"));
        }
        rows.push(placement(T, n, n * 10, "confirmed"));
    }
    for n in 0..20_000 {
        rows.push(item(T, n, false, false));
        rows.push(book(T, &sid(T, n % 50), n, true, false));
    }
    put(&rig, &rows);
    let port = rig.port();
    let time = |f: &dyn Fn() -> Value| (0..20).map(|_| { let t = Instant::now(); f(); t.elapsed().as_millis() }).collect::<Vec<_>>();
    let cache = StatusCache::new();
    let day = std::cell::Cell::new(today);
    let computed = time(&|| { day.set(day.get() + 1); agent::status(port, day.get(), NOW_MS, &cache).unwrap() });
    let cached = time(&|| agent::status(port, day.get(), NOW_MS + 1, &cache).unwrap());
    let look = |input: Value| time(&|| agent::lookup(port, &input, today).unwrap());
    let sources = look(json!({"kind": "source", "keys": (0..100).map(|n| key_of(T, n)).collect::<Vec<_>>()}));
    let subjects = look(json!({"kind": "subject", "keys": (0..100).map(|n| if n < 50 { sid(T, n) } else { format!("s subject {}", n - 50) }).collect::<Vec<_>>()}));
    let events = look(json!({"kind": "event", "keys": (0..100).map(|n| eid(T, n * 20)).collect::<Vec<_>>()}));
    let range = look(json!({"kind": "event", "subject_id": sid(T, 0), "limit": 100}));
    let pictures = look(json!({"kind": "picture", "keys": (0..100).map(|n| hash(T, n * 10)).collect::<Vec<_>>()}));
    let report = json!({
        "status_computed_p95_ms": p95(computed), "status_cached_p95_ms": p95(cached), "source_p95_ms": p95(sources.clone()), "subject_p95_ms": p95(subjects.clone()),
        "event_p95_ms": p95(events.clone()), "range_p95_ms": p95(range.clone()), "picture_p95_ms": p95(pictures.clone()),
    });
    println!("WP0366_A43 {report}");
    if let Some(out) = std::env::var_os("VOXVULGI_WP0366_A43_OUT") {
        std::fs::write(out, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    }
    assert!(report["status_computed_p95_ms"].as_u64().unwrap() <= 1_000, "{report}");
    assert!(report["status_cached_p95_ms"].as_u64().unwrap() <= 50, "{report}");
    for field in ["source_p95_ms", "subject_p95_ms", "event_p95_ms", "range_p95_ms", "picture_p95_ms"] {
        assert!(report[field].as_u64().unwrap() <= 300, "{field}: {report}");
    }
}

/// A read-only store port over the pinned server's RPC on a copy started `--unauthenticated`:
/// `read` only; nothing is written to the copy's rows.
struct CopyPort {
    port: u16,
}

fn rpc(port: u16, sql: &str, params: &Value) -> Result<Value, String> {
    rpc_as(port, None, sql, params)
}

fn rpc_as(port: u16, token: Option<&str>, sql: &str, params: &Value) -> Result<Value, String> {
    use std::io::{Read, Write};
    let body = json!({"id": 1, "method": "query", "params": [sql, params]}).to_string();
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).map_err(|e| e.to_string())?;
    stream.set_read_timeout(Some(Duration::from_secs(600))).map_err(|e| e.to_string())?;
    let auth = token.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
    let head = format!("POST /rpc HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nSurreal-NS: voxvulgi_trial\r\nSurreal-DB: copy\r\n{auth}\r\n", body.len());
    stream.write_all(head.as_bytes()).and_then(|_| stream.write_all(body.as_bytes())).map_err(|e| e.to_string())?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&response);
    let (head, mut body) = text.split_once("\r\n\r\n").map(|(h, b)| (h.to_ascii_lowercase(), b.to_owned())).unwrap_or_default();
    if head.contains("transfer-encoding: chunked") {
        let (mut out, mut rest) = (String::new(), body.as_str());
        while let Some((size, tail)) = rest.split_once("\r\n") {
            let size = usize::from_str_radix(size.trim(), 16).unwrap_or(0);
            if size == 0 || tail.len() < size {
                break;
            }
            out.push_str(&tail[..size]);
            rest = tail[size..].trim_start_matches("\r\n");
        }
        body = out;
    }
    serde_json::from_str(&body).map_err(|e| e.to_string())
}

impl StorePort for CopyPort {
    fn read(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        let answer = rpc(self.port, sql, &params).map_err(StoreError::Unavailable)?;
        let results = answer["result"].as_array().ok_or_else(|| StoreError::Refused(answer.to_string()))?;
        results.iter().map(|r| if r["status"] == "OK" { Ok(r["result"].clone()) } else { Err(StoreError::Refused(r["result"].to_string())) }).collect()
    }
    fn commit(&self, _: &str, _: Value) -> Result<Vec<Value>, StoreError> {
        Err(StoreError::Refused("the real-copy read never writes".into()))
    }
    fn define(&self, _: &[&str]) -> Result<(), StoreError> {
        Err(StoreError::Refused("the real-copy read never defines".into()))
    }
    fn with_engine_write_lock(&self, _: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError> {
        Err(StoreError::Refused("the real-copy read never locks".into()))
    }
}

struct CopyServer(std::process::Child);

impl Drop for CopyServer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Decision real-data (A38): `VOXVULGI_WP0366_REAL_COPY` names the copied store folder (inside a
/// `VoxVulgi_wp0366_work` folder, never under the app data folder). The pinned server is started on
/// it alone (loopback, `--unauthenticated`, `--deny-net`, the WP-0363 P14 arguments), status is
/// computed once through the read-only port, and the counts and the elapsed time are printed (and
/// written to `VOXVULGI_WP0366_REAL_OUT` when set). Release only; run by MT-05.
#[test]
#[ignore]
fn agent_status_real_copy() {
    let store = PathBuf::from(std::env::var_os("VOXVULGI_WP0366_REAL_COPY").expect("VOXVULGI_WP0366_REAL_COPY names the copied store folder"));
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf()).to_string_lossy().to_ascii_lowercase();
    assert!(canon(&store).contains("voxvulgi_wp0366_work"), "the copy lies inside a VoxVulgi_wp0366_work folder");
    if let Some(app) = std::env::var_os("APPDATA") {
        assert!(!canon(&store).starts_with(&canon(&PathBuf::from(app).join("com.voxvulgi.voxvulgi"))), "never the app data folder");
    }
    let (parent, name) = (store.parent().expect("a parent folder"), store.file_name().expect("a folder name").to_string_lossy().into_owned());
    std::fs::create_dir_all(parent.join("surreal_temporary")).unwrap();
    use std::os::windows::process::CommandExt;
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let child = std::process::Command::new(pinned_server())
        .args(["start", &format!("surrealkv:{name}"), &format!("--bind=127.0.0.1:{port}"), "--unauthenticated", "--default-namespace=voxvulgi_trial",
            "--default-database=copy", "--temporary-directory=surreal_temporary", "--deny-net", "--log=warn"])
        .current_dir(parent).creation_flags(0x0800_0000 | 0x0000_4000)
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .spawn().expect("the pinned surreal.exe starts on the copy");
    let _server = CopyServer(child);
    let deadline = Instant::now() + Duration::from_secs(600);
    while rpc(port, "RETURN 1;", &json!({})).is_err() {
        assert!(Instant::now() < deadline, "the copy server did not answer");
        std::thread::sleep(Duration::from_millis(250));
    }
    let copy = CopyPort { port };
    let today = voxvulgi_kernel::when::day_of(voxvulgi_kernel::now_ms(), voxvulgi_walks::default_offset());
    let started = Instant::now();
    let answer = agent::status(&copy, today, voxvulgi_kernel::now_ms(), &StatusCache::new()).expect("status on the copy");
    let report = json!({"label": "live copy of 2026-12-08 plus WP-0363 P14 writes", "store": store.to_string_lossy(), "elapsed_ms": started.elapsed().as_millis() as u64, "status": answer});
    println!("WP0366_A38 {report}");
    if let Some(out) = std::env::var_os("VOXVULGI_WP0366_REAL_OUT") {
        std::fs::write(out, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    }
}
