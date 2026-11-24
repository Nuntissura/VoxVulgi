use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{
    de::{IgnoredAny, MapAccess, Visitor},
    Deserialize, Deserializer,
};
use serde_json::{json, Value};

use crate::{
    archive_quality, job_activity,
    jobs::{durable_job_track_label, JobRow, JobStatus, JobsTrackActivityPage},
    paths::AppPaths,
    subscriptions::{SubscriptionActivityRow, SubscriptionDownloadActivityRow},
    surreal_trial::SurrealTrial,
};

use super::{decode_job, exact_id_binding, now_ms, JOB_COLUMNS};

#[derive(Clone, Copy)]
enum ActivityView {
    Now,
    Attention,
    History,
}

impl ActivityView {
    fn parse(view: &str) -> Result<Self, String> {
        match view {
            "now" => Ok(Self::Now),
            "attention" => Ok(Self::Attention),
            "history" => Ok(Self::History),
            _ => Err("Unknown activity view".into()),
        }
    }

    fn statuses(self) -> &'static [&'static str] {
        match self {
            Self::Now => &["running", "queued"],
            Self::Attention => &["failed"],
            Self::History => &["succeeded", "failed", "canceled"],
        }
    }

    fn extra_condition(self) -> &'static str {
        match self {
            Self::Attention => {
                "AND (retry_replacement_job_id = NONE OR retry_replacement_job_id = NULL)"
            }
            _ => "",
        }
    }
}

#[derive(Clone, Copy)]
enum ActivityLane {
    InstagramSingle,
    InstagramRecurring,
    ImageSingle,
    ImageRecurring,
}

impl ActivityLane {
    fn matches(self, raw_track: Option<&str>, params_json: &str) -> bool {
        let recurring = match self {
            Self::InstagramSingle | Self::InstagramRecurring => {
                if raw_track != Some("instagram") {
                    return true;
                }
                let params =
                    serde_json::from_str::<SubscriptionParams>(params_json).unwrap_or_default();
                params.subscription.unwrap_or(false)
                    || params.instagram_subscription.unwrap_or(false)
            }
            Self::ImageSingle | Self::ImageRecurring => {
                let params =
                    serde_json::from_str::<SubscriptionParams>(params_json).unwrap_or_default();
                params.source_subscription.unwrap_or(false)
            }
        };
        recurring == matches!(self, Self::InstagramRecurring | Self::ImageRecurring)
    }
}

#[derive(Default)]
struct SubscriptionParams {
    subscription: Option<bool>,
    instagram_subscription: Option<bool>,
    source_subscription: Option<bool>,
}

impl<'de> Deserialize<'de> for SubscriptionParams {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SubscriptionParamsVisitor;

        impl<'de> Visitor<'de> for SubscriptionParamsVisitor {
            type Value = SubscriptionParams;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("job parameter object")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut params = SubscriptionParams::default();
                while let Some(key) = map.next_key::<String>()? {
                    let field = match key.as_str() {
                        "subscription_id" => &mut params.subscription,
                        "instagram_subscription_id" => &mut params.instagram_subscription,
                        "source_subscription_id" => &mut params.source_subscription,
                        _ => {
                            map.next_value::<IgnoredAny>()?;
                            continue;
                        }
                    };
                    // SQLite JSON paths use the first occurrence of an object key.
                    let present = map.next_value::<Option<IgnoredAny>>()?.is_some();
                    field.get_or_insert(present);
                }
                Ok(params)
            }
        }

        deserializer.deserialize_map(SubscriptionParamsVisitor)
    }
}

struct ActivityScope {
    tracks: &'static [&'static str],
    lane: Option<ActivityLane>,
}

