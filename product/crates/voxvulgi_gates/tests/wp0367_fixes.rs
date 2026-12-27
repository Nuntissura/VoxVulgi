//! WP-0367 fixes F2, F3, F6, F7 (decision fixes; A22, A23, A26, A27, A45) on std TcpListener fixtures.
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

use voxvulgi_gates::fetcher::utc_text;
use voxvulgi_gates::pace::host_record_key;
use voxvulgi_gates::rules;
use voxvulgi_kernel::fetch::{FetchReply, FetchStop};

fn no() -> bool {
    false
}

fn stop_of(f: FetchFailure) -> FetchStop {
    match f {
        FetchFailure::Stop(s) => s,
        other => panic!("not a stop: {other:?}"),
    }
}

/// Moves the FakeClock 1 s every 20 ms while alive, so gate intervals pass quickly.
struct Ticker(Arc<AtomicBool>);

impl Drop for Ticker {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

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

fn html(body: &str) -> Vec<u8> {
    resp(200, &[("Content-Type", "text/html")], body.as_bytes())
}

#[test]
fn wp0367_redirect_rules() {
    let second = Fixture::start(|_| html("<a href=x>x</a>"));
    let r = second.addr;
    let fx = Fixture::start(move |path| match path {
        "/same" => resp(302, &[("Location", "/landed")], b""),
        "/relative/a" => resp(301, &[("Location", "../landed")], b""),
        "/landed" => html("<a href=x>landed</a>"),
        "/cross" => resp(302, &[("Location", &format!("http://{r}/x"))], b""),
        "/private" => resp(307, &[("Location", "http://10.0.0.1/x")], b""),
        "/name" => resp(308, &[("Location", "http://other.invalid/x")], b""),
        "/provider" => resp(303, &[("Location", "https://i.ytimg.com/x.jpg")], b""),
        p if p.starts_with("/chain/") => {
            let n: u32 = p[7..].parse().unwrap();
            resp(302, &[("Location", &format!("/chain/{}", n + 1))], b"")
        }
        _ => resp(404, &[], b""),
    });
    let (f, clock, _) = fetcher(&[fx.addr, second.addr]);
    let _tick = ticker(clock.clone());
    // a same-host 302 is followed after its own permit; the answer names the landing URL
    let landed = f.get("j", &fx.url("/same"), RequestKind::Page, &no).unwrap();
    assert_eq!(landed.url, fx.url("/landed"));
    assert_eq!(f.get("j", &fx.url("/relative/a"), RequestKind::Page, &no).unwrap().url, fx.url("/landed"));
    // another host: 'redirect refused', and that host logs nothing
    for kind in [RequestKind::Page, RequestKind::Picture] {
        let s = stop_of(f.get("j", &fx.url("/cross"), kind, &no).unwrap_err());
        assert_eq!(s.reason, StopReason::RedirectRefused);
    }
    assert_eq!(second.conns.load(Ordering::SeqCst), 0);
    // a sixth hop: five redirects are followed, the sixth is refused
    let before = fx.requests().len();
    let s = stop_of(f.get("j", &fx.url("/chain/0"), RequestKind::Page, &no).unwrap_err());
    assert!(s.reason == StopReason::RedirectRefused && s.sentence.contains("more than 5 redirects"), "{s:?}");
    assert_eq!(fx.requests().len() - before, 6);
    // a redirect to a refused address stops the job even for a picture (a redirect hop), with its rule
    for (path, rule) in [("/private", "v4-private-10"), ("/name", "name_lookup_off")] {
        let s = stop_of(f.get("j", &fx.url(path), RequestKind::Picture, &no).unwrap_err());
        assert_eq!((s.reason, s.rule.as_deref()), (StopReason::AddressRefused, Some(rule)));
    }
    // every hop passes the provider list first: a redirect to a provider host is the skip 'host refused'
    match f.get("j", &fx.url("/provider"), RequestKind::Picture, &no).unwrap_err() {
        FetchFailure::Skip { reason, .. } => assert_eq!(reason, SkipReason::HostRefused),
        other => panic!("{other:?}"),
    }
    // https to http is refused; http to https on the same host name with default ports is the same host
    let https = url::Url::parse("https://site.example/a").unwrap();
    assert_eq!(rules::redirect(&https, "http://site.example/b", 1, 5).unwrap_err(), "a redirect from https to http");
    let http = url::Url::parse("http://site.example/a").unwrap();
    let upgraded = rules::redirect(&http, "https://SITE.example./b", 1, 5).unwrap();
    assert!(rules::same_host(&http, &upgraded));
    assert!(!rules::same_host(&http, &rules::redirect(&http, "https://site.example:8443/b", 1, 5).unwrap()));
    assert!(!rules::same_host(&http, &rules::redirect(&http, "http://other.example/b", 1, 5).unwrap()));
    assert!(rules::redirect(&http, "/b", 6, 5).unwrap_err().contains("more than 5 redirects"));
    assert!(rules::redirect(&http, "ftp://site.example/b", 1, 5).is_err());
}

#[test]
fn wp0367_refusal_waits_and_retry_after() {
    assert_eq!(utc_text(NOON), "2024-10-04 12:00 UTC");
    let p429 = Fixture::start(|_| resp(429, &[("Retry-After", "120")], b"slow down"));
    let p403 = Fixture::start(|_| resp(403, &[], b"no"));
    let p503 = Fixture::start(|_| resp(503, &[("Retry-After", "Fri, 04 Oct 2024 15:00:00 GMT")], b"later"));
    let (f, clock, store) = fetcher(&[p429.addr, p403.addr, p503.addr]);
    let row = |addr: SocketAddr| store.rows.lock().unwrap()[&host_record_key(&addr.to_string())].clone();
    // 429 with Retry-After 120
    let s = stop_of(f.get("j", &p429.url("/x"), RequestKind::Page, &no).unwrap_err());
    assert_eq!((s.reason, s.wake_at_ms, s.host.clone()), (StopReason::RateLimited, Some(NOON + 120_000), p429.addr.to_string()));
    assert_eq!((row(p429.addr)["wait_until_ms"].as_i64(), row(p429.addr)["wait_status"].as_u64()), (Some(NOON + 120_000), Some(429)));
    // during the wait: no request reaches the host, and a manual start answers BUSY with the wake time
    clock.advance(Duration::from_secs(60));
    assert_eq!(stop_of(f.get("j", &p429.url("/y"), RequestKind::Picture, &no).unwrap_err()).reason, StopReason::RateLimited);
    assert_eq!(p429.requests().len(), 1);
    let busy = f.check_start(&p429.url("/")).unwrap_err();
    assert_eq!((busy.code, busy.retry_after_ms), (ErrorCode::Busy, Some(60_000)));
    assert!(busy.message.contains("2024-10-04 12:02 UTC"), "{}", busy.message);
    // 403 without Retry-After: 1 h, level 1; a second 403 after the wait: 2 h, level 2
    let at = clock.wall_ms_now();
    let s = stop_of(f.get("j", &p403.url("/"), RequestKind::Page, &no).unwrap_err());
    assert_eq!(s.wake_at_ms, Some(at + 3_600_000));
    assert_eq!(row(p403.addr)["wait_level"], 1);
    clock.advance(Duration::from_secs(3_601));
    let at = clock.wall_ms_now();
    let s = stop_of(f.get("j", &p403.url("/"), RequestKind::Page, &no).unwrap_err());
    assert_eq!((s.reason, s.wake_at_ms), (StopReason::RateLimited, Some(at + 7_200_000)));
    assert_eq!(row(p403.addr)["wait_level"], 2);
    // 503 with an HTTP-date: the date's wait
    let s = stop_of(f.get("j", &p503.url("/"), RequestKind::Page, &no).unwrap_err());
    assert_eq!(s.wake_at_ms, Some(NOON + 3 * 3_600_000));
}

trait WallNow {
    fn wall_ms_now(&self) -> i64;
}

impl WallNow for FakeClock {
    fn wall_ms_now(&self) -> i64 {
        host_pacing_gate::Clock::wall_ms(self)
    }
}

#[test]
fn wp0367_403_with_marker_is_blocked_and_waits() {
    let fx = Fixture::start(|path| match path {
        "/403" => resp(403, &[("Content-Type", "text/html")], b"<html><title>Attention Required! | Cloudflare</title><div id=cf-chl-widget></div></html>"),
        _ => resp(429, &[("Content-Type", "text/html")], b"<html><div class=\"g-recaptcha\"></div></html>"),
    });
    let other = Fixture::start(|_| resp(429, &[("Content-Type", "text/html")], b"<html><div class=\"g-recaptcha\"></div></html>"));
    let (f, _, store) = fetcher(&[fx.addr, other.addr]);
    let s = stop_of(f.get("j", &fx.url("/403"), RequestKind::Page, &no).unwrap_err());
    assert_eq!((s.reason, s.wake_at_ms), (StopReason::Blocked, Some(NOON + 3_600_000)));
    assert_eq!(store.rows.lock().unwrap()[&host_record_key(&fx.addr.to_string())]["wait_until_ms"].as_i64(), Some(NOON + 3_600_000));
    // a widget marker on a non-2xx answer is blocked too, and its wait is recorded
    let s = stop_of(f.get("j", &other.url("/429"), RequestKind::Picture, &no).unwrap_err());
    assert_eq!((s.reason, s.wake_at_ms), (StopReason::Blocked, Some(NOON + 3_600_000)));
}

#[test]
fn wp0367_challenge_markers_and_control_page() {
    let mut far = "<html><title>Long page</title>".to_string();
    far.push_str(&"x".repeat(70_000));
    far.push_str("challenge-platform");
    let fx = Fixture::start(move |path| match path {
        "/strong" => html("<html><script src=\"/cdn-cgi/challenge-platform/h/b/orchestrate\"></script></html>"),
        "/verify" => html("<html><p>Please verify you are a human</p></html>"),
        "/moment" => html("<html><head><title>Just a moment...</title></head></html>"),
        "/attention" => html("<html><title>Attention Required! | Cloudflare</title></html>"),
        "/denied-body" => html("<html><title>Shop</title><p>Access denied to drafts.</p><img src=a.jpg></html>"),
        "/widget-title" => html("<html><title>h-captcha check</title></html>"),
        "/far" => html(&far),
        p => html(&format!("<html><title>{p}</title><a href=next>next</a><img src=a.jpg></html>")),
    });
    let (f, clock, _) = fetcher(&[fx.addr]);
    let _tick = ticker(clock);
    // three ordinary pages, then a challenge mid-run: 'blocked'
    for page in ["/1", "/2", "/3"] {
        assert!(f.get("j", &fx.url(page), RequestKind::Page, &no).is_ok());
    }
    // WP-0373 MT-02: a challenge answer with a 2xx status is a refusal to the gate (as a 403: an hour), so each
    // marker is asked with a gate of its own; the next request to the host is refused by the gate and does not leave
    for path in ["/strong", "/verify", "/moment", "/attention", "/widget-title"] {
        let (fresh, _, _) = fetcher(&[fx.addr]);
        let s = stop_of(fresh.get("j", &fx.url(path), RequestKind::Page, &no).unwrap_err());
        assert_eq!((s.reason, s.wake_at_ms), (StopReason::Blocked, Some(NOON + 3_600_000)), "{path}");
        let asked = fx.requests().len();
        let next = stop_of(fresh.get("j", &fx.url("/1"), RequestKind::Page, &no).unwrap_err());
        assert_eq!((next.reason, next.wake_at_ms, fx.requests().len()), (StopReason::RateLimited, Some(NOON + 3_600_000), asked), "{path}");
    }
    // a title-only marker outside <title> is not blocked; a strong marker past the first 64 KiB is not read
    let denied = f.get("j", &fx.url("/denied-body"), RequestKind::Page, &no).unwrap();
    assert!(!denied.widget_marker);
    assert!(f.get("j", &fx.url("/far"), RequestKind::Page, &no).is_ok());
    // nested HTML in a picture slot is checked the same way
    assert_eq!(stop_of(f.get("j", &fx.url("/moment"), RequestKind::Picture, &no).unwrap_err()).reason, StopReason::Blocked);
    // the control page: a start page with nothing stops 'blocked'
    assert_eq!(stop_of(f.page_seen("j", &fx.url("/1"), 0, 0, true, false).unwrap_err()).reason, StopReason::Blocked);
}

fn reply(body: Vec<u8>, declared: Option<u64>, encoding: Option<&str>) -> FetchReply {
    FetchReply { status: 200, url: "http://127.0.0.1:9/p".into(), content_type: "image/x".into(), content_encoding: encoding.map(str::to_string), declared_len: declared, body, widget_marker: false }
}

fn jpeg(tail: usize, end: bool) -> Vec<u8> {
    let mut b = vec![0xFF, 0xD8, 0xFF, 0xE0];
    b.extend(vec![0x11; 1_000]);
    if end {
        b.extend([0xFF, 0xD9]);
    }
    b.extend(vec![0x22; tail]);
    b
}

fn crc32(d: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in d {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
    }
    !c
}

/// gzip with stored deflate blocks (no compression library needed).
fn gzip(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 255];
    let chunks: Vec<&[u8]> = data.chunks(65_535).collect();
    for (i, c) in chunks.iter().enumerate() {
        out.push(u8::from(i + 1 == chunks.len()));
        let len = c.len() as u16;
        out.extend(len.to_le_bytes());
        out.extend((!len).to_le_bytes());
        out.extend(*c);
    }
    out.extend(crc32(data).to_le_bytes());
    out.extend((data.len() as u32).to_le_bytes());
    out
}

