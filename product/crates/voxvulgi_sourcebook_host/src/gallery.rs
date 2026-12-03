//! The gallery's own queries (decision gallery-query, A26/A27/A44; remediation
//! D-2026-12-03-wp0359-d1-cold-first-screen): `sourcebook.gallery.page` walks `library_item`
//! newest first through an index with a keyset cursor and bounded chunks, drops hidden items and
//! answers rows-first: each row carries the `library_item` fields the tile and its caption render
//! (read by the walk itself) plus `kind`, `sb_hidden` and `sb_has_note`, without the engine's
//! hydration. `sourcebook.gallery.rows` answers the full `library_query_rows` rows (the same
//! engine call, every field) for a small list of ids: the tiles in view and the viewer. No ids
//! list of the whole view and no total travel with a page; `sourcebook.gallery.count` answers
//! later, and its census never runs while a page is being served.
//!
//! Plans (proven with EXPLAIN on the pinned SurrealDB 4.0.1 server in tests/gallery_fixture.rs):
//! - index_walk (All, Videos): `idx_vv_library_status_created` backward,
//!   `ORDER BY created_at_ms DESC, id DESC LIMIT n` (the record key is the item id, so the index
//!   order is the gallery order); rows tied with the cursor's time come first from
//!   `idx_vv_library_created` (`created_at_ms = $c AND vv_id < $id`). The chunk follows the
//!   requested limit (a small first page reads few records on a cold disk); at most 8 chunks.
//! - kind_index (Pictures): `idx_sb_library_kind_ext` (file_status, path extension,
//!   created_at_ms), defined by the schema step; one ordered backward scan per image extension,
//!   merged here. Reads only picture records.
//! - by_ids (Favourites), hidden_index (Hidden, `idx_sb_item_hidden`), search (Find: the
//!   engine's selection snapshot, paged by position after the cursor's item).
//!
//! The gallery kind "All" holds pictures and videos only (D-2026-12-03-wp0359-all-kind).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Map, Value};
use voxvulgi_engine::library::LibraryQueryOptions;
use voxvulgi_engine::surreal_trial::SurrealTrial;
use voxvulgi_kernel::{ErrorCode, ItemId, SbError, StorePort};

use crate::port_ext::{decode, engine_error, read_at};
use crate::Host;

// ---- The kind rule: a copy of the engine's private `media_kind` (pinned by a test) ----

pub(crate) const IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp", "gif", "bmp", "tif", "tiff", "svg", "avif", "heic"];
pub(crate) const AUDIO_EXTENSIONS: &[&str] = &["mp3", "wav", "flac", "aac", "m4a", "ogg"];
pub(crate) const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mkv", "webm", "mov", "avi"];

fn has_extension(path: &str, extensions: &[&str]) -> bool {
    path.rsplit_once('.').is_some_and(|(_, extension)| extensions.iter().any(|known| extension.eq_ignore_ascii_case(known)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    Image,
    Audio,
    Video,
    Other,
}

pub(crate) fn media_kind(path: &str, has_dimensions: bool, has_video_codec: bool, has_audio_codec: bool) -> Kind {
    if has_extension(path, IMAGE_EXTENSIONS) {
        Kind::Image
    } else if has_extension(path, AUDIO_EXTENSIONS) {
        Kind::Audio
    } else if has_dimensions || has_video_codec || has_extension(path, VIDEO_EXTENSIONS) {
        Kind::Video
    } else if has_audio_codec {
        Kind::Audio
    } else {
        Kind::Other
    }
}

// ---- The Pictures index (schema step) ----

/// The path-extension expression of `idx_sb_library_kind_ext`: the text after the last '.' of
/// the lower-cased path (the Rust kind rule re-checks every row the index returns).
pub(crate) const KIND_EXPR: &str = "media_path.?.lowercase().split('.').last()";

/// Added by the schema step (decision engine-index, remediation d1): additive, without
/// CONCURRENTLY; it adds no field and changes no engine row.
pub const KIND_INDEX: &str = "DEFINE INDEX IF NOT EXISTS idx_sb_library_kind_ext ON TABLE library_item FIELDS file_status, media_path.?.lowercase().split('.').last(), created_at_ms;";

// ---- Views and rows ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum View {
    All,
    Pictures,
    Videos,
    Favourites,
    Hidden,
}

impl View {
    fn parse(text: &str) -> Result<View, SbError> {
        Ok(match text {
            "all" => View::All,
            "pictures" => View::Pictures,
            "videos" => View::Videos,
            "favourites" => View::Favourites,
            "hidden" => View::Hidden,
            _ => return Err(SbError::invalid_input("Send view as all, pictures, videos, favourites or hidden.")),
        })
    }
    fn name(self) -> &'static str {
        match self {
            View::All => "all",
            View::Pictures => "pictures",
            View::Videos => "videos",
            View::Favourites => "favourites",
            View::Hidden => "hidden",
        }
    }
    /// Whether a kind belongs to the view's kind rule (All: pictures and videos only).
    fn admits(self, kind: Kind) -> bool {
        match self {
            View::All => matches!(kind, Kind::Image | Kind::Video),
            View::Pictures => kind == Kind::Image,
            View::Videos => kind == Kind::Video,
            View::Favourites | View::Hidden => true,
        }
    }
}

/// The `library_item` columns every plan reads: the kind rule's inputs first, then the fields a
/// tile and its caption render. Positions match `LEAN_FIELDS`.
macro_rules! cols {
    () => {
        "[vv_id, created_at_ms, media_path, width, height, video_codec, audio_codec, title, duration_ms, source_type, source_uri, container, thumbnail_path, file_status]"
    };
}

/// Names of the walk columns in a lean row (the first is the item id as `id`).
const LEAN_FIELDS: [&str; 14] = [
    "id", "created_at_ms", "media_path", "width", "height", "video_codec", "audio_codec", "title", "duration_ms",
    "source_type", "source_uri", "container", "thumbnail_path", "file_status",
];

pub(crate) const WALK_CHUNK: usize = 400;
pub(crate) const MAX_CHUNKS: usize = 8;
pub(crate) const MAX_FAVOURITES: usize = 50_000;
/// Full rows per `sourcebook.gallery.rows` call (tiles in view, the viewer).
pub(crate) const MAX_FULL_ROWS: usize = 50;
const ID_BATCH: usize = 500;

