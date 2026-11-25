//! WP-0353 command parity (jobs_read): SurrealDB store operations for the desktop commands in
//! `product/desktop/src-tauri/src/surreal_desktop_commands_jobs_read.rs`.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::jobs::{
    build_batch_health, build_job_attempt_rows, configured_global_job_limit,
    configured_job_track_limit, csv_escape, durable_job_track_label, job_group_key,
    JobAttemptInspectionRow, JobBatchDetail, JobExportPayload, JobRow, JobRuntimeSettings,
    JobSearchPage, JobStatus, JobTrack, JobTrackRuntimeSettings, SubscriptionIndexReceipt,
    DEFAULT_TERMINAL_JOB_RETENTION_DAYS, MAX_TERMINAL_JOB_RETENTION_DAYS,
    META_KEY_JOBS_MAX_CONCURRENCY, META_KEY_TERMINAL_JOB_RETENTION_DAYS,
};
use crate::paths::AppPaths;
use crate::surreal_desktop_jobs::{
    decode_job, exact_id_binding, group_extra_filter_matches, group_scope_matches,
    scan_creation_pages,
    search::{job_text_matches, JobTextSearch},
    JOB_COLUMNS,
};
use crate::surreal_trial::SurrealTrial;
use crate::EngineError;

const SCAN_PAGE: usize = 512;
const ID_CHUNK: usize = 400;
/// A batch is read through its index in one request; SQLite had no response ceiling here.
const BATCH_RESPONSE_BYTES: u64 = 256 * 1024 * 1024;
const SEARCH_STATUSES: [&str; 9] = [
    "all", "active", "terminal", "queued", "running", "succeeded", "failed", "canceled",
    "failed_or_canceled",
];
const EXTRA_FILTERS: [&str; 8] = [
    "all", "failed", "auth_blocked", "retried", "unretried", "succeeded_retry", "missing_title",
    "no_output",
];
const SUBSCRIPTION_JOB_TYPES: &str = "['download_direct_url', 'youtube_subscription_refresh_v1']";
const REFRESH_JOB_TYPES: [&str; 3] = [
    "youtube_subscription_refresh_v1", "instagram_subscription_refresh_v1",
    "tiktok_subscription_refresh_v1",
];
const UNCLASSIFIED_GROUP: &str = "__unclassified_jobs__";
const SINGLE_GROUP_PREFIX: &str = "__single_videos_no_subscription__:";
/// Matches params whose first nesting level carries `subscription_id` as a plain, non-empty
/// string: no `{` or `[` precedes the key, so it cannot belong to a nested value.
const PLAIN_SUBSCRIPTION_PATTERN: &str = r#"^\{[^{\[]*"subscription_id":"[A-Za-z0-9_-]+""#;
const NEEDLE_CONDITION: &str =
    "type::is_string(params_json) AND string::contains(params_json, string::slice($needle, 1))";
const ID_RECORDS: &str = "$parity_ids.map(|$row| type::record($parity_table, \
    IF $row.uuid_reference { $row.bound } ELSE { string::slice($row.bound, 1) }))";

/// Server-side candidate selection for a newest-first job scan. Every condition is a superset of
/// the exact rule applied afterwards in Rust, so it only bounds how many rows are transferred.
struct JobScan {
    conditions: Vec<String>,
    params: Map<String, Value>,
    page_size: usize,
}

impl JobScan {
    fn new(page_size: usize) -> Self {
        Self { conditions: Vec::new(), params: Map::new(), page_size }
    }

    fn filter(&self) -> String {
        self.conditions.iter().map(|condition| format!(" AND ({condition})")).collect()
    }
}

/// The job search rules of the retired SQLite query `jobs_search.sql` (removed in WP-0354), evaluated on decoded rows.
struct JobMatch<'a> {
    query: String,
    track: &'a str,
    subscription_id: Option<&'a str>,
    associated: Option<HashSet<String>>,
    extra_filter: &'a str,
    group_key: Option<&'a str>,
}

struct JobWindow {
    offset: usize,
    limit: usize,
    total: usize,
    jobs: Vec<JobRow>,
    stop_when_full: bool,
}

impl JobWindow {
    /// Returns false once nothing further can change the result.
    fn push(&mut self, job: JobRow) -> bool {
        if self.total >= self.offset && self.jobs.len() < self.limit {
            self.jobs.push(job);
        }
        self.total += 1;
        !(self.stop_when_full && self.jobs.len() >= self.limit)
    }
}

#[derive(Deserialize)]
struct BatchAttempt {
    job_id: String,
    attempt_no: Option<i64>,
    batch_id: Option<String>,
    track: Option<String>,
    status: String,
    error: Option<String>,
    created_at_ms: i64,
    started_at_ms: Option<i64>,
    finished_at_ms: Option<i64>,
    logs_path: Option<String>,
}

