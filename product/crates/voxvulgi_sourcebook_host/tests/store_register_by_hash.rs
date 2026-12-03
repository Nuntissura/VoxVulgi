//! WP-0359 register-by-hash on the pinned server (A21).

mod store_harness;

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::json;
use sha2::{Digest, Sha256};
use store_harness::{call, Rig};
use voxvulgi_sourcebook_host::{register_by_hash, RegisterFile, RegisterOutcome};

fn file(rig: &Rig, name: &str, bytes: &[u8]) -> RegisterFile {
    let dir = rig.paths.base_dir.join("sourcebook_files");
    std::fs::create_dir_all(&dir).unwrap();
    let path: PathBuf = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    RegisterFile { path, sha256: hex::encode(Sha256::digest(bytes)), size: bytes.len() as u64 }
}

fn counts(rig: &Rig) -> (u64, u64) {
    let rows = rig.sql("SELECT count() FROM library_item GROUP ALL; SELECT count() FROM localization_workspace_item GROUP ALL;", json!({}));
    let n = |v: &serde_json::Value| v[0]["count"].as_u64().unwrap_or(0);
    (n(&rows[0]), n(&rows[1]))
}

fn id_of(outcome: &RegisterOutcome) -> &str {
    match outcome {
        RegisterOutcome::Known { item_id } | RegisterOutcome::Linked { item_id } | RegisterOutcome::Registered { item_id } => item_id,
        RegisterOutcome::Failed { path, error } => panic!("{} failed: {error:?}", path.display()),
    }
}

#[test]
fn wp0359_register_by_hash_known_linked_registered_rerun_zero() {
    let rig = Rig::memory("register");
    let (host, _) = rig.host();
    let files: Vec<RegisterFile> = (0..20).map(|i| file(&rig, &format!("{i:02}.jpg"), format!("picture bytes {i}").as_bytes())).collect();
    // One file already in the library by path (imported the ordinary way, no hash yet).
    let linked_job = rig.store.desktop_import_local_file(&rig.paths, &files[0].path.to_string_lossy(), false, false).unwrap();
    let linked_id = linked_job.item_id.unwrap();
    let (items_before, workspace_before) = counts(&rig);
    let first = register_by_hash(&host, &rig.store, &rig.paths, &files);
    assert!(matches!(&first[0], RegisterOutcome::Linked { item_id } if *item_id == linked_id), "{:?}", first[0]);
    for outcome in &first[1..] {
        assert!(matches!(outcome, RegisterOutcome::Registered { .. }), "{outcome:?}");
    }
    let (items_after, workspace_after) = counts(&rig);
    assert_eq!(items_after - items_before, 19);
    assert_eq!(workspace_after, workspace_before, "no Localization workspace rows");
    // Every hash write has an item.hash journal line; the hash is on sb_item.
    let row = rig.sql("SELECT VALUE hash FROM ONLY type::record('sb_item', $id);", json!({"id": linked_id}));
    assert_eq!(row[0], json!(files[0].sha256));
    let journal = host.journal().unwrap();
    let hashes = journal.lines_after(0, u64::MAX).unwrap().into_iter().filter(|l| l.kind == voxvulgi_kernel::EntryKind::ItemHash).count();
    assert_eq!(hashes, 20);
    // A rerun of the 20 files: all Known, no new library item, no workspace row, no new line.
    let last = journal.last().unwrap().seq;
    let again = register_by_hash(&host, &rig.store, &rig.paths, &files);
    for (outcome, before) in again.iter().zip(&first) {
        assert!(matches!(outcome, RegisterOutcome::Known { .. }), "{outcome:?}");
        assert_eq!(id_of(outcome), id_of(before));
    }
    assert_eq!(counts(&rig), (items_after, workspace_after));
    assert_eq!(journal.last().unwrap().seq, last);
    // A wrong size or hash text fails that file only.
    let mut bad = file(&rig, "bad.jpg", b"bad");
    bad.size = 99;
    assert!(matches!(&register_by_hash(&host, &rig.store, &rig.paths, &[bad])[0], RegisterOutcome::Failed { .. }));
    let verify = call(&host, "sourcebook.journal.verify", json!({}), None).unwrap();
    assert_eq!(verify["equal"], true, "{verify}");
}

#[test]
fn wp0359_register_by_hash_single_flight() {
    let rig = Rig::memory("register_flight");
    let (host, _) = rig.host();
    let one = file(&rig, "same.png", b"the same bytes");
    let (items_before, _) = counts(&rig);
    let rig = Arc::new(rig);
    let threads: Vec<_> = (0..2).map(|_| {
        let (host, rig) = (Arc::clone(&host), Arc::clone(&rig));
        let copy = RegisterFile { path: one.path.clone(), sha256: one.sha256.clone(), size: one.size };
        std::thread::spawn(move || register_by_hash(&host, &rig.store, &rig.paths, &[copy]).remove(0))
    }).collect();
    let outcomes: Vec<RegisterOutcome> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    assert_eq!(id_of(&outcomes[0]), id_of(&outcomes[1]));
    let registered = outcomes.iter().filter(|o| matches!(o, RegisterOutcome::Registered { .. })).count();
    let known = outcomes.iter().filter(|o| matches!(o, RegisterOutcome::Known { .. })).count();
    assert_eq!((registered, known), (1, 1), "{outcomes:?}");
    assert_eq!(counts(&rig).0 - items_before, 1, "the same bytes are registered once");
}
