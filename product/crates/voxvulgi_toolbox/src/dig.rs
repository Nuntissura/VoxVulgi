use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};
use voxvulgi_kernel::{ErrorCode, SbError, StorePort, domains::{provider_sentence, refused_domain}, store_ext::read_at, text::text_leaves};
use voxvulgi_subjects::{profile::{site_key, site_key_of}, reads};
use crate::{BRANCH_CLOSE, BRANCH_SAVE, DIG_OPEN, add::TOOLBOX_COMMIT_SQL, budget::Caller, next_cursor, page_of, site_record_key, subject_id_of};
use crate::{TASK_ANSWER, TASK_NEXT};

pub(crate) const ACCEPTED: &str = "SELECT VALUE book_key FROM sb_picture_review WHERE job_id = $job AND decision = 'accepted';";
pub(crate) const PLACED: &str = "SELECT VALUE item_id FROM sb_placement WHERE event_id = $event AND item_id IN $ids AND state = 'confirmed';";
pub(crate) const ACTIVE: &str = "SELECT VALUE item_id FROM $keys.map(|$k| type::record('sb_book_item', $k)) WHERE in_book = true;";
pub(crate) const BRANCHES: &str = "SELECT * OMIT id FROM sb_branch WHERE job_id = $job;";
pub(crate) const VISITS: &str = "SELECT visit_id, branch, at_ms, operator_hand_in, kind, site_key, page_key, actor, verified, outcome, pictures_seen, pictures_new, pictures_known, run_id FROM sb_visit WHERE subject_id = $subject AND event_id = $event;";
pub(crate) const ONE: &str = "SELECT * OMIT id FROM type::record('sb_branch', $key);";
pub(crate) const WAIT: &str = "SELECT wait_until_ms, wait_status, wait_class FROM type::record('sb_host', $key);";

fn required<'a>(input: &'a Value, key: &str) -> Result<&'a str, SbError> {
    input[key].as_str().filter(|s| !s.trim().is_empty() && s.len() <= 4096)
        .ok_or_else(|| SbError::invalid_input(format!("Send non-empty {key} (at most 4096 bytes).")))
}

struct Job {
    subject: String,
    event: Option<String>,
    id: String,
}

impl Job {
    fn new(port: &dyn StorePort, input: &Value) -> Result<Self, SbError> {
        let subject = subject_id_of(input, "subject_id")?;
        let event = if input["event_id"].is_null() { None } else {
            let id = required(input, "event_id")?;
            if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')) {
                return Err(SbError::invalid_input("Send the event's 64-character lowercase hex id."));
            }
            Some(id.to_owned())
        };
        voxvulgi_pages::page::filed_for(port, Some(&subject), event.as_deref())?;
        let id = site_record_key(&json!([subject, event]).to_string());
        Ok(Self { subject, event, id })
    }

    fn key(&self, branch: &str) -> String {
        site_record_key(&format!("{}:{branch}", self.id))
    }

    fn sources(&self, port: &dyn StorePort) -> Result<BTreeMap<String, Value>, SbError> {
        let mut keys = BTreeSet::new();
        let mut subjects = vec![self.subject.clone()];
        for group in reads::groups_of(port, &self.subject)? {
            if reads::subject_row(port, &group.group_id)?.is_some_and(|s| s.is_active()) {
                subjects.push(group.group_id);
            }
        }
        for subject in subjects {
            keys.extend(reads::links_of(port, &subject)?.into_iter().filter(|l| l.linked).map(|l| l.source_key));
        }
        let mut rows = BTreeMap::new();
        for src in reads::sources(port, &keys.into_iter().collect::<Vec<_>>())? {
            let site = site_key_of(&src.service, &src.profile_link);
            rows.insert(src.source_key.clone(), json!({"source_key":src.source_key, "site_key":site, "link":src.profile_link}));
            if let Some(key) = site {
                rows.insert(key.clone(), json!({"site_key":key}));
            }
        }
        Ok(rows)
    }

    fn write(&self, port: &dyn StorePort, branch: &str, rev: u64, caller: &Caller, now: i64, data: Value) -> Result<Value, SbError> {
        let mut fields = json!({"actor":caller.added_by, "job_id":self.id, "subject_id":self.subject, "event_id":self.event, "rev":rev+1,
            "updated_at_ms":now, "verified":caller.verified});
        let mut text = text_leaves(&data);
        text["branch"] = voxvulgi_kernel::text::text(branch);
        voxvulgi_kernel::text::split_text(&mut fields, &mut text);
        let rows = json!([{"table":"sb_branch","key":self.key(branch),"expected_rev":rev,"fields":fields,"text":text}]);
        let result = port.commit(TOOLBOX_COMMIT_SQL, json!({"rows":rows}))?;
        if result.last() != Some(&json!([rev])) { return Err(conflict()); }
        Ok(json!({"job_id":self.id, "branch":branch, "revision":rev+1}))
    }
}

