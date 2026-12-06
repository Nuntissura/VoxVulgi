//! WP-0362 (VV-0362-TD-033, TD-037; lead decisions sourcebook-list, mt03-points, mt05-points b):
//! the gallery's generic list filter. `Filters::parse` validates `event_id`, `from_day`, `to_day`
//! and `place`; a list filled by the host (`event_items`) or by `resolve_source` (`source_items`)
//! pages like a Find list in its own order, also when the frontend continues from the last row's
//! (created_at_ms, item_id) without `find_pos`, and filters a Find list; a list filter whose list
//! was not filled refuses. Every calendar kind has its reader in `verify::READERS`, so none falls
//! to the startup repair's item-field reads, and Check now (`verify::row_values`) reads an event,
//! a placement and an attachment saved by the calendar's planners equal to their lines and reports
//! a planted difference in each (A29). On the pinned SurrealDB 4.0.1 server.

mod support;

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{json, Value};
use support::Store;
use voxvulgi_annotations::{commit_outcome, CommitOutcome, ItemIdentity, PlanOutcome, SaveContext};
use voxvulgi_calendar::plans::{empty_event, new_placement, plan_attachment, plan_event_define, plan_placements, PlacementWant};
use voxvulgi_calendar::rows::{attachment_id_of, event_id_of, placement_key};
use voxvulgi_calendar::{AttachmentRow, EventRow, CALENDAR_SCHEMA};
use voxvulgi_journal::Line;
use voxvulgi_kernel::when::{Precision, When};
use voxvulgi_kernel::{EntryKind, StorePort};
use voxvulgi_sourcebook::gallery_plans::{find_page, page_plan, parse_cursor, Cursor, Filters, Listed, View};
use voxvulgi_sourcebook::repair::{field_key, FieldKey};
use voxvulgi_sourcebook::verify::{covers, row_values, READERS};

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

fn listed(filters: Filters, plan: &'static str, list: &[&str]) -> Filters {
    Filters { listed: Some(Arc::new(Listed { plan, ids: ids(list) })), ..filters }
}

/// Every page of a view: with `keyset` the next page starts from the last row's (created_at_ms,
/// item_id) as the frontend's row keyset sends it (no `find_pos`); else from the answer's cursor,
/// passed through JSON. Answers the ids, the number of pages and the plan.
fn pages(store: &Store, view: View, filters: &Filters, limit: usize, keyset: bool) -> (Vec<String>, usize, &'static str) {
    let (mut out, mut cursor, mut count) = (Vec::new(), None, 0);
    loop {
        let picked = page_plan(store, view, filters, &[], cursor.take(), limit).unwrap();
        assert!(picked.rows.len() <= limit);
        count += 1;
        out.extend(picked.rows.iter().map(|r| r.id.clone()));
        let Some(next) = picked.next else { return (out, count, picked.plan) };
        cursor = Some(match picked.rows.last().filter(|_| keyset) {
            Some(last) => Cursor::new(last.created_at_ms, last.id.clone()),
            None => parse_cursor(&json!({"cursor": next.json()})).unwrap().unwrap(),
        });
    }
}

#[test]
fn wp0362_list_filter_fields_parse_and_validate() {
    let e = "e".repeat(64);
    let f = Filters::parse(&json!({"event_id": e, "from_day": 20241130, "to_day": 20241201, "place": "Seoul"})).unwrap();
    assert_eq!((f.event_id.as_deref(), f.from_day, f.to_day, f.place.as_deref()), (Some(e.as_str()), Some(20241130), Some(20241201), Some("Seoul")));
    assert!(f.lists() && !f.is_empty() && f.listed.is_none(), "set but not yet listed");
    let leap = Filters::parse(&json!({"from_day": 20240229, "to_day": 20240229, "place": "\u{c11c}\u{c6b8}"})).unwrap();
    assert_eq!((leap.from_day, leap.to_day, leap.lists()), (Some(20240229), Some(20240229), true));
    assert_eq!(Filters::parse(&json!({"event_id": null, "from_day": null, "place": null})).unwrap(), Filters::default());
    assert!(!Filters::default().lists() && Filters::default().is_empty());
    for bad in [
        json!({"event_id": "E".repeat(64)}), json!({"event_id": "e".repeat(63)}), json!({"event_id": 7}),
        json!({"from_day": "20241130"}), json!({"from_day": 2024113}), json!({"to_day": 20241332}), json!({"to_day": 20230229}),
        json!({"from_day": -1}), json!({"from_day": 20241202, "to_day": 20241201}),
        json!({"place": " "}), json!({"place": "x".repeat(121)}), json!({"place": ["Seoul"]}),
    ] {
        assert!(Filters::parse(&bad).is_err(), "{bad}");
    }
    assert!(Filters::parse(&json!({"place": "x".repeat(120)})).is_ok());
}

