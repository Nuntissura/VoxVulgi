//! The two agent reads (WP-0366, VV-0366-TD-014 to TD-017): `sourcebook.status` (counts only) and
//! `sourcebook.lookup` ("does VoxVulgi already know this source, subject, event or picture?").
//!
//! Read only: every statement is a SELECT or a LET of a SELECT, every request is one `port.read`
//! with its ids bound in one parameter (no chunking or looping reader is called), and nothing is
//! recorded per call. Answers never carry a file path, note text, anything proposed, the subjects
//! of a book that hides a picture, or more than `{key, known, withheld}` of a picture hidden
//! everywhere or removed. At most 2 agent reads run at once ([`ReadGate`]); status counts are
//! shared for 5,000 ms per day ([`StatusCache`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use voxvulgi_calendar::reads::day_text;
use voxvulgi_calendar::rows::{by_keys_sql, normal_id, EventRow, PlacementRow, EVENT_COLS};
use voxvulgi_kernel::store_ext::decode;
use voxvulgi_kernel::when::{day_of, is_real_day};
use voxvulgi_kernel::{CommandDescriptor, Effect, ErrorCode, SbError, StorePort};
use voxvulgi_subjects::rows::{READ_SOURCES_SQL, READ_SUBJECTS_SQL};
use voxvulgi_subjects::schema::OUT_OF_REACH;
use voxvulgi_subjects::{SourceLinkRow, SourceRow, SubjectRow};

use crate::rows::{walk_key, CellRow, WalkRow};
use crate::{default_offset, WalksHost};

/// The two reads; the host's registry serves them after [`crate::DESCRIPTORS`].
pub const AGENT_DESCRIPTORS: &[CommandDescriptor] = &[
    CommandDescriptor { name: "sourcebook.status", effect: Effect::Read, max_input_bytes: 4_096, summary: "Counts only: subjects, events, how far VoxVulgi dug, items in books, out-of-reach sources: {}; interface.commands[0]." },
    CommandDescriptor { name: "sourcebook.lookup", effect: Effect::Read, max_input_bytes: 65_536, summary: "Does VoxVulgi already know these sources, subjects, events or pictures: {kind, keys | subject_id, from_day?, to_day?, limit?, cursor?}; {kind, rows, next_cursor, elapsed_ms}." },
];

pub const MAX_KEYS: usize = 100;
pub const RANGE_DEFAULT: usize = 50;
pub const MAX_LOOKUP_IDS: usize = 500;
pub const MAX_ANSWER_SUBJECTS: usize = 400;
pub const ANSWER_CAP_BYTES: usize = 120 * 1024;
/// Bytes kept for the answer's own fields (kind, next_cursor, elapsed_ms).
const ENVELOPE_BYTES: usize = 512;
pub const STATUS_CACHE_MS: i64 = 5_000;
pub const STATUS_ROW_LIMIT: usize = 40_001;
pub const STATUS_MAX_ITEMS: usize = 20_000;
pub const BUSY_RETRY_MS: u64 = 500;

pub const STATUS_ONLY: &str = "sourcebook.status takes no input.";
pub const BAD_KIND: &str = "kind must be source, subject, event or picture.";
pub const BAD_KEYS: &str = "Send 1 to 100 keys.";
pub const BAD_SOURCE: &str = "A source key is a 32-character source key, a link like youtube:@name, or {service, url} with service youtube, instagram, tiktok or image.";
pub const BAD_PICTURE: &str = "A picture key is a 64-character lowercase scrape id.";
pub const NEEDS_KEYS: &str = "An event lookup needs keys or a subject_id.";
pub const BAD_DAYS: &str = "from_day and to_day are days like 2026-12-09, from_day not after to_day.";
pub const BAD_LIMIT: &str = "limit is 1 to 100.";
pub const BAD_CURSOR: &str = "This cursor does not belong to this lookup; send it back unchanged with the same request.";
pub const BUSY: &str = "Two agent reads are running; try again in a moment.";

