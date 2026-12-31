use crate::image_batch::{build_image_batch_request, ImageBatchRequest};
use crate::jobs::{configured_job_track_limit, JobTrack, SOURCEBOOK_STILL_ANALYSIS_JOB_KIND};
use crate::paths::AppPaths;
use crate::surreal_parity_runtime_settings::{DesktopTerminalRetention, DesktopYoutubeStartGate};
use crate::surreal_desktop_asr::{DesktopAsrPublication, ASR_JOB_KIND};
use crate::surreal_desktop_diarization::{DesktopDiarizationPublication, DIARIZATION_JOB_KIND};
use crate::surreal_desktop_dub::{
    DesktopDubPublication, DEMUCS_JOB_KIND, DUB_JOB_KIND, EXPORT_PACK_JOB_KIND, MIX_JOB_KIND,
    MUX_JOB_KIND, QC_JOB_KIND,
    SPLEETER_JOB_KIND,
};
use crate::surreal_desktop_translation::{DesktopTranslationPublication, TRANSLATION_JOB_KIND};
use crate::surreal_desktop_voice_references::{DesktopVoiceReferencePublication, VOICE_REFERENCE_JOB_KIND};
use crate::surreal_parity_job_types::{DesktopJobTypePublication, DUMMY_JOB_KIND, JOB_TYPE_KINDS};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_providers::{Provider, ProviderEntry, INSTAGRAM_DISCOVERY};
use crate::surreal_trial_work_store::TrialWork;
pub use crate::surreal_trial_work_store::sourcebook_still_job_id;
use crate::EngineError;
use serde_json::{json, Value};
use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use url::Url;

const IMAGE_SUBSCRIPTION_SCAN_INTERVAL: Duration = Duration::from_secs(60);
/// How long a read of the stored track budgets is reused; the SQLite scheduler reads them on
/// every tick, so a saved change applies to the next claim without a restart.
const TRACK_BUDGET_REFRESH: Duration = Duration::from_secs(1);
const MAINTENANCE_TICK: Duration = Duration::from_secs(60);
/// A subscription refresh and a download never start within this time of each other.
const YOUTUBE_REQUEST_GAP: Duration = Duration::from_secs(5);

pub struct SourcebookStillAttempt<'a> {
    pub job_id: &'a str,
    pub run_id: &'a str,
    pub attempt_no: i64,
    pub claim_nonce: &'a str,
}

pub enum SourcebookStillStep {
    Continue { progress: f64 },
    Paused { progress: f64 },
    Canceled { progress: f64 },
    Finished { progress: f64 },
}

/// One bounded host step. Publication must fence the attempt in its own transaction.
pub type SourcebookStillExecutor = Arc<
    dyn for<'a> Fn(SourcebookStillAttempt<'a>, &dyn Fn() -> bool) -> Result<SourcebookStillStep, String>
        + Send
        + Sync,
>;

pub(crate) struct WorkerControl {
    stopped: AtomicBool,
    wake: Condvar,
    lock: Mutex<()>,
    pub(crate) dispatch: Mutex<()>,
    /// Desktop only: the stored per-track budgets and when they were read.
    budgets: Mutex<Option<(Instant, HashMap<JobTrack, usize>)>>,
    /// Desktop only: running jobs per scheduling track, across every lane that claims it.
    track_active: HashMap<JobTrack, Arc<AtomicUsize>>,
    still_executor: Option<SourcebookStillExecutor>,
    still_active: AtomicBool,
    /// Desktop only: YouTube subscription refreshes run one at a time, outside the YouTube
    /// download budgets, as in the SQLite scheduler.
    youtube_refresh_active: AtomicBool,
    /// Desktop only: the shared start gate of the two YouTube download tracks.
    youtube_starts: Mutex<DesktopYoutubeStartGate>,
    /// Job threads started by the lane dispatchers; `stop` joins them.
    executions: Mutex<Vec<JoinHandle<()>>>,
}

/// One claimed job's place in its track (or rehearsal lane) budget; `None` is the YouTube
/// refresh slot.
struct WorkerSlot {
    control: Arc<WorkerControl>,
    counter: Option<Arc<AtomicUsize>>,
    still_analysis: bool,
}

impl Drop for WorkerSlot {
    fn drop(&mut self) {
        match &self.counter {
            Some(counter) => {
                counter.fetch_sub(1, Ordering::AcqRel);
            }
            None => self.control.youtube_refresh_active.store(false, Ordering::Release),
        }
        if self.still_analysis {
            self.control.still_active.store(false, Ordering::Release);
        }
        self.control.wake.notify_all();
    }
}

pub struct SurrealTrialWorkers {
    store: SurrealTrial,
    origin: Option<Url>,
    providers: bool,
    desktop: bool,
    /// Installed desktop only: YouTube downloads go to the folder bound to their ticket.
    saved_destinations: bool,
    pub(crate) control: Arc<WorkerControl>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

/// A Video Archiver download request as the installed desktop receives it, with the same
/// options as the SQLite `jobs_enqueue_download_batch` command.
#[derive(Default)]
pub struct InstalledDownloadRequest {
    pub auth_cookie: Option<String>,
    pub output_dir: Option<String>,
    pub preset_id: Option<String>,
    pub approved_missing_item_ids: Vec<String>,
}

use crate::surreal_trial_jobs::ApprovedRepairs;

type InstalledVideoSettings<'a> = (&'a crate::jobs::SurrealInstalledSingleSettings, &'a ApprovedRepairs);

pub const MISSING_FILE_REPAIR_UNAVAILABLE: &str = "Missing-file repair runs only in the installed profile: \
    a copy never relinks a library record. The missing videos were not queued.";

impl InstalledDownloadRequest {
    /// The SQLite request settings, and the library records approved for missing-file repair.
    fn settings(
        self, paths: &AppPaths,
    ) -> Result<(crate::jobs::SurrealInstalledSingleSettings, Vec<String>), String> {
        if crate::surreal_desktop_localization::self_contained_profile(paths) {
            return Err(if self.approved_missing_item_ids.is_empty() {
                "Saved download settings are available only in the installed profile"
            } else {
                MISSING_FILE_REPAIR_UNAVAILABLE
            }.into());
        }
        if self.auth_cookie.is_some_and(|cookie| !cookie.trim().is_empty()) {
            return Err("A sign-in cookie for one download is not supported. \
                Sign in to YouTube in Options instead.".into());
        }
        let settings = crate::jobs::SurrealInstalledSingleSettings::resolve(
            paths, self.output_dir, self.preset_id,
        ).map_err(|error| error.to_string())?;
        Ok((settings, self.approved_missing_item_ids))
    }
}

/// Installed desktop only: the lanes whose requests the installed workers take. A saved folder is
/// honoured as in SQLite (`surreal_parity_installed_sources`); Instagram and TikTok sign in only
/// with the session saved from the sign-in window.
pub fn validate_installed_provider_request(lane: &str, _output_dir: Option<&str>) -> Result<(), String> {
    if !matches!(lane, "instagram" | "tiktok" | "images") {
        return Err("Unknown download lane".into());
    }
    Ok(())
}

impl SurrealTrialWorkers {
    pub fn start(store: &SurrealTrial, profile: &Path, origin: Option<&str>, providers: bool) -> Result<Self, String> {
        Self::start_with_queue(store, &AppPaths::new(profile.to_path_buf()), origin, providers, false, None, false, None)
    }

    /// `saved_destinations` is true only for the installed desktop: downloads then go to each
    /// job's saved folder (or the configured library root) instead of the profile-local
    /// `worker_media` folder used by copied-profile rehearsals.
    pub fn start_desktop(
        store: &SurrealTrial, paths: &AppPaths, origin: Option<&str>, smb_output: Option<&Path>,
        saved_destinations: bool,
    ) -> Result<Self, String> {
        Self::start_desktop_workers(store, paths, origin, smb_output, saved_destinations, None)
    }

    pub fn start_desktop_with_still_analysis(
        store: &SurrealTrial, paths: &AppPaths, origin: Option<&str>, smb_output: Option<&Path>,
        saved_destinations: bool, still_executor: SourcebookStillExecutor,
    ) -> Result<Self, String> {
        Self::start_desktop_workers(store, paths, origin, smb_output, saved_destinations, Some(still_executor))
    }

    fn start_desktop_workers(
        store: &SurrealTrial, paths: &AppPaths, origin: Option<&str>, smb_output: Option<&Path>,
        saved_destinations: bool, still_executor: Option<SourcebookStillExecutor>,
    ) -> Result<Self, String> {
        if saved_destinations && (origin.is_some() || smb_output.is_some()) {
            return Err("Saved destinations cannot be combined with fixture or SMB proof output".into());
        }
        let workers = Self::start_with_queue(store, paths, origin, true, true, smb_output, saved_destinations, still_executor)?;
        if saved_destinations {
            // Installed desktop: request cookies of Instagram posts whose discovery ended while the
            // application was closed now belong to the downloads still queued, as in SQLite.
            crate::surreal_parity_installed_sources::sweep_request_cookies(store, paths);
        }
        Ok(workers)
    }

