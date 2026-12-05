//! Bring-in records of a safety copy (WP-0365 lead decision restore, VV-0365-TD-029): the folded
//! `batch.def` and `capture.def` lines converted to `voxvulgi_adopt`'s restore inputs, the scrape
//! id -> item map, and the write chunks: batches first, then captures with `item_id` mapped by
//! scrape id (a capture whose picture is neither found nor registered here is counted, never
//! written). Each chunk reads this profile's rows fresh and plans with the fill rule: an existing
//! batch or capture row is never changed, so a second restore writes nothing.
//!
//! A picture brought in on the profile of the copy has an `item.hash` line (register-by-hash wrote
//! it), so the existing ladder maps or registers it (the pictures folder laid out
//! `<3 hex>/<scrape id>.<type>` is a copy of the Sourcebook store, VV-0364-TD-018) and its scrape id
//! maps to that item. A scrape id no source item names is looked up by this profile's own
//! `sb_item.hash`. Adoption lines are never replayed: restore writes rows from folded facts only.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use voxvulgi_adopt::restore::{plan_restore_batches, plan_restore_captures, FoldedBatch, FoldedCapture};
use voxvulgi_adopt::rows::{normal_item_id, read_batches, read_captures};
use voxvulgi_annotations::{PlanOutcome, RestoreTally, SaveContext};
use voxvulgi_journal::{AdoptDefinitions, SourceIdentity};
use voxvulgi_kernel::{EntryKind, SbError, StorePort};

use crate::ladder::{map_batch, read_index, LADDER_BATCH, LIBRARY_ROWS_SQL};
use crate::report::RestoreReport;

/// Batches per chunk (one line each).
const BATCHES_PER_CHUNK: usize = 100;
/// Captures per chunk, and their claims text bytes before the line overhead (the journal cap is
/// 262,144 bytes per save; a claims text is at most 16 KiB).
const CAPTURES_PER_CHUNK: usize = 100;
const CAPTURE_CHUNK_TEXT_BYTES: usize = 160 * 1024;
const CAPTURE_LINE_OVERHEAD: usize = 900;

/// Where a capture's picture landed here: (this profile's item id, or in a preview the source
/// item id standing in for a would-be registration; whether it is that stand-in).
pub(crate) type Target = Option<(String, bool)>;

/// The copy's folded batches and captures as `voxvulgi_adopt` takes them.
pub(crate) fn folded(defs: &AdoptDefinitions) -> (Vec<FoldedBatch>, Vec<FoldedCapture>) {
    let batches = defs.batches.values().filter_map(|b| b.value.as_ref().map(|v| FoldedBatch {
        batch_id: b.batch_id.clone(), after: v.after.clone(), rev: v.rev, seq: v.seq,
    })).collect();
    let captures = defs.captures.values().filter_map(|c| c.value.as_ref().map(|v| FoldedCapture {
        capture_id: c.capture_id.clone(), batch_id: c.batch_id.clone(), scrape_id: c.scrape_id.clone(), after: v.after.clone(), rev: v.rev, seq: v.seq,
    })).collect();
    (batches, captures)
}

/// The in-copy counts of `batch.def` and `capture.def`.
pub(crate) fn count_in_copy(batches: &[FoldedBatch], captures: &[FoldedCapture], report: &mut RestoreReport) {
    report.kind(EntryKind::BatchDef.as_str()).in_copy += batches.len() as u64;
    report.kind(EntryKind::CaptureDef.as_str()).in_copy += captures.len() as u64;
}

/// Each capture's target: the item its scrape id's source item mapped to or was registered as
/// (`by_hash`: source hash -> target), else this profile's item holding that hash (reads only).
pub(crate) fn targets(port: &dyn StorePort, captures: &[FoldedCapture], by_hash: &BTreeMap<String, (String, bool)>) -> Result<Vec<Target>, SbError> {
    let unnamed: Vec<String> = captures.iter().map(|c| c.scrape_id.clone()).filter(|s| !by_hash.contains_key(s)).collect::<BTreeSet<_>>().into_iter().collect();
    let mut here: BTreeMap<String, String> = BTreeMap::new();
    for batch in unnamed.chunks(LADDER_BATCH) {
        let identities: Vec<SourceIdentity> = batch.iter().map(|h| SourceIdentity { hash: Some(h.clone()), ..SourceIdentity::default() }).collect();
        let mappings = map_batch(port, &identities.iter().collect::<Vec<_>>(), &[])?;
        here.extend(batch.iter().zip(mappings).filter_map(|(h, m)| m.target.map(|t| (h.clone(), t))));
    }
    Ok(captures.iter().map(|c| by_hash.get(&c.scrape_id).cloned().or_else(|| here.get(&c.scrape_id).map(|t| (t.clone(), false)))).collect())
}

/// One write chunk of bring-in records.
#[derive(Debug, Clone)]
pub(crate) enum AdoptChunk {
    Batches(Vec<FoldedBatch>),
    Captures(Vec<(FoldedCapture, Target)>),
}

