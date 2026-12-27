//! The packet-5 rows, their record keys, reads by record key and the startup repair's read-back
//! (VV-0361-TD-005, TD-008, TD-009, TD-014, TD-024).
//!
//! Records: `sb_subject:<subject_id>`, `sb_member:<group_id>.<person_id>`, `sb_source:<source_key>`,
//! `sb_source_link:<subject_id>.<source_key>`, `sb_book_item:<subject_id>.<item_id>`; subject notes
//! are `sb_note:subject.<subject_id>`. Every journaled field is read back with the value the journal
//! line carries (`after`), its `field_save` and the row's `rev` (the WP-0364 D1 lesson).

use crate::names::{names_value, SubjectName};
use crate::schema::{SubjectKind, READ_CHUNK};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use voxvulgi_kernel::store_ext::read_at;
use voxvulgi_kernel::{EntryKind, SbError, StorePort};

/// A field the store answers as null reads as its default.
pub(crate) fn null_as_default<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(deserializer: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// The store keeps a JSON parameter string that fully parses as a datetime as a datetime (pinned
/// 4.0.1, wp_runs/WP-0361/mt03/sql_probe/probe6): a begin date `YYYY-MM-DD` reads back as
/// `YYYY-MM-DDT00:00:00Z`. This gives the text that was written (the journal's after-shape).
pub fn stored_date(text: &str) -> String {
    let b = text.as_bytes();
    let date = b.len() >= 20
        && b[..10].iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() })
        && text[10..].starts_with("T00:00:00")
        && text.ends_with('Z')
        && text[19..text.len() - 1].trim_start_matches('.').bytes().all(|c| c == b'0');
    if date { text[..10].to_owned() } else { text.to_owned() }
}

/// A source key (32 lowercase hex) as written: a store that keeps a uuid-shaped string as a uuid
/// may answer it hyphenated; the hyphens are removed (no effect on a plain key).
pub fn stored_key(text: &str) -> String {
    if crate::is_uuid_shape(text) { text.replace('-', "").to_ascii_lowercase() } else { text.to_owned() }
}

fn begin_date_as_written<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(deserializer)?.map(|t| stored_date(&t)))
}

fn key_as_written<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    Ok(stored_key(&String::deserialize(deserializer)?))
}

fn keys_as_written<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    Ok(Option::<Vec<String>>::deserialize(deserializer)?.unwrap_or_default().iter().map(|k| stored_key(k)).collect())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubjectRow {
    pub subject_id: String,
    pub kind: SubjectKind,
    pub names: Vec<SubjectName>,
    pub name: String,
    pub name_fold: String,
    #[serde(default, deserialize_with = "begin_date_as_written")]
    pub begin_date: Option<String>,
    /// `active`, `deleted` or `merged`.
    pub sb_state: String,
    #[serde(default)]
    pub merged_into: Option<String>,
    #[serde(default)]
    pub rev: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub field_save: BTreeMap<String, String>,
    #[serde(default)]
    pub last_op_id: Option<String>,
    #[serde(default)]
    pub last_op_hash: Option<String>,
}

impl SubjectRow {
    /// The state as journal lines carry it: `active`, `deleted` or `merged:<subject_id>`.
    pub fn state_text(&self) -> String {
        match (self.sb_state.as_str(), &self.merged_into) {
            ("merged", Some(into)) => format!("merged:{into}"),
            (state, _) => state.to_owned(),
        }
    }

    pub fn is_active(&self) -> bool {
        self.sb_state == "active"
    }

    /// `subject.names`'s after: `[{name, match}]`.
    pub fn names_value(&self) -> Value {
        names_value(&self.names)
    }

