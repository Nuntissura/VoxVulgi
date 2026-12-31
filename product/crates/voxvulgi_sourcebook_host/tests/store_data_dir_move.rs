mod store_harness;

use std::{fs, path::Path, time::Duration};

use serde_json::{json, Value};
use store_harness::{call, insert, item, op, sha256_hex, Rig};

fn library_row(rig: &Rig, item_id: &str) -> Value {
    rig.sql(
        "SELECT vv_id, media_path, file_status, title FROM ONLY type::record('library_item', $item_id);",
        json!({"item_id": item_id}),
    )[0]
        .clone()
}

fn write_picture(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

#[test]
fn moving_data_dir_copies_and_rebinds_only_managed_pictures() {
    let rig = Rig::memory("sourcebook_data_move");
    let (host, _) = rig.host();
    let old_root = rig.paths.base_dir.join("sourcebook_data");
    let new_root = rig.paths.base_dir.join("new_sourcebook_data");
    let conflicting_root = rig.paths.base_dir.join("conflicting_sourcebook_data");
    let unrelated = rig.paths.base_dir.join("sourcebook_data_archive/photo.jpg");
    write_picture(&unrelated, b"unrelated");
    insert(
        &rig,
        "library_item",
        &[item("unrelated", 1, &unrelated.to_string_lossy(), false)],
    );
    let unrelated_before = library_row(&rig, "unrelated");

    let pictures = [
        (
            "sharded",
            b"\xff\xd8\xff\xe0sharded\xff\xd9".as_slice(),
            None,
        ),
        (
            "0f8fad5b-d9cb-469f-a165-70867728950e",
            b"\xff\xd8\xff\xe0filed\xff\xd9".as_slice(),
            Some("b".repeat(32)),
        ),
    ];
    let mut managed = Vec::new();
    for (item_id, bytes, bucket) in &pictures {
        let hash = sha256_hex(bytes);
        let home = Path::new(bucket.as_deref().unwrap_or(&hash[..3])).join(format!("{hash}.jpg"));
        let old_path = old_root.join(&home);
        write_picture(&old_path, bytes);
        let canonical_old = old_path.canonicalize().unwrap();
        let mut row = item(item_id, 2, &canonical_old.to_string_lossy(), false);
        row.as_object_mut().unwrap().remove("id");
        rig.write(
            "CREATE type::record('library_item', $item_id) CONTENT $row RETURN NONE;",
            json!({"item_id": item_id, "row": row}),
        );
        rig.write(
            "UPSERT type::record('sb_item', $item_id) SET item_id = $item_id, hash = $hash, hidden_everywhere = false, removed = false, rev = 1 RETURN NONE;",
            json!({"item_id": item_id, "hash": hash}),
        );
        managed.push((*item_id, *bytes, home, library_row(&rig, item_id)));
    }

    call(
        &host,
        "sourcebook.note.set",
        json!({"item_id": "sharded", "text": "keep this note", "expected_rev": 0}),
        Some(&op()),
    )
    .unwrap();
    let original_status = host.data_dir_status();
    let original_last = host.journal().unwrap().last();
    let conflicting_picture = conflicting_root.join(&managed[1].2);
    write_picture(&conflicting_picture, b"other bytes");
    let failure = host.data_dir_set(&conflicting_root.to_string_lossy(), false);
    assert!(
        failure.is_err(),
        "existing different bytes must stop the move"
    );
    assert_eq!(fs::read(conflicting_picture).unwrap(), b"other bytes");
    assert_eq!(
        host.data_dir_status().current_dir,
        original_status.current_dir
    );
    assert_eq!(host.journal().unwrap().last(), original_last);
    for (item_id, bytes, home, before) in &managed {
        assert_eq!(&library_row(&rig, item_id), before);
        assert_eq!(fs::read(old_root.join(home)).unwrap(), *bytes);
    }

    // A still analysis step holds this guard; the move must refuse and change nothing.
    let step = host.enter_command().unwrap();
    let refused = host.data_dir_set(&new_root.to_string_lossy(), true).unwrap_err();
    assert!(refused.message.contains("pause it first"), "{}", refused.message);
    assert_eq!(host.data_dir_status().current_dir, original_status.current_dir);
    for (item_id, _, _, before) in &managed {
        assert_eq!(&library_row(&rig, item_id), before);
    }
    drop(step);

    let moved = host
        .data_dir_set(&new_root.to_string_lossy(), true)
        .unwrap();
    assert!(moved.saves_enabled);
    assert_eq!(moved.store_id, original_status.store_id);
    assert_eq!(host.journal().unwrap().last(), original_last);
    let journal_root = new_root.join("safety_copy").canonicalize().unwrap();
    assert_eq!(
        host.journal()
            .unwrap()
            .config()
            .primary_dir
            .canonicalize()
            .unwrap(),
        journal_root
    );
    let assert_paths = || {
        assert_eq!(library_row(&rig, "unrelated"), unrelated_before);
        for (item_id, bytes, home, before) in &managed {
            let new_path = new_root.join(home);
            assert_eq!(fs::read(&new_path).unwrap(), *bytes);
            assert_eq!(fs::read(old_root.join(home)).unwrap(), *bytes);
            let mut expected = before.clone();
            expected["media_path"] = json!(new_path.canonicalize().unwrap());
            assert_eq!(library_row(&rig, item_id), expected);
        }
    };
    assert_paths();

    host.shutdown(Duration::from_secs(2));
    // Simulate exit after the database commit, before replacing the local setting.
    let marker = rig.sql("RETURN sb_meta:store.storage_switch;", json!({}))[0].clone();
    assert!(marker.as_str().unwrap().starts_with("move_"));
    fs::write(
        rig.paths.config_dir().join("sourcebook_move.pending"),
        json!([marker, moved.current_dir]).to_string(),
    )
    .unwrap();
    fs::write(rig.paths.config_dir().join("sourcebook_data_dir.txt"), "").unwrap();
    let (reopened, report) = rig.host();
    assert!(!rig
        .paths
        .config_dir()
        .join("sourcebook_move.pending")
        .exists());
    assert!(report.saves_enabled, "{report:?}");
    assert_eq!(reopened.data_dir_status().binding, "bound");
    assert_eq!(reopened.data_dir_status().current_dir, moved.current_dir);
    assert_eq!(
        reopened
            .journal()
            .unwrap()
            .config()
            .primary_dir
            .canonicalize()
            .unwrap(),
        journal_root
    );
    assert_paths();
    reopened.shutdown(Duration::from_secs(2));
}
