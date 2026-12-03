//! The removal check (lead decision removal-check, VV-0364-TD-019; VV-0356-TD-021).
//!
//! Removed means the item's `library_item` row is gone or its `file_status` is
//! `operator_deleted`; `missing` and `delete_pending` are not removed; an item marked removed
//! whose row is `available` again is marked not removed. Only rows are read, never a file. Scope:
//! items with an `sb_item` or `sb_note` row. Changes go as `item.removed` lines in chunks of at
//! most 200 through the save sequence.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::json;
use voxvulgi_annotations::{plan_removed_set, ItemIdentity, ItemRow, PlanOutcome, MAX_ITEMS_PER_CHUNK};
use voxvulgi_kernel::{CancelFlag, ErrorCode, SbError, StorePort};

use crate::hashing::UPKEEP_MERGE_SQL;
use crate::ladder::{read_gone_identities, read_identities, read_index, read_item_rows};
use crate::{fresh_context, Env};

pub const DAILY_MAX_IDS: usize = 20_000;
pub const DAILY_MAX_STORE_MS: u64 = 5_000;
pub const SHUTDOWN_MAX_MS: u64 = 500;
/// Keys read per walk step.
pub const WALK_CHUNK: usize = 500;
const COMMAND: &str = "sourcebook.removed.check";

pub(crate) const UPKEEP_READ_SQL: &str = "SELECT removed_cursor, removed_last_run_ms, hash_last_run_ms FROM ONLY type::record('sb_meta', 'upkeep');";
/// The next Sourcebook-keyed item ids after the cursor, from both tables.
pub(crate) const WALK_SQL: &str = "\
SELECT VALUE item_id FROM sb_item WHERE item_id > $after ORDER BY item_id LIMIT $limit;
SELECT VALUE target_id FROM sb_note WHERE target_id > $after ORDER BY target_id LIMIT $limit;";
pub(crate) const STATUS_SQL: &str = "SELECT VALUE [vv_id, file_status] FROM $ids.map(|$i| type::record('library_item', $i)) WHERE vv_id != NONE;";
/// Items set to operator_deleted since this start (idx_vv_library_status_created), bounded.
pub(crate) const SHUTDOWN_SQL: &str = "SELECT VALUE vv_id FROM library_item WHERE file_status = 'operator_deleted' AND file_status_changed_at_ms >= $since ORDER BY created_at_ms DESC LIMIT 500;";
pub(crate) const KEYED_SQL: &str = "\
SELECT VALUE item_id FROM $ids.map(|$i| type::record('sb_item', $i));
SELECT VALUE target_id FROM $keys.map(|$k| type::record('sb_note', $k));";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemovedMode {
    /// The bounded daily walk, resumed from `sb_meta:upkeep.removed_cursor`.
    Daily { max_ids: usize, max_store_ms: u64 },
    /// The shutdown window: items set to `operator_deleted` since `since_ms`.
    Shutdown { since_ms: i64, max_ms: u64 },
}

