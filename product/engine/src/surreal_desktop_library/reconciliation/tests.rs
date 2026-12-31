use super::*;

const CHANNEL: &str = "https://www.youtube.com/@archive-test/videos";
const PLAYLIST: &str = "https://www.youtube.com/playlist?list=PLabcdefghij";
const VIDEO: &str = "abcDEfGh123";
const OTHER_VIDEO: &str = "xyzABcDe456";

fn export_json() -> String {
    json!([
        {"id": 8, "url": CHANNEL, "dirname": "Recorded folder"},
        {"id": 9, "url": PLAYLIST, "dirname": "Playlist folder"},
    ])
    .to_string()
}

fn export_csv() -> String {
    format!("downloader_subscription_info_id,reference,status\n8,https://youtu.be/{VIDEO},1\n8,https://www.youtube.com/watch?v={VIDEO},1\n9,https://youtu.be/{OTHER_VIDEO},0\n99,https://youtu.be/{OTHER_VIDEO},1\n")
}

#[test]
fn wp0397_uses_4k_download_rows_without_guessing_ids_or_joining_ambiguous_sources() {
    let evidence =
        ExportEvidence::parse(export_json().as_bytes(), Some(export_csv().as_bytes())).unwrap();
    assert_eq!(
        evidence.entries,
        BTreeSet::from([(CHANNEL.into(), VIDEO.into())])
    );
    assert_eq!(evidence.ignored_entries, 2);
    assert!(
        youtube_subscription_source_identity(CHANNEL)
            != youtube_subscription_source_identity("https://www.youtube.com/channel/UCabc/videos")
    );
    assert!(ExportEvidence::parse(export_json().as_bytes(), None)
        .unwrap()
        .entries
        .is_empty());
    assert!(ExportEvidence::parse(export_json().as_bytes(), Some(b"reference,status\n")).is_err());
    assert!(ExportEvidence::parse(br#"[{"id":8,"url":"a"},{"id":8,"url":"b"}]"#, None).is_err());
    assert_eq!(
        exact_youtube_id(&format!(
            "https://www.youtube.com/watch?v={VIDEO}&v={OTHER_VIDEO}"
        )),
        None
    );
    assert_eq!(
        exact_youtube_id(&format!("https://www.youtube.com/watchXYZ?v={VIDEO}")),
        None
    );
    assert_eq!(
        exact_youtube_id(&format!("https://youtu.be/{VIDEO}/other")),
        None
    );
}

#[cfg(windows)]
#[test]
fn wp0397_loose_scope_coalesces_known_path_aliases_and_excludes_nested_or_sibling_paths() {
    let temp = tempfile::tempdir().unwrap();
    let mut keys = ArchivePathKeys::new(&AppPaths::new(temp.path().to_path_buf())).unwrap();
    keys.drives[usize::from(b'Z' - b'A')] = Some(Some(r"\\host\share".into()));
    let root = archive_root(Some(r"Z:\Archive"), &mut keys).unwrap();
    let mut loose = LooseArchive { root, keys };
    assert!(loose.contains(r"\\?\UNC\HOST\share\archive\old.mp4"));
    assert!(loose.contains("z:/archive/new.mkv"));
    assert!(!loose.contains(r"Z:\Archive\Channel\video.mp4"));
    assert!(!loose.contains(r"Z:\Archive2\video.mp4"));
    assert!(!loose.contains(r"Z:\Archive\..\video.mp4"));
    assert!(!loose.contains(r"Z:\Archive"));
}

fn source(id: &str, url: &str) -> SavedSource {
    SavedSource {
        id: id.into(),
        title: format!("Source {id}"),
        source_url: url.into(),
        source_status: Some("normal".into()),
    }
}

fn item(id: &str, filename: &Path) -> MediaRow {
    MediaRow {
        id: id.into(),
        media_path: filename.display().to_string(),
        file_status: Some("available".into()),
        source_uri: None,
        video_codec: None,
    }
}

fn identity(video: &str, item: &str) -> IdentityRow {
    IdentityRow {
        key: format!("youtube__{video}"),
        service: "youtube".into(),
        media_id: video.into(),
        library_item_id: Some(item.into()),
    }
}

fn membership(video: &str, source: &str) -> MembershipRow {
    MembershipRow {
        service: "youtube".into(),
        media_id: video.into(),
        source_subscription_id: source.into(),
        source_title_snapshot: None,
    }
}

fn snapshot(root: &Path) -> ArchiveSnapshot {
    ArchiveSnapshot {
        root_path: Some(root.display().to_string()),
        sources: vec![source("channel", CHANNEL), source("playlist", PLAYLIST)],
        items: vec![item("item", &root.join("video.mp4"))],
        identities: vec![identity(VIDEO, "item")],
        memberships: Vec::new(),
        excluded_ids: Vec::new(),
        removed_pairs: Vec::new(),
    }
}

#[test]
fn wp0397_reports_linkage_conflicts_without_recovering_them() {
    let dir = tempfile::tempdir().unwrap();
    let mut keys = ArchivePathKeys::new(&AppPaths::new(dir.path().to_path_buf())).unwrap();
    let mut data = snapshot(dir.path());
    let root = archive_root(data.root_path.as_deref(), &mut keys).unwrap();
    let status = |data: &ArchiveSnapshot, keys: &mut ArchivePathKeys| {
        ArchiveIndex::new(data, keys)
            .evaluate(&root, CHANNEL, VIDEO)
            .status
    };
    assert_eq!(status(&data, &mut keys), "recoverable");

    data.identities.push(identity(VIDEO, "other"));
    assert_eq!(status(&data, &mut keys), "ambiguous_media");
    data.identities.pop();
    data.items
        .push(item("collision", &dir.path().join("video.mp4")));
    data.identities.push(identity(OTHER_VIDEO, "collision"));
    assert_eq!(status(&data, &mut keys), "conflicting_path");
    data.identities.pop();
    data.items.pop();

    data.sources.push(source(
        "other-channel",
        "https://m.youtube.com/@ARCHIVE-TEST/videos?si=shared",
    ));
    assert_eq!(status(&data, &mut keys), "ambiguous_source");
    data.sources.pop();
    data.sources[0].source_url = "https://www.youtube.com/channel/UCabc/videos".into();
    assert_eq!(status(&data, &mut keys), "unmatched_source");
    data.sources[0].source_url = CHANNEL.into();
    data.removed_pairs.push(("channel".into(), VIDEO.into()));
    assert_eq!(status(&data, &mut keys), "excluded");
    data.removed_pairs.clear();

    data.memberships.push(membership(VIDEO, "channel"));
    assert_eq!(status(&data, &mut keys), "already_linked");
    data.items[0].file_status = Some("operator_deleted".into());
    assert_eq!(status(&data, &mut keys), "not_available");
}

#[test]
fn wp0397_distinguishes_one_path_from_its_index_rows_and_memberships() {
    let dir = tempfile::tempdir().unwrap();
    let mut keys = ArchivePathKeys::new(&AppPaths::new(dir.path().to_path_buf())).unwrap();
    let mut data = snapshot(dir.path());
    let root = archive_root(data.root_path.as_deref(), &mut keys).unwrap();
    data.items
        .push(item("duplicate", &dir.path().join("video.mp4")));
    data.memberships = vec![
        membership(VIDEO, "channel"),
        membership(VIDEO, "playlist"),
        membership(VIDEO, "playlist"),
    ];
    let index = ArchiveIndex::new(&data, &mut keys);
    let report = review_duplicates(&index, &root);
    let [ReviewRow::Duplicate {
        paths,
        item_ids,
        sources,
    }] = report.as_slice()
    else {
        panic!("expected one duplicate path");
    };
    assert_eq!(paths.len(), 1);
    assert_eq!(item_ids.len(), 2);
    assert_eq!(
        sources
            .iter()
            .map(|source| source.id.as_str())
            .collect::<Vec<_>>(),
        ["channel", "playlist"]
    );
    assert!(review_sources(&data, &index, None).is_empty());
}

#[cfg(windows)]
#[test]
#[ignore = "starts the pinned disposable SurrealDB server"]
fn wp0397_store_projects_full_loose_scope_and_only_adds_the_verified_membership() {
    use crate::library::LibraryQueryOptions;
    use crate::root_rebind::{RootAliasRecord, RootAliasesConfig};
    use crate::surreal_desktop_library::drive_for_test;
    use crate::surreal_retry_rules_store_tests::with_store;

    with_store(|store, paths, _| {
        let archive = paths.base_dir.join("archive");
        let media = archive.join("indexed.mp4");
        let historical = r"R:\historical\indexed.mp4";
        std::fs::create_dir_all(archive.join("nested")).unwrap();
        drive_for_test(b'R', r"\\wp0397-old-host.invalid\archive");
        let aliases = RootAliasesConfig {
            schema_version: 1,
            aliases: vec![RootAliasRecord {
                id: "archive_test".into(),
                from_root: r"\\wp0397-old-host.invalid\archive\historical".into(),
                to_root: archive.display().to_string(),
                verified_at_ms: 1,
                status: "active".into(),
                receipt_path: String::new(),
            }],
        };
        std::fs::write(
            paths.root_aliases_config_path(),
            serde_json::to_vec(&aliases).unwrap(),
        )
        .unwrap();
        let subscriptions_json = paths.base_dir.join("subscriptions.json");
        let entries_csv = paths.base_dir.join("subscription_entries.csv");
        let original_json = export_json();
        let original_csv = export_csv();
        std::fs::write(&subscriptions_json, &original_json).unwrap();
        std::fs::write(&entries_csv, &original_csv).unwrap();
        store.query(r#"
            UPDATE video_library SET root_path=string::slice($root, 1) RETURN NONE;
            CREATE youtube_subscription:channel SET vv_id='channel', source_url=string::slice($url, 1), title='Original source', source_status='normal' RETURN NONE;
            CREATE youtube_subscription:playlist SET vv_id='playlist', source_url=string::slice($playlist, 1), title='Other source', source_status='normal' RETURN NONE;
            CREATE library_item:chosen SET vv_id='chosen', media_path=string::slice($media, 1), source_uri=string::slice($youtube, 1),
                source_type='url_direct', title='Original video', file_status='available', created_at_ms=3 RETURN NONE;
            CREATE library_item:second SET vv_id='second', media_path=string::slice($second, 1), source_uri='',
                source_type='local_file', title='Second video', file_status='available', created_at_ms=2 RETURN NONE;
            CREATE library_item:nested SET vv_id='nested', media_path=string::slice($nested, 1), source_uri='',
                source_type='local_file', title='Nested video', file_status='available', created_at_ms=1 RETURN NONE;
            CREATE library_item:photo SET vv_id='photo', media_path=string::slice($photo, 1), source_uri='',
                source_type='local_file', title='Photo', file_status='available', created_at_ms=4 RETURN NONE;
            CREATE type::record('media_source_identity', string::concat('youtube__', $id)) SET service='youtube',
                media_id=$id, library_item_id='chosen', canonical_url=string::slice($youtube, 1) RETURN NONE;
            CREATE media_source_membership:preserved SET service='youtube', media_id=$id, source_subscription_id='playlist',
                evidence_kind='original', updated_at_ms=456 RETURN NONE;
        "#, json!({
            "root": format!("~{}", archive.display()), "url": format!("~{CHANNEL}"), "playlist": format!("~{PLAYLIST}"),
            "media": format!("~{historical}"), "youtube": format!("~https://www.youtube.com/watch?v={VIDEO}"), "id": VIDEO,
            "second": format!("~{}", archive.join("second.mkv").display()),
            "photo": format!("~{}", archive.join("photo.png").display()),
            "nested": format!("~{}", archive.join("nested").join("video.mkv").display()),
        })).unwrap();
        let options = LibraryQueryOptions {
            loose_videos_only: true,
            ..Default::default()
        };
        let page = store
            .desktop_query_library_items_with_paths(1, 1, &options, Some(paths))
            .unwrap();
        assert_eq!(page.filtered_total, 2);
        assert_eq!(page.items[0].id, "second");
        let selected = store
            .desktop_library_selection_snapshot_with_paths(&options, Some(paths))
            .unwrap();
        assert_eq!(selected.item_ids, ["chosen", "second"]);
        let collection = store
            .desktop_library_collection_snapshot_with_paths(&options, true, Some(paths))
            .unwrap();
        assert_eq!(collection.item_ids, selected.item_ids);

        let evidence = ArchiveEvidenceFiles {
            subscriptions_json: subscriptions_json.display().to_string(),
            subscription_entries_csv: Some(entries_csv.display().to_string()),
        };
        let preview = store
            .desktop_archive_reconciliation(
                paths,
                ArchiveReconciliationCategory::Evidence,
                Some(&evidence),
                0,
                10,
            )
            .unwrap();
        assert!(matches!(
            preview.rows.as_slice(),
            [ReviewRow::Evidence {
                status: "recoverable",
                ..
            }]
        ));
        let mut request = ArchiveRecoveryRequest {
            evidence,
            subscription_id: "channel".into(),
            source_url: CHANNEL.into(),
            media_id: VIDEO.into(),
            item_id: "wrong".into(),
            media_path: historical.into(),
        };
        assert!(store
            .desktop_archive_recover_membership(paths, &request)
            .is_err());
        request.item_id = "chosen".into();
        let missing = store
            .desktop_archive_recover_membership(paths, &request)
            .err()
            .expect("recovery must require a file at the active target");
        assert!(
            missing.contains("indexed archive file could not be verified"),
            "{missing}"
        );
        let before = store
            .query(
                "SELECT VALUE source_subscription_id FROM media_source_membership;",
                json!({}),
            )
            .unwrap();
        assert_eq!(before[0], json!(["playlist"]));
        std::fs::write(&media, b"retained fixture media").unwrap();
        assert_eq!(
            store
                .desktop_archive_recover_membership(paths, &request)
                .unwrap()
                .status,
            "recovered"
        );
        assert_eq!(
            store
                .desktop_archive_recover_membership(paths, &request)
                .unwrap()
                .status,
            "already_linked"
        );
        let scoped = LibraryQueryOptions {
            source_subscription_id: Some("channel".into()),
            ..Default::default()
        };
        assert_eq!(
            store
                .desktop_library_selection_snapshot(&scoped)
                .unwrap()
                .item_ids,
            ["chosen"]
        );

        let result = store.query("SELECT source_subscription_id, evidence_kind FROM media_source_membership ORDER BY source_subscription_id;", json!({})).unwrap();
        assert_eq!(
            result[0],
            json!([
                {"source_subscription_id": "channel", "evidence_kind": "4kvdp_export"},
                {"source_subscription_id": "playlist", "evidence_kind": "original"},
            ])
        );
        assert_eq!(
            std::fs::read_to_string(subscriptions_json).unwrap(),
            original_json
        );
        assert_eq!(std::fs::read_to_string(entries_csv).unwrap(), original_csv);
        assert_eq!(
            std::fs::read_to_string(media).unwrap(),
            "retained fixture media"
        );
    });
}
