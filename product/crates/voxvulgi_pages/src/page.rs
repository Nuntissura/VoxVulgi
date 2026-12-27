//! `sourcebook.page.read` (VV-0373-POLICY-009, -010, -015; VV-0373-TD-010, -012): VoxVulgi reads
//! one web page through its own paced client and answers the page's picture links and outbound
//! links. One call is at most one page: no link is followed here, and what the page says comes
//! back only as data in named fields.
//!
//! The page is requested through the installed fetch port ([`crate::Tools`]: host gate pacing, address guard,
//! refused domains, challenge scan, no cookie, no automatic redirect) and read by the engine's
//! picture-link extractors, which the host hands in as a function. A read is kept in `sb_page` by
//! its normalised link; a call inside the cache age answers from that row and requests nothing.
//! Every call that sent a request writes one `sb_visit` row, updates the site's `sb_site` row and
//! counts one unit of the caller's `pages` day budget, all in one commit after the request (no
//! request runs inside a store transaction); a commit that conflicts with another writer is sent
//! again. None of these rows is journaled: they are derived bookkeeping, rebuilt by reading again.

use std::collections::BTreeSet;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use voxvulgi_budget::input::{no_subject, site_record_key, BAD_LINK, LONG_LINK, MAX_LINK_CHARS};
use voxvulgi_budget::{Caller, MAX_IN_FLIGHT, PAGES, PAGES_A_DAY, SITE_PAGES_A_DAY};
use voxvulgi_kernel::domains::{provider_sentence, refused_domain};
use voxvulgi_kernel::fetch::{fetch_paused, FetchFailure, PageContent, PageRead, SkipReason, StopReason, PAUSED, REDIRECT_OTHER_HOST};
use voxvulgi_kernel::store_ext::read_at;
use voxvulgi_kernel::text::{text, text_leaves};
use voxvulgi_kernel::{CancelFlag, ErrorCode, SbError, StoreError, StorePort};
use voxvulgi_subjects::profile::{added_link, site_key, source_key};
use voxvulgi_subjects::reads;

use crate::{Asker, Tools, PAGE_READ_ROW, RECORD_LOST};

/// The cache age when the call names none: 7 days.
pub const DEFAULT_MAX_AGE_S: u64 = 604_800;
/// At most this many pictures and links in one answer and one cache row.
pub const MAX_PICTURES: usize = 200;
pub const MAX_LINKS: usize = 200;
/// A title, an alt text and a link text are cut to this many characters.
pub const MAX_TEXT_CHARS: usize = 300;
/// How long a read waits for its turn at a host before each request (the pace after the previous
/// request there, or a request still running) before it answers BUSY. A redirect on the site is a
/// new request with a wait of its own.
pub const TURN_WAIT_MS: u64 = 5_000;
/// How often the bookkeeping commit is sent again when another writer's change conflicts with it.
pub const COMMIT_TRIES: u32 = 6;

pub const NOT_READ: &str = "Not read yet.";
pub const NO_PAGE: &str = "The page does not exist.";
pub const LIVE_OFF: &str = "Reading real sites is not switched on yet.";
pub const NO_EVENT: &str = "No such event exists; look the event up again.";
pub const BAD_EVENT: &str = "Send event_id as 64 hex characters, as the calendar and the lookup give it.";
pub const BAD_MAX_AGE: &str = "max_age_s is a whole number of seconds; 0 reads the page again.";
pub const BAD_CACHE_ONLY: &str = "cache_only is true or false.";
pub const CANCELLED: &str = "The read was cancelled while it waited for its turn at the site.";
pub const NOT_HER_EVENT: &str = "This event is not an event of this subject or of one of her groups; send one of the subject's events, or leave event_id out.";
pub const NOT_A_PAGE: &str = "This link is not a web page; give the link of a page.";
pub const TOO_LARGE: &str = "The page is too large for VoxVulgi to read.";
pub const OTHER_SITE: &str = "The page redirects to another site; VoxVulgi did not follow it.";
pub const NO_FOLLOW: &str = "The page redirects where VoxVulgi does not follow (another site, too many redirects, or a link that is not http or https).";
pub const REFUSED_TARGET: &str = "The page redirects to a site or an address VoxVulgi does not fetch; VoxVulgi did not follow it.";
pub const OWN_RECORDS: &str = "VoxVulgi could not read or save its own records for this read; nothing more was requested. Try again later.";
pub const NOT_RECORDED: &str = "VoxVulgi asked the site, but the library store did not take the record of it, so the page was not kept. Ask again.";
pub const BEING_READ: &str = "This page is being read right now; ask again in a few seconds.";
pub const DISK_LOW: &str = "VoxVulgi's disk is too full to read pages; tell the operator.";
/// The store answered slowly: it may have taken the record after all.
pub const MAYBE_RECORDED: &str = "VoxVulgi asked the site, but the library store answered too slowly to say whether it kept the page. Ask again: if the page was kept, the answer comes from VoxVulgi's copy.";

