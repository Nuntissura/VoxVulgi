//! Sourcebook agent toolbox (WP-0373, VV-0373-TD-001 onward): the one table of the toolbox's
//! commands and the one dispatch the host calls, and MT-01 "Know": list a subject's sources,
//! every source and the known sites, and add a source to a subject. The other tools live in
//! small crates of their own behind this one: `voxvulgi_pages` (MT-03 "Read a page":
//! `sourcebook.page.read`, the operator's pause of all Sourcebook fetching and its state) and
//! `voxvulgi_budget` (who calls, day budgets, the toolbox clock).
//!
//! No engine, no network client, no file work: reads over `voxvulgi_kernel::StorePort` and one
//! journaled save through the host's save sequence ([`voxvulgi_subjects::SyncHost`]). Adding a
//! source requests nothing from a site. A page is requested only through the fetch port the host
//! hands in ([`Tools`]) and read by the engine function it hands in. Nothing here deletes a row.

pub mod add;
pub mod dig;
pub mod list;
pub mod schema;
pub mod search;

/// The callers' day budgets (`voxvulgi_budget`), under the name this crate had for them.
pub use voxvulgi_budget as budget;
/// The toolbox clock (`voxvulgi_budget::clock`).
pub use voxvulgi_budget::clock;
pub use voxvulgi_budget::input::site_record_key;

#[cfg(test)]
#[path = "../tests/unit/toolbox.rs"]
mod tests;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use voxvulgi_kernel::{CancelFlag, CommandDescriptor, Effect, SbError, StorePort};
use voxvulgi_subjects::SyncHost;

pub use schema::TOOLBOX_SCHEMA;
pub use voxvulgi_pages::pause::{prepare_public_job, PauseSeen};
pub use voxvulgi_pages::{Tools, FETCH_LIVE, FETCH_PAUSE, FETCH_STATE, PAGE_READ};

pub const SOURCES_LIST: &str = "sourcebook.sources.list";
pub const SITES_LIST: &str = "sourcebook.sites.list";
pub const SOURCE_ADD: &str = "sourcebook.source.add";
pub const SITE_FINDING: &str = "sourcebook.site.finding";
pub const SITE_PACE: &str = "sourcebook.site.pace";
pub const SEARCH_PICTURES: &str = "sourcebook.search.pictures";
pub const SEARCH_VIDEOS: &str = "sourcebook.search.videos";
pub const QUEUE_VIDEO: &str = "sourcebook.video.queue";
pub const DIG_OPEN: &str = "sourcebook.dig.open";
pub const DIG_REPORT: &str = "sourcebook.dig.report";
pub const BRANCH_SAVE: &str = "sourcebook.branch.save";
pub const BRANCH_CLOSE: &str = "sourcebook.branch.close";
pub const TASK_NEXT: &str = "sourcebook.task.next";
pub const TASK_ANSWER: &str = "sourcebook.task.answer";

