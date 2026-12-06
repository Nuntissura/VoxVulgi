//! "No event yet" for books and the nearest events (VV-0362-TD-032; lead decision no-event-yet): a
//! subject's in-book items without a confirmed or by-date placement and not hidden, by day with
//! their basis (uploaded, a date in the title, downloaded), newest first. Titles are read through
//! the host in chunks of 200, outside any lock.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use voxvulgi_kernel::store_ext::read_at;
use voxvulgi_kernel::when::{add_days, day_of, is_real_day};
use voxvulgi_kernel::{SbError, StorePort};

use crate::placement::default_offset;
use crate::reads::{day_text, item_flags, library_rows, ACTIVE_EVENTS_SQL};
use crate::rows::{events_of_subject, normal_id, placements_of_items, EventRow};
use crate::{CalendarHost, MAX_BOOK_ITEMS, NEAREST_AFTER_DAYS, NEAREST_BEFORE_DAYS};

/// An event beside a day group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Nearest {
    pub event_id: String,
    pub name: String,
    pub day_text: String,
    pub confirm_state: String,
}

/// One day of a subject's unplaced book items.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DayGroup {
    pub day: u32,
    /// `uploaded`, `title` or `downloaded`.
    pub basis: &'static str,
    pub items: u64,
    pub nearest: Vec<Nearest>,
}

/// The scrape ids of items (`sb_item.hash`, point reads).
pub const HASHES_SQL: &str = "SELECT item_id, hash FROM $ids.map(|$i| type::record('sb_item', $i)) WHERE item_id != NONE;";
/// The items among `$ids` brought in from an old job (idx_sb_capture_item).
pub const BROUGHT_IN_SQL: &str = "SELECT VALUE item_id FROM sb_capture WHERE item_id IN $ids;";