    #[allow(clippy::too_many_arguments)]
    fn start_with_queue(
        store: &SurrealTrial, paths: &AppPaths, origin: Option<&str>, providers: bool, desktop: bool,
        smb_output: Option<&Path>, saved_destinations: bool, still_executor: Option<SourcebookStillExecutor>,
    ) -> Result<Self, String> {
        let origin = origin.map(Url::parse).transpose().map_err(|_| "Provide the owned loopback fixture origin")?;
        if origin.as_ref().is_some_and(|origin| origin.scheme() != "http" || origin.host_str() != Some("127.0.0.1")
            || origin.port().is_none_or(|port| port == 0) || origin.path() != "/"
            || origin.query().is_some() || origin.fragment().is_some()
            || !origin.username().is_empty() || origin.password().is_some())
        {
            return Err("Download proof requires an explicit 127.0.0.1 HTTP fixture port".into());
        }
        store.prepare_trial_worker_queue()?;
        store.prepare_trial_providers()?;
        store.prepare_auto_retry()?;
        if desktop {
            let stopped = store.begin_desktop_run()?;
            if stopped > 0 {
                eprintln!("Subscriptions that were switched off before are stopped: {stopped}");
            }
        }
        store.query(
            "DEFINE TABLE IF NOT EXISTS media_source_alias SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS image_member_retry SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS image_subscription SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS provider_subscription_item SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS ingest_provenance SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS library_download_lineage SCHEMALESS;",
            json!({}),
        )?;
        let profile = &paths.base_dir;
        let output = match smb_output {
            #[cfg(windows)]
            Some(requested) if desktop => crate::surreal_copy_destination::isolated_smb_output(profile, requested)?,
            Some(_) => return Err("SMB output proof requires the isolated Windows desktop".into()),
            None => isolated_directory(profile, "worker_media")?,
        };
        // The stored global `jobs_max_concurrency` is not a dispatch limit: as in the SQLite
        // scheduler (WP-0269), each track runs up to its own stored budget.
        let workers = Self {
            store: store.clone(),
            origin,
            providers,
            desktop,
            saved_destinations,
            control: Arc::new(WorkerControl {
                stopped: AtomicBool::new(false), wake: Condvar::new(), lock: Mutex::new(()),
                dispatch: Mutex::new(()),
                budgets: Mutex::new(None),
                track_active: JobTrack::ALL.into_iter().map(|track| (track, Arc::new(AtomicUsize::new(0)))).collect(),
                still_executor,
                still_active: AtomicBool::new(false),
                youtube_refresh_active: AtomicBool::new(false),
                youtube_starts: Mutex::new(saved_youtube_start(store)),
                executions: Mutex::new(Vec::new()),
            }),
            threads: Mutex::new(Vec::new()),
        };
        let mut lanes = Vec::new();
        if desktop || workers.origin.is_some() {
            lanes.push(Lane::Direct);
        }
        if desktop || workers.origin.is_some() {
            lanes.push(Lane::Images);
        }
        if providers {
            if desktop {
                for provider in Provider::ALL {
                    lanes.extend([Lane::Provider(provider, Some(false)), Lane::Provider(provider, Some(true))]);
                }
            } else {
                lanes.extend(Provider::ALL.map(|provider| Lane::Provider(provider, None)));
            }
        }
        if desktop {
            lanes.push(Lane::Localization);
        }
        for lane in lanes {
            let origin = workers.origin.clone();
            let control = Arc::clone(&workers.control);
            let paths = paths.clone();
            let output = output.clone();
            let store = store.clone();
            let lane_active = Arc::new(AtomicUsize::new(0));
            let thread = thread::Builder::new().name(format!("surreal-{}", lane.name()))
                .spawn(move || run_worker(
                    &store, lane, &paths, &output, origin.as_ref(), &control, &lane_active, desktop,
                    saved_destinations,
                ))
                .map_err(|error| format!("Could not start trial worker: {error}"))?;
            workers.threads.lock().map_err(|_| "Trial worker lock was poisoned")?.push(thread);
        }
        if desktop {
            let control = Arc::clone(&workers.control);
            let paths = paths.clone();
            let store = store.clone();
            let thread = thread::Builder::new().name("surreal-maintenance".into())
                .spawn(move || run_maintenance(&store, &paths, &control))
                .map_err(|error| format!("Could not start trial worker: {error}"))?;
            workers.threads.lock().map_err(|_| "Trial worker lock was poisoned")?.push(thread);
        }
        Ok(workers)
    }

    pub fn enqueue_provider(&self, service: &str, url: &str, auth_required: bool) -> Result<Value, String> {
        let provider = self.provider(service, auth_required)?;
        let url = provider.single_url(url)?;
        let result = if provider == Provider::Instagram && !url.contains("?vv_asset=") {
            self.store.enroll_instagram_discovery(&url, auth_required)?
        } else {
            self.store.enqueue_provider_urls(vec![url], service, auth_required)?
        };
        self.control.wake.notify_all();
        Ok(result)
    }

    pub fn enqueue_desktop_video_batch(&self, urls: Vec<String>) -> Result<Vec<crate::jobs::JobRow>, String> {
        self.enqueue_video_batch(urls, None)
    }

    /// True for the installed desktop, whose downloads honour saved folders and settings.
    pub fn saves_destinations(&self) -> bool {
        self.saved_destinations
    }

    /// Installed desktop only: Video Archiver downloads with the SQLite request's folder, preset
    /// and browser settings.
    pub fn enqueue_installed_video_batch(
        &self, paths: &AppPaths, urls: Vec<String>, request: InstalledDownloadRequest,
    ) -> Result<Vec<crate::jobs::JobRow>, String> {
        let (settings, repairs) = self.installed_settings(paths, request)?;
        self.enqueue_video_batch(urls, Some((&settings, &repairs)))
    }

    /// Installed desktop only: `enqueue_installed_video_batch` started as a selected download.
    pub fn enqueue_installed_selected_videos(
        &self, paths: &AppPaths, urls: Vec<String>, mode: &str, request: InstalledDownloadRequest,
    ) -> Result<crate::jobs::SelectedDownloadSubmissionReceipt, String> {
        let (settings, repairs) = self.installed_settings(paths, request)?;
        self.enqueue_selected_videos(paths, urls, mode, Some((&settings, &repairs)))
    }

    /// The request settings and, for each record approved for missing-file repair, a fresh
    /// probe of its file taken before any queue lock.
    fn installed_settings(
        &self, paths: &AppPaths, request: InstalledDownloadRequest,
    ) -> Result<(crate::jobs::SurrealInstalledSingleSettings, ApprovedRepairs), String> {
        if !self.saved_destinations {
            return Err(if request.approved_missing_item_ids.is_empty() {
                "Saved download settings are available only in the installed profile"
            } else {
                MISSING_FILE_REPAIR_UNAVAILABLE
            }.into());
        }
        let (settings, approved) = request.settings(paths)?;
        let repairs = self.store.installed_repair_observations(paths, &approved)?;
        Ok((settings, repairs))
    }

    /// Same queue writer and saved settings as an ordinary single video, plus atomic seat accounting.
    pub fn enqueue_sourcebook_video(
        &self, paths: &AppPaths, video: &crate::sourcebook_videos::VideoRequest,
    ) -> Result<String, String> {
        if !crate::sourcebook_videos::valid_url(&video.url) {
            return Err("Choose a video from a YouTube search.".into());
        }
        let installed = self.saved_destinations.then(|| self.installed_settings(paths, Default::default())).transpose()?;
        let receipt = self.store.enqueue_book_video(installed.as_ref().map(|(s, r)| (s, r)), video)?;
        let mut jobs = self.read_desktop_batch(&receipt)?;
        self.wake();
        jobs.pop().map(|row| row.id).ok_or_else(|| {
            format!("The downloader did not queue this video ({}).", receipt["results"][0]["status"].as_str().unwrap_or("unavailable"))
        })
    }

    pub fn enqueue_sourcebook_still_analysis(&self, run_id: &str) -> Result<Value, String> {
        if self.control.still_executor.is_none() {
            return Err("Sourcebook still analysis worker is unavailable".into());
        }
        let receipt = self.store.enqueue_still_analysis_work(run_id)?;
        self.wake();
        Ok(receipt)
    }

    pub fn pause_sourcebook_still_analysis(&self, run_id: &str, revision: u64) -> Result<Value, String> {
        self.store.set_still_analysis_held(run_id, true, revision)
    }

    pub fn resume_sourcebook_still_analysis(&self, run_id: &str, revision: u64) -> Result<Value, String> {
        let receipt = self.store.set_still_analysis_held(run_id, false, revision)?;
        self.wake();
        Ok(receipt)
    }