/// The one table of the toolbox's commands: the three of MT-01, then `sourcebook.page.read`,
/// `sourcebook.fetch.pause` and `sourcebook.fetch.state` of MT-03 (served by `voxvulgi_pages`);
/// the host's registry serves them after the fetch start command.
pub const DESCRIPTORS: &[CommandDescriptor] = &[
    CommandDescriptor { name: SOURCES_LIST, effect: Effect::Read, max_input_bytes: 4_096, summary: "The sources of a subject (with those of her groups) or every source, with who added each: {subject_id?, cursor?, limit?}; {rows, next_cursor, elapsed_ms}." },
    CommandDescriptor { name: SITES_LIST, effect: Effect::Read, max_input_bytes: 4_096, summary: "Known sites, with state, wait, counters, configured pace and latest notice: {site_key?, include_hints?, cursor?, limit?}; {rows, next_cursor, elapsed_ms}." },
    CommandDescriptor { name: SOURCE_ADD, effect: Effect::Write, max_input_bytes: 16_384, summary: "Add a source to a subject as a listing (requests nothing from the site): {subject_id, link, kind: account|site|page|video, note?}; {source_key, service, created, linked, state, site_key, hint}; operation_id required." },
    CommandDescriptor { name: PAGE_READ, effect: Effect::Write, max_input_bytes: 8_192, summary: "VoxVulgi reads one web page at its own pace and answers its picture links and outbound links as data; a page read before answers from VoxVulgi's copy: {url, subject_id?, event_id?, max_age_s?, cache_only?}; {page_key, url, final_url, from_cache, fetched_at_ms, status, title, pictures, links, next_link, truncated}; a picture's known is true, false, or null when VoxVulgi could not look it up; final_url is the link the page came from after a redirect on the site, else null; operation_id required: no answer is kept under it, so sending a read again with the same id reads again, and a page already read answers from VoxVulgi's copy either way." },
    CommandDescriptor { name: FETCH_PAUSE, effect: Effect::Write, max_input_bytes: 1_024, summary: "The operator's switch that pauses every Sourcebook request at once (not for seats): {paused}; {paused}; operation_id required." },
    CommandDescriptor { name: FETCH_STATE, effect: Effect::Read, max_input_bytes: 1_024, summary: "The state of the operator's fetch switch and who set it last (not for seats): {}; {paused, actor, verified, updated_at_ms}." },
    CommandDescriptor { name: FETCH_LIVE, effect: Effect::Write, max_input_bytes: 1_024, summary: "Enable or disable live fetching in the operator's window only: {enabled}; operation_id required." },
    CommandDescriptor { name: SITE_PACE, effect: Effect::Write, max_input_bytes: 4_096, summary: "Set a known site's pacing in milliseconds: {site_key, page_gap_ms, picture_gap_ms, slow_down_ms?, blocked_ms?}; operation_id required." },
    CommandDescriptor { name: SEARCH_PICTURES, effect: Effect::Write, max_input_bytes: 8_192, summary: "Find pictures: {provider, query, page?, subject_id?, event_id?, branch?, market?, locale?, max_age_s?}." },
    CommandDescriptor { name: SEARCH_VIDEOS, effect: Effect::Write, max_input_bytes: 8_192, summary: "Find videos including library matches: {query, limit?, subject_id?}." },
    CommandDescriptor { name: QUEUE_VIDEO, effect: Effect::Write, max_input_bytes: 8_192, summary: "Queue one found video: {subject_id, url}." },
    CommandDescriptor { name: DIG_OPEN, effect: Effect::Read, max_input_bytes: 4_096, summary: "Unfinished branches: {subject_id, event_id?, limit?, cursor?}." },
    CommandDescriptor { name: DIG_REPORT, effect: Effect::Read, max_input_bytes: 4_096, summary: "Shared branch history, visits, waits and evidence: {subject_id, event_id?, task_id?, limit?, cursor?}." },
    CommandDescriptor { name: BRANCH_SAVE, effect: Effect::Write, max_input_bytes: 16_384, summary: "Save a lead {subject_id, event_id?, task_id?, market, locale, query, alias, criterion, site_key, source_key?, account?, page?, continuation?, evidence?, next_action, status?, revision?}. A search report also needs provider, evidence and attempt (results, no_results, blocked, unsupported). Use review_gap for an independent follow-up." },
    CommandDescriptor { name: BRANCH_CLOSE, effect: Effect::Write, max_input_bytes: 8_192, summary: "Close a branch with evidence: {subject_id, event_id?, branch, state, note?}." },
    CommandDescriptor { name: SITE_FINDING, effect: Effect::Write, max_input_bytes: 8_192, summary: "Append a public site observation with evidence_url, site_key, revision, locale and a rule, pagination or dead end." },
    CommandDescriptor { name: TASK_NEXT, effect: Effect::Write, max_input_bytes: 4_096, summary: "Verified seat: claim or resume a branch for 30 minutes. {subject_id,event_id?,task_id?,branch?,locale?,site_key?,account?}. Revisit a finding with revisit:true, branch and revision from dig-report. NO_TASKS means no matching available branch." },
    CommandDescriptor { name: TASK_ANSWER, effect: Effect::Write, max_input_bytes: 16_384, summary: "Return a claim. {subject_id,event_id?,task_id?,branch,claim_id,revision,next_action,continuation?,page?,evidence?,attempt?,provider?,state?,note?}. For an external search use attempt, provider and evidence as in branch.save. Omit state for deeper work. Send continuation:null only after following it." },
];

/// True for a command of this crate.
pub fn serves(command: &str) -> bool {
    DESCRIPTORS.iter().any(|d| d.name == command)
}

/// Serves one toolbox command. `window` is true only for the operator's own window; every other
/// caller is an agent: a verified seat, or a bridge-token caller under the name it declared
/// (`host.actor()` gives the name and whether it is verified). `tools` holds the fetch port and
/// the page reader of the host. The time is [`clock::now_ms`].
pub fn dispatch(port: &dyn StorePort, host: &dyn SyncHost, command: &str, input: &Value, window: bool, cancel: &CancelFlag, tools: &Tools<'_>) -> Result<Value, SbError> {
    dispatch_at(port, host, command, input, window, cancel, clock::now_ms(), tools)
}

