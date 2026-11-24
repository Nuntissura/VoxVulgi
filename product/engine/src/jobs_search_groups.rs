use super::{register_functions, FILTERED, QUERY};
use crate::{db, jobs::{hydrate_job_target_titles, job_row_from_query_row, JobRow}, paths::AppPaths, Result};
use rusqlite::params;
use serde::Serialize;
use std::collections::{BTreeSet, HashMap};

#[derive(Debug, Serialize)]
pub struct JobGroup {
    key: String,
    job_count: usize,
    checking: usize,
    running: usize,
    queued: usize,
    succeeded: usize,
    failed: usize,
    total: usize,
    progress: f64,
    batch_count: usize,
    batch_ids: Vec<String>,
    tracks: Vec<String>,
    types: Vec<String>,
    created_at_ms: i64,
    started_at_ms: Option<i64>,
    finished_at_ms: Option<i64>,
    pub(crate) representative: JobRow,
}

#[derive(Debug, Serialize)]
pub struct JobGroupPage {
    pub groups: Vec<JobGroup>,
    pub total: usize,
    pub job_total: usize,
    pub failed_total: usize,
}

#[derive(Debug, Serialize)]
pub struct JobGroupMember {
    pub id: String,
    pub status: String,
}

pub(crate) fn job_group_key(kind: &str, params: &str, track: Option<&str>, item: Option<&str>, id: &str) -> String {
    if matches!(kind, "download_direct_url" | "youtube_subscription_refresh_v1") {
        if let Some(subscription) = serde_json::from_str::<serde_json::Value>(params).ok()
            .and_then(|value| value["subscription_id"].as_str().map(str::trim)
                .filter(|id| !id.is_empty()).map(str::to_owned))
        {
            return subscription;
        }
    }
    if kind == "download_direct_url" && track == Some("youtube_single") {
        format!("__single_videos_no_subscription__:{}", item.unwrap_or(id))
    } else {
        "__unclassified_jobs__".to_owned()
    }
}

#[derive(Default)]
pub(crate) struct BlankJobGroups(HashMap<String, GroupAccumulator>);

struct GroupAccumulator {
    group: JobGroup,
    representative_rank: u8,
    batches: BTreeSet<String>,
    tracks: BTreeSet<String>,
    types: BTreeSet<String>,
}

impl BlankJobGroups {
    pub(crate) fn push(&mut self, job: JobRow, status: &str, progress: f64) {
        let key = job_group_key(&job.job_type, &job.params_json, Some(&job.track), job.item_id.as_deref(), &job.id);
        let rank = match status {
            "running" => 0, "queued" => 1, "failed" => 2, "canceled" => 3, _ => 4,
        };
        let acc = self.0.entry(key.clone()).or_insert_with(|| GroupAccumulator {
            group: JobGroup {
                key, job_count: 0, checking: 0, running: 0, queued: 0, succeeded: 0, failed: 0, total: 0,
                progress: 0.0, batch_count: 0, batch_ids: Vec::new(), tracks: Vec::new(), types: Vec::new(),
                created_at_ms: job.created_at_ms, started_at_ms: None, finished_at_ms: None,
                representative: job.clone(),
            },
            representative_rank: rank, batches: BTreeSet::new(), tracks: BTreeSet::new(), types: BTreeSet::new(),
        });
        let group = &mut acc.group;
        let refresh = job.job_type == "youtube_subscription_refresh_v1";
        group.job_count += 1;
        group.checking += usize::from(refresh && matches!(status, "queued" | "running"));
        group.running += usize::from(status == "running");
        group.queued += usize::from(status == "queued");
        group.succeeded += usize::from(status == "succeeded");
        group.failed += usize::from(matches!(status, "failed" | "canceled"));
        group.total += usize::from(!refresh);
        group.progress += if status == "succeeded" { 1.0 } else { progress.clamp(0.0, 1.0) };
        group.created_at_ms = group.created_at_ms.min(job.created_at_ms);
        group.started_at_ms = group.started_at_ms.into_iter().chain(job.started_at_ms).min();
        group.finished_at_ms = group.finished_at_ms.into_iter().chain(job.finished_at_ms).max();
        if let Some(batch) = &job.batch_id {
            acc.batches.insert(batch.clone());
        }
        acc.tracks.insert(job.track.clone());
        acc.types.insert(job.job_type.clone());
        let representative = &group.representative;
        if rank < acc.representative_rank || (rank == acc.representative_rank
            && (job.created_at_ms, &job.id) > (representative.created_at_ms, &representative.id))
        {
            group.representative = job;
            acc.representative_rank = rank;
        }
    }

    pub(crate) fn finish(self, limit: usize, offset: usize) -> JobGroupPage {
        let mut groups = self.0.into_values().map(|acc| {
            let mut group = acc.group;
            group.progress /= group.job_count as f64;
            group.batch_count = acc.batches.len();
            if group.batch_count == 1 {
                group.batch_ids.extend(acc.batches);
            }
            group.tracks.extend(acc.tracks);
            group.types.extend(acc.types);
            group
        }).collect::<Vec<_>>();
        let total = groups.len();
        let job_total = groups.iter().map(|group| group.job_count).sum();
        let failed_total = groups.iter().map(|group| group.failed).sum();
        groups.sort_by(|left, right| {
            let rank = |g: &JobGroup| (g.checking + g.running + g.queued, g.running, g.queued, g.succeeded, g.failed);
            rank(right).cmp(&rank(left)).then_with(|| left.key.cmp(&right.key))
        });
        let groups = groups.into_iter().skip(offset).take(limit.clamp(1, 200)).collect();
        JobGroupPage { groups, total, job_total, failed_total }
    }
}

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
