use crate::{
    image_batch::{self, ImageAcquisition, ImageAdmission, ImageBatchRequest, ImageBatchSummary, ImageMemberRetry},
    image_subscriptions::{ImageSubscriptionRow, ImageSubscriptionSourceKind},
    library::{self, CanonicalMediaSource, PhysicalOutputGuard},
    paths::AppPaths,
    surreal_trial::SurrealTrial,
    EngineError, Result,
};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use url::{Origin, Url};
use uuid::Uuid;
use crate::image_batch::CaptureOutcome;
mod pictures;
pub(crate) use pictures::run_pictures;
use crate::surreal_store_text::{guard, guard_leaves, guard_value, guarded_and_raw, with_text, LIBRARY_ITEM_TEXT, PROVENANCE_TEXT};
use crate::sourcebook_fetch_port::{self, SourcebookPorts, Unavailable, SOURCEBOOK_OWNER};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use voxvulgi_kernel::fetch::{CaptureInput, CaptureStep, Captured, FetchFailure, FetchPort, FetchStop, SkipReason, StopReason};
use voxvulgi_kernel::lock_order::{self, LockLevel, LockToken};

#[cfg(test)]
#[path = "sourcebook_fetch_tests.rs"]
mod sourcebook_fetch_tests;

/// WP-0367 (decision trigger): makes or reuses a Sourcebook source, refuses a queued or running
/// last job and the 501st source, and queues the job with its ticket, in one transaction.
const ENQUEUE_SOURCEBOOK_IMAGE: &str = "
BEGIN TRANSACTION;
LET $s = type::record('sb_image_source', $source_id);
IF $s.source_id = NONE {
    IF ((SELECT VALUE count() FROM sb_image_source GROUP ALL)[0] ?? 0) >= 500 { THROW 'Sourcebook may own at most 500 image sources.'; };
    CREATE $s CONTENT { source_id: $source_id, source_url: $source_url, max_pages: $max_pages, state: 'active',
        created_at_ms: $now, updated_at_ms: $now } RETURN NONE;
} ELSE {
    UPDATE $s SET max_pages = $max_pages, updated_at_ms = $now RETURN NONE;
};
LET $last = IF ($s.last_job_id ?? NONE) != NONE { SELECT VALUE status FROM ONLY type::record('job', $s.last_job_id) } ELSE { NONE };
IF $last IN ['queued','running'] { THROW 'A Sourcebook fetch of this source is already queued or running.'; };
IF type::is_object($picture_run) { CREATE type::record('sb_picture_run', $picture_run.run_id) CONTENT $picture_run RETURN NONE; };
CREATE type::record('job', $id) CONTENT $job RETURN NONE;
CREATE type::record('trial_worker_ticket', $id) SET job_id = $id, attempt_no = 1, enrolled_at_ms = $now RETURN NONE;
UPDATE $s SET last_job_id = $id, last_queued_at_ms = $now, updated_at_ms = $now RETURN NONE;
COMMIT TRANSACTION;
";

/// WP-0367 (decision trigger): a Sourcebook job runs only while it is its active source's last job.
const SOURCEBOOK_START: &str = "LET $s = type::record('sb_image_source', $sb_source_id);
IF ($s.state ?? '') != 'active' OR ($s.last_job_id ?? '') != $job_id { THROW 'sourcebook source no longer authorizes this job'; };
UPDATE $s SET last_attempt_at_ms = $now, updated_at_ms = $now RETURN NONE;";
const SOURCEBOOK_REFUSED: &str = "sourcebook source no longer authorizes this job";
const SOURCEBOOK_BUSY: &str = "A Sourcebook fetch of this source is already queued or running.";
const SOURCEBOOK_FULL: &str = "Sourcebook may own at most 500 image sources.";
const REMOVED: &str = "removed by the operator";

/// The variables of ENQUEUE_SOURCEBOOK_IMAGE for `source_url` (the url-crate serialised form), and
/// the source and job ids.
fn sourcebook_enqueue(source_url: &str, host_key: &str, max_pages: usize) -> std::result::Result<(Value, String, String), String> {
    let source_url = Url::parse(source_url).map_err(|_| "The Sourcebook source is not a web address.")?.to_string();
    let source_id = hex::encode(Sha256::digest(source_url.as_bytes()));
    let request = ImageBatchRequest {
        start_urls: vec![source_url.clone()], max_pages, delay_ms: 0, allow_cross_domain: false, follow_content_links: false,
        skip_url_keywords: Vec::new(), output_subdir: format!("sourcebook_{}", &source_id[..12]), auth_cookie: None,
    };
    let mut params = serde_json::to_value(request).map_err(|error| error.to_string())?;
    params["sb_owner"] = json!(SOURCEBOOK_OWNER);
    params["sb_source_id"] = json!(source_id);
    let (id, now) = (Uuid::new_v4().to_string(), now_ms());
    let job = json!({
        "vv_id":id, "type":"download_image_batch", "track":"image_archive", "lane":"recurring", "status":"queued",
        "progress":0.0, "attempt_no":1, "batch_id":Uuid::new_v4().to_string(), "created_at_ms":now,
        "logs_path":format!("logs/jobs/{id}.jsonl"), "app_busy_attempts":0, "media_retry_count":0,
        "media_retry_not_before_ms":null, "target_title":format!("Sourcebook: {host_key}"), "params_json":params.to_string(),
    });
    let vars = json!({"source_id":source_id, "source_url":source_url, "max_pages":max_pages, "now":now, "id":id, "job":job, "picture_run":null});
    Ok((vars, source_id, id))
}

const RUNNING_IMAGE: &str = "
LET $job = SELECT * FROM ONLY type::record('job', $job_id);
LET $ticket = SELECT * FROM ONLY type::record('trial_worker_ticket', $job_id);
IF ($job.status ?? '') != 'running' OR ($job.type ?? '') != 'download_image_batch'
    OR ($job.attempt_no ?? 0) != $attempt OR ($ticket.attempt_no ?? 0) != $attempt {
    THROW 'image attempt no longer owns the worker';
};
";

const OWNED_IMAGE: &str = "
LET $identity = type::record('media_source_identity', $source_id);
IF ($identity.active_job_id ?? '') != $job_id OR ($identity.trial_image_claim_token ?? '') != $claim_token
    OR ($identity.library_item_id ?? '') != '' {
    THROW 'image candidate no longer owns the transfer';
};
";

const RECORD_DISCOVERY: &str = "
IF $subscription_id != NONE AND $subscription_id != NULL {
    LET $member = type::record('provider_subscription_item', $member_id);
    UPSERT $member SET service=$service, subscription_id=$subscription_id, media_id=$media_id,
        source_url=$source_url, discovered_at_ms=$now, state=state ?? 'discovered', updated_at_ms=$now RETURN NONE;
    UPSERT type::record('media_source_membership', $membership_id) SET service=$service, media_id=$media_id,
        source_subscription_id=$subscription_id, source_kind=$source_kind, source_url_snapshot=$page_url,
        source_title_snapshot=$page_url, evidence_kind='provider_discovery', created_at_ms=created_at_ms ?? $now,
        updated_at_ms=$now RETURN NONE;
};
";

