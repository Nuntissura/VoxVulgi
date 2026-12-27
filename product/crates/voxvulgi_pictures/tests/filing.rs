use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{json, Value};
use voxvulgi_annotations::{ItemIdentity, PlanOutcome, WritePlan};
use voxvulgi_kernel::{CancelFlag, EntryKind, ErrorCode, SbError, StoreError, StorePort};
use voxvulgi_pictures::filing::{file, reject};
use voxvulgi_subjects::{rows::{READ_BOOK_SQL, READ_SUBJECTS_SQL}, sync::SavedChunk, SubscriptionRef, SyncHost};

const SUBJECT: &str = "00000000-0000-4000-8000-000000000001";
const SEAT: &str = "agent:one";

#[derive(Default)]
struct Rig {
    operator: bool,
    books: Vec<Value>,
    plans: Mutex<Vec<WritePlan>>,
}

impl StorePort for Rig {
    fn read(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        let rows = if sql == READ_SUBJECTS_SQL {
            json!([{"subject_id": SUBJECT, "sb_state": "active", "kind": "person", "name": "Summer", "name_fold": "summer", "names": []}])
        } else if sql == READ_BOOK_SQL {
            json!(self.books)
        } else if sql.contains("type::record('sb_event',") {
            json!([{"event_id":"event", "state":"active", "earliest_day": 20261212}])
        } else if sql.contains("type::record('sb_placement',") {
            json!([])
        } else if sql.contains("FROM sb_book_item WHERE added_by") {
            assert!(sql.contains("added_verified = true") && sql.contains("added_day = $day"));
            assert_eq!(params, json!({"seat": "~agent:one", "day": "20261212"}));
            json!(self.books)
        } else {
            panic!("Unexpected filing read {sql}");
        };
        Ok(vec![rows])
    }
    fn commit(&self, _: &str, _: Value) -> Result<Vec<Value>, StoreError> { panic!("Filing must use the journal save") }
    fn define(&self, _: &[&str]) -> Result<(), StoreError> { unreachable!() }
    fn with_engine_write_lock(&self, _: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError> { unreachable!() }
}

impl SyncHost for Rig {
    fn actor(&self) -> (String, bool) { ((if self.operator { "operator" } else { SEAT }).into(), true) }
    fn identities(&self, ids: &[String]) -> Result<Vec<ItemIdentity>, SbError> {
        Ok(ids.iter().map(|id| ItemIdentity {
            item_id: id.clone(), service: Some("image".into()), media_id: Some(id.clone()), media_path: None, hash: None, created_at_ms: 123,
        }).collect())
    }
    fn subscriptions(&self) -> Result<Vec<SubscriptionRef>, SbError> { unreachable!() }
    fn titles(&self, _: &[String]) -> Result<HashMap<String, Vec<String>>, SbError> { unreachable!() }
    fn save(&self, _: &'static str, _: usize, _: &CancelFlag, plan: &mut dyn FnMut() -> Result<PlanOutcome, SbError>) -> Result<SavedChunk, SbError> {
        if let PlanOutcome::Planned(plan) = plan()? {
            self.plans.lock().unwrap().push(plan);
            return Ok(SavedChunk { applied: true, seqs: vec![1] });
        }
        Ok(SavedChunk::default())
    }
}

fn added(item: &str) -> Value {
    json!({"subject_id": SUBJECT, "item_id": item, "in_book": true, "basis": {"added": true},
        "added_save": "first", "field_save":{"book_basis":"first"}, "rev":1})
}

#[test]
fn wp0373_book_event_and_attribution_share_a_journal_save() {
    let rig = Rig::default();
    let run = json!({"subject_id":SUBJECT, "event_id":"event", "run_id":"run", "day":"20261212", "actor":SEAT, "verified":true});
    let item = json!({"item_id":"one", "page_link":"https://example.test/1", "picture_link":"https://example.test/1.png", "source_id":"a:b"});
    file(&rig, &rig, &run, &item).unwrap();
    let plans = rig.plans.lock().unwrap();
    assert_eq!(plans.len(), 1);
    let plan = &plans[0];
    assert_eq!(plan.commit_sql, voxvulgi_calendar::plans::CALENDAR_COMMIT_SQL);
    assert_eq!(plan.entries.iter().map(|e| e.kind).collect::<Vec<_>>(), [EntryKind::BookMember, EntryKind::EventPlace]);
    assert!(plan.entries.iter().all(|e| e.actor == SEAT && e.actor_verified));
    let rows = &plan.params["rows"];
    assert_eq!(rows[0]["table"], "sb_book_item");
    assert_eq!(rows[0]["fields"]["added_save"], rows[0]["fields"]["field_save"]["book_basis"]);
    assert_eq!(rows[0]["text"]["added_by"], "~agent:one");
    assert_eq!(rows[0]["text"]["page_link"], "~https://example.test/1");
    assert_eq!(rows[0]["text"]["source_id"], "~a:b");
    assert_eq!(rows[1]["table"], "sb_placement");
    assert_eq!(rows[1]["fields"]["event_id"], "event");
    let existing = Rig { books: vec![added("one")], ..Rig::default() };
    let mut again = run;
    again["event_id"] = Value::Null;
    file(&existing, &existing, &again, &item).unwrap();
    assert!(existing.plans.lock().unwrap().is_empty());
}

#[test]
fn wp0373_day_rejection_preserves_other_sources_and_later_edits() {
    let mut sourced = added("two");
    sourced["basis"]["sources"] = json!(["source"]);
    let mut later = added("three");
    later["field_save"]["book_basis"] = json!("later");
    let mut rig = Rig { books: vec![added("one"), sourced, later], ..Rig::default() };
    let input = json!({"seat":SEAT,"day":20261212});
    assert_eq!(reject(&rig, &rig, &input).unwrap_err().code, ErrorCode::NotPermitted);
    rig.operator = true;
    assert!(reject(&rig, &rig, &json!({"seat":"operator","day":20261212})).is_err());
    assert_eq!(reject(&rig, &rig, &input).unwrap(), json!({"seat":SEAT,"day":"20261212","removed":1,"still_from_source":1,"skipped":1}));
    let plans = rig.plans.lock().unwrap();
    let entries = &plans[0].entries;
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().all(|e| e.kind == EntryKind::BookMember && e.after["added"] == false));
    assert_eq!(entries[1].after["sources"], json!(["source"]));
}
