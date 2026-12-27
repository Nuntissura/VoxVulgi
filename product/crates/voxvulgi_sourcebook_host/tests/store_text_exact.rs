//! WP-0372 store text exactly, on the pinned server over `/rpc` (A04, A05, A07, A08;
//! VV-0372-TD-002 to TD-006, TD-010):
//! - every fixed planner field is written with each risky shape through its planner and commit and
//!   read back equal, `type::of` `string` (notes, tag and album names and folds, the link and every
//!   table's actor, subject names, name, fold and begin date, source profile link, profile id and
//!   label through the subjects commit and adopt's `merge_plans`, calendar actor, fetched
//!   `store_path`, `sb_host` host and wait reason);
//! - rows stored typed before WP-0372 (written raw, as the planners did) are still found by the
//!   fold lookups, the tag commit's fold check and Find, with no refusal and no duplicate;
//! - a restore drill: risky notes, tags and subject names on A, plus a note stored as a datetime
//!   that the startup repair records, restored into a fresh B exactly.

mod archiver_fixture;
mod store_harness;

use std::time::Duration;

use serde_json::{json, Map, Value};
use store_harness::{call, copy_folder, insert, item, op, primary_of, run_to_end, tag_define, Rig};
use voxvulgi_annotations::tags::{fold_tag_name, normalise_tag_name, plan_tag_define, plan_tag_links, TagKind, FOLD_HELD_REV};
use voxvulgi_annotations::{commit_outcome, normalise_note_text, plan_note_set, CommitOutcome, ItemIdentity, PlanOutcome, SaveContext, WritePlan};
use voxvulgi_kernel::text::{split_text, text};
use voxvulgi_kernel::{EntryDraft, EntryKind, StorePort};
use voxvulgi_subjects::{plan, reads, ProfileLink, SubjectKind};

const UUID: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";

/// The risky shapes of VV-0372-TD-006 (the long one per field limit).
fn shapes(long: usize) -> Vec<String> {
    let mut out: Vec<String> = ["2004-02-29", "2026-08-15T08:46:44Z", "a:b", "mailto:x", "tel:123", "x:@summer", UUID, "D:\\x", "D:\\\\x", "250426", "\u{D55C}\u{AD6D}\u{C5B4} e\u{301}"]
        .iter().map(|s| s.to_string()).collect();
    out.push(format!("{}2004-02-29", "L".repeat(long - 10)));
    out
}

fn id(n: usize) -> String {
    format!("{n:08x}-0372-4000-8000-000000000000")
}

fn ctx(actor: &str) -> SaveContext {
    let fresh = uuid::Uuid::new_v4().to_string();
    SaveContext { save_id: fresh.clone(), op_id: fresh, op_hash: "a".repeat(64), actor: actor.into(), actor_verified: true, at_ms: 1_765_000_000_000 }
}

fn identity(item_id: &str) -> ItemIdentity {
    ItemIdentity { item_id: item_id.into(), media_path: Some(format!("D_media/{item_id}.jpg")), service: None, media_id: None, hash: None, created_at_ms: 7 }
}

fn planned(outcome: PlanOutcome) -> WritePlan {
    match outcome {
        PlanOutcome::Planned(plan) => plan,
        other => panic!("expected a plan, got {other:?}"),
    }
}

fn commit(port: &dyn StorePort, plan: &WritePlan) -> CommitOutcome {
    let results = port.commit(plan.commit_sql, plan.params.clone()).unwrap_or_else(|e| panic!("{}: {e:?}", plan.commit_sql));
    commit_outcome(plan, &results).unwrap()
}

fn applied(port: &dyn StorePort, outcome: PlanOutcome) {
    assert_eq!(commit(port, &planned(outcome)), CommitOutcome::Applied);
}

/// `[value, type::of(value)]` of `field` of one record.
fn stored(rig: &Rig, table: &str, key: &str, field: &str) -> (Value, String) {
    let rows = rig.sql(&format!("SELECT VALUE [{field}, type::of({field})] FROM type::record($t, $k);"), json!({"t": table, "k": key}));
    let pair = &rows[0][0];
    (pair[0].clone(), pair[1].as_str().unwrap_or_default().to_owned())
}

fn assert_text(rig: &Rig, table: &str, key: &str, field: &str, want: &str) {
    let (value, kind) = stored(rig, table, key, field);
    assert_eq!((value, kind.as_str()), (json!(want), "string"), "{table}:{key}.{field}");
}

