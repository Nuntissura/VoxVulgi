//! The Fetcher: `voxvulgi_kernel::fetch::FetchPort` over the guard, the gate, the client and the fixes (decisions
//! http-client, guard, host-gate, fixes, limits, client-name; VV-0367-TD-023 to TD-034). One Fetcher per process.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use host_pacing_gate::{Clock, Gate, Refused, SystemClock};
use serde_json::{json, Value};
use url::Url;
use voxvulgi_kernel::fetch::{fetch_paused, FetchFailure, FetchPort, FetchReply, FetchStop, PageRead, RequestKind, SkipReason, StopReason, PAUSED, REDIRECT_OTHER_HOST};
use voxvulgi_kernel::{ErrorCode, SbError, StorePort};

use crate::challenge::{self, WINDOW};
use crate::guard::{AddressPolicy, GuardRefusal, GuardedResolver};
use crate::pace::{gate_config, SbHostStore, PAGE, PICTURE};
use crate::slot::{JobSlot, SlotGuard};
use crate::{client, commands, picture, rules};
use crate::{FetchConfig, StartCheck, DATA_DISK_STOP, DB_DISK_STOP, NESTED_HTML_BYTES, PAGE_BYTES, PICTURE_BYTES, REDIRECT_HOPS};

mod escalation;
pub mod search;

const START_PAGE_EMPTY: &str = "The site's start page held nothing VoxVulgi could read; it was not counted as empty.";
const LIVE_OFF: &str = "Live fetching is off in this version; only this profile's fixture hosts can be fetched.";

type Trace = Arc<dyn Fn(&str, Value) + Send + Sync>;

/// What a single page read adds to a fetch: the count of GETs that left, and the turn wait before each hop.
struct Single {
    sent: Cell<u32>,
    waited_out: Cell<bool>,
    turn_wait: Duration,
}

#[derive(Default)]
struct JobStats {
    started: Option<Instant>,
    pages: u64,
    skipped: BTreeMap<String, u64>,
    stop_status: Option<u16>,
}

pub struct Fetcher {
    config: FetchConfig,
    name: String,
    precheck: GuardedResolver,
    agent: ureq::Agent,
    store: Arc<dyn StorePort + Send + Sync>,
    gate: Gate,
    clock: Arc<dyn Clock>,
    slot: Arc<JobSlot>,
    held: Mutex<HashMap<String, SlotGuard>>,
    jobs: Mutex<HashMap<String, JobStats>>,
    trace: Trace,
}

fn skip(reason: SkipReason, sentence: impl Into<String>) -> FetchFailure {
    FetchFailure::Skip { reason, sentence: sentence.into() }
}

fn stop(reason: StopReason, host: &str, wake_at_ms: Option<i64>, rule: Option<&str>, sentence: impl Into<String>) -> FetchFailure {
    FetchFailure::Stop(FetchStop { reason, host: host.to_string(), wake_at_ms, rule: rule.map(str::to_string), sentence: sentence.into() })
}

/// `YYYY-MM-DD HH:MM UTC` of wall milliseconds (civil-from-days, proleptic Gregorian).
pub fn utc_text(ms: i64) -> String {
    let (days, secs) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000) / 1000);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02} UTC", secs / 3600, secs % 3600 / 60)
}

/// interface.limits as JSON.
pub fn limits() -> Value {
    json!({
        "pace_per_host": "one Sourcebook request in flight; default page gap 2 s, picture 1 s; per-site gaps double on refusal up to 120 s; jitter 0 to 25 % added",
        "per_host_per_day": "2,000 pages; 5,000 pictures (UTC day)",
        "wait_after_refusal": "429 and 503 default 10 min, 403 and challenges 1 h; doubling to 1 day; Retry-After wins, clamped 1 s to 7 days",
        "redirect_hops": REDIRECT_HOPS, "page_bytes": PAGE_BYTES, "picture_bytes": PICTURE_BYTES,
        "timeouts": "global 30 s per request, resolve 10 s", "sourcebook_jobs_at_once": 1,
        "owned_image_sources": "500 sb_image_source rows", "max_pages_per_start": "1 to 200, default 20",
        "disk_stop": "data folder disk at least 25,000,000,000 bytes free; database folder disk at least 20,000,000,000 bytes free; an unknown free size counts as below (fail closed)",
        "journal": "a checkpoint after every 100 lines (so at most 100 captures) and at job end; startup repair 2,000 ms shared",
        "repair_pending_rows_per_start": 64, "fs_retry": "raw OS errors 5, 32, 33; at most 2,000 ms", "dns_answers": crate::DNS_ANSWERS,
        "fixture_origins": "1 to 4, http://127.0.0.1:<port>/ only", "nested_html_bytes": NESTED_HTML_BYTES, "save_busy_retries": 3,
    })
}

