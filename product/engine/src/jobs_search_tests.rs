use super::*;

#[test]
#[ignore = "explicit read-only isolated-database grouped-search diagnostic"]
fn wp0341_complete_group_search_runtime_probe() {
    let database = std::path::PathBuf::from(std::env::var("VOXVULGI_QUERY_PARITY_DB").unwrap());
    let output = std::env::var("VOXVULGI_QUERY_PARITY_OUTPUT").unwrap();
    let query = std::env::var("VOXVULGI_QUERY_PROBE_TEXT").unwrap();
    let paths=AppPaths::new(database.parent().unwrap().parent().unwrap().to_path_buf());
    let conn = db::open_readonly(&paths).unwrap();
    conn.execute_batch("PRAGMA query_only=ON; BEGIN").unwrap();
    canonical_search::register_functions(&conn).unwrap();
    let sql = format!("{} {} SELECT group_key,COUNT(*) FROM selected GROUP BY group_key ORDER BY group_key",canonical_search::QUERY,canonical_search::FILTERED);
    db::AppDatabase::begin_vfs_timing_probe();
    let start=std::time::Instant::now();
    let expected = conn.prepare(&sql).unwrap().query_map(params![query.to_lowercase(),"all",Option::<String>::None,"active",Option::<String>::None,"all"],|row|Ok((row.get::<_,String>(0)?,row.get::<_,usize>(1)?))).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap();
    let reference_ms=start.elapsed().as_millis();
    let mut reference_native_callbacks=db::AppDatabase::finish_vfs_timing_probe().to_vec();
    reference_native_callbacks.extend(db::AppDatabase::vfs_open_read_timing_probe());
    db::AppDatabase::begin_vfs_timing_probe();
    let start=std::time::Instant::now();
    let page=search_job_groups_page(&paths,&query,200,0,None,None,Some("active"),None).unwrap();
    let elapsed_ms=start.elapsed().as_millis();
    let mut native_callbacks=db::AppDatabase::finish_vfs_timing_probe().to_vec();
    native_callbacks.extend(db::AppDatabase::vfs_open_read_timing_probe());
    let value=serde_json::to_value(&page).unwrap();
    let mut actual=value["groups"].as_array().unwrap().iter().map(|group|(group["key"].as_str().unwrap().to_owned(),group["job_count"].as_u64().unwrap() as usize)).collect::<Vec<_>>();
    actual.sort();
    assert_eq!(actual,expected);
    assert_eq!(page.total,expected.len());
    assert_eq!(page.job_total,expected.iter().map(|(_,count)|count).sum::<usize>());
    conn.execute_batch("ROLLBACK").unwrap();
    let proof=serde_json::json!({"query":query,"reference_group_counts":expected,"reference_ms":reference_ms,"elapsed_ms":elapsed_ms,"native_callbacks":native_callbacks,"reference_native_callbacks":reference_native_callbacks,"page":value,"read_only":true});
    std::fs::write(output,serde_json::to_vec_pretty(&proof).unwrap()).unwrap();
    eprintln!("Complete group search: {} groups, {} jobs, {elapsed_ms}ms; reference {reference_ms}ms",page.total,page.job_total);
}

fn fixture() -> (tempfile::TempDir, AppPaths) {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(dir.path().join("app_data"));
    db::ensure_schema(&paths).unwrap();
    (dir, paths)
}

fn seed(conn: &rusqlite::Connection, id: &str, created: i64, title: &str, params_json: &str) {
    conn.execute("INSERT INTO job(id,type,status,progress,params_json,created_at_ms,logs_path,target_title,track) VALUES(?1,'download_direct_url','queued',0,?2,?3,'fixture.log',?4,'youtube_recurring')",
        params![id, params_json, created, title]).unwrap();
}

