//! WP-0367 pacing (decisions host-gate, fixes F1, F2, limits; A21, A22, A30): the gate in front of every request,
//! sb_host through the store port, daily caps per UTC day and the start command during a wait.
#![allow(unused_imports)]

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use host_pacing_gate::FakeClock;
use serde_json::{json, Value};
use voxvulgi_gates::{host_key, parse_fixture_origins, FetchConfig, Fetcher};
use voxvulgi_kernel::fetch::{FetchFailure, FetchPort, RequestKind, SkipReason, StopReason};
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
}

impl StorePort for MemStore {
    fn read(&self, _: &str, p: Value) -> Result<Vec<Value>, StoreError> {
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

use voxvulgi_gates::pace::host_record_key;

fn no() -> bool {
    false
}

fn stop_of(f: FetchFailure) -> voxvulgi_kernel::fetch::FetchStop {
    match f {
        FetchFailure::Stop(s) => s,
        other => panic!("not a stop: {other:?}"),
    }
}

/// Gaps between consecutive requests of one host: each later request arrived at least its class interval (minus
/// 20 ms of timer slack) after the previous one ended, and no two overlapped.
fn assert_paced(log: &[Req]) {
    let mut log = log.to_vec();
    log.sort_by_key(|r| r.arrive);
    for pair in log.windows(2) {
        let interval = if pair[1].path.starts_with("/page") { 2_000 } else { 1_000 };
        assert!(pair[1].arrive >= pair[0].end, "overlap: {} and {}", pair[0].path, pair[1].path);
        let gap = pair[1].arrive.duration_since(pair[0].end).as_millis();
        assert!(gap + 20 >= interval, "{} came {gap} ms after {} ended (interval {interval})", pair[1].path, pair[0].path);
    }
}

#[test]
fn wp0367_pace_interval_and_in_flight() {
    let p = Fixture::start(|path| resp(200, &[("Content-Type", if path.starts_with("/page") { "text/html" } else { "image/gif" })], b"GIF89a;"));
    let q = Fixture::start(|_| resp(200, &[("Content-Type", "image/gif")], b"GIF89a;"));
    let config = FetchConfig {
        app_version: "0.2.1".into(),
        fixture_origins: vec![p.addr, q.addr],
        data_root: PathBuf::from("data_root"),
        db_root: PathBuf::from("db_root"),
        free_bytes: Arc::new(|_: &Path| Some(u64::MAX)),
    };
    // the real clock: real intervals with real jitter (0 to 25 %, added)
    let f = Arc::new(Fetcher::new(config, Arc::new(MemStore::default()), Arc::new(|_: &str, _: Value| {})).unwrap());
    let (fq, qurl) = (f.clone(), q.url("/pic"));
    // host Q: two threads at once, two pictures each: one in flight at a time, 1 s apart
    let threads: Vec<_> = (0..2)
        .map(|_| {
            let (fq, qurl) = (fq.clone(), qurl.clone());
            std::thread::spawn(move || {
                for _ in 0..2 {
                    fq.get("j", &qurl, RequestKind::Picture, &no).unwrap();
                }
            })
        })
        .collect();
    // host P meanwhile: page, picture, picture, page (a variant request waits for its permit like any other)
    for (path, kind) in [("/page1", RequestKind::Page), ("/pic1", RequestKind::Picture), ("/pic2", RequestKind::Picture), ("/page2", RequestKind::Page)] {
        f.get("j", &p.url(path), kind, &no).unwrap();
    }
    for t in threads {
        t.join().unwrap();
    }
    assert_eq!((p.requests().len(), q.requests().len()), (4, 4));
    assert_paced(&p.requests());
    assert_paced(&q.requests());
}

#[test]
fn wp0367_daily_caps_utc() {
    let fx = Fixture::start(|path| resp(200, &[("Content-Type", if path.starts_with("/page") { "text/html" } else { "image/gif" })], b"GIF89a;"));
    let (clock, store) = (Arc::new(FakeClock::new(NOON)), Arc::new(MemStore::default()));
    let key = host_record_key(&fx.addr.to_string());
    store.rows.lock().unwrap().insert(key.clone(), json!({"host": fx.addr.to_string(), "next_allowed_ms": 0, "wait_until_ms": null, "wait_level": 0,
        "wait_reason": null, "wait_status": null, "day": 20_000, "pages": 1_999, "pictures": 4_999, "updated_at_ms": NOON}));
    let (f, _) = fetcher_with(&[fx.addr], store.clone(), clock.clone(), Some(u64::MAX));
    let step = || clock.advance(Duration::from_secs(3));
    // the 2,000th page and the 5,000th picture of the UTC day pass; the next of each stops 'daily limit' until 00:00 UTC
    f.get("j", &fx.url("/page"), RequestKind::Page, &no).unwrap();
    step();
    let s = stop_of(f.get("j", &fx.url("/page"), RequestKind::Page, &no).unwrap_err());
    assert_eq!((s.reason, s.wake_at_ms), (StopReason::DailyLimit, Some(20_001 * 86_400_000)));
    f.get("j", &fx.url("/pic"), RequestKind::Picture, &no).unwrap();
    step();
    assert_eq!(stop_of(f.get("j", &fx.url("/pic"), RequestKind::Picture, &no).unwrap_err()).reason, StopReason::DailyLimit);
    assert_eq!(fx.requests().len(), 2, "a refused permit makes no request");
    let row = store.rows.lock().unwrap()[&key].clone();
    assert_eq!((row["pages"].as_u64(), row["pictures"].as_u64(), row["day"].as_i64()), (Some(2_000), Some(5_000), Some(20_000)));
    let mut fields: Vec<&String> = row.as_object().unwrap().keys().collect();
    fields.sort();
    assert_eq!(fields, ["clean_requests", "day", "first_wait_ms", "gap_ms", "host", "level_changed_ms", "next_allowed_ms", "pace_seq", "pages", "pictures", "set_at_ms", "set_by", "slow_level", "updated_at_ms", "wait_class", "wait_level", "wait_reason", "wait_status", "wait_until_ms"]);
    // the next UTC day starts new counts
    clock.advance(Duration::from_secs(12 * 3_600));
    f.get("j", &fx.url("/page"), RequestKind::Page, &no).unwrap();
    let row = store.rows.lock().unwrap()[&key].clone();
    assert_eq!((row["pages"].as_u64(), row["pictures"].as_u64(), row["day"].as_i64()), (Some(1), Some(0), Some(20_001)));
}

#[test]
fn wp0367_manual_refused_during_wait() {
    let answered = Arc::new(AtomicUsize::new(0));
    let seen = answered.clone();
    let fx = Fixture::start(move |_| {
        if seen.fetch_add(1, Ordering::SeqCst) == 0 { resp(429, &[("Retry-After", "60")], b"") } else { resp(200, &[("Content-Type", "text/html")], b"<a href=x>x</a>") }
    });
    let (f, clock, store) = fetcher(&[fx.addr]);
    assert!(f.check_start(&fx.url("/start")).is_ok());
    let s = stop_of(f.get("j", &fx.url("/start"), RequestKind::Page, &no).unwrap_err());
    assert_eq!((s.reason, s.wake_at_ms), (StopReason::RateLimited, Some(NOON + 60_000)));
    let busy = f.check_start(&fx.url("/start")).unwrap_err();
    assert_eq!((busy.code, busy.retry_after_ms), (ErrorCode::Busy, Some(60_000)));
    assert!(busy.message.starts_with("This site asked VoxVulgi to wait; Sourcebook may fetch there again at 2024-10-04 12:01 UTC"), "{}", busy.message);
    clock.advance(Duration::from_secs(61));
    let ok = f.check_start(&fx.url("/start#frag")).unwrap();
    assert_eq!((ok.url, ok.host_key), (fx.url("/start"), fx.addr.to_string()));
    // WP-0373: a success clears the wait but the pace stays slower until 100 clean requests.
    f.get("j", &fx.url("/start"), RequestKind::Page, &no).unwrap();
    let row = store.rows.lock().unwrap()[&host_record_key(&fx.addr.to_string())].clone();
    assert_eq!((row["wait_level"].as_u64(), row["wait_until_ms"].is_null()), (Some(1), true));
    assert_eq!((&row["slow_level"], &row["clean_requests"]), (&json!(1), &json!(1)));
    // the start command's own refusals, in order
    for (bad, code) in [
        ("ftp://127.0.0.1/x", ErrorCode::InvalidInput), ("http://user:pw@127.0.0.1/", ErrorCode::InvalidInput),
        ("not a url", ErrorCode::InvalidInput), ("https://www.youtube.com/@x", ErrorCode::NotPermitted),
        ("https://example.org/gallery", ErrorCode::NotPermitted), ("http://127.0.0.1:1/", ErrorCode::NotPermitted),
    ] {
        assert_eq!(f.check_start(bad).unwrap_err().code, code, "{bad}");
    }
    let long = format!("{}/{}", fx.url(""), "a".repeat(2_048));
    assert_eq!(f.check_start(&long).unwrap_err().code, ErrorCode::InvalidInput);
    assert_eq!(f.check_start("https://example.org/").unwrap_err().message, "Live fetching is off in this version; only this profile's fixture hosts can be fetched.");
}

#[test]
fn wp0367_retry_after_saturates() {
    let fx = Fixture::start(|path| match path {
        "/huge" => resp(429, &[("Retry-After", "999999999999999999999999999999")], b""),
        "/zero" => resp(429, &[("Retry-After", "0")], b""),
        _ => resp(503, &[("Retry-After", "Sun, 06 Nov 1994 08:49:37 GMT")], b""),
    });
    let fy = Fixture::start(|_| resp(429, &[("Retry-After", "0")], b""));
    let fz = Fixture::start(|_| resp(503, &[("Retry-After", "Sun, 06 Nov 1994 08:49:37 GMT")], b""));
    let (f, _, _) = fetcher(&[fx.addr, fy.addr, fz.addr]);
    // 30 digits: clamped to 7 days (not the 1 h fallback)
    assert_eq!(stop_of(f.get("j", &fx.url("/huge"), RequestKind::Page, &no).unwrap_err()).wake_at_ms, Some(NOON + 7 * 86_400_000));
    // 0 and a past date: the 1 s minimum
    assert_eq!(stop_of(f.get("j", &fy.url("/zero"), RequestKind::Page, &no).unwrap_err()).wake_at_ms, Some(NOON + 1_000));
    assert_eq!(stop_of(f.get("j", &fz.url("/past"), RequestKind::Page, &no).unwrap_err()).wake_at_ms, Some(NOON + 1_000));
}

#[test]
fn wp0373_video_gate_honours_consent_pause_and_youtube_refusals() {
    use voxvulgi_kernel::fetch::{LIVE_KEY, PAUSE_KEY};
    let store = Arc::new(MemStore::default());
    let live = Fetcher::new_live(FetchConfig {
        app_version: "0.2.1".into(), fixture_origins: Vec::new(),
        data_root: PathBuf::from("data_root"), db_root: PathBuf::from("db_root"),
        free_bytes: Arc::new(|_| Some(u64::MAX)),
    }, store.clone(), Arc::new(|_, _| {})).unwrap();
    let no_launch = || panic!("a blocked search launched yt-dlp");
    assert_eq!(live.video_search(&no, no_launch).0, 0);
    store.rows.lock().unwrap().insert(LIVE_KEY.into(), json!({"enabled":true}));
    store.rows.lock().unwrap().insert(PAUSE_KEY.into(), json!({"paused":true}));
    assert_eq!(live.video_search(&no, no_launch).0, 0);
    store.rows.lock().unwrap().insert(PAUSE_KEY.into(), json!({"paused":false}));
    let (sent, result) = live.video_search(&no, || (1, Some(429), Ok(Vec::new())));
    assert_eq!(sent, 1);
    let error = result.unwrap_err();
    assert_eq!(error.code, ErrorCode::Busy);
    assert!(error.retry_after_ms.unwrap() > 500_000);
    assert_eq!(live.video_search(&no, no_launch).0, 0);
    let rows = store.rows.lock().unwrap();
    assert_eq!(rows[&host_record_key("www.youtube.com")]["wait_status"], 429);
}
