//! WP-0362 remediation (decision mt06-defects; VV-0362-POLICY-055, VV-0362-TD-057) through the
//! command table: D5 title dates only from archiver titles; D7 a merge's Undo reverts the target's
//! added names and its copied attachment; D8 and D9 a restore brings back `def_source`,
//! `label_basis` and `offset_min`, `def_source` operator only from an operator save, the window's
//! offset only for the operator's own time; D14 a rename rewrites `named` of the event's by-date
//! placements.

mod support;

use std::collections::BTreeMap;

use serde_json::{json, Value};
use support::{define, op, seoul_ms, sid, FakeHost};
use voxvulgi_annotations::SaveContext;
use voxvulgi_calendar::plans::{empty_event, plan_event_parts, EventPart};
use voxvulgi_calendar::restore::{plan_restore_calendar, FoldedCalendar, FoldedEvent, FoldedValue, RestoreMaps};
use voxvulgi_calendar::rows::{event_id_of, list_json};
use voxvulgi_calendar::CalendarHost;
use voxvulgi_calendar_io::dispatch;
use voxvulgi_kernel::{CancelFlag, EntryKind};

fn write(host: &FakeHost, command: &str, input: Value, n: u32) -> Value {
    dispatch(host, &format!("sourcebook.calendar.{command}"), &input, Some(&op(n)), &CancelFlag::new()).unwrap()
}

fn event_row(host: &FakeHost, id: &str) -> Value {
    host.port.get("sb_event", id).unwrap()
}

/// D5: a brought-in picture (its library title is its scrape id, here one whose hex holds 420707)
/// and an archiver item whose title is its own scrape id give no title day; an archiver title does.
#[test]
fn wp0362_title_days_only_from_archiver_titles() {
    let host = FakeHost::new();
    let summer = sid(51);
    host.subject(&summer, "person", &["Summer"]);
    let brought = "00000000-0000-4000-8000-000000005101";
    let scrape = "cbeb38eb41e420707e7249eb795876a7c18642380ab1a95e374fba8caec9362a";
    host.item(brought, "D_store/x.jpg", scrape, seoul_ms(20251210, 0, 0), Some(scrape));
    host.port.put("sb_capture", &"c".repeat(64), json!({"capture_id": "c".repeat(64), "batch_id": "b".repeat(64), "item_id": brought, "scrape_id": scrape}));
    let own = "00000000-0000-4000-8000-000000005102";
    let own_hash = format!("ab250101cd{}", "e".repeat(54));
    host.item(own, "D_media/y.jpg", &own_hash, seoul_ms(20251210, 0, 0), Some(&own_hash));
    let titled = "00000000-0000-4000-8000-000000005103";
    host.item(titled, "D_media/z.jpg", "251130 summer fancam", seoul_ms(20251210, 0, 0), None);
    for id in [brought, own, titled] {
        host.book(&summer, id, &["k1"], None, seoul_ms(20251210, 0, 0));
    }
    let days = dispatch(&host, "sourcebook.calendar.unplaced.days", &json!({"subject_id": summer}), None, &CancelFlag::new()).unwrap();
    let groups: Vec<(u64, String, u64)> = days["groups"].as_array().unwrap().iter().map(|g| (g["day"].as_u64().unwrap(), g["basis"].as_str().unwrap().to_owned(), g["items"].as_u64().unwrap())).collect();
    assert_eq!(groups, vec![(20251210, "downloaded".to_owned(), 2), (20251130, "title".to_owned(), 1)], "{days}");
}

