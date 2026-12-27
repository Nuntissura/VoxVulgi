//! WP-0366 MT-02: `sourcebook.status` and `sourcebook.lookup` over this file's own fake store
//! (review-1 m17: the crate's tests/support fake is not used or edited). The fake answers exactly
//! the statements of interface.agent_reads, refuses any other statement, records every request and
//! fails any write. Covered: every output field and no other (A30), the status cache with an
//! injected clock, the fresh-cell rule, the read states, withheld pictures, hidden-in-book omission,
//! request order, 100 and 101 keys, every INVALID_INPUT sentence, cursors, the id caps, the 120 KiB
//! stop, BUSY through an injected gate, the request counts of A17 at the largest inputs, and the
//! source rules of agent.rs (A11 to A17).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex};

use serde_json::{json, Value};
use voxvulgi_kernel::{CancelFlag, ErrorCode, SbError, StoreError, StorePort};
use voxvulgi_walks::agent::{self, ReadGate, StatusCache};
use voxvulgi_walks::{Gate, IndexReceipt, RefreshEvidence, RunWork, SaveResult, WalksHost};

// ---- the fake store ----

#[derive(Default)]
struct Fake {
    tables: BTreeMap<&'static str, Vec<Value>>,
    requests: Mutex<Vec<(String, Value)>>,
    writes: Mutex<usize>,
    /// (entered, release): the first two reads wait on both (the BUSY test).
    hold: Option<(Arc<Barrier>, Arc<Barrier>)>,
    held_reads: AtomicUsize,
}

fn text_of(v: &Value) -> String {
    v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string())
}

fn list(params: &Value, name: &str) -> Vec<String> {
    params[name].as_array().map(|a| a.iter().map(text_of).collect()).unwrap_or_default()
}

impl Fake {
    fn rows(&self, table: &str) -> &[Value] {
        self.tables.get(table).map_or(&[], Vec::as_slice)
    }

    fn put(&mut self, table: &'static str, row: Value) {
        self.tables.entry(table).or_default().push(row);
    }

    /// Rows of `table` whose `field` is in `keys`, in key order (point reads).
    fn point(&self, table: &str, field: &str, keys: &[String]) -> Value {
        Value::Array(keys.iter().filter_map(|k| self.rows(table).iter().find(|r| text_of(&r[field]) == *k).cloned()).collect())
    }

    /// Rows of `table` whose `field` is in `keys`, in table order (an IN filter).
    fn within(&self, table: &str, field: &str, keys: &[String]) -> Vec<Value> {
        self.rows(table).iter().filter(|r| keys.contains(&text_of(&r[field]))).cloned().collect()
    }

    fn values(&self, rows: Vec<Value>, field: &str) -> Value {
        Value::Array(rows.into_iter().map(|r| r[field].clone()).collect())
    }

