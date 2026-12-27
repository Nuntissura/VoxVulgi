//! WP-0367 MT-07 host tests of Sourcebook fetching (A04, A13 to A17, A32, A33, A35, A39, A45, A51): source and
//! registry tests without a store, and store tests on the pinned SurrealDB server (ignored) with a loopback
//! fixture host and the engine's own workers on both run paths. The installed ports are one per process, so the
//! store tests run one at a time. Every file is written inside the harness profile; nothing is removed.

mod fetch_fixture;

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use fetch_fixture::store_harness::{call, count, op, table_counts, Rig};
use fetch_fixture::*;
use serde_json::{json, Value};
use voxvulgi_kernel::EntryKind;
use voxvulgi_sourcebook_host::{CancelFlag, CaptureStep, Effect, ErrorCode, Host, ProfileKind, SaveGate};

static PORTS: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    PORTS.lock().unwrap_or_else(|p| p.into_inner())
}

fn src(path: &str) -> String {
    std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(path)).unwrap().replace("\r\n", "\n")
}

fn ordered(text: &str, markers: &[&str]) {
    let mut last = 0;
    for marker in markers {
        let at = text.find(marker).unwrap_or_else(|| panic!("missing {marker}"));
        assert!(at >= last, "out of order: {marker}");
        last = at;
    }
}

/// A gallery page with two whole pictures on the fixture host.
fn gallery(fixture: &Fixture, page: &str) -> [Vec<u8>; 2] {
    let pictures = [jpeg(11, 6_000), jpeg(12, 7_000)];
    fixture.route("/media/photo_one.jpg", 200, "image/jpeg", pictures[0].clone());
    fixture.route("/media/photo_two.jpg", 200, "image/jpeg", pictures[1].clone());
    fixture.page(page, &["/media/photo_one.jpg", "/media/photo_two.jpg"]);
    pictures
}

fn job_of(answer: &Value) -> String {
    answer["job_id"].as_str().expect("job_id").to_owned()
}

fn code(result: Result<Value, voxvulgi_sourcebook_host::SbError>) -> (ErrorCode, String, Option<u64>) {
    let error = result.expect_err("a refusal");
    (error.code, error.message, error.retry_after_ms)
}

// ---- without a store ----

#[test]
fn wp0367_src_tauri_manifest_unchanged() {
    // A04: src-tauri's manifest equals the G2 base (5e8bbec, line ends normalised) and names no gates or kernel crate.
    use sha2::{Digest, Sha256};
    let manifest = src("../../desktop/src-tauri/Cargo.toml");
    assert_eq!(hex::encode(Sha256::digest(manifest.as_bytes())), "db46650252c2b62589c24017dd39d0d9deee68e17e7a5ce4a8cb4cfbeeb63144");
    assert!(!manifest.contains("voxvulgi_gates") && !manifest.contains("voxvulgi_kernel"));
    for file in ["surreal_desktop_mode.rs", "sourcebook_commands.rs", "surreal_desktop_bridge.rs"] {
        let text = src(&format!("../../desktop/src-tauri/src/{file}"));
        assert!(!text.contains("voxvulgi_gates::") && !text.contains("voxvulgi_kernel::"), "{file} names only voxvulgi_sourcebook_host");
    }
}

#[test]
fn wp0367_capture_repair_runs_in_run_repair_after_plan_repair() {
    // A13, A14: the capture repair is part of run_repair, after plan_repair's voids and repairs, with the shared
    // deadline; run_repair runs before the staging sweep; an unfinished capture repair never turns saves off.
    let schema = src("src/schema.rs");
    let run = &schema[schema.find("pub(crate) fn run_repair(").unwrap()..];
    ordered(run, &["let plan = plan_repair(&lines, &rows, &items_gone);", "journal.append_void(&plan.voids", "journal.append(&plan.repairs)",
        "report.finished = !over(&mut report);", "report.fetch = crate::fetch::repair(host, journal, &lines, started + budget);", "    Ok(report)\n}"]);
    let step = &schema[schema.find("pub fn schema_step_with_report(").unwrap()..];
    ordered(step, &["run_repair(&host, &journal, repair_budget)", "voxvulgi_calendar::attach::sweep_staging("]);
    let fetch = src("src/fetch.rs");
    let repair = &fetch[fetch.find("pub(crate) fn repair(").unwrap()..];
    ordered(repair, &["EntryKind::FETCH_KINDS", "fetched_repair::run(", "host.gate.enter(", "journal.append_void(&voids", "host.fetch.unfinished.store(!report.finished"]);
    assert!(!repair.contains("saves.set("), "an unfinished capture repair leaves saves on");
    // No code path of this packet calls desktop_import_local_file (A17).
    for file in ["src/fetch.rs", "src/schema.rs", "src/adopt.rs", "src/registry.rs", "src/lib.rs"] {
        assert!(!src(file).contains("desktop_import_local_file"), "{file}");
    }
}

#[test]
fn wp0367_schema_order_in_source() {
    // A16, decision startup-order: FETCH_SCHEMA and GATE_SCHEMA after the walk DEFINEs, each timed, before the
    // journal opens; the trace row carries both times.
    let schema = src("src/schema.rs");
    let step = &schema[schema.find("pub fn schema_step_with_report(").unwrap()..];
    ordered(step, &["store.define(voxvulgi_walks::WALK_SCHEMA)", "store.define(voxvulgi_adopt::FETCH_SCHEMA)", "let fetch_index_ms =",
        "store.define(voxvulgi_gates::GATE_SCHEMA)", "let gate_index_ms =", "open_journal(paths)", "run_repair(", "\"fetch_index_ms\": report.fetch_index_ms, \"gate_index_ms\": report.gate_index_ms"]);
    let fetch = src("src/fetch.rs");
    let start = &fetch[fetch.find("pub(crate) fn start(").unwrap()..];
    // Decision trigger's order (lead ruling R10): profile, input, provider, fixture, queue, saves, the wait, disk, enqueue.
    ordered(start, &["ProfileKind::Headless", "max_pages", "fetcher.check_start(url)", "host.queue_runs.load", "fetched::ready(", "let checked = checked?;",
        "ready.map_err(", "sourcebook_fetch_start("]);
}

