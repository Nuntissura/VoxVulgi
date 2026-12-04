//! WP-0361 (decision bulk-book, VV-0361-TD-032): book_add, book_remove_added, book_hide and
//! book_show on a selection and on a view in chunks of 200 with cancel, "still from a source"
//! counted, the single-save planner of `sourcebook.book.set`, and Undo writing back only rows that
//! still hold the run's value, on the pinned SurrealDB 4.0.1 server.

mod support;

use serde_json::json;
use support::{id, Host, Store};
use voxvulgi_kernel::{CancelFlag, ErrorCode, StorePort};
use voxvulgi_sourcebook::book_filters::book_marks;
use voxvulgi_sourcebook::bulk::{plan_book_action, run_bulk, run_undo, Action, BulkHost, BulkInput, BulkTarget, Progress};
use voxvulgi_subjects::plan::plan_subject_define;
use voxvulgi_subjects::SubjectKind;

fn quiet(_: Progress) {}

fn input(action: Action, subject: &str, ids: &[String]) -> BulkInput {
    BulkInput { action, tag_id: String::new(), subject_id: Some(subject.to_owned()), target: BulkTarget::Items { item_ids: ids.to_vec() } }
}

fn setup(n: usize) -> (Store, String, Vec<String>) {
    let store = Store::start();
    let s = id(1);
    let ctx = voxvulgi_annotations::SaveContext { save_id: id(900), op_id: id(901), op_hash: "a".repeat(64), actor: "operator".into(), actor_verified: true, at_ms: 1 };
    let voxvulgi_annotations::PlanOutcome::Planned(plan) = plan_subject_define(&s, None, &[("Summer".to_owned(), true)], SubjectKind::Person, None, 0, None, false, &ctx).unwrap() else { panic!() };
    store.commit(plan.commit_sql, plan.params).unwrap();
    let rows: Vec<serde_json::Value> = (0..n).map(|i| json!({"id": format!("i{i:05}"), "vv_id": format!("i{i:05}"), "created_at_ms": 1_000 + i as i64,
        "media_path": format!("m/i{i:05}.jpg"), "file_status": "available"})).collect();
    store.insert("library_item", &rows);
    (store, s, (0..n).map(|i| format!("i{i:05}")).collect())
}

fn state(store: &Store, s: &str, ids: &[String]) -> Vec<(String, bool, bool, bool)> {
    let marks = book_marks(store, s, ids).unwrap();
    ids.iter().filter_map(|id| marks.get(id).map(|r| (id.clone(), r.basis.added, r.in_book, r.hidden_in_book))).collect()
}

#[test]
fn wp0361_bulk_book_actions_and_undo() {
    let (store, s, ids) = setup(450);
    let host = Host::new(&store);
    // Add 450 by selection: 3 chunks of at most 200, one book.member line each.
    let (report, changes) = run_bulk(&store, &host, &input(Action::BookAdd, &s, &ids), &quiet, &CancelFlag::new()).unwrap();
    assert_eq!((report.items, report.changed, report.already, report.chunks, report.cancelled), (450, 450, 0, 3, false));
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!((json["action"].as_str(), json["subject_id"].as_str(), json.get("kind").is_none()), (Some("book_add"), Some(s.as_str()), true));
    assert_eq!(host.saves.lock().unwrap().iter().map(Vec::len).collect::<Vec<_>>(), [200, 200, 50]);
    assert!(host.saves.lock().unwrap().iter().flatten().all(|k| *k == "book.member"));
    assert!(changes.iter().all(|c| c.tag_id == s && c.field == "book_basis" && c.after["added"] == true && c.before["added"] == false));
    assert!(state(&store, &s, &ids).iter().all(|(_, added, in_book, _)| *added && *in_book));
    // Adding again changes nothing and writes nothing.
    let lines = host.lines();
    let (again, _) = run_bulk(&store, &host, &input(Action::BookAdd, &s, &ids[..10]), &quiet, &CancelFlag::new()).unwrap();
    assert_eq!((again.changed, again.already, host.lines()), (0, 10, lines));
    // Hide and show by a view (walked by the host), book.hidden lines.
    *host.view.lock().unwrap() = ids[..20].to_vec();
    let view = BulkInput { target: BulkTarget::View { view: json!({"view": "all", "subject_id": s}) }, ..input(Action::BookHide, &s, &[]) };
    let (hidden, hide_changes) = run_bulk(&store, &host, &view, &quiet, &CancelFlag::new()).unwrap();
    assert_eq!((hidden.items, hidden.changed), (20, 20));
    assert!(hide_changes.iter().all(|c| c.field == "book_hidden" && c.after == json!(true)));
    assert_eq!(state(&store, &s, &ids[..20]).iter().filter(|r| r.3).count(), 20);
    let (shown, _) = run_bulk(&store, &host, &input(Action::BookShow, &s, &ids[..5]), &quiet, &CancelFlag::new()).unwrap();
    assert_eq!(shown.changed, 5);
    // A view over 20,000 items is refused before any write.
    *host.view.lock().unwrap() = (0..20_001).map(|i| format!("x{i}")).collect();
    let lines = host.lines();
    assert_eq!(run_bulk(&store, &host, &view, &quiet, &CancelFlag::new()).unwrap_err().code, ErrorCode::TooLarge);
    assert_eq!(host.lines(), lines);
    // Remove the add: items a source still brings stay and are counted.
    store.sql("UPDATE type::record('sb_book_item', $k) SET basis.sources = ['0123456789abcdef0123456789abcdef'] RETURN NONE;", json!({"k": format!("{s}.{}", ids[0])}));
    let (removed, _) = run_bulk(&store, &host, &input(Action::BookRemoveAdded, &s, &ids[..3]), &quiet, &CancelFlag::new()).unwrap();
    assert_eq!((removed.changed, removed.still_from_source), (3, Some(1)));
    let after = state(&store, &s, &ids[..3]);
    assert_eq!(after.iter().map(|r| (r.1, r.2)).collect::<Vec<_>>(), [(false, true), (false, false), (false, false)], "rows kept, in_book false");
    // Undo of the add run: rows that still hold its value go back; the three removed since are kept.
    let undo = run_undo(&store, &host, &changes, &quiet, &CancelFlag::new()).unwrap();
    assert_eq!((undo.changed, undo.changed_since), (447, 3));
    assert!(state(&store, &s, &ids[3..]).iter().all(|r| !r.1 && !r.2), "back out of the book, rows kept");
    assert_eq!(state(&store, &s, &ids).len(), 450, "nothing deleted");
}

