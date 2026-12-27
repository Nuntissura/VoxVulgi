//! WP-0367 (decisions fixes, limits, host-gate, fixture-host; A22, A26 to A30, A45): the Fetcher against std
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

fn no() -> bool {
    false
}

fn skip_reason(f: FetchFailure) -> SkipReason {
    match f {
        FetchFailure::Skip { reason, .. } => reason,
        other => panic!("not a skip: {other:?}"),
    }
}

fn stop_reason(f: FetchFailure) -> StopReason {
    match f {
        FetchFailure::Stop(s) => s.reason,
        other => panic!("not a stop: {other:?}"),
    }
}

#[test]
fn wp0367_fixture_origin_parsing() {
    let two = parse_fixture_origins("http://127.0.0.1:5001/,http://127.0.0.1:65535/").unwrap();
    assert_eq!(two, vec!["127.0.0.1:5001".parse::<SocketAddr>().unwrap(), "127.0.0.1:65535".parse().unwrap()]);
    assert_eq!(parse_fixture_origins("http://127.0.0.1:1/").unwrap().len(), 1);
    let four = (1..=4).map(|p| format!("http://127.0.0.1:{p}/")).collect::<Vec<_>>().join(",");
    assert_eq!(parse_fixture_origins(&four).unwrap().len(), 4);
    let sentence = "Sourcebook fixture origins must be 1 to 4 different http://127.0.0.1:<port>/ origins.";
    let five = (1..=5).map(|p| format!("http://127.0.0.1:{p}/")).collect::<Vec<_>>().join(",");
    for bad in [
        "", five.as_str(), "http://127.0.0.1:5001/,http://127.0.0.1:5001/", "http://127.0.0.1:0/", "http://127.0.0.1:65536/",
        "http://127.0.0.1:5001", "https://127.0.0.1:5001/", "http://localhost:5001/", "http://127.0.0.2:5001/",
        "http://127.0.0.1:5001/x", "http://127.0.0.1:/", "http://127.0.0.1:05001/", " http://127.0.0.1:5001/", "http://[::1]:5001/",
    ] {
        assert_eq!(parse_fixture_origins(bad).unwrap_err(), sentence, "{bad:?}");
    }
}

#[test]
fn wp0367_provider_domains() {
    let fx = Fixture::start(|_| resp(200, &[("Content-Type", "text/html")], b"<a href=x>x</a>"));
    let (f, _, _) = fetcher(&[fx.addr]);
    for (domain, pointer) in voxvulgi_gates::rules::SUBSCRIPTION_DOMAINS.iter().map(|d| (*d, "add the account as a subscription"))
        .chain(voxvulgi_gates::rules::OUT_OF_REACH_DOMAINS.iter().map(|d| (*d, "out of reach in this version")))
    {
        for host in [domain.to_string(), format!("img.{domain}"), format!("{}.", domain.to_uppercase())] {
            for kind in [RequestKind::Page, RequestKind::Picture] {
                match f.get("j", &format!("https://{host}/p.jpg"), kind, &no).unwrap_err() {
                    FetchFailure::Skip { reason, sentence } => {
                        assert_eq!(reason, SkipReason::HostRefused, "{host}");
                        assert!(sentence.contains(pointer), "{sentence}");
                    }
                    other => panic!("{host}: {other:?}"),
                }
            }
        }
        let refused = f.check_start(&format!("https://www.{domain}/watch")).unwrap_err();
        assert_eq!(refused.code, ErrorCode::NotPermitted);
        assert!(refused.message.contains(pointer), "{}", refused.message);
    }
    // a name that only ends with a listed name is not refused for it (it is still a name: live off)
    match f.get("j", "https://notyoutube.com/", RequestKind::Page, &no).unwrap_err() {
        FetchFailure::Stop(s) => assert_eq!((s.reason, s.rule.as_deref()), (StopReason::AddressRefused, Some("name_lookup_off"))),
        other => panic!("{other:?}"),
    }
    let x = f.check_start("https://x.com/someone").unwrap_err();
    assert!(x.message.contains("out of reach in this version"), "{}", x.message);
    assert_eq!(fx.conns.load(Ordering::SeqCst), 0);
}

