use super::*;

struct Tracker {
    admission: ImageAdmission,
    refuse_write: bool,
    refuse_finalize: bool,
    finalized: bool,
    replace_output: bool,
}

impl ImageAcquisition for Tracker {
    fn admit_candidate(&mut self, _: &str, _: &[String]) -> Result<ImageAdmission> {
        Ok(self.admission)
    }
    fn admit_variant(&mut self, _: &str) -> Result<ImageAdmission> {
        Ok(self.admission)
    }
    fn before_write(&mut self, _: &str) -> Result<()> {
        if self.refuse_write {
            Err(EngineError::InstallFailed(
                "canceled before image write".into(),
            ))
        } else {
            Ok(())
        }
    }
    fn finalize(&mut self, _: &str, _: &str, _: &[String], path: &Path) -> Result<()> {
        self.finalized = true;
        if self.replace_output {
            let bytes = std::fs::read(path)?;
            std::fs::rename(path, path.with_extension("original"))?;
            std::fs::write(path, bytes)?;
        }
        if self.refuse_finalize {
            Err(EngineError::InstallFailed(
                "canonical image publication refused".into(),
            ))
        } else {
            Ok(())
        }
    }
    fn abort(&mut self) -> Result<()> {
        Ok(())
    }
}

fn tracker() -> Tracker {
    Tracker {
        admission: ImageAdmission::Acquire,
        refuse_write: false,
        refuse_finalize: false,
        finalized: false,
        replace_output: false,
    }
}

fn image_source() -> (String, Vec<u8>, std::thread::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/fixture.jpg", listener.local_addr().unwrap());
    let bytes = vec![7_u8; 8192];
    let payload = bytes.clone();
    let thread = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut request = [0_u8; 8192];
        socket.read(&mut request).unwrap();
        write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",payload.len()).unwrap();
        socket.write_all(&payload).unwrap();
    });
    (url, bytes, thread)
}

fn candidate(url: &str) -> ImageCandidate {
    ImageCandidate {
        page_url: "https://example.com/gallery".into(),
        urls: vec![url.into()],
        skip_profile: false,
    }
}

#[test]
fn wp0343_image_retry_requires_exact_media_bytes_after_interrupted_transfer() {
    for (prefix, expected_retry) in [
        (b"\xff\xd8\xff\xe0fixture".as_slice(), true),
        (b"<!doctype html><title>Sign in</title>".as_slice(), false),
    ] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/fixture.jpg", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = [0; 4096];
            socket.read(&mut request).unwrap();
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\nContent-Length: 4096\r\nConnection: close\r\n\r\n").unwrap();
            socket.write_all(prefix).unwrap();
        });
        let directory = tempfile::tempdir().unwrap();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(3))).build().into();
        let (status, saved, _, _) = download_candidate_image(
            &agent, &candidate(&url), directory.path(), &mut HashSet::new(), &[], None, &mut tracker(), None,
        ).unwrap();
        server.join().unwrap();
        assert_eq!(matches!(&status, CandidateStatus::Retryable { url: actual, .. } if actual == &url), expected_retry, "{status:?}");
        assert!(saved.is_none());
    }
}

#[test]
fn wp0341_deleted_image_callback_runs_before_any_resource_network_request() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/fixture.jpg", listener.local_addr().unwrap());
    let directory = tempfile::tempdir().unwrap();
    let agent: ureq::Agent = ureq::Agent::config_builder().build().into();
    let mut tracker = tracker();
    tracker.admission = ImageAdmission::Deleted;
    let result = download_candidate_image(
        &agent,
        &candidate(&url),
        directory.path(),
        &mut HashSet::new(),
        &[],
        None,
        &mut tracker,
        None,
    )
    .unwrap();
    assert!(matches!(result.0, CandidateStatus::SkippedDeleted));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
}

#[test]
fn wp0341_image_cancellation_before_write_leaves_no_bytes_or_false_finalization() {
    let (url, _bytes, server) = image_source();
    let directory = tempfile::tempdir().unwrap();
    let agent: ureq::Agent = ureq::Agent::config_builder().build().into();
    let mut tracker = tracker();
    tracker.refuse_write = true;
    let result = download_candidate_image(
        &agent,
        &candidate(&url),
        directory.path(),
        &mut HashSet::new(),
        &[],
        None,
        &mut tracker,
        None,
    );
    server.join().unwrap();
    assert!(result
        .unwrap_err()
        .to_string()
        .contains("canceled before image write"));
    assert!(!tracker.finalized);
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
}

