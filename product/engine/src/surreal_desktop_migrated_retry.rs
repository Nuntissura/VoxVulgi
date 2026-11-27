//! Instagram, TikTok, direct and image downloads that came from the SQLite application have no
//! worker ticket. This gives one its ticket once its saved parameters, target, folder and sign-in
//! are known to be usable, as `installed_retry_ticket` does for YouTube. Nothing else of the row
//! changes; a download that cannot run says why on the job.

use serde_json::{json, Value};
use uuid::Uuid;

use crate::image_batch::ImageBatchRequest;
use crate::job_target_migration::download_target_key;
use crate::jobs::surreal_installed_profile;
use crate::library::{canonical_media_source, classify_direct_download_execution, CanonicalMediaSource};
use crate::paths::AppPaths;
use crate::surreal_desktop_jobs::exact_id_binding;
use crate::surreal_parity_installed_sources::saved_download_folder;
use crate::surreal_parity_runtime_settings::{installed_job_cookie_file, JobCookieFile};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_images::image_source_allowed;
use crate::surreal_trial_providers::Provider;
use crate::surreal_trial_work_store::{now_ms, result_rows};

const PAGE: usize = 64;

/// Why a download is not tried again: the code stored with the job and what it says. The window
/// has the same sentences (`jobWaitText.ts`).
const REASONS: [(&str, &str); 10] = [
    ("invalid_parameters", "its saved settings cannot be read"),
    ("missing_url", "no address is saved with it"),
    ("unsupported_url", "its saved address is not a video, post or page this version downloads"),
    ("missing_exact_identity", "its saved address does not match the video it belongs to"),
    ("explicit_output", "its saved folder cannot be used"),
    ("job_authentication", "its own saved sign-in cannot be used by this version"),
    ("recurring_download", "it belongs to a subscription but is not stored with one"),
    ("refresh_parent_invalid", "the check that found it is not recorded"),
    ("unsupported_job", "this version does not run this kind of job"),
    ("invalid_attempt", "its attempt number cannot be read"),
];

pub(crate) fn refusal(code: &str) -> String {
    let reason = REASONS.iter().find(|(known, _)| *known == code).map_or("its saved settings cannot be used", |(_, reason)| reason);
    format!("This download cannot be tried again: {reason}.")
}

/// What a checked retry publishes.
pub(crate) struct MigratedDownload {
    pub track: String,
    pub params: String,
    source: Option<CanonicalMediaSource>,
}

/// The Instagram or TikTok address of a download, from the page it belongs to: the saved media
/// address of a migrated download has expired.
pub(crate) fn provider_media_url(provider: Provider, params: &Value) -> Result<String, &'static str> {
    let saved = ["canonical_source_url", "url"].iter()
        .filter_map(|key| params[*key].as_str()).map(str::trim).find(|url| !url.is_empty())
        .ok_or("missing_url")?;
    let source = canonical_media_source(saved).filter(|source| source.service == provider.name()).ok_or("unsupported_url")?;
    provider.single_url(&source.canonical_url.replacen("http://", "https://", 1)).map_err(|_| "unsupported_url")
}

fn optional<'a>(value: &'a Value, valid: impl Fn(&'a Value) -> bool) -> bool {
    value.is_null() || valid(value)
}

/// Whether the row is a download of the SQLite application this build gives a ticket to.
pub(crate) fn is_migrated_download(job: &Value) -> bool {
    !job["vv_sqlite_rowid"].is_null() && match job["type"].as_str() {
        Some("download_direct_url") => !job["track"].as_str().unwrap_or_default().starts_with("youtube"),
        Some("download_image_batch") => true,
        _ => false,
    }
}

/// The subscription of an image job; its images are tried again by the next check of the source.
pub(crate) fn image_source_id(job: &Value) -> Option<String> {
    let params: Value = serde_json::from_str(job["params_json"].as_str()?).ok()?;
    params["source_subscription_id"].as_str().map(str::trim).filter(|id| !id.is_empty()).map(str::to_owned)
}

