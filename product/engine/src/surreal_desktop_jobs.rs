use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::jobs::{
    apply_job_target_titles, build_job_attempt_rows, durable_job_track_label, job_canonical_key,
    job_group_key, job_title_identities, BlankJobGroups, JobDetail, JobGroupMember, JobGroupPage,
    JobRow, JobStatus, JobTitleCandidate, JobsOverviewCounts, JobsOverviewSnapshot,
};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::now_ms;

#[path = "surreal_desktop_job_activity.rs"]
mod activity;
#[path = "surreal_desktop_queue.rs"]
mod queue;
#[path = "surreal_desktop_queue_admission.rs"]
mod queue_admission;
pub(crate) use queue_admission::migrated_youtube_refusal;
pub(crate) use queue::NEEDS_YOUTUBE_SIGN_IN;
pub(crate) use queue_admission::CopiedRecurring;
#[path = "surreal_desktop_job_runtime.rs"]
mod runtime;
#[path = "surreal_desktop_job_search.rs"]
pub(crate) mod search;

pub(crate) struct JobGroupScope<'a> {
    pub(crate) query: &'a str,
    pub(crate) track: Option<&'a str>,
    pub(crate) subscription_id: Option<&'a str>,
    pub(crate) status: Option<&'a str>,
    pub(crate) extra_filter: Option<&'a str>,
}

pub(crate) const JOB_COLUMNS: &str =
    "vv_id AS id, item_id, batch_id, type AS job_type, status, progress, error, \
    created_at_ms, started_at_ms, finished_at_ms, logs_path, params_json, target_title, \
    retry_of_job_id, retry_replacement_job_id, track, attempt_no, auto_retry_not_before_ms, \
    auto_retry_class, auto_retry_count, wait_reason";

const RUNNING_PREVIEW_LIMIT: usize = 100;
const QUEUED_PREVIEW_LIMIT: usize = 200;
const ATTENTION_PREVIEW_LIMIT: usize = 200;
const HISTORY_PREVIEW_LIMIT: usize = 200;
const OVERVIEW_COUNTS: &str = "SELECT status, count() AS total FROM job";

// The library lookup by source address is one index read per address, ordered afterwards:
// ordering inside that read makes the store walk the whole library for every job that has no
// library item yet.
const TITLE_CANDIDATES: &str = r#"
RETURN $sources.map(|$source| {
    LET $media_id = string::slice($source.media_id, 1);
    LET $overrides = SELECT VALUE title FROM media_title_override
        WHERE service = $source.service AND media_id = $media_id LIMIT 1;
    LET $remote = SELECT VALUE raw_title FROM media_provider_metadata
        WHERE service = $source.service AND media_id = $media_id LIMIT 1;
    LET $identity = SELECT library_item_id, canonical_url FROM ONLY
        type::record('media_source_identity', string::concat($source.service, '__', $media_id));
    LET $linked = IF $identity.library_item_id != NONE AND $identity.library_item_id != NULL {
        SELECT VALUE title FROM ONLY type::record('library_item', $identity.library_item_id)
    } ELSE { NONE };
    -- WP-0372 (VV-0372-TD-005): the address arrives guarded and raw.
    LET $url = string::slice($source.url, 1);
    LET $canonical = $identity.canonical_url;
    LET $by_address = IF $linked != NONE AND $linked != NULL { [] } ELSE {
        array::concat(
            (SELECT title, created_at_ms, vv_id FROM library_item WITH INDEX idx_vv_library_uri
                WHERE source_uri IN array::concat([$url], [$source.url_raw])),
            IF $canonical != NONE AND $canonical != NULL AND $canonical != $url {
                (SELECT title, created_at_ms, vv_id FROM library_item WITH INDEX idx_vv_library_uri
                    WHERE source_uri = $canonical)
            } ELSE { [] })
    };
    LET $direct = SELECT title, created_at_ms, vv_id FROM $by_address
        ORDER BY created_at_ms DESC, vv_id DESC LIMIT 1;
    RETURN { service: $source.service, media_id: $media_id,
        override_title: $overrides[0], remote_title: $remote[0], library_title: $linked ?? $direct[0].title };
});
"#;

const SUBSCRIPTION_JOB_IDS: &str = r#"
LET $subscription = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
SELECT VALUE source_job_id FROM media_source_association WHERE source_subscription_id = $subscription;
SELECT VALUE type::record('media_source_identity', string::concat(service, '__', media_id)).active_job_id
    FROM media_source_membership WHERE source_subscription_id = $subscription;
"#;

#[derive(Deserialize)]
struct TitleCandidate {
    service: String,
    media_id: String,
    override_title: Option<String>,
    remote_title: Option<String>,
    library_title: Option<String>,
}

