//! WP-0361 (VV-0361-TD-024, TD-025; the WP-0364 D1 lesson): the startup repair and Check now read
//! back every field of the eight new kinds and subject notes exactly as the journal lines carry
//! them, on the pinned SurrealDB 4.0.1 server: saves made by the real planners repair to nothing,
//! lines of saves that never committed are voided, a book row gone with its item keeps its lines,
//! and lines of an unknown kind are skipped and counted.

mod support;

use std::collections::BTreeMap;

use serde_json::{json, Value};
use support::{id, Store};
use voxvulgi_annotations::{commit_outcome, CommitOutcome, ItemIdentity, NoteTarget, PlanOutcome, SaveContext};
use voxvulgi_journal::Line;
use voxvulgi_kernel::{EntryDraft, EntryKind, StorePort};
use voxvulgi_sourcebook::repair::{field_key, plan_repair, read_rows, FieldKey};
use voxvulgi_sourcebook::verify::{covers, row_values};
use voxvulgi_subjects::plan::{plan_book, plan_member, plan_source_def, plan_source_link, plan_subject_define, plan_subject_state};
use voxvulgi_subjects::rows::{source_rows, subject_rows_by_key};
use voxvulgi_subjects::{profile_link, BookBasis, BookDates, SubjectKind, SubjectRow};

fn ctx(n: u32) -> SaveContext {
    SaveContext { save_id: id(1_000 + n), op_id: id(2_000 + n), op_hash: format!("{n:064x}"), actor: "operator".into(), actor_verified: true, at_ms: 1_764_000_000_000 }
}

fn line(seq: u64, e: EntryDraft) -> Line {
    Line { v: 1, seq, prev: "0".repeat(64), at_ms: e.at_ms, save_id: e.save_id, op_id: e.op_id, actor: e.actor, actor_verified: e.actor_verified,
        kind: e.kind, key: e.key, field: e.field, rev: e.rev, after: e.after }
}

/// Appends a plan's lines and, unless `crash`, commits it (as the save sequence: lines first).
fn save(store: &Store, outcome: PlanOutcome, lines: &mut Vec<Line>, crash: bool) -> Vec<u64> {
    let PlanOutcome::Planned(plan) = outcome else { panic!("nothing planned") };
    let seqs: Vec<u64> = plan.entries.iter().enumerate().map(|(i, _)| lines.len() as u64 + 1 + i as u64).collect();
    lines.extend(plan.entries.iter().cloned().zip(&seqs).map(|(e, seq)| line(*seq, e)));
    if !crash {
        let results = store.commit(plan.commit_sql, plan.params.clone()).unwrap();
        assert_eq!(commit_outcome(&plan, &results).unwrap(), CommitOutcome::Applied);
    }
    seqs
}

fn subject(store: &Store, sid: &str) -> SubjectRow {
    subject_rows_by_key(store, &[sid.to_owned()]).unwrap().remove(0)
}

fn identity(item: &str) -> ItemIdentity {
    ItemIdentity { item_id: item.into(), media_path: Some(format!("m/{item}.jpg")), service: Some("youtube".into()), media_id: Some(format!("v{item}")), hash: None, created_at_ms: 7 }
}

/// Every journaled kind of WP-0361 saved once through its planner.
fn fixture(store: &Store) -> (Vec<Line>, String) {
    let (s, g) = (id(1), id(2));
    store.lib("i1", 7, "m/i1.jpg", false);
    store.lib("i2", 7, "m/i2.jpg", false);
    let mut lines = Vec::new();
    let names = [("Summer".to_owned(), true), ("\u{1109}\u{1165}\u{1106}\u{1165}".to_owned(), false)];
    save(store, plan_subject_define(&s, None, &names, SubjectKind::Person, Some("2004-02-29"), 0, None, false, &ctx(1)).unwrap(), &mut lines, false);
    save(store, plan_subject_define(&g, None, &[("ODD YOUTH".to_owned(), true)], SubjectKind::Group, None, 0, None, false, &ctx(2)).unwrap(), &mut lines, false);
    save(store, plan_member(&subject(store, &g), &subject(store, &s), None, true, &ctx(3)).unwrap(), &mut lines, false);
    let link = profile_link("youtube", "https://www.youtube.com/@ODD_YOUTH/shorts", None);
    save(store, plan_source_def(None, &link, "ODD YOUTH shorts", &ctx(4)).unwrap(), &mut lines, false);
    let source = source_rows(store, &[voxvulgi_subjects::source_key(&link.link)]).unwrap().remove(0);
    save(store, plan_source_link(&subject(store, &s), &source, None, true, &ctx(5)).unwrap(), &mut lines, false);
    let dates = BookDates { upload_at_ms: Some(5), item_created_at_ms: 7 };
    let items = [
        (identity("i1"), None, Some(BookBasis::new([source.source_key.clone()], [], false)), None, dates),
        (identity("i2"), None, Some(BookBasis::new([], [], true)), Some(true), dates),
    ];
    save(store, plan_book(&items, &subject(store, &s), &ctx(6)).unwrap(), &mut lines, false);
    let current: Option<voxvulgi_annotations::NoteRow> = None;
    save(store, voxvulgi_annotations::plan_note_set(NoteTarget::Subject(s.clone()), "her own channel", 0, current.as_ref(), &ctx(7)).unwrap(), &mut lines, false);
    (lines, s)
}

