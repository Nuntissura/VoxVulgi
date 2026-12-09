//! Chunked saves of the calendar (lead decision pacing-and-saves; D-2026-12-05-wp0362-mt02-split):
//! [`ChunkWriter`] and the run kinds. They stay in the model because placement sync and attach from
//! batch (here) save through them; `voxvulgi_calendar_io` re-exports them for the commands.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{json, Value};
use voxvulgi_annotations::{PlanOutcome, SaveContext};
use voxvulgi_kernel::{CancelFlag, EntryKind, SbError, StoreError, StorePort};

use crate::plans::merge_plans;
use crate::{CalendarHost, PAUSE_BETWEEN_CHUNKS_MS};

/// Run kinds (the host's run table; `calendar_import_preview` and `calendar_import` are EXCLUSIVE).
pub const RUN_IMPORT_PREVIEW: &str = "calendar_import_preview";
pub const RUN_IMPORT: &str = "calendar_import";
pub const RUN_IMPORT_RETIRE: &str = "calendar_import_retire";
pub const RUN_BULK: &str = "calendar_bulk";
pub const RUN_RETIRE: &str = "event_retire";
pub const RUN_SYNC: &str = "placement_sync";
pub const RUN_VAULT: &str = "vault_refresh";
pub const RUN_ATTACH: &str = "attach_batch";
/// The change-list kind of `placement.set` (answered at once; its run id is the operation id).
pub const RUN_PLACE: &str = "placement_set";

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

/// What one save wrote (counts of the applied plan).
#[derive(Debug, Clone, Default)]
pub struct Saved {
    pub applied: bool,
    /// How long the save held the gate.
    pub hold_ms: u64,
    lines: BTreeMap<EntryKind, u64>,
    rows: BTreeMap<String, u64>,
    /// Events whose `sb_event` or `sb_event_subject` rows the plan writes (WP-0363).
    events: BTreeSet<String>,
}

impl Saved {
    pub fn lines_of(&self, kind: EntryKind) -> u64 {
        if self.applied { self.lines.get(&kind).copied().unwrap_or(0) } else { 0 }
    }
    pub fn rows_of(&self, table: &str) -> u64 {
        if self.applied { self.rows.get(table).copied().unwrap_or(0) } else { 0 }
    }
}

/// Saves of one command or run: each save builds its own `SaveContext` (fresh save id on every try,
/// one op id per save; the first save of a one-shot command uses the request's operation id),
/// pauses 50 ms between saves and writes a `sourcebook_calendar` chunk trace row.
pub struct ChunkWriter<'a> {
    host: &'a dyn CalendarHost,
    command: &'static str,
    kind: &'static str,
    run_id: String,
    first_op: Option<(String, String)>,
    pub chunks: u64,
    pub max_hold_ms: u64,
    pub requests: u64,
    saves: u64,
}

impl<'a> ChunkWriter<'a> {
    pub fn new(host: &'a dyn CalendarHost, command: &'static str, kind: &'static str, run_id: &str) -> ChunkWriter<'a> {
        ChunkWriter { host, command, kind, run_id: run_id.to_owned(), first_op: None, chunks: 0, max_hold_ms: 0, requests: 0, saves: 0 }
    }

    /// A writer whose first save carries the request's operation id and hash.
    pub fn one_shot(host: &'a dyn CalendarHost, command: &'static str, op_id: &str, op_hash: &str) -> ChunkWriter<'a> {
        let mut w = ChunkWriter::new(host, command, RUN_PLACE, op_id);
        w.first_op = Some((op_id.to_owned(), op_hash.to_owned()));
        w
    }

    pub fn save(&mut self, items: usize, parts: &mut dyn FnMut(&dyn StorePort, &SaveContext) -> Result<Vec<PlanOutcome>, SbError>) -> Result<Saved, SbError> {
        if self.saves > 0 {
            std::thread::sleep(Duration::from_millis(PAUSE_BETWEEN_CHUNKS_MS));
        }
        self.saves += 1;
        let (op_id, op_hash) = match self.first_op.take() {
            Some(first) => first,
            None => {
                let op = self.host.new_ids(1).remove(0);
                let hash = crate::sha_hex(&format!("{}\n{op}", self.run_id));
                (op, hash)
            }
        };
        let gate = self.host.gate();
        let counter = AtomicU64::new(0);
        let mut saved = Saved::default();
        let started = std::time::Instant::now();
        let result = {
            let port = Counting(self.host.port(), &counter);
            let host = self.host;
            let mut plan = || -> Result<PlanOutcome, SbError> {
                let ctx = SaveContext {
                    save_id: host.new_ids(1).remove(0), op_id: op_id.clone(), op_hash: op_hash.clone(), actor: gate.actor.clone(), actor_verified: gate.actor_verified,
                    at_ms: voxvulgi_kernel::now_ms(),
                };
                let merged = merge_plans(parts(&port, &ctx)?, json!({}))?;
                saved = Saved::default();
                if let PlanOutcome::Planned(p) = &merged {
                    for e in &p.entries {
                        *saved.lines.entry(e.kind).or_default() += 1;
                    }
                    for r in p.params["rows"].as_array().into_iter().flatten() {
                        let table = r["table"].as_str().unwrap_or_default();
                        *saved.rows.entry(table.to_owned()).or_default() += 1;
                        if table == "sb_event" || table == "sb_event_subject" {
                            saved.events.insert(r["key"].as_str().unwrap_or_default().chars().take(64).collect());
                        }
                    }
                }
                Ok(merged)
            };
            self.host.save(self.command, &op_id, items.max(1), &CancelFlag::new(), &mut plan)?
        };
        saved.applied = result.applied;
        saved.hold_ms = result.hold_ms;
        self.requests += counter.load(Ordering::Relaxed);
        self.max_hold_ms = self.max_hold_ms.max(result.hold_ms);
        if result.applied {
            self.chunks += 1;
            if !saved.events.is_empty() {
                self.host.depth_changed(&[], &saved.events.iter().cloned().collect::<Vec<_>>(), false);
            }
        }
        self.host.trace(json!({
            "run_id": self.run_id, "kind": self.kind, "phase": "chunk", "rows": saved.rows.values().sum::<u64>(), "chunks": self.chunks, "max_hold_ms": self.max_hold_ms,
            "store_requests": self.requests, "elapsed_ms": started.elapsed().as_millis() as u64,
        }));
        Ok(saved)
    }

    /// Writes `sb_meta:notes` (the last notes read: sizes, times, read time); not journaled.
    pub fn save_meta(&mut self, meta: &Value) -> Result<(), SbError> {
        self.save(1, &mut |port: &dyn StorePort, _: &SaveContext| {
            let rows: Vec<Value> = voxvulgi_kernel::store_ext::read_at(port, "SELECT rev FROM $keys.map(|$k| type::record('sb_meta', $k)) WHERE rev != NONE;", json!({"keys": ["notes"]}), 0)?;
            let rev = rows.first().and_then(|r| r["rev"].as_u64()).unwrap_or(0);
            let mut fields = meta.clone();
            fields["rev"] = json!(rev + 1);
            Ok(vec![crate::plans::calendar_plan(Vec::new(), vec![crate::plans::CalRow { table: "sb_meta", key: "notes".into(), expected_rev: rev, fields, text: json!({}) }], json!({}))?])
        })?;
        Ok(())
    }
}