const ENQUEUE_IMAGE_SUBSCRIPTION: &str = r#"
BEGIN TRANSACTION;
LET $source_id = IF $source_uuid { $source_bound } ELSE { string::slice($source_bound, 1) };
LET $subscription = type::record('image_subscription', $source_id);
LET $source = SELECT * FROM ONLY $subscription;
IF $source = NONE OR $source = NULL OR $source.active NOT IN [1,true]
    OR $source.updated_at_ms != $source_updated_at
    OR $source.source_url != string::slice($source_url, 1)
    OR ($source.last_job_id ?? '') != ($expected_last_job_id ?? '') {
    THROW 'Image subscription changed before the refresh could be queued';
};
LET $last_status = IF $source.last_job_id != NONE AND $source.last_job_id != NULL {
    SELECT VALUE status FROM ONLY type::record('job', $source.last_job_id)
} ELSE { NONE };
IF $last_status IN ['queued','running'] { THROW 'Image subscription already has an active refresh'; };
CREATE type::record('job', $id) CONTENT object::extend($job, {
    target_title: string::slice($title, 1), params_json: string::slice($params_json, 1)
}) RETURN NONE;
CREATE type::record('trial_worker_ticket', $id)
    SET job_id=$id, attempt_no=1, enrolled_at_ms=$now RETURN NONE;
UPDATE $subscription SET last_job_id=$id, last_queued_at_ms=$now, updated_at_ms=$now RETURN NONE;
COMMIT TRANSACTION;
"#;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ImageRefreshAdmission {
    Manual,
    Due,
    Scheduled,
}

#[cfg(test)]
mod schedule_tests {
    use super::*;
    use crate::image_subscriptions::ImageSubscriptionUpsert;

    #[test]
    #[ignore = "requires a fresh owned SurrealDB fixture for WP-0353"]
    fn scheduled_image_refresh_preserves_copied_holds_and_settings() {
        let profile = PathBuf::from(std::env::var_os("VOXVULGI_WP0353_IMAGE_SCHEDULE_PROOF_ROOT").unwrap());
        let paths = AppPaths::new(profile.clone());
        let store = SurrealTrial::connect(&profile).unwrap();
        assert!(store.desktop_image_subscriptions().unwrap().is_empty());
        assert_eq!(store.query("SELECT VALUE id FROM job LIMIT 1;", json!({})).unwrap(), [json!([])]);
        store.prepare_trial_worker_queue().unwrap();

        let origin = Url::parse("http://127.0.0.1:49999/").unwrap();
        let save = |name: &str, output_dir_override| {
            store.desktop_upsert_image_subscription(ImageSubscriptionUpsert {
                id: None,
                title: name.to_owned(),
                source_url: origin.join(name).unwrap().to_string(),
                source_kind: ImageSubscriptionSourceKind::Web,
                output_dir_override,
                active: true,
                refresh_interval_minutes: Some(73),
                max_pages: Some(2),
                delay_ms: Some(125),
                allow_cross_domain: Some(false),
                follow_content_links: Some(false),
                skip_url_keywords: vec!["irrelevant".into()],
            }).unwrap()
        };
        let copied = save("scheduled", None);
        let skipped = save("saved-destination", Some(profile.join("outside-worker").display().to_string()));
        let config = paths.config_dir();
        std::fs::create_dir_all(&config).unwrap();
        let setting = config.join("subscription_auto_sync.txt");
        let set = |key: &str, value: &str| {
            store.query("UPSERT type::record('meta',$key) SET key=$key, value=$value RETURN NONE;",
                json!({"key":key,"value":value})).unwrap();
        };
        let tick = || store.schedule_desktop_image_subscriptions(&paths, Some(&origin), || false).unwrap();
        let jobs = || store.query("SELECT VALUE vv_id FROM job;", json!({})).unwrap();

        set("surreal_desktop_dispatch_allowed", "1");
        for disabled in ["0\n", "false", " OFF ", "no"] {
            std::fs::write(&setting, disabled).unwrap();
            tick();
            assert_eq!(jobs(), [json!([])]);
        }
        std::fs::write(&setting, "1\n").unwrap();
        for (key, hold, resume) in [
            ("surreal_desktop_dispatch_allowed", "0", "1"),
            ("trial_worker_paused", "1", "0"),
            ("jobs_queue_paused", "1", "0"),
            ("jobs_recurring_paused", "1", "0"),
        ] {
            set(key, hold);
            tick();
            assert_eq!(jobs(), [json!([])], "{key}");
            set(key, resume);
        }
        store.schedule_desktop_image_subscriptions(&paths, Some(&origin), || true).unwrap();
        assert_eq!(jobs(), [json!([])]);

        tick();
        tick();
        let stored = store.desktop_image_subscription(&copied.id).unwrap().unwrap();
        let unchanged = store.desktop_image_subscription(&skipped.id).unwrap().unwrap();
        assert!(unchanged.last_job_id.is_none());
        assert_eq!(unchanged.output_dir_override, skipped.output_dir_override);
        assert_eq!(stored.refresh_interval_minutes, copied.refresh_interval_minutes);
        assert_eq!(stored.delay_ms, copied.delay_ms);
        let id = stored.last_job_id.as_deref().unwrap();
        assert_eq!(jobs(), [json!([id])]);
        assert_eq!(store.query("SELECT VALUE job_id FROM trial_worker_ticket;", json!({})).unwrap(), [json!([id])]);
        assert_eq!(stored.last_job_status.as_deref(), Some("queued"));
        assert!(!profile.join("db/app.sqlite").exists());
    }
}

impl SurrealTrial {
    pub(crate) fn desktop_enqueue_image_subscription(
        &self, subscription_id: &str, origin: Option<&Url>,
    ) -> std::result::Result<Vec<crate::jobs::JobRow>, String> {
        self.enqueue_image_subscription(subscription_id, origin, ImageRefreshAdmission::Manual, false)
    }

    pub(crate) fn desktop_enqueue_due_image_subscriptions(
        &self, origin: Option<&Url>,
    ) -> std::result::Result<Vec<crate::jobs::JobRow>, String> {
        self.enqueue_due_image_subscriptions(origin, ImageRefreshAdmission::Due, || false, false)
    }

    pub(crate) fn schedule_desktop_image_subscriptions(
        &self, paths: &AppPaths, origin: Option<&Url>, stopping: impl Fn() -> bool,
    ) -> std::result::Result<(), String> {
        if !crate::config::subscription_auto_sync_enabled(paths) {
            return Ok(());
        }
        // The installed profile also schedules subscriptions with a saved destination.
        let saved_destinations = !crate::surreal_desktop_localization::self_contained_profile(paths);
        self.enqueue_due_image_subscriptions(origin, ImageRefreshAdmission::Scheduled, stopping, saved_destinations)?;
        Ok(())
    }

    pub(crate) fn enqueue_due_image_subscriptions(
        &self, origin: Option<&Url>, admission: ImageRefreshAdmission, stopping: impl Fn() -> bool,
        saved_destinations: bool,
    ) -> std::result::Result<Vec<crate::jobs::JobRow>, String> {
        if stopping() || !self.image_refresh_allowed(admission)? { return Ok(Vec::new()); }
        let now = now_ms();
        let mut sources = self.desktop_image_subscriptions()?;
        sources.retain(|source| image_subscription_due(source, now));
        sources.sort_by(|left, right| left.last_queued_at_ms.unwrap_or_default()
            .cmp(&right.last_queued_at_ms.unwrap_or_default()).then_with(|| left.id.cmp(&right.id)));
        let mut jobs = Vec::new();
        for source in sources {
            if stopping() { break; }
            jobs.extend(self.enqueue_image_subscription(&source.id, origin, admission, saved_destinations)?);
        }
        Ok(jobs)
    }

    fn image_refresh_allowed(&self, admission: ImageRefreshAdmission) -> std::result::Result<bool, String> {
        if admission == ImageRefreshAdmission::Manual { return Ok(true); }
        if self.desktop_queue_control()?.paused { return Ok(false); }
        if admission == ImageRefreshAdmission::Due { return Ok(true); }
        let result = self.query(
            "RETURN meta:surreal_desktop_dispatch_allowed.value = '1'
                AND (meta:trial_worker_paused.value ?? '0') != '1'
                AND (meta:jobs_recurring_paused.value ?? '0') != '1';",
            json!({}),
        )?;
        result.first().and_then(Value::as_bool).ok_or("Invalid Image Archiver schedule state".into())
    }

