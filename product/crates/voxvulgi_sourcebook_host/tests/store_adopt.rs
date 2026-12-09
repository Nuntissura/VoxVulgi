//! WP-0365 MT-04 host store tests on the pinned server (A07, A08 to A10, A14, A16 to A18, A26, A28,
//! A29, A32): the registry serves both command tables; a J1-shaped old job is previewed (nothing
//! written) and brought in end to end through the real register path (the engine's local import on
//! the isolated profile), checked by independent reads (store files and bytes, fsutil, library rows,
//! sb_item, captures, Hidden, sources, the job's listing), with every answer field of the interface;
//! a rerun adds 0 and exactly two batch.def lines; a restart voids 0 lines; store requests are counted
//! by a counting proxy in front of the server (at most 15 per picture on average) and each chunk save
//! holds the gate under 250 ms; start refusals (bridge on an installed-kind profile, Safe Mode, wrong
//! hash, a changed folder) write nothing; the shelf statements are index scans without Sort, 1,050
//! pictures of one day page each once in order, and a 200-row page and the days answer keep their
//! budgets at 6,000 captures. Folders are left in place (standing rule).

mod adopt_fixture;
mod archiver_fixture;
mod store_harness;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use adopt_fixture::{build, listing, Job, TASK};
use archiver_fixture::{book, member_list, members, row_hashes, serial, subject, subscription, Sub};
use serde_json::{json, Value};
use store_harness::{insert, item, op, start_server, table_counts, test_dir, Rig};
use voxvulgi_engine::paths::AppPaths;
use voxvulgi_engine::surreal_trial::SurrealTrial;
use voxvulgi_sourcebook_host::{register_by_hash, CancelFlag, CommandRequest, Effect, ErrorCode, Host, ProfileKind, RegisterFile, RegisterOutcome, SbError, Surface};

const ADOPT: [&str; 5] = ["sourcebook.adopt.preview", "sourcebook.adopt.start", "sourcebook.adopt.batches", "sourcebook.adopt.page", "sourcebook.adopt.days"];

fn cmd(host: &Host, command: &str, input: Value, op: Option<&str>, surface: Surface) -> Result<Value, SbError> {
    host.dispatch(CommandRequest {
        command: command.into(), input, operation_id: op.map(str::to_owned), actor: "operator".into(), actor_verified: true, surface,
        cancel: CancelFlag::new(),
    })
}

/// Polls a run to its end (at most 600 s); answers its run record.
fn wait_run(host: &Host, run_id: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(600);
    loop {
        let status = cmd(host, "sourcebook.run.status", json!({"run_id": run_id}), None, Surface::Window).unwrap();
        if status["state"] != "running" {
            return status;
        }
        assert!(Instant::now() < deadline, "run {run_id} did not end");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn preview(host: &Host, job: &Job) -> Value {
    let started = cmd(host, "sourcebook.adopt.preview", json!({"job_root": job.task_dir.to_string_lossy()}), None, Surface::Window)
        .unwrap_or_else(|e| panic!("preview: {e:?}"));
    let status = wait_run(host, started["run_id"].as_str().unwrap());
    assert_eq!(status["state"], "done", "{status}");
    status
}

fn start_input(status: &Value) -> Value {
    json!({"preview_run_id": status["run_id"], "report_hash": status["report"]["report_hash"], "copy_allowed": false, "include_unlisted": false, "book_subject_id": null})
}

/// Every dotted path exists in `value` (an array step checks its first element).
fn assert_fields(what: &str, value: &Value, paths: &[&str]) {
    for path in paths {
        let mut at = value;
        for part in path.split('.') {
            if let Some(first) = at.as_array().and_then(|a| a.first()) {
                at = first;
            }
            at = at.get(part).unwrap_or_else(|| panic!("{what}: {path} missing in {value}"));
        }
    }
}

const REPORT_FIELDS: [&str; 55] = [
    "report_hash", "listing_digest", "job.label", "job.task_id", "job.format", "job.folder_read", "job.used_child", "same_disk", "data_folder_disk",
    "changed_since_brought_in", "folders.lane", "folders.folder", "folders.files", "folders.pictures", "folders.bytes", "folders.not_pictures",
    "folders.subfolders_not_read", "lists.media_items.rows", "lists.media_items.unreadable_lines", "lists.media_items.sha256", "lists.sub1080",
    "lists.roster", "pictures.total", "pictures.distinct", "pictures.listed_equal", "pictures.listed_other_hash", "pictures.not_listed",
    "pictures.same_picture_twice", "pictures.known", "pictures.removed_before", "pictures.in_store", "pictures.to_register", "pictures.rejects_hidden",
    "pictures.small", "listed_missing.kept", "listed_missing.rejects", "listed_missing.small", "dates.event_date", "dates.event_date_token",
    "dates.label", "dates.event_id", "dates.seed", "dates.file_name", "dates.undated", "bytes.total", "bytes.to_link", "bytes.to_copy", "estimate_ms",
    "library_pictures_without_scrape_id", "samples.listed_other_hash", "samples.not_listed", "samples.listed_missing", "samples.not_pictures",
    "accounts", "elapsed_ms",
];
const RUN_FIELDS: [&str; 17] = [
    "pictures", "registered", "linked", "copied", "known", "removed_skipped", "changed", "failed", "failed_total", "captures_written", "hidden_set",
    "accounts_defined", "book_added", "chunks", "max_hold_ms", "cancelled", "elapsed_ms",
];
const PROGRESS_FIELDS: [&str; 4] = ["progress.phase", "progress.done", "progress.total", "progress.per_item_ms"];

/// A TCP proxy in front of the pinned server that counts `/rpc` requests (the counting port of
/// A18: every store request of the host, the engine's import included, passes through it).
fn counting_proxy(target: u16, count: Arc<AtomicU64>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for client in listener.incoming().flatten() {
            let count = Arc::clone(&count);
            std::thread::spawn(move || {
                let Ok(server) = TcpStream::connect(("127.0.0.1", target)) else { return };
                let (mut back_from, mut back_to) = (server.try_clone().unwrap(), client.try_clone().unwrap());
                let back = std::thread::spawn(move || {
                    let _ = std::io::copy(&mut back_from, &mut back_to);
                    let _ = back_to.shutdown(Shutdown::Write);
                });
                let (mut client, mut server) = (client, server);
                let (needle, mut carry, mut buf) = (b"POST /rpc ", Vec::new(), vec![0u8; 65_536]);
                loop {
                    let n = match client.read(&mut buf) { Ok(0) | Err(_) => break, Ok(n) => n };
                    carry.extend_from_slice(&buf[..n]);
                    count.fetch_add(carry.windows(needle.len()).filter(|w| w == needle).count() as u64, Ordering::SeqCst);
                    carry = carry[carry.len().saturating_sub(needle.len() - 1)..].to_vec();
                    if server.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
                let _ = server.shutdown(Shutdown::Write);
                let _ = back.join();
            });
        }
    });
    port
}

/// A rig whose store reaches the server only through the counting proxy.
fn counted_rig(name: &str) -> (Rig, Arc<AtomicU64>) {
    let root = test_dir(name);
    let Rig { server, root, paths, .. } = Rig::connect(start_server(&root, "memory"), root);
    let endpoint: Value = serde_json::from_slice(&std::fs::read(paths.base_dir.join("surreal_trial_endpoint.json")).unwrap()).unwrap();
    let count = Arc::new(AtomicU64::new(0));
    let proxied = counting_proxy(server.port, Arc::clone(&count));
    let profile = root.join("counted_profile");
    std::fs::create_dir_all(profile.join("config")).unwrap();
    std::fs::write(profile.join("surreal_trial_endpoint.json"), json!({"port": proxied, "token": endpoint["token"], "nonce": endpoint["nonce"]}).to_string()).unwrap();
    let store = Arc::new(SurrealTrial::connect(&profile).expect("SurrealTrial::connect through the proxy"));
    (Rig { server, root, paths: AppPaths::new(profile), store, traces: Arc::default() }, count)
}

fn journal_last(host: &Host) -> u64 {
    host.journal().unwrap().last().map_or(0, |a| a.seq)
}

fn kinds_after(host: &Host, seq: u64) -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    for line in host.journal().unwrap().lines_after(seq, u64::MAX).unwrap() {
        *out.entry(format!("{:?}", line.kind)).or_insert(0) += 1;
    }
    out
}

