//! WP-0353 command parity (installed_sources): SurrealDB store operations for the desktop commands in
//! `product/desktop/src-tauri/src/surreal_desktop_commands_installed_sources.rs`.

// ---- Section 1: installed Instagram, TikTok and Image Archiver sources ----

pub use installed_provider_sources::InstalledProviderRequest;
pub(crate) use installed_provider_sources::{
    freeze_subscription_refresh, instagram_download, publish_staged, run_images,
    saved_download_folder, saved_folder, settle_request_cookie, social_archive_root,
    sweep_request_cookies, tiktok_download,
};

/// The installed desktop (`Startup::Installed`) honours the saved folder of an Instagram, TikTok or
/// Image Archiver request and the folders of their subscriptions, as the SQLite desktop does, and
/// an Image Archiver request's one-request cookie. Instagram and TikTok sign in only with the
/// session saved from the sign-in window. Request settings are frozen into the job parameters at
/// enqueue, like SQLite `make_params`; an image request cookie is the job's own
/// `secrets/jobs/<id>.cookie.txt`, as in SQLite. Copies of a profile never reach this module.
mod installed_provider_sources {
    use std::io::Read;
    use std::path::{Path, PathBuf};

    use serde_json::{json, Map, Value};
    use url::Url;
    use uuid::Uuid;

    use crate::image_batch::{self, ImageAcquisition, ImageBatchRequest, ImageBatchSummary};
    use crate::jobs::surreal_tiktok as tiktok;
    use crate::jobs::{self, JobRow, YtDlpDestination};
    use crate::library::canonical_media_source;
    use crate::paths::AppPaths;
    use crate::surreal_desktop_jobs::exact_id_binding;
    use crate::surreal_parity_runtime_settings::{installed_job_cookie_file, installed_job_sign_in, JobCookieFile};
    use crate::surreal_trial::SurrealTrial;
    use crate::surreal_trial_providers::INSTAGRAM_DISCOVERY;
    use crate::surreal_trial_work_store::{now_ms, TrialWork};
    use crate::surreal_trial_workers::{validate_installed_provider_request, SurrealTrialWorkers};
    use crate::{config, EngineError, Result};

    /// Writes the request settings into the parameters of jobs this request created or reopened.
    /// A job that left the queue, or whose parameters changed, is not touched.
    const FREEZE_SETTINGS: &str = r#"
BEGIN TRANSACTION;
FOR $change IN $changes {
    UPDATE type::record('job', IF $change.uuid_reference { $change.bound } ELSE { string::slice($change.bound, 1) })
        SET params_json = string::slice($change.params, 1)
        WHERE status = 'queued' AND attempt_no = $change.attempt AND params_json = string::slice($change.expected, 1)
        RETURN NONE;
};
COMMIT TRANSACTION;
"#;

    /// The job that queued this one (an Instagram post's discovery job queues its downloads).
    const PARENT_REQUEST: &str = r#"
LET $job = type::record('job', IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) });
LET $batch = $job.batch_id;
RETURN IF $batch = NONE OR $batch = NULL { NONE } ELSE {
    { id: <string> $batch, type: type::record('job', $batch).type, params_json: type::record('job', $batch).params_json }
};
"#;

    /// The folder and sign-in settings SQLite reads from an Instagram or TikTok subscription.
    const SUBSCRIPTION: &str = r#"
SELECT output_dir_override, folder_map, use_browser_cookies, browser_cookie_source
FROM ONLY type::record($table, IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) });
"#;

    /// Of the jobs owning a cookie file, the Instagram discovery jobs that have ended.
    const ENDED_DISCOVERIES: &str = r#"
SELECT VALUE <string> vv_id FROM $ids.map(|$row| type::record('job', IF $row.uuid_reference { $row.bound } ELSE { string::slice($row.bound, 1) }))
    WHERE type = $discovery AND status IN ['succeeded', 'failed', 'canceled'];
"#;

    /// An Instagram discovery job and the downloads it queued that have not ended yet.
    const REQUEST_DOWNLOADS: &str = r#"
LET $job = type::record('job', IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) });
LET $active = SELECT VALUE <string> vv_id FROM job WITH INDEX idx_vv_job_batch_created
    WHERE batch_id = $job.vv_id AND status IN ['queued', 'running'] LIMIT 500;
RETURN { type: $job.type, status: $job.status, active: $active };
"#;

    /// The parameters of the downloads queued by Instagram posts whose discovery already succeeded.
    const DISCOVERED_POSTS: &str = r#"
LET $wanted = $keys.map(|$key| string::slice($key, 1));
LET $found = SELECT VALUE vv_id FROM job WITH INDEX idx_vv_job_target
    WHERE target_key IN $wanted AND type = $discovery AND status = 'succeeded';
RETURN SELECT VALUE params_json FROM job WITH INDEX idx_vv_job_batch_created
    WHERE batch_id IN $found AND type = 'download_direct_url' LIMIT 30000;
"#;

    /// The folder and browser of a subscription, frozen into this claim's running refresh.
    const FREEZE_REFRESH: &str = r#"
UPDATE type::record('job', IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) })
    SET params_json = string::slice($params, 1)
    WHERE status = 'running' AND attempt_no = $attempt AND trial_claim_nonce = $nonce
        AND params_json = string::slice($expected, 1)
    RETURN NONE;