    /// `saved_destinations` is true only for the installed profile, which saves a subscription with
    /// an `output_dir_override` into that folder as SQLite does; a copy refuses it.
    pub(crate) fn enqueue_image_subscription(
        &self, subscription_id: &str, origin: Option<&Url>, admission: ImageRefreshAdmission,
        saved_destinations: bool,
    ) -> std::result::Result<Vec<crate::jobs::JobRow>, String> {
        let _guard = self.lock_trial_work()?;
        let source = self.desktop_image_subscription(subscription_id)?
            .ok_or("Image subscription not found")?;
        let now = now_ms();
        if admission != ImageRefreshAdmission::Manual
            && (!image_subscription_due(&source, now) || !self.image_refresh_allowed(admission)?)
        {
            return Ok(Vec::new());
        }
        if !source.active {
            return Err("Image subscription is archived; enable it before checking".into());
        }
        if source.stopped_at_ms.is_some() {
            return Err("This subscription is stopped. Restart it before checking it.".into());
        }
        if !image_source_allowed(origin, &source.source_url) {
            if admission == ImageRefreshAdmission::Scheduled {
                self.state_skipped_image_source(subscription_id, now, "The saved address of this source cannot be checked. Edit the source.")?;
                return Ok(Vec::new());
            }
            return Err("Image subscription source is outside the authorized request scope".into());
        }
        if !saved_destinations && source.output_dir_override.as_deref().is_some_and(|path| !path.trim().is_empty()) {
            if admission == ImageRefreshAdmission::Scheduled {
                self.state_skipped_image_source(subscription_id, now, "The saved output folder of this source cannot be used here. Edit the source.")?;
                return Ok(Vec::new());
            }
            return Err("Image subscription uses a saved destination outside the copied profile".into());
        }
        if matches!(source.last_job_status.as_deref(), Some("queued" | "running")) {
            let job_id = source.last_job_id.as_deref().ok_or("Image subscription has no active job ID")?;
            let jobs = self.read_image_refresh_job(job_id, subscription_id)?;
            let receipt = self.query(
                "SELECT VALUE attempt_no FROM ONLY type::record('trial_worker_ticket', $id);",
                json!({"id":job_id}),
            )?;
            if receipt.first().and_then(Value::as_u64) != Some(u64::from(jobs[0].attempt_no)) {
                return Err("A copied Image Archiver refresh is already queued without a native worker ticket".into());
            }
            return Ok(jobs);
        }
        let id = Uuid::new_v4().to_string();
        let params_json = subscription_request(&source)?;
        let job = json!({
            "vv_id":id, "type":"download_image_batch", "track":"image_archive",
            "lane":"recurring", "status":"queued", "progress":0.0, "attempt_no":1,
            "batch_id":Uuid::new_v4().to_string(), "created_at_ms":now,
            "logs_path":format!("logs/jobs/{id}.jsonl"), "app_busy_attempts":0,
            "media_retry_count":0, "media_retry_not_before_ms":null,
        });
        let source_uuid = Uuid::parse_str(subscription_id).is_ok_and(|value| value.to_string() == subscription_id);
        let source_bound = if source_uuid { source.id.clone() } else { format!("~{}", source.id) };
        self.query(ENQUEUE_IMAGE_SUBSCRIPTION, json!({
            "id":id, "job":job, "now":now, "title":format!("~{}",source.title),
            "params_json":format!("~{params_json}"), "source_uuid":source_uuid,
            "source_bound":source_bound, "source_updated_at":source.updated_at_ms,
            "source_url":format!("~{}",source.source_url), "expected_last_job_id":source.last_job_id,
        }))?;
        self.read_image_refresh_job(&id, subscription_id)
    }

    fn state_skipped_image_source(&self, id: &str, now: i64, reason: &str) -> std::result::Result<(), String> {
        let kind = crate::provider_retry_rules::RetryKind::Local;
        let (bound, uuid) = crate::surreal_desktop_jobs::exact_id_binding(id);
        self.query(
            "LET $key = IF $uuid { $bound } ELSE { string::slice($bound, 1) };
             UPDATE type::record('image_subscription', $key) SET attention_reason = $reason, retry_kind = $kind,
                last_failure_class = 'subscription_settings', consecutive_failures = math::max([consecutive_failures ?? 0, 1]),
                next_allowed_refresh_at_ms = $next WHERE vv_id != NONE RETURN NONE;",
            json!({"bound":bound,"uuid":uuid,"reason":reason,"kind":kind.name(),"next":now.saturating_add(kind.refresh_wait_ms(1))}),
        ).map(|_| ())
    }

    fn read_image_refresh_job(&self, id: &str, subscription_id: &str) -> std::result::Result<Vec<crate::jobs::JobRow>, String> {
        let jobs = self.desktop_jobs_by_exact_ids(std::iter::once(id))?;
        let [job] = jobs.as_slice() else { return Err("Image subscription refresh could not be read back".into()); };
        let params: Value = serde_json::from_str(&job.params_json).map_err(|_| "Invalid image subscription refresh parameters")?;
        if job.job_type != "download_image_batch" || job.track != "image_archive"
            || params["source_subscription_id"].as_str() != Some(subscription_id) {
            return Err("The last image refresh does not belong to this subscription".into());
        }
        Ok(jobs)
    }
}

impl SurrealTrial {
    /// WP-0367: makes or reuses the Sourcebook source of `source_url` and queues its fetch job
    /// (decision trigger); answers {source_id, job_id, created}. The refusals answer their sentence:
    /// the store's THROW text does not reach the caller, so they are read first under the same lock.
    pub fn sourcebook_fetch_start(&self, source_url: &str, host_key: &str, max_pages: usize) -> std::result::Result<Value, String> {
        self.enqueue_sourcebook(source_url, host_key, max_pages, None)
    }

    fn enqueue_sourcebook(&self, source_url: &str, host_key: &str, max_pages: usize, run: Option<&Value>) -> std::result::Result<Value, String> {
        let (mut vars, source_id, job_id) = sourcebook_enqueue(source_url, host_key, max_pages)?;
        if let Some(run) = run {
            pictures::attach(&mut vars, run, &source_id, &job_id)?;
        }
        let _guard = self.lock_trial_work()?;
        let state = self.query("LET $s = type::record('sb_image_source', $source_id);
            RETURN { known: $s.source_id != NONE, count: (SELECT VALUE count() FROM sb_image_source GROUP ALL)[0] ?? 0,
                last: IF ($s.last_job_id ?? NONE) != NONE { (SELECT VALUE status FROM ONLY type::record('job', $s.last_job_id)) } ELSE { NONE } };",
            json!({"source_id":source_id}))?.pop().unwrap_or_default();
        let known = state["known"] == true;
        if matches!(state["last"].as_str(), Some("queued" | "running")) { return Err(SOURCEBOOK_BUSY.into()); }
        if !known && state["count"].as_u64().unwrap_or(0) >= 500 { return Err(SOURCEBOOK_FULL.into()); }
        self.query(ENQUEUE_SOURCEBOOK_IMAGE, vars)?;
        Ok(json!({"source_id":source_id, "job_id":job_id, "created":!known}))
    }
}

fn image_subscription_due(source: &ImageSubscriptionRow, now: i64) -> bool {
    source.active && source.stopped_at_ms.is_none() && !matches!(source.last_job_status.as_deref(), Some("queued" | "running"))
        && source.next_allowed_refresh_at_ms.is_none_or(|next| next <= now)
        && (source.retry_kind.is_some() || source.last_queued_at_ms.is_none_or(|last|
            last <= now.saturating_sub(source.refresh_interval_minutes.saturating_mul(60_000))))
}

