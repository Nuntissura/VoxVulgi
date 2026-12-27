//! The calendar records (VV-0362-TD-008, TD-009, TD-025, TD-027, TD-041; lead decision typed-strings):
//! ids, record keys, journal keys and after values, and reads by record key and by index.
//!
//! Free text (names, zone, venue, city, labels, links, origin keys, task ids, notes ids) is written
//! through the `~` guard and stored by `string::slice($v, 1)`, so it reads back plain; other names,
//! raw rows, `when`, subject lists, file facts and counts live inside one JSON text each; days,
//! offsets and instants are integers; ids are 64 hex. Subject and item ids (stored typed as uuids)
//! are normalised to the lowercase hyphenated text on read.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Map, Value};
use voxvulgi_kernel::store_ext::read_at;
use voxvulgi_kernel::when::When;
use voxvulgi_kernel::{SbError, StorePort};
use voxvulgi_subjects::SubjectName;

use crate::sha_hex;

/// Keys per read statement.
pub const READ_CHUNK: usize = 500;

/// A field the store answers as null reads as its default.
pub(crate) fn null_as_default<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// An id as written: a uuid-shaped string the store kept as a uuid reads back lowercase
/// hyphenated (also when wrapped `u'…'`); other ids unchanged.
pub fn normal_id(text: &str) -> String {
    voxvulgi_adopt::rows::normal_item_id(text)
}

pub(crate) fn id_text<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(normal_id(&Option::<String>::deserialize(d)?.unwrap_or_default()))
}

pub(crate) fn opt_id_text<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(d)?.map(|t| normal_id(&t)))
}

/// `SHA-256("<origin>\n<origin key>")`: typed in `quick\n<uuid>`, old job `job\n<task id>\n<old
/// event id>`, notes `vault\n<occurrence id>`, agents `agent\n<task id>`.
pub fn event_id_of(origin_key: &str) -> String {
    sha_hex(origin_key)
}

/// `SHA-256("job\n<task id>")`.
pub fn import_id_of(task_id: &str) -> String {
    sha_hex(&format!("job\n{task_id}"))
}

/// `SHA-256("<event_id>\n<link or scrape id>")`.
pub fn attachment_id_of(event_id: &str, link_or_scrape: &str) -> String {
    sha_hex(&format!("{event_id}\n{link_or_scrape}"))
}

/// The record key of a notes match: `SHA-256(<notes id>)`.
pub fn vault_link_key(vault_id: &str) -> String {
    sha_hex(vault_id)
}

/// `<event_id>.<subject_id>`
pub fn event_subject_key(event_id: &str, subject_id: &str) -> String {
    format!("{event_id}.{subject_id}")
}

/// `<event_id>.<item_id>`
pub fn placement_key(event_id: &str, item_id: &str) -> String {
    format!("{event_id}.{}", normal_id(item_id))
}

fn key1(field: &str, value: &str) -> Map<String, Value> {
    [(field.to_owned(), json!(value))].into_iter().collect()
}

/// One subject's names, for quick add and notes matching.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SubjectNames {
    pub subject_id: String,
    /// The display name (first name).
    pub name: String,
    pub names: Vec<SubjectName>,
}

/// The names of every active subject (`sb_subject` rows, at most 1,000 active).
pub fn active_subject_names(port: &dyn StorePort) -> Result<Vec<SubjectNames>, SbError> {
    let rows: Vec<voxvulgi_subjects::SubjectRow> = read_at(port, &voxvulgi_subjects::reads::all_subjects_sql(), json!({}), 0)?;
    let mut out: Vec<SubjectNames> = rows
        .into_iter()
        .filter(|r| r.is_active())
        .map(|r| SubjectNames { subject_id: normal_id(&r.subject_id), name: r.name.clone(), names: r.names.clone() })
        .collect();
    out.sort_by(|a, b| a.subject_id.cmp(&b.subject_id));
    Ok(out)
}