/// Every file under the data root's `<3 hex>` folders: (relative name, bytes).
fn store_files(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let Ok(entries) = std::fs::read_dir(root) else { return out };
    for dir in entries.flatten().filter(|e| e.file_type().unwrap().is_dir()) {
        let name = dir.file_name().to_string_lossy().into_owned();
        if name.len() == 3 && name.bytes().all(|b| b.is_ascii_hexdigit()) {
            for file in std::fs::read_dir(dir.path()).unwrap().flatten() {
                out.insert(format!("{name}/{}", file.file_name().to_string_lossy()), std::fs::read(file.path()).unwrap());
            }
        }
    }
    out
}

fn fsutil_links(path: &Path) -> usize {
    let out = std::process::Command::new("fsutil").args(["hardlink", "list"]).arg(path).output().expect("fsutil runs");
    assert!(out.status.success(), "fsutil hardlink list {}", path.display());
    String::from_utf8_lossy(&out.stdout).lines().filter(|l| !l.trim().is_empty()).count()
}

#[test]
fn wp0365_registry_serves_both_tables() {
    let names: Vec<&str> = Host::descriptors().iter().map(|d| d.name).collect();
    assert_eq!(names.len(), 71);
    assert_eq!(names[34..39], ADOPT, "voxvulgi_adopt's five commands after voxvulgi_sourcebook's");
    for name in ADOPT {
        assert!(Host::serves(name), "{name}");
        assert_eq!(Host::mutates(name), name == "sourcebook.adopt.start", "{name}");
    }
    // A29: 4 new reads and 1 new write; reads listed without actions, the write only with them.
    for profile in [ProfileKind::Installed, ProfileKind::InstalledProof, ProfileKind::Headless] {
        let listed = Host::descriptors_for(profile, true);
        let adopt: Vec<_> = listed.iter().filter(|d| d.name.starts_with("sourcebook.adopt.")).collect();
        assert_eq!(adopt.iter().filter(|d| d.effect == Effect::Read).count(), 4, "{profile:?}");
        assert_eq!(adopt.iter().filter(|d| d.effect == Effect::Write).count(), 1, "{profile:?}");
        let reads = Host::descriptors_for(profile, false);
        assert_eq!(reads.iter().filter(|d| d.name.starts_with("sourcebook.adopt.")).count(), 4, "{profile:?}");
    }
    let installed = Host::descriptors_for(ProfileKind::Installed, true);
    let count = |effect| installed.iter().filter(|d| d.effect == effect).count();
    assert_eq!((count(Effect::Read), count(Effect::Write)), (35, 35));
}

/// A32: the schema step defines the bring-in tables after the subject DEFINEs and before the journal
/// open and the repair; each statement additive, none CONCURRENTLY.
#[test]
fn wp0365_schema_step_order() {
    let source = include_str!("../src/schema.rs").lines().collect::<Vec<_>>().join(" ");
    let step = &source[source.find("pub fn schema_step_with_report(").unwrap()..];
    let at = |marker: &str| step.find(marker).unwrap_or_else(|| panic!("{marker} missing"));
    let (subjects, adopt) = (at("store.define(SUBJECT_SCHEMA)"), at("store.define(voxvulgi_adopt::ADOPT_SCHEMA)"));
    assert!(subjects < adopt && adopt < at("open_journal(") && adopt < at("run_repair("), "subjects, adopt, then journal and repair");
    assert!(step.contains("adopt_index_ms"), "timed as adopt_index_ms");
    for statement in voxvulgi_adopt::ADOPT_SCHEMA {
        assert!(voxvulgi_kernel::schema::is_additive(statement) && !statement.to_ascii_uppercase().contains("CONCURRENTLY"), "{statement}");
    }
}