fn subscription_request(source: &ImageSubscriptionRow) -> std::result::Result<String, String> {
    let prefix = match source.source_kind {
        ImageSubscriptionSourceKind::Web => "image_subscription",
        ImageSubscriptionSourceKind::Pinterest => "pinterest_subscription",
    };
    let request = ImageBatchRequest {
        start_urls: vec![source.source_url.clone()],
        max_pages: source.max_pages,
        delay_ms: source.delay_ms,
        allow_cross_domain: source.allow_cross_domain,
        follow_content_links: source.follow_content_links,
        skip_url_keywords: source.skip_url_keywords.clone(),
        output_subdir: format!("{prefix}_{}", source.id),
        auth_cookie: None,
    };
    let mut params = serde_json::to_value(request).map_err(|error| error.to_string())?;
    params["source_subscription_id"] = json!(&source.id);
    params["output_dir"] = json!(&source.output_dir_override);
    serde_json::to_string(&params).map_err(|error| error.to_string())
}

pub(crate) fn image_source_allowed(origin: Option<&Url>, raw: &str) -> bool {
    Url::parse(raw).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https") && url.host().is_some()
            && url.username().is_empty() && url.password().is_none()
            && origin.is_none_or(|origin| raw.len() <= 2048 && url.origin() == origin.origin())
    })
}

pub(crate) fn run_trial_images(
    store: &SurrealTrial,
    job_id: &str,
    attempt: i64,
    request: &ImageBatchRequest,
    output: &Path,
    origin: Option<&Url>,
    canceled: impl Fn() -> bool,
) -> Result<ImageBatchSummary> {
    if !output.is_absolute() || attempt < 1 {
        return Err(failed("Image worker requires a scoped absolute output and a valid attempt"));
    }
    let mut acquisition = Acquisition::new(store, job_id, attempt, output, origin.map(Url::origin))?;
    acquisition.start_source()?;
    std::fs::create_dir_all(output)?;
    let output = output.canonicalize()?;
    acquisition.output = output.clone();
    let summary = image_batch::run_image_batch_download_tracked(
        request,
        &output,
        &output.join("image_manifest.csv"),
        || if canceled() { Err(EngineError::JobInterruptedByShutdown) } else { Ok(false) },
        |progress| update_progress(store, job_id, attempt, progress),
        |_, _, _| Ok(()),
        &mut acquisition,
    );
    let released = acquisition.abort();
    let summary = match (summary, released) {
        (Ok(summary), Ok(())) => summary,
        (Err(error), Ok(())) | (Ok(_), Err(error)) => return Err(error),
        (Err(error), Err(release)) => return Err(failed(format!("{error}; image claim release also failed: {release}"))),
    };
    if canceled() {
        return Err(EngineError::JobInterruptedByShutdown);
    }
    std::fs::write(output.join("image_summary.json"), serde_json::to_vec_pretty(&summary)?)?;
    Ok(summary)
}

#[cfg(test)]
impl SurrealTrial {
    /// What the image crawler decides for one image of a claimed request.
    pub(crate) fn image_admission_for_test(&self, work: &crate::surreal_trial_work_store::TrialWork, url: &str) -> String {
        let folder = std::env::temp_dir();
        let mut acquisition = Acquisition::new(self, &work.id, work.attempt, &folder, None).unwrap();
        let admission = acquisition.admit_candidate("https://example.org/gallery", &[url.to_owned()]).unwrap();
        acquisition.abort().unwrap();
        format!("{admission:?}")
    }
}

fn failed(reason: impl Into<String>) -> EngineError {
    EngineError::InstallFailed(reason.into())
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis()
        .try_into().unwrap_or(i64::MAX)
}

/// Free text the `mutate` bodies bind (WP-0372): an Instagram media id such as `post:abc` and any
/// address or reason would otherwise be stored as a record, datetime or uuid.
const MUTATE_TEXT: [&str; 6] = ["media_id", "source_url", "page_url", "url", "verified_url", "reason"];

fn record_key(source: &CanonicalMediaSource) -> String {
    format!("{}__{}", source.service, source.media_id)
}

fn canonical(url: &str) -> Result<CanonicalMediaSource> {
    library::canonical_media_source(url).ok_or_else(|| failed("Image URL has no canonical HTTP identity"))
}

fn rowset(results: &[Value], index: usize) -> Result<&[Value]> {
    results.get(index).and_then(Value::as_array).map(Vec::as_slice)
        .ok_or_else(|| failed("SurrealDB image query did not return rows"))
}

pub(crate) fn update_progress(store: &SurrealTrial, job_id: &str, attempt: i64, progress: f32) -> Result<()> {
    let sql = format!("BEGIN TRANSACTION; {RUNNING_IMAGE}
        UPDATE type::record('job',$job_id) SET progress=$progress RETURN NONE; COMMIT TRANSACTION;");
    let _guard = store.writes.lock().map_err(|_| failed("Trial writer lock was poisoned"))?;
    store.query(&sql, json!({"job_id":job_id,"attempt":attempt,"progress":progress})).map_err(failed)?;
    Ok(())
}

pub(crate) struct Acquisition<'a> {
    store: &'a SurrealTrial,
    job_id: &'a str,
    attempt: i64,
    batch_id: Option<String>,
    subscription_id: Option<String>,
    claim_token: String,
    pub(crate) output: PathBuf,
    origin: Option<Origin>,
    active: Option<CanonicalMediaSource>,
    /// Where each image's thumbnail and derived data go. `None` keeps them below
    /// `trial_metadata` in the output folder; the installed desktop sets the profile, as SQLite.
    pub(crate) metadata: Option<AppPaths>,
    /// WP-0367: the installed ports of a Sourcebook-owned job; `None` without installed ports
    /// (the job then stops at its start through `Unavailable`) and for every other job.
    sourcebook: Option<Arc<SourcebookPorts>>,
    /// WP-0367: present for a Sourcebook-owned job (params sb_owner and sb_source_id).
    sb_source_id: Option<String>,
    source_url: Option<String>,
    last_item_id: Option<String>,
    subject_id: Option<String>, event_id: Option<String>,
    /// WP-0367: a refusal of start_source, answered by fetch_job_start as the stop failed.
    sb_refusal: Option<String>,
}

impl<'a> Acquisition<'a> {
    pub(crate) fn new(store: &'a SurrealTrial, job_id: &'a str, attempt: i64, output: &Path, origin: Option<Origin>) -> Result<Self> {
        let result = store.query("SELECT batch_id, params_json FROM type::record('job',$job_id)
            WHERE status='running' AND type='download_image_batch' AND attempt_no=$attempt;",
            json!({"job_id":job_id,"attempt":attempt})).map_err(failed)?;
        let job = rowset(&result, 0)?.first().ok_or_else(|| failed("Trial image job is no longer running"))?;
        let params = job["params_json"].as_str().ok_or_else(|| failed("Image job has no persisted request"))?;
        let params: Value = serde_json::from_str(params)?;
        Ok(Self::with_params(store, job_id, attempt, output, origin, job["batch_id"].as_str(), &params, sourcebook_fetch_port::installed()))
    }

