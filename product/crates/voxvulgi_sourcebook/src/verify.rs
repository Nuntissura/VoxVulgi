//! Check now for the tag kinds (VV-0360-TD-013) and, from WP-0361 (VV-0361-TD-025), the eight
//! subject kinds and subject notes: the row value of each (kind, subject, field) key, read as the
//! startup repair reads it, so the host's journal verify compares the folded journal with the
//! rows. Keys of other kinds are left to the host's own reads; a key whose row does not exist is
//! absent.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use voxvulgi_kernel::{EntryKind, SbError, StorePort};

use crate::repair::{read_fields, FieldKey};

pub const TAG_KINDS: [EntryKind; 4] = [EntryKind::TagName, EntryKind::TagState, EntryKind::TagLink, EntryKind::TagPos];
/// WP-0361: the subject, member, source, source-link and book kinds.
pub const SUBJECT_KINDS: [EntryKind; 8] = EntryKind::SUBJECT_KINDS;

/// Whether `row_values` answers a key: the tag and subject kinds and subject notes.
pub fn covers(key: &FieldKey) -> bool {
    TAG_KINDS.contains(&key.0) || SUBJECT_KINDS.contains(&key.0) || (key.0 == EntryKind::NoteText && key.1.starts_with("subject:"))
}

pub fn row_values(port: &dyn StorePort, keys: &[FieldKey]) -> Result<BTreeMap<FieldKey, Value>, SbError> {
    let wanted: BTreeSet<FieldKey> = keys.iter().filter(|k| covers(k)).cloned().collect();
    let rows = read_fields(port, &wanted)?;
    Ok(rows.into_iter().filter(|(key, _)| wanted.contains(key)).map(|(key, row)| (key, row.value)).collect())
}