#[test]
fn wp0365_bring_in_end_to_end_rerun_adds_zero() {
    let _serial = serial();
    let (rig, requests) = counted_rig("wp0365_bring_in");
    let (host, schema) = rig.host();
    host.start_upkeep(); // normal mode: the queue runs (not Safe Mode)
    // A32: the schema step timed the bring-in tables after the subject DEFINEs.
    assert!(rig.traced("sourcebook_schema").iter().any(|row| row.get("adopt_index_ms").is_some()));
    assert!(schema.repair.finished);
    // A library picture without a hash: the report counts it (library_pictures_without_scrape_id).
    let (_, row) = store_harness::picture(&rig, "plain-picture-0001", 1_700_000_000_000, &adopt_fixture::jpeg(9_999));
    insert(&rig, "library_item", &[row]);
    // Archiver rows (A16): a subscription with members; their row hashes never change.
    let sub = Sub::new("youtube", "https://www.youtube.com/@ODD_YOUTH/shorts", "archiver fixture");
    subscription(rig.port(), &sub);
    members(rig.port(), &sub, &member_list("a", 5, |i| format!("clip {i}"), |_| None, &[0, 1, 2, 3, 4]));
    let not_library = |hashes: BTreeMap<String, String>| hashes.into_iter().filter(|(t, _)| t != "library_item").collect::<BTreeMap<_, _>>();
    let archiver_before = row_hashes(rig.port());
    let old_library = rig.sql("SELECT * FROM library_item ORDER BY id;", json!({}));
    let job = build(&rig.root.join("jobs"), 0);
    let data_root = rig.paths.base_dir.join("sourcebook_data");
    let (expected, rejects) = job.expected();
    assert_eq!((expected.len(), rejects.len()), (17, 4));
    let job_listing = listing(&job);

    // Preview: writes nothing (A05 store part); the report carries every interface field.
    let (tables, last, files) = (table_counts(&rig), journal_last(&host), store_files(&data_root));
    let before = requests.load(Ordering::SeqCst);
    let first = preview(&host, &job);
    let preview_requests = requests.load(Ordering::SeqCst) - before;
    assert_eq!((table_counts(&rig), journal_last(&host), store_files(&data_root)), (tables, last, files), "the preview writes nothing");
    assert_eq!(row_hashes(rig.port()), archiver_before, "the preview changes no archiver or library row");
    let report = &first["report"];
    assert_fields("preview report", report, &REPORT_FIELDS);
    assert_fields("preview run", &first, &PROGRESS_FIELDS);
    assert_eq!(report["pictures"]["to_register"], 17, "{report}");
    assert_eq!(report["pictures"]["rejects_hidden"], 4, "{report}");
    assert_eq!(report["pictures"]["not_listed"], 1, "{report}");
    assert_eq!(report["pictures"]["listed_other_hash"], 1, "{report}");
    assert_eq!(report["same_disk"], true);
    assert_eq!(report["library_pictures_without_scrape_id"], 1, "{report}");
    assert_eq!(report["lists"]["media_items"]["unreadable_lines"], 1);
    assert_eq!(report["accounts"].as_array().unwrap().len(), 3);
    let missing = &report["listed_missing"];
    assert_eq!(missing["kept"].as_u64().unwrap() + missing["rejects"].as_u64().unwrap() + missing["small"].as_u64().unwrap(), 2, "{missing}");
    let kept_folder = report["folders"].as_array().unwrap().iter().find(|f| f["lane"] == "kept").unwrap();
    assert_eq!((kept_folder["pictures"].as_u64(), kept_folder["not_pictures"].as_u64(), kept_folder["subfolders_not_read"].as_u64()), (Some(12), Some(3), Some(2)));
    assert_eq!(preview(&host, &job)["report"]["report_hash"], report["report_hash"], "report_hash is stable on an unchanged folder");

    // Bring in (from the window): the start answer, then the run report's every field.
    let run_op = op();
    let started = cmd(&host, "sourcebook.adopt.start", start_input(&first), Some(&run_op), Surface::Window).unwrap_or_else(|e| panic!("start: {e:?}"));
    assert_fields("start answer", &started, &["run_id", "batch_id"]);
    assert_eq!(started["run_id"], json!(run_op));
    let before = requests.load(Ordering::SeqCst);
    let done = wait_run(&host, &run_op);
    let run_requests = requests.load(Ordering::SeqCst) - before;
    assert_eq!(done["state"], "done", "{done}");
    let run = &done["report"];
    assert_fields("start report", run, &RUN_FIELDS);
    assert_fields("start run", &done, &PROGRESS_FIELDS);
    assert_eq!((run["pictures"].as_u64(), run["registered"].as_u64(), run["linked"].as_u64(), run["copied"].as_u64()), (Some(17), Some(17), Some(17), Some(0)), "{run}");
    assert_eq!((run["captures_written"].as_u64(), run["hidden_set"].as_u64(), run["accounts_defined"].as_u64(), run["failed_total"].as_u64()), (Some(17), Some(4), Some(3), Some(0)), "{run}");
    // A18: chunk saves hold the gate under 250 ms; at most 15 store requests per picture.
    let holds: Vec<u64> = rig.traced("sourcebook_save").iter().filter(|r| r["command"] == "sourcebook.adopt.start").map(|r| r["hold_ms"].as_u64().unwrap()).collect();
    assert!(!holds.is_empty() && holds.iter().all(|h| *h < 250), "{holds:?}");
    assert!(run["max_hold_ms"].as_u64().unwrap() < 250);
    let per_picture = run_requests as f64 / 17.0;
    println!("WP0365 REQUESTS preview {preview_requests} run {run_requests} per picture {per_picture:.2} holds {holds:?}");
    assert!(per_picture <= 15.0, "{run_requests} store requests for 17 pictures");

    // Independent reads (A08): store files, bytes, hard links, library rows, sb_item, captures.
    let stored = store_files(&data_root);
    let task_dir = &job.task_dir;
    let job_bytes: BTreeMap<String, (PathBuf, Vec<u8>)> = [("intake/accepted", &job.kept), ("intake/accepted/operator_rejects", &job.rejects),
        ("intake/supplemental_sub1080_unique_images", &job.small)].iter()
        .flat_map(|(dir, names)| names.iter().map(move |(name, hash)| (hash.clone(), task_dir.join(dir).join(name))))
        .map(|(hash, path)| (hash, (path.clone(), std::fs::read(&path).unwrap()))).collect();
    let names: BTreeSet<String> = stored.keys().cloned().collect();
    let wanted: BTreeSet<String> = expected.iter().map(|h| format!("{}/{h}.jpg", &h[..3])).collect();
    assert_eq!(names, wanted, "only <3 hex>/<scrape id>.<type>, no .part, nothing unlisted");
    for hash in &expected {
        assert_eq!(stored[&format!("{}/{hash}.jpg", &hash[..3])], job_bytes[hash].1, "{hash}");
    }
    let sample = expected.iter().next().unwrap();
    assert_eq!(fsutil_links(&data_root.join(&sample[..3]).join(format!("{sample}.jpg"))), 2, "job name and store name");
    let hashes: Vec<&String> = expected.iter().collect();
    let library = rig.sql("SELECT VALUE [title, media_path] FROM library_item WHERE title IN $h;", json!({"h": hashes}));
    let library: Vec<(String, String)> = serde_json::from_value(library[0].clone()).unwrap();
    assert_eq!(library.len(), 17);
    for (title, path) in &library {
        assert!(Path::new(path).ends_with(Path::new(&title[..3]).join(format!("{title}.jpg"))), "{title} at {path}");
    }
    let hashed = rig.sql("SELECT VALUE hash FROM sb_item WHERE hash IN $h;", json!({"h": hashes}));
    assert_eq!(hashed[0].as_array().unwrap().len(), 17);
    // D2 (VV-0365-TD-050): each brought-in item's sb_item.hash is its scrape id (its library title),
    // written by the run's per-chunk hash saves, none through a per-picture `sourcebook.item.hash` save.
    let pairs = |sql: &str| -> BTreeSet<(String, String)> {
        let rows: Vec<(String, String)> = serde_json::from_value(rig.sql(sql, json!({"h": hashes}))[0].clone()).unwrap();
        rows.into_iter().map(|(id, h)| (id.to_ascii_lowercase(), h)).collect()
    };
    assert_eq!(pairs("SELECT VALUE [<string>item_id, hash] FROM sb_item WHERE hash IN $h;"),
        pairs("SELECT VALUE [<string>vv_id, title] FROM library_item WHERE title IN $h;"), "sb_item.hash = scrape id per item");
    assert!(rig.traced("sourcebook_save").iter().all(|r| r["command"] != "sourcebook.item.hash"), "no per-picture hash save");
    assert_eq!(run["hashes_written"], 17, "{run}");
    let captures = rig.sql("SELECT scrape_id, lanes, lane, claim_day, claim_day_basis, claims_json, type::of(claims_json) AS t, type::of(item_id) AS it, <string>item_id AS item FROM sb_capture;", json!({}));
    let captures = captures[0].as_array().unwrap();
    assert_eq!(captures.len(), 17);
    let both = &job.kept["both_lanes.jpg"];
    let both_row = captures.iter().find(|c| c["scrape_id"] == json!(both)).unwrap();
    assert_eq!((both_row["lanes"].clone(), both_row["lane"].clone()), (json!(["kept", "rejects"]), json!("rejects")));
    let first_kept = job.kept.iter().find(|(n, _)| n.contains(".b0001.i0000000")).unwrap().1;
    let k0 = captures.iter().find(|c| c["scrape_id"] == json!(first_kept)).unwrap();
    assert_eq!((k0["claim_day"].as_u64(), k0["claim_day_basis"].as_str()), (Some(20_260_404), Some("event_date")), "{k0}");
    let claims: Vec<Value> = serde_json::from_str(k0["claims_json"].as_str().unwrap()).unwrap();
    assert_eq!(claims.len(), 2, "the two rows naming one hash");
    assert!(captures.iter().all(|c| c["t"] == "string" && c["item"].as_str().is_some_and(|i| !i.is_empty())), "claims stay text");
    let hidden = rig.sql("SELECT VALUE hash FROM sb_item WHERE hidden_everywhere = true;", json!({}));
    let hidden: BTreeSet<String> = serde_json::from_value(hidden[0].clone()).unwrap();
    assert_eq!(hidden, rejects, "rejects arrive hidden");
    let sources = rig.sql("SELECT VALUE [service, profile_link, via, state, type::of(profile_link)] FROM sb_source ORDER BY profile_link;", json!({}));
    let sources: Vec<Vec<String>> = serde_json::from_value(sources[0].clone()).unwrap();
    assert_eq!(sources.len(), 3, "{sources:?}");
    assert!(sources.iter().all(|s| s[0] == "x" && s[1].starts_with("x:@") && s[2] == "old_job" && s[3] == "out_of_reach" && s[4] == "string"), "{sources:?}");
    let links = rig.sql("SELECT count() FROM sb_source_link GROUP ALL;", json!({}));
    assert_eq!(links[0][0]["count"].as_u64().unwrap_or(0), 0, "linked to no subject");
    // A16: archiver rows unchanged; library rows other than the 17 the import wrote unchanged.
    assert_eq!(not_library(row_hashes(rig.port())), not_library(archiver_before.clone()));
    assert_eq!(rig.sql("SELECT * FROM library_item WHERE title NOT IN $h ORDER BY id;", json!({"h": hashes})), old_library);
    // A09: nothing written, renamed or created under the job.
    assert_eq!(listing(&job), job_listing, "the job's listing (name, size, modified, created) is unchanged");

    // Reads: batches, days, page and item.get answer every interface field (A26, A28).
    let batches = cmd(&host, "sourcebook.adopt.batches", json!({}), None, Surface::Bridge).unwrap();
    assert_fields("batches", &batches, &["batches.batch_id", "batches.label", "batches.format", "batches.state", "batches.run_id", "batches.counts.kept",
        "batches.counts.rejects_hidden", "batches.counts.small", "batches.counts.known_before", "batches.counts.total", "batches.failed", "batches.planned",
        "batches.accounts.handle", "batches.accounts.kind", "batches.started_at_ms", "batches.finished_at_ms"]);
    let batch = &batches["batches"][0];
    assert_eq!((batch["batch_id"].clone(), batch["state"].as_str(), batch["counts"]["total"].as_u64()), (started["batch_id"].clone(), Some("done"), Some(17)), "{batch}");
    assert_eq!(batch["label"], TASK);
    let batch_id = batch["batch_id"].as_str().unwrap();
    let days = cmd(&host, "sourcebook.adopt.days", json!({"batch_id": batch_id, "lane": "visible"}), None, Surface::Bridge).unwrap();
    assert_fields("days", &days, &["days.day", "days.count", "undated", "total", "elapsed_ms"]);
    let page = cmd(&host, "sourcebook.adopt.page", json!({"batch_id": batch_id, "lane": "visible", "day": null, "cursor": null, "limit": 400}), None, Surface::Bridge).unwrap();
    assert_fields("page", &page, &["rows.item_id", "rows.scrape_id", "rows.claim_day", "rows.claim_day_basis", "rows.lane", "rows.hidden", "next_cursor", "plan", "elapsed_ms"]);
    assert_eq!(page["rows"].as_array().unwrap().len(), 13, "visible: kept and small not hidden");
    let rejected = cmd(&host, "sourcebook.adopt.page", json!({"batch_id": batch_id, "lane": "rejects", "day": null, "cursor": null, "limit": 400}), None, Surface::Bridge).unwrap();
    assert!(rejected["rows"].as_array().unwrap().iter().all(|r| r["hidden"] == true) && rejected["rows"].as_array().unwrap().len() == 4);
    let item_id = page["rows"][0]["item_id"].as_str().unwrap();
    let got = cmd(&host, "sourcebook.item.get", json!({"item_id": item_id}), None, Surface::Bridge).unwrap();
    assert_fields("item.get", &got, &["item_id", "note", "hidden_everywhere", "item_rev", "links", "books", "sources", "brought_in.batch_id", "brought_in.label",
        "brought_in.lane", "brought_in.lanes", "brought_in.claim_day", "brought_in.claim_day_basis", "brought_in.claims_dropped", "brought_in.claims"]);
    // Trace rows carry counts only: no names, paths or URLs.
    let adopt_rows = rig.traced("sourcebook_adopt");
    assert!(!adopt_rows.is_empty());
    for row in &adopt_rows {
        let text = row.to_string();
        assert!(!text.contains(TASK) && !text.contains(":\\\\") && !text.contains("http") && !text.contains(".jpg"), "{text}");
    }

    // Journal: the first bring-in's lines; verify equal; a restart voids nothing (A20 host part).
    let verify = cmd(&host, "sourcebook.journal.verify", json!({}), None, Surface::Window).unwrap();
    assert_eq!(verify["equal"], true, "{verify}");
    let kinds = kinds_after(&host, last);
    assert_eq!((kinds.get("CaptureDef"), kinds.get("ItemHidden"), kinds.get("SourceDef")), (Some(&17), Some(&4), Some(&3)), "{kinds:?}");
    // D2: the 17 item.hash lines came in hash saves of their own of at most 50 lines, each before
    // the capture save of its chunk.
    let lines = host.journal().unwrap().lines_after(last, u64::MAX).unwrap();
    let mut per_save: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    for line in &lines {
        let entry = per_save.entry(line.save_id.clone()).or_insert((0, 0));
        if line.kind == voxvulgi_kernel::EntryKind::ItemHash { entry.0 += 1 } else { entry.1 += 1 }
    }
    let hash_saves: Vec<&(u64, u64)> = per_save.values().filter(|(h, _)| *h > 0).collect();
    assert!(!hash_saves.is_empty() && hash_saves.iter().all(|(h, other)| *h <= 50 && *other == 0), "{per_save:?}");
    assert_eq!(hash_saves.iter().map(|(h, _)| h).sum::<u64>(), 17);
    let first_hash = lines.iter().position(|l| l.kind == voxvulgi_kernel::EntryKind::ItemHash).unwrap();
    let first_capture = lines.iter().position(|l| l.kind == voxvulgi_kernel::EntryKind::CaptureDef).unwrap();
    assert!(first_hash < first_capture, "the chunk's hashes are saved before its captures");
    drop(host);
    let (host, restarted) = rig.host();
    host.start_upkeep();
    assert!(restarted.repair.finished, "{restarted:?}");
    assert_eq!((restarted.repair.voided, restarted.repair.repaired), (0, 0), "restart after a bring-in voids nothing");
    assert_eq!(cmd(&host, "sourcebook.journal.verify", json!({}), None, Surface::Window).unwrap()["equal"], true);

    // Rerun (A10): every picture known, to_register 0; the start adds 0 items, files and captures
    // and exactly two batch.def lines.
    let (items, last, files) = (store_harness::count(&rig, "library_item"), journal_last(&host), store_files(&data_root));
    let second = preview(&host, &job);
    assert_eq!(second["report"]["pictures"]["to_register"], 0, "{}", second["report"]);
    assert_eq!(second["report"]["pictures"]["known"], 17, "{}", second["report"]);
    let rerun_op = op();
    cmd(&host, "sourcebook.adopt.start", start_input(&second), Some(&rerun_op), Surface::Window).unwrap();
    assert_eq!(wait_run(&host, &rerun_op)["state"], "done");
    assert_eq!(store_harness::count(&rig, "library_item"), items);
    assert_eq!(store_files(&data_root), files);
    assert_eq!(store_harness::count(&rig, "sb_capture"), 17);
    assert_eq!(kinds_after(&host, last), BTreeMap::from([("BatchDef".to_owned(), 2)]));
    assert_eq!(listing(&job), job_listing);
    assert_eq!(not_library(row_hashes(rig.port())), not_library(archiver_before));
    assert_eq!(store_harness::count(&rig, "sb_source"), 3, "a rerun defines no new source");
}

