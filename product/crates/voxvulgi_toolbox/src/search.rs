//! Search providers share one seven-day cache, seat budget and visit transaction.
use serde_json::{json, Value};
use voxvulgi_budget::{self as budget, Caller};
use voxvulgi_kernel::{ErrorCode, SbError, StorePort, store_ext::read_at, text::{text, text_leaves}};
use voxvulgi_pages::page;

const AGE_S: u64 = 7 * 86_400;
const READ: &str = "SELECT at_ms, results FROM type::record('sb_search', $key) WHERE at_ms != NONE;";
const COMMIT: &str = concat!(
    "IF type::is_object($cache) { UPSERT type::record('sb_search', $cache.key) CONTENT ",
    voxvulgi_kernel::text_merge!("$cache.fields", "$cache.text"),
    " RETURN NONE; }; UPSERT type::record('sb_visit', $visit.key) CONTENT ",
    voxvulgi_kernel::text_merge!("$visit.fields", "$visit.text"),
    " RETURN NONE; IF type::is_object($day) { UPSERT type::record('sb_meta', $day.key) SET kind = 'toolbox_day', ",
    "actor = string::slice($day.actor, 1), verified = $day.verified, day = $day.day, searches = (searches ?? 0) + 1, ",
    "rev = (rev ?? 0) + 1, updated_at_ms = $now RETURN NONE; };"
);

fn answer(port: &dyn StorePort, provider: &str, page: u64, mut results: Vec<Value>, cached: bool) -> Result<Value, SbError> {
    if provider != "youtube" && !results.is_empty() {
        let links: Vec<_> = results.iter().filter_map(|row| row["picture_link"].as_str().map(text)).collect();
        let known: Vec<String> = read_at(port, page::KNOWN_LINKS_SQL, json!({"links": links}), 0)?;
        for row in &mut results {
            row["known"] = json!(known.iter().any(|link| row["picture_link"] == *link));
        }
    }
    Ok(json!({"provider":provider, "page":page, "results":results, "from_cache":cached}))
}

#[allow(clippy::too_many_arguments)]
pub fn run(port: &dyn StorePort, input: &Value, actor: &str, verified: bool, window: bool,
    provider: &str, site: &str, id: &str, fetch: impl FnOnce() -> (u32, Result<Vec<Value>, SbError>)) -> Result<Value, SbError> {
    let caller = Caller::of(actor, verified, window)?;
    let query = input["query"].as_str().filter(|s| !s.trim().is_empty() && s.chars().count() <= 400)
        .ok_or_else(|| SbError::invalid_input("Send a search query of 1 to 400 characters."))?;
    let number = |name: &str, default| input.get(name).map_or(Ok(default), |v| v.as_u64().ok_or_else(|| SbError::invalid_input(format!("{name} must be a nonnegative integer."))));
    let age = number("max_age_s", AGE_S)?.min(AGE_S);
    let page = number("page", 1)?;
    let limit = number("limit", 20)?;
    if !(1..=50).contains(&page) || !(1..=20).contains(&limit) { return Err(SbError::invalid_input("Send page 1 to 50 and limit 1 to 20.")); }
    let subject = input.get("subject_id").filter(|v| !v.is_null()).map(|_| voxvulgi_subjects::subject_id_input(input, "subject_id")).transpose()?;
    crate::dig::validate_branch(port, input, None)?;
    let branch = input["branch"].as_str().unwrap_or(site);
    let event = input["event_id"].as_str();
    if !input["event_id"].is_null() && !event.is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())) {
        return Err(SbError::invalid_input(page::BAD_EVENT));
    }
    page::filed_for(port, subject.as_deref(), event)?;
    let ctx = json!([provider,query,page,limit,input["market"],input["locale"],input["fixture_url"]]);
    let key = budget::input::site_record_key(&ctx.to_string());
    let hold = budget::hold_page(port, &key);
    let now = budget::clock::now_ms();
    if age > 0 {
        let cached: Vec<Value> = read_at(port, READ, json!({"key":key}), 0)?;
        if let Some(row) = cached.first().filter(|r| r["at_ms"].as_i64().is_some_and(|at| (0..age as i64 * 1000).contains(&(now.saturating_sub(at))))) {
            if let Some(rows) = row["results"].as_array() { return answer(port, provider, page, rows.clone(), true); }
        }
    }
    let _hold = hold.ok_or_else(|| SbError::new(ErrorCode::Busy, "This search is already in progress.").with_retry_after(3000))?;
    let reserved = (!window).then(|| budget::reserve(port, &caller.added_by, caller.verified, budget::SEARCHES, budget::SEARCHES_A_DAY, budget::MAX_IN_FLIGHT, now)).transpose()?;
    let (sent, result) = fetch();
    if sent == 0 { return answer(port, provider, page, result?, false); }
    let day = budget::utc_day(now);
    let charge = reserved.as_ref().map(|_| json!({"key":budget::day_key(&caller.added_by,caller.verified,day),"actor":text(&caller.added_by),"verified":caller.verified,"day":day}));
    let cache = result.as_ref().ok().map(|rows| json!({"key":key,"fields":{"at_ms":now,"provider":provider,"page":page,"limit_count":limit},
        "text":text_leaves(&json!({"query":query,"market":input["market"].as_str(),"locale":input["locale"].as_str(),"results":rows}))}));
    let visit = json!({"key":id,"fields":{"visit_id":id,"at_ms":now,"subject_id":subject,"event_id":event,"verified":caller.verified,
        "kind":"search","provider":provider,"page_key":key,"requests":sent,"pictures_new":0,"pictures_known":0,
        "pictures_seen":if provider=="youtube" {0} else {result.as_ref().map_or(0, Vec::len)},"outcome":if result.is_ok() {"ok"} else {"failed"}},
        "text":{"actor":text(&caller.added_by),"site_key":text(site),"branch":text(branch)}});
    page::commit_retrying(port, COMMIT, &json!({"cache":cache,"visit":visit,"day":charge,"now":now}))?;
    if let Some(reserved) = reserved { reserved.counted(); }
    answer(port, provider, page, result?, false)
}