#[test]
fn wp0361_bulk_book_cancel_and_single_save() {
    let (store, s, ids) = setup(450);
    let host = Host::new(&store);
    let cancel = CancelFlag::new();
    *host.cancel_after.lock().unwrap() = Some((1, cancel.clone()));
    let (report, changes) = run_bulk(&store, &host, &input(Action::BookAdd, &s, &ids), &quiet, &cancel).unwrap();
    assert!(report.cancelled);
    assert_eq!((report.changed, changes.len(), state(&store, &s, &ids).len()), (200, 200, 200), "the written chunk stays");
    // sourcebook.book.set's planner: hide needs the item in the book.
    let identities = host.identities(&ids[198..202]).unwrap();
    let ctx = voxvulgi_annotations::SaveContext { save_id: id(800), op_id: id(801), op_hash: "b".repeat(64), actor: "operator".into(), actor_verified: true, at_ms: 2 };
    let (plan, outcome) = plan_book_action(&store, &identities, &s, Action::BookHide, &ids[198..202], &ctx).unwrap();
    assert_eq!((outcome.changed, outcome.unchanged), (ids[198..200].to_vec(), ids[200..202].to_vec()));
    assert!(matches!(plan, voxvulgi_annotations::PlanOutcome::Planned(_)));
    // A subject that is not active is refused before any write; an unknown subject too.
    let missing = id(77);
    assert!(run_bulk(&store, &host, &input(Action::BookAdd, &missing, &ids[..1]), &quiet, &CancelFlag::new()).is_err());
    assert!(run_bulk(&store, &host, &input(Action::BookAdd, "not-an-id", &ids[..1]), &quiet, &CancelFlag::new()).is_err());
}

#[test]
fn wp0361_undo_subject_retire_changes() {
    // A delete as subject_retire records it (MT-02's encoding), undone through bulk.undo's driver.
    let (store, s, _ids) = setup(1);
    let host = Host::new(&store);
    let row = voxvulgi_subjects::rows::subject_rows_by_key(&store, &[s.clone()]).unwrap().remove(0);
    let ctx = voxvulgi_annotations::SaveContext { save_id: id(700), op_id: id(701), op_hash: "d".repeat(64), actor: "operator".into(), actor_verified: true, at_ms: 3 };
    let voxvulgi_annotations::PlanOutcome::Planned(plan) = voxvulgi_subjects::plan::plan_subject_state(&row, "deleted", &ctx).unwrap() else { panic!() };
    store.commit(plan.commit_sql, plan.params).unwrap();
    let changes = vec![voxvulgi_sourcebook::bulk::Change { tag_id: s.clone(), item_id: String::new(), field: "subject_state".into(), before: json!("active"), after: json!("deleted") }];
    let undo = run_undo(&store, &host, &changes, &quiet, &CancelFlag::new()).unwrap();
    assert_eq!((undo.changed, undo.changed_since, undo.kind), (1, 0, None));
    assert_eq!(host.saves.lock().unwrap().last().cloned(), Some(vec!["subject.state"]));
    assert!(voxvulgi_subjects::rows::subject_rows_by_key(&store, &[s.clone()]).unwrap()[0].is_active());
    // A second Undo finds the row no longer holding the run's value: kept.
    let again = run_undo(&store, &host, &changes, &quiet, &CancelFlag::new()).unwrap();
    assert_eq!((again.changed, again.changed_since), (0, 1));
}
