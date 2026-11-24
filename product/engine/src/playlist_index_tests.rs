use super::*;

pub(super) fn video(index: usize, published: Option<i64>) -> IndexedVideo {
    let media_id = format!("idx{index:08}");
    let url = format!("https://www.youtube.com/watch?v={media_id}");
    IndexedVideo {
        source: library::CanonicalMediaSource {
            service: "youtube".into(),
            media_id,
            canonical_url: url.clone(),
        },
        url,
        title: Some(format!("Video {index}")),
        published_at_ms: published,
    }
}

pub(super) fn fixture(
    count: usize,
) -> (
    tempfile::TempDir,
    AppPaths,
    subscriptions::YoutubeSubscriptionRow,
    YoutubeSubscriptionRefreshV1Params,
) {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(dir.path().join("app_data"));
    db::ensure_schema(&paths).unwrap();
    let mut conn = db::write_context(&paths).unwrap();
    let tx = conn.transaction().unwrap();
    tx.execute("INSERT INTO youtube_subscription(id,title,source_url,folder_map,created_at_ms,updated_at_ms) VALUES('source','Fixture source','https://www.youtube.com/playlist?list=PL_fixture','fixture',1,1)",[]).unwrap();
    tx.execute("INSERT INTO job(id,type,status,progress,params_json,created_at_ms,started_at_ms,logs_path,track) VALUES('refresh','youtube_subscription_refresh_v1','running',0,'{\"subscription_id\":\"source\"}',1,10,'fixture.log','youtube_recurring')",[]).unwrap();
    for index in 0..count {
        let video = video(index, None);
        tx.execute("INSERT INTO media_provider_metadata(service,media_id,raw_title,published_at_ms,provider_name,quality_class,quality_rank,source_operation,observed_at_ms,updated_at_ms) VALUES('youtube',?1,?2,?3,'yt-dlp','remote_canonical',40,'single_download',1,1)",
            params![video.source.media_id,video.title,(index as i64+1)*1000]).unwrap();
    }
    tx.commit().unwrap();
    drop(conn);
    let sub = subscriptions::get_youtube_subscription_by_id(&paths, "source")
        .unwrap()
        .unwrap();
    let params = YoutubeSubscriptionRefreshV1Params {
        subscription_id: "source".into(),
        source_display_name: Some(sub.title.clone()),
        source_page_url: Some(sub.source_url.clone()),
        max_items: None,
        output_dir: None,
        preset_id: None,
    };
    (dir, paths, sub, params)
}

fn expansion(count: usize, complete: bool) -> FlatPlaylistExpansion {
    FlatPlaylistExpansion {
        entries: (0..count)
            .map(|index| {
                let video = video(index, None);
                (video.url, video.title)
            })
            .collect(),
        items: Vec::new(),
        source_title: Some("Actual provider source title".into()),
        source_complete: complete,
        unreadable_entries: 0,
        coverage_error: None,
    }
}

pub(super) fn context<'a>(
    paths: &'a AppPaths,
    sub: &'a subscriptions::YoutubeSubscriptionRow,
    params: &'a YoutubeSubscriptionRefreshV1Params,
    output: &'a Path,
    archived: &'a HashSet<String>,
) -> IndexContext<'a> {
    IndexContext {
        paths,
        job_id: "refresh",
        sub,
        params,
        auth_cookie: None,
        auth_key: None,
        use_browser_cookies: false,
        browser_source: None,
        output_dir: output,
        archived,
        sleep_requests_secs: 0,
    }
}

#[test]
fn wp0341_subscription_flat_index_is_unlimited_by_default_and_partial_by_explicit_intent() {
    let full = flat_metadata_args(
        "https://www.youtube.com/playlist?list=fixture",
        effective_limit(None, false),
    );
    assert!(!full.iter().any(|arg| arg == "--playlist-end"));
    assert!(full.iter().any(|arg| arg == "--skip-download"));
    assert!(full.iter().any(|arg| arg == "--no-lazy-playlist"));
    assert_eq!(effective_limit(Some(1800), false), Some(1800));
    assert_eq!(effective_limit(None, true), Some(1));
    assert_eq!(effective_limit(Some(1800), true), Some(1));
}