    fn requests(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    fn reset(&self) {
        self.requests.lock().unwrap().clear();
    }

    fn statement(&self, s: &str, params: &Value, ids: &mut Vec<String>) -> Value {
        let is = |t: &str| s == t.trim_end();
        let all = |t: &str| Value::Array(self.rows(t).to_vec());
        if is("SELECT VALUE subject_id FROM sb_subject WHERE sb_state = 'active';") {
            self.values(self.rows("sb_subject").iter().filter(|r| r["sb_state"] == "active").cloned().collect(), "subject_id")
        } else if is("SELECT VALUE source_key FROM sb_source WHERE state = 'out_of_reach' AND via != 'agent' AND via != 'operator';") {
            self.values(self.rows("sb_source").iter().filter(|r| r["state"] == "out_of_reach" && r["via"] != "agent" && r["via"] != "operator").cloned().collect(), "source_key")
        } else if is("SELECT event_id, rev, latest_day, confirm_state FROM sb_event WHERE state = 'active';") {
            Value::Array(self.rows("sb_event").iter().filter(|r| r["state"] == "active").cloned().collect())
        } else if is("SELECT event_id, ev_rev, label FROM sb_cell;") {
            all("sb_cell")
        } else if is(agent::STATUS_BOOK_SQL) {
            let rows: Vec<Value> = self.rows("sb_book_item").iter().filter(|r| r["in_book"] == true && r["hidden_in_book"] == false).take(40_001).cloned().collect();
            self.values(rows, "item_id")
        } else if is("SELECT item_id, state FROM sb_placement WHERE item_id IN $ids;") || is("SELECT event_id, item_id, state FROM sb_placement WHERE item_id IN $ids;") {
            Value::Array(self.within("sb_placement", "item_id", &list(params, "ids")))
        } else if is("SELECT item_id, hidden_everywhere, removed FROM $ids.map(|$i| type::record('sb_item', $i)) WHERE item_id != NONE;") {
            self.point("sb_item", "item_id", &list(params, "ids"))
        } else if is(voxvulgi_subjects::rows::READ_SOURCES_SQL) {
            self.point("sb_source", "source_key", &list(params, "keys"))
        } else if is("SELECT subject_id, source_key, linked FROM sb_source_link WHERE source_key IN $keys;") {
            Value::Array(self.within("sb_source_link", "source_key", &list(params, "keys")))
        } else if is("SELECT * FROM $wk.map(|$k| type::record('sb_walk', $k)) WHERE walk_key != NONE;") {
            self.point("sb_walk", "walk_key", &list(params, "wk"))
        } else if is(voxvulgi_subjects::rows::READ_SUBJECTS_SQL) {
            self.point("sb_subject", "subject_id", &list(params, "keys"))
        } else if is(&voxvulgi_subjects::reads::all_subjects_sql()) {
            all("sb_subject")
        } else if is(agent::SUBJECT_LINKS_SQL) {
            let rows = self.within("sb_source_link", "subject_id", &list(params, "ids")).into_iter().filter(|r| r["linked"] == true).collect();
            self.values(rows, "subject_id")
        } else if is(&agent::events_sql("$keys")) {
            self.point("sb_event", "event_id", &list(params, "keys"))
        } else if is(&agent::events_sql("$ek")) {
            self.point("sb_event", "event_id", &list(params, "ek"))
        } else if is(&agent::events_sql("$ids")) {
            self.point("sb_event", "event_id", ids)
        } else if is(agent::EVENT_CELLS_SQL) {
            self.point("sb_cell", "event_id", &list(params, "keys"))
        } else if is(agent::RANGE_IDS_SQL) {
            let (from, to) = (params["from"].as_u64().unwrap(), params["to"].as_u64().unwrap());
            let mut rows: Vec<&Value> = self.rows("sb_event_subject").iter().filter(|r| {
                r["subject_id"] == params["s"] && r["state"] == "active" && r["linked"] == true && (from..=to).contains(&r["sort_day"].as_u64().unwrap())
            }).collect();
            rows.sort_by(|a, b| (a["sort_day"].as_u64(), text_of(&a["event_id"])).cmp(&(b["sort_day"].as_u64(), text_of(&b["event_id"]))));
            let (n, o) = (params["n"].as_u64().unwrap() as usize, params["o"].as_u64().unwrap() as usize);
            *ids = rows.into_iter().skip(o).take(n).map(|r| text_of(&r["event_id"])).collect();
            Value::Null
        } else if is(agent::PICTURE_ITEMS_SQL) {
            Value::Array(self.within("sb_item", "hash", &list(params, "keys")))
        } else if is("SELECT subject_id, item_id, in_book, hidden_in_book FROM sb_book_item WHERE item_id IN $ids;") {
            Value::Array(self.within("sb_book_item", "item_id", &list(params, "ids")))
        } else {
            panic!("the fake does not know this statement: {s}")
        }
    }
}

impl StorePort for Fake {
    fn read(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        self.requests.lock().unwrap().push((sql.to_owned(), params.clone()));
        if let Some((entered, release)) = self.hold.as_ref().filter(|_| self.held_reads.fetch_add(1, Ordering::SeqCst) < 2) {
            entered.wait();
            release.wait();
        }
        let mut ids = Vec::new();
        Ok(sql.lines().map(|s| self.statement(s.trim(), &params, &mut ids)).collect())
    }
    fn commit(&self, _: &str, _: Value) -> Result<Vec<Value>, StoreError> {
        *self.writes.lock().unwrap() += 1;
        Err(StoreError::Refused("the agent reads never write".into()))
    }
    fn define(&self, _: &[&str]) -> Result<(), StoreError> {
        *self.writes.lock().unwrap() += 1;
        Err(StoreError::Refused("the agent reads never define".into()))
    }
    fn with_engine_write_lock(&self, _: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError> {
        *self.writes.lock().unwrap() += 1;
        Err(StoreError::Refused("the agent reads never lock".into()))
    }
}

/// A host with the fake store and a fixed clock; nothing else is reachable.
struct FakeHost<'f> {
    port: &'f Fake,
    now_ms: i64,
}

impl WalksHost for FakeHost<'_> {
    fn port(&self) -> &dyn StorePort {
        self.port
    }
    fn save(&self, _: &str, _: &str, _: usize, _: &CancelFlag, _: &mut dyn FnMut() -> Result<voxvulgi_annotations::PlanOutcome, SbError>) -> Result<SaveResult, SbError> {
        unreachable!("the agent reads never save")
    }
    fn trace(&self, _: Value) {
        unreachable!("the agent reads record nothing")
    }
    fn new_ids(&self, _: usize) -> Vec<String> {
        unreachable!()
    }
    fn gate(&self) -> Gate {
        Gate { safe_mode: true, installed: true, from_window: false, actor: "agent-1".into(), actor_verified: true, now_ms: self.now_ms }
    }
    fn saves_on(&self) -> bool {
        unreachable!()
    }
    fn evidence(&self) -> Result<Vec<RefreshEvidence>, SbError> {
        unreachable!()
    }
    fn receipt(&self, _: &str) -> Result<Option<IndexReceipt>, SbError> {
        unreachable!()
    }
    fn removed(&self, _: &str, _: &str) -> Result<Vec<String>, SbError> {
        unreachable!()
    }
    fn start_run(&self, _: &'static str, _: String, _: String, _: RunWork) -> Result<Value, SbError> {
        unreachable!("the agent reads start nothing")
    }
}

// ---- rows ----

const TODAY: u32 = 20_261_209;
/// 2026-12-09 12:00 Seoul.
const NOW_MS: i64 = 1_796_785_200_000;

fn sid(n: usize) -> String {
    format!("{n:08x}-0000-4000-8000-{n:012x}")
}
fn iid(n: usize) -> String {
    format!("{n:08x}-1111-4000-8000-{n:012x}")
}
fn eid(n: usize) -> String {
    format!("{:064x}", 0xE000_0000usize + n)
}
fn hash(n: usize) -> String {
    format!("{:064x}", 0xA000_0000usize + n)
}
fn link_of(n: usize) -> String {
    format!("youtube:@channel{n}")
}
fn key_of(n: usize) -> String {
    voxvulgi_subjects::source_key(&link_of(n))
}

