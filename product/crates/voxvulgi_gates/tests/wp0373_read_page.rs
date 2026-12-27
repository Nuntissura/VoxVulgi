//! WP-0373 MT-03 (VV-0373-TD-010, TD-014): `FetchPort::read_page` of the Fetcher (one page without a job or the job
//! slot, counting the requests that left) and the operator's pause at the Fetcher's one request path, against std
//! TcpListener fixtures with a FakeClock and an in-memory store port.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use host_pacing_gate::FakeClock;
use serde_json::{json, Value};
use voxvulgi_gates::{FetchConfig, Fetcher};
use voxvulgi_kernel::fetch::{FetchFailure, FetchPort, RequestKind, SkipReason, StopReason, PAUSED, PAUSE_KEY};
use voxvulgi_kernel::{ErrorCode, StoreError, StorePort};

// ---- fixture (copied in each fixture test file: a test file cannot share a module without a new file) ----
#[derive(Clone, Debug)]
#[allow(dead_code)]
struct Req {
    arrive: Instant,
    end: Instant,
    path: String,
    headers: Vec<(String, String)>,
}

type Route = Arc<dyn Fn(&str) -> Vec<u8> + Send + Sync>;

#[allow(dead_code)]
struct Fixture {
    addr: SocketAddr,
    log: Arc<Mutex<Vec<Req>>>,
    conns: Arc<AtomicUsize>,
}

#[allow(dead_code)]
impl Fixture {
    fn start(route: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static) -> Fixture {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let (addr, log, conns) = (listener.local_addr().unwrap(), Arc::new(Mutex::new(Vec::new())), Arc::new(AtomicUsize::new(0)));
        let (l, c, route) = (log.clone(), conns.clone(), Arc::new(route) as Route);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                c.fetch_add(1, Ordering::SeqCst);
                let (l, route) = (l.clone(), route.clone());
                std::thread::spawn(move || handle(stream, &l, &route));
            }
        });
        Fixture { addr, log, conns }
    }
    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }
    fn requests(&self) -> Vec<Req> {
        self.log.lock().unwrap().clone()
    }
}

fn handle(mut s: TcpStream, log: &Mutex<Vec<Req>>, route: &Route) {
    let arrive = Instant::now();
    let (mut buf, mut byte) = (Vec::new(), [0u8; 1]);
    while !buf.ends_with(b"\r\n\r\n") {
        match s.read(&mut byte) {
            Ok(1) => buf.push(byte[0]),
            _ => return,
        }
    }
    let text = String::from_utf8_lossy(&buf).to_string();
    let mut lines = text.split("\r\n");
    let path = lines.next().unwrap_or("").split(' ').nth(1).unwrap_or("").to_string();
    let headers = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())).collect();
    let _ = s.write_all(&route(&path));
    let _ = s.flush();
    log.lock().unwrap().push(Req { arrive, end: Instant::now(), path, headers });
}

fn resp(status: u16, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
    let mut out = format!("HTTP/1.1 {status} X\r\nConnection: close\r\n").into_bytes();
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-length")) {
        out.extend(format!("Content-Length: {}\r\n", body.len()).bytes());
    }
    for (k, v) in headers {
        out.extend(format!("{k}: {v}\r\n").bytes());
    }
    out.extend(b"\r\n");
    out.extend(body);
    out
}

#[derive(Default)]
struct MemStore {
    rows: Mutex<HashMap<String, Value>>,
    fail: AtomicBool,
    fail_reads: AtomicBool,
}

