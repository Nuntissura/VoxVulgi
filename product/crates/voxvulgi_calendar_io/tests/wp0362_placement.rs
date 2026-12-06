//! WP-0362 (VV-0362-TD-027 to TD-032, TD-035; A19 to A25; the by-date table and the title rule are
//! in voxvulgi_calendar's tests): no placement on an unconfirmed or retired event over every journal
//! order, unlink and relink through sync, "Confirm N" by the title rule, "Yes" and "Not this event",
//! one-click place with Confirm and place, nearest events, attach from batch, delete and merge with
//! Undo, No event yet groups, item events, gallery marks and filters.

mod support;

use std::collections::BTreeMap;

use serde_json::{json, Value};
use support::{define, op, seoul_ms, sid, FakeHost};
use voxvulgi_calendar::shelf::nearest;
use voxvulgi_calendar_io::dispatch;
use voxvulgi_kernel::{CancelFlag, EntryKind};

/// A subject Summer with a book of items uploaded around one confirmed event.
fn book_host(n: u32) -> (FakeHost, String) {
    let host = FakeHost::new();
    let summer = sid(n);
    host.subject(&summer, "person", &["Summer"]);
    for (i, day) in [20251130u32, 20251201, 20251202, 20251203].iter().enumerate() {
        let id = format!("00000000-0000-4000-8000-0000000000{i:02}");
        host.item(&id, &format!("D_media/{id}.mp4"), &format!("MMA red carpet summer {i}"), seoul_ms(*day, 12, 0), None);
        host.book(&summer, &id, &["k1", "k2"][..(1 + i % 2)], Some(seoul_ms(*day, 12, 0)), seoul_ms(20251210, 0, 0));
    }
    (host, summer)
}

fn placements(host: &FakeHost) -> BTreeMap<String, (String, String)> {
    host.port.rows("sb_placement").iter().map(|p| (p["item_id"].as_str().unwrap().to_owned(), (p["state"].as_str().unwrap().to_owned(), p["event_id"].as_str().unwrap().to_owned()))).collect()
}

fn write(host: &FakeHost, command: &str, input: Value, n: u32) -> Value {
    dispatch(host, &format!("sourcebook.calendar.{command}"), &input, Some(&op(n)), &CancelFlag::new()).unwrap()
}

#[test]
fn wp0362_sync_unlink_relink_and_confirm() {
    let (host, summer) = book_host(11);
    let answer = define(&host, 101, "MMA red carpet", "2025-11-30", &[&summer]);
    let event = answer["event_id"].as_str().unwrap().to_owned();
    assert_eq!(answer["sync_run_ids"].as_array().unwrap().len(), 1, "a confirmed event of the subject starts a sync");
    let placed = placements(&host);
    assert_eq!(placed.len(), 3, "the day, +1 and +2; not +3");
    assert!(placed.values().all(|(s, e)| s == "by_date" && *e == event));
    assert!(host.port.rows("sb_placement").iter().all(|p| p["named"] == true), "the titles name the event");
    // "Confirm 3" by the title rule, then reject one: never added again by sync
    let confirmed = write(&host, "placement.set", json!({"event_id": event, "action": "confirm_named"}), 102);
    assert_eq!((confirmed["changed"].as_u64(), confirmed["run_id"].as_str()), (Some(3), Some(op(102).as_str())));
    let first = "00000000-0000-4000-8000-000000000000".to_owned();
    write(&host, "placement.set", json!({"event_id": event, "action": "reject", "item_ids": [first]}), 103);
    write(&host, "sync", json!({"subject_id": summer}), 104);
    assert_eq!(placements(&host)[&first].0, "rejected");
    // unlink: an item still in the book through another source keeps its placement; one that left
    // the book loses only its by-date placement (confirmed ones stay)
    write(&host, "placement.set", json!({"event_id": event, "action": "remove", "item_ids": [first]}), 105);
    let mut book = host.port.get("sb_book_item", &format!("{summer}.00000000-0000-4000-8000-000000000002")).unwrap();
    book["in_book"] = json!(false);
    host.port.put("sb_book_item", &format!("{summer}.00000000-0000-4000-8000-000000000002"), book.clone());
    write(&host, "sync", json!({"subject_id": summer}), 106);
    assert_eq!(placements(&host)["00000000-0000-4000-8000-000000000002"].0, "confirmed", "confirmed placements stay");
    // unconfirming withdraws by-date placements only; Undo brings them back
    write(&host, "event.confirm", json!({"event_ids": [event], "confirmed": true}), 107);
    let second = define(&host, 108, "Airport", "2025-12-05", &[&summer]);
    let airport = second["event_id"].as_str().unwrap().to_owned();
    host.item("00000000-0000-4000-8000-000000000099", "D_media/x.jpg", "airport", seoul_ms(20251205, 9, 0), None);
    host.book(&summer, "00000000-0000-4000-8000-000000000099", &["k1"], Some(seoul_ms(20251205, 9, 0)), seoul_ms(20251210, 0, 0));
    write(&host, "sync", json!({"subject_id": summer}), 109);
    assert_eq!(placements(&host)["00000000-0000-4000-8000-000000000099"], ("by_date".into(), airport.clone()));
    let unconfirm = write(&host, "event.confirm", json!({"event_ids": [airport], "confirmed": false}), 110);
    assert_eq!(placements(&host)["00000000-0000-4000-8000-000000000099"].0, "withdrawn");
    let undone = write(&host, "undo", json!({"run_id": unconfirm["run_id"]}), 111);
    assert_eq!(undone["skipped_changed_since"], 0);
    assert_eq!(placements(&host)["00000000-0000-4000-8000-000000000099"].0, "by_date");
    // relink: the item back in the book gets its by-date placement again from sync
    book["in_book"] = json!(true);
    host.port.put("sb_book_item", &format!("{summer}.00000000-0000-4000-8000-000000000002"), book);
    write(&host, "sync", json!({"subject_id": summer}), 112);
    assert_no_by_date_on_candidates(&host);
}