/// `sb_event:<event_id>` (VV-0362-TD-008). `subjects_json` (a JSON text of the subject ids, sorted)
/// is kept on the row so `event.def`'s after reads back from one row.
#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EventRow {
    pub event_id: String,
    /// `quick`, `job`, `vault` or `agent`.
    #[serde(default, deserialize_with = "null_as_default")]
    pub origin: String,
    pub import_id: Option<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub name: String,
    /// JSON text `[...]` of the other names.
    #[serde(default, deserialize_with = "null_as_default")]
    pub names_json: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub kind: String,
    /// The canonical JSON text of `{start: When, end: When|null}`.
    #[serde(default, deserialize_with = "null_as_default")]
    pub when_json: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub precision: String,
    pub earliest_day: u32,
    pub latest_day: u32,
    pub sort_day: u32,
    pub start_ms: Option<i64>,
    pub offset_min: Option<i32>,
    pub zone: Option<String>,
    pub venue: Option<String>,
    pub city: Option<String>,
    /// `confirmed` or `unconfirmed`.
    #[serde(default, deserialize_with = "null_as_default")]
    pub confirm_state: String,
    /// `operator`, `authority`, `caption`, `unlabelled`, `vault` or null.
    pub label_basis: Option<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub folded: bool,
    pub vault_status: Option<String>,
    pub career_phase: Option<String>,
    pub evidence_url: Option<String>,
    pub published_on: Option<String>,
    pub timeline_state: Option<String>,
    /// `active`, `deleted` or `merged`.
    #[serde(default, deserialize_with = "null_as_default")]
    pub state: String,
    pub merged_into: Option<String>,
    /// JSON text `[...]` of the subject ids.
    #[serde(default, deserialize_with = "null_as_default")]
    pub subjects_json: String,
    /// Who last wrote the fields (`import`, `vault`, `restore`, `operator`; in `event.def` since D8).
    pub def_source: Option<String>,
    pub rev: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub field_save: BTreeMap<String, String>,
    #[serde(default, deserialize_with = "opt_id_text")]
    pub last_op_id: Option<String>,
    pub last_op_hash: Option<String>,
    pub actor: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

fn text_list(json_text: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(json_text).unwrap_or_default()
}

/// A JSON text of a list of strings (`[]` when empty).
pub fn list_json(items: &[String]) -> String {
    serde_json::to_string(items).unwrap_or_else(|_| "[]".into())
}

impl EventRow {
    pub fn names(&self) -> Vec<String> {
        text_list(&self.names_json)
    }

    pub fn subject_ids(&self) -> Vec<String> {
        text_list(&self.subjects_json).iter().map(|s| normal_id(s)).collect()
    }

    /// `{start, end}` of `when_json` (None when it does not parse).
    pub fn when(&self) -> Option<(When, Option<When>)> {
        let value: Value = serde_json::from_str(&self.when_json).ok()?;
        let start: When = serde_json::from_value(value.get("start")?.clone()).ok()?;
        let end: Option<When> = value.get("end").cloned().filter(|v| !v.is_null()).and_then(|v| serde_json::from_value(v).ok());
        Some((start, end))
    }

    pub fn is_active(&self) -> bool {
        self.state == "active"
    }

    pub fn today_at(&self, now_ms: i64) -> u32 {
        voxvulgi_kernel::when::day_of(now_ms, self.offset_min.unwrap_or_else(crate::placement::default_offset))
    }

    pub fn is_future(&self, now_ms: i64) -> bool {
        self.latest_day > self.today_at(now_ms) || self.start_ms.is_some_and(|start| start > now_ms)
    }

    pub fn can_confirm(&self, now_ms: i64) -> bool {
        self.is_active() && !self.is_future(now_ms)
            && !matches!(self.vault_status.as_deref(), Some("cancelled" | "postponed" | "changed" | "unresolved"))
    }

    pub fn can_confirm_placement(&self, now_ms: i64) -> bool {
        self.is_confirmed() && self.can_confirm(now_ms)
    }