impl BatchAttempt {
    /// Same projection as SQLite's `job_attempt JOIN job`: the attempt's own outcome on the
    /// job's durable identity, without retry lineage.
    fn into_job_row(self, current: &JobRow) -> JobRow {
        JobRow {
            attempt_no: self.attempt_no.unwrap_or(1).max(1) as u32,
            batch_id: self.batch_id,
            track: durable_job_track_label(self.track.as_deref()),
            status: job_status(&self.status),
            error: self.error,
            created_at_ms: self.created_at_ms,
            started_at_ms: self.started_at_ms,
            finished_at_ms: self.finished_at_ms,
            logs_path: self.logs_path.unwrap_or_default(),
            progress: 0.0,
            retry_of_job_id: None,
            retry_replacement_job_id: None,
            auto_retry_not_before_ms: None,
            wait_reason: None,
            ..current.clone()
        }
    }
}

#[derive(Deserialize)]
struct ItemContext {
    item_id: String,
    title: Option<String>,
    source_uri: Option<String>,
    media_path: Option<String>,
}

#[derive(Deserialize)]
struct IndexedJob {
    attempt_no: i64,
    started_at_ms: Option<i64>,
    job_type: Option<String>,
}

impl SurrealTrial {
    /// `jobs_search_page`: filtered, newest-first job page with the whole-set total.
    #[allow(clippy::too_many_arguments)]
    pub fn desktop_jobs_search_page(
        &self,
        query: &str,
        limit: usize,
        offset: usize,
        track: Option<&str>,
        subscription_id: Option<&str>,
        status: Option<&str>,
        group_key: Option<&str>,
        extra_filter: Option<&str>,
    ) -> Result<JobSearchPage, String> {
        self.parity_search_jobs(
            query, limit, offset, track, subscription_id, status, group_key, extra_filter, true,
        )
    }

    /// `jobs_search`: the first page only, so the scan stops as soon as it is filled.
    pub fn desktop_jobs_search(
        &self,
        query: &str,
        limit: usize,
        track: Option<&str>,
    ) -> Result<Vec<JobRow>, String> {
        Ok(self.parity_search_jobs(query, limit, 0, track, None, None, None, None, false)?.jobs)
    }

