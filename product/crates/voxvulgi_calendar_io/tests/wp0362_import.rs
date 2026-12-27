//! WP-0362 (VV-0362-TD-017 to TD-021; A13, A14): the old job's two event lists on an E1-shaped
//! fixture, read through a recording door (decoys never opened), the report's categories, the
//! import run, a rerun writing no event line, a changed row keeping an operator edit, Remove and Undo.

mod support;

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use support::{op, sid, temp_dir, write_lines, FakeHost, RecordingJobFs};
use voxvulgi_calendar_io::import::{import_preview, import_run, job_allowed_open, map_registry_row, ImportInput, ImportStart, SkipReason};
use voxvulgi_calendar::{CalendarHost, RunCtx};
use voxvulgi_calendar_io::dispatch;
use voxvulgi_kernel::{CancelFlag, EntryKind};

const TASK: &str = "task_cwb_isrc_0099_FIXTURE";

fn registry_row(n: u32, date: &str, source: &str, title_en: &str, title_kr: &str, kind: &str) -> Value {
    json!({
        "event_id": format!("evt_{}_{n:04}", date.replace('-', "")), "date_start": date, "date_end": date, "era": "x", "event_type": kind, "title_kr": title_kr,
        "title_en": title_en, "venue": if n % 5 == 0 { json!("Olympic Hall (likely)") } else { json!("") }, "city": if n % 5 == 0 { json!("Seoul") } else { json!("") },
        "have_photos": true, "photo_count": n, "n_fansites": 1, "fansites": ["@a"], "caption_sample": "caption", "label_status": if source == "none" { "needs_label" } else { "labelled" },
        "label_source": source, "source_evidence": [], "coverage_status": "partial",
    })
}

/// E1-shaped: 20 authority (2 month rows, one 2007 row), 25 caption (one only a URL, one Hangul with
/// hashtags, one other group's airport day), 15 unlabelled; 8 index rows (5 on one registry day, 1
/// by a label token, 2 not events); decoys.
fn fixture() -> (PathBuf, PathBuf) {
    let parent = temp_dir("job");
    let task = parent.join(TASK);
    let mut rows = Vec::new();
    for n in 0..20 {
        let date = match n {
            0 => "2007-09-23".to_owned(),
            1 => "2024-12".to_owned(),
            2 => "2026-04".to_owned(),
            _ => format!("2025-03-{:02}", n),
        };
        rows.push(registry_row(n, &date, "authority", &format!("Fansign {n}"), &format!("팬사인 {n}"), if n % 2 == 0 { "fansign" } else { "music_show_performance" }));
    }
    for n in 20..45 {
        let (en, kr) = match n {
            20 => ("".to_owned(), "https://t.co/abc".to_owned()),
            21 => ("".to_owned(), "#써머 #오드유스 공항".to_owned()),
            22 => ("CUTIESTREET airport".to_owned(), "".to_owned()),
            _ => (format!("caption {n}"), "".to_owned()),
        };
        rows.push(registry_row(n, &format!("2025-04-{:02}", n - 19), "caption", &en, &kr, if n == 22 { "airport" } else { "sns_or_event_from_caption" }));
    }
    for n in 45..60 {
        rows.push(registry_row(n, &format!("2025-05-{:02}", n - 44), "none", "", "", "unlabeled_photo_cluster"));
    }
    let notes = task.join("assistant_workspace").join("notes");
    write_lines(&notes.join("event_registry.jsonl"), &rows);
    std::fs::write(notes.join("extra_notes.md"), "not read").unwrap();
    let mut index = Vec::new();
    for k in 0..5 {
        index.push(json!({"event_date": "2025-04-06", "event_label": format!("label {k}"), "event_id": format!("idx{k}"), "created_at": "2026-08-15T08:46:44Z"}));
    }
    index.push(json!({"event_date": null, "event_label": "fan meeting 250410", "event_id": "idx5"}));
    index.push(json!({"event_label": "fansite account inventory", "event_id": "idx6"}));
    index.push(json!({"event_label": "Chinese fan archive lane", "event_id": "idx7"}));
    let logs = task.join("logs");
    write_lines(&logs.join(format!("{TASK}.public_event_index.jsonl")), &index);
    for decoy in ["cookie.json", "x_cookies.txt", "media_events.jsonl", "auth_token.txt"] {
        std::fs::write(logs.join(decoy), "{}\n").unwrap();
    }
    std::fs::create_dir_all(logs.join("deeper")).unwrap();
    std::fs::write(logs.join("deeper").join("other.public_event_index.jsonl"), "{}\n").unwrap();
    (parent, task)
}