#[derive(Deserialize)]
struct ItemContext {
    item_id: String,
    title: String,
    source_uri: String,
    media_path: String,
}

#[derive(Deserialize)]
struct ArchivedAttempt {
    attempt_no: i64,
    batch_id: Option<String>,
    track: Option<String>,
    status: String,
    error: Option<String>,
    created_at_ms: i64,
    started_at_ms: Option<i64>,
    finished_at_ms: Option<i64>,
    logs_path: String,
}

#[derive(Deserialize)]
struct StatusCount {
    status: Option<String>,
    total: usize,
}

impl ArchivedAttempt {
    fn into_job_row(self, current: &JobRow) -> JobRow {
        JobRow {
            attempt_no: attempt_no(self.attempt_no),
            batch_id: self.batch_id,
            track: durable_job_track_label(self.track.as_deref()),
            status: job_status(&self.status),
            error: self.error,
            created_at_ms: self.created_at_ms,
            started_at_ms: self.started_at_ms,
            finished_at_ms: self.finished_at_ms,
            logs_path: self.logs_path,
            progress: 0.0,
            retry_of_job_id: None,
            retry_replacement_job_id: None,
            auto_retry_not_before_ms: None,
            wait_reason: None,
            ..current.clone()
        }
    }
}

impl SurrealTrial {
    /// The rehearsal keeps its migrated store read-only while this keyset scan runs.
    pub fn desktop_jobs_groups_page(
        &self,
        query: &str,
        limit: usize,
        offset: usize,
        track: Option<&str>,
        subscription_id: Option<&str>,
        status: Option<&str>,
        extra_filter: Option<&str>,
    ) -> Result<JobGroupPage, String> {
        let mut groups = BlankJobGroups::default();
        self.desktop_scan_group_jobs(
            JobGroupScope {
                query,
                track,
                subscription_id,
                status,
                extra_filter,
            },
            |job, raw_status, progress| groups.push(job, &raw_status, progress),
        )?;
        let mut page = groups.finish(limit, offset);
        let mut representatives = page
            .groups
            .iter()
            .map(|group| group.representative.clone())
            .collect::<Vec<_>>();
        self.desktop_hydrate_job_titles(&mut representatives)?;
        for (group, representative) in page.groups.iter_mut().zip(representatives) {
            group.representative = representative;
        }
        Ok(page)
    }

    pub fn desktop_jobs_group_members(
        &self,
        query: &str,
        group_key: &str,
        track: Option<&str>,
        subscription_id: Option<&str>,
        status: Option<&str>,
        extra_filter: Option<&str>,
    ) -> Result<Vec<JobGroupMember>, String> {
        let mut members = Vec::new();
        self.desktop_scan_group_jobs(
            JobGroupScope {
                query,
                track,
                subscription_id,
                status,
                extra_filter,
            },
            |job, status, _| {
                if job_group_key(
                    &job.job_type,
                    &job.params_json,
                    Some(&job.track),
                    job.item_id.as_deref(),
                    &job.id,
                ) == group_key
                {
                    members.push((job.created_at_ms, JobGroupMember { id: job.id, status }));
                }
            },
        )?;
        members.sort_by(|(left_created, left), (right_created, right)| {
            right_created
                .cmp(left_created)
                .then_with(|| right.id.cmp(&left.id))
        });
        Ok(members.into_iter().map(|(_, member)| member).collect())
    }

