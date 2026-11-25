use crate::library::{canonical_media_source, classify_direct_download_execution};
use crate::paths::AppPaths;
use crate::surreal_copy_destination::copied_destination_binding;
use crate::surreal_trial::SurrealTrial;
use crate::provider_retry_rules::{classify_failure, ProviderFailure};
use crate::surreal_trial_work_store::{bounded_reason, now_ms, result_rows, ProviderOutcome, TrialWork};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use url::Url;
use uuid::Uuid;

pub(crate) type ProviderEntry = (String, Option<String>, Option<i64>);

/// What a finished subscription refresh reports in its `subscription_index.json` receipt.
struct IndexReceiptCounts {
    source_title: Option<String>,
    discovered: usize,
    resolved_dates: usize,
    held_items: Vec<crate::jobs::HeldIndexItem>,
}
pub(crate) const INSTAGRAM_DISCOVERY: &str = "instagram_single_discovery_v1";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Provider {
    Youtube,
    Instagram,
    Tiktok,
}

impl Provider {
    pub(crate) const ALL: [Self; 3] = [Self::Youtube, Self::Instagram, Self::Tiktok];

    pub(crate) fn parse(value: &str) -> Result<Self, String> {
        Self::ALL.into_iter().find(|provider| provider.name() == value)
            .ok_or_else(|| "Choose youtube, instagram or tiktok".into())
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Youtube => "youtube",
            Self::Instagram => "instagram",
            Self::Tiktok => "tiktok",
        }
    }

    pub(crate) fn refresh_kind(self) -> &'static str {
        match self {
            Self::Youtube => "youtube_subscription_refresh_v1",
            Self::Instagram => "instagram_subscription_refresh_v1",
            Self::Tiktok => "tiktok_subscription_refresh_v1",
        }
    }

    pub(crate) fn table(self) -> &'static str {
        match self {
            Self::Youtube => "youtube_subscription",
            Self::Instagram => "instagram_subscription",
            Self::Tiktok => "tiktok_subscription",
        }
    }

    pub(crate) fn adapter(self) -> &'static str {
        match self {
            Self::Youtube => "youtube_yt_dlp_v1",
            Self::Instagram => "instagram_instaloader",
            Self::Tiktok => "tiktok_yt_dlp_v1",
        }
    }

    fn public_url(self, raw: &str) -> Result<Url, String> {
        let url = Url::parse(raw.trim()).map_err(|_| "Invalid provider URL")?;
        let correct_host = match (self, url.host_str()) {
            (Self::Youtube, Some("www.youtube.com" | "youtube.com" | "m.youtube.com" | "youtu.be")) |
            (Self::Instagram, Some("www.instagram.com" | "instagram.com")) |
            (Self::Tiktok, Some("www.tiktok.com" | "tiktok.com" | "m.tiktok.com")) => true,
            _ => false,
        };
        if raw.len() > 2048 || !correct_host || url.scheme() != "https"
            || url.port().is_some() || !url.username().is_empty() || url.password().is_some()
        {
            return Err("Provide a public HTTPS URL on the selected provider".into());
        }
        Ok(url)
    }

    pub(crate) fn subscription_url(self, raw: &str) -> Result<String, String> {
        let mut url = self.public_url(raw)?;
        let path = url.path().trim_end_matches('/');
        let route: Vec<_> = path.trim_start_matches('/').split('/').collect();
        let valid_segment = |part: &str| {
            !part.is_empty() && part.bytes().all(|ch| ch.is_ascii_alphanumeric() || b"_.-".contains(&ch))
        };
        let scoped = match (self, route.as_slice()) {
            (Self::Youtube, ["playlist"]) => {
                let list = url.query_pairs().find_map(|(key, value)| (key == "list").then(|| value.into_owned()))
                    .filter(|value| valid_segment(value)).ok_or("Provide the exact YouTube playlist ID")?;
                return Ok(format!("https://www.youtube.com/playlist?list={list}"));
            }
            (Self::Youtube, [handle, "videos" | "shorts"]) => {
                handle.strip_prefix('@').is_some_and(valid_segment)
            }
            (Self::Youtube, ["channel" | "c" | "user", id, "videos" | "shorts"]) => valid_segment(id),
            (Self::Instagram, [handle]) => valid_segment(handle)
                && !matches!(*handle, "p" | "reel" | "reels" | "tv" | "stories" | "explore" | "accounts"),
            (Self::Tiktok, [handle]) => handle.strip_prefix('@').is_some_and(valid_segment),
            _ => false,
        };
        if !scoped {
            return Err("Provide an exact playlist, channel section or provider profile".into());
        }
        let path = match self {
            Self::Youtube => path.to_owned(),
            Self::Instagram => format!("{}/", path.to_ascii_lowercase()),
            Self::Tiktok => path.to_ascii_lowercase(),
        };
        url.set_host(Some(match self {
            Self::Youtube => "www.youtube.com",
            Self::Instagram => "www.instagram.com",
            Self::Tiktok => "www.tiktok.com",
        })).map_err(|_| "Could not canonicalize subscription host")?;
        url.set_path(&path);
        url.set_fragment(None);
        url.set_query(None);
        Ok(url.into())
    }

    pub(crate) fn single_url(self, raw: &str) -> Result<String, String> {
        self.public_url(raw)?;
        let source = canonical_media_source(raw)
            .filter(|source| source.service == self.name())
            .filter(|source| (self == Self::Instagram && source.media_id.starts_with("story:"))
                || classify_direct_download_execution(&source.canonical_url, None)
                    .is_some_and(|kind| kind.origin_kind == "single"))
            .ok_or("Provide an exact public video or Instagram post")?;
        Ok(source.canonical_url)
    }
}

const ENQUEUE_PARENT: &str = r#"
BEGIN TRANSACTION;
IF $automatic AND (meta:surreal_desktop_dispatch_allowed.value != '1'
    OR string::lowercase(string::trim(meta:jobs_queue_paused.value ?? '0')) IN ['1','true']
    OR string::lowercase(string::trim(meta:jobs_recurring_paused.value ?? '0')) IN ['1','true']
    OR string::lowercase(string::trim(meta:trial_worker_paused.value ?? '0')) IN ['1','true']) {
    THROW 'Automatic refresh admission is paused';
};
IF $source_id != NULL {
    LET $source = type::record($source_table, $source_id);
    IF $new_source != NULL { CREATE $source CONTENT $new_source RETURN NONE; };
    IF $desktop_manual {
        UPDATE $source SET last_queued_at_ms=$now, updated_at_ms=$now RETURN NONE;
    };
    LET $enrollment = type::record('trial_provider_subscription', $enrollment_id);
    UPSERT $enrollment SET source_id=$source_id, provider=$provider, source_url=$url, auth_required=$auth_required,
        job_id=$id, due_at_ms=NULL, hold_reason=NULL,
        failures=failures ?? 0 RETURN NONE;
};
CREATE type::record('job', $id) CONTENT $job RETURN NONE;
CREATE type::record('trial_worker_ticket', $id)
    SET job_id=$id, attempt_no=1, enrolled_at_ms=$now,
        dispatch_queue=IF $youtube_plan != NULL { 'copied_refresh' } ELSE { 'standard' },
        legacy_youtube_refresh=$youtube_plan RETURN NONE;
IF $stamp_instagram {
    UPSERT meta:antibot_instagram_last_enum_dispatch_ms SET key='antibot_instagram_last_enum_dispatch_ms',
        value=<string>$now RETURN NONE;
};
COMMIT TRANSACTION;
"#;

const DESKTOP_SCHEDULE_STATE: &str = r#"
RETURN {
    worker_paused: string::lowercase(string::trim(meta:trial_worker_paused.value ?? '0')) IN ['1','true'],
    queue_paused: string::lowercase(string::trim(meta:jobs_queue_paused.value ?? '0')) IN ['1','true'],
    recurring_paused: string::lowercase(string::trim(meta:jobs_recurring_paused.value ?? '0')) IN ['1','true'],
    dispatch_allowed: meta:surreal_desktop_dispatch_allowed.value = '1',
    instagram_last: meta:antibot_instagram_last_enum_dispatch_ms.value ?? '0',
    instagram_interval: meta:antibot_instagram_recurring_min_interval_secs.value,
    youtube_batch: meta:antibot_update_all_batch_size.value
};
"#;

/// Only a refresh with a worker ticket of its attempt will ever run; `waits` marks one that waits
/// for its stopped, paused or deleted subscription.
const SKIPPED_ADDRESS: &str = "The saved address of this subscription cannot be checked. Edit the subscription.";
const SKIPPED_FOLDER: &str = "The saved output folder of this subscription cannot be used. Edit the subscription.";

const SCHEDULE_PENDING: &str = r#"
SELECT params_json, type::record('trial_worker_ticket', vv_id).dispatch_queue = 'subscription_held' AS waits
    FROM job WITH INDEX idx_vv_provider_refresh_pending
    WHERE type = $kind AND status IN ['queued','running']
        AND (status = 'running' OR type::record('trial_worker_ticket', vv_id).attempt_no = attempt_no);
"#;

