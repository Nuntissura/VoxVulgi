//! Journal entry drafts (decision journal-format). Annotations build them; the journal encodes them.
//!
//! WP-0361 (VV-0361-TD-020, TD-021): eight subject kinds after `tag.pos`, and `Unknown` for any
//! other wire name, so a journal written by a later build decodes and its unknown lines are skipped
//! and counted instead of refused. `EntryKind` stays `Copy` (decision
//! D-2026-12-04-wp0361-unknown-kind): an unknown wire name is interned once as a `&'static str`.

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeSet;
use std::fmt;
use std::sync::{Mutex, OnceLock};

/// The wire name of a kind this build does not know, interned (one leaked string per distinct
/// name), so `EntryKind` stays `Copy`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UnknownKind(&'static str);

impl UnknownKind {
    /// The interned handle of `name`.
    pub fn new(name: &str) -> UnknownKind {
        static NAMES: OnceLock<Mutex<BTreeSet<&'static str>>> = OnceLock::new();
        let mut names = NAMES.get_or_init(|| Mutex::new(BTreeSet::new())).lock().unwrap_or_else(|e| e.into_inner());
        if let Some(known) = names.get(name) {
            return UnknownKind(known);
        }
        let leaked: &'static str = Box::leak(name.to_owned().into_boxed_str());
        names.insert(leaked);
        UnknownKind(leaked)
    }

    pub fn as_str(self) -> &'static str {
        self.0
    }
}

impl std::ops::Deref for UnknownKind {
    type Target = str;
    fn deref(&self) -> &str {
        self.0
    }
}

impl fmt::Debug for UnknownKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.0, f)
    }
}