    pub(crate) fn desktop_scan_group_jobs(
        &self,
        scope: JobGroupScope<'_>,
        mut visit: impl FnMut(JobRow, String, f64),
    ) -> Result<(), String> {
        let query = scope.query.trim().to_lowercase();
        let track = scope.track.unwrap_or("all");
        let status = scope.status.unwrap_or("all");
        let extra_filter = scope.extra_filter.unwrap_or("all");
        if !matches!(
            extra_filter,
            "all"
                | "failed"
                | "auth_blocked"
                | "retried"
                | "unretried"
                | "succeeded_retry"
                | "missing_title"
                | "no_output"
        ) {
            return Ok(());
        }
        let associated = scope
            .subscription_id
            .map(|id| self.desktop_subscription_job_ids(id))
            .transpose()?;
        let track_condition = match track {
            "all" | "unclassified" => "true",
            "instagram_single" => "track IN ['instagram_single', 'instagram']",
            _ => "track = string::slice($track, 1)",
        };
        let status_condition = match status {
            "all" => "true",
            "active" => "status IN ['active', 'queued', 'running']",
            "terminal" => "status IN ['terminal', 'succeeded', 'failed', 'canceled']",
            "failed_or_canceled" => "status IN ['failed_or_canceled', 'failed', 'canceled']",
            _ => "status = string::slice($status, 1)",
        };
        const PAGE_SIZE: usize = 512;
        // The range on the creation time is what lets the store walk its creation index; a
        // compound `created > x OR (created = x AND id > y)` cursor scans the table per page.
        let sql = format!(
            "SELECT {JOB_COLUMNS} FROM job
                WHERE created_at_ms >= $created AND {track_condition} AND {status_condition}
                ORDER BY created_at_ms ASC, id ASC LIMIT $limit;"
        );
        // Rows are matched in fixed groups of `PAGE_SIZE` in scan order: direct text matches of
        // a group are visited before its context matches.
        let mut text_search = search::JobTextSearch::new(&query);
        let mut match_group = |rows: Vec<Value>| -> Result<(), String> {
            let mut candidates = Vec::new();
            for row in rows {
                let raw_status = row["status"]
                    .as_str()
                    .ok_or("Invalid SurrealDB group status")?
                    .to_owned();
                let progress = row["progress"]
                    .as_f64()
                    .ok_or("Invalid SurrealDB group progress")?;
                let retried_in_place = row["attempt_no"]
                    .as_i64()
                    .is_some_and(|attempt| attempt > 1);
                let job = decode_job(row)?;
                if (track != "unclassified" || job.track == "unclassified")
                    && group_scope_matches(&job, scope.subscription_id, associated.as_ref())
                    && group_extra_filter_matches(&job, &raw_status, retried_in_place, extra_filter)
                {
                    if query.is_empty() || search::job_text_matches(&job, &raw_status, &query) {
                        visit(job, raw_status, progress);
                    } else {
                        candidates.push((job, raw_status, progress));
                    }
                }
            }
            if !candidates.is_empty() {
                let jobs = candidates.iter().map(|(job, _, _)| job).collect::<Vec<_>>();
                let matches = self.desktop_match_job_context(&mut text_search, &jobs)?;
                for (job, status, progress) in candidates {
                    if matches.contains(&job.id) {
                        visit(job, status, progress);
                    }
                }
            }
            Ok(())
        };
        let mut pending = Vec::<Value>::new();
        scan_creation_pages(i64::MIN, PAGE_SIZE, |created, limit| {
            let result = self.query(&sql, json!({"created": created, "track": format!("~{track}"),
                "status": format!("~{status}"), "limit": limit}))?;
            decode_rows(result, "Jobs group page candidates")
        }, |rows| {
            pending.extend(rows);
            while pending.len() >= PAGE_SIZE {
                match_group(pending.drain(..PAGE_SIZE).collect())?;
            }
            Ok(true)
        })?;
        if !pending.is_empty() {
            match_group(pending)?;
        }
        Ok(())
    }

    pub(crate) fn desktop_subscription_job_ids(&self, id: &str) -> Result<HashSet<String>, String> {
        let (bound, uuid_reference) = exact_id_binding(id);
        let result = self.query(
            SUBSCRIPTION_JOB_IDS,
            json!({"bound": bound, "uuid_reference": uuid_reference}),
        )?;
        let [_, association, membership]: [Value; 3] = result
            .try_into()
            .map_err(|_| "SurrealDB did not return all Jobs subscription scopes")?;
        let mut ids = HashSet::new();
        for rows in [association, membership] {
            let rows: Vec<Option<String>> = serde_json::from_value(rows)
                .map_err(|error| format!("Invalid SurrealDB Jobs subscription scope: {error}"))?;
            ids.extend(rows.into_iter().flatten());
        }
        Ok(ids)
    }

    pub fn desktop_list_jobs(&self, limit: usize, offset: usize) -> Result<Vec<JobRow>, String> {
        let mut jobs = self.desktop_job_rows(
            "FROM job ORDER BY created_at_ms DESC, id DESC LIMIT $limit START $offset;",
            json!({"limit": limit, "offset": offset}),
        )?;
        self.desktop_hydrate_job_titles(&mut jobs)?;
        Ok(jobs)
    }

    pub fn desktop_list_jobs_live(
        &self,
        recent_limit: usize,
        active_limit: usize,
        terminal_limit: usize,
    ) -> Result<Vec<JobRow>, String> {
        let result = self.query(
            &format!(
                "SELECT {JOB_COLUMNS} FROM job WHERE status IN ['queued', 'running']
                    ORDER BY created_at_ms DESC, id DESC LIMIT $active;
                 SELECT {JOB_COLUMNS} FROM job ORDER BY created_at_ms DESC, id DESC LIMIT $recent;
                 SELECT {JOB_COLUMNS} FROM job WHERE status IN ['failed', 'canceled']
                    ORDER BY created_at_ms DESC, id DESC LIMIT $terminal;"
            ),
            json!({"recent": recent_limit.clamp(1, 2_000), "active": active_limit.clamp(1, 2_000),
                "terminal": terminal_limit.min(1_000)}),
        )?;
        let mut jobs = merge_job_snapshot(result)?;
        self.desktop_hydrate_job_titles(&mut jobs)?;
        Ok(jobs)
    }

