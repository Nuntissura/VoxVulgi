//! WP-0354: NAS library behaviour against a real SurrealDB store.
//!
//! These replace the SQLite-era library NAS, alias, historical-MP4 and root-rebind tests that
//! were dropped with the SQLite functions they called. `SurrealTrial` is an HTTP client of a
//! running server, so the test starts the pinned `surreal.exe` on a temporary profile; it is
//! `#[ignore]`d like the other server-backed tests and runs with:
//!
//! `cargo test --lib surreal_nas_store_tests -- --ignored --nocapture`
//!
//! No path outside the temporary directory is written. The one network name used,
//! `vv-unreachable.invalid`, cannot resolve (RFC 2606) and stands for a NAS that is switched off.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::library::{invalidate_media_path_observation_memory, resolve_media_path};
use crate::paths::AppPaths;
use crate::root_rebind::{load_root_aliases, ALIAS_TARGET_CACHE_TTL};
use crate::surreal_desktop_runtime::{DesktopSurrealRuntime, NativeProfileSeed};
use crate::surreal_trial::SurrealTrial;

fn pinned_server() -> PathBuf {
    std::env::var_os("VOXVULGI_SURREALDB_EXE").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../desktop/src-tauri/runtime/surrealdb/surreal.exe"),
        PathBuf::from,
    )
}

/// The path text a user or the old desktop stored: no `\\?\` prefix.
fn plain(path: &Path) -> String {
    let text = path.to_string_lossy();
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
}

fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn rows(store: &SurrealTrial, sql: &str) -> Value {
    store.query(sql, json!({})).unwrap().remove(0)
}

/// Every library row with every field, in key order: the byte-identity witness.
fn library_rows(store: &SurrealTrial) -> String {
    serde_json::to_string(&rows(store, "SELECT * FROM library_item ORDER BY vv_id;")).unwrap()
}

/// Stored path, container and status of every library row, in key order.
fn library_paths(store: &SurrealTrial) -> Vec<(String, String, String, String)> {
    rows(store, "SELECT vv_id, media_path, container, file_status FROM library_item ORDER BY vv_id;")
        .as_array().unwrap().iter().map(|row| (
            row["vv_id"].as_str().unwrap().to_owned(), row["media_path"].as_str().unwrap().to_owned(),
            row["container"].as_str().unwrap().to_owned(), row["file_status"].as_str().unwrap().to_owned(),
        )).collect()
}

fn insert_item(store: &SurrealTrial, id: &str, media_path: &str, container: &str, source_uri: &str) {
    store.query(
        "CREATE type::record('library_item', $id) CONTENT $item RETURN NONE;",
        json!({"id": id, "item": {
            "vv_id": id, "created_at_ms": 1_700_000_000_000_i64, "source_type": "download", "source_uri": source_uri,
            "title": format!("Title {id}"), "media_path": media_path, "duration_ms": 1000, "width": 16, "height": 16,
            "container": container, "video_codec": "h264", "audio_codec": "aac", "thumbnail_path": null,
            "file_status": "available", "library_id": "default",
        }}),
    ).unwrap();
}

/// Names of the files and folders directly inside the profile's `config` folder.
fn config_entries(paths: &AppPaths) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(paths.config_dir()).unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

