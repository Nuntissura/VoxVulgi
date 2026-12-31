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
const WAITS: &str = "SELECT <string>host AS host, wait_until_ms, next_allowed_ms FROM $keys.map(|$k| type::record('sb_host', $k)) WHERE host != NONE;";

fn required<'a>(input: &'a Value, key: &str) -> Result<&'a str, SbError> {
    input[key].as_str().filter(|s| !s.trim().is_empty() && s.len() <= 4096)
        .ok_or_else(|| SbError::invalid_input(format!("Send non-empty {key} (at most 4096 bytes).")))
}

struct Job {
    subject: String,
    event: Option<String>,
    task: Option<String>,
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
        let task = if input["task_id"].is_null() { None } else {
            let id = required(input,"task_id")?;
            let sql = "SELECT revision FROM sb_named_task WHERE task_id=string::slice($task,1) AND subject_id=string::slice($subject,1) LIMIT 1;";
            if read_at::<Vec<Value>>(port,sql,json!({"task":format!("~{id}"),"subject":format!("~{subject}")}),0)?.is_empty() {
                return Err(SbError::invalid_input("Choose a task belonging to this subject."));
            }
            Some(id.to_owned())
        };
        // Credits and visits belong to the shared subject and event, even across named tasks.
        let id = site_record_key(&json!([subject, event]).to_string());
        Ok(Self { subject, event, task, id })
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

