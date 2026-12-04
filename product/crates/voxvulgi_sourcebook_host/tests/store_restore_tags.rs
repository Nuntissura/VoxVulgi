//! WP-0360 restore of the tag kinds on the pinned server (A18, A26, A27 at store level): a fresh
//! profile B from a copy of A's primary (tags by id, deleted and merged states, links and album
//! order, preview equal to the run, a rerun changes nothing), a partly filled profile C (a tag and
//! an album of A's names with other ids map by name and are kept), and a chain profile D from a
//! copy of B's primary.

mod store_harness;

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{json, Value};
use store_harness::{album_keys, call, copy_folder, crowded_below, insert, item, op, primary_of, run_to_end, tag_define, tags_set, walk_pages, Rig};
use voxvulgi_sourcebook_host::Host;

const KINDS: [&str; 4] = ["tag.name", "tag.state", "tag.link", "tag.pos"];

fn library(n: usize) -> (Vec<String>, Vec<Value>) {
    let ids: Vec<String> = (0..n).map(|i| format!("t-{i:03}")).collect();
    let rows = ids.iter().enumerate().map(|(i, id)| item(id, 1_700_000_000_000 - i as i64, &format!("D_media/{id}.jpg"), false)).collect();
    (ids, rows)
}

fn run(host: &Host, command: &str, source: &PathBuf) -> Value {
    let run = run_to_end(host, command, json!({"source_dir": source}), if command.ends_with(".run") { Some(op()) } else { None }.as_deref());
    assert_eq!(run["state"], "done", "{run}");
    run["report"].clone()
}

/// Every Sourcebook tag `[id, name, kind, state, merged_into]` and every linked `[tag, item, pos]`
/// (restored tags keep the source ids in a fresh profile).
fn facts(rig: &Rig) -> Value {
    let sorted = |value: &Value| {
        let mut rows = value.as_array().unwrap().clone();
        rows.sort_by_key(|row| row.to_string());
        rows
    };
    let tags = rig.sql("SELECT VALUE [vv_id, name, kind, sb_state, merged_into ?? NULL] FROM tag WHERE sb_state != NONE;", json!({}));
    let links = rig.sql("SELECT VALUE [sb_tag_id, item_id, pos ?? NULL] FROM library_item_tag WHERE linked = true;", json!({}));
    json!({"tags": sorted(&tags[0]), "links": sorted(&links[0])})
}

fn album_order(host: &Host, album: &str) -> Vec<String> {
    walk_pages(host, json!({"view": "all", "album_id": album}), 13)
}

fn album_id(host: &Host, name: &str) -> String {
    let list = call(host, "sourcebook.tags.list", json!({"kind": "album"}), None).unwrap();
    list["tags"].as_array().unwrap().iter().find(|t| t["name"] == name).unwrap()["tag_id"].as_str().unwrap().to_owned()
}

