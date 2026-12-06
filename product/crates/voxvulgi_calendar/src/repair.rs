//! The startup repair's and Check now's read-back of the eight calendar kinds (VV-0362-TD-037):
//! one entry of `voxvulgi_sourcebook::verify::READERS` (`owns`, `read_repair_rows`). Every
//! journaled field reads back with the value its line carries (`after`), its `field_save` and the
//! row's rev; a key whose row does not exist is absent.

use std::collections::BTreeSet;

use voxvulgi_kernel::{EntryKind, SbError, StorePort};
use voxvulgi_subjects::rows::RepairRows;

use crate::rows::{attachment_rows, event_rows, import_rows, origin_rows, placement_rows, vault_link_rows};

/// True for the eight calendar kinds (any subject).
pub fn owns(kind: EntryKind, _subject: &str) -> bool {
    EntryKind::CALENDAR_KINDS.contains(&kind)
}

/// (kind, subject, field) -> (save, after, rev) of the given keys of the calendar kinds: `sb_event`
/// by event id for `event.def`, `event.confirm` and `event.state`; `sb_event_origin` for
/// `event.origin`; `sb_placement` by `<event_id>.<item_id>` for `event.place`; `sb_attachment` for
/// `event.attach`; `sb_cal_import` for `calendar.import`; `sb_vault_link` by notes id for
/// `vault.link`. Keys of other kinds are ignored.
pub fn read_repair_rows(port: &dyn StorePort, keys: &BTreeSet<(EntryKind, String)>) -> Result<RepairRows, SbError> {
    let pick = |kinds: &[EntryKind]| -> Vec<String> {
        keys.iter().filter(|(k, _)| kinds.contains(k)).map(|(_, s)| s.clone()).collect::<BTreeSet<_>>().into_iter().collect()
    };
    let mut out = RepairRows::new();
    let wanted = |kind: EntryKind, subject: &str| keys.contains(&(kind, subject.to_owned()));
    for row in event_rows(port, &pick(&[EntryKind::EventDef, EntryKind::EventConfirm, EntryKind::EventState]))? {
        for (kind, value) in [(EntryKind::EventDef, row.def_after()), (EntryKind::EventConfirm, row.confirm_after()), (EntryKind::EventState, row.state_after())] {
            if wanted(kind, &row.event_id) {
                let field = kind.field().unwrap_or_default();
                out.insert((kind, row.event_id.clone(), field.to_owned()), (row.field_save.get(field).cloned(), value, row.rev));
            }
        }
    }
    for row in origin_rows(port, &pick(&[EntryKind::EventOrigin]))? {
        out.insert((EntryKind::EventOrigin, row.event_id.clone(), "event_origin".into()), (row.field_save.get("event_origin").cloned(), row.after(), row.rev));
    }
    for row in placement_rows(port, &pick(&[EntryKind::EventPlace]))? {
        out.insert((EntryKind::EventPlace, row.key(), "placement".into()), (row.field_save.get("placement").cloned(), row.after(), row.rev));
    }
    for row in attachment_rows(port, &pick(&[EntryKind::EventAttach]))? {
        out.insert((EntryKind::EventAttach, row.attachment_id.clone(), "attachment".into()), (row.field_save.get("attachment").cloned(), row.after(), row.rev));
    }
    for row in import_rows(port, &pick(&[EntryKind::CalendarImport]))? {
        out.insert((EntryKind::CalendarImport, row.import_id.clone(), "cal_import".into()), (row.field_save.get("cal_import").cloned(), row.after(), row.rev));
    }
    for row in vault_link_rows(port, &pick(&[EntryKind::VaultLink]))? {
        out.insert((EntryKind::VaultLink, row.vault_id.clone(), "vault_link".into()), (row.field_save.get("vault_link").cloned(), row.after(), row.rev));
    }
    Ok(out)
}