fn conflict() -> SbError {
    SbError::new(ErrorCode::RevConflict, "The branch changed. Read dig.report and use its revision.")
}

pub fn validate_branch(port: &dyn StorePort, input: &Value, page_url: Option<&str>) -> Result<(), SbError> {
    if input.get("branch").is_none() { return Ok(()); }
    let branch = required(input, "branch")?;
    let job = Job::new(port, input)?;
    let saved = read_at::<Vec<Value>>(port, ONE, json!({"key":job.key(branch)}), 0)?;
    let row = match saved.into_iter().next() {
        Some(row) => row,
        None => job.sources(port)?.remove(branch).ok_or_else(|| SbError::new(ErrorCode::NotFound, "Save this branch for the subject and event first."))?,
    };
    if let Some(url) = page_url {
        if row["site_key"].as_str().is_none() || site_key(url.trim()).as_deref() != row["site_key"].as_str() {
            return Err(SbError::invalid_input("The page belongs to a different site. Save a separate branch for that site."));
        }
    }
    Ok(())
}

fn save(port: &dyn StorePort, job: &Job, input: &Value, caller: &Caller, now: i64) -> Result<Value, SbError> {
    let mut data = json!({});
    for key in ["market","locale","query","alias","criterion","site_key","next_action"] {
        data[key] = json!(required(input, key)?);
    }
    for key in ["account","source_key","page","continuation","evidence","status"] {
        data[key] = if input[key].is_null() { Value::Null } else { json!(required(input, key)?) };
    }
    let site = required(input, "site_key")?;
    if !["https", "http"].iter().any(|scheme| site_key(&format!("{scheme}://{site}/")).as_deref() == Some(site)) {
        return Err(SbError::invalid_input("Send a lowercase site key without a path."));
    }
    let host = site.split(':').next().unwrap_or_default();
    if let Some(pointer) = refused_domain(host) { return Err(SbError::invalid_input(provider_sentence(host, pointer))); }
    if data["page"].as_str().is_some_and(|url| site_key(url).as_deref() != Some(site)) {
        return Err(SbError::invalid_input("The page does not match site_key."));
    }
    if let Some(source) = data["source_key"].as_str() {
        let sources = job.sources(port)?;
        if !sources.get(source).is_some_and(|r| r["source_key"] == source && (r["site_key"].is_null() || r["site_key"] == site)) {
            return Err(SbError::invalid_input("Use a source of this subject and site."));
        }
    }
    if data["status"].is_null() { data["status"] = json!("unsearched"); }
    match data["status"].as_str() {
        Some("unsearched" | "open") => {}
        Some("provider_unavailable") => { required(input, "evidence")?; }
        Some("budget_stop") => { required(input, "continuation")?; }
        _ => return Err(SbError::invalid_input("Use unsearched, open, provider_unavailable or budget_stop.")),
    }
    let identity = json!([job.id,data["market"],data["locale"],data["query"],data["alias"],data["criterion"],site,data["source_key"],data["account"]]);
    let branch = site_record_key(&identity.to_string());
    let saved = read_at::<Vec<Value>>(port, ONE, json!({"key":job.key(&branch)}), 0)?.pop().unwrap_or(Value::Null);
    if claimed(&saved, now) { return Err(conflict()); }
    let rev = saved["rev"].as_u64().unwrap_or(0);
    if rev > 0 && data.as_object().unwrap().iter().all(|(k,v)| saved[k] == *v) && saved["state"].is_null() {
        return Ok(json!({"job_id":job.id,"branch":branch,"revision":rev}));
    }
    if input.get("revision").map_or(Some(0), Value::as_u64) != Some(rev) { return Err(conflict()); }
    data["state"] = Value::Null;
    data["note"] = Value::Null;
    data["closed_by"] = Value::Null;
    job.write(port, &branch, rev, caller, now, data)
}

#[derive(Default)]
struct Entry {
    row: Value,
    visits: Vec<Value>,
}

