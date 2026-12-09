//! The colour run (decisions colour-run, pacing-and-saves): one process-wide queue of requests,
//! one colour run at a time, a settle wait, passes that measure sources and compute cells, the
//! put-back of a failed or cancelled pass, the bounded BUSY retry and the all-events bound.
//!
//! Reads and computing run outside any lock; under the save gate only one conditional commit of a
//! chunk runs (no journal line). Cancel is looked at during the settle wait, between subjects and
//! sources, before every engine read and before every save; whether saves are on (the closing
//! flag) before every save.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value};
use voxvulgi_annotations::PlanOutcome;
use voxvulgi_calendar::rows::{event_rows, normal_id, EventRow};
use voxvulgi_kernel::store_ext::read_at;
use voxvulgi_kernel::when::day_of;
use voxvulgi_kernel::{ErrorCode, SbError, StoreError, StorePort};

use crate::archiver::subscription_facts;
use crate::cells::{event_cell, window_of, KnownSource, SourceGraph};
use crate::measure::{measure_source, LimitProof};
use crate::rows::{cell_rows, plan_cells, plan_walks, walk_rows, CellRow, WalkRow};
use crate::*;

pub const RUN_COLOURS: &str = "colour_pass";
pub const COMMAND: &str = "sourcebook.depth.check";

/// What a colour run is asked to do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Request {
    /// Subject ids whose sources are measured and whose events are computed.
    pub measure: Vec<String>,
    /// Subject ids whose events are computed from stored walks.
    pub compute: Vec<String>,
    pub events: Vec<String>,
    /// Events whose cell is missing or stale.
    pub sweep: bool,
    /// Every active event again, at most ALL_EVENTS_MAX a run.
    pub all_events: bool,
    /// A key served at most once in OPEN_COLOURS_EVERY_MS.
    pub throttle: Option<String>,
}

/// The run's report (`sourcebook.run.status` result).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ColourReport {
    pub passes: u64,
    pub subjects: u64,
    pub sources: u64,
    pub subscriptions: u64,
    pub members_read: u64,
    pub receipts_read: u64,
    pub events: u64,
    pub cells_written: u64,
    pub cells_unchanged: u64,
    pub walks_written: u64,
    pub green: u64,
    pub amber: u64,
    pub grey: u64,
    pub chunks: u64,
    pub busy_waits: u64,
    pub max_hold_ms: u64,
    pub store_requests: u64,
    pub evidence_ms: u64,
    pub read_ms: u64,
    pub elapsed_ms: u64,
    pub put_back: bool,
    pub cancelled: bool,
}

impl ColourReport {
    fn add(&mut self, o: &ColourReport) {
        let pairs = [
            (&mut self.passes, o.passes), (&mut self.subjects, o.subjects), (&mut self.sources, o.sources), (&mut self.subscriptions, o.subscriptions),
            (&mut self.members_read, o.members_read), (&mut self.receipts_read, o.receipts_read), (&mut self.events, o.events),
            (&mut self.cells_written, o.cells_written), (&mut self.cells_unchanged, o.cells_unchanged), (&mut self.walks_written, o.walks_written),
            (&mut self.green, o.green), (&mut self.amber, o.amber), (&mut self.grey, o.grey), (&mut self.chunks, o.chunks), (&mut self.busy_waits, o.busy_waits),
            (&mut self.store_requests, o.store_requests), (&mut self.evidence_ms, o.evidence_ms), (&mut self.read_ms, o.read_ms),
        ];
        for (mine, theirs) in pairs {
            *mine += theirs;
        }
        self.max_hold_ms = self.max_hold_ms.max(o.max_hold_ms);
    }