/// After every step: no by-date placement on an unconfirmed or retired event, in the store and over
/// every journal order (the last confirm line of the event says confirmed).
fn assert_no_by_date_on_candidates(host: &FakeHost) {
    for p in host.port.rows("sb_placement").iter().filter(|p| p["state"] == "by_date") {
        let e = host.port.get("sb_event", p["event_id"].as_str().unwrap()).unwrap();
        assert!(e["confirm_state"] == "confirmed" && e["state"] == "active", "{p} on {e}");
    }
    let mut confirmed: BTreeMap<String, bool> = BTreeMap::new();
    let mut active: BTreeMap<String, bool> = BTreeMap::new();
    for line in host.lines() {
        let event = line.draft.key.get("event_id").and_then(Value::as_str).unwrap_or_default().to_owned();
        match line.draft.kind {
            EntryKind::EventConfirm => {
                confirmed.insert(event, line.draft.after["confirmed"] == true);
            }
            EntryKind::EventState => {
                active.insert(event, line.draft.after["state"] == "active");
            }
            EntryKind::EventPlace if line.draft.after["state"] == "by_date" => {
                assert_eq!(confirmed.get(&event), Some(&true), "line {} places on an unconfirmed event", line.seq);
                assert_eq!(active.get(&event), Some(&true), "line {} places on a retired event", line.seq);
            }
            _ => {}
        }
    }
}