#[test]
fn wp0367_whole_picture_markers() {
    let (f, _, _) = fetcher(&[]);
    let ok = |b: Vec<u8>| f.check_picture(&reply(b, None, None)).is_ok();
    // JPEG FF D9
    assert!(ok(jpeg(0, true)));
    assert!(!ok(jpeg(0, false)));
    // the marker must lie in the last 64 KiB
    assert!(ok(jpeg(65_000, true)));
    assert!(!ok(jpeg(70_000, true)));
    // PNG IEND chunk
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    png.extend(vec![1; 500]);
    assert!(!ok(png.clone()));
    png.extend([0, 0, 0, 0, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82]);
    assert!(ok(png));
    // GIF 3B
    let mut gif = b"GIF89a".to_vec();
    gif.extend(vec![1; 300]);
    assert!(!ok(gif.clone()));
    gif.push(0x3B);
    assert!(ok(gif));
    // WebP: RIFF size + 8 at most the length
    let webp = |riff: u32, len: usize| {
        let mut b = b"RIFF".to_vec();
        b.extend(riff.to_le_bytes());
        b.extend(b"WEBPVP8 ");
        b.resize(len, 0);
        b
    };
    assert!(ok(webp(992, 1_000)));
    assert!(!ok(webp(5_000, 1_000)));
    // AVIF, HEIC, BMP, TIFF: length only
    let mut avif = vec![0, 0, 0, 0x1C];
    avif.extend(b"ftypavif");
    avif.extend(vec![0; 400]);
    assert!(ok(avif.clone()));
    assert!(f.check_picture(&reply(avif.clone(), Some(400), None)).is_err());
    assert!(f.check_picture(&reply(avif.clone(), Some(412), None)).is_ok());
    // a declared length that differs stops 'short file'; with a Content-Encoding the length check is skipped
    let s = stop_of(f.check_picture(&reply(jpeg(0, true), Some(9_999), None)).unwrap_err());
    assert_eq!(s.reason, StopReason::ShortFile);
    assert!(f.check_picture(&reply(jpeg(0, true), Some(9_999), Some("br"))).is_ok());
    assert!(f.check_picture(&reply(jpeg(0, false), Some(9_999), Some("br"))).is_err(), "the marker is kept");
    // a gzip-encoded answer through the client: ureq decodes it and drops the length; the marker still decides
    let fx = Fixture::start(|path| {
        let body = if path == "/whole" { jpeg(10, true) } else { jpeg(10, false) };
        resp(200, &[("Content-Type", "image/jpeg"), ("Content-Encoding", "gzip")], &gzip(&body))
    });
    let (g, clock, _) = fetcher(&[fx.addr]);
    let whole = g.get("j", &fx.url("/whole"), RequestKind::Picture, &no).unwrap();
    assert_eq!((whole.body, whole.declared_len, whole.content_encoding.clone()), (jpeg(10, true), None, None));
    clock.advance(Duration::from_secs(2));
    let cut = g.get("j", &fx.url("/cut"), RequestKind::Picture, &no).unwrap();
    assert_eq!(stop_of(g.check_picture(&cut).unwrap_err()).reason, StopReason::ShortFile);
}

