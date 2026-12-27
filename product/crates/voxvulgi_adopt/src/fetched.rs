//! WP-0367 (decisions capture-sequence, fetched-rows, registration; VV-0367-TD-014 onward): the
//! capture steps of one fetched Sourcebook picture and its `sb_fetched` row.
//!
//! S1 the part from the bytes, S3 the known check by `idx_sb_item_hash` with the library item's
//! `file_status`, S4 one save {`fetch.capture` line, row pending}, S5 the hard link; after the
//! engine's own transaction, S7 one save {`item.hash` line and `sb_item.hash`, rows registered} and
//! S8 the part removed. Every plan is built before the save is asked for: the save's closure only
//! hands the prepared plan over, so no file, hash, network or engine call runs inside the save gate.
//! A save that stays BUSY after three retries, or fails, answers the stop "not saved" and leaves the
//! part for the next start's repair.

use std::collections::BTreeMap;
use std::io::{self, Read};
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use voxvulgi_annotations::{check_chunk_bytes, draft, plan_hashes_set, ItemIdentity, ItemRow, PlanOutcome, SaveContext, WritePlan, READ_ITEMS_SQL};
use voxvulgi_handoff::capture::{self, Files, Place, StdFiles, STAGING_DIR};
use voxvulgi_handoff::LINK_UNSUPPORTED_CODES;
use voxvulgi_kernel::fetch::{CaptureInput, CaptureStep, Captured, FetchStop, SkipReason, StopReason};
use voxvulgi_kernel::store_ext::{read_at, read_last};
use voxvulgi_kernel::{CancelFlag, EntryKind, ErrorCode, SbError, StorePort};

use crate::plans::{adopt_plan, merge_plans, AdoptRow};
use crate::rows::normal_item_id;
use crate::run::AdoptHost;

/// The command the capture saves name.
pub const COMMAND: &str = "sourcebook.fetch.start";
/// Free bytes that must stay on the data folder's and the database folder's disks (decision limits).
pub const DATA_FREE_MIN: u64 = 25_000_000_000;
pub const DB_FREE_MIN: u64 = 20_000_000_000;
/// BUSY answers of the save gate retried per save.
pub const SAVE_BUSY_RETRIES: u32 = 3;
/// Library statuses of an item the operator removed (the engine's item_admission rule).
pub const REMOVED_STATUSES: [&str; 2] = ["operator_deleted", "delete_pending"];
const TABLE: &str = "sb_fetched";

/// The fetched-capture table and its indexes, after the walks tables in the schema step.
pub const FETCH_SCHEMA: &[&str] = &[
    "DEFINE TABLE IF NOT EXISTS sb_fetched TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_fetched_state ON sb_fetched FIELDS state;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_fetched_scrape ON sb_fetched FIELDS scrape_id;",
    "DEFINE INDEX IF NOT EXISTS idx_sb_fetched_job ON sb_fetched FIELDS job_id;",
    "DEFINE TABLE IF NOT EXISTS sb_home TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
    "DEFINE TABLE IF NOT EXISTS sb_home_move TYPE NORMAL SCHEMALESS PERMISSIONS NONE;",
];

