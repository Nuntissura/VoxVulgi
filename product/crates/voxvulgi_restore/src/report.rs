//! The restore report (VV-0364-TD-017): per kind, per rung, the counted cases and the source.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{json, Value};
use voxvulgi_calendar::restore::CalendarRestoreCounts;
use voxvulgi_journal::{SourceIdentity, SourceSummary};

/// The journaled kinds restore carries, by wire name (WP-0365: with the bring-in records of old
/// jobs and pictures, `capture.def` and `batch.def`; WP-0362: the eight calendar kinds).
pub const KINDS: [&str; 14] = [
    "note.text", "item.hidden_everywhere", "item.hash", "item.removed", "capture.def", "batch.def",
    "event.def", "event.origin", "event.confirm", "event.state", "event.place", "event.attach", "calendar.import", "vault.link",
];
/// WP-0360: the tag kinds a restore also carries (a run's report lists all eight).
pub const TAG_KINDS: [&str; 4] = ["tag.name", "tag.state", "tag.link", "tag.pos"];
/// WP-0361: the subject kinds a restore also carries, with `note.text (subjects)`.
pub const SUBJECT_KINDS: [&str; 8] = [
    "subject.names", "subject.info", "subject.state", "subject.member", "source.def", "source.link", "book.member", "book.hidden",
];
pub const SUBJECT_NOTES: &str = "note.text (subjects)";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct KindCounts {
    pub in_copy: u64,
    pub restored: u64,
    pub already: u64,
    pub kept: u64,
    pub not_matched: u64,
}

/// WP-0365: old-job records restored (`written`) or already there (`existing`, never overwritten).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct BatchCounts {
    pub written: u64,
    pub existing: u64,
}

/// WP-0365: brought-in picture records restored, already there, or whose picture is neither found
/// nor registered here (never written).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct CaptureCounts {
    pub written: u64,
    pub existing: u64,
    pub item_not_found: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RestoreReport {
    pub dry_run: bool,
    /// The source check (its `voided` set left empty).
    pub source: SourceSummary,
    pub per_kind: BTreeMap<String, KindCounts>,
    /// Items mapped per rung: item_id, hash, source, path.
    pub mapped_by: BTreeMap<String, u64>,
    pub ambiguous: u64,
    pub ladder_disagreements: u64,
    /// The first 20 disagreements: `{item_id, rung, chosen, other_rung, other}` (ids only).
    pub disagreement_sample: Vec<Value>,
    pub collided: u64,
    pub needs_hashing: u64,
    pub hashed: u64,
    pub registered: u64,
    pub file_missing: u64,
    pub hash_mismatch: u64,
    pub removed_not_registered: u64,
    pub busy_chunks: u64,
    pub last_seq_used: u64,
    /// At most 50 unmatched source items by key (never note text).
    pub unmatched_sample: Vec<SourceIdentity>,
    /// WP-0360: source tags mapped per rung (`id`, `name`, `created`).
    pub tags_mapped_by: BTreeMap<String, u64>,
    /// WP-0360: links whose tag is not defined in the copy.
    pub links_tag_not_found: u64,
    /// WP-0361: source subjects mapped per rung (`id`, `name`, `created`, `ambiguous`).
    pub subjects_mapped_by: BTreeMap<String, u64>,
    /// WP-0361: book rows whose item maps to no library item here.
    pub book_items_not_found: u64,
    /// WP-0361: lines of a kind this build does not know (skipped).
    pub unknown_kind_lines: u64,
    /// WP-0365 (VV-0365-TD-029): the `batch.def` and `capture.def` rows of `per_kind` by outcome.
    pub batches: BatchCounts,
    pub captures: CaptureCounts,
    /// WP-0362 (VV-0362-TD-038): calendar records written or existing per record kind, events'
    /// subject links and placements not matched here, attachment files missing or copied.
    pub calendar: CalendarRestoreCounts,
    pub elapsed_ms: u64,
}