#[test]
fn wp0362_job_allowed_open_table() {
    let root = Path::new("C:/jobs/task_x");
    for (rel, ok) in [
        ("assistant_workspace/notes/event_registry.jsonl", true),
        ("logs/task_x.public_event_index.jsonl", true),
        ("logs/.public_event_index.jsonl", false),
        ("logs/cookie.public_event_index.jsonl", false),
        ("logs/AUTH.public_event_index.jsonl", false),
        ("logs/deeper/x.public_event_index.jsonl", false),
        ("assistant_workspace/notes/extra_notes.md", false),
        ("logs/media_events.jsonl", false),
        ("assistant_workspace/notes/../notes/event_registry.jsonl", false),
        ("event_registry.jsonl", false),
    ] {
        assert_eq!(job_allowed_open(root, &root.join(rel)), ok, "{rel}");
    }
    assert!(!job_allowed_open(root, Path::new("C:/elsewhere/assistant_workspace/notes/event_registry.jsonl")));
}

#[test]
fn wp0362_map_registry_row_table() {
    let e = map_registry_row(&registry_row(3, "2025-03-03", "authority", "Fansign 3", "팬사인 3", "fansign"), 4).unwrap();
    assert_eq!((e.name.as_str(), e.other_names.clone(), e.kind.as_str(), e.label_basis.as_str(), e.folded), ("Fansign 3", vec!["팬사인 3".to_owned()], "fansign", "authority", false));
    assert_eq!((e.bounds.earliest, e.start.precision.as_str(), e.line), (20250303, "date", 4));
    let m = map_registry_row(&registry_row(1, "2024-12", "authority", "Fansign", "", "music_show_performance"), 2).unwrap();
    assert_eq!((m.bounds.earliest, m.bounds.latest, m.start.precision.as_str(), m.kind.as_str()), (20241201, 20241231, "month", "music_show"));
    let u = map_registry_row(&registry_row(50, "2025-05-06", "none", "", "", "unlabeled_photo_cluster"), 51).unwrap();
    assert_eq!((u.name.as_str(), u.kind.as_str(), u.label_basis.as_str(), u.folded), ("Pictures from fan accounts", "pictures", "unlabelled", true));
    let kr = map_registry_row(&registry_row(21, "2025-04-02", "caption", "", "#써머 공항", "public_sns"), 22).unwrap();
    assert_eq!((kr.name.as_str(), kr.other_names.len(), kr.kind.as_str()), ("#써머 공항", 0, "social_post"));
    let mut v = registry_row(5, "2025-03-05", "authority", "A", "", "university_festival");
    assert_eq!(map_registry_row(&v, 1).unwrap().venue.as_deref(), Some("Olympic Hall (likely)"));
    v["date_end"] = json!("2025-03-07");
    let span = map_registry_row(&v, 1).unwrap();
    assert_eq!((span.bounds.latest, span.start.precision.as_str(), span.kind.as_str()), (20250307, "range", "festival"));
    v["event_type"] = json!("brand_event");
    assert_eq!(map_registry_row(&v, 1).unwrap().kind, "brand_event");
    v["event_type"] = json!("unknown");
    assert_eq!(map_registry_row(&v, 1).unwrap().kind, "other");
    assert_eq!(map_registry_row(&json!({"date_start": "2025-01-01"}), 1).unwrap_err(), SkipReason::NoId);
    assert_eq!(map_registry_row(&json!({"event_id": "e"}), 1).unwrap_err(), SkipReason::NoDate);
    assert_eq!(map_registry_row(&json!({"event_id": "e", "date_start": "2025-02-30"}), 1).unwrap_err(), SkipReason::BadDate("2025-02-30".into()));
}

fn preview(host: &FakeHost, fs: &RecordingJobFs, root: &Path, subject: &str) -> (voxvulgi_calendar_io::import::ImportReport, voxvulgi_calendar_io::import::ImportPlan) {
    let input = ImportInput { job_root: root.to_path_buf(), subject_id: Some(subject.into()), app_data: host.app_data(), data_root: host.data_root() };
    import_preview(fs, host.port(), &input, &CancelFlag::new(), &mut |_| {}).unwrap()
}