#[test]
fn wp0365_start_refusals_write_nothing() {
    let _serial = serial();
    // An installed-kind profile: the bridge may preview and read, never start (A07).
    let rig = Rig::memory("wp0365_refusals_installed");
    let (host, _) = Host::schema_step_with_report(Arc::clone(&rig.store), &rig.paths, ProfileKind::Installed, rig.trace_sink(),
        voxvulgi_sourcebook_host::REPAIR_BUDGET).unwrap();
    host.start_upkeep();
    let job = build(&rig.root.join("jobs"), 100);
    let status = preview(&host, &job);
    let (tables, last) = (table_counts(&rig), journal_last(&host));
    let refused = cmd(&host, "sourcebook.adopt.start", start_input(&status), Some(&op()), Surface::Bridge).unwrap_err();
    assert_eq!(refused.code, ErrorCode::NotPermitted, "{refused:?}");
    assert_eq!(refused.message, "The operator starts a bring-in from the window.");
    for read in ["sourcebook.adopt.batches"] {
        assert!(cmd(&host, read, json!({}), None, Surface::Bridge).is_ok(), "{read}");
    }
    assert_eq!((table_counts(&rig), journal_last(&host)), (tables.clone(), last));

    // A headless profile in Safe Mode (the queue does not run): preview works, start refused.
    let rig = Rig::memory("wp0365_refusals_safe");
    let (host, _) = rig.host();
    let job = build(&rig.root.join("jobs"), 200);
    let status = preview(&host, &job);
    let (tables, last) = (table_counts(&rig), journal_last(&host));
    let refused = cmd(&host, "sourcebook.adopt.start", start_input(&status), Some(&op()), Surface::Bridge).unwrap_err();
    assert!(refused.message.contains("normal mode"), "{refused:?}");
    host.start_upkeep();
    // A wrong report hash, an unknown preview, a folder changed since the check: refused.
    let mut wrong = start_input(&status);
    wrong["report_hash"] = json!("0".repeat(64));
    assert!(cmd(&host, "sourcebook.adopt.start", wrong, Some(&op()), Surface::Bridge).is_err());
    let mut unknown = start_input(&status);
    unknown["preview_run_id"] = json!(op());
    assert!(cmd(&host, "sourcebook.adopt.start", unknown, Some(&op()), Surface::Bridge).is_err());
    std::fs::write(job.task_dir.join("intake").join("accepted").join("added_after_check.jpg"), adopt_fixture::jpeg(299)).unwrap();
    let changed = cmd(&host, "sourcebook.adopt.start", start_input(&status), Some(&op()), Surface::Bridge).unwrap_err();
    assert_eq!(changed.message, "The folder changed since the check; check again.");
    // A start without an operation id is refused before anything runs.
    assert_eq!(cmd(&host, "sourcebook.adopt.start", start_input(&status), None, Surface::Window).unwrap_err().code, ErrorCode::InvalidInput);
    assert_eq!((table_counts(&rig), journal_last(&host)), (tables, last), "each refusal writes nothing");
    assert!(store_files(&rig.paths.base_dir.join("sourcebook_data")).is_empty());
}