/// Installed profiles only: whether a migrated download has all it needs to run safely. `job` is
/// the stored row; its folder must be usable by name, storage is not touched.
pub(crate) fn migrated_download(paths: &AppPaths, job: &Value) -> Result<MigratedDownload, &'static str> {
    if !surreal_installed_profile(paths) || !is_migrated_download(job) {
        return Err("unsupported_job");
    }
    let id = job["vv_id"].as_str().filter(|id| Uuid::parse_str(id).is_ok_and(|uuid| uuid.to_string() == *id))
        .ok_or("invalid_attempt")?;
    job["attempt_no"].as_u64().filter(|attempt| *attempt != 0 && *attempt < u64::from(u32::MAX)).ok_or("invalid_attempt")?;
    let raw = job["params_json"].as_str().ok_or("invalid_parameters")?;
    let params: Value = serde_json::from_str(raw).map_err(|_| "invalid_parameters")?;
    if !params.is_object()
        || !optional(&params["output_dir"], Value::is_string) || !optional(&params["output_subdir"], Value::is_string)
        || !optional(&params["auth_required"], Value::is_boolean) || !optional(&params["use_browser_cookies"], Value::is_boolean)
    {
        return Err("invalid_parameters");
    }
    let cookie_file = installed_job_cookie_file(paths, id);
    let inline_cookie = params["auth_cookie"].as_str().is_some_and(|cookie| !cookie.trim().is_empty());
    if cookie_file == JobCookieFile::Unsafe || !optional(&params["auth_cookie"], Value::is_string) {
        return Err("job_authentication");
    }
    if job["type"] == "download_image_batch" {
        let request: ImageBatchRequest = serde_json::from_value(params.clone()).map_err(|_| "invalid_parameters")?;
        if image_source_id(job).is_some() || job["track"] != "image_archive" {
            return Err("unsupported_job");
        }
        if request.start_urls.is_empty() { return Err("missing_url"); }
        if !request.start_urls.iter().all(|url| image_source_allowed(None, url)) { return Err("unsupported_url"); }
        if inline_cookie { return Err("job_authentication"); }
        let mut updated = params.clone();
        let blank = |value: &Value| value.as_str().is_none_or(|text| text.trim().is_empty());
        if blank(&params["output_dir"]) && !blank(&params["output_subdir"]) {
            // Only a request that named a subfolder stored one; it was saved below `images`.
            let subdir = params["output_subdir"].as_str().unwrap_or_default().trim();
            if subdir.contains(['/', '\\', '\0']) || matches!(subdir, "." | "..") { return Err("explicit_output"); }
            let folder = paths.effective_download_dir().map_err(|_| "explicit_output")?.join("images").join(subdir);
            updated["output_dir"] = json!(folder.to_string_lossy());
        }
        saved_download_folder(paths, &updated).map_err(|_| "explicit_output")?;
        let params = if updated == params { raw.to_owned() } else { updated.to_string() };
        return Ok(MigratedDownload { track: "image_archive".into(), params, source: None });
    }
    // A browser named by a migrated job is not used: the sign-in window is the only sign-in.
    if !optional(&params["browser_cookie_source"], Value::is_string) {
        return Err("invalid_parameters");
    }
    let subscription = params["subscription_id"].as_str().map(str::trim).filter(|id| !id.is_empty());
    let saved = ["canonical_source_url", "url"].iter()
        .filter_map(|key| params[*key].as_str()).map(str::trim).find(|url| !url.is_empty())
        .ok_or("missing_url")?;
    let source = canonical_media_source(saved).ok_or("unsupported_url")?;
    if download_target_key(saved, None).as_deref() != job["target_key"].as_str() {
        return Err("missing_exact_identity");
    }
    saved_download_folder(paths, &params).map_err(|_| "explicit_output")?;
    let mut updated = params.clone();
    let track = match Provider::ALL.into_iter().find(|provider| provider.name() == source.service) {
        Some(Provider::Youtube) => return Err("unsupported_job"),
        Some(provider) => {
            let url = provider_media_url(provider, &params)?;
            if params["url"].as_str().is_none_or(|url| url.trim().is_empty()) {
                updated["url"] = json!(url);
            }
            format!("{}_{}", provider.name(), if subscription.is_some() { "recurring" } else { "single" })
        }
        None => {
            let url = params["url"].as_str().map(str::trim).filter(|url| !url.is_empty()).ok_or("missing_url")?;
            if !image_source_allowed(None, url)
                || classify_direct_download_execution(url, None).is_none_or(|kind| kind.work_track != "other_video") {
                return Err("unsupported_url");
            }
            // The direct downloader sends no cookies.
            if inline_cookie || cookie_file == JobCookieFile::Present { return Err("job_authentication"); }
            "other_video".into()
        }
    };
    let params = if updated == params { raw.to_owned() } else { updated.to_string() };
    Ok(MigratedDownload { track, params, source: Some(source) })
}

