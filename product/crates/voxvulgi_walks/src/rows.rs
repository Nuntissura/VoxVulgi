//! The records (interface.tables; decisions storage, typed-strings): `sb_walk` (at most two a
//! source, `<source_key>.last` and `<source_key>.clean`) and `sb_cell` (one an event, keyed by
//! event id), reads by record key, and the two planners. A record is planned only when its content
//! hash differs (SHA-256 of the canonical JSON of every field except measured_at_ms, hash and rev);
//! `plan_walks` also rewrites every `last` record when asked. No journal entry, no other table.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Value};
use voxvulgi_annotations::{PlanOutcome, WritePlan};
use voxvulgi_kernel::{SbError, StorePort};

/// The conditional commit over rows `[{table, key, expected_rev, fields}]`.
pub const WALKS_COMMIT_SQL: &str = "LET $current = $rows.map(|$r| (SELECT VALUE rev FROM ONLY type::record($r.table, $r.key)) ?? 0); IF $current == $rows.map(|$r| $r.expected_rev) { FOR $r IN $rows { UPSERT type::record($r.table, $r.key) MERGE $r.fields RETURN NONE; }; }; RETURN $current;";

/// Every field (two of them, `end` and `limit`, are SurrealQL words, so the walk reads take `*`).
pub(crate) const WALK_COLS: &str = "*";
pub(crate) const CELL_COLS: &str = "event_id, ev_rev, colour, label, reason, n, m, oor, reach, since_day, a, b, as_of_day, cells_json, measured_at_ms, rule, hash, rev";

fn null_as_default<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// One measurement of a source's checks (`sb_walk`). For the reasons failed, read_past and
/// read_past_then_failed, `a` and `b` hold instants (epoch ms); days are taken where they are shown.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WalkRow {
    #[serde(deserialize_with = "null_as_default")]
    pub walk_key: String,
    #[serde(deserialize_with = "null_as_default")]
    pub slot: String,
    #[serde(deserialize_with = "null_as_default")]
    pub via: String,
    #[serde(deserialize_with = "null_as_default")]
    pub end: String,
    #[serde(deserialize_with = "null_as_default")]
    pub qualifies: bool,
    #[serde(deserialize_with = "null_as_default")]
    pub reason: String,
    pub a: Option<i64>,
    pub b: Option<i64>,
    pub success_ms: Option<i64>,
    pub error_ms: Option<i64>,
    #[serde(deserialize_with = "null_as_default")]
    pub limit: String,
    #[serde(deserialize_with = "null_as_default")]
    pub listed: u64,
    #[serde(deserialize_with = "null_as_default")]
    pub downloaded: u64,
    #[serde(deserialize_with = "null_as_default")]
    pub missing_dated: u64,
    #[serde(deserialize_with = "null_as_default")]
    pub missing_undated: u64,
    #[serde(deserialize_with = "null_as_default")]
    pub missing_unseen: u64,
    #[serde(deserialize_with = "null_as_default")]
    pub undated: u64,
    #[serde(deserialize_with = "null_as_default")]
    pub vanished: u64,
    #[serde(deserialize_with = "null_as_default")]
    pub operator_deleted: u64,
    #[serde(deserialize_with = "null_as_default")]
    pub stories: u64,
    #[serde(deserialize_with = "null_as_default")]
    pub subscriptions: u64,
    pub oldest_ms: Option<i64>,
    pub newest_ms: Option<i64>,
    #[serde(deserialize_with = "null_as_default")]
    pub start_proven: bool,
    #[serde(deserialize_with = "null_as_default")]
    pub over: bool,
    #[serde(deserialize_with = "null_as_default")]
    pub facts_json: String,
    #[serde(deserialize_with = "null_as_default")]
    pub measured_at_ms: i64,
    #[serde(deserialize_with = "null_as_default")]
    pub rule: u32,
    #[serde(deserialize_with = "null_as_default")]
    pub hash: String,
    #[serde(deserialize_with = "null_as_default")]
    pub rev: u64,
}

/// The JSON text of a walk: the subscription and job it came from and the two bounded lists.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WalkFacts {
    pub sub: Option<String>,
    pub job: Option<String>,
    pub missing_dated_ms: Vec<i64>,
    pub missing_undated_seen_ms: Vec<i64>,
}