#[test]
fn wp0362_place_on_unconfirmed_confirms_first_and_retire() {
    let (host, summer) = book_host(12);
    let event = define(&host, 201, "MMA red carpet", "2025-11-30", &[&summer])["event_id"].as_str().unwrap().to_owned();
    let other = define(&host, 202, "Showcase", "2025-12-20", &[&summer])["event_id"].as_str().unwrap().to_owned();
    write(&host, "event.confirm", json!({"event_ids": [other], "confirmed": false}), 203);
    let item = "00000000-0000-4000-8000-000000000003";
    let refused = dispatch(&host, "sourcebook.calendar.placement.set", &json!({"event_id": other, "action": "place", "item_ids": [item]}), Some(&op(204)), &CancelFlag::new()).unwrap_err();
    assert!(refused.message.contains("confirm it first"));
    let lines = host.lines().len();
    let placed = write(&host, "placement.set", json!({"event_id": other, "action": "place", "item_ids": [item], "confirm_event": true}), 205);
    assert_eq!((placed["event_confirmed"].as_bool(), placed["changed"].as_u64()), (Some(true), Some(1)));
    let kinds: Vec<EntryKind> = host.lines()[lines..].iter().map(|k| k.draft.kind).collect();
    assert_eq!(kinds, [EntryKind::EventConfirm, EntryKind::EventPlace], "the event is confirmed before the placement");
    // delete: by-date placements withdrawn, the event leaves every read; Undo brings it back
    let retired = write(&host, "event.retire", json!({"event_id": event, "into_event_id": null}), 206);
    assert_eq!(host.port.get("sb_event", &event).unwrap()["state"], "deleted");
    assert!(host.port.rows("sb_placement").iter().filter(|p| p["event_id"] == event.as_str()).all(|p| p["state"] != "by_date"));
    let near = nearest(&host.port, Some(&summer), &[20251130]).unwrap();
    assert!(near[&20251130].iter().all(|n| n.event_id != event), "a retired event is never a nearest event");
    let filter = voxvulgi_calendar::reads::EventFilter { event_id: Some(event.clone()), ..Default::default() };
    assert_eq!(voxvulgi_calendar::reads::filter_items(&host.port, &filter).unwrap(), Some(vec![]));
    assert_eq!(voxvulgi_calendar::reads::filter_label(&host.port, &filter).unwrap().as_deref(), Some("(no longer listed)"));
    write(&host, "undo", json!({"run_id": retired["run_id"]}), 207);
    assert_eq!(host.port.get("sb_event", &event).unwrap()["state"], "active");
    // merge: names joined, placements moved (how merged), attachments moved, source merged
    write(&host, "attachment.add", json!({"event_id": event, "link": "https://example.org/poster"}), 208);
    let merged = write(&host, "event.retire", json!({"event_id": event, "into_event_id": other}), 209);
    assert_eq!(host.run(merged["run_id"].as_str().unwrap()).unwrap()["state"], "merged");
    let source = host.port.get("sb_event", &event).unwrap();
    assert_eq!((source["state"].as_str(), source["merged_into"].as_str()), (Some("merged"), Some(other.as_str())));
    let target = host.port.get("sb_event", &other).unwrap();
    assert!(target["names_json"].as_str().unwrap().contains("MMA red carpet"));
    assert!(host.port.rows("sb_placement").iter().any(|p| p["event_id"] == other.as_str() && p["how"] == "merged"));
    assert!(host.port.rows("sb_attachment").iter().any(|a| a["event_id"] == other.as_str() && a["state"] == "active"));
    assert_no_by_date_on_candidates(&host);
}

