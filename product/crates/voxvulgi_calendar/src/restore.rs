//! Restore's planners of the calendar records (VV-0362-TD-038): import records, events (def,
//! origin, state, confirm) with their subject links (subjects mapped), notes matches, placements
//! (items mapped) and attachments, never overwriting an existing row; a second restore writes
//! nothing. Attachment files are copied before the save by [`restore_attachment_files`] (no file
//! work under the save gate).
//!
//! [`FoldedCalendar`] has the serde shape of `voxvulgi_journal::FoldedCalendar` (this crate cannot
//! name the journal crate): `serde_json::from_value(serde_json::to_value(&journal_fold)?)`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use voxvulgi_annotations::{ItemIdentity, PlanOutcome, SaveContext};
use voxvulgi_kernel::when::{bounds, fixed_offset, When};
use voxvulgi_kernel::{SbError, StorePort};

use crate::attach::attachment_path;
use crate::plans::{empty_event, merge_plans, new_placement, plan_attachment, plan_event_origin, plan_event_parts, plan_import_record, plan_placements, plan_vault_links, EventPart, PlacementWant};
use crate::rows::{attachment_rows, event_rows, import_rows, list_json, placement_key, placement_rows, vault_link_rows, AttachmentRow, EventRow, ImportRow, OriginRow, VaultLinkRow};

/// Folded records per call (one chunk save).
pub const RESTORE_CHUNK: usize = 200;

/// Who defines an event's fields (`def_source`).
const DEFINERS: [&str; 5] = ["operator", "agent", "import", "vault", "restore"];

/// The last value of one journaled field (journal `FoldValue`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FoldedValue {
    pub seq: u64,
    pub rev: u64,
    pub save_id: String,
    pub after: Value,
}

/// An event's four journaled parts.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FoldedEvent {
    pub event_id: String,
    pub def: Option<FoldedValue>,
    pub origin: Option<FoldedValue>,
    pub confirm: Option<FoldedValue>,
    pub state: Option<FoldedValue>,
}

/// The item identity an `event.place` key carries (journal `SourceIdentity`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FoldedItem {
    pub item_id: String,
    pub hash: Option<String>,
    pub service: Option<String>,
    pub media_id: Option<String>,
    pub media_path: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FoldedPlacement {
    pub event_id: String,
    pub identity: FoldedItem,
    #[serde(default)]
    pub value: Option<FoldedValue>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FoldedAttachment {
    pub attachment_id: String,
    pub event_id: String,
    #[serde(default)]
    pub value: Option<FoldedValue>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FoldedImport {
    pub import_id: String,
    #[serde(default)]
    pub value: Option<FoldedValue>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FoldedVaultLink {
    pub vault_id: String,
    #[serde(default)]
    pub value: Option<FoldedValue>,
}

/// The calendar facts of a safety copy, each map sorted by its key (placements by
/// `<event_id>.<item_id>` of the source item id).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FoldedCalendar {
    pub events: BTreeMap<String, FoldedEvent>,
    pub placements: BTreeMap<String, FoldedPlacement>,
    pub attachments: BTreeMap<String, FoldedAttachment>,
    pub imports: BTreeMap<String, FoldedImport>,
    pub vault_links: BTreeMap<String, FoldedVaultLink>,
}

impl FoldedCalendar {
    /// Records in the copy (events, placements, attachments, imports and notes matches).
    pub fn len(&self) -> usize {
        self.events.len() + self.placements.len() + self.attachments.len() + self.imports.len() + self.vault_links.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Chunks of at most [`RESTORE_CHUNK`] records in the restore order: imports, events, notes
    /// matches, placements, attachments (each chunk holds one kind of record).
    pub fn chunks(&self) -> Vec<FoldedCalendar> {
        fn split<T: Clone>(map: &BTreeMap<String, T>, put: fn(&mut FoldedCalendar, String, T)) -> Vec<FoldedCalendar> {
            let entries: Vec<(&String, &T)> = map.iter().collect();
            entries.chunks(RESTORE_CHUNK).map(|chunk| {
                let mut c = FoldedCalendar::default();
                for (k, v) in chunk {
                    put(&mut c, (*k).clone(), (*v).clone());
                }
                c
            }).collect()
        }
        let mut out = split(&self.imports, |c, k, v| { c.imports.insert(k, v); });
        out.extend(split(&self.events, |c, k, v| { c.events.insert(k, v); }));
        out.extend(split(&self.vault_links, |c, k, v| { c.vault_links.insert(k, v); }));
        out.extend(split(&self.placements, |c, k, v| { c.placements.insert(k, v); }));
        out.extend(split(&self.attachments, |c, k, v| { c.attachments.insert(k, v); }));
        out
    }
}

/// How restore found the copy's subjects and items in this profile: source id -> target id (a
/// source id that is absent was not found).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RestoreMaps {
    /// Source subject id -> this profile's subject id (WP-0361's subject map).
    pub subjects: BTreeMap<String, String>,
    /// Source library item id -> this profile's item id (the item ladder's map).
    pub items: BTreeMap<String, String>,
}

/// Written and already present rows of one kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct WrittenExisting {
    pub written: u64,
    pub existing: u64,
}

/// `RestoreReport.calendar`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct CalendarRestoreCounts {
    pub imports: WrittenExisting,
    pub events: WrittenExisting,
    pub subject_links: WrittenExisting,
    pub vault_links: WrittenExisting,
    pub placements: WrittenExisting,
    pub attachments: WrittenExisting,
    pub events_subject_not_found: u64,
    pub placements_item_not_found: u64,
    pub attachments_file_missing: u64,
    pub attachments_copied: u64,
}

