use super::{hydrate_job_target_titles, job_row_from_query_row, JobRow, JobTrack};
use crate::{db, library, paths::AppPaths, EngineError, Result};
use rusqlite::{functions::FunctionFlags, params};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobSearchPage {
    pub jobs: Vec<JobRow>,
    pub filtered_total: usize,
    pub limit: usize,
    pub offset: usize,
}

pub(super) const QUERY: &str = include_str!("jobs_search.sql");

pub fn search_jobs_page(
    paths: &AppPaths,
    query: &str,
    limit: usize,
    offset: usize,
    requested_track: Option<&str>,
    subscription_id: Option<&str>,
) -> Result<JobSearchPage> {
    search_jobs_page_with_status(
        paths,
        query,
        limit,
        offset,
        requested_track,
        subscription_id,
        None,
    )
}

pub fn search_jobs_page_with_status(
    paths: &AppPaths,
    query: &str,
    limit: usize,
    offset: usize,
    requested_track: Option<&str>,
    subscription_id: Option<&str>,
    requested_status: Option<&str>,
) -> Result<JobSearchPage> {
    search_jobs_page_with_filters(paths, query, limit, offset, requested_track, subscription_id, requested_status, None, None)
}

pub fn search_jobs_page_with_filters(
    paths: &AppPaths, query: &str, limit: usize, offset: usize,
    requested_track: Option<&str>, subscription_id: Option<&str>, requested_status: Option<&str>,
    group_key: Option<&str>, extra_filter: Option<&str>,
) -> Result<JobSearchPage> {
    let requested_track = requested_track
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("all");
    let track = match requested_track {
        "all" | "unclassified" => requested_track,
        value => JobTrack::from_str(value)
            .map(JobTrack::as_str)
            .ok_or_else(|| {
                EngineError::InstallFailed(format!("unsupported canonical job track: {value}"))
            })?,
    };
    let status = requested_status
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("all");
    if ![
        "all",
        "active",
        "terminal",
        "queued",
        "running",
        "succeeded",
        "failed",
        "canceled",
        "failed_or_canceled",
    ]
    .contains(&status)
    {
        return Err(EngineError::InstallFailed(format!(
            "unsupported job search status: {status}"
        )));
    }
    let subscription_id = subscription_id
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let query = query.trim().to_lowercase();
    let limit = limit.clamp(1, 500);
    let offset_sql = offset.min(i64::MAX as usize) as i64;
    let conn = db::open_readonly(paths)?;
    register_functions(&conn)?;
    let tx = conn.unchecked_transaction()?;
    let filtered_total: i64 = tx.query_row(
        &format!("{QUERY} {FILTERED} SELECT COUNT(*) FROM selected"),
        params![query, track, subscription_id, status, group_key, extra_filter.unwrap_or("all")],
        |row| row.get(0),
    )?;
    let sql = format!(
        "{QUERY} {FILTERED} SELECT j.id,j.item_id,j.batch_id,j.type,j.status,j.progress,j.error,\
        j.created_at_ms,j.started_at_ms,j.finished_at_ms,j.logs_path,j.params_json,j.target_title,\
        j.retry_of_job_id,j.retry_replacement_job_id,j.track,j.attempt_no \
        FROM selected JOIN job j ON j.rowid=selected.job_rowid \
        ORDER BY selected.created_at_ms DESC,selected.id DESC LIMIT ?7 OFFSET ?8"
    );
    let mut statement = tx.prepare(&sql)?;
    let mut jobs = statement
        .query_map(
            params![
                query,
                track,
                subscription_id,
                status,
                group_key,
                extra_filter.unwrap_or("all"),
                limit as i64,
                offset_sql
            ],
            job_row_from_query_row,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(statement);
    hydrate_job_target_titles(&tx, &mut jobs)?;
    tx.commit()?;
    Ok(JobSearchPage {
        jobs,
        filtered_total: filtered_total as usize,
        limit,
        offset,
    })
}

pub(super) fn register_functions(conn: &rusqlite::Connection) -> Result<()> {
    library::register_search_functions(&conn)?;
    conn.create_scalar_function(
        "vv_job_track",
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            Ok(ctx
                .get::<Option<String>>(0)?
                .as_deref()
                .and_then(JobTrack::from_str)
                .map(JobTrack::as_str))
        },
    )?;
    conn.create_scalar_function(
        "vv_job_source",
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            let params = ctx.get::<String>(0)?;
            Ok(super::direct_download_url_from_params_json(&params)
                .and_then(|url| library::canonical_media_source(&url))
                .map(|source| serde_json::to_string(&source).expect("source strings serialize")))
        },
    )?;
    conn.create_scalar_function("vv_job_group", 5, FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC, |ctx| {
        let kind: String = ctx.get(0)?;
        let params: String = ctx.get(1)?;
        let track: Option<String> = ctx.get(2)?;
        let item: Option<String> = ctx.get(3)?;
        let id: String = ctx.get(4)?;
        let track = track.as_deref().and_then(JobTrack::from_str).map(JobTrack::as_str);
        Ok(groups::job_group_key(&kind, &params, track, item.as_deref(), &id))
    })?;
    Ok(())
}

pub(super) const FILTERED: &str = r#",
selected AS MATERIALIZED (
 SELECT matching.*, vv_job_group(j.type,j.params_json,j.track,j.item_id,j.id) AS group_key
 FROM matching JOIN job j ON j.rowid=matching.job_rowid
 WHERE (?5 IS NULL OR vv_job_group(j.type,j.params_json,j.track,j.item_id,j.id)=?5)
 AND CASE COALESCE(?6,'all')
 WHEN 'all' THEN 1
 WHEN 'failed' THEN j.status IN ('failed','canceled')
 WHEN 'auth_blocked' THEN lower(COALESCE(j.error,'')) LIKE '%youtube auth is blocked%' OR lower(COALESCE(j.error,'')) LIKE '%sign in to confirm%' OR lower(COALESCE(j.error,'')) LIKE '%not a bot%' OR lower(COALESCE(j.error,'')) LIKE '%youtube rejected%' OR lower(COALESCE(j.error,'')) LIKE '%saved youtube cookies%'
 WHEN 'retried' THEN CASE WHEN j.type='download_direct_url' THEN COALESCE(j.attempt_no,1)>1 ELSE j.retry_of_job_id IS NOT NULL OR j.retry_replacement_job_id IS NOT NULL END
 WHEN 'unretried' THEN j.status IN ('failed','canceled') AND j.retry_replacement_job_id IS NULL
 WHEN 'succeeded_retry' THEN j.status='succeeded' AND CASE WHEN j.type='download_direct_url' THEN COALESCE(j.attempt_no,1)>1 ELSE j.retry_of_job_id IS NOT NULL OR j.retry_replacement_job_id IS NOT NULL END
 WHEN 'missing_title' THEN j.type='download_direct_url' AND COALESCE(j.target_title,'')=''
 WHEN 'no_output' THEN j.status='succeeded' AND j.item_id IS NULL
 ELSE 0 END
)"#;

#[path = "jobs_search_groups.rs"]
mod groups;
pub use groups::{search_job_groups_page, search_job_group_members, JobGroupMember, JobGroupPage};
pub(crate) use groups::{job_group_key, BlankJobGroups};
