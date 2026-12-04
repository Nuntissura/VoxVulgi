//! Check now for the tag kinds (VV-0360-TD-013): the row value of each (kind, subject, field)
//! key of `tag.name`, `tag.state`, `tag.link` and `tag.pos`, read as the startup repair reads
//! them, so the host's journal verify compares the folded journal with the rows. Keys of other
//! kinds are left to the host's own reads; a key whose row does not exist is absent.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use voxvulgi_kernel::{EntryKind, SbError, StorePort};

use crate::repair::{read_fields, FieldKey};

pub const TAG_KINDS: [EntryKind; 4] = [EntryKind::TagName, EntryKind::TagState, EntryKind::TagLink, EntryKind::TagPos];

pub fn row_values(port: &dyn StorePort, keys: &[FieldKey]) -> Result<BTreeMap<FieldKey, Value>, SbError> {
    let wanted: BTreeSet<FieldKey> = keys.iter().filter(|k| TAG_KINDS.contains(&k.0)).cloned().collect();
    let rows = read_fields(port, &wanted)?;
    Ok(rows.into_iter().filter(|(key, _)| wanted.contains(key)).map(|(key, row)| (key, row.value)).collect())
}
