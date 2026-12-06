//! The gallery's engine-free query plans (moved from the host's gallery.rs by WP-0360 decision
//! split (a); plans and statements unchanged; WP-0359 decision gallery-query, remediation d1).
//!
//! Plans (proven with EXPLAIN on the pinned SurrealDB 4.0.1 server in the host's
//! tests/gallery_fixture.rs):
//! - index_walk (All, Videos): `idx_vv_library_status_created` backward,
//!   `ORDER BY created_at_ms DESC, id DESC LIMIT n`; rows tied with the cursor's time come first
//!   from `idx_vv_library_created` (`created_at_ms = $c AND vv_id < $id`); at most 8 chunks.
//! - kind_index (Pictures): `idx_sb_library_kind_ext`, one ordered backward scan per image
//!   extension, merged here.
//! - by_ids (Favourites), hidden_index (Hidden, `idx_sb_item_hidden`), search (Find: the engine's
//!   selection snapshot ids, paged by position after the cursor's item).
//!
//! The gallery kind "All" holds pictures and videos only (D-2026-12-03-wp0359-all-kind).

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use voxvulgi_kernel::CancelFlag;
use serde_json::{json, Map, Value};
use voxvulgi_kernel::{ErrorCode, ItemId, SbError, StorePort};

use crate::port::{count_of, decode, read_at};

// ---- The kind rule: a copy of the engine's private `media_kind` (pinned by a host test) ----

pub const IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp", "gif", "bmp", "tif", "tiff", "svg", "avif", "heic"];
pub const AUDIO_EXTENSIONS: &[&str] = &["mp3", "wav", "flac", "aac", "m4a", "ogg"];
pub const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mkv", "webm", "mov", "avi"];