/// Gives queued downloads of the SQLite application their tickets, and says on the job why one
/// cannot start. A job whose media is removed, saved or owned by other work keeps its place.
const ENROLL: &str = r#"
BEGIN TRANSACTION;
LET $outcomes = $entries.map(|$entry| {
    LET $job = type::record('job', $entry.id);
    LET $ticket = type::record('trial_worker_ticket', $entry.id);
    IF $job.status != 'queued' OR $job.attempt_no != $entry.attempt OR $job.params_json != string::slice($entry.stored, 1) {
        RETURN 'changed';
    };
    IF $ticket.job_id != NONE { RETURN 'enrolled'; };
    IF $entry.refused != NULL { RETURN $entry.refused; };
    IF $entry.media = NULL { RETURN 'ready'; };
    LET $media = string::slice($entry.media, 1);
    LET $url = string::slice($entry.url, 1);
    LET $identity = type::record('media_source_identity', string::concat($entry.service, '__', $media));
    LET $owner = $identity.active_job_id ?? NULL;
    LET $removed = SELECT VALUE vv_id FROM playlist_exclusion WITH INDEX idx_vv_playlist_exclusion
        WHERE service = $entry.service AND media_id = $media AND (restored_at_ms = NONE OR restored_at_ms = NULL)
            -- A restore the operator asked for before the migration.
            AND !((restore_job_id ?? NULL) = $entry.id AND (restore_attempt_no ?? 0) = $entry.attempt) LIMIT 1;
    LET $saved = SELECT VALUE vv_id FROM library_item WITH INDEX idx_vv_library_uri WHERE source_uri = $url LIMIT 1;
    RETURN IF array::len($removed) > 0 { 'removed' }
        ELSE IF ($identity.library_item_id ?? '') != '' OR array::len($saved) > 0 { 'library_record' }
        ELSE IF $owner != NULL AND $owner != $entry.id AND type::record('job', $owner).status IN ['queued', 'running'] { 'other_job' }
        ELSE { 'ready' };
});
FOR $index IN 0..array::len($entries) {
    LET $entry = $entries[$index];
    LET $outcome = $outcomes[$index];
    IF $outcome = 'ready' {
        CREATE type::record('trial_worker_ticket', $entry.id) SET job_id = $entry.id, attempt_no = $entry.attempt,
            enrolled_at_ms = $entry.created RETURN NONE;
        UPDATE type::record('job', $entry.id) SET track = $entry.track, params_json = string::slice($entry.params, 1),
            lane = IF string::ends_with($entry.track, '_recurring') { 'recurring' } ELSE { 'single' },
            wait_reason = NONE RETURN NONE;
        IF $entry.media != NULL {
            LET $media = string::slice($entry.media, 1);
            UPSERT type::record('media_source_identity', string::concat($entry.service, '__', $media)) SET
                service = $entry.service, media_id = $media, canonical_url = string::slice($entry.url, 1),
                active_job_id = $entry.id, repair_state = 'downloading', created_at_ms = created_at_ms ?? $now,
                updated_at_ms = $now RETURN NONE;
        };
    } ELSE IF $outcome NOT IN ['changed', 'enrolled'] {
        UPDATE type::record('job', $entry.id) SET wait_reason = string::concat('migrated_', $outcome) RETURN NONE;
    };
};
RETURN { outcomes: $outcomes };
COMMIT TRANSACTION;
"#;