/// The cache row by its page key.
pub const READ_PAGE_SQL: &str = "SELECT page_key, url, final_url, site_key, fetched_at_ms, status, title, pictures, links, next_link, truncated FROM $keys.map(|$k| type::record('sb_page', $k)) WHERE page_key != NONE;";
/// An active event by its id (the calendar's table; read only): a deleted or merged event is none.
pub const READ_EVENT_SQL: &str = "SELECT VALUE event_id FROM $keys.map(|$k| type::record('sb_event', $k)) WHERE event_id != NONE AND state = 'active';";
/// The subjects an event is about (the calendar's derived rows; read only).
pub const EVENT_SUBJECTS_SQL: &str = "SELECT VALUE subject_id FROM sb_event_subject WHERE event_id = $e AND state = 'active' AND linked = true;";
/// Which of the links VoxVulgi captured before: one lookup per link on `idx_sb_fetched_link`
/// (`sb_fetched.picture_link`), never a scan. The links are sent guarded.
pub const KNOWN_LINKS_SQL: &str = "RETURN array::flatten($links.map(|$l| (SELECT VALUE picture_link FROM sb_fetched WHERE picture_link = string::slice($l, 1) AND state IN ['stored', 'registered', 'second_find'] LIMIT 1)));";
/// The bookkeeping of one read that sent a request, in one commit: the cache row (for a page that
/// was read), the visit, the site's counters and state, and the caller's day counter. Counters are
/// added in the statement, so two reads at once both count. Nothing is deleted.
pub const PAGE_COMMIT_SQL: &str = concat!(
    "IF type::is_object($page) { UPSERT type::record('sb_page', $page.key) MERGE ",
    voxvulgi_kernel::text_merge!("$page.fields", "$page.text"),
    " RETURN NONE; };\nUPSERT type::record('sb_visit', $visit.key) CONTENT ",
    voxvulgi_kernel::text_merge!("$visit.fields", "$visit.text"),
    " RETURN NONE;\nUPSERT type::record('sb_site', $site.key) SET site_key = string::slice($site.site_key, 1), state = $site.state ?? state ?? 'not_tried', ",
    "first_visit_ms = first_visit_ms ?? $now, last_visit_ms = $now, pages = (pages ?? 0) + 1, pictures_new = pictures_new ?? 0, pictures_known = pictures_known ?? 0, ",
    "created_at_ms = created_at_ms ?? $now, updated_at_ms = $now, rev = (rev ?? 0) + 1 RETURN NONE;\n",
    "IF type::is_object($day) { UPSERT type::record('sb_meta', $day.key) SET kind = 'toolbox_day', actor = string::slice($day.actor, 1), verified = $day.verified, day = $day.day, ",
    "pages = (pages ?? 0) + 1, rev = (rev ?? 0) + 1, updated_at_ms = $now RETURN NONE; ",
    "UPSERT type::record('sb_meta', $day.site_day) SET kind = 'toolbox_site_day', site_key = string::slice($site.site_key, 1), day = $day.day, ",
    "pages = (pages ?? 0) + 1, rev = (rev ?? 0) + 1, updated_at_ms = $now RETURN NONE; };"
);

/// How many of a visit's pictures VoxVulgi held before, written after the visit itself.
pub const VISIT_KNOWN_SQL: &str = "UPDATE type::record('sb_visit', $key) SET pictures_known = $known RETURN NONE;";