    /// `subject.info`'s after: `{kind, begin_date}`.
    pub fn info_value(&self) -> Value {
        json!({"kind": self.kind.as_str(), "begin_date": self.begin_date})
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemberRow {
    pub group_id: String,
    pub person_id: String,
    #[serde(default)]
    pub linked: bool,
    #[serde(default)]
    pub rev: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub field_save: BTreeMap<String, String>,
    #[serde(default)]
    pub last_op_id: Option<String>,
    #[serde(default)]
    pub last_op_hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceRow {
    #[serde(deserialize_with = "key_as_written")]
    pub source_key: String,
    pub service: String,
    pub profile_link: String,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub label: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub via: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub state: String,
    /// WP-0373: who added the source with `sourcebook.source.add` and when (none for a source
    /// from a subscription or an old job).
    #[serde(default)]
    pub added_by: Option<String>,
    #[serde(default)]
    pub added_at_ms: Option<i64>,
    /// True when `added_by` is a verified seat or the operator's window, false for a name a
    /// bridge-token caller declared itself.
    #[serde(default)]
    pub added_verified: Option<bool>,
    #[serde(default)]
    pub rev: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub field_save: BTreeMap<String, String>,
    #[serde(default)]
    pub last_op_id: Option<String>,
    #[serde(default)]
    pub last_op_hash: Option<String>,
}

impl SourceRow {
    /// `source.def`'s after: `{profile_id, label, via, state}`, plus `{added_by, added_at_ms,
    /// added_verified}` for an added source (WP-0373).
    pub fn def_value(&self) -> Value {
        let mut def = json!({"profile_id": self.profile_id, "label": self.label, "via": self.via, "state": self.state});
        if let Some(by) = &self.added_by {
            def["added_by"] = json!(by);
            def["added_at_ms"] = json!(self.added_at_ms);
            def["added_verified"] = json!(self.added_verified.unwrap_or(false));
        }
        def
    }

    /// WP-0373: true for a source only an agent or the operator listed (no subscription and no old
    /// job stands behind it). Whether a source counts for a subject is decided per link
    /// ([`SourceLinkRow::counts`]).
    pub fn listed_only(&self) -> bool {
        matches!(self.via.as_str(), "agent" | "operator")
    }
}

/// WP-0373: the added facts of a link made by `sourcebook.source.add`: who added the source to
/// the subject (`added_verified`: a verified seat or the operator's window), how (`via`: `agent`
/// or `operator`), when, the note, and whether the link is a listing (it changes no book, colour
/// or count) or was linked by the operator since.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkAdded {
    pub added_by: String,
    pub added_at_ms: i64,
    #[serde(default)]
    pub added_verified: bool,
    #[serde(default)]
    pub via: String,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub listing: bool,
}

/// `source.link`'s after: the linked flag, or for a link with added facts
/// `{linked, added_by, added_at_ms, added_verified, via, note, listing}` (WP-0373).
pub fn link_value(linked: bool, added: Option<&LinkAdded>) -> Value {
    match added {
        None => json!(linked),
        Some(a) => json!({"linked": linked, "added_by": a.added_by, "added_at_ms": a.added_at_ms, "added_verified": a.added_verified, "via": a.via, "note": a.note, "listing": a.listing}),
    }
}

/// A `source.link` after read back: `(linked, added facts)`; None for a value of another shape.
pub fn link_state(value: &Value) -> Option<(bool, Option<LinkAdded>)> {
    match value {
        Value::Bool(linked) => Some((*linked, None)),
        Value::Object(_) => Some((value["linked"].as_bool()?, Some(serde_json::from_value(value.clone()).ok()?))),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceLinkRow {
    pub subject_id: String,
    #[serde(deserialize_with = "key_as_written")]
    pub source_key: String,
    #[serde(default)]
    pub linked: bool,
    #[serde(default)]
    pub synced_at_ms: Option<i64>,
    /// `{subscriptions, members, in_library, not_downloaded, dated}` of the last sync that changed it.
    #[serde(default)]
    pub sync: Value,
    /// WP-0373: set when the link was made by `sourcebook.source.add` ([`LinkAdded`]).
    #[serde(default)]
    pub added_by: Option<String>,
    #[serde(default)]
    pub added_at_ms: Option<i64>,
    #[serde(default)]
    pub added_verified: Option<bool>,
    #[serde(default)]
    pub added_via: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    /// True for a listing: linked by `sourcebook.source.add` only, so it brings nothing into a
    /// book and counts for no colour, depth or number until the operator links it.
    #[serde(default)]
    pub listing: Option<bool>,
    #[serde(default)]
    pub rev: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub field_save: BTreeMap<String, String>,
    #[serde(default)]
    pub last_op_id: Option<String>,
    #[serde(default)]
    pub last_op_hash: Option<String>,
}

impl SourceLinkRow {
    /// The added facts of a link made by `sourcebook.source.add` (WP-0373).
    pub fn added(&self) -> Option<LinkAdded> {
        self.added_by.as_ref().map(|by| LinkAdded {
            added_by: by.clone(), added_at_ms: self.added_at_ms.unwrap_or(0), added_verified: self.added_verified.unwrap_or(false),
            via: self.added_via.clone().unwrap_or_default(), note: self.note.clone(), listing: self.is_listing(),
        })
    }

    /// A listing of `sourcebook.source.add` (linked or not).
    pub fn is_listing(&self) -> bool {
        self.listing == Some(true)
    }

    /// Linked and not a listing: the link brings the source into the subject's book, colours,
    /// depth and counts (VV-0373-TD-003).
    pub fn counts(&self) -> bool {
        self.linked && !self.is_listing()
    }

    /// `source.link`'s after for this row ([`link_value`]).
    pub fn link_value(&self) -> Value {
        link_value(self.linked, self.added().as_ref())
    }
}

/// Why an item is in a book: sources of the subject, group sources whose item names the person,
/// and the operator's add. Lists are kept sorted and unique.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookBasis {
    #[serde(default, deserialize_with = "keys_as_written")]
    pub sources: Vec<String>,
    #[serde(default, deserialize_with = "keys_as_written")]
    pub group_sources: Vec<String>,
    #[serde(default)]
    pub added: bool,
}

impl BookBasis {
    pub fn new(sources: impl IntoIterator<Item = String>, group_sources: impl IntoIterator<Item = String>, added: bool) -> BookBasis {
        let sources: BTreeSet<String> = sources.into_iter().collect();
        let group_sources: BTreeSet<String> = group_sources.into_iter().collect();
        BookBasis { sources: sources.into_iter().collect(), group_sources: group_sources.into_iter().collect(), added }
    }

    /// The item is in the book when a source or a group source brings it or the operator added it.
    pub fn in_book(&self) -> bool {
        !self.sources.is_empty() || !self.group_sources.is_empty() || self.added
    }

    /// Sorted and unique lists (the stored and journaled form).
    pub fn normalised(&self) -> BookBasis {
        BookBasis::new(self.sources.iter().cloned(), self.group_sources.iter().cloned(), self.added)
    }

    /// `book.member`'s after: `{sources, group_sources, added}`.
    pub fn value(&self) -> Value {
        let n = self.normalised();
        json!({"sources": n.sources, "group_sources": n.group_sources, "added": n.added})
    }

    pub fn from_value(value: &Value) -> Option<BookBasis> {
        serde_json::from_value::<BookBasis>(value.clone()).ok().map(|b| b.normalised())
    }
}

/// The dates of a book row: the upload date from the archiver's records (or none) and the library
/// item's created time (the download).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookDates {
    pub upload_at_ms: Option<i64>,
    pub item_created_at_ms: i64,
}

impl BookDates {
    /// `(book_when_ms, when_basis)`: the upload date, else the download date.
    pub fn when(&self) -> (i64, &'static str) {
        match self.upload_at_ms {
            Some(upload) => (upload, "upload"),
            None => (self.item_created_at_ms, "download"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookRow {
    pub subject_id: String,
    pub item_id: String,
    #[serde(default)]
    pub basis: BookBasis,
    #[serde(default)]
    pub in_book: bool,
    #[serde(default)]
    pub hidden_in_book: bool,
    #[serde(default)]
    pub book_when_ms: i64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub when_basis: String,
    #[serde(default)]
    pub upload_at_ms: Option<i64>,
    #[serde(default)]
    pub item_created_at_ms: i64,
    #[serde(default)]
    pub rev: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub field_save: BTreeMap<String, String>,
    #[serde(default)]
    pub last_op_id: Option<String>,
    #[serde(default)]
    pub last_op_hash: Option<String>,
}

impl BookRow {
    pub fn dates(&self) -> BookDates {
        BookDates { upload_at_ms: self.upload_at_ms, item_created_at_ms: self.item_created_at_ms }
    }
}

/// `<group_id>.<person_id>`
pub fn member_key(group_id: &str, person_id: &str) -> String {
    format!("{group_id}.{person_id}")
}

/// `<subject_id>.<source_key>`
pub fn link_key_of(subject_id: &str, source_key: &str) -> String {
    format!("{subject_id}.{source_key}")
}

/// `<subject_id>.<item_id>`
pub fn book_key(subject_id: &str, item_id: &str) -> String {
    format!("{subject_id}.{item_id}")
}

pub const SUBJECT_COLS: &str = "subject_id, kind, names, name, name_fold, begin_date, sb_state, merged_into, rev, field_save, last_op_id, last_op_hash";
pub const MEMBER_COLS: &str = "group_id, person_id, linked, rev, field_save, last_op_id, last_op_hash";
pub const SOURCE_COLS: &str = "source_key, service, profile_link, profile_id, label, via, state, added_by, added_at_ms, added_verified, rev, field_save, last_op_id, last_op_hash";
pub const LINK_COLS: &str = "subject_id, source_key, linked, synced_at_ms, sync, added_by, added_at_ms, added_verified, added_via, note, listing, rev, field_save, last_op_id, last_op_hash";
pub const BOOK_COLS: &str = "subject_id, item_id, basis, in_book, hidden_in_book, book_when_ms, when_basis, upload_at_ms, item_created_at_ms, rev, field_save, last_op_id, last_op_hash";

/// Rows by record key, params `{keys}`; missing records are absent.
pub const READ_SUBJECTS_SQL: &str = "SELECT subject_id, kind, names, name, name_fold, begin_date, sb_state, merged_into, rev, field_save, last_op_id, last_op_hash FROM $keys.map(|$k| type::record('sb_subject', $k)) WHERE subject_id != NONE;";
pub const READ_MEMBERS_SQL: &str = "SELECT group_id, person_id, linked, rev, field_save, last_op_id, last_op_hash FROM $keys.map(|$k| type::record('sb_member', $k)) WHERE group_id != NONE;";
pub const READ_SOURCES_SQL: &str = "SELECT source_key, service, profile_link, profile_id, label, via, state, added_by, added_at_ms, added_verified, rev, field_save, last_op_id, last_op_hash FROM $keys.map(|$k| type::record('sb_source', $k)) WHERE source_key != NONE;";
pub const READ_LINKS_SQL: &str = "SELECT subject_id, source_key, linked, synced_at_ms, sync, added_by, added_at_ms, added_verified, added_via, note, listing, rev, field_save, last_op_id, last_op_hash FROM $keys.map(|$k| type::record('sb_source_link', $k)) WHERE subject_id != NONE;";
pub const READ_BOOK_SQL: &str = "SELECT subject_id, item_id, basis, in_book, hidden_in_book, book_when_ms, when_basis, upload_at_ms, item_created_at_ms, rev, field_save, last_op_id, last_op_hash FROM $keys.map(|$k| type::record('sb_book_item', $k)) WHERE subject_id != NONE;";
/// Subject note rows by record key (`subject.<subject_id>`).
pub const READ_SUBJECT_NOTES_SQL: &str = "SELECT target_id, text, rev, field_save, last_op_id, last_op_hash, updated_at_ms FROM $keys.map(|$k| type::record('sb_note', $k)) WHERE target_kind = 'subject';";

/// Rows of `sql` for `keys` in chunks of [`READ_CHUNK`].
pub(crate) fn read_keyed<T: serde::de::DeserializeOwned>(port: &dyn StorePort, sql: &str, keys: &[String]) -> Result<Vec<T>, SbError> {
    let mut out = Vec::new();
    let unique: BTreeSet<&String> = keys.iter().collect();
    let unique: Vec<&String> = unique.into_iter().collect();
    for chunk in unique.chunks(READ_CHUNK) {
        let rows: Vec<T> = read_at(port, sql, json!({ "keys": chunk }), 0)?;
        out.extend(rows);
    }
    Ok(out)
}

pub fn subject_rows_by_key(port: &dyn StorePort, ids: &[String]) -> Result<Vec<SubjectRow>, SbError> {
    read_keyed(port, READ_SUBJECTS_SQL, ids)
}

pub fn member_rows(port: &dyn StorePort, keys: &[String]) -> Result<Vec<MemberRow>, SbError> {
    read_keyed(port, READ_MEMBERS_SQL, keys)
}

pub fn source_rows(port: &dyn StorePort, keys: &[String]) -> Result<Vec<SourceRow>, SbError> {
    read_keyed(port, READ_SOURCES_SQL, keys)
}

pub fn link_rows(port: &dyn StorePort, keys: &[String]) -> Result<Vec<SourceLinkRow>, SbError> {
    read_keyed(port, READ_LINKS_SQL, keys)
}

pub fn book_rows_by_key(port: &dyn StorePort, keys: &[String]) -> Result<Vec<BookRow>, SbError> {
    read_keyed(port, READ_BOOK_SQL, keys)
}

#[derive(Debug, Deserialize)]
struct NoteRead {
    target_id: String,
    #[serde(default, deserialize_with = "null_as_default")]
    text: String,
    #[serde(default)]
    rev: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    field_save: BTreeMap<String, String>,
}

/// (value kind, subject of `kernel::subject_of`, field) -> (the save that wrote the field, the value
/// as the journal line carries it, the row's rev).
pub type RepairRows = BTreeMap<(EntryKind, String, String), (Option<String>, Value, u64)>;

/// The startup repair's and Check now's read-back of the new kinds (VV-0361-TD-024, TD-025):
/// `keys` are (kind, subject) of `kernel::subject_of`; every field of a row read is returned (so
/// a subject read for `subject.names` also answers `subject.info` and `subject.state`). Subject
/// notes are asked as `(NoteText, "subject:<subject_id>")`. Other kinds are not read here; a key
/// whose row does not exist is absent.
pub fn read_repair_rows(port: &dyn StorePort, keys: &[(EntryKind, String)]) -> Result<RepairRows, SbError> {
    let mut subjects = BTreeSet::new();
    let mut members = BTreeSet::new();
    let mut sources = BTreeSet::new();
    let mut links = BTreeSet::new();
    let mut books = BTreeSet::new();
    let mut notes = BTreeSet::new();
    for (kind, subject) in keys {
        match kind {
            EntryKind::SubjectNames | EntryKind::SubjectInfo | EntryKind::SubjectState => {
                subjects.insert(subject.clone());
            }
            EntryKind::SubjectMember => {
                members.insert(subject.clone());
            }
            EntryKind::SourceDef => {
                sources.insert(subject.clone());
            }
            EntryKind::SourceLink => {
                links.insert(subject.clone());
            }
            EntryKind::BookMember | EntryKind::BookHidden => {
                books.insert(subject.clone());
            }
            EntryKind::NoteText => {
                if let Some(id) = subject.strip_prefix("subject:") {
                    notes.insert(format!("subject.{id}"));
                }
            }
            _ => {}
        }
    }
    let list = |set: BTreeSet<String>| set.into_iter().collect::<Vec<_>>();
    let mut out = RepairRows::new();
    let mut put = |kind: EntryKind, subject: &str, save: Option<&String>, value: Value, rev: u64| {
        out.insert((kind, subject.to_owned(), kind.field().expect("value kind").to_owned()), (save.cloned(), value, rev));
    };
    for row in subject_rows_by_key(port, &list(subjects))? {
        put(EntryKind::SubjectNames, &row.subject_id, row.field_save.get("subject_names"), row.names_value(), row.rev);
        put(EntryKind::SubjectInfo, &row.subject_id, row.field_save.get("subject_info"), row.info_value(), row.rev);
        put(EntryKind::SubjectState, &row.subject_id, row.field_save.get("subject_state"), json!(row.state_text()), row.rev);
    }
    for row in member_rows(port, &list(members))? {
        put(EntryKind::SubjectMember, &member_key(&row.group_id, &row.person_id), row.field_save.get("member_linked"), json!(row.linked), row.rev);
    }
    for row in source_rows(port, &list(sources))? {
        put(EntryKind::SourceDef, &row.source_key, row.field_save.get("source_def"), row.def_value(), row.rev);
    }
    for row in link_rows(port, &list(links))? {
        put(EntryKind::SourceLink, &link_key_of(&row.subject_id, &row.source_key), row.field_save.get("source_linked"), row.link_value(), row.rev);
    }
    for row in book_rows_by_key(port, &list(books))? {
        let key = book_key(&row.subject_id, &row.item_id);
        put(EntryKind::BookMember, &key, row.field_save.get("book_basis"), row.basis.value(), row.rev);
        put(EntryKind::BookHidden, &key, row.field_save.get("book_hidden"), json!(row.hidden_in_book), row.rev);
    }
    let notes: Vec<NoteRead> = read_keyed(port, READ_SUBJECT_NOTES_SQL, &list(notes))?;
    for row in notes {
        put(EntryKind::NoteText, &format!("subject:{}", row.target_id), row.field_save.get("text"), json!(row.text), row.rev);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0361_rows_read_back_as_written() {
        // a begin date the store kept as a datetime reads back as the journaled text
        let row: SubjectRow = serde_json::from_value(json!({
            "subject_id": "00000000-0000-4000-8000-000000000001", "kind": "person",
            "names": [{"name": "Summer", "fold": "summer", "match": true}], "name": "Summer", "name_fold": "summer",
            "begin_date": "2004-02-29T00:00:00Z", "sb_state": "active", "merged_into": null, "rev": 1, "field_save": null,
        }))
        .unwrap();
        assert_eq!(row.info_value(), json!({"kind": "person", "begin_date": "2004-02-29"}));
        for (stored, written) in [("2004", "2004"), ("2004-02", "2004-02"), ("2004-02-29", "2004-02-29"), ("2004-02-29T00:00:00.000Z", "2004-02-29"), ("2004-02-29T10:00:00Z", "2004-02-29T10:00:00Z")] {
            assert_eq!(stored_date(stored), written, "{stored}");
        }
        // source keys answered hyphenated read back as 32 hex, in rows and in a basis
        let key = "0123456789abcdef0123456789abcdef";
        let hyphenated = "01234567-89ab-cdef-0123-456789abcdef";
        assert_eq!(stored_key(hyphenated), key);
        assert_eq!(stored_key(key), key);
        let basis: BookBasis = serde_json::from_value(json!({"sources": [hyphenated], "group_sources": null, "added": false})).unwrap();
        assert_eq!(basis.value(), json!({"sources": [key], "group_sources": [], "added": false}));
        let link: SourceLinkRow = serde_json::from_value(json!({"subject_id": "s", "source_key": hyphenated, "linked": true})).unwrap();
        assert_eq!(link.source_key, key);
        let source: SourceRow = serde_json::from_value(json!({"source_key": hyphenated, "service": "youtube", "profile_link": "youtube:@x"})).unwrap();
        assert_eq!(source.source_key, key);
        // WP-0373: a row written before the added fields reads with none, counts, and keeps its shapes
        assert_eq!((source.added_by.clone(), source.added_at_ms, source.added_verified, link.added(), source.listed_only()), (None, None, None, None, false));
        assert_eq!(source.def_value(), json!({"profile_id": null, "label": "", "via": "", "state": ""}));
        assert!(link.counts() && !link.is_listing());
        assert_eq!(link.link_value(), json!(true));
        let added: SourceRow = serde_json::from_value(json!({"source_key": key, "service": "site", "profile_link": "site:https://a.example", "via": "agent", "state": "listed", "added_by": "seat-1", "added_at_ms": 5, "added_verified": true})).unwrap();
        assert_eq!(added.def_value(), json!({"profile_id": null, "label": "", "via": "agent", "state": "listed", "added_by": "seat-1", "added_at_ms": 5, "added_verified": true}));
        assert!(added.listed_only());
        // a listing: linked, with its added facts, and it does not count; the same facts with the mark cleared count
        let facts = LinkAdded { added_by: "seat-1".into(), added_at_ms: 5, added_verified: true, via: "agent".into(), note: Some("2004-02-29".into()), listing: true };
        let mut link: SourceLinkRow = serde_json::from_value(json!({"subject_id": "s", "source_key": key, "linked": true, "added_by": "seat-1", "added_at_ms": 5, "added_verified": true, "added_via": "agent", "note": "2004-02-29", "listing": true})).unwrap();
        assert_eq!((link.added(), link.counts(), link.is_listing()), (Some(facts.clone()), false, true));
        let value = json!({"linked": true, "added_by": "seat-1", "added_at_ms": 5, "added_verified": true, "via": "agent", "note": "2004-02-29", "listing": true});
        assert_eq!((link.link_value(), link_state(&value)), (value, Some((true, Some(facts.clone())))));
        link.listing = Some(false);
        assert!(link.counts() && link.link_value()["listing"] == false && link.added().unwrap().added_by == "seat-1");
        link.linked = false;
        assert_eq!((link.counts(), link.link_value()["linked"].clone()), (false, json!(false)));
        assert_eq!((link_state(&json!(false)), link_state(&json!(true)), link_state(&json!("yes")), link_state(&json!({"added_by": "x"}))), (Some((false, None)), Some((true, None)), None, None));
    }
}