#[test]
fn wp0362_listed_view_pages_and_continues_from_the_last_item() {
    let store = Store::start();
    for (item, created) in [("i1", 10), ("i2", 30), ("i3", 20), ("i4", 50), ("i5", 40), ("i6", 60), ("i7", 5)] {
        store.lib(item, created, &format!("m/{item}.jpg"), false);
    }
    store.insert("sb_item", &[json!({"id": "i3", "item_id": "i3", "hidden_everywhere": true, "rev": 1})]);
    let event = Filters::parse(&json!({"event_id": "e".repeat(64)})).unwrap();
    assert!(page_plan(&store, View::All, &event, &[], None, 10).is_err(), "the host lists an event view first");
    assert!(find_page(&store, View::All, &event, &[], &ids(&["i1"]), None, 10).is_err());
    // The list's order wins (newest event first, not newest item); x9 is no library item, i3 is hidden.
    let order = ["i5", "i1", "x9", "i3", "i6", "i2", "i4", "i7"];
    let want = ids(&["i5", "i1", "i6", "i2", "i4", "i7"]);
    let f = listed(event, "event_items", &order);
    assert_eq!(pages(&store, View::All, &f, 2, false), (want.clone(), 3, "event_items"));
    assert_eq!(pages(&store, View::All, &f, 2, true), (want.clone(), 3, "event_items"), "continued from the last item id");
    assert_eq!(pages(&store, View::All, &f, 4, true).0, want);
    assert_eq!(pages(&store, View::Hidden, &f, 2, true).0, ids(&["i3"]));
    // A source list pages the same way under its own plan name.
    let source = listed(Filters::parse(&json!({"source_key": "0123456789abcdef0123456789abcdef"})).unwrap(), "source_items", &order);
    assert_eq!(pages(&store, View::All, &source, 3, true), (want, 2, "source_items"));
    // With Find the Find order is kept and the list filters it.
    let found = find_page(&store, View::All, &f, &[], &ids(&["i7", "i2", "i3", "i9", "i5"]), None, 10).unwrap();
    assert_eq!(found.rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["i7", "i2", "i5"]);
    // An empty list (a retired or unknown event) is an empty view.
    assert_eq!(pages(&store, View::All, &listed(Filters::default(), "event_items", &[]), 5, true), (Vec::new(), 1, "event_items"));
}

#[test]
fn wp0362_readers_table_owns_the_calendar_kinds() {
    let owner = |kind: EntryKind, subject: &str| READERS.iter().position(|(owns, _)| owns(kind, subject));
    assert_eq!(EntryKind::CALENDAR_KINDS.len(), 8);
    for kind in EntryKind::CALENDAR_KINDS {
        assert_eq!(owner(kind, "e"), Some(2), "{kind:?}");
        assert!(covers(&(kind, "e".into(), kind.field().unwrap_or_default().into())), "{kind:?}");
    }
    for kind in [EntryKind::CaptureDef, EntryKind::BatchDef, EntryKind::ItemHidden, EntryKind::TagLink, EntryKind::BookMember, EntryKind::NoteText] {
        assert_ne!(owner(kind, "x"), Some(2), "{kind:?}");
    }
}