impl Fetcher {
    pub fn new(config: FetchConfig, store: Arc<dyn StorePort + Send + Sync>, trace: Arc<dyn Fn(&str, Value) + Send + Sync>) -> Result<Fetcher, String> {
        Fetcher::with_clock(config, store, trace, Arc::new(SystemClock::new()))
    }

    pub fn new_live(config: FetchConfig, store: Arc<dyn StorePort + Send + Sync>, trace: Trace) -> Result<Fetcher, String> {
        if !config.fixture_origins.is_empty() {
            return Err("A live Sourcebook profile cannot have fixture origins.".into());
        }
        Self::build(config, store, trace, Arc::new(SystemClock::new()), true)
    }

    /// `new` with an injected clock (tests use host_pacing_gate::FakeClock).
    #[doc(hidden)]
    pub fn with_clock(config: FetchConfig, store: Arc<dyn StorePort + Send + Sync>, trace: Trace, clock: Arc<dyn Clock>) -> Result<Fetcher, String> {
        Self::build(config, store, trace, clock, false)
    }

    fn build(config: FetchConfig, store: Arc<dyn StorePort + Send + Sync>, trace: Trace, clock: Arc<dyn Clock>, live: bool) -> Result<Fetcher, String> {
        let fine = |a: &SocketAddr| a.ip() == std::net::Ipv4Addr::LOCALHOST && a.port() != 0;
        if config.fixture_origins.len() > 4 || !config.fixture_origins.iter().all(fine) || config.app_version.trim().is_empty() {
            return Err("Sourcebook fixture origins must be 1 to 4 different http://127.0.0.1:<port>/ origins.".into());
        }
        let policy = AddressPolicy { permit: config.fixture_origins.clone(), names: live, public: live };
        let name = crate::client_name(&config.app_version);
        let agent = client::build_agent(GuardedResolver::new(policy.clone(), None), &name);
        let gate = Gate::with_pace(gate_config(), escalation::config(), Arc::new(SbHostStore::new(store.clone(), clock.clone())), clock.clone())?;
        let (held, jobs) = (Mutex::new(HashMap::new()), Mutex::new(HashMap::new()));
        Ok(Fetcher { config, name, precheck: GuardedResolver::new(policy, None), agent, store, gate, clock, slot: JobSlot::process(), held, jobs, trace })
    }

    /// `{live, client_name, fixture_origins, limits}` (the host adds start_served for /agent/capabilities).
    pub fn info(&self) -> Value {
        let origins: Vec<String> = self.config.fixture_origins.iter().map(|a| format!("http://{a}/")).collect();
        json!({"live": self.precheck.policy().public && self.live_allowed().is_ok(), "client_name": self.name, "fixture_origins": origins, "limits": limits()})
    }

    fn live_allowed(&self) -> Result<(), SbError> {
        if self.precheck.policy().public && !voxvulgi_kernel::fetch::live_enabled(self.store.as_ref())? {
            return Err(SbError::new(ErrorCode::NotPermitted, "Reading real sites is not switched on yet."));
        }
        Ok(())
    }

    /// The start command's own refusals in their order: input (INVALID_INPUT), a provider host (NOT_PERMITTED with
    /// the pointer), not a fixture origin (NOT_PERMITTED, live off), the operator's pause (NOT_READY, WP-0373), a
    /// wait at the host (BUSY with retry_after_ms).
    pub fn check_start(&self, url: &str) -> Result<StartCheck, SbError> {
        let url = commands::check_start_url(url)?;
        let (host, key) = (rules::host_name(&url).unwrap_or_default(), rules::host_key(&url).unwrap_or_default());
        if let Some(pointer) = rules::refused_domain(&host) {
            return Err(SbError::new(ErrorCode::NotPermitted, rules::provider_sentence(&host, pointer)));
        }
        let port = url.port_or_known_default().unwrap_or(0);
        self.live_allowed()?;
        if let Err(r) = self.precheck.check_host(url.host_str().unwrap_or_default(), port) {
            let why = if self.precheck.policy().public { format!("This address is refused (rule {}).", r.rule) } else { LIVE_OFF.into() };
            return Err(SbError::new(ErrorCode::NotPermitted, why));
        }
        if fetch_paused(self.store.as_ref())? {
            return Err(SbError::new(ErrorCode::NotReady, PAUSED));
        }
        match self.gate.check_manual(&key) {
            Ok(()) => Ok(StartCheck { url: url.to_string(), host_key: key }),
            Err(Refused::Waiting { until_ms, .. }) => {
                let wait = u64::try_from(until_ms.saturating_sub(self.clock.wall_ms())).unwrap_or(0);
                let text = format!("This site asked VoxVulgi to wait; Sourcebook may fetch there again at {}.", utc_text(until_ms));
                Err(SbError::new(ErrorCode::Busy, text).with_retry_after(wait))
            }
            Err(other) => Err(SbError::new(ErrorCode::StoreRefused, format!("Sourcebook could not read the pacing state of {key}; check Diagnostics ({other:?})."))),
        }
    }