impl ActivityScope {
    fn parse(source: &str) -> Result<Self, String> {
        use ActivityLane::*;
        let (tracks, lane): (&[&str], _) = match source {
            "all" => (&[], None),
            "youtube" => (&["youtube_single", "youtube_recurring"], None),
            "video_singles" => (&["youtube_single", "other_video"], None),
            "video_subscriptions" => (&["youtube_recurring"], None),
            "instagram" => (
                &["instagram_single", "instagram_recurring", "instagram"],
                None,
            ),
            "instagram_singles" => (&["instagram_single", "instagram"], Some(InstagramSingle)),
            "instagram_subscriptions" => (
                &["instagram_recurring", "instagram"],
                Some(InstagramRecurring),
            ),
            "tiktok" => (&["tiktok_single", "tiktok_recurring"], None),
            "tiktok_singles" => (&["tiktok_single"], None),
            "tiktok_subscriptions" => (&["tiktok_recurring"], None),
            "other" => (&["other_video"], None),
            "images" => (&["image_archive"], None),
            "image_singles" => (&["image_archive"], Some(ImageSingle)),
            "image_subscriptions" => (&["image_archive"], Some(ImageRecurring)),
            "localization" => (&["localization"], None),
            _ => return Err("Unknown activity source".into()),
        };
        Ok(Self { tracks, lane })
    }
}

#[derive(Deserialize)]
struct StatusCount {
    status: String,
    total: usize,
}

#[derive(Deserialize)]
struct ActivitySnapshot {
    counts: Vec<StatusCount>,
    jobs: Vec<Value>,
}

const ACTIVITY_SORT: &str = "IF status = 'running' { 0 } ELSE { 1 }";

fn snapshot_query(track_condition: &str, extra: &str) -> String {
    format!(
        r#"
BEGIN TRANSACTION;
LET $counts = SELECT status, count() AS total FROM job
    WHERE {track_condition} AND status IN $statuses {extra} GROUP BY status;
LET $total = math::sum($counts.total);
LET $jobs = IF $total > $offset {{
    LET $candidates = $statuses.map(|$wanted| {{
        SELECT id, <string>vv_id AS lexical_id, created_at_ms, {ACTIVITY_SORT} AS priority
            FROM job WHERE {track_condition} AND status = $wanted {extra}
            ORDER BY created_at_ms DESC, lexical_id DESC LIMIT $prefix
    }});
    LET $ordered = SELECT id, lexical_id, created_at_ms, priority FROM array::flatten($candidates)
        ORDER BY priority ASC, created_at_ms DESC, lexical_id DESC LIMIT $limit START $offset;
    $ordered.map(|$entry| SELECT {JOB_COLUMNS} FROM ONLY $entry.id)
}} ELSE {{ [] }};
RETURN {{counts: $counts, jobs: $jobs}};
COMMIT TRANSACTION;
"#
    )
}

const SUBSCRIPTION_TITLES: &str = r#"
RETURN $lookups.map(|$entry| {
    LET $key = IF $entry.uuid_reference { $entry.bound } ELSE { string::slice($entry.bound, 1) };
    RETURN SELECT VALUE title FROM ONLY type::record($entry.source_table, $key);
});
"#;

const YOUTUBE_RUNNING_REFRESH_IDS: &str = r#"
SELECT VALUE params_json FROM job
WHERE type = 'youtube_subscription_refresh_v1' AND status = 'running';
"#;

const YOUTUBE_REFRESH_ACTIVITY: &str = r#"
BEGIN TRANSACTION;
LET $refreshers = SELECT vv_id AS job_id, params_json FROM job
    WHERE type = 'youtube_subscription_refresh_v1' AND status = 'running';
RETURN $refreshers.map(|$refresh| {
    LET $batch = SELECT vv_id, type, status, target_title, progress, started_at_ms FROM job
        WHERE batch_id = $refresh.job_id;
    LET $counts = SELECT status, count() AS total FROM $batch
        WHERE type = 'download_direct_url' GROUP BY status;
    LET $current = SELECT vv_id, target_title, progress, started_at_ms FROM $batch
        WHERE type = 'download_direct_url' AND status = 'running'
        ORDER BY started_at_ms DESC, vv_id DESC LIMIT 1;
    RETURN {job_id: $refresh.job_id, params_json: $refresh.params_json, counts: $counts, current: $current[0]};
});
COMMIT TRANSACTION;
"#;

/// Refresh batches that still hold queued or running direct downloads, every direct-download
/// status in them, and the newest running downloads. Indexed reads only: per-batch subqueries
/// inside `map` scan the job table once per batch (over a minute on the migrated queue).
const YOUTUBE_DOWNLOAD_ACTIVITY: &str = r#"
BEGIN TRANSACTION;
LET $active = (SELECT batch_id FROM job WITH INDEX idx_vv_provider_refresh_pending
    WHERE type = 'download_direct_url' AND status IN ['queued', 'running'] AND batch_id != NULL AND batch_id != NONE
    GROUP BY batch_id).batch_id;
