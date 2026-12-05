//! WP-0365 MT-02 (A07 in pure form, A08 in fake form, A10, A11, A13, A15): approval binding, the
//! bring-in of a J1-shaped job through a fake host and store, rerun adds nothing but the batch's two
//! lines, crash points, cancel within a picture, copy refusal and the free-space floor.

mod support;

use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use support::*;
use voxvulgi_adopt::commands::{approve_start, batches_answer, brought_in_answer, days_answer, page_answer, prepare_preview, preview_run, start_run, StartGate};
use voxvulgi_adopt::fs::RealFs;
use voxvulgi_adopt::rows::{batch_id_of, capture_id};
use voxvulgi_adopt::run::{AdoptHost, RunCtx};
use voxvulgi_kernel::{CancelFlag, EntryKind, ErrorCode, SbError};

fn uuid(prefix: u32) -> String {
    static N: AtomicU64 = AtomicU64::new(1);
    format!("{prefix:08x}-2222-4222-8222-{:012x}", N.fetch_add(1, Ordering::SeqCst))
}

fn gate(host: &FakeHost) -> StartGate {
    StartGate { now_ms: host.now_ms(), safe_mode: false, installed: false, from_window: false, actor: "codex.mt02".into(), actor_verified: false }
}

/// A preview of `task`: (run id, report).
fn check(host: &FakeHost, task: &Path) -> (String, Value) {
    let run_id = uuid(1);
    let prepared = prepare_preview(host, &RealFs, &json!({"job_root": task.to_string_lossy()})).unwrap();
    let ctx = RunCtx { run_id: run_id.clone(), cancel: CancelFlag::new(), progress: &|_| {} };
    let (report, _) = preview_run(host, &RealFs, prepared, &ctx).unwrap();
    (run_id, report)
}

fn start_input(run_id: &str, report: &Value, copy: bool) -> Value {
    json!({"preview_run_id": run_id, "report_hash": report["report_hash"], "copy_allowed": copy, "include_unlisted": false, "book_subject_id": null})
}

/// Approve and run a start: the run's (report, error).
fn bring_in(host: &FakeHost, run_id: &str, report: &Value, copy: bool, cancel: CancelFlag) -> (Value, Option<SbError>) {
    let op = uuid(2);
    let approved = approve_start(host, &RealFs, &start_input(run_id, report, copy), &op, &gate(host)).unwrap();
    assert_eq!(approved.run_id, op);
    let ctx = RunCtx { run_id: op, cancel, progress: &|_| {} };
    match start_run(host, &RealFs, approved, &ctx) {
        Ok((report, counts)) => {
            assert!(counts["pictures"].as_u64().is_some());
            (report, None)
        }
        Err((error, report)) => (report, Some(error)),
    }
}

fn library_count(host: &FakeHost) -> usize {
    host.port.table("library_item").len()
}

/// Every store name is `<3 hex>/<scrape id>.<type>`, its folder the scrape id's first 3 characters.
fn assert_store_names(host: &FakeHost) {
    for name in host.store_names() {
        let (folder, file) = name.split_once('/').unwrap();
        let (id, ext) = file.split_once('.').unwrap();
        assert!(voxvulgi_adopt::is_hex64(id) && &id[..3] == folder && ["jpg", "png"].contains(&ext), "{name}");
    }
}