    fn gate_refused(&self, key: &str, refused: Refused) -> FetchFailure {
        match refused {
            Refused::Waiting { until_ms, .. } => stop(StopReason::RateLimited, key, Some(until_ms), None, format!("{key} asked VoxVulgi to wait; Sourcebook may fetch there again at {}.", utc_text(until_ms))),
            Refused::DailyCap { class, until_ms } => stop(StopReason::DailyLimit, key, Some(until_ms), None, format!("Sourcebook reached today's {class} limit at {key}; it may fetch there again at {}.", utc_text(until_ms))),
            Refused::Cancelled => stop(StopReason::Failed, key, None, None, format!("The job was cancelled while it waited for its turn at {key}.")),
            Refused::Store(e) => stop(StopReason::Failed, key, None, None, format!("Sourcebook could not save the pacing state of {key}; the job stopped ({e}).")),
            Refused::UnknownClass(c) => stop(StopReason::Failed, key, None, None, format!("Sourcebook has no pacing class {c}.")),
        }
    }

    fn address_refused(kind: RequestKind, hop: usize, key: &str, r: &GuardRefusal) -> FetchFailure {
        let why = if r.rule == "live_off" { " Live fetching is off in this version." } else { "" };
        let text = format!("The address of {key} is refused (rule {}).{why}", r.rule);
        if kind == RequestKind::Page || hop > 0 {
            stop(StopReason::AddressRefused, key, None, Some(&r.rule), text)
        } else {
            skip(SkipReason::AddressRefused, text)
        }
    }

    /// One GET with every rule; the status of an answer that stopped the job comes back beside the failure.
    fn fetch(&self, raw: &str, kind: RequestKind, cancel: &dyn Fn() -> bool) -> Result<FetchReply, (FetchFailure, Option<u16>)> {
        self.fetch_with(raw, kind, cancel, None, None)
    }

