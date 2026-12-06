//! WP-0362 (VV-0362-TD-036, A05): the eight calendar kinds fold per record next to every earlier
//! kind; voids and repairs as in the other folders; the other folders are unchanged by them (the
//! item fold also sees `event.place` identities); an unknown kind is still skipped and counted.

use serde_json::{json, Map, Value};
use voxvulgi_journal::{decode_line, encode_line, fold, line_sha256, AdoptFolder, CalendarFolder, DefinitionFolder, ItemFolder, Line, SubjectFolder, ZERO_PREV};
use voxvulgi_kernel::{EntryDraft, EntryKind};

const E1: &str = "e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1";
const E2: &str = "e2e2e2e2e2e2e2e2e2e2e2e2e2e2e2e2e2e2e2e2e2e2e2e2e2e2e2e2e2e2e2e2";
const A1: &str = "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";
const I1: &str = "f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1f1";
const H1: &str = "c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1";
const S1: &str = "7a4f2c1e-9b3d-4e5f-8a6b-0c1d2e3f4a5b";

fn line(kind: EntryKind, pairs: &[(&str, Value)], rev: u64, after: Value) -> EntryDraft {
    EntryDraft {
        kind,
        key: pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect::<Map<_, _>>(),
        field: kind.field().unwrap_or_default().to_owned(),
        rev,
        after,
        save_id: format!("6f1c1a52-8c33-4d47-9a2b-{:012}", rev),
        op_id: Some("0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4".into()),
        actor: "operator".into(),
        actor_verified: true,
        at_ms: 1_796_000_000_000 + rev as i64,
    }
}

fn place(event: &str, item: &str, rev: u64, state: &str) -> EntryDraft {
    line(
        EntryKind::EventPlace,
        &[("item_id", json!(item)), ("media_path", json!(format!("D_media/{item}.jpg"))), ("service", Value::Null), ("media_id", Value::Null), ("hash", json!(H1)), ("event_id", json!(event))],
        rev,
        json!({"state": state, "how": "upload_date", "basis_day": 20_261_215, "sources": [], "batch_id": null, "named": false}),
    )
}

fn lines(drafts: Vec<EntryDraft>) -> Vec<Line> {
    let mut prev = ZERO_PREV.to_owned();
    drafts.into_iter().enumerate().map(|(i, d)| {
        let bytes = encode_line(i as u64 + 1, &prev, &d).unwrap();
        prev = line_sha256(&bytes);
        decode_line(&bytes).unwrap()
    }).collect()
}