fn scenario(store: &SurrealTrial, paths: &AppPaths, root: &Path) {
    let old_root = root.join("old_root");
    let new_root = root.join("new_root");
    let old_text = plain(&old_root);
    for (name, bytes) in [("a.mp4", &b"historical mp4 a"[..]), ("b.mp4", b"historical mp4 b, verbatim"), ("c.mkv", b"managed mkv c")] {
        write(&old_root.join("Channel").join(name), bytes);
        write(&new_root.join("Channel").join(name), bytes);
    }
    // Stored forms as they exist in a migrated library: plain, and verbatim with other casing.
    let stored_a = format!(r"{old_text}\Channel\a.mp4");
    let stored_b = format!(r"\\?\{}\channel\B.MP4", old_text.to_uppercase());
    let stored_c = format!(r"{old_text}\Channel\c.mkv");
    let stored_u = r"\\vv-unreachable.invalid\share\videos\u.mp4".to_owned();
    insert_item(store, "item-a", &stored_a, "mp4", "https://example.test/a");
    insert_item(store, "item-b", &stored_b, "mp4", "https://example.test/b");
    insert_item(store, "item-c", &stored_c, "mkv", "https://example.test/c");
    insert_item(store, "item-u", &stored_u, "mp4", "https://example.test/u");
    store.query("UPDATE video_library SET root_path = $root WHERE kind = 'default' RETURN NONE;", json!({"root": old_text})).unwrap();
    let before_rows = library_rows(store);
    let before_paths = library_paths(store);
    let config_before = config_entries(paths);
    assert!(!paths.root_aliases_config_path().exists());

    // 1. A network record the question did not name is refused before anything is asked of its host.
    let receipt = store.desktop_delete_library_files(paths, &["item-u".into()], "permanent", &[]).unwrap();
    assert_eq!((receipt.deleted, receipt.failed), (0, 1));
    assert_eq!(receipt.results[0].outcome, "network_delete_not_confirmed", "{:?}", receipt.results[0].message);
    assert_eq!(library_rows(store), before_rows);
    //    A confirmed one on a storage host that does not answer is refused within the probe bounds
    //    and the row stays available with its stored path.
    let started = Instant::now();
    let receipt = store.desktop_delete_library_files(paths, &["item-u".into()], "permanent", &["item-u".into()]).unwrap();
    let elapsed = started.elapsed();
    assert_eq!((receipt.deleted, receipt.failed), (0, 1), "{:?}", receipt.results[0].message);
    let message = &receipt.results[0].message;
    assert!(message.contains("not marked deleted") || message.contains("nothing was deleted"), "{message}");
    assert!(elapsed < Duration::from_secs(8), "an unreachable host must not pin the command: {elapsed:?}");
    assert_eq!(library_rows(store), before_rows, "a refused delete must leave every row untouched");
    eprintln!("unreachable-host delete refused in {elapsed:?}: {message}");

    // 2. Download preflight reads an observation by the hashed path key the transfer wrote.
    let observed_path = r"\\vv-unreachable.invalid\share\videos\observed.mp4";
    let youtube_url = "https://www.youtube.com/watch?v=AAAAAAAAAAA";
    insert_item(store, "item-o", observed_path, "mp4", youtube_url);
    let key = hex::encode(Sha256::digest(serde_json::to_vec(&[["str", observed_path]]).unwrap()));
    let now = crate::surreal_trial_work_store::now_ms();
    store.query(
        "CREATE type::record('media_availability_observation', $key) CONTENT $row RETURN NONE;",
        json!({"key": key, "row": {
            "path": observed_path, "state": "present", "observed_at_ms": now - 1_000, "source": "fresh_probe",
            "duration_ms": 12, "next_refresh_at_ms": now + 3_600_000, "invalidated_at_ms": null,
        }}),
    ).unwrap();
    invalidate_media_path_observation_memory(observed_path);
    let started = Instant::now();
    let preflight = store.desktop_download_preflight(paths, &[youtube_url.to_owned()]).unwrap();
    assert_eq!(preflight[0].library_item_id.as_deref(), Some("item-o"));
    assert_eq!(preflight[0].status, "present", "the stored observation must be found, not replaced by a probe");
    assert_eq!(preflight[0].observation_source.as_deref(), Some("fresh_probe"));
    assert!(started.elapsed() < Duration::from_millis(1_400), "a current observation needs no storage probe");
    store.query("DELETE type::record('library_item', 'item-o') RETURN NONE; DELETE type::record('media_availability_observation', $key) RETURN NONE;", json!({"key": key})).unwrap();
    assert_eq!(library_rows(store), before_rows);

    // 3. Root rebind prepare: nothing but the receipt and its backups is written.
    let cancellation = AtomicBool::new(false);
    let prepared = store.desktop_root_rebind_prepare(paths, &old_text, &new_root, &[], &cancellation).unwrap();
    let receipt_id = prepared.receipt.id.clone();
    assert_eq!(prepared.receipt.status, "prepared");
    assert_eq!(library_rows(store), before_rows);
    assert!(load_root_aliases(paths).unwrap().aliases.is_empty(), "prepare must not publish an alias");
    assert!(prepared.receipt.affected_rows.iter().all(|change| change.surface != "library_item"),
        "library rows are never part of a rebind: {:?}", prepared.receipt.affected_rows);

    // 4. Apply: stored media paths stay byte-identical; the alias file gains exactly one alias.
    let applied = store.desktop_root_rebind_apply(paths, &receipt_id, &cancellation).unwrap();
    assert_eq!(applied.receipt.status, "applied");
    assert_eq!(library_rows(store), before_rows, "apply must not rewrite any library row");
    let aliases = load_root_aliases(paths).unwrap().aliases;
    assert_eq!(aliases.len(), 1);
    assert_eq!((aliases[0].from_root.as_str(), aliases[0].to_root.as_str(), aliases[0].status.as_str()),
        (old_text.as_str(), new_root.to_string_lossy().as_ref(), "active"));
    let library_root = rows(store, "SELECT VALUE root_path FROM video_library WHERE kind = 'default';");
    assert_eq!(library_root, json!([new_root.to_string_lossy()]));
    let added: Vec<_> = config_entries(paths).into_iter().filter(|name| !config_before.contains(name)).collect();
    assert_eq!(added, ["root_aliases.json", "root_rebind_backups", "root_rebind_receipts"],
        "apply may add only the alias file beside its receipt and backup folders");
    assert!(!paths.config_dir().join("feature_storage_roots.json").exists());

    // 5. The alias resolves both historical spellings, plain and verbatim, to the current root.
    std::thread::sleep(ALIAS_TARGET_CACHE_TTL + Duration::from_millis(300));
    assert_eq!(resolve_media_path(paths, &stored_a).unwrap(), new_root.join("Channel").join("a.mp4"));
    let resolved_b = resolve_media_path(paths, &stored_b).unwrap();
    assert!(resolved_b.starts_with(&new_root) && resolved_b.is_file(), "{}", resolved_b.display());
    let item_b = store.desktop_get_library_item("item-b").unwrap();
    assert_eq!((item_b.media_path.as_str(), item_b.container.as_deref(), item_b.file_status.as_str()),
        (stored_b.as_str(), Some("mp4"), "available"), "a historical MP4 stays a valid library item as stored");

    // 5b. Download preflight probes through the active alias: the file exists only under the
    //     current root, and the result is stored under the row's stored path.
    fs::remove_file(old_root.join("Channel").join("b.mp4")).unwrap();
    invalidate_media_path_observation_memory(&stored_b);
    let preflight = store.desktop_download_preflight(paths, &["https://example.test/b".to_owned()]).unwrap();
    assert_eq!(preflight[0].library_item_id.as_deref(), Some("item-b"));
    assert_eq!(preflight[0].status, "present", "the preflight must probe the alias target, not the stored location");
    let stored = observation(store, &stored_b);
    assert_eq!((stored["path"].as_str(), stored["state"].as_str()), (Some(stored_b.as_str()), Some("present")));

    // 6. Delete through the alias: the file under the current root goes, the old tree and the
    //    row's stored path and container stay.
    let receipt = store.desktop_delete_library_files(paths, &["item-a".into()], "permanent", &[]).unwrap();
    assert_eq!((receipt.deleted, receipt.failed), (1, 0), "{:?}", receipt.results[0].message);
    assert!(!new_root.join("Channel").join("a.mp4").exists());
    assert!(old_root.join("Channel").join("a.mp4").is_file(), "the historical tree is never touched");
    let item_a = store.desktop_get_library_item("item-a").unwrap();
    assert_eq!((item_a.media_path.as_str(), item_a.container.as_deref(), item_a.file_status.as_str()),
        (stored_a.as_str(), Some("mp4"), "operator_deleted"));
    // The delete invalidates the availability observation of the stored path, so no reader
    // keeps showing the file as present.
    let invalidated = rows(store, "SELECT VALUE path FROM media_availability_observation WHERE invalidated_at_ms != NONE AND invalidated_at_ms != NULL;");
    assert!(invalidated.as_array().unwrap().contains(&json!(stored_a)), "{invalidated}");
    // The delete stored its own probe result under the hashed key before it removed the file,
    // and the invalidation marked that same row: one row for the path, keyed, invalidated.
    let keyed = observation(store, &stored_a);
    assert_eq!(keyed["path"].as_str(), Some(stored_a.as_str()));
    assert!(keyed["invalidated_at_ms"].as_i64().is_some(), "{keyed}");
    let all = rows(store, "SELECT VALUE path FROM media_availability_observation;");
    assert_eq!(all.as_array().unwrap().iter().filter(|path| **path == json!(stored_a)).count(), 1, "{all}");

    // 7. The alias target stops answering: reads fall back to the stored path, a delete is refused.
    let parked = root.join("new_root_offline");
    fs::rename(&new_root, &parked).unwrap();
    std::thread::sleep(ALIAS_TARGET_CACHE_TTL + Duration::from_millis(300));
    assert_eq!(plain(&resolve_media_path(paths, &stored_c).unwrap()), stored_c);
    let started = Instant::now();
    let receipt = store.desktop_delete_library_files(paths, &["item-c".into()], "permanent", &[]).unwrap();
    assert_eq!((receipt.deleted, receipt.failed), (0, 1));
    assert!(receipt.results[0].message.contains("alias"), "{}", receipt.results[0].message);
    assert!(started.elapsed() < Duration::from_secs(8));
    assert!(old_root.join("Channel").join("c.mkv").is_file() && parked.join("Channel").join("c.mkv").is_file());
    assert_eq!(store.desktop_get_library_item("item-c").unwrap().file_status, "available");
    fs::rename(&parked, &new_root).unwrap();
    std::thread::sleep(ALIAS_TARGET_CACHE_TTL + Duration::from_millis(300));

    // 8. Rollback: the alias is gone, the library root is back, stored paths never changed.
    let rolled_back = store.desktop_root_rebind_rollback(paths, &receipt_id).unwrap();
    assert_eq!(rolled_back.receipt.status, "rolled_back");
    assert!(load_root_aliases(paths).unwrap().aliases.iter().all(|alias| alias.status != "active"));
    assert_eq!(rows(store, "SELECT VALUE root_path FROM video_library WHERE kind = 'default';"), json!([old_text]));
    let after_paths = library_paths(store);
    assert_eq!(after_paths.len(), before_paths.len());
    for (before, after) in before_paths.iter().zip(&after_paths) {
        assert_eq!((&before.0, &before.1, &before.2), (&after.0, &after.1, &after.2), "stored path and container are byte-identical");
    }
    assert_eq!(after_paths.iter().map(|row| row.3.as_str()).collect::<Vec<_>>(),
        ["operator_deleted", "available", "available", "available"]);
    assert_eq!(plain(&resolve_media_path(paths, &stored_b).unwrap()).to_lowercase(), stored_b[4..].to_lowercase());
}

