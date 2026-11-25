use super::*;
use super::super::canonical_search::{register_functions, FILTERED, QUERY};
use crate::{db, jobs::{hydrate_job_target_titles, job_row_from_query_row}, paths::AppPaths, Result};
use rusqlite::params;

pub fn search_job_group_members(
    paths: &AppPaths, query: &str, track: Option<&str>, subscription_id: Option<&str>,
    status: Option<&str>, extra_filter: Option<&str>, group_key: &str,
) -> Result<Vec<JobGroupMember>> {
    let conn = db::open_readonly(paths)?;
    register_functions(&conn)?;
    let mut statement = conn.prepare(&format!("{QUERY} {FILTERED} SELECT j.id,j.status FROM selected JOIN job j ON j.rowid=selected.job_rowid ORDER BY j.created_at_ms DESC,j.id DESC"))?;
    let rows = statement.query_map(params![query.trim().to_lowercase(),track.unwrap_or("all"),subscription_id,status.unwrap_or("all"),group_key,extra_filter.unwrap_or("all")], |row| Ok(JobGroupMember { id: row.get(0)?, status: row.get(1)? }))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn search_job_groups_page(
    paths: &AppPaths, query: &str, limit: usize, offset: usize,
    track: Option<&str>, subscription_id: Option<&str>, status: Option<&str>, extra_filter: Option<&str>,
) -> Result<JobGroupPage> {
    let conn = db::open_readonly(paths)?;
    register_functions(&conn)?;
    let tx = conn.unchecked_transaction()?;
    let query = query.trim().to_lowercase();
    let sql = format!(r#"{QUERY} {FILTERED}, ranked AS (
      SELECT selected.*,row_number() OVER(PARTITION BY group_key ORDER BY CASE j.status WHEN 'running' THEN 0 WHEN 'queued' THEN 1 WHEN 'failed' THEN 2 WHEN 'canceled' THEN 3 ELSE 4 END,j.created_at_ms DESC,j.id DESC) representative_rank
      FROM selected JOIN job j ON j.rowid=selected.job_rowid
    ), grouped AS MATERIALIZED (
      SELECT group_key,COUNT(*) job_count,
      SUM(j.type='youtube_subscription_refresh_v1' AND j.status IN ('running','queued')) checking,
      SUM(j.status='running') running,SUM(j.status='queued') queued,
      SUM(j.status='succeeded') succeeded,SUM(j.status IN ('failed','canceled')) failed,
      SUM(j.type!='youtube_subscription_refresh_v1') total,AVG(CASE WHEN j.status='succeeded' THEN 1.0 ELSE MIN(1.0,MAX(0.0,j.progress)) END) progress,
      COUNT(DISTINCT j.batch_id) batch_count,MIN(j.batch_id) batch_id,
      json_group_array(DISTINCT COALESCE(vv_job_track(j.track),'unclassified')) tracks,
      json_group_array(DISTINCT j.type) types,
      MIN(j.created_at_ms) created_at_ms,MIN(j.started_at_ms) started_at_ms,MAX(j.finished_at_ms) finished_at_ms,MAX(CASE WHEN representative_rank=1 THEN j.id END) representative_id
      FROM ranked JOIN job j ON j.rowid=ranked.job_rowid GROUP BY group_key
    ), totals AS (
      SELECT COUNT(*) group_total,COALESCE(SUM(job_count),0) job_total,COALESCE(SUM(failed),0) failed_total FROM grouped
    ), page AS (
      SELECT * FROM grouped ORDER BY (checking+running+queued) DESC,running DESC,queued DESC,succeeded DESC,failed DESC,group_key ASC LIMIT ?7 OFFSET ?8
    ) SELECT totals.*,page.* FROM totals LEFT JOIN page ON 1
      ORDER BY (checking+running+queued) DESC,running DESC,queued DESC,succeeded DESC,failed DESC,group_key ASC"#);
    let mut statement = tx.prepare(&sql)?;
    let (mut total, mut job_total, mut failed_total) = (0,0,0);
    let summaries = statement.query_map(params![query,track.unwrap_or("all"),subscription_id,status.unwrap_or("all"),Option::<String>::None,extra_filter.unwrap_or("all"),limit.clamp(1,200),offset.min(i64::MAX as usize) as i64], |row| {
        (total,job_total,failed_total)=(row.get(0)?,row.get(1)?,row.get(2)?);
        let Some(key) = row.get::<_,Option<String>>(3)? else { return Ok(None); };
        Ok(Some((key, row.get::<_,usize>(4)?, row.get::<_,usize>(5)?, row.get::<_,usize>(6)?, row.get::<_,usize>(7)?, row.get::<_,usize>(8)?, row.get::<_,usize>(9)?, row.get::<_,usize>(10)?, row.get::<_,f64>(11)?, row.get::<_,usize>(12)?, row.get::<_,Option<String>>(13)?, row.get::<_,String>(14)?, row.get::<_,String>(15)?, row.get::<_,i64>(16)?, row.get::<_,Option<i64>>(17)?, row.get::<_,Option<i64>>(18)?,row.get::<_,String>(19)?)))
    })?.collect::<rusqlite::Result<Vec<_>>>()?;
    drop(statement);
    let mut groups = Vec::with_capacity(summaries.len());
    for (key,job_count,checking,running,queued,succeeded,failed,total,progress,batch_count,batch_id,tracks,types,created_at_ms,started_at_ms,finished_at_ms,representative_id) in summaries.into_iter().flatten() {
        let representative = tx.query_row("SELECT id,item_id,batch_id,type,status,progress,error,created_at_ms,started_at_ms,finished_at_ms,logs_path,params_json,target_title,retry_of_job_id,retry_replacement_job_id,track,attempt_no FROM job WHERE id=?1", [&representative_id], job_row_from_query_row)?;
        groups.push(JobGroup { key,job_count,checking,running,queued,succeeded,failed,total,progress,batch_count,
            batch_ids: if batch_count == 1 { batch_id.into_iter().collect() } else { Vec::new() },
            tracks: serde_json::from_str(&tracks).unwrap_or_default(), types: serde_json::from_str(&types).unwrap_or_default(),
            created_at_ms,started_at_ms,finished_at_ms,representative });
    }
    let mut representatives = groups.iter().map(|group| group.representative.clone()).collect::<Vec<_>>();
    hydrate_job_target_titles(&tx, &mut representatives)?;
    for (group, representative) in groups.iter_mut().zip(representatives) { group.representative = representative; }
    tx.commit()?;
    Ok(JobGroupPage { groups,total,job_total,failed_total })
}
