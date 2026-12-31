use calendar_kit::logic::Day;
use std::collections::{BTreeMap, BTreeSet};
use serde_json::{json, Value};
use voxvulgi_calendar::{reads::{day_text, time_text, timeline_events, TimelineEvent}, rows::EventSubjectRow};
use voxvulgi_kernel::{SbError, StorePort, store_ext::read_at};
use voxvulgi_subjects::{reads, subject_id_input};

const LINKS: &str = "SELECT event_id, sort_day, subject_id FROM sb_event_subject WHERE subject_id IN $ids AND linked = true AND state = 'active';";
const LEADS: &str = "SELECT branch, event_id, market, locale, site_key, query, page, next_action, state FROM sb_branch WHERE subject_id = $subject AND (event_id IN $events OR event_id IS NONE OR event_id IS NULL);";

fn civil_day(precision: &str, first: u32, last: u32) -> Option<Day> {
    if !matches!(precision, "date" | "minute" | "second") || first != last
        || !voxvulgi_kernel::when::is_real_day(first) {
        return None;
    }
    Day::new((first / 10000) as i32, (first / 100 % 100) as u8, (first % 100) as u8)
}

pub(crate) fn scope_ids(port: &dyn StorePort, subject: &str) -> Result<Vec<String>, SbError> {
    if !reads::subject_row(port,subject)?.is_some_and(|s| s.is_active()) {
        return Err(SbError::invalid_input("Choose an active subject."));
    }
    let mut ids = vec![subject.to_owned()];
    for group in reads::groups_of(port,subject)? {
        if reads::subject_row(port,&group.group_id)?.is_some_and(|s| s.is_active()) {
            ids.push(group.group_id);
        }
    }
    Ok(ids)
}

pub(crate) fn summary(row: &TimelineEvent, group_only: bool, now: i64) -> Value {
    let e = &row.event;
    let state = if e.is_future(now) { "planned" } else { e.effective_timeline_state().unwrap_or(&e.confirm_state) };
    let time = time_text(e);
    json!({"event_id":e.event_id,"name":e.name,"day_text":day_text(e),"kind":e.kind,"career_phase":e.career_phase,"source_count":row.source_count,
        "precision":e.precision,"zone":e.zone,"time_text":(!time.is_empty()).then_some(time.trim()),"media_count":row.media_count,
        "civil_day":civil_day(&e.precision,e.earliest_day,e.latest_day).map(|d| d.to_string()),
        "timeline_state":state,"evidence_url":e.evidence_url,"published_on":e.published_on,"group_only":group_only})
}