    // Confirmation has its own journal entry. Keep the original proposal intact on replay.
    pub fn effective_timeline_state(&self) -> Option<&str> {
        match self.timeline_state.as_deref()? {
            _ if self.is_confirmed() => Some("verified"),
            "verified" => Some("proposed"),
            state => Some(state),
        }
    }

    pub fn is_confirmed(&self) -> bool {
        self.confirm_state == "confirmed"
    }

    pub fn key(&self) -> Map<String, Value> {
        key1("event_id", &self.event_id)
    }

    /// `event.def`'s after: `{name, names, kind, when, where {venue, city}, zone, offset_min,
    /// subject_ids, origin, vault_status, label_basis, def_source}` (offset, basis and definer so a
    /// restore rebuilds every field the event page shows: WP-0362 D8, D9).
    pub fn def_after(&self) -> Value {
        let when = serde_json::from_str::<Value>(&self.when_json).unwrap_or(Value::Null);
        let mut value = json!({
            "name": self.name, "names": self.names(), "kind": self.kind, "when": when, "where": {"venue": self.venue, "city": self.city},
            "zone": self.zone, "offset_min": self.offset_min, "subject_ids": self.subject_ids(), "origin": self.origin, "vault_status": self.vault_status,
            "label_basis": self.label_basis, "def_source": self.def_source,
        });
        for (key, field) in [("career_phase", &self.career_phase), ("evidence_url", &self.evidence_url), ("published_on", &self.published_on), ("timeline_state", &self.timeline_state)] {
            if let Some(text) = field {
                value[key] = json!(text);
            }
        }
        value
    }

    /// `event.confirm`'s after: `{confirmed}`.
    pub fn confirm_after(&self) -> Value {
        json!({ "confirmed": self.is_confirmed() })
    }

    /// `event.state`'s after: `{state, merged_into}`.
    pub fn state_after(&self) -> Value {
        json!({ "state": self.state, "merged_into": self.merged_into })
    }
}

/// `sb_event_origin:<event_id>` (VV-0362-TD-009): where the event came from and the raw rows.
#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OriginRow {
    pub event_id: String,
    /// `<origin>\n<origin key>` (the event id's preimage).
    #[serde(default, deserialize_with = "null_as_default")]
    pub origin_key: String,
    pub import_id: Option<String>,
    pub label_basis: Option<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub folded: bool,
    /// JSON text `[...]` of the raw rows (strings over 2,048 characters cut; at most 32 KiB).
    #[serde(default, deserialize_with = "null_as_default")]
    pub raw_json: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub source_label: String,
    pub rows: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub truncated: bool,
    pub rev: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub field_save: BTreeMap<String, String>,
    #[serde(default, deserialize_with = "opt_id_text")]
    pub last_op_id: Option<String>,
    pub last_op_hash: Option<String>,
}

impl OriginRow {
    /// `event.origin`'s after: `{origin_key, import_id, label_basis, folded, raw_json, source_label}`.
    pub fn after(&self) -> Value {
        json!({
            "origin_key": self.origin_key, "import_id": self.import_id, "label_basis": self.label_basis, "folded": self.folded,
            "raw_json": self.raw_json, "source_label": self.source_label,
        })
    }
}

/// `sb_event_subject:<event_id>.<subject_id>`: which subjects an event is about (not journaled: the
/// subject ids are in `event.def`).
#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EventSubjectRow {
    pub event_id: String,
    #[serde(deserialize_with = "id_text")]
    pub subject_id: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub linked: bool,
    /// Copied from the event.
    #[serde(default, deserialize_with = "null_as_default")]
    pub state: String,
    /// Copied from the event.
    pub sort_day: u32,
    pub rev: u64,
}

