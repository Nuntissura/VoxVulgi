//! Calendar records of a safety copy (WP-0362 lead decision restore, VV-0362-TD-038): the
//! journal's calendar fold converted to `voxvulgi_calendar`'s restore input, the in-copy counts of
//! the eight kinds and the write chunks in the decided order (import records, events with their
//! subject links, notes matches, placements, attachments), each planned by
//! `voxvulgi_calendar::restore::plan_restore_calendar` with the copy's subjects and items mapped to
//! this profile's. The planner never changes an existing row, so a second restore writes nothing.
//! Picture files of attachments are copied before the saves (`restore_attachment_files`; no file
//! work under the save gate); a preview only looks for them.
//!
//! Placements come only from this fold: `ItemFolder` also folds `event.place` lines as item values
//! (their keys name the item), so the item path drops those values (`without_placements`, lead
//! decision mt02-stubs (3)); the item stays listed, so its identity maps for its placements.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use voxvulgi_annotations::{PlanOutcome, RestoreTally, SaveContext};
use voxvulgi_calendar::attach::attachment_path;
use voxvulgi_calendar::restore::{plan_restore_calendar, CalendarRestoreCounts, FoldedCalendar, RestoreMaps};
use voxvulgi_calendar::rows::event_rows;
use voxvulgi_journal::ItemFacts;
use voxvulgi_kernel::{EntryKind, SbError, StorePort};

use crate::report::RestoreReport;

/// The journal's calendar fold as `voxvulgi_calendar` takes it (the same serde shape).
pub(crate) fn folded(journal: &voxvulgi_journal::FoldedCalendar) -> Result<FoldedCalendar, SbError> {
    serde_json::to_value(journal).and_then(serde_json::from_value)
        .map_err(|e| SbError::invalid_input(format!("The calendar records of the safety copy cannot be read ({e}).")))
}

/// The item facts without their `event.place` values (placements restore only from the calendar fold).
pub(crate) fn without_placements(mut facts: BTreeMap<String, ItemFacts>) -> BTreeMap<String, ItemFacts> {
    for item in facts.values_mut() {
        item.values.remove(&EntryKind::EventPlace);
    }
    facts
}

/// The in-copy counts of the eight kinds: one per folded value.
pub(crate) fn count_in_copy(folded: &FoldedCalendar, report: &mut RestoreReport) {
    let mut add = |kind: EntryKind, present: bool| report.kind(kind.as_str()).in_copy += u64::from(present);
    for e in folded.events.values() {
        for (kind, part) in [(EntryKind::EventDef, &e.def), (EntryKind::EventOrigin, &e.origin), (EntryKind::EventConfirm, &e.confirm), (EntryKind::EventState, &e.state)] {
            add(kind, part.is_some());
        }
    }
    folded.placements.values().for_each(|p| add(EntryKind::EventPlace, p.value.is_some()));
    folded.attachments.values().for_each(|a| add(EntryKind::EventAttach, a.value.is_some()));
    folded.imports.values().for_each(|i| add(EntryKind::CalendarImport, i.value.is_some()));
    folded.vault_links.values().for_each(|v| add(EntryKind::VaultLink, v.value.is_some()));
}

/// A preview's (would copy, missing) picture attachment files: present at `<data root>/attachments/`,
/// else in `<pictures root>/attachments/` (same layout), else missing; nothing is copied or hashed.
pub(crate) fn files_preview(data_root: &Path, pictures_root: Option<&Path>, folded: &FoldedCalendar) -> (u64, u64) {
    let mut out = (0, 0);
    for after in folded.attachments.values().filter_map(|a| a.value.as_ref()).map(|v| &v.after) {
        let (Some(scrape), Some(file_type)) = (after["scrape_id"].as_str(), after["type"].as_str()) else { continue };
        if attachment_path(data_root, scrape, file_type).is_file() {
            continue;
        }
        if pictures_root.is_some_and(|p| attachment_path(p, scrape, file_type).is_file()) { out.0 += 1 } else { out.1 += 1 }
    }
    out
}

/// One write chunk: at most `RESTORE_CHUNK` records of one kind, and the maps of the run.
pub(crate) struct CalendarChunk<'a> {
    pub folded: FoldedCalendar,
    pub maps: &'a RestoreMaps,
}

/// The write chunks in the restore order (`FoldedCalendar::chunks`).
pub(crate) fn chunks<'a>(folded: &FoldedCalendar, maps: &'a RestoreMaps) -> Vec<CalendarChunk<'a>> {
    folded.chunks().into_iter().map(|folded| CalendarChunk { folded, maps }).collect()
}

/// The second half of `map` (by key), taken out of it.
fn half<T>(map: &mut BTreeMap<String, T>) -> BTreeMap<String, T> {
    let at = map.keys().nth(map.len() / 2).cloned();
    at.map(|key| map.split_off(&key)).unwrap_or_default()
}

impl<'a> CalendarChunk<'a> {
    pub(crate) fn len(&self) -> usize {
        self.folded.len()
    }

    pub(crate) fn split(self) -> (Self, Self) {
        let mut a = self.folded;
        let b = FoldedCalendar {
            events: half(&mut a.events), placements: half(&mut a.placements), attachments: half(&mut a.attachments),
            imports: half(&mut a.imports), vault_links: half(&mut a.vault_links),
        };
        (CalendarChunk { folded: a, maps: self.maps }, CalendarChunk { folded: b, maps: self.maps })
    }