#[test]
fn wp0362_check_now_reads_calendar_rows_and_reports_planted_differences() {
    let store = Store::start();
    store.define(CALENDAR_SCHEMA).unwrap();
    let ctx = |n: u32| SaveContext { save_id: support::id(500 + n), op_id: support::id(600 + n), op_hash: format!("{n:064x}"), actor: "operator".into(), actor_verified: true, at_ms: 1_764_000_000_000 };
    let mut lines: Vec<Line> = Vec::new();
    let mut save = |outcome: PlanOutcome| {
        let PlanOutcome::Planned(plan) = outcome else { panic!("nothing planned") };
        let results = store.commit(plan.commit_sql, plan.params.clone()).unwrap();
        assert_eq!(commit_outcome(&plan, &results).unwrap(), CommitOutcome::Applied);
        for e in plan.entries {
            lines.push(Line { v: 1, seq: lines.len() as u64 + 1, prev: "0".repeat(64), at_ms: e.at_ms, save_id: e.save_id, op_id: e.op_id, actor: e.actor,
                actor_verified: e.actor_verified, kind: e.kind, key: e.key, field: e.field, rev: e.rev, after: e.after });
        }
    };
    // Free text in the risky shapes (decision typed-strings): the name a date, the venue a record id.
    let when = serde_json::to_string(&json!({"start": When::new("2024-11-30", Precision::Date), "end": null})).unwrap();
    let event = EventRow {
        event_id: event_id_of(&format!("quick\n{}", support::id(1))), origin: "quick".into(), name: "2004-02-29".into(), kind: "fansign".into(), when_json: when,
        precision: "date".into(), earliest_day: 20241130, latest_day: 20241130, sort_day: 20241130, venue: Some("mailto:x".into()), city: Some("Seoul".into()),
        confirm_state: "confirmed".into(), subjects_json: serde_json::to_string(&[support::id(2)]).unwrap(), ..empty_event()
    };
    save(plan_event_define(&store, &[event.clone()], &ctx(1)).unwrap());
    let item = support::id(3);
    let identity = ItemIdentity { item_id: item.clone(), media_path: Some("m/i.jpg".into()), service: None, media_id: None, hash: None, created_at_ms: 3 };
    save(plan_placements(&store, &[PlacementWant { row: new_placement(&event.event_id, &item, "confirmed", "operator", 20241130), identity }], &ctx(2)).unwrap());
    let link = "https://example.com/summer?x=1";
    let attachment = AttachmentRow {
        attachment_id: attachment_id_of(&event.event_id, link), event_id: event.event_id.clone(), kind: "link".into(), link: Some(link.into()), scrape_id: None,
        file_type: None, size: None, state: "active".into(), added_at_ms: 1, rev: 0, field_save: BTreeMap::new(), last_op_id: None, last_op_hash: None, actor: None,
        created_at_ms: 0, updated_at_ms: 0,
    };
    save(plan_attachment(&store, &[attachment.clone()], &ctx(3)).unwrap());
    let latest: BTreeMap<FieldKey, Value> = lines.iter().filter_map(|l| field_key(l).map(|k| (k, l.after.clone()))).collect();
    let kinds: Vec<EntryKind> = latest.keys().map(|k| k.0).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    assert_eq!(kinds.len(), 5, "event.def, event.confirm, event.state, event.place, event.attach: {kinds:?}");
    let keys: Vec<FieldKey> = latest.keys().cloned().collect();
    assert!(keys.iter().all(covers));
    assert_eq!(row_values(&store, &keys).unwrap(), latest, "Check now is equal");
    store.sql(
        "UPDATE type::record('sb_event', $e) SET name = 'planted'; UPDATE type::record('sb_placement', $p) SET state = 'rejected'; UPDATE type::record('sb_attachment', $a) SET state = 'removed';",
        json!({"e": event.event_id, "p": placement_key(&event.event_id, &item), "a": attachment.attachment_id}),
    );
    let planted = row_values(&store, &keys).unwrap();
    let differ: Vec<EntryKind> = keys.iter().filter(|k| planted.get(*k) != latest.get(*k)).map(|k| k.0).collect();
    assert_eq!(differ, [EntryKind::EventDef, EntryKind::EventPlace, EntryKind::EventAttach], "each planted difference is reported, nothing else");
}
