//! WP-0364 restore on the pinned server (A10, A11, A13, A15, A16, A27, A28): two profiles on two
//! servers; B restores from a copy of A's primary placed inside B's profile.

mod store_harness;

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{json, Value};
use store_harness::{call, copy_folder, count, insert, item, op, picture, primary_of, run_to_end, sha256_hex, table_counts, Rig};
use voxvulgi_sourcebook_host::Host;

fn note(host: &Host, id: &str, text: &str) {
    let rev = call(host, "sourcebook.item.get", json!({"item_id": id}), None).unwrap()["note"]["rev"].as_u64().unwrap_or(0);
    call(host, "sourcebook.note.set", json!({"item_id": id, "text": text, "expected_rev": rev}), Some(&op())).unwrap();
}

fn hide(host: &Host, ids: &[&str], hidden: bool) {
    call(host, "sourcebook.item.hidden.set", json!({"item_ids": ids, "hidden": hidden}), Some(&op())).unwrap();
}

/// A copy of `from`'s primary inside `to`'s profile (the source folder of a restore).
fn copy_into(from: &Rig, to: &Rig, name: &str) -> PathBuf {
    let dir = to.paths.base_dir.join(name);
    copy_folder(&primary_of(from), &dir);
    dir
}

fn restore(host: &Host, source: &PathBuf, extra: Value) -> Value {
    let mut input = json!({"source_dir": source});
    if let (Value::Object(input), Value::Object(extra)) = (&mut input, extra) {
        input.extend(extra);
    }
    let run = run_to_end(host, "sourcebook.restore.run", input, Some(&op()));
    assert_eq!(run["state"], "done", "{run}");
    run["report"].clone()
}

fn preview(host: &Host, source: &PathBuf, extra: Value) -> Value {
    let mut input = json!({"source_dir": source});
    if let (Value::Object(input), Value::Object(extra)) = (&mut input, extra) {
        input.extend(extra);
    }
    let run = run_to_end(host, "sourcebook.restore.preview", input, None);
    assert_eq!(run["state"], "done", "{run}");
    run["report"].clone()
}

fn rows(rig: &Rig) -> Value {
    json!(rig.sql("SELECT * FROM sb_item ORDER BY id; SELECT * FROM sb_note ORDER BY id;", json!({})))
}

fn verify_equal(host: &Host) {
    let verify = call(host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "{verify}");
}

#[test]
fn wp0364_restore_each_rung() {
    let a = Rig::memory("rung_a");
    let (host_a, _) = a.host();
    let (_, pic_a) = picture(&a, "a-hash", 2, b"the same picture bytes");
    insert(&a, "library_item", &[
        item("shared-id", 1, "D_media/shared.mkv", true), pic_a,
        item("a-src", 3, "D_media/a-src.mkv", true), item("a-path", 4, r"\\nas\share\Media\V.mkv", true),
    ]);
    a.sql("INSERT INTO media_source_identity $rows RETURN NONE;", json!({"rows": [{"id": "youtube__v1", "service": "youtube", "media_id": "v1", "library_item_id": "a-src"}]}));
    let hashed = run_to_end(&host_a, "sourcebook.pictures.hash", json!({}), Some(&op()));
    assert_eq!(hashed["report"]["hashed"], 1, "{hashed}");
    for id in ["shared-id", "a-hash", "a-src", "a-path"] {
        note(&host_a, id, &format!("note of {id}"));
    }
    host_a.shutdown(Duration::from_secs(2));

    let b = Rig::memory("rung_b");
    let (host_b, _) = b.host();
    let (_, pic_b) = picture(&b, "b-hash", 20, b"the same picture bytes");
    insert(&b, "library_item", &[
        item("shared-id", 10, "D_media/other.mkv", true), pic_b,
        item("b-src", 30, "D_media/b-src.mkv", true), item("b-path", 40, r"\\?\UNC\nas\share\media\v.mkv", true),
    ]);
    b.sql("INSERT INTO media_source_identity $rows RETURN NONE;", json!({"rows": [{"id": "youtube__v1", "service": "youtube", "media_id": "v1", "library_item_id": "b-src"}]}));
    let source = copy_into(&a, &b, "copy_of_a");
    let report = restore(&host_b, &source, json!({}));
    assert_eq!(report["mapped_by"], json!({"item_id": 1, "hash": 1, "source": 1, "path": 1}), "{report}");
    assert_eq!(report["hashed"], 1, "B's own picture was hashed first");
    for (id, from) in [("shared-id", "shared-id"), ("b-hash", "a-hash"), ("b-src", "a-src"), ("b-path", "a-path")] {
        let got = call(&host_b, "sourcebook.item.get", json!({"item_id": id}), None).unwrap();
        assert_eq!(got["note"]["text"], format!("note of {from}"), "{id}");
    }
    assert_eq!(report["per_kind"]["note.text"]["restored"], 4);
    assert_eq!(report["unmatched_sample"], json!([]));
    verify_equal(&host_b);
    // Restored lines carry actor restore.
    let journal = host_b.journal().unwrap();
    let lines = journal.lines_after(0, u64::MAX).unwrap();
    assert!(lines.iter().filter(|l| l.kind == voxvulgi_kernel::EntryKind::NoteText).all(|l| l.actor == "restore"));
}