#[test]
fn wp0372_planner_fields_round_trip_exact() {
    let rig = Rig::memory("wp0372_fields");
    let (host, _) = rig.host();
    let port = rig.port();
    let group = id(9_000);
    applied(port, plan::plan_subject_define(&group, None, &[("WP-0372 group".into(), true)], SubjectKind::Group, None, 0, None, false, &ctx("operator")).unwrap());
    let group_row = reads::subject_row(port, &group).unwrap().unwrap();
    for (i, shape) in shapes(2_048).iter().enumerate() {
        let actor: String = shape.chars().take(80).collect();
        let short: String = shape.chars().take(64).collect();
        // sb_note.text and actor
        let item = format!("wp0372-item-{i}");
        applied(port, plan_note_set(&identity(&item), shape, 0, None, &ctx(&actor)).unwrap());
        assert_text(&rig, "sb_note", &format!("item.{item}"), "text", &normalise_note_text(shape).unwrap());
        assert_text(&rig, "sb_note", &format!("item.{item}"), "actor", &actor);
        // tag and album: name, name_fold, actor; the link row's actor
        let (tag, kind) = (id(i), if i % 2 == 0 { TagKind::Tag } else { TagKind::Album });
        let name = normalise_tag_name(&short).unwrap();
        applied(port, plan_tag_define(&tag, kind, None, None, &short, 0, &ctx(&actor)).unwrap());
        assert_text(&rig, "tag", &tag, "name", &name);
        assert_text(&rig, "tag", &tag, "name_fold", &fold_tag_name(&name));
        assert_text(&rig, "tag", &tag, "actor", &actor);
        let row = voxvulgi_sourcebook::tags::tag_row(port, &tag).unwrap();
        assert_eq!((row.name.as_str(), row.name_fold.as_str()), (name.as_str(), fold_tag_name(&name).as_str()), "read back by the crate's reader");
        let pos = (kind == TagKind::Album).then(|| "a1".to_owned());
        applied(port, plan_tag_links(&[(identity(&item), None, pos)], &row, true, &ctx(&actor)).unwrap());
        assert_text(&rig, "library_item_tag", &format!("{tag}.{item}"), "actor", &actor);
        // sb_subject: names[], name, name_fold, begin_date, actor
        let subject = id(1_000 + i);
        let begin = if i % 2 == 0 { "2004-02-29" } else { "2004-02" };
        let two: String = format!("2 {short}").chars().take(64).collect();
        applied(port, plan::plan_subject_define(&subject, None, &[(short.clone(), true), (two.clone(), false)], SubjectKind::Person, Some(begin), 0, None, false, &ctx(&actor)).unwrap());
        let second = normalise_tag_name(&two).unwrap();
        assert_text(&rig, "sb_subject", &subject, "name", &name);
        assert_text(&rig, "sb_subject", &subject, "name_fold", &fold_tag_name(&name));
        assert_text(&rig, "sb_subject", &subject, "begin_date", begin);
        assert_text(&rig, "sb_subject", &subject, "actor", &actor);
        for (n, want) in [(0, &name), (1, &second)] {
            assert_text(&rig, "sb_subject", &subject, &format!("names[{n}].name"), want);
            assert_text(&rig, "sb_subject", &subject, &format!("names[{n}].fold"), &fold_tag_name(want));
        }
        let read = reads::subject_row(port, &subject).unwrap().unwrap();
        assert_eq!((read.name.as_str(), read.begin_date.as_deref(), read.names[1].name.as_str()), (name.as_str(), Some(begin), second.as_str()));
        // sb_member and sb_source_link actor
        applied(port, plan::plan_member(&group_row, &read, None, true, &ctx(&actor)).unwrap());
        assert_text(&rig, "sb_member", &voxvulgi_subjects::member_key(&group, &subject), "actor", &actor);
        // sb_source: profile link, profile id, label (even: subjects commit; odd: adopt merge_plans)
        let link = ProfileLink { service: "instagram".into(), link: shape.clone(), profile_id: Some(shape.clone()) };
        let label: String = shape.trim().chars().take(256).collect();
        let source = planned(plan::plan_source_def(None, &link, shape, &ctx(&actor)).unwrap());
        let source = if i % 2 == 0 { source } else { planned(voxvulgi_adopt::plans::merge_plans(vec![PlanOutcome::Planned(source)], json!({})).unwrap()) };
        assert_eq!(commit(port, &source), CommitOutcome::Applied);
        let key = voxvulgi_subjects::source_key(shape);
        for (field, want) in [("profile_link", shape.as_str()), ("profile_id", shape.as_str()), ("label", label.as_str()), ("actor", actor.as_str())] {
            assert_text(&rig, "sb_source", &key, field, want);
        }
        let source_row = voxvulgi_subjects::rows::source_rows(port, &[key.clone()]).unwrap().remove(0);
        assert_eq!((source_row.profile_link.as_str(), source_row.label.as_str()), (shape.as_str(), label.as_str()));
        applied(port, plan::plan_source_link(&read, &source_row, None, true, &ctx(&actor)).unwrap());
        assert_text(&rig, "sb_source_link", &voxvulgi_subjects::link_key_of(&subject, &key), "actor", &actor);
        // calendar actor (every calendar planner ends in calendar_plan)
        let event = format!("{i:064x}");
        let cal = voxvulgi_calendar::plans::CalRow {
            table: "sb_event", key: event.clone(), expected_rev: 0, fields: json!({"rev": 1, "actor": actor}), text: json!({"name": voxvulgi_calendar::plans::guard(&short)}),
        };
        applied(port, voxvulgi_calendar::plans::calendar_plan(Vec::new(), vec![cal], json!({})).unwrap());
        assert_text(&rig, "sb_event", &event, "actor", &actor);
        assert_text(&rig, "sb_event", &event, "name", &short);
        // sb_fetched.store_path, as fetch_plan sends it (fields with the text keys split off)
        let mut fields = json!({"fetch_id": event, "rev": 1, "store_path": shape});
        let mut texts = json!({"picture_link": text("p"), "page_link": text("q"), "source_id": text("s"), "source_url": text("u"), "job_id": text("j")});
        split_text(&mut fields, &mut texts);
        rig.write(voxvulgi_adopt::fetched::FETCH_COMMIT_SQL, json!({"rows": [{"key": event, "expected_rev": 0, "fields": fields, "text": texts}]}));
        assert_text(&rig, "sb_fetched", &event, "store_path", shape);
        // sb_host host and wait_reason, as SbHostStore::save sends them
        let key = voxvulgi_gates::pace::host_record_key(shape);
        let mut row = json!({"host": shape, "wait_reason": shape, "next_allowed_ms": 1, "wait_until_ms": null, "wait_level": 0, "wait_status": null, "day": 1, "pages": 0, "pictures": 0, "updated_at_ms": 1});
        let mut texts = Value::Null;
        split_text(&mut row, &mut texts);
        rig.write(voxvulgi_gates::pace::SAVE_HOST_SQL, json!({"key": key, "row": row, "text": texts}));
        assert_text(&rig, "sb_host", &key, "host", shape);
        assert_text(&rig, "sb_host", &key, "wait_reason", shape);
        let read = rig.sql(voxvulgi_gates::pace::READ_HOST_SQL, json!({"key": key}));
        assert_eq!((read[0][0]["host"].clone(), read[0][0]["wait_reason"].clone()), (json!(shape), json!(shape)));
    }
    // A null wait reason stays null (never sliced).
    let mut row = json!({"host": "h", "wait_reason": null, "day": 1});
    let mut texts = Value::Null;
    split_text(&mut row, &mut texts);
    rig.write(voxvulgi_gates::pace::SAVE_HOST_SQL, json!({"key": "nullreason", "row": row, "text": texts}));
    assert_eq!(stored(&rig, "sb_host", "nullreason", "wait_reason"), (Value::Null, "null".into()));
    // No Sourcebook text field anywhere is stored as a datetime, record or uuid.
    for (table, fields) in [
        ("sb_note", "text, actor"), ("tag", "name, name_fold, actor"), ("library_item_tag", "actor"), ("sb_subject", "name, name_fold, begin_date, actor, names[0].name, names[1].fold"),
        ("sb_member", "actor"), ("sb_source", "profile_link, profile_id, label, actor"), ("sb_source_link", "actor"), ("sb_event", "name, actor"), ("sb_fetched", "store_path"), ("sb_host", "host"),
    ] {
        let checks: Vec<String> = fields.split(", ").map(|f| format!("type::of({f})")).collect();
        let types = rig.sql(&format!("SELECT VALUE [{}] FROM {table};", checks.join(", ")), json!({}));
        let all: Vec<String> = types[0].as_array().unwrap().iter().flat_map(|r| r.as_array().unwrap().iter().map(|t| t.as_str().unwrap().to_owned())).collect();
        assert!(all.iter().filter(|t| *t == "string").count() >= 12, "{table}: {all:?}");
        assert!(all.iter().all(|t| matches!(t.as_str(), "string" | "null" | "none")), "{table}: no datetime, record or uuid: {all:?}");
    }
    host.shutdown(Duration::from_secs(2));
}

