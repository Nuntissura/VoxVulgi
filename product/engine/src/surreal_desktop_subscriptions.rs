use std::{collections::{HashMap, HashSet}, fs, path::{Path, PathBuf}, time::Duration};

use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::image_subscriptions::{validate_image_subscription, ImageSubscriptionRow, ImageSubscriptionUpsert};
use crate::instagram_subscriptions::{self, InstagramSubscriptionRow, InstagramSubscriptionUpsert};
use crate::paths::AppPaths;
use crate::subscriptions::{
    self, compute_next_check_at_ms, YoutubeSubscriptionGroupRow, YoutubeSubscriptionGroupUpsert,
    YoutubeSubscriptionOutputPreview, YoutubeSubscriptionOutputPreviewRequest, YoutubeSubscriptionRow,
    YoutubeSubscriptionStatusChangeReceipt, YoutubeSubscriptionSubscribeDisposition,
    YoutubeSubscriptionSubscribeResult, YoutubeSubscriptionUpsert,
};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::now_ms;
use crate::tiktok_subscriptions::{self, TiktokSubscriptionRow, TiktokSubscriptionUpsert};

const YOUTUBE_FIELDS: &str = "
vv_id AS id, title, source_url, folder_map, output_dir_override, library_id,
browser_cookie_source, use_browser_cookies, active, preset_id, refresh_interval_minutes,
last_queued_at_ms, last_error_at_ms, consecutive_failures, next_allowed_refresh_at_ms,
attention_reason, last_failure_class, stopped_at_ms, stopped_by, created_at_ms, updated_at_ms, source_status, source_status_changed_at_ms,
source_status_change_source, last_checked_at_ms, upstream_total, last_new_found,
last_refresh_queued, last_error_message, false AS auth_session_configured";

const INSTAGRAM_FIELDS: &str = "
vv_id AS id, title, source_url, canonical_profile_id, folder_map, output_dir_override,
use_browser_cookies, browser_cookie_source, active, refresh_interval_minutes,
max_items_per_refresh, include_posts, include_reels, include_stories, last_attempt_at_ms,
last_success_at_ms, last_error_at_ms, last_error, consecutive_failures, next_allowed_refresh_at_ms,
provider_name, provider_version, capability_epoch, last_failure_class, last_failure_message_hash,
hold_reason, attention_reason, stopped_at_ms, stopped_by, consecutive_successes, last_canonical_discovery_count, cursor_json,
last_queued_at_ms, created_at_ms, updated_at_ms, false AS auth_session_configured";

const TIKTOK_FIELDS: &str = "
vv_id AS id, title, source_url, canonical_profile_id, folder_map, output_dir_override,
use_browser_cookies, browser_cookie_source, active, refresh_interval_minutes,
max_items_per_refresh, last_queued_at_ms, last_attempt_at_ms, last_success_at_ms,
last_error_at_ms, last_error, consecutive_failures, next_allowed_refresh_at_ms, provider_name,
provider_version, capability_epoch, last_failure_class, last_failure_message_hash,
hold_reason, attention_reason, stopped_at_ms, stopped_by, consecutive_successes, last_canonical_discovery_count, cursor_json,
created_at_ms, updated_at_ms";

const IMAGE_FIELDS: &str = "
vv_id AS id, title, source_url, source_kind, output_dir_override, active,
refresh_interval_minutes, max_pages, delay_ms, allow_cross_domain, follow_content_links,
skip_url_keywords_json, last_job_id, last_queued_at_ms, last_attempt_at_ms, last_success_at_ms,
last_error_at_ms, last_error, next_allowed_refresh_at_ms, consecutive_failures,
attention_reason, retry_kind, stopped_at_ms, stopped_by, created_at_ms, updated_at_ms";

const RETURN_ROWS: &str = "RETURN $rows;";
const YOUTUBE_WITH_GROUPS: &str = r#"
RETURN $rows.map(|$row| {
    LET $groups = SELECT VALUE group_id FROM youtube_subscription_group_member
        WHERE subscription_id = $row.id;
    RETURN object::extend($row, { group_ids: $groups });
});
"#;
const IMAGE_WITH_JOB_STATUS: &str = r#"
RETURN $rows.map(|$row| {
    LET $status = IF $row.last_job_id != NONE AND $row.last_job_id != NULL {
        SELECT VALUE status FROM ONLY type::record('job', $row.last_job_id)
    } ELSE { NONE };
    RETURN object::extend($row, { last_job_status: $status });
});
"#;

const IMAGE_SOURCE_INDEX: &str =
    "DEFINE INDEX IF NOT EXISTS idx_vv_image_subscription_source ON image_subscription FIELDS source_url UNIQUE;";

const UPSERT_IMAGE: &str = r#"
BEGIN TRANSACTION;
LET $source_url = string::slice($request.source_bound, 1);
LET $matches = SELECT VALUE id FROM image_subscription WHERE source_url = $source_url LIMIT 1;
LET $matching = $matches[0];
LET $settings = {
    title: string::slice($request.title_bound, 1),
    source_url: $source_url,
    source_kind: $request.source_kind,
    output_dir_override: IF $request.output_bound = NULL { NULL } ELSE { string::slice($request.output_bound, 1) },
    refresh_interval_minutes: $request.interval,
    max_pages: $request.max_pages,
    delay_ms: $request.delay_ms,
    allow_cross_domain: $request.allow_cross_domain,
    follow_content_links: $request.follow_content_links,
    skip_url_keywords_json: string::slice($request.keywords_bound, 1),
    updated_at_ms: $now
};
LET $saved = IF $edit_bound != NULL {
    LET $edit_id = IF $uuid_reference { $edit_bound } ELSE { string::slice($edit_bound, 1) };
    LET $record = type::record('image_subscription', $edit_id);
    IF $record.vv_id = NONE { THROW string::concat('Image subscription not found: ', <string>$edit_id); };
    IF $matching != NONE AND $matching != $record { THROW 'An image subscription already uses this source URL'; };
    LET $reset = IF $record.source_url = $source_url { {} } ELSE { {
        last_job_id: NULL, last_queued_at_ms: NULL, last_attempt_at_ms: NULL, last_success_at_ms: NULL,
        last_error_at_ms: NULL, last_error: NULL, next_allowed_refresh_at_ms: NULL, consecutive_failures: 0,
        attention_reason: NULL, retry_kind: NULL
    } };
    -- The settings form switches a running source off, which stops it, and never restarts one.
    LET $stop = $request.active = 0 AND ($record.stopped_at_ms ?? NULL) = NULL;
    UPDATE $record MERGE object::extend(object::extend($settings, $reset), IF $stop {
        { active: 0, stopped_at_ms: $now, stopped_by: 'operator' }
    } ELSE { {} }) RETURN NONE;
    $record
} ELSE IF $matching != NONE {
    $matching
} ELSE {
    LET $record = type::record('image_subscription', $proposed_id);
    CREATE $record CONTENT object::extend($settings, {
        vv_id: $proposed_id, created_at_ms: $now, consecutive_failures: 0, active: $request.active,
        stopped_at_ms: IF $request.active = 0 { $now } ELSE { NULL },
        stopped_by: IF $request.active = 0 { 'operator' } ELSE { NULL }
    }) RETURN NONE;
    $record
};
"#;

