//! The cell rule (decisions cell-rule, whose-sources): an event's window, its known sources, one
//! cell per source and the event's cell. `source_cell` and `event_cell` are pure; days of instants
//! are taken in the event's own offset (Seoul when it has none).

use std::collections::{BTreeMap, BTreeSet};

use voxvulgi_annotations::depth::{first_match, known_reason, CellState, Reachable};
use voxvulgi_kernel::when::{add_days, day_of, is_real_day};
use serde_json::{json, Value};
use voxvulgi_calendar::rows::normal_id;
use voxvulgi_kernel::store_ext::decode;
use voxvulgi_kernel::{SbError, StorePort};
use voxvulgi_subjects::reads::{all_subjects_sql, sources, LINKED_LINKS_SQL, LINKED_MEMBERS_SQL};
use voxvulgi_subjects::rows::stored_key;
use voxvulgi_subjects::schema::OUT_OF_REACH;
use voxvulgi_subjects::{SourceRow, SubjectKind, SubjectRow};

use crate::rows::{CellRow, SourceCell, WalkRow};
use crate::{default_offset, MAX_SOURCES_PER_EVENT, RULE_VERSION, WINDOW_DAYS};

/// An event's window: its first day to its last day plus WINDOW_DAYS, in its offset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventWindow {
    pub event_id: String,
    pub first_day: u32,
    pub last_day: u32,
    pub offset_min: i32,
    pub ev_rev: u64,
}

/// One known source of an event with its stored walks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KnownSource {
    pub source_key: String,
    pub out_of_reach: bool,
    pub via_group: bool,
    pub last: Option<WalkRow>,
    pub clean: Option<WalkRow>,
}

/// The window of an event (None unless both day bounds are real days).
pub fn window_of(event: &voxvulgi_calendar::EventRow, default_offset_min: i32) -> Option<EventWindow> {
    if !is_real_day(event.earliest_day) || !is_real_day(event.latest_day) {
        return None;
    }
    Some(EventWindow {
        event_id: event.event_id.clone(),
        first_day: event.earliest_day,
        last_day: add_days(event.latest_day, WINDOW_DAYS),
        offset_min: event.offset_min.unwrap_or(default_offset_min),
        ev_rev: event.rev,
    })
}

/// WP-0373 (VV-0373-TD-003): the links are those that count (`LINKED_LINKS_SQL` leaves the
/// listings of `sourcebook.source.add` out), so a listing is never measured and changes no cell.
/// The subjects, members, links and linked sources of the store, read once (D-A17): the subject,
/// linked-member and linked-link scans in one request, then the linked sources by key (400 a
/// request), so a pass pays a fixed number of requests whatever the number of subjects.
#[derive(Debug, Clone, Default)]
pub(crate) struct SourceGraph {
    /// Subject id -> (active, kind).
    subjects: BTreeMap<String, (bool, SubjectKind)>,
    /// Subject id -> its linked source keys.
    links: BTreeMap<String, BTreeSet<String>>,
    /// Person id -> the groups she is a linked member of.
    groups: BTreeMap<String, BTreeSet<String>>,
    /// Group id -> its linked members.
    members: BTreeMap<String, BTreeSet<String>>,
    /// The linked sources by key.
    pub(crate) sources: BTreeMap<String, SourceRow>,
}

impl SourceGraph {
    pub(crate) fn read(port: &dyn StorePort) -> Result<SourceGraph, SbError> {
        let sql = format!("{}\n{}\n{}", all_subjects_sql(), LINKED_MEMBERS_SQL, LINKED_LINKS_SQL);
        let mut results = port.read(&sql, json!({}))?;
        let mut take = |i: usize| results.get_mut(i).map(Value::take).ok_or_else(|| decode("a statement result is missing"));
        let rows: Vec<SubjectRow> = serde_json::from_value(take(0)?).map_err(|e| decode(&e.to_string()))?;
        let pairs = |v: Value| -> Vec<(String, String)> {
            v.as_array().into_iter().flatten().filter_map(|p| Some((p.get(0)?.as_str()?.to_owned(), p.get(1)?.as_str()?.to_owned()))).collect()
        };
        let (member_pairs, link_pairs) = (pairs(take(1)?), pairs(take(2)?));
        let mut g = SourceGraph { subjects: rows.into_iter().map(|r| (normal_id(&r.subject_id), (r.is_active(), r.kind))).collect(), ..SourceGraph::default() };
        for (group, person) in member_pairs {
            let (group, person) = (normal_id(&group), normal_id(&person));
            g.groups.entry(person.clone()).or_default().insert(group.clone());
            g.members.entry(group).or_default().insert(person);
        }
        for (subject, key) in link_pairs {
            g.links.entry(normal_id(&subject)).or_default().insert(stored_key(&key));
        }
        let keys: Vec<String> = g.links.values().flatten().cloned().collect::<BTreeSet<_>>().into_iter().collect();
        if !keys.is_empty() {
            g.sources = sources(port, &keys)?.into_iter().map(|s| (s.source_key.clone(), s)).collect();
        }
        Ok(g)
    }

