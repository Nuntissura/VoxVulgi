//! WP-0367 MT-07 spike 9 (decision crash-harness, A12, A13): the capture sequence prototype on a loopback fixture.
//! For each crash point of interface.capture.crash_points the parent (an ignored test with the pinned SurrealDB
//! server, a fixture host and an isolated profile) re-runs its own test binary as a child
//! (`--exact <test> --ignored --nocapture`, VV_FETCH_CRASH_STEP and VV_FETCH_CRASH_ROOT naming the profile). The child
//! builds a Host through Host::schema_step on that store, installs the ports through Host::install_fetch with the
//! fixture origin and an observer that calls std::process::abort() at the chosen CaptureStep, starts the engine's
//! workers with SurrealTrialWorkers::start and runs sourcebook.fetch.start. The parent then runs the real startup
//! routine Host::schema_step_with_report on the same store and folder and asserts the crash table's state; points
//! after Placed are followed by a rerun (a child without a crash point) that registers through the crawler. Files are
//! removed only inside this test's own folder (the lost-name case removes the final name it made).

mod fetch_fixture;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fetch_fixture::store_harness::{call, count, op, Rig};
use fetch_fixture::*;
use serde_json::{json, Value};
use voxvulgi_engine::paths::AppPaths;
use voxvulgi_engine::surreal_trial::SurrealTrial;
use voxvulgi_engine::surreal_trial_workers::SurrealTrialWorkers;
use voxvulgi_kernel::EntryKind;
use voxvulgi_sourcebook_host::{CaptureStep, FetchSetup, Host, ProfileKind, SchemaReport, StorePort, REPAIR_BUDGET};

const STEP: &str = "VV_FETCH_CRASH_STEP";
const ROOT: &str = "VV_FETCH_CRASH_ROOT";
const PAGE: &str = "VV_FETCH_CRASH_PAGE";
const JOB_OUT: &str = "VV_FETCH_CRASH_JOB_OUT";

fn step_of(name: &str) -> Option<CaptureStep> {
    Some(match name {
        "PartHalfWritten" => CaptureStep::PartHalfWritten,
        "PartWritten" => CaptureStep::PartWritten,
        "SecondFindSaved" => CaptureStep::SecondFindSaved,
        "LineSaved" => CaptureStep::LineSaved,
        "Placed" => CaptureStep::Placed,
        "EngineRefused" => CaptureStep::EngineRefused,
        "EngineCommitted" => CaptureStep::EngineCommitted,
        "RowsSaved" => CaptureStep::RowsSaved,
        _ => return None,
    })
}

