//! Placement by upload date and its sync, attach from batch, and the title rule for "Confirm N"
//! (VV-0362-TD-027 to TD-031, TD-035; lead decisions placement-by-date, confirm, attach-from-batch).
//! Automatic paths write `by_date` rows only on confirmed active events (the planner checks again
//! in the save's read) and never touch `confirmed` or `rejected` rows.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use voxvulgi_annotations::ItemIdentity;
use voxvulgi_kernel::store_ext::read_at;
use voxvulgi_kernel::when::{add_days, day_of, fixed_offset};
use voxvulgi_kernel::{CancelFlag, ErrorCode, SbError, StorePort};
use voxvulgi_subjects::SubjectName;

use crate::saves::ChunkWriter;
use crate::plans::{keep_changes, new_placement, plan_live_placements, Change, PlacementWant};
use crate::rows::{events_of_subject, list_json, normal_id, placement_key, placements_of_items, EventRow, PlacementRow};
use crate::{CalendarHost, RunCtx, CHUNK_ROWS, DEFAULT_ZONE, OPEN_SYNC_EVERY_MS, PLACE_CHUNK_FIRST, PLACE_CHUNK_MIN, PLACE_TARGET_HOLD_MS, PLACE_WINDOW_DAYS};

/// One event as the by-date rule sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventWindow {
    pub event_id: String,
    pub earliest_day: u32,
    pub latest_day: u32,
    /// Minutes east of UTC (None: the default zone's).
    pub offset_min: Option<i32>,
    pub confirmed: bool,
    pub active: bool,
}

impl EventWindow {
    pub fn of(row: &EventRow) -> EventWindow {
        EventWindow { event_id: row.event_id.clone(), earliest_day: row.earliest_day, latest_day: row.latest_day, offset_min: row.offset_min, confirmed: row.is_confirmed(), active: row.is_active() }
    }
}

/// One in-book item as the by-date rule sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookDated {
    pub item_id: String,
    pub upload_at_ms: Option<i64>,
}

/// The default zone's offset (Seoul +540).
pub fn default_offset() -> i32 {
    fixed_offset(DEFAULT_ZONE).unwrap_or(540)
}

/// Item -> event of the wanted by-date placements: the upload day in the event's offset from its
/// first day to its last day plus two days, exactly one confirmed active event (decision
/// placement-by-date). Items without an upload date are never placed.
pub fn wanted_by_date(events: &[EventWindow], items: &[BookDated], default_offset_min: i32) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for item in items {
        let Some(upload) = item.upload_at_ms else { continue };
        let mut hits = events.iter().filter(|e| e.confirmed && e.active).filter(|e| {
            let day = day_of(upload, e.offset_min.unwrap_or(default_offset_min));
            e.earliest_day <= day && day <= add_days(e.latest_day, PLACE_WINDOW_DAYS)
        });
        if let (Some(one), None) = (hits.next(), hits.next()) {
            out.insert(normal_id(&item.item_id), one.event_id.clone());
        }
    }
    out
}

/// The status result of a `placement_sync` run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct SyncReport {
    pub added: u64,
    pub withdrawn: u64,
    pub unchanged: u64,
    pub items_dated: u64,
    pub items_undated: u64,
    /// By-date placements whose `named` changed with the event's names (D14).
    pub renamed: u64,
    pub chunks: u64,
    pub max_hold_ms: u64,
}

/// The placements of the next save from the last one's hold (D11): scaled toward
/// [`PLACE_TARGET_HOLD_MS`], between [`PLACE_CHUNK_MIN`] and [`CHUNK_ROWS`].
pub fn next_chunk(rows: usize, hold_ms: u64) -> usize {
    let scaled = rows as u64 * PLACE_TARGET_HOLD_MS / hold_ms.max(1);
    (scaled as usize).clamp(PLACE_CHUNK_MIN, CHUNK_ROWS)
}

