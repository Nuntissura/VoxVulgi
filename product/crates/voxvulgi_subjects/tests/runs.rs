//! WP-0361 MT-02 run tests of voxvulgi_subjects on the fake store and sync host (tests/fake): the
//! book sync (F1, the duplicate pair, G1, a missing subscription, unlink, the second sync), the
//! book cursor, retire and undo, and restore's mapping and fill rule. Moved out of src so the
//! crate's src stays under the 5,000-line rule.

mod fake;

#[allow(unused_imports)]
mod prelude {
    pub use crate::fake::*;
    pub use serde_json::{json, Value};
    pub use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
    pub use voxvulgi_annotations::{ItemIdentity, NoteRow, PlanOutcome, SaveContext, NOTE_COMMIT_SQL};
    pub use voxvulgi_kernel::{CancelFlag, EntryKind, ErrorCode, SbError, StorePort};
    pub use voxvulgi_subjects::book_plans::*;
    pub use voxvulgi_subjects::plan::*;
    pub use voxvulgi_subjects::profile::{profile_link, source_key};
    pub use voxvulgi_subjects::reads::*;
    pub use voxvulgi_subjects::restore::*;
    pub use voxvulgi_subjects::retire::*;
    pub use voxvulgi_subjects::rows::*;
    pub use voxvulgi_subjects::schema::SubjectKind;
    pub use voxvulgi_subjects::sync::*;
}

mod sync {
    #[allow(unused_imports)]
    use crate::prelude::*;

    const PLAYLIST_HTTPS: &str = "https://www.youtube.com/playlist?list=PLfq6T_F4yVoagYifXC1lpr2Os5W-SCFWP";
    const PLAYLIST_HTTP: &str = "http://www.youtube.com/playlist?list=PLfq6T_F4yVoagYifXC1lpr2Os5W-SCFWP";
    const SUB_A: &str = "a0000000-0000-4000-8000-00000000000a";
    const SUB_B: &str = "b0000000-0000-4000-8000-00000000000b";

    fn link(host: &FakeHost, subject: &str, service: &str, url: &str) -> String {
        let pl = profile_link(service, url, None);
        let out = link_sources(&host.store, host, subject, &[(pl.clone(), "label".into())], &CancelFlag::default()).unwrap();
        assert!(out.changed.len() + out.unchanged.len() == 1);
        source_key(&pl.link)
    }

    fn sync(host: &FakeHost, ids: &[String]) -> SyncReport {
        run_sync(&host.store, host, ids, &no_progress(), &CancelFlag::default()).unwrap()
    }

    /// Fixture F1: a playlist subscription with 12 members (9 dated), the same URL subscribed again
    /// in http form holding the same 12, and one member not downloaded yet.
    fn f1() -> (FakeStore, FakeHost) {
        let store = FakeStore::default();
        let host = FakeHost::new(&store);
        host.subscribe("youtube", SUB_A, PLAYLIST_HTTPS, "Summer fancams");
        host.subscribe("youtube", SUB_B, PLAYLIST_HTTP, "Summer fancams");
        for i in 0..12 {
            let item = format!("i{i:02}");
            store.lib(&item, 1_750_000_000_000 + i);
            let published = (i < 9).then_some(1_700_000_000_000 + i * 1_000);
            store.member(SUB_A, true, "youtube", &format!("v{i}"), Some(&item), published);
            store.member(SUB_B, true, "youtube", &format!("v{i}"), Some(&item), published);
        }
        store.member(SUB_A, true, "youtube", "v-not-yet", None, None);
        make_subject(&host, &s(1), SubjectKind::Person, &[("Summer", true)]);
        (store, host)
    }

    #[test]
    fn wp0361_sync_f1_twelve_rows() {
        let (store, host) = f1();
        let key = link(&host, &s(1), "youtube", PLAYLIST_HTTP);
        let report = sync(&host, &[s(1)]);
        // the plan's "12 fixture items give 12 rows", read straight from the table
        assert_eq!(in_book(&store, &s(1)).len(), 12);
        assert_eq!(rows_of(&store, &s(1)).len(), 12);
        assert_eq!((report.added_to_book, report.changed, report.in_library, report.not_downloaded), (12, 12, 12, 1));
        let rows = rows_of(&store, &s(1));
        assert_eq!(rows.iter().filter(|r| r["when_basis"] == "upload").count(), 9);
        assert_eq!(rows.iter().filter(|r| r["when_basis"] == "download" && r["upload_at_ms"].is_null()).count(), 3);
        let first = rows.iter().find(|r| r["item_id"] == "i00").unwrap();
        assert_eq!((first["book_when_ms"].clone(), first["basis"]["sources"].clone()), (json!(1_700_000_000_000i64), json!([key])));
        let last = rows.iter().find(|r| r["item_id"] == "i11").unwrap();
        assert_eq!(last["book_when_ms"], json!(1_750_000_000_011i64), "undated: the download time");
        assert!(host.saves.lock().unwrap().iter().flat_map(|s| s.lines.iter()).filter(|l| l.kind == voxvulgi_kernel::EntryKind::BookMember).count() == 12);
        // a 13th member after a refresh gives exactly 13
        store.lib("i12", 1_760_000_000_000);
        store.member(SUB_A, true, "youtube", "v12", Some("i12"), Some(1_760_000_000_000));
        store.member(SUB_B, true, "youtube", "v12", Some("i12"), Some(1_760_000_000_000));
        let report = sync(&host, &[s(1)]);
        assert_eq!((report.added_to_book, report.changed), (1, 1));
        assert_eq!(in_book(&store, &s(1)).len(), 13);
        // relinking and a second sync add 0 rows and 0 journal lines
        let lines = host.lines();
        let relink = link_sources(&store, &host, &s(1), &[(profile_link("youtube", PLAYLIST_HTTPS, None), "x".into())], &CancelFlag::default()).unwrap();
        assert_eq!((relink.changed.len(), relink.unchanged), (0, vec![key.clone()]));
        let again = sync(&host, &[s(1)]);
        assert_eq!((again.changed, again.unchanged), (0, 13));
        assert_eq!(host.lines(), lines);
        assert_eq!(rows_of(&store, &s(1)).len(), 13);
    }

