use crate::{db, job_target_migration, library, paths::AppPaths, EngineError, Result};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

const YOUTUBE: &str = "youtube";
const MAX_BATCH: usize = 500;

pub(crate) fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(include_str!("playlist_exclusions.sql"))?;
    Ok(())
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaylistExclusionOutcome {
    Removed,
    AlreadyExcluded,
    Running,
    NotInSubscription,
    InvalidIdentity,
    LinkedLibraryItem,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistExclusionResult {
    pub media_id: String,
    pub outcome: PlaylistExclusionOutcome,
    pub queued_jobs_canceled: usize,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistExclusionReceipt {
    pub results: Vec<PlaylistExclusionResult>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PlaylistExclusionItem {
    pub event_id: Option<i64>,
    pub media_id: String,
    pub source_url: String,
    pub title: Option<String>,
    pub library_item_id: Option<String>,
    pub removed_at_ms: Option<i64>,
    pub restored_at_ms: Option<i64>,
    pub removed_from_subscription_id: Option<String>,
    pub removed_from_title: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PlaylistExclusionPage {
    pub items: Vec<PlaylistExclusionItem>,
    pub total: usize,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

pub fn exclude_selected(
    paths: &AppPaths,
    subscription_id: &str,
    media_ids: &[String],
) -> Result<PlaylistExclusionReceipt> {
    let mut conn = db::write_context(paths)?;
    exclude_selected_conn(&mut conn, subscription_id, media_ids)
}

fn exclude_selected_conn(
    conn: &mut Connection,
    subscription_id: &str,
    media_ids: &[String],
) -> Result<PlaylistExclusionReceipt> {
    if media_ids.is_empty() || media_ids.len() > MAX_BATCH {
        return Err(EngineError::InstallFailed(format!(
            "select between 1 and {MAX_BATCH} playlist videos per request"
        )));
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut seen = HashSet::new();
    let mut results = Vec::with_capacity(media_ids.len());
    for media_id in media_ids {
        if !seen.insert(media_id.as_str()) {
            continue;
        }
        let (outcome, queued_jobs_canceled) = exclude_one(&tx, subscription_id, media_id)?;
        results.push(PlaylistExclusionResult {
            media_id: media_id.clone(),
            outcome,
            queued_jobs_canceled,
        });
    }
    tx.commit()?;
    Ok(PlaylistExclusionReceipt { results })
}

fn exclude_one(
    conn: &Connection,
    subscription_id: &str,
    media_id: &str,
) -> Result<(PlaylistExclusionOutcome, usize)> {
    use PlaylistExclusionOutcome::*;
    let candidate: Option<(String, Option<String>, String, Option<String>)> = conn
        .query_row(
            "SELECT p.source_url, p.title, s.title, COALESCE(i.library_item_id, p.library_item_id)
         FROM provider_subscription_item p
         JOIN youtube_subscription s ON s.id = p.subscription_id
         LEFT JOIN media_source_identity i ON i.service = p.service AND i.media_id = p.media_id
         WHERE p.service = 'youtube' AND p.subscription_id = ?1 AND p.media_id = ?2",
            params![subscription_id, media_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((url, title, subscription_title, item_id)) = candidate else {
        return Ok((NotInSubscription, 0));
    };
    if item_id.is_some() {
        return Ok((LinkedLibraryItem, 0));
    }
    let Some(source) = library::canonical_media_source(&url) else {
        return Ok((InvalidIdentity, 0));
    };
    if source.service != YOUTUBE || source.media_id != media_id {
        return Ok((InvalidIdentity, 0));
    }
    if is_blocked_conn(conn, YOUTUBE, media_id, None)? {
        return Ok((AlreadyExcluded, 0));
    }
    let Some(target_key) = job_target_migration::download_target_key(&source.canonical_url, None)
    else {
        return Ok((InvalidIdentity, 0));
    };
    const JOB_SCOPE: &str = "type = 'download_direct_url' AND id IN (
        SELECT id FROM job WHERE target_key = ?1
        UNION
        SELECT active_job_id FROM media_source_identity
        WHERE service = 'youtube' AND media_id = ?2
        UNION
        SELECT job_id FROM provider_subscription_item
        WHERE service = 'youtube' AND media_id = ?2 AND job_id IS NOT NULL
    )";
    let running: bool = conn.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM job WHERE status = 'running' AND {JOB_SCOPE})"),
        params![target_key, media_id],
        |row| row.get(0),
    )?;
    if running {
        return Ok((Running, 0));
    }
    let now = now_ms();
    let canceled = conn.execute(
        &format!(
            "UPDATE job SET status = 'canceled', finished_at_ms = ?3,
            error = '[playlist-exclusion] operator removed this video from downloads'
            WHERE status = 'queued' AND {JOB_SCOPE}"
        ),
        params![target_key, media_id, now],
    )?;
    conn.execute(
        "UPDATE media_source_identity SET active_job_id = NULL, updated_at_ms = ?2
         WHERE service = 'youtube' AND media_id = ?1 AND active_job_id IS NOT NULL",
        params![media_id, now],
    )?;
    conn.execute(
        "INSERT INTO playlist_exclusion(service, media_id, source_url, title,
            removed_from_subscription_id, removed_from_title, removed_at_ms)
         VALUES('youtube', ?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            media_id,
            source.canonical_url,
            title,
            subscription_id,
            subscription_title,
            now
        ],
    )?;
    Ok((Removed, canceled))
}

pub(crate) fn is_blocked_conn(
    conn: &Connection,
    service: &str,
    media_id: &str,
    authorized_attempt: Option<(&str, i64)>,
) -> Result<bool> {
    if service != YOUTUBE {
        return Ok(false);
    }
    let (job_id, attempt_no) = authorized_attempt
        .map(|(job_id, attempt)| (Some(job_id), Some(attempt)))
        .unwrap_or((None, None));
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM playlist_exclusion WHERE service = ?1 AND media_id = ?2
         AND restored_at_ms IS NULL AND (restore_job_id IS NOT ?3 OR restore_attempt_no IS NOT ?4
         OR ?3 IS NULL))",
        params![service, media_id, job_id, attempt_no],
        |row| row.get(0),
    )?)
}

pub(crate) fn authorize_restore_conn(
    conn: &Connection,
    service: &str,
    media_id: &str,
    event_id: i64,
    job_id: &str,
    attempt_no: i64,
) -> Result<bool> {
    let target_key = format!("download_direct_url:{service}:{media_id}");
    Ok(conn.execute(
        "UPDATE playlist_exclusion SET restore_job_id = ?3, restore_attempt_no = ?4
         WHERE service = ?1 AND media_id = ?2 AND restored_at_ms IS NULL AND id = ?6
         AND EXISTS(SELECT 1 FROM job WHERE id = ?3 AND attempt_no = ?4
                    AND target_key = ?5 AND type = 'download_direct_url' AND status = 'queued')",
        params![service, media_id, job_id, attempt_no, target_key, event_id],
    )? == 1)
}

pub(crate) fn complete_restore_conn(
    conn: &Connection,
    service: &str,
    media_id: &str,
    job_id: &str,
    attempt_no: i64,
) -> Result<bool> {
    Ok(conn.execute(
        "UPDATE playlist_exclusion SET restored_at_ms = ?5
         WHERE service = ?1 AND media_id = ?2 AND restored_at_ms IS NULL
         AND restore_job_id = ?3 AND restore_attempt_no = ?4",
        params![service, media_id, job_id, attempt_no, now_ms()],
    )? == 1)
}

pub fn restore_source(
    paths: &AppPaths,
    subscription_id: &str,
    media_id: &str,
    event_id: i64,
) -> Result<String> {
    let conn = db::open_readonly(paths)?;
    conn.query_row(
        "SELECT e.source_url FROM playlist_exclusion e WHERE e.service = 'youtube'
         AND e.media_id = ?2 AND e.restored_at_ms IS NULL AND e.id = ?3
         AND (e.removed_from_subscription_id = ?1 OR EXISTS (
             SELECT 1 FROM provider_subscription_item p WHERE p.service = e.service
             AND p.media_id = e.media_id AND p.subscription_id = ?1))",
        params![subscription_id, media_id, event_id],
        |row| row.get(0),
    )
    .optional()?
    .ok_or_else(|| {
        EngineError::InstallFailed(
            "selected video has no active removal record for this subscription".into(),
        )
    })
}

const AVAILABLE_ROWS: &str = "
    SELECT NULL AS event_id, p.media_id, p.source_url, p.title,
           COALESCE(i.library_item_id, p.library_item_id) AS library_item_id,
           NULL AS removed_at_ms, NULL AS restored_at_ms,
           NULL AS removed_from_subscription_id, NULL AS removed_from_title,
           COALESCE(p.published_at_ms, p.discovered_at_ms) AS sort_at
    FROM provider_subscription_item p
    LEFT JOIN media_source_identity i ON i.service = p.service AND i.media_id = p.media_id
    WHERE p.service = 'youtube' AND p.subscription_id = ?1
    AND COALESCE(i.library_item_id, p.library_item_id) IS NULL
    AND NOT EXISTS(SELECT 1 FROM playlist_exclusion e WHERE e.service = p.service
                   AND e.media_id = p.media_id AND e.restored_at_ms IS NULL)";

const REMOVED_ROWS: &str = "
    SELECT e.id AS event_id, e.media_id, e.source_url, e.title, i.library_item_id,
           e.removed_at_ms, e.restored_at_ms, e.removed_from_subscription_id, e.removed_from_title,
           e.removed_at_ms AS sort_at
    FROM (
        SELECT id FROM playlist_exclusion WHERE removed_from_subscription_id = ?1
        UNION
        SELECT history.id FROM provider_subscription_item p
        JOIN playlist_exclusion history ON history.service = p.service AND history.media_id = p.media_id
        WHERE p.service = 'youtube' AND p.subscription_id = ?1
    ) events
    JOIN playlist_exclusion e ON e.id = events.id
    LEFT JOIN media_source_identity i ON i.service = e.service AND i.media_id = e.media_id
    WHERE e.service = 'youtube'";

const SEARCH: &str = "WHERE (?2 = '' OR instr(lower(COALESCE(title, '')), ?2) > 0
    OR instr(lower(source_url), ?2) > 0 OR instr(lower(media_id), ?2) > 0)";