#[test]
fn wp0362_calendar_kinds_fold_next_to_every_earlier_kind() {
    let def = |name: &str| json!({"name": name, "names": [], "kind": "fansign", "when": {"start": {"value": "2026-12-14", "precision": "date"}, "end": null}, "where": {"venue": null, "city": "Seoul"}, "zone": "Asia/Seoul", "subject_ids": [S1], "origin": "quick", "vault_status": null});
    let mut repair = line(EntryKind::EventConfirm, &[("event_id", json!(E1))], 4, json!({"confirmed": false}));
    repair.kind = EntryKind::Repair;
    let mut unknown = line(EntryKind::EventDef, &[("event_id", json!(E2))], 1, json!({}));
    unknown.kind = EntryKind::from_wire("future.kind");
    let drafts = vec![
        line(EntryKind::NoteText, &[("item_id", json!("i1")), ("media_path", Value::Null), ("service", Value::Null), ("media_id", Value::Null), ("hash", Value::Null)], 1, json!("a note")), // 1
        line(EntryKind::SubjectNames, &[("subject_id", json!(S1)), ("subject_kind", json!("person"))], 1, json!([{"name": "Summer", "match": true}])), // 2
        line(EntryKind::BatchDef, &[("batch_id", json!(A1))], 1, json!({"label": "x"})), // 3
        line(EntryKind::EventDef, &[("event_id", json!(E1))], 1, def("fansign")), // 4
        line(EntryKind::EventConfirm, &[("event_id", json!(E1))], 1, json!({"confirmed": true})), // 5
        line(EntryKind::EventState, &[("event_id", json!(E1))], 1, json!({"state": "active", "merged_into": null})), // 6
        line(EntryKind::EventOrigin, &[("event_id", json!(E1))], 1, json!({"origin_key": "quick\nx", "import_id": null, "label_basis": "operator", "folded": false, "raw_json": "[]", "source_label": ""})), // 7
        line(EntryKind::EventDef, &[("event_id", json!(E1))], 2, def("fansign renamed")), // 8: voided by 9
        line(EntryKind::Void, &[("of_seq", json!(8))], 0, Value::Null), // 9
        place(E1, "i1", 1, "by_date"), // 10
        place(E1, "i2", 1, "by_date"), // 11: a second placement of the same event is its own record
        place(E1, "i1", 2, "confirmed"), // 12
        line(EntryKind::EventAttach, &[("attachment_id", json!(A1)), ("event_id", json!(E1))], 1, json!({"kind": "link", "link": "https://x", "scrape_id": null, "type": null, "size": null, "state": "active"})), // 13
        line(EntryKind::CalendarImport, &[("import_id", json!(I1))], 1, json!({"label": "task_x", "runs": 1})), // 14
        line(EntryKind::VaultLink, &[("vault_id", json!("KTL-MBR-odd-youth-summer"))], 1, json!({"subject_id": S1, "by": "auto"})), // 15
        repair, // 16: a repair of event.confirm counts under it
        unknown, // 17
    ];
    let all = lines(drafts);
    let mut calendar = CalendarFolder::default();
    let (mut items, mut defs, mut subjects, mut adopt) = (ItemFolder::default(), DefinitionFolder::default(), SubjectFolder::default(), AdoptFolder::default());
    for l in &all {
        calendar.push(l);
        items.push(l);
        defs.push(l);
        subjects.push(l);
        adopt.push(l);
    }
    assert_eq!(calendar.unknown_kind_lines(), 1);
    let folded = calendar.finish();
    let e1 = &folded.events[E1];
    assert_eq!(e1.def.as_ref().unwrap().after["name"], "fansign", "the void brings back the first definition");
    assert_eq!(e1.confirm.as_ref().unwrap().after, json!({"confirmed": false}), "the repair line wins");
    assert_eq!(e1.confirm.as_ref().unwrap().seq, 16);
    assert_eq!(e1.state.as_ref().unwrap().seq, 6);
    assert_eq!(e1.origin.as_ref().unwrap().seq, 7);
    assert!(!folded.events.contains_key(E2), "an unknown kind folds nothing");
    assert_eq!(folded.placements.len(), 2);
    let p1 = &folded.placements[&format!("{E1}.i1")];
    assert_eq!((p1.event_id.as_str(), p1.identity.item_id.as_str(), p1.identity.hash.as_deref()), (E1, "i1", Some(H1)));
    assert_eq!(p1.value.as_ref().unwrap().after["state"], "confirmed");
    assert_eq!(folded.placements[&format!("{E1}.i2")].value.as_ref().unwrap().seq, 11);
    assert_eq!(folded.attachments[A1].event_id, E1);
    assert_eq!(folded.imports[I1].value.as_ref().unwrap().after["runs"], 1);
    assert_eq!(folded.vault_links["KTL-MBR-odd-youth-summer"].value.as_ref().unwrap().after["by"], "auto");
    // `fold` keys every record apart and agrees with the folder
    let all_fold = fold(&all);
    for (kind, subject) in [(EntryKind::EventPlace, format!("{E1}.i1")), (EntryKind::EventPlace, format!("{E1}.i2")), (EntryKind::EventDef, E1.to_owned()), (EntryKind::EventConfirm, E1.to_owned())] {
        assert!(all_fold.keys().any(|(k, s, _)| *k == kind && *s == subject), "{kind:?} {subject}");
    }
    // the earlier folders still see their kinds; the item fold names i2 from its placement only
    let item_facts = items.finish();
    assert_eq!(item_facts["i1"].values[&EntryKind::NoteText].after, json!("a note"));
    assert_eq!(item_facts["i2"].identity.hash.as_deref(), Some(H1));
    assert!(subjects.finish().subjects.contains_key(S1));
    assert!(adopt.finish().batches.contains_key(A1));
    assert!(defs.finish().is_empty());
    // the serde shape restore converts from
    let value = serde_json::to_value(&folded).unwrap();
    for key in ["events", "placements", "attachments", "imports", "vault_links"] {
        assert!(value[key].is_object(), "{key}");
    }
    assert_eq!(value["placements"][format!("{E1}.i1")]["identity"]["item_id"], "i1");
}