/// The conditional commit of whole `sb_fetched` rows: the links, ids and reason are sent with a `~`
/// prefix and stored through `string::slice($v, 1)`, so no text is stored typed (VV-0365-TD-019).
/// WP-0372: `store_path` too, through `voxvulgi_kernel::text_merge!`.
pub const FETCH_COMMIT_SQL: &str = concat!("LET $current = $rows.map(|$r| (SELECT VALUE rev FROM ONLY type::record('sb_fetched', $r.key)) ?? 0); IF $current == $rows.map(|$r| $r.expected_rev) { FOR $r IN $rows { UPSERT type::record('sb_fetched', $r.key) MERGE ", voxvulgi_kernel::text_merge!(), " RETURN NONE; UPDATE type::record('sb_fetched', $r.key) SET picture_link = string::slice($r.text.picture_link, 1), page_link = string::slice($r.text.page_link, 1), source_id = string::slice($r.text.source_id, 1), source_url = string::slice($r.text.source_url, 1), job_id = string::slice($r.text.job_id, 1), reason = IF $r.text.reason != NONE { string::slice($r.text.reason, 1) } ELSE { NULL } RETURN NONE; }; }; RETURN $current;");
/// Rows by fetch id; by scrape id (idx_sb_fetched_scrape); pending rows (idx_sb_fetched_state).
pub const ROWS_SQL: &str = "SELECT * FROM $ids.map(|$i| type::record('sb_fetched', $i)) WHERE fetch_id != NONE;";
pub const SCRAPE_ROWS_SQL: &str = "SELECT * FROM sb_fetched WHERE scrape_id IN $ids;";
pub const PENDING_SQL: &str = "SELECT * FROM sb_fetched WHERE state = 'pending' LIMIT $limit;";
/// The known check (idx_sb_item_hash): the sb_item rows of the hash, then their library items.
pub const KNOWN_SQL: &str = "SELECT item_id, removed FROM sb_item WHERE hash = $hash;\nSELECT store_path, pending FROM type::record('sb_home', $hash);\nLET $known = SELECT VALUE item_id FROM sb_item WHERE hash = $hash;\nSELECT vv_id, file_status FROM $known.map(|$i| type::record('library_item', $i)) WHERE vv_id != NONE;";
/// Library items by lowercase media path (idx_vv_library_import_path), paths sent `~`-prefixed.
pub const PATH_SQL: &str = "LET $paths = $bound.map(|$path| string::slice($path, 1));\nSELECT vv_id, media_path, file_status FROM library_item WHERE media_path.?.lowercase() IN $paths;";

fn item_id_opt<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(d)?.map(|id| normal_item_id(&id)))
}

fn text_or_empty<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
}

/// One `sb_fetched:<fetch_id>` row (interface.adopt.sb_fetched).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FetchedRow {
    pub fetch_id: String,
    pub scrape_id: String,
    /// pending | stored | registered | second_find | dropped
    pub state: String,
    /// stored | second_find
    pub how: String,
    #[serde(rename = "type")]
    pub file_type: String,
    pub size: u64,
    /// `<shard or bucket>/<scrape id>.<type>`, relative to the data root.
    pub store_path: String,
    #[serde(deserialize_with = "text_or_empty")]
    pub picture_link: String,
    #[serde(deserialize_with = "text_or_empty")]
    pub page_link: String,
    #[serde(deserialize_with = "text_or_empty")]
    pub source_id: String,
    #[serde(deserialize_with = "text_or_empty")]
    pub source_url: String,
    #[serde(deserialize_with = "text_or_empty")]
    pub job_id: String,
    pub event_id: Option<String>,
    pub reason: Option<String>,
    #[serde(deserialize_with = "item_id_opt")]
    pub item_id: Option<String>,
    /// The save of the row's last `fetch.capture` or `fetch.second` line.
    pub save_id: String,
    pub rev: u64,
    pub field_save: BTreeMap<String, String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl FetchedRow {
    /// The journal key `{fetch_id, scrape_id}`.
    pub fn key(&self) -> Map<String, Value> {
        [("fetch_id", &self.fetch_id), ("scrape_id", &self.scrape_id)].into_iter().map(|(k, v)| (k.to_owned(), json!(v))).collect()
    }

    /// The after value of a `fetch.capture` or `fetch.second` line.
    pub fn after(&self, kind: EntryKind) -> Value {
        let mut after = json!({
            "type": self.file_type, "size": self.size, "picture_link": self.picture_link, "page_link": self.page_link, "source_id": self.source_id,
            "source_url": self.source_url, "job_id": self.job_id, "event_id": self.event_id, "reason": self.reason,
        });
        if kind == EntryKind::FetchSecond {
            after["item_id"] = json!(self.item_id);
        } else {
            after["store_path"] = json!(self.store_path);
        }
        after
    }
}

