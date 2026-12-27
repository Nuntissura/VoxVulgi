//! The calendar reads (VV-0362-TD-014 to TD-016, TD-034): the page, the strip, one event, the
//! gallery's event filter and marks, an item's events, and the EXPLAIN list. Retired events never
//! show; a page is a server-side keyset walk in a fixed order (`event_id` breaks every tie), so
//! pages never repeat or skip, with its counts counted by the store (D12); whole rows, placed items
//! and tiles are read only for the page's events. The strip reads the view in one request.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use voxvulgi_annotations::depth::{month_colour, Colour};
use voxvulgi_kernel::store_ext::read_at;
use voxvulgi_kernel::when::{day_of, weekday};
use voxvulgi_kernel::{SbError, StorePort};

use crate::rows::{
    attachments_of_event, event_map, event_rows, normal_id, origin_rows, placements_of_items, EventRow, PlacementRow, EVENT_COLS, EVSUB_COLS, PLACE_COLS,
};
use crate::{MAX_FILTER_ITEMS, MAX_STRIP_YEARS, PAGE_DEFAULT, PAGE_MAX, TILES_PER_ROW};

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// Every active event (idx_sb_event_day).
pub const ACTIVE_EVENTS_SQL: &str = "SELECT event_id, origin, import_id, name, names_json, kind, when_json, precision, earliest_day, latest_day, sort_day, start_ms, offset_min, zone, venue, city, confirm_state, label_basis, folded, vault_status, career_phase, evidence_url, published_on, timeline_state, state, merged_into, subjects_json, def_source, rev, field_save, last_op_id, last_op_hash, actor, created_at_ms, updated_at_ms FROM sb_event WHERE state = 'active';";
/// The placed items of events, the columns a row counts (idx_sb_place_event; D12: whole rows of a
/// page's 2,100 placements were 75 ms of a 256 ms page on an S-shaped store).
pub const PLACED_SQL: &str = "SELECT event_id, item_id, state, how, named FROM sb_placement WHERE event_id IN $ids AND state IN ['confirmed', 'by_date'];";
/// The kind rule's library columns and a tile's duration (D12: whole library rows were 119 ms), each
/// row read once: the other key form only when the first finds none.
pub const LIBRARY_KIND_SQL: &str = "SELECT vv_id, media_path, width, video_codec, audio_codec, duration_ms, file_status FROM $ids.map(|$i| type::record('library_item', $i).* ?? (IF type::is_uuid($i) OR string::is_uuid($i) { type::record('library_item', IF type::is_uuid($i) { <string>$i } ELSE { <uuid>$i }).* } ELSE { NONE })) WHERE vv_id != NONE;";
/// The active attachments of events (idx_sb_attach_event).
pub const EVENT_ATTACHMENTS_SQL: &str = "SELECT event_id, attachment_id FROM sb_attachment WHERE event_id IN $ids AND state = 'active';";
/// Library rows by id, both key forms (the gallery's `lib_records` expression).
pub const LIBRARY_SQL: &str = "SELECT vv_id, created_at_ms, media_path, width, height, video_codec, audio_codec, title, duration_ms, source_type, source_uri, container, thumbnail_path, file_status FROM array::concat($ids.map(|$i| type::record('library_item', $i)), $ids.filter(|$i| type::is_uuid($i) OR string::is_uuid($i)).map(|$i| type::record('library_item', IF type::is_uuid($i) { <string>$i } ELSE { <uuid>$i }))) WHERE vv_id != NONE;";

/// The five words of the notes' eleven statuses (VV-0362-POLICY-026); any other word is "Unclear".
pub fn status_word(status: &str) -> &'static str {
    match status {
        "announced" | "tentative" | "confirmed" | "reinstated" => "Coming up",
        "changed" | "postponed" => "Moved",
        "cancelled" => "Cancelled",
        "occurred-awaiting-proof" | "occurred-verified" | "corrected" => "Happened",
        _ => "Unclear",
    }
}

/// `Sun 30 Nov 2025`.
pub fn long_day(day: u32) -> String {
    format!("{} {} {} {}", DAYS[weekday(day) as usize], day % 100, MONTHS[(day / 100 % 100).clamp(1, 12) as usize - 1], day / 10_000)
}

/// The day text of an event: "Sun 30 Nov 2025", "Dec 2024" (month), "2024" (year), "14-15 Dec
/// 2026" (a span in one month), "14 Dec 2026 - 2 Jan 2027", "about 30 Nov 2025" (approximate).
pub fn day_text(e: &EventRow) -> String {
    let (a, b) = (e.earliest_day, e.latest_day);
    let month = |d: u32| MONTHS[(d / 100 % 100).clamp(1, 12) as usize - 1];
    match e.precision.as_str() {
        "year" => format!("{}", a / 10_000),
        "month" => format!("{} {}", month(a), a / 10_000),
        "approximate" => format!("about {}", long_day(voxvulgi_kernel::when::add_days(a, crate::APPROXIMATE_DAYS))),
        _ if a == b => long_day(a),
        _ if a / 100 == b / 100 => format!("{}-{} {} {}", a % 100, b % 100, month(a), a / 10_000),
        _ => format!("{} {} {} - {} {} {}", a % 100, month(a), a / 10_000, b % 100, month(b), b / 10_000),
    }
}