/// Status R1: active subject ids, out-of-reach source keys (idx_sb_source_state; WP-0373: not the
/// accounts an agent or the operator only listed), active events (idx_sb_event_day) and every cell.
pub const STATUS_COUNTS_SQL: &str = "SELECT VALUE subject_id FROM sb_subject WHERE sb_state = 'active';\nSELECT VALUE source_key FROM sb_source WHERE state = 'out_of_reach' AND via != 'agent' AND via != 'operator';\nSELECT event_id, rev, latest_day, confirm_state FROM sb_event WHERE state = 'active';\nSELECT event_id, ev_rev, label FROM sb_cell;";
/// Status R2: the in-book rows not hidden in their book, at most [`STATUS_ROW_LIMIT`].
pub const STATUS_BOOK_SQL: &str = "SELECT VALUE item_id FROM sb_book_item WHERE in_book = true AND hidden_in_book = false LIMIT 40001;";
/// Status R3 (`$ids` once): placements of the items (idx_sb_place_item) and their flags.
pub const STATUS_SHELF_SQL: &str = "SELECT item_id, state FROM sb_placement WHERE item_id IN $ids;\nSELECT item_id, hidden_everywhere, removed FROM $ids.map(|$i| type::record('sb_item', $i)) WHERE item_id != NONE;";
/// Source R2: links of the sources (idx_sb_source_link_source) and their two walks.
pub const SOURCE_LINKS_SQL: &str = "SELECT subject_id, source_key, linked FROM sb_source_link WHERE source_key IN $keys;\nSELECT * FROM $wk.map(|$k| type::record('sb_walk', $k)) WHERE walk_key != NONE;";
/// Subject R2: the linked links of the subjects that count (idx_sb_source_link_subject; WP-0373:
/// not the listings of `sourcebook.source.add`).
pub const SUBJECT_LINKS_SQL: &str = "SELECT VALUE subject_id FROM sb_source_link WHERE subject_id IN $ids AND linked = true AND listing != true;";
/// Event R2: the cells of the events.
pub const EVENT_CELLS_SQL: &str = "SELECT event_id, ev_rev, colour, label, reason, n, m FROM $keys.map(|$k| type::record('sb_cell', $k)) WHERE event_id != NONE;";
/// Event range R1 (idx_sb_evsub_day): a subject's linked active events by day, `$n` from `$o`.
pub const RANGE_IDS_SQL: &str = "LET $ids = (SELECT VALUE event_id FROM sb_event_subject WHERE subject_id = $s AND state = 'active' AND linked = true AND sort_day >= $from AND sort_day <= $to ORDER BY sort_day ASC, event_id ASC LIMIT $n START $o);";
/// Picture R1: the items of the scrape ids (idx_sb_item_hash).
pub const PICTURE_ITEMS_SQL: &str = "SELECT item_id, hash, hidden_everywhere, removed FROM sb_item WHERE hash IN $keys;";
/// Picture R2: book rows (idx_sb_book_item) and placements (idx_sb_place_item) of the items.
pub const PICTURE_PLACES_SQL: &str = "SELECT subject_id, item_id, in_book, hidden_in_book FROM sb_book_item WHERE item_id IN $ids;\nSELECT event_id, item_id, state FROM sb_placement WHERE item_id IN $ids;";

/// Event rows by `$param` (the calendar's point-read statement).
pub fn events_sql(param: &str) -> String {
    by_keys_sql("sb_event", EVENT_COLS, "event_id").replace("$keys", param)
}

/// At most `max` agent reads at once; the guard releases on every exit path.
pub struct ReadGate {
    max: usize,
    held: Mutex<usize>,
}

pub struct ReadGuard<'g>(&'g ReadGate);

impl ReadGate {
    pub const fn new(max: usize) -> ReadGate {
        ReadGate { max, held: Mutex::new(0) }
    }

    fn count(&self) -> MutexGuard<'_, usize> {
        self.held.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A place, or BUSY with retry_after_ms 500.
    pub fn enter(&self) -> Result<ReadGuard<'_>, SbError> {
        let mut held = self.count();
        if *held >= self.max {
            return Err(SbError::new(ErrorCode::Busy, BUSY).with_retry_after(BUSY_RETRY_MS));
        }
        *held += 1;
        Ok(ReadGuard(self))
    }

    pub fn held(&self) -> usize {
        *self.count()
    }
}

impl Drop for ReadGuard<'_> {
    fn drop(&mut self) {
        let mut held = self.0.count();
        *held = held.saturating_sub(1);
    }
}

/// The status counts of one day `(today, computed_at_ms, answer)`, shared for 5,000 ms.
#[derive(Default)]
pub struct StatusCache {
    inner: Mutex<Option<(u32, i64, Value)>>,
}

impl StatusCache {
    pub const fn new() -> StatusCache {
        StatusCache { inner: Mutex::new(None) }
    }
}

static PROCESS_GATE: ReadGate = ReadGate::new(2);
static PROCESS_CACHE: StatusCache = StatusCache::new();

/// Serves one agent read through the process gate and cache.
pub fn dispatch(host: &dyn WalksHost, command: &str, input: &Value) -> Result<Value, SbError> {
    dispatch_with(host, command, input, &PROCESS_GATE)
}