    #[test]
    fn wp0361_sync_duplicate_subscription_counts_once() {
        let (store, host) = f1();
        // the http and https subscriptions are one source
        let groups = group_subscriptions(&host.subscriptions().unwrap());
        assert_eq!(groups.len(), 1);
        assert!(groups[0].twice);
        assert_eq!(groups[0].subscriptions.len(), 2);
        let key = link(&host, &s(1), "youtube", PLAYLIST_HTTPS);
        let source = sources(&store, &[key.clone()]).unwrap().remove(0);
        assert_eq!(matching_subscriptions(&source, &host.subscriptions().unwrap()).len(), 2);
        let report = sync(&host, &[s(1)]);
        assert_eq!((report.subscriptions, report.members_read, report.in_library), (2, 25, 12), "each subscription read once; items counted once");
        assert_eq!(rows_of(&store, &s(1)).len(), 12);
        // the same subscription linked to a second subject in the same run is read once
        make_subject(&host, &s(2), SubjectKind::Group, &[("ODD YOUTH", true)]);
        link(&host, &s(2), "youtube", PLAYLIST_HTTP);
        let both = sync(&host, &[s(1), s(2)]);
        assert_eq!(both.subscriptions, 2);
        assert_eq!(in_book(&store, &s(2)).len(), 12);
        // a string-typed id is found by the string form; a uuid-typed one only by the uuid form
        let (members_uuid, _) = voxvulgi_subjects::archiver::members_request(SUB_A);
        assert!(members_uuid.starts_with("LET $sid_uuid = <uuid>$sid;"));
        let (members_text, params) = voxvulgi_subjects::archiver::members_request("legacy-7");
        assert_eq!((members_text.as_str(), params["sid_uuid"].clone()), (voxvulgi_subjects::archiver::MEMBERS_SQL, json!("legacy-7")));
    }

    #[test]
    fn wp0361_sync_member_only_when_named_g1() {
        let store = FakeStore::default();
        let host = FakeHost::new(&store);
        let group_url = "https://www.youtube.com/@ODD_YOUTH/videos";
        host.subscribe("youtube", SUB_A, group_url, "ODD YOUTH");
        let titles = [
            "ODD YOUTH Summer fancam",                  // 0 Summer
            "SUMMER focus cam",                         // 1 Summer
            "\u{C368}\u{BA38}\u{AC00} \u{CD94}\u{B294} \u{CDA4}", // 2 Summer (Hangul with a particle)
            "Summer's birthday",                        // 3 Summer
            "[4K] summer",                              // 4 Summer
            "summertime cover",                         // 5 nobody
            "Summerfest stage",                         // 6 nobody
            "Summer & Aria duet",                       // 7 Summer and Aria
        ];
        for i in 0..20 {
            let item = format!("g{i:02}");
            store.lib(&item, 1_750_000_000_000 + i);
            store.member(SUB_A, true, "youtube", &format!("gv{i}"), Some(&item), None);
            host.title(&item, titles.get(i as usize).copied().unwrap_or("ODD YOUTH group stage"));
        }
        make_subject(&host, &s(1), SubjectKind::Group, &[("ODD YOUTH", true)]);
        make_subject(&host, &s(2), SubjectKind::Person, &[("Summer", true), ("\u{C368}\u{BA38}", true)]);
        make_subject(&host, &s(3), SubjectKind::Person, &[("Aria", true)]);
        link(&host, &s(1), "youtube", group_url);
        set_member(&host, &s(1), &s(2), true);
        set_member(&host, &s(1), &s(3), true);
        let all = concerned_subjects(&store, &s(1)).unwrap();
        assert_eq!(all, [s(1), s(2), s(3)]);
        sync(&host, &all);
        let ids = |v: &[usize]| v.iter().map(|i| format!("g{i:02}")).collect::<BTreeSet<_>>();
        assert_eq!(in_book(&store, &s(1)).len(), 20, "the group's book holds all 20");
        assert_eq!(in_book(&store, &s(2)), ids(&[0, 1, 2, 3, 4, 7]), "member only when named");
        assert_eq!(in_book(&store, &s(3)), ids(&[7]), "the item naming two members is in both books");
        let row = rows_of(&store, &s(2)).into_iter().find(|r| r["item_id"] == "g00").unwrap();
        assert_eq!((row["basis"]["sources"].clone(), row["basis"]["group_sources"].as_array().unwrap().len()), (json!([]), 1));
        // an item added by hand stays through both changes below
        let port: &dyn StorePort = &store;
        save_now(&host, &mut |ctx| {
            let subject = subject_row(port, &s(2))?.unwrap();
            let current = book_rows(port, &s(2), &["g19".to_owned()])?.remove(0);
            let identity = host.identities(&["g19".to_owned()])?.remove(0);
            plan_book(&[(identity, current, Some(BookBasis::new([], [], true)), None, BookDates { upload_at_ms: None, item_created_at_ms: 1_750_000_000_019 })], &subject, ctx)
        });
        // switching "Summer" off for titles leaves the Hangul match
        save_now(&host, &mut |ctx| {
            let row = subject_row(port, &s(2))?.unwrap();
            voxvulgi_subjects::plan::plan_subject_define(&s(2), Some(&row), &[("Summer".into(), false), ("\u{C368}\u{BA38}".into(), true)], SubjectKind::Person, None, row.rev, None, false, ctx)
        });
        sync(&host, &[s(2)]);
        assert_eq!(in_book(&store, &s(2)), ids(&[2, 19]));
        assert_eq!(rows_of(&store, &s(2)).len(), 7, "rows that left are kept");
        // out of the group: the named items leave, the added one stays
        set_member(&host, &s(1), &s(2), false);
        sync(&host, &[s(2)]);
        assert_eq!(in_book(&store, &s(2)), ids(&[19]));
        assert_eq!(in_book(&store, &s(1)).len(), 20);
    }