/// Restarts the host: the repair voids and repairs nothing and Check now stays equal.
fn restart(rig: &Rig, host: Arc<Host>, after: &str) -> Arc<Host> {
    assert_eq!(cmd(&host, "sourcebook.journal.verify", json!({}), None, Surface::Window).unwrap()["equal"], true, "before the restart after {after}");
    drop(host);
    let (host, report) = rig.host();
    host.start_upkeep();
    assert!(report.repair.finished, "{after}: {report:?}");
    assert_eq!((report.repair.voided, report.repair.repaired), (0, 0), "{after}: {report:?}");
    assert_eq!(cmd(&host, "sourcebook.journal.verify", json!({}), None, Surface::Window).unwrap()["equal"], true, "after the restart after {after}");
    host
}

/// The book box (A19 host part) and a restart after each new line kind: book.member adds of kept and
/// small pictures not hidden (rejects never), then an Undo of Hide everywhere on a reject leaves its
/// capture; every restart voids 0 lines (the startup repair reads back every field it journals).
#[test]
fn wp0365_book_box_undo_and_restarts() {
    let _serial = serial();
    let rig = Rig::memory("wp0365_book_box");
    let (host, _) = rig.host();
    host.start_upkeep();
    let job = build(&rig.root.join("jobs"), 300);
    let (expected, rejects) = job.expected();
    let summer = subject(&host, "person", &[("Summer", true)]);
    let status = preview(&host, &job);
    let host = restart(&rig, host, "a preview");
    let mut input = start_input(&status);
    input["book_subject_id"] = json!(summer);
    let run_op = op();
    cmd(&host, "sourcebook.adopt.start", input, Some(&run_op), Surface::Window).unwrap_or_else(|e| panic!("start: {e:?}"));
    let done = wait_run(&host, &run_op);
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(done["report"]["book_added"], 13, "{done}");
    let by_hash: BTreeMap<String, String> = serde_json::from_value::<Vec<(String, String)>>(rig.sql(
        "SELECT VALUE [title, <string>vv_id] FROM library_item WHERE title IN $h;", json!({"h": expected.iter().collect::<Vec<_>>()}))[0].clone()).unwrap()
        .into_iter().collect();
    let in_book: BTreeSet<String> = book(rig.port(), &summer).into_iter().map(|id| id.to_ascii_lowercase()).collect();
    let want: BTreeSet<String> = expected.iter().filter(|h| !rejects.contains(*h)).map(|h| by_hash[h].to_ascii_lowercase()).collect();
    assert_eq!(in_book, want, "kept and small not hidden are in the book; rejects never");
    let host = restart(&rig, host, "a bring-in with the book box");
    // WP-0362 D4 (A25): the batch answers the bring-in's book subject (after a restart).
    let batches = cmd(&host, "sourcebook.adopt.batches", json!({}), None, Surface::Window).unwrap();
    assert_eq!(batches["batches"][0]["book_subject_id"].as_str().map(str::to_ascii_lowercase), Some(summer.to_ascii_lowercase()), "{batches}");
    // Undo of Hide everywhere on one reject: shown again, its capture stays.
    let reject_item = &by_hash[rejects.iter().next().unwrap()];
    let captures = store_harness::count(&rig, "sb_capture");
    cmd(&host, "sourcebook.item.hidden.set", json!({"item_ids": [reject_item], "hidden": false}), Some(&op()), Surface::Window).unwrap();
    assert_eq!(store_harness::count(&rig, "sb_capture"), captures);
    let host = restart(&rig, host, "an Undo of Hide everywhere on a reject");
    let got = cmd(&host, "sourcebook.item.get", json!({"item_id": reject_item}), None, Surface::Window).unwrap();
    assert_eq!((got["hidden_everywhere"].as_bool(), got["brought_in"][0]["lane"].as_str()), (Some(false), Some("rejects")), "{got}");
}