    /// The trace row's counts (no names, links, titles or ids of subscriptions).
    fn trace(&self, run_id: &str, phase: &str) -> Value {
        json!({
            "run_id": run_id, "phase": phase, "subjects": self.subjects, "sources": self.sources, "subscriptions": self.subscriptions,
            "members_read": self.members_read, "receipts_read": self.receipts_read, "events": self.events, "cells_written": self.cells_written,
            "cells_unchanged": self.cells_unchanged, "walks_written": self.walks_written, "chunks": self.chunks, "busy_waits": self.busy_waits,
            "max_hold_ms": self.max_hold_ms, "store_requests": self.store_requests, "evidence_ms": self.evidence_ms, "elapsed_ms": self.elapsed_ms,
            "put_back": self.put_back,
        })
    }
}

/// The process-wide queue, the single flight and the throttle times.
#[derive(Default)]
struct Queue {
    measure: BTreeSet<String>,
    compute: BTreeSet<String>,
    events: BTreeSet<String>,
    sweep: bool,
    all_events: bool,
    /// The last event id an all-events pass reached at its bound; the next run continues after it.
    all_cursor: Option<String>,
    /// The run that put the all-events flag back at its bound (it does not take it again).
    all_held_by: Option<String>,
    last_request_ms: i64,
    running: Option<String>,
    throttle: BTreeMap<String, i64>,
}

impl Queue {
    fn add(&mut self, r: &Request) {
        self.measure.extend(r.measure.iter().map(|s| normal_id(s)));
        self.compute.extend(r.compute.iter().map(|s| normal_id(s)));
        self.events.extend(r.events.iter().cloned());
        self.sweep |= r.sweep;
        self.all_events |= r.all_events;
    }

    /// Takes everything `run_id` may take (the all-events flag stays when that run put it back).
    fn take(&mut self, run_id: &str) -> Request {
        let all = self.all_events && self.all_held_by.as_deref() != Some(run_id);
        if all {
            self.all_events = false;
            self.all_held_by = None;
        }
        Request {
            measure: std::mem::take(&mut self.measure).into_iter().collect(),
            compute: std::mem::take(&mut self.compute).into_iter().collect(),
            events: std::mem::take(&mut self.events).into_iter().collect(),
            sweep: std::mem::take(&mut self.sweep),
            all_events: all,
            throttle: None,
        }
    }
}

fn queue() -> MutexGuard<'static, Queue> {
    static QUEUE: OnceLock<Mutex<Queue>> = OnceLock::new();
    QUEUE.get_or_init(|| Mutex::new(Queue::default())).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn is_empty(r: &Request) -> bool {
    r.measure.is_empty() && r.compute.is_empty() && r.events.is_empty() && !r.sweep && !r.all_events
}

/// Adds a request to the queue and answers the id of the running or started colour run. None in
/// Safe Mode, while saves are off, when throttled (the request is not queued), or when the run
/// table refuses (the queue keeps the request for the next one).
pub fn request(host: &dyn WalksHost, request: Request) -> Option<String> {
    let gate = host.gate();
    let run_id = {
        let mut q = queue();
        if let Some(key) = &request.throttle {
            if q.throttle.get(key).is_some_and(|t| gate.now_ms - t < OPEN_COLOURS_EVERY_MS) {
                return None;
            }
            q.throttle.insert(key.clone(), gate.now_ms);
        }
        if request.all_events {
            q.all_cursor = None;
            q.all_held_by = None;
        }
        q.add(&request);
        q.last_request_ms = gate.now_ms;
        if let Some(run) = &q.running {
            return Some(run.clone());
        }
        if gate.safe_mode || !host.saves_on() {
            return None;
        }
        let run_id = host.new_ids(1).remove(0);
        q.running = Some(run_id.clone());
        run_id
    };
    let work: RunWork = Box::new(run_work);
    match host.start_run(RUN_COLOURS, run_id.clone(), voxvulgi_calendar::sha_hex(&format!("colours\n{run_id}")), work) {
        Ok(answer) => Some(answer["run_id"].as_str().unwrap_or(&run_id).to_owned()),
        Err(_) => {
            let mut q = queue();
            if q.running.as_deref() == Some(run_id.as_str()) {
                q.running = None;
            }
            None
        }
    }
}