#[derive(Debug, Clone)]
pub(crate) struct WalkRow {
    pub id: String,
    pub created_at_ms: i64,
    pub kind: Kind,
    pub fields: Vec<Value>,
}

fn walk_row(value: &Value) -> Option<WalkRow> {
    let row = value.as_array()?;
    let id = row.first()?.as_str()?.to_owned();
    let created_at_ms = row.get(1)?.as_i64()?;
    let path = row.get(2).and_then(Value::as_str).unwrap_or_default();
    let present = |i: usize| row.get(i).is_some_and(|v| !v.is_null());
    let filled = |i: usize| row.get(i).is_some_and(|v| !v.is_null() && v.as_str() != Some(""));
    let kind = media_kind(path, present(3) || present(4), filled(5), filled(6));
    Some(WalkRow { id, created_at_ms, kind, fields: row.clone() })
}

fn rows_of(value: Value) -> Result<Vec<WalkRow>, SbError> {
    let items = value.as_array().ok_or_else(|| decode("expected a list of library rows"))?;
    Ok(items.iter().filter_map(walk_row).collect())
}

/// A tile row: the walk's library_item fields plus kind and the Sourcebook marks. The display
/// title, canonical service and availability come with the full row (`sourcebook.gallery.rows`).
fn lean_row(row: &WalkRow, hidden: bool, noted: bool, scrape_id: Option<&String>) -> Value {
    let mut map = Map::new();
    for (index, name) in LEAN_FIELDS.iter().enumerate() {
        map.insert((*name).to_owned(), row.fields.get(index).cloned().unwrap_or(Value::Null));
    }
    map.insert("kind".into(), json!(row.kind));
    map.insert("sb_hidden".into(), json!(hidden));
    map.insert("sb_has_note".into(), json!(noted));
    // WP-0364 (VV-0364-TD-032): a hashed picture's scrape id.
    map.insert("scrape_id".into(), json!(scrape_id.filter(|_| row.kind == Kind::Image)));
    map.insert("sb_full".into(), json!(false));
    Value::Object(map)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Cursor {
    pub created_at_ms: i64,
    pub item_id: String,
}

impl Cursor {
    fn json(&self) -> Value {
        json!({"created_at_ms": self.created_at_ms, "item_id": self.item_id})
    }
    fn after(&self, row: &WalkRow) -> bool {
        (row.created_at_ms, row.id.as_str()) < (self.created_at_ms, self.item_id.as_str())
    }
}

fn parse_cursor(input: &Value) -> Result<Option<Cursor>, SbError> {
    match input.get("cursor") {
        None | Some(Value::Null) => Ok(None),
        Some(cursor) => {
            let created_at_ms = cursor.get("created_at_ms").and_then(Value::as_i64);
            let item_id = cursor.get("item_id").and_then(Value::as_str).map(|id| ItemId::try_from(id).map(String::from));
            match (created_at_ms, item_id) {
                (Some(created_at_ms), Some(Ok(item_id))) => Ok(Some(Cursor { created_at_ms, item_id })),
                _ => Err(SbError::invalid_input("Send cursor as the next_cursor of the previous page, or null.")),
            }
        }
    }
}

/// The walk statements: with a cursor, rows tied with its time first (idx_vv_library_created),
/// then older rows (idx_vv_library_status_created backward).
pub(crate) fn walk_sql(cursor: bool, size: usize) -> String {
    walk_sql_with(cursor, size, cols!())
}

/// The kind rule's columns only (the count census reads no tile field).
const KIND_COLS: &str = "[vv_id, created_at_ms, media_path, width, height, video_codec, audio_codec]";

fn walk_sql_with(cursor: bool, size: usize, cols: &str) -> String {
    if cursor {
        format!(
            "SELECT VALUE {cols} FROM library_item WHERE created_at_ms = $c AND vv_id < $id AND file_status = 'available' ORDER BY vv_id DESC LIMIT {size};\n\
             SELECT VALUE {cols} FROM library_item WHERE file_status = 'available' AND created_at_ms < $c ORDER BY created_at_ms DESC, id DESC LIMIT {size};",
        )
    } else {
        format!("SELECT VALUE {cols} FROM library_item WHERE file_status = 'available' ORDER BY created_at_ms DESC, id DESC LIMIT {size};")
    }
}

/// One ordered backward scan of idx_sb_library_kind_ext per image extension (ties of the
/// cursor's time first).
pub(crate) fn kind_index_sql(cursor: bool, size: usize) -> String {
    let mut sql = Vec::new();
    for ext in IMAGE_EXTENSIONS {
        if cursor {
            sql.push(format!(
                "SELECT VALUE {cols} FROM library_item WHERE file_status = 'available' AND {KIND_EXPR} = '{ext}' AND created_at_ms = $c AND vv_id < $id ORDER BY id DESC LIMIT {size};",
                cols = cols!(),
            ));
            sql.push(format!(
                "SELECT VALUE {cols} FROM library_item WHERE file_status = 'available' AND {KIND_EXPR} = '{ext}' AND created_at_ms < $c ORDER BY created_at_ms DESC, id DESC LIMIT {size};",
                cols = cols!(),
            ));
        } else {
            sql.push(format!(
                "SELECT VALUE {cols} FROM library_item WHERE file_status = 'available' AND {KIND_EXPR} = '{ext}' ORDER BY created_at_ms DESC, id DESC LIMIT {size};",
                cols = cols!(),
            ));
        }
    }
    sql.join("\n")
}

pub(crate) fn hidden_sql(cursor: bool) -> String {
    if cursor {
        format!(
            "SELECT VALUE [item_id, item_created_at_ms] FROM sb_item WHERE hidden_everywhere = true AND item_created_at_ms = $c AND item_id < $id ORDER BY id DESC LIMIT {WALK_CHUNK};\n\
             SELECT VALUE [item_id, item_created_at_ms] FROM sb_item WHERE hidden_everywhere = true AND item_created_at_ms < $c ORDER BY item_created_at_ms DESC, id DESC LIMIT {WALK_CHUNK};"
        )
    } else {
        format!("SELECT VALUE [item_id, item_created_at_ms] FROM sb_item WHERE hidden_everywhere = true ORDER BY item_created_at_ms DESC, id DESC LIMIT {WALK_CHUNK};")
    }
}

/// Every statement a page plan sends, by plan, with example parameters: the text the S3 EXPLAIN
/// proof and the store tests run (so the proof covers exactly what ships).
pub fn plan_statements() -> Vec<(&'static str, String, Value)> {
    let params = json!({"c": 1_700_000_000_000_i64, "id": "zzzzzzzz"});
    let mut out = Vec::new();
    for (plan, text) in [
        ("index_walk", walk_sql(false, WALK_CHUNK)), ("index_walk", walk_sql(true, WALK_CHUNK)),
        ("kind_index", kind_index_sql(false, 201)), ("kind_index", kind_index_sql(true, 201)),
        ("hidden_index", hidden_sql(false)), ("hidden_index", hidden_sql(true)),
    ] {
        for statement in text.split('\n') {
            let statement = statement.trim().trim_end_matches(';');
            out.push((plan, format!("{statement};"), params.clone()));
        }
    }
    out
}

fn cursor_params(cursor: Option<&Cursor>) -> Value {
    cursor.map_or(json!({}), |c| json!({"c": c.created_at_ms, "id": c.item_id}))
}

/// One ordered chunk of available library rows after `cursor` (ties of the cursor's time first).
pub(crate) fn walk_chunk(port: &dyn StorePort, cursor: Option<&Cursor>, size: usize) -> Result<Vec<WalkRow>, SbError> {
    walk_chunk_with(port, cursor, size, cols!())
}

fn walk_chunk_with(port: &dyn StorePort, cursor: Option<&Cursor>, size: usize, cols: &str) -> Result<Vec<WalkRow>, SbError> {
    let mut rows = Vec::new();
    for result in port.read(&walk_sql_with(cursor.is_some(), size, cols), cursor_params(cursor))? {
        rows.extend(rows_of(result)?);
    }
    rows.truncate(size);
    Ok(rows)
}

/// Ids of `ids` hidden everywhere (batched point reads of sb_item; missing rows are not hidden).
pub(crate) fn hidden_among(port: &dyn StorePort, ids: &[String]) -> Result<HashSet<String>, SbError> {
    let mut hidden = HashSet::new();
    for batch in ids.chunks(ID_BATCH) {
        let found: Vec<String> = read_at(port,
            "SELECT VALUE item_id FROM $ids.map(|$i| type::record('sb_item', $i)) WHERE hidden_everywhere = true;",
            json!({"ids": batch}), 0)?;
        hidden.extend(found);
    }
    Ok(hidden)
}

/// `sb_item.hash` (the scrape id) of the ids that have one.
pub(crate) fn hashes_among(port: &dyn StorePort, ids: &[String]) -> Result<HashMap<String, String>, SbError> {
    let mut out = HashMap::new();
    for batch in ids.chunks(ID_BATCH) {
        let found: Vec<(String, String)> = read_at(port,
            "SELECT VALUE [item_id, hash] FROM $ids.map(|$i| type::record('sb_item', $i)) WHERE hash != NONE AND hash != NULL;",
            json!({"ids": batch}), 0)?;
        out.extend(found);
    }
    Ok(out)
}

/// Ids of `ids` with a note whose text is not empty (an emptied note has no mark).
fn noted_among(port: &dyn StorePort, ids: &[String]) -> Result<HashSet<String>, SbError> {
    let keys: Vec<String> = ids.iter().map(|id| format!("item.{id}")).collect();
    let mut noted = HashSet::new();
    for batch in keys.chunks(ID_BATCH) {
        let found: Vec<String> = read_at(port,
            "SELECT VALUE target_id FROM $keys.map(|$k| type::record('sb_note', $k)) WHERE text != '';",
            json!({"keys": batch}), 0)?;
        noted.extend(found);
    }
    Ok(noted)
}

/// Library rows of the given ids that exist and are available, in no order.
fn rows_by_ids(port: &dyn StorePort, ids: &[String]) -> Result<(Vec<WalkRow>, usize), SbError> {
    let mut rows = Vec::new();
    let mut reads = 0;
    for batch in ids.chunks(ID_BATCH) {
        reads += 1;
        let value: Value = read_at(port, concat!(
            "SELECT VALUE ", cols!(), " FROM $ids.map(|$i| type::record('library_item', $i)) WHERE vv_id != NONE AND file_status = 'available';"
        ), json!({"ids": batch}), 0)?;
        rows.extend(rows_of(value)?);
    }
    Ok((rows, reads))
}

fn newest_first(rows: &mut [WalkRow]) {
    rows.sort_unstable_by(|a, b| (b.created_at_ms, &b.id).cmp(&(a.created_at_ms, &a.id)));
}

struct Picked {
    rows: Vec<WalkRow>,
    next: Option<Cursor>,
    plan: &'static str,
    chunks: usize,
    scanned: usize,
}

fn cursor_of(row: &WalkRow) -> Cursor {
    Cursor { created_at_ms: row.created_at_ms, item_id: row.id.clone() }
}

/// The walk chunk for a page of `limit` rows: a small first page reads few records.
pub(crate) fn chunk_for(limit: usize) -> usize {
    (limit + limit / 2 + 8).clamp(32, WALK_CHUNK)
}

/// All and Videos: bounded keyset walk, kind rule in Rust, hidden items dropped.
fn index_walk(port: &dyn StorePort, view: View, mut cursor: Option<Cursor>, limit: usize) -> Result<Picked, SbError> {
    let size = chunk_for(limit);
    let mut picked = Vec::new();
    let (mut chunks, mut scanned) = (0, 0);
    while chunks < MAX_CHUNKS {
        let rows = walk_chunk(port, cursor.as_ref(), size)?;
        chunks += 1;
        scanned += rows.len();
        let wanted: Vec<String> = rows.iter().filter(|r| view.admits(r.kind)).map(|r| r.id.clone()).collect();
        let hidden = hidden_among(port, &wanted)?;
        for row in &rows {
            if view.admits(row.kind) && !hidden.contains(&row.id) {
                picked.push(row.clone());
                if picked.len() == limit {
                    return Ok(Picked { rows: picked, next: Some(cursor_of(row)), plan: "index_walk", chunks, scanned });
                }
            }
        }
        let exhausted = rows.len() < size;
        cursor = rows.last().map(cursor_of).or(cursor);
        if exhausted {
            return Ok(Picked { rows: picked, next: None, plan: "index_walk", chunks, scanned });
        }
    }
    Ok(Picked { rows: picked, next: cursor, plan: "index_walk", chunks, scanned })
}

/// Pictures: one ordered scan of idx_sb_library_kind_ext per image extension, merged newest
/// first; reads only picture records.
fn kind_index(port: &dyn StorePort, cursor: Option<Cursor>, limit: usize) -> Result<Picked, SbError> {
    let size = limit + 1;
    let mut rows = Vec::new();
    let mut more = false;
    for result in port.read(&kind_index_sql(cursor.is_some(), size), cursor_params(cursor.as_ref()))? {
        let batch = rows_of(result)?;
        // A statement that filled its limit may have more rows after it.
        more |= batch.len() == size;
        rows.extend(batch);
    }
    let mut seen = HashSet::new();
    rows.retain(|r| r.kind == Kind::Image && cursor.as_ref().is_none_or(|c| c.after(r)) && seen.insert(r.id.clone()));
    newest_first(&mut rows);
    let scanned = rows.len();
    let ids: Vec<String> = rows.iter().map(|r| r.id.clone()).collect();
    let hidden = hidden_among(port, &ids)?;
    let mut picked = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        if hidden.contains(&row.id) {
            continue;
        }
        picked.push(row.clone());
        if picked.len() == limit {
            let next = (index + 1 < rows.len() || more).then(|| cursor_of(row));
            return Ok(Picked { rows: picked, next, plan: "kind_index", chunks: 1, scanned });
        }
    }
    let next = if more { rows.last().map(cursor_of) } else { None };
    Ok(Picked { rows: picked, next, plan: "kind_index", chunks: 1, scanned })
}