fn subject(n: usize, names: &[&str], state: &str) -> Value {
    let names: Vec<Value> = names.iter().map(|t| json!({"name": t, "fold": voxvulgi_annotations::fold_tag_name(t), "match": true})).collect();
    json!({"subject_id": sid(n), "kind": "person", "names": names, "name": names[0]["name"], "name_fold": names[0]["fold"], "sb_state": state, "merged_into": null, "rev": 1})
}
fn source(n: usize, state: &str) -> Value {
    json!({"source_key": key_of(n), "service": "youtube", "profile_link": link_of(n), "profile_id": null, "label": format!("Channel {n}"), "via": "subscription", "state": state, "rev": 1})
}
fn link(subject: usize, source: usize, linked: bool) -> Value {
    json!({"subject_id": sid(subject), "source_key": key_of(source), "linked": linked})
}
fn walk(source: usize, slot: &str, qualifies: bool, reason: &str, success: Option<i64>) -> Value {
    json!({"walk_key": format!("{}.{slot}", key_of(source)), "slot": slot, "qualifies": qualifies, "reason": reason, "success_ms": success, "error_ms": null, "measured_at_ms": 5})
}
fn event(n: usize, name: &str, day: u32, confirmed: bool, state: &str, subjects: &[usize], rev: u64) -> Value {
    let ids: Vec<String> = subjects.iter().map(|s| sid(*s)).collect();
    json!({
        "event_id": eid(n), "name": name, "kind": "concert", "precision": "date", "earliest_day": day, "latest_day": day, "sort_day": day,
        "confirm_state": if confirmed { "confirmed" } else { "unconfirmed" }, "state": state, "subjects_json": serde_json::to_string(&ids).unwrap(),
        "rev": rev, "venue": "a venue", "when_json": "{}", "names_json": "[]",
    })
}
fn evsub(event: usize, subject: usize, day: u32) -> Value {
    json!({"event_id": eid(event), "subject_id": sid(subject), "linked": true, "state": "active", "sort_day": day})
}
fn cell(event: usize, ev_rev: u64, label: &str, colour: &str) -> Value {
    json!({"event_id": eid(event), "ev_rev": ev_rev, "label": label, "colour": colour, "reason": label, "n": 1, "m": 2})
}
fn book(subject: usize, item: usize, in_book: bool, hidden: bool) -> Value {
    json!({"subject_id": sid(subject), "item_id": iid(item), "in_book": in_book, "hidden_in_book": hidden})
}
fn item(n: usize, hidden: bool, removed: bool) -> Value {
    json!({"item_id": iid(n), "hash": hash(n), "hidden_everywhere": hidden, "removed": removed, "media_path": "C:/never/shown.jpg"})
}
fn placement(event: usize, item: usize, state: &str) -> Value {
    json!({"event_id": eid(event), "item_id": iid(item), "state": state})
}

/// Profile A's shape: 5 subjects (1 deleted), 4 sources, 9 events, cells, 10 book items.
fn small() -> Fake {
    let mut f = Fake::default();
    f.put("sb_subject", subject(1, &["Summer", "Haneul"], "active"));
    f.put("sb_subject", subject(2, &["Winter"], "active"));
    f.put("sb_subject", subject(3, &["Summer"], "active"));
    f.put("sb_subject", subject(4, &["Café Girls"], "active"));
    f.put("sb_subject", subject(5, &["Gone"], "deleted"));
    for (n, state) in [(1, "listed"), (2, "out_of_reach"), (3, "listed"), (4, "listed")] {
        f.put("sb_source", source(n, if state == "listed" { "" } else { state }));
    }
    f.put("sb_source_link", link(1, 1, true));
    f.put("sb_source_link", link(2, 1, false));
    f.put("sb_source_link", link(5, 1, true));
    f.put("sb_source_link", link(1, 3, true));
    f.put("sb_walk", walk(1, "clean", true, "dug", Some(111)));
    f.put("sb_walk", walk(1, "last", true, "dug", Some(111)));
    f.put("sb_walk", walk(3, "last", false, "failed", Some(222)));
    let past = [20_261_101, 20_261_102, 20_261_103, 20_261_104, 20_261_105, 20_261_106, 20_261_107];
    let labels = [("dug", "green"), ("partly", "amber"), ("not_started", "grey"), ("before_start", "grey"), ("no_source", "grey")];
    for (i, day) in past.iter().enumerate() {
        f.put("sb_event", event(i + 1, &format!("Past {}", i + 1), *day, i != 0, "active", &[1, 5], 3));
        f.put("sb_event_subject", evsub(i + 1, 1, *day));
        if let Some((label, colour)) = labels.get(i) {
            f.put("sb_cell", cell(i + 1, 3, label, colour));
        }
    }
    f.put("sb_cell", cell(6, 2, "dug", "green")); // stale: ev_rev behind the event's rev
    for (i, day) in [20_261_209, 20_261_224, 20_270_101].iter().enumerate() {
        f.put("sb_event", event(10 + i, &format!("Coming {i}"), *day, i != 1, "active", &[1], 1));
        f.put("sb_event_subject", evsub(10 + i, 1, *day));
        f.put("sb_cell", cell(10 + i, 1, "dug", "green"));
    }
    f.put("sb_event", event(20, "Retired", 20_261_001, true, "deleted", &[1], 1));
    // Items 1 to 10: 1 hidden in book 2 only, 2 hidden everywhere, 3 removed, 4 to 6 placed, 7 to 10 open.
    for n in 1..=10 {
        f.put("sb_item", item(n, n == 2, n == 3));
        f.put("sb_book_item", book(1, n, true, false));
    }
    f.put("sb_book_item", book(2, 1, true, true));
    f.put("sb_book_item", book(4, 1, true, false));
    f.put("sb_book_item", book(5, 1, true, false));
    f.put("sb_book_item", book(2, 11, false, false));
    f.put("sb_placement", placement(1, 4, "confirmed"));
    f.put("sb_placement", placement(2, 5, "by_date"));
    f.put("sb_placement", placement(20, 6, "confirmed"));
    f.put("sb_placement", placement(3, 7, "rejected"));
    f.put("sb_placement", placement(1, 1, "confirmed"));
    f.put("sb_placement", placement(20, 1, "confirmed"));
    f
}

fn fields(v: &Value) -> Vec<String> {
    v.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default()
}