    /// WP-0367: a job is Sourcebook-owned when its params hold sb_owner = SOURCEBOOK_OWNER and an
    /// sb_source_id: no subscription, derived data under the capture port's profile folder.
    fn with_params(store: &'a SurrealTrial, job_id: &'a str, attempt: i64, output: &Path, origin: Option<Origin>,
        batch_id: Option<&str>, params: &Value, installed: Option<Arc<SourcebookPorts>>) -> Self {
        let sb_source_id = params["sb_source_id"].as_str().filter(|_| params["sb_owner"].as_str() == Some(SOURCEBOOK_OWNER)).map(str::to_owned);
        let sourcebook = installed.filter(|_| sb_source_id.is_some());
        Self {
            store, job_id, attempt, output: output.to_path_buf(), origin, active: None,
            metadata: sourcebook.as_ref().map(|ports| AppPaths::new(ports.capture.app_data())),
            batch_id: batch_id.map(str::to_owned),
            subscription_id: params["source_subscription_id"].as_str().filter(|_| sb_source_id.is_none()).map(str::to_owned),
            claim_token: Uuid::new_v4().to_string(),
            source_url: params["start_urls"][0].as_str().map(str::to_owned),
            sourcebook, sb_source_id, last_item_id: None, sb_refusal: None, subject_id: None, event_id: None,
        }
    }

    /// WP-0367 (decision lock-order): a Sourcebook-mode Acquisition enters the engine write level
    /// before its writer lock, so a capture save while it holds that lock fails the debug check.
    fn engine_write(&self) -> Option<LockToken> {
        self.sb_source_id.is_some().then(|| lock_order::enter(LockLevel::EngineWrite))
    }

    fn in_store(&self, path: &Path) -> bool {
        self.sourcebook.as_ref().is_some_and(|ports| path.starts_with(ports.capture.store_root()))
    }

