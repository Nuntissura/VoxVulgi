//! Test support for voxvulgi_walks: an in-memory store that understands exactly the statement
//! shapes the walks (and the readers they call) send, and a host whose engine readers, save gate,
//! clock and run table are fakes with counters. Nothing is written outside memory.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::thread::JoinHandle;

use serde_json::{json, Value};
use voxvulgi_annotations::{commit_outcome, CommitOutcome, PlanOutcome};
use voxvulgi_kernel::{CancelFlag, ErrorCode, SbError, StoreError, StorePort};
use voxvulgi_walks::{Gate, IndexReceipt, RefreshEvidence, RunCtx, RunWork, SaveResult, WalksHost};

/// Tables of records by key.
#[derive(Default)]
pub struct FakePort {
    pub tables: Mutex<BTreeMap<String, BTreeMap<String, Value>>>,
    pub reads: AtomicU64,
    pub commits: AtomicU64,
    pub statements: Mutex<Vec<String>>,
    /// Fails every read after this many more reads (u64::MAX: never).
    pub fail_after: AtomicU64,
}

fn cmp(a: &Value, b: &Value) -> std::cmp::Ordering {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64().unwrap_or(0.0).partial_cmp(&y.as_f64().unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal),
        (Value::String(x), Value::String(y)) => x.cmp(y),
        _ => a.to_string().cmp(&b.to_string()),
    }
}

impl FakePort {
    pub fn new() -> FakePort {
        FakePort { fail_after: AtomicU64::new(u64::MAX), ..FakePort::default() }
    }

    pub fn put(&self, table: &str, key: &str, row: Value) {
        self.tables.lock().unwrap().entry(table.into()).or_default().insert(key.into(), row);
    }

    pub fn get(&self, table: &str, key: &str) -> Option<Value> {
        self.tables.lock().unwrap().get(table).and_then(|t| t.get(key)).cloned()
    }

    pub fn rows(&self, table: &str) -> Vec<Value> {
        self.tables.lock().unwrap().get(table).map(|t| t.values().cloned().collect()).unwrap_or_default()
    }

    pub fn keys(&self, table: &str) -> Vec<String> {
        self.tables.lock().unwrap().get(table).map(|t| t.keys().cloned().collect()).unwrap_or_default()
    }

    pub fn requests(&self) -> u64 {
        self.reads.load(Ordering::SeqCst) + self.commits.load(Ordering::SeqCst)
    }

    /// `SELECT VALUE [... identity ...] FROM media_source_membership WHERE source_subscription_id IN [$sid, $sid_uuid]`.
    fn members(&self, params: &Value) -> Value {
        let sid = params["sid"].clone();
        let rows: Vec<Value> = self
            .rows("media_source_membership")
            .into_iter()
            .filter(|r| r["source_subscription_id"] == sid)
            .map(|r| {
                let key = format!("{}__{}", r["service"].as_str().unwrap_or_default(), r["media_id"].as_str().unwrap_or_default());
                let item = self.get("media_source_identity", &key).map(|i| i["library_item_id"].clone()).unwrap_or(Value::Null);
                json!([r["service"], r["media_id"], item, r.get("created_at_ms").cloned().unwrap_or(Value::Null), r.get("updated_at_ms").cloned().unwrap_or(Value::Null)])
            })
            .collect();
        Value::Array(rows)
    }