impl Entry {
    fn summarize(&mut self, branch: &str) {
        self.visits.sort_by(|a,b| a["at_ms"].as_i64().cmp(&b["at_ms"].as_i64()).then_with(|| a["visit_id"].as_str().cmp(&b["visit_id"].as_str())));
        let sum = |field: &str| self.visits.iter().filter_map(|v| v[field].as_u64()).sum::<u64>();
        let pages: BTreeSet<_> = self.visits.iter().filter(|v| v["kind"] == "page" && v["outcome"] == "ok").filter_map(|v| v["page_key"].as_str()).collect();
        let row = &mut self.row;
        row["branch"] = json!(branch);
        row["revision"] = json!(row["rev"].as_u64().unwrap_or(0));
        row["calls"] = json!(self.visits.len());
        row["pages"] = json!(pages.len());
        row["pictures_seen"] = json!(sum("pictures_seen"));
        row["pictures_new"] = json!(sum("pictures_new"));
        row["pictures_known"] = json!(sum("pictures_known"));
        if let Some(last) = self.visits.last() {
            row["last_outcome"] = last["outcome"].clone();
            row["last_visit"] = last.clone();
            if row["site_key"].is_null() { row["site_key"] = last["site_key"].clone(); }
        }
        // A later capture invalidates an end state, including one written concurrently with the capture.
        if !row["state"].is_null() && row["closed_new"] != row["pictures_new"] {
            row["state"] = Value::Null;
            row["status"] = json!("open");
        }
        if row["status"].is_null() || row["status"] == "unsearched" {
            row["status"] = json!(if self.visits.is_empty() { "unsearched" } else { "open" });
        }
    }

    fn check(&self, port: &dyn StorePort, state: &str, now: i64) -> Result<(), SbError> {
        let row = &self.row;
        if !row["continuation"].is_null() && state != "blocked" {
            return Err(SbError::invalid_input("Follow the remaining continuation before closing this branch."));
        }
        let tail = self.visits.iter().rev().take(3);
        match state {
            "nothing_new" | "duplicate_saturated" => {
                if row["pages"].as_u64().unwrap_or(0) < 2 {
                    return Err(SbError::invalid_input("Read at least two distinct pages successfully before claiming saturation."));
                }
                if self.visits.len() < 3 { return Err(SbError::invalid_input("Record at least three visits before claiming saturation.")); }
                if tail.clone().any(|v| v["pictures_new"] != 0) { return Err(SbError::invalid_input("A new picture arrived in the last three visits.")); }
                if tail.clone().any(|v| match (v["kind"].as_str(), v["outcome"].as_str()) {
                    (Some("page"), Some("ok")) => v["pictures_seen"] != 0 && v["pictures_known"] != v["pictures_seen"],
                    (Some("picture"), Some("known")) => false,
                    _ => true,
                }) {
                    return Err(SbError::invalid_input("Resolve the failed reads or outstanding candidates in the last three visits first."));
                }
                if state == "duplicate_saturated" && !tail.clone().any(|v| v["pictures_known"].as_u64().unwrap_or(0) > 0) {
                    return Err(SbError::invalid_input("No known picture was recorded."));
                }
            }
            "blocked" => {
                let site = required(row, "site_key")?;
                let wait = read_at::<Vec<Value>>(port, WAIT, json!({"key":site_record_key(site)}), 0)?.pop();
                if !wait.is_some_and(|w| w["wait_until_ms"].as_i64().is_some_and(|at| at > now) && (matches!(w["wait_status"].as_u64(), Some(403|429|503)) || w["wait_class"] == "blocked")) ||
                    !self.visits.iter().any(|v| v["site_key"] == site && matches!(v["outcome"].as_str(), Some("blocked"|"rate_limited"))) {
                    return Err(SbError::invalid_input("No matching visit and current gate refusal. Record missing access as provider_unavailable."));
                }
            }
            "yielded" if row["pictures_new"] == 0 => return Err(SbError::invalid_input("No new picture has been recorded.")),
            "wrong_or_noisy" | "thumbnails_only" if row["pages"] == 0 => return Err(SbError::invalid_input("Read a page before reviewing its candidates.")),
            "yielded" | "wrong_or_noisy" | "thumbnails_only" => {}
            _ => return Err(SbError::invalid_input("Use yielded, duplicate_saturated, wrong_or_noisy, thumbnails_only, blocked or nothing_new.")),
        }
        Ok(())
    }
}

fn claimed(row: &Value, now: i64) -> bool {
    row["expires_at_ms"].as_i64().is_some_and(|end| end > now)
}

