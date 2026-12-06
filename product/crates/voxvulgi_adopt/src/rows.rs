//! The bring-in records (VV-0365-TD-017, TD-021, TD-028): `sb_capture:<capture_id>` and
//! `sb_adopt_batch:<batch_id>`, their ids, journal keys and after values, reads by key and the
//! startup repair's read-back.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use voxvulgi_kernel::store_ext::read_at;
use voxvulgi_kernel::{EntryKind, SbError, StorePort};

/// Keys per read statement.
pub const READ_CHUNK: usize = 500;

pub const CAPTURE_COLS: &str = "capture_id, batch_id, scrape_id, item_id, lanes, lane, type, size, how, claims_json, claims_dropped, claim_day, claim_day_basis, listed, ledger_hash_differs, rev, field_save, last_op_id, last_op_hash";
pub const BATCH_COLS: &str = "batch_id, label, format, root_display, store_root, lists, state, runs, started_at_ms, finished_at_ms, rev, field_save, last_op_id, last_op_hash, planned, failed, book_subject_id";

/// A field the store answers as null reads as its default.
fn null_as_default<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// A library item id as written: the store keeps a uuid-shaped string as a uuid and may answer it
/// in another case or wrapped (`u'…'`); this gives the lowercase hyphenated text.
pub fn normal_item_id(text: &str) -> String {
    let inner = text.strip_prefix("u'").and_then(|t| t.strip_suffix('\'')).or_else(|| text.strip_prefix("u\"").and_then(|t| t.strip_suffix('"'))).unwrap_or(text);
    let b = inner.as_bytes();
    let uuid = b.len() == 36 && b.iter().enumerate().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { *c == b'-' } else { c.is_ascii_hexdigit() });
    if uuid { inner.to_ascii_lowercase() } else { inner.to_owned() }
}

fn item_id_as_written<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(normal_item_id(&Option::<String>::deserialize(d)?.unwrap_or_default()))
}

/// Free text the batch stores through the `~` guard reads back without it.
pub fn unguarded(text: &str) -> String {
    text.strip_prefix('~').unwrap_or(text).to_owned()
}

fn text_as_written<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(unguarded(&Option::<String>::deserialize(d)?.unwrap_or_default()))
}

/// One capture: one picture of one batch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptureRow {
    pub capture_id: String,
    pub batch_id: String,
    pub scrape_id: String,
    #[serde(default, deserialize_with = "item_id_as_written")]
    pub item_id: String,
    /// Sorted subset of `kept`, `rejects`, `small`.
    #[serde(default, deserialize_with = "null_as_default")]
    pub lanes: Vec<String>,
    /// `rejects` if present, else `kept`, else `small`.
    #[serde(default, deserialize_with = "null_as_default")]
    pub lane: String,
    #[serde(rename = "type", default, deserialize_with = "null_as_default")]
    pub file_type: String,
    #[serde(default)]
    pub size: u64,
    /// `link`, `copy` or `known`.
    #[serde(default, deserialize_with = "null_as_default")]
    pub how: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub claims_json: String,
    #[serde(default)]
    pub claims_dropped: u32,
    /// YYYYMMDD, 0 when none.
    #[serde(default)]
    pub claim_day: u32,
    #[serde(default)]
    pub claim_day_basis: Option<String>,
    #[serde(default)]
    pub listed: bool,
    #[serde(default)]
    pub ledger_hash_differs: bool,
    #[serde(default)]
    pub rev: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub field_save: BTreeMap<String, String>,
    #[serde(default)]
    pub last_op_id: Option<String>,
    #[serde(default)]
    pub last_op_hash: Option<String>,
}

impl CaptureRow {
    /// `capture.def`'s after: `{lanes, lane, type, size, how, claims_json, claims_dropped,
    /// claim_day, claim_day_basis, listed, ledger_hash_differs}`.
    pub fn after(&self) -> Value {
        json!({
            "lanes": self.lanes, "lane": self.lane, "type": self.file_type, "size": self.size, "how": self.how, "claims_json": self.claims_json,
            "claims_dropped": self.claims_dropped, "claim_day": self.claim_day, "claim_day_basis": self.claim_day_basis, "listed": self.listed,
            "ledger_hash_differs": self.ledger_hash_differs,
        })
    }

    /// `capture.def`'s journal key `{capture_id, batch_id, scrape_id}`.
    pub fn key(&self) -> Map<String, Value> {
        capture_key(&self.capture_id, &self.batch_id, &self.scrape_id)
    }
}