LET $refreshers = SELECT vv_id, params_json FROM $active.map(|$batch| type::record('job', $batch))
    WHERE type = 'youtube_subscription_refresh_v1';
LET $counts = SELECT batch_id, status, count() AS total FROM job WITH INDEX idx_vv_job_batch_created
    WHERE batch_id IN $refreshers.vv_id AND type = 'download_direct_url' GROUP BY batch_id, status;
LET $current = SELECT type::record('job', batch_id).params_json AS params_json, target_title, progress,
        started_at_ms, vv_id
    FROM job WITH INDEX idx_vv_provider_refresh_pending
    WHERE type = 'download_direct_url' AND status = 'running' AND batch_id IN $refreshers.vv_id
    ORDER BY started_at_ms DESC, vv_id DESC LIMIT 200;
RETURN {refreshers: $refreshers, counts: $counts, current: $current};
COMMIT TRANSACTION;
"#;

#[derive(Deserialize)]
struct RefreshActivity {
    job_id: String,
    params_json: String,
    counts: Vec<StatusCount>,
    current: Option<CurrentDownload>,
}

#[derive(Deserialize)]
struct DownloadRefresh {
    vv_id: String,
    params_json: String,
}

#[derive(Deserialize)]
struct BatchStatusCount {
    batch_id: String,
    #[serde(flatten)]
    count: StatusCount,
}

#[derive(Deserialize)]
struct CurrentDownload {
    target_title: Option<String>,
    progress: Option<f32>,
}

#[derive(Deserialize)]
struct CurrentSubscriptionDownload {
    params_json: String,
    #[serde(flatten)]
    download: CurrentDownload,
}

#[derive(Deserialize)]
struct SubscriptionDownloadSnapshot {
    refreshers: Vec<DownloadRefresh>,
    counts: Vec<BatchStatusCount>,
    current: Vec<CurrentSubscriptionDownload>,
}

#[derive(Default)]
struct DownloadCounts {
    queued: i64,
    running: i64,
    succeeded: i64,
    failed: i64,
}

impl DownloadCounts {
    fn add(&mut self, counts: Vec<StatusCount>) {
        for count in counts {
            let field = match count.status.as_str() {
                "queued" => &mut self.queued,
                "running" => &mut self.running,
                "succeeded" => &mut self.succeeded,
                "failed" | "canceled" => &mut self.failed,
                _ => continue,
            };
            *field += count.total as i64;
        }
    }
}

fn refresh_source_id(params: &str) -> Option<String> {
    let params: Value = serde_json::from_str(params).ok()?;
    params["subscription_id"].as_str().map(str::to_owned)
}

impl SurrealTrial {
    pub fn desktop_youtube_subscriptions_active_refresh_ids(&self) -> Result<Vec<String>, String> {
        let result = self.query(YOUTUBE_RUNNING_REFRESH_IDS, json!({}))?;
        let params: Vec<String> = super::decode_rows(result, "running YouTube refresh parameters")?;
        Ok(params
            .iter()
            .filter_map(|params| crate::jobs::youtube_refresh_subscription_id(params))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect())
    }

    pub fn desktop_youtube_subscriptions_activity(
        &self,
    ) -> Result<Vec<SubscriptionActivityRow>, String> {
        let result = self.query(YOUTUBE_REFRESH_ACTIVITY, json!({}))?;
        let rows = result
            .into_iter()
            .find(Value::is_array)
            .ok_or("Missing YouTube refresh activity")?;
        let refreshers: Vec<RefreshActivity> = serde_json::from_value(rows)
            .map_err(|error| format!("Invalid YouTube refresh activity: {error}"))?;
        Ok(refreshers
            .into_iter()
            .filter_map(|refresh| {
                let subscription_id = refresh_source_id(&refresh.params_json)?;
                let mut counts = DownloadCounts::default();
                counts.add(refresh.counts);
                let phase = if counts.queued + counts.running > 0 {
                    "downloading"
                } else if counts.succeeded + counts.failed == 0 {
                    "checking"
                } else {
                    "idle"
                };
                let (current_title, current_progress) = refresh
                    .current
                    .map(|row| (row.target_title, row.progress))
                    .unwrap_or_default();
                Some(SubscriptionActivityRow {
                    subscription_id,
                    refresh_job_id: Some(refresh.job_id),
                    phase: phase.into(),
                    queued: counts.queued,
                    running: counts.running,
                    succeeded: counts.succeeded,
                    failed: counts.failed,
                    current_title,
                    current_progress,
                })
            })
            .collect())
    }