    fn write(&self, port: &dyn StorePort, branch: &str, rev: u64, caller: &Caller, now: i64, mut data: Value) -> Result<Value, SbError> {
        data["task_id"] = json!(self.task);
        if rev > 0 {
            // Read the stored revision before the report projection can reopen an old finding.
            let prior = read_at::<Vec<Value>>(port, ONE, json!({"key":self.key(branch)}),0)?.pop().ok_or_else(conflict)?;
            if prior["rev"] != rev { return Err(conflict()); }
            data["history"] = history(&prior);
        }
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

fn history(row: &Value) -> Value {
    let mut previous = row["history"].as_array().cloned().unwrap_or_default();
    let mut snapshot = json!({"revision":row["rev"]});
    for key in ["actor","verified","updated_at_ms","task_id","status","state","note","closed_by","closed_new",
        "market","locale","query","alias","criterion","site_key","source_key","account","page","next_action",
        "continuation","evidence","attempt","provider","reported_by","reported_at_ms","claim_id","claimed_by","expires_at_ms","answered_at_ms","revisit"] {
        if !row[key].is_null() { snapshot[key] = row[key].clone(); }
    }
    previous.push(snapshot);
    Value::Array(previous)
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

// A report from an external search is attributable, but only sb_visit proves an in-app fetch.
fn reported_attempt(input: &Value, caller: &Caller) -> Result<Value, SbError> {
    if input["attempt"].is_null() && input["provider"].is_null() {
        return Ok(Value::Null);
    }
    let outcome = required(input, "attempt")?;
    if !matches!(outcome, "results" | "no_results" | "blocked" | "unsupported" | "review_gap") {
        return Err(SbError::invalid_input("Use results, no_results, blocked, unsupported or review_gap for attempt."));
    }
    required(input, "provider")?;
    required(input, "evidence")?;
    if !caller.verified || caller.window {
        return Err(SbError::new(ErrorCode::NotPermitted, "Use a verified seat to record a search or review."));
    }
    Ok(json!(outcome))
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
    data["attempt"] = reported_attempt(input, caller)?;
    data["provider"] = input["provider"].clone();
    let reported = !data["attempt"].is_null();
    if data["status"].is_null() { data["status"] = json!(if reported { "open" } else { "unsearched" }); }
    if reported && data["status"] == "unsearched" {
        return Err(SbError::invalid_input("Omit attempt and provider for a planned search."));
    }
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
    if rev > 0 && data.as_object().unwrap().iter().all(|(k,v)| saved[k] == *v) && saved["state"].is_null()
        && (!reported || saved["reported_by"] == caller.added_by) {
        return Ok(json!({"job_id":job.id,"branch":branch,"revision":rev}));
    }
    if input.get("revision").map_or(Some(0), Value::as_u64) != Some(rev) { return Err(conflict()); }
    data["reported_by"] = if reported { json!(caller.added_by) } else { Value::Null };
    data["reported_at_ms"] = if reported { json!(now) } else { Value::Null };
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
        row["activity"] = json!(match row["attempt"].as_str() {
            Some("review_gap") => "review",
            Some("blocked" | "unsupported") => "blocked",
            Some("results" | "no_results") => "external",
            _ if !self.visits.is_empty() => "visit",
            _ if row["status"] == "provider_unavailable" => "blocked",
            _ if row["query"].is_string() => "planned",
            _ => "source",
        });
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
            row["history"] = history(row);
            row["state"] = Value::Null;
            row["status"] = json!("open");
            row["reopened"] = json!(true);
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
    let revisit = match input.get("revisit") {
        None | Some(Value::Bool(false)) => false,
        Some(Value::Bool(true)) => true,
        _ => return Err(SbError::invalid_input("Use a boolean for revisit.")),
    };
    let mode = if revisit {
        let branch = required(input,"branch")?;
        let rev = input["revision"].as_u64().ok_or_else(|| SbError::invalid_input("Send the revision from dig-report."))?;
        if let Some(entry) = entries.get(branch) {
            let row = &entry.row;
            if !claimed(row,now) && row["revision"] != rev { return Err(conflict()); }
            if claimed(row,now) && row["claimed_by"] == caller.added_by &&
                (row["revisit"] != true || rev.checked_add(1) != row["revision"].as_u64()) {
                return Err(conflict());
            }
        }
        Mode::Revisit(branch)
    } else { Mode::Next };
    entries.retain(|_,entry| !claimed(&entry.row,now) || entry.row["task_id"].as_str() == job.task.as_deref());
    let wait = entries.values().filter_map(|e| e.row["wait_until_ms"].as_i64()).min();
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
            prior_finding: !row["state"].is_null() || (revisit && (row["revisit"] == true || row["reopened"] == true
                || matches!(row["status"].as_str(),Some("provider_unavailable" | "budget_stop")))),
            wait_until_ms: row["wait_until_ms"].as_i64(),
        }
    });
    let selected = select(candidates, &caller.added_by, now, mode)
        .and_then(|index| entries.into_values().nth(index)).map(|entry| entry.row);
    let Some(mut row) = selected else {
        let mut result = json!({"status":"NO_TASKS","job_id":job.id});
        if let Some(until) = wait { result["wait_until_ms"] = json!(until); }
        return Ok(result);
    };
    if !claimed(&row, now) {
        let branch = required(&row,"branch")?;
        let rev = row["revision"].as_u64().unwrap_or(0);
        let id = site_record_key(&json!([job.id,branch,rev,caller.added_by,now]).to_string());
        let data = json!({"claimed_by":caller.added_by,"claim_id":id,"expires_at_ms":now + 1_800_000,
            "task_id":job.task,"revisit":revisit,"state":null,"status":"open","closed_by":null,"note":null,"closed_new":null});
        job.write(port,branch,rev,caller,now,data.clone())?;
        if row["reopened"] != true { row["history"] = history(&row); }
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
    let attempt = reported_attempt(input,caller)?;
    if !attempt.is_null() || !input["evidence"].is_null() {
        data["provider"] = input["provider"].clone();
        data["reported_by"] = if attempt.is_null() { Value::Null } else { json!(caller.added_by) };
        data["reported_at_ms"] = if attempt.is_null() { Value::Null } else { json!(now) };
        data["attempt"] = attempt;
    }
    if !input["page"].is_null() {
        let url = required(input,"page")?;
        if site_key(url).is_none() || site_key(url).as_deref() != row["site_key"].as_str() {
            return Err(SbError::invalid_input("The page does not match site_key."));
        }
        data["page"] = json!(url);
    }
    if let Some(cursor) = input.get("continuation") {
        if !cursor.is_null() { required(input,"continuation")?; }
        data["continuation"] = cursor.clone();
        row["continuation"] = cursor.clone();
    }
    if !input["evidence"].is_null() {
        data["evidence"] = json!(required(input,"evidence")?);
        let mut history = row["answer_evidence"].as_array().cloned().unwrap_or_default();
        history.push(json!({"actor":caller.added_by,"at_ms":now,"evidence":required(input,"evidence")?}));
        data["answer_evidence"] = Value::Array(history);
    }
    Ok(data)
}

fn ledger(port: &dyn StorePort, job: &Job, now: i64) -> Result<BTreeMap<String, Entry>, SbError> {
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
    let keys: BTreeSet<_> = entries.values().filter_map(|e| e.row["site_key"].as_str()).map(site_record_key).collect();
    let mut waits = BTreeMap::new();
    for chunk in keys.into_iter().collect::<Vec<_>>().chunks(200) {
        for gate in read_at::<Vec<Value>>(port,WAITS,json!({"keys":chunk}),0)? {
            let until = gate["wait_until_ms"].as_i64().max(gate["next_allowed_ms"].as_i64());
            if let (Some(site),Some(end)) = (gate["host"].as_str(),until.filter(|end| *end > now)) {
                waits.insert(site.to_owned(),end);
            }
        }
    }
    for entry in entries.values_mut() {
        if let Some(until) = entry.row["site_key"].as_str().and_then(|site| waits.get(site)) {
            entry.row["wait_until_ms"] = json!(until);
        }
    }
    Ok(entries)
}

pub(crate) fn dispatch(port: &dyn StorePort, command: &str, input: &Value, caller: &Caller, now: i64) -> Result<Value, SbError> {
    if matches!(command, TASK_NEXT | TASK_ANSWER) && (!caller.verified || caller.window) {
        return Err(SbError::new(ErrorCode::NotPermitted, "Use a verified sourcing seat to claim or return a branch."));
    }
    let job = Job::new(port, input)?;
    if command == BRANCH_SAVE { return save(port, &job, input, caller, now); }
    let mut entries = ledger(port, &job, now)?;
    if command == TASK_NEXT { return claim(port, &job, entries, input, caller, now); }
    if matches!(command, BRANCH_CLOSE | TASK_ANSWER) {
        let branch = required(input,"branch")?;
        let entry = entries.get_mut(branch).ok_or_else(|| SbError::new(ErrorCode::NotFound, "Unknown branch for this job."))?;
        let mut data = if command == TASK_ANSWER {
            let receipt = site_record_key(&json!([caller.added_by,input]).to_string());
            if entry.row["last_answer"] == receipt && input["revision"].as_u64().and_then(|r| r.checked_add(1)) == entry.row["revision"].as_u64() {
                return Ok(json!({"job_id":job.id,"branch":branch,"revision":entry.row["revision"],"closed":!input["state"].is_null()}));
            }
            if entry.row["task_id"].as_str() != job.task.as_deref() { return Err(conflict()); }
            let mut answer = answer(&mut entry.row, input, caller, now)?;
            answer["last_answer"] = json!(receipt);
            answer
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
    let mut activity = BTreeMap::<&str,usize>::new();
    let mut locales = BTreeSet::new();
    for entry in entries.values() {
        let row = &entry.row;
        *activity.entry(row["activity"].as_str().unwrap_or("source")).or_default() += 1;
        if matches!(row["attempt"].as_str(), Some("results" | "no_results")) {
            if let Some(locale) = row["locale"].as_str() { locales.insert(locale); }
        }
    }
    let coverage = json!({"latest_by_branch":activity,"reported_search_locales":locales});
    let open = entries.values().filter(|e| e.row["state"].is_null()).count();
    if command == DIG_OPEN { entries.retain(|_,entry| entry.row["state"].is_null()); }
    let size = entries.len();
    let rows: Vec<_> = entries.into_values().skip(offset).take(limit).map(|mut entry| {
        if let Some(row) = entry.row.as_object_mut() { row.remove("last_answer"); }
        if !entry.visits.is_empty() { entry.row["visits"] = Value::Array(entry.visits); }
        entry.row
    }).collect();
    let cursor = next_cursor(command, offset.saturating_add(rows.len()), size, &hash);
    Ok(json!({"job_id":job.id,"subject_id":job.subject,"event_id":job.event,"operator_week_new":operator_week_new,"total":total,"accepted_originals":originals.len(),"coverage":coverage,"open":open,"rows":rows,"next_cursor":cursor}))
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
