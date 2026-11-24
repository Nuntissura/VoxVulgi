use super::*;

fn fixture() -> (tempfile::TempDir, AppPaths) {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(dir.path().join("app_data"));
    db::ensure_schema(&paths).unwrap();
    (dir, paths)
}

fn seed_item(paths: &AppPaths, id: &str, source: &str, file: &Path) {
    std::fs::write(file, b"disposable media fixture").unwrap();
    let conn = db::write_context(paths).unwrap();
    conn.execute(
        "INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path) \
         VALUES(?1,1,'url_direct',?2,?1,?3)",
        params![id, source, file.to_string_lossy()],
    )
    .unwrap();
}

fn seed_job(paths: &AppPaths, id: &str, item_id: Option<&str>, status: &str) {
    let conn = db::write_context(paths).unwrap();
    conn.execute(
        "INSERT INTO job(id,item_id,type,status,progress,params_json,created_at_ms,logs_path) \
         VALUES(?1,?2,'download_direct_url',?3,0,'{}',1,'')",
        params![id, item_id, status],
    )
    .unwrap();
}

#[test]
fn wp0341_deletes_image_audio_local_and_other_provider_files_without_losing_rows() {
    let (dir, paths) = fixture();
    let records = [
        ("image", "https://images.example.com/photo.jpg", "image.jpg"),
        ("audio", "https://example.com/song.flac", "song.flac"),
        (
            "instagram",
            "https://www.instagram.com/p/delete-post/",
            "instagram.mp4",
        ),
        (
            "tiktok",
            "https://www.tiktok.com/@channel/video/123456789",
            "tiktok.mkv",
        ),
        ("local", "file:///local/original.wav", "local.wav"),
    ];
    for (id, source, filename) in records {
        seed_item(&paths, id, source, &dir.path().join(filename));
    }
    let ids = records
        .iter()
        .map(|(id, _, _)| id.to_string())
        .collect::<Vec<_>>();
    let receipt = delete_library_item_files(&paths, &ids, "permanent", "operator").unwrap();
    assert_eq!(
        (receipt.requested, receipt.deleted, receipt.failed),
        (5, 5, 0)
    );
    for (id, source, filename) in records {
        assert!(!dir.path().join(filename).exists());
        let item = get_item_by_id(&paths, id).unwrap();
        assert_eq!(item.source_uri, source);
        assert_eq!(item.title, id);
        assert_eq!(item.file_status, LIBRARY_FILE_STATUS_OPERATOR_DELETED);
        assert_eq!(
            operator_deleted_item_for_source(&paths, source, None)
                .unwrap()
                .as_deref(),
            Some(id)
        );
    }
    let repeated = delete_library_item_files(&paths, &ids, "permanent", "operator").unwrap();
    assert_eq!(repeated.already_deleted, 5);
}

#[test]
fn wp0341_tombstones_match_canonical_identity_and_alias_with_exact_job_authorization_only() {
    let (dir, paths) = fixture();
    let source = "https://www.instagram.com/p/delete-shortcode/";
    seed_item(&paths, "deleted", source, &dir.path().join("photo.jpg"));
    let conn = db::write_context(&paths).unwrap();
    conn.execute("INSERT INTO media_source_identity(service,media_id,canonical_url,library_item_id,created_at_ms,updated_at_ms) VALUES('instagram','post:delete-shortcode',?1,'deleted',1,1)", [source]).unwrap();
    conn.execute("INSERT INTO media_source_alias(service,media_id,source_url,created_at_ms) VALUES('instagram','post:delete-shortcode','https://legacy.example.com/saved-photo',1)", []).unwrap();
    drop(conn);
    delete_library_item_files(&paths, &["deleted".into()], "permanent", "operator").unwrap();
    for url in [
        source,
        "https://instagram.com/reel/delete-shortcode/",
        "https://legacy.example.com/saved-photo",
    ] {
        assert_eq!(
            operator_deleted_item_for_source(&paths, url, None)
                .unwrap()
                .as_deref(),
            Some("deleted")
        );
    }
    assert!(operator_deleted_item_for_source(&paths, source, Some(""))
        .unwrap()
        .is_some());
    let conn = db::write_context(&paths).unwrap();
    conn.execute("UPDATE library_item SET file_redownload_authorized_job_id='exact-restore' WHERE id='deleted'", []).unwrap();
    drop(conn);
    assert!(
        operator_deleted_item_for_source(&paths, source, Some("different-job"))
            .unwrap()
            .is_some()
    );
    assert!(
        operator_deleted_item_for_source(&paths, source, Some("exact-restore"))
            .unwrap()
            .is_none()
    );
    assert_eq!(
        operator_deleted_item_for_source(&paths, source, None)
            .unwrap()
            .as_deref(),
        Some("deleted")
    );
}