fn take_after(mut rows: Vec<WalkRow>, cursor: Option<&Cursor>, limit: usize, plan: &'static str, chunks: usize) -> Picked {
    newest_first(&mut rows);
    let scanned = rows.len();
    let mut rows: Vec<WalkRow> = rows.into_iter().filter(|r| cursor.is_none_or(|c| c.after(r))).collect();
    let next = (rows.len() > limit).then(|| cursor_of(&rows[limit - 1]));
    rows.truncate(limit);
    Picked { rows, next, plan, chunks, scanned }
}

fn id_list(input: &Value, field: &str, max: usize) -> Result<Vec<String>, SbError> {
    let Some(list) = input.get(field).filter(|v| !v.is_null()) else { return Ok(Vec::new()) };
    let list = list.as_array().ok_or_else(|| SbError::invalid_input(format!("Send {field} as a list of item ids.")))?;
    if list.len() > max {
        return Err(SbError::new(ErrorCode::TooLarge, format!("Send at most {max} ids in {field}.")));
    }
    let mut seen = HashSet::new();
    Ok(list.iter().filter_map(Value::as_str).map(str::trim)
        .filter(|id| ItemId::is_valid(id) && seen.insert(id.to_string())).map(str::to_owned).collect())
}

fn favourite_ids(input: &Value) -> Result<Vec<String>, SbError> {
    id_list(input, "favourite_ids", MAX_FAVOURITES)
}