#[test]
fn wp0360_restore_tags_fresh_partly_chain() {
    let (ids, rows) = library(80);
    // Source A: tags, an album with moves, a rename, a merge and a delete.
    let a = Rig::memory("restore_tags_a");
    let (host_a, _) = a.host();
    insert(&a, "library_item", &rows);
    let red = tag_define(&host_a, "tag", "red");
    let navy = tag_define(&host_a, "tag", "blue");
    let gone = tag_define(&host_a, "tag", "gone");
    let best = tag_define(&host_a, "album", "best");
    let hangul = tag_define(&host_a, "tag", "\u{d55c}\u{ad6d}");
    assert_eq!(tag_define(&host_a, "tag", "\u{1112}\u{1161}\u{11ab}\u{1100}\u{116e}\u{11a8}"), hangul, "decomposed Hangul is the same tag");
    tags_set(&host_a, &red, &ids[..40], true);
    tags_set(&host_a, &navy, &ids[30..50], true);
    tags_set(&host_a, &red, &ids[..5], false);
    tags_set(&host_a, &gone, &ids[60..70], true);
    tags_set(&host_a, &hangul, &ids[70..75], true);
    tags_set(&host_a, &best, &ids[10..30], true);
    let rev = call(&host_a, "sourcebook.item.get", json!({"item_id": ids[25]}), None).unwrap()["links"].as_array().unwrap()
        .iter().find(|l| l["tag_id"] == best.as_str()).unwrap()["rev"].as_u64().unwrap();
    call(&host_a, "sourcebook.tag.move", json!({"tag_id": best, "item_id": ids[25], "to": "start", "expected_rev": rev}), Some(&op())).unwrap();
    call(&host_a, "sourcebook.tag.define", json!({"tag_id": navy, "name": "navy", "expected_rev": 1}), Some(&op())).unwrap();
    let merged = tag_define(&host_a, "tag", "merged away");
    tags_set(&host_a, &merged, &ids[50..55], true);
    assert_eq!(run_to_end(&host_a, "sourcebook.tag.retire", json!({"tag_id": merged, "into_tag_id": navy}), Some(&op()))["state"], "done");
    assert_eq!(run_to_end(&host_a, "sourcebook.tag.retire", json!({"tag_id": gone, "into_tag_id": null}), Some(&op()))["state"], "done");
    let order_a = album_order(&host_a, &best);
    host_a.shutdown(Duration::from_secs(2));

    // Fresh B: preview writes nothing and equals the run; a rerun changes 0 rows and 0 lines.
    let b = Rig::memory("restore_tags_b");
    let (host_b, _) = b.host();
    insert(&b, "library_item", &rows);
    let source = b.paths.base_dir.join("copy_of_a");
    copy_folder(&primary_of(&a), &source);
    let lines_before = host_b.journal().unwrap().last().map_or(0, |l| l.seq);
    let seen = run(&host_b, "sourcebook.restore.preview", &source);
    assert_eq!(host_b.journal().unwrap().last().map_or(0, |l| l.seq), lines_before, "a preview writes nothing");
    assert_eq!(store_harness::count(&b, "tag"), 0);
    let report = run(&host_b, "sourcebook.restore.run", &source);
    for kind in KINDS {
        assert_eq!(report["per_kind"][kind], seen["per_kind"][kind], "{kind}: the preview's counts are the run's");
    }
    assert_eq!(report["tags_mapped_by"]["created"], 6, "{report}");
    assert_eq!(report["links_tag_not_found"], 0);
    assert_eq!(facts(&b), facts(&a), "every tag, state, link and position is on its item");
    assert_eq!(album_order(&host_b, &best), order_a, "same ids: the album id is the source id");
    let verify = call(&host_b, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "{verify}");
    let journal_b = host_b.journal().unwrap();
    let lines = journal_b.lines_after(lines_before, u64::MAX).unwrap();
    let defs = lines.iter().rposition(|l| matches!(l.kind.as_str(), "tag.name" | "tag.state")).unwrap();
    let first_link = lines.iter().position(|l| matches!(l.kind.as_str(), "tag.link" | "tag.pos")).unwrap();
    assert!(defs < first_link, "definitions are written before links");
    assert!(lines.iter().filter(|l| l.kind.as_str().starts_with("tag.")).all(|l| l.actor == "restore"));
    let last = journal_b.last().unwrap().seq;
    let again = run(&host_b, "sourcebook.restore.run", &source);
    assert_eq!(journal_b.last().unwrap().seq, last, "a second restore adds no line: {again}");
    assert_eq!(again["per_kind"]["tag.link"]["restored"], 0);
    host_b.shutdown(Duration::from_secs(2));

    // Partly filled C: "red" and "best" exist with other ids and some links; they map by name.
    let c = Rig::memory("restore_tags_c");
    let (host_c, _) = c.host();
    insert(&c, "library_item", &rows);
    let own_red = tag_define(&host_c, "tag", "RED");
    let own_best = tag_define(&host_c, "album", "Best");
    tags_set(&host_c, &own_red, &ids[..3], true);
    tags_set(&host_c, &own_best, &ids[29..30], true);
    let source_c = c.paths.base_dir.join("copy_of_a");
    copy_folder(&primary_of(&a), &source_c);
    let report = run(&host_c, "sourcebook.restore.run", &source_c);
    assert_eq!(report["tags_mapped_by"]["name"], 2, "{report}");
    let reds = c.sql("SELECT VALUE item_id FROM library_item_tag WHERE tag_id = $t AND linked = true;", json!({"t": own_red}));
    assert_eq!(reds[0].as_array().unwrap().len(), 38, "A's 35 plus C's own 3 (item 0 to 2 kept)");
    assert_eq!(call(&host_c, "sourcebook.tags.list", json!({"kind": "tag"}), None).unwrap()["tags"].as_array().unwrap()
        .iter().find(|t| t["tag_id"] == own_red.as_str()).unwrap()["name"], "RED", "C's tag keeps its id and name");
    let last = host_c.journal().unwrap().last().unwrap().seq;
    run(&host_c, "sourcebook.restore.run", &source_c);
    assert_eq!(host_c.journal().unwrap().last().unwrap().seq, last, "a rerun changes nothing");
    assert_eq!(album_id(&host_c, "Best"), own_best);

    // Chain D from a copy of B's primary: B's facts and album order.
    let d = Rig::memory("restore_tags_d");
    let (host_d, _) = d.host();
    insert(&d, "library_item", &rows);
    let source_d = d.paths.base_dir.join("copy_of_b");
    copy_folder(&primary_of(&b), &source_d);
    run(&host_d, "sourcebook.restore.run", &source_d);
    assert_eq!(facts(&d), facts(&b));
    assert_eq!(album_order(&host_d, &best), order_a);
}