/// The child: a host on the parent's store and profile, the ports with the aborting observer, the workers, the
/// start of the fixture page. Without a crash point it runs the job to its end and writes the job id it waited for.
fn child(test: &str) -> ! {
    let root = PathBuf::from(std::env::var(ROOT).unwrap());
    let profile = root.join("profile");
    let page = std::env::var(PAGE).unwrap();
    let origin = format!("{}/", page.split('/').take(3).collect::<Vec<_>>().join("/"));
    let port: u16 = origin.trim_end_matches('/').rsplit(':').next().unwrap().parse().unwrap();
    let store = Arc::new(SurrealTrial::connect(&profile).expect("child connects"));
    let paths = AppPaths::new(profile.clone());
    let host = Host::schema_step(Arc::clone(&store), &paths, ProfileKind::Headless, Arc::new(|_: &str, _: Value, _: &str| {})).expect("child schema step");
    let step = step_of(&std::env::var(STEP).unwrap_or_default());
    let marking = Arc::clone(&store);
    let observer: Arc<dyn Fn(CaptureStep) + Send + Sync> = Arc::new(move |at: CaptureStep| {
        if step == Some(CaptureStep::EngineRefused) && at == CaptureStep::Placed {
            // The claimed identity is marked removed by the operator, so the engine refuses the transaction.
            let port: &dyn StorePort = marking.as_ref();
            port.commit("UPDATE media_source_identity SET repair_state = 'operator_deleted' WHERE active_job_id != NONE AND active_job_id != NULL RETURN NONE;", json!({})).unwrap();
        }
        if Some(at) == step {
            std::process::abort();
        }
    });
    host.install_fetch(FetchSetup { app_version: "0.2.1".into(), fixture_origins: vec![([127, 0, 0, 1], port).into()], observer: Some(observer) }).expect("child install");
    host.start_upkeep();
    // As the desktop start does before its workers: a job left running by the crashed child is queued again.
    store.prepare_desktop_worker_queue().expect("queue recovery");
    let workers = SurrealTrialWorkers::start(&store, &profile.canonicalize().unwrap(), Some(&origin), false).expect("child workers");
    // A recovered attempt of the crashed job may already be queued: then its source answers BUSY and that job is the rerun.
    let job_id = if test == PICTURE_TEST {
        let port: &dyn StorePort = store.as_ref();
        if step.is_some() {
            use voxvulgi_sourcebook_host::{CancelFlag, CommandRequest, Surface};
            let subject = call(&host, "sourcebook.subject.define", json!({"subject_id":null,"kind":"person","names":[{"name":"Crash fixture","match":true}],
                "begin_date":null,"expected_rev":0,"confirm_duplicate":true}), Some(&op())).unwrap();
            host.dispatch(CommandRequest {
                command: "sourcebook.pictures.get".into(), actor: "picture-seat".into(), actor_verified: true, surface: Surface::Bridge,
                operation_id: Some(op()), cancel: CancelFlag::new(), input: json!({"subject_id":subject["subject_id"],
                    "items":[{"picture_link":format!("{origin}media/photo_crash.jpg"), "page_link":page}]}),
            }).unwrap();
        }
        port.read("SELECT VALUE job_id FROM sb_picture_run;", json!({})).unwrap()[0][0].as_str().unwrap().to_owned()
    } else { match call(&host, "sourcebook.fetch.start", json!({"source_url": page, "max_pages": 2}), Some(&op())) {
        Ok(answer) => answer["job_id"].as_str().unwrap().to_owned(),
        Err(error) => {
            assert_eq!(error.code, voxvulgi_sourcebook_host::ErrorCode::Busy, "{error:?}");
            let port: &dyn StorePort = store.as_ref();
            let rows = port.read("SELECT VALUE last_job_id FROM sb_image_source WHERE source_url = $u;", json!({"u": page})).unwrap();
            rows[0][0].as_str().unwrap().to_owned()
        }
    }};
    let deadline = Instant::now() + Duration::from_secs(120);
    while Instant::now() < deadline {
        let port: &dyn StorePort = store.as_ref();
        let status = port.read("SELECT VALUE status FROM job WHERE vv_id = $id;", json!({"id": job_id})).unwrap()[0][0].clone();
        if !matches!(status.as_str(), Some("queued" | "running")) {
            workers.stop();
            if let Ok(out) = std::env::var(JOB_OUT) {
                std::fs::write(out, &job_id).unwrap();
            }
            std::process::exit(if step.is_none() { 0 } else { 4 });
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    std::process::exit(3);
}

/// Runs this test binary as a child for `test` with `step` (None: run to the end); answers its exit code and, for a
/// run to the end, the job id it waited for.
fn run_child(test: &str, rig: &Rig, page: &str, step: Option<&str>) -> (Option<i32>, Option<String>) {
    let out = rig.root.join(format!("child_job_{}.txt", op()));
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", test, "--ignored", "--nocapture"]).env(ROOT, &rig.root).env(PAGE, page).env(JOB_OUT, &out)
        .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    command.env(STEP, step.unwrap_or("none"));
    let status = command.status().expect("child runs");
    (status.code(), std::fs::read_to_string(&out).ok())
}

/// Every file under the data root outside `.staging` (relative paths).
fn files_outside_staging(root: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                if path.file_name().is_some_and(|n| n != ".staging") {
                    stack.push(path);
                }
            } else {
                out.insert(path.strip_prefix(root).unwrap().to_string_lossy().into_owned());
            }
        }
    }
    out
}

struct Crashed {
    rig: Rig,
    fixture: Fixture,
    page: String,
    bytes: Vec<u8>,
    scrape: String,
    crash_job: Option<String>,
    report: SchemaReport,
    before_files: BTreeSet<String>,
    kinds_before: usize,
}

impl Crashed {
    fn part(&self) -> PathBuf {
        data_root(&self.rig).join(".staging").join(format!("cap-{}.part", self.scrape))
    }

    fn store_file(&self) -> PathBuf {
        store_file(&self.rig, &self.scrape, "jpg")
    }

    fn row(&self) -> Option<Value> {
        fetched_rows(&self.rig).into_iter().rev().find(|r| r["scrape_id"] == self.scrape && r["picture_link"] == self.fixture.url("/media/photo_crash.jpg"))
    }

    fn items_at_store_path(&self) -> Vec<Value> {
        let path = voxvulgi_adopt::fetched::store_media_path(&data_root(&self.rig), &self.scrape, "jpg").unwrap();
        self.rig.sql("SELECT * FROM library_item WHERE media_path = $p;", json!({"p": path}))[0].as_array().cloned().unwrap_or_default()
    }