    #[test]
    fn wp0361_sync_missing_subscription_changes_nothing() {
        let (store, host) = f1();
        let key = link(&host, &s(1), "youtube", PLAYLIST_HTTPS);
        sync(&host, &[s(1)]);
        let before = rows_of(&store, &s(1));
        // the operator deleted both subscriptions on the archiver page
        host.subs.lock().unwrap().clear();
        let lines = host.lines();
        let report = sync(&host, &[s(1)]);
        assert_eq!(report.changed, 0);
        assert_eq!(host.lines(), lines);
        assert_eq!(rows_of(&store, &s(1)), before, "the book keeps its items (open decision 2)");
        let link_row = link_row(&store, &s(1), &key).unwrap().unwrap();
        assert_eq!(link_row.sync["found"], json!(false), "the subject page shows Not found in your subscriptions");
        // fewer items listed (a video removed from the archive) takes that item out
        host.subscribe("youtube", SUB_A, PLAYLIST_HTTPS, "Summer fancams");
        store.tables().membership.retain(|(sid, _, _, media)| !(sid == SUB_A && media == "v0"));
        sync(&host, &[s(1)]);
        assert_eq!(in_book(&store, &s(1)).len(), 11);
        assert_eq!(rows_of(&store, &s(1)).len(), 12);
    }

    #[test]
    fn wp0361_unlink_keeps_added_and_hidden() {
        let (store, host) = f1();
        let key = link(&host, &s(1), "youtube", PLAYLIST_HTTPS);
        sync(&host, &[s(1)]);
        let port: &dyn StorePort = &store;
        // i00 added by hand too, i01 hidden from this book
        save_now(&host, &mut |ctx| {
            let subject = subject_row(port, &s(1))?.unwrap();
            let rows = book_rows(port, &s(1), &["i00".to_owned(), "i01".to_owned()])?;
            let ids = host.identities(&["i00".to_owned(), "i01".to_owned()])?;
            let mut added = rows[0].clone().unwrap().basis;
            added.added = true;
            plan_book(&[(ids[0].clone(), rows[0].clone(), Some(added), None, rows[0].as_ref().unwrap().dates()), (ids[1].clone(), rows[1].clone(), None, Some(true), rows[1].as_ref().unwrap().dates())], &subject, ctx)
        });
        let report = run_unlink(&store, &host, &s(1), &[key.clone()], &no_progress(), &CancelFlag::default()).unwrap();
        assert_eq!(report.left_book, 11);
        assert_eq!(in_book(&store, &s(1)), BTreeSet::from(["i00".to_owned()]));
        let rows = rows_of(&store, &s(1));
        assert_eq!(rows.len(), 12, "every row kept");
        let i01 = rows.iter().find(|r| r["item_id"] == "i01").unwrap();
        assert_eq!((i01["in_book"].clone(), i01["hidden_in_book"].clone()), (json!(false), json!(true)), "a returning item keeps its hide");
        assert!(rows.iter().all(|r| r["basis"]["sources"] == json!([])));
        assert_eq!(store.tables().sb_source_link.values().filter(|l| l["linked"] == true).count(), 0, "the link row is detached, not deleted");
        assert_eq!(store.tables().sb_source_link.len(), 1);
        // the subscription rows were never written
        assert_eq!(host.subscriptions().unwrap().len(), 2);
    }

    #[test]
    fn wp0361_second_sync_writes_nothing() {
        let (store, host) = f1();
        link(&host, &s(1), "youtube", PLAYLIST_HTTPS);
        sync(&host, &[s(1)]);
        let (saves, lines) = (host.saves_count(), host.lines());
        let snapshot = (rows_of(&store, &s(1)), store.tables().sb_source_link.clone());
        let again = sync(&host, &[s(1)]);
        assert_eq!((again.changed, again.chunks, again.added_to_book, again.left_book), (0, 0, 0, 0));
        assert_eq!((host.saves_count(), host.lines()), (saves, lines), "no save, no journal line");
        assert_eq!((rows_of(&store, &s(1)), store.tables().sb_source_link.clone()), snapshot);
        // a date that arrives later moves the item at the next sync, without a journal line
        store.tables().metadata.insert(("youtube".into(), "v11".into()), Some(1_690_000_000_000));
        let moved = sync(&host, &[s(1)]);
        assert_eq!(moved.changed, 1);
        assert_eq!(host.lines(), lines, "upload dates are not journaled");
        let row = rows_of(&store, &s(1)).into_iter().find(|r| r["item_id"] == "i11").unwrap();
        assert_eq!((row["when_basis"].clone(), row["book_when_ms"].clone()), (json!("upload"), json!(1_690_000_000_000i64)));
        // a deleted subject is skipped by a sync
        save_now(&host, &mut |ctx| voxvulgi_subjects::plan::plan_subject_state(&subject_row(&store, &s(1))?.unwrap(), "deleted", ctx));
        assert_eq!(sync(&host, &[s(1)]).subjects, 0);
    }
}

mod book_plans {
    #[allow(unused_imports)]
    use crate::prelude::*;
    use std::collections::BTreeSet;

    fn put(store: &FakeStore, subject: &str, item: &str, when: i64, in_book: bool, hidden: bool) {
        let basis = if in_book { BookBasis::new(["0123456789abcdef0123456789abcdef".to_owned()], [], false) } else { BookBasis::default() };
        let row = book_row(subject, item, basis, hidden, BookDates { upload_at_ms: Some(when), item_created_at_ms: 1 });
        store.tables().sb_book_item.insert(book_key(subject, item), serde_json::to_value(row).unwrap());
    }