/// The limits of one read (tests lower them).
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub pages_a_day: u64,
    pub turn_wait_ms: u64,
    /// The reads one caller may have running at once.
    pub max_in_flight: u64,
    /// Agents' reads at one site in a day, all callers together.
    pub site_pages_a_day: u64,
}

impl Limits {
    pub const DEFAULT: Limits = Limits { pages_a_day: PAGES_A_DAY, turn_wait_ms: TURN_WAIT_MS, max_in_flight: MAX_IN_FLIGHT, site_pages_a_day: SITE_PAGES_A_DAY };
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Picture {
    pub picture_link: String,
    pub full_size_link: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub alt: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Link {
    pub url: String,
    pub text: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Truncated {
    pub pictures: bool,
    pub links: bool,
}

/// One `sb_page` row: a page as VoxVulgi last read it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PageRow {
    pub page_key: String,
    /// The normalised link that was requested.
    pub url: String,
    /// The link the page came from when that is another link (a redirect on the site); the
    /// page's relative links were read against it.
    pub final_url: Option<String>,
    pub site_key: String,
    pub fetched_at_ms: i64,
    pub status: u16,
    pub title: String,
    pub pictures: Vec<Picture>,
    pub links: Vec<Link>,
    pub next_link: Option<String>,
    pub truncated: Truncated,
}

/// A text of a page for an answer: at most [`MAX_TEXT_CHARS`] characters, a control character
/// (a tab or a line break inside an alt text, any other) as a space.
fn cut(text: &str) -> String {
    text.chars().take(MAX_TEXT_CHARS).map(|c| if c.is_control() { ' ' } else { c }).collect()
}

fn fits(link: &str) -> bool {
    !link.is_empty() && link.chars().count() <= MAX_LINK_CHARS
}

impl PageRow {
    /// A read page under the caps: at most [`MAX_PICTURES`] pictures and [`MAX_LINKS`] links
    /// (`truncated` says which list lost entries), texts cut to [`MAX_TEXT_CHARS`], and no link
    /// longer than a link may be.
    ///
    /// `final_url`: the link the page came from when the read was redirected on the site (none:
    /// one request left, so the link is the one asked for, however the fetch client writes it).
    pub fn capped(page_key: &str, url: &str, final_url: Option<&str>, site_key: &str, fetched_at_ms: i64, status: u16, content: PageContent) -> PageRow {
        let (found_pictures, found_links) = (content.pictures.len(), content.links.len());
        let pictures: Vec<Picture> = content.pictures.into_iter().filter(|p| fits(&p.picture_link)).take(MAX_PICTURES)
            .map(|p| Picture { picture_link: p.picture_link, full_size_link: p.full_size_link.filter(|l| fits(l)), width: p.width, height: p.height, alt: cut(&p.alt) }).collect();
        let links: Vec<Link> = content.links.into_iter().filter(|l| fits(&l.url)).take(MAX_LINKS).map(|l| Link { url: l.url, text: cut(&l.text) }).collect();
        PageRow {
            page_key: page_key.to_owned(), url: url.to_owned(), final_url: final_url.filter(|f| *f != url && fits(f)).map(str::to_owned), site_key: site_key.to_owned(), fetched_at_ms, status, title: cut(&content.title),
            truncated: Truncated { pictures: pictures.len() < found_pictures, links: links.len() < found_links },
            pictures, links, next_link: content.next_link.filter(|l| fits(l)),
        }
    }

    /// The row as the commit takes it: every text of the page (links included) guarded, numbers as they are.
    fn commit_row(&self, now_ms: i64) -> Value {
        json!({
            "key": self.page_key,
            "fields": {"page_key": self.page_key, "fetched_at_ms": self.fetched_at_ms, "status": self.status, "truncated": self.truncated, "updated_at_ms": now_ms},
            "text": text_leaves(&json!({"url": self.url, "final_url": self.final_url, "site_key": self.site_key, "title": self.title, "pictures": self.pictures, "links": self.links, "next_link": self.next_link})),
        })
    }
}

/// Which of a page's picture links (own or full-size) VoxVulgi captured before.
fn known_links(port: &dyn StorePort, row: &PageRow) -> Result<BTreeSet<String>, SbError> {
    let links: BTreeSet<&str> = row.pictures.iter().flat_map(|p| std::iter::once(p.picture_link.as_str()).chain(p.full_size_link.as_deref())).collect();
    if links.is_empty() {
        return Ok(BTreeSet::new());
    }
    let guarded: Vec<Value> = links.into_iter().map(text).collect();
    Ok(read_at::<Vec<String>>(port, KNOWN_LINKS_SQL, json!({ "links": guarded }), 0)?.into_iter().collect())
}

fn is_known(picture: &Picture, known: &BTreeSet<String>) -> bool {
    known.contains(&picture.picture_link) || picture.full_size_link.as_ref().is_some_and(|l| known.contains(l))
}

// Rank only links the page supplied. Keep this on the answer side so pages
// cached before these two patterns were known get the same ordering.
fn article_pictures(row: &PageRow) -> Vec<&Picture> {
    let mut pictures: Vec<_> = row.pictures.iter().collect();
    let url = row.final_url.as_deref().unwrap_or(&row.url);
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if let Some(path) = url.strip_prefix("https://www.starnewskorea.com/") {
        let parts: Vec<_> = path.trim_end_matches('/').split('/').collect();
        let [.., year, month, day, id] = parts.as_slice() else { return pictures };
        if id.len() != 19 || !digits(id) || year.len() != 4 || month.len() != 2 || day.len() != 2
            || !id.starts_with(&format!("{year}{month}{day}")) { return pictures; }
        let file = format!("21/{year}/{month}/{id}_");
        pictures.sort_by_key(|p| {
            let Some(path) = p.picture_link.strip_prefix("https://image.starnewskorea.com/") else { return 2 };
            let (rank, path) = path.strip_prefix("i/o-1200/").map_or((0, path), |p| (1, p));
            if path.strip_prefix(&file).and_then(|s| s.strip_suffix(".jpg")).is_some_and(digits) { rank } else { 2 }
        });
    } else if url.strip_prefix("https://kstyle.com/article.ksn?articleNo=").is_some_and(digits) {
        let paired: BTreeSet<_> = row.pictures.iter().filter_map(|p| p.picture_link.strip_suffix("/r.580x0")).collect();
        pictures.sort_by_key(|p| {
            let url = p.picture_link.as_str();
            let digest = url.strip_prefix("https://cdn.livedoor.jp/kstyle/").and_then(|s| s.strip_suffix(".jpg"));
            !(paired.contains(url) && digest.is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())))
        });
    }
    pictures
}

