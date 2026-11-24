use super::canonical_query::query_items_page_in_read_snapshot;
use super::*;

#[test]
#[ignore = "explicit read-only isolated-database search diagnostic"]
fn wp0341_complete_search_runtime_probe() {
    let database = std::path::PathBuf::from(std::env::var("VOXVULGI_QUERY_PARITY_DB").unwrap());
    let output = std::env::var("VOXVULGI_QUERY_PARITY_OUTPUT").unwrap();
    let query = std::env::var("VOXVULGI_QUERY_PROBE_TEXT").unwrap();
    let paths=AppPaths::new(database.parent().unwrap().parent().unwrap().to_path_buf());
    let conn = db::open_readonly(&paths).unwrap();
    conn.execute_batch("PRAGMA query_only=ON; BEGIN").unwrap();
    register_search_functions(&conn).unwrap();
    let reference = std::env::var("VOXVULGI_QUERY_PROBE_SQL").ok().map(|path| std::fs::read_to_string(path).unwrap());
    let sql = reference.clone().unwrap_or_else(|| format!("WITH {},{} SELECT id FROM text_matches", include_str!("../../library-query/src/preferred.sql"), voxvulgi_library_query::canonical_text_search_sql()));
    let plan = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap().query_map(params!["available", query.to_lowercase()], |row| row.get::<_,String>(3)).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap();
    let version: String = conn.query_row("SELECT sqlite_version()", [], |row| row.get(0)).unwrap();
    let interrupt = conn.get_interrupt_handle();
    let (cancel,wait) = std::sync::mpsc::channel::<()>();
    let timer = std::thread::spawn(move || if wait.recv_timeout(std::time::Duration::from_secs(30)).is_err() { interrupt.interrupt(); });
    db::AppDatabase::begin_vfs_timing_probe();
    let start = std::time::Instant::now();
    let result = if let Some(sql)=reference {
        conn.prepare(&sql).unwrap().query_map(params!["available",query.to_lowercase()],|row|row.get::<_,String>(0)).unwrap().collect::<rusqlite::Result<Vec<_>>>()
    } else {
        voxvulgi_library_query::query_ids_snapshot(&conn, &LibraryQueryOptions { query:Some(query.clone()), ..Default::default() }).map(|result|result.item_ids)
    };
    let elapsed_ms = start.elapsed().as_millis();
    let mut native_callbacks=db::AppDatabase::finish_vfs_timing_probe().to_vec();
    native_callbacks.extend(db::AppDatabase::vfs_open_read_timing_probe());
    let _ = cancel.send(()); timer.join().unwrap();
    let proof = match result { Ok(ids) => serde_json::json!({"status":"completed","count":ids.len(),"ids":ids}), Err(error) => serde_json::json!({"status":"error","error":error.to_string()}) };
    conn.execute_batch("ROLLBACK").unwrap();
    let proof = serde_json::json!({"sqlite_version":version,"query":query,"elapsed_ms":elapsed_ms,"query_plan":plan,"native_callbacks":native_callbacks,"result":proof,"read_only":true});
    std::fs::write(output,serde_json::to_vec_pretty(&proof).unwrap()).unwrap();
    eprintln!("{proof}");
}

