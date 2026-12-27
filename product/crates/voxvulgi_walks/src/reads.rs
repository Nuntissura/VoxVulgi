//! The three reads (interface.commands): an event's depth (`sourcebook.depth.event`), a subject's
//! sources (`sourcebook.depth.sources`) and the out-of-reach list (`sourcebook.depth.out_of_reach`).
//! Each sends at most 4 store requests; a cell whose ev_rev differs from its event's rev reads as
//! no cell. Labels and profile links are joined from `sb_source` at answer time.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use serde_json::{json, Value};
use voxvulgi_calendar::rows::{by_keys_sql, normal_id, EventRow, EVENT_COLS};
use voxvulgi_kernel::store_ext::decode;
use voxvulgi_kernel::when::day_of;
use voxvulgi_kernel::{ErrorCode, SbError, StorePort};
use voxvulgi_subjects::rows::{LINK_COLS, READ_SOURCES_SQL, READ_SUBJECTS_SQL};
use voxvulgi_subjects::schema::OUT_OF_REACH;
use voxvulgi_subjects::{MemberRow, SourceLinkRow, SourceRow, SubjectRow};

use crate::rows::{walk_key, CellRow, WalkRow, CELL_COLS, WALK_COLS};
use crate::{default_offset, pending_run, MAX_OUT_OF_REACH_LIST, MAX_SOURCES_PER_EVENT};

/// Statement `index` of a request's results, decoded.
fn at<T: serde::de::DeserializeOwned>(results: &mut [Value], index: usize) -> Result<T, SbError> {
    let value = results.get_mut(index).map(Value::take).ok_or_else(|| decode("a statement result is missing"))?;
    serde_json::from_value(value).map_err(|e| decode(&e.to_string()))
}

fn walk_sql(param: &str) -> String {
    format!("SELECT {WALK_COLS} FROM ${param}.map(|$k| type::record('sb_walk', $k)) WHERE walk_key != NONE;")
}

/// Source rows and walks of `keys` in one request: (sources by key, walks by record key).
fn sources_and_walks(port: &dyn StorePort, keys: &[String], slots: &[&str]) -> Result<(BTreeMap<String, SourceRow>, BTreeMap<String, WalkRow>), SbError> {
    if keys.is_empty() {
        return Ok((BTreeMap::new(), BTreeMap::new()));
    }
    let wkeys: Vec<String> = keys.iter().flat_map(|k| slots.iter().map(move |s| walk_key(k, s))).collect();
    let sql = format!("{}\n{}", READ_SOURCES_SQL.replace("$keys", "$sk"), walk_sql("wk"));
    let mut results = port.read(&sql, json!({"sk": keys, "wk": wkeys}))?;
    let sources: Vec<SourceRow> = at(&mut results, 0)?;
    let walks: Vec<WalkRow> = at(&mut results, 1)?;
    Ok((sources.into_iter().map(|s| (s.source_key.clone(), s)).collect(), walks.into_iter().map(|w| (w.walk_key.clone(), w)).collect()))
}

/// The depth object of a cell (`action` and `waiting` stay null: packet 12).
pub(crate) fn depth_of(cell: &CellRow) -> Value {
    json!({
        "label": cell.label, "n": cell.n, "m": cell.m, "out_of_reach": cell.oor, "since_day": cell.since_day, "a": cell.a, "b": cell.b,
        "as_of_day": cell.as_of_day, "action": null, "waiting": null,
    })
}