    /// A rerun (a child without a crash point); answers the job it ran.
    fn rerun(&self, test: &str) -> String {
        let (code, job) = run_child(test, &self.rig, &self.page, None);
        assert_eq!(code, Some(0), "the rerun ended");
        job.expect("the rerun's job id")
    }
}

/// The parent: profile, fixture, an optional earlier full run, the crash child, the state before the repair, then the
/// real startup routine. `before_repair` may change the state first (the lost-name case).
fn crash(test: &str, step: &str, seed: u8, first_link_same_bytes: bool, before_repair: impl FnOnce(&Rig, &str)) -> Crashed {
    let rig = Rig::memory(test);
    if test == PICTURE_TEST { queue_open(&rig); }
    let fixture = Fixture::start();
    let bytes = jpeg(seed, 5_000 + seed as usize);
    let scrape = sha(&bytes);
    fixture.route("/media/photo_crash.jpg", 200, "image/jpeg", bytes.clone());
    fixture.page("/crash/", &["/media/photo_crash.jpg"]);
    let page = fixture.url("/crash/");
    let _ = rig.host();
    if first_link_same_bytes {
        // The same bytes are known under another link first (plan row 3): a full run of /first/.
        fixture.route("/media/photo_first.jpg", 200, "image/jpeg", bytes.clone());
        fixture.page("/first/", &["/media/photo_first.jpg"]);
        let (code, _) = run_child(test, &rig, &fixture.url("/first/"), None);
        assert_eq!(code, Some(0), "the first run ended");
    }
    let (code, _) = run_child(test, &rig, &page, Some(step));
    assert!(!matches!(code, Some(0 | 3 | 4)), "the child aborted at {step}: exit {code:?}");
    let crash_job = rig.sql("SELECT VALUE last_job_id FROM sb_image_source WHERE source_url = $u;", json!({"u": page}))[0][0].as_str().map(str::to_owned);
    before_repair(&rig, &scrape);
    let before_files = files_outside_staging(&data_root(&rig));
    let kinds_before = count(&rig, "sb_fetched") as usize;
    let started = Instant::now();
    let (_host, report) = Host::schema_step_with_report(Arc::clone(&rig.store), &rig.paths, ProfileKind::Headless, rig.trace_sink(), REPAIR_BUDGET).expect("startup");
    let wall = started.elapsed();
    eprintln!("SPIKE9 {step}: repair elapsed_ms {} (capture part {} ms, whole startup {} ms) fetch {:?}",
        report.repair.elapsed_ms, report.repair.fetch.elapsed_ms, wall.as_millis(), report.repair.fetch);
    assert!(report.repair.elapsed_ms <= 2_000 && report.repair.fetch.elapsed_ms <= 2_000, "{:?}", report.repair);
    assert!(report.saves_enabled && report.repair.fetch.finished, "{report:?}");
    let after_files = files_outside_staging(&data_root(&rig));
    let removed: Vec<&String> = before_files.difference(&after_files).collect();
    assert!(removed.is_empty(), "no file outside .staging removed: {removed:?}");
    Crashed { rig, fixture, page, bytes, scrape, crash_job, report, before_files, kinds_before }
}

fn parent_or_child(test: &str, run: impl FnOnce()) {
    if std::env::var_os(STEP).is_some() {
        child(test);
    }
    run();
}

const PICTURE_TEST: &str = "wp0373_pictures_crash_after_engine_commit";

#[test]
#[ignore = "starts the pinned SurrealDB server and child processes"]
fn wp0373_pictures_crash_after_engine_commit() {
    parent_or_child(PICTURE_TEST, || {
        let c = crash(PICTURE_TEST, "EngineCommitted", 78, false, |rig, _| {
            assert_eq!(count(rig, "library_item"), 1);
            assert_eq!(count(rig, "sb_book_item"), 0);
        });
        let job = c.rerun(PICTURE_TEST);
        assert_eq!(Some(&job), c.crash_job.as_ref());
        assert_registered_by_crawler(&c, &job);
        assert_eq!(c.fixture.requests("/media/photo_crash.jpg"), 1);
        assert_eq!(count(&c.rig, "sb_picture_run"), 1);
        assert_eq!(c.rig.sql("SELECT VALUE pictures FROM sb_meta WHERE kind = 'toolbox_day' AND actor = 'picture-seat';", json!({}))[0], json!([1]));
        assert_eq!(c.rig.sql("SELECT VALUE added_by FROM sb_book_item WHERE in_book = true;", json!({}))[0], json!(["picture-seat"]));
        let state = c.rig.sql("SELECT VALUE items_json FROM sb_picture_run;", json!({}));
        let items: Value = serde_json::from_str(state[0][0].as_str().unwrap()).unwrap();
        assert_eq!(items[0]["status"], "known", "{items}");
    });
}

