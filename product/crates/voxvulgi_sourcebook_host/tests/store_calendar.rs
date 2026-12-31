//! WP-0362 MT-04 host store tests on the pinned server (A03, A08, A12, A14, A15, A21, A23, A24, A27,
//! A35, A36, A37): the registry serves the three command tables with the interface's counts; the
//! schema step defines the calendar tables after the bring-in's and before the repair, timed as
//! calendar_index_ms, and sweeps the pasted pictures' own staging names after the repair; Safe Mode
//! refuses every calendar write but notes.set and reads work; on an installed-kind profile only the
//! window starts an import; E1 is previewed (nothing written), brought in, rerun (0 event lines, one
//! calendar.import line), edited, bulk confirmed and removed with Undo; events are defined, edited,
//! confirmed, unconfirmed, deleted and merged with Undo; the notes folder V1 is set and refreshed
//! (second refresh writes nothing); attachments go through parts; placement by upload date follows
//! link, unlink and relink and never sits on an unconfirmed event; No event yet places a day with one
//! click; attach from batch places a J1 bring-in's claimed days; the gallery's event, day and place
//! filters and tile marks and item.get's events are answered; a restart after each action group voids
//! 0 lines and Check now is equal; every command's answer carries every field interface.commands lists
//! (A35). Folders are left in place (standing rule).

mod adopt_fixture;
mod archiver_fixture;
mod calendar_fixture;
mod store_harness;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use archiver_fixture::{last_seq, kinds_after, library, member_list, members, serial, source_of, subject, subscription, Member, Sub};
use calendar_fixture::*;
use serde_json::{json, Value};
use store_harness::{table_counts, Rig};
use voxvulgi_calendar_io::SAFE_MODE_SENTENCE;
use voxvulgi_sourcebook_host::{Effect, ErrorCode, Host, ProfileKind, Surface};

const TODAY: u32 = 20_261_205;

const READS: [&str; 13] = [
    "sourcebook.calendar.resolve",
    "sourcebook.calendar.grid",
    "sourcebook.calendar.page", "sourcebook.calendar.strip", "sourcebook.calendar.event.get", "sourcebook.calendar.parse",
    "sourcebook.calendar.unplaced.days", "sourcebook.calendar.unplaced.page", "sourcebook.calendar.nearest", "sourcebook.calendar.import.preview",
    "sourcebook.calendar.attach_batch.preview", "sourcebook.calendar.notes.status", "sourcebook.calendar.attachment.read",
];
const WRITES: [&str; 15] = [
    "sourcebook.calendar.import.start", "sourcebook.calendar.import.retire", "sourcebook.calendar.event.define", "sourcebook.calendar.event.confirm",
    "sourcebook.calendar.event.retire", "sourcebook.calendar.placement.set", "sourcebook.calendar.sync", "sourcebook.calendar.attach_batch.start",
    "sourcebook.calendar.notes.set", "sourcebook.calendar.notes.refresh", "sourcebook.calendar.notes.match", "sourcebook.calendar.attachment.part",
    "sourcebook.calendar.attachment.add", "sourcebook.calendar.attachment.set", "sourcebook.calendar.undo",
];
const TABLES: [&str; 7] = ["sb_event", "sb_event_origin", "sb_event_subject", "sb_placement", "sb_attachment", "sb_cal_import", "sb_vault_link"];

// ---- interface.commands answer fields (A35) ----

const EVENT_ROW: [&str; 34] = [
    "event_id", "name", "other_names", "kind", "day_text", "earliest_day", "latest_day", "precision", "start_ms", "offset_min", "zone", "venue", "city",
    "confirm_state", "origin", "label_basis", "folded", "vault_status", "status_word", "passed_unproven", "subjects", "pictures", "videos", "hidden",
    "by_date", "by_date_named", "placed_by_you", "tiles", "attachments", "upcoming", "colour", "colour_reason", "rev", "subjects.subject_id",
];
const PAGE: [&str; 14] = [
    "rows", "next", "held_back.unconfirmed_job", "held_back.from_notes", "held_back.folded_clusters", "held_back.no_pictures", "imports", "notes.folder_set",
    "notes.state", "notes.changed", "plan", "elapsed_ms", "imports.import_id", "imports.authority_unconfirmed",
];
const IMPORT_LINE: [&str; 6] = ["import_id", "label", "events", "unconfirmed", "authority_unconfirmed", "state"];
const STRIP: [&str; 8] = ["years", "more_years", "years.year", "years.months.month", "years.months.events", "years.months.pictures", "years.months.size", "years.months.upcoming"];
const EVENT_GET: [&str; 11] = ["when.start", "when.end", "raw.source_label", "raw.rows", "raw.truncated", "attachments", "editable", "import_id", "merged_into", "state", "field_edited_by_operator"];
const PARSE: [&str; 17] = [
    "tokens.start", "tokens.end", "tokens.role", "tokens.text", "who", "what.name", "what.kind", "when.start", "when.end", "when.bounds", "when.start_ms",
    "when.offset_min", "when.zone", "when.text", "where.venue", "where.city", "problems",
];
const PREVIEW_REPORT: [&str; 31] = [
    "report.report.report_hash", "report.report.job.label", "report.report.job.task_id", "report.report.job.folder_read", "report.report.files.name", "report.report.files.rows",
    "report.report.files.unreadable_lines", "report.report.files.sha256", "report.report.registry.rows", "report.report.registry.authority", "report.report.registry.caption",
    "report.report.registry.unlabelled", "report.report.registry.day", "report.report.registry.month", "report.report.registry.first_day", "report.report.registry.last_day",
    "report.report.registry.new", "report.report.registry.unchanged", "report.report.registry.changed", "report.report.index.rows", "report.report.index.folded_by_date",
    "report.report.index.folded_by_label", "report.report.index.kept_not_events", "report.report.subject.subject_id", "report.report.subject.name", "report.report.samples.unreadable",
    "report.report.samples.kept_not_events", "report.report.elapsed_ms", "run_id", "state", "report",
];
const IMPORT_REPORT: [&str; 7] = ["report.written.events", "report.written.origins", "report.written.subject_links", "report.unchanged", "report.changed_kept_edits", "report.chunks", "report.max_hold_ms"];
const NOTES_STATUS: [&str; 15] = [
    "folder", "state", "reason", "files.event_log.size", "files.event_log.modified_ms", "files.event_log.lines", "files.event_log.unreadable",
    "files.planned_log", "events", "planned", "not_dated", "gone", "unmatched.vault_id", "unmatched.label", "read_at_ms",
];
const ITEM_EVENTS: [&str; 11] = ["event_id", "name", "kind", "day_text", "earliest_day", "time_text", "venue", "city", "state", "how", "basis_text"];
const SB_EVENT: [&str; 5] = ["event_id", "name", "day_text", "city", "state"];

fn day_text(day: u32) -> String {
    format!("{}-{:02}-{:02}", day / 10_000, day / 100 % 100, day % 100)
}

fn when(day: u32) -> Value {
    json!({"start": {"value": day_text(day), "precision": "date", "timezone": null, "basis": null, "confidence": null}, "end": null})
}

