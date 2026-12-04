//! WP-0361 (VV-0361-TD-030, TD-031): the book plan's order and ties, the Subject filter composed
//! with kinds, Favourites, Hidden, tags, album and Find, and the marks of book tiles, on the pinned
//! SurrealDB 4.0.1 server.

mod support;

use std::collections::HashSet;

use serde_json::{json, Value};
use support::{id, Store};
use voxvulgi_sourcebook::book_filters::{add_marks, book_marks, who_marks};
use voxvulgi_sourcebook::gallery_plans::{find_page, page_plan, parse_cursor, Cursor, Filters, View};

fn lib(item: &str, created: i64, ext: &str) -> Value {
    json!({"id": item, "vv_id": item, "created_at_ms": created, "media_path": format!("m/{item}.{ext}"), "file_status": "available",
        "title": item, "width": null, "height": null, "video_codec": if ext == "mkv" { json!("h264") } else { Value::Null }, "audio_codec": null})
}

fn book(subject: &str, item: &str, when: i64, in_book: bool, hidden_here: bool) -> Value {
    json!({"id": format!("{subject}.{item}"), "subject_id": subject, "item_id": item,
        "basis": {"sources": [], "group_sources": [], "added": in_book}, "in_book": in_book, "hidden_in_book": hidden_here,
        "book_when_ms": when, "when_basis": "download", "upload_at_ms": null, "item_created_at_ms": when, "rev": 1, "field_save": {"book_basis": "s0"}})
}

fn subject(sid: &str, kind: &str, name: &str) -> Value {
    json!({"id": sid, "subject_id": sid, "kind": kind, "names": [{"name": name, "fold": name.to_lowercase(), "match": true}], "name": name,
        "name_fold": name.to_lowercase(), "begin_date": null, "sb_state": "active", "merged_into": null, "rev": 1, "field_save": {}})
}

fn filters(input: Value) -> Filters {
    Filters::parse(&input).unwrap()
}

/// Every page of a view, the cursor passed through JSON as the frontend does.
fn pages(store: &Store, view: View, filters: &Filters, favourites: &[String], limit: usize) -> Vec<String> {
    let (mut out, mut cursor): (Vec<String>, Option<Cursor>) = (Vec::new(), None);
    loop {
        let parsed = parse_cursor(&json!({"cursor": cursor.as_ref().map(Cursor::json)})).unwrap();
        let picked = page_plan(store, view, filters, favourites, parsed, limit).unwrap();
        assert!(picked.rows.len() <= limit);
        out.extend(picked.rows.iter().map(|r| r.id.clone()));
        match picked.next {
            Some(next) => cursor = Some(next),
            None => return out,
        }
    }
}

#[test]
fn wp0361_book_when_order_and_ties() {
    let store = Store::start();
    let s = id(1);
    store.insert("sb_subject", &[subject(&s, "person", "Summer")]);
    // 1,050 items with one book date (the WP-0360 D9 lesson), 20 newer, 20 older, 5 out of the book.
    let mut wanted: Vec<(i64, String)> = Vec::new();
    let (mut libs, mut rows) = (Vec::new(), Vec::new());
    for i in 0..1_095 {
        let item = format!("i{i:05}");
        let when = match i { 0..1_050 => 5_000, 1_050..1_070 => 6_000 + i, 1_070..1_090 => 1_000 + i, _ => 7_000 };
        let in_book = i < 1_090;
        libs.push(lib(&item, 10_000 - i, "jpg"));
        rows.push(book(&s, &item, when, in_book, false));
        if in_book {
            wanted.push((when, item));
        }
    }
    store.insert("library_item", &libs);
    store.insert("sb_book_item", &rows);
    wanted.sort_by(|a, b| b.cmp(a));
    let wanted: Vec<String> = wanted.into_iter().map(|(_, id)| id).collect();
    let got = pages(&store, View::All, &filters(json!({"subject_id": s})), &[], 48);
    assert_eq!(got.len(), 1_090, "no gaps");
    assert_eq!(got.iter().collect::<HashSet<_>>().len(), 1_090, "no repeats");
    assert_eq!(got, wanted, "newest book date first, item id breaking ties");
    // The cursor of a book page carries the book date; a cursor without it is refused.
    let first = page_plan(&store, View::All, &filters(json!({"subject_id": s})), &[], None, 48).unwrap();
    assert_eq!((first.plan, first.next.and_then(|n| n.book_when_ms)), ("book_when", Some(5_000)));
    assert!(page_plan(&store, View::All, &filters(json!({"subject_id": s})), &[], Some(Cursor::new(5, "i00001")), 48).is_err());
}