impl CalendarRestoreCounts {
    /// Adds another chunk's counts.
    pub fn add(&mut self, other: &CalendarRestoreCounts) {
        for (a, b) in [
            (&mut self.imports, other.imports), (&mut self.events, other.events), (&mut self.subject_links, other.subject_links),
            (&mut self.vault_links, other.vault_links), (&mut self.placements, other.placements), (&mut self.attachments, other.attachments),
        ] {
            a.written += b.written;
            a.existing += b.existing;
        }
        self.events_subject_not_found += other.events_subject_not_found;
        self.placements_item_not_found += other.placements_item_not_found;
        self.attachments_file_missing += other.attachments_file_missing;
        self.attachments_copied += other.attachments_copied;
    }
}

/// Plan the folded records (at most [`RESTORE_CHUNK`]) this profile lacks, never changing an
/// existing row; journal lines as the live paths write them (rev 1). Subjects and items are mapped
/// through `maps`; a link to a subject not found is left out (counted), a placement whose item is
/// not found is not written (counted). Callers pass [`FoldedCalendar::chunks`] in order.
pub fn plan_restore_calendar(port: &dyn StorePort, folded: &FoldedCalendar, maps: &RestoreMaps, ctx: &SaveContext) -> Result<(PlanOutcome, CalendarRestoreCounts), SbError> {
    if folded.len() > RESTORE_CHUNK {
        return Err(SbError::invalid_input(format!("Restore at most {RESTORE_CHUNK} records per chunk.")));
    }
    let mut c = CalendarRestoreCounts::default();
    let mut outcomes = Vec::new();
    let after = |v: &Option<FoldedValue>| v.as_ref().map(|v| v.after.clone()).unwrap_or(Value::Null);
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    // imports
    let have: BTreeSet<String> = import_rows(port, &folded.imports.keys().cloned().collect::<Vec<_>>())?.into_iter().map(|r| r.import_id).collect();
    let mut imports = Vec::new();
    for f in folded.imports.values().filter(|f| f.value.is_some()) {
        if have.contains(&f.import_id) {
            c.imports.existing += 1;
            continue;
        }
        let a = after(&f.value);
        imports.push(ImportRow {
            import_id: f.import_id.clone(), label: text(&a, "label").unwrap_or_default(), task_id: text(&a, "task_id").unwrap_or_default(),
            files_json: voxvulgi_adopt::canonical_json(&a["files"]), subject_id: text(&a, "subject_id").and_then(|s| maps.subjects.get(&s).cloned()),
            counts_json: voxvulgi_adopt::canonical_json(&a["counts"]), state: text(&a, "state").unwrap_or_else(|| "active".into()), rows_without_event_json: "[]".into(),
            runs: a["runs"].as_u64().unwrap_or(1), started_at_ms: a["started_at_ms"].as_i64().unwrap_or(0), finished_at_ms: a["finished_at_ms"].as_i64(),
            rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None,
        });
        c.imports.written += 1;
    }
    outcomes.push(plan_import_record(port, &imports, ctx)?);
    // events with their origin rows and subject links
    let have: BTreeSet<String> = event_rows(port, &folded.events.keys().cloned().collect::<Vec<_>>())?.into_iter().map(|r| r.event_id).collect();
    let (mut events, mut origins) = (Vec::new(), Vec::new());
    for f in folded.events.values() {
        if have.contains(&f.event_id) {
            c.events.existing += 1;
            continue;
        }
        let (def, confirm, state, origin) = (after(&f.def), after(&f.confirm), after(&f.state), after(&f.origin));
        let Ok(start) = serde_json::from_value::<When>(def["when"]["start"].clone()) else { continue };
        let end: Option<When> = serde_json::from_value(def["when"]["end"].clone()).ok();
        let Ok(b) = bounds(&start, end.as_ref()) else { continue };
        let mut subjects = Vec::new();
        for s in def["subject_ids"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            match maps.subjects.get(s) {
                Some(t) => subjects.push(t.clone()),
                None => c.events_subject_not_found += 1,
            }
        }
        subjects.sort();
        let mut row = empty_event();
        row.event_id = f.event_id.clone();
        row.origin = text(&def, "origin").unwrap_or_else(|| "quick".into());
        row.name = text(&def, "name").unwrap_or_default();
        row.names_json = list_json(&def["names"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>());
        row.kind = text(&def, "kind").unwrap_or_else(|| "other".into());
        row.when_json = voxvulgi_adopt::canonical_json(&def["when"]);
        row.precision = start.precision.as_str().into();
        (row.earliest_day, row.latest_day, row.sort_day) = (b.earliest, b.latest, b.earliest);
        // D9: the line's own offset (lines since D9 carry it, also null); older lines: the zone's fixed offset.
        let offset = match def.get("offset_min") {
            Some(v) => v.as_i64().map(|o| o as i32),
            None => text(&def, "zone").as_deref().and_then(fixed_offset),
        };
        let (ms, off) = crate::plans::event_timing(&start, offset, b.earliest);
        (row.start_ms, row.offset_min, row.zone) = (ms, off, text(&def, "zone"));
        (row.venue, row.city) = (text(&def["where"], "venue"), text(&def["where"], "city"));
        row.vault_status = text(&def, "vault_status");
        row.career_phase = text(&def, "career_phase");
        row.published_on = text(&def, "published_on");
        row.evidence_url = text(&def, "evidence_url");
        row.timeline_state = text(&def, "timeline_state");
        row.subjects_json = list_json(&subjects);
        row.confirm_state = if confirm["confirmed"].as_bool().unwrap_or(row.origin == "quick" && row.timeline_state.is_none()) { "confirmed".into() } else { "unconfirmed".into() };
        row.state = text(&state, "state").unwrap_or_else(|| "active".into());
        row.merged_into = text(&state, "merged_into");
        (row.import_id, row.label_basis, row.folded) = (text(&origin, "import_id"), text(&origin, "label_basis"), origin["folded"].as_bool().unwrap_or(false));
        // D9: the basis the line holds, else the origin's; a typed-in event's is the operator's.
        if def.get("label_basis").is_some() {
            row.label_basis = text(&def, "label_basis");
        } else if row.label_basis.is_none() && row.origin == "quick" {
            row.label_basis = Some("operator".into());
        }
        if f.origin.is_some() {
            let raw_json = text(&origin, "raw_json").unwrap_or_else(|| "[]".into());
            let rows = serde_json::from_str::<Vec<Value>>(&raw_json).map_or(0, |v| v.len() as u64);
            origins.push(OriginRow {
                event_id: f.event_id.clone(), origin_key: text(&origin, "origin_key").unwrap_or_default(), import_id: row.import_id.clone(), label_basis: text(&origin, "label_basis"),
                folded: row.folded, raw_json, source_label: text(&origin, "source_label").unwrap_or_default(), rows, truncated: false, rev: 0, field_save: BTreeMap::new(),
                last_op_id: None, last_op_hash: None,
            });
        }
        // D8: the definer the line names (an operator save, the import or the notes), never derived
        // from rev; older lines without one: by origin.
        let by_origin = match row.origin.as_str() { "quick" => "operator", "job" => "import", "vault" => "vault", _ => "restore" };
        let source = text(&def, "def_source").filter(|s| DEFINERS.contains(&s.as_str())).unwrap_or_else(|| by_origin.to_owned());
        events.push((row, source));
        c.events.written += 1;
    }
    for source in DEFINERS {
        let rows: Vec<EventRow> = events.iter().filter(|(_, s)| s == source).map(|(r, _)| r.clone()).collect();
        let outcome = plan_event_parts(port, &rows, &[EventPart::Def, EventPart::Confirm, EventPart::State], source, ctx)?;
        if let PlanOutcome::Planned(p) = &outcome {
            c.subject_links.written += p.params["rows"].as_array().into_iter().flatten().filter(|r| r["table"] == "sb_event_subject").count() as u64;
        }
        outcomes.push(outcome);
    }
    outcomes.push(plan_event_origin(port, &origins, ctx)?);
    // notes matches
    let have: BTreeSet<String> = vault_link_rows(port, &folded.vault_links.keys().cloned().collect::<Vec<_>>())?.into_iter().map(|r| r.vault_id).collect();
    let mut links = Vec::new();
    for f in folded.vault_links.values().filter(|f| f.value.is_some()) {
        if have.contains(&f.vault_id) {
            c.vault_links.existing += 1;
            continue;
        }
        let a = after(&f.value);
        let subject_id = text(&a, "subject_id").and_then(|s| maps.subjects.get(&s).cloned());
        links.push(VaultLinkRow { vault_id: f.vault_id.clone(), subject_id, by: text(&a, "by").unwrap_or_else(|| "operator".into()), rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None });
        c.vault_links.written += 1;
    }
    outcomes.push(plan_vault_links(port, &links, ctx)?);
    // placements, items mapped
    let mut wants = Vec::new();
    let mut keys = Vec::new();
    for f in folded.placements.values().filter(|f| f.value.is_some()) {
        match maps.items.get(&f.identity.item_id) {
            Some(item) => keys.push((placement_key(&f.event_id, item), item.clone(), f)),
            None => c.placements_item_not_found += 1,
        }
    }
    let have: BTreeSet<String> = placement_rows(port, &keys.iter().map(|(k, _, _)| k.clone()).collect::<Vec<_>>())?.into_iter().map(|r| r.key()).collect();
    for (key, item, f) in keys {
        if have.contains(&key) {
            c.placements.existing += 1;
            continue;
        }
        let a = after(&f.value);
        let mut row = new_placement(&f.event_id, &item, &text(&a, "state").unwrap_or_default(), &text(&a, "how").unwrap_or_default(), a["basis_day"].as_u64().unwrap_or(0) as u32);
        row.sources_json = voxvulgi_adopt::canonical_json(&a["sources"]).replace("null", "[]");
        (row.batch_id, row.named) = (text(&a, "batch_id"), a["named"].as_bool().unwrap_or(false));
        let identity = ItemIdentity { item_id: item, media_path: f.identity.media_path.clone(), service: f.identity.service.clone(), media_id: f.identity.media_id.clone(), hash: f.identity.hash.clone(), created_at_ms: 0 };
        wants.push(PlacementWant { row, identity });
        c.placements.written += 1;
    }
    outcomes.push(plan_placements(port, &wants, ctx)?);
    // attachments
    let have: BTreeSet<String> = attachment_rows(port, &folded.attachments.keys().cloned().collect::<Vec<_>>())?.into_iter().map(|r| r.attachment_id).collect();
    let mut attachments = Vec::new();
    for f in folded.attachments.values().filter(|f| f.value.is_some()) {
        if have.contains(&f.attachment_id) {
            c.attachments.existing += 1;
            continue;
        }
        let a = after(&f.value);
        attachments.push(AttachmentRow {
            attachment_id: f.attachment_id.clone(), event_id: f.event_id.clone(), kind: text(&a, "kind").unwrap_or_default(), link: text(&a, "link"), scrape_id: text(&a, "scrape_id"),
            file_type: text(&a, "type"), size: a["size"].as_u64(), state: text(&a, "state").unwrap_or_else(|| "active".into()), added_at_ms: f.value.as_ref().map_or(0, |v| v.seq as i64),
            rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None, actor: None, created_at_ms: 0, updated_at_ms: 0,
        });
        c.attachments.written += 1;
    }
    outcomes.push(plan_attachment(port, &attachments, ctx)?);
    Ok((merge_plans(outcomes, json!({"calendar": c}))?, c))
}

/// Before the save: copies each picture attachment file missing at `<data root>/attachments/<3
/// hex>/<scrape id>.<type>` from `<pictures root>/attachments/` (same layout; link or create_new
/// copy through `voxvulgi_handoff::Placer`, hash checked). Answers (copied, missing).
pub fn restore_attachment_files(data_root: &Path, pictures_root: Option<&Path>, folded: &FoldedCalendar) -> (u64, u64) {
    let (mut copied, mut missing) = (0, 0);
    for f in folded.attachments.values() {
        let Some(a) = f.value.as_ref().map(|v| &v.after) else { continue };
        let (Some(scrape), Some(kind)) = (a.get("scrape_id").and_then(Value::as_str), a.get("type").and_then(Value::as_str)) else { continue };
        let target = attachment_path(data_root, scrape, kind);
        if target.is_file() {
            continue;
        }
        let source = pictures_root.map(|p| attachment_path(p, scrape, kind)).filter(|s| s.is_file());
        let placed = source.and_then(|s| {
            let folder = target.parent()?.to_path_buf();
            std::fs::create_dir_all(&folder).ok()?;
            match voxvulgi_handoff::Placer::new().place(&s, &folder, Some(scrape), true) {
                voxvulgi_handoff::Placed::Placed { scrape_id, .. } if scrape_id == scrape => Some(()),
                _ => None,
            }
        });
        if placed.is_some() { copied += 1 } else { missing += 1 }
    }
    (copied, missing)
}

/// The scrape ids of the copy's picture attachments (for listings).
pub fn attachment_scrape_ids(folded: &FoldedCalendar) -> BTreeSet<String> {
    folded.attachments.values().filter_map(|a| a.value.as_ref()?.after.get("scrape_id")?.as_str().map(str::to_owned)).collect()
}