/// Writes a row as the planners did before WP-0372 (free text as a plain parameter).
fn raw(rig: &Rig, table: &str, key: &str, fields: Value) {
    rig.write("UPSERT type::record($t, $k) MERGE $f RETURN NONE;", json!({"t": table, "k": key, "f": fields}));
}

#[test]
fn wp0372_legacy_typed_rows_found_without_duplicates() {
    let rig = Rig::memory("wp0372_legacy");
    let (host, _) = rig.host();
    let port = rig.port();
    // Tags stored typed before WP-0372: record, datetime, uuid.
    let legacy = [("a:b", "record", id(1)), ("2004-02-29", "datetime", id(2)), (UUID, "uuid", id(3))];
    for (name, _, tag) in &legacy {
        raw(&rig, "tag", tag, json!({"vv_id": tag, "name": name, "name_fold": name, "kind": "tag", "sb_state": "active", "merged_into": null, "rev": 1, "field_save": {}}));
    }
    for (name, kind, tag) in &legacy {
        assert_eq!(stored(&rig, "tag", tag, "name_fold").1, *kind, "{name} is a legacy {kind} row");
        let found = voxvulgi_sourcebook::tags::active_by_fold(port, TagKind::Tag, name).unwrap().expect("found");
        assert_eq!((found.tag_id.as_str(), found.name_fold.as_str()), (tag.as_str(), *name), "the lookup by fold finds the old row");
        let mapped = port.read(&voxvulgi_restore::ladder_tags::by_fold_sql(1), json!({"k0": "tag", "f0": name, "g0": text(name)})).unwrap();
        assert_eq!(mapped[0][0]["tag_id"], json!(tag), "restore's name rung finds the old row");
        // the host's define answers the old tag: no duplicate
        let answer = call(&host, "sourcebook.tag.define", json!({"tag_id": null, "kind": "tag", "name": name, "expected_rev": 0}), Some(&op())).unwrap();
        assert_eq!((answer["tag_id"].clone(), answer["created"].clone()), (json!(tag), json!(false)), "{answer}");
        // the commit's fold check holds the old row by its raw arm
        let plan = planned(plan_tag_define(&id(50), TagKind::Tag, None, None, name, 0, &ctx("operator")).unwrap());
        assert_eq!(commit(port, &plan), CommitOutcome::Stale { current: vec![(id(50), FOLD_HELD_REV)] });
    }
    assert_eq!(rig.sql("SELECT count() FROM tag GROUP ALL;", json!({}))[0][0]["count"], 3, "no tag was added");
    // Both forms hold one fold: the text row is preferred.
    raw(&rig, "tag", &id(4), json!({"vv_id": id(4), "name": "c:d", "name_fold": "c:d", "kind": "album", "sb_state": "active", "rev": 1}));
    rig.write("UPSERT type::record('tag', $k) MERGE {vv_id: $k, name: 'c:d', name_fold: 'c:d', kind: 'album', sb_state: 'active', rev: 1} RETURN NONE;", json!({"k": id(5)}));
    assert_eq!((stored(&rig, "tag", &id(4), "name_fold").1.as_str(), stored(&rig, "tag", &id(5), "name_fold").1.as_str()), ("record", "string"));
    assert_eq!(voxvulgi_sourcebook::tags::active_by_fold(port, TagKind::Album, "c:d").unwrap().unwrap().tag_id, id(5));
    // Ordinary text: created once, then found.
    let red = tag_define(&host, "tag", "Red Gown");
    assert_eq!(tag_define(&host, "tag", "red gown"), red);
    // A subject stored typed: similar finds it, so a define without confirm answers it.
    let subject = id(100);
    raw(&rig, "sb_subject", &subject, json!({"subject_id": subject, "kind": "person", "names": [{"name": "mailto:x", "fold": "mailto:x", "match": true}],
        "name": "mailto:x", "name_fold": "mailto:x", "begin_date": "2004-02-29", "sb_state": "active", "rev": 1, "field_save": {}}));
    assert_eq!(stored(&rig, "sb_subject", &subject, "name_fold").1, "record");
    let similar = reads::similar_subject(port, SubjectKind::Person, "mailto:x", None).unwrap().expect("similar");
    assert_eq!((similar.subject_id.as_str(), similar.begin_date.as_deref()), (subject.as_str(), Some("2004-02-29")), "stored_date reads the legacy datetime back as written");
    let answer = call(&host, "sourcebook.subject.define", json!({"subject_id": null, "kind": "person", "names": [{"name": "mailto:x", "match": true}], "begin_date": null,
        "expected_rev": 0, "confirm_duplicate": false}), Some(&op())).unwrap();
    assert_eq!(answer["similar"][0]["subject_id"], json!(subject), "{answer}");
    assert_eq!(rig.sql("SELECT count() FROM sb_subject GROUP ALL;", json!({}))[0][0]["count"], 1);
    // Find: notes stored typed never refuse the statement and are found by their rendered text,
    // beside notes stored exactly.
    let items: Vec<Value> = (0..6).map(|i| item(&format!("find-{i}"), 100 + i, &format!("D_media/find-{i}.jpg"), false)).collect();
    insert(&rig, "library_item", &items);
    for (i, note) in ["a:b", "2004-02-29", UUID].iter().enumerate() {
        raw(&rig, "sb_note", &format!("item.find-{i}"), json!({"target_kind": "item", "target_id": format!("find-{i}"), "text": note, "rev": 1}));
        applied(port, plan_note_set(&identity(&format!("find-{}", i + 3)), note, 0, None, &ctx("operator")).unwrap());
        assert_eq!(stored(&rig, "sb_note", &format!("item.find-{}", i + 3), "text"), (json!(note), "string".into()));
    }
    for (needle, want) in [("a:b", vec!["find-3", "find-0"]), ("2004-02-29", vec!["find-4", "find-1"]), (UUID, vec!["find-5", "find-2"]), ("0F8FAD5B", vec!["find-5", "find-2"])] {
        assert_eq!(voxvulgi_sourcebook::find::note_hits(port, needle, 100).unwrap(), want, "{needle}");
    }
    host.shutdown(Duration::from_secs(2));
}

