use super::*;
use crate::db;
use rusqlite::{params, OptionalExtension};
use uuid::Uuid;

pub fn list_instagram_subscriptions(paths: &AppPaths) -> Result<Vec<InstagramSubscriptionRow>> {
    // WP-0224: read-only connection bypasses the job-runner write queue.
    let conn = db::open_readonly(paths)?;

    let mut stmt = conn.prepare(
        r#"
SELECT
  id,
  title,
  source_url,
  canonical_profile_id,
  folder_map,
  output_dir_override,
  use_browser_cookies,
  browser_cookie_source,
  active,
  refresh_interval_minutes,
  max_items_per_refresh,
  include_posts,
  include_reels,
  include_stories,
  last_attempt_at_ms,
  last_success_at_ms,
  last_error_at_ms,
  last_error,
  consecutive_failures,
  next_allowed_refresh_at_ms,
  provider_name,
  provider_version,
  capability_epoch,
  last_failure_class,
  last_failure_message_hash,
  hold_reason,
  consecutive_successes,
  last_canonical_discovery_count,
  cursor_json,
  last_queued_at_ms,
  created_at_ms,
  updated_at_ms
FROM instagram_subscription
ORDER BY active DESC, updated_at_ms DESC, created_at_ms DESC
"#,
    )?;
    let rows = stmt
        .query_map([], row_to_subscription)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(hydrate_auth_session_flags(paths, rows))
}

pub fn upsert_instagram_subscription(
    paths: &AppPaths,
    req: InstagramSubscriptionUpsert,
) -> Result<InstagramSubscriptionRow> {
    upsert_instagram_subscription_core(paths, req, false)
}

pub fn subscribe_instagram_subscription(
    paths: &AppPaths,
    req: InstagramSubscriptionUpsert,
) -> Result<InstagramSubscriptionRow> {
    upsert_instagram_subscription_core(paths, req, true)
}