    fn active(&self, subject: &str) -> bool {
        self.subjects.get(subject).is_some_and(|s| s.0)
    }

    /// One subject's known sources (decision whose-sources): (active, [(key, out of reach, only
    /// through a group)]) in key order.
    pub(crate) fn known(&self, subject: &str) -> (bool, Vec<(String, bool, bool)>) {
        let subject = normal_id(subject);
        if !self.active(&subject) {
            return (false, Vec::new());
        }
        let mut via_group: BTreeMap<String, bool> = self.links.get(&subject).into_iter().flatten().map(|k| (k.clone(), false)).collect();
        if self.subjects.get(&subject).is_some_and(|s| s.1 == SubjectKind::Person) {
            for group in self.groups.get(&subject).into_iter().flatten().filter(|g| self.active(g)) {
                for key in self.links.get(group).into_iter().flatten() {
                    via_group.entry(key.clone()).or_insert(true);
                }
            }
        }
        let oor = |k: &String| self.sources.get(k).is_some_and(|s| s.state == OUT_OF_REACH);
        (true, via_group.into_iter().map(|(k, v)| (k.clone(), oor(&k), v)).collect())
    }

    /// The subjects that count any of `keys`: linked to it, or linked members of a group linked to it.
    pub(crate) fn counting(&self, keys: &BTreeSet<String>) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for (subject, linked) in &self.links {
            if linked.is_disjoint(keys) {
                continue;
            }
            if self.subjects.get(subject).is_some_and(|s| s.1 == SubjectKind::Group) {
                out.extend(self.members.get(subject).into_iter().flatten().cloned());
            }
            out.insert(subject.clone());
        }
        out
    }
}

/// The known sources of each subject, from one read of the subject graph.
pub fn known_sources_many(port: &dyn StorePort, subject_ids: &[String]) -> Result<BTreeMap<String, (bool, Vec<(String, bool, bool)>)>, SbError> {
    let graph = SourceGraph::read(port)?;
    Ok(subject_ids.iter().map(|s| (normal_id(s), graph.known(s))).collect())
}

/// The known sources of subjects (decision whose-sources): the union over the active subjects of
/// their linked sources and, for a person, the linked sources of her active groups; each source key
/// once, with out of reach and only-through-a-group. Answers whether any subject is active.
pub fn known_sources(port: &dyn StorePort, subject_ids: &[String]) -> Result<(bool, Vec<(String, bool, bool)>), SbError> {
    let mut any = false;
    let mut union: BTreeMap<String, (bool, bool)> = BTreeMap::new();
    for (active, list) in known_sources_many(port, subject_ids)?.into_values() {
        any |= active;
        for (key, oor, via) in list {
            union.entry(key).or_insert((oor, via)).1 &= via;
        }
    }
    Ok((any, union.into_iter().map(|(k, (oor, via))| (k, oor, via)).collect()))
}

/// The walk's numbers as a cell shows them: the instants of failed and read_past as days.
fn numbers(walk: &WalkRow, offset: i32) -> (Option<i64>, Option<i64>) {
    match walk.reason.as_str() {
        "failed" | "read_past" => (walk.a.map(|a| day_of(a, offset) as i64), walk.b),
        _ => (walk.a, walk.b),
    }
}

fn cell(source: &KnownSource, state: CellState, reason: &str, a: Option<i64>, b: Option<i64>) -> SourceCell {
    SourceCell { k: source.source_key.clone(), g: "reachable".into(), s: Some(state.as_str().into()), r: reason.into(), a, b, v: source.via_group }
}