    #[allow(clippy::too_many_arguments)]
    fn parity_search_jobs(
        &self,
        query: &str,
        limit: usize,
        offset: usize,
        track: Option<&str>,
        subscription_id: Option<&str>,
        status: Option<&str>,
        group_key: Option<&str>,
        extra_filter: Option<&str>,
        need_total: bool,
    ) -> Result<JobSearchPage, String> {
        let requested_track = track.map(str::trim).filter(|value| !value.is_empty()).unwrap_or("all");
        let track = match requested_track {
            "all" | "unclassified" => requested_track.to_owned(),
            value => {
                let label = durable_job_track_label(Some(value));
                if label == "unclassified" {
                    return Err(engine_message(format!("unsupported canonical job track: {value}")));
                }
                label
            }
        };
        let status = status.map(str::trim).filter(|value| !value.is_empty()).unwrap_or("all");
        if !SEARCH_STATUSES.contains(&status) {
            return Err(engine_message(format!("unsupported job search status: {status}")));
        }
        let subscription_id = subscription_id.map(str::trim).filter(|value| !value.is_empty());
        let limit = limit.clamp(1, 500);
        let extra_filter = extra_filter.unwrap_or("all");
        let mut window = JobWindow {
            offset, limit, total: 0, jobs: Vec::new(), stop_when_full: !need_total,
        };
        if !EXTRA_FILTERS.contains(&extra_filter) {
            return Ok(search_page(window));
        }

        let mut scan = JobScan::new(SCAN_PAGE);
        match track.as_str() {
            "all" | "unclassified" => {}
            "instagram_single" => {
                scan.conditions.push("track IN ['instagram_single', 'instagram']".into());
            }
            _ => {
                scan.conditions.push("track = string::slice($track, 1)".into());
                scan.params.insert("track".into(), json!(format!("~{track}")));
            }
        }
        match status {
            "all" => {}
            "active" => scan.conditions.push("status IN ['active', 'queued', 'running']".into()),
            "terminal" => scan.conditions.push(
                "status IN ['terminal', 'succeeded', 'failed', 'canceled']".into(),
            ),
            "failed_or_canceled" => scan.conditions.push(
                "status IN ['failed_or_canceled', 'failed', 'canceled']".into(),
            ),
            _ => {
                scan.conditions.push("status = string::slice($status, 1)".into());
                scan.params.insert("status".into(), json!(format!("~{status}")));
            }
        }
        match extra_filter {
            "failed" | "unretried" => scan.conditions.push("status IN ['failed', 'canceled']".into()),
            "succeeded_retry" | "no_output" => scan.conditions.push("status = 'succeeded'".into()),
            "missing_title" => scan.conditions.push("type = 'download_direct_url'".into()),
            _ => {}
        }
        if let Some(key) = group_key {
            push_group_condition(&mut scan, key);
        }

        let matcher = JobMatch {
            query: query.trim().to_lowercase(),
            track: &track,
            subscription_id,
            associated: subscription_id
                .map(|id| self.desktop_subscription_job_ids(id))
                .transpose()?,
            extra_filter,
            group_key,
        };
        if matcher.query.is_empty() && subscription_id.is_none() && group_key.is_none()
            && extra_filter == "all" && track != "unclassified"
        {
            let mut page = self.parity_exact_page(&scan, limit, offset, need_total)?;
            self.desktop_hydrate_job_titles(&mut page.jobs)?;
            return Ok(page);
        }

        // Jobs tied to the subscription only through source associations carry no reference in
        // their params, so they are read by id; the index scan then covers the params references.
        let mut associated_only = VecDeque::new();
        let mut text_search = JobTextSearch::new(&matcher.query);
        if let (Some(id), Some(associated)) = (subscription_id, matcher.associated.as_ref()) {
            if plain_token(id) {
                let mut ids = associated.iter().map(String::as_str).collect::<Vec<_>>();
                ids.sort_unstable();
                let mut conditions = scan.conditions.clone();
                conditions.push(format!("!({NEEDLE_CONDITION})"));
                let mut params = scan.params.clone();
                params.insert("needle".into(), json!(format!("~{id}")));
                let mut rows = Vec::new();
                for chunk in ids.chunks(ID_CHUNK) {
                    let candidates = self.parity_records_by_ids(
                        "job", JOB_COLUMNS, chunk.iter().copied(), &conditions, &params,
                    )?;
                    rows.extend(self.parity_matching_jobs(&matcher, &mut text_search, candidates)?);
                }
                rows.sort_by(|left, right| job_order(right).cmp(&job_order(left)));
                associated_only = rows.into();
                scan.conditions.push(NEEDLE_CONDITION.into());
                scan.params.insert("needle".into(), json!(format!("~{id}")));
            }
        }

        self.parity_scan_jobs(&scan, |rows| {
            for job in self.parity_matching_jobs(&matcher, &mut text_search, rows)? {
                while associated_only.front().is_some_and(|other| job_order(other) > job_order(&job)) {
                    let Some(other) = associated_only.pop_front() else { break };
                    if !window.push(other) {
                        return Ok(false);
                    }
                }
                if !window.push(job) {
                    return Ok(false);
                }
            }
            Ok(true)
        })?;
        for job in associated_only {
            if !window.push(job) {
                break;
            }
        }
        self.desktop_hydrate_job_titles(&mut window.jobs)?;
        Ok(search_page(window))
    }

    /// Page and count computed entirely by the store; valid only when no rule needs Rust.
    fn parity_exact_page(
        &self,
        scan: &JobScan,
        limit: usize,
        offset: usize,
        need_total: bool,
    ) -> Result<JobSearchPage, String> {
        let filter = scan.filter();
        let mut sql = format!(
            "SELECT {JOB_COLUMNS} FROM job WHERE created_at_ms <= $parity_created{filter}
                ORDER BY created_at_ms DESC, id DESC LIMIT $parity_limit START $parity_offset;"
        );
        if need_total {
            sql.push_str(&format!(
                "SELECT count() AS total FROM job WHERE created_at_ms <= $parity_created{filter} GROUP ALL;"
            ));
        }
        let mut params = scan.params.clone();
        params.insert("parity_created".into(), json!(i64::MAX));
        params.insert("parity_limit".into(), json!(limit));
        params.insert("parity_offset".into(), json!(offset.min(i64::MAX as usize)));
        let mut result = self.query(&sql, Value::Object(params))?.into_iter();
        let rows: Vec<Value> = decode_statement(result.next(), "job search page")?;
        let jobs = rows.into_iter().map(decode_job).collect::<Result<Vec<_>, _>>()?;
        let filtered_total = if need_total {
            let totals: Vec<Value> = decode_statement(result.next(), "job search total")?;
            totals.first().and_then(|row| row["total"].as_u64()).unwrap_or(0) as usize
        } else {
            jobs.len()
        };
        Ok(JobSearchPage { jobs, filtered_total, limit, offset })
    }

    /// Visits job rows newest first in bounded pages through the creation-time index.
    fn parity_scan_jobs(
        &self,
        scan: &JobScan,
        visit: impl FnMut(Vec<Value>) -> Result<bool, String>,
    ) -> Result<(), String> {
        let sql = format!(
            "SELECT {JOB_COLUMNS} FROM job WHERE created_at_ms <= $parity_created{}
                ORDER BY created_at_ms DESC, id DESC LIMIT $parity_limit;",
            scan.filter(),
        );
        scan_creation_pages(i64::MAX, scan.page_size, |created, limit| {
            let mut params = scan.params.clone();
            params.insert("parity_created".into(), json!(created));
            params.insert("parity_limit".into(), json!(limit));
            decode_statement(
                self.query(&sql, Value::Object(params))?.into_iter().next(),
                "job search candidates",
            )
        }, visit)
    }