#[test]
fn wp0365_bring_in_j1_then_rerun_adds_only_two_batch_lines() {
    let job = j1("bring", "task_test_bring_0001");
    let host = FakeHost::new(&job.root);
    let (run_id, report) = check(&host, &job.task);
    assert_eq!(report["pictures"]["to_register"], json!(13));
    let (result, error) = bring_in(&host, &run_id, &report, false, CancelFlag::new());
    assert!(error.is_none(), "{error:?}");
    let batch_id = batch_id_of("task_test_bring_0001");
    assert_eq!(result["batch_id"], json!(batch_id));
    for (field, want) in [("pictures", 13), ("registered", 13), ("linked", 13), ("copied", 0), ("known", 0), ("removed_skipped", 0), ("changed", 0), ("failed_total", 0), ("captures_written", 13), ("hashes_written", 13), ("hidden_set", 3), ("accounts_defined", 3)] {
        assert_eq!(result[field], json!(want), "{field}");
    }
    assert_eq!(result["cancelled"], json!(false));
    // the store: one hard-linked file per picture, bytes equal to the job's file
    assert_store_names(&host);
    assert_eq!(host.store_names().len(), 13);
    for (name, bytes) in &job.bytes {
        if name == "unlisted.jpg" {
            continue;
        }
        let id = sha(bytes);
        let ext = if name.ends_with(".png") { "png" } else { "jpg" };
        assert_eq!(&fs::read(host.data_root.join(&id[..3]).join(format!("{id}.{ext}"))).unwrap(), bytes, "{name}");
    }
    // the library: one item per picture, title = scrape id, path = the store path; sb_item.hash
    let library = host.port.table("library_item");
    assert_eq!(library.len(), 13);
    for row in library.values() {
        let path = Path::new(row["media_path"].as_str().unwrap());
        assert!(path.starts_with(&host.data_root));
        assert_eq!(row["title"].as_str().unwrap(), path.file_stem().unwrap().to_string_lossy());
    }
    let captures = host.port.table("sb_capture");
    assert_eq!(captures.len(), 13);
    let capture_of = |name: &str| captures[&capture_id(&batch_id, &sha(&job.bytes[name]))].clone();
    let twice = capture_of("k08.jpg");
    assert_eq!((twice["lanes"].clone(), twice["lane"].clone()), (json!(["kept", "rejects"]), json!("rejects")));
    assert_eq!(host.port.table("sb_item")[twice["item_id"].as_str().unwrap()]["hidden_everywhere"], json!(true), "rejects arrive hidden");
    assert_eq!(host.port.table("sb_item")[capture_of("k01.jpg")["item_id"].as_str().unwrap()]["hidden_everywhere"], json!(false));
    assert_eq!((capture_of("k05.jpg")["claim_day"].clone(), capture_of("k05.jpg")["claim_day_basis"].clone()), (json!(20_260_404), json!("seed")));
    let k02_claims: Value = serde_json::from_str(capture_of("k02.jpg")["claims_json"].as_str().unwrap()).unwrap();
    assert_eq!(k02_claims.as_array().unwrap().len(), 2, "the hash two rows name: one capture, two claim rows");
    assert_eq!((capture_of("k07.jpg")["ledger_hash_differs"].clone(), capture_of("k07.jpg")["listed"].clone()), (json!(true), json!(true)));
    assert_eq!(capture_of("s02.png")["type"], json!("png"));
    assert_eq!(capture_of("k01.jpg")["how"], json!("link"));
    assert!(capture_of("k01.jpg")["claims_json"].as_str().unwrap().starts_with('['));
    assert!(!captures.contains_key(&capture_id(&batch_id, &sha(&job.bytes["unlisted.jpg"]))), "files no list names stay out");
    // the roster: three sources out of reach
    let sources = host.port.table("sb_source");
    let links: BTreeSet<&str> = sources.values().map(|s| s["profile_link"].as_str().unwrap()).collect();
    assert_eq!(links, ["x:@2004-02-29", "x:@odd_youth_fan", "x:@summer_fansite"].into_iter().collect());
    for s in sources.values() {
        assert_eq!((s["service"].clone(), s["via"].clone(), s["state"].clone()), (json!("x"), json!("old_job"), json!("out_of_reach")));
    }
    assert!(sources.values().any(|s| s["label"] == json!("2004_02_29")), "no label the store could read as a date");
    // the journal: one line per change of the decided kinds
    assert_eq!(host.assert_hash_before_capture(0), 13, "every capture after its item's hash");
    for (kind, n) in [(EntryKind::BatchDef, 2), (EntryKind::CaptureDef, 13), (EntryKind::ItemHidden, 3), (EntryKind::SourceDef, 3), (EntryKind::ItemHash, 13)] {
        assert_eq!(host.lines_of(kind), n, "{kind:?}");
    }
    assert_eq!(host.line_count(), 34);
    let batch = &host.port.table("sb_adopt_batch")[&batch_id];
    assert_eq!((batch["state"].clone(), batch["runs"].clone(), batch["label"].clone(), batch["planned"].clone()), (json!("done"), json!(1), json!("task_test_bring_0001"), json!(13)));
    assert_eq!(batch["format"], json!("scrape job lists v1"));
    let requests = host.port.reads.load(Ordering::SeqCst) + host.port.commits.load(Ordering::SeqCst);
    assert!(requests <= 15 * 13, "{requests} store requests for 13 pictures (preview and bring-in)");

    // the answers
    let batches = batches_answer(&host.port, &json!({})).unwrap();
    let b = &batches["batches"][0];
    assert_eq!((b["state"].clone(), b["run_id"].clone()), (json!("done"), Value::Null));
    assert_eq!(b["counts"], json!({"kept": 7, "rejects_hidden": 3, "small": 3, "known_before": 0, "total": 13}));
    assert_eq!((b["planned"].clone(), b["failed"].clone(), b["accounts"].as_array().unwrap().len()), (json!(13), json!(0), 3));
    assert_eq!(b["root_display"], json!(job.task.to_string_lossy()), "the job folder as shown, for Check again");
    assert_eq!(b["label"], json!("task_test_bring_0001"));
    let days = days_answer(&host.port, &json!({"batch_id": batch_id, "lane": "visible"})).unwrap();
    let listed: Vec<(u64, u64)> = days["days"].as_array().unwrap().iter().map(|d| (d["day"].as_u64().unwrap(), d["count"].as_u64().unwrap())).collect();
    assert_eq!(listed, vec![(20_260_404, 2), (20_260_102, 1), (20_250_923, 1), (20_250_426, 1), (20_240_229, 1), (20_240_115, 1), (20_040_229, 1)]);
    assert_eq!((days["undated"].clone(), days["total"].clone()), (json!(2), json!(10)));
    let mut cursor = Value::Null;
    let mut seen: Vec<(u64, String)> = Vec::new();
    loop {
        let page = page_answer(&host.port, &json!({"batch_id": batch_id, "lane": "visible", "day": null, "cursor": cursor, "limit": 3})).unwrap();
        for row in page["rows"].as_array().unwrap() {
            assert_eq!(row["hidden"], json!(false));
            seen.push((row["claim_day"].as_u64().unwrap(), row["item_id"].as_str().unwrap().to_owned()));
        }
        cursor = page["next_cursor"].clone();
        if cursor.is_null() {
            break;
        }
    }
    let mut sorted = seen.clone();
    sorted.sort_by(|a, b| b.cmp(a));
    assert_eq!(seen, sorted, "newest claimed day first, ties by item id, no repeat or skip");
    assert_eq!(seen.len(), 10);
    let rejects = page_answer(&host.port, &json!({"batch_id": batch_id, "lane": "rejects", "limit": 400})).unwrap();
    assert_eq!(rejects["rows"].as_array().unwrap().len(), 3);
    assert!(rejects["rows"].as_array().unwrap().iter().all(|r| r["hidden"] == json!(true)));
    let one_day = page_answer(&host.port, &json!({"batch_id": batch_id, "lane": "kept", "day": 20_260_404, "limit": 400})).unwrap();
    assert_eq!(one_day["rows"].as_array().unwrap().len(), 2);
    let brought = brought_in_answer(&host.port, &json!({"item_id": capture_of("k02.jpg")["item_id"]})).unwrap();
    assert_eq!(brought[0]["label"], json!("task_test_bring_0001"));
    assert_eq!((brought[0]["claim_day"].clone(), brought[0]["claim_day_basis"].clone(), brought[0]["claims"].as_array().unwrap().len()), (json!(20_250_426), json!("event_date_token"), 2));
    assert_eq!(brought_in_answer(&host.port, &json!({"item_id": "00000000-0000-4000-8000-999999999999"})).unwrap(), json!([]));

    // rerun: every picture known; the start adds no item, no store file, no capture and exactly two
    // batch lines (its start and its end)
    let (lines, items, names, registers) = (host.line_count(), library_count(&host), host.store_names(), host.registers.load(Ordering::SeqCst));
    let (run_id, again) = check(&host, &job.task);
    assert_eq!((again["pictures"]["known"].clone(), again["pictures"]["to_register"].clone()), (json!(13), json!(0)));
    let (result, error) = bring_in(&host, &run_id, &again, false, CancelFlag::new());
    assert!(error.is_none(), "{error:?}");
    assert_eq!((result["known"].clone(), result["registered"].clone(), result["captures_written"].clone(), result["hidden_set"].clone(), result["accounts_defined"].clone()), (json!(13), json!(0), json!(0), json!(0), json!(0)));
    assert_eq!(library_count(&host), items);
    assert_eq!(host.store_names(), names);
    assert_eq!(host.registers.load(Ordering::SeqCst), registers, "a known picture is not registered again");
    assert_eq!(host.line_count(), lines + 2);
    let journal = host.journal.lock().unwrap();
    assert!(journal[lines..].iter().all(|e| e.kind == EntryKind::BatchDef));
    drop(journal);
    assert_eq!(host.port.table("sb_adopt_batch")[&batch_id]["runs"], json!(2));
    assert_eq!(host.port.table("sb_capture")[&capture_id(&batch_id, &sha(&job.bytes["k01.jpg"]))]["how"], json!("link"), "a capture keeps how it first came in");
    // a batch row that says running with no live run here reads Stopped
    let mut row = host.port.table("sb_adopt_batch")[&batch_id].clone();
    row["state"] = json!("running");
    host.port.put("sb_adopt_batch", &batch_id, row);
    let b = batches_answer(&host.port, &json!({})).unwrap();
    assert_eq!((b["batches"][0]["state"].clone(), b["batches"][0]["run_id"].clone()), (json!("stopped"), Value::Null));
}