fn query_rows(excluded: bool) -> &'static str {
    if excluded {
        REMOVED_ROWS
    } else {
        AVAILABLE_ROWS
    }
}

pub fn page(
    paths: &AppPaths,
    subscription_id: &str,
    query: &str,
    excluded: bool,
    offset: u32,
    limit: u32,
) -> Result<PlaylistExclusionPage> {
    let conn = db::open_readonly(paths)?;
    let tx = conn.unchecked_transaction()?;
    let page = page_conn(&tx, subscription_id, query, excluded, offset, limit)?;
    tx.commit()?;
    Ok(page)
}

fn page_conn(
    conn: &Connection,
    subscription_id: &str,
    query: &str,
    excluded: bool,
    offset: u32,
    limit: u32,
) -> Result<PlaylistExclusionPage> {
    let query = query.trim().to_lowercase();
    let rows = query_rows(excluded);
    let total = conn.query_row(
        &format!("SELECT COUNT(*) FROM ({rows}) {SEARCH}"),
        params![subscription_id, query],
        |row| row.get(0),
    )?;
    let mut statement = conn.prepare(&format!(
        "SELECT event_id, media_id, source_url, title, library_item_id, removed_at_ms,
                restored_at_ms, removed_from_subscription_id, removed_from_title
         FROM ({rows}) {SEARCH} ORDER BY sort_at DESC, event_id DESC, media_id LIMIT ?3 OFFSET ?4"
    ))?;
    let items = statement
        .query_map(
            params![subscription_id, query, limit.clamp(1, 500), offset],
            |row| {
                Ok(PlaylistExclusionItem {
                    event_id: row.get(0)?,
                    media_id: row.get(1)?,
                    source_url: row.get(2)?,
                    title: row.get(3)?,
                    library_item_id: row.get(4)?,
                    removed_at_ms: row.get(5)?,
                    restored_at_ms: row.get(6)?,
                    removed_from_subscription_id: row.get(7)?,
                    removed_from_title: row.get(8)?,
                })
            },
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(PlaylistExclusionPage { items, total })
}

pub fn matching_media_ids(
    paths: &AppPaths,
    subscription_id: &str,
    query: &str,
    excluded: bool,
) -> Result<Vec<String>> {
    let conn = db::open_readonly(paths)?;
    let query = query.trim().to_lowercase();
    let rows = query_rows(excluded);
    let mut statement = conn.prepare(&format!(
        "SELECT DISTINCT media_id FROM ({rows}) {SEARCH} AND restored_at_ms IS NULL
         ORDER BY media_id"
    ))?;
    let ids = statement
        .query_map(params![subscription_id, query], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIDEO: &str = "abcDEF123_4";
    const RUNNING: &str = "abcDEF123_5";
    const LINKED: &str = "abcDEF123_6";

    fn fixture() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE youtube_subscription(id TEXT PRIMARY KEY, title TEXT NOT NULL);
             CREATE TABLE provider_subscription_item(service TEXT, subscription_id TEXT, media_id TEXT,
                 source_url TEXT, title TEXT, published_at_ms INTEGER, discovered_at_ms INTEGER,
                 job_id TEXT, library_item_id TEXT, PRIMARY KEY(service, subscription_id, media_id));
             CREATE TABLE media_source_identity(service TEXT, media_id TEXT, library_item_id TEXT,
                 active_job_id TEXT, updated_at_ms INTEGER, PRIMARY KEY(service, media_id));
             CREATE TABLE job(id TEXT PRIMARY KEY, type TEXT, target_key TEXT UNIQUE, status TEXT,
                 attempt_no INTEGER, finished_at_ms INTEGER, error TEXT);
             INSERT INTO youtube_subscription VALUES ('source-a', 'Playlist A'), ('source-b', 'Playlist B');
             INSERT INTO media_source_identity VALUES
                 ('youtube','abcDEF123_4',NULL,'queued',0),
                 ('youtube','abcDEF123_6','saved-item',NULL,0);
             INSERT INTO job VALUES
                 ('queued','download_direct_url','download_direct_url:youtube:abcDEF123_4','queued',1,NULL,NULL),
                 ('running','download_direct_url','download_direct_url:youtube:abcDEF123_5','running',1,NULL,NULL);"
        ).unwrap();
        migrate(&conn).unwrap();
        for (subscription, media_id, title) in [
            ("source-a", VIDEO, "Dori 도리"),
            ("source-b", VIDEO, "Alias title"),
            ("source-a", RUNNING, "Running video"),
            ("source-a", LINKED, "Already downloaded"),
        ] {
            conn.execute(
                "INSERT INTO provider_subscription_item VALUES ('youtube', ?1, ?2, ?3, ?4, NULL, 1, NULL, NULL)",
                params![subscription, media_id, format!("https://www.youtube.com/watch?v={media_id}"), title],
            ).unwrap();
        }
        conn
    }

    #[test]
    fn playlist_exclusion_cancels_exact_queued_target_and_keeps_scope_and_history() {
        let mut conn = fixture();
        let selection = [
            VIDEO.into(),
            RUNNING.into(),
            LINKED.into(),
            "unknown".into(),
        ];
        let results = exclude_selected_conn(&mut conn, "source-a", &selection)
            .unwrap()
            .results;
        assert_eq!(results[0].outcome, PlaylistExclusionOutcome::Removed);
        assert_eq!(results[0].queued_jobs_canceled, 1);
        assert_eq!(results[1].outcome, PlaylistExclusionOutcome::Running);
        assert_eq!(
            results[2].outcome,
            PlaylistExclusionOutcome::LinkedLibraryItem
        );
        assert_eq!(
            results[3].outcome,
            PlaylistExclusionOutcome::NotInSubscription
        );
        assert_eq!(
            conn.query_row("SELECT status FROM job WHERE id='queued'", [], |row| row
                .get::<_, String>(
                0
            ))
            .unwrap(),
            "canceled"
        );
        assert_eq!(
            conn.query_row(
                "SELECT active_job_id FROM media_source_identity WHERE media_id=?1",
                [VIDEO],
                |row| row.get::<_, Option<String>>(0)
            )
            .unwrap(),
            None
        );
        assert_eq!(
            page_conn(&conn, "source-a", "", false, 0, 200)
                .unwrap()
                .total,
            1
        );
        assert_eq!(
            page_conn(&conn, "source-b", "", false, 0, 200)
                .unwrap()
                .total,
            0
        );
        let log = page_conn(&conn, "source-b", "도리", true, 0, 200).unwrap();
        assert_eq!(log.total, 1);
        assert_eq!(
            log.items[0].removed_from_title.as_deref(),
            Some("Playlist A")
        );
        assert_eq!(
            exclude_selected_conn(&mut conn, "source-b", &[VIDEO.into()])
                .unwrap()
                .results[0]
                .outcome,
            PlaylistExclusionOutcome::AlreadyExcluded
        );
        assert_eq!(
            page_conn(&conn, "source-a", "", true, 0, 200)
                .unwrap()
                .total,
            1
        );
    }

    #[test]
    fn playlist_restore_requires_exact_event_and_attempt_and_preserves_history() {
        let mut conn = fixture();
        exclude_selected_conn(&mut conn, "source-a", &[VIDEO.into()]).unwrap();
        let event_id = page_conn(&conn, "source-a", "", true, 0, 1).unwrap().items[0]
            .event_id
            .unwrap();
        conn.execute(
            "UPDATE job SET status='queued', attempt_no=2 WHERE id='queued'",
            [],
        )
        .unwrap();
        assert!(!authorize_restore_conn(&conn, YOUTUBE, VIDEO, event_id + 1, "queued", 2).unwrap());
        assert!(!authorize_restore_conn(&conn, YOUTUBE, VIDEO, event_id, "queued", 1).unwrap());
        assert!(is_blocked_conn(&conn, YOUTUBE, VIDEO, None).unwrap());
        assert!(authorize_restore_conn(&conn, YOUTUBE, VIDEO, event_id, "queued", 2).unwrap());
        assert!(!is_blocked_conn(&conn, YOUTUBE, VIDEO, Some(("queued", 2))).unwrap());
        assert!(is_blocked_conn(&conn, YOUTUBE, VIDEO, Some(("queued", 3))).unwrap());
        assert!(!complete_restore_conn(&conn, YOUTUBE, VIDEO, "queued", 3).unwrap());
        assert!(is_blocked_conn(&conn, YOUTUBE, VIDEO, None).unwrap());
        assert!(complete_restore_conn(&conn, YOUTUBE, VIDEO, "queued", 2).unwrap());
        assert!(!is_blocked_conn(&conn, YOUTUBE, VIDEO, None).unwrap());
        let log = page_conn(&conn, "source-a", "", true, 0, 1).unwrap();
        assert_eq!(log.total, 1);
        assert!(log.items[0].restored_at_ms.is_some());
        let shared_log = page_conn(&conn, "source-b", "", true, 0, 1).unwrap();
        assert_eq!(shared_log.items[0].event_id, Some(event_id));
        assert!(shared_log.items[0].restored_at_ms.is_some());
    }
}