#[test]
fn wp0342_hydrates_page_match_reason_and_noninvalidated_availability() {
    let (_dir, paths) = fixture();
    let conn = db::write_context(&paths).unwrap();
    seed_item(&conn, "requested", "Displayed title", 10);
    seed_item(&conn, "invalidated", "Matching DO리", 11);
    seed_item(&conn, "unknown", "Different title", 12);
    conn.execute_batch("
        INSERT INTO media_source_identity(service,media_id,canonical_url,library_item_id,created_at_ms,updated_at_ms)
        VALUES('youtube','fixture-source','https://youtu.be/fixture-source','requested',1,1);
        INSERT INTO media_provider_metadata(service,media_id,uploader_name,provider_name,quality_class,quality_rank,source_operation,observed_at_ms,updated_at_ms)
        VALUES('youtube','fixture-source','Uploader DO리','yt-dlp','remote_canonical',40,'fixture',1,1);
        INSERT INTO media_availability_observation(path,state,observed_at_ms,source,duration_ms,next_refresh_at_ms,invalidated_at_ms)
        VALUES('/fixture/requested.mkv','unreachable',17,'fixture',1,100,NULL),
              ('/fixture/invalidated.mkv','present',18,'fixture',1,100,19),
              ('/other/unknown.mkv','present',19,'fixture',1,100,NULL);
    ").unwrap();
    drop(conn);

    let ids = ["requested".into(), "invalidated".into(), "unknown".into()];
    let rows = serde_json::to_value(query_items_by_ids_with_search(&paths, &ids, Some(" do리 ")).unwrap()).unwrap();
    assert_eq!(rows[0]["id"], "requested");
    assert_eq!(rows[0]["search_match_reason"], "uploader");
    assert_eq!(rows[0]["availability_observation"], serde_json::json!({"state":"unreachable","observedAtMs":17}));
    assert_eq!(rows[1]["id"], "invalidated");
    assert_eq!(rows[1]["search_match_reason"], "title");
    assert!(rows[1].get("availability_observation").is_none());
    assert_eq!(rows[2]["id"], "unknown");
    assert!(rows[2].get("search_match_reason").is_none());
    assert!(rows[2].get("availability_observation").is_none());
}

#[test]
fn wp0341_complete_collection_hydration_preserves_order_lifecycle_and_title() {
    let (_dir, paths) = fixture();
    let conn = db::write_context(&paths).unwrap();
    for index in 0..253 {
        seed_item(&conn, &format!("complete-{index:03}"), "Stored title", index);
    }
    conn.execute_batch("UPDATE library_item SET file_status='operator_deleted',file_delete_method='permanent',file_status_change_source='operator' WHERE id='complete-000';
        INSERT INTO library_download_lineage(item_id,source_job_id,service,origin_kind,work_track,item_created_at_ms,recorded_at_ms) VALUES('complete-000','fixture','youtube','single','youtube_single',1,1);
        INSERT INTO media_source_identity(service,media_id,canonical_url,library_item_id,created_at_ms,updated_at_ms) VALUES('youtube','complete-source','https://youtu.be/complete-source','complete-000',1,1);
        INSERT INTO media_provider_metadata(service,media_id,raw_title,provider_name,quality_class,quality_rank,source_operation,observed_at_ms,updated_at_ms) VALUES('youtube','complete-source','Remote canonical title','yt-dlp','remote_canonical',40,'fixture',1,1);").unwrap();
    drop(conn);
    let options = LibraryQueryOptions { file_status: Some("all".into()), ..Default::default() };
    let snapshot = query_collection_snapshot(&paths, &options, true).unwrap();
    assert_eq!(snapshot.filtered_total, 253);
    assert_eq!(snapshot.grouping_items.len(), 253);
    let ids = vec!["complete-000".into(), "complete-252".into(), "complete-101".into()];
    let rows = query_items_by_ids(&paths, &ids).unwrap();
    assert_eq!(rows.iter().map(|item| &item.id).collect::<Vec<_>>(), ids.iter().collect::<Vec<_>>());
    assert_eq!(rows[0].title, "Remote canonical title");
    assert_eq!(rows[0].file_status, "operator_deleted");
    assert_eq!(rows[0].file_delete_method.as_deref(), Some("permanent"));
    assert_eq!(rows[0].lineage_work_track.as_deref(), Some("youtube_single"));
    assert_eq!(rows[0].canonical_service.as_deref(), Some("youtube"));
    assert!(query_items_by_ids(&paths, &["missing".into()]).is_err());
    assert!(query_items_by_ids(&paths, &vec!["complete-001".into(); 1001]).is_err());
    assert!(query_collection_snapshot(&paths, &options, false).unwrap().grouping_items.is_empty());
}

#[test]
#[ignore = "explicit read-only real-snapshot parity profile"]
fn wp0341_real_snapshot_query_optimization_parity() {
    let database = std::env::var("VOXVULGI_QUERY_PARITY_DB").unwrap();
    let reference_path =
        std::path::PathBuf::from(std::env::var("VOXVULGI_QUERY_PARITY_REFERENCE").unwrap());
    let reference = std::fs::read_to_string(&reference_path).unwrap();
    let output = std::env::var("VOXVULGI_QUERY_PARITY_OUTPUT").unwrap();
    let conn =
        rusqlite::Connection::open_with_flags(database, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    conn.execute_batch("PRAGMA query_only=ON; BEGIN").unwrap();
    register_search_functions(&conn).unwrap();
    let first: String = conn
        .query_row(
            "SELECT id FROM library_item ORDER BY id LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let last: String = conn
        .query_row(
            "SELECT id FROM library_item ORDER BY id DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let base = LibraryQueryOptions {
        file_status: Some("all".into()),
        ..Default::default()
    };
    let mut cases = vec![("date_all".to_string(), base.clone())];
    for source in ["local", "youtube", "instagram", "tiktok"] {
        cases.push((
            format!("source_{source}"),
            LibraryQueryOptions {
                source: Some(source.into()),
                ..base.clone()
            },
        ));
    }
    for status in ["available", "operator_deleted"] {
        cases.push((
            format!("status_{status}"),
            LibraryQueryOptions {
                file_status: Some(status.into()),
                ..base.clone()
            },
        ));
    }
    for kind in ["image", "audio"] {
        cases.push((
            format!("kind_{kind}"),
            LibraryQueryOptions {
                media_type: Some(kind.into()),
                ..base.clone()
            },
        ));
    }
    cases.push((
        "favorites".into(),
        LibraryQueryOptions {
            favorite_item_ids: Some(vec![first, last]),
            ..base.clone()
        },
    ));
    cases.push((
        "empty_favorites".into(),
        LibraryQueryOptions {
            favorite_item_ids: Some(Vec::new()),
            ..base.clone()
        },
    ));
    cases.push((
        "title_asc".into(),
        LibraryQueryOptions {
            sort_by: Some("title".into()),
            direction: Some("asc".into()),
            ..base.clone()
        },
    ));
    cases.push((
        "title_desc".into(),
        LibraryQueryOptions {
            sort_by: Some("title".into()),
            ..base.clone()
        },
    ));
    cases.push((
        "single_lineage".into(),
        LibraryQueryOptions {
            single_video_only: true,
            lineage_work_track: Some("youtube_single".into()),
            lineage_created_at_sort: true,
            ..base.clone()
        },
    ));
    for (label,sql) in [
        ("path_search","SELECT media_path FROM library_item ORDER BY id LIMIT 1 OFFSET 800"),
        ("remote_title_search","SELECT raw_title FROM media_provider_metadata WHERE length(raw_title)>0 LIMIT 1"),
        ("uploader_search","SELECT uploader_name FROM media_provider_metadata WHERE length(uploader_name)>0 LIMIT 1"),
        ("tag_search","SELECT name FROM tag LIMIT 1"),
        ("smart_tag_search","SELECT value FROM smart_tag LIMIT 1"),
        ("membership_search","SELECT source_title_snapshot FROM media_source_membership WHERE length(source_title_snapshot)>0 LIMIT 1")
    ] {
        if let Some(query)=conn.query_row(sql,[],|row|row.get::<_,String>(0)).optional().unwrap() {cases.push((label.into(),LibraryQueryOptions{query:Some(query),..base.clone()}));}
    }
    if let Some(subscription) = conn
        .query_row(
            "SELECT source_subscription_id FROM media_source_membership LIMIT 1",
            [],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .unwrap()
    {
        cases.push((
            "subscription_scope".into(),
            LibraryQueryOptions {
                source_subscription_id: Some(subscription),
                ..base.clone()
            },
        ));
    }
    let mut proof = Vec::new();
    let selected = std::env::var("VOXVULGI_QUERY_PARITY_CASES").ok();
    for (label, options) in cases {
        if selected
            .as_ref()
            .is_some_and(|selected| !selected.split(',').any(|item| item == label))
        {
            continue;
        }
        let status = options.file_status.as_deref().unwrap_or("available");
        let query = options.query.as_deref().unwrap_or("").trim().to_lowercase();
        let favorites = options
            .favorite_item_ids
            .as_ref()
            .map(|ids| serde_json::to_string(ids).unwrap());
        let sort = if options.sort_by.as_deref() == Some("title") {
            "vv_library_fold(display_title)"
        } else if options.lineage_created_at_sort {
            "COALESCE(lineage_item_created_at_ms,created_at_ms)"
        } else {
            "created_at_ms"
        };
        let direction = options.direction.as_deref().unwrap_or("desc");
        let order=format!("CASE WHEN ?1='all' AND file_status='available' THEN 0 WHEN ?1='all' THEN 1 ELSE 0 END ASC,{sort} {direction},id {direction}");
        let values = vec![
            rusqlite::types::Value::Text(status.into()),
            query.into(),
            options
                .media_type
                .as_deref()
                .unwrap_or("all")
                .to_string()
                .into(),
            options
                .source
                .as_deref()
                .unwrap_or("all")
                .to_string()
                .into(),
            i64::from(options.single_video_only).into(),
            favorites
                .map(Into::into)
                .unwrap_or(rusqlite::types::Value::Null),
            options
                .source_subscription_id
                .clone()
                .map(Into::into)
                .unwrap_or(rusqlite::types::Value::Null),
            options
                .lineage_work_track
                .clone()
                .map(Into::into)
                .unwrap_or(rusqlite::types::Value::Null),
        ];
        let start = std::time::Instant::now();
        let expected = conn
            .prepare(&format!(
                "{reference} SELECT id,canonical_service FROM matching ORDER BY {order}"
            ))
            .unwrap()
            .query_map(rusqlite::params_from_iter(values.iter()), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        let reference_ms = start.elapsed().as_millis();
        let start = std::time::Instant::now();
        let snapshot = voxvulgi_library_query::query_ids_snapshot(&conn, &options).unwrap();
        assert_eq!(
            snapshot.item_ids,
            expected.iter().map(|row| row.0.clone()).collect::<Vec<_>>(),
            "{label}"
        );
        let selection_ms = start.elapsed().as_millis();
        for offset in [0, 200, expected.len() + 1] {
            let page = query_items_page_in_read_snapshot(&conn, 200, offset, &options).unwrap();
            assert_eq!(page.filtered_total, expected.len(), "{label}");
            assert_eq!(
                page.items
                    .iter()
                    .map(|row| (row.id.clone(), row.canonical_service.clone()))
                    .collect::<Vec<_>>(),
                expected
                    .iter()
                    .skip(offset)
                    .take(200)
                    .cloned()
                    .collect::<Vec<_>>(),
                "{label}/{offset}"
            );
            let ids = page
                .items
                .iter()
                .map(|item| item.id.clone())
                .collect::<Vec<_>>();
            let mut title_values = values.clone();
            title_values.push(serde_json::to_string(&ids).unwrap().into());
            let titles=conn.prepare(&format!("{reference} SELECT id,display_title FROM matching WHERE id IN (SELECT value FROM json_each(?9))")).unwrap().query_map(rusqlite::params_from_iter(title_values.iter()),|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?))).unwrap().collect::<rusqlite::Result<std::collections::HashMap<_,_>>>().unwrap();
            for item in page.items {
                assert_eq!(
                    Some(&item.title),
                    titles.get(&item.id),
                    "title {label}/{}",
                    item.id
                );
            }
        }
        eprintln!("query parity {label}: {} exact ids; reference selection {reference_ms}ms; optimized selection {selection_ms}ms",expected.len());
        proof.push(serde_json::json!({"case":label,"rows":expected.len(),"reference_selection_ms":reference_ms,"optimized_selection_ms":selection_ms,"exact_ids_services_titles_and_counts":true}));
    }
    conn.execute_batch("ROLLBACK").unwrap();
    std::fs::write(output,serde_json::to_vec_pretty(&serde_json::json!({"kind":"native_debug_readonly_parity_diagnostic_not_release_performance","errors":0,"cases":proof})).unwrap()).unwrap();
}

fn fixture() -> (tempfile::TempDir, AppPaths) {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(dir.path().join("app_data"));
    db::ensure_schema(&paths).unwrap();
    (dir, paths)
}

fn seed_item(conn: &rusqlite::Connection, id: &str, title: &str, created: i64) {
    conn.execute(
        "INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path,width,height,container,video_codec) \
         VALUES(?1,?2,'local_file',?3,?4,?3,1920,1080,'mkv','h264')",
        params![id, created, format!("/fixture/{id}.mkv"), title],
    ).unwrap();
}

#[test]
fn wp0341_search_finds_displayed_remote_title_beyond_first_200() {
    let (_dir, paths) = fixture();
    let conn = db::write_context(&paths).unwrap();
    for index in 0..205 {
        seed_item(
            &conn,
            &format!("new-{index}"),
            "Unrelated recent item",
            100 + index,
        );
    }
    seed_item(&conn, "wanted", "Imported filename", 1);
    conn.execute("INSERT INTO media_source_identity(service,media_id,canonical_url,library_item_id,created_at_ms,updated_at_ms) VALUES('youtube','search-id','https://youtu.be/search-id','wanted',1,1)", []).unwrap();
    conn.execute("INSERT INTO media_provider_metadata(service,media_id,raw_title,normalized_title,uploader_name,provider_name,quality_class,quality_rank,source_operation,observed_at_ms,updated_at_ms) VALUES('youtube','search-id','Étoile 공연','étoile 공연','Uploader needle','yt-dlp','remote_canonical',40,'fixture',1,1)", []).unwrap();
    drop(conn);
    let page = query_items_page(
        &paths,
        200,
        0,
        None,
        Some("ÉTOILE"),
        None,
        None,
        false,
        None,
        None,
    )
    .unwrap();
    assert_eq!(
        page.filtered_total, 1,
        "search must cover the title actually displayed on an older canonical item"
    );
    assert_eq!(page.items[0].id, "wanted");
    assert_eq!(page.items[0].title, "Étoile 공연");
}

#[test]
fn wp0341_search_uses_same_unicode_case_normalization_for_needle_and_stored_text() {
    let (_dir, paths) = fixture();
    let conn = db::write_context(&paths).unwrap();
    seed_item(&conn, "accented", "ÉCOLE Étude", 1);
    drop(conn);
    let page = query_items_page(
        &paths,
        200,
        0,
        None,
        Some("école étude"),
        None,
        None,
        false,
        None,
        None,
    )
    .unwrap();
    assert_eq!(page.filtered_total, 1);
}

#[test]
fn wp0341_complete_search_preserves_generated_title_and_preferred_identity() {
    let (_dir, paths) = fixture();
    let conn = db::write_context(&paths).unwrap();
    seed_item(&conn, "blank", "\u{2003}\t", 1);
    conn.execute_batch("INSERT INTO media_source_identity(service,media_id,canonical_url,library_item_id,created_at_ms,updated_at_ms) VALUES('youtube','yt-fallback','https://youtu.be/yt-fallback','blank',1,1),('instagram','ig-fallback','https://instagram.com/p/ig-fallback','blank',1,1);
      INSERT INTO library_download_lineage(item_id,source_job_id,service,origin_kind,work_track,item_created_at_ms,recorded_at_ms) VALUES('blank','fixture','instagram','single','instagram_single',1,1);
      INSERT INTO media_provider_metadata(service,media_id,raw_title,provider_name,quality_class,quality_rank,source_operation,observed_at_ms,updated_at_ms) VALUES('instagram','ig-fallback','Instagram media ig-fallback','fixture','filename',10,'fixture',1,1);").unwrap();
    drop(conn);
    let search = |query: &str| query_item_ids_snapshot(&paths, &LibraryQueryOptions { query:Some(query.into()), ..Default::default() }).unwrap().item_ids;
    assert_eq!(search("Instagram ig-fallback"), vec!["blank"]);
    assert!(search("Youtube yt-fallback").is_empty());
    for title in ["Imported fallback", "Instagram media ig-fallback", "https://instagram.com/p/ig-fallback", "Damaged \u{fffd} title"] {
        let conn = db::write_context(&paths).unwrap();
        conn.execute("UPDATE library_item SET title=?1 WHERE id='blank'", [title]).unwrap();
        drop(conn);
        assert!(search("Instagram ig-fallback").is_empty(), "{title}");
        assert_eq!(search(title), vec!["blank"], "{title}");
    }
    let conn = db::write_context(&paths).unwrap();
    conn.execute_batch("UPDATE library_item SET title='' WHERE id='blank'; UPDATE media_provider_metadata SET raw_title='Canonical remote title' WHERE service='instagram';").unwrap();
    drop(conn);
    assert_eq!(search("Canonical remote title"), vec!["blank"]);
    assert!(search("Instagram ig-fallback").is_empty());
    let conn = db::write_context(&paths).unwrap();
    conn.execute("INSERT INTO media_title_override(service,media_id,title,attribution,created_at_ms,updated_at_ms) VALUES('instagram','ig-fallback','Operator preferred title','operator',1,1)", []).unwrap();
    drop(conn);
    assert_eq!(search("Operator preferred title"), vec!["blank"]);
    assert_eq!(search("Canonical remote title"), vec!["blank"]);
}

#[test]
fn wp0341_query_snapshot_covers_all_pages_and_favorites_before_paging() {
    let (_dir, paths) = fixture();
    let conn = db::write_context(&paths).unwrap();
    let tx = conn.unchecked_transaction().unwrap();
    for index in 0..253 {
        seed_item(&tx, &format!("item-{index:03}"), "Matching video", index);
    }
    tx.commit().unwrap();
    drop(conn);
    let options = LibraryQueryOptions {
        query: Some("matching video".into()),
        ..Default::default()
    };
    let first = query_items_page_with_options(&paths, 200, 0, &options).unwrap();
    let second = query_items_page_with_options(&paths, 200, 200, &options).unwrap();
    let snapshot = query_item_ids_snapshot(&paths, &options).unwrap();
    assert_eq!(snapshot.filtered_total, 253);
    assert_eq!(
        snapshot.item_ids,
        first
            .items
            .iter()
            .chain(&second.items)
            .map(|item| item.id.clone())
            .collect::<Vec<_>>()
    );
    let favorites = LibraryQueryOptions {
        media_type: Some("favorites".into()),
        favorite_item_ids: Some(vec!["item-000".into()]),
        ..options
    };
    let page = query_items_page_with_options(&paths, 200, 0, &favorites).unwrap();
    assert_eq!(page.filtered_total, 1);
    assert_eq!(page.items[0].id, "item-000");
    let empty = LibraryQueryOptions {
        favorite_item_ids: Some(Vec::new()),
        ..favorites
    };
    assert!(query_item_ids_snapshot(&paths, &empty)
        .unwrap()
        .item_ids
        .is_empty());
}

#[test]
fn wp0341_query_includes_uploader_override_identity_and_playlist_metadata() {
    let (_dir, paths) = fixture();
    let conn = db::write_context(&paths).unwrap();
    seed_item(&conn, "wanted", "Imported filename", 1);
    conn.execute("INSERT INTO media_source_identity(service,media_id,canonical_url,library_item_id,created_at_ms,updated_at_ms) VALUES('youtube','search-id','https://youtu.be/search-id','wanted',1,1)", []).unwrap();
    conn.execute("INSERT INTO media_provider_metadata(service,media_id,raw_title,uploader_id,uploader_name,source_url,provider_name,quality_class,quality_rank,source_operation,observed_at_ms,updated_at_ms) VALUES('youtube','search-id','Remote title','channel-identity','Élodie Official','https://youtube.com/alternate','yt-dlp','remote_canonical',40,'fixture',1,1)", []).unwrap();
    conn.execute("INSERT INTO media_title_override(service,media_id,title,attribution,created_at_ms,updated_at_ms) VALUES('youtube','search-id','Personal title','operator',1,1)", []).unwrap();
    conn.execute("INSERT INTO media_source_membership(service,media_id,source_subscription_id,source_kind,source_url_snapshot,source_title_snapshot,evidence_kind,created_at_ms,updated_at_ms) VALUES('youtube','search-id','sub-one','playlist','https://youtube.com/playlist?list=one','Concert collection','fixture',1,1)", []).unwrap();
    drop(conn);
    for needle in [
        "remote title",
        "personal title",
        "channel-identity",
        "élodie",
        "search-id",
        "youtube.com/alternate",
        "concert collection",
    ] {
        let options = LibraryQueryOptions {
            query: Some(needle.into()),
            source: Some("youtube".into()),
            source_subscription_id: Some("sub-one".into()),
            ..Default::default()
        };
        let page = query_items_page_with_options(&paths, 200, 0, &options).unwrap();
        assert_eq!(page.filtered_total, 1, "{needle}");
        assert_eq!(page.items[0].title, "Personal title");
        assert_eq!(page.items[0].canonical_service.as_deref(), Some("youtube"));
        assert_eq!(
            page.items[0].title_provenance,
            Some(provider_metadata::DisplayTitleProvenance::OperatorOverride)
        );
    }
}

#[test]
fn wp0341_query_searches_stored_tags_and_smart_tags() {
    let (_dir, paths) = fixture();
    let conn = db::write_context(&paths).unwrap();
    seed_item(&conn, "tagged", "Ordinary filename", 1);
    conn.execute_batch("INSERT INTO tag(id,name) VALUES('tag-one','ÉLODIE collection');
        INSERT INTO library_item_tag(item_id,tag_id) VALUES('tagged','tag-one');
        INSERT INTO smart_tag(id,kind,value) VALUES('smart-one','performer','Concert favorite');
        INSERT INTO library_item_smart_tag(item_id,smart_tag_id,confidence) VALUES('tagged','smart-one',0.9);").unwrap();
    drop(conn);
    for needle in ["élodie collection", "concert favorite", "performer"] {
        let options = LibraryQueryOptions {
            query: Some(needle.into()),
            ..Default::default()
        };
        let page = query_items_page_with_options(&paths, 200, 0, &options).unwrap();
        assert_eq!(page.filtered_total, 1, "{needle}");
        assert_eq!(page.items[0].id, "tagged");
    }
}

#[test]
fn wp0341_single_history_searches_displayed_unicode_titles_with_exact_lineage_scope() {
    let (_dir, paths) = fixture();
    let conn = db::write_context(&paths).unwrap();
    for index in 0..205 {
        let id = format!("single-{index}");
        seed_item(&conn, &id, "Recent unrelated", 100 + index);
        conn.execute("INSERT INTO library_download_lineage(item_id,source_job_id,service,origin_kind,work_track,item_created_at_ms,recorded_at_ms) VALUES(?1,'fixture','youtube','single','youtube_single',?2,1)",params![id,100+index]).unwrap();
    }
    for (id, track, deleted, history_time) in [
        ("wanted-single", "youtube_single", false, 5000),
        ("wrong-track", "youtube_recurring", false, 6000),
        ("deleted-single", "youtube_single", true, 7000),
    ] {
        seed_item(&conn, id, "Old imported filename", 1);
        conn.execute("INSERT INTO library_download_lineage(item_id,source_job_id,service,origin_kind,work_track,item_created_at_ms,recorded_at_ms) VALUES(?1,'fixture','youtube','single',?2,?3,1)",params![id,track,history_time]).unwrap();
        conn.execute("INSERT INTO media_source_identity(service,media_id,canonical_url,library_item_id,created_at_ms,updated_at_ms) VALUES('youtube',?1,?2,?1,1,1)",params![id,format!("https://youtu.be/{id}")]).unwrap();
        conn.execute("INSERT INTO media_provider_metadata(service,media_id,raw_title,provider_name,quality_class,quality_rank,source_operation,observed_at_ms,updated_at_ms) VALUES('youtube',?1,'Étoile 공연','yt-dlp','remote_canonical',40,'fixture',1,1)",[id]).unwrap();
        if deleted {
            conn.execute(
                "UPDATE library_item SET file_status='operator_deleted' WHERE id=?1",
                [id],
            )
            .unwrap();
        }
    }
    drop(conn);
    let page = list_youtube_single_history(&paths, 200, 0, Some("ÉTOILE 공연"), None).unwrap();
    assert_eq!(page.filtered_total, 1);
    assert_eq!(page.canonical_total, 207);
    assert_eq!(page.items[0].id, "wanted-single");
    assert_eq!(page.items[0].title, "Étoile 공연");
    let unfiltered = list_youtube_single_history(&paths, 2, 0, None, None).unwrap();
    assert_eq!(
        unfiltered.items[0].id, "wanted-single",
        "canonical lineage time remains the history ordering source"
    );
    assert_eq!(
        unfiltered.filtered_total, 206,
        "deleted source remains preserved outside normal history"
    );
}
