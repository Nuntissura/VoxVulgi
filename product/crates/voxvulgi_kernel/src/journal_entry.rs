//! Journal entry drafts (decision journal-format). Annotations build them; the journal encodes them.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum EntryKind {
    #[serde(rename = "note.text")]
    NoteText,
    #[serde(rename = "item.hidden_everywhere")]
    ItemHidden,
    #[serde(rename = "item.hash")]
    ItemHash,
    /// WP-0364: the removal check's mark (field `removed`).
    #[serde(rename = "item.removed")]
    ItemRemoved,
    #[serde(rename = "void")]
    Void,
    #[serde(rename = "repair")]
    Repair,
    #[serde(rename = "checkpoint")]
    Checkpoint,
}

impl EntryKind {
    /// The kinds that carry a field value (repair lines fold under one of these).
    pub const VALUE_KINDS: [EntryKind; 4] = [EntryKind::NoteText, EntryKind::ItemHidden, EntryKind::ItemHash, EntryKind::ItemRemoved];

    pub fn as_str(self) -> &'static str {
        match self {
            EntryKind::NoteText => "note.text",
            EntryKind::ItemHidden => "item.hidden_everywhere",
            EntryKind::ItemHash => "item.hash",
            EntryKind::ItemRemoved => "item.removed",
            EntryKind::Void => "void",
            EntryKind::Repair => "repair",
            EntryKind::Checkpoint => "checkpoint",
        }
    }

    /// The row field a value kind writes (`text`, `hidden_everywhere`, `hash`, `removed`).
    pub fn field(self) -> Option<&'static str> {
        match self {
            EntryKind::NoteText => Some("text"),
            EntryKind::ItemHidden => Some("hidden_everywhere"),
            EntryKind::ItemHash => Some("hash"),
            EntryKind::ItemRemoved => Some("removed"),
            _ => None,
        }
    }
}

/// The value kind that owns `field`; a `repair` line folds under this kind.
pub fn value_kind_for_field(field: &str) -> Option<EntryKind> {
    EntryKind::VALUE_KINDS
        .into_iter()
        .find(|kind| kind.field() == Some(field))
}

#[derive(Debug, Clone, Serialize)]
pub struct EntryDraft {
    pub kind: EntryKind,
    pub key: serde_json::Map<String, serde_json::Value>,
    pub field: String,
    pub rev: u64,
    pub after: serde_json::Value,
    pub save_id: String,
    pub op_id: Option<String>,
    pub actor: String,
    pub actor_verified: bool,
    pub at_ms: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0359_entry_kind_wire_names_and_fields() {
        for kind in [EntryKind::NoteText, EntryKind::ItemHidden, EntryKind::ItemHash, EntryKind::Void, EntryKind::Repair, EntryKind::Checkpoint] {
            let wire = serde_json::to_value(kind).unwrap();
            assert_eq!(wire, serde_json::json!(kind.as_str()));
            assert_eq!(serde_json::from_value::<EntryKind>(wire).unwrap(), kind);
        }
        assert_eq!(value_kind_for_field("text"), Some(EntryKind::NoteText));
        assert_eq!(value_kind_for_field("hidden_everywhere"), Some(EntryKind::ItemHidden));
        assert_eq!(value_kind_for_field("hash"), Some(EntryKind::ItemHash));
        assert_eq!(value_kind_for_field(""), None);
    }

    #[test]
    fn wp0364_item_removed_wire_name_and_field() {
        let kind = EntryKind::ItemRemoved;
        assert_eq!(kind.as_str(), "item.removed");
        assert_eq!(serde_json::to_value(kind).unwrap(), serde_json::json!("item.removed"));
        assert_eq!(serde_json::from_value::<EntryKind>(serde_json::json!("item.removed")).unwrap(), kind);
        assert_eq!(kind.field(), Some("removed"));
        assert_eq!(value_kind_for_field("removed"), Some(EntryKind::ItemRemoved));
        assert_eq!(EntryKind::VALUE_KINDS.len(), 4, "no other kind is added");
        for kind in [EntryKind::Void, EntryKind::Repair, EntryKind::Checkpoint] {
            assert_eq!(kind.field(), None);
        }
        // the existing wire names are unchanged
        let names: Vec<&str> = [EntryKind::NoteText, EntryKind::ItemHidden, EntryKind::ItemHash, EntryKind::Void, EntryKind::Repair, EntryKind::Checkpoint]
            .iter()
            .map(|k| k.as_str())
            .collect();
        assert_eq!(names, ["note.text", "item.hidden_everywhere", "item.hash", "void", "repair", "checkpoint"]);
    }
}
