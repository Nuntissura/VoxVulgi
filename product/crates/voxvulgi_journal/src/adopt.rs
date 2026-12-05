//! Old jobs brought in (WP-0365, VV-0365-TD-027): the folded `capture.def` lines per capture id and
//! `batch.def` lines per batch id of a safety copy, for restore and `vv`.
//!
//! As in [`crate::fold`]: the last value per record that no void line names, a repair line counting
//! under the kind that owns its field (`capture`, `batch_def`). Lines of a kind this build does not
//! know are skipped and counted. Lines may be pushed with or without their void lines (voids only
//! name earlier lines). Adoption lines are never replayed at startup; this fold only serves
//! restore, `vv` and the checks.

use crate::fold::FoldValue;
use crate::line::Line;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use voxvulgi_kernel::{value_kind_for_field, EntryKind};

/// What the safety copy knows of one capture (key `capture_id`): `value.after` is
/// `{lanes, lane, type, size, how, claims_json, claims_dropped, claim_day, claim_day_basis, listed,
/// ledger_hash_differs}`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct CaptureFacts {
    pub capture_id: String,
    pub batch_id: String,
    pub scrape_id: String,
    pub value: Option<FoldValue>,
}

/// What the safety copy knows of one batch (key `batch_id`): `value.after` is
/// `{label, format, root_display, store_root, lists, state, runs, started_at_ms, finished_at_ms}`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct BatchFacts {
    pub batch_id: String,
    pub value: Option<FoldValue>,
}

/// The bring-in records of a safety copy, each map sorted by its key.
#[derive(Debug, Clone, Default, Serialize)]
pub struct AdoptDefinitions {
    pub captures: BTreeMap<String, CaptureFacts>,
    pub batches: BTreeMap<String, BatchFacts>,
}

#[derive(Default)]
pub struct AdoptFolder {
    voided: BTreeSet<u64>,
    captures: BTreeMap<String, (String, String, Vec<FoldValue>)>,
    batches: BTreeMap<String, Vec<FoldValue>>,
    unknown: u64,
}

fn key_text(line: &Line, field: &str) -> Option<String> {
    line.key.get(field).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned)
}

impl AdoptFolder {
    /// Take one line (in seq order). Only `capture.def` and `batch.def` lines (and repairs of their
    /// fields) carry a fact; void lines are remembered; unknown kinds are counted.
    pub fn push(&mut self, line: &Line) {
        let kind = match line.kind {
            EntryKind::Void => {
                if let Some(of) = line.key.get("of_seq").and_then(Value::as_u64) {
                    self.voided.insert(of);
                }
                return;
            }
            EntryKind::Unknown(_) => {
                self.unknown += 1;
                return;
            }
            EntryKind::Repair => match value_kind_for_field(&line.field) {
                Some(kind) => kind,
                None => return,
            },
            kind => kind,
        };
        let value = FoldValue { seq: line.seq, rev: line.rev, save_id: line.save_id.clone(), after: line.after.clone() };
        match kind {
            EntryKind::CaptureDef => {
                let Some(capture_id) = key_text(line, "capture_id") else { return };
                let slot = self.captures.entry(capture_id).or_default();
                if let Some(batch) = key_text(line, "batch_id") {
                    slot.0 = batch;
                }
                if let Some(scrape) = key_text(line, "scrape_id") {
                    slot.1 = scrape;
                }
                slot.2.push(value);
            }
            EntryKind::BatchDef => {
                let Some(batch_id) = key_text(line, "batch_id") else { return };
                self.batches.entry(batch_id).or_default().push(value);
            }
            _ => {}
        }
    }

    /// Lines of a kind this build does not know, pushed so far (skipped).
    pub fn unknown_kind_lines(&self) -> u64 {
        self.unknown
    }

    /// The records; one left without any value is not listed.
    pub fn finish(self) -> AdoptDefinitions {
        let voided = self.voided;
        let last = |history: Vec<FoldValue>| history.into_iter().rev().find(|v| !voided.contains(&v.seq));
        let captures = self
            .captures
            .into_iter()
            .filter_map(|(capture_id, (batch_id, scrape_id, history))| {
                last(history).map(|v| (capture_id.clone(), CaptureFacts { capture_id, batch_id, scrape_id, value: Some(v) }))
            })
            .collect();
        let batches = self
            .batches
            .into_iter()
            .filter_map(|(batch_id, history)| last(history).map(|v| (batch_id.clone(), BatchFacts { batch_id, value: Some(v) })))
            .collect();
        AdoptDefinitions { captures, batches }
    }
}