fn sorted(names: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = names.iter().map(|s| s.to_string()).collect();
    out.sort();
    out
}

fn err(r: Result<Value, SbError>) -> (ErrorCode, String) {
    let e = r.expect_err("an error");
    (e.code, e.message)
}

fn look(f: &Fake, input: Value) -> Value {
    agent::lookup(f, &input, TODAY).unwrap_or_else(|e| panic!("{input}: {e:?}"))
}

/// Every row of a paged lookup, and the request counts of each page.
fn all_pages(f: &Fake, mut input: Value) -> (Vec<Value>, Vec<usize>) {
    let (mut rows, mut counts) = (Vec::new(), Vec::new());
    loop {
        f.reset();
        let answer = look(f, input.clone());
        counts.push(f.requests());
        rows.extend(answer["rows"].as_array().unwrap().iter().cloned());
        match answer["next_cursor"].as_str() {
            Some(c) => input["cursor"] = json!(c),
            None => return (rows, counts),
        }
        assert!(counts.len() < 1_000, "paging ends");
    }
}

const STATUS_FIELDS: [&str; 17] = [
    "v", "app_version", "seat", "today", "subjects_active", "events", "colours", "items_in_books", "items_no_event_yet", "sources_out_of_reach", "tasks",
    "waiting_for_operator", "handed_in", "calls_left", "over_limit", "elapsed_ms", "as_of_ms",
];
const ANSWER_FIELDS: [&str; 4] = ["kind", "rows", "next_cursor", "elapsed_ms"];
const SOURCE_FIELDS: [&str; 9] = ["key", "known", "source_key", "normalised", "service", "label", "state", "subjects", "read"];
const EVENT_FIELDS: [&str; 17] = [
    "key", "known", "event_id", "name", "kind", "day_text", "earliest_day", "latest_day", "precision", "confirmed", "upcoming", "subjects", "colour", "label", "n", "m",
    "reason",
];

// ---- status ----

#[test]
fn wp0366_status_fields_values_and_cache() {
    let f = small();
    let cache = StatusCache::new();
    let a = agent::status(&f, TODAY, NOW_MS, &cache).unwrap();
    assert_eq!(f.requests(), 3, "a computation is 3 requests");
    assert_eq!(fields(&a), sorted(&STATUS_FIELDS), "every field and no other");
    assert_eq!(fields(&a["events"]), sorted(&["past", "upcoming", "unconfirmed"]));
    assert_eq!(fields(&a["colours"]), sorted(&["dug", "partly", "not_started", "before_start", "no_source", "not_measured"]));
    assert_eq!((a["v"].clone(), a["today"].clone(), a["as_of_ms"].clone()), (json!(1), json!("2026-12-09"), json!(NOW_MS)));
    for null in ["app_version", "seat", "tasks", "waiting_for_operator", "handed_in", "calls_left"] {
        assert!(a[null].is_null(), "{null}");
    }
    assert_eq!(a["subjects_active"], 4);
    assert_eq!(a["sources_out_of_reach"], 1);
    // 7 past (one unconfirmed), 3 upcoming (2026-12-09 is today: upcoming; one unconfirmed); the retired one is not counted.
    assert_eq!(a["events"], json!({"past": 7, "upcoming": 3, "unconfirmed": 2}));
    // Five fresh labels; event 6's cell is stale and event 7 has none: not measured.
    assert_eq!(a["colours"], json!({"dug": 1, "partly": 1, "not_started": 1, "before_start": 1, "no_source": 1, "not_measured": 2}));
    // Items 1 to 10 in book 1 (item 11 is not in a book); open: 7 to 10 and 1? item 1 is placed (on events 1 and 20).
    assert_eq!((a["items_in_books"].clone(), a["items_no_event_yet"].clone(), a["over_limit"].clone()), (json!(10), json!(4), json!(false)));

    // Cache: within 5,000 ms the same day answers the same counts without a request.
    f.reset();
    let b = agent::status(&f, TODAY, NOW_MS + 5_000, &cache).unwrap();
    assert_eq!((f.requests(), b["as_of_ms"].clone()), (0, json!(NOW_MS)));
    let mut same = b.clone();
    same["elapsed_ms"] = a["elapsed_ms"].clone();
    assert_eq!(same, a);
    let c = agent::status(&f, TODAY, NOW_MS + 5_001, &cache).unwrap();
    assert_eq!((f.requests(), c["as_of_ms"].clone()), (3, json!(NOW_MS + 5_001)), "after 5 s a new computation");
    f.reset();
    let d = agent::status(&f, TODAY + 1, NOW_MS + 5_002, &cache).unwrap();
    assert_eq!((f.requests(), d["today"].clone()), (3, json!("2026-12-10")), "another day computes again");
    assert_eq!(d["events"]["past"], 8);
    assert_eq!(*f.writes.lock().unwrap(), 0);
}

#[test]
fn wp0366_status_over_limit() {
    // 20,001 distinct items: both item counts null and no third request.
    let mut f = Fake::default();
    for n in 0..20_001 {
        f.put("sb_book_item", book(1 + n % 3, n, true, false));
    }
    let a = agent::status(&f, TODAY, NOW_MS, &StatusCache::new()).unwrap();
    assert_eq!((a["over_limit"].clone(), a["items_in_books"].clone(), a["items_no_event_yet"].clone(), f.requests()), (json!(true), Value::Null, Value::Null, 2));
    // 40,001 rows over 2 items.
    let mut f = Fake::default();
    for n in 0..40_001 {
        f.put("sb_book_item", book(n, n % 2, true, false));
    }
    let a = agent::status(&f, TODAY, NOW_MS, &StatusCache::new()).unwrap();
    assert_eq!((a["over_limit"].clone(), a["items_in_books"].clone()), (json!(true), Value::Null));
    // 20,000 distinct items are counted, bound once in one request.
    let mut f = Fake::default();
    for n in 0..20_000 {
        f.put("sb_book_item", book(1, n, true, false));
    }
    let a = agent::status(&f, TODAY, NOW_MS, &StatusCache::new()).unwrap();
    assert_eq!((a["over_limit"].clone(), a["items_in_books"].clone(), a["items_no_event_yet"].clone(), f.requests()), (json!(false), json!(20_000), json!(20_000), 3));
    assert_eq!(f.requests.lock().unwrap()[2].1["ids"].as_array().unwrap().len(), 20_000);
}

