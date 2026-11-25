use crate::jobs::JobRow;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};

#[cfg(not(feature = "surreal_only"))]
#[path = "jobs_search_groups_sqlite.rs"]
mod sqlite;
#[cfg(not(feature = "surreal_only"))]
pub use sqlite::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobSearchPage {
    pub jobs: Vec<JobRow>,
    pub filtered_total: usize,
    pub limit: usize,
    pub offset: usize,
}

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
