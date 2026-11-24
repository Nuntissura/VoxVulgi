use super::*;
use crate::db;
use rusqlite::{params, OptionalExtension};
use uuid::Uuid;

pub fn list_tiktok_subscriptions(paths: &AppPaths) -> Result<Vec<TiktokSubscriptionRow>> {
    let conn = db::open_readonly(paths)?;
    let mut stmt = conn.prepare(&format!(
        "SELECT {SELECT_FIELDS} FROM tiktok_subscription ORDER BY active DESC, updated_at_ms DESC"
    ))?;
    let rows = stmt
        .query_map([], row_to_subscription)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn upsert_tiktok_subscription(
    paths: &AppPaths,
    req: TiktokSubscriptionUpsert,
) -> Result<TiktokSubscriptionRow> {
    upsert_tiktok_subscription_core(paths, req, false)
}

pub fn subscribe_tiktok_subscription(
    paths: &AppPaths,
    req: TiktokSubscriptionUpsert,
) -> Result<TiktokSubscriptionRow> {
    upsert_tiktok_subscription_core(paths, req, true)
}

fn upsert_tiktok_subscription_core(
    paths: &AppPaths,
    req: TiktokSubscriptionUpsert,
    preserve_existing: bool,
) -> Result<TiktokSubscriptionRow> {
    let is_create = req.id.is_none();
    let NormalizedTiktokSubscriptionInput {
        id, title, source_url, folder_map, output_dir_override,
        use_browser_cookies, browser_cookie_source, active, interval, max_items,
    } = normalize_upsert(req)?;
    let id = id.unwrap_or_else(|| Uuid::new_v4().to_string());
    let now = now_ms();
    let conn = db::write_context(paths)?;
    if preserve_existing && is_create {
        if let Some(row) = by_source(&conn, &source_url)? {
            return Ok(row);
        }
    }
    conn.execute(
        r#"INSERT INTO tiktok_subscription(id,title,source_url,folder_map,output_dir_override,use_browser_cookies,browser_cookie_source,active,refresh_interval_minutes,max_items_per_refresh,provider_name,provider_version,capability_epoch,created_at_ms,updated_at_ms)
VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,'yt-dlp',?11,1,?12,?12)
ON CONFLICT(source_url) DO UPDATE SET title=excluded.title,folder_map=excluded.folder_map,output_dir_override=excluded.output_dir_override,use_browser_cookies=excluded.use_browser_cookies,browser_cookie_source=excluded.browser_cookie_source,active=excluded.active,refresh_interval_minutes=excluded.refresh_interval_minutes,max_items_per_refresh=excluded.max_items_per_refresh,provider_version=excluded.provider_version,hold_reason=NULL,next_allowed_refresh_at_ms=NULL,updated_at_ms=excluded.updated_at_ms"#,
        params![id,title,source_url,folder_map,output_dir_override,use_browser_cookies as i64,browser_cookie_source,active as i64,interval,max_items,crate::pinned_dependency_manifest::manifest().yt_dlp_windows.version,now],
    )?;
    by_source(&conn, &source_url)?.ok_or_else(|| {
        EngineError::InstallFailed("failed to load saved TikTok subscription".to_string())
    })
}

pub fn delete_tiktok_subscription(paths: &AppPaths, id: &str) -> Result<()> {
    let conn = db::write_context(paths)?;
    let changed = conn.execute(
        "UPDATE tiktok_subscription SET active=0,hold_reason='Archived by operator',next_allowed_refresh_at_ms=NULL,updated_at_ms=?1 WHERE id=?2",
        params![now_ms(), id],
    )?;
    if changed == 0 {
        return Err(EngineError::InstallFailed(format!(
            "TikTok subscription not found: {id}"
        )));
    }
    Ok(())
}

pub fn queue_tiktok_subscription(paths: &AppPaths, id: &str) -> Result<Vec<jobs::JobRow>> {
    let conn = db::write_context(paths)?;
    let row = by_id(&conn, id)?.ok_or_else(|| {
        EngineError::InstallFailed(format!("TikTok subscription not found: {id}"))
    })?;
    if !row.active {
        return Err(EngineError::InstallFailed(
            "TikTok subscription is archived; reactivate it before queueing".to_string(),
        ));
    }
    drop(conn);
    queue_row(paths, &row)
}