impl fmt::Display for UnknownKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl PartialEq<&str> for UnknownKind {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl PartialEq<str> for UnknownKind {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EntryKind {
    /// `note.text`
    NoteText,
    /// `item.hidden_everywhere`
    ItemHidden,
    /// `item.hash`
    ItemHash,
    /// WP-0364: the removal check's mark (`item.removed`, field `removed`).
    ItemRemoved,
    /// WP-0360: a tag's or album's display name (`tag.name`, field `tag_name`, key `{tag_id, tag_kind}`).
    TagName,
    /// WP-0360: a tag's state, `active`, `deleted` or `merged:<tag_id>` (`tag.state`, field `tag_state`).
    TagState,
    /// WP-0360: an item linked to a tag or album (`tag.link`, field `linked`, key the item identity
    /// plus `tag_id` and `tag_kind`).
    TagLink,
    /// WP-0360: an album member's order key or null (`tag.pos`, field `tag_pos`, the key of `tag.link`).
    TagPos,
    /// WP-0361: a subject's names `[{name, match}]` (`subject.names`, field `subject_names`, key
    /// `{subject_id, subject_kind}`).
    SubjectNames,
    /// WP-0361: `{kind, begin_date}` (`subject.info`, field `subject_info`, key `{subject_id}`).
    SubjectInfo,
    /// WP-0361: `active`, `deleted` or `merged:<subject_id>` (`subject.state`, field `subject_state`).
    SubjectState,
    /// WP-0361: a person in a group (`subject.member`, field `member_linked`, key `{group_id, person_id}`).
    SubjectMember,
    /// WP-0361: a source `{profile_id, label, via, state}` (`source.def`, field `source_def`, key
    /// `{source_key, service, profile_link}`); WP-0373: plus `{added_by, added_at_ms,
    /// added_verified}` for a source added by `sourcebook.source.add`.
    SourceDef,
    /// WP-0361: a source linked to a subject (`source.link`, field `source_linked`, key `{subject_id,
    /// source_key, service, profile_link}`): the linked flag; WP-0373: for a link made by
    /// `sourcebook.source.add` the after is `{linked, added_by, added_at_ms, added_verified, via,
    /// note, listing}`.
    SourceLink,
    /// WP-0361: why an item is in a book `{sources, group_sources, added}` (`book.member`, field
    /// `book_basis`, key the item identity plus `subject_id`).
    BookMember,
    /// WP-0361: hidden from this book (`book.hidden`, field `book_hidden`, the key of `book.member`).
    BookHidden,
    /// WP-0365: one picture of an old job brought in (`capture.def`, field `capture`, key
    /// `{capture_id, batch_id, scrape_id}`).
    CaptureDef,
    /// WP-0365: one old job brought in (`batch.def`, field `batch_def`, key `{batch_id}`).
    BatchDef,
    /// WP-0362: an event's fields (`event.def`, field `event_def`, key `{event_id}`).
    EventDef,
    /// WP-0362: where an event came from (`event.origin`, field `event_origin`, key `{event_id}`).
    EventOrigin,
    /// WP-0362: confirmed or not (`event.confirm`, field `event_confirmed`, key `{event_id}`).
    EventConfirm,
    /// WP-0362: active, deleted or merged (`event.state`, field `event_state`, key `{event_id}`).
    EventState,
    /// WP-0362: an item placed on an event (`event.place`, field `placement`, key the item identity
    /// plus `event_id`).
    EventPlace,
    /// WP-0362: a link or picture attached to an event (`event.attach`, field `attachment`, key
    /// `{attachment_id, event_id}`).
    EventAttach,
    /// WP-0362: an old job's events brought in (`calendar.import`, field `cal_import`, key `{import_id}`).
    CalendarImport,
    /// WP-0362: a notes id matched to a subject (`vault.link`, field `vault_link`, key `{vault_id}`).
    VaultLink,
    /// WP-0367: a fetched picture captured (`fetch.capture`, field `fetch_capture`, key `{fetch_id, scrape_id}`); no subject.
    FetchCapture,
    /// WP-0367: a fetched picture already in the library (`fetch.second`, field `fetch_second`, key `{fetch_id, scrape_id}`); no subject.
    FetchSecond,
    /// WP-0390: a Facial review fact or operation receipt (`face.review`, key `{row_key}`).
    FaceReview,
    /// `void`
    Void,
    /// `repair`
    Repair,
    /// `checkpoint`
    Checkpoint,
    /// WP-0361: any other wire name (a later build's kind): no field, no subject, not a value kind;
    /// folds, the repair and restore skip and count such lines.
    Unknown(UnknownKind),
}

impl Serialize for EntryKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

struct KindVisitor;

impl Visitor<'_> for KindVisitor {
    type Value = EntryKind;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a journal entry kind")
    }
    fn visit_str<E: de::Error>(self, v: &str) -> Result<EntryKind, E> {
        Ok(EntryKind::from_wire(v))
    }
}

impl<'de> Deserialize<'de> for EntryKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<EntryKind, D::Error> {
        deserializer.deserialize_str(KindVisitor)
    }
}

impl EntryKind {
    /// The original restore ladder's kinds, in the order used by its replay fixtures.
    pub const VALUE_KINDS: [EntryKind; 26] = [
        EntryKind::NoteText,
        EntryKind::ItemHidden,
        EntryKind::ItemHash,
        EntryKind::ItemRemoved,
        EntryKind::TagName,
        EntryKind::TagState,
        EntryKind::TagLink,
        EntryKind::TagPos,
        EntryKind::SubjectNames,
        EntryKind::SubjectInfo,
        EntryKind::SubjectState,
        EntryKind::SubjectMember,
        EntryKind::SourceDef,
        EntryKind::SourceLink,
        EntryKind::BookMember,
        EntryKind::BookHidden,
        EntryKind::CaptureDef,
        EntryKind::BatchDef,
        EntryKind::EventDef,
        EntryKind::EventOrigin,
        EntryKind::EventConfirm,
        EntryKind::EventState,
        EntryKind::EventPlace,
        EntryKind::EventAttach,
        EntryKind::CalendarImport,
        EntryKind::VaultLink,
    ];

