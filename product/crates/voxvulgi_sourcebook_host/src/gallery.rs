//! The gallery's own queries (decision gallery-query, A26/A27/A44; remediation
//! D-2026-12-03-wp0359-d1-cold-first-screen): `sourcebook.gallery.page` walks `library_item`
//! newest first through an index with a keyset cursor and bounded chunks, drops hidden items and
//! answers rows-first: each row carries the `library_item` fields the tile and its caption render
//! (read by the walk itself) plus `kind`, `sb_hidden`, `sb_has_note`, `sb_tag_ids` and
//! `sb_tag_more`, without the engine's hydration. `sourcebook.gallery.rows` answers the full
//! `library_query_rows` rows (the same engine call, every field) for a small list of ids. No ids
//! list of the whole view and no total travel with a page; `sourcebook.gallery.count` answers
//! later, and its census never runs while a page is being served.
//!
//! The engine-free plans (index_walk, kind_index, by_ids, hidden_index, and from WP-0360
//! tag_index and album_order) live in `voxvulgi_sourcebook::gallery_plans` (VV-0360-TD-003);
//! this module keeps the engine calls: Find (the engine's selection snapshot, WP-0360 followed by
//! items found only by their note), hydration and the census. The gallery kind "All" holds
//! pictures and videos only (D-2026-12-03-wp0359-all-kind).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use voxvulgi_engine::library::LibraryQueryOptions;
use voxvulgi_engine::surreal_trial::SurrealTrial;
use voxvulgi_kernel::{CancelFlag, ErrorCode, SbError};
pub(crate) use voxvulgi_sourcebook::gallery_plans::*;
use voxvulgi_sourcebook::book_filters::{add_marks, book_marks, resolve_source, retired_state, who_marks};
use voxvulgi_sourcebook::find::{find_list, note_hits};

use crate::port_ext::{decode, engine_error, read_at};
use crate::Host;

/// Full rows per `sourcebook.gallery.rows` call (tiles in view, the viewer).
pub(crate) const MAX_FULL_ROWS: usize = 50;
/// Note hits read by one Find (decision find-notes).
const NOTE_HITS_CAP: usize = 20_000;

/// A gallery request: view, Find text, favourites and (WP-0360) the tag and album filters.
pub(crate) struct Request {
    pub view: View,
    pub query: Option<String>,
    pub favourites: Vec<String>,
    pub filters: Filters,
}

pub(crate) fn request(input: &Value) -> Result<Request, SbError> {
    Ok(Request {
        view: View::parse(input.get("view").and_then(Value::as_str).unwrap_or("all"))?,
        query: query_text(input),
        favourites: favourite_ids(input)?,
        filters: Filters::parse(input)?,
    })
}

/// The request with its source filter resolved to the source's member items (VV-0361-TD-030) and
/// its event, day and place filter to the events' placed items (WP-0362, VV-0362-TD-033).
fn resolved(host: &Host, input: &Value) -> Result<Request, SbError> {
    let mut req = request(input)?;
    if req.filters.source_key.is_some() {
        resolve_source(host.port(), &mut req.filters, &crate::subjects::subscriptions(host)?)?;
    }
    crate::calendar::resolve(host.port(), &mut req.filters)?;
    Ok(req)
}

/// The page trace's filter: tags and album, plus `subject` and `source` when set (VV-0361-TD-035;
/// a page without them keeps the WP-0360 shape).
fn filter_trace(filters: &Filters) -> Value {
    let mut filter = json!({"tags": filters.tag_ids.len(), "album": filters.album_id.is_some()});
    for (name, set) in [("subject", filters.subject_id.is_some()), ("source", filters.source_key.is_some())].into_iter().filter(|(_, set)| *set) {
        filter[name] = json!(set);
    }
    filter
}