#[test]
fn wp0367_trailer_after_marker_accepted() {
    let body = jpeg(4_096, true);
    let served = body.clone();
    let fx = Fixture::start(move |_| resp(200, &[("Content-Type", "image/jpeg")], &served));
    let (f, _, _) = fetcher(&[fx.addr]);
    let got = f.get("j", &fx.url("/camera.jpg"), RequestKind::Picture, &no).unwrap();
    assert_eq!((got.body.len(), got.declared_len), (body.len(), Some(body.len() as u64)));
    assert!(f.check_picture(&got).is_ok());
}

#[test]
fn wp0367_nested_html_cap_2_mib() {
    let cap = 2_097_152usize;
    let fx = Fixture::start(move |path| {
        let n = if path == "/at-cap" { cap } else { cap + 1 };
        resp(200, &[("Content-Type", "text/html")], &vec![b'a'; n])
    });
    let (f, clock, _) = fetcher(&[fx.addr]);
    assert_eq!(f.get("j", &fx.url("/at-cap"), RequestKind::Picture, &no).unwrap().body.len(), cap);
    clock.advance(Duration::from_secs(2));
    match f.get("j", &fx.url("/over"), RequestKind::Picture, &no).unwrap_err() {
        FetchFailure::Skip { reason, .. } => assert_eq!(reason, SkipReason::TooLarge),
        other => panic!("{other:?}"),
    }
    // the same body as a page is read (page cap 8 MiB)
    clock.advance(Duration::from_secs(3));
    assert_eq!(f.get("j", &fx.url("/over"), RequestKind::Page, &no).unwrap().body.len(), cap + 1);
}

