//! WP-0365 (VV-0365-TD-027, A04): `capture.def` folds per capture id and `batch.def` per batch id
//! next to every earlier kind; voids and repairs as in the other folders; the other folders and
//! `fold` agree; an unknown kind is still skipped and counted.

use serde_json::{json, Map, Value};
use voxvulgi_journal::{decode_line, encode_line, fold, line_sha256, verify_chain, AdoptFolder, DefinitionFolder, ItemFolder, Line, SubjectFolder, ZERO_PREV};
use voxvulgi_kernel::{EntryDraft, EntryKind};

const B1: &str = "b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1";
const B2: &str = "b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2";
const C1: &str = "c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1";
const C2: &str = "c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2c2";
const S1: &str = "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";
const S2: &str = "a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2a2";
const T1: &str = "7a4f2c1e-9b3d-4e5f-8a6b-0c1d2e3f4a5b";
const P1: &str = "0f1e2d3c-4b5a-4968-8776-655443322110";
const K1: &str = "0123456789abcdef0123456789abcdef";

fn line(kind: EntryKind, pairs: &[(&str, Value)], rev: u64, after: Value) -> EntryDraft {
    EntryDraft {
        kind,
        key: pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect::<Map<_, _>>(),
        field: kind.field().unwrap_or_default().to_owned(),
        rev,
        after,
        save_id: "6f1c1a52-8c33-4d47-9a2b-0c5e0e7d9f10".into(),
        op_id: Some("0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4".into()),
        actor: "operator".into(),
        actor_verified: true,
        at_ms: 1_796_000_000_000 + rev as i64,
    }
}

fn item(kind: EntryKind, id: &str, rev: u64, after: Value, extra: &[(&str, Value)]) -> EntryDraft {
    let mut pairs = vec![("item_id", json!(id)), ("media_path", Value::Null), ("service", Value::Null), ("media_id", Value::Null), ("hash", json!(S1))];
    pairs.extend(extra.iter().cloned());
    line(kind, &pairs, rev, after)
}

fn capture(id: &str, batch: &str, scrape: &str, rev: u64, lane: &str) -> EntryDraft {
    let after = json!({
        "lanes": [lane], "lane": lane, "type": "jpg", "size": 1234, "how": "link", "claims_json": "[{\"ledger\":\"media_items\",\"line\":1}]",
        "claims_dropped": 0, "claim_day": 20_260_404, "claim_day_basis": "seed", "listed": true, "ledger_hash_differs": false,
    });
    line(EntryKind::CaptureDef, &[("capture_id", json!(id)), ("batch_id", json!(batch)), ("scrape_id", json!(scrape))], rev, after)
}

fn batch(id: &str, rev: u64, state: &str) -> EntryDraft {
    let after = json!({
        "label": "task_cwb_isrc_0007_x", "format": "scrape job lists v1", "root_display": "D:\\jobs\\task", "store_root": "D:\\sb", "lists": {"media_items": {"sha256": S2, "rows": 3}, "sub1080": null, "roster": null},
        "state": state, "runs": rev, "started_at_ms": 1, "finished_at_ms": null,
    });
    line(EntryKind::BatchDef, &[("batch_id", json!(id))], rev, after)
}

fn void(of: u64) -> EntryDraft {
    line(EntryKind::Void, &[("of_seq", json!(of))], 0, Value::Null)
}

fn lines(drafts: Vec<EntryDraft>) -> Vec<Line> {
    let mut prev = ZERO_PREV.to_string();
    let mut pairs = Vec::new();
    for (i, d) in drafts.iter().enumerate() {
        let bytes = encode_line(i as u64 + 1, &prev, d).unwrap();
        prev = line_sha256(&bytes);
        let decoded = decode_line(&bytes).unwrap();
        assert_eq!(decoded.v, 1, "line format v 1 unchanged");
        pairs.push((bytes, decoded));
    }
    verify_chain(&pairs).unwrap();
    pairs.into_iter().map(|(_, l)| l).collect()
}