/// A journal line of a kind in `EntryKind::FETCH_KINDS`, built by the host from its journal line.
#[derive(Debug, Clone, PartialEq)]
pub struct FetchLine {
    pub seq: u64,
    pub kind: EntryKind,
    pub key: Map<String, Value>,
    pub after: Value,
    pub save_id: String,
}

/// Lowercase hex SHA-256 of `<picture link>\n<scrape id>`; the link is hashed as given.
pub fn fetch_id(picture_link: &str, scrape_id: &str) -> String {
    hex::encode(Sha256::digest(format!("{picture_link}\n{scrape_id}").as_bytes()))
}

/// `std::fs::canonicalize(data_root)` joined with the current relative home, rendered with
/// `to_string_lossy`: the media_path finalize_guarded stores for that file (it canonicalises the
/// existing file); also when the final name is missing.
pub fn store_media_path(data_root: &Path, scrape_id: &str, file_type: &str) -> io::Result<String> {
    let path = voxvulgi_handoff::filing::resolve(data_root, scrape_id, file_type)?;
    Ok(std::fs::canonicalize(data_root)?.join(path.strip_prefix(data_root).map_err(io::Error::other)?).to_string_lossy().into_owned())
}

pub(crate) fn relative_home(root: &Path, hash: &str, ext: &str) -> io::Result<String> {
    let path = voxvulgi_handoff::filing::resolve(root, hash, ext)?;
    relative_name(root, &path)
}

fn relative_name(root: &Path, path: &Path) -> io::Result<String> {
    Ok(path.strip_prefix(root).map_err(io::Error::other)?.to_string_lossy().replace('\\', "/"))
}

pub(crate) fn stop(reason: StopReason, sentence: impl Into<String>) -> FetchStop {
    FetchStop { reason, host: String::new(), wake_at_ms: None, rule: None, sentence: sentence.into() }
}

fn not_saved(error: &SbError) -> Captured {
    Captured::Stopped(stop(StopReason::NotSaved, format!("Sourcebook could not record a fetched picture ({}); the picture is kept for the next start's check.", error.message)))
}

fn skipped(reason: SkipReason, sentence: &str) -> Captured {
    Captured::Skipped { reason, sentence: sentence.to_owned() }
}

/// The disk stop: free space on both disks at least the floors; an unknown size counts as below.
fn disk_stop(host: &dyn AdoptHost) -> Option<FetchStop> {
    for (path, floor, what) in [(host.data_root(), DATA_FREE_MIN, "data folder"), (host.app_data(), DB_FREE_MIN, "database folder")] {
        match host.free_bytes(&path) {
            Some(free) if free >= floor => {}
            Some(free) => return Some(stop(StopReason::DiskLow, format!("The Sourcebook {what}'s disk has {free} bytes free; collecting stops below {floor}."))),
            None => return Some(stop(StopReason::DiskLow, format!("The free space on the Sourcebook {what}'s disk cannot be read; collecting stops (at least {floor} bytes must stay free)."))),
        }
    }
    None
}

pub(crate) fn rows_by_id(port: &dyn StorePort, ids: &[String]) -> Result<Vec<FetchedRow>, SbError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    read_at(port, ROWS_SQL, json!({"ids": ids}), 0)
}

pub(crate) fn rows_by_scrape(port: &dyn StorePort, scrape_ids: &[String]) -> Result<Vec<FetchedRow>, SbError> {
    read_at(port, SCRAPE_ROWS_SQL, json!({"ids": scrape_ids}), 0)
}

/// At most `limit` rows in state pending (idx_sb_fetched_state).
pub fn pending_rows(port: &dyn StorePort, limit: usize) -> Result<Vec<FetchedRow>, SbError> {
    read_at(port, PENDING_SQL, json!({"limit": limit}), 0)
}

