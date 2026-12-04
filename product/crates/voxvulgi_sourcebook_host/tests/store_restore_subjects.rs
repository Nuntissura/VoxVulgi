//! WP-0361 restore of the subject kinds on the pinned server (A22, A24 at store level): a fresh
//! profile B whose archiver holds the same subscriptions under other subscription ids, restored
//! from a copy of A's primary (subjects by id, sources by profile link, members, links, book rows
//! and subject notes by the fill rule, definitions before links before books, preview equal to the
//! run, a book sync after the run, a rerun changes nothing, no archiver row changes); a partly
//! filled profile C (a subject of A's kind and name with another id maps by name and is kept); a
//! chain profile D from a copy of B's primary.

mod archiver_fixture;
mod store_harness;

use std::path::Path;
use std::time::Duration;

use archiver_fixture::*;
use serde_json::{json, Value};
use store_harness::{copy_folder, primary_of, run_to_end, Rig};
use voxvulgi_sourcebook_host::Host;

const KINDS: [&str; 8] = ["subject.names", "subject.info", "subject.state", "subject.member", "source.def", "source.link", "book.member", "book.hidden"];

/// The same archiver content in every profile; subscription ids are new each time.
fn seed(rig: &Rig) -> (Sub, Sub) {
    let titles = |i: usize| match i % 4 { 0 => format!("Summer fancam {i}"), 1 => format!("\u{c0ac}\u{b791} Yuna {i}"), _ => format!("stage {i}") };
    let list = member_list("rr", 24, titles, |i| (i % 3 == 0).then_some(T0 - i as i64), &[23]);
    library(rig.port(), &downloaded(&list), T0);
    let channel = Sub::new("youtube", "https://www.youtube.com/@restore_group/videos", "restore group");
    let playlist = Sub::new("youtube", "https://www.youtube.com/playlist?list=PLrestoreSummer", "restore playlist");
    for sub in [&channel, &playlist] {
        subscription(rig.port(), sub);
        members(rig.port(), sub, if sub.id == channel.id { &list[..] } else { &list[..8] });
    }
    (channel, playlist)
}

/// Subjects, members, source links, book rows and subject notes, sorted (independent reads).
fn facts(rig: &Rig) -> Value {
    let read = |sql: &str| {
        let mut rows = rig.sql(sql, json!({}))[0].as_array().cloned().unwrap_or_default();
        rows.sort_by_key(|r| r.to_string());
        json!(rows)
    };
    json!({
        "subjects": read("SELECT VALUE [subject_id, kind, names.name, sb_state, merged_into ?? NULL, begin_date ?? NULL] FROM sb_subject;"),
        "members": read("SELECT VALUE [group_id, person_id] FROM sb_member WHERE linked = true;"),
        "links": read("SELECT VALUE [subject_id, source_key] FROM sb_source_link WHERE linked = true;"),
        "books": read("SELECT VALUE [subject_id, item_id, in_book, hidden_in_book, basis.added] FROM sb_book_item;"),
        "notes": read("SELECT VALUE [target_id, text] FROM sb_note WHERE target_kind = 'subject';"),
    })
}

fn restore(host: &Host, command: &str, source: &Path) -> Value {
    let run = run_to_end(host, command, json!({"source_dir": source}), command.ends_with(".run").then(new_op).as_deref());
    assert_eq!(run["state"], "done", "{run}");
    wait_run(host, &run["report"]["book_sync_run_id"]);
    run["report"].clone()
}

