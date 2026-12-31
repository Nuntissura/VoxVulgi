//! The schema step after database readiness (VV-STARTUP-001..004, also in Safe Mode) and the
//! packet-3 part of the startup repair (decision repair): rows are the truth for committed state;
//! the repair voids lines that never committed and adds `repair` lines for commits whose outcome
//! was unknown, so that replay equals rows. An unavailable data root never fails the start.

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::json;
use voxvulgi_annotations::{MAX_ITEMS_PER_CHUNK, SCHEMA, TAG_ITEM_INDEX, TAG_POS_INDEX, TAG_SCHEMA};
use voxvulgi_engine::paths::AppPaths;
use voxvulgi_engine::surreal_trial::SurrealTrial;
use voxvulgi_journal::Journal;
use voxvulgi_kernel::lock_order::{self, LockViolation};
use voxvulgi_kernel::{now_ms, CancelFlag, SaveGate, StorePort};
use voxvulgi_sourcebook::repair::{plan_repair, read_rows};
use voxvulgi_subjects::schema::SUBJECT_SCHEMA;

use crate::gallery::{CensusCache, KIND_INDEX};
use crate::journal_service::{data_root, open_journal};
use crate::port_ext::{count_of, no_params};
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
    /// WP-0361: lines of a kind this build does not know, skipped (VV-0361-TD-021).
    pub unknown_kind_lines: u64,
    /// WP-0367: the capture repair (interface.repair.report); its unfinished state never turns saves off.
    pub fetch: voxvulgi_adopt::fetched_repair::FetchRepairReport,
    pub elapsed_ms: u64,
    pub finished: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SchemaReport {
    pub defined: Vec<String>,
    /// Time of `DEFINE INDEX IF NOT EXISTS idx_sb_library_kind_ext` (its build on first start).
    pub kind_index_ms: u64,
    /// WP-0360: time of the tag name index and the two link indexes (their build on first start).
    pub tag_index_ms: u64,
    /// WP-0361: time of the subject tables and indexes (VV-0361-TD-023).
    pub subject_index_ms: u64,
    /// WP-0365: time of the bring-in tables and indexes, after the subject DEFINEs (VV-0365-TD-032).
    pub adopt_index_ms: u64,
    /// WP-0362: time of the calendar tables and indexes, after the bring-in DEFINEs (VV-0362-TD-044).
    pub calendar_index_ms: u64,
    /// WP-0363: time of the walk and cell tables, after the calendar DEFINEs (VV-0363-TD-020).
    pub walks_index_ms: u64,
    /// WP-0367: time of the fetched-capture table and its indexes, then of the gate tables (GATE_SCHEMA), after the walk DEFINEs.
    pub fetch_index_ms: u64,
    pub gate_index_ms: u64,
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

/// WP-0360 (VV-0360-TD-014): the tag indexes, defined after KIND_INDEX, without CONCURRENTLY.
pub(crate) fn tag_statements() -> Vec<&'static str> {
    TAG_SCHEMA.iter().copied().chain([TAG_ITEM_INDEX, TAG_POS_INDEX]).collect()
}

fn names_of<'a>(statements: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    statements.into_iter().filter_map(|s| s.split_whitespace().nth(5)).map(str::to_owned).collect()
}