#[derive(Deserialize)]
struct HashRow {
    #[serde(default)]
    item_id: Option<String>,
    #[serde(default)]
    removed: Option<bool>,
}

#[derive(Deserialize)]
struct LibraryRow {
    vv_id: String,
    #[serde(default)]
    media_path: Option<String>,
    #[serde(default)]
    file_status: Option<String>,
}

fn removed_status(row: &LibraryRow) -> bool {
    row.file_status.as_deref().is_some_and(|s| REMOVED_STATUSES.contains(&s))
}

/// The S3 known check: `Some((item id, removed by the operator))` when an sb_item row holds the hash
/// and its library item exists (or the item is marked removed); None for an unknown picture.
fn known(port: &dyn StorePort, scrape_id: &str, home: &str) -> Result<Option<(String, bool)>, SbError> {
    let mut results = port.read(KNOWN_SQL, json!({"hash": scrape_id}))?;
    if let Some(record) = results.get(1).and_then(|v| v.get(0)) {
        if !record["pending"].is_null() || record["store_path"].as_str() != Some(home) {
            return Err(SbError::invalid_input("The picture is being filed or its recorded home is missing. Check filing before recapturing."));
        }
    }
    let decode = |e: serde_json::Error| voxvulgi_kernel::store_ext::decode(&e.to_string());
    let hashed: Vec<HashRow> = serde_json::from_value(results.first_mut().map(Value::take).unwrap_or_else(|| json!([]))).map_err(decode)?;
    let library: Vec<LibraryRow> = serde_json::from_value(results.pop().filter(|v| v.is_array()).unwrap_or_else(|| json!([]))).map_err(decode)?;
    if let Some(row) = library.iter().find(|r| !removed_status(r)) {
        return Ok(Some((normal_item_id(&row.vv_id), false)));
    }
    if let Some(row) = library.first() {
        return Ok(Some((normal_item_id(&row.vv_id), true)));
    }
    Ok(hashed.iter().find(|r| r.removed == Some(true)).map(|r| (normal_item_id(r.item_id.as_deref().unwrap_or_default()), true)))
}

/// The library item whose media_path is exactly `store_media_path(data root, scrape id, type)`:
/// `(item id, removed by the operator)` (decision registration).
pub(crate) fn item_at_store_path(host: &dyn AdoptHost, scrape_id: &str, file_type: &str) -> Result<Option<(String, bool)>, SbError> {
    let path = store_media_path(&host.data_root(), scrape_id, file_type).map_err(|e| SbError::new(ErrorCode::StoreUnavailable, format!("The Sourcebook data folder cannot be read ({e}).")))?;
    let rows: Vec<LibraryRow> = read_last(host.port(), PATH_SQL, json!({"bound": [format!("~{}", path.to_lowercase())]}))?;
    Ok(rows.into_iter().find(|r| r.media_path.as_deref() == Some(path.as_str())).map(|r| (normal_item_id(&r.vv_id), removed_status(&r))))
}

/// A save context of the capture saves (actor `voxvulgi`).
pub(crate) fn context(host: &dyn AdoptHost, purpose: &str) -> SaveContext {
    let ids = host.new_ids(2);
    let op_hash = hex::encode(Sha256::digest(format!("{purpose}\n{}", ids[1]).as_bytes()));
    SaveContext { save_id: ids[0].clone(), op_id: ids[1].clone(), op_hash, actor: "voxvulgi".into(), actor_verified: true, at_ms: host.now_ms() }
}