/// Defines an event from the window (typed in: confirmed); answers the define answer.
fn define(host: &Host, name: &str, day: u32, subjects: &[&str]) -> Value {
    let answer = write(host, "sourcebook.calendar.event.define", json!({"event_id": null, "name": name, "other_names": [], "kind": "fansign",
        "when": when(day), "zone": null, "venue": "KSPO Dome", "city": "Seoul", "subject_ids": subjects}));
    assert_fields("event.define", &answer, &["event_id", "rev", "created", "sync_run_ids"]);
    answer
}

#[test]
fn wp0388_video_evidence_persists_without_touching_originals() {
    let _serial = serial();
    let rig = Rig::memory("wp0388_video_evidence");
    let (host, _) = rig.host();
    host.start_upkeep();
    let subject_id = subject(&host, "person", &[("Sourcebook research fixture", true)]);
    let event = define(&host, "Documented appearance", 20240229, &[&subject_id]);
    settle(&host);

    let video_id = new_op();
    let original = rig.paths.base_dir.join("existing_video.mkv");
    std::fs::write(&original, b"existing fixture bytes").unwrap();
    rig.write(
        "CREATE type::record('library_item', <uuid>$video) SET vv_id=<uuid>$video,
         title='Existing fixture video', media_path=string::slice($path, 1),
         file_status='available', created_at_ms=1 RETURN NONE;",
        json!({"video": video_id, "path": format!("~{}", original.display())}),
    );
    let read_original_path = || rig.sql(
        "SELECT VALUE media_path FROM type::record('library_item', <uuid>$video);",
        json!({"video": video_id}),
    );
    let before_path = read_original_path();
    assert_eq!(before_path[0], json!([original.to_string_lossy()]));
    let before_hash = adopt_fixture::sha(&std::fs::read(&original).unwrap());

    use voxvulgi_sourcebook_host::video_evidence;
    let linked = json!({
        "subject_id": subject_id, "video_id": video_id, "event_id": event["event_id"], "offset_ms": 1500,
        "published_on": "2024-03-05", "evidence_url": "https://example.org/caption",
        "evidence_note": "The caption names the event date and venue."
    });
    let operation = new_op();
    let receipt = video_evidence::save(host.port(), linked.clone(), "fixture.research", true, &operation).unwrap();
    assert_eq!(receipt["known"], false);
    let retry = video_evidence::save(host.port(), linked.clone(), "fixture.research", true, &operation).unwrap();
    assert_eq!(retry, json!({"known": true, "evidence": receipt["evidence"]}));
    let mut revised = linked.clone();
    revised["offset_ms"] = json!(1600);
    assert_eq!(video_evidence::save(host.port(), revised, "fixture.research", true, &operation).unwrap_err().code, ErrorCode::RevConflict);

    let unresolved = json!({
        "subject_id": subject_id, "video_id": video_id, "offset_ms": 2800,
        "evidence_note": "This later shot may depict a different venue.",
        "next_action": "Find a source for the venue and recording date."
    });
    let unresolved = video_evidence::save(host.port(), unresolved, "fixture.research", true, &new_op()).unwrap();
    assert_eq!(unresolved["evidence"]["state"], "unresolved");
    drop(host);
    let (reopened, _) = rig.host();
    let persisted = video_evidence::list(reopened.port(), json!({
        "subject_id": subject_id, "video_id": video_id, "event_id": event["event_id"]
    })).unwrap();
    assert_eq!(persisted["evidence"], json!([receipt["evidence"]]));
    let row = &persisted["evidence"][0];
    assert_eq!(row["offset_ms"], 1500);
    assert_eq!(row["published_on"], "2024-03-05");
    assert_eq!(row["depicted_when"]["start"]["value"], "2024-02-29");
    assert_eq!(row["depicted_when"]["start"]["precision"], "date");
    assert_eq!(row["depicted_place"], json!({"city": "Seoul", "venue": "KSPO Dome", "precision": "venue"}));

    let first = win(&reopened, "sourcebook.calendar.resolve", json!({"subject_id": subject_id, "limit": 1}), None);
    assert_eq!(first["rows"][0]["video_evidence"], persisted["evidence"]);
    assert!(first["next_cursor"].is_string());
    let next = win(&reopened, "sourcebook.calendar.resolve", json!({
        "subject_id": subject_id, "limit": 1, "cursor": first["next_cursor"]
    }), None);
    assert_eq!(next["rows"][0]["kind"], "video");
    assert_eq!(next["rows"][0]["timeline_state"], "undated");
    assert_eq!(next["rows"][0]["video_evidence"], json!([unresolved["evidence"]]));
    assert!(next["next_cursor"].is_null());

    assert_eq!(read_original_path(), before_path);
    assert_eq!(adopt_fixture::sha(&std::fs::read(&original).unwrap()), before_hash);
    assert_eq!(store_harness::count(&rig, "sb_frame"), 0);
}