const SCHEDULE_CANDIDATES: &str = r#"
SELECT *, last_queued_at_ms ?? 0 AS schedule_order
FROM {table}
WHERE active IN [1,true] AND (source_status ?? 'normal') != 'deleted' AND (stopped_at_ms ?? NULL) = NULL
    AND (next_allowed_refresh_at_ms ?? 0) <= $now
    -- A failed source is due at its own next try, not only once per interval.
    AND ($force OR (last_queued_at_ms ?? 0) = 0 OR (consecutive_failures ?? 0) > 0
         OR last_queued_at_ms <= $now - math::max([1, refresh_interval_minutes ?? 60]) * 60000)
    AND string::concat('~', <string>vv_id) NOT IN $pending
    AND ($group = NULL OR string::concat('~', <string>vv_id) IN $group)
ORDER BY schedule_order, updated_at_ms DESC, vv_id
LIMIT $page_size START $offset;
"#;

#[derive(Clone, Copy, PartialEq, Eq)]
enum RefreshAdmission {
    Trial,
    DesktopManual,
    DesktopAutomatic,
    DesktopBulk,
}

impl SurrealTrial {
    pub(crate) fn prepare_trial_providers(&self) -> Result<(), String> {
        self.prepare_legacy_youtube_refresh_functions()?;
        self.query(
            "DEFINE TABLE IF NOT EXISTS trial_provider_subscription SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS instagram_subscription SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS tiktok_subscription SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS youtube_subscription SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS provider_subscription_item SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS youtube_subscription_archive_member SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS media_provider_metadata SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS media_provider_metadata_observation SCHEMALESS;
             DEFINE INDEX IF NOT EXISTS idx_vv_provider_refresh_pending ON job FIELDS type,status;
             DEFINE INDEX IF NOT EXISTS idx_vv_provider_metadata_source
                ON media_provider_metadata FIELDS service,media_id;
             DEFINE INDEX IF NOT EXISTS idx_vv_provider_metadata_observation_source
                ON media_provider_metadata_observation FIELDS service,media_id CONCURRENTLY;",
            json!({}),
        )?;
        Ok(())
    }

    pub(crate) fn enroll_provider_refresh(&self, provider: Provider, raw: &str, auth_required: bool) -> Result<Value, String> {
        let url = provider.subscription_url(raw)?;
        let _guard = self.lock_trial_work()?;
        let rows = self.query(&format!(
            "SELECT * FROM {} WHERE source_url IN $urls LIMIT 2;
             SELECT * FROM trial_provider_subscription WHERE provider=$provider AND source_url=$url LIMIT 1;",
            provider.table()
        ), json!({"urls":[url,raw],"provider":provider.name(),"url":url}))?;
        let sources = result_rows(&rows, 0)?;
        if sources.len() > 1 {
            return Err("Multiple copied subscriptions match this source".into());
        }
        if let Some(source) = sources.first() {
            check_refresh_source(source, false, false)?;
        }
        if let Some(existing) = result_rows(&rows, 1)?.first() {
            if let Some(receipt) = self.active_provider_refresh(existing, auth_required)? {
                return Ok(receipt);
            }
        }
        let id = Uuid::new_v4().to_string();
        let source = sources.first();
        let source_id = source.and_then(|row| row["vv_id"].as_str()).unwrap_or(&id);
        let title = source.and_then(|row| row["title"].as_str()).unwrap_or(&url);
        let new_source = source.is_none().then(|| json!({
            "vv_id":source_id, "source_url":url, "title":title, "active":1, "use_browser_cookies":0,
            "refresh_interval_minutes":60, "created_at_ms":now_ms(), "updated_at_ms":now_ms(),
            "folder_map":""
        }));
        self.publish_provider_parent(provider, &url, title, Some(source_id), new_source, source, auth_required,
            RefreshAdmission::Trial, None, None, None)
    }

    pub fn desktop_enqueue_provider_subscription(
        &self, paths: &AppPaths, service: &str, subscription_id: &str, auth_required: bool,
    ) -> Result<Vec<crate::jobs::JobRow>, String> {
        let provider = Provider::parse(service)?;
        if auth_required && provider == Provider::Youtube {
            return Err("This sign-in option is for isolated Instagram and TikTok jobs".into());
        }
        let receipt = self.enroll_desktop_provider_refresh(paths, provider, subscription_id, auth_required)?;
        let job_id = receipt["job_id"].as_str().ok_or("Missing queued refresh ID")?;
        let jobs = self.desktop_jobs_by_exact_ids(std::iter::once(job_id))?;
        if jobs.len() != 1 {
            return Err("The native subscription refresh could not be read back".into());
        }
        Ok(jobs)
    }

    fn enroll_desktop_provider_refresh(
        &self, paths: &AppPaths, provider: Provider, subscription_id: &str, auth_required: bool,
    ) -> Result<Value, String> {
        if subscription_id.trim().is_empty() {
            return Err("Provide an exact subscription ID".into());
        }
        let _guard = self.lock_trial_work()?;
        let enrollment_id = format!("{}__{subscription_id}", provider.name());
        let rows = self.query(
            "SELECT * FROM ONLY type::record($table,$id);
             SELECT * FROM ONLY type::record('trial_provider_subscription',$enrollment);",
            json!({"table":provider.table(),"id":subscription_id,"enrollment":enrollment_id}),
        )?;
        let source = rows.first().filter(|source| source["vv_id"].as_str() == Some(subscription_id))
            .ok_or("Copied subscription was not found")?;
        check_refresh_source(source, provider == Provider::Youtube, true)?;
        let auth_required = auth_required || (provider != Provider::Youtube
            && (flag(&source["use_browser_cookies"]) || flag(&source["include_stories"])))
            || provider == Provider::Instagram
                && crate::jobs::surreal_subscription_cookie(paths, "instagram", subscription_id)
                    .map_err(|_| "Could not read the isolated Instagram subscription session")?.is_some();
        if let Some(existing) = rows.get(1).filter(|row| row.is_object()) {
            if let Some(receipt) = self.active_provider_refresh(existing, auth_required)? {
                return Ok(receipt);
            }
        }
        if provider == Provider::Youtube {
            let tickets = self.query(
                "SELECT job_id, legacy_youtube_refresh.manual_order ?? 2147483647 AS manual_order,
                     legacy_youtube_refresh.created_at_ms AS created
                 FROM trial_worker_ticket WITH INDEX idx_vv_worker_ticket_dispatch_queue
                WHERE dispatch_queue='copied_refresh'
                     AND <string>legacy_youtube_refresh.source_id=<string>$source
                     AND fn::vv_legacy_youtube_refresh_matches(legacy_youtube_refresh)
                     AND type::record('job',job_id).status IN ['queued','running']
                     AND type::record('job',job_id).attempt_no=attempt_no
                 ORDER BY manual_order, created, job_id LIMIT 1;",
                json!({"source":subscription_id}),
            )?;
            if let Some(ticket) = result_rows(&tickets, 0)?.first() {
                return Ok(json!({"status":"active","job_id":ticket["job_id"]}));
            }
        }
        if self.pending_provider_sources(provider)?.contains(subscription_id) {
            return Err("A copied refresh is already pending with different saved settings or sign-in requirements".into());
        }
        let raw = source["source_url"].as_str().ok_or("Missing subscription URL")?;
        let url = if provider == Provider::Youtube {
            crate::subscriptions::copied_youtube_refresh_url(raw).ok_or("Invalid saved YouTube subscription URL")?
        } else {
            provider.subscription_url(raw)?
        };
        let title = source["title"].as_str().unwrap_or(&url);
        let destination = if provider == Provider::Youtube {
            self.scheduled_youtube_destination(paths, source)?
        } else {
            None
        };
        self.publish_provider_parent(
            provider, &url, title, Some(subscription_id), None, Some(source), auth_required,
            RefreshAdmission::DesktopManual, destination.as_deref(), None, Some(paths),
        )
    }

    /// The same admission as the operator's check of one subscription.
    #[cfg(test)]
    pub(crate) fn enqueue_provider_refresh_for_test(&self, paths: &AppPaths, provider: Provider, id: &str) -> String {
        let receipt = self.enroll_desktop_provider_refresh(paths, provider, id, false).unwrap();
        receipt["job_id"].as_str().unwrap().to_owned()
    }

    fn active_provider_refresh(
        &self, enrollment: &Value, auth_required: bool,
    ) -> Result<Option<Value>, String> {
        // Its last job may have been removed from the job history since.
        let job = match self.inspect_job(enrollment["job_id"].as_str().ok_or("Missing refresh job")?) {
            Err(error) if error == "Job not found" => return Ok(None),
            job => job?,
        };
        if matches!(job["job"]["status"].as_str(), Some("queued" | "running")) {
            // A finished refresh never keeps a changed sign-in setting from being used.
            if enrollment["auth_required"].as_bool().unwrap_or(false) != auth_required {
                return Err("A check with the earlier sign-in setting is still queued or running".into());
            }
            return Ok(Some(json!({"status":"active","job_id":enrollment["job_id"]})));
        }
        Ok(None)
    }