    #[test]
    fn wp0361_book_cursor_unique() {
        let store = FakeStore::default();
        // 1,050 rows at one instant, 30 older and 20 newer; rows hidden or out of the book; another book
        for i in 0..1_050 {
            put(&store, &s(1), &format!("same{i:04}"), 1_000, true, false);
        }
        for i in 0..30 {
            put(&store, &s(1), &format!("old{i:02}"), 500 + i, true, false);
        }
        for i in 0..20 {
            put(&store, &s(1), &format!("new{i:02}"), 2_000, true, false);
        }
        put(&store, &s(1), "hidden", 3_000, true, true);
        put(&store, &s(1), "left", 3_000, false, false);
        put(&store, &s(2), "other", 3_000, true, false);
        let mut seen: Vec<(String, i64)> = Vec::new();
        let mut cursor = None;
        loop {
            let page = book_page(&store, &s(1), false, cursor.clone(), 48).unwrap();
            assert!(page.len() <= 48);
            if page.is_empty() {
                break;
            }
            let last = page.last().unwrap().clone();
            cursor = Some((last.1, last.0));
            seen.extend(page);
        }
        assert_eq!(seen.len(), 1_100, "no gap");
        assert_eq!(seen.iter().map(|(id, _)| id).collect::<BTreeSet<_>>().len(), 1_100, "no repeat");
        // newest first, ties by item id descending
        assert!(seen.windows(2).all(|w| (w[0].1, &w[0].0) > (w[1].1, &w[1].0)));
        assert_eq!(seen[0].0, "new19");
        assert_eq!(seen.last().unwrap().0, "old00");
        assert!(!seen.iter().any(|(id, _)| id == "hidden" || id == "left" || id == "other"));
        // the Hidden view walks every row in the book, hidden ones too
        let hidden = book_page(&store, &s(1), true, None, 5).unwrap();
        assert_eq!(hidden[0].0, "hidden");
        // the book as a point-read filter
        let ids: Vec<String> = ["same0001", "hidden", "left", "nope"].iter().map(|s| s.to_string()).collect();
        assert_eq!(in_books(&store, &s(1), &ids).unwrap(), HashSet::from(["same0001".to_owned()]));
        assert_eq!(book_flags(&store, &s(1), &ids).unwrap().len(), 3);
        // every statement reads the book index with a LIMIT
        for (name, sql) in plan_statements() {
            assert!(!sql.is_empty(), "{name}");
        }
        assert!(book_when_sql(false).contains("WHERE subject_id = $s AND in_book = true AND hidden_in_book = false ORDER BY book_when_ms DESC, item_id DESC LIMIT 400"));
    }
}

mod retire {
    #[allow(unused_imports)]
    use crate::prelude::*;

    const A: &str = "https://www.youtube.com/@summer_slice/videos";
    const B: &str = "https://www.youtube.com/@%EC%9D%80%EC%B0%A1-summer/videos";

    fn setup() -> (FakeStore, FakeHost) {
        let store = FakeStore::default();
        let host = FakeHost::new(&store);
        host.subscribe("youtube", "a0000000-0000-4000-8000-00000000000a", A, "summer slice");
        host.subscribe("youtube", "b0000000-0000-4000-8000-00000000000b", B, "eunseo");
        for i in 0..4 {
            store.lib(&format!("a{i}"), 1_000 + i);
            store.member("a0000000-0000-4000-8000-00000000000a", true, "youtube", &format!("va{i}"), Some(&format!("a{i}")), None);
            store.lib(&format!("b{i}"), 2_000 + i);
            store.member("b0000000-0000-4000-8000-00000000000b", true, "youtube", &format!("vb{i}"), Some(&format!("b{i}")), None);
        }
        store.lib("x", 3_000);
        make_subject(&host, &s(1), SubjectKind::Person, &[("Summer", true)]);
        make_subject(&host, &s(2), SubjectKind::Person, &[("Eunseo", true), ("summer", false)]);
        make_subject(&host, &s(3), SubjectKind::Group, &[("ODD YOUTH", true)]);
        let cancel = CancelFlag::default();
        link_sources(&store, &host, &s(1), &[(profile_link("youtube", A, None), "a".into())], &cancel).unwrap();
        link_sources(&store, &host, &s(2), &[(profile_link("youtube", B, None), "b".into())], &cancel).unwrap();
        set_member(&host, &s(3), &s(2), true);
        run_sync(&store, &host, &[s(1), s(2), s(3)], &no_progress(), &cancel).unwrap();
        // s(2): x added by hand, b0 hidden from her book
        let port: &dyn StorePort = &store;
        save_now(&host, &mut |ctx| {
            let subject = subject_row(port, &s(2))?.unwrap();
            let rows = book_rows(port, &s(2), &["x".to_owned(), "b0".to_owned()])?;
            let ids = host.identities(&["x".to_owned(), "b0".to_owned()])?;
            plan_book(
                &[
                    (ids[0].clone(), None, Some(BookBasis::new([], [], true)), None, BookDates { upload_at_ms: None, item_created_at_ms: 3_000 }),
                    (ids[1].clone(), rows[1].clone(), None, Some(true), rows[1].as_ref().unwrap().dates()),
                ],
                &subject,
                ctx,
            )
        });
        (store, host)
    }

    fn state(store: &FakeStore, id: &str) -> String {
        subject_row(store, id).unwrap().unwrap().state_text()
    }