    pub fn desktop_subscription_download_activity(
        &self,
    ) -> Result<Vec<SubscriptionDownloadActivityRow>, String> {
        let result = self.query(YOUTUBE_DOWNLOAD_ACTIVITY, json!({}))?;
        let snapshot = result
            .into_iter()
            .find(Value::is_object)
            .ok_or("Missing YouTube download activity")?;
        let snapshot: SubscriptionDownloadSnapshot = serde_json::from_value(snapshot)
            .map_err(|error| format!("Invalid YouTube download activity: {error}"))?;
        let mut counts = BTreeMap::<String, DownloadCounts>::new();
        let refreshers: HashMap<String, String> = snapshot.refreshers.into_iter()
            .map(|refresh| (refresh.vv_id, refresh.params_json)).collect();
        for batch in snapshot.counts {
            if let Some(subscription_id) = refreshers.get(&batch.batch_id).and_then(|params| refresh_source_id(params)) {
                counts.entry(subscription_id).or_default().add(vec![batch.count]);
            }
        }
        let mut activity = counts
            .into_iter()
            .map(|(subscription_id, counts)| {
                (
                    subscription_id.clone(),
                    SubscriptionDownloadActivityRow {
                        subscription_id,
                        queued: counts.queued,
                        running: counts.running,
                        succeeded: counts.succeeded,
                        failed: counts.failed,
                        current_title: None,
                        current_progress: None,
                    },
                )
            })
            .collect::<BTreeMap<_, _>>();
        for row in snapshot.current {
            if let Some(id) = refresh_source_id(&row.params_json) {
                if let Some(activity) = activity.get_mut(&id) {
                    if activity.current_title.is_none() {
                        activity.current_title = row
                            .download
                            .target_title
                            .filter(|title| !title.trim().is_empty());
                    }
                    if activity.current_progress.is_none() {
                        activity.current_progress =
                            row.download.progress.filter(|value| value.is_finite());
                    }
                }
            }
        }
        Ok(activity.into_values().collect())
    }

    pub fn desktop_queued_download_batch_ids(&self, batch_id: &str) -> Result<Vec<String>, String> {
        if batch_id.trim().is_empty() {
            return Err("batch_id is required".into());
        }
        const MAX_BATCH: usize = 1500;
        const PAGE_SIZE: usize = 256;
        let (bound, uuid_reference) = exact_id_binding(batch_id);
        let mut cursor: Option<(i64, String)> = None;
        let mut ids = Vec::new();
        loop {
            let (created, id) = cursor
                .as_ref()
                .map_or((0, ""), |(created, id)| (*created, id.as_str()));
            let rows = self.query(
                "LET $batch = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
                 SELECT <string>vv_id AS id, params_json, created_at_ms FROM job
                 WHERE batch_id = $batch AND status = 'queued' AND type = 'download_direct_url'
                    AND track IN ['youtube_single', 'other_video']
                    AND ($first OR created_at_ms > $created OR (created_at_ms = $created
                        AND <string>vv_id > string::slice($last_id, 1)))
                 ORDER BY created_at_ms ASC, id ASC LIMIT $page_size;",
                json!({
                    "bound":bound,"uuid_reference":uuid_reference,"first":cursor.is_none(),
                    "created":created,"last_id":format!("~{id}"),"page_size":PAGE_SIZE
                }),
            )?;
            let rows = crate::surreal_trial_work_store::result_rows(&rows, 1)?;
            for row in rows {
                let id = row["id"].as_str().ok_or("Batch job ID is missing")?;
                let created = row["created_at_ms"]
                    .as_i64()
                    .ok_or("Batch job creation time is missing")?;
                let params = row["params_json"]
                    .as_str()
                    .ok_or("Batch job parameters are missing")?;
                cursor = Some((created, id.to_owned()));
                let subscribed = match serde_json::from_str::<SubscriptionParams>(params) {
                    Ok(params) => params.subscription.unwrap_or(false),
                    Err(_) => {
                        serde_json::from_str::<Value>(params)
                            .map_err(|_| "Batch contains invalid job parameters")?;
                        false
                    }
                };
                if !subscribed {
                    ids.push(id.to_owned());
                    if ids.len() > MAX_BATCH {
                        return Err("batch must contain 1-1500 queued foreground downloads".into());
                    }
                }
            }
            if rows.len() < PAGE_SIZE {
                return if ids.is_empty() {
                    Err("batch must contain 1-1500 queued foreground downloads".into())
                } else {
                    Ok(ids)
                };
            }
        }
    }