    /// `fetch`; for a single page read (WP-0373) `single` counts every GET that leaves and bounds the wait for a
    /// turn before each hop. The operator's pause (VV-0373-TD-014) is read before every hop, after the rules that
    /// need no store and before the gate, so no further Sourcebook request of any tool leaves while it is on (a
    /// request already on its way finishes).
    fn fetch_with(&self, raw: &str, kind: RequestKind, cancel: &dyn Fn() -> bool, single: Option<&Single>, api: Option<&search::PictureApi>) -> Result<FetchReply, (FetchFailure, Option<u16>)> {
        let mut url: Url = rules::parse(raw).ok_or((skip(SkipReason::Unsuccessful, "The link is not an http or https link."), None))?;
        url.set_fragment(None);
        let class = if kind == RequestKind::Page { PAGE } else { PICTURE };
        let (mut hop, mut from): (usize, Option<(Url, u16)>) = (0, None);
        loop {
            let (host, key) = (rules::host_name(&url).unwrap_or_default(), rules::host_key(&url).unwrap_or_default());
            if let Some(pointer) = rules::refused_domain(&host) {
                return Err((skip(SkipReason::HostRefused, rules::provider_sentence(&host, pointer)), None));
            }
            let port = url.port_or_known_default().unwrap_or(0);
            if let Err(r) = self.precheck.check_host(url.host_str().unwrap_or_default(), port) {
                return Err((Self::address_refused(kind, hop, &key, &r), None));
            }
            if let Some((previous, status)) = from.take().filter(|(previous, _)| !rules::same_host(previous, &url)) {
                let old = rules::host_key(&previous).unwrap_or_default();
                return Err((stop(StopReason::RedirectRefused, &old, None, None, format!("{old} {REDIRECT_OTHER_HOST} ({key}); the job stopped.")), Some(status)));
            }
            let switches = || -> Result<(), (FetchFailure, Option<u16>)> {
                if let Err(error) = self.live_allowed() {
                    let reason = if error.code == ErrorCode::NotPermitted { StopReason::AddressRefused } else { StopReason::Failed };
                    return Err((stop(reason, &key, None, Some("live_off"), error.message), None));
                }
                match fetch_paused(self.store.as_ref()) {
                    Ok(false) => Ok(()),
                    Ok(true) => Err((stop(StopReason::Paused, &key, None, None, PAUSED), None)),
                    Err(e) => Err((stop(StopReason::Failed, &key, None, None, format!("Sourcebook could not read its pause switch; no further request was sent ({e:?}).")), None)),
                }
            };
            switches()?;
            self.catch_up(&key).map_err(|e| (self.gate_refused(&key, Refused::Store(e)), None))?;
            // a single page read waits at most its turn wait before each hop; a job waits until it is cancelled
            let waiting = Instant::now();
            let give_up = || cancel() || single.is_some_and(|s| {
                let late = waiting.elapsed() >= s.turn_wait;
                s.waited_out.set(s.waited_out.get() || late);
                late
            });
            let permit = self.gate.acquire(&key, class, &give_up);
            self.flush_changes();
            let permit = permit.map_err(|r| (self.gate_refused(&key, r), None))?;
            switches()?;
            if let Some(s) = single {
                s.sent.set(s.sent.get() + 1);
            }
            let request = self.agent.get(url.as_str());
            let request = match api { Some(provider) => provider.attach(request), None => request };
            let response = match request.call() {
                Ok(response) => response,
                Err(error) => {
                    drop(permit);
                    return Err(match GuardRefusal::from_error(&error) {
                        Some(r) => {
                            if let Some(s) = single { s.sent.set(s.sent.get() - 1); }
                            (Self::address_refused(kind, hop, &key, r), None)
                        }
                        None => (skip(SkipReason::Unsuccessful, format!("Sourcebook could not connect to {key}.")), None),
                    });
                }
            };
            let status = response.status().as_u16();
            let header = |name: &str| response.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
            let (location, retry_after) = (header("location"), header("retry-after"));
            let content_type = header("content-type").unwrap_or_default();
            let encoding = header("content-encoding");
            let declared = header("content-length").and_then(|v| v.trim().parse::<u64>().ok());
            if let (true, Some(location)) = (rules::is_redirect(status), location) {
                if api.is_some() {
                    return Err((stop(StopReason::RedirectRefused, &key, None, None, "Search provider redirects are refused."), Some(status)));
                }
                drop(response);
                drop(permit);
                hop += 1;
                let next = rules::redirect(&url, &location, hop, REDIRECT_HOPS)
                    .map_err(|why| (stop(StopReason::RedirectRefused, &key, None, None, format!("{key} answered {why}; the job stopped.")), Some(status)))?;
                from = Some((std::mem::replace(&mut url, next), status));
                continue;
            }
            let html = challenge::is_html(&content_type);
            let cap = match kind {
                RequestKind::Page => PAGE_BYTES,
                RequestKind::Picture if html => NESTED_HTML_BYTES,
                RequestKind::Picture => PICTURE_BYTES,
            };
            let refusal = matches!(status, 429 | 403 | 503);
            let limit = if refusal { WINDOW as u64 } else if (200..300).contains(&status) { cap + 1 } else { 0 };
            let mut body = Vec::new();
            let read = response.into_body().into_reader().take(limit).read_to_end(&mut body);
            if refusal {
                let blocked = challenge::scan(&body).any();
                let until = self.refused(&key, status, retry_after.as_deref(), blocked).map_err(|e| (e, Some(status)))?;
                let (reason, word) = if blocked { (StopReason::Blocked, "a challenge page") } else { (StopReason::RateLimited, "a refusal") };
                let text = format!("{key} answered status {status} with {word}; Sourcebook may fetch there again at {}.", utc_text(until));
                return Err((stop(reason, &key, Some(until), None, text), Some(status)));
            }
            if matches!(status, 404 | 410) {
                return Err((skip(SkipReason::NotFound, format!("{key} answered status {status}.")), None));
            }
            if !(200..300).contains(&status) {
                return Err((skip(SkipReason::Unsuccessful, format!("{key} answered status {status}.")), None));
            }
            if body.len() as u64 > cap {
                return Err((skip(SkipReason::TooLarge, format!("The answer of {key} is larger than {cap} bytes; nothing was written.")), None));
            }
            if read.is_err() && !(kind == RequestKind::Picture && !html && declared.is_some()) {
                return Err((skip(SkipReason::Unsuccessful, format!("{key} ended the answer early.")), None));
            }
            // Scan first, then tell the gate (WP-0373 MT-02): a challenge answer with a 2xx status is a refusal to the
            // gate (blocked class), never a success. A single page read also reads an answer
            // without a Content-Type as HTML, so it is scanned too.
            let markers = if html || (single.is_some() && content_type.trim().is_empty()) { challenge::scan(&body) } else { Default::default() };
            if markers.strong || markers.title {
                let until = self.refused(&key, status, retry_after.as_deref(), true).map_err(|e| (e, Some(status)))?;
                let text = format!("{key} answered status {status} with a challenge page; Sourcebook may fetch there again at {}.", utc_text(until));
                return Err((stop(StopReason::Blocked, &key, Some(until), None, text), Some(status)));
            }
            // an answer with the captcha widget is told to the gate when its page was read (`page_seen`): a refusal when it holds nothing else
            if !markers.widget {
                self.succeeded(&key).map_err(|e| (e, None))?;
            }
            return Ok(FetchReply { status, url: url.to_string(), content_type, content_encoding: encoding, declared_len: declared, body, widget_marker: markers.widget });
        }
    }