    pub fn desktop_jobs_overview(
        &self,
        view: Option<&str>,
        track: Option<&str>,
    ) -> Result<JobsOverviewSnapshot, String> {
        let (view, preview) = overview_preview(view);
        let track = track
            .map(str::trim)
            .filter(|value| !matches!(*value, "" | "all"));
        let filter = match track {
            None => "",
            // Preserve the desktop overview's historical classification of stored track names.
            Some("unclassified") => "(track = NONE OR track = NULL OR track NOT IN 
                ['youtube_single', 'youtube_recurring', 'instagram', 'other_video', 'image_archive', 'localization'])",
            Some(value) if durable_job_track_label(Some(value)) != "unclassified" => "track = $track",
            Some(value) => return Err(format!("unsupported canonical job track: {value}")),
        };
        let mut query = format!("{OVERVIEW_COUNTS} GROUP BY status;");
        if track.is_some() {
            query.push_str(&format!(
                "{OVERVIEW_COUNTS} WHERE {filter} GROUP BY status;"
            ));
        }
        let track_clause = if filter.is_empty() {
            String::new()
        } else {
            format!(" AND {filter}")
        };
        for (status, limit) in preview {
            query.push_str(&format!(
                "SELECT {JOB_COLUMNS} FROM job WHERE status = '{status}'{track_clause}
                    ORDER BY created_at_ms DESC, id DESC LIMIT {limit};"
            ));
        }
        let mut result = self.query(&query, json!({"track": track}))?.into_iter();
        let counts = overview_counts(result.next(), false)?;
        let selected_counts = if track.is_some() {
            overview_counts(result.next(), true)?
        } else {
            counts.clone()
        };
        let previews = result.collect::<Vec<_>>();
        if previews.len() != preview.len() {
            return Err("SurrealDB did not return all Jobs overview queries".into());
        }
        let jobs = merge_job_rows(previews)?;
        Ok(JobsOverviewSnapshot {
            jobs,
            counts,
            selected_counts,
            generated_at_ms: now_ms(),
            preview_view: view.into(),
            selected_track: track.map(str::to_owned),
            running_preview_limit: RUNNING_PREVIEW_LIMIT,
            queued_preview_limit: QUEUED_PREVIEW_LIMIT,
            attention_preview_limit: ATTENTION_PREVIEW_LIMIT,
            history_preview_limit: HISTORY_PREVIEW_LIMIT,
        })
    }

    pub fn desktop_job_detail(&self, job_id: &str) -> Result<JobDetail, String> {
        let job_id = job_id.trim();
        if job_id.is_empty() {
            return Err("job not found: ".into());
        }
        let mut selected =
            self.desktop_job_rows("FROM type::record('job', $id);", json!({"id": job_id}))?;
        let selected = selected
            .pop()
            .ok_or_else(|| format!("job not found: {job_id}"))?;
        let mut jobs = self.desktop_jobs_for_detail(&selected)?;
        if jobs.is_empty() {
            let ids = [
                Some(selected.id.as_str()),
                selected.retry_of_job_id.as_deref(),
                selected.retry_replacement_job_id.as_deref(),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
            jobs = self.desktop_job_rows(
                "FROM $ids.map(|$id| type::record('job', $id));",
                json!({"ids": ids}),
            )?;
        }
        self.desktop_hydrate_job_titles(&mut jobs)?;
        if selected.job_type == "download_direct_url" {
            let archived = self.query(
                "SELECT attempt_no, batch_id, track, status, error, created_at_ms, started_at_ms,
                    finished_at_ms, logs_path FROM job_attempt WHERE job_id = $id
                    ORDER BY created_at_ms ASC, attempt_no ASC;",
                json!({"id": &selected.id}),
            )?;
            let archived: Vec<ArchivedAttempt> = decode_rows(archived, "job attempts")?;
            let mut history = archived
                .into_iter()
                .map(|attempt| attempt.into_job_row(&selected))
                .collect::<Vec<_>>();
            self.desktop_hydrate_job_titles(&mut history)?;
            jobs.extend(history);
        }

        let item_ids = jobs
            .iter()
            .filter_map(|job| job.item_id.as_deref())
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .collect::<HashSet<_>>();
        let item_contexts = if item_ids.is_empty() {
            HashMap::new()
        } else {
            let result = self.query(
                "SELECT vv_id AS item_id, title, source_uri, media_path
                    FROM $ids.map(|$id| type::record('library_item', $id));",
                json!({"ids": item_ids}),
            )?;
            let contexts: Vec<ItemContext> = decode_rows(result, "job library items")?;
            contexts
                .into_iter()
                .map(|item| (item.item_id, (item.title, item.source_uri, item.media_path)))
                .collect()
        };
        project_job_detail(selected, jobs, &item_contexts)
    }

    fn desktop_jobs_for_detail(&self, selected: &JobRow) -> Result<Vec<JobRow>, String> {
        let key = job_canonical_key(selected);
        if let Some(batch_id) = selected.batch_id.as_deref() {
            let mut jobs = self.desktop_job_rows(
                "FROM job WHERE batch_id = $batch ORDER BY created_at_ms ASC, id ASC;",
                json!({"batch": batch_id}),
            )?;
            jobs.retain(|job| job_canonical_key(job) == key);
            return Ok(jobs);
        }
        if key.starts_with("download_direct_url:") {
            return self.desktop_job_rows(
                "FROM job WHERE target_key = string::slice($key, 1) ORDER BY created_at_ms ASC, id ASC;",
                json!({"key": format!("~{key}")}),
            );
        }
        if let Some(item_id) = key.strip_prefix("item:") {
            let mut jobs = self.desktop_job_rows(
                "FROM job WHERE item_id != NONE AND item_id != NULL AND string::trim(item_id) = $item
                    ORDER BY created_at_ms ASC, id ASC;",
                json!({"item": item_id}),
            )?;
            jobs.retain(|job| job_canonical_key(job) == key);
            return Ok(jobs);
        }
        if key.starts_with("job:") {
            return Ok(vec![selected.clone()]);
        }

        // Old URL groups did not have a persisted target key. Keep the historical matcher,
        // but page through the index so an RPC never carries the whole job table.
        const PAGE_SIZE: usize = 500;
        let mut matched = Vec::new();
        let mut cursor: Option<(i64, String)> = None;
        loop {
            let page = match &cursor {
                None => self.desktop_job_rows(
                    "FROM job ORDER BY created_at_ms ASC, id ASC LIMIT $limit;",
                    json!({"limit": PAGE_SIZE}),
                )?,
                Some((created, id)) => self.desktop_job_rows(
                    "FROM job WHERE created_at_ms > $created OR (created_at_ms = $created AND vv_id > $id)
                        ORDER BY created_at_ms ASC, id ASC LIMIT $limit;",
                    json!({"created": created, "id": id, "limit": PAGE_SIZE}),
                )?,
            };
            let done = page.len() < PAGE_SIZE;
            cursor = page.last().map(|job| (job.created_at_ms, job.id.clone()));
            matched.extend(page.into_iter().filter(|job| job_canonical_key(job) == key));
            if done {
                return Ok(matched);
            }
        }
    }

    fn desktop_job_rows(&self, from: &str, params: Value) -> Result<Vec<JobRow>, String> {
        let result = self.query(&format!("SELECT {JOB_COLUMNS} {from}"), params)?;
        let rows: Vec<Value> = decode_rows(result, "job records")?;
        rows.into_iter().map(decode_job).collect()
    }

    pub(crate) fn desktop_hydrate_job_titles(&self, jobs: &mut [JobRow]) -> Result<(), String> {
        let identities = job_title_identities(jobs);
        let mut candidates: HashMap<(String, String), JobTitleCandidate> = HashMap::new();
        for chunk in identities.chunks(300) {
            let sources = chunk.iter().map(|(service, media_id, url)| {
                json!({"service": service, "media_id": format!("~{media_id}"), "url": format!("~{url}"), "url_raw": url})
            }).collect::<Vec<_>>();
            let result = self.query(TITLE_CANDIDATES, json!({"sources": sources}))?;
            let titles: Vec<TitleCandidate> = decode_rows(result, "job title candidates")?;
            candidates.extend(titles.into_iter().map(|title| {
                (
                    (title.service, title.media_id),
                    (
                        title.override_title,
                        title.remote_title,
                        title.library_title,
                    ),
                )
            }));
        }
        apply_job_target_titles(jobs, &candidates);
        Ok(())
    }
}

