//! WP-0367 A20, A24 (decisions http-client, client-name, fixes F4): the agent's configuration and the fixed header set
//! on the wire.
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

use voxvulgi_gates::client::{ACCEPT, TIMEOUT_GLOBAL, TIMEOUT_RESOLVE};
use voxvulgi_gates::{build_agent, client_name, AddressPolicy, GuardedResolver};

fn no() -> bool {
    false
}

#[test]
fn wp0367_client_config_and_headers() {
    assert_eq!(client_name("0.2.1"), "VoxVulgi/0.2.1 (personal archive)");
    let agent = build_agent(GuardedResolver::new(AddressPolicy { permit: vec![], names: false, public: false }, None), &client_name("0.2.1"));
    let config = agent.config();
    assert!(config.proxy().is_none(), "environment proxies are ignored");
    assert_eq!(config.max_redirects(), 0);
    assert!(!config.http_status_as_error());
    assert_eq!((config.timeouts().global, config.timeouts().resolve), (Some(TIMEOUT_GLOBAL), Some(TIMEOUT_RESOLVE)));
    assert_eq!((TIMEOUT_GLOBAL.as_secs(), TIMEOUT_RESOLVE.as_secs()), (30, 10));

    // on the wire: a site that sets a cookie never gets it back; same-host redirects carry no Referer
    let fx = Fixture::start(|path| match path {
        "/first" => resp(200, &[("Content-Type", "text/html"), ("Set-Cookie", "sid=abc; Path=/")], b"<a href=x>x</a>"),
        "/hop" => resp(302, &[("Location", "/second"), ("Set-Cookie", "sid=def")], b""),
        _ => resp(200, &[("Content-Type", "image/gif")], b"GIF89a;"),
    });
    let (f, clock, _) = fetcher(&[fx.addr]);
    assert_eq!(FetchPort::client_name(&f), "VoxVulgi/0.2.1 (personal archive)");
    f.get("j", &fx.url("/first"), RequestKind::Page, &no).unwrap();
    for (path, kind) in [("/hop", RequestKind::Page), ("/pic", RequestKind::Picture)] {
        let done = Arc::new(AtomicBool::new(false));
        let (c, d) = (clock.clone(), done.clone());
        let tick = std::thread::spawn(move || {
            while !d.load(Ordering::SeqCst) {
                c.advance(Duration::from_secs(1));
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        f.get("j", &fx.url(path), kind, &no).unwrap();
        done.store(true, Ordering::SeqCst);
        tick.join().unwrap();
    }
    let log = fx.requests();
    assert_eq!(log.len(), 4);
    let allowed = ["host", "user-agent", "accept", "accept-encoding", "connection"];
    for req in &log {
        let names: Vec<&str> = req.headers.iter().map(|(k, _)| k.as_str()).collect();
        assert!(names.iter().all(|n| allowed.contains(n)), "{}: {names:?}", req.path);
        assert!(names.contains(&"user-agent") && names.contains(&"accept"), "{}: {names:?}", req.path);
        let value = |n: &str| req.headers.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str());
        assert_eq!(value("user-agent"), Some("VoxVulgi/0.2.1 (personal archive)"));
        assert_eq!(value("accept"), Some(ACCEPT));
        for never in ["cookie", "authorization", "referer", "proxy-authorization"] {
            assert!(value(never).is_none(), "{} carried {never}", req.path);
        }
    }
}