#[test]
fn wp0362_attach_from_batch_counts_rerun_and_undo() {
    let host = FakeHost::new();
    let summer = sid(13);
    host.subject(&summer, "person", &["Summer"]);
    let batch = "b".repeat(64);
    let mut n = 0;
    let mut capture = |day: u32, lane: &str, label: &str| {
        n += 1;
        let item = format!("00000000-0000-4000-8000-{n:012}");
        host.item(&item, &format!("D_store/{n}.jpg"), &"a".repeat(64), seoul_ms(20260101, 0, 0), Some(&format!("{n:064}")));
        let capture_id = format!("{n:064x}");
        host.port.put("sb_capture", &capture_id, json!({"capture_id": capture_id, "batch_id": batch, "scrape_id": format!("{n:064}"), "item_id": item, "lane": lane, "lanes": [lane],
            "claim_day": day, "claim_day_basis": "seed", "claims_json": format!("[{{\"ledger\":\"media_items\",\"line\":1,\"source\":{{\"event_label\":\"{label}\"}}}}]"), "rev": 1}));
        item
    };
    for _ in 0..3 {
        capture(20251130, "kept", "MMA red carpet");
    }
    capture(20251130, "small", "other");
    let rejected_lane = capture(20251130, "rejects", "x");
    capture(20251205, "kept", "x");
    capture(20251205, "kept", "x");
    capture(20251220, "kept", "x");
    capture(0, "kept", "x");
    let hidden = capture(20251130, "kept", "x");
    host.port.put("sb_item", &hidden, json!({"item_id": hidden, "hidden_everywhere": true, "removed": false, "rev": 2}));
    let mma = define(&host, 301, "MMA red carpet", "2025-11-30", &[&summer])["event_id"].as_str().unwrap().to_owned();
    let airport = define(&host, 302, "Airport", "2025-12-05", &[&summer])["event_id"].as_str().unwrap().to_owned();
    write(&host, "event.confirm", json!({"event_ids": [airport], "confirmed": false}), 303);
    let preview = dispatch(&host, "sourcebook.calendar.attach_batch.preview", &json!({"batch_id": batch, "subject_id": summer}), None, &CancelFlag::new()).unwrap();
    assert_eq!(
        (preview["days_one_event"].as_u64(), preview["pictures_to_place"].as_u64(), preview["days_no_event"].as_u64(), preview["pictures_no_event"].as_u64(), preview["pictures_no_day"].as_u64(), preview["already_placed"].as_u64()),
        (Some(1), Some(4), Some(1), Some(1), Some(1), Some(0))
    );
    assert_eq!(preview["days_unconfirmed_only"], json!([{"day": 20251205, "event_id": airport, "name": "Airport", "pictures": 2}]));
    let started = write(&host, "attach_batch.start", json!({"batch_id": batch, "subject_id": summer, "preview_hash": preview["preview_hash"]}), 304);
    let report = host.run(started["run_id"].as_str().unwrap()).unwrap();
    assert_eq!(report["placed"], 4);
    let rows = host.port.rows("sb_placement");
    assert!(rows.iter().all(|p| p["how"] == "old_list" && p["state"] == "by_date" && p["event_id"] == mma.as_str() && p["batch_id"] == batch.as_str()));
    assert_eq!(rows.iter().filter(|p| p["named"] == true).count(), 3, "named from the claims' labels");
    assert!(!rows.iter().any(|p| p["item_id"] == rejected_lane.as_str() || p["item_id"] == hidden.as_str()));
    // a rerun with nothing changed writes nothing; after confirming Airport it adds that day only
    let again = dispatch(&host, "sourcebook.calendar.attach_batch.preview", &json!({"batch_id": batch, "subject_id": summer}), None, &CancelFlag::new()).unwrap();
    assert_eq!((again["pictures_to_place"].as_u64(), again["already_placed"].as_u64()), (Some(0), Some(4)));
    write(&host, "event.confirm", json!({"event_ids": [airport], "confirmed": true}), 305);
    let third = dispatch(&host, "sourcebook.calendar.attach_batch.preview", &json!({"batch_id": batch, "subject_id": summer}), None, &CancelFlag::new()).unwrap();
    assert_eq!(third["pictures_to_place"], 2);
    let second = write(&host, "attach_batch.start", json!({"batch_id": batch, "subject_id": summer, "preview_hash": third["preview_hash"]}), 306);
    assert_eq!(host.run(second["run_id"].as_str().unwrap()).unwrap()["placed"], 2);
    // a stale preview hash is refused; Undo withdraws the run's placements
    let stale = dispatch(&host, "sourcebook.calendar.attach_batch.start", &json!({"batch_id": batch, "subject_id": summer, "preview_hash": third["preview_hash"]}), Some(&op(307)), &CancelFlag::new()).unwrap();
    assert!(host.run(stale["run_id"].as_str().unwrap()).is_err());
    write(&host, "undo", json!({"run_id": second["run_id"]}), 308);
    assert_eq!(host.port.rows("sb_placement").iter().filter(|p| p["state"] == "withdrawn").count(), 2);
    let after_undo = dispatch(&host, "sourcebook.calendar.attach_batch.preview", &json!({"batch_id": batch, "subject_id": summer}), None, &CancelFlag::new()).unwrap();
    assert_eq!(after_undo["pictures_to_place"], 0, "withdrawn placements are never added again");
    assert_no_by_date_on_candidates(&host);
}