impl RemovedMode {
    pub fn daily() -> RemovedMode {
        RemovedMode::Daily { max_ids: DAILY_MAX_IDS, max_store_ms: DAILY_MAX_STORE_MS }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RemovedReport {
    pub checked: u64,
    pub marked_removed: u64,
    pub marked_present: u64,
    pub cursor_done: bool,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Upkeep {
    pub removed_cursor: Option<String>,
    pub removed_last_run_ms: Option<i64>,
    pub hash_last_run_ms: Option<i64>,
}

/// `sb_meta:upkeep` (defaults when absent).
pub fn read_upkeep(port: &dyn StorePort) -> Result<Upkeep, SbError> {
    let value: Option<Upkeep> = read_index(port, UPKEEP_READ_SQL, json!({}), 0)?;
    Ok(value.unwrap_or_default())
}

/// The wanted `removed` value for a library status (`None`: leave as it is).
pub fn wanted_removed(status: Option<&str>) -> Option<bool> {
    match status {
        None | Some("operator_deleted") => Some(true),
        Some("available") => Some(false),
        Some(_) => None,
    }
}

/// Evaluates and writes one set of Sourcebook-keyed ids; answers (removed, present) marks.
fn check_ids(env: &Env, ids: &[String], cancel: &CancelFlag) -> Result<(u64, u64), SbError> {
    let mut status: HashMap<String, Option<String>> = HashMap::new();
    for batch in ids.chunks(WALK_CHUNK) {
        let rows: Vec<(String, Option<String>)> = read_index(env.port, STATUS_SQL, json!({"ids": batch}), 0)?;
        status.extend(rows);
    }
    let rows = read_item_rows(env.port, ids)?;
    let mut changes: BTreeMap<String, bool> = BTreeMap::new();
    for id in ids {
        let library = status.get(id).map(|s| s.as_deref().unwrap_or(""));
        let current = rows.get(id).is_some_and(|r| r.removed);
        if let Some(want) = wanted_removed(library) {
            if want != current {
                changes.insert(id.clone(), want);
            }
        }
    }
    let (mut removed, mut present) = (0u64, 0u64);
    let ids: Vec<String> = changes.keys().cloned().collect();
    for chunk in ids.chunks(MAX_ITEMS_PER_CHUNK) {
        if cancel.is_cancelled() {
            break;
        }
        let mut planned: Vec<bool> = Vec::new();
        let result = {
            let mut plan = || {
                // Fresh reads each try: the library row may have come back or gone meanwhile.
                let found = read_identities(env.port, chunk)?;
                let gone: Vec<String> = chunk.iter().filter(|id| !found.contains_key(*id)).cloned().collect();
                let gone_rows: HashMap<String, ItemRow> = read_item_rows(env.port, &gone)?;
                let gone_ids = read_gone_identities(env.port, &gone, &gone_rows)?;
                let mut items: Vec<(ItemIdentity, Option<ItemRow>, bool)> = Vec::new();
                for id in chunk {
                    let want = changes[id];
                    match (found.get(id), gone_ids.get(id)) {
                        (Some((identity, row)), _) => items.push((identity.clone(), row.clone(), want)),
                        (None, Some(identity)) => items.push((identity.clone(), gone_rows.get(id).cloned(), want)),
                        (None, None) => {}
                    }
                }
                planned = items.iter().filter(|(_, row, want)| row.as_ref().is_some_and(|r| r.removed) != *want).map(|(_, _, w)| *w).collect();
                if items.is_empty() {
                    return Ok(PlanOutcome::NothingToDo(json!({})));
                }
                plan_removed_set(&items, &fresh_context(COMMAND, (env.now_ms)()))
            };
            env.saver.save(COMMAND, chunk.len(), cancel, &mut plan)
        };
        match result {
            Ok(_) => {
                removed += planned.iter().filter(|w| **w).count() as u64;
                present += planned.iter().filter(|w| !**w).count() as u64;
            }
            Err(error) if error.code == ErrorCode::StoreConflict || error.code == ErrorCode::Cancelled => {}
            Err(error) => return Err(error),
        }
    }
    Ok((removed, present))
}

/// Runs the removal check in `mode`.
pub fn run_removed_check(env: &Env, mode: RemovedMode, cancel: &CancelFlag) -> Result<RemovedReport, SbError> {
    let started = Instant::now();
    let mut report = RemovedReport::default();
    match mode {
        RemovedMode::Daily { max_ids, max_store_ms } => {
            let mut cursor = read_upkeep(env.port)?.removed_cursor.unwrap_or_default();
            let mut store_ms = 0u64;
            loop {
                if cancel.is_cancelled() || report.checked as usize >= max_ids || store_ms >= max_store_ms {
                    break;
                }
                // Never more ids than the budget has left.
                let limit = WALK_CHUNK.min(max_ids - report.checked as usize).max(1);
                let read_started = Instant::now();
                let results = env.port.read(WALK_SQL, json!({"after": cursor, "limit": limit}))?;
                let list = |i: usize| -> Vec<String> { results.get(i).and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default() };
                let (items, notes) = (list(0), list(1));
                let full = items.len() >= limit || notes.len() >= limit;
                let mut ids: BTreeSet<String> = items.into_iter().chain(notes).collect();
                while ids.len() > limit {
                    ids.pop_last();
                }
                let ids: Vec<String> = ids.into_iter().collect();
                let done = !full && ids.len() < limit;
                let Some(last) = ids.last().cloned() else {
                    report.cursor_done = true;
                    break;
                };
                let (removed, present) = check_ids(env, &ids, cancel)?;
                store_ms += read_started.elapsed().as_millis() as u64;
                report.checked += ids.len() as u64;
                report.marked_removed += removed;
                report.marked_present += present;
                cursor = last;
                if done {
                    report.cursor_done = true;
                    break;
                }
            }
            let next = if report.cursor_done { None } else { Some(cursor) };
            env.port.commit(UPKEEP_MERGE_SQL, json!({"fields": {"removed_cursor": next, "removed_last_run_ms": (env.now_ms)()}}))?;
        }
        RemovedMode::Shutdown { since_ms, max_ms } => {
            let over = || started.elapsed().as_millis() as u64 >= max_ms;
            let ids: Vec<String> = read_index(env.port, SHUTDOWN_SQL, json!({"since": since_ms}), 0)?;
            if !ids.is_empty() && !over() {
                let keys: Vec<String> = ids.iter().map(|id| format!("item.{id}")).collect();
                let results = env.port.read(KEYED_SQL, json!({"ids": ids, "keys": keys}))?;
                let list = |i: usize| -> Vec<String> { results.get(i).and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default() };
                let keyed: BTreeSet<String> = list(0).into_iter().chain(list(1)).collect();
                let keyed: Vec<String> = keyed.into_iter().collect();
                report.checked = keyed.len() as u64;
                if !keyed.is_empty() && !over() {
                    let (removed, present) = check_ids(env, &keyed, cancel)?;
                    report.marked_removed = removed;
                    report.marked_present = present;
                }
            }
            report.cursor_done = true;
        }
    }
    report.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Fake;

    #[test]
    fn wp0364_removed_definition() {
        assert_eq!(wanted_removed(None), Some(true), "library row gone");
        assert_eq!(wanted_removed(Some("operator_deleted")), Some(true));
        assert_eq!(wanted_removed(Some("available")), Some(false), "back after a re-download");
        assert_eq!(wanted_removed(Some("missing")), None, "a NAS can come back");
        assert_eq!(wanted_removed(Some("delete_pending")), None, "a delete can be undone");
        let fake = Fake::default();
        for (id, status) in [("a", "available"), ("b", "operator_deleted"), ("c", "missing"), ("d", "delete_pending"), ("f", "available")] {
            fake.library_item(id, status, 1, &format!("m/{id}.jpg"));
        }
        for id in ["a", "b", "c", "d", "e"] {
            fake.sb_item(id, None, false);
        }
        fake.sb_note("f", "a note only");
        fake.sb_note("g", "row gone, note only");
        fake.source("e", "youtube", "v-e");
        let env = fake.env(None);
        let report = run_removed_check(&env, RemovedMode::daily(), &CancelFlag::new()).unwrap();
        assert_eq!((report.checked, report.marked_removed, report.marked_present, report.cursor_done), (7, 3, 0, true), "{report:?}");
        assert_eq!(fake.removed_ids(), ["b", "e", "g"]);
        // The gone item's key comes from its source identity, media_path null.
        let keys = fake.line_keys("item.removed");
        let e = keys.iter().find(|k| k["item_id"] == "e").unwrap();
        assert_eq!((e["service"].as_str(), e["media_id"].as_str(), e["media_path"].is_null()), (Some("youtube"), Some("v-e"), true));
        // b is re-downloaded: marked not removed; a rerun changes nothing else.
        fake.set_status("b", "available");
        let report = run_removed_check(&env, RemovedMode::daily(), &CancelFlag::new()).unwrap();
        assert_eq!((report.marked_removed, report.marked_present), (0, 1));
        assert_eq!(fake.removed_ids(), ["e", "g"]);
        // The budget: 2 ids per run resumes from the cursor and reaches the end on the 4th run.
        let fake = Fake::default();
        for i in 0..7 {
            fake.sb_item(&format!("x{i}"), None, false);
        }
        let env = fake.env(None);
        let mut runs = 0;
        loop {
            runs += 1;
            let report = run_removed_check(&env, RemovedMode::Daily { max_ids: 2, max_store_ms: u64::MAX }, &CancelFlag::new()).unwrap();
            assert!(report.checked <= WALK_CHUNK as u64);
            if report.cursor_done {
                break;
            }
            assert!(runs < 10);
        }
        assert_eq!(runs, 4, "2 + 2 + 2 + 1 ids");
        assert_eq!(fake.removed_ids().len(), 7, "every gone row marked across runs");
        // Shutdown: only operator_deleted rows changed since the start that have Sourcebook rows.
        let fake = Fake::default();
        fake.library_item("s1", "operator_deleted", 1, "m/s1.jpg");
        fake.library_item("s2", "operator_deleted", 2, "m/s2.jpg");
        fake.sb_item("s1", None, false);
        let env = fake.env(None);
        let report = run_removed_check(&env, RemovedMode::Shutdown { since_ms: 0, max_ms: SHUTDOWN_MAX_MS }, &CancelFlag::new()).unwrap();
        assert_eq!((report.checked, report.marked_removed), (1, 1));
        assert_eq!(fake.removed_ids(), ["s1"]);
    }
}