/// D7: a merge appends the source's names to the target and copies its attachment; Undo takes both
/// back and the source is active again with its attachment.
#[test]
fn wp0362_merge_undo_reverts_names_and_copied_attachment() {
    let host = FakeHost::new();
    let summer = sid(52);
    host.subject(&summer, "person", &["Summer"]);
    let m1 = define(&host, 5201, "Merge source M1", "2026-12-14", &[&summer])["event_id"].as_str().unwrap().to_owned();
    let m2 = define(&host, 5202, "Merge target M2", "2026-12-14", &[&summer])["event_id"].as_str().unwrap().to_owned();
    write(&host, "event.define", json!({"event_id": m1, "name": "Merge source M1", "other_names": ["M1 other"], "kind": "fansign",
        "when": {"start": {"value": "2026-12-14", "precision": "date"}, "end": null}, "zone": "Asia/Seoul", "venue": null, "city": "Seoul", "subject_ids": [summer]}), 5203);
    let link = write(&host, "attachment.add", json!({"event_id": m1, "link": "https://example.com/wp0362/merge/1"}), 5204);
    let before = event_row(&host, &m2);
    let merged = write(&host, "event.retire", json!({"event_id": m1, "into_event_id": m2}), 5205);
    let names = |id: &str| serde_json::from_str::<Vec<String>>(event_row(&host, id)["names_json"].as_str().unwrap()).unwrap();
    assert_eq!(names(&m2), ["Merge source M1", "M1 other"]);
    let copies: Vec<Value> = host.port.rows("sb_attachment").into_iter().filter(|a| a["event_id"] == m2.as_str()).collect();
    assert_eq!((copies.len(), copies[0]["state"].as_str()), (1, Some("active")));
    let undone = write(&host, "undo", json!({"run_id": merged["run_id"]}), 5206);
    assert_eq!(undone["skipped_changed_since"], 0, "{undone}");
    assert_eq!(event_row(&host, &m2)["names_json"], before["names_json"], "the target's names are back");
    assert_eq!(event_row(&host, &m2)["def_source"], before["def_source"], "and its definer");
    assert_eq!(host.port.get("sb_attachment", copies[0]["attachment_id"].as_str().unwrap()).unwrap()["state"], "removed", "the copy is removed");
    assert_eq!(event_row(&host, &m1)["state"], "active");
    assert_eq!(host.port.get("sb_attachment", link["attachment_id"].as_str().unwrap()).unwrap()["state"], "active");
}

/// D9: zone null keeps the offset null even with the window's offset; the operator's own zone uses
/// it, and an edit of only that offset is saved.
#[test]
fn wp0362_local_offset_only_for_own_time() {
    let host = FakeHost::new();
    let summer = sid(53);
    host.subject(&summer, "person", &["Summer"]);
    let when = json!({"start": {"value": "2026-12-14T19:00", "precision": "minute"}, "end": null});
    let defined = |zone: Value, offset: i64, n: u32, id: Value| write(&host, "event.define", json!({"event_id": id, "name": "Timed", "other_names": [], "kind": "concert",
        "when": when, "local_offset_min": offset, "zone": zone, "venue": null, "city": null, "subject_ids": [summer]}), n);
    let no_zone = defined(Value::Null, 60, 5301, Value::Null)["event_id"].as_str().unwrap().to_owned();
    assert_eq!((event_row(&host, &no_zone)["offset_min"].clone(), event_row(&host, &no_zone)["start_ms"].clone()), (Value::Null, Value::Null), "default zone assumed");
    let own = defined(json!("Europe/Brussels"), 60, 5302, Value::Null)["event_id"].as_str().unwrap().to_owned();
    assert_eq!(event_row(&host, &own)["offset_min"], 60);
    assert_eq!(event_row(&host, &own)["start_ms"], voxvulgi_kernel::when::epoch_ms_of(20261214, 19 * 60, 60));
    let rev = event_row(&host, &own)["rev"].as_u64().unwrap();
    let again = defined(json!("Europe/Brussels"), 120, 5303, json!(own));
    assert_eq!((again["rev"].as_u64(), event_row(&host, &own)["offset_min"].as_i64()), (Some(rev + 1), Some(120)), "an offset-only edit is saved");
    let seoul = defined(json!("Asia/Seoul"), 60, 5304, Value::Null)["event_id"].as_str().unwrap().to_owned();
    assert_eq!(event_row(&host, &seoul)["offset_min"], 540, "a fixed zone wins over the window's offset");
}