const ARCHIVE_IMAGE: &str = r#"
LET $key = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
UPDATE type::record('image_subscription', $key) SET active = 0, stopped_by = IF (stopped_at_ms ?? NULL) = NULL { 'operator' } ELSE { stopped_by },
    stopped_at_ms = stopped_at_ms ?? $now, updated_at_ms = $now RETURN VALUE vv_id;
"#;

const ARCHIVE_PROFILE: &str = r#"
LET $key = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
UPDATE type::record($table, $key) SET active = 0, hold_reason = 'Archived by operator',
    stopped_by = IF (stopped_at_ms ?? NULL) = NULL { 'operator' } ELSE { stopped_by }, stopped_at_ms = stopped_at_ms ?? $now,
    next_allowed_refresh_at_ms = NULL, updated_at_ms = $now RETURN VALUE vv_id;
"#;

const SAVE_PROVIDER_SUBSCRIPTION: &str = r#"
LET $settings = object::from_entries(object::entries($fields).map(|$field| [
    $field[0], IF type::is_string($field[1]) AND string::starts_with($field[1], '~') {
        string::slice($field[1], 1)
    } ELSE { $field[1] }
]));
-- The settings form switches a running subscription off, which stops it, and never restarts one.
LET $stopped = ($target.stopped_at_ms ?? NULL) != NULL OR $target.source_status = 'deleted';
LET $switch = IF $target.vv_id = NONE OR !$stopped AND $settings.active = 0 {
    { active: $settings.active, stopped_at_ms: IF $settings.active = 0 { $now } ELSE { NULL },
        stopped_by: IF $settings.active = 0 { 'operator' } ELSE { NULL } }
} ELSE { { active: $target.active } };
IF $target.vv_id = NONE {
    CREATE $target CONTENT object::extend($defaults, object::extend(object::extend($settings, $switch), {
        vv_id: $id, created_at_ms: $now, updated_at_ms: $now
    })) RETURN NONE;
} ELSE {
    IF $table = 'youtube_subscription' {
        LET $changed = $target.source_url != $settings.source_url;
        LET $revived = $changed AND $target.source_status = 'unavailable';
        UPDATE $target MERGE object::extend(object::extend($settings, $switch), {
            library_id: IF $merge { $settings.library_id ?? $target.library_id } ELSE { $settings.library_id },
            source_status: IF $revived { 'normal' } ELSE { $target.source_status },
            source_status_changed_at_ms: IF $revived { $now } ELSE { $target.source_status_changed_at_ms },
            source_status_change_source: IF $revived { 'url_edit' } ELSE { $target.source_status_change_source },
            consecutive_failures: IF $changed { 0 } ELSE { $target.consecutive_failures },
            last_error_at_ms: IF $changed { NULL } ELSE { $target.last_error_at_ms },
            last_error_message: IF $changed { NULL } ELSE { $target.last_error_message },
            next_allowed_refresh_at_ms: IF $changed { NULL } ELSE { $target.next_allowed_refresh_at_ms },
            attention_reason: IF $changed { NULL } ELSE { $target.attention_reason },
            updated_at_ms: $now
        }) RETURN NONE;
    } ELSE {
        UPDATE $target MERGE object::extend(object::extend($settings, $switch), {
            hold_reason: NULL, attention_reason: NULL, next_allowed_refresh_at_ms: NULL, updated_at_ms: $now
        }) RETURN NONE;
    };
};
"#;

pub(crate) const REPLACE_GROUP_MEMBERSHIPS: &str = r#"
LET $group_ids = $groups.map(|$group| string::slice($group, 1));
LET $members = SELECT id, <string>group_id AS group_id FROM youtube_subscription_group_member
    WHERE <string>subscription_id = <string>$id;
FOR $member IN $members {
    IF $member.group_id NOT IN $group_ids { DELETE $member.id RETURN NONE; };
};
LET $old_groups = $members.map(|$member| $member.group_id);
FOR $group IN $group_ids {
    IF $group NOT IN $old_groups {
        LET $existing_group = SELECT VALUE vv_id FROM youtube_subscription_group
            WHERE <string>vv_id = $group LIMIT 1;
        IF array::len($existing_group) = 1 {
            CREATE youtube_subscription_group_member SET
                subscription_id = $id, group_id = $existing_group[0], created_at_ms = $now RETURN NONE;
        };
    };
};
"#;

const SET_YOUTUBE_STATUS: &str = r#"
BEGIN TRANSACTION;
LET $id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
LET $source = type::record('youtube_subscription', $id);
LET $found = $source.vv_id != NONE;
LET $cancelled = IF $found AND $status = 'deleted' {
    UPDATE $jobs.map(|$job| type::record('job', $job))
        SET status='canceled', finished_at_ms=$now, error='Subscription marked deleted',
            trial_claim_nonce=NULL
        WHERE type='youtube_subscription_refresh_v1' AND status IN ['queued','running']
        RETURN VALUE vv_id
} ELSE { [] };
FOR $job IN $cancelled { DELETE type::record('job_selected_download', $job) RETURN NONE; };
IF $found {
    UPDATE $source SET source_status=$status, source_status_changed_at_ms=$now,
        source_status_change_source=$actor, active=IF $status='normal' { 1 } ELSE { 0 },
        stopped_by=IF $status='normal' { NULL } ELSE IF (stopped_at_ms ?? NULL) = NULL { $actor } ELSE { stopped_by },
        stopped_at_ms=IF $status='normal' { NULL } ELSE { stopped_at_ms ?? $now },
        consecutive_failures=IF $status='normal' { 0 } ELSE { consecutive_failures },
        last_error_at_ms=IF $status='normal' { NULL } ELSE { last_error_at_ms },
        last_error_message=IF $status='normal' { NULL } ELSE { last_error_message },
        next_allowed_refresh_at_ms=IF $status='normal' { NULL } ELSE { next_allowed_refresh_at_ms },
        hold_reason=IF $status='normal' { NULL } ELSE { hold_reason },
        attention_reason=IF $status='normal' { NULL } ELSE { attention_reason },
        updated_at_ms=$now RETURN NONE;
};
RETURN { found: $found, cancelled: array::len($cancelled) };
COMMIT TRANSACTION;
"#;