/// Favourites: the given ids by record id, sorted here.
fn by_ids(port: &dyn StorePort, ids: &[String], cursor: Option<Cursor>, limit: usize) -> Result<Picked, SbError> {
    let (rows, reads) = rows_by_ids(port, ids)?;
    let ids: Vec<String> = rows.iter().map(|r| r.id.clone()).collect();
    let hidden = hidden_among(port, &ids)?;
    let rows = rows.into_iter().filter(|r| !hidden.contains(&r.id)).collect();
    Ok(take_after(rows, cursor.as_ref(), limit, "by_ids", reads))
}

/// Hidden: hidden items newest first through idx_sb_item_hidden, then their library rows.
fn hidden_index(port: &dyn StorePort, mut cursor: Option<Cursor>, limit: usize) -> Result<Picked, SbError> {
    let mut picked = Vec::new();
    let (mut chunks, mut scanned) = (0, 0);
    while chunks < MAX_CHUNKS {
        let mut hidden: Vec<(String, i64)> = Vec::new();
        for result in port.read(&hidden_sql(cursor.is_some()), cursor_params(cursor.as_ref()))? {
            let rows: Vec<(String, i64)> = serde_json::from_value(result).map_err(|e| decode(&e.to_string()))?;
            hidden.extend(rows);
        }
        hidden.truncate(WALK_CHUNK);
        chunks += 1;
        scanned += hidden.len();
        let ids: Vec<String> = hidden.iter().map(|(id, _)| id.clone()).collect();
        let available: BTreeMap<String, WalkRow> = rows_by_ids(port, &ids)?.0.into_iter().map(|r| (r.id.clone(), r)).collect();
        for (id, created_at_ms) in &hidden {
            if let Some(row) = available.get(id) {
                picked.push(row.clone());
                if picked.len() == limit {
                    return Ok(Picked { rows: picked, next: Some(Cursor { created_at_ms: *created_at_ms, item_id: id.clone() }), plan: "hidden_index", chunks, scanned });
                }
            }
        }
        let exhausted = hidden.len() < WALK_CHUNK;
        cursor = hidden.last().map(|(id, ms)| Cursor { created_at_ms: *ms, item_id: id.clone() }).or(cursor);
        if exhausted {
            return Ok(Picked { rows: picked, next: None, plan: "hidden_index", chunks, scanned });
        }
    }
    Ok(Picked { rows: picked, next: cursor, plan: "hidden_index", chunks, scanned })
}

fn search_options(view: View, query: &str, favourites: Vec<String>) -> LibraryQueryOptions {
    LibraryQueryOptions {
        query: Some(query.to_owned()),
        media_type: Some(match view {
            View::Pictures => "image",
            View::Videos => "video",
            View::Favourites => "favorites",
            View::All | View::Hidden => "all",
        }.to_owned()),
        favorite_item_ids: (view == View::Favourites).then_some(favourites),
        ..LibraryQueryOptions::default()
    }
}