/// Writes wanted placements with their identities (items no longer in the library are left out),
/// keeping the change list; answers the rows written. Saves are sized by the measured hold (D11):
/// the first holds [`PLACE_CHUNK_FIRST`] placements, each next one [`next_chunk`] of the last.
pub fn write_placements(writer: &mut ChunkWriter, host: &dyn CalendarHost, rows: Vec<PlacementRow>, cancel: &CancelFlag, changes: &mut Vec<Change>) -> Result<u64, SbError> {
    let mut written = 0;
    let (mut at, mut size) = (0, PLACE_CHUNK_FIRST);
    while at < rows.len() {
        let chunk = &rows[at..(at + size).min(rows.len())];
        at += chunk.len();
        if cancel.is_cancelled() {
            return Err(SbError::new(ErrorCode::Cancelled, "Placing was cancelled; start again to finish."));
        }
        let ids: Vec<String> = chunk.iter().map(|r| r.item_id.clone()).collect::<BTreeSet<_>>().into_iter().collect();
        let identities: HashMap<String, ItemIdentity> = host.identities(&ids)?.into_iter().map(|i| (normal_id(&i.item_id), i)).collect();
        let wants: Vec<PlacementWant> = chunk.iter().filter_map(|r| Some(PlacementWant { row: r.clone(), identity: identities.get(&r.item_id)?.clone() })).collect();
        let before: HashMap<String, PlacementRow> = crate::rows::placement_rows(host.port(), &wants.iter().map(|w| w.row.key()).collect::<Vec<_>>())?.into_iter().map(|r| (r.key(), r)).collect();
        let saved = writer.save(wants.len(), &mut |port: &dyn voxvulgi_kernel::StorePort, ctx: &voxvulgi_annotations::SaveContext| Ok(vec![plan_live_placements(port, &wants, ctx)?]))?;
        if saved.applied {
            size = next_chunk(chunk.len(), saved.hold_ms);
            written += saved.rows_of("sb_placement");
            for w in &wants {
                if before.get(&w.row.key()).is_none_or(|b| b.after() != w.row.after()) {
                    changes.push(Change::Placement { before: before.get(&w.row.key()).cloned(), after: w.row.clone(), identity: w.identity.clone() });
                }
            }
        }
    }
    Ok(written)
}