/// Applied `item.hash` lines of one item in the fake journal of applied saves.
fn hash_saves_of(host: &FakeHost) -> usize {
    host.applied_kinds(0).iter().map(|kinds| kinds.iter().filter(|k| **k == EntryKind::ItemHash).count()).sum()
}

#[test]
fn wp0365_crash_points_rerun_to_the_same_set() {
    // 1: after the .part link; 2: after the final link; 3: after registering, before the hash save;
    // 4: the hash save fails; 5: the hash save done, the capture save fails
    for point in 1..=5 {
        let task_name = format!("task_test_crash{point}_0001");
        let job = j1(&format!("crash{point}"), &task_name);
        let host = FakeHost::new(&job.root);
        let k01 = sha(&job.bytes["k01.jpg"]);
        let folder = host.data_root.join(&k01[..3]);
        fs::create_dir_all(&folder).unwrap();
        let source = job.task.join(KEPT).join("k01.jpg");
        match point {
            1 => fs::hard_link(&source, folder.join(format!("{k01}.part"))).unwrap(),
            2 => fs::hard_link(&source, folder.join(format!("{k01}.jpg"))).unwrap(),
            3 => {
                fs::hard_link(&source, folder.join(format!("{k01}.jpg"))).unwrap();
                let size = job.bytes["k01.jpg"].len() as u64;
                host.register(&voxvulgi_adopt::run::RegisterAdopt { path: folder.join(format!("{k01}.jpg")), scrape_id: k01.clone(), size }).unwrap();
            }
            4 => {
                host.fail_saves.lock().unwrap().insert(1);
            }
            _ => {
                host.fail_saves.lock().unwrap().insert(2);
            }
        }
        let (run_id, report) = check(&host, &job.task);
        let (result, error) = bring_in(&host, &run_id, &report, false, CancelFlag::new());
        if point >= 4 {
            assert!(error.is_some(), "the failed save stops the run");
            assert!(host.port.table("sb_capture").is_empty(), "nothing of the failed save was committed");
            let failed_kind = if point == 4 { EntryKind::ItemHash } else { EntryKind::CaptureDef };
            assert!(host.lines_of(failed_kind) > 0, "its lines were appended (the startup repair voids them)");
            let hashed = host.port.table("sb_item").values().filter(|r| r["hash"].is_string()).count();
            assert_eq!(hashed, if point == 4 { 0 } else { 13 });
            let (run_id, again) = check(&host, &job.task);
            // 4: registered without a hash, found again by path (Linked); 5: hashed, so known
            assert_eq!(again["pictures"]["to_register"], json!(if point == 4 { 13 } else { 0 }));
            let (rerun, error) = bring_in(&host, &run_id, &again, false, CancelFlag::new());
            assert!(error.is_none(), "{error:?}");
            assert_eq!((rerun["registered"].clone(), rerun["known"].clone()), if point == 4 { (json!(13), json!(0)) } else { (json!(0), json!(13)) });
        } else {
            assert!(error.is_none(), "point {point}: {error:?}");
        }
        assert_eq!(host.port.table("sb_capture").len(), 13, "point {point}");
        assert_eq!(library_count(&host), 13, "point {point}: no duplicate library item");
        assert_eq!(host.store_names().len(), 13, "point {point}: no stray .part");
        assert_store_names(&host);
        if point == 2 {
            assert_eq!((result["linked"].clone(), result["registered"].clone()), (json!(12), json!(13)));
        }
        if point == 3 {
            // registered before the crash, no hash: the rerun finds it by its store path (Linked),
            // hashes it once and captures it once
            assert_eq!((result["known"].clone(), result["registered"].clone()), (json!(0), json!(13)));
            let batch_id = batch_id_of(&task_name);
            assert_eq!(host.port.table("sb_capture")[&capture_id(&batch_id, &k01)]["how"], json!("link"));
        }
        assert_eq!(hash_saves_of(&host), 13, "point {point}: every picture hashed once in applied saves");
        assert_eq!(host.assert_hash_before_capture(0), 13, "point {point}: no capture before its item's hash");
        let hashed: BTreeSet<String> = host.port.table("sb_item").values().filter_map(|r| r["hash"].as_str().map(str::to_owned)).collect();
        assert_eq!(hashed.len(), 13, "point {point}");
    }
}