    pub(crate) fn enroll_instagram_discovery(&self, url: &str, auth_required: bool) -> Result<Value, String> {
        let provider = Provider::Instagram;
        let url = provider.single_url(url)?;
        let _guard = self.lock_trial_work()?;
        let existing = self.query(
            "SELECT vv_id, status FROM job WHERE target_key=$key ORDER BY status LIMIT 10;",
            json!({"key":format!("{INSTAGRAM_DISCOVERY}:{url}")}),
        )?;
        if let Some(job) = result_rows(&existing, 0)?.iter().find(|job|
            matches!(job["status"].as_str(), Some("queued" | "running" | "succeeded"))) {
            return Ok(json!({"status":job["status"],"job_id":job["vv_id"]}));
        }
        self.publish_provider_parent(provider, &url, &url, None, None, None, auth_required,
            RefreshAdmission::Trial, None, None, None)
    }

    fn publish_provider_parent(&self, provider: Provider, url: &str, title: &str,
                               source_id: Option<&str>, new_source: Option<Value>,
                               copied_source: Option<&Value>, auth_required: bool,
                               admission: RefreshAdmission, youtube_destination: Option<&str>,
                               batch_id: Option<&str>, paths: Option<&AppPaths>) -> Result<Value, String> {
        let now = now_ms();
        let id = Uuid::new_v4().to_string();
        let (kind, lane) = if source_id.is_some() {
            (provider.refresh_kind(), "recurring")
        } else {
            (INSTAGRAM_DISCOVERY, "single")
        };
        let track = format!("{}_{lane}", provider.name());
        let capability = |key, fallback| copied_source.and_then(|source| source.get(key))
            .and_then(|value| value.as_bool().or_else(|| value.as_i64().map(|number| number != 0)))
            .unwrap_or(fallback);
        let mut params = json!({
            "url":url,"subscription_id":source_id,"title":title,
            "auth_required":auth_required,
            "include_posts":capability("include_posts",true),
            "include_reels":capability("include_reels",true),
            "include_stories":capability("include_stories",false)
        });
        let is_desktop_schedule = matches!(admission, RefreshAdmission::DesktopAutomatic | RefreshAdmission::DesktopBulk);
        let youtube_source = copied_source.filter(|_| paths.is_some() && provider == Provider::Youtube);
        if let Some(source) = youtube_source {
            params["source_page_url"] = source["source_url"].clone();
            params["source_display_name"] = json!(title);
            params["preset_id"] = source["preset_id"].clone();
            params["output_dir"] = json!(youtube_destination);
        } else if let Some((paths, id)) = paths.zip(source_id).filter(|_| provider == Provider::Instagram) {
            if crate::jobs::surreal_subscription_cookie(paths, "instagram", id)
                .map_err(|_| "Could not read the isolated Instagram subscription session")?.is_some()
            {
                params["auth_required"] = json!(true);
                params["use_subscription_session"] = json!(true);
            }
        }
        let job = json!({
            "vv_id":id, "type":kind, "track":track, "lane":lane, "status":"queued",
            "progress":0.0, "attempt_no":1, "created_at_ms":now, "target_title":title,
            "target_key":format!("{kind}:{url}"), "logs_path":format!("logs/jobs/{id}.jsonl"),
            "batch_id":batch_id,"params_json":params.to_string(),
        });
        let youtube_plan = youtube_source.map(|source| self.desktop_scheduled_youtube_plan(
            paths.ok_or("Scheduled refresh has no isolated profile")?, &job, source,
            admission == RefreshAdmission::DesktopManual))
            .transpose()?;
        self.query(ENQUEUE_PARENT, json!({
            "id":id, "job":job, "now":now, "provider":provider.name(), "source_table":provider.table(),
            "source_id":source_id, "new_source":new_source, "url":url, "auth_required":params["auth_required"],
            "enrollment_id":source_id.map(|id| format!("{}__{id}",provider.name())),
            "desktop_manual":admission != RefreshAdmission::Trial,
            "automatic":admission == RefreshAdmission::DesktopAutomatic,
            "youtube_plan":youtube_plan,
            "stamp_instagram":is_desktop_schedule && provider == Provider::Instagram,
        }))?;
        Ok(json!({"status":"queued","job_id":id,"source_id":source_id,"source_url":url}))
    }

    pub(crate) fn queue_due_provider_refresh(
        &self, provider: Provider, desktop: Option<&AppPaths>,
    ) -> Result<(), String> {
        if let Some(paths) = desktop {
            self.admit_scheduled_provider_refreshes(paths, provider, false, None, RefreshAdmission::DesktopAutomatic)?;
            return Ok(());
        }
        let _guard = self.lock_trial_work()?;
        if self.trial_worker_is_paused()? { return Ok(()); }
        let due = self.query(
            "SELECT source_id, source_url, auth_required FROM trial_provider_subscription
             WHERE provider=$provider AND due_at_ms != NULL
                AND due_at_ms <= $now ORDER BY due_at_ms LIMIT 1;",
            json!({"provider":provider.name(),"now":now_ms()}),
        )?;
        if let Some(row) = result_rows(&due, 0)?.first() {
            let id = row["source_id"].as_str().ok_or("Missing enrolled source ID")?;
            let url = row["source_url"].as_str().ok_or("Missing enrolled source URL")?;
            let source = self.query("SELECT * FROM ONLY type::record($table,$id);",
                json!({"table":provider.table(),"id":id}))?;
            let source = source.first().ok_or("Missing enrolled source")?;
            if (source["active"] == 1 || source["active"] == true)
                && source["source_status"] != "deleted"
                && source["use_browser_cookies"] != 1 && source["use_browser_cookies"] != true {
                self.publish_provider_parent(provider, url, source["title"].as_str().unwrap_or(url),
                    Some(id), None, Some(source), row["auth_required"].as_bool().unwrap_or(false),
                    RefreshAdmission::Trial, None, None, None)?;
            }
        }
        Ok(())
    }

    pub fn desktop_enqueue_provider_subscriptions(
        &self, paths: &AppPaths, service: &str, force: bool, group_id: Option<&str>,
    ) -> Result<Vec<crate::jobs::JobRow>, String> {
        let provider = Provider::parse(service)?;
        if group_id.is_some() && provider != Provider::Youtube {
            return Err("Subscription groups are supported only for YouTube".into());
        }
        let ids = self.admit_scheduled_provider_refreshes(paths, provider, force, group_id, RefreshAdmission::DesktopBulk)?;
        self.desktop_jobs_by_exact_ids(ids.iter().map(String::as_str))
    }

    fn pending_provider_sources(&self, provider: Provider) -> Result<HashSet<String>, String> {
        Ok(self.pending_provider_refreshes(provider)?.into_iter().map(|(id, _)| id).collect())
    }

    /// The subscriptions with a pending refresh, and whether it waits for its subscription.
    fn pending_provider_refreshes(&self, provider: Provider) -> Result<Vec<(String, bool)>, String> {
        let rows = self.query(SCHEDULE_PENDING, json!({"kind":provider.refresh_kind()}))?;
        Ok(result_rows(&rows, 0)?.iter().filter_map(|row| {
            let params: Value = serde_json::from_str(row["params_json"].as_str()?).ok()?;
            Some((params["subscription_id"].as_str()?.to_owned(), row["waits"] == true))
        }).collect())
    }

    /// Queues a check with the current settings of an edited subscription.
    pub(crate) fn requeue_youtube_refresh(&self, paths: &AppPaths, id: &str, manual: bool) -> Result<(), String> {
        let _guard = self.lock_trial_work()?;
        let rows = self.query("SELECT * FROM ONLY type::record('youtube_subscription',$id);", json!({"id":id}))?;
        let source = rows.first().filter(|source| source["vv_id"].as_str() == Some(id)).ok_or("the subscription no longer exists")?;
        check_refresh_source(source, manual, true)?;
        if self.pending_provider_sources(Provider::Youtube)?.contains(id) {
            return Ok(());
        }
        let raw = source["source_url"].as_str().ok_or("missing subscription URL")?;
        let url = crate::subscriptions::copied_youtube_refresh_url(raw).ok_or("the subscription URL is invalid")?;
        let destination = self.scheduled_youtube_destination(paths, source)?;
        let title = source["title"].as_str().unwrap_or(&url).to_owned();
        self.publish_provider_parent(
            Provider::Youtube, &url, &title, Some(id), None, Some(source), false,
            if manual { RefreshAdmission::DesktopManual } else { RefreshAdmission::DesktopBulk },
            destination.as_deref(), None, Some(paths),
        ).map(|_| ())
    }

