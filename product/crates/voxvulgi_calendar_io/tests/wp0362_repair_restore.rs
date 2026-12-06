//! WP-0362 (VV-0362-TD-037, TD-038, TD-042; A28 to A30, A33): every calendar kind's journal line
//! reads back equal from its row (`read_repair_rows`, `owns`); restore planners with subject and
//! item maps, a missing item, a missing subject and a missing attachment file copied from the
//! pictures folder; a second restore writes nothing; saves in chunks of at most 200 rows with few
//! store requests per placement.

mod support;

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};
use support::{define, op, seoul_ms, sid, FakeHost, Kept};
use voxvulgi_calendar::repair::{owns, read_repair_rows};
use voxvulgi_calendar::restore::{plan_restore_calendar, restore_attachment_files, FoldedAttachment, FoldedCalendar, FoldedEvent, FoldedImport, FoldedItem, FoldedPlacement, FoldedValue, FoldedVaultLink, RestoreMaps};
use voxvulgi_calendar::CalendarHost;
use voxvulgi_calendar_io::dispatch;
use voxvulgi_annotations::SaveContext;
use voxvulgi_kernel::{subject_of, CancelFlag, EntryKind};

/// A profile with every calendar kind: typed-in events (one edited, one unconfirmed), placements by
/// sync and by hand, a link and a picture, a notes match and an import record.
fn profile() -> (FakeHost, String) {
    let host = FakeHost::new();
    let summer = sid(31);
    host.subject(&summer, "person", &["Summer"]);
    for i in 0..3u32 {
        let id = format!("00000000-0000-4000-8000-0000000003{i:02}");
        host.item(&id, &format!("D_media/{id}.jpg"), "MMA red carpet", seoul_ms(20251130, 12, 0), Some(&format!("{i:064}")));
        host.book(&summer, &id, &["k1"], Some(seoul_ms(20251130 + i, 12, 0)), seoul_ms(20251210, 0, 0));
    }
    let event = define(&host, 701, "MMA red carpet", "2025-11-30", &[&summer])["event_id"].as_str().unwrap().to_owned();
    dispatch(&host, "sourcebook.calendar.event.define", &json!({"event_id": event, "name": "MMA red carpet 2025", "other_names": ["MMA", "2025-06-21"], "kind": "award_show",
        "when": {"start": {"value": "2025-11-30T18:00:00+09:00", "precision": "minute"}, "end": null}, "zone": "Asia/Seoul", "venue": "a:b", "city": "Seoul", "subject_ids": [summer]}), Some(&op(702)), &CancelFlag::new()).unwrap();
    let other = define(&host, 703, "Airport", "2025-12-24", &[&summer])["event_id"].as_str().unwrap().to_owned();
    dispatch(&host, "sourcebook.calendar.event.confirm", &json!({"event_ids": [other], "confirmed": false}), Some(&op(704)), &CancelFlag::new()).unwrap();
    dispatch(&host, "sourcebook.calendar.placement.set", &json!({"event_id": event, "action": "reject", "item_ids": ["00000000-0000-4000-8000-000000000302"]}), Some(&op(705)), &CancelFlag::new()).unwrap();
    dispatch(&host, "sourcebook.calendar.attachment.add", &json!({"event_id": event, "link": "https://example.org/mailto:x"}), Some(&op(706)), &CancelFlag::new()).unwrap();
    let bytes = [&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A][..], &[7u8; 100][..]].concat();
    let upload = "66666666-6666-4666-8666-666666666666";
    voxvulgi_calendar::attach::put_part(&host.data_root(), upload, 0, 1, &bytes).unwrap();
    let sha = { use sha2::Digest; hex::encode(sha2::Sha256::digest(&bytes)) };
    dispatch(&host, "sourcebook.calendar.attachment.add", &json!({"event_id": event, "upload_id": upload, "sha256": sha, "size": bytes.len()}), Some(&op(707)), &CancelFlag::new()).unwrap();
    let ctx = SaveContext { save_id: "6f1c1a52-8c33-4d47-9a2b-0c5e0e7d9f10".into(), op_id: op(708), op_hash: "a".repeat(64), actor: "operator".into(), actor_verified: true, at_ms: 1 };
    let link = voxvulgi_calendar::VaultLinkRow { vault_id: "KTL-MBR-odd-youth-summer".into(), subject_id: Some(summer.clone()), by: "operator".into(), rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None };
    let import = voxvulgi_calendar::ImportRow {
        import_id: "c".repeat(64), label: "task_2025-06-21".into(), task_id: "x:y".into(), files_json: "[]".into(), subject_id: Some(summer.clone()), counts_json: "{\"events\":0}".into(),
        state: "active".into(), rows_without_event_json: "[]".into(), runs: 1, started_at_ms: 5, finished_at_ms: Some(6), rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None,
    };
    host.save("t", &op(708), 2, &CancelFlag::new(), &mut || {
        voxvulgi_calendar::plans::merge_plans(vec![
            voxvulgi_calendar::plans::plan_vault_links(host.port(), std::slice::from_ref(&link), &ctx)?,
            voxvulgi_calendar::plans::plan_import_record(host.port(), std::slice::from_ref(&import), &ctx)?,
        ], json!({}))
    }).unwrap();
    (host, summer)
}