    /// WP-0367: the second find of a Sourcebook job: the claimed identity is linked to the item
    /// already holding these bytes; no library item, provenance or lineage is created.
    fn link_item(&mut self, item_id: &str) -> Result<()> {
        let body = format!("{OWNED_IMAGE}
            LET $item = type::record('library_item', $item_id);
            IF ($item.vv_id ?? NONE) = NONE OR ($item.file_status ?? '') IN ['operator_deleted','delete_pending'] {{ THROW '{REMOVED}'; }};
            UPDATE $identity SET library_item_id=$item_id,active_job_id=NULL,trial_image_claim_token=NONE,
                repair_state='ready',last_failed_url=NULL,last_error=NULL,updated_at_ms=$now RETURN NONE;");
        let vars = json!({"source_id":record_key(self.active_source()?),"item_id":item_id});
        let _order = self.engine_write();
        let _guard = self.store.writes.lock().map_err(|_| failed("Trial writer lock was poisoned"))?;
        self.mutate(&body, vars)?;
        (self.active, self.last_item_id) = (None, Some(item_id.to_owned()));
        Ok(())
    }

    /// WP-0367 (decision registration): a Sourcebook job's existing library item at the placed path,
    /// looked up as finalize_guarded does, is a second find unless the operator removed it.
    fn second_find_at(&mut self, path: &Path) -> Result<bool> {
        let path = path.canonicalize()?;
        if !self.in_store(&path) && !path.starts_with(&self.output) { return Ok(false); }
        let rows = self.store.query("SELECT <string>vv_id AS id, file_status FROM library_item
            WHERE media_path.?.lowercase() = string::lowercase($path) AND media_path = $path LIMIT 1;",
            json!({"path":path.to_string_lossy()})).map_err(failed)?;
        let Some(item) = rowset(&rows, 0)?.first().cloned() else { return Ok(false) };
        if matches!(item["file_status"].as_str(), Some("operator_deleted" | "delete_pending")) {
            return Err(failed(format!("image output was {REMOVED}")));
        }
        self.link_item(item["id"].as_str().ok_or_else(|| failed("Image library data was invalid"))?).map(|()| true)
    }

    /// WP-0372 (VV-0372-TD-004, TD-011): the free text a body binds (`MUTATE_TEXT`, and the
    /// `$item` and `$provenance` text leaves) travels guarded and is unguarded before the body runs.
    fn mutate(&self, body: &str, mut vars: Value) -> Result<()> {
        vars["job_id"] = json!(self.job_id);
        vars["attempt"] = json!(self.attempt);
        vars["claim_token"] = json!(self.claim_token);
        vars["now"] = json!(now_ms());
        for key in MUTATE_TEXT {
            if vars.get(key).is_some() { vars[key] = guard_value(&vars[key]); }
        }
        if let Some(item) = vars.get_mut("item") { guard_leaves(item, LIBRARY_ITEM_TEXT); }
        if let Some(provenance) = vars.get_mut("provenance") { guard_leaves(provenance, PROVENANCE_TEXT); }
        let unguard: String = MUTATE_TEXT.iter().map(|key| format!("LET ${key} = $vv_text(${key});\n")).collect();
        let sql = with_text(&format!("BEGIN TRANSACTION; {unguard}
            LET $item = $vv_strip($item, $vv_item_text); LET $provenance = $vv_strip($provenance, $vv_provenance_text);
            {RUNNING_IMAGE} {body} COMMIT TRANSACTION;"));
        self.store.query(&sql, vars).map_err(failed)?;
        Ok(())
    }

    pub(crate) fn start_source(&mut self) -> Result<()> {
        if let Some(source_id) = self.sb_source_id.clone() {
            // WP-0367: a refusal is kept; fetch_job_start answers it as the stop failed (recheck N1 (a)).
            let _order = self.engine_write();
            let _guard = self.store.writes.lock().map_err(|_| failed("Trial writer lock was poisoned"))?;
            self.sb_refusal = self.mutate(SOURCEBOOK_START, json!({"sb_source_id":source_id})).err().map(|_| SOURCEBOOK_REFUSED.into());
            return Ok(());
        }
        let _guard = self.store.writes.lock().map_err(|_| failed("Trial writer lock was poisoned"))?;
        self.mutate("IF $subscription_id != NONE AND $subscription_id != NULL {
            LET $source = type::record('image_subscription',$subscription_id);
            IF (($source.active ?? 0) != 1 AND ($source.active ?? false) != true)
                OR ($source.last_job_id ?? '') != $job_id { THROW 'image subscription no longer authorizes this job'; };
            UPDATE $source SET last_attempt_at_ms=$now, updated_at_ms=$now RETURN NONE;
        };", json!({"subscription_id":self.subscription_id}))
    }

    fn source_rows(&self, urls: &[String]) -> Result<(Vec<Value>, Vec<Value>)> {
        let keys = urls.iter().map(|url| canonical(url).map(|source| record_key(&source)))
            .collect::<Result<Vec<_>>>()?;
        // WP-0372 (VV-0372-TD-005): the guarded and the raw addresses, so rows stored typed before
        // the guard are still found.
        let (guarded, _) = guarded_and_raw(urls.iter().map(String::as_str));
        let rows = self.store.query("
            LET $url_keys = array::concat($urls_g.map(|$x| string::slice($x, 1)), $urls);
            LET $aliases = SELECT VALUE string::concat(service,'__',media_id) FROM media_source_alias WHERE source_url IN $url_keys;
            SELECT * FROM array::distinct(array::concat($keys,$aliases)).map(|$key| type::record('media_source_identity',$key));
            SELECT vv_id, file_status FROM library_item WHERE source_uri IN $url_keys;
        ", json!({"urls":urls,"urls_g":guarded,"keys":keys})).map_err(failed)?;
        let mut identities = rowset(&rows, 2)?.to_vec();
        self.release_ended_owners(&mut identities)?;
        let ids = identities.iter().filter_map(|row| row["library_item_id"].as_str()).collect::<Vec<_>>();
        let mut items = rowset(&rows, 3)?.to_vec();
        if !ids.is_empty() {
            let linked = self.store.query("SELECT vv_id, file_status FROM $ids.map(|$id| type::record('library_item',$id));",
                json!({"ids":ids})).map_err(failed)?;
            items.extend(rowset(&linked, 0)?.iter().cloned());
        }
        Ok((identities, items))
    }

    /// A job that ended without releasing an image owns it no longer, so the next check of the
    /// source takes it.
    fn release_ended_owners(&self, identities: &mut [Value]) -> Result<()> {
        let owners: Vec<Value> = identities.iter().filter_map(|row| row["active_job_id"].as_str())
            .filter(|owner| *owner != self.job_id).map(|owner| {
                let (bound, uuid) = crate::surreal_desktop_jobs::exact_id_binding(owner);
                json!({"bound":bound,"uuid":uuid})
            }).collect();
        if owners.is_empty() { return Ok(()); }
        let active = self.store.query("SELECT VALUE <string>vv_id FROM $owners.map(|$owner| type::record('job',
            IF $owner.uuid { $owner.bound } ELSE { string::slice($owner.bound, 1) })) WHERE status IN ['queued', 'running'];",
            json!({"owners":owners})).map_err(failed)?;
        let active: HashSet<&str> = rowset(&active, 0)?.iter().filter_map(Value::as_str).collect();
        for row in identities {
            if row["active_job_id"].as_str().is_some_and(|owner| owner != self.job_id && !active.contains(owner)) {
                row["active_job_id"] = Value::Null;
            }
        }
        Ok(())
    }

    /// Whether the operator removed this image, under any address it is known by.
    fn removed_by_operator(&self, identities: &[Value], source: &CanonicalMediaSource) -> Result<bool> {
        let known: Vec<Value> = identities.iter()
            .filter_map(|row| Some((row["service"].as_str()?, row["media_id"].as_str()?)))
            .chain([(source.service.as_str(), source.media_id.as_str())])
            .map(|(service, media)| json!({"service":service,"media":format!("~{media}")})).collect();
        let rows = self.store.query("
            LET $services = array::distinct($known.map(|$entry| $entry.service));
            LET $media = $known.map(|$entry| string::slice($entry.media, 1));
            SELECT service, media_id FROM playlist_exclusion WITH INDEX idx_vv_playlist_exclusion
                WHERE service IN $services AND media_id IN $media AND (restored_at_ms = NONE OR restored_at_ms = NULL);
        ", json!({"known":known})).map_err(failed)?;
        Ok(rowset(&rows, 2)?.iter().any(|row| known.iter().any(|entry| entry["service"] == row["service"]
            && entry["media"].as_str().and_then(|media| media.strip_prefix('~')) == row["media_id"].as_str())))
    }

    fn active_source(&self) -> Result<&CanonicalMediaSource> {
        self.active.as_ref().ok_or_else(|| failed("Image transfer has no acquired candidate"))
    }

    fn reserve_alias(&self, source: &CanonicalMediaSource, url: &str) -> Result<ImageAdmission> {
        let (identities, items) = self.source_rows(&[url.to_string()])?;
        if identities.iter().any(|row| row["repair_state"] == "operator_deleted")
            || self.removed_by_operator(&identities, source)?
        {
            return Ok(ImageAdmission::Deleted);
        }
        if let Some(admission) = item_admission(&items)? {
            return Ok(admission);
        }
        let different_source = |row: &Value| row["service"].as_str() != Some(source.service.as_str())
            || row["media_id"].as_str() != Some(source.media_id.as_str());
        let aliases = self.store.query("SELECT service, media_id FROM media_source_alias
            WHERE source_url IN array::concat([string::slice($url_g, 1)], [$url]);",
            json!({"url":url,"url_g":guard(url)})).map_err(failed)?;
        if rowset(&aliases, 0)?.iter().any(different_source)
            || identities.iter().any(|row| different_source(row) && (row["library_item_id"].is_string()
                || row["active_job_id"].is_string())) {
            return Ok(ImageAdmission::Existing);
        }
        let key = format!("{}__{url}", record_key(source));
        let body = format!("{OWNED_IMAGE}
            UPSERT type::record('media_source_alias',$alias_key) SET service=$service, media_id=$media_id,
                source_url=$url, created_at_ms=created_at_ms ?? $now RETURN NONE;");
        self.mutate(&body, json!({"source_id":record_key(source),"alias_key":key,
            "service":source.service,"media_id":source.media_id,"url":url}))?;
        Ok(ImageAdmission::Acquire)
    }

    fn record_member(&self, source: &CanonicalMediaSource, page_url: &str, item_id: &Value, state: &str) -> Result<()> {
        let Some(subscription) = &self.subscription_id else { return Ok(()); };
        let mut vars = self.member_variables(source, page_url, subscription);
        vars["item_id"] = item_id.clone();
        vars["state"] = json!(state);
        vars["source_id"] = json!(record_key(source));
        let body = format!("LET $identity = type::record('media_source_identity',$source_id);
            IF ($identity.service ?? '') = '' {{
                CREATE $identity SET service=$service,media_id=$media_id,canonical_url=$source_url,
                    library_item_id=$item_id,repair_state=IF $state='operator_deleted' {{ 'operator_deleted' }} ELSE {{ 'ready' }},
                    created_at_ms=$now,updated_at_ms=$now RETURN NONE;
            }};
            {RECORD_DISCOVERY}
            UPDATE type::record('provider_subscription_item',$member_id) SET state=$state,
                library_item_id=$item_id, materialized_at_ms=materialized_at_ms ?? $now, updated_at_ms=$now RETURN NONE;");
        self.mutate(&body, vars)
    }

    fn member_variables(&self, source: &CanonicalMediaSource, page_url: &str, subscription: &str) -> Value {
        let source_kind = match source.service.as_str() {
            "instagram" | "tiktok" => "profile_page",
            _ if page_url.contains("/playlist") || page_url.contains("list=") => "playlist",
            _ if page_url.trim_end_matches('/').ends_with("/shorts") => "shorts_page",
            _ if page_url.trim_end_matches('/').ends_with("/videos") => "videos_page",
            _ if page_url == source.canonical_url => "direct_video",
            _ => "channel_page",
        };
        json!({"service":source.service,"media_id":source.media_id,"source_url":source.canonical_url,
            "subscription_id":subscription,"page_url":page_url,"source_kind":source_kind,
            "member_id":format!("{}__{subscription}__{}",source.service,source.media_id),
            "membership_id":format!("{}__{subscription}",record_key(source))})
    }
}

fn item_admission(items: &[Value]) -> Result<Option<ImageAdmission>> {
    let ids = items.iter().filter_map(|row| row["vv_id"].as_str()).collect::<HashSet<_>>();
    if ids.len() > 1 {
        return Err(failed("Image variants resolve to different canonical library items"));
    }
    if items.iter().any(|row| matches!(row["file_status"].as_str(), Some("operator_deleted" | "delete_pending"))) {
        return Ok(Some(ImageAdmission::Deleted));
    }
    Ok((!ids.is_empty()).then_some(ImageAdmission::Existing))
}

impl ImageAcquisition for Acquisition<'_> {
    fn request_origin(&self) -> Option<Origin> {
        // WP-0367 (lead ruling R6): for a Sourcebook job the port, not the worker origin, decides.
        if self.sb_source_id.is_some() { return None; }
        self.origin.clone()
    }

    fn admit_candidate(&mut self, page_url: &str, urls: &[String]) -> Result<ImageAdmission> {
        if self.active.is_some() || urls.is_empty() || urls.len() > 128 {
            return Err(failed("Image claim requires one to 128 variants and no unsettled candidate"));
        }
        let _order = self.engine_write();
        let _guard = self.store.writes.lock().map_err(|_| failed("Trial writer lock was poisoned"))?;
        let (identities, items) = self.source_rows(urls)?;
        let known = identities.iter().find(|row| row["library_item_id"].as_str().is_some())
            .or_else(|| identities.first());
        let source = canonical(known.and_then(|row| row["canonical_url"].as_str()).unwrap_or(&urls[0]))?;
        if let Some(admission) = item_admission(&items)? {
            if let Some(item_id) = items.iter().find_map(|row| row.get("vv_id").filter(|id| id.is_string())) {
                self.last_item_id = item_id.as_str().map(str::to_owned);
                self.record_member(&source, page_url, item_id,
                    if admission == ImageAdmission::Deleted { "operator_deleted" } else { "materialized" })?;
            }
            return Ok(admission);
        }
        if identities.iter().any(|row| row["repair_state"] == "operator_deleted")
            || self.removed_by_operator(&identities, &source)?
        {
            return Ok(ImageAdmission::Deleted);
        }
        if identities.iter().any(|row| row["library_item_id"].as_str().is_some()
            || row["active_job_id"].as_str().is_some_and(|owner| owner != self.job_id)) {
            return Ok(ImageAdmission::Existing);
        }
        let mut vars = self.subscription_id.as_ref().map_or_else(|| json!({}), |subscription| {
            self.member_variables(&source, page_url, subscription)
        });
        vars["source_id"] = json!(record_key(&source));
        vars["source_url"] = json!(source.canonical_url);
        vars["service"] = json!(source.service);
        vars["media_id"] = json!(source.media_id);
        vars["subscription_id"] = json!(self.subscription_id);
        let body = format!("
            LET $identity = type::record('media_source_identity',$source_id);
            LET $owner = $identity.active_job_id ?? NULL;
            IF ($owner != NULL AND $owner != $job_id AND (type::record('job',$owner).status ?? '') IN ['queued','running'])
                OR ($identity.library_item_id ?? '') != ''
                OR $identity.repair_state = 'operator_deleted' {{ THROW 'image candidate already has a canonical owner'; }};
            UPSERT $identity SET service=$service,media_id=$media_id,canonical_url=$source_url,
                active_job_id=$job_id,trial_image_claim_token=$claim_token,repair_state='downloading',
                created_at_ms=created_at_ms ?? $now,updated_at_ms=$now RETURN NONE;
            {RECORD_DISCOVERY}");
        self.mutate(&body, vars)?;
        self.active = Some(source);
        for url in urls {
            let admission = self.reserve_alias(self.active_source()?, url)?;
            if admission != ImageAdmission::Acquire { return Ok(admission); }
        }
        Ok(ImageAdmission::Acquire)
    }

    fn admit_variant(&mut self, url: &str) -> Result<ImageAdmission> {
        let _order = self.engine_write();
        let _guard = self.store.writes.lock().map_err(|_| failed("Trial writer lock was poisoned"))?;
        self.reserve_alias(self.active_source()?, url)
    }

    fn before_write(&mut self, url: &str) -> Result<()> {
        match self.admit_variant(url)? {
            ImageAdmission::Acquire => Ok(()),
            ImageAdmission::Existing => Err(failed("Image variant is owned by another transfer")),
            ImageAdmission::Deleted => Err(failed("operator_deleted: image was suppressed before file write")),
        }
    }

    fn finalize(&mut self, page_url: &str, url: &str, urls: &[String], path: &Path) -> Result<()> {
        let guard = PhysicalOutputGuard::acquire(path)?;
        self.finalize_guarded(page_url, url, urls, path, &guard)
    }

    fn finalize_guarded(&mut self, _page_url: &str, url: &str, _urls: &[String], path: &Path, _guard: &PhysicalOutputGuard) -> Result<()> {
        self.before_write(url)?;
        if self.sb_source_id.is_some() && self.second_find_at(path)? { return Ok(()); }
        let source = self.active_source()?;
        let path = path.canonicalize()?;
        if !path.starts_with(&self.output) && !self.in_store(&path) {
            return Err(failed("Image output escaped the disposable job directory"));
        }
        let paths = self.metadata.clone().unwrap_or_else(|| AppPaths::new(self.output.join("trial_metadata")));
        let item = library::prepare_media_item(&paths, &path, "url_direct", &source.canonical_url, None)?;
        let origin = if self.subscription_id.is_some() { "subscription" } else { "single" };
        let mut media = serde_json::to_value(&item)?;
        media.as_object_mut().ok_or_else(|| failed("Image library data was invalid"))?.remove("id");
        media["vv_id"] = json!(item.id);
        media["origin"] = json!("voxvulgi_download");
        let member_id = self.subscription_id.as_ref().map(|subscription| format!("{}__{subscription}__{}",source.service,source.media_id));
        let body = format!("{OWNED_IMAGE}
            LET $existing = SELECT id FROM library_item WHERE media_path.?.lowercase() = string::lowercase($path)
                AND media_path = $path LIMIT 1;
            IF array::len($existing) != 0 {{ THROW 'image output already has a canonical owner'; }};
            CREATE type::record('library_item',$item_id) CONTENT $item RETURN NONE;
            CREATE type::record('ingest_provenance',$item_id) CONTENT $provenance RETURN NONE;
            CREATE type::record('library_download_lineage',$item_id) CONTENT $lineage RETURN NONE;
            UPDATE $identity SET library_item_id=$item_id,active_job_id=NULL,trial_image_claim_token=NONE,
                repair_state='ready',last_failed_url=NULL,last_error=NULL,updated_at_ms=$now RETURN NONE;
            IF $member_id != NONE AND $member_id != NULL {{
                UPDATE type::record('provider_subscription_item',$member_id) SET state='materialized',
                    library_item_id=$item_id,materialized_at_ms=$now,updated_at_ms=$now RETURN NONE;
            }};");
        let _order = self.engine_write();
        let _guard = self.store.writes.lock().map_err(|_| failed("Trial writer lock was poisoned"))?;
        self.mutate(&body, json!({"item_id":item.id,"source_id":record_key(source),"path":item.media_path,
            "member_id":member_id,"item":media,
            "provenance":{"item_id":item.id,"provider":"image_archive","source_url":source.canonical_url,
                "rights_note":"unspecified","attested_at_ms":item.created_at_ms,"created_at_ms":item.created_at_ms},
            "lineage":{"item_id":item.id,"source_job_id":self.job_id,"source_job_attempt_no":self.attempt,
                "source_batch_id":self.batch_id,"source_subscription_id":self.subscription_id,"service":source.service,
                "origin_kind":origin,"work_track":"image_archive","item_created_at_ms":item.created_at_ms,
                "recorded_at_ms":now_ms()}}))?;
        self.active = None;
        self.last_item_id = Some(item.id);
        Ok(())
    }

    fn cleanup_failed_output(&self, path: &Path) -> Result<bool> {
        let canonical = path.canonicalize()?;
        // WP-0367: the store keeps every hash-named file.
        if self.sb_source_id.is_some() && self.in_store(&canonical) { return Ok(false); }
        if !canonical.starts_with(&self.output) { return Ok(false); }
        // The import-path index narrows the lookup; the exact path then decides, as before.
        let result = self.store.query("SELECT id FROM library_item WHERE media_path.?.lowercase() = string::lowercase($path)
            AND media_path = $path LIMIT 1;",
            json!({"path":canonical.to_string_lossy()})).map_err(failed)?;
        Ok(rowset(&result, 0)?.is_empty())
    }

    fn abort(&mut self) -> Result<()> {
        let Some(source) = self.active.as_ref() else { return Ok(()); };
        let _order = self.engine_write();
        let _guard = self.store.writes.lock().map_err(|_| failed("Trial writer lock was poisoned"))?;
        self.store.query("UPDATE type::record('media_source_identity',$id)
            SET active_job_id=NULL,trial_image_claim_token=NONE,
                repair_state=IF repair_state='operator_deleted' { repair_state } ELSE { 'ready' },updated_at_ms=$now
            WHERE active_job_id=$job_id AND trial_image_claim_token=$claim_token RETURN NONE;",
            json!({"id":record_key(source),"now":now_ms(),"job_id":self.job_id,"claim_token":self.claim_token})).map_err(failed)?;
        self.active = None;
        Ok(())
    }

    fn pending_retries(&self) -> Result<Vec<ImageMemberRetry>> {
        let result = self.store.query("SELECT candidate_key, page_url, urls_json, verified_url, retry_number, not_before_ms, reason
            FROM image_member_retry WHERE job_id=$job_id AND (attempt_no ?? $attempt)=$attempt ORDER BY not_before_ms,candidate_key;",
            json!({"job_id":self.job_id,"attempt":self.attempt})).map_err(failed)?;
        rowset(&result, 0)?.iter().map(|row| {
            let text = |key: &str| row[key].as_str().ok_or_else(|| failed("Image retry data was invalid"));
            Ok(ImageMemberRetry {
                key: text("candidate_key")?.to_owned(), page_url: text("page_url")?.to_owned(),
                urls: serde_json::from_str(text("urls_json")?)?, verified_url: text("verified_url")?.to_owned(),
                number: row["retry_number"].as_u64().filter(|n| (1..=2).contains(n))
                    .ok_or_else(|| failed("Image retry number was invalid"))? as u8,
                not_before_ms: row["not_before_ms"].as_i64().ok_or_else(|| failed("Image retry deadline was invalid"))?,
                reason: text("reason")?.to_owned(),
            })
        }).collect()
    }

    fn save_retry(&self, retry: &ImageMemberRetry) -> Result<()> {
        let _order = self.engine_write();
        let _guard = self.store.writes.lock().map_err(|_| failed("Trial writer lock was poisoned"))?;
        self.mutate("
            LET $row = type::record('image_member_retry',$retry_key);
            IF ($row.retry_number ?? 0) < $retry_number AND ($row.attempt_no ?? $attempt)=$attempt {
                UPSERT $row SET job_id=$job_id,attempt_no=$attempt,candidate_key=$candidate_key,page_url=$page_url,
                    urls_json=$urls_json,verified_url=$verified_url,retry_number=$retry_number,
                    not_before_ms=$not_before_ms,reason=$reason RETURN NONE;
            };", json!({"retry_key":format!("{}__{}",self.job_id,retry.key),"candidate_key":retry.key,
            "page_url":retry.page_url,"urls_json":serde_json::to_string(&retry.urls)?,"verified_url":retry.verified_url,
            "retry_number":retry.number,"not_before_ms":retry.not_before_ms,"reason":retry.reason}))
    }

    fn show_retry(&self, retry: &ImageMemberRetry) -> Result<()> {
        let _order = self.engine_write();
        let _guard = self.store.writes.lock().map_err(|_| failed("Trial writer lock was poisoned"))?;
        let message = format!("[media-retry:{}:{}:2] {}", retry.not_before_ms, retry.number, retry.reason);
        self.mutate("UPDATE type::record('job',$job_id) SET error=$message RETURN NONE;", json!({"message":message}))
    }

    fn finish_retry(&self, key: &str) -> Result<()> {
        let _order = self.engine_write();
        let _guard = self.store.writes.lock().map_err(|_| failed("Trial writer lock was poisoned"))?;
        self.mutate("DELETE type::record('image_member_retry',$key) WHERE (attempt_no ?? $attempt)=$attempt RETURN NONE;
            UPDATE type::record('job',$job_id) SET error=NULL WHERE string::starts_with(error ?? '', '[media-retry:') RETURN NONE;",
            json!({"key":format!("{}__{key}",self.job_id)}))
    }

    fn retry_allowed(&self) -> Result<bool> {
        let result = self.store.query("RETURN (meta:trial_worker_paused.value ?? '0') != '1';", json!({})).map_err(failed)?;
        result.first().and_then(Value::as_bool).ok_or_else(|| failed("Trial image retry pause state was invalid"))
    }

    fn fetch_port(&self) -> Option<Arc<dyn FetchPort>> {
        self.sb_source_id.as_ref()?;
        Some(self.sourcebook.as_ref().map_or_else(|| Arc::new(Unavailable) as Arc<dyn FetchPort>, |ports| ports.fetch.clone()))
    }

    fn job_key(&self) -> String {
        self.job_id.to_owned()
    }

    fn fetch_job_start(&mut self) -> Result<Option<FetchStop>> {
        let Some(ports) = &self.sourcebook else { return Ok(None) };
        if let Some(sentence) = &self.sb_refusal {
            return Ok(Some(FetchStop { reason: StopReason::Failed, host: String::new(), wake_at_ms: None, rule: None, sentence: sentence.clone() }));
        }
        Ok(ports.capture.ready().err())
    }

    /// WP-0367 (decisions capture-sequence, registration): S1 to S5 by the capture port, S6 this
    /// engine's own transaction, then S7 and S8 (settle) or the refusal.
    fn capture_picture(&mut self, page_url: &str, picture_url: &str, urls: &[String], bytes: &[u8], digest: &str, ext: &str) -> Result<Option<CaptureOutcome>> {
        if self.sb_source_id.is_none() { return Ok(None); }
        let Some(ports) = self.sourcebook.clone() else {
            let Err(FetchFailure::Stop(stop)) = Unavailable.job_start(self.job_id, &|| false) else { return Err(failed("Sourcebook fetching is not available")) };
            return Ok(Some(CaptureOutcome::Stop(stop)));
        };
        let (source_id, source_url) = (self.sb_source_id.clone().unwrap_or_default(), self.source_url.clone().unwrap_or_default());
        let (subject, event) = (self.subject_id.clone(), self.event_id.clone());
        let input = CaptureInput { subject_id: subject.as_deref(), event_id: event.as_deref(), job_id: self.job_id, source_id: &source_id, source_url: &source_url, page_link: page_url,
            picture_link: picture_url, bytes, scrape_id: digest, type_hint: ext.trim_start_matches('.') };
        let capture = &ports.capture;
        let not_saved = |sentence: String| Some(CaptureOutcome::Stop(FetchStop { reason: StopReason::NotSaved, host: String::new(), wake_at_ms: None, rule: None, sentence }));
        Ok(match capture.place(&input).map_err(failed)? {
            Captured::Placed { path, save_id } => {
                let guard = PhysicalOutputGuard::acquire(&path)?;
                match self.finalize_guarded(page_url, picture_url, urls, &path, &guard) {
                    Ok(()) => {
                        capture.observe(CaptureStep::EngineCommitted);
                        let item = self.last_item_id.clone().unwrap_or_default();
                        capture.settle(&input, &save_id, &item).map_or_else(not_saved, |()| Some(CaptureOutcome::Stored { path }))
                    }
                    Err(error) => {
                        capture.observe(CaptureStep::EngineRefused);
                        let text = match error { EngineError::InstallFailed(text) => text, other => other.to_string() };
                        let removed = text.contains(REMOVED) || text.contains("operator_deleted");
                        let (reason, why) = if removed { (SkipReason::RemovedByOperator, REMOVED.to_owned()) } else { (SkipReason::NotRegistered, text) };
                        let sentence = if removed { "The operator removed this picture from the library; it is not registered again.".to_owned() }
                            else { format!("not registered: {why}") };
                        capture.refused(&input, &save_id, &why).map_or_else(not_saved, |()| Some(CaptureOutcome::Skipped { reason, sentence }))
                    }
                }
            }
            Captured::SecondFind { item_id } => {
                self.link_item(&item_id)?;
                Some(CaptureOutcome::SecondFind)
            }
            Captured::Skipped { reason, sentence } => Some(CaptureOutcome::Skipped { reason, sentence }),
            Captured::Stopped(stop) => Some(CaptureOutcome::Stop(stop)),
        })
    }

    fn fetch_job_end(&mut self, _stop: Option<&FetchStop>) -> Result<()> {
        match &self.sourcebook {
            Some(ports) => ports.capture.job_end(self.job_id).map_err(failed),
            None => Ok(()),
        }
    }
}