fn claim(port: &dyn StorePort, job: &Job, entries: BTreeMap<String, Entry>, input: &Value, caller: &Caller, now: i64) -> Result<Value, SbError> {
    let filters = ["branch","locale","site_key","account"];
    for key in filters {
        if !input[key].is_null() { required(input,key)?; }
    }
    use sourcebook_kit::research::{select, Candidate, Lease, Mode};
    let mut entries = entries;
    entries.retain(|_, entry| filters.iter().all(|k| input[*k].is_null() || input[*k] == entry.row[*k]));
    let candidates = entries.iter().map(|(branch, entry)| {
        let row = &entry.row;
        Candidate {
            id: branch,
            query: row["query"].as_str().unwrap_or_default(),
            lease: row["expires_at_ms"].as_i64().map(|expires_ms| Lease {
                owner: row["claimed_by"].as_str().unwrap_or_default(),
                expires_ms,
            }),
            answered_ms: row["answered_at_ms"].as_i64(),
            prior_finding: !row["state"].is_null(),
            wait_until_ms: None,
        }
    });
    let selected = select(candidates, &caller.added_by, now, Mode::Next)
        .and_then(|index| entries.into_values().nth(index)).map(|entry| entry.row);
    let Some(mut row) = selected else { return Ok(json!({"status":"NO_TASKS","job_id":job.id})); };
    if !claimed(&row, now) {
        let branch = required(&row,"branch")?;
        let rev = row["revision"].as_u64().unwrap_or(0);
        let id = site_record_key(&json!([job.id,branch,rev,caller.added_by,now]).to_string());
        let data = json!({"claimed_by":caller.added_by,"claim_id":id,"expires_at_ms":now + 1_800_000,"state":null});
        job.write(port,branch,rev,caller,now,data.clone())?;
        row.as_object_mut().unwrap().extend(data.as_object().unwrap().clone());
        row["revision"] = json!(rev+1);
        row["rev"] = json!(rev+1);
        row["actor"] = json!(caller.added_by);
        row["updated_at_ms"] = json!(now);
        row["verified"] = json!(true);
    }
    Ok(json!({"status":"claimed","job_id":job.id,"subject_id":job.subject,"event_id":job.event,"branch":row["branch"],
        "revision":row["revision"],"claim_id":row["claim_id"],"expires_at_ms":row["expires_at_ms"],"task":row}))
}

fn answer(row: &mut Value, input: &Value, caller: &Caller, now: i64) -> Result<Value, SbError> {
    if !claimed(row, now) || row["claimed_by"] != caller.added_by || row["claim_id"] != required(input,"claim_id")?
        || input["revision"] != row["revision"] {
        return Err(SbError::new(ErrorCode::RevConflict,"Claim expired or changed. Ask for the next task."));
    }
    let mut data = json!({"claim_id":null,"claimed_by":null,"expires_at_ms":null,"answered_at_ms":now,
        "state":null,"status":"open","next_action":required(input,"next_action")?});
    if let Some(cursor) = input.get("continuation") {
        if !cursor.is_null() { required(input,"continuation")?; }
        data["continuation"] = cursor.clone();
        row["continuation"] = cursor.clone();
    }
    if !input["evidence"].is_null() {
        let mut history = row["answer_evidence"].as_array().cloned().unwrap_or_default();
        history.push(json!({"actor":caller.added_by,"at_ms":now,"evidence":required(input,"evidence")?}));
        data["answer_evidence"] = Value::Array(history);
    }
    Ok(data)
}

fn ledger(port: &dyn StorePort, job: &Job) -> Result<BTreeMap<String, Entry>, SbError> {
    let mut entries: BTreeMap<_,_> = job.sources(port)?.into_iter().map(|(key,row)| (key, Entry { row, ..Entry::default() })).collect();
    for row in read_at::<Vec<Value>>(port, BRANCHES, json!({"job":job.id}), 0)? {
        let key = required(&row,"branch")?.to_owned();
        entries.entry(key).or_default().row = row;
    }
    for visit in read_at::<Vec<Value>>(port, VISITS, json!({"subject":job.subject, "event":job.event}), 0)? {
        let key = required(&visit,"branch").or_else(|_| required(&visit,"site_key"))?.to_owned();
        entries.entry(key).or_default().visits.push(visit);
    }
    for (branch, entry) in &mut entries { entry.summarize(branch); }
    Ok(entries)
}