#[test]
fn wp0362_every_calendar_line_reads_back_from_its_row() {
    let (host, _) = profile();
    let lines = host.lines();
    let kinds: BTreeSet<EntryKind> = lines.iter().map(|k| k.draft.kind).collect();
    for kind in EntryKind::CALENDAR_KINDS {
        assert!(owns(kind, "x"), "{kind:?} owned");
        assert!(kinds.contains(&kind) || kind == EntryKind::EventOrigin, "the profile writes {kind:?}");
    }
    assert!(!owns(EntryKind::NoteText, "x") && !owns(EntryKind::CaptureDef, "x"));
    let mut last: BTreeMap<(EntryKind, String, String), &Kept> = BTreeMap::new();
    for k in &lines {
        let subject = subject_of(k.draft.kind, &k.draft.key).unwrap();
        last.insert((k.draft.kind, subject, k.draft.field.clone()), k);
    }
    let keys: BTreeSet<(EntryKind, String)> = last.keys().map(|(k, s, _)| (*k, s.clone())).collect();
    let rows = read_repair_rows(host.port(), &keys).unwrap();
    assert_eq!(rows.len(), last.len(), "every key reads back");
    for (key, line) in &last {
        let (save, value, rev) = &rows[key];
        assert_eq!(save.as_deref(), Some(line.draft.save_id.as_str()), "{key:?}");
        assert_eq!(value, &line.draft.after, "{key:?}");
        assert!(*rev >= line.draft.rev, "{key:?}");
    }
    // free text in typed-string shapes reads back as written
    let event = host.port.rows("sb_event").into_iter().find(|e| e["kind"] == "award_show").unwrap();
    assert_eq!((event["venue"].as_str(), event["name"].as_str()), (Some("a:b"), Some("MMA red carpet 2025")));
    assert_eq!(host.port.rows("sb_cal_import")[0]["task_id"], "x:y");
    // a planted difference is seen
    let mut changed = event.clone();
    changed["confirm_state"] = json!("unconfirmed");
    host.port.put("sb_event", event["event_id"].as_str().unwrap(), changed);
    let again = read_repair_rows(host.port(), &keys).unwrap();
    assert_ne!(again[&(EntryKind::EventConfirm, event["event_id"].as_str().unwrap().to_owned(), "event_confirmed".into())].1, rows[&(EntryKind::EventConfirm, event["event_id"].as_str().unwrap().to_owned(), "event_confirmed".into())].1);
}