/// "19:00 Seoul time" style text of a timed event (empty when its time is not known).
pub fn time_text(e: &EventRow) -> String {
    match (e.start_ms, e.offset_min) {
        (Some(ms), Some(off)) => {
            let minute = (ms + i64::from(off) * 60_000).rem_euclid(86_400_000) / 60_000;
            format!("{:02}:{:02} {}", minute / 60, minute % 60, e.zone.as_deref().unwrap_or(""))
        }
        _ => String::new(),
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct LibRow {
    #[serde(default, deserialize_with = "crate::rows::id_text")]
    vv_id: String,
    media_path: Option<String>,
    width: Option<Value>,
    video_codec: Option<String>,
    audio_codec: Option<String>,
    file_status: Option<String>,
}

const IMAGE_EXT: [&str; 11] = ["jpg", "jpeg", "png", "webp", "gif", "bmp", "tif", "tiff", "svg", "avif", "heic"];
const VIDEO_EXT: [&str; 5] = ["mp4", "mkv", "webm", "mov", "avi"];

/// `picture` or `video` (the gallery's kind rule for these two; anything else `other`).
fn kind_of(row: &LibRow) -> &'static str {
    let ext = row.media_path.as_deref().and_then(|p| p.rsplit_once('.')).map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    if IMAGE_EXT.contains(&ext.as_str()) {
        "picture"
    } else if VIDEO_EXT.contains(&ext.as_str()) || row.video_codec.is_some() || (row.width.as_ref().is_some_and(|w| !w.is_null()) && row.audio_codec.is_none()) {
        "video"
    } else {
        "other"
    }
}

/// Normalised, unique item ids.
fn unique_items(ids: &[String]) -> Vec<String> {
    ids.iter().map(|i| normal_id(i)).collect::<BTreeSet<_>>().into_iter().collect()
}

/// The available library rows of a [`LIBRARY_SQL`] result, as raw values and their kind.
fn library_of(rows: Vec<Value>) -> impl Iterator<Item = (String, (Value, &'static str))> {
    rows.into_iter().filter_map(|row| {
        let lib: LibRow = serde_json::from_value(row.clone()).unwrap_or_default();
        lib.file_status.as_deref().is_none_or(|s| s == "available").then(|| (lib.vv_id.clone(), (row, kind_of(&lib))))
    })
}

/// Library rows (available or not) by id, as raw values and their kind.
pub fn library_rows(port: &dyn StorePort, ids: &[String]) -> Result<HashMap<String, (Value, &'static str)>, SbError> {
    let mut out = HashMap::new();
    for chunk in unique_items(ids).chunks(crate::rows::READ_CHUNK) {
        out.extend(library_of(read_at(port, LIBRARY_SQL, json!({"ids": chunk}), 0)?));
    }
    Ok(out)
}

#[derive(Deserialize)]
struct Flags {
    #[serde(deserialize_with = "crate::rows::id_text")]
    item_id: String,
    #[serde(default)]
    hidden_everywhere: Option<bool>,
    #[serde(default)]
    removed: Option<bool>,
}

fn flags_of(rows: Vec<Flags>) -> impl Iterator<Item = (String, (bool, bool))> {
    rows.into_iter().map(|f| (f.item_id, (f.hidden_everywhere.unwrap_or(false), f.removed.unwrap_or(false))))
}

/// (hidden everywhere, removed) of items by point reads (absent rows: neither).
pub fn item_flags(port: &dyn StorePort, ids: &[String]) -> Result<HashMap<String, (bool, bool)>, SbError> {
    let mut out = HashMap::new();
    for chunk in unique_items(ids).chunks(crate::rows::READ_CHUNK) {
        out.extend(flags_of(read_at(port, voxvulgi_adopt::shelf::FLAGS_SQL, json!({"ids": chunk}), 0)?));
    }
    Ok(out)
}

/// Statement `index` of a multi-statement read, decoded.
fn take<T: serde::de::DeserializeOwned>(results: &mut [Value], index: usize) -> Result<T, SbError> {
    let value = results.get_mut(index).map(Value::take).ok_or_else(|| voxvulgi_kernel::store_ext::decode("a statement result is missing"))?;
    serde_json::from_value(value).map_err(|e| voxvulgi_kernel::store_ext::decode(&e.to_string()))
}

/// The keyset cursor of the page.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct PageCursor {
    /// `coming` or `past`.
    pub phase: String,
    pub sort_day: u32,
    pub event_id: String,
}

/// `sourcebook.calendar.page`'s input.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PageRequest {
    #[serde(default)]
    pub subject_id: Option<String>,
    #[serde(default)]
    pub show_all: bool,
    pub today: u32,
    #[serde(default)]
    pub cursor: Option<PageCursor>,
    #[serde(default)]
    pub around_day: Option<u32>,
    #[serde(default)]
    pub limit: Option<usize>,
}

/// The keys of a subject's linked active events (idx_sb_evsub_day).
pub const SUBJECT_EVENT_KEYS_SQL: &str = "SELECT VALUE event_id FROM sb_event_subject WHERE subject_id = $s AND state = 'active' AND linked = true;";
/// The keys of every active event (idx_sb_event_day).
pub const ACTIVE_EVENT_KEYS_SQL: &str = "SELECT VALUE event_id FROM sb_event WHERE state = 'active';";
/// The columns a view needs to choose, order and count its events; whole rows are read only for
/// the events a page answers (MT-02 remediation of A11: whole rows of every event cost 60 ms).
pub const EVENT_VIEW_COLS: &str = "event_id, sort_day, earliest_day, latest_day, confirm_state, state, origin, folded, import_id, label_basis, rev";
/// The stored colour cells of a page's events by record key (WP-0363; `details`' fourth statement).
pub const CELL_SQL: &str = "SELECT event_id, ev_rev, colour, label, reason, n, m, oor, since_day, a, b, as_of_day FROM $ids.map(|$k| type::record('sb_cell', $k)) WHERE event_id != NONE;";
/// The view's colour cells by record key (WP-0363; the strip's last statement).
pub const CELL_VIEW_SQL: &str = "SELECT event_id, ev_rev, colour, oor FROM $ids.map(|$k| type::record('sb_cell', $k)) WHERE event_id != NONE;";
/// Placed (confirmed or by-date) items per event, counted by the store (idx_sb_place_event): the
/// whole placement rows of a view (6,000 rows, 3 MB) were 265 ms of a 278 ms page.
pub const PLACED_COUNTS_SQL: &str = "SELECT event_id, count() AS n FROM sb_placement WHERE event_id IN $ids AND state IN ['confirmed', 'by_date'] GROUP BY event_id;";

/// Colour cells by event id (statement `index` of a [`CELL_SQL`] or [`CELL_VIEW_SQL`] request).
fn cells_at(results: &mut [Value], index: usize) -> Result<HashMap<String, Value>, SbError> {
    Ok(take::<Vec<Value>>(results, index)?.into_iter().map(|c| (c["event_id"].as_str().unwrap_or_default().to_owned(), c)).collect())
}

/// The cell of a past event computed for its rev; an upcoming event's or a stale cell is no cell.
fn fresh<'a>(cell: Option<&'a Value>, e: &EventRow, today: u32) -> Option<&'a Value> {
    cell.filter(|c| e.latest_day < today && c["ev_rev"].as_u64() == Some(e.rev))
}