#[test]
fn wp0367_registry_lists_the_fetch_start() {
    let all = Host::descriptors();
    // WP-0373: the toolbox's commands come after it.
    let last = &all[all.len() - 1 - voxvulgi_toolbox::DESCRIPTORS.len() - voxvulgi_pictures::DESCRIPTORS.len()];
    assert_eq!((last.name, last.effect, last.max_input_bytes), ("sourcebook.fetch.start", Effect::Write, 4_096));
    assert_eq!(all[all.len() - voxvulgi_toolbox::DESCRIPTORS.len() - voxvulgi_pictures::DESCRIPTORS.len()..].iter().map(|d| d.name).collect::<Vec<_>>(), ["sourcebook.sources.list", "sourcebook.sites.list", "sourcebook.source.add", "sourcebook.page.read", "sourcebook.fetch.pause", "sourcebook.fetch.state", "sourcebook.fetch.live", "sourcebook.site.pace", "sourcebook.search.pictures", "sourcebook.search.videos", "sourcebook.video.queue", "sourcebook.dig.open", "sourcebook.dig.report", "sourcebook.branch.save", "sourcebook.branch.close", "sourcebook.site.finding", "sourcebook.pictures.get", "sourcebook.seat_day.reject", "sourcebook.pictures.review"]);
    assert!(Host::serves("sourcebook.fetch.start") && Host::mutates("sourcebook.fetch.start"));
    for profile in [ProfileKind::Installed, ProfileKind::InstalledProof, ProfileKind::Headless] {
        assert!(Host::descriptors_for(profile, true).iter().any(|d| d.name == "sourcebook.fetch.start"), "{profile:?}");
        assert!(!Host::descriptors_for(profile, false).iter().any(|d| d.name == "sourcebook.fetch.start"), "{profile:?} follows actions_enabled");
    }
    assert!(src("src/registry.rs").contains(".chain(voxvulgi_walks::AGENT_DESCRIPTORS).chain(voxvulgi_gates::DESCRIPTORS)"));
}