"#;

    const SETTING_KEYS: [&str; 1] = ["output_dir"];

    fn failed(message: impl Into<String>) -> EngineError {
        EngineError::InstallFailed(message.into())
    }

    /// The options of one SQLite `jobs_enqueue_instagram_batch`, `jobs_enqueue_tiktok_batch` or
    /// `jobs_enqueue_image_batch` request. Instagram and TikTok sign in only with the session saved
    /// from the sign-in window; an image crawl's cookie travels in the request itself.
    #[derive(Default)]
    pub struct InstalledProviderRequest {
        pub output_dir: Option<String>,
    }

    /// A folder a saved download may write to: SQLite `requested_directory` takes any absolute
    /// folder as given, a drive or share root included.
    fn saved_folder_name(folder: &str) -> bool {
        !folder.contains('\0') && Path::new(folder).is_absolute()
    }

    /// The SQLite folder rules: absolute folders as given, relative ones below Host Downloads.
    fn resolve_folder(paths: &AppPaths, folder: &str) -> Result<PathBuf> {
        let folder = jobs::surreal_installed_download_folder(paths, folder)?;
        if !saved_folder_name(&folder) {
            return Err(failed("Choose a full folder path on a drive or network share for saved downloads"));
        }
        Ok(PathBuf::from(folder))
    }

    /// The parameters and the cookie SQLite stores for one request.
    struct Frozen {
        settings: Map<String, Value>,
        cookie: Option<String>,
    }

    impl InstalledProviderRequest {
        /// `image_subdir` is the Image Archiver's explicit request subfolder (SQLite saves those
        /// below `images`); `image_cookie` the cookie its request builder already normalised.
        fn freeze(
            self, paths: &AppPaths, lane: &str, image_subdir: Option<&str>, image_cookie: Option<String>,
        ) -> std::result::Result<Frozen, String> {
            if crate::surreal_desktop_localization::self_contained_profile(paths) {
                return Err("Saved download settings are available only in the installed profile".into());
            }
            validate_installed_provider_request(lane, self.output_dir.as_deref())?;
            let error = |error: EngineError| error.to_string();
            let cookie = if lane == "images" { image_cookie } else { None };
            let mut folder = jobs::normalize_output_dir(self.output_dir)
                .map(|folder| resolve_folder(paths, &folder)).transpose().map_err(error)?;
            if let (None, Some(subdir)) = (&folder, image_subdir) {
                folder = Some(paths.effective_download_dir().map_err(|error| error.to_string())?.join("images").join(subdir));
            }
            let mut settings = Map::new();
            if let Some(folder) = folder {
                settings.insert("output_dir".into(), json!(folder.to_string_lossy()));
            }
            Ok(Frozen { settings, cookie })
        }
    }

    impl SurrealTrial {
        /// SQLite's batch rollback: cancels the jobs of a request that could not be saved whole and
        /// removes their cookie files (a cancel already does so for a queued job).
        fn roll_back_request(&self, paths: &AppPaths, jobs: &[&JobRow]) {
            for job in jobs {
                let _ = self.desktop_cancel_job(paths, &job.id);
                if installed_job_cookie_file(paths, &job.id) == JobCookieFile::Present {
                    jobs::remove_job_cookie_secret(paths, &job.id);
                }
            }
        }

        /// Gives the queued jobs this request created or reopened (`queued_since`) the request's
        /// cookie file and settings, as SQLite does for each job it queues, then reads them back.
        /// A cookie that cannot be saved cancels those jobs, as SQLite rolls the batch back.
        fn freeze_request(
            &self, paths: &AppPaths, jobs: &[JobRow], frozen: &Frozen, queued_since: i64,
        ) -> std::result::Result<Vec<JobRow>, String> {
            let mine: Vec<&JobRow> = jobs.iter().filter(|job| job.created_at_ms >= queued_since).collect();
            if let Some(cookie) = frozen.cookie.as_deref() {
                for job in mine.iter().filter(|job| matches!(job.status, jobs::JobStatus::Queued)) {
                    if let Err(error) = jobs::write_job_cookie_secret(paths, &job.id, cookie) {
                        self.roll_back_request(paths, &mine);
                        return Err(format!(
                            "The request's sign-in cookie could not be saved, so its jobs were canceled: {}",
                            jobs::redact_auth_credential_locators(&error.to_string()),
                        ));
                    }
                }
            }
            if frozen.settings.is_empty() {
                return self.desktop_jobs_by_exact_ids(jobs.iter().map(|job| job.id.as_str()));
            }
            let mut changes = Vec::new();
            let mut patched = Vec::new();
            for job in &mine {
                let mut params: Value = serde_json::from_str(&job.params_json).map_err(|_| "Invalid queued job parameters")?;
                let object = params.as_object_mut().ok_or("Invalid queued job parameters")?;
                if SETTING_KEYS.iter().any(|key| !object.get(*key).is_none_or(Value::is_null)) {
                    continue;
                }
                object.extend(frozen.settings.clone());
                let (bound, uuid_reference) = exact_id_binding(&job.id);
                changes.push(json!({
                    "bound": bound, "uuid_reference": uuid_reference, "attempt": job.attempt_no,
                    "expected": format!("~{}", job.params_json), "params": format!("~{params}"),
                }));
                patched.push(job.id.as_str());
            }
            let written = if changes.is_empty() {
                Ok(())
            } else {
                self.lock_trial_work().and_then(|_guard| self.query(FREEZE_SETTINGS, json!({"changes": changes})).map(|_| ()))
            };
            let rows = written.and_then(|()| self.desktop_jobs_by_exact_ids(jobs.iter().map(|job| job.id.as_str())));
            let missing = rows.as_ref().ok().and_then(|rows| rows.iter().filter(|row| patched.contains(&row.id.as_str()))
                .find(|row| {
                    let params: Value = serde_json::from_str(&row.params_json).unwrap_or_default();
                    matches!(row.status, jobs::JobStatus::Queued) && frozen.settings.iter().any(|(key, value)| params[key] != *value)
                }).map(|row| row.id.clone()));
            match (rows, missing) {
                (Ok(rows), None) => Ok(rows),
                (rows, missing) => {
                    // SQLite rolls the batch back: these jobs never run with this request's cookie
                    // into another folder.
                    self.roll_back_request(paths, &mine);
                    Err(match (rows, missing) {
                        (Err(error), _) => format!("The request's folder could not be saved, so its jobs were canceled: {error}"),
                        (_, Some(id)) => format!("Job {id} was queued without this request's folder, so the request's jobs were canceled"),
                        (Ok(_), None) => unreachable!(),
                    })
                }
            }
        }
    }

    /// What a running installed download takes from its request or subscription.
    #[derive(Default)]
    struct JobRequest {
        /// The folder it saves to, shared with other downloads (SQLite `output_dir`).
        folder: Option<PathBuf>,
        /// The job whose `secrets/jobs/<id>.cookie.txt` holds the request's own cookie.
        cookie_owner: Option<String>,
        /// The Instagram discovery job that queued this download, when the cookie is that job's.
        discovery: Option<String>,
    }

    fn own_cookie(paths: &AppPaths, id: &str) -> Option<String> {
        (installed_job_cookie_file(paths, id) == JobCookieFile::Present).then(|| id.to_owned())
    }

    fn subscription_kind(work: &TrialWork) -> Option<&'static str> {
        match (work.kind.as_str(), work.track.as_str()) {
            ("download_direct_url", "instagram_recurring") | ("instagram_subscription_refresh_v1", _) => Some("instagram"),
            ("download_direct_url", "tiktok_recurring") | ("tiktok_subscription_refresh_v1", _) => Some("tiktok"),
            _ => None,
        }
    }

    impl SurrealTrial {
        fn installed_job_request(&self, paths: &AppPaths, work: &TrialWork) -> Result<JobRequest> {
            let image = work.kind == "download_image_batch" && work.track == "image_archive";
            if work.kind == "download_direct_url" && work.track == "other_video" {
                return Ok(JobRequest { folder: saved_download_folder(paths, &work.params)?, ..JobRequest::default() });
            }
            let single = match work.kind.as_str() {
                "download_direct_url" => matches!(work.track.as_str(), "instagram_single" | "tiktok_single"),
                kind => kind == INSTAGRAM_DISCOVERY,
            };
            if image {
                return image_request(paths, work);
            }
            if let Some(service) = subscription_kind(work) {
                return self.subscription_request(paths, work, service);
            }
            if !single {
                return Ok(JobRequest::default());
            }
            let cookie_owner = own_cookie(paths, &work.id);
            let own_settings = SETTING_KEYS.iter().any(|key| !work.params[*key].is_null());
            if own_settings || work.track != "instagram_single" || work.kind != "download_direct_url" {
                let folder = download_settings(paths, &work.params)?;
                return Ok(JobRequest { folder, cookie_owner, discovery: None });
            }
            // A download an Instagram post's discovery queued takes that request's folder.
            let (bound, uuid_reference) = exact_id_binding(&work.id);
            let parent = self.query(PARENT_REQUEST, json!({"bound": bound, "uuid_reference": uuid_reference}))
                .map_err(failed)?;
            let parent = parent.last().cloned().unwrap_or(Value::Null);
            let (Some(id), Some(params)) = (parent["id"].as_str(), parent["params_json"].as_str()) else {
                return Ok(JobRequest { cookie_owner, ..JobRequest::default() });
            };
            if parent["type"] != INSTAGRAM_DISCOVERY {
                return Ok(JobRequest { cookie_owner, ..JobRequest::default() });
            }
            let folder = request_settings(paths, &serde_json::from_str(params)?)?;
            let discovery = own_cookie(paths, id);
            Ok(JobRequest { folder, cookie_owner: cookie_owner.or_else(|| discovery.clone()), discovery })
        }

        /// SQLite `instagram_subscription_output_dir` / `tiktok_subscription_output_dir`. As in
        /// SQLite the refresh freezes the folder (`freeze_subscription_refresh`) and its downloads
        /// take it from there; a download migrated from SQLite keeps the folder it carries.
        fn subscription_request(&self, paths: &AppPaths, work: &TrialWork, service: &str) -> Result<JobRequest> {
            let cookie_owner = own_cookie(paths, &work.id);
            let own_folder = download_settings(paths, &work.params)?;
            let download = work.kind == "download_direct_url";
            if own_folder.is_some() || !download {
                return Ok(JobRequest { folder: own_folder, cookie_owner, discovery: None });
            }
            if let Some(folder) = self.frozen_refresh_settings(paths, work, service)? {
                return Ok(JobRequest { folder: Some(folder), cookie_owner, discovery: None });
            }
            let Some(row) = self.subscription_row(service, &work.params)? else {
                return Ok(JobRequest { folder: None, cookie_owner, discovery: None });
            };
            Ok(JobRequest { folder: Some(subscription_folder(paths, service, &row)?), cookie_owner, discovery: None })
        }

        fn subscription_row(&self, service: &str, params: &Value) -> Result<Option<Value>> {
            let Some(id) = params["subscription_id"].as_str().filter(|id| !id.trim().is_empty()) else { return Ok(None) };
            let (bound, uuid_reference) = exact_id_binding(id);
            let rows = self.query(SUBSCRIPTION, json!({
                "table": format!("{service}_subscription"), "bound": bound, "uuid_reference": uuid_reference,
            })).map_err(failed)?;
            Ok(rows.first().cloned().filter(Value::is_object))
        }

        /// The folder the refresh that queued this download froze, if it froze one.
        fn frozen_refresh_settings(
            &self, paths: &AppPaths, work: &TrialWork, service: &str,
        ) -> Result<Option<PathBuf>> {
            let (bound, uuid_reference) = exact_id_binding(&work.id);
            let parent = self.query(PARENT_REQUEST, json!({"bound": bound, "uuid_reference": uuid_reference}))
                .map_err(failed)?;
            let parent = parent.last().cloned().unwrap_or(Value::Null);
            let refresh = format!("{service}_subscription_refresh_v1");
            let Some(params) = parent["params_json"].as_str().filter(|_| parent["type"] == refresh.as_str()) else {
                return Ok(None);
            };
            let params: Value = serde_json::from_str(params)?;
            let Some(folder) = params["output_dir"].as_str().map(str::trim).filter(|folder| !folder.is_empty()) else {
                return Ok(None);
            };
            Ok(Some(resolve_folder(paths, folder)?))
        }

        /// An Instagram post request's cookie belongs to its discovery job until that job has
        /// ended; SQLite holds it once per download job. This gives each download the discovery
        /// queued that has not ended its own `secrets/jobs/<id>.cookie.txt`, then removes the
        /// discovery's file. From there each download's file follows the SQLite per-job rule: kept
        /// across an automatic media retry, removed when the download ends or is canceled.
        fn settle_request_cookie(&self, paths: &AppPaths, discovery: &str) {
            static SETTLING: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let Ok(_settling) = SETTLING.lock() else { return };
            if installed_job_cookie_file(paths, discovery) != JobCookieFile::Present {
                return;
            }
            let (bound, uuid_reference) = exact_id_binding(discovery);
            let Ok(state) = self.query(REQUEST_DOWNLOADS, json!({"bound": bound, "uuid_reference": uuid_reference})) else { return };
            let Some(state) = state.last() else { return };
            if state["type"] != INSTAGRAM_DISCOVERY || !matches!(state["status"].as_str(), Some("succeeded" | "failed" | "canceled")) {
                return;
            }
            // The runtime-settings reader: bounded, link-refusing, trimmed as SQLite uses it.
            let Some(cookie) = installed_job_sign_in(paths, discovery, &Value::Null) else { return };
            for download in state["active"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                if installed_job_cookie_file(paths, download) == JobCookieFile::Absent
                    && jobs::write_job_cookie_secret(paths, download, &cookie).is_err()
                {
                    return;
                }
            }
            jobs::remove_job_cookie_secret(paths, discovery);
        }

        /// Settles the request cookies of Instagram discovery jobs that have ended. Every cookie
        /// file of the profile is examined, 500 per query.
        fn sweep_request_cookies(&self, paths: &AppPaths) {
            let Ok(entries) = std::fs::read_dir(paths.job_secrets_dir()) else { return };
            let ids: Vec<Value> = entries.flatten().filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let id = name.strip_suffix(".cookie.txt")?;
                Uuid::parse_str(id).is_ok_and(|uuid| uuid.to_string() == id).then(|| {
                    let (bound, uuid_reference) = exact_id_binding(id);
                    json!({"bound": bound, "uuid_reference": uuid_reference})
                })
            }).collect();
            for batch in ids.chunks(500) {
                let Ok(ended) = self.query(ENDED_DISCOVERIES, json!({"ids": batch, "discovery": INSTAGRAM_DISCOVERY})) else { return };
                for id in ended.first().and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
                    self.settle_request_cookie(paths, id);
                }
            }
        }
    }

    /// SQLite Image Archiver destinations: the request or subscription folder, else below
    /// `images` the subscription's own subfolder; a single crawl without a folder keeps its own.
    fn image_request(paths: &AppPaths, work: &TrialWork) -> Result<JobRequest> {
        let cookie_owner = own_cookie(paths, &work.id);
        let folder = request_settings(paths, &work.params)?;
        let subscription = !work.params["source_subscription_id"].is_null();
        let folder = match (folder, work.params["output_subdir"].as_str().map(str::trim).filter(|subdir| !subdir.is_empty())) {
            (Some(folder), _) => Some(folder),
            (None, Some(subdir)) if subscription && !subdir.contains(['/', '\\']) && subdir != "." && subdir != ".." => {
                Some(paths.effective_download_dir()?.join("images").join(subdir))
            }
            _ => None,
        };
        Ok(JobRequest { folder, cookie_owner, discovery: None })
    }

    /// The Options root shared by a social archiver's singles and subscriptions.
    pub(crate) fn social_archive_root(paths: &AppPaths, service: &str) -> Result<PathBuf> {
        let roots = config::load_feature_storage_roots_config(paths)?;
        let configured_root = match service {
            "instagram" => roots.instagram_root,
            "tiktok" => roots.tiktok_root,
            _ => return Err(failed("Choose the Instagram or TikTok archive root")),
        };
        match configured_root {
            Some(root) => Ok(PathBuf::from(root)),
            None => Ok(paths.effective_download_dir()?.join(service)),
        }
    }

    /// SQLite `instagram_subscription_output_dir` and `tiktok_subscription_output_dir`.
    fn subscription_folder(paths: &AppPaths, service: &str, row: &Value) -> Result<PathBuf> {
        if let Some(folder) = jobs::normalize_output_dir(row["output_dir_override"].as_str().map(str::to_owned)) {
            return resolve_folder(paths, &folder);
        }
        let folder_map = row["folder_map"].as_str().unwrap_or_default();
        let folder_map = match service {
            "instagram" => crate::instagram_subscriptions::sanitize_folder_map(folder_map),
            _ => folder_map.to_owned(),
        };
        let root = social_archive_root(paths, service)?;
        resolve_folder(paths, &root.join("subscriptions").join(folder_map).to_string_lossy())
    }

    /// Writes the subscription's folder into the running refresh's parameters (only this claim's
    /// attempt), so its downloads use the folder resolved when the refresh ran, as
    /// SQLite freezes `output_dir` into the refresh it queues. A refresh that already carries a
    /// folder (migrated from SQLite, or frozen by an earlier attempt) keeps it.
    pub(crate) fn freeze_subscription_refresh(
        store: &SurrealTrial, paths: &AppPaths, work: &TrialWork, installed: bool,
    ) -> Result<()> {
        let Some(service) = subscription_kind(work).filter(|_| installed && work.kind != "download_direct_url") else {
            return Ok(());
        };
        if work.params["output_dir"].as_str().is_some_and(|folder| !folder.trim().is_empty()) {
            return Ok(());
        }
        let Some(row) = store.subscription_row(service, &work.params)? else { return Ok(()) };
        let folder = subscription_folder(paths, service, &row)?;
        let (bound, uuid_reference) = exact_id_binding(&work.id);
        let binding = json!({"bound": bound, "uuid_reference": uuid_reference});
        let stored = store.query(
            "SELECT VALUE params_json FROM ONLY type::record('job', IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) });",
            binding.clone(),
        ).map_err(failed)?;
        let Some(stored) = stored.first().and_then(Value::as_str).map(str::to_owned) else { return Ok(()) };
        let mut params: Value = serde_json::from_str(&stored)?;
        params["output_dir"] = json!(folder.to_string_lossy());
        let mut change = binding;
        change["attempt"] = json!(work.attempt);
        change["nonce"] = json!(work.claim_nonce);
        change["expected"] = json!(format!("~{stored}"));
        change["params"] = json!(format!("~{params}"));
        let _guard = store.lock_trial_work().map_err(failed)?;
        store.query(FREEZE_REFRESH, change).map_err(failed)?;
        Ok(())
    }

    /// The saved folder (resolved like SQLite) in a job's parameters.
    fn request_settings(paths: &AppPaths, params: &Value) -> Result<Option<PathBuf>> {
        params["output_dir"].as_str().map(str::trim).filter(|folder| !folder.is_empty())
            .map(|folder| resolve_folder(paths, folder)).transpose()
    }

    /// The same for a download of the SQLite application, which may name a subfolder of the
    /// download folder instead.
    fn download_settings(paths: &AppPaths, params: &Value) -> Result<Option<PathBuf>> {
        let folder = request_settings(paths, params)?;
        let subdir = params["output_subdir"].as_str().map(str::trim).filter(|subdir| !subdir.is_empty());
        let (None, Some(subdir)) = (&folder, subdir) else { return Ok(folder) };
        let relative = Path::new(subdir);
        if subdir.contains('\0') || !relative.components().all(|part| matches!(part, std::path::Component::Normal(_))) {
            return Err(failed("The saved subfolder must stay within the download folder"));
        }
        Ok(Some(paths.effective_download_dir()?.join(relative)))
    }

    /// The folder a download's own parameters name, if any.
    pub(crate) fn saved_download_folder(paths: &AppPaths, params: &Value) -> Result<Option<PathBuf>> {
        download_settings(paths, params)
    }

    /// Installed desktop start: settles the request cookies of Instagram discovery jobs that ended
    /// while the application was closed, or whose downloads were all canceled before they started.
    pub(crate) fn sweep_request_cookies(store: &SurrealTrial, paths: &AppPaths) {
        store.sweep_request_cookies(paths);
    }

    /// Installed worker, once an Instagram post's discovery has published its downloads: each
    /// download owns the request cookie from here on, as each SQLite download job does, so a
    /// cancel removes it with the job.
    pub(crate) fn settle_request_cookie(store: &SurrealTrial, paths: &AppPaths, discovery: &str) {
        store.settle_request_cookie(paths, discovery);
    }

    /// Installed worker: the folder an Instagram, TikTok or Image Archiver download saves to, when
    /// its request or subscription names one (SQLite `output_dir`).
    pub(crate) fn saved_folder(store: &SurrealTrial, paths: &AppPaths, work: &TrialWork) -> Result<Option<PathBuf>> {
        // A discovery or refresh job saves no files; its downloads take the folder.
        if work.kind != "download_direct_url" && work.kind != "download_image_batch" {
            return Ok(None);
        }
        Ok(store.installed_job_request(paths, work)?.folder)
    }

    impl SurrealTrialWorkers {
        /// Installed desktop only: SQLite `jobs_enqueue_instagram_batch` and
        /// `jobs_enqueue_tiktok_batch` with the request's folder, browser and cookie.
        pub fn enqueue_installed_provider_batch(
            &self, store: &SurrealTrial, paths: &AppPaths, service: &str, urls: Vec<String>,
            auth_required: bool, request: InstalledProviderRequest,
        ) -> std::result::Result<Vec<JobRow>, String> {
            if !self.saves_destinations() {
                return Err("Saved download settings are available only in the installed profile".into());
            }
            let frozen = request.freeze(paths, service, None, None)?;
            if service != "instagram" {
                // Workers claim under the dispatch lock: holding it keeps the new jobs queued until
                // they carry the request's cookie and settings.
                let _dispatch = self.control.dispatch.lock().map_err(|_| "Queue dispatch is unavailable")?;
                let queued_since = now_ms();
                let jobs = self.enqueue_desktop_provider_batch(service, urls, auth_required)?;
                return store.freeze_request(paths, &jobs, &frozen, queued_since);
            }
            store.sweep_request_cookies(paths);
            // SQLite resolves an Instagram post at every request and reopens its failed downloads
            // with the new settings. A post whose discovery already succeeded has the downloads it
            // queued reopened here (assets it did not list then are not looked up again); an asset
            // link reopens its own ended download.
            let provider = crate::surreal_trial_providers::Provider::Instagram;
            let (mut assets, mut posts) = (Vec::new(), Vec::new());
            for url in &urls {
                let single = provider.single_url(url)?;
                if single.contains("?vv_asset=") { assets.push(single) } else { posts.push(single) }
            }
            let mut listed: std::collections::HashSet<String> = assets.iter().cloned().collect();
            let keys: Vec<String> = posts.iter().map(|url| format!("~{INSTAGRAM_DISCOVERY}:{url}")).collect();
            if !keys.is_empty() {
                let found = store.query(DISCOVERED_POSTS, json!({"keys": keys, "discovery": INSTAGRAM_DISCOVERY}))?;
                for params in found.last().and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
                    let params: Value = serde_json::from_str(params).unwrap_or_default();
                    if let Some(url) = params["url"].as_str().filter(|url| listed.insert((*url).to_owned())) {
                        assets.push(url.to_owned());
                    }
                }
            }
            let _dispatch = self.control.dispatch.lock().map_err(|_| "Queue dispatch is unavailable")?;
            let queued_since = now_ms();
            let mut jobs = Vec::new();
            if !posts.is_empty() {
                jobs.extend(self.enqueue_desktop_provider_batch(service, posts, auth_required)?);
            }
            for chunk in assets.chunks(1_500) {
                let receipt = store.enqueue_desktop_provider_urls(chunk.to_vec(), service, auth_required)?;
                let ids: Vec<&str> = receipt["jobs"].as_array().into_iter().flatten().filter_map(|job| job["id"].as_str()).collect();
                jobs.extend(store.desktop_jobs_by_exact_ids(ids.into_iter())?);
                self.wake();
            }
            store.freeze_request(paths, &jobs, &frozen, queued_since)
        }

        /// Installed desktop only: an Image Archiver subscription checked now, its saved
        /// `output_dir_override` included (a copy refuses that).
        pub fn enqueue_installed_image_subscription(
            &self, store: &SurrealTrial, subscription_id: &str,
        ) -> std::result::Result<Vec<JobRow>, String> {
            if !self.saves_destinations() {
                return self.enqueue_desktop_image_subscription(subscription_id);
            }
            let jobs = store.enqueue_image_subscription(
                subscription_id, None, crate::surreal_trial_images::ImageRefreshAdmission::Manual, true,
            )?;
            self.wake();
            Ok(jobs)
        }

        /// Installed desktop only: every due Image Archiver subscription, saved destinations included.
        pub fn enqueue_due_installed_image_subscriptions(
            &self, store: &SurrealTrial,
        ) -> std::result::Result<Vec<JobRow>, String> {
            if !self.saves_destinations() {
                return self.enqueue_due_desktop_image_subscriptions();
            }
            let jobs = store.enqueue_due_image_subscriptions(
                None, crate::surreal_trial_images::ImageRefreshAdmission::Due, || false, true,
            )?;
            if !jobs.is_empty() {
                self.wake();
            }
            Ok(jobs)
        }

        /// Installed desktop only: SQLite `jobs_enqueue_image_batch` with the request's folder (or
        /// for an explicit request subfolder that folder below `images`) and its cookie, which the
        /// request builder normalised.
        pub fn enqueue_installed_image_request(
            &self, store: &SurrealTrial, paths: &AppPaths, request: &ImageBatchRequest, explicit_subdir: bool,
            options: InstalledProviderRequest,
        ) -> std::result::Result<JobRow, String> {
            if !self.saves_destinations() {
                return Err("Saved download settings are available only in the installed profile".into());
            }
            let mut request = request.clone();
            let cookie = request.auth_cookie.take();
            let frozen = options.freeze(
                paths, "images", explicit_subdir.then_some(request.output_subdir.as_str()), cookie,
            )?;
            let _dispatch = self.control.dispatch.lock().map_err(|_| "Queue dispatch is unavailable")?;
            let queued_since = now_ms();
            let receipt = self.enqueue_image_request(&request)?;
            let job = self.desktop_job(receipt["id"].as_str().ok_or("Missing image job ID")?)?;
            store.freeze_request(paths, std::slice::from_ref(&job), &frozen, queued_since)?
                .pop().ok_or_else(|| "Queued job is missing".into())
        }
    }

    /// Installed worker: one Instagram asset into a saved folder. It signs in, like every
    /// Instagram request, only with the session saved from the sign-in window. `None` keeps the
    /// shared download.
    pub(crate) fn instagram_download(
        store: &SurrealTrial, paths: &AppPaths, work: &TrialWork, url: &str, output: &Path,
        auth_required: bool, installed: bool, canceled: &dyn Fn() -> bool,
    ) -> Result<Option<PathBuf>> {
        if !installed {
            return Ok(None);
        }
        let request = store.installed_job_request(paths, work)?;
        if request.folder.is_none() {
            return Ok(None);
        }
        let fetch = |directory: &Path| {
            jobs::trial_instagram_download(paths, url, &work.id, directory, auth_required, canceled)
        };
        publish_staged(output, fetch).map(Some)
    }

    /// Installed worker: one TikTok video into a saved folder, signed in with the session saved
    /// from the sign-in window when it needs one, then the embed and yt-dlp as
    /// `trial_tiktok_download`. `None` keeps the shared download.
    pub(crate) fn tiktok_download(
        store: &SurrealTrial, paths: &AppPaths, work: &TrialWork, url: &str, output: &Path,
        auth_required: bool, installed: bool, canceled: &dyn Fn() -> bool,
    ) -> Result<Option<PathBuf>> {
        if !installed {
            return Ok(None);
        }
        if store.installed_job_request(paths, work)?.folder.is_none() {
            return Ok(None);
        }
        let (url, _) = tiktok::video_url(url).ok_or_else(|| failed("Invalid TikTok video URL"))?;
        if canceled() {
            return Err(EngineError::JobInterruptedByShutdown);
        }
        // A saved folder is shared with existing media: the publication follows root aliases and
        // its output lock is removed after use, as for installed YouTube downloads.
        let ytdlp = |session: Option<&Path>| tiktok_ytdlp(paths, url.as_str(), &work.id, output, session, false, canceled);
        if auth_required {
            let session = tiktok::TrialCookieFile::stage(paths)?;
            return ytdlp(Some(&session.0)).map(Some);
        }
        let resolved = jobs::resolve_tiktok_embed_video_target(url.as_str(), None);
        if let Ok(resolved) = &resolved {
            resolved.persist_metadata()?;
        }
        let direct_error = match resolved {
            Ok(resolved) if tiktok::is_tiktok_media_url(&resolved.target.url) => {
                let transfer = |directory: &Path| {
                    jobs::transfer_trial_video(paths, &resolved.target.url, &work.id, directory, canceled)
                };
                match publish_staged(output, transfer) {
                    Ok(path) => return Ok(Some(path)),
                    Err(error @ (EngineError::JobInterruptedByShutdown | EngineError::RetryableVerifiedMedia(_))) => {
                        return Err(error);
                    }
                    Err(error) => error,
                }
            }
            Ok(_) => failed("TikTok embed returned an unsupported media URL"),
            Err(error) => error,
        };
        match ytdlp(None) {
            Err(error @ EngineError::RetryableVerifiedMedia(_)) => Err(error),
            Err(error) => Err(jobs::direct_download_fallback_error(url.as_str(), direct_error, error)),
            Ok(path) => Ok(Some(path)),
        }
    }

    /// `trial_ytdlp_video_download` for TikTok with the saved session file and the destination's
    /// isolation: the default preset and the TikTok single transfer policy, MKV output enforced.
    fn tiktok_ytdlp(
        paths: &AppPaths, url: &str, id: &str, output: &Path, cookie_file: Option<&Path>,
        isolated: bool, canceled: &dyn Fn() -> bool,
    ) -> Result<PathBuf> {
        let source = canonical_media_source(url)
            .filter(|source| source.service == "tiktok" && source.media_id.strip_prefix("video:")
                .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())))
            .ok_or_else(|| failed("Invalid tiktok single video URL"))?;
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) {
            return Err(failed("Invalid trial provider job ID"));
        }
        let preset = jobs::resolve_download_preset(paths, None)?;
        let settings = config::load_provider_transfer_settings(paths)?;
        let lane = settings.policy_for_track("tiktok_single");
        let sleep_interval = lane.map(|lane| lane.sleep_interval_secs).unwrap_or(preset.yt_dlp_sleep_interval);
        jobs::download_yt_dlp_url_to_library(
            paths, &source.canonical_url, id, "tiktok", None,
            YtDlpDestination::Trial { output_dir: output, canceled, youtube: None, cookie_file, isolated },
            Some(&preset.path_template), Some(&preset.filename_template),
            None, None, preset.yt_dlp_retries, preset.yt_dlp_fragment_retries,
            lane.map(|lane| lane.concurrent_fragments).unwrap_or(preset.yt_dlp_concurrent_fragments),
            lane.and_then(|lane| lane.limit_rate.as_deref()).or(preset.yt_dlp_limit_rate.as_deref()),
            preset.yt_dlp_throttled_rate.as_deref(), preset.yt_dlp_file_access_retries,
            sleep_interval,
            sleep_interval.saturating_add(lane.map_or(0, |lane| lane.sleep_jitter_secs)),
            lane.map(|lane| lane.sleep_requests_secs).unwrap_or(preset.yt_dlp_sleep_requests),
            None,
        )
    }

    /// Downloads into a staging folder of this attempt inside `destination`, then publishes the
    /// file without replacing anything: an existing file of the same name is kept, and is the
    /// result only when it holds the same bytes. The staging folder is removed afterwards.
    pub(crate) fn publish_staged(destination: &Path, fetch: impl FnOnce(&Path) -> Result<PathBuf>) -> Result<PathBuf> {
        let marker = Uuid::new_v4().simple().to_string();
        let mut attempt = jobs::AttemptDirectoryGuard::acquire(destination, &marker)?;
        let staged = fetch(attempt.path())?.canonicalize()?;
        let staging = attempt.path().canonicalize()?;
        let name = match (staged.parent(), staged.file_name()) {
            (Some(parent), Some(name)) if parent == staging && staged.is_file() => name.to_owned(),
            _ => return Err(failed("The download did not finish inside its staging folder")),
        };
        let published = destination.join(name);
        let guard = jobs::ManagedOutputGuard::acquire(&published)?;
        match std::fs::symlink_metadata(&published) {
            Ok(_) if same_bytes(&staged, &published)? => {}
            Ok(_) => {
                return Err(failed(format!(
                    "{} already exists with different content; the existing file was kept and this download was not saved",
                    published.display(),
                )));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => guard.publish(&staged)?,
            Err(error) => return Err(error.into()),
        }
        drop(guard);
        attempt.cleanup_after_success();
        Ok(published)
    }

    fn same_bytes(left: &Path, right: &Path) -> Result<bool> {
        let (left_file, right_file) = (std::fs::File::open(left)?, std::fs::File::open(right)?);
        if left_file.metadata()?.len() != right_file.metadata()?.len() || !right_file.metadata()?.is_file() {
            return Ok(false);
        }
        let (mut left_file, mut right_file) = (std::io::BufReader::new(left_file), std::io::BufReader::new(right_file));
        let (mut left_buffer, mut right_buffer) = (vec![0_u8; 64 * 1024], vec![0_u8; 64 * 1024]);
        loop {
            let read = left_file.read(&mut left_buffer)?;
            if read == 0 {
                return Ok(right_file.read(&mut right_buffer[..1])? == 0);
            }
            right_file.read_exact(&mut right_buffer[..read])?;
            if left_buffer[..read] != right_buffer[..read] {
                return Ok(false);
            }
        }
    }

    /// Installed worker: an Image Archiver crawl as SQLite runs it. The images go into the request
    /// or subscription folder (shared with other crawls) or the crawl's own folder; the manifest and
    /// summary into the job's artifacts and each image's thumbnail into the profile; the request's
    /// own cookie signs the crawl in. A copy keeps the shared `run_trial_images`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run_images(
        store: &SurrealTrial, paths: &AppPaths, work: &TrialWork, request: &ImageBatchRequest, output: &Path,
        origin: Option<&Url>, installed: bool, canceled: &dyn Fn() -> bool,
    ) -> Result<ImageBatchSummary> {
        use crate::surreal_trial_images::{run_trial_images, update_progress, Acquisition};
        if !installed {
            return run_trial_images(store, &work.id, work.attempt, request, output, origin, canceled);
        }
        if !output.is_absolute() || work.attempt < 1 {
            return Err(failed("Image worker requires a scoped absolute output and a valid attempt"));
        }
        let mut request = request.clone();
        request.auth_cookie = installed_job_sign_in(paths, &work.id, &work.params);
        let artifacts = paths.job_artifacts_dir(&work.id);
        std::fs::create_dir_all(&artifacts)?;
        let mut acquisition = Acquisition::new(store, &work.id, work.attempt, output, origin.map(Url::origin))?;
        acquisition.metadata = Some(paths.clone());
        acquisition.start_source()?;
        std::fs::create_dir_all(output)?;
        let output = output.canonicalize()?;
        acquisition.output = output.clone();
        let summary = image_batch::run_image_batch_download_tracked(
            &request,
            &output,
            &artifacts.join("image_manifest.csv"),
            || if canceled() { Err(EngineError::JobInterruptedByShutdown) } else { Ok(false) },
            |progress| update_progress(store, &work.id, work.attempt, progress),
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
        std::fs::write(artifacts.join("image_summary.json"), serde_json::to_vec_pretty(&summary)?)?;
        Ok(summary)
    }
}