/// The journal of `host` folded per event (last line per kind), as the journal's fold does.
fn folded_events(host: &FakeHost) -> FoldedCalendar {
    let mut out = FoldedCalendar::default();
    for k in host.lines() {
        let d = &k.draft;
        let Some(id) = d.key.get("event_id").and_then(Value::as_str) else { continue };
        let value = Some(FoldedValue { seq: k.seq, rev: d.rev, save_id: d.save_id.clone(), after: d.after.clone() });
        let e = out.events.entry(id.to_owned()).or_insert_with(|| FoldedEvent { event_id: id.to_owned(), ..Default::default() });
        match d.kind {
            EntryKind::EventDef => e.def = value,
            EntryKind::EventOrigin => e.origin = value,
            EntryKind::EventConfirm => e.confirm = value,
            EntryKind::EventState => e.state = value,
            _ => {}
        }
    }
    out
}

fn ctx(n: u32) -> SaveContext {
    SaveContext { save_id: format!("7f1c1a52-8c33-4d47-9a2b-{n:012}"), op_id: op(n), op_hash: "a".repeat(64), actor: "operator".into(), actor_verified: true, at_ms: 1 }
}

/// D8 and D9: after a restore every field the event page shows is equal: an import event changed
/// twice by the old list stays the import's (rev 2 is not an operator save), an import event the
/// operator edited is the operator's, a notes event the notes', typed-in events keep basis
/// operator, and offsets (own time, fixed zone, none) come back.
#[test]
fn wp0362_restore_keeps_definer_basis_and_offset() {
    let a = FakeHost::new();
    let summer = sid(54);
    a.subject(&summer, "person", &["Summer"]);
    let job = |n: u32, venue: &str| voxvulgi_calendar::EventRow {
        event_id: event_id_of(&format!("job\ntask_d8\nevt_{n}")), origin: "job".into(), import_id: Some("c".repeat(64)), name: format!("Fansign {n}"), names_json: "[]".into(),
        kind: "fansign".into(), when_json: json!({"start": {"value": "2026-11-0".to_owned() + &n.to_string(), "precision": "date"}, "end": null}).to_string(),
        precision: "date".into(), earliest_day: 20261100 + n, latest_day: 20261100 + n, sort_day: 20261100 + n, venue: Some(venue.into()),
        label_basis: Some("authority".into()), subjects_json: list_json(std::slice::from_ref(&summer)), ..empty_event()
    };
    let saved = |rows: Vec<voxvulgi_calendar::EventRow>, source: &str, n: u32| {
        a.save("t", &op(n), 1, &CancelFlag::new(), &mut || plan_event_parts(a.port(), &rows, &[EventPart::Def], source, &ctx(n))).unwrap();
    };
    saved(vec![job(1, "Hall"), job(2, "Hall")], "import", 5401);
    saved(vec![job(1, "Hall B")], "import", 5402);
    let vault = voxvulgi_calendar::EventRow { event_id: event_id_of("vault\nocc-1"), origin: "vault".into(), label_basis: Some("vault".into()), vault_status: Some("confirmed".into()), ..job(3, "Arena") };
    saved(vec![vault.clone()], "vault", 5403);
    let edited = job(2, "Hall");
    write(&a, "event.define", json!({"event_id": edited.event_id, "name": "Fansign 2 (edited)", "other_names": [], "kind": "fansign",
        "when": {"start": {"value": "2026-11-02", "precision": "date"}, "end": null}, "zone": null, "venue": "Hall", "city": null, "subject_ids": [summer]}), 5404);
    let typed = define(&a, 5405, "Typed in", "2026-12-14", &[&summer])["event_id"].as_str().unwrap().to_owned();
    let own = write(&a, "event.define", json!({"event_id": null, "name": "Own time", "other_names": [], "kind": "concert",
        "when": {"start": {"value": "2026-12-15T19:00", "precision": "minute"}, "end": null}, "local_offset_min": 60, "zone": "Europe/Brussels", "venue": null, "city": null, "subject_ids": [summer]}), 5406)["event_id"].as_str().unwrap().to_owned();
    let expect: BTreeMap<String, (&str, Option<&str>)> = [
        (job(1, "").event_id, ("import", Some("authority"))), (edited.event_id.clone(), ("operator", Some("authority"))), (vault.event_id.clone(), ("vault", Some("vault"))),
        (typed.clone(), ("operator", Some("operator"))), (own.clone(), ("operator", Some("operator"))),
    ].into_iter().collect();
    for (id, (source, basis)) in &expect {
        assert_eq!((event_row(&a, id)["def_source"].as_str(), event_row(&a, id)["label_basis"].as_str()), (Some(*source), *basis), "A {id}");
    }
    assert_eq!(event_row(&a, &job(1, "").event_id)["rev"], 2, "changed by the old list twice");
    let b = FakeHost::new();
    b.subject(&summer, "person", &["Summer"]);
    let mut maps = RestoreMaps::default();
    maps.subjects.insert(summer.clone(), summer.clone());
    let copy = folded_events(&a);
    for (n, chunk) in copy.chunks().iter().enumerate() {
        b.save("restore", &op(5500 + n as u32), chunk.len(), &CancelFlag::new(), &mut || Ok(plan_restore_calendar(b.port(), chunk, &maps, &ctx(5500 + n as u32))?.0)).unwrap();
    }
    let fields = ["def_source", "label_basis", "offset_min", "start_ms", "zone", "name", "names_json", "when_json", "venue", "confirm_state", "state"];
    for id in expect.keys() {
        for f in fields {
            assert_eq!(event_row(&b, id)[f], event_row(&a, id)[f], "{f} of {id}");
        }
        let get = |h: &FakeHost| dispatch(h, "sourcebook.calendar.event.get", &json!({"event_id": id}), None, &CancelFlag::new()).unwrap();
        let (ga, gb) = (get(&a), get(&b));
        for f in ["field_edited_by_operator", "label_basis", "offset_min", "start_ms"] {
            assert_eq!(gb[f], ga[f], "event page {f} of {id}");
        }
    }
    assert_eq!(event_row(&b, &own)["offset_min"], 60);
    // an import event changed twice by the old list is not shown as edited by the operator after the restore
    assert_eq!(dispatch(&b, "sourcebook.calendar.event.get", &json!({"event_id": job(1, "").event_id}), None, &CancelFlag::new()).unwrap()["field_edited_by_operator"], false);
}