#[test]
fn wp0341_subscription_dates_are_resolved_before_ordering_with_unknown_entries_retained() {
    let videos = vec![
        video(1, Some(100)),
        video(2, None),
        video(3, Some(300)),
        video(4, None),
    ];
    let mut resolved = Vec::new();
    let (dated, held) = resolve_dates(
        videos,
        |video| {
            resolved.push(video.source.media_id.clone());
            Ok(if video.source.media_id == "idx00000002" {
                DateResolution::Known(200)
            } else {
                DateResolution::Held("Publication timestamp unavailable".into())
            })
        },
        |_, _| Ok(()),
    )
    .unwrap();
    assert_eq!(resolved, vec!["idx00000002", "idx00000004"]);
    assert_eq!(
        dated
            .iter()
            .map(|video| video.video.source.media_id.as_str())
            .collect::<Vec<_>>(),
        vec!["idx00000003", "idx00000002", "idx00000001"]
    );
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].media_id, "idx00000004");
    let failure = resolve_dates(
        vec![video(1, Some(100)), video(2, None)],
        |_| Err(EngineError::InstallFailed("HTTP429".into())),
        |_, _| Ok(()),
    );
    assert!(
        failure.is_err(),
        "network failure must prevent publication of even the earlier known subset"
    );
    assert!(!metadata_is_unavailable(
        "sign in to confirm you're not a bot"
    ));
    assert!(!metadata_is_unavailable("HTTP Error429: Too Many Requests"));
    assert!(metadata_is_unavailable("Private video"));
    assert!(!metadata_is_unavailable(
        "Private video: sign in to confirm your account"
    ));
}

#[test]
fn wp0341_subscription_full_index_queues_beyond1500_with_global_newest_ordinals() {
    let (dir, paths, sub, params) = fixture(1503);
    let database = db::AppDatabase::for_paths(&paths).unwrap();
    let mut maintenance = database.start_checkpoint_maintenance().unwrap();
    let mut reuse = database.start_connection_reuse().unwrap();
    let mut receipt =
        SubscriptionIndexReceipt::begin(&paths, "refresh", "source", None, false).unwrap();
    let archived = HashSet::new();
    let outcome = prepare_and_enqueue(
        context(
            &paths,
            &sub,
            &params,
            &dir.path().join("downloads"),
            &archived,
        ),
        expansion(1503, true),
        &mut receipt,
    )
    .unwrap();
    assert!(outcome.complete);
    assert_eq!(outcome.upstream, 1503);
    assert_eq!(outcome.queued, 1503);
    let conn = db::open_readonly(&paths).unwrap();
    let mut statement=conn.prepare("SELECT params_json FROM job WHERE type='download_direct_url' ORDER BY json_extract(params_json,'$.subscription_order')").unwrap();
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(|row| serde_json::from_str::<DownloadDirectUrlParams>(&row.unwrap()).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 1503);
    let cohort = rows[0].subscription_batch_created_at_ms.unwrap();
    for (index, row) in rows.iter().enumerate() {
        assert_eq!(row.subscription_order, Some(index as u64 + 1));
        assert_eq!(row.subscription_batch_created_at_ms, Some(cohort));
        assert_eq!(row.subscription_id.as_deref(), Some("source"));
        assert_eq!(
            subscriptions::youtube_video_id_from_url(&row.url).unwrap(),
            format!("idx{:08}", 1502 - index)
        );
    }
    let memberships: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM media_source_membership WHERE source_subscription_id='source'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let discovered: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM provider_subscription_item WHERE subscription_id='source'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(memberships, 1503);
    assert_eq!(discovered, 1503);
    let stored = subscription_index_status(&paths, "refresh")
        .unwrap()
        .unwrap();
    assert!(stored.source_complete && stored.ordering_complete);
    assert_eq!(stored.queued, 1503);
    drop(statement);
    drop(conn);
    let original = db::open_readonly(&paths).unwrap().query_row("SELECT id,params_json,created_at_ms FROM job WHERE type='download_direct_url' AND json_extract(params_json,'$.subscription_order')=1501", [], |row| Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,i64>(2)?))).unwrap();
    db::write_context(&paths)
        .unwrap()
        .execute(
            "UPDATE job SET status='failed',error='fixture transfer failure' WHERE id=?1",
            [&original.0],
        )
        .unwrap();
    let retried = retry_job(&paths, &original.0).unwrap();
    assert_eq!(retried.id, original.0);
    assert_eq!(retried.params_json, original.1);
    assert_eq!(retried.created_at_ms, original.2);
    let retried_params: DownloadDirectUrlParams =
        serde_json::from_str(&retried.params_json).unwrap();
    assert_eq!(retried_params.subscription_order, Some(1501));
    assert_eq!(
        retried_params.subscription_batch_created_at_ms,
        Some(cohort)
    );
    reuse.begin_explicit_shutdown();
    assert!(
        maintenance
            .stop_and_join(Duration::from_secs(10))
            .unwrap()
            .joined
    );
    database
        .shutdown_and_drain(Duration::from_secs(10))
        .unwrap();
    drop(reuse);
}