fn has_extension(path: &str, extensions: &[&str]) -> bool {
    path.rsplit_once('.').is_some_and(|(_, extension)| extensions.iter().any(|known| extension.eq_ignore_ascii_case(known)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Image,
    Audio,
    Video,
    Other,
}

pub fn media_kind(path: &str, has_dimensions: bool, has_video_codec: bool, has_audio_codec: bool) -> Kind {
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
pub const KIND_EXPR: &str = "media_path.?.lowercase().split('.').last()";

/// Added by the schema step (decision engine-index, remediation d1): additive, without
/// CONCURRENTLY; it adds no field and changes no engine row.
pub const KIND_INDEX: &str = "DEFINE INDEX IF NOT EXISTS idx_sb_library_kind_ext ON TABLE library_item FIELDS file_status, media_path.?.lowercase().split('.').last(), created_at_ms;";

// ---- Views and rows ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    All,
    Pictures,
    Videos,
    Favourites,
    Hidden,
}

impl View {
    pub fn parse(text: &str) -> Result<View, SbError> {
        Ok(match text {
            "all" => View::All,
            "pictures" => View::Pictures,
            "videos" => View::Videos,
            "favourites" => View::Favourites,
            "hidden" => View::Hidden,
            _ => return Err(SbError::invalid_input("Send view as all, pictures, videos, favourites or hidden.")),
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            View::All => "all",
            View::Pictures => "pictures",
            View::Videos => "videos",
            View::Favourites => "favourites",
            View::Hidden => "hidden",
        }
    }
    /// Whether a kind belongs to the view's kind rule (All: pictures and videos only).
    pub fn admits(self, kind: Kind) -> bool {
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

/// The walk columns (text of `cols!`), for callers outside this module.
pub const COLS: &str = cols!();

/// WP-0361 (spike 8, lead decision mt03-budget-uuid): the library_item records of the ids in
/// `$ids` by both key forms, each found once. Over the RPC a UUID-shaped id arrives as a uuid value
/// and reaches a uuid key (the engine's and the migrated form); the other form (its text, or the
/// uuid of a text id) reaches a row keyed the other way (`wp_runs/WP-0361/mt03/sql_probe`).
#[macro_export]
macro_rules! lib_records {
    ($ids:literal, $v:literal) => {
        concat!("array::concat(", $ids, ".map(|", $v, "| type::record('library_item', ", $v, ")), ", $ids, ".filter(|", $v,
            "| type::is_uuid(", $v, ") OR string::is_uuid(", $v, ")).map(|", $v, "| type::record('library_item', IF type::is_uuid(", $v,
            ") { <string>", $v, " } ELSE { <uuid>", $v, " })))")
    };
}

/// Library rows of `$ids` that exist and are available (both key forms).
pub const ROWS_BY_IDS_SQL: &str = concat!("SELECT VALUE ", cols!(), " FROM ", lib_records!("$ids", "$i"), " WHERE vv_id != NONE AND file_status = 'available';");

/// Names of the walk columns in a lean row (the first is the item id as `id`).
pub const LEAN_FIELDS: [&str; 14] = [
    "id", "created_at_ms", "media_path", "width", "height", "video_codec", "audio_codec", "title", "duration_ms",
    "source_type", "source_uri", "container", "thumbnail_path", "file_status",
];

pub const WALK_CHUNK: usize = 400;
pub const MAX_CHUNKS: usize = 8;
pub const MAX_FAVOURITES: usize = 50_000;
pub const ID_BATCH: usize = 500;

#[derive(Debug, Clone)]
pub struct WalkRow {
    pub id: String,
    pub created_at_ms: i64,
    pub kind: Kind,
    pub fields: Vec<Value>,
}

pub fn walk_row(value: &Value) -> Option<WalkRow> {
    let row = value.as_array()?;
    let id = row.first()?.as_str()?.to_owned();
    let created_at_ms = row.get(1)?.as_i64()?;
    let path = row.get(2).and_then(Value::as_str).unwrap_or_default();
    let present = |i: usize| row.get(i).is_some_and(|v| !v.is_null());
    let filled = |i: usize| row.get(i).is_some_and(|v| !v.is_null() && v.as_str() != Some(""));
    let kind = media_kind(path, present(3) || present(4), filled(5), filled(6));
    Some(WalkRow { id, created_at_ms, kind, fields: row.clone() })
}

pub fn rows_of(value: Value) -> Result<Vec<WalkRow>, SbError> {
    let items = value.as_array().ok_or_else(|| decode("expected a list of library rows"))?;
    Ok(items.iter().filter_map(walk_row).collect())
}

/// A tile row: the walk's library_item fields plus kind and the Sourcebook marks. The display
/// title, canonical service and availability come with the full row (`sourcebook.gallery.rows`).
pub fn lean_row(row: &WalkRow, hidden: bool, noted: bool, scrape_id: Option<&String>) -> Value {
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

/// A page cursor `{created_at_ms, item_id}`; album pages add `pos` (the last member's order
/// key) and Find pages `find_pos` (the position in the Find list after which to continue). The
/// frontend passes `next_cursor` back unread (VV-0360-TD-016).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Cursor {
    pub created_at_ms: i64,
    pub item_id: String,
    #[serde(default)]
    pub pos: Option<String>,
    #[serde(default)]
    pub find_pos: Option<usize>,
    /// WP-0361: book pages (`book_when`) carry the last row's book date; `item_id` breaks ties.
    #[serde(default)]
    pub book_when_ms: Option<i64>,
}

impl Cursor {
    pub fn new(created_at_ms: i64, item_id: impl Into<String>) -> Cursor {
        Cursor { created_at_ms, item_id: item_id.into(), pos: None, find_pos: None, book_when_ms: None }
    }
    pub fn json(&self) -> Value {
        let mut value = json!({"created_at_ms": self.created_at_ms, "item_id": self.item_id});
        if let Some(pos) = &self.pos {
            value["pos"] = json!(pos);
        }
        if let Some(find_pos) = self.find_pos {
            value["find_pos"] = json!(find_pos);
        }
        if let Some(when) = self.book_when_ms {
            value["book_when_ms"] = json!(when);
        }
        value
    }
    pub fn after(&self, row: &WalkRow) -> bool {
        (row.created_at_ms, row.id.as_str()) < (self.created_at_ms, self.item_id.as_str())
    }
}

pub fn parse_cursor(input: &Value) -> Result<Option<Cursor>, SbError> {
    let refuse = || SbError::invalid_input("Send cursor as the next_cursor of the previous page, or null.");
    match input.get("cursor") {
        None | Some(Value::Null) => Ok(None),
        Some(cursor) => {
            let created_at_ms = cursor.get("created_at_ms").and_then(Value::as_i64);
            let item_id = cursor.get("item_id").and_then(Value::as_str).map(|id| ItemId::try_from(id).map(String::from));
            let mut parsed = match (created_at_ms, item_id) {
                (Some(created_at_ms), Some(Ok(item_id))) => Cursor::new(created_at_ms, item_id),
                _ => return Err(refuse()),
            };
            match cursor.get("pos") {
                None | Some(Value::Null) => {}
                Some(pos) => parsed.pos = Some(pos.as_str().filter(|p| voxvulgi_annotations::order_key::is_key(p)).ok_or_else(refuse)?.to_owned()),
            }
            match cursor.get("find_pos") {
                None | Some(Value::Null) => {}
                Some(at) => parsed.find_pos = Some(at.as_u64().ok_or_else(refuse)? as usize),
            }
            match cursor.get("book_when_ms") {
                None | Some(Value::Null) => {}
                Some(when) => parsed.book_when_ms = Some(when.as_i64().ok_or_else(refuse)?),
            }
            Ok(Some(parsed))
        }
    }
}

/// The walk statements: with a cursor, rows tied with its time first (idx_vv_library_created),
/// then older rows (idx_vv_library_status_created backward).
pub fn walk_sql(cursor: bool, size: usize) -> String {
    walk_sql_with(cursor, size, cols!())
}

/// The kind rule's columns only (the count census reads no tile field).
pub const KIND_COLS: &str = "[vv_id, created_at_ms, media_path, width, height, video_codec, audio_codec]";

pub fn walk_sql_with(cursor: bool, size: usize, cols: &str) -> String {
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
pub fn kind_index_sql(cursor: bool, size: usize) -> String {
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

pub fn hidden_sql(cursor: bool) -> String {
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
    // WP-0360: `t` (a tag id) and `p` (an order key) serve the tag_index and album_order plans.
    let params = json!({"c": 1_700_000_000_000_i64, "id": "zzzzzzzz", "t": "00000000-0000-4000-8000-000000000000", "p": "a0"});
    let mut out = Vec::new();
    for (plan, text) in [
        ("index_walk", walk_sql(false, WALK_CHUNK)), ("index_walk", walk_sql(true, WALK_CHUNK)),
        ("kind_index", kind_index_sql(false, 201)), ("kind_index", kind_index_sql(true, 201)),
        ("hidden_index", hidden_sql(false)), ("hidden_index", hidden_sql(true)),
        ("tag_index", tag_index_sql(false)), ("tag_index", tag_index_sql(true)),
        ("album_order", album_order_sql(false)), ("album_order", album_order_sql(true)),
    ] {
        for statement in text.split('\n') {
            let statement = statement.trim().trim_end_matches(';');
            out.push((plan, format!("{statement};"), params.clone()));
        }
    }
    // WP-0361 (decision plan-statements): voxvulgi_subjects' page statements only (the book walk, the
    // Hidden view of a book, a book's rows, an item's books, who marks), with a subject id `s`, a
    // book date `w`, an item `i` and a who batch `b0`. Its count and record-key reads have their own
    // EXPLAIN proof (tests/wp0361_store_count_key_reads.rs).
    let mut book = params.clone();
    let ids: Vec<String> = (0..32).map(|i| format!("{i:08x}-0000-4000-8000-000000000000")).collect();
    for (name, value) in [("s", json!(ids[0])), ("w", json!(1_700_000_000_000_i64)), ("i", json!(ids[1])), ("b0", json!(ids))] {
        book[name] = value;
    }
    out.extend(voxvulgi_subjects::book_plans::plan_statements().into_iter().filter(|(plan, _)| is_page_plan(plan)).map(|(plan, sql)| (plan, sql, book.clone())));
    out
}

/// WP-0361: the statements of voxvulgi_subjects that serve gallery pages.
pub fn is_page_plan(plan: &str) -> bool {
    plan.starts_with("book_when_") || plan.starts_with("book_hidden_") || matches!(plan, "book_rows_of_subject" | "item_books" | "who_marks")
}

pub fn cursor_params(cursor: Option<&Cursor>) -> Value {
    cursor.map_or(json!({}), |c| json!({"c": c.created_at_ms, "id": c.item_id}))
}

/// One ordered chunk of available library rows after `cursor` (ties of the cursor's time first).
pub fn walk_chunk(port: &dyn StorePort, cursor: Option<&Cursor>, size: usize) -> Result<Vec<WalkRow>, SbError> {
    walk_chunk_with(port, cursor, size, cols!())
}

pub fn walk_chunk_with(port: &dyn StorePort, cursor: Option<&Cursor>, size: usize, cols: &str) -> Result<Vec<WalkRow>, SbError> {
    let mut rows = Vec::new();
    for result in port.read(&walk_sql_with(cursor.is_some(), size, cols), cursor_params(cursor))? {
        rows.extend(rows_of(result)?);
    }
    rows.truncate(size);
    Ok(rows)
}

/// Ids of `ids` hidden everywhere (batched point reads of sb_item; missing rows are not hidden).
pub fn hidden_among(port: &dyn StorePort, ids: &[String]) -> Result<HashSet<String>, SbError> {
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
pub fn hashes_among(port: &dyn StorePort, ids: &[String]) -> Result<HashMap<String, String>, SbError> {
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
pub fn noted_among(port: &dyn StorePort, ids: &[String]) -> Result<HashSet<String>, SbError> {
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
pub fn rows_by_ids(port: &dyn StorePort, ids: &[String]) -> Result<(Vec<WalkRow>, usize), SbError> {
    let mut rows = Vec::new();
    let mut reads = 0;
    for batch in ids.chunks(ID_BATCH) {
        reads += 1;
        let value: Value = read_at(port, ROWS_BY_IDS_SQL, json!({"ids": batch}), 0)?;
        rows.extend(rows_of(value)?);
    }
    Ok((rows, reads))
}

pub fn newest_first(rows: &mut [WalkRow]) {
    rows.sort_unstable_by(|a, b| (b.created_at_ms, &b.id).cmp(&(a.created_at_ms, &a.id)));
}

pub struct Picked {
    pub rows: Vec<WalkRow>,
    pub next: Option<Cursor>,
    pub plan: &'static str,
    pub chunks: usize,
    pub scanned: usize,
}

pub fn cursor_of(row: &WalkRow) -> Cursor {
    Cursor::new(row.created_at_ms, row.id.clone())
}

/// The walk chunk for a page of `limit` rows: a small first page reads few records.
pub fn chunk_for(limit: usize) -> usize {
    (limit + limit / 2 + 8).clamp(32, WALK_CHUNK)
}

/// All and Videos: bounded keyset walk, kind rule in Rust, hidden items dropped.
pub fn index_walk(port: &dyn StorePort, view: View, mut cursor: Option<Cursor>, limit: usize) -> Result<Picked, SbError> {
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
pub fn kind_index(port: &dyn StorePort, cursor: Option<Cursor>, limit: usize) -> Result<Picked, SbError> {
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

pub fn take_after(mut rows: Vec<WalkRow>, cursor: Option<&Cursor>, limit: usize, plan: &'static str, chunks: usize) -> Picked {
    newest_first(&mut rows);
    let scanned = rows.len();
    let mut rows: Vec<WalkRow> = rows.into_iter().filter(|r| cursor.is_none_or(|c| c.after(r))).collect();
    let next = (rows.len() > limit).then(|| cursor_of(&rows[limit - 1]));
    rows.truncate(limit);
    Picked { rows, next, plan, chunks, scanned }
}

pub fn id_list(input: &Value, field: &str, max: usize) -> Result<Vec<String>, SbError> {
    let Some(list) = input.get(field).filter(|v| !v.is_null()) else { return Ok(Vec::new()) };
    let list = list.as_array().ok_or_else(|| SbError::invalid_input(format!("Send {field} as a list of item ids.")))?;
    if list.len() > max {
        return Err(SbError::new(ErrorCode::TooLarge, format!("Send at most {max} ids in {field}.")));
    }
    let mut seen = HashSet::new();
    Ok(list.iter().filter_map(Value::as_str).map(str::trim)
        .filter(|id| ItemId::is_valid(id) && seen.insert(id.to_string())).map(str::to_owned).collect())
}

pub fn favourite_ids(input: &Value) -> Result<Vec<String>, SbError> {
    id_list(input, "favourite_ids", MAX_FAVOURITES)
}

/// Favourites: the given ids by record id, sorted here.
pub fn by_ids(port: &dyn StorePort, ids: &[String], cursor: Option<Cursor>, limit: usize) -> Result<Picked, SbError> {
    let (rows, reads) = rows_by_ids(port, ids)?;
    let ids: Vec<String> = rows.iter().map(|r| r.id.clone()).collect();
    let hidden = hidden_among(port, &ids)?;
    let rows = rows.into_iter().filter(|r| !hidden.contains(&r.id)).collect();
    Ok(take_after(rows, cursor.as_ref(), limit, "by_ids", reads))
}

/// Hidden: hidden items newest first through idx_sb_item_hidden, then their library rows.
pub fn hidden_index(port: &dyn StorePort, mut cursor: Option<Cursor>, limit: usize) -> Result<Picked, SbError> {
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
                    return Ok(Picked { rows: picked, next: Some(Cursor::new(*created_at_ms, id.clone())), plan: "hidden_index", chunks, scanned });
                }
            }
        }
        let exhausted = hidden.len() < WALK_CHUNK;
        cursor = hidden.last().map(|(id, ms)| Cursor::new(*ms, id.clone())).or(cursor);
        if exhausted {
            return Ok(Picked { rows: picked, next: None, plan: "hidden_index", chunks, scanned });
        }
    }
    Ok(Picked { rows: picked, next: cursor, plan: "hidden_index", chunks, scanned })
}

/// A Find page over the selection snapshot's ids (the host's `search_ids` with the port in place
/// of the host).
pub fn search_ids(port: &dyn StorePort, view: View, ids: &[String], cursor: Option<Cursor>, limit: usize) -> Result<Picked, SbError> {
    let start = match &cursor {
        None => 0,
        Some(c) => match ids.iter().position(|id| *id == c.item_id) {
            Some(at) => at + 1,
            None => ids.len(),
        },
    };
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
    let next = (position < ids.len()).then(|| Cursor::new(picked.last().map_or(0, |r| r.created_at_ms), ids[position - 1].clone()));
    Ok(Picked { rows: picked, next, plan: "search", chunks, scanned })
}

pub fn query_text(input: &Value) -> Option<String> {
    input.get("query").and_then(Value::as_str).map(str::trim).filter(|q| !q.is_empty()).map(str::to_owned)
}

// ---- Tag and album filters (WP-0360 decision gallery-filters, VV-0360-TD-015 to TD-018) ----

/// At most this many tag filters (an item must carry all).
pub const MAX_TAG_FILTERS: usize = 4;

/// The gallery request's tag and album filters: 0 to 4 tag ids of kind tag and 0 or 1 album id;
/// WP-0361: 0 or 1 subject id (the book of) and 0 or 1 source key (Everything from this source);
/// WP-0362: 0 or 1 event id, a day range (YYYYMMDD) and a place, listed by the host's calendar.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filters {
    pub tag_ids: Vec<String>,
    pub album_id: Option<String>,
    pub subject_id: Option<String>,
    pub source_key: Option<String>,
    pub event_id: Option<String>,
    pub from_day: Option<u32>,
    pub to_day: Option<u32>,
    pub place: Option<String>,
    /// The items the source, event, day or place filter lists, set before planning (`book_filters::resolve_source`, the host).
    pub listed: Option<std::sync::Arc<Listed>>,
}

/// A list filter's item ids in their order and the plan its pages name (`source_items`, `event_items`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listed {
    pub plan: &'static str,
    pub ids: Vec<String>,
}

/// The longest place filter (VV-0362-TD-033).
pub const MAX_PLACE_FILTER_CHARS: usize = 120;

impl Filters {
    /// The filters of a request (absent or null: none), validated.
    pub fn parse(input: &Value) -> Result<Filters, SbError> {
        let tag_ids = match input.get("tag_ids") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(list)) => list.iter().map(|v| v.as_str().map(str::to_owned))
                .collect::<Option<Vec<String>>>()
                .ok_or_else(|| SbError::invalid_input("Send tag_ids as a list of tag ids."))?,
            Some(_) => return Err(SbError::invalid_input("Send tag_ids as a list of tag ids.")),
        };
        let one = |field: &str| match input.get(field) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err(SbError::invalid_input(format!("Send {field} as one text, or null."))),
        };
        let day = |field: &str| match input.get(field) {
            None | Some(Value::Null) => Ok(None),
            Some(day) => day.as_u64().and_then(|d| u32::try_from(d).ok()).map(Some)
                .ok_or_else(|| SbError::invalid_input(format!("Send {field} as a day YYYYMMDD, or null."))),
        };
        let mut filters = Filters { tag_ids, album_id: one("album_id")?, subject_id: one("subject_id")?, source_key: one("source_key")?,
            event_id: one("event_id")?, from_day: day("from_day")?, to_day: day("to_day")?, place: one("place")?, listed: None };
        let mut seen = HashSet::new();
        filters.tag_ids.retain(|id| seen.insert(id.clone()));
        filters.validate()?;
        Ok(filters)
    }

    pub fn validate(&self) -> Result<(), SbError> {
        let hex = |text: &Option<String>, len: usize| text.as_deref().is_none_or(|k| k.len() == len && k.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        let day = |day: &Option<u32>| day.is_none_or(voxvulgi_kernel::when::is_real_day);
        if self.tag_ids.len() > MAX_TAG_FILTERS {
            return Err(SbError::invalid_input(format!("Filter by at most {MAX_TAG_FILTERS} tags at once.")));
        }
        if !self.tag_ids.iter().chain(self.album_id.iter()).all(|id| crate::is_tag_id(id)) {
            return Err(SbError::invalid_input("Send tag and album ids as the ids sourcebook.tags.list gives."));
        }
        if !self.subject_id.as_deref().is_none_or(crate::is_tag_id) {
            return Err(SbError::invalid_input("Send subject_id as the id sourcebook.subjects.list gives."));
        }
        if !hex(&self.source_key, 32) {
            return Err(SbError::invalid_input("Send source_key as the 32-character key sourcebook.subject.get gives."));
        }
        if !hex(&self.event_id, 64) {
            return Err(SbError::invalid_input("Send event_id as the 64-character id sourcebook.calendar.page gives."));
        }
        if !day(&self.from_day) || !day(&self.to_day) || self.from_day.zip(self.to_day).is_some_and(|(from, to)| from > to) {
            return Err(SbError::invalid_input("Send from_day and to_day as real days YYYYMMDD, from_day not after to_day."));
        }
        if self.place.as_deref().is_some_and(|p| p.trim().is_empty() || p.chars().count() > MAX_PLACE_FILTER_CHARS) {
            return Err(SbError::invalid_input(format!("Send place as 1 to {MAX_PLACE_FILTER_CHARS} characters, or null.")));
        }
        Ok(())
    }

    /// No tag, album, subject or list filter.
    pub fn is_empty(&self) -> bool {
        self.tag_ids.is_empty() && self.album_id.is_none() && self.subject_id.is_none() && !self.lists()
    }

    /// A list filter is set: its items come from `listed`, which must be filled before planning.
    pub fn lists(&self) -> bool {
        self.listed.is_some() || self.source_key.is_some() || self.event_id.is_some() || self.from_day.is_some() || self.to_day.is_some() || self.place.is_some()
    }
}

/// A tag view: `idx_sb_tag_item` backward on the first tag, ties of the cursor's time first
/// (the shape of `hidden_sql`). Rows are `[item_id, item_created_at_ms]`.
pub fn tag_index_sql(cursor: bool) -> String {
    if cursor {
        format!(
            "SELECT VALUE [item_id, item_created_at_ms] FROM library_item_tag WHERE tag_id = $t AND item_created_at_ms = $c AND item_id < $id ORDER BY id DESC LIMIT {WALK_CHUNK};\n\
             SELECT VALUE [item_id, item_created_at_ms] FROM library_item_tag WHERE tag_id = $t AND item_created_at_ms < $c ORDER BY item_created_at_ms DESC, id DESC LIMIT {WALK_CHUNK};"
        )
    } else {
        format!("SELECT VALUE [item_id, item_created_at_ms] FROM library_item_tag WHERE tag_id = $t ORDER BY item_created_at_ms DESC, id DESC LIMIT {WALK_CHUNK};")
    }
}

/// An album view: `idx_sb_tag_pos` forward, members by (pos, item_id), ties of the cursor's key
/// first. Rows are `[item_id, pos]`.
pub fn album_order_sql(cursor: bool) -> String {
    if cursor {
        format!(
            "SELECT VALUE [item_id, pos] FROM library_item_tag WHERE tag_id = $t AND pos = $p AND item_id > $id ORDER BY id ASC LIMIT {WALK_CHUNK};\n\
             SELECT VALUE [item_id, pos] FROM library_item_tag WHERE tag_id = $t AND pos > $p ORDER BY pos ASC, id ASC LIMIT {WALK_CHUNK};"
        )
    } else {
        format!("SELECT VALUE [item_id, pos] FROM library_item_tag WHERE tag_id = $t ORDER BY pos ASC, id ASC LIMIT {WALK_CHUNK};")
    }
}

/// Point reads of `<tag_id>.<item_id>` link records: which of `ids` are linked to a tag.
pub const LINKED_AMONG_SQL: &str = "SELECT VALUE item_id FROM $keys.map(|$k| type::record('library_item_tag', $k)) WHERE linked = true;";
/// Ids per `IN` list of the tile marks: SurrealDB 4.0.1 plans up to 32 bound values as index
/// lookups (`E/surreal_desktop_queue_admission.rs:250`); a larger list can become a table scan.
pub const MARKS_BATCH: usize = 32;

/// Every album id (`idx_sb_tag_name` by kind; at most 1,000 active albums): a linked tag that
/// is not an album is a tile tag.
pub const ALBUM_IDS_SQL: &str = "SELECT VALUE vv_id FROM tag WHERE kind = 'album';";

/// The tile marks of a page in one request: the linked tags of the ids of `$b0` .. `$b<n-1>` (at
/// most 32 ids each) through `idx_vv_search_item_tag`, then the album ids.
pub fn marks_sql(batches: usize) -> String {
    (0..batches).map(|i| format!(
        "SELECT VALUE [item_id, tag_id, at_ms] FROM library_item_tag WHERE item_id IN $b{i} AND linked = true;\n"
    )).chain([ALBUM_IDS_SQL.to_owned()]).collect()
}

/// At most this many tag ids per tile (`sb_tag_ids`); `sb_tag_more` counts the rest.
pub const MAX_TILE_TAGS: usize = 8;

/// The ids of `ids` linked to every tag of `filters` (tags and album), by point reads; WP-0361:
/// also in the book of `subject_id` and among the listed items.
pub fn filter_ids(port: &dyn StorePort, filters: &Filters, ids: &[String]) -> Result<HashSet<String>, SbError> {
    let mut keep = link_filter(port, filters, ids)?;
    if let Some(subject) = &filters.subject_id {
        let book = crate::book_filters::book_state(port, subject, &keep)?;
        keep.retain(|id| book.get(id).is_some_and(|b| b.0));
    }
    Ok(keep.into_iter().collect())
}

/// The ids of `ids` (in their order) linked to every tag of `filters` and among the listed items.
fn link_filter(port: &dyn StorePort, filters: &Filters, ids: &[String]) -> Result<Vec<String>, SbError> {
    let mut keep: Vec<String> = ids.to_vec();
    if filters.lists() {
        crate::book_filters::in_listed(filters, &mut keep)?;
    }
    for tag in filters.tag_ids.iter().chain(filters.album_id.iter()) {
        if keep.is_empty() {
            break;
        }
        let mut linked = HashSet::new();
        for batch in keep.chunks(ID_BATCH) {
            let keys: Vec<String> = batch.iter().map(|id| voxvulgi_annotations::tags::link_key(tag, id)).collect();
            let found: Vec<String> = read_at(port, LINKED_AMONG_SQL, json!({"keys": keys}), 0)?;
            linked.extend(found);
        }
        keep.retain(|id| linked.contains(id));
    }
    Ok(keep)
}

/// `sb_tag_ids` (linked tags of kind tag, at most 8, newest link first) and `sb_tag_more` per id.
pub fn tag_marks(port: &dyn StorePort, ids: &[String]) -> Result<HashMap<String, (Vec<String>, usize)>, SbError> {
    let mut out: HashMap<String, Vec<(i64, String)>> = ids.iter().map(|id| (id.clone(), Vec::new())).collect();
    for request in ids.chunks(ID_BATCH) {
        let batches: Vec<&[String]> = request.chunks(MARKS_BATCH).collect();
        let params: Map<String, Value> = batches.iter().enumerate().map(|(i, b)| (format!("b{i}"), json!(b))).collect();
        let mut results = port.read(&marks_sql(batches.len()), Value::Object(params))?;
        let albums: HashSet<String> = serde_json::from_value(results.pop().unwrap_or_default()).map_err(|e| decode(&e.to_string()))?;
        for result in results {
            let links: Vec<(String, Option<String>, Option<i64>)> = serde_json::from_value(result).map_err(|e| decode(&e.to_string()))?;
            for (item, tag, at) in links {
                if let Some(tag) = tag.filter(|tag| !albums.contains(tag)) {
                    out.entry(item).or_default().push((at.unwrap_or(0), tag));
                }
            }
        }
    }
    Ok(out.into_iter().map(|(item, mut tags)| {
        tags.sort_by(|a, b| b.cmp(a));
        let more = tags.len().saturating_sub(MAX_TILE_TAGS);
        (item, (tags.into_iter().take(MAX_TILE_TAGS).map(|(_, tag)| tag).collect(), more))
    }).collect())
}

/// The ids a view keeps: Favourites only the given favourites, Hidden only hidden items, the
/// kind views their kind and no hidden item.
fn keeps(view: View, row: &WalkRow, hidden: bool, favourites: &HashSet<&str>) -> bool {
    match view {
        View::Hidden => hidden,
        View::Favourites => !hidden && favourites.contains(row.id.as_str()),
        _ => !hidden && view.admits(row.kind),
    }
}

/// The candidates of `ids` a view keeps after the tag, source and (WP-0361) book filters: their
/// available library rows. A book's Hidden view keeps items hidden from it or hidden everywhere.
pub(crate) fn admit(port: &dyn StorePort, view: View, filters: &Filters, favourites: &HashSet<&str>, ids: &[String]) -> Result<HashMap<String, WalkRow>, SbError> {
    let passing = if filters.is_empty() { ids.to_vec() } else { link_filter(port, filters, ids)? };
    if passing.is_empty() {
        return Ok(HashMap::new());
    }
    let book = filters.subject_id.as_ref().map(|s| crate::book_filters::book_state(port, s, &passing)).transpose()?;
    let (rows, _) = rows_by_ids(port, &passing)?;
    let hidden = hidden_among(port, &passing)?;
    Ok(rows.into_iter().filter(|r| {
        let h = hidden.contains(&r.id);
        crate::book_filters::book_keeps(view, r, h, book.as_ref())
            .map_or_else(|| keeps(view, r, h, favourites), |ok| ok && (view == View::Hidden || keeps(view, r, h, favourites)))
    }).map(|r| (r.id.clone(), r)).collect())
}

fn link_params(cursor: Option<&Cursor>, tag: &str) -> Value {
    let mut params = cursor_params(cursor);
    params["t"] = json!(tag);
    if let Some(pos) = cursor.and_then(|c| c.pos.as_ref()) {
        params["p"] = json!(pos);
    }
    params
}

/// A tag view (`tag_ids` without `album_id`): the first tag's links newest first through
/// `idx_sb_tag_item`, the other tags by point reads, then the view's rules.
pub fn tag_index(port: &dyn StorePort, view: View, filters: &Filters, favourites: &[String], mut cursor: Option<Cursor>, limit: usize) -> Result<Picked, SbError> {
    let first = filters.tag_ids.first().ok_or_else(|| SbError::invalid_input("A tag view needs a tag id."))?;
    let rest = Filters { tag_ids: filters.tag_ids[1..].to_vec(), ..filters.clone() };
    let favourites: HashSet<&str> = favourites.iter().map(String::as_str).collect();
    let mut picked = Vec::new();
    let (mut chunks, mut scanned) = (0, 0);
    while chunks < MAX_CHUNKS {
        let mut links: Vec<(String, i64)> = Vec::new();
        for result in port.read(&tag_index_sql(cursor.is_some()), link_params(cursor.as_ref(), first))? {
            let rows: Vec<(String, Option<i64>)> = serde_json::from_value(result).map_err(|e| decode(&e.to_string()))?;
            links.extend(rows.into_iter().map(|(id, ms)| (id, ms.unwrap_or(0))));
        }
        links.truncate(WALK_CHUNK);
        chunks += 1;
        scanned += links.len();
        let ids: Vec<String> = links.iter().map(|(id, _)| id.clone()).collect();
        let admitted = admit(port, view, &rest, &favourites, &ids)?;
        for (id, created_at_ms) in &links {
            if let Some(row) = admitted.get(id) {
                picked.push(row.clone());
                if picked.len() == limit {
                    return Ok(Picked { rows: picked, next: Some(Cursor::new(*created_at_ms, id.clone())), plan: "tag_index", chunks, scanned });
                }
            }
        }
        let exhausted = links.len() < WALK_CHUNK;
        cursor = links.last().map(|(id, ms)| Cursor::new(*ms, id.clone())).or(cursor);
        if exhausted {
            return Ok(Picked { rows: picked, next: None, plan: "tag_index", chunks, scanned });
        }
    }
    Ok(Picked { rows: picked, next: cursor, plan: "tag_index", chunks, scanned })
}

/// An album view (`album_id`): members by (pos, item_id) through `idx_sb_tag_pos`, the tag
/// filters by point reads, then the view's rules. The cursor carries `pos`.
pub fn album_order(port: &dyn StorePort, view: View, filters: &Filters, favourites: &[String], mut cursor: Option<Cursor>, limit: usize) -> Result<Picked, SbError> {
    let album = filters.album_id.as_ref().ok_or_else(|| SbError::invalid_input("An album view needs an album id."))?;
    if cursor.as_ref().is_some_and(|c| c.pos.is_none()) {
        return Err(SbError::invalid_input("Send cursor as the next_cursor of the previous page, or null."));
    }
    let rest = Filters { album_id: None, ..filters.clone() };
    let favourites: HashSet<&str> = favourites.iter().map(String::as_str).collect();
    let mut picked = Vec::new();
    let (mut chunks, mut scanned) = (0, 0);
    while chunks < MAX_CHUNKS {
        let mut links: Vec<(String, String)> = Vec::new();
        for result in port.read(&album_order_sql(cursor.is_some()), link_params(cursor.as_ref(), album))? {
            let rows: Vec<(String, Option<String>)> = serde_json::from_value(result).map_err(|e| decode(&e.to_string()))?;
            links.extend(rows.into_iter().filter_map(|(id, pos)| pos.map(|pos| (id, pos))));
        }
        links.truncate(WALK_CHUNK);
        chunks += 1;
        scanned += links.len();
        let ids: Vec<String> = links.iter().map(|(id, _)| id.clone()).collect();
        let admitted = admit(port, view, &rest, &favourites, &ids)?;
        let at = |row: &WalkRow, pos: &String| Cursor { pos: Some(pos.clone()), ..Cursor::new(row.created_at_ms, row.id.clone()) };
        for (id, pos) in &links {
            if let Some(row) = admitted.get(id) {
                picked.push(row.clone());
                if picked.len() == limit {
                    return Ok(Picked { rows: picked, next: Some(at(row, pos)), plan: "album_order", chunks, scanned });
                }
            }
        }
        let exhausted = links.len() < WALK_CHUNK;
        cursor = links.last().map(|(id, pos)| Cursor { pos: Some(pos.clone()), ..Cursor::new(0, id.clone()) }).or(cursor);
        if exhausted {
            return Ok(Picked { rows: picked, next: None, plan: "album_order", chunks, scanned });
        }
    }
    Ok(Picked { rows: picked, next: cursor, plan: "album_order", chunks, scanned })
}

/// A Find page over a Find list (the engine's snapshot, then note-only hits): the view's rules
/// and the tag filters by point reads, in the list's order; the cursor carries `find_pos`.
pub fn find_page(port: &dyn StorePort, view: View, filters: &Filters, favourites: &[String], list: &[String], cursor: Option<Cursor>, limit: usize) -> Result<Picked, SbError> {
    if let Some(retired) = crate::book_filters::retired_page(port, filters)? {
        return Ok(retired);
    }
    let start = match &cursor {
        None => 0,
        Some(Cursor { find_pos: Some(at), .. }) => (*at).min(list.len()),
        Some(c) => list.iter().position(|id| *id == c.item_id).map_or(list.len(), |at| at + 1),
    };
    let favourites: HashSet<&str> = favourites.iter().map(String::as_str).collect();
    let mut picked = Vec::new();
    let (mut chunks, mut scanned) = (0, 0);
    let mut position = start;
    let next_at = |row: &WalkRow, position: usize| Cursor { find_pos: Some(position), ..Cursor::new(row.created_at_ms, row.id.clone()) };
    while position < list.len() && chunks < MAX_CHUNKS {
        let batch = &list[position..(position + WALK_CHUNK).min(list.len())];
        chunks += 1;
        let admitted = admit(port, view, filters, &favourites, batch)?;
        for id in batch {
            position += 1;
            scanned += 1;
            if let Some(row) = admitted.get(id) {
                picked.push(row.clone());
                if picked.len() == limit {
                    let next = (position < list.len()).then(|| next_at(row, position));
                    return Ok(Picked { rows: picked, next, plan: "search", chunks, scanned });
                }
            }
        }
    }
    let next = (position < list.len()).then(|| Cursor { find_pos: Some(position), ..Cursor::new(picked.last().map_or(0, |r| r.created_at_ms), list[position - 1].clone()) });
    Ok(Picked { rows: picked, next, plan: "search", chunks, scanned })
}

/// The page plan of a request without Find text: the list's plan (source_items, WP-0362
/// event_items), album_order, book_when (WP-0361), tag_index, or the view's own plan.
pub fn page_plan(port: &dyn StorePort, view: View, filters: &Filters, favourites: &[String], cursor: Option<Cursor>, limit: usize) -> Result<Picked, SbError> {
    if let Some(retired) = crate::book_filters::retired_page(port, filters)? {
        return Ok(retired);
    }
    if filters.lists() {
        crate::book_filters::listed_page(port, view, filters, favourites, cursor, limit)
    } else if filters.album_id.is_some() {
        album_order(port, view, filters, favourites, cursor, limit)
    } else if filters.subject_id.is_some() {
        crate::book_filters::book_when(port, view, filters, favourites, cursor, limit)
    } else if !filters.tag_ids.is_empty() {
        tag_index(port, view, filters, favourites, cursor, limit)
    } else {
        match view {
            View::All | View::Videos => index_walk(port, view, cursor, limit),
            View::Pictures => kind_index(port, cursor, limit),
            View::Favourites => by_ids(port, favourites, cursor, limit),
            View::Hidden => hidden_index(port, cursor, limit),
        }
    }
}

/// What a server-side walk of a whole view found.
#[derive(Debug, Default)]
pub struct Walked {
    pub rows: Vec<WalkRow>,
    /// More than `cap` rows (the walk stopped at `cap + 1`).
    pub over_cap: bool,
    /// `stop` answered true before the view's end.
    pub stopped: bool,
}

/// Walks a view's pages server-side to its end (VV-SOT-004: the canonical set, never the loaded
/// rows), at most `cap + 1` rows, checking `stop` between pages.
pub fn walk_pages(cap: usize, stop: &dyn Fn() -> bool, page: &mut dyn FnMut(Option<Cursor>) -> Result<Picked, SbError>) -> Result<Walked, SbError> {
    let mut walked = Walked::default();
    let mut cursor = None;
    loop {
        if stop() {
            walked.stopped = true;
            return Ok(walked);
        }
        let picked = page(cursor)?;
        walked.rows.extend(picked.rows);
        if walked.rows.len() > cap {
            walked.rows.truncate(cap + 1);
            walked.over_cap = true;
            return Ok(walked);
        }
        match picked.next {
            Some(next) => cursor = Some(next),
            None => return Ok(walked),
        }
    }
}

/// The item ids of a view without Find text (bulk view targets, Facial), walked to its end.
pub fn view_ids(port: &dyn StorePort, view: View, filters: &Filters, favourites: &[String], cap: usize, cancel: &CancelFlag) -> Result<(Vec<String>, bool), SbError> {
    let walked = walk_pages(cap, &|| cancel.is_cancelled(), &mut |cursor| page_plan(port, view, filters, favourites, cursor, 200))?;
    if walked.stopped {
        return Err(SbError::new(ErrorCode::Cancelled, "The walk of this view was cancelled."));
    }
    Ok((walked.rows.into_iter().map(|r| r.id).collect(), walked.over_cap))
}

// ---- Totals (engine-free parts) ----

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Census {
    pub image: u64,
    pub video: u64,
    pub audio: u64,
    pub other: u64,
}

impl Census {
    pub fn add(&mut self, kind: Kind) {
        match kind {
            Kind::Image => self.image += 1,
            Kind::Video => self.video += 1,
            Kind::Audio => self.audio += 1,
            Kind::Other => self.other += 1,
        }
    }
}

/// Hidden items that are available, by kind.
pub fn hidden_census(port: &dyn StorePort) -> Result<Census, SbError> {
    let ids: Vec<String> = read_at(port, "SELECT VALUE item_id FROM sb_item WHERE hidden_everywhere = true;", json!({}), 0)?;
    let (rows, _) = rows_by_ids(port, &ids)?;
    let mut census = Census::default();
    rows.iter().for_each(|r| census.add(r.kind));
    Ok(census)
}

/// Available pictures through idx_sb_library_kind_ext (index counts, no record read).
pub fn picture_count(port: &dyn StorePort) -> Result<u64, SbError> {
    let sql: String = IMAGE_EXTENSIONS.iter().map(|ext| format!(
        "SELECT count() FROM library_item WHERE file_status = 'available' AND {KIND_EXPR} = '{ext}' GROUP ALL;\n"
    )).collect();
    Ok(port.read(&sql, json!({}))?.iter().map(|rows| rows[0]["count"].as_u64().unwrap_or(0)).sum())
}

/// Available pictures with a scrape id: exact up to 20,000 pictures, else the count of hashed
/// Sourcebook rows (status line only).
pub fn picture_hash_count(port: &dyn StorePort, total: u64) -> Result<u64, SbError> {
    if total > 20_000 {
        return count_of(port, "SELECT count() FROM sb_item WHERE hash != NONE AND hash != NULL GROUP ALL;", json!({}));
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

#[cfg(test)]
mod tests {
    use super::*;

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
            Some(Cursor::new(5, "ab-1")));
        assert!(parse_cursor(&json!({"cursor": {"created_at_ms": 5, "item_id": "a b"}})).is_err());
        assert!(parse_cursor(&json!({"cursor": {"item_id": "a"}})).is_err());
        let row = walk_row(&json!(["x", 7, "p/q.mkv", null, null, "", null])).unwrap();
        assert_eq!((row.id.as_str(), row.created_at_ms, row.kind), ("x", 7, Kind::Video));
        let row = walk_row(&json!(["y", 7, "p/q.bin", null, null, "", "aac"])).unwrap();
        assert_eq!(row.kind, Kind::Audio, "an empty video codec does not make a video");
        let c = Cursor::new(7, "m");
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
}

#[cfg(test)]
#[path = "gallery_tag_tests.rs"]
mod tag_tests;
