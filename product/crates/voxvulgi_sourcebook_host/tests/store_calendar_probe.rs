//! WP-0362 MT-04 typed-strings probe and per-kind read-back on the pinned server (A09, A28;
//! decisions typed-strings, repair; lead decision mt03-points item 3). `voxvulgi_calendar`'s
//! planners run through the product's save sequence (`run_save`, the process-wide save gate, the
//! host's store over `/rpc` and its safety copy), so rows and journal lines are the ones the commands
//! write:
//! - A09: every free-text field of the seven tables is written with each risky shape of decision
//!   typed-strings and read back equal through the crate's row readers, and `type::of` of every text
//!   field is `string` (no datetime, record or uuid); subject and item ids read back as lowercase
//!   hyphenated strings. With `WP0362_PROBE_OUT` set the reads go to that file (wp_runs/WP-0362/mt04/).
//! - A28: each of the eight kinds' lines and rows is checked by sourcebook's repair and Check now:
//!   a restart after each action group voids and repairs 0 lines and Check now is equal; a planted
//!   difference in a row is reported.

mod archiver_fixture;
mod calendar_fixture;
mod store_harness;

use std::collections::BTreeMap;
use std::sync::Arc;

use calendar_fixture::{ctx, event, save_plan, shapes, win, UUID};
use serde_json::{json, Value};
use store_harness::Rig;
use voxvulgi_annotations::ItemIdentity;
use voxvulgi_calendar::plans::{
    empty_event, new_placement, plan_attachment, plan_event_confirm, plan_event_define, plan_event_origin, plan_event_state, plan_import_record,
    plan_placements, plan_vault_links, PlacementWant,
};
use voxvulgi_calendar::rows::{
    attachment_id_of, attachment_rows, event_rows, event_subject_key, event_subject_rows, import_id_of, import_rows, list_json, origin_rows,
    placement_key, placement_rows, vault_link_rows,
};
use voxvulgi_calendar::{AttachmentRow, ImportRow, OriginRow, VaultLinkRow};
use voxvulgi_kernel::EntryKind;
use voxvulgi_sourcebook_host::Host;

const ITEM_HEX: &str = "item-wp0362-probe-0001";

fn origin(event_id: &str, text: &str) -> OriginRow {
    OriginRow {
        event_id: event_id.into(), origin_key: format!("quick\n{text}"), import_id: None, label_basis: Some("operator".into()), folded: false,
        raw_json: list_json(&[text.to_owned()]), source_label: text.into(), rows: 1, truncated: false, rev: 0, field_save: BTreeMap::new(),
        last_op_id: None, last_op_hash: None,
    }
}

fn attachment(event_id: &str, link: &str) -> AttachmentRow {
    AttachmentRow {
        attachment_id: attachment_id_of(event_id, link), event_id: event_id.into(), kind: "link".into(), link: Some(link.into()), scrape_id: None,
        file_type: None, size: None, state: "active".into(), added_at_ms: 1_765_000_000_000, rev: 0, field_save: BTreeMap::new(), last_op_id: None,
        last_op_hash: None, actor: None, created_at_ms: 0, updated_at_ms: 0,
    }
}

fn import(task_id: &str, label: &str) -> ImportRow {
    ImportRow {
        import_id: import_id_of(task_id), label: label.into(), task_id: task_id.into(), files_json: list_json(&[label.to_owned()]), subject_id: Some(UUID.into()),
        counts_json: json!({"events": 1, "note": label}).to_string(), state: "active".into(), rows_without_event_json: list_json(&[label.to_owned()]), runs: 1,
        started_at_ms: 1_765_000_000_000, finished_at_ms: Some(1_765_000_001_000), rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None,
    }
}

fn identity(item_id: &str) -> ItemIdentity {
    ItemIdentity { item_id: item_id.into(), media_path: Some(format!("D_media/{item_id}.jpg")), service: None, media_id: None, hash: None, created_at_ms: 1 }
}

fn verify_equal(host: &Host, after: &str) {
    let verify = win(host, "sourcebook.journal.verify", json!({}), None);
    assert_eq!(verify["equal"], true, "Check now after {after}: {verify}");
}