#[test]
fn wp0366_dispatch_status_input_and_unknown_name() {
    let f = small();
    let host = FakeHost { port: &f, now_ms: NOW_MS };
    let gate = ReadGate::new(2);
    assert_eq!(err(agent::dispatch_with(&host, "sourcebook.status", &json!({"x": 1}), &gate)), (ErrorCode::InvalidInput, agent::STATUS_ONLY.to_owned()));
    assert_eq!(err(agent::dispatch_with(&host, "sourcebook.status", &json!([]), &gate)).1, agent::STATUS_ONLY);
    let a = agent::dispatch_with(&host, "sourcebook.status", &json!({}), &gate).unwrap();
    assert_eq!(a["today"], "2026-12-09", "the Seoul day of the host clock");
    assert!(agent::dispatch_with(&host, "sourcebook.status", &Value::Null, &gate).is_ok());
    assert_eq!(err(agent::dispatch_with(&host, "sourcebook.depth.check", &json!({}), &gate)).0, ErrorCode::InvalidInput);
    assert_eq!(gate.held(), 0, "the guard released on every path");
    assert_eq!(agent::AGENT_DESCRIPTORS.iter().map(|d| (d.name, d.effect, d.max_input_bytes)).collect::<Vec<_>>(), [
        ("sourcebook.status", voxvulgi_kernel::Effect::Read, 4_096), ("sourcebook.lookup", voxvulgi_kernel::Effect::Read, 65_536),
    ]);
    assert_eq!(voxvulgi_walks::DESCRIPTORS.len(), 4);
}

// ---- lookups ----

#[test]
fn wp0366_lookup_sources() {
    let f = small();
    let keys = json!([
        key_of(1), link_of(3), {"service": "youtube", "url": "https://www.youtube.com/@channel4"}, key_of(2), "youtube:@nobody",
        {"service": "instagram", "url": "https://www.instagram.com/someone/"}, {"service": "tiktok", "url": "https://www.tiktok.com/@someone"},
        {"service": "image", "url": "https://example.com/gallery"}, "0123456789abcdef0123456789abcdef",
    ]);
    let a = look(&f, json!({"kind": "source", "keys": keys}));
    assert!(f.requests() <= 3);
    assert_eq!(fields(&a), sorted(&ANSWER_FIELDS));
    let rows = a["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 9);
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(row["key"], keys[i], "request order");
    }
    let known = &rows[0];
    assert_eq!(fields(known), sorted(&SOURCE_FIELDS));
    assert_eq!(fields(&known["read"]), sorted(&["state", "reason", "as_of_ms"]));
    assert_eq!((known["normalised"].clone(), known["state"].clone(), known["service"].clone()), (json!(link_of(1)), json!("listed"), json!("youtube")));
    // Linked only (subject 2's link is detached) and active only (subject 5 is deleted).
    assert_eq!(known["subjects"], json!([{"subject_id": sid(1), "name": "Summer"}]));
    assert_eq!(known["read"], json!({"state": "read_to_end", "reason": null, "as_of_ms": 111}));
    assert_eq!(rows[1]["read"], json!({"state": "not_read_to_end", "reason": "failed", "as_of_ms": 222}));
    assert_eq!((rows[1]["source_key"].clone(), rows[1]["normalised"].clone()), (json!(key_of(3)), json!(link_of(3))));
    assert_eq!(rows[2]["read"]["state"], "not_measured", "a link normalised from {{service, url}}");
    assert_eq!(rows[2]["source_key"], key_of(4));
    assert_eq!((rows[3]["state"].clone(), rows[3]["read"]["state"].clone()), (json!("out_of_reach"), json!("out_of_reach")));
    assert_eq!(rows[4], json!({"key": "youtube:@nobody", "known": false, "source_key": voxvulgi_subjects::source_key("youtube:@nobody"), "normalised": "youtube:@nobody"}));
    for (i, service) in [(5, "instagram"), (6, "tiktok"), (7, "image")] {
        let link = voxvulgi_subjects::profile_link(service, keys[i]["url"].as_str().unwrap(), None).link;
        assert_eq!(rows[i], json!({"key": keys[i], "known": false, "source_key": voxvulgi_subjects::source_key(&link), "normalised": link}), "{service}");
    }
    assert_eq!(rows[8], json!({"key": keys[8], "known": false, "source_key": keys[8], "normalised": null}));
    assert!(a["next_cursor"].is_null());
}

