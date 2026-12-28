//! Check now for the tag kinds (VV-0360-TD-013) and the kinds of the `READERS` table (WP-0361
//! VV-0361-TD-025: the eight subject kinds and subject notes; WP-0365 VV-0365-TD-028: capture.def
//! and batch.def): the row value of each (kind, subject, field) key, read as the startup repair
//! reads it, so the host's journal verify compares the folded journal with the rows. Keys of other
//! kinds are left to the host's own reads; a key whose row does not exist is absent.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use voxvulgi_kernel::{EntryKind, SbError, StorePort};

use crate::repair::{read_fields, FieldKey};

pub const TAG_KINDS: [EntryKind; 4] = [EntryKind::TagName, EntryKind::TagState, EntryKind::TagLink, EntryKind::TagPos];
/// The (kinds, reader) table of the kinds whose rows another crate reads (WP-0365 decision repair): whether a (kind, subject) is the entry's, and its reader.
/// WP-0362 (VV-0362-TD-037): the eight calendar kinds, so none falls to `repair::read_fields`' item-field reads.
pub const READERS: [(fn(EntryKind, &str) -> bool, fn(&dyn StorePort, &BTreeSet<(EntryKind, String)>) -> Result<voxvulgi_subjects::rows::RepairRows, SbError>); 4] = [
    (|k, s| EntryKind::SUBJECT_KINDS.contains(&k) || (k == EntryKind::NoteText && s.starts_with("subject:")), |p, keys| voxvulgi_subjects::rows::read_repair_rows(p, &keys.iter().cloned().collect::<Vec<_>>())),
    (|k, _| matches!(k, EntryKind::CaptureDef | EntryKind::BatchDef), voxvulgi_adopt::rows::read_repair_rows),
    (voxvulgi_calendar::repair::owns, voxvulgi_calendar::repair::read_repair_rows),
    (|kind, _| kind == EntryKind::FaceReview, crate::face_review::read_repair_rows),
];

/// Whether `row_values` answers a key: the tag kinds and the kinds of every `READERS` entry.
pub fn covers(key: &FieldKey) -> bool {
    TAG_KINDS.contains(&key.0) || READERS.iter().any(|(owns, _)| owns(key.0, &key.1))
}

pub fn row_values(port: &dyn StorePort, keys: &[FieldKey]) -> Result<BTreeMap<FieldKey, Value>, SbError> {
    let wanted: BTreeSet<FieldKey> = keys.iter().filter(|k| covers(k)).cloned().collect();
    let rows = read_fields(port, &wanted)?;
    Ok(rows.into_iter().filter(|(key, _)| wanted.contains(key)).map(|(key, row)| (key, row.value)).collect())
}