    /// Applies the exact search rules to candidate rows, preserving their order.
    fn parity_matching_jobs(
        &self,
        filter: &JobMatch<'_>,
        text_search: &mut JobTextSearch,
        rows: Vec<Value>,
    ) -> Result<Vec<JobRow>, String> {
        let mut kept = Vec::<(JobRow, String)>::new();
        let mut direct = Vec::<bool>::new();
        for row in rows {
            let raw_status = row["status"].as_str().ok_or("Invalid SurrealDB job status")?.to_owned();
            let retried_in_place = row["attempt_no"].as_i64().is_some_and(|attempt| attempt > 1);
            let job = decode_job(row)?;
            if (filter.track == "unclassified" && job.track != "unclassified")
                || !group_scope_matches(&job, filter.subscription_id, filter.associated.as_ref())
                || !group_extra_filter_matches(&job, &raw_status, retried_in_place, filter.extra_filter)
                || filter.group_key.is_some_and(|key| {
                    job_group_key(
                        &job.job_type, &job.params_json, Some(&job.track), job.item_id.as_deref(), &job.id,
                    ) != key
                })
            {
                continue;
            }
            direct.push(filter.query.is_empty() || job_text_matches(&job, &raw_status, &filter.query));
            kept.push((job, raw_status));
        }
        let matched = if direct.iter().all(|matched| *matched) {
            HashSet::new()
        } else {
            let candidates = kept.iter().zip(&direct)
                .filter(|(_, direct)| !**direct)
                .map(|((job, _), _)| job)
                .collect::<Vec<_>>();
            self.desktop_match_job_context(text_search, &candidates)?
        };
        Ok(kept.into_iter().zip(direct)
            .filter(|((job, _), direct)| *direct || matched.contains(&job.id))
            .map(|((job, _), _)| job)
            .collect())
    }

