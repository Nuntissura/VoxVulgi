//! `sourcebook.source.add` (VV-0373-POLICY-003 to 005, VV-0373-TD-002 to 006): reads a link by its
//! kind, then one journaled save that writes the source (a `source.def` line), its link to the
//! subject as a listing (a `source.link` line whose after carries who added it and the note), the
//! site row and the caller's day counter, all in one conditional commit. Nothing is requested
//! from the site.
//!
//! A listing changes no book, colour, depth or count: only the operator's own link of a source to
//! a subject counts (`voxvulgi_subjects::SourceLinkRow::counts`). A source that comes from a
//! subscription or an old job is not linked here at all; the operator links those on the
//! subject's page. A listing that was unlinked is put back only by the operator's window.

use serde::Serialize;
use serde_json::{json, Value};
use voxvulgi_annotations::{check_chunk_bytes, draft, PlanOutcome, SaveContext, WritePlan};
use voxvulgi_kernel::domains::{provider_sentence, refused_domain};
use voxvulgi_kernel::store_ext::read_at;
use voxvulgi_kernel::{CancelFlag, EntryKind, SbError, StorePort};
use voxvulgi_subjects::plan::{link_entry_key, link_fields, new_source_fields, source_entry_key};
use voxvulgi_subjects::profile::{added_link, host_and_segments, profile_link, site_key, source_key, ProfileLink};
use voxvulgi_subjects::rows::link_value;
use voxvulgi_subjects::schema::OUT_OF_REACH;
use voxvulgi_subjects::sync::save_context;
use voxvulgi_subjects::{link_key_of, reads, LinkAdded, SourceRow, SyncHost};

use crate::budget::{self, SOURCES_ADDED, SOURCES_ADDED_A_DAY};
use crate::{no_subject, site_record_key, subject_id_of, SOURCE_ADD};

pub use voxvulgi_budget::caller::{Caller, BAD_AGENT_NAME, UNNAMED};
pub use voxvulgi_budget::input::{BAD_LINK, LONG_LINK, MAX_LINK_CHARS};

pub const MAX_NOTE_CHARS: usize = 500;
const MAX_LABEL_CHARS: usize = 256;

pub const BAD_KIND: &str = "kind must be account, site, page or video.";
pub const BAD_NOTE: &str = "note is text of at most 500 characters.";
pub const BAD_ACCOUNT: &str = "This is not an account link VoxVulgi knows (YouTube, Instagram, TikTok, X or Weibo); add it with kind site, page or video.";
/// The answer's hint when the source is known from a subscription or an old job and is not linked here.
pub const HINT_KNOWN: &str = "VoxVulgi already knows this account from a subscription or an old job. The operator links it on the subject's page.";
/// The answer's hint when this listing was unlinked and a bridge caller adds it again.
pub const HINT_REMOVED: &str = "This source was removed from this subject. The operator can put it back on the subject's page.";

/// The conditional commit over rows of several tables (the calendar's shape): every row's rev must
/// still equal its expected rev, else nothing is applied; free text is stored through
/// `voxvulgi_kernel::text_merge!`. Nothing is deleted: a day counter of an earlier day stays.
pub const TOOLBOX_COMMIT_SQL: &str = concat!(
    "LET $current = $rows.map(|$r| (SELECT VALUE rev FROM ONLY type::record($r.table, $r.key)) ?? 0); IF $current == $rows.map(|$r| $r.expected_rev) { FOR $r IN $rows { UPSERT type::record($r.table, $r.key) MERGE ",
    voxvulgi_kernel::text_merge!(),
    " RETURN NONE; }; }; RETURN $current;"
);

pub const READ_SITE_SQL: &str = "SELECT rev, added_by FROM $keys.map(|$k| type::record('sb_site', $k)) WHERE rev != NONE;";

/// A link read by its kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    pub link: ProfileLink,
    pub label: String,
    /// `listed`, or `out_of_reach` for an X or Weibo account.
    pub state: &'static str,
    /// The host gate's key of the link's host for a site, a page and a video (what
    /// `voxvulgi_subjects::site_key_of` gives for the stored source); none for an account.
    pub site_key: Option<String>,
    /// A `site` or `page` link makes the site's row when it has none.
    pub makes_site: bool,
}

fn short(text: &str) -> String {
    text.chars().take(MAX_LABEL_CHARS).collect()
}

fn account_of(service: &str, link: &str, what: &str) -> Result<Parsed, SbError> {
    let found = profile_link(service, link, None);
    if found.link.starts_with(&format!("{service}:raw:")) {
        return Err(SbError::invalid_input(format!("This is not {what} account link; add one video or post with kind video.")));
    }
    Ok(Parsed { label: short(&found.link), link: found, state: "listed", site_key: None, makes_site: false })
}

