//! The schema step after database readiness (VV-STARTUP-001..004, also in Safe Mode) and the
//! packet-3 part of the startup repair (decision repair): rows are the truth for committed state;
//! the repair voids lines that never committed and adds `repair` lines for commits whose outcome
//! was unknown, so that replay equals rows. An unavailable data root never fails the start.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use voxvulgi_annotations::{MAX_ITEMS_PER_CHUNK, SCHEMA};
use voxvulgi_engine::paths::AppPaths;
use voxvulgi_engine::surreal_trial::SurrealTrial;
use voxvulgi_journal::{Journal, Line};
use voxvulgi_kernel::lock_order::{self, LockViolation};
use voxvulgi_kernel::{now_ms, value_kind_for_field, CancelFlag, EntryDraft, EntryKind, SaveGate, StorePort};

use crate::gallery::{CensusCache, KIND_INDEX};
use crate::journal_service::{data_root, open_journal};
use crate::port_ext::{count_of, no_params, read_at};
use crate::{Host, Operations, ProfileKind, SavesState, TraceSink};

/// The startup repair stops after this long and leaves saves off with a reason.
pub const REPAIR_BUDGET: Duration = Duration::from_millis(2_000);
const TAIL_MAX_BYTES: u64 = 64 * 1024 * 1024;
const BUDGET_REASON: &str = "The safety copy check did not finish within 2 seconds; Sourcebook saves are off until VoxVulgi starts again.";

#[derive(Debug, Clone, Default, Serialize)]
pub struct RepairReport {
    pub lines_read: u64,
    pub voided: u64,
    pub repaired: u64,
    pub elapsed_ms: u64,
    pub finished: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SchemaReport {
    pub defined: Vec<String>,
    /// Time of `DEFINE INDEX IF NOT EXISTS idx_sb_library_kind_ext` (its build on first start).
    pub kind_index_ms: u64,
    pub repair: RepairReport,
    pub saves_enabled: bool,
    pub reason: Option<String>,
    pub elapsed_ms: u64,
}

static VIOLATION_TRACE: OnceLock<TraceSink> = OnceLock::new();

fn report_violation(violation: LockViolation) {
    if let Some(trace) = VIOLATION_TRACE.get() {
        trace("sourcebook_lock_order_violation", json!({"held": violation.held, "requested": violation.requested}), "error");
    }
}

/// The object name each schema statement defines.
pub(crate) fn defined_names() -> Vec<String> {
    SCHEMA.iter().chain([KIND_INDEX].iter()).filter_map(|s| s.split_whitespace().nth(5)).map(str::to_owned).collect()
}

impl Host {
    /// DEFINEs (`Err` only when a DEFINE fails: "Sourcebook schema failed: <reason>"), then the
    /// journal open and repair (never `Err`).
    pub fn schema_step(store: Arc<SurrealTrial>, paths: &AppPaths, profile: ProfileKind, trace: TraceSink) -> Result<Arc<Host>, String> {
        Self::schema_step_with_report(store, paths, profile, trace, REPAIR_BUDGET).map(|(host, _)| host)
    }