#[test]
fn wp0361_subject_filter_composes() {
    let store = Store::start();
    let (s, g) = (id(1), id(2));
    store.insert("sb_subject", &[subject(&s, "person", "Summer"), subject(&g, "group", "ODD YOUTH")]);
    // p0..p5 pictures, v0..v2 videos; o0 a picture outside her book.
    let items = ["p0", "p1", "p2", "p3", "p4", "p5", "v0", "v1", "v2", "o0"];
    store.insert("library_item", &items.iter().enumerate().map(|(i, it)| lib(it, 100 + i as i64, if it.starts_with('v') { "mkv" } else { "jpg" })).collect::<Vec<_>>());
    let mut rows: Vec<Value> = items[..9].iter().enumerate().map(|(i, it)| book(&s, it, 1_000 - i as i64, true, *it == "p2")).collect();
    rows.push(book(&s, "o0", 2_000, false, false));
    rows.push(book(&g, "p0", 5, true, false));
    store.insert("sb_book_item", &rows);
    // p3 hidden everywhere; tag t1 on p0, p1, v0; album a1 holds p4, p1, o0 in that order.
    store.insert("sb_item", &[json!({"id": "p3", "item_id": "p3", "hidden_everywhere": true, "rev": 1})]);
    let (t1, a1) = (id(11), id(12));
    let link = |tag: &str, item: &str, pos: Option<&str>| json!({"id": format!("{tag}.{item}"), "tag_id": tag, "sb_tag_id": tag, "item_id": item,
        "linked": true, "pos": pos, "item_created_at_ms": 1, "at_ms": 1});
    store.insert("library_item_tag", &[link(&t1, "p0", None), link(&t1, "p1", None), link(&t1, "v0", None),
        link(&a1, "p4", Some("a0")), link(&a1, "p1", Some("a1")), link(&a1, "o0", Some("a2"))]);
    let f = |extra: Value| { let mut v = json!({"subject_id": s}); v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone()); filters(v) };
    let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(pages(&store, View::All, &f(json!({})), &[], 2), ids(&["p0", "p1", "p4", "p5", "v0", "v1", "v2"]), "hidden from the book and hidden everywhere left out; book order");
    assert_eq!(pages(&store, View::Pictures, &f(json!({})), &[], 3), ids(&["p0", "p1", "p4", "p5"]));
    assert_eq!(pages(&store, View::Videos, &f(json!({})), &[], 3), ids(&["v0", "v1", "v2"]));
    assert_eq!(pages(&store, View::Hidden, &f(json!({})), &[], 3), ids(&["p2", "p3"]), "hidden from this book or everywhere");
    assert_eq!(pages(&store, View::Favourites, &f(json!({})), &ids(&["v1", "p2", "o0", "p5"]), 3), ids(&["p5", "v1"]));
    assert_eq!(pages(&store, View::All, &f(json!({"tag_ids": [t1]})), &[], 2), ids(&["p0", "p1", "v0"]), "tag by point reads, book order");
    assert_eq!(pages(&store, View::All, &f(json!({"album_id": a1})), &[], 1), ids(&["p4", "p1"]), "album order wins, the book filters");
    // Find keeps its own order; the book is a point-read filter.
    let list = ids(&["v2", "o0", "p3", "p0", "p2"]);
    let picked = find_page(&store, View::All, &f(json!({})), &[], &list, None, 10).unwrap();
    assert_eq!(picked.rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>(), ids(&["v2", "p0"]));
    // Without a subject the gallery is unchanged.
    assert_eq!(pages(&store, View::Pictures, &filters(json!({})), &[], 4), ids(&["o0", "p5", "p4", "p2", "p1", "p0"]));
    // Invalid ids are refused before any read.
    assert!(Filters::parse(&json!({"subject_id": "Summer"})).is_err());
    assert!(Filters::parse(&json!({"source_key": "ABC"})).is_err());
}

