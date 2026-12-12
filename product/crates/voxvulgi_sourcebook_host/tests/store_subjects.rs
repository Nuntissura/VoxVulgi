//! WP-0361 subjects on the pinned server (A06, A07, A30, notes on subjects) and the host's by-id
//! library reads over uuid-keyed library rows, as the migrated live store keys them (spike 8,
//! D-2026-12-04-wp0361-mt03-budget-uuid).

mod archiver_fixture;
mod store_harness;

use archiver_fixture::*;
use serde_json::{json, Value};
use store_harness::{run_to_end, Rig};
use voxvulgi_sourcebook_host::{ErrorCode, Host, ProfileKind};

#[test]
fn wp0361_proof_counts() {
    let _serial = serial();
    // Without actions only reads are listed (30 with WP-0362); an installed profile with actions lists 64.
    let reads = Host::descriptors_for(ProfileKind::Headless, false);
    assert_eq!(reads.len(), 35);
    assert_eq!(Host::descriptors_for(ProfileKind::Installed, true).len(), 71);
    assert_eq!(Host::descriptors_for(ProfileKind::Headless, true).len(), 72, "plus the proof command");
}

fn define(host: &Host, input: Value) -> Result<Value, voxvulgi_sourcebook_host::SbError> {
    cmd(host, "sourcebook.subject.define", input, Some(&new_op()))
}

fn names(list: &[&str]) -> Value {
    json!(list.iter().map(|n| json!({"name": n, "match": true})).collect::<Vec<_>>())
}