/// The journal of `host` folded as `voxvulgi_journal::CalendarFolder` folds it (last line per key).
fn folded(host: &FakeHost) -> FoldedCalendar {
    let mut out = FoldedCalendar::default();
    for k in host.lines() {
        let d = &k.draft;
        let value = Some(FoldedValue { seq: k.seq, rev: d.rev, save_id: d.save_id.clone(), after: d.after.clone() });
        let text = |f: &str| d.key.get(f).and_then(Value::as_str).unwrap_or_default().to_owned();
        match d.kind {
            EntryKind::EventDef | EntryKind::EventOrigin | EntryKind::EventConfirm | EntryKind::EventState => {
                let e = out.events.entry(text("event_id")).or_insert_with(|| FoldedEvent { event_id: text("event_id"), ..Default::default() });
                match d.kind {
                    EntryKind::EventDef => e.def = value,
                    EntryKind::EventOrigin => e.origin = value,
                    EntryKind::EventConfirm => e.confirm = value,
                    _ => e.state = value,
                }
            }
            EntryKind::EventPlace => {
                let identity = FoldedItem { item_id: text("item_id"), hash: d.key.get("hash").and_then(Value::as_str).map(str::to_owned), service: None, media_id: None, media_path: d.key.get("media_path").and_then(Value::as_str).map(str::to_owned) };
                out.placements.insert(format!("{}.{}", text("event_id"), text("item_id")), FoldedPlacement { event_id: text("event_id"), identity, value });
            }
            EntryKind::EventAttach => {
                out.attachments.insert(text("attachment_id"), FoldedAttachment { attachment_id: text("attachment_id"), event_id: text("event_id"), value });
            }
            EntryKind::CalendarImport => {
                out.imports.insert(text("import_id"), FoldedImport { import_id: text("import_id"), value });
            }
            EntryKind::VaultLink => {
                out.vault_links.insert(text("vault_id"), FoldedVaultLink { vault_id: text("vault_id"), value });
            }
            _ => {}
        }
    }
    out
}

fn restore(source: &FoldedCalendar, target: &FakeHost, maps: &RestoreMaps) -> voxvulgi_calendar::restore::CalendarRestoreCounts {
    let mut total = voxvulgi_calendar::restore::CalendarRestoreCounts::default();
    for (n, chunk) in source.chunks().iter().enumerate() {
        let mut counts = Default::default();
        target.save("restore", &op(800 + n as u32), chunk.len(), &CancelFlag::new(), &mut || {
            let ctx = SaveContext { save_id: target.new_ids(1).remove(0), op_id: op(800 + n as u32), op_hash: "b".repeat(64), actor: "voxvulgi".into(), actor_verified: true, at_ms: 1 };
            let (plan, c) = plan_restore_calendar(target.port(), chunk, maps, &ctx)?;
            counts = c;
            Ok(plan)
        }).unwrap();
        total.add(&counts);
    }
    total
}