fn rev_in(host: &Host, album: &str, item: &str) -> u64 {
    let got = call(host, "sourcebook.item.get", json!({"item_id": item}), None).unwrap();
    got["links"].as_array().unwrap().iter().find(|l| l["tag_id"] == album).unwrap()["rev"].as_u64().unwrap()
}

/// D9 (D-2026-12-04-wp0360-d9-unique-album-keys): a move takes the key an earlier move freed, then
/// the earlier move's exact Undo (tags.set {pos: previous_pos}) asks for that key again. The album
/// keeps distinct keys (the undone member goes directly before the holder), and a restore into a
/// fresh profile gives the same order and the same keys.
#[test]
fn wp0360_d9_album_keys_unique_after_move_undo() {
    let (ids, rows) = library(12);
    let a = Rig::memory("d9_a");
    let (host_a, _) = a.host();
    insert(&a, "library_item", &rows);
    let album = tag_define(&host_a, "album", "best");
    tags_set(&host_a, &album, &ids[..6], true);
    // X = member 2 moves to the end: its key is free.
    let x = &ids[2];
    let moved = call(&host_a, "sourcebook.tag.move", json!({"tag_id": album, "item_id": x, "to": "end", "expected_rev": rev_in(&host_a, &album, x)}), Some(&op())).unwrap();
    let freed = moved["previous_pos"].as_str().unwrap().to_owned();
    // Y = member 4 moves into X's old gap (after member 1): it takes the freed key.
    let y = &ids[4];
    let taken = call(&host_a, "sourcebook.tag.move", json!({"tag_id": album, "item_id": y, "to": {"after": ids[1]}, "expected_rev": rev_in(&host_a, &album, y)}), Some(&op())).unwrap();
    assert_eq!(taken["pos"].as_str(), Some(freed.as_str()), "the sequence of D9: the second move took the freed key");
    // Undo of the first move: X back on its previous key, which Y now holds.
    call(&host_a, "sourcebook.tags.set", json!({"tag_id": album, "item_ids": [x], "linked": true, "place": {"pos": freed}}), Some(&op())).unwrap();
    let keys = album_keys(&a, &album);
    let distinct: std::collections::HashSet<&String> = keys.iter().map(|(pos, _)| pos).collect();
    assert_eq!(distinct.len(), keys.len(), "all keys in the album are distinct: {keys:?}");
    let order_a = album_order(&host_a, &album);
    let expected: Vec<String> = [0, 1, 2, 4, 3, 5].iter().map(|i| ids[*i].clone()).collect();
    assert_eq!(order_a, expected, "X goes directly before the holder Y, where the Undo meant it");
    // The same holds when an exact key lands on a key another member holds outright.
    let holder_key = keys.iter().find(|(_, item)| *item == ids[0]).unwrap().0.clone();
    call(&host_a, "sourcebook.tags.set", json!({"tag_id": album, "item_ids": [ids[5]], "linked": true, "place": {"pos": holder_key}}), Some(&op())).unwrap();
    let keys = album_keys(&a, &album);
    assert_eq!(keys.iter().map(|(pos, _)| pos).collect::<std::collections::HashSet<_>>().len(), keys.len(), "{keys:?}");
    let order_a = album_order(&host_a, &album);
    assert_eq!(order_a[..2], [ids[5].clone(), ids[0].clone()]);
    // The journal's tag.pos lines carry the keys the rows hold (Check now equal).
    let verify = call(&host_a, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "{verify}");
    host_a.shutdown(Duration::from_secs(2));
    // A restore into a fresh profile: the same order and the same keys, literally.
    let e = Rig::memory("d9_e");
    let (host_e, _) = e.host();
    insert(&e, "library_item", &rows);
    let source = e.paths.base_dir.join("copy_of_a");
    copy_folder(&primary_of(&a), &source);
    run(&host_e, "sourcebook.restore.run", &source);
    assert_eq!(album_order(&host_e, &album), order_a);
    assert_eq!(album_keys(&e, &album), album_keys(&a, &album));
}