    /// Fresh reads, then the fill-rule planner: (plan, per-kind tally, the chunk's counts, the
    /// kinds of facts not matched). An event's four parts are written with their event and count as
    /// restored or already by whether its `sb_event` row existed before this plan; the other kinds
    /// count per record as the planner counted them.
    pub(crate) fn plan(&self, port: &dyn StorePort, ctx: &SaveContext) -> Result<(PlanOutcome, RestoreTally, CalendarRestoreCounts, Vec<&'static str>), SbError> {
        let ids: Vec<String> = self.folded.events.keys().cloned().collect();
        let existing: BTreeSet<String> = if ids.is_empty() { BTreeSet::new() } else { event_rows(port, &ids)?.into_iter().map(|r| r.event_id).collect() };
        let (plan, counts) = plan_restore_calendar(port, &self.folded, self.maps, ctx)?;
        let mut tally = RestoreTally::default();
        for e in self.folded.events.values() {
            let map = if existing.contains(&e.event_id) { &mut tally.already } else { &mut tally.written };
            for (kind, part) in [(EntryKind::EventDef, &e.def), (EntryKind::EventOrigin, &e.origin), (EntryKind::EventConfirm, &e.confirm), (EntryKind::EventState, &e.state)] {
                if part.is_some() {
                    RestoreTally::count(map, kind);
                }
            }
        }
        for (kind, n) in [
            (EntryKind::CalendarImport, counts.imports), (EntryKind::VaultLink, counts.vault_links),
            (EntryKind::EventPlace, counts.placements), (EntryKind::EventAttach, counts.attachments),
        ] {
            for (map, value) in [(&mut tally.written, n.written), (&mut tally.already, n.existing)] {
                if value > 0 {
                    *map.entry(kind.as_str().to_owned()).or_default() += value;
                }
            }
        }
        let unmatched = vec![EntryKind::EventPlace.as_str(); counts.placements_item_not_found as usize];
        Ok((plan, tally, counts, unmatched))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Map, Value};
    use voxvulgi_calendar::restore::{FoldedEvent, FoldedPlacement};
    use voxvulgi_journal::{ItemFolder, Line};

    fn line(seq: u64, kind: EntryKind, key: &[(&str, &str)], after: Value) -> Line {
        let key: Map<String, Value> = key.iter().map(|(k, v)| ((*k).to_owned(), json!(v))).collect();
        Line {
            v: 1, seq, prev: "0".repeat(64), at_ms: 1, save_id: format!("s{seq}"), op_id: None, actor: "operator".into(), actor_verified: true,
            kind, key, field: kind.field().unwrap().into(), rev: 1, after,
        }
    }

    #[test]
    fn wp0362_item_path_drops_placements() {
        // Lead decision mt02-stubs (3): ItemFolder folds event.place lines as item values; the item
        // path keeps the item facts and the identities, never the placement.
        let (e, h) = ("e".repeat(64), "a".repeat(64));
        let mut folder = ItemFolder::default();
        folder.push(&line(1, EntryKind::ItemHidden, &[("item_id", "lib-0"), ("media_path", "m/lib-0.mkv")], json!(true)));
        let place = json!({"state": "confirmed", "how": "operator", "basis_day": 20241130, "sources": [], "batch_id": null, "named": false});
        folder.push(&line(2, EntryKind::EventPlace, &[("event_id", &e), ("item_id", "lib-0"), ("media_path", "m/lib-0.mkv")], place.clone()));
        folder.push(&line(3, EntryKind::EventPlace, &[("event_id", &e), ("item_id", "lib-9"), ("hash", &h)], place));
        let folded = folder.finish();
        assert!(folded["lib-0"].values.contains_key(&EntryKind::EventPlace), "the fold carries it (MT-02)");
        let facts = without_placements(folded);
        assert_eq!(facts["lib-0"].values.keys().copied().collect::<Vec<_>>(), [EntryKind::ItemHidden]);
        assert!(facts["lib-9"].values.is_empty(), "a placement-only item stays listed, with no item fact");
        assert_eq!(facts["lib-9"].identity.hash.as_deref(), Some(h.as_str()), "its identity maps for the placement");
    }

    #[test]
    fn wp0362_in_copy_counts_and_split() {
        let value = |seq: u64| Some(voxvulgi_calendar::restore::FoldedValue { seq, rev: 1, save_id: format!("s{seq}"), after: json!({}) });
        let mut folded = FoldedCalendar::default();
        for i in 0..5u64 {
            let event_id = format!("{i:064x}");
            let state = if i < 2 { value(i) } else { None };
            folded.events.insert(event_id.clone(), FoldedEvent { event_id: event_id.clone(), def: value(i), origin: value(i), confirm: value(i), state });
            folded.placements.insert(format!("{event_id}.lib-{i}"), FoldedPlacement { event_id, value: value(i), ..FoldedPlacement::default() });
        }
        let summary = voxvulgi_journal::SourceSummary {
            segments: 1, bytes: 0, lines: 0, last_good_seq: 0, head_sha: String::new(), damage: None, torn_tail: false,
            bound_store_id: None, lines_per_kind: BTreeMap::new(), voided: BTreeSet::new(),
        };
        let mut report = RestoreReport::new(false, summary);
        count_in_copy(&folded, &mut report);
        let in_copy = |kind: EntryKind| report.per_kind[kind.as_str()].in_copy;
        assert_eq!((in_copy(EntryKind::EventDef), in_copy(EntryKind::EventState), in_copy(EntryKind::EventPlace), in_copy(EntryKind::VaultLink)), (5, 2, 5, 0));
        let maps = RestoreMaps::default();
        let all = chunks(&folded, &maps);
        assert_eq!(all.iter().map(CalendarChunk::len).collect::<Vec<_>>(), [5, 5], "events, then placements");
        let (a, b) = chunks(&folded, &maps).remove(0).split();
        assert_eq!((a.len(), b.len()), (2, 3));
        assert!(a.folded.events.keys().all(|k| b.folded.events.keys().all(|l| k < l)));
    }
}