impl StorePort for MemStore {
    fn read(&self, _: &str, p: Value) -> Result<Vec<Value>, StoreError> {
        if self.fail_reads.load(Ordering::SeqCst) {
            return Err(StoreError::Unavailable("planted".into()));
        }
        let rows = self.rows.lock().unwrap();
        Ok(vec![json!(rows.get(p["key"].as_str().unwrap()).cloned().into_iter().collect::<Vec<_>>())])
    }
    fn commit(&self, _: &str, p: Value) -> Result<Vec<Value>, StoreError> {
        if self.fail.load(Ordering::SeqCst) {
            return Err(StoreError::Unavailable("planted".into()));
        }
        let mut row = p["row"].clone();
        row.as_object_mut().unwrap().extend(voxvulgi_kernel::text::unguarded(&p["text"]));
        self.rows.lock().unwrap().insert(p["key"].as_str().unwrap().to_string(), row);
        Ok(vec![])
    }
    fn define(&self, _: &[&str]) -> Result<(), StoreError> {
        Ok(())
    }
    fn with_engine_write_lock(&self, work: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError> {
        work()
    }
}

type Rows = Arc<Mutex<Vec<(String, Value)>>>;
const NOON: i64 = 20_000 * 86_400_000 + 43_200_000;

fn fetcher_with(origins: &[SocketAddr], store: Arc<MemStore>, clock: Arc<FakeClock>, free: Option<u64>) -> (Fetcher, Rows) {
    let rows: Rows = Arc::default();
    let seen = rows.clone();
    let config = FetchConfig {
        app_version: "0.2.1".into(),
        fixture_origins: origins.to_vec(),
        data_root: PathBuf::from("data_root"),
        db_root: PathBuf::from("db_root"),
        free_bytes: Arc::new(move |_: &Path| free),
    };
    let trace = Arc::new(move |name: &str, row: Value| seen.lock().unwrap().push((name.to_string(), row)));
    (Fetcher::with_clock(config, store, trace, clock).unwrap(), rows)
}

fn fetcher(origins: &[SocketAddr]) -> (Fetcher, Arc<FakeClock>, Arc<MemStore>) {
    let (clock, store) = (Arc::new(FakeClock::new(NOON)), Arc::new(MemStore::default()));
    (fetcher_with(origins, store.clone(), clock.clone(), Some(u64::MAX)).0, clock, store)
}
// ---- end of fixture ----

fn no() -> bool {
    false
}

/// The turn wait of a page read (the toolbox's default).
const WAIT: u64 = 5_000;

fn stop_of(f: &FetchFailure) -> (StopReason, Option<i64>, Option<String>, String) {
    match f {
        FetchFailure::Stop(s) => (s.reason, s.wake_at_ms, s.rule.clone(), s.sentence.clone()),
        other => panic!("not a stop: {other:?}"),
    }
}

const PAGE: &[u8] = b"<html><head><title>t</title></head><body><a href=x>x</a><img src=a.jpg></body></html>";

fn site() -> Fixture {
    Fixture::start(|path| match path {
        "/page" => resp(200, &[("Content-Type", "text/html; charset=utf-8")], PAGE),
        "/moved" => resp(301, &[("Location", "/page")], b""),
        "/m1" => resp(302, &[("Location", "/m2")], b""),
        "/m2" => resp(302, &[("Location", "/m3")], b""),
        "/m3" => resp(302, &[("Location", "/m4")], b""),
        "/m4" => resp(302, &[("Location", "/page")], b""),
        "/bare-challenge" => resp(200, &[], b"<html><title>Just a moment...</title><div id=\"cf-chl\"></div></html>"),
        "/bare-page" => resp(200, &[], PAGE),
        "/away" => resp(302, &[("Location", "http://127.0.0.1:1/other")], b""),
        "/429" => resp(429, &[("Retry-After", "120")], b"slow down"),
        "/challenge" => resp(403, &[("Content-Type", "text/html")], b"<html><title>Just a moment...</title><div id=\"cf-chl\"></div></html>"),
        "/picture" => resp(200, &[("Content-Type", "image/jpeg")], &[0xFF, 0xD8, 0xFF, 0xD9]),
        _ => resp(404, &[], b"gone"),
    })
}

#[test]
fn wp0373_page_read_refuses_before_request_on_low_or_unknown_disk_space() {
    let fx = site();
    for free in [Some(0), None] {
        let store = Arc::new(MemStore::default());
        let (f, _) = fetcher_with(&[fx.addr], store.clone(), Arc::new(FakeClock::new(NOON)), free);
        let read = f.read_page(&fx.url("/page"), WAIT, &no);
        assert_eq!(stop_of(read.result.as_ref().unwrap_err()).0, StopReason::DiskLow);
        assert_eq!((read.requests, read.status, read.waited_out), (0, None, false));
        assert!(fx.requests().is_empty());
        assert!(store.rows.lock().unwrap().is_empty());
    }
}

#[test]
fn wp0373_read_page_counts_the_requests_that_left() {
    let fx = site();
    let (f, clock, store) = fetcher(&[fx.addr, "127.0.0.1:1".parse().unwrap()]);
    let step = || clock.advance(Duration::from_secs(3));
    // one page: one request, no job, no job slot
    let read = f.read_page(&fx.url("/page#frag"), WAIT, &no);
    let reply = read.result.unwrap();
    assert_eq!((read.requests, read.status, reply.status, reply.url.as_str(), reply.body.as_slice()), (1, None, 200, fx.url("/page").as_str(), PAGE));
    assert!(voxvulgi_gates::slot::JobSlot::process().holder().is_none());
    // a page that does not exist, a picture and a redirect to another host: asked once each
    step();
    let read = f.read_page(&fx.url("/nothing"), WAIT, &no);
    assert!(matches!(read.result, Err(FetchFailure::Skip { reason: SkipReason::NotFound, .. })) && read.requests == 1 && read.status.is_none());
    step();
    let read = f.read_page(&fx.url("/picture"), WAIT, &no);
    assert_eq!((read.requests, read.result.unwrap().content_type.as_str()), (1, "image/jpeg"));
    step();
    let read = f.read_page(&fx.url("/away"), WAIT, &no);
    assert_eq!((stop_of(read.result.as_ref().unwrap_err()).0, read.requests, read.status), (StopReason::RedirectRefused, 1, Some(302)));
    // the words the page read knows this redirect by (another refused redirect does not carry them)
    assert!(stop_of(read.result.as_ref().unwrap_err()).3.contains(voxvulgi_kernel::fetch::REDIRECT_OTHER_HOST));
    let asked = fx.requests().len();
    assert_eq!(asked, 4);
    // refused by a rule before any request: a name, a public address, a loopback port that is no fixture, a provider host
    for (url, rule) in [("https://fan.example.com/g/1", "name_lookup_off"), ("http://93.184.216.34/", "live_off")] {
        let read = f.read_page(url, WAIT, &no);
        let (reason, _, got, _) = stop_of(read.result.as_ref().unwrap_err());
        assert_eq!((reason, got.as_deref(), read.requests, read.status), (StopReason::AddressRefused, Some(rule), 0, None), "{url}");
    }
    let read = f.read_page("http://127.0.0.1:9/", WAIT, &no);
    assert_eq!((stop_of(read.result.as_ref().unwrap_err()).0, read.requests), (StopReason::AddressRefused, 0));
    let read = f.read_page("https://www.youtube.com/watch?v=1", WAIT, &no);
    assert!(matches!(read.result, Err(FetchFailure::Skip { reason: SkipReason::HostRefused, .. })) && read.requests == 0);
    // a refusal of the site: asked once, the status beside it, and the wait the site named
    step();
    let read = f.read_page(&fx.url("/429"), WAIT, &no);
    let (reason, wake, _, sentence) = stop_of(read.result.as_ref().unwrap_err());
    assert_eq!((reason, wake, read.requests, read.status), (StopReason::RateLimited, Some(NOON + 12_000 + 120_000), 1, Some(429)), "{sentence}");
    // while the host waits nothing is asked: the gate answers at once
    let read = f.read_page(&fx.url("/page"), WAIT, &no);
    assert_eq!((stop_of(read.result.as_ref().unwrap_err()).0, stop_of(read.result.as_ref().unwrap_err()).1, read.requests, read.status), (StopReason::RateLimited, Some(NOON + 12_000 + 120_000), 0, None));
    assert_eq!(fx.requests().len(), asked + 1);
    let rows = store.rows.lock().unwrap();
    assert_eq!(rows.len(), 2, "one host row and its escalation notice");
    let notice = rows.values().find(|r| r["kind"] == "escalated").unwrap();
    assert_eq!(notice["site_key"], fx.addr.to_string());
    assert_eq!(notice["until_ms"], NOON + 12_000 + 120_000);
    assert_eq!(notice["effective_page_gap_ms"], 4_000);
}

#[test]
fn wp0373_live_policy_is_opt_in_and_never_uses_fixtures() {
    let fx = site();
    let store = Arc::new(MemStore::default());
    let mut config = FetchConfig {
        app_version: "0.2.1".into(), fixture_origins: vec![fx.addr],
        data_root: "data".into(), db_root: "db".into(), free_bytes: Arc::new(|_| Some(u64::MAX)),
    };
    assert!(Fetcher::new_live(config.clone(), store.clone(), Arc::new(|_, _| {})).is_err());
    config.fixture_origins.clear();
    let live = Fetcher::new_live(config, store.clone(), Arc::new(|_, _| {})).unwrap();
    let switch = |on| store.rows.lock().unwrap().insert(voxvulgi_kernel::fetch::LIVE_KEY.into(), json!({"enabled": on}));
    let public = "https://example.org/page";
    assert_eq!(live.info()["live"], false);
    assert_eq!(live.check_start(public).unwrap_err().code, ErrorCode::NotPermitted);
    switch(true);
    assert_eq!(live.info()["live"], true);
    assert!(live.check_start(public).is_ok());
    for url in [fx.url("/page"), "http://10.0.0.1/".into(), "http://169.254.169.254/".into(), "http://[::1]/".into()] {
        assert_eq!(live.check_start(&url).unwrap_err().code, ErrorCode::NotPermitted);
    }
    switch(false);
    assert_eq!(live.info()["live"], false);
    assert_eq!(live.check_start(public).unwrap_err().code, ErrorCode::NotPermitted);
    assert!(fx.requests().is_empty());
}

#[test]
fn wp0373_site_pace_escalates_and_recovers_with_one_notice_per_change() {
    let fx = Fixture::start(|path| match path {
        "/slow" => resp(503, &[], b"later"),
        _ => resp(200, &[("Content-Type","text/html")], PAGE),
    });
    let (f, clock, store) = fetcher(&[fx.addr]);
    let site = fx.addr.to_string();
    let host = voxvulgi_gates::pace::host_record_key(&site);
    let set = |page, picture, slow| f.set_site_pace(&site, page, picture, slow, 3_600_000, "agent-1");
    for (page, picture, slow) in [(499, 250, 60_000), (500, 249, 60_000), (500, 250, 59_999), (120_001, 250, 60_000)] {
        assert_eq!(set(page, picture, slow).unwrap_err().code, ErrorCode::InvalidInput);
    }
    let saved = set(500, 250, 60_000).unwrap();
    assert_eq!(saved["set_by"], "agent-1");
    assert_eq!(saved["effective_picture_gap_ms"], 250);
    let read = |path| f.read_page(&fx.url(path), WAIT, &no);
    assert_eq!(stop_of(read("/slow").result.as_ref().unwrap_err()).1, Some(NOON + 60_000));
    assert_eq!(read("/page").requests, 0);
    let one = format!("{host}_1");
    assert_eq!(store.rows.lock().unwrap()[&one]["effective_page_gap_ms"], 1_000);
    // A restart after the host save but before the notice commit must recover the notice.
    store.rows.lock().unwrap().remove(&one);
    let reopened = fetcher_with(&[fx.addr], store.clone(), clock.clone(), Some(u64::MAX)).0;
    assert_eq!(reopened.read_page(&fx.url("/page"), WAIT, &no).requests, 0);
    assert_eq!(store.rows.lock().unwrap()[&one]["kind"], "catch_up");
    clock.advance(Duration::from_secs(61));
    assert_eq!(stop_of(read("/slow").result.as_ref().unwrap_err()).1, Some(NOON + 181_000));
    assert_eq!(set(750, 250, 60_000).unwrap()["effective_page_gap_ms"], 3_000);
    assert!(set(500, 250, 60_000).unwrap_err().message.contains("750"));
    clock.advance(Duration::from_secs(121));
    for _ in 0..100 {
        assert!(read("/page").result.is_ok());
        clock.advance(Duration::from_secs(4));
    }
    assert_eq!(store.rows.lock().unwrap()[&host]["slow_level"], 1);
    clock.advance(Duration::from_secs(86_400));
    assert!(read("/page").result.is_ok());
    let rows = store.rows.lock().unwrap();
    assert_eq!(rows[&host]["slow_level"], 0);
    assert_eq!(rows.len(), 5);
    for (seq, kind) in [(1, "catch_up"), (2, "escalated"), (3, "stepped_back"), (4, "returned_to_normal")] {
        let notice = &rows[&format!("{host}_{seq}")];
        assert_eq!(notice["kind"], kind);
        assert_eq!(notice["pace_seq"], seq);
        assert_eq!(notice["seen"], false);
    }
}

#[test]
fn wp0373_read_page_challenge_is_blocked() {
    let fx = site();
    let (f, _, _) = fetcher(&[fx.addr]);
    let read = f.read_page(&fx.url("/challenge"), WAIT, &no);
    let (reason, wake, _, _) = stop_of(read.result.as_ref().unwrap_err());
    assert_eq!((reason, wake.is_some(), read.requests, read.status), (StopReason::Blocked, true, 1, Some(403)));
}

#[test]
fn wp0373_read_page_scans_an_answer_without_a_content_type() {
    // a single page is read as HTML when the site names no type, so its challenge markers count too
    let fx = site();
    let (f, clock, _) = fetcher(&[fx.addr]);
    let read = f.read_page(&fx.url("/bare-page"), WAIT, &no);
    assert_eq!((read.requests, read.result.unwrap().content_type.as_str()), (1, ""));
    // the crawl's own request is as it was: an answer without a type is not scanned
    clock.advance(Duration::from_secs(3));
    assert!(f.get("j", &fx.url("/bare-challenge"), RequestKind::Page, &no).is_ok());
    clock.advance(Duration::from_secs(3));
    let read = f.read_page(&fx.url("/bare-challenge"), WAIT, &no);
    let (reason, wake, _, sentence) = stop_of(read.result.as_ref().unwrap_err());
    assert_eq!((reason, wake, read.requests, read.status), (StopReason::Blocked, Some(NOON + 6_000 + 3_600_000), 1, Some(200)), "{sentence}");
    assert!(sentence.ends_with(" answered status 200 with a challenge page; Sourcebook may fetch there again at 2024-10-04 13:00 UTC."), "{sentence}");
}

#[test]
fn wp0373_a_challenge_with_a_2xx_status_makes_the_gate_wait() {
    // MT-02: scan first, then tell the gate. A captcha and nothing else, and a challenge page with status 200, are
    // refusals to the gate (as a 403: one hour); the next request to the host is refused there and does not leave.
    let fx = Fixture::start(|path| match path {
        "/captcha" => resp(200, &[("Content-Type", "text/html")], b"<html><title>One more step</title><div class=\"h-captcha\"></div></html>"),
        "/gallery" => resp(200, &[("Content-Type", "text/html")], b"<html><title>Gallery</title><div class=\"g-recaptcha\"></div><img src=a.jpg></html>"),
        "/moment" => resp(200, &[("Content-Type", "text/html")], b"<html><title>Just a moment...</title></html>"),
        _ => resp(200, &[("Content-Type", "text/html")], PAGE),
    });
    let hour = NOON + 3_600_000;
    let waits = |store: &MemStore| store.rows.lock().unwrap().values().filter_map(|row| row["wait_until_ms"].as_i64()).collect::<Vec<_>>();
    // a page read of a captcha and nothing else: the reply comes back, and `page_seen` tells the gate
    let (f, _, store) = fetcher(&[fx.addr]);
    let reply = f.read_page(&fx.url("/captcha"), WAIT, &no).result.unwrap();
    assert!(reply.widget_marker && waits(&store).is_empty(), "nothing is told to the gate before the page is read");
    let (reason, wake, _, sentence) = stop_of(&f.page_seen("", &reply.url, 0, 0, false, true).unwrap_err());
    assert_eq!((reason, wake, waits(&store)), (StopReason::Blocked, Some(hour), vec![hour]));
    assert_eq!(sentence, format!("{} answered a page with a captcha and nothing else; Sourcebook may fetch there again at 2024-10-04 13:00 UTC.", fx.addr));
    let asked = fx.requests().len();
    for path in ["/captcha", "/page"] {
        let read = f.read_page(&fx.url(path), WAIT, &no);
        assert_eq!((stop_of(read.result.as_ref().unwrap_err()).0, stop_of(read.result.as_ref().unwrap_err()).1, read.requests), (StopReason::RateLimited, Some(hour), 0), "{path}");
    }
    let crawl = stop_of(&f.get("j", &fx.url("/page"), RequestKind::Page, &no).unwrap_err());
    assert_eq!((crawl.0, crawl.1, fx.requests().len()), (StopReason::RateLimited, Some(hour), asked), "no request left while the host waits");
    // the widget beside a picture is a page: `page_seen` records the success that was held back, and the host does not wait
    let (f, clock, store) = fetcher(&[fx.addr]);
    let reply = f.get("j", &fx.url("/gallery"), RequestKind::Page, &no).unwrap();
    assert!(reply.widget_marker && f.page_seen("j", &reply.url, 1, 0, false, true).is_ok() && waits(&store).is_empty());
    clock.advance(Duration::from_secs(3));
    assert!(f.get("j", &fx.url("/page"), RequestKind::Page, &no).is_ok());
    // the crawl meets a captcha and nothing else, and a challenge page with status 200: the same wait
    clock.advance(Duration::from_secs(3));
    let reply = f.get("j", &fx.url("/captcha"), RequestKind::Page, &no).unwrap();
    let later = NOON + 6_000 + 3_600_000;
    assert_eq!(stop_of(&f.page_seen("j", &reply.url, 0, 0, false, true).unwrap_err()).1, Some(later));
    assert_eq!(stop_of(&f.get("j", &fx.url("/page"), RequestKind::Page, &no).unwrap_err()).0, StopReason::RateLimited);
    let (f, _, store) = fetcher(&[fx.addr]);
    let moment = stop_of(&f.get("j", &fx.url("/moment"), RequestKind::Page, &no).unwrap_err());
    assert_eq!((moment.0, moment.1, waits(&store)), (StopReason::Blocked, Some(hour), vec![hour]));
    let asked = fx.requests().len();
    assert_eq!((stop_of(&f.get("j", &fx.url("/page"), RequestKind::Page, &no).unwrap_err()).0, fx.requests().len()), (StopReason::RateLimited, asked));
}

struct Ticker(Arc<AtomicBool>);

impl Drop for Ticker {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Moves the fake clock on while a read waits for the pace between its redirect hops.
fn ticker(clock: Arc<FakeClock>) -> Ticker {
    let done = Arc::new(AtomicBool::new(false));
    let d = done.clone();
    std::thread::spawn(move || {
        while !d.load(Ordering::SeqCst) {
            clock.advance(Duration::from_secs(1));
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    Ticker(done)
}

#[test]
fn wp0373_read_page_counts_a_same_host_redirect_as_two_requests() {
    let fx = site();
    let (f, clock, _) = fetcher(&[fx.addr]);
    let _tick = ticker(clock);
    let read = f.read_page(&fx.url("/moved"), WAIT, &no);
    assert_eq!((read.requests, read.status, read.result.unwrap().url), (2, None, fx.url("/page")));
    assert_eq!(fx.requests().iter().map(|r| r.path.clone()).collect::<Vec<_>>(), ["/moved", "/page"]);
    // a read that is cancelled asks for nothing: the gate answers its cancel, and that is no turn wait run out
    let read = f.read_page(&fx.url("/page"), WAIT, &|| true);
    assert_eq!((stop_of(read.result.as_ref().unwrap_err()).0, read.requests, read.waited_out), (StopReason::Failed, 0, false));
    assert_eq!(fx.requests().len(), 2);
}

#[test]
fn wp0373_read_page_turn_wait_is_per_hop() {
    // Four redirects on the site: five requests, four waits for the pace of 2 s. The clock moves only when the
    // gate asks whether to give up (half a second each time), and the gate asks every 250 ms while it waits: each
    // wait takes at least 750 ms, the four together at least 3 s. A turn wait of 2.5 s for the whole chain would
    // end the read; a turn wait per hop lets it finish.
    let fx = site();
    let (f, clock, _) = fetcher(&[fx.addr]);
    let started = Instant::now();
    let read = f.read_page(&fx.url("/m1"), 2_500, &|| {
        clock.advance(Duration::from_millis(500));
        false
    });
    assert_eq!((read.requests, read.waited_out, read.status), (5, false, None));
    assert_eq!(read.result.unwrap().url, fx.url("/page"));
    assert_eq!(fx.requests().iter().map(|r| r.path.clone()).collect::<Vec<_>>(), ["/m1", "/m2", "/m3", "/m4", "/page"]);
    assert!(started.elapsed() > Duration::from_millis(2_500), "the chain took longer than one turn wait: {:?}", started.elapsed());
}

#[test]
fn wp0373_read_page_gives_up_its_turn_and_is_cancelled_between_hops() {
    let fx = site();
    // the clock stands still: the turn before the second hop does not come within the turn wait
    let (f, _, _) = fetcher(&[fx.addr]);
    let read = f.read_page(&fx.url("/moved"), 300, &no);
    assert_eq!((stop_of(read.result.as_ref().unwrap_err()).0, read.requests, read.waited_out), (StopReason::Failed, 1, true));
    assert_eq!(fx.requests().iter().map(|r| r.path.clone()).collect::<Vec<_>>(), ["/moved"]);
    // cancelled while it waits for the second hop: the gate's cancel, not a turn wait run out
    let other = site();
    let (f, _, _) = fetcher(&[other.addr]);
    let read = f.read_page(&other.url("/moved"), WAIT, &|| !other.requests().is_empty());
    assert_eq!((stop_of(read.result.as_ref().unwrap_err()).0, read.requests, read.waited_out), (StopReason::Failed, 1, false));
    assert_eq!(other.requests().len(), 1);
}

#[test]
fn wp0373_pause_switched_on_between_two_hops_stops_the_second() {
    // the site's first answer is a redirect; the operator pauses while it is on its way
    let store = Arc::new(MemStore::default());
    let switch = store.clone();
    let fx = Fixture::start(move |path| match path {
        "/moved" => {
            switch.rows.lock().unwrap().insert(PAUSE_KEY.to_string(), json!({"kind": "fetch_pause", "paused": true}));
            resp(301, &[("Location", "/page")], b"")
        }
        _ => resp(200, &[("Content-Type", "text/html")], PAGE),
    });
    let clock = Arc::new(FakeClock::new(NOON));
    let (f, _) = fetcher_with(&[fx.addr], store.clone(), clock.clone(), Some(u64::MAX));
    let read = f.read_page(&fx.url("/moved"), WAIT, &no);
    assert_eq!((stop_of(read.result.as_ref().unwrap_err()).0, read.requests, read.waited_out), (StopReason::Paused, 1, false));
    assert_eq!(fx.requests().iter().map(|r| r.path.clone()).collect::<Vec<_>>(), ["/moved"], "the second hop was not asked for");
    // a job's redirect stops the same way
    store.rows.lock().unwrap().remove(PAUSE_KEY);
    clock.advance(Duration::from_secs(3));
    let refused = f.get("j", &fx.url("/moved"), RequestKind::Page, &no).unwrap_err();
    assert_eq!((stop_of(&refused).0, fx.requests().len()), (StopReason::Paused, 2));
}

#[test]
fn wp0373_pause_refuses_every_request_before_the_gate() {
    let fx = site();
    let (f, clock, store) = fetcher(&[fx.addr]);
    let pause = |on: bool| store.rows.lock().unwrap().insert(PAUSE_KEY.to_string(), json!({"kind": "fetch_pause", "paused": on}));
    assert!(f.get("j", &fx.url("/page"), RequestKind::Page, &no).is_ok());
    assert!(f.check_start(&fx.url("/page")).is_ok());
    let host_row = store.rows.lock().unwrap().iter().find(|(k, _)| k.as_str() != PAUSE_KEY).map(|(_, v)| v.clone()).unwrap();
    pause(true);
    clock.advance(Duration::from_secs(3));
    // paused: a job's request, a picture, a page read and a start are refused; nothing is asked, the gate is not touched
    for kind in [RequestKind::Page, RequestKind::Picture] {
        let refused = f.get("j", &fx.url("/page"), kind, &no).unwrap_err();
        assert_eq!(stop_of(&refused), (StopReason::Paused, None, None, PAUSED.to_string()));
    }
    let read = f.read_page(&fx.url("/page"), WAIT, &no);
    assert_eq!((stop_of(read.result.as_ref().unwrap_err()).0, read.requests, read.status), (StopReason::Paused, 0, None));
    let start = f.check_start(&fx.url("/page")).unwrap_err();
    assert_eq!((start.code, start.message.as_str(), start.retry_after_ms), (ErrorCode::NotReady, PAUSED, None));
    assert_eq!(fx.requests().len(), 1);
    assert_eq!(store.rows.lock().unwrap().iter().find(|(k, _)| k.as_str() != PAUSE_KEY).map(|(_, v)| v.clone()).unwrap(), host_row, "the pacing state is as it was");
    // the rules that refuse without the store still answer first: a provider host, an address that is no fixture
    assert!(matches!(f.check_start("https://www.youtube.com/x").unwrap_err().code, ErrorCode::NotPermitted));
    assert!(matches!(f.check_start("https://fan.example.com/").unwrap_err().code, ErrorCode::NotPermitted));
    // switched off again: requests go on
    pause(false);
    assert!(f.get("j", &fx.url("/page"), RequestKind::Page, &no).is_ok());
    assert!(f.check_start(&fx.url("/page")).is_ok());
    clock.advance(Duration::from_secs(3));
    assert_eq!(f.read_page(&fx.url("/page"), WAIT, &no).requests, 1);
    assert_eq!(fx.requests().len(), 3);
    // a store that does not answer the switch: nothing is asked (fail closed)
    let (f, _, store) = fetcher(&[fx.addr]);
    store.fail_reads.store(true, Ordering::SeqCst);
    let read = f.read_page(&fx.url("/page"), WAIT, &no);
    assert_eq!((stop_of(read.result.as_ref().unwrap_err()).0, read.requests), (StopReason::Failed, 0));
    assert_eq!(fx.requests().len(), 3);
}