/// One request (VV-0362-TD-020; the strip): the view's keys (a subject's linked events, or every
/// active event), their events (view columns), placed counts and colour cells.
fn read_view(port: &dyn StorePort, subject_id: Option<&str>) -> Result<(Vec<EventRow>, HashMap<String, usize>, HashMap<String, Value>), SbError> {
    #[derive(Deserialize)]
    struct Count {
        event_id: String,
        #[serde(default)]
        n: usize,
    }
    let keys = if subject_id.is_some() { SUBJECT_EVENT_KEYS_SQL } else { ACTIVE_EVENT_KEYS_SQL };
    let sql = format!("LET $ids = {keys}\n{};\n{PLACED_COUNTS_SQL}\n{CELL_VIEW_SQL}", by_keys_of("$ids", EVENT_VIEW_COLS));
    let mut out = port.read(&sql, subject_id.map_or_else(|| json!({}), |s| json!({"s": normal_id(s)})))?;
    let mut events: Vec<EventRow> = take(&mut out, 1)?;
    events.retain(EventRow::is_active);
    let counts: Vec<Count> = take(&mut out, 2)?;
    Ok((events, counts.into_iter().map(|c| (c.event_id, c.n)).collect(), cells_at(&mut out, 3)?))
}

/// `SELECT <cols>` of the `sb_event` rows keyed by the list `param` (no trailing `;`).
fn by_keys_of(param: &str, cols: &str) -> String {
    format!("SELECT {cols} FROM {param}.map(|$k| type::record('sb_event', $k)) WHERE event_id != NONE")
}

/// The events a page answers in one request: their whole rows, placed items, active attachment
/// counts and colour cells.
type Details = (BTreeMap<String, EventRow>, HashMap<String, Vec<PlacementRow>>, HashMap<String, usize>, HashMap<String, Value>, HashMap<String, usize>);

fn details(port: &dyn StorePort, ids: &[String], attachments_sql: &str) -> Result<Details, SbError> {
    if ids.is_empty() {
        return Ok(Default::default());
    }
    let sql = format!("{};\n{PLACED_SQL}\n{attachments_sql}\n{}\n{CELL_SQL}", by_keys_of("$ids", EVENT_COLS), crate::sources::SQL);
    let mut out = port.read(&sql, json!({"ids": ids}))?;
    let rows: Vec<EventRow> = take(&mut out, 0)?;
    let mut placements: HashMap<String, Vec<PlacementRow>> = HashMap::new();
    for row in take::<Vec<PlacementRow>>(&mut out, 1)? {
        placements.entry(row.event_id.clone()).or_default().push(row);
    }
    let mut attach: HashMap<String, usize> = HashMap::new();
    for r in take::<Vec<Value>>(&mut out, 2)? {
        *attach.entry(r["event_id"].as_str().unwrap_or_default().to_owned()).or_default() += 1;
    }
    let counts = crate::sources::counts(&rows, &placements, take(&mut out, 3)?, take(&mut out, 4)?, take(&mut out, 6)?);
    Ok((rows.into_iter().map(|r| (r.event_id.clone(), r)).collect(), placements, attach, cells_at(&mut out, 7)?, counts))
}

pub struct TimelineEvent {
    pub event: EventRow,
    pub source_count: usize,
    pub media_count: usize,
}

/// Count active placements and picture attachments, excluding link-only attachments.
pub fn timeline_events(port: &dyn StorePort, ids: &[String]) -> Result<BTreeMap<String, TimelineEvent>, SbError> {
    let pictures = "SELECT event_id FROM sb_attachment WHERE event_id IN $ids AND state = 'active' AND kind = 'picture';";
    let (events, placements, attachments, _, sources) = details(port, ids, pictures)?;
    Ok(events.into_iter().filter(|(_, event)| event.is_active()).map(|(id, event)| {
        let media_count = placements.get(&id).map_or(0, Vec::len) + attachments.get(&id).copied().unwrap_or(0);
        let source_count = sources[&id];
        (id, TimelineEvent { event, media_count, source_count })
    }).collect())
}

/// The placed items of events, by event id.
fn placements_of(port: &dyn StorePort, ids: &[String]) -> Result<HashMap<String, Vec<PlacementRow>>, SbError> {
    let mut out: HashMap<String, Vec<PlacementRow>> = HashMap::new();
    for chunk in ids.chunks(crate::rows::READ_CHUNK) {
        for row in read_at::<Vec<PlacementRow>>(port, PLACED_SQL, json!({"ids": chunk}), 0)? {
            out.entry(row.event_id.clone()).or_default().push(row);
        }
    }
    Ok(out)
}