fn note_line(item_id: &str, rev: u64, text: &str, save: &str) -> EntryDraft {
    let mut key = Map::new();
    for (k, v) in [("item_id", json!(item_id)), ("media_path", Value::Null), ("service", Value::Null), ("media_id", Value::Null), ("hash", Value::Null)] {
        key.insert(k.into(), v);
    }
    EntryDraft { kind: EntryKind::NoteText, key, field: "text".into(), rev, after: json!(text), save_id: save.into(), op_id: None, actor: "operator".into(), actor_verified: true, at_ms: 1 }
}

#[test]
fn wp0372_restore_drill_writes_exact_text() {
    let _serial = archiver_fixture::serial();
    let shapes = shapes(64);
    let items: Vec<Value> = (0..=shapes.len()).map(|i| item(&format!("drill-{i}"), 1_000 + i as i64, &format!("D_media/drill-{i}.jpg"), false)).collect();
    let a = Rig::memory("wp0372_drill_a");
    let (host_a, _) = a.host();
    insert(&a, "library_item", &items);
    let mut tags = Vec::new();
    let mut subjects = Vec::new();
    for (i, shape) in shapes.iter().enumerate() {
        call(&host_a, "sourcebook.note.set", json!({"item_id": format!("drill-{i}"), "text": shape, "expected_rev": 0}), Some(&op())).unwrap();
        tags.push((tag_define(&host_a, if i % 2 == 0 { "tag" } else { "album" }, shape), normalise_tag_name(shape).unwrap()));
        subjects.push((archiver_fixture::subject(&host_a, "person", &[(shape, true)]), normalise_tag_name(shape).unwrap()));
    }
    host_a.shutdown(Duration::from_secs(2));
    drop(host_a);
    // The startup-repair date case (voxvulgi_sourcebook repair.rs: a Repair line's after is the
    // row's value): a note stored as a datetime before WP-0372 whose commit outcome was unknown.
    let dated = format!("drill-{}", shapes.len());
    let save = "00000372-0000-4000-8000-000000000000";
    {
        let primary = a.paths.base_dir.join("sourcebook_data").join("safety_copy");
        let mirror = a.paths.base_dir.join("sourcebook").join("safety_copy_mirror");
        let journal = voxvulgi_journal::Journal::open(voxvulgi_journal::JournalConfig::new(primary, mirror)).unwrap();
        let line = journal.append(&[note_line(&dated, 1, "2004-02-29", save)]).unwrap();
        journal.append_void(&[line[0].seq], "operator", 1).unwrap();
    }
    raw(&a, "sb_note", &format!("item.{dated}"), json!({"target_kind": "item", "target_id": dated, "text": "2004-02-29", "rev": 1, "field_save": {"text": save}, "updated_at_ms": 1}));
    assert_eq!(stored(&a, "sb_note", &format!("item.{dated}"), "text").1, "datetime");
    let (host_a, report) = a.host();
    assert_eq!(report.repair.repaired, 1, "{report:?}");
    host_a.shutdown(Duration::from_secs(2));
    // B: a fresh profile restored from a copy of A's primary.
    let b = Rig::memory("wp0372_drill_b");
    let (host_b, _) = b.host();
    insert(&b, "library_item", &items);
    let source = b.paths.base_dir.join("copy_of_a");
    copy_folder(&primary_of(&a), &source);
    let run = run_to_end(&host_b, "sourcebook.restore.run", json!({"source_dir": source}), Some(&op()));
    assert_eq!(run["state"], "done", "{run}");
    if let Some(sync) = run["report"].get("book_sync_run_id").filter(|v| !v.is_null()) {
        archiver_fixture::wait_run(&host_b, sync);
    }
    for (i, shape) in shapes.iter().enumerate() {
        assert_text(&b, "sb_note", &format!("item.drill-{i}"), "text", shape);
        let (tag, name) = &tags[i];
        assert_text(&b, "tag", tag, "name", name);
        assert_text(&b, "tag", tag, "name_fold", &fold_tag_name(name));
        let (subject, name) = &subjects[i];
        assert_text(&b, "sb_subject", subject, "name", name);
        assert_text(&b, "sb_subject", subject, "names[0].name", name);
    }
    // The repaired line recorded the datetime's rendered value; the restore stores that text.
    assert_text(&b, "sb_note", &format!("item.{dated}"), "text", "2004-02-29T00:00:00Z");
    assert_text(&b, "sb_note", &format!("item.{dated}"), "actor", "restore");
    let verify = call(&host_b, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "{verify}");
    host_b.shutdown(Duration::from_secs(2));
}