/// The id of the colour run that is running or waiting.
pub fn pending_run() -> Option<String> {
    queue().running.clone()
}

/// Clears the single flight when the run ends in any way (a panic included).
struct Flight(String);

impl Drop for Flight {
    fn drop(&mut self) {
        let mut q = queue();
        if q.running.as_deref() == Some(self.0.as_str()) {
            q.running = None;
        }
    }
}

fn cancelled_error() -> SbError {
    SbError::new(ErrorCode::Cancelled, "Measuring the colours was cancelled; check again to finish.")
}

/// Waits until no request arrived for SETTLE_MS (at most SETTLE_MAX_MS) on the host's clock,
/// looking at the cancel flag every SETTLE_POLL_MS.
fn settle(host: &dyn WalksHost, ctx: &RunCtx) -> Result<(), SbError> {
    let started = host.gate().now_ms;
    loop {
        if ctx.cancel.is_cancelled() {
            return Err(cancelled_error());
        }
        let now = host.gate().now_ms;
        let last = queue().last_request_ms;
        if now - last >= SETTLE_MS || now - started >= SETTLE_MAX_MS {
            return Ok(());
        }
        (ctx.progress)(&Progress { phase: "settle", done: 0, total: 0, per_item_ms: 0 });
        std::thread::sleep(Duration::from_millis(SETTLE_POLL_MS));
    }
}

/// The run: settle, take the whole queue, one pass, again until the queue is empty. A pass that
/// ends in an error or a cancel puts what it took back and ends the run.
fn run_work(host: &dyn WalksHost, ctx: &RunCtx) -> Result<(Value, Value), (SbError, Value)> {
    let _flight = Flight(ctx.run_id.clone());
    let started = Instant::now();
    let mut total = ColourReport::default();
    host.trace(total.trace(&ctx.run_id, "start"));
    let ended = loop {
        if let Err(e) = settle(host, ctx) {
            total.cancelled = true;
            break Err(e);
        }
        let taken = {
            let mut q = queue();
            let taken = q.take(&ctx.run_id);
            if is_empty(&taken) {
                q.running = None;
                break Ok(());
            }
            taken
        };
        match colour_pass(host, &taken, ctx) {
            Ok(report) => total.add(&report),
            Err(e) => {
                let mut q = queue();
                q.add(&taken);
                q.running = None;
                total.put_back = true;
                total.cancelled = e.code == ErrorCode::Cancelled;
                break Err(e);
            }
        }
    };
    total.elapsed_ms = started.elapsed().as_millis() as u64;
    host.trace(total.trace(&ctx.run_id, "end"));
    let value = serde_json::to_value(&total).unwrap_or(Value::Null);
    match ended {
        Ok(()) => Ok((value.clone(), value)),
        Err(e) => Err((e, value)),
    }
}

/// A store port that counts its requests.
struct Counting<'a>(&'a dyn StorePort, &'a AtomicU64);

impl StorePort for Counting<'_> {
    fn read(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        self.1.fetch_add(1, Ordering::Relaxed);
        self.0.read(sql, params)
    }
    fn commit(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        self.1.fetch_add(1, Ordering::Relaxed);
        self.0.commit(sql, params)
    }
    fn define(&self, statements: &[&str]) -> Result<(), StoreError> {
        self.0.define(statements)
    }
    fn with_engine_write_lock(&self, work: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError> {
        self.0.with_engine_write_lock(work)
    }
}

/// One pass's working state.
struct Pass<'a> {
    host: &'a dyn WalksHost,
    ctx: &'a RunCtx<'a>,
    port: Counting<'a>,
    now: i64,
    report: ColourReport,
    evidence: Option<Vec<RefreshEvidence>>,
    /// Stored or newly measured walks by source key: (last, clean).
    walks: BTreeMap<String, (Option<WalkRow>, Option<WalkRow>)>,
    /// The subjects, members, links and linked sources, read once a pass (D-A17).
    graph: Option<SourceGraph>,
    /// Every active event row, read once a pass when needed.
    active: Option<Vec<EventRow>>,
    saves: u64,
}