pub fn queue_all_active_tiktok_subscriptions(paths: &AppPaths) -> Result<Vec<jobs::JobRow>> {
    if jobs::get_queue_control(paths)?.paused {
        return Ok(Vec::new());
    }
    let now = now_ms();
    let mut rows = list_tiktok_subscriptions(paths)?;
    rows.retain(|row| {
        row.active
            && row.hold_reason.is_none()
            && row.next_allowed_refresh_at_ms.unwrap_or(0) <= now
            && is_due(row, now)
    });
    rows.sort_by_key(|row| row.last_queued_at_ms.unwrap_or(i64::MIN));
    match rows.first() {
        Some(row) => queue_row(paths, row),
        None => Ok(Vec::new()),
    }
}

fn queue_row(paths: &AppPaths, row: &TiktokSubscriptionRow) -> Result<Vec<jobs::JobRow>> {
    let queued = vec![jobs::enqueue_tiktok_subscription_refresh_v1(
        paths,
        row.id.clone(),
        row.title.clone(),
        row.source_url.clone(),
        tiktok_subscription_output_dir(paths, row)?
            .to_string_lossy()
            .to_string(),
        0, // Normal refresh indexes the complete source; preserve the saved cap.
        if row.use_browser_cookies {
            row.browser_cookie_source.clone()
        } else {
            None
        },
    )?];
    let now = now_ms();
    let conn = db::write_context(paths)?;
    conn.execute(
        "UPDATE tiktok_subscription SET last_queued_at_ms=?1,last_attempt_at_ms=?1,updated_at_ms=?1 WHERE id=?2",
        params![now, row.id],
    )?;
    Ok(queued)
}

fn by_id(conn: &rusqlite::Connection, id: &str) -> Result<Option<TiktokSubscriptionRow>> {
    conn.query_row(
        &format!("SELECT {SELECT_FIELDS} FROM tiktok_subscription WHERE id=?1"),
        [id],
        row_to_subscription,
    )
    .optional()
    .map_err(Into::into)
}

fn by_source(conn: &rusqlite::Connection, source: &str) -> Result<Option<TiktokSubscriptionRow>> {
    conn.query_row(
        &format!("SELECT {SELECT_FIELDS} FROM tiktok_subscription WHERE source_url=?1"),
        [source],
        row_to_subscription,
    )
    .optional()
    .map_err(Into::into)
}