#[test]
fn wp0361_who_marks_shape() {
    let store = Store::start();
    let (s, g, b) = (id(1), id(2), id(3));
    store.insert("sb_subject", &[subject(&s, "person", "Summer"), subject(&g, "group", "ODD YOUTH"), subject(&b, "brand", "Brand")]);
    store.insert("library_item", &[lib("p0", 1, "jpg"), lib("p1", 2, "jpg")]);
    store.insert("sb_book_item", &[book(&s, "p0", 9, true, false), book(&g, "p0", 9, true, false), book(&b, "p0", 9, true, true), book(&s, "p1", 3, false, false)]);
    let who = who_marks(&store, &["p0".to_owned(), "p1".to_owned()]).unwrap();
    let p0 = who.get("p0").cloned().unwrap_or_default();
    assert_eq!(p0, (vec![s.clone(), g.clone()], 0), "persons first; a book hiding the item leaves it out");
    assert!(who.get("p1").is_none_or(|w| w.0.is_empty()), "not in the book: no mark");
    let marks = book_marks(&store, &s, &["p0".to_owned(), "p1".to_owned()]).unwrap();
    let mut row = json!({"id": "p0"});
    add_marks(&mut row, Some(&p0), marks.get("p0"));
    assert_eq!(row["sb_who"], json!([s, g]));
    assert_eq!(row["sb_who_more"], 0);
    assert_eq!(row["sb_book"], json!({"when_ms": 9, "when_basis": "download", "upload_at_ms": null, "hidden_in_book": false,
        "basis": {"sources": [], "group_sources": [], "added": true}}));
    let mut bare = json!({"id": "p9"});
    add_marks(&mut bare, None, None);
    assert_eq!((bare["sb_who"].clone(), bare["sb_who_more"].clone(), bare.get("sb_book").is_none()), (json!([]), json!(0), true));
}

#[test]
fn wp0361_source_filter_members() {
    use voxvulgi_sourcebook::book_filters::resolve_source;
    use voxvulgi_subjects::sync::SubscriptionRef;
    let store = Store::start();
    let sub = id(40);
    let url = "https://www.youtube.com/@ODD_YOUTH/shorts";
    let link = voxvulgi_subjects::profile_link("youtube", url, None);
    let ctx = voxvulgi_annotations::SaveContext { save_id: id(41), op_id: id(42), op_hash: "c".repeat(64), actor: "operator".into(), actor_verified: true, at_ms: 1 };
    let voxvulgi_annotations::PlanOutcome::Planned(plan) = voxvulgi_subjects::plan::plan_source_def(None, &link, "shorts", &ctx).unwrap() else { panic!() };
    voxvulgi_kernel::StorePort::commit(&store, plan.commit_sql, plan.params).unwrap();
    // s0..s4 downloaded (s4 a video, s3 hidden everywhere, s2 no longer available), m5 not
    // downloaded; o0 a picture of another subscription. Upload dates: s1 at 900, s4 at 50.
    let mut libs: Vec<Value> = (0..5).map(|i| lib(&format!("s{i}"), 100 + i, if i == 4 { "mkv" } else { "jpg" })).collect();
    libs[2]["file_status"] = json!("missing");
    libs.push(lib("o0", 500, "jpg"));
    store.insert("library_item", &libs);
    store.insert("sb_item", &[json!({"id": "s3", "item_id": "s3", "hidden_everywhere": true, "rev": 1})]);
    let identities: Vec<Value> = (0..5).map(|i| json!({"id": format!("youtube__v{i}"), "service": "youtube", "media_id": format!("v{i}"), "library_item_id": format!("s{i}")})).collect();
    store.insert("media_source_identity", &identities);
    let members: Vec<Value> = (0..6).map(|i| json!({"source_subscription_id": sub, "service": "youtube", "media_id": format!("v{i}")})).collect();
    store.insert("media_source_membership", &members);
    let meta: Vec<Value> = [(1, 900), (4, 50)].iter().map(|(i, at)| json!({"id": voxvulgi_subjects::archiver::metadata_key("youtube", &format!("v{i}")),
        "service": "youtube", "media_id": format!("v{i}"), "published_at_ms": at})).collect();
    store.insert("media_provider_metadata", &meta);
    let subs = [SubscriptionRef { service: "youtube".into(), subscription_id: sub.clone(), title: "shorts".into(), source_url: url.into(),
        canonical_profile_id: None, active: true, last_checked_at_ms: None }];
    let key = voxvulgi_subjects::source_key(&link.link);
    let mut f = filters(json!({"source_key": key}));
    assert!(page_plan(&store, View::All, &f, &[], None, 10).is_err(), "a source view is read through resolve_source first");
    resolve_source(&store, &mut f, &subs).unwrap();
    let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    // Book order: upload date, else download date, newest first; s2 not available, s3 hidden.
    assert_eq!(f.source_items.as_deref().cloned().unwrap_or_default(), ids(&["s1", "s3", "s0", "s4"]));
    assert_eq!(pages(&store, View::All, &f, &[], 1), ids(&["s1", "s0", "s4"]));
    assert_eq!(pages(&store, View::Pictures, &f, &[], 2), ids(&["s1", "s0"]));
    assert_eq!(pages(&store, View::Hidden, &f, &[], 2), ids(&["s3"]));
    let first = page_plan(&store, View::All, &f, &[], None, 10).unwrap();
    assert_eq!(first.plan, "source_items");
    // With Find the Find order is kept and the source filters.
    let picked = find_page(&store, View::All, &f, &[], &ids(&["o0", "s4", "s1"]), None, 10).unwrap();
    assert_eq!(picked.rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>(), ids(&["s4", "s1"]));
    // An unknown source is an empty view.
    let mut none = filters(json!({"source_key": "0123456789abcdef0123456789abcdef"}));
    resolve_source(&store, &mut none, &subs).unwrap();
    assert!(pages(&store, View::All, &none, &[], 5).is_empty());
}