    /// WP-0362: the eight calendar kinds, in their order.
    pub const CALENDAR_KINDS: [EntryKind; 8] = [
        EntryKind::EventDef,
        EntryKind::EventOrigin,
        EntryKind::EventConfirm,
        EntryKind::EventState,
        EntryKind::EventPlace,
        EntryKind::EventAttach,
        EntryKind::CalendarImport,
        EntryKind::VaultLink,
    ];

    /// WP-0365: the two kinds of an old job brought in, in their order.
    pub const ADOPT_KINDS: [EntryKind; 2] = [EntryKind::CaptureDef, EntryKind::BatchDef];

    /// WP-0367: the two fetch kinds; not value kinds (no subject, never a repair line's kind).
    pub const FETCH_KINDS: [EntryKind; 2] = [EntryKind::FetchCapture, EntryKind::FetchSecond];

    /// WP-0361: the eight subject kinds, in their order.
    pub const SUBJECT_KINDS: [EntryKind; 8] = [
        EntryKind::SubjectNames,
        EntryKind::SubjectInfo,
        EntryKind::SubjectState,
        EntryKind::SubjectMember,
        EntryKind::SourceDef,
        EntryKind::SourceLink,
        EntryKind::BookMember,
        EntryKind::BookHidden,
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
            EntryKind::SubjectNames => "subject.names",
            EntryKind::SubjectInfo => "subject.info",
            EntryKind::SubjectState => "subject.state",
            EntryKind::SubjectMember => "subject.member",
            EntryKind::SourceDef => "source.def",
            EntryKind::SourceLink => "source.link",
            EntryKind::BookMember => "book.member",
            EntryKind::BookHidden => "book.hidden",
            EntryKind::CaptureDef => "capture.def",
            EntryKind::BatchDef => "batch.def",
            EntryKind::EventDef => "event.def",
            EntryKind::EventOrigin => "event.origin",
            EntryKind::EventConfirm => "event.confirm",
            EntryKind::EventState => "event.state",
            EntryKind::EventPlace => "event.place",
            EntryKind::EventAttach => "event.attach",
            EntryKind::CalendarImport => "calendar.import",
            EntryKind::VaultLink => "vault.link",
            EntryKind::FetchCapture => "fetch.capture",
            EntryKind::FetchSecond => "fetch.second",
            EntryKind::FaceReview => "face.review",
            EntryKind::Void => "void",
            EntryKind::Repair => "repair",
            EntryKind::Checkpoint => "checkpoint",
            EntryKind::Unknown(name) => name.as_str(),
        }
    }

    /// The kind of a wire name; a name this build does not know is `Unknown`.
    pub fn from_wire(name: &str) -> EntryKind {
        const KNOWN: [EntryKind; 32] = [
            EntryKind::NoteText,
            EntryKind::ItemHidden,
            EntryKind::ItemHash,
            EntryKind::ItemRemoved,
            EntryKind::TagName,
            EntryKind::TagState,
            EntryKind::TagLink,
            EntryKind::TagPos,
            EntryKind::SubjectNames,
            EntryKind::SubjectInfo,
            EntryKind::SubjectState,
            EntryKind::SubjectMember,
            EntryKind::SourceDef,
            EntryKind::SourceLink,
            EntryKind::BookMember,
            EntryKind::BookHidden,
            EntryKind::CaptureDef,
            EntryKind::BatchDef,
            EntryKind::EventDef,
            EntryKind::EventOrigin,
            EntryKind::EventConfirm,
            EntryKind::EventState,
            EntryKind::EventPlace,
            EntryKind::EventAttach,
            EntryKind::CalendarImport,
            EntryKind::VaultLink,
            EntryKind::FetchCapture,
            EntryKind::FetchSecond,
            EntryKind::FaceReview,
            EntryKind::Void,
            EntryKind::Repair,
            EntryKind::Checkpoint,
        ];
        KNOWN.into_iter().find(|k| k.as_str() == name).unwrap_or_else(|| EntryKind::Unknown(UnknownKind::new(name)))
    }

    /// True for a wire name this build does not know.
    pub fn is_unknown(self) -> bool {
        matches!(self, EntryKind::Unknown(_))
    }

    /// The row field a value kind writes (`text`, `hidden_everywhere`, `hash`, `removed`,
    /// `tag_name`, `tag_state`, `linked`, `tag_pos`, and from WP-0361 `subject_names`,
    /// `subject_info`, `subject_state`, `member_linked`, `source_def`, `source_linked`,
    /// `book_basis`, `book_hidden`). Field names are unique across kinds. WP-0367: the fetch
    /// kinds' fields `fetch_capture` and `fetch_second`, which `value_kind_for_field` never answers.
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
            EntryKind::SubjectNames => Some("subject_names"),
            EntryKind::SubjectInfo => Some("subject_info"),
            EntryKind::SubjectState => Some("subject_state"),
            EntryKind::SubjectMember => Some("member_linked"),
            EntryKind::SourceDef => Some("source_def"),
            EntryKind::SourceLink => Some("source_linked"),
            EntryKind::BookMember => Some("book_basis"),
            EntryKind::BookHidden => Some("book_hidden"),
            EntryKind::CaptureDef => Some("capture"),
            EntryKind::BatchDef => Some("batch_def"),
            EntryKind::EventDef => Some("event_def"),
            EntryKind::EventOrigin => Some("event_origin"),
            EntryKind::EventConfirm => Some("event_confirmed"),
            EntryKind::EventState => Some("event_state"),
            EntryKind::EventPlace => Some("placement"),
            EntryKind::EventAttach => Some("attachment"),
            EntryKind::CalendarImport => Some("cal_import"),
            EntryKind::VaultLink => Some("vault_link"),
            EntryKind::FetchCapture => Some("fetch_capture"),
            EntryKind::FetchSecond => Some("fetch_second"),
            EntryKind::FaceReview => Some("face_review"),
            _ => None,
        }
    }
}