/// Serves one agent read through `gate`; today is the Seoul day of the host clock.
pub fn dispatch_with(host: &dyn WalksHost, command: &str, input: &Value, gate: &ReadGate) -> Result<Value, SbError> {
    if !AGENT_DESCRIPTORS.iter().any(|d| d.name == command) {
        return Err(SbError::invalid_input("Unknown Sourcebook command."));
    }
    let _place = gate.enter()?;
    let now = host.gate().now_ms;
    let today = day_of(now, default_offset());
    if command == "sourcebook.status" {
        if !(input.is_null() || input.as_object().is_some_and(|o| o.is_empty())) {
            return Err(SbError::invalid_input(STATUS_ONLY));
        }
        return status(host.port(), today, now, &PROCESS_CACHE);
    }
    lookup(host.port(), input, today)
}

/// Statement `index` of a request's results, decoded.
fn at<T: serde::de::DeserializeOwned>(results: &mut [Value], index: usize) -> Result<T, SbError> {
    let value = results.get_mut(index).map(Value::take).ok_or_else(|| decode("a statement result is missing"))?;
    serde_json::from_value(value).map_err(|e| decode(&e.to_string()))
}

/// `YYYY-MM-DD` of a `YYYYMMDD` day.
fn day_string(day: u32) -> String {
    format!("{:04}-{:02}-{:02}", day / 10_000, day / 100 % 100, day % 100)
}

/// A `YYYY-MM-DD` text as a real `YYYYMMDD` day.
fn parse_day(text: &str) -> Option<u32> {
    let b = text.as_bytes();
    let shape = b.len() == 10 && b[4] == b'-' && b[7] == b'-' && b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit());
    let day = shape.then(|| text.replace('-', "").parse::<u32>().ok()).flatten()?;
    is_real_day(day).then_some(day)
}