impl Pass<'_> {
    fn check_cancel(&self) -> Result<(), SbError> {
        if self.ctx.cancel.is_cancelled() {
            return Err(cancelled_error());
        }
        Ok(())
    }

    fn progress(&self, phase: &'static str, done: usize, total: usize) {
        (self.ctx.progress)(&Progress { phase, done: done as u64, total: total as u64, per_item_ms: 0 });
    }

    fn graph(&mut self) -> Result<&SourceGraph, SbError> {
        if self.graph.is_none() {
            self.graph = Some(SourceGraph::read(&self.port)?);
        }
        Ok(self.graph.as_ref().expect("read above"))
    }

    fn sources_of(&mut self, subject: &str) -> Result<(bool, Vec<(String, bool, bool)>), SbError> {
        Ok(self.graph()?.known(subject))
    }

    /// Every active event row (one request a pass).
    fn active_events(&mut self) -> Result<&Vec<EventRow>, SbError> {
        if self.active.is_none() {
            self.active = Some(read_at(&self.port, voxvulgi_calendar::reads::ACTIVE_EVENTS_SQL, json!({}), 0)?);
        }
        Ok(self.active.as_ref().expect("read above"))
    }

    /// Reads the stored walks of sources not read yet.
    fn load_walks(&mut self, keys: &BTreeSet<String>) -> Result<(), SbError> {
        let missing: Vec<String> = keys.iter().filter(|k| !self.walks.contains_key(*k)).cloned().collect();
        if missing.is_empty() {
            return Ok(());
        }
        let mut stored = walk_rows(&self.port, &missing)?;
        for key in missing {
            self.walks.insert(key.clone(), stored.remove(&key).unwrap_or_default());
        }
        Ok(())
    }

    /// Measures reachable sources from the evidence and saves their walks (changed `clean` records
    /// and every `last` record); answers the keys whose walk content changed.
    fn measure(&mut self, keys: &BTreeSet<String>) -> Result<BTreeSet<String>, SbError> {
        let mut changed = BTreeSet::new();
        if keys.is_empty() {
            return Ok(changed);
        }
        self.load_walks(keys)?;
        if self.evidence.is_none() {
            self.check_cancel()?;
            let started = Instant::now();
            self.evidence = Some(self.host.evidence()?);
            self.report.evidence_ms += started.elapsed().as_millis() as u64;
        }
        let evidence = self.evidence.clone().unwrap_or_default();
        let refs: Vec<voxvulgi_subjects::SubscriptionRef> = evidence.iter().map(RefreshEvidence::subscription_ref).collect();
        let rows: BTreeMap<String, voxvulgi_subjects::SourceRow> = {
            let graph = self.graph()?;
            keys.iter().filter_map(|k| Some((k.clone(), graph.sources.get(k)?.clone()))).collect()
        };
        let mut to_save: Vec<WalkRow> = Vec::new();
        let started = Instant::now();
        for (done, key) in keys.iter().enumerate() {
            self.check_cancel()?;
            self.progress("measure", done, keys.len());
            let Some(source) = rows.get(key) else { continue };
            let (stored_last, stored_clean) = self.walks.get(key).cloned().unwrap_or_default();
            let mut facts = Vec::new();
            for sub in voxvulgi_subjects::sync::matching_subscriptions(source, &refs) {
                let Some(ev) = evidence.iter().find(|e| e.subscription_id == sub.subscription_id && e.service == sub.service) else { continue };
                let stored_limit = [&stored_last, &stored_clean]
                    .into_iter()
                    .flatten()
                    .find(|w| w.facts().sub.as_deref() == Some(ev.subscription_id.as_str()) && w.success_ms.is_some() && w.success_ms == ev.success_ms)
                    .and_then(|w| Some((w.success_ms?, LimitProof::of_walk(w)?)));
                if stored_limit.is_none() && ev.success_ms.is_some() {
                    self.report.receipts_read += 1;
                }
                let f = subscription_facts(&self.port, self.host, ev, stored_limit, &self.ctx.cancel)?;
                self.report.subscriptions += 1;
                self.report.members_read += f.members.len() as u64;
                facts.push(f);
            }
            let (last, clean) = measure_source(key, &facts, stored_clean.as_ref(), self.now);
            let differs = |stored: &Option<WalkRow>, now: &WalkRow| stored.as_ref().is_none_or(|s| s.hash != now.hash);
            if differs(&stored_last, &last) || clean.as_ref().is_some_and(|c| differs(&stored_clean, c)) {
                changed.insert(key.clone());
            }
            self.report.sources += 1;
            to_save.push(last.clone());
            to_save.extend(clean.clone());
            self.walks.insert(key.clone(), (Some(last), clean.or(stored_clean)));
        }
        self.report.read_ms += started.elapsed().as_millis() as u64;
        for chunk in to_save.chunks(CHUNK_WALKS) {
            let rows = chunk.to_vec();
            let (written, _) = self.save(chunk.len(), &mut |port: &dyn StorePort| plan_walks(port, &rows, true))?;
            self.report.walks_written += written;
        }
        Ok(changed)
    }

    /// One save with the bounded BUSY retry; answers (records written, hold).
    fn save(&mut self, items: usize, plan: &mut dyn FnMut(&dyn StorePort) -> Result<PlanOutcome, SbError>) -> Result<(u64, u64), SbError> {
        if self.saves > 0 {
            std::thread::sleep(Duration::from_millis(PAUSE_BETWEEN_CHUNKS_MS));
        }
        self.saves += 1;
        let mut tries = 0;
        loop {
            self.check_cancel()?;
            if !self.host.saves_on() {
                return Err(SbError::new(ErrorCode::JournalUnavailable, "Sourcebook saves are off or VoxVulgi is closing; the colours are measured again later."));
            }
            let op = self.host.new_ids(1).remove(0);
            let mut planned = 0u64;
            let port = &self.port;
            let result = self.host.save(COMMAND, &op, items.max(1), &self.ctx.cancel, &mut || {
                let outcome = plan(port)?;
                planned = match &outcome {
                    PlanOutcome::Planned(p) => p.expected.len() as u64,
                    _ => 0,
                };
                if planned > 0 {
                    port.1.fetch_add(1, Ordering::Relaxed);
                }
                Ok(outcome)
            });
            match result {
                Ok(saved) => {
                    let written = if saved.applied { planned } else { 0 };
                    if saved.applied {
                        self.report.chunks += 1;
                    }
                    self.report.max_hold_ms = self.report.max_hold_ms.max(saved.hold_ms);
                    self.host.trace(json!({"run_id": self.ctx.run_id, "phase": "chunk", "rows": written, "hold_ms": saved.hold_ms, "chunks": self.report.chunks, "busy_waits": self.report.busy_waits, "max_hold_ms": self.report.max_hold_ms}));
                    return Ok((written, saved.hold_ms));
                }
                Err(e) if e.code == ErrorCode::Busy && tries < BUSY_RETRIES => {
                    tries += 1;
                    self.report.busy_waits += 1;
                    std::thread::sleep(Duration::from_millis(e.retry_after_ms.unwrap_or(voxvulgi_kernel::SaveGate::BUSY_RETRY_AFTER_MS)));
                }
                Err(e) => {
                    if e.code == ErrorCode::Busy {
                        self.host.trace(json!({"run_id": self.ctx.run_id, "phase": "chunk", "rows": 0, "chunks": self.report.chunks, "busy_waits": self.report.busy_waits, "max_hold_ms": self.report.max_hold_ms}));
                    }
                    return Err(e);
                }
            }
        }
    }

    /// The subjects that count any of `sources` (linked to it, or members of a group linked to it).
    fn counting_subjects(&mut self, sources: &BTreeSet<String>) -> Result<BTreeSet<String>, SbError> {
        if sources.is_empty() {
            return Ok(BTreeSet::new());
        }
        Ok(self.graph()?.counting(sources))
    }
}