#[test]
fn wp0341_image_finalization_failure_removes_only_newly_written_unregistered_bytes() {
    for preexisting in [false, true] {
        let (url, bytes, server) = image_source();
        let directory = tempfile::tempdir().unwrap();
        let digest = hex::encode(Sha256::digest(&bytes));
        let path = directory
            .path()
            .join(format!("fixture_{}.jpg", &digest[..12]));
        if preexisting {
            std::fs::write(&path, &bytes).unwrap();
        }
        let agent: ureq::Agent = ureq::Agent::config_builder().build().into();
        let mut tracker = tracker();
        tracker.refuse_finalize = true;
        let result = download_candidate_image(
            &agent,
            &candidate(&url),
            directory.path(),
            &mut HashSet::new(),
            &[],
            None,
            &mut tracker,
            None,
        );
        server.join().unwrap();
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("canonical image publication refused"));
        assert_eq!(path.exists(), preexisting);
        if preexisting {
            assert_eq!(std::fs::read(path).unwrap(), bytes);
        }
    }
}

#[test]
fn wp0341_image_output_collision_preserves_existing_file() {
    let (url, bytes, server) = image_source();
    let directory = tempfile::tempdir().unwrap();
    let digest = hex::encode(Sha256::digest(&bytes));
    let path = directory
        .path()
        .join(format!("fixture_{}.jpg", &digest[..12]));
    std::fs::write(&path, b"unrelated existing bytes").unwrap();
    let agent: ureq::Agent = ureq::Agent::config_builder().build().into();
    let mut tracker = tracker();
    let result = download_candidate_image(
        &agent,
        &candidate(&url),
        directory.path(),
        &mut HashSet::new(),
        &[],
        None,
        &mut tracker,
        None,
    );
    server.join().unwrap();
    assert!(result
        .unwrap_err()
        .to_string()
        .contains("existing file was preserved"));
    assert_eq!(std::fs::read(path).unwrap(), b"unrelated existing bytes");
    assert!(!tracker.finalized);
}



#[test]
fn wp0341_failed_publication_preserves_replacement_with_identical_bytes() {
    let (url, bytes, server) = image_source();
    let directory = tempfile::tempdir().unwrap();
    let digest = hex::encode(Sha256::digest(&bytes));
    let output = directory.path().join(format!("fixture_{}.jpg", &digest[..12]));
    let agent: ureq::Agent = ureq::Agent::config_builder().build().into();
    let mut tracker = tracker();
    tracker.replace_output = true;
    tracker.refuse_finalize = true;
    let result = download_candidate_image(&agent, &candidate(&url), directory.path(), &mut HashSet::new(), &[], None, &mut tracker, None);
    server.join().unwrap();
    assert!(result.unwrap_err().to_string().contains("bytes preserved"));
    assert_eq!(std::fs::read(output).unwrap(), bytes);
}

// ---- WP-0367: the Sourcebook hooks with fake ports on a loopback fixture ----

use voxvulgi_kernel::fetch::FetchReply;

/// One request the fixture saw.
#[derive(Clone, Debug)]
struct Seen {
    path: String,
    headers: Vec<(String, String)>,
    at: std::time::Instant,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }
}

