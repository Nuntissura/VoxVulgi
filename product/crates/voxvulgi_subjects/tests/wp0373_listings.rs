//! WP-0373 (VV-0373-TD-003): a listing (the link `sourcebook.source.add` makes) brings nothing
//! into a book and takes no place among the 64 linked sources, per subject: the operator linking
//! the same source to another subject changes nothing for the subjects that only list it; the
//! operator's link of the listing subject clears the mark; adoption over a listed account keeps
//! who listed it; a merge moves a listing with its facts.

mod fake;

use fake::*;
use serde_json::json;
use voxvulgi_kernel::{CancelFlag, EntryKind, ErrorCode, StorePort};
use voxvulgi_subjects::plan::{plan_source_defs, plan_source_link_as, SourceDefInput};
use voxvulgi_subjects::profile::{profile_link, source_key};
use voxvulgi_subjects::reads::{check_listing_room, check_source_room, link_row, list_subjects, sources, subject_row};
use voxvulgi_subjects::retire::run_retire;
use voxvulgi_subjects::schema::SubjectKind;
use voxvulgi_subjects::sync::{link_sources, run_sync};
use voxvulgi_subjects::{LinkAdded, MAX_LISTINGS};

const URL: &str = "https://www.youtube.com/@odd_youth/videos";
const SUB: &str = "a0000000-0000-4000-8000-00000000000a";

fn facts(by: &str, note: &str) -> LinkAdded {
    LinkAdded { added_by: by.into(), added_at_ms: 7, added_verified: true, via: "agent".into(), note: Some(note.into()), listing: true }
}

/// A source row as `sourcebook.source.add` writes it for a seat (via agent).
fn listed_source(store: &FakeStore, service: &str, link: &str, state: &str) -> String {
    let key = source_key(link);
    store.tables().sb_source.insert(key.clone(), json!({"source_key": key, "service": service, "profile_link": link, "profile_id": null, "label": link, "via": "agent",
        "state": state, "added_by": "seat-1", "added_at_ms": 7, "added_verified": true, "rev": 1, "field_save": {}}));
    key
}

/// A listing of `key` for `subject_id`, through the planner and the host's save.
fn list_for(host: &FakeHost, subject_id: &str, key: &str, added: &LinkAdded) {
    let port: &dyn StorePort = &host.store;
    let saved = save_now(host, &mut |ctx| {
        let subject = subject_row(port, subject_id)?.unwrap();
        let source = sources(port, &[key.to_owned()])?.remove(0);
        plan_source_link_as(&subject, &source, link_row(port, subject_id, key)?.as_ref(), true, Some(added), ctx)
    });
    assert!(saved.applied);
}

fn counts(store: &FakeStore, subject_id: &str) -> (u64, u64) {
    let entry = list_subjects(store, true, false).unwrap().into_iter().find(|e| e.subject_id == subject_id).unwrap();
    (entry.sources, entry.sources_listed)
}

