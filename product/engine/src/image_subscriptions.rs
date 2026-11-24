use crate::{db, image_batch, jobs, paths::AppPaths, EngineError, Result};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::Path;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageSubscriptionSourceKind {
    #[default]
    Web,
    Pinterest,
}

impl ImageSubscriptionSourceKind {
    fn database_value(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Pinterest => "pinterest",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageSubscriptionRow {
    pub id: String,
    pub title: String,
    pub source_url: String,
    pub source_kind: ImageSubscriptionSourceKind,
    pub output_dir_override: Option<String>,
    pub active: bool,
    pub refresh_interval_minutes: i64,
    pub max_pages: usize,
    pub delay_ms: u64,
    pub allow_cross_domain: bool,
    pub follow_content_links: bool,
    pub skip_url_keywords: Vec<String>,
    pub last_job_id: Option<String>,
    pub last_job_status: Option<String>,
    pub last_queued_at_ms: Option<i64>,
    pub last_attempt_at_ms: Option<i64>,
    pub last_success_at_ms: Option<i64>,
    pub last_error_at_ms: Option<i64>,
    pub last_error: Option<String>,
    pub next_allowed_refresh_at_ms: Option<i64>,
    pub consecutive_failures: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageSubscriptionUpsert {
    pub id: Option<String>,
    pub title: String,
    pub source_url: String,
    #[serde(default)]
    pub source_kind: ImageSubscriptionSourceKind,
    pub output_dir_override: Option<String>,
    pub active: bool,
    pub refresh_interval_minutes: Option<i64>,
    pub max_pages: Option<usize>,
    pub delay_ms: Option<u64>,
    pub allow_cross_domain: Option<bool>,
    pub follow_content_links: Option<bool>,
    #[serde(default)]
    pub skip_url_keywords: Vec<String>,
}

pub(crate) struct ValidatedImageSubscription {
    pub(crate) id: Option<String>,
    pub(crate) title: String,
    pub(crate) source_url: String,
    pub(crate) source_kind: ImageSubscriptionSourceKind,
    pub(crate) output_dir: Option<String>,
    pub(crate) active: bool,
    pub(crate) interval: i64,
    pub(crate) max_pages: usize,
    pub(crate) delay_ms: u64,
    pub(crate) allow_cross_domain: bool,
    pub(crate) follow_content_links: bool,
    pub(crate) keywords_json: String,
    explicit_title: bool,
}

const SELECT_FIELDS: &str = "s.id,s.title,s.source_url,s.source_kind,s.output_dir_override,s.active,s.refresh_interval_minutes,s.max_pages,s.delay_ms,s.allow_cross_domain,s.follow_content_links,s.skip_url_keywords_json,s.last_job_id,j.status,s.last_queued_at_ms,s.last_attempt_at_ms,s.last_success_at_ms,s.last_error_at_ms,s.last_error,s.next_allowed_refresh_at_ms,s.consecutive_failures,s.created_at_ms,s.updated_at_ms";

pub fn list_image_subscriptions(paths: &AppPaths) -> Result<Vec<ImageSubscriptionRow>> {
    let conn = db::open_readonly(paths)?;
    let mut stmt = conn.prepare(&format!(
        "SELECT {SELECT_FIELDS} FROM image_subscription s LEFT JOIN job j ON j.id=s.last_job_id ORDER BY s.active DESC,s.title COLLATE NOCASE,s.id"
    ))?;
    let rows = stmt.query_map([], row_to_subscription)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn image_subscription_by_id(paths: &AppPaths, id: &str) -> Result<Option<ImageSubscriptionRow>> {
    let conn = db::open_readonly(paths)?;
    image_subscription_by_id_conn(&conn, id)
}

pub(crate) fn image_subscription_by_id_conn(conn: &rusqlite::Connection, id: &str) -> Result<Option<ImageSubscriptionRow>> {
    conn.query_row(
        &format!("SELECT {SELECT_FIELDS} FROM image_subscription s LEFT JOIN job j ON j.id=s.last_job_id WHERE s.id=?1"),
        [id], row_to_subscription,
    ).optional().map_err(Into::into)
}

pub(crate) fn validate_image_subscription(req: ImageSubscriptionUpsert) -> Result<ValidatedImageSubscription> {
    let parsed = url::Url::parse(req.source_url.trim()).map_err(|_| EngineError::InstallFailed("Enter a valid HTTP or HTTPS image source URL".to_string()))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(EngineError::InstallFailed("Image subscription URLs cannot contain credentials".to_string()));
    }
    let pinterest = req.source_kind == ImageSubscriptionSourceKind::Pinterest;
    let request = image_batch::build_image_batch_request(
        vec![req.source_url], req.max_pages, req.delay_ms,
        req.allow_cross_domain.or(Some(pinterest)), req.follow_content_links.or(Some(pinterest)),
        req.skip_url_keywords, None, None,
    )?;
    let source_url = request.start_urls.into_iter().next().ok_or_else(|| EngineError::InstallFailed("Enter a valid image source URL".to_string()))?;
    let explicit_title = !req.title.trim().is_empty();
    let title = if explicit_title { req.title.trim() } else { source_url.as_str() }.chars().take(200).collect::<String>();
    let output_dir = req.output_dir_override.as_deref().map(str::trim).filter(|value| !value.is_empty());
    if let Some(path) = output_dir {
        if !Path::new(path).is_absolute() {
            return Err(EngineError::InstallFailed("Choose an absolute image subscription folder".to_string()));
        }
    }
    Ok(ValidatedImageSubscription {
        id: req.id.as_deref().map(str::trim).filter(|value| !value.is_empty()).map(str::to_owned),
        title, source_url, source_kind: req.source_kind, output_dir: output_dir.map(str::to_owned),
        active: req.active, interval: req.refresh_interval_minutes.unwrap_or(360).clamp(5, 10_080),
        max_pages: request.max_pages, delay_ms: request.delay_ms, allow_cross_domain: request.allow_cross_domain,
        follow_content_links: request.follow_content_links, keywords_json: serde_json::to_string(&request.skip_url_keywords)?,
        explicit_title,
    })
}

pub fn upsert_image_subscription(paths: &AppPaths, req: ImageSubscriptionUpsert) -> Result<ImageSubscriptionRow> {
    let request = validate_image_subscription(req)?;
    let now = now_ms();
    let conn = db::write_context(paths)?;
    let id = request.id.as_deref();
    if id.is_none() {
        let existing = conn.query_row(&format!("SELECT {SELECT_FIELDS} FROM image_subscription s LEFT JOIN job j ON j.id=s.last_job_id WHERE s.source_url=?1"), [&request.source_url], row_to_subscription).optional()?;
        if let Some(row) = existing { return Ok(row); }
    }
    let saved_id = if let Some(id) = id {
        let changed = conn.execute(
            "UPDATE image_subscription SET title=?1,source_url=?2,source_kind=?3,output_dir_override=?4,active=?5,refresh_interval_minutes=?6,max_pages=?7,delay_ms=?8,allow_cross_domain=?9,follow_content_links=?10,skip_url_keywords_json=?11,last_job_id=CASE WHEN source_url<>?2 THEN NULL ELSE last_job_id END,last_queued_at_ms=CASE WHEN source_url<>?2 THEN NULL ELSE last_queued_at_ms END,last_attempt_at_ms=CASE WHEN source_url<>?2 THEN NULL ELSE last_attempt_at_ms END,last_success_at_ms=CASE WHEN source_url<>?2 THEN NULL ELSE last_success_at_ms END,last_error_at_ms=CASE WHEN source_url<>?2 THEN NULL ELSE last_error_at_ms END,last_error=CASE WHEN source_url<>?2 THEN NULL ELSE last_error END,next_allowed_refresh_at_ms=CASE WHEN source_url<>?2 THEN NULL ELSE next_allowed_refresh_at_ms END,consecutive_failures=CASE WHEN source_url<>?2 THEN 0 ELSE consecutive_failures END,updated_at_ms=?12 WHERE id=?13",
            params![request.title,request.source_url,request.source_kind.database_value(),request.output_dir,request.active as i64,request.interval,request.max_pages as i64,request.delay_ms as i64,request.allow_cross_domain as i64,request.follow_content_links as i64,request.keywords_json,now,id],
        )?;
        if changed == 0 { return Err(EngineError::InstallFailed(format!("Image subscription not found: {id}"))); }
        id.to_string()
    } else {
        let proposed_id = Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO image_subscription(id,title,source_url,source_kind,output_dir_override,active,refresh_interval_minutes,max_pages,delay_ms,allow_cross_domain,follow_content_links,skip_url_keywords_json,created_at_ms,updated_at_ms) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?13) ON CONFLICT(source_url) DO UPDATE SET title=CASE WHEN ?14 THEN excluded.title ELSE image_subscription.title END,source_kind=excluded.source_kind,output_dir_override=excluded.output_dir_override,active=excluded.active,refresh_interval_minutes=excluded.refresh_interval_minutes,max_pages=excluded.max_pages,delay_ms=excluded.delay_ms,allow_cross_domain=excluded.allow_cross_domain,follow_content_links=excluded.follow_content_links,skip_url_keywords_json=excluded.skip_url_keywords_json,updated_at_ms=excluded.updated_at_ms",
            params![proposed_id,request.title,request.source_url,request.source_kind.database_value(),request.output_dir,request.active as i64,request.interval,request.max_pages as i64,request.delay_ms as i64,request.allow_cross_domain as i64,request.follow_content_links as i64,request.keywords_json,now,request.explicit_title],
        )?;
        conn.query_row("SELECT id FROM image_subscription WHERE source_url=?1", [&request.source_url], |row| row.get(0))?
    };
    image_subscription_by_id_conn(&conn, &saved_id)?.ok_or_else(|| EngineError::InstallFailed("Saved image subscription could not be read".to_string()))
}

pub fn archive_image_subscription(paths: &AppPaths, id: &str) -> Result<()> {
    let conn = db::write_context(paths)?;
    let changed = conn.execute("UPDATE image_subscription SET active=0,updated_at_ms=?1 WHERE id=?2", params![now_ms(),id])?;
    if changed == 0 { return Err(EngineError::InstallFailed(format!("Image subscription not found: {id}"))); }
    Ok(())
}

pub fn due_image_subscriptions(paths: &AppPaths, now: i64) -> Result<Vec<ImageSubscriptionRow>> {
    let conn = db::open_readonly(paths)?;
    let mut stmt = conn.prepare(&format!(
        "SELECT {SELECT_FIELDS} FROM image_subscription s LEFT JOIN job j ON j.id=s.last_job_id WHERE s.active=1 AND COALESCE(j.status,'') NOT IN ('queued','running') AND (s.next_allowed_refresh_at_ms IS NULL OR s.next_allowed_refresh_at_ms<=?1) AND (s.last_queued_at_ms IS NULL OR s.last_queued_at_ms<=?1-s.refresh_interval_minutes*60000) ORDER BY COALESCE(s.last_queued_at_ms,0),s.id"
    ))?;
    let rows = stmt.query_map([now], row_to_subscription)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn queue_image_subscription(paths: &AppPaths, id: &str) -> Result<Vec<jobs::JobRow>> {
    Ok(jobs::enqueue_image_subscription_refresh(paths, id, true)?.into_iter().collect())
}

pub fn queue_due_image_subscriptions(paths: &AppPaths) -> Result<Vec<jobs::JobRow>> {
    if jobs::get_queue_control(paths)?.paused { return Ok(Vec::new()); }
    let mut queued = Vec::new();
    for row in due_image_subscriptions(paths, now_ms())? {
        if let Some(job) = jobs::enqueue_image_subscription_refresh(paths, &row.id, false)? { queued.push(job); }
    }
    Ok(queued)
}

pub fn record_image_subscription_started(paths: &AppPaths, id: &str, job_id: &str) -> Result<bool> {
    let conn = db::write_context(paths)?;
    Ok(conn.execute("UPDATE image_subscription SET last_attempt_at_ms=?1,updated_at_ms=?1 WHERE active=1 AND id=?2 AND last_job_id=?3 AND EXISTS(SELECT 1 FROM job WHERE id=?3 AND status='running')", params![now_ms(),id,job_id])? == 1)
}

fn row_to_subscription(row: &rusqlite::Row<'_>) -> rusqlite::Result<ImageSubscriptionRow> {
    let source_kind: String = row.get(3)?;
    let source_kind = match source_kind.as_str() {
        "web" => ImageSubscriptionSourceKind::Web,
        "pinterest" => ImageSubscriptionSourceKind::Pinterest,
        _ => return Err(rusqlite::Error::InvalidColumnType(3, "source_kind".to_string(), rusqlite::types::Type::Text)),
    };
    let keywords: String = row.get(11)?;
    let skip_url_keywords = serde_json::from_str(&keywords).map_err(|error| rusqlite::Error::FromSqlConversionFailure(11, rusqlite::types::Type::Text, Box::new(error)))?;
    Ok(ImageSubscriptionRow {
        id:row.get(0)?, title:row.get(1)?,source_url:row.get(2)?,source_kind,
        output_dir_override:row.get(4)?,active:row.get::<_,i64>(5)?!=0,
        refresh_interval_minutes:row.get(6)?,max_pages:row.get::<_,i64>(7)? as usize,
        delay_ms:row.get::<_,i64>(8)? as u64,allow_cross_domain:row.get::<_,i64>(9)?!=0,
        follow_content_links:row.get::<_,i64>(10)?!=0,skip_url_keywords,last_job_id:row.get(12)?,
        last_job_status:row.get(13)?,last_queued_at_ms:row.get(14)?,last_attempt_at_ms:row.get(15)?,
        last_success_at_ms:row.get(16)?,last_error_at_ms:row.get(17)?,last_error:row.get(18)?,
        next_allowed_refresh_at_ms:row.get(19)?,consecutive_failures:row.get(20)?,
        created_at_ms:row.get(21)?,updated_at_ms:row.get(22)?,
    })
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|duration| duration.as_millis() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(source: &str) -> ImageSubscriptionUpsert {
        ImageSubscriptionUpsert {
            id: None, title: "Image source".to_string(), source_url: source.to_string(),
            source_kind: ImageSubscriptionSourceKind::Web, output_dir_override: None,
            active: true, refresh_interval_minutes: Some(60), max_pages: Some(17),
            delay_ms: Some(450), allow_cross_domain: None, follow_content_links: None,
            skip_url_keywords: vec!["avatars".to_string()],
        }
    }

    #[test]
    fn image_subscription_persists_crawl_settings_and_archives_without_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().to_path_buf());
        db::ensure_schema(&paths).unwrap();
        let saved = upsert_image_subscription(&paths, request("https://example.com/gallery")).unwrap();
        assert_eq!(saved.max_pages, 17);
        assert_eq!(saved.delay_ms, 450);
        assert_eq!(saved.skip_url_keywords, vec!["avatars"]);
        let reread = list_image_subscriptions(&AppPaths::new(dir.path().to_path_buf())).unwrap();
        assert_eq!(reread.len(), 1);
        assert_eq!(reread[0].id, saved.id);
        assert_eq!(due_image_subscriptions(&paths, now_ms()).unwrap().len(), 1);
        archive_image_subscription(&paths, &saved.id).unwrap();
        let archived = image_subscription_by_id(&paths, &saved.id).unwrap().unwrap();
        assert!(!archived.active);
        assert_eq!(archived.source_url, saved.source_url);
        assert!(due_image_subscriptions(&paths, now_ms()).unwrap().is_empty());
    }