    /// Reads records by their exact stored ids; ids without a record are skipped.
    fn parity_records_by_ids<'a>(
        &self,
        table: &str,
        columns: &str,
        ids: impl Iterator<Item = &'a str>,
        conditions: &[String],
        params: &Map<String, Value>,
    ) -> Result<Vec<Value>, String> {
        let bound = ids.map(|id| {
            let (bound, uuid_reference) = exact_id_binding(id);
            json!({"bound": bound, "uuid_reference": uuid_reference})
        }).collect::<Vec<_>>();
        if bound.is_empty() {
            return Ok(Vec::new());
        }
        let filter = if conditions.is_empty() {
            String::new()
        } else {
            format!(" WHERE ({})", conditions.join(") AND ("))
        };
        let mut params = params.clone();
        params.insert("parity_ids".into(), json!(bound));
        params.insert("parity_table".into(), json!(table));
        decode_statement(
            self.query(&format!("SELECT {columns} FROM {ID_RECORDS}{filter};"), Value::Object(params))?
                .into_iter().next(),
            "records by id",
        )
    }

    /// `jobs_list_for_item`: one item's jobs, newest first.
    pub fn desktop_jobs_for_item(
        &self,
        item_id: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<JobRow>, String> {
        let item_id = item_id.trim();
        if item_id.is_empty() {
            return Err(engine_message("item_id is empty".into()));
        }
        let (bound, uuid_reference) = exact_id_binding(item_id);
        let result = self.query(
            &format!(
                "LET $item = IF $uuid_reference {{ $bound }} ELSE {{ string::slice($bound, 1) }};
                 SELECT {JOB_COLUMNS} FROM job WHERE item_id = $item
                    ORDER BY created_at_ms DESC, id DESC LIMIT $limit START $offset;"
            ),
            json!({"bound": bound, "uuid_reference": uuid_reference,
                "limit": limit.min(i64::MAX as usize), "offset": offset.min(i64::MAX as usize)}),
        )?;
        let rows: Vec<Value> = decode_statement(result.into_iter().nth(1), "item jobs")?;
        let mut jobs = rows.into_iter().map(decode_job).collect::<Result<Vec<_>, _>>()?;
        self.desktop_hydrate_job_titles(&mut jobs)?;
        Ok(jobs)
    }

    /// `jobs_batch_detail`: every attempt that ran under one batch, with its health summary.
    pub fn desktop_job_batch_detail(&self, batch_id_or_prefix: &str) -> Result<JobBatchDetail, String> {
        let batch_id = self.parity_resolve_batch_id(batch_id_or_prefix.trim())?;
        let (bound, uuid_reference) = exact_id_binding(&batch_id);
        let result = self.query_with_response_limit(
            &format!(
                "LET $batch = IF $uuid_reference {{ $bound }} ELSE {{ string::slice($bound, 1) }};
                 SELECT {JOB_COLUMNS} FROM job WHERE batch_id = $batch ORDER BY created_at_ms ASC, id ASC;
                 SELECT job_id, attempt_no, batch_id, track, status, error, created_at_ms,
                    started_at_ms, finished_at_ms, logs_path
                    FROM job_attempt WHERE batch_id = $batch ORDER BY created_at_ms ASC, attempt_no ASC;"
            ),
            json!({"bound": bound, "uuid_reference": uuid_reference}),
            BATCH_RESPONSE_BYTES,
        )?;
        let mut result = result.into_iter().skip(1);
        let current: Vec<Value> = decode_statement(result.next(), "batch jobs")?;
        let attempts: Vec<BatchAttempt> = decode_statement(result.next(), "batch job attempts")?;
        let mut rows = current.into_iter().map(decode_job).collect::<Result<Vec<_>, _>>()?;
        // History rows take their durable fields from the stored job, before display titles.
        let mut stored = rows.iter().map(|job| (job.id.clone(), job.clone())).collect::<HashMap<_, _>>();
        self.desktop_hydrate_job_titles(&mut rows)?;

        // A reopened download keeps this batch only in its attempt history; show its current
        // row once as well, exactly as the SQLite batch detail does.
        let mut moved_ids = attempts.iter()
            .map(|attempt| attempt.job_id.as_str())
            .filter(|id| !stored.contains_key(*id))
            .collect::<Vec<_>>();
        moved_ids.sort_unstable();
        moved_ids.dedup();
        let mut moved = Vec::new();
        for chunk in moved_ids.chunks(ID_CHUNK) {
            let records = self.parity_records_by_ids(
                "job", JOB_COLUMNS, chunk.iter().copied(), &[], &Map::new(),
            )?;
            for record in records {
                moved.push(decode_job(record)?);
            }
        }
        stored.extend(moved.iter().map(|job| (job.id.clone(), job.clone())));
        self.desktop_hydrate_job_titles(&mut moved)?;
        rows.extend(moved);

        let mut history = attempts.into_iter()
            .filter_map(|attempt| {
                let current = stored.get(&attempt.job_id)?;
                Some(attempt.into_job_row(current))
            })
            .collect::<Vec<_>>();
        self.desktop_hydrate_job_titles(&mut history)?;
        rows.extend(history);

        let mut item_ids = rows.iter()
            .filter_map(|job| job.item_id.as_deref())
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .collect::<Vec<_>>();
        item_ids.sort_unstable();
        item_ids.dedup();
        let mut contexts = HashMap::new();
        for chunk in item_ids.chunks(ID_CHUNK) {
            let records = self.parity_records_by_ids(
                "library_item", "vv_id AS item_id, title, source_uri, media_path",
                chunk.iter().copied(), &[], &Map::new(),
            )?;
            for record in records {
                let item: ItemContext = serde_json::from_value(record)
                    .map_err(|error| format!("Invalid SurrealDB job library item: {error}"))?;
                contexts.insert(item.item_id, (
                    item.title.unwrap_or_default(),
                    item.source_uri.unwrap_or_default(),
                    item.media_path.unwrap_or_default(),
                ));
            }
        }
        let attempts = build_job_attempt_rows(rows, |item_id| {
            Ok::<_, String>(item_id.and_then(|id| contexts.get(id.trim())).cloned())
        })?;
        let health = build_batch_health(&batch_id, &attempts);
        Ok(JobBatchDetail { health, attempts })
    }

    /// An exact batch id wins; otherwise the text is a unique SQLite `LIKE` prefix. Batches that
    /// survive only in attempt history are valid too.
    fn parity_resolve_batch_id(&self, requested: &str) -> Result<String, String> {
        let (bound, uuid_reference) = exact_id_binding(requested);
        let exact = self.query(
            "LET $batch = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
             SELECT VALUE batch_id FROM job WHERE batch_id = $batch LIMIT 1;
             SELECT VALUE batch_id FROM job_attempt WHERE batch_id = $batch LIMIT 1;",
            json!({"bound": bound, "uuid_reference": uuid_reference}),
        )?;
        for statement in exact.into_iter().skip(1) {
            let ids: Vec<String> = decode_statement(Some(statement), "batch id")?;
            if let Some(id) = ids.into_iter().next() {
                return Ok(id);
            }
        }
        let known = self.query(
            "SELECT VALUE batch_id FROM job WHERE batch_id != NONE AND batch_id != NULL GROUP BY batch_id;
             SELECT VALUE batch_id FROM job_attempt WHERE batch_id != NONE AND batch_id != NULL
                GROUP BY batch_id;",
            json!({}),
        )?;
        let pattern = format!("{requested}%").chars().collect::<Vec<_>>();
        let mut matches = BTreeSet::new();
        for statement in known {
            let ids: Vec<String> = decode_statement(Some(statement), "batch ids")?;
            matches.extend(ids.into_iter().filter(|id| {
                !id.trim().is_empty() && sqlite_like(&pattern, &id.chars().collect::<Vec<_>>())
            }));
        }
        let mut matches = matches.into_iter();
        match (matches.next(), matches.next()) {
            (Some(id), None) => Ok(id),
            (None, _) => Err(engine_message(format!("no batch found for {requested}"))),
            _ => Err(engine_message(format!(
                "batch prefix {requested} matches multiple batches; enter a longer batch id"
            ))),
        }
    }

    /// `jobs_export_unresolved_batch`: current attempts of a batch that produced no output.
    pub fn desktop_export_unresolved_jobs_for_batch(
        &self,
        batch_id_or_prefix: &str,
        format: &str,
    ) -> Result<JobExportPayload, String> {
        let detail = self.desktop_job_batch_detail(batch_id_or_prefix)?;
        let rows = detail.attempts.iter()
            .filter(|row| {
                row.is_current_attempt && !row.has_output && !matches!(row.job.status, JobStatus::Succeeded)
            })
            .collect::<Vec<&JobAttemptInspectionRow>>();
        let normalized = format.trim().to_ascii_lowercase();
        let content = match normalized.as_str() {
            "json" => serde_json::to_string_pretty(&rows)
                .map_err(|error| EngineError::from(error).to_string())?,
            "urls" | "txt" | "plain" => rows.iter()
                .filter_map(|row| row.source_url.as_deref())
                .collect::<Vec<_>>()
                .join("\n"),
            "csv" | "" => {
                let mut out = String::from("job_id,batch_id,status,title,url,video_id,error\n");
                for row in &rows {
                    out.push_str(&format!(
                        "{},{},{},{},{},{},{}\n",
                        csv_escape(&row.job.id),
                        csv_escape(row.job.batch_id.as_deref().unwrap_or("")),
                        csv_escape(&status_text(&row.job.status)),
                        csv_escape(row.source_title.as_deref().unwrap_or("")),
                        csv_escape(row.source_url.as_deref().unwrap_or("")),
                        csv_escape(row.video_id.as_deref().unwrap_or("")),
                        csv_escape(row.job.error.as_deref().unwrap_or("")),
                    ));
                }
                out
            }
            _ => return Err(engine_message("export format must be csv, json, or urls".into())),
        };
        Ok(JobExportPayload {
            format: if normalized.is_empty() { "csv".into() } else { normalized },
            item_count: rows.len(),
            content,
        })
    }

    /// `jobs_subscription_index_status` for one refresh job: the on-disk index receipt, when it
    /// still belongs to the stored job's current attempt.
    pub fn desktop_subscription_index_status(
        &self,
        paths: &AppPaths,
        job_id: &str,
    ) -> Result<Option<SubscriptionIndexReceipt>, String> {
        if job_id.is_empty()
            || !job_id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err(engine_message("invalid subscription index job ID".into()));
        }
        let path = paths.job_artifacts_dir(job_id).join("subscription_index.json");
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(EngineError::from(error).to_string()),
        };
        let receipt: SubscriptionIndexReceipt = serde_json::from_slice(&bytes)
            .map_err(|error| EngineError::from(error).to_string())?;
        let stored = self.query(
            "SELECT attempt_no ?? 1 AS attempt_no, started_at_ms, type AS job_type
                FROM ONLY type::record('job', $id);",
            json!({"id": job_id}),
        )?;
        let stored = stored.into_iter().next().filter(|row| !row.is_null())
            .map(serde_json::from_value::<IndexedJob>)
            .transpose()
            .map_err(|error| format!("Invalid SurrealDB subscription index job: {error}"))?;
        let current = stored
            .filter(|job| job.job_type.as_deref().is_some_and(|kind| REFRESH_JOB_TYPES.contains(&kind)))
            .map(|job| (job.attempt_no, job.started_at_ms));
        Ok((current == Some((receipt.attempt_no, receipt.started_at_ms)) && receipt.job_id == job_id)
            .then_some(receipt))
    }

    /// `jobs_subscription_index_status` without a job: the newest refresh job of a subscription.
    pub fn desktop_latest_subscription_index_status(
        &self,
        paths: &AppPaths,
        subscription_id: &str,
    ) -> Result<Option<SubscriptionIndexReceipt>, String> {
        let mut scan = JobScan::new(16);
        scan.conditions.push(format!("type IN ['{}']", REFRESH_JOB_TYPES.join("', '")));
        if plain_token(subscription_id) {
            scan.conditions.push(NEEDLE_CONDITION.into());
            scan.params.insert("needle".into(), json!(format!("~{subscription_id}")));
        }
        let mut job_id = None;
        self.parity_scan_jobs(&scan, |rows| {
            job_id = rows.iter().find(|row| {
                row["params_json"].as_str()
                    .and_then(|params| serde_json::from_str::<Value>(params).ok())
                    .is_some_and(|params| params["subscription_id"].as_str() == Some(subscription_id))
            }).and_then(|row| row["id"].as_str().map(str::to_owned));
            Ok(job_id.is_none())
        })?;
        job_id.map(|id| self.desktop_subscription_index_status(paths, &id))
            .transpose()
            .map(Option::flatten)
    }

    /// `jobs_runtime_settings_get`: the stored global concurrency value.
    pub fn desktop_job_runtime_settings(&self) -> Result<JobRuntimeSettings, String> {
        let value = self.parity_meta_value(META_KEY_JOBS_MAX_CONCURRENCY)?;
        Ok(JobRuntimeSettings { max_concurrency: configured_global_job_limit(value.as_deref()) })
    }

    /// `jobs_runtime_settings_set`. Stored and returned only: as in the SQLite build (WP-0269),
    /// the queue workers do not use it as a dispatch limit; each track runs up to its own budget.
    pub fn desktop_set_job_runtime_max_concurrency(
        &self,
        max_concurrency: usize,
    ) -> Result<JobRuntimeSettings, String> {
        let max_concurrency = configured_global_job_limit(Some(&max_concurrency.to_string()));
        self.parity_set_meta_values(&[(META_KEY_JOBS_MAX_CONCURRENCY, max_concurrency.to_string())])?;
        Ok(JobRuntimeSettings { max_concurrency })
    }

    /// `jobs_terminal_retention_get`: stored retention days; `0` means no automatic purge.
    pub fn desktop_terminal_job_retention_days(&self) -> Result<u32, String> {
        let value = self.parity_meta_value(META_KEY_TERMINAL_JOB_RETENTION_DAYS)?;
        let days = value.and_then(|value| value.trim().parse::<u64>().ok())
            .unwrap_or(DEFAULT_TERMINAL_JOB_RETENTION_DAYS as u64);
        Ok((days as u32).min(MAX_TERMINAL_JOB_RETENTION_DAYS))
    }

    /// `jobs_terminal_retention_set`.
    pub fn desktop_set_terminal_job_retention_days(&self, days: u32) -> Result<u32, String> {
        let clamped = days.min(MAX_TERMINAL_JOB_RETENTION_DAYS);
        self.parity_set_meta_values(&[(META_KEY_TERMINAL_JOB_RETENTION_DAYS, clamped.to_string())])?;
        Ok(clamped)
    }

    /// `jobs_track_runtime_set`: validates, stores all track budgets in one transaction and
    /// returns the values a fresh read observes.
    pub fn desktop_set_job_track_runtime_settings(
        &self,
        paths: &AppPaths,
        settings: JobTrackRuntimeSettings,
    ) -> Result<JobTrackRuntimeSettings, String> {
        settings.validate().map_err(|error| error.to_string())?;
        let entries = JobTrack::ALL
            .map(|track| (track.meta_key(), settings.for_track(track).to_string()));
        self.parity_set_meta_values(&entries)?;
        let keys = JobTrack::ALL.map(JobTrack::meta_key);
        let stored = self.query(
            "SELECT VALUE [key, value] FROM $keys.map(|$key| type::record('meta', $key));",
            json!({"keys": keys}),
        )?;
        let stored: Vec<(String, Value)> = decode_statement(stored.into_iter().next(), "job track budgets")?;
        let stored = stored.into_iter()
            .filter_map(|(key, value)| Some((key, meta_text(value)?)))
            .collect::<HashMap<_, _>>();
        let limit = |track: JobTrack| {
            configured_job_track_limit(track, stored.get(track.meta_key()).map(String::as_str))
        };
        let persisted = JobTrackRuntimeSettings {
            youtube_single: limit(JobTrack::YoutubeSingle),
            youtube_recurring: limit(JobTrack::YoutubeRecurring),
            instagram_single: limit(JobTrack::InstagramSingle),
            instagram_recurring: limit(JobTrack::InstagramRecurring),
            tiktok_single: limit(JobTrack::TiktokSingle),
            tiktok_recurring: limit(JobTrack::TiktokRecurring),
            other_video: limit(JobTrack::OtherVideo),
            image_archive: limit(JobTrack::ImageArchive),
            localization: limit(JobTrack::Localization),
        };
        crate::diagnostics::emit_trace_event(paths, "job_track_budget_changed", "info", json!({
            "youtube_single": persisted.youtube_single,
            "youtube_recurring": persisted.youtube_recurring,
            "instagram_single": persisted.instagram_single,
            "instagram_recurring": persisted.instagram_recurring,
            "tiktok_single": persisted.tiktok_single,
            "tiktok_recurring": persisted.tiktok_recurring,
            "other_video": persisted.other_video,
            "image_archive": persisted.image_archive,
            "localization": persisted.localization,
        }));
        Ok(persisted)
    }

    fn parity_meta_value(&self, key: &str) -> Result<Option<String>, String> {
        let rows = self.query(
            "SELECT VALUE value FROM ONLY type::record('meta', $key);",
            json!({"key": key}),
        )?;
        Ok(rows.into_iter().next().and_then(meta_text))
    }

    /// Stores settings in the migrated `meta` rows, under the lock of the other `meta` writers.
    fn parity_set_meta_values(&self, entries: &[(&str, String)]) -> Result<(), String> {
        let _guard = self.writes.lock().map_err(|_| "SurrealDB queue writer is unavailable")?;
        self.query(
            "BEGIN TRANSACTION;
             FOR $entry IN $entries {
                UPSERT type::record('meta', $entry[0]) SET key = $entry[0], value = $entry[1] RETURN NONE;
             };
             COMMIT TRANSACTION;",
            json!({"entries": entries}),
        )?;
        Ok(())
    }
}