    pub fn desktop_jobs_track_activity(
        &self,
        track: &str,
        limit: usize,
        offset: usize,
    ) -> Result<JobsTrackActivityPage, String> {
        let track = track.trim();
        if durable_job_track_label(Some(track)) == "unclassified" {
            return Err(format!("unsupported canonical job track: {track}"));
        }
        let limit = limit.clamp(1, 500);
        let offset = offset.min(i64::MAX as usize);
        let page = self.desktop_activity_snapshot(&[track], ActivityView::Now, limit, offset)?;
        let active_total = page.counts.iter().map(|count| count.total).sum();
        let count = |status| {
            page.counts
                .iter()
                .find(|entry| entry.status == status)
                .map_or(0, |entry| entry.total)
        };
        let queued = count("queued");
        let running = count("running");
        let jobs = page
            .jobs
            .into_iter()
            .map(decode_job)
            .collect::<Result<_, _>>()?;
        Ok(JobsTrackActivityPage {
            jobs,
            queued,
            running,
            active_total,
            limit,
            offset,
            has_more: offset.saturating_add(limit) < active_total,
            generated_at_ms: now_ms(),
        })
    }

    pub fn desktop_operator_activity_page(
        &self,
        paths: &AppPaths,
        source: &str,
        view: &str,
        offset: usize,
        limit: usize,
    ) -> Result<Value, String> {
        let scope = ActivityScope::parse(source)?;
        let view = ActivityView::parse(view)?;
        let limit = limit.clamp(1, 50);
        let offset = offset.min(i64::MAX as usize);
        let (total, mut jobs) = match scope.lane {
            Some(lane) => {
                self.desktop_activity_split_page(scope.tracks, lane, view, limit, offset)?
            }
            None => {
                let page = self.desktop_activity_snapshot(scope.tracks, view, limit, offset)?;
                let total = page.counts.iter().map(|entry| entry.total).sum();
                (
                    total,
                    page.jobs
                        .into_iter()
                        .map(decode_job)
                        .collect::<Result<_, _>>()?,
                )
            }
        };
        self.desktop_hydrate_job_titles(&mut jobs)?;
        self.desktop_activity_subscription_titles(&mut jobs)?;
        let jobs = jobs
            .into_iter()
            .map(|job| {
                let live = (job.status == JobStatus::Running)
                    .then(|| job_activity::get(paths, &job.id))
                    .flatten();
                let quality = job
                    .id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
                    .then(|| archive_quality::read(paths, &job.id))
                    .flatten();
                json!({"quality":quality, "job":job, "live":live})
            })
            .collect::<Vec<_>>();
        Ok(json!({
            "jobs":jobs,"total":total,"offset":offset,"limit":limit,
            "has_more":offset.saturating_add(limit) < total,"generated_at_ms":now_ms()
        }))
    }

    fn desktop_activity_snapshot(
        &self,
        tracks: &[&str],
        view: ActivityView,
        limit: usize,
        offset: usize,
    ) -> Result<ActivitySnapshot, String> {
        let track_condition = if tracks.is_empty() {
            "true"
        } else {
            "track IN $tracks"
        };
        let snapshot = self.query(
            &snapshot_query(track_condition, view.extra_condition()),
            json!({
                "tracks":tracks,"statuses":view.statuses(),"limit":limit,"offset":offset,
                "prefix":offset.saturating_add(limit).min(i64::MAX as usize)
            }),
        )?;
        let snapshot = snapshot
            .into_iter()
            .find(Value::is_object)
            .ok_or("SurrealDB did not return the Jobs activity snapshot")?;
        serde_json::from_value(snapshot)
            .map_err(|error| format!("Invalid Jobs activity snapshot: {error}"))
    }