fn out_of_reach(link: String, label: String) -> Parsed {
    Parsed { link: ProfileLink { service: "x".into(), link, profile_id: None }, label: short(&label), state: OUT_OF_REACH, site_key: None, makes_site: false }
}

/// X's and Weibo's own hosts for an account link (a help or search host is no account).
const X_HOSTS: [&str; 8] = ["x.com", "www.x.com", "mobile.x.com", "m.x.com", "twitter.com", "www.twitter.com", "mobile.twitter.com", "m.twitter.com"];
const WEIBO_HOSTS: [&str; 6] = ["weibo.com", "www.weibo.com", "m.weibo.com", "weibo.cn", "www.weibo.cn", "m.weibo.cn"];

/// An X handle: 1 to 15 letters, digits or underscores, not one of X's own pages.
fn x_handle(segment: &str) -> Option<String> {
    let handle = segment.strip_prefix('@').unwrap_or(segment);
    let fine = (1..=15).contains(&handle.len()) && handle.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    let own = ["home", "i", "search", "explore", "intent", "share", "hashtag", "settings", "notifications", "messages", "compose", "login", "signup", "tos", "privacy"];
    (fine && !own.contains(&handle.to_ascii_lowercase().as_str())).then(|| handle.to_ascii_lowercase())
}

/// An account link: YouTube, Instagram and TikTok accounts as sources of their service (the
/// subscription rule of `voxvulgi_subjects::profile`), an X or Weibo account as an out-of-reach
/// source of service `x` (`x:@<handle>` as an old job's account, or `x:weibo/<path>`).
fn account(link: &str) -> Result<Parsed, SbError> {
    let (host, segments) = host_and_segments(link).ok_or_else(|| SbError::invalid_input(BAD_LINK))?;
    let on = |domain: &str| host == domain || host.strip_suffix(domain).is_some_and(|rest| rest.ends_with('.'));
    if on("youtube.com") {
        account_of("youtube", link, "a YouTube channel or playlist")
    } else if on("instagram.com") || on("instagr.am") {
        account_of("instagram", link, "an Instagram")
    } else if on("tiktok.com") {
        account_of("tiktok", link, "a TikTok")
    } else if X_HOSTS.contains(&host.as_str()) {
        let handle = segments.first().and_then(|s| x_handle(s)).ok_or_else(|| SbError::invalid_input("This is not an X account link; give a link like https://x.com/<name>."))?;
        Ok(out_of_reach(format!("x:@{handle}"), format!("@{handle}")))
    } else if WEIBO_HOSTS.contains(&host.as_str()) {
        let plain = |s: &String| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
        if !(1..=2).contains(&segments.len()) || !segments.iter().all(plain) {
            return Err(SbError::invalid_input("This is not a Weibo account link; give a link like https://weibo.com/u/<number>."));
        }
        let path = segments.join("/").to_ascii_lowercase();
        Ok(out_of_reach(format!("x:weibo/{path}"), format!("weibo/{path}")))
    } else {
        Err(SbError::invalid_input(BAD_ACCOUNT))
    }
}

/// Reads `link` as `kind` (VV-0373-POLICY-005): INVALID_INPUT for a link that is too long, not
/// http or https or not of the kind, and for a `site` or `page` on a host VoxVulgi never fetches
/// (with that host's pointer sentence).
pub fn parse_link(kind: &str, link: &str) -> Result<Parsed, SbError> {
    let link = link.trim();
    if link.chars().count() > MAX_LINK_CHARS {
        return Err(SbError::invalid_input(LONG_LINK));
    }
    if !["account", "site", "page", "video"].contains(&kind) {
        return Err(SbError::invalid_input(BAD_KIND));
    }
    let site = site_key(link).ok_or_else(|| SbError::invalid_input(BAD_LINK))?;
    if kind == "account" {
        return account(link);
    }
    let host = site.split(':').next().unwrap_or_default();
    if let (Some(pointer), "site" | "page") = (refused_domain(host), kind) {
        return Err(SbError::invalid_input(provider_sentence(host, pointer)));
    }
    let found = added_link(kind, link).ok_or_else(|| SbError::invalid_input(BAD_LINK))?;
    let url = found.link[kind.len() + 1..].split_once("://").map_or("", |(_, rest)| rest);
    let label = if kind == "site" { site.clone() } else { short(url) };
    Ok(Parsed { link: found, label, state: "listed", site_key: Some(site), makes_site: kind != "video" })
}

/// The answer of `sourcebook.source.add`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct AddAnswer {
    pub source_key: String,
    pub service: String,
    /// The source row was made by this call.
    pub created: bool,
    /// The source is linked to the subject after this call.
    pub linked: bool,
    pub state: String,
    pub site_key: Option<String>,
    /// Why nothing was linked ([`HINT_KNOWN`], [`HINT_REMOVED`]); none otherwise.
    pub hint: Option<&'static str>,
}