    fn select(&self, sql: &str, params: &Value) -> Result<Value, StoreError> {
        let refuse = |why: &str| StoreError::Refused(format!("{why}: {sql}"));
        let body = sql.trim().trim_end_matches(';');
        if body.contains("FROM media_source_membership") {
            return Ok(self.members(params));
        }
        let from_at = body.find(" FROM ").ok_or_else(|| refuse("no FROM"))?;
        let rest = &body[from_at + 6..];
        let (source, tail) = if rest.starts_with('$') {
            let end = rest.find(" WHERE ").unwrap_or(rest.len());
            (&rest[..end], &rest[end..])
        } else {
            let end = rest.find(' ').unwrap_or(rest.len());
            (&rest[..end], &rest[end..])
        };
        let mut rows: Vec<Value> = if let Some(param) = source.strip_prefix('$') {
            let param: String = param.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            let table = source.split("type::record('").nth(1).and_then(|t| t.split('\'').next()).ok_or_else(|| refuse("no table"))?;
            let keys: Vec<String> = params[param.as_str()].as_array().cloned().unwrap_or_default().iter().filter_map(|k| k.as_str().map(str::to_owned)).collect();
            keys.iter().filter_map(|k| self.get(table, k)).collect()
        } else {
            self.rows(source)
        };
        let (where_part, order_part, limit) = {
            let order_at = tail.find(" ORDER BY ");
            let limit_at = tail.find(" LIMIT ");
            let where_end = order_at.or(limit_at).unwrap_or(tail.len());
            let where_part = tail[..where_end].trim().strip_prefix("WHERE ").unwrap_or("").to_owned();
            let order = order_at.map(|o| tail[o + 10..limit_at.unwrap_or(tail.len())].to_owned());
            let limit = limit_at.and_then(|l| {
                let n = tail[l + 7..].trim();
                n.strip_prefix('$').map_or_else(|| n.parse::<usize>().ok(), |p| params[p].as_u64().map(|v| v as usize))
            });
            (where_part, order, limit)
        };
        for cond in where_part.split(" AND ").map(str::trim).filter(|c| !c.is_empty()) {
            let parts: Vec<&str> = cond.splitn(3, ' ').collect();
            let (field, op, operand) = (parts[0], parts.get(1).copied().unwrap_or(""), parts.get(2).copied().unwrap_or(""));
            let wanted = if operand == "NONE" {
                Value::Null
            } else if let Some(p) = operand.strip_prefix('$') {
                params[p].clone()
            } else if operand.starts_with('\'') {
                json!(operand.trim_matches('\''))
            } else {
                serde_json::from_str(&operand.replace('\'', "\"")).map_err(|_| refuse("operand"))?
            };
            rows.retain(|r| {
                let v = r.get(field).cloned().unwrap_or(Value::Null);
                match op {
                    "=" => v == wanted,
                    "!=" if operand == "NONE" => !v.is_null(),
                    "!=" => v != wanted,
                    "IN" => wanted.as_array().is_some_and(|a| a.contains(&v)),
                    _ => false,
                }
            });
        }
        if let Some(order) = order_part {
            let keys: Vec<(String, bool)> = order.split(',').map(|p| {
                let mut w = p.split_whitespace();
                (w.next().unwrap_or_default().to_owned(), w.next() == Some("DESC"))
            }).collect();
            rows.sort_by(|a, b| {
                for (k, desc) in &keys {
                    let o = cmp(&a[k.as_str()], &b[k.as_str()]);
                    let o = if *desc { o.reverse() } else { o };
                    if o.is_ne() {
                        return o;
                    }
                }
                std::cmp::Ordering::Equal
            });
        }
        if let Some(n) = limit {
            rows.truncate(n);
        }
        if let Some(list) = body.strip_prefix("SELECT VALUE [").and_then(|s| s.split("] FROM").next()) {
            let fields: Vec<&str> = list.split(',').map(str::trim).collect();
            rows = rows.iter().map(|r| Value::Array(fields.iter().map(|f| r.get(*f).cloned().unwrap_or(Value::Null)).collect())).collect();
        } else if let Some(field) = body.strip_prefix("SELECT VALUE ").and_then(|s| s.split(' ').next()) {
            rows = rows.iter().map(|r| r.get(field).cloned().unwrap_or(Value::Null)).collect();
        }
        Ok(Value::Array(rows))
    }

    fn apply_commit(&self, params: &Value) -> Result<Vec<Value>, StoreError> {
        let rows = params["rows"].as_array().cloned().unwrap_or_default();
        let mut tables = self.tables.lock().unwrap();
        let current: Vec<u64> = rows
            .iter()
            .map(|r| tables.get(r["table"].as_str().unwrap_or_default()).and_then(|t| t.get(r["key"].as_str().unwrap_or_default())).and_then(|row| row["rev"].as_u64()).unwrap_or(0))
            .collect();
        if current.iter().zip(&rows).all(|(c, r)| Some(*c) == r["expected_rev"].as_u64()) {
            for r in &rows {
                let table = r["table"].as_str().unwrap_or_default().to_owned();
                let record = tables.entry(table).or_default().entry(r["key"].as_str().unwrap_or_default().to_owned()).or_insert_with(|| json!({}));
                for (k, v) in r["fields"].as_object().cloned().unwrap_or_default() {
                    record[k.as_str()] = v;
                }
            }
        }
        Ok(vec![Value::Null, Value::Null, json!(current)])
    }
}