    fn desktop_activity_split_page(
        &self,
        tracks: &[&str],
        lane: ActivityLane,
        view: ActivityView,
        limit: usize,
        offset: usize,
    ) -> Result<(usize, Vec<JobRow>), String> {
        const PAGE_SIZE: usize = 128;
        let mut total = 0;
        let mut page = Vec::new();
        let mut cursor: Option<(i64, i64, String)> = None;
        loop {
            let (priority, created, id) = cursor
                .as_ref()
                .map_or((0, 0, ""), |(priority, created, id)| {
                    (*priority, *created, id.as_str())
                });
            let boundary = if cursor.is_some() {
                format!(
                    r#"
                    AND (({ACTIVITY_SORT}) > $priority OR (({ACTIVITY_SORT}) = $priority AND
                    (created_at_ms < $created OR (created_at_ms = $created
                        AND <string>vv_id < string::slice($last_id, 1)))))
                "#
                )
            } else {
                String::new()
            };
            let rows = self.query(
                &format!(
                    "SELECT {JOB_COLUMNS}, <string>vv_id AS lexical_id, {ACTIVITY_SORT} AS priority
                     FROM job WHERE track IN $tracks AND status IN $statuses {} {boundary}
                     ORDER BY priority ASC, created_at_ms DESC, lexical_id DESC LIMIT $page_size;",
                    view.extra_condition(),
                ),
                json!({
                    "tracks":tracks,"statuses":view.statuses(),"priority":priority,
                    "created":created,"last_id":format!("~{id}"),"page_size":PAGE_SIZE
                }),
            )?;
            let rows = rows
                .into_iter()
                .next()
                .and_then(|rows| match rows {
                    Value::Array(rows) => Some(rows),
                    _ => None,
                })
                .ok_or("SurrealDB did not return Jobs activity rows")?;
            let last_page = rows.len() < PAGE_SIZE;
            for row in rows {
                let id = row["id"].as_str().ok_or("Activity job ID is missing")?;
                let priority = row["priority"]
                    .as_i64()
                    .ok_or("Activity priority is missing")?;
                let created = row["created_at_ms"]
                    .as_i64()
                    .ok_or("Activity creation time is missing")?;
                cursor = Some((priority, created, id.to_owned()));
                let params = row["params_json"]
                    .as_str()
                    .ok_or("Activity job parameters are missing")?;
                if lane.matches(row["track"].as_str(), params) {
                    if total >= offset && page.len() < limit {
                        page.push(decode_job(row)?);
                    }
                    total += 1;
                }
            }
            if last_page {
                return Ok((total, page));
            }
        }
    }

    fn desktop_activity_subscription_titles(&self, jobs: &mut [JobRow]) -> Result<(), String> {
        let lookups = jobs.iter_mut().filter_map(|job| {
            if job.target_title.as_deref().is_some_and(|title| !title.trim().is_empty()) {
                return None;
            }
            let source_table = match job.job_type.as_str() {
                "youtube_subscription_refresh_v1" => "youtube_subscription",
                "instagram_subscription_refresh_v1" => "instagram_subscription",
                "tiktok_subscription_refresh_v1" => "tiktok_subscription",
                _ => return None,
            };
            let params: Value = serde_json::from_str(&job.params_json).ok()?;
            let (bound, uuid_reference) = exact_id_binding(params["subscription_id"].as_str()?);
            Some((job, json!({"source_table":source_table,"bound":bound,"uuid_reference":uuid_reference})))
        }).collect::<Vec<_>>();
        if lookups.is_empty() {
            return Ok(());
        }
        let params = lookups.iter().map(|(_, value)| value).collect::<Vec<_>>();
        let titles = self.query(SUBSCRIPTION_TITLES, json!({"lookups":params}))?;
        let titles: Vec<Option<String>> =
            super::decode_rows(titles, "activity subscription titles")?;
        if titles.len() != lookups.len() {
            return Err("SurrealDB did not return all activity subscription titles".into());
        }
        for ((job, _), title) in lookups.into_iter().zip(titles) {
            job.target_title = title;
        }
        Ok(())
    }
}