#[test]
fn wp0366_lookup_subjects() {
    let f = small();
    let keys = json!([sid(2), "summer", "HANEUL", "café girls", sid(5), "nobody", "a:b", hash(1), 7]);
    let a = look(&f, json!({"kind": "subject", "keys": keys}));
    assert!(f.requests() <= 2);
    let rows = a["rows"].as_array().unwrap();
    let ids: Vec<(Value, Value)> = rows.iter().map(|r| (r["key"].clone(), r["subject_id"].clone())).collect();
    assert_eq!(ids, [
        (keys[0].clone(), json!(sid(2))), (keys[1].clone(), json!(sid(1))), (keys[1].clone(), json!(sid(3))), (keys[2].clone(), json!(sid(1))),
        (keys[3].clone(), json!(sid(4))), (keys[4].clone(), json!(sid(5))), (keys[5].clone(), Value::Null), (keys[6].clone(), Value::Null),
        (keys[7].clone(), Value::Null), (keys[8].clone(), Value::Null),
    ], "two subjects with one name give two rows; 'a:b' and a 64-hex string stay names");
    assert_eq!(fields(&rows[1]), sorted(&["key", "known", "subject_id", "kind", "name", "names", "active", "sources_linked"]));
    assert_eq!(rows[1]["names"], json!(["Summer", "Haneul"]));
    assert_eq!((rows[1]["active"].clone(), rows[1]["sources_linked"].clone(), rows[1]["kind"].clone()), (json!(true), json!(2), json!("person")));
    assert_eq!((rows[5]["active"].clone(), rows[5]["sources_linked"].clone()), (json!(false), json!(0)), "a deleted subject");
    for row in &rows[6..] {
        assert_eq!(fields(row), sorted(&["key", "known"]));
        assert_eq!(row["known"], false);
    }
}

#[test]
fn wp0366_lookup_events_by_key() {
    let f = small();
    let keys = json!([eid(1), eid(6), eid(7), eid(10), eid(20), "nope", eid(99)]);
    let a = look(&f, json!({"kind": "event", "keys": keys}));
    assert!(f.requests() <= 3);
    let rows = a["rows"].as_array().unwrap();
    assert_eq!(fields(&rows[0]), sorted(&EVENT_FIELDS));
    assert_eq!((rows[0]["colour"].clone(), rows[0]["label"].clone(), rows[0]["n"].clone(), rows[0]["m"].clone(), rows[0]["reason"].clone()), (json!("green"), json!("dug"), json!(1), json!(2), json!("dug")));
    assert_eq!(rows[0]["subjects"], json!([{"subject_id": sid(1), "name": "Summer"}]), "the deleted subject 5 is left out");
    assert_eq!((rows[0]["confirmed"].clone(), rows[0]["upcoming"].clone(), rows[0]["day_text"].clone()), (json!(false), json!(false), json!("Sun 1 Nov 2026")));
    for i in [1, 2, 3] {
        for field in ["colour", "label", "n", "m", "reason"] {
            assert!(rows[i][field].is_null(), "row {i} {field}: the stale cell, no cell and upcoming answer null");
        }
    }
    assert_eq!(rows[3]["upcoming"], true);
    for row in &rows[4..] {
        assert_eq!(row, &json!({"key": row["key"], "known": false}), "a retired event or an unknown key");
    }
}

#[test]
fn wp0366_lookup_event_range_and_cursor() {
    let mut f = small();
    for n in 0..600 {
        let day = voxvulgi_kernel::when::add_days(20_250_101, n as i32);
        f.put("sb_event", event(1_000 + n, &format!("Day {n}"), day, true, "active", &[9], 1));
        f.put("sb_event_subject", evsub(1_000 + n, 9, day));
    }
    f.put("sb_subject", subject(9, &["Range"], "active"));
    let input = json!({"kind": "event", "subject_id": sid(9), "limit": 100});
    let (rows, counts) = all_pages(&f, input);
    assert_eq!(rows.len(), 600);
    assert!(counts.iter().all(|c| *c <= 3), "{counts:?}");
    assert!(rows.iter().all(|r| r["key"].is_null()), "range rows have key null");
    let ids: Vec<String> = rows.iter().map(|r| r["event_id"].as_str().unwrap().to_owned()).collect();
    assert_eq!(ids, (0..600).map(|n| eid(1_000 + n)).collect::<Vec<_>>(), "day order, each once");
    // Default 50; from_day and to_day.
    let a = look(&f, json!({"kind": "event", "subject_id": sid(9)}));
    assert_eq!(a["rows"].as_array().unwrap().len(), 50);
    assert!(a["next_cursor"].is_string());
    let b = look(&f, json!({"kind": "event", "subject_id": sid(9), "from_day": "2025-01-03", "to_day": "2025-01-05"}));
    assert_eq!(b["rows"].as_array().unwrap().iter().map(|r| r["event_id"].clone()).collect::<Vec<_>>(), [json!(eid(1_002)), json!(eid(1_003)), json!(eid(1_004))]);
    assert!(b["next_cursor"].is_null());
    // Subject 1's range drops the retired event and keeps day order.
    let c = look(&f, json!({"kind": "event", "subject_id": sid(1), "from_day": "2026-11-01"}));
    assert_eq!(c["rows"].as_array().unwrap().len(), 10);
    // A cursor belongs to its request.
    let cursor = a["next_cursor"].clone();
    let foreign = json!({"kind": "event", "subject_id": sid(1), "cursor": cursor});
    assert_eq!(err(agent::lookup(&f, &foreign, TODAY)), (ErrorCode::InvalidInput, agent::BAD_CURSOR.to_owned()));
    let other_kind = json!({"kind": "subject", "keys": ["x"], "cursor": cursor});
    assert_eq!(err(agent::lookup(&f, &other_kind, TODAY)).1, agent::BAD_CURSOR);
    assert_eq!(err(agent::lookup(&f, &json!({"kind": "event", "subject_id": sid(9), "cursor": "c1.zz"}), TODAY)).1, agent::BAD_CURSOR);
    let again = look(&f, json!({"kind": "event", "subject_id": sid(9), "cursor": cursor}));
    assert_eq!(again["rows"][0]["event_id"], eid(1_050), "round trip");
}