// ---- Section 2: offline localization proof on the SurrealDB store ----

/// The SQLite `localization_offline_proof::run_offline_localization_proof` on this store: same
/// request, gates, timeouts, validation and summary. The desktop's own queue workers run the jobs.
mod offline_localization_proof {
    use std::collections::{BTreeSet, HashMap};
    use std::fs::File;
    use std::path::{Path, PathBuf};
    use std::thread;
    use std::time::{Duration, Instant};

    use serde::Deserialize;
    use serde_json::{json, Value};

    use crate::jobs::{DiarizationSpeakerCountRequest, JobRow, JobStatus, LocalizationRunRequest};
    use crate::localization_offline_proof::{
        artifact, preflight, publish_proof_artifact_atomic, publish_proof_json_atomic, sha256_file,
        validate_proof_export_zip, validate_proof_mkv, wav_is_non_silent, OfflineEnvironmentGuard,
        OfflineLocalizationProofJob, OfflineLocalizationProofRequest, OfflineLocalizationProofSummary,
        JOB_TIMEOUT,
    };
    use crate::paths::AppPaths;
    use crate::subtitle_tracks::SubtitleTrackRow;
    use crate::surreal_desktop_asr::ASR_JOB_KIND;
    use crate::surreal_desktop_diarization::DIARIZATION_JOB_KIND;
    use crate::surreal_desktop_dub::{
        DesktopDubArtifact, DEMUCS_JOB_KIND, DUB_JOB_KIND, EXPORT_PACK_JOB_KIND, MIX_JOB_KIND, MUX_JOB_KIND,
    };
    use crate::surreal_desktop_jobs::{decode_job, exact_id_binding, JOB_COLUMNS};
    use crate::surreal_desktop_localization::{
        identifier_binding, localization_owned_directory, localization_profile_file,
    };
    use crate::surreal_desktop_translation::TRANSLATION_JOB_KIND;
    use crate::surreal_trial::SurrealTrial;
    use crate::surreal_trial_work_store::{now_ms, result_rows};
    use crate::voice_reference_candidates::VoiceReferenceCandidateGenerationRequest;
    use crate::{tools, EngineError, Result};