/// The answer of one event row (VV-0362-TD-014's `EventRowAnswer`).
#[allow(clippy::too_many_arguments)]
fn row_answer(e: &EventRow, placements: &[PlacementRow], library: &HashMap<String, (Value, &'static str)>, flags: &HashMap<String, (bool, bool)>, names: &HashMap<String, (String, bool)>, attachments: usize, cell: Option<&Value>, today: u32, now_ms: i64) -> Value {
    let cell = fresh(cell, e, today);
    let depth = cell.map(|c| json!({
        "label": c["label"], "n": c["n"], "m": c["m"], "out_of_reach": c["oor"], "since_day": c["since_day"], "a": c["a"], "b": c["b"], "as_of_day": c["as_of_day"], "action": null, "waiting": null,
    }));
    let placed: Vec<&PlacementRow> = placements.iter().filter(|p| p.is_placed()).collect();
    let shown: Vec<&&PlacementRow> = placed.iter().filter(|p| !flags.get(&p.item_id).is_some_and(|f| f.0 || f.1) && library.contains_key(&p.item_id)).collect();
    let count_kind = |k: &str| shown.iter().filter(|p| library.get(&p.item_id).is_some_and(|l| l.1 == k)).count();
    let tiles: Vec<Value> = shown.iter().take(TILES_PER_ROW).map(|p| {
        let (row, kind) = &library[&p.item_id];
        json!({"item_id": p.item_id, "kind": kind, "duration_ms": row.get("duration_ms").cloned().unwrap_or(Value::Null)})
    }).collect();
    let word = match (e.origin.as_str(), e.vault_status.as_deref()) {
        ("vault", Some(s)) => Some(status_word(s)),
        ("vault", None) => Some("No longer in your notes"),
        _ => None,
    };
    let subjects: Vec<Value> = e.subject_ids().iter().map(|s| {
        let (name, listed) = names.get(s).cloned().unwrap_or_else(|| ("(no longer listed)".into(), false));
        json!({"subject_id": s, "name": name, "listed": listed})
    }).collect();
    json!({
        "event_id": e.event_id, "name": e.name, "other_names": e.names(), "kind": e.kind, "day_text": day_text(e), "earliest_day": e.earliest_day,
        "latest_day": e.latest_day, "precision": e.precision, "start_ms": e.start_ms, "offset_min": e.offset_min, "zone": e.zone, "venue": e.venue, "city": e.city,
        "confirm_state": e.confirm_state, "origin": e.origin, "label_basis": e.label_basis, "folded": e.folded, "vault_status": e.vault_status,
        "career_phase": e.career_phase, "evidence_url": e.evidence_url, "published_on": e.published_on,
        "timeline_state": e.effective_timeline_state(), "can_confirm": e.can_confirm(now_ms),
        "status_word": word, "passed_unproven": word == Some("Coming up") && e.latest_day < today, "subjects": subjects,
        "pictures": count_kind("picture"), "videos": count_kind("video"), "hidden": placed.len() - shown.len(),
        "by_date": placed.iter().filter(|p| p.state == "by_date").count(), "by_date_named": placed.iter().filter(|p| p.state == "by_date" && p.named).count(),
        "placed_by_you": placed.iter().filter(|p| p.state == "confirmed" && p.how == "operator").count(), "tiles": tiles, "attachments": attachments,
        "upcoming": e.latest_day >= today, "colour": cell.map(|c| &c["colour"]), "colour_reason": cell.map(|c| &c["reason"]), "depth": depth, "rev": e.rev,
    })
}

/// Requests of a page's item reads sent at once, each of at least `READ_CHUNK` items (D12 round 2:
/// one request of 6,164 point reads was 78 of a 130 ms page on profile S's own store; the server
/// answers concurrent requests in parallel). With the page's counts joined first, a page never has
/// more than 2 reads in flight (VV-0362-TD-042: reads run at most 2 at once).
pub const PARALLEL_READS: usize = 2;

/// `f` of each input in order, each on its own thread when there are several.
fn parallel<I: Sync, T: Send>(inputs: &[I], f: impl Fn(&I) -> Result<T, SbError> + Sync) -> Result<Vec<T>, SbError> {
    let f = &f;
    std::thread::scope(|s| {
        let threads: Vec<_> = inputs.iter().map(|i| s.spawn(move || f(i))).collect();
        threads.into_iter().map(|t| t.join().unwrap_or_else(|_| Err(voxvulgi_kernel::store_ext::decode("a read thread stopped")))).collect()
    })
}

/// Row answers of `events` (placements and attachment counts given): the kind columns and flags of
/// their placed items (in [`PARALLEL_READS`] parts sent at once) and the subject names (with the
/// first part) (VV-0362-TD-020; D12).
fn answers(port: &dyn StorePort, events: &[&EventRow], (placements, attach, cells): (&HashMap<String, Vec<PlacementRow>>, &HashMap<String, usize>, &HashMap<String, Value>), today: u32, now_ms: i64) -> Result<Vec<Value>, SbError> {
    let items: Vec<String> = unique_items(&events.iter().flat_map(|e| placements.get(&e.event_id).into_iter().flatten().filter(|p| p.is_placed()).map(|p| p.item_id.clone())).collect::<Vec<_>>());
    let subjects: Vec<String> = events.iter().flat_map(|e| e.subject_ids()).collect::<BTreeSet<_>>().into_iter().collect();
    let mut parts: Vec<(usize, &[String])> = items.chunks(items.len().div_ceil(PARALLEL_READS).max(crate::rows::READ_CHUNK)).enumerate().collect();
    if parts.is_empty() {
        parts.push((0, &[]));
    }
    let read = |(n, part): &(usize, &[String])| -> Result<(Vec<Value>, Vec<Flags>, Vec<voxvulgi_subjects::SubjectRow>), SbError> {
        let (first, chunks) = (*n == 0, part.chunks(crate::rows::READ_CHUNK).collect::<Vec<_>>());
        let mut sql: Vec<String> = Vec::new();
        let mut params = json!({"keys": subjects});
        for (i, chunk) in chunks.iter().enumerate() {
            sql.push(LIBRARY_KIND_SQL.replace("$ids", &format!("$i{i}")));
            sql.push(voxvulgi_adopt::shelf::FLAGS_SQL.replace("$ids", &format!("$i{i}")));
            params[format!("i{i}")] = json!(chunk);
        }
        let with_subjects = first && !subjects.is_empty();
        if with_subjects {
            sql.push(voxvulgi_subjects::rows::READ_SUBJECTS_SQL.to_owned());
        }
        let (mut library, mut flags, mut names) = (Vec::new(), Vec::new(), Vec::new());
        if !sql.is_empty() {
            let mut out = port.read(&sql.join("\n"), params)?;
            for i in 0..chunks.len() {
                library.extend(take::<Vec<Value>>(&mut out, 2 * i)?);
                flags.extend(take::<Vec<Flags>>(&mut out, 2 * i + 1)?);
            }
            if with_subjects {
                names = take(&mut out, 2 * chunks.len())?;
            }
        }
        Ok((library, flags, names))
    };
    let (mut library, mut flags, mut names) = (HashMap::new(), HashMap::new(), HashMap::new());
    for (rows, flagged, subject_rows) in parallel(&parts, read)? {
        library.extend(library_of(rows));
        flags.extend(flags_of(flagged));
        names.extend(subject_rows.into_iter().map(|r| (normal_id(&r.subject_id), (r.name.clone(), r.is_active()))));
    }
    let empty = Vec::new();
    Ok(events.iter().map(|e| row_answer(e, placements.get(&e.event_id).unwrap_or(&empty), &library, &flags, &names, attach.get(&e.event_id).copied().unwrap_or(0), cells.get(&e.event_id), today, now_ms)).collect())
}

/// Rows of one page walk statement.
pub const WALK: usize = 200;

/// The page walk's statements (D12): a server-side keyset over idx_sb_evsub_day (a subject's linked
/// events, then their view columns by key) or idx_sb_event_day, ORDER BY in index order with LIMIT:
/// from day `$sd` on (`asc`) or back (inclusive), or after the cursor (`$sd`, `$id`): the rest of
/// its day, then the days beyond.
pub fn walk_sql(subject: bool, asc: bool, after: bool) -> Vec<String> {
    let (op, dir) = if asc { (">", "ASC") } else { ("<", "DESC") };
    let one = |cond: String, order: String| if subject {
        format!("LET $w = SELECT VALUE event_id FROM sb_event_subject WHERE subject_id = $s AND state = 'active' AND {cond} AND linked = true ORDER BY {order} LIMIT {WALK};\n{};", by_keys_of("$w", EVENT_VIEW_COLS))
    } else {
        format!("SELECT {EVENT_VIEW_COLS} FROM sb_event WHERE state = 'active' AND {cond} ORDER BY {order} LIMIT {WALK};")
    };
    if after {
        vec![one(format!("sort_day = $sd AND event_id {op} $id"), format!("event_id {dir}")), one(format!("sort_day {op} $sd"), format!("sort_day {dir}, event_id {dir}"))]
    } else {
        vec![one(format!("sort_day {op}= $sd"), format!("sort_day {dir}, event_id {dir}"))]
    }
}

/// Walks the view in one direction from `from` (Ok: after a cursor's day and event; Err: from a day
/// on, inclusive) until `want` rows pass `keep` or the view ends: (kept rows, the view ended).
fn walk(port: &dyn StorePort, subject: Option<&str>, asc: bool, mut from: Result<(u32, String), u32>, want: usize, keep: &dyn Fn(&[EventRow]) -> Result<Vec<bool>, SbError>) -> Result<(Vec<EventRow>, bool), SbError> {
    let mut out = Vec::new();
    loop {
        let mut params = json!({"s": subject.map(normal_id)});
        match &from {
            Ok((sd, id)) => {
                params["sd"] = json!(sd);
                params["id"] = json!(id);
            }
            Err(sd) => params["sd"] = json!(sd),
        }
        let results = port.read(&walk_sql(subject.is_some(), asc, from.is_ok()).join("\n"), params)?;
        let mut rows: Vec<EventRow> = Vec::new();
        for r in results.into_iter().filter(Value::is_array) {
            rows.extend(serde_json::from_value::<Vec<EventRow>>(r).map_err(|e| voxvulgi_kernel::store_ext::decode(&e.to_string()))?);
        }
        rows.sort_by(|a, b| if asc { (a.sort_day, &a.event_id).cmp(&(b.sort_day, &b.event_id)) } else { (b.sort_day, &b.event_id).cmp(&(a.sort_day, &a.event_id)) });
        let ended = rows.len() < WALK;
        rows.truncate(WALK);
        let Some(last) = rows.last() else { return Ok((out, true)) };
        from = Ok((last.sort_day, last.event_id.clone()));
        rows.retain(EventRow::is_active);
        let kept = keep(&rows)?;
        out.extend(rows.into_iter().zip(kept).filter(|(_, k)| *k).map(|(r, _)| r));
        if out.len() >= want || ended {
            return Ok((out, ended));
        }
    }
}

/// The view's held-back and import counts, counted by the store so no whole view comes to the app
/// (D12), read beside the page's walk (D12 round 2): results 5 (past events not in the default
/// view by folded, origin and confirmation), 6 (view events by import, confirmation and basis) and
/// 7 (the import records).
pub fn counts_sql(subject: bool) -> String {
    let keys = if subject { SUBJECT_EVENT_KEYS_SQL } else { ACTIVE_EVENT_KEYS_SQL };
    [
        format!("LET $v = {keys}"),
        format!("LET $e = {};", by_keys_of("$v", "event_id, sort_day, latest_day, confirm_state, origin, folded, import_id, label_basis")),
        "LET $past = $e.filter(|$x| $x.latest_day < $today);".into(),
        "LET $conf = $past.filter(|$x| $x.confirm_state = 'confirmed').map(|$x| $x.event_id);".into(),
        "LET $lit = array::distinct((SELECT VALUE event_id FROM sb_placement WHERE event_id IN $conf AND state IN ['confirmed', 'by_date']));".into(),
        "SELECT folded, origin, confirm_state, count() AS n FROM $past WHERE event_id NOT IN $lit GROUP BY folded, origin, confirm_state;".into(),
        "SELECT import_id, confirm_state, label_basis, count() AS n FROM $e WHERE import_id != NONE GROUP BY import_id, confirm_state, label_basis;".into(),
        crate::rows::imports_sql(),
    ].join("\n")
}

/// The view's first coming day (result 2), the start of a page without cursor or day.
pub fn first_coming_sql(subject: bool) -> String {
    let keys = if subject { SUBJECT_EVENT_KEYS_SQL } else { ACTIVE_EVENT_KEYS_SQL };
    format!("LET $v = {keys}\nLET $e = {};\nRETURN math::min($e.filter(|$x| $x.latest_day >= $today).map(|$x| $x.sort_day));", by_keys_of("$v", "sort_day, latest_day"))
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Counted {
    folded: Option<bool>,
    origin: Option<String>,
    import_id: Option<String>,
    confirm_state: Option<String>,
    label_basis: Option<String>,
    n: u64,
}

/// One page of the calendar (without `notes`, which the command adds): the coming events by day
/// ascending, then the past ones by day descending (`event_id` breaks ties), read by [`walk`] from
/// the cursor; held-back and import counts by [`counts_sql`], read on its own thread meanwhile and
/// joined before the row answers' item reads (at most 2 reads in flight).
pub fn calendar_page(port: &dyn StorePort, req: &PageRequest) -> Result<Value, SbError> {
    calendar_page_at(port, req, voxvulgi_kernel::now_ms())
}

/// The view's day controls sorting. Only the host clock controls confirmation.
pub fn calendar_page_at(port: &dyn StorePort, req: &PageRequest, now_ms: i64) -> Result<Value, SbError> {
    let started = std::time::Instant::now();
    let (limit, today, subject) = (req.limit.unwrap_or(PAGE_DEFAULT).clamp(1, PAGE_MAX), req.today, req.subject_id.as_deref());
    let params = json!({"s": subject.map(normal_id), "today": today});
    let (counts, page) = std::thread::scope(|s| {
        let counts = s.spawn(|| port.read(&counts_sql(subject.is_some()), params.clone()));
        let page = page_rows(port, req, limit, &params);
        (counts.join().unwrap_or_else(|_| Err(voxvulgi_kernel::StoreError::Decode("a read thread stopped".into()))), page)
    });
    let ((page_ids, (whole, placements, attach, cells, sources), next), mut out) = (page?, counts?);
    let full: Vec<&EventRow> = page_ids.iter().filter_map(|id| whole.get(id)).collect();
    let mut rows = answers(port, &full, (&placements, &attach, &cells), today, now_ms)?;
    for (row, event) in rows.iter_mut().zip(full) {
        row["source_count"] = json!(sources[&event.event_id]);
    }
    let mut held = json!({"unconfirmed_job": 0, "from_notes": 0, "folded_clusters": 0, "no_pictures": 0});
    for c in take::<Vec<Counted>>(&mut out, 5)? {
        let confirmed = c.confirm_state.as_deref() == Some("confirmed");
        let bucket = match (c.folded == Some(true), c.origin.as_deref()) {
            (true, _) => "folded_clusters",
            (_, Some("job")) if !confirmed => "unconfirmed_job",
            (_, Some("vault")) if !confirmed => "from_notes",
            _ => "no_pictures",
        };
        held[bucket] = json!(held[bucket].as_u64().unwrap_or(0) + c.n);
    }
    let by_import = take::<Vec<Counted>>(&mut out, 6)?;
    let mut imports: Vec<crate::rows::ImportRow> = take(&mut out, 7)?;
    crate::rows::sort_imports(&mut imports);
    let imports: Vec<Value> = imports.iter().map(|i| {
        let mine: Vec<&Counted> = by_import.iter().filter(|c| c.import_id.as_deref() == Some(i.import_id.as_str())).collect();
        let count = |f: &dyn Fn(&Counted) -> bool| mine.iter().filter(|c| f(c)).map(|c| c.n).sum::<u64>();
        let open = |c: &Counted| c.confirm_state.as_deref() != Some("confirmed");
        json!({
            "import_id": i.import_id, "label": i.label, "events": count(&|_| true), "unconfirmed": count(&open),
            "authority_unconfirmed": count(&|c| open(c) && c.label_basis.as_deref() == Some("authority")), "state": i.state,
        })
    }).collect();
    let plan = if subject.is_some() { "idx_sb_evsub_day" } else { "idx_sb_event_day" };
    Ok(json!({"rows": rows, "next": next, "held_back": held, "imports": imports, "plan": plan, "elapsed_ms": started.elapsed().as_millis() as u64}))
}

/// The events of one page and the cursor of the next: [`walk`] from the cursor, the day asked for or
/// the view's first coming day, then the page's whole rows, placed items and attachments.
fn page_rows(port: &dyn StorePort, req: &PageRequest, limit: usize, params: &Value) -> Result<(Vec<String>, Details, Option<Value>), SbError> {
    let (today, subject) = (req.today, req.subject_id.as_deref());
    // Coming: every coming event; past: in the default view only confirmed ones with a placed item.
    let coming_keep = |rows: &[EventRow]| -> Result<Vec<bool>, SbError> { Ok(rows.iter().map(|e| e.latest_day >= today).collect()) };
    let past_keep = |rows: &[EventRow]| -> Result<Vec<bool>, SbError> {
        let ask: Vec<&String> = rows.iter().filter(|e| e.latest_day < today && e.is_confirmed() && !req.show_all).map(|e| &e.event_id).collect();
        let lit: BTreeSet<String> = if ask.is_empty() { BTreeSet::new() } else { read_at::<Vec<Value>>(port, PLACED_COUNTS_SQL, json!({"ids": ask}), 0)?.iter().filter_map(|c| c["event_id"].as_str().map(str::to_owned)).collect() };
        Ok(rows.iter().map(|e| e.latest_day < today && (req.show_all || lit.contains(&e.event_id))).collect())
    };
    let want = limit + 1;
    let (mut picked, mut past_from): (Vec<(bool, EventRow)>, Result<(u32, String), u32>) = (Vec::new(), Err(today));
    let coming_from = match (&req.cursor, req.around_day) {
        (Some(c), _) if c.phase == "coming" => Some(Ok((c.sort_day, c.event_id.clone()))),
        (Some(c), _) => {
            past_from = Ok((c.sort_day, c.event_id.clone()));
            None
        }
        (None, Some(day)) if day >= today => Some(Err(day)),
        (None, Some(day)) => {
            past_from = Err(day);
            None
        }
        (None, None) => take::<Option<u32>>(&mut port.read(&first_coming_sql(subject.is_some()), params.clone())?, 2).unwrap_or(None).map(Err),
    };
    if let Some(from) = coming_from {
        picked.extend(walk(port, subject, true, from, want, &coming_keep)?.0.into_iter().map(|e| (true, e)));
    }
    if picked.len() < want {
        picked.extend(walk(port, subject, false, past_from, want - picked.len(), &past_keep)?.0.into_iter().map(|e| (false, e)));
    }
    let next = (picked.len() > limit).then(|| json!({"phase": if picked[limit - 1].0 { "coming" } else { "past" }, "sort_day": picked[limit - 1].1.sort_day, "event_id": picked[limit - 1].1.event_id}));
    picked.truncate(limit);
    // Whole rows, placed items and attachments only for the page's events, in the page's order.
    let page_ids: Vec<String> = picked.iter().map(|(_, e)| e.event_id.clone()).collect();
    let details = details(port, &page_ids, EVENT_ATTACHMENTS_SQL)?;
    Ok((page_ids, details, next))
}

/// `sourcebook.calendar.strip`'s input.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct StripRequest {
    #[serde(default)]
    pub subject_id: Option<String>,
    #[serde(default)]
    pub show_all: bool,
    pub today: u32,
}

/// Whether the default view shows an event: confirmed with a placed item, or upcoming.
fn in_default(e: &EventRow, placed: usize, today: u32) -> bool {
    e.latest_day >= today || (e.is_confirmed() && placed > 0)
}

/// Per year holding a shown event (newest first, at most 30) twelve months `{month, events,
/// pictures, size, upcoming, colour, out_of_reach}`; size 0 none, 1 for 1-9, 2 for 10-99, 3 for
/// 100+; colour the roll-up of the shown past events' fresh cells (WP-0363), null without one.
pub fn strip(port: &dyn StorePort, req: &StripRequest) -> Result<Value, SbError> {
    let (events, counts, cells) = read_view(port, req.subject_id.as_deref())?;
    let mut months: BTreeMap<u32, BTreeMap<u32, (u64, u64, bool, Vec<Colour>, bool)>> = BTreeMap::new();
    for e in &events {
        let placed = counts.get(&e.event_id).copied().unwrap_or(0);
        if !req.show_all && !in_default(e, placed, req.today) {
            continue;
        }
        let slot = months.entry(e.sort_day / 10_000).or_default().entry(e.sort_day / 100 % 100).or_default();
        slot.0 += 1;
        slot.1 += placed as u64;
        slot.2 |= e.latest_day >= req.today;
        if let Some(cell) = fresh(cells.get(&e.event_id), e, req.today) {
            slot.3.extend(cell["colour"].as_str().and_then(Colour::parse));
            slot.4 |= cell["oor"].as_u64().unwrap_or(0) > 0;
        }
    }
    let more = months.len() > MAX_STRIP_YEARS;
    let years: Vec<Value> = months.iter().rev().take(MAX_STRIP_YEARS).map(|(year, m)| {
        let list: Vec<Value> = (1..=12).map(|month| {
            let (events, pictures, upcoming, colours, oor) = m.get(&month).cloned().unwrap_or_default();
            let size = match pictures { 0 => 0, 1..=9 => 1, 10..=99 => 2, _ => 3 };
            let colour = month_colour(&colours).map(Colour::as_str);
            json!({"month": month, "events": events, "pictures": pictures, "size": size, "upcoming": upcoming, "colour": colour, "out_of_reach": oor})
        }).collect();
        json!({"year": year, "months": list})
    }).collect();
    Ok(json!({"years": years, "more_years": more}))
}

/// `sourcebook.calendar.event.get`'s answer (also for a retired event); `upcoming` and
/// `passed_unproven` against today in [`crate::DEFAULT_ZONE`] (the command passes the window's
/// `today` when the request carries one, through [`event_get_on`]).
pub fn event_get(port: &dyn StorePort, event_id: &str) -> Result<Value, SbError> {
    let now = voxvulgi_kernel::now_ms();
    event_get_on(port, event_id, day_of(now, crate::placement::default_offset()), now)
}

/// [`event_get`] against the operator's `today` (YYYYMMDD).
pub fn event_get_on(port: &dyn StorePort, event_id: &str, today: u32, now_ms: i64) -> Result<Value, SbError> {
    let (mut whole, placements, attach, cells, sources) = details(port, &[event_id.to_owned()], EVENT_ATTACHMENTS_SQL)?;
    let e = whole.remove(event_id).ok_or_else(|| SbError::new(voxvulgi_kernel::ErrorCode::NotFound, "This event is not known; reload the calendar."))?;
    let mut answer = answers(port, &[&e], (&placements, &attach, &cells), today, now_ms)?.remove(0);
    answer["source_count"] = json!(sources[event_id]);
    let (start, end) = e.when().map_or((Value::Null, Value::Null), |(s, en)| (json!(s), json!(en)));
    let origin = origin_rows(port, &[e.event_id.clone()])?.into_iter().next();
    let raw_rows: Vec<String> = origin.as_ref().and_then(|o| serde_json::from_str::<Vec<Value>>(&o.raw_json).ok()).unwrap_or_default().iter().map(|r| serde_json::to_string(r).unwrap_or_default()).collect();
    let attachments: Vec<Value> = attachments_of_event(port, &e.event_id)?.iter().map(|a| json!({
        "attachment_id": a.attachment_id, "kind": a.kind, "link": a.link, "scrape_id": a.scrape_id, "type": a.file_type, "size": a.size, "state": a.state, "added_at_ms": a.added_at_ms,
    })).collect();
    let extra = json!({
        "when": {"start": start, "end": end}, "raw": {"source_label": origin.as_ref().map(|o| o.source_label.clone()), "rows": raw_rows, "truncated": origin.as_ref().is_some_and(|o| o.truncated)},
        "attachments": attachments, "editable": e.origin != "vault", "import_id": e.import_id, "merged_into": e.merged_into, "state": e.state,
        "field_edited_by_operator": e.def_source.as_deref() == Some("operator") && e.origin != "quick",
    });
    if let (Some(a), Some(x)) = (answer.as_object_mut(), extra.as_object()) {
        a.extend(x.clone());
    }
    Ok(answer)
}

/// The gallery's event filter (`event_id`, `from_day`, `to_day`, `place`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct EventFilter {
    #[serde(default)]
    pub event_id: Option<String>,
    #[serde(default)]
    pub from_day: Option<u32>,
    #[serde(default)]
    pub to_day: Option<u32>,
    #[serde(default)]
    pub place: Option<String>,
}