    pub fn cancel_sourcebook_still_analysis(&self, run_id: &str) -> Result<bool, String> {
        if self.store.sourcebook_still_analysis_status(run_id)?.is_none() {
            return Ok(false);
        }
        let id = sourcebook_still_job_id(run_id)?;
        let canceled = self.store.cancel_trial_work(&id)?;
        self.wake();
        Ok(canceled)
    }

    fn enqueue_video_batch(
        &self, urls: Vec<String>, installed: Option<InstalledVideoSettings<'_>>,
    ) -> Result<Vec<crate::jobs::JobRow>, String> {
        if urls.is_empty() || urls.len() > 1_500 {
            return Err("Provide 1–1500 video URLs".into());
        }
        for url in &urls {
            let Some(source) = crate::library::canonical_media_source(url) else { continue };
            if matches!(source.service.as_str(), "youtube" | "instagram" | "tiktok") {
                continue;
            }
            if !direct_video_source_allowed(self.origin.as_ref(), url) {
                return Err("Direct video requires a valid HTTP or HTTPS URL without inline credentials".into());
            }
        }
        let receipt = match installed {
            Some((settings, repairs)) => self.store.enqueue_installed_video_urls(urls, settings, repairs)?,
            None => self.store.enqueue_desktop_video_urls(urls)?,
        };
        let jobs = self.read_desktop_batch(&receipt)?;
        self.wake();
        Ok(jobs)
    }

    pub fn enqueue_desktop_selected_videos(
        &self, paths: &AppPaths, urls: Vec<String>, mode: &str,
    ) -> Result<crate::jobs::SelectedDownloadSubmissionReceipt, String> {
        self.enqueue_selected_videos(paths, urls, mode, None)
    }

    fn enqueue_selected_videos(
        &self, paths: &AppPaths, urls: Vec<String>, mode: &str,
        installed: Option<InstalledVideoSettings<'_>>,
    ) -> Result<crate::jobs::SelectedDownloadSubmissionReceipt, String> {
        use crate::jobs::SelectedDownloadSubmissionReceipt;

        if !matches!(mode, "only" | "continue_all") {
            return Err("Select only these downloads or continue the queue after them".into());
        }
        let _dispatch = self.control.dispatch.lock().map_err(|_| "Queue dispatch is unavailable")?;
        let jobs = self.enqueue_video_batch(urls, installed)?;
        if jobs.is_empty() {
            return Ok(SelectedDownloadSubmissionReceipt { jobs, start: None, submission_error: None });
        }
        let ids: Vec<_> = jobs.iter().map(|job| job.id.clone()).collect();
        let (start, submission_error) = match self.store.desktop_start_selected_downloads(paths, &ids, mode) {
            Ok(start) => (Some(start), None),
            Err(error) => {
                self.store.desktop_set_queue_paused(true)?;
                (None, Some(error))
            }
        };
        Ok(SelectedDownloadSubmissionReceipt { jobs, start, submission_error })
    }

    fn read_desktop_batch(&self, receipt: &Value) -> Result<Vec<crate::jobs::JobRow>, String> {
        let rows = receipt["jobs"].as_array().ok_or("Missing queued jobs")?;
        let ids: Vec<_> = rows.iter().map(|row| row["id"].as_str().ok_or("Missing job ID"))
            .collect::<Result<_, _>>()?;
        let mut by_id: std::collections::HashMap<_, _> = self.store.desktop_jobs_by_exact_ids(ids.iter().copied())?
            .into_iter().map(|row| (row.id.clone(), row)).collect();
        ids.into_iter().map(|id| by_id.remove(id).ok_or_else(|| "Queued job is missing".to_owned())).collect()
    }

    pub fn enroll_provider_refresh(&self, service: &str, url: &str, auth_required: bool) -> Result<Value, String> {
        let result = self.store.enroll_provider_refresh(self.provider(service, auth_required)?, url, auth_required)?;
        self.control.wake.notify_all();
        Ok(result)
    }

    pub fn enqueue_desktop_provider_batch(
        &self, service: &str, urls: Vec<String>, auth_required: bool,
    ) -> Result<Vec<crate::jobs::JobRow>, String> {
        let provider = self.provider(service, auth_required)?;
        if urls.is_empty() || urls.len() > 1_500 {
            return Err("Provide 1–1500 provider URLs".into());
        }
        let urls = urls.iter().map(|url| provider.single_url(url)).collect::<Result<Vec<_>, _>>()?;
        if provider != Provider::Instagram {
            let receipt = self.store.enqueue_desktop_provider_urls(urls, service, auth_required)?;
            self.wake();
            return self.read_desktop_batch(&receipt);
        }
        let mut ids = Vec::new();
        for url in urls {
            let receipt = self.enqueue_provider(service, &url, auth_required)?;
            if let Some(id) = receipt["job_id"].as_str() {
                ids.push(id.to_owned());
            } else {
                ids.extend(self.read_desktop_batch(&receipt)?.into_iter().map(|job| job.id));
            }
        }
        self.store.desktop_jobs_by_exact_ids(ids.iter().map(String::as_str))
    }

    pub fn desktop_job(&self, id: &str) -> Result<crate::jobs::JobRow, String> {
        self.store.desktop_jobs_by_exact_ids(std::iter::once(id))?.pop()
            .ok_or_else(|| "Queued job is missing".into())
    }

    fn provider(&self, service: &str, auth_required: bool) -> Result<Provider, String> {
        if !self.providers {
            return Err("The isolated provider workers are disabled".into());
        }
        let provider = Provider::parse(service)?;
        if auth_required && provider == Provider::Youtube {
            return Err("This sign-in option is for isolated Instagram and TikTok jobs".into());
        }
        Ok(provider)
    }

    pub fn providers_enabled(&self) -> bool {
        self.providers
    }

    pub fn direct_video_enabled(&self) -> bool {
        self.desktop || self.fixtures_enabled()
    }

    pub fn fixtures_enabled(&self) -> bool {
        self.origin.is_some()
    }

    pub fn enqueue_video(&self, urls: Vec<String>) -> Result<Value, String> {
        self.validate_urls(&urls)?;
        let result = self.store.enqueue_worker_urls(urls)?;
        self.control.wake.notify_all();
        Ok(result)
    }

    pub fn enqueue_images(&self, urls: Vec<String>) -> Result<Value, String> {
        if !self.desktop || self.origin.is_some() {
            self.validate_urls(&urls)?;
        }
        let request = build_image_batch_request(
            urls, Some(4), Some(0), Some(false), Some(false), Vec::new(),
            Some("images".to_string()), None,
        ).map_err(|error| error.to_string())?;
        self.enqueue_image_request(&request)
    }

    pub fn enqueue_image_request(&self, request: &ImageBatchRequest) -> Result<Value, String> {
        if !self.desktop || self.origin.is_some() {
            self.validate_urls(&request.start_urls)?;
        }
        if !valid_image_sources(&request.start_urls, self.origin.as_ref()) {
            return Err("Provide HTTP or HTTPS image sources without URL credentials".into());
        }
        let receipt = self.store.enqueue_trial_image(request)?;
        self.wake();
        Ok(receipt)
    }

    pub fn enqueue_desktop_image_subscription(
        &self, subscription_id: &str,
    ) -> Result<Vec<crate::jobs::JobRow>, String> {
        if !self.desktop && self.origin.is_none() {
            return Err("The owned image fixture worker is disabled".into());
        }
        let jobs = self.store.desktop_enqueue_image_subscription(subscription_id, self.origin.as_ref())?;
        self.wake();
        Ok(jobs)
    }

    pub fn enqueue_due_desktop_image_subscriptions(&self) -> Result<Vec<crate::jobs::JobRow>, String> {
        if !self.desktop {
            return Err("The desktop image subscription worker is disabled".into());
        }
        let jobs = self.store.desktop_enqueue_due_image_subscriptions(self.origin.as_ref())?;
        if !jobs.is_empty() { self.wake(); }
        Ok(jobs)
    }

    fn validate_urls(&self, urls: &[String]) -> Result<(), String> {
        let origin = self.origin.as_ref().ok_or("The loopback fixture workers are disabled")?;
        if urls.is_empty() || urls.len() > 25 || urls.iter().any(|url| !allowed(origin, url)) {
            return Err("Provide 1 to 25 URLs from the owned loopback media server".into());
        }
        Ok(())
    }

    pub fn set_paused(&self, paused: bool) -> Result<(), String> {
        self.store.set_trial_worker_paused(paused)?;
        self.control.wake.notify_all();
        Ok(())
    }

    pub fn wake(&self) {
        self.control.wake.notify_all();
    }

