//! WP-0367: the Sourcebook mode of the image Acquisition, its enqueue and its authorization.
//!
//! The unit tests build the Acquisition over a store that is never reached. The store tests start
//! the pinned server and are `#[ignore]`d like the other store tests:
//!
//! `cargo test --lib sourcebook_fetch -- --ignored --nocapture --test-threads=4`
//!
//! Nothing outside the temporary directories is written and no network name is contacted.

use super::*;
use crate::sourcebook_fetch_port::SourcebookPorts;
use std::sync::{Arc, Mutex};
use voxvulgi_kernel::fetch::{
    CaptureInput, CapturePort, CaptureStep, Captured, FetchFailure, FetchPort, FetchReply, FetchStop, RequestKind,
    SkipReason, StopReason,
};
use voxvulgi_kernel::lock_order::{self, LockLevel};

const UNAVAILABLE: &str = "Sourcebook fetching is not available in this profile; the job fetched nothing.";
const REFUSED: &str = "sourcebook source no longer authorizes this job";

/// A fetch port that answers from memory: every page is an HTML page with one link and no picture.
/// `start` answers the start page instead: (status, content type).
#[derive(Default)]
struct MemoryFetch {
    gets: Mutex<Vec<String>>,
    ends: Mutex<Vec<Option<FetchStop>>>,
    start: Mutex<Option<(u16, &'static str)>>,
}

impl FetchPort for MemoryFetch {
    fn client_name(&self) -> String {
        "wp0367-test".into()
    }
    fn job_start(&self, _: &str, _: &dyn Fn() -> bool) -> std::result::Result<(), FetchFailure> {
        Ok(())
    }
    fn get(&self, _: &str, url: &str, _: RequestKind, _: &dyn Fn() -> bool) -> std::result::Result<FetchReply, FetchFailure> {
        self.gets.lock().unwrap().push(url.into());
        let (status, content_type) = self.start.lock().unwrap().unwrap_or((200, "text/html"));
        Ok(FetchReply {
            status, url: url.into(), content_type: content_type.into(), content_encoding: None, declared_len: None,
            body: b"<html><body><a href=\"/elsewhere\">elsewhere</a></body></html>".to_vec(), widget_marker: false,
        })
    }
    fn check_picture(&self, _: &FetchReply) -> std::result::Result<(), FetchFailure> {
        Ok(())
    }
    fn page_seen(&self, _: &str, _: &str, _: usize, _: usize, _: bool, _: bool) -> std::result::Result<(), FetchFailure> {
        Ok(())
    }
    fn job_end(&self, _: &str, stop: Option<&FetchStop>) {
        self.ends.lock().unwrap().push(stop.cloned());
    }
}

/// A capture port over a test folder: `place` answers what the test set; every call is recorded.
/// With `saving`, `settle` enters the save lock as a real capture save does.
struct MemoryCapture {
    root: PathBuf,
    answer: Mutex<Option<Captured>>,
    calls: Mutex<Vec<String>>,
    saving: bool,
}

impl MemoryCapture {
    fn new(root: &Path) -> Arc<Self> {
        Arc::new(Self { root: root.to_path_buf(), answer: Mutex::new(None), calls: Mutex::default(), saving: false })
    }
    fn answer(&self, captured: Captured) {
        *self.answer.lock().unwrap() = Some(captured);
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
    fn call(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }
}

impl CapturePort for MemoryCapture {
    fn ready(&self) -> std::result::Result<(), FetchStop> {
        self.call("ready".into());
        Ok(())
    }
    fn app_data(&self) -> PathBuf {
        self.root.join("profile_data")
    }
    fn store_root(&self) -> PathBuf {
        self.root.join("store")
    }
    fn place(&self, input: &CaptureInput<'_>) -> std::result::Result<Captured, String> {
        self.call(format!("place {} {}", input.picture_link, input.scrape_id));
        Ok(self.answer.lock().unwrap().clone().unwrap_or(Captured::Skipped {
            reason: SkipReason::NotAPicture, sentence: "not a picture".into(),
        }))
    }
    fn settle(&self, _: &CaptureInput<'_>, save_id: &str, item_id: &str) -> std::result::Result<(), String> {
        let _save = self.saving.then(|| lock_order::enter(LockLevel::SaveLock));
        self.call(format!("settle {save_id} {item_id}"));
        Ok(())
    }
    fn refused(&self, _: &CaptureInput<'_>, save_id: &str, reason: &str) -> std::result::Result<(), String> {
        self.call(format!("refused {save_id} {reason}"));
        Ok(())
    }
    fn observe(&self, step: CaptureStep) {
        self.call(format!("{step:?}"));
    }
    fn job_end(&self, job_id: &str) -> std::result::Result<(), String> {
        self.call(format!("job_end {job_id}"));
        Ok(())
    }
}

fn ports(fetch: &Arc<MemoryFetch>, capture: &Arc<MemoryCapture>) -> Arc<SourcebookPorts> {
    Arc::new(SourcebookPorts { fetch: fetch.clone(), capture: capture.clone() })
}

/// A store connection to a port nothing listens on: the unit tests never reach it, and a write
/// they make fails at once.
fn dead_store() -> SurrealTrial {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    SurrealTrial::connect_for_store_test(port, "wp0367".into(), "0".repeat(32)).unwrap()
}

/// The params ENQUEUE_SOURCEBOOK_IMAGE writes for `url`.
fn sourcebook_params(url: &str) -> Value {
    sourcebook_enqueue(url, "127.0.0.1", 20).unwrap().0["job"]["params_json"].as_str().map(serde_json::from_str).unwrap().unwrap()
}

fn run(acquisition: &mut Acquisition<'_>, params: &Value, folder: &Path) -> ImageBatchSummary {
    let request: ImageBatchRequest = serde_json::from_value(params.clone()).unwrap();
    image_batch::run_image_batch_download_tracked(&request, folder, &folder.join("image_manifest.csv"),
        || Ok(false), |_| Ok(()), |_, _, _| Ok(()), acquisition).unwrap()
}

fn picture_input<'a>(bytes: &'a [u8]) -> CaptureInput<'a> {
    CaptureInput { subject_id: None, event_id: None,
        job_id: "job-1", source_id: "source", source_url: "http://127.0.0.1:9/", page_link: "http://127.0.0.1:9/",
        picture_link: "http://127.0.0.1:9/one.jpg", bytes, scrape_id: "0", type_hint: "jpg",
    }
}