/// The stored observation of `path`, read by its hashed key.
fn observation(store: &SurrealTrial, path: &str) -> Value {
    store.query(
        "SELECT * FROM ONLY type::record('media_availability_observation', $key);",
        json!({"key": crate::surreal_media_observation::media_observation_key(path)}),
    ).unwrap().remove(0)
}

/// Drops only the 30 s in-process entry, leaving the stored row current.
fn forget_in_process(path: &str) {
    crate::library::media_path_observations().lock().unwrap().remove(path);
}

/// R2: probe results are stored like the SQLite library stored them.
fn observation_scenario(store: &SurrealTrial, paths: &AppPaths, root: &Path) {
    use crate::library::MediaPathObservation;
    use crate::surreal_media_observation::{MediaProbeStart, ObservedMediaPath};
    let library = root.join("library");
    let present = plain(&library.join("Channel").join("present.mkv"));
    let missing = plain(&library.join("Channel").join("missing.mkv"));
    let unreachable = r"\\vv-unreachable.invalid\share\videos\gone.mkv".to_owned();
    write(Path::new(&present), b"media");
    insert_item(store, "item-p", &present, "mkv", "https://example.test/p");
    insert_item(store, "item-m", &missing, "mkv", "https://example.test/m");
    assert_eq!(rows(store, "SELECT VALUE path FROM media_availability_observation;"), json!([]));

    // 1. A fresh probe stores what it observed with the SQLite refresh times.
    assert_eq!(store.observe_media_path_fresh(paths, &present), MediaPathObservation::Present);
    assert_eq!(store.observe_media_path_fresh(paths, &missing), MediaPathObservation::Missing);
    let started = Instant::now();
    let silent = store.observe_media_path_fresh(paths, &unreachable);
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    // A host name that does not resolve answers the existence check at once with "no such file"
    // on Windows; a host that hangs gives slow, one that refuses gives unreachable.
    assert_ne!(silent, MediaPathObservation::Present);
    for (path, state, refresh) in [(&present, "present", 3_600_000), (&missing, "missing", 120_000)] {
        let row = observation(store, path);
        assert_eq!((row["path"].as_str(), row["state"].as_str(), row["source"].as_str()),
            (Some(path.as_str()), Some(state), Some("fresh_probe")), "{row}");
        assert_eq!(row["next_refresh_at_ms"].as_i64().unwrap() - row["observed_at_ms"].as_i64().unwrap(), refresh);
        assert!(row["invalidated_at_ms"].is_null() && row["duration_ms"].as_i64().is_some(), "{row}");
    }
    let row = observation(store, &unreachable);
    let (state, refresh) = match silent {
        MediaPathObservation::Slow => ("slow", 15_000),
        MediaPathObservation::Unreachable => ("unreachable", 30_000),
        _ => ("missing", 120_000),
    };
    assert_eq!(row["state"].as_str(), Some(state), "{row}");
    assert_eq!(row["next_refresh_at_ms"].as_i64().unwrap() - row["observed_at_ms"].as_i64().unwrap(), refresh);
    let count = |store: &SurrealTrial| rows(store, "SELECT VALUE path FROM media_availability_observation;").as_array().unwrap().len();
    assert_eq!(count(store), 3);

    // 2. The file comes back out of band; the next trigger replaces the row in place.
    write(Path::new(&missing), b"restored");
    std::thread::sleep(Duration::from_millis(5));
    assert_eq!(store.observe_media_path_fresh(paths, &missing), MediaPathObservation::Present);
    assert_eq!(observation(store, &missing)["state"].as_str(), Some("present"));
    assert_eq!(count(store), 3);

    // 3. The download preflight stores what it probed and then answers from the stored row:
    //    the file is removed out of band and the second preflight still reports the stored state.
    let preflight_file = plain(&library.join("Channel").join("preflight.mkv"));
    write(Path::new(&preflight_file), b"media");
    insert_item(store, "item-f", &preflight_file, "mkv", "https://example.test/f");
    let url = ["https://example.test/f".to_owned()];
    let first = store.desktop_download_preflight(paths, &url).unwrap();
    assert_eq!((first[0].library_item_id.as_deref(), first[0].status.as_str()), (Some("item-f"), "present"));
    assert_eq!(observation(store, &preflight_file)["state"].as_str(), Some("present"));
    fs::remove_file(&preflight_file).unwrap();
    forget_in_process(&preflight_file);
    let second = store.desktop_download_preflight(paths, &url).unwrap();
    assert_eq!(second[0].status, "present", "a current stored observation is used without a new probe");
    assert_eq!(second[0].observation_source.as_deref(), Some("fresh_probe"));

    // 4. A probe that an invalidation overtook is not stored: by its generation in this process,
    //    and by the row's invalidation time in the store.
    let overtaken = MediaProbeStart::begin(&present);
    store.query(
        "UPDATE type::record('media_availability_observation', $key) SET invalidated_at_ms = $now, next_refresh_at_ms = 0 RETURN NONE;",
        json!({"key": crate::surreal_media_observation::media_observation_key(&present), "now": crate::surreal_trial_work_store::now_ms()}),
    ).unwrap();
    invalidate_media_path_observation_memory(&present);
    assert_eq!(store.commit_media_observations(&[ObservedMediaPath::finish(&present, MediaPathObservation::Present, overtaken)]), 0);
    let stale_in_store = MediaProbeStart::begin(&present).backdated(60_000);
    assert_eq!(store.commit_media_observations(&[ObservedMediaPath::finish(&present, MediaPathObservation::Present, stale_in_store)]), 0);
    assert!(observation(store, &present)["invalidated_at_ms"].as_i64().is_some(), "an overtaken probe must not clear the invalidation");
    std::thread::sleep(Duration::from_millis(5));
    assert_eq!(store.observe_media_path_fresh(paths, &present), MediaPathObservation::Present);
    let row = observation(store, &present);
    assert!(row["invalidated_at_ms"].is_null() && row["state"] == "present", "{row}");

    // 5. Stored library paths were never rewritten by any of this.
    assert_eq!(library_paths(store).iter().map(|row| row.1.clone()).collect::<Vec<_>>(),
        [preflight_file.clone(), missing.clone(), present.clone()]);
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0354_probe_results_are_stored_on_the_surrealdb_store() {
    let cli = pinned_server();
    assert!(cli.is_file(), "pinned SurrealDB server missing: {}", cli.display());
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let profile = root.join("profile");
    fs::create_dir_all(profile.join("config")).unwrap();
    let paths = AppPaths::installed(profile.clone(), root.join("local").join("runtime"), "0.0.0").unwrap();
    let mut runtime = DesktopSurrealRuntime::start_installed_with_migration(
        &profile, &cli,
        || NativeProfileSeed::for_paths(&paths),
        |_, _| Err("a new profile must not run the SQLite migration".into()),
    ).unwrap();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| observation_scenario(runtime.store(), &paths, &root)));
    runtime.shutdown().unwrap();
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0354_nas_alias_historical_mp4_and_root_rebind_on_the_surrealdb_store() {
    let cli = pinned_server();
    assert!(cli.is_file(), "pinned SurrealDB server missing: {}", cli.display());
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let profile = root.join("profile");
    fs::create_dir_all(profile.join("config")).unwrap();
    // The installed layout: the runtime lives outside the profile, so library files are the
    // library's own files, not worker output of a copy.
    let paths = AppPaths::installed(profile.clone(), root.join("local").join("runtime"), "0.0.0").unwrap();
    let started = Instant::now();
    let mut runtime = DesktopSurrealRuntime::start_installed_with_migration(
        &profile, &cli,
        || NativeProfileSeed::for_paths(&paths),
        |_, _| Err("a new profile must not run the SQLite migration".into()),
    ).unwrap();
    eprintln!("native store ready in {:?}", started.elapsed());
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| scenario(runtime.store(), &paths, &root)));
    runtime.shutdown().unwrap();
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}