/// The answer of `sourcebook.page.read` for a row. `known` is null for every picture when the
/// lookup did not answer (the page is answered all the same).
fn answer(row: &PageRow, known: Option<&BTreeSet<String>>, from_cache: bool) -> Value {
    let pictures: Vec<Value> = article_pictures(row).into_iter().map(|p| json!({
        "picture_link": p.picture_link, "full_size_link": p.full_size_link, "width": p.width, "height": p.height, "alt": p.alt, "known": known.map(|k| is_known(p, k)),
    })).collect();
    json!({
        "page_key": row.page_key, "url": row.url, "final_url": row.final_url, "from_cache": from_cache, "fetched_at_ms": row.fetched_at_ms, "status": row.status, "title": row.title,
        "pictures": pictures, "links": row.links, "next_link": row.next_link, "truncated": row.truncated,
    })
}

/// How a read that got no page ends: the refusal, the visit's outcome word and the site's new
/// state (none: the state stays).
struct Ended {
    error: SbError,
    outcome: &'static str,
    state: Option<&'static str>,
}

fn ended(code: ErrorCode, sentence: impl Into<String>, outcome: &'static str, state: Option<&'static str>) -> Ended {
    Ended { error: SbError::new(code, sentence), outcome, state }
}

fn wait_of(wake_at_ms: Option<i64>, now_ms: i64) -> Option<u64> {
    wake_at_ms.map(|at| u64::try_from(at.saturating_sub(now_ms)).unwrap_or(0))
}