    fn admit_scheduled_provider_refreshes(
        &self, paths: &AppPaths, provider: Provider, force: bool, group_id: Option<&str>,
        admission: RefreshAdmission,
    ) -> Result<Vec<String>, String> {
        let _guard = self.lock_trial_work()?;
        let state = self.query(DESKTOP_SCHEDULE_STATE, json!({}))?;
        let state = state.first().ok_or("Missing subscription scheduling state")?;
        if state["worker_paused"] == true || (admission == RefreshAdmission::DesktopAutomatic
            && (state["dispatch_allowed"] != true || state["queue_paused"] == true || state["recurring_paused"] == true))
            || (provider != Provider::Youtube && state["queue_paused"] == true)
        {
            return Ok(Vec::new());
        }
        let now = now_ms();
        if provider == Provider::Instagram {
            let last_dispatch = saved_number(&state["instagram_last"]).unwrap_or(0);
            let interval = saved_number(&state["instagram_interval"]).unwrap_or(900).clamp(0, 86400);
            if last_dispatch > 0 && now.saturating_sub(last_dispatch) < interval * 1000 {
                return Ok(Vec::new());
            }
        }
        let group_ids = if let Some(group) = group_id {
            let rows = self.query(
                "SELECT VALUE <string>subscription_id FROM youtube_subscription_group_member
                 WHERE <string>group_id=string::slice($group,1);",
                json!({"group":format!("~{group}")}),
            )?;
            Some(result_rows(&rows, 0)?.iter().filter_map(Value::as_str).map(|id| format!("~{id}"))
                .collect::<HashSet<_>>())
        } else { None };
        let pending = self.pending_provider_refreshes(provider)?;
        // Instagram sources are listed one at a time; one that waits for its own subscription
        // does not hold the lane.
        if provider == Provider::Instagram && pending.iter().any(|(_, waits)| !waits) {
            return Ok(Vec::new());
        }
        let limit = match (provider, admission, force) {
            (Provider::Youtube, RefreshAdmission::DesktopBulk, false) => usize::MAX,
            (Provider::Youtube, RefreshAdmission::DesktopBulk, true) => {
                saved_number(&state["youtube_batch"]).unwrap_or(25).clamp(1, 5000) as usize
            }
            _ => 1,
        };
        let sql = SCHEDULE_CANDIDATES.replace("{table}", provider.table());
        let pending = pending.into_iter().map(|(id, _)| format!("~{id}")).collect::<Vec<_>>();
        const PAGE_SIZE: usize = 64;
        let mut candidates = Vec::new();
        let mut offset = 0;
        let mut rejected = 0;
        while candidates.len() < limit {
            let rows = self.query(&sql, json!({"now":now,"force":force,"pending":pending,"group":group_ids,
                "page_size":PAGE_SIZE,"offset":offset}))?;
            let page = result_rows(&rows, 0)?;
            for source in page {
                if !scheduled_source_due(source, now, force) { continue; }
                if source["vv_id"].as_str().is_none() { continue; }
                let Some(raw) = source["source_url"].as_str() else {
                    self.state_skipped_source(provider.table(), source, now, SKIPPED_ADDRESS)?;
                    continue;
                };
                let url = if provider == Provider::Youtube {
                    crate::subscriptions::copied_youtube_refresh_url(raw)
                } else {
                    provider.subscription_url(raw).ok()
                };
                let Some(url) = url else {
                    self.state_skipped_source(provider.table(), source, now, SKIPPED_ADDRESS)?;
                    continue;
                };
                let destination = if provider == Provider::Youtube {
                    match self.scheduled_youtube_destination(paths, source) {
                        Ok(destination) => destination,
                        Err(_) => {
                            self.state_skipped_source(provider.table(), source, now, SKIPPED_FOLDER)?;
                            rejected += 1;
                            continue;
                        }
                    }
                } else {
                    None
                };
                candidates.push((source.clone(), url, destination));
                if candidates.len() == limit { break; }
            }
            if page.len() < PAGE_SIZE { break; }
            offset += PAGE_SIZE;
        }
        if provider == Provider::Youtube {
            candidates.sort_by_key(|(_, url, _)| Url::parse(url).is_ok_and(|url| url.path() == "/playlist"));
        }
        let batch = (provider == Provider::Youtube).then(|| Uuid::new_v4().to_string());
        let mut ids = Vec::with_capacity(candidates.len());
        for (source, url, destination) in candidates {
            let id = source["vv_id"].as_str().ok_or("Missing scheduled subscription ID")?;
            let title = source["title"].as_str().unwrap_or(&url);
            let auth_required = provider != Provider::Youtube && (flag(&source["use_browser_cookies"])
                || provider == Provider::Instagram && flag(&source["include_stories"]));
            let receipt = self.publish_provider_parent(
                provider, &url, title, Some(id), None, Some(&source), auth_required,
                admission, destination.as_deref(), batch.as_deref(), Some(paths),
            )?;
            ids.push(receipt["job_id"].as_str().ok_or("Missing scheduled refresh job")?.to_owned());
        }
        if rejected != 0 {
            eprintln!("Skipped {rejected} YouTube subscriptions with invalid saved output settings");
        }
        Ok(ids)
    }

    /// A source whose saved settings keep it from being checked says so, and is looked at again;
    /// an edit of the subscription is seen at that look.
    fn state_skipped_source(&self, table: &str, source: &Value, now: i64, reason: &str) -> Result<(), String> {
        let Some(id) = source["vv_id"].as_str() else { return Ok(()) };
        let kind = crate::provider_retry_rules::RetryKind::Local;
        let (bound, uuid) = crate::surreal_desktop_jobs::exact_id_binding(id);
        self.query(
            "LET $key = IF $uuid { $bound } ELSE { string::slice($bound, 1) };
             UPDATE type::record($table, $key) SET attention_reason = $reason, retry_kind = $kind,
                last_failure_class = 'subscription_settings', consecutive_failures = math::max([consecutive_failures ?? 0, 1]),
                next_allowed_refresh_at_ms = $next WHERE vv_id != NONE RETURN NONE;",
            json!({"table":table,"bound":bound,"uuid":uuid,"reason":reason,"kind":kind.name(),
                "next":now.saturating_add(kind.refresh_wait_ms(1))}),
        ).map(|_| ())
    }

    fn scheduled_youtube_destination(&self, paths: &AppPaths, source: &Value) -> Result<Option<String>, String> {
        use std::path::PathBuf;
        let destination = if let Some(output) = source["output_dir_override"].as_str().map(str::trim).filter(|path| !path.is_empty()) {
            let output = PathBuf::from(output);
            Some(if output.is_absolute() { output } else { paths.host_download_dir().join(output) })
        } else {
            let id = source["library_id"].as_str().unwrap_or("default-video-library");
            // Migrated libraries are keyed by a hash of their id, so select by the id field.
            let rows = self.query("SELECT VALUE root_path FROM video_library WHERE <string>vv_id = $id LIMIT 1;",
                json!({"id":id}))?;
            let root = if let Some(root) = rows.first().and_then(|rows| rows.get(0)).and_then(Value::as_str) {
                PathBuf::from(root)
            } else {
                crate::video_libraries::default_video_library_root(paths).map_err(|error| error.to_string())?
            };
            Some(root.join(crate::subscriptions::sanitize_folder_map(source["folder_map"].as_str().unwrap_or_default())))
        };
        let destination = destination.map(|path| path.to_string_lossy().into_owned());
        copied_destination_binding(&json!({"output_dir":destination}).to_string(), 1)
            .map_err(str::to_owned)?;
        Ok(destination)
    }