#[test]
fn wp0362_import_preview_run_rerun_and_remove() {
    let host = FakeHost::new();
    let summer = sid(1);
    host.subject(&summer, "person", &["Summer"]);
    let (parent, task) = fixture();
    let fs = RecordingJobFs::new();
    let before_rows = host.port.count("sb_event");
    let (report, plan) = preview(&host, &fs, &parent, &summer);
    // the preview writes nothing and opens only the two lists
    assert_eq!((host.port.count("sb_event"), host.lines().len(), host.port.commits.load(std::sync::atomic::Ordering::SeqCst)), (before_rows, 0, 0));
    let opened: Vec<String> = fs.opened.lock().unwrap().iter().map(|p| p.strip_prefix(&task).unwrap().to_string_lossy().replace('\\', "/")).collect();
    assert_eq!(opened, ["assistant_workspace/notes/event_registry.jsonl", format!("logs/{TASK}.public_event_index.jsonl").as_str()]);
    assert_eq!(report.registry["rows"], 60);
    assert_eq!((report.registry["authority"].as_u64(), report.registry["caption"].as_u64(), report.registry["unlabelled"].as_u64()), (Some(20), Some(25), Some(15)));
    assert_eq!((report.registry["day"].as_u64(), report.registry["month"].as_u64()), (Some(58), Some(2)));
    assert_eq!((report.registry["first_day"].as_u64(), report.registry["last_day"].as_u64()), (Some(20070923), Some(20260430)));
    assert_eq!(report.registry["new"], 60);
    assert_eq!(report.index, json!({"rows": 8, "folded_by_date": 5, "folded_by_label": 1, "kept_not_events": 2}));
    assert_eq!(report.files.len(), 2);
    assert_eq!(report.subject["name"], "Summer");
    let (again, _) = preview(&host, &fs, &parent, &summer);
    assert_eq!(again.report_hash, report.report_hash, "stable across two previews");
    // the run
    let start = ImportStart { preview_run_id: "p".into(), report_hash: report.report_hash.clone(), subject_id: Some(summer.clone()), run_id: op(90), actor: "operator".into(), actor_verified: true };
    let progress = |_: &voxvulgi_calendar::Progress| {};
    let ctx = RunCtx { run_id: op(90), cancel: CancelFlag::new(), progress: &progress };
    let result = import_run(&host, &fs, &plan, &start, &ctx, &CancelFlag::new()).unwrap();
    assert_eq!((result.written.events, result.written.origins, result.written.subject_links), (60, 60, 60));
    assert_eq!(result.chunks, 3, "50 events a save, then the import record");
    assert_eq!(host.lines_of(EntryKind::CalendarImport).len(), 1);
    let events = host.port.rows("sb_event");
    assert!(events.iter().all(|e| e["confirm_state"] == "unconfirmed" && e["origin"] == "job" && e["state"] == "active"));
    assert_eq!(events.iter().filter(|e| e["folded"] == true).count(), 15);
    let folded_day = events.iter().find(|e| e["earliest_day"] == 20250406).unwrap();
    assert_eq!(serde_json::from_str::<Vec<Value>>(folded_day["names_json"].as_str().unwrap()).unwrap().len(), 5, "index labels become other names");
    let origin = host.port.get("sb_event_origin", folded_day["event_id"].as_str().unwrap()).unwrap();
    assert_eq!(origin["rows"], 6);
    assert!(origin["source_label"].as_str().unwrap().starts_with("Old job event list, line "));
    let import = host.port.rows("sb_cal_import").remove(0);
    assert_eq!(serde_json::from_str::<Vec<Value>>(import["rows_without_event_json"].as_str().unwrap()).unwrap().len(), 2);
    assert_eq!(import["label"], TASK, "free text stored without its guard");
    // a rerun of the unchanged job: no event line, exactly one calendar.import line
    let lines = host.lines().len();
    let rerun = import_run(&host, &fs, &plan, &start, &ctx, &CancelFlag::new()).unwrap();
    assert_eq!((rerun.written.events, rerun.written.origins, rerun.unchanged), (0, 0, 60));
    let new: Vec<EntryKind> = host.lines()[lines..].iter().map(|k| k.draft.kind).collect();
    assert_eq!(new, [EntryKind::CalendarImport]);
    // an operator edit is kept when the old list's row changes
    let edited = events.iter().find(|e| e["earliest_day"] == 20250303).unwrap()["event_id"].as_str().unwrap().to_owned();
    dispatch(&host, "sourcebook.calendar.event.define", &json!({"event_id": edited, "name": "My own name", "other_names": [], "kind": "fansign",
        "when": {"start": {"value": "2025-03-03", "precision": "date"}, "end": null}, "zone": null, "venue": null, "city": null, "subject_ids": [summer]}), Some(&op(91)), &CancelFlag::new()).unwrap();
    let mut changed_plan = plan.clone();
    changed_plan.events.iter_mut().find(|e| e.bounds.earliest == 20250303).unwrap().raw[0]["caption_sample"] = json!("changed");
    let changed = import_run(&host, &fs, &changed_plan, &start, &ctx, &CancelFlag::new()).unwrap();
    assert_eq!(changed.changed_kept_edits, 1);
    assert_eq!(host.port.get("sb_event", &edited).unwrap()["name"], "My own name");
    // Remove these events: unconfirmed, unedited ones marked deleted; Undo brings them back
    let import_id = import["import_id"].as_str().unwrap().to_owned();
    let removed = dispatch(&host, "sourcebook.calendar.import.retire", &json!({"import_id": import_id, "active": false}), Some(&op(92)), &CancelFlag::new()).unwrap();
    let report = host.run(removed["run_id"].as_str().unwrap()).unwrap();
    assert_eq!(report["changed"], 59);
    assert_eq!(host.port.rows("sb_event").iter().filter(|e| e["state"] == "deleted").count(), 59);
    assert_eq!(host.port.get("sb_event", &edited).unwrap()["state"], "active", "the edited event stays");
    let undone = dispatch(&host, "sourcebook.calendar.undo", &json!({"run_id": removed["run_id"]}), Some(&op(93)), &CancelFlag::new()).unwrap();
    assert_eq!(undone["skipped_changed_since"], 0);
    assert_eq!(host.port.rows("sb_event").iter().filter(|e| e["state"] == "deleted").count(), 0);
    // never a decoy, never outside the table
    let opened = fs.opened.lock().unwrap();
    assert!(opened.iter().all(|p| job_allowed_open(&task, p)), "{opened:?}");
}