fn row_to_subscription(row: &rusqlite::Row<'_>) -> rusqlite::Result<TiktokSubscriptionRow> {
    Ok(TiktokSubscriptionRow {
        id: row.get(0)?,
        title: row.get(1)?,
        source_url: row.get(2)?,
        canonical_profile_id: row.get(3)?,
        folder_map: row.get(4)?,
        output_dir_override: row.get(5)?,
        use_browser_cookies: row.get::<_, i64>(6)? != 0,
        browser_cookie_source: row.get(7)?,
        active: row.get::<_, i64>(8)? != 0,
        refresh_interval_minutes: row.get(9)?,
        max_items_per_refresh: row.get(10)?,
        last_queued_at_ms: row.get(11)?,
        last_attempt_at_ms: row.get(12)?,
        last_success_at_ms: row.get(13)?,
        last_error_at_ms: row.get(14)?,
        last_error: row.get(15)?,
        consecutive_failures: row.get(16)?,
        next_allowed_refresh_at_ms: row.get(17)?,
        provider_name: row.get(18)?,
        provider_version: row.get(19)?,
        capability_epoch: row.get(20)?,
        last_failure_class: row.get(21)?,
        last_failure_message_hash: row.get(22)?,
        hold_reason: row.get(23)?,
        consecutive_successes: row.get(24)?,
        last_canonical_discovery_count: row.get(25)?,
        cursor_json: row.get(26)?,
        created_at_ms: row.get(27)?,
        updated_at_ms: row.get(28)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_subscribe_preserves_existing_settings_while_explicit_edits_update() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().to_path_buf());
        db::ensure_schema(&paths).unwrap();
        let original = TiktokSubscriptionUpsert {
            id: None, title: "Operator alias".into(), source_url: "https://www.tiktok.com/@creator".into(),
            folder_map: Some("operator_folder".into()), output_dir_override: Some(dir.path().join("archive").to_string_lossy().into_owned()),
            use_browser_cookies: true, browser_cookie_source: Some("firefox".into()), active: false,
            refresh_interval_minutes: Some(480), max_items_per_refresh: Some(97),
        };
        let first = upsert_tiktok_subscription(&paths, original.clone()).unwrap();
        let mut duplicate = original;
        duplicate.title = duplicate.source_url.clone(); duplicate.folder_map = None; duplicate.output_dir_override = None;
        duplicate.use_browser_cookies = false; duplicate.browser_cookie_source = None;
        duplicate.active = true; duplicate.refresh_interval_minutes = Some(60); duplicate.max_items_per_refresh = Some(30);
        let reused = subscribe_tiktok_subscription(&paths, duplicate.clone()).unwrap();
        assert_eq!(serde_json::to_value(&first).unwrap(), serde_json::to_value(&reused).unwrap());
        assert_eq!(serde_json::to_value(&first).unwrap(), serde_json::to_value(list_tiktok_subscriptions(&paths).unwrap().remove(0)).unwrap());
        duplicate.id = Some(first.id); duplicate.title = "Explicit edit".into();
        assert_eq!(upsert_tiktok_subscription(&paths, duplicate.clone()).unwrap().title, "Explicit edit");
        duplicate.id = None; duplicate.title = "Legacy upsert".into();
        assert_eq!(upsert_tiktok_subscription(&paths, duplicate).unwrap().title, "Legacy upsert");
    }

    #[test]
    fn tiktok_rows_are_provider_specific_and_survive_restart() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        db::ensure_schema(&paths).expect("schema");
        let saved = upsert_tiktok_subscription(
            &paths,
            TiktokSubscriptionUpsert {
                id: None,
                title: "Creator".to_string(),
                source_url: "https://www.tiktok.com/@creator".to_string(),
                folder_map: None,
                output_dir_override: None,
                use_browser_cookies: false,
                browser_cookie_source: None,
                active: true,
                refresh_interval_minutes: Some(30),
                max_items_per_refresh: Some(12),
            },
        )
        .expect("save");
        let cwd = std::env::current_dir().unwrap();
        let mut relative = saved.clone();
        relative.output_dir_override = Some("relative-tiktok".into());
        assert_eq!(tiktok_subscription_output_dir(&paths, &relative).unwrap(), paths.host_download_dir().join("relative-tiktok"));
        assert_eq!(std::env::current_dir().unwrap(), cwd);
        let invalid = AppPaths::new(dir.path().join("invalid-config"));
        std::fs::create_dir_all(invalid.config_dir()).unwrap();
        std::fs::write(invalid.feature_storage_roots_config_path(), "invalid json").unwrap();
        assert!(tiktok_subscription_output_dir(&invalid, &saved).is_err());
        assert_eq!(saved.max_items_per_refresh, 12);
        let conn = db::open_readonly(&paths).expect("db");
        let youtube_rows: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM youtube_subscription WHERE id=?1",
                [&saved.id],
                |row| row.get(0),
            )
            .expect("count");
        assert_eq!(youtube_rows, 0);
        drop(conn);
        assert_eq!(
            list_tiktok_subscriptions(&AppPaths::new(dir.path().to_path_buf()))
                .expect("list")
                .len(),
            1
        );

        let queued = queue_tiktok_subscription(&paths, &saved.id).expect("queue refresh");
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].job_type, "tiktok_subscription_refresh_v1");
        assert_eq!(queued[0].track, "tiktok_recurring");
        let params: serde_json::Value =
            serde_json::from_str(&queued[0].params_json).expect("refresh params");
        assert_eq!(params["max_items"], 0);
        assert_eq!(saved.max_items_per_refresh, 12);
        assert_eq!(params["source_page_url"], saved.source_url);

        delete_tiktok_subscription(&paths, &saved.id).expect("archive subscription");
        let archived = list_tiktok_subscriptions(&paths).expect("list archived");
        assert_eq!(
            archived.len(),
            1,
            "archive must retain the subscription row"
        );
        assert!(!archived[0].active);
        assert_eq!(
            archived[0].hold_reason.as_deref(),
            Some("Archived by operator")
        );
        assert!(
            queue_tiktok_subscription(&paths, &saved.id).is_err(),
            "archived subscriptions must not enqueue work"
        );
        assert_eq!(
            jobs::list_jobs(&paths, 10, 0).expect("retained jobs").len(),
            1,
            "archive must retain existing job history"
        );
    }
}