/// `sourcebook.depth.event`: the event's colour and its sources (reachable open, covered,
/// starts_after, then out of reach, each by label); an upcoming event, an event without a cell and
/// one whose cell is stale answer colour, colour_reason and depth null and no sources.
pub fn event_depth(port: &dyn StorePort, event_id: &str, today: u32) -> Result<Value, SbError> {
    let sql = format!("{}\n{}", by_keys_sql("sb_event", EVENT_COLS, "event_id"), format_args!("SELECT {CELL_COLS} FROM $keys.map(|$k| type::record('sb_cell', $k)) WHERE event_id != NONE;"));
    let mut results = port.read(&sql, json!({ "keys": [event_id] }))?;
    let events: Vec<EventRow> = at(&mut results, 0)?;
    let cells: Vec<CellRow> = at(&mut results, 1)?;
    let event = events.into_iter().find(|e| e.is_active()).ok_or_else(|| SbError::new(ErrorCode::NotFound, "This event no longer exists; reload the calendar."))?;
    let upcoming = event.latest_day >= today;
    let cell = cells.into_iter().find(|c| !upcoming && c.ev_rev == event.rev);
    let mut answer = json!({
        "event_id": event.event_id, "upcoming": upcoming, "colour": null, "colour_reason": null, "depth": null, "as_of_ms": null, "sources": [],
        "more_sources": 0, "run_id": pending_run(),
    });
    let Some(cell) = cell else { return Ok(answer) };
    let entries = cell.cells();
    let keys: Vec<String> = entries.iter().map(|c| c.k.clone()).collect();
    let (sources, walks) = sources_and_walks(port, &keys, &["last"])?;
    let as_of = entries.iter().filter(|c| c.g == "reachable").filter_map(|c| walks.get(&walk_key(&c.k, "last")).map(|w| w.measured_at_ms)).filter(|t| *t > 0).min();
    let rank = |c: &crate::SourceCell| match (c.g.as_str(), c.s.as_deref()) {
        ("reachable", Some("open")) => 0,
        ("reachable", Some("covered")) => 1,
        ("reachable", _) => 2,
        _ => 3,
    };
    let label = |k: &str| sources.get(k).map(|s| s.label.clone()).unwrap_or_default();
    let mut ordered: Vec<&crate::SourceCell> = entries.iter().collect();
    ordered.sort_by(|a, b| (rank(a), label(&a.k).to_lowercase(), &a.k).cmp(&(rank(b), label(&b.k).to_lowercase(), &b.k)));
    let list: Vec<Value> = ordered
        .into_iter()
        .map(|c| {
            let s = sources.get(&c.k);
            json!({
                "source_key": c.k, "service": s.map(|s| s.service.clone()), "label": label(&c.k), "profile_link": s.map(|s| s.profile_link.clone()),
                "group": c.g, "state": c.s, "reason": c.r, "a": c.a, "b": c.b, "via_group": c.v,
            })
        })
        .collect();
    answer["colour"] = json!(cell.colour);
    answer["colour_reason"] = json!(cell.reason);
    answer["depth"] = depth_of(&cell);
    answer["as_of_ms"] = json!(as_of);
    answer["more_sources"] = json!((cell.m as usize).saturating_sub(list.len().min(MAX_SOURCES_PER_EVENT)));
    answer["sources"] = Value::Array(list);
    Ok(answer)
}

/// A Seoul day of an instant.
fn seoul(t: Option<i64>) -> Option<u32> {
    t.filter(|t| *t > 0).map(|t| day_of(t, default_offset()))
}

/// A walk's reason numbers as shown: the instants of failed and read_past as Seoul days.
fn shown_numbers(w: &WalkRow) -> (Option<i64>, Option<i64>) {
    match w.reason.as_str() {
        "failed" | "read_past" => (seoul(w.a).map(i64::from), w.b),
        _ => (w.a, w.b),
    }
}

/// The walk object of a source: the clean walk when one exists (with the newer check's reason
/// when that one does not count), else the last walk.
fn walk_value(last: Option<&WalkRow>, clean: Option<&WalkRow>) -> Value {
    let Some(shown) = clean.or(last) else { return Value::Null };
    let later = match (clean, last) {
        (Some(_), Some(l)) if !l.qualifies => Some(l),
        _ => None,
    };
    let (a, b) = shown_numbers(shown);
    json!({
        "end": shown.end, "qualifies": shown.qualifies, "reason": shown.reason, "a": a, "b": b, "read_day": seoul(shown.success_ms),
        "start_day": seoul(shown.oldest_ms), "start_proven": shown.start_proven, "later_reason": later.map(|l| l.reason.clone()),
        "later_a": later.and_then(|l| shown_numbers(l).0), "listed": shown.listed, "downloaded": shown.downloaded, "missing_dated": shown.missing_dated,
        "missing_undated": shown.missing_undated, "missing_unseen": shown.missing_unseen, "undated": shown.undated, "vanished": shown.vanished,
        "operator_deleted": shown.operator_deleted, "stories": shown.stories, "subscriptions": shown.subscriptions, "measured_at_ms": shown.measured_at_ms,
    })
}