pub fn resolve(port: &dyn StorePort, input: &Value, now: i64) -> Result<Value, SbError> {
    let subject = subject_id_input(input,"subject_id")?;
    let ids = scope_ids(port, &subject)?;
    let limit = input.get("limit").unwrap_or(&json!(25)).as_u64().filter(|n| (1..=50).contains(n))
        .ok_or_else(|| SbError::invalid_input("Use a limit of 1 to 50."))? as usize;
    let cursor = if input["cursor"].is_null() { "" } else {
        input["cursor"].as_str().filter(|s| s.len() == 73 && s.as_bytes()[8] == b':' && s[..8].bytes().all(|b| b.is_ascii_digit()) && s[9..].bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| SbError::invalid_input("Use the previous next_cursor."))?
    };
    let mut dates = BTreeMap::new();
    for link in read_at::<Vec<EventSubjectRow>>(port, LINKS, json!({"ids":ids}),0)? {
        let key = format!("{:08}:{}",link.sort_day,link.event_id);
        if key.as_str() > cursor {
            let (_,direct) = dates.entry(key).or_insert((link.event_id,false));
            *direct |= link.subject_id == subject;
        }
    }
    // Page actual events, not links. A stale link must not hide a later event or lead.
    let mut pending = dates.into_iter();
    let mut events = Vec::new();
    while events.len() <= limit {
        let chunk: Vec<_> = pending.by_ref().take(limit + 1 - events.len()).collect();
        if chunk.is_empty() { break; }
        let keys: Vec<_> = chunk.iter().map(|(_, (id, _))| id.clone()).collect();
        let mut details = timeline_events(port, &keys)?;
        for (key, (id, direct)) in chunk {
            if let Some(row) = details.remove(&id) {
                events.push((key, direct, row));
            }
        }
    }
    let keys: Vec<_> = events.iter().take(limit).map(|(_, _, row)| &row.event.event_id).collect();
    let mut video_evidence = BTreeMap::<String, Vec<Value>>::new();
    for evidence in crate::video_evidence::linked(port, &subject, &keys)? {
        if let Some(event_id) = evidence["event_id"].as_str() {
            video_evidence.entry(event_id.to_owned()).or_default().push(evidence);
        }
    }
    let mut leads = BTreeMap::<String,Vec<Value>>::new();
    let mut rows = BTreeMap::new();
    for lead in read_at::<Vec<Value>>(port,LEADS,json!({"subject":subject,"events":keys}),0)? {
        if !lead["state"].is_null() || lead["query"].is_null() { continue; }
        if let Some(id) = lead["event_id"].as_str() {
            leads.entry(id.to_owned()).or_default().push(lead);
        } else {
            use sha2::{Digest,Sha256};
            let key = format!("99999999:{:x}",Sha256::digest(lead["branch"].to_string()));
            if key.as_str() > cursor {
                rows.insert(key,json!({"event_id":null,"branch":lead["branch"],"day_text":null,"civil_day":null,"kind":"lead","name":lead["query"],
                    "precision":null,"zone":null,"time_text":null,"media_count":null,"source_count":null,
                    "timeline_state":"undated","career_phase":null,"published_on":null,"evidence_url":lead["page"],
                    "group_only":false,"markets":[lead["market"]],"next_action":lead["next_action"]}));
            }
        }
    }
    let video_cursor = cursor.strip_prefix("99999999:").unwrap_or("");
    for evidence in crate::video_evidence::unresolved(port, &subject, video_cursor, limit + 1)? {
        let Some(id) = evidence["evidence_id"].as_str() else { continue };
        let key = format!("99999999:{id}");
        let title = evidence["video_title"].as_str()
            .filter(|text| !text.trim().is_empty())
            .unwrap_or_else(|| evidence["video_id"].as_str().unwrap_or_default());
        rows.insert(key, json!({
            "event_id": null, "day_text": null, "civil_day": null, "kind": "video", "name": title,
            "precision": null, "zone": null, "time_text": null, "media_count": null, "source_count": null,
            "timeline_state": "undated", "career_phase": null, "published_on": evidence["published_on"],
            "evidence_url": evidence["evidence_url"], "group_only": false, "markets": [],
            "next_action": evidence["next_action"], "video_evidence": [evidence]
        }));
    }
    for (key, direct, row) in events.iter().take(limit) {
        let e = &row.event;
        let id = &e.event_id;
        let mut branches = leads.remove(id).unwrap_or_default();
        branches.sort_by(|a,b| a["branch"].as_str().cmp(&b["branch"].as_str()));
        let markets: BTreeSet<_> = branches.iter().filter_map(|b| b["market"].as_str()).collect();

        let action = if !direct { "Verify member participation".to_owned() }
            else if !e.can_confirm_placement(now) { "Verify the occurrence and date before filing".to_owned() }
            else if let Some(b) = branches.first() {
                format!("{} · {} · {}", b["market"].as_str().unwrap_or_default(), b["site_key"].as_str().unwrap_or_default(), b["next_action"].as_str().unwrap_or_default())
            } else { "Check dig-report for reopened branches and missing markets".to_owned() };
        let mut answer = summary(row, !direct, now);
        answer["markets"] = json!(markets);
        answer["next_action"] = json!(action);
        answer["next_branch"] = json!(branches.first().map(|b| &b["branch"]));
        if let Some(evidence) = video_evidence.remove(id) {
            answer["video_evidence"] = json!(evidence);
        }
        rows.insert(key.clone(),answer);
    }
    let more = events.len() > limit || rows.len() > limit;
    let next = rows.keys().nth(limit-1).filter(|_| more);
    Ok(json!({"rows":rows.values().take(limit).collect::<Vec<_>>(),"next_cursor":next}))
}

#[test]
fn wp0382_timeline_only_maps_exact_civil_days() {
    for precision in ["date", "minute", "second"] {
        assert_eq!(civil_day(precision, 20240229, 20240229).unwrap().to_string(), "2024-02-29");
    }
    for precision in ["year", "month", "approximate", "range", "not-published"] {
        assert_eq!(civil_day(precision, 20240101, 20240101), None);
    }
    assert_eq!(civil_day("date", 20240228, 20240229), None);
    assert_eq!(civil_day("date", 20230229, 20230229), None);
}