#[test]
fn wp0367_trailing_dot_host_refused() {
    let key = |u: &str| host_key(&url::Url::parse(u).unwrap());
    assert_eq!(key("http://Example.COM.:8080/a").as_deref(), Some("example.com:8080"));
    assert_eq!(key("https://example.com:443/").as_deref(), Some("example.com"));
    assert_eq!(key("http://127.0.0.1:80/").as_deref(), Some("127.0.0.1"));
    assert_eq!(key("http://[::1]:8080/").as_deref(), Some("[::1]:8080"));
    let (f, _, _) = fetcher(&[]);
    for url in ["http://youtube.com./v", "http://I.YTIMG.COM./a.jpg", "http://pbs.twimg.com./b.jpg"] {
        assert_eq!(skip_reason(f.get("j", url, RequestKind::Picture, &no).unwrap_err()), SkipReason::HostRefused, "{url}");
    }
    assert_eq!(f.check_start("https://youtube.com./v").unwrap_err().code, ErrorCode::NotPermitted);
}

#[test]
fn wp0367_status_rules() {
    let fx = Fixture::start(|path| match path {
        "/404" => resp(404, &[], b"gone"),
        "/410" => resp(410, &[], b""),
        "/500" => resp(500, &[], b""),
        "/302" => resp(302, &[], b""),
        "/ok" => resp(200, &[("Content-Type", "text/html")], b"<a href=x>x</a>"),
        _ => resp(418, &[], b""),
    });
    let (f, clock, _) = fetcher(&[fx.addr, "127.0.0.1:1".parse().unwrap()]);
    let get = |path: &str| {
        clock.advance(Duration::from_secs(3));
        f.get("j", &fx.url(path), RequestKind::Page, &no)
    };
    assert_eq!(skip_reason(get("/404").unwrap_err()), SkipReason::NotFound);
    assert_eq!(skip_reason(get("/410").unwrap_err()), SkipReason::NotFound);
    assert_eq!(skip_reason(get("/500").unwrap_err()), SkipReason::Unsuccessful);
    assert_eq!(skip_reason(get("/302").unwrap_err()), SkipReason::Unsuccessful, "3xx without Location");
    assert_eq!(skip_reason(get("/418").unwrap_err()), SkipReason::Unsuccessful);
    let ok = get("/ok").unwrap();
    assert_eq!((ok.status, ok.url.as_str(), ok.widget_marker), (200, fx.url("/ok").as_str(), false));
    // a permitted origin with no listener: could not connect, a skip
    match f.get("j", "http://127.0.0.1:1/", RequestKind::Page, &no).unwrap_err() {
        FetchFailure::Skip { reason, sentence } => assert!(reason == SkipReason::Unsuccessful && sentence.contains("could not connect"), "{sentence}"),
        other => panic!("{other:?}"),
    }
    // a link that is not http or https
    assert_eq!(skip_reason(f.get("j", "ftp://127.0.0.1/x", RequestKind::Picture, &no).unwrap_err()), SkipReason::Unsuccessful);
}

#[test]
fn wp0367_byte_caps() {
    let mib = 1_048_576usize;
    let fx = Fixture::start(move |path| match path {
        "/8" => resp(200, &[("Content-Type", "text/html")], &vec![b'a'; 8 * mib]),
        "/8plus" => resp(200, &[("Content-Type", "text/html")], &vec![b'a'; 8 * mib + 1]),
        "/9" => resp(200, &[("Content-Type", "text/html")], &vec![b'a'; 9 * mib]),
        "/63" => resp(200, &[("Content-Type", "image/png")], &vec![0u8; 63 * mib]),
        "/65" => resp(200, &[("Content-Type", "image/png")], &vec![0u8; 65 * mib]),
        "/html3" => resp(200, &[("Content-Type", "text/html")], &vec![b'a'; 3 * mib]),
        _ => resp(200, &[("Content-Type", "text/html")], &vec![b'a'; 2 * mib]),
    });
    let (f, clock, _) = fetcher(&[fx.addr]);
    let get = |path: &str, kind| {
        clock.advance(Duration::from_secs(3));
        f.get("j", &fx.url(path), kind, &no)
    };
    assert_eq!(get("/8", RequestKind::Page).unwrap().body.len(), 8 * mib);
    assert_eq!(skip_reason(get("/8plus", RequestKind::Page).unwrap_err()), SkipReason::TooLarge);
    assert_eq!(skip_reason(get("/9", RequestKind::Page).unwrap_err()), SkipReason::TooLarge);
    assert_eq!(get("/63", RequestKind::Picture).unwrap().body.len(), 63 * mib);
    assert_eq!(skip_reason(get("/65", RequestKind::Picture).unwrap_err()), SkipReason::TooLarge);
    assert_eq!(get("/html2", RequestKind::Picture).unwrap().body.len(), 2 * mib, "nested HTML at the 2 MiB cap");
    assert_eq!(skip_reason(get("/html3", RequestKind::Picture).unwrap_err()), SkipReason::TooLarge);
}