#[test]
fn wp0365_adopt_folder_next_to_every_kind() {
    let mut repair = capture(C2, B1, S2, 3, "rejects");
    repair.kind = EntryKind::Repair;
    let mut unknown = batch(B2, 1, "done");
    unknown.kind = EntryKind::from_wire("future.kind");
    unknown.field = "future_kind".into();
    let all = lines(vec![
        item(EntryKind::NoteText, "i1", 1, json!("note"), &[]),                                                   // 1
        item(EntryKind::ItemHidden, "i1", 1, json!(true), &[]),                                                   // 2
        item(EntryKind::ItemHash, "i1", 1, json!(S1), &[]),                                                       // 3
        item(EntryKind::ItemRemoved, "i2", 1, json!(false), &[]),                                                 // 4
        line(EntryKind::TagName, &[("tag_id", json!(T1)), ("tag_kind", json!("tag"))], 1, json!("red")),          // 5
        line(EntryKind::TagState, &[("tag_id", json!(T1)), ("tag_kind", json!("tag"))], 1, json!("active")),      // 6
        item(EntryKind::TagLink, "i1", 1, json!(true), &[("tag_id", json!(T1)), ("tag_kind", json!("tag"))]),     // 7
        line(EntryKind::SubjectNames, &[("subject_id", json!(P1)), ("subject_kind", json!("person"))], 1, json!([{"name": "Summer", "match": true}])), // 8
        line(EntryKind::SourceDef, &[("source_key", json!(K1)), ("service", json!("x")), ("profile_link", json!("x:@summer"))], 1, json!({"profile_id": "1", "label": "summer", "via": "old_job", "state": "out_of_reach"})), // 9
        item(EntryKind::BookMember, "i1", 1, json!({"sources": [], "group_sources": [], "added": true}), &[("subject_id", json!(P1))]), // 10
        batch(B1, 1, "running"),                                                                                  // 11
        capture(C1, B1, S1, 1, "kept"),                                                                           // 12
        capture(C2, B1, S2, 1, "rejects"),                                                                        // 13
        capture(C1, B1, S1, 2, "small"),                                                                          // 14: voided by 15
        void(14),                                                                                                 // 15
        repair,                                                                                                   // 16: repair of C2
        batch(B1, 2, "done"),                                                                                     // 17
        unknown,                                                                                                  // 18: unknown kind
        batch(B2, 1, "running"),                                                                                  // 19: voided by 20
        void(19),                                                                                                 // 20
    ]);
    let mut adopt = AdoptFolder::default();
    let mut items = ItemFolder::default();
    let mut subjects = SubjectFolder::default();
    let mut tags = DefinitionFolder::default();
    for l in &all {
        adopt.push(l);
        items.push(l);
        subjects.push(l);
        tags.push(l);
    }
    assert_eq!(adopt.unknown_kind_lines(), 1);
    let defs = adopt.finish();
    assert_eq!(defs.captures.keys().collect::<Vec<_>>(), [C1, C2]);
    assert_eq!(defs.batches.keys().collect::<Vec<_>>(), [B1], "B2's only line is voided");
    let c1 = &defs.captures[C1];
    assert_eq!((c1.batch_id.as_str(), c1.scrape_id.as_str()), (B1, S1));
    assert_eq!(c1.value.as_ref().map(|v| (v.seq, v.after["lane"].clone())), Some((12, json!("kept"))), "the void brings back seq 12");
    assert_eq!(defs.captures[C2].value.as_ref().map(|v| (v.seq, v.rev)), Some((16, 3)), "the repair line is the value");
    assert_eq!(defs.batches[B1].value.as_ref().map(|v| v.after["state"].clone()), Some(json!("done")));
    // fold agrees per subject (capture id, batch id) and field
    let folded = fold(&all);
    assert_eq!(c1.value.as_ref(), folded.get(&(EntryKind::CaptureDef, C1.to_owned(), "capture".to_owned())));
    assert_eq!(defs.captures[C2].value.as_ref(), folded.get(&(EntryKind::CaptureDef, C2.to_owned(), "capture".to_owned())));
    assert_eq!(defs.batches[B1].value.as_ref(), folded.get(&(EntryKind::BatchDef, B1.to_owned(), "batch_def".to_owned())));
    assert!(!folded.contains_key(&(EntryKind::BatchDef, B2.to_owned(), "batch_def".to_owned())));
    // the earlier folders see their own kinds only; the adopt lines are no items, subjects or tags
    let items = items.finish();
    assert_eq!(items.keys().collect::<Vec<_>>(), ["i1", "i2"]);
    assert_eq!(items["i1"].values.len(), 3, "note, hidden, hash");
    assert!(items["i1"].links.contains_key(T1) && items["i1"].books.contains_key(P1));
    let subjects = subjects.finish();
    assert_eq!((subjects.subjects.len(), subjects.sources.len()), (1, 1));
    assert_eq!(subjects.sources[K1].profile_link.as_deref(), Some("x:@summer"));
    assert_eq!(tags.finish().len(), 1);
    // pushing the voids last gives the same
    let mut reordered = AdoptFolder::default();
    all.iter().filter(|l| l.kind != EntryKind::Void).for_each(|l| reordered.push(l));
    all.iter().filter(|l| l.kind == EntryKind::Void).for_each(|l| reordered.push(l));
    assert_eq!(serde_json::to_value(reordered.finish()).unwrap(), serde_json::to_value(&defs).unwrap());
    assert!(AdoptFolder::default().finish().captures.is_empty());
}