#[test]
fn wp0367_owner_job_without_ports_fails_closed() {
    let store = dead_store();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let params = sourcebook_params(&format!("http://{}/gallery", listener.local_addr().unwrap()));
    let folder = tempfile::tempdir().unwrap();
    let mut acquisition = Acquisition::with_params(&store, "job-1", 1, folder.path(), None, None, &params, None);
    assert!(acquisition.sourcebook.is_none() && acquisition.sb_source_id.is_some());
    let summary = run(&mut acquisition, &params, folder.path());
    assert_eq!(summary.end_reason.as_deref(), Some("failed"));
    assert_eq!(summary.end_sentence.as_deref(), Some(UNAVAILABLE));
    assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock, "the fixture logged a request");
}

#[test]
fn wp0367_no_ports_ends_with_stop() {
    let store = dead_store();
    let params = sourcebook_params("http://127.0.0.1:9/gallery");
    let folder = tempfile::tempdir().unwrap();
    let mut acquisition = Acquisition::with_params(&store, "job-1", 1, folder.path(), None, None, &params, None);
    let summary = run(&mut acquisition, &params, folder.path());
    // The job ends succeeded: execute_attempt's post-check fails only no page plus a page reason.
    assert_eq!((summary.pages_crawled, summary.page_failure_reasons.len()), (0, 0));
    let json = serde_json::to_value(&summary).unwrap();
    assert_eq!(json["end_reason"], "failed");
    assert_eq!(json["end_sentence"], UNAVAILABLE);
    let names: Vec<_> = std::fs::read_dir(folder.path()).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(names, ["image_manifest.csv"], "no host folder, no picture");
}

#[test]
fn wp0367_no_ports_skips_capture_port() {
    let store = dead_store();
    let params = sourcebook_params("http://127.0.0.1:9/gallery");
    let folder = tempfile::tempdir().unwrap();
    let mut bare = Acquisition::with_params(&store, "job-1", 1, folder.path(), None, None, &params, None);
    assert!(bare.metadata.is_none(), "metadata keeps today's default");
    assert_eq!(bare.fetch_job_start().unwrap(), None);
    bare.fetch_job_end(None).unwrap();
    let Some(CaptureOutcome::Stop(stop)) = bare.capture_picture("p", "q", &[], b"x", "0", ".jpg").unwrap() else { panic!() };
    assert_eq!((stop.reason, stop.sentence.as_str()), (StopReason::Failed, UNAVAILABLE));

    // With ports both capture uses run: ready at the start, one job end.
    let (fetch, capture) = (Arc::new(MemoryFetch::default()), MemoryCapture::new(folder.path()));
    let origin = Url::parse("http://127.0.0.1:9/").unwrap().origin();
    let mut owned = Acquisition::with_params(&store, "job-1", 1, folder.path(), Some(origin.clone()), None, &params, Some(ports(&fetch, &capture)));
    assert_eq!(owned.metadata.as_ref().map(|paths| paths.base_dir.clone()), Some(folder.path().join("profile_data")));
    assert_eq!(owned.fetch_job_start().unwrap(), None);
    owned.fetch_job_end(None).unwrap();
    assert_eq!(capture.calls(), ["ready", "job_end job-1"]);

    // An operator job: no port, no capture, the worker origin.
    let mut operator = Acquisition::with_params(&store, "job-1", 1, folder.path(), Some(origin.clone()), None,
        &json!({"start_urls":["http://127.0.0.1:9/"]}), Some(ports(&fetch, &capture)));
    assert!(operator.fetch_port().is_none() && operator.sourcebook.is_none() && operator.metadata.is_none());
    assert_eq!(operator.request_origin(), Some(origin));
    assert_eq!(operator.capture_picture("p", "q", &[], b"x", "0", ".jpg").unwrap(), None);
    assert!(owned.request_origin().is_none(), "in Sourcebook mode the port decides (lead ruling R6)");
}