    fn with_job(&self, job_id: &str, f: impl FnOnce(&mut JobStats)) {
        if let Some(stats) = self.jobs.lock().unwrap_or_else(|p| p.into_inner()).get_mut(job_id) {
            f(stats);
        }
    }

    fn free(&self) -> Result<(), FetchFailure> {
        let data = (self.config.free_bytes)(&self.config.data_root);
        let db = (self.config.free_bytes)(&self.config.db_root);
        let show = |v: Option<u64>| v.map_or("unknown".to_string(), |b| format!("{b} bytes"));
        if data.is_some_and(|b| b >= DATA_DISK_STOP) && db.is_some_and(|b| b >= DB_DISK_STOP) {
            return Ok(());
        }
        let text = format!("The disk is too full for Sourcebook: the data folder's disk has {} free (needs {DATA_DISK_STOP}), the database folder's disk {} (needs {DB_DISK_STOP}).", show(data), show(db));
        Err(stop(StopReason::DiskLow, "", None, None, text))
    }

    fn write_end(&self, job_id: &str, stats: JobStats, stop: Option<&FetchStop>) {
        let elapsed = stats.started.map_or(0, |t| t.elapsed().as_millis() as u64);
        (self.trace)("sourcebook_fetch_job", json!({
            "job_id": job_id, "end_reason": stop.map(|s| s.reason.word()), "pages": stats.pages, "pictures_stored": null,
            "second_finds": null, "skipped": stats.skipped, "elapsed_ms": elapsed,
        }));
        if let Some(s) = stop {
            let status = stats.stop_status.filter(|_| matches!(s.reason, StopReason::RateLimited | StopReason::Blocked | StopReason::RedirectRefused));
            (self.trace)("sourcebook_fetch_stop", json!({
                "job_id": job_id, "host": s.host, "reason": s.reason.word(), "status": status, "rule": s.rule, "wake_at_ms": s.wake_at_ms,
            }));
        }
    }
}

impl FetchPort for Fetcher {
    fn set_site_pace(&self, site_key: &str, page_gap_ms: u64, picture_gap_ms: u64, slow_down_ms: u64, blocked_ms: u64, set_by: &str) -> Result<Value, SbError> {
        self.configure_site(site_key, page_gap_ms, picture_gap_ms, slow_down_ms, blocked_ms, set_by)
    }

    fn client_name(&self) -> String {
        self.name.clone()
    }

    fn job_start(&self, job_id: &str, cancel: &dyn Fn() -> bool) -> Result<(), FetchFailure> {
        let stats = JobStats { started: Some(Instant::now()), ..JobStats::default() };
        if let Err(FetchFailure::Stop(s)) = self.free() {
            self.write_end(job_id, stats, Some(&s));
            return Err(FetchFailure::Stop(s));
        }
        let Some(guard) = self.slot.take(job_id, cancel) else {
            return Err(stop(StopReason::Failed, "", None, None, "The job was cancelled before it took the Sourcebook job slot."));
        };
        self.held.lock().unwrap_or_else(|p| p.into_inner()).insert(job_id.to_string(), guard);
        self.jobs.lock().unwrap_or_else(|p| p.into_inner()).insert(job_id.to_string(), stats);
        Ok(())
    }