/// `sb_placement:<event_id>.<item_id>` (VV-0362-TD-027).
#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlacementRow {
    pub event_id: String,
    #[serde(deserialize_with = "id_text")]
    pub item_id: String,
    /// `by_date`, `confirmed`, `rejected` or `withdrawn`.
    #[serde(default, deserialize_with = "null_as_default")]
    pub state: String,
    /// `upload_date`, `old_list`, `operator`, `agent` or `merged`.
    #[serde(default, deserialize_with = "null_as_default")]
    pub how: String,
    pub basis_day: u32,
    /// JSON text `[...]` of the source keys that put the item in the book (upload_date).
    #[serde(default, deserialize_with = "null_as_default")]
    pub sources_json: String,
    pub batch_id: Option<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub named: bool,
    pub rev: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub field_save: BTreeMap<String, String>,
    #[serde(default, deserialize_with = "opt_id_text")]
    pub last_op_id: Option<String>,
    pub last_op_hash: Option<String>,
    pub actor: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl PlacementRow {
    pub fn key(&self) -> String {
        placement_key(&self.event_id, &self.item_id)
    }

    /// `event.place`'s after: `{state, how, basis_day, sources, batch_id, named}`.
    pub fn after(&self) -> Value {
        json!({
            "state": self.state, "how": self.how, "basis_day": self.basis_day, "sources": text_list(&self.sources_json), "batch_id": self.batch_id, "named": self.named,
        })
    }

    /// Placed: `confirmed` or `by_date`.
    pub fn is_placed(&self) -> bool {
        matches!(self.state.as_str(), "confirmed" | "by_date")
    }
}

/// `sb_attachment:<attachment_id>` (VV-0362-TD-041).
#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AttachmentRow {
    pub attachment_id: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub event_id: String,
    /// `link` or `picture`.
    #[serde(default, deserialize_with = "null_as_default")]
    pub kind: String,
    pub link: Option<String>,
    pub scrape_id: Option<String>,
    #[serde(rename = "type", default)]
    pub file_type: Option<String>,
    pub size: Option<u64>,
    /// `active` or `removed`.
    #[serde(default, deserialize_with = "null_as_default")]
    pub state: String,
    pub added_at_ms: i64,
    pub rev: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub field_save: BTreeMap<String, String>,
    #[serde(default, deserialize_with = "opt_id_text")]
    pub last_op_id: Option<String>,
    pub last_op_hash: Option<String>,
    pub actor: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl AttachmentRow {
    pub fn key(&self) -> Map<String, Value> {
        let mut key = key1("attachment_id", &self.attachment_id);
        key.insert("event_id".into(), json!(self.event_id));
        key
    }

    /// `event.attach`'s after: `{kind, link, scrape_id, type, size, state}`.
    pub fn after(&self) -> Value {
        json!({"kind": self.kind, "link": self.link, "scrape_id": self.scrape_id, "type": self.file_type, "size": self.size, "state": self.state})
    }
}

/// `sb_cal_import:<import_id>` (VV-0362-TD-019).
#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImportRow {
    pub import_id: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub label: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub task_id: String,
    /// JSON text `[{name, rows, unreadable_lines, sha256}]`.
    #[serde(default, deserialize_with = "null_as_default")]
    pub files_json: String,
    #[serde(default, deserialize_with = "opt_id_text")]
    pub subject_id: Option<String>,
    /// JSON text of `{events, authority, caption, unlabelled, index_rows, folded, not_events}`.
    #[serde(default, deserialize_with = "null_as_default")]
    pub counts_json: String,
    /// `active` or `removed`.
    #[serde(default, deserialize_with = "null_as_default")]
    pub state: String,
    /// JSON text `[...]` of the index rows that are no event (not journaled).
    #[serde(default, deserialize_with = "null_as_default")]
    pub rows_without_event_json: String,
    pub runs: u64,
    pub started_at_ms: i64,
    pub finished_at_ms: Option<i64>,
    pub rev: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub field_save: BTreeMap<String, String>,
    #[serde(default, deserialize_with = "opt_id_text")]
    pub last_op_id: Option<String>,
    pub last_op_hash: Option<String>,
}

impl ImportRow {
    pub fn key(&self) -> Map<String, Value> {
        key1("import_id", &self.import_id)
    }

