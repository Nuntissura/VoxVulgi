//! WP-0362 remediation (decision mt06-defects) in this crate: D4, `sourcebook.adopt.batches`
//! answers each batch's book subject (`book_subject_id`, null for a batch without one), kept in
//! `batch.def` so a restore brings it back; D15, pictures placed on an active calendar event
//! (confirmed or by date) leave the Brought in shelf's page and its day counts, while pictures
//! placed on a deleted event or withdrawn stay.

mod support;

use std::collections::BTreeMap;

use serde_json::{json, Value};
use support::{fresh, FakeHost};
use voxvulgi_adopt::commands::{batches_answer, days_answer, page_answer};
use voxvulgi_adopt::rows::{batch_id_of, BatchRow};
use voxvulgi_adopt::{plan_batch, plan_restore_batches, AdoptHost, FoldedBatch};
use voxvulgi_annotations::SaveContext;
use voxvulgi_kernel::CancelFlag;

const SUMMER: &str = "7a4f2c1e-9b3d-4e5f-8a6b-0c1d2e3f4a5b";

fn ctx(n: u32) -> SaveContext {
    SaveContext { save_id: format!("5f1c1a52-8c33-4d47-9a2b-{n:012}"), op_id: format!("6f1c1a52-8c33-4d47-9a2b-{n:012}"), op_hash: "a".repeat(64), actor: "operator".into(), actor_verified: true, at_ms: 1 }
}

fn batch(task: &str, book: Option<&str>) -> BatchRow {
    BatchRow {
        batch_id: batch_id_of(task), label: task.into(), format: "scrape job lists v1".into(), root_display: "D:\\x".into(), store_root: "a:b".into(),
        lists: json!({"media_items": {"sha256": "ab".repeat(32), "rows": 4}, "sub1080": null, "roster": null}), state: "done".into(), runs: 1,
        started_at_ms: 1_764_000_000_000, finished_at_ms: Some(1_764_000_100_000), rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None,
        planned: 4, failed: 0, book_subject_id: book.map(str::to_owned),
    }
}

fn of<'a>(answer: &'a Value, batch_id: &str) -> &'a Value {
    answer["batches"].as_array().unwrap().iter().find(|b| b["batch_id"] == batch_id).unwrap()
}

#[test]
fn wp0362_batches_answer_book_subject_and_restore() {
    let a = FakeHost::new(&fresh("d4_a"));
    let (with, without) = (batch("task_d4_with_book", Some(SUMMER)), batch("task_d4_no_book", None));
    for (n, row) in [&with, &without].into_iter().enumerate() {
        a.save("t", "op", 1, &CancelFlag::new(), &mut || plan_batch(&a.port, row, &ctx(n as u32))).unwrap();
    }
    let answer = batches_answer(&a.port, &json!({})).unwrap();
    assert_eq!(of(&answer, &with.batch_id)["book_subject_id"], SUMMER);
    assert!(of(&answer, &without.batch_id).get("book_subject_id").is_some_and(Value::is_null), "null, not absent");
    assert_eq!(with.after()["book_subject_id"], SUMMER, "batch.def carries it");
    // a restore from the folded batch.def lines brings it back
    let b = FakeHost::new(&fresh("d4_b"));
    let folded: Vec<FoldedBatch> = [&with, &without].iter().map(|r| FoldedBatch { batch_id: r.batch_id.clone(), after: r.after(), rev: 1, seq: 1 }).collect();
    b.save("t", "op", 2, &CancelFlag::new(), &mut || Ok(plan_restore_batches(&b.port, &folded, &ctx(9))?.0)).unwrap();
    let restored = batches_answer(&b.port, &json!({})).unwrap();
    assert_eq!(of(&restored, &with.batch_id)["book_subject_id"], SUMMER);
    assert!(of(&restored, &without.batch_id)["book_subject_id"].is_null());
}

#[test]
fn wp0362_shelf_leaves_out_pictures_placed_on_events() {
    let host = FakeHost::new(&fresh("d15"));
    let batch_id = "b".repeat(64);
    let item = |i: u32| format!("00000000-0000-4000-8000-{i:012}");
    for i in 0..10u32 {
        let capture = format!("{i:064x}");
        host.port.put("sb_capture", &capture, json!({"capture_id": capture, "batch_id": batch_id, "scrape_id": format!("{i:064x}"), "item_id": item(i),
            "lanes": ["kept"], "lane": "kept", "claim_day": if i < 6 { 20_260_404 } else { 20_260_405 }, "claim_day_basis": "event_date"}));
    }
    let (live, gone) = ("e".repeat(64), "f".repeat(64));
    host.port.put("sb_event", &live, json!({"event_id": live, "state": "active"}));
    host.port.put("sb_event", &gone, json!({"event_id": gone, "state": "deleted"}));
    // 0 confirmed and 1 by date on the active event: off the shelf; 2 withdrawn, 3 rejected, 4 on the deleted event: on it
    for (i, event, state) in [(0, &live, "confirmed"), (1, &live, "by_date"), (2, &live, "withdrawn"), (3, &live, "rejected"), (4, &gone, "confirmed")] {
        host.port.put("sb_placement", &format!("{event}.{}", item(i)), json!({"event_id": event, "item_id": item(i), "state": state}));
    }
    let mut walked = Vec::new();
    let mut cursor = Value::Null;
    loop {
        let page = page_answer(&host.port, &json!({"batch_id": batch_id, "lane": "visible", "cursor": cursor, "limit": 3})).unwrap();
        walked.extend(page["rows"].as_array().unwrap().iter().map(|r| r["item_id"].as_str().unwrap().to_owned()));
        if page["next_cursor"].is_null() {
            break;
        }
        cursor = page["next_cursor"].clone();
    }
    walked.sort();
    assert_eq!(walked, (2..10).map(item).collect::<Vec<_>>(), "the two placed on the active event leave the shelf");
    let day = page_answer(&host.port, &json!({"batch_id": batch_id, "lane": "kept", "day": 20_260_404, "limit": 400})).unwrap();
    assert_eq!(day["rows"].as_array().unwrap().len(), 4, "Select this day reads only the unplaced ones");
    let days = days_answer(&host.port, &json!({"batch_id": batch_id, "lane": "kept"})).unwrap();
    assert_eq!(days["days"], json!([{"day": 20_260_405, "count": 4}, {"day": 20_260_404, "count": 4}]));
    assert_eq!(days["total"], 8);
}
