//! WP-0367 (decision repair-rule; interface.repair.cases C1 to C9): the capture repair of one
//! start, after plan_repair inside the host's run_repair with the shared deadline.
//!
//! It reads only the tail's fetch lines, at most [`PENDING_PER_START`] pending rows, the rows and
//! library items of the scrape ids involved and the `.staging` listing; it never scans the store
//! folders and opens a store file only to compare it with its name. A part is removed only when its
//! bytes do not hash to its name (C1), when the final file holds its bytes (C2, C6, C7) or when
//! nothing names a picture whose final file is absent (C9); store files are never removed. Every
//! case is idempotent; a repair stopped by the budget or a failed save reports `finished: false`
//! (the host then refuses only Sourcebook fetching) and never turns saves off.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value};
use voxvulgi_annotations::PlanOutcome;
use voxvulgi_handoff::capture::{self, FinalState, Place};
use voxvulgi_kernel::{EntryKind, SbError};

use crate::is_hex64;

use crate::fetched::{context, fetch_plan, item_at_store_path, part_head, pending_rows, rows_by_id, rows_by_scrape, save_prepared, settle_plan, state_plan, FetchLine, FetchedRow};
use crate::run::AdoptHost;

/// Pending rows read per start.
pub const PENDING_PER_START: usize = 64;
/// Hashing speed the budget assumes, and the margin per case.
pub const HASH_BYTES_PER_SEC: u64 = 100 * 1024 * 1024;
pub const CASE_MARGIN_MS: u64 = 100;

/// `RepairReport.fetch` (the `sourcebook_repair` trace row's `fetch`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct FetchRepairReport {
    pub parts_seen: u64,
    pub parts_removed: u64,
    pub torn_removed: u64,
    pub placed: u64,
    pub replaced_lost_names: u64,
    pub stored: u64,
    pub registered: u64,
    pub second_finds: u64,
    pub dropped: u64,
    pub voided: u64,
    pub conflicts: u64,
    pub pending_left: u64,
    pub elapsed_ms: u64,
    pub finished: bool,
}

struct Repair<'a> {
    host: &'a dyn AdoptHost,
    root: std::path::PathBuf,
    deadline: Instant,
    report: FetchRepairReport,
    voids: Vec<u64>,
    /// Set when the budget or a failed save stopped the repair: later cases are counted, not run.
    stopped: bool,
}

fn len_of(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |m| m.len())
}