/// Pages job rows through the creation-time index, starting at `start` (`i64::MAX` for newest
/// first, `i64::MIN` for oldest first). `fetch(created, limit)` returns the rows from that
/// creation time onward in scan order. Each page restarts at the last creation time already
/// returned and the rows seen for that instant are dropped here, so ties are neither skipped
/// nor repeated; the limit always exceeds the rows held back, so every full page makes
/// progress. `visit` returns false to stop early.
pub(crate) fn scan_creation_pages(
    start: i64,
    page_size: usize,
    mut fetch: impl FnMut(i64, usize) -> Result<Vec<Value>, String>,
    mut visit: impl FnMut(Vec<Value>) -> Result<bool, String>,
) -> Result<(), String> {
    let mut created = start;
    let mut boundary = HashSet::<String>::new();
    loop {
        let limit = page_size.max(1).max(boundary.len() * 2);
        let rows = fetch(created, limit)?;
        let full = rows.len() >= limit;
        let mut fresh = Vec::with_capacity(rows.len());
        let mut tail: Option<(i64, Vec<String>)> = None;
        for row in rows {
            let at = row["created_at_ms"].as_i64().ok_or("Invalid SurrealDB job creation time")?;
            let id = row["id"].as_str().ok_or("Invalid SurrealDB job id")?.to_owned();
            let repeated = at == created && boundary.contains(&id);
            match &mut tail {
                Some((last, ids)) if *last == at => ids.push(id),
                _ => tail = Some((at, vec![id])),
            }
            if !repeated {
                fresh.push(row);
            }
        }
        if !fresh.is_empty() && !visit(fresh)? {
            return Ok(());
        }
        let Some((last, ids)) = tail.filter(|_| full) else {
            return Ok(());
        };
        if last != created {
            boundary.clear();
            created = last;
        }
        boundary.extend(ids);
    }
}