#[test]
fn wp0373_a_listing_counts_for_no_subject_until_the_operator_links_that_subject() {
    let store = FakeStore::default();
    let host = FakeHost::new(&store);
    host.subscribe("youtube", SUB, URL, "ODD YOUTH");
    for i in 0..3 {
        let item = format!("i{i:02}");
        store.lib(&item, 1_750_000_000_000 + i);
        store.member(SUB, true, "youtube", &format!("v{i}"), Some(&item), Some(1_700_000_000_000 + i));
        host.title(&item, "Summer fancam");
    }
    let (a, b, g, m) = (s(1), s(2), s(3), s(4));
    make_subject(&host, &a, SubjectKind::Person, &[("Aria", true)]);
    make_subject(&host, &b, SubjectKind::Person, &[("Bora", true)]);
    make_subject(&host, &g, SubjectKind::Group, &[("ODD YOUTH", true)]);
    make_subject(&host, &m, SubjectKind::Person, &[("Summer", true)]);
    set_member(&host, &g, &m, true);
    // a seat lists the channel for B and for the group
    let link = profile_link("youtube", URL, None);
    let key = listed_source(&store, "youtube", &link.link, "listed");
    list_for(&host, &b, &key, &facts("seat-1", "for Bora"));
    list_for(&host, &g, &key, &facts("seat-2", "the group's"));
    let everyone = [a.clone(), b.clone(), g.clone(), m.clone()];
    run_sync(&store, &host, &everyone, &no_progress(), &CancelFlag::default()).unwrap();
    assert!(everyone.iter().all(|id| in_book(&store, id).is_empty()), "a listing brings nothing into a book");
    assert_eq!((counts(&store, &b), counts(&store, &g), counts(&store, &m)), ((0, 1), (0, 1), (0, 0)));
    // the operator links the channel to A only
    let saves = host.saves_count();
    let linked = link_sources(&store, &host, &a, &[(link.clone(), "ODD YOUTH".into())], &CancelFlag::default()).unwrap();
    assert_eq!((linked.changed, host.saves_count() - saves), (vec![key.clone()], 1), "one source.link line for A; the source row is left as it is");
    assert_eq!(store.tables().sb_source[&key]["via"], "agent");
    run_sync(&store, &host, &everyone, &no_progress(), &CancelFlag::default()).unwrap();
    assert_eq!(in_book(&store, &a).len(), 3);
    for id in [&b, &g, &m] {
        assert!(in_book(&store, id).is_empty(), "{id}: the subjects that only list the channel are as before");
    }
    assert_eq!((counts(&store, &a), counts(&store, &b), counts(&store, &g)), ((1, 0), (0, 1), (0, 1)));
    for (id, by) in [(&b, "seat-1"), (&g, "seat-2")] {
        let row = link_row(&store, id, &key).unwrap().unwrap();
        assert_eq!((row.is_listing(), row.counts(), row.added_by.as_deref()), (true, false, Some(by)));
    }
    // the operator's link of the group clears its mark: the group's book and its named member's fill
    let before = host.saves.lock().unwrap().len();
    let linked = link_sources(&store, &host, &g, &[(link.clone(), "ODD YOUTH".into())], &CancelFlag::default()).unwrap();
    assert_eq!(linked.changed, vec![key.clone()], "a listing that starts to count is a change");
    let line = host.saves.lock().unwrap()[before..].iter().flat_map(|s| s.lines.clone()).next().unwrap();
    assert_eq!((line.kind, line.after.clone()), (EntryKind::SourceLink, json!({"linked": true, "added_by": "seat-2", "added_at_ms": 7, "added_verified": true, "via": "agent", "note": "the group's", "listing": false})));
    let row = link_row(&store, &g, &key).unwrap().unwrap();
    assert_eq!((row.counts(), row.is_listing(), row.note.as_deref()), (true, false, Some("the group's")));
    run_sync(&store, &host, &everyone, &no_progress(), &CancelFlag::default()).unwrap();
    assert_eq!((in_book(&store, &g).len(), in_book(&store, &m).len(), in_book(&store, &b).len()), (3, 3, 0));
    assert_eq!(link_sources(&store, &host, &g, &[(link, "ODD YOUTH".into())], &CancelFlag::default()).unwrap().changed, Vec::<String>::new());
}

#[test]
fn wp0373_listings_take_no_place_among_the_64_and_have_their_own_limit() {
    let store = FakeStore::default();
    let host = FakeHost::new(&store);
    make_subject(&host, &s(1), SubjectKind::Person, &[("Summer", true)]);
    for n in 0..70 {
        let key = listed_source(&store, "page", &format!("page:https://fan.example.com/{n}"), "listed");
        list_for(&host, &s(1), &key, &facts("seat-1", "n"));
    }
    // 70 listings: all 64 places are free for the operator's links
    let many: Vec<_> = (0..64).map(|n| (profile_link("youtube", &format!("https://www.youtube.com/@channel{n}"), None), format!("channel {n}"))).collect();
    assert_eq!(link_sources(&store, &host, &s(1), &many, &CancelFlag::default()).unwrap().changed.len(), 64);
    assert_eq!(counts(&store, &s(1)), (64, 70));
    let full = check_source_room(&store, &s(1), 1).unwrap_err();
    assert_eq!((full.code, full.message.as_str()), (ErrorCode::TooLarge, "A subject has at most 64 sources (64 are linked); unlink one before linking more."));
    // the listings' own limit
    assert!(check_listing_room(&store, &s(1), MAX_LISTINGS - 70).is_ok());
    let over = check_listing_room(&store, &s(1), MAX_LISTINGS - 69).unwrap_err();
    assert_eq!((over.code, over.message.as_str()), (ErrorCode::TooLarge, "A subject has at most 1000 added sources (70 are listed); unlink some before adding more."));
}