pub(crate) fn dispatch(port: &dyn StorePort, command: &str, input: &Value, caller: &Caller, now: i64) -> Result<Value, SbError> {
    if matches!(command, TASK_NEXT | TASK_ANSWER) && (!caller.verified || caller.window) {
        return Err(SbError::new(ErrorCode::NotPermitted, "Use a verified sourcing seat to claim or return a branch."));
    }
    let job = Job::new(port, input)?;
    if command == BRANCH_SAVE { return save(port, &job, input, caller, now); }
    let mut entries = ledger(port, &job)?;
    if command == TASK_NEXT { return claim(port, &job, entries, input, caller, now); }
    if matches!(command, BRANCH_CLOSE | TASK_ANSWER) {
        let branch = required(input,"branch")?;
        let entry = entries.get_mut(branch).ok_or_else(|| SbError::new(ErrorCode::NotFound, "Unknown branch for this job."))?;
        let mut data = if command == TASK_ANSWER {
            answer(&mut entry.row, input, caller, now)?
        } else {
            if claimed(&entry.row, now) { return Err(conflict()); }
            json!({})
        };
        let rev = entry.row["revision"].as_u64().unwrap_or(0);
        if command == TASK_ANSWER && input["state"].is_null() {
            let mut result = job.write(port,branch,rev,caller,now,data)?;
            result["closed"] = json!(false);
            return Ok(result);
        }
        let state = required(input,"state")?;
        let row = &entry.row;
        if input.get("revision").is_some_and(|v| v.as_u64() != Some(rev)) { return Err(conflict()); }
        if !input["note"].is_null() || matches!(state,"wrong_or_noisy"|"thumbnails_only") { required(input,"note")?; }
        if row["state"] == state && row["note"] == input["note"] {
            return Ok(json!({"job_id":job.id,"branch":branch,"revision":rev,"closed":true}));
        }
        entry.check(port, state, now)?;
        let close = json!({"site_key":row["site_key"],"source_key":row["source_key"],"state":state,
            "status":"closed", "note":input["note"], "closed_by":caller.added_by, "closed_new":row["pictures_new"]});
        data.as_object_mut().unwrap().extend(close.as_object().unwrap().clone());
        let mut result = job.write(port, branch, rev, caller, now, data)?;
        result["closed"] = json!(true);
        return Ok(result);
    }
    let accepted: Vec<String> = read_at(port, ACCEPTED, json!({"job":job.id}), 0)?;
    let mut originals = BTreeSet::new();
    for keys in accepted.chunks(200) {
        let items: Vec<String> = read_at(port, ACTIVE, json!({"keys":keys}), 0)?;
        if let Some(event) = &job.event {
            originals.extend(read_at::<Vec<String>>(port, PLACED, json!({"event":event,"ids":items}), 0)?);
        } else {
            originals.extend(items);
        }
    }
    let (offset, limit, hash) = page_of(input, command)?;
    let operator_week_new = weekly_hand_ins(entries.values().flat_map(|e| &e.visits), now);
    let total = entries.len();
    let open = entries.values().filter(|e| e.row["state"].is_null()).count();
    if command == DIG_OPEN { entries.retain(|_,entry| entry.row["state"].is_null()); }
    let size = entries.len();
    let rows: Vec<_> = entries.into_values().skip(offset).take(limit).map(|entry| entry.row).collect();
    let cursor = next_cursor(command, offset.saturating_add(rows.len()), size, &hash);
    Ok(json!({"job_id":job.id,"subject_id":job.subject,"event_id":job.event,"operator_week_new":operator_week_new,"total":total,"accepted_originals":originals.len(),"open":open,"rows":rows,"next_cursor":cursor}))
}

fn weekly_hand_ins<'a>(visits: impl Iterator<Item=&'a Value>, now:i64)->usize {
    const DAY:i64=86_400_000;
    let today=now.div_euclid(DAY);
    let monday=(today-(today+3).rem_euclid(7))*DAY;
    visits.filter(|v| v["operator_hand_in"]==true && v["kind"]=="picture" && v["outcome"]=="new"
        && v["at_ms"].as_i64().is_some_and(|at| (monday..=now).contains(&at))).count()
}

#[test]
fn wp0370_week_starts_monday_and_excludes_agents_and_repeats(){
    let visit=json!({"at_ms":345600000,"operator_hand_in":true,"kind":"picture","outcome":"new"});
    let mut rows=vec![visit.clone()];
    for (field,val) in [("operator_hand_in",json!(false)),("at_ms",json!(345599999)),("outcome",json!("known")),("kind",json!("page"))] {
        let mut v=visit.clone();v[field]=val;rows.push(v);
    }
    assert_eq!(weekly_hand_ins(rows.iter(),345600000),1);
}