pub(crate) fn exact_id_binding(id: &str) -> (String, bool) {
    if uuid::Uuid::parse_str(id).is_ok_and(|uuid| uuid.to_string() == id) {
        (id.to_owned(), true)
    } else {
        (format!("~{id}"), false)
    }
}

pub(crate) fn group_scope_matches(
    job: &JobRow,
    subscription_id: Option<&str>,
    associated: Option<&HashSet<String>>,
) -> bool {
    let Some(id) = subscription_id else {
        return true;
    };
    associated.is_some_and(|ids| ids.contains(&job.id))
        || serde_json::from_str::<Value>(&job.params_json).is_ok_and(|params| {
            ["subscription_id", "source_subscription_id"]
                .iter()
                .any(|key| params[key].as_str() == Some(id))
        })
}

pub(crate) fn group_extra_filter_matches(
    job: &JobRow,
    raw_status: &str,
    retried_in_place: bool,
    filter: &str,
) -> bool {
    let failed = matches!(raw_status, "failed" | "canceled");
    let succeeded = raw_status == "succeeded";
    let direct = job.job_type == "download_direct_url";
    let retried = if direct {
        retried_in_place
    } else {
        job.retry_of_job_id.is_some() || job.retry_replacement_job_id.is_some()
    };
    match filter {
        "all" => true,
        "failed" => failed,
        "auth_blocked" => job.error.as_ref().is_some_and(|error| {
            let error = error.to_ascii_lowercase();
            [
                "youtube auth is blocked",
                "sign in to confirm",
                "not a bot",
                "youtube rejected",
                "saved youtube cookies",
            ]
            .iter()
            .any(|marker| error.contains(marker))
        }),
        "retried" => retried,
        "unretried" => failed && job.retry_replacement_job_id.is_none(),
        "succeeded_retry" => succeeded && retried,
        "missing_title" => direct && job.target_title.as_deref().unwrap_or_default().is_empty(),
        "no_output" => succeeded && job.item_id.is_none(),
        _ => false,
    }
}

fn decode_rows<T: serde::de::DeserializeOwned>(
    result: Vec<Value>,
    name: &str,
) -> Result<Vec<T>, String> {
    let mut result = result.into_iter();
    let rows = result
        .next()
        .ok_or_else(|| format!("SurrealDB did not return {name}"))?;
    serde_json::from_value(rows).map_err(|error| format!("Invalid SurrealDB {name}: {error}"))
}

fn job_status(status: &str) -> JobStatus {
    serde_json::from_value(Value::String(status.to_owned())).unwrap_or(JobStatus::Failed)
}

fn attempt_no(attempt: i64) -> u32 {
    attempt.max(1) as u32
}

pub(crate) fn decode_job(mut row: Value) -> Result<JobRow, String> {
    let fields = row.as_object_mut().ok_or("Invalid SurrealDB job record")?;
    let status = fields
        .get("status")
        .and_then(Value::as_str)
        .ok_or("Invalid SurrealDB job status")?;
    let status = json!(job_status(status));
    fields.insert("status".into(), status);
    let track = durable_job_track_label(fields.get("track").and_then(Value::as_str));
    fields.insert("track".into(), json!(track));
    let attempt = fields
        .get("attempt_no")
        .and_then(Value::as_i64)
        .unwrap_or(1);
    fields.insert("attempt_no".into(), json!(attempt_no(attempt)));
    serde_json::from_value(row).map_err(|error| format!("Invalid SurrealDB job record: {error}"))
}