fn upsert_instagram_subscription_core(
    paths: &AppPaths,
    req: InstagramSubscriptionUpsert,
    preserve_existing: bool,
) -> Result<InstagramSubscriptionRow> {
    let normalized = normalize_upsert(req)?;
    let conn = db::write_context(paths)?;
    if preserve_existing && normalized.id.is_none() {
        if let Some(mut row) = subscription_by_source_url_conn(&conn, &normalized.source_url)? {
            drop(conn);
            row.auth_session_configured = instagram_subscription_has_auth_session(paths, &row.id);
            return Ok(row);
        }
    }
    let now = now_ms();
    let input_id = normalized.id.clone();
    let mut updated_existing = false;

    if let Some(id) = input_id.as_deref() {
        let changed = conn.execute(
            r#"
UPDATE instagram_subscription
SET
  title = ?1,
  source_url = ?2,
  folder_map = ?3,
  output_dir_override = ?4,
  use_browser_cookies = ?5,
  browser_cookie_source = ?6,
  active = ?7,
  refresh_interval_minutes = ?8,
  max_items_per_refresh = ?9,
  include_posts = ?10,
  include_reels = ?11,
  include_stories = ?12,
  hold_reason = NULL,
  next_allowed_refresh_at_ms = NULL,
  updated_at_ms = ?13
WHERE id = ?14
"#,
            params![
                normalized.title,
                normalized.source_url,
                normalized.folder_map,
                normalized.output_dir_override,
                bool_to_i64(normalized.use_browser_cookies),
                normalized.browser_cookie_source,
                bool_to_i64(normalized.active),
                normalized.refresh_interval_minutes,
                normalized.max_items_per_refresh,
                bool_to_i64(normalized.include_posts),
                bool_to_i64(normalized.include_reels),
                bool_to_i64(normalized.include_stories),
                now,
                id,
            ],
        )?;
        updated_existing = changed > 0;
    }

    if !updated_existing {
        let id = input_id.unwrap_or_else(|| Uuid::new_v4().to_string());
        conn.execute(
            r#"
INSERT INTO instagram_subscription (
  id,
  title,
  source_url,
  folder_map,
  output_dir_override,
  use_browser_cookies,
  browser_cookie_source,
  active,
  refresh_interval_minutes,
  max_items_per_refresh,
  include_posts,
  include_reels,
  include_stories,
  last_queued_at_ms,
  created_at_ms,
  updated_at_ms
) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, NULL, ?14, ?14)
ON CONFLICT(source_url) DO UPDATE SET
  title = excluded.title,
  folder_map = excluded.folder_map,
  output_dir_override = excluded.output_dir_override,
  use_browser_cookies = excluded.use_browser_cookies,
  browser_cookie_source = excluded.browser_cookie_source,
  active = excluded.active,
  refresh_interval_minutes = excluded.refresh_interval_minutes,
  max_items_per_refresh = excluded.max_items_per_refresh,
  include_posts = excluded.include_posts,
  include_reels = excluded.include_reels,
  include_stories = excluded.include_stories,
  hold_reason = NULL,
  next_allowed_refresh_at_ms = NULL,
  updated_at_ms = excluded.updated_at_ms
"#,
            params![
                id,
                normalized.title,
                normalized.source_url,
                normalized.folder_map,
                normalized.output_dir_override,
                bool_to_i64(normalized.use_browser_cookies),
                normalized.browser_cookie_source,
                bool_to_i64(normalized.active),
                normalized.refresh_interval_minutes,
                normalized.max_items_per_refresh,
                bool_to_i64(normalized.include_posts),
                bool_to_i64(normalized.include_reels),
                bool_to_i64(normalized.include_stories),
                now,
            ],
        )?;
    }

    let mut row =
        subscription_by_source_url_conn(&conn, &normalized.source_url)?.ok_or_else(|| {
            EngineError::InstallFailed("failed to load saved Instagram subscription".to_string())
        })?;
    drop(conn);
    sync_auth_session_secret(
        paths,
        row.id.as_str(),
        normalized.auth_session_input.as_deref(),
        normalized.clear_auth_session,
    )?;
    row.auth_session_configured = instagram_subscription_has_auth_session(paths, &row.id);
    Ok(row)
}

pub fn delete_instagram_subscription(paths: &AppPaths, id: &str) -> Result<()> {
    let conn = db::write_context(paths)?;
    let changed = conn.execute(
        "UPDATE instagram_subscription SET active=0,hold_reason='Archived by operator',next_allowed_refresh_at_ms=NULL,updated_at_ms=?1 WHERE id=?2",
        params![now_ms(), id],
    )?;
    if changed == 0 {
        return Err(EngineError::InstallFailed(format!(
            "Instagram subscription not found: {id}"
        )));
    }
    Ok(())
}

pub fn queue_instagram_subscription(paths: &AppPaths, id: &str) -> Result<Vec<jobs::JobRow>> {
    let conn = db::write_context(paths)?;
    let sub = subscription_by_id_conn(&conn, id)?.ok_or_else(|| {
        EngineError::InstallFailed(format!("instagram subscription not found: {id}"))
    })?;
    if !sub.active {
        return Err(EngineError::InstallFailed(
            "Instagram subscription is archived; reactivate it before queueing".to_string(),
        ));
    }
    drop(conn);
    queue_subscription_internal(paths, &sub)
}

/// WP-0263 passive cron: enqueue DUE active Instagram subscriptions, but conservatively.
/// Meta's anti-bot is stricter than YouTube's, so this NEVER bursts the fleet: at most ONE
/// due profile is enqueued per call, and only when the Instagram enumeration cooldown has
/// elapsed. Each call is one profile at a time with long gaps; the startup auto-check + the
/// recurring lane keep pulling the next due profile on subsequent passes.
pub fn queue_all_active_instagram_subscriptions(paths: &AppPaths) -> Result<Vec<jobs::JobRow>> {
    queue_due_instagram_subscriptions_paced(paths, false)
}

