//! Resource-only measurement of the pinned host-owned key path. No media or labels.
use cui_sort_core::{Session, INDEX_FILE};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{fs, time::Instant};

#[test]
fn wp0391_sorter_corrupt_index_refuses_then_reopens_exact_backup() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source");
    let output = temp.path().join("output");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&output).unwrap();
    let open = || Session::open_with_buckets(&source, &output, "gallery", true, Some(vec![]));
    let keys = vec!["a".repeat(64), "b".repeat(64)];
    let mut session = open().unwrap();
    session.sync_decision_keys(&keys).unwrap();
    let index = session.batch_dir().join(INDEX_FILE);
    let before = fs::read(&index).unwrap();
    drop(session);
    let truncated = &before[..before.len() / 2];
    fs::write(&index, truncated).unwrap();
    assert!(open().is_err());
    assert_eq!(fs::read(&index).unwrap(), truncated);
    fs::write(&index, &before).unwrap();
    let recovered = open().unwrap();
    assert_eq!(fs::read(&index).unwrap(), before);
    let rows = &recovered.index().entries;
    assert_eq!(rows.len(), 2);
    assert!(rows
        .iter()
        .zip(&keys)
        .all(|(row, key)| !row.missing && &row.key == key));
}

#[test]
#[ignore = "writes a full disposable Sorter Core index, run explicitly in release mode"]
fn wp0391_sorter_sync_and_reopen() {
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../build_target/tool_artifacts/wp_runs/WP-0391/sorter");
    fs::create_dir_all(&base).unwrap();
    let temp = tempfile::tempdir_in(base).unwrap();
    let source = temp.path().join("source");
    let output = temp.path().join("output");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&output).unwrap();
    let open =
        || Session::open_with_buckets(&source, &output, "gallery", true, Some(vec![])).unwrap();
    let mut keys = Vec::new();
    let mut previous: Vec<(String, u32)> = Vec::new();
    for total in [5_000, 50_000, 500_000, 520_000] {
        let added = total - keys.len();
        keys.extend(
            (keys.len()..total)
                .map(|id| format!("{:x}", Sha256::digest(format!("wp0391-sorter-{id}")))),
        );
        let mut session = open();
        let started = Instant::now();
        session.sync_decision_keys(&keys).unwrap();
        let sync_us = started.elapsed().as_micros();
        let bytes = fs::metadata(session.batch_dir().join(INDEX_FILE))
            .unwrap()
            .len();
        drop(session);
        let started = Instant::now();
        let mut reopened = open();
        let reopen_us = started.elapsed().as_micros();
        let entries = &reopened.index().entries;
        assert_eq!(entries.len(), keys.len());
        assert!(entries
            .iter()
            .all(|row| !row.missing && row.rel_path.is_empty()));
        assert!(entries
            .iter()
            .zip(&previous)
            .all(|(row, prior)| (&row.key, row.seq) == (&prior.0, prior.1)));
        let mut expected = keys.iter().collect::<Vec<_>>();
        let mut actual = entries.iter().map(|row| &row.key).collect::<Vec<_>>();
        actual.sort_unstable();
        expected.sort_unstable();
        assert!(
            actual == expected,
            "key set changed after reopening {total} keys"
        );
        previous = entries
            .iter()
            .map(|row| (row.key.clone(), row.seq))
            .collect();
        let started = Instant::now();
        reopened.sync_decision_keys(&keys).unwrap();
        let unchanged_us = started.elapsed().as_micros();
        drop(reopened);
        let final_state = open();
        let rows = &final_state.index().entries;
        assert_eq!(rows.len(), total);
        assert!(rows
            .iter()
            .zip(&previous)
            .all(|(row, (key, seq))| !row.missing && (&row.key, row.seq) == (key, *seq)));
        println!(
            "{}",
            json!({
                "component": "sorter_synthetic_keys", "originals": 0, "total": total,
                "added": added, "index_bytes": bytes, "sync_us": sync_us, "reopen_us": reopen_us,
                "unchanged_sync_us": unchanged_us, "verified_entries": rows.len()
            })
        );
    }
}