#[test]
fn wp0365_cancel_within_a_picture_saves_the_held_chunk() {
    let job = j1("cancel_run", "task_test_cancelrun_0001");
    let host = FakeHost::new(&job.root);
    let (run_id, report) = check(&host, &job.task);
    let cancel = CancelFlag::new();
    let flag = cancel.clone();
    *host.on_register.lock().unwrap() = Some(Box::new(move || flag.cancel()));
    let (result, error) = bring_in(&host, &run_id, &report, false, cancel);
    assert!(error.is_none(), "a cancel is not an error: {error:?}");
    assert_eq!((result["cancelled"].clone(), result["registered"].clone(), result["captures_written"].clone()), (json!(true), json!(1), json!(1)));
    assert_eq!(host.registers.load(Ordering::SeqCst), 1, "the run stopped after the current picture");
    assert_eq!(host.port.table("sb_capture").len(), 1, "the held chunk was saved");
    let batch_id = batch_id_of("task_test_cancelrun_0001");
    let b = batches_answer(&host.port, &json!({})).unwrap();
    let mine = b["batches"].as_array().unwrap().iter().find(|x| x["batch_id"] == json!(batch_id)).unwrap().clone();
    assert_eq!((mine["state"].clone(), mine["counts"]["total"].clone()), (json!("stopped"), json!(1)));
    assert_eq!(host.lines_of(EntryKind::BatchDef), 2);
}