#[derive(Deserialize)]
struct EventCount {
    #[serde(default)]
    event_id: String,
    #[serde(default)]
    rev: u64,
    #[serde(default)]
    latest_day: u32,
    #[serde(default)]
    confirm_state: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ItemRow {
    item_id: String,
    hash: Option<String>,
    hidden_everywhere: Option<bool>,
    removed: Option<bool>,
}

impl ItemRow {
    fn withheld(&self) -> bool {
        self.hidden_everywhere.unwrap_or(false) || self.removed.unwrap_or(false)
    }
}

/// `sourcebook.status`: the counts of `today`, from `cache` when computed at most 5,000 ms ago for
/// the same day (no store request), else computed in at most 3 store requests.
pub fn status(port: &dyn StorePort, today: u32, now_ms: i64, cache: &StatusCache) -> Result<Value, SbError> {
    let started = Instant::now();
    let mut held = cache.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut answer = match held.as_ref() {
        Some((day, at_ms, counts)) if *day == today && (0..=STATUS_CACHE_MS).contains(&(now_ms - at_ms)) => counts.clone(),
        _ => {
            let counts = status_counts(port, today, now_ms)?;
            *held = Some((today, now_ms, counts.clone()));
            counts
        }
    };
    answer["elapsed_ms"] = json!(started.elapsed().as_millis() as u64);
    Ok(answer)
}

fn status_counts(port: &dyn StorePort, today: u32, now_ms: i64) -> Result<Value, SbError> {
    let mut r1 = port.read(STATUS_COUNTS_SQL, json!({}))?;
    let subjects: Vec<Value> = at(&mut r1, 0)?;
    let out_of_reach: Vec<Value> = at(&mut r1, 1)?;
    let events: Vec<EventCount> = at(&mut r1, 2)?;
    let cells: Vec<CellRow> = at(&mut r1, 3)?;
    let cells: HashMap<String, CellRow> = cells.into_iter().map(|c| (c.event_id.clone(), c)).collect();
    let (mut past, mut unconfirmed) = (0, 0);
    let mut colours: BTreeMap<&str, u64> = ["dug", "partly", "not_started", "before_start", "no_source", "not_measured"].into_iter().map(|l| (l, 0)).collect();
    for e in &events {
        unconfirmed += usize::from(e.confirm_state.as_deref() != Some("confirmed"));
        if e.latest_day < today {
            past += 1;
            let label = cells.get(&e.event_id).filter(|c| c.ev_rev == e.rev).map_or("not_measured", |c| c.label.as_str());
            if let Some(n) = colours.get_mut(if colours.contains_key(label) { label } else { "not_measured" }) {
                *n += 1;
            }
        }
    }
    let book: Vec<String> = at(&mut port.read(STATUS_BOOK_SQL, json!({}))?, 0)?;
    let ids: Vec<String> = book.iter().map(|i| normal_id(i)).collect::<BTreeSet<_>>().into_iter().collect();
    let over_limit = book.len() >= STATUS_ROW_LIMIT || ids.len() > STATUS_MAX_ITEMS;
    let (in_books, no_event) = if over_limit {
        (Value::Null, Value::Null)
    } else if ids.is_empty() {
        (json!(0), json!(0))
    } else {
        let mut r3 = port.read(STATUS_SHELF_SQL, json!({ "ids": ids }))?;
        let placed: BTreeSet<String> = at::<Vec<PlacementRow>>(&mut r3, 0)?.into_iter().filter(PlacementRow::is_placed).map(|p| p.item_id).collect();
        let hidden: BTreeSet<String> = at::<Vec<ItemRow>>(&mut r3, 1)?.into_iter().filter(ItemRow::withheld).map(|f| normal_id(&f.item_id)).collect();
        (json!(ids.len()), json!(ids.iter().filter(|i| !placed.contains(*i) && !hidden.contains(*i)).count()))
    };
    Ok(json!({
        "v": 1, "app_version": null, "seat": null, "today": day_string(today), "subjects_active": subjects.len(),
        "events": {"past": past, "upcoming": events.len() - past, "unconfirmed": unconfirmed}, "colours": colours,
        "items_in_books": in_books, "items_no_event_yet": no_event, "sources_out_of_reach": out_of_reach.len(),
        "tasks": null, "waiting_for_operator": null, "handed_in": null, "calls_left": null, "over_limit": over_limit,
        "elapsed_ms": 0, "as_of_ms": now_ms,
    }))
}

/// First 16 hex of SHA-256 of the request without its cursor.
fn request_hash(input: &Value) -> String {
    let mut request = input.clone();
    if let Some(map) = request.as_object_mut() {
        map.remove("cursor");
    }
    hex::encode(Sha256::digest(request.to_string().as_bytes()))[..16].to_owned()
}

fn cursor_of(kind: &str, offset: usize, hash: &str) -> String {
    format!("c1.{}", hex::encode(json!({"k": kind, "o": offset, "h": hash}).to_string()))
}

/// The offset of the request's cursor (0 without one).
fn offset_of(input: &Value, kind: &str, hash: &str) -> Result<usize, SbError> {
    let Some(text) = input.get("cursor").filter(|c| !c.is_null()) else { return Ok(0) };
    let cursor = text.as_str().and_then(|t| t.strip_prefix("c1.")).and_then(|t| hex::decode(t).ok()).and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    match cursor {
        Some(c) if c["k"] == kind && c["h"] == hash => c["o"].as_u64().map(|o| o as usize).ok_or_else(|| SbError::invalid_input(BAD_CURSOR)),
        _ => Err(SbError::invalid_input(BAD_CURSOR)),
    }
}

/// The rows (with the offset after each) that fit in [`ANSWER_CAP_BYTES`] (at least one), and the
/// next offset: after the last kept row when cut, else `end` when `more`.
fn finish(items: Vec<(usize, Value)>, end: usize, more: bool) -> (Vec<Value>, Option<usize>) {
    let mut size = ENVELOPE_BYTES;
    let mut rows = Vec::new();
    let mut after = 0;
    for (pos, row) in items {
        let len = row.to_string().len() + 1;
        if !rows.is_empty() && size + len > ANSWER_CAP_BYTES {
            return (rows, Some(after));
        }
        size += len;
        after = pos;
        rows.push(row);
    }
    (rows, more.then_some(end))
}

/// `sourcebook.lookup`: rows in request order (keys) or day order (an event range).
pub fn lookup(port: &dyn StorePort, input: &Value, today: u32) -> Result<Value, SbError> {
    let started = Instant::now();
    let kind = input.get("kind").and_then(Value::as_str).filter(|k| ["source", "subject", "event", "picture"].contains(k)).ok_or_else(|| SbError::invalid_input(BAD_KIND))?;
    let keys = input.get("keys").filter(|k| !k.is_null());
    let range = kind == "event" && keys.is_none();
    if range && input.get("subject_id").and_then(Value::as_str).is_none() {
        return Err(SbError::invalid_input(NEEDS_KEYS));
    }
    let keys: &[Value] = match keys.and_then(Value::as_array) {
        Some(list) if (1..=MAX_KEYS).contains(&list.len()) => list.as_slice(),
        _ if range => &[],
        _ => return Err(SbError::invalid_input(BAD_KEYS)),
    };
    let hash = request_hash(input);
    let offset = offset_of(input, kind, &hash)?;
    let (rows, next) = match kind {
        "source" => sources(port, keys, offset)?,
        "subject" => subjects(port, keys, offset)?,
        "event" if range => event_range(port, input, offset, today)?,
        "event" => events(port, keys, offset, today)?,
        _ => pictures(port, keys, offset)?,
    };
    Ok(json!({"kind": kind, "rows": rows, "next_cursor": next.map(|o| cursor_of(kind, o, &hash)), "elapsed_ms": started.elapsed().as_millis() as u64}))
}

/// Subject rows by id in one request (READ_SUBJECTS_SQL), by normalised id.
fn subject_map(rows: Vec<SubjectRow>) -> HashMap<String, SubjectRow> {
    rows.into_iter().map(|r| (normal_id(&r.subject_id), r)).collect()
}

/// `[{subject_id, name}]` of the active subjects among `ids`, by name then id.
fn named(ids: &BTreeSet<String>, subjects: &HashMap<String, SubjectRow>) -> Value {
    let mut list: Vec<(String, &String, &SubjectRow)> = ids.iter().filter_map(|id| subjects.get(id).filter(|s| s.is_active()).map(|s| (s.name.to_lowercase(), id, s))).collect();
    list.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
    Value::Array(list.into_iter().map(|(_, id, s)| json!({"subject_id": id, "name": s.name})).collect())
}

/// Keeps entries from the start while the union of their ids stays within `cap` (at least one);
/// answers how many and the union.
fn within<'a>(entries: impl Iterator<Item = &'a BTreeSet<String>>, cap: usize) -> (usize, BTreeSet<String>) {
    let mut union = BTreeSet::new();
    let mut kept = 0;
    for ids in entries {
        let grown: BTreeSet<String> = union.union(ids).cloned().collect();
        if kept > 0 && grown.len() > cap {
            break;
        }
        union = grown;
        kept += 1;
    }
    (kept, union)
}