    /// The SQLite proof's required stages, in its order; each SurrealDB job kind carries the
    /// SQLite job type's name.
    const REQUIRED: [&str; 8] = [
        ASR_JOB_KIND, TRANSLATION_JOB_KIND, DIARIZATION_JOB_KIND, DEMUCS_JOB_KIND,
        DUB_JOB_KIND, MIX_JOB_KIND, MUX_JOB_KIND, EXPORT_PACK_JOB_KIND,
    ];
    const IMPORT_TIMEOUT: Duration = Duration::from_secs(20 * 60);
    /// The SQLite proof reads the newest 2,000 jobs; this reads the item's newest 2,000 by index.
    const ITEM_JOB_LIMIT: usize = 2_000;

    /// The state the queue workers' claim reads before they start a Localization job.
    const QUEUE_GATE: &str = r#"
RETURN {
    trial_paused: meta:trial_worker_paused.value = '1',
    desktop_held: meta:surreal_desktop_dispatch_allowed.value != '1',
    queue_paused: meta:jobs_queue_paused.value = '1'
};
"#;

    const ITEM_BY_PATH: &str = r#"
LET $path = string::slice($bound, 1);
SELECT vv_id AS id, media_path, created_at_ms FROM library_item
    WHERE media_path.?.lowercase() = string::lowercase($path)
    ORDER BY created_at_ms DESC, id DESC LIMIT 50;
"#;

