//! The calendar (WP-0362, VV-0362-TD-036): the folded `event.def`, `event.origin`,
//! `event.confirm` and `event.state` lines per event id, `event.place` per `<event_id>.<item_id>`
//! (with the item identity of the key), `event.attach` per attachment id, `calendar.import` per
//! import id and `vault.link` per notes id, for restore and `vv`.
//!
//! As in [`crate::AdoptFolder`]: the last value per record that no void line names, a repair line
//! counting under the kind that owns its field; lines of a kind this build does not know are
//! skipped and counted. The serde shape equals `voxvulgi_calendar::restore::FoldedCalendar`.

use crate::fold::FoldValue;
use crate::item_fold::SourceIdentity;
use crate::line::Line;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use voxvulgi_kernel::{value_kind_for_field, EntryKind};

#[derive(Debug, Clone, Default, Serialize)]
pub struct EventFacts {
    pub event_id: String,
    pub def: Option<FoldValue>,
    pub origin: Option<FoldValue>,
    pub confirm: Option<FoldValue>,
    pub state: Option<FoldValue>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PlacementFacts {
    pub event_id: String,
    pub identity: SourceIdentity,
    pub value: Option<FoldValue>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct AttachmentFacts {
    pub attachment_id: String,
    pub event_id: String,
    pub value: Option<FoldValue>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ImportFacts {
    pub import_id: String,
    pub value: Option<FoldValue>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct VaultLinkFacts {
    pub vault_id: String,
    pub value: Option<FoldValue>,
}

/// The calendar records of a safety copy, each map sorted by its key.
#[derive(Debug, Clone, Default, Serialize)]
pub struct FoldedCalendar {
    pub events: BTreeMap<String, EventFacts>,
    pub placements: BTreeMap<String, PlacementFacts>,
    pub attachments: BTreeMap<String, AttachmentFacts>,
    pub imports: BTreeMap<String, ImportFacts>,
    pub vault_links: BTreeMap<String, VaultLinkFacts>,
}

#[derive(Default)]
pub struct CalendarFolder {
    voided: BTreeSet<u64>,
    events: BTreeMap<String, [Vec<FoldValue>; 4]>,
    placements: BTreeMap<String, (String, SourceIdentity, Vec<FoldValue>)>,
    attachments: BTreeMap<String, (String, Vec<FoldValue>)>,
    imports: BTreeMap<String, Vec<FoldValue>>,
    vault_links: BTreeMap<String, Vec<FoldValue>>,
    unknown: u64,
}

fn key_text(line: &Line, field: &str) -> Option<String> {
    line.key.get(field).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned)
}

impl CalendarFolder {
    /// Take one line (in seq order).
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
        let part = match kind {
            EntryKind::EventDef => 0,
            EntryKind::EventOrigin => 1,
            EntryKind::EventConfirm => 2,
            EntryKind::EventState => 3,
            EntryKind::EventPlace => {
                let (Some(event_id), Some(item_id)) = (key_text(line, "event_id"), key_text(line, "item_id")) else { return };
                let slot = self.placements.entry(format!("{event_id}.{item_id}")).or_insert_with(|| (event_id, SourceIdentity { item_id, ..SourceIdentity::default() }, Vec::new()));
                for (field, target) in [("hash", &mut slot.1.hash), ("service", &mut slot.1.service), ("media_id", &mut slot.1.media_id), ("media_path", &mut slot.1.media_path)] {
                    if let Some(text) = key_text(line, field) {
                        *target = Some(text);
                    }
                }
                slot.2.push(value);
                return;
            }
            EntryKind::EventAttach => {
                let Some(attachment_id) = key_text(line, "attachment_id") else { return };
                let slot = self.attachments.entry(attachment_id).or_default();
                if let Some(event_id) = key_text(line, "event_id") {
                    slot.0 = event_id;
                }
                slot.1.push(value);
                return;
            }
            EntryKind::CalendarImport | EntryKind::VaultLink => {
                let (map, field) = if kind == EntryKind::CalendarImport { (&mut self.imports, "import_id") } else { (&mut self.vault_links, "vault_id") };
                if let Some(id) = key_text(line, field) {
                    map.entry(id).or_default().push(value);
                }
                return;
            }
            _ => return,
        };
        if let Some(event_id) = key_text(line, "event_id") {
            self.events.entry(event_id).or_default()[part].push(value);
        }
    }

    /// Lines of a kind this build does not know, pushed so far (skipped).
    pub fn unknown_kind_lines(&self) -> u64 {
        self.unknown
    }

    /// The records; one left without any value is not listed.
    pub fn finish(self) -> FoldedCalendar {
        let voided = self.voided;
        let last = |history: Vec<FoldValue>| history.into_iter().rev().find(|v| !voided.contains(&v.seq));
        let mut out = FoldedCalendar::default();
        for (event_id, [def, origin, confirm, state]) in self.events {
            let facts = EventFacts { event_id: event_id.clone(), def: last(def), origin: last(origin), confirm: last(confirm), state: last(state) };
            if facts.def.is_some() || facts.origin.is_some() || facts.confirm.is_some() || facts.state.is_some() {
                out.events.insert(event_id, facts);
            }
        }
        for (key, (event_id, identity, history)) in self.placements {
            if let Some(value) = last(history) {
                out.placements.insert(key, PlacementFacts { event_id, identity, value: Some(value) });
            }
        }
        for (attachment_id, (event_id, history)) in self.attachments {
            if let Some(value) = last(history) {
                out.attachments.insert(attachment_id.clone(), AttachmentFacts { attachment_id, event_id, value: Some(value) });
            }
        }
        for (import_id, history) in self.imports {
            if let Some(value) = last(history) {
                out.imports.insert(import_id.clone(), ImportFacts { import_id, value: Some(value) });
            }
        }
        for (vault_id, history) in self.vault_links {
            if let Some(value) = last(history) {
                out.vault_links.insert(vault_id.clone(), VaultLinkFacts { vault_id, value: Some(value) });
            }
        }
        out
    }
}