#[test]
fn wp0388_video_evidence_resolves_one_lead_with_seat_supplied_place() {
    let _serial = serial();
    let rig = Rig::memory("wp0388_video_resolution");
    let (host, _) = rig.host();
    host.start_upkeep();
    let subject_id = subject(&host, "person", &[("First subject", true)]);
    let other_subject = subject(&host, "person", &[("Second subject", true)]);
    let event = write(&host, "sourcebook.calendar.event.define", json!({
        "event_id": null, "name": "Appearance with no structured place", "kind": "fansign",
        "subject_ids": [subject_id, other_subject], "when": when(20240229)
    }));
    settle(&host);

    let video_id = new_op();
    let other_video = new_op();
    for (id, name) in [(&video_id, "footage.mkv"), (&other_video, "other_footage.mp4")] {
        rig.write("CREATE type::record('library_item', <uuid>$video) SET vv_id=<uuid>$video,
            title='Existing fixture video', media_path=string::slice($path, 1),
            file_status='available', created_at_ms=1 RETURN NONE;",
            json!({"video": id, "path": format!("~{}", rig.paths.base_dir.join(name).display())}));
    }

    use voxvulgi_sourcebook_host::video_evidence;
    let save = |input, operation: &str| video_evidence::save(host.port(), input, "fixture.seat", true, operation);
    let draft = json!({
        "subject_id": subject_id, "video_id": video_id, "offset_ms": 1800,
        "evidence_note": "Recording location is unconfirmed.", "next_action": "Find the venue caption."
    });
    let unresolved = save(draft.clone(), &new_op()).unwrap()["evidence"].clone();
    let mut second_draft = draft;
    second_draft["offset_ms"] = json!(8000);
    let other_lead = save(second_draft, &new_op()).unwrap()["evidence"].clone();
    let mut omitted_place = json!({
        "subject_id": subject_id, "video_id": video_id, "event_id": event["event_id"], "offset_ms": 1800,
        "resolves_evidence_id": unresolved["evidence_id"],
        "evidence_note": "The original caption identifies the recorded appearance and its venue.",
        "evidence_url": "https://example.org/original-caption"
    });
    assert_eq!(save(omitted_place.clone(), &new_op()).unwrap_err().code, ErrorCode::InvalidInput);
    omitted_place["depicted_place"] = json!({"city": "Seoul", "venue": "Olympic Hall"});
    let linked_input = omitted_place;
    let mut wrong_subject = linked_input.clone();
    wrong_subject["subject_id"] = json!(other_subject);
    assert_eq!(save(wrong_subject, &new_op()).unwrap_err().code, ErrorCode::InvalidInput);
    let mut wrong_video = linked_input.clone();
    wrong_video["video_id"] = json!(other_video);
    assert_eq!(save(wrong_video, &new_op()).unwrap_err().code, ErrorCode::InvalidInput);

    let get_event = || win(&host, "sourcebook.calendar.event.get", json!({"event_id": event["event_id"]}), None);
    let before = get_event();
    assert!(before["city"].is_null() && before["venue"].is_null());
    let operation = new_op();
    let linked = save(linked_input.clone(), &operation).unwrap()["evidence"].clone();
    assert_eq!(linked["resolves_evidence_id"], unresolved["evidence_id"]);
    assert_eq!(linked["depicted_place"], json!({"city": "Seoul", "venue": "Olympic Hall", "precision": "venue"}));
    assert_eq!(save(linked_input.clone(), &operation).unwrap(), json!({"known": true, "evidence": linked}));
    assert_eq!(video_evidence::save(host.port(), linked_input.clone(), "another.seat", true, &new_op()).unwrap_err().code, ErrorCode::RevConflict);
    let mut already_linked = linked_input;
    already_linked["resolves_evidence_id"] = linked["evidence_id"].clone();
    assert_eq!(save(already_linked, &new_op()).unwrap_err().code, ErrorCode::InvalidInput);
    let after = get_event();
    for field in ["rev", "city", "venue", "when"] {
        assert_eq!(after[field], before[field], "{field}");
    }

    let saved = video_evidence::list(host.port(), json!({"subject_id": subject_id})).unwrap();
    let history = saved["evidence"].as_array().unwrap();
    assert_eq!(history.len(), 3);
    assert!(history.contains(&unresolved));
    let timeline = win(&host, "sourcebook.calendar.resolve", json!({"subject_id": subject_id}), None);
    let rows = timeline["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["video_evidence"], json!([linked]));
    assert_eq!(rows[1]["video_evidence"], json!([other_lead]));
}

fn page(host: &Host, subject: Option<&str>, show_all: bool) -> Value {
    win(host, "sourcebook.calendar.page", json!({"subject_id": subject, "show_all": show_all, "today": TODAY}), None)
}

/// The calendar tables' row counts (an independent read).
fn calendar_counts(rig: &Rig) -> BTreeMap<String, u64> {
    TABLES.iter().map(|t| ((*t).to_owned(), store_harness::count(rig, t))).collect()
}

/// `(event_id -> (confirm_state, state))` by a store read.
fn event_states(rig: &Rig) -> BTreeMap<String, (String, String)> {
    let rows: Vec<(String, String, String)> = serde_json::from_value(rig.sql("SELECT VALUE [event_id, confirm_state, state] FROM sb_event;", json!({}))[0].clone()).unwrap();
    rows.into_iter().map(|(id, c, s)| (id, (c, s))).collect()
}

/// `(event_id, item_id, state)` of every placement by a store read (item ids as text).
fn placements(rig: &Rig) -> BTreeSet<(String, String, String)> {
    let rows: Vec<(String, String, String)> = serde_json::from_value(rig.sql("SELECT VALUE [event_id, <string>item_id, state] FROM sb_placement;", json!({}))[0].clone()).unwrap();
    rows.into_iter().map(|(e, i, s)| (e, i.trim_start_matches("u'").trim_end_matches('\'').to_owned(), s)).collect()
}

/// A19 by a store read: no by_date placement on an event that is not confirmed and active.
fn assert_no_by_date_on_candidates(rig: &Rig, after: &str) {
    let states = event_states(rig);
    for (event, item, state) in placements(rig) {
        if state == "by_date" {
            let (confirm, life) = &states[&event];
            assert!(confirm == "confirmed" && life == "active", "{after}: by_date placement of {item} on {event} ({confirm}, {life})");
        }
    }
}

/// Restarts the host: the repair voids and repairs nothing and Check now stays equal.
fn restart(rig: &Rig, host: Arc<Host>, after: &str) -> Arc<Host> {
    settle(&host);
    assert_eq!(win(&host, "sourcebook.journal.verify", json!({}), None)["equal"], true, "before the restart after {after}");
    drop(host);
    let (host, report) = rig.host();
    host.start_upkeep();
    assert!(report.repair.finished, "{after}: {report:?}");
    assert_eq!((report.repair.voided, report.repair.repaired, report.repair.unknown_kind_lines), (0, 0, 0), "{after}: {report:?}");
    assert_eq!(win(&host, "sourcebook.journal.verify", json!({}), None)["equal"], true, "after the restart after {after}");
    host
}

#[test]
fn wp0362_registry_serves_three_tables() {
    let names: Vec<&str> = Host::descriptors().iter().map(|d| d.name).collect();
    let calendar: Vec<&str> = voxvulgi_calendar_io::DESCRIPTORS.iter().map(|d| d.name).collect();
    assert_eq!(names[names.len() - voxvulgi_walks::DESCRIPTORS.len() - voxvulgi_walks::AGENT_DESCRIPTORS.len() - voxvulgi_gates::DESCRIPTORS.len() - voxvulgi_toolbox::DESCRIPTORS.len() - voxvulgi_pictures::DESCRIPTORS.len() - calendar.len()..names.len() - voxvulgi_walks::DESCRIPTORS.len() - voxvulgi_walks::AGENT_DESCRIPTORS.len() - voxvulgi_gates::DESCRIPTORS.len() - voxvulgi_toolbox::DESCRIPTORS.len() - voxvulgi_pictures::DESCRIPTORS.len()], calendar[..], "the calendar's table comes directly before the walks table");
    assert!(names.iter().position(|n| *n == "sourcebook.adopt.days").unwrap() < names.len() - calendar.len(), "after voxvulgi_adopt's");
    for name in READS {
        assert!(Host::serves(name) && !Host::mutates(name), "{name}");
        assert_eq!(voxvulgi_calendar_io::DESCRIPTORS.iter().find(|d| d.name == name).map(|d| d.effect), Some(Effect::Read), "{name}");
    }
    for name in WRITES {
        assert!(Host::serves(name) && Host::mutates(name), "{name}");
    }
    assert_eq!(calendar.len(), READS.len() + WRITES.len());
    for profile in [ProfileKind::Installed, ProfileKind::InstalledProof, ProfileKind::Headless] {
        let listed = Host::descriptors_for(profile, true);
        let count = |effect: Effect| listed.iter().filter(|d| d.effect == effect).count();
        assert_eq!((count(Effect::Read), count(Effect::Write)), (42, 50), "{profile:?}");
        let off = Host::descriptors_for(profile, false);
        assert!(off.iter().all(|d| d.effect == Effect::Read) && off.len() == 42, "{profile:?}");
    }
    // Writes need an operation id and keep their size limit, before anything runs.
    let rig = Rig::memory("wp0362_registry");
    let (host, _) = rig.host();
    let grid = win(&host, "sourcebook.calendar.grid", json!({"view":"month","focus":"2024-02-28","key":"ArrowRight"}), None);
    assert_eq!(grid["focus"], "2024-02-29");
    for name in WRITES {
        let error = cal(&host, name, json!({}), None, Surface::Window).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidInput, "{name}: {error:?}");
    }
    let big = json!({"upload_id": UUID, "index": 0, "total": 1, "data_base64": "A".repeat(128 * 1024)});
    assert_eq!(cal(&host, "sourcebook.calendar.attachment.part", big, Some(&new_op()), Surface::Window).unwrap_err().code, ErrorCode::TooLarge);
    assert_eq!(calendar_counts(&rig).values().sum::<u64>(), 0);
}