/// Waits for a run an answer names, or answers the answer itself.
fn settled(host: &Host, answer: Value) -> Value {
    match answer["run_id"].as_str() {
        Some(run) => run_to_end(host, "sourcebook.run.status", json!({"run_id": run}), None),
        None => answer,
    }
}

/// D10 (D-2026-12-04-wp0360-d10-respace-place): an exact move Undo whose fresh key (D9) would pass
/// 48 bytes runs a respace and then places the member directly before the one holding its old
/// key, from that member's new key (not the old key, which sorts after every respaced key).
#[test]
fn wp0360_d10_move_undo_with_respace_lands_before_holder() {
    let (ids, rows) = library(6);
    let rig = Rig::memory("d10_undo");
    let (host, _) = rig.host();
    insert(&rig, "library_item", &rows);
    let album = tag_define(&host, "album", "crowded");
    let (p, x, y, e) = (&ids[0], &ids[1], &ids[2], &ids[3]);
    let lo = crowded_below("a1");
    let set = |item: &String, key: &str| call(&host, "sourcebook.tags.set", json!({"tag_id": album, "item_ids": [item], "linked": true, "place": {"pos": key}}), Some(&op())).unwrap();
    set(p, &lo);
    set(x, "a1");
    set(e, "a2");
    // X moves to the end (frees a1); Y takes a1 right after P's crowded key.
    let moved = call(&host, "sourcebook.tag.move", json!({"tag_id": album, "item_id": x, "to": "end", "expected_rev": rev_in(&host, &album, x)}), Some(&op())).unwrap();
    assert_eq!(moved["previous_pos"], "a1");
    set(y, "a1");
    assert_eq!(album_order(&host, &album), [p.clone(), y.clone(), e.clone(), x.clone()]);
    // The exact Undo of X's move: a1 is Y's, no key fits between P and Y: respace, then place.
    let answer = call(&host, "sourcebook.tags.set", json!({"tag_id": album, "item_ids": [x], "linked": true, "place": {"pos": "a1"}}), Some(&op())).unwrap();
    assert!(answer["run_id"].is_string(), "a respace run answers: {answer}");
    let run = settled(&host, answer);
    assert_eq!(run["state"], "done", "{run}");
    assert_eq!(album_order(&host, &album), [p.clone(), x.clone(), y.clone(), e.clone()], "X directly before Y");
    let keys = album_keys(&rig, &album);
    assert_eq!(keys.iter().map(|(k, _)| k).collect::<std::collections::HashSet<_>>().len(), keys.len(), "{keys:?}");
    assert!(keys.iter().all(|(k, _)| k.len() <= 48 && *k != lo), "the album was respaced: {keys:?}");
    let verify = call(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "{verify}");
}