/// The `placement_sync` run's work for one subject: the wanted by-date set of its book diffed with
/// its `upload_date` placements; new ones added `by_date`, those no longer wanted (event
/// unconfirmed, retired or moved, item out of the book, upload date changed) `withdrawn`;
/// `confirmed` and `rejected` rows untouched.
pub fn sync_run(host: &dyn CalendarHost, subject_id: &str, ctx: &RunCtx, cancel: &CancelFlag) -> Result<SyncReport, SbError> {
    let port = host.port();
    let book = voxvulgi_subjects::reads::book_rows_every(port, subject_id)?;
    let in_book: Vec<&voxvulgi_subjects::BookRow> = book.iter().filter(|b| b.in_book).collect();
    let events = events_of_subject(port, subject_id)?;
    let windows: Vec<EventWindow> = events.iter().map(EventWindow::of).collect();
    let dated: Vec<BookDated> = in_book.iter().map(|b| BookDated { item_id: normal_id(&b.item_id), upload_at_ms: b.upload_at_ms }).collect();
    let wanted = wanted_by_date(&windows, &dated, default_offset());
    let mut report = SyncReport { items_dated: dated.iter().filter(|d| d.upload_at_ms.is_some()).count() as u64, ..SyncReport::default() };
    report.items_undated = dated.len() as u64 - report.items_dated;
    let all_items: Vec<String> = book.iter().map(|b| normal_id(&b.item_id)).collect();
    let subject_events: BTreeSet<&str> = events.iter().map(|e| e.event_id.as_str()).collect();
    let existing: Vec<PlacementRow> = placements_of_items(port, &all_items)?;
    let event_rows = crate::rows::event_map(port, &existing.iter().map(|p| p.event_id.clone()).collect::<Vec<_>>())?;
    let ours = |p: &PlacementRow| subject_events.contains(p.event_id.as_str()) || event_rows.get(&p.event_id).is_some_and(|e| e.subject_ids().iter().any(|s| s == subject_id));
    let have: HashMap<String, &PlacementRow> = existing.iter().filter(|p| ours(p)).map(|p| (p.key(), p)).collect();
    let sources: HashMap<String, Vec<String>> = book.iter().map(|b| (normal_id(&b.item_id), b.basis.sources.clone())).collect();
    let uploads: HashMap<String, i64> = in_book.iter().filter_map(|b| Some((normal_id(&b.item_id), b.upload_at_ms?))).collect();
    let mut rows: Vec<PlacementRow> = Vec::new();
    let by_date = by_date_of_events(port, &events)?;
    let mut new_items: Vec<String> = wanted.iter().filter(|(i, e)| have.get(&placement_key(e, i)).is_none()).map(|(i, _)| i.clone()).collect();
    new_items.extend(by_date.iter().filter(|p| p.how == "upload_date").map(|p| p.item_id.clone()));
    new_items.sort();
    new_items.dedup();
    let titles = host.titles(&new_items)?;
    let names: HashMap<&str, Vec<SubjectName>> = events.iter().map(|e| (e.event_id.as_str(), event_names(e))).collect();
    for (item, event) in &wanted {
        let key = placement_key(event, item);
        match have.get(&key) {
            Some(p) if p.state == "withdrawn" && p.how == "upload_date" => {
                rows.push(PlacementRow { state: "by_date".into(), ..(*p).clone() });
                report.added += 1;
            }
            Some(_) => report.unchanged += 1,
            None => {
                let offset = events.iter().find(|e| &e.event_id == event).and_then(|e| e.offset_min).unwrap_or(default_offset());
                let mut row = new_placement(event, item, "by_date", "upload_date", day_of(uploads[item], offset));
                row.sources_json = list_json(&sources.get(item).cloned().unwrap_or_default());
                let t: Vec<&str> = titles.get(item).map(|v| v.iter().map(String::as_str).collect()).unwrap_or_default();
                row.named = names.get(event.as_str()).is_some_and(|n| named(n, &t));
                rows.push(row);
                report.added += 1;
            }
        }
    }
    for p in have.values().filter(|p| p.state == "by_date" && p.how == "upload_date") {
        if wanted.get(&p.item_id) != Some(&p.event_id) {
            rows.push(PlacementRow { state: "withdrawn".into(), ..(*p).clone() });
            report.withdrawn += 1;
        }
    }
    // D14: an event's by-date placements name its current names (a rename or another name changes them).
    let labels = old_list_labels(port, &by_date)?;
    let written: BTreeSet<String> = rows.iter().map(PlacementRow::key).collect();
    for p in by_date.iter().filter(|p| !written.contains(&p.key())) {
        let texts: Vec<&str> = match p.how.as_str() {
            "old_list" => labels.get(&(p.item_id.clone(), p.batch_id.clone().unwrap_or_default())).map(|v| v.iter().map(String::as_str).collect()).unwrap_or_default(),
            _ => titles.get(&p.item_id).map(|v| v.iter().map(String::as_str).collect()).unwrap_or_default(),
        };
        let now = names.get(p.event_id.as_str()).is_some_and(|n| named(n, &texts));
        if now != p.named {
            rows.push(PlacementRow { named: now, ..p.clone() });
            report.renamed += 1;
        }
    }
    let mut writer = ChunkWriter::new(host, "sourcebook.calendar.sync", crate::saves::RUN_SYNC, &ctx.run_id);
    let mut changes = Vec::new();
    write_placements(&mut writer, host, rows, cancel, &mut changes)?;
    report.chunks = writer.chunks;
    report.max_hold_ms = writer.max_hold_ms;
    host.trace(json!({"run_id": ctx.run_id, "kind": crate::saves::RUN_SYNC, "phase": "end", "placements": report.added, "withdrawn": report.withdrawn, "chunks": writer.chunks, "max_hold_ms": writer.max_hold_ms, "store_requests": writer.requests}));
    Ok(report)
}

/// The by-date placements of events (idx_sb_place_event, 500 events a statement).
fn by_date_of_events(port: &dyn StorePort, events: &[EventRow]) -> Result<Vec<PlacementRow>, SbError> {
    let ids: Vec<String> = events.iter().map(|e| e.event_id.clone()).collect();
    let mut out = Vec::new();
    for chunk in ids.chunks(crate::rows::READ_CHUNK) {
        out.extend(read_at::<Vec<PlacementRow>>(port, BY_DATE_SQL, json!({"ids": chunk}), 0)?);
    }
    Ok(out)
}