    #[test]
    fn wp0361_retire_delete_and_merge_changes() {
        let (store, host) = setup();
        let cancel = CancelFlag::default();
        let (a, b) = (source_key(&profile_link("youtube", A, None).link), source_key(&profile_link("youtube", B, None).link));
        // delete: marked deleted, rows kept, out of the lists; Undo brings it back
        let book_before = rows_of(&store, &s(1));
        let (report, changes) = run_retire(&store, &host, &s(1), None, &no_progress(), &cancel).unwrap();
        assert_eq!(report.action, "delete");
        assert_eq!(changes, vec![Change { tag_id: s(1), item_id: String::new(), field: "subject_state".into(), before: json!("active"), after: json!("deleted") }]);
        assert_eq!(state(&store, &s(1)), "deleted");
        assert_eq!(rows_of(&store, &s(1)), book_before, "a delete keeps the book");
        assert!(!list_subjects(&store, false, true).unwrap().iter().any(|e| e.subject_id == s(1)));
        assert!(list_subjects(&store, true, false).unwrap().iter().any(|e| e.subject_id == s(1)));
        assert_eq!(run_undo(&store, &host, &changes, &no_progress(), &cancel).unwrap(), UndoTally { changed: 1, changed_since: 0, not_found: 0 });
        assert_eq!(state(&store, &s(1)), "active");

        // refused before any write: across kinds, into itself, over the name limit
        let saves = host.saves_count();
        assert_eq!(run_retire(&store, &host, &s(2), Some(&s(3)), &no_progress(), &cancel).unwrap_err().code, ErrorCode::InvalidInput);
        assert_eq!(run_retire(&store, &host, &s(2), Some(&s(2)), &no_progress(), &cancel).unwrap_err().code, ErrorCode::InvalidInput);
        make_subject(&host, &s(4), SubjectKind::Person, &(0..31).map(|i| (Box::leak(format!("n{i}").into_boxed_str()) as &str, true)).collect::<Vec<_>>());
        let saves_after_make = host.saves_count();
        assert_eq!(run_retire(&store, &host, &s(2), Some(&s(4)), &no_progress(), &cancel).unwrap_err().code, ErrorCode::TooLarge);
        assert_eq!(host.saves_count(), saves_after_make);
        assert!(saves_after_make == saves + 1);

        // merge s(2) into s(1)
        let (report, changes) = run_retire(&store, &host, &s(2), Some(&s(1)), &no_progress(), &cancel).unwrap();
        assert_eq!((report.action.as_str(), report.names_added, report.links_moved, report.members_moved, report.book_rows_moved), ("merge", 1, 1, 1, 2));
        assert_eq!(report.undo, "available");
        let target = subject_row(&store, &s(1)).unwrap().unwrap();
        assert_eq!(target.names_value(), json!([{"name": "Summer", "match": true}, {"name": "Eunseo", "match": true}]), "duplicates by fold dropped");
        assert_eq!(state(&store, &s(2)), format!("merged:{}", s(1)));
        assert!(link_row(&store, &s(1), &b).unwrap().unwrap().linked);
        assert!(!link_row(&store, &s(2), &b).unwrap().unwrap().linked);
        assert!(member_row(&store, &s(3), &s(1)).unwrap().unwrap().linked);
        assert!(!member_row(&store, &s(3), &s(2)).unwrap().unwrap().linked);
        let book = in_book(&store, &s(1));
        assert!(["a0", "a3", "b1", "b3", "x"].iter().all(|i| book.contains(*i)), "the target synced: {book:?}");
        let b0 = rows_of(&store, &s(1)).into_iter().find(|r| r["item_id"] == "b0").unwrap();
        assert_eq!((b0["hidden_in_book"].clone(), b0["basis"]["sources"].clone()), (json!(true), json!([b])));
        let fields: BTreeSet<&str> = changes.iter().map(|c| c.field.as_str()).collect();
        assert_eq!(fields, BTreeSet::from(["subject_names", "source_linked", "member_linked", "book_basis", "book_hidden", "subject_state"]));
        assert!(changes.iter().any(|c| c.field == "member_linked" && c.tag_id == s(3) && c.item_id == s(1) && c.after == json!(true)));
        assert!(changes.iter().any(|c| c.field == "source_linked" && c.tag_id == s(2) && c.item_id == b && c.after == json!(false)));
        // undo groups: state first, then names, links, members, then books per subject
        let groups = undo_groups(&changes);
        assert_eq!(groups[0][0].field, "subject_state");
        assert_eq!(groups[1][0].field, "subject_names");
        assert!(groups.iter().all(|g| g.iter().all(|c| rank_of(&c.field) == rank_of(&g[0].field))));
        // undo of the merge brings both subjects back
        let tally = run_undo(&store, &host, &changes, &no_progress(), &cancel).unwrap();
        assert_eq!(tally.changed_since, 0);
        assert_eq!(state(&store, &s(2)), "active");
        assert_eq!(subject_row(&store, &s(1)).unwrap().unwrap().names_value(), json!([{"name": "Summer", "match": true}]));
        assert!(!link_row(&store, &s(1), &b).unwrap().unwrap().linked);
        assert!(link_row(&store, &s(2), &b).unwrap().unwrap().linked);
        assert!(link_row(&store, &s(1), &a).unwrap().unwrap().linked);
        assert!(member_row(&store, &s(3), &s(2)).unwrap().unwrap().linked && !member_row(&store, &s(3), &s(1)).unwrap().unwrap().linked);
        assert_eq!(in_book(&store, &s(1)), ["a0", "a1", "a2", "a3"].iter().map(|s| s.to_string()).collect());
        assert!(in_book(&store, &s(2)).contains("x"));
        // a second undo finds nothing that still holds the run's values
        let again = run_undo(&store, &host, &changes, &no_progress(), &cancel).unwrap();
        assert_eq!(again.changed, 0);
        assert!(again.changed_since > 0);
    }

    fn rank_of(field: &str) -> u8 {
        match field {
            "subject_state" => 0,
            "subject_names" => 1,
            "source_linked" => 2,
            "member_linked" => 3,
            _ => 4,
        }
    }
}