fn row(table: &str, key: String, expected_rev: u64, mut fields: Value) -> Value {
    let mut text = Value::Null;
    voxvulgi_kernel::text::split_text(&mut fields, &mut text);
    json!({"table": table, "key": key, "expected_rev": expected_rev, "fields": fields, "text": text})
}

/// Plans one add from fresh reads; the link it makes is a listing. Nothing to do (and nothing
/// used of the day budget) when the source is already linked to the subject; when the source
/// comes from a subscription or an old job ([`HINT_KNOWN`], not linked); and when its link was
/// unlinked and the caller is not the operator's window ([`HINT_REMOVED`]). The window puts an
/// unlinked link back with the added facts it had (a note sent now replaces the note). A bridge
/// caller is metered: [`SOURCES_ADDED_A_DAY`] a UTC day, TOO_MANY when used up.
pub fn plan_add(port: &dyn StorePort, subject_id: &str, parsed: &Parsed, note: Option<&str>, caller: &Caller, now_ms: i64, ctx: &SaveContext) -> Result<(PlanOutcome, AddAnswer), SbError> {
    let subject = reads::subject_row(port, subject_id)?.ok_or_else(no_subject)?;
    let key = source_key(&parsed.link.link);
    let source = reads::sources(port, std::slice::from_ref(&key))?.into_iter().next();
    let link = reads::link_row(port, subject_id, &key)?;
    let linked = link.as_ref().is_some_and(|l| l.linked);
    let mut answer = AddAnswer {
        source_key: key.clone(), service: parsed.link.service.clone(), created: false, linked,
        state: source.as_ref().map_or(parsed.state.to_owned(), |s| s.state.clone()), site_key: parsed.site_key.clone(), hint: None,
    };
    if !linked && source.as_ref().is_some_and(|s| !s.listed_only()) {
        answer.hint = Some(HINT_KNOWN);
    } else if !linked && link.is_some() && !caller.window {
        answer.hint = Some(HINT_REMOVED);
    }
    if linked || answer.hint.is_some() {
        return Ok((PlanOutcome::NothingToDo(json!(answer)), answer));
    }
    if !subject.is_active() {
        return Err(SbError::invalid_input(format!("{} was removed; bring it back with Undo before adding a source.", subject.name)));
    }
    let day = budget::utc_day(now_ms);
    let used = if caller.window { None } else { Some(budget::read_day(port, &caller.added_by, caller.verified, day)?) };
    if used.is_some_and(|u| u.sources_added >= SOURCES_ADDED_A_DAY) {
        return Err(budget::too_many(SOURCES_ADDED, SOURCES_ADDED_A_DAY, now_ms));
    }
    reads::check_listing_room(port, subject_id, 1)?;
    let (mut entries, mut rows) = (Vec::new(), Vec::new());
    let source = match source {
        Some(source) => source,
        None => {
            let source = SourceRow {
                source_key: key.clone(), service: parsed.link.service.clone(), profile_link: parsed.link.link.clone(), profile_id: None, label: parsed.label.clone(),
                via: caller.via().into(), state: parsed.state.into(), added_by: Some(caller.added_by.clone()), added_at_ms: Some(now_ms), added_verified: Some(caller.verified),
                rev: 1, field_save: Default::default(), last_op_id: None, last_op_hash: None,
            };
            entries.push(draft(EntryKind::SourceDef, source_entry_key(&source), 1, source.def_value(), ctx));
            rows.push(row("sb_source", key.clone(), 0, new_source_fields(&source, ctx)));
            answer.created = true;
            source
        }
    };
    // a link the operator unlinked comes back with the added facts it had; a new one gets the caller's
    let added = match link.as_ref().and_then(|l| l.added()) {
        Some(had) => LinkAdded { note: note.map(str::to_owned).or(had.note.clone()), listing: true, ..had },
        None => LinkAdded { added_by: caller.added_by.clone(), added_at_ms: now_ms, added_verified: caller.verified, via: caller.via().into(), note: note.map(str::to_owned), listing: true },
    };
    let expected = link.as_ref().map_or(0, |l| l.rev);
    entries.push(draft(EntryKind::SourceLink, link_entry_key(subject_id, &source), expected + 1, link_value(true, Some(&added)), ctx));
    rows.push(row("sb_source_link", link_key_of(subject_id, &key), expected, link_fields(subject_id, &key, true, expected + 1, link.is_none(), Some(&added), ctx)));
    answer.linked = true;
    if let Some(site) = parsed.site_key.as_ref().filter(|_| parsed.makes_site) {
        let record = site_record_key(site);
        let have: Vec<Value> = read_at(port, READ_SITE_SQL, json!({"keys": [record]}), 0)?;
        match have.first() {
            None => rows.push(row("sb_site", record, 0, json!({
                "site_key": site, "state": "not_tried", "first_visit_ms": null, "last_visit_ms": null, "pages": 0, "pictures_new": 0, "pictures_known": 0,
                "added_by": caller.added_by, "created_at_ms": now_ms, "updated_at_ms": now_ms, "rev": 1,
            }))),
            // a site a page read touched first has no one who added it: the first source added there names them
            Some(had) if had["added_by"].is_null() => {
                let rev = had["rev"].as_u64().unwrap_or(0);
                rows.push(row("sb_site", record, rev, json!({"added_by": caller.added_by, "updated_at_ms": now_ms, "rev": rev + 1})));
            }
            Some(_) => {}
        }
    }
    if let Some(used) = used {
        rows.push(row("sb_meta", budget::day_key(&caller.added_by, caller.verified, day), used.rev, json!({
            "kind": "toolbox_day", "actor": caller.added_by, "verified": caller.verified, "day": day, "sources_added": used.sources_added + 1, "rev": used.rev + 1, "updated_at_ms": now_ms,
        })));
    }
    check_chunk_bytes(&entries)?;
    let expected = rows.iter().map(|r| (r["key"].as_str().unwrap_or_default().to_owned(), r["expected_rev"].as_u64().unwrap_or(0))).collect();
    Ok((PlanOutcome::Planned(WritePlan { entries, commit_sql: TOOLBOX_COMMIT_SQL, params: json!({"rows": rows}), expected }), answer))
}