/// A loopback fixture: `routes` answer by path (`302 <location>`, `404`, `html <body>`, or a
/// picture), every request is logged; it stops with the test.
struct Fixture {
    base: String,
    log: std::sync::Arc<std::sync::Mutex<Vec<Seen>>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

const PICTURE: [u8; 2] = [0xFF, 0xD8];

fn picture(seed: u8) -> Vec<u8> {
    let mut bytes = PICTURE.to_vec();
    bytes.extend(std::iter::repeat_n(seed, 8190));
    bytes
}

impl Fixture {
    fn start(routes: Vec<(&'static str, String)>) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (seen, stopped) = (log.clone(), stop.clone());
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                if stopped.load(std::sync::atomic::Ordering::SeqCst) { break; }
                let Ok(mut socket) = socket else { continue };
                socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut request = Vec::new();
                let mut chunk = [0_u8; 4096];
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    match socket.read(&mut chunk) { Ok(0) | Err(_) => break, Ok(n) => request.extend_from_slice(&chunk[..n]) }
                }
                let text = String::from_utf8_lossy(&request).into_owned();
                let mut lines = text.split("\r\n");
                let path = lines.next().and_then(|line| line.split(' ').nth(1)).unwrap_or("").to_owned();
                let headers = lines.filter_map(|line| line.split_once(':'))
                    .map(|(key, value)| (key.trim().to_owned(), value.trim().to_owned())).collect();
                seen.lock().unwrap().push(Seen { path: path.clone(), headers, at: std::time::Instant::now() });
                let route = routes.iter().find(|(route, _)| *route == path).map(|(_, answer)| answer.as_str());
                let (head, body) = match route {
                    Some(answer) if answer.starts_with("302 ") =>
                        (format!("HTTP/1.1 302 Found\r\nLocation: {}\r\nContent-Length: 0", &answer[4..]), Vec::new()),
                    Some(answer) if answer.starts_with("html ") =>
                        ("HTTP/1.1 200 OK\r\nContent-Type: text/html".to_owned(), answer[5..].as_bytes().to_vec()),
                    Some(answer) if answer.starts_with("picture ") =>
                        ("HTTP/1.1 200 OK\r\nContent-Type: image/jpeg".to_owned(), picture(answer[8..].parse().unwrap())),
                    _ => ("HTTP/1.1 404 Not Found\r\nContent-Type: text/plain".to_owned(), b"missing".to_vec()),
                };
                let _ = write!(socket, "{head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = socket.write_all(&body);
            }
        });
        Self { base, log, stop }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    fn seen(&self) -> Vec<Seen> {
        self.log.lock().unwrap().clone()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = std::net::TcpStream::connect(self.base.trim_start_matches("http://"));
    }
}

/// A gallery: the start page with two pictures and a next link (a path with no gallery hint, so it
/// is no picture candidate), a second page with one picture.
fn gallery() -> Fixture {
    Fixture::start(vec![
        ("/gallery", "html <a href=\"/pics/one.jpg\"><img src=\"/pics/one.jpg\"></a><img src=\"/pics/two.jpg\"><a href=\"/second\">next</a>".into()),
        ("/second", "html <img src=\"/pics/three.jpg\">".into()),
        ("/pics/one.jpg", "picture 1".into()),
        ("/pics/two.jpg", "picture 2".into()),
        ("/pics/three.jpg", "picture 3".into()),
    ])
}

/// A fetch port that sends each request itself (its own agent: no cookie, no redirect) and
/// records it; `refuse` answers a failure for a path instead.
struct FakePort {
    agent: ureq::Agent,
    start: std::sync::Mutex<Option<FetchFailure>>,
    refuse: std::sync::Mutex<Vec<(String, FetchFailure)>>,
    calls: std::sync::Mutex<Vec<(RequestKind, String)>>,
    pages: std::sync::Mutex<Vec<(String, bool)>>,
    ends: std::sync::Mutex<Vec<Option<FetchStop>>>,
}

impl FakePort {
    fn new() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            agent: ureq::Agent::config_builder().proxy(None).max_redirects(0).http_status_as_error(false)
                .user_agent("wp0367-fake-port").build().into(),
            start: Default::default(), refuse: Default::default(), calls: Default::default(),
            pages: Default::default(), ends: Default::default(),
        })
    }
    fn refuse(&self, path: &str, failure: FetchFailure) {
        self.refuse.lock().unwrap().push((path.to_owned(), failure));
    }
    fn calls(&self) -> Vec<(RequestKind, String)> {
        self.calls.lock().unwrap().clone()
    }
    fn ends(&self) -> Vec<Option<FetchStop>> {
        self.ends.lock().unwrap().clone()
    }
}