/// The by-date placements of events (idx_sb_place_event).
pub const BY_DATE_SQL: &str = "SELECT event_id, item_id, state, how, basis_day, sources_json, batch_id, named, rev, field_save, last_op_id, last_op_hash, actor, created_at_ms, updated_at_ms FROM sb_placement WHERE event_id IN $ids AND state = 'by_date';";
/// The captures of items (idx_sb_capture_item): their batch and old-list claims.
pub const ITEM_CLAIMS_SQL: &str = "SELECT item_id, batch_id, claims_json FROM sb_capture WHERE item_id IN $ids;";

/// The old-list labels of the `old_list` placements' pictures, by (item, batch).
fn old_list_labels(port: &dyn StorePort, placements: &[PlacementRow]) -> Result<HashMap<(String, String), Vec<String>>, SbError> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Claims {
        #[serde(deserialize_with = "crate::rows::id_text")]
        item_id: String,
        batch_id: Option<String>,
        claims_json: Option<String>,
    }
    let ids: Vec<String> = placements.iter().filter(|p| p.how == "old_list").map(|p| p.item_id.clone()).collect::<BTreeSet<_>>().into_iter().collect();
    let mut out = HashMap::new();
    for chunk in ids.chunks(crate::rows::READ_CHUNK) {
        for c in read_at::<Vec<Claims>>(port, ITEM_CLAIMS_SQL, json!({"ids": chunk}), 0)? {
            out.insert((c.item_id, c.batch_id.unwrap_or_default()), voxvulgi_adopt::claims::labels(c.claims_json.as_deref().unwrap_or("[]")));
        }
    }
    Ok(out)
}

/// The event's names as subject names (for the title rule): its name and other names.
pub fn event_names(e: &EventRow) -> Vec<SubjectName> {
    std::iter::once(e.name.clone()).chain(e.names()).filter(|n| !n.trim().is_empty())
        .map(|n| SubjectName { fold: voxvulgi_annotations::fold_tag_name(&n), name: n, r#match: true }).collect()
}

struct Live {
    running: BTreeMap<String, String>,
    last: BTreeMap<String, i64>,
}

fn live() -> &'static Mutex<Live> {
    static LIVE: OnceLock<Mutex<Live>> = OnceLock::new();
    LIVE.get_or_init(|| Mutex::new(Live { running: BTreeMap::new(), last: BTreeMap::new() }))
}

/// Starts (or joins) the subject's placement sync: `{run_id, joined}`; `throttle` skips a subject
/// synced in the last 10 minutes (open-sync; Ok(None)); never in Safe Mode (Ok(None)). The run
/// table admits one `placement_sync` at a time per process; a busy refusal is not retried.
pub fn start_sync(host: &dyn CalendarHost, subject_id: &str, throttle: bool) -> Result<Option<Value>, SbError> {
    voxvulgi_subjects::check_subject_id(subject_id)?;
    let gate = host.gate();
    if gate.safe_mode {
        return Ok(None);
    }
    let run_id = {
        let mut l = live().lock().map_err(|_| SbError::new(ErrorCode::NotReady, "Placement checks are not available; restart VoxVulgi."))?;
        if let Some(run) = l.running.get(subject_id) {
            return Ok(Some(json!({"run_id": run, "joined": true})));
        }
        if throttle && l.last.get(subject_id).is_some_and(|t| gate.now_ms - t < OPEN_SYNC_EVERY_MS) {
            return Ok(None);
        }
        let run_id = host.new_ids(1).remove(0);
        l.running.insert(subject_id.to_owned(), run_id.clone());
        l.last.insert(subject_id.to_owned(), gate.now_ms);
        run_id
    };
    let subject = subject_id.to_owned();
    let work: crate::RunWork = Box::new(move |host: &dyn CalendarHost, ctx: &RunCtx| {
        let result = sync_run(host, &subject, ctx, &ctx.cancel);
        if let Ok(mut l) = live().lock() {
            l.running.remove(&subject);
        }
        let report = result.map_err(|e| (e, Value::Null))?;
        let value = serde_json::to_value(report).unwrap_or(Value::Null);
        Ok((value.clone(), value))
    });
    match host.start_run(crate::saves::RUN_SYNC, run_id.clone(), crate::sha_hex(&format!("sync\n{subject_id}")), work) {
        Ok(answer) => Ok(Some(json!({"run_id": answer["run_id"].as_str().unwrap_or(&run_id), "joined": false}))),
        Err(e) => {
            if let Ok(mut l) = live().lock() {
                l.running.remove(subject_id);
            }
            Err(e)
        }
    }
}

/// A day whose only event is unconfirmed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnconfirmedDay {
    pub day: u32,
    pub event_id: String,
    pub name: String,
    pub pictures: u64,
}