#[test]
fn wp0365_copy_refusal_and_free_space_floor() {
    let job = j1("copy", "task_test_copy_0001");
    let mut host = FakeHost::new(&job.root);
    host.same_volume = false;
    let (run_id, report) = check(&host, &job.task);
    assert_eq!(report["same_disk"], json!(false));
    assert!(report["bytes"]["to_copy"].as_u64().unwrap() > 0 && report["bytes"]["to_link"] == json!(0));
    // without the tick: refused before any write
    let error = approve_start(&host, &RealFs, &start_input(&run_id, &report, false), &uuid(3), &gate(&host)).unwrap_err();
    assert!(error.message.contains("not on one disk"), "{}", error.message);
    assert_eq!((host.line_count(), host.port.commits.load(Ordering::SeqCst)), (0, 0));
    // free space unknown: refused with a sentence, nothing written
    *host.free.lock().unwrap() = None;
    let (_, error) = bring_in(&host, &run_id, &report, true, CancelFlag::new());
    assert!(error.unwrap().message.contains("cannot be read"));
    assert_eq!((host.line_count(), host.store_names().len()), (0, 0));
    // under 25 GB would be left: the run stops before the first copy
    *host.free.lock().unwrap() = Some(25_000_000_000 + 100);
    let (result, error) = bring_in(&host, &run_id, &report, true, CancelFlag::new());
    assert!(error.unwrap().message.contains("less than 25 GB"));
    assert_eq!((result["registered"].clone(), host.store_names().len()), (json!(0), 0));
    assert_eq!(host.port.table("sb_capture").len(), 0);
    // enough room: brought in
    *host.free.lock().unwrap() = Some(u64::MAX / 2);
    let (run_id, report) = check(&host, &job.task);
    let (result, error) = bring_in(&host, &run_id, &report, true, CancelFlag::new());
    assert!(error.is_none(), "{error:?}");
    assert_eq!(result["registered"], json!(13));
    assert_store_names(&host);
}

