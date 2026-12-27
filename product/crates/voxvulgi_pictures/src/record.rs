use super::*;
use voxvulgi_budget::{day_key, utc_day, input::site_record_key};
use voxvulgi_kernel::text::text;
use voxvulgi_subjects::profile::source_key;
use uuid::Uuid;

const LIMIT: u64 = 2000;

fn day(run: &Value, now: i64) -> Value {
    if run["window"] == true { return Value::Null; }
    let actor = run["actor"].as_str().unwrap_or_default();
    let date = utc_day(now);
    json!({"key":day_key(actor, run["verified"] == true, date), "date":date})
}

/// The global Sourcebook job slot serializes the worker check and its matching charge.
pub fn budget(port: &dyn StorePort, run: &Value) -> Result<(), SbError> {
    let now = now_ms();
    let key = day(run, now);
    if key.is_null() { return Ok(()); }
    let counts: Vec<u64> = read_at(port, "SELECT VALUE pictures ?? 0 FROM type::record('sb_meta',$key) WHERE kind != NONE;", key, 0)?;
    if counts.first().copied().unwrap_or_default() >= LIMIT {
        return Err(voxvulgi_budget::too_many("pictures", LIMIT, now));
    }
    Ok(())
}

/// Meter the request before any journal or file step, including an interrupted capture.
pub fn charge(port: &dyn StorePort, run: &Value) -> Result<(), SbError> {
    let now = now_ms();
    let day = day(run, now);
    if day.is_null() { return Ok(()); }
    port.commit("UPSERT type::record('sb_meta', $day.key) SET kind = 'toolbox_day', actor = string::slice($actor, 1),
        verified = $verified, day = $day.date, pictures = (pictures ?? 0) + 1, rev = (rev ?? 0) + 1, updated_at_ms = $now RETURN NONE;",
        json!({"day":day,"actor":text(run["actor"].as_str().unwrap_or_default()),"verified":run["verified"],"now":now}))?;
    Ok(())
}

const COMMIT: &str = concat!(
    "UPDATE type::record('sb_picture_run', $run_id) SET items_json = $items, updated_at_ms = $now RETURN NONE;",
    "CREATE type::record('sb_visit', $visit.key) CONTENT ", voxvulgi_kernel::text_merge!("$visit.fields", "$visit.text"), " RETURN NONE;",
    "UPSERT type::record('sb_site', $site) SET site_key = string::slice($visit.text.site_key, 1), state = state ?? 'not_tried', ",
    "first_visit_ms = first_visit_ms ?? $now, last_visit_ms = $now, pages = pages ?? 0, pictures_new = (pictures_new ?? 0) + $visit.fields.pictures_new, ",
    "pictures_known = (pictures_known ?? 0) + $visit.fields.pictures_known, created_at_ms = created_at_ms ?? $now, updated_at_ms = $now, rev = (rev ?? 0) + 1 RETURN NONE;",
);

pub fn record(port: &dyn StorePort, host: &dyn SyncHost, run: &Value, items: &mut Value, index: usize) -> Result<(), SbError> {
    let now = now_ms();
    let item = &mut items[index];
    if matches!(item["status"].as_str(), Some("new" | "known")) {
        let mut filing = run.clone();
        filing["day"] = json!(utc_day(now).to_string());
        if let Err(e) = crate::filing::file(port, host, &filing, item) {
            item["status"] = json!("failed");
            item["reason"] = json!(e.message);
        }
    }
    let page = item["page_link"].as_str().unwrap_or_default();
    let site = site_key(page).ok_or_else(|| SbError::invalid_input(BAD_LINK))?;
    let key = source_key(&added_link("page", page).ok_or_else(|| SbError::invalid_input(BAD_LINK))?.link);
    let id = Uuid::new_v4().to_string();
    let visit = json!({"key":id,
        "fields":{"visit_id":id, "run_id":run["run_id"], "at_ms":now, "subject_id":run["subject_id"], "event_id":run["event_id"],
            "verified":run["verified"], "operator_hand_in":run["window"]==true, "kind":"picture", "page_key":key, "pictures_seen":1,
            "pictures_new":u8::from(item["status"]=="new"), "pictures_known":u8::from(item["status"]=="known"), "outcome":item["status"]},
        "text":{"actor":text(run["actor"].as_str().unwrap_or_default()), "branch": text(run["branch"].as_str().unwrap_or(&site)), "site_key":text(&site)}});
    port.commit(COMMIT, json!({"run_id":run["run_id"], "items":items.to_string(), "now":now,
        "visit":visit, "site":site_record_key(&site)}))?;
    Ok(())
}