mod restore {
    #[allow(unused_imports)]
    use crate::prelude::*;

    fn n(map: &BTreeMap<String, u64>, kind: &str) -> u64 {
        map.get(kind).copied().unwrap_or(0)
    }

    fn fields(id: &str, kind: &str, names: &[&str], state: Option<&str>) -> RestoreSubjectFields {
        RestoreSubjectFields {
            subject_id: id.into(),
            subject_kind: Some(kind.into()),
            names: Some(json!(names.iter().map(|n| json!({"name": n, "match": true})).collect::<Vec<_>>())),
            info: Some(json!({"kind": kind, "begin_date": null})),
            state: state.map(str::to_owned),
        }
    }

    fn planned(outcome: PlanOutcome) -> voxvulgi_annotations::WritePlan {
        match outcome {
            PlanOutcome::Planned(plan) => plan,
            other => panic!("expected a plan, got {other:?}"),
        }
    }

    #[test]
    fn wp0361_restore_fill_rule_and_mapping() {
        let store = FakeStore::default();
        let host = FakeHost::new(&store);
        // this profile: s(1) Summer (same id as the copy), s(5) Aria (another id), two Bo, a deleted Kai
        make_subject(&host, &s(1), SubjectKind::Person, &[("Summer", true)]);
        make_subject(&host, &s(5), SubjectKind::Person, &[("ARIA", true)]);
        make_subject(&host, &s(10), SubjectKind::Person, &[("Bo", true)]);
        make_subject(&host, &s(11), SubjectKind::Person, &[("bo", true)]);
        let defs = vec![
            fields(&s(1), "person", &["Summer", "\u{C368}\u{BA38}"], Some("active")),   // by id
            fields(&s(6), "person", &["Aria"], Some("active")),                      // by name (kind and fold)
            fields(&s(7), "person", &["Bo"], Some("active")),                        // two candidates: ambiguous, made
            fields(&s(8), "group", &["Aria"], Some("active")),                       // another kind: made
            fields(&s(9), "person", &["Old"], Some(&format!("merged:{}", s(6)))),    // merged into a source subject mapped by name
        ];
        let mapping = map_subjects(&store, &defs).unwrap();
        assert_eq!(mapping.target(&s(1)), Some(s(1).as_str()));
        assert_eq!(mapping.target(&s(6)), Some(s(5).as_str()));
        assert_eq!(mapping.target(&s(7)), Some(s(7).as_str()));
        assert_eq!(mapping.by[&s(7)], MappedBy::Ambiguous);
        assert_eq!(mapping.by[&s(8)], MappedBy::Created);
        assert_eq!(mapping.counts(), BTreeMap::from([("id".into(), 1), ("name".into(), 1), ("created".into(), 3), ("ambiguous".into(), 1)]));
        assert_eq!(mapping.map_state(&format!("merged:{}", s(6))), format!("merged:{}", s(5)));
        assert!(mapping.is_new(&s(7)) && !mapping.is_new(&s(6)));

        // subjects: mapped rows keep their values (counted), new ones are made with the source id
        let items: Vec<(Option<SubjectRow>, RestoreSubjectFields)> = defs
            .iter()
            .map(|d| {
                let mut d = d.clone();
                d.state = d.state.map(|st| mapping.map_state(&st));
                (subject_row(&store, mapping.target(&d.subject_id).unwrap()).unwrap(), d)
            })
            .collect();
        let (outcome, tally) = plan_restore_subjects(&items, &ctx(OP)).unwrap();
        let plan = planned(outcome);
        assert_eq!(n(&tally.written, "subject.names"), 3);
        assert_eq!((n(&tally.already, "subject.info"), n(&tally.already, "subject.state")), (2, 2));
        assert_eq!(n(&tally.kept, "subject.names"), 2, "Summer keeps her one name; Aria keeps ARIA");
        assert_eq!(plan.entries.len(), 9);
        let keys: Vec<&str> = plan.params["rows"].as_array().unwrap().iter().map(|r| r["key"].as_str().unwrap()).collect();
        assert_eq!(keys, [s(7), s(8), s(9)]);
        assert_eq!(plan.params["rows"][2]["fields"]["sb_state"], "merged");
        assert_eq!(plan.params["rows"][2]["fields"]["merged_into"], json!(s(5)));
        host.store.commit(plan.commit_sql, plan.params.clone()).unwrap();
        assert_eq!(subject_rows(&store, &[s(7), s(8)]).unwrap().len(), 2);
        // a second restore: every subject maps by id and nothing is written
        let again = map_subjects(&store, &defs).unwrap();
        assert_eq!(again.counts()["id"], 4);
        let items: Vec<_> = defs.iter().filter(|d| d.subject_id != s(6)).map(|d| (subject_row(&store, &d.subject_id).unwrap(), d.clone())).collect();
        assert!(matches!(plan_restore_subjects(&items, &ctx(OP)).unwrap().0, PlanOutcome::NothingToDo(_)));

        // sources: by key; an existing one is counted
        let src = source_row("youtube", "youtube:@odd_youth/shorts", 1);
        let other = source_row("youtube", "youtube:@odd_youth/videos", 1);
        let def = |row: &SourceRow| RestoreSourceFields { source_key: row.source_key.clone(), service: row.service.clone(), profile_link: row.profile_link.clone(), def: row.def_value() };
        let (outcome, tally) = plan_restore_sources(&[(Some(src.clone()), def(&src)), (None, def(&other))], &ctx(OP)).unwrap();
        assert_eq!((n(&tally.written, "source.def"), n(&tally.already, "source.def")), (1, 1));
        assert_eq!(planned(outcome).entries[0].key["profile_link"], json!("youtube:@odd_youth/videos"));
        let mut broken = def(&other);
        broken.profile_link = "youtube:@else".into();
        assert!(plan_restore_sources(&[(None, broken)], &ctx(OP)).is_err(), "the key must match the link");

        // members and links: written only where no row exists and the copy says linked
        let member = MemberRow { group_id: s(8), person_id: s(1), linked: false, rev: 2, field_save: Default::default(), last_op_id: None, last_op_hash: None };
        let (outcome, tally) = plan_restore_members(&[(Some(member), s(8), s(1), true), (None, s(8), s(5), true), (None, s(8), s(7), false)], &ctx(OP)).unwrap();
        assert_eq!((n(&tally.written, "subject.member"), n(&tally.kept, "subject.member"), n(&tally.already, "subject.member")), (1, 1, 1));
        assert_eq!(planned(outcome).params["rows"][0]["key"], json!(format!("{}.{}", s(8), s(5))));
        let (outcome, tally) = plan_restore_links(&[(None, s(5), src.clone(), true, None), (None, s(7), src.clone(), false, None)], &ctx(OP)).unwrap();
        assert_eq!((n(&tally.written, "source.link"), n(&tally.already, "source.link")), (1, 1));
        let link_plan = planned(outcome);
        assert_eq!(link_plan.entries[0].key["subject_id"], json!(s(5)));
        assert_eq!(link_plan.commit_sql, SOURCE_LINK_COMMIT_SQL);

        // books: a row of this profile counts; missing rows are written dated by download
        let basis = BookBasis::new([src.source_key.clone()], [], false);
        let existing = book_row(&s(5), "i1", BookBasis::new([], [], true), false, BookDates { upload_at_ms: None, item_created_at_ms: 5 });
        let (outcome, tally) = plan_restore_books(
            &[
                (identity("i1"), Some(existing), s(5), Some(basis.clone()), Some(false)),
                (identity("i2"), None, s(5), Some(basis.clone()), Some(true)),
                (identity("i3"), None, s(5), Some(BookBasis::default()), None),
            ],
            &ctx(OP),
        )
        .unwrap();
        assert_eq!((n(&tally.written, "book.member"), n(&tally.written, "book.hidden")), (1, 1));
        assert_eq!((n(&tally.kept, "book.member"), n(&tally.already, "book.hidden"), n(&tally.already, "book.member")), (1, 1, 1));
        let books = planned(outcome);
        let row = &books.params["rows"][0]["fields"];
        assert_eq!((row["when_basis"].clone(), row["book_when_ms"].clone(), row["in_book"].clone(), row["hidden_in_book"].clone()), (json!("download"), json!(1_700_000_000_000i64), json!(true), json!(true)));
        assert_eq!(books.entries.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), ["book.member", "book.hidden"]);
        assert_eq!(books.entries[0].key["subject_id"], json!(s(5)));