/// [`dispatch`] at a given time (tests).
#[allow(clippy::too_many_arguments)]
pub fn dispatch_at(port: &dyn StorePort, host: &dyn SyncHost, command: &str, input: &Value, window: bool, cancel: &CancelFlag, now_ms: i64, tools: &Tools<'_>) -> Result<Value, SbError> {
    match command {
        SOURCES_LIST => list::sources_list(port, input),
        DIG_OPEN | DIG_REPORT | BRANCH_SAVE | BRANCH_CLOSE | TASK_NEXT | TASK_ANSWER => {
            let (actor, verified) = host.actor();
            dig::dispatch(port, command, input, &budget::Caller::of(&actor, verified, window)?, now_ms)
        }
        SITES_LIST => list::sites_list(port, input, now_ms),
        SITE_FINDING => {
            let (actor, verified) = host.actor();
            add::finding(port, input, &budget::Caller::of(&actor, verified, window)?, now_ms)
        }
        SITE_PACE => {
            let (actor, verified) = host.actor();
            let caller = budget::Caller::of(&actor, verified, window)?;
            let site = list::site_filter(input)?.ok_or_else(|| SbError::invalid_input("Send site_key from sites.list."))?;
            let ms = |key: &str, default: Option<u64>| {
                match input.get(key) {
                    Some(value) => value.as_u64(),
                    None => default,
                }.ok_or_else(|| SbError::invalid_input(format!("Send {key} as whole milliseconds.")))
            };
            let page = ms("page_gap_ms", None)?;
            let picture = ms("picture_gap_ms", None)?;
            let slow = ms("slow_down_ms", Some(600_000))?;
            let blocked = ms("blocked_ms", Some(3_600_000))?;
            if list::sites_list(port, &json!({"site_key": site,"include_hints":false}), now_ms)?["rows"][0].is_null() {
                return Err(SbError::new(voxvulgi_kernel::ErrorCode::NotFound, "Unknown site. Add a source or read its page first."));
            }
            let fetch = tools.fetch.ok_or_else(|| SbError::new(voxvulgi_kernel::ErrorCode::NotReady, "Sourcebook fetching is unavailable."))?;
            fetch.set_site_pace(site, page, picture, slow, blocked, &caller.added_by)
        }
        SOURCE_ADD => add::source_add(port, host, input, window, cancel, now_ms),
        name if voxvulgi_pages::serves(name) => {
            if name == PAGE_READ {
                dig::validate_branch(port, input, input["url"].as_str())?;
            }
            let (actor, verified) = host.actor();
            let new_id = || host.new_ids(1).pop().unwrap_or_default();
            voxvulgi_pages::dispatch_at(port, &voxvulgi_pages::Asker { actor: &actor, verified, window, new_id: &new_id }, name, input, cancel, now_ms, tools)
        }
        _ => Err(SbError::invalid_input("Unknown Sourcebook command.")),
    }
}

pub(crate) const BAD_LIMIT: &str = "limit is 1 to 200.";
pub(crate) const BAD_CURSOR: &str = "This cursor does not belong to this list; send it back unchanged with the same request.";
pub(crate) const DEFAULT_LIMIT: usize = 100;
pub(crate) const MAX_LIMIT: usize = 200;

/// The page of a list request: (offset, limit, request hash).
pub(crate) fn page_of(input: &Value, list: &str) -> Result<(usize, usize, String), SbError> {
    let limit = match input.get("limit").filter(|l| !l.is_null()) {
        None => DEFAULT_LIMIT,
        Some(l) => l.as_u64().map(|l| l as usize).filter(|l| (1..=MAX_LIMIT).contains(l)).ok_or_else(|| SbError::invalid_input(BAD_LIMIT))?,
    };
    let mut request = input.clone();
    if let Some(map) = request.as_object_mut() {
        map.remove("cursor");
    }
    let hash = hex::encode(Sha256::digest(request.to_string().as_bytes()))[..16].to_owned();
    let Some(cursor) = input.get("cursor").filter(|c| !c.is_null()) else { return Ok((0, limit, hash)) };
    let read = cursor.as_str().and_then(|t| t.strip_prefix("c1.")).and_then(|t| hex::decode(t).ok()).and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    match read {
        Some(c) if c["k"] == list && c["h"] == hash.as_str() => c["o"].as_u64().map(|o| (o as usize, limit, hash)).ok_or_else(|| SbError::invalid_input(BAD_CURSOR)),
        _ => Err(SbError::invalid_input(BAD_CURSOR)),
    }
}

/// The cursor of the page after `end` (None at the end of the list).
pub(crate) fn next_cursor(list: &str, end: usize, total: usize, hash: &str) -> Value {
    if end >= total {
        return Value::Null;
    }
    json!(format!("c1.{}", hex::encode(json!({"k": list, "o": end, "h": hash}).to_string())))
}

/// A subject id of an input field: a UUID, answered lowercase (the one check, in `voxvulgi_subjects`).
pub(crate) use voxvulgi_subjects::subject_id_input as subject_id_of;

pub(crate) use voxvulgi_budget::input::no_subject;