/// The refusal of a read whose request the port refused or the site did not answer with a page.
/// Every sentence is VoxVulgi's own or the gate's own about its pacing: no text the site chose
/// (a redirect target, a header), no rule id and no store error text.
fn refusal(read: &PageRead, failure: &FetchFailure, site: &str, now_ms: i64, cancelled: bool) -> Ended {
    let asked = read.requests > 0;
    match failure {
        FetchFailure::Skip { reason: SkipReason::NotFound, .. } => ended(ErrorCode::NotFound, NO_PAGE, "not_found", Some("ok")),
        FetchFailure::Skip { reason: SkipReason::TooLarge, .. } => ended(ErrorCode::TooLarge, TOO_LARGE, "error", Some("ok")),
        FetchFailure::Skip { reason: SkipReason::HostRefused | SkipReason::AddressRefused, .. } => ended(ErrorCode::NotPermitted, REFUSED_TARGET, "refused", None),
        // the fetch client could not read the link at all: nothing left, and asking again cannot help
        FetchFailure::Skip { .. } if !asked => ended(ErrorCode::InvalidInput, BAD_LINK, "error", None),
        FetchFailure::Skip { sentence, .. } => {
            let mut end = ended(ErrorCode::Busy, format!("{} Try again later.", sentence.trim_end()), "error", None);
            end.error = end.error.with_retry_after(60_000);
            end
        }
        FetchFailure::Stop(stop) => match stop.reason {
            StopReason::Paused => ended(ErrorCode::NotReady, PAUSED, "refused", None),
            StopReason::DiskLow => ended(ErrorCode::NotReady, DISK_LOW, "refused", None),
            StopReason::AddressRefused if !asked => ended(ErrorCode::NotPermitted, LIVE_OFF, "refused", None),
            StopReason::AddressRefused => ended(ErrorCode::NotPermitted, REFUSED_TARGET, "refused", None),
            StopReason::RedirectRefused => ended(ErrorCode::NotPermitted, if stop.sentence.contains(REDIRECT_OTHER_HOST) { OTHER_SITE } else { NO_FOLLOW }, "refused", None),
            StopReason::RateLimited | StopReason::DailyLimit | StopReason::Blocked => {
                let (outcome, state) = if stop.reason == StopReason::Blocked { ("blocked", "refused") } else { ("rate_limited", "waiting") };
                let sentence = stop.sentence.replace("; the job stopped.", "; VoxVulgi stopped reading there.");
                match wait_of(stop.wake_at_ms, now_ms) {
                    Some(wait) => Ended { error: SbError::new(ErrorCode::Busy, sentence).with_retry_after(wait), outcome, state: Some(state) },
                    None => ended(ErrorCode::NotPermitted, sentence, outcome, Some(state)),
                }
            }
            // the gate answered the read's own give-up (also before a later hop of a redirect on the site)
            StopReason::Failed if cancelled => ended(ErrorCode::Cancelled, CANCELLED, "error", None),
            StopReason::Failed if read.waited_out => Ended {
                error: SbError::new(ErrorCode::Busy, format!("VoxVulgi is still waiting for its turn at {site}; try again in a few seconds.")).with_retry_after(3_000),
                outcome: "error", state: None,
            },
            _ => ended(ErrorCode::StoreRefused, OWN_RECORDS, "error", None),
        },
    }
}

/// HTML by the content type; an answer without one is read as HTML (the crawl's rule).
fn is_html(content_type: &str) -> bool {
    let lower = content_type.to_ascii_lowercase();
    lower.trim().is_empty() || lower.contains("text/html") || lower.contains("application/xhtml")
}

/// The media type of a Content-Type header when it is a plain one (letters, digits, `/`, `+`,
/// `-`, `.`, at most 60 characters); nothing else of what the site sent is ever printed.
fn media_type(content_type: &str) -> Option<String> {
    let kind = content_type.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    let plain = !kind.is_empty() && kind.len() <= 60 && kind.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'/' | b'+' | b'-' | b'.'));
    plain.then_some(kind)
}