    const JOB_ARTIFACTS: &str = r#"
SELECT vv_id AS id, dub_artifact FROM $ids.map(|$row| type::record('job',
    IF $row.uuid_reference { $row.bound } ELSE { string::slice($row.bound, 1) }));
"#;

    const RUN_STATES: &str = r#"
SELECT vv_id AS run_id, state, stage, error FROM $runs.map(|$run| type::record('trial_localization_run', $run));
"#;

    fn item_jobs_query() -> String {
        format!(
            "LET $item = IF $uuid_reference {{ $bound }} ELSE {{ string::slice($bound, 1) }};
SELECT {JOB_COLUMNS} FROM job WHERE item_id = $item ORDER BY created_at_ms DESC, id DESC LIMIT $limit;
SELECT run_id, job_id FROM ONLY type::record('trial_localization_active_run', $item);"
        )
    }

    fn failed(error: impl Into<String>) -> EngineError {
        EngineError::InstallFailed(error.into())
    }

    #[derive(Deserialize)]
    struct PathMatch {
        id: String,
        media_path: Option<String>,
    }

    #[derive(Deserialize)]
    struct JobArtifact {
        id: String,
        #[serde(default)]
        dub_artifact: Option<DesktopDubArtifact>,
    }

    #[derive(Deserialize)]
    struct RunState {
        run_id: Option<String>,
        state: Option<String>,
        stage: Option<String>,
        error: Option<String>,
    }