impl SurrealTrial {
    pub fn desktop_youtube_subscriptions(
        &self,
        paths: &AppPaths,
    ) -> Result<Vec<YoutubeSubscriptionRow>, String> {
        let mut rows = self.read_youtube_subscriptions(paths, None)?;
        rows.sort_by(|left, right| {
            source_rank(&left.source_status)
                .cmp(&source_rank(&right.source_status))
                .then_with(|| right.active.cmp(&left.active))
                .then_with(|| right.updated_at_ms.cmp(&left.updated_at_ms))
                .then_with(|| right.created_at_ms.cmp(&left.created_at_ms))
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(rows)
    }

    pub fn desktop_youtube_subscription(
        &self,
        paths: &AppPaths,
        id: &str,
    ) -> Result<Option<YoutubeSubscriptionRow>, String> {
        Ok(self.read_youtube_subscriptions(paths, Some(id))?.pop())
    }

    pub fn desktop_find_known_youtube_subscription(
        &self, paths: &AppPaths, source_url: &str,
    ) -> Result<Option<YoutubeSubscriptionRow>, String> {
        let source_url = subscriptions::normalize_youtube_url(source_url.to_owned())
            .map_err(|error| error.to_string())?;
        self.find_youtube_subscription(paths, &source_url)
    }

    fn find_youtube_subscription(
        &self, paths: &AppPaths, source_url: &str,
    ) -> Result<Option<YoutubeSubscriptionRow>, String> {
        let rows = self.query(
            "SELECT vv_id, source_url FROM youtube_subscription ORDER BY source_url;",
            json!({}),
        )?;
        let candidates = rows.first().and_then(Value::as_array).ok_or("Missing YouTube subscriptions")?;
        let identity = subscriptions::youtube_subscription_source_identity(source_url);
        let matches_identity = |row: &&Value| {
            identity.as_ref().is_some_and(|identity| {
                row["source_url"].as_str()
                    .and_then(subscriptions::youtube_subscription_source_identity).as_ref() == Some(identity)
            })
        };
        let matched = candidates.iter().find(|row| row["source_url"] == source_url)
            .or_else(|| candidates.iter().find(matches_identity));
        match matched {
            Some(row) => self.desktop_youtube_subscription(paths, row["vv_id"].as_str().ok_or("Missing subscription ID")?),
            None => Ok(None),
        }
    }

    pub fn desktop_save_youtube_subscription(
        &self, paths: &AppPaths, mut request: YoutubeSubscriptionUpsert, subscribe: bool,
    ) -> Result<YoutubeSubscriptionSubscribeResult, String> {
        request.auth_session_input = copy_session_input(paths, request.auth_session_input)?;
        let request = subscriptions::normalize_copied_upsert(request).map_err(|error| error.to_string())?;
        if subscribe && request.id.is_some() {
            return Err("New subscription cannot specify an existing ID".into());
        }
        // Adding a known source again never makes a second subscription; it restarts a stopped one.
        let known = if request.id.is_none() { self.restart_on_adding_again("youtube", &request.source_url)? } else { None };
        if let Some((id, restarted)) = known.filter(|(_, restarted)| subscribe || *restarted) {
            return Ok(YoutubeSubscriptionSubscribeResult {
                subscription: self.desktop_youtube_subscription(paths, &id)?.ok_or("Missing known YouTube subscription")?,
                disposition: if restarted { YoutubeSubscriptionSubscribeDisposition::Restarted }
                    else { YoutubeSubscriptionSubscribeDisposition::AlreadyKnown },
            });
        }
        let _writer = self.lock_trial_work()?;
        self.validate_subscription_library(request.library_id.as_deref())?;
        let matched = self.subscription_by_exact_source("youtube_subscription", &request.source_url)?;
        let (id, merge) = choose_subscription_id(request.id.as_deref(), matched.as_deref())?;
        let secret = checked_session_path(paths, "youtube", &id, request.auth_session_input.is_some(), request.clear_auth_session)?;
        let fields = json!({
            "title": text_bound(&request.title),
            "source_url": text_bound(&request.source_url),
            "folder_map": text_bound(&request.folder_map),
            "output_dir_override": request.output_dir_override.as_deref().map(text_bound),
            "library_id": request.library_id.as_deref().map(id_bound),
            "use_browser_cookies": i64::from(request.use_browser_cookies),
            "browser_cookie_source": request.browser_cookie_source.as_deref().map(text_bound),
            "active": i64::from(request.active),
            "preset_id": request.preset_id.as_deref().map(id_bound),
            "refresh_interval_minutes": request.refresh_interval_minutes,
        });
        self.save_provider_subscription(
            "youtube_subscription", &id, merge, fields,
            json!({"source_status":"normal","consecutive_failures":0}),
            group_bindings(request.group_ids),
        )?;
        apply_subscription_session(secret, request.auth_session_input.as_deref())?;
        let subscription = self.desktop_youtube_subscription(paths, &id)?.ok_or("Missing saved YouTube subscription")?;
        Ok(YoutubeSubscriptionSubscribeResult { subscription, disposition: YoutubeSubscriptionSubscribeDisposition::Created })
    }

    fn validate_subscription_library(&self, library_id: Option<&str>) -> Result<(), String> {
        if let Some(id) = library_id {
            let active = self.query(
                "SELECT VALUE vv_id FROM video_library
                 WHERE <string>vv_id = string::slice($id,1) AND active IN [1,true] LIMIT 1;",
                json!({"id":text_bound(id)}),
            )?;
            if !active.first().and_then(Value::as_array).is_some_and(|rows| rows.len() == 1) {
                return Err("Video library not found or disabled".into());
            }
        }
        Ok(())
    }

    pub fn desktop_set_youtube_subscription_library(
        &self, paths: &AppPaths, id: &str, library_id: Option<&str>,
    ) -> Result<YoutubeSubscriptionRow, String> {
        let library_id = library_id.map(str::trim).filter(|value| !value.is_empty());
        let _writer = self.lock_trial_work()?;
        self.validate_subscription_library(library_id)?;
        let (bound, uuid_reference) = subscription_key(id);
        self.query(r#"
            LET $id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
            LET $library = IF $library_bound != NULL {
                IF type::is_uuid($library_bound) { $library_bound } ELSE { string::slice($library_bound, 1) }
            } ELSE { NULL };
            UPDATE type::record('youtube_subscription',$id)
                SET library_id=$library, updated_at_ms=$now RETURN NONE;
        "#, json!({"bound":bound,"uuid_reference":uuid_reference,
                    "library_bound":library_id.map(id_bound),"now":now_ms()}))?;
        self.desktop_youtube_subscription(paths, id)?.ok_or_else(|| "YouTube subscription not found".into())
    }