    pub(crate) fn finish_provider_index(&self, work: &TrialWork, provider: Provider,
                                       entries: &[ProviderEntry],
                                       preset: Option<&crate::config::DownloadPreset>,
                                       paths: &crate::paths::AppPaths) -> Result<(), String> {
        let now = now_ms();
        let legacy = work.legacy_youtube_refresh.as_ref();
        let subscription = legacy.map(|plan| plan.source_id.as_str())
            .or_else(|| work.params["subscription_id"].as_str());
        // Installed profiles only: a migrated refresh saved without an output folder publishes its
        // downloads to the subscription's current folder, as a scheduled refresh does. A copy
        // keeps the saved parameters unchanged.
        let installed_plan = match legacy {
            Some(plan) if plan.output_dir.is_none() && crate::jobs::surreal_installed_profile(paths) => {
                let mut plan = plan.clone();
                plan.output_dir = self.scheduled_youtube_destination(paths, &plan.source_snapshot)?;
                Some(plan)
            }
            _ => None,
        };
        let copied_preset = match legacy {
            Some(plan) => Some((
                installed_plan.as_ref().unwrap_or(plan),
                preset.ok_or("Copied refresh finished without its saved preset")?,
            )),
            None => None,
        };
        let inherited_refresh_credential = if legacy.is_some() && !entries.is_empty() {
            work.youtube_session.as_deref().map(|cookie|
                crate::jobs::SurrealYoutubeJobCookies::retain_refresh(paths, &work.id, work.attempt, cookie)
            ).transpose().map_err(|_| "Could not preserve the copied refresh sign-in for its downloads")?
        } else {
            None
        };
        let discovered = entries.len();
        let mut entries = entries.to_vec();
        entries.sort_by(|left, right| right.2.cmp(&left.2).then_with(|| left.0.cmp(&right.0)));
        let mut seen = HashSet::new();
        let mut children = Vec::new();
        for (url, title, date) in entries {
            let canonical = provider.single_url(&url)?;
            let source = canonical_media_source(&canonical).ok_or("Invalid indexed media identity")?;
            if !seen.insert(source.media_id.clone()) { continue; }
            let target = crate::job_target_migration::download_target_key(&canonical, None)
                .ok_or("Invalid indexed download target")?;
            let id = Uuid::new_v4().to_string();
            let lane = if subscription.is_some() { "recurring" } else { "single" };
            let track = format!("{}_{lane}", provider.name());
            let ordinal = (children.len() + 1) as u64;
            let params = if let Some((plan, preset)) = copied_preset {
                crate::jobs::copied_youtube_refresh_child_params(plan, preset, &canonical, ordinal, now)
                    .map_err(|error| error.to_string())?
            } else {
                json!({
                    "url":canonical,"canonical_source_url":canonical,
                    "provider":provider.adapter(),"subscription_id":subscription,"title":title,
                    "auth_required":work.params["auth_required"].as_bool().unwrap_or(false),
                    "use_subscription_session":work.params["use_subscription_session"].as_bool().unwrap_or(false)
                }).to_string()
            };
            let copied_recurring = legacy.map(|plan| crate::surreal_desktop_jobs::CopiedRecurring {
                cohort_ms: now, ordinal, created_at_ms: now, parent_id: work.id.clone(),
                requires_session: plan.requires_session || inherited_refresh_credential.is_some(),
                inherited_refresh_credential: inherited_refresh_credential.clone(),
            });
            let destination = if copied_recurring.is_some() { copied_destination_binding(&params, 1)? } else { None };
            let job = json!({
                "vv_id":id,"type":"download_direct_url","track":track,"lane":lane,"status":"queued",
                "progress":0.0,"attempt_no":1,"created_at_ms":now,"batch_id":work.id,
                "trial_source_ordinal":ordinal,"target_title":title,"target_key":target,
                "logs_path":format!("logs/jobs/{id}.jsonl"),"media_retry_count":0,
                "params_json":params,
            });
            children.push(json!({
                "id":id,"job":job,"target":format!("~{target}"),"url":canonical,
                "title":title.as_ref().map(|title| format!("~{title}")),"date":date,
                "media_id":format!("~{}",source.media_id),
                "held":subscription.is_some() && date.is_none_or(|date| date <= 0),
                "copied_recurring":copied_recurring, "copied_destination_sha256":destination,
            }));
        }
        let cursor = json!({
            "schema_version":1,
            "newest_published_at_ms":children.iter().filter_map(|child| child["date"].as_i64()).max(),
            "discovered_media_ids":children.iter().filter_map(|child| child["media_id"].as_str()
                .and_then(|id| id.strip_prefix('~'))).collect::<Vec<_>>(),
            "last_enumerated":children.len(),
            "refreshed_at_ms":now
        }).to_string();
        let source_url = legacy.and_then(|plan| plan.source_snapshot["source_url"].as_str())
            .or_else(|| work.params["url"].as_str());
        let source_title = legacy.map(|plan| plan.title.as_str()).or_else(|| work.params["title"].as_str());
        let mut binding = json!({
            "id":work.id,"attempt":work.attempt,"nonce":work.claim_nonce,"now":now,
            "source_id":subscription,"source_table":provider.table(),
            "source_url":source_url,
            "source_title":source_title.map(|title| format!("~{title}")),
            "source_kind":legacy.map_or("subscription", |plan| if plan.source_order == 1 { "playlist" } else { "channel" }),
            "enrollment_id":subscription.map(|id| format!("{}__{id}",provider.name())),
            "provider":provider.name(), "cursor":cursor, "legacy_refresh":legacy,
            "policy_outcome":self.provider_policy_outcome(work, ProviderOutcome::Success)?,
            "indexed_count":children.len(),"held_count":children.iter().filter(|child| child["held"] == true).count()
        });
        let index_receipt = subscription.map(|_| IndexReceiptCounts {
            source_title: source_title.map(str::to_owned),
            discovered,
            resolved_dates: children.iter().filter(|child| child["date"].as_i64().is_some_and(|date| date > 0)).count(),
            held_items: children.iter().filter(|child| child["held"] == true).map(|child| crate::jobs::HeldIndexItem {
                media_id: child["media_id"].as_str().map(|id| id.trim_start_matches('~').to_owned()).unwrap_or_default(),
                url: child["url"].as_str().unwrap_or_default().to_owned(),
                title: child["title"].as_str().map(|title| title.strip_prefix('~').unwrap_or(title).to_owned()),
                reason: "Publication timestamp is unavailable; held for a future metadata check".into(),
            }).collect(),
        });
        if legacy.is_some() {
            for page in children.chunks(32) {
                binding["children"] = json!(page);
                binding["publish_complete"] = json!(false);
                {
                    let _guard = self.lock_trial_work()?;
                    self.query(include_str!("surreal_trial_provider_index.surql"), binding.clone())?;
                }
                if index_receipt.is_some() {
                    self.queueing_subscription_index_receipt(paths, work);
                }
            }
            binding["children"] = json!([]);
        } else {
            binding["children"] = json!(children);
        }
        binding["publish_complete"] = json!(true);
        {
            let _guard = self.lock_trial_work()?;
            self.query(include_str!("surreal_trial_provider_index.surql"), binding)?;
        }
        if let Some(counts) = index_receipt {
            if let Err(error) = self.write_subscription_index_receipt(paths, work, counts) {
                eprintln!("Could not write the subscription index receipt of {}: {error}", work.id);
            }
        }
        Ok(())
    }

    /// This attempt's receipt: the one written so far when it still belongs to the attempt and start
    /// stored on the job, else the `begin` fields. `None` when the job moved to another attempt or is
    /// not in one of `statuses`.
    fn attempt_subscription_index_receipt(
        &self, paths: &AppPaths, work: &TrialWork, statuses: &[&str],
    ) -> Result<Option<(crate::jobs::SubscriptionIndexReceipt, Value)>, String> {
        let Some((subscription_id, requested_limit)) = subscription_index_scope(work) else { return Ok(None) };
        let rows = self.query(
            "SELECT attempt_no, started_at_ms, status, trial_queued, error FROM ONLY type::record('job', $id);",
            json!({"id": work.id}),
        )?;
        let Some(job) = rows.into_iter().next().filter(|job| job["attempt_no"].as_i64() == Some(work.attempt)
            && job["status"].as_str().is_some_and(|status| statuses.contains(&status))) else { return Ok(None) };
        let started_at_ms = job["started_at_ms"].as_i64();
        let receipt = read_subscription_index_receipt(paths, &work.id)
            .filter(|receipt| receipt.attempt_no == work.attempt && receipt.started_at_ms == started_at_ms)
            .unwrap_or_else(|| subscription_index_receipt_begin(work, subscription_id, requested_limit, started_at_ms));
        Ok(Some((receipt, job)))
    }

    /// The SQLite `resolving_dates` and `ready` receipt phases of a running refresh.
    pub(crate) fn subscription_index_progress(
        &self, paths: &AppPaths, work: &TrialWork, progress: crate::jobs::TrialIndexProgress,
    ) {
        let result = self.attempt_subscription_index_receipt(paths, work, &["running"]).and_then(|current| {
            let Some((mut receipt, _)) = current else { return Ok(()) };
            match progress {
                crate::jobs::TrialIndexProgress::ResolvingDates { discovered, source_title, eligible } => {
                    receipt.discovered = discovered;
                    receipt.source_title = source_title;
                    receipt.source_complete = true;
                    receipt.eligible = eligible;
                    receipt.phase = "resolving_dates".into();
                }
                crate::jobs::TrialIndexProgress::Ready { resolved_dates, held_items } => {
                    receipt.resolved_dates = resolved_dates;
                    receipt.ordering_complete = held_items.is_empty();
                    if !held_items.is_empty() {
                        receipt.partial_reason = Some(format!(
                            "{} videos remain held for metadata or storage verification", held_items.len()
                        ));
                    }
                    receipt.held = held_items.len();
                    receipt.held_items = held_items;
                    receipt.phase = "ready".into();
                }
            }
            save_subscription_index_receipt(paths, &receipt)
        });
        if let Err(error) = result {
            eprintln!("Could not write the subscription index receipt of {}: {error}", work.id);
        }
    }

    /// The SQLite `queueing` phase after each committed page of the publication.
    fn queueing_subscription_index_receipt(&self, paths: &AppPaths, work: &TrialWork) {
        let result = self.attempt_subscription_index_receipt(paths, work, &["running"]).and_then(|current| {
            let Some((mut receipt, _)) = current else { return Ok(()) };
            let queued = self.query(
                "SELECT VALUE count() FROM job WITH INDEX idx_vv_job_batch_created WHERE batch_id = $id GROUP ALL;",
                json!({"id": work.id}),
            )?;
            receipt.queued = queued.first().and_then(|rows| rows.get(0)).and_then(Value::as_u64).unwrap_or(0) as usize;
            receipt.phase = "queueing".into();
            save_subscription_index_receipt(paths, &receipt)
        });
        if let Err(error) = result {
            eprintln!("Could not write the subscription index receipt of {}: {error}", work.id);
        }
    }