impl EventFilter {
    pub fn is_empty(&self) -> bool {
        self.event_id.is_none() && self.from_day.is_none() && self.to_day.is_none() && self.place.as_deref().is_none_or(|p| p.trim().is_empty())
    }
}

/// The items the filter selects, in order (the confirmed or by-date placements of matching active
/// events, newest event first, then item id; at most 20,000). None: the filter is empty (no event
/// filter applies). Some(empty): nothing matches, also for a retired event (see [`filter_label`]).
pub fn filter_items(port: &dyn StorePort, f: &EventFilter) -> Result<Option<Vec<String>>, SbError> {
    if f.is_empty() {
        return Ok(None);
    }
    let mut events: Vec<EventRow> = match &f.event_id {
        Some(id) => event_rows(port, std::slice::from_ref(id))?,
        None => read_at(port, ACTIVE_EVENTS_SQL, json!({}), 0)?,
    };
    let place = f.place.as_deref().map(voxvulgi_annotations::fold_tag_name).filter(|p| !p.is_empty());
    events.retain(|e| {
        e.is_active()
            && f.from_day.is_none_or(|from| e.latest_day >= from)
            && f.to_day.is_none_or(|to| e.earliest_day <= to)
            && place.as_ref().is_none_or(|p| [&e.venue, &e.city].iter().any(|t| t.as_deref().is_some_and(|t| voxvulgi_annotations::fold_tag_name(t).contains(p.as_str()))))
    });
    events.sort_by(|a, b| (b.sort_day, &b.event_id).cmp(&(a.sort_day, &a.event_id)));
    let placements = placements_of(port, &events.iter().map(|e| e.event_id.clone()).collect::<Vec<_>>())?;
    let (mut out, mut seen) = (Vec::new(), BTreeSet::new());
    for e in &events {
        let mut items: Vec<&String> = placements.get(&e.event_id).into_iter().flatten().filter(|p| p.is_placed()).map(|p| &p.item_id).collect();
        items.sort();
        for item in items {
            if out.len() < MAX_FILTER_ITEMS && seen.insert(item.clone()) {
                out.push(item.clone());
            }
        }
    }
    Ok(Some(out))
}