#[test]
fn wp0367_start_source_refusal_is_a_stop() {
    let store = dead_store();
    let params = sourcebook_params("http://127.0.0.1:9/gallery");
    let folder = tempfile::tempdir().unwrap();
    let (fetch, capture) = (Arc::new(MemoryFetch::default()), MemoryCapture::new(folder.path()));
    let mut acquisition = Acquisition::with_params(&store, "job-1", 1, folder.path(), None, None, &params, Some(ports(&fetch, &capture)));
    // The store refuses the authorization (here: it cannot be reached); the refusal is kept.
    acquisition.start_source().unwrap();
    assert_eq!(acquisition.sb_refusal.as_deref(), Some(REFUSED));
    let summary = run(&mut acquisition, &params, folder.path());
    assert_eq!((summary.end_reason.as_deref(), summary.end_sentence.as_deref()), (Some("failed"), Some(REFUSED)));
    assert!(fetch.gets.lock().unwrap().is_empty(), "no request");
    let ends = fetch.ends.lock().unwrap().clone();
    assert_eq!(ends.len(), 1);
    assert_eq!(ends[0].as_ref().map(|stop| stop.sentence.as_str()), Some(REFUSED));
    assert_eq!(capture.calls(), ["job_end job-1"], "the refusal is answered before CapturePort::ready");
}

#[test]
#[should_panic(expected = "lock order violated: EngineWrite then SaveLock")]
fn wp0367_engine_lock_then_save_lock_panics() {
    let store = dead_store();
    let folder = tempfile::tempdir().unwrap();
    let operator = Acquisition::with_params(&store, "job-1", 1, folder.path(), None, None, &json!({}), None);
    assert!(operator.engine_write().is_none(), "operator mode enters no level");
    let fetch = Arc::new(MemoryFetch::default());
    let capture = Arc::new(MemoryCapture {
        root: folder.path().to_path_buf(), answer: Mutex::new(None), calls: Mutex::default(), saving: true,
    });
    let params = sourcebook_params("http://127.0.0.1:9/gallery");
    let acquisition = Acquisition::with_params(&store, "job-1", 1, folder.path(), None, None, &params, Some(ports(&fetch, &capture)));
    // As finalize_guarded holds it: the level, then the writer lock; a capture save inside panics.
    let _order = acquisition.engine_write();
    let _guard = store.writes.lock().unwrap();
    let _ = capture.settle(&picture_input(b"x"), "save", "item");
}

#[test]
fn wp0367_image_request_cannot_carry_owner() {
    let mut params = serde_json::to_value(image_batch::build_image_batch_request(
        vec!["https://example.org/gallery".into()], None, None, None, None, Vec::new(), None, None).unwrap()).unwrap();
    params["sb_owner"] = json!("sourcebook");
    params["sb_source_id"] = json!("ab");
    let request: ImageBatchRequest = serde_json::from_value(params).unwrap();
    let back = serde_json::to_value(&request).unwrap();
    assert!(back.get("sb_owner").is_none() && back.get("sb_source_id").is_none(), "{back}");
}

#[test]
fn wp0367_stored_retry_none_for_sourcebook_job() {
    use crate::surreal_desktop_auto_retry::stored_retry;
    let failure = crate::provider_retry_rules::classify_failure(None, "connection reset");
    let mut work = crate::surreal_trial_work_store::TrialWork::for_test(
        "job-1", "download_image_batch", sourcebook_params("http://127.0.0.1:9/gallery"), "nonce");
    work.track = "image_archive".into();
    // TrialWork::lane() answers 'single' for this work (no source_subscription_id).
    assert_eq!(stored_retry(&work, &failure, "single"), None);
    work.params = json!({"start_urls":["http://127.0.0.1:9/gallery"]});
    assert_eq!(stored_retry(&work, &failure, "single").unwrap()["provider"], "images");
}

#[cfg(windows)]
mod store {
    use super::*;
    use crate::surreal_retry_rules_store_tests::{prepare_store, with_store};

    /// The installed ports are one per process: the tests that install them run one at a time.
    static PORTS: Mutex<()> = Mutex::new(());

    const BUSY: &str = "A Sourcebook fetch of this source is already queued or running.";
    const FULL: &str = "Sourcebook may own at most 500 image sources.";

