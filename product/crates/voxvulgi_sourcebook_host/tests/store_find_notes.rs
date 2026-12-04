//! WP-0360 Find over note words (A12, VV-0360-TD-019): a note-only match comes after the engine's
//! matches, newest first, with sb_match "note"; only item notes are read; empty notes never
//! match; the filters apply; the note step's median at 10,000 notes is at most 150 ms (the time
//! at 50,000 notes is printed, not gated).

mod store_harness;

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use store_harness::{call, op, seed_items, tag_define, tags_set, walk_pages, Rig};

fn note(target_kind: &str, target_id: &str, text: &str) -> Value {
    json!({"id": format!("{target_kind}.{target_id}"), "target_kind": target_kind, "target_id": target_id, "text": text,
        "rev": 1, "field_save": {"text": "00000000-0000-4000-8000-000000000000"}, "updated_at_ms": 1})
}

/// A deterministic note of 200 to 2,000 characters.
fn filler(i: usize) -> String {
    let words = ["stage", "light", "river", "green", "paper", "storm", "tower", "glass", "amber", "cloud"];
    let len = 200 + (i * 7919) % 1_801;
    let mut text = String::with_capacity(len + 8);
    let mut n = i;
    while text.len() < len {
        text.push_str(words[n % words.len()]);
        text.push(' ');
        n = n / 3 + 7;
    }
    text.truncate(len);
    text
}

/// Notes are up to 2 KB: 400 rows per INSERT keeps each request small.
fn insert_notes(rig: &Rig, rows: &[Value]) {
    for chunk in rows.chunks(400) {
        rig.sql("INSERT INTO sb_note $rows RETURN NONE;", json!({"rows": chunk}));
    }
}

fn median(mut samples: Vec<Duration>) -> Duration {
    samples.sort();
    samples[samples.len() / 2]
}

#[test]
fn wp0360_find_notes_10000_budget() {
    let rig = Rig::memory("find_notes");
    let (host, _) = rig.host();
    let ids = seed_items(&rig, "n", 10_000, true);
    // Item 5's title matches "kestrel"; items 20 (newer) and 900 (older) match only by note; item
    // 30's note is empty; a subject note with the word is never read.
    rig.write("UPDATE type::record('library_item', $id) SET title = 'A kestrel at dawn';", json!({"id": ids[5]}));
    let mut notes: Vec<Value> = ids.iter().enumerate().map(|(i, id)| note("item", id, &filler(i))).collect();
    notes[20] = note("item", &ids[20], "Saw a KESTREL hovering");
    notes[900] = note("item", &ids[900], "kestrel again, later");
    notes[30] = note("item", &ids[30], "");
    notes.push(note("subject", "s-1", "kestrel subject note"));
    insert_notes(&rig, &notes);
    let found = walk_pages(&host, json!({"view": "all", "query": "Kestrel"}), 48);
    assert_eq!(found, vec![ids[5].clone(), ids[20].clone(), ids[900].clone()], "engine matches first, then note-only newest first");
    let page = call(&host, "sourcebook.gallery.page", json!({"view": "all", "query": "kestrel"}), None).unwrap();
    let marks: Vec<Value> = page["rows"].as_array().unwrap().iter().map(|r| r.get("sb_match").cloned().unwrap_or(Value::Null)).collect();
    assert_eq!(marks, vec![Value::Null, json!("note"), json!("note")]);
    assert!(rig.traced("sourcebook_find").iter().any(|t| t["note_hits"] == 2 && t["snapshot_ids"] == 1));
    // Filters apply to note-only hits: a tag, Hidden, and the count.
    let tag = tag_define(&host, "tag", "bird");
    tags_set(&host, &tag, &ids[900..901], true);
    assert_eq!(walk_pages(&host, json!({"view": "all", "query": "kestrel", "tag_ids": [tag]}), 48), vec![ids[900].clone()]);
    call(&host, "sourcebook.item.hidden.set", json!({"item_ids": [ids[20]], "hidden": true}), Some(&op())).unwrap();
    assert_eq!(walk_pages(&host, json!({"view": "all", "query": "kestrel"}), 1), vec![ids[5].clone(), ids[900].clone()]);
    assert_eq!(walk_pages(&host, json!({"view": "hidden", "query": "kestrel"}), 48), vec![ids[20].clone()]);
    let counted = call(&host, "sourcebook.gallery.count", json!({"view": "all", "query": "kestrel"}), None).unwrap();
    assert_eq!(counted["total"], 2);
    // The note step at 10,000 notes: median of 20 warm runs.
    let port = rig.port();
    let mut samples = Vec::new();
    for _ in 0..21 {
        let started = Instant::now();
        let hits = voxvulgi_sourcebook::find::note_hits(port, "kestrel", 20_000).unwrap();
        samples.push(started.elapsed());
        assert_eq!(hits.len(), 2);
    }
    let at_10k = median(samples[1..].to_vec());
    println!("wp0360_find_notes median at 10,000 notes: {} ms", at_10k.as_millis());
    assert!(at_10k <= Duration::from_millis(150), "note step median {at_10k:?}");
    // Recorded, not gated: 50,000 notes.
    let more: Vec<Value> = (10_000..50_000).map(|i| note("item", &format!("x-{i:06}"), &filler(i))).collect();
    insert_notes(&rig, &more);
    let mut samples = Vec::new();
    for _ in 0..5 {
        let started = Instant::now();
        voxvulgi_sourcebook::find::note_hits(port, "kestrel", 20_000).unwrap();
        samples.push(started.elapsed());
    }
    println!("wp0360_find_notes median at 50,000 notes: {} ms (recorded, not gated)", median(samples).as_millis());
}