#[test]
fn wp0362_no_event_yet_groups_and_one_click() {
    let host = FakeHost::new();
    let summer = sid(14);
    host.subject(&summer, "person", &["Summer"]);
    let add = |id: &str, title: &str, upload: Option<i64>, created: i64| {
        host.item(id, &format!("D_media/{id}.mp4"), title, created, None);
        host.book(&summer, id, &["k1"], upload, created);
    };
    add("00000000-0000-4000-8000-000000000001", "x", Some(seoul_ms(20251130, 12, 0)), seoul_ms(20251210, 0, 0));
    add("00000000-0000-4000-8000-000000000002", "241130 fancam", None, seoul_ms(20251210, 0, 0));
    add("00000000-0000-4000-8000-000000000003", "241130 again", None, seoul_ms(20251210, 0, 0));
    add("00000000-0000-4000-8000-000000000004", "plain", None, seoul_ms(20251210, 1, 0));
    let event = define(&host, 401, "Fan meeting", "2024-11-28", &[&summer])["event_id"].as_str().unwrap().to_owned();
    write(&host, "event.confirm", json!({"event_ids": [event], "confirmed": false}), 402);
    let days = dispatch(&host, "sourcebook.calendar.unplaced.days", &json!({"subject_id": summer}), None, &CancelFlag::new()).unwrap();
    let groups: Vec<(u64, String, u64)> = days["groups"].as_array().unwrap().iter().map(|g| (g["day"].as_u64().unwrap(), g["basis"].as_str().unwrap().to_owned(), g["items"].as_u64().unwrap())).collect();
    assert_eq!(groups, [(20251210, "downloaded".into(), 1), (20251130, "uploaded".into(), 1), (20241130, "title".into(), 2)]);
    let title_group = &days["groups"][2];
    assert_eq!(title_group["nearest"][0]["event_id"], event.as_str(), "the nearest earlier event within 7 days");
    assert_eq!(title_group["nearest"][0]["confirm_state"], "unconfirmed");
    let page = dispatch(&host, "sourcebook.calendar.unplaced.page", &json!({"subject_id": summer, "day": 20241130, "basis": "title", "limit": 1}), None, &CancelFlag::new()).unwrap();
    assert_eq!((page["rows"].as_array().unwrap().len(), page["next"].as_str()), (1, Some("00000000-0000-4000-8000-000000000002")));
    assert_eq!(page["rows"][0]["kind"], "video");
    // one click: Confirm and place the group
    let placed = write(&host, "placement.set", json!({"event_id": event, "action": "place", "book_day": {"subject_id": summer, "day": 20241130, "basis": "title"}, "confirm_event": true}), 403);
    assert_eq!((placed["changed"].as_u64(), placed["event_confirmed"].as_bool()), (Some(2), Some(true)));
    let after = dispatch(&host, "sourcebook.calendar.unplaced.days", &json!({"subject_id": summer}), None, &CancelFlag::new()).unwrap();
    assert_eq!(after["groups"].as_array().unwrap().len(), 2);
    // item.get's events and the gallery marks
    let events = voxvulgi_calendar::reads::item_events(&host.port, "00000000-0000-4000-8000-000000000002").unwrap();
    assert_eq!((events[0]["state"].as_str(), events[0]["how"].as_str(), events[0]["basis_text"].as_str()), (Some("confirmed"), Some("operator"), Some("placed by you")));
    let marks = voxvulgi_calendar::reads::event_marks(&host.port, &["00000000-0000-4000-8000-000000000003".into()]).unwrap();
    assert_eq!(marks["00000000-0000-4000-8000-000000000003"]["name"], "Fan meeting");
    // the gallery filter by date range and place
    let filter = |from: u32, to: u32, place: Option<&str>| voxvulgi_calendar::reads::filter_items(&host.port, &voxvulgi_calendar::reads::EventFilter { event_id: None, from_day: Some(from), to_day: Some(to), place: place.map(str::to_owned) }).unwrap().unwrap();
    assert_eq!(filter(20241101, 20241130, None).len(), 2);
    assert_eq!(filter(20241201, 20241231, None).len(), 0);
    assert_eq!(filter(20240101, 20251231, Some("seoul")).len(), 2);
    assert_eq!(filter(20240101, 20251231, Some("busan")).len(), 0);
    assert_eq!(voxvulgi_calendar::reads::filter_items(&host.port, &Default::default()).unwrap(), None, "an empty filter is no filter");
}