#[test]
fn wp0365_approval_binding_refusals_write_nothing() {
    let job = j1("approve", "task_test_approve_0001");
    let host = FakeHost::new(&job.root);
    let (run_id, report) = check(&host, &job.task);
    let input = start_input(&run_id, &report, false);
    let refused = |input: &Value, gate: &StartGate, code: ErrorCode, words: &str| {
        let error = approve_start(&host, &RealFs, input, &uuid(4), gate).unwrap_err();
        assert_eq!(error.code, code, "{}", error.message);
        assert!(error.message.contains(words), "{}", error.message);
        assert!(error.message.ends_with('.'));
    };
    let base = gate(&host);
    refused(&input, &StartGate { installed: true, from_window: false, ..base.clone() }, ErrorCode::NotPermitted, "The operator starts a bring-in from the window.");
    refused(&input, &StartGate { safe_mode: true, ..base.clone() }, ErrorCode::NotReady, "Bringing in needs normal mode; preview works in Safe Mode.");
    refused(&start_input("33333333-3333-4333-8333-333333333333", &report, false), &base, ErrorCode::InvalidInput, "no longer kept");
    let mut wrong = input.clone();
    wrong["report_hash"] = json!("0".repeat(64));
    refused(&wrong, &base, ErrorCode::InvalidInput, "report changed");
    refused(&input, &StartGate { now_ms: base.now_ms + 3_600_001, ..base.clone() }, ErrorCode::InvalidInput, "older than 60 minutes");
    let mut book = input.clone();
    book["book_subject_id"] = json!("7a4f2c1e-9b3d-4e5f-8a6b-0c1d2e3f4a5b");
    refused(&book, &base, ErrorCode::InvalidInput, "subject was deleted or merged");
    assert_eq!(approve_start(&host, &RealFs, &input, "not-a-uuid", &base).unwrap_err().code, ErrorCode::InvalidInput);
    // the window on the installed profile is accepted, and 60 minutes exactly still is
    assert!(approve_start(&host, &RealFs, &input, &uuid(4), &StartGate { installed: true, from_window: true, now_ms: base.now_ms + 3_600_000, ..base.clone() }).is_ok());
    // a file added to a folder: the folder changed
    fs::write(job.task.join(SMALL).join("late.jpg"), jpeg(777)).unwrap();
    refused(&input, &base, ErrorCode::InvalidInput, "The folder changed since the check; check again.");
    assert_eq!((host.line_count(), host.port.commits.load(Ordering::SeqCst)), (0, 0), "every refusal writes nothing");
}