#[test]
fn wp0361_retired_subject_book_is_empty() {
    // D1 (decision mt06-remediation): a deleted or merged-away subject's book answers no rows,
    // plan subject_retired, in pages, Find, walks and counts; Undo brings the book back.
    use voxvulgi_sourcebook::book_filters::retired_state;
    use voxvulgi_sourcebook::bulk::{run_undo, Change};
    use voxvulgi_sourcebook::gallery_plans::view_ids;
    let store = Store::start();
    let (s, t) = (id(1), id(2));
    store.insert("sb_subject", &[subject(&s, "brand", "Old Brand"), subject(&t, "brand", "New Brand")]);
    store.insert("library_item", &(0..3).map(|i| lib(&format!("b{i}"), 10 + i, "jpg")).collect::<Vec<_>>());
    store.insert("sb_book_item", &(0..3).map(|i| book(&s, &format!("b{i}"), 10 + i, true, false)).collect::<Vec<_>>());
    let host = support::Host::new(&store);
    let f = filters(json!({"subject_id": s}));
    let all = vec!["b2".to_owned(), "b1".to_owned(), "b0".to_owned()];
    assert_eq!(pages(&store, View::All, &f, &[], 2), all);
    let ctx = |n: u32| voxvulgi_annotations::SaveContext { save_id: id(60 + n), op_id: id(70 + n), op_hash: format!("{n:064x}"), actor: "operator".into(), actor_verified: true, at_ms: 1 };
    for (n, state) in [(1, "deleted".to_owned()), (2, format!("merged:{t}"))] {
        let row = voxvulgi_subjects::rows::subject_rows_by_key(&store, &[s.clone()]).unwrap().remove(0);
        let voxvulgi_annotations::PlanOutcome::Planned(plan) = voxvulgi_subjects::plan::plan_subject_state(&row, &state, &ctx(n)).unwrap() else { panic!() };
        voxvulgi_kernel::StorePort::commit(&store, plan.commit_sql, plan.params).unwrap();
        assert_eq!(retired_state(&store, &s).unwrap(), Some(state.clone()));
        for view in [View::All, View::Pictures, View::Hidden] {
            let picked = page_plan(&store, view, &f, &[], None, 200).unwrap();
            assert_eq!((picked.rows.len(), picked.plan, picked.next.is_none()), (0, "subject_retired", true), "{state} {view:?}");
        }
        let with_tag = filters(json!({"subject_id": s, "tag_ids": [id(9)]}));
        assert_eq!(page_plan(&store, View::All, &with_tag, &[], None, 200).unwrap().plan, "subject_retired");
        let found = find_page(&store, View::All, &f, &[], &all, None, 200).unwrap();
        assert_eq!((found.rows.len(), found.plan), (0, "subject_retired"), "Find is empty too");
        let (walked, over) = view_ids(&store, View::All, &f, &[], 20_000, &voxvulgi_kernel::CancelFlag::new()).unwrap();
        assert!(walked.is_empty() && !over, "counts, bulk view targets and Facial walk nothing");
        // Undo of the delete or merge (the retire run's subject_state change) brings the book back.
        let undo = vec![Change { tag_id: s.clone(), item_id: String::new(), field: "subject_state".into(), before: json!("active"), after: json!(state) }];
        let report = run_undo(&store, &host, &undo, &|_| {}, &voxvulgi_kernel::CancelFlag::new()).unwrap();
        assert_eq!(report.changed, 1);
        assert_eq!(retired_state(&store, &s).unwrap(), None);
        assert_eq!(pages(&store, View::All, &f, &[], 2), all, "the book is back after Undo");
    }
    // An unknown subject is not retired: its book is simply empty.
    let unknown = filters(json!({"subject_id": id(99)}));
    assert_eq!(page_plan(&store, View::All, &unknown, &[], None, 10).unwrap().plan, "book_when");
}