impl FetchPort for FakePort {
    fn client_name(&self) -> String {
        "wp0367-fake-port".into()
    }
    fn job_start(&self, _: &str, _: &dyn Fn() -> bool) -> std::result::Result<(), FetchFailure> {
        self.start.lock().unwrap().take().map_or(Ok(()), Err)
    }
    fn get(&self, _: &str, url: &str, kind: RequestKind, _: &dyn Fn() -> bool) -> std::result::Result<FetchReply, FetchFailure> {
        self.calls.lock().unwrap().push((kind, url.to_owned()));
        let path = Url::parse(url).unwrap().path().to_owned();
        if let Some((_, failure)) = self.refuse.lock().unwrap().iter().find(|(refused, _)| *refused == path) {
            return Err(failure.clone());
        }
        let mut response = self.agent.get(url).call().map_err(|error| FetchFailure::Skip {
            reason: SkipReason::Unsuccessful, sentence: error.to_string() })?;
        let content_type = header_string(&response, "content-type");
        let mut body = Vec::new();
        response.body_mut().as_reader().read_to_end(&mut body).unwrap();
        Ok(FetchReply { status: response.status().as_u16(), url: url.to_owned(), content_type, content_encoding: None,
            declared_len: None, body, widget_marker: false })
    }
    fn check_picture(&self, _: &FetchReply) -> std::result::Result<(), FetchFailure> {
        Ok(())
    }
    fn page_seen(&self, _: &str, page_url: &str, _: usize, _: usize, first: bool, _: bool) -> std::result::Result<(), FetchFailure> {
        self.pages.lock().unwrap().push((page_url.to_owned(), first));
        Ok(())
    }
    fn job_end(&self, _: &str, stop: Option<&FetchStop>) {
        self.ends.lock().unwrap().push(stop.cloned());
    }
}

/// A Sourcebook-mode acquisition over a fake port: the capture port stores every chosen picture
/// (or fails or panics when told to) and the calls are recorded.
struct PortTracker {
    port: std::sync::Arc<FakePort>,
    start: Option<FetchStop>,
    captured: Vec<(String, String)>,
    fail_capture: bool,
    panic_capture: bool,
    ended: Vec<Option<FetchStop>>,
}

impl PortTracker {
    fn new(port: &std::sync::Arc<FakePort>) -> Self {
        Self { port: port.clone(), start: None, captured: Vec::new(), fail_capture: false, panic_capture: false, ended: Vec::new() }
    }
}

impl ImageAcquisition for PortTracker {
    fn admit_candidate(&mut self, _: &str, _: &[String]) -> Result<ImageAdmission> { Ok(ImageAdmission::Acquire) }
    fn admit_variant(&mut self, _: &str) -> Result<ImageAdmission> { Ok(ImageAdmission::Acquire) }
    fn before_write(&mut self, _: &str) -> Result<()> { Ok(()) }
    fn finalize(&mut self, _: &str, _: &str, _: &[String], _: &Path) -> Result<()> { Ok(()) }
    fn abort(&mut self) -> Result<()> { Ok(()) }
    fn fetch_port(&self) -> Option<std::sync::Arc<dyn FetchPort>> {
        Some(self.port.clone())
    }
    fn job_key(&self) -> String {
        "wp0367-job".into()
    }
    fn fetch_job_start(&mut self) -> Result<Option<FetchStop>> {
        Ok(self.start.take())
    }
    fn capture_picture(&mut self, _: &str, picture_url: &str, _: &[String], _: &[u8], digest: &str, ext: &str) -> Result<Option<CaptureOutcome>> {
        assert!(!self.panic_capture, "capture panicked for the test");
        if self.fail_capture {
            return Err(EngineError::InstallFailed("the capture port failed for the test".into()));
        }
        self.captured.push((picture_url.to_owned(), digest.to_owned()));
        Ok(Some(CaptureOutcome::Stored { path: std::path::PathBuf::from(format!("{}/{digest}{ext}", &digest[..3])) }))
    }
    fn fetch_job_end(&mut self, stop: Option<&FetchStop>) -> Result<()> {
        self.ended.push(stop.cloned());
        Ok(())
    }
}

fn sourcebook_request(start: &str) -> ImageBatchRequest {
    ImageBatchRequest {
        start_urls: vec![start.to_owned()], max_pages: 20, delay_ms: 0, allow_cross_domain: false,
        follow_content_links: false, skip_url_keywords: Vec::new(), output_subdir: "sourcebook_test".into(), auth_cookie: None,
    }
}

fn crawl_with(request: &ImageBatchRequest, folder: &Path, acquisition: &mut PortTracker) -> Result<ImageBatchSummary> {
    run_image_batch_download_tracked(request, folder, &folder.join("image_manifest.csv"),
        || Ok(false), |_| Ok(()), |_, _, _| Ok(()), acquisition)
}

fn stop(reason: StopReason, sentence: &str) -> FetchStop {
    FetchStop { reason, host: "127.0.0.1".into(), wake_at_ms: None, rule: None, sentence: sentence.into() }
}