        // subject notes
        let note = NoteRow { text: "kept".into(), rev: 1, last_op_id: None, last_op_hash: None, updated_at_ms: 1 };
        let (outcome, tally) = plan_restore_subject_notes(&[(s(5), Some(note), "copy".into()), (s(7), None, "her note".into())], &ctx(OP)).unwrap();
        assert_eq!((n(&tally.written, "note.text"), n(&tally.kept, "note.text")), (1, 1));
        let notes = planned(outcome);
        assert_eq!(notes.params["rows"][0]["key"], json!(format!("subject.{}", s(7))));
        assert_eq!(serde_json::Value::Object(notes.entries[0].key.clone()), json!({"target_kind": "subject", "subject_id": s(7)}));
        assert_eq!(notes.commit_sql, NOTE_COMMIT_SQL);
        // chunk limits
        let many: Vec<_> = (0..201).map(|i| (format!("{:08x}-0000-4000-8000-000000000000", i), None, "x".to_owned())).collect();
        assert_eq!(plan_restore_subject_notes(&many, &ctx(OP)).unwrap_err().code, ErrorCode::TooLarge);
    }

    /// D2 (decision D-2026-12-04-wp0361-mt06-remediation): every folded book fact is counted once,
    /// a hide false as well as a hide true, so per kind written + already + kept equals the facts.
    #[test]
    fn wp0361_restore_book_hidden_tally_counts_every_fact() {
        let key = "0123456789abcdef0123456789abcdef".to_owned();
        let in_book = BookBasis::new([key.clone()], [], false);
        let dates = BookDates { upload_at_ms: None, item_created_at_ms: 5 };
        let existing = |item: &str| book_row(&s(5), item, in_book.clone(), false, dates);
        let items = vec![
            (identity("i1"), None, s(5), Some(in_book.clone()), Some(false)),              // new, not hidden: member written, hide already
            (identity("i2"), None, s(5), Some(in_book.clone()), Some(true)),               // new, hidden: both written
            (identity("i3"), None, s(5), Some(BookBasis::default()), Some(false)),         // not in the book, not hidden: both already
            (identity("i4"), Some(existing("i4")), s(5), Some(in_book.clone()), Some(false)), // equal row: both already
            (identity("i5"), Some(existing("i5")), s(5), Some(BookBasis::new([], [], true)), Some(true)), // other row: both kept
            (identity("i6"), None, s(5), None, Some(true)),                                // a hide without a basis fact
            (identity("i7"), None, s(5), Some(in_book.clone()), None),                     // a basis without a hide fact
        ];
        let (outcome, tally) = plan_restore_books(&items, &ctx(OP)).unwrap();
        let n = |map: &BTreeMap<String, u64>, kind: &str| map.get(kind).copied().unwrap_or(0);
        let column = |kind: &str| (n(&tally.written, kind), n(&tally.already, kind), n(&tally.kept, kind));
        assert_eq!(column("book.hidden"), (2, 3, 1), "i2 and i6 written; i1, i3 and i4 already; i5 kept");
        assert_eq!(column("book.member"), (3, 2, 1), "i1, i2 and i7 written; i3 and i4 already; i5 kept");
        let facts = |pick: &dyn Fn(&(ItemIdentity, Option<BookRow>, String, Option<BookBasis>, Option<bool>)) -> bool| items.iter().filter(|i| pick(i)).count() as u64;
        let (w, a, k) = column("book.hidden");
        assert_eq!(w + a + k, facts(&|i| i.4.is_some()), "every hide fact counted, false ones too");
        let (w, a, k) = column("book.member");
        assert_eq!(w + a + k, facts(&|i| i.3.is_some()));
        // the data is unchanged by the tally fix: rows for i1, i2, i6, i7; book.hidden lines only for true
        let plan = match outcome {
            PlanOutcome::Planned(plan) => plan,
            other => panic!("expected a plan, got {other:?}"),
        };
        let keys: Vec<String> = plan.params["rows"].as_array().unwrap().iter().map(|r| r["key"].as_str().unwrap().to_owned()).collect();
        assert_eq!(keys, ["i1", "i2", "i6", "i7"].map(|i| format!("{}.{i}", s(5))));
        let hidden_lines: Vec<&str> = plan.entries.iter().filter(|e| e.kind == EntryKind::BookHidden).map(|e| e.key["item_id"].as_str().unwrap()).collect();
        assert_eq!(hidden_lines, ["i2", "i6"]);
        assert!(plan.entries.iter().filter(|e| e.kind == EntryKind::BookHidden).all(|e| e.after == json!(true)));
        let i1 = &plan.params["rows"][0]["fields"];
        assert_eq!((i1["hidden_in_book"].clone(), i1["in_book"].clone()), (json!(false), json!(true)));
        assert!(i1["field_save"].get("book_hidden").is_none(), "no book.hidden line for a hide false");
    }
}

