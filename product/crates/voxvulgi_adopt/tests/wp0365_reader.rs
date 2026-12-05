//! WP-0365 MT-02 (A05, A06, A14): the job reader, the preview report on a J1-shaped job, claims and
//! the claimed day. The preview writes nothing and opens only the file table's files.

mod support;

use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use support::*;
use voxvulgi_adopt::claims::{canonical_json, claim_day, claims_json};
use voxvulgi_adopt::commands::{prepare_preview, preview_run};
use voxvulgi_adopt::fs::{allowed_open, RealFs};
use voxvulgi_adopt::job::{resolve_job, Lane};
use voxvulgi_adopt::lists::{read_list, LedgerName, ListRow};
use voxvulgi_adopt::preview::kept_plan;
use voxvulgi_adopt::run::{Progress, RunCtx};
use voxvulgi_kernel::CancelFlag;

fn preview(host: &FakeHost, fs: &dyn voxvulgi_adopt::fs::JobFs, job_root: &Path, run_id: &str) -> Value {
    let prepared = prepare_preview(host, fs, &json!({"job_root": job_root.to_string_lossy()})).unwrap();
    let seen = std::sync::Mutex::new(Vec::<Progress>::new());
    let record = |p: &Progress| seen.lock().unwrap().push(p.clone());
    let ctx = RunCtx { run_id: run_id.into(), cancel: CancelFlag::new(), progress: &record };
    let (report, counts) = preview_run(host, fs, prepared, &ctx).unwrap();
    assert!(counts["pictures"].as_u64().is_some());
    let seen = seen.lock().unwrap();
    assert!(seen.iter().any(|p| p.phase == "hashing" && p.total > 0), "progress is reported");
    report
}

/// (name, size, last write) of every file under `dir`, recursively, and every folder's name (a
/// folder's own times are left out: NTFS refreshes a folder entry's times lazily in its parent's
/// listing, so they are no evidence of a write; last access is left out as in A09).
fn listing(dir: &Path) -> BTreeSet<(String, u64, std::time::SystemTime)> {
    let mut out = BTreeSet::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).unwrap().flatten() {
            let path = e.path();
            let meta = fs::metadata(&path).unwrap();
            if meta.is_dir() {
                out.insert((path.to_string_lossy().into_owned(), 0, std::time::UNIX_EPOCH));
                stack.push(path);
            } else {
                out.insert((path.to_string_lossy().into_owned(), meta.len(), meta.modified().unwrap()));
            }
        }
    }
    out
}

