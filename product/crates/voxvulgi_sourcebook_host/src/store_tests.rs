//! Store tests that need the crate's own save sequence (pinned server via tests/store_harness.rs).

#[path = "../tests/store_harness.rs"]
mod store_harness;

use serde_json::{json, Value};
use store_harness::{call, insert, item, op, Rig};
use voxvulgi_annotations::{plan_hidden_set, SaveContext};
use voxvulgi_kernel::{CancelFlag, EntryKind, OperationId};

use crate::items::{host_save, identities};
use crate::save::{OnStale, SaveResult};

#[test]
fn wp0359_hide_chunk_stale_rev_voids_and_retries() {
    let rig = Rig::memory("stale_chunk");
    let (host, _) = rig.host();
    let ids: Vec<String> = (0..200).map(|i| format!("item-{i:04}")).collect();
    let rows: Vec<Value> = ids.iter().enumerate().map(|(i, id)| item(id, 1_700_000_000_000 + i as i64, &format!("m/{id}.mkv"), true)).collect();
    insert(&rig, "library_item", &rows);
    call(&host, "sourcebook.item.hidden.set", json!({"item_ids": ids, "hidden": true}), Some(&op())).unwrap();
    let last_before = host.journal().unwrap().last().unwrap().seq;

    let op_id = OperationId::try_from(op().as_str()).unwrap();
    let ctx = SaveContext {
        save_id: crate::new_uuid(), op_id: op_id.as_str().into(), op_hash: "c".repeat(64),
        actor: "operator".into(), actor_verified: true, at_ms: voxvulgi_kernel::now_ms(),
    };
    let mut attempt = 0;
    let plan = || {
        attempt += 1;
        let found = identities(&host, &ids)?;
        let mut items: Vec<_> = ids.iter().map(|id| found[id].clone()).collect();
        if attempt == 1 {
            // A read taken before another save moved item 5 on: its expected rev is stale.
            items[5].1.as_mut().unwrap().rev -= 1;
        }
        plan_hidden_set(&items, false, &ctx)
    };
    let result = host_save(&host, "sourcebook.item.hidden.set", op_id.as_str(), "operator", 200, &CancelFlag::new(), plan, OnStale::Retry).unwrap();
    let SaveResult::Applied { seqs, retries, .. } = result else { panic!("expected applied") };
    assert_eq!((retries, seqs.len()), (1, 200));
    // The stale try applied nothing (every rev moved from 1 to 2 exactly once) and its 200 lines
    // were voided.
    let revs: Vec<Value> = rig.sql("SELECT VALUE rev FROM sb_item;", json!({}))[0].as_array().unwrap().clone();
    assert!(revs.iter().all(|rev| rev == 2), "{revs:?}");
    let journal = host.journal().unwrap();
    let tail = journal.lines_after(last_before, u64::MAX).unwrap();
    let voids: Vec<u64> = tail.iter().filter(|l| l.kind == EntryKind::Void).filter_map(|l| l.key["of_seq"].as_u64()).collect();
    assert_eq!(voids.len(), 200);
    assert_eq!(voids.first().copied(), Some(last_before + 1));
    let verify = call(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "{verify}");
}