    /// `calendar.import`'s after: `{label, task_id, files, subject_id, counts, state, runs,
    /// started_at_ms, finished_at_ms}`.
    pub fn after(&self) -> Value {
        let parse = |t: &str| serde_json::from_str::<Value>(t).unwrap_or(Value::Null);
        json!({
            "label": self.label, "task_id": self.task_id, "files": parse(&self.files_json), "subject_id": self.subject_id, "counts": parse(&self.counts_json),
            "state": self.state, "runs": self.runs, "started_at_ms": self.started_at_ms, "finished_at_ms": self.finished_at_ms,
        })
    }
}

/// `sb_vault_link:<SHA-256 of the notes id>` (VV-0362-TD-025).
#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VaultLinkRow {
    #[serde(default, deserialize_with = "null_as_default")]
    pub vault_id: String,
    #[serde(default, deserialize_with = "opt_id_text")]
    pub subject_id: Option<String>,
    /// `auto` or `operator`.
    #[serde(default, deserialize_with = "null_as_default")]
    pub by: String,
    pub rev: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub field_save: BTreeMap<String, String>,
    #[serde(default, deserialize_with = "opt_id_text")]
    pub last_op_id: Option<String>,
    pub last_op_hash: Option<String>,
}

impl VaultLinkRow {
    pub fn key(&self) -> Map<String, Value> {
        key1("vault_id", &self.vault_id)
    }

    /// `vault.link`'s after: `{subject_id, by}`.
    pub fn after(&self) -> Value {
        json!({"subject_id": self.subject_id, "by": self.by})
    }
}

pub const EVENT_COLS: &str = "event_id, origin, import_id, name, names_json, kind, when_json, precision, earliest_day, latest_day, sort_day, start_ms, offset_min, zone, venue, city, confirm_state, label_basis, folded, vault_status, career_phase, evidence_url, published_on, timeline_state, state, merged_into, subjects_json, def_source, rev, field_save, last_op_id, last_op_hash, actor, created_at_ms, updated_at_ms";
pub const ORIGIN_COLS: &str = "event_id, origin_key, import_id, label_basis, folded, raw_json, source_label, rows, truncated, rev, field_save, last_op_id, last_op_hash";
pub const EVSUB_COLS: &str = "event_id, subject_id, linked, state, sort_day, rev";
pub const PLACE_COLS: &str = "event_id, item_id, state, how, basis_day, sources_json, batch_id, named, rev, field_save, last_op_id, last_op_hash, actor, created_at_ms, updated_at_ms";
pub const ATTACH_COLS: &str = "attachment_id, event_id, kind, link, scrape_id, type, size, state, added_at_ms, rev, field_save, last_op_id, last_op_hash, actor, created_at_ms, updated_at_ms";
pub const IMPORT_COLS: &str = "import_id, label, task_id, files_json, subject_id, counts_json, state, rows_without_event_json, runs, started_at_ms, finished_at_ms, rev, field_save, last_op_id, last_op_hash";
pub const VAULT_LINK_COLS: &str = "vault_id, subject_id, by, rev, field_save, last_op_id, last_op_hash";

/// The point-read statement of `table` by record keys (`$keys`).
pub fn by_keys_sql(table: &str, cols: &str, id_field: &str) -> String {
    format!("SELECT {cols} FROM $keys.map(|$k| type::record('{table}', $k)) WHERE {id_field} != NONE;")
}

/// Rows of `table` by record key, in chunks of [`READ_CHUNK`]; missing keys are absent.
pub fn read_keyed<T: serde::de::DeserializeOwned>(port: &dyn StorePort, table: &str, cols: &str, id_field: &str, keys: &[String]) -> Result<Vec<T>, SbError> {
    let unique: Vec<&String> = keys.iter().collect::<BTreeSet<_>>().into_iter().collect();
    let sql = by_keys_sql(table, cols, id_field);
    let mut out = Vec::new();
    for chunk in unique.chunks(READ_CHUNK) {
        out.extend(read_at::<Vec<T>>(port, &sql, json!({ "keys": chunk }), 0)?);
    }
    Ok(out)
}