    /// `actor` is recorded as `source_status_change_source`, with the SQLite values:
    /// `subscriptions::YOUTUBE_SUBSCRIPTION_STATUS_ACTOR_OPERATOR` or `_ASSISTANT`.
    pub fn desktop_set_youtube_subscription_status(
        &self, paths: &AppPaths, id: &str, status: &str, actor: &str,
    ) -> Result<YoutubeSubscriptionStatusChangeReceipt, String> {
        let id = id.trim();
        let status = status.trim().to_ascii_lowercase();
        if !matches!(status.as_str(), "normal" | "deleted") {
            return Err("Manual subscription status must be normal or deleted".into());
        }
        let actor = actor.trim().to_ascii_lowercase();
        if !matches!(
            actor.as_str(),
            subscriptions::YOUTUBE_SUBSCRIPTION_STATUS_ACTOR_OPERATOR
                | subscriptions::YOUTUBE_SUBSCRIPTION_STATUS_ACTOR_ASSISTANT
        ) {
            return Err("Manual subscription status actor must be operator or assistant".into());
        }
        let (bound, uuid_reference) = subscription_key(id);
        let _writer = self.lock_trial_work()?;
        let jobs = if status == "deleted" {
            let rows = self.query(
                "SELECT vv_id, params_json FROM job WHERE type='youtube_subscription_refresh_v1'
                    AND status IN ['queued','running'];", json!({}),
            )?;
            rows.first().and_then(Value::as_array).ok_or("Missing queued YouTube refreshes")?.iter()
                .filter_map(|row| {
                    let params: Value = serde_json::from_str(row["params_json"].as_str()?).ok()?;
                    (params["subscription_id"].as_str() == Some(id)).then(|| row["vv_id"].as_str().map(str::to_owned)).flatten()
                }).collect()
        } else {
            Vec::new()
        };
        let results = self.query(SET_YOUTUBE_STATUS, json!({
            "bound":bound,"uuid_reference":uuid_reference,"status":status,"actor":actor,"jobs":jobs,"now":now_ms(),
        }))?;
        let canceled_refresh_jobs = results.iter().find_map(|row| {
            (row["found"] == true).then(|| row["cancelled"].as_u64()).flatten()
        }).ok_or("YouTube subscription not found")? as usize;
        let subscription = self.desktop_youtube_subscription(paths, id)?.ok_or("YouTube subscription not found")?;
        Ok(YoutubeSubscriptionStatusChangeReceipt { subscription, canceled_refresh_jobs })
    }

    /// Archive members per subscription, counted from the members themselves: the worker adds a
    /// member for every finished subscription download without touching the rollup table, which
    /// therefore lags here (on the migrated data the two agree exactly).
    pub fn desktop_youtube_archive_stats(&self) -> Result<HashMap<String, usize>, String> {
        let values = self.query(
            "SELECT subscription_id, count() AS video_count
             FROM youtube_subscription_archive_member GROUP BY subscription_id;", json!({}),
        )?;
        values.first().and_then(Value::as_array).ok_or("Missing YouTube archive stats")?.iter()
            .map(|row| {
                let id = row["subscription_id"].as_str().ok_or("Missing archive subscription ID")?;
                let count = row["video_count"].as_u64().ok_or("Invalid archive count")? as usize;
                Ok((id.to_owned(), count))
            }).collect()
    }

    pub fn desktop_youtube_subscription_output(
        &self, paths: &AppPaths, id: &str,
    ) -> Result<PathBuf, String> {
        let row = self.desktop_youtube_subscription(paths, id)?.ok_or("YouTube subscription not found")?;
        self.youtube_output_dir(paths, &row.folder_map, row.output_dir_override.as_deref(), row.library_id.as_deref())
    }

    pub fn desktop_preview_youtube_subscription_output(
        &self, paths: &AppPaths, request: YoutubeSubscriptionOutputPreviewRequest,
    ) -> Result<YoutubeSubscriptionOutputPreview, String> {
        let request = subscriptions::normalize_copied_upsert(YoutubeSubscriptionUpsert {
            id: None, title: request.title, source_url: request.source_url,
            folder_map: request.folder_map, output_dir_override: request.output_dir_override,
            library_id: request.library_id, use_browser_cookies: false, browser_cookie_source: None,
            auth_session_input: None, clear_auth_session: false, active: true,
            preset_id: None, group_ids: Vec::new(), refresh_interval_minutes: None,
        }).map_err(|error| error.to_string())?;
        self.validate_subscription_library(request.library_id.as_deref())?;
        let directory = self.youtube_output_dir(
            paths, &request.folder_map, request.output_dir_override.as_deref(), request.library_id.as_deref(),
        )?;
        Ok(YoutubeSubscriptionOutputPreview {
            path: directory.to_string_lossy().into_owned(),
            exists: crate::paths::path_is_dir_bounded(&directory, Duration::from_millis(700)),
            uses_output_override: request.output_dir_override.is_some(),
        })
    }

    pub(crate) fn youtube_output_dir(
        &self, paths: &AppPaths, folder: &str, output: Option<&str>, library: Option<&str>,
    ) -> Result<PathBuf, String> {
        if let Some(output) = output {
            let output = PathBuf::from(output);
            return Ok(if output.is_absolute() { output } else { paths.host_download_dir().join(output) });
        }
        let root = if let Some(library) = library {
            self.query(
                "SELECT VALUE root_path FROM video_library WHERE <string>vv_id = string::slice($id,1) LIMIT 1;",
                json!({"id":text_bound(library)}),
            )?.into_iter().find_map(|rows| rows.get(0).and_then(Value::as_str).map(PathBuf::from))
        } else { None };
        let root = match root {
            Some(root) => root,
            None => crate::video_libraries::default_video_library_root(paths).map_err(|error| error.to_string())?,
        };
        Ok(root.join(subscriptions::sanitize_folder_map(folder)))
    }

    fn read_youtube_subscriptions(
        &self,
        paths: &AppPaths,
        id: Option<&str>,
    ) -> Result<Vec<YoutubeSubscriptionRow>, String> {
        let values = self.subscription_rows(
            "youtube_subscription", YOUTUBE_FIELDS, id, YOUTUBE_WITH_GROUPS,
        )?;
        let mut rows: Vec<YoutubeSubscriptionRow> = parse_rows(values, &["active", "use_browser_cookies"])?;
        let cookies = subscription_cookie_ids(paths, "youtube");
        for row in &mut rows {
            row.auth_session_configured = cookies.contains(&row.id);
            row.group_ids.sort_unstable();
            row.next_check_at_ms = compute_next_check_at_ms(
                row.last_queued_at_ms, row.refresh_interval_minutes, row.next_allowed_refresh_at_ms,
                row.consecutive_failures,
            );
        }
        Ok(rows)
    }