#[test]
fn wp0362_schema_step_tables_order_and_staging_sweep() {
    let _serial = serial();
    // Source order (VV-0362-TD-044): bring-in DEFINEs, calendar DEFINEs, journal open, repair, sweep.
    let source = include_str!("../src/schema.rs").replace("\r\n", "\n");
    let step = &source[source.find("pub fn schema_step_with_report(").unwrap()..];
    let at = |marker: &str| step.find(marker).unwrap_or_else(|| panic!("{marker} missing"));
    assert!(at("store.define(voxvulgi_adopt::ADOPT_SCHEMA)") < at("store.define(voxvulgi_calendar::CALENDAR_SCHEMA)"));
    assert!(at("store.define(voxvulgi_calendar::CALENDAR_SCHEMA)") < at("open_journal(") && at("open_journal(") < at("run_repair("));
    assert!(at("run_repair(") < at("voxvulgi_calendar::attach::sweep_staging(") && at("voxvulgi_calendar::attach::sweep_staging(") < at("let report = SchemaReport {"));
    let rig = Rig::memory("wp0362_schema");
    let (host, report) = rig.host();
    assert!(report.saves_enabled && report.repair.finished, "{report:?}");
    let row = rig.traced("sourcebook_schema").pop().unwrap();
    assert_eq!(row["calendar_index_ms"].as_u64(), Some(report.calendar_index_ms), "{row}");
    let info = rig.sql("INFO FOR DB;", json!({}));
    for table in TABLES {
        assert!(info[0]["tables"].get(table).is_some(), "{table} defined");
    }
    let mut indexes = Vec::new();
    for table in ["sb_event", "sb_event_subject", "sb_placement", "sb_attachment"] {
        let info = rig.sql(&format!("INFO FOR TABLE {table};"), json!({}));
        indexes.extend(info[0]["indexes"].as_object().unwrap().keys().cloned());
    }
    indexes.sort();
    assert_eq!(indexes, ["idx_sb_attach_event", "idx_sb_event_day", "idx_sb_event_import", "idx_sb_evsub_day", "idx_sb_evsub_event", "idx_sb_place_batch",
        "idx_sb_place_event", "idx_sb_place_item"]);
    // The sweep: only own `attach-<uuid>.part` names older than an hour, after the repair.
    let staging = rig.paths.base_dir.join("sourcebook_data").join(".staging");
    std::fs::create_dir_all(&staging).unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 3_600);
    let names = [format!("attach-{}.part", new_op()), format!("attach-{}.part", new_op()), "attach-not-an-id.part".to_owned(), "other.part".to_owned(),
        format!("{}.part", "ab".repeat(32))];
    for (i, name) in names.iter().enumerate() {
        std::fs::write(staging.join(name), b"part").unwrap();
        if i != 1 {
            std::fs::File::options().write(true).open(staging.join(name)).unwrap().set_modified(old).unwrap();
        }
    }
    drop(host);
    let (_host, again) = rig.host();
    assert_eq!((again.repair.voided, again.repair.repaired), (0, 0), "{again:?}");
    let left: BTreeSet<String> = std::fs::read_dir(&staging).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert!(!left.contains(&names[0]), "the old own staging name is swept");
    assert!(names[1..].iter().all(|n| left.contains(n)), "a fresh own name and other names stay: {left:?}");
}

#[test]
fn wp0362_host_calendar_wiring_names_no_engine() {
    // Only the host names the engine; its calendar wiring calls no engine function (VV-0362-TD-045).
    let calendar = include_str!("../src/calendar.rs");
    assert!(!calendar.contains("voxvulgi_engine") && !calendar.contains(".desktop_") && !calendar.contains("store."), "calendar.rs names no engine");
    for source in [include_str!("../src/registry.rs"), include_str!("../src/items.rs"), include_str!("../src/gallery.rs")] {
        assert!(!source.contains("DELETE ") && !source.contains("REMOVE "), "no DELETE or REMOVE statement");
    }
}

#[test]
fn wp0362_safe_mode_and_window_only_import() {
    let _serial = serial();
    let rig = Rig::memory("wp0362_safe_mode");
    let (host, _) = rig.host(); // no start_upkeep: the queue does not run (Safe Mode)
    let summer = subject(&host, "person", &[("Summer", true)]);
    let (counts, last) = (calendar_counts(&rig), last_seq(&host));
    for name in WRITES.iter().filter(|n| **n != "sourcebook.calendar.notes.set") {
        let error = cal(&host, name, json!({}), Some(&new_op()), Surface::Window).unwrap_err();
        assert_eq!((error.code, error.message.as_str()), (ErrorCode::NotReady, SAFE_MODE_SENTENCE), "{name}");
    }
    let status = write(&host, "sourcebook.calendar.notes.set", json!({"folder": null}));
    assert_eq!(status["state"], "not_set", "notes.set works in Safe Mode: {status}");
    let answer = page(&host, Some(&summer), false);
    assert_fields("page", &answer, &PAGE[..12]);
    assert_eq!((calendar_counts(&rig), last_seq(&host)), (counts.clone(), last), "Safe Mode refusals write nothing");
    // An installed-kind profile: the bridge may check an old job, only the window starts it.
    drop(host);
    let (host, _) = Host::schema_step_with_report(Arc::clone(&rig.store), &rig.paths, ProfileKind::Installed, rig.trace_sink(),
        voxvulgi_sourcebook_host::REPAIR_BUDGET).unwrap();
    host.start_upkeep();
    let job = build_e1(&rig.root.join("jobs"));
    let started = cal(&host, "sourcebook.calendar.import.preview", json!({"job_root": job.task_dir.to_string_lossy(), "subject_id": summer}), None, Surface::Bridge).unwrap();
    let preview = wait(&host, &started["run_id"]);
    assert_eq!(preview["state"], "done", "{preview}");
    let input = json!({"preview_run_id": preview["run_id"], "report_hash": preview["report"]["report"]["report_hash"], "subject_id": summer});
    let error = cal(&host, "sourcebook.calendar.import.start", input, Some(&new_op()), Surface::Bridge).unwrap_err();
    assert_eq!((error.code, error.message.as_str()), (ErrorCode::NotPermitted, "The operator starts an import from the window."));
    assert_eq!((calendar_counts(&rig), last_seq(&host)), (counts, last), "the bridge's start writes nothing");
}