#[test]
fn wp0341_subscription_partial_and_canary_indexes_preserve_membership_but_queue_no_children() {
    for canary in [false, true] {
        let (dir, paths, sub, params) = fixture(3);
        let mut receipt = SubscriptionIndexReceipt::begin(
            &paths,
            "refresh",
            "source",
            if canary { None } else { Some(3) },
            canary,
        )
        .unwrap();
        let archived = HashSet::new();
        let outcome = prepare_and_enqueue(
            context(
                &paths,
                &sub,
                &params,
                &dir.path().join("downloads"),
                &archived,
            ),
            expansion(3, false),
            &mut receipt,
        )
        .unwrap();
        assert!(!outcome.complete);
        assert_eq!(outcome.queued, 0);
        assert_eq!(outcome.canary_followup, canary);
        let conn = db::open_readonly(&paths).unwrap();
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM job WHERE type='download_direct_url'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM media_source_membership WHERE source_subscription_id='source'",[],|row|row.get::<_,i64>(0)).unwrap(),3);
        assert!(!receipt.source_complete);
        assert!(receipt.partial_reason.is_some());
    }
}

#[test]
fn wp0341_subscription_status_rejects_stale_attempt_receipts_and_streams_real_index_phase() {
    let (_dir, paths, _sub, _params) = fixture(0);
    let _receipt =
        SubscriptionIndexReceipt::begin(&paths, "refresh", "source", None, false).unwrap();
    observe_index_line(
        &paths,
        "refresh",
        br#"{"id":"idx00000001","title":"Actual index entry"}"#,
    );
    let activity = crate::job_activity::get(&paths, "refresh").unwrap();
    assert_eq!(activity.phase, "indexing");
    assert_eq!(activity.total_bytes, None);
    assert!(activity.lines.back().unwrap().contains("1 videos found"));
    assert!(subscription_index_status(&paths, "refresh")
        .unwrap()
        .is_some());
    for job_type in [
        "instagram_subscription_refresh_v1",
        "tiktok_subscription_refresh_v1",
    ] {
        db::write_context(&paths)
            .unwrap()
            .execute("UPDATE job SET type=?1 WHERE id='refresh'", [job_type])
            .unwrap();
        assert!(
            subscription_index_status(&paths, "refresh")
                .unwrap()
                .is_some(),
            "{job_type}"
        );
    }
    db::write_context(&paths)
        .unwrap()
        .execute(
            "UPDATE job SET attempt_no=2,started_at_ms=NULL,status='queued' WHERE id='refresh'",
            [],
        )
        .unwrap();
    assert!(subscription_index_status(&paths, "refresh")
        .unwrap()
        .is_none());
    assert!(subscription_index_status(&paths, "../bad").is_err());
}

#[test]
fn wp0341_source_title_and_metadata_coverage_come_from_structured_provider_values() {
    let stdout=b"{\"id\":\"idx00000001\",\"url\":\"https://youtu.be/idx00000001\",\"playlist_title\":\"Actual playlist\",\"title\":\"Video title\"}\n";
    assert_eq!(
        observed_source_title("https://www.youtube.com/playlist?list=fixture", stdout).as_deref(),
        Some("Actual playlist")
    );
    assert_eq!(unreadable_index_entries(stdout), 0);
    assert_eq!(unreadable_index_entries(b"not-json\n"), 1);
    assert_eq!(unreadable_index_entries(b"{\"id\":\"missing-url\"}\n"), 1);
}