    fn latest_track(tracks: &[SubtitleTrackRow], kind: &str, lang: &str) -> Result<SubtitleTrackRow> {
        tracks.iter()
            .filter(|track| track.kind == kind && track.lang == lang)
            .max_by_key(|track| track.version)
            .cloned()
            .ok_or_else(|| failed(format!("required subtitle track is missing: {kind}/{lang}")))
    }

    /// Rejects a proof copy that is not byte-identical to the output its job committed.
    fn committed_copy(path: &Path, output: &DesktopDubArtifact) -> Result<()> {
        let copy = artifact(path, &output.job_id)?;
        if copy.bytes != output.bytes || !copy.sha256.eq_ignore_ascii_case(&output.sha256) {
            return Err(failed(format!(
                "proof artifact does not match the output job {} committed: {}",
                output.job_id, path.display()
            )));
        }
        Ok(())
    }

    impl SurrealTrial {
        /// Why the desktop queue workers would not start the proof's Localization jobs, if so.
        pub fn desktop_offline_localization_proof_hold(&self) -> std::result::Result<Option<&'static str>, String> {
            let state = self.query(QUEUE_GATE, json!({}))?;
            let state = state.first().ok_or("SurrealDB did not return the queue state")?;
            Ok(if state["trial_paused"] == true {
                Some("The SurrealDB queue workers are paused, so the proof's Localization jobs would never start")
            } else if state["desktop_held"] == true || state["queue_paused"] == true {
                Some("The job queue is paused, so the proof's Localization jobs would never start. Resume the \
                    queue (Jobs, or the jobs_queue_control_set command with paused false) and start the proof again")
            } else {
                None
            })
        }

        /// `proof_dir` is a prepared output folder; without one the proof creates
        /// `diagnostics/offline_localization_proof/run_<ms>` in the profile. `wake_workers` wakes
        /// the desktop queue workers after the proof queues work.
        pub fn desktop_run_offline_localization_proof(
            &self,
            paths: &AppPaths,
            request: OfflineLocalizationProofRequest,
            proof_dir: Option<PathBuf>,
            wake_workers: &dyn Fn(),
        ) -> Result<OfflineLocalizationProofSummary> {
            let media_path = std::fs::canonicalize(request.media_path.trim())?;
            if !media_path.is_file() {
                return Err(failed(format!("proof media is not a local file: {}", media_path.display())));
            }
            let proof_run_id = request.proof_run_id.trim().to_string();
            if proof_run_id.len() != 32 || !proof_run_id.bytes().all(|value| value.is_ascii_hexdigit()) {
                return Err(failed("offline proof run id must be exactly 32 hexadecimal characters"));
            }
            let proof_started_at_ms = request.proof_started_at_ms;
            if proof_started_at_ms <= 0 || proof_started_at_ms > now_ms() {
                return Err(failed("offline proof start timestamp is invalid"));
            }
            let canonical_media = media_path.to_string_lossy().to_string();
            let media_sha256 = sha256_file(&media_path)?;
            let asr_lang = request
                .asr_lang
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty() && value != "auto");
            let _offline_environment = OfflineEnvironmentGuard::apply();
            let asr_model_id = preflight(paths)?;
            // The SQLite proof starts a runner of its own; here the desktop queue workers must be
            // able to claim the proof's jobs.
            if let Some(reason) = self.desktop_offline_localization_proof_hold().map_err(failed)? {
                return Err(failed(reason));
            }

            let import_job = self
                .desktop_import_local_file(paths, &canonical_media, true, false)
                .map_err(failed)?;
            let import_row = self.proof_wait_for_job(&import_job.id, IMPORT_TIMEOUT)?;
            if import_row.created_at_ms < proof_started_at_ms
                || import_row.started_at_ms.is_none()
                || import_row.finished_at_ms.is_none()
            {
                return Err(failed("import job is not bound to the current proof flight"));
            }
            let item_id = self.proof_imported_item(&import_row, &canonical_media)?;

            let run_request = || LocalizationRunRequest {
                item_id: item_id.clone(),
                asr_lang: asr_lang.clone(),
                separation_backend: Some("demucs".to_string()),
                output_mode: Some("dub".to_string()),
                queue_export_pack: true,
                queue_qc: true,
                speaker_count: DiarizationSpeakerCountRequest::default(),
            };
            let first = self.desktop_start_localization_run(paths, run_request()).map_err(failed)?;
            wake_workers();
            let mut proof_batch_ids = vec![first.batch_id.clone()];
            let _ = self.proof_wait_for_item_jobs_to_settle(&item_id, JOB_TIMEOUT)?;

            let tracks = self.desktop_localization_tracks(&item_id).map_err(failed)?;
            let source_track = tracks
                .iter()
                .filter(|track| track.kind == "source")
                .max_by_key(|track| track.version)
                .cloned()
                .ok_or_else(|| failed("source captions are missing"))?;
            let translated_track = latest_track(&tracks, "translated", "en")?;
            let speakers = self.proof_speaker_keys(paths, &translated_track.id)?;
            if speakers.is_empty() {
                return Err(failed("translated captions do not contain diarized speaker labels"));
            }

            let candidates = self
                .desktop_voice_reference_candidates_generate(paths, VoiceReferenceCandidateGenerationRequest {
                    item_id: item_id.clone(),
                    track_id: Some(translated_track.id.clone()),
                    speaker_key: None,
                    missing_only: false,
                })
                .map_err(failed)?;
            if candidates.bundles.len() != speakers.len() {
                return Err(failed(format!(
                    "expected {} voice-reference bundle(s), generated {}",
                    speakers.len(),
                    candidates.bundles.len()
                )));
            }
            for speaker in &speakers {
                self.desktop_voice_reference_candidates_apply(paths, &item_id, speaker, "replace")
                    .map_err(failed)?;
            }
            wake_workers();