#[test]
fn wp0341_jobs_search_includes_ordinary_text_older_than_10000() {
    let (_dir, paths) = fixture();
    let conn = db::write_context(&paths).unwrap();
    let tx = conn.unchecked_transaction().unwrap();
    seed(&tx, "old", 1, "Ancient matching title", "{}");
    for index in 0..10_001 {
        seed(
            &tx,
            &format!("recent-{index}"),
            index + 2,
            "Unrelated",
            "{}",
        );
    }
    tx.commit().unwrap();
    drop(conn);
    let rows = search_jobs(&paths, "Ancient matching", 10).unwrap();
    assert_eq!(
        rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        vec!["old"]
    );
}

#[test]
fn wp0341_jobs_search_unions_exact_and_substring_matches() {
    let (_dir, paths) = fixture();
    let conn = db::write_context(&paths).unwrap();
    seed(&conn, "needle", 1, "Exact identifier", "{}");
    seed(&conn, "other", 2, "A needle title", "{}");
    drop(conn);
    let rows = search_jobs(&paths, "needle", 10).unwrap();
    assert_eq!(
        rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        vec!["other", "needle"]
    );
}

#[test]
fn wp0341_jobs_search_matches_unicode_literally() {
    let (_dir, paths) = fixture();
    let conn = db::write_context(&paths).unwrap();
    seed(&conn, "literal", 1, "ÉCOLE 100%_literal", "{}");
    seed(&conn, "decoy", 2, "Ecole 100xxliteral", "{}");
    drop(conn);
    assert_eq!(
        search_jobs(&paths, "%_", 10)
            .unwrap()
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        vec!["literal"]
    );
    assert_eq!(search_jobs(&paths, "école", 10).unwrap().len(), 1);
}

#[test]
fn wp0341_jobs_page_exposes_every_match_and_filters_scope_before_paging() {
    let (_dir, paths) = fixture();
    let conn = db::write_context(&paths).unwrap();
    let tx = conn.unchecked_transaction().unwrap();
    for index in 0..606 {
        seed(
            &tx,
            &format!("wanted-{index:03}"),
            index,
            "Matching queue",
            r#"{"subscription_id":"sub-one"}"#,
        );
    }
    seed(
        &tx,
        "other-source",
        10_000,
        "Matching queue",
        r#"{"subscription_id":"sub-two"}"#,
    );
    seed(
        &tx,
        "failed",
        10_001,
        "Matching queue",
        r#"{"subscription_id":"sub-one"}"#,
    );
    tx.execute("UPDATE job SET status='failed' WHERE id='failed'", [])
        .unwrap();
    tx.commit().unwrap();
    drop(conn);
    let first = search_jobs_page_with_status(
        &paths,
        "matching",
        500,
        0,
        Some("youtube_recurring"),
        Some("sub-one"),
        Some("active"),
    )
    .unwrap();
    let second = search_jobs_page_with_status(
        &paths,
        "matching",
        500,
        500,
        Some("youtube_recurring"),
        Some("sub-one"),
        Some("active"),
    )
    .unwrap();
    assert_eq!(first.filtered_total, 606);
    assert_eq!(first.jobs.len(), 500);
    assert_eq!(second.filtered_total, 606);
    assert_eq!(second.jobs.len(), 106);
    assert_eq!(
        first
            .jobs
            .iter()
            .chain(&second.jobs)
            .map(|row| &row.id)
            .collect::<HashSet<_>>()
            .len(),
        606
    );
    assert_eq!(second.jobs.last().unwrap().id, "wanted-000");
    assert_eq!(
        search_jobs_page_with_status(
            &paths,
            "matching",
            500,
            606,
            None,
            Some("sub-one"),
            Some("active")
        )
        .unwrap()
        .jobs
        .len(),
        0
    );
}