/// Shutdown during a bring-in (A12 host part, VV-DBRUNTIME-005): the run is cancelled first and ends
/// (its trace row) before the shutdown row; what it saved is consistent (a restart voids 0 lines) and
/// the batch then reads Stopped.
#[test]
fn wp0365_shutdown_stops_the_run_first() {
    let _serial = serial();
    let rig = Rig::memory("wp0365_shutdown");
    let (host, _) = rig.host();
    host.start_upkeep();
    let job = build(&rig.root.join("jobs"), 400);
    for i in 0..80 {
        std::fs::write(job.task_dir.join("intake").join("accepted").join(format!("extra_{i:03}.jpg")), adopt_fixture::jpeg(500 + i)).unwrap();
    }
    let status = cmd(&host, "sourcebook.adopt.preview", json!({"job_root": job.task_dir.to_string_lossy(), "include_unlisted": true}), None, Surface::Window).unwrap();
    let status = wait_run(&host, status["run_id"].as_str().unwrap());
    let mut input = start_input(&status);
    input["include_unlisted"] = json!(true);
    let run_op = op();
    cmd(&host, "sourcebook.adopt.start", input, Some(&run_op), Surface::Window).unwrap_or_else(|e| panic!("start: {e:?}"));
    std::thread::sleep(Duration::from_millis(1_500));
    host.shutdown(Duration::from_secs(30));
    let traces = rig.traces.lock().unwrap().clone();
    let run_end = traces.iter().position(|(e, d)| e == "sourcebook_run" && d["run_id"] == json!(run_op)).expect("the run's end row");
    let shut = traces.iter().position(|(e, _)| e == "sourcebook_shutdown").expect("the shutdown row");
    assert!(run_end < shut, "the run ends before the shutdown row");
    assert_eq!(traces[run_end].1["state"], "cancelled", "{:?}", traces[run_end].1);
    drop(host);
    let (host, report) = rig.host();
    assert!(report.repair.finished && report.repair.voided == 0 && report.repair.repaired == 0, "{report:?}");
    assert_eq!(cmd(&host, "sourcebook.journal.verify", json!({}), None, Surface::Window).unwrap()["equal"], true);
    let batches = cmd(&host, "sourcebook.adopt.batches", json!({}), None, Surface::Window).unwrap();
    assert_eq!(batches["batches"][0]["state"], "stopped", "{batches}");
    assert!(batches["batches"][0]["counts"]["total"].as_u64().unwrap() < 98, "{batches}");
}