/// The crawler registered the item at the store path (finalize_guarded), not a local import.
fn assert_registered_by_crawler(c: &Crashed, job: &str) {
    let items = c.items_at_store_path();
    assert_eq!(items.len(), 1, "{items:?}");
    let item = items[0]["vv_id"].as_str().unwrap();
    assert_eq!(row(&c.rig, "library_download_lineage", item)["source_job_id"], json!(job));
    assert_eq!(row(&c.rig, "ingest_provenance", item)["provider"], "image_archive");
    let fetched = c.row().unwrap();
    assert_eq!((&fetched["state"], &fetched["item_id"]), (&json!("registered"), &json!(item)), "{fetched}");
    assert_eq!(std::fs::read(c.store_file()).unwrap(), c.bytes);
}

#[test]
#[ignore = "spike 9: starts the pinned SurrealDB server and child processes"]
fn wp0367_spike9_crash_point_part_half_written() {
    const T: &str = "wp0367_spike9_crash_point_part_half_written";
    parent_or_child(T, || {
        let c = crash(T, "PartHalfWritten", 51, false, |rig, scrape| {
            let part = data_root(rig).join(".staging").join(format!("cap-{scrape}.part"));
            assert!(part.exists() && sha(&std::fs::read(&part).unwrap()) != scrape, "a torn part");
        });
        assert_eq!((c.report.repair.fetch.torn_removed, c.report.repair.fetch.parts_removed), (1, 1), "C1");
        assert!(!c.part().exists() && !c.store_file().exists() && c.row().is_none());
        // Fetched again: stored, not 'store conflict'.
        let job = c.rerun(T);
        assert_registered_by_crawler(&c, &job);
    });
}

#[test]
#[ignore = "spike 9: starts the pinned SurrealDB server and child processes"]
fn wp0367_spike9_crash_point_part_written() {
    const T: &str = "wp0367_spike9_crash_point_part_written";
    parent_or_child(T, || {
        let c = crash(T, "PartWritten", 52, false, |rig, scrape| {
            let part = data_root(rig).join(".staging").join(format!("cap-{scrape}.part"));
            assert_eq!(sha(&std::fs::read(&part).unwrap()), scrape, "a matching part, no line, no row");
        });
        assert_eq!((c.report.repair.fetch.parts_removed, c.report.repair.fetch.torn_removed, c.report.repair.fetch.placed), (1, 0, 0), "C9 removes it");
        assert!(!c.part().exists() && !c.store_file().exists() && c.row().is_none() && c.kinds_before == 0);
        let job = c.rerun(T);
        assert_registered_by_crawler(&c, &job);
    });
}

#[test]
#[ignore = "spike 9: starts the pinned SurrealDB server and child processes"]
fn wp0367_spike9_crash_point_second_find_saved() {
    const T: &str = "wp0367_spike9_crash_point_second_find_saved";
    parent_or_child(T, || {
        let c = crash(T, "SecondFindSaved", 53, true, |rig, scrape| {
            assert!(data_root(rig).join(".staging").join(format!("cap-{scrape}.part")).exists(), "the part is still there");
        });
        assert_eq!(c.report.repair.fetch.parts_removed, 1, "C2: the bytes are in the store");
        assert!(!c.part().exists() && c.store_file().exists());
        let fetched = c.row().expect("the second link's row");
        assert_eq!((&fetched["state"], &fetched["how"]), (&json!("second_find"), &json!("second_find")), "{fetched}");
        assert_eq!(c.items_at_store_path().len(), 1, "no second library item");
    });
}

#[test]
#[ignore = "spike 9: starts the pinned SurrealDB server and child processes"]
fn wp0367_spike9_crash_point_line_saved() {
    const T: &str = "wp0367_spike9_crash_point_line_saved";
    parent_or_child(T, || {
        let c = crash(T, "LineSaved", 54, false, |rig, scrape| {
            assert!(!store_file(rig, scrape, "jpg").exists(), "no final file yet");
        });
        assert_eq!((c.report.repair.fetch.placed, c.report.repair.fetch.stored, c.report.repair.fetch.voided), (1, 1, 0), "C5 then C6");
        assert_eq!(std::fs::read(c.store_file()).unwrap(), c.bytes);
        assert!(!c.part().exists());
        assert_eq!(c.row().unwrap()["state"], "stored");
        assert!(c.items_at_store_path().is_empty());
    });
}