impl StorePort for FakePort {
    fn read(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        let n = self.reads.fetch_add(1, Ordering::SeqCst);
        if n >= self.fail_after.load(Ordering::SeqCst) {
            return Err(StoreError::Unavailable("planted failure".into()));
        }
        self.statements.lock().unwrap().push(sql.to_owned());
        let mut params = params;
        let mut out = Vec::new();
        for statement in sql.split(";\n") {
            match statement.strip_prefix("LET $").and_then(|s| s.split_once(" = ")) {
                Some((name, inner)) => {
                    let inner = inner.trim_end_matches(';');
                    params[name] = match inner.strip_prefix("<uuid>$") {
                        Some(p) => params[p].clone(),
                        None => self.select(inner, &params)?,
                    };
                    out.push(Value::Null);
                }
                None => out.push(self.select(statement, &params)?),
            }
        }
        Ok(out)
    }
    fn commit(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        self.commits.fetch_add(1, Ordering::SeqCst);
        if sql != voxvulgi_walks::WALKS_COMMIT_SQL {
            return Err(StoreError::Refused("only the walks commit".into()));
        }
        self.apply_commit(&params)
    }
    fn define(&self, _: &[&str]) -> Result<(), StoreError> {
        Ok(())
    }
    fn with_engine_write_lock(&self, work: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError> {
        work()
    }
}

/// The tests' now: 2026-12-08 12:00 in Seoul.
pub fn now_ms() -> i64 {
    noon(20261208)
}
pub const DAY_MS: i64 = 86_400_000;

pub struct FakeHost {
    pub port: FakePort,
    pub traces: Mutex<Vec<Value>>,
    pub runs: Mutex<BTreeMap<String, Result<Value, (SbError, Value)>>>,
    pub handles: Mutex<Vec<JoinHandle<()>>>,
    pub cancels: Mutex<BTreeMap<String, CancelFlag>>,
    pub safe_mode: AtomicBool,
    pub saves_on: AtomicBool,
    pub refuse_runs: AtomicBool,
    /// The clock: now and how far each gate() call moves it.
    pub now: AtomicI64,
    pub step: AtomicI64,
    pub evidence: Mutex<Vec<RefreshEvidence>>,
    pub receipts: Mutex<BTreeMap<String, IndexReceipt>>,
    pub removals: Mutex<BTreeMap<String, Vec<String>>>,
    pub evidence_calls: AtomicU64,
    pub receipt_calls: AtomicU64,
    pub removed_calls: AtomicU64,
    /// Cancels the flag of every run at the next engine read.
    pub cancel_at_engine_read: AtomicBool,
    /// Turns saves off (the app closing) during the next engine read.
    pub close_at_engine_read: AtomicBool,
    /// BUSY answers still to give, and the hold each save reports.
    pub busy_left: AtomicU64,
    pub busy_answers: AtomicU64,
    pub hold_ms: AtomicU64,
    pub saves: AtomicU64,
    pub save_sizes: Mutex<Vec<usize>>,
    ids: AtomicU64,
}

impl FakeHost {
    pub fn new() -> FakeHost {
        FakeHost {
            port: FakePort::new(),
            traces: Mutex::new(Vec::new()),
            runs: Mutex::new(BTreeMap::new()),
            handles: Mutex::new(Vec::new()),
            cancels: Mutex::new(BTreeMap::new()),
            safe_mode: AtomicBool::new(false),
            saves_on: AtomicBool::new(true),
            refuse_runs: AtomicBool::new(false),
            now: AtomicI64::new(now_ms()),
            step: AtomicI64::new(0),
            evidence: Mutex::new(Vec::new()),
            receipts: Mutex::new(BTreeMap::new()),
            removals: Mutex::new(BTreeMap::new()),
            evidence_calls: AtomicU64::new(0),
            receipt_calls: AtomicU64::new(0),
            removed_calls: AtomicU64::new(0),
            cancel_at_engine_read: AtomicBool::new(false),
            close_at_engine_read: AtomicBool::new(false),
            busy_left: AtomicU64::new(0),
            busy_answers: AtomicU64::new(0),
            hold_ms: AtomicU64::new(3),
            saves: AtomicU64::new(0),
            save_sizes: Mutex::new(Vec::new()),
            ids: AtomicU64::new(1),
        }
    }