impl SurrealTrial {
    /// Why a failed or canceled download is never reopened as it is stored; `None` for one that can
    /// be. A job of an image source is not reopened: its source is checked again.
    pub(crate) fn migrated_refusal(&self, paths: &AppPaths, job: &Value) -> Result<Option<&'static str>, String> {
        let Some(id) = job["vv_id"].as_str() else { return Ok(None) };
        if !matches!(job["status"].as_str(), Some("failed" | "canceled")) {
            return Ok(None);
        }
        if job["type"] == "download_image_batch" {
            if let Some(source) = image_source_id(job) {
                return self.image_source_note(&source).map(Some);
            }
        }
        if !surreal_installed_profile(paths) || job["vv_sqlite_rowid"].is_null() {
            return Ok(None);
        }
        let params: Value = job["params_json"].as_str().and_then(|raw| serde_json::from_str(raw).ok()).unwrap_or(Value::Null);
        if crate::surreal_desktop_restore_retry::is_restore(&params) || self.has_worker_ticket(id)? {
            return Ok(None);
        }
        if is_migrated_download(job) {
            return Ok(migrated_download(paths, job).err());
        }
        if job["type"] == "download_direct_url" {
            return Ok(crate::surreal_desktop_jobs::migrated_youtube_refusal(paths, job));
        }
        Ok(None)
    }

    /// What a failed job of an image source says: the crawl starts over at every check, so what it
    /// did not save is tried again there.
    pub(crate) fn image_source_note(&self, source: &str) -> Result<&'static str, String> {
        let (bound, uuid) = exact_id_binding(source);
        let state = self.query(
            "RETURN fn::vv_subscription_state('image_subscription', IF $uuid { $bound } ELSE { string::slice($bound, 1) });",
            json!({"bound":bound,"uuid":uuid}),
        )?;
        Ok(if state.first().is_some_and(|state| state == "unknown") { "source_gone" } else { "source_check" })
    }

    fn has_worker_ticket(&self, id: &str) -> Result<bool, String> {
        let (bound, uuid) = exact_id_binding(id);
        let rows = self.query(
            "LET $key = IF $uuid { $bound } ELSE { string::slice($bound, 1) };
             RETURN type::record('trial_worker_ticket', $key).job_id != NONE;",
            json!({"bound":bound,"uuid":uuid}),
        )?;
        Ok(rows.last() == Some(&Value::Bool(true)))
    }

    /// Whether the sign-in saved in Options signs downloads of this provider in, as for a new one.
    pub(crate) fn saved_provider_session(&self, paths: &AppPaths, provider: Provider) -> bool {
        match provider {
            Provider::Instagram => self.desktop_instagram_auth_revision(paths).is_ok_and(|status| status.manual_cookie_configured),
            Provider::Tiktok => self.desktop_tiktok_auth_status(paths).is_ok_and(|status| status.configured),
            Provider::Youtube => false,
        }
    }

    /// The parameters a checked retry publishes, with the sign-in a new download would get.
    pub(crate) fn migrated_download_params(&self, paths: &AppPaths, download: &MigratedDownload) -> Result<String, String> {
        let provider = download.source.as_ref()
            .and_then(|source| Provider::ALL.into_iter().find(|provider| provider.name() == source.service));
        if !provider.is_some_and(|provider| self.saved_provider_session(paths, provider)) {
            return Ok(download.params.clone());
        }
        let mut params: Value = serde_json::from_str(&download.params).map_err(|_| "Download job parameters are invalid")?;
        params["auth_required"] = json!(true);
        Ok(params.to_string())
    }

    /// Says on queued jobs of the SQLite application why they cannot start; `jobs` are IDs and codes.
    pub(crate) fn state_migrated_holds(&self, jobs: &[(String, &'static str)]) -> Result<(), String> {
        for page in jobs.chunks(PAGE) {
            let entries: Vec<Value> = page.iter().map(|(id, code)| {
                let (bound, uuid) = exact_id_binding(id);
                json!({"bound":bound,"uuid":uuid,"reason":format!("migrated_{code}")})
            }).collect();
            let _guard = self.lock_trial_work()?;
            self.query(
                "FOR $entry IN $entries {
                    UPDATE type::record('job', IF $entry.uuid { $entry.bound } ELSE { string::slice($entry.bound, 1) })
                        SET wait_reason = $entry.reason WHERE status = 'queued'
                            AND type::record('trial_worker_ticket', vv_id).job_id = NONE RETURN NONE;
                };",
                json!({"entries":entries}),
            )?;
        }
        Ok(())
    }

    /// Every other queued job of the SQLite application that no worker of this build takes.
    pub(crate) fn state_other_migrated_holds(&self) -> Result<(), String> {
        let _guard = self.lock_trial_work()?;
        self.query(
            "UPDATE job SET wait_reason = 'migrated_unsupported_job'
                WHERE status = 'queued' AND vv_sqlite_rowid != NONE AND (wait_reason ?? NULL) = NULL
                    AND type NOT IN $refreshes AND type::record('trial_worker_ticket', vv_id).job_id = NONE RETURN NONE;",
            json!({"refreshes":Provider::ALL.map(Provider::refresh_kind)}),
        ).map(|_| ())
    }

    /// Queued downloads the SQLite application left: how many got their ticket, and how many wait
    /// for a reason that is stored with the job.
    pub(crate) fn admit_migrated_downloads(&self, paths: &AppPaths) -> Result<(usize, usize), String> {
        // A check of an image source starts again by the schedule.
        let rows = self.query(
            &format!("SELECT vv_id, vv_sqlite_rowid, type, track, params_json, attempt_no, created_at_ms, target_key, status
                FROM job {}
                WHERE track IN $tracks AND status = 'queued' AND vv_sqlite_rowid != NONE
                    AND type IN ['download_direct_url', 'download_image_batch'];", self.job_track_status_read()),
            json!({"tracks":["instagram", "instagram_single", "instagram_recurring", "tiktok_single", "tiktok_recurring",
                "other_video", "image_archive"]}),
        )?;
        let jobs = result_rows(&rows, 0)?;
        let (checks, downloads): (Vec<&Value>, Vec<&Value>) = jobs.iter()
            .partition(|job| job["type"] == "download_image_batch" && image_source_id(job).is_some());
        for page in checks.chunks(PAGE) {
            let ids: Vec<&Value> = page.iter().map(|job| &job["vv_id"]).collect();
            let _guard = self.lock_trial_work()?;
            self.query(
                "FOR $id IN $ids {
                    UPDATE type::record('job', $id) SET status = 'canceled', finished_at_ms = $now,
                        error = '[refresh-replaced] This check was queued before the database change. The next check is scheduled automatically.'
                        WHERE status = 'queued' AND type::record('trial_worker_ticket', vv_id).job_id = NONE RETURN NONE;
                };",
                json!({"ids":ids,"now":now_ms()}),
            )?;
        }
        let (mut enrolled, mut held) = (0, 0);
        for page in downloads.chunks(PAGE) {
            let mut entries = Vec::with_capacity(page.len());
            for job in page {
                let checked = migrated_download(paths, job);
                let mut entry = json!({"id":job["vv_id"],"attempt":job["attempt_no"],"created":job["created_at_ms"],
                    "stored":format!("~{}", job["params_json"].as_str().unwrap_or_default()),
                    "refused":checked.as_ref().err(),"track":null,"params":null,"service":null,"media":null,"url":null});
                if let Ok(download) = &checked {
                    entry["track"] = json!(download.track);
                    entry["params"] = json!(format!("~{}", self.migrated_download_params(paths, download)?));
                    if let Some(source) = &download.source {
                        entry["service"] = json!(source.service);
                        entry["media"] = json!(format!("~{}", source.media_id));
                        entry["url"] = json!(format!("~{}", source.canonical_url));
                    }
                }
                entries.push(entry);
            }
            let _guard = self.lock_trial_work()?;
            let result = self.query(ENROLL, json!({"entries":entries,"now":now_ms()}))?;
            for outcome in result.iter().find_map(|value| value.get("outcomes")).and_then(Value::as_array)
                .ok_or("Missing migrated download admission")? {
                match outcome.as_str() {
                    Some("ready") => enrolled += 1,
                    Some("enrolled" | "changed") => {}
                    _ => held += 1,
                }
            }
        }
        Ok((enrolled, held))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "00000000-0000-4000-8000-000000000001";

    fn installed() -> (tempfile::TempDir, AppPaths) {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let paths = AppPaths::managed_for_test(
            root.join("profile"), root.join("runtime").join("generations").join("test-runtime"),
        );
        (scratch, paths)
    }

    fn migrated(track: &str, params: Value) -> Value {
        let target = params["canonical_source_url"].as_str().or_else(|| params["url"].as_str())
            .and_then(|url| download_target_key(url, None));
        json!({"vv_id":ID,"vv_sqlite_rowid":7,"type":"download_direct_url","track":track,"lane":"single","attempt_no":2,
            "status":"failed","params_json":params.to_string(),"target_key":target})
    }

    #[test]
    fn k12_the_shapes_the_sqlite_application_stored_are_recognized() {
        let (_scratch, paths) = installed();
        // An Instagram post asset and a TikTok video keep an expired media address and their page.
        for (track, url, page, expected) in [
            ("instagram_single", "https://scontent.cdninstagram.com/v/t51/1.mp4?oe=1", "https://www.instagram.com/p/ABCDEFGHIJK/?vv_asset=2", "instagram_single"),
            ("instagram", "https://scontent.cdninstagram.com/v/t51/1.mp4?oe=1", "http://instagram.com/reel/ABCDEFGHIJK/", "instagram_single"),
            ("tiktok_single", "https://v16.tiktokcdn.com/video.mp4?expire=1", "https://www.tiktok.com/@someone/video/7400000000000000001", "tiktok_single"),
        ] {
            let job = migrated(track, json!({"url":url,"canonical_source_url":page,"provider":"direct_http_v1","use_browser_cookies":false,"output_dir":null}));
            let download = migrated_download(&paths, &job).unwrap();
            assert_eq!(download.track, expected, "{track}");
            assert_eq!(download.params, job["params_json"].as_str().unwrap(), "the saved parameters are kept");
        }
        let provider = Provider::Instagram;
        assert_eq!(provider_media_url(provider, &json!({"url":"https://scontent.cdninstagram.com/1.mp4",
            "canonical_source_url":"http://instagram.com/reel/ABCDEFGHIJK/"})).unwrap(), "https://www.instagram.com/p/ABCDEFGHIJK/");
        // A subscription download is recurring; a direct link keeps its own address.
        let job = migrated("tiktok_recurring", json!({"url":"https://www.tiktok.com/@someone/video/7400000000000000001","subscription_id":ID}));
        assert_eq!(migrated_download(&paths, &job).unwrap().track, "tiktok_recurring");
        let job = migrated("other_video", json!({"url":"https://media.example/clip.mp4","provider":"direct_http_v1"}));
        assert_eq!(migrated_download(&paths, &job).unwrap().track, "other_video");
        let mut job = migrated("image_archive", json!({"start_urls":["https://images.example/board"],"max_pages":5,"delay_ms":350,
            "allow_cross_domain":false,"follow_content_links":false,"skip_url_keywords":[],"output_subdir":""}));
        job["type"] = json!("download_image_batch");
        assert_eq!(migrated_download(&paths, &job).unwrap().track, "image_archive");
    }

    #[test]
    fn k12_what_cannot_run_safely_has_a_stated_reason() {
        let (_scratch, paths) = installed();
        let page = "https://www.instagram.com/p/ABCDEFGHIJK/";
        let reason = |job: &Value| migrated_download(&paths, job).map(|_| ()).unwrap_err();
        let instagram = |fields: Value| {
            let mut params = json!({"url":page});
            params.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
            migrated("instagram_single", params)
        };
        assert_eq!(reason(&instagram(json!({"url":""}))), "missing_url");
        assert_eq!(reason(&migrated("instagram_single", json!({}))), "missing_url");
        assert_eq!(reason(&instagram(json!({"url":"https://www.instagram.com/someone/"}))), "unsupported_url");
        assert_eq!(reason(&instagram(json!({"url":"not an address"}))), "unsupported_url");
        assert_eq!(reason(&instagram(json!({"output_dir":"..\\outside"}))), "explicit_output");
        assert_eq!(reason(&instagram(json!({"output_subdir":"a\\..\\..\\b"}))), "explicit_output");
        assert_eq!(reason(&instagram(json!({"output_dir":5}))), "invalid_parameters");
        assert_eq!(reason(&instagram(json!({"browser_cookie_source":5}))), "invalid_parameters");
        // A browser named by the SQLite application is not used, so it is not refused either.
        assert!(migrated_download(&paths, &instagram(json!({"use_browser_cookies":true,"browser_cookie_source":"netscape"}))).is_ok());
        assert_eq!(reason(&instagram(json!({"auth_cookie":{"a":1}}))), "job_authentication");
        assert_eq!(reason(&migrated("other_video", json!({"url":"https://media.example/a.mp4","auth_cookie":"SID=synthetic"}))), "job_authentication");
        assert_eq!(reason(&migrated("other_video", json!({"url":"https://user:secret@media.example/a.mp4"}))), "unsupported_url");
        let mut job = instagram(json!({}));
        job["target_key"] = json!("download_direct_url:instagram:post:OTHER");
        assert_eq!(reason(&job), "missing_exact_identity");
        job["params_json"] = json!("{");
        assert_eq!(reason(&job), "invalid_parameters");
        job["attempt_no"] = json!(0);
        assert_eq!(reason(&job), "invalid_attempt");
        // A copy of a profile never gets such a ticket, and a job of this build is not migrated.
        let copy = AppPaths::new(paths.base_dir.join("copy"));
        assert_eq!(migrated_download(&copy, &instagram(json!({}))).map(|_| ()).unwrap_err(), "unsupported_job");
        let mut native = instagram(json!({}));
        native["vv_sqlite_rowid"] = Value::Null;
        assert_eq!(reason(&native), "unsupported_job");
        for (code, text) in REASONS {
            assert_eq!(refusal(code), format!("This download cannot be tried again: {text}."));
        }
    }
}