#[test]
fn wp0365_preview_report_on_j1_and_writes_nothing() {
    let job = j1("report", "task_test_report_0001");
    let host = FakeHost::new(&job.root);
    let fs = RecordingFs::default();
    let job_before = listing(&job.root);
    let data_before = listing(&host.data_root);
    let report = preview(&host, &fs, &job.task, "11111111-1111-4111-8111-000000000001");
    // nothing written: no store request that writes, no journal line, no file anywhere
    assert_eq!(host.port.commits.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(host.line_count(), 0);
    assert_eq!(listing(&job.root), job_before, "nothing under the job changed");
    assert_eq!(listing(&host.data_root), data_before, "nothing in the store");

    let folder = |lane: &str| report["folders"].as_array().unwrap().iter().find(|f| f["lane"] == json!(lane)).unwrap().clone();
    assert_eq!(folder("kept"), json!({"lane": "kept", "folder": "intake/accepted", "files": 13, "pictures": 9, "bytes": (1..=8).chain([300]).map(|i| jpeg(i).len() as u64).sum::<u64>(), "not_pictures": 4, "subfolders_not_read": 2}));
    assert_eq!(folder("rejects")["pictures"], json!(3));
    assert_eq!((folder("rejects")["not_pictures"].clone(), folder("rejects")["subfolders_not_read"].clone()), (json!(1), json!(0)));
    assert_eq!((folder("small")["pictures"].clone(), folder("small")["subfolders_not_read"].clone()), (json!(3), json!(2)));
    assert_eq!(report["pictures"], json!({
        "total": 15, "distinct": 14, "listed_equal": 12, "listed_other_hash": 1, "not_listed": 1, "same_picture_twice": 1, "known": 0, "removed_before": 0,
        "in_store": 0, "to_register": 13, "rejects_hidden": 3, "small": 3,
    }));
    assert_eq!(report["listed_missing"], json!({"kept": 1, "rejects": 1, "small": 0}));
    assert_eq!(report["dates"], json!({"event_date": 3, "event_date_token": 1, "label": 1, "event_id": 1, "seed": 1, "file_name": 1, "undated": 5}));
    assert_eq!(report["lists"]["media_items"]["rows"], json!(14));
    assert_eq!(report["lists"]["media_items"]["unreadable_lines"], json!(1));
    assert_eq!(report["lists"]["sub1080"]["rows"], json!(3));
    assert_eq!(report["lists"]["roster"], json!({"accounts": 3}));
    assert_eq!(report["samples"]["listed_other_hash"], json!([{"name": "k07.jpg", "line": 8, "list": "media_items", "lane": "kept"}]));
    assert_eq!(report["samples"]["not_listed"], json!([{"name": "unlisted.jpg", "line": null, "list": null, "lane": "kept"}]));
    assert_eq!(report["samples"]["listed_missing"], json!([
        {"name": "missing1.jpg", "line": 14, "list": "media_items", "lane": "kept"}, {"name": "missing2.jpg", "line": 15, "list": "media_items", "lane": "rejects"},
    ]));
    let not_pictures: BTreeSet<(String, String)> = report["samples"]["not_pictures"].as_array().unwrap().iter()
        .map(|v| (v["name"].as_str().unwrap().to_owned(), v["lane"].as_str().unwrap().to_owned())).collect();
    let want: BTreeSet<(String, String)> = [("zero.jpg", "kept"), ("fake.jpg", "kept"), (".gitkeep", "kept"), ("cookie_jar.jpg", "kept"), (".gitkeep", "rejects"), (".gitkeep", "small")]
        .iter().map(|(n, l)| (n.to_string(), l.to_string())).collect();
    assert_eq!(not_pictures, want);
    assert_eq!(report["to_register_by_lane"], json!({"kept": 7, "rejects": 3, "small": 3}));
    assert_eq!(report["accounts"], json!([{"handle": "Summer_Fansite", "kind": "fansite"}, {"handle": "odd_youth_fan", "kind": "fansite"}, {"handle": "2004-02-29", "kind": "fan-site"}]));
    assert_eq!(report["same_disk"], json!(true));
    let picture_bytes: u64 = job.bytes.iter().filter(|(n, _)| *n != "r01.jpg").map(|(_, b)| b.len() as u64).sum();
    assert_eq!(report["bytes"]["to_link"].as_u64().unwrap() + jpeg(300).len() as u64, picture_bytes, "to link: every new listed picture once");
    assert_eq!(report["bytes"]["to_copy"], json!(0));
    assert_eq!(report["estimate_ms"], json!(13 * 1_200));
    assert_eq!(report["job"]["label"], json!("task_test_report_0001"));
    assert_eq!(report["job"]["format"], json!("scrape job lists v1"));
    assert_eq!(report["job"]["used_child"], json!(false));
    assert!(report["data_folder_disk"].is_string());
    assert_eq!(report["changed_since_brought_in"], json!(0));
    for field in ["report_hash", "listing_digest"] {
        assert_eq!(report[field].as_str().unwrap().len(), 64, "{field}");
    }

    // the opened set: the two lists, the roster and the candidate pictures of the three folders;
    // never a decoy, the events list, a deeper or quarantine folder, a cookie name
    let opened: BTreeSet<PathBuf> = fs.opened.lock().unwrap().iter().cloned().collect();
    let task = &job.task;
    let mut expected: BTreeSet<PathBuf> = [
        task.join("logs").join("task_test_report_0001.media_items.jsonl"),
        task.join("logs").join("task_test_report_0001.supplemental_sub1080_unique_images.jsonl"),
        task.join("assistant_workspace/notes/summer_fansite_registry.json"),
    ].into_iter().collect();
    for (dir, names) in [(KEPT, vec!["k01.jpg", "k02.jpg", "k03.jpg", "k04.jpg", "k05.jpg", "k06.jpg", "k07.jpg", "k08.jpg", "unlisted.jpg", "fake.jpg"]), (REJECTS, vec!["r01.jpg", "r02.jpg", "r03.webp.jpg"]), (SMALL, vec!["s01.jpg", "s02.png", "s03.jpg"])] {
        for name in names {
            expected.insert(task.join(dir).join(name));
        }
    }
    assert_eq!(opened, expected);
    for path in &opened {
        assert!(allowed_open(task, path), "{path:?} is in the table");
        let name = path.file_name().unwrap().to_string_lossy().to_lowercase();
        assert!(!name.contains("cookie") && !name.contains("events"), "{name}");
    }
    let listed: BTreeSet<PathBuf> = fs.listed.lock().unwrap().iter().cloned().collect();
    for dir in &listed {
        let rel = dir.strip_prefix(task).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        assert!(["", "intake", "logs", "assistant_workspace/notes", KEPT, REJECTS, SMALL].contains(&rel.as_str()), "listed {rel:?}: one level of the table only");
    }

    // a second preview of the unchanged folder gives the same report hash and listing digest
    let again = preview(&host, &RealFs, &job.task, "11111111-1111-4111-8111-000000000002");
    assert_eq!((again["report_hash"].clone(), again["listing_digest"].clone()), (report["report_hash"].clone(), report["listing_digest"].clone()));
    let plan = kept_plan("11111111-1111-4111-8111-000000000002").expect("the plan is kept by run id");
    assert_eq!(plan.report_hash, report["report_hash"].as_str().unwrap());
    assert_eq!((plan.pictures.len(), plan.unlisted.len(), plan.accounts.len()), (13, 1, 3));
    let twice = plan.pictures.iter().find(|p| p.lanes == [Lane::Kept, Lane::Rejects]).unwrap();
    assert_eq!(twice.names, vec![(Lane::Kept, "k08.jpg".to_owned()), (Lane::Rejects, "r01.jpg".to_owned())]);
    let k02 = plan.pictures.iter().find(|p| p.names[0].1 == "k02.jpg").unwrap();
    assert_eq!(k02.rows, vec![(LedgerName::MediaItems, 3), (LedgerName::MediaItems, 13)], "the two rows naming its hash");
    let k07 = plan.pictures.iter().find(|p| p.names[0].1 == "k07.jpg").unwrap();
    assert!(k07.ledger_hash_differs && k07.listed);
    // the include tick counts the unlisted file too
    let prepared = prepare_preview(&host, &RealFs, &json!({"job_root": job.task.to_string_lossy(), "include_unlisted": true})).unwrap();
    let ctx = RunCtx { run_id: "11111111-1111-4111-8111-000000000003".into(), cancel: CancelFlag::new(), progress: &|_| {} };
    let (with_tick, _) = preview_run(&host, &RealFs, prepared, &ctx).unwrap();
    assert_eq!(with_tick["pictures"]["to_register"], json!(14));
    assert_eq!(with_tick["to_register_by_lane"], json!({"kept": 8, "rejects": 3, "small": 3}));
    assert_ne!(with_tick["report_hash"], report["report_hash"]);
}

#[test]
fn wp0365_preview_cancel_and_changed_folder() {
    let job = j1("cancel", "task_test_cancel_0001");
    let host = FakeHost::new(&job.root);
    let prepared = prepare_preview(&host, &RealFs, &json!({"job_root": job.task.to_string_lossy()})).unwrap();
    let cancel = CancelFlag::new();
    cancel.cancel();
    let ctx = RunCtx { run_id: "11111111-1111-4111-8111-000000000010".into(), cancel, progress: &|_| {} };
    let (error, _) = preview_run(&host, &RealFs, prepared, &ctx).unwrap_err();
    assert_eq!(error.code, voxvulgi_kernel::ErrorCode::Cancelled);
    assert!(kept_plan("11111111-1111-4111-8111-000000000010").is_none(), "a cancelled check keeps no plan");
    // a file added to a folder changes the listing digest
    let first = voxvulgi_adopt::preview::listing_digest(&RealFs, &resolve_job(&RealFs, &job.task, &host.app_data, &host.data_root).unwrap()).unwrap();
    fs::write(job.task.join(KEPT).join("new.jpg"), jpeg(999)).unwrap();
    let second = voxvulgi_adopt::preview::listing_digest(&RealFs, &resolve_job(&RealFs, &job.task, &host.app_data, &host.data_root).unwrap()).unwrap();
    assert_ne!(first, second);
}

#[test]
fn wp0365_job_resolution_refusals() {
    let job = j1("resolve", "task_test_resolve_0001");
    let host = FakeHost::new(&job.root);
    let resolve = |p: &Path| resolve_job(&RealFs, p, &host.app_data, &host.data_root);
    let layout = resolve(&job.task).unwrap();
    assert_eq!(layout.task_id, "task_test_resolve_0001");
    assert!(layout.sub1080.is_some() && layout.roster.is_some() && !layout.used_child);
    assert_eq!(layout.folders[1], (Lane::Rejects, job.task.join("intake").join("accepted").join("operator_rejects")));
    // the parent holding exactly one task_* child
    let parent = resolve(&job.root).unwrap();
    assert!(parent.used_child);
    assert_eq!(parent.task_dir, job.task);
    let refused = |p: &Path, words: &str| {
        let e = resolve(p).unwrap_err();
        assert!(e.message.contains(words), "{p:?}: {}", e.message);
        assert!(e.message.ends_with('.'));
    };
    refused(Path::new("relative/job"), "full path");
    refused(Path::new(r"\\server\share\job"), "local disk");
    refused(Path::new(r"\\?\UNC\server\share\job"), "local disk");
    let root = job.root.ancestors().last().unwrap().to_path_buf();
    refused(&root, "whole disk");
    refused(&host.app_data.join("x"), "VoxVulgi's own folders");
    refused(&host.data_root, "VoxVulgi's own folders");
    refused(&job.root.join("absent"), "does not exist");
    let bare = fresh("bare");
    fs::create_dir_all(bare.join("intake")).unwrap();
    fs::create_dir_all(bare.join("logs")).unwrap();
    refused(&bare, "intake/accepted");
    fs::create_dir_all(bare.join("intake").join("accepted")).unwrap();
    refused(&bare, "list of media items");
    let two = fresh("two");
    for t in ["task_a", "task_b"] {
        fs::create_dir_all(two.join(t).join("intake").join("accepted")).unwrap();
        fs::create_dir_all(two.join(t).join("logs")).unwrap();
    }
    refused(&two, "more than one job");
    refused(&fresh("empty"), "not an old job");
    // the file table refuses everything else
    let task = &job.task;
    assert!(allowed_open(task, &task.join(KEPT).join("k01.jpg")));
    assert!(allowed_open(task, &task.join("logs").join("task_test_resolve_0001.media_items.jsonl")));
    for path in [task.join("cookie.json"), task.join(KEPT).join("cookie_jar.jpg"), task.join(KEPT).join("AuthToken.jpg"), task.join("intake/accepted/deeper/z.jpg"),
        task.join("logs").join("task_test_resolve_0001.media_events.jsonl"), task.join("assistant_workspace/notes/x_cookies.txt"), job.root.join("other.jpg"),
        task.join(KEPT).join("..").join("..").join("cookie.json")] {
        assert!(!allowed_open(task, &path), "{path:?}");
    }
}

fn row(ledger: LedgerName, line: u64, claims: Value) -> ListRow {
    let claims: Map<String, Value> = claims.as_object().cloned().unwrap();
    ListRow { ledger, line, file_name: None, sha256: None, claims, lane: None }
}

#[test]
fn wp0365_list_streaming_and_claims_allow_list() {
    let job = j1("lists", "task_test_lists_0001");
    let (rows, stats) = read_list(&RealFs, &job.task.join("logs").join("task_test_lists_0001.media_items.jsonl"), LedgerName::MediaItems).unwrap();
    assert_eq!((rows.len(), stats.rows, stats.unreadable_lines, stats.unreadable_sample.clone()), (14, 14, 1, vec![2]));
    assert_eq!(stats.sha256.len(), 64);
    let k01 = &rows[0];
    assert_eq!((k01.line, k01.file_name.as_deref(), k01.lane), (1, Some("k01.jpg"), Some(Lane::Kept)));
    assert!(k01.claims.get("correction").is_none(), "agent prose is not kept");
    assert!(k01.claims.get("current_path").is_none());
    assert_eq!(k01.claims["source"]["target_subject"], json!("a:b"));
    assert_eq!(rows.iter().find(|r| r.file_name.as_deref() == Some("missing2.jpg")).unwrap().lane, Some(Lane::Rejects));
    // claims_json: canonical text starting with '[', ledger and line per row
    let refs: Vec<&ListRow> = rows.iter().take(2).collect();
    let (text, dropped) = claims_json(&refs);
    assert!(text.starts_with('[') && dropped == 0);
    let parsed: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(parsed[0]["ledger"], json!("media_items"));
    assert_eq!(parsed[0]["line"], json!(1));
    assert_eq!(parsed[0]["accepted_at"], json!("2026-08-15T08:46:44Z"));
    assert_eq!(canonical_json(&parsed), text);
    // a long string is cut to 1,024 characters ending with an ellipsis; the row is marked
    let long = row(LedgerName::Sub1080, 7, json!({"source": {"source_page_title": "\u{c368}".repeat(2_000)}}));
    let (text, _) = claims_json(&[&long]);
    let parsed: Value = serde_json::from_str(&text).unwrap();
    let title = parsed[0]["source"]["source_page_title"].as_str().unwrap();
    assert_eq!(title.chars().count(), 1_024);
    assert!(title.ends_with('\u{2026}'));
    assert_eq!(parsed[0]["truncated"], json!(true));
    // at most 8 rows; at most 16 KiB
    let many: Vec<ListRow> = (0..10).map(|i| row(LedgerName::MediaItems, i, json!({"canonical_filename": format!("f{i}.jpg")}))).collect();
    let (text, dropped) = claims_json(&many.iter().collect::<Vec<_>>());
    assert_eq!((serde_json::from_str::<Value>(&text).unwrap().as_array().unwrap().len(), dropped), (8, 2));
    let big: Vec<ListRow> = (0..8).map(|i| row(LedgerName::MediaItems, i, json!({"source": {"direct_url": "u".repeat(1_000), "source_url": "v".repeat(1_000), "source_page_title": "w".repeat(1_000)}}))).collect();
    let (text, dropped) = claims_json(&big.iter().collect::<Vec<_>>());
    assert!(text.len() <= 16_384, "{}", text.len());
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap().as_array().unwrap().len() as u32 + dropped, 8);
    assert!(dropped > 0);
    assert_eq!(claims_json(&[]), ("[]".to_owned(), 0));
}