    /// A leaked host, so a background run can hold it.
    pub fn leaked() -> &'static FakeHost {
        Box::leak(Box::new(FakeHost::new()))
    }

    pub fn traces_of(&self, phase: &str) -> Vec<Value> {
        self.traces.lock().unwrap().iter().filter(|t| t["phase"] == phase).cloned().collect()
    }

    /// Waits for every started run; answers the result of `run_id`.
    pub fn wait(&self, run_id: &str) -> Result<Value, (SbError, Value)> {
        loop {
            let handles: Vec<JoinHandle<()>> = std::mem::take(&mut *self.handles.lock().unwrap());
            if handles.is_empty() {
                break;
            }
            for h in handles {
                h.join().unwrap();
            }
        }
        self.runs.lock().unwrap().get(run_id).cloned().unwrap_or_else(|| Err((SbError::invalid_input("no such run"), Value::Null)))
    }

    fn engine_read(&self) {
        if self.close_at_engine_read.load(Ordering::SeqCst) {
            self.saves_on.store(false, Ordering::SeqCst);
        }
        if self.cancel_at_engine_read.load(Ordering::SeqCst) {
            for flag in self.cancels.lock().unwrap().values() {
                flag.cancel();
            }
        }
    }
}

impl WalksHost for FakeHost {
    fn port(&self) -> &dyn StorePort {
        &self.port
    }
    fn save(&self, _command: &str, _op: &str, items: usize, _cancel: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SaveResult, SbError> {
        if self.busy_left.load(Ordering::SeqCst) > 0 {
            self.busy_left.fetch_sub(1, Ordering::SeqCst);
            self.busy_answers.fetch_add(1, Ordering::SeqCst);
            return Err(SbError::new(ErrorCode::Busy, "Four saves are waiting; try again.").with_retry_after(1));
        }
        self.saves.fetch_add(1, Ordering::SeqCst);
        self.save_sizes.lock().unwrap().push(items);
        for _ in 0..5 {
            match plan()? {
                PlanOutcome::Planned(p) => {
                    assert!(p.entries.is_empty(), "walk and cell plans carry no journal entry");
                    let results = self.port.commit(p.commit_sql, p.params.clone())?;
                    match commit_outcome(&p, &results)? {
                        CommitOutcome::Applied => return Ok(SaveResult { applied: true, seqs: Vec::new(), hold_ms: self.hold_ms.load(Ordering::SeqCst) }),
                        CommitOutcome::Stale { .. } => continue,
                    }
                }
                _ => return Ok(SaveResult { applied: false, seqs: Vec::new(), hold_ms: 1 }),
            }
        }
        Err(SbError::invalid_input("stale five times"))
    }
    fn trace(&self, row: Value) {
        self.traces.lock().unwrap().push(row);
    }
    fn new_ids(&self, n: usize) -> Vec<String> {
        (0..n).map(|_| format!("00000000-0000-4000-8000-{:012}", self.ids.fetch_add(1, Ordering::SeqCst))).collect()
    }
    fn gate(&self) -> Gate {
        let now = self.now.fetch_add(self.step.load(Ordering::SeqCst), Ordering::SeqCst);
        Gate { safe_mode: self.safe_mode.load(Ordering::SeqCst), installed: false, from_window: false, actor: "operator".into(), actor_verified: true, now_ms: now }
    }
    fn saves_on(&self) -> bool {
        self.saves_on.load(Ordering::SeqCst)
    }
    fn evidence(&self) -> Result<Vec<RefreshEvidence>, SbError> {
        self.engine_read();
        self.evidence_calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.evidence.lock().unwrap().clone())
    }
    fn receipt(&self, subscription_id: &str) -> Result<Option<IndexReceipt>, SbError> {
        self.engine_read();
        self.receipt_calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.receipts.lock().unwrap().get(subscription_id).cloned())
    }
    fn removed(&self, _service: &str, subscription_id: &str) -> Result<Vec<String>, SbError> {
        self.engine_read();
        self.removed_calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.removals.lock().unwrap().get(subscription_id).cloned().unwrap_or_default())
    }
    fn start_run(&self, _kind: &'static str, run_id: String, _input_hash: String, work: RunWork) -> Result<Value, SbError> {
        if self.refuse_runs.load(Ordering::SeqCst) {
            return Err(SbError::new(ErrorCode::Busy, "Another run is running; try again."));
        }
        let cancel = CancelFlag::new();
        self.cancels.lock().unwrap().insert(run_id.clone(), cancel.clone());
        // The host outlives the run: tests that start runs use a leaked host.
        let host: &'static FakeHost = unsafe { &*(self as *const FakeHost) };
        let id = run_id.clone();
        let handle = std::thread::spawn(move || {
            let progress = |_: &voxvulgi_walks::Progress| {};
            let ctx = RunCtx { run_id: id.clone(), cancel, progress: &progress };
            let result = work(host, &ctx).map(|(report, _)| report);
            host.runs.lock().unwrap().insert(id, result);
        });
        self.handles.lock().unwrap().push(handle);
        Ok(json!({"run_id": run_id}))
    }
}