/// `sourcebook.source.add {subject_id, link, kind, note?}`.
pub fn source_add(port: &dyn StorePort, host: &dyn SyncHost, input: &Value, window: bool, cancel: &CancelFlag, now_ms: i64) -> Result<Value, SbError> {
    let subject_id = subject_id_of(input, "subject_id")?;
    let kind = input.get("kind").and_then(Value::as_str).ok_or_else(|| SbError::invalid_input(BAD_KIND))?;
    let link = input.get("link").and_then(Value::as_str).ok_or_else(|| SbError::invalid_input(BAD_LINK))?;
    let parsed = parse_link(kind, link)?;
    let note = match input.get("note") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if text.chars().count() <= MAX_NOTE_CHARS => Some(text.as_str()).filter(|t| !t.is_empty()),
        Some(_) => return Err(SbError::invalid_input(BAD_NOTE)),
    };
    let (actor, verified) = host.actor();
    let caller = Caller::of(&actor, verified, window)?;
    let mut answer = None;
    let mut plan = || -> Result<PlanOutcome, SbError> {
        let (outcome, planned) = plan_add(port, &subject_id, &parsed, note, &caller, now_ms, &save_context(host, now_ms))?;
        answer = Some(planned);
        Ok(outcome)
    };
    host.save(SOURCE_ADD, 1, cancel, &mut plan)?;
    Ok(json!(answer.unwrap_or_default()))
}

pub fn finding(port: &dyn StorePort, input: &Value, caller: &Caller, now: i64) -> Result<Value, SbError> {
    use voxvulgi_kernel::ErrorCode;
    let mut observation = voxvulgi_subjects::site::finding(input)?;
    let site = input["site_key"].as_str().ok_or_else(|| SbError::invalid_input("Send site_key."))?;
    let key = site_record_key(site);
    let query = "SELECT rev, findings_json FROM type::record('sb_site', $key) WHERE site_key = $site;";
    let saved = read_at::<Vec<Value>>(port, query, json!({"key":key,"site":site}),0)?.pop()
        .ok_or_else(|| SbError::new(ErrorCode::NotFound,"Add a source for this site first."))?;
    let rev = saved["rev"].as_u64().unwrap_or(0);
    let mut entries = crate::list::findings(saved["findings_json"].as_str())?;
    observation["actor"] = json!(caller.added_by);
    observation["verified"] = json!(caller.verified);
    for entry in &entries {
        observation["checked_at_ms"] = entry["checked_at_ms"].clone();
        if *entry == observation {
            return Ok(json!({"site_key":site,"revision":rev,"created":false}));
        }
    }
    let conflict = || SbError::new(ErrorCode::RevConflict,"Read sites again and use its current revision.");
    if input["revision"].as_u64() != Some(rev) { return Err(conflict()); }
    observation["checked_at_ms"] = json!(now);
    entries.push(observation);
    let raw = json!(entries).to_string();
    if raw.len() > 32768 { return Err(SbError::invalid_input("Site observations exceed 32 KiB. Existing entries are unchanged.")); }
    let update = row("sb_site",key,rev,json!({"rev":rev+1,"updated_at_ms":now,"findings_json":raw}));
    let result = port.commit(TOOLBOX_COMMIT_SQL,json!({"rows":[update]}))?;
    if result.last() != Some(&json!([rev])) { return Err(conflict()); }
    Ok(json!({"site_key":site,"revision":rev+1,"created":true}))
}