/// Narrows a scan to the rows that can carry `key` as their Jobs group, keeping every row the
/// exact `job_group_key` comparison could accept.
fn push_group_condition(scan: &mut JobScan, key: &str) {
    if key == UNCLASSIFIED_GROUP {
        // Drop only rows proven to belong to a subscription group: the key occurs once, at the
        // first nesting level, with a plain non-empty value.
        scan.conditions.push(format!(
            "!(type IN {SUBSCRIPTION_JOB_TYPES} AND type::is_string(params_json)
                AND string::matches(params_json, $group_pattern)
                AND string::len(string::replace(params_json, '\"subscription_id\"', ''))
                    = string::len(params_json) - 17
                AND !string::contains(params_json, '{UNCLASSIFIED_GROUP}'))"
        ));
        scan.params.insert("group_pattern".into(), json!(PLAIN_SUBSCRIPTION_PATTERN));
    } else if let Some(target) = key.strip_prefix(SINGLE_GROUP_PREFIX) {
        let (bound, uuid_reference) = exact_id_binding(target);
        let target = if uuid_reference { "$group_target" } else { "string::slice($group_target, 1)" };
        scan.conditions.push(format!(
            "(type = 'download_direct_url' AND (item_id = {target} OR vv_id = {target}))
                OR (type::is_string(params_json)
                    AND string::contains(params_json, '{SINGLE_GROUP_PREFIX}'))"
        ));
        scan.params.insert("group_target".into(), json!(bound));
    } else {
        scan.conditions.push(format!("type IN {SUBSCRIPTION_JOB_TYPES}"));
        if plain_token(key) {
            scan.conditions.push(
                "type::is_string(params_json) AND string::contains(params_json, string::slice($group_needle, 1))".into(),
            );
            scan.params.insert("group_needle".into(), json!(format!("~{key}")));
        }
    }
}