#[test]
fn wp0362_restore_maps_files_and_second_restore() {
    let (a, summer) = profile();
    let copy = folded(&a);
    // the copy's serde shape round-trips (the journal fold's shape)
    let round: FoldedCalendar = serde_json::from_value(serde_json::to_value(&copy).unwrap()).unwrap();
    assert_eq!(round, copy);
    let b = FakeHost::new();
    b.subject(&summer, "person", &["Summer"]);
    let mut maps = RestoreMaps::default();
    maps.subjects.insert(summer.clone(), summer.clone());
    // two of the three items exist in B (one under another id); the third is not found
    maps.items.insert("00000000-0000-4000-8000-000000000300".into(), "00000000-0000-4000-8000-000000000300".into());
    maps.items.insert("00000000-0000-4000-8000-000000000301".into(), "00000000-0000-4000-8000-0000000003ff".into());
    let (copied, missing) = restore_attachment_files(&b.data_root(), Some(&a.data_root()), &copy);
    assert_eq!((copied, missing), (1, 0), "the picture file is copied from the pictures folder");
    let counts = restore(&copy, &b, &maps);
    assert_eq!(counts.events.written, 2);
    assert_eq!(counts.imports.written + counts.vault_links.written + counts.attachments.written, 4);
    assert_eq!(counts.placements_item_not_found, copy.placements.values().filter(|p| p.identity.item_id.ends_with("302")).count() as u64);
    assert_eq!(counts.subject_links.written, 2);
    let rows = |h: &FakeHost, t: &str, keep: &[&str]| -> Vec<Value> {
        let mut v: Vec<Value> = h.port.rows(t).into_iter().map(|r| keep.iter().map(|k| (k.to_string(), r[*k].clone())).collect::<serde_json::Map<_, _>>().into()).collect();
        v.sort_by_key(|x| x.to_string());
        v
    };
    let event_fields = ["event_id", "name", "names_json", "kind", "when_json", "precision", "earliest_day", "latest_day", "start_ms", "offset_min", "zone", "venue", "city", "confirm_state", "state", "subjects_json"];
    assert_eq!(rows(&b, "sb_event", &event_fields), rows(&a, "sb_event", &event_fields));
    assert_eq!(rows(&b, "sb_attachment", &["attachment_id", "kind", "link", "scrape_id", "type", "state"]), rows(&a, "sb_attachment", &["attachment_id", "kind", "link", "scrape_id", "type", "state"]));
    assert_eq!(rows(&b, "sb_vault_link", &["vault_id", "subject_id", "by"]), rows(&a, "sb_vault_link", &["vault_id", "subject_id", "by"]));
    assert!(b.port.rows("sb_placement").iter().any(|p| p["item_id"] == "00000000-0000-4000-8000-0000000003ff"), "item mapped");
    // a subject not found loses only its link
    let c = FakeHost::new();
    let lost = restore(&copy, &c, &RestoreMaps::default());
    assert_eq!((lost.events.written, lost.events_subject_not_found), (2, 2));
    assert!(c.port.rows("sb_event").iter().all(|e| e["subjects_json"] == "[]"));
    // a second restore writes nothing
    let lines = b.lines().len();
    let second = restore(&copy, &b, &maps);
    assert_eq!((second.events.written, second.events.existing, b.lines().len()), (0, 2, lines));
    // a picture with no file anywhere is counted missing
    let (copied, missing) = restore_attachment_files(&c.data_root(), None, &copy);
    assert_eq!((copied, missing), (0, 1));
}

#[test]
fn wp0362_sync_saves_in_chunks_with_few_requests() {
    let host = FakeHost::new();
    let summer = sid(32);
    host.subject(&summer, "person", &["Summer"]);
    for i in 0..450u32 {
        let id = format!("00000000-0000-4000-8000-00000004{i:04}");
        host.item(&id, &format!("D_media/{id}.jpg"), "fancam", seoul_ms(20251130, 0, 0), None);
        host.book(&summer, &id, &["k1"], Some(seoul_ms(20251130, 12, 0)), seoul_ms(20251210, 0, 0));
    }
    let before = host.port.requests();
    define(&host, 901, "Concert", "2025-11-30", &[&summer]);
    let placements = host.port.count("sb_placement") as u64;
    assert_eq!(placements, 450);
    let per = (host.port.requests() - before) as f64 / placements as f64;
    assert!(per <= 3.0, "{per} store requests per placement");
    let mut by_save: BTreeMap<String, usize> = BTreeMap::new();
    for k in host.lines_of(EntryKind::EventPlace) {
        *by_save.entry(k.draft.save_id.clone()).or_default() += 1;
    }
    assert_eq!(by_save.len(), 3);
    assert!(by_save.values().all(|n| *n <= 200));
    let traces = host.traces.lock().unwrap();
    assert!(traces.iter().any(|t| t["kind"] == "placement_sync" && t["phase"] == "end" && t["placements"] == 450));
    assert!(traces.iter().all(|t| !t.to_string().contains("Concert") && !t.to_string().contains("D_media")), "no names or paths in trace rows");
}