/// Whole rows (with the lines given) under [`FETCH_COMMIT_SQL`]; `(row, expected rev)` each.
pub(crate) fn fetch_plan(rows: &[(FetchedRow, u64)], entries: Vec<voxvulgi_kernel::EntryDraft>) -> Result<PlanOutcome, SbError> {
    check_chunk_bytes(&entries)?;
    let guard = |text: &str| format!("~{text}");
    let params: Vec<Value> = rows.iter().map(|(row, expected)| {
        let mut fields = serde_json::to_value(row).unwrap_or_default();
        for text in ["picture_link", "page_link", "source_id", "source_url", "job_id", "reason"] {
            if let Some(map) = fields.as_object_mut() {
                map.remove(text);
            }
        }
        let mut text = json!({
            "picture_link": guard(&row.picture_link), "page_link": guard(&row.page_link), "source_id": guard(&row.source_id),
            "source_url": guard(&row.source_url), "job_id": guard(&row.job_id),
        });
        if let Some(reason) = &row.reason {
            text["reason"] = json!(guard(reason));
        }
        voxvulgi_kernel::text::split_text(&mut fields, &mut text);
        json!({"key": row.fetch_id, "expected_rev": expected, "fields": fields, "text": text})
    }).collect();
    let expected = rows.iter().map(|(row, expected)| (row.fetch_id.clone(), *expected)).collect();
    Ok(PlanOutcome::Planned(WritePlan { entries, commit_sql: FETCH_COMMIT_SQL, params: json!({ "rows": params }), expected }))
}

/// One save of a plan prepared before the gate is asked for: the closure only hands it over. BUSY
/// is retried [`SAVE_BUSY_RETRIES`] times after its retry_after_ms.
pub(crate) fn save_prepared(host: &dyn AdoptHost, ctx: &SaveContext, items: usize, prepared: PlanOutcome) -> Result<(), SbError> {
    if !matches!(prepared, PlanOutcome::Planned(_)) {
        return Ok(());
    }
    let mut busy = 0;
    loop {
        match host.save(COMMAND, &ctx.op_id, items, &CancelFlag::new(), &mut || Ok(prepared.clone())) {
            Err(e) if e.code == ErrorCode::Busy && busy < SAVE_BUSY_RETRIES => {
                busy += 1;
                std::thread::sleep(Duration::from_millis(e.retry_after_ms.unwrap_or(250)));
            }
            other => return other.map(|_| ()),
        }
    }
}

/// The row a capture writes: `state` and `how`, the store path, the facts of the input.
fn row_of(input: &CaptureInput<'_>, file_type: &str, state: &str, item_id: Option<String>, store_path: String) -> FetchedRow {
    let second = state == "second_find";
    FetchedRow {
        fetch_id: fetch_id(input.picture_link, input.scrape_id), scrape_id: input.scrape_id.to_owned(), state: state.into(),
        how: if second { "second_find" } else { "stored" }.into(), file_type: file_type.into(), size: input.bytes.len() as u64,
        store_path, picture_link: input.picture_link.into(),
        page_link: input.page_link.into(), source_id: input.source_id.into(), source_url: input.source_url.into(), job_id: input.job_id.into(), item_id, event_id: input.event_id.map(str::to_owned),
        ..FetchedRow::default()
    }
}

/// The line-writing save of S3 or S4: the row at rev + 1 with one line, its save id in `field_save`.
/// Answers the save id; when the stored row already is that state of this link, its save id and
/// no save (nothing added).
fn save_with_line(host: &dyn AdoptHost, existing: Option<&FetchedRow>, mut row: FetchedRow, kind: EntryKind) -> Result<String, SbError> {
    let field = kind.field().unwrap_or_default();
    if let Some(current) = existing.filter(|c| c.state == row.state && c.field_save.contains_key(field) && c.after(kind) == row.after(kind)) {
        return Ok(current.save_id.clone());
    }
    let ctx = context(host, kind.as_str());
    let expected = existing.map_or(0, |c| c.rev);
    row.rev = expected + 1;
    row.save_id = ctx.save_id.clone();
    row.field_save = existing.map(|c| c.field_save.clone()).unwrap_or_default();
    row.field_save.insert(field.to_owned(), ctx.save_id.clone());
    row.created_at_ms = existing.map_or(ctx.at_ms, |c| c.created_at_ms);
    row.updated_at_ms = ctx.at_ms;
    let line = draft(kind, row.key(), row.rev, row.after(kind), &ctx);
    let plan = fetch_plan(&[(row, expected)], vec![line])?;
    save_prepared(host, &ctx, 1, plan)?;
    Ok(ctx.save_id)
}

