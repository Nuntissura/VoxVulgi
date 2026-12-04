//! The identity ladder (decision identity-ladder, VV-0364-TD-012) and the identity reads the
//! restore, the removal check and the hashing driver plan with.
//!
//! A source item maps by the first rung that finds a library item: (1) `item_id`, (2) content
//! `hash` (an `sb_item` row whose library item exists), (3) `source` (the record
//! `media_source_identity:<service>__<media_id>`), (4) `path` (normalised, through the import
//! path index in its stored forms). Every rung is read for every item, so a lower rung that would
//! pick another item is counted; within a rung `available` comes first, then the oldest, then the
//! smallest id. Reads go in batches of 200.

use std::collections::{BTreeMap, HashMap};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use voxvulgi_annotations::{ItemIdentity, ItemRow, READ_ITEMS_SQL};
use voxvulgi_journal::SourceIdentity;
use voxvulgi_kernel::{ItemId, SbError, StoreError, StorePort};

use crate::paths::{apply_prefixes, normalise_path, stored_forms, PathPrefix};

/// Source items per ladder read.
pub const LADDER_BATCH: usize = 200;

/// WP-0361 (spike 8, lead decision mt03-budget-uuid): records of `table` for the ids in `$ids` by
/// both key forms, each found once. Over the RPC a UUID-shaped id arrives as a uuid value and
/// reaches a uuid key; the other form (its text, or the uuid of a text id) reaches a row keyed the
/// other way (`wp_runs/WP-0361/mt03/sql_probe`).
macro_rules! records_of {
    ($table:literal) => {
        concat!("array::concat($ids.map(|$i| type::record('", $table, "', $i)), $ids.filter(|$i| type::is_uuid($i) OR string::is_uuid($i))",
            ".map(|$i| type::record('", $table, "', IF type::is_uuid($i) { <string>$i } ELSE { <uuid>$i })))")
    };
}
macro_rules! lib_records {
    () => {
        $crate::ladder::records_of!("library_item")
    };
}
pub(crate) use {lib_records, records_of};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Rung {
    ItemId,
    Hash,
    Source,
    Path,
}

impl Rung {
    pub const ALL: [Rung; 4] = [Rung::ItemId, Rung::Hash, Rung::Source, Rung::Path];

    pub fn as_str(self) -> &'static str {
        match self {
            Rung::ItemId => "item_id",
            Rung::Hash => "hash",
            Rung::Source => "source",
            Rung::Path => "path",
        }
    }
}

/// Where one source item landed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Mapping {
    pub target: Option<String>,
    pub rung: Option<Rung>,
    /// The winning rung found several items.
    pub ambiguous: bool,
    /// A lower rung would pick another item: `(rung, item)`.
    pub disagreement: Option<(Rung, String)>,
}

pub(crate) const LIBRARY_ROWS_SQL: &str = concat!("SELECT VALUE [vv_id, file_status, created_at_ms] FROM ", lib_records!(), " WHERE vv_id != NONE;");
pub(crate) const HASH_ROWS_SQL: &str = "SELECT VALUE [item_id, hash] FROM sb_item WHERE hash IN $hashes;";
/// Keys are sent with a `~` prefix (as the engine does) so no text is read as a record id.
pub(crate) const SOURCE_ROWS_SQL: &str = "SELECT VALUE [service, media_id, library_item_id] FROM $keys.map(|$k| type::record('media_source_identity', string::slice($k, 1))) WHERE service != NONE AND library_item_id != NONE AND library_item_id != NULL;";
pub(crate) const PATH_ROWS_SQL: &str = "\
LET $paths = $bound.map(|$path| string::slice($path, 1));
SELECT VALUE [vv_id, media_path, file_status, created_at_ms] FROM library_item WHERE media_path.?.lowercase() IN $paths;";

pub(crate) fn decode(why: &str) -> SbError {
    SbError::from(StoreError::Decode(why.to_owned()))
}