#[test]
fn wp0362_import_refusals_write_nothing() {
    let host = FakeHost::new();
    let summer = sid(1);
    host.subject(&summer, "person", &["Summer"]);
    let (parent, _) = fixture();
    // a folder holding no job, a VoxVulgi folder, a relative path
    for root in [temp_dir("empty"), host.app_data().join("x"), PathBuf::from("relative/task")] {
        let input = ImportInput { job_root: root, subject_id: None, app_data: host.app_data(), data_root: host.data_root() };
        assert!(import_preview(&RecordingJobFs::new(), host.port(), &input, &CancelFlag::new(), &mut |_| {}).is_err());
    }
    // over the bridge on an installed profile, and in Safe Mode
    host.set_gate(|g| { g.installed = true; g.from_window = false; });
    let input = json!({"preview_run_id": "x", "report_hash": "y", "subject_id": summer});
    let refused = dispatch(&host, "sourcebook.calendar.import.start", &input, Some(&op(1)), &CancelFlag::new()).unwrap_err();
    assert_eq!(refused.message, "The operator starts an import from the window.");
    host.set_gate(|g| { g.installed = false; g.safe_mode = true; });
    assert_eq!(dispatch(&host, "sourcebook.calendar.import.start", &input, Some(&op(2)), &CancelFlag::new()).unwrap_err().message, "Calendar changes need normal mode.");
    host.set_gate(|g| g.safe_mode = false);
    // a wrong hash, an unknown preview, an old preview
    let started = dispatch(&host, "sourcebook.calendar.import.preview", &json!({"job_root": parent.to_string_lossy(), "subject_id": summer}), None, &CancelFlag::new()).unwrap();
    let run_id = started["run_id"].as_str().unwrap().to_owned();
    let hash = host.run(&run_id).unwrap()["report"]["report_hash"].as_str().unwrap().to_owned();
    for (input, why) in [
        (json!({"preview_run_id": run_id, "report_hash": "0".repeat(64), "subject_id": summer}), "The report changed"),
        (json!({"preview_run_id": "unknown", "report_hash": hash, "subject_id": summer}), "no longer kept"),
    ] {
        let error = dispatch(&host, "sourcebook.calendar.import.start", &input, Some(&op(3)), &CancelFlag::new()).unwrap_err();
        assert!(error.message.contains(why), "{}", error.message);
    }
    host.set_gate(|g| g.now_ms += 3_600_001);
    let error = dispatch(&host, "sourcebook.calendar.import.start", &json!({"preview_run_id": run_id, "report_hash": hash, "subject_id": summer}), Some(&op(4)), &CancelFlag::new()).unwrap_err();
    assert!(error.message.contains("older than 60 minutes"), "{}", error.message);
    assert_eq!((host.port.count("sb_event"), host.lines().len()), (0, 0), "each refusal writes nothing");
}