mod read_back {
    #[allow(unused_imports)]
    use crate::prelude::*;

    /// A20 (the WP-0364 D1 lesson): every journaled field of every new kind is read back by
    /// `read_repair_rows` with exactly the journal line's `after`, its save id and the row's rev.
    #[test]
    fn wp0361_read_repair_rows_equal_journal_after() {
        let store = FakeStore::default();
        let host = FakeHost::new(&store);
        let port: &dyn StorePort = &store;
        let mut lines: Vec<voxvulgi_kernel::EntryDraft> = Vec::new();
        let mut keep = |outcome: PlanOutcome| -> PlanOutcome {
            if let PlanOutcome::Planned(plan) = &outcome {
                lines.extend(plan.entries.iter().cloned());
            }
            outcome
        };
        for (id, kind, name) in [(s(1), SubjectKind::Group, "ODD YOUTH"), (s(2), SubjectKind::Person, "Summer")] {
            save_now(&host, &mut |ctx| Ok(keep(plan_subject_define(&id, None, &[(name.into(), true)], kind, Some("2004-02-29"), 0, None, false, ctx)?)));
        }
        save_now(&host, &mut |ctx| Ok(keep(plan_subject_state(&subject_row(port, &s(2))?.unwrap(), &format!("merged:{}", s(1)), ctx)?)));
        save_now(&host, &mut |ctx| Ok(keep(plan_subject_state(&subject_row(port, &s(2))?.unwrap(), "active", ctx)?)));
        save_now(&host, &mut |ctx| Ok(keep(plan_member(&subject_row(port, &s(1))?.unwrap(), &subject_row(port, &s(2))?.unwrap(), None, true, ctx)?)));
        let link = profile_link("instagram", "https://instagram.com/odd.youth", Some("4242"));
        save_now(&host, &mut |ctx| Ok(keep(plan_source_def(None, &link, "ODD YOUTH", ctx)?)));
        let source = sources(port, &[source_key(&link.link)]).unwrap().remove(0);
        save_now(&host, &mut |ctx| Ok(keep(plan_source_link(&subject_row(port, &s(1))?.unwrap(), &source, None, true, ctx)?)));
        store.lib("i1", 1_000);
        let identity = host.identities(&["i1".to_owned()]).unwrap().remove(0);
        let dates = BookDates { upload_at_ms: Some(500), item_created_at_ms: 1_000 };
        save_now(&host, &mut |ctx| Ok(keep(plan_book(&[(identity.clone(), None, Some(BookBasis::new([source.source_key.clone()], [], true)), Some(true), dates)], &subject_row(port, &s(2))?.unwrap(), ctx)?)));
        save_now(&host, &mut |ctx| Ok(keep(voxvulgi_annotations::plan_note_set(voxvulgi_annotations::NoteTarget::Subject(s(2)), "her note", 0, None, ctx)?)));
        assert_eq!(
            lines.iter().map(|l| l.kind.as_str()).collect::<BTreeSet<_>>(),
            BTreeSet::from(["subject.names", "subject.info", "subject.state", "subject.member", "source.def", "source.link", "book.member", "book.hidden", "note.text"])
        );
        // the last line per (kind, subject, field), as the repair compares
        let mut last: BTreeMap<(EntryKind, String, String), &voxvulgi_kernel::EntryDraft> = BTreeMap::new();
        for line in &lines {
            let subject = voxvulgi_kernel::subject_of(line.kind, &line.key).expect("every line has a subject");
            last.insert((line.kind, subject, line.field.clone()), line);
        }
        let keys: Vec<(EntryKind, String)> = last.keys().map(|(k, s, _)| (*k, s.clone())).collect();
        let rows = read_repair_rows(port, &keys).unwrap();
        for (key, line) in &last {
            let (save, value, _rev) = rows.get(key).unwrap_or_else(|| panic!("{key:?} not read back"));
            assert_eq!(value, &line.after, "{key:?}");
            assert_eq!(save.as_deref(), Some(line.save_id.as_str()), "{key:?}");
        }
    }
}