#[test]
fn wp0367_short_body_after_declared_length_reaches_check() {
    let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0];
    jpeg.extend(vec![7u8; 2_996]);
    let cut = jpeg.clone();
    let fx = Fixture::start(move |path| {
        let ct = if path == "/page" { "text/html" } else { "image/jpeg" };
        resp(200, &[("Content-Type", ct), ("Content-Length", "10000")], &cut)
    });
    let (f, clock, _) = fetcher(&[fx.addr]);
    let reply = f.get("j", &fx.url("/pic"), RequestKind::Picture, &no).unwrap();
    assert_eq!((reply.body.len(), reply.declared_len), (3_000, Some(10_000)));
    assert_eq!(stop_reason(f.check_picture(&reply).unwrap_err()), StopReason::ShortFile);
    clock.advance(Duration::from_secs(3));
    assert_eq!(skip_reason(f.get("j", &fx.url("/page"), RequestKind::Page, &no).unwrap_err()), SkipReason::Unsuccessful);
}

#[test]
fn wp0367_unknown_free_space_is_disk_low() {
    let (clock, store) = (Arc::new(FakeClock::new(NOON)), Arc::new(MemStore::default()));
    for free in [None, Some(19_999_999_999), Some(24_999_999_999)] {
        let (f, rows) = fetcher_with(&[], store.clone(), clock.clone(), free);
        match f.job_start("disk", &no).unwrap_err() {
            FetchFailure::Stop(s) => assert!(s.reason == StopReason::DiskLow && s.sentence.contains("disk"), "{s:?}"),
            other => panic!("{other:?}"),
        }
        let rows = rows.lock().unwrap();
        assert_eq!(rows.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["sourcebook_fetch_job", "sourcebook_fetch_stop"]);
        assert_eq!(rows[1].1["reason"], "disk low");
    }
}