#[test]
fn wp0362_import_events_notes_attachments_end_to_end() {
    let _serial = serial();
    let rig = Rig::memory("wp0362_end_to_end");
    let (host, _) = rig.host();
    host.start_upkeep();
    let summer = subject(&host, "person", &[("Summer", true)]);
    let job = build_e1(&rig.root.join("jobs"));
    let job_before = listing(&job.task_dir);

    // Import preview (A13, A14): nothing written; the report carries every listed field.
    let (counts, last) = (calendar_counts(&rig), last_seq(&host));
    let preview = run_done(&host, "sourcebook.calendar.import.preview", json!({"job_root": job.task_dir.to_string_lossy(), "subject_id": summer}), None);
    assert_fields("import.preview", &preview, &PREVIEW_REPORT);
    let registry = &preview["report"]["report"]["registry"];
    assert_eq!((registry["rows"].as_u64(), registry["authority"].as_u64(), registry["caption"].as_u64(), registry["unlabelled"].as_u64()),
        (Some(60), Some(20), Some(25), Some(15)), "{registry}");
    assert_eq!((registry["day"].as_u64(), registry["month"].as_u64(), registry["new"].as_u64()), (Some(58), Some(2), Some(60)), "{registry}");
    let index = &preview["report"]["report"]["index"];
    assert_eq!((index["rows"].as_u64(), index["folded_by_date"].as_u64(), index["folded_by_label"].as_u64(), index["kept_not_events"].as_u64()),
        (Some(8), Some(5), Some(1), Some(2)), "{index}");
    assert_eq!((calendar_counts(&rig), last_seq(&host)), (counts, last), "the preview writes nothing");

    // Start: every event unconfirmed with its origin and subject link; 2 not-event rows in the record.
    let op = new_op();
    let started = win(&host, "sourcebook.calendar.import.start", json!({"preview_run_id": preview["run_id"], "report_hash": preview["report"]["report"]["report_hash"],
        "subject_id": summer}), Some(&op));
    assert_fields("import.start", &started, &["run_id", "import_id"]);
    let done = wait(&host, &started["run_id"]);
    assert_eq!(done["state"], "done", "{done}");
    assert_fields("import.start status", &done, &IMPORT_REPORT);
    assert_eq!(done["report"]["written"]["events"], 60, "{done}");
    let import_id = started["import_id"].as_str().unwrap().to_owned();
    let counts = calendar_counts(&rig);
    assert_eq!((counts["sb_event"], counts["sb_event_origin"], counts["sb_event_subject"], counts["sb_cal_import"]), (60, 60, 60, 1), "{counts:?}");
    assert!(event_states(&rig).values().all(|(c, s)| c == "unconfirmed" && s == "active"));
    let bases: Vec<(Option<String>, bool)> = serde_json::from_value(rig.sql("SELECT VALUE [label_basis, folded] FROM sb_event;", json!({}))[0].clone()).unwrap();
    let count_basis = |b: &str| bases.iter().filter(|(basis, _)| basis.as_deref() == Some(b)).count();
    assert_eq!((count_basis("authority"), count_basis("caption"), count_basis("unlabelled"), bases.iter().filter(|(_, f)| *f).count()), (20, 25, 15, 15));
    let not_events: String = serde_json::from_value(rig.sql("SELECT VALUE rows_without_event_json FROM sb_cal_import;", json!({}))[0][0].clone()).unwrap();
    assert_eq!(serde_json::from_str::<Vec<Value>>(&not_events).unwrap().len(), 2, "{not_events}");
    let host = restart(&rig, host, "an import");

    // Rerun: 0 event rows and lines, exactly one calendar.import line.
    let seq = last_seq(&host);
    let again = run_done(&host, "sourcebook.calendar.import.preview", json!({"job_root": job.task_dir.to_string_lossy(), "subject_id": summer}), None);
    assert_eq!(again["report"]["report"]["registry"]["unchanged"], 60, "{again}");
    let rerun = win(&host, "sourcebook.calendar.import.start", json!({"preview_run_id": again["run_id"], "report_hash": again["report"]["report"]["report_hash"], "subject_id": summer}), Some(&new_op()));
    assert_eq!(wait(&host, &rerun["run_id"])["state"], "done");
    assert_eq!(kinds_after(&host, seq), ["calendar.import"], "a rerun writes one calendar.import line");
    assert_eq!(listing(&job.task_dir), job_before, "nothing written under the job");

    // The page: imported events are held back from the default view; Show all lists the import line.
    let default = page(&host, Some(&summer), false);
    assert_fields("page", &default, &PAGE[..12]);
    let held = &default["held_back"];
    assert_eq!((held["unconfirmed_job"].as_u64(), held["folded_clusters"].as_u64()), (Some(45), Some(15)), "the 15 folded clusters counted apart: {default}");
    let all = page(&host, Some(&summer), true);
    assert_fields("page (show all)", &all, &PAGE);
    assert_fields("page row", &all["rows"], &EVENT_ROW);
    assert_fields("import line", &all["imports"], &IMPORT_LINE);
    assert_eq!(all["imports"][0]["authority_unconfirmed"], 20, "{all}");
    let strip = win(&host, "sourcebook.calendar.strip", json!({"subject_id": summer, "show_all": true, "today": TODAY}), None);
    assert_fields("strip", &strip, &STRIP);
    assert!(strip["years"].as_array().unwrap().len() <= 30);

    // Bulk confirm of the authority list (A15) and its Undo, by store reads.
    let bulk = write(&host, "sourcebook.calendar.event.confirm", json!({"import_id": import_id, "label_basis": "authority", "confirmed": true}));
    assert_fields("event.confirm", &bulk, &["changed", "unchanged", "run_id", "sync_run_ids"]);
    wait(&host, &bulk["run_id"]);
    assert_eq!(event_states(&rig).values().filter(|(c, _)| c == "confirmed").count(), 20);
    let undo = write(&host, "sourcebook.calendar.undo", json!({"run_id": bulk["run_id"]}));
    assert_fields("undo", &undo, &["written", "skipped_changed_since"]);
    assert_eq!(event_states(&rig).values().filter(|(c, _)| c == "confirmed").count(), 0);
    let host = restart(&rig, host, "a bulk confirm and its Undo");

    // Events typed in (A08): define, edit, confirm, unconfirm, delete, merge and Undo.
    let a = define(&host, "MMA red carpet", 20_251_130, &[&summer]);
    let b = define(&host, "Airport", 20_251_201, &[&summer]);
    let (a_id, b_id) = (a["event_id"].as_str().unwrap().to_owned(), b["event_id"].as_str().unwrap().to_owned());
    assert_eq!(event_states(&rig)[&a_id], ("confirmed".to_owned(), "active".to_owned()), "typed in: confirmed");
    let got = win(&host, "sourcebook.calendar.event.get", json!({"event_id": a_id, "today": TODAY}), None);
    assert_fields("event.get", &got, &EVENT_ROW[..33]);
    assert_fields("event.get", &got, &EVENT_GET);
    write(&host, "sourcebook.calendar.event.define", json!({"event_id": a_id, "name": "MMA red carpet 2025", "other_names": ["MMA"], "kind": "award_show",
        "when": when(20_251_130), "zone": "Asia/Seoul", "venue": "KSPO Dome", "city": "Seoul", "subject_ids": [summer], "expected_rev": a["rev"]}));
    for confirmed in [false, true] {
        write(&host, "sourcebook.calendar.event.confirm", json!({"event_ids": [a_id], "confirmed": confirmed}));
        assert_eq!(event_states(&rig)[&a_id].0, if confirmed { "confirmed" } else { "unconfirmed" });
    }
    let parse = win(&host, "sourcebook.calendar.parse", json!({"line": "summer fansign 14 dec seoul", "today": TODAY, "local_zone": "Europe/Brussels",
        "local_offset_min": 60, "subject_id": null, "dropped_spans": []}), None);
    assert_fields("parse", &parse, &PARSE);
    assert!(parse.get("can_save").is_some());
    let host = restart(&rig, host, "define, edit, confirm and unconfirm");
    let merge = write(&host, "sourcebook.calendar.event.retire", json!({"event_id": b_id, "into_event_id": a_id}));
    assert_eq!(wait(&host, &merge["run_id"])["state"], "done");
    assert_eq!(event_states(&rig)[&b_id].1, "merged");
    // Retired events are never listed (default, Show all, strip, nearest); a filter naming one shows nothing.
    for show_all in [false, true] {
        assert!(!page(&host, Some(&summer), show_all)["rows"].as_array().unwrap().iter().any(|r| r["event_id"] == b_id.as_str()));
    }
    let nearest = win(&host, "sourcebook.calendar.nearest", json!({"subject_id": summer, "days": [20_251_201]}), None);
    assert!(!nearest["days"].to_string().contains(&b_id), "{nearest}");
    let gallery = win(&host, "sourcebook.gallery.page", json!({"view": "all", "event_id": b_id}), None);
    assert_eq!((gallery["rows"].as_array().unwrap().len(), gallery["filter_label"].as_str()), (0, Some("(no longer listed)")), "{gallery}");
    write(&host, "sourcebook.calendar.undo", json!({"run_id": merge["run_id"]}));
    assert_eq!(event_states(&rig)[&b_id].1, "active");
    let delete = write(&host, "sourcebook.calendar.event.retire", json!({"event_id": b_id, "into_event_id": null}));
    assert_eq!(wait(&host, &delete["run_id"])["state"], "done");
    assert_eq!(event_states(&rig)[&b_id].1, "deleted");
    let host = restart(&rig, host, "merge, Undo and delete");

    // Remove these events from the calendar (an import retire) and its Undo; an edited event stays.
    let retire = write(&host, "sourcebook.calendar.import.retire", json!({"import_id": import_id, "active": false}));
    assert_eq!(wait(&host, &retire["run_id"])["state"], "done");
    let imported: Vec<String> = serde_json::from_value(rig.sql("SELECT VALUE event_id FROM sb_event WHERE origin = 'job';", json!({}))[0].clone()).unwrap();
    assert!(imported.iter().all(|e| event_states(&rig)[e].1 == "deleted"), "never confirmed or edited: deleted");
    write(&host, "sourcebook.calendar.undo", json!({"run_id": retire["run_id"]}));
    assert!(imported.iter().all(|e| event_states(&rig)[e].1 == "active"));
    let host = restart(&rig, host, "an import retire and its Undo");

    // Notes folder V1 (A16, A17): set, refresh, second refresh writes nothing, operator match.
    let vault = build_v1(&rig.root.join("notes"));
    let vault_before = listing(&vault.folder);
    let set = write(&host, "sourcebook.calendar.notes.set", json!({"folder": vault.folder.to_string_lossy()}));
    assert_fields("notes.set", &set, &["folder", "state", "reason", "files", "events", "planned", "not_dated", "gone", "unmatched", "read_at_ms"]);
    let refresh = write(&host, "sourcebook.calendar.notes.refresh", json!({"force": true}));
    assert_fields("notes.refresh", &refresh, &["run_id", "unchanged"]);
    assert_eq!(wait(&host, &refresh["run_id"])["state"], "done");
    let status = win(&host, "sourcebook.calendar.notes.status", json!({}), None);
    assert_fields("notes.status", &status, &NOTES_STATUS);
    let vault_events: Vec<(String, Option<String>)> = serde_json::from_value(rig.sql("SELECT VALUE [event_id, vault_status] FROM sb_event WHERE origin = 'vault';", json!({}))[0].clone()).unwrap();
    assert_eq!(vault_events.len(), 8, "9 entities, one not published: {vault_events:?}");
    let seq = last_seq(&host);
    let second = write(&host, "sourcebook.calendar.notes.refresh", json!({}));
    assert!(second["run_id"].is_null() && second["unchanged"] == true, "{second}");
    assert_eq!(last_seq(&host), seq, "a second refresh writes nothing");
    let unmatched = status["unmatched"].as_array().unwrap();
    if let Some(first) = unmatched.first() {
        let matched = write(&host, "sourcebook.calendar.notes.match", json!({"vault_id": first["vault_id"], "subject_id": summer}));
        assert_fields("notes.match", &matched, &["changed", "events_updated"]);
    }
    let vault_event = &vault_events[0].0;
    let refused = cal(&host, "sourcebook.calendar.event.define", json!({"event_id": vault_event, "name": "x", "other_names": [], "kind": "other",
        "when": when(20_241_108), "zone": null, "venue": null, "city": null, "subject_ids": []}), Some(&new_op()), Surface::Window);
    assert!(refused.is_err(), "notes events refuse field edits: {refused:?}");
    assert_eq!(listing(&vault.folder), vault_before, "nothing written under the notes folder");
    let host = restart(&rig, host, "notes refresh and match");

    // Attachments through parts (A26): a 10 MB PNG, the same bytes twice, refusals, remove and Undo.
    let data_root = rig.paths.base_dir.join("sourcebook_data");
    let bytes = png(10 * 1024 * 1024, 7);
    let upload = |event: &str, bytes: &[u8]| -> Value {
        let upload_id = new_op();
        let parts: Vec<&[u8]> = bytes.chunks(65_536).collect();
        for (index, part) in parts.iter().enumerate() {
            let answer = write(&host, "sourcebook.calendar.attachment.part", json!({"upload_id": upload_id, "index": index, "total": parts.len(),
                "data_base64": voxvulgi_calendar::attach::encode_base64(part)}));
            assert_fields("attachment.part", &answer, &["received_bytes"]);
        }
        write(&host, "sourcebook.calendar.attachment.add", json!({"event_id": event, "upload_id": upload_id, "sha256": adopt_fixture::sha(bytes), "size": bytes.len()}))
    };
    let first = upload(&a_id, &bytes);
    assert_fields("attachment.add", &first, &["attachment_id", "kind", "scrape_id", "type", "size", "reused_file"]);
    assert_eq!((first["kind"].as_str(), first["type"].as_str(), first["reused_file"].as_bool()), (Some("picture"), Some("png"), Some(false)), "{first}");
    let path = voxvulgi_calendar::attach::attachment_path(&data_root, first["scrape_id"].as_str().unwrap(), "png");
    assert_eq!(std::fs::read(&path).unwrap(), bytes, "stored by its scrape id");
    let c_id = define(&host, "Fan meeting", 20_251_214, &[&summer])["event_id"].as_str().unwrap().to_owned();
    let twice = upload(&c_id, &bytes);
    assert_eq!(twice["reused_file"], true, "{twice}");
    let link = write(&host, "sourcebook.calendar.attachment.add", json!({"event_id": a_id, "link": "https://example.org/post/1"}));
    assert_eq!(link["kind"], "link");
    for refused in [json!({"event_id": a_id, "link": "just some text"}), json!({"event_id": a_id, "upload_id": new_op(), "sha256": "0".repeat(64), "size": 10})] {
        assert!(cal(&host, "sourcebook.calendar.attachment.add", refused.clone(), Some(&new_op()), Surface::Window).is_err(), "{refused}");
    }
    let read = win(&host, "sourcebook.calendar.attachment.read", json!({"attachment_id": first["attachment_id"], "offset": 0, "length": 65_536}), None);
    assert_fields("attachment.read", &read, &["data_base64", "size", "type", "eof"]);
    let removed = write(&host, "sourcebook.calendar.attachment.set", json!({"attachment_id": link["attachment_id"], "state": "removed"}));
    assert_fields("attachment.set", &removed, &["changed"]);
    write(&host, "sourcebook.calendar.attachment.set", json!({"attachment_id": link["attachment_id"], "state": "active"}));
    assert!(path.exists(), "the file is kept");
    let names: Vec<String> = std::fs::read_dir(path.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert!(names.iter().all(|n| n.len() == 68 && n.ends_with(".png")), "only scrape-id names: {names:?}");
    let _host = restart(&rig, host, "attachments");
    assert_no_by_date_on_candidates(&rig, "the end-to-end run");
    assert_eq!(table_counts(&rig).get("sb_item").copied().unwrap_or(0), 0, "pasted pictures are not library items");
}

/// The linked-subscription fixture (L1): one subscription of `n` members with upload dates around
/// the event day; answers (subject, service, profile link, items by upload offset in days).
fn l1(rig: &Rig, host: &Host, event_day_ms: i64) -> (String, String, String, BTreeMap<i64, String>) {
    let summer = subject(host, "person", &[("Summer", true)]);
    let sub = Sub::new("youtube", "https://www.youtube.com/@summer_l1/videos", "L1 channel");
    subscription(rig.port(), &sub);
    let offsets = [-1_i64, 0, 1, 2, 3];
    let mut list: Vec<Member> = member_list("l1", offsets.len() + 1, |i| format!("clip {i}"), |i| offsets.get(i).map(|d| event_day_ms + d * 86_400_000), &[]);
    list[offsets.len()].metadata_published_at_ms = None; // download date only
    members(rig.port(), &sub, &list);
    let items = archiver_fixture::downloaded(&list);
    library(rig.port(), &items, event_day_ms + 10 * 86_400_000);
    let (service, link) = source_of(host, &sub.id);
    let by_offset = offsets.iter().zip(&items).map(|(d, i)| (*d, i.clone())).collect();
    (summer, service, link, by_offset)
}

#[test]
fn wp0362_placement_by_upload_date_follows_links() {
    let _serial = serial();
    let rig = Rig::memory("wp0362_placement_sync");
    let (host, _) = rig.host();
    host.start_upkeep();
    // 2025-11-30 12:00 KST.
    let day_ms = 1_764_471_600_000;
    let (summer, service, link, items) = l1(&rig, &host, day_ms);
    let event = define(&host, "MMA red carpet", 20_251_130, &[&summer])["event_id"].as_str().unwrap().to_owned();
    let candidate = write(&host, "sourcebook.calendar.event.define", json!({"event_id": null, "name": "Airport", "other_names": [], "kind": "airport",
        "when": when(20_251_210), "zone": null, "venue": null, "city": null, "subject_ids": [summer]}))["event_id"].as_str().unwrap().to_owned();
    write(&host, "sourcebook.calendar.event.confirm", json!({"event_ids": [candidate], "confirmed": false}));
    // Link: the book sync, then the subject's placement sync (A21).
    archiver_fixture::link(&host, &summer, &[(service.as_str(), link.as_str())], true);
    settle(&host);
    let by_date: BTreeSet<String> = placements(&rig).into_iter().filter(|(e, _, s)| *e == event && s == "by_date").map(|(_, i, _)| i).collect();
    let want: BTreeSet<String> = [0, 1, 2].iter().map(|d| items[d].clone()).collect();
    assert_eq!(by_date, want, "the event day, +1 and +2 only; never before the day or +3");
    assert!(rig.traced("sourcebook_calendar").iter().any(|r| r["kind"] == "placement_sync"), "sync trace rows");
    assert_no_by_date_on_candidates(&rig, "a link");
    let sync = write(&host, "sourcebook.calendar.sync", json!({"subject_id": summer}));
    assert_fields("sync", &sync, &["run_id", "joined"]);
    let report = wait(&host, &sync["run_id"]);
    for field in ["added", "withdrawn", "unchanged", "items_dated", "items_undated", "chunks", "max_hold_ms"] {
        assert!(report["report"].get(field).is_some(), "sync report {field}: {report}");
    }
    let host = restart(&rig, host, "a link and its placement sync");

    // The viewer (A22, A27): item.get events, Not this event (rejected, never re-added), Yes.
    let got = win(&host, "sourcebook.item.get", json!({"item_id": items[&1]}), None);
    assert_fields("item.get events", &got["events"], &ITEM_EVENTS);
    write(&host, "sourcebook.calendar.placement.set", json!({"event_id": event, "action": "reject", "item_ids": [items[&1]]}));
    let yes = write(&host, "sourcebook.calendar.placement.set", json!({"event_id": event, "action": "confirm", "item_ids": [items[&2]]}));
    assert_fields("placement.set", &yes, &["changed", "unchanged", "event_confirmed", "run_id"]);
    settle(&host);
    write(&host, "sourcebook.calendar.sync", json!({"subject_id": summer}));
    settle(&host);
    let states: BTreeMap<String, String> = placements(&rig).into_iter().filter(|(e, _, _)| *e == event).map(|(_, i, s)| (i, s)).collect();
    assert_eq!((states[&items[&1]].as_str(), states[&items[&2]].as_str(), states[&items[&0]].as_str()), ("rejected", "confirmed", "by_date"), "{states:?}");

    // The gallery's event filter and tile marks (A27).
    let gallery = win(&host, "sourcebook.gallery.page", json!({"view": "all", "event_id": event}), None);
    let ids: BTreeSet<String> = gallery["rows"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().to_ascii_lowercase()).collect();
    assert_eq!(ids, [items[&0].clone(), items[&2].clone()].into_iter().collect(), "confirmed and by-date placements; the rejected one not: {gallery}");
    assert_fields("gallery sb_event", &gallery["rows"][0]["sb_event"], &SB_EVENT);
    let range = win(&host, "sourcebook.gallery.page", json!({"view": "all", "from_day": 20_251_101, "to_day": 20_251_231, "place": "seoul"}), None);
    assert_eq!(range["rows"].as_array().unwrap().len(), 2, "{range}");
    let count = win(&host, "sourcebook.gallery.count", json!({"view": "all", "event_id": event}), None);
    assert_eq!(count["total"], 2, "count resolves the event filter as the page does: {count}");

    // Unlink: by-date placements of items leaving the book are withdrawn; confirmed stay. Relink.
    archiver_fixture::link(&host, &summer, &[(service.as_str(), link.as_str())], false);
    settle(&host);
    let states: BTreeMap<String, String> = placements(&rig).into_iter().filter(|(e, _, _)| *e == event).map(|(_, i, s)| (i, s)).collect();
    assert_eq!((states[&items[&0]].as_str(), states[&items[&2]].as_str(), states[&items[&1]].as_str()), ("withdrawn", "confirmed", "rejected"), "{states:?}");
    archiver_fixture::link(&host, &summer, &[(service.as_str(), link.as_str())], true);
    settle(&host);
    assert_eq!(placements(&rig).into_iter().find(|(e, i, _)| *e == event && *i == items[&0]).unwrap().2, "by_date", "relinked: placed by date again");
    // Unconfirm the event: its by-date placements are withdrawn (no placement on a candidate, A19).
    write(&host, "sourcebook.calendar.event.confirm", json!({"event_ids": [event], "confirmed": false}));
    settle(&host);
    assert_no_by_date_on_candidates(&rig, "an unconfirm");
    let host = restart(&rig, host, "viewer answers, unlink, relink and unconfirm");

    // No event yet (A23): the undated item by its download day, the nearest events, one click places.
    let days = win(&host, "sourcebook.calendar.unplaced.days", json!({"subject_id": summer}), None);
    assert_fields("unplaced.days", &days, &["groups.day", "groups.basis", "groups.items", "groups.nearest", "over_limit"]);
    let group = days["groups"].as_array().unwrap().iter().find(|g| g["basis"] == "uploaded").cloned().unwrap_or_else(|| days["groups"][0].clone());
    let one_page = win(&host, "sourcebook.calendar.unplaced.page", json!({"subject_id": summer, "day": group["day"], "basis": group["basis"]}), None);
    assert_fields("unplaced.page", &one_page, &["rows", "next"]);
    let place = write(&host, "sourcebook.calendar.placement.set", json!({"event_id": candidate, "action": "place", "confirm_event": true,
        "book_day": {"subject_id": summer, "day": group["day"], "basis": group["basis"]}}));
    assert_eq!(place["event_confirmed"], true, "{place}");
    assert_eq!(event_states(&rig)[&candidate].0, "confirmed", "Confirm and place confirms the event in the same save");
    if !place["run_id"].is_null() {
        wait(&host, &place["run_id"]);
    }
    assert_no_by_date_on_candidates(&rig, "a one-click place");
    let _host = restart(&rig, host, "a one-click place");
}

#[test]
fn wp0362_attach_from_batch_over_a_j1_bring_in() {
    let _serial = serial();
    let rig = Rig::memory("wp0362_attach_batch");
    let (host, _) = rig.host();
    host.start_upkeep();
    let summer = subject(&host, "person", &[("Summer", true)]);
    // A J1 bring-in through the real register path (WP-0365's store tests).
    let job = adopt_fixture::build(&rig.root.join("jobs"), 500);
    let preview = run_done(&host, "sourcebook.adopt.preview", json!({"job_root": job.task_dir.to_string_lossy()}), None);
    let op = new_op();
    let started = win(&host, "sourcebook.adopt.start", json!({"preview_run_id": preview["run_id"], "report_hash": preview["report"]["report_hash"],
        "copy_allowed": false, "include_unlisted": false, "book_subject_id": summer}), Some(&op));
    assert_eq!(wait(&host, &json!(op))["state"], "done");
    let batch = started["batch_id"].as_str().unwrap().to_owned();
    // Claimed days by an independent read of the captures (kept and small, not hidden).
    let rows: Vec<(u32, String, String)> = serde_json::from_value(rig.sql("SELECT VALUE [claim_day, lane, <string>item_id] FROM sb_capture WHERE batch_id = $b;",
        json!({"b": batch}))[0].clone()).unwrap();
    let mut by_day: BTreeMap<u32, usize> = BTreeMap::new();
    rows.iter().filter(|(d, lane, _)| *d > 0 && lane != "rejects").for_each(|(d, _, _)| *by_day.entry(*d).or_default() += 1);
    let mut days = by_day.keys().copied();
    let (confirmed_day, unconfirmed_day) = (days.next().expect("a claimed day"), days.next());
    let event = define(&host, "Inkigayo", confirmed_day, &[&summer])["event_id"].as_str().unwrap().to_owned();
    if let Some(day) = unconfirmed_day {
        let id = define(&host, "Music Core", day, &[&summer])["event_id"].as_str().unwrap().to_owned();
        write(&host, "sourcebook.calendar.event.confirm", json!({"event_ids": [id], "confirmed": false}));
    }
    let attach = win(&host, "sourcebook.calendar.attach_batch.preview", json!({"batch_id": batch, "subject_id": summer}), None);
    assert_fields("attach_batch.preview", &attach, &["preview_hash", "days_one_event", "pictures_to_place", "days_unconfirmed_only", "days_no_event",
        "pictures_no_event", "pictures_no_day", "already_placed"]);
    assert_eq!(attach["pictures_to_place"].as_u64(), Some(by_day[&confirmed_day] as u64), "{attach}");
    let run = write(&host, "sourcebook.calendar.attach_batch.start", json!({"batch_id": batch, "subject_id": summer, "preview_hash": attach["preview_hash"]}));
    let done = wait(&host, &run["run_id"]);
    for field in ["placed", "unchanged", "chunks", "max_hold_ms"] {
        assert!(done["report"].get(field).is_some(), "{field}: {done}");
    }
    let placed = placements(&rig).into_iter().filter(|(e, _, s)| *e == event && s == "by_date").count();
    assert_eq!(placed, by_day[&confirmed_day], "by_date with how old_list on the confirmed day");
    assert_no_by_date_on_candidates(&rig, "attach from batch");
    // Repeatable: a rerun with nothing changed writes nothing.
    let seq = last_seq(&host);
    let again = win(&host, "sourcebook.calendar.attach_batch.preview", json!({"batch_id": batch, "subject_id": summer}), None);
    let rerun = write(&host, "sourcebook.calendar.attach_batch.start", json!({"batch_id": batch, "subject_id": summer, "preview_hash": again["preview_hash"]}));
    wait(&host, &rerun["run_id"]);
    assert_eq!(last_seq(&host), seq, "a second attach from batch writes nothing");
    let _host = restart(&rig, host, "attach from batch");
}