#[test]
fn wp0366_lookup_pictures() {
    let f = small();
    let keys = json!([hash(1), hash(2), hash(3), hash(4), hash(7), hash(99)]);
    let a = look(&f, json!({"kind": "picture", "keys": keys}));
    assert!(f.requests() <= 3);
    let rows = a["rows"].as_array().unwrap();
    assert_eq!(fields(&rows[0]), sorted(&["key", "known", "withheld", "item_id", "subjects", "events"]));
    // Book 2 hides item 1 and subject 5 is deleted; event 20 is retired.
    assert_eq!(rows[0]["subjects"], json!([{"subject_id": sid(4), "name": "Café Girls"}, {"subject_id": sid(1), "name": "Summer"}]));
    assert_eq!(rows[0]["events"], json!([{"event_id": eid(1), "name": "Past 1", "day_text": "Sun 1 Nov 2026"}]));
    assert_eq!(rows[1], json!({"key": hash(2), "known": true, "withheld": true}), "hidden everywhere");
    assert_eq!(rows[2], json!({"key": hash(3), "known": true, "withheld": true}), "removed");
    assert_eq!(rows[3]["events"].as_array().unwrap().len(), 1);
    assert_eq!(rows[4]["events"], json!([]), "a rejected placement is not placed");
    assert_eq!(rows[5], json!({"key": hash(99), "known": false}));
    assert!(!a.to_string().contains("media_path") && !a.to_string().contains("shown.jpg"));
}

#[test]
fn wp0366_lookup_invalid_inputs() {
    let f = small();
    let bad = |input: Value| err(agent::lookup(&f, &input, TODAY));
    let keys101: Vec<String> = (0..101).map(hash).collect();
    let cases = [
        (json!({"keys": [1]}), agent::BAD_KIND), (json!({"kind": "link", "keys": [1]}), agent::BAD_KIND),
        (json!({"kind": "source"}), agent::BAD_KEYS), (json!({"kind": "source", "keys": []}), agent::BAD_KEYS),
        (json!({"kind": "picture", "keys": keys101}), agent::BAD_KEYS), (json!({"kind": "subject", "keys": "x"}), agent::BAD_KEYS),
        (json!({"kind": "source", "keys": ["nope"]}), agent::BAD_SOURCE), (json!({"kind": "source", "keys": ["vimeo:x"]}), agent::BAD_SOURCE),
        (json!({"kind": "source", "keys": [{"service": "vimeo", "url": "https://vimeo.com/x"}]}), agent::BAD_SOURCE),
        (json!({"kind": "source", "keys": [{"service": "youtube"}]}), agent::BAD_SOURCE),
        (json!({"kind": "picture", "keys": [hash(1).to_uppercase()]}), agent::BAD_PICTURE), (json!({"kind": "picture", "keys": ["abc"]}), agent::BAD_PICTURE),
        (json!({"kind": "event"}), agent::NEEDS_KEYS), (json!({"kind": "event", "subject_id": 5}), agent::NEEDS_KEYS),
        (json!({"kind": "event", "subject_id": sid(1), "from_day": "2026-13-01"}), agent::BAD_DAYS),
        (json!({"kind": "event", "subject_id": sid(1), "from_day": "2026-12-09", "to_day": "2026-12-08"}), agent::BAD_DAYS),
        (json!({"kind": "event", "subject_id": sid(1), "to_day": 20_261_208}), agent::BAD_DAYS),
        (json!({"kind": "event", "subject_id": sid(1), "limit": 0}), agent::BAD_LIMIT), (json!({"kind": "event", "subject_id": sid(1), "limit": 101}), agent::BAD_LIMIT),
        (json!({"kind": "subject", "keys": ["x"], "cursor": "nope"}), agent::BAD_CURSOR),
    ];
    for (input, sentence) in cases {
        assert_eq!(bad(input.clone()), (ErrorCode::InvalidInput, sentence.to_owned()), "{input}");
    }
    let keys100: Vec<String> = (0..100).map(hash).collect();
    assert_eq!(look(&f, json!({"kind": "picture", "keys": keys100}))["rows"].as_array().unwrap().len(), 100, "100 keys are accepted");
    assert_eq!(*f.writes.lock().unwrap(), 0);
}

// ---- caps, budgets and the gate (A16, A17) ----

#[test]
fn wp0366_request_counts_at_the_largest_inputs() {
    let mut f = Fake::default();
    // 100 sources linked to 450 subjects (4 or 5 each, all distinct), every one with two walks.
    for s in 0..450 {
        f.put("sb_subject", subject(s, &[&format!("Subject {s}")], "active"));
        f.put("sb_source_link", link(s, s % 100, true));
    }
    for n in 0..100 {
        f.put("sb_source", source(n, ""));
        f.put("sb_walk", walk(n, "last", true, "dug", Some(1)));
        f.put("sb_walk", walk(n, "clean", true, "dug", Some(1)));
    }
    let keys: Vec<String> = (0..100).map(key_of).collect();
    let input = json!({"kind": "source", "keys": keys});
    f.reset();
    let first = look(&f, input.clone());
    assert_eq!(f.requests(), 3);
    let ids: BTreeSet<String> = first["rows"].as_array().unwrap().iter().flat_map(|r| r["subjects"].as_array().unwrap().iter().map(|s| s["subject_id"].as_str().unwrap().to_owned())).collect();
    assert!(ids.len() <= 400 && first["next_cursor"].is_string(), "ends at 400 subject ids with next_cursor: {}", ids.len());
    let (rows, counts) = all_pages(&f, input);
    assert_eq!(rows.iter().map(|r| r["key"].clone()).collect::<Vec<_>>(), keys.iter().map(|k| json!(k)).collect::<Vec<_>>());
    assert!(counts.iter().all(|c| *c <= 3));
    assert!(f.requests.lock().unwrap().iter().all(|(_, p)| p.as_object().unwrap().values().all(|v| v.as_array().map_or(true, |a| a.len() <= 500))));

    // 100 subject keys: 2 requests.
    let names: Vec<String> = (0..100).map(|s| format!("subject {s}")).collect();
    f.reset();
    look(&f, json!({"kind": "subject", "keys": names}));
    assert_eq!(f.requests(), 2);

    // 100 event keys and pictures placed on 10 events each.
    for n in 0..1_000 {
        f.put("sb_event", event(n, &format!("Event {n}"), 20_250_101, true, "active", &[n % 450, (n + 1) % 450], 1));
        f.put("sb_cell", cell(n, 1, "dug", "green"));
    }
    let ekeys: Vec<String> = (0..100).map(eid).collect();
    f.reset();
    look(&f, json!({"kind": "event", "keys": ekeys}));
    assert_eq!(f.requests(), 3);
    for n in 0..100 {
        f.put("sb_item", item(n, false, false));
        f.put("sb_book_item", book(n % 450, n, true, false));
        for e in 0..10 {
            f.put("sb_placement", placement(n * 10 + e, n, "confirmed"));
        }
    }
    let pkeys: Vec<String> = (0..100).map(hash).collect();
    let pinput = json!({"kind": "picture", "keys": pkeys});
    f.reset();
    let p = look(&f, pinput.clone());
    assert_eq!(f.requests(), 3);
    let events: usize = p["rows"].as_array().unwrap().iter().map(|r| r["events"].as_array().unwrap().len()).sum();
    assert!(events <= 500 && p["next_cursor"].is_string(), "the 500-id cap: {events}");
    let (rows, counts) = all_pages(&f, pinput);
    assert_eq!(rows.len(), 100);
    assert!(counts.iter().all(|c| *c <= 3));
    assert_eq!(*f.writes.lock().unwrap(), 0);
}