/// A source key's (source key, normalised link); None for a malformed key.
fn source_of(key: &Value) -> Option<(String, Option<String>)> {
    let services = voxvulgi_subjects::profile::SERVICES;
    match key {
        Value::String(text) if voxvulgi_subjects::is_source_key(text) => Some((text.clone(), None)),
        Value::String(text) => {
            let link = text.trim();
            let (service, rest) = link.split_once(':')?;
            (services.contains(&service) && !rest.trim().is_empty()).then(|| (voxvulgi_subjects::source_key(link), Some(link.to_owned())))
        }
        Value::Object(map) => {
            let service = map.get("service")?.as_str().filter(|s| services.contains(s))?;
            let url = map.get("url")?.as_str().map(str::trim).filter(|u| !u.is_empty())?;
            let link = voxvulgi_subjects::profile_link(service, url, None).link;
            Some((voxvulgi_subjects::source_key(&link), Some(link)))
        }
        _ => None,
    }
}

/// The read line of a source: out of reach, read to the end (a qualifying clean walk), not read to
/// the end (a last walk only) or not measured (the subject page's rule).
pub fn read_of(source: &SourceRow, last: Option<&WalkRow>, clean: Option<&WalkRow>) -> Value {
    if source.state == OUT_OF_REACH {
        return json!({"state": "out_of_reach", "reason": null, "as_of_ms": null});
    }
    match (clean.filter(|c| c.qualifies), last) {
        (Some(c), _) => json!({"state": "read_to_end", "reason": null, "as_of_ms": c.success_ms}),
        (None, Some(l)) => json!({"state": "not_read_to_end", "reason": l.reason, "as_of_ms": l.success_ms.or(l.error_ms)}),
        (None, None) => json!({"state": "not_measured", "reason": null, "as_of_ms": null}),
    }
}

fn sources(port: &dyn StorePort, keys: &[Value], offset: usize) -> Result<(Vec<Value>, Option<usize>), SbError> {
    let parsed: Vec<(String, Option<String>)> = keys.iter().map(source_of).collect::<Option<_>>().ok_or_else(|| SbError::invalid_input(BAD_SOURCE))?;
    let page = &parsed[offset.min(parsed.len())..];
    let wanted: Vec<&String> = page.iter().map(|(k, _)| k).collect::<BTreeSet<_>>().into_iter().collect();
    let mut r1 = port.read(READ_SOURCES_SQL, json!({ "keys": wanted }))?;
    let known: HashMap<String, SourceRow> = at::<Vec<SourceRow>>(&mut r1, 0)?.into_iter().map(|s| (s.source_key.clone(), s)).collect();
    let (mut linked, mut walks): (HashMap<String, BTreeSet<String>>, HashMap<String, WalkRow>) = Default::default();
    if !known.is_empty() {
        let keys: Vec<&String> = known.keys().collect::<BTreeSet<_>>().into_iter().collect();
        let wk: Vec<String> = keys.iter().flat_map(|k| [walk_key(k, "last"), walk_key(k, "clean")]).collect();
        let mut r2 = port.read(SOURCE_LINKS_SQL, json!({"keys": keys, "wk": wk}))?;
        for l in at::<Vec<SourceLinkRow>>(&mut r2, 0)?.into_iter().filter(|l| l.linked) {
            linked.entry(l.source_key).or_default().insert(normal_id(&l.subject_id));
        }
        walks = at::<Vec<WalkRow>>(&mut r2, 1)?.into_iter().map(|w| (w.walk_key.clone(), w)).collect();
    }
    let empty = BTreeSet::new();
    let ids_of = |k: &String| if known.contains_key(k) { linked.get(k).unwrap_or(&empty) } else { &empty };
    let (kept, ids) = within(page.iter().map(|(k, _)| ids_of(k)), MAX_ANSWER_SUBJECTS);
    let subjects = if ids.is_empty() { HashMap::new() } else { subject_map(at(&mut port.read(READ_SUBJECTS_SQL, json!({ "keys": ids }))?, 0)?) };
    let items = page[..kept].iter().enumerate().map(|(i, (key, link))| {
        let sent = &keys[offset + i];
        let row = match known.get(key) {
            None => json!({"key": sent, "known": false, "source_key": key, "normalised": link}),
            Some(s) => json!({
                "key": sent, "known": true, "source_key": key, "normalised": s.profile_link, "service": s.service, "label": s.label,
                "state": if s.state == OUT_OF_REACH { "out_of_reach" } else { "listed" }, "subjects": named(ids_of(key), &subjects),
                "read": read_of(s, walks.get(&walk_key(key, "last")), walks.get(&walk_key(key, "clean"))),
            }),
        };
        (offset + i + 1, row)
    });
    let end = offset + kept;
    Ok(finish(items.collect(), end, end < keys.len()))
}