/// D14: renaming an event rewrites `named` of its by-date placements, so Confirm N counts the
/// current names.
#[test]
fn wp0362_rename_rewrites_named() {
    let host = FakeHost::new();
    let summer = sid(55);
    host.subject(&summer, "person", &["Summer"]);
    let item = "00000000-0000-4000-8000-000000005501";
    host.item(item, "D_media/a.jpg", "summer double window fancam", seoul_ms(20251130, 12, 0), None);
    host.book(&summer, item, &["k1"], Some(seoul_ms(20251130, 12, 0)), seoul_ms(20251210, 0, 0));
    let event = define(&host, 5501, "Fansign", "2025-11-30", &[&summer])["event_id"].as_str().unwrap().to_owned();
    let named = || host.port.rows("sb_placement").iter().find(|p| p["item_id"] == item).map(|p| (p["state"].clone(), p["named"].clone()));
    assert_eq!(named(), Some((json!("by_date"), json!(false))));
    write(&host, "event.define", json!({"event_id": event, "name": "double window", "other_names": [], "kind": "fansign",
        "when": {"start": {"value": "2025-11-30", "precision": "date"}, "end": null}, "zone": "Asia/Seoul", "venue": null, "city": null, "subject_ids": [summer]}), 5502);
    assert_eq!(named(), Some((json!("by_date"), json!(true))), "the new name is named");
    let page = dispatch(&host, "sourcebook.calendar.event.get", &json!({"event_id": event}), None, &CancelFlag::new()).unwrap();
    assert_eq!(page["by_date_named"], 1);
    let confirmed = write(&host, "placement.set", json!({"event_id": event, "action": "confirm_named"}), 5503);
    assert_eq!(confirmed["changed"], 1);
    assert_eq!(host.lines_of(EntryKind::EventPlace).len(), 3, "by date, renamed, confirmed");
}