#[test]
fn wp0361_subject_define_lines_similar_and_limits() {
    let _serial = serial();
    let rig = Rig::memory("subject_define");
    let (host, _) = rig.host();
    let seq = last_seq(&host);
    let made = define(&host, json!({"subject_id": null, "kind": "person", "names": names(&["Summer", "\u{c368}\u{be38}"]), "begin_date": "2004-02-29", "expected_rev": 0})).unwrap();
    assert_eq!((made["created"].clone(), made["rev"].clone()), (json!(true), json!(1)), "{made}");
    assert_eq!(kinds_after(&host, seq), ["subject.names", "subject.info", "subject.state"]);
    let summer = made["subject_id"].as_str().unwrap().to_owned();
    let stored = rig.sql("SELECT VALUE [begin_date, type::is_string(begin_date), type::is_datetime(begin_date)] FROM sb_subject;", json!({}));
    println!("WP0361 PROBE begin_date stored as {stored:?}");
    let verify = cmd(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "a full begin date reads back as written: {verify}");
    // The same display name of the same kind answers `similar` and writes nothing.
    let seq = last_seq(&host);
    let similar = define(&host, json!({"subject_id": null, "kind": "person", "names": names(&["SUMMER"]), "begin_date": null, "expected_rev": 0})).unwrap();
    assert_eq!(similar["similar"][0]["subject_id"], summer.as_str(), "{similar}");
    assert_eq!(last_seq(&host), seq);
    let second = define(&host, json!({"subject_id": null, "kind": "person", "names": names(&["Summer"]), "begin_date": null, "expected_rev": 0, "confirm_duplicate": true})).unwrap();
    assert!(second["created"] == true && second["subject_id"] != summer.as_str());
    // A brand of the same name is not similar.
    assert_eq!(define(&host, json!({"subject_id": null, "kind": "brand", "names": names(&["Summer"]), "begin_date": null, "expected_rev": 0})).unwrap()["created"], true);
    // Names, then info: one line each; a stale rev is REV_CONFLICT.
    let seq = last_seq(&host);
    let renamed = define(&host, json!({"subject_id": summer, "kind": "person", "names": names(&["Summer", "\u{c368}\u{be38}", "Kim Summer"]), "begin_date": "2004-02-29", "expected_rev": 1})).unwrap();
    assert_eq!(renamed["rev"], 2);
    let dated = define(&host, json!({"subject_id": summer, "kind": "person", "names": names(&["Summer", "\u{c368}\u{be38}", "Kim Summer"]), "begin_date": "2004", "expected_rev": 2})).unwrap();
    assert_eq!(dated["rev"], 3);
    assert_eq!(kinds_after(&host, seq), ["subject.names", "subject.info"]);
    let stale = define(&host, json!({"subject_id": summer, "kind": "person", "names": names(&["Summer"]), "begin_date": null, "expected_rev": 1})).unwrap_err();
    assert_eq!(stale.code, ErrorCode::RevConflict);
    // Limits: 33 names, a 65-character name, a bad begin date.
    let many: Vec<String> = (0..33).map(|i| format!("name {i}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    assert!(define(&host, json!({"subject_id": null, "kind": "other", "names": names(&many), "begin_date": null, "expected_rev": 0})).is_err());
    assert!(define(&host, json!({"subject_id": null, "kind": "other", "names": names(&[&"x".repeat(65)]), "begin_date": null, "expected_rev": 0})).is_err());
    assert!(define(&host, json!({"subject_id": null, "kind": "other", "names": names(&["Show"]), "begin_date": "2003-02-29", "expected_rev": 0})).is_err());
    assert!(define(&host, json!({"subject_id": null, "kind": "planet", "names": names(&["Show"]), "begin_date": null, "expected_rev": 0})).is_err());
    // The list: active subjects by name fold, filtered by query.
    let list = cmd(&host, "sourcebook.subjects.list", json!({"query": "kim"}), None).unwrap();
    assert_eq!(list["subjects"].as_array().unwrap().len(), 1, "{list}");
}

#[test]
fn wp0361_members_rules_and_subject_notes() {
    let _serial = serial();
    let rig = Rig::memory("subject_members");
    let (host, _) = rig.host();
    let group = subject(&host, "group", &[("ODD YOUTH", true)]);
    let brand = subject(&host, "brand", &[("Label", true)]);
    let summer = subject(&host, "person", &[("Summer", true)]);
    let set = |g: &str, p: &str, linked: bool| cmd(&host, "sourcebook.member.set", json!({"group_id": g, "person_id": p, "linked": linked}), Some(&new_op()));
    let seq = last_seq(&host);
    let linked = set(&group, &summer, true).unwrap();
    assert_eq!(linked["changed"], true, "{linked}");
    wait_run(&host, &linked["sync_run_id"]);
    assert_eq!(kinds_after(&host, seq), ["subject.member"]);
    let got = cmd(&host, "sourcebook.subject.get", json!({"subject_id": group}), None).unwrap();
    assert_eq!(got["members"][0]["subject_id"], summer.as_str(), "{got}");
    // Only a person into a group: group into group, a person into a brand, into herself are refused.
    assert!(set(&group, &group, true).is_err());
    assert!(set(&brand, &summer, true).is_err());
    assert!(set(&summer, &summer, true).is_err());
    let other = subject(&host, "group", &[("Other group", true)]);
    assert!(set(&group, &other, true).is_err());
    // A person in a group keeps her kind.
    let row = cmd(&host, "sourcebook.subject.get", json!({"subject_id": summer}), None).unwrap();
    let rev = row["subject"]["rev"].as_u64().unwrap();
    let refused = define(&host, json!({"subject_id": summer, "kind": "brand", "names": names(&["Summer"]), "begin_date": null, "expected_rev": rev}));
    assert_eq!(refused.unwrap_err().code, ErrorCode::InvalidInput);
    // Detach keeps the row.
    wait_run(&host, &set(&group, &summer, false).unwrap()["sync_run_id"]);
    let rows = rig.sql("SELECT VALUE linked FROM sb_member;", json!({}));
    assert_eq!(rows[0], json!([false]));
    // 50 members, the 51st refused.
    for i in 0..50 {
        let person = subject(&host, "person", &[(&format!("member {i}"), true)]);
        wait_run(&host, &set(&other, &person, true).unwrap()["sync_run_id"]);
    }
    assert_eq!(set(&other, &summer, true).unwrap_err().code, ErrorCode::TooLarge);
    // Notes on subjects: exactly one of item_id and subject_id.
    let note = cmd(&host, "sourcebook.note.set", json!({"subject_id": summer, "text": "debut 2025", "expected_rev": 0}), Some(&new_op())).unwrap();
    assert_eq!((note["subject_id"].clone(), note["rev"].clone()), (json!(summer), json!(1)), "{note}");
    let got = cmd(&host, "sourcebook.subject.get", json!({"subject_id": summer}), None).unwrap();
    assert_eq!(got["note"]["text"], "debut 2025");
    assert!(cmd(&host, "sourcebook.note.set", json!({"subject_id": summer, "item_id": "x", "text": "", "expected_rev": 1}), Some(&new_op())).is_err());
    let verify = cmd(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "{verify}");
}

/// The host's by-id reads find uuid-keyed library rows (and uuid-typed identity copies) as well as
/// text-keyed ones: item.get, notes, hide, gallery.rows, a book sync, and picture hashing.
#[test]
fn wp0361_uuid_keyed_library_rows() {
    let _serial = serial();
    let rig = Rig::memory("uuid_keys");
    let (host, _) = rig.host();
    let media = rig.paths.base_dir.join("media");
    std::fs::create_dir_all(&media).unwrap();
    let mut list = member_list("uk", 6, |i| format!("uuid clip {i}"), |_| None, &[]);
    for (i, m) in list.iter_mut().enumerate() {
        m.library_item = Some(uuid::Uuid::new_v4().to_string());
        std::fs::write(media.join(format!("{i}.jpg")), format!("picture {i}")).unwrap();
    }
    // Items 0 to 4 keyed by uuid values (the migrated store), item 5 by the text form of a uuid.
    list[5].text_key = true;
    let ids = downloaded(&list);
    library(rig.port(), &ids[..5], T0);
    library_text_keys(rig.port(), &ids[5..], T0 - 10_000);
    for (i, id) in ids.iter().enumerate().take(5) {
        rig.write("UPDATE type::record('library_item', <uuid>$id) SET media_path = $p RETURN NONE;",
            json!({"id": id, "p": media.join(format!("{i}.jpg")).to_string_lossy()}));
    }
    let channel = Sub::new("youtube", "https://www.youtube.com/@uuid_channel/videos", "uuid channel");
    subscription(rig.port(), &channel);
    members(rig.port(), &channel, &list);
    rig.write("UPDATE type::record('library_item', <string>$id) SET media_path = $p RETURN NONE;",
        json!({"id": ids[5], "p": media.join("5.jpg").to_string_lossy()}));
    for id in [&ids[0], &ids[5]] {
        let got = cmd(&host, "sourcebook.item.get", json!({"item_id": id}), None).unwrap();
        assert_eq!(got["item_id"], id.as_str());
    }
    cmd(&host, "sourcebook.note.set", json!({"item_id": ids[0], "text": "uuid note", "expected_rev": 0}), Some(&new_op())).unwrap();
    cmd(&host, "sourcebook.item.hidden.set", json!({"item_ids": [ids[1]], "hidden": true}), Some(&new_op())).unwrap();
    // gallery.rows hydrates through the engine, which reads a uuid-shaped id as a uuid key only.
    let rows = cmd(&host, "sourcebook.gallery.rows", json!({"item_ids": [ids[0], ids[2]]}), None).unwrap();
    assert_eq!((rows["rows"].as_array().unwrap().len(), rows["missing"].clone()), (2, json!([])), "{rows}");
    let person = subject(&host, "person", &[("Uuid", true)]);
    let (service, profile) = source_of(&host, &channel.id);
    link(&host, &person, &[(&service, &profile)], true);
    // The uuid-keyed items enter the book (the archiver's library reads are voxvulgi_subjects'; an
    // item keyed by the text form of a uuid is not asserted here, reported to the lead).
    let mut expected = ids[..5].to_vec();
    expected.sort();
    let in_book = book(rig.port(), &person);
    assert!(expected.iter().all(|id| in_book.contains(id)), "{in_book:?}");
    println!("WP0361 PROBE text-uuid keyed item in the book: {}", in_book.contains(&ids[5]));
    let run = run_to_end(&host, "sourcebook.pictures.hash", json!({"max_files": 100}), Some(&new_op()));
    assert_eq!((run["state"].clone(), run["report"]["hashed"].clone()), (json!("done"), json!(6)), "{run}");
    let verify = cmd(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "{verify}");
}

fn has(value: &Value, fields: &[&str], what: &str) {
    for field in fields {
        assert!(value.get(*field).is_some(), "{what} lacks {field}: {value}");
    }
}

/// Every answer field the frontend reads exists (decision D-2026-12-04-wp0361-mt05-gaps), and a
/// subject page opened where the queue runs starts the throttled book-open sync itself.
#[test]
fn wp0361_answers_carry_the_fields_the_ui_reads() {
    let _serial = serial();
    let rig = Rig::memory("ui_fields");
    let (host, _) = rig.host();
    let list = member_list("ui", 4, |i| format!("Summer clip {i}"), |i| (i == 0).then_some(T0), &[3]);
    library(rig.port(), &downloaded(&list), T0);
    let channel = Sub::new("youtube", "https://www.youtube.com/@ui_channel/videos", "ui channel");
    subscription(rig.port(), &channel);
    members(rig.port(), &channel, &list);
    let group = subject(&host, "group", &[("UI group", true)]);
    let made = cmd(&host, "sourcebook.subject.define", json!({"subject_id": null, "kind": "person", "names": [{"name": "Summer", "match": true}],
        "begin_date": null, "expected_rev": 0}), Some(&new_op())).unwrap();
    has(&made, &["subject_id", "rev", "created"], "subject.define");
    let summer = made["subject_id"].as_str().unwrap().to_owned();
    let similar = cmd(&host, "sourcebook.subject.define", json!({"subject_id": null, "kind": "person", "names": [{"name": "summer", "match": true}],
        "begin_date": null, "expected_rev": 0}), Some(&new_op())).unwrap();
    has(&similar["similar"][0], &["subject_id", "kind", "name", "display", "groups"], "subject.define similar");
    let member = cmd(&host, "sourcebook.member.set", json!({"group_id": group, "person_id": summer, "linked": true}), Some(&new_op())).unwrap();
    has(&member, &["changed", "rev", "sync_run_id"], "member.set");
    wait_run(&host, &member["sync_run_id"]);
    let again = cmd(&host, "sourcebook.member.set", json!({"group_id": group, "person_id": summer, "linked": true}), Some(&new_op())).unwrap();
    has(&again, &["changed", "rev", "sync_run_id"], "member.set unchanged");
    let subs = cmd(&host, "sourcebook.subscriptions.list", json!({"service": "youtube", "query": "ui", "subject_id": null}), None).unwrap();
    has(&subs, &["sources", "total"], "subscriptions.list");
    let entry = &subs["sources"][0];
    has(entry, &["source_key", "service", "profile_link", "label", "subscriptions", "twice", "linked_to"], "subscriptions.list source");
    has(&entry["subscriptions"][0], &["subscription_id", "title", "source_url", "active"], "subscriptions.list subscription");
    let linked = cmd(&host, "sourcebook.source.link", json!({"subject_id": summer, "profile_links": [{"service": entry["service"], "profile_link": entry["profile_link"]}], "linked": true}), Some(&new_op())).unwrap();
    has(&linked, &["changed", "unchanged", "sync_run_id"], "source.link");
    let run = wait_run(&host, &linked["sync_run_id"]);
    has(&run["report"], &["added_to_book", "changed", "members_read"], "book_sync report");
    let list_answer = cmd(&host, "sourcebook.subjects.list", json!({}), None).unwrap();
    for entry in list_answer["subjects"].as_array().unwrap() {
        has(entry, &["subject_id", "kind", "name", "names", "begin_date", "state", "rev", "groups", "members", "sources", "items"], "subjects.list entry");
        has(&entry["names"][0], &["name", "match"], "subjects.list name");
    }
    cmd(&host, "sourcebook.note.set", json!({"subject_id": summer, "text": "n", "expected_rev": 0}), Some(&new_op())).unwrap();
    // Safe Mode or a test without the queue: no book-open sync starts.
    let page = cmd(&host, "sourcebook.subject.get", json!({"subject_id": summer}), None).unwrap();
    has(&page, &["subject", "groups", "members", "note", "sources", "book"], "subject.get");
    has(&page["note"], &["text", "rev"], "subject.get note");
    has(&page["sources"][0], &["source_key", "service", "profile_link", "label", "linked", "found", "subscriptions", "items", "not_downloaded", "synced_at_ms"], "subject.get source");
    has(&page["sources"][0]["subscriptions"][0], &["subscription_id", "title", "active", "last_checked_at_ms"], "subject.get subscription");
    has(&page["book"], &["in_book", "hidden_in_book", "undated", "last_sync_at_ms", "sync_run_id"], "subject.get book");
    assert!(page["book"]["sync_run_id"].is_null(), "no book-open sync where the queue does not run");
    // Where the queue runs, opening the page starts one sync, then waits 10 minutes.
    host.start_upkeep();
    let first = cmd(&host, "sourcebook.subject.get", json!({"subject_id": summer}), None).unwrap();
    assert!(first["book"]["sync_run_id"].is_string(), "{first}");
    wait_run(&host, &first["book"]["sync_run_id"]);
    assert!(cmd(&host, "sourcebook.subject.get", json!({"subject_id": summer}), None).unwrap()["book"]["sync_run_id"].is_null());
    let items = book(rig.port(), &summer);
    let set = cmd(&host, "sourcebook.book.set", json!({"subject_id": summer, "item_ids": [items[0]], "action": "hide"}), Some(&new_op())).unwrap();
    has(&set, &["changed", "unchanged", "still_from_source"], "book.set");
    let same = cmd(&host, "sourcebook.book.set", json!({"subject_id": summer, "item_ids": [items[0]], "action": "hide"}), Some(&new_op())).unwrap();
    has(&same, &["changed", "unchanged", "still_from_source"], "book.set unchanged");
    let item = cmd(&host, "sourcebook.item.get", json!({"item_id": items[1]}), None).unwrap();
    has(&item["books"][0], &["subject_id", "in_book", "basis", "hidden_in_book", "when_ms", "when_basis", "upload_at_ms", "rev"], "item.get book");
    has(&item["books"][0]["basis"], &["sources", "group_sources", "added"], "item.get basis");
    has(&item["sources"][0], &["source_key", "label", "service"], "item.get source");
    let key = entry["source_key"].as_str().unwrap();
    let rows = cmd(&host, "sourcebook.gallery.rows", json!({"item_ids": [items[1]], "subject_id": summer, "source_key": key}), None).unwrap();
    has(&rows["rows"][0], &["sb_who", "sb_who_more", "sb_book"], "gallery.rows");
    has(&rows["rows"][0]["sb_book"], &["when_ms", "when_basis", "upload_at_ms", "hidden_in_book", "basis"], "gallery.rows sb_book");
    for (command, input) in [("sourcebook.book.sync", json!({"subject_id": summer})),
        ("sourcebook.bulk.apply", json!({"action": "book_add", "subject_id": summer, "target": {"item_ids": [items[1]]}}))] {
        let started = cmd(&host, command, input, Some(&new_op())).unwrap();
        has(&started, &["run_id"], command);
        wait_run(&host, &started["run_id"]);
    }
    host.shutdown(std::time::Duration::from_secs(2));
}

/// The limits the planners leave to the host (MT-02 report): 1,000 active subjects, 64 linked
/// sources; the kind change and the 51st member are refused in the members test above.
#[test]
fn wp0361_limits_refused() {
    let _serial = serial();
    let rig = Rig::memory("subject_limits");
    let (host, _) = rig.host();
    // 64 sources in one link (no subscription needed: each is "Not found"), then a 65th refused.
    let person = subject(&host, "person", &[("Linker", true)]);
    let links: Vec<Value> = (0..64).map(|i| json!({"service": "youtube", "profile_link": format!("https://www.youtube.com/@limit_{i:02}/videos")})).collect();
    let linked = cmd(&host, "sourcebook.source.link", json!({"subject_id": person, "profile_links": links, "linked": true}), Some(&new_op())).unwrap();
    assert_eq!(linked["changed"].as_array().unwrap().len(), 64, "{linked}");
    wait_run(&host, &linked["sync_run_id"]);
    let one = json!([{"service": "youtube", "profile_link": "https://www.youtube.com/@limit_64/videos"}]);
    let refused = cmd(&host, "sourcebook.source.link", json!({"subject_id": person, "profile_links": one, "linked": true}), Some(&new_op()));
    assert_eq!(refused.unwrap_err().code, ErrorCode::TooLarge);
    // 1,000 active subjects (999 seeded rows plus the person above), then a create refused.
    let rows: Vec<Value> = (0..999).map(|i| {
        let id = uuid::Uuid::new_v4().to_string();
        json!({"id": id, "subject_id": id, "kind": "other", "names": [{"name": format!("seeded {i}"), "fold": format!("seeded {i}"), "match": true}],
            "name": format!("seeded {i}"), "name_fold": format!("seeded {i}"), "begin_date": null, "sb_state": "active", "merged_into": null,
            "rev": 1, "field_save": {}, "created_at_ms": 1, "updated_at_ms": 1})
    }).collect();
    rig.write("INSERT INTO sb_subject $rows RETURN NONE;", json!({"rows": rows}));
    let made = cmd(&host, "sourcebook.subject.define", json!({"subject_id": null, "kind": "person", "names": [{"name": "One too many", "match": true}],
        "begin_date": null, "expected_rev": 0}), Some(&new_op()));
    assert_eq!(made.unwrap_err().code, ErrorCode::TooLarge);
}

/// D1 (D-2026-12-04-wp0361-mt06-remediation): a deleted or merged-away subject is not listed among
/// a group's members (its link row stays); Undo lists it again. The same holds for subjects.list.
#[test]
fn wp0361_retired_members_not_listed() {
    let _serial = serial();
    let rig = Rig::memory("retired_members");
    let (host, _) = rig.host();
    let group = subject(&host, "group", &[("D1 group", true)]);
    let (gone, merged, target) = (subject(&host, "person", &[("Gone", true)]), subject(&host, "person", &[("Merged", true)]), subject(&host, "person", &[("Target", true)]));
    member(&host, &group, &gone, true);
    member(&host, &group, &merged, true);
    // Each person's book holds three items added by hand.
    let items: Vec<String> = (0..6).map(|i| format!("d1-item-{i}")).collect();
    library(rig.port(), &items, T0);
    for (person, own) in [(&gone, &items[..3]), (&merged, &items[3..])] {
        cmd(&host, "sourcebook.book.set", json!({"subject_id": person, "item_ids": own, "action": "add"}), Some(&new_op())).unwrap();
    }
    // The gallery's book view: rows while active; no rows, plan subject_retired and the state while
    // retired; the count 0.
    let book_view = |subject: &str| -> (usize, Value, Value, Value) {
        let page = cmd(&host, "sourcebook.gallery.page", json!({"view": "all", "subject_id": subject}), None).unwrap();
        let count = cmd(&host, "sourcebook.gallery.count", json!({"view": "all", "subject_id": subject}), None).unwrap();
        (page["rows"].as_array().unwrap().len(), page["plan"].clone(), page["subject_state"].clone(), count["total"].clone())
    };
    assert_eq!(book_view(&gone), (3, json!("book_when"), Value::Null, json!(3)));
    let listed = |field: &str| -> Vec<String> {
        let page = cmd(&host, "sourcebook.subject.get", json!({"subject_id": group}), None).unwrap();
        let mut ids: Vec<String> = page[field].as_array().unwrap().iter().map(|e| e["subject_id"].as_str().unwrap().to_owned()).collect();
        ids.sort();
        ids
    };
    let in_list = |id: &str| -> Vec<String> {
        let list = cmd(&host, "sourcebook.subjects.list", json!({"include_retired": true}), None).unwrap();
        let entry = list["subjects"].as_array().unwrap().iter().find(|e| e["subject_id"] == group.as_str()).unwrap().clone();
        let members: Vec<String> = entry["members"].as_array().unwrap().iter().map(|m| m.as_str().unwrap().to_owned()).collect();
        assert_eq!(members.contains(&id.to_owned()), listed("members").contains(&id.to_owned()), "subjects.list and subject.get agree");
        members
    };
    let sorted = |mut v: Vec<String>| { v.sort(); v };
    assert_eq!(listed("members"), sorted(vec![gone.clone(), merged.clone()]));
    // Delete: not listed, the member row kept; Undo: listed again.
    let delete = run_to_end(&host, "sourcebook.subject.retire", json!({"subject_id": gone, "into_subject_id": null}), Some(&new_op()));
    assert_eq!(delete["state"], "done", "{delete}");
    assert_eq!(listed("members"), vec![merged.clone()]);
    assert!(!in_list(&gone).contains(&gone));
    assert_eq!(rig.sql("SELECT VALUE linked FROM type::record('sb_member', $k);", json!({"k": format!("{group}.{gone}")}))[0], json!([true]));
    let gone_page = cmd(&host, "sourcebook.subject.get", json!({"subject_id": gone}), None).unwrap();
    assert_eq!(gone_page["subject"]["state"], "deleted", "a deleted subject's own page still opens");
    assert_eq!(book_view(&gone), (0, json!("subject_retired"), json!("deleted"), json!(0)));
    assert_eq!(run_to_end(&host, "sourcebook.bulk.undo", json!({"run_id": delete["run_id"]}), Some(&new_op()))["state"], "done");
    assert_eq!(listed("members"), sorted(vec![gone.clone(), merged.clone()]));
    assert_eq!(book_view(&gone), (3, json!("book_when"), Value::Null, json!(3)), "Undo brings the book back");
    // Merge: the merged-away person is not listed; her member link moved to the target; Undo
    // brings her back and the target leaves the group again.
    let merge = run_to_end(&host, "sourcebook.subject.retire", json!({"subject_id": merged, "into_subject_id": target}), Some(&new_op()));
    assert_eq!(merge["state"], "done", "{merge}");
    let after = listed("members");
    assert!(!after.contains(&merged) && after.contains(&target), "{after:?}");
    assert!(!in_list(&merged).contains(&merged));
    assert_eq!(book_view(&merged), (0, json!("subject_retired"), json!(format!("merged:{target}")), json!(0)));
    assert_eq!(run_to_end(&host, "sourcebook.bulk.undo", json!({"run_id": merge["run_id"]}), Some(&new_op()))["state"], "done");
    assert_eq!(listed("members"), sorted(vec![gone.clone(), merged.clone()]));
    assert_eq!(book_view(&merged), (3, json!("book_when"), Value::Null, json!(3)), "Undo brings the merged book back");
    // A deleted group is not listed among a person's groups.
    let deleted_group = run_to_end(&host, "sourcebook.subject.retire", json!({"subject_id": group, "into_subject_id": null}), Some(&new_op()));
    assert_eq!(deleted_group["state"], "done");
    let page = cmd(&host, "sourcebook.subject.get", json!({"subject_id": gone}), None).unwrap();
    assert_eq!(page["groups"], json!([]), "{page}");
}