pub(crate) fn read_index<T: DeserializeOwned>(port: &dyn StorePort, sql: &str, params: Value, index: usize) -> Result<T, SbError> {
    let mut results = port.read(sql, params)?;
    let value = results.get_mut(index).map(Value::take).ok_or_else(|| decode("a statement result is missing"))?;
    serde_json::from_value(value).map_err(|error| decode(&error.to_string()))
}

pub(crate) fn read_final<T: DeserializeOwned>(port: &dyn StorePort, sql: &str, params: Value) -> Result<T, SbError> {
    let mut results = port.read(sql, params)?;
    let value = results.pop().ok_or_else(|| decode("no statement result"))?;
    serde_json::from_value(value).map_err(|error| decode(&error.to_string()))
}

pub(crate) fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A library row as the ladder orders it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Candidate {
    id: String,
    available: bool,
    created_at_ms: i64,
}

impl Candidate {
    fn order_key(&self) -> (bool, i64, &str) {
        (!self.available, self.created_at_ms, self.id.as_str())
    }
}

/// The first candidate by the tie-break, and whether there were several.
fn pick(candidates: &[Candidate]) -> Option<(String, bool)> {
    let mut distinct: Vec<&Candidate> = Vec::new();
    for candidate in candidates {
        if !distinct.iter().any(|c| c.id == candidate.id) {
            distinct.push(candidate);
        }
    }
    distinct.iter().min_by(|a, b| a.order_key().cmp(&b.order_key())).map(|c| (c.id.clone(), distinct.len() > 1))
}

fn library_rows(port: &dyn StorePort, ids: &[String]) -> Result<HashMap<String, Candidate>, SbError> {
    let mut out = HashMap::new();
    for batch in ids.chunks(LADDER_BATCH) {
        let rows: Vec<(String, Option<String>, Option<i64>)> = read_index(port, LIBRARY_ROWS_SQL, json!({"ids": batch}), 0)?;
        for (id, status, created) in rows {
            out.insert(id.clone(), Candidate { id, available: status.as_deref() == Some("available"), created_at_ms: created.unwrap_or(0) });
        }
    }
    Ok(out)
}