fn not_a_page(content_type: &str) -> String {
    match media_type(content_type) {
        Some(kind) => format!("This link is not a web page (it answered {kind}); give the link of a page."),
        None => NOT_A_PAGE.to_owned(),
    }
}

/// Sends a commit; a conflict with another writer's change is sent again, at most
/// [`COMMIT_TRIES`] times with a short pause (the whole commit is one transaction, so a
/// conflicted one wrote nothing).
pub fn commit_retrying(port: &dyn StorePort, sql: &str, params: &Value) -> Result<(), SbError> {
    let mut tries = 1;
    loop {
        match port.commit(sql, params.clone()) {
            Ok(_) => return Ok(()),
            Err(StoreError::Conflict) if tries < COMMIT_TRIES => {
                std::thread::sleep(Duration::from_millis(20 * u64::from(tries)));
                tries += 1;
            }
            Err(error) => return Err(error.into()),
        }
    }
}

/// What one request-sending read is filed under.
struct Filing<'a> {
    caller: &'a Caller,
    subject_id: Option<&'a str>,
    event_id: Option<&'a str>,
    branch: &'a str,
    site: &'a str,
    page_key: &'a str,
    now_ms: i64,
}

/// What one request-sending read writes: the cache row for a read page, the visit, the site and
/// (for a metered caller) the day counter. Answers the visit's id. The visit of a read page says
/// how many of its pictures were known only after the lookup that follows (null until then).
fn record(port: &dyn StorePort, asker: &Asker<'_>, filing: &Filing<'_>, page: Option<&PageRow>, outcome: &str, state: Option<&str>) -> Result<String, SbError> {
    let (caller, site, now_ms) = (filing.caller, filing.site, filing.now_ms);
    let visit_id = (asker.new_id)();
    let visit = json!({
        "key": visit_id,
        "fields": {"visit_id": visit_id, "at_ms": now_ms, "verified": caller.verified, "subject_id": filing.subject_id, "event_id": filing.event_id, "kind": "page", "page_key": filing.page_key,
            "pictures_seen": page.map_or(0, |row| row.pictures.len()), "pictures_new": 0, "pictures_known": if page.is_some() { Value::Null } else { json!(0) }, "outcome": outcome},
        "text": {"actor": text(&caller.added_by), "branch": text(filing.branch), "site_key": text(site)},
    });
    // an agent's read counts in the caller's day row and in the site's (all agents together); the window's in neither
    let day = if caller.window { Value::Null } else {
        let day = voxvulgi_budget::utc_day(now_ms);
        json!({"key": voxvulgi_budget::day_key(&caller.added_by, caller.verified, day), "site_day": voxvulgi_budget::site_day_key(site, day), "actor": text(&caller.added_by), "verified": caller.verified, "day": day})
    };
    let params = json!({
        "page": page.map(|row| row.commit_row(now_ms)), "visit": visit,
        "site": {"key": site_record_key(site), "site_key": text(site), "state": state}, "day": day, "now": now_ms,
    });
    commit_retrying(port, PAGE_COMMIT_SQL, &params)?;
    Ok(visit_id)
}

fn cached(port: &dyn StorePort, page_key: &str) -> Result<Option<PageRow>, SbError> {
    Ok(read_at::<Vec<PageRow>>(port, READ_PAGE_SQL, json!({"keys": [page_key]}), 0)?.into_iter().next())
}

/// The subject and the event a read is for: an active subject (a removed or merged one is refused
/// like an unknown one), an active event (a deleted or merged one is refused like an unknown one),
/// and, when both are sent, an event that is about the subject or about one of the groups she is
/// a member of.
pub fn filed_for(port: &dyn StorePort, subject_id: Option<&str>, event_id: Option<&str>) -> Result<(), SbError> {
    if let Some(id) = subject_id {
        reads::subject_row(port, id)?.filter(|subject| subject.is_active()).ok_or_else(no_subject)?;
    }
    let Some(event) = event_id else { return Ok(()) };
    if read_at::<Vec<Value>>(port, READ_EVENT_SQL, json!({"keys": [event]}), 0)?.is_empty() {
        return Err(SbError::new(ErrorCode::NotFound, NO_EVENT));
    }
    let Some(subject) = subject_id else { return Ok(()) };
    let about: BTreeSet<String> = read_at::<Vec<Value>>(port, EVENT_SUBJECTS_SQL, json!({"e": event}), 0)?.iter().filter_map(Value::as_str).map(str::to_ascii_lowercase).collect();
    if about.contains(subject) || reads::groups_of(port, subject)?.iter().any(|member| about.contains(&member.group_id.to_ascii_lowercase())) {
        Ok(())
    } else {
        Err(SbError::invalid_input(NOT_HER_EVENT))
    }
}