    pub fn stop(&self) {
        self.control.stopped.store(true, Ordering::Release);
        self.control.wake.notify_all();
        if let Ok(mut threads) = self.threads.lock() {
            for thread in threads.drain(..) {
                let _ = thread.join();
            }
        }
        // The dispatchers have exited, so no job thread starts after this.
        let executions = self.control.executions.lock()
            .map(|mut executions| std::mem::take(&mut *executions)).unwrap_or_default();
        for thread in executions {
            let _ = thread.join();
        }
    }
}

impl Drop for SurrealTrialWorkers {
    fn drop(&mut self) {
        self.stop();
    }
}

fn allowed(origin: &Url, value: &str) -> bool {
    value.len() <= 2048 && Url::parse(value).is_ok_and(|url| {
        url.origin() == origin.origin() && url.username().is_empty() && url.password().is_none()
    })
}

fn direct_video_source_allowed(origin: Option<&Url>, raw: &str) -> bool {
    let raw = raw.trim();
    match origin {
        Some(origin) => allowed(origin, raw),
        None => crate::surreal_trial_images::image_source_allowed(None, raw)
            && crate::library::classify_direct_download_execution(raw, None)
                .is_some_and(|source| source.work_track == "other_video"),
    }
}

#[cfg(test)]
mod direct_video_scope_tests {
    use super::*;

    #[test]
    fn direct_video_admission_retains_the_exact_fixture_boundary() {
        let fixture = Url::parse("http://127.0.0.1:50000/").unwrap();
        assert!(direct_video_source_allowed(Some(&fixture), "http://127.0.0.1:50000/test.mp4"));
        assert!(!direct_video_source_allowed(Some(&fixture), "http://127.0.0.1:50001/test.mp4"));
        assert!(direct_video_source_allowed(None, "https://media.example/test.mp4"));
        assert!(!direct_video_source_allowed(None, "https://user:password@media.example/test.mp4"));
        assert!(!direct_video_source_allowed(None, "file:///example.mp4"));
        assert!(!direct_video_source_allowed(None, "https://www.youtube.com/watch?v=dQw4w9WgXcQ"));
    }
}

#[cfg(test)]
mod installed_request_tests {
    use super::*;

    fn request(output_dir: &str) -> InstalledDownloadRequest {
        InstalledDownloadRequest { output_dir: Some(output_dir.into()), ..Default::default() }
    }

    #[test]
    fn saved_download_settings_apply_only_to_the_installed_profile() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let folder = root.join("saved_archive").to_string_lossy().into_owned();
        let installed = AppPaths::managed_for_test(
            root.join("profile"), root.join("runtime").join("generations").join("test-runtime"),
        );
        // Copies and installed-profile proof copies (runtime inside the profile) stay confined.
        let copy = AppPaths::new(root.join("copy"));
        let proof = AppPaths::managed_for_test(
            root.join("proof"),
            root.join("proof").join("installed_local_app_data").join("runtime").join("generations").join("test-runtime"),
        );
        let repair = || InstalledDownloadRequest { approved_missing_item_ids: vec!["item".into()], ..Default::default() };
        for paths in [&copy, &proof] {
            assert!(request(&folder).settings(paths).is_err());
            assert!(InstalledDownloadRequest::default().settings(paths).is_err());
            // Copies never relink a library record.
            assert_eq!(repair().settings(paths).err().as_deref(), Some(MISSING_FILE_REPAIR_UNAVAILABLE));
        }
        let (settings, approved) = request(&folder).settings(&installed).unwrap();
        assert_eq!(settings.output_dir(), Some(folder.as_str()));
        assert!(approved.is_empty());
        // The installed profile passes the approvals on to the probe and the queue checks.
        assert_eq!(repair().settings(&installed).unwrap().1, vec!["item".to_owned()]);

        // A per-download cookie cannot be honoured: it refuses.
        let cookie = InstalledDownloadRequest { auth_cookie: Some("SID=synthetic".into()), ..request(&folder) };
        assert!(cookie.settings(&installed).is_err());
    }

    #[test]
    fn provider_lanes_honour_folders() {
        for lane in ["instagram", "tiktok", "images"] {
            assert!(validate_installed_provider_request(lane, Some("  ")).is_ok());
            assert!(validate_installed_provider_request(lane, Some("saved_folder")).is_ok());
            assert!(validate_installed_provider_request(lane, None).is_ok());
        }
        assert!(validate_installed_provider_request("youtube", None).is_err());
    }
}

fn valid_image_sources(urls: &[String], origin: Option<&Url>) -> bool {
    !urls.is_empty() && urls.iter().all(|url| crate::surreal_trial_images::image_source_allowed(origin, url))
}

fn isolated_directory(parent: &Path, name: &str) -> Result<PathBuf, String> {
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        return Err("Invalid trial output directory name".into());
    }
    crate::surreal_copy_destination::isolated_child_directory(parent, name)
        .map_err(|_| "Trial output directory resolves outside its assigned parent".into())
}

/// WP-0353: output folder for an installed desktop download.
///
/// A job with a saved destination writes to that folder, shared with the operator's existing
/// library, through the YouTube publication path that stages inside its own attempt folder and
/// never replaces or removes existing files. Every other download gets a folder of its own under
/// the configured feature root, so worker cleanup stays confined to files this job created.
fn installed_output(
    store: &SurrealTrial, paths: &AppPaths, work: &TrialWork, lane: Lane,
) -> crate::Result<PathBuf> {
    let saved = work.params["output_dir"].as_str().map(str::trim).filter(|path| !path.is_empty());
    let requested = match (&work.copied_destination, saved) {
        (Some(_), Some(saved)) if matches!(lane, Lane::Provider(Provider::Youtube, _)) => PathBuf::from(saved),
        (Some(_), _) => {
            return Err(EngineError::InstallFailed("Saved destination is not valid for this worker".into()));
        }
        // An Instagram, TikTok or Image Archiver single download whose request named a folder
        // saves there, as in SQLite.
        (None, _) => if let Some(folder) = crate::surreal_parity_installed_sources::saved_folder(store, paths, work)? {
            folder
        } else {
            let feature_root = match lane {
                Lane::Images => paths.effective_download_dir()?.join("images"),
                Lane::Provider(provider @ (Provider::Instagram | Provider::Tiktok), _) => {
                    crate::surreal_parity_installed_sources::social_archive_root(paths, provider.name())?
                }
                _ => installed_video_root(store, paths)?,
            };
            let short_id: String = work.id.chars().take(12).collect();
            feature_root.join(format!("job_{short_id}"))
        }
    };
    crate::jobs::surreal_installed_destination(paths, &work.id, &requested, work.attempt)
}

/// The folder the installed worker would use for this claimed download.
#[cfg(test)]
pub(crate) fn installed_output_for_test(store: &SurrealTrial, paths: &AppPaths, work: &TrialWork) -> crate::Result<PathBuf> {
    let lane = work.provider().map_or(Lane::Direct, |provider| Lane::Provider(provider, Some(work.track.ends_with("_recurring"))));
    installed_output(store, paths, work, lane)
}

fn installed_video_root(store: &SurrealTrial, paths: &AppPaths) -> crate::Result<PathBuf> {
    let selected = store.query(
        "SELECT VALUE value FROM ONLY meta:active_video_library_id;", json!({}),
    ).map_err(EngineError::InstallFailed)?;
    let id = selected.first().and_then(Value::as_str).unwrap_or("default-video-library").to_owned();
    let rows = store.query(
        // Migrated libraries are keyed by a hash of their id, so select by the id field.
        "SELECT VALUE root_path FROM video_library WHERE <string>vv_id = $id LIMIT 1;", json!({"id":id}),
    ).map_err(EngineError::InstallFailed)?;
    let root = rows.first().and_then(|rows| rows.get(0)).and_then(Value::as_str);
    match root.map(str::trim).filter(|root| !root.is_empty()) {
        Some(root) => Ok(PathBuf::from(root)),
        None => crate::video_libraries::default_video_library_root(paths),
    }
}

#[derive(Clone, Copy)]
enum Lane {
    Direct,
    Images,
    Localization,
    Provider(Provider, Option<bool>),
}