#[test]
fn wp0373_adoption_keeps_who_listed_the_account() {
    let store = FakeStore::default();
    let host = FakeHost::new(&store);
    make_subject(&host, &s(1), SubjectKind::Person, &[("Summer", true)]);
    let key = listed_source(&store, "x", "x:@summer_fansite", "out_of_reach");
    list_for(&host, &s(1), &key, &facts("seat-1", "her fansite"));
    let defs = [SourceDefInput { service: "x".into(), profile_link: "x:@summer_fansite".into(), profile_id: Some("1001".into()), label: "summer_fansite".into(), via: "old_job".into(), state: "out_of_reach".into() }];
    let port: &dyn StorePort = &store;
    let before = host.saves.lock().unwrap().len();
    assert!(save_now(&host, &mut |ctx| plan_source_defs(port, &defs, ctx)).applied);
    let line = host.saves.lock().unwrap()[before].lines[0].clone();
    let def = json!({"profile_id": "1001", "label": "summer_fansite", "via": "old_job", "state": "out_of_reach", "added_by": "seat-1", "added_at_ms": 7, "added_verified": true});
    assert_eq!((line.kind, line.rev, line.after.clone()), (EntryKind::SourceDef, 2, def.clone()));
    let row = sources(&store, &[key.clone()]).unwrap().remove(0);
    assert_eq!((row.def_value(), row.rev, row.listed_only()), (def, 2, false), "the row and its line agree; it is the old job's account now");
    // a second adoption writes nothing
    assert!(!save_now(&host, &mut |ctx| plan_source_defs(port, &defs, ctx)).applied);
    assert_eq!(host.saves.lock().unwrap().len(), before + 1);
    // the seat's link is still a listing: the via of the source does not make it count
    let link = link_row(&store, &s(1), &key).unwrap().unwrap();
    assert_eq!((link.is_listing(), link.counts(), counts(&store, &s(1))), (true, false, (0, 1)));
    // the operator links the old job's account to her: the listing counts from then on
    let x = (voxvulgi_subjects::ProfileLink { service: "x".into(), link: "x:@summer_fansite".into(), profile_id: None }, "summer_fansite".to_owned());
    assert_eq!(link_sources(&store, &host, &s(1), &[x], &CancelFlag::default()).unwrap().changed, vec![key.clone()]);
    assert_eq!(counts(&store, &s(1)), (1, 0));
    // an X account only an agent listed is no old job's account: the operator's link is refused as before
    let other = listed_source(&store, "x", "x:@nobody", "out_of_reach");
    let nobody = (voxvulgi_subjects::ProfileLink { service: "x".into(), link: "x:@nobody".into(), profile_id: None }, "nobody".to_owned());
    assert_eq!(link_sources(&store, &host, &s(1), &[nobody], &CancelFlag::default()).unwrap_err().message, "Only accounts named in a brought-in old job can be linked as out of reach.");
    assert!(link_row(&store, &s(1), &other).unwrap().is_none());
}

#[test]
fn wp0373_merge_moves_a_listing_with_its_facts() {
    let store = FakeStore::default();
    let host = FakeHost::new(&store);
    let (from, into) = (s(1), s(2));
    make_subject(&host, &from, SubjectKind::Person, &[("Summer", true)]);
    make_subject(&host, &into, SubjectKind::Person, &[("Summer K", true)]);
    let channel = profile_link("youtube", URL, None);
    let counting = link_sources(&store, &host, &from, &[(channel, "ODD YOUTH".into())], &CancelFlag::default()).unwrap().changed.remove(0);
    let moved = listed_source(&store, "site", "site:https://fan.example.com", "listed");
    let shared = listed_source(&store, "page", "page:https://fan.example.com/both", "listed");
    list_for(&host, &from, &moved, &facts("seat-1", "2004-02-29"));
    list_for(&host, &from, &shared, &facts("seat-1", "from's"));
    list_for(&host, &into, &shared, &facts("seat-2", "into's"));
    list_for(&host, &into, &counting, &facts("seat-3", "listed by a seat"));
    let (report, changes) = run_retire(&store, &host, &from, Some(&into), &no_progress(), &CancelFlag::default()).unwrap();
    assert_eq!(report.links_moved, 3);
    let row = |subject: &str, key: &str| link_row(&store, subject, key).unwrap().unwrap();
    // a listing moves as a listing, with who added it and its note
    assert_eq!((row(&into, &moved).added(), row(&into, &moved).linked), (Some(facts("seat-1", "2004-02-29")), true));
    // where both list it, the target's own facts stay
    assert_eq!(row(&into, &shared).added(), Some(facts("seat-2", "into's")));
    // the moved link counts: the target's listing of that source counts from then on, its facts kept
    assert_eq!((row(&into, &counting).counts(), row(&into, &counting).added()), (true, Some(LinkAdded { listing: false, ..facts("seat-3", "listed by a seat") })));
    for key in [&moved, &shared, &counting] {
        assert!(!row(&from, key).linked);
    }
    assert_eq!(row(&from, &moved).added(), Some(facts("seat-1", "2004-02-29")), "the detached link keeps its facts");
    assert_eq!(counts(&store, &into), (1, 2));
    // the changes carry the link values, so Undo can put each link back as it was
    let of = |subject: &str, key: &str| changes.iter().find(|c| c.field == "source_linked" && c.tag_id == subject && c.item_id == key).map(|c| (c.before.clone(), c.after.clone()));
    let value = |linked: bool, by: &str, note: &str, listing: bool| json!({"linked": linked, "added_by": by, "added_at_ms": 7, "added_verified": true, "via": "agent", "note": note, "listing": listing});
    assert_eq!(of(&into, &moved), Some((json!(false), value(true, "seat-1", "2004-02-29", true))));
    assert_eq!(of(&from, &moved), Some((value(true, "seat-1", "2004-02-29", true), value(false, "seat-1", "2004-02-29", true))));
    assert_eq!(of(&into, &counting), Some((value(true, "seat-3", "listed by a seat", true), value(true, "seat-3", "listed by a seat", false))));
    assert_eq!(of(&from, &counting), Some((json!(true), json!(false))));
    assert_eq!(of(&into, &shared), None, "nothing changed for the target's own listing");
}