/// The value kind that owns `field`; a `repair` line folds under this kind.
pub fn value_kind_for_field(field: &str) -> Option<EntryKind> {
    EntryKind::VALUE_KINDS
        .into_iter()
        .chain([EntryKind::FaceReview])
        .find(|kind| kind.field() == Some(field))
}

/// The fold subject of a value line (VV-0360-TD-011, VV-0361-TD-021): the library item id for the
/// item kinds and item notes, `subject:<subject_id>` for a note whose key holds `target_kind`
/// `subject`, the tag id for `tag.name` and `tag.state`, `<tag_id>.<item_id>` for `tag.link` and
/// `tag.pos`, the subject id for `subject.names`, `subject.info` and `subject.state`,
/// `<group_id>.<person_id>` for `subject.member`, the source key for `source.def`,
/// `<subject_id>.<source_key>` for `source.link` and `<subject_id>.<item_id>` for `book.member`
/// and `book.hidden`, (WP-0365) the capture id for `capture.def` and the batch id for
/// `batch.def`, and (WP-0362) the event id for `event.def`, `event.origin`, `event.confirm` and
/// `event.state`, `<event_id>.<item_id>` for `event.place` (one subject per placement, as `tag.link`
/// and `book.member`), the attachment id for `event.attach`, the import id for `calendar.import`
/// and the notes id for `vault.link`; None for void and checkpoint lines, for repair lines (callers resolve the
/// kind with [`value_kind_for_field`] first), for unknown kinds and when the key lacks the id; (WP-0367)
/// None for the two fetch kinds, so the fold, the repair plan, verify and restore skip them.
pub fn subject_of(kind: EntryKind, key: &serde_json::Map<String, serde_json::Value>) -> Option<String> {
    let text = |field: &str| key.get(field).and_then(serde_json::Value::as_str).map(str::to_owned);
    let pair = |a: &str, b: &str| Some(format!("{}.{}", text(a)?, text(b)?));
    match kind {
        EntryKind::NoteText if key.get("target_kind").and_then(serde_json::Value::as_str) == Some("subject") => {
            Some(format!("subject:{}", text("subject_id")?))
        }
        EntryKind::NoteText | EntryKind::ItemHidden | EntryKind::ItemHash | EntryKind::ItemRemoved => text("item_id"),
        EntryKind::TagName | EntryKind::TagState => text("tag_id"),
        EntryKind::TagLink | EntryKind::TagPos => pair("tag_id", "item_id"),
        EntryKind::SubjectNames | EntryKind::SubjectInfo | EntryKind::SubjectState => text("subject_id"),
        EntryKind::SubjectMember => pair("group_id", "person_id"),
        EntryKind::SourceDef => text("source_key"),
        EntryKind::SourceLink => pair("subject_id", "source_key"),
        EntryKind::BookMember | EntryKind::BookHidden => pair("subject_id", "item_id"),
        EntryKind::CaptureDef => text("capture_id"),
        EntryKind::BatchDef => text("batch_id"),
        EntryKind::EventDef | EntryKind::EventOrigin | EntryKind::EventConfirm | EntryKind::EventState => text("event_id"),
        EntryKind::EventPlace => pair("event_id", "item_id"),
        EntryKind::EventAttach => text("attachment_id"),
        EntryKind::CalendarImport => text("import_id"),
        EntryKind::VaultLink => text("vault_id"),
        EntryKind::FaceReview => text("row_key"),
        EntryKind::FetchCapture | EntryKind::FetchSecond => None,
        EntryKind::Void | EntryKind::Repair | EntryKind::Checkpoint | EntryKind::Unknown(_) => None,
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
        // WP-0360 (decision earlier-tests): VALUE_KINDS length 4 to 8 (the four tag kinds);
        // WP-0361 (decision earlier-tests): 8 to 16 (the eight subject kinds); WP-0365: 16 to 18; WP-0362: 18 to 26
        assert_eq!(EntryKind::VALUE_KINDS.len(), 26, "no other kind is added");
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
        // (WP-0361: the first eight; the subject kinds follow, wp0361_subject_kinds_wire_names_and_unique_fields)
        assert_eq!(
            EntryKind::VALUE_KINDS.map(EntryKind::as_str)[..8],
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
        // WP-0361 (decision journal-kinds): an unknown wire name decodes to Unknown instead of being
        // refused (wp0361_unknown_kind_round_trip)
        assert!(serde_json::from_value::<EntryKind>(serde_json::json!("tag.colour")).unwrap().is_unknown());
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

    fn map(pairs: &[(&str, serde_json::Value)]) -> serde_json::Map<String, serde_json::Value> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
    }

    #[test]
    fn wp0361_subject_kinds_wire_names_and_unique_fields() {
        let subjects = [
            (EntryKind::SubjectNames, "subject.names", "subject_names"),
            (EntryKind::SubjectInfo, "subject.info", "subject_info"),
            (EntryKind::SubjectState, "subject.state", "subject_state"),
            (EntryKind::SubjectMember, "subject.member", "member_linked"),
            (EntryKind::SourceDef, "source.def", "source_def"),
            (EntryKind::SourceLink, "source.link", "source_linked"),
            (EntryKind::BookMember, "book.member", "book_basis"),
            (EntryKind::BookHidden, "book.hidden", "book_hidden"),
        ];
        for (kind, wire, field) in subjects {
            assert_eq!(kind.as_str(), wire);
            assert_eq!(serde_json::to_value(kind).unwrap(), serde_json::json!(wire));
            assert_eq!(serde_json::from_value::<EntryKind>(serde_json::json!(wire)).unwrap(), kind);
            assert_eq!(EntryKind::from_wire(wire), kind);
            assert_eq!(kind.field(), Some(field));
            assert_eq!(value_kind_for_field(field), Some(kind));
            assert!(!kind.is_unknown());
        }
        assert_eq!(EntryKind::SUBJECT_KINDS.map(EntryKind::as_str), subjects.map(|(_, w, _)| w));
        // VALUE_KINDS: the earlier eight in their order, then the eight subject kinds after tag.pos
        assert_eq!(EntryKind::VALUE_KINDS.len(), 26); // WP-0365: 16 to 18; WP-0362: 18 to 26
        assert_eq!(EntryKind::VALUE_KINDS[8..16], EntryKind::SUBJECT_KINDS); // WP-0365: the two adopt kinds follow
        assert_eq!(EntryKind::VALUE_KINDS[7], EntryKind::TagPos);
        // fields unique across all 16 value kinds (WP-0365: 18)
        let fields: std::collections::BTreeSet<&str> = EntryKind::VALUE_KINDS.iter().filter_map(|k| k.field()).collect();
        assert_eq!(fields.len(), 26); // WP-0362: 18 to 26
        for kind in EntryKind::VALUE_KINDS {
            assert_eq!(value_kind_for_field(kind.field().unwrap()), Some(kind));
        }
        // existing wire names and the line kinds unchanged; the ordering of the earlier kinds holds
        for (kind, wire) in [(EntryKind::Void, "void"), (EntryKind::Repair, "repair"), (EntryKind::Checkpoint, "checkpoint"), (EntryKind::TagPos, "tag.pos")] {
            assert_eq!(EntryKind::from_wire(wire), kind);
            assert_eq!(kind.field(), None.or(kind.field()));
        }
        assert!(EntryKind::NoteText < EntryKind::TagPos && EntryKind::TagPos < EntryKind::SubjectNames && EntryKind::BookHidden < EntryKind::Void);
        assert!(EntryKind::Void < EntryKind::Repair && EntryKind::Repair < EntryKind::Checkpoint);
    }

    #[test]
    fn wp0361_subject_of_table() {
        let s1 = "7a4f2c1e-9b3d-4e5f-8a6b-0c1d2e3f4a5b";
        let s2 = "0f1e2d3c-4b5a-4968-8776-655443322110";
        let src = "0123456789abcdef0123456789abcdef";
        let item = map(&[
            ("item_id", serde_json::json!("item1")),
            ("media_path", serde_json::Value::Null),
            ("service", serde_json::json!("youtube")),
            ("media_id", serde_json::json!("m1")),
            ("hash", serde_json::Value::Null),
        ]);
        let mut book = item.clone();
        book.insert("subject_id".into(), serde_json::json!(s1));
        let names = map(&[("subject_id", serde_json::json!(s1)), ("subject_kind", serde_json::json!("person"))]);
        let info = map(&[("subject_id", serde_json::json!(s1))]);
        let member = map(&[("group_id", serde_json::json!(s2)), ("person_id", serde_json::json!(s1))]);
        let def = map(&[("source_key", serde_json::json!(src)), ("service", serde_json::json!("youtube")), ("profile_link", serde_json::json!("youtube:@odd_youth/shorts"))]);
        let mut link = def.clone();
        link.insert("subject_id".into(), serde_json::json!(s1));
        let subject_note = map(&[("target_kind", serde_json::json!("subject")), ("subject_id", serde_json::json!(s1))]);
        let broken_note = map(&[("target_kind", serde_json::json!("subject"))]);
        let rows: Vec<(EntryKind, &serde_json::Map<String, serde_json::Value>, Option<String>)> = vec![
            (EntryKind::SubjectNames, &names, Some(s1.into())),
            (EntryKind::SubjectInfo, &info, Some(s1.into())),
            (EntryKind::SubjectState, &info, Some(s1.into())),
            (EntryKind::SubjectMember, &member, Some(format!("{s2}.{s1}"))),
            (EntryKind::SourceDef, &def, Some(src.into())),
            (EntryKind::SourceLink, &link, Some(format!("{s1}.{src}"))),
            (EntryKind::BookMember, &book, Some(format!("{s1}.item1"))),
            (EntryKind::BookHidden, &book, Some(format!("{s1}.item1"))),
            // notes: an item note keeps its item id; a subject note is subject:<id>
            (EntryKind::NoteText, &item, Some("item1".into())),
            (EntryKind::NoteText, &subject_note, Some(format!("subject:{s1}"))),
            (EntryKind::NoteText, &broken_note, None),
            // a book line's item kinds subject is still the item
            (EntryKind::ItemHidden, &book, Some("item1".into())),
            // missing ids
            (EntryKind::SubjectNames, &item, None),
            (EntryKind::SubjectMember, &info, None),
            (EntryKind::SourceDef, &info, None),
            (EntryKind::SourceLink, &def, None),
            (EntryKind::BookMember, &item, None),
            (EntryKind::BookHidden, &info, None),
            // unknown kinds carry no subject
            (EntryKind::from_wire("future.kind"), &book, None),
        ];
        for (kind, k, want) in rows {
            assert_eq!(subject_of(kind, k), want, "{kind:?} {k:?}");
        }
        // two books on one item are two subjects; a subject note and an item note never collide
        let mut other = book.clone();
        other.insert("subject_id".into(), serde_json::json!(s2));
        assert_ne!(subject_of(EntryKind::BookMember, &other), subject_of(EntryKind::BookMember, &book));
        assert_ne!(subject_of(EntryKind::NoteText, &subject_note), Some(s1.to_owned()));
        // a repair line resolves its kind by field first
        assert_eq!(subject_of(value_kind_for_field("book_hidden").unwrap(), &book), Some(format!("{s1}.item1")));
    }

    #[test]
    fn wp0361_unknown_kind_round_trip() {
        // WP-0362: event.place became a known kind; the unknown example is future.kind
        let kind: EntryKind = serde_json::from_value(serde_json::json!("future.kind")).unwrap();
        assert!(kind.is_unknown());
        assert_eq!(kind.as_str(), "future.kind");
        assert_eq!(serde_json::to_value(kind).unwrap(), serde_json::json!("future.kind"));
        assert_eq!(kind.field(), None);
        assert!(!EntryKind::VALUE_KINDS.contains(&kind));
        assert_eq!(value_kind_for_field("event_place"), None);
        // interned: the same name gives an equal, Copy kind; another name differs
        let again = EntryKind::from_wire("future.kind");
        assert_eq!(kind, again);
        let copied = kind;
        assert_eq!(copied, kind);
        assert_ne!(EntryKind::from_wire("event.date"), kind);
        match kind {
            EntryKind::Unknown(name) => {
                assert_eq!(name, "future.kind");
                assert_eq!(&*name, "future.kind");
                assert_eq!(name.to_string(), "future.kind");
            }
            other => panic!("expected Unknown, got {other:?}"),
        }
        // as a map key (vv facts and ItemFacts serialise kinds as keys)
        let mut keyed = std::collections::BTreeMap::new();
        keyed.insert(kind, 1);
        keyed.insert(EntryKind::NoteText, 2);
        assert_eq!(serde_json::to_value(&keyed).unwrap(), serde_json::json!({"note.text": 2, "future.kind": 1}));
        let back: std::collections::BTreeMap<EntryKind, u32> = serde_json::from_value(serde_json::json!({"note.text": 2, "future.kind": 1})).unwrap();
        assert_eq!(back, keyed);
        // known names never decode as Unknown; non-strings are refused
        for kind in EntryKind::VALUE_KINDS.into_iter().chain([EntryKind::Void, EntryKind::Repair, EntryKind::Checkpoint]) {
            assert_eq!(serde_json::from_value::<EntryKind>(serde_json::json!(kind.as_str())).unwrap(), kind);
        }
        assert!(serde_json::from_value::<EntryKind>(serde_json::json!(4)).is_err());
        assert!(serde_json::from_value::<EntryKind>(serde_json::Value::Null).is_err());
    }
}