/// One old job brought in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchRow {
    pub batch_id: String,
    #[serde(default, deserialize_with = "text_as_written")]
    pub label: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub format: String,
    #[serde(default, deserialize_with = "text_as_written")]
    pub root_display: String,
    #[serde(default, deserialize_with = "text_as_written")]
    pub store_root: String,
    /// `{media_items: {sha256, rows}, sub1080: {sha256, rows}|null, roster: {sha256, accounts, handles: [{handle, kind}]}|null}`.
    #[serde(default)]
    pub lists: Value,
    /// `running`, `stopped` or `done`.
    #[serde(default, deserialize_with = "null_as_default")]
    pub state: String,
    #[serde(default)]
    pub runs: u64,
    #[serde(default)]
    pub started_at_ms: i64,
    #[serde(default)]
    pub finished_at_ms: Option<i64>,
    #[serde(default)]
    pub rev: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub field_save: BTreeMap<String, String>,
    #[serde(default)]
    pub last_op_id: Option<String>,
    #[serde(default)]
    pub last_op_hash: Option<String>,
    /// Pictures planned by the last run (a row field, not journaled).
    #[serde(default)]
    pub planned: u64,
    /// Pictures that failed in the last run (a row field, not journaled).
    #[serde(default)]
    pub failed: u64,
    /// The last run's book subject (WP-0362 D4; `batch.def`, null for batches brought in before).
    #[serde(default, deserialize_with = "opt_item_id")]
    pub book_subject_id: Option<String>,
}

fn opt_item_id<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(d)?.map(|t| normal_item_id(&t)))
}

impl BatchRow {
    /// `batch.def`'s after: `{label, format, root_display, store_root, lists, state, runs,
    /// started_at_ms, finished_at_ms, book_subject_id}` (the free text without its `~` guard).
    pub fn after(&self) -> Value {
        json!({
            "label": self.label, "format": self.format, "root_display": self.root_display, "store_root": self.store_root, "lists": self.lists,
            "state": self.state, "runs": self.runs, "started_at_ms": self.started_at_ms, "finished_at_ms": self.finished_at_ms,
            "book_subject_id": self.book_subject_id,
        })
    }
}

fn sha_hex(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}

/// SHA-256 hex of `<batch_id>\n<scrape_id>`.
pub fn capture_id(batch_id: &str, scrape_id: &str) -> String {
    sha_hex(&format!("{batch_id}\n{scrape_id}"))
}

/// SHA-256 hex of `sourcebook-adopt-v1\n<task id lowercased>`.
pub fn batch_id_of(task_id: &str) -> String {
    sha_hex(&format!("sourcebook-adopt-v1\n{}", task_id.trim().to_lowercase()))
}

pub fn capture_key(capture_id: &str, batch_id: &str, scrape_id: &str) -> Map<String, Value> {
    [("capture_id", capture_id), ("batch_id", batch_id), ("scrape_id", scrape_id)].iter().map(|(k, v)| ((*k).to_owned(), json!(v))).collect()
}

pub fn batch_key(batch_id: &str) -> Map<String, Value> {
    [("batch_id".to_owned(), json!(batch_id))].into_iter().collect()
}

fn read_keyed<T: serde::de::DeserializeOwned>(port: &dyn StorePort, table: &str, cols: &str, field: &str, ids: &[String]) -> Result<Vec<T>, SbError> {
    let sql = format!("SELECT {cols} FROM $ids.map(|$i| type::record('{table}', $i)) WHERE {field} != NONE;");
    let mut out = Vec::new();
    for chunk in ids.chunks(READ_CHUNK) {
        out.extend(read_at::<Vec<T>>(port, &sql, json!({"ids": chunk}), 0)?);
    }
    Ok(out)
}

/// Capture rows by capture id (missing ids are absent).
pub fn read_captures(port: &dyn StorePort, capture_ids: &[String]) -> Result<Vec<CaptureRow>, SbError> {
    read_keyed(port, "sb_capture", CAPTURE_COLS, "capture_id", capture_ids)
}

/// Batch rows by batch id (missing ids are absent).
pub fn read_batches(port: &dyn StorePort, batch_ids: &[String]) -> Result<Vec<BatchRow>, SbError> {
    read_keyed(port, "sb_adopt_batch", BATCH_COLS, "batch_id", batch_ids)
}