// ---- pinned server ----

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0376_pictures_require_a_confirmed_occurrence_before_enqueue_and_filing() {
    use voxvulgi_sourcebook_host::{CommandRequest, Surface};
    let _serial = serial();
    let rig = Rig::memory("wp0376_placement");
    queue_open(&rig);
    let fixture = Fixture::start();
    fixture.route("/photo.jpg", 200, "image/jpeg", jpeg(17, 6500));
    let (host, _, _) = fetch_host(&rig, ProfileKind::Headless, vec![fixture.addr()], None, true);
    let subject = call(&host, "sourcebook.subject.define", json!({"subject_id":null,"kind":"person","names":[{"name":"Picture Summer","match":true}],
        "begin_date":null,"expected_rev":0,"confirm_duplicate":true}), Some(&op())).unwrap()["subject_id"].clone();
    let event = call(&host, "sourcebook.calendar.event.define", json!({"event_id":null, "name":"Picture showcase", "other_names":[], "kind":"fansign",
        "when":{"start":{"value":"2020-11-02","precision":"date","timezone":null,"basis":null,"confidence":null},"end":null},
        "zone":null,"venue":null,"city":null,"subject_ids":[subject]}), Some(&op())).unwrap()["event_id"].clone();
    let enqueue = || host.dispatch(CommandRequest {
        command: "sourcebook.pictures.get".into(), operation_id: Some(op()), actor: "codex:agent1".into(),
        actor_verified: true, surface: Surface::Bridge, cancel: CancelFlag::new(),
        input: json!({"subject_id":subject,"event_id":event,"items":[{"picture_link":fixture.url("/photo.jpg"),"page_link":fixture.url("/album")}]}),
    });
    rig.write("UPDATE sb_event SET confirm_state = 'unconfirmed' RETURN NONE;", json!({}));
    assert_eq!(enqueue().unwrap_err().code, ErrorCode::InvalidInput);
    rig.write("UPDATE sb_event SET confirm_state = 'confirmed', earliest_day = 20991231, latest_day = 20991231 RETURN NONE;", json!({}));
    assert_eq!(enqueue().unwrap_err().code, ErrorCode::InvalidInput);
    assert_eq!(count(&rig, "sb_picture_run"), 0);
    assert_eq!(fixture.requests("/photo.jpg"), 0);

    rig.write("UPDATE sb_event SET earliest_day = 20201102, latest_day = 20201102 RETURN NONE;", json!({}));
    let run = enqueue().unwrap();
    let job = rig.sql("SELECT VALUE job_id FROM type::record('sb_picture_run', $run_id);", run.clone())[0][0].clone();
    rig.write("UPDATE sb_event SET confirm_state = 'unconfirmed', timeline_state = 'planned' RETURN NONE;", json!({}));
    let finished = run_job(&rig, &fixture, job.as_str().unwrap(), false);
    let result = call(&host, "sourcebook.run.status", run, Some(&op())).unwrap();
    assert_eq!(result["items"][0]["status"], "failed", "{result} {finished}");
    assert!(result["items"][0]["reason"].as_str().unwrap().contains("confirmed event"), "{result}");
    assert_eq!(count(&rig, "sb_placement"), 0);
    assert_eq!(count(&rig, "sb_book_item"), 0);
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0373_pictures_capture_file_replay_and_reject() {
    use voxvulgi_sourcebook_host::{CommandRequest, Surface};
    let _serial = serial();
    let rig = Rig::memory("wp0373_pictures");
    queue_open(&rig);
    let fixture = Fixture::start();
    let bytes = jpeg(17, 6500);
    fixture.route("/photo.jpg", 200, "image/jpeg", bytes.clone());
    let (host, _, _) = fetch_host(&rig, ProfileKind::Headless, vec![fixture.addr()], None, true);
    let command = |actor: &str, surface: Surface, name: &str, input: Value, operation_id: String| host.dispatch(CommandRequest {
        command: name.into(), input, operation_id: Some(operation_id), actor: actor.to_owned(), actor_verified: true, surface, cancel: CancelFlag::new(),
    });
    let subject = call(&host, "sourcebook.subject.define", json!({"subject_id":null,"kind":"person","names":[{"name":"Picture Summer","match":true}],
        "begin_date":null,"expected_rev":0,"confirm_duplicate":true}), Some(&op())).unwrap()["subject_id"].clone();
    let event = call(&host, "sourcebook.calendar.event.define", json!({"event_id":null, "name":"Picture showcase", "other_names":[], "kind":"fansign",
        "when":{"start":{"value":"2026-11-02","precision":"date","timezone":null,"basis":null,"confidence":null},"end":null},
        "zone":null,"venue":null,"city":null,"subject_ids":[subject]}), Some(&op())).unwrap()["event_id"].clone();
    let seat = "codex:agent1";
    assert_eq!(command(seat, Surface::Bridge, "sourcebook.run.status", json!({}), op()).unwrap_err().code, ErrorCode::NotFound);
    for items in [vec![], vec![json!({"picture_link": fixture.url("/photo.jpg")}); 51]] {
        assert_eq!(command(seat, Surface::Bridge, "sourcebook.pictures.get", json!({"subject_id":subject,"items":items}), op()).unwrap_err().code, ErrorCode::InvalidInput);
    }
    let get = |operation| command(seat, Surface::Bridge, "sourcebook.pictures.get", json!({"subject_id":subject,"event_id":event,
        "items":[{"picture_link":fixture.url("/photo.jpg"), "page_link":fixture.url("/album")}]}), operation).unwrap();
    for expected in ["new", "known"] {
        let operation = op();
        let run = get(operation.clone());
        assert_eq!(get(operation), run);
        let status = |actor| command(actor, Surface::Bridge, "sourcebook.run.status", run.clone(), op());
        assert_eq!(status("codex:agent2").unwrap_err().code, ErrorCode::NotFound);
        assert_eq!(status(seat).unwrap()["items"][0]["status"], "waiting");
        let job = rig.sql("SELECT VALUE job_id FROM type::record('sb_picture_run', $run_id);", run.clone())[0][0].clone();
        let finished = run_job(&rig, &fixture, job.as_str().unwrap(), false);
        let answer = status(seat).unwrap();
        assert_eq!(answer["state"], "succeeded", "{answer} {finished}");
        assert_eq!(answer["items"][0]["status"], expected, "{answer}");
        assert_eq!(answer["items"][0]["scrape_id"], sha(&bytes));
        assert_eq!(answer["items"][0]["source_url"], fixture.url("/album"));
        assert_eq!(answer["items"][0]["source_id"], sha(fixture.url("/album").as_bytes()));
        let mut review = json!({"run_id":run["run_id"], "scrape_id":sha(&bytes)});
        let ask = |actor, data| command(actor, Surface::Bridge, "sourcebook.pictures.review", data, op());
        assert_eq!(ask("codex:agent2", review.clone()).unwrap_err().code, ErrorCode::NotFound);
        let before = ask(seat, review.clone()).unwrap();
        if expected == "new" {
            assert_eq!(before["review"]["decision"], "candidate");
            review["decision"] = json!("uncertain");
            review["expected_rev"] = json!(0);
            review["evidence"] = json!("fixture:identity");
            let saved = ask(seat, review).unwrap();
            assert_eq!(saved["review"]["rev"], 1);
        } else {
            assert_eq!(before["review"]["evidence"], "fixture:identity");
            assert_eq!(before["review"]["decision"], "uncertain");
            assert_eq!(count(&rig, "sb_picture_review"), 1);
        }
    }
    assert_eq!(fixture.requests("/photo.jpg"), 1);
    assert_eq!(fixture.requests("/album"), 0);
    assert_eq!(count(&rig, "library_item"), 1);
    assert_eq!(count(&rig, "sb_visit"), 2);
    assert_eq!(rig.sql("SELECT VALUE pictures FROM sb_meta WHERE kind = 'toolbox_day' AND actor = string::slice($seat, 1);", json!({"seat":voxvulgi_kernel::text::text(seat)}))[0], json!([1]));
    assert_eq!(rig.sql("SELECT VALUE event_id FROM sb_fetched;", json!({}))[0], json!([event]));
    rig.write("UPDATE sb_meta SET pictures = 2000 WHERE kind = 'toolbox_day' AND actor = string::slice($seat, 1) RETURN NONE;", json!({"seat":voxvulgi_kernel::text::text(seat)}));
    let over = command(seat, Surface::Bridge, "sourcebook.pictures.get", json!({"subject_id":subject,
        "items":[{"picture_link":fixture.url("/photo.jpg")}]}), op()).unwrap_err();
    assert_eq!(over.code, ErrorCode::TooMany);
    assert!(over.retry_after_ms.is_some());
    let book = rig.sql("SELECT added_by, added_day, page_link, in_book FROM sb_book_item;", json!({}))[0][0].clone();
    assert_eq!(book["added_by"], seat);
    assert_eq!(book["page_link"], fixture.url("/album"));
    assert_eq!(book["in_book"], true);
    let reject = |surface| command("operator", surface, "sourcebook.seat_day.reject", json!({"seat":seat,"day":book["added_day"]}), op());
    assert_eq!(reject(Surface::Bridge).unwrap_err().code, ErrorCode::NotPermitted);
    assert_eq!(reject(Surface::Window).unwrap()["removed"], 1);
    assert_eq!(count(&rig, "library_item"), 1);
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0367_schema_defines_fetch_and_gate_tables() {
    let _serial = serial();
    let rig = Rig::memory("wp0367_schema");
    let (_host, _info, report) = fetch_host(&rig, ProfileKind::Headless, Vec::new(), None, false);
    let info = rig.sql("INFO FOR DB;", json!({}));
    for table in ["sb_fetched", "sb_host", "sb_image_source"] {
        assert!(info[0]["tables"].get(table).is_some(), "{table}");
    }
    let indexes = rig.sql("INFO FOR TABLE sb_fetched;", json!({}));
    for index in ["idx_sb_fetched_state", "idx_sb_fetched_scrape", "idx_sb_fetched_job"] {
        assert!(indexes[0]["indexes"].get(index).is_some(), "{index}");
    }
    let row = rig.traced("sourcebook_schema").pop().unwrap();
    assert!(row["fetch_index_ms"].is_u64() && row["gate_index_ms"].is_u64(), "{row}");
    assert!(report.saves_enabled && report.repair.fetch.finished, "{:?}", report.repair);
    let repair = rig.traced("sourcebook_repair").pop().unwrap();
    for field in ["parts_seen", "parts_removed", "torn_removed", "placed", "replaced_lost_names", "stored", "registered", "second_finds", "dropped",
        "voided", "conflicts", "pending_left", "elapsed_ms", "finished"] {
        assert!(repair["fetch"].get(field).is_some(), "sourcebook_repair.fetch.{field}: {repair}");
    }
    assert_eq!(repair["fetch"].as_object().unwrap().len(), 14);
    // Safe Mode (no queue) defines them too: the schema step never looks at the queue.
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0367_install_fetch_answers_info() {
    let _serial = serial();
    let rig = Rig::memory("wp0367_install");
    let (a, b) = (Fixture::start(), Fixture::start());
    let (_host, info, _) = fetch_host(&rig, ProfileKind::Headless, vec![a.addr(), b.addr()], None, true);
    assert_eq!(info["fixture_origins"], json!([a.origin(), b.origin()]), "exactly the given origins (A33)");
    assert_eq!((&info["live"], &info["client_name"]), (&json!(false), &json!("VoxVulgi/0.2.1 (personal archive)")));
    assert_eq!(info["limits"]["page_bytes"], 8_388_608);
    let installed = rig.traced("sourcebook_fetch_installed").pop().unwrap();
    assert_eq!(installed, json!({"live": false, "client_name": "VoxVulgi/0.2.1 (personal archive)", "fixture_origins": 2, "error": null}));
    // An installed profile installs the same ports with no fixture origin.
    let other = Rig::memory("wp0367_install_installed");
    let (_host, info, _) = fetch_host(&other, ProfileKind::Installed, Vec::new(), None, true);
    assert_eq!(info["fixture_origins"], json!([]));
    // A list the Fetcher refuses leaves no ports and says why in the row.
    let (host, _) = other.host();
    let refused = host.install_fetch(voxvulgi_sourcebook_host::FetchSetup { app_version: "0.2.1".into(),
        fixture_origins: vec!["127.0.0.2:5000".parse().unwrap()], observer: None }).unwrap_err();
    assert!(refused.contains("1 to 4 different"), "{refused}");
    assert_eq!(other.traced("sourcebook_fetch_installed").pop().unwrap()["error"], json!(refused));
}

fn host_params(key: &str, mut row: Value) -> Value {
    let mut text = Value::Null;
    voxvulgi_kernel::text::split_text(&mut row, &mut text);
    json!({"key": key, "row": row, "text": text})
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0367_sb_host_sql_on_pinned_server() {
    // Lead ruling R6 (MT-05 departure 12): the gate's READ and SAVE statements on the pinned server.
    use voxvulgi_gates::pace::{host_record_key, READ_HOST_SQL, SAVE_HOST_SQL};
    let _serial = serial();
    let rig = Rig::memory("wp0367_sb_host");
    let _ = rig.host();
    let key = host_record_key("127.0.0.1:5000");
    assert_eq!(rig.sql(READ_HOST_SQL, json!({"key": key})).last().unwrap(), &json!([]), "no row yet");
    let row = json!({"host": "127.0.0.1:5000", "next_allowed_ms": 17, "wait_until_ms": 1_900_000_000_000_i64, "wait_level": 2,
        "wait_reason": "rate limited", "wait_status": 429, "day": 20_434, "pages": 3, "pictures": 9, "updated_at_ms": 5});
    rig.write(SAVE_HOST_SQL, host_params(&key, row.clone()));
    rig.write(SAVE_HOST_SQL, host_params(&key, row.clone()));
    let read = rig.sql(READ_HOST_SQL, json!({"key": key})).last().unwrap().clone();
    assert_eq!(read.as_array().unwrap().len(), 1, "{read}");
    for field in ["host", "next_allowed_ms", "wait_until_ms", "wait_level", "wait_reason", "wait_status", "day", "pages", "pictures"] {
        assert_eq!(read[0][field], row[field], "{field}");
    }
    let cleared = json!({"host": "127.0.0.1:5000", "next_allowed_ms": 18, "wait_until_ms": null, "wait_level": 0, "wait_reason": null,
        "wait_status": null, "day": 20_434, "pages": 4, "pictures": 9, "updated_at_ms": 6});
    rig.write(SAVE_HOST_SQL, host_params(&key, cleared));
    let read = rig.sql(READ_HOST_SQL, json!({"key": key})).last().unwrap().clone();
    assert!(read[0]["wait_until_ms"].is_null() && read[0]["pages"] == 4, "{read}");
    assert_eq!(count(&rig, "sb_host"), 1);
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0373_installed_live_access() {
    use voxvulgi_sourcebook_host::{CommandRequest, Surface};
    let _serial = serial();
    let rig = Rig::memory("wp0373_live");
    let issue = |host: &Host, surface: Surface, command: &str, input: Value| host.dispatch(CommandRequest {
        command: command.into(), input, operation_id: Some(op()), actor: "operator".into(),
        actor_verified: surface == Surface::Window, surface, cancel: CancelFlag::new(),
    });
    let state = |host: &Host| issue(host, Surface::Window, "sourcebook.fetch.state", json!({})).unwrap();
    let live = |host: &Host, surface, enabled: bool| issue(host, surface, "sourcebook.fetch.live", json!({"enabled": enabled}));
    let (host, info, _) = fetch_host(&rig, ProfileKind::Installed, vec![], None, true);
    assert_eq!(info["live"], false);
    assert_eq!(state(&host)["live_enabled"], false);
    assert_eq!(live(&host, Surface::Bridge, true).unwrap_err().code, ErrorCode::NotPermitted);
    assert_eq!(host.fetch_live_enabled(), Some(false));
    assert!(host.prepare_public_job(|| Err(voxvulgi_kernel::SbError::invalid_input("seat refused"))).is_err());
    assert_eq!(host.fetch_live_enabled(), Some(false));
    host.prepare_public_job(|| Ok(())).unwrap();
    host.prepare_public_job(|| Ok(())).unwrap();
    assert_eq!(host.fetch_live_enabled(), Some(true));
    live(&host, Surface::Window, true).unwrap();
    for paused in [true, false] {
        issue(&host, Surface::Window, "sourcebook.fetch.pause", json!({"paused": paused})).unwrap();
        let current = state(&host);
        assert_eq!(current["paused"], paused);
        if paused {
            assert_eq!(host.prepare_public_job(|| panic!("no seat during pause")).unwrap_err().code, ErrorCode::NotPermitted);
        }
        assert_eq!(current["live_enabled"], true);
        assert_eq!(current["live_ready"], true);
    }
    host.shutdown(Duration::from_secs(3));
    let (host, info, _) = fetch_host(&rig, ProfileKind::Installed, vec![], None, true);
    assert_eq!(info["live"], true);
    assert_eq!(state(&host)["live_enabled"], true);
    live(&host, Surface::Window, false).unwrap();
    assert_eq!(host.prepare_public_job(|| panic!("no seat after revocation")).unwrap_err().code, ErrorCode::NotPermitted);
    assert_eq!(state(&host)["live_enabled"], false);
    host.shutdown(Duration::from_secs(3));
    for profile in [ProfileKind::Headless, ProfileKind::InstalledProof] {
        let (host, _, _) = fetch_host(&rig, profile, vec![], None, false);
        assert_eq!(live(&host, Surface::Window, true).unwrap_err().code, ErrorCode::NotPermitted);
        assert!(state(&host).get("live_supported").is_none());
        assert_eq!(host.prepare_public_job(|| panic!("no installed job in proof mode")).unwrap_err().code, ErrorCode::NotPermitted);
        host.shutdown(Duration::from_secs(3));
    }
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0367_start_answers_and_refusals() {
    let _serial = serial();
    // The profile refusal comes first, on both installed kinds.
    for profile in [ProfileKind::Installed, ProfileKind::InstalledProof] {
        let rig = Rig::memory("wp0367_start_installed");
        let (host, _, _) = fetch_host(&rig, profile, Vec::new(), None, true);
        let (code_, text, _) = code(start(&host, "not even a link", 20));
        assert_eq!((code_, text.as_str()), (ErrorCode::NotPermitted,
            "This version starts Sourcebook fetch jobs only on an isolated test profile with fixture hosts."), "{profile:?}");
    }
    let rig = Rig::memory("wp0367_start");
    let (fixture, waiting) = (Fixture::start(), Fixture::start());
    let (host, _, _) = fetch_host(&rig, ProfileKind::Headless, vec![fixture.addr(), waiting.addr()], None, false);
    // Input.
    for (input, why) in [(json!({}), "no url"), (json!({"source_url": "ftp://127.0.0.1/x"}), "scheme"), (json!({"source_url": format!("http://u:p@127.0.0.1:{}/", fixture.port)}), "user info"),
        (json!({"source_url": format!("{}{}", fixture.url("/"), "a".repeat(2_049))}), "too long"), (json!({"source_url": fixture.url("/"), "max_pages": 0}), "zero pages"),
        (json!({"source_url": fixture.url("/"), "max_pages": 201}), "201 pages"), (json!({"source_url": fixture.url("/"), "max_pages": "5"}), "text pages")] {
        assert_eq!(call(&host, "sourcebook.fetch.start", input, Some(&op())).unwrap_err().code, ErrorCode::InvalidInput, "{why}");
    }
    assert_eq!(call(&host, "sourcebook.fetch.start", json!({"source_url": fixture.url("/")}), None).unwrap_err().code, ErrorCode::InvalidInput, "an operation id is needed");
    // A provider host, then a host that is no fixture origin: both before the queue check.
    let (provider, text, _) = code(start(&host, "https://www.youtube.com./@someone", 20));
    assert!(provider == ErrorCode::NotPermitted && text.contains("youtube.com"), "{text}");
    assert_eq!(code(start(&host, "http://127.0.0.1:9/gallery/", 20)).1, "Live fetching is off in this version; only this profile's fixture hosts can be fetched.");
    // A site wait, but no queue: the queue refusal comes before the wait (decision trigger's order).
    use voxvulgi_gates::pace::{host_record_key, SAVE_HOST_SQL};
    let now = voxvulgi_kernel::now_ms();
    let waiting_key = format!("127.0.0.1:{}", waiting.port);
    rig.write(SAVE_HOST_SQL, host_params(&host_record_key(&waiting_key), json!({"host": waiting_key, "next_allowed_ms": 0, "wait_until_ms": now + 600_000,
        "wait_level": 1, "wait_reason": "rate limited", "wait_status": 429, "day": now / 86_400_000, "pages": 0, "pictures": 0, "updated_at_ms": now})));
    let queue_text = "Sourcebook fetches need the job queue; start VoxVulgi without Safe Mode.";
    assert_eq!(code(start(&host, &waiting.url("/gallery/"), 20)), (ErrorCode::NotReady, queue_text.to_owned(), None));
    assert_eq!(code(start(&host, &fixture.url("/gallery/"), 20)).1, queue_text);
    host.start_upkeep();
    let (busy, text, retry) = code(start(&host, &waiting.url("/gallery/"), 20));
    assert!(busy == ErrorCode::Busy && text.starts_with("This site asked VoxVulgi to wait; Sourcebook may fetch there again at ") && text.ends_with(" UTC."), "{text}");
    assert!(retry.is_some_and(|ms| ms > 590_000 && ms <= 600_000), "{retry:?}");
    // The start: a new source row, a queued job with the owner mark, the fixed request.
    let url = fixture.url("/gallery/");
    let answer = start(&host, &url, 7).unwrap();
    let mut keys: Vec<String> = answer.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(keys, ["client_name", "created", "host", "job_id", "source_id"]);
    assert_eq!((&answer["created"], &answer["host"], &answer["client_name"]), (&json!(true), &json!(format!("127.0.0.1:{}", fixture.port)), &json!("VoxVulgi/0.2.1 (personal archive)")));
    let source_id = answer["source_id"].as_str().unwrap().to_owned();
    assert_eq!(source_id, sha(url.as_bytes()));
    let job = row(&rig, "job", &job_of(&answer));
    assert_eq!((&job["type"], &job["track"], &job["lane"], &job["status"]), (&json!("download_image_batch"), &json!("image_archive"), &json!("recurring"), &json!("queued")));
    assert!(job.get("source_subscription_id").is_none_or(Value::is_null), "{job}");
    let params: Value = serde_json::from_str(job["params_json"].as_str().unwrap()).unwrap();
    assert_eq!((&params["sb_owner"], &params["sb_source_id"], &params["start_urls"], &params["max_pages"]), (&json!("sourcebook"), &json!(source_id), &json!([url]), &json!(7)));
    assert!(params["auth_cookie"].is_null() && params["delay_ms"] == 0);
    let source = row(&rig, "sb_image_source", &source_id);
    assert_eq!((&source["state"], &source["source_url"], &source["last_job_id"], &source["max_pages"]), (&json!("active"), &json!(url), &answer["job_id"], &json!(7)));
    // The same source again while its job is queued.
    assert_eq!(code(start(&host, &url, 7)), (ErrorCode::Busy, "A Sourcebook fetch of this source is already queued or running.".to_owned(), Some(5_000)));
    // After the job ended the row is reused.
    rig.write("UPDATE type::record('job', $id) SET status = 'canceled' RETURN NONE;", json!({"id": job_of(&answer)}));
    let again = start(&host, &url, 7).unwrap();
    assert_eq!((&again["created"], &again["source_id"]), (&json!(false), &json!(source_id)));
    assert_eq!(row(&rig, "sb_image_source", &source_id)["last_job_id"], again["job_id"]);
    rig.write("UPDATE type::record('job', $id) SET status = 'canceled' RETURN NONE;", json!({"id": job_of(&again)}));
    // 500 sources: a new URL is refused; the known one is still accepted.
    let keys: Vec<String> = (count(&rig, "sb_image_source")..500).map(|n| format!("seed{n:03}")).collect();
    rig.write("FOR $key IN $keys { CREATE type::record('sb_image_source', $key) SET source_id = $key, state = 'active' RETURN NONE; };", json!({"keys": keys}));
    assert_eq!(code(start(&host, &fixture.url("/another/"), 20)), (ErrorCode::NotPermitted, "Sourcebook may own at most 500 image sources.".to_owned(), None));
    assert_eq!(start(&host, &url, 7).unwrap()["created"], false);
    // The operator's image rows never see a Sourcebook source (A50 is store_fetch_operator_rows.rs).
    assert_eq!(count(&rig, "image_subscription"), 0);
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0367_capture_check_unfinished_refuses_only_fetching() {
    // A13, A51: a capture repair that did not finish leaves saves on and refuses only Sourcebook fetching (NOT_READY with
    // its sentence, before a site wait) until a start finishes it.
    let _serial = serial();
    let rig = Rig::memory("wp0367_unfinished");
    let fixture = Fixture::start();
    let _ = rig.host();
    let rows: Vec<Value> = (0..65u32).map(|n| {
        let scrape = sha(format!("missing picture {n}").as_bytes());
        let fetch_id = sha(format!("link {n}\n{scrape}").as_bytes());
        json!({"id": fetch_id, "fetch_id": fetch_id, "scrape_id": scrape, "state": "pending", "how": "stored", "type": "jpg", "size": 10,
            "store_path": format!("{}/{scrape}.jpg", &scrape[..3]), "picture_link": format!("http://127.0.0.1:9/p{n}.jpg"), "page_link": "http://127.0.0.1:9/",
            "source_id": "s", "source_url": "http://127.0.0.1:9/", "job_id": "j", "save_id": "x", "rev": 1, "field_save": {"fetch_capture": "x"},
            "created_at_ms": 1, "updated_at_ms": 1})
    }).collect();
    rig.sql("INSERT INTO sb_fetched $rows RETURN NONE;", json!({"rows": rows}));
    let mut starts = 0;
    loop {
        starts += 1;
        let (host, _, report) = fetch_host(&rig, ProfileKind::Headless, vec![fixture.addr()], None, true);
        assert!(report.saves_enabled, "an unfinished capture repair never turns saves off: {report:?}");
        if report.repair.fetch.finished {
            assert!(starts >= 2, "65 pending rows need two starts (64 per start)");
            fixture.page("/gallery/", &[]);
            assert_eq!(start(&host, &fixture.url("/gallery/"), 1).unwrap()["created"], true);
            break;
        }
        assert!(report.repair.fetch.pending_left > 0, "{:?}", report.repair.fetch);
        let (refused, text, _) = code(start(&host, &fixture.url("/gallery/"), 1));
        assert_eq!((refused, text.as_str()), (ErrorCode::NotReady, "The capture check of the last start did not finish; restart VoxVulgi to finish it."));
        // Other saves stay on: a note save of the operator still succeeds.
        let status = call(&host, "sourcebook.journal.status", json!({}), None).unwrap();
        assert_ne!(status["saves_enabled"], false, "{status}");
        assert!(starts < 6, "the capture repair never finished");
    }
    assert_eq!(fetched_rows(&rig).iter().filter(|r| r["state"] == "pending").count(), 0);
}

/// A full capture of the two-picture gallery on the given run path; answers the job id.
fn capture(rig: &Rig, fixture: &Fixture, host: &Arc<Host>, page: &str, installed: bool) -> (String, Value) {
    let answer = start(host, &fixture.url(page), 5).expect("start");
    let job_id = job_of(&answer);
    let job = run_job(rig, fixture, &job_id, installed);
    (job_id, job)
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0367_full_capture_on_fixture() {
    let _serial = serial();
    let rig = Rig::memory("wp0367_full");
    queue_open(&rig);
    let fixture = Fixture::start();
    let pictures = gallery(&fixture, "/gallery/");
    let (host, _, _) = fetch_host(&rig, ProfileKind::Headless, vec![fixture.addr()], None, true);
    let (job_id, job) = capture(&rig, &fixture, &host, "/gallery/", false);
    assert_eq!(job["status"], "succeeded", "{job}");
    let rows = fetched_rows(&rig);
    assert_eq!(rows.len(), 2, "{rows:?}");
    for (picture, bytes) in ["/media/photo_one.jpg", "/media/photo_two.jpg"].iter().zip(&pictures) {
        let scrape = sha(bytes);
        let fetched = rows.iter().find(|r| r["scrape_id"] == scrape).unwrap_or_else(|| panic!("row of {picture}"));
        assert_eq!((&fetched["state"], &fetched["how"], &fetched["type"], &fetched["job_id"], &fetched["picture_link"]),
            (&json!("registered"), &json!("stored"), &json!("jpg"), &json!(job_id), &json!(fixture.url(picture))));
        assert_eq!(std::fs::read(store_file(&rig, &scrape, "jpg")).unwrap(), *bytes, "the store file holds the bytes");
        let item_id = fetched["item_id"].as_str().unwrap();
        let item = row(&rig, "library_item", item_id);
        // A17, review-1 M6: the media path finalize_guarded wrote is exactly adopt's store_media_path.
        assert_eq!(item["media_path"], json!(voxvulgi_adopt::fetched::store_media_path(&data_root(&rig), &scrape, "jpg").unwrap()));
        assert_eq!(row(&rig, "library_download_lineage", item_id)["source_job_id"], json!(job_id));
        assert_eq!(row(&rig, "ingest_provenance", item_id)["provider"], "image_archive");
        let hashed = rig.sql("SELECT VALUE hash FROM sb_item WHERE item_id = $id;", json!({"id": item_id}));
        assert_eq!(hashed[0], json!([scrape]), "S7 wrote sb_item.hash");
    }
    assert!(parts(&rig).is_empty(), "every part removed: {:?}", parts(&rig));
    // The journal: two fetch.capture lines, then the job-end checkpoint (A15, R7).
    let kinds = journal_kinds(&host);
    let last_fetch = kinds.iter().filter(|(k, _)| *k == EntryKind::FetchCapture).map(|(_, s)| *s).max().expect("fetch.capture lines");
    assert_eq!(kinds.iter().filter(|(k, _)| *k == EntryKind::FetchCapture).count(), 2);
    assert!(kinds.iter().any(|(k, s)| *k == EntryKind::Checkpoint && *s > last_fetch), "a checkpoint follows the last fetch line: {kinds:?}");
    // Trace rows (A45, R6): the job row with its counts; hosts and counts only.
    let ended = job_rows(&rig, "sourcebook_fetch_job", &job_id);
    assert_eq!(ended.len(), 1, "job_end once");
    assert_eq!((&ended[0]["end_reason"], &ended[0]["pages"], &ended[0]["pictures_stored"], &ended[0]["second_finds"]), (&json!(null), &json!(1), &json!(2), &json!(0)));
    assert_eq!(ended[0].as_object().unwrap().len(), 7, "{}", ended[0]);
    let trace = fetch_trace_text(&rig);
    for secret in ["/gallery", "/media", "photo_", "cookie", "Cookie", &data_root(&rig).to_string_lossy().replace('\\', "\\\\")] {
        assert!(!trace.contains(secret), "{secret} in {trace}");
    }
    // The fixture saw the client name and no cookie, Authorization or Referer header (F4).
    for logged in fixture.log.lock().unwrap().iter() {
        assert!(logged.headers.iter().any(|(n, v)| n == "user-agent" && v == "VoxVulgi/0.2.1 (personal archive)"), "{logged:?}");
        assert!(!logged.headers.iter().any(|(n, _)| matches!(n.as_str(), "cookie" | "authorization" | "referer")), "{logged:?}");
    }
    let host_row = rig.sql("SELECT * FROM sb_host;", json!({}))[0].clone();
    assert_eq!((&host_row[0]["pages"], &host_row[0]["pictures"]), (&json!(1), &json!(2)), "the gate counted through sb_host: {host_row}");
    // A second run of the same source: the links are linked, so no picture request and no new item.
    let items = count(&rig, "library_item");
    let asked = fixture.requests("/media/photo_one.jpg") + fixture.requests("/media/photo_two.jpg");
    let (second, job) = capture(&rig, &fixture, &host, "/gallery/", false);
    assert_eq!(job["status"], "succeeded", "{job}");
    assert_eq!(count(&rig, "library_item"), items);
    assert_eq!(fixture.requests("/media/photo_one.jpg") + fixture.requests("/media/photo_two.jpg"), asked, "no request for a linked link");
    assert_eq!(job_rows(&rig, "sourcebook_fetch_job", &second)[0]["pictures_stored"], 0);
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0367_c7_matches_real_finalize_media_path() {
    // Review-1 M6: an item written by the real finalize_guarded is found by the repair through store_media_path:
    // a pending row left beside it (S6 committed, S7 not yet) is settled by C7 at the next start.
    let _serial = serial();
    let rig = Rig::memory("wp0367_c7");
    queue_open(&rig);
    let fixture = Fixture::start();
    let bytes = jpeg(21, 5_000);
    fixture.route("/media/photo_c7.jpg", 200, "image/jpeg", bytes.clone());
    fixture.page("/c7/", &["/media/photo_c7.jpg"]);
    let (host, _, _) = fetch_host(&rig, ProfileKind::Headless, vec![fixture.addr()], None, true);
    let (_job, job) = capture(&rig, &fixture, &host, "/c7/", false);
    assert_eq!(job["status"], "succeeded");
    let scrape = sha(&bytes);
    let fetched = fetched_rows(&rig).pop().unwrap();
    let media_path = row(&rig, "library_item", fetched["item_id"].as_str().unwrap())["media_path"].clone();
    let expected = voxvulgi_adopt::fetched::store_media_path(&data_root(&rig), &scrape, "jpg").unwrap();
    assert_eq!(media_path, json!(expected));
    assert!(expected.starts_with(r"\\?\"), "the verbatim form finalize_guarded stores on Windows: {expected}");
    // Turn the row back to pending (as an S7 that never ran) and put the part back; C7 settles it.
    rig.write("UPDATE type::record('sb_fetched', $id) SET state = 'pending', item_id = NULL, rev = rev + 1 RETURN NONE;", json!({"id": fetched["fetch_id"]}));
    std::fs::create_dir_all(data_root(&rig).join(".staging")).unwrap();
    std::fs::write(data_root(&rig).join(".staging").join(format!("cap-{scrape}.part")), &bytes).unwrap();
    let (_host, _, report) = fetch_host(&rig, ProfileKind::Headless, vec![fixture.addr()], None, true);
    assert_eq!((report.repair.fetch.registered, report.repair.fetch.parts_removed), (1, 1), "{:?}", report.repair.fetch);
    assert_eq!(fetched_rows(&rig).pop().unwrap()["state"], "registered");
    assert!(parts(&rig).is_empty());
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0367_s7_save_failure_settled_next_start() {
    // A51 (decision capture-sequence, review-1 M7): S6 committed and the S7 save stays BUSY after three retries: the
    // job stops "not saved", the library item exists, the row stays pending and the part stays; the next start's C7
    // writes the rows from the row and line.
    let _serial = serial();
    let rig = Rig::memory("wp0367_s7");
    queue_open(&rig);
    let fixture = Fixture::start();
    let bytes = jpeg(31, 5_500);
    fixture.route("/media/photo_s7.jpg", 200, "image/jpeg", bytes.clone());
    fixture.page("/s7/", &["/media/photo_s7.jpg"]);
    let threads: Arc<Mutex<Vec<std::thread::JoinHandle<()>>>> = Arc::default();
    let spawned = Arc::clone(&threads);
    let observer: Observer = Some(Arc::new(move |step: CaptureStep| {
        if step != CaptureStep::EngineCommitted {
            return;
        }
        // One save holds the gate and four more wait: the settle save is answered BUSY at once (MAX_WAITING).
        let mut held = spawned.lock().unwrap();
        held.push(std::thread::spawn(|| { let _g = SaveGate::global().enter(&CancelFlag::new(), Duration::from_secs(30)).unwrap(); std::thread::sleep(Duration::from_secs(6)); }));
        std::thread::sleep(Duration::from_millis(200));
        for _ in 0..SaveGate::MAX_WAITING {
            held.push(std::thread::spawn(|| { let _ = SaveGate::global().enter(&CancelFlag::new(), Duration::from_secs(30)); }));
        }
        std::thread::sleep(Duration::from_millis(300));
    }));
    let (host, _, _) = fetch_host(&rig, ProfileKind::Headless, vec![fixture.addr()], observer, true);
    let (job_id, job) = capture(&rig, &fixture, &host, "/s7/", false);
    for handle in threads.lock().unwrap().drain(..) {
        handle.join().unwrap();
    }
    assert_eq!(job["status"], "succeeded", "{job}");
    assert_eq!(job_rows(&rig, "sourcebook_fetch_job", &job_id)[0]["end_reason"], "not saved");
    let scrape = sha(&bytes);
    let fetched = fetched_rows(&rig).pop().unwrap();
    assert_eq!((&fetched["state"], &fetched["item_id"]), (&json!("pending"), &json!(null)));
    assert_eq!(parts(&rig), [format!("cap-{scrape}.part")], "the part is kept for the repair");
    let path = voxvulgi_adopt::fetched::store_media_path(&data_root(&rig), &scrape, "jpg").unwrap();
    let items = rig.sql("SELECT VALUE vv_id FROM library_item WHERE media_path = $p;", json!({"p": path}))[0].clone();
    assert_eq!(items.as_array().unwrap().len(), 1, "S6 committed: {items}");
    let (host, _, report) = fetch_host(&rig, ProfileKind::Headless, vec![fixture.addr()], None, true);
    assert_eq!((report.repair.fetch.registered, report.repair.fetch.parts_removed, report.repair.fetch.finished), (1, 1, true), "{:?}", report.repair.fetch);
    let settled = fetched_rows(&rig).pop().unwrap();
    assert_eq!((&settled["state"], &settled["item_id"]), (&json!("registered"), &items[0]));
    assert!(journal_kinds(&host).iter().any(|(k, _)| *k == EntryKind::ItemHash), "C7 wrote the item.hash line");
    assert!(parts(&rig).is_empty());
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0367_installed_run_path_takes_the_slot() {
    // A32 (review-1 M2, recheck N4, lead ruling R9 departure 4): a Sourcebook job run by the installed-path workers
    // (start_desktop(.., true)) takes the one job slot, ends once and writes the job-end checkpoint.
    let _serial = serial();
    let rig = Rig::memory("wp0367_installed_path");
    queue_open(&rig);
    downloads_inside_profile(&rig);
    let fixture = Fixture::start();
    let _ = gallery(&fixture, "/installed/");
    let holders: Arc<Mutex<Vec<Option<String>>>> = Arc::default();
    let seen = Arc::clone(&holders);
    let observer: Observer = Some(Arc::new(move |step: CaptureStep| {
        if step == CaptureStep::Placed {
            seen.lock().unwrap().push(voxvulgi_gates::slot::JobSlot::process().holder());
        }
    }));
    let (host, _, _) = fetch_host(&rig, ProfileKind::Headless, vec![fixture.addr()], observer, true);
    let answer = start(&host, &fixture.url("/installed/"), 5).unwrap();
    let job_id = job_of(&answer);
    let before = table_counts(&rig);
    let job = run_job(&rig, &fixture, &job_id, true);
    assert_eq!(job["status"], "succeeded", "{job}");
    assert_eq!(*holders.lock().unwrap(), vec![Some(job_id.clone()); 2], "the slot was held by the job at each placement");
    assert_eq!(voxvulgi_gates::slot::JobSlot::process().holder(), None, "released at job end");
    assert_eq!(job_rows(&rig, "sourcebook_fetch_job", &job_id).len(), 1, "FetchPort::job_end once");
    assert_eq!(fetched_rows(&rig).iter().filter(|r| r["state"] == "registered").count(), 2);
    let kinds = journal_kinds(&host);
    let last_fetch = kinds.iter().filter(|(k, _)| *k == EntryKind::FetchCapture).map(|(_, s)| *s).max().unwrap();
    assert!(kinds.iter().any(|(k, s)| *k == EntryKind::Checkpoint && *s > last_fetch), "the job-end checkpoint: {kinds:?}");
    // The side effects of the installed start on this profile: begin_desktop_run (no subscription to stop; the
    // recurring pause set to '0') and sweep_request_cookies (no request cookie); no operator subscription row changed.
    let after = table_counts(&rig);
    for table in ["youtube_subscription", "instagram_subscription", "tiktok_subscription", "image_subscription", "subscription"] {
        assert_eq!(before.get(table), after.get(table), "{table}");
    }
    assert_eq!(row(&rig, "meta", "jobs_recurring_paused")["value"], "0");
    let changed: Vec<&String> = after.iter().filter(|(t, n)| before.get(*t) != Some(n)).map(|(t, _)| t).collect();
    eprintln!("installed path: tables whose row count changed during the run: {changed:?}");
    assert!(rig.paths.effective_download_dir().unwrap().starts_with(&rig.paths.base_dir));
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0367_start_page_skip_passes_worker_both_paths() {
    // A27 (recheck 2 R2-1): a start page answering 404, and one answering a picture type, end the job succeeded with
    // end_reason 'blocked' on both run paths, never failed by execute_attempt's pages_crawled 0 check.
    let _serial = serial();
    let rig = Rig::memory("wp0367_start_page");
    queue_open(&rig);
    downloads_inside_profile(&rig);
    let fixture = Fixture::start();
    let (host, _, _) = fetch_host(&rig, ProfileKind::Headless, vec![fixture.addr()], None, true);
    for installed in [false, true] {
        for page in ["/missing_start/", "/picture_start/"] {
            let page = format!("{page}{installed}/");
            if page.starts_with("/picture_start/") {
                fixture.route(&page, 200, "image/png", vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10, 0, 0, 0, 13]);
            }
            let job_id = job_of(&start(&host, &fixture.url(&page), 2).unwrap());
            let job = run_job(&rig, &fixture, &job_id, installed);
            assert_eq!(job["status"], "succeeded", "{page} installed {installed}: {job}");
            assert_eq!(job_rows(&rig, "sourcebook_fetch_job", &job_id)[0]["end_reason"], "blocked", "{page} installed {installed}");
            assert_eq!(job_rows(&rig, "sourcebook_fetch_stop", &job_id)[0]["reason"], "blocked");
            assert_eq!(fixture.requests(&page), 1, "one request, then the stop");
        }
    }
}