/// The unplaced items of a subject's book: (item id, day, basis), and whether the book is over the
/// limit (only its first 20,000 items are read).
pub fn unplaced_items(host: &dyn CalendarHost, subject_id: &str) -> Result<(Vec<(String, u32, &'static str)>, bool), SbError> {
    voxvulgi_subjects::check_subject_id(subject_id)?;
    let port = host.port();
    let book: Vec<voxvulgi_subjects::BookRow> = voxvulgi_subjects::reads::book_rows_every(port, subject_id)?.into_iter().filter(|b| b.in_book && !b.hidden_in_book).collect();
    let over = book.len() > MAX_BOOK_ITEMS;
    let book = &book[..book.len().min(MAX_BOOK_ITEMS)];
    let ids: Vec<String> = book.iter().map(|b| normal_id(&b.item_id)).collect();
    let placed: BTreeSet<String> = placements_of_items(port, &ids)?.into_iter().filter(|p| p.is_placed()).map(|p| p.item_id).collect();
    let flags = item_flags(port, &ids)?;
    let open: Vec<&voxvulgi_subjects::BookRow> = book.iter().filter(|b| {
        let id = normal_id(&b.item_id);
        !placed.contains(&id) && !flags.get(&id).is_some_and(|f| f.0 || f.1)
    }).collect();
    let undated: Vec<String> = open.iter().filter(|b| b.upload_at_ms.is_none()).map(|b| normal_id(&b.item_id)).collect();
    // D5: dates come from archiver titles only: never for brought-in pictures (their library title is
    // the scrape id) and never from a title equal to the item's scrape id.
    let mut hashes = std::collections::HashMap::new();
    let mut brought_in = BTreeSet::new();
    for chunk in undated.chunks(crate::rows::READ_CHUNK) {
        let mut out = port.read(&format!("{HASHES_SQL}\n{BROUGHT_IN_SQL}"), json!({"ids": chunk}))?;
        let rows: Vec<Value> = serde_json::from_value(out.get_mut(0).map(Value::take).unwrap_or_default()).unwrap_or_default();
        hashes.extend(rows.iter().filter_map(|r| Some((normal_id(r["item_id"].as_str()?), r["hash"].as_str()?.to_owned()))));
        let ids: Vec<String> = serde_json::from_value(out.get_mut(1).map(Value::take).unwrap_or_default()).unwrap_or_default();
        brought_in.extend(ids.iter().map(|i| normal_id(i)));
    }
    let archived: Vec<String> = undated.into_iter().filter(|i| !brought_in.contains(i)).collect();
    let mut titles = std::collections::HashMap::new();
    for chunk in archived.chunks(200) {
        titles.extend(host.titles(chunk)?);
    }
    let offset = default_offset();
    let out = open.iter().map(|b| {
        let id = normal_id(&b.item_id);
        let title = titles.get(&id).and_then(|t| {
            let scrape = hashes.get(&id);
            let days: BTreeSet<u32> = t.iter().filter(|t| Some(*t) != scrape && !crate::is_hex64(t.trim())).filter_map(|t| title_day(t)).collect();
            (days.len() == 1).then(|| days.into_iter().next()).flatten()
        });
        match (b.upload_at_ms, title) {
            (Some(up), _) => (id, day_of(up, offset), "uploaded"),
            (None, Some(day)) => (id, day, "title"),
            (None, None) => (id, day_of(b.item_created_at_ms, offset), "downloaded"),
        }
    }).collect();
    Ok((out, over))
}

/// The day groups and `over_limit` of a subject's unplaced book items, newest first.
pub fn unplaced_groups(host: &dyn CalendarHost, subject_id: &str) -> Result<(Vec<DayGroup>, bool), SbError> {
    let (items, over) = unplaced_items(host, subject_id)?;
    let mut groups: BTreeMap<(u32, &'static str), u64> = BTreeMap::new();
    for (_, day, basis) in &items {
        *groups.entry((*day, *basis)).or_default() += 1;
    }
    let days: Vec<u32> = groups.keys().map(|(d, _)| *d).collect::<BTreeSet<_>>().into_iter().collect();
    let near = nearest(host.port(), Some(subject_id), &days)?;
    let mut out: Vec<DayGroup> = groups.into_iter().map(|((day, basis), items)| DayGroup { day, basis, items, nearest: near.get(&day).cloned().unwrap_or_default() }).collect();
    out.sort_by(|a, b| (b.day, a.basis).cmp(&(a.day, b.basis)));
    Ok((out, over))
}

/// The day groups of a subject's in-book items without a confirmed or by-date placement and not
/// hidden, newest first.
pub fn unplaced_days(host: &dyn CalendarHost, subject_id: &str) -> Result<Vec<DayGroup>, SbError> {
    Ok(unplaced_groups(host, subject_id)?.0)
}

/// `sourcebook.calendar.unplaced.page`'s input.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct UnplacedRequest {
    pub subject_id: String,
    pub day: u32,
    pub basis: String,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

/// One page of a day group by item id: `{rows, next}`; rows are lean gallery tile rows (the
/// gallery's columns, `id`, `kind`, `sb_hidden`, `sb_has_note` false, `scrape_id`, `sb_full`,
/// `sb_event` null).
pub fn unplaced_page(host: &dyn CalendarHost, req: &UnplacedRequest) -> Result<Value, SbError> {
    let limit = req.limit.unwrap_or(100).clamp(1, 400);
    let (items, _) = unplaced_items(host, &req.subject_id)?;
    let mut ids: Vec<String> = items.into_iter().filter(|(id, d, b)| *d == req.day && *b == req.basis && req.cursor.as_deref().is_none_or(|c| id.as_str() > c)).map(|(id, _, _)| id).collect();
    ids.sort();
    let next = (ids.len() > limit).then(|| ids[limit - 1].clone());
    ids.truncate(limit);
    let library = library_rows(host.port(), &ids)?;
    let hashes: Vec<Value> = read_at(host.port(), HASHES_SQL, json!({"ids": ids}), 0)?;
    let rows: Vec<Value> = ids.iter().filter_map(|id| {
        let (row, kind) = library.get(id)?;
        let mut map: Map<String, Value> = row.as_object().cloned().unwrap_or_default();
        map.insert("id".into(), json!(id));
        map.insert("kind".into(), json!(if *kind == "picture" { "image" } else { *kind }));
        map.insert("sb_hidden".into(), json!(false));
        map.insert("sb_has_note".into(), json!(false));
        let hash = hashes.iter().find(|h| h["item_id"].as_str().map(normal_id).as_deref() == Some(id.as_str())).and_then(|h| h["hash"].as_str());
        map.insert("scrape_id".into(), json!(hash.filter(|_| *kind == "picture")));
        map.insert("sb_full".into(), json!(false));
        map.insert("sb_event".into(), Value::Null);
        Some(Value::Object(map))
    }).collect();
    Ok(json!({"rows": rows, "next": next}))
}

/// At most two active events a day: the same day first, then the nearest earlier within 7 days,
/// then the nearest later within 2 days.
pub fn nearest(port: &dyn StorePort, subject_id: Option<&str>, days: &[u32]) -> Result<BTreeMap<u32, Vec<Nearest>>, SbError> {
    let events: Vec<EventRow> = match subject_id {
        Some(s) => events_of_subject(port, s)?,
        None => read_at::<Vec<EventRow>>(port, ACTIVE_EVENTS_SQL, json!({}), 0)?.into_iter().filter(EventRow::is_active).collect(),
    };
    let near = |e: &EventRow| Nearest { event_id: e.event_id.clone(), name: e.name.clone(), day_text: day_text(e), confirm_state: e.confirm_state.clone() };
    let mut out = BTreeMap::new();
    for &day in days {
        let mut list: Vec<Nearest> = events.iter().filter(|e| e.earliest_day <= day && day <= e.latest_day).map(near).collect();
        let before = events.iter().filter(|e| e.latest_day < day && e.latest_day >= add_days(day, -NEAREST_BEFORE_DAYS)).max_by_key(|e| (e.latest_day, std::cmp::Reverse(e.event_id.clone())));
        let after = events.iter().filter(|e| e.earliest_day > day && e.earliest_day <= add_days(day, NEAREST_AFTER_DAYS)).min_by_key(|e| (e.earliest_day, e.event_id.clone()));
        list.extend(before.map(near));
        list.extend(after.map(near));
        list.truncate(2);
        out.insert(day, list);
    }
    Ok(out)
}

/// The day a title names: a YYMMDD token bounded by non-digits (2000 to 2099), YYYY-MM-DD or
/// YYYY.MM.DD; a title with two different days names none.
pub fn title_day(title: &str) -> Option<u32> {
    let mut days = BTreeSet::new();
    let b = title.as_bytes();
    let digit = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    let num = |a: usize, n: usize| title.get(a..a + n).and_then(|t| t.parse::<u32>().ok());
    let mut i = 0;
    while i < b.len() {
        if !digit(i) || (i > 0 && digit(i - 1)) {
            i += 1;
            continue;
        }
        let run = (i..b.len()).take_while(|k| digit(*k)).count();
        if run == 4 && matches!(b.get(i + 4), Some(b'-') | Some(b'.')) && b.get(i + 7) == b.get(i + 4) && (5..7).chain(8..10).all(|k| digit(i + k)) && !digit(i + 10) {
            if let (Some(y), Some(m), Some(d)) = (num(i, 4), num(i + 5, 2), num(i + 8, 2)) {
                let day = y * 10_000 + m * 100 + d;
                if is_real_day(day) {
                    days.insert(day);
                }
            }
            i += 10;
            continue;
        }
        if run == 6 {
            if let Some(n) = num(i, 6) {
                let day = 20_000_000 + n;
                if is_real_day(day) {
                    days.insert(day);
                }
            }
        }
        i += run;
    }
    (days.len() == 1).then(|| days.into_iter().next()).flatten()
}