#[test]
fn wp0367_sb_host_store_failure_stops() {
    let fx = Fixture::start(|_| resp(200, &[("Content-Type", "text/html")], b"<a href=x>x</a>"));
    let (f, _, store) = fetcher(&[fx.addr]);
    store.fail.store(true, Ordering::SeqCst);
    match f.get("j", &fx.url("/"), RequestKind::Page, &no).unwrap_err() {
        FetchFailure::Stop(s) => assert!(s.reason == StopReason::Failed && s.sentence.contains("pacing state"), "{s:?}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(fx.conns.load(Ordering::SeqCst), 0, "no request without a saved permit");
}

#[test]
fn wp0367_widget_marker_flag_and_page_seen() {
    let fx = Fixture::start(|path| match path {
        "/widget" => resp(200, &[("Content-Type", "text/html")], b"<html><title>Contact</title><div class=\"g-recaptcha\"></div></html>"),
        _ => resp(200, &[("Content-Type", "text/html")], b"<html><title>Plain</title></html>"),
    });
    let (f, clock, _) = fetcher(&[fx.addr]);
    let widget = f.get("j", &fx.url("/widget"), RequestKind::Page, &no).unwrap();
    assert!(widget.widget_marker);
    clock.advance(Duration::from_secs(3));
    assert!(!f.get("j", &fx.url("/plain"), RequestKind::Page, &no).unwrap().widget_marker);
    // page_seen: widget and nothing else stops 'blocked'; with a picture or a link it does not
    assert_eq!(stop_reason(f.page_seen("j", &widget.url, 0, 0, false, true).unwrap_err()), StopReason::Blocked);
    assert!(f.page_seen("j", &widget.url, 1, 0, false, true).is_ok());
    assert!(f.page_seen("j", &widget.url, 0, 1, false, true).is_ok());
    assert!(f.page_seen("j", &widget.url, 0, 0, false, false).is_ok(), "an empty later page without a widget is not blocked");
    // the control page: the first page with nothing stops 'blocked' with the sentence of F7
    match f.page_seen("j", &widget.url, 0, 0, true, false).unwrap_err() {
        FetchFailure::Stop(s) => {
            assert_eq!(s.reason, StopReason::Blocked);
            assert_eq!(s.sentence, "The site's start page held nothing VoxVulgi could read; it was not counted as empty.");
            assert_eq!(s.host, fx.addr.to_string());
        }
        other => panic!("{other:?}"),
    }
    assert!(f.page_seen("j", &widget.url, 3, 0, true, false).is_ok());
}

#[test]
fn wp0367_widget_marker_page_with_pictures_not_blocked() {
    let page = b"<html><title>Gallery</title><form><div class=\"g-recaptcha\" data-sitekey=\"k\"></div><script src=\"https://hcaptcha.com/1/api.js\"></script></form><img src=\"a.jpg\"></html>";
    let fx = Fixture::start(move |_| resp(200, &[("Content-Type", "text/html; charset=utf-8")], page));
    let (f, _, _) = fetcher(&[fx.addr]);
    let reply = f.get("j", &fx.url("/gallery"), RequestKind::Page, &no).unwrap();
    assert!(reply.widget_marker);
    assert!(f.page_seen("j", &reply.url, 1, 0, true, reply.widget_marker).is_ok());
}

#[test]
fn wp0367_job_slot_one_at_a_time() {
    let (clock, store) = (Arc::new(FakeClock::new(NOON)), Arc::new(MemStore::default()));
    let (f, rows) = fetcher_with(&[], store, clock, Some(u64::MAX));
    let f = Arc::new(f);
    f.job_start("job-a", &no).unwrap();
    let started = Arc::new(AtomicBool::new(false));
    let (f2, s2) = (f.clone(), started.clone());
    let waiter = std::thread::spawn(move || {
        f2.job_start("job-b", &no).unwrap();
        s2.store(true, Ordering::SeqCst);
    });
    std::thread::sleep(Duration::from_millis(700));
    assert!(!started.load(Ordering::SeqCst), "job-b ran beside job-a");
    // a job that is cancelled while it waits gets no slot
    let cancelled = || true;
    assert_eq!(stop_reason(f.job_start("job-c", &cancelled).unwrap_err()), StopReason::Failed);
    f.job_end("job-a", None);
    waiter.join().unwrap();
    assert!(started.load(Ordering::SeqCst));
    let stop = voxvulgi_kernel::fetch::FetchStop { reason: StopReason::RateLimited, host: "127.0.0.1:9".into(), wake_at_ms: Some(5), rule: None, sentence: "s".into() };
    f.job_end("job-b", Some(&stop));
    // the slot is free again
    f.job_start("job-d", &no).unwrap();
    f.job_end("job-d", None);
    // A45: the rows carry exactly their fields
    let rows = rows.lock().unwrap();
    let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    for (name, row) in rows.iter() {
        match name.as_str() {
            "sourcebook_fetch_job" => assert_eq!(keys(row), ["elapsed_ms", "end_reason", "job_id", "pages", "pictures_stored", "second_finds", "skipped"]),
            "sourcebook_fetch_stop" => {
                assert_eq!(keys(row), ["host", "job_id", "reason", "rule", "status", "wake_at_ms"]);
                assert_eq!(row["reason"], "rate limited");
            }
            other => panic!("unexpected row {other}"),
        }
    }
    assert_eq!(rows.iter().filter(|(n, _)| n == "sourcebook_fetch_job").count(), 3);
    assert_eq!(rows.iter().filter(|(n, _)| n == "sourcebook_fetch_stop").count(), 1);
}