/// `sourcebook.calendar.attach_batch.preview`'s answer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct AttachPreview {
    pub preview_hash: String,
    pub days_one_event: u64,
    pub pictures_to_place: u64,
    pub days_unconfirmed_only: Vec<UnconfirmedDay>,
    pub days_no_event: u64,
    pub pictures_no_event: u64,
    pub pictures_no_day: u64,
    pub already_placed: u64,
}

#[derive(Debug, Clone, Deserialize)]
struct BatchPicture {
    capture_id: String,
    #[serde(deserialize_with = "crate::rows::id_text")]
    item_id: String,
    #[serde(default)]
    claim_day: u32,
    #[serde(default)]
    lane: String,
}

/// The pictures of a batch (kept and small lanes, not hidden, not removed) through
/// idx_sb_capture_day.
fn batch_pictures(port: &dyn StorePort, batch_id: &str) -> Result<Vec<BatchPicture>, SbError> {
    let rows: Vec<BatchPicture> = read_at(port, "SELECT capture_id, item_id, claim_day, lane FROM sb_capture WHERE batch_id = $b;", json!({"b": batch_id}), 0)?;
    let ids: Vec<String> = rows.iter().map(|r| r.item_id.clone()).collect();
    let flags = crate::reads::item_flags(port, &ids)?;
    Ok(rows.into_iter().filter(|r| r.lane != "rejects" && !r.item_id.is_empty() && flags.get(&r.item_id).is_none_or(|(h, rm)| !h && !rm)).collect())
}

/// The plan of attach from batch: (preview, wanted placements (event, picture, day)).
fn attach_plan(port: &dyn StorePort, batch_id: &str, subject_id: &str) -> Result<(AttachPreview, Vec<(String, BatchPicture)>), SbError> {
    if !crate::is_hex64(batch_id) {
        return Err(SbError::invalid_input("Send the batch_id of a batch (64 hex characters); reload the batches."));
    }
    voxvulgi_subjects::check_subject_id(subject_id)?;
    let pictures = batch_pictures(port, batch_id)?;
    let events = events_of_subject(port, subject_id)?;
    let placed: Vec<PlacementRow> = placements_of_items(port, &pictures.iter().map(|p| p.item_id.clone()).collect::<Vec<_>>())?;
    let mut preview = AttachPreview::default();
    let mut by_day: BTreeMap<u32, Vec<BatchPicture>> = BTreeMap::new();
    for p in pictures {
        let on_event = placed.iter().any(|r| r.item_id == p.item_id && r.is_placed());
        if on_event {
            preview.already_placed += 1;
        } else if p.claim_day == 0 {
            preview.pictures_no_day += 1;
        } else {
            by_day.entry(p.claim_day).or_default().push(p);
        }
    }
    let mut wanted = Vec::new();
    for (day, pics) in by_day {
        let covering: Vec<&EventRow> = events.iter().filter(|e| e.earliest_day <= day && day <= e.latest_day).collect();
        let confirmed: Vec<&&EventRow> = covering.iter().filter(|e| e.is_confirmed()).collect();
        match (confirmed.as_slice(), covering.first()) {
            ([one], _) => {
                let blocked: BTreeSet<&str> = placed.iter().filter(|r| r.event_id == one.event_id && matches!(r.state.as_str(), "withdrawn" | "rejected")).map(|r| r.item_id.as_str()).collect();
                let (skip, place): (Vec<BatchPicture>, Vec<BatchPicture>) = pics.into_iter().partition(|p| blocked.contains(p.item_id.as_str()));
                preview.already_placed += skip.len() as u64;
                if !place.is_empty() {
                    preview.days_one_event += 1;
                    preview.pictures_to_place += place.len() as u64;
                }
                wanted.extend(place.into_iter().map(|p| (one.event_id.clone(), p)));
            }
            ([], Some(e)) => preview.days_unconfirmed_only.push(UnconfirmedDay { day, event_id: e.event_id.clone(), name: e.name.clone(), pictures: pics.len() as u64 }),
            _ => {
                preview.days_no_event += 1;
                preview.pictures_no_event += pics.len() as u64;
            }
        }
    }
    preview.days_unconfirmed_only.sort_by(|a, b| b.day.cmp(&a.day));
    let value = serde_json::to_value(&preview).unwrap_or(Value::Null);
    preview.preview_hash = crate::sha_hex(&format!("{batch_id}\n{subject_id}\n{}", voxvulgi_adopt::canonical_json(&value)));
    Ok((preview, wanted))
}