    fn get(&self, job_id: &str, url: &str, kind: RequestKind, cancel: &dyn Fn() -> bool) -> Result<FetchReply, FetchFailure> {
        let out = self.fetch(url, kind, cancel);
        self.with_job(job_id, |stats| match &out {
            Ok(_) if kind == RequestKind::Page => stats.pages += 1,
            Ok(_) => {}
            Err((FetchFailure::Skip { reason, .. }, _)) => *stats.skipped.entry(reason.word().to_string()).or_insert(0) += 1,
            Err((FetchFailure::Stop(_), status)) => stats.stop_status = *status,
        });
        out.map_err(|(failure, _)| failure)
    }

    fn picture_get(&self, job: &str, url: &str, cancel: &dyn Fn() -> bool) -> (Result<FetchReply, FetchFailure>, bool) {
        let flight = Single { sent: Cell::new(0), waited_out: Cell::new(false), turn_wait: Duration::MAX };
        let out = self.fetch_with(url, RequestKind::Picture, cancel, Some(&flight), None);
        self.with_job(job, |stats| match &out {
            Err((FetchFailure::Skip { reason, .. }, _)) => *stats.skipped.entry(reason.word().to_string()).or_insert(0) += 1,
            Err((FetchFailure::Stop(_), status)) => stats.stop_status = *status,
            Ok(_) => {}
        });
        (out.map_err(|(failure, _)| failure), flight.sent.get() > 0)
    }

    fn check_picture(&self, reply: &FetchReply) -> Result<(), FetchFailure> {
        let key = Url::parse(&reply.url).ok().and_then(|u| rules::host_key(&u)).unwrap_or_default();
        picture::check(reply).map_err(|text| stop(StopReason::ShortFile, &key, None, None, text))
    }

    /// A page with the captcha widget and no picture and no link is a refusal to the gate (as a 403: the host waits
    /// an hour) and stops with that wait; with a picture or a link it stays a page (decided so: the crawl's rule) and
    /// is the success `fetch` held back. Also for a single page read, which names no job.
    fn page_seen(&self, _job_id: &str, page_url: &str, pictures: usize, links: usize, first: bool, widget_marker: bool) -> Result<(), FetchFailure> {
        let key = Url::parse(page_url).ok().and_then(|u| rules::host_key(&u)).unwrap_or_default();
        let empty = pictures == 0 && links == 0;
        if widget_marker && empty {
            let until = self.refused(&key, 403, None, true)?;
            return Err(stop(StopReason::Blocked, &key, Some(until), None, format!("{key} answered a page with a captcha and nothing else; Sourcebook may fetch there again at {}.", utc_text(until))));
        }
        if widget_marker {
            return self.succeeded(&key);
        }
        if empty && first { Err(stop(StopReason::Blocked, &key, None, None, START_PAGE_EMPTY)) } else { Ok(()) }
    }

    fn job_end(&self, job_id: &str, stop: Option<&FetchStop>) {
        let stats = self.jobs.lock().unwrap_or_else(|p| p.into_inner()).remove(job_id).unwrap_or_default();
        self.write_end(job_id, stats, stop);
        drop(self.held.lock().unwrap_or_else(|p| p.into_inner()).remove(job_id));
    }

    /// One page without a job and without the job slot: the per-host gate alone paces it (one request in flight
    /// per host, across jobs and page reads).
    fn read_page(&self, url: &str, turn_wait_ms: u64, cancel: &dyn Fn() -> bool) -> PageRead {
        // the crawl's disk thresholds: no request while the disk is too full (WP-0373 MT-02)
        if let Err(failure) = self.free() {
            return PageRead { result: Err(failure), requests: 0, status: None, waited_out: false };
        }
        let single = Single { sent: Cell::new(0), waited_out: Cell::new(false), turn_wait: Duration::from_millis(turn_wait_ms) };
        let (result, status) = match self.fetch_with(url, RequestKind::Page, cancel, Some(&single), None) {
            Ok(reply) => (Ok(reply), None),
            Err((failure, status)) => (Err(failure), status),
        };
        // the turn wait counts only when the gate answered the give-up and the caller did not cancel
        let gave_up = matches!(&result, Err(FetchFailure::Stop(s)) if s.reason == StopReason::Failed) && single.waited_out.get() && !cancel();
        PageRead { result, requests: single.sent.get(), status, waited_out: gave_up }
    }
}