            let mut rows = self.proof_wait_for_item_jobs_to_settle(&item_id, JOB_TIMEOUT)?;
            let complete = |rows: &[JobRow]| {
                REQUIRED.iter().all(|required_type| {
                    rows.iter().any(|row| {
                        row.job_type == *required_type && matches!(row.status, JobStatus::Succeeded)
                    })
                })
            };
            let mut final_stage = "auto_resume".to_string();
            if !complete(&rows) {
                let final_run = self.desktop_start_localization_run(paths, run_request()).map_err(failed)?;
                wake_workers();
                if !proof_batch_ids.contains(&final_run.batch_id) {
                    proof_batch_ids.push(final_run.batch_id.clone());
                }
                final_stage = final_run.stage;
                rows = self.proof_wait_for_item_jobs_to_settle(&item_id, JOB_TIMEOUT)?;
            }
            if !complete(&rows) {
                let missing = REQUIRED
                    .iter()
                    .filter(|required_type| {
                        !rows.iter().any(|row| {
                            row.job_type == **required_type && matches!(row.status, JobStatus::Succeeded)
                        })
                    })
                    .copied()
                    .collect::<Vec<_>>();
                return Err(failed(format!(
                    "offline localization proof is missing successful stages: {}{}",
                    missing.join(", "),
                    self.proof_run_outcomes(&proof_batch_ids)
                )));
            }
            rows.retain(|row| {
                row.created_at_ms >= proof_started_at_ms
                    && row.batch_id.as_ref().is_some_and(|batch_id| proof_batch_ids.contains(batch_id))
            });
            if !complete(&rows) {
                return Err(failed(
                    "offline localization proof stages are not bound to current proof-owned batches",
                ));
            }

            let mut selected_pipeline_jobs = Vec::new();
            for required_type in REQUIRED {
                let row = rows
                    .iter()
                    .filter(|row| row.job_type == required_type && matches!(row.status, JobStatus::Succeeded))
                    .max_by_key(|row| row.finished_at_ms.unwrap_or(row.created_at_ms))
                    .cloned()
                    .ok_or_else(|| failed(format!("proof-owned successful job is missing: {required_type}")))?;
                if row.created_at_ms < proof_started_at_ms
                    || row.started_at_ms.is_none()
                    || row.finished_at_ms.is_none()
                {
                    return Err(failed(format!("proof job lacks current-flight timestamps: {}", row.id)));
                }
                selected_pipeline_jobs.push(row);
            }
            let selected_job = |job_type: &str| -> Result<&JobRow> {
                selected_pipeline_jobs
                    .iter()
                    .find(|row| row.job_type == job_type)
                    .ok_or_else(|| failed(format!("selected proof job is missing: {job_type}")))
            };
            // The SQLite jobs write fixed item paths; each SurrealDB job records the exact output
            // it committed, so the proof copies those.
            let outputs = self.proof_job_artifacts(&selected_pipeline_jobs)?;
            let committed = |job_type: &str, kind: &str| -> Result<(&JobRow, &DesktopDubArtifact)> {
                let row = selected_job(job_type)?;
                let output = outputs
                    .get(&row.id)
                    .filter(|output| output.kind == kind && output.job_id == row.id)
                    .ok_or_else(|| failed(format!("proof job {} lacks its committed {kind} output", row.id)))?;
                Ok((row, output))
            };
            let (mix_job, mix) = committed(MIX_JOB_KIND, "mix")?;
            let mix_path = localization_profile_file(paths, &mix.path).map_err(failed)?;
            if !wav_is_non_silent(&mix_path)? {
                return Err(failed("mixed dub output is silent"));
            }
            let (mux_job, mux) = committed(MUX_JOB_KIND, "mux")?;
            let mux_path = localization_profile_file(paths, &mux.path).map_err(failed)?;
            if !mux_path
                .extension()
                .and_then(|value| value.to_str())
                .is_some_and(|value| value.eq_ignore_ascii_case("mkv"))
            {
                return Err(failed("muxed MKV output is missing"));
            }
            let (export_job, export) = committed(EXPORT_PACK_JOB_KIND, "export_pack")?;
            let export_path = localization_profile_file(paths, &export.path).map_err(failed)?;
            let (voice_job, voice) = committed(DUB_JOB_KIND, "render")?;
            let voice_report = voice
                .files
                .iter()
                .find(|file| file.kind == "voice_report")
                .ok_or_else(|| failed("voice proof job lacks its voice render report"))?;
            let voice_report_path = localization_profile_file(paths, &voice_report.path).map_err(failed)?;