/// The ladder's picks for one batch of source items (at most [`LADDER_BATCH`]).
pub fn map_batch(port: &dyn StorePort, sources: &[&SourceIdentity], prefixes: &[PathPrefix]) -> Result<Vec<Mapping>, SbError> {
    // Rung 1: item ids.
    let ids: Vec<String> = sources.iter().map(|s| s.item_id.clone()).filter(|id| ItemId::is_valid(id)).collect();
    let by_id = library_rows(port, &ids)?;
    // Rung 2: hashes -> sb_item rows -> existing library items.
    let hashes: Vec<String> = sources.iter().filter_map(|s| s.hash.clone()).filter(|h| is_sha256(h)).collect();
    let mut hash_items: HashMap<String, Vec<String>> = HashMap::new();
    if !hashes.is_empty() {
        let rows: Vec<(String, String)> = read_index(port, HASH_ROWS_SQL, json!({"hashes": hashes}), 0)?;
        for (item, hash) in rows {
            hash_items.entry(hash).or_default().push(item);
        }
    }
    // Rung 3: media_source_identity by key.
    let keys: Vec<String> = sources.iter().filter_map(|s| match (&s.service, &s.media_id) {
        (Some(service), Some(media_id)) if !service.is_empty() && !media_id.is_empty() => Some(format!("~{service}__{media_id}")),
        _ => None,
    }).collect();
    let mut source_items: HashMap<(String, String), Vec<String>> = HashMap::new();
    if !keys.is_empty() {
        let rows: Vec<(Option<String>, Option<String>, Option<String>)> = read_index(port, SOURCE_ROWS_SQL, json!({"keys": keys}), 0)?;
        for (service, media_id, item) in rows {
            if let (Some(service), Some(media_id), Some(item)) = (service, media_id, item) {
                source_items.entry((service, media_id)).or_default().push(item);
            }
        }
    }
    // Rung 4: paths in their stored forms.
    let normals: Vec<Option<String>> = sources.iter().map(|s| s.media_path.as_deref().filter(|p| !p.trim().is_empty()).map(|p| apply_prefixes(p, prefixes))).collect();
    let mut bound: Vec<String> = normals.iter().flatten().flat_map(|n| stored_forms(n)).map(|form| format!("~{form}")).collect();
    bound.sort();
    bound.dedup();
    let mut path_rows: HashMap<String, Vec<Candidate>> = HashMap::new();
    if !bound.is_empty() {
        let rows: Vec<(String, Option<String>, Option<String>, Option<i64>)> = read_final(port, PATH_ROWS_SQL, json!({"bound": bound}))?;
        for (id, path, status, created) in rows {
            if let Some(path) = path {
                path_rows.entry(normalise_path(&path)).or_default().push(Candidate {
                    id, available: status.as_deref() == Some("available"), created_at_ms: created.unwrap_or(0),
                });
            }
        }
    }
    // Library rows of the hash and source rungs' items (the item must exist).
    let mut wanted: Vec<String> = hash_items.values().chain(source_items.values()).flatten().cloned().collect();
    wanted.sort();
    wanted.dedup();
    wanted.retain(|id| ItemId::is_valid(id) && !by_id.contains_key(id));
    let mut known = library_rows(port, &wanted)?;
    known.extend(by_id.clone());
    let existing = |items: Option<&Vec<String>>| -> Vec<Candidate> {
        items.map(|ids| ids.iter().filter_map(|id| known.get(id).cloned()).collect()).unwrap_or_default()
    };
    let mut out = Vec::with_capacity(sources.len());
    for (source, normal) in sources.iter().zip(&normals) {
        let mut picks: Vec<(Rung, String, bool)> = Vec::new();
        if let Some(row) = by_id.get(&source.item_id) {
            picks.push((Rung::ItemId, row.id.clone(), false));
        }
        if let Some((id, several)) = source.hash.as_ref().and_then(|h| pick(&existing(hash_items.get(h)))) {
            picks.push((Rung::Hash, id, several));
        }
        if let (Some(service), Some(media_id)) = (&source.service, &source.media_id) {
            if let Some((id, several)) = pick(&existing(source_items.get(&(service.clone(), media_id.clone())))) {
                picks.push((Rung::Source, id, several));
            }
        }
        if let Some((id, several)) = normal.as_ref().and_then(|n| path_rows.get(n)).and_then(|rows| pick(rows)) {
            picks.push((Rung::Path, id, several));
        }
        let mapping = match picks.first() {
            None => Mapping::default(),
            Some((rung, id, several)) => Mapping {
                target: Some(id.clone()),
                rung: Some(*rung),
                ambiguous: *several,
                disagreement: picks[1..].iter().find(|(_, other, _)| other != id).map(|(r, other, _)| (*r, other.clone())),
            },
        };
        out.push(mapping);
    }
    Ok(out)
}

// ---- Identity reads (the journal key of each written line) ----

/// Library facts (record key = item id), the download lineage service and the source identities;
/// the same read and choice as the host's `items::identities`, so restored lines carry the same
/// keys as the operator's own saves.
pub(crate) const IDENTITY_HEAD: &str = concat!(
    "SELECT vv_id, created_at_ms, media_path FROM ", lib_records!(), " WHERE vv_id != NONE;\n",
    "SELECT VALUE [item_id, service] FROM ", records_of!("library_download_lineage"), ";\n",
);

/// WP-0361 (spike 8): source identities by `library_item_id` (uuid-typed or text) in IN lists of at
/// most 32 ids: per chunk `$c<c>` the ids as sent and, bound by LET so the index is used, their
/// other form (an IN over a closure is a table scan on 4.0.1, `mt03/sql_probe/probe4`).
pub(crate) fn sources_sql(chunks: usize) -> String {
    (0..chunks).map(|c| format!(
        "LET $o{c} = $c{c}.filter(|$i| type::is_uuid($i) OR string::is_uuid($i)).map(|$i| IF type::is_uuid($i) {{ <string>$i }} ELSE {{ <uuid>$i }});\n\
         SELECT VALUE [library_item_id, service, media_id] FROM media_source_identity WHERE library_item_id IN $c{c};\n\
         SELECT VALUE [library_item_id, service, media_id] FROM media_source_identity WHERE library_item_id IN $o{c};\n"
    )).collect()
}