/// Saves the next chunk is sized for, from the last one's hold (toward CELL_TARGET_HOLD_MS).
fn next_chunk(rows: usize, hold_ms: u64) -> usize {
    ((rows as u64 * CELL_TARGET_HOLD_MS / hold_ms.max(1)) as usize).clamp(CHUNK_CELLS_MIN, CHUNK_CELLS_MAX)
}

/// One pass of decision colour-run over what was taken: measure the subjects' reachable sources,
/// save their walks, compute the cells of the events concerned from the walks and save the cells
/// whose hash differs. Without the queue and the settle wait (the run calls it; tests call it
/// directly). An all-events pass computes at most ALL_EVENTS_MAX events after the queue's cursor;
/// when more remain, the queue keeps the flag with the last event id as its cursor.
pub fn colour_pass(host: &dyn WalksHost, taken: &Request, ctx: &RunCtx) -> Result<ColourReport, SbError> {
    let started = Instant::now();
    let counter = AtomicU64::new(0);
    let now = host.gate().now_ms;
    let today = day_of(now, default_offset());
    let mut pass = Pass {
        host, ctx, port: Counting(host.port(), &counter), now, report: ColourReport { passes: 1, ..ColourReport::default() }, evidence: None,
        walks: BTreeMap::new(), graph: None, active: None, saves: 0,
    };
    // (1) measure the subjects' reachable sources
    let measured: Vec<String> = taken.measure.iter().map(|s| normal_id(s)).collect::<BTreeSet<_>>().into_iter().take(MAX_RUN_SUBJECTS).collect();
    let mut keys = BTreeSet::new();
    for subject in &measured {
        pass.check_cancel()?;
        let (active, known) = pass.sources_of(subject)?;
        if active {
            pass.report.subjects += 1;
            keys.extend(known.into_iter().filter(|(_, oor, _)| !oor).map(|(k, _, _)| k));
        }
    }
    let changed = pass.measure(&keys)?;
    // (2) the events to compute
    let mut subjects: BTreeSet<String> = measured.iter().cloned().collect();
    subjects.extend(taken.compute.iter().map(|s| normal_id(s)));
    subjects.extend(pass.counting_subjects(&changed)?);
    // The events of the subjects: the active events whose subject list names one of them (the
    // calendar keeps sb_event_subject linked exactly for the subjects of that list), from one read.
    let mut events: BTreeMap<String, EventRow> = BTreeMap::new();
    if !subjects.is_empty() {
        pass.check_cancel()?;
        let of_subjects = pass.active_events()?.iter().filter(|e| e.subject_ids().iter().any(|s| subjects.contains(s)));
        events.extend(of_subjects.map(|e| (e.event_id.clone(), e.clone())).collect::<Vec<_>>());
    }
    let queued: Vec<String> = taken.events.iter().filter(|e| !events.contains_key(*e)).cloned().collect();
    match &pass.active {
        Some(active) => events.extend(active.iter().filter(|e| queued.contains(&e.event_id)).map(|e| (e.event_id.clone(), e.clone())).collect::<Vec<_>>()),
        None => events.extend(event_rows(&pass.port, &queued)?.into_iter().map(|e| (e.event_id.clone(), e))),
    }
    let colourable = |e: &EventRow| e.is_active() && e.earliest_day < today && window_of(e, default_offset()).is_some();
    let mut cursor_after: Option<Option<String>> = None;
    if taken.sweep || taken.all_events {
        let mut all: Vec<EventRow> = pass.active_events()?.iter().filter(|e| colourable(e)).cloned().collect();
        all.sort_by(|a, b| a.event_id.cmp(&b.event_id));
        if taken.sweep {
            let cells = cell_rows(&pass.port, &all.iter().map(|e| e.event_id.clone()).collect::<Vec<_>>())?;
            let stale = all.iter().filter(|e| cells.get(&e.event_id).is_none_or(|c| c.rule != RULE_VERSION || c.ev_rev != e.rev));
            events.extend(stale.take(SWEEP_MAX).map(|e| (e.event_id.clone(), e.clone())));
        }
        if taken.all_events {
            let cursor = queue().all_cursor.clone();
            let rest: Vec<&EventRow> = all.iter().filter(|e| cursor.as_ref().is_none_or(|c| e.event_id > *c)).collect();
            let more = rest.len() > ALL_EVENTS_MAX;
            let batch = &rest[..rest.len().min(ALL_EVENTS_MAX)];
            events.extend(batch.iter().map(|e| (e.event_id.clone(), (*e).clone())));
            cursor_after = Some(if more { batch.last().map(|e| e.event_id.clone()) } else { None });
        }
    }
    events.retain(|_, e| colourable(e));
    pass.report.events = events.len() as u64;
    // (3) their known sources; a reachable source never measured is measured now
    let mut per_event: Vec<(EventRow, bool, BTreeMap<String, (bool, bool)>)> = Vec::new();
    let mut needed = BTreeSet::new();
    for event in events.into_values() {
        pass.check_cancel()?;
        let mut any = false;
        let mut known: BTreeMap<String, (bool, bool)> = BTreeMap::new();
        for subject in event.subject_ids() {
            let (active, list) = pass.sources_of(&subject)?;
            any |= active;
            for (key, oor, via) in list {
                let entry = known.entry(key).or_insert((oor, via));
                entry.1 &= via;
            }
        }
        needed.extend(known.iter().filter(|(_, (oor, _))| !oor).map(|(k, _)| k.clone()));
        per_event.push((event, any, known));
    }
    pass.load_walks(&needed)?;
    let never: BTreeSet<String> = needed.iter().filter(|k| pass.walks.get(*k).is_none_or(|(l, c)| l.is_none() && c.is_none())).cloned().collect();
    pass.measure(&never)?;
    // (4) the cells, saved where their hash differs, in chunks sized by the measured hold
    let mut cells: Vec<CellRow> = Vec::with_capacity(per_event.len());
    for (done, (event, any, known)) in per_event.iter().enumerate() {
        pass.progress("compute", done, per_event.len());
        let Some(window) = window_of(event, default_offset()) else { continue };
        let sources: Vec<KnownSource> = known
            .iter()
            .map(|(key, (oor, via))| {
                let (last, clean) = if *oor { (None, None) } else { pass.walks.get(key).cloned().unwrap_or_default() };
                KnownSource { source_key: key.clone(), out_of_reach: *oor, via_group: *via, last, clean: clean.filter(|c| c.qualifies) }
            })
            .collect();
        let cell = event_cell(&window, *any, &sources, now);
        match cell.colour.as_str() {
            "green" => pass.report.green += 1,
            "amber" => pass.report.amber += 1,
            _ => pass.report.grey += 1,
        }
        cells.push(cell);
    }
    let (mut at, mut size) = (0, CHUNK_CELLS_FIRST);
    while at < cells.len() {
        pass.progress("write", at, cells.len());
        let chunk = cells[at..(at + size).min(cells.len())].to_vec();
        at += chunk.len();
        let (written, hold) = pass.save(chunk.len(), &mut |port: &dyn StorePort| plan_cells(port, &chunk))?;
        pass.report.cells_written += written;
        size = next_chunk(chunk.len(), hold);
    }
    pass.report.cells_unchanged = cells.len() as u64 - pass.report.cells_written;
    if let Some(cursor) = cursor_after {
        let mut q = queue();
        if cursor.is_some() {
            q.all_events = true;
            q.all_held_by = Some(ctx.run_id.clone());
        }
        q.all_cursor = cursor;
    }
    pass.report.store_requests = counter.load(Ordering::Relaxed);
    pass.report.elapsed_ms = started.elapsed().as_millis() as u64;
    host.trace(pass.report.trace(&ctx.run_id, "pass"));
    Ok(pass.report)
}