/// S1 to S5 (S3's save and part removal for a known picture).
pub fn place(host: &dyn AdoptHost, input: &CaptureInput<'_>, observe: &dyn Fn(CaptureStep)) -> Result<Captured, String> {
    place_with(&StdFiles, host, input, observe)
}

/// [`place`] over the given file layer (tests count and fail its calls).
pub fn place_with(files: &dyn Files, host: &dyn AdoptHost, input: &CaptureInput<'_>, observe: &dyn Fn(CaptureStep)) -> Result<Captured, String> {
    let root = host.data_root();
    if let Some(stop) = disk_stop(host) {
        return Ok(Captured::Stopped(stop));
    }
    let Some(file_type) = capture::picture_type(input.bytes) else {
        return Ok(skipped(SkipReason::NotAPicture, "The answer is not a jpg, png, gif, webp, bmp, tif, avif or heic picture; nothing was written."));
    };
    // S1
    match capture::write_part_with(files, &root, input.scrape_id, input.bytes, &|| observe(CaptureStep::PartHalfWritten)) {
        Ok(_) => observe(CaptureStep::PartWritten),
        Err(e) if e.kind() == io::ErrorKind::InvalidInput => return Err("the picture's bytes do not hash to its scrape id".into()),
        Err(e) => return Ok(Captured::Stopped(stop(StopReason::Failed, format!("Sourcebook could not write a fetched picture to its staging folder ({e})."))))
    }
    let read_failed = |e: SbError| Captured::Stopped(stop(StopReason::Failed, format!("Sourcebook could not read its records ({}); the picture is kept for the next start's check.", e.message)));
    let port = host.port();
    let existing = match rows_by_id(port, &[fetch_id(input.picture_link, input.scrape_id)]) {
        Ok(mut rows) => rows.pop(),
        Err(e) => return Ok(read_failed(e)),
    };
    // S3
    // Keep a move from finishing between reading the home and saving this link.
    let (guard, path) = match voxvulgi_handoff::filing::locked_path(&root, input.scrape_id, file_type) {
        Ok(pair) => pair,
        Err(e) => return Ok(Captured::Stopped(stop(StopReason::StoreConflict, format!("Cannot resolve the picture home ({e}).")))),
    };
    let home = relative_name(&root, &path).map_err(|e| e.to_string())?;
    match known(port, input.scrape_id, &home) {
        Err(e) => return Ok(read_failed(e)),
        Ok(Some((_, true))) => {
            drop(guard);
            let _ = capture::remove_part_with(files, &root, input.scrape_id);
            observe(CaptureStep::PartRemoved);
            return Ok(skipped(SkipReason::RemovedByOperator, "The operator removed this picture from the library; it is not stored again."));
        }
        Ok(Some((item_id, false))) => {
            if path.is_file() && !matches!(voxvulgi_handoff::sha256_file(&path, &|| false), Ok((ref hash, _)) if hash == input.scrape_id) {
                return Ok(Captured::Stopped(stop(StopReason::StoreConflict, "The stored picture no longer matches its name.")));
            }
            let keep = existing.as_ref().filter(|r| matches!(r.state.as_str(), "registered" | "second_find"));
            if keep.is_none() {
                let row = row_of(input, file_type, "second_find", Some(item_id.clone()), home);
                if let Err(e) = save_with_line(host, existing.as_ref(), row, EntryKind::FetchSecond) {
                    return Ok(not_saved(&e));
                }
            }
            drop(guard);
            observe(CaptureStep::SecondFindSaved);
            let _ = capture::remove_part_with(files, &root, input.scrape_id);
            observe(CaptureStep::PartRemoved);
            return Ok(Captured::SecondFind { item_id });
        }
        Ok(None) => {}
    }
    // S4
    let save_id = match save_with_line(host, existing.as_ref(), row_of(input, file_type, "pending", None, home), EntryKind::FetchCapture) {
        Ok(save_id) => save_id,
        Err(e) => return Ok(not_saved(&e)),
    };
    drop(guard);
    observe(CaptureStep::LineSaved);
    // S5
    let sentence = match capture::place_part_with(files, &root, input.scrape_id, file_type) {
        Place::Linked | Place::AlreadyEqual => {
            observe(CaptureStep::Placed);
            let path = voxvulgi_handoff::filing::resolve(&root, input.scrape_id, file_type).map_err(|e| e.to_string())?;
            return Ok(Captured::Placed { path, save_id });
        }
        Place::Conflict => return Ok(Captured::Stopped(stop(StopReason::StoreConflict, "A stored picture's bytes differ from its name; the store may be damaged. Nothing was overwritten."))),
        Place::NotLinkable(code) if LINK_UNSUPPORTED_CODES.contains(&code) => {
            format!("The Sourcebook data folder's disk cannot hard-link this picture (OS error {code}); move the data folder to an NTFS disk.")
        }
        Place::NotLinkable(code) => format!("The picture could not be stored in the Sourcebook data folder (OS error {code}); it is kept for the next start's check."),
        Place::NoPart => "The fetched picture's staging part was gone before it was stored; it is fetched again next time.".to_owned(),
    };
    Ok(Captured::Stopped(stop(StopReason::Failed, sentence)))
}