#[test]
fn wp0367_operator_image_request_options_unchanged() {
    const CHILD: &str = "VV_WP0367_OPERATOR_OPTIONS_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", "image_batch::tracking_tests::wp0367_operator_image_request_options_unchanged",
            "--nocapture", "--test-threads=1"]).env(CHILD, "1");
        for name in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY", "http_proxy", "https_proxy", "all_proxy", "no_proxy"] {
            child.env_remove(name);
        }
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut child, 0x0800_0000);
        let output = child.output().unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert!(output.status.success() && text.contains("1 passed"), "{text}");
        return;
    }
    let fixture = Fixture::start(vec![
        ("/start", "302 /gallery".into()),
        ("/gallery", "html <img src=\"/pics/one.jpg\"><a href=\"/start/2\">next</a>".into()),
        ("/start/2", "html <p>end</p>".into()),
        ("/pics/one.jpg", "picture 1".into()),
    ]);
    let folder = tempfile::tempdir().unwrap();
    let request = ImageBatchRequest { delay_ms: 600, auth_cookie: Some("session=abc".into()), ..sourcebook_request(&fixture.url("/start")) };
    let summary = run_image_batch_download(&request, folder.path(), &folder.path().join("image_manifest.csv"),
        || Ok(false), |_| Ok(()), |_, _, _| Ok(())).unwrap();
    let seen = fixture.seen();
    let paths: Vec<_> = seen.iter().map(|seen| seen.path.as_str()).collect();
    assert_eq!(paths, ["/start", "/gallery", "/pics/one.jpg", "/start/2"], "the 302 is followed");
    for request in &seen {
        assert_eq!(request.header("user-agent"), Some(DEFAULT_USER_AGENT), "{request:?}");
        if request.path != "/gallery" {
            assert_eq!(request.header("cookie"), Some("session=abc"), "{request:?}");
        }
    }
    assert!(seen[3].at.duration_since(seen[2].at) >= Duration::from_millis(600), "the delay_ms sleep between pages");
    let folder_name = folder.path().join("127.0.0.1").join("images");
    let names: Vec<String> = std::fs::read_dir(&folder_name).unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
    let digest = hex::encode(Sha256::digest(picture(1)));
    assert_eq!(names, [format!("one_{}.jpg", &digest[..12])]);
    assert_eq!(summary.images_downloaded, 1);
    let json = serde_json::to_value(&summary).unwrap();
    assert!(json.get("end_reason").is_none() && json.get("end_sentence").is_none(), "{json}");
}

#[test]
fn wp0367_sourcebook_requests_go_through_the_port() {
    let fixture = gallery();
    let port = FakePort::new();
    let mut acquisition = PortTracker::new(&port);
    let folder = tempfile::tempdir().unwrap();
    let summary = crawl_with(&sourcebook_request(&fixture.url("/gallery")), folder.path(), &mut acquisition).unwrap();
    assert!(fixture.seen().iter().all(|seen| seen.header("user-agent") == Some("wp0367-fake-port")), "{:?}", fixture.seen());
    let calls = port.calls();
    assert_eq!(calls.len(), fixture.seen().len());
    assert_eq!(calls.iter().filter(|(kind, _)| *kind == RequestKind::Page).map(|(_, url)| url.clone()).collect::<Vec<_>>(),
        [fixture.url("/gallery"), fixture.url("/second")]);
    assert_eq!(calls.iter().filter(|(kind, _)| *kind == RequestKind::Picture).count(), 3, "{calls:?}");
    assert_eq!(*port.pages.lock().unwrap(), [(fixture.url("/gallery"), true), (fixture.url("/second"), false)]);
    assert_eq!((summary.pages_crawled, summary.images_downloaded, acquisition.captured.len()), (2, 3, 3));
    assert_eq!(summary.end_reason, None);
}

#[test]
fn wp0367_sourcebook_sends_no_cookie_and_skips_delay() {
    let fixture = gallery();
    let port = FakePort::new();
    let mut acquisition = PortTracker::new(&port);
    let folder = tempfile::tempdir().unwrap();
    // The operator's request fields that would add a cookie and a sleep are set; neither happens.
    let request = ImageBatchRequest { delay_ms: 5_000, auth_cookie: Some("session=abc".into()), ..sourcebook_request(&fixture.url("/gallery")) };
    let started = std::time::Instant::now();
    let summary = crawl_with(&request, folder.path(), &mut acquisition).unwrap();
    assert!(started.elapsed() < Duration::from_millis(5_000), "no delay_ms sleep");
    assert_eq!(summary.pages_crawled, 2);
    assert!(!fixture.seen().is_empty());
    assert!(fixture.seen().iter().all(|seen| seen.header("cookie").is_none()), "{:?}", fixture.seen());
}