    pub fn schema_step_with_report(
        store: Arc<SurrealTrial>, paths: &AppPaths, profile: ProfileKind, trace: TraceSink, repair_budget: Duration,
    ) -> Result<(Arc<Host>, SchemaReport), String> {
        let started = Instant::now();
        store.define(SCHEMA).map_err(|error| format!("Sourcebook schema failed: {}", voxvulgi_kernel::SbError::from(error).message))?;
        // The Pictures index on library_item (remediation d1): built here once, timed.
        let index_started = Instant::now();
        store.define(&[KIND_INDEX]).map_err(|error| format!("Sourcebook schema failed: {}", voxvulgi_kernel::SbError::from(error).message))?;
        let kind_index_ms = index_started.elapsed().as_millis() as u64;
        let _ = VIOLATION_TRACE.set(Arc::clone(&trace));
        lock_order::set_violation_sink(report_violation);
        // WP-0364 store binding: this store's id (sb_meta:store, created once).
        let store_id = crate::binding::ensure_store_id(store.as_ref()).ok();
        let (journal, mut reason) = match open_journal(paths) {
            Ok(journal) => (Some(Arc::new(journal)), None),
            Err(error) => (None, Some(format!(
                "Sourcebook saves are off: the safety copy folder {} is not available ({error}); check the folder in Options.",
                data_root(paths).display(),
            ))),
        };
        let host = Arc::new(Host {
            store,
            paths: paths.clone(),
            profile,
            trace,
            gate: SaveGate::global(),
            journal: RwLock::new(journal),
            saves: SavesState::new(reason.is_none(), reason.clone()),
            operations: Operations::default(),
            closing: AtomicBool::new(false),
            in_flight: AtomicUsize::new(0),
            mirror_stop: Arc::default(),
            mirror_thread: Mutex::new(None),
            row_counts: Mutex::default(),
            census: CensusCache::default(),
            flights: (Mutex::new(HashSet::new()), Condvar::new()),
            me: OnceLock::new(),
            binding: Mutex::new(crate::binding::Binding { state: "unavailable", store_id: store_id.clone() }),
            runs: crate::runs::RunTable::default(),
            upkeep_stop: Arc::default(),
            upkeep_cancel: CancelFlag::new(),
            upkeep_thread: Mutex::new(None),
            started_ms: now_ms(),
        });
        let _ = host.me.set(Arc::downgrade(&host));
        let mut repair = RepairReport::default();
        // The binding (VV-0364-TD-007): after the DEFINEs, before the repair; a foreign copy gets
        // no repair, void, append or checkpoint.
        let mut write_checkpoint = false;
        if let Some(journal) = host.journal() {
            let (state, checkpoint) = match &store_id {
                Some(id) => crate::binding::decide(&journal, id, || crate::binding::has_rows(host.port()).unwrap_or(true)),
                None => ("foreign", false),
            };
            if state != "foreign" {
                if let Some(id) = &store_id {
                    journal.set_store_id(id);
                }
            } else if reason.is_none() {
                reason = Some(crate::binding::FOREIGN_REASON.into());
            }
            write_checkpoint = checkpoint;
            crate::binding::set_binding(&host, state, store_id.clone());
            host.emit("sourcebook_binding", json!({
                "binding": state, "journal_last_seq": journal.last().map_or(0, |a| a.seq), "adopted": state == "adopted",
            }), if state == "foreign" { "warn" } else { "info" });
        } else {
            host.emit("sourcebook_binding", json!({"binding": "unavailable", "journal_last_seq": 0, "adopted": false}), "warn");
        }
        if let Some(journal) = host.journal().filter(|_| !crate::binding::is_foreign(&host)) {
            repair = match run_repair(&host, &journal, repair_budget) {
                Ok(report) => report,
                Err(error) => {
                    let failed = RepairReport { elapsed_ms: started.elapsed().as_millis() as u64, ..RepairReport::default() };
                    reason = Some(format!("The safety copy check failed ({error}); Sourcebook saves are off until VoxVulgi starts again."));
                    failed
                }
            };
            if !repair.finished && reason.is_none() {
                reason = Some(BUDGET_REASON.into());
            }
            host.emit("sourcebook_repair", json!(repair), if repair.finished { "info" } else { "warn" });
            if let Ok(counts) = row_counts(host.port()) {
                journal.set_row_counts(counts.clone());
                if let Ok(mut slot) = host.row_counts.lock() {
                    *slot = counts;
                }
            }
            if write_checkpoint {
                // A fresh or adopted copy names this store at once.
                let wait = repair_budget.saturating_sub(started.elapsed()).max(Duration::from_millis(500));
                if let Err(error) = crate::binding::checkpoint_now(&host, &journal, wait) {
                    host.emit("sourcebook_binding", json!({"checkpoint_error": error}), "warn");
                }
            }
        }
        if reason.is_some() {
            host.saves.set(false, reason.clone());
        }
        let report = SchemaReport {
            defined: defined_names(),
            kind_index_ms,
            repair,
            saves_enabled: reason.is_none(),
            reason,
            elapsed_ms: started.elapsed().as_millis() as u64,
        };
        host.emit("sourcebook_schema", json!({
            "defined": report.defined, "kind_index_ms": report.kind_index_ms, "elapsed_ms": report.elapsed_ms,
            "saves_enabled": report.saves_enabled, "reason": report.reason,
        }), if report.saves_enabled { "info" } else { "warn" });
        Ok((host, report))
    }
}

pub(crate) fn row_counts(port: &dyn StorePort) -> Result<BTreeMap<String, u64>, voxvulgi_kernel::SbError> {
    Ok(BTreeMap::from([
        ("sb_item".to_owned(), count_of(port, "SELECT count() FROM sb_item GROUP ALL;", no_params())?),
        ("sb_note".to_owned(), count_of(port, "SELECT count() FROM sb_note GROUP ALL;", no_params())?),
    ]))
}

#[derive(Deserialize)]
struct RepairItemRow {
    item_id: String,
    hash: Option<String>,
    #[serde(default)]
    hidden_everywhere: bool,
    #[serde(default)]
    removed: bool,
    #[serde(default)]
    rev: u64,
    #[serde(default)]
    field_save: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct RepairNoteRow {
    target_id: String,
    text: String,
    #[serde(default)]
    rev: u64,
    #[serde(default)]
    field_save: BTreeMap<String, String>,
}

type FieldKey = (EntryKind, String, String);

/// What a row holds for a field: the save that wrote it, its value and the row's rev.
struct RowField {
    save: Option<String>,
    value: Value,
    rev: u64,
}

/// The decisions for one tail: lines to void and repair lines to add.
#[derive(Debug, Default)]
pub(crate) struct RepairPlan {
    pub voids: Vec<u64>,
    pub repairs: Vec<EntryDraft>,
}

/// Compares the tail lines of each (kind, item, field) with the row's last save.
fn plan_repair(lines: &[Line], rows: &BTreeMap<FieldKey, RowField>) -> RepairPlan {
    let voided: BTreeSet<u64> = lines.iter().filter(|l| l.kind == EntryKind::Void)
        .filter_map(|l| l.key.get("of_seq").and_then(Value::as_u64)).collect();
    let mut by_key: BTreeMap<FieldKey, Vec<&Line>> = BTreeMap::new();
    for line in lines {
        let kind = match line.kind {
            EntryKind::Void | EntryKind::Checkpoint => continue,
            EntryKind::Repair => match value_kind_for_field(&line.field) { Some(kind) => kind, None => continue },
            kind => kind,
        };
        let Some(item) = line.key.get("item_id").and_then(Value::as_str) else { continue };
        by_key.entry((kind, item.to_owned(), line.field.clone())).or_default().push(line);
    }
    let mut plan = RepairPlan::default();
    for (key, key_lines) in by_key {
        let row = rows.get(&key);
        let row_save = row.and_then(|r| r.save.as_deref());
        let live: Vec<&&Line> = key_lines.iter().filter(|l| !voided.contains(&l.seq)).collect();
        if live.last().map(|l| l.save_id.as_str()) == row_save && row_save.is_some() {
            continue;
        }
        let Some(row_save) = row_save else {
            // The row never got any of these saves: none committed.
            plan.voids.extend(live.iter().map(|l| l.seq));
            continue;
        };
        match key_lines.iter().rposition(|l| l.save_id == row_save) {
            Some(at) if !voided.contains(&key_lines[at].seq) => {
                plan.voids.extend(key_lines[at + 1..].iter().filter(|l| !voided.contains(&l.seq)).map(|l| l.seq));
            }
            _ => {
                let row = row.expect("row_save implies a row");
                let source = key_lines.last().expect("a key has lines");
                plan.repairs.push(EntryDraft {
                    kind: EntryKind::Repair,
                    key: source.key.clone(),
                    field: key.2.clone(),
                    rev: row.rev,
                    after: row.value.clone(),
                    save_id: row_save.to_owned(),
                    op_id: None,
                    actor: "voxvulgi".into(),
                    actor_verified: true,
                    at_ms: now_ms(),
                });
            }
        }
    }
    plan.voids.sort_unstable();
    plan.voids.dedup();
    plan
}

fn read_rows(port: &dyn StorePort, lines: &[Line]) -> Result<BTreeMap<FieldKey, RowField>, voxvulgi_kernel::SbError> {
    let mut items = BTreeSet::new();
    let mut notes = BTreeSet::new();
    for line in lines {
        let Some(item) = line.key.get("item_id").and_then(Value::as_str) else { continue };
        if line.field == "text" { notes.insert(format!("item.{item}")); } else { items.insert(item.to_owned()); }
    }
    let mut out = BTreeMap::new();
    if !items.is_empty() {
        let rows: Vec<RepairItemRow> = read_at(port,
            "SELECT item_id, hash, hidden_everywhere, removed, rev, field_save FROM $ids.map(|$i| type::record('sb_item', $i));",
            json!({"ids": items}), 0)?;
        for row in rows {
            for (field, value) in [("hidden_everywhere", json!(row.hidden_everywhere)), ("hash", json!(row.hash)), ("removed", json!(row.removed))] {
                let kind = value_kind_for_field(field).expect("item field");
                out.insert((kind, row.item_id.clone(), field.to_owned()),
                    RowField { save: row.field_save.get(field).cloned(), value, rev: row.rev });
            }
        }
    }
    if !notes.is_empty() {
        let rows: Vec<RepairNoteRow> = read_at(port,
            "SELECT target_id, text, rev, field_save FROM $keys.map(|$k| type::record('sb_note', $k));",
            json!({"keys": notes}), 0)?;
        for row in rows {
            out.insert((EntryKind::NoteText, row.target_id.clone(), "text".into()),
                RowField { save: row.field_save.get("text").cloned(), value: json!(row.text), rev: row.rev });
        }
    }
    Ok(out)
}

/// The startup repair of the journal tail (bounded by `budget`).
pub(crate) fn run_repair(host: &Host, journal: &Journal, budget: Duration) -> Result<RepairReport, String> {
    let started = Instant::now();
    let over = |report: &mut RepairReport| {
        report.elapsed_ms = started.elapsed().as_millis() as u64;
        started.elapsed() > budget
    };
    let mut report = RepairReport::default();
    // A chunk's lines may close with an automatic checkpoint in the same write, so the tail
    // starts one chunk before the last checkpoint.
    let from = journal.last_checkpoint_seq().saturating_sub(MAX_ITEMS_PER_CHUNK as u64 + 2);
    let lines = journal.lines_after(from, TAIL_MAX_BYTES).map_err(|e| e.to_string())?;
    report.lines_read = lines.len() as u64;
    if over(&mut report) {
        return Ok(report);
    }
    let rows = read_rows(host.port(), &lines).map_err(|e| e.message)?;
    if over(&mut report) {
        return Ok(report);
    }
    let plan = plan_repair(&lines, &rows);
    if !plan.voids.is_empty() || !plan.repairs.is_empty() {
        let _guard = host.gate.enter(&CancelFlag::new(), budget.saturating_sub(started.elapsed()))
            .map_err(|e| e.message)?;
        journal.append_void(&plan.voids, "voxvulgi", now_ms()).map_err(|e| e.to_string())?;
        journal.append(&plan.repairs).map_err(|e| e.to_string())?;
    }
    report.voided = plan.voids.len() as u64;
    report.repaired = plan.repairs.len() as u64;
    report.finished = !over(&mut report);
    Ok(report)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// A fresh folder next to the test executable (in the cargo target cache), left in place.
    pub(crate) fn test_dir(name: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let exe = std::env::current_exe().unwrap();
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = exe.parent().unwrap().join("wp0359_host_test_dirs")
            .join(format!("{name}_{}_{nanos}_{}", std::process::id(), COUNTER.fetch_add(1, Ordering::SeqCst)));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn line(seq: u64, kind: EntryKind, item: &str, field: &str, save: &str, after: Value) -> Line {
        let mut key = serde_json::Map::new();
        if kind == EntryKind::Void {
            key.insert("of_seq".into(), json!(after));
        } else {
            key.insert("item_id".into(), json!(item));
        }
        Line {
            v: 1, seq, prev: "0".repeat(64), at_ms: 1, save_id: save.into(), op_id: None, actor: "operator".into(),
            actor_verified: true, kind, key, field: field.into(), rev: 1,
            after: if kind == EntryKind::Void { Value::Null } else { after },
        }
    }

    fn rows(entries: &[(&str, Option<&str>, Value)]) -> BTreeMap<FieldKey, RowField> {
        entries.iter().map(|(item, save, value)| (
            (EntryKind::NoteText, (*item).to_owned(), "text".to_owned()),
            RowField { save: save.map(str::to_owned), value: value.clone(), rev: 3 },
        )).collect()
    }

    #[test]
    fn wp0359_repair_plan_per_crash_state() {
        let t = EntryKind::NoteText;
        // 1. A line without its commit (crash between append and commit): void it.
        let lines = vec![line(1, t, "a", "text", "s1", json!("one")), line(2, t, "a", "text", "s2", json!("two"))];
        let plan = plan_repair(&lines, &rows(&[("a", Some("s1"), json!("one"))]));
        assert_eq!((plan.voids.clone(), plan.repairs.len()), (vec![2], 0));
        // The row was never written at all: every live line goes.
        assert_eq!(plan_repair(&lines, &BTreeMap::new()).voids, vec![1, 2]);
        // 2. A commit whose void line was lost after a failed retry: same as 1.
        // 3. An unknown commit outcome, voided, then applied after all: add a repair line.
        let lines = vec![line(5, t, "b", "text", "s5", json!("five")), line(6, EntryKind::Void, "", "", "s5", json!(5))];
        let plan = plan_repair(&lines, &rows(&[("b", Some("s5"), json!("five"))]));
        assert!(plan.voids.is_empty());
        assert_eq!(plan.repairs.len(), 1);
        let repair = &plan.repairs[0];
        assert_eq!((repair.kind, repair.field.as_str(), repair.save_id.as_str(), repair.rev), (EntryKind::Repair, "text", "s5", 3));
        assert_eq!(repair.after, json!("five"));
        assert_eq!(repair.key["item_id"], "b");
        // Agreement: nothing to do.
        let agree = plan_repair(&lines[..1], &rows(&[("b", Some("s5"), json!("five"))]));
        assert!(agree.voids.is_empty() && agree.repairs.is_empty());
        // The row's save is older than the tail: a repair line pins the row value.
        let plan = plan_repair(&[line(9, t, "c", "text", "s9", json!("nine"))], &rows(&[("c", Some("s0"), json!("zero"))]));
        assert_eq!((plan.voids.len(), plan.repairs.len()), (0, 1));
    }
}