    pub fn desktop_youtube_subscription_groups(&self) -> Result<Vec<YoutubeSubscriptionGroupRow>, String> {
        let rows = self.subscription_rows(
            "youtube_subscription_group", "vv_id AS id, name, created_at_ms, updated_at_ms",
            None, RETURN_ROWS,
        )?;
        let mut groups: Vec<YoutubeSubscriptionGroupRow> = parse_rows(rows, &[])?;
        groups.sort_by(|left, right| {
            left.name.to_ascii_lowercase().cmp(&right.name.to_ascii_lowercase())
                .then_with(|| left.created_at_ms.cmp(&right.created_at_ms))
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(groups)
    }

    pub fn desktop_save_youtube_group(
        &self, group: YoutubeSubscriptionGroupUpsert,
    ) -> Result<YoutubeSubscriptionGroupRow, String> {
        let name = group.name.trim();
        if name.is_empty() {
            return Err("Group name cannot be empty".into());
        }
        let name: String = name.chars().take_while({
            let mut bytes = 0;
            move |character| { bytes += character.len_utf8(); bytes <= 100 }
        }).collect();
        let id = group.id.as_deref().map(str::trim).filter(|id| !id.is_empty())
            .map(str::to_owned).unwrap_or_else(|| Uuid::new_v4().to_string());
        let _writer = self.lock_trial_work()?;
        self.query(r#"
            BEGIN TRANSACTION;
            LET $id = IF $uuid_reference { $bound } ELSE { string::slice($bound,1) };
            LET $matches = SELECT VALUE id FROM youtube_subscription_group WHERE <string>vv_id = <string>$id LIMIT 1;
            LET $target = $matches[0] ?? type::record('youtube_subscription_group',$id);
            UPSERT $target SET vv_id=$id, name=string::slice($name,1),
                created_at_ms=created_at_ms ?? $now, updated_at_ms=$now RETURN NONE;
            COMMIT TRANSACTION;
        "#, group_update_parameters(&id, &name))?;
        self.desktop_youtube_subscription_groups()?.into_iter().find(|row| row.id == id)
            .ok_or_else(|| "Missing saved YouTube subscription group".into())
    }

    pub fn desktop_delete_youtube_group(&self, id: &str) -> Result<(), String> {
        let _writer = self.lock_trial_work()?;
        self.query(r#"
            BEGIN TRANSACTION;
            LET $id = string::slice($bound, 1);
            DELETE youtube_subscription_group_member WHERE <string>group_id = $id RETURN NONE;
            DELETE youtube_subscription_group WHERE <string>vv_id = $id RETURN NONE;
            COMMIT TRANSACTION;
        "#, json!({"bound":text_bound(id)})).map(|_| ())
    }

    pub fn desktop_set_youtube_groups_for_subscription(
        &self, paths: &AppPaths, id: &str, groups: Vec<String>,
    ) -> Result<Vec<String>, String> {
        let _writer = self.lock_trial_work()?;
        let (bound, uuid_reference) = subscription_key(id);
        self.query(&format!(r#"
            BEGIN TRANSACTION;
            LET $id = IF $uuid_reference {{ $bound }} ELSE {{ string::slice($bound, 1) }};
            IF type::record('youtube_subscription',$id).vv_id != NONE {{ {REPLACE_GROUP_MEMBERSHIPS} }};
            COMMIT TRANSACTION;
        "#), json!({"bound":bound,"uuid_reference":uuid_reference,
                     "groups":group_bindings(groups),"now":now_ms()}))?;
        self.desktop_youtube_subscription(paths, id)?.map(|row| row.group_ids)
            .ok_or_else(|| "YouTube subscription not found".into())
    }

    pub fn desktop_clear_youtube_group_memberships(&self) -> Result<usize, String> {
        let _writer = self.lock_trial_work()?;
        let rows = self.query(
            "DELETE youtube_subscription_group_member RETURN BEFORE;", json!({}),
        )?;
        rows.first().and_then(Value::as_array).map(Vec::len).ok_or_else(|| "Missing removed group memberships".into())
    }

    pub fn desktop_instagram_subscriptions(
        &self,
        paths: &AppPaths,
    ) -> Result<Vec<InstagramSubscriptionRow>, String> {
        let mut rows = self.read_instagram_subscriptions(paths, None)?;
        rows.sort_by(|left, right| {
            right.active.cmp(&left.active)
                .then_with(|| right.updated_at_ms.cmp(&left.updated_at_ms))
                .then_with(|| right.created_at_ms.cmp(&left.created_at_ms))
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(rows)
    }

    pub fn desktop_instagram_subscription(
        &self,
        paths: &AppPaths,
        id: &str,
    ) -> Result<Option<InstagramSubscriptionRow>, String> {
        Ok(self.read_instagram_subscriptions(paths, Some(id))?.pop())
    }

    pub fn desktop_save_instagram_subscription(
        &self, paths: &AppPaths, mut request: InstagramSubscriptionUpsert, subscribe: bool,
    ) -> Result<InstagramSubscriptionRow, String> {
        request.auth_session_input = copy_session_input(paths, request.auth_session_input)?;
        let request = instagram_subscriptions::normalize_copied_upsert(request).map_err(|error| error.to_string())?;
        let known = if request.id.is_none() { self.restart_on_adding_again("instagram", &request.source_url)? } else { None };
        if let Some((id, _)) = known.filter(|(_, restarted)| subscribe || *restarted) {
            return self.desktop_instagram_subscription(paths, &id)?.ok_or_else(|| "Missing saved Instagram subscription".into());
        }
        let _writer = self.lock_trial_work()?;
        let matched = self.subscription_by_exact_source("instagram_subscription", &request.source_url)?;
        if let Some(id) = matched.as_deref().filter(|_| subscribe && request.id.is_none()) {
            return self.desktop_instagram_subscription(paths, id)?.ok_or("Missing saved Instagram subscription".into());
        }
        let (id, merge) = choose_subscription_id(request.id.as_deref(), matched.as_deref())?;
        let secret = checked_session_path(paths, "instagram", &id, request.auth_session_input.is_some(), request.clear_auth_session)?;
        let fields = json!({
            "title":text_bound(&request.title), "source_url":text_bound(&request.source_url),
            "folder_map":text_bound(&request.folder_map), "output_dir_override":request.output_dir_override.as_deref().map(text_bound),
            "use_browser_cookies":i64::from(request.use_browser_cookies), "browser_cookie_source":request.browser_cookie_source.as_deref().map(text_bound),
            "active":i64::from(request.active), "refresh_interval_minutes":request.refresh_interval_minutes,
            "max_items_per_refresh":request.max_items_per_refresh, "include_posts":i64::from(request.include_posts),
            "include_reels":i64::from(request.include_reels), "include_stories":i64::from(request.include_stories),
        });
        self.save_provider_subscription(
            "instagram_subscription", &id, merge, fields, profile_defaults("instaloader"), Vec::new(),
        )?;
        apply_subscription_session(secret, request.auth_session_input.as_deref())?;
        self.desktop_instagram_subscription(paths, &id)?.ok_or_else(|| "Missing saved Instagram subscription".into())
    }

    pub fn desktop_archive_instagram_subscription(&self, id: &str) -> Result<(), String> {
        self.archive_profile_subscription("instagram_subscription", "Instagram", id)
    }

    pub fn desktop_instagram_subscription_output(&self, paths: &AppPaths, id: &str) -> Result<PathBuf, String> {
        let row = self.desktop_instagram_subscription(paths, id)?.ok_or("Instagram subscription not found")?;
        instagram_subscriptions::instagram_subscription_output_dir(paths, &row).map_err(|error| error.to_string())
    }

    fn read_instagram_subscriptions(
        &self,
        paths: &AppPaths,
        id: Option<&str>,
    ) -> Result<Vec<InstagramSubscriptionRow>, String> {
        let values = self.subscription_rows(
            "instagram_subscription", INSTAGRAM_FIELDS, id, RETURN_ROWS,
        )?;
        let mut rows: Vec<InstagramSubscriptionRow> = parse_rows(
            values, &["active", "use_browser_cookies", "include_posts", "include_reels", "include_stories"],
        )?;
        let cookies = subscription_cookie_ids(paths, "instagram");
        for row in &mut rows {
            row.auth_session_configured = cookies.contains(&row.id);
        }
        Ok(rows)
    }

    pub fn desktop_tiktok_subscriptions(&self) -> Result<Vec<TiktokSubscriptionRow>, String> {
        let mut rows = self.read_tiktok_subscriptions(None)?;
        rows.sort_by(|left, right| {
            right.active.cmp(&left.active)
                .then_with(|| right.updated_at_ms.cmp(&left.updated_at_ms))
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(rows)
    }

    pub fn desktop_tiktok_subscription(&self, id: &str) -> Result<Option<TiktokSubscriptionRow>, String> {
        Ok(self.read_tiktok_subscriptions(Some(id))?.pop())
    }

    pub fn desktop_save_tiktok_subscription(
        &self, request: TiktokSubscriptionUpsert, subscribe: bool,
    ) -> Result<TiktokSubscriptionRow, String> {
        let request = tiktok_subscriptions::normalize_upsert(request).map_err(|error| error.to_string())?;
        let known = if request.id.is_none() { self.restart_on_adding_again("tiktok", &request.source_url)? } else { None };
        if let Some((id, _)) = known.filter(|(_, restarted)| subscribe || *restarted) {
            return self.desktop_tiktok_subscription(&id)?.ok_or_else(|| "Missing saved TikTok subscription".into());
        }
        let _writer = self.lock_trial_work()?;
        let matched = self.subscription_by_exact_source("tiktok_subscription", &request.source_url)?;
        if let Some(id) = matched.as_deref().filter(|_| subscribe && request.id.is_none()) {
            return self.desktop_tiktok_subscription(id)?.ok_or("Missing saved TikTok subscription".into());
        }
        let (id, merge) = choose_subscription_id(request.id.as_deref(), matched.as_deref())?;
        let fields = json!({
            "title":text_bound(&request.title), "source_url":text_bound(&request.source_url),
            "folder_map":text_bound(&request.folder_map), "output_dir_override":request.output_dir_override.as_deref().map(text_bound),
            "use_browser_cookies":i64::from(request.use_browser_cookies), "browser_cookie_source":request.browser_cookie_source.as_deref().map(text_bound),
            "active":i64::from(request.active), "refresh_interval_minutes":request.interval,
            "max_items_per_refresh":request.max_items,
            "provider_version":text_bound(&crate::pinned_dependency_manifest::manifest().yt_dlp_windows.version),
        });
        self.save_provider_subscription(
            "tiktok_subscription", &id, merge, fields, profile_defaults("yt-dlp"), Vec::new(),
        )?;
        self.desktop_tiktok_subscription(&id)?.ok_or_else(|| "Missing saved TikTok subscription".into())
    }

    pub fn desktop_archive_tiktok_subscription(&self, id: &str) -> Result<(), String> {
        self.archive_profile_subscription("tiktok_subscription", "TikTok", id)
    }

    fn archive_profile_subscription(&self, table: &str, provider: &str, id: &str) -> Result<(), String> {
        let (bound, uuid_reference) = subscription_key(id);
        let _writer = self.lock_trial_work()?;
        let result = self.query(
            ARCHIVE_PROFILE,
            json!({"table":table,"bound":bound,"uuid_reference":uuid_reference,"now":now_ms()}),
        )?;
        let ids = result.get(1).and_then(Value::as_array).ok_or("Missing archived subscription result")?;
        if ids.as_slice() != [json!(id)] {
            return Err(format!("{provider} subscription not found: {id}"));
        }
        Ok(())
    }

    fn read_tiktok_subscriptions(&self, id: Option<&str>) -> Result<Vec<TiktokSubscriptionRow>, String> {
        let values = self.subscription_rows("tiktok_subscription", TIKTOK_FIELDS, id, RETURN_ROWS)?;
        parse_rows(values, &["active", "use_browser_cookies"])
    }

    pub fn desktop_image_subscriptions(&self) -> Result<Vec<ImageSubscriptionRow>, String> {
        let mut rows = self.read_image_subscriptions(None)?;
        rows.sort_by(|left, right| {
            right.active.cmp(&left.active)
                .then_with(|| left.title.to_ascii_lowercase().cmp(&right.title.to_ascii_lowercase()))
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(rows)
    }

    pub fn desktop_image_subscription(&self, id: &str) -> Result<Option<ImageSubscriptionRow>, String> {
        Ok(self.read_image_subscriptions(Some(id))?.pop())
    }

    pub fn desktop_upsert_image_subscription(
        &self,
        request: ImageSubscriptionUpsert,
    ) -> Result<ImageSubscriptionRow, String> {
        let request = validate_image_subscription(request).map_err(|error| error.to_string())?;
        if request.id.is_none() {
            if let Some((id, _)) = self.restart_on_adding_again("image", &request.source_url)? {
                return self.desktop_image_subscription(&id)?.ok_or_else(|| "Missing saved image subscription".into());
            }
        }
        let edit = request.id.as_deref().map(subscription_key);
        let params = json!({
            "edit_bound": edit.as_ref().map(|(bound, _)| bound),
            "uuid_reference": edit.as_ref().is_some_and(|(_, uuid_reference)| *uuid_reference),
            "proposed_id": Uuid::new_v4().to_string(),
            "now": now_ms(),
            "request": {
                "title_bound": format!("~{}", request.title),
                "source_bound": format!("~{}", request.source_url),
                "source_kind": request.source_kind,
                "output_bound": request.output_dir.map(|value| format!("~{value}")),
                "active": i64::from(request.active),
                "interval": request.interval,
                "max_pages": request.max_pages,
                "delay_ms": request.delay_ms,
                "allow_cross_domain": i64::from(request.allow_cross_domain),
                "follow_content_links": i64::from(request.follow_content_links),
                "keywords_bound": format!("~{}", request.keywords_json),
            }
        });
        let _writer = self.lock_trial_work()?;
        self.query(IMAGE_SOURCE_INDEX, json!({}))?;
        let result = self.query(
            &format!("{UPSERT_IMAGE} LET $rows = SELECT {IMAGE_FIELDS} FROM $saved; {IMAGE_WITH_JOB_STATUS} COMMIT;"),
            params,
        )?;
        let payload = result.into_iter().find(Value::is_array).ok_or("Missing saved image subscription")?;
        let rows: Vec<Value> = serde_json::from_value(payload).map_err(|_| "Invalid saved image subscription")?;
        let mut rows = parse_image_subscriptions(rows)?;
        if rows.len() != 1
            || rows[0].source_url != request.source_url
            || request.id.as_ref().is_some_and(|id| id != &rows[0].id)
        {
            return Err("Saved image subscription did not match the requested source".into());
        }
        Ok(rows.remove(0))
    }

    pub fn desktop_archive_image_subscription(&self, id: &str) -> Result<(), String> {
        let (bound, uuid_reference) = subscription_key(id);
        let _writer = self.lock_trial_work()?;
        let result = self.query(ARCHIVE_IMAGE, json!({
            "bound":bound,"uuid_reference":uuid_reference,"now":now_ms()
        }))?;
        let ids = result.get(1).and_then(Value::as_array).ok_or("Missing archived image subscription result")?;
        if ids.as_slice() == [json!(id)] {
            return Ok(());
        }
        Err(format!("Image subscription not found: {id}"))
    }

    fn read_image_subscriptions(&self, id: Option<&str>) -> Result<Vec<ImageSubscriptionRow>, String> {
        let rows = self.subscription_rows("image_subscription", IMAGE_FIELDS, id, IMAGE_WITH_JOB_STATUS)?;
        parse_image_subscriptions(rows)
    }

    fn subscription_by_exact_source(&self, table: &str, url: &str) -> Result<Option<String>, String> {
        let rows = self.query(
            &format!("SELECT VALUE vv_id FROM {table} WHERE source_url=string::slice($url, 1) LIMIT 2;"),
            json!({"url":text_bound(url)}),
        )?;
        let values = rows.first().and_then(Value::as_array).ok_or("Missing subscription lookup")?;
        match values.as_slice() {
            [] => Ok(None),
            [id] => id.as_str().map(|value| Some(value.to_owned())).ok_or_else(|| "Invalid subscription ID".into()),
            _ => Err("Multiple subscriptions use this source URL".into()),
        }
    }

    fn save_provider_subscription(
        &self, table: &str, id: &str, merge: bool, fields: Value, defaults: Value, groups: Vec<String>,
    ) -> Result<(), String> {
        let (bound, uuid_reference) = subscription_key(id);
        let memberships = if table == "youtube_subscription" { REPLACE_GROUP_MEMBERSHIPS } else { "" };
        self.query(&format!(r#"
            BEGIN TRANSACTION;
            LET $id = IF $uuid_reference {{ $bound }} ELSE {{ string::slice($bound,1) }};
            LET $target = type::record($table,$id);
            {SAVE_PROVIDER_SUBSCRIPTION}
            {memberships}
            COMMIT TRANSACTION;
        "#), json!({
            "table":table,"bound":bound,"uuid_reference":uuid_reference,"merge":merge,
            "fields":fields,"defaults":defaults,"groups":groups,"now":now_ms(),
        })).map(|_| ())
    }

    fn subscription_rows(
        &self,
        table: &str,
        fields: &str,
        id: Option<&str>,
        after_select: &str,
    ) -> Result<Vec<Value>, String> {
        let (source, id_expression, parameters) = if let Some(id) = id {
            let (bound, uuid_reference) = subscription_key(id);
            (
                format!("type::record('{table}', $id)"),
                "IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) }",
                json!({"uuid_reference": uuid_reference, "bound": bound}),
            )
        } else {
            (table.to_owned(), "NONE", json!({}))
        };
        let sql = format!(r#"
LET $read = |$id| {{
    LET $rows = SELECT {fields} FROM {source};
    {after_select}
}};
RETURN $read({id_expression});
"#);
        let payload = self.query(&sql, parameters)?.pop().ok_or("Missing subscription response")?;
        let values: Vec<Value> = serde_json::from_value(payload).map_err(|_| "Invalid subscription response")?;
        if let Some(id) = id {
            if values.len() > 1 || values.first().is_some_and(|row| row["id"].as_str() != Some(id)) {
                return Err("Native subscription lookup did not match the requested ID".into());
            }
        }
        Ok(values)
    }
}

fn text_bound(value: &str) -> String {
    format!("~{value}")
}

fn id_bound(value: &str) -> String {
    subscription_key(value).0
}

fn group_bindings(groups: Vec<String>) -> Vec<String> {
    let mut groups: Vec<_> = groups.iter().map(|value| value.trim()).filter(|value| !value.is_empty())
        .map(text_bound).collect();
    groups.sort_unstable();
    groups.dedup();
    groups
}

fn group_update_parameters(id: &str, name: &str) -> Value {
    let (bound, uuid_reference) = subscription_key(id);
    json!({"bound":bound,"uuid_reference":uuid_reference,"name":text_bound(name),"now":now_ms()})
}

fn choose_subscription_id(request: Option<&str>, matched: Option<&str>) -> Result<(String, bool), String> {
    match (request, matched) {
        (Some(id), Some(existing)) if id != existing => Err("Another subscription already uses this source URL".into()),
        (Some(id), _) => Ok((id.to_owned(), false)),
        (None, Some(id)) => Ok((id.to_owned(), true)),
        (None, None) => Ok((Uuid::new_v4().to_string(), false)),
    }
}

fn profile_defaults(provider: &str) -> Value {
    json!({
        "provider_name":provider, "capability_epoch":1, "consecutive_failures":0,
        "consecutive_successes":0, "last_canonical_discovery_count":0,
    })
}

fn copy_session_input(paths: &AppPaths, input: Option<String>) -> Result<Option<String>, String> {
    let Some(value) = input else { return Ok(None); };
    let candidate = Path::new(value.trim());
    let absolute = candidate.is_absolute();
    let relative_file = !value.contains(['\r', '\n', '=']) && candidate.extension().is_some();
    if absolute || relative_file {
        let candidate = if absolute { candidate.to_path_buf() } else { paths.base_dir.join(candidate) };
        // A copy reads only inside its own profile; the installed profile reads the chosen file.
        let file = if crate::surreal_desktop_localization::self_contained_profile(paths) {
            crate::surreal_desktop_localization::localization_profile_file(paths, &candidate.to_string_lossy())
                .map_err(|_| "Session file must be inside the isolated profile")?
        } else {
            candidate.canonicalize().map_err(|_| "The chosen session file does not exist")?
        };
        return crate::jobs::read_exact_saved_cookie_file(&file).map_err(|error| error.to_string())?
            .map(Some).ok_or_else(|| "Choose a regular unlinked session file under 1 MiB".into());
    }
    Ok(Some(value))
}

fn checked_session_path(
    paths: &AppPaths, provider: &str, id: &str, save: bool, clear: bool,
) -> Result<Option<PathBuf>, String> {
    if !save && !clear { return Ok(None); }
    if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')) {
        return Err("Invalid subscription ID for a saved session".into());
    }
    let parts = ["secrets", "subscriptions", provider];
    let mut directory = paths.base_dir.clone();
    for part in parts {
        directory.push(part);
        match fs::symlink_metadata(&directory) {
            Ok(_) if !is_ordinary_path(&directory, true) => return Err("Redirected subscription session directory".into()),
            Ok(_) => {},
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(_) => return Err("Could not inspect subscription session directory".into()),
        }
    }
    let path = paths.subscription_secrets_dir().join(provider).join(format!("{id}.cookie.txt"));
    match fs::symlink_metadata(&path) {
        Ok(_) if !is_ordinary_path(&path, false) => Err("Redirected subscription session file".into()),
        Ok(_) => Ok(Some(path)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(save.then_some(path)),
        Err(_) => Err("Could not inspect subscription session file".into()),
    }
}

fn apply_subscription_session(path: Option<PathBuf>, input: Option<&str>) -> Result<(), String> {
    let Some(path) = path else { return Ok(()); };
    match input {
        Some(input) => crate::persistence::atomic_write_private_text(&path, &format!("{input}\n"))
            .map_err(|_| "Subscription was saved, but its session could not be written".into()),
        None => match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err("Subscription was saved, but its session could not be cleared".into()),
        },
    }
}

fn subscription_key(id: &str) -> (String, bool) {
    let uuid_reference = Uuid::parse_str(id).is_ok_and(|value| value.to_string() == id);
    let bound = if uuid_reference { id.to_owned() } else { format!("~{id}") };
    (bound, uuid_reference)
}

fn parse_image_subscriptions(mut rows: Vec<Value>) -> Result<Vec<ImageSubscriptionRow>, String> {
    for row in &mut rows {
        let keywords = row["skip_url_keywords_json"].as_str().ok_or("Missing image subscription keywords")?;
        let keywords: Vec<String> = serde_json::from_str(keywords)
            .map_err(|_| "Invalid image subscription keywords")?;
        row["skip_url_keywords"] = json!(keywords);
    }
    parse_rows(rows, &["active", "allow_cross_domain", "follow_content_links"])
}

fn parse_rows<T: DeserializeOwned>(
    rows: Vec<Value>,
    boolean_fields: &[&str],
) -> Result<Vec<T>, String> {
    rows.into_iter().map(|mut row| {
        for &field in boolean_fields {
            let value = row[field].as_bool()
                .or_else(|| row[field].as_i64().map(|number| number != 0))
                .ok_or_else(|| format!("Invalid subscription flag: {field}"))?;
            row[field] = Value::Bool(value);
        }
        serde_json::from_value(row).map_err(|_| "Invalid subscription row".to_owned())
    }).collect()
}

fn source_rank(source_status: &str) -> u8 {
    match source_status {
        "deleted" => 2,
        "unavailable" => 1,
        _ => 0,
    }
}

fn subscription_cookie_ids(paths: &AppPaths, provider: &str) -> HashSet<String> {
    let mut dir = paths.base_dir.clone();
    for component in ["secrets", "subscriptions", provider] {
        dir.push(component);
        if !is_ordinary_path(&dir, true) {
            return HashSet::new();
        }
    }
    fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|entry| {
        let name = entry.file_name().into_string().ok()?;
        let id = name.strip_suffix(".cookie.txt")?;
        is_ordinary_path(&entry.path(), false).then(|| id.to_owned())
    }).collect()
}

fn is_ordinary_path(path: &Path, directory: bool) -> bool {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    if directory { metadata.is_dir() } else { metadata.is_file() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_subscription_session_file_is_read_inside_a_copy_and_anywhere_when_installed() {
        let (profile, outside, local) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = profile.path().canonicalize().unwrap();
        let external = outside.path().join("session.txt");
        fs::write(&external, "sessionid=external_fixture").unwrap();
        fs::write(root.join("session.txt"), "sessionid=copy_fixture").unwrap();
        let input = |path: &Path| Some(path.to_string_lossy().into_owned());
        let copy = AppPaths::new(root.clone());
        assert_eq!(copy_session_input(&copy, input(&root.join("session.txt"))).unwrap().unwrap(), "sessionid=copy_fixture");
        assert!(copy_session_input(&copy, input(&external)).unwrap_err().contains("inside the isolated profile"));
        let installed = AppPaths::installed(root, local.path().join("runtime"), "0.2.1").unwrap();
        assert_eq!(copy_session_input(&installed, input(&external)).unwrap().unwrap(), "sessionid=external_fixture");
        assert!(copy_session_input(&installed, input(&outside.path().join("missing.txt"))).unwrap_err().contains("does not exist"));
        assert_eq!(copy_session_input(&installed, Some("sessionid=pasted".into())).unwrap().unwrap(), "sessionid=pasted");
    }

    #[test]
    fn subscription_projection_decodes_sqlite_and_native_flags() {
        let rows: Vec<Value> = parse_rows(
            vec![json!({"active": 1, "use_browser_cookies": 0}),
                 json!({"active": false, "use_browser_cookies": true})],
            &["active", "use_browser_cookies"],
        ).unwrap();
        assert_eq!(rows, vec![json!({"active": true, "use_browser_cookies": false}),
                              json!({"active": false, "use_browser_cookies": true})]);
        assert!(source_rank("normal") < source_rank("unavailable"));
        assert!(source_rank("unavailable") < source_rank("deleted"));
    }

    #[test]
    fn subscription_auth_projection_only_recognizes_profile_local_cookie_files() {
        let fixture = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(fixture.path().to_path_buf());
        let dir = paths.youtube_subscription_secrets_dir();
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("sub.cookie.txt"), "isolated fixture bytes").unwrap();
        fs::create_dir(dir.join("folder.cookie.txt")).unwrap();
        fs::write(dir.join("unrelated.txt"), "unrelated").unwrap();
        assert_eq!(subscription_cookie_ids(&paths, "youtube"), HashSet::from(["sub".to_owned()]));
        assert!(subscription_cookie_ids(&paths, "instagram").is_empty());
    }
}