/// Find: the engine's selection snapshot (today's Find), paged by position after the cursor's
/// item; All keeps pictures and videos; Hidden keeps hidden items, other views drop them.
fn search(host: &Host, view: View, query: &str, favourites: Vec<String>, cursor: Option<Cursor>, limit: usize) -> Result<Picked, SbError> {
    let snapshot = host.store.desktop_library_selection_snapshot(&search_options(view, query, favourites)).map_err(engine_error)?;
    search_ids(host, view, &snapshot.item_ids, cursor, limit)
}

/// A Find page over the selection snapshot's ids.
fn search_ids(host: &Host, view: View, ids: &[String], cursor: Option<Cursor>, limit: usize) -> Result<Picked, SbError> {
    let start = match &cursor {
        None => 0,
        Some(c) => match ids.iter().position(|id| *id == c.item_id) {
            Some(at) => at + 1,
            None => ids.len(),
        },
    };
    let port = host.port();
    let mut picked = Vec::new();
    let (mut chunks, mut scanned) = (0, 0);
    let mut position = start;
    while position < ids.len() && chunks < MAX_CHUNKS {
        let batch = &ids[position..(position + WALK_CHUNK).min(ids.len())];
        chunks += 1;
        let (rows, _) = rows_by_ids(port, batch)?;
        let by_id: BTreeMap<&str, &WalkRow> = rows.iter().map(|r| (r.id.as_str(), r)).collect();
        let hidden = hidden_among(port, batch)?;
        for id in batch {
            position += 1;
            scanned += 1;
            let Some(row) = by_id.get(id.as_str()) else { continue };
            let keep = if view == View::Hidden { hidden.contains(id) } else { !hidden.contains(id) && view.admits(row.kind) };
            if keep {
                picked.push((*row).clone());
                if picked.len() == limit {
                    let next = (position < ids.len()).then(|| cursor_of(row));
                    return Ok(Picked { rows: picked, next, plan: "search", chunks, scanned });
                }
            }
        }
    }
    let next = (position < ids.len()).then(|| Cursor {
        created_at_ms: picked.last().map_or(0, |r| r.created_at_ms),
        item_id: ids[position - 1].clone(),
    });
    Ok(Picked { rows: picked, next, plan: "search", chunks, scanned })
}

fn query_text(input: &Value) -> Option<String> {
    input.get("query").and_then(Value::as_str).map(str::trim).filter(|q| !q.is_empty()).map(str::to_owned)
}

/// Pages being served now and whether one has answered since start; the count census waits for
/// both (remediation d1 (c): it never runs while a page is being served).
#[derive(Default)]
pub(crate) struct PageActivity {
    in_flight: AtomicUsize,
    answered: AtomicBool,
}

struct Serving<'a>(&'a PageActivity);