            let owned_default_dir = proof_dir.is_none();
            let proof_dir = proof_dir.unwrap_or_else(|| {
                paths
                    .base_dir
                    .join("diagnostics")
                    .join("offline_localization_proof")
                    .join(format!("run_{}", now_ms()))
            });
            if !proof_dir.is_absolute() || !proof_dir.starts_with(&paths.base_dir) {
                return Err(failed(format!(
                    "offline proof output must stay inside the isolated app-data root: {}",
                    proof_dir.display()
                )));
            }
            if owned_default_dir {
                // The SQLite bridge route never creates this folder, so its proof always stopped
                // here; this proof owns a new, empty run folder.
                localization_owned_directory(paths, &["diagnostics", "offline_localization_proof"])
                    .map_err(failed)?;
                std::fs::create_dir(&proof_dir)?;
            }
            if !proof_dir.is_dir() {
                return Err(failed(format!(
                    "owned proof output directory was not prepared: {}",
                    proof_dir.display()
                )));
            }
            let copied_mix = proof_dir.join("localized_dub.wav");
            let copied_mux = proof_dir.join("localized_dub.mkv");
            let copied_export = proof_dir.join("localization_export.zip");
            let copied_voice_report = proof_dir.join("voice_report.json");
            let mix_artifact = publish_proof_artifact_atomic(&mix_path, &copied_mix, &proof_run_id, &mix_job.id, |path| {
                committed_copy(path, mix)?;
                if wav_is_non_silent(path)? {
                    Ok(())
                } else {
                    Err(failed("published proof mix is silent"))
                }
            })?;
            let mux_artifact = publish_proof_artifact_atomic(&mux_path, &copied_mux, &proof_run_id, &mux_job.id, |path| {
                committed_copy(path, mux)?;
                validate_proof_mkv(paths, path)
            })?;
            let export_artifact =
                publish_proof_artifact_atomic(&export_path, &copied_export, &proof_run_id, &export_job.id, |path| {
                    committed_copy(path, export)?;
                    validate_proof_export_zip(path)
                })?;
            let source_report_sha256 = sha256_file(&voice_report_path)?;
            if !source_report_sha256.eq_ignore_ascii_case(&voice_report.sha256) {
                return Err(failed("voice proof report does not match the report its job committed"));
            }
            let source_voice_report: Value = serde_json::from_reader(File::open(&voice_report_path)?)?;
            let voice_params: Value = serde_json::from_str(&voice_job.params_json)?;
            // A Localization run leaves the backend to the voice stage, which records the one it used.
            let backend_id = voice_params
                .pointer("/pipeline/tts_backend_id")
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .or_else(|| voice.backend.as_deref().filter(|value| !value.trim().is_empty()))
                .ok_or_else(|| failed("voice proof job lacks its governed backend identity"))?;
            let voice_clone_outcome = source_voice_report
                .get("voice_clone_outcome")
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| failed("voice proof report lacks its governed outcome"))?;
            let voice_pack = tools::tts_voice_preserving_local_v1_pack_status(paths);
            if !voice_pack.installed
                || voice_pack.expected_lockfile_sha.as_deref().unwrap_or_default().is_empty()
                || voice_pack.installed_lockfile_sha.as_deref().unwrap_or_default().is_empty()
            {
                return Err(failed("voice proof pack identity is incomplete"));
            }
            let governed_voice_report = json!({
                "schema_version": 2,
                "outcome": "succeeded",
                "proof_run_id": proof_run_id,
                "producer_job_id": voice_job.id,
                "backend_id": backend_id,
                "voice_clone_outcome": voice_clone_outcome,
                "model_identity": {
                    "kokoro_version": voice_pack.kokoro_version,
                    "openvoice_version": voice_pack.openvoice_version,
                    "cosyvoice_version": voice_pack.cosyvoice_version,
                    "openvoice_models_dir": voice_pack.openvoice_models_dir,
                    "openvoice_models_installed": voice_pack.openvoice_models_installed
                },
                "cache_identity": {
                    "expected_lockfile_sha256": voice_pack.expected_lockfile_sha,
                    "installed_lockfile_sha256": voice_pack.installed_lockfile_sha,
                    "huggingface_cache_dir": paths.huggingface_cache_dir().to_string_lossy()
                },
                "source_report_sha256": source_report_sha256,
                "source_report": source_voice_report
            });
            let voice_artifact =
                publish_proof_json_atomic(&governed_voice_report, &copied_voice_report, &proof_run_id, &voice_job.id)?;
            let summary_path = proof_dir.join("proof_summary.json");

            let jobs = std::iter::once((&import_row, true))
                .chain(selected_pipeline_jobs.iter().map(|row| (row, false)))
                .map(|(row, is_import)| OfflineLocalizationProofJob {
                    id: row.id.clone(),
                    job_type: row.job_type.clone(),
                    status: format!("{:?}", row.status).to_ascii_lowercase(),
                    batch_id: row.batch_id.clone(),
                    created_at_ms: row.created_at_ms,
                    started_at_ms: row.started_at_ms,
                    finished_at_ms: row.finished_at_ms,
                    input_media_path: is_import.then(|| canonical_media.clone()),
                    input_media_sha256: is_import.then(|| media_sha256.clone()),
                })
                .collect::<Vec<_>>();
            let required_job_types = std::iter::once("import_local".to_string())
                .chain(REQUIRED.iter().map(|value| (*value).to_string()))
                .collect::<Vec<_>>();
            proof_batch_ids.sort();
            proof_batch_ids.dedup();
            let summary = OfflineLocalizationProofSummary {
                schema_version: 2,
                outcome: "succeeded".to_string(),
                generated_at_ms: now_ms(),
                proof_run_id: proof_run_id.clone(),
                proof_started_at_ms,
                proof_batch_ids,
                engine_version: crate::diagnostics::engine_version().to_string(),
                app_base_dir: paths.base_dir.to_string_lossy().to_string(),
                media_path: media_path.to_string_lossy().to_string(),
                media_sha256: media_sha256.clone(),
                item_id,
                asr_model_id,
                asr_lang,
                first_stage: first.stage,
                final_stage,
                source_track_id: source_track.id,
                translated_track_id: translated_track.id,
                speaker_keys: speakers,
                network_policy: vec![
                    "HF_HUB_OFFLINE=1".to_string(),
                    "TRANSFORMERS_OFFLINE=1".to_string(),
                    "HF_DATASETS_OFFLINE=1".to_string(),
                    "PIP_NO_INDEX=1".to_string(),
                    "remote HTTP/HTTPS/ALL proxy forced to closed loopback port".to_string(),
                ],
                required_job_types,
                jobs,
                mux: mux_artifact,
                mix: mix_artifact,
                export_pack: export_artifact,
                voice_report: voice_artifact,
                proof_summary_path: summary_path.to_string_lossy().to_string(),
            };
            let summary_value = serde_json::to_value(&summary)?;
            publish_proof_json_atomic(
                &summary_value,
                Path::new(&summary.proof_summary_path),
                &summary.proof_run_id,
                &summary.proof_run_id,
            )?;
            Ok(summary)
        }

        fn proof_wait_for_job(&self, job_id: &str, timeout: Duration) -> Result<JobRow> {
            let start = Instant::now();
            loop {
                if let Some(job) = self.desktop_jobs_by_exact_ids(std::iter::once(job_id)).map_err(failed)?.pop() {
                    match job.status {
                        JobStatus::Succeeded => return Ok(job),
                        JobStatus::Failed => {
                            return Err(failed(format!(
                                "job {job_id} failed: {}",
                                job.error.unwrap_or_else(|| "(no error)".to_string())
                            )))
                        }
                        JobStatus::Canceled => return Err(failed(format!("job {job_id} was canceled"))),
                        JobStatus::Queued | JobStatus::Running => {}
                    }
                }
                if start.elapsed() >= timeout {
                    return Err(failed(format!("timeout waiting for job {job_id}")));
                }
                thread::sleep(Duration::from_millis(500));
            }
        }

        /// The item's jobs, oldest first, and whether a Localization run still owns the item.
        fn proof_item_jobs(&self, item_id: &str) -> Result<(Vec<JobRow>, bool)> {
            let mut bindings = identifier_binding(item_id);
            bindings["limit"] = json!(ITEM_JOB_LIMIT);
            let result = self.query(&item_jobs_query(), bindings).map_err(failed)?;
            let mut rows = result_rows(&result, 1)
                .map_err(failed)?
                .iter()
                .cloned()
                .map(decode_job)
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(failed)?;
            rows.sort_by_key(|job| job.created_at_ms);
            let run_active = result.get(2).is_some_and(|run| !run.is_null());
            Ok((rows, run_active))
        }

        fn proof_wait_for_item_jobs_to_settle(&self, item_id: &str, timeout: Duration) -> Result<Vec<JobRow>> {
            let start = Instant::now();
            let mut stable_since: Option<Instant> = None;
            let mut last_signature: Option<(usize, i64, usize)> = None;
            loop {
                let (rows, run_active) = self.proof_item_jobs(item_id)?;
                if let Some(failed_job) = rows.iter().find(|job| matches!(job.status, JobStatus::Failed)) {
                    return Err(failed(format!(
                        "localization job {} failed at {}: {}",
                        failed_job.id,
                        failed_job.job_type,
                        failed_job.error.as_deref().unwrap_or("(no error)")
                    )));
                }
                // A SurrealDB run queues each stage after the previous one finished, so the item is
                // settled only once no run owns it.
                let active = run_active
                    || rows.iter().any(|job| matches!(job.status, JobStatus::Queued | JobStatus::Running));
                let signature = (
                    rows.len(),
                    rows.iter().map(|job| job.created_at_ms).max().unwrap_or(0),
                    rows.iter().filter(|job| matches!(job.status, JobStatus::Succeeded)).count(),
                );
                if !active {
                    if last_signature == Some(signature) {
                        if stable_since.map(|since| since.elapsed() >= Duration::from_secs(2)).unwrap_or(false) {
                            return Ok(rows);
                        }
                    } else {
                        stable_since = Some(Instant::now());
                        last_signature = Some(signature);
                    }
                } else {
                    stable_since = None;
                    last_signature = Some(signature);
                }
                if start.elapsed() >= timeout {
                    return Err(failed(format!("timeout waiting for localization jobs for item {item_id}")));
                }
                thread::sleep(Duration::from_millis(700));
            }
        }

        /// The import's own library item when it has the imported path, else the newest item with
        /// exactly that path, as the SQLite proof selects it.
        fn proof_imported_item(&self, import_row: &JobRow, canonical_media: &str) -> Result<String> {
            if let Some(item_id) = import_row.item_id.as_deref() {
                let item = self.desktop_get_library_items(&[item_id.to_owned()]).map_err(failed)?.pop();
                if let Some(item) = item.filter(|item| item.media_path == canonical_media) {
                    return Ok(item.id);
                }
            }
            let result = self
                .query(ITEM_BY_PATH, json!({"bound": format!("~{canonical_media}")}))
                .map_err(failed)?;
            let matches: Vec<PathMatch> =
                serde_json::from_value(Value::Array(result_rows(&result, 1).map_err(failed)?.to_vec()))?;
            matches
                .into_iter()
                .find(|item| item.media_path.as_deref() == Some(canonical_media))
                .map(|item| item.id)
                .ok_or_else(|| failed("imported media is missing from the library"))
        }

        fn proof_speaker_keys(&self, paths: &AppPaths, track_id: &str) -> Result<Vec<String>> {
            let document = self.desktop_localization_load_track(paths, track_id).map_err(failed)?;
            Ok(document
                .segments
                .iter()
                .filter_map(|segment| segment.speaker.as_deref())
                .map(str::trim)
                .filter(|speaker| !speaker.is_empty())
                .map(str::to_string)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect())
        }

        fn proof_job_artifacts(&self, jobs: &[JobRow]) -> Result<HashMap<String, DesktopDubArtifact>> {
            let ids = jobs
                .iter()
                .map(|job| {
                    let (bound, uuid_reference) = exact_id_binding(&job.id);
                    json!({"bound": bound, "uuid_reference": uuid_reference})
                })
                .collect::<Vec<_>>();
            let result = self.query(JOB_ARTIFACTS, json!({"ids": ids})).map_err(failed)?;
            let rows: Vec<JobArtifact> =
                serde_json::from_value(Value::Array(result_rows(&result, 0).map_err(failed)?.to_vec()))?;
            Ok(rows.into_iter().filter_map(|row| Some((row.id, row.dub_artifact?))).collect())
        }

        /// How the proof's Localization runs ended, for a proof that is missing stages.
        fn proof_run_outcomes(&self, batch_ids: &[String]) -> String {
            let Ok(result) = self.query(RUN_STATES, json!({"runs": batch_ids})) else {
                return String::new();
            };
            let Ok(rows) = result_rows(&result, 0) else {
                return String::new();
            };
            let runs = rows
                .iter()
                .filter_map(|row| serde_json::from_value::<RunState>(row.clone()).ok())
                .map(|run| {
                    format!(
                        "run {} {} at {}{}",
                        run.run_id.unwrap_or_default(),
                        run.state.unwrap_or_default(),
                        run.stage.unwrap_or_default(),
                        run.error.map(|error| format!(": {error}")).unwrap_or_default()
                    )
                })
                .collect::<Vec<_>>();
            if runs.is_empty() {
                String::new()
            } else {
                format!(" ({})", runs.join("; "))
            }
        }
    }
}