/// One event's cell (`sb_cell`): its colour, label, reason and per-source cells.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CellRow {
    #[serde(deserialize_with = "null_as_default")]
    pub event_id: String,
    #[serde(deserialize_with = "null_as_default")]
    pub ev_rev: u64,
    #[serde(deserialize_with = "null_as_default")]
    pub colour: String,
    #[serde(deserialize_with = "null_as_default")]
    pub label: String,
    #[serde(deserialize_with = "null_as_default")]
    pub reason: String,
    #[serde(deserialize_with = "null_as_default")]
    pub n: u32,
    #[serde(deserialize_with = "null_as_default")]
    pub m: u32,
    #[serde(deserialize_with = "null_as_default")]
    pub oor: u32,
    #[serde(deserialize_with = "null_as_default")]
    pub reach: u32,
    pub since_day: Option<u32>,
    pub a: Option<i64>,
    pub b: Option<i64>,
    pub as_of_day: Option<u32>,
    #[serde(deserialize_with = "null_as_default")]
    pub cells_json: String,
    #[serde(deserialize_with = "null_as_default")]
    pub measured_at_ms: i64,
    #[serde(deserialize_with = "null_as_default")]
    pub rule: u32,
    #[serde(deserialize_with = "null_as_default")]
    pub hash: String,
    #[serde(deserialize_with = "null_as_default")]
    pub rev: u64,
}

/// One source's cell inside `cells_json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SourceCell {
    /// The source key.
    pub k: String,
    /// `reachable` or `out_of_reach`.
    pub g: String,
    /// `covered`, `starts_after` or `open`; None when out of reach.
    pub s: Option<String>,
    /// The reason code.
    pub r: String,
    pub a: Option<i64>,
    pub b: Option<i64>,
    /// Only through a group.
    pub v: bool,
}

/// SHA-256 hex of the canonical JSON of a record without measured_at_ms, hash and rev.
fn hash_of<T: Serialize>(row: &T) -> String {
    use sha2::{Digest, Sha256};
    let mut value = serde_json::to_value(row).unwrap_or(Value::Null);
    if let Some(map) = value.as_object_mut() {
        for field in ["measured_at_ms", "hash", "rev"] {
            map.remove(field);
        }
    }
    hex::encode(Sha256::digest(canonical(&value).as_bytes()))
}

/// JSON text with object keys sorted at every level.
fn canonical(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let sorted: BTreeMap<&String, String> = map.iter().map(|(k, v)| (k, canonical(v))).collect();
            let inner: Vec<String> = sorted.into_iter().map(|(k, v)| format!("{}:{v}", Value::String(k.clone()))).collect();
            format!("{{{}}}", inner.join(","))
        }
        Value::Array(items) => format!("[{}]", items.iter().map(canonical).collect::<Vec<_>>().join(",")),
        other => other.to_string(),
    }
}

impl WalkRow {
    /// The source key (the record key without its slot).
    pub fn source_key(&self) -> &str {
        self.walk_key.rsplit_once('.').map_or(self.walk_key.as_str(), |(key, _)| key)
    }

    pub fn facts(&self) -> WalkFacts {
        serde_json::from_str(&self.facts_json).unwrap_or_default()
    }

    pub fn content_hash(&self) -> String {
        hash_of(self)
    }
}

impl CellRow {
    pub fn cells(&self) -> Vec<SourceCell> {
        serde_json::from_str(&self.cells_json).unwrap_or_default()
    }

    pub fn content_hash(&self) -> String {
        hash_of(self)
    }
}

/// `<source_key>.<slot>`.
pub fn walk_key(source_key: &str, slot: &str) -> String {
    format!("{source_key}.{slot}")
}

fn read_keyed<T: serde::de::DeserializeOwned>(port: &dyn StorePort, table: &str, cols: &str, id_field: &str, keys: &[String]) -> Result<Vec<T>, SbError> {
    let mut unique: Vec<&String> = keys.iter().collect();
    unique.sort();
    unique.dedup();
    let sql = format!("SELECT {cols} FROM $keys.map(|$k| type::record('{table}', $k)) WHERE {id_field} != NONE;");
    let mut out = Vec::new();
    for chunk in unique.chunks(crate::READ_CHUNK) {
        out.extend(voxvulgi_kernel::store_ext::read_at::<Vec<T>>(port, &sql, json!({ "keys": chunk }), 0)?);
    }
    Ok(out)
}

