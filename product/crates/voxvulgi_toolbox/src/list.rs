//! The two reads (VV-0373-POLICY-002): `sourcebook.sources.list` and `sourcebook.sites.list`.
//! Every statement is a SELECT; lists are sorted in a fixed order and paged by a cursor that
//! belongs to its request.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Instant;

use serde::Deserialize;
use serde_json::{json, Value};
use voxvulgi_kernel::store_ext::{decode, read_at};
use voxvulgi_kernel::{SbError, StorePort};
use voxvulgi_subjects::profile::site_key_of;
use voxvulgi_subjects::reads::{self, all_subjects_sql, LINKED_LINKS_SQL, LISTING_LINKS_SQL};
use voxvulgi_subjects::rows::{stored_key, SOURCE_COLS};
use voxvulgi_subjects::{SourceLinkRow, SourceRow, SubjectKind, SubjectRow};

use crate::{next_cursor, no_subject, page_of, site_record_key, subject_id_of};

/// Every source row.
pub fn all_sources_sql() -> String {
    format!("SELECT {SOURCE_COLS} FROM sb_source WHERE source_key != NONE;")
}
/// Every site row.
pub const ALL_SITES_SQL: &str = "SELECT site_key, rev, findings_json, state, first_visit_ms, last_visit_ms, pages, pictures_new, pictures_known, added_by FROM sb_site WHERE site_key != NONE;";
/// The host gate's rows of sites (`sb_host`, read only): the wait. A host stored typed before
/// WP-0372 reads as its text.
pub const READ_HOSTS_SQL: &str = "SELECT <string>host AS host, wait_until_ms, gap_ms, first_wait_ms, set_by, set_at_ms, slow_level, pace_seq FROM $keys.map(|$k| type::record('sb_host', $k)) WHERE host != NONE;";
pub const READ_NOTICES_SQL: &str = "SELECT site_key, at_ms, module, kind, subject, sentence, level, until_ms, seen, pace_seq, effective_page_gap_ms, effective_picture_gap_ms FROM $keys.map(|$k| type::record('sb_notice', $k)) WHERE site_key != NONE;";

fn at<T: serde::de::DeserializeOwned>(results: &mut [Value], index: usize) -> Result<T, SbError> {
    let value = results.get_mut(index).map(Value::take).ok_or_else(|| decode("a statement result is missing"))?;
    serde_json::from_value(value).map_err(|e| decode(&e.to_string()))
}

struct Entry {
    source: SourceRow,
    through_group: Option<String>,
    link: Option<SourceLinkRow>,
}