/// D1 (A08): a picture the operator removed earlier is not brought back. One J1 picture was in the
/// library (registered by hash), its library row was deleted on this test's own in-memory server and
/// the existing removal check marked it removed; the preview counts it removed_before and leaves it
/// out of to_register; the bring-in counts removed_skipped and writes no store file, capture or
/// library item for it.
#[test]
fn wp0365_removed_picture_not_brought_back() {
    let _serial = serial();
    let rig = Rig::memory("wp0365_removed");
    let (host, _) = rig.host();
    host.start_upkeep();
    let job = build(&rig.root.join("jobs"), 600);
    let (name, hash) = job.kept.iter().find(|(n, _)| n.contains(".b0001.i0000005")).map(|(n, h)| (n.clone(), h.clone())).unwrap();
    let earlier = rig.paths.base_dir.join("media").join("earlier_copy.jpg");
    std::fs::create_dir_all(earlier.parent().unwrap()).unwrap();
    std::fs::write(&earlier, std::fs::read(job.task_dir.join("intake").join("accepted").join(&name)).unwrap()).unwrap();
    let size = std::fs::metadata(&earlier).unwrap().len();
    let outcome = register_by_hash(&host, &rig.store, &rig.paths, &[RegisterFile { path: earlier, sha256: hash.clone(), size }]).remove(0);
    let RegisterOutcome::Registered { item_id } = outcome else { panic!("{outcome:?}") };
    rig.write("DELETE type::record('library_item', $id) RETURN NONE; DELETE type::record('library_item', <string>$id) RETURN NONE;", json!({"id": item_id}));
    let check = cmd(&host, "sourcebook.removed.check", json!({}), Some(&op()), Surface::Window).unwrap();
    let check = wait_run(&host, check["run_id"].as_str().unwrap());
    assert_eq!((check["state"].as_str(), check["report"]["marked_removed"].as_u64()), (Some("done"), Some(1)), "{check}");
    let status = preview(&host, &job);
    assert_eq!((status["report"]["pictures"]["removed_before"].as_u64(), status["report"]["pictures"]["to_register"].as_u64()), (Some(1), Some(16)), "{}", status["report"]);
    let items_before = store_harness::count(&rig, "library_item");
    let run_op = op();
    cmd(&host, "sourcebook.adopt.start", start_input(&status), Some(&run_op), Surface::Window).unwrap_or_else(|e| panic!("start: {e:?}"));
    let done = wait_run(&host, &run_op);
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!((done["report"]["removed_skipped"].as_u64(), done["report"]["registered"].as_u64(), done["report"]["captures_written"].as_u64()), (Some(1), Some(16), Some(16)), "{done}");
    let data_root = rig.paths.base_dir.join("sourcebook_data");
    let stored = store_files(&data_root);
    assert!(stored.keys().all(|n| !n.contains(&hash)), "no store file or .part for the removed picture");
    assert_eq!(stored.len(), 16);
    assert_eq!(rig.sql("SELECT count() FROM sb_capture WHERE scrape_id = $h GROUP ALL;", json!({"h": hash}))[0][0]["count"].as_u64().unwrap_or(0), 0, "no capture");
    assert_eq!(store_harness::count(&rig, "library_item"), items_before + 16, "no library item for it");
    let paths: Vec<Option<String>> = serde_json::from_value(rig.sql("SELECT VALUE media_path FROM library_item;", json!({}))[0].clone()).unwrap();
    assert!(paths.iter().flatten().all(|p| !p.contains(&hash)), "no library item for the removed picture");
}