fn merge_job_snapshot(result: Vec<Value>) -> Result<Vec<JobRow>, String> {
    if result.len() != 3 {
        return Err("SurrealDB did not return all Jobs snapshot queries".into());
    }
    merge_job_rows(result)
}

fn merge_job_rows(result: Vec<Value>) -> Result<Vec<JobRow>, String> {
    let mut seen = HashSet::new();
    let mut jobs = Vec::new();
    for rows in result {
        let rows = rows
            .as_array()
            .ok_or("SurrealDB did not return Jobs snapshot rows")?;
        for row in rows {
            let job = decode_job(row.clone())?;
            if seen.insert(job.id.clone()) {
                jobs.push(job);
            }
        }
    }
    jobs.sort_by(|left, right| right.created_at_ms.cmp(&left.created_at_ms));
    Ok(jobs)
}

fn overview_preview(view: Option<&str>) -> (&'static str, &'static [(&'static str, usize)]) {
    match view.map(str::trim) {
        Some("attention") => ("attention", &[("failed", ATTENTION_PREVIEW_LIMIT)]),
        Some("history") => (
            "history",
            &[
                ("succeeded", HISTORY_PREVIEW_LIMIT),
                ("failed", HISTORY_PREVIEW_LIMIT),
                ("canceled", HISTORY_PREVIEW_LIMIT),
            ],
        ),
        _ => (
            "now",
            &[
                ("running", RUNNING_PREVIEW_LIMIT),
                ("queued", QUEUED_PREVIEW_LIMIT),
            ],
        ),
    }
}

fn overview_counts(
    rows: Option<Value>,
    include_unknown: bool,
) -> Result<JobsOverviewCounts, String> {
    let rows = rows.ok_or("SurrealDB did not return Jobs overview counts")?;
    let rows: Vec<StatusCount> = serde_json::from_value(rows)
        .map_err(|error| format!("Invalid SurrealDB Jobs overview counts: {error}"))?;
    let mut counts = JobsOverviewCounts::default();
    for row in rows {
        match row.status.as_deref() {
            Some("queued") => counts.queued = row.total,
            Some("running") => counts.running = row.total,
            Some("succeeded") => counts.succeeded = row.total,
            Some("failed") => counts.failed = row.total,
            Some("canceled") => counts.canceled = row.total,
            _ if !include_unknown => continue,
            _ => {}
        }
        counts.total += row.total;
    }
    Ok(counts)
}

type JobItemContext = (String, String, String);

fn project_job_detail(
    selected: JobRow,
    rows: Vec<JobRow>,
    item_contexts: &HashMap<String, JobItemContext>,
) -> Result<JobDetail, String> {
    let attempts = build_job_attempt_rows(rows, |item_id| {
        Ok::<_, String>(item_id.and_then(|id| item_contexts.get(id.trim())).cloned())
    })?;
    let current_attempt_job_id = attempts
        .iter()
        .find(|row| row.is_current_attempt)
        .map(|row| row.job.id.clone())
        .unwrap_or_else(|| selected.id.clone());
    Ok(JobDetail {
        selected_job_id: selected.id,
        batch_id: selected.batch_id,
        current_attempt_job_id,
        attempts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(id: &str, status: &str, created_at_ms: i64) -> Value {
        json!({"id":id,"job_type":"download_direct_url","status":status,"created_at_ms":created_at_ms,
            "progress":0.0,"logs_path":"attempt.jsonl","params_json":"{}"})
    }

    #[test]
    fn legacy_jobs_keep_public_track_status_and_attempt_defaults() {
        let mut row = job("legacy", "old_unknown_status", 1);
        row["track"] = json!("unknown_track");
        let row = decode_job(row).unwrap();
        assert_eq!(row.id, "legacy");
        assert_eq!(row.status, JobStatus::Failed);
        assert_eq!(row.track, "unclassified");
        assert_eq!(row.attempt_no, 1);
    }

    #[test]
    fn snapshot_keeps_older_active_and_terminal_rows_without_duplicates() {
        let active = job("active", "running", 2);
        let terminal = job("failure", "failed", 1);
        let recent = job("recent", "succeeded", 3);
        let jobs = merge_job_snapshot(vec![
            json!([active]),
            json!([recent, active]),
            json!([terminal]),
        ])
        .unwrap();
        assert_eq!(
            jobs.iter().map(|job| job.id.as_str()).collect::<Vec<_>>(),
            ["recent", "active", "failure"]
        );
    }

    #[test]
    fn overview_counts_distinguish_canonical_statuses_from_selected_total() {
        let rows = json!([{"status":"queued","total":201},{"status":"failed","total":5},
            {"status":"older_unknown_status","total":2}]);
        let global = overview_counts(Some(rows.clone()), false).unwrap();
        let selected = overview_counts(Some(rows), true).unwrap();
        assert_eq!((global.queued, global.failed, global.total), (201, 5, 206));
        assert_eq!(
            (selected.queued, selected.failed, selected.total),
            (201, 5, 208)
        );
        assert_eq!(
            overview_preview(None).1,
            &[("running", 100), ("queued", 200)]
        );
    }

    #[test]
    fn group_page_ranks_representatives_and_preserves_whole_set_totals() {
        let mut refresh = job("refresh", "running", 1);
        refresh["job_type"] = json!("youtube_subscription_refresh_v1");
        refresh["params_json"] = json!(r#"{"subscription_id":" one "}"#);
        refresh["batch_id"] = json!("refresh_batch");
        refresh["started_at_ms"] = json!(2);
        let mut failed = job("failed", "failed", 3);
        failed["params_json"] = json!(r#"{"subscription_id":"one"}"#);
        failed["batch_id"] = json!("download_batch");
        failed["finished_at_ms"] = json!(7);
        let mut single = job("single", "queued", 4);
        single["track"] = json!("youtube_single");
        single["item_id"] = json!("owned_item");
        let mut groups = BlankJobGroups::default();
        for (row, status, progress) in [
            (refresh, "running", 2.0),
            (failed, "failed", 0.5),
            (single, "queued", -1.0),
        ] {
            groups.push(decode_job(row).unwrap(), status, progress);
        }
        let page = serde_json::to_value(groups.finish(1, 0)).unwrap();
        assert_eq!(page["total"], 2);
        assert_eq!(page["job_total"], 3);
        assert_eq!(page["failed_total"], 1);
        let group = &page["groups"][0];
        assert_eq!(group["key"], "one");
        assert_eq!(group["representative"]["id"], "refresh");
        assert_eq!(group["checking"], 1);
        assert_eq!(group["total"], 1);
        assert_eq!(group["progress"], 0.75);
        assert_eq!(group["batch_count"], 2);
        assert_eq!(group["batch_ids"], json!([]));
        assert_eq!(group["started_at_ms"], 2);
        assert_eq!(group["finished_at_ms"], 7);
    }

    #[test]
    fn group_scope_retains_associated_legacy_jobs_and_uses_raw_status() {
        let mut row = job("legacy", "unknown", 1);
        row["params_json"] = json!("malformed");
        let mut row = decode_job(row).unwrap();
        assert_eq!(row.status, JobStatus::Failed);
        assert!(!group_extra_filter_matches(&row, "unknown", true, "failed"));
        assert!(group_extra_filter_matches(&row, "unknown", true, "retried"));
        assert!(group_scope_matches(
            &row,
            Some("test"),
            Some(&HashSet::from(["legacy".into()]))
        ));
        assert!(!group_scope_matches(&row, Some("test"), None));
        row.params_json = r#"{"source_subscription_id":"test"}"#.into();
        assert!(group_scope_matches(&row, Some("test"), None));
    }

    #[test]
    fn archived_attempt_preserves_history_and_current_retry_actionability() {
        let mut row = job("retried", "failed", 3);
        row["attempt_no"] = json!(2);
        row["batch_id"] = json!("new_batch");
        let current = decode_job(row).unwrap();
        let archived: ArchivedAttempt = serde_json::from_value(json!({
            "attempt_no": 1, "batch_id": "old_batch", "status": "failed", "error": "old error",
            "created_at_ms": 1, "finished_at_ms": 2, "logs_path": "old.jsonl"
        }))
        .unwrap();
        let rows = vec![current.clone(), archived.into_job_row(&current)];
        let detail = project_job_detail(current, rows, &HashMap::new()).unwrap();
        assert_eq!(detail.selected_job_id, "retried");
        assert_eq!(detail.batch_id.as_deref(), Some("new_batch"));
        assert_eq!(detail.current_attempt_job_id, "retried");
        let [old, live] = detail.attempts.as_slice() else {
            panic!("expected both attempts")
        };
        assert_eq!(old.job.attempt_no, 1);
        assert_eq!(old.job.error.as_deref(), Some("old error"));
        assert_eq!(old.bundle_membership.as_deref(), Some("old_batch"));
        assert_eq!(old.status_label, "Historical failure");
        assert!(!old.is_current_attempt && !old.can_retry && !old.can_delete);
        assert_eq!(live.job.attempt_no, 2);
        assert_eq!(live.status_label, "Retry failed");
        assert!(live.is_current_attempt && live.can_retry && live.can_delete);
    }
}