#[test]
fn wp0341_source_index_errors_retain_classification_and_only_exact_unavailable_can_be_partial() {
    assert!(check_source_index_output(b"malformed-json", b"")
        .unwrap_err()
        .to_string()
        .contains("malformed structured metadata"));
    assert!(source_coverage_error(b"WARNING: ordinary warning")
        .unwrap()
        .is_none());
    let unavailable = source_coverage_error(b"ERROR: [youtube] idx00000001: Private video")
        .unwrap()
        .unwrap();
    assert!(unavailable.contains("idx00000001: Private video"));
    for error in [
        "ERROR: [youtube] idx00000001: Private video: sign in to confirm your account",
        "ERROR: [youtube] idx00000001: HTTP Error 429: Too Many Requests",
        "ERROR: [youtube] idx00000001: connection reset",
        "ERROR: malformed extractor response",
        "ERROR: [youtube] unknown: Private video",
    ] {
        let result = source_coverage_error(error.as_bytes())
            .unwrap_err()
            .to_string();
        assert!(result.contains(error), "{result}");
    }
    let (dir, paths, sub, params) = fixture(1);
    let mut receipt =
        SubscriptionIndexReceipt::begin(&paths, "refresh", "source", None, true).unwrap();
    let mut partial = expansion(1, false);
    partial.coverage_error = Some(unavailable.clone());
    let archived = HashSet::new();
    let result = prepare_and_enqueue(
        context(
            &paths,
            &sub,
            &params,
            &dir.path().join("downloads"),
            &archived,
        ),
        partial,
        &mut receipt,
    )
    .unwrap();
    assert!(!result.complete);
    assert!(
        !result.canary_followup,
        "unavailable safety sample cannot schedule an endless identical canary loop"
    );
    assert_eq!(result.queued, 0);
    assert!(receipt.partial_reason.unwrap().contains(&unavailable));
}

#[test]
fn wp0341_latest_source_index_uses_canonical_source_scope_and_current_attempt() {
    let (_dir, paths, _sub, _params) = fixture(0);
    SubscriptionIndexReceipt::begin(&paths, "refresh", "source", None, false).unwrap();
    assert_eq!(
        latest_subscription_index_status(&paths, "source")
            .unwrap()
            .unwrap()
            .job_id,
        "refresh"
    );
    {
        let conn = db::write_context(&paths).unwrap();
        conn.execute("INSERT INTO job(id,type,status,progress,params_json,created_at_ms,logs_path,track) VALUES('unrelated','instagram_subscription_refresh_v1','queued',0,'{\"subscription_id\":\"other\"}',2,'fixture.log','instagram_recurring'),('malformed','youtube_subscription_refresh_v1','queued',0,'{',3,'fixture.log','youtube_recurring')",[]).unwrap();
    }
    assert_eq!(
        latest_subscription_index_status(&paths, "source")
            .unwrap()
            .unwrap()
            .job_id,
        "refresh"
    );
    {
        let conn = db::write_context(&paths).unwrap();
        conn.execute("INSERT INTO job(id,type,status,progress,params_json,created_at_ms,started_at_ms,logs_path,track) VALUES('latest','instagram_subscription_refresh_v1','running',0,'{\"subscription_id\":\"source\"}',4,20,'fixture.log','instagram_recurring')",[]).unwrap();
    }
    assert!(latest_subscription_index_status(&paths, "source")
        .unwrap()
        .is_none());
    SubscriptionIndexReceipt::begin(&paths, "latest", "source", None, false).unwrap();
    assert_eq!(
        latest_subscription_index_status(&paths, "source")
            .unwrap()
            .unwrap()
            .job_id,
        "latest"
    );
    db::write_context(&paths).unwrap().execute("UPDATE job SET attempt_no=attempt_no+1,status='queued',started_at_ms=NULL WHERE id='latest'",[]).unwrap();
    assert!(latest_subscription_index_status(&paths, "source")
        .unwrap()
        .is_none());
    assert!(latest_subscription_index_status(&paths, "missing")
        .unwrap()
        .is_none());
    assert_eq!(
        db::AppDatabase::for_paths(&paths)
            .unwrap()
            .snapshot()
            .active_readers,
        0
    );
}

#[test]
fn wp0341_ordered_source_enqueue_observes_parent_cancellation_before_claiming_children() {
    let (dir, paths, _sub, _params) = fixture(1);
    db::write_context(&paths)
        .unwrap()
        .execute("UPDATE job SET status='canceled' WHERE id='refresh'", [])
        .unwrap();
    let result = enqueue_download_direct_url_batch_ordered_with_subscription(
        &paths,
        vec![video(0, None).url],
        Some(DOWNLOAD_PROVIDER_YOUTUBE_YT_DLP.into()),
        None,
        Some(dir.path().join("downloads").to_string_lossy().into_owned()),
        Some(false),
        None,
        None,
        Some("refresh".into()),
        Some("source".into()),
        Vec::new(),
        Vec::new(),
        Some(SubscriptionOrder {
            first_ordinal: 1,
            batch_created_at_ms: 1,
        }),
    );
    assert!(result.is_err());
    assert_eq!(
        db::open_readonly(&paths)
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM job WHERE type='download_direct_url'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
}
