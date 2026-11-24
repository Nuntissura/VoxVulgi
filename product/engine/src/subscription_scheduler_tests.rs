use super::*;

fn seed_job(conn: &rusqlite::Connection, id: &str, kind: &str, status: &str, params: &str, batch: Option<&str>, created: i64) {
    conn.execute("INSERT INTO job(id,type,status,progress,params_json,batch_id,created_at_ms,logs_path,track) VALUES(?1,?2,?3,0,?4,?5,?6,'','youtube_recurring')", params![id,kind,status,params,batch,created]).unwrap();
}

#[test]
fn wp0341_subscription_children_wait_for_index_then_follow_global_order_across_chunks() {
    let directory = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(directory.path().to_path_buf());
    db::ensure_schema(&paths).unwrap();
    {
        let mut conn = db::write_context(&paths).unwrap();
        let tx = conn.transaction().unwrap();
        seed_job(&tx,"parent","youtube_subscription_refresh_v1","running","{}",None,5);
        for ordinal in (1..=1502).rev() {
            let params = serde_json::json!({"url":format!("https://example.com/video/{ordinal}"),"subscription_id":"source","subscription_order":ordinal,"subscription_batch_created_at_ms":10});
            seed_job(&tx,&format!("child-{ordinal:04}"),"download_direct_url","queued",&params.to_string(),Some("parent"),20);
        }
        seed_job(&tx,"next-source","download_direct_url","queued",r#"{"url":"https://example.com/next","subscription_order":1,"subscription_batch_created_at_ms":11}"#,None,20);
        tx.commit().unwrap();
    }
    let before = fetch_queued_jobs_for_track_and_type(&paths,JobTrack::YoutubeRecurring,"download_direct_url",3).unwrap();
    assert_eq!(before.iter().map(|row|row.0.as_str()).collect::<Vec<_>>(), ["next-source"]);
    assert!(matches!(claim_job_for_track_controlled(&paths,"child-0001",JobTrack::YoutubeRecurring,|_|Ok(()),|_|panic!("index predecessor must block before filesystem work")).unwrap(),DispatchClaimOutcome::DeferredChanged));
    for stopped in ["failed","canceled"] {
        {
            let conn = db::write_context(&paths).unwrap();
            conn.execute("UPDATE job SET status=?1 WHERE id='parent'",[stopped]).unwrap();
        }
        assert_eq!(fetch_queued_jobs_for_track_and_type(&paths,JobTrack::YoutubeRecurring,"download_direct_url",3).unwrap().iter().map(|row|row.0.as_str()).collect::<Vec<_>>(),["next-source"]);
        assert_eq!(claim_job_for_track_controlled(&paths,"child-0001",JobTrack::YoutubeRecurring,|_|Ok(()),|_|panic!("stopped indexing must not release transfers")).unwrap(),DispatchClaimOutcome::DeferredChanged);
    }
    {
        let conn = db::write_context(&paths).unwrap();
        conn.execute("UPDATE job SET status='succeeded' WHERE id='parent'",[]).unwrap();
    }
    let all = fetch_queued_jobs_for_track_and_type(&paths,JobTrack::YoutubeRecurring,"download_direct_url",1503).unwrap();
    assert_eq!(all.len(),1503);
    for (index,row) in all[..1502].iter().enumerate() {
        assert_eq!(row.0,format!("child-{:04}",index+1));
    }
    assert_eq!(all[1502].0,"next-source");
    let conn = db::open_readonly(&paths).unwrap();
    assert_eq!(conn.query_row("SELECT COUNT(*) FROM job WHERE created_at_ms=20",[],|row|row.get::<_,i64>(0)).unwrap(),1503);
    let plan = conn.prepare(&format!("EXPLAIN QUERY PLAN {ORDERED_SUBSCRIPTION_DOWNLOAD_SQL}")).unwrap()
        .query_map(params![5,"youtube_recurring"], |row| row.get::<_,String>(3)).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap().join("\n");
    assert!(plan.contains("idx_job_subscription_publication_order"),"{plan}");
}

#[test]
fn wp0341_instagram_and_tiktok_share_index_barrier_and_publication_order() {
    let directory = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(directory.path().to_path_buf());
    db::ensure_schema(&paths).unwrap();
    for (track, parent_type) in [
        (JobTrack::InstagramRecurring, "instagram_subscription_refresh_v1"),
        (JobTrack::TiktokRecurring, "tiktok_subscription_refresh_v1"),
    ] {
        let parent = format!("parent-{}",track.as_str());
        let newest = format!("newest-{}",track.as_str());
        let older = format!("older-{}",track.as_str());
        {
            let mut conn = db::write_context(&paths).unwrap();
            let tx = conn.transaction().unwrap();
            seed_job(&tx,&parent,parent_type,"running","{}",None,1);
            for (id,ordinal,created) in [(&older,1,2),(&newest,0,3)] {
                seed_job(&tx,id,"download_direct_url","queued",&serde_json::json!({"url":"https://fixture.invalid/video.mkv","subscription_order":ordinal,"subscription_batch_created_at_ms":10}).to_string(),Some(&parent),created);
                tx.execute("UPDATE job SET track=?1 WHERE id=?2",params![track.as_str(),id]).unwrap();
            }
            tx.commit().unwrap();
        }
        assert!(fetch_queued_jobs_for_track_and_type(&paths,track,"download_direct_url",10).unwrap().is_empty());
        assert!(fetch_queued_jobs_for_track(&paths,track,10).unwrap().is_empty(),"actual provider worker must filter active-parent children before its limit");
        assert_eq!(claim_job_for_track_controlled(&paths,&newest,track,|_|Ok(()),|_|panic!("no path probe during source indexing")).unwrap(),DispatchClaimOutcome::DeferredChanged);
        {
            let conn = db::write_context(&paths).unwrap();
            conn.execute("UPDATE job SET status='succeeded' WHERE id=?1",[&parent]).unwrap();
        }
        let rows=fetch_queued_jobs_for_track_and_type(&paths,track,"download_direct_url",10).unwrap();
        let expected=vec![newest,older];
        assert_eq!(rows.into_iter().map(|row|row.0).collect::<Vec<_>>(),expected);
        assert_eq!(fetch_queued_jobs_for_track(&paths,track,10).unwrap().into_iter().map(|row|row.0).collect::<Vec<_>>(),expected,"actual generic provider worker must use publication ordering");
    }
}

#[test]
fn wp0341_subscription_parent_gate_rechecks_inside_writer_admission() {
    let directory = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(directory.path().to_path_buf());
    db::ensure_schema(&paths).unwrap();
    {
        let conn = db::write_context(&paths).unwrap();
        seed_job(&conn,"parent","youtube_subscription_refresh_v1","succeeded","{}",None,1);
        seed_job(&conn,"child","download_direct_url","queued",r#"{"url":"https://example.com/unstarted","subscription_id":"source"}"#,Some("parent"),2);
    }
    let result = claim_job_for_track_controlled(&paths,"child",JobTrack::YoutubeRecurring,|_| {
        let conn = db::write_context(&paths)?;
        conn.execute("UPDATE job SET status='running' WHERE id='parent'",[])?;
        Ok(())
    },|_|library::MediaPathObservation::Missing).unwrap();
    assert!(matches!(result,DispatchClaimOutcome::DeferredChanged));
    assert_eq!(get_job(&paths,"child").unwrap().unwrap().status,JobStatus::Queued);
}

#[test]
fn wp0341_stopped_publication_cancels_children_releases_claims_and_refuses_late_inserts() {
    let directory = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(directory.path().to_path_buf());
    db::ensure_schema(&paths).unwrap();
    for (parent,status) in [("canceled-parent","canceled"),("failed-parent","failed")] {
        let child=format!("child-{parent}");
        {
            let conn=db::write_context(&paths).unwrap();
            seed_job(&conn,parent,"youtube_subscription_refresh_v1","running","{}",None,1);
            seed_job(&conn,&child,"download_direct_url","queued",r#"{"url":"https://example.com/old.mkv"}"#,Some(parent),2);
            conn.execute("INSERT INTO media_source_identity(service,media_id,canonical_url,active_job_id,created_at_ms,updated_at_ms) VALUES('web',?1,'https://example.com/old.mkv',?1,1,1)",[&child]).unwrap();
        }
        if status=="canceled" { cancel_job(&paths,parent).unwrap(); }
        else { set_failed(&paths,parent,"Index publication failed").unwrap(); }
        assert_eq!(get_job(&paths,&child).unwrap().unwrap().status,JobStatus::Canceled);
        {
            let conn=db::open_readonly(&paths).unwrap();
            assert!(conn.query_row("SELECT active_job_id IS NULL FROM media_source_identity WHERE media_id=?1",[&child],|row|row.get::<_,bool>(0)).unwrap());
            assert!(subscription_publication::require_running_parent(&conn,parent).is_err());
        }
        let url=format!("https://example.com/{parent}.mkv");
        let source=library::canonical_media_source(&url).unwrap();
        let preset=resolve_download_preset(&paths,None).unwrap();
        assert!(enqueue_download_targets_batch_ordered(&paths,vec![DownloadTarget { provider:DOWNLOAD_PROVIDER_DIRECT_HTTP,url,canonical_source_url:None }],None,None,false,None,&preset,Some(parent.into()),Some("source".into()),HashSet::new(),HashSet::new(),None,Some(SubscriptionOrder { first_ordinal:0,batch_created_at_ms:3 })).is_err());
        let conn=db::open_readonly(&paths).unwrap();
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM job WHERE batch_id=?1",[parent],|row|row.get::<_,i64>(0)).unwrap(),1,"late publication must not create another job");
        assert!(conn.query_row("SELECT active_job_id IS NULL FROM media_source_identity WHERE service=?1 AND media_id=?2",params![source.service,source.media_id],|row|row.get::<_,bool>(0)).unwrap(),"late publication must release its pre-insert identity claim");
    }
}

#[test]
fn wp0341_restarted_index_rebuilds_unpublished_prefix_with_newly_discovered_newest_first() {
    let directory=tempfile::tempdir().unwrap();
    let paths=AppPaths::new(directory.path().to_path_buf());
    db::ensure_schema(&paths).unwrap();
    {
        let conn=db::write_context(&paths).unwrap();
        seed_job(&conn,"restart-parent","tiktok_subscription_refresh_v1","running",r#"{"subscription_id":"source"}"#,None,1);
        conn.execute("UPDATE job SET track='tiktok_recurring' WHERE id='restart-parent'",[]).unwrap();
    }
    let target=|id:u64|DownloadTarget { provider:DOWNLOAD_PROVIDER_YOUTUBE_YT_DLP,url:format!("https://www.tiktok.com/@fixture/video/{id}"),canonical_source_url:None };
    let older=target(7777770000000000001);
    let old_prefix=provider_index::enqueue_targets(&paths,vec![older.clone()],"unused-target",None,"restart-parent","source","Fixture","https://www.tiktok.com/@fixture").unwrap();
    assert_eq!(old_prefix.len(),1);
    subscription_publication::begin_index(&paths,"restart-parent").unwrap();
    assert_eq!(get_job(&paths,&old_prefix[0].id).unwrap().unwrap().status,JobStatus::Canceled);
    let newest=target(7777770000000000002);
    let rebuilt=provider_index::enqueue_targets(&paths,vec![newest,older],"unused-target",None,"restart-parent","source","Fixture","https://www.tiktok.com/@fixture").unwrap();
    assert_eq!(rebuilt.len(),2);
    assert_eq!(rebuilt[1].id,old_prefix[0].id,"restart retains the canonical video job identity");
    set_succeeded(&paths,"restart-parent").unwrap();
    let ready=fetch_queued_jobs_for_track(&paths,JobTrack::TiktokRecurring,10).unwrap();
    assert_eq!(ready.iter().map(|row|row.0.as_str()).collect::<Vec<_>>(),rebuilt.iter().map(|row|row.id.as_str()).collect::<Vec<_>>());
}

#[test]
fn wp0341_all_direct_provider_tombstones_block_execution_without_touching_other_services() {
    let directory = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(directory.path().to_path_buf());
    db::ensure_schema(&paths).unwrap();
    for (index,(url,track)) in [
        ("https://www.instagram.com/p/ABCDEF/",JobTrack::InstagramSingle),
        ("https://www.tiktok.com/@fixture/video/1234567890123456789",JobTrack::TiktokSingle),
        ("https://example.com/resource.webm",JobTrack::OtherVideo),
    ].into_iter().enumerate() {
        let source = library::canonical_media_source(url).unwrap();
        let id = format!("job-{index}");
        let item = format!("item-{index}");
        {
            let conn = db::write_context(&paths).unwrap();
            conn.execute("INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path,file_status) VALUES(?1,1,'url_direct',?2,'Deleted','absent','operator_deleted')",params![item,url]).unwrap();
            seed_job(&conn,&id,"download_direct_url","queued",&serde_json::json!({"url":url}).to_string(),None,2);
            conn.execute("UPDATE job SET track=?1 WHERE id=?2",params![track.as_str(),id]).unwrap();
            conn.execute("INSERT INTO media_source_identity(service,media_id,canonical_url,library_item_id,active_job_id,created_at_ms,updated_at_ms) VALUES(?1,?2,?3,?4,?5,1,1)",params![source.service,source.media_id,source.canonical_url,item,id]).unwrap();
            conn.execute("INSERT INTO media_source_identity(service,media_id,canonical_url,active_job_id,created_at_ms,updated_at_ms) VALUES('youtube',?1,?2,'untouched',1,1)",params![source.media_id,format!("https://fixture.invalid/{index}")]).unwrap();
        }
        let result=claim_job_for_track_controlled(&paths,&id,track,|_|Ok(()),|_|panic!("deleted source must not probe filesystem")).unwrap();
        assert_eq!(result,DispatchClaimOutcome::SkippedOperatorDeleted);
        assert_eq!(get_job(&paths,&id).unwrap().unwrap().status,JobStatus::Canceled);
        let conn=db::open_readonly(&paths).unwrap();
        assert_eq!(conn.query_row("SELECT active_job_id FROM media_source_identity WHERE service='youtube' AND media_id=?1",[source.media_id],|row|row.get::<_,String>(0)).unwrap(),"untouched");
    }
}