/// One source's cell for an event (decision cell-rule, first match of seven).
pub fn source_cell(window: &EventWindow, source: &KnownSource) -> SourceCell {
    use CellState::*;
    if source.out_of_reach {
        return SourceCell { k: source.source_key.clone(), g: "out_of_reach".into(), s: None, r: "out_of_reach".into(), a: None, b: None, v: source.via_group };
    }
    let offset = window.offset_min;
    let Some(last) = &source.last else { return cell(source, Open, "not_measured", None, None) };
    if last.reason == "subscription_gone" {
        return cell(source, Open, "subscription_gone", None, None);
    }
    let Some(clean) = source.clean.as_ref().filter(|c| c.qualifies && c.success_ms.is_some()) else {
        let (a, b) = numbers(last, offset);
        return cell(source, Open, &last.reason, a, b);
    };
    let read_day = day_of(clean.success_ms.unwrap_or(0), offset);
    if read_day <= window.last_day {
        if last.qualifies && last.success_ms == clean.success_ms {
            let b = (read_day >= window.first_day).then_some(window.last_day as i64);
            return cell(source, Open, "not_read_since", Some(read_day as i64), b);
        }
        let (a, b) = numbers(last, offset);
        return cell(source, Open, &last.reason, a, b);
    }
    if let (true, Some(oldest)) = (clean.start_proven, clean.oldest_ms) {
        let start = day_of(oldest, offset);
        if start > window.last_day {
            return cell(source, StartsAfter, "starts_later", Some(start as i64), None);
        }
    }
    if clean.over {
        let total = (clean.missing_dated + clean.missing_undated) as i64;
        return cell(source, Open, "not_downloaded", Some(total), Some(clean.missing_undated as i64));
    }
    let facts = clean.facts();
    let dated = facts.missing_dated_ms.iter().map(|t| day_of(*t, offset)).filter(|d| (window.first_day..=window.last_day).contains(d)).count() as i64;
    let undated = facts.missing_undated_seen_ms.iter().filter(|t| day_of(**t, offset) >= window.first_day).count() as i64 + clean.missing_unseen as i64;
    if dated + undated > 0 {
        return cell(source, Open, "not_downloaded", Some(dated + undated), Some(undated));
    }
    if last.reason == "failed" {
        let failed = last.error_ms.map(|e| day_of(e, offset) as i64);
        return cell(source, Covered, "read_past_then_failed", Some(read_day as i64), failed);
    }
    cell(source, Covered, "read_past", Some(read_day as i64), Some(clean.undated as i64))
}

/// The event's cell: each source's cell, then the colour rule (no fetchable link in this packet);
/// as_of_day is the Seoul day of the oldest look at a reachable source.
pub fn event_cell(window: &EventWindow, has_subject: bool, sources: &[KnownSource], now_ms: i64) -> CellRow {
    let mut cells: Vec<SourceCell> = sources.iter().map(|s| source_cell(window, s)).collect();
    cells.sort_by(|a, b| (a.g != "reachable", &a.k).cmp(&(b.g != "reachable", &b.k)));
    let reachable: Vec<Reachable> = cells
        .iter()
        .filter(|c| c.g == "reachable")
        .map(|c| {
            let state = c.s.as_deref().and_then(CellState::parse).unwrap_or(CellState::Open);
            let start_day = (state == CellState::StartsAfter).then(|| c.a.map(|a| a as u32)).flatten();
            Reachable { state, reason: known_reason(&c.r).unwrap_or("not_measured"), a: c.a, b: c.b, start_day }
        })
        .collect();
    let oor = (cells.len() - reachable.len()) as u32;
    let colour = first_match(has_subject, &reachable, oor, false);
    let as_of = sources.iter().filter(|s| !s.out_of_reach).filter_map(|s| s.last.as_ref().map(|l| l.measured_at_ms)).filter(|t| *t > 0).min();
    cells.truncate(MAX_SOURCES_PER_EVENT);
    let mut row = CellRow {
        event_id: window.event_id.clone(),
        ev_rev: window.ev_rev,
        colour: colour.colour.as_str().into(),
        label: colour.label.as_str().into(),
        reason: colour.reason.into(),
        n: colour.n,
        m: colour.m,
        oor: colour.out_of_reach,
        reach: colour.reachable,
        since_day: colour.since_day,
        a: colour.a,
        b: colour.b,
        as_of_day: as_of.map(|t| day_of(t, default_offset())),
        cells_json: serde_json::to_string(&cells).unwrap_or_else(|_| "[]".into()),
        measured_at_ms: now_ms,
        rule: RULE_VERSION,
        hash: String::new(),
        rev: 0,
    };
    row.hash = row.content_hash();
    row
}