#[test]
fn wp0365_item_hash_once_per_chunk_and_store_requests() {
    let job = jn("chunks", "task_test_chunks_0001", 118);
    let host = FakeHost::new(&job.root);
    let (run_id, report) = check(&host, &job.task);
    assert_eq!(report["pictures"]["to_register"], json!(120));
    let before = host.port.reads.load(Ordering::SeqCst) + host.port.commits.load(Ordering::SeqCst);
    let (result, error) = bring_in(&host, &run_id, &report, false, CancelFlag::new());
    assert!(error.is_none(), "{error:?}");
    let requests = host.port.reads.load(Ordering::SeqCst) + host.port.commits.load(Ordering::SeqCst) - before;
    assert!(requests as f64 / 120.0 <= 15.0, "{requests} store requests for 120 pictures");
    assert_eq!((result["hashes_written"].clone(), result["captures_written"].clone(), result["chunks"].clone()), (json!(120), json!(120), json!(3)));
    assert_eq!(host.assert_hash_before_capture(0), 120, "every capture after its item's hash");
    let applied = host.applied_kinds(0);
    let hash_saves: Vec<usize> = applied.iter().enumerate().filter(|(_, k)| k.contains(&EntryKind::ItemHash)).map(|(i, _)| i).collect();
    assert_eq!(hash_saves.len(), 3, "one hash save per chunk, never one per picture");
    for i in &hash_saves {
        let kinds = &applied[*i];
        assert!(kinds.iter().all(|k| *k == EntryKind::ItemHash), "a hash save holds only item.hash lines");
        assert!(kinds.len() <= 50);
        assert!(applied[*i + 1].contains(&EntryKind::CaptureDef), "the chunk's capture save follows its hash save");
        assert!(!applied[*i + 1].contains(&EntryKind::ItemHash), "never merged into the capture save");
    }
    assert_eq!(hash_saves.iter().map(|i| applied[*i].len()).collect::<Vec<_>>(), vec![50, 50, 20]);
    assert_eq!(host.lines_of(EntryKind::ItemHash), 120);
    assert_eq!(host.lines_of(EntryKind::ItemHidden), 2, "the two rejects hidden in their capture save");
}

#[test]
fn wp0365_cancel_mid_chunk_hashes_and_captures_the_held_pictures() {
    let job = j1("cancel_hash", "task_test_cancelhash_0001");
    let host = FakeHost::new(&job.root);
    let (run_id, report) = check(&host, &job.task);
    let cancel = CancelFlag::new();
    let flag = cancel.clone();
    let calls = std::sync::Arc::new(AtomicU64::new(0));
    let seen = calls.clone();
    *host.on_register.lock().unwrap() = Some(Box::new(move || if seen.fetch_add(1, Ordering::SeqCst) + 1 == 3 { flag.cancel() }));
    let (result, error) = bring_in(&host, &run_id, &report, false, cancel);
    assert!(error.is_none(), "{error:?}");
    assert_eq!((result["cancelled"].clone(), result["registered"].clone(), result["hashes_written"].clone(), result["captures_written"].clone()), (json!(true), json!(3), json!(3), json!(3)));
    assert_eq!(host.assert_hash_before_capture(0), 3, "every capture after its item's hash");
    let applied = host.applied_kinds(0);
    let first_hash = applied.iter().position(|k| k.contains(&EntryKind::ItemHash)).unwrap();
    assert_eq!(applied[first_hash], vec![EntryKind::ItemHash; 3], "the held pairs in one hash save");
    assert!(applied[first_hash + 1].contains(&EntryKind::CaptureDef));
    assert_eq!(host.port.table("sb_capture").len(), 3);
    assert_eq!(host.port.table("sb_item").values().filter(|r| r["hash"].is_string()).count(), 3);
}