/// Restarts the host: the startup repair voids and repairs nothing and Check now stays equal.
fn restart(rig: &Rig, host: Arc<Host>, after: &str) -> Arc<Host> {
    verify_equal(&host, &format!("{after} (before the restart)"));
    drop(host);
    let (host, report) = rig.host();
    assert!(report.repair.finished, "{after}: {report:?}");
    assert_eq!((report.repair.voided, report.repair.repaired, report.repair.unknown_kind_lines), (0, 0, 0), "{after}: {report:?}");
    verify_equal(&host, after);
    host
}

#[test]
fn wp0362_typed_strings_round_trip() {
    let _serial = archiver_fixture::serial();
    let rig = Rig::memory("wp0362_typed_strings");
    let (host, _) = rig.host();
    let port = rig.port();
    archiver_fixture::library(port, &[UUID.to_owned(), ITEM_HEX.to_owned()], 1_765_000_000_000);
    let shapes = shapes();
    let mut events = Vec::new();
    for (i, shape) in shapes.iter().enumerate() {
        let mut row = event(shape, 20_260_404, &[UUID.to_owned()]);
        row.names_json = list_json(&[shape.clone(), format!("{shape} {i}")]);
        row.zone = Some(shape.clone());
        row.venue = Some(shape.clone());
        row.city = Some(if i == 0 { String::new() } else { shape.clone() });
        row.when_json = json!({"start": {"value": "2026-04-04", "precision": "date", "timezone": shape, "basis": shape, "confidence": null}, "end": null}).to_string();
        events.push(row);
    }
    save_plan(&host, port, "wp0362.probe.events", || plan_event_define(port, &events, &ctx()));
    let origins: Vec<OriginRow> = events.iter().zip(&shapes).map(|(e, s)| origin(&e.event_id, s)).collect();
    save_plan(&host, port, "wp0362.probe.origins", || plan_event_origin(port, &origins, &ctx()));
    let attachments: Vec<AttachmentRow> = events.iter().zip(&shapes).map(|(e, s)| attachment(&e.event_id, s)).collect();
    save_plan(&host, port, "wp0362.probe.attachments", || plan_attachment(port, &attachments, &ctx()));
    let imports: Vec<ImportRow> = shapes.iter().map(|s| import(&format!("task {s}"), s)).collect();
    save_plan(&host, port, "wp0362.probe.imports", || plan_import_record(port, &imports, &ctx()));
    let links: Vec<VaultLinkRow> = shapes.iter().map(|s| VaultLinkRow { vault_id: s.clone(), subject_id: Some(UUID.into()), by: "operator".into(), rev: 0,
        field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None }).collect();
    save_plan(&host, port, "wp0362.probe.vault_links", || plan_vault_links(port, &links, &ctx()));
    let mut wants = Vec::new();
    for (item, shape) in [(UUID, &shapes[0]), (ITEM_HEX, &shapes[2])] {
        let mut row = new_placement(&events[0].event_id, item, "confirmed", "operator", 20_260_404);
        row.sources_json = list_json(&[shape.clone()]);
        wants.push(PlacementWant { row, identity: identity(item) });
    }
    save_plan(&host, port, "wp0362.probe.placements", || plan_placements(port, &wants, &ctx()));

    // Read back through the crate's row readers: every text equal.
    let ids: Vec<String> = events.iter().map(|e| e.event_id.clone()).collect();
    let read: BTreeMap<String, _> = event_rows(port, &ids).unwrap().into_iter().map(|r| (r.event_id.clone(), r)).collect();
    for want in &events {
        let got = &read[&want.event_id];
        assert_eq!((&got.name, &got.names_json, &got.zone, &got.venue, &got.city, &got.when_json, &got.subjects_json),
            (&want.name, &want.names_json, &want.zone, &want.venue, &want.city, &want.when_json, &want.subjects_json), "event {:?}", want.name);
        assert_eq!(got.subject_ids(), [UUID.to_owned()]);
    }
    for (got, want) in origin_rows(port, &ids).unwrap().iter().map(|r| (r.clone(), origins.iter().find(|o| o.event_id == r.event_id).unwrap())) {
        assert_eq!((&got.source_label, &got.origin_key, &got.raw_json), (&want.source_label, &want.origin_key, &want.raw_json));
    }
    let attachment_ids: Vec<String> = attachments.iter().map(|a| a.attachment_id.clone()).collect();
    let got_links: BTreeMap<String, Option<String>> = attachment_rows(port, &attachment_ids).unwrap().into_iter().map(|a| (a.attachment_id, a.link)).collect();
    assert_eq!(got_links, attachments.iter().map(|a| (a.attachment_id.clone(), a.link.clone())).collect());
    let import_ids: Vec<String> = imports.iter().map(|i| i.import_id.clone()).collect();
    for got in import_rows(port, &import_ids).unwrap() {
        let want = imports.iter().find(|i| i.import_id == got.import_id).unwrap();
        assert_eq!((&got.label, &got.task_id, &got.files_json, &got.counts_json, &got.rows_without_event_json, &got.subject_id),
            (&want.label, &want.task_id, &want.files_json, &want.counts_json, &want.rows_without_event_json, &want.subject_id));
    }
    let got_vault: Vec<String> = vault_link_rows(port, &shapes).unwrap().into_iter().map(|v| { assert_eq!(v.subject_id.as_deref(), Some(UUID)); v.vault_id }).collect();
    assert_eq!(got_vault.len(), shapes.len(), "{got_vault:?}");
    assert!(shapes.iter().all(|s| got_vault.contains(s)));
    let keys: Vec<String> = [UUID, ITEM_HEX].iter().map(|i| placement_key(&events[0].event_id, i)).collect();
    let placed = placement_rows(port, &keys).unwrap();
    assert_eq!(placed.iter().map(|p| p.item_id.as_str()).collect::<Vec<_>>().len(), 2);
    assert!(placed.iter().any(|p| p.item_id == UUID && p.sources_json == list_json(&[shapes[0].clone()])), "{placed:?}");
    let subject_rows = event_subject_rows(port, &[event_subject_key(&events[0].event_id, UUID)]).unwrap();
    assert_eq!(subject_rows.iter().map(|r| r.subject_id.as_str()).collect::<Vec<_>>(), [UUID]);

    // type::of of every text field: string; ids: the uuid the store keeps (read back hyphenated above).
    let types = rig.sql("
        SELECT VALUE array::distinct([type::of(name), type::of(names_json), type::of(zone), type::of(venue), type::of(city), type::of(when_json), type::of(subjects_json), type::of(kind), type::of(precision), type::of(event_id)]) FROM sb_event;
        SELECT VALUE array::distinct([type::of(source_label), type::of(origin_key), type::of(raw_json)]) FROM sb_event_origin;
        SELECT VALUE array::distinct([type::of(link), type::of(kind), type::of(state)]) FROM sb_attachment;
        SELECT VALUE array::distinct([type::of(label), type::of(task_id), type::of(files_json), type::of(counts_json), type::of(rows_without_event_json)]) FROM sb_cal_import;
        SELECT VALUE array::distinct([type::of(vault_id), type::of(by)]) FROM sb_vault_link;
        SELECT VALUE array::distinct([type::of(sources_json), type::of(state), type::of(how), type::of(basis_day)]) FROM sb_placement;
        SELECT VALUE [type::of(item_id), <string>item_id] FROM sb_placement;
        SELECT VALUE [type::of(subject_id), <string>subject_id] FROM sb_event_subject;", json!({}));
    if let Some(out) = std::env::var_os("WP0362_PROBE_OUT") {
        let record = json!({"shapes": shapes, "types": types, "events": read.values().map(|r| json!({"name": r.name, "zone": r.zone, "venue": r.venue,
            "city": r.city, "names_json": r.names_json, "when_json": r.when_json})).collect::<Vec<_>>()});
        std::fs::write(&out, serde_json::to_string_pretty(&record).unwrap()).unwrap();
    }
    for (table, result) in ["sb_event", "sb_event_origin", "sb_attachment", "sb_cal_import", "sb_vault_link"].iter().zip(&types[..5]) {
        for kinds in result.as_array().unwrap() {
            let kinds: Vec<&str> = kinds.as_array().unwrap().iter().filter_map(Value::as_str).collect();
            assert!(kinds.iter().all(|k| *k == "string"), "{table}: a text field stored typed: {kinds:?}");
        }
    }
    for kinds in types[5].as_array().unwrap() {
        assert_eq!(kinds, &json!(["string", "int"]), "sb_placement: texts and words string, the day an integer");
    }
    for (what, result) in [("placement item_id", &types[6]), ("event subject_id", &types[7])] {
        for pair in result.as_array().unwrap() {
            let text = pair[1].as_str().unwrap().trim_start_matches("u'").trim_end_matches('\'');
            assert!(text == UUID || text == ITEM_HEX, "{what}: {pair}");
            assert_ne!(pair[0], "datetime", "{what}: {pair}");
        }
    }
    verify_equal(&host, "the probe saves");
}

#[test]
fn wp0362_each_kind_line_and_row_read_back_equal() {
    let _serial = archiver_fixture::serial();
    let rig = Rig::memory("wp0362_kinds_read_back");
    let (host, _) = rig.host();
    let port = rig.port();
    archiver_fixture::library(port, &[UUID.to_owned(), ITEM_HEX.to_owned()], 1_765_000_000_000);
    let subject = "22222222-2222-4222-8222-222222222222".to_owned();
    let (a, b) = (event("MMA red carpet", 20_251_130, &[subject.clone()]), event("Airport", 20_251_201, &[]));
    let seq0 = archiver_fixture::last_seq(&host);
    // Group 1: define (event.def, event.confirm, event.state) and origin.
    save_plan(&host, port, "wp0362.kinds.define", || plan_event_define(port, &[a.clone(), b.clone()], &ctx()));
    save_plan(&host, port, "wp0362.kinds.origin", || plan_event_origin(port, &[origin(&a.event_id, "Old job event list, line 182")], &ctx()));
    let host = restart(&rig, host, "define and origin");
    // Group 2: edit, unconfirm, confirm, delete, merge and back.
    let edited = voxvulgi_calendar::EventRow { name: "MMA red carpet 2025".into(), city: None, ..event_rows(port, &[a.event_id.clone()]).unwrap().remove(0) };
    save_plan(&host, port, "wp0362.kinds.edit", || plan_event_define(port, &[edited.clone()], &ctx()));
    for state in ["unconfirmed", "confirmed"] {
        let row = voxvulgi_calendar::EventRow { confirm_state: state.into(), ..event_rows(port, &[a.event_id.clone()]).unwrap().remove(0) };
        save_plan(&host, port, "wp0362.kinds.confirm", || plan_event_confirm(port, &[row.clone()], &ctx()));
    }
    for (state, into) in [("deleted", None), ("merged", Some(a.event_id.clone())), ("active", None)] {
        let row = voxvulgi_calendar::EventRow { state: state.into(), merged_into: into.clone(), ..event_rows(port, &[b.event_id.clone()]).unwrap().remove(0) };
        save_plan(&host, port, "wp0362.kinds.state", || plan_event_state(port, &[row.clone()], &ctx()));
    }
    let host = restart(&rig, host, "edit, confirm and retire");
    // Group 3: placements (operator, by date, rejected, withdrawn).
    let mut by_date = new_placement(&a.event_id, UUID, "by_date", "upload_date", 20_251_201);
    by_date.sources_json = list_json(&["src-1".to_owned()]);
    let wants = vec![PlacementWant { row: new_placement(&a.event_id, ITEM_HEX, "confirmed", "operator", 20_251_130), identity: identity(ITEM_HEX) },
        PlacementWant { row: by_date.clone(), identity: identity(UUID) }];
    save_plan(&host, port, "wp0362.kinds.place", || plan_placements(port, &wants, &ctx()));
    for state in ["rejected", "withdrawn"] {
        let want = PlacementWant { row: voxvulgi_calendar::PlacementRow { state: state.into(), ..by_date.clone() }, identity: identity(UUID) };
        save_plan(&host, port, "wp0362.kinds.place", || plan_placements(port, &[want.clone()], &ctx()));
    }
    // No by-date placement on an unconfirmed event (A19 store check): the planner leaves it out.
    let none = PlacementWant { row: new_placement(&b.event_id, UUID, "by_date", "upload_date", 20_251_201), identity: identity(UUID) };
    let b_row = voxvulgi_calendar::EventRow { confirm_state: "unconfirmed".into(), ..event_rows(port, &[b.event_id.clone()]).unwrap().remove(0) };
    save_plan(&host, port, "wp0362.kinds.unconfirm_b", || plan_event_confirm(port, &[b_row.clone()], &ctx()));
    assert!(save_plan(&host, port, "wp0362.kinds.candidate", || plan_placements(port, &[none.clone()], &ctx())).is_empty());
    assert!(placement_rows(port, &[placement_key(&b.event_id, UUID)]).unwrap().is_empty(), "no by_date row on an unconfirmed event");
    let host = restart(&rig, host, "placements");
    // Group 4: attachments (link and picture, removed and back).
    let link = attachment(&a.event_id, "https://example.org/x");
    let picture = AttachmentRow { kind: "picture".into(), link: None, scrape_id: Some("ab".repeat(32)), file_type: Some("png".into()), size: Some(1_024),
        attachment_id: attachment_id_of(&a.event_id, &"ab".repeat(32)), ..link.clone() };
    save_plan(&host, port, "wp0362.kinds.attach", || plan_attachment(port, &[link.clone(), picture.clone()], &ctx()));
    for state in ["removed", "active"] {
        let row = AttachmentRow { state: state.into(), ..picture.clone() };
        save_plan(&host, port, "wp0362.kinds.attach", || plan_attachment(port, &[row.clone()], &ctx()));
    }
    let host = restart(&rig, host, "attachments");
    // Group 5: the import record and a rerun (runs and finished time only).
    let record = import("task_wp0362_e1", "Old job task_wp0362_e1");
    save_plan(&host, port, "wp0362.kinds.import", || plan_import_record(port, &[record.clone()], &ctx()));
    let rerun = ImportRow { runs: 2, finished_at_ms: Some(1_765_000_009_000), ..record.clone() };
    save_plan(&host, port, "wp0362.kinds.import", || plan_import_record(port, &[rerun.clone()], &ctx()));
    let host = restart(&rig, host, "import record");
    // Group 6: notes matches (auto, operator, unmatched).
    let link_rows: Vec<VaultLinkRow> = [("KTL-MBR-odd-youth-summer", Some(subject.clone()), "auto"), ("KTL-MBR-odd-youth-maika", None, "operator")].iter()
        .map(|(id, s, by)| VaultLinkRow { vault_id: (*id).into(), subject_id: s.clone(), by: (*by).into(), rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None }).collect();
    save_plan(&host, port, "wp0362.kinds.vault", || plan_vault_links(port, &link_rows, &ctx()));
    let host = restart(&rig, host, "notes matches");
    // Every one of the eight kinds was journaled.
    let kinds: std::collections::BTreeSet<EntryKind> = host.journal().unwrap().lines_after(seq0, u64::MAX).unwrap().iter().map(|l| l.kind).collect();
    for kind in EntryKind::CALENDAR_KINDS {
        assert!(kinds.contains(&kind), "{kind:?} journaled: {kinds:?}");
    }
    // A planted difference in a row is reported by Check now.
    rig.write("UPDATE type::record('sb_event', $id) SET venue = 'planted';", json!({"id": a.event_id}));
    let verify = win(&host, "sourcebook.journal.verify", json!({}), None);
    assert_eq!(verify["equal"], false, "{verify}");
    assert!(verify["mismatches"].as_array().unwrap().iter().any(|m| m["kind"] == "event.def"), "{verify}");
}

#[test]
fn wp0362_empty_event_template_has_no_text() {
    // The template every planner starts from carries no free text that could be stored typed.
    let row = empty_event();
    assert_eq!((row.names_json.as_str(), row.subjects_json.as_str(), row.zone.is_none(), row.venue.is_none()), ("[]", "[]", true, true));
}