#[test]
fn wp0341_running_localization_or_provider_job_blocks_physical_deletion() {
    let (dir, paths) = fixture();
    let file = dir.path().join("busy.jpg");
    seed_item(&paths, "busy", "https://example.com/busy.jpg", &file);
    seed_job(&paths, "running-item-owner", Some("busy"), "running");
    let receipt =
        delete_library_item_files(&paths, &["busy".into()], "permanent", "operator").unwrap();
    assert_eq!(receipt.failed, 1);
    assert!(receipt.results[0].message.contains("running job"));
    assert!(file.exists());
    assert_eq!(
        get_item_by_id(&paths, "busy").unwrap().file_status,
        LIBRARY_FILE_STATUS_AVAILABLE
    );
}

#[test]
fn wp0341_non_youtube_queued_jobs_cancel_but_memberships_and_history_remain() {
    let (dir, paths) = fixture();
    let source = "https://www.tiktok.com/@sample/video/112233";
    seed_item(&paths, "selected", source, &dir.path().join("video.mkv"));
    seed_job(&paths, "queued-item", Some("selected"), "queued");
    seed_job(&paths, "queued-identity", None, "queued");
    seed_job(&paths, "queued-provider", None, "queued");
    seed_job(&paths, "finished-history", Some("selected"), "succeeded");
    let conn = db::write_context(&paths).unwrap();
    conn.execute("INSERT INTO media_source_identity(service,media_id,canonical_url,library_item_id,active_job_id,created_at_ms,updated_at_ms) VALUES('tiktok','video:112233',?1,'selected','queued-identity',1,1)",[source]).unwrap();
    for subscription in ["playlist-one", "playlist-two"] {
        conn.execute("INSERT INTO provider_subscription_item(service,subscription_id,media_id,source_url,state,job_id,library_item_id,discovered_at_ms,updated_at_ms) VALUES('tiktok',?1,'video:112233',?2,'materialized','queued-provider','selected',1,1)",params![subscription,source]).unwrap();
    }
    drop(conn);
    let receipt =
        delete_library_item_files(&paths, &["selected".into()], "permanent", "operator").unwrap();
    assert_eq!(receipt.deleted, 1);
    let conn = db::open_readonly(&paths).unwrap();
    for job in ["queued-item", "queued-identity", "queued-provider"] {
        assert_eq!(
            conn.query_row("SELECT status FROM job WHERE id=?1", [job], |row| row
                .get::<_, String>(0))
                .unwrap(),
            "canceled"
        );
    }
    assert_eq!(
        conn.query_row(
            "SELECT status FROM job WHERE id='finished-history'",
            [],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        "succeeded"
    );
    assert_eq!(
        conn.query_row(
            "SELECT COUNT(*) FROM provider_subscription_item WHERE library_item_id='selected'",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
    assert_eq!(
        conn.query_row(
            "SELECT repair_state FROM media_source_identity WHERE library_item_id='selected'",
            [],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        "operator_deleted"
    );
}

#[test]
fn wp0341_deletion_keeps_batch_limit_and_deduplicates_selected_ids() {
    let (dir, paths) = fixture();
    seed_item(
        &paths,
        "one",
        "https://example.com/one.jpg",
        &dir.path().join("one.jpg"),
    );
    let receipt = delete_library_item_files(
        &paths,
        &[" one ".into(), "one".into(), "".into()],
        "permanent",
        "operator",
    )
    .unwrap();
    assert_eq!((receipt.requested, receipt.deleted), (1, 1));
    let oversized = (0..501)
        .map(|index| format!("item-{index}"))
        .collect::<Vec<_>>();
    assert!(
        delete_library_item_files(&paths, &oversized, "permanent", "operator")
            .unwrap_err()
            .to_string()
            .contains("max 500")
    );
}