/// The subjects a subject key names: its id, or every subject one of whose names folds equal.
fn subject_hits<'r>(key: &Value, all: &'r [SubjectRow]) -> Vec<&'r SubjectRow> {
    let Some(text) = key.as_str().map(str::trim).filter(|t| (1..=200).contains(&t.chars().count())) else { return Vec::new() };
    let mut hits: Vec<&SubjectRow> = if voxvulgi_subjects::is_subject_id(text) {
        all.iter().filter(|s| normal_id(&s.subject_id) == text).collect()
    } else {
        let fold = voxvulgi_annotations::fold_tag_name(text);
        all.iter().filter(|s| s.name_fold == fold || s.names.iter().any(|n| n.fold == fold)).collect()
    };
    hits.sort_by(|a, b| a.subject_id.cmp(&b.subject_id));
    hits
}

fn subjects(port: &dyn StorePort, keys: &[Value], offset: usize) -> Result<(Vec<Value>, Option<usize>), SbError> {
    let all: Vec<SubjectRow> = at(&mut port.read(&voxvulgi_subjects::reads::all_subjects_sql(), json!({}))?, 0)?;
    let flat: Vec<(&Value, Option<&SubjectRow>)> = keys.iter().flat_map(|key| {
        let hits = subject_hits(key, &all);
        if hits.is_empty() { vec![(key, None)] } else { hits.into_iter().map(|s| (key, Some(s))).collect() }
    }).collect();
    let page = &flat[offset.min(flat.len())..(offset + MAX_KEYS).min(flat.len())];
    let active: BTreeSet<String> = page.iter().filter_map(|(_, s)| s.filter(|s| s.is_active()).map(|s| normal_id(&s.subject_id))).collect();
    let mut counts: HashMap<String, u64> = HashMap::new();
    if !active.is_empty() {
        for id in at::<Vec<String>>(&mut port.read(SUBJECT_LINKS_SQL, json!({ "ids": active }))?, 0)? {
            *counts.entry(normal_id(&id)).or_default() += 1;
        }
    }
    let items = page.iter().enumerate().map(|(i, (key, hit))| {
        let row = match hit {
            None => json!({"key": key, "known": false}),
            Some(s) => {
                let id = normal_id(&s.subject_id);
                let linked = if s.is_active() { counts.get(&id).copied().unwrap_or(0) } else { 0 };
                json!({
                    "key": key, "known": true, "subject_id": id, "kind": s.kind.as_str(), "name": s.name,
                    "names": s.names.iter().map(|n| n.name.clone()).collect::<Vec<_>>(), "active": s.is_active(), "sources_linked": linked,
                })
            }
        };
        (offset + i + 1, row)
    });
    let end = offset + page.len();
    Ok(finish(items.collect(), end, end < flat.len()))
}

/// An event row (`key` null on a range row); colour fields only from a fresh cell of a past event.
fn event_row(key: &Value, e: &EventRow, cell: Option<&CellRow>, subjects: &HashMap<String, SubjectRow>, today: u32) -> Value {
    let upcoming = e.latest_day >= today;
    let fresh = cell.filter(|c| !upcoming && c.ev_rev == e.rev);
    json!({
        "key": key, "known": true, "event_id": e.event_id, "name": e.name, "kind": e.kind, "day_text": day_text(e), "earliest_day": e.earliest_day,
        "latest_day": e.latest_day, "precision": e.precision, "confirmed": e.is_confirmed(), "upcoming": upcoming,
        "subjects": named(&e.subject_ids().into_iter().collect(), subjects), "colour": fresh.map(|c| &c.colour), "label": fresh.map(|c| &c.label),
        "n": fresh.map(|c| c.n), "m": fresh.map(|c| c.m), "reason": fresh.map(|c| &c.reason),
    })
}