/// `n` captures of one batch inserted the way the planners store them, with their library items;
/// every `hidden_every`-th item hidden, every `removed_every`-th removed.
fn seed_captures(rig: &Rig, batch: &str, n: usize, day_of: impl Fn(usize) -> u32, hidden_every: usize, removed_every: usize) -> Vec<String> {
    let ids: Vec<String> = (0..n).map(|i| format!("{:08x}-0000-4000-8000-{:012x}", i, i)).collect();
    let library: Vec<Value> = ids.iter().enumerate().map(|(i, id)| item(id, 1_700_000_000_000 + i as i64, &format!("D_store/{i}.jpg"), false)).collect();
    insert(rig, "library_item", &library);
    let rows: Vec<Value> = ids.iter().enumerate().map(|(i, id)| {
        let scrape = format!("{:064x}", i + 1);
        let lane = if i % 7 == 6 { "small" } else { "kept" };
        json!({"id": format!("{:064x}", i + 10_000_000), "capture_id": format!("{:064x}", i + 10_000_000), "batch_id": batch, "scrape_id": scrape,
            "item_id": id, "lanes": [lane], "lane": lane, "type": "jpg", "size": 1000, "how": "link", "claims_json": "[]", "claims_dropped": 0,
            "claim_day": day_of(i), "claim_day_basis": if day_of(i) == 0 { Value::Null } else { json!("seed") }, "listed": true,
            "ledger_hash_differs": false, "rev": 1, "field_save": {"capture": "s"}})
    }).collect();
    insert(rig, "sb_capture", &rows);
    let flags: Vec<Value> = ids.iter().enumerate().filter(|(i, _)| i % hidden_every == 0 || i % removed_every == 0)
        .map(|(i, id)| json!({"id": id, "item_id": id, "hidden_everywhere": i % hidden_every == 0, "removed": i % removed_every == 0, "rev": 1}))
        .collect();
    insert(rig, "sb_item", &flags);
    ids
}

#[test]
fn wp0365_shelf_index_scans_paging_and_budgets() {
    let _serial = serial();
    let rig = Rig::memory("wp0365_shelf");
    let (host, _) = rig.host();
    let batch = "b".repeat(64);
    // 6,000 captures: 1,050 on one claimed day, the rest over 300 days and undated.
    let day_of = |i: usize| if i < 1_050 { 20_260_404 } else if i % 11 == 0 { 0 } else { 20_250_101 + (i % 300) as u32 };
    let ids = seed_captures(&rig, &batch, 6_000, day_of, 13, 17);
    // EXPLAIN on the pinned server: every shelf statement is an index scan without Sort (A17).
    let mut explains = Vec::new();
    for (name, statement, mut params) in voxvulgi_adopt::plan_statements() {
        if params.get("b").is_some() {
            params["b"] = json!(batch);
        }
        let explain = rig.sql(&format!("{} EXPLAIN;", statement.trim_end_matches(';')), params);
        let text = explain[0].to_string();
        explains.push(json!({"plan": name, "explain": explain[0]}));
        assert!(text.contains("IndexScan") || text.contains("Index"), "{name}: {text}");
        assert!(!text.contains("\"Sort\"") && !text.contains("TableScan") && !text.contains("Iterate Table"), "{name}: {text}");
    }
    // 1,050 pictures of one day: keyset paging returns each once, in (claim_day, item_id) desc order.
    let excluded = |i: usize| i % 17 == 0 || i % 13 == 0;
    let mut walked = Vec::new();
    let mut cursor = Value::Null;
    loop {
        let page = cmd(&host, "sourcebook.adopt.page", json!({"batch_id": batch, "lane": "visible", "day": 20_260_404, "cursor": cursor, "limit": 200}), None, Surface::Bridge).unwrap();
        walked.extend(page["rows"].as_array().unwrap().iter().map(|r| r["item_id"].as_str().unwrap().to_owned()));
        if page["next_cursor"].is_null() {
            break;
        }
        cursor = page["next_cursor"].clone();
    }
    let mut want: Vec<String> = (0..1_050).filter(|i| !excluded(*i)).map(|i| ids[i].clone()).collect();
    want.sort_by(|a, b| b.cmp(a));
    assert_eq!(walked, want, "each picture of the day once, item_id descending, hidden and removed left out");
    // Budgets at 6,000 captures (A17): a 200-row page within 150 ms, days within 300 ms (medians).
    let median = |mut v: Vec<u64>| { v.sort_unstable(); v[v.len() / 2] };
    let mut pages = Vec::new();
    let mut days = Vec::new();
    for _ in 0..11 {
        let started = Instant::now();
        let page = cmd(&host, "sourcebook.adopt.page", json!({"batch_id": batch, "lane": "visible", "day": null, "cursor": null, "limit": 200}), None, Surface::Bridge).unwrap();
        pages.push(started.elapsed().as_millis() as u64);
        assert_eq!(page["rows"].as_array().unwrap().len(), 200);
        let started = Instant::now();
        let answer = cmd(&host, "sourcebook.adopt.days", json!({"batch_id": batch, "lane": "visible"}), None, Surface::Bridge).unwrap();
        days.push(started.elapsed().as_millis() as u64);
        assert!(answer["total"].as_u64().unwrap() > 5_000);
    }
    let (page_ms, days_ms) = (median(pages), median(days));
    let result = json!({"wp": "WP-0365", "test": "wp0365_shelf_index_scans_paging_and_budgets", "captures": 6_000, "same_day": 1_050,
        "page_200_median_ms": page_ms, "days_median_ms": days_ms, "explain": explains});
    println!("WP0365 SHELF RESULT {}", serde_json::to_string_pretty(&result).unwrap());
    if let Some(out) = std::env::var_os("WP0365_SHELF_OUT") {
        std::fs::write(out, serde_json::to_string_pretty(&result).unwrap()).unwrap();
    }
    assert!(page_ms <= 150 && days_ms <= 300, "page {page_ms} ms, days {days_ms} ms");
}