fn latest(lines: &[Line]) -> BTreeMap<FieldKey, Value> {
    lines.iter().filter_map(|l| field_key(l).map(|k| (k, l.after.clone()))).collect()
}

#[test]
fn wp0361_repair_every_new_kind_read_back() {
    let store = Store::start();
    let (mut lines, s) = fixture(&store);
    let kinds: Vec<&str> = lines.iter().map(|l| l.kind.as_str()).collect();
    for kind in ["subject.names", "subject.info", "subject.state", "subject.member", "source.def", "source.link", "book.member", "book.hidden", "note.text"] {
        assert!(kinds.contains(&kind), "the fixture saves {kind}: {kinds:?}");
    }
    let (rows, gone) = read_rows(&store, &lines).unwrap();
    let plan = plan_repair(&lines, &rows, &gone);
    assert!(plan.voids.is_empty() && plan.repairs.is_empty(), "every field reads back equal: {:?} {:?}", plan.voids, plan.repairs);
    for (key, after) in latest(&lines) {
        assert_eq!(rows.get(&key).map(|r| &r.value), Some(&after), "{key:?}");
    }
    // A crash between append and commit for each kind: exactly those lines are voided.
    let mut crashed = Vec::new();
    let s_row = subject(&store, &s);
    crashed.extend(save(&store, plan_subject_define(&s, Some(&s_row), &[("Summer".to_owned(), false)], SubjectKind::Person, None, s_row.rev, None, false, &ctx(8)).unwrap(), &mut lines, true));
    crashed.extend(save(&store, plan_subject_state(&s_row, "deleted", &ctx(9)).unwrap(), &mut lines, true));
    let book = voxvulgi_sourcebook::book_filters::book_marks(&store, &s, &["i2".to_owned()]).unwrap().remove("i2");
    crashed.extend(save(&store, plan_book(&[(identity("i2"), book, Some(BookBasis::new([], [], false)), Some(false), BookDates { upload_at_ms: Some(5), item_created_at_ms: 7 })], &s_row, &ctx(10)).unwrap(), &mut lines, true));
    // A line of a kind this build does not know (a later packet's) is skipped and counted.
    let mut unknown = lines[0].clone();
    unknown.seq = lines.len() as u64 + 1;
    unknown.kind = EntryKind::from_wire("future.kind");
    lines.push(unknown);
    let (rows, gone) = read_rows(&store, &lines).unwrap();
    let plan = plan_repair(&lines, &rows, &gone);
    crashed.sort_unstable();
    assert_eq!(plan.voids, crashed);
    assert!(plan.repairs.is_empty());
    assert_eq!(plan.unknown_kind_lines, 1);
}

#[test]
fn wp0361_repair_book_row_gone_with_item_keeps_lines() {
    let store = Store::start();
    let (mut lines, s) = fixture(&store);
    let s_row = subject(&store, &s);
    let dates = BookDates { upload_at_ms: None, item_created_at_ms: 7 };
    // Committed lines of an item whose library row the archive admin deleted later (the row of the
    // book is gone too): kept. Uncommitted lines of an item that exists: voided.
    let gone = save(&store, plan_book(&[(identity("gone1"), None, Some(BookBasis::new([], [], true)), Some(true), dates)], &s_row, &ctx(20)).unwrap(), &mut lines, true);
    let voided = save(&store, plan_book(&[(identity("i9"), None, Some(BookBasis::new([], [], true)), None, dates)], &s_row, &ctx(21)).unwrap(), &mut lines, true);
    store.lib("i9", 9, "m/i9.jpg", false);
    let (rows, items_gone) = read_rows(&store, &lines).unwrap();
    assert!(items_gone.contains("gone1") && !items_gone.contains("i9"));
    let plan = plan_repair(&lines, &rows, &items_gone);
    assert_eq!(plan.voids, voided, "lines of a book row gone with its item are kept: {gone:?}");
}

#[test]
fn wp0361_verify_rows_subject_kinds() {
    let store = Store::start();
    let (lines, s) = fixture(&store);
    let folded = latest(&lines);
    let keys: Vec<FieldKey> = folded.keys().cloned().collect();
    assert!(keys.iter().all(covers), "Check now covers every new kind and subject notes");
    assert!(!covers(&(EntryKind::NoteText, "i1".into(), "text".into())), "item notes stay with the host's reads");
    assert_eq!(row_values(&store, &keys).unwrap(), folded, "Check now is equal");
    // Planted differences are reported per kind and subject.
    store.sql("UPDATE type::record('sb_book_item', $k) SET basis.added = false, hidden_in_book = false RETURN NONE;", json!({"k": format!("{s}.i2")}));
    store.sql("UPDATE type::record('sb_member', $k) SET linked = false RETURN NONE;", json!({"k": format!("{}.{s}", id(2))}));
    let now = row_values(&store, &keys).unwrap();
    let differ: Vec<(&str, String)> = keys.iter().filter(|k| now.get(*k) != folded.get(*k)).map(|k| (k.0.as_str(), k.1.clone())).collect();
    assert_eq!(differ, [("subject.member", format!("{}.{s}", id(2))), ("book.member", format!("{s}.i2")), ("book.hidden", format!("{s}.i2"))]);
}
