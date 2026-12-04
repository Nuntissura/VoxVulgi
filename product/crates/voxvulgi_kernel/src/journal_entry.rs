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
    /// WP-0360: a tag's or album's display name (field `tag_name`, key `{tag_id, tag_kind}`).
    #[serde(rename = "tag.name")]
    TagName,
    /// WP-0360: a tag's state, `active`, `deleted` or `merged:<tag_id>` (field `tag_state`).
    #[serde(rename = "tag.state")]
    TagState,
    /// WP-0360: an item linked to a tag or album (field `linked`, key the item identity plus
    /// `tag_id` and `tag_kind`).
    #[serde(rename = "tag.link")]
    TagLink,
    /// WP-0360: an album member's order key or null (field `tag_pos`, the key of `tag.link`).
    #[serde(rename = "tag.pos")]
    TagPos,
    #[serde(rename = "void")]
    Void,
    #[serde(rename = "repair")]
    Repair,
    #[serde(rename = "checkpoint")]
    Checkpoint,
}

impl EntryKind {
    /// The kinds that carry a field value (repair lines fold under one of these).
    pub const VALUE_KINDS: [EntryKind; 8] = [
        EntryKind::NoteText,
        EntryKind::ItemHidden,
        EntryKind::ItemHash,
        EntryKind::ItemRemoved,
        EntryKind::TagName,
        EntryKind::TagState,
        EntryKind::TagLink,
        EntryKind::TagPos,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            EntryKind::NoteText => "note.text",
            EntryKind::ItemHidden => "item.hidden_everywhere",
            EntryKind::ItemHash => "item.hash",
            EntryKind::ItemRemoved => "item.removed",
            EntryKind::TagName => "tag.name",
            EntryKind::TagState => "tag.state",
            EntryKind::TagLink => "tag.link",
            EntryKind::TagPos => "tag.pos",
            EntryKind::Void => "void",
            EntryKind::Repair => "repair",
            EntryKind::Checkpoint => "checkpoint",
        }
    }

    /// The row field a value kind writes (`text`, `hidden_everywhere`, `hash`, `removed`,
    /// `tag_name`, `tag_state`, `linked`, `tag_pos`). Field names are unique across kinds.
    pub fn field(self) -> Option<&'static str> {
        match self {
            EntryKind::NoteText => Some("text"),
            EntryKind::ItemHidden => Some("hidden_everywhere"),
            EntryKind::ItemHash => Some("hash"),
            EntryKind::ItemRemoved => Some("removed"),
            EntryKind::TagName => Some("tag_name"),
            EntryKind::TagState => Some("tag_state"),
            EntryKind::TagLink => Some("linked"),
            EntryKind::TagPos => Some("tag_pos"),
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

/// The fold subject of a value line (VV-0360-TD-011): the library item id for the item kinds and
/// notes, the tag id for `tag.name` and `tag.state`, `<tag_id>.<item_id>` for `tag.link` and
/// `tag.pos`; None for void and checkpoint lines, for repair lines (callers resolve the kind with
/// [`value_kind_for_field`] first) and when the key lacks the id.
pub fn subject_of(kind: EntryKind, key: &serde_json::Map<String, serde_json::Value>) -> Option<String> {
    let text = |field: &str| key.get(field).and_then(serde_json::Value::as_str).map(str::to_owned);
    match kind {
        EntryKind::NoteText | EntryKind::ItemHidden | EntryKind::ItemHash | EntryKind::ItemRemoved => text("item_id"),
        EntryKind::TagName | EntryKind::TagState => text("tag_id"),
        EntryKind::TagLink | EntryKind::TagPos => Some(format!("{}.{}", text("tag_id")?, text("item_id")?)),
        EntryKind::Void | EntryKind::Repair | EntryKind::Checkpoint => None,
    }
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
        // WP-0360 (decision earlier-tests): VALUE_KINDS length 4 to 8 (the four tag kinds)
        assert_eq!(EntryKind::VALUE_KINDS.len(), 8, "no other kind is added");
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

    #[test]
    fn wp0360_tag_kinds_wire_names_and_unique_fields() {
        let tags = [
            (EntryKind::TagName, "tag.name", "tag_name"),
            (EntryKind::TagState, "tag.state", "tag_state"),
            (EntryKind::TagLink, "tag.link", "linked"),
            (EntryKind::TagPos, "tag.pos", "tag_pos"),
        ];
        for (kind, wire, field) in tags {
            assert_eq!(kind.as_str(), wire);
            assert_eq!(serde_json::to_value(kind).unwrap(), serde_json::json!(wire));
            assert_eq!(serde_json::from_value::<EntryKind>(serde_json::json!(wire)).unwrap(), kind);
            assert_eq!(kind.field(), Some(field));
            assert_eq!(value_kind_for_field(field), Some(kind));
        }
        // VALUE_KINDS: the WP-0359 and WP-0364 kinds first, in their order, then the four tag kinds
        assert_eq!(
            EntryKind::VALUE_KINDS.map(EntryKind::as_str),
            ["note.text", "item.hidden_everywhere", "item.hash", "item.removed", "tag.name", "tag.state", "tag.link", "tag.pos"]
        );
        // field names are unique across value kinds, so value_kind_for_field stays a function
        let fields: std::collections::BTreeSet<&str> = EntryKind::VALUE_KINDS.iter().filter_map(|k| k.field()).collect();
        assert_eq!(fields.len(), EntryKind::VALUE_KINDS.len());
        for kind in EntryKind::VALUE_KINDS {
            assert_eq!(value_kind_for_field(kind.field().unwrap()), Some(kind));
        }
        // the existing wire names and fields are unchanged
        for (kind, wire, field) in [
            (EntryKind::NoteText, "note.text", "text"),
            (EntryKind::ItemHidden, "item.hidden_everywhere", "hidden_everywhere"),
            (EntryKind::ItemHash, "item.hash", "hash"),
            (EntryKind::ItemRemoved, "item.removed", "removed"),
        ] {
            assert_eq!((kind.as_str(), kind.field()), (wire, Some(field)));
        }
        // an unknown wire name is refused (the line decoder relies on it)
        assert!(serde_json::from_value::<EntryKind>(serde_json::json!("tag.colour")).is_err());
    }

    #[test]
    fn wp0360_subject_of_table() {
        let key = |pairs: &[(&str, serde_json::Value)]| -> serde_json::Map<String, serde_json::Value> {
            pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
        };
        let tag = "7a4f2c1e-9b3d-4e5f-8a6b-0c1d2e3f4a5b";
        let item_key = key(&[
            ("item_id", serde_json::json!("item1")),
            ("media_path", serde_json::Value::Null),
            ("service", serde_json::json!("instagram")),
            ("media_id", serde_json::json!("m1")),
            ("hash", serde_json::Value::Null),
        ]);
        let mut link_key = item_key.clone();
        link_key.insert("tag_id".into(), serde_json::json!(tag));
        link_key.insert("tag_kind".into(), serde_json::json!("album"));
        let def_key = key(&[("tag_id", serde_json::json!(tag)), ("tag_kind", serde_json::json!("tag"))]);
        let void_key = key(&[("of_seq", serde_json::json!(4))]);
        let rows: Vec<(EntryKind, &serde_json::Map<String, serde_json::Value>, Option<String>)> = vec![
            (EntryKind::NoteText, &item_key, Some("item1".into())),
            (EntryKind::ItemHidden, &item_key, Some("item1".into())),
            (EntryKind::ItemHash, &item_key, Some("item1".into())),
            (EntryKind::ItemRemoved, &item_key, Some("item1".into())),
            (EntryKind::TagName, &def_key, Some(tag.into())),
            (EntryKind::TagState, &def_key, Some(tag.into())),
            (EntryKind::TagLink, &link_key, Some(format!("{tag}.item1"))),
            (EntryKind::TagPos, &link_key, Some(format!("{tag}.item1"))),
            // a link line's item id is still its item kinds' subject
            (EntryKind::NoteText, &link_key, Some("item1".into())),
            // missing ids
            (EntryKind::TagName, &item_key, None),
            (EntryKind::TagLink, &item_key, None),
            (EntryKind::TagLink, &def_key, None),
            (EntryKind::NoteText, &def_key, None),
            // lines that carry no value subject
            (EntryKind::Void, &void_key, None),
            (EntryKind::Checkpoint, &item_key, None),
            (EntryKind::Repair, &item_key, None),
        ];
        for (kind, k, want) in rows {
            assert_eq!(subject_of(kind, k), want, "{kind:?} {k:?}");
        }
        // two tags on one item are two subjects
        let mut other = link_key.clone();
        other.insert("tag_id".into(), serde_json::json!("0f1e2d3c-4b5a-4968-8776-655443322110"));
        assert_ne!(subject_of(EntryKind::TagLink, &other), subject_of(EntryKind::TagLink, &link_key));
        // a repair line resolves its kind by field first
        let kind = value_kind_for_field("linked").unwrap();
        assert_eq!(subject_of(kind, &link_key), Some(format!("{tag}.item1")));
    }
}