pub fn event_rows(port: &dyn StorePort, event_ids: &[String]) -> Result<Vec<EventRow>, SbError> {
    read_keyed(port, "sb_event", EVENT_COLS, "event_id", event_ids)
}

pub fn event_map(port: &dyn StorePort, event_ids: &[String]) -> Result<BTreeMap<String, EventRow>, SbError> {
    Ok(event_rows(port, event_ids)?.into_iter().map(|r| (r.event_id.clone(), r)).collect())
}

pub fn origin_rows(port: &dyn StorePort, event_ids: &[String]) -> Result<Vec<OriginRow>, SbError> {
    read_keyed(port, "sb_event_origin", ORIGIN_COLS, "event_id", event_ids)
}

/// By `<event_id>.<subject_id>` keys.
pub fn event_subject_rows(port: &dyn StorePort, keys: &[String]) -> Result<Vec<EventSubjectRow>, SbError> {
    read_keyed(port, "sb_event_subject", EVSUB_COLS, "event_id", keys)
}

/// By `<event_id>.<item_id>` keys.
pub fn placement_rows(port: &dyn StorePort, keys: &[String]) -> Result<Vec<PlacementRow>, SbError> {
    read_keyed(port, "sb_placement", PLACE_COLS, "event_id", keys)
}

pub fn attachment_rows(port: &dyn StorePort, attachment_ids: &[String]) -> Result<Vec<AttachmentRow>, SbError> {
    read_keyed(port, "sb_attachment", ATTACH_COLS, "attachment_id", attachment_ids)
}

pub fn import_rows(port: &dyn StorePort, import_ids: &[String]) -> Result<Vec<ImportRow>, SbError> {
    read_keyed(port, "sb_cal_import", IMPORT_COLS, "import_id", import_ids)
}

/// By notes id (the record key is its SHA-256).
pub fn vault_link_rows(port: &dyn StorePort, vault_ids: &[String]) -> Result<Vec<VaultLinkRow>, SbError> {
    let keys: Vec<String> = vault_ids.iter().map(|v| vault_link_key(v)).collect();
    read_keyed(port, "sb_vault_link", VAULT_LINK_COLS, "vault_id", &keys)
}

fn read_where<T: serde::de::DeserializeOwned>(port: &dyn StorePort, sql: String, params: Value) -> Result<Vec<T>, SbError> {
    read_at(port, &sql, params, 0)
}

/// Every placement row of one event (idx_sb_place_event).
pub fn placements_of_event(port: &dyn StorePort, event_id: &str) -> Result<Vec<PlacementRow>, SbError> {
    read_where(port, format!("SELECT {PLACE_COLS} FROM sb_placement WHERE event_id = $e;"), json!({"e": event_id}))
}

/// Every placement row of the items (idx_sb_place_item, 500 ids a statement).
pub fn placements_of_items(port: &dyn StorePort, item_ids: &[String]) -> Result<Vec<PlacementRow>, SbError> {
    let ids: Vec<String> = item_ids.iter().map(|i| normal_id(i)).collect::<BTreeSet<_>>().into_iter().collect();
    let mut out = Vec::new();
    for chunk in ids.chunks(READ_CHUNK) {
        out.extend(read_where::<PlacementRow>(port, format!("SELECT {PLACE_COLS} FROM sb_placement WHERE item_id IN $ids;"), json!({"ids": chunk}))?);
    }
    Ok(out)
}

/// Every placement row of one brought-in batch (idx_sb_place_batch).
pub fn placements_of_batch(port: &dyn StorePort, batch_id: &str) -> Result<Vec<PlacementRow>, SbError> {
    read_where(port, format!("SELECT {PLACE_COLS} FROM sb_placement WHERE batch_id = $b;"), json!({"b": batch_id}))
}

