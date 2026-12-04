//! WP-0361 startup repair and Check now for the subject kinds on the pinned server (A20, A21; the
//! WP-0364 D1 lesson that every journaled field is read back): a restart after each of create,
//! rename, names, info, member, link, sync, unlink, hide from this book, add, merge, delete and a
//! subject note voids 0 lines and Check now stays equal; planted differences in a name list, a
//! member link, a source link, a book basis and a book hide are reported with kind and subject.

mod archiver_fixture;
mod store_harness;

use std::sync::Arc;

use archiver_fixture::*;
use serde_json::{json, Value};
use store_harness::{run_to_end, Rig};
use voxvulgi_sourcebook_host::Host;

fn restart(rig: &Rig, host: Arc<Host>, after: &str) -> Arc<Host> {
    let before = cmd(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(before["equal"], true, "before the restart after {after}: {before}");
    drop(host);
    let (host, report) = rig.host();
    assert!(report.repair.finished, "{after}: {report:?}");
    assert_eq!((report.repair.voided, report.repair.repaired), (0, 0), "{after}: {report:?}");
    let verify = cmd(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "after the restart after {after}: {verify}");
    assert_eq!(verify["folded_fields"], before["folded_fields"], "{after}");
    host
}

fn rev(host: &Host, subject: &str) -> u64 {
    cmd(host, "sourcebook.subject.get", json!({"subject_id": subject}), None).unwrap()["subject"]["rev"].as_u64().unwrap()
}

#[test]
fn wp0361_repair_after_restart_subjects() {
    let _serial = serial();
    let rig = Rig::memory("repair_subjects");
    let (mut host, _) = rig.host();
    let list = member_list("rs", 10, |i| if i < 4 { format!("Summer clip {i}") } else { format!("clip {i}") }, |i| (i % 2 == 0).then_some(T0 - i as i64), &[]);
    library(rig.port(), &downloaded(&list), T0);
    let channel = Sub::new("youtube", "https://www.youtube.com/@repair_channel/videos", "repair channel");
    subscription(rig.port(), &channel);
    members(rig.port(), &channel, &list);
    let items = downloaded(&list);
    let group = subject(&host, "group", &[("Repair group", true)]);
    host = restart(&rig, host, "create");
    let summer = subject(&host, "person", &[("Sumer", true)]);
    let names = |list: &[&str]| json!(list.iter().map(|n| json!({"name": n, "match": true})).collect::<Vec<_>>());
    cmd(&host, "sourcebook.subject.define", json!({"subject_id": summer, "kind": "person", "names": names(&["Summer"]), "begin_date": null, "expected_rev": rev(&host, &summer)}), Some(&new_op())).unwrap();
    host = restart(&rig, host, "rename");
    cmd(&host, "sourcebook.subject.define", json!({"subject_id": summer, "kind": "person", "names": names(&["Summer", "\u{c368}\u{be38}"]), "begin_date": null, "expected_rev": rev(&host, &summer)}), Some(&new_op())).unwrap();
    host = restart(&rig, host, "names");
    cmd(&host, "sourcebook.subject.define", json!({"subject_id": summer, "kind": "person", "names": names(&["Summer", "\u{c368}\u{be38}"]), "begin_date": "2004-02", "expected_rev": rev(&host, &summer)}), Some(&new_op())).unwrap();
    host = restart(&rig, host, "info");
    member(&host, &group, &summer, true);
    host = restart(&rig, host, "member");
    let (service, profile) = source_of(&host, &channel.id);
    link(&host, &group, &[(&service, &profile)], true);
    host = restart(&rig, host, "link");
    assert_eq!(book(rig.port(), &summer).len(), 4);
    sync(&host, None);
    host = restart(&rig, host, "sync");
    cmd(&host, "sourcebook.book.set", json!({"subject_id": group, "item_ids": [items[5]], "action": "hide"}), Some(&new_op())).unwrap();
    host = restart(&rig, host, "hide from this book");
    cmd(&host, "sourcebook.book.set", json!({"subject_id": summer, "item_ids": [items[8]], "action": "add"}), Some(&new_op())).unwrap();
    host = restart(&rig, host, "add");
    link(&host, &group, &[(&service, &profile)], false);
    host = restart(&rig, host, "unlink");
    let other = subject(&host, "person", &[("Other", true)]);
    cmd(&host, "sourcebook.book.set", json!({"subject_id": other, "item_ids": [items[9]], "action": "add"}), Some(&new_op())).unwrap();
    assert_eq!(run_to_end(&host, "sourcebook.subject.retire", json!({"subject_id": other, "into_subject_id": summer}), Some(&new_op()))["state"], "done");
    host = restart(&rig, host, "merge");
    assert_eq!(run_to_end(&host, "sourcebook.subject.retire", json!({"subject_id": group, "into_subject_id": null}), Some(&new_op()))["state"], "done");
    host = restart(&rig, host, "delete");
    cmd(&host, "sourcebook.note.set", json!({"subject_id": summer, "text": "a note", "expected_rev": 0}), Some(&new_op())).unwrap();
    host = restart(&rig, host, "subject note");
    // Every new kind was journaled and read back.
    let lines = host.journal().unwrap().lines_after(0, u64::MAX).unwrap();
    for kind in ["subject.names", "subject.info", "subject.state", "subject.member", "source.def", "source.link", "book.member", "book.hidden", "note.text"] {
        assert!(lines.iter().any(|l| l.kind.as_str() == kind), "{kind} journaled");
    }
}

#[test]
fn wp0361_verify_equal_with_subjects() {
    let _serial = serial();
    let rig = Rig::memory("verify_subjects");
    let (host, _) = rig.host();
    let list = member_list("vs", 6, |i| format!("Summer clip {i}"), |_| None, &[]);
    library(rig.port(), &downloaded(&list), T0);
    let channel = Sub::new("youtube", "https://www.youtube.com/@verify_channel/videos", "verify channel");
    subscription(rig.port(), &channel);
    members(rig.port(), &channel, &list);
    let items = downloaded(&list);
    let group = subject(&host, "group", &[("Verify group", true)]);
    let summer = subject(&host, "person", &[("Summer", true)]);
    member(&host, &group, &summer, true);
    let (service, profile) = source_of(&host, &channel.id);
    link(&host, &group, &[(&service, &profile)], true);
    cmd(&host, "sourcebook.book.set", json!({"subject_id": group, "item_ids": [items[0]], "action": "hide"}), Some(&new_op())).unwrap();
    let verify = cmd(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!((verify["equal"].clone(), verify["unknown_kind_lines"].clone()), (json!(true), json!(0)), "{verify}");
    // Planted differences, each reported with its kind and subject.
    let key = rig.sql("SELECT VALUE source_key FROM sb_source_link;", json!({}))[0][0].as_str().unwrap().to_owned();
    rig.write("UPDATE type::record('sb_subject', $s) SET names = [{name: 'Planted', fold: 'planted', match: true}];", json!({"s": summer}));
    rig.write("UPDATE type::record('sb_member', $k) SET linked = false;", json!({"k": format!("{group}.{summer}")}));
    rig.write("UPDATE type::record('sb_source_link', $k) SET linked = false;", json!({"k": format!("{group}.{key}")}));
    rig.write("UPDATE type::record('sb_book_item', $k) SET basis.added = true;", json!({"k": format!("{group}.{}", items[1])}));
    rig.write("UPDATE type::record('sb_book_item', $k) SET hidden_in_book = false;", json!({"k": format!("{group}.{}", items[0])}));
    let verify = cmd(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], false);
    let reported: Vec<(String, String)> = verify["mismatches"].as_array().unwrap().iter()
        .map(|m| (m["kind"].as_str().unwrap().to_owned(), m["subject"].as_str().unwrap().to_owned())).collect();
    for expected in [("subject.names", summer.clone()), ("subject.member", format!("{group}.{summer}")), ("source.link", format!("{group}.{key}")),
        ("book.member", format!("{group}.{}", items[1])), ("book.hidden", format!("{group}.{}", items[0]))] {
        assert!(reported.contains(&(expected.0.to_owned(), expected.1.clone())), "{expected:?} in {reported:?}");
    }
    let _ = Value::Null;
}