    /// The SQLite refresh's `subscription_index.json` final receipt (read by
    /// `jobs_subscription_index_status`), written once the publication committed: "complete" for a
    /// refresh that succeeded as this attempt, "failed" when the publication refused it. Held items
    /// keep the reasons the date resolution recorded.
    fn write_subscription_index_receipt(
        &self, paths: &AppPaths, work: &TrialWork, counts: IndexReceiptCounts,
    ) -> Result<(), String> {
        let Some((mut receipt, job)) = self.attempt_subscription_index_receipt(paths, work, &["succeeded", "failed"])? else {
            return Err("the refresh did not finish as this attempt".into());
        };
        if job["status"] == "failed" {
            // The publication refused a copied refresh whose source or intent changed while running.
            return self.fail_subscription_index_receipt(paths, work, job["error"].as_str().unwrap_or_default());
        }
        let queued = job["trial_queued"].as_u64().unwrap_or(0) as usize;
        let reasons: HashMap<String, String> = receipt.held_items.drain(..)
            .map(|item| (item.media_id, item.reason)).collect();
        let held_items: Vec<crate::jobs::HeldIndexItem> = counts.held_items.into_iter().map(|mut item| {
            if let Some(reason) = reasons.get(&item.media_id) {
                item.reason = reason.clone();
            }
            item
        }).collect();
        let held = held_items.len();
        if held > 0 {
            receipt.partial_reason = Some(format!("{held} videos remain held for metadata or storage verification"));
        }
        receipt.source_title = receipt.source_title.or(counts.source_title);
        receipt.phase = "complete".into();
        receipt.source_complete = true;
        receipt.ordering_complete = held == 0;
        receipt.discovered = counts.discovered;
        if receipt.eligible == 0 {
            receipt.eligible = queued;
        }
        receipt.resolved_dates = counts.resolved_dates;
        receipt.queued = queued;
        receipt.held = held;
        receipt.held_items = held_items;
        save_subscription_index_receipt(paths, &receipt)
    }

    /// The SQLite `SubscriptionIndexReceipt::begin` "indexing" receipt of a subscription refresh
    /// that was just claimed; `started_at_ms` is the start the claim stored on the job.
    pub(crate) fn begin_subscription_index_receipt(&self, paths: &AppPaths, work: &TrialWork, started_at_ms: i64) {
        let Some((subscription_id, requested_limit)) = subscription_index_scope(work) else { return };
        let receipt = subscription_index_receipt_begin(work, subscription_id, requested_limit, Some(started_at_ms));
        if let Err(error) = save_subscription_index_receipt(paths, &receipt) {
            eprintln!("Could not write the subscription index receipt of {}: {error}", work.id);
        }
    }

    /// The SQLite `SubscriptionIndexReceipt::fail` after a refresh failure was recorded: the
    /// attempt's receipt keeps what it had, with the "failed" phase and the redacted error.
    fn fail_subscription_index_receipt(&self, paths: &AppPaths, work: &TrialWork, error: &str) -> Result<(), String> {
        let Some((mut receipt, _)) = self.attempt_subscription_index_receipt(paths, work, &["failed"])? else {
            return Err("the refresh failure was not recorded for this attempt".into());
        };
        receipt.last_error = Some(crate::jobs::redact_auth_credential_locators(error));
        receipt.phase = "failed".into();
        receipt.held = receipt.held_items.len();
        save_subscription_index_receipt(paths, &receipt)
    }

    /// The SQLite `fail` of a canceled or interrupted refresh: the worker dropped this attempt
    /// (canceled job, worker stop, or shutdown), so its receipt ends as "canceled".
    pub(crate) fn cancel_subscription_index_receipt(&self, paths: &AppPaths, work: &TrialWork, error: Option<&str>) {
        let result = self.attempt_subscription_index_receipt(paths, work, &["running", "canceled"])
            .and_then(|current| {
                let Some((mut receipt, _)) = current else { return Ok(()) };
                if let Some(error) = error {
                    receipt.last_error = Some(crate::jobs::redact_auth_credential_locators(error));
                }
                receipt.phase = "canceled".into();
                receipt.held = receipt.held_items.len();
                save_subscription_index_receipt(paths, &receipt)
            });
        if let Err(error) = result {
            eprintln!("Could not write the subscription index receipt of {}: {error}", work.id);
        }
    }

    pub(crate) fn finish_provider_refresh_failure(
        &self, paths: &AppPaths, work: &TrialWork, provider: Provider, error: &str,
    ) -> Result<(), String> {
        self.record_provider_refresh_failure(work, provider, error)?;
        if let Err(receipt_error) = self.fail_subscription_index_receipt(paths, work, error) {
            eprintln!("Could not write the subscription index receipt of {}: {receipt_error}", work.id);
        }
        Ok(())
    }

    /// Records the failure with its class, its next try and what the operator should know. No
    /// failure stops the subscription: it is always tried again.
    fn record_provider_refresh_failure(&self, work: &TrialWork, provider: Provider, error: &str) -> Result<(), String> {
        let failure = match work.legacy_youtube_refresh.as_ref().and_then(|plan| plan.source_error) {
            Some(invalid) => ProviderFailure {
                class: invalid.class(), kind: crate::provider_retry_rules::RetryKind::Unavailable,
                attention: Some(invalid.message()), refused: false,
            },
            None => classify_failure(Some(provider), error),
        };
        if work.legacy_youtube_refresh.is_some() {
            return self.finish_legacy_youtube_refresh_failure(work, error, &failure);
        }
        let id = work.params["subscription_id"].as_str().ok_or("Refresh has no source ID")?;
        let key = format!("{}__{id}",provider.name());
        let _guard = self.lock_trial_work()?;
        let data = self.query("SELECT * FROM ONLY type::record('trial_provider_subscription',$key);",
            json!({"key":key}))?;
        let failures = data.first().and_then(|row| row["failures"].as_i64()).unwrap_or(0).saturating_add(1);
        let now = now_ms();
        let policy_outcome = self.provider_policy_outcome(work, ProviderOutcome::of(&failure))?;
        let due = now.saturating_add(failure.kind.refresh_wait_ms(failures));
        self.query(r#"
            BEGIN TRANSACTION;
            LET $job = type::record('job', $id);
            LET $ticket = type::record('trial_worker_ticket', $id);
            LET $enrollment = type::record('trial_provider_subscription', $key);
            IF $job.status='running' AND $job.attempt_no=$attempt AND $ticket.attempt_no=$attempt
                AND $job.trial_claim_nonce=$nonce AND $enrollment.job_id=$id {
                LET $policy_due = IF $policy_outcome != NONE AND $policy_outcome != NULL {
                    fn::vv_provider_policy_finish($policy_outcome,$id,$attempt,$nonce,$now)
                } ELSE { NULL };
                LET $next = IF $refused AND $policy_due != NULL { $policy_due } ELSE { $due };
                UPDATE $job SET status='failed', finished_at_ms=$now, trial_claim_nonce=NULL,
                    error=$error, trial_failure_class=$class, trial_wait_until_ms=$next RETURN NONE;
                UPDATE $enrollment SET failures=$failures, hold_reason=NULL, due_at_ms=$next RETURN NONE;
                UPDATE type::record($table,$source) SET last_attempt_at_ms=$now,
                    last_error=$error, last_error_message=$error, last_error_at_ms=$now,
                    last_failure_class=$class, retry_kind=$kind, attention_reason=$attention,
                    hold_reason=NULL, consecutive_failures=$failures,
                    next_allowed_refresh_at_ms=$next, updated_at_ms=$now RETURN NONE;
                -- A confirmed HTTP 404 marks the source unavailable; a manual 'deleted' stays.
                IF $confirmed_404 {
                    UPDATE type::record($table,$source) SET source_status='unavailable',
                        source_status_changed_at_ms=$now, source_status_change_source='refresh_404'
                        WHERE (source_status ?? 'normal') != 'deleted' RETURN NONE;
                };
            };
            COMMIT TRANSACTION;
        "#, json!({
            "confirmed_404":youtube_refresh_confirmed_404(provider, error),
            "id":work.id,"attempt":work.attempt,"nonce":work.claim_nonce,
            "key":key,"table":provider.table(),"source":id,"now":now,"error":bounded_reason(error),
            "class":failure.class,"kind":failure.kind.name(),"attention":failure.attention,
            "refused":failure.refused,"failures":failures,"due":due,"policy_outcome":policy_outcome,
        }))?;
        Ok(())
    }
}

/// The subscription a provider refresh indexes and its requested source limit; `None` for any
/// other job.
fn subscription_index_scope(work: &TrialWork) -> Option<(String, Option<usize>)> {
    if !Provider::ALL.iter().any(|provider| provider.refresh_kind() == work.kind) {
        return None;
    }
    let plan = work.legacy_youtube_refresh.as_ref();
    let subscription = plan.map(|plan| plan.source_id.clone())
        .or_else(|| work.params["subscription_id"].as_str().map(str::to_owned))?;
    Some((subscription, plan.and_then(|plan| plan.max_items)))
}

/// The receipt fields `SubscriptionIndexReceipt::begin` sets (no safety-probe limit here: the
/// SurrealDB refresh always indexes the whole source).
fn subscription_index_receipt_begin(
    work: &TrialWork, subscription_id: String, requested_limit: Option<usize>, started_at_ms: Option<i64>,
) -> crate::jobs::SubscriptionIndexReceipt {
    crate::jobs::SubscriptionIndexReceipt {
        job_id: work.id.clone(),
        subscription_id,
        source_title: None,
        attempt_no: work.attempt,
        started_at_ms,
        phase: "indexing".into(),
        source_complete: false,
        ordering_complete: false,
        partial_reason: requested_limit
            .map(|_| "Caller-limited index; full source indexing is still required before downloads".into()),
        requested_limit,
        effective_limit: requested_limit.map(|limit| limit.max(1)),
        canary_only: false,
        followup_job_id: None,
        discovered: 0,
        eligible: 0,
        resolved_dates: 0,
        queued: 0,
        held: 0,
        held_items: Vec::new(),
        last_error: None,
        updated_at_ms: now_ms(),
    }
}