/// The subject rows of one event (idx_sb_evsub_event).
pub fn subjects_of_event(port: &dyn StorePort, event_id: &str) -> Result<Vec<EventSubjectRow>, SbError> {
    read_where(port, format!("SELECT {EVSUB_COLS} FROM sb_event_subject WHERE event_id = $e;"), json!({"e": event_id}))
}

/// The active events about a subject (idx_sb_evsub_day), linked only.
pub fn events_of_subject(port: &dyn StorePort, subject_id: &str) -> Result<Vec<EventRow>, SbError> {
    let links: Vec<EventSubjectRow> = read_where(
        port,
        format!("SELECT {EVSUB_COLS} FROM sb_event_subject WHERE subject_id = $s AND state = 'active' ORDER BY sort_day ASC, event_id ASC;"),
        json!({"s": normal_id(subject_id)}),
    )?;
    let ids: Vec<String> = links.into_iter().filter(|l| l.linked).map(|l| l.event_id).collect();
    let mut rows = event_rows(port, &ids)?;
    rows.retain(EventRow::is_active);
    rows.sort_by(|a, b| (a.sort_day, &a.event_id).cmp(&(b.sort_day, &b.event_id)));
    Ok(rows)
}

/// Every event of an import (idx_sb_event_import).
pub fn events_of_import(port: &dyn StorePort, import_id: &str) -> Result<Vec<EventRow>, SbError> {
    read_where(port, format!("SELECT {EVENT_COLS} FROM sb_event WHERE import_id = $i;"), json!({"i": import_id}))
}

/// Every event of an origin (`vault`, `job`, ...): a scan of the small event table.
pub fn events_of_origin(port: &dyn StorePort, origin: &str) -> Result<Vec<EventRow>, SbError> {
    read_where(port, format!("SELECT {EVENT_COLS} FROM sb_event WHERE origin = $o;"), json!({"o": origin}))
}

/// Every import record (unordered; [`sort_imports`] orders them).
pub fn imports_sql() -> String {
    format!("SELECT {IMPORT_COLS} FROM sb_cal_import WHERE import_id != NONE;")
}

/// Newest start first.
pub fn sort_imports(rows: &mut [ImportRow]) {
    rows.sort_by(|a, b| (b.started_at_ms, &b.import_id).cmp(&(a.started_at_ms, &a.import_id)));
}

/// Every import record, newest start first.
pub fn all_imports(port: &dyn StorePort) -> Result<Vec<ImportRow>, SbError> {
    let mut rows: Vec<ImportRow> = read_where(port, imports_sql(), json!({}))?;
    sort_imports(&mut rows);
    Ok(rows)
}

/// The attachments of one event (idx_sb_attach_event), oldest first.
pub fn attachments_of_event(port: &dyn StorePort, event_id: &str) -> Result<Vec<AttachmentRow>, SbError> {
    let mut rows: Vec<AttachmentRow> = read_where(port, format!("SELECT {ATTACH_COLS} FROM sb_attachment WHERE event_id = $e;"), json!({"e": event_id}))?;
    rows.sort_by(|a, b| (a.added_at_ms, &a.attachment_id).cmp(&(b.added_at_ms, &b.attachment_id)));
    Ok(rows)
}

/// Every notes match.
pub fn all_vault_links(port: &dyn StorePort) -> Result<Vec<VaultLinkRow>, SbError> {
    read_where(port, format!("SELECT {VAULT_LINK_COLS} FROM sb_vault_link WHERE vault_id != NONE;"), json!({}))
}

/// The `sb_meta:notes` record `{sizes, times, read_at_ms}` (None when absent).
pub fn notes_meta(port: &dyn StorePort) -> Result<Option<Value>, SbError> {
    let rows: Vec<Value> = read_at(port, "SELECT sizes, times, read_at_ms FROM $keys.map(|$k| type::record('sb_meta', $k)) WHERE read_at_ms != NONE;", json!({"keys": ["notes"]}), 0)?;
    Ok(rows.into_iter().next())
}