/// `{ids, c<n>}` and the statements of `head` plus the source reads of `ids` in chunks of 32.
fn identity_request(head: &str, ids: &[String]) -> (String, Value) {
    let mut params = serde_json::Map::new();
    let chunks: Vec<&[String]> = ids.chunks(32).collect();
    for (c, chunk) in chunks.iter().enumerate() {
        params.insert(format!("c{c}"), json!(chunk));
    }
    params.insert("ids".into(), json!(ids));
    (format!("{head}{}", sources_sql(chunks.len())), Value::Object(params))
}

/// The source identity rows of `results` (every result from the source reads on).
fn source_rows(results: &mut [Value]) -> Vec<(Option<String>, Option<String>, Option<String>)> {
    results.iter_mut().flat_map(|r| serde_json::from_value::<Vec<(Option<String>, Option<String>, Option<String>)>>(r.take()).unwrap_or_default()).collect()
}

#[derive(Deserialize)]
struct LibraryFacts {
    vv_id: String,
    created_at_ms: i64,
    media_path: Option<String>,
}

#[derive(Deserialize)]
struct ItemRowKeyed {
    item_id: String,
    #[serde(flatten)]
    row: ItemRow,
}

/// The lineage service first, then YouTube, Instagram, TikTok, then the smallest media id.
fn preferred(candidates: &[(Option<String>, Option<String>)], lineage: Option<&str>) -> Option<(Option<String>, Option<String>)> {
    candidates.iter().min_by_key(|(service, media_id)| {
        let lineage_rank = u8::from(service.as_deref() != lineage);
        let service_rank = match service.as_deref() {
            Some("youtube") => 0_u8,
            Some("instagram") => 1,
            Some("tiktok") => 2,
            _ => 3,
        };
        (lineage_rank, service_rank, media_id.clone(), service.clone())
    }).cloned()
}

/// Sourcebook item rows by item id.
pub fn read_item_rows(port: &dyn StorePort, ids: &[String]) -> Result<HashMap<String, ItemRow>, SbError> {
    let mut out = HashMap::new();
    for batch in ids.chunks(LADDER_BATCH) {
        let rows: Vec<ItemRowKeyed> = read_final(port, READ_ITEMS_SQL, json!({"item_ids": batch}))?;
        out.extend(rows.into_iter().map(|r| (r.item_id, r.row)));
    }
    Ok(out)
}

/// Identities of existing library items with each item's Sourcebook row; missing items are left out.
pub fn read_identities(port: &dyn StorePort, ids: &[String]) -> Result<BTreeMap<String, (ItemIdentity, Option<ItemRow>)>, SbError> {
    let mut out = BTreeMap::new();
    let ids: Vec<String> = ids.iter().filter(|id| ItemId::is_valid(id)).cloned().collect();
    for batch in ids.chunks(LADDER_BATCH) {
        let (sql, params) = identity_request(IDENTITY_HEAD, batch);
        let mut results = port.read(&sql, params)?;
        if results.len() != 2 + 3 * batch.chunks(32).len() {
            return Err(decode("identity read answered the wrong number of results"));
        }
        let facts: Vec<LibraryFacts> = serde_json::from_value(results[0].take()).map_err(|e| decode(&e.to_string()))?;
        let lineage: Vec<(Option<String>, Option<String>)> = serde_json::from_value(results[1].take()).unwrap_or_default();
        let sources = source_rows(&mut results[2..]);
        let lineage: HashMap<String, Option<String>> = lineage.into_iter().filter_map(|(id, service)| Some((id?, service))).collect();
        let mut by_item: HashMap<String, Vec<(Option<String>, Option<String>)>> = HashMap::new();
        for (item, service, media_id) in sources {
            if let Some(item) = item {
                by_item.entry(item).or_default().push((service, media_id));
            }
        }
        let batch_ids: Vec<String> = batch.to_vec();
        let mut rows = read_item_rows(port, &batch_ids)?;
        for fact in facts {
            let candidates = by_item.remove(&fact.vv_id).unwrap_or_default();
            let lineage_service = lineage.get(&fact.vv_id).cloned().flatten();
            let chosen = preferred(&candidates, lineage_service.as_deref());
            let row = rows.remove(&fact.vv_id);
            let identity = ItemIdentity {
                item_id: fact.vv_id.clone(),
                media_path: fact.media_path,
                service: chosen.as_ref().and_then(|c| c.0.clone()).or(lineage_service),
                media_id: chosen.and_then(|c| c.1),
                hash: row.as_ref().and_then(|r| r.hash.clone()),
                created_at_ms: fact.created_at_ms,
            };
            out.insert(fact.vv_id, (identity, row));
        }
    }
    Ok(out)
}