    fn prepare(store: &SurrealTrial) {
        prepare_store(store);
        // The table as the host's gate schema (GATE_SCHEMA) defines it.
        store.query("DEFINE TABLE IF NOT EXISTS sb_image_source TYPE NORMAL SCHEMALESS PERMISSIONS NONE;", json!({})).unwrap();
    }

    fn one(store: &SurrealTrial, sql: &str, vars: Value) -> Value {
        store.query(sql, vars).unwrap().pop().unwrap()
    }

    fn row(store: &SurrealTrial, table: &str, id: &str) -> Value {
        one(store, "SELECT * FROM ONLY type::record($table, $id);", json!({"table":table,"id":id}))
    }

    fn count(store: &SurrealTrial, table: &str) -> u64 {
        one(store, &format!("RETURN (SELECT VALUE count() FROM {table} GROUP ALL)[0] ?? 0;"), json!({})).as_u64().unwrap()
    }

    fn set_job(store: &SurrealTrial, id: &str, status: &str) {
        store.query("UPDATE type::record('job',$id) SET status=$status RETURN NONE;", json!({"id":id,"status":status})).unwrap();
    }

    fn fill_sources(store: &SurrealTrial, upto: u64) {
        let keys: Vec<String> = (count(store, "sb_image_source")..upto).map(|n| format!("seed{n:03}")).collect();
        store.query("FOR $key IN $keys { CREATE type::record('sb_image_source', $key) SET source_id = $key, state = 'active' RETURN NONE; };",
            json!({"keys":keys})).unwrap();
        assert_eq!(count(store, "sb_image_source"), upto);
    }

    fn claim(store: &SurrealTrial, paths: &AppPaths) -> crate::surreal_trial_work_store::TrialWork {
        store.claim_trial_work(&["download_image_batch"], &["image_archive"], Some(paths)).unwrap().unwrap()
    }

    #[test]
    #[ignore = "starts the pinned SurrealDB server"]
    fn wp0367_enqueue_and_refusals() {
        with_store(|store, _, _| {
            prepare(store);
            let url = "http://127.0.0.1:9/gallery/";
            let first = store.sourcebook_fetch_start(url, "127.0.0.1:9", 20).unwrap();
            let source_id = hex::encode(Sha256::digest(url.as_bytes()));
            assert_eq!(first["source_id"], json!(source_id));
            assert_eq!(first["created"], true);
            let job_id = first["job_id"].as_str().unwrap().to_owned();
            let job = row(store, "job", &job_id);
            for (field, value) in [("type", "download_image_batch"), ("track", "image_archive"), ("lane", "recurring"),
                ("status", "queued"), ("target_title", "Sourcebook: 127.0.0.1:9")] {
                assert_eq!(job[field], value, "{field}: {job}");
            }
            assert!(job.get("stopped_at_ms").is_none_or(Value::is_null), "{job}");
            let params: Value = serde_json::from_str(job["params_json"].as_str().unwrap()).unwrap();
            assert_eq!(params["sb_owner"], "sourcebook");
            assert_eq!(params["sb_source_id"], json!(source_id));
            assert!(params.get("source_subscription_id").is_none(), "{params}");
            assert_eq!(params["start_urls"], json!([url]));
            assert_eq!((params["max_pages"].as_u64(), params["delay_ms"].as_u64()), (Some(20), Some(0)));
            assert_eq!(params["output_subdir"], json!(format!("sourcebook_{}", &source_id[..12])));
            assert!(params["auth_cookie"].is_null() && params["allow_cross_domain"] == false && params["follow_content_links"] == false);
            assert_eq!(row(store, "trial_worker_ticket", &job_id)["attempt_no"], 1);
            let source = row(store, "sb_image_source", &source_id);
            assert_eq!((source["source_url"].as_str(), source["state"].as_str()), (Some(url), Some("active")), "{source}");
            assert_eq!(source["max_pages"], 20);
            assert_eq!(one(store, "RETURN <string>(SELECT VALUE last_job_id FROM ONLY type::record('sb_image_source',$id));",
                json!({"id":source_id})), json!(job_id));

            // Queued, then running: refused; ended: the row is reused with a new job.
            assert_eq!(store.sourcebook_fetch_start(url, "127.0.0.1:9", 20).unwrap_err(), BUSY);
            set_job(store, &job_id, "running");
            assert_eq!(store.sourcebook_fetch_start(url, "127.0.0.1:9", 20).unwrap_err(), BUSY);
            set_job(store, &job_id, "succeeded");
            let again = store.sourcebook_fetch_start(url, "127.0.0.1:9", 7).unwrap();
            assert_eq!((again["source_id"].as_str(), again["created"].as_bool()), (Some(source_id.as_str()), Some(false)));
            assert_ne!(again["job_id"], first["job_id"]);
            assert_eq!(row(store, "sb_image_source", &source_id)["max_pages"], 7);
            set_job(store, again["job_id"].as_str().unwrap(), "failed");

            // The 501st source is refused; a known source is still started.
            fill_sources(store, 500);
            let jobs = count(store, "job");
            assert_eq!(store.sourcebook_fetch_start("http://127.0.0.1:9/other", "127.0.0.1:9", 20).unwrap_err(), FULL);
            assert_eq!((count(store, "sb_image_source"), count(store, "job")), (500, jobs));
            assert_eq!(store.sourcebook_fetch_start(url, "127.0.0.1:9", 20).unwrap()["created"], false);
        });
    }