/// The `last` and `clean` walks of sources, by source key (sources without a record are absent).
pub fn walk_rows(port: &dyn StorePort, source_keys: &[String]) -> Result<BTreeMap<String, (Option<WalkRow>, Option<WalkRow>)>, SbError> {
    let keys: Vec<String> = source_keys.iter().flat_map(|k| [walk_key(k, "last"), walk_key(k, "clean")]).collect();
    let mut out: BTreeMap<String, (Option<WalkRow>, Option<WalkRow>)> = BTreeMap::new();
    for row in read_keyed::<WalkRow>(port, "sb_walk", WALK_COLS, "walk_key", &keys)? {
        let entry = out.entry(row.source_key().to_owned()).or_default();
        match row.slot.as_str() {
            "clean" => entry.1 = Some(row),
            _ => entry.0 = Some(row),
        }
    }
    Ok(out)
}

/// Cells by event id (events without a cell are absent).
pub fn cell_rows(port: &dyn StorePort, event_ids: &[String]) -> Result<BTreeMap<String, CellRow>, SbError> {
    Ok(read_keyed::<CellRow>(port, "sb_cell", CELL_COLS, "event_id", event_ids)?.into_iter().map(|c| (c.event_id.clone(), c)).collect())
}

/// A plan of `(table, key, stored rev, record)` entries, or nothing to do.
fn plan_of(entries: Vec<(&'static str, String, u64, Value)>) -> PlanOutcome {
    if entries.is_empty() {
        return PlanOutcome::NothingToDo(json!({"written": 0}));
    }
    let expected: Vec<(String, u64)> = entries.iter().map(|(_, key, rev, _)| (key.clone(), *rev)).collect();
    let rows: Vec<Value> = entries.into_iter().map(|(table, key, rev, fields)| json!({"table": table, "key": key, "expected_rev": rev, "fields": fields})).collect();
    PlanOutcome::Planned(WritePlan { entries: Vec::new(), commit_sql: WALKS_COMMIT_SQL, params: json!({ "rows": rows }), expected })
}

/// The record to write: every field, with its hash and the next rev.
fn record_of<T: Serialize>(row: &T, hash: &str, rev: u64) -> Value {
    let mut value = serde_json::to_value(row).unwrap_or(Value::Null);
    value["hash"] = json!(hash);
    value["rev"] = json!(rev);
    value
}

/// Plans the walk records whose hash differs from the stored one (and, with `rewrite_last`, every
/// `last` record, so its measured_at_ms says when VoxVulgi last looked).
pub fn plan_walks(port: &dyn StorePort, rows: &[WalkRow], rewrite_last: bool) -> Result<PlanOutcome, SbError> {
    let keys: Vec<String> = rows.iter().map(|r| r.walk_key.clone()).collect();
    let stored: BTreeMap<String, WalkRow> = read_keyed::<WalkRow>(port, "sb_walk", WALK_COLS, "walk_key", &keys)?.into_iter().map(|r| (r.walk_key.clone(), r)).collect();
    let mut entries = Vec::new();
    for row in rows {
        let hash = row.content_hash();
        let current = stored.get(&row.walk_key);
        let rev = current.map_or(0, |c| c.rev);
        if current.is_none_or(|c| c.hash != hash) || (rewrite_last && row.slot == "last") {
            entries.push(("sb_walk", row.walk_key.clone(), rev, record_of(row, &hash, rev + 1)));
        }
    }
    Ok(plan_of(entries))
}

/// Plans the cells whose hash differs from the stored one.
pub fn plan_cells(port: &dyn StorePort, rows: &[CellRow]) -> Result<PlanOutcome, SbError> {
    let keys: Vec<String> = rows.iter().map(|r| r.event_id.clone()).collect();
    let stored = cell_rows(port, &keys)?;
    let mut entries = Vec::new();
    for row in rows {
        let hash = row.content_hash();
        let current = stored.get(&row.event_id);
        if current.is_none_or(|c| c.hash != hash) {
            let rev = current.map_or(0, |c| c.rev);
            entries.push(("sb_cell", row.event_id.clone(), rev, record_of(row, &hash, rev + 1)));
        }
    }
    Ok(plan_of(entries))
}
