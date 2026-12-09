//! The verify row reader (WP-0363 MT-01 S2, decision split-first), moved as it was from the
//! host's `journal_service.rs`; its one parameter is the store port instead of the host.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{json, Value};
use voxvulgi_kernel::store_ext::{no_params, read_at};
use voxvulgi_kernel::{value_kind_for_field, EntryKind, SbError, StorePort};

#[derive(Deserialize)]
struct ItemRowFull {
    item_id: String,
    hash: Option<String>,
    #[serde(default)]
    hidden_everywhere: bool,
    #[serde(default)]
    removed: bool,
    #[serde(default)]
    field_save: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct NoteRowFull {
    #[serde(default)]
    target_kind: Option<String>,
    target_id: String,
    text: String,
    #[serde(default)]
    field_save: BTreeMap<String, String>,
}

/// `(kind, item, field) -> (value, save_id)` of every Sourcebook row field a save wrote.
pub fn row_fields(port: &dyn StorePort) -> Result<BTreeMap<(EntryKind, String, String), (Value, String)>, SbError> {
    let items: Vec<ItemRowFull> = read_at(port, "SELECT item_id, hash, hidden_everywhere, removed, field_save FROM sb_item;", no_params(), 0)?;
    let notes: Vec<NoteRowFull> = read_at(port, "SELECT target_kind, target_id, text, field_save FROM sb_note;", no_params(), 0)?;
    let mut out = BTreeMap::new();
    for row in items {
        for (field, save) in &row.field_save {
            let value = match field.as_str() {
                "hidden_everywhere" => json!(row.hidden_everywhere),
                "hash" => json!(row.hash),
                "removed" => json!(row.removed),
                _ => continue,
            };
            if let Some(kind) = value_kind_for_field(field) {
                out.insert((kind, row.item_id.clone(), field.clone()), (value, save.clone()));
            }
        }
    }
    for row in notes {
        if let Some(save) = row.field_save.get("text") {
            // A subject note folds under "subject:<subject_id>" (VV-0361-TD-021).
            let subject = if row.target_kind.as_deref() == Some("subject") { format!("subject:{}", row.target_id) } else { row.target_id.clone() };
            out.insert((EntryKind::NoteText, subject, "text".into()), (json!(row.text), save.clone()));
        }
    }
    Ok(out)
}