/// The label of an event filter for the gallery: the event's name, "(no longer listed)" for a
/// retired or unknown event, None without `event_id`.
pub fn filter_label(port: &dyn StorePort, f: &EventFilter) -> Result<Option<String>, SbError> {
    let Some(id) = &f.event_id else { return Ok(None) };
    Ok(Some(event_map(port, std::slice::from_ref(id))?.remove(id).filter(EventRow::is_active).map_or_else(|| "(no longer listed)".to_owned(), |e| e.name)))
}

/// The placed events of items on active events, newest event first.
fn placed_events(port: &dyn StorePort, item_ids: &[String]) -> Result<Vec<(PlacementRow, EventRow)>, SbError> {
    let placed: Vec<PlacementRow> = placements_of_items(port, item_ids)?.into_iter().filter(PlacementRow::is_placed).collect();
    let events = event_map(port, &placed.iter().map(|p| p.event_id.clone()).collect::<Vec<_>>())?;
    let mut out: Vec<(PlacementRow, EventRow)> = placed.into_iter().filter_map(|p| events.get(&p.event_id).filter(|e| e.is_active()).cloned().map(|e| (p, e))).collect();
    out.sort_by(|a, b| (b.1.sort_day, &b.1.event_id).cmp(&(a.1.sort_day, &a.1.event_id)));
    Ok(out)
}