/// The object name each schema statement up to KIND_INDEX defines (`SchemaReport.defined`, as
/// WP-0359 pinned it); the tag indexes are reported by `tag_index_ms` and the trace row.
pub(crate) fn defined_names() -> Vec<String> {
    names_of(SCHEMA.iter().copied().chain([KIND_INDEX]))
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
        for statements in [crate::face_review::SCHEMA, crate::facial_tag::SCHEMA, crate::face_stills::SCHEMA] {
            store.define(statements).map_err(|error| format!("Sourcebook Facial schema failed: {}", voxvulgi_kernel::SbError::from(error).message))?;
        }
        // The Pictures index on library_item (remediation d1): built here once, timed.
        let index_started = Instant::now();
        store.define(&[KIND_INDEX]).map_err(|error| format!("Sourcebook schema failed: {}", voxvulgi_kernel::SbError::from(error).message))?;
        let kind_index_ms = index_started.elapsed().as_millis() as u64;
        // WP-0360: the tag name index and the two link indexes, built here once, timed.
        let index_started = Instant::now();
        store.define(&tag_statements()).map_err(|error| format!("Sourcebook schema failed: {}", voxvulgi_kernel::SbError::from(error).message))?;
        let tag_index_ms = index_started.elapsed().as_millis() as u64;
        // WP-0361: the subject tables and indexes, after the tag indexes, timed.
        let index_started = Instant::now();
        store.define(SUBJECT_SCHEMA).map_err(|error| format!("Sourcebook schema failed: {}", voxvulgi_kernel::SbError::from(error).message))?;
        let subject_index_ms = index_started.elapsed().as_millis() as u64;
        let index_started = Instant::now();
        store.define(voxvulgi_adopt::ADOPT_SCHEMA).map_err(|error| format!("Sourcebook schema failed: {}", voxvulgi_kernel::SbError::from(error).message))?;
        let adopt_index_ms = index_started.elapsed().as_millis() as u64;
        let index_started = Instant::now();
        store.define(voxvulgi_calendar::CALENDAR_SCHEMA).map_err(|error| format!("Sourcebook schema failed: {}", voxvulgi_kernel::SbError::from(error).message))?;
        let calendar_index_ms = index_started.elapsed().as_millis() as u64;
        let index_started = Instant::now();
        store.define(voxvulgi_walks::WALK_SCHEMA).map_err(|error| format!("Sourcebook schema failed: {}", voxvulgi_kernel::SbError::from(error).message))?;
        let walks_index_ms = index_started.elapsed().as_millis() as u64;
        let index_started = Instant::now();
        store.define(voxvulgi_adopt::FETCH_SCHEMA).map_err(|error| format!("Sourcebook schema failed: {}", voxvulgi_kernel::SbError::from(error).message))?;
        store.define(&["DEFINE INDEX IF NOT EXISTS idx_sb_fetched_still_item ON sb_fetched FIELDS item_id;"])
            .map_err(|error| format!("Sourcebook still membership index failed: {}", voxvulgi_kernel::SbError::from(error).message))?;
        let fetch_index_ms = index_started.elapsed().as_millis() as u64;
        let index_started = Instant::now();
        store.define(voxvulgi_gates::GATE_SCHEMA).map_err(|error| format!("Sourcebook schema failed: {}", voxvulgi_kernel::SbError::from(error).message))?;
        for tables in [voxvulgi_pictures::SCHEMA, voxvulgi_pictures::filing::SCHEMA, voxvulgi_pictures::review::SCHEMA] { store.define(tables).map_err(|e| format!("Sourcebook schema failed: {}", voxvulgi_kernel::SbError::from(e).message))?; }
        store.define(&[
            "DEFINE TABLE IF NOT EXISTS sb_requirement TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
            "DEFINE TABLE IF NOT EXISTS sb_frame TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
            "DEFINE INDEX IF NOT EXISTS idx_sb_frame_goal ON sb_frame FIELDS subject_id,task_id,goal_id;",
            "DEFINE TABLE IF NOT EXISTS sb_named_task TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
            "DEFINE TABLE IF NOT EXISTS sb_task_start TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
            "DEFINE INDEX IF NOT EXISTS idx_sb_named_task_revision ON sb_named_task FIELDS task_id, revision UNIQUE;",
            "DEFINE INDEX IF NOT EXISTS idx_sb_named_task_binding ON sb_named_task FIELDS binding_key UNIQUE;",
        ]).map_err(|e| format!("Sourcebook task or frame schema failed: {}", voxvulgi_kernel::SbError::from(e).message))?;
        store.define(voxvulgi_toolbox::TOOLBOX_SCHEMA).map_err(|error| format!("Sourcebook schema failed: {}", voxvulgi_kernel::SbError::from(error).message))?;
        let gate_index_ms = index_started.elapsed().as_millis() as u64;
        let _ = VIOLATION_TRACE.set(Arc::clone(&trace));
        lock_order::set_violation_sink(report_violation);
        // WP-0364 store binding: this store's id (sb_meta:store, created once).
        let store_id = crate::binding::ensure_store_id(store.as_ref()).ok();
        let opened = crate::storage::recover(store.as_ref(), paths)
            .map_err(|e|e.message).and_then(|_| open_journal(paths).map_err(|e|e.to_string()));
        let (journal, mut reason) = match opened {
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
            moving: AtomicBool::new(false),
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
            book_opens: Mutex::default(),
            queue_runs: AtomicBool::new(false),
            video_workers: OnceLock::new(),
            fetch: Default::default(),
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
        // WP-0362: pasted pictures' own staging names older than an hour, after the repair, outside the save gate.
        voxvulgi_calendar::attach::sweep_staging(&data_root(paths), now_ms());
        if reason.is_some() {
            host.saves.set(false, reason.clone());
        }
        let report = SchemaReport {
            defined: defined_names(),
            kind_index_ms,
            tag_index_ms,
            subject_index_ms,
            adopt_index_ms,
            calendar_index_ms,
            walks_index_ms, fetch_index_ms, gate_index_ms,
            repair,
            saves_enabled: reason.is_none(),
            reason,
            elapsed_ms: started.elapsed().as_millis() as u64,
        };
        host.emit("sourcebook_schema", json!({
            "defined": report.defined, "tag_defined": names_of(tag_statements()), "kind_index_ms": report.kind_index_ms, "tag_index_ms": report.tag_index_ms, "elapsed_ms": report.elapsed_ms,
            "subject_index_ms": report.subject_index_ms, "subject_defined": names_of(SUBJECT_SCHEMA.iter().copied()), "adopt_index_ms": report.adopt_index_ms, "calendar_index_ms": report.calendar_index_ms,
            "walks_index_ms": report.walks_index_ms, "fetch_index_ms": report.fetch_index_ms, "gate_index_ms": report.gate_index_ms,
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
    let (rows, items_gone) = read_rows(host.port(), &lines).map_err(|e| e.message)?;
    if over(&mut report) {
        return Ok(report);
    }
    let plan = plan_repair(&lines, &rows, &items_gone);
    if !plan.voids.is_empty() || !plan.repairs.is_empty() {
        let _guard = host.gate.enter(&CancelFlag::new(), budget.saturating_sub(started.elapsed()))
            .map_err(|e| e.message)?;
        journal.append_void(&plan.voids, "voxvulgi", now_ms()).map_err(|e| e.to_string())?;
        journal.append(&plan.repairs).map_err(|e| e.to_string())?;
    }
    report.voided = plan.voids.len() as u64;
    report.repaired = plan.repairs.len() as u64;
    report.unknown_kind_lines = plan.unknown_kind_lines;
    report.finished = !over(&mut report);
    report.fetch = crate::fetch::repair(host, journal, &lines, started + budget);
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

    #[test]
    fn wp0360_schema_defines_tag_indexes_after_kind_index() {
        // The schema step defines SCHEMA, then KIND_INDEX, then the tag statements (source order).
        let source = include_str!("schema.rs").replace("
", "
");
        let step = &source[source.find("pub fn schema_step_with_report(").unwrap()..];
        let (schema, kind, tags) = (step.find("store.define(SCHEMA)").unwrap(), step.find("store.define(&[KIND_INDEX])").unwrap(),
            step.find("store.define(&tag_statements())").unwrap());
        assert!(schema < kind && kind < tags && tags < step.find("run_repair(").unwrap());
        assert_eq!(names_of(tag_statements()), ["idx_sb_tag_name", "idx_sb_tag_item", "idx_sb_tag_pos"]);
        assert_eq!(defined_names().len(), SCHEMA.len() + 1, "SchemaReport.defined keeps its WP-0359 shape");
        for statement in tag_statements() {
            assert!(voxvulgi_kernel::schema::is_additive(statement), "{statement}");
            assert!(!statement.to_ascii_uppercase().contains("CONCURRENTLY"), "{statement}");
        }
        assert_eq!(tag_statements()[tag_statements().len() - 2..], [TAG_ITEM_INDEX, TAG_POS_INDEX]);
    }

    #[test]
    fn wp0361_schema_defines_subject_tables_after_tag_indexes() {
        let source = include_str!("schema.rs");
        let step = &source[source.find("pub fn schema_step_with_report(").unwrap()..];
        let (tags, subjects) = (step.find("store.define(&tag_statements())").unwrap(), step.find("store.define(SUBJECT_SCHEMA)").unwrap());
        assert!(tags < subjects && subjects < step.find("run_repair(").unwrap() && subjects < step.find("open_journal(").unwrap());
        let names = names_of(SUBJECT_SCHEMA.iter().copied());
        for name in ["sb_subject", "sb_member", "sb_source", "sb_source_link", "sb_book_item", "idx_sb_book_when", "idx_sb_book_item", "idx_sb_book_item_subject"] {
            assert!(names.contains(&name.to_owned()), "{name} in {names:?}");
        }
        assert!(SUBJECT_SCHEMA.iter().all(|s| voxvulgi_kernel::schema::is_additive(s) && !s.to_ascii_uppercase().contains("CONCURRENTLY")));
        assert_eq!(defined_names().len(), SCHEMA.len() + 1, "SchemaReport.defined keeps its WP-0359 shape");
    }
}