fn filtered(filters: &Filters) -> bool {
    !filters.is_empty()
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

/// A Find list (VV-0360-TD-019): the engine's selection snapshot in its own order, then the items
/// found only by their note, newest first.
pub(crate) struct FindList {
    ids: Vec<String>,
    note_only: HashSet<String>,
}

fn find_for(host: &Host, req: &Request, query: &str) -> Result<FindList, SbError> {
    let snapshot = host.store.desktop_library_selection_snapshot(&search_options(req.view, query, req.favourites.clone()))
        .map_err(engine_error)?.item_ids;
    let started = Instant::now();
    let port = host.port();
    // Note hits come newest first; in Favourites only favourite items (the snapshot is limited so).
    let favourites: HashSet<&String> = req.favourites.iter().collect();
    let hits: Vec<String> = note_hits(port, query, NOTE_HITS_CAP)?.into_iter()
        .filter(|id| req.view != View::Favourites || favourites.contains(id)).collect();
    let (ids, note_only) = find_list(&snapshot, &hits);
    host.emit("sourcebook_find", json!({
        "notes_scanned_ms": started.elapsed().as_millis() as u64, "note_hits": note_only.len(), "snapshot_ids": snapshot.len(),
    }), "info");
    Ok(FindList { ids, note_only })
}

/// One page of the request's plan (VV-0360-TD-015): a Find list paged by `find_pos`, else the
/// album, tag or view plan of `voxvulgi_sourcebook::gallery_plans`.
fn pick(host: &Host, req: &Request, find: Option<&FindList>, cursor: Option<Cursor>, limit: usize) -> Result<Picked, SbError> {
    match find {
        Some(list) => find_page(host.port(), req.view, &req.filters, &req.favourites, &list.ids, cursor, limit),
        None => page_plan(host.port(), req.view, &req.filters, &req.favourites, cursor, limit),
    }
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

/// WP-0360 row marks: the item's linked tags (VV-0360-TD-017) and a note-only Find hit.
fn mark(map: &mut Map<String, Value>, id: &str, marks: &HashMap<String, (Vec<String>, usize)>, note_only: Option<&HashSet<String>>) {
    let (ids, more) = marks.get(id).cloned().unwrap_or_default();
    map.insert("sb_tag_ids".into(), json!(ids));
    map.insert("sb_tag_more".into(), json!(more));
    if note_only.is_some_and(|set| set.contains(id)) {
        map.insert("sb_match".into(), json!("note"));
    }
}

pub(crate) fn page(host: &Host, input: &Value) -> Result<Value, SbError> {
    let _serving = host.census.pages.serve();
    let started = Instant::now();
    let req = resolved(host, input)?;
    let cursor = parse_cursor(input)?;
    // Opening a book starts a sync behind it (VV-0361-TD-015).
    let sync_run_id = match (&req.filters.subject_id, &cursor) {
        (Some(subject), None) => crate::subjects::book_opened(host, subject),
        _ => Value::Null,
    };
    let limit = match input.get("limit") {
        None | Some(Value::Null) => 200,
        Some(value) => value.as_u64().filter(|n| (1..=200).contains(n))
            .ok_or_else(|| SbError::invalid_input("Send limit from 1 to 200."))? as usize,
    };
    let find = req.query.as_deref().map(|q| find_for(host, &req, q)).transpose()?;
    let picked = pick(host, &req, find.as_ref(), cursor, limit)?;
    let port = host.port();
    let marks_started = Instant::now();
    let ids: Vec<String> = picked.rows.iter().map(|r| r.id.clone()).collect();
    let noted = noted_among(port, &ids)?;
    let hashes = hashes_among(port, &ids)?;
    let (tags, events) = (tag_marks(port, &ids)?, voxvulgi_calendar::reads::event_marks(port, &ids)?);
    let (who, books) = (who_marks(port, &ids)?, req.filters.subject_id.as_deref().map(|s| book_marks(port, s, &ids)).transpose()?);
    // A book's Hidden view also holds items hidden only from that book (VV-0361-TD-019).
    let everywhere = (req.view == View::Hidden && books.is_some()).then(|| hidden_among(port, &ids)).transpose()?;
    let rows: Vec<Value> = picked.rows.iter().map(|r| {
        let hidden = everywhere.as_ref().map_or(req.view == View::Hidden, |set| set.contains(&r.id));
        let mut row = lean_row(r, hidden, noted.contains(&r.id), hashes.get(&r.id));
        if let Value::Object(map) = &mut row {
            mark(map, &r.id, &tags, find.as_ref().map(|f| &f.note_only));
            map.insert("sb_event".into(), events.get(&r.id).cloned().unwrap_or(Value::Null));
        }
        add_marks(&mut row, who.get(&r.id), books.as_ref().and_then(|b| b.get(&r.id)));
        row
    }).collect();
    let marks_ms = marks_started.elapsed().as_millis() as u64;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    host.emit("sourcebook_gallery_page", json!({
        "view": req.view.name(), "plan": picked.plan, "chunks": picked.chunks, "scanned": picked.scanned,
        "returned": rows.len(), "hydrate_ms": marks_ms, "rows_first": true, "total_ms": elapsed_ms,
        "filter": filter_trace(&req.filters),
    }), "info");
    let mut answer = json!({
        "rows": rows, "next_cursor": picked.next.as_ref().map(Cursor::json), "plan": picked.plan,
        "chunks": picked.chunks, "scanned": picked.scanned, "elapsed_ms": elapsed_ms, "sync_run_id": sync_run_id,
    });
    // D1: the book of a deleted or merged-away subject is empty; say why ("deleted", "merged:<id>").
    if picked.plan == "subject_retired" {
        answer["subject_state"] = json!(req.filters.subject_id.as_deref().map(|s| retired_state(port, s)).transpose()?.flatten());
    }
    if let Some(label) = crate::calendar::label(port, &req.filters)? {
        answer["filter_label"] = json!(label);
    }
    Ok(answer)
}

/// `sourcebook.gallery.rows`: the full `library_query_rows` rows (same engine call, every field)
/// of up to 50 ids, in the given order, plus the Sourcebook marks; ids that no longer exist are
/// listed under `missing`.
pub(crate) fn full_rows(host: &Host, input: &Value) -> Result<Value, SbError> {
    let started = Instant::now();
    let ids = id_list(input, "item_ids", MAX_FULL_ROWS)?;
    if ids.is_empty() {
        return Err(SbError::invalid_input(format!("Send item_ids: 1 to {MAX_FULL_ROWS} item ids.")));
    }
    let port = host.port();
    // Both key forms (D-2026-12-04-wp0361-uuid-correction).
    let existing: HashSet<String> = read_at::<Vec<String>>(port, voxvulgi_sourcebook::repair::ITEMS_PRESENT_SQL, json!({"ids": ids}), 0)?
        .into_iter().collect();
    let (found, missing): (Vec<String>, Vec<String>) = ids.into_iter().partition(|id| existing.contains(id));
    let query = query_text(input);
    let rows = hydrate(host, &found, query.as_deref(), request(input)?.filters.subject_id.as_deref())?;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    host.emit("sourcebook_gallery_rows", json!({"requested": found.len() + missing.len(), "returned": rows.len(), "total_ms": elapsed_ms}), "info");
    Ok(json!({"rows": rows, "missing": missing, "elapsed_ms": elapsed_ms}))
}

/// `library_query_rows`' rows for the ids (same call, same fields) plus the Sourcebook marks.
pub(crate) fn hydrate(host: &Host, ids: &[String], query: Option<&str>, subject: Option<&str>) -> Result<Vec<Value>, SbError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = host.store.desktop_library_query_rows(ids, query).map_err(engine_error)?;
    let noted = noted_among(host.port(), ids)?;
    let hidden = hidden_among(host.port(), ids)?;
    let hashes = hashes_among(host.port(), ids)?;
    let tags = tag_marks(host.port(), ids)?;
    let (who, books) = (who_marks(host.port(), ids)?, subject.map(|s| book_marks(host.port(), s, ids)).transpose()?);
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
            mark(map, &id, &tags, None);
        }
        add_marks(&mut value, who.get(&id), books.as_ref().and_then(|b| b.get(&id)));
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

/// Walks the canonical set of a gallery request server-side to its end (VV-SOT-004,
/// VV-0360-TD-018): the page plans (Find: one Find list), never the loaded rows. `each` answers
/// false to stop; the answer is whether the walk reached the end.
fn walk_view(host: &Host, req: &Request, cancel: &CancelFlag, deadline: Option<Instant>, mut each: impl FnMut(&WalkRow) -> bool) -> Result<bool, SbError> {
    let find = req.query.as_deref().map(|q| find_for(host, req, q)).transpose()?;
    let mut cursor = None;
    loop {
        if cancel.is_cancelled() {
            return Err(SbError::new(ErrorCode::Cancelled, "The walk of the view was cancelled; nothing was changed."));
        }
        if deadline.is_some_and(|d| Instant::now() > d) {
            return Ok(false);
        }
        let picked = pick(host, req, find.as_ref(), cursor, 200)?;
        if !picked.rows.iter().all(&mut each) {
            return Ok(false);
        }
        cursor = picked.next;
        if cursor.is_none() {
            return Ok(true);
        }
    }
}

/// The ids of a request's canonical set, at most `cap` (bulk runs): `(ids, over_cap)`.
pub(crate) fn view_ids(host: &Host, input: &Value, cap: usize, cancel: &CancelFlag) -> Result<(Vec<String>, bool), SbError> {
    let mut ids = Vec::new();
    walk_view(host, &resolved(host, input)?, cancel, None, |row| {
        ids.push(row.id.clone());
        ids.len() <= cap
    })?;
    let over = ids.len() > cap;
    ids.truncate(cap);
    Ok((ids, over))
}

/// The canonical set of a gallery view for the Facial folder (decision facial-input, VV-SOT-004,
/// WP-0360 with its tag and album filters): `(item id, media path, scrape id)` of its pictures,
/// at most `cap + 1`, and the number of videos left out.
pub(crate) fn view_pictures(host: &Host, input: &Value, cap: usize) -> Result<(Vec<(String, String, Option<String>)>, u64), SbError> {
    let mut pictures: Vec<WalkRow> = Vec::new();
    let mut videos = 0u64;
    walk_view(host, &resolved(host, input)?, &CancelFlag::new(), None, |row| {
        match row.kind {
            Kind::Image => pictures.push(row.clone()),
            Kind::Video => videos += 1,
            _ => {}
        }
        pictures.len() <= cap
    })?;
    let ids: Vec<String> = pictures.iter().map(|r| r.id.clone()).collect();
    let hashes = hashes_among(host.port(), &ids)?;
    Ok((pictures.into_iter().map(|r| {
        let path = r.fields.get(2).and_then(Value::as_str).unwrap_or_default().to_owned();
        let hash = hashes.get(&r.id).cloned();
        (r.id, path, hash)
    }).collect(), videos))
}

pub(crate) fn count(host: &Host, input: &Value) -> Result<Value, SbError> {
    let started = Instant::now();
    let req = resolved(host, input)?;
    let view = req.view;
    let port = host.port();
    let (total, exact) = if req.query.is_some() || filtered(&req.filters) {
        // Find, tag and album views: a bounded walk of the same plan (VV-0360-TD-016).
        let mut total = 0u64;
        let exact = walk_view(host, &req, &CancelFlag::new(), Some(started + COUNT_WAIT), |_| { total += 1; true })?;
        (total, exact)
    } else {
        match view {
            View::Hidden => (hidden_census(port).map(|c| c.image + c.video + c.audio + c.other)?, true),
            View::Favourites => {
                let (rows, _) = rows_by_ids(port, &req.favourites)?;
                let hidden = hidden_among(port, &req.favourites)?;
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
    /// not edited; the copies in voxvulgi_sourcebook cannot drift silently).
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

    #[test]
    fn wp0360_request_filters() {
        let t = "0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4";
        let req = request(&json!({"view": "pictures", "tag_ids": [t, t], "album_id": t, "query": "  x "})).unwrap();
        assert_eq!((req.filters.tag_ids.len(), req.filters.album_id.as_deref(), req.query.as_deref()), (1, Some(t), Some("x")));
        assert!(request(&json!({"tag_ids": [t, t.replace('0', "1"), t.replace('0', "2"), t.replace('0', "3"), t.replace('0', "4")]})).is_err());
        assert!(request(&json!({"tag_ids": ["not-a-tag"]})).is_err());
        assert!(request(&json!({"album_id": "x"})).is_err());
        let none = request(&json!({"tag_ids": null, "album_id": null})).unwrap();
        assert!(!filtered(&none.filters) && none.view == View::All);
    }
}