/// WP-0263: "Update all Instagram subscriptions" — refreshes due profiles ignoring nothing
/// beyond the conservative anti-bot cooldown. Still one profile at a time (Meta-strict), so an
/// operator-triggered update trickles rather than bursts. Clears the recurring pause first is
/// the caller's responsibility (mirrors the YouTube `_now` command in lib.rs).
pub fn queue_all_active_instagram_subscriptions_now(paths: &AppPaths) -> Result<Vec<jobs::JobRow>> {
    queue_due_instagram_subscriptions_paced(paths, true)
}

// Shared conservative enqueue. `ignore_due_gate` == true refreshes any active subscription
// regardless of its per-sub interval (operator "update all"); false honors the per-sub due gate
// (passive startup cron). Both honor the queue-pause and the Instagram enumeration cooldown, and
// both enqueue at most one profile per call so Meta never sees a burst.
fn queue_due_instagram_subscriptions_paced(
    paths: &AppPaths,
    ignore_due_gate: bool,
) -> Result<Vec<jobs::JobRow>> {
    if jobs::get_queue_control(paths)?.paused {
        return Ok(Vec::new());
    }
    // Anti-bot pacing: do not enqueue another Instagram profile until the conservative
    // Instagram interval has elapsed since the last enumeration dispatch.
    if !jobs::instagram_enumeration_dispatch_allowed(paths) {
        return Ok(Vec::new());
    }

    let rows = list_instagram_subscriptions(paths)?;
    let now = now_ms();
    // Oldest-queued-first so the fleet rotates fairly instead of always re-hitting the same
    // profile. `None` (never queued) sorts first.
    let mut candidates: Vec<InstagramSubscriptionRow> = rows
        .into_iter()
        .filter(|sub| {
            sub.active
                && (ignore_due_gate
                    || (sub.hold_reason.is_none()
                        && sub.next_allowed_refresh_at_ms.unwrap_or(0) <= now
                        && is_subscription_due(sub, now)))
        })
        .collect();
    candidates.sort_by_key(|sub| sub.last_queued_at_ms.unwrap_or(i64::MIN));

    // One profile at a time (Meta-strict). The next due profile is picked up on the next pass.
    if let Some(sub) = candidates.into_iter().next() {
        return queue_subscription_internal(paths, &sub);
    }
    Ok(Vec::new())
}

fn queue_subscription_internal(
    paths: &AppPaths,
    sub: &InstagramSubscriptionRow,
) -> Result<Vec<jobs::JobRow>> {
    let output_dir = instagram_subscription_output_dir(paths, sub)?
        .to_string_lossy()
        .to_string();
    // Profile URLs do not go through yt-dlp: its current Instagram profile extractor is
    // explicitly disabled upstream. Queue the dedicated pinned Instaloader refresh instead.
    let browser_cookie_source = sub
        .browser_cookie_source
        .clone()
        .or_else(|| jobs::resolve_global_instagram_browser_source(paths))
        // Legacy rows only persisted the enable/disable bit. Preserve their historical Firefox
        // default so an upgraded subscription does not silently lose its requested sign-in lane.
        .or_else(|| sub.use_browser_cookies.then(|| "firefox".to_string()));
    let queued = jobs::enqueue_instagram_subscription_refresh_v1(
        paths,
        sub.id.clone(),
        sub.title.clone(),
        sub.source_url.clone(),
        output_dir,
        0, // Normal refresh indexes the complete source; retain saved legacy cap as metadata.
        sub.include_posts,
        sub.include_reels,
        sub.include_stories,
        browser_cookie_source,
    )?;

    let conn = db::write_context(paths)?;
    conn.execute(
        "UPDATE instagram_subscription SET last_queued_at_ms = ?1, updated_at_ms = ?1 WHERE id = ?2",
        params![now_ms(), sub.id],
    )?;
    drop(conn);
    // WP-0263: stamp the Instagram enumeration dispatch so the passive cron paces the next
    // profile refresh by the conservative Instagram interval. Best-effort.
    let _ = jobs::record_instagram_enumeration_dispatch(paths);

    Ok(vec![queued])
}

