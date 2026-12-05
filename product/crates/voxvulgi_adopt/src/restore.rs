//! Restore's planners of the bring-in records (VV-0365-TD-029): batches first, then captures with
//! the item mapped by scrape id; never overwriting an existing row; a second restore writes nothing.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::{json, Value};
use voxvulgi_annotations::{draft, PlanOutcome, SaveContext};
use voxvulgi_kernel::{EntryKind, SbError, StorePort};

use crate::plans::{adopt_plan, batch_fields, capture_fields, AdoptRow};
use crate::rows::{batch_key, read_batches, read_captures, BatchRow, CaptureRow};

/// Folded records per call (one chunk save).
pub const RESTORE_CHUNK: usize = 200;

/// A folded `capture.def` of a safety copy (from `voxvulgi_journal::CaptureFacts`).
#[derive(Debug, Clone, PartialEq)]
pub struct FoldedCapture {
    pub capture_id: String,
    pub batch_id: String,
    pub scrape_id: String,
    /// `capture.def`'s after value.
    pub after: Value,
    pub rev: u64,
    pub seq: u64,
}

/// A folded `batch.def` of a safety copy (from `voxvulgi_journal::BatchFacts`).
#[derive(Debug, Clone, PartialEq)]
pub struct FoldedBatch {
    pub batch_id: String,
    /// `batch.def`'s after value.
    pub after: Value,
    pub rev: u64,
    pub seq: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct BatchRestoreCounts {
    pub written: u64,
    pub existing: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct CaptureRestoreCounts {
    pub written: u64,
    pub existing: u64,
    pub item_not_found: u64,
}

fn too_many(n: usize) -> Result<(), SbError> {
    if n > RESTORE_CHUNK {
        return Err(SbError::invalid_input(format!("Restore at most {RESTORE_CHUNK} records per chunk.")));
    }
    Ok(())
}

fn row_from<T: serde::de::DeserializeOwned>(after: &Value, ids: &[(&str, &str)]) -> Result<T, SbError> {
    let mut value = after.clone();
    if !value.is_object() {
        return Err(SbError::invalid_input("A folded record of the safety copy is not an object; it is skipped."));
    }
    for (k, v) in ids {
        value[*k] = json!(v);
    }
    serde_json::from_value(value).map_err(|e| SbError::invalid_input(format!("A folded record of the safety copy cannot be read ({e}).")))
}

/// Plan the folded batches this profile lacks (at most 200 per call): one new row and one
/// `batch.def` line each; an existing batch row is never changed.
pub fn plan_restore_batches(port: &dyn StorePort, folded: &[FoldedBatch], ctx: &SaveContext) -> Result<(PlanOutcome, BatchRestoreCounts), SbError> {
    too_many(folded.len())?;
    let ids: Vec<String> = folded.iter().map(|f| f.batch_id.clone()).collect();
    let existing: BTreeSet<String> = read_batches(port, &ids)?.into_iter().map(|b| b.batch_id).collect();
    let (mut counts, mut entries, mut rows, mut seen) = (BatchRestoreCounts::default(), Vec::new(), Vec::new(), BTreeSet::new());
    for f in folded {
        if !seen.insert(f.batch_id.clone()) {
            continue;
        }
        if existing.contains(&f.batch_id) {
            counts.existing += 1;
            continue;
        }
        let batch: BatchRow = row_from(&f.after, &[("batch_id", &f.batch_id)])?;
        let (fields, text) = batch_fields(&batch, 1, true, ctx);
        entries.push(draft(EntryKind::BatchDef, batch_key(&batch.batch_id), 1, batch.after(), ctx));
        rows.push(AdoptRow { table: "sb_adopt_batch", key: batch.batch_id.clone(), expected_rev: 0, fields, text: Some(text) });
        counts.written += 1;
    }
    Ok((adopt_plan(entries, rows, json!({"batches": counts}))?, counts))
}

/// Plan the folded captures this profile lacks (at most 200 per call), `item_id` mapped by scrape
/// id through `item_by_scrape`: one new row and one `capture.def` line each; an existing capture row
/// is never changed; a capture whose picture maps to no item is counted and not written.
pub fn plan_restore_captures(port: &dyn StorePort, folded: &[FoldedCapture], item_by_scrape: &BTreeMap<String, String>, ctx: &SaveContext) -> Result<(PlanOutcome, CaptureRestoreCounts), SbError> {
    too_many(folded.len())?;
    let ids: Vec<String> = folded.iter().map(|f| f.capture_id.clone()).collect();
    let existing: BTreeSet<String> = read_captures(port, &ids)?.into_iter().map(|c| c.capture_id).collect();
    let (mut counts, mut entries, mut rows, mut seen) = (CaptureRestoreCounts::default(), Vec::new(), Vec::new(), BTreeSet::new());
    for f in folded {
        if !seen.insert(f.capture_id.clone()) {
            continue;
        }
        if existing.contains(&f.capture_id) {
            counts.existing += 1;
            continue;
        }
        let Some(item_id) = item_by_scrape.get(&f.scrape_id) else {
            counts.item_not_found += 1;
            continue;
        };
        let capture: CaptureRow = row_from(&f.after, &[("capture_id", &f.capture_id), ("batch_id", &f.batch_id), ("scrape_id", &f.scrape_id), ("item_id", item_id)])?;
        entries.push(draft(EntryKind::CaptureDef, capture.key(), 1, capture.after(), ctx));
        rows.push(AdoptRow { table: "sb_capture", key: capture.capture_id.clone(), expected_rev: 0, fields: capture_fields(&capture, 1, true, ctx), text: None });
        counts.written += 1;
    }
    Ok((adopt_plan(entries, rows, json!({"captures": counts}))?, counts))
}