/// True when every JSON encoder writes `value` literally, so a substring test on stored JSON
/// cannot miss it.
fn plain_token(value: &str) -> bool {
    !value.is_empty()
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn job_order(job: &JobRow) -> (i64, &str) {
    (job.created_at_ms, job.id.as_str())
}

fn search_page(window: JobWindow) -> JobSearchPage {
    JobSearchPage {
        jobs: window.jobs,
        filtered_total: window.total,
        limit: window.limit,
        offset: window.offset,
    }
}

fn decode_statement<T: serde::de::DeserializeOwned>(
    statement: Option<Value>,
    name: &str,
) -> Result<T, String> {
    let statement = statement.ok_or_else(|| format!("SurrealDB did not return {name}"))?;
    serde_json::from_value(statement).map_err(|error| format!("Invalid SurrealDB {name}: {error}"))
}

fn meta_text(value: Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn job_status(status: &str) -> JobStatus {
    serde_json::from_value(Value::String(status.to_owned())).unwrap_or(JobStatus::Failed)
}

fn status_text(status: &JobStatus) -> String {
    serde_json::to_value(status).ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn engine_message(message: String) -> String {
    EngineError::InstallFailed(message).to_string()
}

/// SQLite `LIKE` without an escape character: `%` matches any run, `_` one character, and
/// ASCII letters compare case-insensitively.
fn sqlite_like(pattern: &[char], text: &[char]) -> bool {
    let (mut p, mut t) = (0, 0);
    let mut retry: Option<(usize, usize)> = None;
    while t < text.len() {
        if p < pattern.len() && pattern[p] == '%' {
            retry = Some((p, t));
            p += 1;
        } else if p < pattern.len()
            && (pattern[p] == '_' || pattern[p].eq_ignore_ascii_case(&text[t]))
        {
            p += 1;
            t += 1;
        } else if let Some((star, at)) = retry {
            retry = Some((star, at + 1));
            p = star + 1;
            t = at + 1;
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|ch| *ch == '%')
}