    #[test]
    #[ignore = "starts the pinned SurrealDB server"]
    fn wp0367_enqueue_sql_on_pinned_server() {
        with_store(|store, _, _| {
            prepare(store);
            let enqueue = |url: &str| {
                let (vars, _, _) = sourcebook_enqueue(url, "127.0.0.1:9", 20).unwrap();
                store.query(ENQUEUE_SOURCEBOOK_IMAGE, vars)
            };
            enqueue("http://127.0.0.1:9/one").unwrap();
            assert_eq!(count(store, "sb_image_source"), 1);
            enqueue("http://127.0.0.1:9/two").unwrap();
            assert_eq!(count(store, "sb_image_source"), 2);
            // The THROW itself refuses a queued last job (the text of the statement, without the pre-check).
            assert!(enqueue("http://127.0.0.1:9/two").is_err());
            store.query("UPDATE job SET status = 'succeeded' RETURN NONE;", json!({})).unwrap();
            fill_sources(store, 500);
            let jobs = count(store, "job");
            assert!(enqueue("http://127.0.0.1:9/three").is_err(), "with 500 rows a new source is refused");
            assert_eq!((count(store, "sb_image_source"), count(store, "job")), (500, jobs));
            enqueue("http://127.0.0.1:9/one").unwrap();
            assert_eq!((count(store, "sb_image_source"), count(store, "job")), (500, jobs + 1), "a known source is accepted");
        });
    }

    #[test]
    #[ignore = "starts the pinned SurrealDB server"]
    fn wp0367_start_source_authorizes_only_the_last_job() {
        let _ports = PORTS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        with_store(|store, paths, root| {
            prepare(store);
            let (fetch, capture) = (Arc::new(MemoryFetch::default()), MemoryCapture::new(root));
            crate::sourcebook_fetch_port::install(SourcebookPorts { fetch: fetch.clone(), capture: capture.clone() });
            let url = "http://127.0.0.1:9/gallery";
            let started = store.sourcebook_fetch_start(url, "127.0.0.1:9", 2).unwrap();
            let source_id = started["source_id"].as_str().unwrap().to_owned();
            let work = claim(store, paths);
            assert_eq!(work.id, started["job_id"].as_str().unwrap());
            let request: ImageBatchRequest = serde_json::from_value(work.params.clone()).unwrap();
            let output = root.join("job_output");
            let isolated = || run_trial_images(store, &work.id, work.attempt, &request, &output, None, || false).unwrap();
            let installed = || crate::surreal_parity_installed_sources::run_images(
                store, paths, &work, &request, &output, None, true, &|| false).unwrap();
            let authorize = || store.query("UPDATE type::record('sb_image_source',$id) SET last_job_id = $job, state = 'active',
                last_attempt_at_ms = NONE RETURN NONE;", json!({"id":source_id,"job":work.id})).unwrap();
            for (path, run) in [("isolated", &isolated as &dyn Fn() -> ImageBatchSummary), ("installed", &installed)] {
                // The source's last job, the source active: authorized; the crawl runs through the port.
                authorize();
                fetch.gets.lock().unwrap().clear();
                let summary = run();
                assert_eq!(summary.end_reason, None, "{path}: {summary:?}");
                assert_eq!(fetch.gets.lock().unwrap().as_slice(), [url], "{path}");
                assert!(row(store, "sb_image_source", &source_id)["last_attempt_at_ms"].is_i64(), "{path}");
                // No longer the last job, or the source not active: the stop failed, no request.
                for change in ["last_job_id = 'another-job'", "state = 'paused'"] {
                    authorize();
                    store.query(&format!("UPDATE type::record('sb_image_source',$id) SET {change} RETURN NONE;"),
                        json!({"id":source_id})).unwrap();
                    fetch.gets.lock().unwrap().clear();
                    let summary = run();
                    assert_eq!((summary.end_reason.as_deref(), summary.end_sentence.as_deref()), (Some("failed"), Some(REFUSED)), "{path} {change}");
                    assert!(fetch.gets.lock().unwrap().is_empty(), "{path} {change}");
                }
            }
            assert!(capture.calls().iter().any(|call| call == "ready"));
        });
    }

    /// A claimed Sourcebook job with installed ports, and the picture its crawl found.
    fn owned<'a>(store: &'a SurrealTrial, paths: &AppPaths, root: &Path, url: &str) -> (Acquisition<'a>, Arc<MemoryCapture>) {
        let (fetch, capture) = (Arc::new(MemoryFetch::default()), MemoryCapture::new(root));
        store.sourcebook_fetch_start(url, "127.0.0.1:9", 2).unwrap();
        let work = claim(store, paths);
        let job_id: &'a str = Box::leak(work.id.clone().into_boxed_str());
        let mut acquisition = Acquisition::with_params(store, job_id, work.attempt, &root.join("job_output"), None, None,
            &work.params, Some(ports(&fetch, &capture)));
        acquisition.start_source().unwrap();
        assert_eq!(acquisition.sb_refusal, None);
        (acquisition, capture)
    }