/// Identities of items whose library row is gone (decision removal-check): the key from their
/// `media_source_identity` rows and `sb_item.hash`, `media_path` null, created 0.
pub fn read_gone_identities(port: &dyn StorePort, ids: &[String], rows: &HashMap<String, ItemRow>) -> Result<BTreeMap<String, ItemIdentity>, SbError> {
    let mut out = BTreeMap::new();
    for batch in ids.chunks(LADDER_BATCH) {
        let (sql, params) = identity_request("", batch);
        let sources = source_rows(&mut port.read(&sql, params)?);
        let mut by_item: HashMap<String, Vec<(Option<String>, Option<String>)>> = HashMap::new();
        for (item, service, media_id) in sources {
            if let Some(item) = item {
                by_item.entry(item).or_default().push((service, media_id));
            }
        }
        for id in batch {
            let chosen = preferred(&by_item.remove(id).unwrap_or_default(), None);
            out.insert(id.clone(), ItemIdentity {
                item_id: id.clone(),
                media_path: None,
                service: chosen.as_ref().and_then(|c| c.0.clone()),
                media_id: chosen.and_then(|c| c.1),
                hash: rows.get(id).and_then(|r| r.hash.clone()),
                created_at_ms: 0,
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::ScriptPort;

    fn source(item: &str, hash: Option<&str>, service: Option<(&str, &str)>, path: Option<&str>) -> SourceIdentity {
        SourceIdentity {
            item_id: item.into(),
            hash: hash.map(str::to_owned),
            service: service.map(|s| s.0.to_owned()),
            media_id: service.map(|s| s.1.to_owned()),
            media_path: path.map(str::to_owned),
        }
    }

    fn h(c: char) -> String {
        c.to_string().repeat(64)
    }

    /// A port that answers the ladder's statements from tables.
    fn port() -> ScriptPort {
        let library = json!({
            "lib-a": ["lib-a", "available", 10], "lib-b": ["lib-b", "available", 20], "lib-c": ["lib-c", "missing", 5],
            "lib-d": ["lib-d", "available", 30], "lib-e": ["lib-e", "available", 30], "lib-p": ["lib-p", "available", 40],
            "lib-q": ["lib-q", "available", 50],
        });
        ScriptPort::new(move |sql: &str, params: &Value| -> Vec<Value> {
            if sql == LIBRARY_ROWS_SQL {
                let rows: Vec<Value> = params["ids"].as_array().unwrap().iter().filter_map(|id| library.get(id.as_str().unwrap()).cloned()).collect();
                return vec![json!(rows)];
            }
            if sql == HASH_ROWS_SQL {
                let table = [("lib-b", h('b')), ("lib-c", h('c')), ("lib-d", h('c')), ("gone-1", h('g'))];
                let wanted: Vec<&str> = params["hashes"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
                let rows: Vec<Value> = table.iter().filter(|(_, hash)| wanted.contains(&hash.as_str())).map(|(id, hash)| json!([id, hash])).collect();
                return vec![json!(rows)];
            }
            if sql == SOURCE_ROWS_SQL {
                let table = [("~youtube__v1", json!(["youtube", "v1", "lib-d"])), ("~instagram__p9", json!(["instagram", "p9", "lib-e"]))];
                let wanted: Vec<&str> = params["keys"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
                return vec![json!(table.iter().filter(|(k, _)| wanted.contains(k)).map(|(_, row)| row.clone()).collect::<Vec<_>>())];
            }
            if sql == PATH_ROWS_SQL {
                let table = [
                    json!(["lib-p", r"\\?\X:\Media\P.jpg", "available", 40]),
                    json!(["lib-q", r"Y:\Media\twin.jpg", "available", 50]),
                    json!(["lib-a", r"y:/media/twin.jpg", "available", 10]),
                ];
                let wanted: Vec<String> = params["bound"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()[1..].to_owned()).collect();
                let rows: Vec<Value> = table.iter().filter(|row| wanted.contains(&row[1].as_str().unwrap().to_lowercase())).cloned().collect();
                return vec![Value::Null, json!(rows)];
            }
            panic!("unexpected statement {sql}");
        })
    }

    fn run(sources: &[SourceIdentity], prefixes: &[PathPrefix]) -> Vec<Mapping> {
        let refs: Vec<&SourceIdentity> = sources.iter().collect();
        map_batch(&port(), &refs, prefixes).unwrap()
    }

    #[test]
    fn wp0364_ladder_precedence() {
        // Each rung alone.
        let alone = run(&[
            source("lib-a", None, None, None),
            source("old-1", Some(&h('b')), None, None),
            source("old-2", None, Some(("instagram", "p9")), None),
            source("old-3", None, None, Some(r"X:\media\p.JPG")),
            source("old-4", Some(&h('z')), Some(("tiktok", "none")), Some(r"X:\nowhere.jpg")),
        ], &[]);
        let got: Vec<(Option<&str>, Option<Rung>)> = alone.iter().map(|m| (m.target.as_deref(), m.rung)).collect();
        assert_eq!(got, [
            (Some("lib-a"), Some(Rung::ItemId)), (Some("lib-b"), Some(Rung::Hash)), (Some("lib-e"), Some(Rung::Source)),
            (Some("lib-p"), Some(Rung::Path)), (None, None),
        ]);
        // item_id wins over hash over source over path; a sb_item hash whose library row is gone does not count.
        let order = run(&[
            source("lib-a", Some(&h('b')), Some(("youtube", "v1")), Some(r"X:\media\p.jpg")),
            source("old-5", Some(&h('b')), Some(("youtube", "v1")), None),
            source("old-6", Some(&h('g')), Some(("youtube", "v1")), None),
            source("old-7", None, None, Some(r"W:\Media\P.jpg")),
        ], &[PathPrefix { from: "W:".into(), to: "X:".into() }]);
        assert_eq!(order[0].rung, Some(Rung::ItemId));
        assert_eq!((order[1].target.as_deref(), order[1].rung), (Some("lib-b"), Some(Rung::Hash)));
        assert_eq!((order[2].target.as_deref(), order[2].rung), (Some("lib-d"), Some(Rung::Source)), "gone-1 has no library row");
        assert_eq!((order[3].target.as_deref(), order[3].rung), (Some("lib-p"), Some(Rung::Path)), "prefix change applied");
    }

    #[test]
    fn wp0364_ladder_ambiguous_and_disagreement() {
        let maps = run(&[
            // Hash c: lib-c (missing, oldest) and lib-d (available): available first.
            source("old-1", Some(&h('c')), None, None),
            // Path twin: lib-q (created 50) and lib-a (created 10), both available: the oldest.
            source("old-2", None, None, Some(r"y:\media\TWIN.jpg")),
            // item_id lib-a, but the hash rung would pick lib-b.
            source("lib-a", Some(&h('b')), None, None),
            // Agreement: no disagreement.
            source("lib-b", Some(&h('b')), None, None),
        ], &[]);
        assert_eq!((maps[0].target.as_deref(), maps[0].ambiguous), (Some("lib-d"), true));
        assert_eq!((maps[1].target.as_deref(), maps[1].ambiguous), (Some("lib-a"), true));
        assert_eq!(maps[2].disagreement, Some((Rung::Hash, "lib-b".into())));
        assert!(!maps[2].ambiguous);
        assert_eq!(maps[3].disagreement, None);
        assert_eq!(Rung::ALL.map(Rung::as_str), ["item_id", "hash", "source", "path"]);
    }
}