#[test]
fn wp0364_restore_fill_and_rerun_zero() {
    let a = Rig::memory("fill_a");
    let (host_a, _) = a.host();
    let ids: Vec<String> = (0..30).map(|i| format!("it-{i:02}")).collect();
    let library: Vec<Value> = ids.iter().enumerate().map(|(i, id)| item(id, i as i64, &format!("D_media/{id}.mkv"), true)).collect();
    insert(&a, "library_item", &library);
    for (i, id) in ids.iter().enumerate().take(20) {
        note(&host_a, id, &format!("first {i}"));
        if i % 3 == 0 {
            note(&host_a, id, "");
            note(&host_a, id, &format!("again {i}"));
        }
    }
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    hide(&host_a, &refs[10..30], true);
    hide(&host_a, &refs[25..30], false);
    host_a.shutdown(Duration::from_secs(2));

    let b = Rig::memory("fill_b");
    let (host_b, _) = b.host();
    insert(&b, "library_item", &library);
    let source = copy_into(&a, &b, "copy_of_a");
    let before = (rows(&b), host_b.journal().unwrap().last().unwrap().seq, count(&b, "library_item"));
    let seen = preview(&host_b, &source, json!({}));
    assert_eq!((rows(&b), host_b.journal().unwrap().last().unwrap().seq, count(&b, "library_item")), before, "a preview writes nothing");
    let report = restore(&host_b, &source, json!({}));
    assert_eq!(report["per_kind"], seen["per_kind"], "the preview's counts are the run's");
    assert_eq!(report["per_kind"]["note.text"], json!({"in_copy": 20, "restored": 20, "already": 0, "kept": 0, "not_matched": 0}));
    assert_eq!(report["per_kind"]["item.hidden_everywhere"]["restored"], 20);
    // Folded counts equal B's rows; every folded value is on its item.
    assert_eq!((count(&b, "sb_note"), count(&b, "sb_item")), (count(&a, "sb_note"), count(&a, "sb_item")));
    let item_rows = |rig: &Rig| rig.sql("SELECT item_id, hidden_everywhere FROM sb_item ORDER BY item_id; SELECT target_id, text FROM sb_note ORDER BY target_id;", json!({}));
    assert_eq!(item_rows(&b), item_rows(&a));
    verify_equal(&host_b);
    // A second restore changes 0 rows and adds 0 journal lines.
    let after = (rows(&b), host_b.journal().unwrap().last().unwrap().seq);
    let again = restore(&host_b, &source, json!({}));
    assert_eq!((rows(&b), host_b.journal().unwrap().last().unwrap().seq), after);
    assert_eq!(again["per_kind"]["note.text"]["restored"], 0);
    assert_eq!(again["per_kind"]["note.text"]["already"], 20);
    // Every chunk held the gate under 250 ms.
    assert!(b.traced("sourcebook_save").iter().all(|t| t["hold_ms"].as_u64().unwrap() < 250));
    assert_eq!(b.traced("sourcebook_run").len(), 3);
    assert!(b.traced("sourcebook_run").iter().all(|t| !t.to_string().contains("first ")), "no note text in trace rows");
}

#[test]
fn wp0364_restore_partly_filled_kept() {
    let a = Rig::memory("kept_a");
    let (host_a, _) = a.host();
    let library: Vec<Value> = (0..4).map(|i| item(&format!("k-{i}"), i, &format!("D_media/k-{i}.mkv"), true)).collect();
    insert(&a, "library_item", &library);
    for i in 0..4 {
        note(&host_a, &format!("k-{i}"), &format!("from a {i}"));
    }
    hide(&host_a, &["k-0", "k-1"], true);
    host_a.shutdown(Duration::from_secs(2));
    let c = Rig::memory("kept_c");
    let (host_c, _) = c.host();
    insert(&c, "library_item", &library);
    note(&host_c, "k-0", "typed in c");
    hide(&host_c, &["k-1"], false);
    hide(&host_c, &["k-1"], true);
    hide(&host_c, &["k-1"], false);
    let kept_row = c.sql("SELECT * FROM ONLY sb_note:`item.k-0`;", json!({}));
    let source = copy_into(&a, &c, "copy_of_a");
    let report = restore(&host_c, &source, json!({}));
    assert_eq!(report["per_kind"]["note.text"], json!({"in_copy": 4, "restored": 3, "already": 0, "kept": 1, "not_matched": 0}));
    assert_eq!(report["per_kind"]["item.hidden_everywhere"]["kept"], 1);
    assert_eq!(c.sql("SELECT * FROM ONLY sb_note:`item.k-0`;", json!({})), kept_row, "row bytes unchanged");
    assert_eq!(c.sql("SELECT VALUE hidden_everywhere FROM ONLY sb_item:`k-1`;", json!({}))[0], false);
    let after = rows(&c);
    restore(&host_c, &source, json!({}));
    assert_eq!(rows(&c), after, "a rerun changes nothing");
    verify_equal(&host_c);
}