    #[test]
    fn image_source_identity_is_unique_and_pinterest_preserves_existing_crawl_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().to_path_buf());
        db::ensure_schema(&paths).unwrap();
        let mut req = request("https://www.pinterest.com/creator/board/");
        req.source_kind = ImageSubscriptionSourceKind::Pinterest;
        let first = upsert_image_subscription(&paths, req.clone()).unwrap();
        req.title = "Renamed board".to_string();
        let duplicate = upsert_image_subscription(&paths, req.clone()).unwrap();
        assert_eq!(serde_json::to_value(&first).unwrap(), serde_json::to_value(&duplicate).unwrap(), "duplicate creates preserve every saved field");
        req.id = Some(first.id.clone());
        let second = upsert_image_subscription(&paths, req).unwrap();
        assert_eq!(first.id, second.id);
        assert!(second.allow_cross_domain && second.follow_content_links);
        assert_eq!(list_image_subscriptions(&paths).unwrap().len(), 1);
        let mut unnamed = request("https://www.pinterest.com/creator/board/");
        unnamed.title.clear();
        unnamed.active = false;
        unnamed.refresh_interval_minutes = Some(5);
        unnamed.max_pages = Some(1);
        let unchanged_alias = upsert_image_subscription(&paths, unnamed).unwrap();
        assert_eq!(unchanged_alias.title, "Renamed board", "pasting an existing URL without a name preserves its saved alias");
        assert_eq!(serde_json::to_value(&second).unwrap(), serde_json::to_value(&unchanged_alias).unwrap(), "duplicate paste preserves crawl and scheduling settings too");
    }

    #[test]
    fn image_subscription_source_change_resets_refresh_state_and_keeps_past_job() {
        let profile = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(profile.path().to_path_buf());
        db::ensure_schema(&paths).unwrap();
        let mut req = request("https://example.com/gallery");
        let first = upsert_image_subscription(&paths, req.clone()).unwrap();
        {
            let conn = db::write_context(&paths).unwrap();
            conn.execute(
                "INSERT INTO job(id,type,status,progress,params_json,created_at_ms,logs_path)
                 VALUES('old-refresh','download_image_batch','failed',0,'{}',1,'test.log')",
                [],
            ).unwrap();
            conn.execute(
                "UPDATE image_subscription SET last_job_id='old-refresh',last_queued_at_ms=1,
                 last_attempt_at_ms=2,last_success_at_ms=3,last_error_at_ms=4,last_error='old error',
                 next_allowed_refresh_at_ms=5,consecutive_failures=2 WHERE id=?1",
                [&first.id],
            ).unwrap();
        }
        req.id = Some(first.id.clone());
        req.title = "Renamed gallery".into();
        let renamed = upsert_image_subscription(&paths, req.clone()).unwrap();
        assert_eq!(renamed.last_job_id.as_deref(), Some("old-refresh"));
        assert_eq!(renamed.last_job_status.as_deref(), Some("failed"));
        assert_eq!(renamed.next_allowed_refresh_at_ms, Some(5));
        assert_eq!(renamed.consecutive_failures, 2);

        req.source_url = "https://example.com/other-gallery".into();
        let changed = upsert_image_subscription(&paths, req).unwrap();
        assert_eq!(changed.id, first.id);
        assert_eq!(changed.created_at_ms, first.created_at_ms);
        assert!(changed.last_job_id.is_none());
        assert!(changed.last_job_status.is_none());
        assert!(changed.last_error.is_none());
        assert_eq!(
            [
                changed.last_queued_at_ms, changed.last_attempt_at_ms, changed.last_success_at_ms,
                changed.last_error_at_ms, changed.next_allowed_refresh_at_ms,
            ],
            [None; 5]
        );
        assert_eq!(changed.consecutive_failures, 0);
        let conn = db::open_readonly(&paths).unwrap();
        let status: String = conn.query_row(
            "SELECT status FROM job WHERE id='old-refresh'", [], |row| row.get(0),
        ).unwrap();
        assert_eq!(status, "failed");
    }

    #[test]
    fn image_subscription_due_and_start_use_the_exact_active_running_job() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().to_path_buf());
        db::ensure_schema(&paths).unwrap();
        let saved = upsert_image_subscription(&paths, request("https://example.com/gallery")).unwrap();
        {
            let conn = db::write_context(&paths).unwrap();
            conn.execute("INSERT INTO job(id,type,status,progress,params_json,created_at_ms,logs_path) VALUES('image-flight','download_image_batch','queued',0,'{}',1,'test.log')", []).unwrap();
            conn.execute("UPDATE image_subscription SET last_job_id='image-flight',last_queued_at_ms=1 WHERE id=?1", [&saved.id]).unwrap();
        }
        assert!(due_image_subscriptions(&paths, now_ms()).unwrap().is_empty());
        assert!(!record_image_subscription_started(&paths, &saved.id, "old-flight").unwrap());
        assert!(!record_image_subscription_started(&paths, &saved.id, "image-flight").unwrap(), "queued work has not started");
        {
            let conn = db::write_context(&paths).unwrap();
            conn.execute("UPDATE job SET status='running' WHERE id='image-flight'", []).unwrap();
        }
        assert!(record_image_subscription_started(&paths, &saved.id, "image-flight").unwrap());
        archive_image_subscription(&paths, &saved.id).unwrap();
        assert!(!record_image_subscription_started(&paths, &saved.id, "image-flight").unwrap(), "archived sources cannot start network work");
    }

    #[test]
    fn image_subscription_refuses_embedded_credentials_and_relative_output_paths() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().to_path_buf());
        db::ensure_schema(&paths).unwrap();
        assert!(upsert_image_subscription(&paths, request("https://user:secret@example.com/gallery")).is_err());
        let mut relative = request("https://example.com/gallery");
        relative.output_dir_override = Some("relative-output".to_string());
        assert!(upsert_image_subscription(&paths, relative).is_err());
        assert!(list_image_subscriptions(&paths).unwrap().is_empty());
    }
}
