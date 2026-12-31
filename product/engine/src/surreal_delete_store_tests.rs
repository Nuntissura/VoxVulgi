//! WP-0354 K13 H1, L3, L4, M6: what a delete may touch. The store tests of the retry rules run them.

use super::*;
use crate::surreal_desktop_library::{storage_for_test, StorageKind};

fn record(store: &SurrealTrial, id: &str, number: usize, path: &Path) {
    library_file(store, id, &format!("https://www.youtube.com/watch?v=k13video{number:03}"), path);
}

fn written(folder: &Path, name: &str) -> std::path::PathBuf {
    std::fs::create_dir_all(folder).unwrap();
    let path = folder.join(name);
    std::fs::write(&path, b"media").unwrap();
    path
}

fn outcomes(receipt: &crate::library::LibraryFileDeleteReceipt) -> Vec<&str> {
    receipt.results.iter().map(|result| result.outcome.as_str()).collect()
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn wp0396_delete_preview_groups_aliases_and_preserves_a_poster() {
    use crate::library::{clear_thumbnail_cache, thumbnail_cache_path, LibraryFileDeleteStorage};

    with_store(|store, paths, root| {
        prepare(store);
        retries_ready(store, paths);
        let media = root.join("media");
        let file = written(&media, "Shared.mkv");
        let restored_candidate = "https://www.youtube.com/watch?v=k13video001";
        crate::surreal_desktop_library::drive_for_test(b'P', r"\\wp0396-old-host\archive");
        let aliases = crate::root_rebind::RootAliasesConfig { schema_version: 1, aliases: vec![crate::root_rebind::RootAliasRecord {
            id: "archive_test".into(), from_root: r"\\wp0396-old-host\archive\wp0396_old_root".into(), to_root: media.to_string_lossy().into_owned(),
            verified_at_ms: 1, status: "active".into(), receipt_path: String::new(),
        }] };
        std::fs::write(paths.root_aliases_config_path(), serde_json::to_vec(&aliases).unwrap()).unwrap();
        record(store, "primary", 1, Path::new(r"P:\wp0396_old_root\Shared.mkv"));
        library_file(store, "shared", "", &file);
        let duplicate = written(&media, "other_copy.mkv");
        library_file(store, "copy", "https://youtu.be/k13video001", &duplicate);
        storage_for_test(&media, StorageKind::Network);
        let source = subscription(store, paths, Provider::Youtube, "first_owner");
        store.query("CREATE media_source_membership SET service='youtube', media_id='k13video001',
            source_subscription_id=$source RETURN NONE;", json!({"source":source})).unwrap();
        let private_file = written(&root.join("private"), "local.mkv");
        library_file(store, "private", "", &private_file);

        let plan = store.desktop_library_delete_plan(paths, &["primary".into(), "shared".into(), "private".into()]).unwrap();
        assert_eq!((plan.files.len(), plan.known_bytes), (2, 10), "{plan:?}");
        let shared = &plan.files[0];
        assert_eq!(shared.storage, LibraryFileDeleteStorage::Network);
        assert_eq!(shared.bytes, Some(5));
        assert!(shared.file_identity.is_some());
        assert_eq!(shared.affected_item_ids, ["primary", "shared"]);
        assert_eq!(shared.selected_item_ids, ["primary", "shared"]);
        assert_eq!(shared.restorable_item_ids, ["primary"]);
        assert_eq!(shared.subscriptions[0].name, "first_owner");
        assert_eq!(shared.possible_duplicate_paths, [duplicate.to_string_lossy().into_owned()]);
        assert!(plan.files[1].restorable_item_ids.is_empty());
        assert!(file.is_file() && duplicate.is_file() && private_file.is_file());

        let ids = ["primary".into()];
        let attempt = |confirmed: &[String], files: &[_]| store.desktop_delete_library_files_with_plan(
            paths, &ids, "permanent", confirmed, Some(files),
        ).unwrap();
        assert_eq!(outcomes(&attempt(&[], &plan.files)), ["network_delete_not_confirmed"]);
        assert_eq!(status_of(store, "primary"), "available");
        let original = media.join("saved_original.mkv");
        std::fs::rename(&file, &original).unwrap();
        std::fs::write(&file, b"other").unwrap();
        assert_eq!(outcomes(&attempt(&ids, &plan.files)), ["failed"], "a different file needs confirmation even at the same size");
        assert_eq!(std::fs::read(&file).unwrap(), b"other");
        assert_eq!(status_of(store, "primary"), "available");
        std::fs::rename(&file, media.join("saved_replacement.mkv")).unwrap();
        std::fs::rename(&original, &file).unwrap();
        let plan = store.desktop_library_delete_plan(paths, &ids).unwrap();
        record(store, "late_share", 4, &file);
        assert_eq!(outcomes(&attempt(&ids, &plan.files)), ["failed"], "new shared scope requires a fresh preview");
        assert!(file.is_file());

        store.reserve_shared_delete_for_crash_test(paths, "primary");
        for id in ["primary", "shared", "late_share"] {
            assert_eq!(status_of(store, id), "delete_pending");
        }
        let restore_pending = store.desktop_manual_deleted_redownload(paths, &["late_share".into()], Some(&source)).unwrap();
        assert_eq!((restore_pending.queued, restore_pending.failed), (0, 1));
        assert!(restore_pending.results[0].message.contains("deletion to settle"));
        never_downloaded(store, paths, &source, "https://www.youtube.com/watch?v=k13video004");
        let settlement = store.reconcile_pending_deletes(paths, &mut String::new()).unwrap();
        assert_eq!((settlement.released, settlement.recorded), (1, 0), "{settlement:?}");
        for id in ["primary", "shared", "late_share"] {
            assert_eq!(status_of(store, id), "available");
        }

        let poster = thumbnail_cache_path(paths, "primary");
        std::fs::create_dir_all(poster.parent().unwrap()).unwrap();
        let bytes = [0xff, 0xd8, 0xff, 0xe0, 0xff, 0xd9];
        std::fs::write(&poster, bytes).unwrap();
        let plan = store.desktop_library_delete_plan(paths, &ids).unwrap();
        let receipt = attempt(&ids, &plan.files);
        assert_eq!(outcomes(&receipt), ["deleted"], "{:?}", receipt.results);
        assert!(!file.exists() && duplicate.is_file() && private_file.is_file());
        clear_thumbnail_cache(paths).unwrap();
        for id in ["primary", "shared", "late_share"] {
            assert_eq!(status_of(store, id), "operator_deleted");
            let poster = store.desktop_ensure_thumbnail_path(paths, id, true).unwrap().unwrap();
            assert_eq!(std::fs::read(poster).unwrap(), bytes);
        }
        never_downloaded(store, paths, &source, restored_candidate);
        let restore = store.desktop_manual_deleted_redownload(paths, &ids, Some(&source)).unwrap();
        assert_eq!((restore.queued, restore.failed), (1, 0), "{:?}", restore.results);
        assert_eq!(status_of(store, "primary"), "operator_deleted");
        assert!(store.desktop_ensure_thumbnail_path(paths, "primary", true).unwrap().is_some());

        let private_ids = ["private".into()];
        let preview = store.desktop_library_delete_plan(paths, &private_ids).unwrap();
        let receipt = store.desktop_delete_library_files_with_plan(
            paths, &private_ids, "permanent", &[], Some(&preview.files),
        ).unwrap();
        assert_eq!(outcomes(&receipt), ["deleted"], "{:?}", receipt.results);
        assert!(!private_file.exists());
        let restore = store.desktop_manual_deleted_redownload(paths, &private_ids, None).unwrap();
        assert_eq!((restore.queued, restore.failed), (0, 1));
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k13_h1_only_the_confirmed_records_are_deleted_on_network_storage() {
    with_store(|store, paths, root| {
        prepare(store);
        retries_ready(store, paths);
        let (share, unplugged, disk) = (root.join("share"), root.join("unplugged"), root.join("disk"));
        storage_for_test(&share, StorageKind::Network);
        storage_for_test(&unplugged, StorageKind::Unknown);
        let files: Vec<_> = [("net_a", &share), ("net_b", &share), ("gone_drive", &unplugged), ("local", &disk), ("moves", &disk)].into_iter()
            .enumerate().map(|(number, (id, folder))| {
                let path = written(folder, &format!("{id}.mkv"));
                record(store, id, number, &path);
                path
            }).collect();
        let [net_a, net_b, gone_drive, local, moves] = files.as_slice() else { unreachable!() };
        let ids = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>();
        let plan = store.desktop_library_delete_plan(paths, &ids(&["net_a", "net_b", "gone_drive", "local", "missing"])).unwrap();
        assert_eq!((plan.requested, plan.local), (5, 1));
        assert_eq!((plan.network, plan.unknown), (ids(&["net_a", "net_b"]), ids(&["gone_drive", "missing"])));

        // One boolean once promoted every row found on the network: only the named record may be.
        for mode in ["trash", "permanent"] {
            let receipt = store.desktop_delete_library_files(paths, &ids(&["net_b", "gone_drive"]), mode, &ids(&["net_a"])).unwrap();
            assert_eq!(outcomes(&receipt), ["network_delete_not_confirmed", "storage_location_unknown"], "{mode}: {:?}", receipt.results);
            assert!(net_b.is_file() && gone_drive.is_file(), "{mode}");
            assert_eq!((status_of(store, "net_b"), status_of(store, "gone_drive")), ("available".into(), "available".into()), "{mode}");
        }
        // Even a record that was confirmed is not deleted while its location is unknown.
        let receipt = store.desktop_delete_library_files(paths, &ids(&["gone_drive"]), "trash", &ids(&["gone_drive"])).unwrap();
        assert_eq!(outcomes(&receipt), ["storage_location_unknown"]);
        assert!(gone_drive.is_file());
        // Confirmed on the network: deleted there for good. Confirmed, but local by now: its normal mode.
        let receipt = store.desktop_delete_library_files(paths, &ids(&["net_a", "local"]), "trash", &ids(&["net_a", "local"])).unwrap();
        assert_eq!(outcomes(&receipt), ["deleted", "deleted"], "{:?}", receipt.results);
        assert!(!net_a.exists() && !net_a.with_file_name("net_a.mkv.recycled").exists(), "for good");
        assert!(!local.exists() && local.with_file_name("local.mkv.recycled").is_file(), "to the Recycle Bin");
        let method = |id: &str| one(store, "SELECT VALUE file_delete_method FROM ONLY type::record('library_item',$id);", json!({"id":id}));
        assert_eq!((method("net_a"), method("local")), (json!("permanent"), json!("trash")));
        // Local when the question was asked, on the network when it is deleted: refused, and asked again.
        let plan = store.desktop_library_delete_plan(paths, &ids(&["moves"])).unwrap();
        assert!(plan.network.is_empty() && plan.unknown.is_empty());
        storage_for_test(&disk, StorageKind::Network);
        let receipt = store.desktop_delete_library_files(paths, &ids(&["moves"]), "trash", &plan.network).unwrap();
        assert_eq!(outcomes(&receipt), ["network_delete_not_confirmed"]);
        assert!(moves.is_file());
        let again = store.desktop_library_delete_plan(paths, &ids(&["moves"])).unwrap();
        assert_eq!(again.network, ids(&["moves"]), "the next question names it");
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k13_l3_another_record_of_a_deleted_file_is_not_left_as_if_it_were_there() {
    with_store(|store, paths, root| {
        prepare(store);
        retries_ready(store, paths);
        let file = written(&root.join("media"), "Shared.mkv");
        record(store, "first", 1, &file);
        record(store, "second", 2, &file.with_file_name("shared.mkv"));
        store.query("UPSERT media_source_identity:youtube__k13video002 SET service='youtube', media_id='k13video002',
            canonical_url='https://www.youtube.com/watch?v=k13video002', library_item_id='second', repair_state='ready' RETURN NONE;", json!({})).unwrap();
        record(store, "other", 3, &written(&root.join("media"), "Other.mkv"));
        let ids = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>();
        assert_eq!(store.desktop_library_delete_plan(paths, &ids(&["first", "other"])).unwrap().shared, ids(&["first"]));
        assert!(store.desktop_library_delete_plan(paths, &ids(&["first", "second"])).unwrap().shared.is_empty(), "both were chosen");
        // A job that uses the file through the other record keeps it.
        store.query("CREATE job:busy SET vv_id='busy', item_id='second', status='running', type='asr_local' RETURN NONE;", json!({})).unwrap();
        let receipt = store.desktop_delete_library_files(paths, &ids(&["first"]), "permanent", &[]).unwrap();
        assert_eq!(receipt.deleted, 0, "{:?}", receipt.results);
        assert!(file.is_file());
        store.query("UPDATE job:busy SET status='succeeded' RETURN NONE;", json!({})).unwrap();
        let receipt = store.desktop_delete_library_files(paths, &ids(&["first"]), "permanent", &[]).unwrap();
        assert_eq!(receipt.deleted, 1, "{:?}", receipt.results);
        assert_eq!((status_of(store, "first"), status_of(store, "second"), status_of(store, "other")),
            ("operator_deleted".into(), "operator_deleted".into(), "available".into()));
        let mut removed: Vec<String> = serde_json::from_value(one(store, "SELECT VALUE item_id FROM library_removal_history;", json!({}))).unwrap();
        removed.sort();
        assert_eq!(removed, ["first", "second"]);
        let subscription = subscription(store, paths, Provider::Youtube, "lists_it");
        never_downloaded(store, paths, &subscription, "https://www.youtube.com/watch?v=k13video002");
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k13_l4_every_interrupted_deletion_is_looked_at_and_old_ones_without_a_reservation_settle_safely() {
    with_store(|store, paths, root| {
        prepare(store);
        retries_ready(store, paths);
        // More than one step of records on storage that does not answer, and behind them the rest.
        for number in 0..30 {
            record(store, &format!("away{number:02}"), 100 + number, &root.join("offline").join("folder").join(format!("{number}.mkv")));
        }
        store.query("UPDATE library_item SET file_status='delete_pending', native_delete_nonce='n' RETURN NONE;", json!({})).unwrap();
        let kept = written(&root.join("media"), "kept.mkv");
        record(store, "old_kept", 1, &kept);
        record(store, "old_gone", 2, &root.join("media").join("gone.mkv"));
        store.query("UPDATE library_item SET file_status='delete_pending' WHERE vv_id IN ['old_kept', 'old_gone'] RETURN NONE;", json!({})).unwrap();
        let mut cursor = String::new();
        let first = store.reconcile_pending_deletes(paths, &mut cursor).unwrap();
        assert_eq!((first.waiting, first.recorded, first.released), (25, 0, 0));
        let second = store.reconcile_pending_deletes(paths, &mut cursor).unwrap();
        assert_eq!((second.waiting, second.recorded, second.released), (5, 1, 1), "those behind are not starved");
        assert_eq!((status_of(store, "old_kept"), status_of(store, "old_gone")), ("available".into(), "operator_deleted".into()));
        assert!(kept.is_file(), "settling deletes nothing");
        let subscription = subscription(store, paths, Provider::Youtube, "lists_it");
        never_downloaded(store, paths, &subscription, "https://www.youtube.com/watch?v=k13video002");
        assert_eq!(cursor, "", "from the start again");
        assert_eq!(store.reconcile_pending_deletes(paths, &mut cursor).unwrap().waiting, 25);
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k13_m6_removing_a_duplicate_record_does_not_exclude_the_video_the_other_record_owns() {
    with_store(|store, paths, root| {
        prepare(store);
        retries_ready(store, paths);
        let excluded = || one(store, "RETURN array::len(SELECT VALUE vv_id FROM playlist_exclusion);", json!({}));
        let owner = |media: &str| one(store, "RETURN type::record('media_source_identity', string::concat('youtube__', $media)).library_item_id ?? NULL;", json!({"media":media}));
        let link = |media: &str, item: &str| store.query(
            "UPSERT type::record('media_source_identity', string::concat('youtube__', $media)) SET service='youtube', media_id=$media,
                canonical_url=string::concat('https://www.youtube.com/watch?v=', $media), library_item_id=$item, repair_state='ready' RETURN NONE;",
            json!({"media":media,"item":item})).unwrap();
        // The identity belongs to the other record.
        record(store, "kept_a", 1, &root.join("a.mkv"));
        record(store, "duplicate_a", 1, &root.join("a copy.mkv"));
        link("k13video001", "kept_a");
        assert!(store.desktop_remove_canonical_library_record("duplicate_a").unwrap());
        assert_eq!((excluded(), owner("k13video001")), (json!(0), json!("kept_a")));
        // The identity belonged to the removed one: the record that is left takes it.
        record(store, "kept_b", 2, &root.join("b.mkv"));
        record(store, "duplicate_b", 2, &root.join("b copy.mkv"));
        link("k13video002", "duplicate_b");
        assert!(store.desktop_remove_canonical_library_record("duplicate_b").unwrap());
        assert_eq!((excluded(), owner("k13video002")), (json!(0), json!("kept_b")));
        // The last record: removed, as before.
        assert!(store.desktop_remove_canonical_library_record("kept_b").unwrap());
        assert_eq!((excluded(), owner("k13video002")), (json!(1), Value::Null));
    });
}

#[test]
#[ignore = "starts the pinned SurrealDB server"]
fn k14_4_every_spelling_of_a_deleted_file_loses_it_and_keeps_its_subscription_in_the_history() {
    with_store(|store, paths, root| {
        prepare(store);
        retries_ready(store, paths);
        let file = written(&root.join("media"), "Shared.mkv");
        let verbatim_text = file.to_string_lossy().into_owned();
        let text = verbatim_text.strip_prefix(r"\\?\").unwrap_or(&verbatim_text).to_owned();
        // A drive letter that stands for the folder, as a mapped drive stands for its share.
        crate::surreal_desktop_library::drive_for_test(b'Q', &root.join("media").to_string_lossy());
        let aliases = crate::root_rebind::RootAliasesConfig { schema_version: 1, aliases: vec![crate::root_rebind::RootAliasRecord {
            id: "k14".into(), from_root: r"P:\k14_old_root".into(), to_root: root.join("media").to_string_lossy().into_owned(),
            verified_at_ms: 1, status: "active".into(), receipt_path: String::new() }] };
        std::fs::write(paths.root_aliases_config_path(), serde_json::to_vec(&aliases).unwrap()).unwrap();
        record(store, "first", 1, Path::new(&text));
        record(store, "verbatim", 2, Path::new(&format!(r"\\?\{}", text.to_uppercase())));
        record(store, "slashes", 3, Path::new(&text.replace('\\', "/")));
        record(store, "drive", 4, Path::new(r"Q:\shared.MKV"));
        record(store, "alias", 5, Path::new(r"P:\k14_old_root\Shared.mkv"));
        record(store, "elsewhere", 6, &written(&root.join("other"), "Shared.mkv"));
        store.query("UPSERT media_source_identity:youtube__k13video004 SET service='youtube', media_id='k13video004',
                canonical_url='https://www.youtube.com/watch?v=k13video004', library_item_id='drive', repair_state='ready' RETURN NONE;
            CREATE media_source_membership SET service='youtube', media_id='k13video004', source_subscription_id='k14_lists_it' RETURN NONE;",
            json!({})).unwrap();
        let ids = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>();
        assert_eq!(store.desktop_library_delete_plan(paths, &ids(&["first"])).unwrap().shared, ids(&["first"]));
        assert!(store.desktop_library_delete_plan(paths, &ids(&["elsewhere"])).unwrap().shared.is_empty());
        let receipt = store.desktop_delete_library_files(paths, &ids(&["first"]), "permanent", &[]).unwrap();
        assert_eq!(receipt.deleted, 1, "{:?}", receipt.results);
        for other in ["verbatim", "slashes", "drive", "alias"] {
            assert_eq!(status_of(store, other), "operator_deleted", "{other}");
        }
        assert_eq!(status_of(store, "elsewhere"), "available");
        let lists = one(store, "SELECT VALUE subscription_id FROM library_removal_history_source
            WHERE removal_id IN (SELECT VALUE vv_id FROM library_removal_history WHERE item_id = 'drive');", json!({}));
        assert_eq!(lists, json!(["k14_lists_it"]));
    });
}