#[test]
fn wp0341_complete_groups_keep_full_counts_and_reach_every_member() {
    let (_dir, paths) = fixture();
    let conn = db::write_context(&paths).unwrap();
    let tx = conn.unchecked_transaction().unwrap();
    for index in 0..606 {
        seed(&tx, &format!("deep-{index:03}"), index, "Deep group", r#"{"subscription_id":"large-group"}"#);
    }
    for index in 0..70 {
        seed(&tx, &format!("small-{index:03}"), 1000 + index, "Small group", &format!(r#"{{"subscription_id":"small-{index:03}"}}"#));
    }
    tx.execute("UPDATE job SET status='failed' WHERE id LIKE 'deep-%'", []).unwrap();
    tx.execute("UPDATE job SET attempt_no=2 WHERE id='deep-000'", []).unwrap();
    tx.commit().unwrap();
    drop(conn);
    let first = search_job_groups_page(&paths, "", 40, 0, None, None, None, None).unwrap();
    let last = search_job_groups_page(&paths, "", 40, 40, None, None, None, None).unwrap();
    assert_eq!(first.total, 71);
    assert_eq!(first.job_total, 676);
    assert_eq!(first.failed_total, 606);
    assert_eq!(first.groups.len(), 40);
    assert_eq!(last.groups.len(), 31);
    let beyond = search_job_groups_page(&paths, "", 40, 71, None, None, None, None).unwrap();
    assert!(beyond.groups.is_empty());
    assert_eq!((beyond.total,beyond.job_total,beyond.failed_total), (71,676,606));
    let empty = search_job_groups_page(&paths, "no matching job", 40, 0, None, None, None, None).unwrap();
    assert!(empty.groups.is_empty());
    assert_eq!((empty.total,empty.job_total,empty.failed_total), (0,0,0));
    let json = serde_json::to_value(&last).unwrap();
    let large = json["groups"].as_array().unwrap().iter().find(|group| group["key"] == "large-group").unwrap();
    assert_eq!(large["job_count"], 606);
    assert_eq!(large["failed"], 606);
    assert_eq!(large["running"], 0);
    let mut ids = HashSet::new();
    for offset in (0..606).step_by(100) {
        let page = search_jobs_page_with_filters(&paths, "", 100, offset, None, None, None, Some("large-group"), None).unwrap();
        assert_eq!(page.filtered_total, 606);
        for job in page.jobs { assert!(ids.insert(job.id)); }
    }
    assert_eq!(ids.len(), 606);
    let snapshot = search_job_group_members(&paths, "", None, None, None, None, "large-group").unwrap();
    assert_eq!(snapshot.len(), 606);
    assert!(snapshot.iter().all(|job| job.status == "failed"));
    assert_eq!(snapshot.iter().map(|job| &job.id).collect::<HashSet<_>>().len(), 606);
    assert!(ids.contains("deep-000"));
    let filtered = search_job_groups_page(&paths, "", 40, 0, None, None, None, Some("retried")).unwrap();
    assert_eq!(filtered.total, 1);
    assert_eq!(filtered.job_total, 1);
    let member = search_jobs_page_with_filters(&paths, "", 100, 0, None, None, None, Some("large-group"), Some("retried")).unwrap();
    assert_eq!(member.jobs[0].id, "deep-000");
}

#[test]
fn wp0341_complete_groups_preserve_single_identity_and_batch_boundary() {
    let (_dir, paths) = fixture();
    let conn = db::write_context(&paths).unwrap();
    seed(&conn, "single-a", 1, "Single a", "{}");
    seed(&conn, "single-b", 1, "Single b", "{}");
    conn.execute("UPDATE job SET track='youtube_single'", []).unwrap();
    seed(&conn, "batch-a", 2, "Batch a", r#"{"subscription_id":"source"}"#);
    seed(&conn, "batch-b", 3, "Batch b", r#"{"subscription_id":"source"}"#);
    conn.execute("UPDATE job SET batch_id=id WHERE id LIKE 'batch-%'", []).unwrap();
    drop(conn);
    let page = search_job_groups_page(&paths, "", 40, 0, None, None, None, None).unwrap();
    assert_eq!(page.total, 3);
    let json = serde_json::to_value(page).unwrap();
    let groups = json["groups"].as_array().unwrap();
    let source = groups.iter().find(|group| group["key"] == "source").unwrap();
    assert_eq!(source["batch_count"], 2);
    assert_eq!(source["batch_ids"], serde_json::json!([]));
    assert!(groups.iter().any(|group| group["key"] == "__single_videos_no_subscription__:single-a"));
    assert!(groups.iter().any(|group| group["key"] == "__single_videos_no_subscription__:single-b"));
}

#[test]
fn wp0341_jobs_page_searches_canonical_metadata_and_shared_pending_membership() {
    let (_dir, paths) = fixture();
    let conn = db::write_context(&paths).unwrap();
    seed(
        &conn,
        "wanted",
        1,
        "YouTube video Meta1234567",
        r#"{"url":"https://youtu.be/Meta1234567","subscription_id":"original-source"}"#,
    );
    conn.execute("INSERT INTO media_source_identity(service,media_id,canonical_url,active_job_id,created_at_ms,updated_at_ms) VALUES('youtube','Meta1234567','https://www.youtube.com/watch?v=Meta1234567','wanted',1,1)", []).unwrap();
    conn.execute("INSERT INTO media_provider_metadata(service,media_id,raw_title,uploader_id,uploader_name,source_url,provider_name,quality_class,quality_rank,source_operation,observed_at_ms,updated_at_ms) VALUES('youtube','Meta1234567','Remote concert title','channel-id','Élodie Official','https://youtube.com/alternate','yt-dlp','remote_canonical',40,'fixture',1,1)", []).unwrap();
    conn.execute("INSERT INTO media_title_override(service,media_id,title,attribution,created_at_ms,updated_at_ms) VALUES('youtube','Meta1234567','Operator concert title','operator',1,1)", []).unwrap();
    conn.execute("INSERT INTO media_source_membership(service,media_id,source_subscription_id,source_kind,source_url_snapshot,source_title_snapshot,evidence_kind,created_at_ms,updated_at_ms) VALUES('youtube','Meta1234567','second-source','playlist','https://youtube.com/playlist?list=second','Second collection','fixture',1,1)", []).unwrap();
    drop(conn);
    for needle in [
        "remote concert",
        "operator concert",
        "channel-id",
        "élodie",
        "youtube.com/alternate",
        "second collection",
        "meta1234567",
    ] {
        let page = search_jobs_page_with_status(
            &paths,
            needle,
            500,
            0,
            Some("youtube_recurring"),
            Some("second-source"),
            Some("queued"),
        )
        .unwrap();
        assert_eq!(page.filtered_total, 1, "{needle}");
        assert_eq!(page.jobs[0].id, "wanted");
        assert_eq!(
            page.jobs[0].target_title.as_deref(),
            Some("Operator concert title")
        );
    }
    assert_eq!(
        search_jobs_page(&paths, "concert", 500, 0, Some("unclassified"), None)
            .unwrap()
            .filtered_total,
        0
    );
    assert_eq!(
        search_jobs_page(&paths, "concert", 500, 0, None, Some("unrelated-source"))
            .unwrap()
            .filtered_total,
        0
    );
}

#[test]
fn wp0341_jobs_bulk_history_delete_refuses_silent_partial_matches() {
    let (_dir, paths) = fixture();
    let conn = db::write_context(&paths).unwrap();
    let tx = conn.unchecked_transaction().unwrap();
    for index in 0..501 {
        seed(
            &tx,
            &format!("failed-{index:03}"),
            index,
            "Cleanup candidate",
            "{}",
        );
    }
    tx.execute("UPDATE job SET status='failed'", []).unwrap();
    tx.commit().unwrap();
    drop(conn);
    let error = delete_terminal_jobs_matching_search(&paths, "cleanup candidate", 500).unwrap_err();
    assert!(error.to_string().contains("501 failed/canceled jobs"));
    let remaining = search_jobs_page(&paths, "cleanup candidate", 500, 0, None, None).unwrap();
    assert_eq!(
        remaining.filtered_total, 501,
        "rejection must not delete a hidden subset"
    );
}

#[test]
fn wp0341_jobs_search_recognizes_all_canonical_tracks() {
    let (_dir, paths) = fixture();
    let conn = db::write_context(&paths).unwrap();
    for (index, track) in JobTrack::ALL.into_iter().enumerate() {
        seed(
            &conn,
            &format!("track-{index}"),
            index as i64,
            "Track match",
            "{}",
        );
        conn.execute(
            "UPDATE job SET track=?1 WHERE id=?2",
            params![track.as_str(), format!("track-{index}")],
        )
        .unwrap();
    }
    seed(&conn, "unknown", 100, "Track match", "{}");
    conn.execute("UPDATE job SET track=NULL WHERE id='unknown'", [])
        .unwrap();
    drop(conn);
    assert_eq!(
        search_jobs_page(&paths, "track match", 500, 0, Some("unclassified"), None)
            .unwrap()
            .jobs
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        vec!["unknown"]
    );
    for track in JobTrack::ALL {
        assert_eq!(
            search_jobs_page(&paths, "track match", 500, 0, Some(track.as_str()), None)
                .unwrap()
                .filtered_total,
            1
        );
    }
}

#[test]
fn wp0341_jobs_search_includes_linked_and_legacy_direct_library_tags() {
    let (_dir, paths) = fixture();
    let conn = db::write_context(&paths).unwrap();
    conn.execute("INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path) VALUES('tagged',1,'url_direct','https://youtu.be/Tagg1234567','Ordinary title','/fixture/tagged.mkv')", []).unwrap();
    conn.execute_batch("INSERT INTO tag(id,name) VALUES('tag-one','ÉLODIE collection');
        INSERT INTO library_item_tag(item_id,tag_id) VALUES('tagged','tag-one');
        INSERT INTO smart_tag(id,kind,value) VALUES('smart-one','performer','Concert favorite');
        INSERT INTO library_item_smart_tag(item_id,smart_tag_id,confidence) VALUES('tagged','smart-one',0.9);").unwrap();
    seed(&conn, "linked", 1, "Ordinary title", "{}");
    conn.execute("UPDATE job SET item_id='tagged' WHERE id='linked'", [])
        .unwrap();
    seed(
        &conn,
        "legacy-direct",
        2,
        "Placeholder",
        r#"{"url":"https://youtu.be/Tagg1234567"}"#,
    );
    drop(conn);
    for query in ["élodie collection", "concert favorite"] {
        let page = search_jobs_page(&paths, query, 500, 0, None, None).unwrap();
        assert_eq!(page.filtered_total, 2, "{query}");
        assert_eq!(
            page.jobs
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            vec!["legacy-direct", "linked"]
        );
    }
}

#[test]
fn wp0341_jobs_search_scopes_queued_image_subscription_before_acquisition() {
    let (_dir, paths) = fixture();
    let conn = db::write_context(&paths).unwrap();
    seed(
        &conn,
        "image-refresh",
        1,
        "Image source",
        r#"{"source_subscription_id":"image-source"}"#,
    );
    conn.execute(
        "UPDATE job SET type='download_image_batch',track='image_archive' WHERE id='image-refresh'",
        [],
    )
    .unwrap();
    drop(conn);
    let page = search_jobs_page_with_status(
        &paths,
        "image",
        500,
        0,
        Some("image_archive"),
        Some("image-source"),
        Some("queued"),
    )
    .unwrap();
    assert_eq!(page.filtered_total, 1);
    assert_eq!(page.jobs[0].id, "image-refresh");
    assert_eq!(
        search_jobs_page(&paths, "image", 500, 0, None, Some("different-source"))
            .unwrap()
            .filtered_total,
        0
    );
}