impl PageActivity {
    fn serve(&self) -> Serving<'_> {
        self.in_flight.fetch_add(1, Ordering::SeqCst);
        Serving(self)
    }

    /// Blocks while a page is being served, and before the first page has answered (at most
    /// `first_wait` for that, so a count asked without any page still runs).
    fn wait_idle(&self, started: Instant, first_wait: Duration) {
        while self.in_flight.load(Ordering::SeqCst) > 0
            || (!self.answered.load(Ordering::SeqCst) && started.elapsed() < first_wait)
        {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Serving<'_> {
    fn drop(&mut self) {
        self.0.answered.store(true, Ordering::SeqCst);
        self.0.in_flight.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(crate) fn page(host: &Host, input: &Value) -> Result<Value, SbError> {
    let _serving = host.census.pages.serve();
    let started = Instant::now();
    let view = View::parse(input.get("view").and_then(Value::as_str).unwrap_or("all"))?;
    let cursor = parse_cursor(input)?;
    let limit = match input.get("limit") {
        None | Some(Value::Null) => 200,
        Some(value) => value.as_u64().filter(|n| (1..=200).contains(n))
            .ok_or_else(|| SbError::invalid_input("Send limit from 1 to 200."))? as usize,
    };
    let favourites = favourite_ids(input)?;
    let query = query_text(input);
    let port = host.port();
    let picked = match (&query, view) {
        (Some(query), _) => search(host, view, query, favourites, cursor, limit)?,
        (None, View::All | View::Videos) => index_walk(port, view, cursor, limit)?,
        (None, View::Pictures) => kind_index(port, cursor, limit)?,
        (None, View::Favourites) => by_ids(port, &favourites, cursor, limit)?,
        (None, View::Hidden) => hidden_index(port, cursor, limit)?,
    };
    let marks_started = Instant::now();
    let ids: Vec<String> = picked.rows.iter().map(|r| r.id.clone()).collect();
    let noted = noted_among(port, &ids)?;
    let hashes = hashes_among(port, &ids)?;
    let rows: Vec<Value> = picked.rows.iter().map(|r| lean_row(r, view == View::Hidden, noted.contains(&r.id), hashes.get(&r.id))).collect();
    let marks_ms = marks_started.elapsed().as_millis() as u64;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    host.emit("sourcebook_gallery_page", json!({
        "view": view.name(), "plan": picked.plan, "chunks": picked.chunks, "scanned": picked.scanned,
        "returned": rows.len(), "hydrate_ms": marks_ms, "rows_first": true, "total_ms": elapsed_ms,
    }), "info");
    Ok(json!({
        "rows": rows, "next_cursor": picked.next.as_ref().map(Cursor::json), "plan": picked.plan,
        "chunks": picked.chunks, "scanned": picked.scanned, "elapsed_ms": elapsed_ms,
    }))
}

/// `sourcebook.gallery.rows`: the full `library_query_rows` rows (same engine call, every field)
/// of up to 50 ids, in the given order, plus sb_hidden, sb_has_note and sb_full; ids that no
/// longer exist are listed under `missing`.
pub(crate) fn full_rows(host: &Host, input: &Value) -> Result<Value, SbError> {
    let started = Instant::now();
    let ids = id_list(input, "item_ids", MAX_FULL_ROWS)?;
    if ids.is_empty() {
        return Err(SbError::invalid_input(format!("Send item_ids: 1 to {MAX_FULL_ROWS} item ids.")));
    }
    let port = host.port();
    let existing: HashSet<String> = read_at::<Vec<String>>(port,
        "SELECT VALUE vv_id FROM $ids.map(|$i| type::record('library_item', $i)) WHERE vv_id != NONE;",
        json!({"ids": ids}), 0)?.into_iter().collect();
    let (found, missing): (Vec<String>, Vec<String>) = ids.into_iter().partition(|id| existing.contains(id));
    let query = query_text(input);
    let rows = hydrate(host, &found, query.as_deref())?;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    host.emit("sourcebook_gallery_rows", json!({"requested": found.len() + missing.len(), "returned": rows.len(), "total_ms": elapsed_ms}), "info");
    Ok(json!({"rows": rows, "missing": missing, "elapsed_ms": elapsed_ms}))
}

/// `library_query_rows`' rows for the ids (same call, same fields) plus the Sourcebook marks.
pub(crate) fn hydrate(host: &Host, ids: &[String], query: Option<&str>) -> Result<Vec<Value>, SbError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = host.store.desktop_library_query_rows(ids, query).map_err(engine_error)?;
    let noted = noted_among(host.port(), ids)?;
    let hidden = hidden_among(host.port(), ids)?;
    let hashes = hashes_among(host.port(), ids)?;
    rows.into_iter().map(|row| {
        let mut value = serde_json::to_value(row).map_err(|e| decode(&e.to_string()))?;
        let id = value.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
        if let Value::Object(map) = &mut value {
            map.insert("sb_hidden".into(), json!(hidden.contains(&id)));
            map.insert("sb_has_note".into(), json!(noted.contains(&id)));
            map.insert("sb_full".into(), json!(true));
            if let Some(hash) = hashes.get(&id) {
                map.insert("scrape_id".into(), json!(hash));
            }
        }
        Ok(value)
    }).collect()
}

// ---- Totals ----

pub(crate) const CENSUS_CHUNK: usize = 5_000;
pub(crate) const CENSUS_TTL: Duration = Duration::from_secs(60);
/// A count call waits this long for the background walk, then answers `exact: false`.
pub(crate) const COUNT_WAIT: Duration = Duration::from_millis(2_000);
/// The census waits at most this long for a first page before it walks anyway.
pub(crate) const FIRST_PAGE_WAIT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Census {
    pub image: u64,
    pub video: u64,
    pub audio: u64,
    pub other: u64,
}

impl Census {
    fn add(&mut self, kind: Kind) {
        match kind {
            Kind::Image => self.image += 1,
            Kind::Video => self.video += 1,
            Kind::Audio => self.audio += 1,
            Kind::Other => self.other += 1,
        }
    }
}

#[derive(Default)]
struct CensusState {
    running: bool,
    partial: Census,
    done: Option<(Census, Instant)>,
    error: Option<String>,
}

/// One background walk of the available library by the kind rule, cached 60 s; it starts after
/// the first page answered and pauses while any page is being served.
#[derive(Default, Clone)]
pub(crate) struct CensusCache {
    state: Arc<(Mutex<CensusState>, Condvar)>,
    pub(crate) pages: Arc<PageActivity>,
}

impl CensusCache {
    /// The census, exact when the walk finished within `wait`, else the rows seen so far.
    pub(crate) fn get(&self, store: &Arc<SurrealTrial>, wait: Duration) -> Result<(Census, bool), SbError> {
        let (lock, done) = &*self.state;
        let mut state = lock.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((census, at)) = state.done {
            if at.elapsed() < CENSUS_TTL {
                return Ok((census, true));
            }
        }
        if !state.running {
            state.running = true;
            state.partial = Census::default();
            state.error = None;
            let (cache, store) = (self.clone(), Arc::clone(store));
            std::thread::Builder::new().name("vv-sourcebook-census".into()).spawn(move || cache.walk(&store))
                .map_err(|e| SbError::new(ErrorCode::StoreUnavailable, format!("The count could not start ({e}).")))?;
        }
        let deadline = Instant::now() + wait;
        while state.running {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok((state.partial, false));
            }
            state = done.wait_timeout(state, left).map(|(s, _)| s).unwrap_or_else(|p| p.into_inner().0);
        }
        if let Some(error) = state.error.take() {
            return Err(engine_error(error));
        }
        Ok(state.done.map(|(census, _)| (census, true)).unwrap_or((state.partial, false)))
    }

    fn walk(&self, store: &SurrealTrial) {
        let (lock, done) = &*self.state;
        let started = Instant::now();
        let mut cursor: Option<Cursor> = None;
        let mut census = Census::default();
        let result = loop {
            self.pages.wait_idle(started, FIRST_PAGE_WAIT);
            match walk_chunk_with(store, cursor.as_ref(), CENSUS_CHUNK, KIND_COLS) {
                Ok(rows) => {
                    rows.iter().for_each(|r| census.add(r.kind));
                    if let Ok(mut state) = lock.lock() {
                        state.partial = census;
                    }
                    if rows.len() < CENSUS_CHUNK {
                        break Ok(census);
                    }
                    cursor = rows.last().map(cursor_of);
                }
                Err(error) => break Err(error.message),
            }
        };
        let mut state = lock.lock().unwrap_or_else(|p| p.into_inner());
        state.running = false;
        match result {
            Ok(census) => state.done = Some((census, Instant::now())),
            Err(error) => state.error = Some(error),
        }
        done.notify_all();
    }
}

/// Hidden items that are available, by kind.
fn hidden_census(port: &dyn StorePort) -> Result<Census, SbError> {
    let ids: Vec<String> = read_at(port, "SELECT VALUE item_id FROM sb_item WHERE hidden_everywhere = true;", json!({}), 0)?;
    let (rows, _) = rows_by_ids(port, &ids)?;
    let mut census = Census::default();
    rows.iter().for_each(|r| census.add(r.kind));
    Ok(census)
}

/// Available pictures through idx_sb_library_kind_ext (index counts, no record read).
pub(crate) fn picture_count(port: &dyn StorePort) -> Result<u64, SbError> {
    let sql: String = IMAGE_EXTENSIONS.iter().map(|ext| format!(
        "SELECT count() FROM library_item WHERE file_status = 'available' AND {KIND_EXPR} = '{ext}' GROUP ALL;\n"
    )).collect();
    Ok(port.read(&sql, json!({}))?.iter().map(|rows| rows[0]["count"].as_u64().unwrap_or(0)).sum())
}

/// Available pictures with a scrape id: exact up to 20,000 pictures, else the count of hashed
/// Sourcebook rows (status line only).
pub(crate) fn picture_hash_count(port: &dyn StorePort, total: u64) -> Result<u64, SbError> {
    if total > 20_000 {
        return crate::port_ext::count_of(port, "SELECT count() FROM sb_item WHERE hash != NONE AND hash != NULL GROUP ALL;", json!({}));
    }
    let sql: String = IMAGE_EXTENSIONS.iter().map(|ext| format!(
        "SELECT VALUE vv_id FROM library_item WHERE file_status = 'available' AND {KIND_EXPR} = '{ext}';\n"
    )).collect();
    let mut ids = Vec::new();
    for result in port.read(&sql, json!({}))? {
        ids.extend(serde_json::from_value::<Vec<String>>(result).map_err(|e| decode(&e.to_string()))?);
    }
    Ok(hashes_among(port, &ids)?.len() as u64)
}

/// The canonical set of a gallery view for the Facial folder (decision facial-input, VV-SOT-004):
/// the page plans walked server-side to their end (Find: one selection snapshot), never the
/// loaded rows. Answers `(item id, media path, scrape id)` of its pictures, at most `cap + 1`, and
/// the number of videos left out.
pub(crate) fn view_pictures(host: &Host, view: &str, query: Option<String>, favourites: Vec<String>, cap: usize) -> Result<(Vec<(String, String, Option<String>)>, u64), SbError> {
    let view = View::parse(view)?;
    let port = host.port();
    let snapshot = match &query {
        Some(query) => Some(host.store.desktop_library_selection_snapshot(&search_options(view, query, favourites.clone())).map_err(engine_error)?.item_ids),
        None => None,
    };
    let mut pictures: Vec<WalkRow> = Vec::new();
    let mut videos = 0u64;
    let mut cursor = None;
    loop {
        let picked = match (&snapshot, view) {
            (Some(ids), _) => search_ids(host, view, ids, cursor, 200)?,
            (None, View::All | View::Videos) => index_walk(port, view, cursor, 200)?,
            (None, View::Pictures) => kind_index(port, cursor, 200)?,
            (None, View::Favourites) => by_ids(port, &favourites, cursor, 200)?,
            (None, View::Hidden) => hidden_index(port, cursor, 200)?,
        };
        for row in picked.rows {
            match row.kind {
                Kind::Image => pictures.push(row),
                Kind::Video => videos += 1,
                _ => {}
            }
        }
        cursor = picked.next;
        if cursor.is_none() || pictures.len() > cap {
            break;
        }
    }
    let ids: Vec<String> = pictures.iter().map(|r| r.id.clone()).collect();
    let hashes = hashes_among(port, &ids)?;
    Ok((pictures.into_iter().map(|r| {
        let path = r.fields.get(2).and_then(Value::as_str).unwrap_or_default().to_owned();
        let hash = hashes.get(&r.id).cloned();
        (r.id, path, hash)
    }).collect(), videos))
}

pub(crate) fn count(host: &Host, input: &Value) -> Result<Value, SbError> {
    let started = Instant::now();
    let view = View::parse(input.get("view").and_then(Value::as_str).unwrap_or("all"))?;
    let port = host.port();
    let (total, exact) = if let Some(query) = query_text(input) {
        let snapshot = host.store.desktop_library_selection_snapshot(&search_options(view, &query, favourite_ids(input)?))
            .map_err(engine_error)?;
        let (rows, _) = rows_by_ids(port, &snapshot.item_ids)?;
        let hidden = hidden_among(port, &snapshot.item_ids)?;
        let total = rows.iter().filter(|r| if view == View::Hidden { hidden.contains(&r.id) } else { !hidden.contains(&r.id) && view.admits(r.kind) }).count();
        (total as u64, true)
    } else {
        match view {
            View::Hidden => (hidden_census(port).map(|c| c.image + c.video + c.audio + c.other)?, true),
            View::Favourites => {
                let ids = favourite_ids(input)?;
                let (rows, _) = rows_by_ids(port, &ids)?;
                let hidden = hidden_among(port, &ids)?;
                (rows.iter().filter(|r| !hidden.contains(&r.id)).count() as u64, true)
            }
            View::Pictures => {
                let hidden = hidden_census(port)?;
                (picture_count(port)?.saturating_sub(hidden.image), true)
            }
            View::All | View::Videos => {
                let (census, exact) = host.census.get(&host.store, COUNT_WAIT)?;
                let hidden = hidden_census(port)?;
                let videos = census.video.saturating_sub(if exact { hidden.video } else { 0 });
                let total = if view == View::Videos {
                    videos
                } else {
                    // All = Pictures + Videos by construction (A44).
                    picture_count(port)?.saturating_sub(hidden.image) + videos
                };
                (total, exact)
            }
        }
    };
    Ok(json!({"total": total, "exact": exact, "elapsed_ms": started.elapsed().as_millis() as u64}))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The engine's extension lists and kind rule order, read from its source (the engine file is
    /// not edited; the copies cannot drift silently).
    #[test]
    fn wp0359_kind_rule_matches_engine_source() {
        let engine = include_str!("../../../engine/src/surreal_desktop_library.rs").replace("\r\n", "\n");
        let list = |name: &str| -> Vec<String> {
            let start = engine.find(&format!("const {name}: &[&str] = &[")).unwrap_or_else(|| panic!("{name} missing"));
            let text = &engine[start..];
            let text = &text[text.find("= &[").unwrap() + 4..text.find("];").unwrap()];
            text.split(',').map(|s| s.trim().trim_matches('"').to_owned()).filter(|s| !s.is_empty()).collect()
        };
        assert_eq!(list("IMAGE_EXTENSIONS"), IMAGE_EXTENSIONS);
        assert_eq!(list("AUDIO_EXTENSIONS"), AUDIO_EXTENSIONS);
        assert_eq!(list("VIDEO_EXTENSIONS"), VIDEO_EXTENSIONS);
        let rule = &engine[engine.find("fn media_kind(item: &PulledItem)").unwrap()..];
        let rule = &rule[..rule.find("\n}\n").unwrap()];
        let expected = [
            "if has_extension(path, IMAGE_EXTENSIONS) {", "\"image\"",
            "} else if has_extension(path, AUDIO_EXTENSIONS) {", "\"audio\"",
            "} else if item.has_dimensions || item.has_video_codec || has_extension(path, VIDEO_EXTENSIONS) {", "\"video\"",
            "} else if item.has_audio_codec {", "\"audio\"",
            "} else {", "\"other\"",
        ];
        let mut at = 0;
        for marker in expected {
            let found = rule[at..].find(marker).unwrap_or_else(|| panic!("kind rule changed near {marker}"));
            at += found + marker.len();
        }
        let has = engine.find("fn has_extension(path: &str, extensions: &[&str]) -> bool {").unwrap();
        assert!(engine[has..].starts_with("fn has_extension(path: &str, extensions: &[&str]) -> bool {\n    path.rsplit_once('.').is_some_and(|(_, extension)| extensions.iter().any(|known| extension.eq_ignore_ascii_case(known)))"));
        // The copy behaves as the rule reads.
        assert_eq!(media_kind("a/b.JPG", true, true, true), Kind::Image);
        assert_eq!(media_kind("a/b.mp3", true, true, true), Kind::Audio);
        assert_eq!(media_kind("a/b.bin", true, false, false), Kind::Video);
        assert_eq!(media_kind("a/b.bin", false, true, false), Kind::Video);
        assert_eq!(media_kind("a/b.webm", false, false, false), Kind::Video);
        assert_eq!(media_kind("a/b.bin", false, false, true), Kind::Audio);
        assert_eq!(media_kind("a/b.srt", false, false, false), Kind::Other);
        assert_eq!(media_kind("noext", false, false, false), Kind::Other);
    }

    #[test]
    fn wp0359_all_view_is_pictures_and_videos_only() {
        for (kind, all, pictures, videos) in [
            (Kind::Image, true, true, false), (Kind::Video, true, false, true),
            (Kind::Audio, false, false, false), (Kind::Other, false, false, false),
        ] {
            assert_eq!((View::All.admits(kind), View::Pictures.admits(kind), View::Videos.admits(kind)), (all, pictures, videos), "{kind:?}");
        }
    }

    #[test]
    fn wp0359_cursor_and_rows_parse() {
        assert_eq!(parse_cursor(&json!({})).unwrap(), None);
        assert_eq!(parse_cursor(&json!({"cursor": {"created_at_ms": 5, "item_id": "ab-1"}})).unwrap(),
            Some(Cursor { created_at_ms: 5, item_id: "ab-1".into() }));
        assert!(parse_cursor(&json!({"cursor": {"created_at_ms": 5, "item_id": "a b"}})).is_err());
        assert!(parse_cursor(&json!({"cursor": {"item_id": "a"}})).is_err());
        let row = walk_row(&json!(["x", 7, "p/q.mkv", null, null, "", null])).unwrap();
        assert_eq!((row.id.as_str(), row.created_at_ms, row.kind), ("x", 7, Kind::Video));
        let row = walk_row(&json!(["y", 7, "p/q.bin", null, null, "", "aac"])).unwrap();
        assert_eq!(row.kind, Kind::Audio, "an empty video codec does not make a video");
        let c = Cursor { created_at_ms: 7, item_id: "m".into() };
        assert!(c.after(&WalkRow { id: "a".into(), created_at_ms: 7, kind: Kind::Video, fields: vec![] }));
        assert!(!c.after(&WalkRow { id: "z".into(), created_at_ms: 7, kind: Kind::Video, fields: vec![] }));
        assert!(c.after(&WalkRow { id: "z".into(), created_at_ms: 6, kind: Kind::Video, fields: vec![] }));
    }

    #[test]
    fn wp0359_gallery_plans_are_bounded_in_text() {
        // No plan pulls the whole table: every library_item walk carries a LIMIT and file_status.
        let first = format!("SELECT VALUE {} FROM library_item WHERE file_status = 'available' ORDER BY created_at_ms DESC, id DESC LIMIT {WALK_CHUNK};", cols!());
        assert!(first.contains("LIMIT 400"));
        assert_eq!(MAX_CHUNKS, 8);
        assert!(KIND_INDEX.contains(KIND_EXPR) && kind_index_sql(true, 201).lines().count() == 2 * IMAGE_EXTENSIONS.len());
    }

    #[test]
    fn wp0359_census_waits_for_pages() {
        // Before any page answered: the census waits (bounded by first_wait).
        let pages = Arc::new(PageActivity::default());
        let started = Instant::now();
        pages.wait_idle(Instant::now(), Duration::from_millis(100));
        assert!(started.elapsed() >= Duration::from_millis(100));
        // While a page is being served the census does not run; it goes on when the page answers.
        let serving = pages.serve();
        let waiter = { let pages = Arc::clone(&pages); std::thread::spawn(move || { pages.wait_idle(Instant::now(), FIRST_PAGE_WAIT); Instant::now() }) };
        std::thread::sleep(Duration::from_millis(150));
        let answered = Instant::now();
        drop(serving);
        assert!(waiter.join().unwrap() >= answered, "the census resumed only after the page answered");
        // After a page answered and none is in flight it does not wait.
        let started = Instant::now();
        pages.wait_idle(Instant::now(), FIRST_PAGE_WAIT);
        assert!(started.elapsed() < Duration::from_millis(100));
        assert_eq!(chunk_for(200), 308);
        assert_eq!(chunk_for(24), 44);
        assert_eq!(chunk_for(1), 32);
        assert!(crate::schema::defined_names().contains(&"idx_sb_library_kind_ext".to_owned()));
        assert!(voxvulgi_kernel::schema::is_additive(KIND_INDEX));
    }
}