    fn store_file(root: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let path = root.join("store").join("0ab").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn library_counts(store: &SurrealTrial) -> [u64; 3] {
        ["library_item", "ingest_provenance", "library_download_lineage"].map(|table| count(store, table))
    }

    fn identity_item(store: &SurrealTrial, url: &str) -> Value {
        let key = record_key(&canonical(url).unwrap());
        one(store, "RETURN <string>(SELECT VALUE library_item_id FROM ONLY type::record('media_source_identity',$key));", json!({"key":key}))
    }

    #[test]
    #[ignore = "starts the pinned SurrealDB server"]
    fn wp0367_store_root_accepted_only_for_sourcebook() {
        let _ports = PORTS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        with_store(|store, paths, root| {
            prepare(store);
            let page = "http://127.0.0.1:9/gallery";
            let (mut acquisition, _) = owned(store, paths, root, page);
            let picture = "http://127.0.0.1:9/pics/one.jpg";
            assert_eq!(acquisition.admit_candidate(page, &[picture.into()]).unwrap(), ImageAdmission::Acquire);
            let path = store_file(root, "one.jpg", &[0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3, 0xFF, 0xD9]);
            let guard = PhysicalOutputGuard::acquire(&path).unwrap();
            acquisition.finalize_guarded(page, picture, &[picture.into()], &path, &guard).unwrap();
            drop(guard);
            let item = acquisition.last_item_id.clone().unwrap();
            let media = path.canonicalize().unwrap().to_string_lossy().to_string();
            let stored = one(store, "SELECT <string>vv_id AS id, media_path FROM library_item WHERE media_path = $path;", json!({"path":media}));
            assert_eq!(stored[0]["id"], json!(item), "{stored}");
            let lineage = one(store, "SELECT VALUE <string>source_job_id FROM library_download_lineage;", json!({}));
            assert_eq!(lineage, json!([acquisition.job_id]));
            assert_eq!(one(store, "SELECT VALUE provider FROM ingest_provenance;", json!({})), json!(["image_archive"]));
            assert_eq!(identity_item(store, picture), json!(item));

            // An operator job with a path under the same store root: refused as before.
            let request = image_batch::build_image_batch_request(vec!["https://example.org/gallery".into()],
                Some(1), Some(0), None, None, Vec::new(), Some("images".into()), None).unwrap();
            store.enqueue_trial_image(&request).unwrap();
            let work = claim(store, paths);
            let output = root.join("operator_output");
            std::fs::create_dir_all(&output).unwrap();
            let mut operator = Acquisition::new(store, &work.id, work.attempt, &output.canonicalize().unwrap(), None).unwrap();
            let other = "https://example.org/pics/two.jpg";
            assert_eq!(operator.admit_candidate("https://example.org/gallery", &[other.into()]).unwrap(), ImageAdmission::Acquire);
            let elsewhere = store_file(root, "two.jpg", &[0xFF, 0xD8, 0xFF, 0xE0, 4, 5, 0xFF, 0xD9]);
            let guard = PhysicalOutputGuard::acquire(&elsewhere).unwrap();
            let refused = operator.finalize_guarded("https://example.org/gallery", other, &[other.into()], &elsewhere, &guard);
            assert!(refused.unwrap_err().to_string().contains("escaped the disposable job directory"));
            drop(guard);
            operator.abort().unwrap();
            assert!(acquisition.cleanup_failed_output(&path).is_ok_and(|allowed| !allowed), "the store keeps every file");
        });
    }

    #[test]
    #[ignore = "starts the pinned SurrealDB server"]
    fn wp0367_existing_path_second_find_respects_file_status() {
        let _ports = PORTS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        with_store(|store, paths, root| {
            prepare(store);
            let page = "http://127.0.0.1:9/gallery";
            let (mut acquisition, capture) = owned(store, paths, root, page);
            let bytes = [0xFF, 0xD8, 0xFF, 0xE0, 7, 7, 0xFF, 0xD9];
            let path = store_file(root, "same.jpg", &bytes);
            let placed = |save: &str| Captured::Placed { path: path.clone(), save_id: save.into() };
            // First link: a new library item.
            let first = "http://127.0.0.1:9/pics/first.jpg";
            assert_eq!(acquisition.admit_candidate(page, &[first.into()]).unwrap(), ImageAdmission::Acquire);
            capture.answer(placed("s1"));
            assert_eq!(acquisition.capture_picture(page, first, &[first.into()], &bytes, "0", ".jpg").unwrap(),
                Some(CaptureOutcome::Stored { path: path.clone() }));
            let item = acquisition.last_item_id.clone().unwrap();
            let counts = library_counts(store);
            // A second link to the same file: a second find, nothing created, the identity linked.
            let second = "http://127.0.0.1:9/pics/second.jpg";
            assert_eq!(acquisition.admit_candidate(page, &[second.into()]).unwrap(), ImageAdmission::Acquire);
            capture.answer(placed("s2"));
            assert_eq!(acquisition.capture_picture(page, second, &[second.into()], &bytes, "0", ".jpg").unwrap(),
                Some(CaptureOutcome::Stored { path: path.clone() }));
            assert_eq!(library_counts(store), counts);
            assert_eq!(identity_item(store, second), json!(item));
            assert!(capture.calls().contains(&format!("settle s2 {item}")), "{:?}", capture.calls());
            // The operator removed it: refused, reported as removed, the crawl goes on.
            for status in ["operator_deleted", "delete_pending"] {
                store.query("UPDATE type::record('library_item',$id) SET file_status=$status RETURN NONE;",
                    json!({"id":item,"status":status})).unwrap();
                let third = format!("http://127.0.0.1:9/pics/{status}.jpg");
                assert_eq!(acquisition.admit_candidate(page, &[third.clone()]).unwrap(), ImageAdmission::Acquire);
                capture.answer(placed(status));
                let Some(CaptureOutcome::Skipped { reason, .. }) = acquisition.capture_picture(page, &third, &[third.clone()], &bytes, "0", ".jpg").unwrap()
                    else { panic!("{status}") };
                assert_eq!(reason, SkipReason::RemovedByOperator, "{status}");
                assert!(capture.calls().contains(&format!("refused {status} removed by the operator")), "{:?}", capture.calls());
                assert_eq!(library_counts(store), counts);
                acquisition.abort().unwrap();
            }
            assert!(capture.calls().iter().any(|call| call == "EngineRefused") && capture.calls().iter().any(|call| call == "EngineCommitted"));

            // An operator job keeps the THROW for an existing item at its path.
            let request = image_batch::build_image_batch_request(vec!["https://example.org/gallery".into()],
                Some(1), Some(0), None, None, Vec::new(), Some("images".into()), None).unwrap();
            store.enqueue_trial_image(&request).unwrap();
            let work = claim(store, paths);
            let output = root.join("operator_output");
            std::fs::create_dir_all(&output).unwrap();
            let mut operator = Acquisition::new(store, &work.id, work.attempt, &output.canonicalize().unwrap(), None).unwrap();
            let file = output.join("shared.jpg");
            std::fs::write(&file, bytes).unwrap();
            for (n, link) in ["https://example.org/pics/a.jpg", "https://example.org/pics/b.jpg"].into_iter().enumerate() {
                assert_eq!(operator.admit_candidate("https://example.org/gallery", &[link.into()]).unwrap(), ImageAdmission::Acquire);
                let guard = PhysicalOutputGuard::acquire(&file).unwrap();
                let done = operator.finalize_guarded("https://example.org/gallery", link, &[link.into()], &file, &guard);
                assert_eq!(done.is_ok(), n == 0, "{link}: {done:?}");
                drop(guard);
                operator.abort().unwrap();
            }
        });
    }

    #[test]
    #[ignore = "starts the pinned SurrealDB server"]
    fn wp0367_second_find_links_identity() {
        let _ports = PORTS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        with_store(|store, paths, root| {
            prepare(store);
            let page = "http://127.0.0.1:9/gallery";
            let (mut acquisition, capture) = owned(store, paths, root, page);
            let bytes = [0xFF, 0xD8, 0xFF, 0xE0, 9, 0xFF, 0xD9];
            let first = "http://127.0.0.1:9/pics/known.jpg";
            assert_eq!(acquisition.admit_candidate(page, &[first.into()]).unwrap(), ImageAdmission::Acquire);
            let path = store_file(root, "known.jpg", &bytes);
            capture.answer(Captured::Placed { path, save_id: "s1".into() });
            acquisition.capture_picture(page, first, &[first.into()], &bytes, "0", ".jpg").unwrap();
            let item = acquisition.last_item_id.clone().unwrap();
            let counts = library_counts(store);
            // S3 known find from another link: the claimed identity is linked like the S6 second find.
            let second = "http://127.0.0.1:9/pics/again.jpg";
            assert_eq!(acquisition.admit_candidate(page, &[second.into()]).unwrap(), ImageAdmission::Acquire);
            capture.answer(Captured::SecondFind { item_id: item.clone() });
            assert_eq!(acquisition.capture_picture(page, second, &[second.into()], &bytes, "0", ".jpg").unwrap(),
                Some(CaptureOutcome::SecondFind));
            assert_eq!(identity_item(store, second), json!(item));
            assert_eq!(library_counts(store), counts);
            assert!(acquisition.active.is_none());
            // A second run makes no request for that link: the crawler's admission answers Existing.
            assert_eq!(acquisition.admit_candidate(page, &[second.into()]).unwrap(), ImageAdmission::Existing);
        });
    }

    /// A Sourcebook job that failed in the worker, and an operator single image job failed the same way.
    fn failed_jobs(store: &SurrealTrial, paths: &AppPaths) -> (String, String) {
        for _ in 0..600 {
            if store.auto_retry_indexes_ready().unwrap() { break; }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        store.sourcebook_fetch_start("http://127.0.0.1:9/gallery", "127.0.0.1:9", 2).unwrap();
        let owned = claim(store, paths);
        store.finish_trial_failure(&owned, "connection reset", false).unwrap();
        let request = image_batch::build_image_batch_request(vec!["https://example.org/gallery".into()],
            Some(1), Some(0), None, None, Vec::new(), Some("images".into()), None).unwrap();
        store.enqueue_trial_image(&request).unwrap();
        let operator = claim(store, paths);
        store.finish_trial_failure(&operator, "connection reset", false).unwrap();
        (owned.id, operator.id)
    }

    #[test]
    #[ignore = "starts the pinned SurrealDB server"]
    fn wp0367_failed_sourcebook_job_no_source_check_retry() {
        with_store(|store, paths, _| {
            prepare(store);
            let (owned, _) = failed_jobs(store, paths);
            let job = row(store, "job", &owned);
            assert_eq!(job["status"], "failed", "{job}");
            assert_ne!(job["auto_retry_class"], "ended:source_check", "{job}");
            assert!(job.get("auto_retry_class").is_none_or(Value::is_null), "{job}");
        });
    }

    #[test]
    #[ignore = "starts the pinned SurrealDB server"]
    fn wp0367_failed_sourcebook_job_stores_no_retry() {
        with_store(|store, paths, _| {
            prepare(store);
            let (owned, operator) = failed_jobs(store, paths);
            let none = |job: &Value| ["auto_retry_provider", "auto_retry_not_before_ms", "auto_retry_class"]
                .iter().all(|field| job.get(*field).is_none_or(Value::is_null));
            assert!(none(&row(store, "job", &owned)), "{}", row(store, "job", &owned));
            let operator_row = row(store, "job", &operator);
            assert_eq!(operator_row["auto_retry_provider"], "images", "{operator_row}");
            assert!(operator_row["auto_retry_not_before_ms"].is_i64(), "{operator_row}");
            // The backlog pass of a queue start reads the job row's lane ('recurring') and skips it.
            let backlog = store.auto_retry_backlog().unwrap();
            assert!(backlog.contains(&owned), "{backlog:?}");
            store.auto_retry_admit_backlog(paths, &backlog, crate::surreal_trial_work_store::now_ms()).unwrap();
            assert!(none(&row(store, "job", &owned)), "{}", row(store, "job", &owned));
        });
    }

    /// Recheck 2 R2-1 at the worker: execute_attempt fails a job with no page and a page reason; a
    /// Sourcebook start page answering 404 or a picture type ends the job succeeded instead, on
    /// the isolated run path (SurrealTrialWorkers::start). The installed path's workers are
    /// MT-07's store test (A32); its run_images is run directly in the authorization test above.
    #[test]
    #[ignore = "starts the pinned SurrealDB server"]
    fn wp0367_start_page_skip_is_blocked_at_the_worker() {
        let _ports = PORTS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        with_store(|store, paths, root| {
            prepare(store);
            let (fetch, capture) = (Arc::new(MemoryFetch::default()), MemoryCapture::new(root));
            crate::sourcebook_fetch_port::install(SourcebookPorts { fetch: fetch.clone(), capture: capture.clone() });
            let origin = "http://127.0.0.1:9/";
            for (n, answer) in [(404, "text/html"), (200, "image/jpeg")].into_iter().enumerate() {
                *fetch.start.lock().unwrap() = Some(answer);
                fetch.gets.lock().unwrap().clear();
                let job = store.sourcebook_fetch_start(&format!("{origin}gallery/{n}"), "127.0.0.1:9", 2).unwrap()["job_id"]
                    .as_str().unwrap().to_owned();
                let workers = crate::surreal_trial_workers::SurrealTrialWorkers::start(store, &paths.base_dir, Some(origin), false).unwrap();
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
                while !matches!(row(store, "job", &job)["status"].as_str(), Some("succeeded" | "failed" | "canceled"))
                    && std::time::Instant::now() < deadline {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
                workers.stop();
                let done = row(store, "job", &job);
                assert_eq!(done["status"], "succeeded", "{answer:?}: {done}");
                assert_eq!(fetch.gets.lock().unwrap().len(), 1, "{answer:?}");
                assert_eq!(fetch.ends.lock().unwrap().last().cloned().flatten().map(|stop| stop.reason), Some(StopReason::Blocked));
            }
        });
    }
}