/// Per item its newest placed event `{event_id, name, day_text, city, state}` (one batched read).
pub fn event_marks(port: &dyn StorePort, item_ids: &[String]) -> Result<HashMap<String, Value>, SbError> {
    let mut out = HashMap::new();
    for (p, e) in placed_events(port, item_ids)? {
        out.entry(p.item_id.clone()).or_insert_with(|| json!({"event_id": e.event_id, "name": e.name, "day_text": day_text(&e), "city": e.city, "state": p.state}));
    }
    Ok(out)
}

fn basis_text(p: &PlacementRow, e: &EventRow) -> String {
    match p.how.as_str() {
        "upload_date" => {
            let after = voxvulgi_kernel::when::days_between(e.latest_day, p.basis_day);
            let when = match after {
                0 if e.earliest_day == e.latest_day => "the day of this event".to_owned(),
                1 => "the day after this event".to_owned(),
                n if n > 1 => format!("{n} days after this event"),
                _ => "during this event".to_owned(),
            };
            format!("uploaded {}, {when}", long_day(p.basis_day).split_once(' ').map_or(String::new(), |(_, d)| d.to_owned()))
        }
        "old_list" => format!("date from the old list: {}", long_day(p.basis_day).split_once(' ').map_or(String::new(), |(_, d)| d.to_owned())),
        "agent" => "placed by an agent".into(),
        "merged" => "moved from a merged event".into(),
        _ => "placed by you".into(),
    }
}