#[test]
fn wp0367_sourcebook_makes_no_host_folder() {
    let fixture = gallery();
    let port = FakePort::new();
    let mut acquisition = PortTracker::new(&port);
    let folder = tempfile::tempdir().unwrap();
    let summary = crawl_with(&sourcebook_request(&fixture.url("/gallery")), folder.path(), &mut acquisition).unwrap();
    assert_eq!(summary.images_downloaded, 3);
    let names: Vec<_> = std::fs::read_dir(folder.path()).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(names, ["image_manifest.csv"], "no <host>/images folder, no picture written by the crawler");
}

#[test]
fn wp0367_stop_ends_crawl_with_end_reason() {
    let fixture = gallery();
    let port = FakePort::new();
    let wait = FetchStop { wake_at_ms: Some(42), ..stop(StopReason::RateLimited, "127.0.0.1 asked VoxVulgi to wait.") };
    port.refuse("/pics/two.jpg", FetchFailure::Stop(wait.clone()));
    let mut acquisition = PortTracker::new(&port);
    let folder = tempfile::tempdir().unwrap();
    let summary = crawl_with(&sourcebook_request(&fixture.url("/gallery")), folder.path(), &mut acquisition).unwrap();
    assert_eq!(summary.end_reason.as_deref(), Some("rate limited"));
    assert_eq!(summary.end_sentence.as_deref(), Some(wait.sentence.as_str()));
    assert_eq!(port.calls().last().map(|(_, url)| url.clone()), Some(fixture.url("/pics/two.jpg")), "no request after the stop");
    assert_eq!((summary.pages_crawled, summary.images_downloaded), (1, 1), "the counts so far");
    assert_eq!(port.ends(), [Some(wait.clone())]);
    assert_eq!(acquisition.ended, [Some(wait)]);
}

#[test]
fn wp0367_cancel_at_job_start_is_a_cancel() {
    let fixture = gallery();
    let port = FakePort::new();
    *port.start.lock().unwrap() = Some(FetchFailure::Stop(stop(StopReason::Failed, "The job was cancelled before it took the Sourcebook job slot.")));
    let mut acquisition = PortTracker::new(&port);
    let folder = tempfile::tempdir().unwrap();
    let request = sourcebook_request(&fixture.url("/gallery"));
    let result = run_image_batch_download_tracked(&request, folder.path(), &folder.path().join("image_manifest.csv"),
        || Err(EngineError::JobInterruptedByShutdown), |_| Ok(()), |_, _, _| Ok(()), &mut acquisition);
    assert!(matches!(result, Err(EngineError::JobInterruptedByShutdown)), "{result:?}");
    assert!(fixture.seen().is_empty() && port.calls().is_empty());
    assert!(port.ends().is_empty(), "no slot was taken");
    // A stop at job_start without a cancel ends the job with that stop, also with no request.
    *port.start.lock().unwrap() = Some(FetchFailure::Stop(stop(StopReason::DiskLow, "The disk is full.")));
    let summary = crawl_with(&request, folder.path(), &mut acquisition).unwrap();
    assert_eq!(summary.end_reason.as_deref(), Some("disk low"));
    assert!(fixture.seen().is_empty() && port.ends().is_empty());
}

#[test]
fn wp0367_job_end_once_on_every_exit() {
    let fixture = gallery();
    let request = sourcebook_request(&fixture.url("/gallery"));
    let folder = tempfile::tempdir().unwrap();
    // A normal end.
    let port = FakePort::new();
    crawl_with(&request, folder.path(), &mut PortTracker::new(&port)).unwrap();
    assert_eq!(port.ends(), [None]);
    // An error inside the crawl.
    let port = FakePort::new();
    let mut failing = PortTracker::new(&port);
    failing.fail_capture = true;
    let summary = crawl_with(&request, folder.path(), &mut failing).unwrap();
    assert_eq!(summary.end_reason.as_deref(), Some("failed"));
    assert_eq!(port.ends().len(), 1);
    assert_eq!(failing.ended.len(), 1);
    // An unwinding panic inside the crawl.
    let port = FakePort::new();
    let mut panicking = PortTracker::new(&port);
    panicking.panic_capture = true;
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| crawl_with(&request, folder.path(), &mut panicking)));
    assert!(unwound.is_err());
    assert_eq!(port.ends(), [None], "the slot is released once");
}