/// Every batch, newest start first.
pub fn all_batches(port: &dyn StorePort) -> Result<Vec<BatchRow>, SbError> {
    let sql = format!("SELECT {BATCH_COLS} FROM sb_adopt_batch WHERE batch_id != NONE ORDER BY started_at_ms DESC, batch_id DESC LIMIT 1000;");
    read_at(port, &sql, json!({}), 0)
}

/// The captures of one library item (at most 4), through idx_sb_capture_item.
pub fn captures_of_item(port: &dyn StorePort, item_id: &str) -> Result<Vec<CaptureRow>, SbError> {
    let sql = format!("SELECT {CAPTURE_COLS} FROM sb_capture WHERE item_id = $item_id LIMIT 4;");
    read_at(port, &sql, json!({"item_id": normal_item_id(item_id)}), 0)
}

/// What `sb_item` knows of a hash: a present, not removed library item, or only removed ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KnownState {
    Item(String),
    Removed,
}

#[derive(Deserialize)]
struct HashItem {
    #[serde(default, deserialize_with = "item_id_as_written")]
    item_id: String,
    #[serde(default)]
    hash: Option<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    removed: bool,
}

/// One read for up to 500 hashes: the sb_item rows of each hash (idx_sb_item_hash) and which of
/// their library items still exist. A hash whose rows are all gone without the removal mark is
/// absent (registering looks again).
pub const KNOWN_SQL: &str = "SELECT item_id, hash, removed FROM sb_item WHERE hash IN $hashes;\nLET $known = SELECT VALUE item_id FROM sb_item WHERE hash IN $hashes;\nSELECT VALUE vv_id FROM $known.map(|$i| type::record('library_item', $i)) WHERE vv_id != NONE;";

/// The known state of each hash (missing hashes are absent).
pub fn known_states(port: &dyn StorePort, hashes: &[String]) -> Result<BTreeMap<String, KnownState>, SbError> {
    let mut out = BTreeMap::new();
    for chunk in hashes.chunks(READ_CHUNK) {
        let mut results = port.read(KNOWN_SQL, json!({"hashes": chunk}))?;
        if results.len() < 2 {
            return Err(voxvulgi_kernel::store_ext::decode("the known-hash read answered too few results"));
        }
        let decode = |e: serde_json::Error| voxvulgi_kernel::store_ext::decode(&e.to_string());
        let rows: Vec<HashItem> = serde_json::from_value(results[0].take()).map_err(decode)?;
        let present: Vec<Option<String>> = serde_json::from_value(results.pop().filter(|v| !v.is_null()).unwrap_or_else(|| json!([]))).map_err(decode)?;
        let present: BTreeSet<String> = present.into_iter().flatten().map(|id| normal_item_id(&id)).collect();
        for row in rows {
            let Some(hash) = row.hash else { continue };
            let state = if row.removed {
                Some(KnownState::Removed)
            } else if present.contains(&row.item_id) {
                Some(KnownState::Item(row.item_id))
            } else {
                None
            };
            match (state, out.get(&hash)) {
                (Some(KnownState::Item(id)), _) => {
                    out.insert(hash, KnownState::Item(id));
                }
                (Some(KnownState::Removed), None) => {
                    out.insert(hash, KnownState::Removed);
                }
                _ => {}
            }
        }
    }
    Ok(out)
}

/// (value kind, subject of `kernel::subject_of`, field) -> (the save that wrote the field, the value
/// as the journal line carries it, the row's rev).
pub type RepairRows = BTreeMap<(EntryKind, String, String), (Option<String>, Value, u64)>;

/// The startup repair's and Check now's read-back of `capture.def` (by capture id) and `batch.def`
/// (by batch id); other kinds are not read here; a key whose row does not exist is absent.
pub fn read_repair_rows(port: &dyn StorePort, keys: &BTreeSet<(EntryKind, String)>) -> Result<RepairRows, SbError> {
    let pick = |kind: EntryKind| keys.iter().filter(|(k, _)| *k == kind).map(|(_, s)| s.clone()).collect::<Vec<_>>();
    let mut out = RepairRows::new();
    for row in read_captures(port, &pick(EntryKind::CaptureDef))? {
        out.insert((EntryKind::CaptureDef, row.capture_id.clone(), "capture".into()), (row.field_save.get("capture").cloned(), row.after(), row.rev));
    }
    for row in read_batches(port, &pick(EntryKind::BatchDef))? {
        out.insert((EntryKind::BatchDef, row.batch_id.clone(), "batch_def".into()), (row.field_save.get("batch_def").cloned(), row.after(), row.rev));
    }
    Ok(out)
}