/// `item.get`'s `events` (at most 4): `{event_id, name, kind, day_text, earliest_day, time_text,
/// venue, city, state, how, basis_text}`.
pub fn item_events(port: &dyn StorePort, item_id: &str) -> Result<Value, SbError> {
    let list: Vec<Value> = placed_events(port, &[item_id.to_owned()])?.into_iter().take(4).map(|(p, e)| json!({
        "event_id": e.event_id, "name": e.name, "kind": e.kind, "day_text": day_text(&e), "earliest_day": e.earliest_day, "time_text": time_text(&e),
        "venue": e.venue, "city": e.city, "state": p.state, "how": p.how, "basis_text": basis_text(&p, &e),
    })).collect();
    Ok(json!(list))
}

/// Every page, strip and filter statement with sample parameters, for the EXPLAIN tests.
pub fn plan_statements() -> Vec<(&'static str, String, Value)> {
    let e = "0".repeat(64);
    let s = "7a4f2c1e-9b3d-4e5f-8a6b-0c1d2e3f4a5b";
    // The page walk (D12): each index statement alone (a subject walk's key read without its LET).
    let mut walks = Vec::new();
    for (subject, asc, after) in [(false, true, false), (false, false, false), (false, true, true), (false, false, true), (true, true, false), (true, false, false), (true, true, true), (true, false, true)] {
        for sql in walk_sql(subject, asc, after) {
            let sql = sql.split(";\n").next().unwrap_or_default().trim_start_matches("LET $w = ").trim_end_matches(';').to_owned() + ";";
            walks.push(("page_walk", sql, json!({"s": s, "sd": 20_260_404, "id": e})));
        }
    }
    let mut out = vec![
        ("active_events", ACTIVE_EVENTS_SQL.to_owned(), json!({})),
        ("active_event_keys", ACTIVE_EVENT_KEYS_SQL.to_owned(), json!({})),
        ("subject_event_keys", SUBJECT_EVENT_KEYS_SQL.to_owned(), json!({"s": s})),
        ("placed_counts", PLACED_COUNTS_SQL.to_owned(), json!({"ids": [e]})),
        ("placed_items", PLACED_SQL.to_owned(), json!({"ids": [e]})),
        ("event_attachments", EVENT_ATTACHMENTS_SQL.to_owned(), json!({"ids": [e]})),
        ("events_of_import", format!("SELECT {EVENT_COLS} FROM sb_event WHERE import_id = $i;"), json!({"i": e})),
        ("subjects_of_event", format!("SELECT {EVSUB_COLS} FROM sb_event_subject WHERE event_id = $e;"), json!({"e": e})),
        ("placements_of_items", format!("SELECT {PLACE_COLS} FROM sb_placement WHERE item_id IN $ids;"), json!({"ids": [s]})),
        ("placements_of_batch", format!("SELECT {PLACE_COLS} FROM sb_placement WHERE batch_id = $b;"), json!({"b": e})),
        ("by_date_of_events", crate::placement::BY_DATE_SQL.to_owned(), json!({"ids": [e]})),
    ];
    out.extend(walks);
    out
}