#[test]
fn wp0366_answer_cap_stops_at_a_whole_row() {
    let mut f = Fake::default();
    let long = "N".repeat(200);
    for e in 0..10 {
        f.put("sb_event", event(e, &format!("{long}{e}"), 20_250_101, true, "active", &[], 1));
    }
    for n in 0..100 {
        f.put("sb_item", item(n, false, false));
        for e in 0..10 {
            f.put("sb_placement", placement(e, n, "confirmed"));
        }
    }
    let keys: Vec<String> = (0..100).map(hash).collect();
    let input = json!({"kind": "picture", "keys": keys});
    let a = look(&f, input.clone());
    let size = a.to_string().len();
    let n = a["rows"].as_array().unwrap().len();
    assert!(size <= agent::ANSWER_CAP_BYTES && n < 100 && a["next_cursor"].is_string(), "{size} bytes, {n} rows");
    assert!(a["rows"].as_array().unwrap().iter().all(|r| r["events"].as_array().unwrap().len() == 10), "whole rows");
    let (rows, _) = all_pages(&f, input);
    assert_eq!(rows.iter().map(|r| r["key"].clone()).collect::<Vec<_>>(), keys.iter().map(|k| json!(k)).collect::<Vec<_>>());
}

#[test]
fn wp0366_third_read_is_busy() {
    let (entered, release) = (Arc::new(Barrier::new(3)), Arc::new(Barrier::new(3)));
    let mut f = small();
    f.hold = Some((Arc::clone(&entered), Arc::clone(&release)));
    let f = Arc::new(f);
    let gate = Arc::new(ReadGate::new(2));
    let runs: Vec<_> = (0..2).map(|_| {
        let (f, gate) = (Arc::clone(&f), Arc::clone(&gate));
        std::thread::spawn(move || {
            let host = FakeHost { port: &*f, now_ms: NOW_MS };
            agent::dispatch_with(&host, "sourcebook.lookup", &json!({"kind": "subject", "keys": ["Winter"]}), &gate).map(|a| a["rows"].as_array().unwrap().len())
        })
    }).collect();
    entered.wait();
    assert_eq!(gate.held(), 2);
    let host = FakeHost { port: &*f, now_ms: NOW_MS };
    let busy = agent::dispatch_with(&host, "sourcebook.lookup", &json!({"kind": "subject", "keys": ["Winter"]}), &gate).unwrap_err();
    assert_eq!((busy.code, busy.message.as_str(), busy.retry_after_ms), (ErrorCode::Busy, agent::BUSY, Some(500)));
    release.wait();
    for run in runs {
        assert_eq!(run.join().unwrap().unwrap(), 1);
    }
    assert_eq!(gate.held(), 0);
}

// ---- source rules (A17) ----

#[test]
fn wp0366_agent_source_rules() {
    let src = include_str!("../src/agent.rs");
    let code = src.split("\n#[cfg(test)]").next().unwrap();
    for word in ["CREATE", "UPDATE", "UPSERT", "DELETE", "RELATE", "INSERT", "DEFINE", "REMOVE", "remove_file", "RETURN"] {
        assert!(!code.contains(word), "agent.rs holds {word}");
    }
    for call in ["read_keyed", "event_rows", "item_flags", "book_rows_every", "subject_rows", "source_rows", "link_rows", "member_rows", "book_rows_by_key", "placements_of_items", "walk_rows", "cell_rows", ".chunks("] {
        assert!(!code.contains(call), "agent.rs calls {call}");
    }
    for forbidden in ["media_path", "sb_note", "note_text", "trace(", "emit("] {
        assert!(!code.contains(forbidden), "agent.rs names {forbidden}");
    }
    // Every statement the fake saw in this file's runs starts with SELECT or LET (checked here on the texts).
    for sql in [agent::STATUS_COUNTS_SQL, agent::STATUS_BOOK_SQL, agent::STATUS_SHELF_SQL, agent::SOURCE_LINKS_SQL, agent::SUBJECT_LINKS_SQL, agent::EVENT_CELLS_SQL, agent::RANGE_IDS_SQL, agent::PICTURE_ITEMS_SQL, agent::PICTURE_PLACES_SQL] {
        for s in sql.lines() {
            assert!(s.starts_with("SELECT ") || s.starts_with("LET $ids = (SELECT "), "{s}");
        }
    }
}