#[test]
fn wp0365_removed_picture_is_not_brought_back() {
    let job = j1("removed", "task_test_removed_0001");
    let host = FakeHost::new(&job.root);
    let k01 = sha(&job.bytes["k01.jpg"]);
    // the removal check folded k01's item removed: its sb_item row says removed, its library row is gone
    host.port.put("sb_item", "00000000-0000-4000-8000-0000000000aa", json!({"item_id": "00000000-0000-4000-8000-0000000000aa", "hash": k01, "removed": true, "hidden_everywhere": false, "rev": 2}));
    let (run_id, report) = check(&host, &job.task);
    assert_eq!((report["pictures"]["removed_before"].clone(), report["pictures"]["to_register"].clone()), (json!(1), json!(12)));
    let plan = voxvulgi_adopt::preview::kept_plan(&run_id).unwrap();
    assert!(plan.pictures.iter().any(|p| p.hash == k01 && p.removed && p.known_item.is_none()));
    let (result, error) = bring_in(&host, &run_id, &report, false, CancelFlag::new());
    assert!(error.is_none(), "{error:?}");
    assert_eq!((result["removed_skipped"].clone(), result["registered"].clone(), result["captures_written"].clone()), (json!(1), json!(12), json!(12)));
    assert_eq!(host.registers.load(Ordering::SeqCst), 12, "no register call for the removed picture");
    assert!(!host.data_root.join(&k01[..3]).join(format!("{k01}.jpg")).exists(), "no store file for it");
    assert!(!host.store_names().iter().any(|n| n.contains(&k01)));
    let batch_id = batch_id_of("task_test_removed_0001");
    assert!(!host.port.table("sb_capture").contains_key(&capture_id(&batch_id, &k01)), "no capture for it");
    assert_eq!(host.port.table("sb_item")["00000000-0000-4000-8000-0000000000aa"]["removed"], json!(true), "its row is left as it was");
}

#[test]
fn wp0365_failed_hash_save_is_retried_before_any_capture() {
    // the first chunk's hash save fails (a transient BUSY): the run stops, and its closing save
    // retries the held pairs' hashes first, then saves that chunk's captures
    let job = jn("hash_retry", "task_test_hashretry_0001", 118);
    let host = FakeHost::new(&job.root);
    host.fail_saves.lock().unwrap().insert(1);
    let (run_id, report) = check(&host, &job.task);
    let from = host.applied_count();
    let (result, error) = bring_in(&host, &run_id, &report, false, CancelFlag::new());
    assert!(error.is_some(), "the failed save stops the run");
    assert_eq!((result["hashes_written"].clone(), result["captures_written"].clone()), (json!(50), json!(50)));
    assert_eq!(host.assert_hash_before_capture(from), 50, "every capture after its item's hash, within the run");
    let kinds = host.applied_kinds(from);
    assert!(kinds[0].iter().all(|k| *k == EntryKind::ItemHash) && kinds[0].len() == 50, "the retried hash save first");
    assert!(kinds[1].contains(&EntryKind::CaptureDef));
    assert_eq!(host.port.table("sb_item").values().filter(|r| r["hash"].is_string()).count(), 50);
    let batch_id = batch_id_of("task_test_hashretry_0001");
    assert_eq!(host.port.table("sb_adopt_batch")[&batch_id]["state"], json!("stopped"));
    // when the retry fails too, no capture save runs at all
    let job = jn("hash_retry_twice", "task_test_hashretry_0002", 118);
    let host = FakeHost::new(&job.root);
    host.fail_saves.lock().unwrap().extend([1, 2]);
    let (run_id, report) = check(&host, &job.task);
    let (result, error) = bring_in(&host, &run_id, &report, false, CancelFlag::new());
    assert!(error.is_some());
    assert_eq!((result["hashes_written"].clone(), result["captures_written"].clone()), (json!(0), json!(0)));
    assert!(host.applied_kinds(0).iter().all(|kinds| !kinds.contains(&EntryKind::CaptureDef)), "no capture without its hash");
    assert!(host.port.table("sb_capture").is_empty());
    // the rerun finds the registered pictures by path, hashes them, then captures them
    let (run_id, again) = check(&host, &job.task);
    let from = host.applied_count();
    let (rerun, error) = bring_in(&host, &run_id, &again, false, CancelFlag::new());
    assert!(error.is_none(), "{error:?}");
    assert_eq!(rerun["captures_written"], json!(120));
    assert_eq!(host.assert_hash_before_capture(from), 120);
}