#[test]
fn wp0364_restore_registers_only_from_pictures_dir() {
    let a = Rig::memory("register_a");
    let (host_a, _) = a.host();
    let mut library = Vec::new();
    let mut bytes = Vec::new();
    for i in 0..4 {
        let content = format!("picture number {i}").into_bytes();
        let (_, row) = picture(&a, &format!("p-{i}"), i, &content);
        library.push(row);
        bytes.push(content);
    }
    insert(&a, "library_item", &library);
    run_to_end(&host_a, "sourcebook.pictures.hash", json!({}), Some(&op()));
    for i in 0..4 {
        note(&host_a, &format!("p-{i}"), &format!("picture note {i}"));
    }
    // p-3 is deleted by the operator; the removal check journals it.
    a.write("UPDATE library_item:`p-3` SET file_status = 'operator_deleted', file_status_changed_at_ms = $now RETURN NONE;", json!({"now": voxvulgi_kernel::now_ms()}));
    let check = run_to_end(&host_a, "sourcebook.removed.check", json!({}), Some(&op()));
    assert_eq!(check["report"]["marked_removed"], 1, "{check}");
    host_a.shutdown(Duration::from_secs(2));

    let b = Rig::memory("register_b");
    let (host_b, _) = b.host();
    let source = copy_into(&a, &b, "copy_of_a");
    let pictures = b.paths.base_dir.join("wp0364_pictures");
    for (i, content) in bytes.iter().enumerate() {
        let hash = sha256_hex(content);
        let path = if i == 1 { pictures.join(format!("{hash}.jpg")) } else { pictures.join(&hash[..3]).join(format!("{hash}.jpg")) };
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // p-2's file does not hash to its name.
        std::fs::write(&path, if i == 2 { b"something else".as_slice() } else { content.as_slice() }).unwrap();
    }
    let mismatched = pictures.join(&sha256_hex(&bytes[2])[..3]).join(format!("{}.jpg", sha256_hex(&bytes[2])));
    let tables_before = table_counts(&b);
    // Without a pictures folder nothing is registered.
    let plain = restore(&host_b, &source, json!({}));
    assert_eq!((plain["registered"].clone(), count(&b, "library_item")), (json!(0), 0));
    let report = restore(&host_b, &source, json!({"pictures_dir": pictures}));
    assert_eq!((report["registered"].clone(), report["hash_mismatch"].clone(), report["removed_not_registered"].clone()), (json!(2), json!(1), json!(1)), "{report}");
    assert_eq!(std::fs::read(&mismatched).unwrap(), b"something else", "left untouched");
    assert_eq!(count(&b, "library_item"), 2, "library rows rise by exactly the registered count");
    assert_eq!(count(&b, "localization_workspace_item"), 0, "no Localization workspace rows");
    let tables_after = table_counts(&b);
    for (table, before) in &tables_before {
        let after = tables_after.get(table).copied().unwrap_or(0);
        assert!(after >= *before, "{table}: no row is deleted");
        if after != *before {
            assert!(["sb_item", "sb_note", "sb_meta", "library_item"].contains(&table.as_str()) || table.contains("job"),
                "only Sourcebook rows and the import's own rows change: {table} {before} -> {after}");
        }
    }
    // The registered pictures carry their notes; the removed one was not brought back.
    let notes: Vec<Value> = b.sql("SELECT VALUE text FROM sb_note ORDER BY text;", json!({}))[0].as_array().unwrap().clone();
    assert_eq!(notes, [json!("picture note 0"), json!("picture note 1")]);
    verify_equal(&host_b);
    // A rerun registers nothing new.
    let again = restore(&host_b, &source, json!({"pictures_dir": pictures}));
    assert_eq!((again["registered"].clone(), count(&b, "library_item")), (json!(0), 2));
}

#[test]
fn wp0364_restore_never_touches_engine_rows_except_registration() {
    let a = Rig::memory("engine_rows_a");
    let (host_a, _) = a.host();
    let library: Vec<Value> = (0..3).map(|i| item(&format!("e-{i}"), i, &format!("D_media/e-{i}.mkv"), true)).collect();
    insert(&a, "library_item", &library);
    note(&host_a, "e-0", "kept by B");
    hide(&host_a, &["e-1", "e-2"], true);
    host_a.shutdown(Duration::from_secs(2));
    let b = Rig::memory("engine_rows_b");
    let (host_b, _) = b.host();
    insert(&b, "library_item", &library);
    b.sql("INSERT INTO image_subscription $rows RETURN NONE;", json!({"rows": [{"id": "s1", "url": "http://127.0.0.1/x", "status": "stopped"}]}));
    let engine = |rig: &Rig| json!(rig.sql("SELECT * FROM library_item ORDER BY id; SELECT * FROM image_subscription ORDER BY id;", json!({})));
    let before = engine(&b);
    let source = copy_into(&a, &b, "copy_of_a");
    restore(&host_b, &source, json!({}));
    assert_eq!(engine(&b), before, "library and subscription rows identical");
    assert_eq!(count(&b, "sb_item"), 2);
}