fn read_subscription_index_receipt(paths: &AppPaths, job_id: &str) -> Option<crate::jobs::SubscriptionIndexReceipt> {
    let bytes = std::fs::read(paths.job_artifacts_dir(job_id).join("subscription_index.json")).ok()?;
    serde_json::from_slice::<crate::jobs::SubscriptionIndexReceipt>(&bytes).ok().filter(|receipt| receipt.job_id == job_id)
}

fn save_subscription_index_receipt(paths: &AppPaths, receipt: &crate::jobs::SubscriptionIndexReceipt) -> Result<(), String> {
    let mut receipt = receipt.clone();
    receipt.updated_at_ms = now_ms();
    let folder = paths.job_artifacts_dir(&receipt.job_id);
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let bytes = serde_json::to_vec(&receipt).map_err(|error| error.to_string())?;
    let path = folder.join("subscription_index.json");
    // On Windows the atomic replace is refused while a reader (the UI status poll) has the file
    // open; a terminal phase lost that way would leave the UI at "indexing", so retry briefly.
    let mut attempts = 0;
    loop {
        match crate::persistence::atomic_write_bytes(&path, &bytes) {
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied && attempts < 5 => {
                attempts += 1;
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            result => return result.map_err(|error| error.to_string()),
        }
    }
}

fn check_refresh_source(source: &Value, allow_paused: bool, hold_browser_session: bool) -> Result<(), String> {
    if source["stopped_at_ms"].is_number() {
        return Err("This subscription is stopped. Restart it before checking it.".into());
    }
    let deleted = ["lifecycle_status", "manual_status", "subscription_status", "source_status"]
        .iter().any(|field| source[*field] == "deleted");
    if deleted || (!allow_paused && (source["active"] == 0 || source["active"] == false)) {
        return Err("The copied subscription is paused or deleted".into());
    }
    let browser = &source["use_browser_cookies"];
    if !hold_browser_session && flag(browser) {
        return Err("The copied subscription requires its original browser session. Enroll a separate test source.".into());
    }
    // The operator's own check goes ahead of this source's wait. A wait of the whole provider still
    // holds the queued refresh at its claim.
    if !hold_browser_session && source["next_allowed_refresh_at_ms"].as_i64().is_some_and(|due| due > now_ms()) {
        return Err("The copied subscription is in its provider waiting period".into());
    }
    Ok(())
}

fn flag(value: &Value) -> bool {
    value.as_bool().unwrap_or_else(|| value.as_i64().is_some_and(|number| number != 0))
}

fn saved_number(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_str()?.trim().parse().ok())
}

fn scheduled_source_due(source: &Value, now: i64, force: bool) -> bool {
    if ["lifecycle_status", "manual_status", "subscription_status", "source_status"]
        .iter().any(|field| source[*field] == "deleted")
        || source["stopped_at_ms"].is_number()
        || source["next_allowed_refresh_at_ms"].as_i64().is_some_and(|due| due > now)
    {
        return false;
    }
    force || source["consecutive_failures"].as_i64().unwrap_or(0) > 0
        || crate::subscriptions::compute_next_check_at_ms(
            source["last_queued_at_ms"].as_i64(),
            source["refresh_interval_minutes"].as_i64().unwrap_or(60),
            None, 0,
        ).is_none_or(|due| due <= now)
}

#[cfg(test)]
mod desktop_refresh_tests {
    use super::*;

    #[test]
    #[ignore = "requires an owned disposable SurrealDB fixture for WP-0353"]
    fn copied_subscription_schedule_preserves_holds_and_deduplicates() {
        let profile = std::path::PathBuf::from(std::env::var_os("VOXVULGI_WP0353_SCHEDULE_PROOF_ROOT").unwrap());
        let paths = AppPaths::new(profile.clone());
        let store = SurrealTrial::connect(&profile).unwrap();
        store.prepare_trial_worker_queue().unwrap();
        store.prepare_trial_providers().unwrap();
        let set = |key: &str, value: &str| {
            store.query("UPSERT type::record('meta',$key) SET key=$key,value=$value RETURN NONE;",
                json!({"key":key,"value":value})).unwrap();
        };
        let now = now_ms();
        let seeds = [
            (Provider::Youtube, "youtube_due", "https://www.youtube.com/@example/videos", json!({
                "preset_id":"saved_preset","output_dir_override":paths.base_dir.join("isolated_output"),
                "use_browser_cookies":1,"browser_cookie_source":"firefox"
            })),
            (Provider::Youtube, "youtube_deleted", "https://www.youtube.com/@deleted/videos", json!({"source_status":"deleted"})),
            (Provider::Youtube, "youtube_backoff", "https://www.youtube.com/@backoff/videos", json!({"next_allowed_refresh_at_ms":now+86_400_000})),
            (Provider::Youtube, "youtube_existing", "https://www.youtube.com/@pending/videos", json!({})),
            (Provider::Youtube, "youtube_recent", "https://www.youtube.com/@recent/videos", json!({"last_queued_at_ms":now})),
            (Provider::Instagram, "instagram_due", "https://www.instagram.com/example/", json!({"include_posts":0,"include_reels":1,"include_stories":1})),
            (Provider::Instagram, "instagram_next", "https://www.instagram.com/example_next/", json!({"last_queued_at_ms":now-86_400_000})),
            (Provider::Tiktok, "tiktok_due", "https://www.tiktok.com/@example", json!({})),
            (Provider::Tiktok, "tiktok_archived", "https://www.tiktok.com/@archived", json!({"active":0})),
            (Provider::Tiktok, "tiktok_waiting", "https://www.tiktok.com/@held",
                json!({"attention_reason":"provider asks for something","next_allowed_refresh_at_ms":now+86_400_000})),
        ];
        for (provider, id, url, settings) in seeds {
            let mut row = json!({"vv_id":id,"source_url":url,"title":id,"active":1,"refresh_interval_minutes":73});
            row.as_object_mut().unwrap().extend(settings.as_object().unwrap().clone());
            store.query("CREATE type::record($table,$id) CONTENT $row RETURN NONE;",
                json!({"table":provider.table(),"id":id,"row":row})).unwrap();
        }
        store.query("CREATE job:existing SET vv_id='existing',type='youtube_subscription_refresh_v1',
                status='queued',attempt_no=3,params_json=$params RETURN NONE;",
            json!({"params":json!({"subscription_id":"youtube_existing"}).to_string()})).unwrap();
        let tick = || {
            for provider in Provider::ALL {
                store.queue_due_provider_refresh(provider, Some(&paths)).unwrap();
            }
        };
        let counts = || store.query("SELECT VALUE count() FROM job GROUP ALL;", json!({})).unwrap();
        set("surreal_desktop_dispatch_allowed", "1");
        for flag in ["jobs_queue_paused", "jobs_recurring_paused", "trial_worker_paused"] {
            set(flag, "true");
            tick();
            assert_eq!(counts(), [json!([1])]);
            set(flag, "0");
        }
        set("surreal_desktop_dispatch_allowed", "0");
        tick();
        assert_eq!(counts(), [json!([1])]);
        set("surreal_desktop_dispatch_allowed", "1");
        tick();
        tick();
        assert_eq!(counts(), [json!([4])]);
        let jobs = store.query("SELECT vv_id,status,attempt_no,params_json FROM job ORDER BY vv_id;", json!({})).unwrap();
        let jobs = result_rows(&jobs, 0).unwrap();
        let settings = jobs.iter().map(|job| serde_json::from_str::<Value>(job["params_json"].as_str().unwrap()).unwrap())
            .collect::<Vec<_>>();
        let find = |id: &str| settings.iter().find(|settings| settings["subscription_id"] == id).unwrap();
        assert_eq!(find("youtube_due")["preset_id"], "saved_preset");
        assert_eq!(find("youtube_due")["output_dir"], paths.base_dir.join("isolated_output").to_string_lossy().as_ref());
        assert_eq!(find("instagram_due")["include_posts"], false);
        assert_eq!(find("instagram_due")["include_reels"], true);
        assert_eq!(find("instagram_due")["include_stories"], true);
        assert_eq!(find("instagram_due")["auth_required"], true);
        assert_eq!(find("tiktok_due")["auth_required"], false);
        let tickets = store.query("SELECT job_id,dispatch_queue,legacy_youtube_refresh FROM trial_worker_ticket ORDER BY job_id;",
            json!({})).unwrap();
        let plan = result_rows(&tickets, 0).unwrap().iter()
            .find(|row| row["dispatch_queue"] == "copied_refresh").unwrap();
        assert_eq!(plan["legacy_youtube_refresh"]["source_snapshot"]["browser_cookie_source"], "firefox");
        assert_eq!(plan["legacy_youtube_refresh"]["requires_session"], true);
        assert_eq!(jobs.iter().find(|job| job["vv_id"] == "existing").unwrap()["attempt_no"], 3);
        assert!(!profile.join("db/app.sqlite").exists());
    }