/// Cells (R2) and subject rows (R3) of the kept events.
fn cells_and_subjects(port: &dyn StorePort, events: &[&EventRow], ids: &BTreeSet<String>) -> Result<(HashMap<String, CellRow>, HashMap<String, SubjectRow>), SbError> {
    if events.is_empty() {
        return Ok(Default::default());
    }
    let keys: Vec<&String> = events.iter().map(|e| &e.event_id).collect();
    let cells = at::<Vec<CellRow>>(&mut port.read(EVENT_CELLS_SQL, json!({ "keys": keys }))?, 0)?.into_iter().map(|c| (c.event_id.clone(), c)).collect();
    let subjects = if ids.is_empty() { HashMap::new() } else { subject_map(at(&mut port.read(READ_SUBJECTS_SQL, json!({ "keys": ids }))?, 0)?) };
    Ok((cells, subjects))
}

fn events(port: &dyn StorePort, keys: &[Value], offset: usize, today: u32) -> Result<(Vec<Value>, Option<usize>), SbError> {
    let page = &keys[offset.min(keys.len())..];
    let wanted: Vec<&str> = page.iter().filter_map(Value::as_str).filter(|k| voxvulgi_calendar::is_hex64(k)).collect::<BTreeSet<_>>().into_iter().collect();
    let found: HashMap<String, EventRow> = if wanted.is_empty() {
        HashMap::new()
    } else {
        at::<Vec<EventRow>>(&mut port.read(&events_sql("$keys"), json!({ "keys": wanted }))?, 0)?.into_iter().filter(EventRow::is_active).map(|e| (e.event_id.clone(), e)).collect()
    };
    let hit = |k: &Value| k.as_str().and_then(|k| found.get(k));
    let id_sets: Vec<BTreeSet<String>> = page.iter().map(|k| hit(k).map(|e| e.subject_ids().into_iter().collect()).unwrap_or_default()).collect();
    let (kept, ids) = within(id_sets.iter(), MAX_ANSWER_SUBJECTS);
    let kept_events: Vec<&EventRow> = page[..kept].iter().filter_map(hit).collect();
    let (cells, subjects) = cells_and_subjects(port, &kept_events, &ids)?;
    let items = page[..kept].iter().enumerate().map(|(i, key)| {
        let row = match hit(key) {
            None => json!({"key": key, "known": false}),
            Some(e) => event_row(key, e, cells.get(&e.event_id), &subjects, today),
        };
        (offset + i + 1, row)
    });
    let end = offset + kept;
    Ok(finish(items.collect(), end, end < keys.len()))
}

fn event_range(port: &dyn StorePort, input: &Value, offset: usize, today: u32) -> Result<(Vec<Value>, Option<usize>), SbError> {
    let subject = normal_id(input["subject_id"].as_str().unwrap_or_default().trim());
    let day = |field: &str| match input.get(field).filter(|v| !v.is_null()) {
        None => Ok(None),
        Some(v) => v.as_str().and_then(parse_day).map(Some).ok_or_else(|| SbError::invalid_input(BAD_DAYS)),
    };
    let (from, to) = (day("from_day")?.unwrap_or(0), day("to_day")?.unwrap_or(99_991_231));
    if from > to {
        return Err(SbError::invalid_input(BAD_DAYS));
    }
    let limit = match input.get("limit").filter(|v| !v.is_null()) {
        None => RANGE_DEFAULT,
        Some(v) => v.as_u64().filter(|n| (1..=MAX_KEYS as u64).contains(n)).ok_or_else(|| SbError::invalid_input(BAD_LIMIT))? as usize,
    };
    let sql = format!("{RANGE_IDS_SQL}\n{}", events_sql("$ids"));
    let params = json!({"s": subject, "from": from, "to": to, "n": limit + 1, "o": offset});
    let read: Vec<EventRow> = at(&mut port.read(&sql, params)?, 1)?;
    let window = &read[..read.len().min(limit)];
    let id_sets: Vec<BTreeSet<String>> = window.iter().map(|e| if e.is_active() { e.subject_ids().into_iter().collect() } else { BTreeSet::new() }).collect();
    let (kept, ids) = within(id_sets.iter(), MAX_ANSWER_SUBJECTS);
    let kept_events: Vec<&EventRow> = window[..kept].iter().filter(|e| e.is_active()).collect();
    let (cells, subjects) = cells_and_subjects(port, &kept_events, &ids)?;
    let items = window[..kept].iter().enumerate().filter(|(_, e)| e.is_active()).map(|(i, e)| (offset + i + 1, event_row(&Value::Null, e, cells.get(&e.event_id), &subjects, today)));
    let end = offset + kept;
    Ok(finish(items.collect(), end, kept < read.len()))
}