impl RestoreReport {
    pub(crate) fn new(dry_run: bool, mut source: SourceSummary) -> RestoreReport {
        source.voided.clear();
        let last_seq_used = source.last_good_seq;
        RestoreReport {
            dry_run,
            source,
            per_kind: KINDS.iter().map(|k| ((*k).to_owned(), KindCounts::default())).collect(),
            mapped_by: ["item_id", "hash", "source", "path"].iter().map(|r| ((*r).to_owned(), 0)).collect(),
            ambiguous: 0,
            ladder_disagreements: 0,
            disagreement_sample: Vec::new(),
            collided: 0,
            needs_hashing: 0,
            hashed: 0,
            registered: 0,
            file_missing: 0,
            hash_mismatch: 0,
            removed_not_registered: 0,
            busy_chunks: 0,
            last_seq_used,
            unmatched_sample: Vec::new(),
            tags_mapped_by: ["id", "name", "created"].iter().map(|r| ((*r).to_owned(), 0)).collect(),
            links_tag_not_found: 0,
            subjects_mapped_by: ["id", "name", "created", "ambiguous"].iter().map(|r| ((*r).to_owned(), 0)).collect(),
            book_items_not_found: 0,
            unknown_kind_lines: 0,
            batches: BatchCounts::default(),
            captures: CaptureCounts::default(),
            calendar: CalendarRestoreCounts::default(),
            elapsed_ms: 0,
        }
    }

    /// WP-0365: `batches` and `captures` from their `per_kind` rows (restored is written; already
    /// and kept are existing; not matched is a picture not found).
    pub(crate) fn adopt_counts(&mut self) {
        let (batch, capture) = (*self.kind("batch.def"), *self.kind("capture.def"));
        self.batches = BatchCounts { written: batch.restored, existing: batch.already + batch.kept };
        self.captures = CaptureCounts { written: capture.restored, existing: capture.already + capture.kept, item_not_found: capture.not_matched };
    }

    /// The per-kind rows of the tag and (WP-0361) subject kinds too (a restore run's report).
    pub(crate) fn with_tag_kinds(mut self) -> RestoreReport {
        for kind in TAG_KINDS.iter().chain(SUBJECT_KINDS.iter()).chain([SUBJECT_NOTES].iter()) {
            self.kind(kind);
        }
        self
    }

    pub(crate) fn kind(&mut self, kind: &str) -> &mut KindCounts {
        self.per_kind.entry(kind.to_owned()).or_default()
    }

    /// The counts of a `sourcebook_run` trace row: no path, no note text, no item key.
    pub fn trace_counts(&self) -> Value {
        json!({
            "dry_run": self.dry_run,
            "per_kind": self.per_kind,
            "mapped_by": self.mapped_by,
            "ambiguous": self.ambiguous, "ladder_disagreements": self.ladder_disagreements, "collided": self.collided,
            "needs_hashing": self.needs_hashing, "hashed": self.hashed, "registered": self.registered,
            "file_missing": self.file_missing, "hash_mismatch": self.hash_mismatch,
            "removed_not_registered": self.removed_not_registered, "busy_chunks": self.busy_chunks,
            "last_seq_used": self.last_seq_used, "source_lines": self.source.lines,
            "damage": self.source.damage.is_some(), "torn_tail": self.source.torn_tail,
            "unmatched": self.unmatched_sample.len(),
            "tags_mapped_by": self.tags_mapped_by, "links_tag_not_found": self.links_tag_not_found,
            "subjects_mapped_by": self.subjects_mapped_by, "book_items_not_found": self.book_items_not_found,
            "unknown_kind_lines": self.unknown_kind_lines, "batches": self.batches, "captures": self.captures, "calendar": self.calendar,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0364_report_trace_counts_carry_no_keys() {
        let summary = SourceSummary {
            segments: 1, bytes: 10, lines: 3, last_good_seq: 3, head_sha: "a".repeat(64), damage: None, torn_tail: false,
            bound_store_id: None, lines_per_kind: BTreeMap::new(), voided: [2].into_iter().collect(),
        };
        let mut report = RestoreReport::new(true, summary);
        assert!(report.source.voided.is_empty(), "voided is not reported");
        assert_eq!(report.last_seq_used, 3);
        report.unmatched_sample.push(SourceIdentity { item_id: "x".into(), media_path: Some("secret/path.jpg".into()), ..SourceIdentity::default() });
        report.kind("note.text").in_copy = 4;
        let counts = report.trace_counts().to_string();
        assert!(!counts.contains("secret") && !counts.contains("\"x\""), "{counts}");
        assert_eq!(report.per_kind.len(), 14);
        assert_eq!(serde_json::to_value(&report).unwrap()["per_kind"]["note.text"]["in_copy"], 4);
    }
}