/// A11 (MT-02 remediation; D12): a page is 6 store requests here (the store's counts, read beside
/// the rest, the first coming day, one keyset walk, the walked confirmed events' placed counts, page
/// details, tiles and names in one part: fewer than `READ_CHUNK` items) and the strip 1,
/// with every answer field from the placed counts, flags and attachments.
#[test]
fn wp0362_page_and_strip_requests_and_answers() {
    // Subject 16: subject 14 is another test's, and the placement sync's single flight is per subject in the process.
    let (host, summer) = book_host(16);
    let mma = define(&host, 501, "MMA red carpet", "2025-11-30", &[&summer])["event_id"].as_str().unwrap().to_owned();
    define(&host, 502, "Airport", "2025-12-05", &[&summer]);
    host.port.put("sb_item", "00000000-0000-4000-8000-000000000001", json!({"item_id": "00000000-0000-4000-8000-000000000001", "hidden_everywhere": true, "removed": false, "rev": 1}));
    host.port.put("sb_attachment", "a1", json!({"attachment_id": "a1", "event_id": mma, "state": "active"}));
    host.port.put("sb_attachment", "a2", json!({"attachment_id": "a2", "event_id": mma, "state": "removed"}));
    for subject in [Some(summer.clone()), None] {
        let req = voxvulgi_calendar::reads::PageRequest { subject_id: subject.clone(), show_all: false, today: 20251210, cursor: None, around_day: None, limit: None };
        let before = host.port.requests();
        let page = voxvulgi_calendar::reads::calendar_page(&host.port, &req).unwrap();
        assert_eq!(host.port.requests() - before, 6, "{subject:?}");
        let rows = page["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 1, "Airport has no placed item and is past: held back");
        assert_eq!(page["held_back"]["no_pictures"], 1);
        let row = &rows[0];
        assert_eq!((row["event_id"].as_str(), row["name"].as_str(), row["day_text"].as_str()), (Some(mma.as_str()), Some("MMA red carpet"), Some("Sun 30 Nov 2025")));
        assert_eq!((row["videos"].as_u64(), row["hidden"].as_u64(), row["by_date"].as_u64(), row["by_date_named"].as_u64()), (Some(2), Some(1), Some(3), Some(3)));
        assert_eq!((row["tiles"].as_array().unwrap().len(), row["attachments"].as_u64()), (2, Some(1)));
        assert!(row["tiles"].as_array().unwrap().iter().all(|t| t["item_id"] != "00000000-0000-4000-8000-000000000001"), "tiles exclude hidden items");
        assert_eq!(row["subjects"], json!([{"subject_id": summer, "name": "Summer", "listed": true}]));
        let before = host.port.requests();
        let strip = voxvulgi_calendar::reads::strip(&host.port, &voxvulgi_calendar::reads::StripRequest { subject_id: subject.clone(), show_all: true, today: 20251210 }).unwrap();
        assert_eq!(host.port.requests() - before, 1, "{subject:?}");
        let months = &strip["years"][0]["months"];
        assert_eq!((strip["years"][0]["year"].as_u64(), months[10]["events"].as_u64(), months[10]["pictures"].as_u64(), months[10]["size"].as_u64()), (Some(2025), Some(1), Some(3), Some(1)));
        assert_eq!((months[11]["events"].as_u64(), months[11]["pictures"].as_u64(), months[11]["upcoming"].as_bool()), (Some(1), Some(0), Some(false)));
    }
    let got = dispatch(&host, "sourcebook.calendar.event.get", &json!({"event_id": mma}), None, &CancelFlag::new()).unwrap();
    assert_eq!((got["hidden"].as_u64(), got["by_date"].as_u64(), got["name"].as_str()), (Some(1), Some(3), Some("MMA red carpet")));
}

/// D12 round 2 (VV-0362-TD-042: reads run at most 2 at once): one page of 1,100 placed pictures
/// keeps at most 2 store reads in flight (the counts beside the rows path, then the item reads in 2
/// parts), each read held 5 ms so reads that could overlap do.
#[test]
fn wp0362_page_keeps_at_most_two_reads_in_flight() {
    let host = FakeHost::new();
    let summer = sid(17);
    host.subject(&summer, "person", &["Summer"]);
    let event = define(&host, 701, "Fan meeting", "2025-11-30", &[&summer])["event_id"].as_str().unwrap().to_owned();
    for i in 0..1_100 {
        let id = format!("00000000-0000-4000-9000-{i:012}");
        host.item(&id, &format!("D_media/{id}.jpg"), "picture", seoul_ms(20251130, 12, 0), None);
        host.port.put("sb_placement", &format!("{event}.{id}"), json!({"event_id": event, "item_id": id, "state": "confirmed", "how": "operator", "named": false, "rev": 1}));
    }
    host.port.read_pause_ms.store(5, std::sync::atomic::Ordering::SeqCst);
    for subject in [Some(summer.clone()), None] {
        host.port.peak_in_flight.store(0, std::sync::atomic::Ordering::SeqCst);
        let req = voxvulgi_calendar::reads::PageRequest { subject_id: subject.clone(), show_all: true, today: 20251210, cursor: None, around_day: None, limit: Some(50) };
        let page = voxvulgi_calendar::reads::calendar_page(&host.port, &req).unwrap();
        assert_eq!((page["rows"][0]["event_id"].as_str(), page["rows"][0]["pictures"].as_u64()), (Some(event.as_str()), Some(1_100)), "{subject:?}");
        assert_eq!(host.port.peak_in_flight.load(std::sync::atomic::Ordering::SeqCst), 2, "{subject:?}: at most 2 reads at once, and the page does overlap 2");
        assert_eq!(host.port.in_flight.load(std::sync::atomic::Ordering::SeqCst), 0);
    }
}