fn row_to_subscription(row: &rusqlite::Row<'_>) -> rusqlite::Result<InstagramSubscriptionRow> {
    Ok(InstagramSubscriptionRow {
        id: row.get(0)?,
        title: row.get(1)?,
        source_url: row.get(2)?,
        canonical_profile_id: row.get(3)?,
        folder_map: row.get(4)?,
        output_dir_override: row.get(5)?,
        use_browser_cookies: i64_to_bool(row.get::<_, i64>(6)?),
        browser_cookie_source: row.get(7)?,
        auth_session_configured: false,
        active: i64_to_bool(row.get::<_, i64>(8)?),
        refresh_interval_minutes: row.get(9)?,
        max_items_per_refresh: row.get(10)?,
        include_posts: i64_to_bool(row.get::<_, i64>(11)?),
        include_reels: i64_to_bool(row.get::<_, i64>(12)?),
        include_stories: i64_to_bool(row.get::<_, i64>(13)?),
        last_attempt_at_ms: row.get(14)?,
        last_success_at_ms: row.get(15)?,
        last_error_at_ms: row.get(16)?,
        last_error: row.get(17)?,
        consecutive_failures: row.get(18)?,
        next_allowed_refresh_at_ms: row.get(19)?,
        provider_name: row.get(20)?,
        provider_version: row.get(21)?,
        capability_epoch: row.get(22)?,
        last_failure_class: row.get(23)?,
        last_failure_message_hash: row.get(24)?,
        hold_reason: row.get(25)?,
        consecutive_successes: row.get(26)?,
        last_canonical_discovery_count: row.get(27)?,
        cursor_json: row.get(28)?,
        last_queued_at_ms: row.get(29)?,
        created_at_ms: row.get(30)?,
        updated_at_ms: row.get(31)?,
    })
}

fn subscription_by_id_conn(
    conn: &rusqlite::Connection,
    id: &str,
) -> Result<Option<InstagramSubscriptionRow>> {
    let mut stmt = conn.prepare(
        r#"
SELECT
  id,
  title,
  source_url,
  canonical_profile_id,
  folder_map,
  output_dir_override,
  use_browser_cookies,
  browser_cookie_source,
  active,
  refresh_interval_minutes,
  max_items_per_refresh,
  include_posts,
  include_reels,
  include_stories,
  last_attempt_at_ms,
  last_success_at_ms,
  last_error_at_ms,
  last_error,
  consecutive_failures,
  next_allowed_refresh_at_ms,
  provider_name,
  provider_version,
  capability_epoch,
  last_failure_class,
  last_failure_message_hash,
  hold_reason,
  consecutive_successes,
  last_canonical_discovery_count,
  cursor_json,
  last_queued_at_ms,
  created_at_ms,
  updated_at_ms
FROM instagram_subscription
WHERE id = ?1
"#,
    )?;
    stmt.query_row([id], row_to_subscription)
        .optional()
        .map_err(Into::into)
}