fn pictures(port: &dyn StorePort, keys: &[Value], offset: usize) -> Result<(Vec<Value>, Option<usize>), SbError> {
    let hashes: Vec<&str> = keys.iter().map(|k| k.as_str().filter(|k| voxvulgi_calendar::is_hex64(k))).collect::<Option<_>>().ok_or_else(|| SbError::invalid_input(BAD_PICTURE))?;
    let page = &hashes[offset.min(hashes.len())..];
    let wanted: Vec<&&str> = page.iter().collect::<BTreeSet<_>>().into_iter().collect();
    let mut by_hash: HashMap<String, ItemRow> = HashMap::new();
    let mut items: Vec<ItemRow> = at(&mut port.read(PICTURE_ITEMS_SQL, json!({ "keys": wanted }))?, 0)?;
    items.sort_by_key(|i| (i.withheld(), normal_id(&i.item_id)));
    for item in items {
        by_hash.entry(item.hash.clone().unwrap_or_default()).or_insert(item);
    }
    let shown: BTreeSet<String> = by_hash.values().filter(|i| !i.withheld()).map(|i| normal_id(&i.item_id)).collect();
    let (mut books, mut places): (HashMap<String, BTreeSet<String>>, HashMap<String, BTreeSet<String>>) = Default::default();
    if !shown.is_empty() {
        #[derive(Deserialize)]
        struct Book {
            subject_id: String,
            item_id: String,
            #[serde(default)]
            in_book: Option<bool>,
            #[serde(default)]
            hidden_in_book: Option<bool>,
        }
        let mut r2 = port.read(PICTURE_PLACES_SQL, json!({ "ids": shown }))?;
        for b in at::<Vec<Book>>(&mut r2, 0)?.into_iter().filter(|b| b.in_book == Some(true) && b.hidden_in_book != Some(true)) {
            books.entry(normal_id(&b.item_id)).or_default().insert(normal_id(&b.subject_id));
        }
        for p in at::<Vec<PlacementRow>>(&mut r2, 1)?.into_iter().filter(PlacementRow::is_placed) {
            places.entry(p.item_id).or_default().insert(p.event_id);
        }
    }
    let empty = BTreeSet::new();
    let visible = |h: &str| by_hash.get(h).filter(|i| !i.withheld()).map(|i| normal_id(&i.item_id));
    let sets = |h: &str| visible(h).map_or((&empty, &empty), |id| (books.get(&id).unwrap_or(&empty), places.get(&id).unwrap_or(&empty)));
    let (mut kept, mut subject_ids, mut event_ids) = (0, BTreeSet::new(), BTreeSet::new());
    for h in page {
        let (s, e) = sets(*h);
        let (s2, e2): (BTreeSet<String>, BTreeSet<String>) = (subject_ids.union(s).cloned().collect(), event_ids.union(e).cloned().collect());
        if kept > 0 && (s2.len() > MAX_ANSWER_SUBJECTS || e2.len() > MAX_LOOKUP_IDS) {
            break;
        }
        (kept, subject_ids, event_ids) = (kept + 1, s2, e2);
    }
    let (mut subjects, mut events) = (HashMap::new(), HashMap::new());
    if !subject_ids.is_empty() || !event_ids.is_empty() {
        let mut r3 = port.read(&format!("{READ_SUBJECTS_SQL}\n{}", events_sql("$ek")), json!({"keys": subject_ids, "ek": event_ids}))?;
        subjects = subject_map(at(&mut r3, 0)?);
        events = at::<Vec<EventRow>>(&mut r3, 1)?.into_iter().filter(EventRow::is_active).map(|e| (e.event_id.clone(), e)).collect();
    }
    let rows = page[..kept].iter().enumerate().map(|(i, h)| {
        let key = &keys[offset + i];
        let row = match (by_hash.get(*h), visible(*h)) {
            (None, _) => json!({"key": key, "known": false}),
            (Some(_), None) => json!({"key": key, "known": true, "withheld": true}),
            (Some(_), Some(id)) => {
                let (s, e) = sets(*h);
                let mut placed: Vec<&EventRow> = e.iter().filter_map(|id| events.get(id)).collect();
                placed.sort_by(|a, b| (a.sort_day, &a.event_id).cmp(&(b.sort_day, &b.event_id)));
                json!({
                    "key": key, "known": true, "withheld": false, "item_id": id, "subjects": named(s, &subjects),
                    "events": placed.iter().map(|e| json!({"event_id": e.event_id, "name": e.name, "day_text": day_text(e)})).collect::<Vec<_>>(),
                })
            }
        };
        (offset + i + 1, row)
    });
    let end = offset + kept;
    Ok(finish(rows.collect(), end, end < keys.len()))
}