/// A batch row whose run counts alone changed carries no text (adopt `plan_batch`): the commit
/// must apply it, not refuse on `string::slice(NONE, 1)`; the stored text stays exact.
#[test]
fn wp0372_adopt_batch_counts_only_commit_applies() {
    let rig = Rig::memory("wp0372_batch_counts");
    let (host, _) = rig.host();
    let sql = voxvulgi_adopt::plans::ADOPT_COMMIT_SQL;
    let first = json!({"rows": [{"table": "sb_adopt_batch", "key": "b1", "expected_rev": 0,
        "fields": {"batch_id": "b1", "rev": 1, "planned": 0, "failed": 0},
        "text": {"label": "~2004-02-29", "root_display": "~a:b", "store_root": "~D:\\x"}}]});
    rig.write(sql, first);
    let counts = json!({"rows": [{"table": "sb_adopt_batch", "key": "b1", "expected_rev": 1,
        "fields": {"planned": 7, "failed": 2}, "text": Value::Null}]});
    rig.write(sql, counts);
    let row = rig.sql("SELECT planned, failed, label, root_display, store_root, type::of(label) AS kind FROM ONLY sb_adopt_batch:b1;", json!({}));
    assert_eq!(row[0], json!({"planned": 7, "failed": 2, "label": "2004-02-29", "root_display": "a:b", "store_root": "D:\\x", "kind": "string"}), "{row:?}");
    host.shutdown(Duration::from_secs(2));
}