impl Repair<'_> {
    /// Whether the remaining budget covers hashing `bytes` at 100 MiB/s plus 100 ms; else the repair
    /// stops before this case and the case counts as left.
    fn affordable(&mut self, scrape_id: &str, file_type: &str) -> bool {
        let current = voxvulgi_handoff::filing::resolve(&self.root, scrape_id, file_type);
        let bytes = len_of(&capture::part_path(&self.root, scrape_id)) + current.map_or(0, |p| len_of(&p));
        let need = Duration::from_millis(CASE_MARGIN_MS) + Duration::from_secs_f64(bytes as f64 / HASH_BYTES_PER_SEC as f64);
        if !self.stopped && self.deadline.checked_duration_since(Instant::now()).is_some_and(|left| left >= need) {
            return true;
        }
        self.stopped = true;
        self.report.pending_left += 1;
        false
    }

    fn save(&mut self, items: usize, plan: impl FnOnce(&voxvulgi_annotations::SaveContext) -> Result<PlanOutcome, SbError>) -> bool {
        let ctx = context(self.host, "fetch repair");
        if plan(&ctx).and_then(|p| save_prepared(self.host, &ctx, items, p)).is_ok() {
            return true;
        }
        self.stopped = true;
        self.report.pending_left += 1;
        false
    }

    fn remove(&mut self, scrape_id: &str, torn: bool) {
        if capture::remove_part(&self.root, scrape_id).unwrap_or(false) {
            self.report.parts_removed += 1;
            self.report.torn_removed += u64::from(torn);
        }
    }

    fn matches(&self, scrape_id: &str) -> Option<bool> {
        capture::part_matches(&self.root, scrape_id).ok()
    }

    /// C3, C4: the last tail line of each fetch id whose row lacks its save id.
    fn lines(&mut self, lines: &[FetchLine]) -> Result<(), SbError> {
        let mut last: BTreeMap<String, &FetchLine> = BTreeMap::new();
        for line in lines.iter().filter(|l| EntryKind::FETCH_KINDS.contains(&l.kind)) {
            if let Some(id) = line.key.get("fetch_id").and_then(Value::as_str).filter(|id| is_hex64(id)) {
                if last.get(id).is_none_or(|l| l.seq < line.seq) {
                    last.insert(id.to_owned(), line);
                }
            }
        }
        let ids: Vec<String> = last.keys().cloned().collect();
        let rows: BTreeMap<String, FetchedRow> = rows_by_id(self.host.port(), &ids)?.into_iter().map(|r| (r.fetch_id.clone(), r)).collect();
        for (id, line) in last {
            let field = line.kind.field().unwrap_or_default();
            let row = rows.get(&id);
            if row.is_some_and(|r| r.field_save.get(field) == Some(&line.save_id)) {
                continue;
            }
            let Some(mut wanted) = row_from_line(line, &id) else { continue };
            if self.stopped {
                self.report.pending_left += 1;
                continue;
            }
            let Ok(path) = crate::fetched::relative_home(&self.root, &wanted.scrape_id, &wanted.file_type) else {
                self.report.conflicts += 1;
                continue;
            };
            if !wanted.store_path.is_empty() && wanted.store_path != path && !self.root.join(&path).is_file() {
                self.report.conflicts += 1;
                continue;
            }
            wanted.store_path = path;
            let expected = row.map_or(0, |r| r.rev);
            let wanted = FetchedRow { rev: expected + 1, field_save: BTreeMap::from([(field.to_owned(), line.save_id.clone())]), ..wanted };
            if line.kind == EntryKind::FetchSecond {
                if self.save(1, |ctx| fetch_plan(&[(stamped(wanted, ctx.at_ms), expected)], Vec::new())) {
                    self.report.second_finds += 1;
                }
                continue;
            }
            if !self.affordable(&wanted.scrape_id, &wanted.file_type) {
                continue;
            }
            let matched = if matches!(capture::final_state(&self.root, &wanted.scrape_id, &wanted.file_type), Ok(FinalState::Equal)) {
                Some(true)
            } else {
                self.matches(&wanted.scrape_id)
            };
            match matched {
                Some(true) => {
                    self.save(1, |ctx| fetch_plan(&[(stamped(wanted, ctx.at_ms), expected)], Vec::new()));
                }
                matched => {
                    // No good bytes: the line is voided and the row kept dropped (with the line's
                    // save id, so a second run finds nothing to do).
                    let dropped = FetchedRow { state: "dropped".into(), reason: Some("the picture's bytes were not kept".into()), ..wanted };
                    if self.save(1, |ctx| fetch_plan(&[(stamped(dropped, ctx.at_ms), expected)], Vec::new())) {
                        self.voids.push(line.seq);
                        self.report.voided += 1;
                        self.report.dropped += 1;
                        if matched == Some(false) {
                            self.remove(&id_of(line), true);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// C5 to C8 for one pending row; answers whether the row still names its part.
    fn pending(&mut self, row: &FetchedRow, lines: &[FetchLine]) -> Result<bool, SbError> {
        let (scrape, file_type) = (row.scrape_id.as_str(), row.file_type.as_str());
        if !self.affordable(scrape, file_type) {
            return Ok(true);
        }
        let mut state = capture::final_state(&self.root, scrape, file_type).unwrap_or(FinalState::Different);
        if state == FinalState::Absent {
            if !row.store_path.is_empty() && row.store_path != format!("{}/{scrape}.{file_type}", &scrape[..3]) {
                self.report.conflicts += 1;
                return Ok(true);
            }
            let matched = self.matches(scrape);
            if matched == Some(true) {
                match capture::place_part(&self.root, scrape, file_type) {
                    Place::Linked | Place::AlreadyEqual => {
                        self.report.placed += 1;
                        state = FinalState::Equal;
                    }
                    Place::Conflict => state = FinalState::Different,
                    Place::NoPart | Place::NotLinkable(_) => return Ok(true),
                }
            } else {
                // C5 without good bytes: a torn part removed, the S4 line voided, the row dropped.
                let torn = matched == Some(false);
                let s4 = row.field_save.get("fetch_capture");
                let seqs: Vec<u64> = lines.iter().filter(|l| l.kind == EntryKind::FetchCapture && Some(&l.save_id) == s4 && id_of(l) == scrape).map(|l| l.seq).collect();
                if self.save(1, |ctx| state_plan(row, "dropped", "the picture's bytes were not kept", ctx.at_ms)) {
                    self.report.voided += seqs.len() as u64;
                    self.voids.extend(seqs);
                    self.report.dropped += 1;
                    if torn {
                        self.remove(scrape, true);
                    }
                }
                return Ok(false);
            }
        }
        if state == FinalState::Different {
            // C8: a damaged store is never overwritten.
            self.report.conflicts += 1;
            self.host.trace(json!({"phase": "fetch_repair", "level": "warn", "case": "C8", "conflicts": self.report.conflicts}));
            return Ok(true);
        }
        let host = self.host;
        let done = match item_at_store_path(host, scrape, file_type)? {
            Some((item, false)) => {
                let ok = self.save(2, |ctx| settle_plan(host, &row.fetch_id, scrape, &item, ctx));
                self.report.registered += u64::from(ok);
                ok
            }
            Some((_, true)) => {
                let ok = self.save(1, |ctx| state_plan(row, "dropped", "removed by the operator", ctx.at_ms));
                self.report.dropped += u64::from(ok);
                ok
            }
            None => {
                let ok = self.save(1, |ctx| state_plan(row, "stored", "stored, not registered", ctx.at_ms));
                self.report.stored += u64::from(ok);
                ok
            }
        };
        if done {
            self.remove(scrape, false);
        }
        Ok(!done)
    }

    /// C1, C2, C9 for one part no pending row names.
    fn part(&mut self, scrape: &str) -> Result<(), SbError> {
        if self.stopped {
            self.report.pending_left += 1;
            return Ok(());
        }
        let rows = rows_by_scrape(self.host.port(), &[scrape.to_owned()])?;
        let head = part_head(&self.root, scrape).unwrap_or_default();
        let file_type = rows.first().map(|r| r.file_type.clone()).filter(|t| !t.is_empty()).or_else(|| capture::picture_type(&head).map(str::to_owned));
        if !self.affordable(scrape, file_type.as_deref().unwrap_or("part")) {
            return Ok(());
        }
        match (self.matches(scrape), file_type) {
            (Some(false), _) => self.remove(scrape, true),
            (Some(true), None) => self.remove(scrape, false),
            (Some(true), Some(file_type)) => match capture::final_state(&self.root, scrape, &file_type) {
                Ok(FinalState::Equal) => self.remove(scrape, false),
                Ok(FinalState::Different) => self.report.conflicts += 1,
                Err(_) => self.report.conflicts += 1,
                Ok(FinalState::Absent) => {
                    if rows.iter().any(|r| !r.store_path.is_empty() && r.store_path != format!("{}/{scrape}.{file_type}", &scrape[..3])) {
                        self.report.conflicts += 1;
                        return Ok(());
                    }
                    // C9: placed again only when a capture row (stored or registered) or a library item
                    // at the store path names it; a second find alone does not (lead ruling R5).
                    let named = rows.iter().any(|r| r.how == "stored" && matches!(r.state.as_str(), "stored" | "registered"))
                        || item_at_store_path(self.host, scrape, &file_type)?.is_some();
                    if !named {
                        self.remove(scrape, false);
                    } else if matches!(capture::place_part(&self.root, scrape, &file_type), Place::Linked | Place::AlreadyEqual) {
                        self.report.replaced_lost_names += 1;
                        self.remove(scrape, false);
                    }
                }
            },
            (None, _) => {}
        }
        Ok(())
    }
}

fn id_of(line: &FetchLine) -> String {
    line.key.get("scrape_id").and_then(Value::as_str).unwrap_or_default().to_owned()
}

fn stamped(row: FetchedRow, at_ms: i64) -> FetchedRow {
    FetchedRow { created_at_ms: if row.created_at_ms == 0 { at_ms } else { row.created_at_ms }, updated_at_ms: at_ms, ..row }
}

/// The row a line describes: pending for `fetch.capture`, second_find for `fetch.second`.
fn row_from_line(line: &FetchLine, fetch_id: &str) -> Option<FetchedRow> {
    let scrape_id = id_of(line);
    if !is_hex64(&scrape_id) {
        return None;
    }
    let text = |k: &str| line.after.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
    let second = line.kind == EntryKind::FetchSecond;
    let file_type = text("type");
    Some(FetchedRow {
        fetch_id: fetch_id.to_owned(), state: if second { "second_find" } else { "pending" }.into(), how: if second { "second_find" } else { "stored" }.into(),
        store_path: text("store_path"), size: line.after.get("size").and_then(Value::as_u64).unwrap_or(0),
        event_id: line.after.get("event_id").and_then(Value::as_str).map(str::to_owned),
        picture_link: text("picture_link"), page_link: text("page_link"), source_id: text("source_id"), source_url: text("source_url"), job_id: text("job_id"),
        reason: line.after.get("reason").and_then(Value::as_str).map(str::to_owned), item_id: second.then(|| text("item_id")),
        save_id: line.save_id.clone(), scrape_id, file_type, ..FetchedRow::default()
    })
}

/// Runs the cases; answers the report and the seqs the host voids. Never turns saves off: an
/// unfinished repair (budget, a failed save) answers `finished: false` for the host's flag.
pub fn run(host: &dyn AdoptHost, lines: &[FetchLine], deadline: Instant) -> Result<(FetchRepairReport, Vec<u64>), String> {
    let started = Instant::now();
    let mut repair = Repair { host, root: host.data_root(), deadline, report: FetchRepairReport::default(), voids: Vec::new(), stopped: false };
    let parts = capture::list_parts(&repair.root).map_err(|e| format!("The Sourcebook staging folder cannot be read ({e})."))?;
    repair.report.parts_seen = parts.len() as u64;
    repair.lines(lines).map_err(|e| e.message)?;
    let pending = pending_rows(host.port(), PENDING_PER_START + 1).map_err(|e| e.message)?;
    let mut named: BTreeSet<String> = BTreeSet::new();
    for row in pending.iter().take(PENDING_PER_START) {
        if repair.pending(row, lines).map_err(|e| e.message)? {
            named.insert(row.scrape_id.clone());
        }
    }
    repair.report.pending_left += u64::from(pending.len() > PENDING_PER_START);
    for scrape in parts.iter().filter(|s| !named.contains(*s)) {
        if capture::part_path(&repair.root, scrape).exists() {
            repair.part(scrape).map_err(|e| e.message)?;
        }
    }
    let mut report = repair.report;
    report.finished = !repair.stopped && pending.len() <= PENDING_PER_START;
    report.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok((report, repair.voids))
}