/// `sourcebook.page.read {url, subject_id?, event_id?, max_age_s?, cache_only?}`.
pub fn read(port: &dyn StorePort, asker: &Asker<'_>, input: &Value, cancel: &CancelFlag, tools: &Tools<'_>, now_ms: i64, limits: &Limits) -> Result<Value, SbError> {
    let raw = input.get("url").and_then(Value::as_str).map(str::trim).ok_or_else(|| SbError::invalid_input(BAD_LINK))?;
    if raw.chars().count() > MAX_LINK_CHARS {
        return Err(SbError::invalid_input(LONG_LINK));
    }
    // one reading of the host: a link whose host the fetch client would read another way is refused here
    let link = added_link("page", raw).ok_or_else(|| SbError::invalid_input(BAD_LINK))?;
    let url = link.link["page:".len()..].to_owned();
    let site = site_key(&url).ok_or_else(|| SbError::invalid_input(BAD_LINK))?;
    let host_name = site.split(':').next().unwrap_or_default();
    if let Some(pointer) = refused_domain(host_name) {
        return Err(SbError::invalid_input(provider_sentence(host_name, pointer)));
    }
    let max_age_s = match input.get("max_age_s") {
        None | Some(Value::Null) => DEFAULT_MAX_AGE_S,
        Some(value) => value.as_u64().ok_or_else(|| SbError::invalid_input(BAD_MAX_AGE))?,
    };
    let cache_only = match input.get("cache_only") {
        None | Some(Value::Null) => false,
        Some(value) => value.as_bool().ok_or_else(|| SbError::invalid_input(BAD_CACHE_ONLY))?,
    };
    let subject_id = match input.get("subject_id").filter(|s| !s.is_null()) {
        None => None,
        Some(_) => Some(voxvulgi_subjects::subject_id_input(input, "subject_id")?),
    };
    // an event id is the calendar's: 64 lowercase hex characters
    let event_id = match input.get("event_id").filter(|e| !e.is_null()) {
        None => None,
        Some(id) => Some(id.as_str().map(str::trim).filter(|t| t.len() == 64 && t.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))).ok_or_else(|| SbError::invalid_input(BAD_EVENT))?.to_owned()),
    };
    let caller = Caller::of(asker.actor, asker.verified, asker.window)?;
    filed_for(port, subject_id.as_deref(), event_id.as_deref())?;
    let page_key = source_key(&link.link);
    // Reserve before looking up the page so another fetch cannot finish between a miss and the hold.
    // A cached answer is still available while another caller refreshes it.
    let hold = if cache_only { None } else { voxvulgi_budget::hold_page(port, &page_key) };
    let row = cached(port, &page_key)?;
    let fresh = |row: &PageRow| cache_only || (max_age_s > 0 && now_ms.saturating_sub(row.fetched_at_ms) < i64::try_from(max_age_s.saturating_mul(1_000)).unwrap_or(i64::MAX));
    match row {
        Some(row) if fresh(&row) => return Ok(answer(&row, known_links(port, &row).ok().as_ref(), true)),
        _ if cache_only => return Err(SbError::new(ErrorCode::NotFound, NOT_READ)),
        _ => {}
    }
    let _page = hold.ok_or_else(|| SbError::new(ErrorCode::Busy, BEING_READ).with_retry_after(voxvulgi_budget::HELD_RETRY_MS))?;
    if fetch_paused(port)? {
        return Err(SbError::new(ErrorCode::NotReady, PAUSED));
    }
    // a request would leave from here on: normal mode and saves on, as a fetch start asks
    (tools.ready)()?;
    let fetch = tools.fetch.ok_or_else(|| SbError::new(ErrorCode::NotPermitted, LIVE_OFF))?;
    // a metered caller: at most `max_in_flight` reads at once, one unit of its day and one of the site's day held while this one runs
    let unit = if caller.window { None } else { Some(voxvulgi_budget::reserve(port, &caller.added_by, caller.verified, PAGES, limits.pages_a_day, limits.max_in_flight, now_ms)?) };
    let site_unit = if caller.window { None } else { Some(voxvulgi_budget::reserve_site(port, &site, limits.site_pages_a_day, now_ms)?) };
    let got = fetch.read_page(&url, limits.turn_wait_ms, &|| cancel.is_cancelled());
    let filing = Filing { branch: input.get("branch").and_then(Value::as_str).unwrap_or(&site), caller: &caller, subject_id: subject_id.as_deref(), event_id: event_id.as_deref(), site: &site, page_key: &page_key, now_ms };
    let counted = || {
        if let Some(unit) = &unit { unit.counted() }
        if let Some(unit) = &site_unit { unit.counted() }
    };
    // one trace row per read that sent a request (no link, no page text)
    let traced = |outcome: &str, status: Option<u16>| (tools.trace)(PAGE_READ_ROW, json!({"site_key": site, "page_key": page_key, "outcome": outcome, "requests": got.requests, "status": status, "verified_seat": caller.verified && !caller.window}));
    // a request that left and has no record: the diagnostics trace says so (no link, no page text)
    let lost = |outcome: &str, error: &SbError| (tools.trace)(RECORD_LOST, json!({"site_key": site, "page_key": page_key, "outcome": outcome, "requests": got.requests, "code": error.code.as_str()}));
    let end = match &got.result {
        Ok(reply) if is_html(&reply.content_type) => {
            let html = crate::decode::decode(&reply.content_type, &reply.body);
            let content = (tools.extract)(&html, &reply.url);
            // The captcha widget (the crawl's rule, decided to stay so): with no picture and no link the answer is a
            // refusal, which the fetch port tells the host gate (the site then waits); with a picture or a link it
            // stays a page, also when the link is only a "Privacy" link.
            let captcha = reply.widget_marker.then(|| fetch.page_seen("", &reply.url, content.pictures.len(), content.links.len(), false, true).err()).flatten();
            // relative links are read against the link the page came from; it is answered as final_url only after a redirect
            let row = PageRow::capped(&page_key, &url, Some(reply.url.as_str()).filter(|_| got.requests > 1), &site, now_ms, reply.status, content);
            if let Some(failure) = captcha {
                // not a page to keep, and the site is not fine
                refusal(&got, &failure, &site, voxvulgi_budget::clock::now_ms(), false)
            } else {
                traced("ok", Some(reply.status));
                // the record first: a request that left always leaves its visit and its unit
                let visit_id = record(port, asker, &filing, Some(&row), "ok", Some("ok")).map_err(|error| {
                    lost("ok", &error);
                    // a slow store may have kept the record after all
                    SbError::new(error.code, if error.code == ErrorCode::StoreSlow { MAYBE_RECORDED } else { NOT_RECORDED })
                })?;
                counted();
                let known = known_links(port, &row).ok();
                if let Some(known) = &known {
                    let held = row.pictures.iter().filter(|p| is_known(p, known)).count();
                    let _ = commit_retrying(port, VISIT_KNOWN_SQL, &json!({"key": visit_id, "known": held}));
                }
                return Ok(answer(&row, known.as_ref(), false));
            }
        }
        Ok(reply) => ended(ErrorCode::InvalidInput, not_a_page(&reply.content_type), "error", Some("ok")),
        Err(failure) => refusal(&got, failure, &site, voxvulgi_budget::clock::now_ms(), cancel.is_cancelled()),
    };
    // the refusal stands whatever the store says about its record
    if got.requests > 0 {
        traced(end.outcome, got.result.as_ref().map_or(got.status, |reply| Some(reply.status)));
        match record(port, asker, &filing, None, end.outcome, end.state) {
            Ok(_) => counted(),
            Err(error) => lost(end.outcome, &error),
        }
    }
    Err(end.error)
}