#[test]
fn wp0365_canonical_json_rules() {
    let value = json!({"b": 1, "a": [true, null, "x\"y\\z\n\u{1}\u{2028}"], "\u{e9}": 2, "A": -3, "f": 1.5, "g": 1e21, "h": 0.0000001});
    assert_eq!(canonical_json(&value), "{\"A\":-3,\"a\":[true,null,\"x\\\"y\\\\z\\n\\u0001\u{2028}\"],\"b\":1,\"f\":1.5,\"g\":1e+21,\"h\":1e-7,\"\u{e9}\":2}");
}

#[test]
fn wp0365_claim_day_table() {
    let today = 20_261_205;
    let check = |claims: Value, want: (u32, Option<&str>)| {
        let r = row(LedgerName::MediaItems, 1, claims.clone());
        assert_eq!(claim_day(&[&r], today), want, "{claims}");
    };
    check(json!({"source": {"event_date": "2025-09-23"}}), (20_250_923, Some("event_date")));
    check(json!({"source": {"event_date": "2004-02-29"}}), (20_040_229, Some("event_date")));
    check(json!({"source": {"event_date": "2005-02-29"}}), (0, None));
    check(json!({"source": {"event_date": "1999-12-31"}}), (0, None));
    check(json!({"source": {"event_date": "2026-12-06"}}), (20_261_206, Some("event_date")));
    check(json!({"source": {"event_date": "2026-12-07"}}), (0, None));
    check(json!({"source": {"event_date_token": "250426"}}), (20_250_426, Some("event_date_token")));
    check(json!({"source": {"event_date_token": "261340"}}), (0, None));
    check(json!({"source": {"event_label": "Music Core 260404 stage"}}), (20_260_404, Some("label")));
    check(json!({"source": {"event_label": "x1260404y"}}), (0, None));
    check(json!({"source": {"event_label": "invalid 261340 day, then 250101"}}), (20_250_101, Some("label")));
    check(json!({"source": {"event_id": "evt_260404_show"}}), (20_260_404, Some("event_id")));
    check(json!({"source": {"event_id": "evt_20260102_fanmeeting"}}), (20_260_102, Some("event_id")));
    check(json!({"source": {"event_id": "evt_2026010_x"}}), (0, None));
    check(json!({"source": {"seed_id": "01_seed_kpopping_260404_music_core_daily_fanmeeting"}}), (20_260_404, Some("seed")));
    check(json!({"original_filename": "01_seed_kpopping_260404_music_core_daily_fanmeeting.jpg"}), (20_260_404, Some("file_name")));
    check(json!({"original_filename": "\u{c368}\u{bc38}_240115.jpg"}), (20_240_115, Some("file_name")));
    check(json!({"source": {"event_date": "\u{c368}\u{bc38}\u{c368}-\u{bc38}"}}), (0, None));
    check(json!({}), (0, None));
    // rule order wins over row order: a later row's event_date beats an earlier row's seed
    let seed = row(LedgerName::MediaItems, 1, json!({"source": {"seed_id": "s_260404"}}));
    let date = row(LedgerName::Sub1080, 9, json!({"source": {"event_date": "2025-01-02"}}));
    assert_eq!(claim_day(&[&seed, &date], today), (20_250_102, Some("event_date")));
    assert_eq!(voxvulgi_adopt::claims::next_day(20_241_231), 20_250_101);
    assert_eq!(voxvulgi_adopt::claims::next_day(20_240_228), 20_240_229);
    assert_eq!(voxvulgi_adopt::preview::yyyymmdd(1_796_000_000_000), 20_261_130);
}