/// The S7 plan: the item's `item.hash` (annotations' item-hash plan, as register_by_hash) and the
/// row of `fetch_id` plus every stored row of the scrape id registered with `item_id` (no line).
pub(crate) fn settle_plan(host: &dyn AdoptHost, fetch_id: &str, scrape_id: &str, item_id: &str, ctx: &SaveContext) -> Result<PlanOutcome, SbError> {
    let port = host.port();
    let identity = host.identities(&[item_id.to_owned()])?.into_iter().next()
        .unwrap_or(ItemIdentity { item_id: item_id.to_owned(), media_path: None, service: None, media_id: None, hash: None, created_at_ms: 0 });
    let item_row: Option<ItemRow> = read_last::<Vec<ItemRow>>(port, READ_ITEMS_SQL, json!({"item_ids": [item_id]}))?.into_iter().next();
    let hash = plan_hashes_set(&[(identity, item_row, scrape_id.to_owned())], ctx)?;
    let rows: Vec<AdoptRow> = rows_by_scrape(port, &[scrape_id.to_owned()])?.into_iter()
        .filter(|r| (r.fetch_id == fetch_id || r.state == "stored") && (r.state != "registered" || r.item_id.as_deref() != Some(item_id)))
        .map(|r| AdoptRow { table: TABLE, key: r.fetch_id.clone(), expected_rev: r.rev, fields: json!({"state": "registered", "item_id": item_id, "rev": r.rev + 1, "updated_at_ms": ctx.at_ms}), text: None })
        .collect();
    merge_plans(vec![hash, adopt_plan(Vec::new(), rows, json!({}))?], json!({}))
}