/// Tests of one binary that use the process-wide queue run one at a time.
pub fn serial() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(())).lock().unwrap_or_else(|p| p.into_inner())
}

/// A run context for direct colour_pass calls.
pub fn with_ctx<T>(run_id: &str, cancel: CancelFlag, f: impl FnOnce(&RunCtx) -> T) -> T {
    let progress = |_: &voxvulgi_walks::Progress| {};
    let ctx = RunCtx { run_id: run_id.into(), cancel, progress: &progress };
    f(&ctx)
}

/// A uuid-shaped subject id; `space` keeps the ids of different tests apart.
pub fn sid(space: u32, n: u32) -> String {
    format!("7a4f2c1e-9b3d-4e5f-8a6b-{:06x}{:06x}", space, n)
}

/// A 64-hex event id.
pub fn eid(name: &str) -> String {
    voxvulgi_calendar::sha_hex(name)
}

/// Epoch ms of noon of a day in Seoul.
pub fn noon(day: u32) -> i64 {
    voxvulgi_kernel::when::epoch_ms_of(day, 12 * 60, 540)
}

/// The day `n` days from the test's today (2026-12-08).
pub fn day(n: i32) -> u32 {
    voxvulgi_kernel::when::add_days(20261208, n)
}

/// Fixture writers over the fake store and host.
impl FakeHost {
    pub fn subject(&self, id: &str, kind: &str, state: &str) {
        self.port.put("sb_subject", id, json!({"subject_id": id, "kind": kind, "names": [{"name": id, "fold": id, "match": true}], "name": id, "name_fold": id, "begin_date": null, "sb_state": state, "merged_into": null, "rev": 1, "field_save": {}}));
    }

    /// A source of `service` for `url`; answers its key.
    pub fn source(&self, service: &str, url: &str, state: &str) -> String {
        let link = voxvulgi_subjects::profile_link(service, url, None).link;
        let key = voxvulgi_subjects::source_key(&link);
        self.port.put("sb_source", &key, json!({"source_key": key, "service": service, "profile_link": link, "profile_id": null, "label": format!("Label {link}"), "via": if state == "out_of_reach" { "old_job" } else { "subscription" }, "state": state, "rev": 1, "field_save": {}}));
        key
    }

    pub fn link(&self, subject: &str, key: &str, linked: bool) {
        self.port.put("sb_source_link", &format!("{subject}.{key}"), json!({"subject_id": subject, "source_key": key, "linked": linked, "synced_at_ms": null, "sync": null, "rev": 1, "field_save": {}}));
    }

    pub fn member(&self, group: &str, person: &str, linked: bool) {
        self.port.put("sb_member", &format!("{group}.{person}"), json!({"group_id": group, "person_id": person, "linked": linked, "rev": 1, "field_save": {}}));
    }

    /// An event of `subjects` from `first` to `last` (rev 1, confirmed, active).
    pub fn event(&self, id: &str, first: u32, last: u32, subjects: &[&str]) {
        self.event_with(id, first, last, subjects, 1, "active", None);
    }