impl Lane {
    fn name(self) -> &'static str {
        match self {
            Self::Direct => "other_video",
            Self::Images => "image_archive",
            Self::Localization => "localization",
            Self::Provider(provider, _) => provider.name(),
        }
    }

    /// Claims the next job of this lane among the job kinds and tracks the filters admit.
    fn claim(
        self, store: &SurrealTrial, desktop: bool, paths: &AppPaths,
        allow_kind: &dyn Fn(&str) -> bool, allow_track: &dyn Fn(&str) -> bool,
    ) -> Result<Option<TrialWork>, String> {
        let claim = |kinds: &[&str], tracks: &[&str]| {
            let kinds: Vec<&str> = kinds.iter().copied().filter(|kind| allow_kind(kind)).collect();
            let tracks: Vec<&str> = tracks.iter().copied().filter(|track| allow_track(track)).collect();
            if kinds.is_empty() || tracks.is_empty() {
                return Ok(None);
            }
            store.claim_trial_work(&kinds, &tracks, desktop.then_some(paths))
        };
        match self {
            // `dummy_sleep` runs on its SQLite `other_video` track, beside direct downloads.
            Self::Direct => claim(&["download_direct_url", DUMMY_JOB_KIND], &["other_video"]),
            Self::Images => claim(
                &["download_image_batch", SOURCEBOOK_STILL_ANALYSIS_JOB_KIND],
                &["image_archive"],
            ),
            Self::Localization => {
                if desktop {
                    // WP-0353: auto-pipeline continuations of voice A/B previews and experimental renders.
                    if let Err(error) = store.advance_desktop_job_type_followups(paths) {
                        eprintln!("Could not advance auto-pipeline continuations: {error}");
                    }
                }
                let mut kinds = vec![
                    ASR_JOB_KIND, TRANSLATION_JOB_KIND, DIARIZATION_JOB_KIND, VOICE_REFERENCE_JOB_KIND, DUB_JOB_KIND,
                    DEMUCS_JOB_KIND, SPLEETER_JOB_KIND, MIX_JOB_KIND, MUX_JOB_KIND, QC_JOB_KIND, EXPORT_PACK_JOB_KIND,
                ];
                kinds.extend(JOB_TYPE_KINDS);
                claim(&kinds[..], &["localization"])
            }
            Self::Provider(provider, recurring) => {
                let kinds = ["download_direct_url", provider.refresh_kind(), INSTAGRAM_DISCOVERY];
                let tracks = [format!("{}_single", provider.name()), format!("{}_recurring", provider.name())];
                let tracks = tracks.each_ref().map(String::as_str);
                match recurring {
                    Some(false) => claim(&kinds, &tracks[..1]),
                    Some(true) => claim(&kinds, &tracks[1..]),
                    None => claim(&kinds, &tracks),
                }
            }
        }
    }
}

/// The dispatcher of one lane. It claims jobs while the lane's budget has room and runs each
/// claimed job on a thread of its own, as the SQLite scheduler starts one worker per job.
#[allow(clippy::too_many_arguments)]
fn run_worker(
    store: &SurrealTrial, lane: Lane, paths: &AppPaths, root: &Path, origin: Option<&Url>,
    control: &Arc<WorkerControl>, lane_active: &Arc<AtomicUsize>, desktop: bool, saved_destinations: bool,
) {
    let mut next_scan = Instant::now();
    if desktop && matches!(lane, Lane::Images) {
        next_scan += IMAGE_SUBSCRIPTION_SCAN_INTERVAL;
    }
    while !control.stopped.load(Ordering::Acquire) {
        if let Lane::Provider(provider, None | Some(true)) = lane {
            if Instant::now() >= next_scan {
                next_scan = Instant::now() + Duration::from_secs(if desktop { 60 } else { 5 });
                if !desktop || crate::config::subscription_auto_sync_enabled(paths) {
                    if let Err(error) = store.queue_due_provider_refresh(provider, desktop.then_some(paths)) {
                        eprintln!("Could not check {} refresh schedule: {error}", provider.name());
                    }
                }
            }
        }
        if desktop && matches!(lane, Lane::Localization) && Instant::now() >= next_scan {
            next_scan = Instant::now() + Duration::from_secs(2);
            if let Err(error) = store.advance_desktop_localization_runs(paths) {
                eprintln!("Could not advance copied localization runs: {error}");
            }
        }
        if desktop && matches!(lane, Lane::Images) && Instant::now() >= next_scan {
            next_scan = Instant::now() + IMAGE_SUBSCRIPTION_SCAN_INTERVAL;
            if let Err(error) = store.schedule_desktop_image_subscriptions(paths, origin, || {
                control.stopped.load(Ordering::Acquire)
            }) {
                eprintln!("Could not check Image Archiver refresh schedule: {error}");
            }
        }
        let claimed = {
            let Ok(_dispatch) = control.dispatch.lock() else { break };
            if control.stopped.load(Ordering::Acquire) { break; }
            claim_within_budget(store, lane, paths, control, lane_active, desktop)
        };
        let wait = match claimed {
            Ok(Some((work, slot))) => {
                start_job(store, work, slot, paths, root, origin, lane, control, desktop, saved_destinations);
                continue;
            }
            Ok(None) => Duration::from_secs(1),
            Err(error) => {
                eprintln!("Could not claim {} trial job: {error}", lane.name());
                Duration::from_secs(5)
            }
        };
        let Ok(lock) = control.lock.lock() else { break };
        drop(control.wake.wait_timeout(lock, wait));
    }
}

/// The stored per-track budgets, read at most once per `TRACK_BUDGET_REFRESH`.
fn track_budgets(store: &SurrealTrial, control: &WorkerControl) -> HashMap<JobTrack, usize> {
    // SQLite: `get_track_limit(..).unwrap_or_else(|_| track.default_limit())`.
    let defaults = || JobTrack::ALL.into_iter().map(|track| (track, configured_job_track_limit(track, None))).collect();
    let Ok(mut cache) = control.budgets.lock() else { return defaults() };
    if cache.as_ref().is_none_or(|(read_at, _)| read_at.elapsed() >= TRACK_BUDGET_REFRESH) {
        match store.desktop_worker_track_budgets() {
            Ok(budgets) => *cache = Some((Instant::now(), budgets)),
            Err(error) => {
                eprintln!("Could not read the job track budgets: {error}");
                return defaults();
            }
        }
    }
    cache.as_ref().map(|(_, budgets)| budgets.clone()).unwrap_or_else(defaults)
}

/// Claims the lane's next job while its track has room, as the SQLite track services do. On the
/// desktop a job counts against the stored budget of its own track, whichever lane claims it
/// (`dummy_sleep`, claimed by the Localization lane, counts as other_video), and YouTube
/// refreshes run one at a time outside the YouTube download budgets. A copied-profile rehearsal
/// lane runs one job at a time.
fn claim_within_budget(
    store: &SurrealTrial, lane: Lane, paths: &AppPaths, control: &Arc<WorkerControl>,
    lane_active: &Arc<AtomicUsize>, desktop: bool,
) -> Result<Option<(TrialWork, WorkerSlot)>, String> {
    let slot = |counter: Option<Arc<AtomicUsize>>, still_analysis: bool| WorkerSlot {
        control: Arc::clone(control), counter, still_analysis,
    };
    if !desktop {
        if lane_active.load(Ordering::Acquire) >= 1 {
            return Ok(None);
        }
        return lane.claim(store, desktop, paths, &|kind| kind != SOURCEBOOK_STILL_ANALYSIS_JOB_KIND, &|_| true).map(|work| work.map(|work| {
            lane_active.fetch_add(1, Ordering::AcqRel);
            (work, slot(Some(Arc::clone(lane_active)), false))
        }));
    }
    let refresh_kind = Provider::Youtube.refresh_kind();
    let split_refresh = matches!(lane, Lane::Provider(Provider::Youtube, Some(_)));
    let budgets = track_budgets(store, control);
    let open = |track: &str| JobTrack::from_str(track).is_some_and(|track| {
        let budget = budgets.get(&track).copied().unwrap_or_else(|| configured_job_track_limit(track, None));
        control.track_active.get(&track).is_some_and(|active| active.load(Ordering::Acquire) < budget)
    });
    let counted = |kind: &str| {
        !(split_refresh && kind == refresh_kind)
            && (kind != SOURCEBOOK_STILL_ANALYSIS_JOB_KIND
                || control.still_executor.is_some() && !control.still_active.load(Ordering::Acquire))
    };
    if let Some(work) = lane.claim(store, desktop, paths, &counted, &open)? {
        let counter = JobTrack::from_str(&work.track).and_then(|track| control.track_active.get(&track))
            .map_or_else(|| Arc::clone(lane_active), Arc::clone);
        counter.fetch_add(1, Ordering::AcqRel);
        let still_analysis = work.kind == SOURCEBOOK_STILL_ANALYSIS_JOB_KIND;
        if still_analysis {
            control.still_active.store(true, Ordering::Release);
        }
        return Ok(Some((work, slot(Some(counter), still_analysis))));
    }
    if split_refresh && !control.youtube_refresh_active.load(Ordering::Acquire)
        && control.youtube_starts.lock().is_ok_and(|gate| gate.other_request_ready(YOUTUBE_REQUEST_GAP, Instant::now()))
    {
        return lane.claim(store, desktop, paths, &|kind| kind == refresh_kind, &|_| true).map(|work| work.map(|work| {
            control.youtube_refresh_active.store(true, Ordering::Release);
            if let Ok(mut gate) = control.youtube_starts.lock() {
                gate.note_other_request(YOUTUBE_REQUEST_GAP, Instant::now());
            }
            (work, slot(None, false))
        }));
    }
    Ok(None)
}