fn subscription_by_source_url_conn(
    conn: &rusqlite::Connection,
    source_url: &str,
) -> Result<Option<InstagramSubscriptionRow>> {
    let mut stmt = conn.prepare(
        r#"
SELECT
  id,
  title,
  source_url,
  canonical_profile_id,
  folder_map,
  output_dir_override,
  use_browser_cookies,
  browser_cookie_source,
  active,
  refresh_interval_minutes,
  max_items_per_refresh,
  include_posts,
  include_reels,
  include_stories,
  last_attempt_at_ms,
  last_success_at_ms,
  last_error_at_ms,
  last_error,
  consecutive_failures,
  next_allowed_refresh_at_ms,
  provider_name,
  provider_version,
  capability_epoch,
  last_failure_class,
  last_failure_message_hash,
  hold_reason,
  consecutive_successes,
  last_canonical_discovery_count,
  cursor_json,
  last_queued_at_ms,
  created_at_ms,
  updated_at_ms
FROM instagram_subscription
WHERE source_url = ?1
"#,
    )?;
    stmt.query_row([source_url], row_to_subscription)
        .optional()
        .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_subscribe_preserves_existing_settings_while_explicit_edits_update() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().to_path_buf());
        crate::db::ensure_schema(&paths).unwrap();
        let original = InstagramSubscriptionUpsert {
            id: None, title: "Operator alias".into(), source_url: "https://www.instagram.com/example/".into(),
            folder_map: Some("operator_folder".into()), output_dir_override: Some(dir.path().join("archive").to_string_lossy().into_owned()),
            use_browser_cookies: true, browser_cookie_source: Some("firefox".into()), auth_session_input: None,
            clear_auth_session: false, active: false, refresh_interval_minutes: Some(480), max_items_per_refresh: Some(97),
            include_posts: true, include_reels: false, include_stories: true,
        };
        let first = upsert_instagram_subscription(&paths, original.clone()).unwrap();
        let mut duplicate = original;
        duplicate.title = duplicate.source_url.clone();
        duplicate.folder_map = None; duplicate.output_dir_override = None;
        duplicate.use_browser_cookies = false; duplicate.browser_cookie_source = None;
        duplicate.active = true; duplicate.refresh_interval_minutes = Some(60); duplicate.max_items_per_refresh = Some(30);
        duplicate.include_reels = true; duplicate.include_stories = false;
        let reused = subscribe_instagram_subscription(&paths, duplicate.clone()).unwrap();
        assert_eq!(serde_json::to_value(&first).unwrap(), serde_json::to_value(&reused).unwrap());
        assert_eq!(serde_json::to_value(&first).unwrap(), serde_json::to_value(list_instagram_subscriptions(&paths).unwrap().remove(0)).unwrap());
        duplicate.id = Some(first.id);
        duplicate.title = "Explicit edit".into();
        assert_eq!(upsert_instagram_subscription(&paths, duplicate.clone()).unwrap().title, "Explicit edit");
        duplicate.id = None; duplicate.title = "Legacy upsert".into();
        assert_eq!(upsert_instagram_subscription(&paths, duplicate).unwrap().title, "Legacy upsert");
    }

    #[test]
    fn queue_instagram_subscription_uses_subscription_output_dir() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        crate::db::ensure_schema(&paths).expect("schema");
        paths
            .set_download_dir_override(&dir.path().join("downloads"))
            .expect("set download dir");

        let sub = upsert_instagram_subscription(
            &paths,
            InstagramSubscriptionUpsert {
                id: None,
                title: "Archive profile".to_string(),
                source_url: "https://www.instagram.com/example/".to_string(),
                folder_map: Some("example_profile".to_string()),
                output_dir_override: None,
                use_browser_cookies: true,
                browser_cookie_source: Some("firefox".to_string()),
                auth_session_input: None,
                clear_auth_session: false,
                active: true,
                refresh_interval_minutes: Some(60),
                max_items_per_refresh: Some(30),
                include_posts: true,
                include_reels: true,
                include_stories: false,
            },
        )
        .expect("upsert");

        let cwd = std::env::current_dir().unwrap();
        let mut relative = sub.clone();
        relative.output_dir_override = Some("relative-instagram".into());
        assert_eq!(instagram_subscription_output_dir(&paths, &relative).unwrap(), paths.host_download_dir().join("relative-instagram"));
        assert_eq!(std::env::current_dir().unwrap(), cwd);
        let invalid = AppPaths::new(dir.path().join("invalid-config"));
        std::fs::create_dir_all(invalid.config_dir()).unwrap();
        std::fs::write(invalid.feature_storage_roots_config_path(), "invalid json").unwrap();
        assert!(instagram_subscription_output_dir(&invalid, &sub).is_err());
        let queued = queue_instagram_subscription(&paths, &sub.id).expect("queue");
        assert_eq!(queued.len(), 1);

        let conn = crate::db::open(&paths).expect("db");
        crate::db::migrate(&conn).expect("migrate");
        let params_json: String = conn
            .query_row(
                "SELECT params_json FROM job WHERE id = ?1",
                [queued[0].id.clone()],
                |row| row.get(0),
            )
            .expect("params");
        let params: serde_json::Value = serde_json::from_str(&params_json).expect("params json");
        assert_eq!(params["max_items"], 0, "normal queue must index all available source items");
        let output_dir = params
            .get("output_dir")
            .and_then(|value| value.as_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        assert!(
            output_dir.contains("instagram")
                && output_dir.contains("subscriptions")
                && output_dir.contains("example_profile"),
            "expected instagram subscription folder in output_dir, got {output_dir}"
        );
        drop(conn);

        delete_instagram_subscription(&paths, &sub.id).expect("archive subscription");
        let archived = list_instagram_subscriptions(&paths).expect("list archived");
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
            queue_instagram_subscription(&paths, &sub.id).is_err(),
            "archived subscriptions must not enqueue work"
        );
        assert_eq!(
            jobs::list_jobs(&paths, 10, 0).expect("retained jobs").len(),
            1,
            "archive must retain existing job history"
        );
    }

    #[test]
    fn legacy_saved_auth_session_remains_subscription_scoped() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        crate::db::ensure_schema(&paths).expect("schema");

        let sub = upsert_instagram_subscription(
            &paths,
            InstagramSubscriptionUpsert {
                id: None,
                title: "Auth profile".to_string(),
                source_url: "https://www.instagram.com/authprofile/".to_string(),
                folder_map: Some("authprofile".to_string()),
                output_dir_override: None,
                use_browser_cookies: false,
                browser_cookie_source: None,
                auth_session_input: Some("sessionid=abc123".to_string()),
                clear_auth_session: false,
                active: true,
                refresh_interval_minutes: Some(60),
                max_items_per_refresh: Some(30),
                include_posts: true,
                include_reels: true,
                include_stories: false,
            },
        )
        .expect("upsert");

        assert!(
            sub.auth_session_configured,
            "saved auth session should be surfaced"
        );
        let stored = jobs::read_auth_cookie_secret_path(
            &paths.instagram_subscription_cookie_secret_path(&sub.id),
        )
        .expect("subscription auth secret");
        assert_eq!(stored, "sessionid=abc123");

        let queued = queue_instagram_subscription(&paths, &sub.id).expect("queue");
        assert_eq!(queued.len(), 1);
        assert!(
            !paths.job_cookie_secret_path(&queued[0].id).exists(),
            "the pinned recurring profile provider uses a browser session and must not copy a raw cookie into a job"
        );
    }

    #[test]
    fn queue_all_active_instagram_subscriptions_respects_paused_queue() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        crate::db::ensure_schema(&paths).expect("schema");

        upsert_instagram_subscription(
            &paths,
            InstagramSubscriptionUpsert {
                id: None,
                title: "Paused profile".to_string(),
                source_url: "https://www.instagram.com/pausedprofile/".to_string(),
                folder_map: Some("pausedprofile".to_string()),
                output_dir_override: None,
                use_browser_cookies: true,
                browser_cookie_source: Some("firefox".to_string()),
                auth_session_input: None,
                clear_auth_session: false,
                active: true,
                refresh_interval_minutes: Some(60),
                max_items_per_refresh: Some(30),
                include_posts: true,
                include_reels: true,
                include_stories: false,
            },
        )
        .expect("upsert");
        jobs::set_queue_paused(&paths, true).expect("pause queue");

        let queued = queue_all_active_instagram_subscriptions(&paths).expect("queue all");

        assert!(
            queued.is_empty(),
            "paused queue must not auto-enqueue Instagram jobs"
        );
        assert!(
            jobs::list_jobs(&paths, 10, 0).expect("jobs").is_empty(),
            "paused queue must not create hidden jobs"
        );
    }
}