    pub fn event_with(&self, id: &str, first: u32, last: u32, subjects: &[&str], rev: u64, state: &str, offset: Option<i32>) {
        let list: Vec<&str> = subjects.to_vec();
        self.port.put("sb_event", id, json!({
            "event_id": id, "origin": "quick", "name": "Fansign", "names_json": "[]", "kind": "fansign", "when_json": "{}", "precision": "date", "earliest_day": first,
            "latest_day": last, "sort_day": first, "offset_min": offset, "confirm_state": "confirmed", "folded": false, "state": state,
            "subjects_json": serde_json::to_string(&list).unwrap(), "rev": rev, "field_save": {}, "created_at_ms": 1, "updated_at_ms": 1,
        }));
        for s in subjects {
            self.port.put("sb_event_subject", &format!("{id}.{s}"), json!({"event_id": id, "subject_id": s, "linked": true, "state": state, "sort_day": first, "rev": 1}));
        }
    }

    /// A subscription's evidence (YouTube unless the URL says otherwise).
    pub fn subscription(&self, ev: RefreshEvidence) {
        self.evidence.lock().unwrap().push(ev);
    }

    /// A membership row with its identity and library item (`library`: None, or (id, status)).
    pub fn membership(&self, sub: &str, service: &str, media_id: &str, library: Option<(&str, &str)>, created: Option<i64>, updated: Option<i64>) {
        self.port.put("media_source_membership", &format!("{sub}.{media_id}"), json!({"source_subscription_id": sub, "service": service, "media_id": media_id, "created_at_ms": created, "updated_at_ms": updated}));
        if let Some((id, status)) = library {
            self.port.put("media_source_identity", &format!("{service}__{media_id}"), json!({"library_item_id": id}));
            self.port.put("library_item", id, json!({"vv_id": id, "file_status": status}));
        }
    }

    pub fn upload(&self, service: &str, media_id: &str, at: i64) {
        let key = voxvulgi_subjects::archiver::metadata_key(service, media_id);
        self.port.put("media_provider_metadata", &key, json!({"service": service, "media_id": media_id, "published_at_ms": at}));
    }

    pub fn item_state(&self, sub: &str, service: &str, media_id: &str, state: &str) {
        self.port.put("provider_subscription_item", &format!("{sub}.{media_id}"), json!({"service": service, "subscription_id": sub, "media_id": media_id, "state": state, "published_at_ms": null}));
    }

    /// A good complete check at `at` with no limit (the receipt).
    pub fn receipt_ok(&self, sub: &str, at: i64) {
        self.receipts.lock().unwrap().insert(sub.into(), receipt(at));
    }
}

/// A complete receipt whose window holds `at`.
pub fn receipt(at: i64) -> IndexReceipt {
    IndexReceipt {
        job_id: "job-1".into(), started_at_ms: Some(at - 60_000), updated_at_ms: at + 1_000, phase: "complete".into(), source_complete: true, requested_limit: None,
        effective_limit: None, canary_only: false, discovered: 0, held: 0,
    }
}

/// Evidence of a YouTube subscription of `url` with a success time and an error time.
pub fn evidence(service: &str, id: &str, url: &str, success: Option<i64>, error: Option<i64>) -> RefreshEvidence {
    RefreshEvidence {
        service: service.into(), subscription_id: id.into(), source_url: url.into(), canonical_profile_id: None, active: true, success_ms: success, error_ms: error,
        page_limit: if service == "image" { Some(5) } else { None }, include_posts: true, include_reels: true, row_updated_ms: if service == "instagram" { success } else { None },
    }
}

/// A source fully read at `at`: `n` dated and downloaded items (first upload `first`), linked to
/// `subject`; answers its key.
pub fn full_source(host: &FakeHost, subject: &str, name: &str, at: i64, first: i64, n: usize) -> String {
    let url = format!("https://www.youtube.com/@{name}");
    let key = host.source("youtube", &url, "normal");
    host.link(subject, &key, true);
    let sub = format!("sub-{name}");
    host.subscription(evidence("youtube", &sub, &url, Some(at), None));
    host.receipt_ok(&sub, at);
    for i in 0..n {
        let media = format!("{name}-v{i}");
        let item = format!("{name}-item{i}");
        host.membership(&sub, "youtube", &media, Some((&item, "available")), Some(first), Some(at));
        host.upload("youtube", &media, first + i as i64 * DAY_MS);
    }
    key
}
