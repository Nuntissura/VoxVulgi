//! Sourcebook explicit picture runs (WP-0373 MT-04).
pub mod filing;
pub mod review;
mod record;

pub use record::{budget, charge, record};
use serde_json::{json, Value};
use voxvulgi_budget::{Caller, clock::now_ms, input::{BAD_LINK, MAX_LINK_CHARS}};
use voxvulgi_kernel::{CommandDescriptor, Effect, ErrorCode, SbError, StorePort, store_ext::read_at};
use voxvulgi_subjects::{SyncHost, profile::{site_key, added_link}};

pub const SCHEMA: &[&str] = &["DEFINE TABLE IF NOT EXISTS sb_picture_run TYPE NORMAL SCHEMALESS PERMISSIONS NONE;"];
pub const GET: &str = "sourcebook.pictures.get";
pub const REJECT: &str = "sourcebook.seat_day.reject";
pub const REVIEW: &str = "sourcebook.pictures.review";
pub const DESCRIPTORS: &[CommandDescriptor] = &[
    CommandDescriptor { name: GET, effect: Effect::Write, max_input_bytes: 128 * 1024, summary: "Queue 1–50 picture links for a subject. {subject_id,event_id?,branch?,items:[{picture_link,page_link?}]} returns {run_id} for sourcebook.run.status. Requires operation_id." },
    CommandDescriptor { name: REJECT, effect: Effect::Write, max_input_bytes: 1024, summary: "Operator window only. Withdraw a seat’s book additions for one UTC day without deleting files. {seat,day:YYYYMMDD}. Requires operation_id." },
    CommandDescriptor { name: REVIEW, effect: Effect::Write, max_input_bytes: 8192, summary: "Review a capture. {run_id,scrape_id,decision?,evidence?}. Requires operation_id." },
];

fn link(value: &Value) -> Result<&str, SbError> {
    let v = value.as_str().unwrap_or_default().trim();
    if v.chars().count() > MAX_LINK_CHARS { return Err(SbError::invalid_input(voxvulgi_budget::input::LONG_LINK)); }
    added_link("page", v).ok_or_else(|| SbError::invalid_input(BAD_LINK))?;
    Ok(v)
}

fn row(port: &dyn StorePort, id: &str) -> Result<Option<Value>, SbError> {
    let rows: Vec<Value> = read_at(port, "SELECT request_json, items_json FROM type::record('sb_picture_run', $key) WHERE request_json != NONE;", json!({"key":id}), 0)?;
    Ok(rows.into_iter().next())
}

fn decode(v: &Value) -> Result<Value, SbError> {
    serde_json::from_str(v.as_str().unwrap_or_default()).map_err(|_| SbError::new(ErrorCode::StoreRefused, "This picture run is unreadable."))
}

pub fn status(port: &dyn StorePort, id: &str, actor: &str, seat: bool) -> Result<Value, SbError> {
    let missing = || SbError::new(ErrorCode::NotFound, "No such picture run.");
    if !id.starts_with("run_") { return Err(missing()); }
    let row = row(port, id)?.ok_or_else(missing)?;
    let run = decode(&row["request_json"])?;
    if seat && (run["actor"] != actor || run["verified"] != true || run["window"] == true) { return Err(missing()); }
    let states: Vec<String> = read_at(port, "SELECT VALUE status FROM type::record('job', $job) WHERE status != NONE;", json!({"job":run["job_id"]}), 0)?;
    let state = states.first().map(String::as_str).unwrap_or("missing");
    let mut items = decode(&row["items_json"])?;
    if !matches!(state, "running" | "queued") {
        for item in items.as_array_mut().into_iter().flatten().filter(|i| i["status"] == "waiting") {
            item["status"] = json!("failed");
            item["reason"] = json!("The job ended before this picture was filed. Send this link again.");
        }
    }
    Ok(json!({"run_id":id, "state":state, "items":items}))
}

pub fn start(port: &dyn StorePort, host: &dyn SyncHost, input: &Value, window: bool, op: &str,
             check: impl Fn(&str) -> Result<(), SbError>, enqueue: impl Fn(&Value) -> Result<Value, String>) -> Result<Value, SbError> {
    let (actor, verified) = host.actor();
    let caller = Caller::of(&actor, verified, window)?;
    let id = format!("run_{op}");
    let answer = json!({"run_id":id});
    if let Some(row) = row(port, &id)? {
        let prior = decode(&row["request_json"])?;
        if prior["actor"] == caller.added_by && prior["verified"] == caller.verified && prior["window"] == window && prior["input"] == *input {
            return Ok(answer);
        }
        return Err(SbError::invalid_input("This operation_id already belongs to another request."));
    }
    let subject = voxvulgi_subjects::subject_id_input(input, "subject_id")?;
    let event = match input.get("event_id").filter(|v| !v.is_null()) {
        None => None,
        Some(id) => Some(id.as_str().map(str::trim).filter(|s| s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
            .ok_or_else(|| SbError::invalid_input("Give the 64-character lowercase event_id."))?),
    };
    voxvulgi_pages::page::filed_for(port, Some(&subject), event)?;
    if let Some(id) = event {
        filing::placeable_event(port, id, now_ms())?;
    }
    let items = input["items"].as_array().filter(|rows| (1..=50).contains(&rows.len()))
        .ok_or_else(|| SbError::invalid_input("Send 1 to 50 pictures."))?;
    let mut rows = Vec::new();
    for item in items {
        let picture = link(&item["picture_link"])?;
        let page = if item["page_link"].is_null() { picture } else { link(&item["page_link"])? };
        voxvulgi_toolbox::dig::validate_branch(port, input, Some(page))?;
        check(picture)?;
        rows.push(json!({"picture_link":picture, "page_link":page, "status":"waiting"}));
    }
    let now = now_ms();
    let run = json!({"run_id":id, "input":input, "subject_id":subject, "event_id":event, "branch":input["branch"],
        "actor":caller.added_by, "verified":caller.verified, "window":window, "at_ms":now, "day":voxvulgi_budget::utc_day(now).to_string(),
        "host_key":site_key(rows[0]["page_link"].as_str().unwrap_or_default()), "items":rows});
    budget(port, &run)?;
    enqueue(&run).map_err(|e| SbError::new(if e.contains("already queued") { ErrorCode::Busy } else { ErrorCode::StoreRefused }, e))?;
    Ok(answer)
}