/// `sourcebook.depth.sources`: every linked source of the subject (own) and of its active groups
/// (via group), with its newest walk; three store requests.
pub fn source_depths(port: &dyn StorePort, subject_id: &str) -> Result<Value, SbError> {
    let started = Instant::now();
    let sql = format!("SELECT {LINK_COLS} FROM sb_source_link WHERE subject_id = $s;\n{}", voxvulgi_subjects::reads::groups_of_sql());
    let mut results = port.read(&sql, json!({"s": subject_id, "p": subject_id}))?;
    let own: Vec<SourceLinkRow> = at(&mut results, 0)?;
    let groups: Vec<MemberRow> = at(&mut results, 1)?;
    // WP-0373: listings of `sourcebook.source.add` are not known sources (`sourcebook.sources.list` shows them)
    let mut via: BTreeMap<String, Option<String>> = own.into_iter().filter(|l| l.counts()).map(|l| (l.source_key, None)).collect();
    let group_ids: Vec<String> = groups.into_iter().filter(|m| m.linked).map(|m| normal_id(&m.group_id)).collect::<BTreeSet<_>>().into_iter().collect();
    if !group_ids.is_empty() {
        let mut sql = READ_SUBJECTS_SQL.to_owned();
        let mut params = json!({ "keys": group_ids });
        for (i, g) in group_ids.iter().enumerate() {
            sql.push_str(&format!("\nSELECT {LINK_COLS} FROM sb_source_link WHERE subject_id = $g{i};"));
            params[format!("g{i}")] = json!(g);
        }
        let mut results = port.read(&sql, params)?;
        let rows: Vec<SubjectRow> = at(&mut results, 0)?;
        let active: BTreeSet<String> = rows.into_iter().filter(|r| r.is_active()).map(|r| normal_id(&r.subject_id)).collect();
        for (i, g) in group_ids.iter().enumerate() {
            let links: Vec<SourceLinkRow> = at(&mut results, i + 1)?;
            if active.contains(g) {
                for l in links.into_iter().filter(|l| l.counts()) {
                    via.entry(l.source_key).or_insert_with(|| Some(g.clone()));
                }
            }
        }
    }
    let keys: Vec<String> = via.keys().cloned().collect();
    let (sources, walks) = sources_and_walks(port, &keys, &["last", "clean"])?;
    let mut list: Vec<(bool, String, Value)> = Vec::new();
    let (mut reachable, mut oor, mut read_to_end) = (0, 0, 0);
    for (key, group) in &via {
        let s = sources.get(key);
        let out = s.is_some_and(|s| s.state == OUT_OF_REACH);
        let last = walks.get(&walk_key(key, "last"));
        let clean = walks.get(&walk_key(key, "clean")).filter(|c| c.qualifies);
        let label = s.map(|s| s.label.clone()).unwrap_or_default();
        if out {
            oor += 1;
        } else {
            reachable += 1;
            read_to_end += usize::from(clean.is_some());
        }
        let walk = if out { Value::Null } else { walk_value(last, clean) };
        list.push((out, label.to_lowercase(), json!({
            "source_key": key, "service": s.map(|s| s.service.clone()), "label": label, "profile_link": s.map(|s| s.profile_link.clone()),
            "group": if out { "out_of_reach" } else { "reachable" }, "via": if group.is_some() { "group" } else { "own" }, "group_subject_id": group,
            "found": !out && last.is_some_and(|l| l.reason != "subscription_gone"), "walk": walk,
        })));
    }
    list.sort_by(|a, b| (a.0, &a.1, a.2["source_key"].as_str()).cmp(&(b.0, &b.1, b.2["source_key"].as_str())));
    Ok(json!({
        "subject_id": subject_id, "sources": list.into_iter().map(|(_, _, v)| v).collect::<Vec<_>>(),
        "counts": {"reachable": reachable, "out_of_reach": oor, "read_to_end": read_to_end}, "run_id": pending_run(),
        "elapsed_ms": started.elapsed().as_millis() as u64,
    }))
}

/// `sourcebook.depth.out_of_reach`: every source whose state is out_of_reach (at most 2,000), by
/// label then profile link, filtered by `query` (label or profile link, any case); `linked` to the
/// subject and `linked_to` subjects; two store requests.
pub fn out_of_reach(port: &dyn StorePort, subject_id: Option<&str>, query: Option<&str>) -> Result<Value, SbError> {
    let started = Instant::now();
    let mut rows = voxvulgi_subjects::reads::sources_in_state(port, OUT_OF_REACH, MAX_OUT_OF_REACH_LIST)?;
    rows.retain(|s| !s.listed_only()); // WP-0373: old-job accounts only
    let links: Vec<(String, String)> = voxvulgi_kernel::store_ext::read_at::<Vec<Vec<Value>>>(port, voxvulgi_subjects::reads::LINKED_LINKS_SQL, json!({}), 0)?
        .into_iter()
        .filter_map(|pair| Some((normal_id(pair.first()?.as_str()?), voxvulgi_subjects::rows::stored_key(pair.get(1)?.as_str()?))))
        .collect();
    let mut by_source: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (subject, key) in &links {
        by_source.entry(key.as_str()).or_default().insert(subject.as_str());
    }
    let needle = query.map(|q| q.trim().to_lowercase()).filter(|q| !q.is_empty());
    let subject = subject_id.map(normal_id);
    let mut list: Vec<&SourceRow> = rows
        .iter()
        .filter(|s| needle.as_ref().is_none_or(|n| s.label.to_lowercase().contains(n.as_str()) || s.profile_link.to_lowercase().contains(n.as_str())))
        .collect();
    list.sort_by(|a, b| (a.label.to_lowercase(), &a.profile_link).cmp(&(b.label.to_lowercase(), &b.profile_link)));
    let mut linked_total = 0;
    let sources: Vec<Value> = list
        .iter()
        .map(|s| {
            let subjects = by_source.get(s.source_key.as_str());
            let linked_to = subjects.map_or(0, |set| set.len());
            linked_total += usize::from(linked_to > 0);
            json!({
                "source_key": s.source_key, "service": s.service, "profile_link": s.profile_link, "label": s.label,
                "linked": subject.as_deref().is_some_and(|id| subjects.is_some_and(|set| set.contains(id))), "linked_to": linked_to,
            })
        })
        .collect();
    Ok(json!({"sources": sources, "total": list.len(), "linked_total": linked_total, "elapsed_ms": started.elapsed().as_millis() as u64}))
}