#[allow(clippy::too_many_arguments)]
fn start_job(
    store: &SurrealTrial, work: TrialWork, slot: WorkerSlot, paths: &AppPaths, root: &Path, origin: Option<&Url>,
    lane: Lane, control: &Arc<WorkerControl>, desktop: bool, saved_destinations: bool,
) {
    // Held until the job thread takes it, so a failed thread start still runs the claimed job.
    let task = Arc::new(Mutex::new(Some((work, slot))));
    let run = {
        let (store, paths, root, origin) = (store.clone(), paths.clone(), root.to_path_buf(), origin.cloned());
        let (control, task) = (Arc::clone(control), Arc::clone(&task));
        move || {
            let Some((work, _slot)) = task.lock().ok().and_then(|mut task| task.take()) else { return };
            run_job(&store, &work, &paths, &root, origin.as_ref(), lane, &control, desktop, saved_destinations);
        }
    };
    match thread::Builder::new().name(format!("surreal-{}-job", lane.name())).spawn(run) {
        Ok(handle) => {
            if let Ok(mut executions) = control.executions.lock() {
                executions.retain(|handle| !handle.is_finished());
                executions.push(handle);
            }
        }
        Err(error) => {
            eprintln!("Could not start a {} job thread: {error}", lane.name());
            if let Some((work, _slot)) = task.lock().ok().and_then(|mut task| task.take()) {
                run_job(store, &work, paths, root, origin, lane, control, desktop, saved_destinations);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_job(
    store: &SurrealTrial, work: &TrialWork, paths: &AppPaths, root: &Path, origin: Option<&Url>, lane: Lane,
    control: &WorkerControl, desktop: bool, saved_destinations: bool,
) {
    if work.kind == SOURCEBOOK_STILL_ANALYSIS_JOB_KIND {
        run_still_analysis_step(store, work, paths, control);
        return;
    }
    let youtube_download = desktop && work.kind == "download_direct_url" && work.track.starts_with("youtube_");
    if !youtube_download || wait_for_youtube_start(store, work, paths, control) {
        execute_work(store, work, paths, root, origin, lane, control, saved_destinations);
    }
    crate::surreal_parity_runtime_settings::clear_terminal_job_cookie(store, paths, &work.id, &work.kind, &work.track);
}

fn run_still_analysis_step(
    store: &SurrealTrial, work: &TrialWork, paths: &AppPaths, control: &WorkerControl,
) {
    let interrupted = Cell::new(false);
    let canceled = || {
        if control.stopped.load(Ordering::Acquire) || interrupted.get() {
            return true;
        }
        let held = !matches!(store.still_analysis_queue_hold(work), Ok(Some(false)));
        interrupted.set(held);
        held
    };
    let result = if canceled() {
        None
    } else {
        let run_id = work.params["run_id"].as_str().unwrap_or_default();
        Some(match (&control.still_executor, sourcebook_still_job_id(run_id)) {
            (Some(execute), Ok(job_id)) if job_id == work.id => execute(
                SourcebookStillAttempt {
                    job_id: &work.id, run_id, attempt_no: work.attempt, claim_nonce: &work.claim_nonce,
                },
                &canceled,
            ),
            _ => Err("Invalid Sourcebook still analysis attempt".into()),
        })
    };
    // A hold can win between the final check and the host's checkpoint transaction.
    let outcome = match result.as_ref() {
        Some(Err(_)) if canceled() => None,
        outcome => outcome,
    };
    let mut delay = Duration::from_secs(1);
    while !control.stopped.load(Ordering::Acquire) {
        match store.finish_still_analysis_step(work, outcome) {
            Ok(false) => return,
            Ok(true) => {
                match outcome {
                    None | Some(Ok(SourcebookStillStep::Continue { .. })) => {}
                    Some(Ok(SourcebookStillStep::Paused { .. })) => log_attempt(paths, work, "info", "job_paused", json!({})),
                    Some(Ok(SourcebookStillStep::Canceled { .. })) => log_attempt(paths, work, "info", "job_stopped", json!({})),
                    Some(Ok(SourcebookStillStep::Finished { .. })) => log_attempt(paths, work, "info", "job_succeeded", json!({})),
                    Some(Err(_)) => log_attempt(paths, work, "error", "job_failed", json!({"code": "still_checkpoint_failed"})),
                }
                return;
            }
            Err(_) => {
                let Ok(lock) = control.lock.lock() else { return };
                drop(control.wake.wait_timeout_while(lock, delay, |_| !control.stopped.load(Ordering::Acquire)));
                delay = (delay * 2).min(Duration::from_secs(30));
            }
        }
    }
}

/// SQLite `YoutubeStartWaiter::wait`: a claimed YouTube download starts once the shared gate
/// opens for its track. Gives up on shutdown, or when the job stops being this running attempt.
fn wait_for_youtube_start(store: &SurrealTrial, work: &TrialWork, paths: &AppPaths, control: &WorkerControl) -> bool {
    let recurring = work.track == "youtube_recurring";
    let track = if recurring { JobTrack::YoutubeRecurring } else { JobTrack::YoutubeSingle };
    let interval = crate::jobs::youtube_lane_start_interval_secs(paths, track, &work.id);
    match control.youtube_starts.lock() {
        Ok(mut gate) => gate.enter(recurring),
        Err(_) => return false,
    }
    let mut checked = Instant::now();
    let started = loop {
        if control.stopped.load(Ordering::Acquire) {
            break false;
        }
        if control.youtube_starts.lock().is_ok_and(|mut gate| gate.try_start(recurring, interval, Instant::now())) {
            break true;
        }
        if checked.elapsed() >= Duration::from_secs(1) {
            checked = Instant::now();
            if matches!(store.trial_attempt_running(work), Ok(false)) {
                break false;
            }
        }
        let Ok(lock) = control.lock.lock() else { break false };
        drop(control.wake.wait_timeout(lock, Duration::from_millis(100)));
    };
    if let Ok(mut gate) = control.youtube_starts.lock() {
        gate.leave(recurring);
    }
    if started {
        // The pause after this start also counts in the next run of the application.
        if let Err(error) = store.save_youtube_start(interval) {
            eprintln!("Could not save the YouTube start time: {error}");
        }
    }
    started
}

/// The shared YouTube gate with the pause that the last start of an earlier run left.
fn saved_youtube_start(store: &SurrealTrial) -> DesktopYoutubeStartGate {
    let mut gate = DesktopYoutubeStartGate::default();
    match store.saved_youtube_start_remaining() {
        Ok(remaining) => gate.resume(remaining, Instant::now()),
        Err(error) => eprintln!("Could not read the last YouTube start time: {error}"),
    }
    gate
}

/// Desktop housekeeping outside the lanes, as the SQLite runner's maintenance service: the
/// daily terminal-job retention purge and, until it reports nothing left, the bounded
/// download-lineage backfill. It never blocks a dispatcher. The thread exists only while the
/// queue workers run, so none of this happens in Safe Mode or with the workers off.
fn run_maintenance(store: &SurrealTrial, paths: &AppPaths, control: &WorkerControl) {
    let mut retention = DesktopTerminalRetention::starting_at(Instant::now());
    let mut lineage = crate::surreal_desktop_lineage_backfill::DownloadLineageBackfill::starting_at(Instant::now());
    let mut auto_retry = crate::surreal_desktop_auto_retry::AutoRetry::starting_at(Instant::now());
    let mut start_retries = crate::surreal_desktop_retry_schedule::StartRetries::new();
    let stopped = || control.stopped.load(Ordering::Acquire);
    let mut next_start_retries = Instant::now();
    let mut held_cursor = String::new();
    let mut pending_deletes_cursor = String::new();
    while !stopped() {
        if Instant::now() >= next_start_retries {
            next_start_retries = Instant::now() + MAINTENANCE_TICK;
            match store.reconcile_pending_deletes(paths, &mut pending_deletes_cursor) {
                Ok(settled) if settled != Default::default() => eprintln!("Interrupted deletions settled: {settled:?}"),
                Ok(_) => {}
                Err(error) => eprintln!("Could not settle interrupted deletions: {error}"),
            }
            if let Err(error) = store.requeue_changed_refreshes(paths) {
                eprintln!("Could not renew the checks of edited subscriptions: {error}");
            }
            if let Err(error) = start_retries.tick(store, paths) {
                eprintln!("Could not schedule the retries of this start: {error}");
            }
            match store.reconcile_held_jobs(&held_cursor) {
                Ok(next) => held_cursor = next,
                Err(error) => eprintln!("Could not check the work that waits for its subscription: {error}"),
            }
        }
        if let Err(error) = auto_retry.tick(store, paths, Instant::now()) {
            eprintln!("Could not schedule the retries of failed downloads: {error}");
        }
        if let Some(Err(error)) = retention.tick(store, paths, Instant::now(), &stopped) {
            eprintln!("Terminal job retention purge failed: {error}");
        }
        if let Some(Err(error)) = lineage.tick(store, paths, Instant::now()) {
            eprintln!("Download lineage backfill step failed: {error}");
        }
        // The backfill steps every two seconds until it is complete; after that the thread
        // sleeps a full maintenance tick again.
        let wait = [lineage.wait(Instant::now()), auto_retry.wait(Instant::now())].into_iter().flatten()
            .fold(MAINTENANCE_TICK, Duration::min);
        let Ok(lock) = control.lock.lock() else { break };
        drop(control.wake.wait_timeout_while(lock, wait, |_| !stopped()));
    }
}

enum Completed {
    Video(PathBuf),
    Images(Option<String>),
    ProviderIndex(Provider, Vec<ProviderEntry>, Option<crate::config::DownloadPreset>),
    SourceSubtitles(DesktopAsrPublication),
    TranslatedSubtitles(DesktopTranslationPublication),
    DiarizedSubtitles(DesktopDiarizationPublication),
    VoiceReferences(DesktopVoiceReferencePublication),
    Dub(DesktopDubPublication),
    JobType(DesktopJobTypePublication),
}

enum Outcome {
    Publication(Value),
    ProviderIndex(Provider, Vec<ProviderEntry>, Option<crate::config::DownloadPreset>),
    SourceSubtitles(DesktopAsrPublication),
    TranslatedSubtitles(DesktopTranslationPublication),
    DiarizedSubtitles(DesktopDiarizationPublication),
    VoiceReferences(DesktopVoiceReferencePublication),
    Dub(DesktopDubPublication),
    JobType(DesktopJobTypePublication),
    Failure(EngineError),
}

/// One line in `<profile>/logs/jobs/<job id>.jsonl`, the file the job row's `logs_path` names.
/// The SQLite job runner wrote these lifecycle lines; the SurrealDB workers did not, so a failed
/// job had no log file and only the shortened failure text of its row. A failed write never
/// affects the job.
fn log_attempt(paths: &AppPaths, work: &TrialWork, level: &str, event: &str, mut data: Value) {
    data["attempt"] = json!(work.attempt);
    data["kind"] = json!(work.kind);
    let _ = crate::jobs::log_line(paths, &work.id, level, event, data);
}

/// The complete failure text for the job log: redacted like the job row's text, never shortened.
fn logged_failure(error: &EngineError) -> Value {
    json!({"error": crate::jobs::redact_auth_credential_locators(&error.to_string())})
}

fn execute_work(
    store: &SurrealTrial, work: &TrialWork, paths: &AppPaths, root: &Path, origin: Option<&Url>, lane: Lane,
    control: &WorkerControl, saved_destinations: bool,
) {
    log_attempt(paths, work, "info", "job_started", json!({"track": work.track}));
    // Throttle durable status checks during transfer reads. Cancellation and stale work also
    // get rechecked before publication in the storage transaction.
    let last = std::cell::Cell::new(Instant::now().checked_sub(Duration::from_secs(1)));
    let current = std::cell::Cell::new(true);
    let mut job_output: Option<PathBuf> = None;
    let canceled = || {
        if control.stopped.load(Ordering::Acquire) {
            return true;
        }
        let now = Instant::now();
        if last.get().is_none_or(|previous| now.duration_since(previous) >= Duration::from_millis(350)) {
            if let Ok(running) = store.trial_attempt_running(work) {
                current.set(running);
            }
            last.set(Some(now));
        }
        !current.get()
    };
    // Downloads and source refreshes store what the provider reports about their media. The
    // shared provider code finds this through the worker thread that executes the attempt.
    let _metadata_sink = (!matches!(lane, Lane::Localization)).then(|| {
        let legacy = work.legacy_youtube_refresh.as_ref();
        crate::surreal_provider_metadata::register_job_metadata_sink(
            store, paths, &work.id,
            legacy.map(|plan| plan.source_id.as_str()).or_else(|| work.params["subscription_id"].as_str()),
            legacy.map(|plan| plan.url.as_str()).or_else(|| work.params["url"].as_str()),
        )
    });
    let result = if matches!(lane, Lane::Localization) {
        match work.kind.as_str() {
            ASR_JOB_KIND => store.prepare_desktop_asr(work, paths, &canceled).map(Completed::SourceSubtitles),
            TRANSLATION_JOB_KIND => store.prepare_desktop_translation(work, paths, &canceled)
                .map(Completed::TranslatedSubtitles),
            DIARIZATION_JOB_KIND => store.prepare_desktop_diarization(work, paths, &canceled)
                .map(Completed::DiarizedSubtitles),
            VOICE_REFERENCE_JOB_KIND => store.prepare_desktop_voice_references(work, paths, &canceled)
                .map(Completed::VoiceReferences),
            DUB_JOB_KIND | DEMUCS_JOB_KIND | SPLEETER_JOB_KIND | MIX_JOB_KIND | MUX_JOB_KIND | QC_JOB_KIND
            | EXPORT_PACK_JOB_KIND =>
                store.prepare_desktop_dub(work, paths, &canceled).map(Completed::Dub),
            kind if JOB_TYPE_KINDS.contains(&kind) =>
                store.prepare_desktop_job_type(work, paths, &canceled).map(Completed::JobType),
            _ => Err(EngineError::InstallFailed("Unsupported copied localization job".into())),
        }
    } else if work.kind == DUMMY_JOB_KIND {
        store.prepare_desktop_job_type(work, paths, &canceled).map(Completed::JobType)
    } else {
        let output = if saved_destinations {
            installed_output(store, paths, work, lane)
        } else {
            match &work.copied_destination {
                Some(destination) => destination.output_dir(root),
                None => isolated_directory(root, &work.id),
            }.map_err(EngineError::InstallFailed)
        };
        match output {
            Ok(output) => {
                let result = execute_attempt(
                    store, work, paths, &output, origin, lane, &canceled, !saved_destinations,
                );
                job_output = Some(output);
                result
            }
            Err(error) => Err(error),
        }
    };
    if matches!(result, Err(EngineError::JobInterruptedByShutdown))
        || control.stopped.load(Ordering::Acquire)
        || matches!(store.trial_attempt_running(work), Ok(false))
    {
        // A dropped subscription refresh ends its index receipt as "canceled", as in SQLite.
        if matches!(lane, Lane::Provider(provider, _) if work.kind == provider.refresh_kind()) {
            store.cancel_subscription_index_receipt(paths, work, result.as_ref().err().map(ToString::to_string).as_deref());
        }
        // A canceled transfer reports the same interruption error as a closing app, so only the
        // workers' own stop flag tells the two apart.
        let reason = if control.stopped.load(Ordering::Acquire) {
            "the app is closing"
        } else {
            "the job was canceled or is no longer this attempt"
        };
        log_attempt(paths, work, "warn", "job_stopped", json!({"reason": reason}));
        return;
    }
    if let Err(error) = &result {
        log_attempt(paths, work, "error", "job_failed", logged_failure(error));
    }
    // Rehearsal profiles keep every publication inside the job's isolated folder. The installed
    // desktop publishes to saved library folders, like the SQLite desktop, so it has no such base.
    let isolated_base = (!saved_destinations).then(|| root.join(&work.id));
    let prepare = |path, note| match store.prepare_trial_success(work, paths, isolated_base.as_deref(), path, note) {
        Ok(publication) => Outcome::Publication(publication),
        Err(error) => Outcome::Failure(EngineError::InstallFailed(error)),
    };
    let result_was_ok = result.is_ok();
    let outcome = match result {
        Ok(Completed::Video(path)) => prepare(Some(path.as_path()), None),
        Ok(Completed::Images(note)) => prepare(None, note.as_deref()),
        Ok(Completed::ProviderIndex(provider, entries, preset)) => Outcome::ProviderIndex(provider, entries, preset),
        Ok(Completed::SourceSubtitles(publication)) => Outcome::SourceSubtitles(publication),
        Ok(Completed::TranslatedSubtitles(publication)) => Outcome::TranslatedSubtitles(publication),
        Ok(Completed::DiarizedSubtitles(publication)) => Outcome::DiarizedSubtitles(publication),
        Ok(Completed::VoiceReferences(publication)) => Outcome::VoiceReferences(publication),
        Ok(Completed::Dub(publication)) => Outcome::Dub(publication),
        Ok(Completed::JobType(publication)) => Outcome::JobType(publication),
        Err(error) => Outcome::Failure(error),
    };
    let mut delay = Duration::from_secs(1);
    while !control.stopped.load(Ordering::Acquire) {
        let committed = match &outcome {
            Outcome::Publication(publication) => store.finish_trial_success(publication),
            Outcome::ProviderIndex(provider, entries, preset) => {
                store.finish_provider_index(work, *provider, entries, preset.as_ref(), paths)
            }
            Outcome::SourceSubtitles(publication) => store.finish_desktop_asr(work, publication),
            Outcome::TranslatedSubtitles(publication) => store.finish_desktop_translation(work, publication),
            Outcome::DiarizedSubtitles(publication) => store.finish_desktop_diarization(work, publication),
            Outcome::VoiceReferences(publication) => store.finish_desktop_voice_references(work, publication),
            Outcome::Dub(publication) => store.finish_desktop_dub(work, publication),
            Outcome::JobType(publication) => store.finish_desktop_job_type(work, paths, publication),
            Outcome::Failure(error) => match lane {
                Lane::Provider(provider, _) if work.kind == provider.refresh_kind() => {
                    store.finish_provider_refresh_failure(paths, work, provider, &error.to_string())
                }
                _ => store.finish_trial_failure(work, &error.to_string(),
                    matches!(error, EngineError::RetryableVerifiedMedia(_))),
            },
        };
        if let Err(error) = committed {
            if matches!(store.trial_attempt_running(work), Ok(false)) {
                return;
            }
            eprintln!("Trial job {} attempt {} could not commit its outcome: {error}", work.id, work.attempt);
        } else {
            if matches!((&outcome, lane), (Outcome::Publication(_), Lane::Direct)) {
                let directory = job_output.clone().unwrap_or_else(|| root.join(&work.id));
                if let Err(error) = crate::surreal_copy_destination::clear_completed_direct_transfer_partials(&directory, &work.id) {
                    eprintln!("Could not remove staged bytes for completed job {}: {error}", work.id);
                }
            }
            match &outcome {
                // A failed publication, as opposed to failed work, is logged where it is known.
                Outcome::Failure(error) if result_was_ok => log_attempt(paths, work, "error", "job_failed", logged_failure(error)),
                Outcome::Failure(_) => {}
                _ => log_attempt(paths, work, "info", "job_succeeded", json!({})),
            }
            if saved_destinations && work.kind == INSTAGRAM_DISCOVERY && matches!(outcome, Outcome::ProviderIndex(..)) {
                // Installed desktop: each download the post queued now owns the request cookie,
                // as each SQLite download job does, so a cancel removes it with that job.
                crate::surreal_parity_installed_sources::settle_request_cookie(store, paths, &work.id);
            }
            return;
        }
        let Ok(lock) = control.lock.lock() else { return };
        drop(control.wake.wait_timeout_while(lock, delay, |_| !control.stopped.load(Ordering::Acquire)));
        delay = (delay * 2).min(Duration::from_secs(30));
    }
}

fn execute_attempt(
    store: &SurrealTrial, work: &TrialWork, paths: &AppPaths, output: &Path, origin: Option<&Url>, lane: Lane,
    canceled: &impl Fn() -> bool, isolated: bool,
) -> crate::Result<Completed> {
    if let Lane::Provider(provider, recurring) = lane {
        return execute_provider(store, work, provider, paths, output, canceled, recurring.is_some(), isolated);
    }
    match work.kind.as_str() {
        "download_direct_url" => {
            let url = work.params["url"].as_str().filter(|url| direct_video_source_allowed(origin, url))
                .ok_or_else(|| EngineError::InstallFailed("Direct video source is outside the authorized request scope".into()))?;
            let fetch = |folder: &Path| crate::jobs::transfer_trial_direct_video(
                paths, url, &work.id, folder, canceled, |candidate| direct_video_source_allowed(origin, candidate),
            );
            // A migrated download keeps the folder it was asked to save to, beside what is there.
            let saved = !isolated && crate::surreal_parity_installed_sources::saved_folder(store, paths, work)?.is_some();
            if saved { crate::surreal_parity_installed_sources::publish_staged(output, fetch) } else { fetch(output) }
                .map(Completed::Video)
        }
        "download_image_batch" => {
            if let Some(run) = work.params["sb_picture_run"].as_str() {
                return crate::surreal_trial_images::run_pictures(store, &work.id, work.attempt, output, run, canceled).map(Completed::Images);
            }
            let request: ImageBatchRequest = serde_json::from_value(work.params.clone())?;
            if !valid_image_sources(&request.start_urls, origin) || request.auth_cookie.is_some() {
                return Err(EngineError::InstallFailed("Image source is outside the authorized request scope".into()));
            }
            // The installed desktop keeps a saved folder's manifest and summary out of that folder.
            let result = crate::surreal_parity_installed_sources::run_images(
                store, paths, work, &request, output, origin, !isolated, canceled,
            )?;
            if result.pages_crawled == 0 && !result.page_failure_reasons.is_empty() {
                return Err(EngineError::InstallFailed(
                    result.page_failure_reasons.keys().cloned().collect::<Vec<_>>().join(". "),
                ));
            }
            let note = (result.failed_images > 0).then(|| {
                let reasons = result.failure_reasons.iter()
                    .map(|(reason, count)| format!("{reason} ({count})"))
                    .collect::<Vec<_>>()
                    .join(". ");
                format!("[media-image-partial:{}:{}] {reasons}", result.failed_images, result.images_downloaded)
            });
            Ok(Completed::Images(note))
        }
        _ => Err(EngineError::InstallFailed("Unsupported trial worker job".into())),
    }
}

fn execute_provider(
    store: &SurrealTrial, work: &TrialWork, provider: Provider, paths: &AppPaths, output: &Path,
    canceled: &dyn Fn() -> bool, desktop: bool, isolated: bool,
) -> crate::Result<Completed> {
    use crate::jobs;
    use crate::surreal_parity_installed_sources as installed;
    if let Some(plan) = work.legacy_youtube_refresh.as_ref() {
        if provider != Provider::Youtube || work.kind != provider.refresh_kind() {
            return Err(EngineError::InstallFailed("Copied refresh was claimed by the wrong worker".into()));
        }
        if let Some(error) = plan.source_error {
            return Err(EngineError::InstallFailed(error.message().into()));
        }
        let preset = jobs::copied_youtube_refresh_preset(paths, plan)?;
        let entries = jobs::trial_legacy_youtube_refresh(
            paths, store, plan, work.youtube_session.as_deref(), canceled,
            &|progress| store.subscription_index_progress(paths, work, progress),
        )?;
        return Ok(Completed::ProviderIndex(provider, entries, Some(preset)));
    }
    let url = work.params["url"].as_str().ok_or_else(||
        EngineError::InstallFailed("Missing enrolled provider URL".into()))?;
    // Every Instagram and TikTok request signs in with the session saved from the sign-in window.
    let auth_required = work.params["auth_required"].as_bool().unwrap_or(false);
    if work.kind == provider.refresh_kind() {
        let url = provider.subscription_url(url).map_err(EngineError::InstallFailed)?;
        // The installed desktop freezes an Instagram or TikTok subscription's folder into the
        // refresh its downloads come from, as SQLite does when it queues the refresh.
        installed::freeze_subscription_refresh(store, paths, work, !isolated && provider != Provider::Youtube)?;
        let entries = match provider {
            Provider::Youtube => jobs::trial_youtube_refresh(
                paths, store, &url, desktop.then_some(work.youtube_session.as_deref()), canceled,
                &|progress| store.subscription_index_progress(paths, work, progress),
            ),
            Provider::Instagram => jobs::trial_instagram_refresh_capabilities(
                paths, &url, work.params["include_posts"].as_bool().unwrap_or(true),
                work.params["include_reels"].as_bool().unwrap_or(true),
                work.params["include_stories"].as_bool().unwrap_or(false), auth_required, canceled,
            ),
            Provider::Tiktok => jobs::trial_tiktok_refresh(paths, &url, auth_required, canceled),
        }?;
        return Ok(Completed::ProviderIndex(provider, entries, None));
    }
    let url = if work.kind == "download_direct_url" && provider != Provider::Youtube {
        crate::surreal_desktop_migrated_retry::provider_media_url(provider, &work.params)
            .map_err(|_| EngineError::InstallFailed("Provide an exact public video or Instagram post".into()))?
    } else {
        provider.single_url(url).map_err(EngineError::InstallFailed)?
    };
    if work.kind == INSTAGRAM_DISCOVERY && provider == Provider::Instagram {
        let sources = jobs::trial_instagram_single_sources(paths, &url, auth_required, canceled)?;
        return Ok(Completed::ProviderIndex(provider, sources.into_iter()
            .map(|url| (url, None, None)).collect(), None));
    }
    if work.kind != "download_direct_url" {
        return Err(EngineError::InstallFailed("Unsupported enrolled provider job".into()));
    }
    let path = match provider {
        Provider::Youtube if desktop => jobs::surreal_desktop_youtube_download(
            paths, store, &url, &work.id, output, &work.params, &work.track,
            work.copied_destination.is_some(), work.youtube_session.as_deref(), isolated, canceled,
        ),
        Provider::Youtube => jobs::trial_youtube_download(paths, store, &url, &work.id, output, canceled),
        // The installed desktop honours the request's saved folder, as in SQLite.
        Provider::Instagram => match installed::instagram_download(
            store, paths, work, &url, output, auth_required, !isolated, canceled,
        )? {
            Some(path) => Ok(path),
            None => jobs::trial_instagram_download(paths, &url, &work.id, output, auth_required, canceled),
        },
        Provider::Tiktok => match installed::tiktok_download(
            store, paths, work, &url, output, auth_required, !isolated, canceled,
        )? {
            Some(path) => Ok(path),
            None => jobs::trial_tiktok_download(paths, &url, &work.id, output, auth_required, canceled),
        },
    }?;
    Ok(Completed::Video(path))
}