/// The write chunks: batches, then captures (at most 100 per chunk and 160 KiB of claims text).
pub(crate) fn chunks(batches: Vec<FoldedBatch>, captures: Vec<FoldedCapture>, targets: Vec<Target>) -> Vec<AdoptChunk> {
    let mut out: Vec<AdoptChunk> = batches.chunks(BATCHES_PER_CHUNK).map(|c| AdoptChunk::Batches(c.to_vec())).collect();
    let (mut chunk, mut bytes) = (Vec::new(), 0usize);
    for (capture, target) in captures.into_iter().zip(targets) {
        let size = capture.after["claims_json"].as_str().map_or(0, str::len) + CAPTURE_LINE_OVERHEAD;
        if !chunk.is_empty() && (chunk.len() == CAPTURES_PER_CHUNK || bytes + size > CAPTURE_CHUNK_TEXT_BYTES) {
            out.push(AdoptChunk::Captures(std::mem::take(&mut chunk)));
            bytes = 0;
        }
        chunk.push((capture, target));
        bytes += size;
    }
    if !chunk.is_empty() {
        out.push(AdoptChunk::Captures(chunk));
    }
    out
}

/// Library items of `ids` that exist here (normalised ids).
fn existing_items(port: &dyn StorePort, ids: &[String]) -> Result<BTreeSet<String>, SbError> {
    let mut out = BTreeSet::new();
    for batch in ids.chunks(LADDER_BATCH) {
        let rows: Vec<(String, Option<String>, Option<i64>)> = read_index(port, LIBRARY_ROWS_SQL, serde_json::json!({"ids": batch}), 0)?;
        out.extend(rows.into_iter().map(|(id, _, _)| normal_item_id(&id)));
    }
    Ok(out)
}

/// The tally of one chunk of `kind`: rows already there are `already` when they hold the copy's
/// value, else `kept`; of the rest the planner writes `written`, and the others found no item.
fn tally(kind: EntryKind, total: usize, written: u64, present: &[(Value, Value)]) -> (RestoreTally, Vec<&'static str>) {
    let mut tally = RestoreTally::default();
    let already = present.iter().filter(|(row, copy)| row == copy).count() as u64;
    tally.written.insert(kind.as_str().to_owned(), written);
    tally.already.insert(kind.as_str().to_owned(), already);
    tally.kept.insert(kind.as_str().to_owned(), present.len() as u64 - already);
    let not_found = (total as u64).saturating_sub(written + present.len() as u64);
    (tally, vec![kind.as_str(); not_found as usize])
}

impl AdoptChunk {
    pub(crate) fn len(&self) -> usize {
        match self {
            AdoptChunk::Batches(v) => v.len(),
            AdoptChunk::Captures(v) => v.len(),
        }
    }

    pub(crate) fn split(self) -> (Self, Self) {
        match self {
            AdoptChunk::Batches(mut v) => {
                let rest = v.split_off(v.len() / 2);
                (AdoptChunk::Batches(v), AdoptChunk::Batches(rest))
            }
            AdoptChunk::Captures(mut v) => {
                let rest = v.split_off(v.len() / 2);
                (AdoptChunk::Captures(v), AdoptChunk::Captures(rest))
            }
        }
    }

    /// Fresh reads of this profile's rows (and, for captures, of the mapped library items), then
    /// the fill-rule planner: (plan, tally, the kinds of facts not matched).
    pub(crate) fn plan(&self, port: &dyn StorePort, ctx: &SaveContext) -> Result<(PlanOutcome, RestoreTally, Vec<&'static str>), SbError> {
        match self {
            AdoptChunk::Batches(v) => {
                let rows = read_batches(port, &v.iter().map(|b| b.batch_id.clone()).collect::<Vec<_>>())?;
                let present: Vec<(Value, Value)> = rows.iter()
                    .filter_map(|r| v.iter().find(|b| b.batch_id == r.batch_id).map(|b| (r.after(), b.after.clone()))).collect();
                let (plan, counts) = plan_restore_batches(port, v, ctx)?;
                let (tally, unmatched) = tally(EntryKind::BatchDef, v.len(), counts.written, &present);
                Ok((plan, tally, unmatched))
            }
            AdoptChunk::Captures(v) => {
                let mapped: Vec<String> = v.iter().filter_map(|(_, t)| t.as_ref().filter(|(_, stand_in)| !stand_in).map(|(id, _)| id.clone())).collect();
                let found = existing_items(port, &mapped)?;
                let item_by_scrape: BTreeMap<String, String> = v.iter().filter_map(|(c, t)| match t {
                    Some((id, true)) => Some((c.scrape_id.clone(), id.clone())),
                    Some((id, false)) if found.contains(&normal_item_id(id)) => Some((c.scrape_id.clone(), id.clone())),
                    _ => None,
                }).collect();
                let folded: Vec<FoldedCapture> = v.iter().map(|(c, _)| c.clone()).collect();
                let rows = read_captures(port, &folded.iter().map(|c| c.capture_id.clone()).collect::<Vec<_>>())?;
                let present: Vec<(Value, Value)> = rows.iter()
                    .filter_map(|r| folded.iter().find(|c| c.capture_id == r.capture_id).map(|c| (r.after(), c.after.clone()))).collect();
                let (plan, counts) = plan_restore_captures(port, &folded, &item_by_scrape, ctx)?;
                let (tally, unmatched) = tally(EntryKind::CaptureDef, v.len(), counts.written, &present);
                Ok((plan, tally, unmatched))
            }
        }
    }
}