#[test]
fn wp0367_skip_is_counted_and_crawl_goes_on() {
    let fixture = gallery();
    let port = FakePort::new();
    port.refuse("/pics/one.jpg", FetchFailure::Skip { reason: SkipReason::AddressRefused, sentence: "refused".into() });
    port.refuse("/second", FetchFailure::Skip { reason: SkipReason::NotFound, sentence: "gone".into() });
    let mut acquisition = PortTracker::new(&port);
    let folder = tempfile::tempdir().unwrap();
    let summary = crawl_with(&sourcebook_request(&fixture.url("/gallery")), folder.path(), &mut acquisition).unwrap();
    assert_eq!(summary.failure_reasons.get("address refused"), Some(&1));
    assert_eq!(summary.page_failure_reasons.get("not found"), Some(&1));
    assert_eq!((summary.pages_crawled, summary.images_downloaded, summary.end_reason), (1, 1, None));
    assert_eq!(acquisition.captured.len(), 1);
}

#[test]
fn wp0367_second_link_reaches_capture() {
    let fixture = Fixture::start(vec![
        ("/gallery", "html <img src=\"/pics/one.jpg\"><img src=\"/pics/copy.jpg\">".into()),
        ("/pics/one.jpg", "picture 5".into()),
        ("/pics/copy.jpg", "picture 5".into()),
    ]);
    let port = FakePort::new();
    let mut acquisition = PortTracker::new(&port);
    let folder = tempfile::tempdir().unwrap();
    crawl_with(&sourcebook_request(&fixture.url("/gallery")), folder.path(), &mut acquisition).unwrap();
    let digest = hex::encode(Sha256::digest(picture(5)));
    assert_eq!(acquisition.captured, [(fixture.url("/pics/one.jpg"), digest.clone()), (fixture.url("/pics/copy.jpg"), digest)]);
}

#[test]
fn wp0367_crawl_error_becomes_failed_stop() {
    let fixture = gallery();
    let port = FakePort::new();
    let mut acquisition = PortTracker::new(&port);
    acquisition.fail_capture = true;
    let folder = tempfile::tempdir().unwrap();
    let summary = crawl_with(&sourcebook_request(&fixture.url("/gallery")), folder.path(), &mut acquisition).unwrap();
    assert_eq!(summary.end_reason.as_deref(), Some("failed"));
    assert_eq!(summary.end_sentence.as_deref(), Some("the capture port failed for the test"));
    assert_eq!(summary.pages_crawled, 1, "the counts so far");
    let ends = port.ends();
    assert_eq!(ends.len(), 1);
    assert_eq!(ends[0].as_ref().map(|stop| stop.reason), Some(StopReason::Failed));
    assert_eq!(ends[0].as_ref().map(|stop| stop.host.as_str()), fixture.base.strip_prefix("http://"));
}

#[test]
fn wp0367_start_page_skip_is_blocked_stop() {
    let fixture = Fixture::start(vec![("/text", "picture 1".into())]);
    for (start, refused) in [("/missing", None), ("/refused", Some(SkipReason::HostRefused)), ("/text", None)] {
        let port = FakePort::new();
        if let Some(reason) = refused {
            port.refuse(start, FetchFailure::Skip { reason, sentence: "refused".into() });
        }
        let mut acquisition = PortTracker::new(&port);
        let folder = tempfile::tempdir().unwrap();
        let summary = crawl_with(&sourcebook_request(&fixture.url(start)), folder.path(), &mut acquisition).unwrap();
        assert_eq!(summary.end_reason.as_deref(), Some("blocked"), "{start}");
        assert_eq!(summary.end_sentence.as_deref(), Some(START_PAGE_UNREADABLE), "{start}");
        assert!(summary.page_failure_reasons.is_empty() && summary.pages_crawled == 0, "{start}: {summary:?}");
        assert_eq!(port.calls().len(), 1, "{start}");
    }
}