    #[test]
    fn manual_youtube_refresh_accepts_paused_but_refuses_deleted_and_browser_backed() {
        assert!(check_refresh_source(&json!({"active":0}), true, true).is_ok());
        assert!(check_refresh_source(&json!({"active":0}), false, true).is_err());
        assert!(check_refresh_source(&json!({"active":1,"source_status":"deleted"}), true, true).is_err());
        assert!(check_refresh_source(&json!({"active":1,"use_browser_cookies":true}), true, false).is_err());
        assert!(check_refresh_source(&json!({"active":1,"use_browser_cookies":true}), true, true).is_ok());
        // K3: the operator's own check overrides the wait of one source and an old hold.
        let waiting = json!({
            "active":1,"next_allowed_refresh_at_ms":now_ms().saturating_add(60_000),"hold_reason":"old hold",
        });
        assert!(check_refresh_source(&waiting, true, true).is_ok());
        assert!(check_refresh_source(&waiting, false, false).is_err());
    }
}

/// Whether this refresh failure is the confirmed HTTP 404 that marks a YouTube subscription
/// `unavailable`. Other providers keep their own failure classes.
fn youtube_refresh_confirmed_404(provider: Provider, error: &str) -> bool {
    provider == Provider::Youtube && crate::subscriptions::is_confirmed_http_404_refresh_error(Some(error))
}

#[cfg(test)]
mod refresh_failure_tests {
    use super::*;

    #[test]
    fn wp0354_one_unavailable_video_backs_a_refresh_off_and_never_holds_the_subscription() {
        // The video named while listing a source leaves the source's own wait short.
        let listed = "YouTube source index is incomplete: ERROR: [youtube] abc123DEF45: Video unavailable";
        let failure = classify_failure(Some(Provider::Youtube), listed);
        assert_eq!((failure.class, failure.kind.refresh_wait_ms(1)), ("content_unavailable_or_private", 300_000));
        for error in [
            listed, "ERROR: [youtube] abc123DEF45: Private video",
            "ERROR: [youtube] abc123DEF45: This video is members-only content",
        ] {
            assert!(!classify_failure(Some(Provider::Youtube), error).refused, "{error}");
            assert!(!youtube_refresh_confirmed_404(Provider::Youtube, error), "{error}");
        }
    }

    #[test]
    fn wp0354_only_an_exact_http_404_of_a_youtube_refresh_marks_the_source_unavailable() {
        let not_found = "ERROR: [youtube:tab] @gone: Unable to download API page: HTTP Error 404: Not Found";
        assert!(youtube_refresh_confirmed_404(Provider::Youtube, not_found));
        assert!(!youtube_refresh_confirmed_404(Provider::Instagram, not_found));
        assert!(!youtube_refresh_confirmed_404(Provider::Tiktok, not_found));
        // A 404 is tried again after six hours.
        assert_eq!(classify_failure(Some(Provider::Youtube), not_found).kind.refresh_wait_ms(1), 6 * 3_600_000);
        for error in ["network connection timed out", "This channel does not exist", "Video unavailable", "playlist not found"] {
            assert!(!youtube_refresh_confirmed_404(Provider::Youtube, error), "{error}");
        }
    }
}

#[cfg(all(test, windows))]
mod refresh_failure_store_tests {
    use super::*;
    use crate::surreal_lost_behaviour_store_tests::with_native_store;

    /// A YouTube subscription whose refresh job a worker has claimed.
    fn claimed_refresh(store: &SurrealTrial, subscription: &str, status: &str, job: &str) -> TrialWork {
        let params = json!({"subscription_id": subscription, "url": format!("https://www.youtube.com/@{subscription}/videos")});
        store.query(
            "UPSERT type::record('youtube_subscription', $subscription) SET vv_id = $subscription,
                 title = $subscription, source_url = string::slice($url, 1), active = 1,
                 source_status = source_status ?? $status, refresh_interval_minutes = 60 RETURN NONE;
             CREATE type::record('job', $job) CONTENT {
                 vv_id: $job, type: 'youtube_subscription_refresh_v1', track: 'youtube_recurring', status: 'running',
                 attempt_no: 1, trial_claim_nonce: 'nonce', progress: 0.0, created_at_ms: $now,
                 params_json: string::slice($params, 1)
             } RETURN NONE;
             CREATE type::record('trial_worker_ticket', $job) SET job_id = $job, attempt_no = 1, enrolled_at_ms = $now RETURN NONE;
             UPSERT type::record('trial_provider_subscription', $enrollment) SET provider = 'youtube',
                 job_id = $job, failures = failures ?? 0 RETURN NONE;",
            json!({
                "subscription": subscription, "status": status, "job": job, "now": now_ms(),
                "url": format!("~https://www.youtube.com/@{subscription}/videos"), "params": format!("~{params}"),
                "enrollment": format!("youtube__{subscription}"),
            }),
        ).unwrap();
        TrialWork::for_test(job, "youtube_subscription_refresh_v1", params, "nonce")
    }

    fn source(store: &SurrealTrial, subscription: &str) -> Value {
        store.query("SELECT * FROM ONLY type::record('youtube_subscription', $id);", json!({"id": subscription}))
            .unwrap().remove(0)
    }

    #[test]
    #[ignore = "starts the pinned SurrealDB server"]
    fn wp0354_l6_refresh_failures_mark_unavailable_only_on_a_confirmed_404() {
        with_native_store(|store, paths, _| {
            store.prepare_trial_worker_queue().unwrap();
            store.prepare_trial_providers().unwrap();
            let fail = |subscription: &str, status: &str, job: &str, error: &str| {
                let work = claimed_refresh(store, subscription, status, job);
                store.finish_provider_refresh_failure(paths, &work, Provider::Youtube, error).unwrap();
                source(store, subscription)
            };
            let before = now_ms();

            // 1. One unavailable video: the subscription stays normal, is not held, and is due
            //    again after the five-minute back-off.
            let row = fail("healthy", "normal", "00000000-0000-4000-8000-000000000001",
                "YouTube source index is incomplete: ERROR: [youtube] abc123DEF45: Video unavailable");
            assert_eq!(row["source_status"].as_str(), Some("normal"), "{row}");
            assert!(row["hold_reason"].is_null(), "{row}");
            assert_eq!(row["consecutive_failures"].as_i64(), Some(1));
            assert_eq!(row["last_failure_class"].as_str(), Some("content_unavailable_or_private"));
            let due = row["next_allowed_refresh_at_ms"].as_i64().unwrap();
            assert!((before + 300_000..=now_ms() + 300_000).contains(&due), "due {due}, now {before}");
            let enrollment = store.query("SELECT hold_reason, due_at_ms, failures FROM ONLY trial_provider_subscription:youtube__healthy;", json!({}))
                .unwrap().remove(0);
            assert!(enrollment["hold_reason"].is_null() && enrollment["due_at_ms"].as_i64() == Some(due), "{enrollment}");
            assert_eq!(enrollment["failures"].as_i64(), Some(1));

            // 2. A network failure never changes the status.
            let row = fail("healthy", "normal", "00000000-0000-4000-8000-000000000002", "network connection timed out");
            assert_eq!((row["source_status"].as_str(), row["consecutive_failures"].as_i64()), (Some("normal"), Some(2)));

            // 3. A confirmed HTTP 404 marks it unavailable; it stays active and due for a later check.
            let row = fail("healthy", "normal", "00000000-0000-4000-8000-000000000003",
                "Unable to download API page: HTTP Error 404: Not Found");
            assert_eq!(row["source_status"].as_str(), Some("unavailable"), "{row}");
            assert_eq!(row["source_status_change_source"].as_str(), Some("refresh_404"));
            assert!(row["source_status_changed_at_ms"].as_i64().unwrap() >= before);
            assert_eq!(row["active"].as_i64(), Some(1), "unavailable remains eligible for a later check");
            assert!(row["hold_reason"].is_null() && row["next_allowed_refresh_at_ms"].as_i64().is_some(), "{row}");

            // 4. The next successful refresh brings it back.
            let work = claimed_refresh(store, "healthy", "normal", "00000000-0000-4000-8000-000000000004");
            store.finish_provider_index(&work, Provider::Youtube, &[], None, paths).unwrap();
            let row = source(store, "healthy");
            assert_eq!(row["source_status"].as_str(), Some("normal"), "{row}");
            assert_eq!(row["source_status_change_source"].as_str(), Some("refresh_success"));
            assert_eq!(row["consecutive_failures"].as_i64(), Some(0));

            // 5. A subscription the operator marked deleted is never changed by a refresh outcome.
            let row = fail("removed", "deleted", "00000000-0000-4000-8000-000000000005",
                "Unable to download API page: HTTP Error 404: Not Found");
            assert_eq!(row["source_status"].as_str(), Some("deleted"), "automatic refresh outcomes cannot change deleted");
            assert!(row["source_status_change_source"].is_null(), "{row}");
        });
    }
}