#[test]
#[ignore = "spike 9: starts the pinned SurrealDB server and child processes"]
fn wp0367_spike9_crash_point_placed() {
    const T: &str = "wp0367_spike9_crash_point_placed";
    parent_or_child(T, || {
        let c = crash(T, "Placed", 55, false, |rig, scrape| {
            assert!(store_file(rig, scrape, "jpg").exists(), "placed");
        });
        assert_eq!((c.report.repair.fetch.stored, c.report.repair.fetch.parts_removed), (1, 1), "C6: stored, not registered");
        assert_eq!(c.row().unwrap()["state"], "stored");
        assert!(!c.part().exists() && c.items_at_store_path().is_empty());
        // The job's retry or the next run fetches the same link, places nothing new and registers through the crawler.
        let job = c.rerun(T);
        assert_registered_by_crawler(&c, &job);
        eprintln!("SPIKE9 Placed: crashed job {:?}, rerun job {job}", c.crash_job);
    });
}

#[test]
#[ignore = "spike 9: starts the pinned SurrealDB server and child processes"]
fn wp0367_spike9_crash_point_engine_refused() {
    const T: &str = "wp0367_spike9_crash_point_engine_refused";
    parent_or_child(T, || {
        let c = crash(T, "EngineRefused", 56, false, |_, _| {});
        assert_eq!((c.report.repair.fetch.stored, c.report.repair.fetch.parts_removed), (1, 1), "as after Placed");
        assert_eq!(c.row().unwrap()["state"], "stored");
        assert!(!c.part().exists() && c.store_file().exists() && c.items_at_store_path().is_empty());
    });
}

#[test]
#[ignore = "spike 9: starts the pinned SurrealDB server and child processes"]
fn wp0367_spike9_crash_point_engine_committed() {
    const T: &str = "wp0367_spike9_crash_point_engine_committed";
    parent_or_child(T, || {
        let c = crash(T, "EngineCommitted", 57, false, |_, _| {});
        assert_eq!((c.report.repair.fetch.registered, c.report.repair.fetch.parts_removed), (1, 1), "C7");
        assert!(!c.part().exists());
        assert_registered_by_crawler(&c, c.crash_job.as_deref().unwrap());
        let hashed = c.rig.sql("SELECT VALUE hash FROM sb_item WHERE item_id = $id;", json!({"id": c.row().unwrap()["item_id"]}))[0].clone();
        assert_eq!(hashed, json!([c.scrape]), "S7 written from the row and line");
        let host = Host::schema_step(Arc::clone(&c.rig.store), &c.rig.paths, ProfileKind::Headless, c.rig.trace_sink()).unwrap();
        assert!(journal_kinds(&host).iter().any(|(k, _)| *k == EntryKind::ItemHash));
    });
}

#[test]
#[ignore = "spike 9: starts the pinned SurrealDB server and child processes"]
fn wp0367_spike9_crash_point_rows_saved() {
    const T: &str = "wp0367_spike9_crash_point_rows_saved";
    parent_or_child(T, || {
        let c = crash(T, "RowsSaved", 58, false, |rig, scrape| {
            assert!(data_root(rig).join(".staging").join(format!("cap-{scrape}.part")).exists(), "the part is left");
        });
        assert_eq!((c.report.repair.fetch.parts_removed, c.report.repair.fetch.registered), (1, 0), "C2");
        assert!(!c.part().exists());
        assert_registered_by_crawler(&c, c.crash_job.as_deref().unwrap());
    });
}

#[test]
#[ignore = "spike 9: starts the pinned SurrealDB server and child processes"]
fn wp0367_spike9_crash_point_lost_name() {
    // Review-1 M5: a power loss after the link, simulated by removing the final name after RowsSaved: C9 places the
    // part again by hard link, then removes it; the picture is not lost.
    const T: &str = "wp0367_spike9_crash_point_lost_name";
    parent_or_child(T, || {
        let c = crash(T, "RowsSaved", 59, false, |rig, scrape| {
            let file = store_file(rig, scrape, "jpg");
            assert!(file.starts_with(&rig.root), "only inside this test's own folder");
            std::fs::remove_file(&file).unwrap();
        });
        assert_eq!((c.report.repair.fetch.replaced_lost_names, c.report.repair.fetch.parts_removed), (1, 1), "{:?}", c.report.repair.fetch);
        assert_eq!(std::fs::read(c.store_file()).unwrap(), c.bytes, "placed again");
        assert!(!c.part().exists());
        let _ = &c.before_files;
    });
}