/// S7 and S8 after the engine's transaction committed: one save, then the part removed. A failed
/// save answers Stopped "not saved" and leaves the part.
pub fn settle(host: &dyn AdoptHost, input: &CaptureInput<'_>, save_id: &str, item_id: &str, observe: &dyn Fn(CaptureStep)) -> Result<Captured, String> {
    let item_id = normal_item_id(item_id);
    let ctx = context(host, "settle");
    let saved = settle_plan(host, &fetch_id(input.picture_link, input.scrape_id), input.scrape_id, &item_id, &ctx).and_then(|plan| save_prepared(host, &ctx, 2, plan));
    if let Err(e) = saved {
        return Ok(not_saved(&e));
    }
    observe(CaptureStep::RowsSaved);
    let root = host.data_root();
    let _ = capture::remove_part(&root, input.scrape_id);
    observe(CaptureStep::PartRemoved);
    let file_type = capture::picture_type(input.bytes).unwrap_or(input.type_hint);
    let path = voxvulgi_handoff::filing::resolve(&root, input.scrape_id, file_type).map_err(|e| e.to_string())?;
    Ok(Captured::Placed { path, save_id: save_id.to_owned() })
}

/// A row's state set (with its reason) under [`FETCH_COMMIT_SQL`] without a line.
pub(crate) fn state_plan(row: &FetchedRow, state: &str, reason: &str, at_ms: i64) -> Result<PlanOutcome, SbError> {
    let mut next = row.clone();
    (next.state, next.reason, next.rev, next.updated_at_ms) = (state.to_owned(), Some(reason.to_owned()), row.rev + 1, at_ms);
    fetch_plan(&[(next, row.rev)], Vec::new())
}

/// The engine refused: the row stored (dropped when the operator removed the item) with the
/// reason, then the part removed; the crawl goes on.
pub fn refused(host: &dyn AdoptHost, input: &CaptureInput<'_>, save_id: &str, reason: &str, removed_by_operator: bool) -> Result<Captured, String> {
    let fid = fetch_id(input.picture_link, input.scrape_id);
    let file_type = capture::picture_type(input.bytes).unwrap_or(input.type_hint);
    let ctx = context(host, "refused");
    let home = relative_home(&host.data_root(), input.scrape_id, file_type).map_err(|e| e.to_string())?;
    let saved = rows_by_id(host.port(), &[fid]).and_then(|mut rows| {
        let row = rows.pop().unwrap_or_else(|| FetchedRow { save_id: save_id.to_owned(), ..row_of(input, file_type, "pending", None, home) });
        let state = if removed_by_operator { "dropped" } else { "stored" };
        save_prepared(host, &ctx, 1, state_plan(&row, state, reason, ctx.at_ms)?)
    });
    if let Err(e) = saved {
        return Ok(not_saved(&e));
    }
    let _ = capture::remove_part(&host.data_root(), input.scrape_id);
    Ok(if removed_by_operator {
        skipped(SkipReason::RemovedByOperator, "The operator removed this picture from the library; it is not registered again.")
    } else {
        Captured::Skipped { reason: SkipReason::NotRegistered, sentence: format!("not registered: {reason}") }
    })
}

/// Whether a Sourcebook fetch may start: the host's saves state, binding and capture check
/// (`capture_ready`), `.staging` made and writable (no probe file), then the disk stop.
pub fn ready(host: &dyn AdoptHost) -> Result<(), FetchStop> {
    host.capture_ready().map_err(|e| stop(StopReason::NotSaved, e.message))?;
    let staging = host.data_root().join(STAGING_DIR);
    let writable = std::fs::create_dir_all(&staging).is_ok() && std::fs::metadata(&staging).is_ok_and(|m| m.is_dir() && !m.permissions().readonly());
    if !writable {
        return Err(stop(StopReason::NotSaved, "The Sourcebook data folder's staging folder cannot be written; check the data folder, then start again."));
    }
    disk_stop(host).map_or(Ok(()), Err)
}

/// The first bytes of a part (its picture type), at most 64 KiB.
pub(crate) fn part_head(data_root: &Path, scrape_id: &str) -> io::Result<Vec<u8>> {
    let mut head = Vec::new();
    std::fs::File::open(capture::part_path(data_root, scrape_id))?.take(65_536).read_to_end(&mut head)?;
    Ok(head)
}