/// `sourcebook.sources.list {subject_id?, cursor?, limit?}`. With a subject: the sources linked to
/// it (the operator's links and the listings of `sourcebook.source.add`, `listing` says which),
/// then those linked to the active groups a person is a member of (`through_group`: the group
/// with the lowest id when two link the same source), each by service, label and key. Without:
/// every source by service, label and key.
pub fn sources_list(port: &dyn StorePort, input: &Value) -> Result<Value, SbError> {
    let started = Instant::now();
    let (offset, limit, hash) = page_of(input, "sources")?;
    let subject = match input.get("subject_id").filter(|s| !s.is_null()) {
        None => None,
        Some(_) => Some(subject_id_of(input, "subject_id")?),
    };
    let mut results = port.read(&format!("{}\n{LINKED_LINKS_SQL}\n{LISTING_LINKS_SQL}", all_subjects_sql()), json!({}))?;
    let subjects: HashMap<String, SubjectRow> = at::<Vec<SubjectRow>>(&mut results, 0)?.into_iter().map(|s| (s.subject_id.to_ascii_lowercase(), s)).collect();
    let mut linked_to: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for index in [1, 2] {
        for (subject_id, key) in at::<Vec<(String, String)>>(&mut results, index)? {
            linked_to.entry(stored_key(&key)).or_default().insert(subject_id.to_ascii_lowercase());
        }
    }
    let mut entries: Vec<Entry> = match &subject {
        None => read_at::<Vec<SourceRow>>(port, &all_sources_sql(), json!({}), 0)?.into_iter().map(|source| Entry { source, through_group: None, link: None }).collect(),
        Some(id) => {
            let row = subjects.get(id).ok_or_else(no_subject)?;
            let mut picked: BTreeMap<String, (Option<String>, SourceLinkRow)> =
                reads::links_of(port, id)?.into_iter().filter(|l| l.linked).map(|l| (l.source_key.clone(), (None, l))).collect();
            if row.kind == SubjectKind::Person {
                let groups: BTreeSet<String> = reads::groups_of(port, id)?.into_iter().map(|m| m.group_id.to_ascii_lowercase()).collect();
                for group in groups {
                    if !subjects.get(&group).is_some_and(SubjectRow::is_active) {
                        continue;
                    }
                    for link in reads::links_of(port, &group)?.into_iter().filter(|l| l.linked) {
                        picked.entry(link.source_key.clone()).or_insert((Some(group.clone()), link));
                    }
                }
            }
            let keys: Vec<String> = picked.keys().cloned().collect();
            reads::sources(port, &keys)?.into_iter()
                .filter_map(|source| picked.remove(&source.source_key).map(|(through_group, link)| Entry { source, through_group, link: Some(link) }))
                .collect()
        }
    };
    let order = |e: &Entry| (e.through_group.is_some(), e.source.service.clone(), e.source.label.to_lowercase(), e.source.source_key.clone());
    entries.sort_by_key(order);
    let total = entries.len();
    let page: Vec<Entry> = entries.into_iter().skip(offset).take(limit).collect();
    let keys: Vec<String> = page.iter().map(|e| e.source.source_key.clone()).collect();
    let walks = if keys.is_empty() { BTreeMap::new() } else { voxvulgi_walks::walk_rows(port, &keys)? };
    let rows: Vec<Value> = page.iter().map(|e| {
        let s = &e.source;
        let mut names: Vec<(String, &String, &SubjectRow)> = linked_to.get(&s.source_key).into_iter().flatten()
            .filter_map(|id| subjects.get(id).filter(|r| r.is_active()).map(|r| (r.name.to_lowercase(), id, r))).collect();
        names.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
        let (last, clean) = walks.get(&s.source_key).map_or((None, None), |(last, clean)| (last.as_ref(), clean.as_ref()));
        // with a subject: who added the source to this subject (the link's facts), else who added the source
        let link = e.link.as_ref();
        let facts = link.and_then(SourceLinkRow::added);
        let via = facts.as_ref().filter(|a| a.listing && !a.via.is_empty()).map_or(s.via.clone(), |a| a.via.clone());
        let mut row = json!({
            "source_key": s.source_key, "service": s.service, "link": s.profile_link, "label": s.label, "state": s.state, "via": via,
            "added_by": facts.as_ref().map(|a| a.added_by.clone()).or_else(|| s.added_by.clone()),
            "added_at_ms": facts.as_ref().map(|a| a.added_at_ms).or(s.added_at_ms),
            "added_verified": facts.as_ref().map(|a| a.added_verified).or(s.added_verified),
            "subjects": names.into_iter().map(|(_, id, r)| json!({"subject_id": id, "name": r.name})).collect::<Vec<_>>(),
            "through_group": e.through_group, "site_key": site_key_of(&s.service, &s.profile_link),
            "read": voxvulgi_walks::agent::read_of(s, last, clean),
        });
        if subject.is_some() {
            row["note"] = json!(link.and_then(|l| l.note.clone()));
            row["listing"] = json!(link.is_some_and(SourceLinkRow::is_listing));
        }
        row
    }).collect();
    Ok(json!({"rows": rows, "next_cursor": next_cursor("sources", offset + page.len(), total, &hash), "elapsed_ms": started.elapsed().as_millis() as u64}))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SiteRow {
    rev: Option<u64>,
    findings_json: Option<String>,
    site_key: String,
    state: Option<String>,
    first_visit_ms: Option<i64>,
    last_visit_ms: Option<i64>,
    pages: Option<u64>,
    pictures_new: Option<u64>,
    pictures_known: Option<u64>,
    added_by: Option<String>,
}

pub(crate) fn site_filter(input: &Value) -> Result<Option<&str>, SbError> {
    let Some(value) = input.get("site_key").filter(|v| !v.is_null()) else { return Ok(None) };
    value.as_str().filter(|s| !s.trim().is_empty()).map(Some)
        .ok_or_else(|| SbError::invalid_input("Send site_key as shown in sites.list."))
}

/// `sourcebook.sites.list {site_key?, cursor?, limit?}`: every site with a row, and every site of a `site` or
/// `page` source that has none yet (as `not_tried`, so the list can be rebuilt from the sources),
/// by site key. `wait_until_ms` is the host gate's wait when it lies ahead of `now_ms`.
pub fn sites_list(port: &dyn StorePort, input: &Value, now_ms: i64) -> Result<Value, SbError> {
    let started = Instant::now();
    let (offset, limit, hash) = page_of(input, "sites")?;
    let filter = site_filter(input)?;
    let mut results = port.read(&format!("{ALL_SITES_SQL}\n{}", all_sources_sql()), json!({}))?;
    let mut sites: BTreeMap<String, SiteRow> = at::<Vec<SiteRow>>(&mut results, 0)?.into_iter().map(|s| (s.site_key.clone(), s)).collect();
    let mut sources: Vec<SourceRow> = at(&mut results, 1)?;
    sources.sort_by_key(|s| (s.added_at_ms.unwrap_or(i64::MAX), s.source_key.clone()));
    let mut counts: BTreeMap<String, u64> = BTreeMap::new();
    for source in &sources {
        let Some(site) = site_key_of(&source.service, &source.profile_link) else { continue };
        *counts.entry(site.clone()).or_default() += 1;
        if matches!(source.service.as_str(), "site" | "page") {
            sites.entry(site.clone()).or_insert_with(|| SiteRow { site_key: site, added_by: source.added_by.clone(), ..SiteRow::default() });
        }
    }
    use voxvulgi_subjects::site::HINTS;
    if input["include_hints"].as_bool().unwrap_or(filter.is_some()) {
        for &(name, _) in HINTS {
            sites.entry(name.into()).or_insert_with(|| SiteRow { site_key:name.into(), ..SiteRow::default() });
        }
    }
    if let Some(key) = filter {
        sites.retain(|name, _| name == key);
    }
    let total = sites.len();
    let page: Vec<SiteRow> = sites.into_values().skip(offset).take(limit).collect();
    let mut hosts = HashMap::new();
    let mut notices = HashMap::new();
    if !page.is_empty() {
        let keys: Vec<String> = page.iter().map(|s| site_record_key(&s.site_key)).collect();
        let mut notice_keys = Vec::new();
        for host in read_at::<Vec<Value>>(port, READ_HOSTS_SQL, json!({ "keys": keys }), 0)? {
            let key = host["host"].as_str().ok_or_else(|| SbError::invalid_input("Missing site name in pacing record."))?;
            if let Some(seq) = host["pace_seq"].as_u64().filter(|seq| *seq > 0) {
                notice_keys.push(format!("{}_{seq}", site_record_key(key)));
            }
            hosts.insert(key.to_owned(), host);
        }
        if !notice_keys.is_empty() {
            for notice in read_at::<Vec<Value>>(port, READ_NOTICES_SQL, json!({"keys": notice_keys}), 0)? {
                if let Some(key) = notice["site_key"].as_str() {
                    notices.insert(key.to_owned(), notice);
                }
            }
        }
    }
    let rows = page.iter().map(|s| {
        let host = hosts.get(&s.site_key).unwrap_or(&Value::Null);
        let wait = host["wait_until_ms"].as_i64().filter(|until| *until > now_ms);
        // `waiting` and `refused` are shown only while the host gate's wait for the site lies ahead; after it the
        // site is `ok` when it has pages, else `not_tried`. The stored state is not rewritten by a list.
        let state = match (s.state.as_deref().unwrap_or("not_tried"), wait) {
            ("waiting" | "refused", None) => if s.pages.unwrap_or(0) > 0 { "ok" } else { "not_tried" },
            (stored, _) => stored,
        };
        let mut row = json!({
            "site_key": s.site_key, "state": state, "wait_until_ms": wait,
            "first_visit_ms": s.first_visit_ms, "last_visit_ms": s.last_visit_ms, "pages": s.pages.unwrap_or(0), "pictures_new": s.pictures_new.unwrap_or(0),
            "pictures_known": s.pictures_known.unwrap_or(0), "added_by": s.added_by, "sources": counts.get(&s.site_key).copied().unwrap_or(0),
        });
        row["revision"] = json!(s.rev.unwrap_or(0));
        row["findings"] = findings(s.findings_json.as_deref())?.into();
        row["historical_hint"] = json!(HINTS.iter().find(|(name,_)| *name == s.site_key).map(|(_,hint)| hint));
        if !host["set_by"].is_null() || host["pace_seq"].as_u64().unwrap_or(0) > 0 {
            row["pace"] = json!({
                "page_gap_ms": host["gap_ms"]["page"], "picture_gap_ms": host["gap_ms"]["picture"],
                "slow_down_ms": host["first_wait_ms"]["slow_down"], "blocked_ms": host["first_wait_ms"]["blocked"],
                "set_by": host["set_by"], "set_at_ms": host["set_at_ms"],
                "slow_level": host["slow_level"], "pace_seq": host["pace_seq"],
            });
        }
        if let Some(notice) = notices.remove(&s.site_key) {
            row["latest_notice"] = notice;
        }
        Ok(row)
    }).collect::<Result<Vec<_>,SbError>>()?;
    Ok(json!({"rows": rows, "next_cursor": next_cursor("sites", offset + page.len(), total, &hash), "elapsed_ms": started.elapsed().as_millis() as u64}))
}

pub(crate) fn findings(raw: Option<&str>) -> Result<Vec<Value>,SbError> {
    serde_json::from_str(raw.unwrap_or("[]")).map_err(|e| decode(&e.to_string()))
}