#[test]
fn wp0361_restore_subjects_fresh_partly_chain() {
    let _serial = serial();
    // Source A: subjects of every kind, a Hangul name typed composed and decomposed, members,
    // links, a sync, book actions, a rename, a merge, a delete and a subject note.
    let a = Rig::memory("restore_subjects_a");
    let (host_a, _) = a.host();
    let (channel, playlist) = seed(&a);
    let group = subject(&host_a, "group", &[("Restore group", true)]);
    let summer = subject(&host_a, "person", &[("Summer", true), ("\u{c368}\u{be38}", true)]);
    let yuna = subject(&host_a, "person", &[("Yuna", true), ("\u{c0ac}\u{b791}", true)]);
    subject(&host_a, "brand", &[("Restore label", true)]);
    let gone = subject(&host_a, "other", &[("Gone show", true)]);
    let twin = subject(&host_a, "person", &[("Summer twin", true)]);
    member(&host_a, &group, &summer, true);
    member(&host_a, &group, &yuna, true);
    let (s1, l1) = source_of(&host_a, &channel.id);
    let (s2, l2) = source_of(&host_a, &playlist.id);
    link(&host_a, &group, &[(&s1, &l1)], true);
    link(&host_a, &summer, &[(&s2, &l2)], true);
    let items = book(a.port(), &group);
    cmd(&host_a, "sourcebook.book.set", json!({"subject_id": yuna, "item_ids": [items[2]], "action": "add"}), Some(&new_op())).unwrap();
    cmd(&host_a, "sourcebook.book.set", json!({"subject_id": group, "item_ids": [items[3]], "action": "hide"}), Some(&new_op())).unwrap();
    cmd(&host_a, "sourcebook.book.set", json!({"subject_id": twin, "item_ids": [items[4]], "action": "add"}), Some(&new_op())).unwrap();
    assert_eq!(run_to_end(&host_a, "sourcebook.subject.retire", json!({"subject_id": twin, "into_subject_id": summer}), Some(&new_op()))["state"], "done");
    assert_eq!(run_to_end(&host_a, "sourcebook.subject.retire", json!({"subject_id": gone, "into_subject_id": null}), Some(&new_op()))["state"], "done");
    cmd(&host_a, "sourcebook.note.set", json!({"subject_id": summer, "text": "restored note", "expected_rev": 0}), Some(&new_op())).unwrap();
    let facts_a = facts(&a);
    host_a.shutdown(Duration::from_secs(2));

    // Fresh B: the same subscriptions under other ids. Preview writes nothing and equals the run.
    let b = Rig::memory("restore_subjects_b");
    let (host_b, _) = b.host();
    seed(&b);
    let hashes = row_hashes(b.port());
    let source = b.paths.base_dir.join("copy_of_a");
    copy_folder(&primary_of(&a), &source);
    let lines_before = last_seq(&host_b);
    let seen = restore(&host_b, "sourcebook.restore.preview", &source);
    assert_eq!(last_seq(&host_b), lines_before, "a preview writes nothing");
    let report = restore(&host_b, "sourcebook.restore.run", &source);
    for kind in KINDS {
        assert_eq!(report["per_kind"][kind], seen["per_kind"][kind], "{kind}: the preview's counts are the run's");
    }
    assert!(report["book_sync_run_id"].is_string(), "a book sync follows a run that wrote: {report}");
    assert_eq!(report["subjects_mapped_by"]["created"], 6, "{report}");
    assert_eq!(report["book_items_not_found"], 0);
    assert_eq!(facts(&b), facts_a, "every subject, member, link, book row and note on its subject and item");
    assert_eq!(row_hashes(b.port()), hashes, "no subscription, membership or library row changed");
    let verify = cmd(&host_b, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "{verify}");
    // Definitions before links before books, actor restore.
    let lines = host_b.journal().unwrap().lines_after(lines_before, u64::MAX).unwrap();
    let restored: Vec<&str> = lines.iter().filter(|l| l.actor == "restore").map(|l| l.kind.as_str()).collect();
    let last_def = restored.iter().rposition(|k| k.starts_with("subject.names") || *k == "subject.info" || *k == "subject.state").unwrap();
    let first_link = restored.iter().position(|k| matches!(*k, "subject.member" | "source.def" | "source.link")).unwrap();
    let last_link = restored.iter().rposition(|k| matches!(*k, "subject.member" | "source.def" | "source.link")).unwrap();
    let first_book = restored.iter().position(|k| k.starts_with("book.")).unwrap();
    assert!(last_def < first_link && last_link < first_book, "{restored:?}");
    // A second restore and its sync change nothing.
    let last = last_seq(&host_b);
    let again = restore(&host_b, "sourcebook.restore.run", &source);
    assert_eq!(last_seq(&host_b), last, "a second restore adds no line: {again}");
    assert_eq!(facts(&b), facts_a);
    host_b.shutdown(Duration::from_secs(2));

    // Partly filled C: its own "Summer" (another id) with a link typed before restoring.
    let c = Rig::memory("restore_subjects_c");
    let (host_c, _) = c.host();
    let (_, playlist_c) = seed(&c);
    let own = subject(&host_c, "person", &[("SUMMER", true)]);
    let (s, l) = source_of(&host_c, &playlist_c.id);
    link(&host_c, &own, &[(&s, &l)], true);
    let source_c = c.paths.base_dir.join("copy_of_a");
    copy_folder(&primary_of(&a), &source_c);
    let report = restore(&host_c, "sourcebook.restore.run", &source_c);
    assert_eq!(report["subjects_mapped_by"]["name"], 1, "{report}");
    let got = cmd(&host_c, "sourcebook.subject.get", json!({"subject_id": own}), None).unwrap();
    assert_eq!(got["subject"]["name"], "SUMMER", "C's subject keeps its id and names: {got}");
    assert_eq!(got["note"]["text"], "restored note");
    let last = last_seq(&host_c);
    restore(&host_c, "sourcebook.restore.run", &source_c);
    assert_eq!(last_seq(&host_c), last, "a rerun changes nothing");

    // Chain D from a copy of B's primary: B's facts.
    let d = Rig::memory("restore_subjects_d");
    let (host_d, _) = d.host();
    seed(&d);
    let source_d = d.paths.base_dir.join("copy_of_b");
    copy_folder(&primary_of(&b), &source_d);
    restore(&host_d, "sourcebook.restore.run", &source_d);
    assert_eq!(facts(&d), facts_a);
}