/// Counts a batch's not-hidden pictures (kept and small) by claimed day against the subject's events.
pub fn attach_batch_preview(port: &dyn StorePort, batch_id: &str, subject_id: &str) -> Result<AttachPreview, SbError> {
    attach_plan(port, batch_id, subject_id).map(|(p, _)| p)
}

/// An approved attach from batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachStart {
    pub batch_id: String,
    pub subject_id: String,
    pub preview_hash: String,
    pub run_id: String,
    pub actor: String,
    pub actor_verified: bool,
}

/// The `attach_batch` run's work: `{placed, unchanged, chunks, max_hold_ms}`; refused when the
/// preview changed since it was shown.
pub fn attach_batch_run(host: &dyn CalendarHost, start: &AttachStart, ctx: &RunCtx, cancel: &CancelFlag) -> Result<Value, SbError> {
    let port = host.port();
    let (preview, wanted) = attach_plan(port, &start.batch_id, &start.subject_id)?;
    if preview.preview_hash != start.preview_hash {
        return Err(SbError::invalid_input("The batch or its events changed since the preview; look again."));
    }
    let events = crate::rows::event_map(port, &wanted.iter().map(|(e, _)| e.clone()).collect::<Vec<_>>())?;
    let mut rows = Vec::new();
    for chunk in wanted.chunks(voxvulgi_adopt::rows::READ_CHUNK) {
        let captures = voxvulgi_adopt::rows::read_captures(port, &chunk.iter().map(|(_, p)| p.capture_id.clone()).collect::<Vec<_>>())?;
        let claims: HashMap<String, String> = captures.into_iter().map(|c| (c.capture_id, c.claims_json)).collect();
        for (event_id, p) in chunk {
            let labels = voxvulgi_adopt::claims::labels(claims.get(&p.capture_id).map_or("[]", String::as_str));
            let mut row = new_placement(event_id, &p.item_id, "by_date", "old_list", p.claim_day);
            row.batch_id = Some(start.batch_id.clone());
            row.named = events.get(event_id).is_some_and(|e| named(&event_names(e), &labels.iter().map(String::as_str).collect::<Vec<_>>()));
            rows.push(row);
        }
    }
    let mut writer = ChunkWriter::new(host, "sourcebook.calendar.attach_batch.start", crate::saves::RUN_ATTACH, &ctx.run_id);
    let mut changes = Vec::new();
    let placed = write_placements(&mut writer, host, rows, cancel, &mut changes)?;
    keep_changes(&ctx.run_id, changes);
    host.trace(json!({"run_id": ctx.run_id, "kind": crate::saves::RUN_ATTACH, "phase": "end", "placements": placed, "chunks": writer.chunks, "max_hold_ms": writer.max_hold_ms, "store_requests": writer.requests}));
    Ok(json!({"placed": placed, "unchanged": preview.pictures_to_place.saturating_sub(placed), "chunks": writer.chunks, "max_hold_ms": writer.max_hold_ms}))
}

/// True when a title (or an old-list label) names the event or one of its other names
/// (`voxvulgi_subjects::names_title`, Hangul included).
pub fn named(event_names: &[SubjectName], titles: &[&str]) -> bool {
    voxvulgi_subjects::names_title(event_names, titles)
}