#[test]
fn wp0367_trace_rows_carry_hosts_only() {
    // A45: a job with skips and a stop writes rows with host names and ports only
    let fx = Fixture::start(|path| match path {
        "/secret-path/404?q=1" => resp(404, &[], b""),
        _ => resp(429, &[("Retry-After", "5")], b""),
    });
    let (clock, store) = (Arc::new(FakeClock::new(NOON)), Arc::new(MemStore::default()));
    let (f, rows) = fetcher_with(&[fx.addr], store, clock.clone(), Some(u64::MAX));
    f.job_start("trace-job", &no).unwrap();
    let _ = f.get("trace-job", &fx.url("/secret-path/404?q=1"), RequestKind::Picture, &no);
    clock.advance(Duration::from_secs(2));
    let s = stop_of(f.get("trace-job", &fx.url("/secret-path/429"), RequestKind::Page, &no).unwrap_err());
    f.job_end("trace-job", Some(&s));
    let rows = rows.lock().unwrap();
    let text = serde_json::to_string(&*rows).unwrap();
    assert!(!text.contains("secret-path") && !text.contains("q=1") && !text.contains("http"), "{text}");
    let stop = &rows.iter().find(|(n, _)| n == "sourcebook_fetch_stop").unwrap().1;
    assert_eq!((stop["status"].as_u64(), stop["host"].as_str()), (Some(429), Some(fx.addr.to_string().as_str())));
    let job = &rows.iter().find(|(n, _)| n == "sourcebook_fetch_job").unwrap().1;
    assert_eq!((job["skipped"]["not found"].as_u64(), job["end_reason"].as_str()), (Some(1), Some("rate limited")));
}
